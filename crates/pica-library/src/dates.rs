//! When a photo was taken, as the clock on the wall showed it.
//!
//! Dates are kept in local time at the place of the photo, so an evening
//! abroad stays an evening, and days never run backwards in the timeline.

use jiff::{Timestamp, civil::DateTime, tz::TimeZone};
use std::time::SystemTime;

/// Where a date came from, best first. Stored in the catalog as a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Camera = 1,
    FileName = 2,
    /// Only says when the file was last changed, which may be a download.
    FileTime = 3,
}

const DAY: i64 = 86_400_000;

pub const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Milliseconds since 1970, ignoring time zones.
pub fn millis(date: DateTime) -> i64 {
    let zoned = date
        .to_zoned_datetime(TimeZone::UTC)
        .expect("in range for UTC");
    zoned.timestamp().as_millisecond()
}

pub fn day(millis: i64) -> i32 {
    millis.div_euclid(DAY) as i32
}

/// Today, by the clock on the wall here.
pub fn today() -> i32 {
    day(from_file_time(SystemTime::now()))
}

/// The number of a day, if there is one like that.
pub fn from_civil(year: i16, month: i8, date: i8) -> Option<i32> {
    let date = jiff::civil::Date::new(year, month, date).ok()?;
    Some(day(millis(date.at(0, 0, 0, 0))))
}

/// Year, month and day of a number of days since 1970.
pub fn civil(day: i32) -> (i16, i8, i8) {
    let at = Timestamp::from_millisecond(day as i64 * DAY).unwrap_or_default();
    let date = at.to_zoned_datetime(TimeZone::UTC).date();
    (date.year(), date.month(), date.day())
}

/// When a month starts, given how many there were since the year 0.
pub fn month_start(month: i32) -> i64 {
    let year = month.div_euclid(12).clamp(-9999, 9999) as i16;
    let first = jiff::civil::date(year, month.rem_euclid(12) as i8 + 1, 1);
    millis(first.at(0, 0, 0, 0))
}

/// The month that a day is in, counted like that.
pub fn month_of(day: i32) -> i32 {
    let (year, month, _) = civil(day);
    year as i32 * 12 + month as i32 - 1
}

pub fn from_file_time(time: SystemTime) -> i64 {
    let at = Timestamp::try_from(time).unwrap_or_default();
    millis(at.to_zoned_datetime(TimeZone::system()).datetime())
}

/// Reads EXIF's "2026:11:14 10:21:59". Cameras without a clock write zeros.
pub fn from_exif(text: &str, fraction: Option<&str>) -> Option<i64> {
    let (at, _) = find(text)?;
    // The fraction is a decimal, so "5" is 500 ms and "123456" is 123 ms.
    let digits: String = fraction.unwrap_or("").trim().chars().take(3).collect();
    let extra = format!("{digits:0<3}").parse().unwrap_or(0);
    Some(at - at.rem_euclid(1000) + extra)
}

/// A moment, in milliseconds since 1970 in the world's time, as the clock here showed it.
pub fn local(millis_utc: i64) -> Option<i64> {
    let at = Timestamp::from_millisecond(millis_utc).ok()?;
    Some(millis(at.to_zoned_datetime(TimeZone::system()).datetime()))
}

/// Reads "2026-11-14T10:21:59+0900", as it's in videos: the time there, and how many
/// minutes that is ahead of the world's.
pub fn from_iso(text: &str) -> Option<(i64, Option<i32>)> {
    let (at, end) = find(text)?;
    let rest = text[end..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let minutes = match rest.len() {
        // Without the colon.
        5 => zone(&format!("{}:{}", &rest[..3], &rest[3..])),
        _ => zone(rest),
    };
    match minutes {
        // Nobody says where that was, so it's told in the time of this place.
        Some(0) if rest.starts_with('Z') => Some((local(at)?, None)),
        minutes => Some((at, minutes)),
    }
}

/// Reads "+09:00" as minutes.
pub fn zone(text: &str) -> Option<i32> {
    let text = text.trim();
    let sign = match text.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        b'Z' => return Some(0),
        _ => return None,
    };
    let (hours, minutes) = text[1..].split_once(':')?;
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

/// Finds a date in a file name, such as `2026-11-14_10-21-59_760.heic` from
/// Amazon Photos, `IMG_20230101_120000.jpg` or `Screenshot 2026-12-28 at 10.23.45`.
pub fn from_name(name: &str) -> Option<i64> {
    find(name).map(|(at, _)| at)
}

/// The first date in a text, and how many bytes in it ends.
fn find(text: &str) -> Option<(i64, usize)> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let fresh = start == 0 || !bytes[start - 1].is_ascii_digit();
        fresh.then(|| parse(bytes, start)).flatten()
    })
}

