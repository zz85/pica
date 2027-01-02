//! Finds people in photos, and knows whose faces are whose.
//!
//! Models find the faces in a thumbnail and turn each into 512 numbers, which are kept
//! in a file. Every now and then, [`people`](crate::people) tells from those who is
//! who. What the user says about it is in the catalog, and always holds.

use crate::{
    catalog::{Before, Catalog, Face, Person},
    glance::came_out,
    library::{Progress, Shared},
    lookout::{self, BATCH, Lookout, Next, THREADS},
    media,
    people::{self, Known, Loose, News, Sum},
    priority,
    slots::Slots,
    system::HAS_VISION,
    view::is_same_name,
};
use anyhow::{Context as _, Result, ensure};
use pica_cloud::Kind;
use pica_edit::{Frame, Pixels};
use pica_models::{self as models, Look, Place, files::Model};
use rayon::ThreadPool;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::RwLock,
    time::{Duration, Instant},
};

/// In pixels of a thumbnail. Of smaller faces, there's too little to see.
const NARROWEST: f32 = 20.0;
/// How clear a face has to be to begin a group. Those that aren't look more like each
/// other than like whoever it is.
const CLEAR: f32 = 18.0;
/// The same for one of somebody who's known.
const VAGUE: f32 = 15.0;
/// People appear after so many new faces, or so much time, while there are more photos
/// to look at.
const MANY_FACES: usize = 2000;
const NEWS: Duration = Duration::from_secs(20);
/// The user only hears about more photos than this.
const MANY: usize = 200;
/// How much alike somebody has to be to be suggested.
const MAYBE: f32 = 0.2;
/// How many pictures of somebody the user needs to tell who that is.
const PORTRAITS: usize = 5;

const KIND: &[u8; 8] = b"PICAFAC1";
/// Goes up when groups come about in another way, so that everyone is compared again.
const VERSION: u64 = 1;

pub struct Faces {
    /// What each face looks like, by its number.
    looks: Slots,
    known: RwLock<Everyone>,
    pub lookout: Lookout,
}

#[derive(Default)]
struct Everyone {
    /// By their numbers.
    faces: Vec<Option<Face>>,
    of_photo: HashMap<u32, Vec<u32>>,
    /// Whether each photo was searched for faces.
    seen: Vec<bool>,
    people: HashMap<i64, Person>,
    strangers: HashSet<(u32, i64)>,
    /// Faces that nobody has compared with others yet.
    new: HashSet<u32>,
    /// The user has said something since.
    is_stale: bool,
    /// Counts what the user has said.
    said: u64,
}

/// What the user says about people.
#[derive(Clone, Debug, PartialEq)]
pub enum Say {
    /// All of these are one person, who's called like that. That may be somebody who's
    /// known by that name.
    Name(Who, String),
    /// All of these are this person.
    Same(Who, i64),
    /// Somebody isn't in these photos.
    Not(i64, Vec<u32>),
    /// Whether these people should be shown.
    Ignore(Vec<i64>, bool),
    /// It was better before.
    Back(Before),
}

/// Who it's about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Who {
    People(Vec<i64>),
    /// A single face, whoever it was before.
    Face(u32),
}

/// Somebody whom a face could belong to.
#[derive(Clone, Debug, PartialEq)]
pub struct Guess {
    /// Nobody yet if only a cloud library knows them.
    pub person: Option<i64>,
    pub name: String,
    pub photos: u32,
    /// Whether they look alike, or are in the same photos.
    pub is_likely: bool,
}

/// Somebody whom the user is about to name.
#[derive(Clone, Debug, PartialEq)]
pub struct Puzzle {
    /// Without those that aren't Pica's own.
    pub who: Who,
    /// What some of them are called already.
    pub name: String,
    /// Whose this face is thought to be, if they have a name.
    pub now: Option<Person>,
    /// Some of their faces: the photo and the place in it.
    pub faces: Vec<(u32, Place)>,
    /// People with a name whom they could be, the most likely first.
    pub guesses: Vec<Guess>,
}

/// A face in a photo, for showing to the user.
#[derive(Clone, Debug, PartialEq)]
pub struct Portrait {
    pub face: u32,
    pub place: Place,
    pub person: Option<i64>,
    /// Empty if nobody has said it.
    pub name: String,
}

/// How well a face stands for somebody, and where it is in the photo.
pub type Portrayed = (f32, Place);

