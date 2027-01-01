//! Finds out which photos are the same shot in different bytes: made smaller by
//! a service, converted by a phone, or saved again by something else.
//!
//! Photos taken in the same second are compared if one is in a cloud library
//! where the other isn't. What's found is saved as pairs, so it can be looked at
//! and taken back, and the user has the last word. Edits, stars and flags are
//! shared by all versions of a shot, and the timeline shows the best of them.

use crate::{
    catalog::{Catalog, Twin, Why},
    edits,
    library::Shared,
    marks::Mark,
    priority,
    similar::{SAME, Sketch},
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Condvar, Mutex, RwLock},
    time::Duration,
};

/// Changes come one after another, so this waits for some more.
const PATIENCE: Duration = Duration::from_millis(500);
/// Clocks that stand still make many photos of the same second. Then it says
/// nothing.
const MOST: usize = 40;

#[derive(Default)]
pub struct Versions {
    state: Mutex<State>,
    ready: Condvar,
    groups: RwLock<Arc<Groups>>,
}

#[derive(Default)]
struct State {
    needed: bool,
    /// Photos that can only be compared once they have a thumbnail.
    waiting: HashSet<u32>,
}

/// Which photos are versions of the same shot.
#[derive(Debug, Default, PartialEq)]
pub struct Groups {
    of: HashMap<u32, u32>,
    members: HashMap<u32, Vec<u32>>,
}

impl Groups {
    /// Puts pairs together. What the user said goes first, and nothing joins two
    /// photos they told apart.
    pub fn new(twins: &[Twin]) -> Self {
        let mut groups = Self::default();
        let apart: HashSet<(u32, u32)> = twins
            .iter()
            .filter(|twin| !twin.same)
            .map(|twin| (twin.photo, twin.other))
            .collect();
        let told = |twin: &&Twin| twin.why == Why::Told;
        let same = twins.iter().filter(|twin| twin.same);
        for twin in same.clone().filter(told).chain(same.filter(|t| !told(t))) {
            let (a, b) = (groups.all(twin.photo), groups.all(twin.other));
            let is_apart = |a: u32, b: u32| apart.contains(&(a.min(b), a.max(b)));
            let clash = a.iter().any(|&a| b.iter().any(|&b| is_apart(a, b)));
            if clash || a.contains(&twin.other) {
                continue;
            }
            let mut all = [a, b].concat();
            all.sort_unstable();
            for photo in &all {
                groups.members.remove(photo);
                groups.of.insert(*photo, all[0]);
            }
            groups.members.insert(all[0], all);
        }
        groups
    }

    pub fn is_empty(&self) -> bool {
        self.of.is_empty()
    }

    /// The number all versions of a shot have in common, if it has several.
    pub fn of(&self, photo: u32) -> Option<u32> {
        self.of.get(&photo).copied()
    }

    /// All versions of a shot, in the order of their numbers.
    pub fn all(&self, photo: u32) -> Vec<u32> {
        let members = self.of(photo).and_then(|group| self.members.get(&group));
        members.cloned().unwrap_or_else(|| vec![photo])
    }
}

impl Versions {
    pub fn groups(&self) -> Arc<Groups> {
        self.groups.read().unwrap().clone()
    }

    /// Reads the pairs again after they have changed.
    pub fn load(&self, catalog: &Catalog) -> Result<()> {
        let groups = Groups::new(&catalog.twins()?);
        *self.groups.write().unwrap() = Arc::new(groups);
        Ok(())
    }

    /// Photos have come or changed.
    pub fn look_again(&self) {
        self.state.lock().unwrap().needed = true;
        self.ready.notify_all();
    }

    /// A photo has a thumbnail now.
    pub fn sharpened(&self, photo: u32) {
        let mut state = self.state.lock().unwrap();
        if state.waiting.remove(&photo) {
            state.needed = true;
            self.ready.notify_all();
        }
    }

    pub fn wake(&self) {
        drop(self.state.lock().unwrap());
        self.ready.notify_all();
    }

    fn wait(&self, shared: &Shared) -> bool {
        let mut state = self.state.lock().unwrap();
        while !shared.closing() && !state.needed {
            state = self.ready.wait(state).unwrap();
        }
        drop(state);
        if !shared.closing() {
            std::thread::sleep(PATIENCE);
        }
        self.state.lock().unwrap().needed = false;
        !shared.closing()
    }
}

