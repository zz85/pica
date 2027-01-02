//! Linux, through the kernel's own files and the rules for a Trash that desktops share:
//! https://specifications.freedesktop.org/trash-spec/latest/

pub use super::unix::{modified, need_soon, number, on_disk, read_at, resolve, write_at};
use super::{Priority, unix::text};
use crate::volumes::{NAMELESS, Volume};
use anyhow::{Context, Result, bail};
use std::{
    collections::HashMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Error, ErrorKind, Write as _},
    os::{
        fd::AsRawFd as _,
        unix::{
            ffi::{OsStrExt as _, OsStringExt as _},
            fs::{DirBuilderExt as _, MetadataExt as _},
        },
    },
    path::{Path, PathBuf},
};

/// One line of what the kernel says is mounted.
#[derive(Debug, PartialEq)]
struct Mount {
    at: PathBuf,
    /// The part of the drive that's there, which is mostly all of it.
    part: String,
    /// Two numbers that name the drive.
    device: String,
    kind: String,
    from: String,
}

/// Spaces and the like are written as `\040`.
fn unescape(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes.get(at + 1..at + 4).filter(|_| bytes[at] == b'\\');
        let code = code.and_then(|code| std::str::from_utf8(code).ok());
        match code.and_then(|code| u8::from_str_radix(code, 8).ok()) {
            Some(byte) => {
                plain.push(byte);
                at += 4;
            }
            None => {
                plain.push(bytes[at]);
                at += 1;
            }
        }
    }
    plain
}

fn mounts(said: &str) -> Vec<Mount> {
    let one = |line: &str| {
        let (before, after) = line.split_once(" - ")?;
        let mut before = before.split(' ').skip(2);
        let mut after = after.split(' ');
        let text = |escaped: &str| String::from_utf8_lossy(&unescape(escaped)).into_owned();
        Some(Mount {
            device: before.next()?.to_owned(),
            part: text(before.next()?),
            at: std::ffi::OsString::from_vec(unescape(before.next()?)).into(),
            kind: after.next()?.to_owned(),
            from: text(after.next()?),
        })
    };
    said.lines().filter_map(one).collect()
}

/// Whether photos could be on it, rather than what the system keeps there for itself.
fn is_drive(mount: &Mount) -> bool {
    const NETWORK: [&str; 7] = [
        "nfs",
        "nfs4",
        "cifs",
        "smb3",
        "fuse.sshfs",
        "fuse.rclone",
        "9p",
    ];
    const SYSTEM: [&str; 4] = ["/boot", "/snap", "/var", "/efi"];
    let at = &mount.at;
    let drive = mount.from.starts_with("/dev/") && mount.kind != "squashfs";
    *at == Path::new("/")
        || (drive || NETWORK.contains(&mount.kind.as_str()))
            && !SYSTEM.iter().any(|system| at.starts_with(system))
}

/// What each drive is called in a folder of `/dev/disk`.
fn names(folder: &str) -> HashMap<PathBuf, String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let one = |entry: fs::DirEntry| {
        // Udev writes these as `\x20`.
        let name = entry.file_name().into_string().ok()?;
        let name = name.replace("\\x20", " ");
        Some((entry.path().canonicalize().ok()?, name))
    };
    entries.filter_map(one).collect()
}

/// The file in `/dev` that stands for a drive.
fn device(mount: &Mount) -> Option<PathBuf> {
    // By its number, because the first drive is sometimes only called "/dev/root".
    let about = fs::read_to_string(format!("/sys/dev/block/{}/uevent", mount.device));
    let about = about.unwrap_or_default();
    if let Some(name) = about.lines().find_map(|l| l.strip_prefix("DEVNAME=")) {
        return Some(Path::new("/dev").join(name));
    }
    // Some kinds of drives have numbers of their own for each part.
    let path = Path::new(&mount.from).canonicalize().ok()?;
    path.starts_with("/dev").then_some(path)
}

