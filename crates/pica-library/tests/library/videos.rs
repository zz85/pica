//! Videos between the photos, and the moving parts of Live Photos.

use super::{
    cloud::{Cloud, open_with, source},
    *,
};
use pica_cloud::pretend;
use pica_edit::{Edit, Pixels};
use pica_library::{
    Fault, Format, Journey, Part, Scope, Search, media,
    watch::{describe as say, film, live_photo, moving_photo, pad},
};

const IDENTIFIER: &str = "0A1B2C3D-1111-2222-3333-444455556666";

/// A video that's black at first, and then has this color.
fn video(path: &Path, seconds: f64, color: [u8; 3]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let paint = |at: f64| if at < 0.3 { [0; 3] } else { color };
    film(path, (640, 360), seconds, None, paint).unwrap();
}

/// A photo that moves a little before and after it's taken.
fn live(photo: &Path, grey: u8) -> PathBuf {
    let still = Pixels::from_fn(900, 600, |x, y| [grey + ((x * 31 + y * 17) % 9) as u8; 3]);
    fs::write(photo, live_photo(still, IDENTIFIER).unwrap()).unwrap();
    let clip = photo.with_extension("MOV");
    video(&clip, 1.0, [90, 10, 10]);
    let says = [("com.apple.quicktime.content.identifier", IDENTIFIER)];
    say(&clip, &says, false).unwrap();
    pad(&clip).unwrap();
    clip
}

/// How many of what's shown are videos.
fn count(view: &View) -> usize {
    let photos = view.photos.iter();
    photos.filter(|p| view.videos.contains_key(p)).count()
}

#[test]
fn videos_are_shown_with_the_photos() {
    let temp = Temp::new("films");
    let (trip, out) = (temp.folder("trip"), temp.folder("out"));
    picture(&trip.join("2026-04-01_10-00-00.jpg"), 60, 1);
    video(&trip.join("2026-04-01_10-00-02.mp4"), 2.5, [200, 40, 40]);
    video(&trip.join("2026-04-01_10-00-04.mov"), 1.5, [40, 40, 200]);
    picture(&trip.join("2026-04-01_10-00-06.jpg"), 60, 2);
    pad(&trip.join("2026-04-01_10-00-02.mp4")).unwrap();
    pad(&trip.join("2026-04-01_10-00-04.mov")).unwrap();
    fs::write(trip.join("broken.mov"), vec![7; 50_000]).unwrap();
    let originals = snapshot(&trip);

    let library = open(&temp.folder("library"));
    library.look_at(&trip);
    let status = settled(&library, "videos", |view, status| {
        view.photos.len() == 4 && status.sources.first().is_some_and(|s| s.photos == 4)
    });
    let source = &status.sources[0];
    assert_eq!((source.contents.videos, status.problems), (2, 1));
    let view = library.view();
    let [last, blue, red, _] = view.photos[..].try_into().unwrap();
    assert_eq!(view.videos.len(), 2);
    assert!((library.video(red).unwrap() - 2.5).abs() < 0.05);
    assert!((library.video(blue).unwrap() - 1.5).abs() < 0.05);
    assert_eq!(library.video(last), None);
    let said = library.describe(red).unwrap();
    assert_eq!((said.details.width, said.details.height), (640, 360));
    assert!((view.shapes[2] - 16.0 / 9.0).abs() < 0.01);

    // Its thumbnail isn't the black picture that it begins with.
    library.sharpen(&[red]);
    wait("a thumbnail", || library.thumbs().has(red).then_some(()));
    let thumb = media::open_thumb(&library.thumbs().read(red).unwrap()).unwrap();
    let [r, g, b] = thumb.at(thumb.width / 2, thumb.height / 2);
    assert!(r > 150 && g < 90 && b < 90, "{r} {g} {b}");

    library.show_only(Some(source.id), Part::Videos, Show::Photos);
    settled(&library, "only videos", |view, _| {
        *view.photos == [blue, red]
    });
    for words in ["videos", "video 2026", "movies april"] {
        let found = library.name_finder()(Some(source.id), words).unwrap();
        assert_eq!(found.photos, [blue, red], "{words}");
    }

    // They can be played, but not be edited.
    let clip = library.projector()(blue, &Journey::default()).unwrap();
    assert_eq!((clip.size, clip.has_sound), ((640, 360), false));
    assert!((clip.seconds - 1.5).abs() < 0.05);
    assert!(library.projector()(last, &Journey::default()).is_err());
    let mut edit = Edit::default();
    edit.frame.mirror();
    library.set_edits(vec![(red, edit.clone()), (last, edit)]);
    assert!(library.edit(red).is_none() && library.edit(last).is_some());

    // And what others get is the video itself.
    let recipe = Recipe {
        format: Format::Jpeg,
        longest: Some(100),
        ..Recipe::default()
    };
    library.export(vec![red], &out, recipe);
    let copy = out.join("2026-04-01_10-00-02.mp4");
    wait("the copy", || copy.exists().then_some(()));
    let original = fs::read(trip.join("2026-04-01_10-00-02.mp4")).unwrap();
    assert!(fs::read(&copy).unwrap() == original);
    assert_eq!(snapshot(&trip), originals);

    // The same one again is still one video, and could go.
    fs::rename(copy, trip.join("copy.mp4")).unwrap();
    let scope = Scope {
        source: Some(source.id),
        ..Scope::default()
    };
    wait("an extra copy", || {
        let found = library.reviewer()(&scope, Search::SameTime(0)).unwrap();
        let extra = &found.faulty[Fault::Copied as usize];
        let size = original.len() as u64;
        (extra.photos == [red] && extra.could_go == [(red, size)]).then_some(())
    });
    assert_eq!(library.view().photos.len(), 2);
}

