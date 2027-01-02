//! Counts how often each level occurs in a developed photo, a frame or two
//! behind what's on screen, so that nothing waits for it.

use crate::{
    develop::{Developer, Original, Place, Settings, send_tables},
    edit::Edit,
    recipe::{Recipe, TABLE},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const COUNTS: u64 = 2048 * 4;
/// Longest side of what's counted. Plenty for 256 levels.
const SIZE: u32 = 512;

/// Red, green, blue and luminance, from 0 to 1 relative to the fullest level.
#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    pub result: [Vec<f32>; 4],
    /// What goes into the curves.
    pub before_curves: [Vec<f32>; 4],
}

impl Histogram {
    fn new(counts: &[u32]) -> Self {
        let part = |first: usize| {
            let part = &counts[first * 256..(first + 4) * 256];
            // Black and white can tower over everything else.
            let inner = part.chunks(256).flat_map(|c| &c[2..254]);
            let most = inner.copied().max().unwrap_or(0).max(1) as f32;
            [0, 1, 2, 3].map(|c| {
                let levels = part[c * 256..(c + 1) * 256].iter();
                levels.map(|&n| (n as f32 / most).min(1.0)).collect()
            })
        };
        Self {
            result: part(0),
            before_curves: part(4),
        }
    }
}

pub struct Histogrammer {
    pipeline: wgpu::ComputePipeline,
    settings: wgpu::Buffer,
    tables: wgpu::Texture,
    counts: wgpu::Buffer,
    readable: wgpu::Buffer,
    /// Counting, and not read yet.
    busy: bool,
    ready: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Histogram>>>,
}

impl Histogrammer {
    pub fn new(developer: &Developer) -> Self {
        let device = &developer.gpu.device;
        let buffer = |label, size, usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as Use;
        Self {
            pipeline: device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("histogram"),
                layout: None,
                module: &developer.shader,
                entry_point: Some("histogram"),
                compilation_options: Default::default(),
                cache: None,
            }),
            settings: buffer(
                "settings",
                size_of::<Settings>() as u64,
                Use::UNIFORM | Use::COPY_DST,
            ),
            tables: device.create_texture(&wgpu::TextureDescriptor {
                label: Some("tables"),
                size: wgpu::Extent3d {
                    width: TABLE as u32,
                    height: 2,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }),
            counts: buffer(
                "counts",
                COUNTS,
                Use::STORAGE | Use::COPY_SRC | Use::COPY_DST,
            ),
            readable: buffer("readable counts", COUNTS, Use::MAP_READ | Use::COPY_DST),
            busy: false,
            ready: Arc::default(),
            latest: Arc::default(),
        }
    }

    /// Starts counting. Returns false if it's still busy with the last request,
    /// in which case it should be asked again later.
    pub fn count(&mut self, developer: &Developer, original: &Original, edit: &Edit) -> bool {
        if self.busy {
            return false;
        }
        let queue = &developer.gpu.queue;
        let recipe = Recipe::new(edit);
        let size = edit.frame.size((original.width, original.height));
        let scale = (SIZE as f32 / size.0.max(size.1) as f32).min(1.0);
        let shrunk = |length: u32| ((length as f32 * scale) as u32).max(1);
        let (width, height) = (shrunk(size.0), shrunk(size.1));
        let settings = Settings::new(
            (original.width, original.height),
            edit.frame.to_original((original.width, original.height)),
            &recipe,
            Place::all(width, height),
        );
        queue.write_buffer(&self.settings, 0, bytemuck::bytes_of(&settings));
        send_tables(queue, &self.tables, &recipe);
        let bind = developer.bind(
            &self.pipeline.get_bind_group_layout(0),
            &self.settings,
            // A blur only moves light around, which hardly changes how much there is of each.
            [
                &original.picture,
                &original.surroundings,
                &developer.no_haze,
            ],
            &self.tables,
            Some(&self.counts),
        );
        let mut encoder = developer
            .gpu
            .device
            .create_command_encoder(&Default::default());
        encoder.clear_buffer(&self.counts, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
        }
        encoder.copy_buffer_to_buffer(&self.counts, 0, &self.readable, 0, COUNTS);
        queue.submit([encoder.finish()]);
        self.busy = true;
        let (ready, latest, readable) = (
            self.ready.clone(),
            self.latest.clone(),
            self.readable.clone(),
        );
        self.readable
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                if mapped.is_ok()
                    && let Ok(bytes) = readable.slice(..).get_mapped_range()
                {
                    let histogram = Histogram::new(bytemuck::cast_slice(&bytes));
                    *latest.lock().unwrap() = Some(histogram);
                }
                ready.store(true, Ordering::Release);
            });
        true
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// The histogram asked for last, once it's there.
    pub fn take(&mut self, developer: &Developer) -> Option<Histogram> {
        if !self.busy {
            return None;
        }
        let _ = developer.gpu.device.poll(wgpu::PollType::Poll);
        if !self.ready.swap(false, Ordering::AcqRel) {
            return None;
        }
        self.readable.unmap();
        self.busy = false;
        self.latest.lock().unwrap().take()
    }
}
