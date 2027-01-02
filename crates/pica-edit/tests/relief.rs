//! Looks at pictures with depth from somewhere else, and at the pixels that come back.

use pica_edit::{Depth, Developer, Edit, Gpu, Pixels, Place, Relief, View};
use std::sync::LazyLock;

static DEVELOPER: LazyLock<Developer> =
    LazyLock::new(|| Developer::new(&Gpu::new().unwrap(), wgpu::TextureFormat::Rgba8UnormSrgb));

const SIZE: (u32, u32) = (600, 400);
/// What's in front: its left, top, right and bottom.
const CARD: [u32; 4] = [220, 120, 380, 280];

fn is_card(x: u32, y: u32) -> bool {
    let [left, top, right, bottom] = CARD;
    (left..right).contains(&x) && (top..bottom).contains(&y)
}

/// A red card in front of a green wall that has a blue stripe on it.
fn picture() -> Pixels {
    Pixels::from_fn(SIZE.0, SIZE.1, |x, y| match is_card(x, y) {
        true => [220, 30, 30],
        false if (100..110).contains(&x) => [30, 60, 220],
        false => [40, 160, 60],
    })
}

/// How near that is. A model sees less than what's in a photo.
fn depth() -> Depth {
    const PART: u32 = 8;
    let (width, height) = (SIZE.0 / PART, SIZE.1 / PART);
    let near = |at: u32| is_card(at % width * PART + 4, at / width * PART + 4) as u8 as f32;
    Depth::new((width, height), (0..width * height).map(near).collect()).unwrap()
}

fn relief(edit: &Edit) -> Relief {
    let original = DEVELOPER.load(&picture()).unwrap();
    let mut print = DEVELOPER.print(&original);
    let relief = DEVELOPER.relief(&mut print, edit, &depth(), 4000);
    relief.unwrap()
}

fn seen(relief: &Relief, place: Place, view: View) -> Pixels {
    let draw = |pass: &mut wgpu::RenderPass| DEVELOPER.draw_relief(pass, relief, 0, place, view);
    DEVELOPER.picture(place.target, draw).unwrap()
}

fn all() -> Place {
    Place::all(SIZE.0, SIZE.1)
}

/// The first and the last in a line of pixels that has this as its strongest color.
fn reach(picture: &Pixels, y: u32, color: usize) -> (u32, u32) {
    let is = |x: &u32| {
        let all = picture.at(*x, y);
        (0..3).all(|other| other == color || all[other] + 40 < all[color])
    };
    let mut all = (0..picture.width).filter(is);
    let first = all.next().expect("there's some of it");
    (first, all.next_back().unwrap_or(first))
}

#[test]
fn from_the_front_it_is_the_photo() {
    let (picture, relief) = (picture(), relief(&Edit::default()));
    assert_eq!(relief.longest(), 600);
    for pivot in [0.0, 0.6] {
        let view = View {
            pivot,
            ..View::default()
        };
        let seen = seen(&relief, all(), view);
        let pairs = picture.rgba.iter().zip(&seen.rgba);
        let most = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(most <= 2, "{most}");
    }
}

#[test]
fn what_is_near_moves_further() {
    let relief = relief(&Edit::default());
    for (aside, pivot) in [(0.05, 0.5), (-0.05, 0.5), (0.05, 0.0), (0.05, 1.0)] {
        let view = View {
            aside: [aside, 0.0],
            pivot,
            ..View::default()
        };
        let seen = seen(&relief, all(), view);
        // Somebody who goes to the right sees the near further to the left.
        let card = -aside * (1.0 - pivot) * 600.0;
        let wall = aside * pivot * 600.0;
        let near = |a: u32, b: f32, by: f32| (a as f32 - b).abs() <= by;
        let (left, right) = reach(&seen, 200, 0);
        // Things are a few pixels wider, as they're never cut out that well.
        assert!(near(left, 220.0 + card, 2.0), "{aside} {pivot}: {left}");
        assert!(near(right, 379.0 + card, 2.0), "{aside} {pivot}: {right}");
        let (left, right) = reach(&seen, 200, 2);
        assert!(near(left, 100.0 + wall, 1.5), "{aside} {pivot}: {left}");
        assert!(near(right, 109.0 + wall, 1.5), "{aside} {pivot}: {right}");
        // Where the card was, there's more of the wall, all over its edge.
        for y in [130, 200, 270] {
            let count = (0..600).filter(|x| {
                let [red, green, blue] = seen.at(*x, y);
                let is_wall = green > 130 && red < 70;
                !is_wall && red < 170 && blue < 170
            });
            let count = count.count();
            assert!(count <= 6, "{aside} {pivot} {y}: {count}");
        }
    }
}

#[test]
fn what_is_near_grows_when_somebody_comes_closer() {
    let relief = relief(&Edit::default());
    let view = View {
        aside: [0.0, 0.05],
        closer: 0.1,
        ..View::default()
    };
    let seen = seen(&relief, all(), view);
    let (left, right) = reach(&seen, 180, 0);
    assert!((right - left).abs_diff(177) <= 4, "{left} to {right}");
    // Up, too: 20 pixels of 400, and a bit more as it's larger.
    let column = |y: &u32| seen.at(300, *y)[0] > 150;
    let top = (0..SIZE.1).find(column).unwrap();
    assert!(top.abs_diff(120 - 9 - 22) <= 3, "{top}");
}

