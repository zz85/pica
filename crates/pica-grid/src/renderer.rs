//! Draws the grid with one instanced draw call per layout.

mod map;
mod timeline;

use crate::{
    bits::Bits,
    camera::{Camera, Contents, MOST_FADING, Style},
    layers::{Key, Layers},
    layout::{Area, Layout, Plan},
    list::{Caption, List, Remark},
    loader::TileLoader,
    ring::{Pages, Ring, grow},
    selection::Selection,
    sharp::{Cut, Decoder, Piece, Shape, Spot, Want},
    strip::{Columns, Strip},
    text::{self, Text},
};
use bytemuck::{Pod, Zeroable};
use map::Ground;
use pica_edit::Gpu;
use pica_library::{
    Flag, Mark, Marks, Stack, Thumbs, TileStore, priority,
    stats::Stats,
    tiles::{SIZES, tile_bytes},
};
use rayon::prelude::*;
use std::{collections::HashSet, ops::Range, sync::Arc, time::Instant};
use timeline::Scattered;

const PAGE: u32 = 4096;
/// Below this many bytes, copying is faster than waking other threads.
const PARALLEL_COPY: usize = 1 << 20;
const SHARP_SIZES: [u32; 3] = [128, 256, 512];
/// Pictures are used for cells up to this much larger than they are.
const STRETCH: f64 = 1.05;
/// Crossing a zoom level needs a new tile size for the whole screen at once.
/// Spreading that over a few frames keeps each of them short.
const FINE_UPLOAD_PER_FRAME: usize = 6 << 20;
const SHARP_UPLOAD_PER_FRAME: usize = 4 << 20;
/// When the list changes, showing the smallest tiles instead would be visible as
/// a flash, so then all of the screen is replaced at once.
const CATCH_UP_PER_FRAME: usize = 24 << 20;
const CATCH_UP_FRAMES: u32 = 8;
/// How many photos without a picture to ask for at a time.
const MOST_UNSHARP: usize = 64;
/// Leaves room for the list to grow and shrink on either side.
const FIRST_ADDRESS: u32 = 1 << 31;
pub const BACKGROUND: wgpu::Color = wgpu::Color {
    r: 0.0103,
    g: 0.0103,
    b: 0.0103,
    a: 1.0,
};

#[derive(Clone, Copy, Debug, Default)]
pub struct FrameInfo {
    pub cells: u32,
    pub tiles_uploaded: u32,
    pub sharp_uploaded: u32,
    /// Visible photos still waiting for a sharp thumbnail.
    pub sharp_missing: u32,
    pub cell_px: f32,
    /// More frames are needed to finish loading or animating.
    pub busy: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LayerUniform {
    viewport: [f32; 2],
    origin: [f32; 2],
    first: u32,
    cols: u32,
    cell: f32,
    gap: f32,
    alpha: f32,
    radius: f32,
    time: f32,
    page: f32,
    base: TilesUniform,
    fine: TilesUniform,
    fine_first: u32,
    fine_end: u32,
    list_first: u32,
    flags: u32,
    badge: f32,
    outline: f32,
    row: f32,
    first_place: u32,
}

const SHARP: u32 = 1;
const MARKED: u32 = 2;
const PLACED: u32 = 4;
const SCATTERED: u32 = 8;
/// Beside the number of a layer, or of what's in pieces. See the shader.
const WHOLE: u32 = 1 << 31;
const SMALLER: u32 = 1 << 30;
/// Beside what's in a [`Mark`](pica_library::Mark).
const SELECTED: u8 = 64;
const DOUBTFUL: u8 = 128;
/// Cells smaller than this, in points, have no room for badges.
const BADGES: f64 = 44.0;
/// Narrower photos have no room for a remark.
const REMARKS: f64 = 80.0;
/// What says that a stack is unfolded, and how high the line above its photos is in points.
const OPEN: text::Color = [0.041, 0.223, 0.928, 1.0];
const LINE: f64 = 3.0;
/// Room around shots that have risen from a strip, in points.
const TOWER: f64 = 5.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TilesUniform {
    size: f32,
    per_row: u32,
    per_page: u32,
    capacity: u32,
}

/// A photo's best sharp picture, and the one it replaced.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SharpEntry {
    now: u32,
    now_since: f32,
    old: u32,
    old_since: f32,
}

struct TileTexture {
    size: u32,
    texture: wgpu::Texture,
    ring: Ring,
    pages: Pages,
}

struct SharpTexture {
    size: u32,
    texture: wgpu::Texture,
    layers: Layers,
}

/// Facts about the photos in view, for the shader.
struct Lists {
    sharp: wgpu::Buffer,
    marks: wgpu::Buffer,
    pieces: wgpu::Buffer,
    places: wgpu::Buffer,
}

/// Something in the grid that isn't a photo, but can be clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Touch {
    /// The heading of a section.
    Heading(u32),
    /// The number on a stack, given as its photo.
    Stack(u32),
    /// Something that took a while: a pile on the timeline, or what happened then.
    Span(i64, i64),
    /// When the next photo was taken.
    Moment(i64),
    /// Shows or leaves out photos that are far from all others.
    Strays(bool),
}

pub struct Grid {
    gpu: Gpu,
    store: Arc<TileStore>,
    thumbs: Arc<Thumbs>,
    marks: Arc<Marks>,
    loader: TileLoader,
    decoder: Decoder,
    pub camera: Camera,
    pub selection: Selection,
    list: List,
    columns: Arc<Columns>,
    /// The address of the first photo. See the shader.
    offset: u32,
    width: u32,
    height: u32,
    /// Pixels per point.
    scale: f64,
    pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    uniforms: [wgpu::Buffer; 2],
    tiles: [TileTexture; 3],
    scattered: Scattered,
    ground: Ground,
    /// What the map says about photos below the mouse, and which these are.
    about: Option<((u32, u32), Caption)>,
    sharp: [SharpTexture; 3],
    /// Holds nothing. Bound in place of a sharp size that isn't in use.
    no_sharp: SharpTexture,
    sharp_now: Option<usize>,
    sharp_old: Option<usize>,
    /// Thumbnails that can't be decoded.
    damaged: HashSet<u32>,
    lists: Lists,
    unsharp: Unsharp,
    catch_up: u32,
    text: Text,
    /// What can be clicked in the last frame.
    touchable: Vec<(Area, Touch)>,
    /// How much of the grid is seen, from 0 to 1, while a photo opens above it.
    pub visible: f32,
    /// Where the grid's top left corner is on a target larger than the grid.
    pub origin: (f64, f64),
    staging: Vec<u8>,
    copiers: rayon::ThreadPool,
    started: Instant,
    frame: u64,
    last_frame: Option<Instant>,
}

