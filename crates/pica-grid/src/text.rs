//! Words in the grid: headings, captions, how many photos a stack has, how long videos
//! are, and what's remarkable about a photo.
//!
//! They're drawn with the photos and not by the UI, whose frames can be shown a
//! moment earlier or later. While scrolling, that would make them wobble.

use crate::layout::Area;
use bytemuck::{Pod, Zeroable};
use objc2_core_foundation::{
    CFAttributedString, CFDictionary, CFRetained, CFString, CFType, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext};
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTLine, CTLineTruncationType, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName,
};
use pica_edit::{Gpu, paper::Words};
use std::{collections::HashMap, ops::Range};

/// Edge of the texture that holds words, in texels.
const ATLAS: u32 = 2048;
/// Making some takes about 0.03 ms, so a screen full of new ones is spread out.
const MOST_PER_FRAME: u32 = 40;
/// Room around letters that reach beyond their line.
const PAD: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Title,
    Detail,
    /// A number, next to a picture of a stack.
    Count,
    /// How long a video is, next to what's on the button that plays it.
    Length,
    /// A word or two about a photo.
    Remark,
}

/// How long a video is.
pub fn length(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match hours {
        0 => format!("{minutes}:{seconds:02}"),
        _ => format!("{hours}:{minutes:02}:{seconds:02}"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    kind: Kind,
    words: String,
    /// The most room there is, in pixels.
    room: u32,
}

/// Where some words are in the atlas.
#[derive(Clone, Copy, Debug)]
pub struct Label {
    shelf: usize,
    x: u32,
    pub width: u32,
    height: u32,
    /// From the top to the line that letters stand on.
    above: f32,
}

/// The atlas is divided into rows. One that isn't on screen any more is reused
/// as a whole.
#[derive(Default)]
struct Shelf {
    filled: u32,
    used: u64,
    keys: Vec<Key>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Quad {
    area: [f32; 4],
    source: [f32; 4],
    color: [f32; 4],
    radius: [f32; 4],
}

/// Linear, in the color space of the screen.
pub type Color = [f32; 4];
pub const TITLE: Color = [0.88, 0.88, 0.88, 1.0];
/// #888888, but a little lighter because it's thin.
pub const DETAIL: Color = [0.30, 0.30, 0.30, 1.0];

pub struct Text {
    gpu: Gpu,
    pipeline: wgpu::RenderPipeline,
    atlas: wgpu::Texture,
    viewport: wgpu::Buffer,
    quads: wgpu::Buffer,
    fonts: Fonts,
    labels: HashMap<Key, Label>,
    shelves: Vec<Shelf>,
    frame: u64,
    made: u32,
    waiting: Vec<Quad>,
}

struct Fonts {
    scale: f64,
    title: CFRetained<CTFont>,
    detail: CFRetained<CTFont>,
    count: CFRetained<CTFont>,
}

impl Fonts {
    fn new(scale: f64) -> Self {
        let font = |kind, points: f64| {
            // SAFETY: neither a language nor anything else is passed.
            let font = unsafe { CTFont::new_ui_font_for_language(kind, points * scale, None) };
            font.expect("macOS has these fonts")
        };
        Self {
            scale,
            title: font(CTFontUIFontType::EmphasizedSystem, 14.0),
            detail: font(CTFontUIFontType::System, 12.0),
            count: font(CTFontUIFontType::EmphasizedSystem, 11.0),
        }
    }

    fn of(&self, kind: Kind) -> &CTFont {
        match kind {
            Kind::Title => &self.title,
            Kind::Detail => &self.detail,
            Kind::Count | Kind::Length | Kind::Remark => &self.count,
        }
    }
}

/// How bright each pixel is, row by row from the top.
struct Bitmap {
    width: u32,
    height: u32,
    above: f32,
    pixels: Vec<u8>,
}

fn line(words: &str, font: &CTFont) -> Option<CFRetained<CTLine>> {
    // SAFETY: the attributes have the types they're documented to have.
    unsafe {
        let yes = objc2_core_foundation::CFBoolean::new(true);
        let keys = [
            kCTFontAttributeName,
            kCTForegroundColorFromContextAttributeName,
        ];
        let values: [&CFType; 2] = [font.as_ref(), yes.as_ref()];
        let attributes = CFDictionary::from_slices(&keys, &values);
        let words = CFString::from_str(words);
        let words = CFAttributedString::new(None, Some(&words), Some(attributes.as_opaque()))?;
        Some(CTLine::with_attributed_string(&words))
    }
}

/// How wide a line is, and how far it reaches above and below where letters stand.
fn measure(line: &CTLine) -> (f64, f64, f64) {
    let (mut above, mut below) = (0.0, 0.0);
    // SAFETY: the pointers are to variables that outlive the call. Null means that
    // the space between lines isn't wanted.
    let width = unsafe { line.typographic_bounds(&mut above, &mut below, std::ptr::null_mut()) };
    (width, above, below)
}

/// The title of a poster, as large as it can be in an area. Everything that belongs
/// to its line is within that, and there's no room around it.
pub fn letters(title: &str, (width, height): (f64, f64)) -> Option<Words> {
    let of_size = |size: f64| {
        let name = CFString::from_str("AvenirNext-DemiBold");
        // SAFETY: null means that it isn't transformed.
        let font = unsafe { CTFont::with_name(&name, size, std::ptr::null()) };
        line(title, &font)
    };
    let sample = of_size(100.0)?;
    let (wide, above, below) = measure(&sample);
    let size = 100.0 * (height / (above + below)).min(width / wide.max(1.0));
    let words = of_size(size)?;
    let (wide, above, below) = measure(&words);
    let size = (
        (wide.ceil() as u32).max(1),
        ((above + below).ceil() as u32).max(1),
    );
    let pixels = bitmap(size, |context| {
        CGContext::set_text_position(Some(context), 0.0, below);
        // SAFETY: both are valid.
        unsafe { words.draw(context) };
    })?;
    Some(Words {
        width: size.0,
        height: size.1,
        pixels,
    })
}

/// Words below a photo, which are as tall as there's room. What doesn't fit is left
/// out.
pub fn caption(words: &str, (width, height): (f64, f64)) -> Option<Words> {
    if words.is_empty() || height < 1.0 || width < 1.0 {
        return None;
    }
    let of_size = |size: f64| {
        let name = CFString::from_str("AvenirNext-Medium");
        // SAFETY: null means that it isn't transformed.
        unsafe { CTFont::with_name(&name, size, std::ptr::null()) }
    };
    let (_, above, below) = measure(&*line(words, &of_size(100.0))?);
    let font = of_size(100.0 * height / (above + below));
    let whole = line(words, &font)?;
    let words = shortened(whole, &font, width)?;
    let (wide, _, below) = measure(&words);
    let size = (
        (wide.ceil() as u32).clamp(1, width.ceil() as u32),
        (height.ceil() as u32).max(1),
    );
    let pixels = bitmap(size, |context| {
        CGContext::set_text_position(Some(context), 0.0, below);
        // SAFETY: both are valid.
        unsafe { words.draw(context) };
    })?;
    Some(Words {
        width: size.0,
        height: size.1,
        pixels,
    })
}

/// A line with dots instead of what's too much for some room.
fn shortened(words: CFRetained<CTLine>, font: &CTFont, room: f64) -> Option<CFRetained<CTLine>> {
    if measure(&words).0 <= room {
        return Some(words);
    }
    let dots = line("…", font)?;
    // SAFETY: both are lines of text.
    unsafe { words.truncated_line(room, CTLineTruncationType::End, Some(&dots)) }
}

/// Draws in white. What comes back is how bright each pixel is.
fn bitmap((width, height): (u32, u32), draw: impl FnOnce(&CGContext)) -> Option<Vec<u8>> {
    let mut pixels = vec![0; (width * height) as usize];
    let gray = CGColorSpace::new_device_gray();
    // SAFETY: the memory is as large as described here and outlives the context.
    let context = unsafe {
        let (width, height) = (width as usize, height as usize);
        let memory = pixels.as_mut_ptr().cast();
        CGBitmapContextCreate(memory, width, height, 8, width, gray.as_deref(), 0)
    }?;
    CGContext::set_should_smooth_fonts(Some(&context), false);
    CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
    draw(&context);
    drop(context);
    Some(pixels)
}

fn draw(key: &Key, fonts: &Fonts) -> Option<Bitmap> {
    let font = fonts.of(key.kind);
    let words = line(&key.words, font)?;
    let (_, above, below) = measure(&words);
    let words = shortened(words, font, key.room as f64)?;
    let width = measure(&words).0;
    let icon = match key.kind {
        Kind::Count => 13.0 * fonts.scale,
        Kind::Length => 11.0 * fonts.scale,
        _ => 0.0,
    };
    let (above, below) = (above.ceil() + PAD, below.ceil() + PAD);
    let size = (
        ((width + icon + 2.0 * PAD).ceil() as u32).min(ATLAS),
        (above + below) as u32,
    );
    let pixels = bitmap(size, |context| {
        match key.kind {
            Kind::Count => stack(context, below, fonts.scale),
            Kind::Length => triangle(context, below, fonts.scale),
            _ => {}
        }
        CGContext::set_text_position(Some(context), PAD + icon, below);
        // SAFETY: both are valid.
        unsafe { words.draw(context) };
    })?;
    Some(Bitmap {
        width: size.0,
        height: size.1,
        above: above as f32,
        pixels,
    })
}

/// Draws a square on top of another, standing on a line.
fn stack(context: &CGContext, bottom: f64, scale: f64) {
    let context = Some(context);
    let (size, line) = (6.0 * scale, 1.1 * scale);
    let at = |x: f64, y: f64| CGPoint::new(PAD + line + x * scale, bottom + line / 2.0 + y * scale);
    CGContext::set_gray_stroke_color(context, 1.0, 1.0);
    let front = CGRect::new(at(0.0, 0.0), CGSize::new(size, size));
    CGContext::stroke_rect_with_width(context, front, line);
    CGContext::set_line_width(context, line);
    let edge = [at(2.4, 8.4), at(8.4, 8.4), at(8.4, 2.4)];
    CGContext::move_to_point(context, edge[0].x, edge[0].y);
    for to in &edge[1..] {
        CGContext::add_line_to_point(context, to.x, to.y);
    }
    CGContext::stroke_path(context);
}

/// Draws what's on the button that plays something, standing on a line.
fn triangle(context: &CGContext, bottom: f64, scale: f64) {
    let context = Some(context);
    CGContext::set_gray_fill_color(context, 1.0, 1.0);
    CGContext::move_to_point(context, PAD, bottom);
    for (x, y) in [(0.0, 8.0), (7.0, 4.0)] {
        CGContext::add_line_to_point(context, PAD + x * scale, bottom + y * scale);
    }
    CGContext::fill_path(context);
}

impl Text {
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat, scale: f64) -> Self {
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("text.wgsl"));
        let pipeline = crate::renderer::pipeline(device, "text", &shader, format);
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("text"),
            size: wgpu::Extent3d {
                width: ATLAS,
                height: ATLAS,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let viewport = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("text viewport"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut text = Self {
            quads: quads(gpu, 512),
            gpu: gpu.clone(),
            pipeline,
            atlas,
            viewport,
            fonts: Fonts::new(scale),
            labels: HashMap::new(),
            shelves: Vec::new(),
            frame: 1,
            made: 0,
            waiting: Vec::new(),
        };
        text.set_scale(scale);
        text
    }

    fn shelf_height(scale: f64) -> u32 {
        (22.0 * scale).ceil() as u32
    }

    /// Changes how many pixels there are to a point.
    pub fn set_scale(&mut self, scale: f64) {
        if scale != self.fonts.scale || self.shelves.is_empty() {
            self.fonts = Fonts::new(scale);
            self.labels.clear();
            let count = (ATLAS / Self::shelf_height(scale)).max(1) as usize;
            self.shelves.clear();
            self.shelves.resize_with(count, Shelf::default);
        }
    }

    pub fn begin(&mut self) {
        self.frame += 1;
        self.made = 0;
        self.waiting.clear();
    }

    /// Finds or draws words that get no wider than there's room. None if that
    /// has to wait for another frame.
    pub fn label(&mut self, kind: Kind, words: &str, room: f64) -> Option<Label> {
        let room = room.clamp(1.0, ATLAS as f64 / 2.0) as u32;
        let key = Key {
            kind,
            words: words.into(),
            room,
        };
        if let Some(label) = self.labels.get(&key) {
            self.shelves[label.shelf].used = self.frame;
            return Some(*label);
        }
        if self.made >= MOST_PER_FRAME {
            return None;
        }
        self.made += 1;
        let bitmap = draw(&key, &self.fonts)?;
        let shelf = self.shelf_for(bitmap.width)?;
        let height = Self::shelf_height(self.fonts.scale);
        let label = Label {
            shelf,
            x: self.shelves[shelf].filled,
            width: bitmap.width,
            height: bitmap.height.min(height),
            above: bitmap.above,
        };
        self.gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.atlas,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: label.x,
                    y: shelf as u32 * height,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &bitmap.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bitmap.width),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: label.width,
                height: label.height,
                depth_or_array_layers: 1,
            },
        );
        let place = &mut self.shelves[shelf];
        place.filled += label.width;
        place.used = self.frame;
        place.keys.push(key.clone());
        self.labels.insert(key, label);
        Some(label)
    }

    /// Finds a shelf with room, or clears the one that was used the longest ago.
    fn shelf_for(&mut self, width: u32) -> Option<usize> {
        let fits = |shelf: &Shelf| shelf.used > 0 && shelf.filled + width <= ATLAS;
        if let Some(shelf) = self.shelves.iter().position(fits) {
            return Some(shelf);
        }
        let oldest = (0..self.shelves.len()).min_by_key(|i| self.shelves[*i].used)?;
        if self.shelves[oldest].used + 1 >= self.frame {
            return None;
        }
        for key in std::mem::take(&mut self.shelves[oldest]).keys {
            self.labels.remove(&key);
        }
        Some(oldest)
    }

    /// Shows words with the line they stand on at a height.
    pub fn write(&mut self, label: Label, x: f64, line: f64, color: Color) {
        let shelf = Self::shelf_height(self.fonts.scale);
        let source = [
            label.x as f32,
            (label.shelf as u32 * shelf) as f32,
            label.width as f32,
            label.height as f32,
        ];
        self.waiting.push(Quad {
            area: [
                (x - PAD).round() as f32,
                line.round() as f32 - label.above,
                source[2],
                source[3],
            ],
            source,
            color,
            radius: [0.0; 4],
        });
    }

    /// Shows a color behind words.
    pub fn fill(&mut self, area: Area, radius: f64, color: Color) {
        self.waiting.push(Quad {
            area: [area.x, area.y, area.width, area.height].map(|v| v.round() as f32),
            source: [0.0; 4],
            color,
            radius: [radius as f32; 4],
        });
    }

    /// How much there is to be drawn so far.
    pub fn count(&self) -> u32 {
        self.waiting.len() as u32
    }

    /// Everything since the last frame. Has to be drawn in a pass whose viewport
    /// has this size.
    pub fn finish(&mut self, (width, height): (f64, f64)) -> Option<Drawing> {
        if self.waiting.is_empty() {
            return None;
        }
        let queue = &self.gpu.queue;
        let count = self.waiting.len() as u64;
        if count * size_of::<Quad>() as u64 > self.quads.size() {
            self.quads = quads(&self.gpu, count.next_power_of_two());
        }
        let viewport = [width as f32, height as f32, 0.0, 0.0];
        queue.write_buffer(&self.viewport, 0, bytemuck::bytes_of(&viewport));
        queue.write_buffer(&self.quads, 0, bytemuck::cast_slice(&self.waiting));
        let atlas = self.atlas.create_view(&Default::default());
        let resources = [
            self.viewport.as_entire_binding(),
            self.quads.as_entire_binding(),
            wgpu::BindingResource::TextureView(&atlas),
        ];
        let bind = crate::renderer::bind(&self.gpu.device, "text", &self.pipeline, resources);
        Some(Drawing {
            pipeline: self.pipeline.clone(),
            bind,
            count: count as u32,
        })
    }
}

