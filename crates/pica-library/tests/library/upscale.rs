//! Making photos larger, with a model that only pretends: it repeats pixels, and makes
//! them brighter so that it can be seen.

use super::{cloud::*, *};
use pica_cloud::pretend::Photo;
use pica_edit::Pixels;
use pica_library::{Change, Model, Readiness, Upscaler, media};

/// What the pretend model adds to each color.
const BRIGHTER: u8 = 51;

fn is(pixels: &Pixels, size: (u32, u32), grey: u8) -> bool {
    let [value, ..] = pixels.at(pixels.width / 2, pixels.height / 2);
    let same = (pixels.width, pixels.height) == size && value.abs_diff(grey + 8) <= 12;
    if !same {
        println!("{} × {}, {value}", pixels.width, pixels.height);
    }
    same
}

/// Waits until nothing is made any more.
fn finished(library: &Library) {
    wait("larger photos", || {
        assert_eq!(library.status().error, None);
        (!library.is_any_upscaling() && !library.status().is_busy()).then_some(())
    });
}

#[test]
fn a_larger_version_takes_the_place_of_the_original() {
    let temp = Temp::new("upscale");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for i in 0..3 {
        let name = format!("202{}-03-01_10-00-00_000.jpg", 6 - i);
        picture(&photos.join(name), 60 + 40 * i, i.into());
    }
    let originals = snapshot(&photos);
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "photos", |v, _| v.photos.len() == 3);
    let all: [u32; 3] = library.view().photos[..].try_into().unwrap();

    library.sharpen(&all);
    wait("thumbnails", || {
        all.iter().all(|p| library.thumbs().has(*p)).then_some(())
    });

    // They wait for the model, and stop waiting when nobody wants them any more.
    assert_eq!(library.upscale(&all, Upscaler::Restore), 3);
    library.stop_upscaling(&all[1..]);
    assert!(library.is_upscaling(&all[..1]) && !library.is_upscaling(&all[1..]));
    assert!(!dir.join("upscaled").exists() && !library.is_any_upscaling());
    library.get_model(Model::Upscalers);
    wait("the model", || {
        let ready = library.status().model(Model::Upscalers) == Readiness::Ready;
        ready.then_some(())
    });
    finished(&library);
    let larger = library.upscaled(all[0]).unwrap();
    assert_eq!((larger.how, larger.size), (Upscaler::Restore, (1800, 1200)));
    assert_eq!(library.take_resized(), [(all[0], (1800, 1200))]);
    assert!(library.upscaled(all[1]).is_none());

    // It's what's seen, in every size, and next to it what there was before.
    let open_photo = library.opener();
    let opened = open_photo(all[0], Some(9999)).unwrap();
    assert_eq!((opened.full, opened.original), ((1800, 1200), true));
    assert!(is(&opened.pixels, (1800, 1200), 60 + BRIGHTER));
    assert!(is(&opened.own.unwrap(), (900, 600), 60));
    let opened = open_photo(all[0], Some(600)).unwrap();
    assert!(is(&opened.pixels, (600, 400), 60 + BRIGHTER) && opened.full == (1800, 1200));
    assert_eq!(open_photo(all[0], None).unwrap().full, (1800, 1200));
    let plain = open_photo(all[1], Some(9999)).unwrap();
    assert!(is(&plain.pixels, (900, 600), 100) && plain.own.is_none());

    // And what other programs get, unless they get the file itself.
    let out = temp.folder("out");
    library.export(all[..2].to_vec(), &out, Recipe::default());
    let file = |at: usize| out.join(format!("202{}-03-01_10-00-00_000.jpg", 6 - at));
    wait("files", || {
        let there = library.status().export.is_none() && file(0).exists() && file(1).exists();
        there.then_some(())
    });
    let exported = |at: usize| media::open(&file(at), 9999).unwrap().pixels;
    assert!(is(&exported(0), (1800, 1200), 60 + BRIGHTER));
    assert!(is(&exported(1), (900, 600), 100));
    assert!(originals == snapshot(&photos));

    // Another way takes its place, also after Pica was closed.
    drop((open_photo, library));
    let library = open(&dir);
    assert_eq!(library.upscaled(all[0]), Some(larger));
    assert_eq!(library.upscale(&all[..1], Upscaler::Restore), 0);
    assert_eq!(library.upscale(&all[..2], Upscaler::RestoreMore), 2);
    finished(&library);
    assert_eq!(library.upscaled(all[0]).unwrap().size, (3600, 2400));
    assert_eq!(fs::read_dir(dir.join("upscaled")).unwrap().count(), 2);

    // Back to what it was, and the same if the photo isn't that one any more.
    library.take_resized();
    library.downscale(&all[..1]);
    assert_eq!(library.take_resized(), [(all[0], (900, 600))]);
    let opened = library.opener()(all[0], Some(9999)).unwrap();
    assert!(is(&opened.pixels, (900, 600), 60) && opened.own.is_none());
    picture(&photos.join("2025-03-01_10-00-00_000.jpg"), 180, 9);
    wait("the new picture", || {
        library.upscaled(all[1]).is_none().then_some(())
    });
    assert_eq!(fs::read_dir(dir.join("upscaled")).unwrap().count(), 0);
}

#[test]
fn a_photo_that_is_too_large_says_so() {
    let temp = Temp::new("upscale-large");
    let photos = temp.folder("photos");
    RgbImage::from_pixel(5000, 300, Rgb([90; 3]))
        .save(photos.join("wide.png"))
        .unwrap();
    let library = open(&temp.folder("library"));
    library.look_at(&photos);
    settled(&library, "a photo", |v, _| v.photos.len() == 1);
    let all = library.view().photos.to_vec();
    library.get_model(Model::Upscalers);
    library.upscale(&all, Upscaler::RestoreMore);
    let error = wait("an error", || library.status().error);
    assert!(error.contains("5000 × 300"), "{error}");
    assert!(library.upscaled(all[0]).is_none());
    library.dismiss_error();
    library.upscale(&all, Upscaler::Careful);
    finished(&library);
    assert_eq!(library.upscaled(all[0]).unwrap().size, (10000, 600));
}

#[test]
fn nothing_is_left_of_a_photo_that_is_hidden_in_the_cloud() {
    let temp = Temp::new("upscale-cloud");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    picture(&amazon.original("one"), 60, 1);
    amazon.add("one", 1, Photo::default());
    amazon.library.owner = "me".into();
    amazon.save();
    let dir = temp.folder("library");
    let library = open_with(&[&amazon], &dir);
    library.connect("amazon");
    let status = settled(&library, "the list", |view, status| {
        is_online(status, "amazon") && view.photos.len() == 1
    });
    let all = library.view().photos.to_vec();
    library.get_model(Model::Upscalers);
    library.upscale(&all, Upscaler::Restore);
    finished(&library);
    let opened = library.opener()(all[0], Some(9999)).unwrap();
    assert!(is(&opened.pixels, (1800, 1200), 60 + BRIGHTER));
    // The original was there anyway, so it's kept to compare them.
    assert!(is(&opened.own.unwrap(), (900, 600), 60));

    let source = source(&status, "amazon").id;
    library.change(source, Change::Hidden(true), all.clone());
    wait("no larger version", || {
        library.upscaled(all[0]).is_none().then_some(())
    });
    assert_eq!(fs::read_dir(dir.join("upscaled")).unwrap().count(), 0);
    // Nor is there a new one.
    library.upscale(&all, Upscaler::Restore);
    let error = wait("an error", || library.status().error);
    assert!(error.contains("hidden"), "{error}");
}