pub fn run(shared: &Shared) {
    priority::background();
    while shared.versions.wait(shared) {
        if let Err(error) = look(shared) {
            shared.report(&error.context("The same photos in different places can't be found"));
        }
    }
}

/// What's needed to tell whether two photos are the same shot.
#[derive(Clone, Debug)]
struct Shot {
    photo: u32,
    /// The drives it's on, and the cloud libraries.
    drives: u64,
    clouds: u64,
    shape: f32,
    /// Without endings, one for each copy.
    names: Vec<String>,
}

/// Two photos that may be the same shot.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guess {
    Same(u32, u32),
    /// Only if they look the same.
    Compare(u32, u32),
}

fn look(shared: &Shared) -> Result<()> {
    let (clouds, known) = {
        let catalog = shared.catalog.lock().unwrap();
        let services = catalog.services()?;
        let clouds = services.iter().map(|s| crate::catalog::place(s.0));
        let known = catalog.twins()?.into_iter().map(|t| (t.photo, t.other));
        let known: HashSet<(u32, u32)> = known.collect();
        (clouds.fold(0, |all, one| all | one), known)
    };
    if clouds == 0 {
        return Ok(());
    }
    let mut all: Vec<(i64, u32)> = {
        let columns = shared.columns.read().unwrap();
        let photos = (0..).zip(columns.taken.iter().zip(&columns.places));
        let there = photos.filter(|(_, (_, places))| **places != 0);
        there
            .map(|(photo, (taken, _))| (taken.div_euclid(1000), photo))
            .collect()
    };
    all.sort_unstable();
    let mut found = Vec::new();
    let mut waiting = HashSet::new();
    for same_second in all.chunk_by(|a, b| a.0 == b.0) {
        if !(2..=MOST).contains(&same_second.len()) {
            continue;
        }
        let mut shots: Vec<Shot> = {
            let columns = shared.columns.read().unwrap();
            let shot = |&(_, photo): &(i64, u32)| {
                let places = columns.places[photo as usize];
                Shot {
                    photo,
                    drives: places & !clouds,
                    clouds: places & clouds,
                    shape: columns.shapes[photo as usize],
                    names: Vec::new(),
                }
            };
            same_second.iter().map(shot).collect()
        };
        if shots.iter().all(|s| s.clouds == shots[0].clouds) {
            continue;
        }
        let catalog = shared.reader.lock().unwrap();
        for shot in &mut shots {
            let names = catalog.names(shot.photo)?;
            shot.names = names.iter().map(|name| stem(name)).collect();
        }
        drop(catalog);
        for guess in guesses(&shots) {
            let (Guess::Same(photo, other) | Guess::Compare(photo, other)) = guess;
            if known.contains(&(photo, other)) {
                continue;
            }
            let (same, why) = match guess {
                Guess::Same(..) => (true, Why::Name),
                Guess::Compare(..) => {
                    let missing = [photo, other].map(|p| (p, shared.thumbs.has(p)));
                    let missing = missing.iter().filter(|(_, there)| !there);
                    let missing: Vec<u32> = missing.map(|(photo, _)| *photo).collect();
                    if !missing.is_empty() {
                        waiting.extend(missing);
                        continue;
                    }
                    let sketch =
                        |photo| Result::<_>::Ok(Sketch::new(&edits::small(shared, photo)?));
                    let Ok((a, b)) = sketch(photo).and_then(|a| Ok((a, sketch(other)?))) else {
                        continue;
                    };
                    (a.difference(&b) <= SAME, Why::Look)
                }
            };
            found.push(Twin {
                photo,
                other,
                same,
                why,
            });
        }
        if shared.closing() {
            return Ok(());
        }
    }
    shared.versions.state.lock().unwrap().waiting = waiting;
    if found.is_empty() {
        return Ok(());
    }
    let mut catalog = shared.catalog.lock().unwrap();
    catalog.transaction(|catalog| {
        for twin in &found {
            // One may have gone meanwhile.
            if catalog.facts_of(twin.photo)?.is_some() && catalog.facts_of(twin.other)?.is_some() {
                catalog.set_twin(*twin)?;
            }
        }
        Ok(())
    })?;
    shared.versions.load(&catalog)?;
    let new: Vec<u32> = found.iter().filter(|t| t.same).map(|t| t.photo).collect();
    share(shared, &mut catalog, &new)?;
    drop(catalog);
    shared.rebuild_view();
    (shared.changed)();
    Ok(())
}