impl Everyone {
    fn face(&self, face: u32) -> Option<&Face> {
        self.faces.get(face as usize)?.as_ref()
    }

    fn all(&self) -> impl Iterator<Item = (u32, &Face)> {
        let all = (0..).zip(&self.faces);
        all.filter_map(|(number, face)| Some((number, face.as_ref()?)))
    }

    fn add(&mut self, number: u32, face: Face) {
        let at = number as usize;
        if self.faces.len() <= at {
            self.faces.resize(at + 1, None);
        }
        self.faces[at] = Some(face);
        self.of_photo.entry(face.photo).or_default().push(number);
    }

    fn see(&mut self, photo: u32) {
        let at = photo as usize;
        if self.seen.len() <= at {
            self.seen.resize(at + 1, false);
        }
        self.seen[at] = true;
    }

    fn forget(&mut self, photo: u32) {
        if let Some(seen) = self.seen.get_mut(photo as usize) {
            *seen = false;
        }
        for face in self.of_photo.remove(&photo).unwrap_or_default() {
            self.faces[face as usize] = None;
            self.new.remove(&face);
            self.strangers.retain(|(stranger, _)| *stranger != face);
        }
    }

    fn of(&self, person: i64) -> Vec<u32> {
        let own = self.all().filter(|(_, face)| face.person == Some(person));
        own.map(|(number, _)| number).collect()
    }

    /// Says whose faces are, in the catalog and here.
    fn give(
        &mut self,
        catalog: &Catalog,
        faces: &[u32],
        person: Option<i64>,
        told: bool,
    ) -> Result<()> {
        catalog.set_faces_of(faces, person, told)?;
        for face in faces {
            if let Some(face) = self.faces.get_mut(*face as usize).and_then(Option::as_mut) {
                (face.person, face.told) = (person, told);
            }
        }
        if person.is_none() {
            // Those that were taken out of somebody can be somebody else together.
            self.new.extend(faces);
        }
        Ok(())
    }

    fn set_person(&mut self, catalog: &Catalog, person: Person) -> Result<()> {
        catalog.set_person(&person)?;
        self.people.insert(person.id, person);
        Ok(())
    }

    fn set_stranger(
        &mut self,
        catalog: &Catalog,
        face: u32,
        person: i64,
        is_one: bool,
    ) -> Result<()> {
        catalog.set_stranger(face, person, is_one)?;
        match is_one {
            true => self.strangers.insert((face, person)),
            false => self.strangers.remove(&(face, person)),
        };
        Ok(())
    }

    /// What the catalog has to say about faces and people now.
    fn before(&self, faces: &[u32], people: &[i64]) -> Before {
        let whose = |face: &u32| {
            let known = self.face(*face)?;
            Some((*face, known.person, known.told))
        };
        Before {
            faces: faces.iter().filter_map(whose).collect(),
            people: people
                .iter()
                .filter_map(|person| self.people.get(person).cloned())
                .collect(),
            strangers: Vec::new(),
        }
    }

