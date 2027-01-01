//! The tray, which is below the photos while there's something in it.

use super::*;
use pica_library::OWN;

/// The first photos of the grid, from the newest and darkest.
const FIRST: &str = "click:277,135";
const SECOND: &str = "click:394,135";
/// The buttons of the tray.
const PLAY: &str = "click:1074,867";
const COLLAGE: &str = "click:1130,867";
const ALBUM: &str = "click:1206,867";
const EXPORT: &str = "click:1278,867";
const SHOW: &str = "click:1343,867";
const EMPTY: &str = "click:1402,867";

/// The shades of the pictures in the tray, from the left.
fn in_tray(picture: &RgbaImage) -> Vec<u8> {
    let shade = |i: u32| at(picture, (339 + i * 55, 884));
    let photos = (0..8).map(shade).take_while(|color| !near(*color, [36; 3]));
    photos.map(|[grey, ..]| (grey + 15) / 30 * 30).collect()
}

/// The shades of the photos in the first row of the grid.
fn in_grid(picture: &RgbaImage) -> Vec<u8> {
    let shade = |i: u32| at(picture, (320 + i * 117, 145));
    let photos = (0..8).map(shade).take_while(|color| !near(*color, [26; 3]));
    photos.map(|[grey, ..]| (grey + 15) / 30 * 30).collect()
}

fn files(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, |files| files.count())
}

#[test]
fn photos_are_collected_and_stay_until_they_are_taken_out() {
    let desk = Desk::new("tray");
    assert!(in_tray(&desk.after("")).is_empty());
    // From the grid, and from an open photo.
    let two = desk.after(&format!("{FIRST} q right right enter q escape"));
    assert_eq!(in_tray(&two), [60, 120]);
    // It's still there after a restart. Several come in the order they were taken.
    assert_eq!(in_tray(&desk.after("")), [60, 120]);
    assert_eq!(in_tray(&desk.after("cmd-a q")), [60, 120, 150, 90]);
    // With all of them there, it takes them out. That can be undone.
    let fewer = desk.after(&format!("{SECOND} q"));
    assert_eq!(in_tray(&fewer), [60, 120, 150]);
    let undone = desk.after(&format!("{FIRST} q cmd-z"));
    assert_eq!(in_tray(&undone), [60, 120, 150]);
    let again = desk.after(&format!("{FIRST} q cmd-z cmd-shift-z cmd-z"));
    assert_eq!(in_tray(&again), [60, 120, 150]);
    // The cross on a picture, and the button for all.
    let cross = desk.after("move:380,867 click:397,849");
    assert_eq!(in_tray(&cross), [60, 150]);
    let empty = desk.after(EMPTY);
    assert!(in_tray(&empty).is_empty());
    assert_eq!(
        in_tray(&desk.after(&format!("{FIRST} q {EMPTY} cmd-z"))),
        [60]
    );
    // Nothing was done to the photos.
    let same = |mark: &(u8, Flag)| *mark == (0, Flag::Undecided);
    assert!(desk.marks().iter().all(same));
}

#[test]
fn the_tray_is_shown_like_an_album() {
    let desk = Desk::new("tray-show");
    let two = desk.after(&format!("{FIRST} q right right q shift-q"));
    assert_eq!(
        (in_tray(&two), in_grid(&two)),
        (vec![60, 120], vec![60, 120])
    );
    // Back to where it was opened.
    let back = desk.after(&format!("{SHOW} escape"));
    assert_eq!(in_grid(&back), [60, 90, 120, 150]);
    // What's taken out there only leaves the tray, and is asked for nothing.
    let fewer = desk.after(&format!("shift-q {FIRST} backspace"));
    assert_eq!((in_tray(&fewer), in_grid(&fewer)), (vec![120], vec![120]));
    let undone = desk.after(&format!("shift-q {FIRST} backspace cmd-z"));
    assert_eq!(in_grid(&undone), [120]);
    let photos = desk.dir.join("photos");
    assert_eq!(files(&photos), 4);
    // A picture there leads to its photo, so that this rates the second.
    desk.after("cmd-a q click:380,867 4");
    let stars: Vec<u8> = desk.marks().iter().map(|mark| mark.0).collect();
    assert_eq!(stars, [0, 0, 0, 4]);
}

#[test]
fn what_is_in_the_tray_becomes_something() {
    let desk = Desk::new("tray-use");
    desk.after(&format!("{FIRST} q {SECOND} q"));
    // A collage of the two, also with the key if nothing is selected.
    let both = |picture: &RgbaImage| {
        let is = |grey: u8| (80..860).any(|y| near(at(picture, (780, y)), [grey; 3]));
        [60, 90, 120, 150].map(is)
    };
    for way in [COLLAGE, "shift-c"] {
        let collage = desk.after(way);
        assert_eq!(both(&collage), [true, true, false, false], "{way}");
    }
    // An album, whatever is selected.
    desk.after(&format!("{FIRST} right right {ALBUM} T w o enter"));
    let library = desk.remembers(4);
    let albums = library.albums()(OWN).unwrap();
    let albums: Vec<_> = albums.iter().map(|a| (&*a.name, a.photos)).collect();
    assert_eq!(albums, [("Two", 2)]);
    drop(library);
    // Files.
    let out = desk.dir.join("out");
    let folder = format!("folder:{}", out.display());
    desk.after(&format!("{EXPORT} {folder} enter"));
    assert_eq!(files(&out), 2);
    // And a slideshow of only those two.
    let playing = desk.after(&format!("{PLAY} right space"));
    let shade = at(&playing, (1000, 700));
    assert!(near(shade, [60; 3]) || near(shade, [90; 3]), "{shade:?}");
}
