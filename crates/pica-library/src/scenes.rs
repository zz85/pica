//! Finds out how near everything in a photo is, for edits that blur what isn't in focus,
//! and keeps that.

use crate::{
    edits,
    library::Shared,
    log::{Line, Topic},
    subject,
    subject::Subject,
    system::HAS_VISION,
};
use anyhow::Result;
use pica_edit::{Developer, Edit, Original, Pixels, Scene};
use pica_models::{Gauge, files::Model};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// How many cores the model may use.
const THREADS: usize = 4;
/// It takes a tenth of a second to open, and then needs memory, so it's closed when nobody
/// has needed it for this long.
const RESTS: Duration = Duration::from_secs(20);
/// Of what a subject has in it, this part is further away. Some of it is what's behind it.
const FURTHER: f32 = 0.6;

#[derive(Default)]
pub struct Scenes(Mutex<Option<(Gauge, Instant)>>);

impl Scenes {
    /// Lets go of the model, if nobody needs it.
    pub fn rest(&self) {
        if let Ok(mut open) = self.0.try_lock()
            && open.as_ref().is_some_and(|open| open.1.elapsed() > RESTS)
        {
            *open = None;
        }
    }
}

impl Shared {
    /// How near everything in a photo is before any edit. None if there's no model that
    /// could tell, and nobody has asked while there was one.
    pub fn scene(&self, photo: u32) -> Result<Option<Arc<Scene>>> {
        let known = self.reader.lock().unwrap().scene(photo)?;
        if known.is_some() || !self.models.is_ready(Model::Depth) {
            return Ok(known.map(Arc::new));
        }
        let mut open = self.scenes.0.lock().unwrap();
        // Somebody else may have asked at the same time.
        if let Some(known) = self.reader.lock().unwrap().scene(photo)? {
            return Ok(Some(Arc::new(known)));
        }
        let started = Instant::now();
        let small = edits::small(self, photo)?;
        let (gauge, used) = match &mut *open {
            Some(open) => open,
            none => none.insert((Gauge::open(&self.models.folder, THREADS)?, started)),
        };
        let depth = gauge.measure(&small)?;
        *used = Instant::now();
        // Without one, it's whatever is in the middle.
        let middle = Subject {
            x: 0.3,
            y: 0.3,
            width: 0.4,
            height: 0.4,
            people: false,
        };
        let about = self.subject(photo).ok().flatten().unwrap_or(middle);
        let area = (about.x, about.y, about.width, about.height);
        let subject = depth.within(area, FURTHER);
        let scene = Scene { depth, subject };
        let line = Line::new(Topic::App, "Depth", "How near things are in a photo");
        self.stats.log.add(line.took(started.elapsed()));
        drop(open);
        self.catalog.lock().unwrap().set_scene(photo, &scene)?;
        Ok(Some(Arc::new(scene)))
    }

    /// What a photo is of before any edit.
    fn subject(&self, photo: u32) -> Result<Option<Subject>> {
        let Some(thumb) = self.reader.lock().unwrap().thumbs(photo)?.0 else {
            return Ok(None);
        };
        let faces = match HAS_VISION {
            true => Vec::new(),
            false => self
                .faces
                .clear(photo)
                .into_iter()
                .map(|face| face.0)
                .collect(),
        };
        subject::find(&self.thumbs.read_at(thumb)?, &faces)
    }

    /// Prepares a photo for some edits. If one of them blurs it, it has to be known how near
    /// everything is.
    pub fn load<'a>(
        &self,
        developer: &Developer,
        photo: u32,
        pixels: &Pixels,
        edits: impl IntoIterator<Item = &'a Edit>,
    ) -> Result<Original> {
        let mut original = developer.load(pixels)?;
        if edits.into_iter().any(Edit::is_blurred)
            && let Some(scene) = self.scene(photo)?
        {
            developer.sound(&mut original, &scene);
        }
        Ok(original)
    }
}
