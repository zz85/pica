//! Puts a newer Pica in the place of this one, by the same rules as `scripts/install.sh`
//! and `scripts/install.ps1`: the new one is complete and checked before anything changes,
//! another app is never touched, and nobody is asked for a password.

#[cfg_attr(target_os = "macos", path = "update/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "update/other.rs")]
mod own;

use crate::system::resolve;
use anyhow::{Context as _, Result, ensure};
pub use pica_cloud::{
    Stop,
    release::{FILE, Release, Releases, Version},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};
use tempfile::TempDir;

/// What tells Pica from another app of that name.
const ID: &str = "io.github.zz85.pica";
/// The one that `scripts/bundle.sh` and `package.sh` give to those that somebody built by
/// hand.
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
}

/// An app that can make way for a newer one.
#[derive(Clone, Debug)]
pub struct App {
    path: PathBuf,
}

/// The new one is in place. The one that's still running is kept next to it until this
/// is dropped, so that macOS can tell that it's the same as ever. Windows keeps it even
/// longer, and then the new one removes it, see [`App::sweep`].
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
        let program = resolve(program).ok()?;
        let path = own::home(&program)?;
        let about = own::about(path)?;
        (about.id == ID && about.build != BY_HAND).then(|| Self {
            path: path.to_owned(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What to open to start it.
    pub fn program(&self) -> PathBuf {
        own::program(&self.path)
    }

    /// The folder that it's in.
    pub fn folder(&self) -> &Path {
        self.path.parent().unwrap_or(&self.path)
    }

    /// Whether the user may replace it, without a password.
    pub fn can_change(&self) -> bool {
        own::may_write(self.folder()) && own::may_write(&self.path)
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
        let now = own::about(&self.path).filter(|about| about.id == ID);
        let now = now.with_context(|| format!("Pica isn't at {} any more", self.path.display()))?;
        if now.version >= Some(release.version) {
            // Somebody else was faster.
            return Ok(Replaced(None));
        }
        let folder = self.folder();
        let work = tempfile::Builder::new().prefix(WORK).tempdir_in(folder);
        let work = work.with_context(|| format!("can't write to {}", folder.display()))?;
        let (archive, new) = (work.path().join(FILE), work.path().join("new"));
        releases.download(release, &archive, stop, came)?;
        fs::create_dir(&new)?;
        let new = own::unpack(&archive, &new).context("the download can't be unpacked")?;
        fs::remove_file(&archive)?;
        own::check(&new)?;
        let about = own::about(&new).filter(|about| about.id == ID);
        let about = about.context("the download isn't Pica")?;
        ensure!(
            about.version == Some(release.version),
            "the download isn't Pica {}",
            release.version
        );
        ensure!(!stop.is_stopped(), "stopped");
        own::swap(&new, &self.path)
            .with_context(|| format!("Pica couldn't change {}", self.path.display()))?;
        Ok(Replaced(Some(work)))
    }

    /// Removes what was left behind if Pica ended before it could do that.
    pub fn sweep(&self) {
        let Ok(files) = self.folder().read_dir() else {
            return;
        };
        for file in files.flatten() {
            let is_ours = file.file_name().to_string_lossy().starts_with(WORK);
            let is_old = || {
                let changed = file.metadata().ok().filter(|about| about.is_dir());
                let changed = changed.and_then(|about| about.modified().ok());
                let age = changed.and_then(|at| SystemTime::now().duration_since(at).ok());
                age.is_some_and(|age| age > FORGOTTEN)
            };
            if is_ours && (own::is_done(&file.path()) || is_old()) {
                let _ = fs::remove_dir_all(file.path());
            }
        }
    }
}

/// Runs a tool of the system. Returns what it says.
fn run(tool: &mut Command) -> Result<String> {
    let output = tool.output()?;
    let said = String::from_utf8_lossy(&output.stderr);
    ensure!(output.status.success(), "{}", said.trim());
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}
