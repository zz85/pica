//! Suggests which photos could go: the same picture twice, worse shots of the same
//! thing, blurry ones, and screenshots.
//!
//! Nothing happens to them here. What the user likes in any way is never
//! suggested: picks, stars, edits, favorites, and what's in an album.

use crate::{
    catalog::{Catalog, Paper},
    dates::Origin,
    glance::Glance,
    glances::{MOMENT, is_same_moment},
    library::{Reach, Shared},
    marks::{Filter, Flag, Mark},
    media,
    versions::{counted, stem},
    view::{Part, Show, View, Wish, covers},
    why::{Verdict, Why},
};
use anyhow::Result;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
};

/// What speaks against a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Fault {
    /// The same file is on the same drive again.
    #[default]
    Copied,
    /// The same picture is there again, but not in the same bytes.
    Double,
    /// There's a better shot of the same thing.
    Similar,
    /// There's not much to see on it.
    Blurry,
    /// It's a screenshot, or of something to look up later.
    Note,
}

impl Fault {
    pub const ALL: [Self; 5] = [
        Self::Copied,
        Self::Double,
        Self::Similar,
        Self::Blurry,
        Self::Note,
    ];
}

/// Photos that could go because of one fault, next to those they are compared
/// with.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Faulty {
    pub fault: Fault,
    /// In the order they are shown. In each part, the ones to keep come first.
    pub photos: Vec<u32>,
    /// What to call each part of the list, and how many photos it has.
    pub parts: Vec<(String, u32)>,
    /// Those that could go, by number, and how many bytes that would free.
    pub could_go: Vec<(u32, u64)>,
    /// What was decided about each photo and why, by number.
    pub verdicts: Vec<(u32, Verdict)>,
}

impl Faulty {
    /// Adds a part. What could go of it is what the verdicts say.
    fn add(&mut self, name: String, photos: Vec<(&Shot, Verdict)>) {
        self.parts.push((name, photos.len() as u32));
        for (shot, verdict) in photos {
            self.photos.push(shot.photo);
            if verdict.goes {
                self.could_go.push((shot.photo, shot.bytes));
            }
            self.verdicts.push((shot.photo, verdict));
        }
    }

    fn sort(&mut self) {
        self.could_go.sort_unstable();
        self.verdicts.sort_by_key(|own| own.0);
    }

    /// What was decided about a photo, if it's in the list.
    pub fn verdict(&self, photo: u32) -> Option<&Verdict> {
        let verdicts = &self.verdicts;
        let found = verdicts.binary_search_by_key(&photo, |own| own.0);
        found.ok().map(|at| &verdicts[at].1)
    }

    /// Whether a photo could go.
    pub fn is_suggested(&self, photo: u32) -> bool {
        let found = self.could_go.binary_search_by_key(&photo, |own| own.0);
        found.is_ok()
    }

    /// The same if these photos have to stay. What they were compared with leaves
    /// the list with them, unless there's another one that could go.
    pub fn without(&self, photos: &[u32]) -> Self {
        let photos: HashSet<u32> = photos.iter().copied().collect();
        let could_go = self.could_go.iter();
        let mut left = Self {
            fault: self.fault,
            could_go: could_go
                .filter(|own| !photos.contains(&own.0))
                .copied()
                .collect(),
            ..Self::default()
        };
        let mut start = 0;
        for (name, count) in &self.parts {
            let part = &self.photos[start..start + *count as usize];
            start += part.len();
            // If all of them could go, those that stay have no business here.
            let all = part.iter().all(|photo| self.is_suggested(*photo));
            let stays = |photo: &&u32| !all || left.is_suggested(**photo);
            let part: Vec<u32> = part.iter().filter(stays).copied().collect();
            if part.iter().any(|photo| left.is_suggested(*photo)) {
                left.parts.push((name.clone(), part.len() as u32));
                for photo in &part {
                    let verdict = match photos.contains(photo) {
                        true => Some(Verdict::stays([], Why::Kept)),
                        false => self.verdict(*photo).cloned(),
                    };
                    left.verdicts.extend(verdict.map(|own| (*photo, own)));
                }
                left.photos.extend(part);
            }
        }
        left.sort();
        left
    }
}

/// What could go, of some photos.
#[derive(Clone, Debug, Default)]
pub struct Review {
    /// One for each fault, in the order of [`Fault::ALL`].
    pub faulty: [Arc<Faulty>; 5],
    pub photos: u32,
    /// How many of them are about to be looked at.
    pub waiting: u32,
    /// How many could be looked at too, but only will be if somebody asks for a
    /// [`Search::Everything`].
    pub rest: u32,
    /// Whether all of them count, and not only those taken at the same time.
    pub is_thorough: bool,
    /// Whether there will be more to find.
    pub is_busy: bool,
    /// Those that can only be looked at once they have a preview.
    pub unseen: Vec<u32>,
    /// The ones among these that are most likely there twice.
    pub likely: Vec<u32>,
    /// What the user has rejected.
    pub rejected: Vec<u32>,
}

/// How far to go to find what could go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Search {
    /// Nothing is looked at for it. What's known by now has to do.
    Known,
    /// Photos that a camera took in the same second are compared. That leaves out
    /// nearly all, and most duplicates are among them. If no more than this are
    /// left after that, or somebody has asked for everything before, all are.
    SameTime(u32),
    /// Every photo is looked at, and compared with all others.
    Everything,
}

/// Some of the photos: a part of a source, of the library, or of everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub source: Option<i64>,
    pub part: Part,
    pub show: Show,
    pub filter: Filter,
}

/// A photo and what's known about it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Shot {
    pub photo: u32,
    pub taken: i64,
    /// Whether that's from a camera.
    pub is_dated: bool,
    /// Whether it's from a camera, or in the name of a file.
    pub is_noted: bool,
    pub mark: Mark,
    /// The user likes it, going by something else than the mark.
    pub is_precious: bool,
    /// The user has said that it stays, which doesn't make it a better one.
    pub is_spared: bool,
    /// It's also somewhere else, in other bytes.
    pub has_versions: bool,
    /// Where it is, with all of its versions.
    pub places: u64,
    pub shape: f32,
    pub pixels: (u32, u32),
    /// Of all files here.
    pub bytes: u64,
    /// Of the largest one.
    pub size: u64,
    pub has_camera: bool,
    /// What its files are called.
    pub names: Vec<String>,
    pub stack: Option<u32>,
    pub glance: Option<Glance>,
    pub has_thumb: bool,
}

impl Shot {
    /// Whether the user cares about it.
    pub fn is_liked(&self) -> bool {
        self.is_precious || self.mark != Mark::default() && self.mark.flag() != Flag::Reject
    }

