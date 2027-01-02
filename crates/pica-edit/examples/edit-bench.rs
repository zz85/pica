//! Measures how fast photos are developed, and shows what edits do.
//!
//!   edit-bench speed <photo>
//!   edit-bench sheet <photo> <png>    every look, and every slider at both ends
//!   edit-bench auto <png> <photo>...  each photo, its three improvements, and all of them
//!   edit-bench around <photo> <png>   what it is if it has everything around the camera,
//!                                     and how that looks to all sides and as a planet
//!   edit-bench mix <photo> <photo> <png>   each way from the first to the second, how long
//!                                     its shader takes to get ready, and a frame of it

use anyhow::{Context, Result, bail};
use image::{RgbaImage, imageops};
use pica_edit::{
    Developer, Edit, Gaze, Globe, Gpu, Group, Mix, Mixed, Pixels, Place, Slider,
    auto::{Fix, Remedy},
    looks,
};
use std::{f32::consts::FRAC_PI_2, time::Instant};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let open = |path: &str| -> Result<Pixels> {
        let picture = image::open(path).with_context(|| format!("opening {path}"))?;
        let picture = picture.to_rgba8();
        Ok(Pixels {
            width: picture.width(),
            height: picture.height(),
            rgba: picture.into_raw(),
        })
    };
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["speed", photo] => speed(&open(photo)?),
        ["sheet", photo, to] => sheet(&open(photo)?, to),
        ["around", photo, to] => around(&open(photo)?, to),
        ["mix", before, after, to] => mix(&open(before)?, &open(after)?, to),
        ["auto", to, ref photos @ ..] => {
            let photos: Result<Vec<Pixels>> = photos.iter().map(|photo| open(photo)).collect();
            improved(&photos?, to)
        }
        _ => bail!(
            "usage: edit-bench speed <photo> | sheet <photo> <png> | auto <png> <photo>... | around <photo> <png> | mix <photo> <photo> <png>"
        ),
    }
}

/// A row for each photo: as it is, then brightness, contrast and color by themselves, and
/// all three.
fn improved(photos: &[Pixels], to: &str) -> Result<()> {
    const SIZE: (u32, u32) = (300, 225);
    let developer = Developer::new(&Gpu::new()?, wgpu::TextureFormat::Rgba8UnormSrgb);
    let mut all = RgbaImage::new(5 * SIZE.0, photos.len() as u32 * SIZE.1);
    for (row, photo) in (0..).zip(photos) {
        let original = developer.load(photo)?;
        let scale = (SIZE.0 as f32 / photo.width as f32).min(SIZE.1 as f32 / photo.height as f32);
        let size = [photo.width, photo.height].map(|side| (side as f32 * scale) as u32);
        let size = (size[0], size[1]);
        let small = developer.develop(&original, &Edit::default(), size)?;
        let started = Instant::now();
        let remedy = Remedy::of(&small).context("an empty photo")?;
        let took = started.elapsed().as_secs_f64() * 1e3;
        let [brightness, contrast, color] = Fix::ALL.map(|fix| vec![fix]);
        let parts = [vec![], brightness, contrast, color, Fix::ALL.to_vec()];
        for (column, fixes) in (0..).zip(parts) {
            let mut edit = Edit::default();
            remedy.switch(&fixes, true, &mut edit);
            if fixes.len() > 1 {
                println!("{row} in {took:.1} ms: {}", edit.to_json());
            }
            let picture = developer.develop(&original, &edit, size)?;
            let picture = RgbaImage::from_raw(size.0, size.1, picture.rgba).context("size")?;
            let (x, y) = (column * SIZE.0, row * SIZE.1);
            imageops::replace(&mut all, &picture, x.into(), y.into());
        }
    }
    all.save(to)?;
    Ok(())
}

