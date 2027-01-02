//! Runs the shader. Loading an original is slow and can happen on any thread;
//! after that, every change to its edit is one draw call.

use crate::{
    Affine, Gpu, Pixels,
    base::Base,
    edit::{Edit, Slider},
    focus::{Blur, Haze, Sounded},
    globe::{DOME, FADE, GLASSES, Gaze, Glass, Globe, Kind, RIM},
    gpu::{Beamer, LARGEST, SURFACE, Surface},
    mix::Mixes,
    recipe::{self, Recipe, TABLE},
    relief::Reliefs,
};
use anyhow::{Result, ensure};
use bytemuck::{Pod, Zeroable};
use half::f16;
use std::sync::OnceLock;
use wgpu::util::{TextureBlitter, TextureBlitterBuilder};

pub(crate) const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// How many bytes to hand to the GPU at once.
const PIECE: usize = 4 << 20;
/// How soon a photo that's turned in space is read as one, and not as one that lies
/// flat: at one over this part of the way to the eye.
const STEEP: f32 = 16.0;

/// The shader's settings.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct Settings {
    right: [f32; 2],
    down: [f32; 2],
    origin: [f32; 2],
    original: [f32; 2],
    place: [f32; 4],
    viewport: [f32; 2],
    detail: f32,
    flags: u32,
    light: [[f32; 4]; 3],
    bend: f32,
    gain: f32,
    fill: f32,
    highlights: f32,
    shadows: f32,
    clarity: f32,
    saturation: f32,
    vibrance: f32,
    shadow_tint: [f32; 2],
    highlight_tint: [f32; 2],
    balance: f32,
    vignette: f32,
    grain: f32,
    part: f32,
    seen: [f32; 4],
    across: [f32; 3],
    round: f32,
    along: [f32; 3],
    soft: f32,
    eye: [f32; 2],
    back: f32,
    lit: f32,
    mirror: f32,
    steep: f32,
    globe: u32,
    behind: f32,
    gaze_right: [f32; 4],
    gaze_down: [f32; 4],
    gaze_ahead: [f32; 4],
    glasses: [[f32; 4]; 2],
}

impl Settings {
    pub fn new(original: (u32, u32), to: Affine, recipe: &Recipe, place: Place) -> Self {
        let (width, height) = (original.0 as f32, original.1 as f32);
        let step = |v: [f32; 2], pixels: f32| (v[0] * width).hypot(v[1] * height) / pixels;
        let [_, _, across, along] = place.seen;
        let scale = step(to.right, place.width / across).max(step(to.down, place.height / along));
        let get = |slider| recipe.values.get(slider);
        // The shader wants columns.
        let column = |c: usize| {
            [
                recipe.light[0][c],
                recipe.light[1][c],
                recipe.light[2][c],
                0.0,
            ]
        };
        let (sin, cos) = place.turn.sin_cos();
        let flat = Tilt {
            right: [cos, sin, 0.0],
            down: [-sin, cos, 0.0],
            ..Tilt::default()
        };
        let tilt = place.tilt.unwrap_or(flat);
        // In distances of the eye.
        let away = |[x, y, z]: [f32; 3]| [x, y, z / tilt.eye[2]];
        let (across, along) = (away(tilt.right), away(tilt.down));
        let back = tilt.back / tilt.eye[2];
        let slope = (across[2] * place.width).abs() + (along[2] * place.height).abs();
        let slope = slope / 2.0;
        // Straight edges are whole pixels, or as good as that.
        let is_soft = place.tilt.is_some() || place.turn != 0.0 || place.round > 0.0;
        Self {
            right: to.right,
            down: to.down,
            origin: to.origin,
            original: [width, height],
            place: [place.x, place.y, place.width, place.height],
            viewport: [place.target.0 as f32, place.target.1 as f32],
            detail: scale.max(1e-6).log2(),
            flags: recipe.flags,
            light: [0, 1, 2].map(column),
            bend: recipe.bend,
            gain: recipe.gain,
            fill: get(Slider::FILL_LIGHT),
            highlights: get(Slider::HIGHLIGHTS),
            shadows: get(Slider::SHADOWS),
            clarity: get(Slider::CLARITY),
            saturation: get(Slider::SATURATION),
            vibrance: get(Slider::VIBRANCE),
            shadow_tint: recipe.shadow_tint,
            highlight_tint: recipe.highlight_tint,
            balance: recipe.balance,
            vignette: get(Slider::VIGNETTE),
            grain: get(Slider::GRAIN),
            part: place.part,
            seen: place.seen,
            across,
            round: place.round,
            along,
            soft: is_soft as u32 as f32 * (1.0 + back + slope).max(1.0),
            eye: [tilt.eye[0], tilt.eye[1]],
            back,
            lit: tilt.light,
            mirror: tilt.mirror,
            steep: (STEEP * (back.abs() + slope)).min(1.0),
            globe: 0,
            behind: 0.0,
            gaze_right: [0.0; 4],
            gaze_down: [0.0; 4],
            gaze_ahead: [0.0; 4],
            glasses: [[0.0; 4]; 2],
        }
    }

