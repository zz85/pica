//! Renders real frames and checks the pixels.

use pica_grid::{
    Area, BACKGROUND, Caption, Gpu, Grid, Layout, List, Plan, Remark, Strip, Style, Touch,
};
use pica_library::{Marks, Place, Stack, Thumbs, TileStore, tiles};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const WIDTH: u32 = 1536;
const HEIGHT: u32 = 960;
const COUNT: u32 = 60_000;

fn color(photo: u32) -> [u8; 3] {
    [
        (photo * 37 % 251) as u8,
        (photo * 91 % 241) as u8,
        (photo / 7 * 53 % 239) as u8,
    ]
}

/// A store that is gone from disk once it's closed.
fn temporary<T>(name: &str, open: impl Fn(&std::path::Path) -> anyhow::Result<T>) -> Arc<T> {
    let path = std::env::temp_dir().join(format!("pica-{name}-{}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let store = open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    Arc::new(store)
}

fn thumbs(name: &str) -> Arc<Thumbs> {
    temporary(&format!("{name}-thumbs"), Thumbs::open)
}

/// Every photo, from new to old.
fn everything() -> Arc<[u32]> {
    (0..COUNT).rev().collect()
}

fn paint(store: &TileStore, photo: u32, [r, g, b]: [u8; 3]) {
    let tiles = tiles::encode(&[r, g, b, 255].repeat(64 * 64));
    for (level, tile) in tiles.iter().enumerate() {
        store.write(level, photo, tile).unwrap();
    }
}

fn solid_store(name: &str, color: impl Fn(u32) -> [u8; 3]) -> Arc<TileStore> {
    let store = temporary(name, TileStore::open);
    let mut levels = [Vec::new(), Vec::new(), Vec::new()];
    for index in 0..COUNT {
        let [r, g, b] = color(index);
        let smallest = tiles::encode(&[r, g, b, 255].repeat(64 * 64));
        // A flat picture is the same block repeated at every size.
        for (level, out) in levels.iter_mut().enumerate() {
            out.extend(smallest[0][..16].repeat(tiles::tile_bytes(level) / 16));
        }
    }
    for (level, bytes) in levels.iter().enumerate() {
        store.write(level, 0, bytes).unwrap();
    }
    store
}

struct Screen {
    gpu: Gpu,
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
}

impl Screen {
    fn new() -> Self {
        let gpu = Gpu::new().unwrap();
        let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (WIDTH * HEIGHT * 4) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Self {
            gpu,
            texture,
            buffer,
        }
    }

    fn grid(&self, store: Arc<TileStore>, thumbs: Arc<Thumbs>) -> Grid {
        self.marked(store, thumbs, Arc::default())
    }

    fn marked(&self, store: Arc<TileStore>, thumbs: Arc<Thumbs>, marks: Arc<Marks>) -> Grid {
        let size = (WIDTH, HEIGHT, 2.0);
        let format = self.texture.format();
        let mut grid = Grid::new(
            &self.gpu,
            format,
            store,
            thumbs,
            marks,
            &Arc::default(),
            size,
        );
        grid.show(everything(), false);
        self.finish(&mut grid);
        grid
    }

    /// Draws until nothing is loading or moving.
    fn finish(&self, grid: &mut Grid) -> Vec<u8> {
        let started = Instant::now();
        loop {
            let (info, pixels) = self.draw(grid);
            if !info.busy {
                return pixels;
            }
            // Without a graphics card, a frame can take a tenth of a second.
            let late = started.elapsed() > Duration::from_secs(60);
            assert!(!late, "never finished: {info:?}");
        }
    }

    fn draw(&self, grid: &mut Grid) -> (pica_grid::FrameInfo, Vec<u8>) {
        self.read(|encoder, target| grid.draw(encoder, target))
    }

    fn read(
        &self,
        draw: impl FnOnce(&mut wgpu::CommandEncoder, &wgpu::TextureView) -> pica_grid::FrameInfo,
    ) -> (pica_grid::FrameInfo, Vec<u8>) {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let info = draw(&mut encoder, &self.texture.create_view(&Default::default()));
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(WIDTH * 4),
                    rows_per_image: None,
                },
            },
            self.texture.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        self.buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.unwrap());
        self.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        let pixels = self.buffer.slice(..).get_mapped_range().unwrap().to_vec();
        self.buffer.unmap();
        (info, pixels)
    }
}

/// Every photo on screen, with its position and the color in its middle.
fn shown(grid: &Grid, pixels: &[u8]) -> Vec<(u32, u32, [u8; 3])> {
    let (layout, front) = grid.camera.layouts();
    assert!(front.is_none(), "check only settled frames");
    let mut shown = Vec::new();
    for position in layout.visible(HEIGHT as f64, grid.camera.count()) {
        let (x, y) = layout.center_of(position);
        if (0.0..WIDTH as f64).contains(&x) && (0.0..HEIGHT as f64).contains(&y) {
            let at = (y as usize * WIDTH as usize + x as usize) * 4;
            let color = pixels[at..at + 3].try_into().unwrap();
            shown.push((position, grid.photos()[position as usize], color));
        }
    }
    assert!(!shown.is_empty(), "nothing on screen");
    shown
}

fn close(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
}

/// Every photo must be drawn in its place, in its own color.
fn check(grid: &Grid, pixels: &[u8], what: &str) {
    for (position, photo, got) in shown(grid, pixels) {
        let want = color(photo);
        assert!(
            close(got, want),
            "{what}: photo {photo} at {position} is {got:?}, expected {want:?}"
        );
    }
}

/// How many photos are in a row of squares.
fn cols(layout: &Layout) -> u32 {
    match layout.plan {
        Plan::Squares { cols, .. } => cols,
        _ => panic!("not squares"),
    }
}

fn random() -> impl FnMut(u32) -> u32 {
    let mut seed = 11u32;
    move |n| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 8) % n
    }
}

#[test]
fn every_photo_is_drawn_in_its_place() {
    let screen = Screen::new();
    let mut grid = screen.grid(solid_store("solid", color), thumbs("solid"));
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        for target in [0, 41_000, 41_300, 40_100, COUNT - 1, 12, 30_000] {
            grid.camera.jump_to(target);
            let (_, pixels) = screen.draw(&mut grid);
            check(&grid, &pixels, &format!("level {level} at {target}"));
        }
        for step in 0..25 {
            grid.camera
                .scroll_by(if step % 5 == 0 { 900.0 } else { -431.7 });
            let (_, pixels) = screen.draw(&mut grid);
            check(&grid, &pixels, &format!("level {level} scroll {step}"));
        }
    }
}

