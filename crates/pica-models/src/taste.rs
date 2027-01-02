//! Says how good a photo looks, and whether it's only there to look something up, going
//! by what it means.
//!
//! What good photos have in common, and bad ones, can be said in words. So nobody had to
//! rate photos for this, and no model was made for it.

use crate::{
    sight::Meaning,
    things::{Phrase, THINGS, things},
};
use std::sync::LazyLock;

const SIZE: usize = Meaning::SIZE;

/// What could be written below a good photo, and below a bad one. After a change, run
/// `models-bench things`, which works out what they mean.
pub const GOOD: [&str; 6] = [
    "this is a photo of a beautiful photo.",
    "beautiful photo.",
    "high quality photo.",
    "photo with a clean background.",
    "sharp focus, shallow depth of field.",
    "natural light photography.",
];
pub const BAD: [&str; 6] = [
    "this is a photo of a low quality photo.",
    "low quality photo.",
    "this is a photo of a cluttered messy scene.",
    "this is a photo of a blurry out of focus photo.",
    "this is a photo of a poorly framed amateur snapshot.",
    "a dim room with yellow light.",
];

/// From what's bad to what's good: a direction.
static BEAUTY: &[u8; SIZE] = include_bytes!("../assets/beauty.i8");
static BETTER: LazyLock<Phrase> =
    LazyLock::new(|| Phrase::new(Meaning(BEAUTY.map(|byte| byte as i8))));

/// Those of [`THINGS`] that nobody takes for their looks.
static NOTES: LazyLock<u64> = LazyLock::new(|| {
    let is_note = |name: &str| matches!(name, "Documents" | "Screens");
    let all = (0..).zip(&THINGS).filter(|(_, thing)| is_note(thing.name));
    all.fold(0, |all, (number, _)| all | 1 << number)
});

/// What an ordinary photo has on a scale from -1 to 1, and how far most are from that.
const USUAL: f32 = 0.47;
const SPREAD: f32 = 0.15;

/// How good a photo looks, from -1 to 1. Most are between 0.2 and 0.7.
pub fn beauty(photo: &[i8; SIZE]) -> f32 {
    (USUAL + SPREAD * BETTER.fits(photo)).clamp(-1.0, 1.0)
}

/// Whether it's of a screen or a paper.
pub fn is_note(photo: &[i8; SIZE]) -> bool {
    things(photo) & *NOTES != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::things::{example, ordinary};

    #[test]
    fn ordinary_photos_are_spread_over_the_scale() {
        let mut all: Vec<f32> = ordinary().iter().map(|photo| beauty(&photo.0)).collect();
        all.sort_by(f32::total_cmp);
        let at = |percent: usize| all[all.len() * percent / 100];
        assert!((at(50) - USUAL).abs() < 0.01, "{}", at(50));
        assert!((0.1..0.35).contains(&at(5)), "{}", at(5));
        assert!((0.6..0.85).contains(&at(95)), "{}", at(95));
        // Snow on mountains looks better than a room that somebody lives in.
        let of = |name| beauty(&example(Some(name)).0);
        assert!(of("Mountains") > of("Rooms") + 0.1);
    }

    #[test]
    fn screens_and_papers_are_notes() {
        assert!(is_note(&example(Some("Screens")).0));
        for name in ["Dogs", "Beaches", "Food", "Streets"] {
            assert!(!is_note(&example(Some(name)).0), "{name}");
        }
        let notes = ordinary().iter().filter(|photo| is_note(&photo.0)).count();
        assert!((1..30).contains(&notes), "{notes}");
    }
}
