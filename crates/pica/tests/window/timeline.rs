//! The timeline. Photos of a trip have a color of their own, so that a picture of
//! the window tells which ones are where.

use super::*;

/// Every 40 minutes on three days, years apart.
const TRIPS: [(&str, [u8; 3]); 3] = [
    ("2020-05-10", [170, 40, 40]),
    ("2022-08-20", [40, 150, 40]),
    ("2026-03-04", [40, 60, 180]),
];
const TIMELINE: &str = "v v v";
/// The line below the photos.
const GROUND: u32 = 794;

fn trips(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    fs::remove_dir_all(&photos).unwrap();
    fs::create_dir_all(&photos).unwrap();
    for (day, color) in TRIPS {
        for i in 0..5 {
            let minutes = i * 40;
            let name = format!("{day}_{}-{:02}-00_000.jpg", 10 + minutes / 60, minutes % 60);
            let wide = if i % 2 == 0 { (900, 600) } else { (600, 900) };
            // Without anything fine, they'd be so small that they look like icons.
            let picture = RgbImage::from_fn(wide.0, wide.1, |x, y| {
                let fine = (x * 7 + y * 13 + i * 5) % 11 < 5;
                Rgb(color.map(|c| if fine { c - c / 8 } else { c }))
            });
            picture.save(photos.join(name)).unwrap();
        }
    }
    desk
}

/// Where the photos of a trip are, from left to right, and how high they reach.
#[derive(Clone, Copy, Debug)]
struct Seen {
    left: u32,
    right: u32,
    top: u32,
    low: u32,
}

impl Seen {
    fn middle(self) -> u32 {
        (self.left + self.right) / 2
    }

    fn width(self) -> u32 {
        self.right - self.left
    }
}

fn seen(picture: &RgbaImage, trip: usize) -> Option<Seen> {
    let is_it = |place| {
        let color = at(picture, place);
        let most = (0..3).max_by_key(|i| color[*i]).unwrap();
        let rest: u32 = color.iter().map(|c| *c as u32).sum::<u32>() - color[most] as u32;
        most == trip && color[most] > 110 && rest < 130
    };
    let spots = (90..GROUND).flat_map(|y| (222..1440).map(move |x| (x, y)));
    let mut all: Option<Seen> = None;
    for (x, y) in spots.filter(|spot| is_it(*spot)) {
        let seen = all.get_or_insert(Seen {
            left: x,
            right: x,
            top: y,
            low: y,
        });
        seen.left = seen.left.min(x);
        seen.right = seen.right.max(x);
        seen.low = seen.low.max(y);
    }
    all
}

fn which(picture: &RgbaImage) -> [bool; 3] {
    [0, 1, 2].map(|trip| seen(picture, trip).is_some())
}

#[test]
fn a_timeline_goes_from_years_to_minutes_and_back() {
    let desk = trips("timeline-zoom");
    let whole = desk.after(TIMELINE);
    let [red, green, blue] = [0, 1, 2].map(|trip| seen(&whole, trip).expect("a trip is missing"));
    // The latest first, like everywhere, and as far apart as they were in time.
    assert!(blue.right < green.left && green.right < red.left);
    let far = (red.middle() - green.middle()) as f32 / (red.middle() - blue.middle()) as f32;
    assert!((far - 2.28 / 5.81).abs() < 0.08, "{far}");
    for pile in [red, green, blue] {
        assert!(pile.low > GROUND - 6, "{pile:?}");
        // Five squares on top of each other.
        let high = (pile.low - pile.top) as f32 / pile.width() as f32;
        assert!((4.8..5.4).contains(&high), "{pile:?}");
    }
    // Dates below them, and all of the time below those.
    assert!(has_words(&whole, 222, 812, 1210, 16));
    let line = (222..1438)
        .filter(|x| at(&whole, (*x, 858))[2] > 200)
        .count();
    assert!(line > 1100, "{line}");

    // It's the same the next time, and closer it's one trip, then its hours.
    let (x, y) = (green.middle(), 700);
    let closer = |by: u32| format!("scroll:{x},{y}>0,{by}");
    assert_eq!(which(&desk.after("")), [true; 3]);
    let days = desk.after(&closer(400));
    assert_eq!(which(&days), [false, true, false]);
    let hours = format!("{} {} {}", closer(600), closer(600), closer(330));
    let picture = desk.after(&format!("{hours} move:300,300"));
    let spread = seen(&picture, 1).expect("the photos were lost on the way");
    assert!(spread.width() > 4 * green.width(), "{spread:?}");
    // Next to each other now.
    assert!(spread.low - spread.top < green.low - green.top);
    // All of it, and back.
    assert_eq!(which(&desk.after(&format!("{hours} z"))), [true; 3]);
    let back = seen(&desk.after(&format!("{hours} z z move:300,300")), 1).unwrap();
    assert!(back.left.abs_diff(spread.left) < 4 && back.right.abs_diff(spread.right) < 4);
}