#[test]
fn a_strip_of_photos_is_drawn_over_what_is_there() {
    let screen = Screen::new();
    let mut grid = screen.grid(solid_store("strip", color), thumbs("strip"));
    grid.camera.jump_to(20_000);
    let cell = 100.0;
    let area = Area {
        x: 60.0,
        y: HEIGHT as f64 - cell,
        width: WIDTH as f64 - 200.0,
        height: cell,
    };
    let y = area.y;
    for position in [0.0, 1.5, 20_000.0, 41_234.25, COUNT as f64 - 1.0] {
        let strip = Strip {
            columns: grid.columns().clone(),
            middle: position,
            area,
            alpha: 1.0,
            open: None,
            risen: 0.0,
            room: 3,
            past: 0.0,
        };
        screen.finish(&mut grid);
        let started = Instant::now();
        let pixels = loop {
            let (info, pixels) =
                screen.read(|encoder, target| grid.draw_strip(encoder, target, &strip));
            if !info.busy {
                break pixels;
            }
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "never finished"
            );
        };
        let at = |x: f64, y: f64| -> [u8; 3] {
            let at = (y as usize * WIDTH as usize + x as usize) * 4;
            pixels[at..at + 3].try_into().unwrap()
        };
        let run = strip.layout().visible(cell, COUNT);
        assert!(run.contains(&(position.round() as u32)) && run.len() as f64 * cell < 2000.0);
        for index in run {
            let x = area.x + strip.layout().center_of(index).0;
            if area.contains(x, y) {
                let (got, want) = (at(x, y + cell / 2.0), color(grid.photos()[index as usize]));
                assert!(
                    close(got, want),
                    "{index} at {position}: {got:?}, expected {want:?}"
                );
                assert_eq!(strip.hit(x, y + 5.0), Some(index));
            }
        }
        assert_eq!(strip.hit(300.0, y - 5.0), None);
        // Above it is still the grid.
        let (layout, _) = grid.camera.layouts();
        let first = layout.visible(HEIGHT as f64, COUNT).start + 2 * cols(&layout);
        let (x, y) = layout.center_of(first);
        assert!(close(at(x, y), color(grid.photos()[first as usize])));
    }

    // Fading the grid leaves the background.
    grid.visible = 0.0;
    let (_, pixels) = screen.draw(&mut grid);
    let background = pica_edit::color::encode(BACKGROUND.r as f32) * 255.0;
    assert!(
        pixels
            .chunks(4)
            .all(|p| (p[0] as f32 - background).abs() < 1.5)
    );
}

#[test]
fn zooming_out_and_back_stays_correct() {
    let screen = Screen::new();
    let mut grid = screen.grid(solid_store("zoom", color), thumbs("zoom"));
    grid.camera.jump_to(33_333);
    for factor in [0.9f64, 1.1, 0.8, 1.25] {
        for _ in 0..30 {
            grid.camera.zoom_by(factor, 700.0, 300.0);
            screen.draw(&mut grid);
        }
        grid.camera.end_zoom();
        let pixels = screen.finish(&mut grid);
        check(&grid, &pixels, &format!("after zooming by {factor}"));
    }
}

/// Photos coming and going must not disturb what's on screen.
#[test]
fn the_list_can_change_at_any_time() {
    let screen = Screen::new();
    let mut grid = screen.grid(solid_store("list", color), thumbs("list"));
    let mut random = random();
    let mut hidden: Vec<u32> = Vec::new();
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        for step in 0..60 {
            match random(6) {
                0 => grid.camera.jump_to(random(COUNT)),
                1 => grid.camera.jump_to(0),
                _ => grid.camera.scroll_by(random(700) as f64 - 350.0),
            }
            if step % 2 == 0 {
                screen.draw(&mut grid);
            }
            // Mostly small changes near what's on screen, sometimes large ones.
            let here = grid.photos()[grid.camera.center() as usize];
            let spread = [30, 3000, COUNT][random(3) as usize];
            hidden.retain(|_| random(3) == 0);
            for _ in 0..random(40) {
                hidden.push((here + random(spread)).saturating_sub(spread / 2));
            }
            let list: Arc<[u32]> = match random(12) {
                0 => (0..COUNT).filter(|p| p % 7 == step % 7).collect(),
                _ => (0..COUNT).rev().filter(|p| !hidden.contains(p)).collect(),
            };
            let place = |grid: &Grid, photo: u32| {
                let position = grid.position_of(photo)?;
                Some(grid.camera.layouts().0.center_of(position).1)
            };
            let top = grid.camera.at_top();
            let before = place(&grid, here);
            grid.show(list, true);
            let what = format!("level {level} step {step}");
            let after = place(&grid, here);
            if top {
                assert!(grid.camera.at_top(), "{what}: left the top");
            } else if let (Some(before), Some(after)) = (before, after) {
                let ends = grid
                    .camera
                    .layouts()
                    .0
                    .visible(HEIGHT as f64, grid.camera.count());
                if ends.start > 0 && ends.end < grid.camera.count() {
                    assert!(
                        (before - after).abs() < 0.01,
                        "{what}: {before} became {after}"
                    );
                }
            }
            let (_, pixels) = screen.draw(&mut grid);
            check(&grid, &pixels, &what);
        }
    }
    grid.show(List::default(), true);
    screen.finish(&mut grid);
    grid.show(everything(), true);
    let pixels = screen.finish(&mut grid);
    check(&grid, &pixels, "after being empty");
}

fn grey_jpeg(shade: u8, width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb([shade; 3]));
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
        .encode_image(&picture)
        .unwrap();
    out
}

#[test]
fn sharp_thumbnails_replace_tiles_once_decoded() {
    let screen = Screen::new();
    let shade = |photo: u32| 60 + (photo % 4) as u8 * 40;
    let thumbs = thumbs("sharp");
    let places = [(768, 512), (512, 513), (400, 300), (100, 90)];
    let places: Vec<_> = (0..4)
        .zip(places)
        .map(|(photo, (w, h))| thumbs.append(&grey_jpeg(shade(photo), w, h)).unwrap())
        .collect();
    thumbs.set_all(
        (0..COUNT)
            .map(|photo| places[photo as usize % 4].number() as u64)
            .collect(),
    );
    let mut grid = screen.grid(solid_store("sharp", |_| [0, 0, 0]), thumbs);
    let sharp = |grid: &Grid, pixels: &[u8], what: &str| {
        for (_, photo, got) in shown(grid, pixels) {
            let want = shade(photo);
            assert!(
                close(got, [want; 3]),
                "{what}, photo {photo}: {got:?} not {want}"
            );
        }
    };
    for level in grid.camera.levels().len() - 4..grid.camera.levels().len() {
        grid.camera.set_level(level);
        for target in [500, 20_000, 700] {
            grid.camera.jump_to(target);
            let pixels = screen.finish(&mut grid);
            sharp(&grid, &pixels, &format!("level {level} at {target}"));
        }
        // They stay sharp in the very next frame when others are added and
        // removed around them, even though most move to another cell.
        let list = grid.photos().clone();
        let middle = grid.camera.center() as usize;
        let mut fewer = list.to_vec();
        fewer.remove(middle - 1);
        fewer.drain(..77);
        let fewer: Arc<[u32]> = fewer.into();
        for (list, what) in [(fewer, "removing"), (list, "adding")] {
            screen.finish(&mut grid);
            grid.show(list, true);
            let (info, pixels) = screen.draw(&mut grid);
            let blurry = shown(&grid, &pixels)
                .iter()
                .filter(|(_, photo, got)| !close(*got, [shade(*photo); 3]))
                .count();
            assert!(
                blurry <= 2,
                "{what} at level {level}: {blurry} blurry, {info:?}"
            );
        }
        assert!(grid.take_unsharp().is_none_or(<[u32]>::is_empty));
    }
}