#[test]
fn live_photos_are_one_photo_and_stay_together() {
    let temp = Temp::new("live");
    let trip = temp.folder("trip");
    let photo = trip.join("IMG_1.jpg");
    let clip = live(&photo, 90);
    // This one only happens to have the same name.
    picture(&trip.join("IMG_2.jpg"), 60, 2);
    video(&trip.join("IMG_2.mov"), 1.0, [10, 90, 10]);
    pad(&trip.join("IMG_2.mov")).unwrap();
    let originals = snapshot(&trip);

    let library = open(&temp.folder("library"));
    library.look_at(&trip);
    settled(&library, "the photos", |view, _| view.photos.len() == 3);
    let mut all = names(&library);
    all.sort();
    assert_eq!(all, ["IMG_1.jpg", "IMG_2.jpg", "IMG_2.mov"]);
    let source = library.view().source;

    // What moves goes to the Trash with the photo, and comes back with it.
    reject(&library, "IMG_1.jpg");
    let rejects = library.rejects()(source).unwrap();
    assert_eq!(numbers(&rejects), [1, 2, 0, 0]);
    let trashed = InTrash(library.trasher()(rejects));
    assert_eq!(trashed.0.len(), 2);
    assert!(!photo.exists() && !clip.exists());
    settled(&library, "a shorter list", |view, _| view.photos.len() == 2);
    assert_eq!(library.restorer()(&trashed.0), 2);
    settled(&library, "the photo again", |view, _| {
        view.photos.len() == 3
    });
    assert_eq!(snapshot(&trip), originals);

    // Without the photo, it's a video like any other, until the photo is back.
    let away = temp.0.join("away.jpg");
    fs::rename(&photo, &away).unwrap();
    settled(&library, "what's left of it", |view, _| {
        view.photos.len() == 3 && count(view) == 2
    });
    assert!(names(&library).contains(&"IMG_1.MOV".to_owned()));
    fs::rename(&away, &photo).unwrap();
    settled(&library, "one photo", |view, _| {
        view.photos.len() == 3 && count(view) == 1
    });
    assert!(!names(&library).contains(&"IMG_1.MOV".to_owned()));
}

