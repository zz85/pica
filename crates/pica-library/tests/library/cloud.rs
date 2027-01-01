//! Cloud libraries, which are folders here.

use super::*;
use pica_cloud::pretend::{self, Photo, Pretend};
use pica_library::{
    Change, EVERYTHING, Filter, Found, Kind, Part, Service, Show, Source, View,
    log::Topic,
    stats::{Measure, Since},
};
use std::sync::atomic::Ordering;

/// A service, and the folder that has what's in it.
pub struct Cloud {
    pub service: Arc<Pretend>,
    pub home: PathBuf,
    pub library: pretend::Library,
}

impl Cloud {
    pub fn new(temp: &Temp, id: &'static str, name: &'static str) -> Self {
        Self::behind(temp, id, name, id)
    }

    /// Another account, if there's one behind the first door.
    fn behind(temp: &Temp, id: &'static str, name: &'static str, door: &'static str) -> Self {
        let home = temp.folder(door);
        let cloud = Self {
            service: Arc::new(Pretend::new(id, name, &home).behind(door)),
            home,
            library: pretend::Library::default(),
        };
        cloud.save();
        cloud
    }

    pub fn save(&self) {
        self.library.save(&self.home).unwrap();
    }

    /// Adds a photo, taken at noon on a day of February 2026.
    pub fn add(&mut self, id: &str, day: u32, more: Photo) -> &mut Photo {
        self.library.photos.push(Photo {
            id: id.into(),
            name: match more.name.is_empty() {
                true => format!("{id}.jpg"),
                false => more.name.clone(),
            },
            file: format!("{id}.jpg").into(),
            taken: format!("2026-02-{day:02}T12:00:00"),
            ..more
        });
        self.library.photos.last_mut().unwrap()
    }

    pub fn original(&self, id: &str) -> PathBuf {
        self.home.join(format!("{id}.jpg"))
    }
}

pub fn open_with(clouds: &[&Cloud], dir: &Path) -> Library {
    let services = clouds.iter().map(|c| c.service.clone() as Arc<dyn Service>);
    let library = Library::open_with(services.collect(), dir, || {}).unwrap();
    wait("opening", || library.status().ready.then_some(()));
    library
}

pub fn source(status: &Status, service: &str) -> Source {
    let mut sources = status.sources.iter();
    let found = sources.find(|s| s.service.as_deref() == Some(service));
    found.unwrap_or_else(|| panic!("{status:?}")).clone()
}

pub fn is_online(status: &Status, service: &str) -> bool {
    let mut sources = status.sources.iter();
    sources.any(|s| s.service.as_deref() == Some(service) && s.online)
}

/// Makes a folder part of the library.
pub fn keep_folder(library: &Library, folder: &Path, photos: usize) {
    library.look_at(folder);
    settled(library, "looking", |view, _| view.photos.len() == photos);
    library.keep(library.view().source.unwrap());
    settled(library, "keeping", |_, status| {
        status.unsharp == 0 && status.sources.iter().any(|s| s.kept)
    });
}

#[test]
fn photos_show_up_while_the_list_comes_in() {
    let temp = Temp::new("cloud-list");
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    for (i, id) in ["one", "two", "three"].into_iter().enumerate() {
        picture(&google.original(id), 60 * i as u8 + 40, i as u32 + 1);
        google.add(id, i as u32 + 1, Photo::default());
    }
    google.library.owner = "me".into();
    google.library.breaks = "it is asleep".into();
    google.library.slow = 1500;
    google.save();
    let library = open_with(&[&google], &temp.folder("library"));
    library.connect("google");
    // Two of them come first, and can be looked at.
    let status = settled(&library, "the first photos", |view, status| {
        view.source == Some(1) && view.photos.len() == 2 && source(status, "google").photos == 2
    });
    let id = source(&status, "google").id;
    assert_eq!(status.listing.get(&id), Some(&2));
    let photo = library.view().photos[0];
    library.sharpen(&[photo]);
    wait("a preview", || {
        library.take_updated().contains(&photo).then_some(())
    });
    assert!(
        !library.status().listing.is_empty(),
        "the list was here first"
    );

    // They stay if the list breaks off, next to the reason.
    let status = settled(&library, "the end of it", |_, status| {
        source(status, "google").trouble.is_some()
    });
    let trouble = source(&status, "google").trouble.unwrap();
    assert_eq!(trouble, "Can't update the list: it is asleep");
    assert!(status.listing.is_empty());
    assert_eq!(library.view().photos.len(), 2);

    // The next try starts without the words about the last one. Only at its end
    // is it known what's gone.
    google.library.breaks.clear();
    google.library.photos.remove(0);
    google.save();
    library.connect("google");
    let status = settled(&library, "another try", |_, status| {
        source(status, "google").trouble.is_none() && !status.listing.is_empty()
    });
    assert_eq!(source(&status, "google").photos, 2);
    settled(&library, "the whole list", |_, _| {
        let mut names = names(&library);
        names.sort();
        names == ["three.jpg", "two.jpg"]
    });
}

