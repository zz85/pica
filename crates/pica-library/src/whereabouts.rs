//! Where photos were probably taken that don't say so.
//!
//! Most cameras don't know where they are, but the phone in the same pocket does. So
//! a photo from a camera is put between those with a place that were taken right before
//! and after it. That's only worked out to show it. It's never written into a file,
//! nor told to anybody.

use crate::{
    library::Columns,
    places::{Town, distance, places},
};
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
/// Whoever was in one place this long before and after hasn't gone far in between,
/// unless it took them somewhere else, in kilometers.
const WHILE: (i64, f32) = (3 * HOUR, 50.0);
/// Who is in the same place after a longer time has probably stayed there.
const STAY: (i64, f32) = (12 * HOUR, 2.0);
/// This close to a photo with a place, one is enough.
const MOMENT: i64 = 30 * MINUTE;
/// Nobody gets from one place to another faster, in kilometers per hour. Then the
/// photos are from several people.
const FASTEST: f32 = 950.0;

/// A photo that says where and when it was taken.
#[derive(Clone, Copy, Debug)]
struct Fix {
    taken: i64,
    at: (f32, f32),
}

/// Where photos probably were, by their number, for those that don't say. Empty if
/// there are none.
#[derive(Default)]
pub(crate) struct Whereabouts(Vec<Option<Spot>>);

#[derive(Clone, Copy)]
struct Spot {
    at: (f32, f32),
    town: Option<Town>,
}

impl Whereabouts {
    fn of(&self, photo: u32) -> Option<Spot> {
        self.0.get(photo as usize).copied().flatten()
    }

    pub fn spot(&self, photo: u32) -> Option<(f32, f32)> {
        self.of(photo).map(|spot| spot.at)
    }

    pub fn town(&self, photo: u32) -> Option<Town> {
        self.of(photo)?.town
    }

    fn new(columns: &Columns) -> Self {
        let here = |at: &usize| columns.timed[*at] && columns.shown[*at];
        let photos = 0..columns.taken.len();
        let fix = |at: usize| Fix {
            taken: columns.taken[at],
            at: columns.spots[at],
        };
        let known = photos.clone().into_par_iter().filter(here);
        let known = known.filter(|at| !columns.spots[*at].0.is_nan());
        let mut known: Vec<Fix> = known.map(fix).collect();
        if known.is_empty() {
            return Self::default();
        }
        known.par_sort_unstable_by_key(|fix| fix.taken);
        let unknown = photos.into_par_iter().filter(|at| {
            columns.timed[*at] && columns.by_camera[*at] && columns.spots[*at].0.is_nan()
        });
        let found: Vec<(u32, (f32, f32))> = unknown
            .filter_map(|at| Some((at as u32, estimate(&known, columns.taken[at])?)))
            .collect();
        // To about 1 km, which is enough for a name.
        let round = |at: (f32, f32)| ((at.0 * 100.0).round() as i32, (at.1 * 100.0).round() as i32);
        let areas: HashSet<(i32, i32)> = found.iter().map(|(_, at)| round(*at)).collect();
        let town = |area: (i32, i32)| {
            let middle = (area.0 as f32 / 100.0, area.1 as f32 / 100.0);
            (area, places().town_at(middle))
        };
        let towns: HashMap<_, _> = areas.into_par_iter().map(town).collect();
        let most = found.last().map_or(0, |last| last.0 as usize + 1);
        let mut all = vec![None; most];
        for (photo, at) in found {
            let town = towns[&round(at)];
            all[photo as usize] = Some(Spot { at, town });
        }
        Self(all)
    }
}

