//! What could go, what could be an album, and albums of Pica's own.

use super::*;
use image::imageops::{self, FilterType};
use pica_library::{
    Auto, Change, Did, Done, Fault, Filter, HAS_VISION, Idea, Kind, Model, OWN, Part, Readiness,
    Review, Scope, Search, Share, Stack, Why,
};

/// A library with what it takes to look at photos. On a Mac, nothing.
fn seeing(dir: &Path) -> Library {
    let library = open(dir);
    if !HAS_VISION {
        library.get_model(Model::Sight);
        wait("a model", || {
            let is_there = library.status().judge() == Readiness::Ready;
            is_there.then_some(())
        });
    }
    library
}

/// What came of the last thing the user asked for.
fn done(library: &Library) -> Done {
    wait("an answer", || library.take_done().pop())
}

/// What could go of the source on screen, once everything has been looked at.
fn review(library: &Library) -> Review {
    let find = library.reviewer();
    let scope = Scope {
        source: library.view().source,
        ..Scope::default()
    };
    let mut asked = false;
    wait("a review", || {
        let review = find(&scope, Search::Everything).unwrap();
        // Those that weren't on screen yet have no preview.
        if !std::mem::replace(&mut asked, true) {
            library.fetch(&review.unseen);
        }
        let is_done = !review.is_busy && review.waiting == 0 && review.unseen.is_empty();
        is_done.then_some(review)
    })
}

fn could_go(library: &Library, review: &Review, fault: Fault) -> Vec<String> {
    let photos = review.faulty[fault as usize].could_go.iter();
    let name = |own: &(u32, u64)| {
        let path = library.describe(own.0).unwrap().copies[0].path.clone();
        path.rsplit('/').next().unwrap().to_owned()
    };
    let mut names: Vec<String> = photos.map(name).collect();
    names.sort_unstable();
    names
}

fn change(path: &Path, to: &Path, change: impl Fn(RgbImage) -> RgbImage) {
    change(image::open(path).unwrap().to_rgb8())
        .save(to)
        .unwrap();
}

/// A folder with a bit of everything that could go.
fn mess(temp: &Temp) -> PathBuf {
    let photos = temp.folder("photos");
    let at = |name: &str| photos.join(name);
    let half = |picture: RgbImage| imageops::resize(&picture, 600, 400, FilterType::Triangle);
    // Two shots of one thing.
    scene(&at("2026-05-01_10-00-00_000.jpg"), 1, 0);
    scene(&at("2026-05-01_10-00-04_000.jpg"), 1, 9);
    // One that was sent to someone, which made it smaller.
    scene(&at("2026-05-02_10-00-00_000.jpg"), 2, 0);
    change(&at("2026-05-02_10-00-00_000.jpg"), &at("sent.png"), half);
    // One that's in two folders.
    scene(&at("2026-05-03_10-00-00_000.jpg"), 3, 0);
    fs::create_dir(at("backup")).unwrap();
    fs::copy(
        at("2026-05-03_10-00-00_000.jpg"),
        at("backup/2026-05-03_10-00-00_000.jpg"),
    )
    .unwrap();
    // One with nothing sharp on it.
    scene(&at("2026-05-04_10-00-00_000.png"), 4, 0);
    let blur = |picture: RgbImage| imageops::blur(&picture, 25.0);
    let blurry = at("2026-05-04_10-00-00_000.png");
    change(&blurry, &blurry, blur);
    scene(&at("Screenshot 2026-05-05 at 10.00.00.png"), 5, 0);
    photos
}

/// Another size of a picture, with the time that a camera has put in it.
fn shot_at(from: &Path, to: &Path, (width, height): (u32, u32), taken: &str) {
    use image::{ImageEncoder as _, codecs::jpeg::JpegEncoder};
    let mut exif = b"MM\0\x2a\0\0\0\x08".to_vec();
    exif.extend(b"\0\x01\x87\x69\0\x04\0\0\0\x01\0\0\0\x1a\0\0\0\0");
    exif.extend(b"\0\x01\x90\x03\0\x02\0\0\0\x14\0\0\0\x2c\0\0\0\0");
    exif.extend(taken.bytes().chain([0]));
    let picture = image::open(from).unwrap().to_rgb8();
    let picture = imageops::resize(&picture, width, height, FilterType::Triangle);
    let mut file = fs::File::create(to).unwrap();
    let mut encoder = JpegEncoder::new_with_quality(&mut file, 95);
    encoder.set_exif_metadata(exif).unwrap();
    encoder.encode_image(&picture).unwrap();
}

