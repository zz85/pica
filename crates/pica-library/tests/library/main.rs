//! Runs whole libraries against real files, a real drive and pretend cloud
//! libraries.

mod changes;
mod cloud;
mod collage;
mod depth;
mod exif;
mod export;
mod faces;
mod heic;
mod homes;
mod lent;
mod map;
mod sight;
mod suggest;
mod takeout;
#[cfg(target_os = "macos")]
mod update;
mod upscale;
#[cfg(any(target_os = "macos", windows))]
mod videos;
mod yearly;

use image::{Rgb, RgbImage};
use pica_library::{
    Flag, Library, Mark, Recipe, Rejects, Show, Stack, Status, Trashed, View, catalog::Description,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// A folder that is removed afterwards.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("pica-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    fn folder(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A grey picture, with noise so that no two are the same.
fn picture(path: &Path, grey: u8, seed: u32) {
    let mut noise = seed.wrapping_mul(2_654_435_761) | 1;
    let picture = RgbImage::from_fn(900, 600, |_, _| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        Rgb([grey + (noise % 16) as u8; 3])
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    picture.save(path).unwrap();
}

fn wait<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(done) = check() {
            return done;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "never happened: {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn open(dir: &Path) -> Library {
    let library = Library::open(dir, || {}).unwrap();
    wait("opening", || library.status().ready.then_some(()));
    library
}

/// Waits until a view is right and nothing is being read any more.
fn settled(library: &Library, what: &str, right: impl Fn(&View, &Status) -> bool) -> Status {
    wait(what, || {
        let (view, status) = (library.view(), library.status());
        assert_eq!(status.error, None, "{what}");
        (status.scan.is_none() && right(&view, &status)).then_some(status)
    })
}

fn describe(library: &Library) -> Vec<Description> {
    let photos = library.view().photos.clone();
    // One may disappear while we're looking.
    photos
        .iter()
        .filter_map(|&p| library.describe(p).ok())
        .collect()
}

fn names(library: &Library) -> Vec<String> {
    let name = |d: Description| d.copies[0].path.rsplit('/').next().unwrap().to_owned();
    describe(library).into_iter().map(name).collect()
}

/// Whether a photo's thumbnail is this grey.
fn is_grey(library: &Library, photo: u32, grey: u8) -> bool {
    let jpeg = library.thumbs().read(photo).unwrap();
    let picture = image::load_from_memory(&jpeg).unwrap().to_rgb8();
    assert!(picture.width().min(picture.height()) >= 400, "too small");
    let middle = picture
        .get_pixel(picture.width() / 2, picture.height() / 2)
        .0;
    middle.iter().all(|c| c.abs_diff(grey + 8) <= 14)
}

fn snapshot(folder: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let modified = path.metadata().unwrap().modified().unwrap();
                files.push((path.clone(), fs::read(path).unwrap(), modified));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn looking_leaves_no_trace_and_keeping_lasts() {
    let temp = Temp::new("look");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    picture(&photos.join("2026-03-01_10-00-00_000.jpg"), 200, 1);
    picture(&photos.join("trip/2025-07-04_09-30-00.png"), 120, 2);
    picture(&photos.join("trip/2024-01-01_00-00-00_000.jpg"), 40, 3);
    fs::copy(
        photos.join("2026-03-01_10-00-00_000.jpg"),
        photos.join("trip/copy.jpg"),
    )
    .unwrap();
    fs::write(photos.join("broken.jpg"), vec![7; 50_000]).unwrap();
    fs::write(photos.join("icon.png"), vec![7; 900]).unwrap();
    fs::write(photos.join("trip/._2025.jpg"), vec![7; 50_000]).unwrap();
    picture(&photos.join("Other.photoslibrary/inside.jpg"), 9, 4);
    let before = snapshot(&photos);

    let library = open(&dir);
    library.look_at(&photos);
    let status = settled(&library, "looking", |view, status| {
        view.photos.len() == 3 && status.sources.first().is_some_and(|s| s.photos == 3)
    });
    let source = &status.sources[0];
    assert_eq!(
        (source.name.as_str(), source.kept, source.new),
        ("photos", false, 3)
    );
    assert_eq!(status.problems, 1);
    assert_eq!(library.problems().unwrap().len(), 1);
    let view = library.view();
    assert_eq!(view.source, Some(source.id));
    let years: Vec<i16> = view.months.iter().map(|m| m.year).collect();
    assert_eq!(years, [2026, 2025, 2024]);
    // Nothing big is stored until a photo is on screen.
    assert!(view.photos.iter().all(|&p| !library.thumbs().has(p)));
    library.sharpen(&view.photos[1..2]);
    wait("a thumbnail on request", || {
        library.thumbs().has(view.photos[1]).then_some(())
    });
    assert!(is_grey(&library, view.photos[1], 120));
    assert!(
        library
            .tiles()
            .tile(0, view.photos[2])
            .iter()
            .any(|&b| b != 0)
    );

    // It isn't in the library, and closing it forgets everything.
    library.show(None);
    settled(&library, "the empty library", |view, _| {
        view.photos.is_empty()
    });
    library.close(source.id);
    settled(&library, "closing", |_, status| status.sources.is_empty());
    let empty = open_catalog(&dir);
    for table in ["photo", "file", "source", "problem"] {
        let rows: i64 = empty
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0, "{table}");
    }

    // Looking again and keeping it.
    library.look_at(&photos);
    let status = settled(&library, "looking again", |view, _| view.photos.len() == 3);
    library.keep(status.sources[0].id);
    library.show(None);
    settled(&library, "keeping", |view, status| {
        view.source.is_none() && view.photos.len() == 3 && status.unsharp == 0
    });
    let described = describe(&library);
    assert_eq!(
        (described[0].copies.len(), described[0].details.width),
        (2, 900)
    );
    drop(library);

    let library = open(&dir);
    settled(&library, "reopening", |view, status| {
        let kept = status.sources.first().is_some_and(|source| source.kept);
        view.photos.len() == 3 && status.unsharp == 0 && kept
    });
    let photo = library.view().photos[0];
    assert!(is_grey(&library, photo, 200));
    drop(library);
    assert!(snapshot(&photos) == before, "originals were changed");
}

fn open_catalog(dir: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(dir.join("catalog.db")).unwrap()
}

#[test]
fn changes_to_a_folder_show_up_by_themselves() {
    let temp = Temp::new("watch");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    picture(&photos.join("2026-01-01.jpg"), 200, 1);
    picture(&photos.join("2026-01-02.jpg"), 120, 2);
    let library = open(&dir);
    library.look_at(&photos);
    let status = settled(&library, "looking", |view, _| view.photos.len() == 2);
    library.keep(status.sources[0].id);
    settled(&library, "thumbnails", |_, status| {
        status.unsharp == 0 && status.sources[0].kept
    });
    let [second, first] = library.view().photos[..] else {
        panic!()
    };

    // Moved: still the same photo, with nothing to make again.
    fs::create_dir(photos.join("moved")).unwrap();
    fs::rename(
        photos.join("2026-01-01.jpg"),
        photos.join("moved/renamed.jpg"),
    )
    .unwrap();
    settled(&library, "a move", |_, _| {
        names(&library) == ["2026-01-02.jpg", "renamed.jpg"]
    });
    assert_eq!(*library.view().photos, [second, first]);
    assert!(library.thumbs().has(first));

    // Edited by another program: the same photo with a new picture.
    library.take_updated();
    picture(&photos.join("2026-01-02.jpg"), 40, 5);
    wait("an edit", || {
        let ready = library.thumbs().has(second) && is_grey(&library, second, 40);
        ready.then_some(())
    });
    assert_eq!(*library.view().photos, [second, first]);
    assert!(library.take_updated().contains(&second));

    picture(&photos.join("2026-01-03.jpg"), 90, 6);
    settled(&library, "an addition", |view, _| view.photos.len() == 3);
    fs::remove_file(photos.join("2026-01-02.jpg")).unwrap();
    settled(&library, "a removal", |_, _| {
        names(&library) == ["2026-01-03.jpg", "renamed.jpg"]
    });
}

/// A disk image, which the system treats like any other drive.
#[cfg(unix)]
struct Drive {
    image: PathBuf,
    mount: Option<PathBuf>,
}

#[cfg(unix)]
fn run(command: &[&str]) {
    let output = std::process::Command::new(command[0])
        .args(&command[1..])
        .output();
    let output = output.unwrap();
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{command:?}: {error}");
}

#[cfg(target_os = "macos")]
impl Drive {
    fn new(temp: &Temp) -> Self {
        let image = temp.0.join("drive.dmg");
        let path = image.to_str().unwrap();
        // The format most removable drives have.
        let kind = ["-fs", "ExFAT", "-volname", "PICATEST"];
        let size = ["hdiutil", "create", "-size", "24m"];
        run(&[&size[..], &kind, &[path]].concat());
        Self { image, mount: None }
    }

    fn plug_in(&mut self, at: PathBuf) -> PathBuf {
        fs::create_dir_all(&at).unwrap();
        let (image, mount) = (self.image.to_str().unwrap(), at.to_str().unwrap());
        let attach = ["hdiutil", "attach", image, "-noautoopen"];
        run(&[&attach[..], &["-mountpoint", mount]].concat());
        self.mount = Some(at.clone());
        at
    }

    const PULL_OUT: [&str; 3] = ["hdiutil", "detach", "-force"];
}

#[cfg(target_os = "linux")]
impl Drive {
    fn new(temp: &Temp) -> Self {
        let image = temp.0.join("drive.img");
        let path = image.to_str().unwrap();
        run(&["truncate", "-s", "24M", path]);
        run(&["mkfs.vfat", "-n", "PICATEST", path]);
        Self { image, mount: None }
    }

    fn plug_in(&mut self, at: PathBuf) -> PathBuf {
        use std::os::unix::fs::MetadataExt as _;
        fs::create_dir_all(&at).unwrap();
        let (image, mount) = (self.image.to_str().unwrap(), at.to_str().unwrap());
        // Files there don't say whose they are, so they're those of who plugged it in.
        let user = fs::metadata(&self.image).unwrap();
        let how = format!("loop,uid={},gid={}", user.uid(), user.gid());
        run(&["sudo", "-n", "mount", "-o", &how, image, mount]);
        self.mount = Some(at.clone());
        at
    }

    const PULL_OUT: [&str; 4] = ["sudo", "-n", "umount", "-l"];
}

#[cfg(unix)]
impl Drive {
    fn pull_out(&mut self) {
        if let Some(mount) = self.mount.take() {
            run(&[&Self::PULL_OUT[..], &[mount.to_str().unwrap()]].concat());
        }
    }
}

#[cfg(unix)]
impl Drop for Drive {
    fn drop(&mut self) {
        if let Some(mount) = self.mount.take() {
            let [program, how @ ..] = Self::PULL_OUT;
            let _ = std::process::Command::new(program)
                .args(how)
                .arg(mount)
                .output();
        }
    }
}

#[test]
#[cfg(unix)]
#[cfg_attr(
    target_os = "linux",
    ignore = "only an administrator can mount a drive"
)]
fn a_drive_can_come_and_go() {
    let temp = Temp::new("drive");
    let dir = temp.folder("library");
    let mut drive = Drive::new(&temp);
    let mount = drive.plug_in(temp.0.join("mount a"));
    for day in 1..=6 {
        let path = mount.join(format!("Trip/2026-05-0{day}.jpg"));
        picture(&path, 30 * day, day as u32);
    }
    let library = open(&dir);
    library.look_at(&mount.join("Trip"));
    let status = settled(&library, "looking", |view, _| view.photos.len() == 6);
    library.keep(status.sources[0].id);
    library.show(None);
    settled(&library, "thumbnails", |view, status| {
        view.source.is_none() && view.photos.len() == 6 && status.unsharp == 0
    });
    let photos = library.view().photos.clone();

    // Drives have a Trash of their own.
    let rejected = reject(&library, "2026-05-03.jpg");
    let trashed = InTrash(library.trasher()(library.rejects()(None).unwrap()));
    assert!(trashed.0[0].now.starts_with(&mount) && !trashed.0[0].was.exists());
    settled(&library, "a photo fewer", |view, _| view.photos.len() == 5);
    assert_eq!(library.restorer()(&trashed.0), 1);
    settled(&library, "all of them", |view, _| view.photos == photos);

    drive.pull_out();
    let status = settled(&library, "unplugging", |_, status| {
        !status.sources[0].online
    });
    assert_eq!(status.sources[0].drive, "PICATEST");
    assert_eq!(library.view().photos, photos);
    assert_eq!(status.problems, 0);
    assert!(library.thumbs().read(photos[0]).is_ok());
    assert_eq!(numbers(&library.rejects()(None).unwrap()), [0, 0, 0, 1]);
    library.set_marks(vec![(rejected, Mark::default())]);
    drop(library);

    // Starting without the drive changes nothing.
    let library = open(&dir);
    settled(&library, "starting unplugged", |view, status| {
        view.photos == photos && status.sources.first().is_some_and(|s| !s.online)
    });

    // Back in another place, with one photo fewer and one more.
    let mount = drive.plug_in(temp.0.join("mount b"));
    fs::remove_file(mount.join("Trip/2026-05-06.jpg")).unwrap();
    picture(&mount.join("Trip/2026-06-01.jpg"), 9, 77);
    settled(&library, "plugging back in", |view, status| {
        status.sources[0].online && view.photos.len() == 6 && {
            let names = names(&library);
            names.len() == 6 && names[0] == "2026-06-01.jpg" && names[1] == "2026-05-05.jpg"
        }
    });
    assert_eq!(library.view().photos[1..], photos[1..]);
    drop(library);
    drive.pull_out();
}

