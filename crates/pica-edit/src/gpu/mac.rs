//! Pictures of videos that macOS puts where the graphics card can read them, too.

use super::{Gpu, SURFACE};
use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{
    MTLDevice as _, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use std::any::Any;
use wgpu::hal::{api::Metal, metal::Device};

/// A picture of a video in memory that the graphics card can read, too.
pub struct Surface {
    pub memory: CFRetained<IOSurfaceRef>,
    /// Lets go of it. Something else may be written there after that.
    pub owner: Box<dyn Any + Send + Sync>,
}

impl Gpu {
    /// Lets the graphics card read a picture where it is.
    pub(crate) fn share(&self, surface: Surface) -> Result<wgpu::Texture> {
        let Surface { memory, owner } = surface;
        let (width, height) = (memory.width(), memory.height());
        let size = wgpu::Extent3d {
            width: width as u32,
            height: height as u32,
            depth_or_array_layers: 1,
        };
        ensure!(
            memory.pixel_format() == u32::from_be_bytes(*b"BGRA"),
            "its colors are stored in some other way"
        );
        // SAFETY: the texture has the size and the format of the picture, and that stays
        // until nobody uses the texture any more.
        unsafe {
            let device = self.device.as_hal::<Metal>().context("there's no Metal")?;
            let about =
                MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                    MTLPixelFormat::BGRA8Unorm_sRGB,
                    width,
                    height,
                    false,
                );
            about.setUsage(MTLTextureUsage::ShaderRead);
            let raw = device
                .raw_device()
                .newTextureWithDescriptor_iosurface_plane(&about, &memory, 0)
                .context("the graphics card can't read it")?;
            let texture = Device::texture_from_raw(
                raw,
                SURFACE,
                MTLTextureType::Type2D,
                1,
                1,
                size.into(),
                Some(Box::new(move || drop(owner))),
            );
            drop(device);
            let about = wgpu::TextureDescriptor {
                label: Some("surface"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SURFACE,
                usage: wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            };
            let now = wgpu::wgt::TextureUses::COPY_SRC;
            Ok(self
                .device
                .create_texture_from_hal::<Metal>(texture, &about, now, true))
        }
    }
}
