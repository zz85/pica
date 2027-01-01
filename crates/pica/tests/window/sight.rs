//! Finding photos by what's in them. The models are only pretend, and go by the
//! color.

use super::*;
use pica_library::{Model, THINGS};

/// Where the button is that leads to the model.
const SET_UP: &str = "click:1330,873";

/// Selects the first photo, and the last.
const FIRST: &str = "right left left left left";
const LAST: &str = "right right right right right";

/// Two photos of the sea, one of a forest and one of nothing, newest first.
fn colors(name: &str) -> Desk {
    let desk = Desk::new(name);
    let colors = [[40, 90, 200], [40, 130, 50], [42, 92, 205], [120; 3]];
    for (i, color) in colors.into_iter().enumerate() {
        // The most common sizes are squeezed into a square, so any will do.
        let picture = RgbImage::from_fn(1200, 800, |x, y| {
            Rgb(color.map(|c| c + (x * 7 + y * 3 + i as u32) as u8 % 9))
        });
        let name = format!("2026-03-0{}_10-00-00_000.jpg", 4 - i);
        picture.save(desk.dir.join("photos").join(name)).unwrap();
    }
    desk
}

/// The first photos on screen, by what they show.
fn seen(picture: &RgbaImage) -> String {
    let what = |i: u32| match at(picture, (277 + i * 117, 135)) {
        [26, 26, 26] => None,
        [r, g, b] if b > g && b > r => Some('s'),
        [r, g, _] if g > r => Some('f'),
        _ => Some('n'),
    };
    (0..4).map_while(what).collect()
}

fn things(desk: &Desk) -> Vec<Vec<&'static str>> {
    desk.remembered(|library, photo| {
        let things = library.describe(photo).unwrap().things.into_iter();
        things
            .map(|thing| THINGS[usize::from(thing)].name)
            .collect()
    })
}

#[test]
fn things_are_found_once_there_is_a_model() {
    let desk = colors("things");
    assert_eq!(seen(&desk.after("")), "sfsn");
    // Nobody has looked, and saying no changes nothing.
    let empty = desk.after("g");
    assert_eq!(at(&empty, (300, 200)), [26; 3]);
    desk.after(&format!("g {SET_UP} escape"));
    assert!(!desk.dir.join("library/models").exists());
    assert_eq!(seen(&desk.after("/ s e a enter")), "");

    let page = desk.after(&format!("g {SET_UP} enter"));
    assert_ne!(at(&page, (300, 135)), [26; 3]);
    let all = things(&desk);
    assert!(all[0].contains(&"Sea") && all[1].contains(&"Forests"));
    assert_eq!(all[3], [""; 0]);

    // Any words lead there, and so does the first card.
    assert_eq!(
        seen(&desk.after("/ w a v e s space a t space s e a enter")),
        "ss"
    );
    let sea = desk.after("g double:300,135");
    assert_eq!(seen(&sea), "ss");
    // From one photo to those like it, from the grid or when it's open.
    for steps in ["n", "enter n"] {
        let steps = format!("{FIRST} {steps}");
        assert_eq!(seen(&desk.after(&steps)), "ss", "{steps}");
    }
    assert_eq!(seen(&desk.after(&format!("{FIRST} n escape"))), "sfsn");
    // Nothing is like the grey one, so that stays.
    assert_eq!(seen(&desk.after(&format!("{LAST} n"))), "sfsn");
}

#[test]
fn photos_are_described_after_a_question() {
    let desk = colors("captions");
    let captions = |desk: &Desk| {
        desk.remembered(|library, photo| {
            let caption = library.describe(photo).unwrap().caption;
            caption.map(|caption| caption.text)
        })
    };
    desk.after(&format!("{FIRST} d escape"));
    assert_eq!(captions(&desk), [None, None, None, None]);
    desk.after(&format!("{FIRST} d enter"));
    let sea = Some("A picture of sea".to_owned());
    assert_eq!(captions(&desk), [sea.clone(), None, None, None]);
    // The next one is only looked at, with all there's to know about it.
    let card = desk.after(&format!("{FIRST} right i"));
    let forest = Some("A picture of forests".to_owned());
    assert_eq!(captions(&desk), [sea.clone(), forest.clone(), None, None]);
    // Words from there find it.
    assert_ne!(at(&card, (1200, 700)), [26; 3]);
    assert_eq!(seen(&desk.after("/ f o r e s t s enter")), "f");
    desk.after("cmd-a d");
    let nothing = Some("A picture of nothing".to_owned());
    assert_eq!(captions(&desk), [sea.clone(), forest, sea, nothing]);
    assert!(
        Model::Captions
            .missing(&desk.dir.join("library/models"))
            .is_empty()
    );
}
