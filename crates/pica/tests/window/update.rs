//! A copy of Pica finds a newer one and makes way for it. The newer one is in a folder,
//! and doesn't do anything.

use super::*;
use kind::{ABOUT, NAME, make, pack};
use pica_library::update::FILE;

/// Looking for newer ones, in the settings of a copy that can be replaced.
const SWITCH: &str = "cmd-, click:updates escape";

/// What the card at the bottom of the sidebar is about.
#[derive(Debug, PartialEq)]
enum Card {
    None,
    Ask,
    Offer,
    Restart,
}

/// What it's about after doing something.
fn card(desk: &Desk, steps: &str) -> Card {
    let names = desk.names(steps);
    let has = |name: &str| names.iter().any(|own| own == name);
    match [has("Yes"), has("Update…"), has("Restart")] {
        [false, false, false] => Card::None,
        [true, false, false] => Card::Ask,
        [false, true, false] => Card::Offer,
        [false, false, true] => Card::Restart,
        _ => panic!("too much: {names:?}"),
    }
}

/// On a Mac, it's an app that's signed, or macOS wouldn't trust it.
#[cfg(target_os = "macos")]
mod kind {
    use super::*;

    pub const NAME: &str = "Pica.app";
    /// Where it says which version it is.
    pub const ABOUT: &str = "Contents/Info.plist";

    /// Puts an app around a program. Returns where that is in it.
    pub fn make(app: &Path, program: &Path, version: &str) -> PathBuf {
        let inside = app.join("Contents/MacOS");
        fs::create_dir_all(&inside).unwrap();
        fs::copy(program, inside.join("pica")).unwrap();
        let all = [
            ("CFBundleIdentifier", "io.github.zz85.pica"),
            ("CFBundleExecutable", "pica"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", version),
            ("CFBundleVersion", "7"),
            ("LSMinimumSystemVersion", "15.0"),
        ];
        let all = all.map(|(key, value)| format!("<key>{key}</key><string>{value}</string>"));
        let all = format!(
            "<plist version=\"1.0\"><dict>{}</dict></plist>",
            all.concat()
        );
        fs::write(app.join(ABOUT), all).unwrap();
        tool(
            "codesign",
            &["--force".as_ref(), "--sign".as_ref(), "-".as_ref(), app],
        );
        inside.join("pica")
    }

    pub fn pack(app: &Path, archive: &Path) {
        let ways = ["-c", "-k", "--keepParent"].map(Path::new);
        tool("ditto", &[&ways[..], &[app, archive]].concat());
    }
}

/// Elsewhere, it's a folder that says what it is.
#[cfg(not(target_os = "macos"))]
mod kind {
    use super::*;

    pub const NAME: &str = if cfg!(windows) { "Pica" } else { "pica" };
    pub const ABOUT: &str = "about.json";

    pub fn make(app: &Path, program: &Path, version: &str) -> PathBuf {
        fs::create_dir_all(app).unwrap();
        let place = app.join(if cfg!(windows) { "pica.exe" } else { "pica" });
        fs::copy(program, &place).unwrap();
        fs::write(app.join("Licenses.txt"), "").unwrap();
        let about =
            format!(r#"{{"id": "io.github.zz85.pica", "version": "{version}", "build": "7"}}"#);
        fs::write(app.join(ABOUT), about).unwrap();
        place
    }

    pub fn pack(app: &Path, archive: &Path) {
        // Git's own, which may come first, doesn't know zip.
        let program = match cfg!(windows) {
            true => r"C:\Windows\System32\tar.exe",
            false => "tar",
        };
        let folder = app.parent().unwrap();
        let (to, of) = (Path::new("-acf"), Path::new("-C"));
        tool(program, &[to, archive, of, folder, NAME.as_ref()]);
    }
}

fn tool(name: &str, arguments: &[&Path]) {
    let output = Command::new(name).args(arguments).output().unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
}

fn say(folder: &Path, version: &str) {
    let sum = "0".repeat(64);
    let file = format!(r#"{{"name":"{FILE}","size":27000000,"digest":"sha256:{sum}"}}"#);
    let latest = format!(r#"{{"tag_name":"v{version}","assets":[{file}]}}"#);
    fs::write(folder.join("latest.json"), latest).unwrap();
}

#[test]
fn pica_makes_way_for_a_newer_one() {
    let mut desk = Desk::new("update");
    let (apps, from) = (desk.dir.join("Applications"), desk.dir.join("release"));
    let archive = from.join(FILE);
    let new = from.join(NAME);
    let nothing = match cfg!(windows) {
        true => r"C:\Windows\System32\whoami.exe",
        false => "/usr/bin/true",
    };
    make(&new, nothing.as_ref(), "9.0.0");
    say(&from, "9.0.0");
    desk.updates = Some(from.clone());
    let looked = |desk: &Desk| desk.remembers(4).setting("update.looked");

    // One that was built with cargo says nothing, also not when it's asked.
    assert_eq!(card(&desk, ""), Card::None);
    assert_eq!(card(&desk, "cmd-shift-u enter"), Card::None);

    desk.program = make(&apps.join(NAME), &desk.program, "0.2.0");
    let is_new = || {
        let about = fs::read_to_string(apps.join(NAME).join(ABOUT)).unwrap();
        let is_new = about.contains("9.0.0");
        // Nothing else is left in there either. Windows keeps the old one until it has ended,
        // and the new one would have to remove it.
        let waits = usize::from(cfg!(windows) && is_new);
        assert_eq!(apps.read_dir().unwrap().count(), 1 + waits);
        is_new
    };
    // It doesn't look before somebody says so, or there would be an offer.
    assert_eq!(card(&desk, ""), Card::Ask);
    assert_eq!(card(&desk, "click:No"), Card::None);
    assert_eq!(card(&desk, ""), Card::None);

    // With nothing newer, there's nothing to say, and it's enough for today.
    say(&from, "0.1.0");
    assert_eq!(card(&desk, SWITCH), Card::None);
    assert!(looked(&desk).is_some());
    say(&from, "9.0.0");
    assert_eq!(card(&desk, ""), Card::None);
    desk.remembers(4).set_setting("update.looked", "1000");
    assert_eq!(card(&desk, ""), Card::Offer);
    assert_eq!(card(&desk, "click:✕"), Card::None);

    // Nothing changes without a yes, or if something is wrong with it.
    assert_eq!(card(&desk, "click:Update… escape"), Card::Offer);
    fs::write(&archive, "not an archive").unwrap();
    assert_eq!(card(&desk, "click:Update… enter"), Card::Offer);
    assert!(!is_new());

    fs::remove_file(&archive).unwrap();
    pack(&new, &archive);
    assert_eq!(card(&desk, "click:Update… enter"), Card::Restart);
    assert!(is_new());
}

#[test]
fn looking_once_needs_no_setting() {
    let mut desk = Desk::new("update-once");
    let (apps, from) = (desk.dir.join("Applications"), desk.dir.join("release"));
    fs::create_dir_all(&from).unwrap();
    desk.program = make(&apps.join(NAME), &desk.program, "0.2.0");
    desk.updates = Some(from.clone());
    // Nobody answers, and that's said. The question is still there.
    assert_eq!(card(&desk, "cmd-shift-u"), Card::Ask);
    say(&from, "9.0.0");
    assert_eq!(card(&desk, "cmd-shift-u escape"), Card::Offer);
    assert_eq!(card(&desk, ""), Card::Ask);
    assert_eq!(card(&desk, "click:Yes"), Card::Offer);
    // From then on, it does that by itself.
    assert_eq!(card(&desk, ""), Card::Offer);
}
