//! Pictures of videos the way decoders hand them out everywhere but on a Mac: how bright it
//! is in one plane, and the colors in another one, at half the size. What becomes of their
//! colors is what macOS makes of them, so that a video looks the same everywhere.

use super::{Gpu, SURFACE};
use crate::{
    Pixels,
    color::{self, Matrix, apply, encode},
};
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use rayon::prelude::*;
use std::sync::Mutex;

/// A picture of a video in memory.
pub struct Surface {
    /// Both planes, one after the other.
    pub bytes: Vec<u8>,
    /// How many bytes there are from one line to the next.
    pub row: usize,
    /// How large it's stored, which can be more than what's to be seen.
    pub stored: (u32, u32),
    /// Left, top, width and height of what's to be seen.
    pub seen: [u32; 4],
    /// Two bytes for each number instead of one, with what matters in the upper bits.
    pub deep: bool,
    /// How often it has to be turned to the right by a quarter to be upright.
    pub turns: u8,
    pub colors: Colors,
}

/// What the numbers of a video mean, in the way of ITU-T H.273, which is how files say it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    pub primaries: u8,
    pub curve: u8,
    pub matrix: u8,
    /// Black is 0, and not 16.
    pub full: bool,
}

/// What those are that don't say anything else.
impl Default for Colors {
    fn default() -> Self {
        Self {
            primaries: 1,
            curve: 1,
            matrix: 1,
            full: false,
        }
    }
}

const P3_TO_709: Matrix = [
    [1.224_940_2, -0.224_940_2, 0.0],
    [-0.042_056_9, 1.042_056_9, 0.0],
    [-0.019_637_6, -0.078_636_1, 1.098_273_7],
];
const FROM_709: Matrix = [
    [0.822_462, 0.177_538, 0.0],
    [0.033_194_2, 0.966_805_8, 0.0],
    [0.017_082_6, 0.072_397_4, 0.910_519_9],
];
const FROM_2020: Matrix = [
    [1.343_578_3, -0.282_179_7, -0.061_398_6],
    [-0.065_297_5, 1.075_787_9, -0.010_490_5],
    [0.002_821_8, -0.019_598_5, 1.016_776_7],
];
const P3_ITSELF: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// How numbers become light. The shader has the same.
mod curves {
    /// That of photos.
    pub const PHOTO: u32 = 0;
    /// Cameras say they have another one, but that's for a dark room.
    pub const VIDEO: u32 = 1;
    /// With light that's brighter than white: that of most phones, and that of films.
    pub const HLG: u32 = 2;
    pub const PQ: u32 = 3;
}

/// Everything that has to be known for one picture.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Settings {
    /// From a place in the picture that it becomes, 0 to 1, to one in what's stored.
    across: [f32; 4],
    down: [f32; 4],
    /// The same for how bright it is, and two colors: what becomes of them in red, green and
    /// blue.
    numbers: [[f32; 4]; 3],
    /// From their light to that of Display P3.
    light: [[f32; 4]; 3],
    /// How much each of them adds to how bright it is.
    weights: [f32; 3],
    curve: u32,
    /// The first and last place that belongs to it, in both planes.
    edges: [[f32; 4]; 2],
    /// Half of what one pixel covers.
    reach: [f32; 2],
    deep: u32,
    _rest: u32,
}

impl Settings {
    fn new(surface: &Surface, to: (u32, u32)) -> Result<Self> {
        let (width, height) = surface.stored;
        let [left, top, seen_width, seen_height] = surface.seen;
        let (size, lines) = (if surface.deep { 2 } else { 1 }, height as usize);
        ensure!(
            width > 0
                && height > 0
                && seen_width > 0
                && seen_height > 0
                && left + seen_width <= width
                && top + seen_height <= height
                && to.0 > 0
                && to.1 > 0
                && surface.row >= width.next_multiple_of(2) as usize * size
                && surface.bytes.len() >= surface.row * (lines + lines.div_ceil(2)),
            "a picture of the video is damaged"
        );
        let along = |from: u32, much: u32, all: u32| {
            let all = all as f32;
            (from as f32 / all, much as f32 / all)
        };
        let (x, w) = along(left, seen_width, width);
        let (y, h) = along(top, seen_height, height);
        // Where the picture's own right and down are, once it's upright.
        let (across, down) = match surface.turns % 4 {
            0 => ([w, 0.0, x], [0.0, h, y]),
            1 => ([0.0, w, x], [-h, 0.0, y + h]),
            2 => ([-w, 0.0, x + w], [0.0, -h, y + h]),
            _ => ([0.0, -w, x + w], [h, 0.0, y]),
        };
        let edges = [width, width.div_ceil(2)].map(|plane| {
            let lines = if plane == width {
                height
            } else {
                height.div_ceil(2)
            };
            let half = [0.5 / plane as f32, 0.5 / lines as f32];
            [x + half[0], y + half[1], x + w - half[0], y + h - half[1]]
        });
        let colors = surface.colors;
        let (light, curve) = (colors.light(), colors.shape());
        let wide = |row: [f32; 3]| [row[0], row[1], row[2], 0.0];
        Ok(Self {
            across: wide(across),
            down: wide(down),
            numbers: colors.numbers(surface.deep),
            light: light.map(wide),
            weights: if light == FROM_2020 {
                [0.2627, 0.678, 0.0593]
            } else {
                [0.2126, 0.7152, 0.0722]
            },
            curve,
            edges,
            reach: [0.25 / to.0 as f32, 0.25 / to.1 as f32],
            deep: surface.deep.into(),
            _rest: 0,
        })
    }

