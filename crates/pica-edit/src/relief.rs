//! Photos that aren't flat: a picture of how near everything is, and a shader that looks at
//! both from somewhere else.

use crate::{Developer, Place, Print, develop::shrinker, edit::Edit, mix::level};
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use half::f16;
use std::sync::OnceLock;
use wgpu::util::TextureBlitter;

/// How many pixels the longer side of the finer depths has.
const FINE: u32 = 1536;
/// A photo doesn't have to be sharper than any screen.
const LARGEST: u32 = 8192;
/// One photo can be there this many times at once.
const SEATS: usize = 3;
pub(crate) const DEPTHS: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// How near everything in a photo is.
#[derive(Clone, Debug, PartialEq)]
pub struct Depth {
    pub width: u32,
    pub height: u32,
    /// Line by line, from 0 for the farthest to 1 for the nearest.
    pub near: Vec<f32>,
}

impl Depth {
    /// From values that are larger for what's nearer. None if they aren't as many as pixels.
    pub fn new((width, height): (u32, u32), mut values: Vec<f32>) -> Option<Self> {
        if values.is_empty() || values.len() != width as usize * height as usize {
            return None;
        }
        let mut sorted: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
        sorted.sort_unstable_by(f32::total_cmp);
        let at = |part: f32| sorted.get((sorted.len().saturating_sub(1) as f32 * part) as usize);
        let (low, high) = (*at(0.01)?, *at(0.99)?);
        let range = (high - low).max(1e-6);
        for value in &mut values {
            *value = ((*value - low) / range).clamp(0.0, 1.0);
        }
        Some(Self {
            width,
            height,
            near: values,
        })
    }

    /// How near it is at a place, with both from 0 to 1.
    pub fn at(&self, (x, y): (f64, f64)) -> f32 {
        let pixel = |part: f64, count: u32| {
            ((part * f64::from(count)).max(0.0) as usize).min(count as usize - 1)
        };
        let (x, y) = (pixel(x, self.width), pixel(y, self.height));
        self.near[y * self.width as usize + x]
    }

    /// How near an area is: this part of it is further away. Left, top, width and height are
    /// from 0 to 1.
    pub fn within(&self, (x, y, width, height): (f64, f64, f64, f64), part: f32) -> f32 {
        const ACROSS: usize = 24;
        let step = |at: usize| (at as f64 + 0.5) / ACROSS as f64;
        let places = (0..ACROSS * ACROSS).map(|i| (step(i % ACROSS), step(i / ACROSS)));
        let near = places.map(|(right, down)| self.at((x + right * width, y + down * height)));
        let mut near: Vec<f32> = near.collect();
        near.sort_unstable_by(f32::total_cmp);
        near[((near.len() - 1) as f32 * part.clamp(0.0, 1.0)) as usize]
    }
}

impl Depth {
    /// How near the left and the right edge of the photo are, in the middle of all that.
    pub fn rim(&self) -> f32 {
        const MANY: usize = 32;
        let down = (0..MANY).map(|i| (i as f64 + 0.5) / MANY as f64);
        let sides = down.flat_map(|y| [(0.01, y), (0.99, y)]);
        let mut near: Vec<f32> = sides.map(|at| self.at(at)).collect();
        near.sort_unstable_by(f32::total_cmp);
        near[near.len() / 2]
    }
}

/// From where somebody looks at a photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// How far the nearest moves against the farthest, to the right and down, in parts of
    /// the photo's width and height.
    pub aside: [f32; 2],
    /// How much larger the nearest gets against that.
    pub closer: f32,
    /// How near is what stays where it is.
    pub pivot: f32,
    /// How far somebody has gone around the photo, and how far up, in radians. At first its
    /// right side is further away, and then its bottom.
    pub turn: [f32; 2],
    /// The place that stays where it is then, with both parts from 0 to 1.
    pub around: [f32; 2],
    /// How far the nearest is from the farthest, in lengths of the photo.
    pub thick: f32,
    /// It ends at its edges, which turn with it, and covers this much of what's behind it.
    /// With 0, it goes on beyond its edges.
    pub framed: f32,
    /// How near its edges are then.
    pub rim: f32,
}

/// How far the eye is that goes around a photo, in lengths of the photo.
const EYE: f32 = 1.35;

impl View {
    /// Which place of the photo is seen at another one if it's this near there. All of them go
    /// from 0 to 1. `size` is that of the photo. The shader does the same.
    pub fn sight(&self, at: [f32; 2], size: [f32; 2], near: f32) -> [f32; 2] {
        let long = size[0].max(size[1]);
        let size = size.map(|v| v / long);
        let from = [0, 1].map(|i| (at[i] - self.around[i]) * size[i]);
        let ((s, c), (dip, flat)) = (self.turn[0].sin_cos(), self.turn[1].sin_cos());
        let right = [c, -s * dip, s * flat];
        let down = [0.0, flat, dip];
        let away = [-s, -c * dip, c * flat];
        let ahead = |axis: [f32; 3]| from[0] * axis[0] + from[1] * axis[1] + EYE * axis[2];
        let slope = [right, down].map(|axis| ahead(axis) / ahead(away));
        let eye = [right, down].map(|axis| -EYE * axis[2]);
        [0, 1].map(|i| {
            let hit = self.around[i] + (eye[i] + slope[i] * EYE * away[2]) / size[i];
            let turned = (slope[i] - from[i] / EYE) * self.thick / size[i];
            let moved = self.aside[i] - self.closer * (at[i] - 0.5) - turned;
            hit + moved * (near - self.pivot)
        })
    }

