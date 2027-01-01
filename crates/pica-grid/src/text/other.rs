//! Sets type with the fonts that are installed, where there's no Core Text.

use super::PAD;
use cosmic_text::{
    Attrs, Buffer, Family, FontSystem, LayoutGlyph, Metrics, Shaping, SwashCache, SwashContent,
    Weight, Wrap,
};
use std::{
    cell::RefCell,
    sync::{LazyLock, Mutex},
};

/// Finding all fonts takes a while, so that's only done once.
static FONTS: LazyLock<Mutex<(FontSystem, SwashCache)>> =
    LazyLock::new(|| Mutex::new((FontSystem::new(), SwashCache::new())));

pub struct Font {
    size: f32,
    weight: Weight,
}

impl Font {
    /// What's most like the system's own interface.
    pub fn plain(size: f64) -> Self {
        Self::new(size, Weight::NORMAL)
    }

    /// The same, but bolder.
    pub fn strong(size: f64) -> Self {
        Self::new(size, Weight::BOLD)
    }

    /// For the title of a poster.
    pub fn poster(size: f64) -> Self {
        Self::new(size, Weight::SEMIBOLD)
    }

    /// For what's below a photo in a collage.
    pub fn caption(size: f64) -> Self {
        Self::new(size, Weight::MEDIUM)
    }

    fn new(size: f64, weight: Weight) -> Self {
        LazyLock::force(&FONTS);
        Self {
            size: size.max(1.0) as f32,
            weight,
        }
    }
}

/// Words next to each other.
pub struct Line {
    words: String,
    glyphs: Vec<LayoutGlyph>,
    width: f64,
    above: f64,
    below: f64,
}

impl Line {
    pub fn new(words: &str, font: &Font) -> Option<Self> {
        let (fonts, _) = &mut *FONTS.lock().unwrap();
        let mut set = |words: &str| {
            let mut buffer = Buffer::new_empty(Metrics::new(font.size, font.size * 1.2));
            buffer.set_wrap(Wrap::None);
            let attributes = Attrs::new().family(Family::SansSerif).weight(font.weight);
            buffer.set_text(words, &attributes, Shaping::Advanced, None);
            buffer.line_layout(fonts, 0)?.first().cloned()
        };
        // An empty line is as high as any other. So is one with letters from another
        // font, as long as they fit.
        let usual = set("Ag")?;
        let words = words.replace(['\n', '\r'], " ");
        let line = match words.is_empty() {
            true => None,
            false => set(&words),
        };
        let (glyphs, width, above, below) = match line {
            Some(line) => (line.glyphs, line.w, line.max_ascent, line.max_descent),
            None => (Vec::new(), 0.0, 0.0, 0.0),
        };
        Some(Self {
            words,
            glyphs,
            width: width.into(),
            above: above.max(usual.max_ascent).into(),
            below: below.max(usual.max_descent).into(),
        })
    }

    /// How wide it is, and how far it reaches above and below where letters stand.
    pub fn measure(&self) -> (f64, f64, f64) {
        (self.width, self.above, self.below)
    }

    /// With dots instead of what's too much for some room.
    pub fn shortened(self, font: &Font, room: f64) -> Option<Self> {
        if self.width <= room {
            return Some(self);
        }
        let dots = Self::new("…", font)?.width;
        let fits = |glyph: &&LayoutGlyph| f64::from(glyph.x + glyph.w) + dots <= room;
        let end = self.glyphs.iter().take_while(fits).map(|g| g.end).max();
        let start = self.words.get(..end.unwrap_or(0))?.trim_end();
        Self::new(&format!("{start}…"), font)
    }
}

/// Something to draw on in white, where up is up.
pub struct Canvas {
    width: usize,
    height: usize,
    pixels: RefCell<Vec<u8>>,
}

