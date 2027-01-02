//! Videos that are opened in another app, where Pica has no player of its own.

use super::{
    cloud::{Cloud, open_with, source},
    *,
};
use pica_cloud::pretend;
use pica_library::{Journey, Part};

#[test]
fn another_app_gets_videos_and_nothing_else() {
    let temp = Temp::new("lent");
    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    amazon.library.owner = "me".into();
    let names = ["secret.mov", "film.mp4.exe", "film.MP4"];
    for (day, name) in names.into_iter().enumerate() {
        let about = pretend::Photo {
            name: name.into(),
            seconds: Some(3.0),
            hidden: name == "secret.mov",
            ..Default::default()
        };
        let file = amazon.add(name, day as u32 + 1, about).file.clone();
        let still = format!("still {}", file.display());
        picture(&amazon.home.join(still), 80, day as u32 + 1);
        fs::write(amazon.home.join(file), format!("all of {name}")).unwrap();
    }
    amazon.save();
    let dir = temp.folder("library");
    let library = open_with(&[&amazon], &dir);
    library.connect("amazon");
    let status = settled(&library, "the list", |view, _| view.photos.len() == 2);
    let [film, program] = library.view().photos[..].try_into().unwrap();
    let on_the_way = || fs::read_dir(dir.join("on the way")).map_or(0, |all| all.count());
    let lend = library.lender();

    // All of it is there, and stays for a while in case they want it again.
    let lent = lend(film, &Journey::default()).unwrap();
    assert!(lent.file.ends_with("film.MP4"));
    assert_eq!(fs::read_to_string(&lent.file).unwrap(), "all of film.MP4");
    drop(lent);
    let again = lend(film, &Journey::default()).unwrap();
    assert!(again.file.exists() && on_the_way() == 1);

    // The system would start that one.
    let error = lend(program, &Journey::default()).err().unwrap();
    assert!(error.to_string().contains("isn't called like a video"));

    // What's hidden is only there as long as somebody has it.
    let id = source(&status, "amazon").id;
    library.show_only(Some(id), Part::Hidden, Show::Photos);
    settled(&library, "what's hidden", |view, _| view.photos.len() == 1);
    let secret = lend(library.view().photos[0], &Journey::default()).unwrap();
    let file = secret.file.clone();
    assert_eq!(fs::read_to_string(&file).unwrap(), "all of secret.mov");
    drop(secret);
    assert!(!file.exists());

    drop(again);
    library.leave_no_videos();
    assert_eq!(on_the_way(), 0);
}
