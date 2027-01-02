//! Blurs pictures whose depth is known, and looks at the pixels that come back.

use pica_edit::{Depth, Developer, Edit, Gpu, Pixels, Place, Scene, Slider};
use std::sync::LazyLock;

static DEVELOPER: LazyLock<Developer> =
    LazyLock::new(|| Developer::new(&Gpu::new().unwrap(), wgpu::TextureFormat::Rgba8UnormSrgb));

const SIZE: (u32, u32) = (600, 400);
/// What's in front: its left, top, right and bottom.
const CARD: [u32; 4] = [200, 120, 400, 280];
/// How wide the stripes are, in pixels.
const STRIPE: u32 = 10;

fn is_card(x: u32, y: u32) -> bool {
    let [left, top, right, bottom] = CARD;
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

/// A card with red stripes in front of a wall with green ones.
fn picture() -> Pixels {
    Pixels::from_fn(SIZE.0, SIZE.1, |x, y| {
        let light = (x / STRIPE).is_multiple_of(2);
        match (is_card(x, y), light) {
            (true, true) => [200, 40, 40],
            (true, false) => [90, 10, 10],
            (false, true) => [40, 180, 40],
            (false, false) => [10, 70, 10],
        }
    })
}

/// How near that is, with the card in focus. A model sees less than what's in a photo.
fn scene() -> Scene {
    const PART: u32 = 8;
    let (width, height) = (SIZE.0 / PART, SIZE.1 / PART);
    let near = |at: u32| match is_card(at % width * PART + 4, at / width * PART + 4) {
        true => 0.8,
        false => 0.1,
    };
    let near = (0..width * height).map(near).collect();
    Scene {
        depth: Depth {
            width,
            height,
            near,
        },
        subject: 0.8,
    }
}

fn edit(blur: f32, focus: f32) -> Edit {
    let mut edit = Edit::default();
    edit.adjust.set(Slider::BLUR, blur);
    edit.adjust.set(Slider::FOCUS, focus);
    edit
}

fn develop_at(edit: &Edit, size: (u32, u32)) -> Pixels {
    let mut original = DEVELOPER.load(&picture()).unwrap();
    DEVELOPER.sound(&mut original, &scene());
    DEVELOPER.develop(&original, edit, size).unwrap()
}

/// How much brighter one stripe is than the next, for a color, from 0 to 1 for what it was.
fn stripes(pixels: &Pixels, y: u32, from: u32, color: usize) -> f32 {
    let part = pixels.width as f32 / SIZE.0 as f32;
    let at = |x: u32| {
        let at = |x: u32| (x as f32 * part) as u32;
        pixels.at(at(x), at(y))[color] as f32
    };
    let middle = from + STRIPE / 2;
    let light = at(middle) + at(middle + 2 * STRIPE);
    let dark = at(middle + STRIPE) + at(middle + 3 * STRIPE);
    (light - dark) / 220.0
}

#[test]
fn what_is_behind_gets_blurred() {
    let (plain, blurred) = (picture(), develop_at(&edit(1.0, 0.0), SIZE));
    let card = |picture: &Pixels| stripes(picture, 200, 280, 0);
    let wall = |picture: &Pixels| stripes(picture, 200, 60, 1);
    assert!(card(&plain) > 0.95 && wall(&plain) > 0.95);
    // What's in focus stays exactly as it was.
    for (x, y) in [(300, 200), (225, 140), (375, 260)] {
        let (was, is) = (plain.at(x, y), blurred.at(x, y));
        let most = (0..3).map(|c| was[c].abs_diff(is[c])).max().unwrap();
        assert!(most <= 2, "{x} {y}: {was:?} {is:?}");
    }
    assert!(wall(&blurred) < 0.1, "{}", wall(&blurred));
    // Less blur leaves more of the stripes.
    let less = develop_at(&edit(0.4, 0.0), SIZE);
    let (less, more) = (wall(&less), wall(&blurred));
    assert!(less > more + 0.1 && less < 0.95, "{less} {more}");
    // And the wall is as bright as it was, as light only goes elsewhere.
    let mean = |picture: &Pixels| {
        let all = (20..180).map(|x| f64::from(picture.at(x, 200)[1]) / 255.0);
        all.map(|value| value.powf(2.2)).sum::<f64>() / 160.0
    };
    let (was, is) = (mean(&plain), mean(&blurred));
    assert!((was - is).abs() < 0.08 * was, "{was} {is}");
}

#[test]
fn nothing_in_focus_gets_over_its_edge() {
    let blurred = develop_at(&edit(1.0, 0.0), SIZE);
    for y in [150, 200, 250] {
        // A few pixels beside the card, there's nothing of its red.
        for x in [CARD[0] - 6, CARD[0] - 15, CARD[2] + 6, CARD[2] + 15] {
            let [red, green, _] = blurred.at(x, y);
            assert!(red < 60 && green > 90, "{x} {y}: {red} {green}");
        }
        // And a few pixels inside it, nothing of the wall's green.
        for x in [CARD[0] + 5, CARD[2] - 6] {
            let [red, green, _] = blurred.at(x, y);
            assert!(green < 60 && red > 80, "{x} {y}: {red} {green}");
        }
    }
}

#[test]
fn something_else_can_be_in_focus() {
    let scene = scene();
    // All the way to the back, and where the wall is.
    for focus in [-1.0, scene.slider(0.1)] {
        let blurred = develop_at(&edit(1.0, focus), SIZE);
        let wall = stripes(&blurred, 200, 60, 1);
        assert!(wall > 0.9, "{focus}: {wall}");
        let card = stripes(&blurred, 200, 280, 0);
        assert!(card < 0.2, "{focus}: {card}");
        // What's blurred in front gets over its edge, onto what's sharp.
        let [red, ..] = blurred.at(CARD[0] - 6, 200);
        assert!(red > 60, "{focus}: {red}");
    }
    for near in [0.0, 0.1, 0.5, 0.8, 0.9, 1.0] {
        let again = scene.focus(scene.slider(near));
        assert!((again - near).abs() < 1e-5, "{near}: {again}");
    }
    assert_eq!(scene.slider(0.8), 0.0);
}

#[test]
fn without_blur_or_depth_it_is_the_photo() {
    let plain = develop_at(&Edit::default(), SIZE);
    // The focus alone changes nothing, and is no edit that anybody could see.
    assert!(develop_at(&edit(0.0, -1.0), SIZE).rgba == plain.rgba);
    assert!(!edit(0.0, -1.0).is_blurred() && edit(0.1, 0.0).is_blurred());
    let original = DEVELOPER.load(&picture()).unwrap();
    assert!(!original.is_sounded());
    let unknown = DEVELOPER.develop(&original, &edit(1.0, 0.0), SIZE).unwrap();
    assert!(unknown.rgba == plain.rgba);
}

#[test]
fn it_looks_the_same_in_every_size() {
    let edit = edit(0.3, 0.0);
    let (large, small) = (develop_at(&edit, SIZE), develop_at(&edit, (300, 200)));
    for (x, y) in [(30, 200), (150, 60), (186, 200), (300, 200), (414, 200)] {
        // All of a stripe and the next, as the edges between them are on other pixels.
        let mean = |picture: &Pixels, part: u32, color: usize| {
            let from = (x - STRIPE) / part;
            let count = 2 * STRIPE / part;
            let sum: u32 = (from..from + count)
                .map(|x| u32::from(picture.at(x, y / part)[color]))
                .sum();
            sum as f32 / count as f32
        };
        for color in 0..2 {
            let (a, b) = (mean(&large, 1, color), mean(&small, 2, color));
            assert!((a - b).abs() < 9.0, "{x} {y}: {a} {b}");
        }
    }
    // A turned photo has the same blur on the same things.
    let mut turned = edit;
    turned.frame.turns = 1;
    let turned = develop_at(&turned, (SIZE.1, SIZE.0));
    for (x, y) in [(30, 200), (186, 200), (300, 200), (150, 60)] {
        let (was, is) = (large.at(x, y), turned.at(SIZE.1 - 1 - y, x));
        let most = (0..3).map(|c| was[c].abs_diff(is[c])).max().unwrap();
        assert!(most <= 3, "{x} {y}: {was:?} {is:?}");
    }
}

#[test]
fn a_print_follows_every_change() {
    // A print that's drawn again and again, as on the screen.
    let mut original = DEVELOPER.load(&picture()).unwrap();
    DEVELOPER.sound(&mut original, &scene());
    let mut print = DEVELOPER.print(&original);
    let mut draw = |edit: &Edit| {
        let place = Place::all(SIZE.0, SIZE.1);
        let draw = |pass: &mut wgpu::RenderPass| DEVELOPER.draw(pass, &mut print, edit, place);
        DEVELOPER.picture(SIZE, draw).unwrap()
    };
    for (blur, focus) in [(0.5, 0.0), (1.0, 0.0), (1.0, -1.0), (0.0, 0.0), (1.0, 0.0)] {
        let edit = edit(blur, focus);
        let same = draw(&edit).rgba == develop_at(&edit, SIZE).rgba;
        assert!(same, "{blur} {focus}");
    }
    let mut gray = edit(1.0, 0.0);
    gray.adjust.set(Slider::SATURATION, -1.0);
    let picture = draw(&gray);
    let [red, green, blue] = picture.at(100, 200);
    assert!(red.abs_diff(green) <= 2 && green.abs_diff(blue) <= 2);
}
