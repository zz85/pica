//! On Linux and Windows, Pica is a folder of files. `scripts/package.sh` puts them together,
//! with one that says what it is.

use super::{About, Version, WORK, run};
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

const PROGRAM: &str = if cfg!(windows) { "pica.exe" } else { "pica" };
/// What the folder is called in the archive.
const FOLDER: &str = if cfg!(windows) { "Pica" } else { "pica" };
const ABOUT: &str = "about.json";
/// Where the old files go, next to the new ones.
const OLD: &str = "old";
/// How often a file is tried that somebody has open, such as a program that looks for
/// viruses in everything that's new.
const TRIES: u32 = 20;
const AGAIN: Duration = Duration::from_millis(100);

/// The folder that a program belongs to.
pub fn home(program: &Path) -> Option<&Path> {
    program.parent().filter(|_| program.ends_with(PROGRAM))
}

pub fn program(folder: &Path) -> PathBuf {
    folder.join(PROGRAM)
}

pub fn about(folder: &Path) -> Option<About> {
    #[derive(Deserialize)]
    struct Says {
        id: String,
        version: String,
        build: String,
    }
    let says: Says = serde_json::from_slice(&fs::read(folder.join(ABOUT)).ok()?).ok()?;
    program(folder).is_file().then(|| About {
        id: says.id,
        version: Version::parse(&says.version),
        build: says.build,
    })
}

/// Unpacks a download into a folder. Returns where Pica should be in it.
pub fn unpack(archive: &Path, to: &Path) -> Result<PathBuf> {
    // The one of Windows knows zip, too. Otherwise, it would open a window for a moment.
    #[cfg(windows)]
    let mut tool = {
        use std::os::windows::process::CommandExt as _;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        let mut tool = Command::new(crate::system::tool("tar.exe"));
        tool.creation_flags(CREATE_NO_WINDOW);
        tool
    };
    #[cfg(not(windows))]
    let mut tool = Command::new("tar");
    run(tool.arg("-xf").arg(archive).arg("-C").arg(to))?;
    Ok(to.join(FOLDER))
}

/// Makes sure that nothing is missing, here or in the download.
pub fn check(folder: &Path) -> Result<()> {
    let is_file = |name: &str| {
        let about = folder.join(name).symlink_metadata();
        about.is_ok_and(|about| about.is_file())
    };
    let is_whole = [PROGRAM, ABOUT, "Licenses.txt"].into_iter().all(is_file);
    ensure!(is_whole, "the download isn't Pica");
    #[cfg(target_os = "linux")]
    {
        // It wouldn't start on a system that's too old, or without a library.
        let said = Command::new("ldd").arg(program(folder)).output()?;
        let said = [said.stdout, said.stderr].concat();
        let said = String::from_utf8_lossy(&said);
        let missing = said.lines().find(|line| line.contains("not found"));
        if let Some(missing) = missing {
            anyhow::bail!(
                "this system doesn't have what the new Pica needs: {}",
                missing.trim()
            );
        }
    }
    Ok(())
}

pub fn may_write(folder: &Path) -> bool {
    // Nothing else says for sure on Windows.
    let try_it = tempfile::Builder::new().prefix(WORK).tempdir_in(folder);
    try_it.is_ok()
}

/// Has each file of the new one take the place of the old one. Windows lets a program that
/// runs have another name or place, but not its folder. What else is in there isn't Pica's,
/// and stays. If one can't be moved, all go back.
pub fn swap(new: &Path, old: &Path) -> io::Result<()> {
    let aside = new.with_file_name(OLD);
    fs::create_dir(&aside)?;
    let names = fs::read_dir(new)?.map(|file| Ok(file?.file_name()));
    let mut names: Vec<OsString> = names.collect::<io::Result<_>>()?;
    // Whoever opens Pica meanwhile gets the old one for as long as possible.
    names.sort_by_key(|name| name == PROGRAM);
    let mut moved = Vec::new();
    let mut put = |from: PathBuf, to: PathBuf| {
        rename(&from, &to)?;
        moved.push((from, to));
        io::Result::Ok(())
    };
    let result = names.iter().try_for_each(|name| {
        let place = old.join(name);
        if place.symlink_metadata().is_ok() {
            put(place.clone(), aside.join(name))?;
        }
        put(new.join(name), place)
    });
    if result.is_err() {
        for (from, to) in moved.iter().rev() {
            let _ = rename(to, from);
        }
    }
    result
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(error) if cfg!(windows) && tries < TRIES && from.exists() => {
                tries += 1;
                let _ = error;
                thread::sleep(AGAIN);
            }
            result => return result,
        }
    }
}

/// Whether a folder only has the files of one that made way. Windows doesn't delete those
/// before the program has ended.
pub fn is_done(work: &Path) -> bool {
    work.join("new").join(OLD).join(PROGRAM).exists()
}