#[test]
fn duplicates_are_looked_for_by_their_time_first() {
    let temp = Temp::new("same-time");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    let at = |name: &str| photos.join(name);
    let drawn = temp.folder("drawn").join("one.png");
    for kind in 1..=6 {
        scene(&drawn, kind, 0);
        let taken = format!("2026:05:0{kind} 10:00:00");
        shot_at(&drawn, &at(&format!("{kind}.jpg")), (900, 600), &taken);
        if kind == 1 {
            shot_at(&drawn, &at("1 small.jpg"), (600, 400), &taken);
            // This one has lost its time.
            fs::copy(&drawn, at("1 sent.png")).unwrap();
        }
    }
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 8);
    let (find, scope) = (
        library.reviewer(),
        Scope {
            source: library.view().source,
            ..Scope::default()
        },
    );
    let search = |search| {
        wait("a review", || {
            let review = find(&scope, search).unwrap();
            let is_done = !review.is_busy && review.waiting == 0 && review.unseen.is_empty();
            is_done.then_some(review)
        })
    };
    // Nothing has been on screen yet, so there are no previews.
    let unseen = find(&scope, Search::SameTime(0)).unwrap();
    assert_eq!((unseen.unseen.len(), unseen.likely.len()), (8, 2));
    library.fetch(&unseen.unseen);
    let quick = search(Search::SameTime(0));
    let doubles = |review: &Review| could_go(&library, review, Fault::Double);
    assert_eq!(doubles(&quick), ["1 small.jpg"]);
    assert_eq!((quick.is_thorough, quick.rest), (false, 6));
    // There's no need to ask if it's only a few.
    let all = search(Search::SameTime(6));
    assert!(all.is_thorough);
    // The largest is the one that stays, and all of them are together.
    assert_eq!(all.faulty[Fault::Double as usize].photos.len(), 3);
    assert_eq!(doubles(&all).len(), 2);
    assert!(search(Search::SameTime(0)).is_thorough);
    // What's known now is still known the next time.
    drop((find, library));
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking again", |view, _| view.photos.len() == 8);
    let again = library.reviewer()(&scope, Search::SameTime(0)).unwrap();
    assert!(again.is_thorough && again.waiting == 0);
    assert_eq!(again.faulty[Fault::Double as usize], all.faulty[1]);
}

