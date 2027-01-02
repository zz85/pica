//! Saves a picture of the window, to see the interface without a screen.
//!
//! GPUI draws everything but the photos, and the stage draws those. They're put
//! together here the way the window does it: photos below.

use crate::{WINDOW, watch::BUDGET, webpage::look, window::Pica};
use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, AppContext as _, AsyncWindowContext, Bounds, Canvas, Context, EntityId, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, SharedString, Styled as _, TouchPhase, Window, canvas, point, px,
    size,
};
use image::{Pixel as _, RgbaImage, imageops};
use pica_cloud::pretend::Pretend;
use pica_library::{Service, dates, update::Releases};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

#[cfg_attr(target_os = "macos", path = "shot/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "shot/other.rs")]
mod system;

use system::Mouse;

/// What takes longer than this many seconds isn't waited for. Elsewhere, there may be no
/// graphics card, and then it takes minutes to make a video.
const LONGEST: f64 = if cfg!(target_os = "macos") {
    90.0
} else {
    300.0
};
/// Frames without a change after a step, and before a picture is taken.
const BREATH: u32 = 12;
const CALM: u32 = 36;
/// So few are enough if they take longer than that many would on a screen.
const FEWEST: u32 = 3;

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
    /// `click:x,y`, in points, or `click:Show_In…` for what says that.
    Click(Place, usize),
    /// `right:x,y`, with the other button.
    RightClick(Place),
    /// `drag:x,y>x,y`, or `hold:` to not let go. `alt-drag:` holds the option key.
    Drag(Point<Pixels>, Point<Pixels>, &'static str),
    /// `move:x,y`.
    Move(Place),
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

/// Where to go with the mouse.
#[derive(Clone, Copy)]
enum Place {
    At(Point<Pixels>),
    /// To a button, wherever it is. Words are as wide as the font of a system.
    Words(&'static str),
}

impl Place {
    fn parse(text: &'static str) -> Self {
        let place = text.split_once(',').map(|(x, y)| (x.parse(), y.parse()));
        match place {
            Some((Ok(x), Ok(y))) => Self::At(point(px(x), px(y))),
            _ => Self::Words(text),
        }
    }

    fn find(self) -> Result<Point<Pixels>> {
        let words = match self {
            Self::At(at) => return Ok(at),
            Self::Words(words) => words.replace('_', " "),
        };
        let spot = SPOTS.with_borrow(|spots| spots.get(&*words).copied());
        let spot = spot.with_context(|| format!("nothing says “{words}”"))?;
        Ok(spot.center())
    }
}

/// Put on something that can be clicked, this notes where that is. If there are
/// several with the same words, it's the last one, which is in front of the others.
pub fn spot(words: impl Into<SharedString>) -> Canvas<()> {
    let words = words.into();
    let note = move |bounds, _: &mut Window, _: &mut App| {
        SPOTS.with_borrow_mut(|spots| _ = spots.insert(words.clone(), bounds));
    };
    canvas(note, |_, (), _, _| {}).absolute().inset_0()
}

/// What was on the screen before may not be there any more.
pub fn forget_spots() {
    SPOTS.with_borrow_mut(HashMap::clear);
}

thread_local! {
    static SPOTS: RefCell<HashMap<SharedString, Bounds<Pixels>>> = RefCell::default();
    static LENDS: Cell<bool> = const { Cell::new(false) };
    static COPIED: Cell<Option<&'static str>> = const { Cell::new(None) };
    /// Whether the app works by itself, and what has to be drawn in the next frame then.
    static DRAWS: Cell<bool> = const { Cell::new(false) };
    static NEXT: Cell<Option<EntityId>> = const { Cell::new(None) };
    static FOLDER: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Whether videos are opened in another app, as where Pica can't play them.
pub fn lends_videos() -> bool {
    LENDS.get()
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
            Some(("click", to)) => Self::Click(Place::parse(to), 1),
            Some(("double", to)) => Self::Click(Place::parse(to), 2),
            Some(("right", to)) => Self::RightClick(Place::parse(to)),
            Some(("move", to)) => Self::Move(Place::parse(to)),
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
                    platform: how == "cmd-scroll" && cfg!(target_os = "macos"),
                    control: how == "cmd-scroll" && !cfg!(target_os = "macos"),
                    ..Modifiers::default()
                };
                Self::Scroll(at(from)?, at(by)?, held)
            }
            _ => Self::Press(Keystroke::parse(crate::system::key(step))?),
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
            Self::Move(place) => {
                let at = place.find()?;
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
            Self::Click(place, times) => {
                let at = place.find()?;
                cx.update(|window, cx| window.dispatch_event(to(at, false), cx))?;
                let held = Modifiers::default();
                let mouse = cx.update(|window, _| Mouse::new(window, held))??;
                for count in 1..=times {
                    mouse.send(Deed::Press, at, count, cx)?;
                    mouse.send(Deed::LetGo, at, count, cx)?;
                }
            }
            Self::RightClick(place) => {
                let at = place.find()?;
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
                let held = Modifiers {
                    alt: how == "alt-drag",
                    ..Modifiers::default()
                };
                let mouse = cx.update(|window, _| Mouse::new(window, held))??;
                mouse.send(Deed::Press, from, 1, cx)?;
                // What follows the mouse is there after the next frame.
                cx.update(frame)?;
                for step in 1..=10 {
                    let at = from + (to_here - from) * (step as f32 / 10.0);
                    mouse.send(Deed::Drag, at, 1, cx)?;
                }
                if how != "hold" {
                    mouse.send(Deed::LetGo, to_here, 1, cx)?;
                }
            }
        }
        Ok(())
    }
}

