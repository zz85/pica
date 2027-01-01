//! Tells which faces are the same person's.
//!
//! Groups grow from the pairs that look most alike. Two groups become one if their
//! faces are alike on average, so a single face that looks like two people doesn't
//! join them. What the user has said always holds.

use pica_models::Look;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

const SIZE: usize = Look::SIZE;
/// How much alike the faces of two groups have to be, on average. A single pair is two
/// small groups. See `library-bench people`.
const SAME: f32 = 0.4;
/// Fewer photos of somebody aren't worth a name. Strangers are on one or two.
pub const LEAST: usize = 3;
/// Merging changes what's alike, so it takes some rounds. More change nothing.
const ROUNDS: usize = 3;

/// A face that nobody has assigned to anyone yet.
pub struct Loose {
    pub face: u32,
    pub look: [i8; SIZE],
    /// It wasn't there the last time.
    pub is_new: bool,
    /// If not, it can only belong to somebody who's known.
    pub is_clear: bool,
}

/// Somebody who's known already.
pub struct Known {
    pub person: i64,
    pub has_name: bool,
    /// The user doesn't want to see them.
    pub is_ignored: bool,
    /// Who some of their faces aren't.
    pub strangers: HashSet<i64>,
    /// All of their faces added up, and how many those are.
    pub sum: Sum,
}

/// Faces added up. What two sums have in common is what each pair of their faces has,
/// all together.
#[derive(Clone)]
pub struct Sum {
    all: Box<[f32; SIZE]>,
    count: f32,
}

impl Default for Sum {
    fn default() -> Self {
        Self {
            all: Box::new([0.0; SIZE]),
            count: 0.0,
        }
    }
}

impl Sum {
    pub fn add(&mut self, look: &[i8; SIZE]) {
        let all = self.all.iter_mut().zip(look);
        all.for_each(|(sum, n)| *sum += f32::from(*n) / Look::LENGTH);
        self.count += 1.0;
    }

    fn join(&mut self, other: &Self) {
        let all = self.all.iter_mut().zip(other.all.iter());
        all.for_each(|(sum, n)| *sum += n);
        self.count += other.count;
    }

    /// How much the faces of two are alike, on average.
    pub fn like(&self, other: &Self) -> f32 {
        // In lanes, or it would have to add one after the other.
        let mut sums = [0.0; 16];
        let (a, b) = (self.all.as_chunks::<16>().0, other.all.as_chunks::<16>().0);
        for (a, b) in a.iter().zip(b) {
            (0..16).for_each(|lane| sums[lane] += a[lane] * b[lane]);
        }
        sums.iter().sum::<f32>() / (self.count * other.count).max(1.0)
    }
}

/// How much two faces are alike, from -1 to 1.
pub fn like(one: &[i8; SIZE], other: &[i8; SIZE]) -> f32 {
    let pairs = one.iter().zip(other);
    let sum: i32 = pairs.map(|(a, b)| i32::from(*a) * i32::from(*b)).sum();
    sum as f32 / (Look::LENGTH * Look::LENGTH)
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct News {
    /// Faces of people who are known.
    pub joined: Vec<(u32, i64)>,
    /// The faces of somebody new.
    pub new: Vec<Vec<u32>>,
    /// The first of two turned out to be the second.
    pub merged: Vec<(i64, i64)>,
}

struct Groups<'a> {
    /// Which group each is in now: first the known people, then the loose faces.
    of: Vec<u32>,
    sums: Vec<Sum>,
    known: &'a [Known],
    /// Who groups aren't, by the place of the person among the known.
    strangers: HashMap<u32, HashSet<u32>>,
    /// The person in a group, if there's one.
    person: Vec<Option<u32>>,
}

