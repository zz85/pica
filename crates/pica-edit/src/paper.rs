//! Draws collages, the same way for the screen and for a file: the page, what's
//! around the photos, and the photos with their edits.

use crate::{
    Developer, Edit, Original, Pixels, Place,
    collage::{Design, Part, Piece},
    develop::{FORMAT, covering},
};
use anyhow::Result;
use bytemuck::{Pod, Zeroable};
use std::{collections::HashMap, ops::Range};

/// How dark the shadow below a photo is.
const SHADOW: f32 = 0.55;
/// The same for the one of words that lie on a photo.
const WORDS: f64 = 0.55;
/// What's written on a white frame.
const PEN: u8 = 52;
/// White isn't quite that on a print.
const WHITE: [u8; 3] = [250, 249, 246];
/// Where a photo isn't there yet.
const EMPTY: [u8; 3] = [128; 3];
/// How much is hidden of what lies beyond the edge of the page.
const HIDDEN: f64 = 0.8;

/// How much of each pixel letters cover, row by row from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Where a page is on a target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    /// Its top left corner, in pixels.
    pub x: f64,
    pub y: f64,
    /// Pixels for a page's longer side.
    pub scale: f64,
    pub target: (u32, u32),
    /// How much of the page is there, from 0 to 1. The photos always are.
    pub there: f64,
    /// What it lies on, if there's something around it.
    pub on: Option<[u8; 3]>,
}

/// An area of one color, as the shader wants it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Sheet {
    color: [f32; 4],
    middle: [f32; 2],
    size: [f32; 2],
    viewport: [f32; 2],
    turn: [f32; 2],
    words: [f32; 2],
    round: f32,
    soft: f32,
    row: f32,
    /// The shader reads them in steps of 16 bytes.
    unused: [f32; 3],
}

/// What to draw for a photo.
pub struct Laid {
    pub photo: usize,
    /// Below the photo, with its caption.
    around: Range<u32>,
    /// Instead of it.
    empty: Range<u32>,
    pub place: Place,
    pub part: Part,
}

/// A collage that's ready to be drawn.
pub struct Spread {
    page: Range<u32>,
    pub photos: Vec<Laid>,
    title: Range<u32>,
    outside: Range<u32>,
}

pub struct Paper {
    pipeline: wgpu::RenderPipeline,
    sheets: wgpu::Buffer,
    words: wgpu::Texture,
    title: Option<Row>,
    /// By photo.
    captions: HashMap<usize, Row>,
    bind: Option<wgpu::BindGroup>,
}

/// Where words are in the texture.
#[derive(Clone, Copy, Debug)]
struct Row {
    start: u32,
    width: u32,
    height: u32,
}

fn light([r, g, b]: [u8; 3], alpha: f64) -> [f32; 4] {
    let light = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    [light(r), light(g), light(b), alpha as f32]
}

