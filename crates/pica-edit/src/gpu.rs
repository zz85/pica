use anyhow::{Context, Result, ensure};
use objc2_core_foundation::CFRetained;
use objc2_io_surface::IOSurfaceRef;
use objc2_metal::{
    MTLDevice as _, MTLPixelFormat, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};
use std::any::Any;
use wgpu::hal::{api::Metal, metal::Device};

/// The largest picture that can be edited in one piece, on either side.
pub const LARGEST: u32 = 16384;

/// How the pictures of videos are stored: blue, green, red and 255.
pub(crate) const SURFACE: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// A picture of a video in memory that the graphics card can read, too.
pub struct Surface {
    pub memory: CFRetained<IOSurfaceRef>,
    /// Lets go of it. Something else may be written there after that.
    pub owner: Box<dyn Any + Send + Sync>,
}

/// A connection to the graphics card, shared by everything that draws.
#[derive(Clone)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl Gpu {
    pub fn new() -> Result<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pica"),
            required_features: wgpu::Features::TEXTURE_COMPRESSION_BC
                | wgpu::Features::CLEAR_TEXTURE,
            required_limits: wgpu::Limits {
                max_texture_array_layers: 2048,
                max_texture_dimension_2d: LARGEST,
                // Exports are read back in one piece.
                max_buffer_size: 1 << 30,
                ..Default::default()
            },
            ..Default::default()
        }))
        .context("this GPU can't sample BC7 textures")?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }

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
