//! Cloud libraries, which are folders here.

use super::*;
use pica_cloud::pretend::{self, Photo, Pretend};
use pica_library::{
    Service,
    stats::{Measure, Since},
};
use std::{collections::BTreeMap, sync::Arc};

pub const RED: [u8; 3] = [190, 40, 40];
const GREEN: [u8; 3] = [40, 150, 50];
const BLUE: [u8; 3] = [40, 60, 190];
const GREY: [u8; 3] = [120, 120, 120];

/// A file, and the color and width of the picture in it.
type Picture = (&'static str, [u8; 3], u32);

/// The first photos of the grid.
pub const PHOTOS: [(u32, u32); 3] = [(277, 135), (394, 135), (510, 135)];
/// The first albums.
const ALBUMS: [(u32, u32); 3] = [(320, 150), (515, 150), (710, 150)];

/// The first cloud library that can be connected, if there's no other source.
pub const CONNECT: &str = "click:100,199";
/// Rows of the sidebar, once a cloud is part of the library. The library has rows
/// for the same things above it, and then there are suggestions.
const FIRST_CLOUD: &str = "click:100,401";
const FAVORITES: &str = "click:60,425";
const ALL_ALBUMS: &str = "click:60,447";
const TRASH: &str = "click:60,491";

impl Desk {
    pub fn with_clouds(name: &str, clouds: &[(&str, &pretend::Library, &[Picture])]) -> Self {
        let dir = std::env::temp_dir().join(format!("pica-window-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let clouds = clouds.iter().map(|(id, library, pictures)| {
            let home = dir.join(id);
            fs::create_dir_all(&home).unwrap();
            library.save(&home).unwrap();
            for (file, color, width) in *pictures {
                let picture = RgbImage::from_pixel(*width, width * 2 / 3, Rgb(*color));
                picture.save(home.join(file)).unwrap();
            }
            // Another account is in "google-2".
            let service = id.split('-').next().unwrap();
            format!("{service}={}", home.display())
        });
        let clouds = clouds.collect();
        Self::of(dir, clouds)
    }

    /// The colors of three photos after some steps, up to the first that isn't there.
    pub fn colors(&self, steps: &str, places: [(u32, u32); 3]) -> String {
        let picture = self.after(steps);
        let colors = places.map(|place| name(at(&picture, place)));
        let colors: Vec<_> = colors.into_iter().take_while(|c| *c != "nothing").collect();
        colors.join(" ")
    }

    /// Opens the library without the app, and waits for something in it.
    fn library(&self, is_there: impl Fn(&Library) -> bool) -> Library {
        let services = ["amazon", "google"].map(|id| {
            let service = Pretend::new(id, id, &self.dir.join(id));
            Arc::new(service) as Arc<dyn Service>
        });
        let library = Library::open_with(services.into(), &self.dir.join("library"), || {});
        let library = library.unwrap();
        let started = Instant::now();
        while !is_there(&library) {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
        library
    }
}

pub fn photo(id: &str, day: u32) -> Photo {
    Photo {
        id: id.into(),
        name: format!("{id}.png"),
        file: format!("{id}.png").into(),
        taken: format!("2026-02-{day:02}T12:00:00"),
        ..Photo::default()
    }
}

fn group(name: &str, photos: &[&str]) -> BTreeMap<String, Vec<String>> {
    let photos = photos.iter().map(|id| id.to_string()).collect();
    BTreeMap::from([(name.into(), photos)])
}

pub fn name([r, g, b]: [u8; 3]) -> &'static str {
    match (r > 90, g > 90, b > 90) {
        (true, false, false) => "red",
        (false, true, false) => "green",
        (false, false, true) => "blue",
        (true, true, true) => "grey",
        _ => "nothing",
    }
}

/// Amazon Photos with a red, a green and a blue photo, and a grey one that's hidden.
fn colorful(name: &str) -> Desk {
    let mut green = photo("green", 3);
    green.favorite = true;
    let mut grey = photo("grey", 1);
    grey.hidden = true;
    let amazon = pretend::Library {
        owner: "me".into(),
        photos: vec![photo("red", 4), green, photo("blue", 2), grey],
        albums: group("Trip", &["blue", "green"]),
        people: group("Ana", &["red"]),
        ..pretend::Library::default()
    };
    let pictures = [
        ("red.png", RED, 600),
        ("green.png", GREEN, 600),
        ("blue.png", BLUE, 600),
        ("grey.png", GREY, 600),
    ];
    let desk = Desk::with_clouds(name, &[("amazon", &amazon, &pictures)]);
    // It's the only service, and the second thing that can be added.
    assert_eq!(desk.colors("click:100,199 cmd-k", PHOTOS), "red green blue");
    desk
}

#[test]
fn a_cloud_is_browsed_by_favorites_and_albums() {
    let desk = colorful("browse");
    let favorites = format!("{FIRST_CLOUD} {FAVORITES}");
    assert_eq!(desk.colors(&favorites, PHOTOS), "green");
    assert_eq!(
        desk.colors(&format!("{favorites} escape"), PHOTOS),
        "red green blue"
    );

    let albums = format!("{FIRST_CLOUD} {ALL_ALBUMS}");
    assert_eq!(desk.colors(&albums, ALBUMS), "green");
    let album = format!("{albums} double:320,150");
    assert_eq!(desk.colors(&album, PHOTOS), "green blue");
    assert_eq!(desk.colors(&format!("{album} escape"), ALBUMS), "green");

    // Its card plays it, from the oldest photo on.
    let play = format!("{albums} click:320,150 cmd-enter space e e e");
    let middle = [(720, 300); 3];
    assert_eq!(desk.colors(&play, middle), "blue blue blue");
    let next = format!("{play} right");
    assert_eq!(desk.colors(&next, middle), "green green green");
    assert_eq!(desk.colors(&format!("{next} escape"), ALBUMS), "green");
}

#[test]
fn photos_are_found_by_who_is_on_them() {
    let desk = colorful("search");
    // Someone's name, in the whole library.
    let search = "cmd-f a n a enter";
    assert_eq!(desk.colors(search, PHOTOS), "red");
    assert_eq!(
        desk.colors(&format!("{search} escape"), PHOTOS),
        "red green blue"
    );
    assert_eq!(desk.colors("cmd-f x y z escape", PHOTOS), "red green blue");
    assert_eq!(desk.colors("cmd-f x y z enter", PHOTOS), "");
}

#[test]
fn photos_are_found_while_somebody_types() {
    let desk = colorful("typing");
    let all = "red green blue";
    // By each letter more, or one less.
    for (typed, found) in [
        ("r e", "red green"),
        ("r e d", "red"),
        ("r e d backspace", "red green"),
        ("r e d backspace backspace backspace", all),
        ("x", ""),
        ("x escape", all),
    ] {
        assert_eq!(desk.colors(&format!("cmd-f {typed}"), PHOTOS), found);
    }
    // It leads back to where they were, whether they finish it or not.
    let album = format!("{FIRST_CLOUD} {ALL_ALBUMS} double:320,150");
    assert_eq!(desk.colors(&album, PHOTOS), "green blue");
    let blue = format!("{album} cmd-f b l");
    assert_eq!(desk.colors(&blue, PHOTOS), "blue");
    for leave in ["escape", "enter escape", "u enter cmd-f r e d enter escape"] {
        assert_eq!(
            desk.colors(&format!("{blue} {leave}"), PHOTOS),
            "green blue"
        );
    }
    // A search that was done stays when the next is given up.
    let next = format!("{blue} enter cmd-f r e d");
    assert_eq!(desk.colors(&next, PHOTOS), "red");
    assert_eq!(desk.colors(&format!("{next} escape"), PHOTOS), "blue");
    let back = format!("{next} escape escape");
    assert_eq!(desk.colors(&back, PHOTOS), "green blue");
    // What's found can be used at once.
    let picked = "cmd-f r e click:394,135 p";
    assert_eq!(desk.colors(picked, PHOTOS), "red green");
    assert_eq!(desk.colors("alt-p", PHOTOS), "green");
}

#[test]
fn nobody_waits_for_what_a_service_adds_to_a_search() {
    let amazon = pretend::Library {
        owner: "me".into(),
        photos: vec![photo("red", 4), photo("green", 3), photo("blue", 2)],
        people: group("Ana", &["red"]),
        // That's in the name, too.
        things: group("An", &["blue"]),
        slow: 2000,
        ..pretend::Library::default()
    };
    let pictures = [
        ("red.png", RED, 600),
        ("green.png", GREEN, 600),
        ("blue.png", BLUE, 600),
    ];
    let desk = Desk::with_clouds("answers", &[("amazon", &amazon, &pictures)]);
    let connect = format!("{CONNECT} cmd-k");
    assert_eq!(desk.colors(&connect, PHOTOS), "red green blue");

    // The last photo is the one that's here, until the other comes.
    let search = "cmd-f a n a enter";
    let picked = format!("{search} right right p");
    assert_eq!(desk.colors(&picked, PHOTOS), "red blue");
    assert_eq!(desk.colors("alt-p", PHOTOS), "red");
    // Leaving it is fine. What comes later doesn't lead back to it, but once the user
    // goes back, it's all there.
    let left = format!("{search} escape wait:3");
    assert_eq!(desk.colors(&left, PHOTOS), "red green blue");
    let back = format!("{search} right right j enter");
    assert_eq!(desk.colors(&back, PHOTOS), "red green blue");
    let back = format!("{back} escape escape");
    assert_eq!(desk.colors(&back, PHOTOS), "red blue");
}

#[test]
fn versions_in_two_clouds_are_one_photo_until_told_otherwise() {
    let of = |photos| pretend::Library {
        owner: "me".into(),
        photos,
        ..pretend::Library::default()
    };
    let amazon = of(vec![photo("one", 4), photo("two", 3)]);
    let google = of(vec![photo("one", 4), photo("three", 2)]);
    let desk = Desk::with_clouds(
        "versions",
        &[
            (
                "amazon",
                &amazon,
                &[("one.png", RED, 900), ("two.png", GREEN, 600)],
            ),
            (
                "google",
                &google,
                &[("one.png", RED, 450), ("three.png", BLUE, 600)],
            ),
        ],
    );
    desk.after("click:100,199 cmd-k");
    // Amazon Photos has a row above it now.
    let second = "click:100,445";
    desk.after(&format!("{second} cmd-k"));
    assert_eq!(desk.colors("cmd-1", PHOTOS), "red green blue");

    // Only those in both, then only those that aren't in Google Photos.
    assert_eq!(
        desk.colors("w click:1291,101 click:1291,129", PHOTOS),
        "red"
    );
    assert_eq!(desk.colors("w click:1338,129", PHOTOS), "green");

    let library = desk.library(|library| library.view().photos.len() == 3);
    let photo = library.view().photos[0];
    assert_eq!(library.versions(photo).len(), 2);
    drop(library);

    // They're told apart in the card about the photo, and put together again.
    desk.after("click:277,135 i click:1315,757");
    let library = desk.library(|library| library.view().photos.len() == 4);
    let photos = library.view().photos.clone();
    assert_eq!(library.versions(photos[0]), [photos[0]]);
    drop(library);
    desk.after("click:277,135 shift-right cmd-l");
    let library = desk.library(|library| library.view().photos.len() == 3);
    assert_eq!(library.versions(library.view().photos[0]).len(), 2);
}

impl Desk {
    /// The photos in the first cloud that are like that.
    fn online(&self, are: impl Fn(&Photo) -> bool) -> String {
        let library = pretend::Library::load(&self.dir.join("amazon")).unwrap();
        let photos = library.photos.iter().filter(|photo| are(photo));
        let ids: Vec<_> = photos.map(|photo| photo.id.clone()).collect();
        ids.join(" ")
    }
}

#[test]
fn favorites_and_the_trash_of_a_cloud_are_a_key_away() {
    let desk = colorful("change");
    let red = format!("{FIRST_CLOUD} click:277,135");
    desk.after(&format!("{red} f"));
    assert_eq!(desk.online(|photo| photo.favorite), "red green");
    // One of two isn't a favorite yet, so both are afterwards.
    let both = format!("{red} shift-right shift-right f");
    desk.after(&both);
    assert_eq!(desk.online(|photo| photo.favorite), "red green blue");
    desk.after(&both);
    assert_eq!(desk.online(|photo| photo.favorite), "");
    // With only one cloud, that's clear even from all of the library.
    desk.after("click:394,135 f");
    assert_eq!(desk.online(|photo| photo.favorite), "green");

    let trashed = |photo: &Photo| photo.trashed;
    let discard = format!("{red} backspace");
    assert_eq!(desk.colors(&discard, PHOTOS), "green blue");
    assert_eq!(desk.online(trashed), "red");
    // The next one goes and comes back.
    let undone = format!("{FIRST_CLOUD} click:394,135 backspace cmd-z");
    assert_eq!(desk.colors(&undone, PHOTOS), "green blue");
    assert_eq!(desk.online(trashed), "red");
    // It has to be on screen for that.
    desk.after("click:277,135 backspace");
    assert_eq!(desk.online(trashed), "red");
    let trash = format!("{FIRST_CLOUD} {TRASH}");
    assert_eq!(desk.colors(&trash, PHOTOS), "red");
    desk.after(&format!("{trash} click:277,135 shift-backspace"));
    assert_eq!(desk.online(trashed), "");
}

#[test]
fn albums_of_a_cloud_are_made_and_filled() {
    let desk = colorful("albums");
    let album = |name: &str| {
        let library = pretend::Library::load(&desk.dir.join("amazon")).unwrap();
        library.albums.get(name).map(|photos| photos.join(" "))
    };
    // "Trip" is the first with a T, and "Tea" a new one.
    let red = format!("{FIRST_CLOUD} click:277,135");
    desk.after(&format!("{red} b t enter"));
    assert_eq!(album("Trip").unwrap(), "blue green red");
    desk.after(&format!("{red} b t e a down enter cmd-z"));
    assert_eq!(album("tea").unwrap(), "");
    desk.after(&format!("{red} b n o escape"));
    assert_eq!(album("no"), None);
    // Out of an album isn't into the trash.
    let trip = format!("{FIRST_CLOUD} {ALL_ALBUMS} double:320,150");
    assert_eq!(desk.colors(&trip, PHOTOS), "red green blue");
    let less = format!("{trip} click:277,135 backspace");
    assert_eq!(desk.colors(&less, PHOTOS), "green blue");
    assert_eq!(album("Trip").unwrap(), "blue green");
    // Pica only removes its own albums.
    let list = format!("{FIRST_CLOUD} {ALL_ALBUMS}");
    let kept = format!("{list} click:320,150 backspace");
    assert_eq!(desk.colors(&kept, ALBUMS), "green");
    assert_eq!(album("Trip").unwrap(), "blue green");
    assert_eq!(desk.online(|photo| photo.trashed), "");
}

#[test]
fn photos_from_a_folder_are_sent_to_a_cloud() {
    let desk = colorful("upload");
    let photos = desk.dir.join("photos");
    fs::create_dir_all(&photos).unwrap();
    let picture = |name: &str, seed: u32| {
        // Anything smaller than 16 KB is no photo.
        let noise = |x: u32, y: u32| (x * 7919 + y * 104_729 + seed) as u8;
        let picture = RgbImage::from_fn(300, 200, |x, y| Rgb([noise(x, y), noise(y, x), 90]));
        picture.save(photos.join(name)).unwrap();
        fs::read(photos.join(name)).unwrap()
    };
    let sea = picture("sea.png", 1);
    desk.after("cmd-a cmd-u escape");
    assert_eq!(desk.online(|_| true), "red green blue grey");
    desk.after("cmd-a cmd-u enter");
    assert_eq!(desk.online(|_| true), "red green blue grey new-4");
    assert!(fs::read(desk.dir.join("amazon/new-4")).unwrap() == sea);
    // The first isn't sent again. Undoing that only concerns the second.
    picture("beach.png", 2);
    desk.after("cmd-a cmd-u enter cmd-z");
    assert_eq!(desk.online(|_| true), "red green blue grey new-4 new-5");
    assert_eq!(desk.online(|photo| photo.trashed), "new-5");
}

#[test]
fn a_cloud_that_wants_a_sign_in_explains_it() {
    let google = pretend::Library {
        owner: "me".into(),
        code: "secret".into(),
        photos: vec![photo("red", 4)],
        ..pretend::Library::default()
    };
    let desk = Desk::with_clouds("sign-in", &[("google", &google, &[("red.png", RED, 600)])]);
    let connect = CONNECT;
    // What's on the clipboard has to be what it wants. Otherwise it says why not.
    let wrong = desk.after(&format!("{connect} copied:nonsense enter"));
    let red_words = wrong
        .pixels()
        .filter(|p| p[0] > 200 && p[1] < 150 && p[2] < 140);
    assert!(red_words.count() > 100, "no word of what went wrong");
    assert_eq!(desk.colors(&format!("{connect} escape"), PHOTOS), "");
    // Both the button's key and the usual one for pasting do it.
    let steps = format!("{connect} copied:secret cmd-v cmd-k");
    assert_eq!(desk.colors(&steps, PHOTOS), "red");
}

#[test]
fn all_photos_are_there_at_once_from_every_account() {
    let of = |owner: &str, id: &str, day: u32| pretend::Library {
        owner: owner.into(),
        photos: vec![photo(id, day)],
        ..pretend::Library::default()
    };
    let amazon = of("me", "red", 9);
    let first = of("me@example.com", "green", 8);
    let mut second = of("you@example.com", "blue", 7);
    second.code = "secret".into();
    let desk = Desk::with_clouds(
        "everything",
        &[
            ("amazon", &amazon, &[("red.png", RED, 600)]),
            ("google", &first, &[("green.png", GREEN, 600)]),
            ("google-2", &second, &[("blue.png", BLUE, 600)]),
        ],
    );
    // Windows has no key for the first, as it isn't offered there.
    let first = if cfg!(windows) {
        CONNECT
    } else {
        "cmd-shift-a"
    };
    assert_eq!(
        desk.colors(&format!("{first} cmd-shift-g"), PHOTOS),
        "green"
    );
    let another = "cmd-shift-g copied:secret enter";
    assert_eq!(desk.colors(another, PHOTOS), "blue");
    // That's what it starts with, as long as nothing is part of the library.
    assert_eq!(desk.colors("home", PHOTOS), "red green blue");
    assert_eq!(desk.colors("cmd-1", PHOTOS), "");
    assert_eq!(desk.colors("home", PHOTOS), "");
    assert_eq!(desk.colors("cmd-0", PHOTOS), "red green blue");
    assert_eq!(desk.colors("home", PHOTOS), "red green blue");
}

#[test]
fn the_console_tells_what_comes_from_the_cloud() {
    let desk = colorful("console");
    let photo = |picture: &RgbaImage, y| name(at(picture, (720, y)));
    // Between who did something and how many bytes that took.
    let words = |picture: &RgbaImage| {
        let spots = (200..900).flat_map(|x| (745..895).map(move |y| (x, y)));
        spots.filter(|&s| at(picture, s)[2] > 180).count()
    };
    // Its bar is below the open photo and the strip, which have less room now.
    let (first, cloud) = ("right left left left", "click:169,726");
    let picture = desk.after(&format!("{first} enter ` {cloud}"));
    assert_eq!([60, 370, 675].map(|y| photo(&picture, y)), ["red"; 3]);
    assert!(near(at(&picture, (720, 726)), [0x24; 3]), "no console");
    let said = words(&picture);
    assert!(said > 200, "{said}");

    // It keeps up while it's open, and the keys still are for the photos.
    let before = words(&desk.after(&format!("` {cloud}")));
    let kept = words(&desk.after(&format!("` {cloud} {first}")));
    assert!(
        before > 100 && kept == before,
        "it came again: {before}, {kept}"
    );
    fs::remove_dir_all(desk.dir.join("library/closeups")).unwrap();
    let after = words(&desk.after(&format!("` {cloud} {first}")));
    assert!(after > before + 200, "{before}, {after}");

    let picture = desk.after(&format!("{first} enter ` `"));
    assert_eq!([370, 726, 800].map(|y| photo(&picture, y)), ["red"; 3]);
    let picture = desk.after(&format!("{first} enter ` click:1415,726"));
    assert_eq!(photo(&picture, 800), "red");
}

#[test]
fn hidden_photos_are_only_there_for_their_owner() {
    let desk = colorful("hidden");
    // Nothing says that there are any. It's the row below the albums and people.
    let row = |picture: &RgbaImage| (28..70).any(|x| at(picture, (x, 513))[0] > 150);
    let sidebar = desk.after(FIRST_CLOUD);
    assert!(!row(&sidebar));
    let hidden = "shift-h";
    let try_it = format!("{FIRST_CLOUD} unlock:yes {hidden}");
    assert_eq!(desk.colors(&try_it, PHOTOS), "red green blue");

    // Once the settings say so, there's a row. It asks who is there.
    // The library has one, too, so the cloud is further down.
    let cloud = "click:100,423";
    let offered = desk.after(&format!("cmd-, {} enter {cloud}", switch("hidden")));
    assert!(row(&offered));
    let open = "click:60,513";
    let no = format!("{cloud} {open}");
    assert_eq!(desk.colors(&no, PHOTOS), "red green blue");
    for way in [open, hidden] {
        let yes = format!("{cloud} unlock:yes {way}");
        assert_eq!(desk.colors(&yes, PHOTOS), "grey", "{way}");
    }
    // It isn't asked again right away, but the next time.
    let again = format!("{cloud} unlock:yes {open} unlock:no {ALL_ALBUMS} {open}");
    assert_eq!(desk.colors(&again, PHOTOS), "grey");
    assert_eq!(desk.colors(&no, PHOTOS), "red green blue");
    // Turning it off closes them at once.
    let off = format!("{cloud} unlock:yes {open} cmd-, {} enter", switch("hidden"));
    assert_eq!(desk.colors(&off, PHOTOS), "red green blue");
}

#[test]
fn a_photo_that_was_found_leads_to_its_album_and_library() {
    let desk = colorful("links");
    let found = "cmd-f g r e e n enter";
    assert_eq!(desk.colors(found, PHOTOS), "green");
    // The edge of the one that's selected is blue.
    let shows = |steps: &str, colors: &str, selected: usize| {
        let picture = desk.after(steps);
        let there = PHOTOS.map(|place| name(at(&picture, place)));
        let there: Vec<_> = there.into_iter().take_while(|c| *c != "nothing").collect();
        assert_eq!(there.join(" "), colors, "{steps}");
        let (x, y) = PHOTOS[selected];
        let [_, green, blue] = at(&picture, (x - 56, y));
        assert!(green > 90 && blue > 200, "{steps}");
    };
    // Below the photos, next to its name.
    let (library, album) = ("click:375,874", "click:437,874");
    shows(&format!("{found} right {library}"), "red green blue", 1);
    let trip = format!("{found} right {album}");
    shows(&trip, "green blue", 0);
    // On from there, and then all the way back to what was found.
    shows(&format!("{trip} {library}"), "red green blue", 1);
    let back = "escape escape";
    shows(&format!("{trip} {library} {back}"), "green blue", 0);
    shows(&format!("{trip} {library} {back} {back}"), "green", 0);
    // Anywhere else, it's forgotten.
    let elsewhere = format!("{trip} {FIRST_CLOUD} escape escape");
    assert_eq!(desk.colors(&elsewhere, PHOTOS), "red green blue");
    // The album doesn't lead to itself.
    shows(&format!("{trip} {album}"), "green blue", 0);

    // The same above a photo that's open, and on its card.
    shows(
        &format!("{found} right enter click:296,19"),
        "red green blue",
        1,
    );
    shows(
        &format!("{found} right enter click:364,19"),
        "green blue",
        0,
    );
    shows(&format!("{found} right i click:1218,724"), "green blue", 0);
}

#[test]
fn hidden_photos_leave_the_tray() {
    let desk = colorful("tray-hidden");
    let [red, green, blue] = PHOTOS;
    let click = |(x, y): (u32, u32)| format!("click:{x},{y}");
    let tray = [(325, 867), (380, 867), (435, 867)];
    let two = format!("{FIRST_CLOUD} {} q {} q", click(red), click(blue));
    assert_eq!(desk.colors(&two, tray), "red blue");
    // It isn't shown there any more, and comes back with the photo.
    let hidden = format!("{FIRST_CLOUD} {} h", click(red));
    assert_eq!(desk.colors(&hidden, tray), "blue");
    let again = format!("{FIRST_CLOUD} {} h cmd-z", click(green));
    assert_eq!(desk.colors(&again, tray), "blue");
    // One that's hidden can't be put there, also not while it's seen.
    desk.after(&format!("cmd-, {} enter", switch("hidden")));
    let open = "click:100,423 unlock:yes shift-h";
    assert_eq!(desk.colors(open, PHOTOS), "red grey");
    assert_eq!(desk.colors(&format!("{open} cmd-a q"), tray), "blue");
}

#[test]
fn a_video_opens_in_another_app_where_pica_has_no_player() {
    let video = |id: &str, name: &str, taken: &str| Photo {
        id: id.into(),
        name: name.into(),
        file: id.into(),
        taken: taken.into(),
        seconds: Some(3.0),
        ..Photo::default()
    };
    let google = pretend::Library {
        owner: "me".into(),
        photos: vec![
            video("film", "film.mp4", "2026-02-02T12:00:00"),
            // Another app would be this one itself.
            video("trap", "film.mp4.exe", "2026-02-01T12:00:00"),
        ],
        ..pretend::Library::default()
    };
    let stills = [("still film.png", BLUE, 960), ("still trap.png", RED, 960)];
    let mut desk = Desk::with_clouds("lent", &[("google", &google, &stills)]);
    desk.videos_elsewhere = true;
    let home = desk.dir.join("google");
    for id in ["film", "trap"] {
        let still = home.join(format!("still {id}"));
        fs::rename(still.with_extension("png"), still).unwrap();
        fs::write(home.join(id), format!("what the {id} has in it")).unwrap();
    }
    // What another app was given after some steps, and how often something was fetched.
    let opened = |steps: &str| {
        let (output, picture) = desk.run(steps);
        let told = String::from_utf8(output.stdout).unwrap();
        let files = told
            .lines()
            .filter_map(|line| line.strip_prefix("opened: "));
        let files: Vec<PathBuf> = files.map(PathBuf::from).collect();
        (files, image::open(picture).unwrap().to_rgba8())
    };
    let fetched = || {
        let library = Library::open(&desk.dir.join("library"), || {}).unwrap();
        let timings = library.reporter()(Since::Ever).unwrap().timings;
        timings.of(Measure::Download).count()
    };

    let newest = "right left left left enter";
    // The service's picture is there, with a button over it. Nothing is fetched yet.
    let (files, open) = opened(&format!("{CONNECT} {newest}"));
    assert!(files.is_empty() && fetched() == 0);
    let [r, _, b] = at(&open, (400, 700));
    assert!(b > 150 && r < 80, "{r} {b}");
    let button = (680..760).filter(|x| at(&open, (*x, 417)).iter().all(|c| *c > 200));
    assert!(button.count() > 5);
    // Nor does a slideshow fetch what it couldn't play. It shows the picture.
    let (files, show) = opened("cmd-0 cmd-enter e e e e space");
    assert!(files.is_empty() && fetched() == 0);
    let [r, _, b] = at(&show, (720, 450));
    assert!(r.abs_diff(b) > 70, "{r} {b}");

    for (play, times) in [("click:720,417", 1), ("space", 2)] {
        let (files, _) = opened(&format!("cmd-0 {newest} {play} wait:1"));
        assert_eq!(files.len(), 1, "{play}");
        assert!(files[0].is_absolute() && files[0].ends_with("film.mp4"));
        assert_eq!(fetched(), times);
    }
    // A program isn't started, whatever the service calls it.
    let (files, _) = opened("cmd-0 right right right enter space wait:1");
    assert_eq!((files, fetched()), (Vec::new(), 3));
    // Nothing of them stays once Pica has quit.
    assert!(!holds(&desk.dir.join("library"), "has in it"));
}

impl Desk {
    /// What's on the clipboard after some steps. That's only pretended, too.
    fn copied(&self, steps: &str) -> String {
        let (output, _) = self.run(steps);
        let told = String::from_utf8(output.stdout).unwrap();
        let copied = told.split_once("copied: ").map_or("", |copied| copied.1);
        let copied = copied.split("previews made: ").next().unwrap();
        copied.trim().to_owned()
    }
}

#[test]
fn a_link_for_oneself_shares_nothing() {
    let desk = colorful("own-links");
    let red = format!("{FIRST_CLOUD} click:277,135");
    let links = [
        desk.copied(&format!("{red} enter cmd-shift-l")),
        desk.copied(&format!("{red} shift-right cmd-shift-l")),
    ];
    let red_page = "https://example.com/amazon/red";
    assert_eq!(links[0], red_page);
    assert_eq!(
        links[1],
        format!("{red_page}\nhttps://example.com/amazon/green")
    );
    let amazon = pretend::Library::load(&desk.dir.join("amazon")).unwrap();
    assert!(amazon.links.is_empty());
}

/// Only Amazon has links for others, and it can't be connected elsewhere.
#[cfg(target_os = "macos")]
mod shared {
    use super::*;

    /// What each link shows, in the order they were made.
    fn shown(desk: &Desk) -> Vec<String> {
        let amazon = pretend::Library::load(&desk.dir.join("amazon")).unwrap();
        let links = amazon.links.into_values().map(|mut photos| {
            photos.sort();
            photos.join(" ")
        });
        links.collect()
    }

    #[test]
    fn a_photo_is_shared_once_that_is_confirmed() {
        let desk = colorful("share");
        let ask = format!("{FIRST_CLOUD} click:277,135 cmd-alt-l");
        assert_eq!(desk.copied(&format!("{ask} escape")), "");
        assert!(shown(&desk).is_empty(), "it was only asked about");
        let link = "https://example.com/share/link-1";
        assert_eq!(desk.copied(&format!("{ask} enter")), link);
        assert_eq!(shown(&desk), ["red"]);
        // It's the same link later.
        assert_eq!(desk.copied("click:277,135 cmd-alt-l enter"), link);
        assert_eq!(shown(&desk), ["red"]);
        // What's shared is a place of its own, for as long as something is.
        let shared = "click:60,223";
        assert_eq!(desk.colors(shared, PHOTOS), "red");
        desk.after("click:277,135 cmd-alt-shift-l");
        assert_eq!(shown(&desk), [""]);
        assert_eq!(desk.colors(shared, PHOTOS), "red green blue");
    }

    #[test]
    fn sharing_is_undone_like_anything_else() {
        let desk = colorful("unshare");
        let both = "click:277,135 shift-right";
        desk.after(&format!("{both} cmd-alt-l enter cmd-z"));
        assert_eq!(shown(&desk), [""]);
        // What was stopped stays that way, unless that's undone.
        desk.after(&format!("{both} cmd-alt-l enter cmd-z cmd-shift-z"));
        assert_eq!(shown(&desk), ["", "green red"]);
        desk.after(&format!("{both} cmd-alt-shift-l cmd-z"));
        assert_eq!(shown(&desk), ["", "green red"]);
    }
}