#[test]
fn photos_in_the_cloud_open_in_full() {
    let temp = Temp::new("cloud-large");
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    // It lies on its side in the list, but not in its pictures.
    let grey = |width, height| image::RgbImage::from_pixel(width, height, image::Rgb([90; 3]));
    let holiday = Photo {
        name: "Holiday.jpg".into(),
        ..Photo::default()
    };
    let photo = google.add("one", 1, holiday);
    (photo.width, photo.height) = (3000, 2000);
    grey(2000, 3000).save(google.original("one")).unwrap();
    let small = google.home.join("small one.jpg");
    grey(400, 600).save(small).unwrap();
    google.library.owner = "me".into();
    google.save();
    let library = open_with(&[&google], &temp.folder("library"));
    library.connect("google");
    settled(&library, "the photo", |view, _| view.photos.len() == 1);
    assert_eq!(library.view().shapes[0], 1.5);
    let photo = library.view().photos[0];
    library.sharpen(&[photo]);
    settled(&library, "its real shape", |view, _| {
        view.shapes[0] == 2.0 / 3.0
    });

    google.service.log();
    let open = library.opener();
    let pixels = |longest| {
        let opened = open(photo, longest).unwrap();
        assert_eq!(opened.full, (2000, 3000));
        (opened.pixels.height, opened.original)
    };
    // The thumbnail is here already.
    assert_eq!(pixels(None), (600, false));
    assert_eq!(google.service.log(), [""; 0]);
    assert_eq!(pixels(Some(2048)), (3000, true));
    assert_eq!(google.service.log(), ["Screen(2048) one"]);
    assert_eq!(pixels(Some(9000)), (3000, true));
    assert_eq!(google.service.log(), ["Full(3000) one"]);
    // It isn't fetched twice.
    assert_eq!(pixels(Some(2048)), (3000, true));
    assert_eq!(google.service.log(), [""; 0]);

    // One of another size comes from what's on the disk, because it's large enough.
    assert_eq!(pixels(Some(1000)), (3000, true));
    assert_eq!(google.service.log(), [""; 0]);

    // Without a connection there's still the thumbnail.
    fs::remove_file(google.original("one")).unwrap();
    fs::remove_dir_all(temp.0.join("library/closeups")).unwrap();
    assert_eq!(pixels(Some(1500)), (600, false));

    // All of that was counted, and still is the next time.
    let timings = |library: &Library, since| library.reporter()(since).unwrap().timings;
    let now = timings(&library, Since::Launch);
    let count = |measure| now.of(measure).count();
    let opened = [
        Measure::OpenThumb,
        Measure::OpenCloud,
        Measure::OpenMemory,
        Measure::OpenDisk,
        Measure::OpenDrive,
    ];
    assert_eq!(opened.map(count), [2, 2, 1, 1, 0]);
    let fetched = [
        Measure::FetchSmall,
        Measure::FetchScreen,
        Measure::FetchFull,
        Measure::FetchFailed,
        Measure::Sharpen,
    ];
    assert_eq!(fetched.map(count), [1, 1, 1, 1, 1]);
    let large = now.of(Measure::FetchScreen);
    assert!(large.bytes() > 10_000 && large.within(0.5) <= large.longest());
    let services: Vec<&str> = now.services(Measure::FetchScreen).map(|s| s.0).collect();
    assert_eq!(services, ["google"]);
    assert_eq!(timings(&library, Since::Ever), now);

    // The console has them one by one, by name, and says what went wrong. The ID
    // stays out of it.
    let lines = library.stats().log.lines();
    let fetches = lines
        .iter()
        .filter(|l| l.words.starts_with("Holiday.jpg: "));
    let fetches: Vec<_> = fetches
        .map(|line| (line.topic, &line.words[13..], line.bytes > 0))
        .collect();
    assert_eq!(
        fetches[..3],
        [
            (Topic::Cloud, "preview, 400 × 600", true),
            (Topic::Cloud, "window size, 2000 × 3000", true),
            (Topic::Cloud, "every pixel, 2000 × 3000", true),
        ]
    );
    let (topic, words, any) = fetches[3];
    assert!(topic == Topic::Problem && words.starts_with("no window size. ") && !any);
    assert_eq!(fetches.len(), 4);
    let said = |words: &str| lines.iter().any(|line| line.words == words);
    assert!(said("Connected") && said("The whole list: 1 photo, 0 albums"));
    for who in ["Memory", "Kept"] {
        assert!(lines.iter().any(|l| l.who == who && l.took.is_some()));
    }
    assert_eq!(library.stats().log.loading.load(Ordering::Relaxed), 0);
    library.flush();
    assert_eq!(timings(&library, Since::Today), now);
    let views = count(Measure::Rebuild);
    drop(open);
    drop(library);
    let library = open_with(&[], &temp.0.join("library"));
    let later = timings(&library, Since::Month);
    assert_eq!(later.of(Measure::FetchScreen), large);
    assert!(later.of(Measure::Rebuild).count() > views);
    let report = library.reporter()(Since::Launch).unwrap();
    assert_eq!(report.timings.of(Measure::FetchScreen).count(), 0);
    assert!(report.thumbs > 0 && report.catalog > 0 && report.memory > 0);
}