/// Which sharp size to use for cells, if tiles aren't enough.
fn sharp_size(cell: f64) -> Option<usize> {
    let fits = |size: &u32| *size as f64 * STRETCH >= cell;
    let large = cell > SIZES[2] as f64 * STRETCH;
    large.then(|| SHARP_SIZES.iter().position(fits).unwrap_or(2))
}

/// Photos on screen that the library has no thumbnail of.
#[derive(Default)]
struct Unsharp {
    photos: Vec<u32>,
    changed: bool,
    /// What was in view when they were looked for, and in the last frame.
    looked: Range<u32>,
    last: Range<u32>,
}

impl Grid {
    pub fn new(
        gpu: &Gpu,
        format: wgpu::TextureFormat,
        store: Arc<TileStore>,
        thumbs: Arc<Thumbs>,
        marks: Arc<Marks>,
        stats: &Arc<Stats>,
        (width, height, scale): (u32, u32, f64),
    ) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("grid.wgsl"));
        let pipeline = pipeline(device, "grid", &shader, format);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let uniforms = std::array::from_fn(|_| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("layer"),
                size: size_of::<LayerUniform>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let camera = Camera::new(0, width as f64, height as f64, scale);
        let no_sharp = SharpTexture::new(device, 4, 1);
        clear(gpu, [&no_sharp.texture]);
        let (tiles, sharp, lists) = textures(gpu, &camera);
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        Self {
            camera,
            selection: Selection::default(),
            list: List::default(),
            columns: Arc::default(),
            offset: FIRST_ADDRESS,
            decoder: Decoder::new(thumbs.clone(), stats, (threads / 2).max(2)),
            loader: TileLoader::new(store.clone()),
            scattered: Scattered::new(&tiles[2]),
            ground: Ground::new(device, format),
            about: None,
            tiles,
            sharp,
            no_sharp,
            sharp_now: None,
            sharp_old: None,
            damaged: HashSet::new(),
            lists,
            unsharp: Unsharp::default(),
            catch_up: 0,
            text: Text::new(gpu, format, scale),
            touchable: Vec::new(),
            visible: 1.0,
            origin: (0.0, 0.0),
            gpu: gpu.clone(),
            store,
            thumbs,
            marks,
            width,
            height,
            scale,
            pipeline,
            sampler,
            uniforms,
            staging: Vec::new(),
            copiers: rayon::ThreadPoolBuilder::new()
                .num_threads(4)
                .start_handler(|_| priority::drawing())
                .build()
                .expect("starting copy threads"),
            started: Instant::now(),
            frame: 1,
            last_frame: None,
        }
    }

    /// The photos being shown, in order.
    pub fn photos(&self) -> &Arc<[u32]> {
        &self.list.photos
    }

    pub fn list(&self) -> &List {
        &self.list
    }

    /// Changes which photos are shown. To `keep_place`, the photo in the middle
    /// stays where it is on screen, unless the grid is at the top.
    pub fn show(&mut self, list: impl Into<List>, keep_place: bool) {
        let list = list.into();
        let photos = list.photos.clone();
        let moved = self.find_moved(&photos);
        let mut kept = 0..0;
        let mut offset = FIRST_ADDRESS;
        if let Some((from, to)) = moved {
            // Addresses only have to stay the same as far as textures reach.
            let most = self.tiles[0].ring.capacity() as usize;
            let (old, new) = (&self.list.photos, &photos);
            let same = |pair: &(&u32, &u32)| pair.0 == pair.1;
            let after = old[from as usize..].iter().zip(&new[to as usize..]);
            let before = old[..from as usize].iter().rev();
            let before = before.zip(new[..to as usize].iter().rev());
            let after = after.take(most).take_while(same).count() as u32;
            let before = before.take(most).take_while(same).count() as u32;
            let shifted = self.offset.wrapping_add(from).wrapping_sub(to);
            if (FIRST_ADDRESS / 2..FIRST_ADDRESS / 2 * 3).contains(&shifted) {
                offset = shifted;
                kept = to - before..to + after;
            }
        }
        for tiles in &mut self.tiles {
            tiles.ring.keep(offset + kept.start..offset + kept.end);
        }
        let by = moved.map_or(0, |(from, to)| to as i64 - from as i64);
        if !self.scattered.is_on() {
            self.loader.show(photos.clone(), kept, by);
        }
        let stay = keep_place && !self.camera.at_top();
        let contents = Contents {
            count: photos.len() as u32,
            shapes: list.shapes.clone(),
            sections: list.sections.clone(),
        };
        self.camera.relist(contents, moved.filter(|_| stay));
        self.camera.timeline.relist(list.times(), keep_place);
        self.camera.map.relist(list.spots());
        self.about = None;
        self.selection.retain(&photos);
        self.offset = offset;
        self.columns = Arc::new(Columns::new(photos.len() as u32, &list.stacks));
        self.list = list;
        self.unsharp.looked = 0..0;
        self.catch_up = CATCH_UP_FRAMES;
    }

    /// Finds a photo that's in view now and also in another list, preferring the
    /// one in the middle. Returns both positions.
    fn find_moved(&self, photos: &[u32]) -> Option<(u32, u32)> {
        let middle = self.camera.center() as i64;
        let nearby = [0, 1, -1, 2, -2, 4, -4, 8, -8].map(|by| middle + by);
        nearby.into_iter().find_map(|from| {
            let photo = *self.list.photos.get(usize::try_from(from).ok()?)?;
            Some((from as u32, find(photos, photo)?))
        })
    }

    /// Where a photo is in the list.
    pub fn position_of(&self, photo: u32) -> Option<u32> {
        find(&self.list.photos, photo)
    }

    /// What there is at a point besides photos, counted from where the grid begins, or the
    /// strip if that was drawn last.
    pub fn touched(&self, x: f64, y: f64) -> Option<Touch> {
        let mut found = self.touchable.iter().rev();
        found.find(|(area, _)| area.contains(x, y)).map(|t| t.1)
    }

    /// Replaces what's on screen of photos whose picture has changed.
    pub fn refresh(&mut self, photos: &[u32]) {
        if photos.is_empty() {
            return;
        }
        for photo in photos {
            self.damaged.remove(photo);
            self.scattered.forget(*photo);
        }
        let changed: Bits = photos.iter().copied().collect();
        for sharp in &mut self.sharp {
            sharp.layers.remove(&changed);
        }
        let list = self.list.photos.clone();
        for level in 0..SIZES.len() {
            let resident = self.tiles[level].ring.resident();
            let first = resident.start.wrapping_sub(self.offset) as usize;
            let on_screen = list.get(first..first + resident.len()).unwrap_or(&[]);
            let mut at = resident.start;
            for run in on_screen.chunk_by(|a, b| changed.contains(*a) == changed.contains(*b)) {
                let end = at + run.len() as u32;
                if changed.contains(run[0]) {
                    self.upload_run(level, at..end);
                }
                at = end;
            }
        }
        self.unsharp.looked = 0..0;
    }

    /// Photos on screen that the library has no thumbnail of, most wanted first,
    /// if they are others than last time.
    pub fn take_unsharp(&mut self) -> Option<&[u32]> {
        std::mem::take(&mut self.unsharp.changed).then_some(&self.unsharp.photos)
    }

    /// Size in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn resize(&mut self, width: u32, height: u32, scale: f64) {
        if (width, height, scale) != (self.width, self.height, self.scale) {
            (self.width, self.height, self.scale) = (width, height, scale);
            self.camera.resize(width as f64, height as f64, scale);
            self.text.set_scale(scale);
            (self.tiles, self.sharp, self.lists) = textures(&self.gpu, &self.camera);
            (self.sharp_now, self.sharp_old) = (None, None);
            // Whatever draws first starts over.
            self.scattered = Scattered::new(&self.tiles[2]);
            self.loader.show(self.list.photos.clone(), 0..0, 0);
        }
    }

    /// Uploads what the view needs and records drawing it.
    pub fn draw(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> FrameInfo {
        let now = Instant::now();
        let elapsed = self
            .last_frame
            .replace(now)
            .map_or(0.0, |t| (now - t).as_secs_f64().min(0.05));
        let animating = self.camera.tick(elapsed);
        let free = match self.camera.style() {
            Style::Timeline => Some(self.draw_timeline(encoder, target)),
            Style::Map => Some(self.draw_map(encoder, target)),
            _ => None,
        };
        if let Some(mut info) = free {
            info.busy |= animating;
            return info;
        }
        let (back, front) = self.camera.layouts();
        let mut layouts: Vec<Layout> = [Some(back), front].into_iter().flatten().collect();
        let mut runs: Vec<Range<u32>> = layouts
            .iter()
            .map(|l| l.visible(self.height as f64, self.camera.count()))
            .collect();
        // Scrolling far while the style changes can bring them too far apart.
        if let [before, after] = &runs[..]
            && before.start.max(after.start) > before.end.min(after.end)
        {
            layouts.remove(0);
            runs.remove(0);
        }
        for layout in &mut layouts {
            layout.alpha *= self.visible as f64;
        }
        let area = Area {
            x: self.origin.0,
            y: self.origin.1,
            width: self.width as f64,
            height: self.height as f64,
        };
        let load = wgpu::LoadOp::Clear(BACKGROUND);
        self.text.begin();
        self.touchable.clear();
        let complete = layouts.iter().zip(&runs).fold(true, |all, (layout, run)| {
            self.write(layout, run.clone()) && all
        });
        let mut info = self.draw_layouts(encoder, (target, load), area, layouts, runs, 0);
        info.busy |= animating || !complete;
        info
    }

    /// Which photos share a place in a strip.
    pub fn columns(&self) -> &Arc<Columns> {
        &self.columns
    }

    /// Draws one row of photos over what's there. Uses the same textures as the
    /// grid, so a frame can have only one of them.
    pub fn draw_strip(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        strip: &Strip,
    ) -> FrameInfo {
        let (canvas, layout) = (strip.canvas(), strip.layout());
        let run = layout.visible(canvas.height, self.camera.count());
        self.last_frame = None;
        self.text.begin();
        self.touchable.clear();
        if let Some(tower) = strip.tower() {
            // Something quiet behind what has risen over an open photo.
            let pad = (TOWER * self.scale).round();
            let area = Area {
                x: tower.x - canvas.x - pad,
                y: tower.y - canvas.y - pad,
                width: tower.width + 2.0 * pad,
                height: tower.height + 2.0 * pad,
            };
            let alpha = (strip.alpha * strip.risen) as f32;
            self.text
                .fill(area, 8.0 * self.scale, [0.0103, 0.0103, 0.0103, alpha]);
        }
        let below = self.text.count();
        let complete = self.write(&layout, run.clone());
        let target = (target, wgpu::LoadOp::Load);
        let mut info = self.draw_layouts(encoder, target, canvas, vec![layout], vec![run], below);
        info.busy |= !complete;
        info
    }

    /// `below` is how many of the words and shapes are behind the photos.
    fn draw_layouts(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        (target, load): (&wgpu::TextureView, wgpu::LoadOp<wgpu::Color>),
        area: Area,
        layouts: Vec<Layout>,
        runs: Vec<Range<u32>>,
        below: u32,
    ) -> FrameInfo {
        self.scatter(false);
        let time = self.started.elapsed().as_secs_f32() * 1000.0;
        // Both are the same size, except while the style changes.
        let top = layouts.last().expect("there is something to draw");
        let start = runs.iter().map(|r| r.start).min().unwrap_or(0);
        let end = runs.iter().map(|r| r.end).max().unwrap_or(0);

        let cell = top.cell;
        let level = SIZES
            .iter()
            .position(|&s| s as f64 * STRETCH >= cell)
            .unwrap_or(2);
        let mut info = FrameInfo {
            cell_px: cell as f32,
            ..Default::default()
        };
        let addresses = self.offset + start..self.offset + end;
        if self.loader.base_ready() {
            info.tiles_uploaded = self.upload_tiles(0, addresses.clone());
        } else {
            info.busy = true;
        }
        let mut fine = 0..0;
        if level > 0 {
            let ready = self.loader.request(level, start..end);
            let ready = self.offset + ready.start..self.offset + ready.end;
            let limit = match self.catch_up {
                0 => FINE_UPLOAD_PER_FRAME,
                _ => CATCH_UP_PER_FRAME,
            };
            let limit = (limit / tile_bytes(level)) as u32;
            let now = grow(self.tiles[level].ring.resident(), ready, limit);
            info.busy |= now != addresses;
            info.tiles_uploaded += self.upload_tiles(level, now);
            fine = self.tiles[level].ring.resident();
        }
        self.catch_up = self.catch_up.saturating_sub(1);
        self.frame += 1;
        self.update_sharp(start..end, area, &layouts, time, &mut info);
        self.look_for_unsharp(cell, start..end, &mut info);
        let mut flags = if self.sharp_now.is_some() { SHARP } else { 0 };
        let photos = self.list.photos[start as usize..end as usize].iter();
        let mut marks: Vec<u8> = photos.map(|photo| self.mark_of(*photo)).collect();
        if marks.iter().any(|mark| *mark != 0) {
            flags |= MARKED;
            marks.resize(marks.len().next_multiple_of(4), 0);
            self.gpu.queue.write_buffer(&self.lists.marks, 0, &marks);
        }
        let mut binds = Vec::new();
        let mut places: Vec<[f32; 4]> = Vec::new();
        for ((layout, run), buffer) in layouts.iter().zip(&runs).zip(&self.uniforms) {
            let cell = layout.cell;
            let (cols, caption) = match layout.plan {
                Plan::Squares { cols, caption } => (cols, caption),
                Plan::Rows(_) | Plan::Places(_) => (1, 0.0),
            };
            let placed = !matches!(layout.plan, Plan::Squares { .. });
            let first_place = places.len() as u32;
            let corner = layout.slot_of(run.start.min(self.camera.count().saturating_sub(1)));
            if placed {
                let slots = layout.slots(run.clone()).into_iter();
                places.extend(slots.map(|s| [s.x, s.y, s.width, s.height].map(|v| v as f32)));
            }
            let uniform = LayerUniform {
                viewport: [area.width as f32, area.height as f32],
                origin: [corner.x as f32, corner.y as f32],
                first: self.offset + run.start,
                cols,
                cell: cell as f32,
                gap: layout.gap() as f32,
                alpha: layout.alpha as f32,
                radius: if cell > 100.0 {
                    (cell * 0.02).min(8.0) as f32
                } else {
                    0.0
                },
                time,
                page: PAGE as f32,
                base: self.tiles[0].uniform(),
                fine: self.tiles[level].uniform(),
                fine_first: fine.start,
                fine_end: fine.end,
                list_first: self.offset + start,
                flags: flags | if placed { PLACED } else { 0 },
                badge: self.badge(cell) as f32,
                outline: (cell as f32 * 0.02).max(5.0),
                row: (cell * (1.0 + caption)) as f32,
                first_place,
            };
            self.gpu
                .queue
                .write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
            binds.push((self.bind(buffer, level), run.len() as u32));
            info.cells += run.len() as u32;
        }
        let places = bytemuck::cast_slice(&places);
        self.gpu.queue.write_buffer(&self.lists.places, 0, places);
        self.run(encoder, (target, load), area, &binds, below);
        info
    }

    /// What the shader needs to know about what the user said about a photo.
    fn mark_of(&self, photo: u32) -> u8 {
        let selected = match self.selection.contains(photo) {
            true => SELECTED,
            false => 0,
        };
        // One that stands for others doesn't show its own marks.
        if self.camera.style() == Style::Cards {
            return selected;
        }
        let mark = self.marks.get(photo);
        // Once the user has said something about it, that's what counts.
        let open = mark == Mark::default();
        let doubtful = open && self.list.doubtful.contains(photo);
        mark.bits() | selected | if doubtful { DOUBTFUL } else { 0 }
    }

    /// How large badges are on cells of a size.
    fn badge(&self, cell: f64) -> f64 {
        let points = cell / self.scale;
        match points < BADGES {
            true => 0.0,
            false => (points * 0.1).clamp(7.5, 15.0) * self.scale,
        }
    }

    /// Draws so many photos of each layout, between some of the words and the others.
    fn run(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        (target, load): (&wgpu::TextureView, wgpu::LoadOp<wgpu::Color>),
        area: Area,
        binds: &[(wgpu::BindGroup, u32)],
        below: u32,
    ) {
        let words = self.text.finish((area.width, area.height));
        let mut pass = begin(encoder, target, load, area);
        if let Some(words) = words.as_ref().filter(|_| below > 0) {
            words.draw_some(&mut pass, 0..below);
        }
        pass.set_pipeline(&self.pipeline);
        for (bind, photos) in binds {
            pass.set_bind_group(0, bind, &[]);
            pass.draw(0..4, 0..*photos);
        }
        if let Some(words) = words {
            words.draw(&mut pass, below);
        }
    }

    /// Puts words on the photos of a layout and around them. Returns whether all
    /// of them are there, as only so many can be made at a time.
    fn write(&mut self, layout: &Layout, run: Range<u32>) -> bool {
        let points = |points: f64| points * self.scale;
        let (width, height) = (self.width as f64, self.height as f64);
        let fade = |[r, g, b, a]: text::Color| [r, g, b, a * layout.alpha as f32];
        // While it's fading out, it's not what a click is meant for.
        let touchable = layout.alpha > 0.5;
        let round = self.badge(layout.cell);
        let text = &mut self.text;
        let mut complete = true;
        let captions = self.list.captions.as_ref();
        if let Some(captions) = captions.filter(|_| layout.is_rows()) {
            let sections = &self.list.sections;
            let after = sections.partition_point(|first| *first <= run.start);
            // The next one can be in view when none of its photos are.
            for section in after.saturating_sub(1)..sections.len() {
                let Some(area) = layout.heading(section as u32) else {
                    break;
                };
                if area.y > height {
                    break;
                }
                if area.y + area.height < 0.0 {
                    continue;
                }
                let (line, left) = (area.y + area.height - points(17.0), points(4.0));
                let caption = captions(section as u32);
                let mut x = left;
                for (kind, words, color) in [
                    (text::Kind::Title, &caption.title, text::TITLE),
                    (text::Kind::Detail, &caption.detail, text::DETAIL),
                ] {
                    if words.is_empty() || x + points(40.0) > width {
                        continue;
                    }
                    let Some(label) = text.label(kind, words, width - x - points(8.0)) else {
                        complete = false;
                        continue;
                    };
                    text.write(label, x, line, fade(color));
                    x += label.width as f64 + points(6.0);
                }
                if touchable {
                    let area = Area { width: x, ..area };
                    self.touchable.push((area, Touch::Heading(section as u32)));
                }
            }
        }
        if let (Some(captions), Plan::Squares { caption, .. }) = (captions, &layout.plan)
            && *caption > 0.0
        {
            for position in run.clone() {
                let Some(area) = layout.caption(position) else {
                    break;
                };
                let caption = captions(position);
                for (kind, words, color, line) in [
                    (text::Kind::Title, &caption.title, text::TITLE, 20.0),
                    (text::Kind::Detail, &caption.detail, text::DETAIL, 36.0),
                ] {
                    if words.is_empty() {
                        continue;
                    }
                    match text.label(kind, words, area.width - points(4.0)) {
                        Some(label) => {
                            let (x, y) = (area.x + points(2.0), area.y + points(line));
                            text.write(label, x, y, fade(color));
                        }
                        None => complete = false,
                    }
                }
            }
        }
        let List { stacks, videos, .. } = &self.list;
        let remarks = self.list.remarks.as_ref();
        let nothing = stacks.is_empty() && videos.is_empty() && remarks.is_none();
        if nothing || layout.cell < points(BADGES) {
            return complete;
        }
        // A video can stand for an event, whose length it doesn't say.
        let itself = !matches!(layout.plan, Plan::Squares { caption, .. } if caption > 0.0);
        let tower = match &layout.plan {
            Plan::Places(places) => Some(&**places),
            _ => None,
        };
        for position in run {
            let Some(&photo) = self.list.photos.get(position as usize) else {
                break;
            };
            let place = layout.place_of(position);
            if place.x + place.width < 0.0 {
                continue;
            }
            let kind = stacks.get(position as usize).copied().unwrap_or_default();
            let stack = match (kind, tower) {
                (Stack::Folded(count), _) => Some((count, false)),
                (Stack::Unfolded(count), None) => Some((count, true)),
                // There's only one of them in the row, and that has the number.
                (Stack::Unfolded(count) | Stack::Follows(count), Some(tower)) => {
                    let open = tower.risen.contains(&position);
                    let up = tower.slot_of(position).y - tower.row;
                    (!open || up.abs() <= layout.cell / 2.0).then_some((count, open))
                }
                _ => None,
            };
            if let Some(tower) = tower.filter(|tower| tower.risen.contains(&position)) {
                // A line beside all of them, as the one below.
                let last = position == tower.risen.start;
                let height = if last { place.height } else { layout.cell };
                let line = Area {
                    width: points(LINE),
                    height,
                    ..place
                };
                text.fill(line, 0.0, fade(OPEN));
            } else if tower.is_none() && matches!(kind, Stack::Unfolded(_) | Stack::Follows(_)) {
                // A line above all of them, also where there's nothing between them.
                let next = stacks.get(position as usize + 1);
                let next = next.filter(|next| matches!(next, Stack::Follows(_)));
                let next = next.map(|_| layout.place_of(position + 1));
                let next = next.filter(|next| next.y == place.y && next.x > place.x);
                let width = next.map_or(place.width, |next| next.x - place.x);
                let line = Area {
                    width,
                    height: points(LINE),
                    ..place
                };
                text.fill(line, 0.0, fade(OPEN));
            }
            let video = videos.get(&photo).filter(|_| itself);
            let length = |seconds: &f32| match *seconds > 0.0 {
                // None of them is over at once.
                true => text::length(seconds.max(1.0).into()),
                false => "Video".into(),
            };
            let badges = [
                stack.map(|(count, open)| (text::Kind::Count, count.to_string(), open)),
                video.map(|seconds| (text::Kind::Length, length(seconds), false)),
            ];
            let wide = itself && place.width >= points(REMARKS);
            let mark = self.marks.get(photo);
            let remark = remarks.filter(|_| wide).and_then(|remarks| remarks(photo));
            let remark = remark.filter(|own| !(own.stays && mark.flag() == Flag::Reject));
            if let Some(Remark { words, .. }) = remark.filter(|own| !own.words.is_empty()) {
                // Next to the round mark in the corner, if there's one.
                let doubtful = mark == Mark::default() && self.list.doubtful.contains(photo);
                let left = match doubtful || mark.flag() != Flag::Undecided {
                    true => round * 1.65,
                    false => points(5.0),
                };
                let (pad, high) = (points(5.0), points(18.0));
                let room = place.width - left - 2.0 * pad - points(5.0);
                match text.label(text::Kind::Remark, words, room) {
                    Some(label) => {
                        let area = Area {
                            x: place.x + left,
                            y: place.y + (round * 0.95 - high / 2.0).max(points(2.0)),
                            width: label.width as f64 + 2.0 * pad,
                            height: high,
                        };
                        // Words need more than a number does, on a bright sky.
                        text.fill(area, points(5.0), fade([0.0, 0.0, 0.0, 0.85]));
                        let line = area.y + area.height - points(5.0);
                        text.write(label, area.x + pad, line, fade([0.9, 0.9, 0.9, 1.0]));
                    }
                    None => complete = false,
                }
            }
            for (kind, words, open) in badges.into_iter().flatten() {
                let Some(label) = text.label(kind, &words, points(60.0)) else {
                    complete = false;
                    continue;
                };
                let (inset, pad, high) = (points(5.0), points(4.0), points(18.0));
                let area = Area {
                    x: place.x + place.width - inset - label.width as f64 - 2.0 * pad,
                    y: match kind {
                        text::Kind::Count => place.y + inset,
                        _ => place.y + place.height - inset - high,
                    },
                    width: label.width as f64 + 2.0 * pad,
                    height: high,
                };
                let behind = if open { OPEN } else { [0.0, 0.0, 0.0, 0.6] };
                text.fill(area, points(5.0), fade(behind));
                let line = area.y + area.height - points(5.0);
                text.write(label, area.x + pad, line, fade([0.9, 0.9, 0.9, 1.0]));
                if touchable && kind == text::Kind::Count {
                    self.touchable.push((area, Touch::Stack(photo)));
                }
            }
        }
        complete
    }

    fn bind(&self, uniform: &wgpu::Buffer, level: usize) -> wgpu::BindGroup {
        let array = |texture: &wgpu::Texture| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let sharp = |size: Option<usize>| size.map_or(&self.no_sharp, |i| &self.sharp[i]);
        let (sharp_now, sharp_old) = (sharp(self.sharp_now), sharp(self.sharp_old));
        let (base, fine) = (
            array(&self.tiles[0].texture),
            array(&self.tiles[level].texture),
        );
        let (now, old) = (array(&sharp_now.texture), array(&sharp_old.texture));
        let resources = [
            uniform.as_entire_binding(),
            wgpu::BindingResource::Sampler(&self.sampler),
            wgpu::BindingResource::TextureView(&base),
            wgpu::BindingResource::TextureView(&fine),
            wgpu::BindingResource::TextureView(&now),
            wgpu::BindingResource::TextureView(&old),
            self.lists.sharp.as_entire_binding(),
            self.lists.marks.as_entire_binding(),
            self.lists.pieces.as_entire_binding(),
            self.lists.places.as_entire_binding(),
        ];
        bind(&self.gpu.device, "grid", &self.pipeline, resources)
    }

    /// Uploads the tiles at these addresses that aren't in the texture yet.
    fn upload_tiles(&mut self, level: usize, want: Range<u32>) -> u32 {
        let runs = self.tiles[level].ring.request(want);
        runs.into_iter()
            .map(|run| self.upload_run(level, run))
            .sum()
    }

    fn upload_run(&mut self, level: usize, run: Range<u32>) -> u32 {
        let size = SIZES[level];
        let tiles = &self.tiles[level];
        let uploaded = run.len() as u32;
        for rect in tiles.pages.rects(run, tiles.ring.capacity()) {
            // Tiles are stored one after another, but the texture wants whole
            // rows of blocks, so interleave them.
            let stripe = size as usize * 4;
            let row_bytes = stripe * rect.cols as usize;
            let tile_row = row_bytes * (size / 4) as usize;
            let total = tile_row * rect.rows as usize;
            if self.staging.len() < total {
                self.staging.resize(total, 0);
            }
            let (store, photos) = (&self.store, &self.list.photos);
            let position = (rect.photos.start - self.offset) as usize;
            let copy_row = |(row, out): (usize, &mut [u8])| {
                let first = position + row * rect.cols as usize;
                let photos = &photos[first..first + rect.cols as usize];
                for (col, &photo) in photos.iter().enumerate() {
                    let tile = store.tile(level, photo);
                    for (line, bytes) in tile.chunks_exact(stripe).enumerate() {
                        let at = line * row_bytes + col * stripe;
                        out[at..at + stripe].copy_from_slice(bytes);
                    }
                }
            };
            let staging = &mut self.staging[..total];
            if total < PARALLEL_COPY {
                staging.chunks_mut(tile_row).enumerate().for_each(copy_row);
            } else {
                self.copiers.install(|| {
                    staging
                        .par_chunks_mut(tile_row)
                        .enumerate()
                        .for_each(copy_row)
                });
            }
            self.gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tiles.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: rect.col * size,
                        y: rect.row * size,
                        z: rect.page,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &self.staging[..total],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: rect.cols * size,
                    height: rect.rows * size,
                    depth_or_array_layers: 1,
                },
            );
        }
        debug_assert_eq!(tile_bytes(level), (size * size) as usize);
        uploaded
    }

    /// Shows sharp thumbnails if cells are large, and asks for missing ones.
    fn update_sharp(
        &mut self,
        visible: Range<u32>,
        area: Area,
        layouts: &[Layout],
        time: f32,
        info: &mut FrameInfo,
    ) {
        // The one that's fading in while the style changes, or else both are the
        // same size.
        let cell = layouts.last().map_or(0.0, |layout| layout.cell);
        let size = sharp_size(cell);
        if let Some(size) = size.filter(|_| size != self.sharp_now) {
            // Keep the previous size on screen until this one has loaded.
            self.sharp_old = self.sharp_now.replace(size);
        }
        self.receive_sharp(time, info);
        let Some(size) = size else {
            // Tiles are as sharp as the screen here, and cheaper to sample.
            (self.sharp_now, self.sharp_old) = (None, None);
            self.decoder.want(Vec::new());
            return;
        };

        let top = layouts
            .iter()
            .rfind(|l| l.alpha > 0.5)
            .or(layouts.last())
            .expect("there is something to draw");
        let whole = top.is_rows();
        let run = top.visible(area.height, self.camera.count());
        let (cx, cy) = (area.width / 2.0, area.height / 2.0);
        let slots = top.slots(run.clone());
        let mut missing: Vec<(f64, u32, Cut)> = Vec::new();
        let mut entries = Vec::with_capacity(visible.len());
        let mut pieces = Vec::new();
        for position in visible {
            let photo = self.list.photos[position as usize];
            let shape = self.list.shapes.get(position as usize);
            let shape = Shape::new(shape.copied().unwrap_or(1.0));
            let part = self.list.parts.get(position as usize).copied().flatten();
            let square = part.map_or(Cut::Middle, |place| Cut::Around(Spot::new(place)));
            let (wanted, other) = match whole {
                true => (Cut::Whole(shape), square),
                false => (square, Cut::Whole(shape)),
            };
            let now = self.find_sharp(size, photo, wanted, &mut pieces);
            // Squares are quicker to find, and most photos have no others.
            let smaller = |grid: &mut Self, cut, pieces: &mut _| {
                // After zooming back, this can be the same size.
                let old = grid.sharp_old?;
                let (picture, since) = grid.find_sharp(old, photo, cut, pieces)?;
                Some((picture | SMALLER, since))
            };
            let old = self
                .find_sharp(size, photo, other, &mut pieces)
                .or_else(|| smaller(self, wanted, &mut pieces))
                .or_else(|| smaller(self, other, &mut pieces));
            let fading = |since: f32| time - since < 130.0;
            info.busy |= now.is_some_and(|(_, since)| fading(since));
            let (none, never) = (0, f32::MAX);
            entries.push(SharpEntry {
                now: now.map_or(none, |n| n.0),
                now_since: now.map_or(never, |n| n.1),
                old: old.map_or(none, |o| o.0),
                old_since: old.map_or(never, |o| o.1),
            });
            if now.is_none() && run.contains(&position) && !self.damaged.contains(&photo) {
                let slot = slots[(position - run.start) as usize];
                if slot.x + slot.width > 0.0 && slot.x < area.width {
                    let (x, y) = slot.middle();
                    missing.push(((x - cx).powi(2) + (y - cy).powi(2), photo, wanted));
                }
            }
        }
        let entries = bytemuck::cast_slice(&entries);
        self.gpu.queue.write_buffer(&self.lists.sharp, 0, entries);
        let pieces = bytemuck::cast_slice(&pieces);
        self.gpu.queue.write_buffer(&self.lists.pieces, 0, pieces);

        missing.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let (mut wanted, unsharp): (Vec<_>, Vec<_>) = missing
            .into_iter()
            .map(|(_, photo, cut)| (photo, cut))
            .partition(|&(photo, _)| self.thumbs.has(photo));
        self.unsharp.set(unsharp.into_iter().map(|u| u.0).collect());
        // On a very large screen, those furthest from the middle stay blurry.
        let layers = &self.sharp[size].layers;
        let mut room = layers.count() - layers.in_use(self.frame);
        let size = SHARP_SIZES[size];
        let fit = wanted.iter().take_while(|(_, cut)| {
            let needs = cut.pieces(size);
            let fits = needs <= room;
            room = room.saturating_sub(needs);
            fits
        });
        let fit = fit.count();
        wanted.truncate(fit);
        info.sharp_missing = wanted.len() as u32;
        info.busy |= !wanted.is_empty() || info.sharp_uploaded > 0;
        let want = |(photo, cut)| Want { photo, size, cut };
        self.decoder.want(wanted.into_iter().map(want).collect());
    }

    /// Takes the pictures that have been decoded, unless nobody needs that size
    /// any more.
    fn receive_sharp(&mut self, time: f32, info: &mut FrameInfo) {
        let mut bytes = 0;
        while bytes < SHARP_UPLOAD_PER_FRAME {
            let Some(done) = self.decoder.next() else {
                break;
            };
            let Want { photo, cut, size } = done.want;
            if done.pieces.is_empty() {
                self.damaged.insert(photo);
                continue;
            }
            let used = [self.sharp_now, self.sharp_old].into_iter().flatten();
            let Some(now) = used.into_iter().find(|i| SHARP_SIZES[*i] == size) else {
                continue;
            };
            let sharp = &mut self.sharp[now];
            for (key, piece) in Key::all(photo, cut, size).zip(&done.pieces) {
                if let Some(layer) = sharp.layers.put(key, self.frame, time) {
                    bytes += piece.blocks.len();
                    sharp.write(&self.gpu.queue, layer, piece);
                }
            }
            info.sharp_uploaded += 1;
        }
    }

    /// Finds a part of a photo or all of it, if that has been loaded
    /// in a size. Returns what tells the shader where, and when it was loaded.
    fn find_sharp(
        &mut self,
        size: usize,
        photo: u32,
        cut: Cut,
        pieces: &mut Vec<u32>,
    ) -> Option<(u32, f32)> {
        let layers = &mut self.sharp[size].layers;
        let mut keys = Key::all(photo, cut, SHARP_SIZES[size]);
        let Cut::Whole(shape) = cut else {
            return layers.show(keys.next()?, self.frame);
        };
        let (width, count) = shape.cut(SHARP_SIZES[size]);
        let at = pieces.len();
        let room = self.lists.pieces.size() as usize / size_of::<u32>();
        if at + 2 + count as usize > room {
            return None;
        }
        pieces.extend([shape.value().to_bits(), width]);
        let mut loaded = 0.0f32;
        for key in keys {
            let Some((layer, since)) = layers.show(key, self.frame) else {
                pieces.truncate(at);
                return None;
            };
            pieces.push(layer);
            loaded = loaded.max(since);
        }
        Some((WHOLE | at as u32, loaded))
    }

    /// Finds photos in view that have no picture at all yet, when cells are too
    /// small to need sharp ones.
    fn look_for_unsharp(&mut self, cell: f64, visible: Range<u32>, info: &mut FrameInfo) {
        let last = std::mem::replace(&mut self.unsharp.last, visible.clone());
        if cell > SIZES[2] as f64 * STRETCH {
            self.unsharp.looked = 0..0;
            return;
        }
        if self.unsharp.looked == visible {
            return;
        }
        if last != visible {
            // Going through all of them is too much while scrolling.
            info.busy = true;
            return;
        }
        let photos = &self.list.photos[visible.start as usize..visible.end as usize];
        let middle = photos.len() / 2;
        let outward = (0..=middle).flat_map(|i| [Some(middle + i), middle.checked_sub(i + 1)]);
        let found = outward
            .filter_map(|at| photos.get(at?).copied())
            .filter(|&photo| self.store.is_blank(photo) && !self.thumbs.has(photo))
            .take(MOST_UNSHARP)
            .collect();
        self.unsharp.looked = visible;
        self.unsharp.set(found);
    }
}

