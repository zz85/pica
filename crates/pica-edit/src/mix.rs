//! How one picture becomes the next, for slideshows. Both are drawn first, each on a plate
//! of its own, and then a shader makes one of them.

use crate::{Developer, Place, Print, edit::Edit};
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use std::sync::OnceLock;
use wgpu::util::{TextureBlitter, TextureBlitterBuilder};

/// From one picture to the next. Those from [`BookFlip`](Self::BookFlip) on are from
/// <https://gl-transitions.com>, see `LICENSE-gl-transitions`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mix {
    /// One dissolves into the other.
    Plain,
    Rise,
    Bloom,
    Sweep,
    Melt,
    Liquid,
    FlutedGlass,
    Stretch,
    BookFlip,
    CardSwipe,
    Clothesline,
    DominoFall,
    EchoSlide,
    Gliders,
    GridFlip,
    Multitude,
    Photocopy,
    RainbowLanes,
    RibbonTwist,
    SnakeBlocks,
}

impl Mix {
    /// Without the plain one.
    pub const ALL: [Self; 19] = [
        Self::Rise,
        Self::Bloom,
        Self::Sweep,
        Self::Melt,
        Self::Liquid,
        Self::FlutedGlass,
        Self::Stretch,
        Self::BookFlip,
        Self::CardSwipe,
        Self::Clothesline,
        Self::DominoFall,
        Self::EchoSlide,
        Self::Gliders,
        Self::GridFlip,
        Self::Multitude,
        Self::Photocopy,
        Self::RainbowLanes,
        Self::RibbonTwist,
        Self::SnakeBlocks,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Plain => "Dissolve",
            Self::Rise => "Rise",
            Self::Bloom => "Bloom",
            Self::Sweep => "Sweep",
            Self::Melt => "Melt",
            Self::Liquid => "Liquid",
            Self::FlutedGlass => "Fluted Glass",
            Self::Stretch => "Stretch",
            Self::BookFlip => "Book",
            Self::CardSwipe => "Cards",
            Self::Clothesline => "Clothesline",
            Self::DominoFall => "Dominoes",
            Self::EchoSlide => "Echo",
            Self::Gliders => "Gliders",
            Self::GridFlip => "Tiles",
            Self::Multitude => "Multitude",
            Self::Photocopy => "Photocopy",
            Self::RainbowLanes => "Rainbow",
            Self::RibbonTwist => "Ribbon",
            Self::SnakeBlocks => "Snake",
        }
    }

    /// How long it takes to see what happens, in seconds.
    pub fn seconds(self) -> f64 {
        match self {
            Self::Plain => 1.0,
            Self::CardSwipe | Self::EchoSlide | Self::Stretch => 1.2,
            Self::Rise | Self::Sweep | Self::Melt | Self::FlutedGlass | Self::SnakeBlocks => 1.4,
            Self::Bloom | Self::Liquid | Self::BookFlip | Self::RibbonTwist => 1.5,
            Self::DominoFall | Self::GridFlip | Self::Photocopy | Self::RainbowLanes => 1.6,
            Self::Clothesline | Self::Gliders | Self::Multitude => 1.8,
        }
    }

    /// What the shader calls it.
    fn entry(self) -> &'static str {
        match self {
            Self::Plain => "fade",
            Self::Rise => "rise",
            Self::Bloom => "bloom",
            Self::Sweep => "sweep",
            Self::Melt => "melt",
            Self::Liquid => "liquid",
            Self::FlutedGlass => "fluted_glass",
            Self::Stretch => "stretch",
            Self::BookFlip => "book_flip",
            Self::CardSwipe => "card_swipe",
            Self::Clothesline => "clothesline",
            Self::DominoFall => "domino_fall",
            Self::EchoSlide => "echo_slide",
            Self::Gliders => "gliders",
            Self::GridFlip => "grid_flip",
            Self::Multitude => "multitude",
            Self::Photocopy => "photocopy",
            Self::RainbowLanes => "rainbow_lanes",
            Self::RibbonTwist => "ribbon_twist",
            Self::SnakeBlocks => "snake_blocks",
        }
    }
}

/// How far a change is, and how it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mixed {
    pub mix: Mix,
    /// From 0 to 1, at an even pace.
    pub progress: f32,
    /// It goes back to the picture before.
    pub back: bool,
    /// What's left to chance comes from this.
    pub seed: f32,
    /// How much light there is on all of it, from 0 to 1.
    pub light: f32,
}

