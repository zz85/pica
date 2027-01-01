//! Photos of everything around the camera.

use crate::{Desk, at, drag};
use image::{ImageFormat, Rgb, RgbImage, RgbaImage};
use std::fs;

const SKY: [u8; 3] = [90, 140, 220];
const GRASS: [u8; 3] = [60, 130, 50];
const POST: [u8; 3] = [200, 40, 30];
/// The middle of what's seen, and a place below it.
const MIDDLE: (u32, u32) = (720, 435);
const BELOW: (u32, u32) = (720, 740);

/// A meadow below the sky, with a red post on it in the middle. The one on top of the list
/// is like that, and so is the next one, but green and blue have changed places. Then
/// there's an ordinary photo.
fn meadow(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    for entry in fs::read_dir(&photos).unwrap().skip(1) {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    for (day, above, below) in [(9, SKY, GRASS), (8, GRASS, SKY)] {
        let picture = RgbImage::from_fn(2048, 1024, |x, y| {
            let post = x.abs_diff(1024) < 60 && (300..640).contains(&y);
            Rgb(match y < 512 {
                _ if post => POST,
                true => above,
                false => below,
            })
        });
        // An Insta360 has a name of its own for a JPEG.
        let end = if day == 9 { "insp" } else { "jpg" };
        let photo = photos.join(format!("2026-03-0{day}_10-00-00_000.{end}"));
        picture.save_with_format(photo, ImageFormat::Jpeg).unwrap();
    }
    desk
}

fn is(picture: &RgbaImage, place: (u32, u32), color: [u8; 3]) -> bool {
    let found = at(picture, place);
    // Display P3 has other numbers for strong colors.
    let same = found.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 24);
    if !same {
        println!("{found:?} at {place:?} instead of {color:?}");
    }
    same
}

#[test]
fn looking_around_follows_the_mouse_and_ends_with_escape() {
    let desk = meadow("around");
    let flat = desk.after("right left left left enter");
    // All of it is there, with room above and below.
    assert!(is(&flat, MIDDLE, POST) && is(&flat, (300, 300), SKY));
    let ahead = desk.after("right left left left enter o");
    assert!(is(&ahead, MIDDLE, POST) && is(&ahead, BELOW, GRASS));
    assert!(is(&ahead, (200, 100), SKY) && is(&ahead, (1300, 100), SKY));
    // The post goes along to the right, and then it's behind.
    let aside = desk.after(&format!(
        "right left left left enter o {}",
        drag(MIDDLE, (300, 0))
    ));
    assert!(is(&aside, (1020, 400), POST) && is(&aside, (720, 400), SKY));
    // Down shows more of the sky.
    let up = desk.after(&format!(
        "right left left left enter o {}",
        drag((400, 300), (0, 300))
    ));
    assert!(is(&up, (400, 600), SKY));
    // With ⌥, the world rolls: a quarter clockwise, and the sky is on the right.
    let rolled = desk.after("right left left left enter o alt-drag:720,235>920,435");
    assert!(is(&rolled, (1300, 435), SKY) && is(&rolled, (200, 435), GRASS));
    // A scroll goes closer, until there's only the post.
    let closer = desk.after("right left left left enter o scroll:720,435>0,300");
    assert!(is(&closer, (600, 435), POST) && is(&closer, (840, 435), POST));
    for leave in ["o", "escape"] {
        let back = desk.after(&format!("right left left left enter o {leave}"));
        assert!(is(&back, (300, 300), SKY) && is(&back, (300, 130), at(&flat, (300, 130))));
    }
}

#[test]
fn from_far_above_it_is_a_planet() {
    let desk = meadow("planet");
    let planet = desk.after("right left left left enter shift-o");
    assert!(is(&planet, MIDDLE, GRASS));
    for (x, y) in [(200, 435), (1300, 435), (400, 120), (1100, 780)] {
        assert!(is(&planet, (x, y), SKY));
    }
    // What's ahead stands on top of it. It turns with the mouse: now that's on the right.
    assert!(is(&planet, (720, 230), POST));
    let turned = desk.after(&format!(
        "right left left left enter shift-o {}",
        drag((720, 235), (200, 200))
    ));
    assert!(is(&turned, (925, 435), POST) && is(&turned, (720, 230), SKY));
    // Down to the ground again.
    let landed = desk.after("right left left left enter shift-o shift-o");
    assert!(is(&landed, MIDDLE, POST) && is(&landed, BELOW, GRASS));
    // The next one is a planet, too. An ordinary photo isn't, and says so.
    let next = desk.after("right left left left enter shift-o right");
    assert!(is(&next, MIDDLE, SKY) && is(&next, (200, 435), GRASS));
    let plain = desk.after("right left left left enter shift-o right right");
    assert_eq!(plain, desk.after("right left left left enter right right"));
}

#[test]
fn a_planet_can_be_edited() {
    let desk = meadow("planet-edit");
    let before = desk.after("right left left left enter e shift-o");
    let middle = (574, 435);
    assert!(is(&before, middle, GRASS));
    let after = desk.after(&format!(
        "right left left left enter e shift-o {}",
        drag(crate::EXPOSURE, (44, 0))
    ));
    let (dark, light) = (at(&before, middle), at(&after, middle));
    assert!(light[1] > dark[1] + 25, "{dark:?} {light:?}");
}

#[test]
fn one_lens_that_looked_up_has_a_ground_as_well() {
    let desk = meadow("dome");
    let photos = desk.dir.join("photos");
    // The horizon is a circle around the sky, and the corners are black.
    let picture = RgbImage::from_fn(1024, 1024, |x, y| {
        let away = (x as f32 - 511.5).hypot(y as f32 - 511.5) / 1024.0;
        Rgb(match away {
            _ if away > 0.54 => [0; 3],
            _ if away > 0.371 => GRASS,
            _ => SKY,
        })
    });
    fs::remove_file(photos.join("2026-03-09_10-00-00_000.insp")).unwrap();
    let photo = photos.join("2026-03-09_10-00-00_000.jpg");
    picture.save_with_format(photo, ImageFormat::Jpeg).unwrap();
    let ahead = desk.after("right left left left enter o");
    assert!(is(&ahead, (200, 100), SKY) && is(&ahead, MIDDLE, SKY) && is(&ahead, BELOW, GRASS));
    let planet = desk.after("right left left left enter shift-o");
    assert!(is(&planet, (200, 435), SKY) && is(&planet, (720, 290), GRASS));
    // Nobody saw what's in the middle. It's green there, too, and darker.
    let middle = at(&planet, MIDDLE);
    assert!(
        middle[1] > middle[0] + 15 && middle[1] > 50 && middle[1] < 120,
        "{middle:?}"
    );
}
