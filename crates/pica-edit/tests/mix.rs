//! Mixes two pictures on the GPU and looks at the pixels that come back.

use pica_edit::{Developer, Edit, Gpu, Mix, Mixed, Pixels, Place, Plates};
use std::sync::LazyLock;

static DEVELOPER: LazyLock<Developer> =
    LazyLock::new(|| Developer::new(&Gpu::new().unwrap(), wgpu::TextureFormat::Rgba8UnormSrgb));

const WIDE: (u32, u32) = (300, 180);
const TALL: (u32, u32) = (120, 200);

fn every() -> impl Iterator<Item = Mix> {
    Mix::ALL.into_iter().chain([Mix::Plain])
}

/// Two pictures with something in every corner.
fn pictures((width, height): (u32, u32)) -> [Pixels; 2] {
    let light = |x: u32, y: u32| ((x / 12 + y / 12) % 2 * 60) as u8;
    let before = move |x: u32, y: u32| [180, light(x, y), (x * 200 / width) as u8];
    let after = move |x: u32, y: u32| [light(x, y), 170, (y * 200 / height) as u8];
    [
        Pixels::from_fn(width, height, before),
        Pixels::from_fn(width, height, after),
    ]
}

fn plates(size: (u32, u32), pictures: &[Pixels; 2]) -> Plates {
    let plates = DEVELOPER.plates(size).unwrap();
    for (after, picture) in [false, true].into_iter().zip(pictures) {
        let original = DEVELOPER.load(picture).unwrap();
        let mut print = DEVELOPER.print(&original);
        let place = Place::all(size.0, size.1);
        DEVELOPER.fill(&plates, after, |pass| {
            DEVELOPER.draw(pass, &mut print, &Edit::default(), place);
        });
    }
    plates
}

fn mixed(mix: Mix, progress: f32, back: bool) -> Mixed {
    Mixed {
        mix,
        progress,
        back,
        seed: 5.0,
        light: 1.0,
    }
}

fn all((width, height): (u32, u32)) -> [f32; 4] {
    [0.0, 0.0, width as f32, height as f32]
}

fn show(plates: &mut Plates, mixed: Mixed) -> Pixels {
    let size = plates.size();
    DEVELOPER.mix(plates, mixed, all(size));
    let draw = |pass: &mut wgpu::RenderPass| DEVELOPER.draw_mixed(pass, plates);
    DEVELOPER.picture(size, draw).unwrap()
}

/// The largest difference, and how large they are on average.
fn apart(a: &Pixels, b: &Pixels) -> (u8, f64) {
    let each = || a.rgba.iter().zip(&b.rgba).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = each().map(u64::from).sum();
    (each().max().unwrap(), sum as f64 / a.rgba.len() as f64)
}

#[test]
fn a_change_begins_and_ends_with_the_pictures_themselves() {
    for size in [WIDE, TALL] {
        let pictures = pictures(size);
        let mut plates = plates(size, &pictures);
        for (mix, back) in every().flat_map(|mix| [(mix, false), (mix, true)]) {
            for (progress, picture) in [(0.0, &pictures[0]), (1.0, &pictures[1])] {
                let (most, _) = apart(&show(&mut plates, mixed(mix, progress, back)), picture);
                assert!(
                    most <= 2,
                    "{mix:?} {size:?} back {back} at {progress}: {most}"
                );
            }
        }
    }
}

#[test]
fn there_is_no_jump_on_the_way() {
    const FRAMES: usize = 100;
    let pictures = pictures(WIDE);
    let mut plates = plates(WIDE, &pictures);
    let (_, whole) = apart(&pictures[0], &pictures[1]);
    for mix in every() {
        let mut last = pictures[0].clone();
        let (mut most, mut seen) = (0.0f64, 0);
        for frame in 0..=FRAMES {
            let now = show(&mut plates, mixed(mix, frame as f32 / FRAMES as f32, false));
            let (_, step) = apart(&last, &now);
            most = most.max(step / whole);
            let away = pictures.each_ref().map(|picture| apart(picture, &now).1);
            seen += (away.iter().all(|away| *away > 0.03 * whole)) as usize;
            last = now;
        }
        let limit = match mix {
            // Each copy comes out at once, but all of them together take their time.
            Mix::Photocopy => 1.0,
            // A few more of many small pictures aren't where the others were.
            Mix::Multitude => 0.5,
            _ => 0.2,
        };
        assert!(most < limit, "{mix:?} jumps by {most}");
        assert!(seen > FRAMES / 2, "{mix:?} can be seen in {seen} frames");
    }
}