fn quads(gpu: &Gpu, count: u64) -> wgpu::Buffer {
    gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("text quads"),
        size: count * size_of::<Quad>() as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Words that are ready to be drawn.
pub struct Drawing {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    count: u32,
}

impl Drawing {
    /// Draws all but the first few of it.
    pub fn draw(&self, pass: &mut wgpu::RenderPass, after: u32) {
        self.draw_some(pass, after..self.count);
    }

    pub fn draw_some(&self, pass: &mut wgpu::RenderPass, some: Range<u32>) {
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.draw(0..4, some);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(kind: Kind, words: &str, room: u32) -> Key {
        Key {
            kind,
            words: words.into(),
            room,
        }
    }

    #[test]
    fn words_are_drawn_and_cut_off_when_they_are_too_long() {
        let fonts = Fonts::new(2.0);
        let light = |b: &Bitmap| b.pixels.iter().map(|p| *p as f64 / 255.0).sum::<f64>();
        let short = draw(&key(Kind::Title, "Oslo", 1000), &fonts).unwrap();
        assert!((40..90).contains(&short.width), "{}", short.width);
        assert!((28..44).contains(&short.height), "{}", short.height);
        assert!(light(&short) > 150.0, "{}", light(&short));
        let twice = draw(&key(Kind::Title, "OsloOslo", 1000), &fonts).unwrap();
        assert!((light(&twice) / light(&short) - 2.0).abs() < 0.1);
        let long = "A trip that has a very long name";
        let cut = draw(&key(Kind::Title, long, 200), &fonts).unwrap();
        assert!((150..=206).contains(&cut.width), "{}", cut.width);
        assert!(draw(&key(Kind::Title, long, 1000), &fonts).unwrap().width > 300);
        // Letters from anywhere, and none.
        for words in ["Þingvellir", "京都市", "Αθήνα", "🎉", ""] {
            assert!(draw(&key(Kind::Detail, words, 500), &fonts).is_some());
        }
        let count = draw(&key(Kind::Count, "12", 100), &fonts).unwrap();
        // The picture of a stack is on the left.
        let left = count.pixels.chunks(count.width as usize);
        let left: u32 = left.flat_map(|row| &row[..24]).map(|p| *p as u32).sum();
        assert!(left > 5000, "{left}");
    }

    #[test]
    fn a_title_is_as_large_as_there_is_room() {
        let ink = |words: &Words| words.pixels.iter().filter(|p| **p > 128).count();
        let short = letters("Oslo", (1000.0, 80.0)).unwrap();
        assert!((78..=81).contains(&short.height), "{}", short.height);
        assert!((100..260).contains(&short.width), "{}", short.width);
        assert!(ink(&short) > 1000, "{}", ink(&short));
        // A long one is smaller, so that all of it is there.
        let long = letters("Two weeks on the coast of Norway", (600.0, 80.0)).unwrap();
        assert!((580..=602).contains(&long.width), "{}", long.width);
        assert!(long.height < 60, "{}", long.height);
        for words in ["京都 🎉", " ", ""] {
            assert!(letters(words, (600.0, 80.0)).is_some());
        }
    }

    #[test]
    fn a_caption_is_as_tall_as_there_is_room() {
        let ink = |words: &Words| words.pixels.iter().filter(|p| **p > 128).count();
        let short = caption("Oslo", (400.0, 24.0)).unwrap();
        assert_eq!(short.height, 24);
        assert!((30..70).contains(&short.width), "{}", short.width);
        assert!(ink(&short) > 100, "{}", ink(&short));
        // It isn't smaller if there's more to say, but ends earlier.
        let long = caption("IMG_20260301_100000_and_much_more.jpg", (200.0, 24.0)).unwrap();
        assert_eq!(long.height, 24);
        assert!((160..=200).contains(&long.width), "{}", long.width);
        assert_eq!(caption("", (400.0, 24.0)), None);
        assert_eq!(caption("Oslo", (0.0, 24.0)), None);
    }

    #[test]
    fn the_atlas_never_mixes_up_what_is_on_screen() {
        let gpu = Gpu::new().unwrap();
        let mut text = Text::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb, 2.0);
        let shelves = text.shelves.len();
        for frame in 0..400 {
            text.begin();
            let mut taken = vec![Vec::new(); shelves];
            for i in 0..30 {
                let words = format!("Somewhere {}", frame * 3 + i);
                let label = text.label(Kind::Detail, &words, 900.0).unwrap();
                let run = label.x..label.x + label.width;
                assert!(run.end <= ATLAS);
                let taken: &mut Vec<std::ops::Range<u32>> = &mut taken[label.shelf];
                for other in taken.iter() {
                    assert!(run.end <= other.start || run.start >= other.end);
                }
                taken.push(run);
            }
        }
        let kept: usize = text.shelves.iter().map(|s| s.keys.len()).sum();
        assert!(kept == text.labels.len() && kept > 100, "{kept}");
        // More than fits has to wait.
        text.begin();
        let made = (0..90).filter(|i| text.label(Kind::Title, &i.to_string(), 90.0).is_some());
        assert_eq!(made.count() as u32, MOST_PER_FRAME);
    }
}