#[test]
fn photos_that_could_go_are_found_and_can_stay() {
    let temp = Temp::new("review");
    let (photos, dir) = (mess(&temp), temp.folder("library"));
    let before = snapshot(&photos);
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 7);
    let found = review(&library);
    let names = |review: &Review, fault| could_go(&library, review, fault);
    assert_eq!(found.photos, 7);
    let copied = names(&found, Fault::Copied);
    assert_eq!(copied, ["2026-05-03_10-00-00_000.jpg"]);
    assert_eq!(names(&found, Fault::Double), ["sent.png"]);
    assert_eq!(names(&found, Fault::Similar).len(), 1);
    let blurry = names(&found, Fault::Blurry);
    assert_eq!(blurry, ["2026-05-04_10-00-00_000.png"]);
    let screens = names(&found, Fault::Note);
    assert_eq!(screens, ["Screenshot 2026-05-05 at 10.00.00.png"]);
    // The better one of each group comes first, and has a heading for both.
    let doubles = found.faulty[Fault::Double as usize].clone();
    assert_eq!((doubles.photos.len(), doubles.parts.len()), (2, 1));
    assert!(doubles.is_suggested(doubles.photos[1]) && !doubles.is_suggested(doubles.photos[0]));
    library.show_only(
        library.view().source,
        Part::Faulty(doubles.clone()),
        Show::Photos,
    );
    settled(&library, "duplicates", |view, _| {
        *view.photos == doubles.photos[..]
    });
    let view = library.view();
    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].name.as_ref(), Some(&doubles.parts[0].0));

    // Each says what was found, and the duplicate what it was compared with.
    let why = |fault: Fault, at: usize| {
        let faulty = &found.faulty[fault as usize];
        let verdict = faulty.verdict(faulty.photos[at]).unwrap();
        let other = verdict.other.clone().unwrap_or_default();
        (verdict.goes, verdict.why.clone(), other)
    };
    let (small, large) = (600 * 400, 900 * 600);
    let original = "2026-05-02_10-00-00_000.jpg".to_owned();
    let smaller = vec![Why::Pixels(small, large)];
    assert_eq!(why(Fault::Double, 1), (true, smaller, original));
    let larger = vec![Why::Pixels(large, small)];
    assert_eq!(why(Fault::Double, 0), (false, larger, String::new()));
    let extra = Why::Extra("“backup”".into(), "“photos”".into());
    assert_eq!(why(Fault::Copied, 0).1, [extra, Why::Aside]);
    assert_eq!(why(Fault::Blurry, 0).1, [Why::Blurry]);
    assert_eq!(why(Fault::Note, 0).1[0], Why::Named);
    let (goes, _, other) = why(Fault::Similar, 1);
    assert!(goes && other.starts_with("2026-05-01_10-00-0"), "{other}");
    assert!(!why(Fault::Similar, 0).0);

    // What the user likes, or says so about, stays, whatever Pica thinks of it.
    let first = |fault: Fault| found.faulty[fault as usize].could_go[0].0;
    library.spare(vec![first(Fault::Double)], true);
    library.set_marks(vec![(first(Fault::Blurry), Mark::default().with_stars(1))]);
    library.new_album(OWN, "Keep", vec![first(Fault::Note)]);
    assert_eq!(done(&library).photos, [first(Fault::Note)]);
    let rejected = first(Fault::Similar);
    library.set_marks(vec![(rejected, Mark::default().with_flag(Flag::Reject))]);
    library.show(library.view().source);
    library.flush();
    let left = review(&library);
    for fault in &Fault::ALL[1..] {
        assert_eq!(names(&left, *fault), [""; 0], "{fault:?}");
    }
    assert_eq!(left.rejected, [rejected]);
    library.spare(vec![first(Fault::Double)], false);
    library.flush();
    assert_eq!(names(&review(&library), Fault::Double), ["sent.png"]);
    drop(library);

    // Everything is remembered, and nothing has touched the files.
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking again", |view, _| view.photos.len() == 7);
    let again = review(&library);
    assert_eq!(again.faulty[Fault::Double as usize], doubles);
    assert_eq!(library.status().albums, 1);
    assert_eq!(snapshot(&photos), before);
}