    /// Whether it can be suggested to go at all.
    fn may_go(&self) -> bool {
        !self.is_liked() && !self.is_spared
    }

    /// How many pixels it has. Zero if nobody knows.
    fn area(&self) -> u64 {
        u64::from(self.pixels.0) * u64::from(self.pixels.1)
    }

    fn is_raw(&self) -> bool {
        let mut names = self.names.iter();
        names.any(|name| media::is_raw(Path::new(name)))
    }

    pub fn is_empty(&self) -> bool {
        let glance = self.glance.as_ref();
        glance.is_some_and(|glance| glance.is_blurry() || glance.is_empty())
    }

    /// Whether it's a picture of a screen, or a note.
    pub fn is_note(&self) -> bool {
        !self.as_note().is_empty()
    }

    /// Why it's a picture of a screen, or a note. Nothing if it isn't.
    fn as_note(&self) -> Vec<Why> {
        let called = |name: &String| {
            let name = name.to_lowercase();
            NAMES.iter().any(|own| name.contains(own))
        };
        let is_png = |name: &String| name.to_lowercase().ends_with(".png");
        let (short, long) = (
            self.pixels.0.min(self.pixels.1),
            self.pixels.0.max(self.pixels.1),
        );
        let is_screen =
            !self.has_camera && SCREENS.contains(&(short, long)) && self.names.iter().any(is_png);
        let glance = self.glance.as_ref();
        let is_paper = glance.is_some_and(|glance| glance.is_plain_note() && !glance.is_empty());
        let named = self.names.iter().any(called).then_some(Why::Named);
        let screen = is_screen.then_some(Why::Screen);
        let paper = is_paper.then_some(Why::Paper);
        named.into_iter().chain(screen).chain(paper).collect()
    }

    /// Everything that speaks against it by itself.
    fn faults(&self) -> Vec<Why> {
        let mut why = self.as_note();
        why.extend(self.glance.iter().flat_map(Glance::faults));
        why
    }

    fn name(&self) -> Option<&str> {
        self.names.first().map(String::as_str)
    }

    /// Whether it's in a phone's own format.
    fn is_heic(&self) -> bool {
        let first = self.name().unwrap_or("").to_lowercase();
        first.ends_with(".heic") || first.ends_with(".heif")
    }

    /// Why it stays if that's not because of what it was compared with.
    fn own_reason(&self, or: Why) -> Why {
        match (self.is_liked(), self.is_spared) {
            (true, _) => Why::liked(self.mark),
            (false, true) => Why::Kept,
            (false, false) => or,
        }
    }

    /// Of the same picture in several files, the one with the highest of these is
    /// the one to keep.
    fn worth(&self) -> impl Ord + use<> {
        (
            // A smaller one never takes the place of a larger one, even if it's the
            // one that the user likes. Then both stay.
            self.area(),
            self.is_liked(),
            self.has_versions,
            self.has_camera,
            // Smaller, but there's more in it.
            self.is_heic(),
            self.size,
            std::cmp::Reverse((self.name().map_or(0, str::len), self.photo)),
        )
    }

    /// What decided that another file of the same picture is worth more. Goes
    /// through the same as [`Self::worth`].
    fn less_than(&self, kept: &Self) -> Why {
        let of_kept = [
            (kept.is_liked(), self.is_liked(), Why::liked(kept.mark)),
            (kept.has_versions, self.has_versions, Why::Elsewhere),
            (kept.has_camera, self.has_camera, Why::Camera),
            (kept.is_heic(), self.is_heic(), Why::Heic),
        ];
        let decided = of_kept.into_iter().find(|(kept, own, _)| kept != own);
        match (self.area(), kept.area()) {
            (own @ 1.., other) if own < other => Why::Pixels(own, other),
            (own, other) if own == other && decided.is_some() => decided.expect("just checked").2,
            _ if self.size < kept.size => Why::Bytes(self.size, kept.size),
            _ => Why::Alike,
        }
    }

    /// Whether it's one of the pictures that the other one isn't, although they
    /// look the same.
    fn is_another(&self, other: &Self) -> bool {
        // Both halves of a photo that was taken as RAW and JPEG.
        if self.is_raw() != other.is_raw() {
            return true;
        }
        let moments = [self, other].map(|shot| (shot.taken, shot.is_dated));
        if !is_same_moment(moments[0], moments[1]) {
            return true;
        }
        // Shots taken soon after one another are similar, but not the same. Two
        // pages of the same app look alike too, and there's something else on them.
        let apart = (self.taken - other.taken).abs();
        let are_two = apart > MOMENT && (apart < SOON || self.is_note() && other.is_note());
        if self.is_noted && other.is_noted && are_two {
            return true;
        }
        // Two shots of a series. But someone can send the same picture twice.
        let stems = [self, other].map(|shot| shot.names.iter().map(|name| stem(name)));
        let [own, others] = stems.map(Iterator::collect::<Vec<_>>);
        let same = own.iter().any(|name| others.contains(name));
        self.is_dated && other.is_dated && !same && counted(&own, &others)
    }
}

/// Up to here, in milliseconds, the next picture that looks the same is another
/// shot of a series. Later, someone has saved the same one again.
const SOON: i64 = 2 * 60_000;

/// What systems call a picture of the screen.
const NAMES: [&str; 6] = [
    "screenshot",
    "screen shot",
    "screen_shot",
    "bildschirmfoto",
    "simulator screen",
    "cleanshot",
];

/// How many pixels the screens of phones and tablets have.
const SCREENS: [(u32, u32); 45] = [
    // iPhones
    (320, 480),
    (640, 960),
    (640, 1136),
    (750, 1334),
    (828, 1792),
    (1080, 1920),
    (1125, 2436),
    (1170, 2532),
    (1179, 2556),
    (1206, 2622),
    (1242, 2208),
    (1242, 2688),
    (1260, 2736),
    (1284, 2778),
    (1290, 2796),
    (1320, 2868),
    // iPads
    (768, 1024),
    (1488, 2266),
    (1536, 2048),
    (1620, 2160),
    (1640, 2360),
    (1668, 2224),
    (1668, 2388),
    (1668, 2420),
    (2048, 2732),
    (2064, 2752),
    // Androids
    (480, 800),
    (480, 854),
    (540, 960),
    (720, 1280),
    (720, 1520),
    (720, 1600),
    (800, 1280),
    (1008, 2244),
    (1080, 2160),
    (1080, 2220),
    (1080, 2280),
    (1080, 2340),
    (1080, 2400),
    (1080, 2424),
    (1200, 1920),
    (1440, 2560),
    (1440, 2960),
    (1440, 3120),
    (1440, 3200),
];

