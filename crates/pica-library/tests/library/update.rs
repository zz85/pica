//! Pica makes way for a newer one. The releases are in a folder, and the apps are only
//! as real as they need to be to look like one.

use super::*;
use kind::{LICENSES, NAME, PROGRAM, make};
use pica_library::update::{App, FILE, Releases, Stop, Version};
use std::process::{Child, Command, Stdio};

const ID: &str = "io.github.zz85.pica";

/// On a Mac, it's an app that's signed.
#[cfg(target_os = "macos")]
mod kind {
    use super::*;

    pub const NAME: &str = "Pica.app";
    pub const PROGRAM: &str = "Contents/MacOS/pica";
    pub const LICENSES: &str = "Contents/Resources/Licenses.txt";

    pub fn make(app: &Path, id: &str, version: &str, build: &str) {
        make_for(app, id, version, build, "15.0");
    }

    /// One for this macOS and later ones.
    pub fn make_for(app: &Path, id: &str, version: &str, build: &str, system: &str) {
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        fs::create_dir_all(app.join("Contents/Resources")).unwrap();
        fs::copy("/bin/sleep", app.join(PROGRAM)).unwrap();
        fs::write(app.join(LICENSES), version).unwrap();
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
    }

    pub fn pack(app: &Path, archive: &Path) {
        let paths = [app, archive].map(|path| path.to_str().unwrap());
        tool("ditto", &["-c", "-k", "--keepParent", paths[0], paths[1]]);
    }

    pub fn is_whole(app: &Path) {
        tool("codesign", &["--verify", "--strict", app.to_str().unwrap()]);
    }
}

/// Elsewhere, it's a folder that says what it is.
#[cfg(not(target_os = "macos"))]
mod kind {
    use super::*;

    pub const NAME: &str = if cfg!(windows) { "Pica" } else { "pica" };
    pub const PROGRAM: &str = if cfg!(windows) { "pica.exe" } else { "pica" };
    pub const LICENSES: &str = "Licenses.txt";