#[test]
fn only_a_copy_with_the_same_bytes_goes_to_the_trash() {
    // No other test may put a file with the same name in the Trash.
    let temp = Temp::new("extra");
    let trip = temp.folder("trip");
    for day in 1..=3 {
        let name = format!("2026-05-0{day}.jpg");
        picture(&trip.join(&name), day * 50, day.into());
        fs::create_dir_all(trip.join("copies")).unwrap();
        fs::copy(trip.join(&name), trip.join("copies").join(&name)).unwrap();
    }
    // The same file under another name takes no room.
    picture(&trip.join("2026-05-04.jpg"), 200, 4);
    fs::hard_link(trip.join("2026-05-04.jpg"), trip.join("copies/link.jpg")).unwrap();
    let library = open(&temp.folder("library"));
    library.look_at(&trip);
    settled(&library, "looking", |view, _| view.photos.len() == 4);
    let photos = library.view().photos.clone();
    let source = library.view().source;
    let found = library.extra_finder()(source, &photos).unwrap();
    assert!(found.are_extra);
    assert_eq!((found.photos, found.files()), (4, 4));
    assert!(library.extra_finder()(source, &[]).unwrap().files() == 0);

    // One changes in a way that nobody would notice from outside.
    let sly = trip.join("copies/2026-05-02.jpg");
    let when = sly.metadata().unwrap().modified().unwrap();
    let mut bytes = fs::read(&sly).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&sly, bytes).unwrap();
    let file = fs::File::options().write(true).open(&sly).unwrap();
    file.set_modified(when).unwrap();
    // Of another one, the copy that should stay is gone.
    fs::remove_file(trip.join("2026-05-03.jpg")).unwrap();
    let before = snapshot(&trip);

    let trashed = InTrash(library.trasher()(found));
    // Windows has two ways to write where that is.
    let real = |path: &Path| path.ends_with("trip/copies/2026-05-01.jpg");
    let went: Vec<PathBuf> = trashed.0.iter().map(|file| file.was.clone()).collect();
    assert!(went.len() == 1 && real(&went[0]), "{went:?}");
    assert!(trashed.0[0].now.exists() && !went[0].exists());
    let mut left = before.clone();
    left.retain(|file| !real(&file.0));
    assert_eq!(snapshot(&trip), left);
    // The photo is still there, and has only one file now.
    let one = trashed.0[0].photo;
    wait("one copy", || {
        let described = library.describe(one).unwrap();
        (described.copies.len() == 1 && library.view().photos.contains(&one)).then_some(())
    });
    assert_eq!(library.marks().get(one), Mark::default());
    // Something else that's there by now stays there.
    let (now, aside) = (&trashed.0[0].now, temp.0.join("aside.jpg"));
    fs::rename(now, &aside).unwrap();
    fs::write(now, "something else").unwrap();
    assert_eq!(library.restorer()(&trashed.0), 0);
    assert!(!went[0].exists() && fs::read(now).unwrap() == b"something else");
    fs::rename(&aside, now).unwrap();
    assert_eq!(library.restorer()(&trashed.0), 1);
    assert_eq!(snapshot(&trip), before);
}

#[test]
fn pica_has_albums_of_its_own() {
    let temp = Temp::new("own-albums");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for day in 1..=4 {
        picture(
            &photos.join(format!("2026-04-0{day}.jpg")),
            50 * day,
            day.into(),
        );
    }
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 4);
    library.keep(library.view().source.unwrap());
    let [d, c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    assert_eq!(library.status().albums, 0);
    assert!(library.albums()(OWN).unwrap().is_empty());

    library.new_album(OWN, "Lisbon", vec![a, c]);
    let made = done(&library);
    let Did::Change(inside, name) = made.did.clone() else {
        panic!("{made:?}")
    };
    assert_eq!((made.source, name.as_deref()), (OWN, Some("Lisbon")));
    assert_eq!((&made.photos[..], made.failed), (&[a, c][..], 0));
    let album = library.albums()(OWN).unwrap().pop().unwrap();
    assert_eq!((&*album.name, album.photos), ("Lisbon", 2));
    assert_eq!(library.describe(a).unwrap().albums, ["Lisbon"]);
    let shows = |library: &Library, photos: &[u32]| {
        library.show_only(None, Part::Album(album.id), Show::Photos);
        settled(library, "the album", |view, _| {
            view.part == Part::Album(album.id) && *view.photos == *photos
        });
        assert_eq!(library.view().name.as_deref(), Some("Lisbon"));
    };
    shows(&library, &[c, a]);
    // One that's in there already doesn't count, so undoing leaves it alone.
    library.change(OWN, inside.clone(), vec![a, b]);
    assert_eq!(done(&library).photos, [b]);
    shows(&library, &[c, b, a]);
    library.change_again(OWN, inside.opposite(), vec![b]);
    let undone = done(&library);
    assert!(undone.again && undone.photos == [b]);
    shows(&library, &[c, a]);
    // Among the other albums.
    library.show_only(None, Part::All, Show::Albums(Kind::Album));
    settled(&library, "albums", |view, _| {
        *view.albums == [album.id] && view.events[0].photos == 2
    });
    library.change(OWN, Change::Favorite(true), vec![d]);
    wait("saying no", || library.status().error);
    library.dismiss_error();
    drop(library);

    let library = seeing(&dir);
    settled(&library, "opening again", |view, status| {
        view.photos.len() == 4 && status.albums == 1
    });
    shows(&library, &[c, a]);
    // An empty one is as good as gone, but can come back.
    library.change(OWN, inside.opposite(), vec![a, c]);
    assert_eq!(done(&library).photos, [a, c]);
    assert_eq!(library.status().albums, 0);
    library.change_again(OWN, inside, vec![a, c]);
    done(&library);
    shows(&library, &[c, a]);
}