#[test]
fn live_photos_move() {
    let temp = Temp::new("moving");
    let trip = temp.folder("trip");
    live(&trip.join("2026-04-01_10-00-00.jpg"), 90);
    picture(&trip.join("2026-04-02_10-00-00.jpg"), 60, 2);
    // Its movie is in the same file.
    let movie = temp.0.join("movie.mp4");
    video(&movie, 2.0, [10, 90, 10]);
    let still = Pixels::from_fn(900, 600, |x, y| [70 + ((x * 31 + y * 17) % 9) as u8; 3]);
    let pixel = trip.join("2026-04-03_10-00-00.jpg");
    fs::write(pixel, moving_photo(still, &movie).unwrap()).unwrap();
    let originals = snapshot(&trip);
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    amazon.library.owner = "me".into();
    let clip = Some("far clip".into());
    let about = pretend::Photo {
        clip: clip.clone(),
        name: "far.jpg".into(),
        ..Default::default()
    };
    let file = amazon.add("far", 4, about).file.clone();
    picture(&amazon.home.join(file), 120, 4);
    video(&amazon.home.join("far clip.mp4"), 3.0, [10, 10, 90]);
    fs::rename(
        amazon.home.join("far clip.mp4"),
        amazon.home.join("far clip"),
    )
    .unwrap();
    amazon.save();

    let dir = temp.folder("library");
    let library = open_with(&[&amazon], &dir);
    library.look_at(&trip);
    settled(&library, "the photos", |view, _| view.photos.len() == 3);
    let photos = library.view().photos.clone();
    library.connect("amazon");
    settled(&library, "the cloud", |view, _| view.photos.len() == 1);
    let far = library.view().photos[0];
    let [pixel, plain, pair] = photos[..].try_into().unwrap();
    let moves = library.mover();
    assert_eq!(
        [pixel, plain, pair, far].map(&moves),
        [true, false, true, true]
    );
    assert!(photos.iter().all(|&photo| library.video(photo).is_none()));

    let play = library.projector();
    let on_the_way = || fs::read_dir(dir.join("on the way")).map_or(0, |all| all.count());
    let long = |photo| {
        let clip = play(photo, &Journey::default()).unwrap();
        assert_eq!(clip.size, (640, 360));
        (clip.seconds.round(), on_the_way())
    };
    // What's next to the photo is played there. The others are only here for that.
    assert_eq!(long(pair), (1.0, 0));
    assert_eq!(long(pixel), (2.0, 1));
    assert_eq!(on_the_way(), 0);
    amazon.service.log();
    assert_eq!(long(far), (3.0, 1));
    assert_eq!(long(far), (3.0, 1));
    let mut clips = amazon.service.log();
    clips.retain(|line| line.starts_with("clip"));
    assert_eq!(clips, ["clip far"]);
    let error = play(plain, &Journey::default()).err().unwrap();
    assert_eq!(error.to_string(), "this photo doesn't move");
    assert_eq!(snapshot(&trip), originals);
}