/// A JPEG from a camera held upright: stored on its side, lighter at the top.
fn camera_picture(path: &Path, seed: u32) {
    use image::{ImageEncoder as _, codecs::jpeg::JpegEncoder};
    // Two entries: the camera's name, right after them, and the orientation.
    let mut exif = b"MM\0\x2a\0\0\0\x08\0\x02".to_vec();
    exif.extend(b"\x01\x10\0\x02\0\0\0\x08\0\0\0\x26\x01\x12\0\x03\0\0\0\x01\0\x06\0\0");
    exif.extend(b"\0\0\0\0Camera1\0");
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        let noise = (x * 31 + y * 17 + seed * 7) % 5;
        Rgb([(130 - x / 9 + noise) as u8; 3])
    });
    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, 95);
    encoder.set_exif_metadata(exif).unwrap();
    encoder.encode_image(&picture).unwrap();
    fs::write(path, out).unwrap();
}

#[test]
fn edits_show_up_everywhere_but_in_the_original() {
    use pica_edit::{Crop, Edit, Slider, auto::Fix, looks::Preset};
    use pica_library::media;
    let temp = Temp::new("edits");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    picture(&photos.join("2026-03-01_10-00-00_000.jpg"), 60, 1);
    picture(&photos.join("2025-03-01_10-00-00_000.jpg"), 60, 2);
    camera_picture(&photos.join("2024-03-01_10-00-00_000.jpg"), 3);
    let originals = snapshot(&photos);

    let exposed = |stops: f32| {
        let mut edit = Edit::default();
        edit.adjust.set(Slider::EXPOSURE, stops);
        edit
    };
    let library = open(&dir);
    library.look_at(&photos);
    let view = wait("photos to appear", || {
        Some(library.view()).filter(|v| v.photos.len() == 3)
    });
    let [plain, edited, upright] = view.photos[..] else {
        panic!()
    };
    // Before there's a thumbnail to edit.
    library.set_edits(vec![(edited, exposed(2.0))]);
    assert_eq!(*library.edit(edited).unwrap(), exposed(2.0));
    let sharp = |library: &Library| {
        library.sharpen(&[plain, edited, upright]);
        settled(library, "thumbnails", |_, status| status.unsharp == 0);
    };
    sharp(&library);
    // Two stops brighter than 68 is about 128. Highlights bend a little.
    let looks = |library: &Library, photo: u32, grey: u8| {
        wait("a new thumbnail", || {
            is_grey(library, photo, grey).then_some(())
        });
    };
    looks(&library, edited, 118);
    assert!(is_grey(&library, plain, 60));
    let jpeg = library.thumbs().read(plain).unwrap();
    let tile = library.tiles().tile(2, plain).to_vec();

    // Dragging a slider makes many edits. The last one counts.
    library.take_updated();
    for step in 0..30 {
        library.set_edits(vec![(plain, exposed(step as f32 / 10.0 - 0.9))]);
    }
    library.set_edits(vec![(plain, exposed(2.0)), (upright, exposed(1.0))]);
    looks(&library, plain, 118);
    wait("the last word", || {
        std::thread::sleep(Duration::from_millis(100));
        library.take_updated().is_empty().then_some(())
    });
    assert!(is_grey(&library, plain, 118));
    assert_ne!(library.tiles().tile(2, plain), tile);

    // Closed, quit, opened and looked at again: the work is still there.
    let source = library.status().sources[0].id;
    library.close(source);
    wait("closing", || library.view().photos.is_empty().then_some(()));
    let preset = |name: &str, exposure| Preset {
        name: name.into(),
        adjust: Arc::new(exposed(exposure).adjust),
    };
    library.save_look(preset("beach", 0.5));
    library.save_look(preset("Alps", 0.5));
    library.save_look(preset("Winter", 1.0));
    library.save_look(preset("beach", 0.75));
    library.delete_look("Winter");
    let looks_now = library.looks();
    assert_eq!(looks_now, [preset("Alps", 0.5), preset("beach", 0.75)]);
    drop(library);
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "coming back", |v, _| v.photos.len() == 3);
    assert_eq!(library.view().photos[..], [plain, edited, upright]);
    assert_eq!(*library.edit(plain).unwrap(), exposed(2.0));
    assert_eq!(library.looks(), looks_now);
    sharp(&library);
    looks(&library, plain, 118);
    looks(&library, edited, 118);

    // Other ways to look at it: large and as it was, or small with other edits.
    let large = library.opener()(plain, Some(9999)).unwrap();
    assert!(large.original && large.full == (900, 600));
    let large = large.pixels;
    assert_eq!((large.width, large.height), (900, 600));
    assert!(large.at(450, 300)[0].abs_diff(68) <= 14);
    let small = library.previewer()(plain, &[Edit::default(), exposed(2.0)], 160).unwrap();
    assert_eq!((small[0].width, small[0].height), (160, 107));
    assert!(small[1].at(80, 50)[0] > small[0].at(80, 50)[0] + 40);

    let (better, on) = library.enhancer()(&[upright, 999], &Fix::ALL);
    assert_eq!((better.len(), better[0].0, on), (1, upright, true));
    assert!(better[0].1.adjust.get(Slider::EXPOSURE) > 0.0);
    // Once more, and it's as it was. Together with one that isn't improved, that one is.
    library.set_edits(better.clone());
    let (back, on) = library.enhancer()(&[upright], &Fix::ALL);
    assert_eq!((back[0].1.is_default(), on), (true, false));
    let (both, on) = library.enhancer()(&[upright, edited], &[Fix::Brightness]);
    assert_eq!((&both[0], on), (&better[0], true));

    // Exported, with the crop. The camera's name comes along.
    let mut cropped = exposed(1.0);
    cropped.frame.crop = Crop {
        y: 0.25,
        height: 0.5,
        ..Default::default()
    };
    library.set_edits(vec![(upright, cropped), (plain, Edit::default())]);
    assert!(library.edit(plain).is_none());
    let out = temp.0.join("out/album");
    let export = |photos: Vec<u32>, longest: Option<u32>, files: usize| {
        let recipe = Recipe {
            longest,
            ..Recipe::default()
        };
        library.export(photos, &out, recipe);
        settled(&library, "exporting", |_, status| {
            let done = fs::read_dir(&out).map_or(0, |d| d.count());
            status.export.is_none() && done == files
        });
    };
    export(vec![plain, upright], None, 2);
    export(vec![upright, plain], Some(300), 4);
    let name = |name: &str| out.join(name);
    let original = photos.join("2026-03-01_10-00-00_000.jpg");
    assert_eq!(
        fs::read(name("2026-03-01_10-00-00_000.jpg")).unwrap(),
        fs::read(original).unwrap()
    );
    let details = media::read(&name("2024-03-01_10-00-00_000.jpg"))
        .unwrap()
        .details;
    assert_eq!((details.width, details.height), (600, 450));
    assert_eq!(details.camera.as_deref(), Some("Camera1"));
    let details = media::read(&name("2024-03-01_10-00-00_000 2.jpg"))
        .unwrap()
        .details;
    assert_eq!((details.width, details.height), (300, 225));
    let picture = image::open(name("2024-03-01_10-00-00_000.jpg"))
        .unwrap()
        .to_rgb8();
    // The upper half: from 130 down to 80, one stop brighter.
    let (top, bottom) = (picture.get_pixel(300, 5)[0], picture.get_pixel(300, 445)[0]);
    assert!(
        (158..=184).contains(&top) && (102..=122).contains(&bottom),
        "{top} {bottom}"
    );

    // Undone: exactly what it was.
    wait("the original look", || {
        (library.thumbs().read(plain).unwrap() == jpeg).then_some(())
    });
    assert_eq!(library.tiles().tile(2, plain).len(), tile.len());
    assert!(is_grey(&library, plain, 60));

    // A folder nobody can make, because it would be in a file.
    let nowhere = photos.join("2026-03-01_10-00-00_000.jpg").join("nope");
    library.export(vec![plain], &nowhere, Recipe::default());
    let error = wait("an explanation", || library.status().error);
    assert!(error.contains("Can't save in"), "{error}");
    library.dismiss_error();
    assert_eq!(snapshot(&photos), originals);
}

