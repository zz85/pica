//! Which photos to show, and in what order.

use crate::{
    Advice, Filter, Mark,
    catalog::Source,
    dates,
    events::{self, Group, Name},
    ideas::{Idea, Share},
    review::Faulty,
    search::Found,
};
use pica_cloud::Kind;
use pica_models::Place;
use rayon::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

/// What part of a source, or of the library, is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Show {
    #[default]
    Photos,
    /// One photo of each event.
    Events,
    /// The event this photo is in.
    Event(u32),
    /// One photo of each album, person, place or thing in the cloud.
    Albums(Kind),
}

/// Which photos of a source, or of the library, that is about.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Part {
    /// All but the hidden ones, and those in the trash.
    #[default]
    All,
    Favorites,
    Videos,
    Hidden,
    /// What's in the service's trash.
    Trash,
    /// What links show to anyone who has them.
    Shared,
    /// An album, person, place or thing.
    Album(i64),
    /// One of [`THINGS`](pica_models::THINGS), by its number. Also has the photos
    /// that a service says the same about.
    Thing(u8),
    /// What's right in a folder.
    Folder(Arc<Folder>),
    /// Some of the photos of another part.
    Among(Arc<Among>),
    /// What was taken on the same date in the years before this day, which is counted
    /// from 1970.
    OnDay(i32),
    /// What the user has put together, from anywhere.
    Tray(Arc<[u32]>),
    Found(Arc<Found>),
    /// What could go.
    Faulty(Arc<Faulty>),
    /// Albums there could be, with [`Show::Albums`].
    Ideas(Arc<[Arc<Idea>]>),
    /// One of those, with only the best photos or more of them.
    Idea(Arc<Idea>, Share),
}

/// Photos that have something in common, such as the place, and what to call it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Among {
    pub name: String,
    pub photos: Vec<u32>,
    /// What they were chosen from.
    pub part: Part,
    pub show: Show,
}

/// A folder on a drive.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Folder {
    pub volume: i64,
    /// From the top of the drive.
    pub path: String,
}

impl Part {
    /// Whether it's something that Pica suggests, so that there's no point in asking
    /// what it thinks of these.
    pub fn is_suggested(&self) -> bool {
        matches!(self, Self::Faulty(_) | Self::Ideas(_) | Self::Idea(..))
    }

    /// Whether its photos were chosen one by one, so that none of them can stand
    /// for others.
    pub(crate) fn is_chosen(&self) -> bool {
        self.is_suggested() || matches!(self, Self::Tray(_))
    }
}

/// What stands for one of Pica's own things in a list of albums.
pub(crate) fn album_of(thing: usize) -> i64 {
    -1 - thing as i64
}

/// Which thing that is, if it's one.
pub fn thing_of(album: i64) -> Option<u8> {
    (-1i64).checked_sub(album)?.try_into().ok()
}

/// Stands for every source at once: the library, folders that are only looked at,
/// and all cloud libraries.
pub const EVERYTHING: i64 = 0;

/// Whether a source belongs to what's shown. That's one source, [`EVERYTHING`], or
/// else the library.
pub(crate) fn covers(shown: Option<i64>, source: &Source) -> bool {
    match shown {
        None => source.kept,
        Some(EVERYTHING) => true,
        Some(id) => source.id == id,
    }
}

/// Whether two people or things are the same, going by what they're called.
pub(crate) fn is_same_name(one: &str, other: &str) -> bool {
    !one.is_empty() && one.to_lowercase() == other.to_lowercase()
}

/// What the user wants to see.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    /// One source, or [`EVERYTHING`]. The library, if it's none.
    pub source: Option<i64>,
    pub part: Part,
    pub filter: Filter,
    pub show: Show,
    /// Begins with what happened first, unless the list has an order of its own.
    pub oldest_first: bool,
    /// Shows only the best of several shots of the same thing.
    pub fold: bool,
    /// Except where one of these is among them.
    pub unfolded: HashSet<u32>,
}

impl Wish {
    /// Whether that can be more than one source.
    pub fn is_combined(&self) -> bool {
        matches!(self.source, None | Some(EVERYTHING))
    }