    /// Where a place of the photo is seen that's this near, which is the other way around.
    pub fn shown(&self, place: [f32; 2], size: [f32; 2], near: f32) -> [f32; 2] {
        const STEP: f32 = 1e-2;
        // It isn't far from where it is in the photo, and nearly on a straight way from there.
        let mut at = place;
        for _ in 0..6 {
            let hit = self.sight(at, size, near);
            let beside = self.sight([at[0] + STEP, at[1]], size, near);
            let below = self.sight([at[0], at[1] + STEP], size, near);
            let [a, c] = [0, 1].map(|i| (beside[i] - hit[i]) / STEP);
            let [b, d] = [0, 1].map(|i| (below[i] - hit[i]) / STEP);
            let [x, y] = [0, 1].map(|i| place[i] - hit[i]);
            let all = a * d - b * c;
            at = [at[0] + (d * x - b * y) / all, at[1] + (a * y - c * x) / all];
        }
        at
    }
}

/// The shader's settings.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Seen {
    place: [f32; 4],
    aside: [f32; 2],
    closer: f32,
    pivot: f32,
    part: f32,
    step: f32,
    turn: [f32; 2],
    around: [f32; 2],
    thick: f32,
    framed: f32,
    rim: f32,
    spare: [f32; 3],
}

/// The shaders, which take a moment to get ready. See [`Developer::warm_reliefs`].
#[derive(Default)]
pub(crate) struct Reliefs(OnceLock<Shared>);

struct Shared {
    layout: wgpu::BindGroupLayout,
    refine: wgpu::RenderPipeline,
    spread: wgpu::RenderPipeline,
    relief: wgpu::RenderPipeline,
    shrinker: TextureBlitter,
}

/// One photo with one edit, and how near everything in it is, ready to draw.
pub struct Relief {
    seats: [(wgpu::Buffer, wgpu::BindGroup); SEATS],
    /// The size of a pixel of the depths.
    step: f32,
    longest: u32,
}

impl Relief {
    /// How many pixels the longer side of the photo has.
    pub fn longest(&self) -> u32 {
        self.longest
    }
}

impl Developer {
    /// Gets the shaders ready. Any thread can do that ahead.
    pub fn warm_reliefs(&self) {
        self.reliefs();
    }

    pub fn has_warm_reliefs(&self) -> bool {
        self.reliefs.0.get().is_some()
    }

