//! One native view fills the window, and GPUI draws its panels on top of it.

use super::{FORMAT, Next};
use anyhow::{Context as _, Result};
use gpui::{App, IntoElement, NativeView, Window};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use objc2_quartz_core::CAMetalLayer;
use pica_edit::Gpu;
use std::ptr::NonNull;

pub struct Ground {
    view: NativeView,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _layer: Retained<CAMetalLayer>,
}

pub struct Frame(wgpu::SurfaceTexture);

impl Frame {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.0.texture
    }
}

/// Has to be called before the first window opens.
pub fn prepare() {}

impl Ground {
    pub fn new(window: &mut Window, cx: &mut App) -> Result<(Gpu, Self)> {
        let gpu = Gpu::new()?;

        let main = MainThreadMarker::new().context("windows live on the main thread")?;
        let view = NSView::new(main);
        let layer = CAMetalLayer::new();
        // Setting the layer first makes the view host it instead of making its own.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        // SAFETY: the layer is retained by this struct, which also owns the surface.
        let surface = unsafe {
            let layer = Retained::as_ptr(&layer).cast_mut().cast();
            gpu.instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(layer))?
        };
        // SAFETY: a new NSView that is in no other hierarchy. GPUI retains it.
        let view = unsafe { NativeView::new(NonNull::from(&*view).cast(), window, cx)? };

        let mut config = surface
            .get_default_config(&gpu.adapter, 1, 1)
            .context("this GPU can't draw to the window")?;
        config.format = FORMAT;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        // Pictures are stored in this color space.
        config.color_space = wgpu::SurfaceColorSpace::DisplayP3;
        let ground = Self {
            view,
            surface,
            config,
            _layer: layer,
        };
        Ok((gpu, ground))
    }

    /// What has to be in the window for it, below everything else.
    pub fn element(&self) -> Option<impl IntoElement + use<>> {
        Some(self.view.clone())
    }

    pub fn next(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> Next {
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&gpu.device, &self.config);
        }
        match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Next::Draw(Frame(t)),
            wgpu::CurrentSurfaceTexture::Occluded => Next::Unseen,
            wgpu::CurrentSurfaceTexture::Timeout => Next::Later,
            _ => {
                self.surface.configure(&gpu.device, &self.config);
                Next::Later
            }
        }
    }

    /// Shows what was drawn.
    pub fn show(&mut self, gpu: &Gpu, frame: Frame) {
        gpu.queue.present(frame.0);
    }
}
