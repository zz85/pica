//! Measures the models: how fast they are, and how often they're right.
//!
//! ```text
//! models-bench speed <models> <photos>      how long each takes
//! models-bench captions <models> <photos>   what it writes about them
//! models-bench look <models> <photos> <to>  what each photo means, as a file
//! models-bench read <models> <lines> <to>   the same for each line of a text
//! models-bench things <models>              what THINGS and good photos mean, for the
//!                                            assets
//! models-bench faces <models> <photos> <to> all faces in photos, as a file of lines
//! models-bench upscale <models> <photo> <to> makes it larger in every way, and draws
//!                                            meanwhile, as the app would
//! ```

use anyhow::{Context as _, Result, bail};
use pica_edit::{Developer, Edit, Gpu, Pixels, Place};
use pica_models::{Enlarger, Eye, Faces, Meaning, Reader, THINGS, Upscaler, Writer, taste};
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["speed", models, photos] => speed(models.as_ref(), photos.as_ref()),
        ["captions", models, photos] => captions(models.as_ref(), photos.as_ref()),
        ["look", models, photos, to] => look(models.as_ref(), photos.as_ref(), to.as_ref()),
        ["read", models, lines, to] => read(models.as_ref(), lines.as_ref(), to.as_ref()),
        ["things", models] => things(models.as_ref()),
        ["faces", models, photos, to] => faces(models.as_ref(), photos.as_ref(), to.as_ref()),
        ["upscale", models, photo, to] => upscale(models.as_ref(), photo.as_ref(), to.as_ref()),
        _ => bail!("see the top of models-bench.rs"),
    }
}

fn photos(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in folder.read_dir()? {
            let path = entry?.path();
            let kind = path.extension().and_then(|kind| kind.to_str());
            match kind {
                _ if path.is_dir() => folders.push(path),
                Some("jpg" | "jpeg" | "png") => all.push(path),
                _ => (),
            }
        }
    }
    all.sort();
    Ok(all)
}

/// Opens a photo no larger than the thumbnails that Pica has.
fn open(path: &Path) -> Result<Pixels> {
    let photo = image::open(path).with_context(|| path.display().to_string())?;
    let photo = photo.thumbnail(512, 512).to_rgba8();
    Ok(Pixels {
        width: photo.width(),
        height: photo.height(),
        rgba: photo.into_raw(),
    })
}

fn ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

fn speed(models: &Path, folder: &Path) -> Result<()> {
    let photos: Vec<Pixels> = photos(folder)?
        .iter()
        .take(48)
        .map(|path| open(path))
        .collect::<Result<_>>()?;
    for threads in [1, 2, 4, 6] {
        for batch in [1, 8] {
            let mut eye = Eye::open(models, threads)?;
            eye.look(&photos[..1])?;
            let started = Instant::now();
            for photos in photos.chunks(batch) {
                eye.look(photos)?;
            }
            let each = ms(started) / photos.len() as f64;
            println!("photos: {threads} threads, {batch} at once: {each:.1} ms each");
        }
    }
    let started = Instant::now();
    let mut reader = Reader::open(models, 4)?;
    println!("words: opened in {:.0} ms", ms(started));
    for words in ["a dog", "two boats in a harbor at sunset"] {
        let started = Instant::now();
        reader.read(words)?;
        println!("words: \"{words}\" in {:.1} ms", ms(started));
    }
    Ok(())
}

fn captions(models: &Path, folder: &Path) -> Result<()> {
    let started = Instant::now();
    let mut writer = Writer::open(models, 6)?;
    println!("opened in {:.0} ms", ms(started));
    for path in photos(folder)? {
        let photo = open(&path)?;
        let started = Instant::now();
        let caption = writer.describe(&photo, || true);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        println!("{name} {:.0} ms: {caption:?}", ms(started));
    }
    Ok(())
}

fn look(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    let mut eye = Eye::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    let mut largest = 0;
    for paths in photos(folder)?.chunks(8) {
        let photos: Vec<Pixels> = paths.iter().map(|path| open(path)).collect::<Result<_>>()?;
        for meaning in eye.look(&photos)? {
            largest = largest.max(
                meaning
                    .0
                    .iter()
                    .map(|n| n.unsigned_abs())
                    .max()
                    .unwrap_or(0),
            );
            all.extend(meaning.0.map(|number| number as u8));
        }
    }
    println!("the largest number is {largest}");
    Ok(std::fs::write(to, all)?)
}

fn read(models: &Path, lines: &Path, to: &Path) -> Result<()> {
    let mut reader = Reader::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    for line in std::fs::read_to_string(lines)?.lines() {
        let meaning = match line.strip_prefix('=') {
            Some(words) => reader.read_all(words)?,
            None => reader.read(line)?,
        };
        all.extend(meaning.0.map(|number| number as u8));
    }
    Ok(std::fs::write(to, all)?)
}

