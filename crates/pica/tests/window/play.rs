//! Slideshows. Photos change by hand here, and without moving, so that it's clear
//! what has to be on screen.

use super::*;

/// Plays, without any effect, and stops the clock.
const PLAY: &str = "cmd-enter e e e e space";
/// On the first card of the events.
const CARD: (u32, u32) = (380, 180);

impl Desk {
    /// The shade of grey of what's played after some steps. Nothing else is there.
    pub fn plays(&self, steps: &str) -> u8 {
        let picture = self.after(steps);
        let sides = [(20, 300), (1420, 700)].map(|place| at(&picture, place));
        assert_eq!(sides, [[0; 3]; 2], "{steps}");
        assert!(near(at(&picture, (300, 200)), [20, 40, 160]), "{steps}");
        let [grey, ..] = at(&picture, (1100, 200));
        assert!(near(at(&picture, (1100, 700)), [grey; 3]), "{steps}");
        // Shades are 30 apart.
        (grey + 15) / 30 * 30
    }
}

#[test]
fn an_event_plays_in_the_order_it_happened() {
    let desk = Desk::new("play");
    // From 1 to 4 March, and then again from the start.
    assert_eq!(desk.plays(PLAY), 150);
    assert_eq!(desk.plays("cmd-enter space right"), 120);
    assert_eq!(desk.plays("cmd-enter space left"), 60);
    assert_eq!(desk.plays("cmd-enter space left right"), 150);
    // The effect was remembered, so this goes back from cut to Ken Burns, which moves.
    let moved = desk.after("cmd-enter space shift-e shift-e shift-e left");
    assert!(near(at(&moved, (20, 300)), [20, 40, 160]));
    // From the card of the event, and back to it.
    desk.after("cmd-enter e e e");
    assert_eq!(desk.plays("v v cmd-enter space right"), 120);
    let (before, after) = (
        desk.after("right"),
        desk.after("right cmd-enter right escape"),
    );
    let both = before.pixels().zip(after.pixels());
    let other = both.filter(|(a, b)| a != b).count();
    assert!(other < 2000, "{other} pixels aren't what they were");
    assert!(at(&after, CARD)[0] > 50 && near(at(&after, (800, 600)), [26; 3]));
}

#[test]
fn selected_photos_and_highlights_play_by_themselves() {
    let desk = Desk::new("play-some");
    // The two newest: the older one first, then the other, and again.
    let two = "right left left left shift-right";
    assert_eq!(desk.plays(&format!("{two} {PLAY}")), 90);
    assert_eq!(desk.plays(&format!("{two} cmd-enter space right")), 60);
    assert_eq!(
        desk.plays(&format!("{two} cmd-enter space right right")),
        90
    );
    // They're still selected afterwards.
    desk.after(&format!("{two} cmd-enter space right escape 3"));
    let stars = |desk: &Desk| -> Vec<u8> { desk.marks().iter().map(|mark| mark.0).collect() };
    assert_eq!(stars(&desk), [3, 3, 0, 0]);
    // One with stars, one picked, and one with stars that's rejected: the
    // highlights are the first two. Rejected ones are left out anyway.
    desk.after("right left left left right x p");
    let marks = desk.marks();
    assert_eq!(marks[1..3], [(3, Flag::Reject), (0, Flag::Pick)]);
    let highlights = "right left left left cmd-enter space move:700,300 click:Highlights";
    assert_eq!(desk.plays(highlights), 60);
    assert_eq!(desk.plays(&format!("{highlights} right")), 120);
    assert_eq!(desk.plays(&format!("{highlights} right right")), 60);
    assert_eq!(desk.plays("cmd-enter space left left"), 120);
}

#[test]
fn photos_can_be_judged_and_opened_from_a_slideshow() {
    let desk = Desk::new("play-judge");
    // From the open photo on. Rejecting one goes to the next.
    desk.after("right right right right enter cmd-enter space p right 4 right x 5 escape");
    let marks = desk.marks();
    // That's 1 March picked, 2 March with stars, 3 March rejected, 4 March with stars.
    let wanted = [
        (5, Flag::Undecided),
        (0, Flag::Reject),
        (4, Flag::Undecided),
        (0, Flag::Pick),
    ];
    assert_eq!(marks, wanted);
    // The photo it was at is open now, or opens with enter.
    for (steps, stars) in [
        (
            "right right right right enter cmd-enter space right escape 1",
            [5, 0, 1, 0],
        ),
        ("cmd-enter space enter 2", [5, 0, 1, 2]),
        // From the grid, it's selected.
        ("cmd-enter space left escape 3", [3, 0, 1, 2]),
    ] {
        desk.after(steps);
        let marks = desk.marks();
        assert_eq!(
            marks.iter().map(|m| m.0).collect::<Vec<_>>(),
            stars,
            "{steps}"
        );
    }
}

