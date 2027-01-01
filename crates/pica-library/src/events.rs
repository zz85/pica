//! Finds what belongs together: an afternoon, a party, a trip.
//!
//! The list is cut wherever the camera rested for hours. After that, days away from home
//! become one trip, busy days in a row stay together, and the odd photos in
//! between are collected by month. An event is always a stretch of the list, so
//! photos never move because of it.

use crate::{
    dates,
    places::{Town, distance, places},
};
use std::{
    collections::HashMap,
    ops::{Range, RangeInclusive},
};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
/// A pause this long ends an event.
const PAUSE: i64 = 5 * HOUR;
/// Over night, less is enough.
const NIGHT_PAUSE: i64 = 3 * HOUR;
/// A day starts when most people sleep.
const MORNING: i64 = 4 * HOUR;
/// Kilometers from home where a trip starts.
const AWAY: f32 = 80.0;
/// A trip can have days without photos.
const TRIP_PAUSE: i64 = 84 * HOUR;
/// Between two stops of one trip.
const TRIP_REACH: f32 = 2000.0;
/// Fewer photos than this are no event of their own.
const FEW: u32 = 8;
/// Someone lives where they took photos on this many days of a year.
const HOME_DAYS: usize = 10;
/// A day of a holiday has at least this many photos.
const BUSY: u32 = 20;
/// Two busy days in a row are just a weekend, and a year of them is a habit.
const HOLIDAY: RangeInclusive<i64> = 3..=30;

/// No folder, or one without a name.
pub const NOWHERE: u32 = u32::MAX;

/// What's known about each photo of a list, newest first.
#[derive(Default)]
pub struct Facts {
    pub taken: Vec<i64>,
    pub towns: Vec<Option<Town>>,
    /// Which folder it's in, by number.
    pub folders: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub photos: Range<u32>,
    pub name: Name,
}

/// What an event can be called, besides its date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Name {
    /// Where the user went.
    Trip(String),
    /// The folder the user made for it.
    Folder(u32),
    /// Where it was, close to home.
    Near(String),
    /// What someone else says it is.
    Called(String),
    Unknown,
}

/// A stretch of photos between two pauses, or several that belong together.
#[derive(Clone, Debug)]
struct Session {
    photos: Range<u32>,
    newest: i64,
    oldest: i64,
    town: Option<Town>,
    away: bool,
    busy: bool,
    few: bool,
}

/// Cuts a list into events.
pub fn split(facts: &Facts) -> Vec<Group> {
    if facts.taken.is_empty() {
        return Vec::new();
    }
    let homes = homes(facts);
    let mut sessions = sessions(facts, &homes);
    fill_in(&mut sessions);
    let trips = join(
        sessions,
        |a, b| a.away && b.away && near_trip(a, b),
        |_| true,
    );
    let holiday = |all: &Session| {
        let days = night(all.newest) - night(all.oldest) + 1;
        HOLIDAY.contains(&days)
    };
    let same = |a: &Session, b: &Session| {
        let apart = a.town.zip(b.town).is_some_and(|(a, b)| far(a, b) > AWAY);
        a.busy && b.busy && a.oldest - b.newest <= 36 * HOUR && !apart
    };
    let holidays = join(trips, same, holiday);
    let odd = |a: &Session, b: &Session| {
        let month = |at: i64| {
            let (year, month, _) = dates::civil(dates::day(at));
            (year, month)
        };
        let odd = |s: &Session| s.few && !s.away;
        odd(a) && odd(b) && month(a.oldest) == month(b.newest)
    };
    let all = join(holidays, odd, |_| true);
    let sizes = folder_sizes(facts);
    all.into_iter()
        .map(|session| Group {
            name: name(facts, &session, &sizes),
            photos: session.photos,
        })
        .collect()
}

