//! Playing a video that's open, or a Live Photo. It's drawn like any other photo, only that
//! its picture changes. [`pica_library::clips`] reads it. Where that can't be done, videos are
//! opened in the system's own player.

use crate::{
    culling::part,
    drag::Drag,
    motion::Glide,
    panel::{Track, knob_line},
    photo_view::mark,
    play::{ALONE, Sign, drawing, sign},
    stage::{PANEL, STRIP, Stage, TOOLBAR},
    system::Awake,
    text,
    window::{ACCENT, BORDER, Pica, SECONDARY},
};
use anyhow::Result;
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, Point, Task, div, prelude::*, px, relative, rgb, rgba,
};
use pica_library::{
    HAS_VIDEOS, Journey, Original,
    clips::{Clip, Playing},
    media::Unknown,
};
use std::{
    cell::Cell,
    path::Path,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// The controls leave after this time without the mouse, in seconds.
const IDLE: f64 = 2.0;
/// How long to wait for a picture before looking for another one.
const PATIENCE: Duration = Duration::from_millis(400);
/// How long somebody has to stay with a photo before its file is looked at, to see whether
/// it's a Live Photo.
const GLANCE: Duration = Duration::from_millis(150);
/// How often it says how much of a video is there.
const TELLING: Duration = Duration::from_millis(250);
/// Larger pictures take longer to hand over than there's time for in a frame.
pub const LONGEST: u32 = 2560;
/// How far a press of a key goes, in seconds.
pub const SKIP: f64 = 5.0;

/// Whether videos play in Pica itself.
pub fn plays_here() -> bool {
    #[cfg(feature = "shot")]
    if crate::shot::lends_videos() {
        return false;
    }
    HAS_VIDEOS
}

/// Opens a video in the system's own player.
fn hand_over(video: &Path, cx: &App) {
    // While the app works by itself, nothing else may come to the front.
    if cfg!(feature = "shot") {
        println!("opened: {}", video.display());
    } else {
        cx.open_with_system(video);
    }
}

/// The video that's open, once somebody wanted to see it.
pub struct Player {
    pub photo: u32,
    /// It's the moving part of a photo. That plays once, and has no controls.
    pub live: bool,
    /// None while it's on its way.
    playing: Option<Playing>,
    journey: Arc<Journey>,
    /// When another picture was asked for that isn't there yet.
    awaited: Option<Instant>,
    /// Where to go after that, in seconds.
    next: Option<f64>,
    /// It goes on once the user lets go of the slider.
    resumes: bool,
    pub controls: Glide,
    idle: f64,
    /// The mouse is on the controls.
    held: bool,
    pointer: Option<Point<Pixels>>,
}

impl Player {
    fn new(photo: u32, live: bool) -> Self {
        Self {
            photo,
            live,
            playing: None,
            journey: Arc::default(),
            awaited: None,
            next: None,
            resumes: false,
            controls: Glide::new(0.2),
            idle: 0.0,
            held: false,
            pointer: None,
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing.as_ref().is_some_and(Playing::is_playing)
    }

    pub fn is_over(&self) -> bool {
        self.playing.as_ref().is_some_and(|p| !p.is_playing())
    }

    /// Whether it has yet to show what was asked for.
    pub fn is_waiting(&self) -> bool {
        self.playing.is_none() && !self.is_fetching() || self.awaited.is_some()
    }

    /// Whether it's on its way from the cloud.
    pub fn is_fetching(&self) -> bool {
        // Nobody knows how large the moving part of a photo is.
        self.playing.is_none() && (self.live || self.journey.progress().is_some())
    }

    /// Somebody is there, so the controls are, too.
    fn wake(&mut self) {
        self.idle = 0.0;
        self.controls.go(true);
    }

    fn play(&mut self, on: bool) {
        if let Some(playing) = &mut self.playing {
            playing.play(on);
            self.awaited = on.then(Instant::now).or(self.awaited);
        }
        self.wake();
    }

    /// Goes to another moment. While it's looking for one, only the last one counts.
    fn seek(&mut self, to: f64) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let to = to.clamp(0.0, playing.seconds());
        match self.awaited {
            Some(_) => self.next = Some(to),
            None => {
                playing.seek(to);
                self.awaited = Some(Instant::now());
            }
        }
        self.wake();
    }

    /// How far it is and how long, in seconds.
    pub fn place(&self) -> (f64, f64) {
        let playing = self.playing.as_ref();
        playing.map_or((0.0, 0.0), |playing| {
            (self.next.unwrap_or(playing.at()), playing.seconds())
        })
    }

    /// Has the picture for the next frame shown. Returns whether the controls are on the move,
    /// and why it can't go on if it can't.
    pub fn tick(&mut self, seconds: f64) -> (bool, Option<String>) {
        let mut trouble = None;
        if let Some(playing) = &mut self.playing {
            let came = playing.look();
            trouble = playing.trouble();
            if came || self.awaited.is_some_and(|since| since.elapsed() > PATIENCE) {
                self.awaited = None;
                if let Some(to) = self.next.take() {
                    self.seek(to);
                }
            }
        }
        if self.live {
            return (false, trouble);
        }
        self.idle += seconds;
        if !self.is_playing() {
            self.wake();
        } else if self.idle >= IDLE && !self.held {
            self.controls.go(false);
        }
        (self.controls.tick(seconds), trouble)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.journey.end();
    }
}

impl Stage {
    /// Plays a video or a Live Photo that somebody waits for, or nobody does any more.
    fn start(&mut self, clip: Result<Clip>, which: (u32, bool), quiet: bool) -> Result<()> {
        match clip.and_then(|clip| self.project(clip, which)) {
            Ok(mut playing) => {
                playing.mute(quiet || ALONE);
                if let Some(player) = &mut self.player {
                    player.playing = Some(playing);
                    player.play(true);
                }
                Ok(())
            }
            Err(error) => {
                self.player = None;
                Err(error)
            }
        }
    }
}

/// What lasts longer than a video.
#[derive(Default)]
pub struct Projector {
    opening: Option<Task<()>>,
    /// The photo that was last looked at, and whether it's a Live Photo once that's known.
    looked: Option<(u32, Option<bool>)>,
    looking: Option<Task<()>>,
    /// Shows how far it is.
    telling: Option<Task<()>>,
    awake: Option<Awake>,
    /// The one that another app has now. It may only be there as long as this is.
    lent: Option<Original>,
    /// The user wants none of them to be heard.
    quiet: bool,
}

impl Pica {
    /// The video that's open, if it's one.
    pub fn video(&self) -> Option<u32> {
        let photo = self.current()?;
        self.view.videos.contains_key(&photo).then_some(photo)
    }

    /// Whether the one that's open is on its way from the cloud.
    #[cfg(feature = "shot")]
    pub fn is_fetching_video(&self) -> bool {
        let stage = self.stage.borrow();
        let looking = self
            .projector
            .looked
            .is_some_and(|looked| looked.1.is_none());
        looking || stage.player.as_ref().is_some_and(Player::is_fetching)
    }

    /// Finds out whether the photo that's open is a Live Photo, once somebody stays with it.
    pub fn look_closer(&mut self, cx: &mut Context<Self>) {
        let open = self
            .current()
            .filter(|_| HAS_VIDEOS && self.video().is_none());
        if self.projector.looked.map(|looked| looked.0) == open {
            return;
        }
        self.projector.looked = open.map(|photo| (photo, None));
        self.projector.looking = open.map(|photo| {
            let moves = self.library.mover();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(GLANCE).await;
                let moves = cx.background_spawn(async move { moves(photo) }).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(looked) = this.projector.looked.as_mut().filter(|l| l.0 == photo) {
                        looked.1 = Some(moves);
                        cx.notify();
                    }
                });
            })
        });
    }

    /// Has the Live Photo that's open move once, or stand still again.
    pub fn play_clip(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else { return };
        if self.video().is_some() {
            return self.play_video(cx);
        }
        if self.stage.borrow().player.is_some() {
            self.stage.borrow_mut().stand_still();
            return cx.notify();
        }
        match self.projector.looked {
            Some((looked, Some(false))) if looked == photo => {
                self.say("This photo doesn't move", cx);
            }
            _ => self.start_player(photo, true, cx),
        }
    }

    fn with_player(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Player)) {
        if let Some(player) = &mut self.stage.borrow_mut().player {
            change(player);
        }
        cx.notify();
    }

    /// Plays the video that's open, or has a pause.
    pub fn play_video(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.video() else { return };
        if self.stage.borrow().player.is_some() {
            return self.with_player(cx, |player| player.play(!player.is_playing()));
        }
        match plays_here() {
            true => self.start_player(photo, false, cx),
            false => self.lend_video(photo, "Opening it in your video player".into(), cx),
        }
    }

    /// Opens a video in the system's own player, once all of it is there, and says so.
    fn lend_video(&mut self, photo: u32, words: String, cx: &mut Context<Self>) {
        let journey = self.await_video(photo, false, cx);
        let lend = self.library.lender();
        let (on_it, wanted) = (journey.clone(), journey);
        let lent = cx.background_spawn(async move { lend(photo, &on_it) });
        self.projector.opening = Some(cx.spawn(async move |this, cx| {
            let lent = lent.await;
            let _ = this.update(cx, |this, cx| {
                if !this.is_awaited(&wanted) {
                    return;
                }
                this.stage.borrow_mut().player = None;
                match lent {
                    Ok(original) => {
                        hand_over(&original.file, cx);
                        this.take_video_back(cx);
                        this.projector.lent = Some(original);
                        this.say(words, cx);
                    }
                    Err(error) => this.library.warn(format!("{error:#}.")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Lets go of the video that another app was given. What came from the cloud for that is
    /// deleted, unless the app still has it open. Then that happens when Pica starts again.
    pub fn take_video_back(&mut self, cx: &mut Context<Self>) {
        // That's work for the disk.
        let lent = self.projector.lent.take();
        cx.background_spawn(async move { drop(lent) }).detach();
    }

    /// Whether somebody still waits for a video. They may have moved on.
    fn is_awaited(&self, journey: &Arc<Journey>) -> bool {
        let stage = self.stage.borrow();
        let player = stage.player.as_ref();
        player.is_some_and(|player| Arc::ptr_eq(&player.journey, journey))
    }

    /// Shows how far a video is that's on its way.
    fn await_video(&mut self, photo: u32, live: bool, cx: &mut Context<Self>) -> Arc<Journey> {
        let journey = {
            let mut stage = self.stage.borrow_mut();
            let player = stage.player.insert(Player::new(photo, live));
            player.journey.clone()
        };
        self.projector.telling = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TELLING).await;
                let goes_on = this.update(cx, |this, cx| {
                    cx.notify();
                    let stage = this.stage.borrow();
                    let player = stage.player.as_ref();
                    player.is_some_and(|player| player.playing.is_none())
                });
                if !goes_on.unwrap_or(false) {
                    return;
                }
            }
        }));
        journey
    }

    fn start_player(&mut self, photo: u32, live: bool, cx: &mut Context<Self>) {
        let journey = self.await_video(photo, live, cx);
        let open = self.library.projector();
        let (on_it, wanted) = (journey.clone(), journey);
        let opened = cx.background_spawn(async move { open(photo, &on_it) });
        self.projector.opening = Some(cx.spawn(async move |this, cx| {
            let opened = opened.await;
            let _ = this.update(cx, |this, cx| {
                if !this.is_awaited(&wanted) {
                    return;
                }
                let quiet = this.projector.quiet;
                let started = this.stage.borrow_mut().start(opened, (photo, live), quiet);
                if let Err(error) = started {
                    // Others may know more formats than the system, or offer to get them.
                    match error.downcast_ref::<Unknown>().filter(|_| !live) {
                        Some(why) => {
                            let words = format!("{why}, so it opens in your video player");
                            this.lend_video(photo, words, cx);
                        }
                        None => this.library.warn(format!("{error:#}.")),
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Goes some seconds on, or back.
    pub fn skip_video(&mut self, by: f64, cx: &mut Context<Self>) {
        self.with_player(cx, |player| player.seek(player.place().0 + by));
    }

    pub fn videos_are_quiet(&self) -> bool {
        self.projector.quiet
    }

    pub fn toggle_sound(&mut self, cx: &mut Context<Self>) {
        self.projector.quiet = !self.projector.quiet;
        let quiet = self.projector.quiet;
        let mut seen = false;
        self.with_player(cx, |player| {
            if let Some(playing) = &mut player.playing {
                playing.mute(quiet || ALONE);
                // There's a button that shows that.
                seen = playing.has_sound();
            }
            player.wake();
        });
        if !seen {
            let words = ["Videos have sound again", "Videos have no sound now"];
            self.say(words[usize::from(quiet)], cx);
        }
    }

    /// Goes where the slider is dragged.
    pub fn scrub_video(
        &mut self,
        track: Bounds<Pixels>,
        to: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let part = f32::from(to.x - track.left()) / f32::from(track.size.width).max(1.0);
        self.with_player(cx, |player| {
            if player.is_playing() {
                player.play(false);
                player.resumes = true;
            }
            player.seek(player.place().1 * part.clamp(0.0, 1.0) as f64);
        });
    }

    pub fn let_video_go(&mut self, cx: &mut Context<Self>) {
        self.with_player(cx, |player| {
            if std::mem::take(&mut player.resumes) {
                player.play(true);
            }
        });
    }

    /// Does what a video needs besides being drawn.
    pub fn follow_video(&mut self) {
        let (trouble, plays) = {
            let mut stage = self.stage.borrow_mut();
            let what = match stage.player.as_ref().is_some_and(|player| player.live) {
                true => "What moves of this photo",
                false => "This video",
            };
            let trouble = stage.trouble.take().map(|why| (what, why));
            if trouble.is_some() {
                stage.stand_still();
            }
            (
                trouble,
                stage.player.as_ref().is_some_and(Player::is_playing),
            )
        };
        if let Some((what, why)) = trouble {
            self.library.warn(format!("{what} can't be played: {why}"));
        }
        let on = plays && !ALONE;
        if on != self.projector.awake.is_some() {
            self.projector.awake = on.then(|| Awake::with_display("Video"));
        }
    }

    /// The mouse was moved over the video.
    pub fn point_at_video(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let woken = {
            let mut stage = self.stage.borrow_mut();
            let player = stage.player.as_mut();
            player.is_some_and(|player| {
                let moved = player.pointer.replace(event.position) != Some(event.position);
                if moved {
                    player.wake();
                }
                moved
            })
        };
        if woken {
            cx.notify();
        }
    }

    /// What's on top of a video: the button that starts it, or the controls.
    pub fn video_view(
        &self,
        (panel, film): (f32, f32),
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        self.video()?;
        let stage = self.stage.borrow();
        let over = div()
            .absolute()
            .left_0()
            .right(px(panel * PANEL))
            .flex()
            .justify_center();
        let Some(player) = &stage.player else {
            let button = div()
                .id("play video")
                .size(px(64.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgba(0x000000a0))
                .hover(|s| s.bg(rgba(0x000000d0)))
                .occlude()
                .child(drawing(Sign::Play).size(px(22.0)))
                .on_click(cx.listener(|this, _, _, cx| this.play_video(cx)));
            let middle = over
                .top(px(TOOLBAR))
                .bottom(px(film * STRIP))
                .items_center();
            // It isn't Pica that comes to the front then.
            let hint = (!plays_here()).then(|| {
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_lg()
                    .bg(rgba(0x000000a0))
                    .child("Opens in your video player")
            });
            let both = div().flex().flex_col().items_center().gap(px(12.0));
            let both = both.child(button).children(hint);
            return Some(middle.child(both).into_any_element());
        };
        let there = player.controls.value();
        if there == 0.0 {
            return None;
        }
        let controls = self.video_controls(player, cx);
        let bar = over.bottom(px(film * STRIP + 20.0)).px(px(16.0));
        Some(bar.opacity(there).child(controls).into_any_element())
    }

    /// Says that the photo is a Live Photo, and has it move.
    pub fn live_mark(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let photo = self.current()?;
        if self.projector.looked != Some((photo, Some(true))) || self.editing.crop.is_some() {
            return None;
        }
        let stage = self.stage.borrow();
        if stage.viewer.as_ref()?.table.is_some() {
            return None;
        }
        let player = stage.player.as_ref();
        let plays = player.is_some_and(Player::is_playing);
        let words = match player.is_some() && !plays {
            true => "Loading…",
            false => "Live",
        };
        let mark = mark("live photo", plays)
            .flex_none()
            .child(drawing(Sign::Play).size(px(8.0)))
            .child(words)
            .on_click(cx.listener(|this, _, _, cx| this.play_clip(cx)));
        Some(mark)
    }

    fn video_controls(&self, player: &Player, cx: &mut Context<Self>) -> AnyElement {
        let plays = player.is_playing() || player.resumes;
        let (at, long) = player.place();
        let time = |seconds: f64| {
            // They're cut off and not rounded, like a clock.
            let words = div().flex_none().min_w(px(30.0)).flex().justify_center();
            words.child(text::length(seconds.floor()))
        };
        let line = Rc::new(Cell::new(Bounds::default()));
        let dragging = matches!(self.drag, Some(Drag::Film(_)));
        let part_of = if long > 0.0 { at / long } else { 0.0 };
        let slider = div()
            .id("video slider")
            .h(px(20.0))
            .flex_1()
            .child(knob_line(
                line.clone(),
                Track::Plain,
                (0.0, part_of as f32),
                dragging,
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.start_drag(Drag::Film(line.get()), event.position, cx);
                }),
            );
        let bar = div()
            .id("video controls")
            .occlude()
            .w(px(520.0))
            .px(px(10.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .rounded_lg()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgba(0x1a1a1aee))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                let over = *over;
                this.with_player(cx, |player| player.held = over);
            }));
        let Some(playing) = &player.playing else {
            let Some((there, whole)) = player.journey.progress() else {
                let words = div().text_color(rgb(SECONDARY)).child("Loading…");
                return bar.w_auto().child(words).into_any_element();
            };
            let words = format!("{} of {}", text::bytes(there), text::bytes(whole));
            let part = there as f32 / whole as f32;
            let filled = div().h_full().w(relative(part)).rounded_full();
            let line = div().h(px(3.0)).flex_1().rounded_full().bg(rgb(BORDER));
            return bar
                .h(px(38.0))
                .child("Loading…")
                .child(line.child(filled.bg(rgb(ACCENT))))
                .child(div().text_color(rgb(SECONDARY)).child(words))
                .into_any_element();
        };
        bar.child(
            sign("pause video", if plays { Sign::Pause } else { Sign::Play })
                .on_click(cx.listener(|this, _, _, cx| this.play_video(cx))),
        )
        .child(time(at))
        .child(slider)
        .child(time(long))
        .when(playing.has_sound(), |bar| {
            bar.child(
                part("video sound", "Sound", !self.projector.quiet)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_sound(cx))),
            )
        })
        .into_any_element()
    }
}
