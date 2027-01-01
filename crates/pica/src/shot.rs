//! Saves a picture of the window, to see the interface without a screen.
//!
//! GPUI draws everything but the photos, and the stage draws those. They're put
//! together here the way the window does it: photos below.

use crate::{WINDOW, watch::BUDGET, webpage::look, window::Pica};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AppContext as _, AsyncWindowContext, Context, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent,
    TouchPhase, Window, point, px, size,
};
use image::{Pixel as _, RgbaImage, imageops};
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSProcessInfo};
use pica_cloud::pretend::Pretend;
use pica_library::{Service, dates, update::Releases};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

/// What takes longer than this many seconds isn't waited for.
const LONGEST: f64 = 90.0;
/// Frames without a change after a step, and before a picture is taken.
const BREATH: u32 = 12;
const CALM: u32 = 36;

#[derive(Default)]
pub struct Shot {
    to: Option<PathBuf>,
    steps: Vec<Step>,
    after: Option<f64>,
    clouds: Vec<Arc<dyn Service>>,
    releases: Option<Releases>,
    /// `--today 2026-03-04`: what to take for that, counted from 1970.
    pub today: Option<i32>,
    /// `--window 1000x560`: how large it is, if that isn't as at first.
    size: Option<(f32, f32)>,
}

