//! Making a collage of the four photos. As a grid, it's two rows of two, from the
//! oldest and lightest to the newest.

use super::*;

/// All of them, side by side and in their order.
const GRID: &str = "cmd-a shift-c v v v";
/// On each of the photos, away from their blue corners.
const PLACES: [(u32, u32); 4] = [(450, 400), (980, 400), (450, 740), (980, 740)];
/// On the page, between its edge and the first photo.
const EDGE: (u32, u32) = (45, 300);

fn greys(picture: &RgbaImage) -> [u8; 4] {
    PLACES.map(|place| {
        let [grey, ..] = at(picture, place);
        assert!(near(at(picture, place), [grey; 3]), "{place:?}");
        // Shades are 30 apart.
        (grey + 15) / 30 * 30
    })
}

#[test]
fn a_collage_is_made_and_saved() {
    let desk = Desk::new("collage");
    let before = |name: &str| fs::read(desk.dir.join("photos").join(name)).unwrap();
    let original = before("2026-03-01_10-00-00_000.jpg");
    let picture = desk.after(GRID);
    assert_eq!(greys(&picture), [150, 120, 90, 60]);
    assert!(near(at(&picture, EDGE), [255; 3]));
    assert!(near(at(&picture, (20, 500)), [26; 3]));

    // Two trade places, and that can be undone.
    let swap = "drag:450,400>980,740";
    let swapped = desk.after(&format!("{GRID} {swap}"));
    assert_eq!(greys(&swapped), [60, 120, 90, 150]);
    let undone = desk.after(&format!("{GRID} {swap} cmd-z"));
    assert_eq!(greys(&undone), [150, 120, 90, 60]);
    let again = desk.after(&format!("{GRID} {swap} cmd-z cmd-shift-z"));
    assert_eq!(greys(&again), [60, 120, 90, 150]);

    // It's saved as it is on screen, but without a photo that was taken out.
    let out = desk.dir.join("out");
    let save = format!("folder:{} cmd-shift-s", out.display());
    let dark = desk.after(&format!("{GRID} {swap} b b b b b {save}"));
    assert!(near(at(&dark, EDGE), [0; 3]));
    let made = image::open(out.join("Collage.jpg")).unwrap().to_rgb8();
    assert_eq!(made.dimensions(), (3000, 2000));
    let grey = |x: u32, y: u32| (made.get_pixel(x, y)[0] + 15) / 30 * 30;
    let saved = [(1300, 850), (2800, 850), (1300, 1850), (2800, 1850)];
    assert_eq!(saved.map(|(x, y)| grey(x, y)), [60, 120, 90, 150]);
    assert!(made.get_pixel(5, 5)[0] < 5);
    assert_eq!(before("2026-03-01_10-00-00_000.jpg"), original);

    // Without a folder, it goes to its own, which is only a key away.
    let there = desk.after(&format!("{GRID} enter j"));
    assert!(desk.dir.join("library/Collages/Collage.jpg").is_file());
    assert!(!near(at(&there, (277, 135)), [26; 3]));
    assert!(near(at(&there, (394, 135)), [26; 3]));

    // The next one starts with the same design. A title gives it its name.
    let titled = format!("cmd-a shift-c t O s l o enter {save}");
    let picture = desk.after(&titled);
    assert!(near(at(&picture, EDGE), [0; 3]));
    let made = image::open(out.join("Oslo.jpg")).unwrap().to_rgb8();
    let words = (1300..1700).filter(|x| made.get_pixel(*x, 1845)[0] > 200);
    assert!(words.count() > 40);
    // Nothing is replaced.
    desk.after(&titled);
    let mut files: Vec<String> = fs::read_dir(&out)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(files, ["Collage.jpg", "Oslo 2.jpg", "Oslo.jpg"]);
}

#[test]
fn photos_can_be_taken_out_of_a_collage() {
    let desk = Desk::new("collage-less");
    // Three are in two rows, the second of which is longer.
    let three = desk.after(&format!("{GRID} move:450,400 backspace"));
    assert!(near(at(&three, (980, 400)), [120; 3]));
    // Where there was space between two is now all one photo.
    assert!(near(at(&three, (580, 440)), [120; 3]));
    assert!(near(at(&three, (450, 740)), [90; 3]));
    assert!(near(at(&three, (980, 740)), [60; 3]));
    // Leaving it, all photos are as they were.
    let before = desk.after("cmd-a");
    for steps in ["cmd-a shift-c escape", "cmd-a shift-c v v v v s escape"] {
        let after = desk.after(steps);
        // Below them, Pica says that the collage was kept.
        let photos = (220..1380).flat_map(|x| (45..780).map(move |y| (x, y)));
        let other = photos.filter(|place| at(&before, *place) != at(&after, *place));
        let other = other.count();
        assert!(other < 500, "{steps}: {other} pixels aren't what they were");
    }
}

