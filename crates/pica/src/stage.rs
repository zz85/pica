//! What's behind the interface: the grid of photos, one photo, or something in
//! between.
//!
//! One native view fills the window, and GPUI draws its panels on top of it. The
//! grid and a photo share its surface, so a photo can grow out of the grid, and
//! nothing is resized when that happens.

use crate::{
    films::Films,
    making::{Making, Past},
    motion::{Glide, since},
    pictures::{Detail, Pictures, Want},
    player::Player,
    slides::{Phase, Slides},
    viewer::Viewer,
    watch::Watch,
    years,
};
use anyhow::{Context as _, Result};
use gpui::{App, NativeView, Pixels, Point, Size, Window};
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::NSView;
use objc2_quartz_core::CAMetalLayer;
use pica_edit::{
    Developer, Edit, Gpu, Histogram, Histogrammer,
    collage::{Design, Photo},
};
use pica_grid::{Area, BACKGROUND, FrameInfo, Grid, Strip, Style};
use pica_library::Library;
use std::{
    collections::HashMap,
    ptr::NonNull,
    sync::Arc,
    time::{Duration, Instant},
};

/// Sizes of what's around the photos, in points.
pub const TOOLBAR: f32 = 38.0;
pub const SIDEBAR: f32 = 220.0;
pub const PANEL: f32 = 292.0;
pub const STRIP: f32 = 68.0;
/// Around a photo that's being edited.
const MARGIN: f64 = 18.0;

pub struct Stage {
    pub grid: Grid,
    /// The photo that's open.
    pub viewer: Option<Viewer>,
    /// The panel with adjustments.
    pub panel: Glide,
    /// The strip of photos below an open one, which also comes with the panel.
    pub film: Glide,
    /// The photos in it, once the open one has come to rest above them.
    lit: Glide,
    pub histogram: Option<Arc<Histogram>>,
    /// The slideshow, while there is one.
    pub show: Option<Slides>,
    /// The videos in it.
    pub films: Films,
    /// The video that's open, once it was played.
    pub player: Option<Player>,
    /// Why a video can't go on.
    pub trouble: Option<String>,
    /// The collage that's being made.
    pub making: Option<Making>,
    /// What it can't use at the top of the window, in points. A camera is there.
    pub notch: f32,
    /// What the grid leaves free at the bottom, in points.
    pub tray: f32,
    pub pictures: Pictures,
    pub native: NativeView,
    pub info: FrameInfo,
    pub room: Room,
    /// When each recent frame was drawn, and how long that took in milliseconds.
    pub frames: Vec<(Instant, f64)>,
    pub watch: Watch,
    /// A photo that may be opened soon.
    likely: Option<u32>,
    /// The column in the middle of the strip.
    strip: f64,
    /// The stack whose shots rise from it, as its first photo and how many there are.
    tower: Option<(u32, usize)>,
    risen: Glide,
    /// How many of them have gone down to make room for others.
    past: f64,
    histogrammer: Histogrammer,
    recount: bool,
    ticked: Option<Instant>,
    /// The same for the slideshow, where some time can pass between frames.
    showed: Option<Instant>,
    /// Something moves on with the next frame.
    busy: bool,
    /// Draws into this, because the window may not be on a screen.
    #[cfg(feature = "shot")]
    pub offscreen: Option<wgpu::Texture>,
    developer: Arc<Developer>,
    gpu: Gpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    _layer: Retained<CAMetalLayer>,
}

/// Where everything is in the window, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub size: (u32, u32),
    /// Pixels per point.
    pub scale: f64,
    pub grid: Area,
    /// Where an open photo can be, and how much room to leave around it.
    pub photo: Area,
    pub margin: f64,
    pub strip: Area,
}

