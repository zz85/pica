//! On this day.

use super::{
    map::{BLUE, GREEN, RED, find},
    *,
};

/// The row in the sidebar.
const ROW: &str = "click:60,261";

/// Photos from the fourth of March in two years, and from a day in July.
fn years(name: &str) -> Desk {
    let (mut desk, photos) = Desk::empty(name);
    for (at, color) in [
        ("2025-03-04_10", RED),
        ("2025-03-04_11", RED),
        ("2023-03-04_10", GREEN),
        ("2024-07-01_10", BLUE),
    ] {
        let picture = RgbImage::from_fn(900, 600, |x, y| {
            let noise = (((x * 7 + y * 13 + at.len() as u32) * 2_654_435) >> 11) % 9;
            Rgb(color.map(|c| c + noise as u8))
        });
        picture
            .save(photos.join(format!("{at}-00-00_000.jpg")))
            .unwrap();
    }
    desk.today = Some("2026-03-04");
    desk
}

/// Which of the colors are there. A line around what's selected isn't.
fn seen(picture: &RgbaImage) -> [bool; 3] {
    [RED, GREEN, BLUE].map(|color| find(picture, color).is_some_and(|(_, size)| size > 6000))
}

#[test]
fn this_day_in_other_years_is_a_page() {
    let desk = years("yearly");
    for way in ["shift-t", ROW, "t t shift-t"] {
        let page = desk.after(way);
        assert_eq!(seen(&page), [true, true, false], "{way}");
        // The row is the one that's chosen, with how many there are.
        assert!(near(at(&page, (120, 261)), [0, 132, 255]), "{way}");
        let count = (180..205).any(|x| (254..268).any(|y| at(&page, (x, y))[0] > 200));
        assert!(count, "{way}");
        // Both years have a heading.
        let [red, green] = [RED, GREEN].map(|color| find(&page, color).unwrap().0.1);
        assert!(red < green, "{way}");
        for (from, to) in [(40, red), (red, green)] {
            let heading = (from..to).any(|y| has_words(&page, 222, y, 90, 20));
            assert!(heading, "{way}");
        }
    }
    // One step back leads to where that was.
    assert_eq!(seen(&desk.after("shift-t escape")), [true; 3]);
    // Every year is a card among events, and can be opened.
    let cards = desk.after("click:Events shift-t");
    assert_eq!(seen(&cards), [true, true, false]);
    let open = desk.after("click:Events shift-t right left enter");
    assert_eq!(seen(&open), [true, false, false]);
}

#[test]
fn other_days_are_next_to_this_one() {
    let mut desk = years("yearly-days");
    for (steps, wanted) in [
        ("shift-t tab", [false, false, true]),
        ("shift-t shift-tab", [false, false, true]),
        // Around the year, and back to where it began.
        ("shift-t tab tab", [true, true, false]),
        ("shift-t tab shift-t", [true, true, false]),
        ("shift-t tab escape", [true; 3]),
    ] {
        assert_eq!(seen(&desk.after(steps)), wanted, "{steps}");
    }
    // The same with the mouse: the last button goes on, and the first one back.
    let bar = desk.after("shift-t");
    assert!(has_words(&bar, 230, 864, 70, 20));
    let on = desk.after("shift-t click:1350,874");
    assert_eq!(seen(&on), [false, false, true]);

    // A day without any says so, and where there are some.
    desk.today = Some("2026-09-09");
    let nothing = desk.after("shift-t");
    assert_eq!(seen(&nothing), [false; 3]);
    let words = (640..980).filter(|x| (440..496).any(|y| at(&nothing, (*x, y))[0] > 70));
    let words = words.count();
    assert!(words > 60, "{words}");
    assert_eq!(
        seen(&desk.after("shift-t click:1350,874")),
        [true, true, false]
    );
}

#[test]
fn from_the_map_this_day_is_a_list() {
    let desk = years("yearly-map");
    let page = desk.after("click:Grid click:Map shift-t");
    assert_eq!(seen(&page), [true, true, false]);
    // And back on the map, where none of them are.
    let map = desk.after("click:Grid click:Map shift-t escape");
    assert_eq!(seen(&map), [false; 3]);
    assert!(has_words(&map, 230, 48, 300, 32));
}