    /// Shows another source, or the library.
    pub fn go_to(&mut self, source: Option<i64>) {
        self.source = source;
        self.part = Part::All;
        self.show = match self.show {
            // The one that was open is somewhere else.
            Show::Event(_) => Show::Events,
            Show::Albums(_) => Show::Photos,
            show => show,
        };
    }
}

/// A list of photos, newest first unless it says otherwise. Never changes once made.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub photos: Arc<[u32]>,
    /// When each photo was taken, in milliseconds since 1970 by the clock on the
    /// wall.
    pub taken: Arc<[i64]>,
    /// Which of them say most, for when there's no room for all. The higher, the
    /// better.
    pub worth: Arc<[u32]>,
    /// Width divided by height of each, as it looks with its edits.
    pub shapes: Arc<[f32]>,
    /// The latitude and longitude of where each was taken, or NaN. None at all if
    /// photos stand for something else.
    pub spots: Arc<[(f32, f32)]>,
    /// The positions of those that don't say so themselves. They're where others were
    /// taken around the same time.
    pub guessed: Arc<[u32]>,
    /// What each photo stands for.
    pub stacks: Arc<[Stack]>,
    pub months: Vec<Month>,
    /// What belongs together. All of the list is in one of them.
    pub events: Arc<[Event]>,
    /// The albums these photos stand for, if that's what is shown. They count as
    /// events, too. What Pica sees by itself has a number below 0, for which there's
    /// [`thing_of`].
    pub albums: Arc<[i64]>,
    /// People that Pica has found by itself, among those albums, or if this is one.
    pub people: Arc<HashSet<i64>>,
    /// Albums of Pica's own, among them or if this is one.
    pub own: Arc<HashSet<i64>>,
    /// Which part of each photo to show, such as somebody's face. All of it if there's
    /// none, and for all of them if the list is empty.
    pub parts: Arc<[Option<Place>]>,
    /// How long each video is, in seconds, by its number. Zero if that's not known.
    /// Also has those that aren't in the list.
    pub videos: Arc<HashMap<u32, f32>>,
    /// The source being shown, or the whole library.
    pub source: Option<i64>,
    pub part: Part,
    /// What the album is called, if it's one.
    pub name: Option<String>,
    /// Which of its photos are shown.
    pub filter: Filter,
    /// What that went by, if it's about what Pica would pick or reject.
    pub advice: Option<Arc<Advice>>,
    pub show: Show,
    pub oldest_first: bool,
    /// How many there are without the filter.
    pub all: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Month {
    pub year: i16,
    pub month: i8,
    /// Position of its first photo.
    pub first: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// Position of its first photo.
    pub first: u32,
    /// How many photos it has, also those that are folded away.
    pub photos: u32,
    /// When the first and the last of them were taken.
    pub taken: (i64, i64),
    /// Where the user went, or what they called it.
    pub name: Option<String>,
    /// The town, if that's not in the name.
    pub near: Option<String>,
    /// The photo that says most about it.
    pub cover: u32,
}

impl Event {
    /// The first and the last day.
    pub fn days(&self) -> (i32, i32) {
        (dates::day(self.taken.0), dates::day(self.taken.1))
    }
}

/// Several shots of the same thing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stack {
    /// A photo by itself.
    #[default]
    No,
    /// The best of so many. The others aren't in the list.
    Folded(u16),
    /// The first of so many, which are all in the list.
    Unfolded(u16),
    /// Another one of them.
    Follows(u16),
}

/// What there is to know about the photos of a source, newest first.
#[derive(Default)]
pub struct Shots {
    pub photos: Vec<u32>,
    pub facts: events::Facts,
    pub shapes: Vec<f32>,
    /// Where each was taken. Empty if nobody wants to know.
    pub spots: Vec<(f32, f32)>,
    /// Which of these are only a guess, in order.
    pub guessed: Vec<u32>,
    pub marks: Vec<Mark>,
    /// Whether each is what Pica would pick or reject, if that matters. Empty if it
    /// doesn't.
    pub advised: Vec<bool>,
    /// Where each is, or another version of it.
    pub places: Vec<u64>,
    /// Photos with the same number belong to one stack. None if it's alone.
    pub stacks: Vec<Option<u32>>,
    /// How good each looks, as far as that's known.
    pub looks: Vec<Looks>,
    /// What the list is divided into, if that's not events.
    pub groups: Option<Vec<Group>>,
}

