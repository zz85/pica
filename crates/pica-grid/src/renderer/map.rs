//! Draws the map: the world, names of countries and towns, then photos on top.

use super::*;
use crate::{
    land::{DETAILS, Land, Layer, Name, Names, Part},
    map::{CELL, Pin},
    text::{Color, Kind},
};
use std::sync::OnceLock;
use wgpu::util::DeviceExt as _;

/// The most names of towns at once, and room around each, in points.
const MOST_NAMES: usize = 70;
const ROOM: f64 = 12.0;
/// From here on, towns say enough about where this is.
const NO_COUNTRIES: f64 = 90_000.0;
/// How long the world takes to appear, in seconds.
const COME: f64 = 0.2;

const SEA: Color = [0.0060, 0.0072, 0.0092, 1.0];
const COUNTRY: Color = [0.42, 0.42, 0.42, 1.0];
const TOWN: Color = [0.24, 0.24, 0.24, 1.0];
const DOT: Color = [0.18, 0.18, 0.18, 1.0];
const FRAME: Color = [0.72, 0.72, 0.72, 1.0];
const COUNT: Color = [0.0, 0.0, 0.0, 0.72];
const PANEL: Color = [0.018, 0.018, 0.018, 1.0];

/// The color of a layer, and half of how wide its lines are in points.
fn look(layer: Layer) -> (Color, f64) {
    match layer {
        Layer::Land => ([0.0185, 0.0185, 0.0190, 1.0], 0.0),
        Layer::Built => ([0.0300, 0.0296, 0.0290, 1.0], 0.0),
        Layer::Lakes => (SEA, 0.0),
        Layer::SmallRoads => ([0.0420, 0.0415, 0.0400, 1.0], 0.35),
        Layer::Roads => ([0.0560, 0.0550, 0.0520, 1.0], 0.5),
        Layer::States => ([0.0420, 0.0420, 0.0440, 1.0], 0.35),
        Layer::Shores => ([0.0520, 0.0560, 0.0620, 1.0], 0.4),
        Layer::Borders => ([0.1000, 0.1000, 0.1040, 1.0], 0.5),
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ViewUniform {
    color: [f32; 4],
    viewport: [f32; 2],
    center: [f32; 2],
    rest: [f32; 2],
    zoom: f32,
    half: f32,
}

/// The world as the GPU has it.
struct World {
    points: wgpu::Buffer,
    indices: wgpu::Buffer,
    lines: wgpu::Buffer,
    parts: Vec<Part>,
    names: Names,
}

pub(super) struct Ground {
    area: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    /// Another thread reads the world when it's first needed.
    world: Arc<OnceLock<World>>,
    asked: bool,
    /// When it was there.
    since: Option<Instant>,
}

impl Ground {
    pub(super) fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("../land.wgsl"));
        let pipeline = |line: bool| {
            let (vertex, fragment, topology, step_mode, attributes) = match line {
                true => (
                    "line",
                    "stroke",
                    wgpu::PrimitiveTopology::TriangleStrip,
                    wgpu::VertexStepMode::Instance,
                    wgpu::vertex_attr_array![0 => Float32x4],
                ),
                false => (
                    "area",
                    "fill",
                    wgpu::PrimitiveTopology::TriangleList,
                    wgpu::VertexStepMode::Vertex,
                    wgpu::vertex_attr_array![0 => Float32x2],
                ),
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("land"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: attributes[0].format.size(),
                        step_mode,
                        attributes: &attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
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
        };
        Self {
            area: pipeline(false),
            line: pipeline(true),
            world: Arc::default(),
            asked: false,
            since: None,
        }
    }

    /// Has another thread read the world, once.
    fn ask(&mut self, device: &wgpu::Device) {
        if std::mem::replace(&mut self.asked, true) {
            return;
        }
        let (device, world) = (device.clone(), self.world.clone());
        std::thread::spawn(move || {
            priority::background();
            let (land, names) = rayon::join(Land::read, Names::read);
            let buffer = |contents: &[u8], usage| {
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("land"),
                    contents,
                    usage,
                })
            };
            let _ = world.set(World {
                points: buffer(
                    bytemuck::cast_slice(&land.points),
                    wgpu::BufferUsages::VERTEX,
                ),
                indices: buffer(
                    bytemuck::cast_slice(&land.indices),
                    wgpu::BufferUsages::INDEX,
                ),
                lines: buffer(
                    bytemuck::cast_slice(&land.lines),
                    wgpu::BufferUsages::VERTEX,
                ),
                parts: land.parts,
                names,
            });
        });
    }
}

/// What to draw of a layer, and how.
struct Piece {
    is_area: bool,
    bind: wgpu::BindGroup,
    runs: Vec<Range<u32>>,
}

fn faded([r, g, b, a]: Color, alpha: f64) -> Color {
    [r, g, b, a * alpha as f32]
}