    fn needs(&self) -> Needs {
        match self {
            Self { globe: 1.., .. } => Needs::Globes,
            _ if self.steep > 0.0 || self.mirror > 0.0 => Needs::Turns,
            _ if self.flags != 0 => Needs::Edits,
            _ => Needs::Nothing,
        }
    }

    /// Looks around in a globe instead. The place is all of what's in view.
    fn look_around(&mut self, globe: &Globe, gaze: &Gaze) {
        let [_, _, width, height] = self.place;
        let nearest = width.min(height) / 2.0;
        let long = |axis: [f32; 3], pixels: f32| {
            let [x, y, z] = axis.map(|v| v * pixels / 2.0 / nearest * gaze.reach());
            [x, y, z, 0.0]
        };
        let [right, down, [x, y, z]] = globe.axes(gaze);
        self.globe = match globe.kind {
            Kind::Map => 1,
            Kind::Lenses => 2,
            Kind::Dome => 3,
        };
        self.behind = gaze.behind();
        self.gaze_right = long(right, width);
        self.gaze_down = long(down, height);
        self.gaze_ahead = [x, y, z, 0.0];
        let numbers = |glass: Glass| {
            let [x, y] = glass.middle;
            [x, y, glass.scale, glass.bend]
        };
        self.glasses = match globe.kind {
            Kind::Dome => [numbers(DOME), [RIM, FADE, 0.0, 0.0]],
            _ => GLASSES.map(numbers),
        };
        // In the middle. Both kinds have about as many pixels for each angle.
        let angle = gaze.reach() / nearest;
        self.detail = (self.original[0] / std::f32::consts::TAU * angle).log2();
    }
}

/// Where a photo goes on its target, in pixels. It may reach outside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub target: (u32, u32),
    /// At 1, the photo covers what's there. Below that, only this part of its
    /// light is added, so photos whose parts add up to 1 dissolve into each other.
    pub part: f32,
    /// What's seen of the photo: left, top, width and height, each from 0 to 1.
    pub seen: [f32; 4],
    /// Clockwise around its middle, in radians.
    pub turn: f32,
    /// The radius of its corners.
    pub round: f32,
    /// How it's turned in space, instead of only in the target. Its corners aren't
    /// round then.
    pub tilt: Option<Tilt>,
}

/// How a photo is turned in space around the middle of its place, and from where it's
/// seen. Distances are in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tilt {
    /// One pixel of the photo to the right, and one down: how far that is to the
    /// right, down, and away.
    pub right: [f32; 3],
    pub down: [f32; 3],
    /// How far its middle is behind the target.
    pub back: f32,
    /// The place in the target that the eye is in front of, and how far.
    pub eye: [f32; 3],
    /// How much light falls on it, from 0 to 1.
    pub light: f32,
    /// How much of its height is seen again below it, as if it stood on a shiny floor.
    pub mirror: f32,
}

impl Default for Tilt {
    fn default() -> Self {
        Self {
            right: [1.0, 0.0, 0.0],
            down: [0.0, 1.0, 0.0],
            back: 0.0,
            eye: [0.0, 0.0, 1.0],
            light: 1.0,
            mirror: 0.0,
        }
    }
}

impl Place {
    pub fn new([x, y, width, height]: [f32; 4], target: (u32, u32)) -> Self {
        Self {
            x,
            y,
            width,
            height,
            target,
            part: 1.0,
            seen: [0.0, 0.0, 1.0, 1.0],
            turn: 0.0,
            round: 0.0,
            tilt: None,
        }
    }

    /// Covers all of a target.
    pub fn all(width: u32, height: u32) -> Self {
        Self::new([0.0, 0.0, width as f32, height as f32], (width, height))
    }
}

