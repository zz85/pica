//! How near things in photos are, and blur for what isn't in focus, with a model that only
//! pretends: what's lighter is nearer.

use super::*;
use pica_edit::{Edit, Pixels, Scene, Slider};
use pica_library::{HAS_VISION, Model, Readiness, Recipe, media};

#[test]
fn depth_belongs_to_the_photo_as_it_looks() {
    let temp = Temp::new("depth");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    // Lighter to the right.
    let picture = RgbImage::from_fn(900, 600, |x, _| Rgb([(x / 4) as u8; 3]));
    picture
        .save(photos.join("2026-03-01_10-00-00_000.jpg"))
        .unwrap();
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "photos", |v, _| v.photos.len() == 1);
    let photo = library.view().photos[0];
    library.sharpen(&[photo]);
    wait("a thumbnail", || library.thumbs().has(photo).then_some(()));
    // There has to be a model first.
    assert!(library.gauge()(photo).is_err());
    library.get_model(Model::Depth);
    wait("the model", || {
        let ready = library.status().model(Model::Depth) == Readiness::Ready;
        ready.then_some(())
    });
    let gauge = library.gauge();
    let depth = gauge(photo).unwrap();
    assert!(depth.width > depth.height);
    assert!(depth.at((0.02, 0.5)) < 0.05 && depth.at((0.98, 0.5)) > 0.95);
    assert!((depth.at((0.5, 0.2)) - 0.5).abs() < 0.05);
    assert!(gauge(photo + 1).is_err());

    // Turned to the right, it's lighter below.
    let mut edit = Edit::default();
    edit.frame.turns = 1;
    library.set_edits(vec![(photo, edit)]);
    wait("the turned thumbnail", || {
        let depth = gauge(photo).unwrap();
        (depth.width < depth.height).then_some(depth)
    });
    let depth = gauge(photo).unwrap();
    assert!(depth.at((0.5, 0.02)) < 0.05 && depth.at((0.5, 0.98)) > 0.95);
}

/// How much lighter one stripe is than the next, at 48 places around one of 900 by 600.
fn stripes(picture: &Pixels, (x, y): (u32, u32)) -> f32 {
    let part = f64::from(picture.width) / 900.0;
    let light = |x: u32| {
        let at = |v: u32| (f64::from(v) * part) as u32;
        f32::from(picture.at(at(x), at(y))[1])
    };
    let steps = (0..48).map(|i| (light(x + i) - light(x + i + 12)).abs());
    steps.fold(0.0, f32::max)
}

/// What's kept is a little less exact.
fn alike(a: &Scene, b: &Scene) -> bool {
    let pairs = a.depth.near.iter().zip(&b.depth.near);
    let worst = pairs.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    worst < 0.003 && a.depth.near.len() == b.depth.near.len() && a.subject == b.subject
}

#[test]
fn what_is_not_in_focus_is_blurred_everywhere_but_in_the_original() {
    let temp = Temp::new("blur");
    let (photos, dir) = (temp.folder("photos"), temp.folder("library"));
    // Something lighter in front of a wall. Both have stripes.
    let picture = RgbImage::from_fn(900, 600, |x, y| {
        let light = (x / 12 % 2 * 60) as u8;
        let is_front = (250..650).contains(&x) && y > 120;
        Rgb([if is_front { 180 + light } else { 20 + light }; 3])
    });
    let path = photos.join("2026-03-01_10-00-00_000.jpg");
    picture.save(&path).unwrap();
    let originals = snapshot(&photos);
    let library = open(&dir);
    library.look_at(&photos);
    settled(&library, "photos", |v, _| v.photos.len() == 1);
    let photo = library.view().photos[0];
    library.sharpen(&[photo]);
    wait("a thumbnail", || library.thumbs().has(photo).then_some(()));
    let (wall, front) = ((60, 300), (430, 350));

    // Nobody can tell what's near yet, and the photo still opens.
    let mut edit = Edit::default();
    edit.adjust.set(Slider::BLUR, 0.8);
    assert!(library.sounder()(photo).unwrap().is_none());
    library.set_edits(vec![(photo, edit.clone())]);
    let opened = library.opener()(photo, Some(9999)).unwrap();
    assert!(opened.scene.is_none() && opened.pixels.width == 900);
    library.set_edits(vec![(photo, Edit::default())]);

    library.get_model(Model::Depth);
    wait("the model", || {
        let ready = library.status().model(Model::Depth) == Readiness::Ready;
        ready.then_some(())
    });
    let scene = library.sounder()(photo).unwrap().unwrap();
    assert!(scene.depth.at((0.1, 0.5)) < 0.3);
    // The photo is of what's in front. Without Vision it's of people, and the pretend model
    // may have found some by now, who are as large as the photo.
    let front_is = scene.depth.within((0.3, 0.3, 0.4, 0.4), 0.6);
    match HAS_VISION {
        true => assert!(scene.subject > 0.7, "{}", scene.subject),
        false => edit.adjust.set(Slider::FOCUS, scene.slider(front_is)),
    }

    // In the grid, in what's shown of it, and in files for others.
    library.set_edits(vec![(photo, edit.clone())]);
    let thumb = wait("the blurred thumbnail", || {
        let jpeg = library.thumbs().read(photo).ok()?;
        let picture = image::load_from_memory(&jpeg).unwrap().to_rgba8();
        let (width, height) = picture.dimensions();
        let rgba = picture.into_raw();
        let picture = Pixels {
            width,
            height,
            rgba,
        };
        (stripes(&picture, wall) < 20.0).then_some(picture)
    });
    assert!(stripes(&thumb, front) > 45.0);
    let opened = library.opener()(photo, Some(9999)).unwrap();
    assert!(alike(&opened.scene.unwrap(), &scene));
    assert!(stripes(&opened.pixels, wall) > 55.0, "that's the original");
    let preview = library.previewer()(photo, &[Edit::default(), edit.clone()], 900).unwrap();
    assert!(stripes(&preview[0], wall) > 45.0 && stripes(&preview[1], wall) < 20.0);
    let export = |name: &str| {
        let out = temp.folder(name);
        library.export(vec![photo], &out, Recipe::default());
        let path = out.join("2026-03-01_10-00-00_000.jpg");
        settled(&library, name, |_, status| {
            status.export.is_none() && path.exists()
        });
        media::open(&path, 9999).unwrap().pixels
    };
    let file = export("out");
    assert_eq!((file.width, file.height), (900, 600));
    assert!(stripes(&file, wall) < 15.0 && stripes(&file, front) > 50.0);

    // With the wall in focus, it's the other way around.
    let wall_is = scene.depth.within((0.02, 0.3, 0.15, 0.4), 0.5);
    edit.adjust.set(Slider::FOCUS, scene.slider(wall_is));
    library.set_edits(vec![(photo, edit)]);
    let file = export("back");
    let (wall, front) = (stripes(&file, wall), stripes(&file, front));
    assert!(wall > 45.0 && front < 20.0, "{wall} {front}");
    drop(library);

    // It stays known, also if the model goes away.
    fs::remove_dir_all(dir.join("models")).unwrap();
    let library = open(&dir);
    let again = library.sounder()(photo).unwrap().unwrap();
    assert!(alike(&again, &scene));
    assert_eq!(snapshot(&photos), originals);
}
