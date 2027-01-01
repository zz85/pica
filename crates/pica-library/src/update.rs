//! Puts a newer Pica in the place of this one, by the same rules as
//! `scripts/install.sh`: the new one is complete and checked before anything changes,
//! another app is never touched, and nobody is asked for a password.

use anyhow::{Context as _, Result, ensure};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_foundation::{NSDictionary, NSProcessInfo, NSString, NSURL};
pub use pica_cloud::{
    Stop,
    release::{Release, Releases, Version},
};
use std::{
    ffi::{CString, OsStr},
    fs, io,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use tempfile::TempDir;

/// What tells Pica from another app of that name.
const ID: &str = "io.github.zz85.pica";
/// The one that `scripts/bundle.sh` gives to those that somebody built by hand.
const BY_HAND: &str = "0";
/// Where the new one is put together, next to the old one. That's on the same disk.
const WORK: &str = ".pica-update-";
/// Nobody is still at work there after that long.
const FORGOTTEN: Duration = Duration::from_secs(24 * 60 * 60);

/// What an app says about itself.
#[derive(Debug)]
struct About {
    id: String,
    version: Option<Version>,
    build: String,
    /// The oldest macOS that it runs on.
    system: String,
}

fn about(app: &Path) -> Option<About> {
    let file = app.join("Contents/Info.plist");
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str()?));
        // SAFETY: whatever is in there, it's only read as what it turns out to be.
        let all: Retained<NSDictionary<NSString, AnyObject>> =
            unsafe { NSDictionary::dictionaryWithContentsOfURL_error(&url) }.ok()?;
        let text = |name: &str| {
            let value = all.objectForKey(&NSString::from_str(name))?;
            Some(value.downcast::<NSString>().ok()?.to_string())
        };
        Some(About {
            id: text("CFBundleIdentifier")?,
            version: text("CFBundleShortVersionString").and_then(|v| Version::parse(&v)),
            build: text("CFBundleVersion")?,
            system: text("LSMinimumSystemVersion")?,
        })
    })
}

/// An app that can make way for a newer one.
#[derive(Clone, Debug)]
pub struct App {
    path: PathBuf,
}

/// The new one is in place. The one that's still running is kept next to it until this
/// is dropped, so that macOS can tell that it's the same as ever.
#[derive(Debug)]
pub struct Replaced(#[allow(dead_code)] Option<TempDir>);

impl App {
    /// The app that this is. There's none if somebody built it themselves: that one is
    /// theirs to replace.
    pub fn this() -> Option<Self> {
        Self::of(&std::env::current_exe().ok()?)
    }

    /// The app that a program belongs to.
    pub fn of(program: &Path) -> Option<Self> {
        let program = program.canonicalize().ok()?;
        let path = program.ancestors().nth(3)?;
        let is_inside = program.parent()? == path.join("Contents/MacOS");
        let about = about(path).filter(|_| is_inside)?;
        (about.id == ID && about.build != BY_HAND).then(|| Self {
            path: path.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The folder that it's in.
    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// Whether the user may replace it, without a password.
    pub fn can_change(&self) -> bool {
        may_write(self.folder()) && may_write(&self.path)
    }

    /// Gets a release and puts it in the place of this app. Until the last moment, and
    /// if anything is wrong, nothing changes. `came` hears how much of it there is.
    pub fn replace(
        &self,
        releases: &Releases,
        release: &Release,
        stop: &Stop,
        came: impl FnMut(u64),
    ) -> Result<Replaced> {
        let now = about(&self.path).filter(|about| about.id == ID);
        let now = now.with_context(|| format!("Pica isn't at {} any more", self.path.display()))?;
        if now.version >= Some(release.version) {
            // Somebody else was faster.
            return Ok(Replaced(None));
        }
        let folder = self.folder();
        let work = tempfile::Builder::new().prefix(WORK).tempdir_in(folder);
        let work = work.with_context(|| format!("can't write to {}", folder.display()))?;
        let (zip, new) = (work.path().join("Pica.zip"), work.path().join("new"));
        releases.download(release, &zip, stop, came)?;
        run(
            "/usr/bin/ditto",
            [
                "-x".as_ref(),
                "-k".as_ref(),
                zip.as_os_str(),
                new.as_os_str(),
            ],
        )
        .context("the download can't be unpacked")?;
        fs::remove_file(&zip)?;
        let new = new.join("Pica.app");
        check(&new, release)?;
        ensure!(!stop.is_stopped(), "stopped");
        swap(&new, &self.path)
            .with_context(|| format!("macOS doesn't let Pica change {}", self.path.display()))?;
        Ok(Replaced(Some(work)))
    }

    /// Removes what was left behind if Pica ended before it could do that.
    pub fn sweep(&self) {
        let Ok(files) = self.folder().read_dir() else {
            return;
        };
        for file in files.flatten() {
            let is_ours = file.file_name().as_bytes().starts_with(WORK.as_bytes());
            let is_old = || {
                let changed = file.metadata().ok().filter(|about| about.is_dir());
                let changed = changed.and_then(|about| about.modified().ok());
                let age = changed.and_then(|at| SystemTime::now().duration_since(at).ok());
                age.is_some_and(|age| age > FORGOTTEN)
            };
            if is_ours && is_old() {
                let _ = fs::remove_dir_all(file.path());
            }
        }
    }
}

/// Makes sure that an app is the one that was promised, is whole, and runs here.
fn check(app: &Path, release: &Release) -> Result<()> {
    let is_folder = app.symlink_metadata().is_ok_and(|about| about.is_dir());
    ensure!(is_folder, "there's no app in the download");
    run(
        "/usr/bin/codesign",
        ["--verify".as_ref(), "--strict".as_ref(), app.as_os_str()],
    )
    .context("the download is damaged")?;
    let about = about(app).filter(|about| about.id == ID);
    let about = about.context("the download isn't Pica")?;
    ensure!(
        about.version == Some(release.version),
        "the download isn't Pica {}",
        release.version
    );
    ensure!(
        needs(&about.system) <= system(),
        "Pica {} needs macOS {} or later",
        release.version,
        about.system
    );
    Ok(())
}

/// "15.0" as numbers.
fn needs(system: &str) -> (isize, isize) {
    let mut numbers = system.split('.').map(|number| number.parse().ok());
    // One that can't be read is none that this Mac has.
    let first = numbers.next().flatten().unwrap_or(isize::MAX);
    (first, numbers.next().flatten().unwrap_or(0))
}

fn system() -> (isize, isize) {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion, version.minorVersion)
}

/// Runs a tool of macOS.
fn run<const N: usize>(tool: &str, arguments: [&OsStr; N]) -> Result<()> {
    let output = Command::new(tool).args(arguments).output()?;
    let said = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{}", said.trim());
    Ok(())
}

fn c_string(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

fn may_write(path: &Path) -> bool {
    // SAFETY: the path ends in a zero, and nobody keeps it.
    c_string(path).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Has two apps change places, in one go: there's no moment without one.
fn swap(new: &Path, old: &Path) -> io::Result<()> {
    let (new, old) = (c_string(new)?, c_string(old)?);
    // SAFETY: both paths end in a zero, and nobody keeps them.
    match unsafe { libc::renamex_np(new.as_ptr(), old.as_ptr(), libc::RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}
