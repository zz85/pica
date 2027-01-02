//! Puts numbers and photo details into words.

use pica_library::{
    Description,
    dates::{self, MONTHS},
    media::Details,
    places::places,
};
use std::time::Duration;

pub use pica_grid::text::length;

pub fn thousands(n: u32) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// A size the way Finder says it.
pub fn bytes(n: u64) -> String {
    match n {
        0..1_000_000 => format!("{} KB", n.div_ceil(1000)),
        1_000_000..10_000_000 => format!("{:.1} MB", n as f64 / 1e6),
        10_000_000..1_000_000_000 => format!("{:.0} MB", n as f64 / 1e6),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}

/// How long something took, as exact as there's use for.
pub fn took(time: Duration) -> String {
    let millis = time.as_secs_f64() * 1e3;
    match millis {
        ..0.095 => format!("{:.0} µs", millis * 1e3),
        ..0.995 => format!("{millis:.2} ms"),
        ..9.95 => format!("{millis:.1} ms"),
        ..999.5 => format!("{millis:.0} ms"),
        ..9_950.0 => format!("{:.1} s", millis / 1e3),
        ..100_000.0 => format!("{:.0} s", millis / 1e3),
        ..5_970_000.0 => format!("{:.0} min", millis / 6e4),
        _ => format!("{:.0} h", millis / 3.6e6),
    }
}

pub fn photos(n: u32) -> String {
    match n {
        1 => "1 photo".into(),
        n => format!("{} photos", thousands(n)),
    }
}

pub fn videos(n: u32) -> String {
    match n {
        1 => "1 video".into(),
        n => format!("{} videos", thousands(n)),
    }
}

pub fn month(year: i16, month: i8) -> String {
    format!("{} {year}", MONTHS[(month as usize - 1) % 12])
}

pub fn years(n: u32) -> String {
    match n {
        1 => "1 year".into(),
        n => format!("{n} years"),
    }
}

/// A number of days since 1970 as a date.
pub fn day(day: i32) -> String {
    let (year, month, day) = dates::civil(day);
    format!("{day} {} {year}", MONTHS[(month as usize - 1) % 12])
}

/// The same without the year, as it comes around every year.
pub fn date(day: i32) -> String {
    let (_, month, day) = dates::civil(day);
    format!("{day} {}", MONTHS[(month as usize - 1) % 12])
}

/// A date with its time, both from milliseconds since 1970.
pub fn moment(taken: i64) -> String {
    let minutes = taken.rem_euclid(86_400_000) / 60_000;
    let date = day(dates::day(taken));
    format!("{date}, {}:{:02}", minutes / 60, minutes % 60)
}

pub fn events(n: u32) -> String {
    match n {
        1 => "1 event".into(),
        n => format!("{} events", thousands(n)),
    }
}

/// From one day to another, both since 1970.
pub fn days((from, to): (i32, i32)) -> String {
    let (first, last) = (dates::civil(from), dates::civil(to));
    let name = |month: i8| MONTHS[(month as usize - 1) % 12];
    if from == to {
        day(from)
    } else if (first.0, first.1) == (last.0, last.1) && to - from > 20 {
        // A few photos from here and there.
        month(first.0, first.1)
    } else if (first.0, first.1) == (last.0, last.1) {
        format!("{}–{} {} {}", first.2, last.2, name(first.1), first.0)
    } else {
        // Two months have to fit where there's usually only one.
        let short = |month: i8| &name(month)[..3];
        let year = match first.0 == last.0 {
            true => String::new(),
            false => format!(" {}", first.0),
        };
        // Albums can go on for years.
        if to - from > 366 {
            return format!("{} – {}", first.0, last.0);
        } else if to - from > 60 {
            let (from, to) = (short(first.1), short(last.1));
            return format!("{from}{year} – {to} {}", last.0);
        }
        format!(
            "{} {}{year} – {} {} {}",
            first.2,
            short(first.1),
            last.2,
            short(last.1),
            last.0
        )
    }
}

/// What's known about a photo, most useful first.
pub fn details(photo: &Description) -> Vec<String> {
    let path = photo.copies.first().map_or("", |copy| &copy.path);
    let mut parts = vec![path.rsplit('/').next().unwrap_or_default().to_owned()];
    let at = moment(photo.taken);
    // Only the camera knows; anything else is a guess.
    let sure = photo.dated == dates::Origin::Camera as i64;
    parts.push(if sure { at } else { format!("around {at}") });
    let d = &photo.details;
    if d.width > 0 && d.height > 0 {
        parts.push(format!("{} × {}", d.width, d.height));
    }
    let long = d.seconds.filter(|seconds| *seconds > 0.0);
    parts.extend(long.map(length));
    parts.extend(d.camera.clone());
    let exposure = d.exposure.map(|seconds| {
        if seconds >= 0.3 {
            format!("{} s", (seconds * 10.0).round() / 10.0)
        } else {
            format!("1/{:.0} s", 1.0 / seconds)
        }
    });
    let aperture = d
        .aperture
        .map(|f| format!("f/{}", (f * 10.0).round() / 10.0));
    let iso = d.iso.map(|iso| format!("ISO {iso}"));
    let focal_length = d.focal_length.filter(|mm| *mm >= 0.05);
    let focal_length = focal_length.map(|mm| format!("{} mm", (mm * 10.0).round() / 10.0));
    let shot = [exposure, aperture, focal_length, iso];
    let shot: Vec<String> = shot.into_iter().flatten().collect();
    if !shot.is_empty() {
        parts.push(shot.join("  "));
    }
    parts.push(copies(photo));
    parts
}

/// The town where a photo was taken, and its country.
pub fn town((latitude, longitude): (f64, f64)) -> Option<String> {
    let places = places();
    let town = places.town_at((latitude as f32, longitude as f32))?;
    Some(format!("{}, {}", places.name(town), places.country(town)))
}

/// Where a photo was taken, or probably was.
pub fn whereabouts(photo: &Description) -> Option<String> {
    let far = || "Far from any town".to_owned();
    if let Some(at) = photo.position() {
        return Some(town(at).unwrap_or_else(far));
    }
    let town = town(photo.guess?);
    Some(town.map_or_else(far, |town| format!("Probably near {town}")))
}

/// The lens. Phones say which phone it is once more, which is left out.
pub fn lens(details: &Details) -> Option<&str> {
    let lens = details.lens.as_deref()?;
    let camera = details.camera.as_deref();
    let short = camera.and_then(|name| lens.strip_prefix(name));
    let short = short.map(str::trim).filter(|short| !short.is_empty());
    Some(short.unwrap_or(lens))
}

/// The drives and cloud libraries that have a photo or another version of it.
fn copies(photo: &Description) -> String {
    let versions = photo.others.iter().flat_map(|(_, other)| &other.copies);
    let mut places: Vec<(&str, u32)> = Vec::new();
    for copy in photo.copies.iter().chain(versions) {
        match places.iter_mut().find(|place| place.0 == copy.drive) {
            Some(place) => place.1 += 1,
            None => places.push((&copy.drive, 1)),
        }
    }
    let place = |(name, copies): (&str, u32)| match copies {
        1 => name.to_owned(),
        _ => format!("{copies} × {name}"),
    };
    let places: Vec<String> = places.into_iter().map(place).collect();
    places.join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::Copy;

    #[test]
    fn numbers_and_dates_read_well() {
        assert_eq!(thousands(1_048_576), "1,048,576");
        assert_eq!(
            (photos(1), photos(999)),
            ("1 photo".into(), "999 photos".into())
        );
        assert_eq!(
            [4.4, 59.6, 754.0, 45_296.0].map(length),
            ["0:04", "1:00", "12:34", "12:34:56"]
        );
        assert_eq!(month(2026, 12), "December 2026");
        assert_eq!(day(0), "1 January 1970");
        assert_eq!(days((1, 1)), "2 January 1970");
        assert_eq!(days((1, 4)), "2–5 January 1970");
        assert_eq!(days((1, 28)), "January 1970");
        assert_eq!(days((29, 33)), "30 Jan – 3 Feb 1970");
        assert_eq!(days((-2, 1)), "30 Dec 1969 – 2 Jan 1970");
        assert_eq!(days((1, 100)), "Jan – Apr 1970");
        assert_eq!(days((-2, 100)), "Dec 1969 – Apr 1970");
        assert_eq!(days((1, 800)), "1970 – 1972");
    }

    #[test]
    fn times_are_as_exact_as_needed() {
        let times = [80, 340, 1_300, 38_400, 999_800, 42_000_000, 185_000_000];
        let words = times.map(|micros| took(Duration::from_micros(micros)));
        let wanted = [
            "80 µs", "0.34 ms", "1.3 ms", "38 ms", "1.0 s", "42 s", "3 min",
        ];
        assert_eq!(words, wanted);
        assert_eq!(took(Duration::ZERO), "0 µs");
        assert_eq!(took(Duration::from_secs(7200)), "2 h");
    }

    #[test]
    fn details_leave_out_what_is_unknown() {
        let copy = |drive: &str| Copy {
            path: "Trips/Greece/IMG_1.heic".into(),
            drive: drive.into(),
            ..Copy::default()
        };
        let mut photo = Description {
            copies: vec![copy("Passport")],
            others: Vec::new(),
            albums: Vec::new(),
            links: Vec::new(),
            caption: None,
            things: Vec::new(),
            faces: Vec::new(),
            guess: None,
            taken: 86_400_000 + 9 * 3_600_000 + 5 * 60_000,
            dated: dates::Origin::FileTime as i64,
            details: Details::default(),
        };
        assert_eq!(
            details(&photo),
            ["IMG_1.heic", "around 2 January 1970, 9:05", "Passport"]
        );
        photo.dated = dates::Origin::Camera as i64;
        let mut other = photo.clone();
        other.copies = vec![copy("Google Photos")];
        photo.others.push((7, other));
        photo.copies = vec![copy("Passport"), copy("Amazon Photos"), copy("Passport")];
        photo.details = Details {
            width: 4032,
            height: 3024,
            camera: Some("iPhone".into()),
            exposure: Some(1.0 / 120.0),
            aperture: Some(1.7999),
            iso: Some(80),
            focal_length: Some(6.7649),
            ..Details::default()
        };
        let all = details(&photo);
        assert_eq!(all[1], "2 January 1970, 9:05");
        assert_eq!(
            all[2..5],
            ["4032 × 3024", "iPhone", "1/120 s  f/1.8  6.8 mm  ISO 80"]
        );
        assert_eq!(all[5], "2 × Passport + Amazon Photos + Google Photos");
        let sizes = [900, 1_250_000, 7_000_000_000].map(bytes);
        assert_eq!(sizes, ["1 KB", "1.2 MB", "7.0 GB"]);
        photo.details.exposure = Some(2.0);
        assert!(details(&photo)[4].starts_with("2 s"));
        for (name, short) in [
            ("iPhone back camera", "back camera"),
            ("FE 35mm F1.8", "FE 35mm F1.8"),
            ("iPhone", "iPhone"),
        ] {
            photo.details.lens = Some(name.into());
            assert_eq!(lens(&photo.details), Some(short));
        }
    }
}