impl Groups<'_> {
    fn find(&mut self, mut one: u32) -> u32 {
        while self.of[one as usize] != one {
            let next = self.of[one as usize];
            self.of[one as usize] = self.of[next as usize];
            one = next;
        }
        one
    }

    fn may_join(&self, a: u32, b: u32) -> bool {
        let person = |group: u32| self.person[group as usize];
        let has_name = |group: u32| {
            let person = person(group).map(|person| &self.known[person as usize]);
            person.is_some_and(|person| person.has_name)
        };
        // Only the user knows that two names are the same person's.
        if has_name(a) && has_name(b) {
            return false;
        }
        let is_stranger = |group: u32, to: u32| {
            let not = self.strangers.get(&group);
            not.is_some_and(|not| person(to).is_some_and(|person| not.contains(&person)))
        };
        !is_stranger(a, b) && !is_stranger(b, a)
    }

    /// Joins the groups of two, if they're the same person's.
    fn try_join(&mut self, a: u32, b: u32) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        if a == b || !self.may_join(a, b) {
            return false;
        }
        if self.sums[a as usize].like(&self.sums[b as usize]) < SAME {
            return false;
        }
        // The one with a name stays, or else the one with more photos. Somebody who's
        // ignored doesn't come back as somebody else.
        let weight = |group: u32| {
            let person = self.person[group as usize].map(|person| &self.known[person as usize]);
            let first = person.map(|person| (person.has_name, person.is_ignored));
            (first, self.sums[group as usize].count)
        };
        let (left, gone) = match weight(a) >= weight(b) {
            true => (a, b),
            false => (b, a),
        };
        let sum = std::mem::take(&mut self.sums[gone as usize]);
        self.sums[left as usize].join(&sum);
        self.of[gone as usize] = left;
        if let Some(not) = self.strangers.remove(&gone) {
            self.strangers.entry(left).or_default().extend(not);
        }
        true
    }
}

/// Finds out whose the loose faces are, and who is the same person. `strangers` are
/// faces and who they aren't.
pub fn group(known: &[Known], loose: &[Loose], strangers: &HashSet<(u32, i64)>) -> News {
    let first = known.len() as u32;
    let mut pairs = near(known, loose);
    pairs.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut sums: Vec<Sum> = known.iter().map(|known| known.sum.clone()).collect();
    sums.extend(loose.iter().map(|loose| {
        let mut sum = Sum::default();
        sum.add(&loose.look);
        sum
    }));
    let people: HashMap<i64, u32> = known.iter().map(|known| known.person).zip(0..).collect();
    let mut not: HashMap<u32, HashSet<u32>> = HashMap::new();
    let faces: HashMap<u32, u32> = loose.iter().map(|loose| loose.face).zip(first..).collect();
    for (face, person) in strangers {
        if let (Some(face), Some(person)) = (faces.get(face), people.get(person)) {
            not.entry(*face).or_default().insert(*person);
        }
    }
    for (at, known) in (0..).zip(known).filter(|(_, k)| !k.strangers.is_empty()) {
        let strangers = known.strangers.iter().filter_map(|id| people.get(id));
        not.insert(at, strangers.copied().collect());
    }
    let count = sums.len() as u32;
    let mut groups = Groups {
        of: (0..count).collect(),
        sums,
        known,
        strangers: not,
        person: (0..count).map(|at| (at < first).then_some(at)).collect(),
    };
    for _ in 0..ROUNDS {
        let mut joined = 0;
        for &(_, a, b) in &pairs {
            joined += groups.try_join(a, b) as usize;
        }
        if joined == 0 {
            break;
        }
    }
    let mut news = News::default();
    for (at, person) in (0..).zip(known) {
        let group = groups.find(at);
        if let Some(into) = groups.person[group as usize].filter(|into| *into != at) {
            news.merged
                .push((person.person, known[into as usize].person));
        }
    }
    let mut new: HashMap<u32, Vec<u32>> = HashMap::new();
    for (at, face) in (first..).zip(loose) {
        let group = groups.find(at);
        match groups.person[group as usize] {
            Some(person) => news.joined.push((face.face, known[person as usize].person)),
            None => new.entry(group).or_default().push(face.face),
        }
    }
    news.new = new.into_values().filter(|all| all.len() >= LEAST).collect();
    news.new.sort_unstable();
    news
}

