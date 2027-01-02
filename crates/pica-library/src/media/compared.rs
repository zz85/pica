//! What's read and written without ImageIO is the same as with it.

use super::{codec, portable, *};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use moxcms::ColorProfile;

/// A landscape of sorts: even parts, slow changes, an edge and strong colors.
fn scene(x: u32, y: u32) -> [u8; 3] {
    let wave = |v: u32, slow: f32| ((v as f32 / slow).sin() * 60.0 + 128.0) as u8;
    match (x / 150 % 4, y / 150 % 3) {
        (0, 0) => [250, 20, 10],
        (1, 1) => [10, 240, 30],
        (2, 0) => [20, 40, 250],
        (3, 2) => [128; 3],
        _ => [wave(x, 90.0), wave(y, 70.0), wave(x + y, 110.0)],
    }
}

fn jpeg(size: (u32, u32), profile: Option<&ColorProfile>, exif: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, 95);
    encoder.set_sampling_factor(SamplingFactor::R_4_2_0);
    if let Some(profile) = profile {
        encoder
            .add_icc_profile(&portable::for_others(profile).unwrap())
            .unwrap();
    }
    if let Some(exif) = exif {
        encoder.add_exif_metadata(exif).unwrap();
    }
    let rgba = Pixels::from_fn(size.0, size.1, scene).rgba;
    let (width, height) = (size.0 as u16, size.1 as u16);
    encoder
        .encode(&rgba, width, height, ColorType::Rgba)
        .unwrap();
    out
}

/// Says that the picture was taken by a camera that was held like this.
fn held(orientation: u8) -> Vec<u8> {
    let mut exif = b"MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\0\0\0\0\0\0\0".to_vec();
    exif[19] = orientation;
    exif
}

/// How far colors are apart on average, and where they are the most, leaving out some
/// that sit on edges.
fn apart(one: &Pixels, other: &Pixels) -> (f64, u8) {
    assert_eq!((one.width, one.height), (other.width, other.height));
    let pairs = one
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(other.rgba.as_chunks().0);
    let far = |(a, b): (&[u8; 4], &[u8; 4])| (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
    let mut all: Vec<u8> = pairs.map(far).collect();
    all.sort_unstable();
    let sum: u64 = all.iter().map(|&n| u64::from(n)).sum();
    (sum as f64 / all.len() as f64, all[all.len() * 98 / 100])
}

fn both(file: &[u8], longest: u32) -> (Pixels, Pixels) {
    let here = codec::Original::from_bytes(file).unwrap();
    let there = portable::Original::from_bytes(file).unwrap();
    let here = here.smaller(longest, Decode::Photo).unwrap();
    let there = there.smaller(longest, Decode::Photo).unwrap();
    (here.pixels().unwrap(), there.pixels().unwrap())
}

#[test]
fn photos_look_the_same() {
    let wide = ColorProfile::new_display_p3();
    let adobe = ColorProfile::new_adobe_rgb();
    for (name, profile) in [
        ("none", None),
        ("wide", Some(&wide)),
        ("adobe", Some(&adobe)),
    ] {
        let file = jpeg((1600, 1200), profile, None);
        for longest in [5000, 1600, 1000, 683, 300, 128] {
            let (here, there) = both(&file, longest);
            let (average, most) = apart(&here, &there);
            // Edges come out a little sharper or softer.
            assert!(
                average < 2.5 && most <= 16,
                "{name} {longest}: {average} {most}"
            );
            // Even parts have the same color.
            for (x, y) in [(75, 75), (225, 225), (375, 75), (525, 375)] {
                let scale = f64::from(here.width) / 1600.0;
                let at = |v: u32| (f64::from(v) * scale) as usize;
                let at = (at(y) * here.width as usize + at(x)) * 4;
                let (here, there) = (&here.rgba[at..at + 3], &there.rgba[at..at + 3]);
                let same = here.iter().zip(there).all(|(a, b)| a.abs_diff(*b) <= 4);
                assert!(same, "{name} {longest}: {here:?} {there:?}");
            }
        }
    }
}

#[test]
fn photos_are_held_the_same_way() {
    for orientation in 1..=8 {
        let file = jpeg((800, 600), None, Some(&held(orientation)));
        let (here, there) = both(&file, 400);
        let (average, most) = apart(&here, &there);
        assert!(average < 2.5, "{orientation}: {average} {most}");
        let details = |details: Result<Details>| details.unwrap();
        let here = details(codec::Original::from_bytes(&file).unwrap().details());
        let there = details(portable::Original::from_bytes(&file).unwrap().details());
        assert_eq!(here, there);
    }
}

#[test]
fn other_formats_look_the_same() {
    use image::{DynamicImage, ImageFormat, RgbaImage};
    let see_through = RgbaImage::from_fn(640, 480, |x, y| {
        let [r, g, b] = scene(x, y);
        image::Rgba([r, g, b, if x < 320 { 255 } else { 128 }])
    });
    let solid = DynamicImage::from(see_through.clone()).into_rgb8();
    let grey = DynamicImage::from(solid.clone()).into_luma8();
    for (format, picture) in [
        (ImageFormat::Png, DynamicImage::from(see_through)),
        (ImageFormat::Png, grey.clone().into()),
        (ImageFormat::Jpeg, grey.into()),
        (ImageFormat::Tiff, solid.clone().into()),
        (ImageFormat::WebP, solid.clone().into()),
        (ImageFormat::Bmp, solid.into()),
    ] {
        let mut file = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut file, format).unwrap();
        for longest in [640, 200] {
            let (here, there) = both(file.get_ref(), longest);
            let (average, most) = apart(&here, &there);
            assert!(average < 1.5, "{format:?} {longest}: {average} {most}");
        }
    }
}