impl Unsharp {
    fn set(&mut self, photos: Vec<u32>) {
        self.changed |= self.photos != photos;
        self.photos = photos;
    }
}

/// Begins to draw into a part of a target.
fn begin<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    area: Area,
) -> wgpu::RenderPass<'a> {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("grid"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    let [x, y, width, height] = [area.x, area.y, area.width, area.height].map(|v| v as f32);
    pass.set_viewport(x, y, width, height, 0.0, 1.0);
    pass
}

/// A pipeline that draws one rectangle per instance, on top of what's there.
pub fn pipeline(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fragment"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Binds resources in the order the shader numbers them.
pub fn bind<'a>(
    device: &wgpu::Device,
    label: &str,
    pipeline: &wgpu::RenderPipeline,
    resources: impl IntoIterator<Item = wgpu::BindingResource<'a>>,
) -> wgpu::BindGroup {
    let entries: Vec<_> = resources
        .into_iter()
        .enumerate()
        .map(|(i, resource)| wgpu::BindGroupEntry {
            binding: i as u32,
            resource,
        })
        .collect();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    })
}

/// Finds a photo in a list.
pub(crate) fn find(photos: &[u32], photo: u32) -> Option<u32> {
    const CHUNK: usize = 512;
    // Comparing all of a chunk at once is many times faster than one by one.
    let hit = |chunk: &[u32]| chunk.iter().fold(false, |hit, p| hit | (*p == photo));
    let chunk = photos.chunks(CHUNK).position(hit)?;
    let at = photos[chunk * CHUNK..].iter().position(|p| *p == photo)?;
    Some((chunk * CHUNK + at) as u32)
}

