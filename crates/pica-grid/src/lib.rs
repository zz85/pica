//! The photo grid: layout, textures and wgpu rendering.
//!
//! Nothing here knows about the UI toolkit, so all of it runs headlessly.

pub mod bits;
pub mod calendar;
pub mod camera;
mod clusters;
mod land;
mod layers;
pub mod layout;
mod lens;
pub mod list;
mod loader;
pub mod map;
mod popover;
pub mod renderer;
pub mod ring;
pub mod rows;
pub mod selection;
pub mod sharp;
pub mod strip;
pub mod text;
pub mod timeline;

pub use bits::Bits;
pub use camera::{Camera, Contents, Style};
pub use layout::{Area, Layout, Plan};
pub use list::{Caption, Captions, List, Remark, Remarks, Together};
pub use map::Map;
pub use pica_edit::Gpu;
pub use renderer::{BACKGROUND, FrameInfo, Grid, Touch};
pub use selection::Selection;
pub use strip::{Columns, Strip};
pub use timeline::{Timeline, Times, Way};