#[test]
fn a_timeline_can_leave_out_the_time_between_trips() {
    let desk = trips("timeline-gaps");
    let with = desk.after(TIMELINE);
    // Below each pile is when that was, whether there are gaps or not.
    let named = |picture: &RgbaImage, trip: Seen| {
        let spots = (797..810).flat_map(|y| (trip.left..trip.right).map(move |x| (x, y)));
        let grey = spots.map(|spot| at(picture, spot)).filter(|c| c[0] > 90);
        grey.count() > 20
    };
    let [_, before, _] = [0, 1, 2].map(|trip| {
        let trip = seen(&with, trip).expect("a trip is missing");
        assert!(named(&with, trip), "{trip:?}");
        trip
    });
    let without = desk.after("y");
    let [red, green, blue] = [0, 1, 2].map(|trip| seen(&without, trip).expect("it's gone"));
    assert!(blue.right < green.left && green.right < red.left);
    // Hours apart, with every photo by itself, and larger than before.
    let far = (red.middle() - blue.middle()) / 2;
    assert!(green.middle().abs_diff(blue.middle() + far) < 60);
    assert!(green.width() > 3 * before.width(), "{green:?} {before:?}");
    assert!(green.left - blue.right < 200, "{blue:?} {green:?}");
    assert!(
        [red, green, blue]
            .into_iter()
            .all(|trip| named(&without, trip))
    );

    // It's still like that the next time, until it's changed back.
    let again = desk.after("");
    assert!(seen(&again, 1).unwrap().middle().abs_diff(green.middle()) < 3);
    // The words in the toolbar do the same as the key.
    let back = desk.after("click:799,19");
    assert!(seen(&back, 1).unwrap().middle().abs_diff(before.middle()) < 3);
}

#[test]
fn a_timeline_is_pulled_along_or_by_its_overview() {
    let desk = trips("timeline-pull");
    let green = seen(&desk.after(TIMELINE), 1).unwrap();
    let closer = format!("scroll:{},700>0,400", green.middle());
    // To the left leads to what came earlier. The strip below, too.
    let years = "scroll:700,500>0,110 move:300,300";
    let before = desk.after(years);
    let pulled = desk.after(&format!("{years} hold:900,300>500,300"));
    let [a, b] = [&before, &pulled].map(|picture| seen(picture, 1).map(|s| s.middle()));
    match (a, b) {
        (Some(a), Some(b)) => assert!((390..=410).contains(&(a - b)), "{a} {b}"),
        _ => panic!("{a:?} {b:?}"),
    }
    let end = desk.after(&format!("{closer} hold:800,870>1420,870"));
    assert_eq!(which(&end), [true, false, false]);
    // The other way.
    let home = desk.after(&format!("{closer} home"));
    assert_eq!(which(&home), [false, false, true]);
}