/// Makes textures with room for the most photos each size can show.
///
/// All of them are made up front, because allocating mid-zoom drops frames.
fn textures(gpu: &Gpu, camera: &Camera) -> ([TileTexture; 3], [SharpTexture; 3], Lists) {
    let needed = |smaller: Option<u32>, size: Option<u32>| {
        let limit = |size: u32| size as f64 * STRETCH;
        camera.most_visible(smaller.map_or(0.0, limit), size.map_or(f64::MAX, limit))
    };
    // While the style changes, photos of both are in view.
    let tiles = std::array::from_fn(|i| {
        // The largest tiles also fill in for sharp thumbnails, and the
        // smallest for everything, but larger cells always need fewer.
        let smaller = i.checked_sub(1).map(|i| SIZES[i]);
        TileTexture::new(&gpu.device, SIZES[i], needed(smaller, None) + MOST_FADING)
    });
    let sharp = std::array::from_fn(|i| {
        let smaller = if i == 0 { SIZES[2] } else { SHARP_SIZES[i - 1] };
        let limit = |size: u32| size as f64 * STRETCH;
        let cells = (
            limit(smaller),
            if i < 2 {
                limit(SHARP_SIZES[i])
            } else {
                f64::MAX
            },
        );
        let squares = camera.most_squares(cells.0, cells.1);
        let pieces = camera.pieces_in_rows(cells.0, cells.1);
        SharpTexture::new(&gpu.device, SHARP_SIZES[i], squares.max(pieces).min(2048))
    });
    let all = tiles.iter().map(|t: &TileTexture| &t.texture);
    clear(
        gpu,
        all.chain(sharp.iter().map(|s: &SharpTexture| &s.texture)),
    );
    let list = |label, bytes| {
        gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let entries = (needed(Some(SIZES[2]), None) + MOST_FADING) as u64;
    let lists = Lists {
        sharp: list("sharp list", entries * size_of::<SharpEntry>() as u64),
        pieces: list("pieces list", entries * 8 * size_of::<u32>() as u64),
        places: list("places list", entries * 2 * size_of::<[f32; 4]>() as u64),
        marks: list("marks list", needed(None, None).next_multiple_of(4) as u64),
    };
    (tiles, sharp, lists)
}

/// wgpu clears a texture the first time it's bound, which would otherwise land
/// in the middle of a scroll or a zoom.
fn clear<'a>(gpu: &Gpu, textures: impl IntoIterator<Item = &'a wgpu::Texture>) {
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    for texture in textures {
        encoder.clear_texture(texture, &Default::default());
    }
    gpu.queue.submit([encoder.finish()]);
}

