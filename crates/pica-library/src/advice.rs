//! What Pica would pick of some photos, and what it would reject.
//!
//! That's all it does: say so. The user can have only those on screen, in any view,
//! and it's up to them to pick or reject any.

use crate::{
    glance::Glance,
    ideas::{self, Chosen},
    library::Shared,
    marks::{Auto, Filter},
    photo_set::PhotoSet,
    review::{Fault, Review, Scope, Search, Shot},
    view::{Show, Wish},
    why::Verdict,
};
use anyhow::Result;
use std::{cmp::Reverse, collections::HashMap, sync::Arc};

/// What to do with the photos of a scope, as far as Pica can tell.
#[derive(Clone, Debug, Default)]
pub struct Advice {
    pub scope: Scope,
    /// The best, with some of every part of the time.
    pub best: PhotoSet,
    /// One of each thing.
    pub each: PhotoSet,
    /// What could go.
    pub rejects: PhotoSet,
    /// Everything about those.
    pub review: Review,
    /// Of those above that Pica has looked at, how many photos there are of the same
    /// thing.
    alike: HashMap<u32, u32>,
    /// How many could be picked, and how many of these nobody has looked at yet.
    pub photos: u32,
    pub unseen: u32,
}

impl Advice {
    /// Whether a photo is one of these. What the user has decided is for [`Filter`]
    /// to know.
    pub fn is(&self, auto: Auto, photo: u32) -> bool {
        match auto {
            Auto::Best => self.best.contains(photo),
            Auto::Each => self.each.contains(photo),
            Auto::Rejects => self.rejects.contains(photo),
        }
    }

    /// Whether there's a reason to pick a photo, which is how many it's the best of.
    /// That's 1 if it's one of the best of all.
    pub fn pick(&self, photo: u32) -> Option<u32> {
        let alike = *self.alike.get(&photo)?;
        // Without having seen most of them, there's no telling which are best.
        let is_known = self.unseen * 2 <= self.photos;
        (alike > 1 || is_known && self.best.contains(photo)).then_some(alike)
    }

    /// Why a photo could go.
    pub fn reject(&self, photo: u32) -> Option<(Fault, &Verdict)> {
        if !self.rejects.contains(photo) {
            return None;
        }
        let faulty = self
            .review
            .faulty
            .iter()
            .filter(|own| is_about_all(own.fault));
        let mut faulty = faulty.filter(|own| own.is_suggested(photo));
        let faulty = faulty.next()?;
        Some((faulty.fault, faulty.verdict(photo)?))
    }

    /// The same if these photos have to stay.
    pub fn without(&self, photos: &[u32]) -> Self {
        let mut left = self.clone();
        for faulty in &mut left.review.faulty {
            *faulty = Arc::new(faulty.without(photos));
        }
        left.rejects = rejects(&left.review);
        left
    }
}

/// Whether a fault speaks against the photo. An extra copy only does against a file.
fn is_about_all(fault: Fault) -> bool {
    fault != Fault::Copied
}

fn rejects(review: &Review) -> PhotoSet {
    let faulty = review.faulty.iter().filter(|own| is_about_all(own.fault));
    let photos = faulty.flat_map(|own| own.could_go.iter());
    photos.map(|own| own.0).collect()
}

/// Puts together what to do with some photos, given in any order.
fn advise(mut shots: Vec<Shot>, review: Review, scope: Scope) -> Advice {
    shots.sort_by_key(|shot| Reverse((shot.taken, shot.photo)));
    let rejects = rejects(&review);
    let mut good = ideas::good(&shots);
    let Chosen { best, each, alike } = ideas::picks(&good, &rejects);
    good.retain(|shot| !rejects.contains(shot.photo));
    let seen: HashMap<u32, &Glance> = good
        .iter()
        .filter_map(|shot| Some((shot.photo, shot.glance.as_ref()?)))
        .collect();
    let alike = each.iter().copied().zip(alike);
    Advice {
        scope,
        alike: alike.filter(|own| seen.contains_key(&own.0)).collect(),
        photos: good.len() as u32,
        unseen: ideas::unseen(&good),
        best: best.into_iter().collect(),
        each: each.into_iter().collect(),
        rejects,
        review,
    }
}

impl Scope {
    /// What the user has in front of them if it isn't filtered by what anybody thinks
    /// of it.
    pub(crate) fn of(wish: &Wish) -> Self {
        Self {
            source: wish.source,
            part: wish.part.clone(),
            show: match wish.show {
                Show::Event(_) => wish.show,
                _ => Show::Photos,
            },
            filter: Filter {
                flag: None,
                auto: None,
                ..wish.filter
            },
        }
    }
}