/// What a photo is worth to someone who doesn't know it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Looks {
    /// Something to look up rather than to remember.
    Note,
    Bad,
    /// Or nothing special.
    #[default]
    Unknown,
    Good,
    Best,
}

/// Puts what's known about a photo into one number: what the user says about it
/// counts most, and chance least. So any few of them are from all over the place.
fn worth(photo: u32, mark: Mark, looks: Looks, stack: Stack) -> u32 {
    let (flag, stars, edited) = rank(mark);
    let shots = match stack {
        Stack::No | Stack::Follows(_) => 0,
        Stack::Folded(count) | Stack::Unfolded(count) => count.ilog2().min(7),
    };
    let chance = photo.wrapping_mul(0x9E37_79B9) >> 17;
    let picture = looks != Looks::Note;
    (flag as u32) << 30
        | (stars as u32).min(7) << 27
        | (edited as u32) << 26
        | (picture as u32) << 25
        | (looks as u32) << 18
        | shots << 15
        | chance
}

/// What the photo gains that stands for an event.
fn covers_event(photos: u32) -> u32 {
    photos.max(1).ilog2().min(15) << 21
}

/// An album, person, place or thing, with its photos from new to old.
#[derive(Clone)]
pub struct Album {
    pub id: i64,
    pub kind: Kind,
    pub name: String,
    pub photos: Vec<AlbumPhoto>,
}

#[derive(Clone, Copy)]
pub struct AlbumPhoto {
    pub taken: i64,
    pub photo: u32,
    pub shape: f32,
    pub mark: Mark,
    /// How well it stands for the album. That's what counts for people. For the others,
    /// it does if there's none that the user likes more.
    pub fit: u16,
    /// Where in the photo what the album is about can be seen.
    pub part: Option<Place>,
}

/// Which of several photos to show for all of them. The higher, the better.
fn rank(mark: Mark) -> (u8, u8, bool) {
    let flag = match mark.flag() {
        crate::Flag::Reject => 0,
        crate::Flag::Undecided => 1,
        crate::Flag::Pick => 2,
    };
    (flag, mark.stars(), mark.is_edited())
}

/// The stacks among photos that are shown.
#[derive(Default)]
struct Piles {
    /// Where the best photo of each is, how many it has, and whether it's shown
    /// unfolded.
    of: HashMap<u32, (usize, u16, bool)>,
}

impl Piles {
    fn new(shots: &Shots, shown: &[bool], unfolded: &HashSet<u32>) -> Self {
        let mut of: HashMap<u32, (usize, u16, bool)> = HashMap::new();
        for (at, stack) in shots.stacks.iter().enumerate() {
            let Some(stack) = stack.filter(|_| shown[at]) else {
                continue;
            };
            let open = unfolded.contains(&shots.photos[at]);
            let pile = of.entry(stack).or_insert((at, 0, false));
            // Of several that are as good, the last one: then it was right.
            if rank(shots.marks[at]) > rank(shots.marks[pile.0]) {
                pile.0 = at;
            }
            pile.1 = pile.1.saturating_add(1);
            pile.2 |= open;
        }
        of.retain(|_, pile| pile.1 > 1);
        Self { of }
    }
}