impl TileTexture {
    fn uniform(&self) -> TilesUniform {
        TilesUniform {
            size: self.size as f32,
            per_row: self.pages.per_row,
            per_page: self.pages.per_row * self.pages.rows,
            capacity: self.ring.capacity(),
        }
    }

    fn new(device: &wgpu::Device, size: u32, needed: u32) -> Self {
        let pages = Pages {
            per_row: PAGE / size,
            rows: PAGE / size,
        };
        let per_page = pages.per_row * pages.rows;
        let count = needed.div_ceil(per_page);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("tiles"),
            size: wgpu::Extent3d {
                width: PAGE,
                height: PAGE,
                depth_or_array_layers: count,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            size,
            texture,
            ring: Ring::new(count * per_page),
            pages,
        }
    }
}

impl SharpTexture {
    fn new(device: &wgpu::Device, size: u32, layers: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sharp"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        Self {
            size,
            texture,
            layers: Layers::new(layers),
        }
    }

    fn write(&self, queue: &wgpu::Queue, layer: u32, piece: &Piece) {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &piece.blocks,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(piece.width * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: piece.width,
                height: self.size,
                depth_or_array_layers: 1,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn shaders_parse() {
        for source in [
            include_str!("grid.wgsl"),
            include_str!("text.wgsl"),
            include_str!("land.wgsl"),
        ] {
            if let Err(error) = wgpu::naga::front::wgsl::parse_str(source) {
                panic!("{}", error.emit_to_string(source));
            }
        }
    }
}
