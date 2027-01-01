//! Draws the timeline: photos from anywhere in the list, and the words around
//! them.

use super::*;
use crate::{
    calendar::{STEPS, Step},
    text::Kind,
    timeline::{DATES, Depth, NAMES, Placed},
};

/// The size of tiles used here, which is also the largest there is.
const TILES: usize = 2;
const TILES_PER_FRAME: usize = 200;
/// Which sharp size the photo below the mouse has.
const LARGE: usize = 2;
/// Photos that are larger than others by this part have a picture of their own.
const LARGER: f64 = 0.15;
/// How many sections to look at for a name.
const MOST_NAMES: usize = 160;

const LINE: text::Color = [0.033, 0.033, 0.033, 1.0];
const BAR: text::Color = [0.05, 0.05, 0.05, 1.0];
const LIGHT: text::Color = [0.24, 0.24, 0.24, 1.0];
const ACCENT: text::Color = [0.0, 0.231, 1.0, 1.0];
const WITHIN: text::Color = [0.013, 0.02, 0.04, 1.0];
const PANEL: text::Color = [0.018, 0.018, 0.018, 1.0];

/// Tiles of photos that aren't next to each other in the list. They have the place
/// in the texture of those that are.
pub(super) struct Scattered {
    on: bool,
    slots: Layers,
    /// Photos whose tiles are being read.
    batch: Arc<[u32]>,
}

impl Scattered {
    pub(super) fn new(tiles: &TileTexture) -> Self {
        Self {
            on: false,
            slots: Layers::new(tiles.ring.capacity()),
            batch: Arc::default(),
        }
    }

    pub(super) fn is_on(&self) -> bool {
        self.on
    }

    pub(super) fn forget(&mut self, photo: u32) {
        self.slots.forget(Key::square(photo));
    }
}

/// The parts of time that have something between two moments.
fn parts(step: Step, from: i64, to: i64) -> impl Iterator<Item = (i64, i64)> {
    let first = step.around(from);
    let next = move |(_, end): &(i64, i64)| Some(step.around(*end));
    std::iter::successors(Some(first), next).take_while(move |(start, _)| *start <= to)
}

/// How much room the name of a part needs, in points.
fn room_for(step: Step) -> f64 {
    match step {
        Step::Time(1000..60_000) => 64.0,
        Step::Time(length) if length < crate::calendar::DAY => 46.0,
        Step::Time(crate::calendar::DAY) => 30.0,
        Step::Time(_) => 46.0,
        Step::Months(1) => 36.0,
        Step::Months(12) => 42.0,
        Step::Months(_) => 62.0,
    }
}

/// The finest step whose parts have room for their names, given how many pixels a
/// millisecond has.
fn readable(zoom: f64, scale: f64) -> Step {
    let fits = |step: &&Step| step.shortest() as f64 * zoom >= room_for(**step) * scale;
    *STEPS.iter().find(fits).unwrap_or(&STEPS[STEPS.len() - 1])
}

/// A number that's never wide.
fn count(photos: u32) -> String {
    match photos {
        0..1000 => photos.to_string(),
        1000..10_000 => format!("{},{:03}", photos / 1000, photos % 1000),
        _ => format!("{}k", photos / 1000),
    }
}

fn faded([r, g, b, a]: text::Color, alpha: f64) -> text::Color {
    [r, g, b, a * alpha as f32]
}

impl Grid {
    /// Makes room for tiles of photos from anywhere, or for those of a part of the
    /// list again.
    pub(super) fn scatter(&mut self, on: bool) {
        if self.scattered.on == on {
            return;
        }
        self.tiles[TILES].ring.keep(0..0);
        self.scattered = Scattered {
            on,
            ..Scattered::new(&self.tiles[TILES])
        };
        if !on {
            self.loader.show(self.list.photos.clone(), 0..0, 0);
        }
        self.unsharp.looked = 0..0;
    }

