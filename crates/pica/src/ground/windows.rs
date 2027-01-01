//! The lower of the two layers that a window has. GPUI has the upper one, which can be
//! seen through. See `vendor/README.md`.

use super::{FORMAT, Next};
use anyhow::{Context as _, Result};
use gpui::{App, Empty, IntoElement, Window};
use pica_edit::Gpu;

/// Windows takes what's in the window for sRGB, so this turns Display P3 into that.
const SHADER: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let at = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(at * 2.0 - 1.0, 0.0, 1.0);
}

// From the primaries of Display P3 to those of sRGB, both without a curve.
const TO_SRGB = mat3x3<f32>(
    1.2249401, -0.0420569, -0.0196376,
    -0.2249402, 1.0420571, -0.0786361,
    0.0, 0.0, 1.0982735,
);

@fragment
fn fragment(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let wide = textureLoad(picture, vec2<u32>(at.xy), 0).rgb;
    return vec4<f32>(saturate(TO_SRGB * wide), 1.0);
}
";

pub struct Ground {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    /// What's drawn to, and how the shader gets it.
    picture: Option<(wgpu::Texture, wgpu::BindGroup)>,
}

pub struct Frame {
    picture: wgpu::Texture,
    window: wgpu::SurfaceTexture,
}

impl Frame {
    pub fn texture(&self) -> &wgpu::Texture {
        &self.picture
    }
}

/// Has to be called before the first window opens.
pub fn prepare() {}

impl Ground {
    pub fn new(window: &mut Window, _: &mut App) -> Result<(Gpu, Self)> {
        let mut about = wgpu::InstanceDescriptor::new_without_display_handle();
        about.backends = wgpu::Backends::DX12;
        // Otherwise it would cover GPUI's layer.
        about.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        let instance = wgpu::Instance::new(about);
        // SAFETY: the window stays longer than what's drawn in it.
        let surface = unsafe {
            let window = &*window;
            let target = wgpu::SurfaceTargetUnsafe::from_display_and_window(window, window)?;
            instance.create_surface_unsafe(target)?
        };
        let gpu = Gpu::of(instance, Some(&surface))?;
        let mut config = surface
            .get_default_config(&gpu.adapter, 1, 1)
            .context("this graphics card can't draw to the window")?;
        config.format = FORMAT;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ground"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ground"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: None,
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: None,
                targets: &[Some(FORMAT.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let ground = Self {
            surface,
            config,
            pipeline,
            picture: None,
        };
        Ok((gpu, ground))
    }

    /// What has to be in the window for it, below everything else.
    pub fn element(&self) -> Option<impl IntoElement + use<>> {
        None::<Empty>
    }

    fn picture(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> wgpu::Texture {
        if let Some((picture, _)) = &self.picture
            && (picture.width(), picture.height()) == (width, height)
        {
            return picture.clone();
        }
        let picture = gpu.device.create_texture(&wgpu::TextureDescriptor {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(
                    &picture.create_view(&Default::default()),
                ),
            }],
        });
        self.picture = Some((picture.clone(), group));
        picture
    }

    pub fn next(&mut self, gpu: &Gpu, (width, height): (u32, u32)) -> Next {
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&gpu.device, &self.config);
        }
        let window = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Occluded => return Next::Unseen,
            wgpu::CurrentSurfaceTexture::Timeout => return Next::Later,
            _ => {
                self.surface.configure(&gpu.device, &self.config);
                return Next::Later;
            }
        };
        let picture = self.picture(gpu, (width, height));
        Next::Draw(Frame { picture, window })
    }

    /// Shows what was drawn.
    pub fn show(&mut self, gpu: &Gpu, frame: Frame) {
        let Some((_, group)) = &self.picture else {
            return;
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let view = frame.window.texture.create_view(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ground"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.queue.submit([encoder.finish()]);
        gpu.queue.present(frame.window);
    }
}
