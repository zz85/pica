//! Builds a large library from a few photos, and measures frame times without a
//! window.
//!
//!   grid-bench build <photos dir> <new library dir> [count]
//!   grid-bench run <library dir> [timeline|map]
//!   grid-bench shot <library dir> <cell size in points> <out.png>

use anyhow::{Context, Result, bail};
use image::{ExtendedColorType, imageops::FilterType};
use pica_grid::{Caption, Captions, Gpu, Grid, List, Style};
use pica_library::{
    Library, Thumbs, TileStore,
    catalog::{Catalog, Found, Stamp},
    dates::Origin,
    media::Details,
    tiles,
};
use rayon::prelude::*;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

const WIDTH: u32 = 3024;
const HEIGHT: u32 = 1964;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["build", photos, library] => build(photos.as_ref(), library.as_ref(), 1 << 20),
        ["build", photos, library, count] => {
            build(photos.as_ref(), library.as_ref(), count.parse()?)
        }
        ["run", library] => {
            run(library.as_ref())?;
            println!();
            run_timeline(library.as_ref())?;
            println!();
            run_map(library.as_ref())
        }
        ["run", library, "timeline"] => run_timeline(library.as_ref()),
        ["run", library, "map"] => run_map(library.as_ref()),
        ["shot", library, points, out] => shot(library.as_ref(), points.parse()?, out.as_ref()),
        _ => bail!("usage: grid-bench build|run|shot, see the top of grid-bench.rs"),
    }
}

fn find_jpegs(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            find_jpegs(&path, found)?;
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
        {
            found.push(path);
        }
    }
    Ok(())
}

/// Evenly spread numbers that are the same every time.
fn scramble(n: u32) -> u32 {
    let mut h = n.wrapping_mul(0x9e37_79b1);
    h ^= h >> 15;
    h = h.wrapping_mul(0x85eb_ca77);
    h ^ (h >> 13)
}