#[test]
fn the_cloud_is_browsed_and_downloaded_from() {
    let temp = Temp::new("cloud");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    for (i, id) in ["first", "second", "third", "gone"].into_iter().enumerate() {
        picture(&amazon.original(id), 60 * i as u8 + 40, i as u32 + 1);
        amazon.add(id, i as u32 + 1, Photo::default());
    }
    amazon.save();
    // One of them is already on this computer, and in the library.
    fs::copy(amazon.original("second"), photos.join("mine.jpg")).unwrap();

    let library = open_with(&[&amazon], &dir);
    let doors: Vec<_> = library.doors().map(|door| (door.id, door.name)).collect();
    assert_eq!(doors, [("amazon", "Amazon Photos")]);
    keep_folder(&library, &photos, 1);
    let mine = library.view().photos[0];
    assert!(amazon.service.log().is_empty(), "nobody asked for it");

    library.connect("amazon");
    let error = wait("nobody is signed in", || library.status().error);
    assert!(error.contains("Sign in"), "{error}");
    library.dismiss_error();
    amazon.library.owner = "me".into();
    amazon.save();
    library.connect("amazon");
    let status = settled(&library, "the list", |view, status| {
        view.photos.len() == 4 && view.source == Some(2) && is_online(status, "amazon")
    });
    let cloud = source(&status, "amazon");
    assert!(!cloud.kept && cloud.can_search && cloud.trouble.is_none());
    settled(&library, "counting", |_, status| {
        let cloud = source(status, "amazon");
        (cloud.photos, cloud.new) == (4, 3)
    });
    assert_eq!(library.view().photos[2], mine);
    let first = library.view().photos[3];
    assert!(library.tiles().tile(2, first).iter().all(|&b| b == 0));

    // Signed out, or in a tunnel, the timeline stays.
    amazon.library.owner.clear();
    amazon.library.photos.retain(|photo| photo.id != "gone");
    amazon.save();
    library.connect("amazon");
    let status = settled(&library, "trouble", |_, status| {
        source(status, "amazon").trouble.is_some()
    });
    assert!(!is_online(&status, "amazon"));
    assert_eq!(library.view().photos.len(), 4);
    amazon.library.owner = "me".into();
    amazon.save();
    library.connect("amazon");
    settled(&library, "the new list", |view, status| {
        view.photos.len() == 3 && is_online(status, "amazon")
    });

    library.take_updated();
    assert!(!library.thumbs().has(first));
    library.sharpen(&[first]);
    wait("a preview", || {
        library.take_updated().contains(&first).then_some(())
    });
    assert!(is_grey(&library, first, 40));
    assert!(library.tiles().tile(2, first).iter().any(|&b| b != 0));

    // Only what isn't here yet is downloaded, into a folder that is kept.
    let downloads = temp.0.join("downloads");
    library.download(vec![mine, first], &downloads);
    library.show(None);
    settled(&library, "the download", |view, status| {
        view.source.is_none() && view.photos.len() == 2 && status.download.is_none()
    });
    assert_eq!(*library.view().photos, [mine, first]);
    assert_eq!(fs::read_dir(&downloads).unwrap().count(), 1);
    // An original isn't one of the pictures to look at.
    let now = library.stats().now();
    let size = fs::metadata(downloads.join("first.jpg")).unwrap().len();
    let original = now.of(Measure::Download);
    assert_eq!((original.count(), original.bytes()), (1, size));
    assert_eq!(now.of(Measure::FetchFull).count(), 0);
    let lines = library.stats().log.lines();
    let line = lines.iter().find(|l| l.words == "first.jpg: original file");
    assert_eq!(line.map(|line| line.bytes), Some(size));

    let described = library.describe(first).unwrap();
    let [local, remote] = &described.copies[..] else {
        panic!("{described:?}")
    };
    assert!(local.path.ends_with("downloads/first.jpg"));
    // Windows has two ways to write where that is.
    let location = local
        .location
        .as_ref()
        .and_then(|at| at.canonicalize().ok());
    assert_eq!(location, downloads.join("first.jpg").canonicalize().ok());
    assert_eq!(remote.service.as_deref(), Some("amazon"));
    assert_eq!((&*remote.path, described.details.width), ("first.jpg", 900));
    assert_eq!(library.status().downloads.as_ref(), Some(&downloads));
    library.download(vec![first], &downloads);
    let error = wait("saying there's nothing to do", || library.status().error);
    assert!(error.contains("already"), "{error}");
    library.dismiss_error();

    // What was done to a photo in the cloud counts for a copy that turns up here.
    library.show(Some(2));
    settled(&library, "the cloud", |view, _| view.source == Some(2));
    let third = library.view().photos[0];
    let mark = Mark::default().with_stars(4).with_flag(Flag::Pick);
    let mut edit = pica_edit::Edit::default();
    edit.adjust.set(pica_edit::Slider::EXPOSURE, 0.5);
    library.set_marks(vec![(third, mark)]);
    library.set_edits(vec![(third, edit.clone())]);
    library.show(None);
    fs::copy(amazon.original("third"), photos.join("copy.jpg")).unwrap();
    wait("the copy to be recognised", || {
        let view = library.view();
        let here = view.photos.len() == 3 && view.source.is_none();
        let copy = view.photos.iter().find(|p| ![mine, first].contains(p))?;
        let same = library.marks().get(*copy).stars() == 4 && library.edit(*copy).is_some();
        (here && same && library.describe(*copy).unwrap().copies.len() == 2).then_some(())
    });
    let view = library.view();
    let copy = view.photos.iter().find(|p| ![mine, first].contains(p));
    let now = library.marks().get(*copy.unwrap());
    assert!(now.flag() == Flag::Pick && now.is_edited());
    assert_eq!(*library.edit(*copy.unwrap()).unwrap(), edit);

    // Closing the cloud takes away what only it had.
    library.close(2);
    settled(&library, "closing", |view, status| {
        view.photos.len() == 3 && !status.sources.iter().any(|s| s.service.is_some())
    });
    let left: i64 = open_catalog(&dir)
        .query_row("SELECT COUNT(*) FROM photo", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 3);
}

#[test]
fn photos_in_the_cloud_are_exported() {
    use pica_edit::{Edit, Slider};
    let temp = Temp::new("cloud-export");
    let (dir, out) = (temp.folder("library"), temp.0.join("out"));
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    google.library.sha1 = true;
    google.library.owner = "me".into();
    for (day, id) in [(1, "edited"), (2, "plain")] {
        google.add(id, day, Photo::default());
    }
    camera_picture(&google.original("edited"), 1);
    picture(&google.original("plain"), 60, 2);
    google.save();
    let library = open_with(&[&google], &dir);
    library.connect("google");
    settled(&library, "the list", |view, status| {
        view.photos.len() == 2 && is_online(status, "google")
    });
    let [plain, edited] = library.view().photos[..] else {
        panic!()
    };
    let mut edit = Edit::default();
    edit.adjust.set(Slider::EXPOSURE, 1.0);
    library.set_edits(vec![(edited, edit)]);

    google.service.log();
    library.export(vec![plain, edited], &out, Recipe::default());
    settled(&library, "exporting", |_, status| {
        let done = fs::read_dir(&out).map_or(0, |files| files.count());
        status.export.is_none() && done == 2
    });
    // An untouched one is the very file that's in the cloud.
    assert_eq!(
        fs::read(out.join("plain.jpg")).unwrap(),
        fs::read(google.original("plain")).unwrap()
    );
    // The other is upright and a stop brighter, and the camera's name comes along.
    let file = out.join("edited.jpg");
    let details = pica_library::media::read(&file).unwrap().details;
    assert_eq!((details.width, details.height), (600, 900));
    assert_eq!(details.camera.as_deref(), Some("Camera1"));
    let top = image::open(&file).unwrap().to_rgb8().get_pixel(300, 5)[0];
    assert!((158..=184).contains(&top), "{top}");

    // Each was fetched once, and nothing is left of that but what was exported.
    let mut asked = google.service.log();
    asked.retain(|call| call.starts_with("download"));
    asked.sort();
    assert_eq!(asked, ["download edited", "download plain"]);
    let now = library.stats().now();
    assert_eq!(now.of(Measure::Download).count(), 2);
    assert_eq!(now.of(Measure::Export).count(), 2);
    let folders = || {
        let entries = fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap());
        entries.filter(|e| e.path().is_dir()).count()
    };
    let before = folders();
    let small = Recipe {
        longest: Some(300),
        ..Recipe::default()
    };
    library.export(vec![plain], &out, small);
    settled(&library, "exporting a small one", |_, status| {
        status.export.is_none() && out.join("plain 2.jpg").exists()
    });
    assert_eq!(folders(), before);
    // It's still only in the cloud.
    assert_eq!(library.describe(plain).unwrap().copies.len(), 1);

    // Signed out, it says so, and not that a drive is missing.
    google.library.owner.clear();
    google.save();
    let explained = |words: &str| {
        library.export(vec![plain], &out, Recipe::default());
        let error = wait("an explanation", || library.status().error);
        assert!(
            error.starts_with("One photo couldn't be exported"),
            "{error}"
        );
        assert!(error.contains(words) && !error.contains("drive"), "{error}");
        library.dismiss_error();
    };
    explained("Sign in to Google Photos");
    assert!(!is_online(&library.status(), "google"));
    explained("can't be reached right now");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 3);
}

