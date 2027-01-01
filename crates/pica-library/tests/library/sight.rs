//! What's in photos, with models that only pretend: they go by the color. The real
//! ones take part if `PICA_MODELS` says where they are.

use super::{cloud::*, *};
use pica_cloud::pretend::Photo;
use pica_library::{EVERYTHING, Kind, Model, Part, Readiness, THINGS, thing_of};

const BLUE: [u8; 3] = [35, 85, 195];
const GREEN: [u8; 3] = [35, 125, 45];
const WHITE: [u8; 3] = [235, 235, 235];
const GREY: [u8; 3] = [115, 115, 115];

/// A picture of one color, with noise so that no two are the same.
fn colored(path: &Path, color: [u8; 3], seed: u32) {
    let mut noise = seed.wrapping_mul(2_654_435_761) | 1;
    let picture = RgbImage::from_fn(900, 600, |_, _| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        Rgb(color.map(|c| c + (noise % 12) as u8))
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    picture.save(path).unwrap();
}

fn number(name: &str) -> u8 {
    let found = THINGS.iter().position(|thing| thing.name == name);
    found.unwrap() as u8
}

/// The names of the first copies, sorted.
fn sorted(library: &Library, photos: &[u32]) -> Vec<String> {
    let name = |photo: &u32| {
        let path = library.describe(*photo).unwrap().copies[0].path.clone();
        path.rsplit('/').next().unwrap().to_owned()
    };
    let mut names: Vec<String> = photos.iter().map(name).collect();
    names.sort();
    names
}

/// Waits until everything has been looked at.
fn looked(library: &Library) {
    wait("a model", || {
        assert_eq!(library.status().error, None);
        let ready = library.status().model(Model::Sight) == Readiness::Ready;
        (ready && !library.is_recognizing() && !library.is_sharpening()).then_some(())
    });
}

/// What's on the page of things, with how many photos each has.
fn things(library: &Library, source: Option<i64>) -> Vec<(String, u32)> {
    let show = Show::Albums(Kind::Thing);
    library.show_only(source, Part::All, show);
    settled(library, "things", |view, _| {
        (view.source, view.show, &view.part) == (source, show, &Part::All)
    });
    let events = library.view().events.clone();
    let all = events.iter().map(|e| (e.name.clone().unwrap(), e.photos));
    all.collect()
}

fn of(library: &Library, source: Option<i64>, part: Part) -> Vec<String> {
    library.show_only(source, part.clone(), Show::Photos);
    settled(library, "a thing", |view, _| {
        (view.source, view.show, &view.part) == (source, Show::Photos, &part)
    });
    sorted(library, &library.view().photos)
}

#[test]
fn photos_are_found_by_what_they_show() {
    let temp = Temp::new("sight");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    colored(&photos.join("2023-05-01_10-00-00_a.jpg"), BLUE, 1);
    colored(&photos.join("2024-05-01_10-00-00_b.jpg"), BLUE, 2);
    colored(&photos.join("2024-06-01_10-00-00_c.jpg"), GREEN, 3);
    colored(&photos.join("2024-07-01_10-00-00_d.jpg"), GREY, 4);
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    colored(&amazon.original("ship"), GREY, 5);
    amazon.add("ship", 5, Photo::default());
    colored(&amazon.original("secret"), BLUE, 6);
    let hidden = Photo {
        hidden: true,
        ..Photo::default()
    };
    amazon.add("secret", 6, hidden);
    // The service says the same about another photo, and something else.
    for name in ["sea", "Robots"] {
        amazon
            .library
            .things
            .insert(name.into(), vec!["ship".into()]);
    }
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &dir);
    keep_folder(&library, &photos, 4);
    library.connect("amazon");
    let status = settled(&library, "the list", |_, status| {
        is_online(status, "amazon") && source(status, "amazon").contents.albums[3] == 2
    });
    let cloud = source(&status, "amazon").id;
    library.fetch(&(0..6).collect::<Vec<_>>());
    wait("previews", || {
        let all = (0..6).filter(|p| library.thumbs().has(*p));
        (all.count() >= 5).then_some(())
    });

    // Nothing happens before the user wants it to.
    assert_eq!(status.model(Model::Sight), Readiness::Missing);
    assert!(!dir.join("models").exists() && !library.is_recognizing());
    let both = [("Sea".to_owned(), 1), ("Robots".to_owned(), 1)];
    let mut found = things(&library, Some(EVERYTHING));
    found.sort_by_key(|thing| thing.0 != "Sea");
    assert_eq!(found, both);
    let search = library.searcher();
    assert!(
        search(None, "sea", &mut |_| Ok(()))
            .unwrap()
            .photos
            .is_empty()
    );

    library.get_model(Model::Sight);
    assert!(library.status().is_busy());
    looked(&library);
    let named = |all: &[(String, u32)], name: &str| {
        let mut all = all.iter().filter(|thing| thing.0 == name);
        let found = all.next().map_or(0, |thing| thing.1);
        assert!(all.next().is_none(), "{name} is there twice");
        found
    };
    // The page that's shown follows a moment later.
    let all = wait("what was seen", || {
        let all = things(&library, Some(EVERYTHING));
        (named(&all, "Sea") == 3).then_some(all)
    });
    assert_eq!((named(&all, "Sea"), named(&all, "sea")), (3, 0));
    assert_eq!((named(&all, "Forests"), named(&all, "Robots")), (1, 1));
    let own = things(&library, None);
    assert_eq!((named(&own, "Sea"), named(&own, "Robots")), (2, 0));
    let view = library.view();
    let sea = view
        .events
        .iter()
        .position(|e| e.name.as_deref() == Some("Sea"));
    assert_eq!(thing_of(view.albums[sea.unwrap()]), Some(number("Sea")));

    // The hidden one is nowhere, although it's blue.
    let sea = Part::Thing(number("Sea"));
    let ab = ["2023-05-01_10-00-00_a.jpg", "2024-05-01_10-00-00_b.jpg"];
    assert_eq!(of(&library, None, sea.clone()), ab);
    let everywhere = of(&library, Some(EVERYTHING), sea.clone());
    assert_eq!(everywhere.len(), 3);
    assert!(everywhere.iter().any(|name| name.starts_with("ship")));
    let theirs = of(&library, Some(cloud), sea.clone());
    assert_eq!(theirs.len(), 1);
    assert_eq!(library.view().name.as_deref(), Some("Sea"));

    // Each photo knows, too.
    let photo = library.view().photos[0];
    assert_eq!(library.describe(photo).unwrap().things, Vec::<u8>::new());
    of(&library, None, sea.clone());
    let photo = library.view().photos[0];
    let about = library.describe(photo).unwrap();
    assert!(about.things.contains(&number("Sea")));
    let homes = library.home_finder()(photo).unwrap();
    let there = homes.iter().find(|home| home.part == sea).unwrap();
    assert_eq!(
        (there.name.as_str(), there.kind),
        ("Sea", Some(Kind::Thing))
    );
    assert_eq!(there.source, Some(EVERYTHING));

    // Words find them, also with a time.
    let words = |words: &str| {
        let found = search(None, words, &mut |_| Ok(())).unwrap();
        (sorted(&library, &found.photos), found.parts)
    };
    let part = |count| vec![("By what's in them".to_owned(), count)];
    let all_of = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    assert_eq!(words("waves at sea"), (all_of(&ab), part(2)));
    assert_eq!(words("the sea in 2023"), (all_of(&ab[..1]), part(1)));
    let forest = all_of(&["2024-06-01_10-00-00_c.jpg"]);
    assert_eq!(words("forest"), (forest, part(1)));
    let june = search(None, "june", &mut |_| Ok(())).unwrap();
    assert_eq!(june.parts[0].0, "By name, place and date");
    assert_eq!(june.parts.len(), 1);

    // And so does another photo.
    let similar = library.similar_finder()(None, photo).unwrap();
    assert_eq!((similar.like, similar.photos[0]), (Some(photo), photo));
    assert_eq!(sorted(&library, &similar.photos), ab);
    let parts = [("This photo".into(), 1), ("Like it".into(), 1)];
    assert_eq!(similar.parts, parts);

    // A new picture in the same file is looked at again.
    let d = photos.join("2024-07-01_10-00-00_d.jpg");
    assert_eq!(named(&own, "Snow"), 0);
    colored(&d, WHITE, 9);
    wait("the new picture", || {
        looked(&library);
        (named(&things(&library, None), "Snow") == 1).then_some(())
    });
    drop(library);

    // All of that is still known the next time.
    let library = open_with(&[&amazon], &dir);
    settled(&library, "the library", |view, _| view.photos.len() == 4);
    let again = things(&library, None);
    assert_eq!((named(&again, "Sea"), named(&again, "Snow")), (2, 1));
    assert_eq!(library.status().model(Model::Sight), Readiness::Ready);
}

