//! Photos where they were taken.

use super::*;
use exif::exif;
use image::{ImageEncoder as _, codecs::jpeg::JpegEncoder};

#[path = "../../../pica-library/tests/library/exif.rs"]
mod exif;

pub const RED: [u8; 3] = [200, 20, 20];
pub const GREEN: [u8; 3] = [20, 160, 40];
pub const BLUE: [u8; 3] = [20, 40, 160];
const LISBON: (f64, f64) = (38.72, -9.14);
const TOKYO: (f64, f64) = (35.68, 139.75);
/// To the map, from the grid.
const MAP: &str = "v v v v";

/// Two photos from Lisbon, one from Tokyo, and one from nobody knows where.
fn travels(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    fs::remove_dir_all(&photos).unwrap();
    fs::create_dir_all(&photos).unwrap();
    for (day, color, place) in [
        (4, RED, Some(LISBON)),
        (3, RED, Some((LISBON.0 + 0.02, LISBON.1 - 0.03))),
        (2, GREEN, Some(TOKYO)),
        (1, BLUE, None),
    ] {
        // Plain ones would be too small to be photos.
        let picture = RgbImage::from_fn(1200, 800, |x, y| {
            let noise = (((x * 7 + y * 13 + day * 5) * 2_654_435) >> 11) % 9;
            Rgb(color.map(|c| c + noise as u8))
        });
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 92);
        if let Some(place) = place {
            encoder
                .set_exif_metadata(exif(None, None, Some(place)))
                .unwrap();
        }
        encoder.encode_image(&picture).unwrap();
        fs::write(
            photos.join(format!("2026-03-0{day}_10-00-00_000.jpg")),
            file,
        )
        .unwrap();
    }
    desk
}

/// Has the one from Tokyo be from months before, so that it's an event by itself.
fn tokyo_first(desk: &Desk) {
    let photos = desk.dir.join("photos");
    let tokyo = photos.join("2026-03-02_10-00-00_000.jpg");
    fs::rename(&tokyo, photos.join("2026-01-02_10-00-00_000.jpg")).unwrap();
}

/// Whether a color on screen is this one. They're a bit different there.
fn is(seen: [u8; 3], color: [u8; 3]) -> bool {
    let strongest = (0..3).max_by_key(|i| color[*i]).unwrap();
    let others = (0..3).filter(|i| *i != strongest);
    let most = others.map(|i| seen[i]).max().unwrap();
    seen[strongest] > 120 && seen[strongest] - most.min(seen[strongest]) > 60
}

/// The middle of everything of a color to the right of the sidebar, in points, and
/// how many points of it there are. What's narrow doesn't count, such as the edges of
/// words, which have colors on some screens.
pub fn find(picture: &RgbaImage, color: [u8; 3]) -> Option<((u32, u32), u32)> {
    let (mut x, mut y, mut count) = (0, 0, 0);
    for at_y in 40..900 {
        for at_x in 222..1440 {
            let around = [(0, 0), (-2, -2), (2, -2), (-2, 2), (2, 2)].into_iter();
            let mut around = around.map(|(right, down)| {
                let place = (at_x as i32 + right, (at_y as i32 + down).min(899));
                at(picture, (place.0.min(1439) as u32, place.1 as u32))
            });
            if around.all(|seen| is(seen, color)) {
                (x, y, count) = (x + at_x, y + at_y, count + 1);
            }
        }
    }
    (count > 200).then(|| ((x / count, y / count), count))
}

#[test]
fn a_place_on_the_map_opens_what_was_taken_there() {
    let desk = travels("map");
    let map = desk.after(MAP);
    let (lisbon, size) = find(&map, RED).unwrap();
    let (tokyo, _) = find(&map, GREEN).unwrap();
    assert!(size < 60 * 60, "{size}");
    // Tokyo is as far to the right as the world is wide between them.
    assert!(tokyo.0 > lisbon.0 + 400 && tokyo.1 > lisbon.1);
    assert_eq!(find(&map, BLUE), None);
    // It says that one isn't there.
    assert!(has_words(&map, 230, 48, 300, 32));

    // One click selects both, and what's done happens to both.
    let (x, y) = lisbon;
    desk.after(&format!("click:{x},{y} 4"));
    let stars: Vec<u8> = desk.marks().iter().map(|mark| mark.0).collect();
    assert_eq!(stars, [4, 4, 0, 0]);
    // Two show them, and only them.
    let both = desk.after(&format!("double:{x},{y}"));
    assert!(is(at(&both, (300, 135)), RED) && is(at(&both, (400, 135)), RED));
    assert_eq!((find(&both, GREEN), at(&both, (511, 135))), (None, [26; 3]));
    // And back, where nothing has moved.
    let back = desk.after(&format!("double:{x},{y} escape"));
    assert_eq!(find(&back, GREEN).unwrap().0, tokyo);
    // The mouse is still on this one, so it's larger, with its stars at the bottom.
    let (again, _) = find(&back, RED).unwrap();
    let off = (again.0.abs_diff(lisbon.0), again.1.abs_diff(lisbon.1));
    assert!(off.0 <= 4 && off.1 <= 4, "{again:?} {lisbon:?}");
    // A single one is opened at once.
    let (x, y) = tokyo;
    let open = desk.after(&format!("double:{x},{y}"));
    assert!(is(at(&open, PHOTO), GREEN), "{:?}", at(&open, PHOTO));
}