/// Something the user could do.
enum Step {
    Press(Keystroke),
    /// `click:x,y`, in points.
    Click(Point<Pixels>, usize),
    /// `right:x,y`, with the other button.
    RightClick(Point<Pixels>),
    /// `drag:x,y>x,y`, or `hold:` to not let go. `alt-drag:` holds the option key.
    Drag(Point<Pixels>, Point<Pixels>, &'static str),
    /// `move:x,y`.
    Move(Point<Pixels>),
    /// `scroll:x,y>right,down`, with two fingers. `shift-scroll:` holds shift, and
    /// `cmd-scroll:` the command key.
    Scroll(Point<Pixels>, Point<Pixels>, Modifiers),
    /// `copied:text`, as if another app had put that on the clipboard.
    Copied(&'static str),
    /// `folder:/some/folder`: what to answer when the app next asks for one.
    Folder(&'static str),
    /// `unlock:yes`: what macOS says when it's asked who is there.
    Unlock(bool),
    /// `page:Cancel` clicks a button next to a service's page for signing in.
    Page(&'static str),
    /// `wait:seconds`, for what only happens after a while.
    Wait(f64),
    /// `now:` at the end doesn't wait for what's still on its way from a service.
    Now,
}

thread_local! {
    static COPIED: Cell<Option<&'static str>> = const { Cell::new(None) };
    static FOLDER: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// What to use in place of the clipboard. While the app works by itself, what the
/// user has copied is none of its business.
pub fn copied() -> Option<&'static str> {
    COPIED.get()
}

/// What a person would choose. No dialog is ever shown for that here.
pub fn chosen() -> Option<PathBuf> {
    FOLDER.take().map(PathBuf::from)
}

impl Step {
    fn parse(step: &'static str) -> Result<Self> {
        let at = |text: &str| -> Result<Point<Pixels>> {
            let (x, y) = text.split_once(',').context("a place is x,y")?;
            Ok(point(px(x.parse()?), px(y.parse()?)))
        };
        Ok(match step.split_once(':') {
            Some(("click", to)) => Self::Click(at(to)?, 1),
            Some(("double", to)) => Self::Click(at(to)?, 2),
            Some(("right", to)) => Self::RightClick(at(to)?),
            Some(("move", to)) => Self::Move(at(to)?),
            Some(("copied", text)) => Self::Copied(text),
            Some(("folder", folder)) => Self::Folder(folder),
            Some(("unlock", answer)) => Self::Unlock(answer == "yes"),
            Some(("page", button)) => Self::Page(button),
            Some(("wait", seconds)) => Self::Wait(seconds.parse()?),
            Some(("now", _)) => Self::Now,
            Some((how @ ("drag" | "hold" | "alt-drag"), both)) => {
                let (from, to) = both.split_once('>').context("a drag is x,y>x,y")?;
                Self::Drag(at(from)?, at(to)?, how)
            }
            Some((how @ ("scroll" | "shift-scroll" | "cmd-scroll"), both)) => {
                let (from, by) = both.split_once('>').context("a scroll is x,y>x,y")?;
                let held = Modifiers {
                    shift: how == "shift-scroll",
                    platform: how == "cmd-scroll",
                    ..Modifiers::default()
                };
                Self::Scroll(at(from)?, at(by)?, held)
            }
            _ => Self::Press(Keystroke::parse(step)?),
        })
    }

    async fn take(self, cx: &mut AsyncWindowContext) -> Result<()> {
        let to = |at, held: bool| {
            PlatformInput::MouseMove(MouseMoveEvent {
                position: at,
                pressed_button: held.then_some(MouseButton::Left),
                modifiers: Modifiers::default(),
            })
        };
        match self {
            Self::Wait(_) | Self::Now => {}
            Self::Copied(text) => COPIED.set(Some(text)),
            Self::Page(button) => ensure!(look::press(button), "there's no such button"),
            Self::Folder(folder) => FOLDER.set(Some(folder)),
            Self::Unlock(yes) => crate::lock::pretend::answer(yes),
            Self::Press(key) => _ = cx.update(|window, cx| window.dispatch_keystroke(key, cx))?,
            Self::Move(at) => {
                _ = cx.update(|window, cx| window.dispatch_event(to(at, false), cx))?
            }
            Self::Scroll(at, by, modifiers) => {
                cx.update(|window, cx| window.dispatch_event(to(at, false), cx))?;
                for step in 0..=10 {
                    let scroll = PlatformInput::Scroll(ScrollEvent {
                        position: at,
                        delta: ScrollDelta::Pixels(by * (step.min(1) as f32 / 10.0)),
                        modifiers,
                        touch_phase: match step {
                            0 => TouchPhase::Started,
                            _ => TouchPhase::Moved,
                        },
                        ..ScrollEvent::default()
                    });
                    cx.update(|window, cx| window.dispatch_event(scroll, cx))?;
                }
            }
            Self::Click(at, times) => {
                cx.update(|window, cx| window.dispatch_event(to(at, false), cx))?;
                let mouse = cx.update(|window, _| Mouse::new(window))??;
                for count in 1..=times {
                    mouse.send(NSEventType::LeftMouseDown, at, count)?;
                    mouse.send(NSEventType::LeftMouseUp, at, count)?;
                }
            }
            Self::RightClick(at) => {
                cx.update(|window, cx| window.dispatch_event(to(at, false), cx))?;
                let down = PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position: at,
                    click_count: 1,
                    ..MouseDownEvent::default()
                });
                cx.update(|window, cx| window.dispatch_event(down, cx))?;
            }
            Self::Drag(from, to_here, how) => {
                cx.update(|window, cx| window.dispatch_event(to(from, false), cx))?;
                let mut mouse = cx.update(|window, _| Mouse::new(window))??;
                if how == "alt-drag" {
                    mouse.held = NSEventModifierFlags::Option;
                }
                mouse.send(NSEventType::LeftMouseDown, from, 1)?;
                // What follows the mouse is there after the next frame.
                cx.update(frame)?;
                for step in 1..=10 {
                    let at = from + (to_here - from) * (step as f32 / 10.0);
                    mouse.send(NSEventType::LeftMouseDragged, at, 1)?;
                }
                if how != "hold" {
                    mouse.send(NSEventType::LeftMouseUp, to_here, 1)?;
                }
            }
        }
        Ok(())
    }
}

/// Presses, drags and releases like a real mouse: AppKit decides whether they're
/// for GPUI or for the view with the photos below it, and that view gets all of
/// them until the button is let go. A window does the same, but not while it's
/// hidden. This calls back into the app, so it can't be done while the app is
/// borrowed.
struct Mouse {
    window: Retained<NSWindow>,
    height: Pixels,
    /// Keys.
    held: NSEventModifierFlags,
    pressed: RefCell<Option<Retained<NSView>>>,
}

fn native(window: &Window) -> Result<Retained<NSWindow>> {
    crate::window::native(window).context("not a window of AppKit")
}

impl Mouse {
    fn new(window: &Window) -> Result<Self> {
        Ok(Self {
            window: native(window)?,
            height: window.viewport_size().height,
            held: NSEventModifierFlags::empty(),
            pressed: RefCell::default(),
        })
    }

    fn send(&self, kind: NSEventType, at: Point<Pixels>, clicks: usize) -> Result<()> {
        // AppKit counts from the bottom.
        let place = NSPoint::new(at.x.into(), (self.height - at.y).into());
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            place,
            self.held,
            NSProcessInfo::processInfo().systemUptime(),
            self.window.windowNumber(),
            None,
            0,
            clicks as isize,
            1.0,
        );
        let event = event.context("not an event of the mouse")?;
        if kind == NSEventType::LeftMouseDown {
            let content = self.window.contentView();
            // SAFETY: the window is there, and so is what it's made of.
            let all = content.and_then(|content| unsafe { content.superview() });
            let hit = all.context("the window is empty")?.hitTest(place);
            self.pressed.replace(hit);
        }
        let view = self.pressed.borrow().clone();
        let view = view.context("nothing is there")?;
        match kind {
            NSEventType::LeftMouseDown => view.mouseDown(&event),
            NSEventType::LeftMouseDragged => view.mouseDragged(&event),
            _ => view.mouseUp(&event),
        }
        Ok(())
    }
}

/// Draws a frame, whether the window is on a screen or not.
fn frame(window: &mut Window, cx: &mut App) {
    window.simulate_next_frame(cx);
    window.draw(cx).clear(cx);
}

impl Shot {
    pub fn set(&mut self, option: &str, value: String) -> Result<()> {
        match option {
            "--shot" => self.to = Some(value.into()),
            "--after" => self.after = Some(value.parse()?),
            "--today" => {
                let (at, _) = dates::from_iso(&value).context("a day is 2026-03-04")?;
                self.today = Some(dates::day(at));
            }
            "--window" => {
                let (width, height) = value.split_once('x').context("a size is 1000x560")?;
                self.size = Some((width.parse()?, height.parse()?));
            }
            "--updates" => self.releases = Some(Releases::Folder(value.into())),
            "--cloud" => {
                let (id, folder) = value.split_once('=').context("a cloud is name=folder")?;
                let all = [
                    ("amazon", "Amazon Photos"),
                    ("google", "Google Photos"),
                    ("icloud", "iCloud Photos"),
                ];
                let known = all.into_iter().find(|service| service.0 == id);
                let (id, name) = known.context("no such cloud")?;
                let same = self.clouds.iter().filter(|cloud| cloud.id() == id);
                let door = match same.count() {
                    0 => id,
                    // This runs only once, too.
                    others => format!("{id}-{}", others + 1).leak(),
                };
                let service = Pretend::new(id, name, folder.as_ref()).behind(door);
                self.clouds.push(Arc::new(service));
            }
            _ => {
                // Keystrokes borrow their names, and this runs only once.
                let steps = value.leak().split_whitespace().map(Step::parse);
                self.steps = steps.collect::<Result<_>>()?;
            }
        }
        Ok(())
    }