/// Goes through photos taken in the same second.
fn guesses(shots: &[Shot]) -> Vec<Guess> {
    // Two photos in one cloud library are there because the user put them there,
    // and on drives alone there's nothing to link.
    let apart = |a: &Shot, b: &Shot| a.clouds & b.clouds == 0 && a.clouds | b.clouds != 0;
    let shaped = |a: &Shot, b: &Shot| {
        let known = a.shape > 0.0 && b.shape > 0.0;
        !known || (a.shape / b.shape - 1.0).abs() < 0.02
    };
    let named = |a: &Shot, b: &Shot| a.names.iter().any(|name| b.names.contains(name));
    let near = |a: &Shot, b: &Shot| (a.drives | a.clouds) & (b.drives | b.clouds) != 0;
    let mut guesses = Vec::new();
    for (i, a) in shots.iter().enumerate() {
        for b in &shots[i + 1..] {
            if !apart(a, b) || !shaped(a, b) {
                continue;
            }
            // Whether something else in the same place would do as well.
            let rival = |own: &Shot, theirs: &Shot, by_name: bool| {
                shots.iter().any(|other| {
                    other.photo != own.photo
                        && other.photo != theirs.photo
                        && near(other, own)
                        && apart(other, theirs)
                        && shaped(other, theirs)
                        && (!by_name || named(other, theirs))
                })
            };
            let by_name = named(a, b);
            if !by_name && counted(&a.names, &b.names)
                || rival(a, b, by_name)
                || rival(b, a, by_name)
            {
                continue;
            }
            let (photo, other) = (a.photo.min(b.photo), a.photo.max(b.photo));
            guesses.push(match by_name {
                true => Guess::Same(photo, other),
                false => Guess::Compare(photo, other),
            });
        }
    }
    guesses
}

/// Whether two photos only differ in a number at the end of their names, given
/// without endings. Cameras count, so these are two shots of a series.
pub fn counted(names: &[String], others: &[String]) -> bool {
    let mut pairs = names
        .iter()
        .flat_map(|a| others.iter().map(move |b| (a, b)));
    pairs.any(|(a, b)| {
        let text = |name: &str| name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        a != b && text(a) < a.len() && text(b) < b.len() && a[..text(a)] == b[..text(b)]
    })
}

/// The part of a file's name that stays when it's converted or copied.
pub fn stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let stem = match stem.strip_suffix(')').and_then(|s| s.rsplit_once('(')) {
        Some((before, number))
            if !before.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            before.trim_end()
        }
        _ => stem,
    };
    stem.to_lowercase()
}

