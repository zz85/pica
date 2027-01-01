//! A copy of Pica finds a newer one and makes way for it. The newer one is in a folder,
//! and doesn't do anything.

use super::*;

/// On the card at the bottom of the sidebar.
const YES: &str = "click:189,783";
const NO: &str = "click:152,783";
const UPDATE: &str = "click:175,783";
const LATER: &str = "click:194,761";
/// Looking for newer ones, in the settings of a copy that can be replaced.
const SWITCH: &str = "cmd-, click:896,651 escape";

/// What the card is about.
#[derive(Debug, PartialEq)]
enum Card {
    None,
    Ask,
    Offer,
    Restart,
}

/// Goes by how wide the blue button is.
fn card(picture: &RgbaImage) -> Card {
    let is_blue = |x: &u32| {
        let [r, _, b] = at(picture, (*x, 776));
        b > 200 && r < 90
    };
    match (130..212).filter(is_blue).count() {
        0 => Card::None,
        20..40 => Card::Ask,
        40..55 => Card::Restart,
        55..70 => Card::Offer,
        wide => panic!("what's {wide} points wide?"),
    }
}

/// Puts an app around a program. macOS only trusts one that's signed.
fn wrap(program: &Path, folder: &Path, version: &str) -> PathBuf {
    let app = folder.join("Pica.app");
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
    fs::write(app.join("Contents/Info.plist"), all).unwrap();
    tool(
        "codesign",
        &["--force".as_ref(), "--sign".as_ref(), "-".as_ref(), &*app],
    );
    inside.join("pica")
}

fn tool(name: &str, arguments: &[&Path]) {
    let output = Command::new(name).args(arguments).output().unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
}

fn say(folder: &Path, version: &str) {
    let sum = "0".repeat(64);
    let file = format!(r#"{{"name":"Pica.zip","size":27000000,"digest":"sha256:{sum}"}}"#);
    let latest = format!(r#"{{"tag_name":"v{version}","assets":[{file}]}}"#);
    fs::write(folder.join("latest.json"), latest).unwrap();
}

#[test]
fn pica_makes_way_for_a_newer_one() {
    let mut desk = Desk::new("update");
    let (apps, from) = (desk.dir.join("Applications"), desk.dir.join("release"));
    let zip = from.join("Pica.zip");
    wrap("/usr/bin/true".as_ref(), &from, "9.0.0");
    let new = from.join("Pica.app");
    let pack = || {
        tool(
            "ditto",
            &[
                "-c".as_ref(),
                "-k".as_ref(),
                "--keepParent".as_ref(),
                &new,
                &zip,
            ],
        )
    };
    say(&from, "9.0.0");
    desk.updates = Some(from.clone());
    let looked = |desk: &Desk| desk.remembers(4).setting("update.looked");

    // One that was built with cargo says nothing, also not when it's asked.
    assert_eq!(card(&desk.after("")), Card::None);
    assert_eq!(card(&desk.after("cmd-shift-u enter")), Card::None);

    desk.program = wrap(&desk.program, &apps, "0.2.0");
    let is_new = || {
        let about = fs::read_to_string(apps.join("Pica.app/Contents/Info.plist")).unwrap();
        // Nothing else is left in there either.
        assert_eq!(apps.read_dir().unwrap().count(), 1);
        about.contains("9.0.0")
    };
    // It doesn't look before somebody says so, or there would be an offer.
    assert_eq!(card(&desk.after("")), Card::Ask);
    assert_eq!(card(&desk.after(NO)), Card::None);
    assert_eq!(card(&desk.after("")), Card::None);

    // With nothing newer, there's nothing to say, and it's enough for today.
    say(&from, "0.1.0");
    assert_eq!(card(&desk.after(SWITCH)), Card::None);
    assert!(looked(&desk).is_some());
    say(&from, "9.0.0");
    assert_eq!(card(&desk.after("")), Card::None);
    desk.remembers(4).set_setting("update.looked", "1000");
    assert_eq!(card(&desk.after("")), Card::Offer);
    assert_eq!(card(&desk.after(LATER)), Card::None);

    // Nothing changes without a yes, or if something is wrong with it.
    assert_eq!(card(&desk.after(&format!("{UPDATE} escape"))), Card::Offer);
    fs::write(&zip, "not a zip").unwrap();
    assert_eq!(card(&desk.after(&format!("{UPDATE} enter"))), Card::Offer);
    assert!(!is_new());

    fs::remove_file(&zip).unwrap();
    pack();
    assert_eq!(card(&desk.after(&format!("{UPDATE} enter"))), Card::Restart);
    assert!(is_new());
}

#[test]
fn looking_once_needs_no_setting() {
    let mut desk = Desk::new("update-once");
    let (apps, from) = (desk.dir.join("Applications"), desk.dir.join("release"));
    fs::create_dir_all(&from).unwrap();
    desk.program = wrap(&desk.program, &apps, "0.2.0");
    desk.updates = Some(from.clone());
    // Nobody answers, and that's said. The question is still there.
    let silent = desk.after("cmd-shift-u");
    assert_eq!(card(&silent), Card::Ask);
    say(&from, "9.0.0");
    assert_eq!(card(&desk.after("cmd-shift-u escape")), Card::Offer);
    assert_eq!(card(&desk.after("")), Card::Ask);
    assert_eq!(card(&desk.after(YES)), Card::Offer);
    // From then on, it does that by itself.
    assert_eq!(card(&desk.after("")), Card::Offer);
}
