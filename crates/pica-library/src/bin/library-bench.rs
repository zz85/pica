//! Times what the library does, on real photos.
//!
//!   library-bench import <new library dir> <folder>
//!   library-bench amazon <library dir>
//!   library-bench cloud <new library dir> <number of photos>
//!   library-bench open <library dir>
//!   library-bench similar <library dir>
//!   library-bench events <library dir>
//!   library-bench glance <library dir>
//!   library-bench review <library dir>
//!   library-bench search <library dir> <words>...
//!   library-bench days <library dir>
//!   library-bench people <folder with models> <folder with one for each person>

use anyhow::{Context, Result, bail, ensure};
use pica_edit::Pixels;
use pica_library::{Library, Stack, Status};
use std::{
    path::Path,
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["import", library, folder] => import(library.as_ref(), folder.as_ref()),
        ["amazon", library] => amazon(library.as_ref()),
        ["cloud", library, photos] => cloud(library.as_ref(), photos.parse()?),
        ["open", library] => open(library.as_ref()).map(drop),
        ["similar", library] => similar(library.as_ref()),
        ["events", library] => events(library.as_ref()),
        ["glance", library] => glance(library.as_ref()),
        ["review", library] => review(library.as_ref()),
        ["search", library, ref words @ ..] => search(library.as_ref(), words),
        ["days", library] => days(library.as_ref()),
        ["people", models, folder] => people(models.as_ref(), folder.as_ref()),
        _ => bail!(
            "usage: library-bench import|amazon|cloud|open|similar|events|glance|review|search|days|people, see the top of library-bench.rs"
        ),
    }
}

