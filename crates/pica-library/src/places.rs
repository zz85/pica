//! Names for where photos were taken, from a list of towns that comes with Pica.
//! Asking a service on the internet would tell it where the user has been.
//!
//! The list is from GeoNames, <https://www.geonames.org>, under CC BY 4.0. See
//! `data/pack-places.py`.

use std::{num::NonZeroU32, sync::OnceLock};

static DATA: &[u8] = include_bytes!("../data/places.bin");
/// Towns further away than this say nothing about a photo.
const REACH: f32 = 60.0;
const NO_REGION: u16 = u16::MAX;
/// Kilometers in a degree of latitude.
const DEGREE: f32 = 111.2;

/// A town, by its place in the list, counted from one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Town(NonZeroU32);

struct Entry {
    country: u8,
    region: u16,
    /// Ten times the logarithm of how many people live there.
    size: u8,
    name: &'static str,
}

pub struct Places {
    countries: Vec<&'static str>,
    regions: Vec<&'static str>,
    /// Sorted by latitude, from south to north.
    latitudes: Vec<f32>,
    longitudes: Vec<f32>,
    entries: Vec<Entry>,
}

/// Reads the list when it's first needed.
pub fn places() -> &'static Places {
    static PLACES: OnceLock<Places> = OnceLock::new();
    PLACES.get_or_init(|| Places::read(DATA))
}

/// Kilometers between two places, given as latitude and longitude.
pub fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    let (from, to) = (a.0.to_radians(), b.0.to_radians());
    let half = |from: f32, to: f32| ((to - from).to_radians() / 2.0).sin().powi(2);
    let part = half(a.0, b.0) + from.cos() * to.cos() * half(a.1, b.1);
    2.0 * 6371.0 * part.clamp(0.0, 1.0).sqrt().asin()
}

impl Places {
    fn read(data: &'static [u8]) -> Self {
        let mut at = 0;
        let mut take = |count: usize| {
            at += count;
            &data[at - count..at]
        };
        assert_eq!(take(8), b"PICAPLC1");
        let short = |bytes: &[u8]| u16::from_le_bytes([bytes[0], bytes[1]]);
        let mut names = || -> Vec<&'static str> {
            let count = short(take(2));
            let mut name = || {
                let length = take(1)[0] as usize;
                std::str::from_utf8(take(length)).expect("names are UTF-8")
            };
            (0..count).map(|_| name()).collect()
        };
        let (countries, regions) = (names(), names());
        let count = take(4).try_into().map(u32::from_le_bytes).unwrap_or(0) as usize;
        let mut places = Self {
            countries,
            regions,
            latitudes: Vec::with_capacity(count),
            longitudes: Vec::with_capacity(count),
            entries: Vec::with_capacity(count),
        };
        for _ in 0..count {
            let head = take(9);
            let part = |at: usize| short(&head[at..]) as i16 as f32 / 32767.0;
            places.latitudes.push(part(0) * 90.0);
            places.longitudes.push(part(2) * 180.0);
            let name = take(head[8] as usize);
            places.entries.push(Entry {
                country: head[4],
                region: short(&head[5..]),
                size: head[7],
                name: std::str::from_utf8(name).expect("names are UTF-8"),
            });
        }
        places
    }

    /// The town a photo is best named after. A city reaches further than a
    /// village, so it's not always the nearest.
    pub fn town_at(&self, at: (f32, f32)) -> Option<Town> {
        let degrees = REACH / DEGREE;
        let start = self.latitudes.partition_point(|y| *y < at.0 - degrees);
        let end = self.latitudes.partition_point(|y| *y <= at.0 + degrees);
        let narrow = at.0.to_radians().cos().max(0.01);
        let mut best = (f32::MAX, None);
        for i in start..end {
            let mut across = (self.longitudes[i] - at.1).abs();
            across = across.min(360.0 - across) * narrow;
            let along = self.latitudes[i] - at.0;
            // Exact enough at this distance.
            let far = across.hypot(along) * DEGREE;
            if far > REACH {
                continue;
            }
            // 1 km for a village of a thousand people, 16 km for a million.
            let reach = 10f32.powf((self.entries[i].size as f32 / 10.0 - 3.0) * 0.4);
            // Right beside a village, it doesn't matter how small that is.
            let score = far.max(0.3) / reach;
            if score < best.0 {
                best = (score, NonZeroU32::new(i as u32 + 1).map(Town));
            }
        }
        best.1
    }

    /// A number for each, all of them below [`count`](Self::count).
    pub fn number(&self, town: Town) -> usize {
        town.0.get() as usize - 1
    }

    pub fn count(&self) -> usize {
        self.entries.len()
    }

    /// All of them, from south to north.
    pub fn towns(&self) -> impl Iterator<Item = Town> {
        (1..=self.entries.len() as u32).filter_map(|number| NonZeroU32::new(number).map(Town))
    }

    fn entry(&self, town: Town) -> &Entry {
        &self.entries[self.number(town)]
    }

    pub fn name(&self, town: Town) -> &'static str {
        self.entry(town).name
    }

    /// How many live there, more or less.
    pub fn people(&self, town: Town) -> f32 {
        10f32.powf(self.entry(town).size as f32 / 10.0)
    }

    /// The state, province or the like. Small countries have none.
    pub fn region(&self, town: Town) -> Option<&'static str> {
        let region = self.entry(town).region;
        (region != NO_REGION).then(|| self.regions[region as usize])
    }

    pub fn country(&self, town: Town) -> &'static str {
        self.countries[self.entry(town).country as usize]
    }

    /// Latitude and longitude.
    pub fn position(&self, town: Town) -> (f32, f32) {
        let at = town.0.get() as usize - 1;
        (self.latitudes[at], self.longitudes[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_known_places_are_named() {
        let places = places();
        for (at, name, country) in [
            ((48.8584, 2.2945), "Paris", "France"),
            ((35.0116, 135.7681), "Kyoto", "Japan"),
            ((1.2834, 103.8607), "Singapore", "Singapore"),
            ((47.6205, -122.3493), "Seattle", "United States"),
            ((-33.8568, 151.2153), "Sydney", "Australia"),
            ((46.0207, 7.7491), "Zermatt", "Switzerland"),
            ((-16.6, 179.8), "Labasa", "Fiji"),
        ] {
            let town = places.town_at(at).unwrap();
            assert_eq!((places.name(town), places.country(town)), (name, country));
            assert!(distance(at, places.position(town)) < REACH);
        }
        let florence = places.town_at((43.7731, 11.2560)).unwrap();
        assert_eq!(places.region(florence), Some("Tuscany"));
        // In the middle of the Pacific.
        assert_eq!(places.town_at((0.0, -140.0)), None);
    }

    #[test]
    fn distances_are_right() {
        let (paris, london) = ((48.8566, 2.3522), (51.5074, -0.1278));
        assert!((distance(paris, london) - 344.0).abs() < 2.0);
        assert_eq!(distance(paris, paris), 0.0);
        assert!((distance((0.0, 179.9), (0.0, -179.9)) - 22.2).abs() < 0.2);
    }
}
