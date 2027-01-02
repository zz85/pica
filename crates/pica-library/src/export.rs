//! Saves finished photos and collages of them as new files, for anywhere outside of
//! Pica.

use crate::{
    drafts,
    edits::shrink,
    library::{Progress, Shared},
    log::{Line, Topic},
    media, priority,
    stats::Measure,
    transfers,
};
use anyhow::{Context, Result};
use pica_edit::{
    Developer, Edit, Original, Pixels,
    collage::{Design, LONGEST, Piece},
    paper::Words,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, AtomicUsize, Ordering},
        mpsc::Receiver,
    },
    thread,
    time::Instant,
};

/// Each needs a few hundred megabytes for a large photo.
const WORKERS: usize = 3;
pub(crate) const SPARE: u64 = 1 << 30;

/// The longest side of a collage, in pixels. Between the two, it follows from how
/// large the photos are, unless the user wants a certain one.
const SMALLEST: f64 = 3000.0;
const LARGEST: f64 = 8192.0;

/// How to save photos for other programs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recipe {
    pub format: Format,
    /// Limit for the longest side in pixels.
    pub longest: Option<u32>,
    pub quality: Quality,
    pub says: Says,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    #[default]
    Jpeg,
    Heic,
    Png,
    /// The file itself, without edits. Nothing else in the recipe matters then.
    Original,
}

impl Format {
    /// Whether files like that can be made here. Libraries find out once they're open.
    pub fn is_here(self) -> bool {
        self != Self::Heic || media::writes_heic()
    }

    /// What Apple calls it.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Jpeg => "public.jpeg",
            Self::Heic => "public.heic",
            Self::Png => "public.png",
            Self::Original => "public.image",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPEG",
            Self::Heic => "HEIC",
            Self::Png => "PNG",
            Self::Original => "Original",
        }
    }

    /// The first is for new files.
    fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Heic => &["heic"],
            Self::Png => &["png"],
            Self::Original => &[],
        }
    }

    fn is_of(self, path: &Path) -> bool {
        let is = |extension: &std::ffi::OsStr| {
            let mut own = self.extensions().iter();
            own.any(|own| extension.eq_ignore_ascii_case(own))
        };
        path.extension().is_some_and(is)
    }
}

/// How much smaller than it could be a file may get at the cost of its looks. PNG
/// keeps everything.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Best,
    #[default]
    High,
    Small,
}

impl Quality {
    pub fn value(self) -> f64 {
        match self {
            Self::Best => 0.98,
            Self::High => 0.92,
            Self::Small => 0.7,
        }
    }
}

/// What a file says about the photo in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Says {
    #[default]
    Everything,
    /// Not where it was taken.
    NoPlace,
    Nothing,
}

/// Photos that are ready to go on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copied {
    /// They stay until something else is copied. None if there was a problem.
    pub files: Vec<PathBuf>,
    /// What's in the file, if it's only one, and what kind of picture it is.
    pub picture: Option<(&'static str, Vec<u8>)>,
}

/// Where in the library the files are that were last copied.
const COPIED: &str = "copied";

pub struct Order {
    pub what: What,
    pub folder: PathBuf,
}

pub enum What {
    Photos {
        photos: Vec<u32>,
        recipe: Recipe,
    },
    /// For the clipboard. The folder is the library's.
    Copies {
        photos: Vec<u32>,
        recipe: Recipe,
    },
    Collage(Collage),
    /// A small picture of a draft.
    Preview(Collage, i64),
}

/// One picture of several photos.
pub struct Collage {
    pub photos: Vec<u32>,
    pub design: Design,
    /// Where they are, by their places in `photos`.
    pub pieces: Vec<(usize, Piece)>,
    /// What stands below some of them.
    pub captions: Vec<(usize, String)>,
    /// Draw a title and a caption that fit an area.
    pub letters: Letters,
    pub caption: Letters,
    /// The draft that it is, if it's kept.
    pub draft: Option<i64>,
}

type Letters = fn(&str, (f64, f64)) -> Option<Words>;

