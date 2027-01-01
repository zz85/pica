//! Albums of Pica's own.

use super::*;
use pica_library::OWN;

/// The page of albums, once there are some.
const ALBUMS: &str = "cmd-0 click:60,109";
const FIRST: &str = "click:320,150";
/// The buttons for the selected album.
const RENAME: &str = "click:1254,873";
const REMOVE: &str = "click:1335,873";
/// The one above an open album.
const RENAME_THIS: &str = "click:1319,19";

/// Names of the albums, and how many photos they have.
fn albums(desk: &Desk) -> Vec<(String, u32)> {
    let albums = desk.remembers(4).albums()(OWN).unwrap();
    let mut albums: Vec<_> = albums.into_iter().map(|a| (a.name, a.photos)).collect();
    albums.sort();
    albums
}

fn are(all: &[(&str, u32)]) -> Vec<(String, u32)> {
    all.iter().map(|(name, n)| (name.to_string(), *n)).collect()
}

/// How many albums are in the first row of their page.
fn shown(picture: &RgbaImage) -> usize {
    let is_there = |i: &u32| !near(at(picture, (320 + i * 195, 200)), [26; 3]);
    (0..4).take_while(is_there).count()
}

#[test]
fn own_albums_are_renamed_and_removed() {
    let desk = Desk::new("own-albums");
    let seen = desk.after(&format!(
        "click:277,135 b O n e enter click:394,135 shift-right b T w o enter {ALBUMS}"
    ));
    assert_eq!(albums(&desk), are(&[("One", 1), ("Two", 2)]));
    assert_eq!(shown(&seen), 2);

    // The first is the one with the newest photo. Nothing changes until the end.
    desk.after(&format!("{ALBUMS} {FIRST} shift-n U n o escape"));
    assert_eq!(albums(&desk), are(&[("One", 1), ("Two", 2)]));
    desk.after(&format!("{ALBUMS} {FIRST} shift-n U n o enter"));
    desk.after(&format!("{ALBUMS} click:515,150 {RENAME} D o s enter"));
    assert_eq!(albums(&desk), are(&[("Dos", 2), ("Uno", 1)]));
    // Also from the album itself, and back.
    let open = format!("{ALBUMS} double:320,150");
    desk.after(&format!("{open} {RENAME_THIS} A enter"));
    assert_eq!(albums(&desk), are(&[("A", 1), ("Dos", 2)]));
    desk.after(&format!("{open} shift-n B enter cmd-z"));
    assert_eq!(albums(&desk), are(&[("A", 1), ("Dos", 2)]));

    // In an open album, that key is for its photos.
    desk.after(&format!("{open} backspace"));
    assert_eq!(albums(&desk), are(&[("A", 1), ("Dos", 2)]));
    let less = desk.after(&format!("{ALBUMS} {FIRST} backspace"));
    assert_eq!((shown(&less), albums(&desk)), (1, are(&[("Dos", 2)])));
    let back = desk.after(&format!("{ALBUMS} {FIRST} {REMOVE} cmd-z"));
    assert_eq!((shown(&back), albums(&desk)), (1, are(&[("Dos", 2)])));
    // All photos are where they were.
    assert_eq!(fs::read_dir(desk.dir.join("photos")).unwrap().count(), 4);
}