/// Shots of a stack that are further apart than this in [`Glance::print`] show
/// something else, so both are worth keeping.
const APART: u32 = 36;

/// Finds what could go. `same` has the pairs of photos that are the same picture.
pub(crate) fn review(shots: &[Shot], same: &[(u32, u32)]) -> [Faulty; 4] {
    let mut faulty =
        [Fault::Double, Fault::Similar, Fault::Blurry, Fault::Note].map(|fault| Faulty {
            fault,
            ..Faulty::default()
        });
    let [doubles, similar, blurry, notes] = &mut faulty;
    let open: Vec<&Shot> = shots
        .iter()
        .filter(|shot| shot.mark.flag() != Flag::Reject)
        .collect();
    let mut gone: HashSet<u32> = HashSet::new();

    for mut group in same_pictures(&open, same) {
        group.sort_by_cached_key(|shot| std::cmp::Reverse(shot.worth()));
        let best = group[0];
        let others = group[1..].iter().map(|shot| {
            let goes = shot.may_go() && (shot.area() > 0 || shot.size <= best.size);
            let verdict = match goes {
                true => Verdict::goes(vec![shot.less_than(best)], best.name()),
                false => Verdict::stays([], shot.own_reason(Why::Unsure)),
            };
            (*shot, verdict)
        });
        let others: Vec<(&Shot, Verdict)> = others.collect();
        let losers = || others.iter().filter(|own| own.1.goes);
        if losers().next().is_some() {
            gone.extend(losers().map(|own| own.0.photo));
            let first = Verdict::stays(losers().map(|own| &own.1), Why::Alike);
            let all = [(best, first)].into_iter().chain(others);
            doubles.add(sizes(&group), all.collect());
        }
    }

    let mut stacks: HashMap<u32, Vec<&Shot>> = HashMap::new();
    let mut order = Vec::new();
    for shot in open.iter().filter(|shot| !gone.contains(&shot.photo)) {
        if let Some(stack) = shot.stack {
            let shots = stacks.entry(stack).or_insert_with(|| {
                order.push(stack);
                Vec::new()
            });
            shots.push(shot);
        }
    }
    for stack in order {
        let Some(shots) = best_of(&stacks[&stack]) else {
            continue;
        };
        let could_go = shots.iter().filter(|own| own.1.goes);
        gone.extend(could_go.map(|own| own.0.photo));
        similar.add(format!("{} similar shots", shots.len()), shots);
    }

    let left = open.iter().filter(|shot| !gone.contains(&shot.photo));
    let left = left.filter(|shot| shot.may_go());
    let mut by_year: [Vec<(i16, Vec<&Shot>)>; 2] = Default::default();
    for shot in left {
        let kind = match (shot.is_note(), shot.is_empty()) {
            (true, _) => 1,
            (false, true) => 0,
            (false, false) => continue,
        };
        let (year, ..) = crate::dates::civil(crate::dates::day(shot.taken));
        match by_year[kind].last_mut().filter(|last| last.0 == year) {
            Some((_, shots)) => shots.push(shot),
            None => by_year[kind].push((year, vec![shot])),
        }
    }
    for (faulty, years) in [blurry, notes].into_iter().zip(by_year) {
        for (year, shots) in years {
            let shots = shots.into_iter();
            let shots = shots.map(|shot| (shot, Verdict::goes(shot.faults(), None)));
            faulty.add(year.to_string(), shots.collect());
        }
    }
    faulty.iter_mut().for_each(Faulty::sort);
    faulty
}

/// Photos that are the same picture, those of the newest first.
fn same_pictures<'a>(shots: &[&'a Shot], same: &[(u32, u32)]) -> Vec<Vec<&'a Shot>> {
    let at: HashMap<u32, usize> = shots
        .iter()
        .enumerate()
        .map(|(at, shot)| (shot.photo, at))
        .collect();
    let mut parents: Vec<usize> = (0..shots.len()).collect();
    fn root(parents: &mut [usize], mut at: usize) -> usize {
        while parents[at] != at {
            parents[at] = parents[parents[at]];
            at = parents[at];
        }
        at
    }
    for (one, other) in same {
        let Some((&one, &other)) = at.get(one).zip(at.get(other)) else {
            continue;
        };
        // What's in two places is a copy to be glad about.
        let together = shots[one].places & shots[other].places != 0;
        if together && !shots[one].is_another(shots[other]) {
            let (one, other) = (root(&mut parents, one), root(&mut parents, other));
            parents[one.max(other)] = one.min(other);
        }
    }
    let mut groups: Vec<Vec<&Shot>> = vec![Vec::new(); shots.len()];
    for at in 0..shots.len() {
        groups[root(&mut parents, at)].push(shots[at]);
    }
    groups.retain(|group| group.len() > 1);
    groups
}

/// Which shots of a stack to keep, which come first, and which could go. None if all
/// are worth it.
fn best_of<'a>(stack: &[&'a Shot]) -> Option<Vec<(&'a Shot, Verdict)>> {
    let score = |shot: &Shot| {
        let glance = shot.glance.as_ref();
        (
            shot.mark.flag() == Flag::Pick,
            shot.mark.stars(),
            shot.is_liked(),
            glance.map_or(f32::MIN, Glance::score),
        )
    };
    let mut shots = stack.to_vec();
    shots.sort_by(|a, b| score(b).partial_cmp(&score(a)).expect("no score is NaN"));
    let are_near = |one: &Shot, other: &Shot| {
        let both = one.glance.zip(other.glance);
        both.is_some_and(|(a, b)| a.print.apart(b.print) <= APART)
    };
    let worse = |shot: &Shot, kept: &Shot| match (kept.is_liked(), kept.glance, shot.glance) {
        (true, ..) => vec![Why::liked(kept.mark)],
        (false, Some(better), Some(own)) => own.behind(&better),
        _ => vec![Why::Alike],
    };
    let mut kept: Vec<&Shot> = Vec::new();
    // And which one is better, by its number.
    let mut could_go: Vec<(&Shot, u32, Verdict)> = Vec::new();
    for shot in shots {
        let better = kept.iter().find(|kept| are_near(kept, shot));
        match better.filter(|_| shot.may_go()) {
            Some(better) => {
                let verdict = Verdict::goes(worse(shot, better), better.name());
                could_go.push((shot, better.photo, verdict));
            }
            None => kept.push(shot),
        }
    }
    // One that nothing is compared with is only in the way.
    kept.retain(|kept| could_go.iter().any(|own| are_near(kept, own.0)));
    let stays = |kept: &Shot| {
        let losers = could_go.iter().filter(|own| own.1 == kept.photo);
        Verdict::stays(losers.map(|own| &own.2), kept.own_reason(Why::Another))
    };
    let stay: Vec<_> = kept.iter().map(|kept| (*kept, stays(kept))).collect();
    let go = could_go
        .into_iter()
        .map(|(shot, _, verdict)| (shot, verdict));
    let all: Vec<(&Shot, Verdict)> = stay.into_iter().chain(go).collect();
    all.last().is_some_and(|last| last.1.goes).then_some(all)
}