#[test]
fn time_can_go_the_other_way() {
    let desk = trips("timeline-order");
    let newest = desk.after("");
    let before = desk.after(TIMELINE);
    // Everything turns around, and stays like that.
    let after = desk.after("o");
    let [was, is] = [&before, &after].map(|picture| {
        let trips = [0, 1, 2].map(|trip| seen(picture, trip).expect("a trip is missing"));
        trips.map(|trip| trip.middle())
    });
    assert!(was[0] > was[1] && was[1] > was[2], "{was:?}");
    for (was, is) in was.into_iter().zip(is) {
        // The left edge of the timeline is at 220, its right one at 1440.
        assert!((was + is).abs_diff(1660) < 8, "{was} {is}");
    }
    let oldest = desk.after("v v");
    // The first photos in the grid.
    let first = (400, 100);
    let [new, old] = [&newest, &oldest].map(|picture| at(picture, first));
    assert!(new[2] > 130 && new[0] < 80, "{new:?}");
    assert!(old[0] > 120 && old[2] < 80, "{old:?}");
    // Back with a click on the words that say so.
    let again = desk.after("o");
    assert_eq!(at(&again, first), new);
}

#[test]
fn photos_on_the_timeline_can_be_picked() {
    let desk = trips("timeline-pick");
    let whole = desk.after(TIMELINE);
    let green = seen(&whole, 1).unwrap();
    let side = green.width();
    // The second from the ground.
    let (x, y) = (green.middle(), GROUND - side * 3 / 2);
    let large = desk.after(&format!("move:{x},{y}"));
    let grown = seen(&large, 1).unwrap();
    assert!(grown.width() > side * 3 / 2, "{green:?} {grown:?}");
    // When and where it was taken.
    let above = (90..GROUND - 24).step_by(12);
    assert!(
        above
            .into_iter()
            .any(|top| has_words(&large, x - 80, top, 160, 18))
    );

    // A click selects it. Dragging doesn't.
    desk.after(&format!("click:{x},{y} 4"));
    let stars = |desk: &Desk| -> Vec<u8> { desk.marks().iter().map(|mark| mark.0).collect() };
    let marked = stars(&desk);
    assert_eq!(marked.len(), 15);
    assert_eq!(marked.iter().filter(|stars| **stars == 4).count(), 1);
    let first = marked.iter().position(|stars| *stars == 4).unwrap();
    // From new to old: the trip in the middle.
    assert!((5..10).contains(&first), "{marked:?}");
    desk.after(&format!("drag:{x},{y}>{},{y} 1", x + 60));
    assert_eq!(stars(&desk), marked);

    // With the arrows: one trip further, and the highest there.
    desk.after(&format!("click:{x},{y} right 2 left left 3"));
    let marked = stars(&desk);
    assert_eq!(marked[10..].iter().filter(|stars| **stars == 2).count(), 1);
    assert_eq!(marked[..5].iter().filter(|stars| **stars == 3).count(), 1);
}

#[test]
fn a_photo_can_come_forward_without_bending_the_rest() {
    let desk = trips("timeline-popover");
    // Three minutes after each green photo, someone took a red one.
    let photos = desk.dir.join("photos");
    for file in photos.read_dir().unwrap().map(|file| file.unwrap().path()) {
        let name = file.file_name().unwrap().to_str().unwrap().to_owned();
        if let Some(rest) = name.strip_prefix("2022-08-20_") {
            let other = photos.join(name.replace("2022-08-20", "2020-05-10"));
            let hour = &rest[..2];
            let minute: u32 = rest[3..5].parse().unwrap();
            let after = format!("2022-08-20_{hour}-{:02}-00_000.jpg", minute + 3);
            let mut photo = fs::read(other).unwrap();
            // The same bytes would be the same photo.
            photo.push(minute as u8);
            fs::write(photos.join(after), photo).unwrap();
        }
    }
    let flat = desk.after(&format!(
        "{TIMELINE} cmd-, {} escape move:300,300",
        switch("fisheye")
    ));
    let green = seen(&flat, 1).unwrap();
    let (x, side) = (green.middle(), green.width());
    let rows = (0..10).map(|row| GROUND - side / 2 - row * (side + 2));
    let y = rows
        .into_iter()
        .find(|y| is_green(at(&flat, (x, *y))))
        .unwrap();
    let over = desk.after(&format!("move:{x},{y}"));
    let front = seen(&over, 1).unwrap();
    assert!(front.width() > 3 * side, "{green:?} {front:?}");
    assert!(front.low < GROUND);
    // What came later is on the left, and looks out from behind it.
    let middle = front.low - 80;
    let beside = |x: u32| at(&over, (x, middle));
    let is_red = |[r, g, b]: [u8; 3]| r > 110 && g < 90 && b < 90;
    assert!(
        is_red(beside(front.left - 20)),
        "{:?}",
        beside(front.left - 20)
    );
    // Everything else is where it was, unlike with the lens.
    let same = |picture: &RgbaImage| {
        let mut spots =
            (90..GROUND).flat_map(|y| (222..500).chain(1200..1440).map(move |x| (x, y)));
        spots.all(|spot| at(&flat, spot) == at(picture, spot))
    };
    assert!(same(&over));
    // It opens like any other.
    let open = desk.after(&format!("move:{x},{y} double:{x},{y}"));
    assert!(is_green(at(&open, (720, 470))) && !has_words(&open, 222, 812, 1210, 16));
}