/// Cuts a list into years, and says where that was.
pub fn by_year(facts: &Facts) -> Vec<Group> {
    let year = |at: i64| dates::civil(dates::day(at)).0;
    let mut start = 0;
    let runs = facts.taken.chunk_by(|a, b| year(*a) == year(*b));
    runs.map(|run| {
        let photos = start..start + run.len();
        start = photos.end;
        let towns = facts.towns[photos.clone()].iter().flatten().copied();
        Group {
            name: trip(towns).map_or(Name::Unknown, Name::Near),
            photos: photos.start as u32..photos.end as u32,
        }
    })
    .collect()
}

fn far(a: Town, b: Town) -> f32 {
    match a == b {
        true => 0.0,
        false => distance(places().position(a), places().position(b)),
    }
}

fn near_trip(a: &Session, b: &Session) -> bool {
    let apart = a.town.zip(b.town).map_or(0.0, |(a, b)| far(a, b));
    a.oldest - b.newest <= TRIP_PAUSE && apart <= TRIP_REACH
}

/// Joins neighbors that belong together, if the result is good.
fn join(
    sessions: Vec<Session>,
    belong: impl Fn(&Session, &Session) -> bool,
    good: impl Fn(&Session) -> bool,
) -> Vec<Session> {
    let mut joined = Vec::new();
    for run in sessions.chunk_by(belong) {
        let (first, last) = (&run[0], &run[run.len() - 1]);
        let all = Session {
            photos: first.photos.start..last.photos.end,
            oldest: last.oldest,
            ..first.clone()
        };
        if good(&all) {
            joined.push(all);
        } else {
            joined.extend_from_slice(run);
        }
    }
    joined
}

/// Which night's day a moment belongs to.
fn night(at: i64) -> i64 {
    (at - MORNING).div_euclid(DAY)
}

fn sessions(facts: &Facts, homes: &HashMap<i16, Town>) -> Vec<Session> {
    let taken = &facts.taken;
    let ends = |pair: &[i64]| {
        let gap = pair[0] - pair[1];
        gap >= PAUSE || gap >= NIGHT_PAUSE && night(pair[0]) != night(pair[1])
    };
    let mut found = Vec::new();
    let mut start = 0;
    for i in 0..taken.len() {
        if taken.get(i..i + 2).is_some_and(|pair| !ends(pair)) {
            continue;
        }
        let photos = start as u32..i as u32 + 1;
        let (newest, oldest) = (taken[start], taken[i]);
        let (year, ..) = dates::civil(dates::day(newest));
        let town = most(facts.towns[start..=i].iter().flatten().copied()).map(|t| t.0);
        let away = |(town, home): (Town, &Town)| far(town, *home) > AWAY;
        found.push(Session {
            newest,
            oldest,
            town,
            away: town.zip(homes.get(&year)).is_some_and(away),
            busy: photos.len() as u32 >= BUSY,
            few: (photos.len() as u32) < FEW,
            photos,
        });
        start = i + 1;
    }
    found
}

/// A camera that doesn't know where it is was on the same trip as the phone.
fn fill_in(sessions: &mut [Session]) {
    let mut before: Option<Session> = None;
    let mut i = 0;
    while i < sessions.len() {
        if sessions[i].town.is_some() {
            before = Some(sessions[i].clone());
            i += 1;
            continue;
        }
        let start = i;
        while i < sessions.len() && sessions[i].town.is_none() {
            i += 1;
        }
        let after = sessions.get(i);
        if let (Some(before), Some(after)) = (&before, after)
            && before.away
            && after.away
            && before.oldest - after.newest <= 2 * TRIP_PAUSE
        {
            for session in &mut sessions[start..i] {
                session.away = true;
            }
        }
    }
}