impl View {
    /// Puts together what the user wants to see. `folder` tells what a folder is
    /// called.
    pub fn new(wish: &Wish, shots: &Shots, folder: impl Fn(u32) -> String) -> Self {
        let groups = shots.groups.clone();
        let by_date = groups.is_none() || matches!(wish.part, Part::OnDay(_));
        let mut groups = groups.unwrap_or_else(|| events::split(&shots.facts));
        let oldest_first = wish.oldest_first && by_date;
        if oldest_first {
            groups.reverse();
        }
        let shown: Vec<bool> = shots
            .marks
            .iter()
            .zip(&shots.places)
            .enumerate()
            .map(|(at, (mark, places))| {
                let is_advised = shots.advised.get(at).copied().unwrap_or(true);
                is_advised && wish.filter.accepts(*mark, *places)
            })
            .collect();
        let piles = match wish.fold {
            true => Piles::new(shots, &shown, &wish.unfolded),
            false => Piles::default(),
        };
        let mut list: Vec<usize> = Vec::with_capacity(shots.photos.len());
        let mut stacks: Vec<Stack> = Vec::with_capacity(shots.photos.len());
        let mut begun: HashSet<u32> = HashSet::new();
        let mut events: Vec<Event> = Vec::new();
        let mut all = shots.photos.len() as u32;
        // Where the photo is that stands for an event, and what it gains by that.
        let mut covers: Vec<(usize, u32)> = Vec::new();
        for group in groups {
            let photos = group.photos.start as usize..group.photos.end as usize;
            if let Show::Event(photo) = wish.show {
                if !shots.photos[photos.clone()].contains(&photo) {
                    continue;
                }
                all = photos.len() as u32;
            }
            let first = list.len();
            let mut count = 0;
            let last = photos.end + photos.start;
            for at in photos.clone() {
                let at = if oldest_first { last - 1 - at } else { at };
                if !shown[at] {
                    continue;
                }
                count += 1;
                let pile = shots.stacks[at].and_then(|stack| Some((stack, piles.of.get(&stack)?)));
                let stack = match pile {
                    None => Stack::No,
                    Some((_, (best, count, false))) if *best == at => Stack::Folded(*count),
                    Some((_, (_, _, false))) => continue,
                    Some((stack, (_, count, true))) if begun.insert(stack) => {
                        Stack::Unfolded(*count)
                    }
                    Some((_, (_, count, true))) => Stack::Follows(*count),
                };
                list.push(at);
                stacks.push(stack);
            }
            if count == 0 {
                continue;
            }
            let (name, near) = match group.name {
                Name::Trip(place) => (Some(place), None),
                Name::Folder(number) => (Some(folder(number)), None),
                Name::Near(place) => (None, Some(place)),
                Name::Called(name) => (Some(name), None),
                Name::Unknown => (None, None),
            };
            let taken = |at: usize| shots.facts.taken[at];
            let cover = cover(&list[first..], &stacks[first..], &shots.marks);
            events.push(Event {
                first: first as u32,
                photos: count,
                taken: match by_date {
                    true => (taken(photos.end - 1), taken(photos.start)),
                    false => {
                        let all = || list[first..].iter().map(|at| taken(*at));
                        (all().min().unwrap_or(0), all().max().unwrap_or(0))
                    }
                },
                name,
                near,
                cover: shots.photos[cover],
            });
            if let Some(at) = list[first..].iter().position(|at| *at == cover) {
                covers.push((first + at, covers_event(count)));
            }
            if wish.show == Show::Events {
                list.truncate(first);
                stacks.truncate(first);
                list.push(cover);
                stacks.push(Stack::No);
            }
        }
        let taken: Arc<[i64]> = list.iter().map(|at| shots.facts.taken[*at]).collect();
        let worth_of = |(at, stack): (&usize, &Stack)| {
            let looks = shots.looks.get(*at).copied().unwrap_or_default();
            worth(shots.photos[*at], shots.marks[*at], looks, *stack)
        };
        let mut worth: Vec<u32> = list.par_iter().zip(&stacks).map(worth_of).collect();
        if wish.show != Show::Events {
            covers.iter().for_each(|(at, gain)| worth[*at] += gain);
        }
        Self {
            photos: list.iter().map(|at| shots.photos[*at]).collect(),
            shapes: list.iter().map(|at| shots.shapes[*at]).collect(),
            spots: match wish.show {
                Show::Events => Arc::default(),
                _ => list
                    .iter()
                    .filter_map(|at| shots.spots.get(*at))
                    .copied()
                    .collect(),
            },
            guessed: match wish.show {
                Show::Events => Arc::default(),
                _ if shots.guessed.is_empty() => Arc::default(),
                _ => {
                    let is_guess = |at: &usize| shots.guessed.binary_search(&(*at as u32)).is_ok();
                    let guessed = (0..).zip(&list).filter(|(_, at)| is_guess(at));
                    guessed.map(|(position, _)| position).collect()
                }
            },
            stacks: stacks.into(),
            months: match by_date {
                true => months(&taken),
                false => Vec::new(),
            },
            taken,
            worth: worth.into(),
            events: events.into(),
            albums: Arc::default(),
            people: Arc::default(),
            own: Arc::default(),
            videos: Arc::default(),
            parts: Arc::default(),
            source: wish.source,
            part: wish.part.clone(),
            name: None,
            filter: wish.filter,
            advice: None,
            show: wish.show,
            oldest_first,
            all,
        }
    }

