//! Photos for other programs: as files, and on the clipboard.

use super::*;
use pica_edit::{Edit, Slider};
use pica_library::{Copied, Format, Quality, Says, media};

/// A photo of a place, which its metadata says in two ways: as a position, and in
/// words.
fn placed_picture(path: &Path) {
    use image::{ImageEncoder as _, codecs::jpeg::JpegEncoder};
    // The camera's name, and where the position is. That's 47° N, 8.5° E.
    let mut exif = b"MM\0\x2a\0\0\0\x08\0\x02".to_vec();
    exif.extend(b"\x01\x10\0\x02\0\0\0\x08\0\0\0\x26");
    exif.extend(b"\x88\x25\0\x04\0\0\0\x01\0\0\0\x2e");
    exif.extend(b"\0\0\0\0Camera1\0\0\x04");
    exif.extend(b"\0\x01\0\x02\0\0\0\x02N\0\0\0");
    exif.extend(b"\0\x02\0\x05\0\0\0\x03\0\0\0\x64");
    exif.extend(b"\0\x03\0\x02\0\0\0\x02E\0\0\0");
    exif.extend(b"\0\x04\0\x05\0\0\0\x03\0\0\0\x7c\0\0\0\0");
    for (degrees, minutes) in [(47u32, 0u32), (8, 30)] {
        for number in [degrees, minutes, 0] {
            exif.extend(number.to_be_bytes());
            exif.extend(1u32.to_be_bytes());
        }
    }
    let picture = RgbImage::from_fn(
        900,
        600,
        |x, y| Rgb([(60 + (x * 31 + y * 17) % 5) as u8; 3]),
    );
    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 95);
    encoder.set_exif_metadata(exif).unwrap();
    encoder.encode_image(&picture).unwrap();

    // The town and a caption, as news agencies write them.
    let mut words = Vec::new();
    for (field, text) in [(90, "Zurich"), (120, "At the lake")] {
        words.extend([0x1c, 2, field, 0, text.len() as u8]);
        words.extend(text.bytes());
    }
    let mut block = b"Photoshop 3.0\08BIM\x04\x04\0\0\0\0\0".to_vec();
    block.push(words.len() as u8);
    block.extend(&words);
    block.resize(block.len().next_multiple_of(2), 0);
    let mut segment = vec![0xff, 0xed];
    segment.extend((block.len() as u16 + 2).to_be_bytes());
    segment.extend(block);
    jpeg.splice(2..2, segment);
    fs::write(path, jpeg).unwrap();
}

fn says(file: &[u8], words: &str) -> bool {
    file.windows(words.len())
        .any(|part| part == words.as_bytes())
}

/// A library with that photo, a plain one and one with an edit.
fn three(temp: &Temp) -> (Library, [u32; 3]) {
    let photos = temp.folder("photos");
    placed_picture(&photos.join("2026-03-01_10-00-00_000.jpg"));
    picture(&photos.join("2025-03-01_10-00-00_000.png"), 60, 2);
    picture(&photos.join("2024-03-01_10-00-00_000.jpg"), 60, 3);
    let library = open(&temp.folder("library"));
    library.look_at(&photos);
    settled(&library, "photos to appear", |v, _| v.photos.len() == 3);
    let all: [u32; 3] = library.view().photos[..].try_into().unwrap();
    let mut edit = Edit::default();
    edit.adjust.set(Slider::EXPOSURE, 1.0);
    library.set_edits(vec![(all[2], edit)]);
    (library, all)
}