#[test]
fn photos_on_the_timeline_can_be_opened_and_gone_closer_to() {
    let desk = trips("timeline-open");
    let green = seen(&desk.after(TIMELINE), 1).unwrap();
    let side = green.width();
    let (x, y) = (green.middle(), GROUND - side * 3 / 2);
    // Clicking twice opens it, and it goes back to where it was.
    let open = desk.after(&format!("double:{x},{y}"));
    assert!(is_green(at(&open, (720, 470))) && !has_words(&open, 222, 812, 1210, 16));
    assert_eq!(which(&open).iter().filter(|seen| **seen).count(), 1);
    let closed = desk.after(&format!("double:{x},{y} escape move:300,300"));
    assert_eq!(which(&closed), [true; 3]);
    let again = seen(&closed, 1).unwrap();
    assert!(again.left.abs_diff(green.left) < 3 && again.width().abs_diff(side) < 4);

    // Keys go closer to the one that's selected, wherever it is.
    let closer = "cmd-= cmd-= cmd-= cmd-=";
    let picture = desk.after(&format!("click:{x},{y} move:300,300 {closer}"));
    assert_eq!(which(&picture), [false, true, false]);
}

#[test]
fn a_few_photos_from_long_ago_are_one_click_away() {
    let desk = trips("timeline-strays");
    let photos = desk.dir.join("photos");
    // Enough of them that two are few, and one from before anyone had a camera.
    let last = photos.join("2026-03-04_12-40-00_000.jpg");
    let last = fs::read(last).unwrap();
    for i in 0..60u32 {
        let (day, hour) = (1 + i % 28, 8 + i / 28);
        let mut photo = last.clone();
        photo.extend(i.to_le_bytes());
        let name = format!("2025-05-{day:02}_{hour:02}-00-00_000.jpg");
        fs::write(photos.join(name), photo).unwrap();
    }
    let red = photos.join("2020-05-10_10-00-00_000.jpg");
    let red = fs::read(red).unwrap();
    for old in photos.read_dir().unwrap().map(|file| file.unwrap().path()) {
        let name = old.file_name().unwrap().to_string_lossy();
        if name.starts_with("2020") || name.starts_with("2022") {
            fs::remove_file(old).unwrap();
        }
    }
    fs::write(photos.join("1990-05-10_10-00-00_000.jpg"), red).unwrap();

    let without = desk.after(TIMELINE);
    assert_eq!(which(&without), [false, false, true]);
    let blue = seen(&without, 2).unwrap();
    // Its button is beside the strip.
    assert!(has_words(&without, 1346, 860, 80, 24));
    let with = desk.after("click:1386,872 move:300,300");
    assert_eq!(which(&with), [true, false, true]);
    let (red, squeezed) = (seen(&with, 0).unwrap(), seen(&with, 2).unwrap());
    assert!(squeezed.right + 800 < red.left && squeezed.width() < blue.width() / 2);
    let again = desk.after("click:1386,872 click:1386,872 move:300,300");
    assert_eq!(which(&again), [false, false, true]);
}