/// The most frequent of some values, and how often it's there. Of several, the
/// lowest, so the result is always the same.
fn most<T: Copy + Eq + std::hash::Hash + Ord>(all: impl Iterator<Item = T>) -> Option<(T, u32)> {
    let mut counts: HashMap<T, u32> = HashMap::new();
    for value in all {
        *counts.entry(value).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
}

/// Where the user lived in each year: the town with photos on the most days. A
/// year with too few is taken for the one before or after.
fn homes(facts: &Facts) -> HashMap<i16, Town> {
    let mut days: HashMap<i16, HashMap<Town, u32>> = HashMap::new();
    let mut last: HashMap<Town, i32> = HashMap::new();
    let mut years = Vec::new();
    for (taken, town) in facts.taken.iter().zip(&facts.towns) {
        let Some(town) = town else { continue };
        let day = dates::day(*taken);
        // The list is in order, so a town's days are, too.
        if last.insert(*town, day) != Some(day) {
            let (year, ..) = dates::civil(day);
            *days.entry(year).or_default().entry(*town).or_default() += 1;
        }
    }
    let mut homes = HashMap::new();
    for (year, towns) in &days {
        years.push(*year);
        let best = towns
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
            .filter(|(_, days)| **days as usize >= HOME_DAYS);
        if let Some((town, _)) = best {
            homes.insert(*year, *town);
        }
    }
    let sure = homes.clone();
    for year in years {
        let nearest = sure
            .iter()
            .min_by_key(|(sure, _)| (sure.abs_diff(year), **sure));
        if let (false, Some((_, town))) = (homes.contains_key(&year), nearest) {
            homes.insert(year, *town);
        }
    }
    homes
}

fn folder_sizes(facts: &Facts) -> HashMap<u32, u32> {
    let mut sizes = HashMap::new();
    for folder in facts.folders.chunk_by(|a, b| a == b) {
        *sizes.entry(folder[0]).or_default() += folder.len() as u32;
    }
    sizes
}

fn name(facts: &Facts, session: &Session, folders: &HashMap<u32, u32>) -> Name {
    let photos = session.photos.start as usize..session.photos.end as usize;
    let count = photos.len() as u32;
    let towns = || facts.towns[photos.clone()].iter().flatten().copied();
    if session.away
        && let Some(name) = trip(towns())
    {
        return Name::Trip(name);
    }
    // A folder made for something has most of that and not much else. One or two
    // photos don't show what it was made for.
    let folder = most(facts.folders[photos.clone()].iter().copied());
    if let Some((folder, inside)) = folder.filter(|(folder, _)| *folder != NOWHERE)
        && inside > 2
        && inside * 5 >= count * 3
        && inside * 2 >= folders.get(&folder).copied().unwrap_or(0)
    {
        return Name::Folder(folder);
    }
    match most(towns()) {
        Some((town, there)) if there * 2 >= count => Name::Near(places().name(town).into()),
        _ => Name::Unknown,
    }
}

/// What to call the places where some photos were taken. There's no name for what is
/// far from any town.
pub fn name_places(spots: impl Iterator<Item = (f32, f32)>) -> Option<String> {
    trip(spots.filter_map(|at| places().town_at(at)))
}

/// Names a trip after one town, two, or what all of them are in.
fn trip(towns: impl Iterator<Item = Town>) -> Option<String> {
    let places = places();
    let mut counts: HashMap<&str, (Town, u32)> = HashMap::new();
    let mut all = 0;
    for town in towns {
        counts.entry(places.name(town)).or_insert((town, 0)).1 += 1;
        all += 1;
    }
    let mut counts: Vec<(Town, u32)> = counts.into_values().collect();
    counts.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let &(first, there) = counts.first()?;
    if there * 5 >= all * 3 {
        return Some(places.name(first).into());
    }
    if let Some(&(second, also)) = counts.get(1)
        && (there + also) * 5 >= all * 4
    {
        return Some(format!("{} & {}", places.name(first), places.name(second)));
    }
    // What nearly all of the photos have in common.
    let shared = |of: &dyn Fn(Town) -> Option<&'static str>| {
        let name = of(first)?;
        let same = counts.iter().filter(|(town, _)| of(*town) == Some(name));
        let same: u32 = same.map(|(_, count)| count).sum();
        (same * 10 >= all * 9).then(|| name.to_owned())
    };
    shared(&|town| places.region(town))
        .or_else(|| shared(&|town| Some(places.country(town))))
        .or_else(|| Some(format!("{} and more", places.name(first))))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEATTLE: (f32, f32) = (47.6062, -122.3321);
    const KYOTO: (f32, f32) = (35.0116, 135.7681);
    const OSAKA: (f32, f32) = (34.6937, 135.5023);
    const NARA: (f32, f32) = (34.6851, 135.8048);
    const TOKYO: (f32, f32) = (35.6895, 139.6917);

    /// Collects photos in any order.
    #[derive(Default)]
    struct Roll(Vec<Shot>);
    /// When it was taken, where, and the folder it's in.
    type Shot = (i64, Option<(f32, f32)>, u32);

    impl Roll {
        /// Some photos, a minute apart.
        fn add(&mut self, at: &str, count: i64, place: Option<(f32, f32)>) -> &mut Self {
            let start = dates::millis(at.parse().unwrap());
            let shots = (0..count).map(|i| (start + i * 60_000, place, NOWHERE));
            self.0.extend(shots);
            self
        }

        fn facts(&self) -> Facts {
            let mut all = self.0.clone();
            all.sort_by_key(|shot| -shot.0);
            let town = |at: Option<(f32, f32)>| places().town_at(at?);
            Facts {
                taken: all.iter().map(|s| s.0).collect(),
                towns: all.iter().map(|s| town(s.1)).collect(),
                folders: all.iter().map(|s| s.2).collect(),
            }
        }

        /// How many photos each event has, oldest first, and its name.
        fn split(&self) -> Vec<(usize, Name)> {
            let facts = self.facts();
            let groups = split(&facts);
            let mut at = 0;
            for group in &groups {
                assert_eq!(group.photos.start, at);
                at = group.photos.end;
            }
            assert_eq!(at as usize, facts.taken.len());
            let found = groups.into_iter().rev();
            found.map(|g| (g.photos.len(), g.name)).collect()
        }

        fn sizes(&self) -> Vec<usize> {
            self.split().into_iter().map(|s| s.0).collect()
        }
    }

    #[test]
    fn long_pauses_part_events() {
        let mut roll = Roll::default();
        roll.add("2026-03-07T10:00:00", 30, None)
            // After lunch, it goes on.
            .add("2026-03-07T11:05:00", 15, None)
            .add("2026-03-07T19:00:00", 40, None)
            // Past midnight is still the same party.
            .add("2026-03-07T23:50:00", 30, None)
            .add("2026-03-14T12:00:00", 12, None);
        assert_eq!(roll.sizes(), [45, 70, 12]);
        // Someone who takes this many every day isn't on holiday all year.
        let mut habit = Roll::default();
        for day in 0..60 {
            let start = 20_000 * DAY + day * DAY + 12 * HOUR;
            let shots = (0..25).map(|i| (start + i * 60_000, None, NOWHERE));
            habit.0.extend(shots);
        }
        assert_eq!(habit.sizes(), [25; 60]);
        assert!(split(&Facts::default()).is_empty());
    }

    #[test]
    fn years_are_apart_however_close_they_are() {
        let mut roll = Roll::default();
        roll.add("2024-12-31T23:58:00", 5, Some(KYOTO))
            .add("2022-01-01T10:00:00", 2, None)
            .add("2022-01-01T20:00:00", 1, None);
        let years = by_year(&roll.facts());
        let years: Vec<_> = years.into_iter().map(|g| (g.photos, g.name)).collect();
        let near = |name: &str| Name::Near(name.into());
        let kyoto = near("Kyoto");
        assert_eq!(
            years,
            [(0..3, kyoto.clone()), (3..5, kyoto), (5..8, Name::Unknown)]
        );
        assert!(by_year(&Facts::default()).is_empty());
    }

    #[test]
    fn odd_photos_are_collected_by_month() {
        let mut roll = Roll::default();
        for day in ["03", "05", "09", "17", "28"] {
            roll.add(&format!("2026-01-{day}T12:00:00"), 2, None);
            roll.add(&format!("2026-02-{day}T12:00:00"), 1, None);
        }
        assert_eq!(roll.sizes(), [10, 5]);
        // Something larger stands on its own.
        roll.add("2026-01-12T12:00:00", 25, None);
        assert_eq!(roll.sizes(), [6, 25, 4, 5]);
    }

    #[test]
    fn busy_days_in_a_row_are_a_holiday() {
        let mut roll = Roll::default();
        for day in 10..15 {
            // Only the date is known.
            let midnight = dates::millis(format!("2026-07-{day}T00:00:00").parse().unwrap());
            roll.0
                .extend((0..30).map(|_| (midnight, None::<(f32, f32)>, NOWHERE)));
        }
        for month in 1..7 {
            roll.add(&format!("2026-{month:02}-15T12:00:00"), 9, None);
        }
        roll.add("2026-07-15T12:00:00", 3, None)
            .add("2026-07-20T12:00:00", 30, None)
            .add("2026-07-21T12:00:00", 30, None);
        // Two of them are just a weekend.
        assert_eq!(roll.sizes()[6..], [150, 3, 30, 30]);
    }

    #[test]
    fn a_trip_is_one_event_with_a_name() {
        let mut roll = Roll::default();
        let home = Some(SEATTLE);
        for day in 1..20 {
            roll.add(&format!("2026-03-{day:02}T18:00:00"), 3, home);
            roll.add(&format!("2026-05-{day:02}T18:00:00"), 3, home);
        }
        roll.add("2026-04-03T09:00:00", 60, Some(KYOTO))
            .add("2026-04-04T09:00:00", 5, Some(KYOTO))
            // From a camera that doesn't know where it is.
            .add("2026-04-05T09:00:00", 50, None)
            .add("2026-04-07T09:00:00", 50, Some(OSAKA))
            .add("2026-04-08T09:00:00", 2, Some(KYOTO));
        let found = roll.split();
        let near = Name::Near("Seattle".into());
        assert_eq!(
            found,
            [
                (57, near.clone()),
                (167, Name::Trip("Kyoto & Osaka".into())),
                (57, near)
            ]
        );
        // More of the same area, and then of all the country.
        let mut more = Roll(roll.0.clone());
        more.add("2026-04-09T09:00:00", 60, Some(NARA))
            .add("2026-04-10T09:00:00", 60, Some(TOKYO));
        assert_eq!(more.split()[1], (287, Name::Trip("Japan".into())));
        // Without a home, nothing is a trip.
        let mut only = Roll::default();
        only.add("2026-04-03T09:00:00", 30, Some(KYOTO));
        assert_eq!(only.split(), [(30, Name::Near("Kyoto".into()))]);
    }

    #[test]
    fn a_folder_made_for_an_event_names_it() {
        let mut roll = Roll::default();
        roll.add("2026-03-07T10:00:00", 30, None)
            .add("2026-04-07T10:00:00", 30, None)
            .add("2026-05-07T10:00:00", 30, None);
        for (i, shot) in roll.0.iter_mut().enumerate() {
            // The first has its own. The others are where everything ends up.
            shot.2 = if i < 30 { 7 } else { 8 };
        }
        let names: Vec<Name> = roll.split().into_iter().map(|s| s.1).collect();
        assert_eq!(names[0], Name::Folder(7));
        // Half of what's in there is enough, so a third event settles it.
        roll.add("2026-06-07T10:00:00", 30, None);
        for shot in &mut roll.0[90..] {
            shot.2 = 8;
        }
        let names: Vec<Name> = roll.split().into_iter().map(|s| s.1).collect();
        assert_eq!(
            names,
            [Name::Folder(7), Name::Unknown, Name::Unknown, Name::Unknown]
        );
    }
}