/// A number that has room on a photo.
fn count(photos: u32) -> String {
    match photos {
        0..1000 => photos.to_string(),
        1000..10_000 => format!("{},{:03}", photos / 1000, photos % 1000),
        _ => format!("{}k", photos / 1000),
    }
}

/// Names that are written so far, and where there's no room for others.
struct Written {
    full: Vec<Area>,
    complete: bool,
}

impl Written {
    fn is_free(&self, area: &Area) -> bool {
        let apart = |other: &Area| {
            let both = area.within(*other);
            both.width <= 0.0 || both.height <= 0.0
        };
        self.full.iter().all(apart)
    }
}

impl Grid {
    pub(super) fn draw_map(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
    ) -> FrameInfo {
        self.ground.ask(&self.gpu.device);
        let alpha = self.visible as f64 * self.camera.there();
        let cell = self.points(CELL);
        let most = self.lists.sharp.size() as usize / size_of::<SharpEntry>();
        let placed = self.camera.map.placed();
        let placed = placed[placed.len().saturating_sub(most)..].to_vec();
        let focusing = self.camera.map.is_focusing();
        let shadow = 5.0 * self.scale;
        let (bind, mut info) = self.scattered(&placed, cell, focusing, alpha, |_| shadow);

        let there = match (self.ground.world.get(), self.ground.since) {
            (None, _) => 0.0,
            (Some(_), None) => {
                self.ground.since = Some(Instant::now());
                0.0
            }
            (Some(_), Some(since)) => (since.elapsed().as_secs_f64() / COME).min(1.0),
        };
        info.busy |= there < 1.0;
        let pieces = self.pieces(alpha * there);

        self.text.begin();
        self.touchable.clear();
        let pins = self.camera.map.pins().to_vec();
        info.busy |= !self.write_places(&pins, alpha * there);
        let below = self.text.count();
        info.busy |= !self.write_counts(&pins, alpha);

        let area = Area {
            x: self.origin.0,
            y: self.origin.1,
            width: self.width as f64,
            height: self.height as f64,
        };
        let mix = |sea: f32, behind: f64| behind + (sea as f64 - behind) * alpha;
        let sea = wgpu::Color {
            r: mix(SEA[0], BACKGROUND.r),
            g: mix(SEA[1], BACKGROUND.g),
            b: mix(SEA[2], BACKGROUND.b),
            a: 1.0,
        };
        let words = self.text.finish((area.width, area.height));
        let mut pass = begin(encoder, target, wgpu::LoadOp::Clear(sea), area);
        if let Some(world) = self.ground.world.get() {
            for piece in &pieces {
                pass.set_pipeline(match piece.is_area {
                    true => &self.ground.area,
                    false => &self.ground.line,
                });
                pass.set_bind_group(0, &piece.bind, &[]);
                match piece.is_area {
                    true => {
                        pass.set_vertex_buffer(0, world.points.slice(..));
                        pass.set_index_buffer(world.indices.slice(..), wgpu::IndexFormat::Uint32);
                        for run in &piece.runs {
                            pass.draw_indexed(run.clone(), 0, 0..1);
                        }
                    }
                    false => {
                        pass.set_vertex_buffer(0, world.lines.slice(..));
                        for run in &piece.runs {
                            pass.draw(0..4, run.clone());
                        }
                    }
                }
            }
        }
        if let Some(words) = &words {
            words.draw_some(&mut pass, 0..below);
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..4, 0..info.cells);
        if let Some(words) = &words {
            words.draw(&mut pass, below);
        }
        info
    }

    fn points(&self, points: f64) -> f64 {
        points * self.scale
    }