/// The library is on a drive that's never plugged in, so opening it doesn't look
/// for the photos.
fn build(photos: &Path, library: &Path, count: u32) -> Result<()> {
    anyhow::ensure!(!library.exists(), "{} exists", library.display());
    std::fs::create_dir_all(library)?;
    let mut paths = Vec::new();
    find_jpegs(photos, &mut paths)?;
    paths.sort();
    let pictures: Vec<_> = paths
        .par_iter()
        .filter_map(|path| {
            let picture = image::open(path).ok()?.to_rgb8();
            let (w, h) = picture.dimensions();
            let scale = 512.0 / w.min(h) as f32;
            let size = |edge: u32| ((edge as f32 * scale).round() as u32).max(512);
            let picture = image::imageops::resize(&picture, size(w), size(h), FilterType::Triangle);
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 80)
                .encode(
                    &picture,
                    picture.width(),
                    picture.height(),
                    ExtendedColorType::Rgb8,
                )
                .ok()?;
            let (left, top) = ((picture.width() - 512) / 2, (picture.height() - 512) / 2);
            let square = image::imageops::crop_imm(&picture, left, top, 512, 512).to_image();
            let mut rgba = image::DynamicImage::ImageRgb8(square).to_rgba8().into_raw();
            for size in [512, 256, 128] {
                rgba = tiles::halve(&rgba, size);
            }
            let started = Instant::now();
            let encoded = tiles::encode(&rgba);
            Some((jpeg, encoded, started.elapsed(), (w, h)))
        })
        .collect();
    let images = pictures.len() as u32;
    anyhow::ensure!(images > 0, "no JPEGs in {}", photos.display());
    let encoding: f64 = pictures.iter().map(|p| p.2.as_secs_f64()).sum::<f64>() / images as f64;
    let jpegs: Vec<_> = pictures.iter().map(|p| (p.0.clone(), p.3)).collect();
    println!(
        "{images} pictures, {:.0} KB per sharp thumbnail, {:.0} us to encode tiles",
        jpegs.iter().map(|p| p.0.len()).sum::<usize>() as f64 / 1e3 / images as f64,
        encoding * 1e6
    );
    let started = Instant::now();
    record(library, &jpegs, count)?;
    println!(
        "catalog written in {:.1} s",
        started.elapsed().as_secs_f64()
    );

    let writer = TileStore::open(&library.join("tiles"))?;
    #[cfg(target_os = "macos")]
    writer.bypass_cache();
    let started = Instant::now();
    const CHUNK: u32 = 4096;
    (0..count.div_ceil(CHUNK))
        .into_par_iter()
        .try_for_each(|chunk| {
            let first = chunk * CHUNK;
            let run = first..(first + CHUNK).min(count);
            (0..3).try_for_each(|level| {
                let bytes: Vec<u8> = run
                    .clone()
                    .flat_map(|i| &pictures[(scramble(i) % images) as usize].1[level])
                    .copied()
                    .collect();
                writer.write(level, first, &bytes)
            })
        })?;
    println!(
        "{count} photos written in {:.1} s",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Records albums of up to a thousand photos, imported in no particular order.
fn record(library: &Path, jpegs: &[(Vec<u8>, (u32, u32))], count: u32) -> Result<()> {
    let thumbs = Thumbs::open(&library.join("thumbs"))?;
    let places = jpegs
        .iter()
        .map(|(jpeg, _)| thumbs.append(jpeg))
        .collect::<Result<Vec<_>>>()?;
    let mut catalog = Catalog::open(&library.join("catalog.db"))?;
    catalog.transaction(|catalog| {
        let volume = catalog.volume("grid-bench", "Benchmark")?;
        catalog.add_source(volume, "")?;
        for source in catalog.sources()? {
            catalog.keep_source(&source)?;
        }
        let (mut album, mut left, mut taken) = (0, 0, 0i64);
        for photo in 0..count {
            if left == 0 {
                album += 1;
                left = 1 + scramble(album) % 1000;
                // Some day in the last twenty years.
                taken = 1_150_000_000_000 + scramble(album ^ 0x5555) as i64 * 145;
            }
            left -= 1;
            let picture = scramble(photo) as usize % jpegs.len();
            let (width, height) = jpegs[picture].1;
            taken += 1000 + scramble(photo) as i64 % 60_000;
            let mut content = [0; 16];
            content[..4].copy_from_slice(&photo.to_le_bytes());
            let found = Found {
                path: format!("{album:05}/{photo:07}.jpg"),
                stamp: Stamp {
                    size: 4_000_000,
                    modified: taken * 1_000_000,
                },
                content,
                digests: Vec::new(),
                taken,
                dated: Origin::Camera,
                details: Details {
                    width,
                    height,
                    ..Details::default()
                },
            };
            catalog.record(volume, &found)?;
            catalog.set_thumb(photo, places[picture])?;
        }
        Ok(())
    })
}

/// Where photos were taken: half of the albums around some cities, the others
/// anywhere, and one photo of five nowhere.
fn spots(view: &pica_library::View) -> Arc<[(f32, f32)]> {
    const CITIES: [(f32, f32); 16] = [
        (1.35, 103.82),
        (37.77, -122.42),
        (51.51, -0.13),
        (48.86, 2.35),
        (35.68, 139.69),
        (-33.87, 151.21),
        (40.71, -74.01),
        (52.52, 13.4),
        (19.43, -99.13),
        (-22.91, -43.17),
        (30.04, 31.24),
        (28.61, 77.21),
        (59.33, 18.07),
        (-1.29, 36.82),
        (47.37, 8.54),
        (22.32, 114.17),
    ];
    let part = |n: u32| scramble(n) as f32 / u32::MAX as f32 - 0.5;
    let mut spots = vec![(f32::NAN, f32::NAN); view.photos.len()];
    for (event, number) in view.events.iter().zip(1..) {
        let far = |n: u32| part(number ^ n);
        let (lat, lon) = match number % 2 {
            0 => (far(0x111) * 130.0, far(0x222) * 360.0),
            _ => {
                let (lat, lon) = CITIES[scramble(number) as usize % CITIES.len()];
                // Few are far away from the city.
                let near = |n: u32| far(n).powi(3) * 60.0;
                (lat + near(0x111), lon + near(0x222))
            }
        };
        for at in event.first..event.first + event.photos {
            if !at.is_multiple_of(5) {
                let near = |n: u32| part(at ^ n) * 0.04;
                spots[at as usize] = (lat + near(0x3333_0000), lon + near(0x4444_0000));
            }
        }
    }
    spots.into()
}

/// The library, with a heading for each event.
fn all_of(library: &Library) -> List {
    let view = library.view();
    let events = view.events.clone();
    let captions: Captions = Arc::new(move |number| Caption {
        title: format!("Event {number}"),
        detail: format!("{} photos", events[number as usize].photos),
    });
    let taken = view.taken.clone();
    let details: Captions = Arc::new(move |position| Caption {
        title: format!("Taken at {}", taken[position as usize]),
        detail: "Somewhere".into(),
    });
    let videos = (0..view.photos.len() / 10).map(|i| (i % 3000) as f32);
    List {
        names: Some(captions.clone()),
        details: Some(details),
        captions: Some(captions),
        spots: spots(&view),
        together: Some(Arc::new(|photos| Caption {
            title: "Somewhere".into(),
            detail: format!("{} photos", photos.len()),
        })),
        // More than anyone has, each with a length of its own.
        videos: Arc::new((0..).step_by(10).zip(videos).collect()),
        ..List::from(&*view)
    }
}

struct Bench {
    library: Library,
    gpu: Gpu,
    grid: Grid,
    target: wgpu::Texture,
}

#[derive(Default)]
struct Times {
    cpu: Vec<f64>,
    total: Vec<f64>,
    tiles: u64,
    cells: u32,
}

impl Bench {
    fn open(library: &Path) -> Result<Self> {
        let gpu = Gpu::new()?;
        let started = Instant::now();
        let library = Library::open(library, || {})?;
        while !library.status().ready {
            if let Some(error) = library.status().error {
                bail!("{error}");
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        println!(
            "library opened in {:.0} ms",
            started.elapsed().as_secs_f64() * 1e3
        );
        let (tiles, thumbs) = (library.tiles().clone(), library.thumbs().clone());
        let mut grid = Grid::new(
            &gpu,
            FORMAT,
            tiles,
            thumbs,
            Arc::default(),
            library.stats(),
            (WIDTH, HEIGHT, 2.0),
        );
        grid.show(all_of(&library), false);
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("target"),
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut bench = Self {
            library,
            gpu,
            grid,
            target,
        };
        while bench.frame(&mut Times::default())?.busy {}
        Ok(bench)
    }

    fn set_cell(&mut self, points: f64) {
        let levels = self.grid.camera.levels();
        let level = (0..levels.len())
            .min_by(|&a, &b| {
                (levels[a].cell - points * 2.0)
                    .abs()
                    .total_cmp(&(levels[b].cell - points * 2.0).abs())
            })
            .unwrap();
        self.grid.camera.set_level(level);
    }

    fn frame(&mut self, times: &mut Times) -> Result<pica_grid::FrameInfo> {
        self.frame_after(times, |_| {})
    }

    /// Draws a frame after changing something, which the user waits for as well.
    fn frame_after(
        &mut self,
        times: &mut Times,
        change: impl FnOnce(&mut Grid),
    ) -> Result<pica_grid::FrameInfo> {
        let started = Instant::now();
        change(&mut self.grid);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let view = self.target.create_view(&Default::default());
        let info = self.grid.draw(&mut encoder, &view);
        self.gpu.queue.submit([encoder.finish()]);
        times.cpu.push(started.elapsed().as_secs_f64() * 1e3);
        // Includes the GPU's work, which a real window would overlap with the next frame.
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
        times.total.push(started.elapsed().as_secs_f64() * 1e3);
        times.tiles += info.tiles_uploaded as u64;
        times.cells = times.cells.max(info.cells);
        Ok(info)
    }

    /// Waits until nothing is left to do.
    fn rest(&mut self) -> Result<()> {
        while self.frame(&mut Times::default())?.busy {}
        Ok(())
    }

    /// Waits until zooming and changing the style are over.
    fn settle(&mut self) -> Result<()> {
        self.frame(&mut Times::default())?;
        while self.grid.camera.is_animating() {
            self.frame(&mut Times::default())?;
        }
        Ok(())
    }

    /// Says what is measured, and returns how many photos there are.
    fn heading(&self) -> u32 {
        let count = self.grid.camera.count();
        println!(
            "{count} photos at {WIDTH}x{HEIGHT} on {}",
            self.gpu.adapter.get_info().name
        );
        println!(
            "{:<38} {:>7} {:>8} {:>6} {:>7} {:>7} {:>7} {:>6}",
            "milliseconds per frame", "cells", "loaded", "cpu", "median", "99th", "worst", ">8.3"
        );
        count
    }

    /// Measures how long it takes until all photos are sharp.
    fn sharpen(&mut self, name: &str, random: &mut impl FnMut() -> u32) -> Result<()> {
        let mut waits = Vec::new();
        let mut cells = 0;
        for _ in 0..12 {
            self.grid.camera.jump_to(random());
            let started = Instant::now();
            loop {
                let info = self.frame(&mut Times::default())?;
                cells = info.cells;
                if info.sharp_missing == 0 {
                    break;
                }
            }
            waits.push(started.elapsed().as_secs_f64() * 1e3);
        }
        waits.sort_by(f64::total_cmp);
        println!(
            "{name} {cells:>4} photos: {:>4.0} median, {:>4.0} worst",
            waits[6], waits[11]
        );
        Ok(())
    }

    fn scenario(
        &mut self,
        name: &str,
        frames: usize,
        mut step: impl FnMut(&mut Grid, usize),
    ) -> Result<()> {
        // The first frames allocate textures, which happens once per zoom level.
        self.settle()?;
        let mut times = Times::default();
        for i in 0..frames {
            self.frame_after(&mut times, |grid| step(grid, i))?;
        }
        let late = times.total.iter().filter(|&&t| t > 1000.0 / 120.0).count();
        let at = |v: &mut Vec<f64>, p: f64| {
            v.sort_by(f64::total_cmp);
            v[((v.len() - 1) as f64 * p).round() as usize]
        };
        println!(
            "{name:<38} {:>7} {:>8} {:>6.2} {:>7.2} {:>7.2} {:>7.2} {:>5.1}%",
            times.cells,
            times.tiles / frames as u64,
            at(&mut times.cpu, 0.5),
            at(&mut times.total, 0.5),
            at(&mut times.total, 0.99),
            at(&mut times.total, 1.0),
            late as f64 * 100.0 / frames as f64
        );
        Ok(())
    }
}

/// As when importing: every one of these has 500 more photos in it.
fn growing(all: &List) -> Vec<List> {
    let fewer = |step: usize| -> List {
        let missing = all.photos.len().min(500 * 15).saturating_sub(500 * step);
        let every = 7;
        let there = |i: &usize| !(i.is_multiple_of(every) && i / every < missing);
        let kept: Vec<usize> = (0..all.photos.len()).filter(there).collect();
        let place = |first: &u32| kept.partition_point(|i| *i < *first as usize) as u32;
        List {
            photos: kept.iter().map(|i| all.photos[*i]).collect(),
            shapes: kept.iter().map(|i| all.shapes[*i]).collect(),
            parts: Arc::default(),
            stacks: Arc::default(),
            videos: all.videos.clone(),
            sections: all.sections.iter().map(place).collect(),
            captions: all.captions.clone(),
            spots: kept.iter().map(|i| all.spots[*i]).collect(),
            together: all.together.clone(),
            taken: kept.iter().map(|i| all.taken[*i]).collect(),
            worth: kept.iter().map(|i| all.worth[*i]).collect(),
            names: all.names.clone(),
            details: None,
            doubtful: Arc::default(),
            remarks: all.remarks.clone(),
            oldest_first: all.oldest_first,
        }
    };
    (0..14).map(fewer).collect()
}

/// Photos from anywhere, the same every time.
fn somewhere(count: u32) -> impl FnMut() -> u32 {
    let mut seed = 1u32;
    move || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        ((seed as u64 * count as u64) >> 32) as u32
    }
}

fn run_timeline(library: &Path) -> Result<()> {
    let mut b = Bench::open(library)?;
    let count = b.heading();
    let mut random = somewhere(count);
    b.grid.camera.set_style(Style::Timeline);
    b.settle()?;
    // How much closer than all of it, and where.
    const FAR: f64 = 1.0125;
    let middle = WIDTH as f64 / 2.0;
    let go = |b: &mut Bench, closer: f64, to: u32| -> Result<()> {
        // As far out as it goes first.
        b.grid.camera.zoom_by(1e-9, middle, 0.0);
        b.grid.camera.zoom_by(closer, middle, 0.0);
        b.grid.camera.jump_to(to);
        b.settle()
    };
    for (name, closer, start, pixels) in [
        ("drag, timeline, months", 8.0, 0.1, 40.0),
        ("drag, timeline, days", 250.0, 0.3, 40.0),
        ("drag, timeline, hours", 4000.0, 0.5, 40.0),
        ("throw, timeline, months", 8.0, 0.2, 400.0),
        ("throw, timeline, days", 250.0, 0.4, 400.0),
        ("throw, timeline, hours", 4000.0, 0.6, 800.0),
    ] {
        go(&mut b, closer, (count as f64 * start) as u32)?;
        b.scenario(name, 400, |g, _| g.camera.timeline.pan(pixels))?;
    }
    for (name, closer) in [
        ("jump every frame, timeline, months", 8.0),
        ("jump every frame, timeline, days", 250.0),
    ] {
        go(&mut b, closer, count / 2)?;
        b.scenario(name, 200, |g, _| g.camera.jump_to(random()))?;
    }
    b.grid.camera.zoom_by(1e-9, middle, 0.0);
    b.scenario("zoom from years to seconds and back", 2000, |g, i| {
        let by = if i < 1000 { FAR } else { 1.0 / FAR };
        g.camera.zoom_by(by, 1900.0, 0.0);
    })?;
    for (name, closer, bends) in [
        ("hover, years", 1.0, true),
        ("hover, days", 250.0, true),
        ("hover, years, without the lens", 1.0, false),
        ("hover, days, without the lens", 250.0, false),
    ] {
        go(&mut b, closer, count / 3)?;
        b.grid.camera.timeline.bend(bends);
        b.scenario(name, 600, |g, i| {
            let (x, y) = (i as f64 * 9.0 % WIDTH as f64, i as f64 * 5.0 % 700.0);
            g.camera.timeline.point(Some((x, 1700.0 - y)));
        })?;
        b.grid.camera.timeline.point(None);
        b.grid.camera.timeline.bend(true);
    }
    b.grid.camera.timeline.skip_gaps(true);
    for (name, closer, start, pixels) in [
        ("drag, without gaps, all", 3.0, 0.1, 40.0),
        ("throw, without gaps, close", 60.0, 0.5, 400.0),
    ] {
        go(&mut b, closer, (count as f64 * start) as u32)?;
        b.scenario(name, 400, |g, _| g.camera.timeline.pan(pixels))?;
    }
    b.grid.camera.zoom_by(1e-9, middle, 0.0);
    b.scenario("zoom all the way and back, without gaps", 2000, |g, i| {
        let by = if i < 1000 { FAR } else { 1.0 / FAR };
        g.camera.zoom_by(by, 1900.0, 0.0);
    })?;
    go(&mut b, 60.0, count / 3)?;
    b.scenario("with and without gaps", 600, |g, i| {
        if i % 60 == 0 {
            let timeline = &mut g.camera.timeline;
            timeline.skip_gaps(!timeline.skips_gaps());
        }
    })?;
    b.grid.camera.timeline.skip_gaps(false);
    b.scenario("from the grid to the timeline", 1200, |g, i| {
        if i % 200 == 0 {
            let time = i % 400 == 0;
            (g.camera).set_style(match time {
                true => Style::Squares,
                false => Style::Timeline,
            });
        }
    })?;
    b.grid.camera.set_style(Style::Timeline);
    let all = all_of(&b.library);
    let lists = growing(&all);
    for (name, closer) in [("import, years", 1.0), ("import, days", 250.0)] {
        b.grid.show(lists[0].clone(), true);
        go(&mut b, closer, 1000)?;
        b.scenario(name, 400, |g, i| {
            if i % 30 == 0 {
                g.show(lists[i / 30].clone(), true);
                let updated: Vec<u32> = g.photos()[..500].to_vec();
                g.refresh(&updated);
            }
        })?;
    }
    b.grid.show(all, false);

    println!("\nmilliseconds until everything on screen is sharp, after a jump");
    for (name, closer) in [("months", 8.0), ("days", 250.0), ("hours", 4000.0)] {
        go(&mut b, closer, count / 2)?;
        b.sharpen(&format!("timeline, {name:<6}"), &mut random)?;
    }
    Ok(())
}

fn run_map(library: &Path) -> Result<()> {
    let mut b = Bench::open(library)?;
    let count = b.heading();
    let mut random = somewhere(count);
    b.grid.camera.set_style(Style::Map);
    let started = Instant::now();
    b.rest()?;
    println!(
        "the map was there after {:.0} ms",
        started.elapsed().as_secs_f64() * 1e3
    );
    let middle = (WIDTH as f64 / 2.0, HEIGHT as f64 / 2.0);
    // How much closer than all of it, and where.
    let go = |b: &mut Bench, closer: f64, to: u32| -> Result<()> {
        b.grid.camera.jump_to(to);
        b.settle()?;
        b.grid.camera.zoom_by(1e-9, middle.0, middle.1);
        b.grid.camera.zoom_by(closer, middle.0, middle.1);
        b.rest()
    };
    for (name, closer, start, pixels) in [
        ("drag, map, world", 1.0, 0.1, 40.0),
        ("drag, map, countries", 12.0, 0.3, 40.0),
        ("drag, map, cities", 300.0, 0.5, 40.0),
        ("throw, map, countries", 12.0, 0.4, 400.0),
        ("throw, map, cities", 300.0, 0.6, 400.0),
    ] {
        go(&mut b, closer, (count as f64 * start) as u32 + 1)?;
        b.scenario(name, 400, |g, _| g.camera.map.pan(pixels, 0.2 * pixels))?;
    }
    go(&mut b, 12.0, count / 2 + 1)?;
    b.scenario("jump every frame, map", 200, |g, _| {
        g.camera.map.go_to(random());
        g.camera.map.land();
    })?;
    go(&mut b, 1.0, count / 2 + 1)?;
    b.scenario("zoom from the world to a town and back", 1200, |g, i| {
        let by = if i < 600 { 1.013 } else { 1.0 / 1.013 };
        g.camera.zoom_by(by, middle.0, middle.1);
    })?;
    go(&mut b, 1.0, count / 2 + 1)?;
    b.scenario("hover, map", 600, |g, i| {
        let (x, y) = (i as f64 * 9.0 % WIDTH as f64, i as f64 * 5.0 % 900.0);
        g.camera.map.point(Some((x, 1500.0 - y)));
    })?;
    b.grid.camera.map.point(None);
    b.scenario("from the grid to the map", 1200, |g, i| {
        if i % 200 == 0 {
            (g.camera).set_style(match i % 400 == 0 {
                true => Style::Squares,
                false => Style::Map,
            });
        }
    })?;
    b.grid.camera.set_style(Style::Map);
    let all = all_of(&b.library);
    let lists = growing(&all);
    b.grid.show(lists[0].clone(), true);
    go(&mut b, 12.0, 1001)?;
    b.scenario("import, map", 400, |g, i| {
        if i % 30 == 0 {
            g.show(lists[i / 30].clone(), true);
            let updated: Vec<u32> = g.photos()[..500].to_vec();
            g.refresh(&updated);
        }
    })?;
    Ok(())
}

fn run(library: &Path) -> Result<()> {
    let mut b = Bench::open(library)?;
    let count = b.heading();
    let mut random = somewhere(count);
    for (name, points, start, pixels) in [
        ("scroll, large", 280.0, 0.1, 40.0),
        ("flick, large", 180.0, 0.2, 400.0),
        ("flick, medium", 80.0, 0.3, 800.0),
        ("flick, small", 20.0, 0.4, 1500.0),
        ("flick, tiny", 8.0, 0.5, 1900.0),
        ("flick, whole library", 4.0, 0.6, 1900.0),
    ] {
        b.set_cell(points);
        b.grid.camera.jump_to((count as f64 * start) as u32);
        b.scenario(name, 400, |g, _| g.camera.scroll_by(-pixels))?;
    }
    for (name, points) in [
        ("jump every frame, medium", 80.0),
        ("jump every frame, small", 20.0),
        ("jump every frame, tiny", 8.0),
        ("jump every frame, whole library", 4.0),
    ] {
        b.set_cell(points);
        b.scenario(name, 200, |g, _| g.camera.jump_to(random()))?;
    }
    b.set_cell(4.0);
    b.grid.camera.jump_to(count / 2);
    b.scenario("pinch from tiny to large and back", 900, |g, i| {
        g.camera
            .zoom_by(if i < 450 { 1.0105 } else { 1.0 / 1.0105 }, 1900.0, 700.0)
    })?;

    // Whole photos in rows.
    b.grid.camera.set_style(Style::Rows);
    for (name, points, start, pixels) in [
        ("scroll, gallery, large", 250.0, 0.1, 40.0),
        ("flick, gallery, medium", 170.0, 0.2, 400.0),
        ("flick, gallery, small", 76.0, 0.3, 800.0),
    ] {
        b.set_cell(points);
        b.grid.camera.jump_to((count as f64 * start) as u32);
        b.scenario(name, 400, |g, _| g.camera.scroll_by(-pixels))?;
    }
    b.set_cell(110.0);
    b.scenario("jump every frame, gallery", 200, |g, _| {
        g.camera.jump_to(random())
    })?;
    b.set_cell(4.0);
    b.grid.camera.jump_to(count / 2);
    b.scenario("pinch from tiny to rows and back", 900, |g, i| {
        g.camera
            .zoom_by(if i < 450 { 1.0105 } else { 1.0 / 1.0105 }, 1900.0, 700.0)
    })?;
    b.set_cell(110.0);
    b.settle()?;
    b.grid.camera.set_style(Style::Squares);
    b.set_cell(120.0);
    b.scenario("from the grid to the gallery and back", 1200, |g, i| {
        if i % 200 == 0 {
            let rows = i % 400 == 0;
            (g.camera).set_style(if rows { Style::Rows } else { Style::Squares });
        }
        g.camera.scroll_by(-20.0);
    })?;

    let all = all_of(&b.library);
    let lists = growing(&all);
    use Style::{Rows, Squares};
    for (name, style, points, at) in [
        ("scroll during import, medium", Squares, 80.0, 0.001),
        ("scroll during import, small", Squares, 20.0, 0.002),
        ("scroll during import, tiny", Squares, 4.0, 0.0),
        ("scroll during import, gallery", Rows, 110.0, 0.001),
    ] {
        b.grid.camera.set_style(style);
        b.set_cell(points);
        b.grid.show(lists[0].clone(), true);
        b.grid.camera.jump_to((count as f64 * at) as u32);
        b.scenario(name, 400, |g, i| {
            if i % 30 == 0 {
                g.show(lists[i / 30].clone(), true);
                let updated: Vec<u32> = g.photos()[..500.min(g.photos().len())].to_vec();
                g.refresh(&updated);
            }
            g.camera.scroll_by(-20.0);
        })?;
    }
    b.grid.show(all.clone(), false);

    println!("\nmilliseconds until everything on screen is sharp, after a jump");
    for (style, points) in [
        (Squares, 56.0),
        (Squares, 80.0),
        (Squares, 120.0),
        (Squares, 180.0),
        (Squares, 280.0),
        (Squares, 420.0),
        (Rows, 76.0),
        (Rows, 170.0),
        (Rows, 380.0),
    ] {
        b.grid.camera.set_style(style);
        b.set_cell(points);
        let name = if style == Rows { "gallery," } else { "grid," };
        b.sharpen(&format!("{points:>5} pt {name:<8}"), &mut random)?;
    }
    Ok(())
}

fn shot(library: &Path, points: f64, out: &Path) -> Result<()> {
    let mut b = Bench::open(library)?;
    b.set_cell(points);
    let middle = b.grid.camera.count() / 2;
    b.grid.camera.jump_to(middle);
    while b.frame(&mut Times::default())?.busy {}
    let row = (WIDTH * 4).next_multiple_of(256);
    let buffer = b.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (row * HEIGHT) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = b.gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        b.target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        b.target.size(),
    );
    b.gpu.queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    b.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    let mapped = buffer.slice(..).get_mapped_range()?;
    let pixels: Vec<u8> = mapped
        .chunks(row as usize)
        .flat_map(|r| r[..WIDTH as usize * 4].to_vec())
        .collect();
    image::RgbaImage::from_raw(WIDTH, HEIGHT, pixels)
        .context("wrong size")?
        .save(out)?;
    Ok(())
}
