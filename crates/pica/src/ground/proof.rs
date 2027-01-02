//! Turns what was drawn, which is in Display P3, into what a screen has to be told.

use super::FORMAT;
use wgpu::util::{DeviceExt as _, TextureDataOrder};

const SHADER: &str = "
@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var screen: texture_3d<f32>;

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

// For a screen that takes everything for sRGB.
@fragment
fn usual(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let wide = textureLoad(picture, vec2<u32>(at.xy), 0).rgb;
    return vec4<f32>(saturate(TO_SRGB * wide), 1.0);
}

fn with_curve(light: vec3<f32>) -> vec3<f32> {
    let high = 1.055 * pow(light, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, light * 12.92, light <= vec3<f32>(0.0031308));
}

fn without_curve(tone: vec3<f32>) -> vec3<f32> {
    let high = pow((tone + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, tone / 12.92, tone <= vec3<f32>(0.04045));
}

// For a screen with a table of its own. Between its colors, a cube is cut into six parts
// along the line from black to white, so that grey stays grey.
@fragment
fn own(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let wide = saturate(textureLoad(picture, vec2<u32>(at.xy), 0).rgb);
    let last = f32(textureDimensions(screen).x - 1u);
    let place = with_curve(wide) * last;
    let low = min(floor(place), vec3<f32>(last - 1.0));
    let part = place - low;
    // The one that's furthest along goes first.
    let most = max(part.r, max(part.g, part.b));
    let least = min(part.r, min(part.g, part.b));
    let middle = part.r + part.g + part.b - most - least;
    var first = vec3<f32>(0.0, 0.0, 1.0);
    if part.r == most { first = vec3<f32>(1.0, 0.0, 0.0); }
    else if part.g == most { first = vec3<f32>(0.0, 1.0, 0.0); }
    var still = vec3<f32>(1.0, 0.0, 0.0);
    if part.b == least && first.b == 0.0 { still = vec3<f32>(0.0, 0.0, 1.0); }
    else if part.g == least && first.g == 0.0 { still = vec3<f32>(0.0, 1.0, 0.0); }
    let second = vec3<f32>(1.0) - still;
    let start = vec3<u32>(low);
    let told = textureLoad(screen, start, 0).rgb * (1.0 - most)
        + textureLoad(screen, start + vec3<u32>(first), 0).rgb * (most - middle)
        + textureLoad(screen, start + vec3<u32>(second), 0).rgb * (middle - least)
        + textureLoad(screen, start + vec3<u32>(1u), 0).rgb * least;
    // The window adds the curve of sRGB, and this is already what the screen gets.
    return vec4<f32>(without_curve(told), 1.0);
}
";

/// What to tell a screen for so many colors along each side of a cube. On Windows, it's from
/// `pica_library::media::colors_of`.
pub type Table = Vec<[f32; 4]>;

pub struct Proof {
    pipeline: wgpu::RenderPipeline,
    table: Option<wgpu::TextureView>,
}

impl Proof {
    /// For a screen that takes everything for sRGB, or for one with a table of its own.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, table: Option<&Table>) -> Self {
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
                entry_point: Some(if table.is_some() { "own" } else { "usual" }),
                targets: &[Some(FORMAT.into())],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let table = table.map(|table| {
            let side = (table.len() as f64).cbrt().round() as u32;
            let about = wgpu::TextureDescriptor {
                label: Some("screen"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: side,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            };
            let bytes: Vec<u8> = table
                .iter()
                .flatten()
                .flat_map(|n| n.to_le_bytes())
                .collect();
            let order = TextureDataOrder::default();
            let texture = device.create_texture_with_data(queue, &about, order, &bytes);
            texture.create_view(&Default::default())
        });
        Self { pipeline, table }
    }

    /// Lets it read a picture.
    pub fn of(&self, device: &wgpu::Device, picture: &wgpu::Texture) -> wgpu::BindGroup {
        let view = picture.create_view(&Default::default());
        let views = [Some(&view), self.table.as_ref()];
        let entries: Vec<_> = (0..)
            .zip(views.into_iter().flatten())
            .map(|(binding, view)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(view),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ground"),
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    }

    /// Draws that picture as large as it is.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        group: &wgpu::BindGroup,
        to: &wgpu::Texture,
    ) {
        let view = to.create_view(&Default::default());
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ground::FORMAT, stage};
    use pica_edit::Gpu;

    /// What the window has of some colors in the end.
    fn told(gpu: &Gpu, table: Option<&Table>, colors: &[[u8; 3]]) -> Vec<[u8; 3]> {
        let (device, queue) = (&gpu.device, &gpu.queue);
        let about = wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: colors.len() as u32,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        };
        let bytes: Vec<u8> = colors
            .iter()
            .flat_map(|[r, g, b]| [*b, *g, *r, 255])
            .collect();
        let order = TextureDataOrder::default();
        let picture = device.create_texture_with_data(queue, &about, order, &bytes);
        let window = device.create_texture(&about);
        let proof = Proof::new(device, queue, table);
        let group = proof.of(device, &picture);
        let mut encoder = device.create_command_encoder(&Default::default());
        proof.draw(&mut encoder, &group, &window);
        queue.submit([encoder.finish()]);
        let seen = stage::read(device, queue, &window).unwrap();
        seen.pixels()
            .map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect()
    }

    /// A table of what a function says, with so many steps.
    fn table(steps: usize, say: impl Fn([f32; 3]) -> [f32; 3]) -> Table {
        let step = |n: usize| (n % steps) as f32 / (steps - 1) as f32;
        let all = (0..steps.pow(3)).map(|n| [step(n), step(n / steps), step(n / steps / steps)]);
        all.map(say).map(|[r, g, b]| [r, g, b, 1.0]).collect()
    }

    #[test]
    fn every_screen_is_told_its_own_numbers() {
        let gpu = Gpu::new().unwrap();
        let colors = [
            [0, 0, 0],
            [255, 255, 255],
            [128, 128, 128],
            [3, 3, 3],
            [255, 0, 0],
            [10, 200, 90],
            [200, 90, 10],
            [90, 10, 200],
            [17, 16, 250],
            [99, 180, 99],
        ];
        let near = |found: Vec<[u8; 3]>, wanted: Vec<[u8; 3]>| {
            let pairs = found.as_flattened().iter().zip(wanted.as_flattened());
            let far = pairs.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(far <= 1, "{found:?} instead of {wanted:?}");
        };
        // As sRGB, more than that can't be said for red.
        let usual = told(&gpu, None, &colors[..5]);
        near(usual, vec![[0; 3], [255; 3], [128; 3], [3; 3], [255, 0, 0]]);
        // The same as in Display P3, also between the steps.
        near(
            told(&gpu, Some(&table(5, |color| color)), &colors),
            colors.to_vec(),
        );
        // Each number has its own place, and its own part.
        let other = table(9, |[r, g, b]| [b * 0.5, r, 1.0 - g]);
        let wanted = colors.map(|[r, g, b]| [b.div_ceil(2), r, 255 - g]);
        near(told(&gpu, Some(&other), &colors), wanted.to_vec());
    }
}