    pub fn make(app: &Path, id: &str, version: &str, build: &str) {
        fs::create_dir_all(app).unwrap();
        let sleeps = match cfg!(windows) {
            true => r"C:\Windows\System32\PING.EXE",
            false => "/usr/bin/sleep",
        };
        fs::copy(sleeps, app.join(PROGRAM)).unwrap();
        fs::write(app.join(LICENSES), version).unwrap();
        let about = format!(r#"{{"id": "{id}", "version": "{version}", "build": "{build}"}}"#);
        fs::write(app.join("about.json"), about).unwrap();
    }

    pub fn pack(app: &Path, archive: &Path) {
        let folder = app.parent().unwrap().to_str().unwrap();
        // It goes by the name of the file. Another one in the path may know less.
        let program = match cfg!(windows) {
            true => r"C:\Windows\System32\tar.exe",
            false => "tar",
        };
        tool(
            program,
            &["-acf", archive.to_str().unwrap(), "-C", folder, NAME],
        );
    }

    pub fn is_whole(app: &Path) {
        for name in [PROGRAM, LICENSES, "about.json"] {
            assert!(app.join(name).is_file(), "{name}");
        }
    }
}

/// Puts an app in a folder. Its licenses say which version it is.
fn app(folder: &Path, id: &str, version: &str, build: &str) -> PathBuf {
    let app = folder.join(NAME);
    let _ = fs::remove_dir_all(&app);
    make(&app, id, version, build);
    app
}

fn tool(name: &str, arguments: &[&str]) {
    let output = Command::new(name).args(arguments).output().unwrap();
    assert!(output.status.success(), "{name}: {output:?}");
}

/// Releases an app that's in a folder, as the version that it isn't always.
fn release(folder: &Path, version: &str) -> Releases {
    let archive = folder.join(FILE);
    let _ = fs::remove_file(&archive);
    kind::pack(&folder.join(NAME), &archive);
    let size = archive.metadata().unwrap().len();
    let sum = "0".repeat(64);
    let file = format!(r#"{{"name":"{FILE}","size":{size},"digest":"sha256:{sum}"}}"#);
    let latest = format!(r#"{{"tag_name":"v{version}","assets":[{file}]}}"#);
    fs::write(folder.join("latest.json"), latest).unwrap();
    Releases::Folder(folder.to_owned())
}

/// Which one is there.
fn version(app: &Path) -> String {
    fs::read_to_string(app.join(LICENSES)).unwrap()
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

/// Starts the program of an app, which does nothing for a minute.
fn start(app: &Path) -> Child {
    let mut program = Command::new(app.join(PROGRAM));
    match cfg!(windows) {
        true => program.args(["-n", "60", "127.0.0.1"]),
        false => program.arg("60"),
    };
    program.stdout(Stdio::null()).spawn().unwrap()
}

#[test]
fn a_newer_one_takes_its_place() {
    let temp = Temp::new("update");
    let (here, there) = (temp.folder("Applications"), temp.folder("release"));
    let old = app(&here, ID, "0.2.0", "7");
    fs::write(here.join("Other.txt"), "theirs").unwrap();
    app(&there, ID, "9.0.0", "8");
    let releases = release(&there, "9.0.0");
    let this = App::of(&old.join(PROGRAM)).unwrap();
    assert!(this.can_change());
    // Only tests need the long form that Windows has for paths.
    let plain = |path: &Path| {
        path.to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned()
    };
    assert_eq!(
        [this.path(), this.folder()].map(plain),
        [&*old, &*here].map(plain)
    );
    assert!(this.program().exists());
    // Nobody has to close it for that.
    let mut running = start(&old);

    let go = Stop::default();
    let latest = releases.latest(&go).unwrap();
    assert!(latest.version > Version::own());
    let replaced = this.replace(&releases, &latest, &go, |_| {}).unwrap();
    assert_eq!(version(&old), "9.0.0");
    kind::is_whole(&old);
    assert!(running.try_wait().unwrap().is_none());
    // The one that's running is still whole, somewhere else.
    let all = names(&here);
    assert_eq!(
        (all.len(), &all[1..]),
        (3, &["Other.txt", NAME].map(String::from)[..])
    );
    let kept = match cfg!(target_os = "macos") {
        true => here.join(&all[0]).join("new/Pica.app"),
        false => here.join(&all[0]).join("new/old"),
    };
    assert_eq!(version(&kept), "0.2.0");
    kind::is_whole(&kept);

    // Another window, or the script, has nothing left to do.
    fs::remove_file(there.join(FILE)).unwrap();
    this.replace(&releases, &latest, &go, |_| {}).unwrap();
    drop(replaced);
    // Windows keeps a program until it has ended. The new one removes it then.
    if cfg!(windows) {
        this.sweep();
        assert_eq!(names(&here).len(), 3);
    }
    running.kill().unwrap();
    running.wait().unwrap();
    this.sweep();
    assert_eq!(names(&here), ["Other.txt", NAME]);
}

#[test]
fn only_a_good_one_does() {
    let temp = Temp::new("no-update");
    let (here, there) = (temp.folder("Applications"), temp.folder("release"));
    let old = app(&here, ID, "0.2.0", "7");
    let this = App::of(&old.join(PROGRAM)).unwrap();
    let try_it = |why: &str, releases: &Releases, stop: &Stop| {
        let latest = releases.latest(stop).unwrap();
        let error = this.replace(releases, &latest, stop, |_| {}).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains(why), "{error}");
        assert_eq!(
            (version(&old).as_str(), names(&here)),
            ("0.2.0", vec![NAME.into()])
        );
    };
    let go = Stop::default();
    app(&there, "com.example.pica", "9.0.0", "8");
    try_it("isn't Pica", &release(&there, "9.0.0"), &go);
    app(&there, ID, "8.0.0", "8");
    try_it("isn't Pica 9.0.0", &release(&there, "9.0.0"), &go);
    #[cfg(target_os = "macos")]
    {
        kind::make_for(&there.join(NAME), ID, "9.0.0", "8", "99.0");
        try_it("needs macOS 99.0", &release(&there, "9.0.0"), &go);
        let new = app(&there, ID, "9.0.0", "8");
        fs::write(new.join(LICENSES), "none").unwrap();
        try_it("damaged", &release(&there, "9.0.0"), &go);
    }
    let new = app(&there, ID, "9.0.0", "8");
    fs::remove_file(new.join(PROGRAM)).unwrap();
    try_it("the download is", &release(&there, "9.0.0"), &go);
    app(&there, ID, "9.0.0", "8");
    let releases = release(&there, "9.0.0");
    fs::write(there.join(FILE), "not an archive").unwrap();
    try_it("can't be unpacked", &releases, &go);
    app(&there, ID, "9.0.0", "8");
    let stop = Stop::default();
    stop.stop();
    try_it("stopped", &release(&there, "9.0.0"), &stop);

    // Another app has come to where it was.
    app(&here, "com.example.pica", "0.2.0", "7");
    try_it("any more", &release(&there, "9.0.0"), &go);
    app(&here, ID, "0.2.0", "7");
    // Somebody else's folder.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let allow = |mode| fs::set_permissions(&here, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o555);
        assert!(!this.can_change());
        try_it("can't write", &release(&there, "9.0.0"), &go);
        allow(0o755);
    }
    assert!(this.can_change());
    fs::remove_dir_all(&old).unwrap();
    let latest = releases.latest(&go).unwrap();
    assert!(this.replace(&releases, &latest, &go, |_| {}).is_err());
    assert_eq!(names(&here), [""; 0]);
}

/// Pica is a folder there, which somebody may have put other things into.
#[cfg(not(target_os = "macos"))]
#[test]
fn what_else_is_in_its_folder_stays() {
    let temp = Temp::new("update-folder");
    let (here, there) = (temp.folder("Programs"), temp.folder("release"));
    let old = app(&here, ID, "0.2.0", "7");
    picture(&old.join("theirs/photo.jpg"), 60, 1);
    let theirs = snapshot(&old.join("theirs"));
    let new = app(&there, ID, "9.0.0", "8");
    fs::write(new.join("new.txt"), "new").unwrap();
    let releases = release(&there, "9.0.0");
    let this = App::of(&old.join(PROGRAM)).unwrap();
    let go = Stop::default();
    let latest = releases.latest(&go).unwrap();

    // While somebody has the program open in a way that it can't be moved, nothing changes.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        let mut open = fs::OpenOptions::new();
        let held = open.read(true).share_mode(1).open(old.join(PROGRAM));
        let held = held.unwrap();
        let error = this.replace(&releases, &latest, &go, |_| {}).unwrap_err();
        assert!(error.to_string().contains("couldn't change"), "{error:#}");
        drop(held);
        kind::is_whole(&old);
        assert_eq!(version(&old), "0.2.0");
        assert!(!old.join("new.txt").exists());
        assert_eq!(names(&here), [NAME]);
    }

    drop(this.replace(&releases, &latest, &go, |_| {}).unwrap());
    assert_eq!(version(&old), "9.0.0");
    assert!(old.join("new.txt").exists());
    assert_eq!(snapshot(&old.join("theirs")), theirs);
    assert_eq!(names(&here), [NAME]);
}

#[test]
fn what_somebody_built_is_theirs() {
    let temp = Temp::new("own-build");
    let here = temp.folder("Applications");
    // This one is built with cargo.
    assert!(App::this().is_none());
    let of = |id: &str, build: &str| {
        let app = app(&here, id, "0.2.0", build);
        App::of(&app.join(PROGRAM))
    };
    assert!(of(ID, "0").is_none());
    assert!(of("com.example.pica", "7").is_none());
    assert!(of(ID, "7").is_some());
    // A program that's only near one.
    let near = here.join(NAME).join(LICENSES).with_file_name("another");
    fs::copy(here.join(NAME).join(PROGRAM), &near).unwrap();
    assert!(App::of(&near).is_none());
}

#[test]
fn leftovers_go_the_next_day() {
    let temp = Temp::new("leftovers");
    let here = temp.folder("Applications");
    let old = app(&here, ID, "0.2.0", "7");
    let yesterday = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    for (name, is_old) in [
        (".pica-update-a", true),
        (".pica-update-b", false),
        (".pica-c", true),
    ] {
        let folder = here.join(name);
        fs::create_dir_all(folder.join("new")).unwrap();
        if is_old {
            let mut options = fs::OpenOptions::new();
            // Windows only opens a folder for those who know that it's one.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt as _;
                options.access_mode(0x100).custom_flags(0x0200_0000);
            }
            #[cfg(unix)]
            options.read(true);
            let folder = options.open(folder).unwrap();
            folder.set_modified(yesterday).unwrap();
        }
    }
    App::of(&old.join(PROGRAM)).unwrap().sweep();
    assert_eq!(names(&here), [".pica-c", ".pica-update-b", NAME]);
}