#[test]
fn own_albums_get_another_name_and_go() {
    let temp = Temp::new("own-albums-go");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for day in 1..=3 {
        picture(
            &photos.join(format!("2026-04-0{day}.jpg")),
            50 * day,
            day.into(),
        );
    }
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 3);
    library.keep(library.view().source.unwrap());
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    for (name, photos) in [("Lisbon", vec![a, c]), ("Boats", vec![b])] {
        library.new_album(OWN, name, photos);
        done(&library);
    }
    let albums = library.albums()(OWN).unwrap();
    let id = |name: &str| albums.iter().find(|album| album.name == name).unwrap().id;
    let (lisbon, boats) = (id("Lisbon"), id("Boats"));
    let list = |library: &Library, all: &[i64]| {
        library.show_only(None, Part::All, Show::Albums(Kind::Album));
        settled(library, "the list of albums", |view, status| {
            let is_list = view.show == Show::Albums(Kind::Album);
            is_list && *view.albums == *all && status.albums == all.len() as u32
        });
        let own = library.view().own.clone();
        assert!(own.len() == all.len() && all.iter().all(|album| own.contains(album)));
    };
    list(&library, &[lisbon, boats]);

    library.rename_album(lisbon, "Porto", false);
    let renamed = done(&library);
    let did = Did::Renamed {
        album: lisbon,
        before: "Lisbon".into(),
        now: "Porto".into(),
    };
    assert_eq!((&renamed.did, renamed.again), (&did, false));
    assert_eq!(library.describe(a).unwrap().albums, ["Porto"]);
    let shows = |photos: &[u32]| {
        library.show_only(None, Part::Album(lisbon), Show::Photos);
        settled(&library, "the album", |view, _| {
            view.part == Part::Album(lisbon) && *view.photos == *photos
        });
        library.view()
    };
    let album = shows(&[c, a]);
    assert_eq!(album.name.as_deref(), Some("Porto"));
    assert!(album.own.contains(&lisbon));

    // No trace of it, except that it can come back as it was.
    library.remove_albums(vec![lisbon], true, false);
    let removed = |gone| Did::Removed {
        albums: vec![lisbon],
        names: vec!["Porto".into()],
        gone,
    };
    assert_eq!(done(&library).did, removed(true));
    assert!(library.describe(a).unwrap().albums.is_empty());
    let found = library.name_finder()(None, "porto").unwrap();
    assert!(found.photos.is_empty());
    assert!(!shows(&[]).own.contains(&lisbon));
    list(&library, &[boats]);
    // Nothing else happened to the photos.
    library.show_only(None, Part::All, Show::Photos);
    settled(&library, "all photos", |view, _| *view.photos == [c, b, a]);
    // One that's gone can't be changed.
    let said = |library: &Library| {
        wait("an error", || library.status().error);
        library.dismiss_error();
    };
    library.rename_album(lisbon, "Faro", false);
    said(&library);
    library.remove_albums(vec![boats, lisbon], true, false);
    said(&library);
    list(&library, &[boats]);

    library.remove_albums(vec![lisbon], false, true);
    let back = done(&library);
    assert_eq!((back.did, back.again), (removed(false), true));
    assert_eq!(shows(&[c, a]).name.as_deref(), Some("Porto"));
    list(&library, &[lisbon, boats]);

    // Only until the app quits.
    library.remove_albums(vec![lisbon], true, false);
    done(&library);
    drop(library);
    let library = seeing(&dir);
    list(&library, &[boats]);
    library.remove_albums(vec![lisbon], false, true);
    said(&library);
    list(&library, &[boats]);
}

