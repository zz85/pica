//! Pica makes way for a newer one. The releases are in a folder, and the apps are only
//! as real as macOS needs them to be to look at their signature.

use super::*;
use pica_library::update::{App, Releases, Stop, Version};
use std::os::unix::fs::PermissionsExt as _;

const ID: &str = "io.github.zz85.pica";

/// Puts an app in a folder. What's in `says` tells one from another.
fn app(folder: &Path, id: &str, version: &str, build: &str, system: &str) -> PathBuf {
    let app = folder.join("Pica.app");
    let _ = fs::remove_dir_all(&app);
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::create_dir_all(app.join("Contents/Resources")).unwrap();
    fs::copy("/usr/bin/true", app.join("Contents/MacOS/pica")).unwrap();
    fs::write(app.join("Contents/Resources/Licenses.txt"), version).unwrap();
    let all = [
        ("CFBundleIdentifier", id),
        ("CFBundleExecutable", "pica"),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", version),
        ("CFBundleVersion", build),
        ("LSMinimumSystemVersion", system),
    ];
    let all = all.map(|(key, value)| format!("<key>{key}</key><string>{value}</string>"));
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>{}</dict></plist>",
        all.concat()
    );
    fs::write(app.join("Contents/Info.plist"), text).unwrap();
    tool(
        "codesign",
        &["--force", "--sign", "-", app.to_str().unwrap()],
    );
    app
}

fn tool(name: &str, arguments: &[&str]) {
    let output = std::process::Command::new(name)
        .args(arguments)
        .output()
        .unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
}