#[test]
fn controls_are_only_there_when_needed() {
    let desk = Desk::new("play-controls");
    let bar = |picture: &RgbaImage| near(at(picture, (480, 799)), [26; 3]);
    // They come with the mouse. Long after that, they're gone, until it moves again.
    let wait = "move:10,10 wait:3.2";
    assert!(bar(&desk.after("cmd-enter move:300,300")));
    assert!(!bar(&desk.after(&format!("cmd-enter {wait}"))));
    assert!(bar(&desk.after(&format!("cmd-enter {wait} move:300,300"))));
    // They stay while the mouse is on them.
    let held = "cmd-enter move:720,820 wait:3.2";
    assert!(bar(&desk.after(held)));
}

#[test]
fn a_library_plays_event_by_event_from_the_newest() {
    let desk = Desk::new("play-all");
    let photos = desk.dir.join("photos");
    for (from, to) in [("03-02", "01-02"), ("03-01", "01-01")] {
        let name = |day: &str| photos.join(format!("2026-{day}_10-00-00_000.jpg"));
        fs::rename(name(from), name(to)).unwrap();
    }
    // 3 and 4 March, then 1 and 2 January.
    assert_eq!(desk.plays(PLAY), 90);
    for (steps, shade) in [("right", 60), ("right right", 150), ("left", 120)] {
        assert_eq!(desk.plays(&format!("cmd-enter space {steps}")), shade);
    }
    // From the selected photo.
    let last = "right right right right";
    assert_eq!(desk.plays(&format!("{last} cmd-enter space")), 150);
    // The other way round, January is before March, and days are in order anyway.
    assert_eq!(desk.plays("o cmd-enter space"), 150);
    for (steps, shade) in [("right", 120), ("right right", 90), ("left", 60)] {
        assert_eq!(desk.plays(&format!("cmd-enter space {steps}")), shade);
    }
}

#[test]
fn photos_stand_in_a_row_until_another_effect_is_chosen() {
    let desk = Desk::new("play-row");
    // The lower right of the one that's up, of those beside it, and of the corners.
    let look = |steps: &str| {
        let picture = desk.after(steps);
        [(850, 600), (1180, 600), (290, 600), (20, 20), (1420, 20)].map(|place| at(&picture, place))
    };
    let [middle, right, left, corners @ ..] = look("cmd-enter space e e e e e e e e e");
    assert!(near(middle, [150; 3]), "{middle:?}");
    assert_eq!(corners, [[0; 3]; 2]);
    // They're the second photo and the last one, in less light.
    for (side, grey) in [(right, 120), (left, 60)] {
        let is_dimmed = side[0] > grey / 2 && side[0] < grey - 5;
        assert!(is_dimmed && near(side, [side[0]; 3]), "{side:?} {grey}");
    }
    // It's remembered, and the next one takes its place.
    let [middle, right, ..] = look("cmd-enter space right");
    assert!(
        near(middle, [120; 3]) && right[0] < 90,
        "{middle:?} {right:?}"
    );
    assert_eq!(desk.plays("cmd-enter space shift-e right"), 120);
}

