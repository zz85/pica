//! What the user does to photos in cloud libraries, which are folders here.

use super::{cloud::*, *};
use pica_cloud::pretend::{self, Photo};
use pica_library::{
    Can, Change, Did, Done, Draft, EVERYTHING, Filter, Kind, Link, Linkable, MOST_LINKED, Part,
};

/// What came of the last thing the user asked for.
fn done(library: &Library) -> Done {
    let done = wait("an answer", || {
        assert_eq!(library.status().error, None);
        library.take_done().pop()
    });
    assert!(library.take_done().is_empty());
    done
}

fn online(cloud: &Cloud) -> Vec<Photo> {
    pretend::Library::load(&cloud.home).unwrap().photos
}

/// A library that shows what's in one with these photos, the last one first.
fn connected(temp: &Temp, ids: &[&str]) -> (Library, Cloud, i64) {
    let mut amazon = Cloud::new(temp, "amazon", "Amazon Photos");
    for (i, id) in ids.iter().enumerate() {
        picture(&amazon.original(id), 40 * i as u8 + 40, i as u32 + 1);
        amazon.add(id, i as u32 + 1, Photo::default());
    }
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &temp.folder("library"));
    library.connect("amazon");
    let status = settled(&library, "the list", |view, status| {
        view.photos.len() == ids.len() && is_online(status, "amazon")
    });
    let id = source(&status, "amazon").id;
    (library, amazon, id)
}