impl Shared {
    /// Finds out what to do with the photos of a scope, and begins to look at them, as
    /// far as the search goes.
    pub(crate) fn advise(&self, scope: &Scope, search: Search) -> Result<Advice> {
        let (shots, review) = self.look_through(scope, search)?;
        Ok(advise(shots, review, scope.clone()))
    }

    /// The latest advice about what the user wants to see. If there's none, that's
    /// what is known by now.
    pub(crate) fn advice(&self, wish: &Wish) -> Result<Arc<Advice>> {
        let scope = Scope::of(wish);
        let known = self.advice.lock().unwrap().clone();
        if let Some(known) = known.filter(|known| known.scope == scope) {
            return Ok(known);
        }
        let advice = Arc::new(self.advise(&scope, Search::Known)?);
        *self.advice.lock().unwrap() = Some(advice.clone());
        Ok(advice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        glance::Print,
        marks::{Flag, Mark},
        review,
    };

    const MINUTE: i64 = 60_000;

    /// Two shots each of six things, an hour apart. The second is better.
    fn shots() -> Vec<Shot> {
        let shot = |photo: u32| {
            let bits = if (photo / 2).is_multiple_of(2) {
                0
            } else {
                u64::MAX
            };
            Shot {
                photo,
                taken: 1_700_000_000_000
                    + i64::from(photo / 2) * 60 * MINUTE
                    + i64::from(photo % 2),
                places: 1,
                pixels: (6000, 4000),
                stack: Some(photo / 2),
                has_thumb: true,
                glance: Some(Glance {
                    beauty: (photo % 2) as f32 / 2.0,
                    is_note: false,
                    faces: None,
                    sharp: 2.0,
                    light: (0.1, 0.9),
                    print: Print([bits; 4]),
                    hash: 0,
                }),
                ..Shot::default()
            }
        };
        (0..12).map(shot).collect()
    }

    fn advice(shots: Vec<Shot>) -> Advice {
        let [doubles, similar, blurry, notes] = review::review(&shots, &[]);
        let copied = crate::Faulty {
            could_go: vec![(7, 1)],
            ..Default::default()
        };
        let review = Review {
            faulty: [copied, doubles, similar, blurry, notes].map(Arc::new),
            ..Review::default()
        };
        advise(shots, review, Scope::default())
    }

    #[test]
    fn a_photo_is_to_be_picked_or_rejected_but_never_both() {
        let mut all = shots();
        all[3].mark = Mark::default().with_flag(Flag::Reject);
        all[4].mark = Mark::default().with_stars(3);
        all[9].glance = None;
        all[11].glance.as_mut().unwrap().sharp = 0.01;
        all[10].glance.as_mut().unwrap().sharp = 0.01;
        let advice = advice(all);
        let photos = |auto| -> Vec<u32> { (0..12).filter(|p| advice.is(auto, *p)).collect() };
        // The one with stars beats the better one. Where nobody has looked at one, both
        // stay, but one is enough.
        assert_eq!(photos(Auto::Rejects), [0, 5, 6, 10, 11]);
        assert_eq!(photos(Auto::Each), [1, 2, 4, 7, 9]);
        assert_eq!(photos(Auto::Best), [1, 2, 4, 7, 9]);
        assert_eq!((advice.photos, advice.unseen), (6, 1));
        // Why, if Pica has seen it.
        assert_eq!(advice.pick(9), None);
        assert_eq!((advice.pick(1), advice.pick(2)), (Some(2), Some(1)));
        assert_eq!(advice.pick(0), None);
        assert_eq!(advice.reject(0).unwrap().0, Fault::Similar);
        assert_eq!(advice.reject(11).unwrap().0, Fault::Blurry);
        // There's another copy of it, which isn't about what it looks like.
        assert!(advice.reject(7).is_none() && advice.reject(1).is_none());
    }

    #[test]
    fn what_has_to_stay_is_not_rejected_any_more() {
        let advice = advice(shots());
        assert!(
            [0, 2, 4, 6, 8, 10]
                .iter()
                .all(|p| advice.reject(*p).is_some())
        );
        let left = advice.without(&[2, 8]);
        assert!(left.rejects.iter().eq([0, 4, 6, 10]));
        assert!(left.reject(2).is_none() && left.reject(4).is_some());
        assert_eq!(left.best, advice.best);
    }
}