/// Where pictures are drawn one after the other. See [`Developer::canvas`].
pub struct Canvas {
    texture: wgpu::Texture,
    /// What's on it, for everyone else.
    buffer: wgpu::Buffer,
    row: u32,
}

/// A photo on the GPU, before any edit.
pub struct Original {
    pub width: u32,
    pub height: u32,
    pub(crate) picture: wgpu::TextureView,
    pub(crate) surroundings: wgpu::TextureView,
    /// If somebody has said how near everything in it is, see [`Developer::sound`].
    pub(crate) sounded: Option<Sounded>,
    /// If it has everything around the camera.
    pub globe: Option<Globe>,
}

/// The picture of an [`Original`] that becomes another one again and again, for videos.
pub struct Moving {
    picture: wgpu::Texture,
    shrinker: TextureBlitter,
    beamer: Beamer,
}

/// One photo with one edit, ready to draw.
pub struct Print {
    settings: wgpu::Buffer,
    tables: wgpu::Texture,
    bind: wgpu::BindGroup,
    original: (u32, u32),
    /// What it was made from, and what's blurred of that, if it has to be.
    picture: wgpu::TextureView,
    surroundings: wgpu::TextureView,
    sounded: Option<Sounded>,
    haze: Option<Haze>,
    drawn: Option<(Edit, Recipe)>,
}

/// What a photo needs to be drawn. Each has all of those before it, and a pipeline of its
/// own: without a graphics card, or with Windows' compiler, a photo would also take the time
/// for what it doesn't need.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Needs {
    Nothing,
    Edits,
    /// It's turned in space, or seen again on the floor.
    Turns,
    Globes,
}

impl Needs {
    const ALL: [Self; 4] = [Self::Nothing, Self::Edits, Self::Turns, Self::Globes];
}

pub struct Developer {
    pub(crate) gpu: Gpu,
    pub(crate) shader: wgpu::ShaderModule,
    pub(crate) sampler: wgpu::Sampler,
    /// For photos that are turned in space.
    steep_sampler: wgpu::Sampler,
    /// For those that go on at the other side.
    round_sampler: wgpu::Sampler,
    pub(crate) format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    /// In the order of [`Needs::ALL`]. See [`Developer::warm_up`].
    pipelines: [OnceLock<wgpu::RenderPipeline>; Needs::ALL.len()],
    shrinker: TextureBlitter,
    pub(crate) mixes: Mixes,
    pub(crate) reliefs: Reliefs,
    pub(crate) blur: Blur,
    /// For photos of which nothing is blurred.
    pub(crate) no_haze: wgpu::TextureView,
}

/// A pipeline whose shader makes strips that cover what's there.
pub(crate) fn covering(
    device: &wgpu::Device,
    label: &str,
    shader: &wgpu::ShaderModule,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    covering_with(device, label, (shader, &[]), None, format)
}

/// The same with values for the shader's constants, and a layout that doesn't depend on those.
fn covering_with(
    device: &wgpu::Device,
    label: &str,
    (shader, constants): (&wgpu::ShaderModule, &[(&str, f64)]),
    layout: Option<&wgpu::PipelineLayout>,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fragment"),
            compilation_options: wgpu::PipelineCompilationOptions {
                constants,
                ..Default::default()
            },
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

pub(crate) fn shrinker(device: &wgpu::Device, format: wgpu::TextureFormat) -> TextureBlitter {
    TextureBlitterBuilder::new(device, format)
        .sample_type(wgpu::FilterMode::Linear)
        .build()
}

/// What [`Developer::bind`] binds to draw.
fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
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
    let entries = [
        (0, settings),
        (1, sampler),
        (2, picture),
        (3, picture),
        (4, picture),
        (6, sampler),
        (7, sampler),
        (8, picture),
    ];
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("develop"),
        entries: &entries.map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty,
            count: None,
        }),
    })
}

