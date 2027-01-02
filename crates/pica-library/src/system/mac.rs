//! macOS, through Foundation and libc.

pub use super::unix::{modified, need_soon, number, on_disk, read_at, resolve, write_at};
use super::{Priority, unix::text};
use crate::volumes::{NAMELESS, Volume};
use anyhow::{Context, Result};
use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSFileManager, NSNumber, NSString, NSURL, NSURLIsExcludedFromBackupKey, NSURLResourceKey,
    NSURLVolumeNameKey, NSURLVolumeUUIDStringKey, NSVolumeEnumerationOptions,
};
use std::{
    ffi::{CStr, OsStr},
    fs::{File, Metadata},
    io::{Error, ErrorKind},
    os::{
        fd::AsRawFd as _,
        macos::fs::MetadataExt as _,
        unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
    },
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

pub fn mounted() -> Vec<Volume> {
    autoreleasepool(|_| {
        let urls = NSFileManager::defaultManager()
            .mountedVolumeURLsIncludingResourceValuesForKeys_options(
                None,
                NSVolumeEnumerationOptions::SkipHiddenVolumes,
            );
        let urls = urls.iter().flat_map(|urls| urls.iter());
        urls.filter_map(|url| describe(&PathBuf::from(url.path()?.to_string())))
            .collect()
    })
}

/// The device of a drive that's plugged in there. When one is pulled out, its folder
/// is still listed for a moment, but it's on the Mac's own disk by then.
fn device(mount: &Path) -> Option<u64> {
    let of = |path: &Path| path.metadata().map(|info| info.dev()).ok();
    let own = of(mount)?;
    let is_drive = mount.parent().is_none_or(|above| of(above) != Some(own));
    is_drive.then_some(own)
}

fn describe(mount: &Path) -> Option<Volume> {
    let before = device(mount)?;
    let mut found = ask(mount)?;
    // Some are only ready a moment after they're listed.
    for _ in 0..2 {
        if !found.uuid.starts_with(NAMELESS) {
            break;
        }
        thread::sleep(Duration::from_millis(10));
        found = ask(mount)?;
    }
    // Otherwise it was another one that answered.
    (device(mount) == Some(before)).then_some(found)
}

fn ask(mount: &Path) -> Option<Volume> {
    let text = |of: &Path, key: &NSURLResourceKey| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(of.to_str()?));
        let mut value = None;
        // SAFETY: both keys used here give a string.
        unsafe { url.getResourceValue_forKey_error(&mut value, key) }.ok()?;
        let value: Retained<NSString> = value?.downcast().ok()?;
        Some(value.to_string())
    };
    // "/" is a read-only system volume that changes with updates. Everything
    // of the user's is on the data volume behind it.
    let data = Path::new("/System/Volumes/Data");
    let id_from = if mount == Path::new("/") && data.exists() {
        data
    } else {
        mount
    };
    // SAFETY: constants set up by Foundation.
    let (uuid_key, name_key) = unsafe { (NSURLVolumeUUIDStringKey, NSURLVolumeNameKey) };
    let name = text(mount, name_key)?;
    Some(Volume {
        uuid: text(id_from, uuid_key).unwrap_or_else(|| format!("{NAMELESS}{name}")),
        name,
        mount: mount.to_owned(),
    })
}

pub fn is_private(path: &Path, info: &Metadata) -> bool {
    const HIDDEN: u32 = 0x8000;
    const SYSTEM: [&str; 3] = ["/System", "/Library", "/Applications"];
    info.st_flags() & HIDDEN != 0 || SYSTEM.iter().any(|s| path == Path::new(s))
}

pub fn room(folder: &Path) -> u64 {
    let Ok(path) = text(folder) else { return 0 };
    // SAFETY: `path` ends in a zero, and `info` is filled in before it's read.
    unsafe {
        let mut info: libc::statfs = std::mem::zeroed();
        if libc::statfs(path.as_ptr(), &mut info) != 0 {
            return 0;
        }
        info.f_bavail * info.f_bsize as u64
    }
}

pub fn forget_part(file: &File, start: u64, end: u64) {
    let hole = libc::fpunchhole_t {
        fp_flags: 0,
        reserved: 0,
        fp_offset: start as i64,
        fp_length: (end - start) as i64,
    };
    // SAFETY: the descriptor is open, and `hole` outlives the call.
    unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &hole) };
}

