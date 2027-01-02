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
//! models-bench depth <models> <photos> <to> how near things are, and the photos from the
//!                                            left and the right
//! models-bench blur <models> <photos> <to>  the photos with less and more blur, and with
//!                                            what's behind in focus
//! ```

use anyhow::{Context as _, Result, bail};
use pica_edit::{Developer, Edit, Gpu, Pixels, Place, Scene, Slider, View};
use pica_models::{Enlarger, Eye, Faces, Gauge, Meaning, Reader, THINGS, Upscaler, Writer, taste};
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
        ["depth", models, photos, to] => depth(models.as_ref(), photos.as_ref(), to.as_ref()),
        ["blur", models, photos, to] => blur(models.as_ref(), photos.as_ref(), to.as_ref()),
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

/// How near things are, and the photos from the left and from the right.
fn depth(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let all = photos(folder)?;
    let first = open(all.first().context("no photos")?)?;
    for threads in [2, 4, 6] {
        let started = Instant::now();
        let mut gauge = Gauge::open(models, threads)?;
        let opened = ms(started);
        gauge.measure(&first)?;
        let started = Instant::now();
        for _ in 0..3 {
            gauge.measure(&first)?;
        }
        let each = ms(started) / 3.0;
        println!("{threads} threads: opened in {opened:.0} ms, {each:.0} ms each");
    }
    let mut gauge = Gauge::open(models, 4)?;
    let developer = Developer::new(&Gpu::new()?, wgpu::TextureFormat::Rgba8UnormSrgb);
    let started = Instant::now();
    developer.warm_reliefs();
    println!("shaders: {:.0} ms", ms(started));
    for path in all {
        let pixels = open(&path)?;
        let depth = gauge.measure(&pixels)?;
        let near = depth.near.iter().map(|near| (near * 255.0) as u8).collect();
        let grey = image::GrayImage::from_raw(depth.width, depth.height, near);
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let save = |what: &str| to.join(format!("{name}-{what}.png"));
        grey.context("size")?.save(save("depth"))?;

        let pixels = image::open(&path)?.to_rgba8();
        let pixels = Pixels {
            width: pixels.width(),
            height: pixels.height(),
            rgba: pixels.into_raw(),
        };
        let original = developer.load(&pixels)?;
        let scale = 2880.0 / original.width.max(original.height) as f32;
        let size = [original.width, original.height].map(|side| (side as f32 * scale) as u32);
        let size = (size[0], size[1]);
        let mut print = developer.print(&original);
        let edit = Edit::default();
        let started = Instant::now();
        let relief = developer.relief(&mut print, &edit, &depth, 3072)?;
        let prepared = ms(started);
        developer.picture((1, 1), |_| {})?;
        let made = ms(started);
        let canvas = developer.canvas(size)?;
        let draw = |aside: [f32; 2], closer: f32| -> Result<Pixels> {
            let view = View {
                aside,
                closer,
                pivot: depth.at((0.5, 0.5)),
                ..View::default()
            };
            let draw = |pass: &mut wgpu::RenderPass| {
                developer.draw_relief(pass, &relief, 0, Place::all(size.0, size.1), view);
            };
            developer.draw_on(&canvas, draw, |bytes, row| {
                let lines = bytes.chunks(row).map(|line| &line[..size.0 as usize * 4]);
                Pixels {
                    width: size.0,
                    height: size.1,
                    rgba: lines.flatten().copied().collect(),
                }
            })
        };
        let mut times = Vec::new();
        for _ in 0..8 {
            let started = Instant::now();
            draw([0.02, 0.0], 0.0)?;
            times.push(ms(started));
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{name}: ready after {made:.1} ms ({prepared:.1} here), {:.1} ms each with reading it back",
            times[4]
        );
        for (what, aside, closer) in [
            ("left", [-0.02, 0.0], 0.0),
            ("right", [0.02, 0.0], 0.0),
            ("near", [0.0, 0.01], 0.04),
        ] {
            let picture = draw(aside, closer)?;
            let picture = image::RgbaImage::from_raw(size.0, size.1, picture.rgba);
            let picture = image::DynamicImage::from(picture.context("size")?).to_rgb8();
            picture.save(save(what).with_extension("jpg"))?;
        }
    }
    Ok(())
}

/// As in an edit, with the middle in focus.
fn blur(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let mut gauge = Gauge::open(models, 4)?;
    let developer = Developer::new(&Gpu::new()?, wgpu::TextureFormat::Rgba8UnormSrgb);
    for path in photos(folder)? {
        let depth = gauge.measure(&open(&path)?)?;
        let subject = depth.at((0.5, 0.5));
        let pixels = image::open(&path)?.to_rgba8();
        let (width, height) = pixels.dimensions();
        let rgba = pixels.into_raw();
        let mut original = developer.load(&Pixels {
            width,
            height,
            rgba,
        })?;
        developer.sound(&mut original, &Scene { depth, subject });
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        for (what, blur, focus) in [("less", 0.3, 0.0), ("more", 1.0, 0.0), ("back", 0.6, -1.0)] {
            let mut edit = Edit::default();
            edit.adjust.set(Slider::BLUR, blur);
            edit.adjust.set(Slider::FOCUS, focus);
            let started = Instant::now();
            let picture = developer.develop(&original, &edit, (width, height))?;
            println!(
                "{name}, {what}: {:.1} ms, with reading it back",
                ms(started)
            );
            let picture = image::RgbaImage::from_raw(width, height, picture.rgba);
            let picture = image::DynamicImage::from(picture.context("size")?).to_rgb8();
            picture.save(to.join(format!("{name}-{what}.jpg")))?;
        }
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