/// Saves a smaller version of a picture.
fn shrink(from: &Path, to: &Path) {
    let picture = image::open(from).unwrap();
    let small = picture.resize(600, 400, image::imageops::FilterType::Triangle);
    small.to_rgb8().save(to).unwrap();
}

#[test]
fn one_shot_in_many_places_is_shown_once() {
    let temp = Temp::new("versions");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    // On the laptop, in full at Amazon, and smaller at Google.
    for day in 1..=4 {
        let name = format!("2026-02-0{day}_12-00-00.png");
        scene(&photos.join(&name), day, 0);
    }
    let on_laptop = |day: u32| photos.join(format!("2026-02-0{day}_12-00-00.png"));
    fs::copy(on_laptop(1), amazon.original("a1")).unwrap();
    amazon.add("a1", 1, Photo::default());
    let small = Photo {
        width: 600,
        height: 400,
        reduced: true,
        ..Photo::default()
    };
    for (id, day, name) in [("g1", 1, "2026-02-01_12-00-00.jpg"), ("g2", 2, "Party.jpg")] {
        shrink(&on_laptop(day), &google.original(id));
        let name = name.into();
        google.add(
            id,
            day,
            Photo {
                name,
                ..small.clone()
            },
        );
    }
    // Another picture of the same second, and one that nobody else has.
    scene(&google.original("g3"), 77, 0);
    google.add("g3", 3, small.clone());
    scene(&google.original("g5"), 5, 0);
    google.add("g5", 5, small);
    for cloud in [&mut amazon, &mut google] {
        cloud.library.owner = "me".into();
        cloud.save();
    }

    let library = open_with(&[&amazon, &google], &dir);
    keep_folder(&library, &photos, 4);
    for service in ["amazon", "google"] {
        library.connect(service);
        settled(&library, service, |_, status| is_online(status, service));
        library.keep(source(&library.status(), service).id);
    }
    library.show(None);
    // Party.jpg is only recognised by what it looks like.
    settled(&library, "one of each", |view, _| {
        view.source.is_none() && view.photos.len() == 6
    });
    let all = library.view().photos.clone();
    let [fifth, .., second, first] = all[..] else {
        panic!("{all:?}")
    };
    let path = |photo| library.describe(photo).unwrap().copies[0].path.clone();
    assert_eq!(path(fifth), "g5.jpg");
    assert!(path(first).ends_with("photos/2026-02-01_12-00-00.png"));
    let described = library.describe(first).unwrap();
    assert_eq!((described.copies.len(), described.others.len()), (2, 1));
    let (small, smaller) = &described.others[0];
    assert!(smaller.copies[0].reduced && smaller.details.width == 600);
    assert_eq!(library.versions(*small), library.versions(first));

    // Each library shows its own version.
    library.show(Some(source(&library.status(), "google").id));
    settled(&library, "google", |view, _| view.photos.len() == 4);
    assert_eq!(library.view().photos[3], *small);
    library.show(None);

    // Where a shot is counts for all its versions.
    let place = |service| source(&library.status(), service).place;
    let laptop = library.status().sources[0].place;
    let only = |inside, outside, left: &[u32]| {
        library.set_filter(Filter {
            inside,
            outside,
            ..Filter::default()
        });
        settled(&library, "a filter", |view, _| {
            view.source.is_none() && *view.photos == *left
        });
    };
    only(laptop | place("google"), 0, &[second, first]);
    only(place("amazon") | place("google"), 0, &[first]);
    // Two of the same second don't look the same.
    let nowhere_else: Vec<u32> = all[1..4]
        .iter()
        .copied()
        .filter(|photo| path(*photo).contains("photos/"))
        .collect();
    assert_eq!(nowhere_else.len(), 2);
    only(laptop, place("amazon") | place("google"), &nowhere_else);
    library.set_filter(Filter::default());

    // So does what the user thinks of it.
    library.set_marks(vec![(first, Mark::default().with_stars(5))]);
    assert_eq!(library.marks().get(*small).stars(), 5);
    let mut edit = pica_edit::Edit::default();
    edit.adjust.set(pica_edit::Slider::EXPOSURE, 0.5);
    library.set_edits(vec![(*small, edit.clone())]);
    assert_eq!(*library.edit(first).unwrap(), edit);

    // The user knows better.
    library.link(&library.versions(first), false);
    settled(&library, "two shots", |view, _| view.photos.len() == 7);
    assert_eq!(library.versions(first), [first]);
    library.flush();
    drop(library);
    let library = open_with(&[&amazon, &google], &dir);
    settled(&library, "still two shots", |view, status| {
        view.photos.len() == 7 && is_online(status, "google")
    });
    library.link(&[first, *small], true);
    settled(&library, "one again", |view, _| view.photos.len() == 6);
    assert_eq!(library.marks().get(*small).stars(), 5);
}

