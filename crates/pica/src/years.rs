//! The strip of years beside the grid, for getting anywhere in one move.

use pica_library::{Month, View};

pub const WIDTH: f32 = 52.0;
/// Room above and below, so the ends are easy to hit.
const MARGIN: f32 = 14.0;
/// The least distance between two years that are both named.
const SPACING: f32 = 18.0;

/// How far down the strip a position in the list is.
pub fn place(position: u32, count: u32, height: f32) -> f32 {
    let part = position as f64 / count.saturating_sub(1).max(1) as f64;
    MARGIN + (part * (height - 2.0 * MARGIN).max(0.0) as f64) as f32
}

/// The position in the list at a place on the strip.
pub fn position(y: f32, count: u32, height: f32) -> u32 {
    let part = (y - MARGIN) as f64 / (height - 2.0 * MARGIN).max(1.0) as f64;
    (part.clamp(0.0, 1.0) * count.saturating_sub(1) as f64).round() as u32
}

/// The years to name, and where. Leaves out those without room.
pub fn years(view: &View, height: f32) -> Vec<(f32, i16)> {
    let count = view.photos.len() as u32;
    let mut years: Vec<(f32, i16)> = Vec::new();
    let mut last = None;
    for month in &view.months {
        if last.replace(month.year) == Some(month.year) {
            continue;
        }
        let y = place(month.first, count, height);
        if years.last().is_none_or(|(before, _)| y - before >= SPACING) {
            years.push((y, month.year));
        }
    }
    years
}

pub fn month_of(view: &View, position: u32) -> Option<Month> {
    let after = view.months.partition_point(|m| m.first <= position);
    view.months.get(after.checked_sub(1)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_place_leads_back_to_its_position() {
        for count in [1, 2, 700, 62_883] {
            for position_before in [0, 1, count / 3, count - 1] {
                let position_before = position_before.min(count - 1);
                let y = place(position_before, count, 900.0);
                assert!((MARGIN..=900.0 - MARGIN).contains(&y));
                let after = position(y, count, 900.0);
                assert!(
                    after.abs_diff(position_before) <= 1,
                    "{position_before} became {after}"
                );
            }
        }
        assert_eq!(
            (position(-50.0, 100, 900.0), position(5000.0, 100, 900.0)),
            (0, 99)
        );
        assert_eq!((position(10.0, 0, 900.0), place(0, 0, 0.0)), (0, MARGIN));
    }

    #[test]
    fn years_never_overlap() {
        // Lots of photos in some years and one in others.
        let mut months = Vec::new();
        let mut count = 0;
        for year in (1990..2027).rev() {
            let month = 1;
            months.push(Month {
                year,
                month,
                first: count,
            });
            count += if year % 5 == 0 { 300 } else { 1 };
        }
        let view = View {
            photos: (0..count).collect(),
            months,
            ..View::default()
        };
        let years = years(&view, 800.0);
        assert_eq!(years[0].1, 2026);
        assert!(years.len() > 5 && years.windows(2).all(|w| w[1].0 - w[0].0 >= SPACING));
        assert!(years.windows(2).all(|w| w[0].1 > w[1].1));
        assert_eq!(month_of(&view, 0).unwrap().year, 2026);
        let last = month_of(&view, view.photos.len() as u32 - 1).unwrap();
        assert_eq!((last.year, last.month), (1990, 1));
        assert!(month_of(&View::default(), 0).is_none());
    }
}