#[test]
fn photos_in_the_cloud_are_changed_and_changed_back() {
    let temp = Temp::new("changes");
    let (library, mut amazon, id) = connected(&temp, &["a", "b", "c"]);
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    let can = source(&library.status(), "amazon").can;
    assert!(can.favorite && can.hide && can.trash && can.add && can.remove && can.upload);
    let change = |change: Change, photos: &[u32]| {
        library.change(id, change.clone(), photos.to_vec());
        let done = done(&library);
        assert_eq!((done.source, &*done.name), (id, "Amazon Photos"));
        assert_eq!(done.photos, photos, "{done:?}");
        assert_eq!((done.failed, &done.error), (0, &None));
        done
    };
    let contents = || {
        let contents = source(&library.status(), "amazon").contents;
        (contents.favorites, contents.hidden, contents.trashed)
    };
    let shows = |part: Part, photos: &[u32]| {
        library.show_only(Some(id), part.clone(), Show::Photos);
        settled(&library, "a part", |view, _| {
            view.part == part && *view.photos == *photos
        });
    };

    let did = change(Change::Favorite(true), &[a, b]).did;
    assert_eq!(did, Did::Change(Change::Favorite(true), None));
    assert_eq!(contents(), (2, 0, 0));
    assert!(online(&amazon)[..2].iter().all(|photo| photo.favorite));
    shows(Part::Favorites, &[b, a]);
    change(Change::Hidden(true), &[b]);
    change(Change::Trashed(true), &[a]);
    assert_eq!(contents(), (0, 1, 1));
    assert!(online(&amazon)[0].trashed);
    shows(Part::All, &[c]);
    shows(Part::Hidden, &[b]);
    shows(Part::Trash, &[a]);
    // A collage with a hidden photo is hidden, too.
    for (id, photos) in [(1, vec![b, c]), (2, vec![a, c])] {
        library.keep_draft(Draft {
            id,
            title: String::new(),
            changed: id,
            photos,
            state: String::new(),
            file: None,
            preview: None,
        });
    }
    let kept = |with_hidden| {
        let all = library.drafts(with_hidden).into_iter();
        all.map(|draft| draft.id).collect::<Vec<_>>()
    };
    assert_eq!((kept(false), kept(true)), (vec![2], vec![2, 1]));
    assert!(library.describe(a).unwrap().copies[0].trashed);
    // What's in the trash isn't in the library, and isn't safe there either.
    library.keep(id);
    library.show(None);
    let amazon_bit = source(&library.status(), "amazon").place;
    settled(&library, "the library", |view, _| *view.photos == [c]);
    library.set_filter(Filter {
        inside: amazon_bit,
        ..Filter::default()
    });
    settled(&library, "what's there", |view, _| *view.photos == [c]);
    library.set_filter(Filter::default());

    // The next list says the same.
    amazon.library = pretend::Library::load(&amazon.home).unwrap();
    amazon.service.log();
    library.connect("amazon");
    wait("another list", || {
        amazon.service.log().contains(&"list".into()).then_some(())
    });
    settled(&library, "the same", |_, _| contents() == (0, 1, 1));
    change(Change::Trashed(false), &[a]);
    change(Change::Hidden(false), &[b]);
    // The list from before that may still come in, and is asked for again then.
    settled(&library, "all of them", |view, _| {
        contents() == (2, 0, 0) && *view.photos == [c, b, a]
    });

    // Nothing happens to one that's like that already, so undoing leaves it alone.
    library.change(id, Change::Favorite(true), vec![a]);
    let nothing = done(&library);
    assert_eq!((nothing.photos.len(), nothing.failed), (0, 0));
    change(Change::Favorite(false), &[a]);
    // One that can't be changed doesn't keep the others from it.
    amazon.library = pretend::Library::load(&amazon.home).unwrap();
    amazon.library.photos[2].fixed = true;
    amazon.save();
    library.change(id, Change::Favorite(true), vec![c, a]);
    let done_before = done(&library);
    assert_eq!((&done_before.photos[..], done_before.failed), (&[a][..], 1));
    assert!(done_before.error.unwrap().contains("c.jpg"));

    // Signed out meanwhile: it says so, and nothing pretends to have changed.
    amazon.library = pretend::Library::load(&amazon.home).unwrap();
    amazon.library.owner.clear();
    amazon.save();
    library.change(id, Change::Favorite(false), vec![a, b]);
    let nothing = done(&library);
    assert_eq!((nothing.photos.len(), nothing.failed), (0, 2));
    assert!(nothing.error.unwrap().contains("Sign in"));
    let status = settled(&library, "trouble", |_, status| {
        !is_online(status, "amazon")
    });
    assert_eq!(source(&status, "amazon").can, Can::default());
    assert_eq!(contents(), (2, 0, 0));
    library.change(id, Change::Favorite(false), vec![a]);
    let error = wait("saying it's out of reach", || library.status().error);
    assert!(error.contains("can't be reached"), "{error}");
}

#[test]
fn albums_in_the_cloud_are_made_and_filled() {
    let temp = Temp::new("make-albums");
    let (library, amazon, id) = connected(&temp, &["a", "b", "c"]);
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    library.new_album(id, "Lisbon", vec![a, c]);
    let made = done(&library);
    let Did::Change(inside, name) = made.did else {
        panic!("{made:?}")
    };
    assert_eq!(
        (name.as_deref(), &made.photos[..]),
        (Some("Lisbon"), &[a, c][..])
    );
    let albums = library.albums();
    let album = albums(id).unwrap().pop().unwrap();
    assert_eq!(
        (&*album.name, album.photos, album.kind),
        ("Lisbon", 2, Kind::Album)
    );
    let shows = |photos: &[u32]| {
        library.show_only(Some(id), Part::Album(album.id), Show::Photos);
        settled(&library, "the album", |view, _| {
            view.part == Part::Album(album.id) && *view.photos == *photos
        });
    };
    shows(&[c, a]);
    library.change(id, inside.clone(), vec![b, c]);
    assert_eq!(done(&library).failed, 0);
    shows(&[c, b, a]);
    library.change(id, inside.opposite(), vec![a, c]);
    assert_eq!(done(&library).photos, [a, c]);
    shows(&[b]);
    let there = pretend::Library::load(&amazon.home).unwrap();
    assert_eq!(there.albums["Lisbon"], ["b"]);
    assert_eq!(library.describe(b).unwrap().copies[0].albums, ["Lisbon"]);
}