impl Paper {
    /// For targets of the same format as the developer's.
    pub fn new(developer: &Developer) -> Self {
        let device = &developer.gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("paper.wgsl"));
        Self {
            pipeline: covering(device, "paper", &shader, developer.format),
            sheets: sheets(developer, 64),
            words: words(developer, 1, 1),
            title: None,
            captions: HashMap::new(),
            bind: None,
        }
    }

    /// The title, and what stands below photos, in the size in which it's drawn.
    pub fn write(
        &mut self,
        developer: &Developer,
        title: Option<&Words>,
        captions: &[(usize, Words)],
    ) {
        let all = || title.into_iter().chain(captions.iter().map(|c| &c.1));
        let width = all().map(|words| words.width).max().unwrap_or(1);
        let height: u32 = all().map(|words| words.height).sum();
        let mut pixels = vec![0; (width * height.max(1)) as usize];
        let mut start = 0;
        let mut add = |words: &Words| {
            for (at, row) in words.pixels.chunks(words.width.max(1) as usize).enumerate() {
                let to = (start as usize + at) * width as usize;
                pixels[to..to + row.len()].copy_from_slice(row);
            }
            start += words.height;
            Row {
                start: start - words.height,
                width: words.width,
                height: words.height,
            }
        };
        self.title = title.map(&mut add);
        self.captions = captions.iter().map(|c| (c.0, add(&c.1))).collect();
        self.words = words(developer, width, height.max(1));
        developer.write(&self.words, &pixels);
        self.bind = None;
    }

    /// Gets a collage ready. Has to happen before the pass that draws it.
    pub fn lay(
        &mut self,
        developer: &Developer,
        design: &Design,
        pieces: &[(usize, Piece)],
        view: &View,
    ) -> Spread {
        let mut all: Vec<Sheet> = Vec::with_capacity(3 * pieces.len() + 3);
        let viewport = [view.target.0 as f32, view.target.1 as f32];
        let sheet = |[x, y, width, height]: [f64; 4], color: [f32; 4]| Sheet {
            color,
            middle: [(x + width / 2.0) as f32, (y + height / 2.0) as f32],
            size: [width as f32, height as f32],
            viewport,
            turn: [0.0, 1.0],
            words: [0.0; 2],
            round: 0.0,
            soft: 0.0,
            row: 0.0,
            unused: [0.0; 3],
        };
        let count = |all: &Vec<Sheet>| all.len() as u32;
        let page = design.page();
        let page = whole([view.x, view.y, page.0 * view.scale, page.1 * view.scale]);
        if view.on.is_some() {
            let soft = (view.scale * 0.012) as f32;
            let mut shadow = sheet(page, light([0; 3], 0.5 * view.there));
            shadow.middle[1] += soft * 0.3;
            all.push(Sheet { soft, ..shadow });
        }
        all.push(sheet(page, light(design.paper, view.there)));
        let below = 0..count(&all);
        let ink = if design.is_light() { 28 } else { 240 };
        // What's to be read on a photo needs something darker around it.
        let write = |row: &Row, [x, y, by]: [f64; 3], ink: u8, over_photo: bool, there: f64| {
            let (width, height) = (row.width as f64 * by, row.height as f64 * by);
            let place = [
                (x - width / 2.0).round(),
                (y - height / 2.0).round(),
                width,
                height,
            ];
            let words = Sheet {
                words: [row.width as f32, row.height as f32],
                row: row.start as f32,
                ..sheet(place, light([ink; 3], there))
            };
            let mut below = words;
            below.color = light([0; 3], WORDS * there);
            below.middle[1] += (height * 0.035).ceil() as f32;
            over_photo.then_some(below).into_iter().chain([words])
        };
        let photos = pieces.iter().map(|&(photo, piece)| {
            let (width, height) = (piece.width * view.scale, piece.height * view.scale);
            let mut area = [
                view.x + piece.x * view.scale - width / 2.0,
                view.y + piece.y * view.scale - height / 2.0,
                width,
                height,
            ];
            let (frame, foot) = (piece.frame * view.scale, piece.foot * view.scale);
            let radius = piece.round * view.scale;
            if piece.turn == 0.0 && frame == 0.0 {
                area = whole(area);
            }
            let turn = piece.turn.sin_cos();
            let turn = [turn.0 as f32, turn.1 as f32];
            let round = |inset: f64| {
                let [_, _, width, height] = area;
                radius.min(width.min(height) / 2.0 - inset).max(0.0) as f32
            };
            let first = count(&all);
            if piece.shadow > 0.0 {
                let soft = (piece.shadow * view.scale) as f32;
                let mut shadow = sheet(area, light([0; 3], SHADOW.into()));
                shadow.middle[1] += soft * 0.4;
                let round = round(0.0);
                all.push(Sheet {
                    turn,
                    round,
                    soft,
                    ..shadow
                });
            }
            if frame > 0.0 {
                let white = sheet(area, light(WHITE, 1.0));
                all.push(Sheet {
                    turn,
                    round: round(0.0),
                    ..white
                });
            }
            if let (Some(row), Some([x, y, _, tall])) = (self.captions.get(&photo), piece.caption())
            {
                let (ink, over_photo) = match foot > 0.0 {
                    true => (PEN, false),
                    false => (ink, design.backdrop),
                };
                // They grow with a photo that's on its way.
                let by = tall * view.scale / row.height as f64;
                let is_right = (by - 1.0).abs() * (row.height as f64) < 2.0;
                let by = if is_right { 1.0 } else { by };
                let at = [view.x + x * view.scale, view.y + y * view.scale, by];
                for words in write(row, at, ink, over_photo, 1.0) {
                    all.push(Sheet { turn, ..words });
                }
            }
            let around = first..count(&all);
            let inside = match frame > 0.0 {
                true => {
                    let [x, y, width, height] = piece.inside().map(|v| v * view.scale);
                    let (width, height) = (width.max(1.0), height.max(1.0));
                    let (x, y) = (view.x + x - width / 2.0, view.y + y - height / 2.0);
                    [x, y, width, height]
                }
                false => area,
            };
            let round = round(frame);
            let empty = sheet(inside, light(EMPTY, 0.25));
            all.push(Sheet {
                turn,
                round,
                ..empty
            });
            let Part {
                x,
                y,
                width,
                height,
            } = piece.part;
            Laid {
                photo,
                around: around.clone(),
                empty: around.end..count(&all),
                place: Place {
                    seen: [x, y, width, height].map(|v| v as f32),
                    turn: piece.turn as f32,
                    round,
                    ..Place::new(inside.map(|v| v as f32), view.target)
                },
                part: piece.part,
            }
        });
        let photos: Vec<Laid> = photos.collect();
        let first = count(&all);
        if let Some(row) = &self.title {
            let [x, y, ..] = design.title_place().map(|v| v * view.scale);
            let at = [view.x + x, view.y + y, 1.0];
            all.extend(write(row, at, ink, design.backdrop, view.there));
        }
        let title = first..count(&all);
        if let Some(color) = view.on {
            let [left, top, width, height] = page;
            let (right, bottom) = (left + width, top + height);
            let (wide, tall) = (view.target.0 as f64, view.target.1 as f64);
            for area in [
                [0.0, 0.0, wide, top],
                [0.0, bottom, wide, tall - bottom],
                [0.0, top, left, height],
                [right, top, wide - right, height],
            ] {
                all.push(sheet(area, light(color, HIDDEN * view.there)));
            }
        }
        let outside = title.end..count(&all);

        let gpu = &developer.gpu;
        if (all.len() * size_of::<Sheet>()) as u64 > self.sheets.size() {
            self.sheets = sheets(developer, all.len().next_power_of_two());
            self.bind = None;
        }
        gpu.queue
            .write_buffer(&self.sheets, 0, bytemuck::cast_slice(&all));
        self.bind.get_or_insert_with(|| {
            let words = self.words.create_view(&Default::default());
            gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("paper"),
                layout: &self.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.sheets.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&words),
                    },
                ],
            })
        });
        Spread {
            page: below,
            photos,
            title,
            outside,
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass, some: &Range<u32>) {
        if !some.is_empty() {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.draw(0..4, some.clone());
        }
    }

    pub fn draw_page(&self, pass: &mut wgpu::RenderPass, spread: &Spread) {
        self.draw(pass, &spread.page);
    }

    /// What's below a photo, or stands for one that isn't there yet.
    pub fn draw_around(&self, pass: &mut wgpu::RenderPass, laid: &Laid, is_there: bool) {
        self.draw(pass, &laid.around);
        if !is_there {
            self.draw(pass, &laid.empty);
        }
    }

    /// Covers what's beyond the edge of the page.
    pub fn draw_outside(&self, pass: &mut wgpu::RenderPass, spread: &Spread) {
        self.draw(pass, &spread.outside);
    }

    pub fn draw_title(&self, pass: &mut wgpu::RenderPass, spread: &Spread) {
        self.draw(pass, &spread.title);
    }
}