#[test]
fn copies_say_the_same() {
    let exif = exif::tests::of_a_camera();
    let original = jpeg((400, 300), None, Some(&exif));
    let here = codec::Original::from_bytes(&original).unwrap();
    let there = portable::Original::from_bytes(&original).unwrap();
    let details = here.details().unwrap();
    assert!(details.latitude.is_some() && details.taken.is_some() && details.iso.is_some());
    assert_eq!(there.details().unwrap(), details);

    let pixels = Pixels::from_fn(200, 300, scene);
    let picture = portable::Picture::from_pixels(pixels.clone()).unwrap();
    for format in [Format::Jpeg, Format::Png] {
        for (says, place) in [(Says::Everything, details.latitude), (Says::NoPlace, None)] {
            let metadata = there.says(says).unwrap();
            let copy = picture.encode(format, 0.9, metadata.as_ref()).unwrap();
            // Others can read it, too.
            let copy = codec::Original::from_bytes(&copy).unwrap();
            let own = copy.details().unwrap();
            assert_eq!((own.width, own.height), (200, 300));
            assert_eq!(
                (own.latitude, own.longitude.is_some()),
                (place, place.is_some())
            );
            assert_eq!((own.taken, own.zone), (details.taken, details.zone));
            assert_eq!((&own.camera, &own.lens), (&details.camera, &details.lens));
            assert_eq!((own.exposure, own.iso), (details.exposure, details.iso));
            let whole = copy.whole().unwrap().pixels().unwrap();
            let (average, most) = apart(&whole, &pixels);
            assert!(average < 2.5, "{format:?}: {average} {most}");
        }
        let silent = picture.encode(format, 0.9, None).unwrap();
        let silent = codec::Original::from_bytes(&silent)
            .unwrap()
            .details()
            .unwrap();
        assert!(silent.camera.is_none() && silent.taken.is_none());
    }
}

#[test]
fn damaged_files_are_no_photos() {
    let file = jpeg((400, 300), None, Some(&held(6)));
    assert!(portable::Original::from_bytes(b"").is_err());
    assert!(portable::Original::from_bytes(b"not a photo").is_err());
    // As much as is there, or nothing, but it never ends in a panic.
    for end in (2..file.len()).step_by(97) {
        if let Ok(original) = portable::Original::from_bytes(&file[..end]) {
            let _ = (original.details(), original.smaller(100, Decode::Photo));
        }
    }
}