#[test]
fn photos_go_up_and_from_one_cloud_to_another() {
    let temp = Temp::new("upload");
    let photos = temp.folder("photos");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    google.library.sha1 = true;
    picture(&photos.join("2026-01-01_10-00-00.jpg"), 40, 1);
    picture(&photos.join("2026-01-02_10-00-00.jpg"), 80, 2);
    picture(&photos.join("2026-01-03_10-00-00.jpg"), 120, 3);
    // One is in both already, although nobody knows, and one was thrown away.
    fs::copy(
        photos.join("2026-01-02_10-00-00.jpg"),
        amazon.original("two"),
    )
    .unwrap();
    amazon.add(
        "two",
        2,
        Photo {
            vague: true,
            ..Photo::default()
        },
    );
    fs::copy(
        photos.join("2026-01-03_10-00-00.jpg"),
        amazon.original("three"),
    )
    .unwrap();
    amazon.add(
        "three",
        3,
        Photo {
            trashed: true,
            ..Photo::default()
        },
    );
    picture(&google.original("only"), 160, 4);
    google.add("only", 4, Photo::default());
    for cloud in [&mut amazon, &mut google] {
        cloud.library.owner = "me".into();
        cloud.save();
    }
    let library = open_with(&[&amazon, &google], &temp.folder("library"));
    keep_folder(&library, &photos, 3);
    let before = snapshot(&photos);
    let mut ids = Vec::new();
    for service in ["amazon", "google"] {
        library.connect(service);
        settled(&library, service, |view, status| {
            is_online(status, service)
                && view.source == Some(source(status, service).id)
                && !view.photos.is_empty()
        });
        ids.push(source(&library.status(), service).id);
    }
    let (amazon_id, google_id) = (ids[0], ids[1]);
    let only = library.view().photos[0];
    library.show(None);
    settled(&library, "the library", |view, _| view.photos.len() == 3);
    let mine = library.view().photos.to_vec();
    amazon.service.log();

    let all = [&mine[..], &[only]].concat();
    library.upload(all.clone(), amazon_id);
    let sent = done(&library);
    assert_eq!(sent.name, "Amazon Photos");
    let upload = Did::Upload {
        there: 1,
        without_clip: 0,
    };
    assert_eq!(
        (sent.did, sent.failed),
        (upload.clone(), 0),
        "{:?}",
        sent.error
    );
    let mut new = vec![mine[0], mine[2], only];
    new.sort_unstable();
    assert_eq!(sent.photos, new);
    let there = online(&amazon);
    assert_eq!(there.len(), 4);
    assert!(there.iter().all(|photo| !photo.trashed), "{there:?}");
    let up = there.iter().find(|p| p.name == "2026-01-01_10-00-00.jpg");
    assert_eq!(up.unwrap().taken, "2026-01-01T10:00:00");
    let log = amazon.service.log();
    let uploads = log.iter().filter(|call| call.starts_with("upload"));
    assert_eq!(uploads.count(), 3, "{log:?}");
    assert_eq!(snapshot(&photos), before);
    for photo in [mine[0], only] {
        let copies = library.describe(photo).unwrap().copies;
        let services: Vec<_> = copies.iter().map(|c| c.service.as_deref()).collect();
        assert!(
            copies.len() == 2 && services.contains(&Some("amazon")),
            "{copies:?}"
        );
    }

    // The next list agrees that these are the same photos.
    library.connect("amazon");
    settled(&library, "a new list", |_, status| {
        amazon.service.log().contains(&"groups".into()) && status.scan.is_none()
    });
    assert_eq!(library.describe(only).unwrap().copies.len(), 2);
    library.upload(all.clone(), amazon_id);
    assert_eq!(
        done(&library).did,
        Did::Upload {
            there: 4,
            without_clip: 0
        }
    );

    // Google uses other checksums, and still knows them all.
    library.upload(all, google_id);
    let sent = done(&library);
    assert_eq!(
        (sent.did, sent.photos),
        (upload, {
            let mut mine = mine.clone();
            mine.sort_unstable();
            mine
        })
    );
    assert_eq!(online(&google).len(), 4);
    library.connect("google");
    settled(&library, "a new list there", |_, status| {
        google.service.log().contains(&"groups".into()) && status.scan.is_none()
    });
    assert_eq!(library.describe(mine[0]).unwrap().copies.len(), 3);

    // Taking it back means the trash there, and nothing here.
    library.change(google_id, Change::Trashed(true), vec![mine[0]]);
    assert_eq!(done(&library).photos, [mine[0]]);
    assert_eq!(snapshot(&photos), before);
    settled(&library, "nothing is missing", |view, _| {
        *view.photos == *mine
    });
}