#[test]
fn a_wall_of_photos_is_seen_from_afar() {
    let desk = Desk::new("play-wall");
    let stars = |desk: &Desk| -> Vec<u8> { desk.marks().iter().map(|mark| mark.0).collect() };
    // Two rows of two: 1 and 2 March, and below them 4 and 3 March.
    let places = [(400, 230), (1040, 230), (1040, 670), (400, 670)];
    let blue = |color: [u8; 3]| color[2] > 100 && color[0].max(color[1]) < 60;
    desk.after("cmd-enter space move:700,300 click:In_Space click:Photo_Wall");
    let afar = desk.after("cmd-enter space w");
    let of = |picture: &RgbaImage| {
        let there = |x: u32, y: u32| blue(at(picture, (x, y)));
        // Each of them is blue at its top left.
        let row = |y| {
            (1..1440)
                .filter(|x| there(*x, y) && !there(x - 1, y))
                .count()
        };
        [row(130), row(550)]
    };
    assert_eq!(of(&afar), [2, 2]);
    // The controls are only there for who looks for them.
    let bar = |picture: &RgbaImage| near(at(picture, (480, 799)), [26; 3]);
    assert!(!bar(&afar) && !bar(&desk.after("cmd-enter space w move:700,300")));
    assert!(bar(&desk.after("cmd-enter space w move:700,860")));

    // With the keys, one to the right and one down. What's up then gets the stars.
    desk.after("cmd-enter space w right down enter 4");
    assert_eq!(stars(&desk), [0, 4, 0, 0]);
    // With the mouse, and the wall leans when it comes.
    for (place, (x, y)) in places.into_iter().enumerate() {
        let star = place + 1;
        desk.after(&format!(
            "cmd-enter space click:720,450 click:{x},{y} {star}"
        ));
    }
    assert_eq!(stars(&desk), [4, 3, 2, 1]);
    // Escape goes back to the photo first, and only then out of the show.
    let up = desk.after("cmd-enter space w right escape 5");
    assert!(of(&up) != [2, 2] && blue(at(&up, (300, 200))));
    assert_eq!(stars(&desk), [4, 3, 2, 5]);
    let out = desk.after("cmd-enter space w escape escape");
    assert!(near(at(&out, (800, 600)), [26; 3]));
}

#[test]
fn photos_of_the_grid_hang_on_a_wall_to_look_around() {
    let desk = Desk::new("play-long-wall");
    let stars = |desk: &Desk| -> Vec<u8> { desk.marks().iter().map(|mark| mark.0).collect() };
    let blue = |color: [u8; 3]| color[2] > 100 && color[0].max(color[1]) < 60;
    let is_grid = |picture: &RgbaImage| near(at(picture, (800, 600)), [26; 3]);
    // Two rows of two, in the order of the grid: down, and then to the right.
    let places = [(478, 250), (478, 580), (962, 250), (962, 580)];
    let is_wall = |picture: &RgbaImage| {
        // Each of them is blue at its top left, and the lower ones are seen in the floor.
        let left = places.map(|(x, y)| blue(at(picture, (x - 120, y - 60))));
        let [floor, _, blue] = at(picture, (962, 760));
        left == [true; 4] && (12..80).contains(&floor) && floor == blue
    };
    assert!(is_wall(&desk.after("click:3D_Wall")));
    // A click opens one, and it's there until the wall comes back, and then the grid.
    let up = desk.after("shift-w click:962,580 4");
    assert!(!is_wall(&up) && blue(at(&up, (300, 200))));
    assert_eq!(stars(&desk), [0, 0, 0, 4]);
    assert!(is_wall(&desk.after("shift-w click:962,580 escape")));
    assert!(is_grid(&desk.after("shift-w click:962,580 escape escape")));
    // The one that the mouse is on gets what the keys say, and nothing has to be opened.
    desk.after("shift-w move:478,580 3");
    assert_eq!(stars(&desk), [0, 3, 0, 4]);
    // With the keys, and that one is chosen in the grid afterwards.
    assert!(is_grid(&desk.after("shift-w right escape 1")));
    assert_eq!(stars(&desk), [0, 3, 1, 4]);
    desk.after("shift-w end home down up 2");
    assert_eq!(stars(&desk), [2, 3, 1, 4]);
    // The other wall is as good for that, and is remembered.
    let first = |picture: &RgbaImage| (0..1440).find(|x| blue(at(picture, (*x, 130))));
    let other = desk.after("shift-w move:700,860 click:Photo_Wall");
    assert!(first(&other) < Some(120), "{:?}", first(&other));
    assert_eq!(first(&desk.after("shift-w")), first(&other));
    // Slideshows are still what they were.
    assert_eq!(desk.plays(PLAY), 150);
}