#[test]
fn every_version_is_shown_before_it_goes_to_the_trash() {
    let temp = Temp::new("reject-versions");
    let photos = temp.folder("photos");
    let name = |day| format!("2026-02-0{day}_12-00-00.png");
    for day in 1..=2 {
        scene(&photos.join(name(day)), day, 0);
    }
    fs::create_dir(photos.join("small")).unwrap();
    shrink(&photos.join(name(1)), &photos.join("small").join(name(1)));
    let library = open(&temp.folder("library"));
    library.look_at(&photos);
    settled(&library, "all files", |view, _| view.photos.len() == 3);
    // Two files on drives are only the same shot if the user says so.
    let same = library.view().photos[1..].to_vec();
    library.link(&same, true);
    settled(&library, "one of each", |view, _| view.photos.len() == 2);
    let photo = library.view().photos[1];
    let versions = library.versions(photo);
    assert_eq!(versions.len(), 2);

    library.set_marks(vec![(photo, Mark::default().with_flag(Flag::Reject))]);
    let rejects = library.rejects()(library.view().source).unwrap();
    assert_eq!((rejects.photos, rejects.files()), (2, 2));
    library.set_filter(Filter {
        flag: Some(Flag::Reject),
        ..Filter::default()
    });
    settled(&library, "all that would go", |view, _| {
        view.photos.len() == 2 && versions.iter().all(|v| view.photos.contains(v))
    });
}

#[test]
fn a_cloud_library_has_albums_people_and_favorites() {
    let temp = Temp::new("albums");
    let dir = temp.folder("library");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    for (i, id) in ["beach", "dog", "ada", "secret"].into_iter().enumerate() {
        picture(&amazon.original(id), 40 * i as u8 + 40, i as u32 + 1);
        amazon.add(id, i as u32 + 1, Photo::default());
    }
    let photos = &mut amazon.library.photos;
    photos[0].position = Some((36.4, 25.4));
    photos[1].favorite = true;
    photos[3].hidden = true;
    let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
    let library = &mut amazon.library;
    library.owner = "me".into();
    library.albums = [
        ("Holiday".into(), list(&["beach", "dog"])),
        ("Home".into(), list(&["ada"])),
    ]
    .into();
    library.people = [("Ada".into(), list(&["ada", "beach"]))].into();
    library.things = [("Dog".into(), list(&["dog", "secret"]))].into();
    amazon.save();

    let library = open_with(&[&amazon], &dir);
    library.connect("amazon");
    let status = settled(&library, "the list", |view, status| {
        view.photos.len() == 3
            && is_online(status, "amazon")
            && source(status, "amazon").contents.albums == [2, 1, 0, 1]
    });
    let [ada, dog, beach] = library.view().photos[..] else {
        panic!("the hidden one shows")
    };
    let cloud = source(&status, "amazon");
    assert_eq!((cloud.contents.favorites, cloud.contents.hidden), (1, 1));
    assert_eq!(cloud.photos, 3);
    let id = Some(cloud.id);
    let shows = |what: &str, part: Part, photos: &[u32]| {
        library.show_only(id, part.clone(), Show::Photos);
        settled(&library, what, |view, _| {
            view.part == part && *view.photos == *photos
        });
    };
    shows("favorites", Part::Favorites, &[dog]);
    library.show_only(id, Part::Hidden, Show::Photos);
    settled(&library, "hidden", |view, _| {
        view.part == Part::Hidden && view.photos.len() == 1
    });
    assert!(names(&library)[0].starts_with("secret"));

    // Albums by date, with one photo for each.
    library.show_only(id, Part::All, Show::Albums(Kind::Album));
    settled(&library, "albums", |view, _| view.albums.len() == 2);
    let view = library.view();
    let about: Vec<_> = view
        .events
        .iter()
        .map(|e| (e.name.clone().unwrap(), e.photos))
        .collect();
    assert_eq!(about, [("Home".into(), 1), ("Holiday".into(), 2)]);
    assert_eq!(view.photos[0], ada);
    shows("an album", Part::Album(view.albums[1]), &[dog, beach]);
    assert_eq!(library.view().name.as_deref(), Some("Holiday"));
    // What's hidden isn't in what it's of, either.
    library.show_only(id, Part::All, Show::Albums(Kind::Thing));
    settled(&library, "things", |view, _| view.albums.len() == 1);
    let view = library.view();
    assert_eq!((view.events[0].photos, &*view.photos), (1, &[dog][..]));
    shows("a thing", Part::Album(view.albums[0]), &[dog]);
    library.show_only(id, Part::All, Show::Albums(Kind::Person));
    settled(&library, "people", |view, _| {
        view.show == Show::Albums(Kind::Person) && view.events[0].photos == 2
    });
    shows(
        "a person",
        Part::Album(library.view().albums[0]),
        &[ada, beach],
    );
    // Only the photos themselves go to another source.
    library.show(None);
    settled(&library, "the library", |view, _| view.part == Part::All);

    // Words are looked for here, and by the service.
    let search = library.searcher();
    let find = |words: &str| search(id, words, &mut |_| Ok(())).unwrap();
    let dogs = find("dog");
    assert_eq!(dogs.photos, [dog], "the hidden one is left out");
    assert_eq!(find("holiday").photos, [dog, beach]);
    assert_eq!(find("Greece").photos, [beach]);
    assert_eq!(find("holiday 2026 greece").photos, [beach]);
    assert_eq!(
        find("a dog on the sofa").parts,
        [("Amazon Photos thinks so".into(), 1)]
    );
    assert!(find("holiday 2025").photos.is_empty() && find("%").photos.is_empty());
    let found = Part::Found(Arc::new(dogs));
    shows("what was found", found, &[dog]);
    assert_eq!(library.view().events[0].photos, 1);

    // The album was renamed, and one photo left it.
    let holiday = amazon.library.albums.remove("Holiday").unwrap();
    amazon
        .library
        .albums
        .insert("Greece".into(), holiday[..1].to_vec());
    amazon.library.things.clear();
    amazon.save();
    library.connect("amazon");
    settled(&library, "changes", |_, status| {
        source(status, "amazon").contents.albums == [2, 1, 0, 0]
    });
    let described = library.describe(beach).unwrap();
    assert_eq!(described.copies[0].albums, ["Greece"]);

    // It still knows all that when it can't be reached.
    amazon.library.owner.clear();
    amazon.save();
    library.connect("amazon");
    settled(&library, "trouble", |_, status| {
        !is_online(status, "amazon")
    });
    assert_eq!(find("greece").photos, [beach]);
}