#[test]
fn photos_that_were_opened_stay_on_the_disk() {
    let temp = Temp::new("closeups");
    let (library, amazon, id) = connected(&temp, &["a", "b", "c"]);
    let dir = temp.0.join("library");
    let kept = || fs::read_dir(dir.join("closeups")).map_or(0, Iterator::count);
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    // Every photo has a thumbnail to fall back on.
    library.fetch(&[a, b, c]);
    wait("previews", || {
        let has = |photo: &u32| library.thumbs().has(*photo);
        [a, b, c].iter().all(has).then_some(())
    });
    let change = |change: Change, photo: u32| {
        library.change(id, change, vec![photo]);
        assert_eq!(done(&library).failed, 0);
    };
    let sharp = |library: &Library, photo: u32, longest: u32| {
        let opened = library.opener()(photo, Some(longest)).unwrap();
        opened.original
    };
    // What's hidden isn't kept, and goes if it was.
    assert!(sharp(&library, b, 500) && kept() == 1);
    change(Change::Hidden(true), b);
    assert_eq!(kept(), 0);
    assert!(sharp(&library, b, 500) && kept() == 0);
    change(Change::Hidden(false), b);
    // In that size it isn't in memory yet.
    assert!(sharp(&library, a, 500) && sharp(&library, b, 600) && kept() == 2);
    change(Change::Trashed(true), a);
    assert_eq!(kept(), 1);
    drop(library);
    // What it asked for says nothing about the next one.
    amazon.service.log();

    // It's there without a connection, and more of it isn't.
    let library = open_with(&[&amazon], &dir);
    library.show(Some(id));
    settled(&library, "the list", |view, status| {
        view.photos.len() == 2 && is_online(status, "amazon")
    });
    // That's the last thing it asks for.
    settled(&library, "the end of the list", |_, status| {
        amazon.service.log().contains(&"groups".into()) && status.scan.is_none()
    });
    fs::remove_file(amazon.original("b")).unwrap();
    assert!(sharp(&library, b, 500) && sharp(&library, b, 400));
    assert_eq!(amazon.service.log(), [""; 0]);
    let opener = library.opener();
    let screen = opener(b, Some(500)).unwrap();
    let less = opener(b, Some(9000)).unwrap();
    assert!(!less.original && less.pixels.width == screen.pixels.width);
    assert!(screen.pixels.width > opener(b, None).unwrap().pixels.width);
    assert_eq!(amazon.service.log().len(), 1);

    // One that was replaced is fetched again.
    picture(&amazon.original("b"), 80, 2);
    library.connect("amazon");
    settled(&library, "the connection", |_, status| {
        is_online(status, "amazon")
    });
    assert!(sharp(&library, c, 500) && kept() == 2);
    amazon.service.log();
    let mut amazon = amazon;
    picture(&amazon.original("c"), 200, 9);
    amazon.library = pretend::Library::load(&amazon.home).unwrap();
    amazon.library.photos[2].name = "another.jpg".into();
    amazon.save();
    library.connect("amazon");
    wait("the change", || (kept() == 1).then_some(()));
    // To Pica, that's another photo.
    let c = wait("the other photo", || {
        library
            .view()
            .photos
            .first()
            .copied()
            .filter(|photo| *photo != c)
    });
    amazon.service.log();
    assert!(sharp(&library, c, 500) && kept() == 2);
    let log = amazon.service.log();
    assert!(log.contains(&"Screen(500) c".to_owned()), "{log:?}");

    // Nothing stays of a library that was closed.
    library.close(id);
    settled(&library, "closing", |_, status| status.sources.is_empty());
    wait("the disk", || (kept() == 0).then_some(()));
}