    /// Does what the user says. Returns how it was before.
    fn hear(&mut self, catalog: &Catalog, say: Say) -> Result<Before> {
        match say {
            Say::Name(who, name) => {
                let name = name.trim();
                ensure!(!name.is_empty(), "Nobody is called nothing");
                let mut known = self.people.values();
                let same = known.find(|person| is_same_name(&person.name, name));
                if let Some(same) = same.map(|same| same.id) {
                    return self.hear(catalog, Say::Same(who, same));
                }
                let first = match &who {
                    // The one with a name, or else the one with the most photos.
                    Who::People(people) => {
                        let known = people.iter().filter(|id| self.people.contains_key(id));
                        let first = known.copied().max_by_key(|id| {
                            (!self.people[id].name.is_empty(), self.of(*id).len())
                        });
                        first.context("They're gone")?
                    }
                    Who::Face(_) => catalog.new_person("")?,
                };
                let is_new = !self.people.contains_key(&first);
                let mut before = self.before(&[], &[first]);
                self.set_person(
                    catalog,
                    Person {
                        id: first,
                        name: name.to_owned(),
                        ignored: false,
                    },
                )?;
                let more = self.hear(catalog, Say::Same(who, first))?;
                before.faces = more.faces;
                before.strangers = more.strangers;
                let mut others = more.people;
                others.retain(|person| person.id != first);
                before.people.extend(others);
                if is_new {
                    // Without a name and without faces, nobody misses them.
                    before.people.push(Person {
                        id: first,
                        name: String::new(),
                        ignored: false,
                    });
                }
                Ok(before)
            }
            Say::Same(who, person) => {
                ensure!(self.people.contains_key(&person), "They're gone");
                let (faces, people) = match who {
                    Who::People(mut people) => {
                        people.retain(|other| *other != person);
                        let faces = people.iter().flat_map(|other| self.of(*other)).collect();
                        (faces, people)
                    }
                    Who::Face(face) => (vec![face], Vec::new()),
                };
                let mut before = self.before(&faces, &people);
                for &face in &faces {
                    let was = self.face(face).context("This face is gone")?.person;
                    if self.strangers.contains(&(face, person)) {
                        before.strangers.push((face, person, true));
                        self.set_stranger(catalog, face, person, false)?;
                    }
                    // One face that's somebody else's says that it was a mistake. If it's
                    // everybody's, they are the same.
                    if let Some(was) = was.filter(|was| people.is_empty() && *was != person) {
                        before.strangers.push((face, was, false));
                        self.set_stranger(catalog, face, was, true)?;
                    }
                }
                self.give(catalog, &faces, Some(person), true)?;
                Ok(before)
            }
            Say::Not(person, photos) => {
                let faces = photos.iter().filter_map(|photo| self.of_photo.get(photo));
                let mut faces: Vec<u32> = faces.flatten().copied().collect();
                faces.retain(|face| self.face(*face).is_some_and(|f| f.person == Some(person)));
                let mut before = self.before(&faces, &[]);
                self.give(catalog, &faces, None, false)?;
                for face in faces {
                    before.strangers.push((face, person, false));
                    self.set_stranger(catalog, face, person, true)?;
                }
                Ok(before)
            }
            Say::Ignore(people, ignored) => {
                let before = self.before(&[], &people);
                for person in &before.people {
                    let person = Person {
                        ignored,
                        ..person.clone()
                    };
                    self.set_person(catalog, person)?;
                }
                Ok(before)
            }
            Say::Back(before) => {
                let faces: Vec<u32> = before.faces.iter().map(|face| face.0).collect();
                let people: Vec<i64> = before.people.iter().map(|person| person.id).collect();
                let mut now = self.before(&faces, &people);
                for person in before.people {
                    self.set_person(catalog, person)?;
                }
                for (face, person, told) in before.faces {
                    // They may be gone since.
                    let person = person.filter(|person| self.people.contains_key(person));
                    if self.face(face).is_some() {
                        self.give(catalog, &[face], person, told)?;
                    }
                }
                for (face, person, is_one) in before.strangers {
                    if self.face(face).is_some() && self.people.contains_key(&person) {
                        now.strangers.push((face, person, !is_one));
                        self.set_stranger(catalog, face, person, is_one)?;
                    }
                }
                Ok(now)
            }
        }
    }
}

