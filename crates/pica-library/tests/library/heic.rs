//! Photos in the format of a phone. Away from a Mac, this needs libheif.

use pica_library::media::{self, Details};
use std::path::Path;

#[test]
fn a_photo_of_a_phone_is_read_upright_and_in_its_own_colors() {
    // Made up: four colors, the corner at its top left white, held on its side.
    let photo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library/turned.heic");
    let reading = media::read(&photo).unwrap();
    let expected = Details {
        width: 240,
        height: 320,
        taken: reading.details.taken,
        camera: Some("Pretend Camera 1".into()),
        latitude: Some(10.5),
        longitude: Some(20.25),
        ..Details::default()
    };
    assert_eq!(reading.details, expected);
    assert!(reading.details.taken.is_some());

    let opened = media::open(&photo, 4096).unwrap();
    assert_eq!(opened.full, (240, 320));
    let (_, thumb) = media::sharpen(&photo).unwrap();
    let small = media::open_thumb(&thumb).unwrap();
    for pixels in [opened.pixels, small] {
        let at = |x: f32, y: f32| {
            let (x, y) = (pixels.width as f32 * x, pixels.height as f32 * y);
            let at = (y as usize * pixels.width as usize + x as usize) * 4;
            <[u8; 3]>::try_from(&pixels.rgba[at..at + 3]).unwrap()
        };
        // The same in Display P3, which is what everything here is in.
        let expected = [
            (at(0.25, 0.25), [62, 79, 192], "blue"),
            (at(0.6, 0.35), [185, 71, 49], "red"),
            (at(0.25, 0.75), [128, 128, 128], "grey"),
            (at(0.75, 0.75), [81, 158, 75], "green"),
            (at(0.96, 0.04), [255, 255, 255], "white"),
        ];
        for (found, wanted, name) in expected {
            let apart = found.iter().zip(wanted).map(|(a, b)| a.abs_diff(b)).max();
            assert!(apart < Some(6), "{name} is {found:?} instead of {wanted:?}");
        }
    }
}

#[test]
fn an_avif_is_a_photo_like_any_other() {
    // Red on the left, and blue on the right.
    let photo = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/library/two.avif");
    assert_eq!(media::kind(&photo), Some(media::Kind::Photo));
    let opened = media::open(&photo, 4096).unwrap();
    assert_eq!(opened.full, (64, 48));
    let at = |x: usize| &opened.pixels.rgba[(24 * 64 + x) * 4..][..3];
    for (found, wanted) in [(at(10), [211, 61, 45]), (at(54), [41, 60, 212])] {
        let apart = found.iter().zip(wanted).map(|(a, b)| a.abs_diff(b)).max();
        assert!(apart < Some(8), "{found:?} instead of {wanted:?}");
    }
}