#[test]
fn photos_in_the_tray_can_be_from_anywhere_and_go_out_of_sight() {
    let temp = Temp::new("tray");
    let (library, _amazon, id) = connected(&temp, &["a", "b", "c"]);
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    let photos = temp.folder("photos");
    picture(&photos.join("2026-03-01_10-00-00_000.jpg"), 200, 9);
    library.look_at(&photos);
    let status = settled(&library, "looking", |view, _| {
        view.photos.len() == 1 && view.photos[0] != c
    });
    let folder = status.sources.iter().find(|s| s.id != id).unwrap().id;
    let local = library.view().photos[0];

    // From two places, in the order in which they were put there.
    assert!(library.tray().is_empty());
    let all = [a, local, c];
    library.set_tray(&all);
    assert_eq!(library.tray(), all);
    assert_eq!(library.in_sight(&all), all);
    let part = Part::Tray(all.into());
    library.show_only(Some(EVERYTHING), part.clone(), Show::Photos);
    settled(&library, "the tray", |view, _| {
        let mut shown = view.photos.to_vec();
        shown.sort_by_key(|photo| all.iter().position(|p| p == photo));
        view.part == part && shown == all
    });

    // What's hidden or gone isn't seen, but still in the tray for when it's back.
    library.change(id, Change::Hidden(true), vec![a]);
    assert_eq!(done(&library).failed, 0);
    assert_eq!(library.in_sight(&all), [local, c]);
    library.show(Some(id));
    library.close(folder);
    settled(&library, "closing", |_, status| status.sources.len() == 1);
    assert_eq!(library.in_sight(&all), [c]);
    assert_eq!(library.in_sight(&[u32::MAX, b]), [b]);
    library.look_at(&photos);
    settled(&library, "looking again", |view, _| *view.photos == [local]);
    library.change(id, Change::Hidden(false), vec![a]);
    assert_eq!(done(&library).failed, 0);
    assert_eq!(library.in_sight(&all), all);
    drop(library);
    // On its own, a library stays offline, whatever it was connected to.
    let library = open(&temp.folder("library"));
    assert_eq!(library.tray(), all);
    assert!(!is_online(&library.status(), "amazon"));

    // It's forgotten with its folder once it isn't there any more.
    library.set_tray(&[]);
    library.look_at(&photos);
    let status = settled(&library, "the folder", |view, _| *view.photos == [local]);
    let is_folder = |s: &&pica_library::Source| s.id != id;
    let folder = status.sources.iter().find(is_folder).unwrap().id;
    library.show(None);
    library.close(folder);
    wait("forgetting it", || {
        library.describe(local).err().map(|_| ())
    });
}

