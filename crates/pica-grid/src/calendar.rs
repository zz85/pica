//! How time is divided on the timeline: into equal parts, such as hours, or into
//! those of the calendar, such as months.

use pica_library::dates::{self, MONTHS};

const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
/// 1970 started on a Thursday.
const FIRST_MONDAY: i64 = 4 * DAY;
const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// How long one part is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// In milliseconds.
    Time(i64),
    Months(i32),
}

/// From fine to coarse. None is much more than twice as long as the one before, so
/// zooming never changes much at once.
pub const STEPS: [Step; 31] = [
    Step::Time(SECOND),
    Step::Time(2 * SECOND),
    Step::Time(5 * SECOND),
    Step::Time(10 * SECOND),
    Step::Time(20 * SECOND),
    Step::Time(30 * SECOND),
    Step::Time(MINUTE),
    Step::Time(2 * MINUTE),
    Step::Time(5 * MINUTE),
    Step::Time(10 * MINUTE),
    Step::Time(20 * MINUTE),
    Step::Time(30 * MINUTE),
    Step::Time(HOUR),
    Step::Time(2 * HOUR),
    Step::Time(3 * HOUR),
    Step::Time(6 * HOUR),
    Step::Time(12 * HOUR),
    Step::Time(DAY),
    Step::Time(2 * DAY),
    Step::Time(4 * DAY),
    Step::Time(WEEK),
    Step::Time(2 * WEEK),
    Step::Months(1),
    Step::Months(2),
    Step::Months(3),
    Step::Months(6),
    Step::Months(12),
    Step::Months(24),
    Step::Months(60),
    Step::Months(120),
    Step::Months(240),
];

impl Step {
    /// The part that a moment is in: when it starts, and when the next one does.
    pub fn around(self, at: i64) -> (i64, i64) {
        match self {
            Self::Time(length) => {
                let shift = if length % WEEK == 0 { FIRST_MONDAY } else { 0 };
                let start = (at - shift).div_euclid(length) * length + shift;
                (start, start + length)
            }
            Self::Months(count) => {
                let month = dates::month_of(dates::day(at));
                let first = month.div_euclid(count) * count;
                (dates::month_start(first), dates::month_start(first + count))
            }
        }
    }

    /// How long the shortest part is, in milliseconds.
    pub fn shortest(self) -> i64 {
        match self {
            Self::Time(length) => length,
            Self::Months(1) => 28 * DAY,
            Self::Months(2) => 59 * DAY,
            Self::Months(3) => 90 * DAY,
            Self::Months(6) => 181 * DAY,
            Self::Months(count) => count as i64 / 12 * 365 * DAY,
        }
    }

    /// What to call the part that starts then. What it's in goes without saying.
    pub fn name(self, start: i64, roomy: bool) -> String {
        let day = dates::day(start);
        let (year, month, date) = dates::civil(day);
        let end = dates::civil(dates::day(self.around(start).1 - 1));
        let short = |month: i8| &MONTHS[month as usize - 1][..3];
        match self {
            Self::Time(length) if length < DAY => time(start, length < MINUTE),
            Self::Time(DAY) if roomy => {
                let weekday = (start - FIRST_MONDAY).div_euclid(DAY).rem_euclid(7);
                format!("{} {date}", WEEKDAYS[weekday as usize])
            }
            Self::Time(DAY) => date.to_string(),
            Self::Time(_) => format!("{date}–{}", end.2),
            Self::Months(1) if roomy => MONTHS[month as usize - 1].into(),
            Self::Months(1) => short(month).into(),
            Self::Months(2..12) => format!("{}–{}", short(month), short(end.1)),
            Self::Months(12) => year.to_string(),
            Self::Months(_) => format!("{year}–{:02}", end.0.rem_euclid(100)),
        }
    }

    /// What that is: the day of an hour, or the year of a month.
    pub fn within(self) -> Option<Self> {
        match self {
            Self::Time(length) if length < DAY => Some(Self::Time(DAY)),
            Self::Time(_) => Some(Self::Months(1)),
            Self::Months(count) if count < 12 => Some(Self::Months(12)),
            Self::Months(_) => None,
        }
    }

    /// The name of a day, a month or a year by itself.
    pub fn title(self, start: i64) -> String {
        let (year, month, _) = dates::civil(dates::day(start));
        match self {
            Self::Time(_) => {
                let month = MONTHS[month as usize - 1];
                format!("{} {month} {year}", self.name(start, true))
            }
            Self::Months(1) => format!("{} {year}", MONTHS[month as usize - 1]),
            Self::Months(_) => self.name(start, true),
        }
    }
}

/// By the clock on the wall.
fn time(at: i64, exact: bool) -> String {
    let seconds = at.rem_euclid(DAY) / SECOND;
    let (hour, minute) = (seconds / 3600, seconds / 60 % 60);
    match exact {
        true => format!("{hour}:{minute:02}:{:02}", seconds % 60),
        false => format!("{hour}:{minute:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        dates::from_exif(text, None).unwrap()
    }

    #[test]
    fn every_moment_is_in_one_part_of_each_step() {
        for from in ["1969-12-31 23:59:59", "2024-02-29 12:34:56"] {
            for (i, step) in STEPS.into_iter().enumerate() {
                let (mut start, mut end) = step.around(at(from));
                assert!((start..end).contains(&at(from)), "{step:?}");
                for _ in 0..40 {
                    assert!(end - start >= step.shortest(), "{step:?}");
                    assert_eq!(step.around(end - 1), (start, end));
                    let next = step.around(end);
                    assert_eq!(next.0, end, "{step:?} leaves something out");
                    (start, end) = next;
                }
                if let Some(next) = STEPS.get(i + 1) {
                    let more = next.shortest() as f64 / step.shortest() as f64;
                    assert!((1.4..2.6).contains(&more), "{step:?} to {next:?}: {more}");
                }
            }
        }
    }

    #[test]
    fn parts_have_names() {
        let name = |step: Step, text: &str| {
            let (start, _) = step.around(at(text));
            let names = [step.name(start, false), step.name(start, true)];
            let above = step.within().map(|above| above.title(start));
            (names.join(", "), above.unwrap_or_default())
        };
        let march = "2024-03-14 18:32:07";
        for (step, names, above) in [
            (Step::Time(5000), "18:32:05, 18:32:05", "Thu 14 March 2024"),
            (Step::Time(6 * HOUR), "18:00, 18:00", "Thu 14 March 2024"),
            (Step::Time(DAY), "14, Thu 14", "March 2024"),
            (Step::Time(WEEK), "11–17, 11–17", "March 2024"),
            (Step::Months(1), "Mar, March", "2024"),
            (Step::Months(3), "Jan–Mar, Jan–Mar", "2024"),
            (Step::Months(12), "2024, 2024", ""),
            (Step::Months(60), "2020–24, 2020–24", ""),
        ] {
            assert_eq!(name(step, march), (names.into(), above.into()));
        }
    }
}
