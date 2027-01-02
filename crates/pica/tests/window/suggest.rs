//! Cleaning up, what to pick, and suggested albums.

use super::*;
use pica_library::{HAS_VISION, OWN};

/// The mark of what could go, on the second photo of the first two groups.
const MARKS: [(u32, u32); 2] = [(492, 108), (492, 337)];

/// Colored blocks, seen from a bit further along.
fn scene(path: &Path, color: [u8; 3], kind: u32, across: u32) {
    let block = |x: u32, y: u32| {
        let n = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)).wrapping_add(kind * 77);
        (n ^ (n >> 13)).wrapping_mul(1_274_126_177) >> 24
    };
    let mut noise = kind * 1000 + across + 1;
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let light = block((x + across) / 120, y / 120) / 2 + 120 + (noise >> 28);
        Rgb(color.map(|c| (u32::from(c) * light / 255) as u8))
    });
    picture.save(path).unwrap();
}

impl Desk {
    /// An empty folder, and what it takes to look at photos. On a Mac, that's nothing.
    fn seeing(name: &str) -> (Self, PathBuf) {
        let (desk, photos) = Self::empty(name);
        desk.see();
        (desk, photos)
    }

    fn see(&self) {
        let models = self.dir.join("library/models");
        if !HAS_VISION {
            fs::create_dir_all(&models).unwrap();
            fs::write(models.join("pretend"), "").unwrap();
        }
    }

    /// How many photos are rejected, and how many are picked.
    fn decided(&self, count: usize) -> (usize, usize) {
        let library = self.remembers(count);
        let photos = library.view().photos.clone();
        let of = |flag| {
            let marks = photos.iter().map(|photo| library.marks().get(*photo));
            marks.filter(|mark| mark.flag() == flag).count()
        };
        (of(Flag::Reject), of(Flag::Pick))
    }
}

fn is_orange([r, g, b]: [u8; 3]) -> bool {
    r > 220 && (130..190).contains(&g) && b < 110
}

/// Whether the first two groups have something that could go.
fn marked(picture: &RgbaImage) -> [bool; 2] {
    // Next to the minus.
    MARKS.map(|(x, y)| is_orange(at(picture, (x, y + 5))))
}

#[test]
fn similar_shots_are_cleaned_up_one_group_after_another() {
    let (desk, photos) = Desk::seeing("clean-up");
    for (day, color) in [(1, [230, 90, 70]), (2, [80, 190, 90]), (3, [80, 110, 230])] {
        for shot in 0..2 {
            let name = format!("2026-04-0{day}_10-00-0{}_000.jpg", shot * 4);
            scene(&photos.join(name), color, day, shot * 9);
        }
    }
    let open = "shift-x";
    let seen = desk.after(open);
    assert_eq!(marked(&seen), [true; 2]);
    // The suggestion is only that until the user agrees.
    assert_eq!(desk.decided(6), (0, 0));
    // The first ⇧X selects a group, and the second one rejects what's suggested in
    // it. The others stay.
    let seen = desk.after(&format!("{open} shift-x"));
    assert_eq!(marked(&seen), [true; 2]);
    assert_eq!(desk.decided(6), (0, 0));
    let seen = desk.after(&format!("{open} shift-x shift-x"));
    assert_eq!(marked(&seen), [false, true]);
    assert_eq!(desk.decided(6), (1, 0));
    // That one is dealt with, so the next group comes first now. It stays, unlike
    // the last one, which goes without a second question.
    let seen = desk.after(&format!("{open} shift-x k x"));
    assert_eq!(marked(&seen), [false; 2]);
    assert_eq!(desk.decided(6), (2, 0));
    let nothing = desk.after(open);
    assert_eq!(marked(&nothing), [false; 2]);
    assert!(near(at(&nothing, (300, 200)), [26; 3]), "an empty page");
    // One step back from there is the folder it was about.
    let out = desk.after(&format!("{open} escape"));
    assert!(!near(at(&out, (300, 110)), [26; 3]));
}

#[test]
#[cfg(not(target_os = "macos"))]
fn the_model_is_asked_for_before_anything_is_suggested() {
    let (desk, photos) = Desk::empty("clean-first");
    for shot in 0..2 {
        let name = format!("2026-04-01_10-00-0{}_000.jpg", shot * 4);
        scene(&photos.join(name), [230, 90, 70], 1, shot * 9);
    }
    let models = desk.dir.join("library/models");
    for open in ["shift-x", "alt-shift-p", "shift-b"] {
        let no = desk.after(&format!("{open} escape"));
        assert!(!models.exists(), "{open}");
        // The photos are still there.
        assert!(!near(at(&no, (300, 110)), [26; 3]), "{open}");
    }
    // After a yes, it's what was asked for.
    assert!(marked(&desk.after("shift-x enter"))[0]);
    assert!(models.exists());
    assert!(marked(&desk.after("shift-x"))[0]);
}

