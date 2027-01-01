//! Which picture is in which layer of a texture array.
//!
//! Sharp thumbnails are expensive to make, so they are found by photo. They
//! stay in use when photos around them come and go, or the user scrolls back.

use crate::{
    Bits,
    sharp::{Cut, Spot},
};
use std::collections::HashMap;

/// The most squares a whole photo is cut into.
const MOST_PIECES: u32 = 16;

/// A square from a photo, or one of the squares all of it is cut into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    photo: u32,
    /// Zero if it's only one square.
    piece: u8,
    /// What that's around, unless it's in the middle.
    around: Option<Spot>,
}

impl Key {
    /// The square in the middle.
    pub fn square(photo: u32) -> Self {
        Self {
            photo,
            piece: 0,
            around: None,
        }
    }

    /// All there is of a photo from left to right.
    pub fn all(photo: u32, cut: Cut, size: u32) -> impl Iterator<Item = Self> {
        let count = cut.pieces(size);
        debug_assert!(count < MOST_PIECES);
        let (first, around) = match cut {
            Cut::Middle => (0, None),
            Cut::Around(spot) => (0, Some(spot)),
            Cut::Whole(_) => (1, None),
        };
        (first..first + count as u8).map(move |piece| Self {
            photo,
            piece,
            around,
        })
    }
}

pub struct Layers {
    slots: Vec<Slot>,
    of: HashMap<Key, u32>,
    /// Where to look next for a layer to reuse.
    hand: usize,
}

#[derive(Clone, Copy, Default)]
struct Slot {
    key: Option<Key>,
    /// When it got its picture, in milliseconds.
    since: f32,
    /// The last frame it was on screen.
    used: u64,
}

impl Layers {
    pub fn new(count: u32) -> Self {
        Self {
            slots: vec![Slot::default(); count as usize],
            of: HashMap::new(),
            hand: 0,
        }
    }

    pub fn count(&self) -> u32 {
        self.slots.len() as u32
    }

    /// How many have been shown in a frame.
    pub fn in_use(&self, frame: u64) -> u32 {
        let used = |slot: &&Slot| slot.key.is_some() && slot.used == frame;
        self.slots.iter().filter(used).count() as u32
    }

    /// A picture's layer and when it was filled. Keeps it for this frame and the
    /// next.
    pub fn show(&mut self, key: Key, frame: u64) -> Option<(u32, f32)> {
        let &layer = self.of.get(&key)?;
        let slot = &mut self.slots[layer as usize];
        slot.used = frame;
        Some((layer, slot.since))
    }

    /// Finds a layer for a picture, in place of one that's off screen.
    pub fn put(&mut self, key: Key, frame: u64, since: f32) -> Option<u32> {
        let layer = match self.of.get(&key) {
            Some(&layer) => layer as usize,
            None => {
                let count = self.slots.len();
                let free = |slot: &Slot| slot.key.is_none() || slot.used + 1 < frame;
                let layer = (0..count)
                    .map(|i| (self.hand + i) % count)
                    .find(|&i| free(&self.slots[i]))?;
                self.hand = (layer + 1) % count;
                if let Some(before) = self.slots[layer].key {
                    self.of.remove(&before);
                }
                self.of.insert(key, layer as u32);
                layer
            }
        };
        self.slots[layer] = Slot {
            key: Some(key),
            since,
            used: frame,
        };
        Some(layer as u32)
    }

    pub fn forget(&mut self, key: Key) {
        if let Some(layer) = self.of.remove(&key) {
            self.slots[layer as usize] = Slot::default();
        }
    }

    /// Forgets every picture of some photos.
    pub fn remove(&mut self, photos: &Bits) {
        for slot in &mut self.slots {
            if let Some(key) = slot.key.filter(|key| photos.contains(key.photo)) {
                self.of.remove(&key);
                *slot = Slot::default();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every fourth is a square, the others are pieces of one photo.
    fn key(number: u32) -> Key {
        Key {
            photo: number / 4,
            piece: (number % 4) as u8,
            around: None,
        }
    }

    #[test]
    fn photos_on_screen_are_never_replaced() {
        let mut layers = Layers::new(50);
        let mut texture = [u32::MAX; 50];
        let mut seed = 3u32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) % n
        };
        let (mut start, mut shown) = (0, 0);
        for frame in 1..5000 {
            start = if random(20) == 0 {
                random(900)
            } else {
                start + random(3)
            };
            let visible = start..start + 40;
            for _ in 0..4 {
                let photo = start + random(40);
                if let Some(layer) = layers.put(key(photo), frame, 0.0) {
                    texture[layer as usize] = photo;
                }
            }
            if random(10) == 0 {
                layers.remove(&[(start + random(40)) / 4].into_iter().collect());
            }
            for photo in visible {
                if let Some((layer, _)) = layers.show(key(photo), frame) {
                    assert_eq!(texture[layer as usize], photo, "frame {frame}");
                    shown += 1;
                }
            }
            assert!(layers.of.len() <= 50);
        }
        assert!(shown > 50_000, "only {shown} shown");
    }

    #[test]
    fn a_full_screen_refuses_more() {
        let mut layers = Layers::new(4);
        for photo in 0..4 {
            assert!(layers.put(key(photo), 1, 0.0).is_some());
        }
        assert_eq!(layers.put(key(9), 2, 0.0), None);
        for photo in 1..4 {
            layers.show(key(photo), 2);
        }
        assert_eq!(layers.put(key(9), 3, 0.0), Some(0));
        assert!(layers.show(key(0), 3).is_none() && layers.show(key(1), 3).is_some());
    }
}