/// Shows the largest source if nothing is kept.
fn show_something(library: &Library) {
    while library.view().photos.is_empty() {
        let sources = library.status().sources;
        if let Some(largest) = sources.iter().max_by_key(|s| s.photos) {
            library.show(Some(largest.id));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// How well faces are told apart, and how long it takes. The largest face in each
/// photo counts as the one it's about.
fn people(models: &Path, folder: &Path) -> Result<()> {
    use pica_library::{media, people};
    use rayon::prelude::*;
    use std::collections::{HashMap, HashSet};
    let mut photos = Vec::new();
    for person in std::fs::read_dir(folder)? {
        for photo in std::fs::read_dir(person?.path())? {
            photos.push(photo?.path());
        }
    }
    photos.sort();
    // Each has its own model, as those only do one photo at a time.
    let started = Instant::now();
    let threads = 4;
    let find = |photos: &[std::path::PathBuf]| {
        let mut faces = pica_models::Faces::open(models, 1)?;
        let find = |photo: &std::path::PathBuf| {
            let found = faces.find(&media::open_thumb(&std::fs::read(photo)?)?, 20.0)?;
            let size = |face: &pica_models::Face| face.place.width * face.place.height;
            Ok(found.into_iter().max_by(|a, b| size(a).total_cmp(&size(b))))
        };
        photos.iter().map(find).collect::<Result<Vec<_>>>()
    };
    let parts: Vec<_> = photos.par_chunks(photos.len().div_ceil(threads)).collect();
    let found: Vec<Vec<_>> = parts.into_par_iter().map(find).collect::<Result<_>>()?;
    let found = found.into_iter().flatten();
    let looks: Vec<(&Path, [i8; pica_models::Look::SIZE])> = photos
        .iter()
        .zip(found)
        .filter_map(|(photo, face)| {
            let face = face.filter(|face| face.clear >= 18.0)?;
            Some((photo.parent()?, face.look.0))
        })
        .collect();
    println!(
        "{} clear faces in {} photos, {:.1} ms for each photo",
        looks.len(),
        photos.len(),
        started.elapsed().as_secs_f64() * 1e3 / photos.len() as f64
    );
    // More of them come from turning the numbers around: that's somebody else.
    for times in [1, 4, 8] {
        let turned = |by: usize| {
            looks.iter().map(move |(_, look)| {
                let mut look = *look;
                look.rotate_left(by * 37);
                look
            })
        };
        let all = (0..times).flat_map(turned).zip(0..);
        let all: Vec<people::Loose> = all
            .map(|(look, face)| people::Loose {
                face,
                look,
                is_new: true,
                is_clear: true,
            })
            .collect();
        let started = Instant::now();
        let news = people::group(&[], &all, &HashSet::new());
        println!(
            "{} faces are {} people, in {:.2} s",
            all.len(),
            news.new.len(),
            started.elapsed().as_secs_f64()
        );
        if times > 1 {
            continue;
        }
        let who = |face: &u32| looks[*face as usize].0;
        let (mut right, mut shown, mut groups) = (0, 0, HashMap::new());
        for group in &news.new {
            let mut counts: HashMap<&Path, usize> = HashMap::new();
            group
                .iter()
                .for_each(|face| *counts.entry(who(face)).or_default() += 1);
            let most = counts.into_iter().max_by_key(|count| count.1);
            let (most, count) = most.context("a group without faces")?;
            right += count;
            shown += group.len();
            let of: &mut (usize, usize) = groups.entry(most).or_default();
            *of = (of.0 + 1, of.1.max(count));
        }
        let mut counts: HashMap<&Path, usize> = HashMap::new();
        looks
            .iter()
            .for_each(|(who, _)| *counts.entry(who).or_default() += 1);
        counts.retain(|_, count| *count >= people::LEAST);
        let there: usize = counts.values().sum();
        let found = counts.keys().filter_map(|who| Some(groups.get(who)?.1));
        println!(
            "{:.2}% of those shown are with the right person, and {:.2}% of all who are there \
             {} times or more are in their person's largest group. {} of {} have one",
            100.0 * right as f64 / shown as f64,
            100.0 * found.clone().sum::<usize>() as f64 / there as f64,
            people::LEAST,
            found.count(),
            counts.len()
        );
    }
    Ok(())
}

/// How large events and stacks are, without saying what's in them.
fn events(dir: &Path) -> Result<()> {
    let library = open(dir)?;
    show_something(&library);
    let spread = |what: &str, mut sizes: Vec<u32>| {
        sizes.sort_unstable();
        let at = |part: usize| sizes[(sizes.len() - 1) * part / 100];
        let count = sizes.len();
        if count > 0 {
            let [few, half, many, most] = [10, 50, 90, 100].map(at);
            println!(
                "{count} {what} of {few}, {half}, {many} and {most} photos (10, 50, 90, 100%)"
            );
        } else {
            println!("no {what}");
        }
    };
    let view = library.view();
    spread("events", view.events.iter().map(|e| e.photos).collect());
    let named = view.events.iter().filter(|e| e.name.is_some()).count();
    let near = view.events.iter().filter(|e| e.near.is_some()).count();
    println!("{named} of them have a name, and {near} a town");
    let started = Instant::now();
    library.fold(Some(Duration::from_secs(120)));
    let mut last = (Instant::now(), view.photos.len());
    while last.0.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(20));
        let now = library.view().photos.len();
        if now != last.1 {
            last = (Instant::now(), now);
        }
    }
    println!(
        "{} of {} photos are left {:.1} s after folding stacks",
        last.1,
        view.photos.len(),
        (last.0 - started).as_secs_f64()
    );
    let view = library.view();
    let stacks = view.stacks.iter().filter_map(|stack| match stack {
        Stack::Folded(count) => Some(*count as u32),
        _ => None,
    });
    spread("stacks", stacks.collect());
    Ok(())
}

/// How alike photos are that were taken within seconds, and on other days.
fn similar(dir: &Path) -> Result<()> {
    use pica_library::{media, similar::Sketch};
    use rayon::prelude::*;
    let library = open(dir)?;
    show_something(&library);
    let (list, thumbs) = (library.view().photos.clone(), library.thumbs().clone());
    let started = Instant::now();
    let sketch = |photo: &u32| {
        let pixels = media::open_thumb(&thumbs.read(*photo).ok()?).ok()?;
        let taken = library.describe(*photo).ok()?.taken;
        let smaller = Sketch::new(&shrink(&pixels, 0.4));
        Some((taken, Sketch::new(&pixels), smaller))
    };
    let all: Vec<_> = list.par_iter().filter_map(sketch).collect();
    println!(
        "{} sketches in {:.0} ms",
        all.len(),
        started.elapsed().as_secs_f64() * 1e3
    );
    let started = Instant::now();
    let pairs = |wanted: &(dyn Fn(usize, i64) -> bool + Sync)| {
        let row = |i: usize| {
            let others = i + 1..all.len();
            let apart = |j: usize| (all[i].0 - all[j].0).abs();
            let chosen = others.filter(|&j| wanted(j - i, apart(j)));
            let likeness = |j: usize| all[i].1.likeness(&all[j].1);
            chosen.map(likeness).collect::<Vec<f32>>()
        };
        let mut found: Vec<f32> = (0..all.len()).into_par_iter().flat_map_iter(row).collect();
        found.sort_by(f32::total_cmp);
        found
    };
    const DAY: i64 = 86_400_000;
    let groups: [(&str, Vec<f32>); 5] = [
        (
            "itself, made smaller",
            all.iter()
                .map(|(_, own, small)| own.likeness(small))
                .collect(),
        ),
        (
            "next, within 2 s",
            pairs(&|by, apart| by == 1 && apart <= 2_000),
        ),
        (
            "next, within 15 s",
            pairs(&|by, apart| by == 1 && apart <= 15_000),
        ),
        (
            "next, within a minute",
            pairs(&|by, apart| by == 1 && apart <= 60_000),
        ),
        ("other days", pairs(&|_, apart| apart > DAY)),
    ];
    println!("part of pairs at least this alike:");
    print!("{:24}{:>8}", "", "pairs");
    let levels = [0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 0.97, 0.98, 0.99];
    levels.iter().for_each(|level| print!("{level:>8}"));
    println!();
    let mut count = 0;
    for (name, likeness) in groups {
        count += likeness.len();
        print!("{name:24}{:>8}", likeness.len());
        for level in levels {
            let over = likeness.iter().filter(|l| **l >= level).count();
            print!(
                "{:>7.1}%",
                over as f64 * 100.0 / likeness.len().max(1) as f64
            );
        }
        println!();
    }
    println!("part of pairs at most this different:");
    print!("{:24}", "");
    let levels = [0.25, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 9.0];
    levels.iter().for_each(|level| print!("{level:>8}"));
    println!();
    let near = |most: i64| {
        let next = all.windows(2);
        let next = next.filter(|two| (two[0].0 - two[1].0).abs() <= most);
        next.map(|two| two[0].1.difference(&two[1].1)).collect()
    };
    let own = all.iter().map(|(_, own, small)| own.difference(small));
    let groups: [(&str, Vec<f32>); 3] = [
        ("itself, made smaller", own.collect()),
        ("next, in the same second", near(999)),
        ("next, within 15 s", near(15_000)),
    ];
    for (name, differences) in groups {
        print!("{name:24}");
        for level in levels {
            let under = differences.iter().filter(|d| **d <= level).count();
            let part = under as f64 * 100.0 / differences.len().max(1) as f64;
            print!("{part:>7.1}%");
        }
        println!();
    }
    let each = started.elapsed().as_secs_f64() * 1e6 / count.max(1) as f64;
    println!("{each:.1} us per pair, all cores together");
    Ok(())
}

/// What photos are worth, how much that changes when they're blurred, and how
/// close prints of the same things are.
fn glance(dir: &Path) -> Result<()> {
    use pica_library::{
        glance::{Hearsay, look},
        media,
    };
    use rayon::prelude::*;
    let library = open(dir)?;
    show_something(&library);
    let (view, thumbs) = (library.view(), library.thumbs().clone());
    let load = |photo: &u32| {
        let jpeg = thumbs.read(*photo).ok()?;
        let pixels = media::open_thumb(&jpeg).ok()?;
        Some((library.taken(*photo)?, jpeg, pixels))
    };
    let all: Vec<_> = view.photos.par_iter().filter_map(load).collect();
    let some = &all[..all.len().min(200)];
    look(&some[0].1, &some[0].2, &Hearsay::default())?;
    for threads in [1, 2, 3, 12] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        let started = Instant::now();
        pool.build()?.install(|| {
            some.par_iter()
                .for_each(|(_, jpeg, pixels)| drop(look(jpeg, pixels, &Hearsay::default())))
        });
        let each = started.elapsed().as_secs_f64() * 1e3 / some.len() as f64;
        println!("{each:.1} ms per photo with {threads} threads");
    }
    let spread = |what: &str, mut values: Vec<f32>| {
        values.sort_by(f32::total_cmp);
        print!("{what:26}{:>7}", values.len());
        for part in [0, 1, 2, 5, 10, 25, 50, 75, 90, 98, 100] {
            let at = values.len().saturating_sub(1) * part / 100;
            print!("{:>8.3}", values.get(at).copied().unwrap_or(0.0));
        }
        println!();
    };
    println!("percentiles 0, 1, 2, 5, 10, 25, 50, 75, 90, 98, 100:");
    let see = |all: &[(i64, Vec<u8>, Pixels)]| -> Vec<_> {
        let look = |(taken, jpeg, pixels): &(i64, Vec<u8>, Pixels)| {
            Some((*taken, look(jpeg, pixels, &Hearsay::default()).ok()?))
        };
        all.par_iter().filter_map(look).collect()
    };
    let seen = see(&all);
    let tell = |name: &str, seen: &[(i64, pica_library::glance::Glance)]| {
        let of = |f: &dyn Fn(&pica_library::glance::Glance) -> Option<f32>| {
            seen.iter().filter_map(|(_, glance)| f(glance)).collect()
        };
        spread(&format!("sharpness, {name}"), of(&|g| Some(g.sharp)));
        spread(&format!("beauty, {name}"), of(&|g| Some(g.beauty)));
        spread(&format!("faces, {name}"), of(&|g| g.faces));
    };
    tell("as they are", &seen);
    spread("darkest", seen.iter().map(|s| s.1.light.0).collect());
    spread("brightest", seen.iter().map(|s| s.1.light.1).collect());
    let notes = seen.iter().filter(|(_, glance)| glance.is_note).count();
    println!("{notes} of {} are notes", seen.len());
    for by in [0.5, 0.33, 0.25, 0.15] {
        let blur = |(taken, _, pixels): &(i64, Vec<u8>, Pixels)| {
            let soft = grow(&shrink(pixels, by), pixels.width, pixels.height);
            let (_, jpeg) = media::from_pixels(soft).ok()?;
            let pixels = media::open_thumb(&jpeg).ok()?;
            Some((*taken, jpeg, pixels))
        };
        let soft: Vec<_> = some.par_iter().filter_map(blur).collect();
        tell(&format!("{by} of pixels"), &see(&soft));
    }
    let apart = |a: usize, b: usize| seen[a].1.print.apart(seen[b].1.print) as f32;
    let next = |most: i64| {
        let near = |at: &usize| (seen[*at].0 - seen[at + 1].0).abs() <= most;
        let pairs = (0..seen.len().saturating_sub(1)).filter(near);
        pairs.map(|at| apart(at, at + 1)).collect()
    };
    let smaller = |(taken, _, pixels): &(i64, Vec<u8>, Pixels)| {
        let (_, jpeg) = media::from_pixels(shrink(pixels, 0.5)).ok()?;
        let pixels = media::open_thumb(&jpeg).ok()?;
        Some((*taken, jpeg, pixels))
    };
    let smaller: Vec<_> = some.par_iter().filter_map(smaller).collect();
    let own: Vec<_> = see(&smaller).into_iter().zip(&seen).collect();
    let hash = |(small, own): &(_, &(i64, pica_library::glance::Glance))| {
        let (_, small): &(i64, pica_library::glance::Glance) = small;
        (small.hash ^ own.1.hash).count_ones() as f32
    };
    spread("hash, made smaller", own.iter().map(hash).collect());
    let print = own
        .iter()
        .map(|(small, own)| small.1.print.apart(own.1.print) as f32);
    spread("print, made smaller", print.collect());
    spread("print, within 2 s", next(2_000));
    spread("print, within a minute", next(60_000));
    let others = (0..seen.len()).flat_map(|a| (a + 7..seen.len()).step_by(41).map(move |b| (a, b)));
    let others = others.filter(|(a, b)| (seen[*a].0 - seen[*b].0).abs() > 86_400_000);
    spread(
        "print, other days",
        others.map(|(a, b)| apart(a, b)).collect(),
    );
    Ok(())
}