pub fn mounted() -> Vec<Volume> {
    let said = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let (ids, labels) = (names("/dev/disk/by-uuid"), names("/dev/disk/by-label"));
    let mut volumes: Vec<Volume> = Vec::new();
    for mount in mounts(&said).into_iter().filter(is_drive) {
        let device = device(&mount);
        let of = |names: &HashMap<PathBuf, String>| names.get(device.as_ref()?).cloned();
        let name = match (of(&labels), mount.at.file_name()) {
            (Some(label), _) => label,
            (None, Some(name)) => name.to_string_lossy().into_owned(),
            (None, None) => "This Computer".into(),
        };
        let uuid = match of(&ids) {
            // More than one part of a drive can be mounted, each in its own place.
            Some(id) if mount.part == "/" => id,
            Some(id) => format!("{id}{}", mount.part),
            None if mount.from.starts_with("/dev/") => format!("{NAMELESS}{name}"),
            None => format!("{NAMELESS}{}", mount.from),
        };
        // What's mounted later in the same place hides what was there.
        volumes.retain(|other| other.mount != mount.at);
        volumes.push(Volume {
            uuid,
            name,
            mount: mount.at,
        });
    }
    volumes
}

/// Hidden ones start with a dot, and nobody looks into those anyway.
pub fn is_private(path: &Path, _: &Metadata) -> bool {
    const SYSTEM: [&str; 16] = [
        "/bin",
        "/boot",
        "/dev",
        "/etc",
        "/lib",
        "/lib64",
        "/lost+found",
        "/opt",
        "/proc",
        "/run",
        "/sbin",
        "/snap",
        "/sys",
        "/tmp",
        "/usr",
        "/var",
    ];
    SYSTEM.iter().any(|system| path == Path::new(system))
}

pub fn room(folder: &Path) -> u64 {
    let Ok(path) = text(folder) else { return 0 };
    // SAFETY: `path` ends in a zero, and `info` is filled in before it's read.
    unsafe {
        let mut info: libc::statvfs = std::mem::zeroed();
        match libc::statvfs(path.as_ptr(), &mut info) {
            0 => info.f_bavail as u64 * info.f_frsize as u64,
            _ => 0,
        }
    }
}

pub fn forget_part(file: &File, start: u64, end: u64) {
    let how = libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE;
    // SAFETY: the descriptor is open.
    unsafe {
        libc::fallocate(
            file.as_raw_fd(),
            how,
            start as libc::off_t,
            (end - start) as libc::off_t,
        )
    };
}

/// There's nothing that all programs for backups would look at.
pub fn keep_out_of_backups(_: &Path) {}

pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (source, target) = (text(from)?, text(to)?);
    let here = libc::AT_FDCWD;
    // SAFETY: both end in a zero.
    let moved = unsafe {
        let how = libc::RENAME_NOREPLACE;
        libc::renameat2(here, source.as_ptr(), here, target.as_ptr(), how)
    } == 0;
    if moved {
        return Ok(());
    }
    let error = Error::last_os_error();
    if !matches!(
        error.raw_os_error(),
        Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP)
    ) {
        return Err(error);
    }
    // Some drives can't check and move in one go.
    if to.symlink_metadata().is_ok() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

pub const TRASH: &str = "Trash";
pub const TO_TRASH: &str = "Move to Trash";

/// A folder with files in the Trash, and one with a note about each.
struct Trash {
    folder: PathBuf,
    /// What the notes say where files were from, unless it's the top of everything.
    top: Option<PathBuf>,
}

impl Trash {
    /// The user's own, which is for what's on the same drive.
    fn at_home() -> Option<Self> {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
        let data = data.filter(|data| data.is_absolute());
        let data = data.or_else(|| Some(std::env::home_dir()?.join(".local/share")))?;
        Some(Self {
            folder: data.join("Trash"),
            top: None,
        })
    }