/// How much is written in white and in orange in an area.
fn written(picture: &RgbaImage, left: u32, top: u32, width: u32, height: u32) -> (usize, usize) {
    let spots = (top..top + height).flat_map(|y| (left..left + width).map(move |x| (x, y)));
    let colors: Vec<[u8; 3]> = spots.map(|spot| at(picture, spot)).collect();
    let white = colors.iter().filter(|color| color.iter().all(|c| *c > 190));
    // Thin letters are never all orange, and only have a tint of it.
    let tinted = |[r, g, b]: [u8; 3]| r > 120 && r > g.saturating_add(r / 5) && g > b + 20;
    let orange = colors.iter().filter(|color| tinted(**color));
    (white.count(), orange.count())
}

#[test]
fn photos_that_could_go_say_why() {
    let (desk, photos) = Desk::seeing("clean-why");
    let at_day = |day: u32| photos.join(format!("2026-04-0{day}_10-00-00_000.jpg"));
    let save = |picture: image::DynamicImage, name: &str| {
        picture.to_rgb8().save(photos.join(name)).unwrap();
    };
    for (day, color) in [(1, [230, 60, 50]), (2, [40, 190, 60])] {
        scene(&at_day(day), color, day, 0);
        let picture = image::open(at_day(day)).unwrap();
        let small = picture.resize(600, 400, image::imageops::FilterType::Triangle);
        save(small, &format!("sent {day}.png"));
    }
    scene(&at_day(3), [200, 180, 160], 3, 0);
    save(
        image::open(at_day(3)).unwrap().blur(25.0),
        "2026-04-03_10-00-00_000.jpg",
    );

    // Two groups, each with one that stays and one that's smaller.
    let doubles = desk.after("shift-x");
    for top in [98, 327] {
        for left in [225, 505] {
            let (white, _) = written(&doubles, left, top, 90, 22);
            assert!(white > 60, "{left} {top}: {white}");
            // Nothing is said anywhere else.
            assert_eq!(written(&doubles, left, top + 30, 90, 90), (0, 0));
        }
    }
    // The blurry one has no mark, but it says so.
    let blurry = desk.after("shift-x tab");
    assert!(written(&blurry, 225, 98, 50, 22).0 > 40);

    // The same when they're open: "Could go" is orange, "Stays" is not.
    let first = "shift-x right left left left left enter";
    let stays = written(&desk.after(first), 36, 77, 300, 20);
    // Letters are thinner elsewhere.
    let words = if cfg!(target_os = "linux") { 20 } else { 200 };
    assert!(stays.0 > words && stays.1 == 0, "{stays:?}");
    let other = desk.after(&format!("{first} right"));
    let goes = written(&other, 36, 77, 300, 20);
    assert!(goes.0 > words && goes.1 > words / 10, "{goes:?}");
    // Anywhere else, nothing is suggested.
    let elsewhere = written(&desk.after("home right enter"), 36, 77, 300, 20);
    assert_eq!(elsewhere, (0, 0));

    // A comparison is with what it was compared with, and not with the next one.
    let green = |picture: &RgbaImage, x: u32| {
        let [r, g, _] = at(picture, (x, 430));
        g > r
    };
    for compare in ["c", "click:120,87"] {
        let both = desk.after(&format!("{first} right {compare}"));
        assert_eq!(green(&both, 300), green(&both, 1100), "{compare}");
        // Each of them says what it was found to be.
        let sides = [20, 740].map(|left| written(&both, left, 50, 120, 30));
        let (white, orange) = (sides[0].0, sides[1].1);
        assert!(white > words.min(40) && orange >= words / 10, "{sides:?}");
    }
    assert_eq!(desk.decided(5), (0, 0));
}

