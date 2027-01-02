//! What people look for most in their photos, and how to tell that one has it.
//!
//! How much a photo and a phrase have in common says little by itself: "a photo of a
//! room" is a bit like most of them. So this compares it with ordinary photos.

use crate::sight::{Meaning, like};
use std::sync::LazyLock;

const SIZE: usize = Meaning::SIZE;

/// Something that Pica looks for in every photo.
#[derive(Debug)]
pub struct Thing {
    pub name: &'static str,
    /// Different words for it.
    pub phrases: &'static [&'static str],
    /// How well it has to fit. At this, about nine of ten photos have it, going by
    /// 2,000 that people have described. See `docs/DECISIONS.md`.
    limit: f32,
}

const fn thing(name: &'static str, phrases: &'static [&'static str], limit: f32) -> Thing {
    Thing {
        name,
        phrases,
        limit,
    }
}

/// A photo has a bit for each, so there can't be more than 63. After a change, run
/// `models-bench things`, which works out what they mean.
#[rustfmt::skip]
pub const THINGS: [Thing; 47] = [
    thing("Portraits", &["a portrait of a person", "a close-up of a face"], 4.0),
    thing("Groups of People", &["a group of people posing", "a group of friends together"], 4.0),
    thing("Children", &["a child", "a baby", "kids playing"], 4.0),
    thing("Dogs", &["a dog"], 4.3),
    thing("Cats", &["a cat"], 4.0),
    thing("Birds", &["a bird"], 4.0),
    thing("Horses", &["a horse"], 4.0),
    thing("Farm Animals", &["cows or sheep on a farm"], 4.7),
    thing("Wild Animals", &["a wild animal", "an animal in a zoo"], 4.5),
    thing("Sea Life", &["fish under water", "a dolphin or a whale"], 5.0),
    thing("Food", &["a plate of food", "a meal on a table"], 4.5),
    thing("Cakes", &["a birthday cake", "a dessert"], 5.5),
    thing("Drinks", &["a glass of wine", "a cup of coffee", "a cocktail"], 4.3),
    thing("Beaches", &["a sandy beach"], 4.0),
    thing("Sea", &["the open sea", "ocean waves"], 4.0),
    thing("Boats", &["a boat", "a sailing boat", "a ship", "a harbor with boats"], 4.0),
    thing("Lakes and Rivers", &["a lake", "a river"], 4.3),
    thing("Mountains", &["mountains", "a mountain landscape"], 4.0),
    thing("Snow", &["a snowy landscape", "snow"], 4.0),
    thing("Forests", &["a forest", "trees in the woods"], 4.3),
    thing("Waterfalls", &["a waterfall"], 5.5),
    thing("Flowers", &["flowers"], 4.0),
    thing("Sunsets", &["a sunset", "a sunrise"], 4.5),
    thing("Night", &["a photo taken at night", "a dark night with lights", "the night sky"], 5.0),
    thing("Fireworks", &["fireworks in the sky"], 6.0),
    thing("Cities", &["a city skyline", "tall buildings in a city"], 4.6),
    thing("Streets", &["a street with cars and people"], 4.0),
    thing("Bridges", &["a bridge over water"], 5.0),
    thing("Churches", &["a church", "a cathedral"], 4.8),
    thing("Castles", &["a castle", "ancient ruins"], 5.0),
    thing("Statues", &["a statue", "a sculpture"], 4.5),
    thing("Paintings", &["a painting", "an artwork in a museum"], 5.0),
    thing("Rooms", &["a living room", "a bedroom", "a kitchen"], 4.0),
    thing("Cars", &["a car"], 5.0),
    thing("Bicycles", &["a bicycle"], 5.0),
    thing("Motorbikes", &["a motorcycle"], 4.0),
    thing("Trains", &["a train"], 4.0),
    thing("Planes", &["an airplane"], 4.0),
    thing("Sports", &["people playing sports", "a sports match"], 4.0),
    thing("Winter Sports", &["a person skiing", "a person snowboarding"], 4.0),
    thing("Surfing", &["a person surfing a wave"], 4.0),
    thing("Swimming", &["people swimming in a pool", "people swimming in the sea"], 4.5),
    thing("Weddings", &["a wedding", "a bride and groom"], 5.0),
    thing("Concerts", &["a concert", "a band playing music on a stage"], 4.5),
    thing("Signs", &["a sign with text"], 5.3),
    thing("Documents", &["a document with text", "a receipt", "a page of paper"], 5.5),
    thing("Screens", &["a computer screen", "a screenshot"], 4.5),
];

/// What each of them means, in the same order.
static MEANINGS: &[u8] = include_bytes!("../assets/things.i8");
/// What 512 ordinary photos mean. They are from COCO, a collection for research.
static ORDINARY: &[u8] = include_bytes!("../assets/ordinary.i8");

static PHOTOS: LazyLock<Vec<Meaning>> = LazyLock::new(|| meanings(ORDINARY));
static KNOWN: LazyLock<Vec<Phrase>> = LazyLock::new(|| {
    let known = meanings(MEANINGS);
    assert_eq!(known.len(), THINGS.len(), "run models-bench things");
    known.into_iter().map(Phrase::new).collect()
});

fn meanings(bytes: &[u8]) -> Vec<Meaning> {
    let (all, _) = bytes.as_chunks::<SIZE>();
    let meaning = |bytes: &[u8; SIZE]| Meaning(bytes.map(|byte| byte as i8));
    all.iter().map(meaning).collect()
}

/// Words to compare photos with.
pub struct Phrase {
    meaning: Meaning,
    /// How much an ordinary photo has in common with it, and how much that varies.
    usual: f32,
    spread: f32,
}

impl Phrase {
    pub fn new(meaning: Meaning) -> Self {
        /// Some words are as far from all photos.
        const LEAST: f32 = 0.012;
        let mut all: Vec<f32> = PHOTOS.iter().map(|photo| photo.like(&meaning)).collect();
        all.sort_unstable_by(f32::total_cmp);
        let half = all.len() / 2;
        let usual = all[half];
        // Those above have what the words say, perhaps.
        let below = all[..half].iter().map(|like| (like - usual).powi(2));
        let spread = (below.sum::<f32>() / half as f32).sqrt();
        Self {
            meaning,
            usual,
            spread: spread.max(LEAST),
        }
    }

    /// How much better they fit a photo than most photos. From 4 on, that's hardly
    /// ever by chance.
    pub fn fits(&self, photo: &[i8; SIZE]) -> f32 {
        (like(photo, &self.meaning.0) - self.usual) / self.spread
    }
}

/// The sea is a bit like mountains, and more so than the kitchens and streets that
/// most photos are of. So a thing has to fit nearly as well as the one that fits best.
const NEARLY: f32 = 0.8;

/// Which of [`THINGS`] a photo has, a bit for each.
pub fn things(photo: &[i8; SIZE]) -> u64 {
    let fits: Vec<f32> = KNOWN.iter().map(|phrase| phrase.fits(photo)).collect();
    let best = fits.iter().copied().fold(0.0, f32::max);
    let all = (0..).zip(THINGS.iter().zip(fits));
    let has = all.filter(|(_, (thing, fits))| *fits >= thing.limit.max(NEARLY * best));
    has.fold(0, |all, (number, _)| all | 1 << number)
}

/// Changes whenever [`things`] could say something else about the same photo.
pub fn version() -> u64 {
    let names = THINGS.iter().flat_map(|thing| thing.name.bytes());
    let limits = THINGS.iter().map(|thing| thing.limit).chain([NEARLY]);
    let limits = limits.flat_map(f32::to_le_bytes);
    let data = MEANINGS.iter().chain(ORDINARY).copied();
    let all = names.chain(limits).chain(data);
    // FNV-1a, which stays the same.
    all.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}

/// A photo to compare others with.
///
/// What all photos have in common is left out. Otherwise, some would be a bit like
/// everything.
pub struct Alike {
    photo: [i8; SIZE],
    /// How much it has in common with an ordinary photo, and how far it's from that.
    usual: i32,
    far: f32,
}

/// The middle of all ordinary photos, and its own length squared.
static MIDDLE: LazyLock<([i8; SIZE], i32)> = LazyLock::new(|| {
    let sum = |at: usize| {
        PHOTOS
            .iter()
            .map(|photo| i32::from(photo.0[at]))
            .sum::<i32>()
    };
    let count = PHOTOS.len() as f32;
    let middle = std::array::from_fn(|at| (sum(at) as f32 / count).round() as i8);
    (middle, dot(&middle, &middle))
});

fn dot(one: &[i8; SIZE], other: &[i8; SIZE]) -> i32 {
    let pairs = one.iter().zip(other);
    pairs.map(|(a, b)| i32::from(*a) * i32::from(*b)).sum()
}

impl Alike {
    pub fn new(photo: [i8; SIZE]) -> Self {
        let (usual, far) = Self::from_middle(&photo);
        Self { photo, usual, far }
    }

    fn from_middle(photo: &[i8; SIZE]) -> (i32, f32) {
        let (middle, length) = &*MIDDLE;
        let usual = dot(photo, middle);
        let far = dot(photo, photo) - 2 * usual + length;
        (usual, (far.max(1) as f32).sqrt())
    }

    /// How alike they are, up to 1. From 0.6 on, they show the same.
    pub fn with(&self, other: &[i8; SIZE]) -> f32 {
        let (usual, far) = Self::from_middle(other);
        let both = dot(&self.photo, other) - self.usual - usual + MIDDLE.1;
        both as f32 / (self.far * far)
    }
}

#[cfg(test)]
pub(crate) fn ordinary() -> &'static [Meaning] {
    &PHOTOS
}