impl Faces {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self {
            looks: Slots::open(path, KIND, &[Look::SIZE])?,
            known: RwLock::default(),
            lookout: Lookout::default(),
        })
    }

    pub fn load(&self, catalog: &Catalog) -> Result<()> {
        let mut all = Everyone::default();
        for (number, face) in catalog.faces()? {
            all.add(number, face);
        }
        for photo in catalog.faced()? {
            all.see(photo);
        }
        let people = catalog.own_people()?.into_iter();
        all.people = people.map(|person| (person.id, person)).collect();
        all.strangers = catalog.strangers()?.into_iter().collect();
        // Pica may have been closed before it got to that.
        let compared = self.compared()?;
        let new = all.all().map(|face| face.0).filter(|at| *at >= compared);
        all.new = new.collect();
        *self.known.write().unwrap() = all;
        Ok(())
    }

    /// Faces with smaller numbers have been compared with each other.
    fn compared(&self) -> Result<u32> {
        let note = self.looks.note()?;
        Ok(if note >> 32 == VERSION {
            note as u32
        } else {
            0
        })
    }

    fn set_compared(&self, faces: u32) -> Result<()> {
        self.looks.set_note(VERSION << 32 | u64::from(faces))
    }

    fn look(&self, face: u32) -> Option<[i8; Look::SIZE]> {
        let (all, _) = self.looks.get(0, face)?.as_chunks::<{ Look::SIZE }>();
        Some(all.first()?.map(|byte| byte as i8))
    }

    fn has_seen(&self, photo: u32) -> bool {
        let known = self.known.read().unwrap();
        known.seen.get(photo as usize).is_some_and(|seen| *seen)
    }

    /// Photos that are gone or look different now, or whose number was another's.
    pub fn forget(&self, catalog: &Catalog, photos: &[u32]) -> Result<()> {
        let mut known = self.known.write().unwrap();
        for &photo in photos {
            if known.seen.get(photo as usize).is_some_and(|seen| *seen) {
                catalog.forget_faces(photo)?;
                known.forget(photo);
            }
        }
        drop(known);
        self.lookout.look_again_at(photos);
        Ok(())
    }

    fn add(&self, catalog: &Catalog, photo: u32, faces: &[models::Face]) -> Result<usize> {
        let places: Vec<(Place, f32)> = faces.iter().map(|f| (f.place, f.clear)).collect();
        let numbers = catalog.set_faces(photo, &places)?;
        let mut known = self.known.write().unwrap();
        known.forget(photo);
        known.see(photo);
        for (number, face) in numbers.iter().zip(faces) {
            self.looks
                .write(0, *number, &face.look.0.map(|n| n as u8))?;
            let (place, clear) = (face.place, face.clear);
            known.add(
                *number,
                Face {
                    photo,
                    place,
                    clear,
                    person: None,
                    told: false,
                },
            );
            known.new.insert(*number);
        }
        Ok(numbers.len())
    }

    /// For each person, where their face is in each of their photos and how well it
    /// stands for them.
    pub fn portraits(&self) -> HashMap<i64, HashMap<u32, Portrayed>> {
        let mut all: HashMap<i64, HashMap<u32, Portrayed>> = HashMap::new();
        for (_, face) in self.known.read().unwrap().all() {
            let Some(person) = face.person else { continue };
            let good = worth(face);
            let best = all.entry(person).or_default().entry(face.photo);
            let best = best.or_insert((good, face.place));
            if good > best.0 {
                *best = (good, face.place);
            }
        }
        all
    }

    pub fn people(&self) -> Vec<Person> {
        self.known
            .read()
            .unwrap()
            .people
            .values()
            .cloned()
            .collect()
    }

    pub fn person(&self, id: i64) -> Option<Person> {
        self.known.read().unwrap().people.get(&id).cloned()
    }

    /// The photos that somebody is on. Some more than once.
    pub fn photos(&self, person: i64) -> Vec<u32> {
        let known = self.known.read().unwrap();
        let own = known.all().filter(|(_, face)| face.person == Some(person));
        own.map(|(_, face)| face.photo).collect()
    }

    /// The faces in a photo, from left to right.
    pub fn in_photo(&self, photo: u32) -> Vec<Portrait> {
        let known = self.known.read().unwrap();
        let faces = known.of_photo.get(&photo).into_iter().flatten();
        let portrait = |number: &u32| {
            let face = known.face(*number)?;
            let person = face.person.and_then(|person| known.people.get(&person));
            Some(Portrait {
                face: *number,
                place: face.place,
                person: person.map(|person| person.id),
                name: person.map_or(String::new(), |person| person.name.clone()),
            })
        };
        let mut faces: Vec<Portrait> = faces.filter_map(portrait).collect();
        faces.sort_by(|a, b| a.place.left.total_cmp(&b.place.left));
        faces
    }

    /// Where faces are in a photo as the camera saw it, and how clear they are.
    pub fn clear(&self, photo: u32) -> Vec<(Place, f32)> {
        let known = self.known.read().unwrap();
        let faces = known.of_photo.get(&photo).into_iter().flatten();
        let faces = faces.filter_map(|number| known.face(*number));
        faces.map(|face| (face.place, face.clear)).collect()
    }

    /// Compares new faces with all others, and everyone with each other. Returns
    /// whether that has changed anything.
    fn group(&self, shared: &Shared, threads: &ThreadPool) -> Result<bool> {
        let new = {
            let mut all = self.known.write().unwrap();
            if all.new.is_empty() && !all.is_stale {
                return Ok(false);
            }
            all.is_stale = false;
            std::mem::take(&mut all.new)
        };
        let (known, loose, strangers, count, said) = {
            let all = self.known.read().unwrap();
            let mut sums: HashMap<i64, Sum> = HashMap::new();
            let mut loose = Vec::new();
            for (number, face) in all.all().filter(|(_, face)| face.clear >= VAGUE) {
                let Some(look) = self.look(number) else {
                    continue;
                };
                match face.person {
                    // One that's vague says little about anyone else.
                    Some(_) if face.clear < CLEAR => {}
                    Some(person) => sums.entry(person).or_default().add(&look),
                    None => loose.push(Loose {
                        face: number,
                        look,
                        is_new: new.contains(&number),
                        is_clear: face.clear >= CLEAR,
                    }),
                }
            }
            let mut strangers: HashMap<i64, HashSet<i64>> = HashMap::new();
            for (face, person) in &all.strangers {
                if let Some(one) = all.face(*face).and_then(|face| face.person) {
                    strangers.entry(one).or_default().insert(*person);
                }
            }
            let known = sums.into_iter().filter_map(|(person, sum)| {
                let known = all.people.get(&person)?;
                Some(Known {
                    person,
                    has_name: !known.name.is_empty(),
                    is_ignored: known.ignored,
                    strangers: strangers.remove(&person).unwrap_or_default(),
                    sum,
                })
            });
            let mut known: Vec<Known> = known.collect();
            known.sort_unstable_by_key(|known| known.person);
            let count = all.faces.len() as u32;
            (known, loose, all.strangers.clone(), count, all.said)
        };
        let News {
            joined,
            new,
            merged,
        } = threads.install(|| people::group(&known, &loose, &strangers));
        if joined.is_empty() && new.is_empty() && merged.is_empty() {
            self.set_compared(count)?;
            return Ok(false);
        }
        let mut catalog = shared.catalog.lock().unwrap();
        let mut all = self.known.write().unwrap();
        if all.said != said {
            // The user knows better, so it has to think again.
            all.new
                .extend(loose.iter().filter(|l| l.is_new).map(|l| l.face));
            all.is_stale = true;
            self.lookout.look_again();
            return Ok(false);
        }
        let done = catalog.transaction(|catalog| {
            let is_free = |all: &Everyone, face: &u32| {
                // Its photo may be gone by now.
                all.face(*face).is_some_and(|face| face.person.is_none())
            };
            let mut of: HashMap<i64, Vec<u32>> = HashMap::new();
            for (face, person) in joined {
                of.entry(person).or_default().push(face);
            }
            for (person, mut faces) in of {
                faces.retain(|face| is_free(&all, face));
                all.give(catalog, &faces, Some(person), false)?;
            }
            for (from, into) in merged {
                let faces = all.of(from);
                all.give(catalog, &faces, Some(into), false)?;
            }
            for mut faces in new {
                faces.retain(|face| is_free(&all, face));
                if faces.is_empty() {
                    continue;
                }
                let person = Person {
                    id: catalog.new_person("")?,
                    name: String::new(),
                    ignored: false,
                };
                all.give(catalog, &faces, Some(person.id), false)?;
                all.people.insert(person.id, person);
            }
            catalog.count_people()
        });
        if done.is_err() {
            // Nothing of it is in the catalog.
            drop(all);
            self.load(&catalog)?;
        }
        done?;
        self.set_compared(count)?;
        Ok(true)
    }
}