#[test]
fn photos_without_a_picture_are_asked_for_and_then_appear() {
    let screen = Screen::new();
    let store = temporary("blank", TileStore::open);
    let thumbs = thumbs("blank");
    let mut grid = screen.grid(store.clone(), thumbs.clone());
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        grid.camera.jump_to(1000 + level as u32 * 3000);
        let pixels = screen.finish(&mut grid);
        for (_, photo, got) in shown(&grid, &pixels) {
            assert!(
                close(got, [0x24; 3]),
                "photo {photo} is {got:?} while empty"
            );
        }
        let wanted = grid.take_unsharp().unwrap().to_vec();
        assert!(grid.take_unsharp().is_none());
        let on_screen: Vec<u32> = shown(&grid, &pixels).iter().map(|s| s.1).collect();
        assert!(wanted.iter().filter(|p| on_screen.contains(p)).count() >= on_screen.len().min(50));
        let middle = grid.position_of(wanted[0]).unwrap();
        assert!(middle.abs_diff(grid.camera.center()) <= cols(&grid.camera.layout()));

        // One arrives with only tiles, the other also with a thumbnail.
        let (first, second) = (wanted[0], wanted[1]);
        paint(&store, first, [200, 60, 60]);
        paint(&store, second, [60, 60, 60]);
        let place = thumbs.append(&grey_jpeg(60, 600, 512)).unwrap();
        thumbs.set(second, Some(place));
        grid.refresh(&[first, second]);
        let pixels = screen.finish(&mut grid);
        for (_, photo, got) in shown(&grid, &pixels) {
            let want = match photo {
                p if p == first => [200, 60, 60],
                p if p == second => [60; 3],
                _ => [0x24; 3],
            };
            assert!(
                close(got, want),
                "level {level}, photo {photo}: {got:?} not {want:?}"
            );
        }
        let wanted = grid.take_unsharp().unwrap().to_vec();
        assert!(!wanted.contains(&second));
        // Without a thumbnail, it's only good enough for small cells.
        let large = grid.camera.cell() > 70.0;
        assert_eq!(wanted.contains(&first), large, "level {level}");
    }
}

/// Photos with bars from red to blue across, or stripes down if they're high.
/// Each tenth is in another color.
fn bars(width: u32, height: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(width, height, |x, y| {
        let part = match width >= height {
            true => (x as f32 + 0.5) / width as f32,
            false => (y as f32 + 0.5) / height as f32,
        };
        image::Rgb(bar(part))
    });
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .encode_image(&picture)
        .unwrap();
    out
}

fn bar(part: f32) -> [u8; 3] {
    let tenth = (part * 10.0) as u8;
    [240 - tenth * 24, 40 + tenth % 2 * 90, 20 + tenth * 24]
}

/// Photos of these sizes in turn, in sections of 20, and one that's shown for
/// four others.
fn album(name: &str, screen: &Screen, sizes: &[(u32, u32)]) -> Grid {
    let thumbs = thumbs(name);
    let places: Vec<_> = sizes
        .iter()
        .map(|(w, h)| thumbs.append(&bars(*w, *h)).unwrap().number() as u64)
        .collect();
    let of = |photo: u32| photo as usize % sizes.len();
    thumbs.set_all((0..COUNT).map(|photo| places[of(photo)]).collect());
    let mut grid = screen.grid(solid_store(name, |_| [128; 3]), thumbs);
    let photos = everything();
    let shape = |photo: &u32| sizes[of(*photo)].0 as f32 / sizes[of(*photo)].1 as f32;
    let stack = |photo: &u32| match photo % 10 {
        3 => Stack::Folded(4),
        7 => Stack::Unfolded(3),
        5 | 6 => Stack::Follows(3),
        _ => Stack::No,
    };
    let list = List {
        shapes: photos.iter().map(shape).collect(),
        stacks: photos.iter().map(stack).collect(),
        videos: Arc::new(
            (0..COUNT)
                .filter(|p| p % 10 == 5)
                .map(|p| (p, 83.0))
                .collect(),
        ),
        sections: (0..COUNT / 20).map(|i| i * 20).collect(),
        captions: Some(Arc::new(|number| Caption {
            title: format!("Trip {number}"),
            detail: "20 photos".into(),
        })),
        photos,
        ..List::default()
    };
    grid.show(list, false);
    grid
}

fn pixel(pixels: &[u8], x: f64, y: f64) -> Option<[u8; 3]> {
    let inside = (0.0..WIDTH as f64).contains(&x) && (0.0..HEIGHT as f64).contains(&y);
    let at = (y as usize * WIDTH as usize + x as usize) * 4;
    inside.then(|| pixels[at..at + 3].try_into().unwrap())
}

fn is_accent(color: [u8; 3]) -> bool {
    color[2] > 240 && color[0] < 80
}

/// How many pixels of an area are at least this light.
fn light(pixels: &[u8], area: Area, least: u8) -> usize {
    let (left, top) = (area.x as i64, area.y as i64);
    let spots = (0..area.height as i64).flat_map(|y| (0..area.width as i64).map(move |x| (x, y)));
    spots
        .filter_map(|(x, y)| pixel(pixels, (left + x) as f64, (top + y) as f64))
        .filter(|color| color.iter().all(|c| *c >= least))
        .count()
}

#[test]
fn rows_show_all_of_every_photo() {
    let screen = Screen::new();
    let sizes = [
        (768, 512),
        (512, 683),
        (683, 512),
        (2048, 410),
        (512, 512),
        (910, 512),
        (512, 910),
    ];
    let mut grid = album("rows", &screen, &sizes);
    let mut list = grid.list().clone();
    list.stacks = Arc::default();
    list.videos = Arc::default();
    grid.show(list, false);
    screen.finish(&mut grid);
    grid.camera.set_style(Style::Rows);
    let levels = grid.camera.levels().len();
    let rows: Vec<usize> = (0..levels)
        .filter(|level| {
            grid.camera.set_level(*level);
            grid.camera.layout().is_rows()
        })
        .collect();
    assert!(rows.len() >= 4, "{rows:?}");
    for level in rows {
        grid.camera.set_level(level);
        for target in [0, 31_234, COUNT - 1] {
            grid.camera.jump_to(target);
            let pixels = screen.finish(&mut grid);
            let layout = grid.camera.layout();
            let mut whole = 0;
            for position in layout.visible(HEIGHT as f64, COUNT) {
                let place = layout.place_of(position);
                let (width, height) = sizes[grid.photos()[position as usize] as usize % 7];
                let shown = place.width / place.height;
                let shape = width as f64 / height as f64;
                assert!((shown / shape - 1.0).abs() < 0.02, "{shown} not {shape}");
                for tenth in 0..10 {
                    let part = (tenth as f64 + 0.5) / 10.0;
                    let (x, y) = match width >= height {
                        true => (part, 0.6),
                        false => (0.4, part),
                    };
                    let (x, y) = (place.x + x * place.width, place.y + y * place.height);
                    let Some(got) = pixel(&pixels, x, y) else {
                        continue;
                    };
                    let want = bar(part as f32);
                    let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
                    assert!(
                        off < Some(30),
                        "level {level}, {width}x{height} at {part}: {got:?} not {want:?}"
                    );
                    whole += 1;
                }
            }
            assert!(whole >= 10, "level {level}: only {whole} looked at");
        }
    }
}