    fn reliefs(&self) -> &Shared {
        self.reliefs.0.get_or_init(|| {
            let device = &self.gpu.device;
            let shader = device.create_shader_module(wgpu::include_wgsl!("relief.wgsl"));
            let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty,
                count: None,
            };
            let picture = wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            };
            let settings = wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            };
            let sampler = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("relief"),
                entries: &[
                    entry(0, settings),
                    entry(1, sampler),
                    entry(2, picture),
                    entry(3, picture),
                ],
            });
            let pipeline = |entry: &str, format, blend| {
                fullscreen(device, &shader, entry, &layout, format, blend)
            };
            let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
            Shared {
                refine: pipeline("refine", DEPTHS, None),
                spread: pipeline("spread", DEPTHS, None),
                relief: pipeline("relief", self.format, over),
                layout,
                shrinker: shrinker(device, self.format),
            }
        })
    }

    /// Gives a photo the depths it has with its edit. It's going to be so many pixels wide
    /// or high, whichever is more. The print can be drawn again after that.
    pub fn relief(
        &self,
        print: &mut Print,
        edit: &Edit,
        depth: &Depth,
        longest: u32,
    ) -> Result<Relief> {
        let (width, height) = edit.frame.size(print.original());
        ensure!(width > 0 && height > 0, "there's nothing to see");
        let fit = |longest: u32| {
            let scale = f64::from(longest) / f64::from(width.max(height));
            [width, height].map(|side| ((f64::from(side) * scale).round() as u32).max(1))
        };
        let longest = longest.min(width.max(height)).clamp(1, LARGEST);
        let [wide, high] = fit(longest);
        let attached = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let levels = longest.ilog2() + 1;
        let photo = self.texture("relief", (wide, high), levels, self.format, attached);
        let fine = fit(FINE);
        let size = (fine[0], fine[1]);
        let shared = self.reliefs();
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let place = Place::all(wide, high);
        self.draw(
            &mut self::onto(&mut encoder, &level(&photo, 0)),
            print,
            edit,
            place,
        );
        self.shrink(&mut encoder, &photo, &shared.shrinker);
        let photo = photo.create_view(&Default::default());
        let edged = self.refined(&mut encoder, &photo, depth, size);
        let wider = self.carved(&mut encoder, &shared.spread, &photo, &edged, size);
        let wider = wider.create_view(&Default::default());
        self.gpu.queue.submit([encoder.finish()]);
        Ok(Relief {
            seats: [(); SEATS].map(|()| {
                let settings = self.sight();
                let bind = self.sight_bind(&settings, &photo, &wider);
                (settings, bind)
            }),
            step: 1.0 / FINE as f32,
            longest,
        })
    }

    /// Depths with the edges that the photo has.
    pub(crate) fn refined(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        photo: &wgpu::TextureView,
        depth: &Depth,
        size: (u32, u32),
    ) -> wgpu::Texture {
        let coarse = (depth.width, depth.height);
        let usage = wgpu::TextureUsages::empty();
        let coarse = self.texture("coarse depths", coarse, 1, DEPTHS, usage);
        let values: Vec<f16> = depth.near.iter().map(|v| f16::from_f32(*v)).collect();
        self.write(&coarse, bytemuck::cast_slice(&values));
        self.carved(encoder, &self.reliefs().refine, photo, &coarse, size)
    }

    /// Depths of this size, made from others by one of the two shaders for that.
    fn carved(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        photo: &wgpu::TextureView,
        from: &wgpu::Texture,
        size: (u32, u32),
    ) -> wgpu::Texture {
        let settings = self.sight();
        let seen = Seen {
            place: [0.0, 0.0, size.0 as f32, size.1 as f32],
            ..Zeroable::zeroed()
        };
        let bytes = bytemuck::bytes_of(&seen);
        self.gpu.queue.write_buffer(&settings, 0, bytes);
        let attached = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let to = self.texture("depths", size, 1, DEPTHS, attached);
        let from = from.create_view(&Default::default());
        let bind = self.sight_bind(&settings, photo, &from);
        let mut pass = onto(encoder, &level(&to, 0));
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        to
    }

    pub(crate) fn sight_layout(&self) -> &wgpu::BindGroupLayout {
        &self.reliefs().layout
    }

    fn sight(&self) -> wgpu::Buffer {
        self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sight"),
            size: size_of::<Seen>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Settings, a photo and its depths, for any shader that needs these.
    pub(crate) fn sight_bind(
        &self,
        settings: &wgpu::Buffer,
        photo: &wgpu::TextureView,
        depths: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let resources = [
            settings.as_entire_binding(),
            wgpu::BindingResource::Sampler(&self.sampler),
            wgpu::BindingResource::TextureView(photo),
            wgpu::BindingResource::TextureView(depths),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        let layout = &self.reliefs().layout;
        self.gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("relief"),
                layout,
                entries: &entries,
            })
    }

    /// Draws it in its place, as [`draw`](Self::draw) would, but seen from somewhere else.
    /// If it's drawn more than once in a pass, each time needs another `seat`. It isn't
    /// turned or round.
    pub fn draw_relief(
        &self,
        pass: &mut wgpu::RenderPass,
        relief: &Relief,
        seat: usize,
        place: Place,
        view: View,
    ) {
        let seen = Seen {
            place: [place.x, place.y, place.width, place.height],
            aside: view.aside,
            closer: view.closer,
            pivot: view.pivot,
            part: place.part,
            step: relief.step,
            turn: view.turn,
            around: view.around,
            thick: view.thick,
            framed: view.framed,
            rim: view.rim,
            spare: [0.0; 3],
        };
        let (settings, bind) = &relief.seats[seat % SEATS];
        let bytes = bytemuck::bytes_of(&seen);
        self.gpu.queue.write_buffer(settings, 0, bytes);
        pass.set_pipeline(&self.reliefs().relief);
        pass.set_bind_group(0, bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// A pipeline whose shader covers all of its target, and has settings, a sampler, and two
/// pictures.
pub(crate) fn fullscreen(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    entry: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(entry),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn onto<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("relief"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_parses() {
        let source = include_str!("relief.wgsl");
        if let Err(error) = wgpu::naga::front::wgsl::parse_str(source) {
            panic!("{}", error.emit_to_string(source));
        }
    }

    #[test]
    fn depths_go_from_far_to_near() {
        let values: Vec<f32> = (0..1000).map(|v| v as f32 * 3.0 + 50.0).collect();
        let depth = Depth::new((100, 10), values).unwrap();
        assert_eq!((depth.near[0], depth.near[999]), (0.0, 1.0));
        assert!((depth.at((0.0, 0.5)) - 0.5).abs() < 0.02);
        assert_eq!(depth.at((7.0, 7.0)), 1.0);
        assert!(Depth::new((3, 3), vec![1.0; 8]).is_none());
        // Without any difference, all of it is as far.
        let flat = Depth::new((2, 2), vec![4.0; 4]).unwrap();
        assert!(flat.near.iter().all(|near| *near == flat.near[0]));
    }
}
