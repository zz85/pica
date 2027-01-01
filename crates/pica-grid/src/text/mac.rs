//! Sets type with Core Text.

use super::PAD;
use objc2_core_foundation::{
    CFAttributedString, CFBoolean, CFDictionary, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext};
use objc2_core_text::{
    CTFont, CTFontUIFontType, CTLine, CTLineTruncationType, kCTFontAttributeName,
    kCTForegroundColorFromContextAttributeName,
};

pub struct Font(CFRetained<CTFont>);

impl Font {
    /// What the system's own interface is written in.
    pub fn plain(size: f64) -> Self {
        Self::of_interface(CTFontUIFontType::System, size)
    }

    /// The same, but bolder.
    pub fn strong(size: f64) -> Self {
        Self::of_interface(CTFontUIFontType::EmphasizedSystem, size)
    }

    /// For the title of a poster.
    pub fn poster(size: f64) -> Self {
        Self::named("AvenirNext-DemiBold", size)
    }

    /// For what's below a photo in a collage.
    pub fn caption(size: f64) -> Self {
        Self::named("AvenirNext-Medium", size)
    }

    fn of_interface(kind: CTFontUIFontType, size: f64) -> Self {
        // SAFETY: neither a language nor anything else is passed.
        let font = unsafe { CTFont::new_ui_font_for_language(kind, size, None) };
        Self(font.expect("macOS has these fonts"))
    }

    fn named(name: &str, size: f64) -> Self {
        let name = CFString::from_str(name);
        // SAFETY: null means that it isn't transformed.
        Self(unsafe { CTFont::with_name(&name, size, std::ptr::null()) })
    }
}

/// Words next to each other.
pub struct Line(CFRetained<CTLine>);

impl Line {
    pub fn new(words: &str, font: &Font) -> Option<Self> {
        // SAFETY: the attributes have the types they're documented to have.
        unsafe {
            let yes = CFBoolean::new(true);
            let keys = [
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            ];
            let font: &CTFont = &font.0;
            let values: [&CFType; 2] = [font.as_ref(), yes.as_ref()];
            let attributes = CFDictionary::from_slices(&keys, &values);
            let words = CFString::from_str(words);
            let words = CFAttributedString::new(None, Some(&words), Some(attributes.as_opaque()))?;
            Some(Self(CTLine::with_attributed_string(&words)))
        }
    }

    /// How wide it is, and how far it reaches above and below where letters stand.
    pub fn measure(&self) -> (f64, f64, f64) {
        let (mut above, mut below) = (0.0, 0.0);
        // SAFETY: the pointers are to variables that outlive the call. Null means that
        // the space between lines isn't wanted.
        let width = unsafe {
            let none = std::ptr::null_mut();
            self.0.typographic_bounds(&mut above, &mut below, none)
        };
        (width, above, below)
    }

    /// With dots instead of what's too much for some room.
    pub fn shortened(self, font: &Font, room: f64) -> Option<Self> {
        if self.measure().0 <= room {
            return Some(self);
        }
        let dots = Self::new("…", font)?;
        // SAFETY: both are lines of text.
        let cut = unsafe {
            self.0
                .truncated_line(room, CTLineTruncationType::End, Some(&dots.0))
        };
        cut.map(Self)
    }
}

/// Something to draw on in white, where up is up.
pub struct Canvas(CFRetained<CGContext>);

/// What comes back is how bright each pixel is, row by row from the top.
pub fn bitmap((width, height): (u32, u32), draw: impl FnOnce(&Canvas)) -> Option<Vec<u8>> {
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
    let canvas = Canvas(context);
    draw(&canvas);
    drop(canvas);
    Some(pixels)
}

impl Canvas {
    /// Writes words from there on.
    pub fn write(&self, words: &Line, x: f64, y: f64) {
        CGContext::set_text_position(Some(&self.0), x, y);
        // SAFETY: both are valid.
        unsafe { words.0.draw(&self.0) };
    }

    /// Draws a square on top of another, standing on a line.
    pub fn stack(&self, bottom: f64, scale: f64) {
        let context = Some(&*self.0);
        let (size, line) = (6.0 * scale, 1.1 * scale);
        let at =
            |x: f64, y: f64| CGPoint::new(PAD + line + x * scale, bottom + line / 2.0 + y * scale);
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
    pub fn triangle(&self, bottom: f64, scale: f64) {
        let context = Some(&*self.0);
        CGContext::set_gray_fill_color(context, 1.0, 1.0);
        CGContext::move_to_point(context, PAD, bottom);
        for (x, y) in [(0.0, 8.0), (7.0, 4.0)] {
            CGContext::add_line_to_point(context, PAD + x * scale, bottom + y * scale);
        }
        CGContext::fill_path(context);
    }
}