/// With left and right swapped.
fn swapped(picture: &Pixels) -> Pixels {
    let (width, height) = (picture.width, picture.height);
    Pixels::from_fn(width, height, |x, y| picture.at(width - 1 - x, y))
}

#[test]
fn going_back_is_the_same_from_the_other_side() {
    let pictures = pictures(WIDE);
    let mut there = plates(WIDE, &pictures);
    let mut back = plates(WIDE, &pictures.each_ref().map(swapped));
    for mix in every() {
        let on = show(&mut there, mixed(mix, 0.45, false));
        let back = show(&mut back, mixed(mix, 0.45, true));
        let (_, apart) = apart(&swapped(&back), &on);
        assert!(apart < 0.6, "{mix:?} {apart}");
    }
}

#[test]
fn another_change_goes_on_from_what_is_there() {
    let pictures = pictures(WIDE);
    for mix in every() {
        let mut plates = plates(WIDE, &pictures);
        let half = show(&mut plates, mixed(mix, 0.5, true));
        DEVELOPER.keep(&mut plates);
        let kept = show(&mut plates, mixed(Mix::BookFlip, 0.0, false));
        let (most, _) = apart(&kept, &half);
        assert!(most <= 2, "{mix:?} {most}");
        // Where it's going is still there, too.
        let end = show(&mut plates, mixed(Mix::BookFlip, 1.0, false));
        assert!(apart(&end, &pictures[1]).0 <= 2);
    }
}

#[test]
fn it_stays_in_its_area_and_gets_dark() {
    const AREA: [f32; 4] = [0.0, 20.0, 300.0, 180.0];
    let pictures = pictures(WIDE);
    let mut plates = plates(WIDE, &pictures);
    for mix in every() {
        let dim = Mixed {
            light: 0.25,
            ..mixed(mix, 0.0, false)
        };
        DEVELOPER.mix(&mut plates, dim, AREA);
        let picture = DEVELOPER.picture((300, 200), |pass| {
            pass.set_scissor_rect(0, 20, 300, 180);
            DEVELOPER.draw_mixed(pass, &plates);
        });
        let picture = picture.unwrap();
        assert_eq!(picture.at(150, 19), [0; 3]);
        // A quarter of the light is about half of the tone.
        let (now, lit) = (picture.at(150, 120)[0], pictures[0].at(150, 100)[0]);
        assert!((90..=98).contains(&now) && lit == 180, "{mix:?} {now}");
    }
}

#[test]
fn a_narrow_photo_has_itself_behind_it() {
    // Red on the left, and green on the right.
    let photo = Pixels::from_fn(
        80,
        160,
        |x, _| {
            if x < 40 { [200, 0, 0] } else { [0, 200, 0] }
        },
    );
    let original = DEVELOPER.load(&photo).unwrap();
    let mut print = DEVELOPER.print(&original);
    let (edit, area) = (Edit::default(), all(WIDE));
    let backdrop = DEVELOPER.backdrop(&mut print, &edit, WIDE.0 as f32 / WIDE.1 as f32);
    let hole = [105.0, 0.0, 90.0, 180.0];
    let look = |part: f32| {
        let draw = |pass: &mut wgpu::RenderPass| {
            DEVELOPER.draw_backdrop(pass, &backdrop, area, hole, part);
        };
        DEVELOPER.picture(WIDE, draw).unwrap()
    };
    let picture = look(1.0);
    let (left, right) = (picture.at(10, 90), picture.at(290, 90));
    assert!(left[0] > 80 && left[0] < 120 && left[1] < 10, "{left:?}");
    assert!(
        right[1] > 80 && right[1] < 120 && right[0] < 10,
        "{right:?}"
    );
    // The photo is going to be there.
    assert_eq!(picture.at(106, 90), [0; 3]);
    let half = look(0.5).at(10, 90);
    assert!(half[0] < left[0] - 15 && half[0] > 40, "{half:?}");
    // From one side to the other, it has no edges.
    for x in (1..300).filter(|x| !(104..197).contains(x)) {
        let step = picture.at(x, 90)[0].abs_diff(picture.at(x - 1, 90)[0]);
        assert!(step < 6, "{step} at {x}");
    }
}