/// Someone's card shows their face, wherever in the photo that is.
#[test]
fn cards_show_the_part_that_matters() {
    let screen = Screen::new();
    let mut grid = album("faces", &screen, &[(768, 512)]);
    let mut list = grid.list().clone();
    list.stacks = Arc::default();
    // Every third has nothing to point out.
    let part = |photo: &u32| {
        let left = (photo % 8 + 1) as f32 / 10.0;
        (!photo.is_multiple_of(3)).then_some(Place {
            left,
            top: 0.3,
            width: 0.1,
            height: 0.15,
        })
    };
    list.parts = list.photos.iter().map(part).collect();
    grid.show(list.clone(), false);
    let look = |grid: &mut Grid, parts: bool| {
        let pixels = screen.finish(grid);
        let layout = grid.camera.layout();
        let mut seen = [0; 2];
        for position in layout.visible(HEIGHT as f64, COUNT) {
            let place = layout.place_of(position);
            let photo = grid.photos()[position as usize];
            let face = part(&photo).filter(|_| parts);
            for across in [0.03, 0.42, 0.58, 0.97] {
                let (middle, wide) = match face {
                    Some(face) => (face.left + 0.05, 0.17),
                    None if layout.is_rows() => (0.5, 1.0),
                    None => (0.5, 512.0 / 768.0),
                };
                let (x, y) = (across as f64 * place.width, 0.6 * place.height);
                let Some(got) = pixel(&pixels, place.x + x, place.y + y) else {
                    continue;
                };
                let want = bar(middle + (across - 0.5) * wide);
                let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(b)).max();
                assert!(off < Some(40), "{photo} at {across}: {got:?} not {want:?}");
                seen[usize::from(face.is_some())] += 1;
            }
        }
        seen
    };
    grid.camera.set_style(Style::Cards);
    let mut middles = 0;
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        let seen = look(&mut grid, true);
        assert!(seen[1] >= 8, "level {level}: {seen:?}");
        middles += seen[0];
    }
    assert!(middles >= 12, "only {middles}");
    // Rows show everything there is, and without parts there are only middles.
    grid.camera.set_style(Style::Rows);
    assert_eq!(look(&mut grid, false)[1], 0);
    grid.camera.set_style(Style::Cards);
    look(&mut grid, true);
    list.parts = Arc::default();
    grid.show(list, true);
    look(&mut grid, false);
}

/// Stacks can be seen and unfolded there, too. The shots of the one that's open are
/// above each other.
#[test]
fn a_strip_shows_stacks_and_lets_their_shots_rise() {
    let screen = Screen::new();
    let mut grid = album("strip-stacks", &screen, &[(768, 512)]);
    let cell = 112.0;
    // The second of three.
    let open = (1_000..).find(|at| grid.photos()[*at as usize] % 10 == 6);
    let open = open.unwrap();
    let columns = grid.columns().clone();
    let strip = Strip {
        middle: columns.column_of(open) as f64,
        columns,
        area: Area {
            x: 40.0,
            y: HEIGHT as f64 - cell - 12.0,
            width: WIDTH as f64 - 300.0,
            height: cell,
        },
        alpha: 1.0,
        open: None,
        risen: 0.0,
        room: 4,
        past: 0.0,
    };
    let risen = Strip {
        open: Some(open),
        risen: 1.0,
        ..strip.clone()
    };
    for strip in [strip, risen] {
        screen.finish(&mut grid);
        let started = Instant::now();
        let pixels = loop {
            let draw = |encoder: &mut _, target: &_| grid.draw_strip(encoder, target, &strip);
            let (info, pixels) = screen.read(draw);
            if !info.busy {
                break pixels;
            }
            assert!(started.elapsed() < Duration::from_secs(10));
        };
        let (canvas, layout) = (strip.canvas(), strip.layout());
        let mut seen = [0; 10];
        for position in layout.visible(canvas.height, COUNT) {
            let place = layout.place_of(position);
            let end = place.x + place.width;
            if place.x < 0.0 || end > canvas.width {
                continue;
            }
            let photo = grid.photos()[position as usize];
            let kind = photo as usize % 10;
            seen[kind] += 1;
            let up = (position.abs_diff(open) <= 1 && strip.risen > 0.0)
                .then(|| f64::from(position + 1 - open));
            let row = strip.area.y - canvas.y;
            assert_eq!(place.y, row - up.unwrap_or(0.0) * cell);
            // The number is on the one in the row, and blue if the others are above.
            let (x, y) = (end - 24.0, place.y + 28.0);
            let stack = [3, 7].contains(&kind);
            assert_eq!(grid.touched(x, y), stack.then_some(Touch::Stack(photo)));
            let spot = |x: f64, y: f64| pixel(&pixels, canvas.x + x, canvas.y + y).unwrap();
            assert_eq!(
                is_accent(spot(end - 13.0, place.y + 14.0)),
                stack && up.is_some()
            );
            let words = |y: f64| {
                let area = Area {
                    x: canvas.x + end - 60.0,
                    y: canvas.y + y,
                    width: 50.0,
                    height: 36.0,
                };
                light(&pixels, area, 200)
            };
            assert_eq!(words(place.y + 10.0) > 20, stack, "photo {photo}");
            let long = words(place.y + place.height - 46.0);
            assert_eq!(long > 40, kind == 5, "photo {photo}: {long}");
            // A line connects them.
            for y in [place.y + 30.0, place.y + cell - 2.0] {
                let line = up.is_some() && (y < place.y + place.height || kind != 7);
                assert_eq!(is_accent(spot(place.x + 2.0, y)), line, "photo {photo}");
            }
            assert!(!is_accent(spot(place.x + 30.0, place.y + 2.0)));
            let middle = (canvas.x + place.x + 50.0, canvas.y + place.y + 50.0);
            assert_eq!(strip.hit(middle.0, middle.1), Some(position));
        }
        let all = seen.iter().enumerate();
        let hidden = all.filter(|(_, seen)| **seen == 0).map(|(kind, _)| kind);
        let hidden: Vec<_> = hidden.collect();
        // What's behind them is dark, and the grid everywhere else.
        let beside = canvas.x + layout.place_of(open - 1).x - 5.0;
        let dark = |up: f64| {
            let y = strip.area.y - up * cell + 50.0;
            pixel(&pixels, beside, y).unwrap() == [26; 3]
        };
        match strip.tower() {
            None => assert_eq!((hidden, dark(1.0)), (vec![5, 6], false)),
            Some(_) => {
                assert_eq!((seen[5], seen[6], hidden.len()), (1, 1, 0));
                assert_eq!([1.0, 2.0, 4.0].map(dark), [true, true, false]);
            }
        }
    }
    // Once the grid is back, it's the one that's clicked.
    screen.finish(&mut grid);
    let layout = grid.camera.layout();
    let run = layout.visible(HEIGHT as f64, COUNT);
    let first = run.clone().find(|at| grid.photos()[*at as usize] % 10 == 3);
    let place = layout.place_of(first.unwrap());
    let touched = grid.touched(place.x + place.width - 24.0, place.y + 28.0);
    let photo = grid.photos()[first.unwrap() as usize];
    assert_eq!(touched, Some(Touch::Stack(photo)));
}

/// Where a photo is cut into pieces must not be visible.
#[test]
fn pieces_of_a_photo_fit_together() {
    let screen = Screen::new();
    let mut grid = album("pieces", &screen, &[(2048, 512)]);
    let smooth = image::RgbImage::from_fn(2048, 512, |x, _| image::Rgb([(x / 9) as u8; 3]));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 97)
        .encode_image(&smooth)
        .unwrap();
    let thumbs = temporary("smooth", Thumbs::open);
    let place = thumbs.append(&jpeg).unwrap().number() as u64;
    thumbs.set_all(vec![place; COUNT as usize]);
    let list = grid.list().clone();
    grid = screen.grid(solid_store("smooth", |_| [128; 3]), thumbs);
    grid.show(list, false);
    grid.camera.set_style(Style::Rows);
    for level in grid.camera.levels().len() - 3..grid.camera.levels().len() {
        grid.camera.set_level(level);
        let pixels = screen.finish(&mut grid);
        let place = grid.camera.layout().place_of(0);
        assert!(place.width > 700.0);
        // Below what's drawn in the corner.
        let y = place.y + place.height * 0.7;
        let mut last = 0u8;
        for x in place.x as u32 + 8..(place.x + place.width) as u32 - 8 {
            let got = pixel(&pixels, x as f64, y).unwrap()[0];
            assert!(
                got + 2 >= last && got <= last.saturating_add(4) || last == 0,
                "level {level}: {last} then {got} at {x}"
            );
            last = got;
        }
        assert!(last > 200);
    }
}