impl Room {
    /// `panel` and `film` are how much of the panel and the strip is there, from 0
    /// to 1. The strip of years isn't always, and the tray is as high as it's given.
    fn new(
        size: Size<Pixels>,
        scale: f32,
        (panel, film): (f32, f32),
        (years, tray): (bool, f32),
    ) -> Self {
        let scale = scale as f64;
        let (width, height) = (f32::from(size.width) as f64, f32::from(size.height) as f64);
        let area = |x: f64, y: f64, right: f64, bottom: f64| {
            let [x, y, right, bottom] = [x, y, right, bottom].map(|at| (at * scale).round());
            Area {
                x,
                y,
                width: (right - x).max(1.0),
                height: (bottom - y).max(1.0),
            }
        };
        let (top, panel) = (TOOLBAR as f64, panel as f64);
        let right = width - PANEL as f64 * panel;
        let strip = height - STRIP as f64 * film as f64;
        let edge = width - if years { years::WIDTH as f64 } else { 0.0 };
        Self {
            size: (
                (width * scale).round() as u32,
                (height * scale).round() as u32,
            ),
            scale,
            grid: area(SIDEBAR as f64, top, edge, height - tray as f64),
            photo: area(0.0, top, right, strip),
            margin: MARGIN * scale * panel,
            strip: area(0.0, strip, right, strip + STRIP as f64),
        }
    }
}