    /// Where something in the picture is stored.
    fn place(&self, x: f32, y: f32) -> [f32; 2] {
        [self.across, self.down].map(|to| to[0] * x + to[1] * y + to[2])
    }

    /// What numbers look like, in light of Display P3.
    fn color(&self, numbers: [f32; 3]) -> [f32; 3] {
        let [y, u, v] = numbers;
        let seen = self
            .numbers
            .map(|row| (row[0] * y + row[1] * u + row[2] * v + row[3]).clamp(0.0, 1.0));
        let light = self.bright(seen);
        let light = self
            .light
            .map(|row| row[0] * light[0] + row[1] * light[1] + row[2] * light[2]);
        light.map(|light| light.clamp(0.0, 1.0))
    }

    fn bright(&self, c: [f32; 3]) -> [f32; 3] {
        let sum = |c: [f32; 3]| c.iter().zip(self.weights).map(|(c, w)| c * w).sum::<f32>();
        match self.curve {
            curves::PHOTO => c.map(color::decode),
            curves::VIDEO => c.map(|c| c.powf(1.961)),
            curves::HLG => {
                let light = c.map(|c| match c <= 0.5 {
                    true => c * c / 3.0,
                    false => (((c - 0.559_910_7) / 0.178_832_8).exp() + 0.284_668_9) / 12.0,
                });
                let much = sum(light).max(1e-6).powf(-0.15);
                light.map(|light| light * much)
            }
            _ => {
                let light = c.map(|c| {
                    let c = c.powf(1.0 / 78.843_75);
                    let light = (c - 0.835_937_5).max(0.0) / (18.851_562 - 18.6875 * c);
                    light.powf(1.0 / 0.159_301_76) * (10_000.0 / 202.0)
                });
                let all = sum(light).max(1e-6);
                // What's brighter than white gets closer to it, but never there.
                let fits = match all <= 0.5 {
                    true => all,
                    false => 1.0 - 0.5 * (-(all - 0.5) / 0.57).exp(),
                };
                light.map(|light| light * fits / all)
            }
        }
    }
}

impl Colors {
    /// What becomes of how bright it is and of two colors, all from 0 to 1, in red, green and
    /// blue.
    fn numbers(self, deep: bool) -> [[f32; 4]; 3] {
        let (red, blue) = match self.matrix {
            5 | 6 => (0.299, 0.114),
            9 | 10 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        };
        let green = 1.0 - red - blue;
        // 10 bits, which are in the upper ones of 16.
        let most = if deep { 65_535.0 / 64.0 } else { 255.0 };
        let more = if deep { 4.0 } else { 1.0 };
        let (black, bright, colorful) = match self.full {
            true if deep => (0.0, 1023.0, 1023.0),
            true => (0.0, 255.0, 255.0),
            false => (16.0 * more, 219.0 * more, 224.0 * more),
        };
        let (bright, colorful, middle) = (most / bright, most / colorful, 128.0 * more / most);
        let from = [
            [0.0, 2.0 * (1.0 - red)],
            [
                -2.0 * (1.0 - blue) * blue / green,
                -2.0 * (1.0 - red) * red / green,
            ],
            [2.0 * (1.0 - blue), 0.0],
        ];
        from.map(|[u, v]| {
            let (u, v) = (u * colorful, v * colorful);
            [bright, u, v, -bright * black / most - (u + v) * middle]
        })
    }

    fn light(self) -> Matrix {
        match self.primaries {
            9 => FROM_2020,
            11 | 12 => P3_ITSELF,
            _ => FROM_709,
        }
    }

    fn shape(self) -> u32 {
        match self.curve {
            13 => curves::PHOTO,
            16 => curves::PQ,
            18 => curves::HLG,
            _ => curves::VIDEO,
        }
    }
}