/// "Same picture twice: 12 MP · 3.1 MB, 3 MP · 0.6 MB".
fn sizes(shots: &[&Shot]) -> String {
    /// More than this don't fit in a line.
    const MOST: usize = 4;
    let size = |shot: &&Shot| {
        let pixels = shot.pixels.0 as f64 * shot.pixels.1 as f64 / 1e6;
        let bytes = match shot.size {
            0..1_000_000 => format!("{} KB", shot.size.div_ceil(1000)),
            size => format!("{:.1} MB", size as f64 / 1e6),
        };
        match pixels {
            0.0 => bytes,
            _ if pixels < 10.0 => format!("{pixels:.1} MP · {bytes}"),
            _ => format!("{pixels:.0} MP · {bytes}"),
        }
    };
    let all: Vec<String> = shots.iter().take(MOST).map(size).collect();
    let more = match shots.len().saturating_sub(MOST) {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let times = match shots.len() {
        2 => "twice".to_owned(),
        times => format!("{times} times"),
    };
    format!("Same picture {times}: {}{more}", all.join(", "))
}

/// Photos that could be the same picture as another one, going by when they were
/// taken. Shots are given from new to old.
fn same_time(shots: &[Shot]) -> Vec<u32> {
    let second = |shot: &Shot| shot.taken.div_euclid(1000);
    let mut found = Vec::new();
    for together in shots.chunk_by(|a, b| second(a) == second(b)) {
        // A clock that stands still says nothing.
        if !(2..=40).contains(&together.len()) {
            continue;
        }
        for shot in together.iter().filter(|shot| shot.is_dated) {
            let like = |other: &Shot| {
                let shapes = shot.shape > 0.0 && other.shape > 0.0;
                other.photo != shot.photo
                    && other.is_dated
                    && shot.places & other.places != 0
                    && (!shapes || (shot.shape / other.shape - 1.0).abs() < 0.02)
                    && !shot.is_another(other)
            };
            if together.iter().any(like) {
                found.push(shot.photo);
            }
        }
    }
    found
}

/// Folders that hold copies of something else, more often than not.
const ASIDE: [&str; 16] = [
    "backup",
    "backups",
    "copy",
    "copies",
    "old",
    "tmp",
    "temp",
    "duplicate",
    "duplicates",
    "download",
    "downloads",
    "unsorted",
    "export",
    "exports",
    "airdrop",
    "dcim",
];

/// How many words in the name of a folder say that it's for copies, and how many
/// others it's in. Files in one with less of it are the ones to keep.
fn rank_of(folder: &str) -> (usize, usize) {
    let lower = folder.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric());
    // Both can be in the same folder of that kind.
    let aside = words.filter(|word| ASIDE.contains(word)).count();
    (aside, folder.matches('/').count())
}

/// Finds files that are on the same drive twice: which one could go, and which of
/// the others stays. Of two folders with the same photos, it's always the same one
/// that stays.
pub(crate) fn extra_copies(papers: &[Paper]) -> Vec<(&Paper, &Paper)> {
    let mut of: HashMap<(u32, i64), Vec<&Paper>> = HashMap::new();
    for paper in papers.iter().filter(|paper| !paper.is_cloud) {
        of.entry((paper.photo, paper.volume))
            .or_default()
            .push(paper);
    }
    let rank = |paper: &&Paper| {
        let (folder, name) = paper.path.rsplit_once('/').unwrap_or(("", &paper.path));
        (
            rank_of(folder),
            folder.to_owned(),
            name.len(),
            name.to_owned(),
        )
    };
    let mut extra = Vec::new();
    for copies in of.values_mut().filter(|copies| copies.len() > 1) {
        copies.sort_by_cached_key(rank);
        extra.extend(copies[1..].iter().map(|copy| (*copy, copies[0])));
    }
    extra.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    extra
}

/// Puts extra copies together by folder.
fn copied(shots: &[Shot], papers: &[Paper]) -> Faulty {
    let mut faulty = Faulty::default();
    let there: HashSet<u32> = shots.iter().map(|shot| shot.photo).collect();
    let folder = |paper: &Paper| {
        let folder = paper.path.rsplit_once('/').map_or("", |(folder, _)| folder);
        folder.to_owned()
    };
    let extra = extra_copies(papers).into_iter();
    let extra: Vec<_> = extra
        .filter(|(copy, _)| there.contains(&copy.photo))
        .collect();
    let mut seen = HashSet::new();
    for together in extra.chunk_by(|a, b| folder(a.0) == folder(b.0)) {
        let mut stays: Vec<String> = together.iter().map(|(_, kept)| folder(kept)).collect();
        stays.sort_unstable();
        stays.dedup();
        let own = folder(together[0].0);
        let name = match &stays[..] {
            [stays] if *stays == own => format!("Twice in {}", last(&own)),
            // Several folders can be called the same.
            [stays] if last(stays) == last(&own) => format!("“{own}”, also in “{stays}”"),
            [stays] => format!("{}, also in {}", last(&own), last(stays)),
            _ => format!("{}, also in {} other folders", last(&own), stays.len()),
        };
        // One that's there three times is only shown once.
        let photos = together.iter().map(|(copy, _)| copy.photo);
        let photos: Vec<u32> = photos.filter(|photo| seen.insert(*photo)).collect();
        if !photos.is_empty() {
            faulty.parts.push((name, photos.len() as u32));
            faulty.photos.extend(photos);
        }
    }
    let mut bytes: HashMap<u32, u64> = HashMap::new();
    let mut verdicts: HashMap<u32, Verdict> = HashMap::new();
    for (copy, kept) in &extra {
        *bytes.entry(copy.photo).or_default() += copy.size as u64;
        let verdict = || Verdict::goes(why_extra(&folder(copy), &folder(kept)), None);
        verdicts.entry(copy.photo).or_insert_with(verdict);
    }
    faulty.could_go = bytes.into_iter().collect();
    faulty.verdicts = verdicts.into_iter().collect();
    faulty.sort();
    faulty
}

/// What to call a folder.
fn last(path: &str) -> String {
    match path.rsplit('/').next() {
        Some("") | None => "the drive itself".to_owned(),
        Some(name) => format!("“{name}”"),
    }
}