#[test]
fn marks_last_and_decide_what_is_shown() {
    use pica_library::Filter;
    let temp = Temp::new("marks");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for (i, year) in (2021..2027).enumerate() {
        let name = format!("{year}-03-01_10-00-00_000.jpg");
        picture(&photos.join(name), 60, i as u32);
    }
    let originals = snapshot(&photos);
    let library = open(&dir);
    library.look_at(&photos);
    let all = wait("photos to appear", || {
        Some(library.view().photos.clone()).filter(|photos| photos.len() == 6)
    });
    let mark = |stars, flag| Mark::default().with_stars(stars).with_flag(flag);
    let marks = [
        mark(5, Flag::Pick),
        mark(2, Flag::Undecided),
        mark(0, Flag::Reject),
        mark(3, Flag::Pick),
    ];
    let set: Vec<(u32, Mark)> = all.iter().copied().zip(marks).collect();
    library.set_marks(set.clone());
    assert_eq!(library.marks().get(all[0]), marks[0]);

    let shows = |library: &Library, filter: Filter, want: &[u32]| {
        library.set_filter(filter);
        assert_eq!(library.filter(), filter);
        let view = settled(library, "the filter", |view, _| {
            view.filter == filter && view.photos[..] == *want && view.all == 6
        });
        drop(view);
    };
    let none = Filter::default();
    let flag = |flag| Filter {
        flag: Some(flag),
        ..none
    };
    shows(&library, flag(Flag::Pick), &[all[0], all[3]]);
    shows(&library, flag(Flag::Undecided), &[all[1], all[4], all[5]]);
    // Deciding takes a photo out of what's undecided.
    library.set_marks(vec![(all[4], mark(0, Flag::Reject))]);
    shows(&library, flag(Flag::Undecided), &[all[1], all[5]]);
    shows(&library, Filter { stars: 3, ..none }, &[all[0], all[3]]);
    // Being edited is a filter, too.
    let mut edit = pica_edit::Edit::default();
    edit.adjust.set(pica_edit::Slider::EXPOSURE, 1.0);
    library.set_edits(vec![(all[5], edit)]);
    let edited = Filter {
        edited: true,
        ..none
    };
    shows(&library, edited, &[all[5]]);
    library.set_edits(vec![(all[5], Default::default())]);
    shows(&library, edited, &[]);

    // Closed, quit, and looked at again: everything is shown, marked as before.
    let source = library.status().sources[0].id;
    library.close(source);
    settled(&library, "closing", |view, _| view.all == 0);
    drop(library);
    let library = open(&dir);
    library.set_filter(flag(Flag::Pick));
    library.look_at(&photos);
    // The last one was forgotten, because there was nothing to remember about it.
    settled(&library, "coming back", |view, _| {
        view.photos.len() == 6 && view.photos[..5] == all[..5]
    });
    for (photo, mark) in set {
        assert_eq!(library.marks().get(photo), mark);
    }
    // Without a mark, it's as if nothing had happened.
    let forget = |&photo: &u32| (photo, Mark::default());
    library.set_marks(all.iter().map(forget).collect());
    library.close(library.status().sources[0].id);
    settled(&library, "closing", |view, _| view.all == 0);
    drop(library);
    let catalog = open_catalog(&dir);
    let left = |table: &str| -> i64 {
        let count = format!("SELECT COUNT(*) FROM {table}");
        catalog.query_row(&count, [], |row| row.get(0)).unwrap()
    };
    assert_eq!((left("mark"), left("photo"), left("edit")), (0, 0, 0));
    assert_eq!(snapshot(&photos), originals);
}

