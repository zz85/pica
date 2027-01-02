//! Videos between the photos: watching them, and everything around that.

use super::*;
use pica_cloud::pretend;
use pica_edit::Pixels;
use pica_library::watch::{Watch, describe, film, listen, live_photo, pad, tone};

/// Opens the newest photo.
const FIRST: &str = "right left left left left enter";
/// How long the video is, in seconds.
const LONG: f64 = 6.0;
/// Before its end, for sure. Where the processor draws, every key takes a while.
const NEARLY: f64 = LONG - 0.5;
/// What takes a while takes this many times as long where there may be no graphics card.
const LEISURE: f64 = if cfg!(target_os = "macos") { 1.0 } else { 2.5 };
/// What both parts of a Live Photo say.
const IDENTIFIER: &str = "0A1B2C3D-1111-2222-3333-444455556666";

impl Desk {
    /// One more, which is a video. It's red, and the more the later it is.
    fn with_video(name: &str) -> Self {
        let desk = Self::new(name);
        let (path, song) = (
            desk.dir.join("photos/2026-03-05_10-00-00_000.mp4"),
            desk.dir.join("song.wav"),
        );
        tone(&song, 440, LONG, 44_100).unwrap();
        let paint = |at: f64| [(40.0 + at * 30.0) as u8, 20, 20];
        film(&path, (960, 540), LONG, Some(&song), paint).unwrap();
        pad(&path).unwrap();
        desk
    }

    /// One more, which is a Live Photo. It's grey, and red while it moves.
    fn with_live_photo(name: &str) -> Self {
        let desk = Self::new(name);
        let photo = desk.dir.join("photos/2026-03-05_10-00-00_000.jpg");
        let still = Pixels::from_fn(1200, 800, |x, y| [100 + ((x * 31 + y * 17) % 9) as u8; 3]);
        fs::write(&photo, live_photo(still, IDENTIFIER).unwrap()).unwrap();
        let clip = photo.with_extension("MOV");
        film(&clip, (960, 640), 2.5 * LEISURE, None, |_| [130, 20, 20]).unwrap();
        let says = [("com.apple.quicktime.content.identifier", IDENTIFIER)];
        describe(&clip, &says, false).unwrap();
        desk
    }
}

/// How far the video is that's seen, in seconds.
fn moment(picture: &RgbaImage) -> f64 {
    let [r, g, b] = at(picture, (720, 300));
    assert!(g < 60 && b < 60 && r > g, "{r} {g} {b}");
    (r as f64 - 40.0) / 30.0
}

#[test]
fn a_video_plays_in_place_of_its_picture() {
    let desk = Desk::with_video("video");
    let still = desk.after(FIRST);
    assert!((moment(&still) - 1.0).abs() < 0.3, "{}", moment(&still));
    // The button that starts it.
    let button = at(&still, (720, 435));
    assert!(button.iter().all(|c| *c > 200), "{button:?}");

    let paused = moment(&desk.after(&format!("{FIRST} space wait:2.5 space")));
    assert!((2.0..NEARLY).contains(&paused), "{paused}");

    // With the other photos in between, it's the same still again, and the same button.
    let back = desk.after(&format!("{FIRST} space wait:2.5 right left"));
    assert!((moment(&back) - moment(&still)).abs() < 0.1);
    assert_eq!(at(&back, (720, 435)), button);
}

#[test]
fn a_video_goes_to_any_moment() {
    let desk = Desk::with_video("moments");
    // Its slider.
    let (left, right, y) = (549.0, 864.0, 791);
    let place = |at: f64| (left + (right - left) * at / LONG).round();
    let paused = format!("{FIRST} space wait:1 space");
    for to in [4.5, 0.5] {
        let drag = format!("{paused} drag:{},{y}>{},{y}", place(2.0), place(to));
        let shown = desk.after(&drag);
        assert!((moment(&shown) - to).abs() < 0.2, "{} {to}", moment(&shown));
        // The line is filled up to there.
        let line = |at: f64| is_filled(&shown, (place(at) as u32, y));
        assert!(line(to - 0.3) && !line(to + 0.3));
    }
    let back = moment(&desk.after(&format!("{paused} alt-left")));
    assert!(back < 0.1, "{back}");
    let on = moment(&desk.after(&format!("{paused} alt-left alt-right")));
    assert!((on - 5.0).abs() < 0.1, "{on}");
    // At its end it stays, until it's played again.
    let end = moment(&desk.after(&format!("{FIRST} space alt-right wait:2")));
    assert!(end > 5.8, "{end}");
    let again = format!("{FIRST} space alt-right wait:2 space wait:1.5 space");
    let again = moment(&desk.after(&again));
    assert!((1.0..NEARLY).contains(&again), "{again}");
}

/// Whether the line of a slider is filled at a place.
fn is_filled(picture: &RgbaImage, place: (u32, u32)) -> bool {
    let [r, _, b] = at(picture, place);
    b > 150 && r < 60
}