    /// Shows one photo for each album. Those without photos are left out.
    pub fn of_albums(wish: &Wish, mut albums: Vec<Album>) -> Self {
        albums.retain(|album| !album.photos.is_empty());
        // The latest trip, but the most important people.
        albums.sort_by_key(|album| {
            let first = match album.kind {
                Kind::Album => album.photos[0].taken,
                _ => album.photos.len() as i64,
            };
            // People whom the user knows by name.
            let is_nobody = album.kind == Kind::Person && album.name.is_empty();
            (is_nobody, std::cmp::Reverse(first))
        });
        // People come first by how often they're there, whichever way time goes.
        let oldest_first =
            wish.oldest_first && albums.iter().all(|album| album.kind == Kind::Album);
        if oldest_first {
            albums.reverse();
        }
        // The same photo shouldn't stand for two, so those go first that have no
        // choice.
        let mut order: Vec<usize> = (0..albums.len()).collect();
        order.sort_by_key(|at| albums[*at].photos.len());
        let mut taken: HashSet<u32> = HashSet::new();
        let mut covers = vec![0; albums.len()];
        for at in order {
            let photos = &albums[at].photos;
            let is_person = albums[at].kind == Kind::Person;
            let best = (0..photos.len()).max_by_key(|&i| {
                let photo = &photos[i];
                let free = !taken.contains(&photo.photo);
                let is_good = photo.mark.flag() != crate::Flag::Reject;
                let face = if is_person { photo.fit } else { 0 };
                let worth = (is_good, face, rank(photo.mark), photo.fit);
                (free, worth, usize::MAX - i)
            });
            covers[at] = best.unwrap_or(0);
            taken.insert(photos[covers[at]].photo);
        }
        let covers: Vec<AlbumPhoto> = albums
            .iter()
            .zip(covers)
            .map(|(album, cover)| album.photos[cover])
            .collect();
        let events = (0..)
            .zip(albums.iter().zip(&covers))
            .map(|(first, (album, cover))| {
                let taken = |photo: Option<&AlbumPhoto>| photo.map_or(0, |p| p.taken);
                Event {
                    first,
                    photos: album.photos.len() as u32,
                    taken: (taken(album.photos.last()), taken(album.photos.first())),
                    // An idea without a name goes by its days.
                    name: match (&wish.part, album.name.is_empty()) {
                        (Part::Ideas(_), true) => None,
                        _ => Some(album.name.clone()),
                    },
                    near: None,
                    cover: cover.photo,
                }
            });
        Self {
            events: events.collect(),
            photos: covers.iter().map(|cover| cover.photo).collect(),
            taken: covers.iter().map(|cover| cover.taken).collect(),
            worth: vec![0; covers.len()].into(),
            shapes: covers.iter().map(|cover| cover.shape).collect(),
            spots: Arc::default(),
            guessed: Arc::default(),
            stacks: vec![Stack::No; covers.len()].into(),
            months: Vec::new(),
            albums: albums.iter().map(|album| album.id).collect(),
            people: Arc::default(),
            own: Arc::default(),
            videos: Arc::default(),
            parts: match covers.iter().any(|cover| cover.part.is_some()) {
                true => covers.iter().map(|cover| cover.part).collect(),
                false => Arc::default(),
            },
            source: wish.source,
            part: wish.part.clone(),
            name: None,
            filter: wish.filter,
            advice: None,
            show: wish.show,
            oldest_first,
            all: albums.len() as u32,
        }
    }

    /// The day the photo at a position was taken, counted from 1970.
    pub fn day(&self, position: u32) -> Option<i32> {
        Some(dates::day(*self.taken.get(position as usize)?))
    }

