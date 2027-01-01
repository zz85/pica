//! What the grid shows.

use crate::{Bits, Times, map::Spots};
use pica_library::{Place, Stack, View};
use std::{collections::HashMap, sync::Arc};

/// Photos in the order they're shown, and what to show with them.
#[derive(Clone, Default)]
pub struct List {
    pub photos: Arc<[u32]>,
    /// Width divided by height of each. All are square if there are none.
    pub shapes: Arc<[f32]>,
    /// Which part to show if photos are squares. The middle if there's none, and of all
    /// of them if the list is empty.
    pub parts: Arc<[Option<Place>]>,
    /// What each stands for. Nothing but itself if there are none.
    pub stacks: Arc<[Stack]>,
    /// How long each video is, in seconds, by its number. Zero if that's not known.
    pub videos: Arc<HashMap<u32, f32>>,
    /// The first position of each section, which get a heading in rows.
    pub sections: Arc<[u32]>,
    pub captions: Option<Captions>,
    /// The latitude and longitude of where each photo was taken, or NaN.
    pub spots: Arc<[(f32, f32)]>,
    /// What to say about photos below the mouse on the map.
    pub together: Option<Together>,
    /// When each photo was taken, and how much it says. See [`Times`].
    pub taken: Arc<[i64]>,
    pub oldest_first: bool,
    pub worth: Arc<[u32]>,
    /// What to call sections on the timeline. The title goes wherever there's
    /// room, the detail only where the section itself has it.
    pub names: Option<Captions>,
    /// What to say about a photo below the mouse there.
    pub details: Option<Captions>,
    /// Photos that could go, by their number, if the user agrees.
    pub doubtful: Arc<Bits>,
    /// What to write on photos.
    pub remarks: Option<Remarks>,
}

/// Finds what to write above a section, or below a photo that has a caption.
/// Only asked for what's in view.
pub type Captions = Arc<dyn Fn(u32) -> Caption>;

/// The same for photos that are shown as one, given all of their positions.
pub type Together = Arc<dyn Fn(&[u32]) -> Caption>;

/// The same for what's written on a photo, given its number.
pub type Remarks = Arc<dyn Fn(u32) -> Option<Remark>>;

/// A word or two about a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Remark {
    pub words: &'static str,
    /// It says that the photo stays. Nobody has to read that on one that's rejected.
    pub stays: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caption {
    pub title: String,
    pub detail: String,
}

impl List {
    pub(crate) fn times(&self) -> Times {
        Times {
            photos: self.photos.clone(),
            taken: self.taken.clone(),
            oldest_first: self.oldest_first,
            worth: self.worth.clone(),
            shapes: self.shapes.clone(),
        }
    }

    pub(crate) fn spots(&self) -> Spots {
        Spots {
            photos: self.photos.clone(),
            at: self.spots.clone(),
            worth: self.worth.clone(),
            shapes: self.shapes.clone(),
        }
    }
}

/// Without any words.
impl From<&View> for List {
    fn from(view: &View) -> Self {
        Self {
            photos: view.photos.clone(),
            shapes: view.shapes.clone(),
            parts: view.parts.clone(),
            stacks: view.stacks.clone(),
            videos: view.videos.clone(),
            sections: view.events.iter().map(|event| event.first).collect(),
            captions: None,
            spots: view.spots.clone(),
            together: None,
            taken: view.taken.clone(),
            oldest_first: view.oldest_first,
            worth: view.worth.clone(),
            names: None,
            details: None,
            doubtful: Arc::default(),
            remarks: None,
        }
    }
}

impl From<Arc<[u32]>> for List {
    fn from(photos: Arc<[u32]>) -> Self {
        Self {
            photos,
            ..Self::default()
        }
    }
}
