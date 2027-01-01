//! Every list that a photo is in, and whether it's really there.

use super::{cloud::*, *};
use pica_cloud::pretend::Photo;
use pica_library::{EVERYTHING, Home, Kind, OWN, Part};

#[test]
fn a_photo_is_found_in_every_place_that_it_is_said_to_be_in() {
    let temp = Temp::new("homes");
    let photos = temp.folder("photos");
    fs::create_dir_all(photos.join("trip/beach")).unwrap();
    picture(&photos.join("top.jpg"), 40, 1);
    picture(&photos.join("trip/one.jpg"), 80, 2);
    picture(&photos.join("trip/beach/two.jpg"), 120, 3);
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    // One that's on the drive as well, and three that aren't.
    fs::copy(photos.join("trip/one.jpg"), amazon.original("one")).unwrap();
    amazon.add("one", 2, Photo::default());
    for (i, id) in ["only", "hidden", "gone"].into_iter().enumerate() {
        picture(&amazon.original(id), 160 + i as u8 * 20, 4 + i as u32);
        amazon.add(
            id,
            4 + i as u32,
            Photo {
                hidden: id == "hidden",
                trashed: id == "gone",
                ..Photo::default()
            },
        );
    }
    let in_album = ["one", "only"].map(str::to_owned).to_vec();
    amazon.library.albums.insert("Lisbon".into(), in_album);
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &temp.folder("library"));
    keep_folder(&library, &photos, 3);
    library.connect("amazon");
    let status = settled(&library, "the list", |_, status| {
        is_online(status, "amazon") && source(status, "amazon").contents.albums[0] == 1
    });
    let cloud = source(&status, "amazon").id;
    let shows = |source: Option<i64>, part: Part| {
        library.show_only(source, part.clone(), Show::Photos);
        settled(&library, "a list", |view, _| {
            (view.source, &view.part) == (source, &part) && !view.photos.is_empty()
        });
        library.view().photos.to_vec()
    };
    let mut all = shows(Some(EVERYTHING), Part::All);
    all.extend(shows(Some(cloud), Part::Hidden));
    all.extend(shows(Some(cloud), Part::Trash));
    assert_eq!(all.len(), 6);
    let named = |file: &str| {
        let is_it = |photo: &u32| {
            let copies = library.describe(*photo).unwrap().copies;
            copies.iter().any(|copy| copy.path.ends_with(file))
        };
        *all.iter().find(|photo| is_it(photo)).unwrap()
    };
    library.new_album(OWN, "Best", vec![named("top.jpg"), named("two.jpg")]);
    settled(&library, "an album", |_, status| status.albums == 1);

    let find = library.home_finder();
    // Everything is where it's said to be, and nowhere else in a folder.
    let homes: Vec<Vec<Home>> = all.iter().map(|photo| find(*photo).unwrap()).collect();
    for home in homes.iter().flatten() {
        let there = shows(home.source, home.part.clone());
        assert!(there.contains(&home.photo), "{home:?}");
        if let Part::Folder(_) = home.part {
            assert_eq!(there.len(), 1, "{home:?}");
        }
    }
    let names = |file: &str| -> Vec<String> {
        let homes = find(named(file)).unwrap();
        let name = |home: &Home| match (home.source, &home.part) {
            (Some(EVERYTHING), Part::All) => "everything".to_owned(),
            (None, Part::All) => "library".to_owned(),
            (_, Part::Hidden) => format!("hidden in {}", home.name),
            (_, Part::Trash) => format!("trash of {}", home.name),
            (_, Part::Folder(_)) => format!("folder {}", home.name),
            (_, Part::Album(_)) => {
                assert_eq!(home.kind, Some(Kind::Album));
                format!("album {} in {:?}", home.name, home.within)
            }
            _ => home.name.clone(),
        };
        homes.iter().map(name).collect()
    };
    let lisbon = "album Lisbon in \"Amazon Photos\"";
    let best = "album Best in \"\"";
    let wanted: [(&str, &[&str]); 6] = [
        ("top.jpg", &["everything", "library", "folder photos", best]),
        (
            "trip/one.jpg",
            &[
                "everything",
                "library",
                "folder trip",
                "Amazon Photos",
                lisbon,
            ],
        ),
        ("two.jpg", &["everything", "library", "folder beach", best]),
        ("only.jpg", &["everything", "Amazon Photos", lisbon]),
        ("hidden.jpg", &["hidden in Amazon Photos"]),
        ("gone.jpg", &["trash of Amazon Photos"]),
    ];
    for (file, wanted) in wanted {
        assert_eq!(names(file), wanted, "{file}");
    }
}
