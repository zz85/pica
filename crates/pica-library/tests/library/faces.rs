//! People, with models that only pretend: every color is somebody's face, apart from
//! grey.

use super::{cloud::*, *};
use pica_cloud::pretend::Photo;
use pica_library::{EVERYTHING, Guess, Kind, Model, Part, Readiness, Say, Who};

const BLUE: [u8; 3] = [35, 85, 195];
const GREEN: [u8; 3] = [35, 125, 45];
const RED: [u8; 3] = [195, 55, 45];
const GREY: [u8; 3] = [115, 115, 115];

/// Where everyone is in a picture, in pixels: from the left, from the top, and how
/// large.
type Crowd<'a> = &'a [([u8; 3], [u32; 3])];

/// A grey picture with some people, with noise so that no two are the same.
fn crowd(path: &Path, seed: u32, people: Crowd) {
    let mut noise = seed.wrapping_mul(2_654_435_761) | 1;
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let is_in = |[left, top, size]: [u32; 3]| {
            (left..left + size).contains(&x) && (top..top + size).contains(&y)
        };
        let color = people.iter().find(|person| is_in(person.1));
        Rgb(color
            .map_or(GREY, |person| person.0)
            .map(|c| c + (noise % 12) as u8))
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    picture.save(path).unwrap();
}

/// Waits until everyone has been looked for.
fn met(library: &Library) {
    wait("faces", || {
        assert_eq!(library.status().error, None);
        let ready = library.status().model(Model::Faces) == Readiness::Ready;
        (ready && !library.is_meeting() && !library.is_sharpening()).then_some(())
    });
}

/// What's on the page of people: their number, name and photos.
fn people(library: &Library, source: Option<i64>) -> Vec<(i64, String, u32)> {
    let show = Show::Albums(Kind::Person);
    library.show_only(source, Part::All, show);
    settled(library, "people", |view, _| {
        (view.source, view.show, &view.part) == (source, show, &Part::All)
    });
    let view = library.view();
    let events = view.events.iter().zip(view.albums.iter());
    let person = |(event, id): (&pica_library::Event, &i64)| {
        (*id, event.name.clone().unwrap(), event.photos)
    };
    events.map(person).collect()
}

fn named(library: &Library) -> Vec<(String, u32)> {
    let all = people(library, Some(EVERYTHING)).into_iter();
    all.map(|(_, name, photos)| (name, photos)).collect()
}

