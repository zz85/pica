//! Who's in the photos. The model is only pretend: every color is somebody's face,
//! apart from grey.

use super::*;

const BLUE: [u8; 3] = [40, 90, 200];
const GREEN: [u8; 3] = [40, 130, 50];
const GREY: [u8; 3] = [118; 3];

/// Where the button is that leads to the model.
const SET_UP: &str = "click:1330,873";
/// The middle of the first people, and of the first photos.
const PEOPLE: [(u32, u32); 3] = [(318, 137), (513, 137), (708, 137)];
const PHOTOS: [(u32, u32); 7] = [
    (277, 135),
    (394, 135),
    (510, 135),
    (627, 135),
    (744, 135),
    (860, 135),
    (977, 135),
];
/// Selects the first of whatever is there.
const FIRST: &str = "right left left left left left left left";

/// Blue is on four photos, and green on three. On the fourth they're together. The
/// newest comes first.
fn party(name: &str) -> Desk {
    let desk = Desk::new(name);
    let photos = desk.dir.join("photos");
    fs::remove_dir_all(&photos).unwrap();
    fs::create_dir_all(&photos).unwrap();
    let crowds: [&[([u8; 3], u32)]; 6] = [
        &[(BLUE, 450)],
        &[(BLUE, 440)],
        &[(BLUE, 460)],
        &[(BLUE, 150), (GREEN, 750)],
        &[(GREEN, 450)],
        &[(GREEN, 440)],
    ];
    for (i, crowd) in crowds.into_iter().enumerate() {
        let picture = RgbImage::from_fn(1200, 800, |x, y| {
            let is_in = |(_, left): &&([u8; 3], u32)| {
                (*left..left + 300).contains(&x) && (250..550).contains(&y)
            };
            let color = crowd.iter().find(is_in).map_or(GREY, |person| person.0);
            Rgb(color.map(|c| c + (x * 7 + y * 3 + i as u32) as u8 % 5))
        });
        let name = format!("2026-03-{:02}_10-00-00_000.jpg", 20 - i);
        picture.save(photos.join(name)).unwrap();
    }
    desk
}

/// Which color that is, if there's something.
fn color(picture: &RgbaImage, place: (u32, u32)) -> char {
    match at(picture, place) {
        [26, 26, 26] => ' ',
        [r, g, b] if b > g + 30 && b > r + 30 => 'b',
        [r, g, _] if g > r + 30 => 'g',
        _ => '-',
    }
}

fn people(picture: &RgbaImage) -> String {
    let all: String = PEOPLE.map(|place| color(picture, place)).iter().collect();
    all.trim_end().to_owned()
}

/// How many photos are shown.
fn photos(picture: &RgbaImage) -> usize {
    PHOTOS.iter().filter(|p| color(picture, **p) != ' ').count()
}

/// The names of everyone in each photo, newest first.
fn names(desk: &Desk) -> Vec<String> {
    desk.remembered(|library, photo| {
        let faces = library.describe(photo).unwrap().faces;
        let names: Vec<_> = faces.into_iter().map(|face| face.name).collect();
        names.join("+")
    })
}

#[test]
fn people_are_found_and_named() {
    let desk = party("people");
    assert_eq!(photos(&desk.after("")), 6);
    // Nobody has looked, and saying no changes nothing.
    assert_eq!(people(&desk.after("shift-p")), "");
    assert_eq!(people(&desk.after(&format!("shift-p {SET_UP} escape"))), "");
    assert!(!desk.dir.join("library/models").exists());

    // Whoever is there most comes first, and everyone's card shows their face.
    let page = desk.after(&format!("shift-p {SET_UP} enter"));
    assert_eq!(people(&page), "bg");
    assert_eq!(color(&page, (PEOPLE[0].0 - 85, 137)), '-');
    desk.after(&format!("shift-p {FIRST} right n A d a enter"));
    assert_eq!(names(&desk), ["", "", "", "+Ada", "Ada", "Ada"]);
    // Those with a name come before the others.
    let page = desk.after("shift-p");
    assert_eq!(people(&page), "gb");

    // The same name makes them the same person, until that's taken back.
    let merge = format!("shift-p {FIRST} right n a d a enter");
    assert_eq!(people(&desk.after(&format!("{merge} cmd-z"))), "gb");
    assert_eq!(names(&desk), ["", "", "", "+Ada", "Ada", "Ada"]);
    assert_eq!(
        people(&desk.after(&format!("{merge} cmd-z cmd-shift-z"))).len(),
        1
    );
    assert_eq!(names(&desk), ["Ada", "Ada", "Ada", "Ada+Ada", "Ada", "Ada"]);
}

#[test]
fn mistakes_are_put_right_from_the_page_of_somebody() {
    let desk = party("strangers");
    desk.after("");
    desk.after(&format!("shift-p {SET_UP} enter {FIRST} n B o b enter"));
    assert_eq!(names(&desk), ["Bob", "Bob", "Bob", "Bob+", "", ""]);
    let open = format!("double:{},{}", PEOPLE[0].0, PEOPLE[0].1);
    assert_eq!(photos(&desk.after(&format!("shift-p {open}"))), 4);

    // That isn't Bob. The file is where it was.
    let not = desk.after(&format!("shift-p {open} {FIRST} backspace"));
    assert_eq!(photos(&not), 3);
    assert_eq!(names(&desk), ["", "Bob", "Bob", "Bob+", "", ""]);
    assert_eq!(fs::read_dir(desk.dir.join("photos")).unwrap().count(), 6);
    // The one with two people on it knows whom to ask about.
    desk.after(&format!("{FIRST} right right right shift-n E v e enter"));
    assert_eq!(names(&desk), ["", "Bob", "Bob", "Bob+Eve", "Eve", "Eve"]);
    // Their page can be given another name, and be left for good.
    desk.after(&format!("shift-p {open} n B o b b y enter"));
    assert_eq!(names(&desk)[1], "Bobby");
    let gone = desk.after(&format!("shift-p {open} backspace"));
    assert_eq!(people(&gone), "g");
    assert_eq!(people(&desk.after("shift-p")), "g");
}

#[test]
fn a_photo_leads_to_everyone_on_it() {
    let desk = party("portraits");
    desk.after("");
    desk.after(&format!("shift-p {SET_UP} enter"));
    // The one with both of them.
    let both = format!("{FIRST} right right right");
    // The first time, there's no caption at once, and the card gets higher.
    desk.after(&format!("{both} i"));
    let card = desk.after(&both);
    let face = |wanted: char| {
        let places = (520..860).flat_map(|y| (1120..1400).map(move |x| (x, y)));
        // Not the words, some of which are blue.
        let is_face = |&(x, y): &(u32, u32)| {
            let around = [(0, 0), (4, 0), (0, 4), (4, 4)];
            around
                .iter()
                .all(|(right, down)| color(&card, (x + right, y + down)) == wanted)
        };
        places.filter(is_face).nth(200).expect("a face in the card")
    };
    for (who, count) in [('b', 4), ('g', 3)] {
        let (x, y) = face(who);
        let page = desk.after(&format!("{both} click:{x},{y}"));
        assert_eq!(photos(&page), count, "{who}");
        assert!((0..count).all(|at| "bg-".contains(color(&page, PHOTOS[at]))));
    }
}
