//! On this day: what was taken on the same date in the years before.

use crate::{
    Part, dates,
    library::Shared,
    view::{EVERYTHING, Wish},
};
use anyhow::Result;
use std::collections::HashSet;

/// No photo is older than that.
const YEARS: i16 = 200;
/// Cameras and services that don't know a date say it's this one.
const NO_DATE: i32 = 0;

/// What there is to look back at on a day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookBack {
    /// Counted from 1970.
    pub day: i32,
    pub photos: u32,
    /// The closest days before and after that have something, too.
    pub before: Option<i32>,
    pub after: Option<i32>,
}

/// The same date in the years before a day, oldest first.
pub(crate) fn same_days(day: i32) -> Vec<i32> {
    let (year, month, date) = dates::civil(day);
    let on = |year, month, date| dates::from_civil(year, month, date);
    let mut days = Vec::new();
    for year_before in year - YEARS..year {
        days.extend(on(year_before, month, date));
        // That day doesn't come every year.
        if (month, date) == (2, 28) && on(year, 2, 29).is_none() {
            days.extend(on(year_before, 2, 29));
        }
    }
    days.retain(|day| *day != NO_DATE);
    days
}

/// Finds the closest days with something to look back at, given all days on which
/// photos were taken.
fn beside(day: i32, taken: &HashSet<i32>) -> (Option<i32>, Option<i32>) {
    let has_some = |day: &i32| same_days(*day).iter().any(|day| taken.contains(day));
    let before = (1..365).map(|by| day - by).find(has_some);
    let after = (1..365).map(|by| day + by).find(has_some);
    (before, after)
}

impl Shared {
    /// The photos that were taken on the same date in the years before a day.
    pub(crate) fn on_day(&self, wish: &Wish, day: i32) -> Result<Vec<u32>> {
        let all = self.shown_in(wish.source)?;
        let days = same_days(day);
        let columns = self.columns.read().unwrap();
        let is_same = |taken: i64| days.binary_search(&dates::day(taken)).is_ok();
        let photos = (0..).zip(&columns.taken);
        let photos = photos.filter(|(photo, taken)| is_same(**taken) && all.contains(*photo));
        let photos: Vec<u32> = photos.map(|(photo, _)| photo).collect();
        drop(columns);
        // The day when something was downloaded is none to look back at.
        self.reader.lock().unwrap().dated(photos)
    }

    pub(crate) fn look_back(&self, day: i32) -> Result<LookBack> {
        let wish = Wish {
            source: Some(EVERYTHING),
            part: Part::OnDay(day),
            ..Wish::default()
        };
        let photos = self.view_photos(&wish)?.all;
        let taken: HashSet<i32> = {
            let columns = self.columns.read().unwrap();
            let shown = columns.shown.iter().zip(&columns.taken);
            let taken = shown.filter(|(is_shown, _)| **is_shown);
            taken.map(|(_, taken)| dates::day(*taken)).collect()
        };
        let (before, after) = beside(day, &taken);
        Ok(LookBack {
            day,
            photos,
            before,
            after,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(year: i16, month: i8, date: i8) -> i32 {
        dates::from_civil(year, month, date).unwrap()
    }

    #[test]
    fn the_same_day_comes_every_year() {
        let days = same_days(on(2026, 3, 4));
        assert_eq!(days.len(), YEARS as usize);
        assert!(days.is_sorted());
        assert_eq!(days.last(), Some(&on(2025, 3, 4)));
        assert!(days.contains(&on(1969, 3, 4)) && !days.contains(&on(2026, 3, 4)));
        // What has no date isn't from the first of January.
        let new_year = same_days(on(2026, 1, 1));
        assert!(new_year.contains(&on(1971, 1, 1)) && !new_year.contains(&on(1970, 1, 1)));
    }

    #[test]
    fn leap_days_have_a_day_every_year() {
        let leap = on(2024, 2, 29);
        assert!(same_days(on(2028, 2, 29)).contains(&leap));
        assert!(same_days(on(2026, 2, 28)).contains(&leap));
        // But only one.
        assert!(!same_days(on(2028, 2, 28)).contains(&leap));
        assert!(!same_days(on(2026, 3, 1)).contains(&leap));
        assert!(same_days(on(2026, 2, 28)).is_sorted());
    }

    #[test]
    fn the_closest_days_with_something_are_found() {
        let taken = HashSet::from([on(2020, 12, 30), on(2022, 1, 4), on(2026, 12, 31)]);
        let day = on(2027, 1, 1);
        // What was taken yesterday is nothing to look back at yet.
        assert_eq!(
            beside(day, &taken),
            (Some(on(2026, 12, 30)), Some(on(2027, 1, 4)))
        );
        assert_eq!(
            beside(on(2026, 12, 30), &taken),
            (Some(on(2026, 1, 4)), Some(on(2027, 1, 4)))
        );
        assert_eq!(beside(day, &HashSet::new()), (None, None));
    }
}