pub fn run(shared: &Shared, inbox: Receiver<Order>) {
    priority::loading();
    media::get_ready();
    while let Ok(order) = inbox.recv() {
        if shared.closing() {
            return;
        }
        let Order { what, folder } = order;
        if let What::Preview(collage, id) = what {
            // There's something else to see without it, and it can be made later.
            if let Err(error) = drafts::draw(shared, &collage, id) {
                let why = format!("{error:#}");
                shared
                    .stats
                    .log
                    .add(Line::new(Topic::App, "No picture", why));
            }
            shared.drafts.end();
            (shared.changed)();
            continue;
        }
        let failed = std::fs::create_dir_all(&folder)
            .with_context(|| format!("Can't save in {}", folder.display()));
        let failed = failed.and_then(|()| match &what {
            What::Photos { photos, recipe } => {
                let (_, problem) = export_all(shared, photos, &folder, recipe);
                problem.map_or(Ok(()), |(error, failed)| {
                    Err(error.context(lost(failed, "exported")))
                })
            }
            What::Copies { photos, recipe } => copy(shared, photos, &folder, recipe),
            What::Collage(collage) => make(shared, collage, &folder)
                .and_then(|path| {
                    *shared.made.lock().unwrap() = Some(path.clone());
                    let draft = collage.draft.and_then(|id| shared.drafts.saved(id, path));
                    let mut catalog = shared.catalog.lock().unwrap();
                    draft.map_or(Ok(()), |draft| {
                        catalog.transaction(|catalog| catalog.set_collage(&draft))
                    })
                })
                .context("The collage couldn't be saved"),
            What::Preview(..) => Ok(()),
        });
        shared.status.lock().unwrap().export = None;
        (shared.changed)();
        if let Err(error) = failed {
            shared.report(&error);
        }
    }
}

fn tell(shared: &Shared, folder: &Path, total: usize, done: u32, failed: u32) {
    let name = match folder.strip_prefix(&shared.dir) {
        Ok(copied) if copied == Path::new(COPIED) => "the clipboard".into(),
        _ => folder.file_name().unwrap_or_default().to_string_lossy(),
    };
    shared.status.lock().unwrap().export = Some(Progress {
        name: name.into_owned(),
        done,
        total: total as u32,
        failed,
    });
    (shared.changed)();
}

fn lost(photos: u32, how: &str) -> String {
    match photos {
        1 => format!("One photo couldn't be {how}"),
        n => format!("{n} photos couldn't be {how}"),
    }
}

/// Makes files for the clipboard. Other programs get those and never the originals,
/// so whatever they do with them, the originals stay as they are.
fn copy(shared: &Shared, photos: &[u32], library: &Path, recipe: &Recipe) -> Result<()> {
    let folder = library.join(COPIED);
    // Those from before aren't on the clipboard any more. Everything in there was
    // made here.
    match std::fs::remove_dir_all(&folder) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => std::fs::create_dir(&folder)?,
    }
    let (files, problem) = export_all(shared, photos, &folder, recipe);
    let picture = match (&files[..], recipe.format) {
        ([_], Format::Original) => None,
        ([file], _) if media::is_video(file) => None,
        ([file], format) => Some((format.kind(), std::fs::read(file)?)),
        _ => None,
    };
    *shared.copied.lock().unwrap() = Some(Copied { files, picture });
    match problem {
        Some((error, failed)) => Err(error.context(lost(failed, "copied"))),
        None => Ok(()),
    }
}

/// Returns the new files in the order of the photos, and if there was a problem, the
/// first one and how many photos had one.
fn export_all(
    shared: &Shared,
    photos: &[u32],
    folder: &Path,
    recipe: &Recipe,
) -> (Vec<PathBuf>, Option<(anyhow::Error, u32)>) {
    let progress = |done, failed| tell(shared, folder, photos.len(), done, failed);
    progress(0, 0);
    let (next, done, failed) = (AtomicUsize::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let (problem, saved) = (Mutex::new(None), Mutex::new(Vec::new()));
    thread::scope(|scope| {
        for _ in 0..WORKERS.min(photos.len()) {
            scope.spawn(|| {
                priority::loading();
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&photo) = photos.get(at).filter(|_| !shared.closing()) else {
                        return;
                    };
                    // Getting it from the cloud is timed as a download.
                    let exported = transfers::original(shared, photo).and_then(|original| {
                        let export = || export(shared, photo, &original.file, folder, recipe);
                        shared.stats.time(Measure::Export, export)
                    });
                    match exported {
                        Ok(path) => saved.lock().unwrap().push((at, path)),
                        Err(error) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            problem.lock().unwrap().get_or_insert(error);
                        }
                    }
                    let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                    progress(done, failed.load(Ordering::Relaxed));
                }
            });
        }
    });
    let mut saved = saved.into_inner().unwrap();
    saved.sort();
    let problem = problem.into_inner().unwrap();
    let problem = problem.map(|error| (error, failed.into_inner()));
    (saved.into_iter().map(|(_, path)| path).collect(), problem)
}