/// With its edges between pixels.
fn whole([x, y, width, height]: [f64; 4]) -> [f64; 4] {
    let (left, top) = (x.round(), y.round());
    let (right, bottom) = ((x + width).round(), (y + height).round());
    [left, top, (right - left).max(1.0), (bottom - top).max(1.0)]
}

fn sheets(developer: &Developer, count: usize) -> wgpu::Buffer {
    let device = &developer.gpu.device;
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("sheets"),
        size: (count * size_of::<Sheet>()) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn words(developer: &Developer, width: u32, height: u32) -> wgpu::Texture {
    let none = wgpu::TextureUsages::empty();
    let format = wgpu::TextureFormat::R8Unorm;
    developer.texture("words", (width, height), 1, format, none)
}

impl Developer {
    /// Makes one picture of several photos, and waits for it. They're opened one
    /// after another, each about as large as it's needed: `open` is told which one,
    /// and how long its longest side should be. Only for `Rgba8UnormSrgb`.
    pub fn collage(
        &self,
        design: &Design,
        pieces: &[(usize, Piece)],
        longest: u32,
        (title, captions): (Option<&Words>, &[(usize, Words)]),
        mut open: impl FnMut(usize, u32) -> Result<(Original, Edit)>,
    ) -> Result<Pixels> {
        let page = design.page();
        let side = |part: f64| ((part * longest as f64).round() as u32).max(1);
        let size = (side(page.0), side(page.1));
        let texture = self.target(size)?;
        let target = texture.create_view(&Default::default());
        let mut paper = Paper::new(self);
        paper.write(self, title, captions);
        let view = View {
            x: 0.0,
            y: 0.0,
            scale: longest as f64,
            target: size,
            there: 1.0,
            on: None,
        };
        let spread = paper.lay(self, design, pieces, &view);
        let draw = |load: wgpu::LoadOp<wgpu::Color>,
                    draw: &mut dyn FnMut(&mut wgpu::RenderPass)| {
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("collage"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                draw(&mut pass);
            }
            self.gpu.queue.submit([encoder.finish()])
        };
        draw(wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut |pass| {
            paper.draw_page(pass, &spread)
        });
        for laid in &spread.photos {
            let place = &laid.place;
            let whole =
                (place.width as f64 / laid.part.width).max(place.height as f64 / laid.part.height);
            // A little more keeps it sharp.
            let (original, edit) = open(laid.photo, (whole * 1.5).ceil() as u32)?;
            let mut print = self.print(&original);
            let drawn = draw(wgpu::LoadOp::Load, &mut |pass| {
                paper.draw_around(pass, laid, true);
                self.draw(pass, &mut print, &edit, *place);
            });
            // Or many large photos would be in memory together.
            self.gpu.device.poll(wgpu::PollType::Wait {
                submission_index: drawn,
                timeout: None,
            })?;
        }
        draw(wgpu::LoadOp::Load, &mut |pass| {
            paper.draw_title(pass, &spread)
        });
        debug_assert_eq!(self.format, FORMAT);
        self.read(&texture)
    }
}
