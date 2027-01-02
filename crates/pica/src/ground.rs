//! What the photos are drawn on, below the interface. Every system has its own way to get
//! a picture there, and the stage only sees this.

#[cfg_attr(target_os = "macos", path = "ground/mac.rs")]
#[cfg_attr(target_os = "linux", path = "ground/linux.rs")]
#[cfg_attr(windows, path = "ground/windows.rs")]
mod own;
#[cfg(any(test, windows))]
mod proof;

pub use own::{Frame, Ground, prepare};

/// How pictures are drawn and stored here. Their colors are those of Display P3.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// What to do for the next picture.
#[cfg_attr(
    target_os = "linux",
    allow(dead_code, reason = "it's always drawn there")
)]
pub enum Next {
    Draw(Frame),
    /// Nobody could see it.
    Unseen,
    /// There will be something to draw on in a moment.
    Later,
}