#[test]
fn the_background_is_a_color_of_a_photo_or_one_itself() {
    let desk = Desk::new("collage-page");
    // The page gets a color from a photo.
    let picked = desk.after(&format!("{GRID} i click:450,400"));
    assert!(near(at(&picked, EDGE), [150; 3]));
    assert_eq!(greys(&picked), [150, 120, 90, 60]);
    // Not if the user changes their mind.
    let not = desk.after(&format!("{GRID} i escape click:450,400"));
    assert!(near(at(&not, EDGE), [255; 3]));

    // Or it's a photo itself, and the others lie on it: three in two rows.
    let covered = format!("{GRID} click:450,400 g");
    let picture = desk.after(&covered);
    assert!(near(at(&picture, (45, 600)), [150; 3]));
    assert!(near(at(&picture, (800, 400)), [120; 3]));
    assert!(near(at(&picture, (450, 740)), [90; 3]));
    assert!(near(at(&picture, (980, 740)), [60; 3]));
    let color = desk.after(&format!("{covered} b"));
    assert!(near(at(&color, (45, 600)), [243, 238, 227]));
    assert_eq!(on_page(&color), [60, 90, 120, 150]);
}

#[test]
fn photos_have_borders_and_words_below_them() {
    let desk = Desk::new("collage-words");
    // A contact sheet has names without being asked for them.
    let sheet = desk.after(&format!("{GRID} v v"));
    let below = |picture: &RgbaImage| {
        let rows = (120..815).flat_map(|y| (60..1060).map(move |x| (x, y)));
        rows.filter(|place| near(at(picture, *place), [28; 3]))
            .count()
    };
    assert!(below(&sheet) > 100, "{}", below(&sheet));
    let without = desk.after(&format!("{GRID} v v w"));
    assert_eq!(below(&without), 0);

    // There's white around each, and more of it below. Then their names stand there.
    // Each starts with the design of the one before.
    let collages = desk.dir.join("library/Collages");
    let saved = |steps: &str| {
        let _ = fs::remove_dir_all(&collages);
        desk.after(&format!("{steps} enter"));
        let made = image::open(collages.join("Collage.jpg"));
        made.unwrap().to_rgb8()
    };
    let white = |made: &image::RgbImage, x: u32, y: u32| {
        made.get_pixel(x, y)
            .0
            .iter()
            .all(|v| (240..253).contains(v))
    };
    let made = saved(&format!("{GRID} b b b b b n 1 5 0 0 enter o"));
    assert_eq!(made.dimensions(), (1500, 1000));
    assert!(white(&made, 25, 250) && white(&made, 370, 484) && !white(&made, 370, 440));
    let size = "cmd-a shift-c n 1 5 0 0 x 1 2 0 0 enter";
    let dark = |made: &image::RgbImage| {
        let below = (200..560).flat_map(|x| (520..585).map(move |y| (x, y)));
        below
            .filter(|(x, y)| made.get_pixel(*x, *y)[0] < 120)
            .count()
    };
    let made = saved(&format!("{size} o"));
    assert_eq!(made.dimensions(), (1500, 1200));
    assert!(white(&made, 25, 250) && white(&made, 60, 560));
    assert_eq!(dark(&made), 0);
    let made = saved(&format!("{size} w w w"));
    // Fonts are thinner in some systems.
    assert!(dark(&made) > 60, "{}", dark(&made));
}

#[test]
fn a_photo_on_a_pile_is_turned_by_keys() {
    let desk = Desk::new("collage-pile");
    let pile = "cmd-a shift-c v v v v";
    // As large as it gets, one covers the page. Below the others it's still there.
    let huge = format!("{pile} click:560,480 = = = = = = = = = = = = = = f");
    let picture = desk.after(&huge);
    assert_eq!(on_page(&picture).len(), 1);
    let under = desk.after(&format!("{huge} shift-f"));
    assert!(on_page(&under).len() > 2);
    let undone = desk.after(&format!("{huge} cmd-z"));
    assert_ne!(on_page(&undone), on_page(&under));
    // Turned back, it's as before.
    let before = desk.after(&format!("{pile} click:560,480"));
    let turned = desk.after(&format!("{pile} click:560,480 ] ] ] ]"));
    let back = desk.after(&format!("{pile} click:560,480 ] ] ] ] [ [ [ ["));
    let other = |a: &RgbaImage, b: &RgbaImage| {
        let both = a.pixels().zip(b.pixels());
        both.filter(|(a, b)| a[0].abs_diff(b[0]) > 40).count()
    };
    assert!(
        other(&before, &turned) > 20_000,
        "{}",
        other(&before, &turned)
    );
    assert!(other(&before, &back) < 2_000, "{}", other(&before, &back));
}

/// Which of the photos are on the page, from the newest.
fn on_page(picture: &RgbaImage) -> Vec<u8> {
    let all = (60..1060).step_by(10);
    let all: Vec<[u8; 3]> = all
        .flat_map(|x| (90..860).step_by(10).map(move |y| at(picture, (x, y))))
        .collect();
    let there = |grey: &u8| all.iter().filter(|p| near(**p, [*grey; 3])).count() > 200;
    [60, 90, 120, 150].into_iter().filter(there).collect()
}