#[test]
fn what_a_sensor_saw_looks_the_same() {
    use develop::tests::{SIZE, Way, dng, scene};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("one.dng");
    for way in [Way::Whole, Way::Tight, Way::Tiles] {
        std::fs::write(&path, dng(way, SIZE, scene, [1.0; 2], &[])).unwrap();
        let here = codec::Original::open(&path).unwrap();
        let there = portable::Original::open(&path).unwrap();
        let details = there.details().unwrap();
        assert_eq!(details, here.details().unwrap());
        // It was held upright.
        assert_eq!((details.width, details.height), (300, 400));

        for longest in [400, 200] {
            let here = here.smaller(longest, Decode::Photo).unwrap();
            let there = there.smaller(longest, Decode::Photo).unwrap();
            let (here, there) = (here.pixels().unwrap(), there.pixels().unwrap());
            for (x, y) in (0..3).flat_map(|x| (0..4).map(move |y| (x, y))) {
                let middle = |pixels: &Pixels| {
                    assert_eq!((pixels.width, pixels.height), (longest * 3 / 4, longest));
                    let [x, y] = [x, y].map(|part| (50 + part * 100) * longest / 400);
                    let at = ((y * pixels.width + x) * 4) as usize;
                    [0, 1, 2].map(|color| pixels.rgba[at + color])
                };
                let (here, there) = (middle(&here), middle(&there));
                let same = here.iter().zip(there).all(|(a, b)| a.abs_diff(b) <= 6);
                assert!(same, "{way:?} {longest} {x},{y}: {here:?} {there:?}");
            }
        }
    }
}

#[test]
fn a_camera_knows_best_unless_its_picture_is_only_for_lists() {
    use develop::tests::{Way, dng};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("one.dng");
    // The sensor saw grey, and the top left of the camera's picture is red.
    let red = |size| {
        let inside = jpeg(size, None, None);
        let file = dng(Way::Whole, (1200, 900), |_, _| [0.2; 3], [1.0; 2], &inside);
        std::fs::write(&path, file).unwrap();
        let original = portable::Original::open(&path).unwrap();
        let (details, whole) = (original.details().unwrap(), original.whole().unwrap());
        assert_eq!(details.camera.as_deref(), Some("Phone One"));
        let pixels = whole.pixels().unwrap();
        let red = pixels.rgba[0] > pixels.rgba[1].saturating_add(50);
        (red, (pixels.width, pixels.height))
    };
    assert_eq!(red((160, 120)), (false, (1200, 900)));
    assert_eq!(red((1024, 768)), (true, (1024, 768)));
}

#[test]
fn copies_of_what_a_sensor_saw_say_who_took_it() {
    use develop::tests::{SIZE, Way, dng, scene};
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("one.dng");
    std::fs::write(&path, dng(Way::Tiles, SIZE, scene, [1.0; 2], &[])).unwrap();
    let original = portable::Original::open(&path).unwrap();
    let picture = original.smaller(400, Decode::Photo).unwrap();
    let says = original.says(Says::Everything).unwrap();
    let copy = picture.encode(Format::Jpeg, 0.9, says.as_ref()).unwrap();
    let copy = codec::Original::from_bytes(&copy).unwrap();
    let details = copy.details().unwrap();
    assert_eq!((details.width, details.height), (300, 400));
    assert_eq!(details.camera.as_deref(), Some("Phone One"));
}

#[test]
fn what_stands_for_an_unknown_video_has_tiles() {
    let grey = |_, _| [BLANK; 3];
    let side = tiles::SIZES[2];
    let picture = portable::Picture::from_pixels(Pixels::from_fn(side, side, grey)).unwrap();
    let larger = picture.cover(2 * side, 2 * side).unwrap();
    assert!(larger.chunks(4).all(|color| color[..3] == [BLANK; 3]));
}