/// Where somebody was at a time, given where they were at others, sorted by time.
fn estimate(known: &[Fix], taken: i64) -> Option<(f32, f32)> {
    let after = known.partition_point(|fix| fix.taken <= taken);
    let before = after.checked_sub(1).map(|at| known[at]);
    let after = known.get(after).copied();
    let close = |fix: &Fix| (fix.taken - taken).abs() <= MOMENT;
    let (Some(a), Some(b)) = (before, after) else {
        return before.or(after).filter(close).map(|fix| fix.at);
    };
    let (time, far) = (b.taken - a.taken, distance(a.at, b.at));
    let hours = time as f32 / HOUR as f32;
    if far > WHILE.1 && far > FASTEST * hours {
        return None;
    }
    let close = [a, b].into_iter().filter(close);
    let nearest = close.min_by_key(|fix| (fix.taken - taken).abs());
    let within = |(longest, farthest): (i64, f32)| time <= longest && far <= farthest;
    if !within(WHILE) && !within(STAY) && (nearest.is_none() || time > WHILE.0) {
        return nearest.map(|fix| fix.at);
    }
    let part = (taken - a.taken) as f32 / time.max(1) as f32;
    // The short way, also across the date line.
    let mut across = b.at.1 - a.at.1;
    across -= (across / 360.0).round() * 360.0;
    let longitude = a.at.1 + across * part;
    let longitude = longitude - (longitude / 360.0).round() * 360.0;
    Some((a.at.0 + (b.at.0 - a.at.0) * part, longitude))
}

/// Remembers them until there are others to go by.
#[derive(Default)]
pub(crate) struct Lookup(Mutex<(u64, Arc<Whereabouts>)>);

impl Lookup {
    pub fn get(&self, columns: &Columns) -> Arc<Whereabouts> {
        let mut last = self.0.lock().unwrap();
        if last.0 != columns.changes {
            *last = (columns.changes, Arc::new(Whereabouts::new(columns)));
        }
        last.1.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISBON: (f32, f32) = (38.72, -9.14);
    const SINTRA: (f32, f32) = (38.80, -9.38);
    const PORTO: (f32, f32) = (41.15, -8.61);

    fn fix(minutes: i64, at: (f32, f32)) -> Fix {
        Fix {
            taken: minutes * MINUTE,
            at,
        }
    }

    fn at(known: &[Fix], minutes: i64) -> Option<(f32, f32)> {
        estimate(known, minutes * MINUTE)
    }

    fn near(found: Option<(f32, f32)>, want: (f32, f32)) -> bool {
        found.is_some_and(|found| distance(found, want) < 0.5)
    }

    #[test]
    fn photos_are_between_those_before_and_after() {
        let day = [fix(0, LISBON), fix(100, SINTRA)];
        assert!(near(at(&day, 0), LISBON) && near(at(&day, 100), SINTRA));
        let quarter = (38.74, -9.2);
        assert!(near(at(&day, 25), quarter), "{:?}", at(&day, 25));
        // After the last one, and before the first, only for a moment.
        assert!(near(at(&day, 125), SINTRA) && near(at(&day, -25), LISBON));
        assert_eq!(
            (at(&day, 140), at(&day, -40), at(&[], 0)),
            (None, None, None)
        );
        // At the same time as one of them.
        assert!(near(at(&[fix(5, LISBON), fix(5, LISBON)], 5), LISBON));
    }

    #[test]
    fn nobody_guesses_when_it_could_be_anywhere() {
        // A night in the same place, and one on the way.
        let stayed = [fix(0, LISBON), fix(660, (38.725, -9.14))];
        assert!(near(at(&stayed, 300), LISBON));
        let went = [fix(0, LISBON), fix(660, PORTO)];
        assert_eq!(at(&went, 300), None);
        assert!(near(at(&went, 20), LISBON) && near(at(&went, 640), PORTO));
        // Three hours by train. Only near the ends is it clear how far it has got.
        let train = [fix(0, LISBON), fix(170, PORTO)];
        assert_eq!(at(&train, 85), None);
        let early = at(&train, 17).unwrap();
        assert!((distance(early, LISBON) - 27.5).abs() < 2.0, "{early:?}");
        // One in each town at the same time are two people.
        let both = [fix(0, LISBON), fix(10, PORTO)];
        assert_eq!(at(&both, 5), None);
        // Across the date line.
        let islands = [fix(0, (-17.0, 179.9)), fix(60, (-17.0, -179.9))];
        for (minutes, want) in [(15, 179.95), (45, -179.95)] {
            assert!(near(at(&islands, minutes), (-17.0, want)));
        }
    }
}