/// A row for each, with six moments of it.
fn mix(before: &Pixels, after: &Pixels, to: &str) -> Result<()> {
    const SIZE: (u32, u32) = (384, 240);
    const SCREEN: (u32, u32) = (3024, 1890);
    let gpu = Gpu::new()?;
    let developer = Developer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
    let photos = [developer.load(before)?, developer.load(after)?];
    let mut prints = photos.each_ref().map(|photo| developer.print(photo));
    let mut sheet = RgbaImage::new(6 * SIZE.0, Mix::ALL.len() as u32 * SIZE.1);
    for (row, mix) in (0..).zip(Mix::ALL) {
        let started = Instant::now();
        developer.warm(mix);
        let ready = started.elapsed().as_secs_f64() * 1e3;
        let mut show = |size: (u32, u32), progress: f32, back: bool| -> Result<_> {
            let mut plates = developer.plates(size)?;
            for (side, photo) in [before, after].into_iter().enumerate() {
                let scale =
                    (size.0 as f32 / photo.width as f32).max(size.1 as f32 / photo.height as f32);
                let (width, height) = (photo.width as f32 * scale, photo.height as f32 * scale);
                let (x, y) = (size.0 as f32 - width, size.1 as f32 - height);
                let place = Place::new([x / 2.0, y / 2.0, width, height], size);
                developer.fill(&plates, side == 1, |pass| {
                    developer.draw(pass, &mut prints[side], &Edit::default(), place);
                });
            }
            let mixed = Mixed {
                mix,
                progress,
                back,
                seed: 3.0,
                light: 1.0,
            };
            let all = [0.0, 0.0, size.0 as f32, size.1 as f32];
            developer.mix(&mut plates, mixed, all);
            Ok(plates)
        };
        for column in 0..6 {
            let progress = [0.15, 0.3, 0.45, 0.6, 0.75, 0.9][column as usize];
            let plates = show(SIZE, progress, false)?;
            let picture = developer.picture(SIZE, |pass| developer.draw_mixed(pass, &plates))?;
            let picture = RgbaImage::from_raw(SIZE.0, SIZE.1, picture.rgba).context("size")?;
            let (x, y) = (column * SIZE.0, row * SIZE.1);
            imageops::replace(&mut sheet, &picture, x.into(), y.into());
        }
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SCREEN.0,
                height: SCREEN.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let target = target.create_view(&Default::default());
        let mut plates = show(SCREEN, 0.5, false)?;
        let mut times = Vec::new();
        for frame in 0..60 {
            let started = Instant::now();
            let mixed = Mixed {
                mix,
                progress: frame as f32 / 59.0,
                back: false,
                seed: 3.0,
                light: 1.0,
            };
            let all = [0.0, 0.0, SCREEN.0 as f32, SCREEN.1 as f32];
            developer.mix(&mut plates, mixed, all);
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: Default::default(),
                    })],
                    ..Default::default()
                });
                developer.draw_mixed(&mut pass, &plates);
            }
            gpu.queue.submit([encoder.finish()]);
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
        report(&format!("{} (ready in {ready:.0} ms)", mix.name()), times);
    }
    image::DynamicImage::from(sheet).to_rgb8().save(to)?;
    Ok(())
}

/// Four sides, then a planet and its opposite.
fn around(photo: &Pixels, to: &str) -> Result<()> {
    let developer = Developer::new(&Gpu::new()?, wgpu::TextureFormat::Rgba8UnormSrgb);
    let started = Instant::now();
    let globe = Globe::of(photo);
    println!("{globe:.2?} in {:.1?}", started.elapsed());
    let globe = globe.context("this isn't everything around the camera")?;
    let original = developer.load(photo)?;
    let size = (720, 480);
    let mut sheet = RgbaImage::new(3 * size.0, 2 * size.1);
    for i in 0..6 {
        let mut gaze = if i < 4 {
            Gaze::at(globe.kind)
        } else {
            Gaze::planet(globe.kind)
        };
        match i {
            0..4 => gaze.move_by(-FRAC_PI_2 / gaze.reach() * i as f32, 0.0),
            4 => {}
            _ => gaze.move_by(0.0, 100.0),
        }
        let mut print = developer.print(&original);
        let view = developer.picture(size, |pass| {
            let place = Place::all(size.0, size.1);
            developer.draw_around(pass, &mut print, &Edit::default(), (&globe, &gaze), place);
        })?;
        let view = RgbaImage::from_raw(size.0, size.1, view.rgba).context("bad size")?;
        let (x, y) = (i % 3 * size.0, i / 3 * size.1);
        imageops::replace(&mut sheet, &view, x.into(), y.into());
    }
    image::DynamicImage::from(sheet).to_rgb8().save(to)?;
    Ok(())
}

fn report(name: &str, mut times: Vec<f64>) {
    times.sort_unstable_by(f64::total_cmp);
    let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
    println!(
        "{name:<34} median {:6.2} ms   99% {:6.2} ms   worst {:6.2} ms",
        at(0.5),
        at(0.99),
        at(1.0)
    );
}

/// Everything at once, so that no part of the shader is skipped.
fn heavy(step: usize) -> Edit {
    let mut edit = Edit {
        look: Some(looks::film()[0].1.look(0.8)),
        ..Default::default()
    };
    for (i, slider) in Slider::all().enumerate() {
        let (_, high) = slider.range();
        edit.adjust
            .set(slider, high * (0.2 + 0.1 * ((i + step) as f32).sin()));
    }
    edit.frame.angle = 3.0;
    edit
}

