//! Uses the app like a person would, looks at pictures of its window, and then
//! at what the library remembers.
//!
//!   cargo test --release -p pica --features shot --test window

mod albums;
mod around;
#[cfg(any(target_os = "macos", windows))]
mod clouds;
mod collage;
mod export;
mod faces;
mod homes;
mod map;
#[cfg(any(target_os = "macos", windows))]
mod movie;
mod play;
mod sight;
#[cfg(any(target_os = "macos", windows))]
mod sign_in;
#[cfg(target_os = "macos")]
mod suggest;
mod timeline;
mod tray;
#[cfg(target_os = "macos")]
mod update;
mod upscale;
#[cfg(any(target_os = "macos", windows))]
mod video;
mod yearly;

use image::{Rgb, RgbImage, RgbaImage};
use pica_edit::{Edit, Slider};
use pica_library::{
    Flag, Library,
    stats::{Measure, Since},
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

/// Where things are in a window of 1440 by 900 points.
const PHOTO: (u32, u32) = (574, 435);
const EXPOSURE: (u32, u32) = (1295, 546);

/// What can be switched in the settings, from the top.
const SWITCHES: &[&str] = &[
    "edit at once",
    "film strip",
    "scroll through",
    "docked info",
    "prompts",
    "all looks",
    "all sections",
    "fisheye",
    // Linux has no way to ask who somebody is.
    #[cfg(not(target_os = "linux"))]
    "hidden",
    "stacks",
];

/// How much lower than on a Mac the settings begin. They're in the middle of the window.
const LOWER: usize = (10 - SWITCHES.len()) * 575 / 20;

/// Clicks a switch in the settings.
fn switch(name: &str) -> String {
    let number = SWITCHES.iter().position(|s| *s == name).expect(name);
    format!("click:896,{}", 110 + LOWER + number * 575 / 10)
}

/// Clicks how long a stack can take: the first choice is 0.
fn span(choice: u32) -> String {
    let x = [567, 655, 739, 822][choice as usize];
    format!("click:{x},{}", 692 - LOWER)
}

/// Clicks a way of making photos larger: the first choice is 0.
fn upscaler(choice: u32) -> String {
    let x = [571, 661, 749][choice as usize];
    format!("click:{x},{}", 758 - LOWER)
}

struct Desk {
    dir: PathBuf,
    /// Folders in place of cloud services: "amazon=/some/folder".
    clouds: Vec<String>,
    /// The app. Only a copy of it can be replaced with a newer one.
    program: PathBuf,
    /// A folder in place of GitHub, with a newer one.
    updates: Option<PathBuf>,
    /// What day it is. The one it really is, if it's none.
    today: Option<&'static str>,
    /// How large the window is: "1000x560". If it's none, 1440 by 900 points.
    size: Option<&'static str>,
    /// Videos are opened in another app, as where Pica has no player.
    videos_elsewhere: bool,
}

impl Desk {
    /// Four plain photos, each a bit lighter than the one before.
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("pica-window-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("photos")).unwrap();
        for i in 0..4u8 {
            let grey = 60 + i * 30;
            // The top left quarter is blue, to tell which way up it is.
            let picture = RgbImage::from_fn(1200, 800, |x, y| {
                let corner = x < 600 && y < 400;
                Rgb(if corner { [20, 40, 160] } else { [grey; 3] })
            });
            let name = format!("2026-03-0{}_10-00-00_000.jpg", 4 - i);
            picture.save(dir.join("photos").join(name)).unwrap();
        }
        Self::of(dir, Vec::new())
    }

    /// Nothing but an empty folder for photos.
    fn empty(name: &str) -> (Self, PathBuf) {
        let desk = Self::new(name);
        let photos = desk.dir.join("photos");
        fs::remove_dir_all(&photos).unwrap();
        fs::create_dir_all(&photos).unwrap();
        (desk, photos)
    }

    fn of(dir: PathBuf, clouds: Vec<String>) -> Self {
        Self {
            dir,
            clouds,
            program: env!("CARGO_BIN_EXE_pica").into(),
            updates: None,
            today: None,
            size: None,
            videos_elsewhere: false,
        }
    }

    /// Does something in the app, and returns a picture of the window after it.
    fn after(&self, steps: &str) -> RgbaImage {
        self.watch(steps).0
    }

    /// The picture, and how often previews of the looks were made.
    fn watch(&self, steps: &str) -> (RgbaImage, u32) {
        let (output, picture) = self.run(steps);
        let said = String::from_utf8_lossy(&output.stderr);
        let told = String::from_utf8_lossy(&output.stdout);
        let mut lines = told.lines();
        let made = lines.find_map(|line| line.strip_prefix("previews made: "));
        let made = made.and_then(|n| n.parse().ok()).expect(&told);
        (image::open(&picture).expect(&said).to_rgba8(), made)
    }

    /// Does something in the app, and returns what it says and where the picture is.
    /// There's none if the app was quit before.
    fn run(&self, steps: &str) -> (Output, PathBuf) {
        let picture = self.dir.join("window.png");
        let photos = self.dir.join("photos");
        let output = Command::new(&self.program)
            .args(photos.exists().then_some(&photos))
            .arg("--library")
            .arg(self.dir.join("library"))
            .args(self.clouds.iter().flat_map(|cloud| ["--cloud", cloud]))
            .args(
                self.updates
                    .iter()
                    .flat_map(|from| ["--updates".as_ref(), from.as_os_str()]),
            )
            .args(self.today.iter().flat_map(|day| ["--today", day]))
            .args(self.size.iter().flat_map(|size| ["--window", size]))
            .args(
                self.videos_elsewhere
                    .then_some(["--videos", "elsewhere"])
                    .iter()
                    .flatten(),
            )
            .args(["--press", steps, "--shot"])
            .arg(&picture)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        let is_fine = output.status.success() && !said.contains("never came to rest");
        assert!(is_fine, "{steps}: {said}");
        (output, picture)
    }

    /// What the library remembers for each photo, newest first.
    fn edits(&self) -> Vec<Option<Edit>> {
        self.remembered(|library, photo| library.edit(photo).map(|edit| (*edit).clone()))
    }

    fn marks(&self) -> Vec<(u8, Flag)> {
        self.remembered(|library, photo| {
            let mark = library.marks().get(photo);
            (mark.stars(), mark.flag())
        })
    }

    fn remembered<T>(&self, what: impl Fn(&Library, u32) -> T) -> Vec<T> {
        let library = self.remembers(4);
        let photos = library.view().photos.clone();
        photos.iter().map(|&photo| what(&library, photo)).collect()
    }

    /// What the library remembers, once it's all there.
    fn remembers(&self, count: usize) -> Library {
        let library = Library::open(&self.dir.join("library"), || {}).unwrap();
        library.look_at(&self.dir.join("photos"));
        let started = Instant::now();
        while library.view().photos.len() < count {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
        library
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        if std::thread::panicking() {
            println!("the last picture is in {}", self.dir.display());
        } else {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// The color at a place in points.
fn at(picture: &RgbaImage, (x, y): (u32, u32)) -> [u8; 3] {
    let scale = picture.width() / 1440;
    let [r, g, b, _] = picture.get_pixel(x * scale, y * scale).0;
    [r, g, b]
}

fn near(color: [u8; 3], wanted: [u8; 3]) -> bool {
    color.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 14)
}

fn drag((x, y): (u32, u32), by: (i32, i32)) -> String {
    let to = (x as i32 + by.0, y as i32 + by.1);
    format!("drag:{x},{y}>{},{}", to.0, to.1)
}

/// The photo's quarters: blue, and three grey ones.
fn quarters(picture: &RgbaImage) -> [[u8; 3]; 4] {
    let (x, y) = PHOTO;
    [(-150, -100), (150, -100), (-150, 100), (150, 100)]
        .map(|(dx, dy)| at(picture, ((x as i32 + dx) as u32, (y as i32 + dy) as u32)))
}

#[test]
fn a_slider_changes_one_photo_and_undo_takes_it_back() {
    let desk = Desk::new("slider");
    // Nothing is selected, so this starts with the first photo.
    let before = desk.after("cmd-up right home left left left e");
    let [blue, grey, ..] = quarters(&before);
    assert!(blue[2] > 130 && blue[0] < 60, "{blue:?}");
    assert!(near(grey, [60; 3]), "{grey:?}");
    assert!(desk.edits().iter().all(Option::is_none));

    let up = drag(EXPOSURE, (44, 0));
    let steps = format!("right left left left e {up}");
    let brighter = desk.after(&steps);
    let [_, light, ..] = quarters(&brighter);
    assert!(light[0] > 80 && light[0] < 110, "{light:?}");
    let edits = desk.edits();
    let exposure = edits[0].as_ref().unwrap().adjust.get(Slider::EXPOSURE);
    assert!((0.9..1.2).contains(&exposure), "{exposure}");
    assert!(edits[1..].iter().all(Option::is_none));

    // The next change can be undone, but not one from before the app was closed.
    let contrast = drag((EXPOSURE.0, EXPOSURE.1 + 36), (60, 0));
    desk.after(&format!("right left left left e {contrast} cmd-z cmd-z"));
    assert_eq!(desk.edits(), edits);
}

#[test]
fn all_settings_can_be_reached_in_the_smallest_window() {
    let mut desk = Desk::new("low-settings");
    desk.size = Some("1000x560");
    let stacks = |steps: &str| {
        desk.after(&format!("cmd-, {steps} enter"));
        desk.remembers(4).setting("stacks")
    };
    // The last one is further down.
    assert_eq!(stacks("click:675,314"), None);
    let off = stacks("scroll:500,300>0,-900 click:675,314");
    assert_eq!(off.as_deref(), Some("off"));
}

#[test]
fn several_photos_change_together() {
    let desk = Desk::new("together");
    // With several selected, the panel has one more line.
    let up = drag((EXPOSURE.0, EXPOSURE.1 + 32), (44, 0));
    desk.after(&format!("cmd-a e {up}"));
    let edits: Vec<Edit> = desk.edits().into_iter().flatten().collect();
    assert_eq!(edits.len(), 4);
    assert!(edits.iter().all(|edit| *edit == edits[0]));

    // Turning them, from the grid. Then one goes back to the original.
    desk.after("cmd-a ] ] [ escape right left left left cmd-backspace");
    let edits = desk.edits();
    assert!(edits[0].is_none());
    for edit in edits[1..].iter().flatten() {
        assert_eq!(edit.frame.turns, 1);
        assert!(edit.adjust.get(Slider::EXPOSURE) > 0.9);
    }

    // Copied to that one, which keeps its own direction.
    desk.after("right right right right cmd-c left left left cmd-v");
    let edits = desk.edits();
    let (first, last) = (edits[0].clone().unwrap(), edits[3].clone().unwrap());
    assert_eq!((first.adjust, first.frame.turns), (last.adjust, 0));
}

/// The buttons that improve a photo, above the sliders.
const AUTO: [&str; 4] = [
    "click:1185,149",
    "click:1254,149",
    "click:1335,149",
    "click:1400,149",
];

#[test]
fn one_click_improves_a_photo_and_another_takes_that_back() {
    let (desk, photos) = Desk::empty("improve");
    // A dark one without any contrast, a blue one, and one that's fine.
    for (day, level, blue) in [(3, [20, 70], 0), (2, [60, 190], 14), (1, [0, 255], 0)] {
        let picture = RgbImage::from_fn(1200, 800, |x, _| {
            let [low, high] = level;
            let light = (low + (high - low) * x / 1199) as u8;
            Rgb([light, light, light.saturating_add(blue)])
        });
        let name = format!("2026-03-0{day}_10-00-00_000.jpg");
        picture.save(photos.join(name)).unwrap();
    }
    let moved = |steps: &str| -> Vec<Vec<&'static str>> {
        desk.after(steps);
        let library = desk.remembers(3);
        let moved = |photo: &u32| {
            let edit = library.edit(*photo).map(|edit| (*edit).clone());
            let adjust = edit.unwrap_or_default().adjust;
            let sliders = Slider::all().filter(|slider| adjust.get(*slider) != 0.0);
            sliders.map(Slider::key).collect()
        };
        library.view().photos.iter().map(moved).collect()
    };
    let has = |moved: &[&str], wanted: &[&str]| wanted.iter().all(|own| moved.contains(own));
    let first = "right left left left enter";

    // Each by itself, and back.
    let [all, brightness, contrast, color] = AUTO;
    let edit = format!("{first} e");
    let now = moved(&format!("{edit} {brightness}"));
    assert!(
        has(&now[0], &["exposure"]) && !has(&now[0], &["whites"]),
        "{now:?}"
    );
    let now = moved(&format!("{edit} {contrast}"));
    assert!(has(&now[0], &["exposure", "whites"]), "{now:?}");
    let now = moved(&format!("{edit} {brightness}"));
    assert!(
        !has(&now[0], &["exposure"]) && has(&now[0], &["whites"]),
        "{now:?}"
    );
    assert!(moved(&format!("{edit} {contrast}"))[0].is_empty());
    let now = moved(&format!("{first} right e {color}"));
    assert!(
        has(&now[1], &["temperature"]) && !has(&now[1], &["whites"]),
        "{now:?}"
    );
    moved(&format!("{first} right e {color}"));

    // All at once, with the key or the button, and it's brighter then.
    let before = at(&desk.after(first), PHOTO);
    let after = at(&desk.after(&format!("{first} a")), PHOTO);
    assert!(after[0] > before[0] + 25, "{before:?} {after:?}");
    let now = moved(&format!("{edit} {all}"));
    assert!(now[0].is_empty(), "{now:?}");
    // What's fine stays as it is, whoever asks.
    assert!(moved(&format!("{first} right right a"))[2].is_empty());

    // For all that are selected. One that's improved already doesn't keep the others
    // from it.
    desk.after(&format!("{first} a"));
    let now = moved("cmd-a a");
    assert!(!now[0].is_empty() && !now[1].is_empty(), "{now:?}");
    assert!(moved("cmd-a a").iter().all(Vec::is_empty));
    assert!(moved("cmd-a a cmd-z").iter().all(Vec::is_empty));
}

#[test]
fn cropping_cuts_off_what_is_outside() {
    let desk = Desk::new("crop");
    // The whole photo is 975 by 650 points there, from 232, 110.
    let crop = desk.after("right left left left r drag:1207,435>720,435 enter");
    let edit = desk.edits()[0].clone().expect("it was cropped");
    let kept = edit.frame.crop;
    assert!((kept.width - 0.5).abs() < 0.02, "{kept:?}");
    assert!(
        (kept.x - 0.25).abs() < 0.02 && kept.height == 1.0,
        "{kept:?}"
    );
    // The blue quarter is all of the upper half now.
    let [left, right, below, _] = quarters(&crop);
    assert!(near(left, right) && left[2] > 130, "{left:?} {right:?}");
    assert!(near(below, [60; 3]), "{below:?}");

    // Leaving with escape keeps what was there.
    desk.after("right left left left r drag:720,435>800,500 escape");
    assert_eq!(desk.edits()[0].as_ref(), Some(&edit));
}

#[test]
fn scrolling_zooms_and_the_overview_moves() {
    let desk = Desk::new("zoom");
    let places = [(300, 300), (720, 470), (1300, 800)];
    let (blue, grey) = ([20, 40, 160], [60; 3]);
    let all = |picture: &RgbaImage, color| places.iter().all(|&p| near(at(picture, p), color));
    desk.after(&format!("cmd-, {} enter", switch("scroll through")));
    // Closer to the blue quarter, until that's all there is.
    let closer = "right left left left enter scroll:300,200>0,200";
    let picture = desk.after(closer);
    assert!(all(&picture, blue));
    // The overview still has all of it, darker around what's seen.
    let (seen, below) = (at(&picture, (40, 732)), at(&picture, (160, 802)));
    assert!(near(seen, blue), "{seen:?}");
    assert!(near(below, [36; 3]), "{below:?}");
    // Pulling the frame to the other corner goes to a grey quarter.
    let moved = desk.after(&format!("{closer} drag:40,732>170,817"));
    assert!(all(&moved, grey));
    assert!(near(at(&moved, (160, 802)), grey));

    // Back out, a swipe goes to the next photo. While zoomed in, it only moves.
    let swipe = "scroll:700,400>-100,0";
    let next = desk.after(&format!("{closer} {swipe} scroll:700,400>0,-400 {swipe}"));
    let [corner, right, ..] = quarters(&next);
    assert!(near(corner, blue) && near(right, [90; 3]), "{right:?}");
    assert!(near(at(&next, (140, 812)), [90; 3]));
}

#[test]
fn scrolling_goes_through_photos_unless_they_are_edited() {
    let desk = Desk::new("through");
    let first = "right left left left enter";
    // Which photo is open, and the ones in the strip below: it, and its neighbors.
    let seen = |steps: &str| {
        let picture = desk.after(&format!("{first} {steps}"));
        let grey = |place| at(&picture, place)[0].saturating_add(10) / 30;
        (grey((870, 335)), [680, 736, 792].map(|x| grey((x, 880))))
    };
    assert_eq!(seen(""), (2, [1, 2, 3]));
    // Up and down over the photo, or any way over the strip.
    assert_eq!(seen("scroll:700,400>0,-130"), (4, [3, 4, 5]));
    assert_eq!(seen("scroll:700,865>0,-95"), (5, [4, 5, 1]));
    let back = "scroll:700,865>-95,0 scroll:700,865>65,0 scroll:700,400>0,65";
    assert_eq!(seen(back), (2, [1, 2, 3]));

    // One that's only partly in view moves, and stays.
    let blue = |picture: &RgbaImage| near(at(picture, (720, 435)), [20, 40, 160]);
    let closer = format!("{first} cmd-= cmd-= cmd-=");
    assert!(!blue(&desk.after(&closer)));
    assert!(blue(
        &desk.after(&format!("{closer} scroll:700,400>300,300"))
    ));
    // While editing, it zooms.
    let blue = |picture: &RgbaImage| near(at(picture, PHOTO), [20, 40, 160]);
    let zoom = desk.after(&format!("{first} e scroll:300,200>0,200"));
    assert!(blue(&zoom));
    // Beside the photo, it goes through them there, too. What's zoomed in covers that.
    let edited = |steps: &str| {
        let picture = desk.after(&format!("{first} e {steps}"));
        [534, 590, 646].map(|x| at(&picture, (x, 880))[0].saturating_add(10) / 30)
    };
    assert_eq!(edited("scroll:574,48>0,-130"), [3, 4, 5]);
    assert_eq!(edited("scroll:574,48>-130,0 scroll:574,48>0,65"), [2, 3, 4]);
    let closer = "scroll:574,400>0,200 scroll:574,48>0,-130";
    assert_eq!(edited(closer), [1, 2, 3]);
    // With ⌘, it always zooms.
    assert_eq!(edited("cmd-scroll:574,48>0,-130"), [1, 2, 3]);

    // The next one can be wider. That doesn't matter until the mouse moves.
    let other = two_days("through-shapes");
    let top = |steps: &str| {
        let tall = "home click:395,215 enter e scroll:100,435>0,65";
        let picture = other.after(&format!("{tall} {steps}"));
        assert!(at(&picture, PHOTO)[0] > 140, "{steps}");
        at(&picture, (574, 50))[0]
    };
    assert!(top("") < 40);
    assert!(top("scroll:100,435>0,65") < 40);
    assert!(top("scroll:120,435>0,200") > 140);

    // Without the strip, there's more room for the photo. That stays.
    assert_eq!(seen("v").1, [2, 2, 2]);
    assert_eq!(seen("").1, [2, 2, 2]);
    assert_eq!(seen("v").1, [1, 2, 3]);
}

#[test]
fn a_look_is_one_click_and_can_be_named() {
    let desk = Desk::new("look");
    desk.after("right left left left e click:1330,244 click:1220,290 cmd-s M i n e enter");
    let edit = desk.edits()[0].clone().unwrap();
    let look = edit.look.expect("a look was clicked");
    assert_eq!((look.name.as_str(), look.amount), ("Mine", 1.0));
    assert!(edit.adjust.is_default());
    let library = Library::open(Path::new(&desk.dir.join("library")), || {}).unwrap();
    let started = Instant::now();
    while library.looks().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(library.looks()[0].name, "Mine");
}

#[test]
fn settings_apply_at_once_and_after_a_restart() {
    let desk = Desk::new("settings");
    let (panel, sidebar) = ((1430, 160), (60, 450));
    // Only a little lighter than what's around a photo.
    let is_panel = |picture: &RgbaImage, place| {
        let color = at(picture, place);
        color.iter().all(|c| c.abs_diff(0x24) <= 3)
    };
    let first = "right left left left left";
    // Without a choice, a photo opens by itself.
    let picture = desk.after(&format!("{first} enter"));
    assert!(!is_panel(&picture, panel) && !is_panel(&picture, sidebar));

    // The switches, one after the other. It's all there in the same run.
    let all = format!(
        "cmd-, {} {} {} enter",
        switch("edit at once"),
        switch("all looks"),
        switch("all sections")
    );
    let picture = desk.after(&format!("{first} {all} enter"));
    assert!(is_panel(&picture, panel));

    // In the next, too. The second kind of looks is below the first.
    desk.after(&format!("{first} enter click:1204,509"));
    let look = desk.edits()[0].clone().and_then(|edit| edit.look);
    assert_eq!(look.expect("a look was clicked").name, "Tri-X 400");
    // With those above folded, there's the mixer.
    let fold = "click:1190,219 click:1190,251 click:1190,281 click:1190,311";
    desk.after(&format!(
        "{first} enter {fold} {}",
        drag((1294, 411), (60, 0))
    ));
    let adjust = desk.edits()[0].clone().unwrap().adjust;
    assert!(adjust.get(Slider::mixer(0, 0)) > 0.2);
    // One step back leads to the grid.
    let picture = desk.after(&format!("{first} enter escape"));
    assert!(is_panel(&picture, sidebar));

    // And off again.
    let picture = desk.after(&format!(
        "{first} cmd-, {} enter enter",
        switch("edit at once")
    ));
    assert!(!is_panel(&picture, panel) && !is_panel(&picture, sidebar));
}

#[test]
fn info_can_be_above_the_histogram() {
    let desk = Desk::new("docked-info");
    let is = |picture: &RgbaImage, place, grey: u8| {
        at(picture, place).iter().all(|c| c.abs_diff(grey) <= 3)
    };
    // The corner of the card over the photo, and where the histogram is without it in
    // the panel: a little darker.
    let card = |picture: &RgbaImage| is(picture, (1130, 815), 0x24);
    let histogram = |picture: &RgbaImage| {
        let edge = [1166, 1420].map(|x| is(picture, (x, 56), 0x1a));
        assert_eq!(edge[0], edge[1]);
        edge[0]
    };
    let open = "right left left left enter e";
    let over = desk.after(&format!("{open} i"));
    assert!(card(&over) && histogram(&over));
    let above = desk.after(&format!("{open} cmd-, {} enter", switch("docked info")));
    assert!(!card(&above) && !histogram(&above));
    // The histogram is right below, and the adjustments still have most of the room.
    let below = (60..400).find(|y| is(&above, (1420, *y), 0x1a) && is(&above, (1420, y + 4), 0x1a));
    assert!(below.is_some_and(|y| y > 120 && y < 380), "{below:?}");
    // Without the panel, it's over the photo again.
    let alone = desk.after("right left left left enter");
    assert!(is(&alone, (1422, 815), 0x24));
    let without = desk.after(&format!("{open} i"));
    assert!(!card(&without) && histogram(&without));
}

#[test]
fn statistics_count_what_was_looked_at() {
    let desk = Desk::new("statistics");
    let counts = |since| {
        let library = Library::open(&desk.dir.join("library"), || {}).unwrap();
        let timings = library.reporter()(since).unwrap().timings;
        [
            Measure::View,
            Measure::Sharp,
            Measure::OpenDrive,
            Measure::Sharpen,
            Measure::Launch,
        ]
        .map(|measure| timings.of(measure).count())
    };
    // Bars are blue, somewhere on the scale of the first few rows.
    let bars = |picture: &RgbaImage| {
        let spots = (585..970).flat_map(|x| (320..600).step_by(3).map(move |y| (x, y)));
        spots
            .filter(|&spot| near(at(picture, spot), [0, 132, 255]))
            .count()
    };
    let first = "right left left left";
    let picture = desk.after(&format!("{first} enter right right escape t"));
    assert!(near(at(&picture, (720, 60)), [0x24; 3]), "no page");
    assert!(bars(&picture) > 20, "{}", bars(&picture));
    let [viewed, sharp, loaded, made, launched] = counts(Since::Ever);
    assert_eq!((viewed, sharp, made, launched), (3, 3, 4, 0));
    assert!((3..=8).contains(&loaded), "{loaded}");

    // The next run adds to that. Closed with a photo open, that one counts, too.
    let picture = desk.after(&format!("{first} enter t t"));
    assert!(
        near(quarters(&picture)[1], [60; 3]),
        "the page is still there"
    );
    let [viewed, sharp, _, made, launched] = counts(Since::Today);
    assert_eq!((viewed, sharp, made, launched), (4, 4, 4, 1));
    // Nothing happened in a longer time that isn't in today's.
    let picture = desk.after("t right right right");
    assert!(near(at(&picture, (440, 94)), [0, 132, 255]) && bars(&picture) > 20);
}

#[test]
fn looks_that_cannot_be_shown_are_tried_once() {
    let desk = Desk::new("previews");
    let steps = "right left left left left e";
    assert_eq!(desk.watch(steps).1, 1);
    let thumbs = desk.dir.join("library").join("thumbs");
    let size = fs::metadata(&thumbs).unwrap().len();
    fs::write(&thumbs, vec![0; size as usize]).unwrap();
    assert_eq!(desk.watch(steps).1, 1);
}

#[test]
fn photos_are_culled_from_the_keyboard() {
    use Flag::{Pick, Reject, Undecided};
    let desk = Desk::new("culling");
    // A photo leaves what's undecided, and the next one is up.
    let first = "right left left left";
    desk.after(&format!("{first} alt-u p x 3"));
    let marks = desk.marks();
    assert_eq!(
        marks,
        [(0, Pick), (0, Reject), (3, Undecided), (0, Undecided)]
    );

    // The same with a photo open. Undoing goes back to it.
    let picture = desk.after(&format!("{first} enter right right x cmd-z p 5"));
    let marks = desk.marks();
    assert_eq!(marks, [(0, Pick), (0, Reject), (3, Pick), (5, Undecided)]);
    let [_, last, ..] = quarters(&picture);
    assert!(near(last, [150; 3]), "{last:?}");

    // The only one left takes the place of the one that was open. After that
    // there's nothing to see.
    let picture = desk.after(&format!("{first} enter alt-u x"));
    assert_eq!(desk.marks()[3], (5, Reject));
    assert!(quarters(&picture).iter().all(|c| near(*c, [26; 3])));
    // Several at once, and only those with enough stars.
    desk.after(&format!("{first} cmd-a u alt-3 escape cmd-a 1"));
    let marks = desk.marks();
    assert_eq!(
        marks,
        [
            (0, Undecided),
            (0, Undecided),
            (1, Undecided),
            (1, Undecided)
        ]
    );
}

/// The real Trash, for files with names that nothing else there has.
struct Bin(PathBuf);

impl Bin {
    fn of(desk: &Desk) -> Self {
        let home = std::env::home_dir().unwrap();
        Self(match std::env::consts::OS {
            "macos" => home.join(".Trash"),
            "windows" => {
                let drive = desk.dir.ancestors().last().unwrap();
                drive.join("$Recycle.Bin")
            }
            _ => home.join(".local/share/Trash/files"),
        })
    }

    /// Where a file is that had this name.
    fn find(&self, name: &str) -> Option<PathBuf> {
        if !cfg!(windows) {
            return Some(self.0.join(name)).filter(|file| file.exists());
        }
        // Each user has a folder there. Next to each file is a note with its old name.
        let wide =
            |text: &str| -> Vec<u8> { text.encode_utf16().flat_map(u16::to_le_bytes).collect() };
        let end = wide(&format!("\\{name}\0"));
        let folders = fs::read_dir(&self.0).ok()?;
        let files = folders
            .flatten()
            .filter_map(|folder| fs::read_dir(folder.path()).ok());
        files.flatten().flatten().find_map(|note| {
            let own = note.file_name().into_string().ok()?;
            let file = note
                .path()
                .with_file_name(format!("$R{}", own.strip_prefix("$I")?));
            let is_it = file.exists() && fs::read(note.path()).ok()?.ends_with(&end);
            is_it.then_some(file)
        })
    }

    /// Nobody needs it any more.
    fn empty(&self, name: &str) {
        let Some(file) = self.find(name) else { return };
        let note = match cfg!(windows) {
            true => {
                let own = file.file_name().unwrap().to_str().unwrap();
                file.with_file_name(own.replacen("$R", "$I", 1))
            }
            false => self.0.join("../info").join(format!("{name}.trashinfo")),
        };
        let _ = (fs::remove_file(file), fs::remove_file(note));
    }
}

#[test]
fn rejects_go_to_the_trash_only_after_a_yes() {
    let desk = Desk::new("trash");
    let ours = |i: u32| format!("2026-03-0{}_pica-{}.jpg", i + 1, std::process::id());
    let photos = desk.dir.join("photos");
    for (i, file) in fs::read_dir(&photos).unwrap().enumerate() {
        let to = photos.join(ours(i as u32));
        fs::rename(file.unwrap().path(), to).unwrap();
    }
    let bin = Bin::of(&desk);
    let here = || [0, 1, 2, 3].map(|i| photos.join(ours(i)).exists());
    let there = || [0, 1, 2, 3].map(|i| bin.find(&ours(i)).is_some());
    let ask = "cmd-shift-backspace";

    // Nothing is rejected, then the answer is no.
    desk.after(&format!(
        "{ask} enter right left left left left x x {ask} escape"
    ));
    assert_eq!(here(), [true; 4]);
    let flags = desk.marks().into_iter().map(|mark| mark.1);
    assert_eq!(flags.filter(|flag| *flag == Flag::Reject).count(), 2);

    // Yes, and then not after all.
    desk.after(&format!("{ask} enter cmd-z"));
    assert_eq!((here(), there()), ([true; 4], [false; 4]));

    desk.after(&format!("{ask} enter"));
    let (here, there) = (here(), there());
    (0..4).for_each(|i| bin.empty(&ours(i)));
    assert_eq!(here.iter().filter(|here| **here).count(), 2);
    assert_eq!(there, here.map(|here| !here));
}

#[test]
fn photos_are_compared_until_the_best_is_left() {
    let desk = Desk::new("comparing");
    let all = "right left left left shift-right shift-right shift-right c";
    let picture = desk.after(all);
    let middles = [(359, 252), (1081, 252), (359, 685), (1081, 685)];
    for ((x, y), grey) in middles.into_iter().zip([60, 90, 120, 150]) {
        let color = at(&picture, (x + 60, y + 60));
        assert!(near(color, [grey; 3]), "{color:?} instead of {grey}");
        assert!(at(&picture, (x - 60, y - 60))[2] > 130);
    }
    // The last one is up. Each that's rejected makes way for the one before.
    let picture = desk.after(&format!("{all} x x x"));
    let [_, best, ..] = quarters(&picture);
    assert!(near(best, [60; 3]), "{best:?}");
    let rejected = desk
        .marks()
        .iter()
        .map(|m| m.1 == Flag::Reject)
        .collect::<Vec<_>>();
    assert_eq!(rejected, [false, true, true, true]);
}

#[test]
fn the_strip_of_years_scrolls_before_the_button_is_let_go() {
    let desk = Desk::new("years");
    let photos = desk.dir.join("photos");
    // More of each year than fit in the window, and each year has its color.
    let years: [(u32, [u8; 3]); 4] = [
        (2029, [170, 40, 40]),
        (2028, [40, 150, 40]),
        (2027, [40, 60, 180]),
        (2025, [160, 150, 40]),
    ];
    for (year, color) in years {
        let picture = desk.dir.join("year.jpg");
        RgbImage::from_pixel(120, 80, Rgb(color))
            .save(&picture)
            .unwrap();
        let mut picture = fs::read(&picture).unwrap();
        // Smaller files are taken for icons.
        picture.resize(16 << 10, 0);
        for i in 0..150 {
            let (month, day) = (1 + i / 28, 1 + i % 28);
            let name = format!("{year}-{month:02}-{day:02}_10-00-00_000.jpg");
            // Copies of one photo would be shown as one, so each is different.
            picture.extend(format!("{year} {i}").bytes());
            fs::write(photos.join(name), &picture).unwrap();
        }
    }
    // The year in the middle of the window.
    let year = |steps: &str| {
        let color = at(&desk.after(steps), (780, 470));
        let off = |other: [u8; 3]| -> u32 {
            let parts = color.iter().zip(other);
            parts.map(|(a, b)| a.abs_diff(b) as u32).sum()
        };
        let nearest = years.into_iter().min_by_key(|(_, color)| off(*color));
        let (year, wanted) = nearest.unwrap();
        assert!(off(wanted) < 60, "{color:?} is no year");
        year
    };
    let (strip, top, bottom) = (1420, 60, 880);
    let third = 38 + 862 * 5 / 8;

    // The button is still held in these two.
    assert_eq!(year(&format!("hold:{strip},{top}>{strip},{third}")), 2027);
    // It follows a hand that drifts off the strip, and also goes back up.
    assert_eq!(year(&format!("hold:{strip},{third}>700,{top}")), 2029);
    // One press is enough.
    assert_eq!(year(&format!("click:{strip},{bottom}")), 2025);
}

/// Two days that are weeks apart. On the later one, the last photo is a panorama
/// and three are nearly the same.
fn two_days(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    fs::remove_dir_all(&photos).unwrap();
    fs::create_dir_all(&photos).unwrap();
    let save = |picture: RgbImage, when: &str| {
        picture
            .save(photos.join(format!("{when}_000.jpg")))
            .unwrap();
    };
    // Something in each corner, so that it's not mistaken for an icon.
    let plain = |width: u32, height: u32, color: [u8; 3], number: u32| {
        RgbImage::from_fn(width, height, |x, y| {
            let fine = (x * 7 + y * 13 + number * 5) % 11 < 5 && y > height * 9 / 10;
            Rgb(color.map(|c| if fine { c / 2 } else { c }))
        })
    };
    for i in 0..9 {
        let when = format!("2026-03-04_1{}-{:02}-00", i / 6, i % 6 * 10);
        save(plain(900, 600, [170, 40 + i as u8 * 4, 40], i), &when);
    }
    save(plain(2400, 400, [200, 180, 30], 9), "2026-03-04_12-30-00");
    for i in 0..3u32 {
        // White, with a black disc that moves a little.
        let disc = RgbImage::from_fn(900, 600, |x, y| {
            let (dx, dy) = (x as f32 - 420.0 - i as f32 * 6.0, y as f32 - 300.0);
            let grain = (x * 31 + y * 17 + i) % 7;
            Rgb([if dx.hypot(dy) < 170.0 {
                8
            } else {
                235 + grain as u8
            }; 3])
        });
        save(disc, &format!("2026-03-04_12-00-0{}", i * 3));
    }
    for i in 0..8 {
        let when = format!("2026-02-10_09-{:02}-00", i * 7);
        save(plain(600, 900, [40, 130 + i as u8 * 4, 60], i), &when);
    }
    desk
}

fn is_green([r, g, b]: [u8; 3]) -> bool {
    g > 110 && r < 90 && b < 110
}

fn is_yellow([r, g, b]: [u8; 3]) -> bool {
    r > 170 && g > 150 && b < 90
}

/// Whether any file in there has this in it.
#[cfg(any(target_os = "macos", windows))]
fn holds(folder: &Path, secret: &str) -> bool {
    let entries = fs::read_dir(folder).into_iter().flatten();
    entries.flatten().any(|entry| {
        let path = entry.path();
        match path.is_dir() {
            true => holds(&path, secret),
            false => {
                // It can be gone by now, or still belong to another program.
                let content = fs::read(&path).unwrap_or_default();
                content
                    .windows(secret.len())
                    .any(|part| part == secret.as_bytes())
            }
        }
    })
}

/// Whether something is written in an area, given in points.
fn has_words(picture: &RgbaImage, left: u32, top: u32, width: u32, height: u32) -> bool {
    let spots = (top..top + height).flat_map(|y| (left..left + width).map(move |x| (x, y)));
    spots.filter(|spot| at(picture, *spot)[0] > 180).count() > 20
}

#[test]
fn a_gallery_shows_whole_photos_and_what_happened() {
    let desk = two_days("gallery");
    // A panorama is as wide as the window. Without a gallery it's a square.
    let grid = desk.after("home");
    assert!(is_yellow(at(&grid, (260, 90))) && !is_yellow(at(&grid, (1300, 90))));
    let gallery = desk.after("home v");
    let whole = |picture: &RgbaImage| {
        let ends = [(230, 150), (800, 200), (1375, 150)];
        ends.into_iter().all(|spot| is_yellow(at(picture, spot)))
    };
    assert!(whole(&gallery) && has_words(&gallery, 222, 55, 120, 30));
    assert!(!has_words(&gallery, 700, 55, 400, 30));
    // The next time it's still there.
    assert!(whole(&desk.after("home")));

    // A click on the heading selects that day.
    desk.after("home click:240,75 3");
    let stars: Vec<u8> = desk.marks().iter().map(|mark| mark.0).collect();
    let (later, earlier) = stars.split_at(13);
    // All but two of the three that look the same.
    assert_eq!(later.iter().filter(|stars| **stars == 3).count(), 11);
    assert!(earlier.len() == 8 && earlier.iter().all(|stars| *stars == 0));
}

#[test]
fn events_can_be_opened_and_left() {
    let desk = two_days("events");
    let events = desk.after("home v v");
    // Two cards beside each other. The second is green, and there's no third.
    let (second, third) = ((540, 130), (780, 130));
    assert!(is_green(at(&events, second)), "{:?}", at(&events, second));
    assert!(near(at(&events, third), [26; 3]));
    assert!(has_words(&events, 222, 235, 190, 24) && has_words(&events, 420, 235, 190, 24));

    // Nothing can be marked there, but clicking twice opens one.
    let open = desk.after("click:540,130 5 double:540,130");
    assert!(desk.marks().iter().all(|mark| mark.0 == 0));
    let row = [(260, 200), (700, 200), (1300, 200)];
    assert!(row.into_iter().all(|spot| is_green(at(&open, spot))));
    // There, photos are photos.
    desk.after("double:540,130 click:260,200 4 cmd-a p");
    let marks = desk.marks();
    let picked = |marks: &[(u8, Flag)]| marks.iter().filter(|m| m.1 == Flag::Pick).count();
    assert_eq!((picked(&marks[..13]), picked(&marks[13..])), (0, 8));
    assert_eq!(marks.iter().filter(|mark| mark.0 == 4).count(), 1);

    let back = desk.after("double:540,130 escape");
    assert!(is_green(at(&back, second)) && near(at(&back, third), [26; 3]));
    // The one that was open is selected, so Enter opens it again.
    let again = desk.after("double:540,130 escape enter");
    assert!(row.into_iter().all(|spot| is_green(at(&again, spot))));
}

#[test]
fn similar_shots_are_one_stack_until_it_is_unfolded() {
    let desk = two_days("stacks");
    // What's folded away isn't changed. The newest is on top.
    desk.after("cmd-a 1");
    let marks = desk.marks();
    let stars = marks[1..4].iter().map(|mark| mark.0);
    assert_eq!(stars.sum::<u8>(), 1, "{marks:?}");
    assert_eq!(marks.iter().filter(|mark| mark.0 == 1).count(), 19);
    // It's the second in the grid, and the next takes its place when unfolded.
    let (stack, next) = ((400, 98), (520, 98));
    let light = |picture: &RgbaImage, (x, y): (u32, u32)| at(picture, (x - 45, y - 45))[2] > 200;
    let folded = desk.after("home");
    assert!(light(&folded, stack) && !light(&folded, next));
    let number = "click:440,53";
    let unfolded = desk.after(&format!("home {number}"));
    assert!(
        light(&unfolded, stack) && light(&unfolded, next),
        "{number}"
    );
    desk.after(&format!("home {number} cmd-a 2"));
    assert!(desk.marks().iter().all(|mark| mark.0 == 2));
    // With the keyboard, and back again.
    let again = desk.after("home click:400,98 s s");
    assert!(light(&again, stack) && !light(&again, next));
    // Taking all three lasted six seconds. A burst is over in five.
    let burst = desk.after(&format!("home cmd-, {} enter", span(0)));
    assert!(light(&burst, stack) && light(&burst, next));
    assert!(light(&desk.after("home"), next));
    let longer = desk.after(&format!("home cmd-, {} enter", span(1)));
    assert!(light(&longer, stack) && !light(&longer, next));

    // Without stacks, they're all there.
    let loose = desk.after("home shift-s");
    assert!(light(&loose, stack) && light(&loose, next));
    assert!(light(&desk.after("home"), next));
}

#[test]
fn stacks_rise_from_the_strip_while_a_photo_is_edited() {
    let desk = two_days("edited-stacks");
    // How many shots are above the one in the strip. A blue line is beside them.
    let tall = |picture: &RgbaImage, middle: u32| {
        let blue = |up: u32| {
            let [r, _, b] = at(picture, (middle - 26, 860 - up * 56));
            b > 220 && r < 100
        };
        let count = (1..8).take_while(|up| blue(*up)).count() as u32;
        assert!(!(count + 2..8).any(blue));
        count
    };
    // All shots of the stack are white. In the strip, they only take the place of one.
    let white = |picture: &RgbaImage, middle: u32| {
        let beside = [-1i32, 0, 1].map(|i| middle.wrapping_add_signed(i * 56 - 20));
        assert_eq!(
            beside.map(|x| at(picture, (x, 886))[2] > 200),
            [false, true, false]
        );
    };
    let open = "home click:400,98 enter e";
    let folded = desk.after(open);
    assert_eq!(tall(&folded, 573), 0);
    white(&folded, 573);
    // A click on the number, the button on the photo, or the key.
    for way in ["click:586,851", "click:80,87", "s"] {
        let unfolded = desk.after(&format!("{open} {way}"));
        assert_eq!(tall(&unfolded, 573), 2, "{way}");
        white(&unfolded, 573);
    }
    // The same while it's only looked at. They make way for a comparison.
    let looked_at = "home click:400,98 enter click:80,87";
    assert_eq!(tall(&desk.after(looked_at), 720), 2);
    assert_eq!(tall(&desk.after(&format!("{looked_at} c")), 720), 0);

    // The others can fold it, too. Then the best of them is open.
    desk.after("home click:400,98 4");
    let best = desk.marks();
    for way in ["s", "click:586,851"] {
        let back = desk.after(&format!(
            "home click:400,98 0 enter e s right right {way} 4"
        ));
        assert_eq!(tall(&back, 573), 0, "{way}");
        white(&back, 573);
        assert_eq!(desk.marks(), best, "{way}");
    }
    // A photo without others stays as it is, and one beside the stack can open it.
    let beside = "home click:520,98 enter e";
    assert_eq!(tall(&desk.after(&format!("{beside} s")), 573), 0);
    let other = desk.after(&format!("{beside} click:530,851"));
    assert_eq!(tall(&other, 573), 2);
    white(&other, 573);

    // Each of them can be opened.
    let rated = ["right 1 right 2 left left 3", "down down 3 up 1 up 2 up"]
        .into_iter()
        .chain(["click:573,760 2 click:573,816 1 click:573,872 3"])
        .map(|steps| {
            desk.after(&format!("{open} s {steps}"));
            desk.marks().iter().map(|mark| mark.0).collect::<Vec<_>>()
        });
    let rated: Vec<_> = rated.collect();
    let mut stars = rated[0].clone();
    stars.sort_unstable();
    assert_eq!(stars[stars.len() - 4..], [0, 1, 2, 3]);
    assert!(rated.iter().all(|marks| *marks == rated[0]), "{rated:?}");
}

#[test]
fn a_stack_is_culled_one_shot_after_the_other() {
    use Flag::{Reject, Undecided};
    let desk = two_days("culled-stacks");
    let discs = |marks: &[(u8, Flag)]| marks[1..4].to_vec();
    // What's rejected makes way for the next in the stack. After the last of
    // them, it goes on to another photo.
    desk.after("home click:400,98 x x");
    let rejects = |marks: Vec<(u8, Flag)>| marks.iter().filter(|m| m.1 == Reject).count();
    assert_eq!(rejects(discs(&desk.marks())), 2);
    desk.after("home shift-s cmd-a u 2 shift-s click:400,98 x x x x");
    let marks = desk.marks();
    assert_eq!((rejects(discs(&marks)), rejects(marks)), (3, 4));
    // The same with one of them open, and back.
    desk.after("home shift-s cmd-a u 2 shift-s click:400,98 enter x x cmd-z escape");
    let marks = desk.marks();
    assert_eq!((rejects(discs(&marks)), rejects(marks)), (1, 1));
    // Comparing takes all three. Then the best left stands for them.
    let again = "home shift-s cmd-a u 2 shift-s click:400,98 0 c x escape escape";
    desk.after(again);
    let marks = discs(&desk.marks());
    let rejected = marks.iter().filter(|mark| mark.1 == Reject).count();
    assert_eq!(rejected, 1, "{marks:?}");
    assert!(marks.contains(&(2, Undecided)), "{marks:?}");
    desk.after("home cmd-a 3");
    let marks = desk.marks();
    assert_eq!(marks.iter().filter(|mark| mark.0 == 3).count(), 19);
    assert!(discs(&marks).contains(&(3, Undecided)));
}