#[test]
fn changing_the_style_and_zooming_out_of_rows_stays_correct() {
    let screen = Screen::new();
    let mut grid = screen.grid(solid_store("styles", color), thumbs("styles"));
    let mut random = random();
    let list = List {
        shapes: (0..COUNT)
            .map(|i| [1.5, 0.75, 1.33, 4.0][i as usize % 4])
            .collect(),
        ..trips()
    };
    grid.show(list, false);
    let styles = [Style::Rows, Style::Cards, Style::Squares, Style::Timeline];
    for step in 0..60 {
        grid.camera.jump_to(random(COUNT));
        grid.camera.set_style(styles[random(4) as usize]);
        for _ in 0..random(12) {
            match random(3) {
                0 => grid.camera.scroll_by(random(900) as f64 - 450.0),
                1 => grid
                    .camera
                    .zoom_by(0.8 + random(50) as f64 / 100.0, 400.0, 500.0),
                _ => {
                    let level = random(grid.camera.levels().len() as u32);
                    grid.camera.set_level(level as usize);
                }
            }
            screen.draw(&mut grid);
        }
        if step % 4 == 0 {
            // Right after, and faster than anyone can scroll.
            grid.camera.set_style(styles[(step / 4) % 4]);
            for _ in 0..8 {
                grid.camera.scroll_by(-2500.0);
                screen.draw(&mut grid);
            }
        }
        grid.camera.end_zoom();
        let pixels = screen.finish(&mut grid);
        match grid.camera.style() {
            Style::Timeline => _ = check_timeline(&grid, &pixels, color),
            _ => check(&grid, &pixels, &format!("step {step}")),
        }
    }
}

const MINUTE: i64 = 60_000;

/// A trip every five weeks for years, each with 200 photos in a day and a half.
fn trips() -> List {
    let photos = everything();
    let taken = |at: u32| {
        let (trip, shot) = (at as i64 / 200, at as i64 % 200);
        1_790_000_000_000 - trip * 35 * 24 * 60 * MINUTE - shot * 11 * MINUTE
    };
    let words = |title: String| Caption {
        title,
        detail: String::new(),
    };
    List {
        taken: (0..COUNT).map(taken).collect(),
        worth: photos.iter().map(|p| p.wrapping_mul(0x9e37_79b1)).collect(),
        sections: (0..COUNT / 200).map(|i| i * 200).collect(),
        names: Some(Arc::new(move |number| words(format!("Trip {number}")))),
        details: Some(Arc::new(move |at| words(format!("Photo {at}")))),
        photos,
        ..List::default()
    }
}