fn export(
    shared: &Shared,
    photo: u32,
    path: &Path,
    folder: &Path,
    recipe: &Recipe,
) -> Result<PathBuf> {
    let started = Instant::now();
    let name = path.file_stem().context("no name")?.to_string_lossy();
    if media::is_video(path) {
        let saved = save_copy(folder, &name, path)?;
        let line = Line::new(Topic::App, "Export", name).bytes(saved.metadata()?.len());
        shared.stats.log.add(line.took(started.elapsed()));
        return Ok(saved);
    }
    let edit = shared.edit(photo);
    // Making an untouched JPEG again would only make it worse.
    let is_done = recipe.format.is_of(path)
        && recipe.longest.is_none()
        && recipe.quality != Quality::Small
        && recipe.says == Says::Everything
        && edit.is_none()
        && shared.upscales.of(photo).is_none();
    let (bytes, extension) = if is_done || recipe.format == Format::Original {
        let extension = path.extension().unwrap_or_default();
        (std::fs::read(path)?, extension.to_string_lossy())
    } else {
        let edit = edit.as_deref().cloned().unwrap_or_default();
        let extension = recipe.format.extensions()[0];
        (
            develop(shared, (photo, path), &edit, recipe)?,
            extension.into(),
        )
    };
    let saved = save(folder, &name, &extension, &bytes)?;
    let line = Line::new(Topic::App, "Export", name).bytes(bytes.len() as u64);
    shared.stats.log.add(line.took(started.elapsed()));
    Ok(saved)
}

fn develop(
    shared: &Shared,
    (photo, path): (u32, &Path),
    edit: &Edit,
    recipe: &Recipe,
) -> Result<Vec<u8>> {
    let pixels = shared.best_pixels(photo, path, pica_edit::LARGEST)?;
    let size = edit.frame.size((pixels.width, pixels.height));
    let size = shrink(size, None, recipe.longest.unwrap_or(u32::MAX));
    let developer = shared.darkroom.developer()?;
    let original = shared.load(&developer, photo, &pixels, [edit])?;
    drop(pixels);
    media::export(developer.develop(&original, edit, size)?, path, recipe)
}

impl Collage {
    /// Draws all of it. `open` is told which photo is next, and how large it has to be.
    pub fn draw(
        &self,
        developer: &Developer,
        longest: u32,
        mut open: impl FnMut(u32, u32) -> Result<(Original, Edit)>,
    ) -> Result<Pixels> {
        let (design, scale) = (&self.design, longest as f64);
        let [_, _, width, height] = design.title_place().map(|v| v * scale);
        let title = design
            .has_title()
            .then(|| (self.letters)(design.title.trim(), (width, height)));
        let below = |(at, text): &(usize, String)| {
            let piece = self.pieces.iter().find(|piece| piece.0 == *at)?.1;
            let [_, _, width, height] = piece.caption()?.map(|v| v * scale);
            Some((*at, (self.caption)(text, (width, height))?))
        };
        let below: Vec<(usize, Words)> = self.captions.iter().filter_map(below).collect();
        let words = (title.flatten(), &below[..]);
        let open = |at: usize, longest| open(self.photos[at], longest);
        let words = (words.0.as_ref(), words.1);
        developer.collage(design, &self.pieces, longest, words, open)
    }
}

