//! Non-destructive editing: what can be done to a photo, and one GPU pipeline
//! that does it for the screen, for thumbnails and for exported files.

pub mod auto;
mod base;
pub mod collage;
pub mod color;
mod curve;
mod develop;
mod edit;
mod focus;
mod frame;
mod globe;
mod gpu;
mod histogram;
pub mod history;
mod lens;
pub mod looks;
mod mix;
pub mod paper;
mod recipe;
mod relief;

pub use curve::Curve;
pub use develop::{Canvas, Developer, Moving, Original, Place, Print, Tilt};
pub use edit::{Adjust, BANDS, Channel, Edit, Group, Look, Slider};
pub use focus::Scene;
pub use frame::{Affine, Crop, Frame, MOST_ANGLE};
pub use globe::{Gaze, Globe, Kind};
#[cfg(any(test, feature = "elsewhere", not(target_os = "macos")))]
pub use gpu::elsewhere;
pub use gpu::{Gpu, LARGEST, Surface};
pub use histogram::{Histogram, Histogrammer};
pub use lens::Lens;
pub use mix::{Backdrop, Mix, Mixed, Plates};
pub use recipe::BAND_HUES;
pub use relief::{Depth, Relief, View};

/// A decoded picture: upright, in Display P3, four bytes per pixel.
#[derive(Clone)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    pub fn from_fn(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 3]) -> Self {
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                rgba.extend(color(x, y));
                rgba.push(255);
            }
        }
        Self {
            width,
            height,
            rgba,
        }
    }

    pub fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * self.width + x) * 4) as usize;
        [self.rgba[at], self.rgba[at + 1], self.rgba[at + 2]]
    }
}