#[test]
fn photos_are_exported_the_way_the_user_wants() {
    let temp = Temp::new("export");
    let (library, [placed, plain, edited]) = three(&temp);
    let photos = temp.folder("photos");
    let originals = snapshot(&photos);
    let out = temp.folder("out");
    let export = |photo: u32, recipe: Recipe, name: &str| -> Vec<u8> {
        let path = out.join(name);
        assert!(!path.exists());
        library.export(vec![photo], &out, recipe);
        settled(&library, name, |_, status| {
            status.export.is_none() && path.exists()
        });
        fs::read(path).unwrap()
    };
    let grey = |file: &str| {
        let pixels = media::open(&out.join(file), 9999).unwrap().pixels;
        (
            pixels.width,
            pixels.height,
            pixels.at(450.min(pixels.width / 2), 100)[0],
        )
    };
    let details = |file: &str| media::read(&out.join(file)).unwrap().details;
    let own = fs::read(photos.join("2026-03-01_10-00-00_000.jpg")).unwrap();
    assert!(says(&own, "Zurich") && says(&own, "At the lake"));

    // Whole, it's the same file.
    let (usual, first) = (Recipe::default(), "2026-03-01_10-00-00_000");
    assert_eq!(export(placed, usual, &format!("{first}.jpg")), own);
    assert_eq!(details(&format!("{first}.jpg")).latitude, Some(47.0));

    // Without the place, the rest stays.
    let quiet = Recipe {
        says: Says::NoPlace,
        ..usual
    };
    let name = format!("{first} 2.jpg");
    let file = export(placed, quiet, &name);
    assert!(!says(&file, "Zurich") && says(&file, "At the lake"));
    let known = details(&name);
    assert_eq!((known.latitude, known.longitude), (None, None));
    assert_eq!(known.camera.as_deref(), Some("Camera1"));

    let silent = Recipe {
        says: Says::Nothing,
        ..usual
    };
    let name = format!("{first} 3.jpg");
    let file = export(placed, silent, &name);
    assert!(!says(&file, "Zurich") && !says(&file, "At the lake") && !says(&file, "Camera1"));
    assert_eq!(details(&name).camera, None);

    // Other formats, with the edit, and with the place.
    let last = "2024-03-01_10-00-00_000";
    // Linux may not have anything for that.
    assert!(Format::Heic.is_here() || cfg!(target_os = "linux"));
    if Format::Heic.is_here() {
        let as_heic = Recipe {
            format: Format::Heic,
            ..usual
        };
        let heic = export(edited, as_heic, &format!("{last}.heic"));
        assert_eq!(&heic[4..8], b"ftyp");
        let (width, height, light) = grey(&format!("{last}.heic"));
        assert!((width, height) == (900, 600) && light > 85, "{light}");
        let small = Recipe {
            longest: Some(300),
            ..as_heic
        };
        export(placed, small, &format!("{first}.heic"));
        let known = details(&format!("{first}.heic"));
        assert_eq!((known.width, known.height), (300, 200));
        assert_eq!(known.latitude, Some(47.0));
    }
    let as_png = Recipe {
        format: Format::Png,
        ..usual
    };
    let png = export(edited, as_png, &format!("{last}.png"));
    assert_eq!(&png[1..4], b"PNG");
    assert!(grey(&format!("{last}.png")).2 > 85);

    // Smaller files look worse, and an untouched JPEG is made again for that.
    let sizes = [Quality::Best, Quality::High, Quality::Small];
    let sizes = [1, 2, 3].map(|n| {
        let name = match n {
            1 => format!("{last}.jpg"),
            n => format!("{last} {n}.jpg"),
        };
        let recipe = Recipe {
            quality: sizes[n - 1],
            ..usual
        };
        export(edited, recipe, &name).len()
    });
    assert!(sizes.is_sorted_by(|a, b| a > b), "{sizes:?}");
    let name = format!("{first} 4.jpg");
    let worse = Recipe {
        quality: Quality::Small,
        ..usual
    };
    assert!(export(placed, worse, &name).len() < own.len());

    // The file itself, though it has an edit.
    let itself = Recipe {
        format: Format::Original,
        longest: Some(300),
        says: Says::Nothing,
        ..usual
    };
    let file = export(edited, itself, &format!("{last} 4.jpg"));
    assert_eq!(file, fs::read(photos.join(format!("{last}.jpg"))).unwrap());
    let file = export(plain, itself, "2025-03-01_10-00-00_000.png");
    assert_eq!(
        file,
        fs::read(photos.join("2025-03-01_10-00-00_000.png")).unwrap()
    );
    assert_eq!(snapshot(&photos), originals);
}

#[test]
fn photos_are_copied_for_the_clipboard() {
    let temp = Temp::new("copy");
    let (library, [placed, plain, edited]) = three(&temp);
    let photos = temp.folder("photos");
    let originals = snapshot(&photos);
    let copied = |photos: Vec<u32>| -> Copied {
        library.copy(photos, Recipe::default());
        wait("the copy", || library.take_copied())
    };
    let names = |copied: &Copied| -> Vec<String> {
        let name = |file: &PathBuf| file.file_name().unwrap().to_string_lossy().into_owned();
        copied.files.iter().map(name).collect()
    };

    // One, with its edit, as a file and as a picture. The original isn't handed out.
    let one = copied(vec![edited]);
    assert_eq!(names(&one), ["2024-03-01_10-00-00_000.jpg"]);
    let (kind, bytes) = one.picture.as_ref().unwrap();
    assert_eq!(*kind, "public.jpeg");
    assert_eq!(*bytes, fs::read(&one.files[0]).unwrap());
    let light = image::load_from_memory(bytes).unwrap().to_rgb8();
    assert!(light.get_pixel(450, 300)[0] > 85);

    // Several, in their order. Those from before are gone.
    let all = copied(vec![plain, placed, edited]);
    assert_eq!(
        names(&all),
        ["2025", "2026", "2024"].map(|year| format!("{year}-03-01_10-00-00_000.jpg"))
    );
    assert_eq!(all.picture, None);
    assert!(all.files.iter().all(|file| file.exists()));
    let folder = all.files[0].parent().unwrap();
    assert_eq!(fs::read_dir(folder).unwrap().count(), 3);

    // One of them can't be: the rest is there, and there's an explanation.
    fs::remove_file(photos.join("2025-03-01_10-00-00_000.png")).unwrap();
    assert_eq!(
        names(&copied(vec![plain, placed])),
        ["2026-03-01_10-00-00_000.jpg"]
    );
    let error = wait("an explanation", || library.status().error);
    assert!(error.starts_with("One photo couldn't be copied"), "{error}");
    library.dismiss_error();
    assert_eq!(copied(vec![plain]).files, <[PathBuf; 0]>::default());
    let left = snapshot(&photos);
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|file| originals.contains(file)));
}
