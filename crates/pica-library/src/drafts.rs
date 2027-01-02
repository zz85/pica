//! Collages that aren't only pictures: the user can open them again and change them.
//!
//! Each has a small picture of what it looks like. Those are only for show, so they're
//! files next to the catalog, and made again if one is missing.

use crate::{
    catalog::Catalog,
    edits,
    export::{Collage, Quality},
    library::Shared,
    media,
};
use anyhow::{Context, Result};
use std::{
    path::PathBuf,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU32, Ordering},
    },
};

/// The longest side of those pictures, in pixels.
const PREVIEW: u32 = 512;

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    /// When it was started, in milliseconds since 1970.
    pub id: i64,
    pub title: String,
    /// When something about it was changed last.
    pub changed: i64,
    /// Those on it, in no particular order.
    pub photos: Vec<u32>,
    /// Everything about it. Only the app can read that.
    pub state: String,
    /// Where it was saved last as a picture for others.
    pub file: Option<PathBuf>,
    /// A small picture of it.
    pub preview: Option<PathBuf>,
}

/// All of them, the one that was changed last first.
pub struct Drafts {
    /// Only has small pictures of them.
    folder: PathBuf,
    all: RwLock<Vec<Arc<Draft>>>,
    /// Small pictures that are being made.
    drawing: AtomicU32,
}

impl Drafts {
    pub fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            all: RwLock::default(),
            drawing: AtomicU32::new(0),
        }
    }

    /// Reads them, and removes small pictures of those that are gone.
    pub fn load(&self, catalog: &Catalog) -> Result<()> {
        let mut all = catalog.collages()?;
        for file in std::fs::read_dir(&self.folder).into_iter().flatten() {
            let path = file?.path();
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            // Other files aren't Pica's.
            let Some((id, changed)) = name.split_once('-') else {
                continue;
            };
            let (Ok(id), Ok(changed)) = (id.parse::<i64>(), changed.parse::<i64>()) else {
                continue;
            };
            match all.iter_mut().find(|draft| draft.id == id) {
                Some(draft) if draft.changed == changed => draft.preview = Some(path),
                _ => std::fs::remove_file(&path)?,
            }
        }
        *self.all.write().unwrap() = all.into_iter().map(Arc::new).collect();
        Ok(())
    }

    pub fn all(&self) -> Vec<Arc<Draft>> {
        self.all.read().unwrap().clone()
    }

    /// Takes note of one. It keeps its file and its small picture, unless it brings
    /// others. Returns it as it is now.
    pub fn keep(&self, mut draft: Draft) -> Arc<Draft> {
        draft.photos.sort_unstable();
        let mut all = self.all.write().unwrap();
        if let Some(at) = all.iter().position(|other| other.id == draft.id) {
            let before = all.remove(at);
            draft.file = draft.file.or_else(|| before.file.clone());
            draft.preview = draft.preview.or_else(|| before.preview.clone());
        }
        let draft = Arc::new(draft);
        let at = all.partition_point(|other| other.changed > draft.changed);
        all.insert(at, draft.clone());
        draft
    }

    pub fn forget(&self, id: i64) {
        self.all.write().unwrap().retain(|draft| draft.id != id);
    }

    /// Whether a photo is on one of them.
    pub fn has(&self, photo: u32) -> bool {
        let all = self.all.read().unwrap();
        all.iter().any(|draft| draft.photos.contains(&photo))
    }

    /// Changes one, if it's still there.
    fn change(&self, id: i64, change: impl FnOnce(&mut Draft)) -> Option<Arc<Draft>> {
        let mut all = self.all.write().unwrap();
        let draft = all.iter_mut().find(|draft| draft.id == id)?;
        change(Arc::make_mut(draft));
        Some(draft.clone())
    }

    /// Remembers where one was saved.
    pub fn saved(&self, id: i64, file: PathBuf) -> Option<Arc<Draft>> {
        self.change(id, |draft| draft.file = Some(file))
    }

    pub fn begin(&self) {
        self.drawing.fetch_add(1, Ordering::Relaxed);
    }

    pub fn end(&self) {
        self.drawing.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn is_drawing(&self) -> bool {
        self.drawing.load(Ordering::Relaxed) > 0
    }
}

/// Makes a small picture of one, from thumbnails.
pub fn draw(shared: &Shared, collage: &Collage, id: i64) -> Result<()> {
    let drafts = &shared.drafts;
    let changed = {
        let all = drafts.all.read().unwrap();
        let draft = all.iter().find(|draft| draft.id == id);
        draft.context("it's gone")?.changed
    };
    let developer = shared.darkroom.developer()?;
    let made = collage.draw(&developer, PREVIEW, |photo, _| {
        let pixels = edits::small(shared, photo)?;
        let edit = shared.edit(photo).as_deref().cloned();
        let original = shared.load(&developer, photo, &pixels, &edit)?;
        Ok((original, edit.unwrap_or_default()))
    })?;
    std::fs::create_dir_all(&drafts.folder)?;
    // With another name each time, nobody shows an old one.
    let path = drafts.folder.join(format!("{id}-{changed}.jpg"));
    std::fs::write(&path, media::encode(made, Quality::High.value())?)?;
    let mut before = None;
    let kept = drafts.change(id, |draft| before = draft.preview.replace(path.clone()));
    let old = match kept {
        Some(_) => before.filter(|before| *before != path),
        // It was removed meanwhile.
        None => Some(path),
    };
    if let Some(old) = old {
        std::fs::remove_file(old)?;
    }
    Ok(())
}

/// Those with a photo that's hidden everywhere are left out.
pub fn seen(shared: &Shared, with_hidden: bool) -> Vec<Arc<Draft>> {
    let mut all = shared.drafts.all();
    if !with_hidden {
        let columns = shared.columns.read().unwrap();
        let is_hidden = |photo: &u32| {
            let photo = *photo as usize;
            let is_somewhere = columns.places.get(photo).is_some_and(|places| *places > 0);
            is_somewhere && !columns.shown.get(photo).is_some_and(|shown| *shown)
        };
        all.retain(|draft| !draft.photos.iter().any(is_hidden));
    }
    all
}
