//! Drives, recognised by their ID wherever they are mounted.

use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{
    NSFileManager, NSString, NSURL, NSURLResourceKey, NSURLVolumeNameKey, NSURLVolumeUUIDStringKey,
    NSVolumeEnumerationOptions,
};
use std::{
    os::unix::fs::MetadataExt as _,
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

/// Some network and FAT drives have no ID, so they go by name.
const NAMELESS: &str = "name:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub uuid: String,
    pub name: String,
    pub mount: PathBuf,
}

/// Drives that are plugged in right now.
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

/// Splits a full path into its drive and the path on that drive.
pub fn locate<'a>(volumes: &'a [Volume], path: &Path) -> Option<(&'a Volume, String)> {
    let volume = volumes
        .iter()
        .filter(|v| path.starts_with(&v.mount))
        .max_by_key(|v| v.mount.as_os_str().len())?;
    let inside = path.strip_prefix(&volume.mount).ok()?;
    Some((volume, inside.to_str()?.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_folder_is_on_a_mounted_drive() {
        let volumes = mounted();
        let home = PathBuf::from(std::env::var("HOME").unwrap());
        let (volume, inside) = locate(&volumes, &home).unwrap();
        assert_eq!(volume.mount.join(inside), home);
        assert!(!volume.uuid.starts_with("name:"), "{volume:?}");
    }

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

    #[test]
    fn the_innermost_drive_wins() {
        let volume = |name: &str, mount: &str| Volume {
            uuid: name.into(),
            name: name.into(),
            mount: mount.into(),
        };
        let volumes = [volume("a", "/"), volume("b", "/Volumes/Photos")];
        let at = |path: &str| {
            let (volume, inside) = locate(&volumes, Path::new(path)).unwrap();
            (volume.name.clone(), inside)
        };
        assert_eq!(
            at("/Volumes/Photos/2026/x.jpg"),
            ("b".into(), "2026/x.jpg".into())
        );
        assert_eq!(at("/Volumes/Photos"), ("b".into(), String::new()));
        assert_eq!(
            at("/Volumes/Photos 2/x"),
            ("a".into(), "Volumes/Photos 2/x".into())
        );
    }
}
