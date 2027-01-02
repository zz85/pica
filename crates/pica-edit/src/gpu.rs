use anyhow::{Context, Result};
pub(crate) use surface::Beamer;
pub use surface::Surface;

/// Other systems' way, which can be tried here, too.
#[cfg(all(any(test, feature = "elsewhere"), target_os = "macos"))]
#[path = "gpu/other.rs"]
#[cfg_attr(not(test), allow(dead_code))]
pub mod elsewhere;
#[cfg_attr(target_os = "macos", path = "gpu/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "gpu/other.rs")]
pub mod surface;
#[cfg(not(target_os = "macos"))]
pub use surface as elsewhere;

/// The largest picture that can be edited in one piece, on either side.
pub const LARGEST: u32 = 16384;

/// How the pictures of videos are stored: blue, green, red and 255.
pub(crate) const SURFACE: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// A connection to the graphics card, shared by everything that draws.
#[derive(Clone)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

/// The one that all tests here share. They run at the same time, and not every system copes
/// with many of them that come and go.
#[cfg(test)]
pub static SHARED: std::sync::LazyLock<Gpu> = std::sync::LazyLock::new(|| Gpu::new().unwrap());

impl Gpu {
    /// What a graphics card has to be able to do.
    pub fn needs() -> (wgpu::Features, wgpu::Limits) {
        let features = wgpu::Features::TEXTURE_COMPRESSION_BC | wgpu::Features::CLEAR_TEXTURE;
        let limits = wgpu::Limits {
            max_texture_array_layers: 2048,
            max_texture_dimension_2d: LARGEST,
            // Exports are read back in one piece.
            max_buffer_size: 1 << 30,
            ..Default::default()
        };
        (features, limits)
    }

    pub fn new() -> Result<Self> {
        let about = wgpu::InstanceDescriptor::new_without_display_handle();
        Self::of(wgpu::Instance::new(about), None)
    }

    /// The fastest graphics card that can draw to a window, if there is one.
    pub fn of(instance: wgpu::Instance, window: Option<&wgpu::Surface<'_>>) -> Result<Self> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: window,
            ..Default::default()
        }))?;
        let (required_features, required_limits) = Self::needs();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("pica"),
            required_features,
            required_limits,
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
}
