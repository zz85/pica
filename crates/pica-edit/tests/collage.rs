//! Makes small collages on the GPU and looks at the pixels that come back.

use pica_edit::{
    Developer, Edit, Gpu, Pixels, Slider,
    collage::{Border, Captions, Design, Kind, Layout, Part, Photo, Piece},
    paper::Words,
};
use std::{cell::RefCell, sync::LazyLock};

static DEVELOPER: LazyLock<Developer> =
    LazyLock::new(|| Developer::new(&Gpu::new().unwrap(), wgpu::TextureFormat::Rgba8UnormSrgb));

const RED: [u8; 3] = [200, 40, 30];
const BLUE: [u8; 3] = [30, 60, 190];
const LONGEST: u32 = 600;

fn flat(color: [u8; 3]) -> Pixels {
    Pixels::from_fn(300, 200, |_, _| color)
}

fn make(
    design: &Design,
    pieces: &[(usize, Piece)],
    title: Option<&Words>,
    photos: &[Pixels],
) -> Pixels {
    let edits = vec![Edit::default(); photos.len()];
    make_with(design, pieces, (title, &[]), photos, &edits)
}

fn make_with(
    design: &Design,
    pieces: &[(usize, Piece)],
    (title, captions): (Option<&Words>, &[(usize, Words)]),
    photos: &[Pixels],
    edits: &[Edit],
) -> Pixels {
    let open = |photo: usize, _| {
        let original = DEVELOPER.load(&photos[photo])?;
        Ok((original, edits[photo].clone()))
    };
    DEVELOPER
        .collage(design, pieces, LONGEST, (title, captions), open)
        .unwrap()
}

fn close(a: [u8; 3], b: [u8; 3], by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
}

/// The color at a place on the page.
fn at(picture: &Pixels, x: f64, y: f64) -> [u8; 3] {
    let pixel = |v: f64| (v * LONGEST as f64) as u32;
    picture.at(pixel(x), pixel(y))
}

fn piece(area: [f64; 4]) -> Piece {
    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    Piece {
        part: Part::ALL,
        ..Piece::new(area, &photo)
    }
}

#[test]
fn photos_next_to_each_other_leave_no_line() {
    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    for kind in [Kind::Mosaic, Kind::Grid] {
        for count in [3, 7] {
            let design = Design {
                kind,
                space: 0.0,
                ..Design::default()
            };
            let photos = vec![photo; count];
            let pieces = Layout::new(&photos, &design, 1).pieces(&photos, &design);
            let made = make(&design, &pieces, None, &vec![flat(BLUE); count]);
            assert_eq!((made.width, made.height), (LONGEST, 400));
            for y in 0..made.height {
                for x in 0..made.width {
                    let color = made.at(x, y);
                    assert!(close(color, BLUE, 1), "{kind:?} {count}: {x},{y} {color:?}");
                }
            }
        }
    }
}

#[test]
fn space_and_round_corners_show_the_page() {
    let design = Design {
        paper: [240, 230, 210],
        ..Design::default()
    };
    let pieces = [
        (0, piece([0.1, 0.1, 0.4, 0.4])),
        (1, piece([0.6, 0.1, 0.3, 0.4])),
    ]
    .map(|(photo, piece)| {
        (
            photo,
            Piece {
                round: 0.06,
                ..piece
            },
        )
    });
    let made = make(&design, &pieces, None, &[flat(RED), flat(BLUE)]);
    for (x, y, wanted) in [
        (0.05, 0.05, design.paper),
        (0.55, 0.3, design.paper),
        (0.3, 0.3, RED),
        (0.75, 0.3, BLUE),
        // In the corner, and just inside of the rounded one.
        (0.105, 0.105, design.paper),
        (0.125, 0.125, RED),
        (0.3, 0.102, RED),
    ] {
        let color = at(&made, x, y);
        assert!(close(color, wanted, 2), "{x},{y}: {color:?}");
    }
}

#[test]
fn only_a_part_of_a_photo_is_seen_as_it_looks_in_the_photo() {
    // Red on the left, blue on the right, and darker further down.
    let photo = Pixels::from_fn(900, 600, |x, y| {
        let color = if x < 450 { RED } else { BLUE };
        color.map(|v| (v as u32 * (1200 - y) / 1200) as u8)
    });
    let part = Part {
        x: 0.4,
        y: 0.5,
        width: 0.4,
        height: 0.4,
    };
    let seen = |edit: &Edit, part: Part| {
        let whole = Piece {
            part,
            ..piece([0.0, 0.0, 0.9, 0.6])
        };
        let (photos, edits) = ([photo.clone()], [edit.clone()]);
        make_with(
            &Design::default(),
            &[(0, whole)],
            (None, &[]),
            &photos,
            &edits,
        )
    };
    let mut vignette = Edit::default();
    vignette.adjust.set(Slider::VIGNETTE, 1.0);
    for edit in [Edit::default(), vignette] {
        let (whole, cropped) = (seen(&edit, Part::ALL), seen(&edit, part));
        for (x, y) in [(0.1, 0.1), (0.2, 0.9), (0.3, 0.5), (0.7, 0.2), (0.95, 0.95)] {
            let (in_x, in_y) = (part.x + x * part.width, part.y + y * part.height);
            let (a, b) = (
                at(&whole, in_x * 0.9, in_y * 0.6),
                at(&cropped, x * 0.9, y * 0.6),
            );
            assert!(close(a, b, 3), "{x},{y}: {a:?} {b:?}");
        }
    }
}