/// How well a face stands for somebody.
fn worth(face: &Face) -> f32 {
    /// A larger one isn't better any more.
    const LARGE: f32 = 0.2;
    face.place.width.min(LARGE) / LARGE * face.clear
}

/// The square around a face that shows who it is: from the left, from the top, and how
/// large, in pixels of a photo of this size.
pub fn around(place: Place, (width, height): (u32, u32)) -> (u32, u32, u32) {
    /// As much of the head as there usually is around a face.
    const MORE: f32 = 1.7;
    let (w, h) = (width as f32, height as f32);
    let side = (place.width * w).max(place.height * h) * MORE;
    let side = side.min(w.min(h)).max(1.0).round();
    let middle = |start: f32, part: f32, whole: f32| {
        let start = (start + part / 2.0) * whole - side / 2.0;
        start.clamp(0.0, whole - side) as u32
    };
    (
        middle(place.left, place.width, w),
        middle(place.top, place.height, h),
        side as u32,
    )
}

pub fn run(shared: &Shared) {
    priority::background();
    let faces = &shared.faces;
    let threads = match lookout::threads() {
        Ok(threads) => threads,
        Err(error) => return shared.report(&error),
    };
    faces.lookout.look_again();
    let mut finder = None;
    loop {
        match faces.lookout.wait(shared, finder.is_some()) {
            Next::Look if !shared.models.is_ready(Model::Faces) => {}
            Next::Look => {
                if let Err(error) = look(shared, &threads, &mut finder) {
                    finder = None;
                    shared.report(&error.context("Pica can't look for people"));
                }
                shared.status.lock().unwrap().meet = None;
                faces.lookout.done();
                (shared.changed)();
            }
            Next::Rest => finder = None,
            Next::Close => return,
        }
    }
}