/// Why a file in one folder could go for the one in another. Without a reason, either
/// of them would do.
fn why_extra(copy: &str, kept: &str) -> Vec<Why> {
    let called = match last(copy) == last(kept) && copy != kept {
        true => (format!("“{copy}”"), format!("“{kept}”")),
        false => (last(copy), last(kept)),
    };
    let ((aside, depth), (kept_aside, kept_depth)) = (rank_of(copy), rank_of(kept));
    let because = match aside.cmp(&kept_aside) {
        Ordering::Greater => Some(Why::Aside),
        Ordering::Equal if depth > kept_depth => Some(Why::Deeper),
        _ => None,
    };
    let extra = Why::Extra(called.0, called.1);
    [extra].into_iter().chain(because).collect()
}

impl Shared {
    /// All photos in a scope, with every shot of a stack. Of several versions of a
    /// shot, only the best one is there.
    pub(crate) fn in_scope(&self, scope: &Scope) -> Result<View> {
        self.view_photos(&Wish {
            source: scope.source,
            part: scope.part.clone(),
            show: scope.show,
            filter: scope.filter,
            ..Wish::default()
        })
    }

    /// Everything known about some photos, in the same order, and their files in
    /// a source, in the library, or anywhere.
    pub(crate) fn shots(
        &self,
        source: Option<i64>,
        photos: &[u32],
    ) -> Result<(Vec<Shot>, Vec<Paper>)> {
        // This can take a second, and nobody else should have to wait for it.
        let catalog = Catalog::open(&self.dir.join("catalog.db"))?;
        let mut sources = catalog.sources()?;
        sources.retain(|own| covers(source, own));
        let (precious, spared) = (catalog.precious()?, catalog.spared()?);
        let papers = {
            let mut papers = catalog.papers(&photos.iter().copied().collect())?;
            papers.retain(|paper| {
                let mut sources = sources.iter();
                sources.any(|source| match paper.is_cloud {
                    true => source.volume == paper.volume,
                    false => source.contains(paper.volume, &paper.path),
                })
            });
            papers.sort_by(|a, b| (a.photo, b.size, &a.path).cmp(&(b.photo, a.size, &b.path)));
            papers
        };
        let groups = self.versions.groups();
        let stacks = self.stacks.all();
        let columns = self.columns.read().unwrap();
        let shot = |photo: &u32| {
            let photo = *photo;
            let start = papers.partition_point(|paper| paper.photo < photo);
            let own = papers[start..]
                .iter()
                .take_while(|paper| paper.photo == photo);
            let own: Vec<&Paper> = own.collect();
            let versions = groups.all(photo);
            let places = versions
                .iter()
                .filter_map(|v| columns.places.get(*v as usize));
            let first = own.first();
            Shot {
                photo,
                taken: columns.taken.get(photo as usize).copied().unwrap_or(0),
                is_dated: first.is_some_and(|paper| paper.dated == Origin::Camera as i64),
                is_noted: first.is_some_and(|paper| paper.dated < Origin::FileTime as i64),
                mark: self.marks.get(photo),
                is_precious: versions.iter().any(|photo| precious.contains(photo))
                    || own.iter().any(|paper| paper.is_favorite),
                is_spared: versions.iter().any(|photo| spared.contains(photo)),
                has_versions: versions.len() > 1,
                places: places.fold(0, |all, own| all | own),
                shape: columns.shapes.get(photo as usize).copied().unwrap_or(0.0),
                pixels: first.map_or((0, 0), |paper| paper.pixels),
                bytes: own.iter().map(|paper| paper.size as u64).sum(),
                size: first.map_or(0, |paper| paper.size as u64),
                has_camera: first.is_some_and(|paper| paper.has_camera),
                names: own.iter().map(|paper| name(paper)).collect(),
                stack: stacks.get(photo as usize).copied().flatten(),
                glance: self.glances.of(&versions).into_iter().flatten().next(),
                has_thumb: self.thumbs.has(photo),
            }
        };
        let shots = photos.iter().map(shot).collect();
        Ok((shots, papers))
    }

    /// Finds out more about photos from now on, beginning with these. Returns
    /// whether that will take a moment.
    pub(crate) fn look_closer(&self, photos: &[u32]) -> bool {
        self.stacks.start();
        let new = |photo: &&u32| self.thumbs.has(**photo) && !self.glances.is_done(**photo);
        if photos.iter().any(|photo| new(&photo)) {
            self.glances.start(photos.to_vec());
        }
        self.stacks.is_busy() || self.glances.is_busy()
    }

    /// Splits the photos that nobody has looked at yet: how many are up soon, and
    /// those that first need a preview.
    pub(crate) fn unseen(&self, shots: &[Shot], papers: &[Paper]) -> (u32, Vec<u32>) {
        let blind = shots.iter().filter(|shot| shot.glance.is_none());
        let (ready, blind): (Vec<&Shot>, Vec<&Shot>) = blind.partition(|shot| shot.has_thumb);
        let waiting = ready
            .iter()
            .filter(|shot| !self.glances.is_done(shot.photo));
        let online: HashSet<i64> = {
            let online = self.online.read().unwrap();
            online.keys().copied().collect()
        };
        let there = papers.iter().filter(|paper| online.contains(&paper.volume));
        let there: HashSet<u32> = there.map(|paper| paper.photo).collect();
        let blind = blind.iter().map(|shot| shot.photo);
        (
            waiting.count() as u32,
            blind.filter(|photo| there.contains(photo)).collect(),
        )
    }

    /// Finds what could go of some photos, and begins to look at those that nobody
    /// has looked at yet, as far as the search goes.
    pub(crate) fn review(&self, scope: &Scope, search: Search) -> Result<Review> {
        Ok(self.look_through(scope, search)?.1)
    }