    /// The event at a position.
    pub fn event_at(&self, position: u32) -> Option<&Event> {
        let after = self.events.partition_point(|e| e.first <= position);
        self.events.get(after.checked_sub(1)?)
    }

    /// The positions of an event's photos.
    pub fn positions(&self, event: &Event) -> std::ops::Range<u32> {
        let after = self.events.partition_point(|e| e.first <= event.first);
        let end = self.events.get(after).map(|next| next.first);
        event.first..end.unwrap_or(self.photos.len() as u32)
    }
}

/// Which photo stands for an event: the best one, or else what most shots were
/// taken of, or else the one in the middle.
fn cover(list: &[usize], stacks: &[Stack], marks: &[Mark]) -> usize {
    // The same one, whichever way the list goes.
    let middle = match list.is_sorted() {
        true => list.len() / 2,
        false => (list.len() - 1) / 2,
    };
    let size = |stack: Stack| match stack {
        Stack::No | Stack::Follows(_) => 1,
        Stack::Folded(count) | Stack::Unfolded(count) => count,
    };
    let best = (0..list.len()).max_by_key(|&i| {
        (
            rank(marks[list[i]]),
            size(stacks[i]),
            usize::MAX - i.abs_diff(middle),
            list[i],
        )
    });
    list[best.unwrap_or(middle)]
}