#[test]
fn videos_are_marked_but_not_edited() {
    let desk = Desk::with_video("plain");
    // The panel stays closed, and the keys for editing do nothing.
    let plain = desk.after(FIRST);
    let tried = desk.after(&format!("{FIRST} e ] wait:4"));
    for place in [(1400, 300), (1300, 600), (720, 300)] {
        let (tried, plain) = (at(&tried, place), at(&plain, place));
        // A sharper picture of it may have come since.
        let same = tried.iter().zip(plain).all(|(a, b)| a.abs_diff(b) <= 2);
        assert!(same, "{tried:?} {plain:?}");
    }
    desk.after(&format!("{FIRST} 2"));
    desk.after(&format!("{FIRST} p"));
    let library = desk.remembers(5);
    let photos = library.view().photos.clone();
    let video = photos.iter().find(|&&photo| library.video(photo).is_some());
    let mark = library.marks().get(*video.unwrap());
    assert_eq!((mark.stars(), mark.flag()), (2, Flag::Pick));
    assert!(photos.iter().all(|&photo| library.edit(photo).is_none()));

    // Sound is off once the button is, and stays off for the next one.
    let sound = (920, 790);
    let paused = format!("{FIRST} space wait:1 space");
    let on = at(&desk.after(&paused), sound);
    let off = at(&desk.after(&format!("{paused} m")), sound);
    assert!(on[2] > 200 && off[2] < 80, "{on:?} {off:?}");
    let later = desk.after(&format!("{paused} m right left space wait:1 space"));
    assert_eq!(at(&later, sound), off);
}

#[test]
fn the_sidebar_shows_only_videos() {
    let desk = Desk::with_video("only");
    let (first, second) = ((277, 100), (394, 135));
    let all = desk.after("click:100,468 click:100,422");
    assert!(at(&all, second)[0] > 30);
    let videos = desk.after("click:100,468");
    let [r, g, b] = at(&videos, first);
    assert!(r > 50 && g < 45 && b < 45, "{r} {g} {b}");
    assert_eq!(at(&videos, second), [0x1a; 3]);
}

#[test]
fn a_video_in_the_cloud_comes_when_it_is_played() {
    let video = pretend::Photo {
        id: "film".into(),
        name: "film.mp4".into(),
        file: "film.mp4".into(),
        taken: "2026-02-01T12:00:00".into(),
        seconds: Some(3.0 * LEISURE),
        ..Default::default()
    };
    let amazon = pretend::Library {
        owner: "me".into(),
        slow: (3000.0 * LEISURE) as u64,
        photos: vec![video],
        ..Default::default()
    };
    let blue = [20, 20, 200];
    let desk = Desk::with_clouds(
        "cloud-video",
        &[("amazon", &amazon, &[("still film.mp4.png", blue, 960)])],
    );
    let home = desk.dir.join("amazon");
    fs::rename(home.join("still film.mp4.png"), home.join("still film.mp4")).unwrap();
    let red = |_| [200, 30, 30];
    film(&home.join("film.mp4"), (960, 540), 3.0 * LEISURE, None, red).unwrap();

    // The service's picture is there at once, and a line tells how far the video is.
    let open = "click:100,199 right enter";
    let line = |part: f64| (536 + (350.0 * part) as u32, 792);
    let partly = desk.after(&format!("{open} space wait:1 now:"));
    assert!(at(&partly, (720, 300))[2] > 150);
    assert!(is_filled(&partly, line(0.05)) && !is_filled(&partly, line(0.95)));
    // Then it plays.
    let played = 4.5 * LEISURE;
    let playing = desk.after(&format!("cmd-0 right enter space wait:{played} space"));
    let [r, g, b] = at(&playing, (720, 300));
    assert!(r > 150 && g < 80 && b < 80, "{r} {g} {b}");
    assert!(!desk.dir.join("library/on the way").exists());
}

/// Whether it's the color that Live Photos have here while they move.
fn is_red(picture: &RgbaImage, place: (u32, u32)) -> bool {
    let [r, g, b] = at(picture, place);
    r > 110 && g < 45 && b < 45
}

#[test]
fn a_live_photo_moves_once() {
    let desk = Desk::with_live_photo("live");
    let (middle, mark) = ((720, 435), (50, 87));
    let still = desk.after(FIRST);
    let plays = desk.after(&format!("{FIRST} l wait:1 now:"));
    assert!(!is_red(&still, middle) && is_red(&plays, middle));
    // The mark is there as long as the photo is, and a click does the same.
    let clicked = desk.after(&format!("{FIRST} click:{},{} wait:1 now:", mark.0, mark.1));
    assert!(is_red(&clicked, middle));
    // At its end, or with another press, it's a photo again.
    for steps in [&format!("l wait:{}", 4.0 * LEISURE), "l wait:1 l"] {
        let after = desk.after(&format!("{FIRST} {steps}"));
        assert_eq!(at(&after, middle), at(&still, middle), "{steps}");
    }

    // It takes the place of the photo, with what was done to that.
    let turned = desk.after(&format!("{FIRST} ] l wait:1 now:"));
    assert!(is_red(&turned, middle) && at(&turned, (350, 435)) == [0x1a; 3]);
    let edited = format!("{FIRST} l wait:1 now:");
    let [dark, ..] = at(&plays, middle);
    desk.after(&format!(
        "{FIRST} [ e click:{},{}",
        EXPOSURE.0 + 40,
        EXPOSURE.1
    ));
    let bright = at(&desk.after(&edited), middle);
    assert!(bright[0] > dark + 15, "{bright:?} {dark}");

    // The others have no such mark, and nothing to play.
    let other = desk.after(&format!("{FIRST} right l wait:1 now:"));
    assert!(!is_red(&other, middle));
}