#[test]
fn links_show_photos_to_others_until_they_are_stopped() {
    let temp = Temp::new("links");
    let (library, mut amazon, id) = connected(&temp, &["a", "b", "c"]);
    let [c, b, a] = library.view().photos[..] else {
        panic!("{:?}", library.view())
    };
    assert!(source(&library.status(), "amazon").can.share);
    let shown = |home: &Path| pretend::Library::load(home).unwrap().links;
    let can = |photos: &[u32]| library.linker()(photos, Some(id)).unwrap();
    let nothing_yet = Linkable {
        pages: vec!["Amazon Photos".into()],
        sharer: Some((id, "Amazon Photos".into())),
        link: None,
    };
    assert_eq!(can(&[a, b]), nothing_yet);
    assert!(shown(&amazon.home).is_empty(), "asking shares nothing");

    amazon.service.log();
    library.share(id, vec![a, b]);
    let shared = done(&library);
    assert_eq!((&shared.photos[..], shared.failed), (&[a, b][..], 0));
    let Did::Shared(link, made) = shared.did else {
        panic!("{shared:?}")
    };
    let address = "https://example.com/share/link-1".to_owned();
    let there = Link {
        id: "link-1".into(),
        address,
    };
    assert_eq!(made, there);
    assert_eq!(amazon.service.log(), ["share a.jpg and 1 more"]);
    assert_eq!(shown(&amazon.home)["link-1"], ["a", "b"]);
    // Nobody finds out from a log what opens the photos.
    assert!(!format!("{made:?}").contains("example.com"));

    // The same photos have the same link, in any order, and others don't.
    let known = can(&[b, a]).link.unwrap();
    assert_eq!((known.id, known.photos, &known.link), (link, 2, &there));
    assert_eq!((can(&[a]).link, can(&[a, b, c]).link), (None, None));
    let links = |photo| library.describe(photo).unwrap().links;
    assert_eq!((links(a), links(c)), (vec![known], vec![]));
    let shares = |photos: &[u32]| {
        library.show_only(Some(id), Part::Shared, Show::Photos);
        settled(&library, "what's shared", |view, status| {
            view.part == Part::Shared
                && *view.photos == *photos
                && source(status, "amazon").contents.shared == photos.len() as u32
        });
    };
    shares(&[b, a]);
    // What's hidden isn't listed, but can still be stopped.
    library.change(id, Change::Hidden(true), vec![b]);
    done(&library);
    shares(&[a]);
    assert_eq!(library.open_links()(&[b]).unwrap(), [(id, vec![link])]);
    library.change(id, Change::Hidden(false), vec![b]);
    done(&library);

    // Another one shows one of them, too. Both end with that photo, and come back.
    library.share(id, vec![b]);
    let Did::Shared(other, _) = done(&library).did else {
        panic!("not shared")
    };
    let open = library.open_links();
    assert_eq!(open(&[c]).unwrap(), []);
    assert_eq!(open(&[a]).unwrap(), [(id, vec![link])]);
    assert_eq!(open(&[a, b]).unwrap(), [(id, vec![link, other])]);
    library.set_shared(id, vec![link, other], false, false);
    let stopped = done(&library);
    let links_off = Did::SetShared {
        links: vec![link, other],
        on: false,
    };
    assert_eq!((stopped.did, &stopped.photos[..]), (links_off, &[a, b][..]));
    assert!(shown(&amazon.home).values().all(Vec::is_empty));
    assert_eq!((can(&[a, b]).link, open(&[a, b]).unwrap()), (None, vec![]));
    shares(&[]);
    library.set_shared(id, vec![link, other], true, true);
    assert!(done(&library).again);
    let all = shown(&amazon.home);
    assert_eq!(
        (all["link-1"].len(), &all["link-2"][..]),
        (2, &["b".into()][..])
    );
    shares(&[b, a]);
    assert_eq!(online(&amazon).len(), 3, "the photos are all still there");

    // One that can't be stopped is still said to be open.
    amazon.library = pretend::Library::load(&amazon.home).unwrap();
    amazon.library.links.remove("link-2");
    amazon.save();
    library.set_shared(id, vec![link, other], false, false);
    let some = done(&library);
    assert_eq!((some.failed, some.error.is_some()), (1, true));
    let only_first = Did::SetShared {
        links: vec![link],
        on: false,
    };
    assert_eq!(some.did, only_first);
    assert_eq!(open(&[a, b]).unwrap(), [(id, vec![other])]);

    // Nothing is shared by halves, or by the thousand.
    for (photos, why) in [
        (vec![c; MOST_LINKED + 1], "up to 500"),
        (vec![], "nothing to share"),
    ] {
        library.share(id, photos);
        let error = wait("a reason", || library.status().error);
        assert!(error.contains(why), "{error}");
        library.dismiss_error();
    }
    library.change(id, Change::Trashed(true), vec![c]);
    done(&library);
    assert_eq!(can(&[c]), Linkable::default());
    assert_eq!(can(&[a, c]).sharer, None);
    library.share(id, vec![a, c]);
    let error = wait("a reason", || library.status().error);
    assert!(error.contains("aren't in Amazon Photos"), "{error}");
    library.dismiss_error();
    assert_eq!(shown(&amazon.home).len(), 1);

    // It's all known the next time.
    drop((library, open));
    let library = open_with(&[&amazon], &temp.folder("library"));
    assert_eq!(library.open_links()(&[b]).unwrap(), [(id, vec![other])]);
}

