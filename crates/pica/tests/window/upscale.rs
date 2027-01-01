//! Making photos larger. The model is only pretend: it repeats pixels, and makes them
//! brighter so that it can be seen.

use super::*;

/// The newest photo, open.
const OPEN: &str = "right left left left enter";
/// Its grey, and what the pretend model makes of that.
const GREY: [u8; 3] = [60; 3];
const LIGHT: [u8; 3] = [111; 3];

/// The larger versions that the library has, without the numbers of the photos.
fn larger(desk: &Desk) -> Vec<String> {
    let files = fs::read_dir(desk.dir.join("library/upscaled"));
    let files = files.into_iter().flatten().map(|file| file.unwrap());
    let name = |file: fs::DirEntry| file.file_name().into_string().unwrap();
    let mut names: Vec<_> = files
        .map(name)
        .map(|name| name.split_once('-').unwrap().1.to_owned())
        .collect();
    names.sort();
    names
}

/// A grey part of an open photo.
fn grey(picture: &RgbaImage) -> [u8; 3] {
    at(picture, (800, 600))
}

#[test]
fn a_photo_becomes_larger_and_goes_back() {
    let desk = Desk::new("upscale");
    let original = fs::read(desk.dir.join("photos/2026-03-04_10-00-00_000.jpg")).unwrap();
    // Nothing is downloaded without a yes.
    let plain = desk.after(OPEN);
    assert!(near(grey(&plain), GREY));
    let no = desk.after(&format!("{OPEN} shift-e escape"));
    assert!(near(grey(&no), GREY) && larger(&desk).is_empty());
    assert!(!desk.dir.join("library/models").exists());

    let large = desk.after(&format!("{OPEN} shift-e enter"));
    assert!(near(grey(&large), LIGHT), "{:?}", grey(&large));
    assert_eq!(larger(&desk), ["nerve2-2400x1600.jpg"]);
    // It stays like that, and can be compared with what the photo has by itself.
    let split = desk.after(&format!("{OPEN} |"));
    assert!(near(at(&split, (600, 600)), GREY) && near(grey(&split), LIGHT));
    assert!(near(grey(&desk.after(&format!("{OPEN} \\"))), GREY));

    // The same key goes back to that.
    let back = desk.after(&format!("{OPEN} shift-e"));
    assert!(near(grey(&back), GREY) && larger(&desk).is_empty());
    let now = fs::read(desk.dir.join("photos/2026-03-04_10-00-00_000.jpg")).unwrap();
    assert!(now == original);
}

#[test]
fn the_same_part_stays_in_view() {
    let desk = Desk::new("upscale-zoomed");
    // Once the model is there, without the photo.
    desk.after("right right right right right enter shift-e enter");
    desk.after(&format!("cmd-, {} enter", switch("scroll through")));
    // The blue quarter's corner is somewhere in the picture.
    let closer = format!("{OPEN} scroll:900,500>0,100");
    let (before, after) = (
        desk.after(&closer),
        desk.after(&format!("{closer} shift-e")),
    );
    let is_blue = |picture: &RgbaImage, place| {
        let [red, _, blue] = at(picture, place);
        blue > red + 50
    };
    // How far the blue goes along a line to the right, and one down.
    let edge = |picture: &RgbaImage| {
        let right = (200..1400).find(|x| !is_blue(picture, (*x, 300)));
        let down = (120..800).find(|y| !is_blue(picture, (300, *y)));
        (right.unwrap(), down.unwrap())
    };
    let ((x, y), now) = (edge(&before), edge(&after));
    assert!(x > 220 && y > 140, "{x}, {y}");
    assert!(
        now.0.abs_diff(x) <= 1 && now.1.abs_diff(y) <= 1,
        "{now:?} {x} {y}"
    );
    assert!(near(grey(&before), GREY) && near(grey(&after), LIGHT));
}

#[test]
fn the_way_is_chosen_in_the_settings() {
    let desk = Desk::new("upscale-ways");
    desk.after(&format!("cmd-, {} enter {OPEN} shift-e enter", upscaler(2)));
    assert_eq!(larger(&desk), ["pulse2-2400x1600.jpg"]);
    // Another way makes it again, from the photo itself. All that are selected at once.
    desk.after(&format!("{OPEN} shift-e"));
    desk.after(&format!("cmd-, {} enter cmd-a shift-e", upscaler(1)));
    assert_eq!(larger(&desk), ["nerve4-4800x3200.jpg"; 4]);
    let large = desk.after(OPEN);
    assert!(near(grey(&large), LIGHT));
}