#[test]
fn everything_is_looked_at_once_the_user_asks() {
    /// More than Pica looks at without a question, also once it has seen those on screen.
    const MANY: u32 = 620;
    let (desk, photos) = Desk::seeing("clean-many");
    std::thread::scope(|scope| {
        for part in 0..6 {
            let photos = &photos;
            scope.spawn(move || {
                for photo in (part..MANY).step_by(6) {
                    // Two shots of the same thing are the oldest, and never on screen: what is
                    // may be looked at without a question.
                    let (hour, minute) = (photo / 60, photo % 60);
                    let (day, second, kind, across) = match photo {
                        0 => (1, 0, 9000, 0),
                        1 => (1, 4, 9000, 9),
                        _ => (2, 0, photo, 0),
                    };
                    let minute = if day == 1 { 0 } else { minute };
                    let name = format!("2026-04-0{day}_{hour:02}-{minute:02}-0{second}_000.jpg");
                    scene(&photos.join(name), [230, 160, 120], kind, across);
                }
            });
        }
    });
    // In the library, all of them get a preview, wherever the user has been. Only those
    // that have one count.
    desk.after("cmd-k");
    let library = desk.remembers(MANY as usize);
    let started = Instant::now();
    while library.thumbs().count_missing(&library.view().photos) > 0 {
        assert!(started.elapsed() < Duration::from_secs(60), "no previews");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(library);
    let first = desk.after("shift-x");
    assert_eq!(marked(&first), [false; 2]);
    assert!(near(at(&first, (300, 400)), [26; 3]), "an empty page");
    assert!(marked(&desk.after("shift-x l"))[0]);
}

#[test]
fn everything_suggested_goes_or_comes_back_at_once() {
    let (desk, photos) = Desk::seeing("clean-all");
    for day in 1..=3 {
        for shot in 0..2 {
            let name = format!("2026-04-0{day}_10-00-0{}_000.jpg", shot * 4);
            scene(&photos.join(name), [200, 160, 120], day, shot * 9);
        }
    }
    let open = "shift-x";
    let seen = desk.after(&format!("{open} cmd-shift-x"));
    assert_eq!(marked(&seen), [false; 2]);
    assert_eq!(desk.decided(6), (3, 0));
    fs::remove_dir_all(desk.dir.join("library")).unwrap();
    desk.see();
    let seen = desk.after(&format!("{open} cmd-shift-x cmd-z"));
    assert_eq!(marked(&seen), [true; 2]);
    assert_eq!(desk.decided(6), (0, 0));
    // The same for one that should stay.
    let seen = desk.after(&format!("{open} shift-x k cmd-z escape"));
    assert_eq!(marked(&seen), [true; 2]);
    assert_eq!(marked(&desk.after(open)), [true; 2]);
    // A comparison shows both, not only what could go.
    let both = desk.after(&format!("{open} shift-x c"));
    let sides = [(300, 450), (1100, 450)].map(|place| at(&both, place));
    assert!(sides.iter().all(|color| color[0] > 60), "{sides:?}");
}

#[test]
fn extra_copies_go_to_the_trash_after_a_question() {
    let (desk, photos) = Desk::seeing("clean-copies");
    let ours = |day: u32| format!("2026-04-0{day}_pica-{}.jpg", std::process::id());
    fs::create_dir(photos.join("backup")).unwrap();
    for day in 1..=2 {
        scene(&photos.join(ours(day)), [200, 160, 120], day, 0);
        fs::copy(
            photos.join(ours(day)),
            photos.join("backup").join(ours(day)),
        )
        .unwrap();
    }
    let bin = Bin::of(&desk);
    let places = || {
        let count = |is_there: &dyn Fn(String) -> bool| {
            let days = (1..=2).filter(|day| is_there(ours(*day)));
            days.count()
        };
        [
            count(&|name| photos.join(name).exists()),
            count(&|name| photos.join("backup").join(name).exists()),
            count(&|name| bin.find(&name).is_some()),
        ]
    };
    let ask = "shift-x cmd-shift-backspace";
    desk.after(&format!("{ask} escape"));
    assert_eq!(places(), [2, 2, 0]);
    desk.after(&format!("{ask} enter cmd-z"));
    assert_eq!(places(), [2, 2, 0]);
    // Only of the one that's selected.
    desk.after("shift-x right cmd-shift-backspace enter");
    let one = places();
    desk.after(&format!("{ask} enter"));
    let all = places();
    (1..=2).for_each(|day| bin.empty(&ours(day)));
    assert_eq!((one, all), ([2, 1, 1], [2, 0, 2]));
    // Nobody has rejected the photos.
    assert_eq!(desk.decided(2), (0, 0));
}

/// The photos of a long day.
const PHOTOS: u32 = 48;

fn a_day_in_lisbon(name: &str) -> (Desk, PathBuf) {
    let (desk, photos) = Desk::seeing(name);
    let folder = photos.join("Lisbon");
    fs::create_dir(&folder).unwrap();
    for shot in 0..PHOTOS {
        let (hour, minute) = (9 + shot / 6, shot % 6 * 10);
        let name = format!("2026-04-01_{hour:02}-{minute:02}-00_000.jpg");
        scene(&folder.join(name), [230, 90, 70], shot + 1, 0);
    }
    (desk, folder)
}

/// Pica's own albums.
fn albums(desk: &Desk) -> Vec<(String, u32)> {
    let albums = desk.remembers(PHOTOS as usize).albums()(OWN).unwrap();
    let mut albums: Vec<_> = albums.into_iter().map(|a| (a.name, a.photos)).collect();
    albums.sort();
    albums
}

/// Whether there's an album at the beginning of a page.
fn has_card(picture: &RgbaImage) -> bool {
    at(picture, (320, 150))[0] > 60
}

#[test]
fn an_album_is_not_suggested_again_after_a_no() {
    let (desk, _) = a_day_in_lisbon("no-idea");
    let open = "shift-b";
    assert!(has_card(&desk.after(open)));
    // After all.
    let again = format!("{open} click:320,150 backspace cmd-z");
    assert!(has_card(&desk.after(&again)));
    // It doesn't come back a bit later either.
    let no = format!("{open} double:320,150 backspace");
    assert!(!has_card(&desk.after(&no)));
    assert!(!has_card(&desk.after(open)));
    assert!(albums(&desk).is_empty());
}

#[test]
fn a_suggested_album_can_be_saved_and_changed() {
    let (desk, folder) = a_day_in_lisbon("ideas");
    // All of it, under another name.
    let open = "shift-b double:320,150";
    let saved = desk.after(&format!("{open} tab b O p o r t o enter"));
    assert_eq!(albums(&desk), [("Oporto".into(), PHOTOS)]);
    // It isn't suggested any more, and has a place in the sidebar instead.
    assert!(!has_card(&saved));
    let album = "cmd-0 click:60,109 double:320,150";
    assert!(has_card(&desk.after(album)));
    let fewer = "right right right shift-right backspace";
    desk.after(&format!("{album} {fewer}"));
    assert_eq!(albums(&desk), [("Oporto".into(), PHOTOS - 2)]);
    // The photos are all still there, also in the library.
    let files = fs::read_dir(folder).unwrap().count();
    assert_eq!(files, PHOTOS as usize);
    // Another one, from what's selected.
    let select = "home right shift-right b";
    desk.after(&format!("{select} T w o enter"));
    let both = [("Oporto".into(), PHOTOS - 2), ("Two".into(), 2)];
    assert_eq!(albums(&desk), both);
}

#[test]
fn the_best_are_picked_once_the_user_says_so() {
    let (desk, _) = a_day_in_lisbon("picks");
    let all = PHOTOS as usize;
    let suggest = "cmd-shift-p";
    desk.after(suggest);
    assert_eq!(desk.decided(all), (0, 0));
    // The same key picks them, or the button. Many of these photos look alike.
    desk.after(&format!("{suggest} {suggest} cmd-z"));
    assert_eq!(desk.decided(all), (0, 0));
    desk.after(&format!("{suggest} {suggest} {suggest}"));
    let best = desk.decided(all);
    assert!(best.0 == 0 && (10..=27).contains(&best.1), "{best:?}");
    desk.after("cmd-a u");
    assert_eq!(desk.decided(all), (0, 0));
    desk.after("click:60,313 click:1318,874");
    assert_eq!(desk.decided(all), best);

    // Of what's selected, and only those that are shown.
    desk.after(&format!(
        "cmd-a u escape home right shift-right shift-right {suggest} {suggest}"
    ));
    let (rejected, few) = desk.decided(all);
    assert!(rejected == 0 && (1..=3).contains(&few), "{few}");
    // One that's rejected there is gone, and another may be the best of what's left.
    desk.after("cmd-a u");
    desk.after(&format!("{suggest} home right x wait:1 {suggest}"));
    let (rejected, picked) = desk.decided(all);
    assert_eq!(rejected, 1);
    assert!((10..=27).contains(&picked), "{picked}");
}

/// Two shots of the same thing on each of three days, and another photo on a fourth.
fn two_of_each(name: &str) -> Desk {
    let (desk, photos) = Desk::seeing(name);
    for (day, shots) in [(1, 2), (2, 2), (3, 2), (4, 1)] {
        for shot in 0..shots {
            let name = format!("2026-04-0{day}_10-00-0{}_000.jpg", shot * 4);
            scene(&photos.join(name), [60, 90, 200], day, shot * 9);
        }
    }
    desk
}

#[test]
fn what_pica_would_do_is_a_filter_in_every_view() {
    let desk = two_of_each("auto-views");
    let apart = "cmd-, click:stacks enter";
    let decides = |keys: &str, wanted| {
        desk.after(&format!("{apart} {keys}"));
        assert_eq!(desk.decided(7), wanted, "{keys}");
        fs::remove_dir_all(desk.dir.join("library")).unwrap();
        desk.see();
    };
    for view in ["", "v", "v v v"] {
        decides(&format!("{view} alt-shift-x cmd-a x"), (3, 0));
        decides(&format!("{view} alt-shift-p cmd-a p"), (0, 4));
    }
    // Once more, and it's off.
    decides("alt-shift-p alt-shift-p cmd-a p", (0, 7));
    // One of the two at a time, and no others with them.
    decides("alt-shift-x alt-shift-p cmd-a p", (0, 4));
    decides("alt-p alt-shift-x cmd-a x", (3, 0));
    decides("alt-shift-x alt-p cmd-a x", (0, 0));
}

#[test]
fn what_could_go_is_decided_one_by_one_or_at_once() {
    let desk = two_of_each("auto-rejects");
    let all = "cmd-shift-x cmd-shift-x";
    // Those in stacks are shown, too.
    desk.after("cmd-shift-x");
    assert_eq!(desk.decided(7), (0, 0));
    desk.after(all);
    assert_eq!(desk.decided(7), (3, 0));
    // They're no longer there, and come back.
    let places = [278, 395, 512, 629].map(|x| (x, 97));
    let shown = |picture: &RgbaImage| {
        let there = places.map(|place| !near(at(picture, place), [26; 3]));
        there.iter().filter(|there| **there).count()
    };
    assert_eq!(shown(&desk.after("cmd-shift-x")), 0);
    desk.after("cmd-, click:stacks enter cmd-a u");
    assert_eq!(shown(&desk.after("cmd-shift-x")), 3);
    assert_eq!(shown(&desk.after(&format!("{all} cmd-z"))), 3);
    assert_eq!(desk.decided(7), (0, 0));
    // One goes and one stays, which is never asked again.
    let seen = desk.after("cmd-shift-x right left left left x k wait:1");
    assert_eq!(shown(&seen), 1);
    assert_eq!(desk.decided(7), (1, 0));
    desk.after(all);
    assert_eq!(desk.decided(7), (2, 0));
}

/// How much is drawn in the colors of a pick and of a reject.
fn prompted(picture: &RgbaImage) -> (usize, usize) {
    let spots = (40..840).flat_map(|y| (222..1380).map(move |x| (x, y)));
    spots.fold((0, 0), |(picks, rejects), spot| {
        let color = at(picture, spot);
        let is_green = near(color, [0x34, 0xc7, 0x59]);
        (
            picks + usize::from(is_green),
            rejects + usize::from(is_orange(color)),
        )
    })
}

#[test]
fn a_photo_says_what_pica_would_do_with_it() {
    let desk = two_of_each("prompts");
    desk.after("v cmd-, click:stacks enter");
    // One that there's only one of, and two of the same.
    let [single, worse, best] = [340, 628, 949].map(|x| format!("move:{x},180"));
    let agree = |x: u32| format!("click:{x},268");
    let seen = |steps: &str| prompted(&desk.after(steps));
    assert_eq!(seen(&single), (0, 0));
    let (picks, rejects) = seen(&worse);
    assert!(picks == 0 && rejects > 1000, "{picks} {rejects}");
    let (picks, rejects) = seen(&best);
    assert!(picks > 1000 && rejects == 0, "{picks} {rejects}");
    // Only as long as the mouse is there, or if it's the one that's selected.
    let select = "right left left left left";
    assert_eq!(seen(&format!("{worse} move:800,800")), (0, 0));
    let (picks, rejects) = seen(&format!("{worse} {select}"));
    assert!(
        picks + rejects > 50 && picks + rejects < 1000,
        "{picks} {rejects}"
    );

    // Nothing happens before a click, and then only to this one.
    assert_eq!(desk.decided(7), (0, 0));
    desk.after(&format!("{best} {}", agree(949)));
    assert_eq!(desk.decided(7), (0, 1));
    desk.after(&format!("{worse} {}", agree(628)));
    assert_eq!(desk.decided(7), (1, 1));
    desk.after(&format!("{worse} {} cmd-a u", agree(628)));
    // It can also stay, and then that isn't said again.
    desk.after(&format!("{worse} {}", agree(725)));
    assert_eq!((desk.decided(7), seen(&worse)), ((0, 0), (0, 0)));

    // Without any of that.
    fs::remove_dir_all(desk.dir.join("library")).unwrap();
    desk.see();
    let off = "click:prompts click:stacks";
    desk.after(&format!("v cmd-, {off} enter"));
    assert_eq!((seen(&best), seen(select)), ((0, 0), (0, 0)));
}