#[test]
fn a_photo_leads_to_its_page_in_each_cloud() {
    let temp = Temp::new("pages");
    let photos = temp.folder("photos");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    let mut google = Cloud::new(&temp, "google", "Google Photos");
    google.library.sha1 = true;
    picture(&photos.join("2026-01-01_10-00-00.jpg"), 40, 1);
    for (cloud, id, seed) in [(&mut amazon, "one", 2), (&mut google, "two", 3)] {
        picture(&cloud.original(id), 90, seed);
        cloud.add(id, seed, Photo::default());
        cloud.library.owner = "me".into();
        cloud.save();
    }
    let library = open_with(&[&amazon, &google], &temp.folder("library"));
    keep_folder(&library, &photos, 1);
    let mine = library.view().photos[0];
    let mut there = Vec::new();
    for service in ["amazon", "google"] {
        library.connect(service);
        settled(&library, service, |view, status| {
            is_online(status, service)
                && view.source == Some(source(status, service).id)
                && !view.photos.is_empty()
        });
        there.push((
            source(&library.status(), service).id,
            library.view().photos[0],
        ));
    }
    let [(amazon_id, one), (google_id, two)] = there[..] else {
        panic!("{there:?}")
    };
    let pages = |photos: &[u32], from| library.pages()(photos, from).unwrap();
    assert!(pages(&[mine], None).is_empty());
    let [at_amazon, at_google] =
        ["amazon/one", "google/two"].map(|page| format!("https://example.com/{page}"));
    let both = [at_amazon.clone(), at_google.clone()];
    assert_eq!(pages(&[one, mine, two], None), both);
    let can = library.linker()(&[two], Some(google_id)).unwrap();
    assert_eq!(
        (&can.pages[..], can.sharer),
        (&["Google Photos".into()][..], None)
    );
    library.share(google_id, vec![two]);
    let error = wait("a reason", || library.status().error);
    assert!(error.contains("can't make links"), "{error}");
    library.dismiss_error();

    // Once it's in both, the one that's on screen has the first word. Only one of them
    // can show it to others.
    library.upload(vec![mine], amazon_id);
    done(&library);
    library.upload(vec![mine], google_id);
    done(&library);
    let first = |from| pages(&[mine], Some(from)).remove(0);
    assert!(first(amazon_id).contains("/amazon/"));
    assert!(first(google_id).contains("/google/"));
    let can = library.linker()(&[mine], Some(google_id)).unwrap();
    assert_eq!(can.pages, ["Google Photos", "Amazon Photos"]);
    assert_eq!(can.sharer, Some((amazon_id, "Amazon Photos".into())));
    assert!(
        pretend::Library::load(&amazon.home)
            .unwrap()
            .links
            .is_empty()
    );
}