#[test]
fn a_list_only_tells_what_changed() {
    let temp = Temp::new("cloud-news");
    let dir = temp.folder("library");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    for (i, id) in ["one", "two", "three"].into_iter().enumerate() {
        picture(&amazon.original(id), 60 * i as u8 + 40, i as u32 + 1);
        amazon.add(id, i as u32 + 1, Photo::default());
    }
    let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
    amazon.library.owner = "me".into();
    amazon.library.albums = [
        ("Home".into(), list(&["one", "two"])),
        ("Trip".into(), list(&["three"])),
        ("Old".into(), list(&["one"])),
    ]
    .into();
    amazon.save();
    // What the last list said, in the words of the console.
    let listed = |library: &Library| {
        let before = library.stats().log.lines().len();
        library.connect("amazon");
        wait("a list", || {
            let lines = library.stats().log.lines();
            let mut lines = lines[before..].iter().filter(|l| l.topic == Topic::Cloud);
            let starts = ["The whole list: ", "What's new: ", "Nothing is new"];
            let line = lines.find(|l| starts.iter().any(|start| l.words.starts_with(start)));
            line.map(|line| line.words.to_string())
        })
    };
    let albums_of = |library: &Library, name: &str| {
        let photos = library.view().photos.to_vec();
        let mut photos = photos.into_iter().map(|p| library.describe(p).unwrap());
        let photo = photos.find(|photo| photo.copies[0].path == name);
        photo.map(|photo| photo.copies[0].albums.clone())
    };
    let library = open_with(&[&amazon], &dir);
    assert_eq!(listed(&library), "The whole list: 3 photos, 3 albums");
    settled(&library, "the photos", |view, _| view.photos.len() == 3);
    assert_eq!(listed(&library), "Nothing is new");

    // One has gone, one is another, and so is an album.
    amazon.library.photos.remove(1);
    amazon.library.photos[1].name = "renamed.jpg".into();
    amazon
        .library
        .albums
        .insert("Home".into(), list(&["three"]));
    amazon.library.albums.remove("Old");
    amazon.save();
    assert_eq!(listed(&library), "What's new: 1 photo, 1 album");
    settled(&library, "the news", |view, status| {
        view.photos.len() == 2 && source(status, "amazon").contents.albums[0] == 2
    });
    assert_eq!(albums_of(&library, "one.jpg"), Some(Vec::new()));
    let both = Some(vec!["Home".to_owned(), "Trip".into()]);
    assert_eq!(albums_of(&library, "renamed.jpg"), both);
    drop(library);

    // It goes on from there the next time Pica runs, unless the list breaks off.
    amazon.library.photos[0].name = "first.jpg".into();
    amazon.library.breaks = "it is asleep".into();
    amazon.save();
    let library = open_with(&[&amazon], &dir);
    settled(&library, "the end of it", |_, status| {
        source(status, "amazon").trouble.is_some()
    });
    amazon.library.breaks.clear();
    amazon.save();
    assert_eq!(listed(&library), "What's new: 1 photo, 0 albums");
    library.show(Some(source(&library.status(), "amazon").id));
    settled(&library, "the last news", |view, _| view.photos.len() == 2);
    assert_eq!(albums_of(&library, "first.jpg"), Some(Vec::new()));
    drop(library);

    // A service that lost its notes tells everything, and nothing stays from before.
    let notes = Cloud {
        service: Arc::new(Pretend::new("amazon", "Amazon Photos", &amazon.home)),
        home: amazon.home.clone(),
        library: amazon.library.clone(),
    };
    amazon = notes;
    amazon.library.photos.remove(0);
    amazon.library.albums.remove("Trip");
    amazon.save();
    let library = open_with(&[&amazon], &dir);
    settled(&library, "what's left", |_, status| {
        let amazon = source(status, "amazon");
        (amazon.photos, amazon.contents.albums[0]) == (1, 1)
    });
    library.show(Some(source(&library.status(), "amazon").id));
    settled(&library, "the one", |view, _| view.photos.len() == 1);
    assert_eq!(
        albums_of(&library, "renamed.jpg"),
        Some(vec!["Home".to_owned()])
    );
}

