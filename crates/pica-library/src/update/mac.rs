//! An app on a Mac is a folder that's signed.

use super::{About, Version, run};
use anyhow::{Context as _, Result, ensure};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
};
use objc2_foundation::{NSDictionary, NSProcessInfo, NSString, NSURL};
use std::{
    ffi::CString,
    io,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    process::Command,
};

/// The app that a program belongs to.
pub fn home(program: &Path) -> Option<&Path> {
    let path = program.ancestors().nth(3)?;
    (program.parent()? == path.join("Contents/MacOS")).then_some(path)
}

pub fn program(app: &Path) -> PathBuf {
    app.to_owned()
}

/// Reads one of the texts that an app says about itself with each call.
fn reader(app: &Path) -> Option<impl Fn(&str) -> Option<String>> {
    let file = app.join("Contents/Info.plist");
    let all = autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(file.to_str()?));
        // SAFETY: whatever is in there, it's only read as what it turns out to be.
        let all: Retained<NSDictionary<NSString, AnyObject>> =
            unsafe { NSDictionary::dictionaryWithContentsOfURL_error(&url) }.ok()?;
        Some(all)
    })?;
    Some(move |name: &str| {
        autoreleasepool(|_| {
            let value = all.objectForKey(&NSString::from_str(name))?;
            Some(value.downcast::<NSString>().ok()?.to_string())
        })
    })
}

pub fn about(app: &Path) -> Option<About> {
    let text = reader(app)?;
    Some(About {
        id: text("CFBundleIdentifier")?,
        version: text("CFBundleShortVersionString").and_then(|v| Version::parse(&v)),
        build: text("CFBundleVersion")?,
    })
}

/// Unpacks a download into a folder. Returns where the app is that should be in it.
pub fn unpack(archive: &Path, to: &Path) -> Result<PathBuf> {
    let mut tool = Command::new("/usr/bin/ditto");
    run(tool.args(["-x", "-k"]).args([archive, to]))?;
    Ok(to.join("Pica.app"))
}

/// Makes sure that an app is whole, and runs here.
pub fn check(app: &Path) -> Result<()> {
    let is_folder = app.symlink_metadata().is_ok_and(|about| about.is_dir());
    ensure!(is_folder, "there's no app in the download");
    let mut tool = Command::new("/usr/bin/codesign");
    run(tool.args(["--verify", "--strict"]).arg(app)).context("the download is damaged")?;
    let oldest = reader(app).and_then(|text| text("LSMinimumSystemVersion"));
    let oldest = oldest.unwrap_or_default();
    ensure!(
        needs(&oldest) <= system(),
        "the new Pica needs macOS {oldest} or later"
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

fn c_string(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

pub fn may_write(path: &Path) -> bool {
    // SAFETY: the path ends in a zero, and nobody keeps it.
    c_string(path).is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Has two apps change places, in one go: there's no moment without one.
pub fn swap(new: &Path, old: &Path) -> io::Result<()> {
    let (new, old) = (c_string(new)?, c_string(old)?);
    // SAFETY: both paths end in a zero, and nobody keeps them.
    match unsafe { libc::renamex_np(new.as_ptr(), old.as_ptr(), libc::RENAME_SWAP) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// An app that made way may still be running, and macOS wants to find it then.
pub fn is_done(_: &Path) -> bool {
    false
}
