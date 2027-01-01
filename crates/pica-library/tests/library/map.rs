//! Where photos were taken.

use super::{cloud::*, exif::exif, *};
use pica_cloud::pretend::Photo;
use pica_library::{Among, EVERYTHING, Part, events};
use std::sync::Arc;

#[test]
fn photos_say_where_they_were_taken_if_any_version_knows() {
    let temp = Temp::new("map");
    let photos = temp.folder("photos");
    picture(&photos.join("sent.jpg"), 40, 1);
    picture(&photos.join("scan.jpg"), 80, 2);
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    // The one on the drive doesn't know, but the same photo in the cloud does.
    fs::copy(photos.join("sent.jpg"), amazon.original("sent")).unwrap();
    let at = |lat, lon| Photo {
        position: Some((lat, lon)),
        ..Photo::default()
    };
    amazon.add("sent", 2, at(38.72, -9.14));
    picture(&amazon.original("other"), 120, 3);
    amazon.add("other", 3, at(38.8, -9.38));
    picture(&amazon.original("hidden"), 160, 4);
    let hidden = Photo {
        hidden: true,
        ..at(35.0, 135.8)
    };
    amazon.add("hidden", 4, hidden);
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &temp.folder("library"));
    keep_folder(&library, &photos, 2);
    library.connect("amazon");
    settled(&library, "the list", |view, status| {
        is_online(status, "amazon") && view.photos.len() == 2
    });
    library.show(Some(EVERYTHING));
    settled(&library, "everything", |view, _| view.photos.len() == 3);
    let view = library.view();
    assert_eq!(view.spots.len(), 3);
    let (known, unknown): (Vec<usize>, Vec<usize>) =
        (0..3).partition(|at| !view.spots[*at].0.is_nan());
    assert_eq!((known.len(), unknown.len()), (2, 1));
    let is_near = |at: &usize| (view.spots[*at].0 - 38.75).abs() < 0.1;
    assert!(known.iter().all(is_near), "{:?}", view.spots);
    // Events aren't anywhere.
    library.show_only(Some(EVERYTHING), Part::All, Show::Events);
    settled(&library, "events", |view, _| view.show == Show::Events);
    assert!(library.view().spots.is_empty());

    // Some of them by themselves, with what was said about them.
    let spots = known.iter().map(|at| view.spots[*at]);
    let name = events::name_places(spots).unwrap();
    assert!(name.contains("Lisbon") || name.contains("Sintra"), "{name}");
    let among = Among {
        name: name.clone(),
        photos: known.iter().map(|at| view.photos[*at]).collect(),
        part: Part::All,
        show: Show::Photos,
    };
    let part = Part::Among(Arc::new(among));
    library.show_only(Some(EVERYTHING), part.clone(), Show::Photos);
    settled(&library, "some", |view, _| view.part == part);
    let some = library.view();
    assert_eq!((some.photos.len(), some.name.clone()), (2, Some(name)));
    assert!(some.photos.iter().all(|photo| view.photos.contains(photo)));
    assert_eq!(events::name_places([(10.0, -40.0)].into_iter()), None);
}

/// The phone knows where it was. The camera doesn't, but when.
#[test]
fn photos_of_a_camera_are_between_those_of_a_phone() {
    use image::{ImageEncoder as _, codecs::jpeg::JpegEncoder};
    let temp = Temp::new("between");
    let photos = temp.folder("photos");
    let (phone, camera) = (Some("Phone"), Some("Camera"));
    let (lisbon, sintra) = (Some((38.72, -9.14)), Some((38.80, -9.38)));
    for (seed, (name, model, taken, at)) in (0..).zip([
        ("phone-1", phone, "2026:03:04 10:00:00", lisbon),
        ("between", camera, "2026:03:04 10:15:00", None),
        // Whatever this is, it's not from here.
        ("sent", None, "2026:03:04 10:20:00", None),
        ("phone-2", phone, "2026:03:04 11:00:00", sintra),
        ("later", camera, "2026:03:07 10:00:00", None),
    ]) {
        let picture = RgbImage::from_fn(900, 600, |x, y| {
            Rgb([(40 * seed + (x * 31 + y * 17 + seed * 7) % 9) as u8; 3])
        });
        let mut file = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut file, 92);
        encoder
            .set_exif_metadata(exif(model, Some(taken), at))
            .unwrap();
        encoder.encode_image(&picture).unwrap();
        fs::write(photos.join(format!("{name}.jpg")), file).unwrap();
    }
    let before = snapshot(&photos);
    let library = open(&temp.folder("library"));
    keep_folder(&library, &photos, 5);

    // By name: where it is, and whether that's a guess.
    let known = |library: &Library| {
        let view = library.view();
        assert_eq!(view.spots.len(), view.photos.len());
        let describe = library.describer();
        let all = (0..).zip(view.photos.iter().zip(view.spots.iter()));
        let all = all.map(|(at, (photo, spot))| {
            let found = describe(*photo).unwrap();
            let guessed = view.guessed.contains(&at);
            assert_eq!(found.guess.is_some(), guessed);
            assert_eq!(found.position().is_some(), !guessed && !spot.0.is_nan());
            let name = found.copies[0].path.rsplit('/').next().unwrap().to_owned();
            (name, (*spot, guessed))
        });
        all.collect::<std::collections::HashMap<_, _>>()
    };
    let all = known(&library);
    let (spot, guessed) = all["between.jpg"];
    let near = |spot: (f32, f32), want: (f32, f32)| {
        (spot.0 - want.0).abs() < 0.002 && (spot.1 - want.1).abs() < 0.002
    };
    assert!(guessed && near(spot, (38.74, -9.2)), "{spot:?}");
    assert!(near(all["phone-1.jpg"].0, (38.72, -9.14)) && !all["phone-1.jpg"].1);
    for name in ["sent.jpg", "later.jpg"] {
        assert!(all[name].0.0.is_nan() && !all[name].1, "{name}");
    }

    // That's where somebody looks for it, too.
    let found = library.searcher()(None, "Portugal", &mut |_| Ok(())).unwrap();
    assert_eq!(found.photos.len(), 3, "{found:?}");

    // Without the phone, nobody knows. And nothing was written down.
    assert!(snapshot(&photos) == before);
    library.show_only(None, Part::All, Show::Photos);
    for name in ["phone-1.jpg", "phone-2.jpg"] {
        fs::remove_file(photos.join(name)).unwrap();
    }
    settled(&library, "they're gone", |view, _| view.photos.len() == 3);
    assert!(
        known(&library)
            .values()
            .all(|(spot, guessed)| spot.0.is_nan() && !guessed)
    );
}
