//! A picture that GPUI shows behind its panels. Both draw on the same connection to the
//! graphics card. See `vendor/README.md`.

use super::{FORMAT, Next};
use anyhow::{Context as _, Result};
use gpui::{App, Empty, IntoElement, Window};
use gpui_renderer_wgpu::backdrop;
use pica_edit::Gpu;

#[derive(Default)]
pub struct Ground {
    picture: Option<wgpu::Texture>,
}

pub struct Frame(wgpu::Texture);

impl Frame {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.0
    }
}

/// Has to be called before the first window opens, because GPUI chooses the graphics card
/// for it.
pub fn prepare() {
    let (features, limits) = Gpu::needs();
    backdrop::require(features, limits);
}

impl Ground {
    pub fn new(_: &mut Window, _: &mut App) -> Result<(Gpu, Self)> {
        let shared = backdrop::context().context("no graphics card can be used")?;
        let gpu = Gpu {
            instance: shared.instance,
            adapter: shared.adapter,
            device: (*shared.device).clone(),
            queue: (*shared.queue).clone(),
        };
        Ok((gpu, Self::default()))
    }

    /// What has to be in the window for it, below everything else.
    pub fn element(&self) -> Option<impl IntoElement + use<>> {
        None::<Empty>
    }

    pub fn next(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> Next {
        let fits = |p: &&wgpu::Texture| (p.width(), p.height()) == (width, height);
        let picture = self.picture.as_ref().filter(fits).cloned();
        let picture = picture.unwrap_or_else(|| {
            gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ground"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        });
        Next::Draw(Frame(picture))
    }

    /// Shows what was drawn. GPUI's own drawing comes after this, in the same order on the
    /// graphics card.
    pub fn show(&mut self, gpu: &Gpu, frame: Frame) {
        if self.picture.as_ref() != Some(&frame.0) {
            let view = frame.0.create_view(&Default::default());
            backdrop::show(&gpu.device, Some(view));
            self.picture = Some(frame.0);
        }
    }
}

impl Drop for Ground {
    fn drop(&mut self) {
        if let Some(shared) = backdrop::context() {
            backdrop::show(&shared.device, None);
        }
    }
}