    /// The one on another drive.
    fn on_drive(path: &Path) -> Option<Self> {
        let said = fs::read_to_string("/proc/self/mountinfo").ok()?;
        let all = mounts(&said).into_iter().map(|mount| mount.at);
        let top = all
            .filter(|at| path.starts_with(at))
            .max_by_key(|at| at.as_os_str().len())?;
        // SAFETY: it only tells who the user is.
        let user = unsafe { libc::getuid() };
        // One for everybody has to be a folder where nobody can touch what others put there.
        let common = top.join(".Trash");
        let is_safe = common
            .symlink_metadata()
            .is_ok_and(|info| info.is_dir() && info.mode() & 0o1000 != 0);
        Some(Self {
            folder: match is_safe {
                true => common.join(user.to_string()),
                false => top.join(format!(".Trash-{user}")),
            },
            top: Some(top),
        })
    }

    fn put(&self, path: &Path) -> io::Result<PathBuf> {
        let (files, notes) = (self.folder.join("files"), self.folder.join("info"));
        for folder in [&files, &notes] {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)?;
        }
        let from = match &self.top {
            Some(top) => path.strip_prefix(top).unwrap_or(path),
            None => path,
        };
        let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
        let (stem, end) = (
            path.file_stem().unwrap_or(name),
            path.extension().map(|end| end.as_bytes()),
        );
        let now = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%dT%H:%M:%S")
            .to_string();
        let about = format!(
            "[Trash Info]\nPath={}\nDeletionDate={now}\n",
            escape(from.as_os_str().as_bytes())
        );
        for number in 1..10_000 {
            let mut own = stem.as_bytes().to_vec();
            if number > 1 {
                own.extend(format!(" {number}").bytes());
            }
            own.extend(end.iter().flat_map(|end| [b".", *end].concat()));
            let own = std::ffi::OsString::from_vec(own);
            let note = note_of(&notes, &own);
            // Whoever makes the note first has the name.
            let made = OpenOptions::new().write(true).create_new(true).open(&note);
            let mut file = match made {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                made => made?,
            };
            let to = files.join(&own);
            let moved = file
                .write_all(about.as_bytes())
                .and_then(|()| rename_new(path, &to));
            match moved {
                Ok(()) => return Ok(to),
                Err(error) => {
                    // It's about nothing.
                    let _ = fs::remove_file(&note);
                    // There may be a file that nobody wrote a note for.
                    if error.kind() != ErrorKind::AlreadyExists {
                        return Err(error);
                    }
                }
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }
}

fn note_of(notes: &Path, name: &std::ffi::OsStr) -> PathBuf {
    let mut note = name.to_owned();
    note.push(".trashinfo");
    notes.join(note)
}

/// As in an address of a page, which is how notes have paths.
fn escape(path: &[u8]) -> String {
    let one = |byte: &u8| match byte {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
            char::from(*byte).to_string()
        }
        other => format!("%{other:02X}"),
    };
    path.iter().map(one).collect()
}

pub fn to_trash(path: &Path) -> Result<PathBuf> {
    let home = Trash::at_home().context("there's no Trash")?;
    match home.put(path) {
        Err(error) if error.kind() == ErrorKind::CrossesDevices => {}
        put => return Ok(put?),
    }
    let Some(own) = Trash::on_drive(path) else {
        bail!("its drive has no Trash");
    };
    own.put(path).context("its drive has no Trash")
}

/// Its note would be about nothing now.
pub fn left_trash(was: &Path) {
    let trash = was.parent().filter(|files| files.ends_with("files"));
    if let (Some(trash), Some(name)) = (trash.and_then(Path::parent), was.file_name()) {
        let _ = fs::remove_file(note_of(&trash.join("info"), name));
    }
}

/// What only Pica has in memory, without files that are only mapped.
pub fn memory() -> u64 {
    let about = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let of = |name: &str| {
        let line = about.lines().find_map(|line| line.strip_prefix(name))?;
        line.split_whitespace().next()?.parse::<u64>().ok()
    };
    (of("RssAnon:").unwrap_or(0) + of("VmSwap:").unwrap_or(0)) * 1024
}