impl Stage {
    /// `ready` is called from another thread when there's something new to draw.
    pub fn new(
        library: &Library,
        ready: impl Fn() + Send + Sync + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<Self> {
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
        let native = unsafe { NativeView::new(NonNull::from(&*view).cast(), window, cx)? };

        let mut config = surface
            .get_default_config(&gpu.adapter, 1, 1)
            .context("this GPU can't draw to the window")?;
        config.format = wgpu::TextureFormat::Bgra8UnormSrgb;
        config.present_mode = wgpu::PresentMode::AutoVsync;
        // Pictures are stored in this color space.
        config.color_space = wgpu::SurfaceColorSpace::DisplayP3;
        let grid = Grid::new(
            &gpu,
            config.format,
            library.tiles().clone(),
            library.thumbs().clone(),
            library.marks().clone(),
            library.stats(),
            (1, 1, window.scale_factor() as f64),
        );
        let developer = Arc::new(Developer::new(&gpu, config.format));
        Ok(Self {
            grid,
            viewer: None,
            panel: Glide::new(0.18),
            film: Glide::new(0.18),
            lit: Glide::new(0.12),
            histogram: None,
            show: None,
            films: Films::default(),
            player: None,
            trouble: None,
            making: None,
            notch: 0.0,
            tray: 0.0,
            pictures: Pictures::new(&developer, library.stats(), library.opener(), ready),
            native,
            info: FrameInfo::default(),
            room: Room::default(),
            frames: Vec::new(),
            watch: Watch::new(library.stats().clone()),
            busy: false,
            likely: None,
            strip: 0.0,
            tower: None,
            risen: Glide::new(0.18),
            past: 0.0,
            histogrammer: Histogrammer::new(&developer),
            recount: false,
            ticked: None,
            showed: None,
            #[cfg(feature = "shot")]
            offscreen: None,
            developer,
            gpu,
            surface,
            config,
            _layer: layer,
        })
    }

    /// Shows one photo, or goes from one to another.
    pub fn view(&mut self, photo: u32, edit: Edit, nearby: Vec<u32>) {
        self.watch.open(photo);
        if self.player.as_ref().is_none_or(|p| p.photo != photo) {
            // The one that's left keeps its last picture until this one is there.
            self.player = None;
            self.pictures.rewind(photo);
        }
        let viewer = self
            .viewer
            .get_or_insert_with(|| Viewer::new(photo, edit.clone()));
        viewer.opened.go(true);
        viewer.photo = photo;
        viewer.nearby = nearby;
        viewer.edit = edit;
        self.recount = true;
    }

    /// Changes what is done to the open photo.
    pub fn show_edit(&mut self, edit: &Edit) {
        if let Some(viewer) = &mut self.viewer
            && viewer.edit != *edit
        {
            viewer.show_edit(edit);
            self.recount = true;
        }
    }

    /// Goes back to the grid.
    pub fn close(&mut self) {
        self.watch.leave();
        self.panel.go(false);
        if let Some(viewer) = &mut self.viewer {
            viewer.opened.go(false);
            viewer.cropping.go(false);
            viewer.lens.show_whole();
            viewer.leave_around();
        }
    }

    /// Starts a collage. It comes up once its photos have been laid out.
    pub fn make(
        &mut self,
        photos: (Vec<u32>, Option<u32>),
        design: Design,
        known: HashMap<u32, Photo>,
        edits: HashMap<u32, Edit>,
    ) {
        self.watch.leave();
        let making = Making::new(photos, design, known, edits, &self.developer);
        self.making = Some(making);
    }

    /// Goes on with one that was put aside.
    pub fn make_again(
        &mut self,
        past: Past,
        known: HashMap<u32, Photo>,
        edits: HashMap<u32, Edit>,
    ) {
        self.making = Some(Making::resume(past, known, edits, &self.developer));
    }

    /// How much of a collage is there, from 0 to 1.
    pub fn made(&self) -> Option<f32> {
        self.making.as_ref().map(|making| making.opened.value())
    }

    /// Starts a slideshow, once it's dark.
    pub fn play(&mut self, show: Slides) {
        self.watch.leave();
        if let Some(player) = self.player.take() {
            self.pictures.rewind(player.photo);
        }
        self.show = Some(show);
        self.showed = None;
    }

    /// Whether a slideshow is all there is to see.
    pub fn is_playing(&self) -> bool {
        self.show.as_ref().is_some_and(Slides::has_screen)
    }

    /// Loads a photo that may be opened soon.
    pub fn expect(&mut self, photo: Option<u32>) {
        self.likely = photo;
    }

    /// Whether a photo is open, and isn't being closed.
    pub fn is_open(&self) -> bool {
        self.viewer.as_ref().is_some_and(|v| v.opened.is_on())
    }

    /// How much of the strip of photos is there, from 0 to 1.
    pub fn film(&self) -> f32 {
        self.film.value().max(self.panel.value())
    }

    /// How much of the photo view is there, from 0 to 1.
    pub fn opened(&self) -> f32 {
        self.viewer.as_ref().map_or(0.0, |v| v.opened.value())
    }

    /// Moves everything on before a frame. Returns whether there's more to come.
    pub fn tick(&mut self, size: Size<Pixels>, scale: f32) -> bool {
        self.watch.begin();
        let seconds = since(&mut self.ticked);
        let mut busy = self.panel.tick(seconds) | self.film.tick(seconds);
        // The timeline and the map have their own ways to get anywhere.
        let years = !matches!(self.grid.camera.style(), Style::Timeline | Style::Map);
        let sides = (self.panel.value(), self.film());
        self.room = Room::new(size, scale, sides, (years, self.tray));

        let loaded = self.pictures.receive();
        if let Some(viewer) = &mut self.viewer {
            self.recount |= loaded.contains(&viewer.photo);
            busy |= viewer.tick(seconds, &mut self.pictures, &self.room);
            if viewer.opened.is_off() {
                self.viewer = None;
            }
        }
        let plays = self.follow_player(seconds, &mut busy);
        // A picture as large as the window fits every view of it.
        let screen = self.room.size.0.max(self.room.size.1);
        if let Some(show) = &mut self.show {
            let now = Instant::now();
            let since = self.showed.replace(now);
            let seconds = since.map_or(0.0, |last| (now - last).as_secs_f64());
            let notch = (self.notch as f64 * self.room.scale).round();
            let (width, height) = self.room.size;
            let room = Area {
                x: 0.0,
                y: notch,
                width: width as f64,
                height: (height as f64 - notch).max(1.0),
            };
            busy |= show.tick(seconds, &mut self.pictures, room);
        }
        busy |= self.follow_films();
        if let Some(making) = &mut self.making {
            let (width, height) = self.room.size;
            let top = self.room.photo.y;
            let panel = (PANEL as f64 * self.room.scale).round();
            let room = Area {
                x: 0.0,
                y: top,
                width: (width as f64 - panel).max(1.0),
                height: (height as f64 - top).max(1.0),
            };
            let room = (room, self.room.scale, self.room.size);
            let cell = |photo: u32| {
                let place = self.grid.position_of(photo)?;
                Some(on_grid(&self.grid, self.room.grid, place))
            };
            busy |= making.tick(seconds, &mut self.pictures, room, cell);
            if making.is_gone() {
                self.making = None;
            }
        }
        let mut wants = match (&self.show, &self.making) {
            (Some(show), _) if show.phase < Phase::Leaving => show.wants(&mut self.pictures),
            (_, Some(making)) => making.wants(),
            _ => Vec::new(),
        };
        let own = match (&self.viewer, self.likely) {
            (Some(viewer), _) => viewer.wants(&mut self.pictures),
            (None, Some(photo)) => vec![(photo, Detail::Thumb), (photo, Detail::Screen)],
            _ => Vec::new(),
        };
        // The photo that's open stays, but there's no need to make it sharper.
        let needed = |want: &Want| wants.is_empty() || want.1 == Detail::Thumb;
        wants.extend(own.into_iter().filter(needed).collect::<Vec<_>>());
        self.pictures.want(&wants, screen.next_multiple_of(256));

        self.lit.go(self.opened() == 1.0 && self.film() > 0.0);
        busy |= self.lit.tick(seconds);
        if let Some(to) = self.position() {
            busy |= self.rise(to, seconds);
            let (to, before) = (self.grid.columns().column_of(to) as f64, self.strip);
            // Far away, only the last bit is seen.
            self.strip = before.clamp(to - 12.0, to + 12.0);
            self.strip += (to - self.strip) * (1.0 - (-seconds / 0.05).exp());
            if (to - self.strip).abs() < 0.004 || self.lit.value() == 0.0 {
                self.strip = to;
            }
            busy |= self.strip != to;
        }
        self.busy = busy;
        busy || plays
    }

    /// Goes on with the videos of a slideshow. Returns whether one of them needs more frames.
    fn follow_films(&mut self) -> bool {
        let wanted = self.show.as_ref().map_or(Vec::new(), Slides::films);
        let (busy, stuck) = self.films.follow(&wanted, &mut self.pictures);
        for (photo, why) in stuck {
            if let Some(show) = &mut self.show {
                show.stand_still(photo);
            }
            self.trouble = Some(why);
        }
        busy
    }

    /// Goes on with the video that's open. Returns whether it plays.
    fn follow_player(&mut self, seconds: f64, busy: &mut bool) -> bool {
        let has_room = self.is_open() && self.show.is_none() && self.making.is_none();
        let viewer = self.viewer.as_ref();
        let open = viewer.map(|viewer| viewer.photo);
        // For a photo that stands still.
        let busy_with_it = viewer.is_some_and(|v| v.table.is_some() || v.cropping.is_on());
        let Some(player) = &mut self.player else {
            return false;
        };
        let (moving, trouble) = player.tick(seconds);
        self.trouble = trouble.or(self.trouble.take());
        let over = player.live && (player.is_over() || busy_with_it);
        if over || !has_room || Some(player.photo) != open {
            self.stand_still();
            return false;
        }
        *busy |= moving | player.is_waiting();
        player.is_playing()
    }

    /// Stops what plays. A Live Photo is a photo again.
    pub fn stand_still(&mut self) {
        if let Some(player) = self.player.take()
            && player.live
        {
            self.pictures.rewind(player.photo);
        }
    }

    /// Where the open photo is in the list.
    pub fn position(&self) -> Option<u32> {
        self.grid.position_of(self.viewer.as_ref()?.photo)
    }

    /// Draws a frame. Returns whether another one is needed.
    pub fn draw(&mut self) -> bool {
        let started = Instant::now();
        let (width, height) = self.room.size;
        if width == 0 || height == 0 {
            return false;
        }
        #[cfg(feature = "shot")]
        if let Some(mut texture) = self.offscreen.take() {
            if (texture.width(), texture.height()) != (width, height) {
                texture = self.texture((width, height));
            }
            let busy = self.draw_into(&texture);
            let _ = self.gpu.device.poll(wgpu::PollType::wait_indefinitely());
            self.offscreen = Some(texture);
            self.done(Duration::ZERO, busy);
            return busy;
        }
        if (width, height) != (self.config.width, self.config.height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Occluded => {
                self.watch.skip();
                return false;
            }
            wgpu::CurrentSurfaceTexture::Timeout => {
                self.watch.skip();
                return true;
            }
            _ => {
                self.watch.skip();
                self.surface.configure(&self.gpu.device, &self.config);
                return true;
            }
        };
        let waited = started.elapsed();
        let busy = self.draw_into(&texture.texture);
        self.gpu.queue.present(texture);
        if self.frames.len() > 4096 {
            self.frames.drain(..2048);
        }
        self.frames
            .push((started, (started.elapsed() - waited).as_secs_f64() * 1e3));
        self.done(waited, busy);
        busy
    }

    /// Takes note of a frame and what it showed.
    fn done(&mut self, waited: Duration, busy: bool) {
        let photos = self.grid.camera.count() > 0;
        self.watch.end(waited, busy | self.busy, photos);
        if let Some(viewer) = &self.viewer
            && viewer.opened.is_on()
            && self.show.is_none()
        {
            self.watch.drawn(self.pictures.get(viewer.photo).as_deref());
        }
    }

    fn draw_into(&mut self, texture: &wgpu::Texture) -> bool {
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let target = texture.create_view(&Default::default());
        let busy = self.paint(&mut encoder, &target);
        self.gpu.queue.submit([encoder.finish()]);
        busy
    }

    fn paint(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) -> bool {
        let room = self.room;
        if self.is_playing() {
            self.paint_show(encoder, target);
            return false;
        }
        let (width, height) = (room.grid.width as u32, room.grid.height as u32);
        self.grid.resize(width, height, room.scale);
        self.grid.origin = (room.grid.x, room.grid.y);
        if let Some(making) = &mut self.making {
            let made = making.opened.value();
            let mut busy = false;
            let mut load = wgpu::LoadOp::Clear(BACKGROUND);
            if made < 1.0 {
                self.grid.visible = 1.0 - made;
                self.info = self.grid.draw(encoder, target);
                busy = self.info.busy;
                load = wgpu::LoadOp::Load;
            } else {
                self.grid.camera.land();
            }
            let pictures = &mut self.pictures;
            busy |= making.paint(&self.developer, pictures, encoder, (target, load));
            return busy;
        }
        let opened = self.opened();
        let mut busy = false;
        let mut load = wgpu::LoadOp::Clear(BACKGROUND);
        if opened < 1.0 {
            self.grid.visible = 1.0 - opened;
            self.info = self.grid.draw(encoder, target);
            busy |= self.info.busy;
            load = wgpu::LoadOp::Load;
        } else {
            self.grid.camera.land();
        }
        if self.viewer.is_none() {
            return busy;
        }
        let cell = self.cell();
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("photo"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            if let Some(viewer) = &self.viewer {
                let pictures = &mut self.pictures;
                viewer.draw(&mut pass, &self.developer, pictures, cell, &room);
            }
        }
        if opened < 1.0 || self.film() == 0.0 {
            return busy;
        }
        self.info = self.grid.draw_strip(encoder, target, &self.strip());
        busy |= self.info.busy;
        // Only the panel has a histogram.
        busy | (!self.panel.is_off() && self.count())
    }

    fn paint_show(&mut self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("slideshow"),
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
        });
        if let Some(show) = &self.show {
            show.draw(
                &mut pass,
                &self.developer,
                &mut self.pictures,
                self.room.size,
            );
        }
    }

    pub fn strip(&self) -> Strip {
        // A little room above and below.
        let pad = (6.0 * self.room.scale).round();
        let area = self.room.strip;
        let height = (area.height - 2.0 * pad).max(1.0);
        Strip {
            columns: self.grid.columns().clone(),
            middle: self.strip,
            alpha: self.lit.value() as f64,
            area: Area {
                y: area.y + pad,
                height,
                ..area
            },
            open: self.position(),
            risen: self.risen.value() as f64,
            // No more than half of what's open is behind them.
            room: (self.room.photo.height / 2.0 / height).floor() as u32,
            past: self.past,
        }
    }

    /// Whether the shots of a photo's stack are above the strip.
    pub fn has_risen(&self, photo: u32) -> bool {
        let position = self.grid.position_of(photo);
        let shots = self.strip().risen();
        shots.is_some_and(|shots| position.is_some_and(|at| shots.contains(&at)))
    }

    /// Lets the shots of an unfolded stack rise from the strip while one of them is
    /// open, given its position. Returns whether they're still on their way.
    fn rise(&mut self, position: u32, seconds: f64) -> bool {
        let shots = self.grid.columns().shots_of(position);
        let first = self.grid.photos()[shots.start as usize];
        let tower = (shots.len() > 1).then_some((first, shots.len()));
        let room = self.strip().room as f64;
        let most = (shots.len() as f64 - 1.0 - room).max(0.0);
        // The open one is in the middle of them if they don't all fit.
        let up = (position - shots.start) as f64;
        let to = (up - (room / 2.0).floor()).clamp(0.0, most);
        if self.tower != tower {
            self.tower = tower;
            self.risen.jump(false);
            self.past = to;
        }
        // It would be in the way of what's compared, and of the frame for cropping.
        let viewer = self.viewer.as_ref();
        let free = viewer.is_some_and(|v| v.table.is_none() && v.cropping.is_off());
        let free = free && self.film() == 1.0 && self.lit.is_on();
        self.risen.go(free && tower.is_some());
        self.past += (to - self.past) * (1.0 - (-seconds / 0.05).exp());
        if (to - self.past).abs() < 0.004 {
            self.past = to;
        }
        self.risen.tick(seconds) || self.past != to
    }

    /// Where the open photo is in the grid.
    fn cell(&self) -> Area {
        let grid = self.room.grid;
        match self.position() {
            Some(position) => on_grid(&self.grid, grid, position),
            // It's not in the list any more.
            None => {
                let (x, y) = grid.middle();
                let size = self.grid.camera.cell();
                Area {
                    x: x - size / 2.0,
                    y: y - size / 2.0,
                    width: size,
                    height: size,
                }
            }
        }
    }

    /// Keeps the histogram up to date. Returns whether it's still being made.
    fn count(&mut self) -> bool {
        if let Some(histogram) = self.histogrammer.take(&self.developer) {
            self.histogram = Some(Arc::new(histogram));
        }
        let viewer = self.viewer.as_ref();
        if self.recount
            && let Some(viewer) = viewer
            && let Some(picture) = self.pictures.get(viewer.photo)
        {
            let edit = &viewer.edit;
            self.recount = !self
                .histogrammer
                .count(&self.developer, &picture.original, edit);
        }
        self.histogrammer.busy() || self.recount
    }

    /// A place in the window, in the grid's own pixels.
    pub fn in_grid(&self, at: Point<Pixels>) -> (f64, f64) {
        let (x, y) = self.pixels(at);
        (x - self.room.grid.x, y - self.room.grid.y)
    }

    /// A place in the window, in pixels.
    pub fn pixels(&self, at: Point<Pixels>) -> (f64, f64) {
        let scale = self.room.scale;
        (
            f32::from(at.x) as f64 * scale,
            f32::from(at.y) as f64 * scale,
        )
    }

    /// In points.
    pub fn grid_height(&self) -> f32 {
        (self.room.grid.height / self.room.scale.max(1.0)) as f32
    }

    pub fn grid_width(&self) -> f32 {
        (self.room.grid.width / self.room.scale.max(1.0)) as f32
    }

    pub fn middle(&self) -> (f64, f64) {
        let (w, h) = self.grid.size();
        (w as f64 / 2.0, h as f64 / 2.0)
    }

    /// The first photo in view.
    pub fn first(&self) -> u32 {
        let layout = self.grid.camera.layout();
        let (height, count) = (self.grid.size().1 as f64, self.grid.camera.count());
        let first = layout.visible(height, count).start;
        if first >= count {
            return first;
        }
        // A row that has mostly left doesn't count.
        let slot = layout.slot_of(first);
        match slot.y + slot.height / 2.0 < 0.0 {
            true => layout.nearest(layout.x, slot.y + slot.height * 1.5, count),
            false => first,
        }
    }

    #[cfg(feature = "shot")]
    pub fn texture(&self, (width, height): (u32, u32)) -> wgpu::Texture {
        self.gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("picture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// Draws a frame into a picture instead of the window.
    #[cfg(feature = "shot")]
    pub fn picture(&mut self) -> Result<image::RgbaImage> {
        let (width, height) = self.room.size;
        let texture = self.texture((width, height));
        let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("picture"),
            size: (row * height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        self.paint(&mut encoder, &texture.create_view(&Default::default()));
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            texture.size(),
        );
        self.gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
        let mapped = buffer.slice(..).get_mapped_range()?;
        let mut picture = image::RgbaImage::new(width, height);
        for (x, y, pixel) in picture.enumerate_pixels_mut() {
            let at = (y * row + x * 4) as usize;
            let [b, g, r, a] = mapped[at..at + 4] else {
                unreachable!()
            };
            *pixel = image::Rgba([r, g, b, a]);
        }
        Ok(picture)
    }
}

/// Where a photo of the grid is in the window.
fn on_grid(grid: &Grid, room: Area, position: u32) -> Area {
    let place = grid.camera.place_of(position);
    Area {
        x: room.x + place.x,
        y: room.y + place.y,
        ..place
    }
}