/// What comes back is how bright each pixel is, row by row from the top.
pub fn bitmap((width, height): (u32, u32), draw: impl FnOnce(&Canvas)) -> Option<Vec<u8>> {
    let (width, height) = (width as usize, height as usize);
    let canvas = Canvas {
        width,
        height,
        pixels: RefCell::new(vec![0; width * height]),
    };
    draw(&canvas);
    Some(canvas.pixels.into_inner())
}

impl Canvas {
    fn add(&self, x: i64, y: i64, light: u8) {
        if (0..self.width as i64).contains(&x) && (0..self.height as i64).contains(&y) {
            let pixel = &mut self.pixels.borrow_mut()[y as usize * self.width + x as usize];
            *pixel = pixel.saturating_add(light);
        }
    }

    /// Writes words from there on.
    pub fn write(&self, words: &Line, x: f64, y: f64) {
        let (fonts, cache) = &mut *FONTS.lock().unwrap();
        let line = self.height as f64 - y;
        for glyph in &words.glyphs {
            let place = glyph.physical((x as f32, line as f32), 1.0);
            let Some(image) = cache.get_image(fonts, place.cache_key) else {
                continue;
            };
            let (left, top) = (image.placement.left, image.placement.top);
            let (wide, size) = (image.placement.width as usize, image.data.len());
            let bytes = match image.content {
                SwashContent::Mask => 1,
                SwashContent::Color | SwashContent::SubpixelMask => 4,
            };
            for (at, pixel) in (0..size / bytes).zip(image.data.chunks_exact(bytes)) {
                let light = match *pixel {
                    [light] => light,
                    // Emoji have colors. Here it's only how bright they are.
                    [r, g, b, a] => {
                        let grey = (u32::from(r) * 2 + u32::from(g) * 5 + u32::from(b)) / 8;
                        (grey * u32::from(a) / 255) as u8
                    }
                    _ => 0,
                };
                let (column, row) = ((at % wide) as i64, (at / wide) as i64);
                let x = i64::from(place.x) + i64::from(left) + column;
                self.add(x, i64::from(place.y) - i64::from(top) + row, light);
            }
        }
    }

    /// Fills whatever is inside, with soft edges.
    fn fill(&self, is_inside: impl Fn(f64, f64) -> bool) {
        const PARTS: usize = 4;
        for (at, y) in (0..self.height).rev().enumerate() {
            for x in 0..self.width {
                let part = |n: usize| (n as f64 + 0.5) / PARTS as f64;
                let inside = (0..PARTS * PARTS)
                    .filter(|n| is_inside(x as f64 + part(n % PARTS), at as f64 + part(n / PARTS)));
                let light = inside.count() * 255 / (PARTS * PARTS);
                if light > 0 {
                    self.add(x as i64, y as i64, light as u8);
                }
            }
        }
    }

    /// Draws a square on top of another, standing on a line.
    pub fn stack(&self, bottom: f64, scale: f64) {
        let half = 0.55;
        self.fill(|x, y| {
            let x = (x - PAD) / scale - 1.1;
            let y = (y - bottom) / scale - half;
            let within = |x: f64, y: f64, (left, low): (f64, f64), (right, high): (f64, f64)| {
                x >= left && x < right && y >= low && y < high
            };
            let front = within(x, y, (-half, -half), (6.0 + half, 6.0 + half))
                && !within(x, y, (half, half), (6.0 - half, 6.0 - half));
            front
                || within(x, y, (2.4, 8.4 - half), (8.4 + half, 8.4 + half))
                || within(x, y, (8.4 - half, 2.4), (8.4 + half, 8.4 + half))
        });
    }

    /// Draws what's on the button that plays something, standing on a line.
    pub fn triangle(&self, bottom: f64, scale: f64) {
        self.fill(|x, y| {
            let (x, y) = ((x - PAD) / scale, (y - bottom) / scale);
            x >= 0.0 && (y - 4.0).abs() <= 4.0 * (1.0 - x / 7.0)
        });
    }
}