    /// The parts of the world that are in view.
    fn pieces(&self, alpha: f64) -> Vec<Piece> {
        let Some(world) = self.ground.world.get() else {
            return Vec::new();
        };
        let sight = self.camera.map.sight();
        let detail = DETAILS.partition_point(|from| *from <= sight.zoom).max(1) - 1;
        let (width, height) = (self.width as f64, self.height as f64);
        let (half_x, half_y) = (width / 2.0 / sight.zoom, height / 2.0 / sight.zoom);
        // The world goes around, so some of it can be there twice.
        let middles = [-1.0, 0.0, 1.0].map(|turn| (sight.at.0 + turn, sight.at.1));
        let mut pieces = Vec::new();
        for layer in Layer::ALL {
            let room = sight.zoom / self.scale / layer.from().max(1.0);
            // Comes in slowly while going closer.
            let there = ((room.log2() * 1.5).clamp(0.0, 1.0)) * alpha;
            let part = (world.parts.iter()).find(|p| p.layer == layer && p.detail == detail);
            let Some(part) = part.filter(|_| there > 0.0) else {
                continue;
            };
            let (color, half) = look(layer);
            for middle in middles {
                let (left, right) = (middle.0 - half_x, middle.0 + half_x);
                let (top, bottom) = (middle.1 - half_y, middle.1 + half_y);
                if right <= 0.0 || left >= 1.0 {
                    continue;
                }
                // Lines can reach over the edge a bit.
                let edge = 4.0 / sight.zoom;
                let is_seen = |area: &[f32; 4]| {
                    let [x, y, to_x, to_y] = area.map(|v| v as f64);
                    x < right + edge && to_x > left - edge && y < bottom + edge && to_y > top - edge
                };
                let mut runs: Vec<Range<u32>> = Vec::new();
                for chunk in part.chunks.iter().filter(|chunk| is_seen(&chunk.area)) {
                    match runs.last_mut().filter(|last| last.end == chunk.run.start) {
                        Some(last) => last.end = chunk.run.end,
                        None => runs.push(chunk.run.clone()),
                    }
                }
                if runs.is_empty() {
                    continue;
                }
                let center = [middle.0 as f32, middle.1 as f32];
                let uniform = ViewUniform {
                    color: faded(color, there),
                    viewport: [width as f32, height as f32],
                    center,
                    rest: [
                        (middle.0 - center[0] as f64) as f32,
                        (middle.1 - center[1] as f64) as f32,
                    ],
                    zoom: sight.zoom as f32,
                    half: (half * self.scale) as f32,
                };
                let buffer =
                    (self.gpu.device).create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("land view"),
                        contents: bytemuck::bytes_of(&uniform),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                let pipeline = match layer.is_area() {
                    true => &self.ground.area,
                    false => &self.ground.line,
                };
                pieces.push(Piece {
                    is_area: layer.is_area(),
                    bind: super::bind(
                        &self.gpu.device,
                        "land",
                        pipeline,
                        [buffer.as_entire_binding()],
                    ),
                    runs,
                });
            }
        }
        pieces
    }

    /// Writes the names of countries and towns, the most important first, as long as
    /// there's room beside the photos.
    fn write_places(&mut self, pins: &[Pin], alpha: f64) -> bool {
        let Some(world) = self.ground.world.get().filter(|_| alpha > 0.0) else {
            return true;
        };
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let (width, height) = (self.width as f64, self.height as f64);
        let map = &self.camera.map;
        // How wide the world is in points.
        let wide = map.sight().zoom / scale;
        let edge = points(3.0);
        let mut written = Written {
            full: Vec::with_capacity(pins.len() + MOST_NAMES),
            complete: true,
        };
        for pin in pins.iter().filter(|pin| pin.alpha > 0.5) {
            written.full.push(Area {
                x: pin.area.x - edge,
                y: pin.area.y - edge,
                width: pin.area.width + 2.0 * edge,
                height: pin.area.height + 2.0 * edge,
            });
        }
        let photos = written.full.len();
        let on_screen = |name: &Name| {
            let (x, y) = map.on_screen((name.at.0 as f32, name.at.1 as f32));
            let inside = (0.0..width).contains(&x) && (0.0..height).contains(&y);
            inside.then_some((x, y))
        };
        let high = points(16.0);
        let countries = 1.0 - ((wide / NO_COUNTRIES).log2() * 2.0).clamp(0.0, 1.0);
        if countries > 0.0 {
            let seen = world.names.countries.iter();
            for name in seen.take_while(|name| name.from <= wide * 2.0) {
                let Some((x, y)) = on_screen(name) else {
                    continue;
                };
                let Some(label) = self.text.label(Kind::Detail, name.name, points(220.0)) else {
                    written.complete = false;
                    continue;
                };
                let area = Area {
                    x: x - label.width as f64 / 2.0 - points(ROOM) / 2.0,
                    y: y - high / 2.0,
                    width: label.width as f64 + points(ROOM),
                    height: high,
                };
                if written.is_free(&area) {
                    written.full.push(area);
                    let color = faded(COUNTRY, alpha * countries);
                    let left = area.x + points(ROOM) / 2.0;
                    self.text.write(label, left, y + points(4.0), color);
                }
            }
        }
        let mut left = MOST_NAMES;
        for name in (world.names.towns.iter()).take_while(|name| name.from <= wide) {
            let Some((x, y)) = on_screen(name) else {
                continue;
            };
            if left == 0 {
                break;
            }
            // Before making the words, whether there may be room for them.
            let guess = points(name.name.chars().count().min(30) as f64 * 5.5);
            // Below the photo, if there is one on it.
            let on = (written.full[..photos].iter()).find(|area| area.contains(x, y));
            let place = |wide: f64| match on {
                Some(photo) => Area {
                    x: photo.x + (photo.width - wide) / 2.0,
                    y: photo.y + photo.height,
                    width: wide,
                    height: high,
                },
                None => Area {
                    x: x - points(4.0),
                    y: y - high / 2.0,
                    width: wide + points(11.0),
                    height: high,
                },
            };
            if !written.is_free(&place(guess)) {
                continue;
            }
            let Some(label) = self.text.label(Kind::Detail, name.name, points(180.0)) else {
                written.complete = false;
                continue;
            };
            let area = place(label.width as f64);
            if !written.is_free(&area) {
                continue;
            }
            let words = match on {
                Some(_) => area.x,
                None => {
                    let dot = Area {
                        x: x - points(1.5),
                        y: y - points(1.5),
                        width: points(3.0),
                        height: points(3.0),
                    };
                    self.text.fill(dot, points(1.5), faded(DOT, alpha));
                    x + points(6.0)
                }
            };
            let line = area.y + points(12.0);
            self.text.write(label, words, line, faded(TOWN, alpha));
            written.full.push(area);
            left -= 1;
        }
        // Around photos, so that they stand out from the land.
        let line = points(1.5);
        for pin in pins {
            let frame = Area {
                x: pin.area.x - line,
                y: pin.area.y - line,
                width: pin.area.width + 2.0 * line,
                height: pin.area.height + 2.0 * line,
            };
            let color = faded(FRAME, self.visible as f64 * self.camera.there() * pin.alpha);
            self.text.fill(frame, points(4.5), color);
        }
        written.complete
    }