/// What could go, what to pick and what could be an album, without saying what's in it. Never
/// connects to a cloud library, but goes by what's known about it.
fn review(dir: &Path) -> Result<()> {
    use pica_library::{EVERYTHING, Fault, Scope, Search};
    let library = Library::open_with(Vec::new(), dir, || {})?;
    time(&library, |s, _| s.ready)?;
    let scope = Scope {
        source: Some(EVERYTHING),
        ..Scope::default()
    };
    let (find, ideas) = (library.reviewer(), library.idea_finder());
    let started = Instant::now();
    let mut search = Search::SameTime(0);
    loop {
        let one = Instant::now();
        let review = find(&scope, search)?;
        let found = Fault::ALL
            .iter()
            .zip(&review.faulty)
            .map(|(fault, faulty)| {
                let bytes: u64 = faulty.could_go.iter().map(|own| own.1).sum();
                format!(
                    "{fault:?} {} in {} ({} MB)",
                    faulty.could_go.len(),
                    faulty.parts.len(),
                    bytes / 1_000_000
                )
            });
        println!(
            "{search:?} after {:.1} s, in {:.0} ms: {}. {} of {} waiting, {} left out, {} without a preview, {} of them likely",
            started.elapsed().as_secs_f64(),
            one.elapsed().as_secs_f64() * 1e3,
            found.collect::<Vec<_>>().join(", "),
            review.waiting,
            review.photos,
            review.rest,
            review.unseen.len(),
            review.likely.len(),
        );
        if !review.is_busy {
            if review.is_thorough {
                break;
            }
            search = Search::Everything;
            continue;
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    let one = Instant::now();
    let advice = library.adviser()(&scope, Search::Known)?;
    println!(
        "{} picks, {} with one of each, and {} rejects in {:.0} ms",
        advice.best.iter().count(),
        advice.each.iter().count(),
        advice.rejects.iter().count(),
        one.elapsed().as_secs_f64() * 1e3
    );
    let one = Instant::now();
    let found = ideas(&scope)?.ideas;
    println!(
        "{} ideas in {:.0} ms:",
        found.len(),
        one.elapsed().as_secs_f64() * 1e3
    );
    for idea in found {
        let days = (idea.span.1 - idea.span.0) / 86_400_000 + 1;
        let (best, all, unseen) = (idea.best.len(), idea.all.len(), idea.unseen);
        let named = if idea.name.is_empty() {
            ""
        } else {
            ", with a name"
        };
        println!("  {best} of {all} in {days} days, {unseen} unseen{named}");
    }
    Ok(())
}

/// Makes a picture larger again, without the detail it has lost.
/// How long it takes to find each of some words. No service is asked.
fn search(dir: &Path, all: &[&str]) -> Result<()> {
    let library = open(dir)?;
    let search = library.searcher();
    for words in all {
        for source in [Some(pica_library::EVERYTHING), None] {
            let once = || {
                let started = Instant::now();
                let found = search(source, words, &mut |_| Ok(()))?;
                anyhow::Ok((started.elapsed().as_secs_f64() * 1000.0, found))
            };
            let (first, found) = once()?;
            let mut times = (0..20).map(|_| Ok(once()?.0)).collect::<Result<Vec<_>>>()?;
            times.sort_by(f64::total_cmp);
            let parts: Vec<_> = found.parts.iter().map(|part| part.1).collect();
            println!(
                "{words:<24} {:>6} photos {parts:?}: {:.1} ms median, {:.1} worst, {first:.1} the first",
                found.photos.len(),
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
    }
    Ok(())
}

/// Looks back from every day of a year.
fn days(dir: &Path) -> Result<()> {
    let library = open(dir)?;
    let look_back = library.look_back();
    let today = pica_library::dates::today();
    let (mut times, mut photos) = (Vec::new(), Vec::new());
    for day in today - 364..=today {
        let started = Instant::now();
        photos.push(look_back(day)?.photos);
        times.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    let first = times[0];
    times.sort_by(f64::total_cmp);
    photos.sort_unstable();
    println!(
        "{} of 365 days have photos, {} on most; {:.1} ms median, {:.1} worst, {first:.1} the first",
        photos.iter().filter(|photos| **photos > 0).count(),
        photos[photos.len() / 2],
        times[times.len() / 2],
        times[times.len() - 1]
    );
    Ok(())
}

fn grow(pixels: &Pixels, width: u32, height: u32) -> Pixels {
    let at = |x: u32, y: u32, channel: usize| {
        let place = |at: u32, of: u32, own: u32| {
            let at =
                ((at as f32 + 0.5) * own as f32 / of as f32 - 0.5).clamp(0.0, own as f32 - 1.0);
            let first = at as usize;
            (first, (first + 1).min(own as usize - 1), at.fract())
        };
        let (left, right, across) = place(x, width, pixels.width);
        let (top, bottom, down) = place(y, height, pixels.height);
        let value =
            |x: usize, y: usize| pixels.rgba[(y * pixels.width as usize + x) * 4 + channel] as f32;
        let row = |y: usize| value(left, y) * (1.0 - across) + value(right, y) * across;
        (row(top) * (1.0 - down) + row(bottom) * down).round() as u8
    };
    Pixels::from_fn(width, height, |x, y| {
        [at(x, y, 0), at(x, y, 1), at(x, y, 2)]
    })
}

/// Makes a picture smaller, like a service that saves space.
fn shrink(pixels: &Pixels, by: f32) -> Pixels {
    let (width, height) = (pixels.width, pixels.height);
    let small = |side: u32| ((side as f32 * by) as u32).max(1);
    let (across, down) = (small(width), small(height));
    let mut rgba = Vec::with_capacity((across * down * 4) as usize);
    for y in 0..down {
        for x in 0..across {
            let part = |at: u32, of: u32, all: u32| {
                let start = at * all / of;
                start..((at + 1) * all / of).max(start + 1)
            };
            let (mut sum, mut count) = ([0u32; 4], 0);
            for row in part(y, down, height) {
                for column in part(x, across, width) {
                    let at = ((row * width + column) * 4) as usize;
                    let own = &pixels.rgba[at..at + 4];
                    sum.iter_mut()
                        .zip(own)
                        .for_each(|(sum, own)| *sum += *own as u32);
                    count += 1;
                }
            }
            rgba.extend(sum.map(|sum| (sum / count) as u8));
        }
    }
    Pixels {
        width: across,
        height: down,
        rgba,
    }
}

/// Seconds until a condition holds.
fn time(library: &Library, done: impl Fn(&Status, u32) -> bool) -> Result<f64> {
    let started = Instant::now();
    loop {
        let status = library.status();
        if let Some(error) = &status.error {
            bail!("{error}");
        }
        if done(&status, library.view().photos.len() as u32) {
            return Ok(started.elapsed().as_secs_f64());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn open(dir: &Path) -> Result<Library> {
    let started = Instant::now();
    let library = Library::open(dir, || {})?;
    let returned = started.elapsed().as_secs_f64();
    let seconds = time(&library, |s, _| s.ready)?;
    println!(
        "opened {} photos in {:.0} ms, {:.0} of them on the calling thread",
        library.view().photos.len(),
        (seconds + returned) * 1e3,
        returned * 1e3
    );
    Ok(library)
}

fn import(dir: &Path, folder: &Path) -> Result<()> {
    ensure!(
        !dir.join("catalog.db").exists(),
        "there already is a library in {}",
        dir.display()
    );
    let library = open(dir)?;
    library.look_at(folder);
    let look = time(&library, |s, shown| {
        s.scan.is_none() && shown > 0 && s.sources.first().is_some_and(|s| s.photos == shown)
    })?;
    let view = library.view();
    println!(
        "{} photos browsable in {look:.2} s ({:.0} per second), {} files unreadable",
        view.photos.len(),
        view.photos.len() as f64 / look,
        library.status().problems
    );
    library.keep(library.status().sources[0].id);
    let sharp = time(&library, |s, _| s.sources[0].kept && s.unsharp == 0)?;
    println!("all sharp after another {sharp:.1} s");
    for name in ["catalog.db", "tiles", "thumbs"] {
        let bytes = pica_library::on_disk(&dir.join(name));
        println!(
            "{name:<11} {:>7.1} MB, {:>5.1} KB per photo",
            bytes as f64 / 1e6,
            bytes as f64 / 1e3 / view.photos.len() as f64
        );
    }
    for (path, problem) in library.problems()? {
        println!("{path}: {problem}");
    }
    Ok(())
}

fn amazon(dir: &Path) -> Result<()> {
    let library = open(dir)?;
    library.connect("amazon");
    let listed = time(&library, |s, shown| {
        let mut clouds = s.sources.iter().filter(|s| s.service.is_some());
        s.scan.is_none() && shown > 0 && clouds.any(|s| s.photos == shown)
    })?;
    let status = library.status();
    for source in status.sources.iter().filter(|s| s.service.is_some()) {
        println!(
            "{} photos in {} listed in {listed:.2} s, {} not in the library",
            source.photos, source.name, source.new
        );
        println!("{}", source.trouble.as_deref().unwrap_or("connected"));
    }
    Ok(())
}

/// A cloud library of any size. It answers at once, so what takes time is Pica's.
struct Crowd {
    photos: usize,
    /// How often its list has been taken in.
    done: std::sync::atomic::AtomicUsize,
    stop: pica_cloud::Stop,
}

impl Crowd {
    fn item(&self, number: usize) -> pica_cloud::Item {
        let day = number as i64 / 40;
        pica_cloud::Item {
            id: format!("AF1QipN{number:036}"),
            name: format!("IMG_{number:07}.jpg"),
            size: 3_000_000 + number as u64,
            taken: Some(1_200_000_000_000 + day * 86_400_000 + number as i64 % 40 * 60_000),
            uploaded: Some(1_700_000_000_000 + number as i64),
            width: 4032,
            height: 3024,
            camera: Some("Camera".into()),
            position: Some((10.0 + day as f64 / 1e3, 20.0)),
            ..Default::default()
        }
    }
}

impl pica_cloud::Service for Crowd {
    fn id(&self) -> &'static str {
        "crowd"
    }

    fn name(&self) -> &'static str {
        "Crowd"
    }

    fn connect(&self) -> Result<String> {
        Ok("me".into())
    }

    /// The second time nothing is new, and then ten photos are.
    fn list(
        &self,
        _: &Path,
        since: Option<&str>,
        arrived: &mut pica_cloud::Arrived,
    ) -> Result<pica_cloud::Listing> {
        let lists = since.map_or(Ok(0), str::parse::<usize>)?;
        let mut listing = pica_cloud::Listing {
            whole: since.is_none(),
            mark: (lists + 1).to_string(),
            ..Default::default()
        };
        let new = match lists {
            0 => self.photos,
            1 => 0,
            _ => 10,
        };
        let numbers: Vec<usize> = (0..new).collect();
        for numbers in numbers.chunks(4096) {
            let items = numbers.iter().map(|number| pica_cloud::Item {
                favorite: lists > 0,
                ..self.item(*number)
            });
            arrived(items.collect())?;
        }
        let albums = numbers.chunks(500).enumerate().map(|(number, _)| {
            let album = pica_cloud::Album {
                id: format!("album-{number}"),
                name: format!("Album {number}"),
                photos: 500,
                ..Default::default()
            };
            let photos = number * 500..(number * 500 + 500).min(self.photos);
            (album, photos.map(|number| self.item(number).id).collect())
        });
        listing.albums = albums.collect();
        Ok(listing)
    }

    /// That's what is asked last.
    fn groups(&self) -> Result<Vec<pica_cloud::Album>> {
        self.done.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(Vec::new())
    }

    /// None ever come.
    fn picture(&self, _: &str, _: pica_cloud::Size, _: bool) -> Result<Vec<u8>> {
        while self.stop.sleep(Duration::from_secs(60)) {}
        bail!("stopped")
    }

    fn download(&self, _: &str, _: &Path, _: &pica_cloud::OnItsWay) -> Result<pica_cloud::Saved> {
        bail!("there's nothing")
    }

    fn stop(&self) {
        self.stop.stop();
    }
}

#[cfg(windows)]
fn used() -> (f64, f64) {
    (f64::NAN, f64::NAN)
}

/// Seconds of work so far, and the most memory there ever was, in MB.
#[cfg(unix)]
fn used() -> (f64, f64) {
    // SAFETY: it fills in what it's given.
    let usage = unsafe {
        let mut usage = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let seconds = |time: libc::timeval| time.tv_sec as f64 + time.tv_usec as f64 / 1e6;
    let work = seconds(usage.ru_utime) + seconds(usage.ru_stime);
    // Linux counts in KB.
    let unit = if cfg!(target_os = "macos") {
        1 << 20
    } else {
        1 << 10
    };
    (work, usage.ru_maxrss as f64 / f64::from(unit))
}

/// What it takes to read a list for the first time, and again.
fn cloud(dir: &Path, photos: usize) -> Result<()> {
    use std::sync::{Arc, atomic::Ordering};
    ensure!(!dir.exists(), "{} is there already", dir.display());
    let crowd = Arc::new(Crowd {
        photos,
        done: Default::default(),
        stop: Default::default(),
    });
    let library = Library::open_with(vec![crowd.clone()], dir, || {})?;
    let what = ["the first time", "when nothing is new", "when ten are new"];
    for (lists, what) in (1..).zip(what) {
        let (started, before) = (Instant::now(), used());
        library.connect("crowd");
        while crowd.done.load(Ordering::SeqCst) < lists {
            std::thread::sleep(Duration::from_millis(5));
        }
        let took = started.elapsed().as_secs_f64();
        let (work, memory) = used();
        println!(
            "{photos} photos listed {what} in {took:.3} s, with {:.3} s of work. At most {memory:.0} MB",
            work - before.0
        );
        // What comes of it goes on for a moment.
        std::thread::sleep(Duration::from_secs(3));
    }
    Ok(())
}