#[test]
fn photos_can_leave_the_map_from_below_the_mouse() {
    let desk = travels("map-leaves");
    let map = desk.after(MAP);
    let ((x, y), _) = find(&map, RED).unwrap();
    let ((to_x, to_y), _) = find(&map, GREEN).unwrap();
    // With the oldest first, those from Lisbon are the last in the list. While the
    // mouse holds on to them, only the one from Tokyo stays.
    let hold = format!("hold:{x},{y}>{},{y}", x + 8);
    let left = desk.after(&format!("o click:{to_x},{to_y} p {hold} alt-p"));
    assert_eq!(find(&left, RED), None);
    assert!(find(&left, GREEN).is_some());
}

#[test]
fn the_map_moves_and_zooms_like_one() {
    let desk = travels("map-moves");
    let map = desk.after(MAP);
    let (lisbon, size) = find(&map, RED).unwrap();
    let (x, y) = lisbon;
    // It moves with the mouse, in both directions.
    let moved = desk.after(&format!("hold:{x},{y}>{},{}", x + 60, y - 50));
    let ((to_x, to_y), _) = find(&moved, RED).unwrap();
    assert!(to_x.abs_diff(x + 60) <= 2 && to_y.abs_diff(y - 50) <= 2);
    assert_eq!(desk.marks().iter().filter(|mark| mark.0 > 0).count(), 0);
    // Whatever is below the mouse stays there while going closer.
    let (near_x, near_y) = (x + 15, y + 10);
    let close = desk.after(&format!("scroll:{near_x},{near_y}>0,300"));
    let ((to_x, to_y), _) = find(&close, RED).unwrap();
    assert!(to_x.abs_diff(x) <= 2 && to_y.abs_diff(y) <= 2);
    assert_eq!(find(&close, GREEN), None);
    // Close enough, what was one photo is two.
    let closer = format!("click:{x},{y}{}", " cmd-=".repeat(9));
    let close = desk.after(&closer);
    let (_, both) = find(&close, RED).unwrap();
    assert!(both * 10 > size * 14, "{size} {both}");
    // All of it, and back to where it was.
    let whole = desk.after(&format!("{closer} z"));
    assert_eq!(find(&whole, GREEN).unwrap().0, find(&map, GREEN).unwrap().0);
    let again = desk.after(&format!("{closer} z z"));
    assert_eq!(find(&again, RED), find(&close, RED));
    // From one place to the next with the arrows.
    let right = desk.after(&format!("click:{x},{y} right enter"));
    assert!(is(at(&right, PHOTO), GREEN), "{:?}", at(&right, PHOTO));
}

#[test]
fn a_photo_can_be_shown_on_the_map() {
    let desk = travels("map-home");
    // The third, from Tokyo: its event comes first in the list, then the map.
    let third = "right left left left left left right right";
    let map = desk.after(&format!("{third} j 2"));
    let ((x, y), _) = find(&map, GREEN).unwrap();
    assert!(x.abs_diff(830) < 12 && y.abs_diff(468) < 24, "{x} {y}");
    assert_eq!(find(&map, RED), None);
    // From where it's open as well.
    let map = desk.after(&format!("v {third} enter j 2"));
    assert_eq!(find(&map, GREEN).unwrap().0, (x, y));
}