#[test]
fn a_live_photo_in_the_cloud_moves_too() {
    let photo = pretend::Photo {
        id: "live".into(),
        name: "live.jpg".into(),
        file: "live.jpg".into(),
        taken: "2026-02-01T12:00:00".into(),
        clip: Some("live.mov".into()),
        ..Default::default()
    };
    let google = pretend::Library {
        owner: "me".into(),
        slow: (1500.0 * LEISURE) as u64,
        photos: vec![photo],
        ..Default::default()
    };
    let pictures = [("live.jpg", [90; 3], 1200)];
    let desk = Desk::with_clouds("cloud-live", &[("google", &google, &pictures)]);
    let clip = desk.dir.join("google/live.mov");
    film(&clip, (960, 640), 3.0 * LEISURE, None, |_| [130, 20, 20]).unwrap();
    let middle = (720, 435);
    let open = "click:100,199 right enter";
    let coming = desk.after(&format!("{open} l wait:0.5 now:"));
    assert!(at(&coming, middle).iter().all(|c| c.abs_diff(90) < 4));
    let played = 2.5 * LEISURE;
    let plays = desk.after(&format!("cmd-0 right enter l wait:{played} now:"));
    assert!(is_red(&plays, middle));
    assert!(!desk.dir.join("library/on the way").exists());
}

#[test]
fn a_slideshow_plays_its_videos() {
    let desk = Desk::with_video("video-show");
    let show = "right left left left left cmd-enter";
    let soon = moment(&desk.after(&format!("{show} wait:0.5")));
    let later = moment(&desk.after(&format!("{show} wait:3")));
    // The slideshow waits for a frame that takes long, and the video doesn't.
    let most = 3.5 * LEISURE;
    assert!((1.5..most).contains(&(later - soon)), "{soon} {later}");
    // It has a pause together with the slideshow.
    let paused = moment(&desk.after(&format!("{show} wait:1 space wait:3")));
    assert!((0.5..most).contains(&paused), "{paused}");
    // A bit more than six seconds later, the next photo is up.
    let next = desk.after(&format!("{show} wait:7.5"));
    assert!(near(at(&next, (300, 200)), [20, 40, 160]));
}

#[test]
fn a_saved_slideshow_has_its_videos_and_their_sound() {
    let desk = Desk::with_video("video-saved");
    let out = desk.dir.join("out");
    fs::create_dir_all(&out).unwrap();
    // A photo, two seconds of it, and then the video.
    desk.after(&format!(
        "right left left left left shift-right cmd-shift-enter click:Cut click:2_s \
         folder:{} enter",
        out.display()
    ));
    let path = out.join("photos.mp4");
    let mut watch = Watch::open(&path).unwrap();
    let mut pictures = Vec::new();
    while let Some((_, picture)) = watch.picture().unwrap() {
        pictures.push(picture.at(960, 300));
    }
    assert_eq!(pictures.len(), 2 * 60 + 6 * 60 + 36);
    let [grey, other, _] = pictures[60];
    assert!(grey.abs_diff(other) < 4, "{:?}", pictures[60]);
    let red = |at: f64| pictures[((2.0 + at) * 60.0) as usize][0] as f64;
    // By how much it changes in a second, as it was filmed.
    let more = (red(5.0) - red(1.0)) / 4.0;
    assert!((25.0..40.0).contains(&more), "{more}");
    let samples = listen(&path).unwrap();
    let loud = |at: usize| {
        samples[at * 96_000..][..9600]
            .iter()
            .fold(0f32, |a, b| a.max(*b))
    };
    assert!(loud(1) < 0.02 && loud(4) > 0.4, "{} {}", loud(1), loud(4));
}

/// That's how it is for most videos of iPhones while Windows has no extension for them, or Linux no plugin.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_video_in_an_unknown_format_opens_in_another_app() {
    let desk = Desk::with_video("unknown");
    let path = desk.dir.join("photos/2026-03-05_10-00-00_000.mp4");
    pica_library::watch::disguise(&path).unwrap();
    let (output, picture) = desk.run(&format!("{FIRST} space"));
    let told = String::from_utf8(output.stdout).unwrap();
    let opened = told
        .lines()
        .find_map(|line| line.strip_prefix("opened: "))
        .unwrap();
    assert!(opened.ends_with("2026-03-05_10-00-00_000.mp4"), "{opened}");
    // There's nothing to see of it but the button.
    let picture = image::open(picture).unwrap().to_rgba8();
    let [nothing, button] = [(720, 300), (720, 435)].map(|place| at(&picture, place));
    assert!(nothing.iter().all(|c| *c < 60), "{nothing:?}");
    assert!(button.iter().all(|c| *c > 200), "{button:?}");
}