#[test]
fn settings_last() {
    let temp = Temp::new("settings");
    let dir = temp.folder("library");
    let library = open(&dir);
    assert_eq!(library.setting("tea"), None);
    library.set_setting("tea", "green");
    library.set_setting("tea", "black");
    assert_eq!(library.setting("tea").unwrap(), "black");
    drop(library);
    assert_eq!(open(&dir).setting("tea").unwrap(), "black");
}

#[test]
fn shots_of_the_same_thing_find_each_other() {
    let temp = Temp::new("similar");
    let photos = temp.folder("photos");
    // Two bursts, seconds apart, and one shot of the first thing much later.
    let shots = [
        ("10-00-00", 1, 0),
        ("10-00-01", 1, 15),
        ("10-00-02", 1, 30),
        ("10-00-05", 2, 0),
        ("10-00-06", 2, 10),
        ("11-00-00", 1, 0),
    ];
    let mut noise = 1u32;
    for (time, kind, moved) in shots {
        let scene = RgbImage::from_fn(900, 600, |x, y| {
            let (column, row) = ((x + moved) / 100, y / 100);
            let n = column.wrapping_mul(374761393) ^ row.wrapping_mul(668265263) ^ (kind * 97531);
            let n = (n ^ n >> 13).wrapping_mul(1274126177) >> 24;
            // Never the same, or it would be one photo.
            noise = noise.wrapping_mul(1664525).wrapping_add(1013904223);
            let grain = (noise >> 24) as u8 / 8;
            Rgb([n as u8 / 2 + grain, n as u8 / 3 + grain, 90])
        });
        let name = format!("2026-03-01_{time}_000.jpg");
        scene.save(photos.join(name)).unwrap();
    }
    let library = open(&temp.folder("library"));
    library.look_at(&photos);
    settled(&library, "photos", |view, _| view.photos.len() == 6);
    let list = library.view().photos.clone();
    // Newest first.
    let [late, b2, b1, a3, a2, a1] = list[..] else {
        panic!()
    };
    let find = library.finder();
    assert_eq!(find(a2, &list), [a3, a2, a1]);
    assert_eq!(find(a1, &list), [a3, a2, a1]);
    assert_eq!(find(b2, &list), [b2, b1]);
    assert_eq!(find(late, &list), [late]);
    assert_eq!(find(999, &list), [999]);
}