fn speed(photo: &Pixels) -> Result<()> {
    let gpu = Gpu::new()?;
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let developer = Developer::new(&gpu, format);
    let wait = || gpu.device.poll(wgpu::PollType::wait_indefinitely());
    println!("{} x {} pixels", photo.width, photo.height);
    let time = |count: usize, mut run: Box<dyn FnMut(usize) -> Result<()> + '_>| {
        let mut times = Vec::new();
        for i in 0..count {
            let started = Instant::now();
            run(i)?;
            times.push(started.elapsed().as_secs_f64() * 1e3);
        }
        anyhow::Ok(times)
    };
    let mut original = developer.load(photo)?;
    let loads = Box::new(|_| {
        original = developer.load(photo)?;
        wait()?;
        Ok(())
    });
    report("load a photo", time(10, loads)?);

    // The screen of a 14" MacBook Pro.
    let screen = (3024, 1964);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: screen.0,
            height: screen.1,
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
    let mut print = developer.print(&original);
    let mut draw = |edit: &Edit, width: f32, gaze: Option<&Gaze>| {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let height = width * photo.height as f32 / photo.width as f32;
        let left = (screen.0 as f32 - width) / 2.0;
        let top = (screen.1 as f32 - height) / 2.0;
        let place = Place::new([left, top, width, height], screen);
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
            match original.globe.as_ref().zip(gaze) {
                Some(around) => {
                    let place = Place::all(screen.0, screen.1);
                    developer.draw_around(&mut pass, &mut print, edit, around, place);
                }
                None => developer.draw(&mut pass, &mut print, edit, place),
            }
        }
        gpu.queue.submit([encoder.finish()]);
    };
    for (name, width) in [
        ("fills the screen", 3024.0),
        ("at twice its size", photo.width as f32 * 2.0),
    ] {
        let mut run = |edit: &Edit| {
            draw(edit, width, None);
            wait()?;
            anyhow::Ok(())
        };
        let nothing = Edit::default();
        let plain = time(200, Box::new(|_| run(&nothing)))?;
        report(&format!("no edit, {name}"), plain);
        let edits: Vec<Edit> = (0..300).map(heavy).collect();
        let all = time(300, Box::new(|i| run(&edits[i])))?;
        report(&format!("everything changes, {name}"), all);
    }
    let edits: Vec<Edit> = (0..300).map(heavy).collect();
    if let Some(globe) = &original.globe {
        for (name, start) in [
            ("around", Gaze::at(globe.kind)),
            ("a planet", Gaze::planet(globe.kind)),
        ] {
            for (what, edit) in [("no edit", None), ("everything changes", Some(&edits))] {
                let mut gaze = start;
                let run = |i: usize| {
                    gaze.move_by(0.02, 0.0);
                    let edit = edit.map_or_else(Edit::default, |edits| edits[i].clone());
                    draw(&edit, 0.0, Some(&gaze));
                    wait()?;
                    Ok(())
                };
                report(&format!("{what}, {name}"), time(300, Box::new(run))?);
            }
        }
    }
    let sent = time(
        300,
        Box::new(|i| {
            draw(&edits[i], 3024.0, None);
            // Only the part the UI thread does.
            Ok(())
        }),
    )?;
    wait()?;
    report("the UI thread's share", sent);
    let small = (512, 512 * photo.height / photo.width);
    let thumbs = Box::new(|i: usize| developer.develop(&original, &edits[i], small).map(drop));
    report("a thumbnail, read back", time(100, thumbs)?);
    let exports = Box::new(|i: usize| {
        let size = edits[i].frame.size((photo.width, photo.height));
        developer.develop(&original, &edits[i], size).map(drop)
    });
    report("full size, read back", time(10, exports)?);
    Ok(())
}

fn sheet(photo: &Pixels, to: &str) -> Result<()> {
    const COLUMNS: usize = 8;
    let developer = Developer::new(&Gpu::new()?, wgpu::TextureFormat::Rgba8UnormSrgb);
    let original = developer.load(photo)?;
    let mut edits = vec![Edit::default()];
    let mut better = Edit::default();
    let size = (360, 360 * photo.height / photo.width);
    let small = developer.develop(&original, &Edit::default(), size)?;
    let remedy = Remedy::of(&small).context("an empty photo")?;
    remedy.switch(&Fix::ALL, true, &mut better);
    println!("auto: {}", better.to_json());
    edits.push(better);
    edits.resize(COLUMNS, Edit::default());
    edits.extend(looks::film().iter().map(|(_, look)| Edit {
        look: Some(look.look(1.0)),
        ..Default::default()
    }));
    for slider in Slider::all().filter(|s| ![Group::Mixer, Group::Toning].contains(&s.group())) {
        let (low, high) = slider.range();
        for value in [low, high] {
            let mut edit = Edit::default();
            edit.adjust.set(slider, value);
            edits.push(edit);
        }
    }
    let rows = edits.len().div_ceil(COLUMNS) as u32;
    let mut all = RgbaImage::new(size.0 * COLUMNS as u32, size.1 * rows);
    for (i, edit) in edits.iter().enumerate() {
        let picture = developer.develop(&original, edit, size)?;
        let picture = RgbaImage::from_raw(size.0, size.1, picture.rgba).context("size")?;
        let (x, y) = ((i % COLUMNS) as u32 * size.0, (i / COLUMNS) as u32 * size.1);
        imageops::replace(&mut all, &picture, x as i64, y as i64);
    }
    all.save(to)?;
    Ok(())
}
