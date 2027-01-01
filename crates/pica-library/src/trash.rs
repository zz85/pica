//! Moves rejected photos to the Trash when the user asks for it, and back.
//!
//! This is the only place where originals are moved. Nothing is ever deleted: a
//! file that can't go to the Trash stays where it is.

use crate::{
    catalog::{Paper, Stamp},
    import::Message,
    library::{Progress, Reach, Shared},
    marks::Flag,
    review::extra_copies,
    view::covers,
};
use anyhow::{Context, Result, bail, ensure};
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString, NSURL};
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString, OsStr},
    io::{Error, ErrorKind, Read as _},
    os::{fd::AsRawFd as _, unix::ffi::OsStrExt as _},
    path::{Path, PathBuf},
    sync::mpsc::Sender,
};

/// What would go to the Trash, for asking the user first. Exactly these files
/// go then, and none that are found later.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rejects {
    pub photos: u32,
    pub bytes: u64,
    /// Photos that also have a copy somewhere else, which stays.
    pub elsewhere: u32,
    /// Rejected photos that aren't on a drive that's plugged in. They stay.
    pub out_of_reach: u32,
    /// Whether nobody has rejected them, but another copy of each stays.
    pub are_extra: bool,
    files: Vec<File>,
}

impl Rejects {
    pub fn files(&self) -> u32 {
        self.files.len() as u32
    }

