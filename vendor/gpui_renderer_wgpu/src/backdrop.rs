//! Not in the original: lets an app draw below the interface.
//!
//! The app draws on the connection to the graphics card that GPUI uses, into a picture
//! of its own. The window shows that behind everything else. It stays there, so the
//! interface can change without the app drawing again.

use crate::WgpuContext;
use gpui::{DevicePixels, Size};
use parking_lot::Mutex;

/// Statics rather than thread-locals, which wgpu can't be dropped from.
static WANTED: Mutex<Option<(wgpu::Features, wgpu::Limits)>> = Mutex::new(None);
static CONTEXT: Mutex<Option<WgpuContext>> = Mutex::new(None);
static SHOWN: Mutex<Option<(wgpu::Device, wgpu::TextureView)>> = Mutex::new(None);
#[cfg(feature = "test-support")]
static ASKED: Mutex<Option<std::sync::mpsc::Sender<wgpu::Texture>>> = Mutex::new(None);

const SHADER: &str = "
@group(1) @binding(0) var picture: texture_2d<f32>;

@vertex
fn vs_backdrop(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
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
fn fs_backdrop(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    // For a moment after the window got a new size, the picture still has the old one.
    let last = textureDimensions(picture) - 1u;
    let wide = textureLoad(picture, min(vec2<u32>(at.xy), last), 0).rgb;
    let color = saturate(TO_SRGB * wide);
    let low = color * 12.92;
    let high = 1.055 * pow(color, vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, color <= vec3<f32>(0.0031308)), 1.0);
}
";

/// Asks for more than GPUI needs by itself. Has to be called before the first window
/// opens, and then no window opens on a graphics card that can't do it.
pub fn require(features: wgpu::Features, limits: wgpu::Limits) {
    *WANTED.lock() = Some((features, limits));
}

pub(crate) fn add_required(features: &mut wgpu::Features, limits: &mut wgpu::Limits) {
    if let Some((more, higher)) = WANTED.lock().clone() {
        *features |= more;
        *limits = limits.clone().or_better_values_from(&higher);
    }
}

/// What GPUI draws with, once there's a window. It's another one after a loss.
pub fn context() -> Option<WgpuContext> {
    CONTEXT.lock().clone()
}

pub(crate) fn share(context: &WgpuContext) {
    *CONTEXT.lock() = Some(context.clone());
}

/// Shows this behind everything else, from the next frame on. It has to be from
/// `context()`, and its format one with the curve of sRGB. The colors are in the
/// space Display P3.
pub fn show(device: &wgpu::Device, picture: Option<wgpu::TextureView>) {
    *SHOWN.lock() = picture.map(|picture| (device.clone(), picture));
}

/// The next frame that's drawn to the window also comes here, without the picture behind
/// it. Where there's nothing, it can be seen through.
#[cfg(feature = "test-support")]
pub fn ask_for_interface() -> std::sync::mpsc::Receiver<wgpu::Texture> {
    let (sender, receiver) = std::sync::mpsc::channel();
    *ASKED.lock() = Some(sender);
    receiver
}

/// Who asked for it since the last time.
#[cfg(feature = "test-support")]
pub(crate) fn asked() -> Option<std::sync::mpsc::Sender<wgpu::Texture>> {
    ASKED.lock().take()
}

/// What a renderer needs for that.
#[derive(Default)]
pub(crate) struct Backdrop {
    made: Option<Made>,
    /// For a frame without it.
    #[cfg(feature = "test-support")]
    pub is_left_out: bool,
}

struct Made {
    format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    picture: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl Backdrop {
    /// Before the pass that `draw` is for.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        depth: wgpu::TextureFormat,
    ) {
        let shown = SHOWN.lock().clone();
        // After a loss, the picture is still from the connection before.
        let Some((_, picture)) = shown.filter(|(from, _)| from == device) else {
            if let Some(made) = &mut self.made {
                made.picture = None;
            }
            return;
        };
        if self.made.as_ref().is_none_or(|made| made.format != format) {
            self.made = Some(Made::new(device, globals, format, depth));
        }
        let Some(made) = &mut self.made else { return };
        if made.picture.as_ref().is_none_or(|(old, _)| *old != picture) {
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("backdrop"),
                layout: &made.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&picture),
                }],
            });
            made.picture = Some((picture, group));
        }
    }

    /// Draws it wherever no opaque quad is. Those have to be there already.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, size: Size<DevicePixels>) {
        #[cfg(feature = "test-support")]
        if self.is_left_out {
            return;
        }
        let Some(made) = &self.made else { return };
        let Some((_, group)) = &made.picture else {
            return;
        };
        let (width, height) = (size.width.0 as f32, size.height.0 as f32);
        pass.set_viewport(0.0, 0.0, width, height, 0.0, 1.0);
        pass.set_pipeline(&made.pipeline);
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Made {
    fn new(
        device: &wgpu::Device,
        globals: &wgpu::BindGroupLayout,
        format: wgpu::TextureFormat,
        depth: wgpu::TextureFormat,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("backdrop"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let about = wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop"),
            // GPUI's own first group stays, so it needs no setting again.
            bind_group_layouts: &[Some(globals), Some(&layout)],
            immediate_size: 0,
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("backdrop"),
            layout: Some(&device.create_pipeline_layout(&about)),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_backdrop"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_backdrop"),
                targets: &[Some(format.into())],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: depth,
                depth_write_enabled: Some(false),
                // Nothing is there yet where the depth is still what it was cleared to.
                depth_compare: Some(wgpu::CompareFunction::GreaterEqual),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            format,
            layout,
            pipeline,
            picture: None,
        }
    }
}