/// Waits until the page of people says this.
fn becomes(library: &Library, right: &[(&str, u32)]) {
    let started = Instant::now();
    loop {
        met(library);
        let now = named(library);
        let own = now.iter().map(|(name, photos)| (name.as_str(), *photos));
        if own.eq(right.iter().copied()) {
            return;
        }
        let late = started.elapsed() > Duration::from_secs(20);
        assert!(!late, "{now:?} never became {right:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn file_name(library: &Library, photo: u32) -> String {
    let path = library.describe(photo).unwrap().copies[0].path.clone();
    path.rsplit('/').next().unwrap().to_owned()
}

/// The names of the photos that somebody is on.
fn of(library: &Library, source: Option<i64>, person: i64) -> Vec<String> {
    let part = Part::Album(person);
    library.show_only(source, part.clone(), Show::Photos);
    settled(library, "a person", |view, _| {
        (view.source, &view.part) == (source, &part)
    });
    let view = library.view();
    let mut names: Vec<String> = view.photos.iter().map(|p| file_name(library, *p)).collect();
    names.sort();
    names
}

/// Blue is on four photos, green on three, one of these with blue. Red is on two.
fn party(folder: &Path) {
    let day = |day: u32| folder.join(format!("2024-05-{day:02}_10-00-00.jpg"));
    crowd(&day(1), 1, &[(BLUE, [100, 100, 200])]);
    crowd(&day(2), 2, &[(BLUE, [500, 200, 250])]);
    crowd(&day(3), 3, &[(BLUE, [300, 150, 300])]);
    crowd(
        &day(4),
        4,
        &[(GREEN, [600, 100, 200]), (BLUE, [100, 300, 200])],
    );
    crowd(&day(5), 5, &[(GREEN, [200, 200, 220])]);
    crowd(&day(6), 6, &[(GREEN, [400, 200, 300])]);
    crowd(&day(7), 7, &[(RED, [400, 200, 300])]);
    crowd(&day(8), 8, &[(RED, [100, 200, 300])]);
    crowd(&day(9), 9, &[]);
}

#[test]
fn people_are_found_and_get_the_names_the_user_gives_them() {
    let temp = Temp::new("faces");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    party(&photos);
    let library = open(&dir);
    keep_folder(&library, &photos, 9);

    // Nobody looks for faces before the user wants it.
    assert_eq!(library.status().model(Model::Faces), Readiness::Missing);
    assert!(named(&library).is_empty() && !library.is_meeting());
    library.get_model(Model::Faces);
    becomes(&library, &[("", 4), ("", 3)]);
    wait("the count", || (library.status().people == 2).then_some(()));

    // Each photo on that page shows the one it's about.
    let view = library.view();
    assert_eq!(view.parts.len(), 2);
    let about = |view: &View, at: usize| {
        let (photo, place) = (view.photos[at], view.parts[at].unwrap());
        let face = library.portrayer()(&[(photo, place)], 32)
            .remove(0)
            .unwrap();
        let middle = &face.rgba[(16 * 32 + 16) * 4..][..3];
        // There's more around it.
        assert!(face.rgba[..3].iter().all(|part| part.abs_diff(120) < 15));
        [middle[0], middle[1], middle[2]]
    };
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 40);
    assert!(near(about(&view, 0), BLUE), "{:?}", about(&view, 0));
    assert!(near(about(&view, 1), GREEN), "{:?}", about(&view, 1));

    let everyone = people(&library, None);
    let (blue, green) = (everyone[0].0, everyone[1].0);
    let say = library.listener();
    let name = |who: &[i64], name: &str| say(Say::Name(Who::People(who.to_vec()), name.into()));
    let before = name(&[blue], " Ada ").unwrap();
    becomes(&library, &[("Ada", 4), ("", 3)]);
    assert!(name(&[blue], "  ").is_err());

    // That can be taken back, and done again.
    let again = say(Say::Back(before)).unwrap();
    becomes(&library, &[("", 4), ("", 3)]);
    say(Say::Back(again)).unwrap();
    becomes(&library, &[("Ada", 4), ("", 3)]);

    // Another one with the same name is the same person.
    let before = name(&[green], "ada").unwrap();
    becomes(&library, &[("Ada", 6)]);
    say(Say::Back(before)).unwrap();
    becomes(&library, &[("Ada", 4), ("", 3)]);
    name(&[green], "Bob").unwrap();
    becomes(&library, &[("Ada", 4), ("Bob", 3)]);

    // A photo says who's on it, from left to right.
    let view = library.view();
    library.show_only(None, Part::Album(green), Show::Photos);
    settled(&library, "Bob", |view, _| view.part == Part::Album(green));
    assert_eq!(library.view().name.as_deref(), Some("Bob"));
    drop(view);
    let both = library.view().photos.to_vec();
    let both = both
        .into_iter()
        .find(|photo| file_name(&library, *photo).contains("05-04"));
    let both = both.unwrap();
    let faces = library.describe(both).unwrap().faces;
    let who: Vec<&str> = faces.iter().map(|face| face.name.as_str()).collect();
    assert_eq!(who, ["Ada", "Bob"]);
    assert!(
        (faces[1].place.left - 600.0 / 900.0).abs() < 0.01,
        "{:?}",
        faces[1]
    );
    assert!(
        (faces[1].place.height - 200.0 / 600.0).abs() < 0.02,
        "{:?}",
        faces[1]
    );

    // Searches and the list of where a photo is know them, too.
    let search = library.searcher();
    let find = |words: &str| search(None, words, &mut |_| Ok(())).unwrap();
    assert_eq!(find("ada").photos.len(), 4);
    assert_eq!(find("ada bob").photos, [both]);
    let homes = library.home_finder()(both).unwrap();
    let homes = homes.iter().filter(|home| home.kind == Some(Kind::Person));
    assert_eq!(
        homes.map(|home| &home.name).collect::<Vec<_>>(),
        ["Ada", "Bob"]
    );

    // Somebody new who looks the same is the same.
    let new = photos.join("2024-05-10_10-00-00.jpg");
    crowd(&new, 10, &[(BLUE, [200, 100, 250])]);
    becomes(&library, &[("Ada", 5), ("Bob", 3)]);
    // And one more photo makes somebody of a stranger.
    crowd(
        &photos.join("2024-05-11_10-00-00.jpg"),
        11,
        &[(RED, [200, 100, 250])],
    );
    becomes(&library, &[("Ada", 5), ("Bob", 3), ("", 3)]);

    // Another picture in the same file has other people in it.
    crowd(&new, 12, &[(GREEN, [200, 100, 250])]);
    becomes(&library, &[("Ada", 4), ("Bob", 4), ("", 3)]);
    fs::remove_file(&new).unwrap();
    becomes(&library, &[("Ada", 4), ("Bob", 3), ("", 3)]);

    // What the user doesn't want to see stays away.
    let red = people(&library, None)[2].0;
    let before = say(Say::Ignore(vec![red], true)).unwrap();
    becomes(&library, &[("Ada", 4), ("Bob", 3)]);
    wait("the count", || (library.status().people == 2).then_some(()));
    say(Say::Back(before)).unwrap();
    becomes(&library, &[("Ada", 4), ("Bob", 3), ("", 3)]);
    drop(library);

    let library = open(&dir);
    settled(&library, "the library", |view, _| view.photos.len() == 10);
    assert_eq!(
        named(&library),
        [("Ada".into(), 4), ("Bob".into(), 3), ("".into(), 3)]
    );
    assert_eq!(library.status().people, 3);
    assert_eq!(of(&library, None, blue).len(), 4);
}

#[test]
fn mistakes_are_put_right_for_good() {
    let temp = Temp::new("strangers");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    party(&photos);
    let library = open(&dir);
    keep_folder(&library, &photos, 9);
    library.get_model(Model::Faces);
    becomes(&library, &[("", 4), ("", 3)]);
    let everyone = people(&library, None);
    let (blue, green) = (everyone[0].0, everyone[1].0);
    let say = library.listener();
    say(Say::Name(Who::People(vec![blue]), "Ada".into())).unwrap();

    // It isn't Ada on the first one. That stays so, whatever else is found.
    let all = of(&library, None, blue);
    let view = library.view();
    let first = view.photos.iter().copied();
    let first = first
        .min_by_key(|photo| file_name(&library, *photo))
        .unwrap();
    let before = say(Say::Not(blue, vec![first])).unwrap();
    becomes(&library, &[("Ada", 3), ("", 3)]);
    crowd(
        &photos.join("2024-05-10_10-00-00.jpg"),
        10,
        &[(BLUE, [200, 100, 250])],
    );
    becomes(&library, &[("Ada", 4), ("", 3)]);
    assert_eq!(of(&library, None, blue)[..3], all[1..]);
    let face = library.describe(first).unwrap().faces.remove(0);
    assert_eq!((face.person, face.name.as_str()), (None, ""));
    say(Say::Back(before)).unwrap();
    becomes(&library, &[("Ada", 5), ("", 3)]);

    // It's somebody nobody has seen before.
    let before = say(Say::Name(Who::Face(face.face), "Eve".into())).unwrap();
    becomes(&library, &[("Ada", 4), ("Eve", 1), ("", 3)]);
    let again = say(Say::Back(before)).unwrap();
    becomes(&library, &[("Ada", 5), ("", 3)]);
    say(Say::Back(again)).unwrap();
    becomes(&library, &[("Ada", 4), ("Eve", 1), ("", 3)]);
    // No, it's Ada after all.
    say(Say::Same(Who::Face(face.face), blue)).unwrap();
    becomes(&library, &[("Ada", 5), ("", 3)]);

    // Those who look like somebody come first.
    let ponder = library.ponderer();
    let find = |who: Who| -> Vec<(String, bool)> {
        let all = ponder(who).unwrap().guesses.into_iter();
        all.map(
            |Guess {
                 name, is_likely, ..
             }| (name, is_likely),
        )
        .collect()
    };
    assert_eq!(find(Who::People(vec![green])), [("Ada".into(), false)]);
    assert_eq!(find(Who::People(vec![blue])), []);
    let puzzle = ponder(Who::Face(face.face)).unwrap();
    assert_eq!(puzzle.now.map(|now| now.name).as_deref(), Some("Ada"));
    assert_eq!((puzzle.faces.len(), puzzle.guesses.len()), (1, 0));
    let puzzle = ponder(Who::People(vec![blue])).unwrap();
    assert_eq!((puzzle.name.as_str(), puzzle.faces.len()), ("Ada", 5));
    say(Say::Not(blue, vec![first])).unwrap();
    assert_eq!(find(Who::Face(face.face)), [("Ada".into(), true)]);
    say(Say::Same(Who::Face(face.face), blue)).unwrap();

    // Three photos of Ada show somebody else, who looks just like Ada. That holds
    // when everyone is compared again, too.
    of(&library, None, blue);
    let wrong = library.view().photos[..3].to_vec();
    let before = say(Say::Not(blue, wrong)).unwrap();
    becomes(&library, &[("Ada", 2), ("", 3), ("", 3)]);
    crowd(
        &photos.join("2024-05-11_10-00-00.jpg"),
        11,
        &[(GREEN, [200, 100, 250])],
    );
    becomes(&library, &[("Ada", 2), ("", 4), ("", 3)]);
    say(Say::Back(before)).unwrap();
    becomes(&library, &[("Ada", 5), ("", 4)]);
    drop(library);
    let library = open(&dir);
    settled(&library, "the library", |_, status| status.people == 2);
    assert_eq!(of(&library, Some(EVERYTHING), blue).len(), 5);
}

#[test]
fn services_know_some_people_by_name() {
    let temp = Temp::new("friends");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    party(&photos);
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    crowd(&amazon.original("beach"), 20, &[(BLUE, [100, 100, 300])]);
    crowd(&amazon.original("boat"), 21, &[(BLUE, [400, 100, 300])]);
    crowd(&amazon.original("back"), 22, &[]);
    crowd(&amazon.original("secret"), 23, &[(BLUE, [400, 200, 300])]);
    for (id, day) in [("beach", 5), ("boat", 6), ("back", 7)] {
        amazon.add(id, day, Photo::default());
    }
    let hidden = Photo {
        hidden: true,
        ..Photo::default()
    };
    amazon.add("secret", 8, hidden);
    let there = ["beach", "boat", "back"].map(str::to_owned).to_vec();
    amazon.library.people.insert("Ada".into(), there);
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &dir);
    keep_folder(&library, &photos, 9);
    library.connect("amazon");
    let status = settled(&library, "the list", |_, status| {
        is_online(status, "amazon") && source(status, "amazon").contents.albums[1] == 1
    });
    let cloud = source(&status, "amazon").id;
    library.fetch(&(0..13).collect::<Vec<_>>());
    wait("previews", || {
        let all = (0..13).filter(|photo| library.thumbs().has(*photo));
        (all.count() >= 12).then_some(())
    });
    library.get_model(Model::Faces);

    // The hidden one is nowhere. The service's own is there next to Pica's.
    becomes(&library, &[("Ada", 3), ("", 6), ("", 3)]);
    let blue = people(&library, Some(EVERYTHING))[1].0;
    let ponder = library.ponderer();
    let found = ponder(Who::People(vec![blue])).unwrap();
    assert_eq!((found.name.as_str(), found.guesses.len()), ("", 1));
    let guess = &found.guesses[0];
    assert_eq!((guess.name.as_str(), guess.person), ("Ada", None));
    // Or they are chosen together. By itself, only the service can name them.
    let theirs = people(&library, Some(EVERYTHING))[0].0;
    let found = ponder(Who::People(vec![theirs, blue])).unwrap();
    assert_eq!(
        (found.name.as_str(), found.who),
        ("Ada", Who::People(vec![blue]))
    );
    assert!(ponder(Who::People(vec![theirs])).is_err());
    let view = library.view();
    assert!(view.people.contains(&blue) && !view.people.contains(&theirs));

    // With the same name, they are one, and have the photos of both.
    let say = library.listener();
    say(Say::Name(Who::People(vec![blue]), "Ada".into())).unwrap();
    becomes(&library, &[("Ada", 7), ("", 3)]);
    assert_eq!(of(&library, Some(EVERYTHING), blue).len(), 7);
    assert_eq!(of(&library, None, blue).len(), 4);
    assert_eq!(of(&library, Some(cloud), blue).len(), 3);
    let one = library.view().photos[0];
    let homes = library.home_finder()(one).unwrap();
    let homes = homes.iter().filter(|home| home.kind == Some(Kind::Person));
    assert!(homes.map(|home| &home.name).eq(["Ada"]));
}
