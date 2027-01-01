//! Saving one picture of several photos.

use super::*;
use pica_edit::{
    Edit, Slider,
    collage::{Border, Captions, Design, Kind, Layout, Photo},
    paper::Words,
};
use pica_library::{Collage, Draft};

/// A title that's one black box.
fn letters(title: &str, (width, height): (f64, f64)) -> Option<Words> {
    assert_eq!(title, "Fjords: day 1");
    let (width, height) = ((width / 2.0) as u32, height as u32);
    Some(Words {
        width,
        height,
        pixels: vec![255; (width * height) as usize],
    })
}

/// A caption is one, too, unless there's none.
fn caption(text: &str, (width, height): (f64, f64)) -> Option<Words> {
    (!text.is_empty()).then(|| {
        let (width, height) = ((width / 2.0) as u32, height as u32);
        let pixels = vec![255; (width * height) as usize];
        Words {
            width,
            height,
            pixels,
        }
    })
}

#[test]
fn a_collage_is_a_new_file_with_every_photo_and_its_edit() {
    let temp = Temp::new("collage");
    let (dir, photos, out) = (
        temp.folder("library"),
        temp.folder("photos"),
        temp.0.join("out"),
    );
    camera_picture(&photos.join("a.jpg"), 1);
    for (name, grey) in [("b.jpg", 60), ("c.jpg", 120)] {
        picture(&photos.join(name), grey, grey as u32);
    }
    let originals = || ["a.jpg", "b.jpg", "c.jpg"].map(|name| fs::read(photos.join(name)).unwrap());
    let before = originals();
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "three photos", |view, _| view.photos.len() == 3);
    let name = |photo: u32| library.describe(photo).unwrap().copies[0].path.clone();
    let all = library.view().photos.to_vec();
    let find = |wanted: &str| *all.iter().find(|p| name(**p).ends_with(wanted)).unwrap();
    let (b, c) = (find("b.jpg"), find("c.jpg"));
    let mut edit = Edit::default();
    edit.adjust.set(Slider::EXPOSURE, 1.0);
    library.set_edits(vec![(b, edit)]);

    // Next to each other, each in half of the page.
    let design = Design {
        kind: Kind::Grid,
        shape: 2.0,
        space: 0.0,
        paper: [250, 0, 0],
        title: "Fjords: day 1".into(),
        ..Design::default()
    };
    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    let start = |photos: Vec<u32>, design: &Design, captions: &[&str]| {
        let shapes = vec![photo; photos.len()];
        let layout = Layout::new(&shapes, design, 0);
        let captions = captions.iter().map(|text| text.to_string());
        let collage = Collage {
            pieces: layout.pieces(&shapes, design),
            photos,
            design: design.clone(),
            captions: captions.enumerate().collect(),
            letters,
            caption,
            draft: None,
        };
        library.make_collage(collage, &out);
    };
    let make = |photos: Vec<u32>, design: &Design, captions: &[&str]| {
        start(photos, design, captions);
        settled(&library, "the collage", |_, status| status.export.is_none());
    };
    for name in ["Fjords- day 1.jpg", "Fjords- day 1 2.jpg"] {
        make(vec![b, c], &design, &[]);
        let path = wait("the file", || library.take_made());
        assert_eq!(path, out.join(name));
        assert!(library.take_made().is_none());
    }
    let file = out.join("Fjords- day 1.jpg");
    let made = image::open(&file).unwrap().to_rgb8();
    // The photos are smaller than that.
    assert_eq!(made.dimensions(), (3000, 1500));
    let area = |x: u32, y: u32| -> [u32; 3] {
        let all = (0..40).flat_map(|i| (0..40).map(move |j| (i, j)));
        let sum = all.fold([0; 3], |sum: [u32; 3], (i, j)| {
            let pixel = made.get_pixel(x + i, y + j);
            [0, 1, 2].map(|c| sum[c] + pixel[c] as u32)
        });
        sum.map(|v| v / 1600)
    };
    // Its colors can be asked for, as they are with the edit.
    let color = library.color_finder();
    for (photo, shades) in [(b, 85..106), (c, 118..137)] {
        let [shade, ..] = color(photo, (0.3, 0.6)).unwrap();
        assert!(shades.contains(&shade), "{shade}");
    }
    assert!(color(b, (1.0, 1.0)).is_ok() && color(9999, (0.5, 0.5)).is_err());
    // One stop brighter than 68 is 94 or so. The other is as it was.
    let (left, right) = (area(700, 500), area(2200, 500));
    assert!((88..104).contains(&left[0]), "{left:?}");
    assert!((122..133).contains(&right[0]), "{right:?}");
    // The page is red below them, but for the words.
    let (page, words) = (area(200, 1400), area(1480, 1320));
    assert!(page[0] > 235 && page[1] < 25, "{page:?}");
    assert!(words[0] > 225 && words[1] > 225, "{words:?}");
    // It says nothing about where it's from.
    let details = pica_library::media::read(&file).unwrap().details;
    assert_eq!((details.camera, details.taken), (None, None));

    // As large as it's wanted, and with words below the second photo.
    let small = Design {
        border: Some(Border::Polaroid),
        captions: Some(Captions::Name),
        pixels: Some(800),
        ..design.clone()
    };
    make(vec![b, c], &small, &["", "c"]);
    let path = wait("the small one", || library.take_made());
    let made = image::open(&path).unwrap().to_rgb8();
    assert_eq!(made.dimensions(), (800, 400));
    let dark = |from: u32| {
        let below = (from..from + 400).flat_map(|x| (240..310).map(move |y| (x, y)));
        let is_dark = |(x, y): &(u32, u32)| made.get_pixel(*x, *y)[0] < 70;
        below.filter(is_dark).count()
    };
    assert!(dark(0) == 0 && dark(400) > 500, "{} {}", dark(0), dark(400));
    fs::remove_file(path).unwrap();

    // One without its original can't be part of it, and there's no half of one.
    fs::rename(photos.join("c.jpg"), temp.0.join("c.jpg")).unwrap();
    start(vec![b, c], &design, &[]);
    let error = wait("a reason", || library.status().error);
    assert!(error.contains("collage"), "{error}");
    assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
    assert!(library.take_made().is_none());
    fs::rename(temp.0.join("c.jpg"), photos.join("c.jpg")).unwrap();
    assert_eq!(originals(), before);
}

