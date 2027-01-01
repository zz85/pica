//! What was taken on the same date in the years before.

use super::{cloud::*, *};
use pica_cloud::pretend::Photo;
use pica_library::{EVERYTHING, LookBack, Part, dates};
use std::time::SystemTime;

#[test]
fn a_day_has_what_was_taken_on_it_in_every_year_before() {
    let temp = Temp::new("yearly");
    let photos = temp.folder("photos");
    for (seed, name) in (1..).zip([
        "2026-03-04_10-00-00", // Today.
        "2025-03-04_23-59-00",
        "2025-03-05_00-01-00",
        "2023-03-04_00-00-00",
        "2023-03-04_12-00-00",
    ]) {
        picture(&photos.join(format!("{name}.jpg")), seed * 30, seed.into());
    }
    // Nobody knows when this one was taken. It was put there on that day.
    let plain = photos.join("plain.jpg");
    picture(&plain, 200, 20);
    let then = SystemTime::UNIX_EPOCH + Duration::from_secs(19_786 * 86_400 + 43_200);
    let file = fs::File::options().write(true).open(&plain).unwrap();
    file.set_modified(then).unwrap();

    let mut amazon = Cloud::new(&temp, "amazon", "Amazon Photos");
    fs::copy(
        photos.join("2025-03-04_23-59-00.jpg"),
        amazon.original("same"),
    )
    .unwrap();
    picture(&amazon.original("trip"), 220, 21);
    picture(&amazon.original("hidden"), 230, 22);
    for (id, taken) in [
        ("same", "2025-03-04T23:59:00"),
        ("trip", "2021-03-04T09:00:00"),
        ("hidden", "2020-03-04T09:00:00"),
    ] {
        let photo = amazon.add(id, 1, Photo::default());
        photo.taken = taken.into();
        photo.hidden = id == "hidden";
        photo.position = (id == "trip").then_some((38.72, -9.14));
    }
    amazon.library.owner = "me".into();
    amazon.save();
    let library = open_with(&[&amazon], &temp.folder("library"));
    keep_folder(&library, &photos, 6);
    library.connect("amazon");
    settled(&library, "the list", |view, status| {
        is_online(status, "amazon") && view.photos.len() == 2
    });

    let on = |year, month, day| dates::from_civil(year, month, day).unwrap();
    let (today, tomorrow) = (on(2026, 3, 4), on(2026, 3, 5));
    // The one that's in both places counts once.
    let back = LookBack {
        day: today,
        photos: 4,
        before: None,
        after: Some(tomorrow),
    };
    let look_back = library.look_back();
    assert_eq!(look_back(today).unwrap(), back);
    assert_eq!(look_back(tomorrow).unwrap().before, Some(today));
    // A year later, today's is one of them.
    assert_eq!(look_back(on(2027, 3, 4)).unwrap().photos, 5);

    for (show, count) in [(Show::Photos, 4), (Show::Events, 3)] {
        library.show_only(Some(EVERYTHING), Part::OnDay(today), show);
        settled(&library, "the day", |view, _| {
            (&view.part, view.show) == (&Part::OnDay(today), show)
        });
        let view = library.view();
        assert_eq!((view.photos.len(), view.all), (count, 4));
        let years = view.events.iter().map(|event| {
            let year = dates::civil(event.days().0).0;
            (year, event.photos, event.near.as_deref())
        });
        let years: Vec<_> = years.collect();
        assert_eq!(
            years,
            [(2025, 1, None), (2023, 2, None), (2021, 1, Some("Lisbon"))]
        );
    }
    // It goes the other way round, too.
    library.begin_with_oldest(true);
    settled(&library, "the oldest first", |view, _| view.oldest_first);
    let years: Vec<u32> = (library.view().events.iter())
        .map(|event| event.photos)
        .collect();
    assert_eq!(years, [1, 2, 1]);
}