#[test]
fn prints_on_a_pile_are_turned_and_have_a_frame_and_a_shadow() {
    let design = Design {
        kind: Kind::Pile,
        paper: [120; 3],
        ..Design::default()
    };
    let turned = Piece {
        turn: 0.5,
        frame: 0.02,
        shadow: 0.022,
        ..piece([0.3, 0.2, 0.4, 0.28])
    };
    // The one below is hidden where they overlap.
    let below = Piece {
        frame: 0.02,
        shadow: 0.022,
        ..piece([0.05, 0.2, 0.4, 0.28])
    };
    let made = make(
        &design,
        &[(1, below), (0, turned)],
        None,
        &[flat(RED), flat(BLUE)],
    );
    // A place on the turned one, seen from its middle.
    let on = |x: f64, y: f64| {
        let (sin, cos) = turned.turn.sin_cos();
        at(&made, 0.5 + cos * x - sin * y, 0.34 + sin * x + cos * y)
    };
    assert!(close(on(0.0, 0.0), RED, 2));
    for (x, y) in [(0.175, 0.115), (-0.175, 0.115), (-0.175, -0.115)] {
        assert!(close(on(x, y), RED, 2), "{x},{y}: {:?}", on(x, y));
        // Just outside of the photo is white all around, and further out it's dark.
        let (out_x, out_y) = (x + 0.015 * x.signum(), y + 0.015 * y.signum());
        assert!(on(out_x, out_y).iter().all(|v| *v > 240), "{x},{y}");
    }
    let shadow = on(0.1, 0.148);
    assert!(shadow[0] < 112, "{shadow:?}");
    assert!(close(at(&made, 0.95, 0.05), design.paper, 1));
    assert!(close(at(&made, 0.15, 0.3), BLUE, 2));
}

#[test]
fn a_title_is_as_sharp_as_it_was_written() {
    let design = Design {
        title: "|||".into(),
        ..Design::default()
    };
    // Every other column is ink.
    let title = Words {
        width: 60,
        height: 20,
        pixels: (0..1200)
            .map(|i| if i % 2 == 0 { 255 } else { 0 })
            .collect(),
    };
    let made = make(&design, &[], Some(&title), &[]);
    let [x, y, ..] = design.title_place().map(|v| v * LONGEST as f64);
    let (left, top) = ((x - 30.0).round() as u32, (y - 10.0).round() as u32);
    for (dx, dy) in [(0, 0), (58, 19), (30, 10)] {
        assert_eq!(made.at(left + dx, top + dy), [28; 3]);
        assert_eq!(made.at(left + dx + 1, top + dy), [255; 3]);
    }
    assert_eq!(made.at(left + 30, top - 2), [255; 3]);
    // On a dark page, words are light.
    let dark = Design {
        paper: [20; 3],
        ..design
    };
    let made = make(&dark, &[], Some(&title), &[]);
    assert_eq!(made.at(left, top), [240; 3]);
}

#[test]
fn photos_are_opened_as_large_as_they_are_needed() {
    let small = Piece {
        part: Part {
            width: 0.5,
            ..Part::ALL
        },
        ..piece([0.0, 0.0, 0.25, 0.3])
    };
    let asked = RefCell::new(Vec::new());
    let open = |photo: usize, longest: u32| {
        asked.borrow_mut().push((photo, longest));
        Ok((DEVELOPER.load(&flat(RED))?, Edit::default()))
    };
    let pieces = [(4, small), (2, piece([0.5, 0.0, 0.5, 0.3]))];
    let design = Design::default();
    DEVELOPER
        .collage(&design, &pieces, LONGEST, (None, &[]), open)
        .unwrap();
    // Twice as wide as what's seen, and half as much again.
    assert_eq!(asked.into_inner(), [(4, 450), (2, 450)]);
    // What can't be opened isn't left out quietly.
    let broken = |_, _| anyhow::bail!("broken");
    assert!(
        DEVELOPER
            .collage(&design, &pieces, LONGEST, (None, &[]), broken)
            .is_err()
    );
}

/// Words that are one black box.
fn block(width: u32, height: u32) -> Words {
    Words {
        width,
        height,
        pixels: vec![255; (width * height) as usize],
    }
}

