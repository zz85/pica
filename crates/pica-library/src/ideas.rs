//! Suggests albums: trips, busy days, and the best of each year, already narrowed
//! down to the photos worth looking at again. Does the same for any photos that the
//! user wants to pick from.
//!
//! What belongs together comes from [`crate::events`]. An idea is only that until
//! the user makes an album of it, or picks its photos.

use crate::{
    dates,
    glance::Glance,
    library::Shared,
    marks::Flag,
    review::{Scope, Shot},
    view::Event,
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// An album there could be.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Idea {
    pub name: String,
    /// When the first and the last of its photos were taken, or for a year, when
    /// that began and ended. Tells it from other ideas.
    pub span: (i64, i64),
    /// The best of them, newest first.
    pub best: Vec<u32>,
    /// One of each thing, however many there are.
    pub each: Vec<u32>,
    /// The best of all.
    pub cover: u32,
    /// All that aren't blurry, or notes. For picks, those too.
    pub all: Vec<u32>,
    /// How many of all nobody has looked at yet, so they may not deserve it.
    pub unseen: u32,
    /// The user asked which of all to pick. It isn't about an album.
    pub is_picks: bool,
}

/// Photos to pick from. If there are none, that's all of a scope.
#[derive(Clone, Debug, Default)]
pub struct Given {
    pub photos: Vec<u32>,
    /// Those that stand for their stacks.
    pub folded: Vec<u32>,
}

/// How many of an idea's photos.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Share {
    #[default]
    Best,
    Each,
    All,
}

impl Idea {
    pub fn photos(&self, share: Share) -> &Vec<u32> {
        match share {
            Share::Best => &self.best,
            Share::Each => &self.each,
            Share::All => &self.all,
        }
    }

    /// The shares that are worth telling apart, from few to many.
    pub fn shares(&self) -> Vec<Share> {
        let each = self.best.len() < self.each.len() && self.each.len() < self.all.len();
        match each {
            true => vec![Share::Best, Share::Each, Share::All],
            false => vec![Share::Best, Share::All],
        }
    }
}

/// Albums there could be, the newest first.
#[derive(Clone, Debug, Default)]
pub struct Ideas {
    pub ideas: Vec<Arc<Idea>>,
    /// Photos that nobody has looked at yet, although that's possible.
    pub waiting: u32,
    /// Whether there will be more to go by.
    pub is_busy: bool,
}

/// Fewer good photos than this aren't worth an album.
const FEWEST: usize = 12;
/// A day with so many was special, and so was an event with a name or of several
/// days that has some more than usual.
const BUSY: u32 = 40;
const NAMED: u32 = 20;
/// Nobody wants to go through more ideas than this.
const MOST: usize = 48;
/// No album of the best has more photos than this.
const LARGEST: usize = 80;
/// Photos of the same thing can be this far apart, in milliseconds and in
/// [`Glance::print`]. Other than for throwing one away, it's enough if they're
/// alike.
const SAME_THING: i64 = 20 * 60_000;
const ALIKE: u32 = 40;
/// If nobody has looked at them, photos taken this soon after another are alike.
const BURST: i64 = 3000;
/// What a photo is taken for until someone has looked at it.
const UNKNOWN: f32 = 0.3;