#[test]
fn videos_in_the_cloud_are_fetched_to_be_watched() {
    let temp = Temp::new("cloud-films");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    amazon.library.owner = "me".into();
    for (day, id) in ["photo", "red", "blue", "secret"].into_iter().enumerate() {
        let about = pretend::Photo {
            name: format!("{id}.{}", if day == 0 { "jpg" } else { "mp4" }),
            seconds: (day > 0).then_some(day as f64),
            hidden: id == "secret",
            ..Default::default()
        };
        let file = amazon.add(id, day as u32 + 1, about).file.clone();
        let (path, still) = (amazon.home.join(&file), format!("still {}", file.display()));
        picture(
            &amazon.home.join(still),
            40 * day as u8 + 40,
            day as u32 + 1,
        );
        match day {
            0 => picture(&path, 200, 9),
            _ => {
                let movie = path.with_extension("mp4");
                video(&movie, day as f64, [40 * day as u8, 0, 0]);
                fs::rename(movie, path).unwrap();
            }
        }
    }
    amazon.library.slow = 1000;
    amazon.save();
    let dir = temp.folder("library");
    let library = open_with(&[&amazon], &dir);
    library.connect("amazon");
    let status = settled(&library, "the list", |view, status| {
        view.photos.len() == 3 && source(status, "amazon").contents.videos == 2
    });
    let [blue, red, photo] = library.view().photos[..].try_into().unwrap();
    assert_eq!(
        (library.video(red), library.video(blue)),
        (Some(1.0), Some(2.0))
    );
    assert_eq!(library.video(photo), None);
    // What's shown of it until then is the picture that the service has.
    library.sharpen(&[red]);
    wait("a preview", || library.thumbs().has(red).then_some(()));
    assert!(is_grey(&library, red, 80));
    let opened = library.opener()(red, Some(1000)).unwrap();
    assert_eq!((opened.pixels.width, opened.pixels.height), (900, 600));

    let play = library.projector();
    let on_the_way = || fs::read_dir(dir.join("on the way")).map_or(0, |all| all.count());
    let downloads = || {
        let log = amazon.service.log();
        log.iter()
            .filter(|line| line.starts_with("download"))
            .count()
    };
    downloads();
    let journey = Journey::default();
    assert_eq!(journey.progress(), None);
    std::thread::scope(|scope| {
        let clip = scope.spawn(|| play(red, &journey).unwrap());
        let part = wait("half of it", || {
            journey.progress().filter(|(there, _)| *there > 0)
        });
        assert!(part.0 < part.1, "{part:?}");
        let clip = clip.join().unwrap();
        assert!((clip.seconds - 1.0).abs() < 0.05);
    });
    let (there, whole) = journey.progress().unwrap();
    assert!(there == whole && whole == fs::metadata(amazon.original("red")).unwrap().len());
    // It's still there if they come back soon.
    play(red, &Journey::default()).unwrap();
    assert_eq!((downloads(), on_the_way()), (1, 1));

    // Nobody waits for the next one any more, so it doesn't come.
    let given_up = Journey::default();
    std::thread::scope(|scope| {
        let clip = scope.spawn(|| play(blue, &given_up));
        wait("a part of it", || {
            given_up.progress().filter(|(there, _)| *there > 0)
        });
        given_up.end();
        assert!(clip.join().unwrap().is_err());
    });
    assert_eq!(on_the_way(), 1);
    assert_eq!(library.status().error, None);

    // What's hidden is gone as soon as nobody watches it, and so is what becomes that.
    let id = source(&status, "amazon").id;
    library.show_only(Some(id), Part::Hidden, Show::Photos);
    settled(&library, "what's hidden", |view, _| view.photos.len() == 1);
    let secret = play(library.view().photos[0], &Journey::default()).unwrap();
    assert_eq!(on_the_way(), 2);
    drop(secret);
    assert_eq!(on_the_way(), 1);
    amazon.library.photos[1].hidden = true;
    amazon.save();
    library.connect("amazon");
    wait("it to be forgotten", || (on_the_way() == 0).then_some(()));
}

/// On a Mac, such a video isn't listed, as there's next to nothing that macOS doesn't know.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_video_in_an_unknown_format_is_listed() {
    let temp = Temp::new("unknown");
    let trip = temp.folder("trip");
    let path = trip.join("2026-04-01_10-00-02.mp4");
    video(&path, 1.5, [200, 40, 40]);
    pica_library::watch::disguise(&path).unwrap();
    pad(&path).unwrap();
    let library = open(&temp.folder("library"));
    library.look_at(&trip);
    let status = settled(&library, "the video", |view, _| view.photos.len() == 1);
    assert_eq!((status.sources[0].contents.videos, status.problems), (1, 0));
    let photo = library.view().photos[0];
    let seconds = library.view().videos[&photo];
    assert!((1.4..1.6).contains(&(seconds as f64)), "{seconds}");
    // It's as large as it would be, and says why it can't be played.
    let opened = media::open(&path, 320).unwrap();
    assert_eq!((opened.pixels.width, opened.pixels.height), (320, 180));
    assert_eq!(opened.full, (640, 360));
    let error = library.projector()(photo, &Journey::default())
        .err()
        .unwrap();
    let why = error.downcast_ref::<media::Unknown>().unwrap();
    assert!(why.to_string().contains("format"), "{why}");
    assert!(error.to_string().contains("can't be played"), "{error}");
}
