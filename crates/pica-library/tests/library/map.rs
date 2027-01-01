//! Where photos were taken.

use super::{cloud::*, *};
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