fn look(shared: &Shared, threads: &ThreadPool, finder: &mut Option<models::Faces>) -> Result<()> {
    let faces = &shared.faces;
    let mut todo = faces.lookout.todo(shared, |photo| faces.has_seen(photo));
    let mut progress = Progress {
        name: String::new(),
        done: 0,
        total: todo.len() as u32,
        failed: 0,
    };
    let (mut told, mut new) = (Instant::now(), 0);
    let group = || {
        if faces.group(shared, threads)? {
            shared.count_people()?;
            shared.show_kind(Kind::Person);
        }
        anyhow::Ok(())
    };
    while !todo.is_empty() && !shared.closing() {
        if finder.is_none() {
            *finder = Some(models::Faces::open(&shared.models.folder, THREADS)?);
        }
        let Some(finder) = finder else { break };
        let photos = todo.split_off(todo.len().saturating_sub(BATCH));
        let (there, pictures) = faces.lookout.open(shared, threads, &photos)?;
        let mut found = Vec::with_capacity(there.len());
        for (photo, picture) in there.into_iter().zip(&pictures) {
            found.push((photo, finder.find(picture, NARROWEST)?));
        }
        {
            // Nobody can replace a picture meanwhile.
            let mut catalog = shared.catalog.lock().unwrap();
            new += catalog.transaction(|catalog| {
                let mut new = 0;
                for ((photo, place), found) in &found {
                    // If somebody did before, it's up again.
                    if catalog.thumbs(*photo)?.0 == Some(*place) {
                        new += faces.add(catalog, *photo, found)?;
                        if !HAS_VISION {
                            let clear = came_out(&faces.clear(*photo));
                            shared.glances.know_faces(catalog, *photo, clear)?;
                        }
                    }
                }
                Ok(new)
            })?;
        }
        progress.done += photos.len() as u32;
        if progress.total as usize > MANY {
            shared.status.lock().unwrap().meet = Some(progress.clone());
            (shared.changed)();
        }
        if new >= MANY_FACES || new > 0 && told.elapsed() > NEWS {
            group()?;
            (told, new) = (Instant::now(), 0);
        }
    }
    group()
}

/// Where a part of a photo is once that's turned and cropped. None if most of it is gone.
fn within(frame: &Frame, shape: f32, place: Place) -> Option<Place> {
    const WIDTH: f32 = 10_000.0;
    let size = (WIDTH as u32, ((WIDTH / shape.max(0.01)) as u32).max(1));
    let to = frame.to_original(size);
    let (right, bottom) = (place.left + place.width, place.top + place.height);
    let (x, y) = to.undo((place.left + right) / 2.0, (place.top + bottom) / 2.0);
    if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
        return None;
    }
    let corners = [
        (place.left, place.top),
        (right, place.top),
        (place.left, bottom),
        (right, bottom),
    ];
    let corners = corners.map(|(x, y)| to.undo(x, y));
    let (mut low, mut high) = ((1.0f32, 1.0f32), (0.0f32, 0.0f32));
    for (x, y) in corners {
        low = (low.0.min(x.max(0.0)), low.1.min(y.max(0.0)));
        high = (high.0.max(x.min(1.0)), high.1.max(y.min(1.0)));
    }
    Some(Place {
        left: low.0,
        top: low.1,
        width: high.0 - low.0,
        height: high.1 - low.1,
    })
}

impl Shared {
    /// Where faces are in a photo as it's shown, if they were looked for.
    pub fn faces_shown(&self, photo: u32) -> Vec<Place> {
        let faces = self.faces.clear(photo).into_iter().map(|face| face.0);
        let Some(edit) = self.edit(photo) else {
            return faces.collect();
        };
        let shape = self
            .columns
            .read()
            .unwrap()
            .shapes
            .get(photo as usize)
            .copied();
        let shape = shape.filter(|shape| *shape > 0.0).unwrap_or(1.0);
        faces
            .filter_map(|face| within(&edit.frame, shape, face))
            .collect()
    }

    /// Notes how many people there are.
    pub fn count_people(&self) -> Result<()> {
        let count = self
            .catalog
            .lock()
            .unwrap()
            .count_shown_people(people::LEAST)?;
        self.status.lock().unwrap().people = count;
        Ok(())
    }