/// Finds albums there could be. Shots are given from new to old, and events say
/// where each begins. `albums` has the photos in every album there is, and
/// `declined` the ideas that the user didn't like.
pub(crate) fn ideas(
    shots: &[Shot],
    events: &[Event],
    albums: &[(i64, u32)],
    declined: &[(i64, i64)],
) -> Vec<Idea> {
    let mut found: Vec<(f64, Idea)> = Vec::new();
    let mut in_albums: HashMap<u32, Vec<i64>> = HashMap::new();
    for (album, photo) in albums {
        in_albums.entry(*photo).or_default().push(*album);
    }
    let is_new = |idea: &Idea| {
        let mut there: HashMap<i64, usize> = HashMap::new();
        for album in idea
            .best
            .iter()
            .filter_map(|photo| in_albums.get(photo))
            .flatten()
        {
            *there.entry(*album).or_default() += 1;
        }
        let most = there.into_values().max().unwrap_or(0);
        // Half of the best being in one album means that it's about the same.
        most * 2 < idea.best.len() && !declined.iter().any(|old| is_same(*old, idea.span))
    };
    // The event of each photo that could be an album.
    let mut in_events: HashMap<u32, usize> = HashMap::new();
    let ends = events[1.min(events.len())..]
        .iter()
        .map(|event| event.first as usize);
    let ends = ends.chain([shots.len()]);
    for (number, (event, end)) in events.iter().zip(ends).enumerate() {
        let shots = &shots[event.first as usize..end];
        let (first, last) = event.days();
        let days = last - first + 1;
        let special = event.name.is_some() || days > 1;
        if event.photos < BUSY && !(special && event.photos >= NAMED) {
            continue;
        }
        let name = event.name.clone().filter(|name| !name.is_empty());
        let span = (shots[shots.len() - 1].taken, shots[0].taken);
        let by_day = |shot: &Shot| dates::day(shot.taken) as i64;
        let by_hour = |shot: &Shot| shot.taken.div_euclid(3_600_000);
        let good = good(shots);
        let want = want(good.len()).min(LARGEST);
        let (best, each) = match days {
            1 => choose(&good, by_hour, want, false),
            _ => choose(&good, by_day, want, false),
        };
        let idea = Idea {
            name: name.or(event.near.clone()).unwrap_or_default(),
            cover: cover(&good),
            unseen: unseen(&good),
            all: good.iter().map(|shot| shot.photo).collect(),
            span,
            best,
            each,
            is_picks: false,
        };
        if idea.best.len() < FEWEST {
            continue;
        }
        in_events.extend(idea.all.iter().map(|photo| (*photo, number)));
        if is_new(&idea) {
            let trip = if event.name.is_some() { 2.0 } else { 1.0 };
            found.push(((idea.all.len() as f64).sqrt() * trip, idea));
        }
    }
    let year = |shot: &Shot| dates::civil(dates::day(shot.taken)).0;
    for of_year in shots.chunk_by(|a, b| year(a) == year(b)) {
        let year = year(&of_year[0]);
        let good = good(of_year);
        // Without having seen most of them, there's no telling which are best.
        if (unseen(&good) as usize) * 2 > good.len() || good.len() < BUSY as usize {
            continue;
        }
        let begin = |year: i16| dates::millis(jiff::civil::date(year, 1, 1).at(0, 0, 0, 0));
        // Weeks, so that one trip isn't all of it.
        let by_week = |shot: &Shot| dates::day(shot.taken) as i64 / 7;
        let (best, each) = choose(&good, by_week, want(good.len()).min(LARGEST), false);
        let idea = Idea {
            name: format!("Best of {year}"),
            cover: cover(&good),
            span: (begin(year), begin(year.saturating_add(1)) - 1),
            best,
            each,
            unseen: unseen(&good),
            all: good.iter().map(|shot| shot.photo).collect(),
            is_picks: false,
        };
        let mut there: HashMap<usize, usize> = HashMap::new();
        for event in idea.best.iter().filter_map(|photo| in_events.get(photo)) {
            *there.entry(*event).or_default() += 1;
        }
        // If there was little else that year, it would be the same album twice.
        let most = there.into_values().max().unwrap_or(0);
        if idea.best.len() >= FEWEST && most * 2 <= idea.best.len() && is_new(&idea) {
            found.push((f64::MAX, idea));
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.truncate(MOST);
    let mut ideas: Vec<Idea> = found.into_iter().map(|(_, idea)| idea).collect();
    ideas.sort_by_key(|idea| std::cmp::Reverse(idea.span.1));
    ideas
}

/// Whether two ideas are about the same time, although photos may have come or
/// gone since.
fn is_same(one: (i64, i64), other: (i64, i64)) -> bool {
    let both = one.1.min(other.1) - one.0.max(other.0);
    let all = one.1.max(other.1) - one.0.min(other.0);
    both >= 0 && both * 2 >= all
}

fn unseen(shots: &[&Shot]) -> u32 {
    shots.iter().filter(|shot| shot.glance.is_none()).count() as u32
}

/// Leaves out what nobody would put in an album.
fn good(shots: &[Shot]) -> Vec<&Shot> {
    let good = |shot: &&Shot| {
        shot.mark.flag() != Flag::Reject && (shot.is_liked() || !shot.is_empty() && !shot.is_note())
    };
    shots.iter().filter(good).collect()
}

fn score(shot: &Shot) -> f32 {
    let own = shot.glance.as_ref().map_or(UNKNOWN, Glance::score);
    // What the user likes is always better than what looks good.
    own + match (shot.mark.flag(), shot.mark.stars()) {
        (Flag::Pick, stars) => 20.0 + f32::from(stars),
        (_, stars @ 1..) => 10.0 + f32::from(stars),
        _ if shot.is_liked() => 5.0,
        _ => 0.0,
    }
}

fn cover(shots: &[&Shot]) -> u32 {
    let best = shots.iter().max_by(|a, b| score(a).total_cmp(&score(b)));
    best.map_or(0, |shot| shot.photo)
}

/// How many are worth looking at again. An hour of photos is worth more of them than a
/// day, but not that many.
fn want(shots: usize) -> usize {
    (4.0 * (shots as f64).sqrt()) as usize
}

/// The best photos of some, given from new to old, and one of each thing. The best
/// are `want` of those, with some of every part of the time, going by a number that's
/// the same for all photos in one. What the user has picked can stay in any case.
fn choose(
    shots: &[&Shot],
    part: impl Fn(&Shot) -> i64,
    want: usize,
    keeps_picks: bool,
) -> (Vec<u32>, Vec<u32>) {
    let mut order: Vec<usize> = (0..shots.len()).collect();
    order.sort_by(|a, b| score(shots[*b]).total_cmp(&score(shots[*a])).then(a.cmp(b)));
    // From the best to the worst, each keeps others of the same thing out.
    let mut is_in = vec![false; shots.len()];
    for at in order.iter().copied() {
        let shot = shots[at];
        let is_alike = |other: usize| {
            let other = shots[other];
            let stack = shot.stack.is_some() && shot.stack == other.stack;
            stack
                || match (&shot.glance, &other.glance) {
                    (Some(a), Some(b)) => a.print.apart(b.print) <= ALIKE,
                    _ => (shot.taken - other.taken).abs() <= BURST,
                }
        };
        let near = |other: &usize| (shot.taken - shots[*other].taken).abs() <= SAME_THING;
        let mut around = (0..at)
            .rev()
            .take_while(near)
            .chain((at + 1..shots.len()).take_while(near));
        is_in[at] = !around.any(|other| is_in[other] && is_alike(other));
    }
    let photo = |at: usize| shots[at].photo;
    let each: Vec<u32> = (0..shots.len())
        .filter(|at| is_in[*at])
        .map(photo)
        .collect();
    let stays = |at: usize| keeps_picks && shots[at].mark.flag() == Flag::Pick;
    let mut parts: HashMap<i64, Vec<usize>> = HashMap::new();
    for at in order.into_iter().filter(|at| is_in[*at]) {
        parts.entry(part(shots[at])).or_default().push(at);
    }
    // Busy days have a larger share. The worst of the one that has the most, for
    // its share, goes first.
    let mut parts: Vec<(f64, Vec<usize>)> = parts
        .into_values()
        .map(|photos| ((photos.len() as f64).sqrt(), photos))
        .collect();
    parts.sort_by_key(|(_, photos)| photos[0]);
    for _ in want..each.len() {
        // The worst comes last, so if that stays, all do.
        let could_go = |(_, photos): &&mut (f64, Vec<usize>)| {
            photos.last().is_some_and(|worst| !stays(*worst))
        };
        let most = parts.iter_mut().filter(could_go).max_by(|a, b| {
            let full = |part: &(f64, Vec<usize>)| part.1.len() as f64 / part.0;
            full(a).total_cmp(&full(b))
        });
        if let Some((_, photos)) = most {
            photos.pop();
        }
    }
    let mut chosen: Vec<usize> = parts.into_iter().flat_map(|(_, photos)| photos).collect();
    chosen.sort_unstable();
    (chosen.into_iter().map(photo).collect(), each)
}

impl Shared {
    /// Finds albums there could be for some photos, and begins to look at those
    /// that nobody has looked at yet.
    pub(crate) fn ideas(&self, scope: &Scope) -> Result<Ideas> {
        let view = self.in_scope(scope)?;
        let is_busy = self.look_closer(&view.photos);
        let (shots, papers) = self.shots(scope.source, &view.photos)?;
        let (waiting, _) = self.unseen(&shots, &papers);
        let (albums, declined) = {
            let reader = self.reader.lock().unwrap();
            (reader.in_albums()?, reader.declined()?)
        };
        let found = ideas(&shots, &view.events, &albums, &declined);
        Ok(Ideas {
            ideas: found.into_iter().map(Arc::new).collect(),
            waiting,
            is_busy,
        })
    }

    /// Chooses the best photos of an idea again, after more is known about them.
    pub(crate) fn choose_again(&self, idea: &Idea) -> Result<Idea> {
        let (mut shots, _) = self.shots(Some(crate::EVERYTHING), &idea.all)?;
        shots.sort_by_key(|shot| std::cmp::Reverse((shot.taken, shot.photo)));
        let good = good(&shots);
        let days: HashSet<i32> = good.iter().map(|shot| dates::day(shot.taken)).collect();
        let part = |shot: &Shot| match days.len() {
            1 => shot.taken.div_euclid(3_600_000),
            2..=60 => dates::day(shot.taken) as i64,
            _ => dates::day(shot.taken) as i64 / 7,
        };
        let want = match idea.is_picks {
            true => want(good.len()),
            false => want(good.len()).min(LARGEST),
        };
        let (best, each) = choose(&good, part, want, idea.is_picks);
        Ok(Idea {
            cover: cover(&good),
            best,
            each,
            unseen: unseen(&good),
            all: match idea.is_picks {
                true => shots.iter().map(|shot| shot.photo).collect(),
                false => good.iter().map(|shot| shot.photo).collect(),
            },
            ..idea.clone()
        })
    }

    /// Chooses which photos to pick. Begins to look at those that nobody has looked at
    /// yet, and returns whether that will take a moment.
    pub(crate) fn picks(&self, scope: &Scope, given: &Given) -> Result<(Idea, bool)> {
        let all = match given.photos.is_empty() {
            true => self.in_scope(scope)?.photos.to_vec(),
            false => self.with_stacks(given),
        };
        let is_busy = self.look_closer(&all);
        let idea = Idea {
            all,
            is_picks: true,
            ..Idea::default()
        };
        Ok((self.choose_again(&idea)?, is_busy))
    }

    /// Photos together with the others of their stacks, unless those are hidden.
    fn with_stacks(&self, given: &Given) -> Vec<u32> {
        let stacks = self.stacks.all();
        let stack = |photo: &u32| stacks.get(*photo as usize).copied().flatten();
        let folded: HashSet<_> = given.folded.iter().filter_map(stack).collect();
        let columns = self.columns.read().unwrap();
        let others = (0..).zip(stacks.iter()).filter(|(photo, stack)| {
            let is_shown = columns.shown.get(*photo as usize).copied().unwrap_or(false);
            is_shown && stack.is_some_and(|stack| folded.contains(&stack))
        });
        let mut all: Vec<u32> = others.map(|(photo, _)| photo).collect();
        all.extend(&given.photos);
        all.sort_unstable();
        all.dedup();
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{glance::Print, marks::Mark};

    const MINUTE: i64 = 60_000;
    const DAY: i64 = 1440 * MINUTE;
    const NOON: i64 = 1_700_049_600_000;

    /// A photo at some time before the newest one, of a thing with a number.
    fn shot(photo: u32, ago: i64, beauty: f32, thing: u32) -> Shot {
        let bits =
            |from: u32| (0..64).fold(0u64, |all, at| all | u64::from(from >> (at % 7) & 1) << at);
        Shot {
            photo,
            taken: NOON - ago,
            glance: Some(Glance {
                beauty,
                is_note: false,
                faces: None,
                sharp: 2.0,
                light: (0.1, 0.9),
                print: Print([
                    bits(thing),
                    bits(thing * 3),
                    bits(thing * 5),
                    bits(thing * 11),
                ]),
                hash: 0,
            }),
            ..Shot::default()
        }
    }

    fn event(first: u32, shots: &[Shot], name: Option<&str>) -> Event {
        let taken = |shot: Option<&Shot>| shot.unwrap().taken;
        Event {
            first,
            photos: shots.len() as u32,
            taken: (taken(shots.last()), taken(shots.first())),
            name: name.map(Into::into),
            near: None,
            cover: 0,
        }
    }

    /// A trip of three days with 20 photos on each, all of different things.
    fn trip(first: u32, ago: i64) -> Vec<Shot> {
        let shot = |at: u32| {
            let ago = ago + i64::from(at / 20) * DAY + i64::from(at % 20) * 25 * MINUTE / 2;
            shot(first + at, ago, (at % 10) as f32 / 10.0, at + 1)
        };
        (0..60).map(shot).collect()
    }

    #[test]
    fn a_trip_becomes_an_album_of_its_best_photos() {
        let mut shots = trip(0, 0);
        // Nobody would put these in an album.
        shots[3].glance.as_mut().unwrap().sharp = 0.1;
        shots[4].names = vec!["Screenshot.png".into()];
        shots[5].mark = Mark::default().with_flag(Flag::Reject);
        shots[6].mark = Mark::default().with_stars(1);
        shots[6].glance = None;
        let events = [event(0, &shots, Some("Lisbon"))];
        let found = ideas(&shots, &events, &[], &[]);
        let idea = found.iter().find(|idea| idea.name == "Lisbon").unwrap();
        assert_eq!(idea.all.len(), 57);
        assert!(
            (FEWEST..57).contains(&idea.best.len()),
            "{}",
            idea.best.len()
        );
        assert!(
            idea.best.contains(&6) && idea.cover == 6,
            "the user likes it"
        );
        assert!(idea.best.iter().all(|photo| idea.all.contains(photo)));
        assert!(idea.best.is_sorted(), "newest first");
        assert_eq!(idea.unseen, 1);
        // Some of every day.
        for day in 0..3 {
            let of_day = |photo: &&u32| **photo / 20 == day;
            assert!(idea.best.iter().filter(of_day).count() > 3, "{day}");
        }
    }

    #[test]
    fn the_best_of_a_year_is_more_than_one_trip() {
        let trips: Vec<Vec<Shot>> = (0..3)
            .map(|at| trip(at * 60, i64::from(at) * 20 * DAY))
            .collect();
        let names = |trips: &[Vec<Shot>], declined: &[(i64, i64)]| -> Vec<String> {
            let events: Vec<Event> = trips
                .iter()
                .enumerate()
                .map(|(at, shots)| event(at as u32 * 60, shots, Some("Lisbon")))
                .collect();
            let found = ideas(&trips.concat(), &events, &[], declined);
            found.into_iter().map(|idea| idea.name).collect()
        };
        assert_eq!(names(&trips[..1], &[]), ["Lisbon"]);
        // Also if the user has said no to that.
        assert!(names(&trips[..1], &[(NOON - 3 * DAY, NOON)]).is_empty());
        let all = names(&trips, &[]);
        assert_eq!(all.len(), 4);
        assert!(all.contains(&"Best of 2023".into()), "{all:?}");
    }

    #[test]
    fn what_is_an_album_or_was_declined_does_not_come_up_again() {
        let shots = trip(0, 0);
        let events = [event(0, &shots, Some("Lisbon"))];
        let is_there = |albums: &[(i64, u32)], declined: &[(i64, i64)]| {
            let found = ideas(&shots, &events, albums, declined);
            found.iter().any(|idea| idea.name == "Lisbon")
        };
        let best = ideas(&shots, &events, &[], &[]);
        let idea = best.iter().find(|idea| idea.name == "Lisbon").unwrap();
        let album: Vec<(i64, u32)> = idea.best.iter().map(|photo| (5, *photo)).collect();
        assert!(is_there(&[], &[]));
        assert!(!is_there(&album, &[]));
        assert!(is_there(&album[..3], &[]));
        // Two more photos were found since.
        let (first, last) = idea.span;
        assert!(!is_there(&[], &[(first - 9 * MINUTE, last)]));
        assert!(is_there(&[], &[(first - 9 * DAY, last)]));
    }

    #[test]
    fn small_and_ordinary_days_are_no_ideas() {
        let shots = &trip(0, 0)[..20];
        assert!(ideas(shots, &[event(0, shots, None)], &[], &[]).is_empty());
        let named = [event(0, shots, Some("Porto"))];
        assert_eq!(ideas(shots, &named, &[], &[]).len(), 1);
    }

    #[test]
    fn of_the_same_thing_only_the_best_is_chosen() {
        let shots: Vec<Shot> = (0..30)
            .map(|at| {
                shot(
                    at,
                    i64::from(at) * MINUTE,
                    (at % 3) as f32 / 3.0,
                    at / 3 + 1,
                )
            })
            .collect();
        let good: Vec<&Shot> = shots.iter().collect();
        let (chosen, each) = choose(&good, |_| 0, 30, false);
        assert_eq!(chosen.len(), 10);
        assert_eq!(chosen, each);
        assert!(chosen.iter().all(|photo| photo % 3 == 2), "{chosen:?}");
        // The same again an hour later is something else.
        let mut shots = shots;
        shots.push(shot(30, 100 * MINUTE, 0.0, 10));
        let good: Vec<&Shot> = shots.iter().collect();
        assert_eq!(choose(&good, |_| 0, 30, false).1.len(), 11);
    }

    #[test]
    fn what_the_user_picked_stays_among_the_best() {
        let mut shots = trip(0, 0);
        let picked: Vec<u32> = (10..50).collect();
        for photo in &picked {
            shots[*photo as usize].mark = Mark::default().with_flag(Flag::Pick);
        }
        let good: Vec<&Shot> = shots.iter().collect();
        let day = |shot: &Shot| dates::day(shot.taken) as i64;
        let (best, each) = choose(&good, day, 30, true);
        assert_eq!((best, each.len()), (picked, 60));
        // For an album, there would be too many.
        assert_eq!(choose(&good, day, 30, false).0.len(), 30);
    }

    #[test]
    fn there_are_never_too_many() {
        let all: Vec<Shot> = (0..80)
            .flat_map(|n| trip(n * 60, i64::from(n) * 9 * DAY))
            .collect();
        let events: Vec<Event> = (0..80)
            .map(|n| event(n * 60, &all[n as usize * 60..][..60], Some("Trip")))
            .collect();
        let found = ideas(&all, &events, &[], &[]);
        assert_eq!(found.len(), MOST);
        assert!(found.is_sorted_by_key(|idea| std::cmp::Reverse(idea.span.1)));
        assert!(found.iter().all(|idea| idea.best.len() <= LARGEST));
    }
}