impl Developer {
    /// For drawing to targets of one format, which must convert to sRGB's curve.
    pub fn new(gpu: &Gpu, format: wgpu::TextureFormat) -> Self {
        assert!(format != format.remove_srgb_suffix());
        let device = &gpu.device;
        let shader = device.create_shader_module(wgpu::include_wgsl!("develop.wgsl"));
        let sampler = |anisotropy_clamp: u16, address_mode_u: wgpu::AddressMode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                anisotropy_clamp,
                ..Default::default()
            })
        };
        let no_haze = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("no haze"),
            size: Default::default(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let developer = Self {
            gpu: gpu.clone(),
            shader,
            sampler: sampler(1, wgpu::AddressMode::ClampToEdge),
            steep_sampler: sampler(16, wgpu::AddressMode::ClampToEdge),
            round_sampler: sampler(16, wgpu::AddressMode::Repeat),
            format,
            layout: layout(device),
            pipelines: Default::default(),
            shrinker: shrinker(device, FORMAT),
            mixes: Mixes::default(),
            reliefs: Reliefs::default(),
            blur: Blur::default(),
            no_haze: no_haze.create_view(&Default::default()),
        };
        developer.pipeline(Needs::Nothing);
        developer
    }

    /// Gets the shaders ready for all that photos may need, which takes more than a second
    /// on Windows. Any thread can do that ahead.
    pub fn warm_up(&self) {
        for needs in Needs::ALL {
            self.pipeline(needs);
        }
    }

    fn pipeline(&self, needs: Needs) -> &wgpu::RenderPipeline {
        self.pipelines[needs as usize].get_or_init(|| {
            let device = &self.gpu.device;
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("develop"),
                bind_group_layouts: &[Some(&self.layout)],
                immediate_size: 0,
            });
            let has = |what: Needs| (needs as usize >= what as usize) as u32 as f64;
            let constants = [
                ("EDITS", has(Needs::Edits)),
                ("TURNS", has(Needs::Turns)),
                ("GLOBES", has(Needs::Globes)),
            ];
            let shader = (&self.shader, &constants[..]);
            covering_with(device, "develop", shader, Some(&layout), self.format)
        })
    }

    pub fn gpu(&self) -> &Gpu {
        &self.gpu
    }

    /// Prepares a photo. Takes tens of milliseconds for a large one.
    pub fn load(&self, pixels: &Pixels) -> Result<Original> {
        let (width, height) = (pixels.width, pixels.height);
        let picture = self.leveled((width, height), FORMAT)?;
        let base = Base::new(pixels);
        self.write(&picture, &pixels.rgba);
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.shrink(&mut encoder, &picture, &self.shrinker);
        self.gpu.queue.submit([encoder.finish()]);
        let surroundings = self.texture(
            "surroundings",
            (base.width, base.height),
            1,
            wgpu::TextureFormat::Rg16Float,
            wgpu::TextureUsages::empty(),
        );
        let values: Vec<f16> = base
            .values
            .as_flattened()
            .iter()
            .map(|&v| f16::from_f32(v))
            .collect();
        self.write(&surroundings, bytemuck::cast_slice(&values));
        Ok(Original {
            width,
            height,
            picture: picture.create_view(&Default::default()),
            surroundings: surroundings.create_view(&Default::default()),
            sounded: None,
            globe: Globe::of(pixels),
        })
    }

    /// Makes room for the pictures of a video, which all have this size. It's black until
    /// there's one. Some edits take a look at all of a picture first. That's too much for
    /// each one of a video, but the photo it belongs to can stand in for them.
    pub fn moving(&self, size: (u32, u32), photo: Option<&Original>) -> Result<(Moving, Original)> {
        let picture = self.leveled(size, SURFACE)?;
        let none = || {
            let none = self.texture(
                "no surroundings",
                (1, 1),
                1,
                wgpu::TextureFormat::Rg16Float,
                wgpu::TextureUsages::empty(),
            );
            none.create_view(&Default::default())
        };
        let original = Original {
            width: size.0,
            height: size.1,
            picture: picture.create_view(&Default::default()),
            surroundings: photo.map_or_else(none, |photo| photo.surroundings.clone()),
            sounded: None,
            globe: None,
        };
        let moving = Moving {
            picture,
            shrinker: shrinker(&self.gpu.device, SURFACE),
            beamer: Beamer::new(&self.gpu),
        };
        Ok((moving, original))
    }

    /// Shows the next picture of a video. Nothing waits for it.
    pub fn show(&self, moving: &Moving, surface: Surface) -> Result<()> {
        let to = &moving.picture;
        // All at once, as somebody else may draw it between two steps.
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        moving.beamer.show(&self.gpu, &mut encoder, surface, to)?;
        self.shrink(&mut encoder, to, &moving.shrinker);
        self.gpu.queue.submit([encoder.finish()]);
        Ok(())
    }

    /// A texture that also has room for smaller versions of what's in it.
    fn leveled(
        &self,
        (width, height): (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<wgpu::Texture> {
        ensure!(
            width > 0 && height > 0 && width.max(height) <= LARGEST,
            "photos of {width} x {height} pixels can't be edited"
        );
        Ok(self.texture(
            "original",
            (width, height),
            width.max(height).ilog2() + 1,
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        ))
    }

    /// Makes those smaller versions.
    pub(crate) fn shrink(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        picture: &wgpu::Texture,
        shrinker: &TextureBlitter,
    ) {
        let level = |level: u32| {
            picture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        for next in 1..picture.mip_level_count() {
            shrinker.copy(&self.gpu.device, encoder, &level(next - 1), &level(next));
        }
    }

    pub(crate) fn texture(
        &self,
        label: &str,
        (width, height): (u32, u32),
        levels: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> wgpu::Texture {
        self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// Goes a few megabytes at a time. The queue is locked meanwhile, and another
    /// thread may want to draw a frame.
    pub(crate) fn write(&self, texture: &wgpu::Texture, data: &[u8]) {
        let size = texture.size();
        let row = data.len() / size.height as usize;
        let rows = (PIECE / row).max(1);
        for (i, piece) in data.chunks(rows * row).enumerate() {
            let mut to = texture.as_image_copy();
            to.origin.y = (i * rows) as u32;
            self.gpu.queue.write_texture(
                to,
                piece,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    height: (piece.len() / row) as u32,
                    ..size
                },
            );
        }
    }

    /// Puts a photo and room for an edit together.
    pub fn print(&self, original: &Original) -> Print {
        let settings = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("settings"),
            size: size_of::<Settings>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let tables = self.texture(
            "tables",
            (TABLE as u32, 2),
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::empty(),
        );
        let bind = self.bind(
            &self.layout,
            &settings,
            [&original.picture, &original.surroundings, &self.no_haze],
            &tables,
            None,
        );
        Print {
            settings,
            tables,
            bind,
            original: (original.width, original.height),
            picture: original.picture.clone(),
            surroundings: original.surroundings.clone(),
            sounded: original.sounded.clone(),
            haze: None,
            drawn: None,
        }
    }

    pub(crate) fn bind(
        &self,
        layout: &wgpu::BindGroupLayout,
        settings: &wgpu::Buffer,
        [picture, surroundings, haze]: [&wgpu::TextureView; 3],
        tables: &wgpu::Texture,
        counts: Option<&wgpu::Buffer>,
    ) -> wgpu::BindGroup {
        let tables = tables.create_view(&Default::default());
        let resources = [
            Some(settings.as_entire_binding()),
            Some(wgpu::BindingResource::Sampler(&self.sampler)),
            Some(wgpu::BindingResource::TextureView(picture)),
            Some(wgpu::BindingResource::TextureView(surroundings)),
            Some(wgpu::BindingResource::TextureView(&tables)),
            counts.map(|counts| counts.as_entire_binding()),
            // Nothing is counted while it's turned.
            (counts.is_none()).then_some(wgpu::BindingResource::Sampler(&self.steep_sampler)),
            (counts.is_none()).then_some(wgpu::BindingResource::Sampler(&self.round_sampler)),
            (counts.is_none()).then_some(wgpu::BindingResource::TextureView(haze)),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .filter_map(|(binding, resource)| {
                Some(wgpu::BindGroupEntry {
                    binding,
                    resource: resource?,
                })
            })
            .collect();
        self.gpu
            .device
            .create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("develop"),
                layout,
                entries: &entries,
            })
    }

    /// Draws a photo. What was there before is covered, unless only a part of the
    /// photo is there.
    pub fn draw(&self, pass: &mut wgpu::RenderPass, print: &mut Print, edit: &Edit, place: Place) {
        let area = edit.frame.to_original(print.original);
        self.draw_area(pass, print, edit, area, place);
    }

    /// Draws an area of a photo instead of what's inside its frame. Where there
    /// is no photo, nothing is drawn.
    pub fn draw_area(
        &self,
        pass: &mut wgpu::RenderPass,
        print: &mut Print,
        edit: &Edit,
        area: Affine,
        place: Place,
    ) {
        let original = print.original;
        let hazy = self.make_hazy(print, edit);
        let recipe = print.update(&self.gpu.queue, edit);
        let mut settings = Settings::new(original, area, recipe, place);
        if !hazy {
            settings.flags &= !recipe::HAZE;
        }
        self.draw_with(pass, print, &settings, settings.needs());
    }

    /// Draws what somebody sees who looks around in a photo, whatever its frame is. It
    /// covers as much as `place.part` says.
    pub fn draw_around(
        &self,
        pass: &mut wgpu::RenderPass,
        print: &mut Print,
        edit: &Edit,
        (globe, gaze): (&Globe, &Gaze),
        place: Place,
    ) {
        let original = print.original;
        let all = Affine {
            right: [1.0, 0.0],
            down: [0.0, 1.0],
            origin: [0.0; 2],
        };
        let recipe = print.update(&self.gpu.queue, edit);
        let mut settings = Settings::new(original, all, recipe, place);
        settings.look_around(globe, gaze);
        settings.flags &= !recipe::HAZE;
        self.draw_with(pass, print, &settings, settings.needs());
    }

    /// Blurs what isn't in focus, if there's any. Returns whether there is.
    fn make_hazy(&self, print: &mut Print, edit: &Edit) -> bool {
        let values = &print.update(&self.gpu.queue, edit).values;
        let (blur, focus) = (values.get(Slider::BLUR), values.get(Slider::FOCUS));
        let Some(sounded) = print.sounded.as_ref().filter(|_| blur > 0.0) else {
            return false;
        };
        let haze = print.haze.get_or_insert_with(|| {
            let haze = self.haze(&print.picture, sounded);
            print.bind = self.bind(
                &self.layout,
                &print.settings,
                [&print.picture, &print.surroundings, &haze.picture],
                &print.tables,
                None,
            );
            haze
        });
        self.blur(haze, sounded, (blur, focus), print.original.0);
        true
    }

    fn draw_with(
        &self,
        pass: &mut wgpu::RenderPass,
        print: &Print,
        settings: &Settings,
        needs: Needs,
    ) {
        self.gpu
            .queue
            .write_buffer(&print.settings, 0, bytemuck::bytes_of(settings));
        pass.set_pipeline(self.pipeline(needs));
        pass.set_bind_group(0, &print.bind, &[]);
        pass.draw(0..4, 0..1);
    }

    /// Develops a photo into a new picture, and waits for it. Only for
    /// developers made for `Rgba8UnormSrgb`.
    pub fn develop(&self, original: &Original, edit: &Edit, size: (u32, u32)) -> Result<Pixels> {
        let mut print = self.print(original);
        let place = Place::all(size.0, size.1);
        self.picture(size, |pass| self.draw(pass, &mut print, edit, place))
    }

    /// Makes a new picture of what's drawn on black, and waits for it. Only for the same
    /// developers.
    pub fn picture(
        &self,
        size: (u32, u32),
        draw: impl FnOnce(&mut wgpu::RenderPass),
    ) -> Result<Pixels> {
        let canvas = self.canvas(size)?;
        self.draw_on(&canvas, draw, |bytes, row| pixels(size, bytes, row))
    }

    /// Something to draw pictures on, one after the other.
    pub fn canvas(&self, size: (u32, u32)) -> Result<Canvas> {
        let texture = self.target(size)?;
        let (buffer, row) = self.tray(size);
        Ok(Canvas {
            texture,
            buffer,
            row,
        })
    }

    /// Draws a picture on black, and waits for it. `take` gets its pixels, in the format
    /// of this developer, and the number of bytes from one line to the next.
    pub fn draw_on<T>(
        &self,
        canvas: &Canvas,
        draw: impl FnOnce(&mut wgpu::RenderPass),
        take: impl FnOnce(&[u8], usize) -> T,
    ) -> Result<T> {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        {
            let target = canvas.texture.create_view(&Default::default());
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            draw(&mut pass);
        }
        self.fetch(encoder, &canvas.texture, (&canvas.buffer, canvas.row), take)
    }

    /// Something to draw a new picture on.
    pub(crate) fn target(&self, size: (u32, u32)) -> Result<wgpu::Texture> {
        let (width, height) = size;
        ensure!(
            width > 0 && height > 0 && width.max(height) <= LARGEST,
            "bad size"
        );
        Ok(self.texture(
            "developed",
            size,
            1,
            self.format,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ))
    }

    /// Waits for what's drawn on it.
    pub(crate) fn read(&self, texture: &wgpu::Texture) -> Result<Pixels> {
        let size = (texture.width(), texture.height());
        let encoder = self.gpu.device.create_command_encoder(&Default::default());
        let (buffer, row) = self.tray(size);
        self.fetch(encoder, texture, (&buffer, row), |bytes, row| {
            pixels(size, bytes, row)
        })
    }

    /// Room for a picture that comes back from the GPU, and the bytes in one line.
    fn tray(&self, (width, height): (u32, u32)) -> (wgpu::Buffer, u32) {
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("developed"),
            size: row as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        (buffer, row)
    }

    /// Does what's in the encoder and brings back what's on the texture then.
    fn fetch<T>(
        &self,
        mut encoder: wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        (buffer, row): (&wgpu::Buffer, u32),
        take: impl FnOnce(&[u8], usize) -> T,
    ) -> Result<T> {
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        let submitted = self.gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.gpu.device.poll(wgpu::PollType::Wait {
            submission_index: submitted,
            timeout: None,
        })?;
        let mapped = buffer.slice(..).get_mapped_range()?;
        let taken = take(&mapped, row as usize);
        drop(mapped);
        buffer.unmap();
        Ok(taken)
    }
}

/// Without what's between the lines.
fn pixels((width, height): (u32, u32), bytes: &[u8], row: usize) -> Pixels {
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for line in bytes.chunks(row) {
        rgba.extend_from_slice(&line[..width as usize * 4]);
    }
    Pixels {
        width,
        height,
        rgba,
    }
}

impl Print {
    /// The size of the photo before any edit.
    pub(crate) fn original(&self) -> (u32, u32) {
        self.original
    }

    /// Sends the tables of an edit, unless they're there already.
    fn update(&mut self, queue: &wgpu::Queue, edit: &Edit) -> &Recipe {
        let same =
            |drawn: &(Edit, Recipe)| drawn.0.adjust == edit.adjust && drawn.0.look == edit.look;
        if !self.drawn.as_ref().is_some_and(same) {
            let recipe = Recipe::new(edit);
            if self
                .drawn
                .as_ref()
                .is_none_or(|d| d.1.tables != recipe.tables)
            {
                send_tables(queue, &self.tables, &recipe);
            }
            self.drawn = Some((edit.clone(), recipe));
        }
        &self.drawn.as_ref().expect("just set").1
    }
}

pub(crate) fn send_tables(queue: &wgpu::Queue, to: &wgpu::Texture, recipe: &Recipe) {
    let entries = recipe.tables.as_flattened();
    queue.write_texture(
        to.as_image_copy(),
        bytemuck::cast_slice(entries),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(TABLE as u32 * 8),
            rows_per_image: None,
        },
        to.size(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_parses() {
        let source = include_str!("develop.wgsl");
        if let Err(error) = wgpu::naga::front::wgsl::parse_str(source) {
            panic!("{}", error.emit_to_string(source));
        }
    }

    #[test]
    fn what_a_photo_does_not_need_changes_nothing() {
        let gpu = Gpu::new().unwrap();
        let developer = Developer::new(&gpu, wgpu::TextureFormat::Rgba8UnormSrgb);
        developer.warm_up();
        let photo = Pixels::from_fn(60, 40, |x, y| [(x * 4) as u8, (y * 6) as u8, 90]);
        let original = developer.load(&photo).unwrap();
        let print = developer.print(&original);
        let edit = Edit::default();
        let area = edit.frame.to_original((60, 40));
        // Larger, as large, a bit smaller, and much smaller.
        for size in [(150, 100), (60, 40), (51, 34), (24, 16)] {
            let place = Place::all(size.0, size.1);
            let settings = Settings::new((60, 40), area, &Recipe::new(&edit), place);
            assert_eq!(settings.needs(), Needs::Nothing);
            let drawn = Needs::ALL.map(|needs| {
                let draw = |pass: &mut wgpu::RenderPass| {
                    developer.draw_with(pass, &print, &settings, needs);
                };
                developer.picture(size, draw).unwrap().rgba
            });
            assert!(drawn[0].iter().any(|&value| value > 200));
            for (needs, other) in Needs::ALL.iter().zip(&drawn) {
                let far = other.iter().zip(&drawn[0]).map(|(a, b)| a.abs_diff(*b));
                assert!(far.max() <= Some(1), "{needs:?} {size:?}");
            }
        }
    }
}