#[test]
fn a_search_has_something_before_a_service_answers() {
    let temp = Temp::new("answers");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    for (i, id) in ["boat", "gull", "sea", "secret"].into_iter().enumerate() {
        picture(&amazon.original(id), 40 * i as u8 + 40, i as u32 + 1);
        amazon.add(id, i as u32 + 1, Photo::default());
    }
    amazon.library.photos[3].hidden = true;
    let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
    amazon.library.owner = "me".into();
    amazon.library.albums = [("Seagulls".into(), list(&["sea"]))].into();
    amazon.library.things = [
        ("Gull".into(), list(&["gull", "secret"])),
        ("Sea".into(), list(&["sea", "gull", "boat"])),
    ]
    .into();
    amazon.save();
    let library = open_with(&[&amazon], &temp.folder("library"));
    library.connect("amazon");
    settled(&library, "the list", |view, status| {
        view.photos.len() == 3 && source(status, "amazon").contents.albums == [1, 0, 0, 2]
    });
    let [sea, gull, boat] = library.view().photos[..] else {
        panic!("the hidden one shows")
    };

    // Each answer of the service comes after what there was, and only once.
    let search = library.searcher();
    let ask = || {
        let mut told = Vec::new();
        let all = search(Some(EVERYTHING), "seagull", &mut |found| {
            told.push(found);
            Ok(())
        });
        (told, all.unwrap())
    };
    let (told, all) = ask();
    let photos: Vec<&[u32]> = told.iter().map(|found| &*found.photos).collect();
    assert_eq!(photos, [&[sea][..], &[sea, gull], &[sea, gull, boat]]);
    assert!(
        told.iter()
            .all(|found| found.asking == Some("Amazon Photos"))
    );
    let sizes = |found: &Found| found.parts.iter().map(|part| part.1).collect::<Vec<_>>();
    assert!(told.iter().map(sizes).eq([vec![1], vec![1, 1], vec![1, 2]]));
    assert_eq!((&all.photos, all.asking), (&told[2].photos, None));
    assert!(all.is_same_search(&told[0]));
    let now = library.stats().now();
    let counts = [Measure::Search, Measure::SearchCloud].map(|m| now.of(m).count());
    assert_eq!(counts, [1, 1]);

    // If nobody takes it, it's over.
    let stopped = search(Some(EVERYTHING), "seagull", &mut |_| anyhow::bail!("gone"));
    assert!(stopped.is_err());

    // What's here is found without the service, too.
    amazon.library.owner.clear();
    amazon.save();
    let (told, all) = ask();
    assert_eq!(
        (told.len(), &*all.photos, all.asking),
        (1, &[sea][..], None)
    );
    assert!(all.trouble.is_some());
}

#[test]
fn everything_shows_each_photo_once() {
    let temp = Temp::new("everything");
    let [mut mine, mut yours] = two_accounts(&temp);
    yours.library.code.clear();
    yours.library.albums = [("Trip".into(), vec!["yours".into()])].into();
    yours.save();
    // One that's hidden is in none of the lists, and neither is what's in the trash.
    for (id, day) in [("hidden", 5), ("trashed", 6)] {
        picture(&mine.original(id), 180 + day as u8, day);
        let photo = mine.add(id, day, Photo::default());
        (photo.hidden, photo.trashed) = (id == "hidden", id == "trashed");
    }
    mine.library.albums = [("Trip".into(), vec!["mine".into()])].into();
    mine.save();
    // The first has one of those from the cloud in it.
    let [kept, looking] = ["kept", "looking"].map(|name| temp.folder(name));
    fs::copy(
        mine.original("common"),
        kept.join("2026-02-01_12-00-00.jpg"),
    )
    .unwrap();
    picture(&kept.join("2026-02-10_12-00-00.jpg"), 10, 7);
    picture(&looking.join("2026-02-11_12-00-00.jpg"), 20, 8);

    let library = open_with(&[&mine, &yours], &temp.folder("library"));
    keep_folder(&library, &kept, 2);
    library.look_at(&looking);
    settled(&library, "looking", |view, _| view.photos.len() == 1);
    for door in ["google", "google-2"] {
        library.connect(door);
        settled(&library, door, |view, status| {
            let mut sources = status.sources.iter();
            let source = sources.find(|s| s.door.as_deref() == Some(door));
            source.is_some_and(|s| s.photos == 2 && view.source == Some(s.id))
        });
    }
    library.show(None);
    settled(&library, "the library", |view, _| view.photos.len() == 2);
    library.show(Some(EVERYTHING));
    let all = |view: &View| view.source == Some(EVERYTHING) && view.photos.len() == 5;
    settled(&library, "everything", |view, _| all(view));
    let copies = |photo: &Description| photo.copies.len();
    assert!(describe(&library).iter().map(copies).eq([1, 1, 1, 1, 3]));

    // Its parts are those of all of them.
    let part = |part, show| library.show_only(Some(EVERYTHING), part, show);
    part(Part::All, Show::Albums(Kind::Album));
    settled(&library, "all albums", |view, _| view.photos.len() == 2);
    part(Part::Hidden, Show::Photos);
    settled(&library, "what's hidden", |view, _| {
        view.part == Part::Hidden && view.photos.len() == 1
    });
    let find = |source| library.searcher()(source, "yours", &mut |_| Ok(())).unwrap();
    let found = find(Some(EVERYTHING));
    assert_eq!(found.photos.len(), 1);
    assert!(find(None).photos.is_empty());

    // What goes away with a source isn't in it any more.
    library.show(Some(EVERYTHING));
    settled(&library, "everything again", |view, _| all(view));
    let mut sources = library.status().sources.into_iter();
    let closed = sources.find(|s| s.door.as_deref() == Some("google-2"));
    library.close(closed.unwrap().id);
    settled(&library, "one less", |view, _| {
        view.source == Some(EVERYTHING) && view.photos.len() == 4
    });
}

/// Two accounts at one service, which have one photo in common. The second wants a
/// sign-in.
fn two_accounts(temp: &Temp) -> [Cloud; 2] {
    let mut accounts = ["google", "google-2"].map(|door| {
        let mut cloud = Cloud::behind(temp, "google", "Google Photos", door);
        picture(&cloud.original("common"), 40, 1);
        cloud.add("common", 1, Photo::default());
        cloud.library.sha1 = true;
        cloud
    });
    let [mine, yours] = &mut accounts;
    picture(&mine.original("mine"), 90, 2);
    mine.add("mine", 2, Photo::default());
    mine.library.owner = "me@example.com".into();
    picture(&yours.original("yours"), 140, 3);
    yours.add("yours", 3, Photo::default());
    yours.library.owner = "you@example.com".into();
    yours.library.code = "secret".into();
    accounts.iter().for_each(Cloud::save);
    accounts
}

