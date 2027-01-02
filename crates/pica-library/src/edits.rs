//! Saves edits, marks and statistics, and gives edited photos new thumbnails.
//!
//! Those are made from the thumbnail of the original, which takes milliseconds
//! and works while the original is on a drive that isn't plugged in.

use crate::{
    catalog::Twin,
    closeup,
    drafts::Draft,
    library::Shared,
    log::{Line, Topic},
    marks::Mark,
    media::{self, Opened},
    priority,
    stats::Measure,
    thumbs::Place,
    versions,
};
use anyhow::{Context, Result, anyhow};
use pica_edit::{Developer, Edit, Gpu, Pixels, looks::Preset};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

pub enum Message {
    Save(Vec<(u32, Arc<Edit>)>),
    Mark(Vec<(u32, Mark)>),
    Link(Vec<Twin>),
    /// Whether photos should never be suggested to go.
    Spare(Vec<u32>, bool),
    /// Whether an idea for an album should never come up again.
    Decline((i64, i64), bool),
    SaveLook(Preset),
    DeleteLook(String),
    Setting(String, String),
    /// This source belongs to the library from now on.
    KeepSource(i64),
    KeepDraft(Arc<Draft>),
    DropDraft(i64),
    /// Answers when everything before it is saved.
    Flush(Sender<()>),
    Quit,
}

/// Statistics are saved this often.
const STATS: Duration = Duration::from_secs(60);
/// A thumbnail someone may still be reading isn't thrown away for this long.
const RETIRED: Duration = Duration::from_secs(5);
/// If less than this is left of a thumbnail after cropping, it's worth opening
/// the original.
const TOO_SMALL: u32 = 360;

#[derive(Default)]
pub struct Darkroom {
    developer: Mutex<Option<Arc<Developer>>>,
    retired: Mutex<VecDeque<(Instant, Place)>>,
}

impl Darkroom {
    /// Starts the GPU when it's first needed.
    pub fn developer(&self) -> Result<Arc<Developer>> {
        let mut developer = self.developer.lock().unwrap();
        if developer.is_none() {
            let format = wgpu::TextureFormat::Rgba8UnormSrgb;
            *developer = Some(Arc::new(Developer::new(&Gpu::new()?, format)));
        }
        developer.clone().context("just made")
    }
}

