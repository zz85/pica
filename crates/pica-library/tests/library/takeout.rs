//! An export from Google Photos.

use super::{
    cloud::{Cloud, open_with},
    *,
};
use pica_cloud::pretend::Photo;
use pica_library::{Filter, Kind, Part, Show, Source};

/// What Google says about a photo taken on a day of November 2023.
fn note(id: &str, title: &str, day: i64, more: &str) -> String {
    let taken = 1_698_840_000 + (day - 1) * 86_400;
    format!(
        r#"{{"title": "{title}", "description": "", "imageViews": "1",
             "creationTime": {{"timestamp": "1735689600", "formatted": "x"}},
             "photoTakenTime": {{"timestamp": "{taken}", "formatted": "x"}},
             "geoData": {{"latitude": 0.0, "longitude": 0.0, "altitude": 0.0}}, {more}
             "url": "https://photos.google.com/photo/{id}"}}"#
    )
}

fn google(status: &Status) -> Option<&Source> {
    let mut sources = status.sources.iter();
    sources.find(|s| s.service.as_deref() == Some("google"))
}

#[test]
fn an_export_from_google_can_be_looked_through() {
    let temp = Temp::new("takeout");
    let (export, dir) = (temp.folder("export"), temp.folder("library"));
    let year = export.join("Takeout/Google Fotos/Photos from 2023");
    let trip = export.join("Takeout 2/Google Fotos/Trip to the sea");
    let other = export.join("code");
    for folder in [&year, &trip, &other] {
        fs::create_dir_all(folder).unwrap();
    }
    picture(&year.join("IMG_1.jpg"), 40, 1);
    picture(&year.join("IMG_1-edited.jpg"), 90, 2);
    picture(&year.join("IMG_1(1).jpg"), 140, 3);
    picture(&year.join("IMG_2.jpg"), 190, 4);
    picture(&year.join("plain.jpg"), 230, 5);
    // It's in an album, which came in another archive.
    fs::copy(year.join("IMG_1.jpg"), trip.join("IMG_1.jpg")).unwrap();
    let first = note(
        "one",
        "IMG_1.jpg",
        1,
        r#""favorited": true, "people": [{"name": "Ana"}],"#,
    );
    let notes = [
        (
            year.join("IMG_1.jpg.supplemental-metadata.json"),
            first.clone(),
        ),
        (trip.join("IMG_1.jpg.supplemental-metadata.json"), first),
        (
            year.join("IMG_1.jpg.supplemental-metadata(1).json"),
            note("two", "IMG_1.jpg", 2, ""),
        ),
        (
            year.join("IMG_2.jpg.suppl.json"),
            note("three", "IMG_2.jpg", 3, r#""archived": true,"#),
        ),
        (
            trip.join("Metadaten.json"),
            r#"{"title": "Trip to the sea", "access": "protected"}"#.into(),
        ),
        (
            other.join("package.json"),
            r#"{"title": "not a photo"}"#.into(),
        ),
        (year.join("broken.json"), "{".into()),
    ];
    for (path, text) in &notes {
        fs::write(path, text).unwrap();
    }
    let before = snapshot(&export);

    let library = open(&dir);
    library.look_at(&export);
    let status = settled(&library, "reading", |view, status| {
        view.photos.len() == 5 && google(status).is_some_and(|g| g.photos == 3)
    });
    let found = google(&status).unwrap().clone();
    // What was edited there counts twice, before and after.
    assert!(!found.connects && !found.online && !found.kept && found.trouble.is_none());
    assert_eq!((found.contents.favorites, found.contents.hidden), (2, 1));
    assert_eq!(found.contents.albums, [1, 1, 0, 0]);

    // No camera said when these were taken.
    let all = describe(&library);
    let plain = all.iter().find(|p| p.copies.len() == 1).unwrap();
    assert!(plain.copies[0].path.ends_with("plain.jpg"));
    let days: Vec<_> = all
        .iter()
        .filter(|p| p.copies.len() > 1)
        .map(|p| {
            let (year, month, day) = pica_library::dates::civil(pica_library::dates::day(p.taken));
            assert_eq!((year, month), (2023, 11));
            day
        })
        .collect();
    assert_eq!(days, [3, 2, 1, 1]);

    // The library has them, too, as soon as the folder is part of it.
    let folder = library.view().source.unwrap();
    library.keep(folder);
    settled(&library, "keeping", |_, status| {
        google(status).is_some_and(|g| g.kept)
    });
    library.show_only(Some(found.id), Part::Favorites, Show::Photos);
    settled(&library, "favorites", |view, _| {
        view.part == Part::Favorites && view.photos.len() == 2
    });
    let favorites = describe(&library);
    let copies = favorites.iter().map(|p| &p.copies).find(|c| c.len() == 3);
    let copies = copies.expect("it's in two folders and in the cloud");
    let copy = copies.iter().find(|c| c.service.is_some()).unwrap();
    assert_eq!(
        (copy.drive.as_str(), copy.path.as_str()),
        ("Google Photos", "IMG_1.jpg")
    );
    assert_eq!(
        (copy.uploaded, &copy.albums[..]),
        (Some(1_735_689_600_000), &["Trip to the sea".to_owned()][..])
    );
    library.show_only(Some(found.id), Part::All, Show::Albums(Kind::Person));
    settled(&library, "people", |view, _| {
        view.events
            .iter()
            .any(|e| e.name.as_deref() == Some("Ana") && e.photos == 2)
    });

    // Which photos would be lost with the account, and which aren't there?
    library.show(None);
    let filter = |inside, outside| Filter {
        inside,
        outside,
        ..Filter::default()
    };
    library.set_filter(filter(0, found.place));
    settled(&library, "not there", |view, _| view.photos.len() == 1);
    library.set_filter(Filter::default());

    // The folder goes, and it's still known what Google has.
    library.close(folder);
    settled(&library, "closing", |view, status| {
        status.sources.len() == 1 && view.photos.len() == 3
    });
    assert_eq!(snapshot(&export), before);
}

#[test]
fn an_export_and_the_library_it_came_from_stay_apart() {
    let temp = Temp::new("takeout-live");
    let export = temp.folder("export");
    let year = export.join("Takeout/Google Photos/Photos from 2023");
    fs::create_dir_all(&year).unwrap();
    picture(&year.join("IMG_1.jpg"), 40, 1);
    let about = year.join("IMG_1.jpg.supplemental-metadata.json");
    fs::write(about, note("one", "IMG_1.jpg", 1, "")).unwrap();
    // The library has that photo and a newer one, and wants a sign-in.
    let mut live = Cloud::new(&temp, "google", "Google Photos");
    fs::copy(year.join("IMG_1.jpg"), live.original("one")).unwrap();
    picture(&live.original("two"), 140, 2);
    live.add("one", 1, Photo::default());
    live.add("two", 2, Photo::default());
    live.library.owner = "me".into();
    live.library.code = "secret".into();
    live.library.sha1 = true;
    live.save();

    let library = open_with(&[&live], &temp.folder("library"));
    library.look_at(&export);
    let status = settled(&library, "reading", |_, status| {
        google(status).is_some_and(|g| g.photos == 1)
    });
    let exported = google(&status).unwrap().clone();
    assert!(!exported.connects);

    library.connect("google");
    let sign_in = wait("where to sign in", || library.status().sign_in);
    assert_eq!((sign_in.door, sign_in.busy), ("google", false));
    assert!(sign_in.page.starts_with("https://") && sign_in.error.is_none());
    library.cancel_sign_in();
    assert_eq!(library.status().sign_in, None);
    library.connect("google");
    wait("it once more", || library.status().sign_in);
    library.sign_in("google", "wrong".into());
    let why = wait("why not", || library.status().sign_in?.error);
    assert!(why.contains("doesn't know this code"), "{why}");
    library.sign_in("google", "secret".into());
    let online = |status: &Status| {
        status
            .sources
            .iter()
            .find(|s| s.online && s.connects)
            .cloned()
    };
    let status = settled(&library, "the list", |_, status| {
        online(status).is_some_and(|g| g.photos == 2)
    });
    assert!(status.sign_in.is_none() && status.error.is_none());
    let connected = online(&status).unwrap();
    assert_ne!(connected.id, exported.id);
    // It isn't somebody else's, only older.
    let still = status.sources.iter().find(|s| s.id == exported.id).unwrap();
    assert!(!still.connects && still.trouble.is_none() && still.photos == 1);
    library.show(Some(connected.id));
    // One of them turns out to be in the folder and in the export, too.
    settled(&library, "its photos", |_, _| {
        let copies = |photo: &Description| photo.copies.len();
        describe(&library).iter().map(copies).eq([1, 3])
    });

    // A sign-in only stays while it's of use.
    live.service.log();
    library.close(exported.id);
    settled(&library, "closing the export", |_, status| {
        !status.sources.iter().any(|s| s.id == exported.id)
    });
    assert!(!live.service.log().contains(&"sign out".into()));
    library.close(connected.id);
    wait("signing out", || {
        live.service
            .log()
            .contains(&"sign out".into())
            .then_some(())
    });
}
