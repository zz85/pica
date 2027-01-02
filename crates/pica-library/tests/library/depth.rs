//! How near things in photos are, with a model that only pretends: what's lighter is nearer.

use super::*;
use pica_edit::Edit;
use pica_library::{Model, Readiness};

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
