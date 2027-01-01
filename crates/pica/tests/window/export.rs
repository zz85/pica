//! Photos leave for other apps.

use super::*;

/// Buttons of the export dialog.
const SECOND_FORMAT: &str = "click:671,388";
const LARGEST_1280: &str = "click:837,420";
const NO_LOCATION: &str = "click:673,484";
const COPY: &str = "click:768,549";

/// What the second format is. Only a Mac writes HEIC.
const SECOND: &str = if cfg!(target_os = "macos") {
    "heic"
} else {
    "png"
};

#[test]
fn photos_are_copied_and_exported() {
    let desk = Desk::new("export");
    let copied = desk.dir.join("library/copied");
    let names = |folder: &Path| -> Vec<String> {
        let files = fs::read_dir(folder).unwrap();
        let name = |file: std::io::Result<fs::DirEntry>| file.unwrap().file_name();
        let mut names: Vec<String> = files
            .map(|file| name(file).to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    };

    // The open one, with what was just done to it: brighter, and the other way up.
    let (x, y) = EXPOSURE;
    desk.after(&format!(
        "right left left left enter e drag:{x},{y}>{},{y} ] cmd-c",
        x + 40
    ));
    assert_eq!(names(&copied), ["2026-03-04_10-00-00_000.jpg"]);
    let copy = image::open(copied.join("2026-03-04_10-00-00_000.jpg")).unwrap();
    let copy = copy.to_rgb8();
    assert_eq!(copy.dimensions(), (800, 1200));
    let ([.., blue], [grey, ..]) = (copy.get_pixel(700, 100).0, copy.get_pixel(100, 1100).0);
    assert!(blue > 160 && grey > 80, "{blue} {grey}");

    // Its edits can be pasted, too, as before.
    desk.after("right left left left right cmd-c right cmd-v");
    assert_eq!(names(&copied), ["2026-03-03_10-00-00_000.jpg"]);

    // Several, the way the user wants them.
    let steps = format!("cmd-a cmd-shift-e {SECOND_FORMAT} {LARGEST_1280} {NO_LOCATION} {COPY}");
    desk.after(&steps);
    let all = [1, 2, 3, 4].map(|day| format!("2026-03-0{day}_10-00-00_000.{SECOND}"));
    assert_eq!(names(&copied), all);

    // That's how it starts the next time.
    let out = desk.dir.join("out");
    let folder = format!("folder:{}", out.display());
    desk.after(&format!("right left left left cmd-shift-e {folder} enter"));
    assert_eq!(names(&out), [format!("2026-03-04_10-00-00_000.{SECOND}")]);
}