#[test]
fn several_accounts_of_one_service_are_libraries_of_their_own() {
    let temp = Temp::new("accounts");
    let [mine, yours] = two_accounts(&temp);
    let dir = temp.folder("library");
    let library = open_with(&[&mine, &yours], &dir);
    library.connect("google");
    let status = settled(&library, "the first", |view, _| view.photos.len() == 2);
    let first = source(&status, "google");
    // There's nothing to tell it apart from.
    assert_eq!((&*first.drive, first.owner), ("Google Photos", None));

    library.connect("google-2");
    let sign_in = wait("where to sign in", || library.status().sign_in);
    assert_eq!(sign_in.door, "google-2");
    library.sign_in("google-2", "secret".into());
    let both = |status: &Status| {
        let online = status.sources.iter().filter(|s| s.online && s.photos == 2);
        online.count() == 2
    };
    let status = settled(&library, "the second", |view, status| {
        both(status) && view.source != Some(first.id) && view.photos.len() == 2
    });
    assert!(status.sign_in.is_none() && status.error.is_none());
    let about = |status: &Status| -> Vec<(String, Option<String>)> {
        let sources = status.sources.iter();
        sources.map(|s| (s.drive.clone(), s.door.clone())).collect()
    };
    let named = [
        (
            "Google Photos (me@example.com)".into(),
            Some("google".into()),
        ),
        (
            "Google Photos (you@example.com)".into(),
            Some("google-2".into()),
        ),
    ];
    assert_eq!(about(&status), named);
    // The photo that's in both is one, and says where it is.
    let names = |photo: &Description| -> Vec<String> {
        photo.copies.iter().map(|copy| copy.drive.clone()).collect()
    };
    let second = library.view().source;
    let found: Vec<_> = describe(&library).iter().map(names).collect();
    assert_eq!(
        found,
        [
            vec![named[1].0.clone()],
            vec![named[0].0.clone(), named[1].0.clone()]
        ]
    );

    // What the user does to one stays there.
    let common = library.view().photos[1];
    yours.service.log();
    mine.service.log();
    library.change(second.unwrap(), Change::Favorite(true), vec![common]);
    let done = wait("a favorite", || library.take_done().pop());
    assert_eq!((&done.name, done.photos), (&named[1].0, vec![common]));
    assert_eq!(mine.service.log(), [""; 0]);

    // Both are back after a restart, each with its own sign-in.
    drop(library);
    let library = open_with(&[&mine, &yours], &dir);
    let status = settled(&library, "both again", |_, status| both(status));
    assert_eq!(about(&status), named);
    mine.service.log();
    yours.service.log();
    library.close(first.id);
    settled(&library, "closing one", |_, status| {
        status.sources.len() == 1 && status.sources[0].owner.is_none()
    });
    wait("signing out", || {
        let log = mine.service.log();
        log.contains(&"sign out".into()).then_some(())
    });
    assert!(!yours.service.log().contains(&"sign out".into()));
}

#[test]
fn an_account_is_only_connected_once() {
    let temp = Temp::new("same-account");
    let [mine, mut again] = two_accounts(&temp);
    again.library.owner = "me@example.com".into();
    again.save();
    let library = open_with(&[&mine, &again], &temp.folder("library"));
    library.connect("google");
    settled(&library, "the first", |view, _| view.photos.len() == 2);
    library.connect("google-2");
    wait("where to sign in", || library.status().sign_in);
    library.sign_in("google-2", "secret".into());
    let why = wait("why not", || library.status().sign_in?.error);
    assert!(
        why.starts_with("me@example.com is connected already"),
        "{why}"
    );
    assert!(again.service.log().contains(&"sign out".into()));
    assert_eq!(library.status().sources.len(), 1);
    library.cancel_sign_in();

    // If the first sign-in has ended, another door is as good.
    let mut mine = mine;
    mine.library.code = "gone".into();
    mine.save();
    library.connect("google");
    wait("the first asks", || library.status().sign_in);
    library.cancel_sign_in();
    // Once something fails, the library knows.
    library.change(
        library.status().sources[0].id,
        Change::Favorite(true),
        library.view().photos.to_vec(),
    );
    settled(&library, "it's gone", |_, status| !status.sources[0].online);
    library.connect("google-2");
    wait("where to sign in", || library.status().sign_in);
    library.sign_in("google-2", "secret".into());
    let status = settled(&library, "the second", |_, status| {
        let source = &status.sources[0];
        source.online && source.trouble.is_none() && source.photos == 2
    });
    assert_eq!(status.sources.len(), 1);
    assert_eq!(status.sources[0].door.as_deref(), Some("google-2"));
}

#[test]
fn a_locked_library_only_asks_while_the_user_is_there() {
    let temp = Temp::new("cloud-locked");
    let dir = temp.folder("library");
    let mut icloud = Cloud::new(&temp, "icloud", "iCloud Photos");
    picture(&icloud.original("one"), 60, 1);
    icloud.add("one", 1, Photo::default());
    (icloud.library.owner, icloud.library.code) = ("me".into(), "secret".into());
    icloud.library.locked = Some(300);
    icloud.save();
    let asks = |cloud: &Cloud| {
        let log = cloud.service.log();
        log.iter().filter(|call| *call == "unlock").count()
    };
    let library = open_with(&[&icloud], &dir);
    library.connect("icloud");
    wait("where to sign in", || library.status().sign_in);
    library.sign_in("icloud", "secret".into());
    let words = wait("what to do elsewhere", || library.status().ask);
    assert!(words.contains("Allow it there"), "{words}");
    assert!(library.status().sign_in.is_none());
    settled(&library, "the photo", |view, status| {
        view.photos.len() == 1 && status.ask.is_none()
    });
    assert_eq!(asks(&icloud), 1);
    drop(library);

    // The next day, it's locked again. The photos are still there, and nobody is asked
    // before they want to go on.
    let again = Cloud {
        service: Arc::new(Pretend::new("icloud", "iCloud Photos", &icloud.home)),
        ..icloud
    };
    let library = open_with(&[&again], &dir);
    let status = settled(&library, "the trouble", |_, status| {
        source(status, "icloud").trouble.is_some()
    });
    assert!(!is_online(&status, "icloud") && status.sources[0].photos == 1);
    assert_eq!(asks(&again), 0);
    library.connect("icloud");
    settled(&library, "another go", |_, status| {
        is_online(status, "icloud")
    });
    assert_eq!(asks(&again), 1);
}