/// Every photo must be drawn where the timeline says, from the middle to the
/// corners. Returns how many are in view.
fn check_timeline(grid: &Grid, pixels: &[u8], color: impl Fn(u32) -> [u8; 3]) -> usize {
    let placed = grid.camera.timeline.placed();
    let mut seen = 0;
    for (i, one) in placed.iter().enumerate() {
        assert_eq!(grid.photos()[one.position as usize], one.photo);
        assert_eq!(one.alpha, 1.0);
        let (x, y) = one.area.middle();
        let (right, down) = (one.area.width * 0.4, one.area.height * 0.4);
        for (h, v) in [
            (0.0, 0.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (1.0, -1.0),
            (-1.0, -1.0),
        ] {
            let (x, y) = (x + h * right, y + v * down);
            let covered = placed[i + 1..].iter().any(|p| {
                // Those have a shadow, and the largest says something above it.
                let (around, words) = (44.0, 100.0);
                let area = Area {
                    x: p.area.x - around,
                    y: p.area.y - words,
                    width: p.area.width + 2.0 * around,
                    height: p.area.height + words + around,
                };
                p.focused > one.focused && area.contains(x, y)
            });
            let Some(got) = pixel(pixels, x, y).filter(|_| !covered) else {
                continue;
            };
            let want = color(one.photo);
            assert!(close(got, want), "{one:?} is {got:?}, not {want:?}");
            seen += 1;
        }
    }
    seen / 5
}

#[test]
fn a_timeline_shows_more_the_closer_it_is() {
    let screen = Screen::new();
    // Dark, to tell them from words.
    let dark = |photo| color(photo).map(|c| c / 2);
    let store = solid_store("timeline", dark);
    let mut grid = screen.grid(store.clone(), thumbs("timeline"));
    grid.show(trips(), false);
    grid.camera.set_style(Style::Timeline);
    let pixels = screen.finish(&mut grid);
    let few = check_timeline(&grid, &pixels, dark);
    assert!((10..60).contains(&few), "{few}");
    let ground = grid.camera.timeline.ground();
    let (mut counted, mut named, mut most) = (0, 0, 0);
    for step in 0..14 {
        grid.camera.zoom_by(2.2, 700.0, 400.0);
        if step == 3 {
            // Where there certainly is something.
            grid.camera.jump_to(20_100);
        }
        let pixels = screen.finish(&mut grid);
        most = most.max(check_timeline(&grid, &pixels, dark));
        for pile in grid.camera.timeline.piles() {
            let number = Area {
                x: pile.x - 24.0,
                y: pile.top - 32.0,
                width: 48.0,
                height: 24.0,
            };
            let (x, y) = number.middle();
            if x < 60.0 || x > WIDTH as f64 - 60.0 {
                continue;
            }
            let left = pile.shown < pile.photos;
            assert_eq!(light(&pixels, number, 120) > 8, left, "{pile:?}");
            let span = Touch::Span(pile.from, pile.to);
            assert_eq!(grid.touched(x, y), left.then_some(span));
            counted += left as u32;
        }
        // Names are below the dates. Whatever they are says where it leads.
        let row = ground + 2.0 * 50.0;
        for x in (0..WIDTH).step_by(8) {
            if let Some(Touch::Span(from, to)) = grid.touched(x as f64, row) {
                assert_eq!((to - from) / MINUTE, 199 * 11);
                named += 1;
            }
        }
        assert!(grid.photos().len() == COUNT as usize);
    }
    assert!(counted > 40 && named > 40, "{counted} {named}");
    assert!(most > 60, "{most}");

    // What has just been sharpened, turned or edited looks like it at once.
    grid.camera.zoom_by(1e-9, 0.0, 0.0);
    screen.finish(&mut grid);
    let placed = grid.camera.timeline.placed();
    let (photo, area) = (
        placed[placed.len() / 2].photo,
        placed[placed.len() / 2].area,
    );
    let (x, y) = area.middle();
    paint(&store, photo, [10, 200, 30]);
    grid.refresh(&[photo]);
    let pixels = screen.finish(&mut grid);
    let now = |p: u32| if p == photo { [10, 200, 30] } else { dark(p) };
    assert_eq!(check_timeline(&grid, &pixels, now), few);
    // The same for one that's selected, which has a blue frame.
    grid.selection.only(photo);
    let pixels = screen.finish(&mut grid);
    let frame = pixel(&pixels, area.x + 3.0, y).unwrap();
    assert!(frame[2] > 200 && frame[1] < 160, "{frame:?}");
    assert_eq!(pixel(&pixels, x, y), Some([10, 200, 30]));
}

#[test]
fn a_photo_below_the_mouse_grows_on_the_timeline() {
    let screen = Screen::new();
    let dark = |photo| color(photo).map(|c| c / 2);
    let mut grid = screen.grid(solid_store("lens", dark), thumbs("lens"));
    let shapes = (0..COUNT).map(|i| [1.5, 0.75, 1.0][i as usize % 3]);
    let list = List {
        shapes: shapes.collect(),
        ..trips()
    };
    grid.show(list, false);
    grid.camera.set_style(Style::Timeline);
    screen.finish(&mut grid);
    let slots = grid.camera.timeline.placed().to_vec();
    let mut told = 0;
    for one in slots.iter() {
        let (x, y) = one.area.middle();
        grid.camera.timeline.point(Some((x, y)));
        let pixels = screen.finish(&mut grid);
        check_timeline(&grid, &pixels, dark);
        let large = *grid.camera.timeline.placed().last().unwrap();
        assert_eq!(large.photo, one.photo);
        assert_eq!(grid.camera.hit(x, y), Some(one.position));
        assert!(large.area.width > 3.0 * one.area.width.min(100.0));
        // It isn't cut to a square any more.
        let shape = large.area.width / large.area.height;
        assert!((shape - one.shape as f64).abs() < 0.03, "{large:?}");
        // What it says is above it, or on it if there's no room.
        let words = Area {
            x: large.area.x,
            y: (large.area.y - 90.0).max(0.0),
            width: large.area.width,
            height: 90.0,
        };
        assert!(light(&pixels, words, 200) > 60, "{large:?}");
        told += 1;
    }
    assert!(told > 10);
    // Without the mouse, all is as before.
    grid.camera.timeline.point(None);
    let pixels = screen.finish(&mut grid);
    let after = grid.camera.timeline.placed();
    assert!(after.iter().zip(&slots).all(|(a, b)| a.area == b.area));
    assert_eq!(check_timeline(&grid, &pixels, dark), slots.len());
}

#[test]
fn headings_captions_and_stacks_are_drawn_and_can_be_clicked() {
    let screen = Screen::new();
    let mut grid = album("words", &screen, &[(768, 512), (512, 683)]);
    grid.camera.set_style(Style::Rows);
    let last = grid.camera.levels().len() - 1;
    for (level, target) in [
        (last - 3, 0),
        (last - 3, COUNT - 1),
        (last - 2, 30_000),
        (last - 1, 40_000),
    ] {
        grid.camera.set_level(level);
        grid.camera.jump_to(target);
        let pixels = screen.finish(&mut grid);
        let layout = grid.camera.layout();
        let run = layout.visible(HEIGHT as f64, COUNT);
        let mut headings = 0;
        for section in run.start / 20..=run.end / 20 {
            let Some(area) = layout
                .heading(section)
                .filter(|area| area.y > 0.0 && area.y + area.height < HEIGHT as f64)
            else {
                continue;
            };
            headings += 1;
            // The title is white, what follows it is not.
            let left = Area {
                width: 90.0,
                ..area
            };
            assert!(light(&pixels, left, 200) > 60, "section {section}");
            let (after, far) = (area.x + 160.0, area.x + 400.0);
            let detail = Area {
                x: after,
                width: 80.0,
                ..area
            };
            assert!(light(&pixels, detail, 120) > 30 && light(&pixels, detail, 200) == 0);
            let rest = Area {
                x: far,
                width: area.width - far,
                ..area
            };
            assert_eq!(light(&pixels, rest, 40), 0);
            let middle = area.y + area.height / 2.0;
            assert_eq!(grid.touched(20.0, middle), Some(Touch::Heading(section)));
            assert_eq!(grid.touched(1000.0, middle), None);
            assert_eq!(grid.camera.hit(20.0, middle), None);
        }
        assert!(headings > 0, "level {level} at {target}");
        for position in run {
            let place = layout.place_of(position);
            let photo = grid.photos()[position as usize];
            // How long a video is.
            let end = Area {
                x: place.x + place.width - 70.0,
                y: place.y + place.height - 46.0,
                width: 60.0,
                height: 36.0,
            };
            if end.y + end.height < HEIGHT as f64 {
                let number = light(&pixels, end, 200);
                assert_eq!(number > 40, photo % 10 == 5, "photo {photo}: {number}");
                assert_eq!(grid.touched(end.x + 40.0, end.y + 20.0), None);
            }
            let (x, y) = (place.x + place.width - 24.0, place.y + 28.0);
            if pixel(&pixels, x, y).is_none() {
                continue;
            }
            let stack = [3, 7].contains(&(photo % 10));
            assert_eq!(grid.touched(x, y), stack.then_some(Touch::Stack(photo)));
            let corner = Area {
                x: place.x + place.width - 50.0,
                y: place.y + 10.0,
                width: 40.0,
                height: 36.0,
            };
            let number = light(&pixels, corner, 200);
            assert_eq!(number > 20, stack, "photo {photo}: {number}");
            // It's only blue when all of them are shown.
            let color = pixel(&pixels, x + 10.0, y + 14.0).unwrap();
            assert_eq!(photo % 10 == 7, is_accent(color), "{color:?}");
            // Then there's a line above them, from the first to the last in a row.
            let (top, end) = (place.y + 2.0, place.x + place.width);
            let Some(line) = pixel(&pixels, place.x + 30.0, top) else {
                continue;
            };
            let open = (5..=7).contains(&(photo % 10));
            assert_eq!(open, is_accent(line), "photo {photo}: {line:?}");
            let next = layout.place_of(position + 1);
            if next.y == place.y && next.x > end {
                let gap = pixel(&pixels, (end + next.x) / 2.0, top).unwrap();
                let between = [6, 7].contains(&(photo % 10));
                assert_eq!(between, is_accent(gap), "after {photo}: {gap:?}");
            }
        }
    }

    grid.camera.jump_to(0);
    grid.camera.set_style(Style::Cards);
    let pixels = screen.finish(&mut grid);
    let layout = grid.camera.layout();
    assert!(grid.camera.at_top());
    for position in 0..cols(&layout) {
        let (place, caption) = (layout.place_of(position), layout.caption(position).unwrap());
        assert!(caption.y >= place.y + place.height && caption.height >= 80.0);
        assert!(light(&pixels, caption, 200) > 60, "card {position}");
        let next = layout.slot_of(position + cols(&layout));
        assert!((caption.y + caption.height - next.y).abs() < 7.0);
        let (x, y) = caption.middle();
        assert_eq!(grid.camera.hit(x, y), Some(position));
    }
    // Small squares have no room for any of it.
    grid.camera.set_style(Style::Squares);
    grid.camera.set_level(3);
    screen.finish(&mut grid);
    assert_eq!(grid.touched(20.0, 20.0), None);
}

#[test]
fn selected_photos_are_marked_and_stay_selected() {
    let screen = Screen::new();
    let grey = |_| [90; 3];
    let mut grid = screen.grid(solid_store("selected", grey), thumbs("selected"));
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        grid.camera.jump_to(25_000);
        let middle = grid.camera.center() as usize;
        let range = grid.photos()[middle - 2..middle + 3].to_vec();
        grid.selection.only(range[0]);
        grid.selection.range(&range, range[4]);
        grid.selection.toggle(range[1]);
        assert_eq!(grid.selection.count(), 4);
        let fewer: Arc<[u32]> = (1000..COUNT - 40).rev().collect();
        for list in [fewer, everything()] {
            grid.show(list, true);
            let pixels = screen.finish(&mut grid);
            let (layout, _) = grid.camera.layouts();
            let mut marked = Vec::new();
            for (position, photo, _) in shown(&grid, &pixels) {
                // Just inside the left edge.
                let (x, y) = layout.center_of(position);
                let x = (x - layout.cell / 2.0).round() + 1.0;
                let at = (y as usize * WIDTH as usize + x as usize) * 4;
                if pixels[at + 2] > pixels[at] + 50 {
                    marked.push(photo);
                }
            }
            // A range can start above the screen.
            let on_screen = |p: &u32| shown(&grid, &pixels).iter().any(|s| s.1 == *p);
            let mut want = vec![range[0], range[2], range[3], range[4]];
            want.retain(on_screen);
            assert_eq!(marked, want, "level {level}");
            assert!(!marked.is_empty());
        }
    }
}