impl Surface {
    /// The same as what's drawn of it, without the graphics card.
    pub fn pixels(&self, size: (u32, u32)) -> Result<Pixels> {
        let settings = Settings::new(self, size)?;
        let (width, height) = (size.0 as usize, size.1 as usize);
        let bytes = if self.deep { 2 } else { 1 };
        let colors_from = self.row * self.stored.1 as usize;
        let number = |at: usize| match self.deep {
            true => u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]) as f32 / 65_535.0,
            false => self.bytes[at] as f32 / 255.0,
        };
        let (wide, high) = (self.stored.0 as f32, self.stored.1 as f32);
        // How many of what's stored one pixel covers.
        let [a, b] = [settings.across, settings.down].map(|to| {
            let much = (to[0] / width as f32).abs() + (to[1] / height as f32).abs();
            much * if to == settings.across { wide } else { high }
        });
        let steps = |much: f32| (much.round() as usize).clamp(1, 64);
        let (columns, lines) = match self.turns % 2 {
            0 => (steps(a), steps(b)),
            _ => (steps(b), steps(a)),
        };
        let all = (columns * lines) as f32;
        let mix = |place: [f32; 2]| {
            let (x, y) = (place[0] * wide, place[1] * high);
            let limit = |at: f32, all: u32| (at.max(0.0) as usize).min(all as usize - 1);
            let (x, y) = (limit(x, self.stored.0), limit(y, self.stored.1));
            let bright = number(y * self.row + x * bytes);
            let at = colors_from + y / 2 * self.row + x / 2 * 2 * bytes;
            [bright, number(at), number(at + bytes)]
        };
        let mut rgba = vec![255; width * height * 4];
        let rows = rgba.par_chunks_mut(width * 4).enumerate();
        rows.for_each(|(y, row)| {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let mut sum = [0.0; 3];
                for step in 0..columns * lines {
                    let (right, down) = (step % columns, step / columns);
                    let at = |at: usize, step: usize, steps: usize, all: usize| {
                        (at as f32 + (step as f32 + 0.5) / steps as f32) / all as f32
                    };
                    let place =
                        settings.place(at(x, right, columns, width), at(y, down, lines, height));
                    let more = mix(place);
                    sum = std::array::from_fn(|i| sum[i] + more[i]);
                }
                let light = settings.color(sum.map(|sum| sum / all));
                for (to, light) in pixel.iter_mut().zip(light) {
                    *to = (encode(light) * 255.0).round() as u8;
                }
            }
        });
        Ok(Pixels {
            width: size.0,
            height: size.1,
            rgba,
        })
    }
}

/// From what photos have to what every screen can show: numbers of Display P3 to those of
/// sRGB, for writing videos.
pub fn for_everyone(c: [f32; 3]) -> [f32; 3] {
    apply(&P3_TO_709, c).map(|c| c.clamp(0.0, 1.0))
}

/// Has the graphics card draw pictures of a video.
pub(crate) struct Beamer {
    pipeline: wgpu::RenderPipeline,
    settings: wgpu::Buffer,
    sampler: wgpu::Sampler,
    /// Where the last one was, as the next one most likely has the same size.
    planes: Mutex<Option<Planes>>,
}

struct Planes {
    stored: (u32, u32),
    deep: bool,
    textures: [wgpu::Texture; 2],
    bind: wgpu::BindGroup,
}

