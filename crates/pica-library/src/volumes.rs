//! Drives, recognised by their ID wherever they are mounted.

pub use crate::system::{mounted, resolve};
use std::path::{Path, PathBuf};

/// Some network and FAT drives have no ID, so they go by name.
pub(crate) const NAMELESS: &str = "name:";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub uuid: String,
    pub name: String,
    pub mount: PathBuf,
}

/// Splits a full path into its drive and the path on that drive, which has the same
/// slashes everywhere.
pub fn locate<'a>(volumes: &'a [Volume], path: &Path) -> Option<(&'a Volume, String)> {
    let volume = volumes
        .iter()
        .filter(|v| path.starts_with(&v.mount))
        .max_by_key(|v| v.mount.as_os_str().len())?;
    let inside = path.strip_prefix(&volume.mount).ok()?;
    let inside = inside.to_str()?;
    Some((
        volume,
        match cfg!(windows) {
            true => inside.replace('\\', "/"),
            false => inside.to_owned(),
        },
    ))
}

/// The full path of what's on a drive.
pub fn place(mount: &Path, inside: &str) -> PathBuf {
    match cfg!(windows) {
        true => mount.join(inside.replace('/', "\\")),
        false => mount.join(inside),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_folder_is_on_a_mounted_drive() {
        let volumes = mounted();
        let home = resolve(&std::env::home_dir().unwrap()).unwrap();
        let (volume, inside) = locate(&volumes, &home).unwrap();
        assert_eq!(place(&volume.mount, &inside), home);
        assert!(!volume.uuid.starts_with("name:"), "{volume:?}");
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