#[test]
fn closing_right_after_a_change_does_not_lose_it() {
    let temp = Temp::new("closing");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    for i in 0..4 {
        let name = format!("2026-03-0{}_10-00-00_000.jpg", 4 - i);
        picture(&photos.join(name), 60, i);
    }
    let library = open(&dir);
    let picked = Mark::default().with_flag(Flag::Pick);
    for round in 1..=10 {
        library.look_at(&photos);
        settled(&library, "photos", |view, _| view.photos.len() == 4);
        let list = library.view().photos.clone();
        library.take_dropped();
        let mut edit = pica_edit::Edit::default();
        let stops = round as f32 / 10.0;
        edit.adjust.set(pica_edit::Slider::EXPOSURE, stops);
        library.set_edits(vec![(list[0], edit.clone())]);
        library.set_marks(vec![(list[1], picked)]);
        library.close(library.status().sources[0].id);
        settled(&library, "closing", |view, _| view.all == 0);
        // The others are gone, and their numbers are free.
        let mut dropped = library.take_dropped();
        dropped.sort_unstable();
        let mut rest = list[2..].to_vec();
        rest.sort_unstable();
        assert_eq!(dropped, rest);
        assert_eq!(*library.edit(list[0]).unwrap(), edit);
        assert_eq!(library.marks().get(list[1]), picked);
    }
    drop(library);
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "photos", |view, _| view.photos.len() == 4);
    let list = library.view().photos.clone();
    let edit = library.edit(list[0]).unwrap();
    assert_eq!(edit.adjust.get(pica_edit::Slider::EXPOSURE), 1.0);
    assert_eq!(library.marks().get(list[1]), picked);
    assert!(library.edit(list[2]).is_none() && library.edit(list[3]).is_none());
}