/// An ordinary photo that shows one of [`THINGS`] as clearly as possible, or as few
/// of them as possible.
pub(crate) fn example(name: Option<&str>) -> Meaning {
    let most = |photo: &&Meaning| {
        let fits = |phrase: &Phrase| phrase.fits(&photo.0);
        let named = THINGS.iter().position(|thing| Some(thing.name) == name);
        match named {
            Some(at) => fits(&KNOWN[at]),
            None => -KNOWN.iter().map(fits).fold(f32::MIN, f32::max),
        }
    };
    let best = PHOTOS.iter().max_by(|a, b| most(a).total_cmp(&most(b)));
    *best.expect("there are ordinary photos")
}

/// What words mean, going by the names of [`THINGS`] in them.
pub(crate) fn named(words: &str) -> Meaning {
    let words = words.to_lowercase();
    let known = THINGS.iter().zip(&*KNOWN);
    let is_named = |thing: &Thing| {
        let name = thing.name.to_lowercase();
        words.contains(name.trim_end_matches('s'))
    };
    let mut named: Vec<Meaning> = known
        .filter(|(thing, _)| is_named(thing))
        .map(|(_, phrase)| phrase.meaning)
        .collect();
    if named.is_empty() {
        named = KNOWN.iter().map(|phrase| phrase.meaning).collect();
    }
    Meaning::of_all(&named).expect("these have been checked")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(name: &str) -> usize {
        let found = THINGS.iter().position(|thing| thing.name == name);
        found.unwrap()
    }

    #[test]
    fn every_thing_can_be_told_from_ordinary_photos() {
        assert!(THINGS.len() < 64);
        for (at, thing) in THINGS.iter().enumerate() {
            let same = THINGS.iter().filter(|other| other.name == thing.name);
            assert_eq!(same.count(), 1);
            // Among 512, a handful at most have it, unless it's in every home.
            let has = PHOTOS.iter().filter(|p| things(&p.0) & 1 << at != 0);
            assert!(has.count() < 60, "{}", thing.name);
        }
    }

    #[test]
    fn things_are_seen_where_they_are() {
        for name in ["Dogs", "Boats", "Food", "Trains", "Snow"] {
            let photo = example(Some(name));
            assert!(things(&photo.0) & 1 << number(name) != 0, "{name}");
        }
        // Not even a little.
        assert_eq!(
            things(&example(Some("Sea")).0) & 1 << number("Mountains"),
            0
        );
        assert_eq!(things(&example(None).0), 0);
        let boat = Phrase::new(named("two boats"));
        assert!(boat.fits(&example(Some("Boats")).0) > 5.0);
        assert!(boat.fits(&example(Some("Food")).0) < 2.0);
    }

    #[test]
    fn photos_of_the_same_are_alike() {
        let snow = example(Some("Snow"));
        let alike = Alike::new(snow.0);
        assert!((alike.with(&snow.0) - 1.0).abs() < 0.01);
        let skiing = alike.with(&example(Some("Winter Sports")).0);
        let food = alike.with(&example(Some("Food")).0);
        assert!(skiing > 0.2 && food < 0.1, "{skiing} {food}");
        assert_eq!(version(), version());
    }
}