    /// Does what the user says about people, and tells how to take that back.
    pub fn hear(&self, say: Say) -> Result<Before> {
        let before = {
            let mut catalog = self.catalog.lock().unwrap();
            let mut known = self.faces.known.write().unwrap();
            let before = catalog.transaction(|catalog| {
                let before = known.hear(catalog, say)?;
                catalog.count_people()?;
                Ok(before)
            });
            if before.is_err() {
                // Nothing of it is in the catalog.
                drop(known);
                self.faces.load(&catalog)?;
            } else {
                known.is_stale = true;
                known.said += 1;
                // If Pica is closed before it has compared them, it has to do so later.
                if let Some(first) = known.new.iter().min() {
                    self.faces
                        .set_compared((*first).min(self.faces.compared()?))?;
                }
            }
            before?
        };
        self.count_people()?;
        self.faces.lookout.look_again();
        self.rebuild_now(|_| {});
        (self.changed)();
        Ok(before)
    }

    /// What there is to know about somebody before the user says who that is.
    pub fn ponder(&self, who: Who) -> Result<Puzzle> {
        let faces = &self.faces;
        let (mut puzzle, mut guesses, photos, others) = {
            let known = faces.known.read().unwrap();
            let is_own = |person: &i64| known.people.contains_key(person);
            let (who, own, others): (Who, Vec<u32>, Vec<i64>) = match who {
                Who::People(people) => {
                    let (own, others): (Vec<i64>, _) = people.into_iter().partition(is_own);
                    ensure!(
                        !own.is_empty(),
                        "That's what a cloud library calls them, so only it can change that"
                    );
                    let faces = own.iter().flat_map(|person| known.of(*person)).collect();
                    (Who::People(own), faces, others)
                }
                Who::Face(face) => (Who::Face(face), vec![face], Vec::new()),
            };
            let now = |face: u32| known.face(face)?.person;
            let now = match who {
                Who::Face(face) => now(face).and_then(|person| known.people.get(&person)),
                Who::People(_) => None,
            };
            let mut looks = Sum::default();
            own.iter()
                .filter_map(|face| faces.look(*face))
                .for_each(|look| looks.add(&look));
            let is_one = |person: &Person| match &who {
                Who::People(all) => all.contains(&person.id),
                Who::Face(_) => now.is_some_and(|now| now.id == person.id),
            };
            let mut sums: HashMap<i64, (Sum, HashSet<u32>)> = HashMap::new();
            for (number, face) in known.all() {
                let person = face.person.and_then(|person| known.people.get(&person));
                let person = person.filter(|p| !p.name.is_empty() && !is_one(p));
                if let (Some(person), Some(look)) = (person, faces.look(number)) {
                    let (sum, photos) = sums.entry(person.id).or_default();
                    sum.add(&look);
                    photos.insert(face.photo);
                }
            }
            let guess = |(person, (sum, photos)): (i64, (Sum, HashSet<u32>))| {
                let like = sum.like(&looks);
                let guess = Guess {
                    person: Some(person),
                    name: known.people[&person].name.clone(),
                    photos: photos.len() as u32,
                    is_likely: like >= MAYBE,
                };
                (like, guess)
            };
            let guesses: Vec<(f32, Guess)> = sums.into_iter().map(guess).collect();
            let mut own: Vec<Face> = own.iter().filter_map(|f| known.face(*f)).copied().collect();
            own.sort_by(|a, b| worth(b).total_cmp(&worth(a)));
            let name = match &who {
                Who::People(all) => {
                    let mut names = all.iter().map(|person| &known.people[person].name);
                    names.find(|name| !name.is_empty()).cloned()
                }
                Who::Face(_) => None,
            };
            let puzzle = Puzzle {
                faces: own
                    .iter()
                    .take(PORTRAITS)
                    .map(|f| (f.photo, f.place))
                    .collect(),
                name: name.unwrap_or_default(),
                now: now.filter(|now| !now.name.is_empty()).cloned(),
                who,
                guesses: Vec::new(),
            };
            let photos: HashSet<u32> = own.iter().map(|face| face.photo).collect();
            (puzzle, guesses, photos, others)
        };
        guesses.sort_by(|a, b| match a.1.is_likely || b.1.is_likely {
            true => b.0.total_cmp(&a.0),
            false => a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()),
        });
        puzzle.guesses = guesses.into_iter().map(|guess| guess.1).collect();
        let reader = self.reader.lock().unwrap();
        // The user says that they are the same.
        for other in others {
            if puzzle.name.is_empty() {
                puzzle.name = reader.album_name(other)?.unwrap_or_default();
            }
        }
        // Services may know them by name already.
        let mut there: Vec<u32> = photos.into_iter().collect();
        there.sort_unstable();
        there.truncate(500);
        let clouds = reader.people_with(&there)?;
        // Friends are there now and then, and in a single photo it can be anyone.
        let most = clouds.first().map_or(0, |album| album.1);
        let least = (most / 2 + 1).max(if there.len() < people::LEAST { 1 } else { 2 });
        for (album, count) in clouds.into_iter().rev() {
            let mut known = puzzle.guesses.iter();
            if count >= least && !known.any(|guess| is_same_name(&guess.name, &album.name)) {
                let guess = Guess {
                    person: None,
                    name: album.name,
                    photos: album.photos,
                    is_likely: true,
                };
                puzzle.guesses.insert(0, guess);
            }
        }
        Ok(puzzle)
    }

    /// The pictures of some faces, given their photo and place.
    pub fn cut_out(&self, faces: &[(u32, Place)], size: u32) -> Vec<Option<Pixels>> {
        let one = |(photo, place): &(u32, Place)| {
            // As the camera saw it, or the face would be somewhere else.
            let thumb = self.reader.lock().unwrap().thumbs(*photo)?.0;
            let jpeg = self.thumbs.read_at(thumb.context("no thumbnail")?)?;
            let picture = media::open_thumb(&jpeg)?;
            anyhow::Ok(cut_out(
                &picture,
                around(*place, (picture.width, picture.height)),
                size,
            ))
        };
        faces.iter().map(|face| one(face).ok()).collect()
    }
}