    pub(super) fn draw_timeline(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> FrameInfo {
        let alpha = self.visible as f64 * self.camera.there();
        let cell = self.camera.timeline.cell();
        let most = self.lists.sharp.size() as usize / size_of::<SharpEntry>();
        let placed = self.camera.timeline.placed();
        let placed = placed[placed.len().saturating_sub(most)..].to_vec();
        let focusing = self.camera.timeline.is_focusing();
        let scale = self.scale;
        let shadow = |one: &Placed| 18.0 * scale * one.focused;
        let (bind, mut info) = self.scattered(&placed, cell, focusing, alpha, shadow);
        self.text.begin();
        self.touchable.clear();
        info.busy |= !self.write_timeline(alpha);
        let area = Area {
            x: self.origin.0,
            y: self.origin.1,
            width: self.width as f64,
            height: self.height as f64,
        };
        let load = wgpu::LoadOp::Clear(BACKGROUND);
        self.run(encoder, (target, load), area, &[(bind, info.cells)], 0);
        info
    }

    /// Gets everything ready to draw photos from anywhere in the list, in this order.
    /// `shadow` tells how wide the shadow around each is.
    pub(super) fn scattered(
        &mut self,
        placed: &[Placed],
        cell: f64,
        focusing: bool,
        alpha: f64,
        shadow: impl Fn(&Placed) -> f64,
    ) -> (wgpu::BindGroup, FrameInfo) {
        self.scatter(true);
        let time = self.started.elapsed().as_secs_f32() * 1000.0;
        let mut info = FrameInfo {
            cells: placed.len() as u32,
            cell_px: cell as f32,
            ..Default::default()
        };
        self.frame += 1;
        let slots = self.find_tiles(placed, &mut info);
        let sharp = self.find_pictures(placed, (cell, focusing), time, &mut info);

        let mut flags = SCATTERED | if sharp { SHARP } else { 0 };
        let mut marks: Vec<u8> = placed.iter().map(|p| self.mark_of(p.photo)).collect();
        if marks.iter().any(|mark| *mark != 0) {
            flags |= MARKED;
            marks.resize(marks.len().next_multiple_of(4), 0);
            self.gpu.queue.write_buffer(&self.lists.marks, 0, &marks);
        }
        let mut places: Vec<[f32; 4]> = Vec::with_capacity(placed.len() * 2);
        for (one, slot) in placed.iter().zip(slots) {
            let (area, shadow) = (one.area, shadow(one));
            places.push([area.x, area.y, area.width, area.height].map(|v| v as f32));
            places.push([
                slot.map_or(-1.0, |slot| slot as f32),
                one.alpha as f32,
                if shadow > 1.0 { shadow as f32 } else { 0.0 },
                0.0,
            ]);
        }
        let places = bytemuck::cast_slice(&places);
        self.gpu.queue.write_buffer(&self.lists.places, 0, places);
        let uniform = LayerUniform {
            viewport: [self.width as f32, self.height as f32],
            origin: [0.0; 2],
            first: 0,
            cols: 1,
            cell: cell as f32,
            gap: crate::layout::gap(cell) as f32,
            alpha: alpha as f32,
            radius: (3.0 * self.scale) as f32,
            time,
            page: PAGE as f32,
            base: self.tiles[0].uniform(),
            fine: self.tiles[TILES].uniform(),
            fine_first: 0,
            fine_end: u32::MAX,
            list_first: 0,
            flags,
            badge: self.badge(cell) as f32,
            outline: (cell as f32 * 0.02).max(5.0),
            row: cell as f32,
            first_place: 0,
        };
        let buffer = &self.uniforms[0];
        (self.gpu.queue).write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
        (self.bind(buffer, TILES), info)
    }

    /// Where the tile of each photo is, as far as it has been read.
    fn find_tiles(&mut self, placed: &[Placed], info: &mut FrameInfo) -> Vec<Option<u32>> {
        let frame = self.frame;
        let batch = self.scattered.batch.clone();
        if !batch.is_empty() {
            let ready = self.loader.request(TILES, 0..batch.len() as u32);
            let photos = &batch[ready.start as usize..ready.end as usize];
            let all = photos.len() == batch.len();
            let mut left = TILES_PER_FRAME;
            for &photo in photos {
                let key = Key::square(photo);
                if self.scattered.slots.show(key, frame).is_some() {
                    continue;
                }
                if left == 0 {
                    break;
                }
                left -= 1;
                if let Some(slot) = self.scattered.slots.put(key, frame, 0.0) {
                    self.upload_tile(photo, slot);
                    info.tiles_uploaded += 1;
                }
            }
            if all && left > 0 {
                self.scattered.batch = Arc::default();
            }
        }
        let slots = &mut self.scattered.slots;
        let mut find = |one: &Placed| Some(slots.show(Key::square(one.photo), frame)?.0);
        let found: Vec<Option<u32>> = placed.iter().map(&mut find).collect();
        let missing = placed.iter().zip(&found).filter(|(_, slot)| slot.is_none());
        let missing: Arc<[u32]> = missing.map(|(one, _)| one.photo).collect();
        info.busy |= !missing.is_empty();
        if self.scattered.batch.is_empty() && !missing.is_empty() {
            self.loader.show(missing.clone(), 0..0, 0);
            self.loader.request(TILES, 0..missing.len() as u32);
            self.scattered.batch = missing;
        }
        found
    }

    fn upload_tile(&self, photo: u32, slot: u32) {
        let (size, tiles) = (SIZES[TILES], &self.tiles[TILES]);
        for rect in tiles.pages.rects(slot..slot + 1, tiles.ring.capacity()) {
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
                self.store.tile(TILES, photo),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(size * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Finds the sharp pictures, and asks for missing ones. Returns whether they're
    /// needed at all.
    fn find_pictures(
        &mut self,
        placed: &[Placed],
        (cell, focusing): (f64, bool),
        time: f32,
        info: &mut FrameInfo,
    ) -> bool {
        let small = sharp_size(cell);
        if small != self.sharp_now {
            self.sharp_old = std::mem::replace(&mut self.sharp_now, small);
        }
        if focusing && small != Some(LARGE) {
            // At rest, nothing else is left to show.
            self.sharp_old = Some(LARGE);
        }
        self.receive_sharp(time, info);
        let (now, old) = (self.sharp_now, self.sharp_old);
        if now.is_none() && old.is_none() {
            self.decoder.want(Vec::new());
            return false;
        }
        let (middle, high) = (self.width as f64 / 2.0, self.height as f64);
        let mut missing: Vec<(f64, Want)> = Vec::new();
        let mut unsharp: Vec<(f64, u32)> = Vec::new();
        let mut entries = Vec::with_capacity(placed.len());
        let mut pieces = Vec::new();
        for one in placed {
            let shape = Shape::new(one.shape);
            let larger = focusing && one.focused > LARGER;
            let wants = [
                larger.then_some((LARGE, Cut::Whole(shape))),
                now.map(|size| (size, Cut::Middle)),
                old.filter(|_| !focusing).map(|size| (size, Cut::Middle)),
            ];
            let mut found: [Option<(u32, f32)>; 2] = [None, None];
            for (i, want) in wants.into_iter().enumerate() {
                let Some((size, cut)) = want else { continue };
                match self.find_sharp(size, one.photo, cut, &mut pieces) {
                    Some((picture, since)) => {
                        let flag = if Some(size) == now { 0 } else { SMALLER };
                        info.busy |= time - since < 130.0;
                        if let Some(free) = found.iter_mut().find(|one| one.is_none()) {
                            *free = Some((picture | flag, since));
                        }
                    }
                    // What's only there for a moment isn't worth it.
                    None if i == 2 || one.position == u32::MAX => {}
                    // The one in the pile asks for it already.
                    None if i == 1 && one.depth != Depth::Pile => {}
                    None if self.damaged.contains(&one.photo) => {}
                    None => {
                        let (x, y) = one.area.middle();
                        let far = (x - middle).hypot(y - high / 2.0) - one.focused * 1e6;
                        let photo = one.photo;
                        match self.thumbs.has(photo) {
                            true => {
                                let size = SHARP_SIZES[size];
                                missing.push((far, Want { photo, size, cut }));
                            }
                            false => unsharp.push((far, photo)),
                        }
                    }
                }
            }
            let (none, never) = (0, f32::MAX);
            entries.push(SharpEntry {
                now: found[0].map_or(none, |n| n.0),
                now_since: found[0].map_or(never, |n| n.1),
                old: found[1].map_or(none, |o| o.0),
                old_since: found[1].map_or(never, |o| o.1),
            });
        }
        let entries = bytemuck::cast_slice(&entries);
        self.gpu.queue.write_buffer(&self.lists.sharp, 0, entries);
        let pieces = bytemuck::cast_slice(&pieces);
        self.gpu.queue.write_buffer(&self.lists.pieces, 0, pieces);
        unsharp.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        unsharp.dedup_by_key(|one| one.1);
        self.unsharp
            .set(unsharp.into_iter().map(|one| one.1).collect());

        missing.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let room = |size: usize| {
            self.sharp[size].layers.count() - self.sharp[size].layers.in_use(self.frame)
        };
        let mut room = [room(0), room(1), room(2)];
        missing.retain(|(_, want)| {
            let size = SHARP_SIZES
                .iter()
                .position(|s| *s == want.size)
                .unwrap_or(0);
            let needs = want.cut.pieces(want.size);
            let fits = needs <= room[size];
            room[size] = room[size].saturating_sub(needs);
            fits
        });
        info.sharp_missing = missing.len() as u32;
        info.busy |= !missing.is_empty() || info.sharp_uploaded > 0;
        let wants = missing.into_iter().map(|(_, want)| want).collect();
        self.decoder.want(wants);
        true
    }

    /// Writes everything there is to read. Returns whether all of it is there, as
    /// only so much can be made at a time.
    fn write_timeline(&mut self, alpha: f64) -> bool {
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let (width, ground) = (self.width as f64, self.camera.timeline.ground());
        let Some((first, last)) = self.camera.timeline.ends() else {
            return true;
        };
        let mut complete = true;
        let line = points(1.0).max(1.0);
        let timeline = &self.camera.timeline;
        let zoom = timeline.zoom();
        let (from, to) = timeline.span();
        let (from, to) = ((from as i64).max(first), (to as i64).min(last));
        let ends = |start: i64, end: i64| {
            let (start, end) = (timeline.seen_x(start as f64), timeline.seen_x(end as f64));
            timeline.in_time(start, end)
        };
        let rule = |x: f64, y: f64, height: f64| Area {
            x,
            y,
            width: line,
            height,
        };

        // Days, months and years behind everything, and what's in them. Without
        // gaps, only those that have photos.
        let skips = timeline.skips_gaps();
        let piles = || timeline.piles().iter().map(|pile| (pile.from, pile.to));
        let step = match skips {
            true => timeline.step(),
            false => readable(zoom, scale),
        };
        let mut after = f64::NEG_INFINITY;
        if let Some(above) = step.within().filter(|_| from <= to) {
            let above_all: Vec<(i64, i64, (f64, f64))> = match skips {
                true => {
                    let mut all: Vec<(i64, i64, i64)> = Vec::new();
                    for (from, to) in piles() {
                        let (start, _) = above.around(from);
                        match all.last_mut().filter(|last| last.0 == start) {
                            Some(last) => last.2 = to,
                            None => all.push((start, from, to)),
                        }
                    }
                    let seen = |(start, from, to)| (start, from, ends(from, to));
                    let mut all: Vec<_> = all.into_iter().map(seen).collect();
                    all.sort_unstable_by(|a, b| a.2.0.total_cmp(&b.2.0));
                    all
                }
                false => parts(above, from, to)
                    .map(|(start, end)| (start, start, ends(start, end)))
                    .collect(),
            };
            for (start, _, (left, right)) in above_all {
                if left > 0.0 {
                    let down = rule(left, ground, points(DATES - 2.0));
                    self.text.fill(down, 0.0, faded(LINE, alpha));
                }
                let title = above.title(start);
                let Some(label) = self.text.label(Kind::Detail, &title, points(180.0)) else {
                    complete = false;
                    continue;
                };
                // It stays in view as long as any of its time does.
                let most = right.min(width) - label.width as f64 - points(8.0);
                let x = left.max(0.0) + points(8.0);
                // A month with a single pile has less room than its name needs. It
                // gets that as long as nothing else is there.
                let x = if skips { x } else { x.min(most) };
                if skips && x < after {
                    continue;
                }
                after = x + label.width as f64 + points(12.0);
                if x + label.width as f64 > 0.0 {
                    let color = faded(text::TITLE, alpha);
                    self.text.write(label, x, ground + points(30.0), color);
                }
            }
        }
        // Without gaps, the floor has them instead.
        let mut floors = vec![(0.0, width)];
        let mut all: Vec<(i64, (f64, f64))> = match skips {
            true => piles()
                .map(|(start, end)| (start, ends(start, end)))
                .collect(),
            false => parts(step, from, to)
                .map(|(start, end)| (start, ends(start, end)))
                .collect(),
        };
        // From left to right, whichever way time goes.
        all.sort_unstable_by(|a, b| a.1.0.total_cmp(&b.1.0));
        if skips {
            floors = all.iter().map(|one| one.1).collect();
        }
        for (left, right) in floors {
            let floor = Area {
                x: left,
                y: ground,
                width: right - left,
                height: line,
            };
            self.text.fill(floor, 0.0, faded(LINE, alpha));
        }
        let mut after = f64::NEG_INFINITY;
        for (start, (left, right)) in all {
            let tick = rule(left, ground, points(5.0));
            self.text.fill(tick, 0.0, faded(LIGHT, alpha * 0.5));
            let name = step.name(start, right - left > points(84.0));
            match self.text.label(Kind::Detail, &name, points(100.0)) {
                Some(label) => {
                    let x = (left + right - label.width as f64) / 2.0;
                    // Piles can be narrower than what they're called.
                    if x < after {
                        continue;
                    }
                    after = x + label.width as f64 + points(6.0);
                    let color = faded(text::DETAIL, alpha);
                    self.text.write(label, x, ground + points(14.0), color);
                }
                None => complete = false,
            }
        }

        // How many photos there are in a pile, if it doesn't show all of them.
        for pile in timeline.piles() {
            let there = alpha * (1.0 - pile.focused * 4.0).max(0.0);
            if pile.shown == pile.photos || there == 0.0 {
                continue;
            }
            let Some(label) = self
                .text
                .label(Kind::Detail, &count(pile.photos), points(60.0))
            else {
                complete = false;
                continue;
            };
            let x = pile.x - label.width as f64 / 2.0;
            let color = faded(text::DETAIL, there);
            self.text.write(label, x, pile.top - points(6.0), color);
            let area = Area {
                x: x - points(4.0),
                y: pile.top - points(20.0),
                width: label.width as f64 + points(8.0),
                height: points(20.0),
            };
            self.touchable.push((area, Touch::Span(pile.from, pile.to)));
        }
        complete &= self.write_names(from, to, alpha);
        complete &= self.write_way_out(alpha);
        complete &= self.write_strays(alpha);
        complete &= self.write_overview(alpha);
        complete & self.write_details(alpha)
    }

    /// Names what happened, the most important first, as long as there's room.
    fn write_names(&mut self, from: i64, to: i64, alpha: f64) -> bool {
        let (Some(names), sections) = (&self.list.names, &self.list.sections) else {
            return true;
        };
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let timeline = &self.camera.timeline;
        let (width, top) = (self.width as f64, timeline.ground() + points(DATES));
        let seen = timeline.between(from, to.saturating_add(1));
        if seen.is_empty() || sections.is_empty() {
            return true;
        }
        let first = sections.partition_point(|start| *start <= seen.start);
        let last = sections.partition_point(|start| *start < seen.end);
        let first = first.saturating_sub(1);
        let end = |section: usize| {
            let next = sections.get(section + 1).copied();
            next.unwrap_or(self.list.photos.len() as u32)
        };
        let size = |section: usize| end(section) - sections[section];
        let mut all: Vec<(u32, usize)> = (first..last).map(|s| (size(s), s)).collect();
        let most = MOST_NAMES.min(all.len());
        let largest_first = |a: &(u32, usize), b: &(u32, usize)| b.cmp(a);
        if all.len() > most {
            all.select_nth_unstable_by(most, largest_first);
            all.truncate(most);
        }
        all.sort_unstable_by(largest_first);

        let mut complete = true;
        let mut full: Vec<(f64, f64)> = Vec::new();
        for (_, section) in all {
            let taken = &self.list.taken;
            let first = taken[sections[section] as usize];
            let last = taken[end(section) as usize - 1];
            let left = timeline.x_of(first as f64).max(0.0);
            let right = timeline.x_of(last as f64).min(width);
            let name = names(section as u32);
            let known = !name.title.is_empty();
            let words = if known { name.title } else { name.detail };
            if words.is_empty() {
                continue;
            }
            // Before making the words, whether there may be room for them.
            let guess = points(words.chars().count().min(32) as f64 * 5.5);
            let long = right - left;
            if !known && long < guess {
                continue;
            }
            let pad = points(8.0);
            let left = left.min(width - guess).max(0.0);
            let free = |end: f64| !full.iter().any(|(a, b)| left < b + pad && *a < end + pad);
            if !free(right.max(left + guess)) {
                continue;
            }
            let Some(label) = self.text.label(Kind::Detail, &words, points(220.0)) else {
                complete = false;
                continue;
            };
            let end = right.max(left + label.width as f64);
            if !free(end) {
                continue;
            }
            full.push((left, end));
            let bar = Area {
                x: left,
                y: top + points(3.0),
                width: long.max(points(3.0)),
                height: points(2.0),
            };
            self.text.fill(bar, points(1.0), faded(LIGHT, alpha));
            let color = faded(text::TITLE, alpha * if known { 1.0 } else { 0.6 });
            self.text.write(label, left, top + points(18.0), color);
            let area = Area {
                x: left,
                y: top,
                width: end - left,
                height: points(NAMES),
            };
            let (oldest, newest) = timeline.in_time(first, last);
            self.touchable.push((area, Touch::Span(oldest, newest)));
        }
        complete
    }

    /// Says where to go if there's nothing here.
    fn write_way_out(&mut self, alpha: f64) -> bool {
        let Some((left, right)) = self.camera.timeline.nearest_outside() else {
            return true;
        };
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let (width, middle) = (self.width as f64, self.camera.timeline.ground() / 2.0);
        let mut complete = true;
        for (position, is_left) in [(left, true), (right, false)] {
            let Some(position) = position else { continue };
            let time = self.list.taken[position as usize];
            let day = Step::Time(crate::calendar::DAY);
            let day = day.title(day.around(time).0);
            let words = match is_left {
                true => format!("‹ {day}"),
                false => format!("{day} ›"),
            };
            let Some(label) = self.text.label(Kind::Detail, &words, points(220.0)) else {
                complete = false;
                continue;
            };
            let wide = label.width as f64 + 2.0 * points(10.0);
            let area = Area {
                x: match is_left {
                    true => points(12.0),
                    false => width - points(12.0) - wide,
                },
                y: middle - points(13.0),
                width: wide,
                height: points(26.0),
            };
            self.write_button(label, area, Touch::Moment(time), alpha);
        }
        complete
    }

    fn write_button(&mut self, label: text::Label, area: Area, touch: Touch, alpha: f64) {
        let scale = self.scale;
        let points = |points: f64| points * scale;
        self.text.fill(area, points(6.0), faded(LINE, alpha));
        let x = area.x + (area.width - label.width as f64) / 2.0;
        let y = area.y + area.height / 2.0 + points(4.0);
        self.text.write(label, x, y, faded(text::TITLE, alpha));
        self.touchable.push((area, touch));
    }

    /// Says how many photos were left out because they're far from all others.
    fn write_strays(&mut self, alpha: f64) -> bool {
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let timeline = &self.camera.timeline;
        let (older, newer, there) = timeline.strays();
        let (strip, edge) = (timeline.overview_area(), points(12.0));
        let after = strip.x + strip.width + points(8.0);
        let mut complete = true;
        let (left, right) = timeline.in_time((older, "older"), (newer, "newer"));
        for ((photos, words), x, width, is_left) in [
            (left, edge, strip.x - points(8.0) - edge, true),
            (right, after, self.width as f64 - edge - after, false),
        ] {
            if photos == 0 {
                continue;
            }
            let words = match (there, is_left) {
                (true, _) => format!("Hide {}", count(photos)),
                (false, true) => format!("‹ {} {words}", count(photos)),
                (false, false) => format!("{} {words} ›", count(photos)),
            };
            let Some(label) = self.text.label(Kind::Detail, &words, width - points(8.0)) else {
                complete = false;
                continue;
            };
            let area = Area {
                x,
                y: strip.y + points(3.0),
                width,
                height: points(28.0),
            };
            self.write_button(label, area, Touch::Strays(!there), alpha);
        }
        complete
    }

    /// Shows how many photos there are all the time, and which part of it is above.
    fn write_overview(&mut self, alpha: f64) -> bool {
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let (width, bars) = (self.width as f64, self.camera.timeline.overview().to_vec());
        let timeline = &self.camera.timeline;
        let (Some((from, to)), area) = (timeline.overview_ends(), timeline.overview_area()) else {
            return true;
        };
        let (base, high) = (area.y + points(28.0), points(22.0));
        let left = timeline.overview_x(timeline.time_at(0.0));
        let right = timeline.overview_x(timeline.time_at(width));
        let wide = (right - left).max(points(6.0));
        let frame = Area {
            x: ((left + right - wide) / 2.0).clamp(area.x, area.x + area.width - wide),
            y: base - high - points(3.0),
            width: wide,
            height: high + points(6.0),
        };
        self.text.fill(frame, points(4.0), faded(ACCENT, alpha));
        let edge = points(1.5);
        let within = Area {
            x: frame.x + edge,
            y: frame.y + edge,
            width: frame.width - 2.0 * edge,
            height: frame.height - 2.0 * edge,
        };
        self.text.fill(within, points(3.0), faded(WITHIN, alpha));
        let step = area.width / bars.len().max(1) as f64;
        for (i, part) in bars.iter().enumerate().filter(|(_, part)| **part > 0.0) {
            let height = (high * *part as f64).max(points(1.0));
            let x = area.x + i as f64 * step;
            let inside = (frame.x..frame.x + frame.width).contains(&(x + step / 2.0));
            let bar = Area {
                x,
                y: base - height,
                width: (step - points(1.0)).max(1.0),
                height,
            };
            let color = if inside { LIGHT } else { BAR };
            self.text.fill(bar, 0.0, faded(color, alpha));
        }
        let mut complete = true;
        let step = readable(area.width / (to - from).max(1) as f64, scale);
        // Nothing here says which year a month or which day an hour is of.
        let step = step.within().unwrap_or(step);
        for (start, end) in parts(step, from, to) {
            let x = |time: i64| timeline.overview_x(time as f64);
            let (left, right) = timeline.in_time(x(start), x(end));
            let label = self
                .text
                .label(Kind::Detail, &step.title(start), points(180.0));
            match label {
                // A year that has just begun has little room, if there's another.
                Some(label) if right - left < label.width as f64 && (start > from || end <= to) => {
                }
                Some(label) => {
                    let most = (area.x + area.width - label.width as f64).max(area.x);
                    let x = (left + right - label.width as f64) / 2.0;
                    let x = x.clamp(area.x, most);
                    let color = faded(text::DETAIL, alpha * 0.7);
                    self.text.write(label, x, base + points(14.0), color);
                }
                None => complete = false,
            }
        }
        complete
    }

    /// Says more about the photo below the mouse.
    fn write_details(&mut self, alpha: f64) -> bool {
        let timeline = &self.camera.timeline;
        let (Some(details), Some(position)) = (&self.list.details, timeline.focus()) else {
            return true;
        };
        let placed = timeline.placed().last();
        let Some(photo) = placed.filter(|p| p.position == position && p.focused > 0.3) else {
            return true;
        };
        let points = |points: f64| points * self.scale;
        let alpha = alpha * ((photo.focused - 0.3) / 0.5).min(1.0);
        let caption = details(position);
        let mut lines = Vec::new();
        for (kind, words, color) in [
            (Kind::Title, &caption.title, text::TITLE),
            (Kind::Detail, &caption.detail, text::DETAIL),
        ] {
            if words.is_empty() {
                continue;
            }
            match self.text.label(kind, words, points(300.0)) {
                Some(label) => lines.push((label, color)),
                None => return false,
            }
        }
        let widest = lines.iter().map(|(label, _)| label.width).max();
        let Some(widest) = widest else { return true };
        let (pad, edge) = (points(10.0), points(6.0));
        let width = widest as f64 + 2.0 * pad;
        let height = points(10.0 + 17.0 * lines.len() as f64);
        let most = (self.width as f64 - edge - width).max(edge);
        let x = photo.area.x + (photo.area.width - width) / 2.0;
        let above = photo.area.y - height - edge;
        let area = Area {
            x: x.clamp(edge, most),
            // Without room above it, it's on the photo.
            y: if above < edge {
                photo.area.y + edge
            } else {
                above
            },
            width,
            height,
        };
        self.text.fill(area, points(6.0), faded(PANEL, alpha));
        for (i, (label, color)) in lines.into_iter().enumerate() {
            let line = area.y + points(18.0 + 17.0 * i as f64);
            self.text
                .write(label, area.x + pad, line, faded(color, alpha));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_always_have_room() {
        for i in 0..400 {
            let zoom = 0.22 * 0.95f64.powi(i);
            let step = readable(zoom, 2.0);
            let wide = step.shortest() as f64 * zoom;
            assert!(wide >= room_for(step) * 2.0 || step == STEPS[STEPS.len() - 1]);
            // Not much more than necessary.
            assert!(wide < 2.0 * 64.0 * 2.7 || i == 0, "{step:?}: {wide}");
        }
        let year = Step::Months(12);
        let around = |text: &str| year.around(pica_library::dates::from_exif(text, None).unwrap());
        let (from, to) = (around("2019-05-01 00:00:00"), around("2021-02-01 00:00:00"));
        let years: Vec<_> = parts(year, from.0 + 5, to.0).collect();
        assert_eq!((years.len(), years[0], years[2]), (3, from, to));
        let counts = [7, 999, 1000, 9_999, 12_345].map(count);
        assert_eq!(counts, ["7", "999", "1,000", "9,999", "12k"]);
    }
}