#[test]
fn from_the_map_a_photo_can_be_shown_in_every_view() {
    let desk = travels("map-away");
    tokyo_first(&desk);
    // Somewhere else than where it begins, to see whether it stays there. Each time it
    // starts as it was left, which isn't always the grid.
    let map = "click:Grid click:Map";
    let (x, y) = find(&desk.after(map), GREEN).unwrap().0;
    let hold = format!("{map} hold:{x},{y}>{},640", x - 90);
    let moved = desk.after(&hold);
    let (x, y) = find(&moved, GREEN).unwrap().0;
    let away = format!("{hold} right:{x},{y}");

    // Its event is the first, and a list of photos rather than another map.
    let only = |steps: &str| {
        let picture = desk.after(&format!("{away} {steps}"));
        // What's selected has a blue line around it, and says that it's empty.
        for (color, most) in [(RED, 600), (BLUE, 6000)] {
            let seen = find(&picture, color);
            assert!(
                seen.is_none_or(|(_, size)| size < most),
                "{steps}: {seen:?}"
            );
        }
        find(&picture, GREEN).unwrap().1
    };
    let (grid, gallery) = (only("1"), only("right 1"));
    assert!(gallery > grid * 3, "{grid} {gallery}");
    // Among all events, it's the one that's selected.
    let events = desk.after(&format!("{away} v v 1"));
    assert!(find(&events, RED).or(find(&events, BLUE)).is_some());
    // Without the line around it when that's opened.
    assert!(only("v v 1 enter") >= gallery);
    // And back to the map, where nothing has moved.
    let back = desk.after(&format!("{away} 1 v escape escape"));
    let (now_x, now_y) = find(&back, GREEN).unwrap().0;
    assert!(now_x.abs_diff(x) <= 2 && now_y.abs_diff(y) <= 2);
    assert_eq!(find(&back, RED), find(&moved, RED));
}

#[test]
fn what_was_found_on_the_map_is_in_sight_in_other_views() {
    let desk = travels("map-sight");
    tokyo_first(&desk);
    let photos = desk.dir.join("photos");
    // Many between those from Lisbon and the one from Tokyo.
    for day in 1..=28 {
        let picture = RgbImage::from_fn(900, 600, |x, y| {
            Rgb([60 + ((x * 7 + y * 13 + day * 5) % 9) as u8; 3])
        });
        let name = format!("2026-02-{day:02}_10-00-00_000.jpg");
        picture.save(photos.join(name)).unwrap();
    }
    let map = desk.after(&format!("{} {MAP}", "cmd-= ".repeat(4)));
    for color in [RED, GREEN] {
        let ((x, y), _) = find(&map, color).unwrap();
        for view in ["Grid", "Gallery"] {
            let shown = desk.after(&format!("z click:{x},{y} click:{view}"));
            assert!(find(&shown, color).is_some(), "{view}");
            desk.after("click:Map");
        }
    }
}

#[test]
fn photos_without_a_place_are_where_others_were_taken() {
    let desk = travels("map-between");
    let photos = desk.dir.join("photos");
    // A phone in Lisbon, and a camera that doesn't know where it is.
    for (minute, color, camera, place) in [
        (0, RED, "Phone", Some(LISBON)),
        (10, BLUE, "Camera", None),
        (20, BLUE, "Camera", None),
        (25, BLUE, "Camera", None),
    ] {
        let picture = RgbImage::from_fn(1200, 800, |x, y| {
            let noise = (((x * 7 + y * 13 + minute * 5) * 2_654_435) >> 11) % 9;
            Rgb(color.map(|c| c + noise as u8))
        });
        let taken = format!("2026:04:01 10:{minute:02}:00");
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 92);
        encoder
            .set_exif_metadata(exif(Some(camera), Some(&taken), place))
            .unwrap();
        encoder.encode_image(&picture).unwrap();
        fs::write(photos.join(format!("{camera}-{minute}.jpg")), file).unwrap();
    }
    // Only those, which are the newest.
    for old in fs::read_dir(&photos).unwrap() {
        let old = old.unwrap().path();
        if old.to_string_lossy().contains("2026-03") {
            fs::remove_file(old).unwrap();
        }
    }
    let map = desk.after(MAP);
    // All of them are in one place, and there's nothing to say about others.
    assert!(!has_words(&map, 230, 48, 300, 32));
    let found = [RED, BLUE].into_iter().find_map(|color| find(&map, color));
    let ((x, y), _) = found.unwrap();
    desk.after(&format!("click:{x},{y} 4"));
    let stars: Vec<u8> = desk.marks().iter().map(|mark| mark.0).collect();
    assert_eq!(stars, [4; 4]);
}