/// Releases an app that's in a folder, as the version that it isn't always.
fn release(folder: &Path, version: &str) -> Releases {
    let (app, zip) = (folder.join("Pica.app"), folder.join("Pica.zip"));
    let _ = fs::remove_file(&zip);
    let paths = [app.to_str().unwrap(), zip.to_str().unwrap()];
    tool("ditto", &["-c", "-k", "--keepParent", paths[0], paths[1]]);
    let size = zip.metadata().unwrap().len();
    let sum = "0".repeat(64);
    let file = format!(r#"{{"name":"Pica.zip","size":{size},"digest":"sha256:{sum}"}}"#);
    let latest = format!(r#"{{"tag_name":"v{version}","assets":[{file}]}}"#);
    fs::write(folder.join("latest.json"), latest).unwrap();
    Releases::Folder(folder.to_owned())
}

/// Which one is there.
fn version(app: &Path) -> String {
    fs::read_to_string(app.join("Contents/Resources/Licenses.txt")).unwrap()
}

/// What's in a folder.
fn names(folder: &Path) -> Vec<String> {
    let files = folder.read_dir().unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_newer_one_takes_its_place() {
    let temp = Temp::new("update");
    let (here, there) = (temp.folder("Applications"), temp.folder("release"));
    let old = app(&here, ID, "0.2.0", "7", "15.0");
    fs::write(here.join("Other.txt"), "theirs").unwrap();
    app(&there, ID, "9.0.0", "8", "15.0");
    let releases = release(&there, "9.0.0");
    let this = App::of(&old.join("Contents/MacOS/pica")).unwrap();
    assert!(this.can_change());
    assert_eq!((this.path(), this.folder()), (&*old, &*here));

    let go = Stop::default();
    let latest = releases.latest(&go).unwrap();
    assert!(latest.version > Version::own());
    let replaced = this.replace(&releases, &latest, &go, |_| {}).unwrap();
    assert_eq!(version(&old), "9.0.0");
    tool("codesign", &["--verify", "--strict", old.to_str().unwrap()]);
    // The one that's running is still whole, somewhere else.
    let all = names(&here);
    assert_eq!(
        (all.len(), &all[1..]),
        (3, &["Other.txt", "Pica.app"].map(String::from)[..])
    );
    let kept = here.join(&all[0]).join("new/Pica.app");
    assert_eq!(version(&kept), "0.2.0");
    tool(
        "codesign",
        &["--verify", "--strict", kept.to_str().unwrap()],
    );

    // Another window, or the script, has nothing left to do.
    fs::remove_file(there.join("Pica.zip")).unwrap();
    this.replace(&releases, &latest, &go, |_| {}).unwrap();
    drop(replaced);
    assert_eq!(names(&here), ["Other.txt", "Pica.app"]);
}

#[test]
fn only_a_good_one_does() {
    let temp = Temp::new("no-update");
    let (here, there) = (temp.folder("Applications"), temp.folder("release"));
    let old = app(&here, ID, "0.2.0", "7", "15.0");
    let this = App::of(&old.join("Contents/MacOS/pica")).unwrap();
    let try_it = |why: &str, releases: &Releases, stop: &Stop| {
        let latest = releases.latest(stop).unwrap();
        let error = this.replace(releases, &latest, stop, |_| {}).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains(why), "{error}");
        assert_eq!(
            (version(&old).as_str(), names(&here)),
            ("0.2.0", vec!["Pica.app".into()])
        );
    };
    let go = Stop::default();
    app(&there, "com.example.pica", "9.0.0", "8", "15.0");
    try_it("isn't Pica", &release(&there, "9.0.0"), &go);
    app(&there, ID, "8.0.0", "8", "15.0");
    try_it("isn't Pica 9.0.0", &release(&there, "9.0.0"), &go);
    app(&there, ID, "9.0.0", "8", "99.0");
    try_it("needs macOS 99.0", &release(&there, "9.0.0"), &go);
    let new = app(&there, ID, "9.0.0", "8", "15.0");
    fs::write(new.join("Contents/Resources/Licenses.txt"), "none").unwrap();
    try_it("damaged", &release(&there, "9.0.0"), &go);
    let releases = release(&there, "9.0.0");
    fs::write(there.join("Pica.zip"), "not a zip").unwrap();
    try_it("can't be unpacked", &releases, &go);
    app(&there, ID, "9.0.0", "8", "15.0");
    let stop = Stop::default();
    stop.stop();
    try_it("stopped", &release(&there, "9.0.0"), &stop);

    // Another app has come to where it was.
    app(&here, "com.example.pica", "0.2.0", "7", "15.0");
    try_it("any more", &release(&there, "9.0.0"), &go);
    app(&here, ID, "0.2.0", "7", "15.0");
    // Somebody else's folder.
    let allow = |mode| fs::set_permissions(&here, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    assert!(!this.can_change());
    try_it("can't write", &release(&there, "9.0.0"), &go);
    allow(0o755);
    assert!(this.can_change());
    fs::remove_dir_all(&old).unwrap();
    let latest = releases.latest(&go).unwrap();
    assert!(this.replace(&releases, &latest, &go, |_| {}).is_err());
    assert_eq!(names(&here), [""; 0]);
}

#[test]
fn what_somebody_built_is_theirs() {
    let temp = Temp::new("own-build");
    let here = temp.folder("Applications");
    // This one is built with cargo.
    assert!(App::this().is_none());
    let of = |id: &str, build: &str| {
        let app = app(&here, id, "0.2.0", build, "15.0");
        App::of(&app.join("Contents/MacOS/pica"))
    };
    assert!(of(ID, "0").is_none());
    assert!(of("com.example.pica", "7").is_none());
    assert!(of(ID, "7").is_some());
    // A program that's only near one.
    fs::copy(
        "/usr/bin/true",
        here.join("Pica.app/Contents/Resources/pica"),
    )
    .unwrap();
    assert!(App::of(&here.join("Pica.app/Contents/Resources/pica")).is_none());
}

#[test]
fn leftovers_go_the_next_day() {
    let temp = Temp::new("leftovers");
    let here = temp.folder("Applications");
    let old = app(&here, ID, "0.2.0", "7", "15.0");
    let yesterday = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    for (name, is_old) in [
        (".pica-update-a", true),
        (".pica-update-b", false),
        (".pica-c", true),
    ] {
        let folder = here.join(name);
        fs::create_dir_all(folder.join("new")).unwrap();
        if is_old {
            let folder = fs::File::open(folder).unwrap();
            folder.set_modified(yesterday).unwrap();
        }
    }
    App::of(&old.join("Contents/MacOS/pica")).unwrap().sweep();
    assert_eq!(names(&here), [".pica-c", ".pica-update-b", "Pica.app"]);
}