/// Gives all versions of some shots the same edit, stars and flag, if one of them
/// has any. Those that have their own keep them.
pub fn share(shared: &Shared, catalog: &mut Catalog, photos: &[u32]) -> Result<()> {
    let groups = shared.versions.groups();
    let (mut marks, mut edits) = (Vec::new(), Vec::new());
    let shots: HashSet<u32> = photos.iter().filter_map(|&p| groups.of(p)).collect();
    for shot in shots {
        let all = groups.all(shot);
        let mark = |photo: &u32| shared.marks.get(*photo).said();
        let unmarked = |photo: &&u32| mark(photo) == Mark::default();
        if let Some(best) = all.iter().find(|photo| !unmarked(photo)).map(mark) {
            marks.extend(all.iter().filter(unmarked).map(|photo| (*photo, best)));
        }
        if let Some(edit) = all.iter().find_map(|&photo| shared.edit(photo)) {
            let plain = all.iter().filter(|p| shared.edit(**p).is_none());
            edits.extend(plain.map(|photo| (*photo, edit.clone())));
        }
    }
    for (photo, mark) in &marks {
        shared.marks.set(*photo, *mark);
    }
    for (photo, edit) in &edits {
        let mut all = shared.edits.write().unwrap();
        all.insert(*photo, edit.clone());
        shared.marks.set_edited(*photo, true);
    }
    catalog.transaction(|catalog| {
        for (photo, mark) in &marks {
            catalog.set_mark(*photo, *mark)?;
        }
        for (photo, edit) in &edits {
            catalog.set_edit(*photo, edit)?;
        }
        Ok(())
    })?;
    let edited: Vec<u32> = edits.iter().map(|edit| edit.0).collect();
    shared.sharpener.develop(&edited);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn twin(photo: u32, other: u32, same: bool, why: Why) -> Twin {
        Twin {
            photo,
            other,
            same,
            why,
        }
    }

    #[test]
    fn groups_never_join_what_the_user_told_apart() {
        let groups = Groups::new(&[
            twin(1, 2, true, Why::Name),
            twin(2, 3, true, Why::Look),
            twin(1, 3, false, Why::Told),
            twin(3, 9, true, Why::Told),
            twin(5, 6, false, Why::Look),
        ]);
        // 3 belongs to 9, and 2 can only be with one of the others.
        assert_eq!(groups.all(9), [3, 9]);
        assert_eq!(groups.all(2), [1, 2]);
        assert_eq!((groups.of(1), groups.of(2)), (Some(1), Some(1)));
        assert_eq!((groups.of(5), groups.all(5)), (None, vec![5]));
        let chain = Groups::new(&[
            twin(1, 2, true, Why::Name),
            twin(3, 4, true, Why::Name),
            twin(2, 3, true, Why::Name),
            twin(1, 4, true, Why::Name),
        ]);
        assert_eq!(chain.all(3), [1, 2, 3, 4]);
        assert_eq!(chain.members.len(), 1);
        assert!(Groups::new(&[]).is_empty());
    }

    const LAPTOP: u64 = 1;
    const AMAZON: u64 = 2;
    const GOOGLE: u64 = 4;

    fn shot(photo: u32, drives: u64, clouds: u64, name: &str) -> Shot {
        Shot {
            photo,
            drives,
            clouds,
            shape: 1.5,
            names: vec![stem(name)],
        }
    }

    #[test]
    fn the_same_name_at_the_same_second_is_the_same_shot() {
        let original = shot(0, LAPTOP, AMAZON, "IMG_1.HEIC");
        let small = shot(1, 0, GOOGLE, "img_1(1).jpg");
        let both = [original.clone(), small.clone()];
        assert_eq!(guesses(&both), [Guess::Same(0, 1)]);
        // Another shape is another picture, unless it's not known.
        let mut cropped = small.clone();
        cropped.shape = 1.0;
        assert_eq!(guesses(&[original.clone(), cropped.clone()]), []);
        cropped.shape = 0.0;
        assert_eq!(guesses(&[original.clone(), cropped]), [Guess::Same(0, 1)]);
        // Someone put both in there, or neither is in a cloud.
        let twice = shot(2, 0, AMAZON, "IMG_1.jpg");
        assert_eq!(guesses(&[original.clone(), twice]), []);
        let copy = shot(3, 8, 0, "IMG_1.jpg");
        assert_eq!(guesses(&[shot(4, LAPTOP, 0, "IMG_1.jpg"), copy]), []);
    }

    #[test]
    fn what_could_be_either_is_left_alone() {
        let small = shot(9, 0, GOOGLE, "IMG_2.jpg");
        let burst = [
            shot(0, LAPTOP, 0, "IMG_1.jpg"),
            shot(1, LAPTOP, 0, "IMG_2.jpg"),
            small.clone(),
        ];
        assert_eq!(guesses(&burst), [Guess::Same(1, 9)]);
        // A photo and its RAW file have the same name.
        let raw = [
            shot(0, LAPTOP, 0, "IMG_2.dng"),
            shot(1, LAPTOP, 0, "IMG_2.jpg"),
            small,
        ];
        assert_eq!(guesses(&raw), []);
        let raw_free = |photo| shot(photo, 0, GOOGLE, "IMG_2.jpg");
        let renamed = shot(9, 0, GOOGLE, "vacation.jpg");
        assert_eq!(
            guesses(&[burst[0].clone(), renamed.clone()]),
            [Guess::Compare(0, 9)]
        );
        assert_eq!(guesses(&[burst[0].clone(), raw_free(9)]), []);
        let either = [burst[0].clone(), burst[1].clone(), renamed];
        assert_eq!(guesses(&either), []);
    }

    #[test]
    fn stems() {
        for (name, expected) in [
            ("IMG_1.JPG", "img_1"),
            ("IMG_1 (2).jpg", "img_1"),
            ("IMG_1(2).jpg", "img_1"),
            ("(2).jpg", "(2)"),
            ("Party (best).jpg", "party (best)"),
            ("2026-01-01 at 10.00.00.png", "2026-01-01 at 10.00.00"),
            ("plain", "plain"),
        ] {
            assert_eq!(stem(name), expected);
        }
    }
}