#[test]
fn it_goes_into_its_place_and_can_be_a_part() {
    let relief = relief(&Edit::default());
    let place = Place {
        part: 0.25,
        ..Place::new([-50.0, 20.0, 300.0, 200.0], (200, 300))
    };
    let seen = seen(&relief, place, View::default());
    // A quarter of the light: 220 is 0.72 of it.
    let [red, ..] = seen.at(100, 120);
    assert!(red.abs_diff(119) <= 3, "{red}");
    // The stripe is at -50 + 100 / 2.
    assert!(reach(&seen, 120, 2).0 <= 2);
}

#[test]
fn it_has_the_edit_of_the_photo() {
    let mut edit = Edit::default();
    edit.frame.turns = 1;
    let original = DEVELOPER.load(&picture()).unwrap();
    let mut print = DEVELOPER.print(&original);
    // Depths are those of the photo as it looks.
    let flat = Depth::new((40, 60), vec![0.0; 2400]).unwrap();
    let relief = DEVELOPER.relief(&mut print, &edit, &flat, 300).unwrap();
    assert_eq!(relief.longest(), 300);
    let turned = seen(&relief, Place::all(200, 300), View::default());
    // The stripe goes across now.
    let blue = |y: &u32| turned.at(20, *y)[2] > 150;
    let rows: Vec<u32> = (0..300).filter(blue).collect();
    assert!((4..=6).contains(&rows.len()), "{rows:?}");
    assert!(turned.at(100, 150)[0] > 180);
}

#[test]
fn somebody_can_go_around_it() {
    let relief = relief(&Edit::default());
    let size = [SIZE.0 as f32, SIZE.1 as f32];
    for turn in [[0.2, 0.0], [-0.2, 0.0], [0.15, -0.1]] {
        let view = View {
            turn,
            around: [0.5, 0.5],
            thick: 0.3,
            pivot: 1.0,
            ..View::default()
        };
        // What's on the screen is what the same numbers say here.
        let seen = seen(&relief, all(), view);
        let shown = |place: u32, y: u32, near: f32| {
            let at = [place as f32 + 0.5, y as f32 + 0.5];
            let at = view.sight([at[0] / size[0], at[1] / size[1]], size, near);
            at[0] * size[0]
        };
        for y in [60, 200, 340] {
            let (left, right) = reach(&seen, y, 2);
            let (left, right) = (shown(left, y, 0.0), shown(right, y, 0.0));
            assert!((left - 100.5).abs() < 1.5, "{turn:?} {y}: {left}");
            assert!((right - 109.5).abs() < 1.5, "{turn:?} {y}: {right}");
        }
        let (left, right) = reach(&seen, 200, 0);
        let (from, to) = (shown(left, 200, 1.0), shown(right, 200, 1.0));
        assert!(
            (from - 220.0).abs() < 3.0 && (to - 380.0).abs() < 3.0,
            "{from} {to}"
        );
        // The side that's further away is less high. The card is as far to both sides.
        let high = |x: u32| (0..SIZE.1).filter(|y| seen.at(x, *y)[0] > 150).count() as i32;
        let taller = high(left + 12) - high(right - 12);
        assert!(taller * turn[0].signum() as i32 > 2, "{turn:?}: {taller}");
    }
}

#[test]
fn it_can_end_at_its_edges() {
    let relief = relief(&Edit::default());
    // With room around it, for the corners that come nearer.
    let long = [SIZE.0 as f32 * 0.7, SIZE.1 as f32 * 0.7];
    let place = Place {
        part: 0.5,
        ..Place::new([90.0, 60.0, long[0], long[1]], SIZE)
    };
    for (turn, rim) in [([0.3, 0.0], 0.0), ([-0.3, 0.1], 0.5), ([0.0, -0.2], 1.0)] {
        let view = View {
            turn,
            around: [0.5, 0.5],
            thick: 0.3,
            pivot: 0.6,
            framed: 1.0,
            rim,
            ..View::default()
        };
        // In front of the whole photo, with half of the light. So it's darker where it is.
        let draw = |pass: &mut wgpu::RenderPass| {
            DEVELOPER.draw_relief(pass, &relief, 0, all(), View::default());
            DEVELOPER.draw_relief(pass, &relief, 1, place, view);
        };
        let seen = DEVELOPER.picture(SIZE, draw).unwrap();
        let light = |at: [f32; 2]| {
            let shown = view.shown(at, long, rim);
            let back = view.sight(shown, long, rim);
            let off = [0, 1].map(|i| (back[i] - at[i]).abs());
            assert!(
                off[0].max(off[1]) < 1e-3,
                "{at:?} is at {shown:?}: {back:?}"
            );
            let (x, y) = (90.0 + shown[0] * long[0], 60.0 + shown[1] * long[1]);
            let most = seen.at(x as u32, y as u32).into_iter().max();
            most.unwrap()
        };
        for along in [0.0, 0.2, 0.5, 0.8, 1.0] {
            for side in 0..4 {
                // Just inside of an edge, and just outside.
                let [inside, outside] = [0.01, -0.01].map(|by: f32| {
                    let along = along * (1.0 - 2.0 * by) + by;
                    let across = if side % 2 == 0 { by } else { 1.0 - by };
                    light(if side < 2 {
                        [across, along]
                    } else {
                        [along, across]
                    })
                });
                let is = inside < 130 && outside > 155;
                assert!(is, "{turn:?} {side} {along}: {inside} and {outside}");
            }
        }
    }
}