#[test]
fn photos_are_described_when_the_user_wants_it() {
    let temp = Temp::new("captions");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for (i, color) in [BLUE, GREEN, WHITE].into_iter().enumerate() {
        colored(&photos.join(format!("{i}.jpg")), color, i as u32 + 1);
    }
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "a folder", |view, _| view.photos.len() == 3);
    let source = library.view().source;
    let all = library.view().photos.to_vec();
    let caption = |photo: u32| library.describe(photo).unwrap().caption;
    let blue = *all
        .iter()
        .find(|p| {
            library.describe(**p).unwrap().copies[0]
                .path
                .ends_with("0.jpg")
        })
        .unwrap();

    // They wait for the model. The second time, that's taken back.
    assert_eq!(library.describe_in_words(&all), 3);
    assert_eq!(library.describe_in_words(&all), 0);
    assert_eq!(library.describe_in_words(&[blue]), 1);
    assert_eq!(caption(blue), None);
    library.get_model(Model::Captions);
    let found = wait("a caption", || caption(blue));
    assert_eq!(found.text, "A picture of sea");
    assert_eq!(found.tags, ["sea", "color"]);
    wait("the end", || {
        let status = library.status();
        assert_eq!(status.error, None);
        (!status.is_busy()).then_some(())
    });
    assert_eq!(library.status().model(Model::Captions), Readiness::Ready);
    assert_eq!(all.iter().filter(|p| caption(**p).is_some()).count(), 1);

    // What they say is searched like a name, by the beginnings of words.
    let search = library.searcher();
    let count = |words: &str| {
        let found = search(source, words, &mut |_| Ok(())).unwrap();
        let named = found
            .parts
            .iter()
            .filter(|part| part.0.starts_with("By name"));
        named.map(|part| part.1).sum::<u32>()
    };
    assert_eq!(
        (count("picture"), count("pict col"), count("ture")),
        (1, 1, 0)
    );

    // The one that the user looks at comes by itself.
    let other = all.iter().find(|photo| **photo != blue).copied().unwrap();
    library.describe_soon(Some(other));
    wait("another caption", || caption(other));

    // It goes when the picture does.
    colored(&photos.join("0.jpg"), GREEN, 9);
    wait("the new picture", || caption(blue).is_none().then_some(()));
}

#[test]
fn a_download_that_is_stopped_leaves_nothing_to_wait_for() {
    let temp = Temp::new("models");
    let library = open(&temp.folder("library"));
    library.get_model(Model::Sight);
    library.stop_model(Model::Sight);
    wait("the end", || (!library.status().is_busy()).then_some(()));
    let readiness = library.status().model(Model::Sight);
    // It was only pretend, so it may have been faster.
    assert!(readiness != Readiness::Coming(0), "{readiness:?}");
    assert_eq!(library.status().error, None);
}