pub fn keep_out_of_backups(folder: &Path) {
    let Some(path) = folder.to_str() else { return };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let yes = NSNumber::new_bool(true);
    // Not every drive can note that, and then it's only a larger backup.
    // SAFETY: this key wants a number that's true or false.
    let _ = unsafe { url.setResourceValue_forKey_error(Some(&yes), NSURLIsExcludedFromBackupKey) };
}

pub fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let (source, target) = (text(from)?, text(to)?);
    // SAFETY: both end in a zero.
    let moved =
        unsafe { libc::renamex_np(source.as_ptr(), target.as_ptr(), libc::RENAME_EXCL) } == 0;
    if moved {
        return Ok(());
    }
    let error = Error::last_os_error();
    if error.raw_os_error() != Some(libc::ENOTSUP) {
        return Err(error);
    }
    // Some drives can't check and move in one go.
    if to.symlink_metadata().is_ok() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

pub const TRASH: &str = "Trash";
pub const TO_TRASH: &str = "Move to Trash";

pub fn to_trash(path: &Path) -> Result<PathBuf> {
    let file = File::open(path);
    let now = ask_for_trash(path)?;
    // If something else with the same name goes there in the same moment, macOS
    // can mix them up.
    match file {
        Ok(file) if !is_at(&file, &now) => {
            let now = place_of(&file).filter(|now| now != path && is_at(&file, now));
            now.context("it's lost track of")
        }
        _ => Ok(now),
    }
}

/// The Finder finds out by itself.
pub fn left_trash(_: &Path) {}

fn is_at(file: &File, path: &Path) -> bool {
    let number = |info: &Metadata| (info.dev(), info.ino());
    let (is, there) = (file.metadata(), path.symlink_metadata());
    matches!((&is, &there), (Ok(is), Ok(there)) if number(is) == number(there))
}

/// Where an open file is, also after it was moved.
fn place_of(file: &File) -> Option<PathBuf> {
    let mut path = [0u8; libc::PATH_MAX as usize];
    // SAFETY: there's room for the longest path there can be.
    let told = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) };
    let path = CStr::from_bytes_until_nul(&path).ok()?;
    (told == 0).then(|| Path::new(OsStr::from_bytes(path.to_bytes())).to_owned())
}

fn ask_for_trash(path: &Path) -> Result<PathBuf> {
    autoreleasepool(|_| {
        let text = path.to_str().context("its name can't be read")?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let mut now = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut now))
            .map_err(|error| anyhow::anyhow!("{}", error.localizedDescription()))?;
        let now = now.and_then(|url| url.path());
        Ok(PathBuf::from(
            now.context("it's lost track of")?.to_string(),
        ))
    })
}

/// Activity Monitor says the same.
pub fn memory() -> u64 {
    // SAFETY: it's plain numbers, and exactly what this version of the call fills.
    unsafe {
        let mut usage: libc::rusage_info_v2 = std::mem::zeroed();
        let to = (&raw mut usage).cast();
        match libc::proc_pid_rusage(std::process::id() as i32, libc::RUSAGE_INFO_V2, to) {
            0 => usage.ri_phys_footprint,
            _ => 0,
        }
    }
}

pub fn set_priority(priority: Priority) {
    let class = match priority {
        Priority::Drawing => libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE,
        Priority::Loading => libc::qos_class_t::QOS_CLASS_USER_INITIATED,
        Priority::Background => libc::qos_class_t::QOS_CLASS_UTILITY,
    };
    // SAFETY: only changes the calling thread's scheduling.
    unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_was_a_drive_is_not_the_disk_it_is_on() {
        let folder = std::env::temp_dir().join(format!("pica-was-drive-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        // macOS says it's the Mac's own disk, and lists it until it has caught up.
        let own = ask(Path::new("/")).unwrap();
        assert_eq!(ask(&folder).unwrap().name, own.name);
        assert_eq!(describe(&folder), None);
        assert_eq!(describe(Path::new("/")), Some(own));
        std::fs::remove_dir(&folder).unwrap();
        assert_eq!(describe(&folder), None);
    }
}