    /// The same, with all photos there are and what's known about them, in no order.
    pub(crate) fn look_through(
        &self,
        scope: &Scope,
        search: Search,
    ) -> Result<(Vec<Shot>, Review)> {
        let all = self.in_scope(scope)?.photos;
        let rejected = all.iter().copied();
        let rejected = rejected.filter(|photo| self.marks.get(*photo).flag() == Flag::Reject);
        // One picture doesn't say whether a video is any good.
        let videos = self.columns.read().unwrap().videos.clone();
        let photos = all.iter().copied();
        let photos: Vec<u32> = photos.filter(|photo| !videos.contains_key(photo)).collect();
        let mut is_thorough = search == Search::Everything || self.glances.is_thorough();
        // What's found out after this isn't in the answer.
        let mut is_busy = match is_thorough && search != Search::Known {
            true => self.look_closer(&photos),
            false => self.stacks.is_busy() || self.glances.is_busy(),
        };
        let (shots, papers) = self.shots(scope.source, &all)?;
        let mounted: HashSet<i64> = {
            let online = self.online.read().unwrap();
            let mounted = online
                .iter()
                .filter(|(_, reach)| matches!(reach, Reach::Mounted(_)));
            mounted.map(|(volume, _)| *volume).collect()
        };
        let here = papers.iter();
        let here = here.filter(|paper| mounted.contains(&paper.volume));
        let copied = copied(&shots, &here.cloned().collect::<Vec<_>>());
        let is_video = |shot: &Shot| videos.contains_key(&shot.photo);
        let (films, mut shots): (Vec<Shot>, Vec<Shot>) = shots.into_iter().partition(is_video);
        let (mut waiting, unseen) = self.unseen(&shots, &papers);
        let likely = same_time(&shots);
        let mut rest = 0;
        if search == Search::Known && !is_thorough {
            rest = std::mem::take(&mut waiting);
        }
        if let Search::SameTime(few) = search
            && !is_thorough
        {
            let new = |photo: &&u32| self.thumbs.has(**photo) && !self.glances.is_done(**photo);
            let soon = likely.iter().filter(new).count() as u32;
            (rest, waiting) = (waiting.saturating_sub(soon), soon);
            if rest <= few {
                is_thorough = true;
                waiting += std::mem::take(&mut rest);
                is_busy |= self.look_closer(&photos);
            } else {
                self.glances.start_with(&likely);
                is_busy |= soon > 0;
            }
        }
        let [doubles, similar, blurry, notes] = review(&shots, &self.glances.same());
        let reachable: HashSet<u32> = unseen.iter().copied().collect();
        let review = Review {
            rejected: rejected.collect(),
            faulty: [copied, doubles, similar, blurry, notes].map(Arc::new),
            photos: all.len() as u32,
            waiting,
            rest,
            is_thorough,
            is_busy,
            likely: (likely.into_iter())
                .filter(|photo| reachable.contains(photo))
                .collect(),
            unseen,
        };
        shots.extend(films);
        Ok((shots, review))
    }
}