#[test]
fn a_collage_is_kept_to_go_on_with_it() {
    let temp = Temp::new("drafts");
    let (dir, photos, out) = (
        temp.folder("library"),
        temp.folder("photos"),
        temp.0.join("out"),
    );
    for (name, grey) in [("a.jpg", 60), ("b.jpg", 120), ("c.jpg", 180)] {
        picture(&photos.join(name), grey, grey as u32);
    }
    let library = open(&dir);
    library.look_at(&photos);
    let status = settled(&library, "three photos", |view, status| {
        view.photos.len() == 3 && !status.is_busy()
    });
    let id = status.sources[0].id;
    let name = |photo: u32| library.describe(photo).unwrap().copies[0].path.clone();
    let all = library.view().photos.to_vec();
    let find = |wanted: &str| *all.iter().find(|p| name(**p).ends_with(wanted)).unwrap();
    let on_it = vec![find("a.jpg"), find("c.jpg")];
    library.fetch(&all);
    let has_all = || all.iter().all(|photo| library.thumbs().has(*photo));
    wait("thumbnails", || has_all().then_some(()));

    let draft = |id: i64, changed: i64, title: &str| Draft {
        id,
        title: title.into(),
        changed,
        photos: on_it.clone(),
        state: format!("all about {title}"),
        file: None,
        preview: None,
    };
    let titles = |library: &Library| {
        let all = library.drafts(false).into_iter();
        all.map(|draft| draft.title.clone()).collect::<Vec<_>>()
    };
    // The one that was changed last is first.
    library.keep_draft(draft(1, 10, "One"));
    library.keep_draft(draft(2, 20, "Two"));
    library.keep_draft(draft(1, 30, "Fjords"));
    assert_eq!(titles(&library), ["Fjords", "Two"]);

    let photo = Photo {
        shape: 1.5,
        subject: None,
    };
    let design = Design {
        kind: Kind::Grid,
        shape: 2.0,
        space: 0.5,
        paper: [250, 0, 0],
        ..Design::default()
    };
    let collage = |paper: [u8; 3]| {
        let design = Design {
            paper,
            ..design.clone()
        };
        Collage {
            pieces: Layout::new(&[photo; 2], &design, 0).pieces(&[photo; 2], &design),
            photos: on_it.clone(),
            design,
            captions: Vec::new(),
            letters,
            caption,
            draft: Some(1),
        }
    };
    let preview = |library: &Library| {
        wait("a small picture", || (!library.is_drawing()).then_some(()));
        library.drafts(false)[0].preview.clone().unwrap()
    };
    library.draw_draft(1, collage([250, 0, 0]));
    let first = preview(&library);
    let small = image::open(&first).unwrap().to_rgb8();
    assert_eq!(small.dimensions(), (512, 256));
    let shade = |x: u32| small.get_pixel(x, 128)[0];
    assert!((60..76).contains(&shade(128)) && (180..196).contains(&shade(384)));
    assert!(small.get_pixel(256, 1)[0] > 200);

    // Once it's changed, that's replaced by another. What it's saved as is known.
    library.keep_draft(draft(1, 40, "Fjords"));
    library.draw_draft(1, collage([0, 0, 250]));
    let second = preview(&library);
    assert!(second != first && second.is_file() && !first.exists());
    library.make_collage(collage([0, 0, 250]), &out);
    let file = wait("the file", || library.take_made());
    assert_eq!(library.drafts(false)[0].file.as_ref(), Some(&file));
    // One that's gone needs no picture, and there's none left of it.
    library.keep_draft(draft(3, 5, "Three"));
    library.drop_draft(3);
    library.draw_draft(3, collage([0; 3]));
    preview(&library);
    assert_eq!(fs::read_dir(second.parent().unwrap()).unwrap().count(), 1);

    // Its photos stay known when their folder isn't looked at any more. Others don't.
    library.close(id);
    settled(&library, "nothing", |_, status| status.sources.is_empty());
    library.flush();
    let before = library.drafts(false);
    drop(library);
    let library = open(&dir);
    settled(&library, "the library", |_, status| status.ready);
    assert_eq!(library.drafts(false), before);
    assert_eq!(before[0].state, "all about Fjords");
    for photo in &on_it {
        let has = (library.shape(*photo) > 0.0, library.thumbs().has(*photo));
        assert_eq!(has, (true, true));
    }
    let gone = *all.iter().find(|photo| !on_it.contains(photo)).unwrap();
    assert!(!library.thumbs().has(gone));

    // Without them, the photos are gone, too. The file stays.
    library.drop_draft(1);
    library.drop_draft(2);
    library.flush();
    drop(library);
    let library = open(&dir);
    settled(&library, "the library", |_, status| status.ready);
    assert!(library.drafts(true).is_empty());
    assert!(!second.exists() && file.is_file());
}