/// Puts a collage together from the originals, at the size that suits most of them.
fn make(shared: &Shared, collage: &Collage, folder: &Path) -> Result<PathBuf> {
    let started = Instant::now();
    let Collage {
        photos,
        design,
        pieces,
        ..
    } = collage;
    tell(shared, folder, photos.len(), 0, 0);
    let mut sizes = Vec::new();
    for (at, piece) in pieces {
        let photo = photos[*at];
        let own = shared.catalog.lock().unwrap().size(photo)?;
        let size = shared.upscales.of(photo).map(|one| one.size).or(own);
        let edit = shared.edit(photo);
        let frame = edit.map(|edit| edit.frame).unwrap_or_default();
        if let Some(size) = size.map(|size| frame.size(size)) {
            let seen = size.0 as f64 * piece.part.width;
            sizes.push(seen / piece.inside()[2]);
        }
    }
    sizes.sort_by(f64::total_cmp);
    let longest = sizes.get(sizes.len() / 2).copied().unwrap_or(SMALLEST);
    let longest = match design.pixels {
        Some(pixels) => pixels.clamp(1, LONGEST) as f64,
        None => longest.clamp(SMALLEST, LARGEST).round(),
    };

    let developer = shared.darkroom.developer()?;
    let mut done = 0;
    let open = |photo: u32, longest: u32| {
        anyhow::ensure!(!shared.closing(), "Pica was closed");
        let original = transfers::original(shared, photo)?;
        let edit = shared.edit(photo);
        let opened = shared.stats.time(Measure::Export, || {
            let longest = longest.min(pica_edit::LARGEST);
            let pixels = shared.best_pixels(photo, &original.file, longest)?;
            shared.load(&developer, photo, &pixels, edit.as_deref())
        })?;
        done += 1;
        tell(shared, folder, photos.len(), done, 0);
        Ok((opened, edit.as_deref().cloned().unwrap_or_default()))
    };
    let made = collage.draw(&developer, longest as u32, open)?;
    // It says nothing about who took the photos, or where.
    let bytes = media::encode(made, Quality::High.value())?;
    let name = file_name(&design.title, "Collage");
    let path = save(folder, &name, "jpg", &bytes)?;
    let line = Line::new(Topic::App, "Collage", name).bytes(bytes.len() as u64);
    shared.stats.log.add(line.took(started.elapsed()));
    Ok(path)
}

/// Writes a new file. Never replaces one: a number is added instead.
fn save(folder: &Path, name: &str, extension: &str, bytes: &[u8]) -> Result<PathBuf> {
    anyhow::ensure!(
        crate::system::room(folder) > SPARE + bytes.len() as u64,
        "the disk is almost full"
    );
    for path in names(folder, name, extension) {
        let mut file = match File::create_new(&path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        if let Err(error) = file.write_all(bytes) {
            // Ours, and only half of it.
            let _ = std::fs::remove_file(&path);
            return Err(error.into());
        }
        return Ok(path);
    }
    unreachable!("numbers don't run out")
}

/// Copies a file that may be large. On the same disk, that takes no time and no room.
fn save_copy(folder: &Path, name: &str, file: &Path) -> Result<PathBuf> {
    anyhow::ensure!(
        crate::system::room(folder) > SPARE + file.metadata()?.len(),
        "the disk is almost full"
    );
    let extension = file.extension().unwrap_or_default().to_string_lossy();
    // It only gets its name once all of it is there.
    let half = tempfile::Builder::new()
        .prefix(".pica-")
        .tempdir_in(folder)?;
    let copy = half.path().join("copy");
    std::fs::copy(file, &copy)?;
    for path in names(folder, name, &extension) {
        match crate::system::rename_new(&copy, &path) {
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            renamed => renamed?,
        }
        return Ok(path);
    }
    unreachable!("numbers don't run out")
}

/// What a new file can be called, the best name first. Some may be taken.
pub(crate) fn names(folder: &Path, name: &str, extension: &str) -> impl Iterator<Item = PathBuf> {
    (1u64..).map(move |number| {
        folder.join(match number {
            1 => format!("{name}.{extension}"),
            _ => format!("{name} {number}.{extension}"),
        })
    })
}

/// Makes a name for a file out of any words, or takes the other one.
pub(crate) fn file_name(words: &str, other: &str) -> String {
    let name = words.trim().replace(['/', ':'], "-");
    let name = name.trim_start_matches('.').trim();
    // There's only so much room for one.
    let name = name[..name.floor_char_boundary(200)].trim_end();
    if name.is_empty() { other } else { name }.to_owned()
}
