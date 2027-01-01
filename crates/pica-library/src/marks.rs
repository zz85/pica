//! What the user thinks of photos: stars, picks and rejects. And which of them
//! to show.

use std::sync::{
    OnceLock,
    atomic::{AtomicU8, Ordering},
};

/// Whether to keep a photo, as far as the user has decided.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Flag {
    #[default]
    Undecided,
    Pick,
    Reject,
}

/// Everything about a photo that's shown on it in the grid, in one byte.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub struct Mark(u8);

impl Mark {
    pub const MOST_STARS: u8 = 5;
    // Bits. The grid's shader knows them, too.
    const STARS: u8 = 7;
    const PICK: u8 = 8;
    const REJECT: u8 = 16;
    const EDITED: u8 = 32;

    pub fn stars(self) -> u8 {
        self.0 & Self::STARS
    }

    pub fn flag(self) -> Flag {
        match self.0 & (Self::PICK | Self::REJECT) {
            Self::PICK => Flag::Pick,
            0 => Flag::Undecided,
            _ => Flag::Reject,
        }
    }

    /// Whether anything was done to the photo.
    pub fn is_edited(self) -> bool {
        self.0 & Self::EDITED != 0
    }

    pub fn with_stars(self, stars: u8) -> Self {
        Self(self.0 & !Self::STARS | stars.min(Self::MOST_STARS))
    }

    pub fn with_flag(self, flag: Flag) -> Self {
        let bit = match flag {
            Flag::Undecided => 0,
            Flag::Pick => Self::PICK,
            Flag::Reject => Self::REJECT,
        };
        Self(self.0 & !(Self::PICK | Self::REJECT) | bit)
    }

    pub fn bits(self) -> u8 {
        self.0
    }

    /// Just what the user said, which is all that has to be saved.
    pub(crate) fn said(self) -> Self {
        Self(self.0 & !Self::EDITED)
    }
}

impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}* {:?}", self.stars(), self.flag())?;
        f.write_str(if self.is_edited() { " edited" } else { "" })
    }
}

const PART: usize = 1 << 16;
const PARTS: usize = 1 << 10;

/// The marks of all photos. Reading never waits, so the grid can look at every
/// photo in view for every frame.
pub struct Marks([OnceLock<Box<[AtomicU8]>>; PARTS]);

impl Default for Marks {
    fn default() -> Self {
        Self([const { OnceLock::new() }; PARTS])
    }
}

impl Marks {
    pub fn get(&self, photo: u32) -> Mark {
        let part = self.0.get(photo as usize / PART).and_then(OnceLock::get);
        part.map_or(Mark(0), |part| {
            Mark(part[photo as usize % PART].load(Ordering::Relaxed))
        })
    }

    /// Changes what the user said about a photo.
    pub fn set(&self, photo: u32, mark: Mark) {
        self.change(photo, !Mark::EDITED, mark.0);
    }

    pub(crate) fn set_edited(&self, photo: u32, edited: bool) {
        let bit = if edited { Mark::EDITED } else { 0 };
        self.change(photo, Mark::EDITED, bit);
    }

    fn change(&self, photo: u32, mask: u8, to: u8) {
        let Some(part) = self.0.get(photo as usize / PART) else {
            return;
        };
        let part = part.get_or_init(|| (0..PART).map(|_| AtomicU8::new(0)).collect());
        let change = |now: u8| Some(now & !mask | to & mask);
        let at = &part[photo as usize % PART];
        let _ = at.try_update(Ordering::Relaxed, Ordering::Relaxed, change);
    }
}

/// What Pica would say about photos. The user hasn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Auto {
    /// The best ones, with all that the user has picked.
    Best,
    /// One of each thing.
    Each,
    /// Those that could go.
    Rejects,
}

/// Which photos to show. Everything asked for has to be true.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub flag: Option<Flag>,
    /// What these are is in [`crate::Advice`].
    pub auto: Option<Auto>,
    /// At least this many.
    pub stars: u8,
    pub edited: bool,
    /// In all of these drives and cloud libraries, as [`crate::Source::place`]
    /// says.
    pub inside: u64,
    /// In none of these.
    pub outside: u64,
}