/// The shader's settings.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
struct Mixing {
    corner: [f32; 2],
    size: [f32; 2],
    progress: f32,
    ratio: f32,
    way: f32,
    seed: f32,
    light: f32,
    swing: f32,
    part: f32,
    spare: f32,
    hole: [f32; 4],
}

impl Mixing {
    /// `area` is where it goes on the target: left, top, width and height.
    fn new(mixed: Mixed, [x, y, width, height]: [f32; 4]) -> Self {
        Self {
            corner: [x, y],
            size: [width, height],
            progress: mixed.progress.clamp(0.0, 1.0),
            ratio: width / height,
            way: if mixed.back { -1.0 } else { 1.0 },
            seed: mixed.seed,
            light: mixed.light,
            swing: match mixed.mix {
                Mix::Clothesline => swing(mixed.progress),
                _ => 0.0,
            },
            part: 1.0,
            spare: 0.0,
            hole: [0.0; 4],
        }
    }
}

/// How far prints on a clothesline swing to the side: like a pendulum that's moved by the
/// line, behind it at first and ahead of it when it stops.
fn swing(progress: f32) -> f32 {
    const STEPS: usize = 32;
    const STEP: f32 = 1.0 / STEPS as f32;
    const PACE: f32 = 10.0;
    const DAMP: f32 = 0.28;
    let pushed = |p: f32| {
        let u = ((p - 0.1) / 0.76).clamp(0.0, 1.0);
        60.0 * u * (1.0 - u) * (1.0 - 2.0 * u) / (0.76 * 0.76)
    };
    let (mut x, mut v) = (0.0f32, 0.0f32);
    // The last step ends right here, so that every picture follows the same curve.
    for step in 0..STEPS {
        let from = step as f32 * STEP;
        let time = (progress - from).clamp(0.0, STEP);
        v += (pushed(from + 0.5 * time) - PACE * PACE * x - 2.0 * DAMP * PACE * v) * time;
        x += v * time;
    }
    let late = ((progress - 0.7) / 0.3).clamp(0.0, 1.0);
    x * (1.0 - late * late * (3.0 - 2.0 * late))
}

/// The shaders. Each takes a moment to get ready, so that's done ahead. See
/// [`Developer::warm`].
#[derive(Default)]
pub(crate) struct Mixes {
    shared: OnceLock<Shared>,
    /// In the order of [`Mix::ALL`], and then the plain one.
    pipelines: [OnceLock<wgpu::RenderPipeline>; Mix::ALL.len() + 1],
    backdrop: OnceLock<wgpu::RenderPipeline>,
}

struct Shared {
    shader: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipelines: wgpu::PipelineLayout,
    shrinker: TextureBlitter,
}

/// A picture that isn't on screen itself.
struct Plate {
    texture: wgpu::Texture,
    /// To draw on.
    target: wgpu::TextureView,
    /// To look at, in tone instead of light.
    seen: wgpu::TextureView,
}

/// What's there before and after a change.
pub struct Plates {
    size: (u32, u32),
    before: Plate,
    after: Plate,
    spare: Plate,
    settings: wgpu::Buffer,
    bind: wgpu::BindGroup,
    shown: Option<Mixed>,
}

impl Plates {
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The change is over, so there's nothing to [`keep`](Developer::keep).
    pub fn rest(&mut self) {
        self.shown = None;
    }
}