/// Files of ours in the real Trash. Whatever is still there afterwards goes.
struct InTrash(Vec<Trashed>);

impl Drop for InTrash {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = fs::remove_file(&file.now);
            let name = file.now.file_name().unwrap().to_str().unwrap();
            if let Some(name) = name.strip_prefix("$R") {
                let _ = fs::remove_file(file.now.with_file_name(format!("$I{name}")));
            }
        }
    }
}

fn reject(library: &Library, name: &str) -> u32 {
    let photos = library.view().photos.clone();
    let has_name = |photo: &&u32| {
        library.describe(**photo).unwrap().copies[0]
            .path
            .ends_with(name)
    };
    let photo = *photos.iter().find(has_name).unwrap();
    let rejected = Mark::default().with_flag(Flag::Reject);
    library.set_marks(vec![(photo, rejected)]);
    photo
}

fn numbers(rejects: &Rejects) -> [u32; 4] {
    let Rejects {
        photos,
        elsewhere,
        out_of_reach,
        ..
    } = *rejects;
    [photos, rejects.files(), elsewhere, out_of_reach]
}

#[test]
fn rejected_photos_go_to_the_trash_and_come_back() {
    let temp = Temp::new("trash");
    let (trip, other) = (temp.folder("trip"), temp.folder("other"));
    for (day, grey) in (1..=5).zip([20, 60, 100, 140, 180]) {
        picture(&trip.join(format!("2026-04-0{day}.jpg")), grey, day);
    }
    // One photo is there twice, and once more in a folder that isn't open.
    fs::create_dir(trip.join("copies")).unwrap();
    fs::copy(trip.join("2026-04-01.jpg"), trip.join("copies/again.jpg")).unwrap();
    fs::copy(trip.join("2026-04-01.jpg"), other.join("elsewhere.jpg")).unwrap();
    let library = open(&temp.folder("library"));
    library.look_at(&other);
    settled(&library, "the other folder", |view, _| {
        view.photos.len() == 1
    });
    library.look_at(&trip);
    settled(&library, "the trip", |view, _| view.photos.len() == 5);
    let source = library.view().source;
    let before = snapshot(&temp.0.join("trip"));

    let find = library.rejects();
    assert_eq!(numbers(&find(source).unwrap()), [0; 4]);
    let twice = reject(&library, "elsewhere.jpg");
    let mut edit = pica_edit::Edit::default();
    edit.frame.mirror();
    library.set_edits(vec![(twice, edit.clone())]);
    let changed = reject(&library, "2026-04-02.jpg");
    let spared = reject(&library, "2026-04-03.jpg");
    let plain = reject(&library, "2026-04-04.jpg");
    let rejects = find(source).unwrap();
    assert_eq!(numbers(&rejects), [4, 5, 1, 0]);
    let bytes: usize = before.iter().map(|f| f.1.len()).sum();
    let left = fs::metadata(trip.join("2026-04-05.jpg")).unwrap().len();
    assert_eq!(rejects.bytes, bytes as u64 - left);
    // The library is empty, so nothing in it is rejected.
    assert_eq!(numbers(&find(None).unwrap()), [0; 4]);

    // Since the question was asked, one became another picture and one is fine.
    picture(&trip.join("2026-04-02.jpg"), 220, 99);
    library.set_marks(vec![(spared, Mark::default())]);
    let trashed = InTrash(library.trasher()(rejects));
    let mut went: Vec<u32> = trashed.0.iter().map(|t| t.photo).collect();
    went.sort_unstable();
    let mut expected = vec![twice, twice, plain];
    expected.sort_unstable();
    assert_eq!(went, expected);
    assert!(!went.contains(&changed));
    for file in &trashed.0 {
        assert!(!file.was.exists() && file.now.exists());
        let bin = if cfg!(windows) {
            "$Recycle.Bin"
        } else {
            "Trash"
        };
        assert!(file.now.to_str().unwrap().contains(bin));
        assert!(!file.now.starts_with(&temp.0));
    }
    let names = |folder: &Path| -> Vec<String> {
        let name = |f: &(PathBuf, _, _)| f.0.strip_prefix(folder).unwrap().display().to_string();
        snapshot(folder).iter().map(name).collect()
    };
    let stayed = ["2026-04-02.jpg", "2026-04-03.jpg", "2026-04-05.jpg"];
    assert_eq!(names(&trip), stayed);
    assert_eq!(names(&other), ["elsewhere.jpg"]);
    settled(&library, "a shorter list", |view, _| {
        !view.photos.contains(&twice) && !view.photos.contains(&plain)
    });

    // Something else took the place of one of them. It isn't replaced.
    fs::write(trip.join("2026-04-04.jpg"), b"new").unwrap();
    assert_eq!(library.restorer()(&trashed.0), 2);
    let error = wait("an error", || library.status().error);
    assert!(error.contains("another 2026-04-04.jpg"), "{error}");
    library.dismiss_error();
    assert_eq!(fs::read(trip.join("2026-04-04.jpg")).unwrap(), b"new");
    fs::remove_file(trip.join("2026-04-04.jpg")).unwrap();
    let left: Vec<_> = trashed
        .0
        .iter()
        .filter(|t| t.now.exists())
        .cloned()
        .collect();
    assert_eq!((left.len(), library.restorer()(&left)), (1, 1));
    let after = snapshot(&trip);
    for file in before.iter().filter(|f| !f.0.ends_with("2026-04-02.jpg")) {
        assert!(after.contains(file), "{} isn't the same", file.0.display());
    }
    // They're the same photos as before, still rejected, and still edited.
    settled(&library, "a full list", |view, _| {
        view.photos.contains(&twice) && view.photos.contains(&plain)
    });
    assert_eq!(library.marks().get(plain).flag(), Flag::Reject);
    assert_eq!(*library.edit(twice).unwrap(), edit);
    // With the one that changed. It's another question, so it can go now.
    assert_eq!(numbers(&find(source).unwrap()), [3, 4, 1, 0]);
}