/// Saves edits in the order they were made.
pub fn run(shared: &Shared, inbox: Receiver<Message>) {
    priority::loading();
    let mut saved = Instant::now();
    let save_stats = || {
        shared.scenes.rest();
        if let Err(error) = shared.stats.save(shared) {
            shared.report(&error.context("The statistics couldn't be saved"));
        }
        Instant::now()
    };
    loop {
        let message = match inbox.recv_timeout(STATS.saturating_sub(saved.elapsed())) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => {
                saved = save_stats();
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let edits = match message {
            Message::Save(edits) => edits,
            Message::Mark(marks) => {
                let saved = shared.catalog.lock().unwrap().transaction(|catalog| {
                    let save = |(photo, mark): &(u32, Mark)| catalog.set_mark(*photo, *mark);
                    marks.iter().try_for_each(save)
                });
                if let Err(error) = saved.context("Your choice couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::Link(twins) => {
                if let Err(error) = link(shared, &twins).context("That couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::Spare(photos, spare) => {
                let mut catalog = shared.catalog.lock().unwrap();
                let saved = catalog.transaction(|catalog| catalog.spare(&photos, spare));
                drop(catalog);
                if let Err(error) = saved.context("Your choice couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::Decline(span, decline) => {
                let saved = shared.catalog.lock().unwrap().decline(span, decline);
                if let Err(error) = saved.context("Your choice couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::SaveLook(look) => {
                let saved = shared.catalog.lock().unwrap().set_look(&look);
                if let Err(error) = saved.context("Your preset couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::DeleteLook(name) => {
                if let Err(error) = shared.catalog.lock().unwrap().delete_look(&name) {
                    shared.report(&error);
                }
                continue;
            }
            Message::Setting(name, value) => {
                let saved = shared.catalog.lock().unwrap().set_setting(&name, &value);
                if let Err(error) = saved.context("Your settings couldn't be saved") {
                    shared.report(&error);
                }
                continue;
            }
            Message::KeepSource(id) => {
                let mut catalog = shared.catalog.lock().unwrap();
                let kept = catalog.transaction(|catalog| {
                    let sources = catalog.sources()?;
                    let source = sources.iter().find(|source| source.id == id);
                    source.map_or(Ok(()), |source| catalog.keep_source(source))
                });
                drop(catalog);
                if let Err(error) = kept {
                    shared.report(&error);
                }
                continue;
            }
            Message::KeepDraft(draft) => {
                let mut catalog = shared.catalog.lock().unwrap();
                let saved = catalog.transaction(|catalog| catalog.set_collage(&draft));
                drop(catalog);
                if let Err(error) = saved.context("Your collage couldn't be kept") {
                    shared.report(&error);
                }
                continue;
            }
            Message::DropDraft(id) => {
                if let Err(error) = shared.catalog.lock().unwrap().delete_collage(id) {
                    shared.report(&error);
                }
                continue;
            }
            Message::Flush(done) => {
                saved = save_stats();
                let _ = done.send(());
                continue;
            }
            Message::Quit => {
                save_stats();
                return;
            }
        };
        let saved = shared.catalog.lock().unwrap().transaction(|catalog| {
            for (photo, edit) in &edits {
                catalog.set_edit(*photo, edit)?;
            }
            Ok(())
        });
        if let Err(error) = saved.context("Your edit couldn't be saved") {
            shared.report(&error);
        }
        let photos: Vec<u32> = edits.iter().map(|e| e.0).collect();
        shared.sharpener.develop(&photos);
    }
}

/// Saves what the user said about versions.
fn link(shared: &Shared, twins: &[Twin]) -> Result<()> {
    let mut catalog = shared.catalog.lock().unwrap();
    catalog.transaction(|catalog| {
        for twin in twins {
            let known = |photo| Ok::<_, anyhow::Error>(catalog.facts_of(photo)?.is_some());
            if known(twin.photo)? && known(twin.other)? {
                catalog.set_twin(*twin)?;
            }
        }
        Ok(())
    })?;
    shared.versions.load(&catalog)?;
    let photos: Vec<u32> = twins.iter().map(|twin| twin.photo).collect();
    versions::share(shared, &mut catalog, &photos)?;
    drop(catalog);
    shared.rebuild_view();
    Ok(())
}

/// A smaller picture of a photo without its edits: the thumbnail, or else the
/// original.
pub fn small(shared: &Shared, photo: u32) -> Result<Pixels> {
    let (thumb, files) = {
        let catalog = shared.catalog.lock().unwrap();
        (catalog.thumbs(photo)?.0, catalog.files(photo)?)
    };
    if let Some(thumb) = thumb {
        return media::open_thumb(&shared.thumbs.read_at(thumb)?);
    }
    let path = shared.on_drive(&files).context("not plugged in")?;
    Ok(media::open(&path, media::THUMB * 2)?.pixels)
}

/// Brings the tiles and thumbnail of a photo in line with its edit. Returns
/// false if there's nothing to make them from yet.
pub fn develop(shared: &Shared, photo: u32) -> Result<bool> {
    loop {
        let edit = shared.edit(photo);
        let (original, before) = shared.catalog.lock().unwrap().thumbs(photo)?;
        let Some(original) = original else {
            return Ok(false);
        };
        let jpeg = shared.thumbs.read_at(original)?;
        let (tiles, thumb) = match &edit {
            None => (media::tiles_of_thumb(&jpeg)?, None),
            Some(edit) => {
                let developed = develop_small(shared, photo, media::open_thumb(&jpeg)?, edit)?;
                let (tiles, thumb) = media::from_pixels(developed)?;
                (tiles, Some(shared.thumbs.append(&thumb)?))
            }
        };

        let catalog = shared.catalog.lock().unwrap();
        // Another edit may have come in meanwhile.
        let current = shared.edit(photo) == edit && catalog.thumbs(photo)?.0 == Some(original);
        if !current || !catalog.set_developed(photo, thumb)? {
            drop(catalog);
            shared.retire(thumb);
            if current {
                // Not saved yet. When it is, this photo is up again.
                return Ok(true);
            }
            continue;
        }
        for (level, tile) in tiles.iter().enumerate() {
            shared.tiles.write(level, photo, tile)?;
        }
        shared.thumbs.set(photo, thumb.or(Some(original)));
        drop(catalog);
        shared.retire(before);
        shared.picture_changed(photo);
        return Ok(true);
    }
}

pub fn develop_small(shared: &Shared, photo: u32, small: Pixels, edit: &Edit) -> Result<Pixels> {
    let mut from = small;
    let (width, height) = edit.frame.size((from.width, from.height));
    if width.min(height) < TOO_SMALL {
        let files = shared.catalog.lock().unwrap().files(photo)?;
        let part = width.min(height) as f32 / media::THUMB as f32;
        let longest = from.width.max(from.height) as f32 / part.max(0.05);
        let original = shared.on_drive(&files);
        if let Some(larger) = original.and_then(|path| media::open(&path, longest as u32).ok()) {
            from = larger.pixels;
        }
    }
    let size = edit.frame.size((from.width, from.height));
    let developer = shared.darkroom.developer()?;
    let original = shared.load(&developer, photo, &from, [edit])?;
    developer.develop(
        &original,
        edit,
        shrink(size, Some(media::THUMB), media::LONGEST),
    )
}

/// A smaller size of the same shape, going by the shortest and longest side.
pub fn shrink((width, height): (u32, u32), shortest: Option<u32>, longest: u32) -> (u32, u32) {
    let (short, long) = (width.min(height) as f32, width.max(height) as f32);
    let scale = shortest.map_or(1.0, |s| s as f32 / short);
    let scale = scale.min(longest as f32 / long).min(1.0);
    let pixels = |length: u32| ((length as f32 * scale).round() as u32).max(1);
    (pixels(width), pixels(height))
}

impl Shared {
    pub fn edit(&self, photo: u32) -> Option<Arc<Edit>> {
        self.edits.read().unwrap().get(&photo).cloned()
    }

    /// Throws a thumbnail away after a while.
    fn retire(&self, place: Option<Place>) {
        let mut retired = self.darkroom.retired.lock().unwrap();
        retired.extend(place.map(|place| (Instant::now(), place)));
        while let Some((_, old)) = retired.pop_front_if(|r| r.0.elapsed() > RETIRED) {
            self.thumbs.free(old);
        }
    }

    /// Throws away what's left when the library closes.
    pub fn free_retired(&self) {
        for (_, place) in self.darkroom.retired.lock().unwrap().drain(..) {
            self.thumbs.free(place);
        }
    }

    /// Opens a photo without its edits, or a larger version of it if the user wanted one.
    /// Gets the thumbnail if that's asked for, or if the original can't be reached. One
    /// that's in the cloud is as good.
    pub fn open_photo(&self, photo: u32, longest: Option<u32>) -> Result<Opened> {
        let mut opened = self.open_picture(photo, longest)?;
        if self.edit(photo).is_some_and(|edit| edit.is_blurred()) {
            // It's still worth seeing without that.
            opened.scene = self.scene(photo).ok().flatten();
        }
        Ok(opened)
    }

    fn open_picture(&self, photo: u32, longest: Option<u32>) -> Result<Opened> {
        let (path, files, thumb, size, private) = {
            let reader = self.reader.lock().unwrap();
            let files = reader.files(photo)?;
            let path = longest.and_then(|_| self.on_drive(&files));
            let mut spots = reader.spots(photo)?.into_iter();
            // Nor what the user wants to be rid of.
            let private = spots.any(|spot| spot.hidden || spot.trashed);
            let (thumb, size) = (reader.thumbs(photo)?.0, reader.size(photo)?);
            (path, files, thumb, size, private)
        };
        if let Some(longest) = longest
            && let Some((file, _)) = self.upscales.find(photo)
        {
            let started = Instant::now();
            match media::open(&file, longest) {
                Ok(opened) => {
                    // To see the difference. What's far away isn't worth the time.
                    let own = match &path {
                        Some(path) => media::open(path, longest).ok().map(|own| own.pixels),
                        None => self.closeups.open(&files, longest),
                    };
                    let (w, h) = (opened.pixels.width, opened.pixels.height);
                    let words = format!("A larger version, {w} × {h}");
                    let line = Line::new(Topic::App, "Disk", words);
                    self.stats.log.add(line.took(started.elapsed()));
                    return Ok(Opened { own, ..opened });
                }
                Err(error) => {
                    // Somebody has been in the library's folder.
                    let why = format!("{} is gone. {error:#}", file.display());
                    self.stats
                        .log
                        .add(Line::new(Topic::Problem, "Upscale", why));
                    self.upscales.forget(&[photo]);
                }
            }
        }
        let opened = match (&path, longest) {
            (Some(path), Some(longest)) => {
                let started = Instant::now();
                media::open(path, longest).inspect(|opened| {
                    let took = started.elapsed();
                    self.stats.note(Measure::OpenDrive, took);
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let (w, h) = (opened.pixels.width, opened.pixels.height);
                    let line = Line::new(Topic::App, "Disk", format!("{name}, {w} × {h}"));
                    self.stats.log.add(line.took(took));
                })
            }
            (None, None) if thumb.is_some() => Err(anyhow!("not asked for")),
            _ => closeup::open(self, &files, longest, size, private),
        };
        let (thumb, why) = match (opened, thumb) {
            (Ok(opened), _) => return Ok(opened),
            (Err(why), None) => return Err(why),
            (Err(why), Some(thumb)) => (thumb, why),
        };
        let pixels = self.stats.time(Measure::OpenThumb, || {
            media::open_thumb(&self.thumbs.read_at(thumb).context(why)?)
        })?;
        // What's only in the cloud has no known size.
        let full = size.unwrap_or((pixels.width, pixels.height));
        Ok(Opened {
            full: self.upscales.of(photo).map_or(full, |larger| larger.size),
            pixels,
            original: false,
            own: None,
            scene: None,
        })
    }
}