#[test]
fn a_polaroid_has_its_words_below_the_photo_however_it_is_turned() {
    let design = Design {
        kind: Kind::Pile,
        border: Some(Border::Polaroid),
        captions: Some(Captions::Date),
        shadow: Some(false),
        ..Design::default()
    };
    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    let mut layout = Layout::new(&[photo], &design, 0);
    for turn in [0.0, 0.7, -2.0] {
        layout.adjust(0, (1.0, turn), &[photo], &design);
        let pieces = layout.pieces(&[photo], &design);
        let piece = pieces[0].1;
        let [_, _, width, height] = piece.caption().unwrap().map(|v| v * LONGEST as f64);
        let words = [(0, block((width / 2.0) as u32, height as u32))];
        let (photos, edits) = ([flat(BLUE)], [Edit::default()]);
        let made = make_with(&design, &pieces, (None, &words), &photos, &edits);
        // A place on it, seen from its middle.
        let on = |x: f64, y: f64| {
            let (sin, cos) = turn.sin_cos();
            at(
                &made,
                piece.x + cos * x - sin * y,
                piece.y + sin * x + cos * y,
            )
        };
        let (bottom, down) = (piece.height / 2.0, piece.words[0]);
        assert!(on(0.0, down)[0] < 70, "{turn}: {:?}", on(0.0, down));
        let half = width / 4.0 / LONGEST as f64;
        assert!(on(half - 0.01, down)[0] < 70 && on(0.01 - half, down)[0] < 70);
        for (x, y) in [
            (half + 0.012, down),
            (0.0, bottom - 0.006),
            (0.0, 0.004 - bottom),
        ] {
            assert!(
                on(x, y).iter().all(|v| *v > 240),
                "{turn} {x},{y}: {:?}",
                on(x, y)
            );
        }
        let [x, y, ..] = piece.inside();
        assert!(close(at(&made, x, y), BLUE, 2), "{turn}");
    }
}

#[test]
fn each_photo_has_its_own_words() {
    let design = Design {
        kind: Kind::Sheet,
        title: "All of them".into(),
        ..Design::default()
    };
    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    let photos = [photo; 5];
    let pieces = Layout::new(&photos, &design, 0).pieces(&photos, &design);
    // Each is wider than the one before.
    let wide = |photo: usize| 10 + 12 * photo as u32;
    let tall = pieces[0].1.caption().unwrap()[3] * LONGEST as f64;
    let words = (0..4).map(|photo| (photo, block(wide(photo), tall as u32)));
    let words: Vec<(usize, Words)> = words.collect();
    let title = block(200, 20);
    let edits = vec![Edit::default(); 5];
    let made = make_with(
        &design,
        &pieces,
        (Some(&title), &words),
        &vec![flat(RED); 5],
        &edits,
    );
    for (photo, piece) in &pieces {
        let [x, y, ..] = piece.caption().unwrap().map(|v| v * LONGEST as f64);
        let row = (0..made.width).filter(|at| (*at as f64 - x).abs() < 45.0);
        let ink = row.filter(|at| made.at(*at, y as u32)[0] < 100).count() as u32;
        // The last has none.
        let wanted = if *photo < 4 { wide(*photo) } else { 0 };
        assert_eq!(ink, wanted, "{photo}");
    }
    let [x, y, ..] = design.title_place();
    assert_eq!(at(&made, x + 0.16, y), [28; 3]);
    assert_eq!(at(&made, x + 0.17, y), [255; 3]);
}

#[test]
fn a_photo_can_be_the_background() {
    let design = Design {
        backdrop: true,
        title: "Words".into(),
        ..Design::default()
    };
    let wide = Photo {
        shape: 3.0,
        subject: None,
    };
    // Its left and right are cut off, because the page isn't that wide.
    let photo = Pixels::from_fn(
        600,
        200,
        |x, _| {
            if (140..460).contains(&x) { BLUE } else { RED }
        },
    );
    let pieces = [
        (1, Piece::backdrop(&wide, &design)),
        (0, piece([0.4, 0.2, 0.2, 0.2])),
    ];
    let title = block(100, 20);
    let made = make(&design, &pieces, Some(&title), &[flat(RED), photo]);
    for (x, y) in [(0.003, 0.003), (0.997, 0.66), (0.5, 0.1), (0.7, 0.3)] {
        assert!(
            close(at(&made, x, y), BLUE, 2),
            "{x},{y}: {:?}",
            at(&made, x, y)
        );
    }
    assert!(close(at(&made, 0.5, 0.3), RED, 2));
    // Words are light, and there's something dark below them.
    let [x, y, ..] = design
        .title_place()
        .map(|v| (v * LONGEST as f64).round() as u32);
    assert_eq!(made.at(x, y), [240; 3]);
    let edge = made.at(x, y + 10);
    assert!(edge[2] < BLUE[2] - 30, "{edge:?}");
}