#[test]
fn albums_are_suggested_until_the_user_says_no() {
    let temp = Temp::new("ideas");
    let (photos, dir) = (temp.folder("photos/Lisbon"), temp.folder("library"));
    // A long day.
    for shot in 0..48 {
        let name = format!(
            "2026-04-01_{:02}-{:02}-00_000.jpg",
            9 + shot / 6,
            shot % 6 * 10
        );
        scene(&photos.join(name), shot + 1, 0);
    }
    let library = seeing(&dir);
    library.look_at(&temp.folder("photos"));
    settled(&library, "looking", |view, _| view.photos.len() == 48);
    let source = library.view().source;
    let scope = Scope {
        source,
        ..Scope::default()
    };
    review(&library);
    let find = library.idea_finder();
    let named = |name: &str| -> Option<Arc<Idea>> {
        let mut ideas = find(&scope).unwrap().ideas.into_iter();
        ideas.find(|idea| idea.name == name)
    };
    let idea = named("Lisbon").unwrap();
    assert!((12..48).contains(&idea.best.len()), "{}", idea.best.len());
    assert_eq!(idea.unseen, 0);
    assert!(idea.all.contains(&idea.cover));

    // As a card, and then as a list.
    let part = Part::Ideas([idea.clone()].into());
    library.show_only(source, part, Show::Albums(Kind::Album));
    settled(&library, "a card", |view, _| {
        *view.photos == [idea.cover] && *view.albums == [0]
    });
    assert_eq!(library.view().events[0].photos, idea.best.len() as u32);
    for (share, photos) in [(Share::Best, &idea.best), (Share::All, &idea.all)] {
        library.show_only(source, Part::Idea(idea.clone(), share), Show::Photos);
        settled(&library, "the idea", |view, _| *view.photos == photos[..]);
        assert_eq!(library.view().name.as_deref(), Some("Lisbon"));
    }
    // What the user likes is in it from now on.
    let liked = *idea.all.iter().find(|p| !idea.best.contains(p)).unwrap();
    library.set_marks(vec![(liked, Mark::default().with_flag(Flag::Pick))]);
    let again = library.chooser()(&idea).unwrap();
    assert!(again.best.contains(&liked) && again.cover == liked);
    assert_eq!((&again.name, again.span), (&idea.name, idea.span));

    library.decline(&idea, true);
    library.flush();
    assert_eq!(named("Lisbon"), None);
    library.decline(&idea, false);
    library.flush();
    assert!(named("Lisbon").is_some());
    // Once it's an album, there's no need to suggest it.
    library.new_album(OWN, "Lisbon", idea.best.clone());
    done(&library);
    assert_eq!(named("Lisbon"), None);
}

