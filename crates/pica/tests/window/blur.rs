//! Blur for what isn't in focus. The model is only pretend: what's lighter is nearer.

use super::*;

/// A photo's panel, with a dark wall on the left and something lighter in front of it on the
/// right. Both have stripes.
fn desk(name: &str) -> Desk {
    let (desk, photos) = Desk::empty(name);
    let picture = RgbImage::from_fn(1200, 800, |x, _| {
        let light = (x / 15 % 2 * 50) as u8;
        Rgb([if x < 600 { 20 + light } else { 190 + light }; 3])
    });
    let path = photos.join("2026-03-01_10-00-00_000.jpg");
    picture.save(path).unwrap();
    desk
}

/// How much lighter one stripe is than the next, on the wall and in front of it.
fn stripes(picture: &RgbaImage) -> [u8; 2] {
    [250, 850].map(|from| {
        let light = (from..from + 60).map(|x| at(picture, (x, 435))[1]);
        light.clone().max().unwrap() - light.min().unwrap()
    })
}

fn is_wall_sharp(picture: &RgbaImage) -> bool {
    let [wall, front] = stripes(picture);
    assert!(
        wall.min(front) < 20 && wall.max(front) > 35,
        "{wall} {front}"
    );
    wall > front
}

/// The sliders, once the key has brought them into view.
const BLUR: (u32, u32) = (1168, 812);
const FOCUS: (u32, u32) = (1293, 848);
const OPEN: &str = "right enter e";

#[test]
fn a_click_says_what_is_in_focus() {
    let desk = desk("blur");
    let edit = || {
        let library = desk.remembers(1);
        let photo = library.view().photos[0];
        library.edit(photo).as_deref().cloned()
    };
    let value = |slider: Slider| edit().unwrap().adjust.get(slider);
    // It asks for the model first, and no means no.
    let asked = desk.after(&format!("{OPEN} shift-f"));
    assert!(near(at(&asked, (720, 400)), [0x24; 3]), "no question");
    let plain = desk.after(&format!("{OPEN} shift-f escape click:300,435 wait:1"));
    assert!(stripes(&plain).iter().all(|all| *all > 40));
    assert!(!desk.dir.join("library/models").exists() && edit().is_none());

    // After a yes, the next click is for that. What's there is in focus.
    let back = desk.after(&format!("{OPEN} shift-f enter click:300,435 wait:2"));
    assert!(is_wall_sharp(&back));
    assert!(value(Slider::BLUR) > 0.3 && value(Slider::FOCUS) < -0.5);
    // That lasts, and so does what the next click says.
    assert!(is_wall_sharp(&desk.after(OPEN)));
    let front = desk.after(&format!("{OPEN} shift-f wait:1 click:850,435"));
    assert!(!is_wall_sharp(&front) && value(Slider::FOCUS) > -0.4);
    // It follows the mouse, which is one change.
    let back = desk.after(&format!("{OPEN} shift-f wait:1 drag:850,435>300,435"));
    assert!(is_wall_sharp(&back));
    let undone = desk.after(&format!(
        "{OPEN} shift-f wait:1 drag:300,435>850,435 escape cmd-z"
    ));
    assert!(is_wall_sharp(&undone));

    // Once somebody is done, a click is only a click.
    let focus = value(Slider::FOCUS);
    desk.after(&format!("{OPEN} shift-f wait:1 shift-f click:850,435"));
    desk.after(&format!("{OPEN} shift-f wait:1 escape click:850,435"));
    assert_eq!(value(Slider::FOCUS), focus);
}

#[test]
fn the_sliders_blur_what_the_photo_is_not_about() {
    let desk = desk("blur-sliders");
    desk.after(&format!("{OPEN} shift-f enter wait:1"));
    // Without a click, what's in front is in focus.
    let (more, back) = (drag(BLUR, (150, 0)), drag(FOCUS, (-125, 0)));
    let begin = format!("{OPEN} shift-f shift-f wait:1");
    let front = desk.after(&format!("{begin} {more} wait:1"));
    assert!(!is_wall_sharp(&front));
    let behind = desk.after(&format!("{begin} {back} wait:1"));
    assert!(is_wall_sharp(&behind));
    // The original can be seen next to it, and none of it's left after a reset.
    let original = desk.after(&format!("{OPEN} \\"));
    assert!(stripes(&original).iter().all(|all| *all > 40));
    let plain = desk.after(&format!("{OPEN} cmd-backspace wait:1"));
    assert!(stripes(&plain).iter().all(|all| *all > 40), "not reset");
}