/// What's behind a photo that doesn't fill the screen: the photo, blurred and in less light.
pub struct Backdrop {
    settings: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

/// How many pixels a backdrop has on its shorter side.
const SMALL: f32 = 9.0;

fn pipeline(
    developer: &Developer,
    shared: &Shared,
    entry: &str,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let device = &developer.gpu.device;
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(entry),
        layout: Some(&shared.pipelines),
        vertex: wgpu::VertexState {
            module: &shared.shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shared.shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: developer.format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

impl Developer {
    fn mixes(&self) -> &Shared {
        self.mixes.shared.get_or_init(|| {
            let device = &self.gpu.device;
            let shader = device.create_shader_module(wgpu::include_wgsl!("mix.wgsl"));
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
                label: Some("mix"),
                entries: &[
                    entry(0, settings),
                    entry(1, sampler),
                    entry(2, picture),
                    entry(3, picture),
                ],
            });
            let pipelines = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("mix"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            Shared {
                shader,
                layout,
                pipelines,
                shrinker: TextureBlitterBuilder::new(device, self.format)
                    .sample_type(wgpu::FilterMode::Linear)
                    .build(),
            }
        })
    }

    fn mixer(&self, mix: Mix) -> &OnceLock<wgpu::RenderPipeline> {
        let at = Mix::ALL.iter().position(|known| *known == mix);
        &self.mixes.pipelines[at.unwrap_or(Mix::ALL.len())]
    }

    /// Gets the shader of a change ready, and the one for backdrops, which can take 0.1 s
    /// each the first time. Any thread can do that ahead.
    pub fn warm(&self, mix: Mix) {
        self.backdrops();
        self.ready(mix);
    }

    pub fn is_warm(&self, mix: Mix) -> bool {
        self.mixer(mix).get().is_some()
    }

    fn ready(&self, mix: Mix) -> &wgpu::RenderPipeline {
        let make = || pipeline(self, self.mixes(), mix.entry(), None);
        self.mixer(mix).get_or_init(make)
    }

    fn backdrops(&self) -> &wgpu::RenderPipeline {
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let make = || pipeline(self, self.mixes(), "backdrop", blend);
        self.mixes.backdrop.get_or_init(make)
    }

    /// Something to draw two pictures of this size on.
    pub fn plates(&self, size: (u32, u32)) -> Result<Plates> {
        let largest = self.gpu.device.limits().max_texture_dimension_2d;
        ensure!(
            size.0 > 0 && size.1 > 0 && size.0.max(size.1) <= largest,
            "bad size"
        );
        // Some changes look at it from far away.
        let levels = size.0.max(size.1).ilog2() + 1;
        let (before, spare) = (self.plate(size, levels), self.plate(size, levels));
        let after = self.plate(size, 1);
        let settings = self.mixing_settings();
        Ok(Plates {
            size,
            bind: self.mixing_bind(&settings, &before, &after),
            before,
            after,
            spare,
            settings,
            shown: None,
        })
    }

    fn plate(&self, (width, height): (u32, u32), levels: u32) -> Plate {
        let tone = self.format.remove_srgb_suffix();
        let texture = self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("plate"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[tone],
            texture_binding_view_dimension: None,
        });
        Plate {
            target: level(&texture, 0),
            seen: texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(tone),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            }),
            texture,
        }
    }

    fn mixing_settings(&self) -> wgpu::Buffer {
        self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mixing"),
            size: size_of::<Mixing>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn mixing_bind(
        &self,
        settings: &wgpu::Buffer,
        before: &Plate,
        after: &Plate,
    ) -> wgpu::BindGroup {
        let resources = [
            settings.as_entire_binding(),
            wgpu::BindingResource::Sampler(&self.sampler),
            wgpu::BindingResource::TextureView(&before.seen),
            wgpu::BindingResource::TextureView(&after.seen),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        self.gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mix"),
                layout: &self.mixes().layout,
                entries: &entries,
            })
    }

    /// Draws the picture from before a change, or the one from after it, on black. That's
    /// done when this returns, and so a print can be drawn again after it.
    pub fn fill(&self, plates: &Plates, after: bool, draw: impl FnOnce(&mut wgpu::RenderPass)) {
        let plate = if after { &plates.after } else { &plates.before };
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        draw(&mut on_black(&mut encoder, &plate.target));
        self.gpu.queue.submit([encoder.finish()]);
    }

    /// Says what [`draw_mixed`](Self::draw_mixed) is to draw, and where on its target: left,
    /// top, width and height.
    pub fn mix(&self, plates: &mut Plates, mixed: Mixed, area: [f32; 4]) {
        if mixed.mix == Mix::Multitude {
            let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
            let picture = &plates.before.texture;
            for next in 1..picture.mip_level_count() {
                let (from, to) = (level(picture, next - 1), level(picture, next));
                let shrinker = &self.mixes().shrinker;
                shrinker.copy(&self.gpu.device, &mut encoder, &from, &to);
            }
            self.gpu.queue.submit([encoder.finish()]);
        }
        self.settle(&plates.settings, &Mixing::new(mixed, area));
        plates.shown = Some(mixed);
    }

    fn settle(&self, settings: &wgpu::Buffer, mixing: &Mixing) {
        let bytes = bytemuck::bytes_of(mixing);
        self.gpu.queue.write_buffer(settings, 0, bytes);
    }

    /// Covers all that the pass can draw to.
    pub fn draw_mixed(&self, pass: &mut wgpu::RenderPass, plates: &Plates) {
        if let Some(mixed) = plates.shown {
            pass.set_pipeline(self.ready(mixed.mix));
            pass.set_bind_group(0, &plates.bind, &[]);
            pass.draw(0..3, 0..1);
        }
    }

    /// What was seen last is the picture from before the next change.
    pub fn keep(&self, plates: &mut Plates) {
        let Some(mixed) = plates.shown.take() else {
            return;
        };
        let (width, height) = plates.size;
        let all = [0.0, 0.0, width as f32, height as f32];
        let lit = Mixed {
            light: 1.0,
            ..mixed
        };
        self.settle(&plates.settings, &Mixing::new(lit, all));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        {
            let mut pass = on_black(&mut encoder, &plates.spare.target);
            pass.set_pipeline(self.ready(mixed.mix));
            pass.set_bind_group(0, &plates.bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.gpu.queue.submit([encoder.finish()]);
        std::mem::swap(&mut plates.before, &mut plates.spare);
        plates.bind = self.mixing_bind(&plates.settings, &plates.before, &plates.after);
    }

    /// Makes what's behind a photo on a screen of this shape, which is its width for each
    /// unit of height. The print can be drawn again after that.
    pub fn backdrop(&self, print: &mut Print, edit: &Edit, shape: f32) -> Backdrop {
        let size = [shape.max(1.0), (1.0 / shape).max(1.0)].map(|s| (s * SMALL).round().min(64.0));
        let plate = self.plate((size[0] as u32, size[1] as u32), 1);
        let (width, height) = edit.frame.size(print.original());
        let (width, height) = (width as f32, height as f32);
        // Each pixel isn't a square. What's outside of the screen isn't on it.
        let across = (width / height / shape).max(1.0);
        let down = (shape / (width / height)).max(1.0);
        let place = Place::new(
            [
                size[0] * (1.0 - across) / 2.0,
                size[1] * (1.0 - down) / 2.0,
                size[0] * across,
                size[1] * down,
            ],
            (size[0] as u32, size[1] as u32),
        );
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let mut pass = on_black(&mut encoder, &plate.target);
        self.draw(&mut pass, print, edit, place);
        drop(pass);
        self.gpu.queue.submit([encoder.finish()]);
        let settings = self.mixing_settings();
        Backdrop {
            bind: self.mixing_bind(&settings, &plate, &plate),
            settings,
        }
    }

    /// Draws it in an area, but not where the photo is going to be. Both are left, top,
    /// width and height. Like a photo, it only adds a part of its light if that's below 1.
    pub fn draw_backdrop(
        &self,
        pass: &mut wgpu::RenderPass,
        backdrop: &Backdrop,
        area: [f32; 4],
        [x, y, width, height]: [f32; 4],
        part: f32,
    ) {
        let plain = Mixed {
            mix: Mix::Plain,
            progress: 0.0,
            back: false,
            seed: 0.0,
            light: 1.0,
        };
        let mixing = Mixing {
            part,
            hole: [x, y, x + width, y + height],
            ..Mixing::new(plain, area)
        };
        self.settle(&backdrop.settings, &mixing);
        pass.set_pipeline(self.backdrops());
        pass.set_bind_group(0, &backdrop.bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn level(texture: &wgpu::Texture, level: u32) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        base_mip_level: level,
        mip_level_count: Some(1),
        ..Default::default()
    })
}

fn on_black<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("plate"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
        let source = include_str!("mix.wgsl");
        let module = wgpu::naga::front::wgsl::parse_str(source);
        let module = module.unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        for mix in Mix::ALL.into_iter().chain([Mix::Plain]) {
            let has = |name: &str| module.entry_points.iter().any(|entry| entry.name == name);
            assert!(has(mix.entry()), "{mix:?}");
        }
    }

    #[test]
    fn prints_on_a_line_swing_and_come_to_rest() {
        assert_eq!((swing(0.0), swing(1.0)), (0.0, 0.0));
        let all: Vec<f32> = (0..=100).map(|p| swing(p as f32 / 100.0)).collect();
        let far = all.iter().fold(0.0f32, |far, x| far.max(x.abs()));
        assert!((0.05..1.0).contains(&far), "{far}");
        assert!(all.iter().any(|x| *x > 0.0) && all.iter().any(|x| *x < 0.0));
    }
}