    /// The services to connect to. While the app works by itself, that's never
    /// somebody's real account.
    pub fn services(&self, measuring: bool) -> Vec<Arc<dyn Service>> {
        match self.is_wanted(measuring) {
            true => self.clouds.clone(),
            false => pica_library::services(),
        }
    }

    /// Where newer versions come from. That's never GitHub then.
    pub fn releases(&self, measuring: bool) -> Option<Releases> {
        match self.is_wanted(measuring) {
            true => self.releases.clone(),
            false => Some(Releases::GitHub),
        }
    }

    /// Whether the app is to work by itself, with a window no one sees.
    pub fn is_wanted(&self, measuring: bool) -> bool {
        self.to.is_some() || measuring
    }

    /// Works by itself from now on, if it was asked to.
    pub fn take(self, measuring: bool, window: &mut Window, cx: &mut Context<Pica>) {
        if !self.is_wanted(measuring) {
            return;
        }
        COPIED.set(Some(""));
        if let Ok(window) = native(window) {
            // Should AppKit ever bring it up, it isn't in anyone's way.
            window.setAlphaValue(0.0);
            window.setIgnoresMouseEvents(true);
        }
        // It may have been made to fit the screen, and pictures have to be the same
        // on every one.
        let size = self.size.map(|(width, height)| size(px(width), px(height)));
        window.resize(size.unwrap_or(WINDOW));
        cx.spawn_in(window, async move |pica, cx| {
            let _ = pica.update(cx, |pica, _| {
                let mut stage = pica.stage.borrow_mut();
                stage.offscreen = Some(stage.texture((1, 1)));
            });
            // Frames since something has changed.
            let still = Rc::new(Cell::new(0));
            if let Some(pica) = pica.upgrade() {
                let still = still.clone();
                let note = move |_, _: &mut App| still.set(0);
                let _ = cx.update(|_, cx| cx.observe(&pica, note).detach());
            }
            // Time passes at 120 frames a second.
            let pass = async |cx: &mut AsyncWindowContext, is_over: &dyn Fn(&Pica) -> bool| {
                let took = |pica: &mut Pica, _: &mut Context<Pica>, started: Instant| {
                    let took = started.elapsed();
                    let frames = &mut pica.stage.borrow_mut().frames;
                    frames.push((started, took.as_secs_f64() * 1e3));
                    BUDGET.saturating_sub(took)
                };
                loop {
                    let started = Instant::now();
                    // A message that fades isn't a change. What matters is known
                    // to be busy.
                    let before = still.get();
                    if cx.update(frame).is_err() {
                        return;
                    }
                    still.set(before);
                    let left = pica.update(cx, |pica, cx| {
                        let left = took(pica, cx, started);
                        (!is_over(pica)).then_some(left)
                    });
                    let Ok(Some(left)) = left else { return };
                    if measuring {
                        // Timers are late when no one can see the window. This
                        // only lets others have their turn.
                        cx.background_spawn(async {}).await;
                    } else {
                        cx.background_executor().timer(left).await;
                    }
                }
            };
            let Some(to) = self.to else {
                // Quits when it's done.
                return pass(cx, &|_| false).await;
            };
            let wait = async |cx: &mut AsyncWindowContext, seconds: f64| {
                let started = Instant::now();
                pass(cx, &|_| started.elapsed().as_secs_f64() >= seconds).await;
            };
            // Until nothing has changed for so many frames. A slideshow that plays
            // never comes to rest, so that gets as many seconds as `moving`.
            let settle = async |cx: &mut AsyncWindowContext, frames: u32, moving: f64| {
                let started = Instant::now();
                still.set(0);
                pass(cx, &|pica| {
                    let took = started.elapsed().as_secs_f64();
                    // Someone who goes on doesn't wait for what a service has to say,
                    // or for a video.
                    let slow = pica.browsing.is_asking()
                        || pica.movie.is_making()
                        || pica.is_fetching_video()
                        || look::is_loading();
                    // Nor for something they'd have to do elsewhere.
                    let waits = pica.library.status().ask.is_some();
                    let busy = pica.is_busy() && !waits;
                    still.set(if busy || (slow || waits) && frames == CALM {
                        0
                    } else {
                        still.get() + 1
                    });
                    let plays = pica.stage.borrow().is_playing() && took >= moving;
                    if took > LONGEST {
                        eprintln!("something never came to rest");
                    }
                    still.get() >= frames || plays || took > LONGEST
                })
                .await;
            };
            match self.after {
                Some(seconds) => wait(cx, seconds).await,
                None => settle(cx, CALM, LONGEST).await,
            }
            let mut calm = CALM;
            for step in self.steps {
                match step {
                    Step::Wait(seconds) => wait(cx, seconds).await,
                    Step::Now => calm = BREATH,
                    step => {
                        if let Err(error) = step.take(cx).await {
                            eprintln!("can't do that: {error:#}");
                        }
                        settle(cx, BREATH, 0.4).await;
                    }
                }
            }
            settle(cx, calm, 0.6).await;
            let scale = cx.update(|window, _| window.scale_factor());
            let page = look::picture(scale.unwrap_or(1.0)).await;
            let saved = pica.update_in(cx, |pica, window, _| save(pica, window, page, &to));
            if let Ok(Err(error)) | Err(error) = saved {
                eprintln!("can't take a picture: {error:#}");
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

fn save(pica: &mut Pica, window: &Window, page: Option<RgbaImage>, to: &PathBuf) -> Result<()> {
    ensure!(!native(window)?.isVisible(), "the window was shown");
    println!("previews made: {}", pica.editing.previews.rounds);
    let interface = window.render_to_image()?;
    let photos = pica.stage.borrow_mut().picture()?;
    let mut all = RgbaImage::from_pixel(
        interface.width(),
        interface.height(),
        [26, 26, 26, 255].into(),
    );
    imageops::replace(&mut all, &photos, 0, 0);
    for (below, above) in all.pixels_mut().zip(interface.pixels()) {
        below.blend(above);
    }
    if let Some(page) = page {
        // Where macOS would have it.
        let left = (all.width().saturating_sub(page.width())) / 2;
        imageops::replace(&mut all, &page, left.into(), 0);
    }
    all.save(to)
        .with_context(|| format!("saving {}", to.display()))
}