/// Pairs of people and faces that may be the same, by their places, and how much
/// they're alike.
fn near(known: &[Known], loose: &[Loose]) -> Vec<(f32, u32, u32)> {
    let first = known.len() as u32;
    let people = (0..first).into_par_iter().flat_map_iter(|a| {
        let one = &known[a as usize];
        let others = (a + 1..first).filter(move |b| {
            let other = &known[*b as usize];
            !(one.has_name && other.has_name)
        });
        others.filter_map(move |b| {
            let like = one.sum.like(&known[b as usize].sum);
            (like >= SAME).then_some((like, a, b))
        })
    });
    let faces = (0..loose.len()).into_par_iter().flat_map_iter(|at| {
        let one = &loose[at];
        let mut sum = Sum::default();
        sum.add(&one.look);
        let place = first + at as u32;
        let people = (0..).zip(known).filter_map(move |(person, known)| {
            let like = known.sum.like(&sum);
            (like >= SAME).then_some((like, person, place))
        });
        // Those that aren't new have been compared before.
        let others = (0..)
            .zip(loose)
            .filter(move |(other, loose)| match loose.is_new {
                true => *other < at,
                false => true,
            });
        let is_open = one.is_new && one.is_clear;
        let others = others.filter(move |(_, loose)| is_open && loose.is_clear);
        let others = others.filter_map(move |(other, loose)| {
            let like = like(&one.look, &loose.look);
            (like >= SAME).then_some((like, first + other as u32, place))
        });
        people.chain(others)
    });
    people.chain(faces).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Always the same numbers, spread evenly around 0.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> f32 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 40) as f32 / (1u64 << 24) as f32) - 0.5
        }

        fn direction(&mut self) -> [f32; SIZE] {
            let all = std::array::from_fn(|_| self.next());
            scaled(all, 1.0)
        }

        /// A face of somebody. The less alike, the more it looks like nobody.
        fn face(&mut self, person: &[f32; SIZE], alike: f32) -> [i8; SIZE] {
            let other = self.direction();
            let far = (1.0 - alike * alike).sqrt();
            let mix = std::array::from_fn(|i| person[i] * alike + other[i] * far);
            scaled(mix, Look::LENGTH).map(|n| n.round() as i8)
        }
    }

    fn scaled(all: [f32; SIZE], length: f32) -> [f32; SIZE] {
        let now = all.iter().map(|n| n * n).sum::<f32>().sqrt();
        all.map(|n| n / now * length)
    }

    fn loose(face: u32, look: [i8; SIZE]) -> Loose {
        Loose {
            face,
            look,
            is_new: true,
            is_clear: true,
        }
    }

    fn known(person: i64, has_name: bool, looks: &[[i8; SIZE]]) -> Known {
        let mut sum = Sum::default();
        looks.iter().for_each(|look| sum.add(look));
        Known {
            person,
            has_name,
            is_ignored: false,
            strangers: HashSet::new(),
            sum,
        }
    }

    #[test]
    fn faces_of_the_same_person_find_each_other() {
        let mut random = Random(7);
        let people: Vec<_> = (0..40).map(|_| random.direction()).collect();
        let mut faces = Vec::new();
        for of in 0..10 {
            // Not everybody is there equally often.
            for (at, person) in people.iter().enumerate().filter(|(at, _)| at % 10 >= of) {
                faces.push((at, random.face(person, 0.8)));
            }
        }
        let all: Vec<Loose> = (0..)
            .zip(&faces)
            .map(|(at, face)| loose(at, face.1))
            .collect();
        let news = group(&[], &all, &HashSet::new());
        // Those who are there once or twice stay nobody.
        assert_eq!(news.new.len(), 40 - 8);
        for group in &news.new {
            let who = |face: &u32| faces[*face as usize].0;
            assert!(group.iter().all(|face| who(face) == who(&group[0])));
            assert_eq!(group.len(), who(&group[0]) % 10 + 1);
        }
        assert_eq!((news.joined.len(), news.merged.len()), (0, 0));
        assert_eq!(group(&[], &[], &HashSet::new()), News::default());
    }

    #[test]
    fn one_face_between_two_people_does_not_join_them() {
        let mut random = Random(3);
        let (ada, bob) = (random.direction(), random.direction());
        let both = scaled(std::array::from_fn(|i| ada[i] + bob[i]), 1.0);
        let mut all: Vec<Loose> = (0..5).map(|at| loose(at, random.face(&ada, 0.9))).collect();
        all.extend((5..10).map(|at| loose(at, random.face(&bob, 0.9))));
        all.push(loose(10, random.face(&both, 0.98)));
        let news = group(&[], &all, &HashSet::new());
        let sizes: Vec<usize> = news.new.iter().map(Vec::len).collect();
        assert!(sizes == [6, 5] || sizes == [5, 6], "{sizes:?}");
    }

    #[test]
    fn new_faces_join_who_is_known() {
        let mut random = Random(11);
        let (ada, bob, eve) = (random.direction(), random.direction(), random.direction());
        let mut of = |who, count: u32| -> Vec<[i8; SIZE]> {
            (0..count).map(|_| random.face(who, 0.85)).collect()
        };
        let own = [known(1, true, &of(&ada, 5)), known(2, false, &of(&bob, 5))];
        let looks = [of(&ada, 1), of(&bob, 2), of(&eve, 3)].concat();
        let mut all: Vec<Loose> = (0..).zip(looks).map(|(at, look)| loose(at, look)).collect();
        // One that's vague only joins somebody, and those that aren't new have met.
        all[1].is_clear = false;
        let news = group(&own, &all, &HashSet::new());
        assert_eq!(news.joined, [(0, 1), (1, 2), (2, 2)]);
        assert_eq!(news.new, [[3, 4, 5]]);
        all[3..].iter_mut().for_each(|face| face.is_new = false);
        assert!(group(&own, &all, &HashSet::new()).new.is_empty());
        all[3..]
            .iter_mut()
            .for_each(|face| (face.is_new, face.is_clear) = (true, false));
        assert!(group(&own, &all, &HashSet::new()).new.is_empty());

        // The user has said who the first one isn't.
        let news = group(&own, &all, &[(0, 1)].into());
        assert_eq!(news.joined, [(1, 2), (2, 2)]);
    }

    #[test]
    fn people_only_merge_if_at_most_one_has_a_name() {
        let mut random = Random(5);
        let ada = random.direction();
        let mut of = |count: u32| -> Vec<[i8; SIZE]> {
            (0..count).map(|_| random.face(&ada, 0.85)).collect()
        };
        let mut own = |names: [bool; 2]| [known(1, names[0], &of(3)), known(2, names[1], &of(6))];
        let find = |own: &[Known]| group(own, &[], &HashSet::new()).merged;
        let mut merged = |names: [bool; 2]| find(&own(names));
        assert_eq!(merged([true, false]), [(2, 1)]);
        assert_eq!(merged([false, true]), [(1, 2)]);
        assert_eq!(merged([false, false]), [(1, 2)]);
        assert_eq!(merged([true, true]), []);

        // Who's ignored stays that, unless it's somebody with a name.
        let mut ignored = own([false, false]);
        ignored[0].is_ignored = true;
        assert_eq!(find(&ignored), [(2, 1)]);
        ignored[1].has_name = true;
        assert_eq!(find(&ignored), [(1, 2)]);
        // The user has said that they aren't the same.
        ignored[1].strangers.insert(1);
        assert_eq!(find(&ignored), []);
        (ignored[0].strangers, ignored[1].strangers) = ([2].into(), [].into());
        assert_eq!(find(&ignored), []);
    }

    #[test]
    fn sums_say_how_alike_everyone_is_on_average() {
        let mut random = Random(23);
        let person = random.direction();
        let looks: Vec<_> = (0..7).map(|_| random.face(&person, 0.7)).collect();
        let (one, other) = looks.split_at(3);
        let pairs = one.iter().flat_map(|a| other.iter().map(|b| like(a, b)));
        let average = pairs.sum::<f32>() / 12.0;
        let sums = known(1, false, one).sum.like(&known(2, false, other).sum);
        assert!((sums - average).abs() < 0.001, "{sums} and {average}");
        assert!((like(&looks[0], &looks[0]) - 1.0).abs() < 0.01);
    }
}