impl Beamer {
    pub(crate) fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("other.wgsl"));
        Self {
            pipeline: crate::develop::covering(device, "beamer", &shader, SURFACE),
            settings: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("beamer"),
                size: size_of::<Settings>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            planes: Mutex::default(),
        }
    }

    fn planes(&self, gpu: &Gpu, surface: &Surface) -> Planes {
        use wgpu::TextureFormat::{R8Unorm, Rg8Unorm, Rgba8Unorm};
        let (width, height) = surface.stored;
        // Each half of a larger number has its own place. Between two of them, both change
        // by the same share, so what comes out is right.
        let formats = match surface.deep {
            true => [Rg8Unorm, Rgba8Unorm],
            false => [R8Unorm, Rg8Unorm],
        };
        let sizes = [(width, height), (width.div_ceil(2), height.div_ceil(2))];
        let textures = [0, 1].map(|plane| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("plane"),
                size: wgpu::Extent3d {
                    width: sizes[plane].0,
                    height: sizes[plane].1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: formats[plane],
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        let views = textures
            .each_ref()
            .map(|plane| plane.create_view(&Default::default()));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("beamer"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[
                entry(0, self.settings.as_entire_binding()),
                entry(1, wgpu::BindingResource::TextureView(&views[0])),
                entry(2, wgpu::BindingResource::TextureView(&views[1])),
                entry(3, wgpu::BindingResource::Sampler(&self.sampler)),
            ],
        });
        Planes {
            stored: surface.stored,
            deep: surface.deep,
            textures,
            bind,
        }
    }

    /// Draws one, as large as what it goes to.
    pub(crate) fn show(
        &self,
        gpu: &Gpu,
        encoder: &mut wgpu::CommandEncoder,
        surface: Surface,
        to: &wgpu::Texture,
    ) -> Result<()> {
        let settings = Settings::new(&surface, (to.width(), to.height()))?;
        let mut planes = self.planes.lock().unwrap();
        let fit = |planes: &Planes| (planes.stored, planes.deep) == (surface.stored, surface.deep);
        if !planes.as_ref().is_some_and(fit) {
            *planes = Some(self.planes(gpu, &surface));
        }
        let planes = planes.as_ref().expect("it was just made");
        gpu.queue
            .write_buffer(&self.settings, 0, bytemuck::bytes_of(&settings));
        let mut from = 0;
        for plane in &planes.textures {
            let next = from + surface.row * plane.height() as usize;
            gpu.queue.write_texture(
                plane.as_image_copy(),
                &surface.bytes[from..next],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(surface.row as u32),
                    rows_per_image: None,
                },
                plane.size(),
            );
            from = next;
        }
        let view = to.create_view(&wgpu::TextureViewDescriptor {
            mip_level_count: Some(1),
            ..Default::default()
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("beamer"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &planes.bind, &[]);
        pass.draw(0..4, 0..1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{super::SHARED, *};

    /// A picture as a decoder would hand it out. `paint` says what's red, green and blue at
    /// each place of what's to be seen, from 0 to 1, in the video's own way.
    fn surface(
        (width, height): (u32, u32),
        deep: bool,
        colors: Colors,
        paint: impl Fn(u32, u32) -> [f32; 3],
    ) -> Surface {
        // There's more in memory than what's to be seen.
        let (left, top, stored) = (4, 2, (width + 12, height + 8));
        let (red, blue) = match colors.matrix {
            9 => (0.2627, 0.0593),
            6 => (0.299, 0.114),
            _ => (0.2126, 0.0722),
        };
        let size = if deep { 2 } else { 1 };
        let row = stored.0 as usize * size + 32;
        let mut bytes = vec![0x55; row * (stored.1 + stored.1 / 2) as usize];
        let mut write = |at: usize, value: f32| match deep {
            true => {
                let value = ((value * 4.0).round() as u16) << 6;
                bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
            }
            false => bytes[at] = value.round() as u8,
        };
        for y in 0..height {
            for x in 0..width {
                let [r, g, b] = paint(x, y);
                let bright = red * r + (1.0 - red - blue) * g + blue * b;
                let u = (b - bright) / (2.0 * (1.0 - blue));
                let v = (r - bright) / (2.0 * (1.0 - red));
                let (at, line) = ((x + left) as usize, (y + top) as usize);
                let most = if colors.full { 255.0 } else { 219.0 };
                let black = if colors.full { 0.0 } else { 16.0 };
                let colorful = if colors.full { 255.0 } else { 224.0 };
                write(line * row + at * size, black + most * bright);
                if x % 2 == 0 && y % 2 == 0 {
                    let at = (stored.1 as usize + line / 2) * row + at * size;
                    write(at, 128.0 + colorful * u);
                    write(at + size, 128.0 + colorful * v);
                }
            }
        }
        Surface {
            bytes,
            row,
            stored,
            seen: [left, top, width, height],
            deep,
            turns: 0,
            colors,
        }
    }

    /// What the graphics card makes of one.
    fn drawn(gpu: &Gpu, surface: Surface, (width, height): (u32, u32)) -> Pixels {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let to = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SURFACE,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let row = (width * 4).next_multiple_of(256);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * height).into(),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let beamer = Beamer::new(gpu);
        beamer.show(gpu, &mut encoder, surface, &to).unwrap();
        encoder.copy_texture_to_buffer(
            to.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            size,
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let wait = wgpu::PollType::wait_indefinitely();
        gpu.device.poll(wait).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap();
        let lines = bytes.chunks(row as usize);
        let pixels = lines.flat_map(|line| line[..width as usize * 4].as_chunks().0);
        let rgba = pixels.flat_map(|&[b, g, r, _]| [r, g, b, 255]).collect();
        Pixels {
            width,
            height,
            rgba,
        }
    }

    fn colors(primaries: u8, curve: u8, matrix: u8) -> Colors {
        Colors {
            primaries,
            curve,
            matrix,
            full: false,
        }
    }

    #[test]
    fn a_video_has_the_colors_that_macos_gives_it() {
        // Measured with AVFoundation: what's in the video in thousandths, and what it is in
        // Display P3.
        let all = [
            (colors(1, 1, 1), [513, 513, 513], [142, 142, 142], 2),
            (colors(1, 1, 1), [795, 795, 795], [209, 209, 209], 2),
            (colors(12, 1, 1), [256, 256, 256], [75, 75, 75], 2),
            (colors(9, 18, 9), [256, 256, 256], [56, 56, 56], 2),
            (colors(9, 18, 9), [744, 744, 744], [153, 153, 153], 2),
            (colors(9, 18, 9), [1000, 1000, 1000], [255, 255, 255], 1),
            (colors(9, 18, 9), [744, 595, 521], [167, 108, 95], 6),
            (colors(9, 16, 9), [308, 308, 308], [66, 66, 66], 2),
            (colors(9, 16, 9), [513, 513, 513], [189, 189, 189], 3),
            (colors(9, 16, 9), [615, 615, 615], [242, 242, 242], 3),
            (colors(9, 16, 9), [1000, 1000, 1000], [255, 255, 255], 1),
        ];
        for (colors, [r, g, b], want, off) in all {
            let paint = |_, _| [r, g, b].map(|c| c as f32 / 1000.0);
            for deep in [false, true] {
                let surface = surface((16, 16), deep, colors, paint);
                let seen = surface.pixels((4, 4)).unwrap().at(2, 2);
                // Half of the numbers are too few for those of HDR.
                let off = if deep { off } else { off + 3 };
                for (got, want) in seen.into_iter().zip(want) {
                    assert!(got.abs_diff(want) <= off, "{colors:?} {r}: {seen:?}");
                }
            }
        }
    }

    #[test]
    fn the_graphics_card_draws_what_it_would_be_without_one() {
        let gpu = &*SHARED;
        // Every corner has another color, and it gets brighter to the right.
        let paint = |x: u32, y: u32| {
            let more = x as f32 / 400.0;
            match (x < 40, y < 24) {
                (true, true) => [0.8, 0.2 + more, 0.2],
                (false, true) => [0.2, 0.6 + more, 0.2],
                (true, false) => [0.2, 0.2 + more, 0.8],
                (false, false) => [0.5 + more, 0.5 + more, 0.5 + more],
            }
        };
        let mut full = colors(1, 13, 6);
        full.full = true;
        for colors in [colors(1, 1, 1), full, colors(9, 18, 9), colors(9, 16, 9)] {
            for deep in [false, true] {
                for turns in 0..4 {
                    let surface = || Surface {
                        turns,
                        ..surface((80, 48), deep, colors, paint)
                    };
                    let upright = [(80, 48), (48, 80)][turns as usize % 2];
                    for part in [1, 2] {
                        let size = (upright.0 / part, upright.1 / part);
                        let without = surface().pixels(size).unwrap();
                        let with = drawn(gpu, surface(), size);
                        // Away from where two of them meet.
                        for (x, y) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                            let (x, y) = (x * size.0 / 4, y * size.1 / 4);
                            let (one, two) = (without.at(x, y), with.at(x, y));
                            let far = one.iter().zip(two).any(|(a, b)| a.abs_diff(b) > 3);
                            assert!(!far, "{colors:?} {turns} {x} {y}: {one:?} {two:?}");
                        }
                    }
                }
            }
        }
        // Turned to the right, what was at the bottom left is at the top left.
        let turned = Surface {
            turns: 1,
            ..surface((80, 48), false, Colors::default(), paint)
        };
        let [r, _, b] = drawn(gpu, turned, (48, 80)).at(5, 5);
        assert!(b > 150 && r < 90, "{r} {b}");
    }

    #[test]
    fn what_everybody_can_see_is_less_than_what_is_there() {
        // The green of sRGB, as it's called in Display P3.
        let green = [117, 251, 76].map(|c| color::decode(c as f32 / 255.0));
        let seen = for_everyone(green).map(|c| (encode(c) * 255.0).round() as i32);
        for (got, want) in seen.into_iter().zip([0, 255, 0]) {
            assert!((got - want).abs() <= 3, "{seen:?}");
        }
    }

    #[test]
    fn what_is_damaged_isnt_drawn() {
        let mut short = surface((16, 16), false, Colors::default(), |_, _| [0.5; 3]);
        short.bytes.truncate(300);
        assert!(short.pixels((4, 4)).is_err());
    }
}