#[test]
fn photos_for_a_collage_are_chosen_anywhere() {
    let desk = Desk::new("collage-choose");
    let [first, second, third] = ["click:277,135", "click:394,135", "click:511,135"];
    // From an open photo, which is the first that's chosen.
    let two = format!("{first} enter shift-c {second} enter");
    assert_eq!(on_page(&desk.after(&two)), [60, 90]);
    // Nothing else is done to photos meanwhile. The row in the sidebar does it, too.
    let row = "click:60,827";
    let marked = format!("{row} {first} x 5 backspace {second} {third} {first} enter");
    assert_eq!(on_page(&desk.after(&marked)), [90, 120]);
    assert!(
        desk.marks()
            .iter()
            .all(|mark| *mark == (0, Flag::Undecided))
    );

    // They stay chosen in other views, even where there are only events.
    let around = format!("shift-c {first} v v v v v {second} enter");
    assert_eq!(on_page(&desk.after(&around)), [60, 90]);

    // A collage gets other photos, and what was done to it stays.
    let other = format!("{two} b b b b b a {first} {third} enter");
    let picture = desk.after(&other);
    assert_eq!(on_page(&picture), [90, 120]);
    let black = (60..1060).filter(|x| near(at(&picture, (*x, 480)), [0; 3]));
    assert!(black.count() > 4, "the page isn't black any more");
    assert_eq!(on_page(&desk.after(&format!("{other} cmd-z"))), [60, 90]);
    // Or it doesn't.
    let same = desk.after(&format!("{two} a {first} {third} escape"));
    assert_eq!(on_page(&same), [60, 90]);
    // Leaving that, too, nothing is chosen.
    let nothing = desk.after(&format!("{row} n {first} escape shift-c enter"));
    assert_eq!(on_page(&nothing), Vec::<u8>::new());
}

#[test]
fn a_collage_is_gone_on_with_later() {
    let desk = Desk::new("collage-later");
    let drafts = || {
        let library = Library::open(&desk.dir.join("library"), || {}).unwrap();
        let started = Instant::now();
        while !library.status().ready {
            assert!(started.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(10));
        }
        library.drafts(false)
    };
    // Looking at one isn't enough to keep it.
    desk.after("cmd-a shift-c escape");
    assert!(drafts().is_empty());

    // It's kept when it's closed, and is the same again. The page is cream then.
    let cream = [243, 238, 227];
    desk.after(&format!("{GRID} b escape"));
    let [draft] = &drafts()[..] else {
        panic!("{:?}", drafts());
    };
    assert_eq!(draft.photos.len(), 4);
    let small = image::open(draft.preview.as_ref().unwrap())
        .unwrap()
        .to_rgb8();
    assert_eq!(small.dimensions(), (512, 341));
    assert!(near(small.get_pixel(2, 2).0, cream));
    // On the page with all of them, it's the first, below its own row.
    let page = desk.after("click:60,827");
    let card = (180..430).flat_map(|x| (340..530).map(move |y| (x, y)));
    let creamy = card.filter(|place| near(at(&page, *place), cream));
    assert!(creamy.count() > 300);
    let open = "cmd-shift-c enter";
    let picture = desk.after(open);
    assert_eq!(greys(&picture), [150, 120, 90, 60]);
    assert!(near(at(&picture, EDGE), cream));
    // There's nothing to undo, and what's changed is kept in the same place. This
    // time Pica was quit, so its picture is made when it's looked for.
    let swap = "drag:450,400>980,740";
    desk.after(&format!("{open} cmd-z {swap}"));
    let after = drafts();
    assert_eq!((after.len(), after[0].id), (1, draft.id));
    assert!(after[0].changed > draft.changed && after[0].preview.is_none());
    desk.after("cmd-shift-c escape");
    assert!(drafts()[0].preview.is_some());
    // A click opens it, too.
    let picture = desk.after("cmd-shift-c click:300,440");
    assert_eq!(greys(&picture), [60, 120, 90, 150]);

    // It knows where it was saved. Another one has its own place, before it.
    desk.after(&format!("{open} enter"));
    let file = drafts()[0].file.clone().unwrap();
    assert_eq!(file.file_name().unwrap(), "Collage.jpg");
    let there = desk.after("cmd-shift-c j");
    assert!(!near(at(&there, (277, 135)), [26; 3]));
    assert!(near(at(&there, (394, 135)), [26; 3]));
    desk.after("cmd-a cmd-shift-c n b escape");
    let two = drafts();
    assert_eq!((two.len(), two[1].id), (2, draft.id));

    // One that's removed can be put back until the page is closed.
    desk.after("cmd-shift-c right backspace cmd-z escape");
    assert_eq!(drafts(), two);
    desk.after("cmd-shift-c right backspace escape cmd-z");
    let left = drafts();
    assert_eq!((left.len(), left[0].id), (1, two[0].id));
    assert!(file.is_file());
}