#[test]
fn stars_picks_and_rejects_are_drawn_on_photos() {
    use pica_library::{Flag, Mark};
    let screen = Screen::new();
    let marks = Arc::<Marks>::default();
    let store = solid_store("marks", |_| [90; 3]);
    let mut grid = screen.marked(store, thumbs("marks"), marks.clone());
    let mark = |stars, flag| Mark::default().with_stars(stars).with_flag(flag);
    let all = [
        mark(0, Flag::Undecided),
        mark(1, Flag::Undecided),
        mark(5, Flag::Undecided),
        mark(0, Flag::Pick),
        mark(3, Flag::Pick),
        mark(4, Flag::Reject),
    ];
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        grid.camera.jump_to(25_000);
        let middle = grid.camera.center() as usize;
        let photos = grid.photos()[middle - 3..middle + 3].to_vec();
        for (&photo, mark) in photos.iter().zip(all) {
            marks.set(photo, mark);
        }
        let pixels = screen.finish(&mut grid);
        let (layout, _) = grid.camera.layouts();
        let large = layout.cell > 88.0;
        for (position, photo, color) in shown(&grid, &pixels) {
            let mark = marks.get(photo);
            // Rejected photos are dark at any size.
            let rejected = mark.flag() == Flag::Reject;
            let light = if rejected { 45 } else { 90 };
            assert!(close(color, [light; 3]), "{mark:?} {color:?} {level}");

            // What's drawn in the corners: at the top a flag, below it stars.
            let place = layout.place_of(position);
            let count = |top: bool, wanted: &dyn Fn([u8; 3]) -> bool| {
                let half = place.height / 2.0;
                let y = place.y + if top { 0.0 } else { half };
                let mut found = 0;
                for y in (y.max(0.0) as u32)..((y + half) as u32).min(HEIGHT) {
                    for x in (place.x.max(0.0) as u32)..((place.x + place.width) as u32).min(WIDTH)
                    {
                        let at = (y * WIDTH + x) as usize * 4;
                        let pixel = &pixels[at..at + 3];
                        found += wanted([pixel[0], pixel[1], pixel[2]]) as u32;
                    }
                }
                found
            };
            let (left, top) = (place.x, place.y);
            let whole = left >= 0.0
                && top >= 0.0
                && left + place.width <= WIDTH as f64
                && top + place.height <= HEIGHT as f64;
            if !whole {
                continue;
            }
            let green = count(true, &|[r, g, b]| g > 150 && r < 130 && b < 150);
            let white = |top| count(top, &|color| color.iter().all(|c| *c > 200));
            assert_eq!(green > 30, large && mark.flag() == Flag::Pick, "{mark:?}");
            let flagged = mark.flag() != Flag::Undecided;
            assert_eq!(white(true) > 5, large && flagged, "{mark:?} {level}");
            // Each star is as large as the first.
            let stars = white(false) as f32;
            let unit = (layout.cell / 2.0 * 0.1).clamp(7.5, 15.0) * 2.0;
            let one = (unit * unit) as f32 * 0.34;
            let want = if large { mark.stars() as f32 } else { 0.0 };
            assert!(
                (stars / one - want).abs() < 0.25 * want.max(0.4),
                "{mark:?} {level}: {stars} of {one}"
            );
        }
        for photo in photos {
            marks.set(photo, Mark::default());
        }
    }
}

#[test]
fn what_could_go_is_pointed_out_until_the_user_decides() {
    use pica_library::{Flag, Mark};
    let screen = Screen::new();
    let marks = Arc::<Marks>::default();
    let store = solid_store("doubtful", |_| [90; 3]);
    let mut grid = screen.marked(store, thumbs("doubtful"), marks.clone());
    for level in 0..grid.camera.levels().len() {
        grid.camera.set_level(level);
        grid.camera.jump_to(25_000);
        let middle = grid.camera.center() as usize;
        let photos = grid.photos()[middle..middle + 4].to_vec();
        let list = List {
            photos: grid.photos().clone(),
            doubtful: Arc::new(photos[..3].iter().copied().collect()),
            ..List::default()
        };
        grid.show(list, true);
        // Two that the user has said something about.
        marks.set(photos[1], Mark::default().with_flag(Flag::Pick));
        marks.set(photos[2], Mark::default().with_flag(Flag::Reject));
        let pixels = screen.finish(&mut grid);
        let (layout, _) = grid.camera.layouts();
        let large = layout.cell > 88.0;
        let mut seen = 0;
        for (position, photo, color) in shown(&grid, &pixels) {
            let doubtful = photo == photos[0];
            let light = match photo {
                _ if doubtful => 64,
                _ if photo == photos[2] => 45,
                _ => 90,
            };
            assert!(close(color, [light; 3]), "{photo} {color:?} {level}");
            let place = layout.place_of(position);
            let mut orange = 0;
            for y in 0..(place.height / 2.0) as u32 {
                for x in 0..(place.width / 2.0) as u32 {
                    let at = (place.x + x as f64, place.y + y as f64);
                    let [r, g, b] = pixel(&pixels, at.0, at.1).unwrap_or_default();
                    orange += u32::from(r > 200 && (120..190).contains(&g) && b < 110);
                }
            }
            assert_eq!(orange > 30, large && doubtful, "{photo} {orange} {level}");
            seen += u32::from(doubtful);
        }
        assert_eq!(seen, 1);
        for photo in photos {
            marks.set(photo, Mark::default());
        }
    }
}

