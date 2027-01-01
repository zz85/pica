//! Videos only play on a Mac so far, so there are no pictures of them.

use super::Gpu;
use anyhow::Result;

/// A picture of a video in memory that the graphics card can read, too.
pub enum Surface {}

impl Gpu {
    /// Lets the graphics card read a picture where it is.
    pub(crate) fn share(&self, surface: Surface) -> Result<wgpu::Texture> {
        match surface {}
    }
}