fn things(models: &Path) -> Result<()> {
    let mut reader = Reader::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    for thing in &THINGS {
        let phrases = thing.phrases.iter().map(|words| reader.read(words));
        let meaning = Meaning::of_all(&phrases.collect::<Result<Vec<_>>>()?)?;
        all.extend(meaning.0.map(|number| number as u8));
    }
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    std::fs::write(assets.join("things.i8"), all)?;
    let mut sum = |words: &[&str]| -> Result<Vec<f32>> {
        let mut sum = vec![0.0; Meaning::SIZE];
        for words in words {
            let own = reader.read_all(words)?.0.into_iter();
            let own = own.map(|number| f32::from(number) / words.len() as f32);
            sum.iter_mut().zip(own).for_each(|(sum, own)| *sum += own);
        }
        Ok(sum)
    };
    let better = sum(&taste::GOOD)?.into_iter().zip(sum(&taste::BAD)?);
    let better: Vec<f32> = better.map(|(good, bad)| good - bad).collect();
    let better = Meaning::new(&better)?.0.map(|number| number as u8);
    Ok(std::fs::write(assets.join("beauty.i8"), better)?)
}

/// For each face its photo, place, how sure and how clear it is, and what it looks like.
fn faces(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    let started = Instant::now();
    let mut faces = Faces::open(models, 4)?;
    println!("opened in {:.0} ms", ms(started));
    let mut lines = String::new();
    let (mut count, mut took) = (0, 0.0);
    let photos = photos(folder)?;
    for path in &photos {
        let photo = open(path)?;
        let started = Instant::now();
        let found = faces.find(&photo, 0.0)?;
        took += ms(started);
        count += found.len();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        for face in found {
            let place = face.place;
            let place = [place.left, place.top, place.width, place.height];
            let look = face.look.0.map(|n| n.to_string()).join(" ");
            let (sure, clear) = (face.sure, face.clear);
            lines += &format!("{name}\t{place:?}\t{sure:.3}\t{clear:.2}\t{look}\n");
        }
    }
    let each = took / photos.len().max(1) as f64;
    println!(
        "{count} faces in {} photos, {each:.1} ms each",
        photos.len()
    );
    Ok(std::fs::write(to, lines)?)
}

fn upscale(models: &Path, photo: &Path, to: &Path) -> Result<()> {
    let photo = image::open(photo)?.to_rgba8();
    let photo = Pixels {
        width: photo.width(),
        height: photo.height(),
        rgba: photo.into_raw(),
    };
    println!("{} x {} pixels", photo.width, photo.height);
    println!(
        "nothing else: {}",
        draw(&photo, || thread::sleep(Duration::from_secs(2)))?
    );
    for how in Upscaler::ALL {
        let started = Instant::now();
        let mut enlarger = Enlarger::open(models, how)?;
        let opened = ms(started);
        // The first piece takes longer.
        enlarger.enlarge(&Pixels::from_fn(64, 64, |_, _| [99; 3]), |_| true)?;
        println!(
            "{how:?}: {opened:.0} ms to open, {:.0} ms until it's going",
            ms(started)
        );
        if how.size((photo.width, photo.height)).is_none() {
            println!("    too large");
            continue;
        }
        let started = Instant::now();
        let mut larger = None;
        let frames = draw(&photo, || larger = Some(enlarger.enlarge(&photo, |_| true)))?;
        let took = ms(started) / 1e3;
        let larger = larger.expect("just made")?;
        let each = took / (photo.width as f64 * photo.height as f64 / 1e6);
        println!("    {took:.1} s, {each:.2} s for each megapixel, meanwhile {frames}");
        let larger = image::RgbaImage::from_raw(larger.width, larger.height, larger.rgba);
        let larger = image::DynamicImage::from(larger.context("the size is wrong")?);
        let file = to.join(format!("{}.png", how.id()));
        larger.to_rgb8().save(file)?;
    }
    Ok(())
}

/// Draws a photo on a screen of its own 120 times a second while something else is going on,
/// and says how long frames took.
fn draw(photo: &Pixels, meanwhile: impl FnOnce()) -> Result<String> {
    const FRAME: Duration = Duration::from_micros(8333);
    let gpu = Gpu::new()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let developer = Developer::new(&gpu, format);
    let original = developer.load(photo)?;
    let mut print = developer.print(&original);
    // The screen of a 14" MacBook Pro.
    let (width, height) = (3024, 1964);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let target = target.create_view(&Default::default());
    let done = AtomicBool::new(false);
    let mut times = thread::scope(|scope| -> Result<Vec<f64>> {
        let frames = scope.spawn(|| -> Result<Vec<f64>> {
            let mut times = Vec::new();
            let mut next = Instant::now();
            while !done.load(Ordering::Relaxed) {
                let started = Instant::now();
                let mut encoder = gpu.device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    let place = Place::all(width, height);
                    developer.draw(&mut pass, &mut print, &Edit::default(), place);
                }
                gpu.queue.submit([encoder.finish()]);
                gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
                times.push(ms(started));
                next = (next + FRAME).max(Instant::now());
                thread::sleep(next - Instant::now());
            }
            Ok(times)
        });
        meanwhile();
        done.store(true, Ordering::Relaxed);
        frames.join().expect("drawing works")
    })?;
    times.sort_by(f64::total_cmp);
    let count = times.len();
    let late = times.iter().filter(|time| **time > 8.3).count();
    Ok(format!(
        "a frame takes {:.1} ms, 1 in 20 {:.1} ms or more, at most {:.1} ms, {late} of {count} late",
        times[count / 2],
        times[count * 19 / 20],
        times[count - 1],
    ))
}