#[test]
fn a_change_of_all_the_screen_is_chosen_by_what_it_is_like() {
    let desk = Desk::new("play-mix");
    // The middle of a photo, and what's to both sides of it.
    let look = |steps: &str| {
        let picture = desk.after(steps);
        [(1100, 200), (1420, 700), (300, 200)].map(|place| at(&picture, place))
    };
    // It only shows what it does if it's playing.
    let choose = "move:700,300 click:Fluid click:Melt";
    let [grey, beside, blue] = look(&format!("cmd-enter space {choose}"));
    assert!(
        near(grey, [150; 3]) && near(blue, [20, 40, 160]),
        "{grey:?} {blue:?}"
    );
    // Photos are three units wide and two high, which almost fills the screen.
    assert!(near(beside, [150; 3]), "{beside:?}");
    let [grey, ..] = look("cmd-enter space right");
    assert!(near(grey, [120; 3]), "{grey:?}");
    // Going to the next one of them goes there by itself, and back again.
    let [grey, ..] = look("cmd-enter e space wait:1");
    assert!(near(grey, [120; 3]), "{grey:?}");
    let [grey, ..] = look("cmd-enter space shift-e shift-e left");
    assert!(near(grey, [60; 3]), "{grey:?}");
}

#[test]
fn photos_have_depth_if_the_user_gets_a_model() {
    let desk = Desk::new("play-depth");
    // Where the blue part of the photo ends, and the lighter one begins that's nearer.
    let edge = |steps: &str| {
        let picture = desk.after(steps);
        let is_blue = |x: &u32| {
            let [red, _, blue] = at(&picture, (*x, 300));
            blue > red.saturating_add(40)
        };
        (200..1400).filter(is_blue).max().unwrap()
    };
    let flat = edge(&format!("{PLAY} move:1300,300 wait:1.5"));
    assert_eq!(edge("cmd-enter space move:100,300 wait:1.5"), flat);
    // It asks first, and waits for the answer. No means no.
    let asked = desk.after("cmd-enter space d");
    assert!(near(at(&asked, (720, 400)), [0x24; 3]), "no question");
    assert_eq!(edge("cmd-enter space d escape wait:1.5"), flat);
    let deep = edge("cmd-enter space d enter wait:2 move:1300,300 wait:2");
    // From the left, more of what's behind it can be seen.
    let left = edge("cmd-enter space move:100,300 wait:2");
    assert!(left > deep + 20, "{left} and {deep}, {flat} if flat");
    // Not for photos that turn in space, and not after it's turned off.
    let off = edge("cmd-enter space d wait:2 move:1300,300 wait:1");
    assert_eq!(off, flat);
}

#[test]
fn a_photo_is_seen_in_perspective() {
    let desk = Desk::new("play-perspective");
    // Where the blue part ends, as above.
    let edge = |steps: &str| {
        let picture = desk.after(steps);
        let is_blue = |x: &u32| {
            let [red, _, blue] = at(&picture, (*x, 300));
            blue > red.saturating_add(40)
        };
        (200..1400).filter(is_blue).max().unwrap()
    };
    // It asks first, and no means that nothing changes.
    let choose = "cmd-enter space move:700,300 click:In_Space click:3D_Perspective";
    let asked = desk.after(choose);
    assert!(near(at(&asked, (720, 400)), [0x24; 3]), "no question");
    let flat = edge("cmd-enter space wait:1");
    assert_eq!(
        edge(&format!("{choose} escape move:100,300 wait:1.5")),
        flat
    );
    // Nobody is asked on the way to other effects.
    let passed = desk.after("cmd-enter space e e e e e e wait:1");
    assert!(blue_and_grey(&passed), "a question, or not a photo");
    desk.after("cmd-enter space shift-e shift-e shift-e shift-e shift-e shift-e");

    let right = edge(&format!("{choose} enter wait:2 move:1300,300 wait:2"));
    let left = edge("cmd-enter space move:100,300 wait:2");
    assert!(left > right + 50, "{left} and {right}, {flat} if flat");
    // It has nothing to turn off.
    let still = edge("cmd-enter space d move:100,300 wait:2");
    assert!(still.abs_diff(left) < 10, "{still} and {left}");
}

/// Whether a photo is up, and nothing in front of it.
fn blue_and_grey(picture: &RgbaImage) -> bool {
    let [red, green, blue] = at(picture, (1000, 450));
    red == green && green == blue && near(at(picture, (400, 250)), [20, 40, 160])
}