fn months(taken: &[i64]) -> Vec<Month> {
    let mut months: Vec<Month> = Vec::new();
    let mut first = 0;
    for same_day in taken.chunk_by(|a, b| dates::day(*a) == dates::day(*b)) {
        let (year, month, _) = dates::civil(dates::day(same_day[0]));
        let last = months.last().map(|m| (m.year, m.month));
        if last != Some((year, month)) {
            months.push(Month { year, month, first });
        }
        first += same_day.len() as u32;
    }
    months
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Flag, events::NOWHERE};

    /// Photos numbered in the order they're given, newest first.
    fn shots(taken: &[&str]) -> Shots {
        let count = taken.len();
        Shots {
            photos: (0..count as u32).collect(),
            facts: events::Facts {
                taken: taken
                    .iter()
                    .map(|at| dates::millis(at.parse().unwrap()))
                    .collect(),
                towns: vec![None; count],
                folders: vec![NOWHERE; count],
            },
            shapes: vec![1.5; count],
            spots: Vec::new(),
            guessed: Vec::new(),
            marks: vec![Mark::default(); count],
            advised: Vec::new(),
            places: vec![1; count],
            stacks: vec![None; count],
            looks: vec![Looks::Unknown; count],
            groups: None,
        }
    }

    fn view(wish: &Wish, shots: &Shots) -> View {
        View::new(wish, shots, |folder| format!("folder {folder}"))
    }

    #[test]
    fn months_are_marked() {
        let list = shots(&[
            "2026-02-01T00:00:00",
            "2026-01-31T10:00:00",
            "2026-01-31T10:00:00",
            "2026-01-01T00:00:00",
            "2025-12-31T23:59:59",
        ]);
        let view = view(&Wish::default(), &list);
        assert_eq!(*view.photos, [0, 1, 2, 3, 4]);
        let month = |year, month, first| Month { year, month, first };
        assert_eq!(
            view.months,
            [month(2026, 2, 0), month(2026, 1, 1), month(2025, 12, 4)]
        );
        assert_eq!(dates::civil(view.day(3).unwrap()), (2026, 1, 1));
        let nothing = View::new(&Wish::default(), &Shots::default(), |_| String::new());
        assert!(nothing.months.is_empty() && nothing.events.is_empty());
    }

    /// Two events, with two stacks of three in the second.
    fn stacked() -> Shots {
        let mut list = shots(&[
            "2026-02-01T12:00:00",
            "2026-02-01T11:59:00",
            "2026-01-01T12:00:09",
            "2026-01-01T12:00:08",
            "2026-01-01T12:00:07",
            "2026-01-01T12:00:03",
            "2026-01-01T12:00:02",
            "2026-01-01T12:00:01",
        ]);
        list.stacks[2..5].fill(Some(9));
        list.stacks[5..8].fill(Some(4));
        // Someone's third photo in there wasn't kept.
        list.stacks[0] = Some(5);
        list
    }

    #[test]
    fn a_stack_shows_its_best() {
        let mut list = stacked();
        let mut wish = Wish {
            fold: true,
            ..Wish::default()
        };
        let plain = view(&wish, &list);
        assert_eq!(*plain.photos, [0, 1, 2, 5]);
        let three = Stack::Folded(3);
        assert_eq!(*plain.stacks, [Stack::No, Stack::No, three, three]);
        assert_eq!((plain.events[1].first, plain.events[1].photos), (2, 6));
        assert_eq!(plain.positions(&plain.events[1]), 2..4);
        assert_eq!(plain.event_at(3), Some(&plain.events[1]));

        list.marks[2] = Mark::default().with_flag(Flag::Reject);
        list.marks[4] = Mark::default().with_stars(1);
        assert_eq!(*view(&wish, &list).photos, [0, 1, 4, 5]);
        wish.unfolded.insert(3);
        let open = view(&wish, &list);
        assert_eq!(*open.photos, [0, 1, 2, 3, 4, 5]);
        let others = Stack::Follows(3);
        assert_eq!(
            open.stacks[2..],
            [Stack::Unfolded(3), others, others, three]
        );
        // Of what passes the filter, one is no stack.
        wish.filter.stars = 1;
        let starred = view(&wish, &list);
        assert_eq!((&*starred.photos, starred.stacks[0]), (&[4][..], Stack::No));
        assert_eq!(starred.all, 8);
    }

    #[test]
    fn events_have_a_cover_and_can_be_opened() {
        let mut list = stacked();
        list.facts.folders[2..].fill(3);
        let mut wish = Wish {
            show: Show::Events,
            fold: true,
            ..Wish::default()
        };
        let covers = view(&wish, &list);
        assert_eq!(*covers.photos, [1, 5]);
        let event = &covers.events[1];
        assert_eq!((event.first, event.photos, event.cover), (1, 6, 5));
        assert_eq!(event.name.as_deref(), Some("folder 3"));
        assert_eq!((covers.months.len(), covers.taken.len()), (2, 2));
        list.marks[7] = Mark::default().with_flag(Flag::Pick);
        assert_eq!(*view(&wish, &list).photos, [1, 7]);

        wish.show = Show::Event(6);
        let open = view(&wish, &list);
        assert_eq!((&*open.photos, open.all), (&[2, 7][..], 6));
        assert_eq!((open.events.len(), open.events[0].first), (1, 0));
        wish.show = Show::Event(77);
        assert!(view(&wish, &list).photos.is_empty());
    }

    #[test]
    fn what_the_user_likes_is_worth_most() {
        let mut list = stacked();
        list.facts.folders[2..].fill(3);
        list.marks[1] = Mark::default().with_flag(Flag::Reject);
        list.marks[3] = Mark::default().with_stars(1);
        list.marks[4] = Mark::default().with_flag(Flag::Pick);
        list.looks[5] = Looks::Note;
        list.looks[6] = Looks::Best;
        let view = view(&Wish::default(), &list);
        assert_eq!(view.photos.len(), 8);
        let mut order: Vec<usize> = (0..8).collect();
        order.sort_by_key(|at| std::cmp::Reverse(view.worth[*at]));
        // The pick also stands for the event.
        assert_eq!((order[0], order[1]), (4, 3));
        assert_eq!((order[6], order[7]), (5, 1));
        // The other event's cover comes before a photo that looks good.
        assert_eq!((order[2], order[3]), (0, 6));
        // Without anything to go by, any few are from all over the place.
        let many = shots(&["2026-01-01T12:00:00"; 1000]);
        let view = super::View::new(&Wish::default(), &many, |_| String::new());
        let mut order: Vec<usize> = (0..1000).collect();
        order.sort_by_key(|at| std::cmp::Reverse(view.worth[*at]));
        let mut some = order[..20].to_vec();
        some.sort_unstable();
        assert!(some[0] < 200 && some[19] > 800, "{some:?}");
        assert!(some.windows(2).all(|w| w[1] - w[0] < 250), "{some:?}");
    }

    #[test]
    fn time_can_go_the_other_way() {
        let mut list = stacked();
        list.facts.folders[2..].fill(3);
        list.marks[4] = Mark::default().with_stars(1);
        for (show, fold) in [
            (Show::Photos, false),
            (Show::Photos, true),
            (Show::Events, true),
            (Show::Event(6), true),
        ] {
            let mut wish = Wish {
                show,
                fold,
                ..Wish::default()
            };
            let newest = view(&wish, &list);
            wish.oldest_first = true;
            let oldest = view(&wish, &list);
            assert!(oldest.oldest_first && !newest.oldest_first);
            assert_eq!(oldest.all, newest.all);
            let back: Vec<u32> = oldest.photos.iter().rev().copied().collect();
            assert_eq!(back, *newest.photos, "{show:?}");
            assert!(oldest.taken.is_sorted() && oldest.months.len() == newest.months.len());
            assert!(
                oldest
                    .months
                    .is_sorted_by_key(|m| (m.year, m.month, m.first))
            );
            for (a, b) in oldest.events.iter().rev().zip(&*newest.events) {
                assert_eq!((a.taken, a.photos, a.cover), (b.taken, b.photos, b.cover));
                let of = |view: &View, event| {
                    let run = view.positions(event);
                    view.photos[run.start as usize..run.end as usize].to_vec()
                };
                let mut same = of(&oldest, a);
                same.reverse();
                assert_eq!(same, of(&newest, b));
            }
        }
    }

    #[test]
    fn a_search_keeps_its_order() {
        let mut list = shots(&[
            "2025-01-01T12:00:00",
            "2026-02-01T12:00:00",
            "2024-03-01T12:00:00",
        ]);
        let called = |name: &str, photos| Group {
            photos,
            name: Name::Called(name.into()),
        };
        list.groups = Some(vec![called("by name", 0..1), called("maybe", 1..3)]);
        let backwards = Wish {
            oldest_first: true,
            ..Wish::default()
        };
        let same = view(&backwards, &list);
        assert_eq!((&*same.photos, same.oldest_first), (&[0, 1, 2][..], false));
        let found = view(&Wish::default(), &list);
        assert_eq!((&*found.photos, found.months.len()), (&[0, 1, 2][..], 0));
        assert_eq!(found.events[1].name.as_deref(), Some("maybe"));
        let (oldest, newest) = found.events[1].days();
        assert_eq!((Some(oldest), Some(newest)), (found.day(2), found.day(1)));
    }

    #[test]
    fn albums_have_covers_of_their_own() {
        let photo = |photo: u32, stars| AlbumPhoto {
            taken: photo as i64 * 86_400_000,
            photo,
            shape: 1.5,
            mark: Mark::default().with_stars(stars),
            fit: 0,
            part: None,
        };
        let album = |id, kind, photos: Vec<AlbumPhoto>| Album {
            id,
            kind,
            name: format!("album {id}"),
            photos,
        };
        let person = Kind::Person;
        let view = View::of_albums(
            &Wish::default(),
            vec![
                album(1, person, vec![photo(5, 0)]),
                album(
                    2,
                    person,
                    vec![photo(9, 0), photo(5, 3), photo(4, 1), photo(3, 0)],
                ),
                album(3, person, vec![]),
                album(4, person, vec![photo(9, 0), photo(5, 0)]),
            ],
        );
        assert_eq!((&*view.albums, view.all), (&[2, 4, 1][..], 3));
        assert_eq!(*view.photos, [4, 9, 5]);
        let first = &view.events[0];
        assert_eq!((first.photos, first.days()), (4, (3, 9)));
        let trips = vec![
            album(1, Kind::Album, vec![photo(3, 0), photo(2, 0)]),
            album(2, Kind::Album, vec![photo(8, 0)]),
        ];
        assert_eq!(
            *View::of_albums(&Wish::default(), trips.clone()).albums,
            [2, 1]
        );
        let backwards = Wish {
            oldest_first: true,
            ..Wish::default()
        };
        assert_eq!(*View::of_albums(&backwards, trips).albums, [1, 2]);
    }
}