fn parse(text: &[u8], start: usize) -> Option<(i64, usize)> {
    let number = |at: usize, digits: usize| -> Option<i16> {
        let part = text.get(at..at + digits)?;
        let all = part.iter().all(u8::is_ascii_digit);
        all.then(|| part.iter().fold(0, |n, d| n * 10 + (d - b'0') as i16))
    };
    let separator = |at: usize, allowed: &[u8]| {
        let found = text.get(at).is_some_and(|c| allowed.contains(c));
        at + found as usize
    };
    let year = number(start, 4)?;
    let month_at = separator(start + 4, b"-_:. ");
    let day_at = separator(month_at + 2, b"-_:. ");
    let (month, day) = (number(month_at, 2)?, number(day_at, 2)?);
    let mut end = day_at + 2;

    let mut time = (0, 0, 0, 0);
    let mut at = end;
    if text[end..].starts_with(b" at ") {
        at += 4;
    } else {
        at = separator(at, b"-_T .:");
    }
    let minute_at = separator(at + 2, b"-_:.");
    let second_at = separator(minute_at + 2, b"-_:.");
    if let (Some(hour), Some(minute), Some(second)) =
        (number(at, 2), number(minute_at, 2), number(second_at, 2))
    {
        end = second_at + 2;
        let fraction_at = separator(end, b"_.");
        let fraction = number(fraction_at, 3).filter(|_| number(fraction_at, 4).is_none());
        if fraction.is_some() {
            end = fraction_at + 3;
        }
        time = (hour, minute, second, fraction.unwrap_or(0));
    }
    if !(1900..2100).contains(&year) || text.get(end).is_some_and(u8::is_ascii_digit) {
        return None;
    }
    let (hour, minute, second, fraction) = time;
    let date = DateTime::new(
        year,
        month as i8,
        day as i8,
        i8::try_from(hour).ok()?,
        i8::try_from(minute).ok()?,
        i8::try_from(second).ok()?.min(59),
        fraction as i32 * 1_000_000,
    );
    Some((millis(date.ok()?), end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> i64 {
        millis(text.parse().unwrap())
    }

    #[test]
    fn months_are_counted() {
        for (first, month) in [
            ("2024-03-01T00:00:00", 2024 * 12 + 2),
            ("1969-12-01T00:00:00", 1970 * 12 - 1),
            ("2000-01-01T00:00:00", 2000 * 12),
        ] {
            assert_eq!(month_start(month), at(first));
            assert_eq!(month_of(day(at(first))), month);
            assert_eq!(month_of(day(at(first) - 1)), month - 1);
        }
    }

    #[test]
    fn videos_say_when_it_was_there() {
        let there = at("2026-11-14T10:21:59");
        for (text, zone) in [
            ("2026-11-14T10:21:59+0900", Some(540)),
            ("2026-11-14T10:21:59-03:30", Some(-210)),
            ("2026-11-14T10:21:59", None),
        ] {
            assert_eq!(from_iso(text), Some((there, zone)), "{text}");
        }
        let (here, zone) = from_iso("2026-11-14T10:21:59.000000Z").unwrap();
        assert_eq!((Some(here), zone), (local(there), None));
        assert!((here - there).abs() <= 14 * 3_600_000);
        assert_eq!(from_iso("yesterday"), None);
    }

    #[test]
    fn dates_are_found_in_file_names() {
        for (name, want) in [
            ("2026-11-14_10-21-59_760.heic", "2026-11-14T10:21:59.760"),
            (
                "2026-09-26_21-22-09_000 (2026-09-27T21_09_42.176).jpg",
                "2026-09-26T21:22:09",
            ),
            ("IMG_20230101_120000.jpg", "2023-01-01T12:00:00"),
            ("PXL_20230101_120000123.jpg", "2023-01-01T12:00:00.123"),
            (
                "Screenshot 2026-12-28 at 10.23.45.png",
                "2026-12-28T10:23:45",
            ),
            ("IMG-20190704-WA0012.jpg", "2019-07-04T00:00:00"),
            ("1999.12.31 party.jpg", "1999-12-31T00:00:00"),
        ] {
            assert_eq!(from_name(name), Some(at(want)), "{name}");
        }
        for name in [
            "IMG_1234.HEIC",
            "DSC20231.jpg",
            "2026-13-01.jpg",
            "20260230.jpg",
            "12345678901234.jpg",
            "3024x4032.jpg",
            "",
            "2026",
            "été 2026-1.jpg",
        ] {
            assert_eq!(from_name(name), None, "{name}");
        }
    }

    #[test]
    fn exif_dates_and_zones() {
        let want = at("2026-11-14T10:21:59.500");
        assert_eq!(from_exif("2026:11:14 10:21:59", Some("5")), Some(want));
        assert_eq!(from_exif("2026:11:14 10:21:59", Some("500123")), Some(want));
        assert_eq!(
            from_exif("2026:11:14 10:21:59", None),
            Some(at("2026-11-14T10:21:59"))
        );
        assert_eq!(from_exif("0000:00:00 00:00:00", None), None);
        assert_eq!(from_exif("    :  :     :  :  ", None), None);
        assert_eq!(zone("-08:00"), Some(-480));
        assert_eq!(zone("+05:45"), Some(345));
        assert_eq!(zone("Z"), Some(0));
        assert_eq!(zone("local"), None);
    }

    #[test]
    fn days_convert_both_ways() {
        for (text, want) in [
            ("1969-12-31T23:59:59", (1969, 12, 31)),
            ("1970-01-01T00:00:00", (1970, 1, 1)),
            ("2024-02-29T12:00:00", (2024, 2, 29)),
        ] {
            assert_eq!(civil(day(at(text))), want);
        }
    }
}
