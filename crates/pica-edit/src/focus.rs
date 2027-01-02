//! Blur for what isn't in focus, as a large lens would have it. That's made once for each
//! focus, smaller than the photo, and mixed in where the photo is developed.

use crate::{
    Depth, Developer, Original,
    mix::level,
    relief::{fullscreen, onto},
};
use bytemuck::{Pod, Zeroable};
use std::sync::OnceLock;

/// The longest side of what's blurred, in pixels. Nobody can see more in that.
const FINE: u32 = 1152;
/// How large the dots of what's farthest from the focus get, as a part of the longest side.
const MOST: f32 = 0.05;
const BLURRED: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// How near everything in a photo is before any edit, and how near what it's about is.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub depth: Depth,
    pub subject: f32,
}

/// The same on the graphics card, with the edges of the photo.
#[derive(Clone)]
pub(crate) struct Sounded {
    depths: wgpu::TextureView,
    size: (u32, u32),
    subject: f32,
}

/// What's blurred of a photo.
pub(crate) struct Haze {
    lens: wgpu::Buffer,
    bind: wgpu::BindGroup,
    pub picture: wgpu::TextureView,
    size: (u32, u32),
    /// The blur and the focus it was made for.
    made: Option<(f32, f32)>,
}

/// The shader's settings.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Lens {
    size: [f32; 2],
    focus: f32,
    most: f32,
    level: f32,
    spare: f32,
}

#[derive(Default)]
pub(crate) struct Blur(OnceLock<wgpu::RenderPipeline>);

impl Scene {
    /// How near is what's in focus: what the photo is about, or further to the back or to the
    /// front than that, from -1 to 1.
    pub fn focus(&self, focus: f32) -> f32 {
        focused(self.subject, focus)
    }

    /// Where the slider has to be for something this near to be in focus.
    pub fn slider(&self, near: f32) -> f32 {
        let (near, subject) = (near.clamp(0.0, 1.0), self.subject.clamp(0.0, 1.0));
        match near > subject {
            true => (near - subject) / (1.0 - subject),
            false => (near - subject) / subject.max(1e-3),
        }
    }
}

fn focused(subject: f32, focus: f32) -> f32 {
    let subject = subject.clamp(0.0, 1.0);
    match focus > 0.0 {
        true => subject + (1.0 - subject) * focus,
        false => subject + subject * focus,
    }
}

impl Original {
    /// Whether it's known how near everything in it is.
    pub fn is_sounded(&self) -> bool {
        self.sounded.is_some()
    }
}

impl Developer {
    /// Tells how near everything in a photo is, for what's drawn of it from now on. Prints
    /// that were made before don't know it.
    pub fn sound(&self, original: &mut Original, scene: &Scene) {
        let (width, height) = (original.width, original.height);
        let scale = (FINE as f32 / width.max(height) as f32).min(1.0);
        let fit = |side: u32| ((side as f32 * scale).round() as u32).max(1);
        let size = (fit(width), fit(height));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let depths = self.refined(&mut encoder, &original.picture, &scene.depth, size);
        self.gpu.queue.submit([encoder.finish()]);
        self.blurs();
        original.sounded = Some(Sounded {
            depths: depths.create_view(&Default::default()),
            size,
            subject: scene.subject,
        });
    }

    /// Gets the shaders ready. Any thread can do that ahead.
    pub fn warm_blur(&self) {
        self.blurs();
    }

    fn blurs(&self) -> &wgpu::RenderPipeline {
        self.blur.0.get_or_init(|| {
            let device = &self.gpu.device;
            let shader = device.create_shader_module(wgpu::include_wgsl!("focus.wgsl"));
            fullscreen(device, &shader, "blur", self.sight_layout(), BLURRED, None)
        })
    }

    /// Room for what's blurred of a photo.
    pub(crate) fn haze(&self, picture: &wgpu::TextureView, sounded: &Sounded) -> Haze {
        let lens = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lens"),
            size: size_of::<Lens>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let to = self.texture("haze", sounded.size, 1, BLURRED, usage);
        Haze {
            bind: self.sight_bind(&lens, picture, &sounded.depths),
            lens,
            picture: level(&to, 0),
            size: sounded.size,
            made: None,
        }
    }

    /// Blurs a photo, unless it has been done for the same blur and focus. That's there
    /// before anything that's drawn now.
    pub(crate) fn blur(
        &self,
        haze: &mut Haze,
        sounded: &Sounded,
        (blur, focus): (f32, f32),
        width: u32,
    ) {
        if haze.made == Some((blur, focus)) {
            return;
        }
        haze.made = Some((blur, focus));
        let size = [haze.size.0 as f32, haze.size.1 as f32];
        let lens = Lens {
            size,
            focus: focused(sounded.subject, focus),
            most: MOST * blur * size[0].max(size[1]),
            level: (width as f32 / size[0]).log2(),
            spare: 0.0,
        };
        let queue = &self.gpu.queue;
        queue.write_buffer(&haze.lens, 0, bytemuck::bytes_of(&lens));
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let mut pass = onto(&mut encoder, &haze.picture);
        pass.set_pipeline(self.blurs());
        pass.set_bind_group(0, &haze.bind, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        queue.submit([encoder.finish()]);
    }
}