/// Only going down is allowed, so drawing stays where everything starts.
pub fn set_priority(priority: Priority) {
    let nice = match priority {
        Priority::Drawing => return,
        Priority::Loading => 5,
        Priority::Background => 15,
    };
    // SAFETY: only changes the calling thread's scheduling, which is what 0 means here.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drives_are_listed() {
        let said = "\
22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
23 22 0:21 / /proc rw,nosuid shared:12 - proc proc rw
24 22 7:1 / /snap/core/1 ro - squashfs /dev/loop1 ro
25 22 8:15 / /boot/efi rw - vfat /dev/sda15 rw
26 22 8:17 / /media/user/My\\040Photos rw shared:2 - exfat /dev/sdb1 rw
27 22 0:45 /@home /home rw shared:3 - btrfs /dev/sda2 rw
28 22 0:50 / /mnt/nas rw - nfs4 nas:/photos rw
29 22 0:51 / /run/user/1000/gvfs rw - fuse.gvfsd-fuse gvfsd-fuse rw
not a line";
        let all = mounts(said);
        assert_eq!(all.len(), 8);
        let drives: Vec<_> = all.iter().filter(|mount| is_drive(mount)).collect();
        let at: Vec<_> = drives.iter().map(|m| m.at.to_str().unwrap()).collect();
        assert_eq!(at, ["/", "/media/user/My Photos", "/home", "/mnt/nas"]);
        assert_eq!(drives[2].part, "/@home");
        assert_eq!(unescape("a\\134b\\9"), b"a\\b\\9");
    }

    #[test]
    fn what_goes_to_the_trash_comes_back() {
        let home = tempfile::tempdir().unwrap();
        let trash = Trash {
            folder: home.path().join("Trash"),
            top: None,
        };
        let photo = home.path().join("Sea & sky.jpg");
        let mut places = Vec::new();
        for content in ["one", "two"] {
            fs::write(&photo, content).unwrap();
            places.push(trash.put(&photo).unwrap());
            assert!(!photo.exists());
        }
        let names: Vec<_> = places.iter().map(|p| p.file_name().unwrap()).collect();
        assert_eq!(names, ["Sea & sky.jpg", "Sea & sky 2.jpg"]);
        let note = home.path().join("Trash/info/Sea & sky 2.jpg.trashinfo");
        let about = fs::read_to_string(&note).unwrap();
        let path = escape(photo.as_os_str().as_bytes());
        assert!(path.ends_with("/Sea%20%26%20sky.jpg"));
        assert!(about.starts_with(&format!("[Trash Info]\nPath={path}\nDeletionDate=20")));

        rename_new(&places[1], &photo).unwrap();
        left_trash(&places[1]);
        assert_eq!(fs::read_to_string(&photo).unwrap(), "two");
        assert!(!note.exists());
        // Never onto another one.
        let error = rename_new(&places[0], &photo).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&places[0]).unwrap(), "one");
        // One that nobody wrote a note for stays what it is.
        fs::write(home.path().join("Trash/files/Sea & sky 2.jpg"), "three").unwrap();
        let third = trash.put(&photo).unwrap();
        assert!(third.ends_with("Sea & sky 3.jpg") && !note.exists());
        assert!(trash.put(&photo).is_err());
        let notes = fs::read_dir(home.path().join("Trash/info")).unwrap();
        assert_eq!(notes.count(), 2);
    }

    #[test]
    fn another_drive_has_its_own_trash() {
        let drive = tempfile::tempdir().unwrap();
        let trash = Trash {
            folder: drive.path().join(".Trash-1000"),
            top: Some(drive.path().to_owned()),
        };
        fs::create_dir(drive.path().join("2026")).unwrap();
        let photo = drive.path().join("2026/a.jpg");
        fs::write(&photo, "a").unwrap();
        trash.put(&photo).unwrap();
        let note = drive.path().join(".Trash-1000/info/a.jpg.trashinfo");
        let about = fs::read_to_string(note).unwrap();
        assert!(about.contains("\nPath=2026/a.jpg\n"), "{about}");
        let own = Trash::on_drive(Path::new("/etc/hosts")).unwrap();
        assert!(own.top.is_some_and(|top| top.is_absolute()));
    }
}