#[test]
fn remarks_are_next_to_the_mark_wherever_there_is_room() {
    use pica_library::{Flag, Mark};
    let screen = Screen::new();
    let marks = Arc::<Marks>::default();
    let store = solid_store("remarks", |_| [90; 3]);
    let mut grid = screen.marked(store, thumbs("remarks"), marks.clone());
    let photos = grid.photos().clone();
    // One that could go, one that stays, and one without a remark, over and over.
    let list = List {
        photos: photos.clone(),
        shapes: photos.iter().map(|_| 1.5).collect(),
        doubtful: Arc::new(photos.iter().copied().filter(|p| p % 3 == 0).collect()),
        remarks: Some(Arc::new(|photo| {
            (photo % 3 < 2).then_some(Remark {
                words: "Less sharp",
                stays: photo % 3 == 1,
            })
        })),
        ..List::default()
    };
    grid.show(list, false);
    let (mut with, mut without) = (0, 0);
    for style in [Style::Squares, Style::Rows] {
        grid.camera.set_style(style);
        for level in 0..grid.camera.levels().len() {
            grid.camera.set_level(level);
            grid.camera.jump_to(25_000);
            let middle = photos[grid.camera.center() as usize / 3 * 3 + 1];
            let rejected = (0..3).map(|i| middle - i).find(|p| p % 3 == 1).unwrap();
            marks.set(rejected, Mark::default().with_flag(Flag::Reject));
            let pixels = screen.finish(&mut grid);
            let (layout, _) = grid.camera.layouts();
            for position in layout.visible(HEIGHT as f64, COUNT) {
                let place = layout.place_of(position);
                if place.y < 0.0 || place.y + place.height > HEIGHT as f64 {
                    continue;
                }
                let photo = photos[position as usize];
                // Two pixels are a point, and a mark is no wider than 24 points.
                let goes = photo.is_multiple_of(3);
                let round = if goes || photo == rejected { 48.0 } else { 0.0 };
                let words = Area {
                    x: place.x + round,
                    width: (place.width - round).max(0.0),
                    height: 52.0_f64.min(place.height),
                    ..place
                };
                let wide = layout.cell >= 88.0 && place.width >= 160.0;
                let some = goes || photo % 3 == 1 && photo != rejected;
                let seen = light(&pixels, words, 190);
                assert_eq!(seen > 60, wide && some, "{photo} {level}: {seen}");
                *(if seen > 60 { &mut with } else { &mut without }) += 1;
            }
            marks.set(rejected, Mark::default());
        }
    }
    assert!(with > 30 && without > 1000, "{with} {without}");
}

/// Photos in four towns, 30 in each, and some that don't say where.
fn towns() -> (List, Vec<(f32, f32)>) {
    // The last two are in the same city.
    let towns = [
        (38.72, -9.14),
        (-33.87, 151.21),
        (40.71, -74.01),
        (40.68, -73.94),
    ];
    let photos: Arc<[u32]> = (0..130).collect();
    let spot = |at: &u32| match towns.get(*at as usize / 30) {
        Some((lat, lon)) => (lat + (at % 5) as f32 * 1e-4, lon + (at % 7) as f32 * 1e-4),
        None => (f32::NAN, f32::NAN),
    };
    let list = List {
        spots: photos.iter().map(spot).collect(),
        worth: photos.iter().map(|at| at % 30).collect(),
        together: Some(Arc::new(|photos| Caption {
            title: format!("{} photos", photos.len()),
            detail: "Somewhere".into(),
        })),
        photos,
        ..List::default()
    };
    (list, towns.to_vec())
}

#[test]
fn the_map_has_photos_where_they_were_taken() {
    let screen = Screen::new();
    let dark = |photo| color(photo).map(|c| c / 2);
    let mut grid = screen.grid(solid_store("map", dark), thumbs("map"));
    let (list, towns) = towns();
    grid.show(list, false);
    grid.camera.set_style(Style::Map);
    let pixels = screen.finish(&mut grid);
    assert_eq!(grid.camera.map.count(), (130, 120));
    let seen = |grid: &Grid, pixels: &[u8]| -> Vec<(u32, u32)> {
        let mut seen: Vec<(u32, u32)> = Vec::new();
        for pin in grid.camera.map.pins() {
            let at = grid.camera.map.position_of(pin).unwrap();
            let (x, y) = pin.area.middle();
            if let Some(got) = pixel(pixels, x, y) {
                assert!(
                    close(got, dark(grid.photos()[at as usize])),
                    "{pin:?} {got:?}"
                );
                // How many there are is in its corner.
                let corner = Area {
                    x: pin.area.x + pin.area.width * 0.5,
                    y: pin.area.y,
                    width: pin.area.width * 0.5,
                    height: pin.area.height * 0.4,
                };
                let is_said = light(pixels, corner, 130) > 8;
                assert_eq!(is_said, pin.photos > 1, "{pin:?}");
                // It's really there, up to half a pixel.
                let own = towns[at as usize / 30];
                let (ox, oy) = grid.camera.map.find(own);
                let off = (ox - x).hypot(oy - y);
                assert!(off < 130.0, "{off} {pin:?}");
                // The best of them stands for them.
                assert_eq!(at % 30, 29);
                seen.push((at / 30, pin.photos));
            }
        }
        seen.sort_unstable();
        seen
    };
    assert_eq!(seen(&grid, &pixels), [(0, 30), (1, 30), (3, 60)]);
    // It says nothing else until the mouse is there.
    let sea = |grid: &Grid, at: (f32, f32)| {
        let (x, y) = grid.camera.map.find(at);
        pixel(&pixels, x, y).unwrap()
    };
    let (ocean, desert) = (sea(&grid, (-30.0, -20.0)), sea(&grid, (23.5, 11.0)));
    assert!(ocean[2] > ocean[0], "{ocean:?}");
    assert!(desert[0] > ocean[0] + 8, "{ocean:?} {desert:?}");

    // What was one place is two from nearby.
    for _ in 0..10 {
        grid.camera.map.zoom_on(2.0, 119);
        grid.camera.map.land();
    }
    let pixels = screen.finish(&mut grid);
    assert_eq!(seen(&grid, &pixels), [(2, 30), (3, 30)]);

    // What's below the mouse grows, and has its name above it.
    let of = |grid: &Grid, at: u32| *grid.camera.map.pin_of(at).unwrap();
    let before = of(&grid, 119);
    let (x, y) = before.area.middle();
    grid.camera.map.point(Some((x, y)));
    let pixels = screen.finish(&mut grid);
    let after = of(&grid, 119);
    assert!(after.area.width > before.area.width * 1.5);
    let above = Area {
        y: after.area.y - 100.0,
        height: 96.0,
        ..after.area
    };
    assert!(light(&pixels, above, 150) > 40);
    assert_eq!(grid.camera.hit(x, y), Some(119));
    let photos = grid.camera.map.photos_of(&after);
    assert_eq!(photos.len(), 30);
    assert!(photos.iter().all(|photo| (90..120).contains(photo)));
    grid.camera.map.point(None);

    // Without the best of them, another takes its place, and the map stays.
    let sight = grid.camera.map.sight();
    let (mut list, _) = self::towns();
    list.photos = (0..130).filter(|at| *at != 119).collect();
    list.spots = (list.spots.iter().enumerate())
        .filter(|(at, _)| *at != 119)
        .map(|(_, spot)| *spot)
        .collect();
    list.worth = list.photos.iter().map(|at| at % 30).collect();
    grid.show(list, true);
    // Until it's known where they are now, those from before are still right.
    let (info, _) = screen.draw(&mut grid);
    assert!(info.busy);
    let one = of(&grid, 89);
    assert_eq!(grid.camera.map.position_of(&one), Some(89));
    let pixels = screen.finish(&mut grid);
    assert_eq!(grid.camera.map.sight(), sight);
    let one = of(&grid, 100);
    assert_eq!(one.photos, 29);
    let (x, y) = one.area.middle();
    assert_eq!(grid.photos()[grid.camera.hit(x, y).unwrap() as usize], 118);
    assert!(close(pixel(&pixels, x, y).unwrap(), dark(118)));
}
