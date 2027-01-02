//! Videos of slideshows, from the question to what's in the file.

use super::*;
use pica_library::watch::{Watch, listen, tone};

/// Choices in the question: no effect, two seconds for each, and the shape and size.
const CUT: &str = "click:880,373";
const QUICK: &str = "click:610,433";
const SQUARE: &str = "click:675,465";
const LARGE: &str = "click:669,497";
/// Asks for music, while there is none.
const MUSIC: &str = "click:682,529";
/// Twenty seconds for each.
const SLOW: &str = "click:827,433";

impl Desk {
    /// A folder for videos, and the step that chooses it.
    fn studio(&self) -> (PathBuf, String) {
        let out = self.dir.join("out");
        fs::create_dir_all(&out).unwrap();
        let step = format!("folder:{}", out.display());
        (out, step)
    }
}

fn names(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    let name = |file: std::io::Result<fs::DirEntry>| file.unwrap().file_name();
    let mut names: Vec<String> = files
        .map(|file| name(file).to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The shades of grey of the photos in a square video, how many pictures there are of
/// each, and how many there are in all.
fn seen(path: &Path) -> (Vec<(u8, usize)>, usize) {
    let mut watch = Watch::open(path).unwrap();
    let (mut shades, mut count) = (Vec::<(u8, usize)>::new(), 0);
    while let Some((_, picture)) = watch.picture().unwrap() {
        count += 1;
        assert_eq!((picture.width, picture.height), (1080, 1080));
        // They're three units wide and two high, with black above and below.
        let [grey, ..] = picture.at(800, 700);
        assert_eq!([picture.at(800, 90), picture.at(800, 990)], [[0; 3]; 2]);
        let shade = (grey + 15) / 30 * 30;
        if grey.abs_diff(shade) > 3 || !near(picture.at(200, 300), [20, 40, 160]) {
            // It comes or goes.
            continue;
        }
        match shades.last_mut() {
            Some((last, count)) if *last == shade => *count += 1,
            _ => shades.push((shade, 1)),
        }
    }
    (shades, count)
}

#[test]
fn slideshows_are_saved_as_videos() {
    let desk = Desk::new("movie");
    let (out, folder) = desk.studio();
    // The two newest, the older one first.
    let two = "right left left left shift-right";
    let saved = desk.after(&format!(
        "{two} cmd-shift-enter {CUT} {QUICK} {SQUARE} {folder} enter"
    ));
    assert_eq!(names(&out), ["photos.mp4"]);
    let (shades, count) = seen(&out.join("photos.mp4"));
    assert_eq!(count, 4 * 60 + 36);
    let [(90, first), (60, second)] = shades[..] else {
        panic!("{shades:?}");
    };
    // The first comes out of the dark.
    assert!((70..=120).contains(&first) && (118..=126).contains(&second));
    // The app says where it is.
    assert!(has_words(&saved, 14, 753, 100, 16));

    // Of a slideshow that's on, it's everything that plays there. That's how it was
    // chosen before, and nothing is replaced.
    assert_eq!(desk.plays("cmd-enter space v escape"), 150);
    desk.after(&format!("cmd-enter space right v {folder} enter"));
    assert_eq!(names(&out), ["photos 2.mp4", "photos.mp4"]);
    let (shades, count) = seen(&out.join("photos 2.mp4"));
    let order: Vec<u8> = shades.iter().map(|shade| shade.0).collect();
    assert_eq!((order, count), (vec![150, 120, 90, 60], 8 * 60 + 36));

    // An event is opened for that, and gives the video its name. If no folder has most of
    // it, that's when it was.
    let photos = desk.dir.join("photos");
    fs::create_dir(photos.join("more")).unwrap();
    for name in ["2026-03-01_10-00-00_000.jpg", "2026-03-02_10-00-00_000.jpg"] {
        fs::rename(photos.join(name), photos.join("more").join(name)).unwrap();
    }
    desk.after(&format!("v v cmd-shift-enter {folder} enter"));
    let event = "1–4 March 2026.mp4";
    assert_eq!(names(&out), [event, "photos 2.mp4", "photos.mp4"]);
    assert_eq!(seen(&out.join(event)).1, 8 * 60 + 36);
}

#[test]
fn slideshows_and_their_videos_have_music() {
    let desk = Desk::new("movie-music");
    let (out, folder) = desk.studio();
    let songs = desk.dir.join("songs");
    fs::create_dir(&songs).unwrap();
    tone(&songs.join("song.wav"), 440, 1.0, 44_100).unwrap();
    fs::write(songs.join("words.txt"), "la la la").unwrap();
    let loudest = |name: &str| {
        let samples = listen(&out.join(name));
        samples.map(|samples| samples.iter().fold(0.0, |most: f32, s| most.max(*s)))
    };
    let some = format!("folder:{} {MUSIC}", songs.display());
    desk.after(&format!(
        "cmd-shift-enter {CUT} {QUICK} {SQUARE} {some} {folder} enter"
    ));
    assert!((0.4..0.6).contains(&loudest("photos.mp4").unwrap()));
    assert_eq!(seen(&out.join("photos.mp4")).1, 8 * 60 + 36);
    // A slideshow can do without, and then its video does, too.
    desk.after(&format!("cmd-enter space m v {folder} enter"));
    let error = format!("{:#}", loudest("photos 2.mp4").unwrap_err());
    assert!(error.contains("no sound"), "{error}");
    // The songs are still known. What isn't music doesn't replace them.
    let words = format!("folder:{}", songs.join("words.txt").display());
    desk.after(&format!(
        "cmd-enter space m {words} shift-m v {folder} enter"
    ));
    assert!((0.4..0.6).contains(&loudest("photos 3.mp4").unwrap()));
}

#[test]
fn a_video_can_be_stopped_and_leaves_nothing() {
    let desk = Desk::new("movie-stop");
    let (out, folder) = desk.studio();
    let start = format!("cmd-shift-enter {SLOW} {LARGE} {folder} enter");
    desk.after(&format!("{start} cmd-shift-enter enter"));
    assert_eq!(names(&out), [""; 0]);
    // Quitting asks first, and then there's no window to take a picture of.
    fs::remove_file(desk.dir.join("window.png")).unwrap();
    let (_, picture) = desk.run(&format!("cmd-shift-enter {folder} enter cmd-q enter"));
    assert_eq!((names(&out), picture.exists()), (Vec::new(), false));
    // It goes on if that isn't what they want.
    let short = "click:610,433 click:616,481";
    desk.after(&format!(
        "cmd-shift-enter {short} {folder} enter cmd-q escape cmd-shift-enter escape"
    ));
    assert_eq!(names(&out), ["photos.mp4"]);
}