impl Filter {
    /// Shows everything.
    pub fn is_off(&self) -> bool {
        *self == Self::default()
    }

    /// Given where the photo is, or another version of it. What Pica would pick or
    /// reject can only be told apart here as far as the user has decided already.
    pub fn accepts(&self, mark: Mark, places: u64) -> bool {
        let is_open = match self.auto {
            None => true,
            Some(Auto::Best | Auto::Each) => mark.flag() != Flag::Reject,
            // Whatever the user has said, they want to keep it.
            Some(Auto::Rejects) => mark == Mark::default(),
        };
        is_open
            && places & self.inside == self.inside
            && places & self.outside == 0
            && self.flag.is_none_or(|flag| flag == mark.flag())
            && mark.stars() >= self.stars
            && (mark.is_edited() || !self.edited)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_of_a_mark_change_by_themselves() {
        let marks = Marks::default();
        for photo in [0, 65_535, 65_536, 10_000_000] {
            assert_eq!(marks.get(photo), Mark::default());
            marks.set(photo, Mark::default().with_stars(4).with_flag(Flag::Pick));
            marks.set_edited(photo, true);
            let mark = marks.get(photo);
            assert_eq!((mark.stars(), mark.flag()), (4, Flag::Pick));
            assert!(mark.is_edited() && !mark.said().is_edited());
            // What's said about it doesn't touch whether it's edited.
            marks.set(photo, mark.said().with_flag(Flag::Reject).with_stars(9));
            let mark = marks.get(photo);
            assert_eq!((mark.stars(), mark.flag()), (5, Flag::Reject));
            assert!(mark.is_edited());
            marks.set_edited(photo, false);
            marks.set(photo, mark.with_stars(0).with_flag(Flag::Undecided));
            assert_eq!(marks.get(photo), Mark::default());
        }
        // Beyond what a library can hold.
        marks.set(u32::MAX, Mark::default().with_stars(1));
        assert_eq!(marks.get(u32::MAX), Mark::default());
    }

    #[test]
    fn filters() {
        let mark = |stars, flag| Mark::default().with_stars(stars).with_flag(flag);
        let all = [
            mark(0, Flag::Undecided),
            mark(3, Flag::Undecided),
            mark(5, Flag::Pick),
            mark(1, Flag::Reject),
            Mark(Mark::EDITED).with_stars(4),
        ];
        let shown = |filter: Filter| -> Vec<usize> {
            (0..all.len())
                .filter(|&i| filter.accepts(all[i], 1 << i))
                .collect()
        };
        let none = Filter::default();
        assert!(none.is_off());
        assert_eq!(shown(none), [0, 1, 2, 3, 4]);
        let flag = |flag| Filter {
            flag: Some(flag),
            ..none
        };
        assert_eq!(shown(flag(Flag::Undecided)), [0, 1, 4]);
        assert_eq!(shown(flag(Flag::Pick)), [2]);
        assert_eq!(shown(flag(Flag::Reject)), [3]);
        assert_eq!(shown(Filter { stars: 3, ..none }), [1, 2, 4]);
        let edited = Filter {
            edited: true,
            stars: 4,
            ..none
        };
        assert_eq!(shown(edited), [4]);
        let auto = |auto| Filter {
            auto: Some(auto),
            ..none
        };
        assert!(!auto(Auto::Best).is_off());
        assert_eq!(shown(auto(Auto::Best)), [0, 1, 2, 4]);
        assert_eq!(shown(auto(Auto::Each)), [0, 1, 2, 4]);
        assert_eq!(shown(auto(Auto::Rejects)), [0]);
        let inside = |inside| Filter { inside, ..none };
        assert_eq!(shown(inside(0b100)), [2]);
        assert!(shown(inside(0b110)).is_empty());
        let outside = Filter {
            outside: 0b10110,
            ..none
        };
        assert_eq!(shown(outside), [0, 3]);
    }
}