#[test]
fn what_pica_would_pick_and_reject_are_filters() {
    let temp = Temp::new("picks");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for shot in 0..48 {
        let name = format!(
            "2026-04-01_{:02}-{:02}-00_000.jpg",
            9 + shot / 6,
            shot % 6 * 10
        );
        scene(&photos.join(name), shot + 1, 0);
    }
    // Two more of the last thing.
    for second in 1..3 {
        let name = format!("2026-04-01_16-50-0{second}_000.jpg");
        scene(&photos.join(name), 48, second * 9);
    }
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 50);
    let advise = library.adviser();
    let done = |about: &str| {
        let scope = library.scope();
        wait(about, || {
            let advice = advise(&scope, Search::Everything).unwrap();
            let (is_busy, unseen) = (advice.review.is_busy, &advice.review.unseen);
            // Those that weren't on screen yet have no preview.
            if !is_busy && !unseen.is_empty() && library.status().fetch.is_none() {
                library.fetch(unseen);
            }
            (!is_busy && advice.unseen == 0 && !library.is_stacking()).then_some(advice)
        })
    };
    let filter = |auto| Filter {
        auto: Some(auto),
        ..Filter::default()
    };
    let shown = |auto, about: &str, is_right: &dyn Fn(&[u32]) -> bool| {
        library.set_filter(filter(auto));
        settled(&library, about, |view, _| {
            view.filter == filter(auto) && is_right(&view.photos)
        });
        library.view().photos.to_vec()
    };
    let all = library.view().photos.to_vec();
    // Nobody has looked at any, so Pica goes by what it knows, which is the time.
    let first = shown(Auto::Best, "a first guess", &|photos| !photos.is_empty());
    assert!(first.len() < 48, "{}", first.len());
    assert!(library.view().advice.is_some() && library.view().all == 50);

    // Once it knows more, the same view has the best of them.
    let advice = Arc::new(done("advice"));
    library.follow_advice(advice.clone());
    let best: Vec<u32> = advice.best.iter().collect();
    let is_best = |photos: &[u32]| {
        let mut photos = photos.to_vec();
        photos.sort_unstable();
        photos == best
    };
    let picks = shown(Auto::Best, "the best", &is_best);
    // Many of these look alike, so there are fewer things than could be picked.
    assert!((10..=28).contains(&picks.len()), "{picks:?}");
    let of_stack = |photos: &[u32]| {
        let of_stack = all[..3].iter().filter(|photo| photos.contains(photo));
        of_stack.copied().collect::<Vec<u32>>()
    };
    let [kept] = of_stack(&picks)[..] else {
        panic!("one of the stack is enough")
    };
    assert_eq!(advice.pick(kept), Some(3));

    // The others could go, and are shown although their stack is folded.
    library.fold(Some(Duration::from_secs(120)));
    let worse: Vec<u32> = all[..3].iter().filter(|p| **p != kept).copied().collect();
    let has_worse = |photos: &[u32]| of_stack(photos) == worse;
    let rejects = shown(Auto::Rejects, "the rest of the stack", &has_worse);
    assert!(rejects.iter().all(|photo| !picks.contains(photo)));
    assert_eq!(advice.reject(worse[0]).unwrap().0, Fault::Similar);

    library.fold(None);

    // What the user says counts right away, whatever Pica thought.
    let flag = |photo, flag| vec![(photo, Mark::default().with_flag(flag))];
    library.set_marks(flag(worse[0], Flag::Pick));
    let has_one = |photos: &[u32]| of_stack(photos) == worse[1..];
    shown(Auto::Rejects, "one less", &has_one);
    let both = |photos: &[u32]| of_stack(photos).len() == 2;
    shown(Auto::Best, "what the user picked", &both);
    library.set_marks(flag(kept, Flag::Reject));
    let picked = |photos: &[u32]| of_stack(photos) == worse[..1];
    shown(Auto::Best, "what the user rejected", &picked);
    // A reject is never compared with, so the next best stays now.
    library.set_marks(flag(worse[0], Flag::Undecided));
    let again = done("another one");
    assert!(!again.is(Auto::Each, kept) && !again.is(Auto::Rejects, kept));
    let could_go = worse.iter().filter(|p| again.is(Auto::Rejects, **p));
    assert_eq!(could_go.count(), 1);

    // Another day is about other photos.
    library.show_part(Show::Event(all[0]));
    settled(&library, "the event", |view, _| {
        view.show == Show::Event(all[0])
            && view
                .advice
                .as_ref()
                .is_some_and(|own| own.scope == library.scope())
    });
    library.set_filter(Filter::default());
    settled(&library, "no filter", |view, _| view.advice.is_none());
}

#[test]
fn stacks_bring_their_other_photos() {
    let temp = Temp::new("with-stacks");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for shot in 0..6 {
        // The first three are one thing.
        let (minute, second) = if shot < 3 { (0, shot) } else { (shot * 9, 0) };
        let name = format!("2026-04-01_09-{minute:02}-{second:02}_000.jpg");
        scene(
            &photos.join(name),
            if shot < 3 { 1 } else { shot + 1 },
            shot * 9,
        );
    }
    let library = seeing(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 6);
    library.fetch(&library.view().photos);
    library.fold(Some(Duration::from_secs(120)));
    settled(&library, "a stack", |view, _| {
        view.photos.len() == 4 && view.stacks.contains(&Stack::Folded(3))
    });
    let view = library.view();
    let best = view.photos[3];
    assert_eq!(library.with_stacks(&view.photos[2..], &[]).len(), 2);
    let with_stack = library.with_stacks(&view.photos[2..], &[best]);
    assert!(with_stack.len() == 4 && with_stack.is_sorted() && with_stack.contains(&best));
}