/// Blocks of grey, seen from a bit further along.
fn scene(path: &Path, kind: u32, across: u32) {
    let block = |x: u32, y: u32| {
        let n = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_add(kind * 77);
        ((n ^ (n >> 13)).wrapping_mul(1_274_126_177) >> 24) as u8
    };
    let mut noise = kind * 1000 + across + 1;
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        Rgb([block((x + across) / 120, y / 120) / 2 + 40 + (noise >> 28) as u8; 3])
    });
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    picture.save(path).unwrap();
}

#[test]
fn events_and_stacks_are_found() {
    let temp = Temp::new("events");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    // Three shots of one thing, two of another, and three single ones.
    for (second, kind, across) in [
        (1, 1, 0),
        (2, 1, 9),
        (3, 1, 18),
        (20, 2, 0),
        (22, 2, 12),
        (30, 3, 0),
        (40, 4, 0),
        (50, 5, 0),
    ] {
        let name = format!("Greece/2025-07-04_09-30-{second:02}_000.png");
        scene(&photos.join(name), kind, across);
    }
    scene(&photos.join("2025-09-01_12-00-00_000.png"), 6, 0);
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "looking", |view, _| view.photos.len() == 9);
    library.keep(library.view().source.unwrap());
    let sharp = |view: &View, _: &Status| {
        let ready = |photo: &u32| library.thumbs().has(*photo);
        view.photos.len() == 9 && view.photos.iter().all(ready)
    };
    settled(&library, "thumbnails", sharp);
    let view = library.view();
    let about = |view: &View| -> Vec<(Option<String>, u32)> {
        let events = view.events.iter();
        events.map(|e| (e.name.clone(), e.photos)).collect()
    };
    let greece = (Some("Greece".to_owned()), 8);
    assert_eq!(about(&view), [(None, 1), greece.clone()]);
    assert!(view.shapes.iter().all(|shape| *shape == 1.5));
    let all = view.photos.clone();

    // Newest first, so the stacks are at the end.
    library.fold(Some(Duration::from_secs(120)));
    settled(&library, "stacks", |view, _| view.photos.len() == 6);
    let view = library.view();
    assert_eq!(view.stacks[4..], [Stack::Folded(2), Stack::Folded(3)]);
    assert_eq!(
        *view.photos,
        [all[0], all[1], all[2], all[3], all[4], all[6]]
    );
    assert_eq!(about(&view)[1], greece);
    // A better one takes its place.
    library.set_marks(vec![(all[7], Mark::default().with_stars(2))]);
    settled(&library, "the best", |view, _| view.photos[5] == all[7]);
    library.unfold(all[7], true);
    assert!(library.is_unfolded(all[6]) && !library.is_unfolded(all[5]));
    settled(&library, "all of a stack", |view, _| view.photos.len() == 8);
    let (first, other) = (Stack::Unfolded(3), Stack::Follows(3));
    assert_eq!(library.view().stacks[5..], [first, other, other]);
    library.unfold(all[8], false);
    assert!(!library.is_unfolded(all[6]));
    settled(&library, "the stack", |view, _| view.photos.len() == 6);
    // Within a second there's only one pair of the three.
    library.fold(Some(Duration::from_secs(1)));
    settled(&library, "bursts", |view, _| view.photos.len() == 8);
    let stacks = library.view().stacks.clone();
    let folded = stacks.iter().filter(|stack| **stack == Stack::Folded(2));
    assert_eq!(folded.count(), 1);
    library.fold(Some(Duration::from_secs(120)));
    settled(&library, "stacks again", |view, _| view.photos.len() == 6);

    // One photo of each event, and then only that event.
    library.show_part(Show::Events);
    settled(&library, "events", |view, _| view.photos.len() == 2);
    assert_eq!(*library.view().photos, [all[0], all[7]]);
    library.show_part(Show::Event(all[7]));
    settled(&library, "an event", |view, _| view.photos.len() == 5);
    assert_eq!((library.view().all, library.view().events.len()), (8, 1));
    library.show(None);
    settled(&library, "events again", |view, _| view.photos.len() == 2);

    // Turning a photo changes its shape.
    let mut edit = pica_edit::Edit::default();
    edit.frame.turns = 1;
    library.set_edits(vec![(all[0], edit)]);
    settled(&library, "a turned photo", |view, _| view.shapes[0] < 1.0);
    library.flush();
    drop(library);

    // What was found before is there right away.
    let library = open(&dir);
    library.show_part(Show::Photos);
    library.fold(Some(Duration::from_secs(120)));
    settled(&library, "stacks", |view, _| view.photos.len() == 6);
    assert_eq!(library.view().photos[5], all[7]);
}
