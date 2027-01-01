//! Going from a photo to where it is.

use super::*;

/// Four photos, of which the newest two are in a folder of their own.
fn with_folder(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    fs::create_dir_all(photos.join("trip")).unwrap();
    for day in [3, 4] {
        let name = format!("2026-03-0{day}_10-00-00_000.jpg");
        fs::rename(photos.join(&name), photos.join("trip").join(&name)).unwrap();
    }
    desk
}

/// How many photos the grid shows, up to four.
fn shown(picture: &RgbaImage) -> usize {
    let there = |i: &u32| at(picture, (277 + i * 117, 135)) != [26; 3];
    (0..4).take_while(there).count()
}

/// Selects the second photo.
const SECOND: &str = "right left left left left right";

#[test]
fn a_photo_can_be_shown_in_its_folder() {
    let desk = with_folder("homes");
    assert_eq!(shown(&desk.after("")), 4);
    // The first in the list is its event, which has all of them.
    // In the gallery they're as wide as the window.
    let is_wide = |steps: &str| {
        let event = desk.after(&format!("{SECOND} {steps}"));
        assert_ne!(at(&event, (600, 150)), [26; 3], "{steps}");
        at(&event, (1200, 150)) != [26; 3]
    };
    assert!(!is_wide("j 1") && is_wide("j v 1") && is_wide("j click:642,329 1"));
    // Then there's the folder, where it's also the second.
    let folder = desk.after(&format!("click:515,20 {SECOND} j 2 3"));
    assert_eq!(shown(&folder), 2);
    let stars: Vec<u8> = desk.marks().iter().map(|mark| mark.0).collect();
    assert_eq!(stars, [0, 3, 0, 0]);
    // One step back leads to all of them. A filter doesn't hide what was asked for.
    assert_eq!(
        shown(&desk.after(&format!("{SECOND} j 2 escape escape"))),
        4
    );
    assert_eq!(shown(&desk.after(&format!("{SECOND} alt-3 j 2"))), 2);
    // Escape closes the list, and nothing else happens.
    assert_eq!(shown(&desk.after(&format!("{SECOND} j escape"))), 4);
    assert_eq!(desk.marks().iter().filter(|mark| mark.0 > 0).count(), 1);
}

#[test]
fn the_places_of_a_photo_are_one_click_away() {
    let desk = with_folder("homes-ways");
    for steps in [
        "right:394,135 2",
        &format!("{SECOND} j down down up enter"),
        &format!("{SECOND} enter j 2"),
        &format!("{SECOND} i click:1128,700 2"),
    ] {
        assert_eq!(shown(&desk.after(steps)), 2, "{steps}");
    }
}