    /// Writes how many photos each stands for, and more about what's below the mouse.
    fn write_counts(&mut self, pins: &[Pin], alpha: f64) -> bool {
        let scale = self.scale;
        let points = |points: f64| points * scale;
        let mut complete = true;
        for (i, pin) in pins.iter().enumerate() {
            let corner = (
                pin.area.x + pin.area.width - points(10.0),
                pin.area.y + points(10.0),
            );
            let covered = (pins[i + 1..].iter())
                .any(|other| other.alpha > 0.5 && other.area.contains(corner.0, corner.1));
            if pin.photos < 2 || covered {
                continue;
            }
            let words = count(pin.photos);
            let Some(label) = self.text.label(Kind::Detail, &words, points(60.0)) else {
                complete = false;
                continue;
            };
            let (pad, there) = (points(4.0), alpha * pin.alpha);
            let inset = points(3.0);
            let area = Area {
                x: pin.area.x + pin.area.width - label.width as f64 - 2.0 * pad - inset,
                y: pin.area.y + inset,
                width: label.width as f64 + 2.0 * pad,
                height: points(16.0),
            };
            self.text.fill(area, points(5.0), faded(COUNT, there));
            let line = area.y + points(12.0);
            self.text
                .write(label, area.x + pad, line, faded(text::TITLE, there));
        }
        complete & self.write_about(alpha)
    }

    fn write_about(&mut self, alpha: f64) -> bool {
        let (Some(pin), Some(together)) = (self.camera.map.focus(), &self.list.together) else {
            self.about = None;
            return true;
        };
        let (pin, key) = (*pin, (pin.best, pin.photos));
        // Going through all of its photos once is enough.
        let known = self.about.as_ref().filter(|(of, _)| *of == key);
        let caption = match known {
            Some((_, caption)) => caption.clone(),
            // Another thread is finding out what goes where.
            None if self.camera.map.is_waiting() => return false,
            None => together(self.camera.map.positions_of(&pin)),
        };
        self.about = Some((key, caption.clone()));
        let points = |points: f64| points * self.scale;
        let mut lines = Vec::new();
        for (kind, words, color) in [
            (Kind::Title, &caption.title, text::TITLE),
            (Kind::Detail, &caption.detail, text::DETAIL),
        ] {
            if words.is_empty() {
                continue;
            }
            match self.text.label(kind, words, points(320.0)) {
                Some(label) => lines.push((label, color)),
                None => return false,
            }
        }
        let Some(widest) = lines.iter().map(|(label, _)| label.width).max() else {
            return true;
        };
        let (pad, edge) = (points(10.0), points(6.0));
        let (width, height) = (
            widest as f64 + 2.0 * pad,
            points(10.0 + 17.0 * lines.len() as f64),
        );
        let x = pin.area.x + (pin.area.width - width) / 2.0;
        let above = pin.area.y - height - edge;
        let area = Area {
            x: x.clamp(edge, (self.width as f64 - edge - width).max(edge)),
            y: match above < edge {
                true => pin.area.y + pin.area.height + edge,
                false => above,
            },
            width,
            height,
        };
        let alpha = alpha * pin.focused;
        self.text.fill(area, points(6.0), faded(PANEL, alpha));
        for (i, (label, color)) in lines.into_iter().enumerate() {
            let line = area.y + points(18.0 + 17.0 * i as f64);
            self.text
                .write(label, area.x + pad, line, faded(color, alpha));
        }
        true
    }
}
