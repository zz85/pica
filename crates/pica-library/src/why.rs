//! Why a photo could go, or stays although others like it could.
//!
//! It's only what was compared or measured when that was decided, and nothing that
//! was found afterwards to make it sound better.

use crate::marks::{Flag, Mark};

/// Something that speaks for one photo and against another, or against a photo by
/// itself. Which way round is in [`Verdict::goes`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Why {
    /// How many pixels it has, and how many the other one has.
    Pixels(u64, u64),
    /// The same for the bytes of their files.
    Bytes(u64, u64),
    /// Only the better one still has what a camera wrote into it.
    Camera,
    /// Only the better one is in the format that phones take photos in.
    Heic,
    /// Only the better one is somewhere else, too.
    Elsewhere,
    /// What the user thinks of the better one.
    Picked,
    Starred,
    Edited,
    /// It's a favorite in the cloud, or in an album.
    Liked,
    Looks,
    Faces,
    Sharp,
    /// There's nothing to choose between them, and one is enough.
    Alike,

    /// Hardly anything is brighter than black.
    Dark,
    /// Light and dark are nearly the same.
    Flat,
    /// Not even the sharpest part is sharp.
    Blurry,
    /// It's called a screenshot.
    Named,
    /// It has as many pixels as a screen, and nothing from a camera.
    Screen,
    /// It looks like something to look up later: a receipt, a page.
    Paper,

    /// The same file is in two folders: the one that could go, and the one that stays.
    Extra(String, String),
    /// The first folder is called like one for copies.
    Aside,
    /// The first folder is in more others.
    Deeper,

    /// It shows something that the better ones don't.
    Another,
    /// The user has said that it stays.
    Kept,
    /// Nobody knows how many pixels it has, and its file isn't smaller.
    Unsure,
}

/// What was decided about a photo, and why.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Verdict {
    /// Whether it could go. If not, others could because of it.
    pub goes: bool,
    /// What counted most comes first. There's always something.
    pub why: Vec<Why>,
    /// What the one is called that stays instead.
    pub other: Option<String>,
}

impl Why {
    /// The same, seen from the other photo.
    fn turned(&self) -> Self {
        match self {
            Self::Pixels(own, other) => Self::Pixels(*other, *own),
            Self::Bytes(own, other) => Self::Bytes(*other, *own),
            same => same.clone(),
        }
    }

    /// What the user thinks of a photo that they like.
    pub(crate) fn liked(mark: Mark) -> Self {
        match mark.stars() {
            _ if mark.flag() == Flag::Pick => Self::Picked,
            1.. => Self::Starred,
            0 if mark.is_edited() => Self::Edited,
            0 => Self::Liked,
        }
    }
}

impl Verdict {
    pub(crate) fn goes(why: Vec<Why>, other: Option<&str>) -> Self {
        Self {
            goes: true,
            why,
            other: other.map(str::to_owned),
        }
    }

    /// For one that stays because of what these don't have.
    pub(crate) fn stays<'a>(losers: impl IntoIterator<Item = &'a Self>, or: Why) -> Self {
        let mut why: Vec<Why> = Vec::new();
        for one in losers.into_iter().flat_map(|loser| &loser.why) {
            let is_known = |own: &Why| std::mem::discriminant(own) == std::mem::discriminant(one);
            if !why.iter().any(is_known) {
                why.push(one.turned());
            }
        }
        // Next to a reason, that's none.
        if why.len() > 1 {
            why.retain(|own| *own != Why::Alike);
        }
        if why.is_empty() {
            why.push(or);
        }
        Self {
            goes: false,
            why,
            other: None,
        }
    }
}