    fn add(&mut self, file: File, parts: Vec<File>) {
        for file in [file].into_iter().chain(parts) {
            self.bytes += file.stamp.size as u64;
            self.files.push(file);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct File {
    photo: u32,
    volume: i64,
    /// From the top of the drive.
    path: String,
    full: PathBuf,
    stamp: Stamp,
    /// If this is only an extra copy, the file that has to have the same in it.
    stays: Option<(PathBuf, Stamp)>,
}

impl File {
    /// The moving parts of it, if it's a Live Photo. They go where the photo goes. Those
    /// of an extra copy only do if the other copy has the same.
    fn companions(&self, shared: &Shared, mount: &Path) -> Result<Vec<Self>> {
        let of = |photo: &str| {
            let reader = shared.reader.lock().unwrap();
            reader.companions_of(self.volume, photo)
        };
        let parts = of(&self.path)?;
        let mut others = match &self.stays {
            Some((other, _)) => of(&other.strip_prefix(mount)?.to_string_lossy())?,
            None => Vec::new(),
        };
        let mut all = Vec::new();
        for (path, stamp) in parts {
            let same = others.iter().position(|other| other.1.size == stamp.size);
            let other = same.map(|at| others.swap_remove(at));
            if self.stays.is_some() && other.is_none() {
                continue;
            }
            all.push(Self {
                full: mount.join(&path),
                stays: other.map(|(path, stamp)| (mount.join(path), stamp)),
                path,
                stamp,
                ..self.clone()
            });
        }
        all.retain(Self::is_unchanged);
        Ok(all)
    }

    /// Whether it's still what the user looked at.
    fn is_unchanged(&self) -> bool {
        is_like(&self.full, self.stamp)
    }

    /// Whether it may go. An extra copy only does if the other one is really the
    /// same, down to the last byte.
    fn may_go(&self, shared: &Shared) -> bool {
        self.is_unchanged()
            && match &self.stays {
                None => shared.marks.get(self.photo).flag() == Flag::Reject,
                Some((other, stamp)) => {
                    is_like(other, *stamp)
                        && !is_one_file(&self.full, other)
                        && have_the_same(&self.full, other).unwrap_or(false)
                }
            }
    }
}

fn is_like(path: &Path, stamp: Stamp) -> bool {
    let info = path.symlink_metadata();
    info.is_ok_and(|info| info.is_file() && Stamp::of(&info) == stamp)
}

/// Whether two paths lead to the same file, as they do when a drive takes capital
/// letters for small ones, or if it's a hard link.
fn is_one_file(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let number = |path: &Path| path.metadata().map(|info| (info.dev(), info.ino()));
    match (number(one), number(other)) {
        (Ok(one), Ok(other)) => one == other,
        // When in doubt, it stays.
        _ => true,
    }
}

/// Reads two files, and tells whether every byte is the same.
fn have_the_same(one: &Path, other: &Path) -> std::io::Result<bool> {
    const PART: usize = 1 << 20;
    let mut files = [std::fs::File::open(one)?, std::fs::File::open(other)?];
    let mut parts = [vec![0; PART], vec![0; PART]];
    loop {
        let mut filled = [0; 2];
        for ((file, part), filled) in files.iter_mut().zip(&mut parts).zip(&mut filled) {
            while *filled < PART {
                match file.read(&mut part[*filled..])? {
                    0 => break,
                    more => *filled += more,
                }
            }
        }
        if filled[0] != filled[1] || parts[0][..filled[0]] != parts[1][..filled[1]] {
            return Ok(false);
        }
        if filled[0] < PART {
            return Ok(true);
        }
    }
}

/// A file in the Trash.
#[derive(Clone, Debug, PartialEq)]
pub struct Trashed {
    pub photo: u32,
    pub was: PathBuf,
    pub now: PathBuf,
    /// Tells it from any other file that may be there by the time it's put back.
    stamp: Stamp,
}

/// Finds what's rejected in a source, or in the library.
pub fn collect(shared: &Shared, source: Option<i64>) -> Result<Rejects> {
    let online: HashMap<i64, Reach> = shared.online.read().unwrap().clone();
    let (sources, rejected) = {
        let reader = shared.reader.lock().unwrap();
        let mut sources = reader.sources()?;
        sources.retain(|s| covers(source, s));
        let mut photos = HashSet::new();
        for source in &sources {
            photos.extend(reader.photos_in(source)?);
        }
        photos.retain(|&photo| shared.marks.get(photo).flag() == Flag::Reject);
        let copies = |photo| Ok((photo, reader.files(photo)?));
        let rejected: Result<Vec<_>> = photos.into_iter().map(copies).collect();
        (sources, rejected?)
    };
    let mut found = Rejects::default();
    for (photo, copies) in rejected {
        let (all, mut going) = (copies.len(), 0);
        for (volume, path, stamp) in copies {
            let Some(Reach::Mounted(mount)) = online.get(&volume) else {
                continue;
            };
            if !sources.iter().any(|s| s.contains(volume, &path)) {
                continue;
            }
            let full = mount.join(&path);
            let file = File {
                photo,
                volume,
                path,
                full,
                stamp,
                stays: None,
            };
            if file.is_unchanged() {
                going += 1;
                let parts = file.companions(shared, mount)?;
                found.add(file, parts);
            }
        }
        match going {
            0 => found.out_of_reach += 1,
            _ => {
                found.photos += 1;
                found.elsewhere += (going < all) as u32;
            }
        }
    }
    found.files.sort_unstable_by(|a, b| a.full.cmp(&b.full));
    Ok(found)
}

/// Finds files of some photos that are on the same drive again, in a source, in
/// the library, or anywhere.
pub fn collect_extra(shared: &Shared, source: Option<i64>, photos: &[u32]) -> Result<Rejects> {
    let online: HashMap<i64, Reach> = shared.online.read().unwrap().clone();
    let papers = {
        let reader = shared.reader.lock().unwrap();
        let mut sources = reader.sources()?;
        sources.retain(|s| covers(source, s));
        let mut papers = reader.papers(&photos.iter().copied().collect())?;
        papers.retain(|paper| {
            let mut sources = sources.iter();
            sources.any(|source| source.contains(paper.volume, &paper.path))
        });
        papers
    };
    let mut found = Rejects {
        are_extra: true,
        ..Rejects::default()
    };
    let mut seen = HashSet::new();
    for (copy, kept) in extra_copies(&papers) {
        let Some(Reach::Mounted(mount)) = online.get(&copy.volume) else {
            continue;
        };
        let stamp = |paper: &Paper| Stamp {
            size: paper.size,
            modified: paper.modified,
        };
        let file = File {
            photo: copy.photo,
            volume: copy.volume,
            path: copy.path.clone(),
            full: mount.join(&copy.path),
            stamp: stamp(copy),
            stays: Some((mount.join(&kept.path), stamp(kept))),
        };
        if file.is_unchanged() {
            found.photos += u32::from(seen.insert(copy.photo));
            let parts = file.companions(shared, mount)?;
            found.add(file, parts);
        }
    }
    Ok(found)
}

/// Moves files to the Trash, and returns those that made it there. Leaves out
/// what isn't rejected any more, or has changed since the user was asked, and
/// extra copies that aren't quite the same.
pub fn put(shared: &Shared, rejects: &Rejects) -> Vec<Trashed> {
    let mut trashed = Vec::new();
    let mut problems = Problems::default();
    let mut progress = Progress {
        name: "the Trash".into(),
        done: 0,
        total: rejects.files(),
        failed: 0,
    };
    for file in &rejects.files {
        if shared.closing() {
            break;
        }
        shared.status.lock().unwrap().trash = Some(progress.clone());
        (shared.changed)();
        progress.done += 1;
        if !file.may_go(shared) {
            continue;
        }
        match to_trash(&file.full) {
            Ok(now) => trashed.push(Trashed {
                photo: file.photo,
                was: file.full.clone(),
                now,
                stamp: file.stamp,
            }),
            Err(error) => problems.add(error),
        }
    }
    shared.status.lock().unwrap().trash = None;
    let gone: HashSet<&Path> = trashed.iter().map(|t| t.was.as_path()).collect();
    let files = rejects.files.iter();
    let files = files.filter(|file| gone.contains(file.full.as_path()));
    if let Err(error) = forget(shared, files) {
        shared.report(&error);
    }
    problems.report(shared, "moved to the Trash");
    trashed
}

/// Takes files out of the catalog, without waiting for a scan to miss them. The
/// photos stay known because they're marked, and so do their edits.
fn forget<'a>(shared: &Shared, files: impl Iterator<Item = &'a File>) -> Result<()> {
    let mut catalog = shared.catalog.lock().unwrap();
    let photos = catalog.transaction(|catalog| {
        let mut photos = Vec::new();
        for file in files {
            photos.extend(catalog.forget(file.volume, &file.path)?);
        }
        Ok(photos)
    })?;
    shared.check_kept(&catalog, &photos)?;
    drop(catalog);
    shared.rebuild_view();
    shared.update_sources()
}

/// Moves files from the Trash to where they were, and returns how many. They
/// show up again once their folder has been read.
pub fn put_back(shared: &Shared, import: &Sender<Message>, files: &[Trashed]) -> u32 {
    let mut problems = Problems::default();
    let mut folders = HashSet::new();
    let mut done = 0;
    for file in files {
        match move_back(file) {
            Ok(()) => {
                done += 1;
                folders.extend(file.was.parent());
            }
            Err(error) => problems.add(error),
        }
    }
    let folders = folders.into_iter().map(Path::to_owned).collect();
    let _ = import.send(Message::Restored(folders));
    problems.report(shared, "put back");
    done
}

fn move_back(file: &Trashed) -> Result<()> {
    let name = file.was.file_name().unwrap_or_default().display();
    ensure!(
        is_like(&file.now, file.stamp),
        "{name} isn't in the Trash any more"
    );
    if let Some(folder) = file.was.parent() {
        std::fs::create_dir_all(folder)?;
    }
    match rename_new(&file.now, &file.was) {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            bail!("there's another {name} in its place now")
        }
        moved => moved.with_context(|| format!("{name} can't leave the Trash")),
    }
}

/// Moves a file, but never onto another one.
pub(crate) fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let text = |path: &Path| CString::new(path.as_os_str().as_bytes());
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

/// Returns where the file is now.
fn to_trash(path: &Path) -> Result<PathBuf> {
    let file = std::fs::File::open(path);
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

fn is_at(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let number = |info: &std::fs::Metadata| (info.dev(), info.ino());
    let (is, there) = (file.metadata(), path.symlink_metadata());
    matches!((&is, &there), (Ok(is), Ok(there)) if number(is) == number(there))
}

/// Where an open file is, also after it was moved.
fn place_of(file: &std::fs::File) -> Option<PathBuf> {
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

/// Counts what went wrong, and remembers the first reason.
#[derive(Default)]
struct Problems {
    count: u32,
    first: Option<anyhow::Error>,
}

impl Problems {
    fn add(&mut self, error: anyhow::Error) {
        self.count += 1;
        self.first.get_or_insert(error);
    }

    fn report(self, shared: &Shared, what: &str) {
        if let Some(error) = self.first {
            shared.report(&error.context(match self.count {
                1 => format!("One file couldn't be {what}"),
                n => format!("{n} files couldn't be {what}"),
            }));
        }
    }
}