/// Only the last part of a path.
fn name(paper: &Paper) -> String {
    let path = &paper.path;
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glance::Print;

    const HOUR: i64 = 3_600_000;

    /// A photo from a camera, in one place. Later numbers are older, as in a list.
    fn shot(photo: u32) -> Shot {
        Shot {
            photo,
            taken: 1_700_000_000_000 - i64::from(photo) * HOUR,
            is_dated: true,
            is_noted: true,
            places: 1,
            shape: 1.5,
            pixels: (6000, 4000),
            bytes: 100,
            size: 100,
            has_camera: true,
            names: vec![format!("DSC{photo:04}.jpg")],
            glance: Some(glance(0.5, 0)),
            has_thumb: true,
            ..Shot::default()
        }
    }

    /// What was seen in a sharp photo. Two of them are as far apart as their last
    /// numbers are.
    fn glance(beauty: f32, print: u32) -> Glance {
        Glance {
            beauty,
            is_note: false,
            faces: None,
            sharp: 2.0,
            light: (0.1, 0.9),
            print: Print([(1u64 << print.min(63)) - 1, 0, 0, 0]),
            hash: 0,
        }
    }

    fn names(faulty: &Faulty) -> Vec<&str> {
        faulty.parts.iter().map(|part| part.0.as_str()).collect()
    }

    fn could_go(faulty: &Faulty) -> Vec<u32> {
        faulty.could_go.iter().map(|own| own.0).collect()
    }

    /// Whether a photo could go, and why.
    fn why(faulty: &Faulty, photo: u32) -> (bool, &[Why]) {
        let verdict = faulty.verdict(photo).expect("there's one for each");
        assert_eq!(verdict.goes, faulty.is_suggested(photo));
        (verdict.goes, &verdict.why)
    }

    #[test]
    fn a_duplicate_says_what_the_other_one_has() {
        // Each is better than the next one, for one reason only.
        let mut shots = vec![shot(1)];
        type Change = fn(&mut Shot);
        let worse: [(Why, Change); 6] = [
            (Why::Starred, |shot| shot.mark = Mark::default()),
            (Why::Elsewhere, |shot| shot.has_versions = false),
            (Why::Camera, |shot| shot.has_camera = false),
            (Why::Heic, |shot| shot.names = vec!["a.jpg".into()]),
            (Why::Bytes(60, 100), |shot| shot.size = 60),
            (Why::Pixels(1_500_000, 24_000_000), |shot| {
                shot.pixels = (1500, 1000)
            }),
        ];
        shots[0].mark = Mark::default().with_stars(2);
        shots[0].has_versions = true;
        shots[0].names = vec!["a.heic".into()];
        for (at, (_, change)) in worse.iter().enumerate() {
            let mut next = shots[at].clone();
            next.photo += 1;
            change(&mut next);
            shots.push(next);
        }
        for (pair, (reason, _)) in shots.windows(2).zip(&worse) {
            let (best, other) = (pair[0].photo, pair[1].photo);
            let [doubles, ..] = review(pair, &[(best, other)]);
            assert_eq!(doubles.photos, [best, other], "{reason:?}");
            assert_eq!(why(&doubles, other), (true, &[reason.clone()][..]));
            let turned = match reason {
                Why::Bytes(own, other) => Why::Bytes(*other, *own),
                Why::Pixels(own, other) => Why::Pixels(*other, *own),
                same => same.clone(),
            };
            assert_eq!(why(&doubles, best), (false, &[turned][..]));
            let name = doubles.verdict(other).unwrap().other.as_deref();
            assert_eq!(name, Some(pair[0].names[0].as_str()));
        }
        // All of them together: what counts is the comparison with the best.
        let pairs: Vec<(u32, u32)> = (1..7).map(|photo| (photo, photo + 1)).collect();
        let [doubles, ..] = review(&shots, &pairs);
        assert_eq!(why(&doubles, 6), (true, &[Why::Starred][..]));
        assert_eq!(
            why(&doubles, 7),
            (true, &[Why::Pixels(1_500_000, 24_000_000)][..])
        );
        let both = [Why::Starred, Why::Pixels(24_000_000, 1_500_000)];
        assert_eq!(why(&doubles, 1), (false, &both[..]));
        // Nothing but their names is different, and one that has to stay says why.
        let mut twin = Shot {
            photo: 8,
            ..shots[6].clone()
        };
        let [doubles, ..] = review(&[shots[6].clone(), twin.clone()], &[(7, 8)]);
        assert_eq!(why(&doubles, 8), (true, &[Why::Alike][..]));
        twin.is_spared = true;
        let three = [shots[5].clone(), shots[6].clone(), twin];
        let [doubles, ..] = review(&three, &[(6, 7), (7, 8)]);
        assert_eq!(why(&doubles, 8), (false, &[Why::Kept][..]));
    }

    #[test]
    fn of_the_same_picture_the_largest_stays() {
        let mut small = shot(1);
        (small.pixels, small.size) = ((1500, 1000), 40);
        let mut large = shot(2);
        large.taken = small.taken;
        large.names = small.names.clone();
        let [doubles, ..] = review(&[small.clone(), large.clone()], &[(1, 2)]);
        assert_eq!(doubles.photos, [2, 1]);
        assert_eq!(could_go(&doubles), [1]);
        let name = "Same picture twice: 24 MP · 1 KB, 1.5 MP · 1 KB";
        assert_eq!(names(&doubles), [name]);
        // If the user likes the other one, both stay.
        for like in [
            |small: &mut Shot| small.mark = Mark::default().with_stars(3),
            |small: &mut Shot| small.is_precious = true,
            |small: &mut Shot| small.is_spared = true,
        ] {
            let mut liked = small.clone();
            like(&mut liked);
            let [doubles, ..] = review(&[liked.clone(), large.clone()], &[(1, 2)]);
            assert!(doubles.photos.is_empty());
            // Of two that are as large, the user's own choice is as good as any.
            let same = Shot {
                pixels: large.pixels,
                ..liked.clone()
            };
            let [doubles, ..] = review(&[same, large.clone()], &[(1, 2)]);
            assert_eq!(could_go(&doubles).contains(&2), !liked.is_spared);
        }
        // Nobody knows how large this one is.
        large.pixels = (0, 0);
        let [doubles, ..] = review(&[small.clone(), large.clone()], &[(1, 2)]);
        assert!(doubles.photos.is_empty());
        // What's rejected is nobody's business any more.
        large.mark = Mark::default().with_flag(Flag::Reject);
        let [doubles, ..] = review(&[small, large], &[(1, 2)]);
        assert!(doubles.photos.is_empty());
    }

    #[test]
    fn what_only_looks_the_same_is_not_a_duplicate() {
        let count = |change: &dyn Fn(&mut Shot, &mut Shot)| {
            let (mut one, mut other) = (shot(1), shot(2));
            other.taken = one.taken;
            other.names = one.names.clone();
            change(&mut one, &mut other);
            let [doubles, ..] = review(&[one, other], &[(1, 2)]);
            doubles.could_go.len()
        };
        assert_eq!(count(&|_, _| ()), 1);
        // On another drive, it's a backup.
        assert_eq!(count(&|_, other| other.places = 2), 0);
        // The other half of a photo.
        assert_eq!(count(&|one, _| one.names = vec!["DSC0001.RAF".into()]), 0);
        // The next one of a series, in the same second.
        assert_eq!(
            count(&|_, other| other.names = vec!["DSC0002.jpg".into()]),
            0
        );
        assert_eq!(count(&|_, other| other.names = vec!["sent.jpg".into()]), 1);
        // Only their names say when they were taken: a few seconds apart, or the
        // same one saved again the next day.
        let named = |later: i64| {
            count(&|one, other| {
                (one.is_dated, other.is_dated) = (false, false);
                (one.names, other.names) = (vec!["a.jpg".into()], vec!["b.jpg".into()]);
                other.taken += later;
            })
        };
        assert_eq!([0, 4000, 24 * HOUR + 4000].map(named), [1, 0, 1]);
        // Two pages of the same app, but not a page that was saved twice.
        let page = |shot: &mut Shot, name: &str| {
            (shot.is_dated, shot.has_camera) = (false, false);
            shot.names = vec![name.into()];
        };
        let both = |one: &mut Shot, other: &mut Shot| {
            page(one, "Screenshot 1.png");
            page(other, "Screenshot 2.png");
        };
        assert_eq!(count(&both), 1);
        assert_eq!(
            count(&|one, other| {
                both(one, other);
                other.taken -= 24 * HOUR;
            }),
            0
        );
    }

    #[test]
    fn a_picture_that_is_there_three_times_is_one_group() {
        let mut shots = [shot(1), shot(2), shot(3), shot(4)];
        for (shot, name) in shots.iter_mut().zip(["a.jpg", "b.jpg", "c.jpg", "d.jpg"]) {
            shot.taken = 0;
            shot.names = vec![name.into()];
        }
        let [doubles, ..] = review(&shots, &[(2, 3), (1, 3), (4, 9)]);
        assert_eq!((doubles.parts.len(), doubles.photos.len()), (1, 3));
        assert_eq!(doubles.could_go.len(), 2);
        assert!(!doubles.photos.contains(&4));
    }

    #[test]
    fn the_best_of_each_thing_in_a_stack_stays() {
        let of = |photo, beauty, print| Shot {
            stack: Some(7),
            glance: Some(glance(beauty, print)),
            ..shot(photo)
        };
        // Two views, of which the first has a better shot and two worse ones.
        let mut shots = [of(1, 0.2, 0), of(2, 0.8, 5), of(3, 0.3, 60), of(4, 0.5, 2)];
        let [_, similar, ..] = review(&shots, &[]);
        assert_eq!(could_go(&similar), [1, 4]);
        assert_eq!(similar.photos, [2, 4, 1], "nothing speaks against 3");
        assert_eq!(names(&similar), ["3 similar shots"]);
        assert_eq!(why(&similar, 1), (true, &[Why::Looks][..]));
        assert_eq!(why(&similar, 2), (false, &[Why::Looks][..]));
        let name = similar.verdict(4).unwrap().other.as_deref();
        assert_eq!(name, Some("DSC0002.jpg"));
        // Each is only compared with the one it's like. This one is like both, and
        // better than neither, so the other one is there for what's on it.
        let bridge = of(5, 0.1, 30);
        let [_, similar, ..] = review(&[&shots[1..3], &[bridge]].concat(), &[]);
        assert_eq!(similar.photos, [2, 3, 5]);
        assert_eq!(why(&similar, 3), (false, &[Why::Another][..]));
        // A pick is the best whatever Pica thinks.
        shots[0].mark = Mark::default().with_flag(Flag::Pick);
        let [_, similar, ..] = review(&shots, &[]);
        assert_eq!((similar.photos[0], could_go(&similar)), (1, vec![2, 4]));
        assert_eq!(why(&similar, 2), (true, &[Why::Picked][..]));
        assert_eq!(why(&similar, 1), (false, &[Why::Picked][..]));
        // Nobody has looked at these yet.
        shots.iter_mut().for_each(|shot| shot.glance = None);
        let [_, similar, ..] = review(&shots, &[]);
        assert!(similar.photos.is_empty());
    }

    #[test]
    fn blurry_photos_and_notes_are_put_together_by_year() {
        let year = 366 * 24 * HOUR;
        let blurry = |photo, ago| Shot {
            taken: 1_700_000_000_000 - ago,
            glance: Some(Glance {
                sharp: 0.1,
                ..glance(0.1, 0)
            }),
            ..shot(photo)
        };
        let mut note = shot(5);
        note.names = vec!["Screenshot 2023-01-01.png".into()];
        let mut liked = blurry(6, 0);
        liked.mark = Mark::default().with_stars(1);
        let shots = [blurry(1, 0), blurry(2, 1), blurry(3, year), note, liked];
        let [_, _, blurry, notes] = review(&shots, &[]);
        assert_eq!(blurry.parts, [("2023".into(), 2), ("2022".into(), 1)]);
        assert_eq!(could_go(&blurry), [1, 2, 3]);
        assert_eq!(could_go(&notes), [5]);
        assert_eq!(why(&blurry, 3), (true, &[Why::Blurry][..]));
        assert_eq!(why(&notes, 5), (true, &[Why::Named][..]));
        // It can be more than one thing.
        let mut screen = shot(7);
        (screen.pixels, screen.has_camera) = ((1170, 2532), false);
        screen.names = vec!["Screenshot.png".into()];
        screen.glance = Some(Glance {
            is_note: true,
            light: (0.0, 0.1),
            ..glance(0.0, 0)
        });
        assert_eq!(screen.as_note(), [Why::Named, Why::Screen]);
        let mut page = shot(8);
        page.glance = Some(Glance {
            is_note: true,
            sharp: 0.1,
            ..glance(0.0, 0)
        });
        let [.., notes] = review(&[screen, page], &[]);
        assert_eq!(
            why(&notes, 7),
            (true, &[Why::Named, Why::Screen, Why::Dark][..])
        );
        assert_eq!(why(&notes, 8), (true, &[Why::Paper, Why::Blurry][..]));
    }

    #[test]
    fn photos_that_stay_leave_the_list() {
        let faulty = Faulty {
            fault: Fault::Similar,
            photos: vec![9, 1, 2, 8, 3],
            parts: vec![("3".into(), 3), ("2".into(), 2)],
            could_go: vec![(1, 10), (2, 20), (3, 30)],
            verdicts: [1, 2, 3, 8, 9]
                .map(|photo| match photo {
                    1..=3 => (photo, Verdict::goes(vec![Why::Sharp], None)),
                    _ => (photo, Verdict::stays([], Why::Sharp)),
                })
                .to_vec(),
        };
        // With another one in its group, it's one of those that stay.
        let left = faulty.without(&[1]);
        assert_eq!(left.photos, faulty.photos);
        assert_eq!(could_go(&left), [2, 3]);
        assert_eq!(why(&left, 1), (false, &[Why::Kept][..]));
        assert_eq!(why(&left, 2), (true, &[Why::Sharp][..]));
        assert_eq!(why(&left, 9), (false, &[Why::Sharp][..]));
        let left = faulty.without(&[1, 2]);
        assert!(left.verdict(9).is_none() && left.verdicts.len() == 2);
        assert_eq!(
            (&left.photos[..], &left.parts[..]),
            (&[8, 3][..], &faulty.parts[1..])
        );
        // Where all could go, only those that don't.
        let faulty = Faulty {
            fault: Fault::Blurry,
            photos: vec![1, 2, 3],
            parts: vec![("2026".into(), 2), ("2025".into(), 1)],
            ..faulty
        };
        let left = faulty.without(&[1, 3]);
        assert_eq!(
            (&left.photos[..], &left.parts[..]),
            (&[2][..], &[("2026".into(), 1)][..])
        );
    }

    fn paper(photo: u32, volume: i64, path: &str) -> Paper {
        Paper {
            photo,
            volume,
            path: path.into(),
            size: 50,
            ..Paper::default()
        }
    }

    #[test]
    fn the_copy_in_the_better_folder_stays() {
        let extra = |papers: &[Paper]| -> Vec<(String, String)> {
            let extra = extra_copies(papers).into_iter();
            extra
                .map(|(a, b)| (a.path.clone(), b.path.clone()))
                .collect()
        };
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        let papers = [
            paper(1, 1, "tmp/Backup/a.jpg"),
            paper(1, 1, "tmp/Trip/a.jpg"),
            paper(2, 1, "Photos/b.jpg"),
            paper(2, 1, "Photos/b copy.jpg"),
            paper(2, 1, "Photos/2026/March/b.jpg"),
            // On another drive, and in the cloud.
            paper(3, 1, "c.jpg"),
            paper(3, 2, "c.jpg"),
            Paper {
                is_cloud: true,
                ..paper(3, 1, "c.jpg")
            },
        ];
        let wanted = [
            pair("Photos/2026/March/b.jpg", "Photos/b.jpg"),
            pair("Photos/b copy.jpg", "Photos/b.jpg"),
            pair("tmp/Backup/a.jpg", "tmp/Trip/a.jpg"),
        ];
        assert_eq!(extra(&papers), wanted);
        // It doesn't matter in which order they come.
        let mut other = papers.to_vec();
        other.reverse();
        assert_eq!(extra(&other), wanted);
        let shots = [shot(1), shot(2)];
        let faulty = copied(&shots, &papers);
        assert_eq!(faulty.photos.len(), 2);
        assert_eq!(faulty.could_go, [(1, 50), (2, 100)]);
        assert_eq!(names(&faulty)[1], "“Backup”, also in “Trip”");
        let extra = |copy: &str, kept: &str| Why::Extra(copy.into(), kept.into());
        let aside = [extra("“Backup”", "“Trip”"), Why::Aside];
        assert_eq!(why(&faulty, 1), (true, &aside[..]));
        let deeper = [extra("“March”", "“Photos”"), Why::Deeper];
        assert_eq!(why(&faulty, 2), (true, &deeper[..]));
        // Without a reason, either would do. What's called the same has to be told apart.
        assert_eq!(why_extra("a", "a"), [extra("“a”", "“a”")]);
        assert_eq!(why_extra("b/c", "a/c"), [extra("“b/c”", "“a/c”")]);
    }

    #[test]
    fn likely_duplicates_are_found_by_their_time() {
        let mut shots = [shot(1), shot(2), shot(3)];
        shots[1].taken = shots[0].taken;
        shots[1].names = shots[0].names.clone();
        shots[1].has_thumb = false;
        shots[2].has_thumb = false;
        assert_eq!(same_time(&shots), [1, 2]);
        shots[1].shape = 0.66;
        assert_eq!(same_time(&shots), [0u32; 0]);
    }
}