/// What a hand does with the left button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Deed {
    Press,
    Drag,
    LetGo,
}

/// Something moves, so there has to be another frame. Returns false if the window has to take
/// care of that. A window on a screen would also draw frames of its own, and everything
/// would take twice as long.
pub fn go_on(pica: EntityId) -> bool {
    NEXT.set(Some(pica));
    DRAWS.get()
}

/// Draws a frame, whether the window is on a screen or not.
fn frame(window: &mut Window, cx: &mut App) {
    window.simulate_next_frame(cx);
    if let Some(pica) = NEXT.take() {
        cx.notify(pica);
    }
    window.draw(cx).clear(cx);
}

/// How many seconds have gone by. A slideshow doesn't jump where a frame takes long, and a
/// video takes a moment to begin. So as long as there's one, its own time counts.
struct Clock {
    last: Cell<Instant>,
    other: Cell<Option<f64>>,
    all: Cell<f64>,
}

impl Clock {
    fn new() -> Self {
        Self {
            last: Cell::new(Instant::now()),
            other: Cell::default(),
            all: Cell::default(),
        }
    }

    /// Has to be asked after every frame. Returns how long that took, and all seconds.
    fn look(&self, pica: &Pica) -> (f64, f64) {
        let frame = self.last.replace(Instant::now()).elapsed().as_secs_f64();
        let now = pica.show_clock().or_else(|| pica.video_clock());
        let passed = match (self.other.replace(now), now) {
            (Some(before), Some(now)) => (now - before).max(0.0),
            _ => frame,
        };
        self.all.set(self.all.get() + passed);
        (frame, self.all.get())
    }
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
            "--videos" => LENDS.set(value == "elsewhere"),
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
        DRAWS.set(true);
        // The interface and the photos are two pictures that are put together here. Where
        // letters have colored edges, as on Linux, they say nothing about how much of what's
        // behind them can be seen.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        system::hide(window);
        // It may have been made to fit the screen, and pictures have to be the same
        // on every one.
        let size = self.size.map(|(width, height)| size(px(width), px(height)));
        window.resize(size.unwrap_or(WINDOW));
        cx.spawn_in(window, async move |pica, cx| {
            let _ = pica.update(cx, |pica, _| {
                let mut stage = pica.stage.borrow_mut();
                stage.offscreen = Some(stage.texture((1, 1)));
            });
            // Frames since something has changed, and how many seconds they took.
            let still = Rc::new(Cell::new((0, 0.0)));
            let changes = Rc::new(Cell::new(0));
            if let Some(pica) = pica.upgrade() {
                let still = still.clone();
                let changes = changes.clone();
                let note = move |_, _: &mut App| {
                    still.set((0, 0.0));
                    changes.set(changes.get() + 1);
                };
                let _ = cx.update(|_, cx| cx.observe(&pica, note).detach());
            }
            // Time passes at 120 frames a second.
            let pass = async |cx: &mut AsyncWindowContext, is_over: &dyn Fn(&Pica) -> bool| {
                let took = |pica: &mut Pica, _: &mut Context<Pica>, started: Instant| {
                    let took = started.elapsed();
                    let frames = &mut pica.stage.borrow_mut().frames;
                    frames.push((started, took.as_secs_f64() * 1e3));
                    // Without a graphics card, drawing takes all of the processor. What
                    // it's waiting for needs some of that, too.
                    if took > BUDGET { took } else { BUDGET - took }
                };
                loop {
                    let started = Instant::now();
                    // A message that fades isn't a change. What matters is known
                    // to be busy.
                    let before = still.get();
                    // The console shouldn't tell that this frame is slow while nothing
                    // moves. There's only one as this asks for it, and telling about it
                    // would lead to another.
                    let _ = pica.update(cx, |pica, _| {
                        let watch = &mut pica.stage.borrow_mut().watch;
                        watch.quiet |= !watch.is_moving();
                    });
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
                let (started, clock) = (Instant::now(), Clock::new());
                let late = || started.elapsed().as_secs_f64() > LONGEST;
                pass(cx, &|pica| clock.look(pica).1 >= seconds || late()).await;
            };
            // Until nothing has changed for so many frames. A slideshow that plays
            // never comes to rest, so that gets as many seconds as `moving`.
            let settle = async |cx: &mut AsyncWindowContext, frames: u32, moving: f64| {
                let started = Instant::now();
                still.set((0, 0.0));
                changes.set(0);
                let clock = Clock::new();
                // How many frames it was busy with each thing.
                let why = RefCell::new(BTreeMap::<&str, u32>::new());
                let passed = Cell::new(0);
                pass(cx, &|pica| {
                    passed.set(passed.get() + 1);
                    let took = started.elapsed().as_secs_f64();
                    let (frame, played) = clock.look(pica);
                    // Someone who goes on doesn't wait for what a service has to say,
                    // or for a video.
                    let slow = pica.browsing.is_asking()
                        || pica.movie.is_making()
                        || pica.is_fetching_video()
                        || look::is_loading();
                    // Nor for something they'd have to do elsewhere.
                    let waits = pica.library.status().ask.is_some();
                    let mut busy = pica.busy_with();
                    if waits {
                        busy.clear();
                    }
                    if (slow || waits) && frames == CALM {
                        busy.push("something slow");
                    }
                    for what in &busy {
                        *why.borrow_mut().entry(what).or_default() += 1;
                    }
                    let (calm, seconds) = still.get();
                    still.set(match busy.is_empty() {
                        true => (calm + 1, seconds + frame),
                        false => (0, 0.0),
                    });
                    let (calm, seconds) = still.get();
                    let long = calm >= FEWEST && seconds >= frames as f64 / 60.0;
                    let plays = pica.is_show_moving() && played >= moving;
                    // How far a video is, is told again and again.
                    let fetches = pica.is_fetching_video() && busy.is_empty();
                    let goes_on = fetches && passed.get() >= FEWEST && took >= frames as f64 / 60.0;
                    calm >= frames || long || plays || goes_on || took > LONGEST
                })
                .await;
                let took = started.elapsed().as_secs_f64();
                if took > LONGEST / 10.0 {
                    let end = match took > LONGEST {
                        true => "something never came to rest".into(),
                        false => format!("it came to rest after {took:.0} s"),
                    };
                    let (passed, changes) = (passed.get(), changes.get());
                    let why = why.borrow();
                    eprintln!("{end}: {passed} frames, {changes} changes, busy with {why:?}");
                }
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
            let saved = match system::interface(cx).await {
                Ok(interface) => pica.update(cx, |pica, _| save(pica, &interface, page, &to)),
                Err(error) => Err(error),
            };
            if let Ok(Err(error)) | Err(error) = saved {
                eprintln!("can't take a picture: {error:#}");
            }
            let _ = cx.update(|_, cx| cx.quit());
        })
        .detach();
    }
}

fn save(
    pica: &mut Pica,
    interface: &RgbaImage,
    page: Option<RgbaImage>,
    to: &PathBuf,
) -> Result<()> {
    println!("previews made: {}", pica.editing.previews.rounds);
    let mut names = SPOTS.with_borrow(|spots| Vec::from_iter(spots.keys().cloned()));
    names.sort();
    println!("on screen: {}", names.join("|"));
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