/// A square part of a picture in another size.
fn cut_out(picture: &Pixels, (left, top, side): (u32, u32, u32), size: u32) -> Pixels {
    let scale = side as f32 / size as f32;
    // Several of its pixels make one, and between two there's a mix of them.
    let fine = (scale.ceil() as u32 * 2).clamp(2, 16);
    let last = side.saturating_sub(1) as f32;
    let at = |to: u32, sub: u32| {
        let at = (to as f32 + (sub as f32 + 0.5) / fine as f32) * scale - 0.5;
        let at = at.clamp(0.0, last);
        let next = (at + 1.0).min(last);
        (at as u32, next as u32, at.fract())
    };
    let pixel = |x: u32, y: u32| {
        let at = ((top + y) * picture.width + left + x) as usize * 4;
        [0, 1, 2].map(|part| f32::from(picture.rgba[at + part]))
    };
    Pixels::from_fn(size, size, |x, y| {
        let mut sum = [0.0; 3];
        for sub in 0..fine * fine {
            let (x, x2, across) = at(x, sub % fine);
            let (y, y2, down) = at(y, sub / fine);
            for (x, y, weight) in [
                (x, y, (1.0 - across) * (1.0 - down)),
                (x2, y, across * (1.0 - down)),
                (x, y2, (1.0 - across) * down),
                (x2, y2, across * down),
            ] {
                let pixel = pixel(x, y);
                (0..3).for_each(|part| sum[part] += pixel[part] * weight);
            }
        }
        sum.map(|sum| (sum / (fine * fine) as f32).round() as u8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_go_with_the_frame() {
        let face = Place {
            left: 0.2,
            top: 0.1,
            width: 0.1,
            height: 0.2,
        };
        let is_at = |frame: &Frame, [left, top, width, height]: [f32; 4]| {
            let found = within(frame, 1.5, face).unwrap();
            let found = [found.left, found.top, found.width, found.height];
            let pairs = found.into_iter().zip([left, top, width, height]);
            pairs.into_iter().all(|(a, b)| (a - b).abs() < 1e-3)
        };
        let mut frame = Frame::default();
        assert!(is_at(&frame, [0.2, 0.1, 0.1, 0.2]));
        frame.turn_right();
        assert!(is_at(&frame, [0.7, 0.2, 0.2, 0.1]));
        frame.turn_left();
        // In the left half, it's twice as wide, and the right half has nothing of it.
        frame.crop.width = 0.5;
        frame.crop.x = 0.25;
        assert!(is_at(&frame, [0.4, 0.1, 0.2, 0.2]));
        frame.crop.x = 0.75;
        assert!(within(&frame, 1.5, face).is_none());
    }
}
