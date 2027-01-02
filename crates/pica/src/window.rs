//! The main window: what's being shown, and what happens on every action.

use crate::{
    blur::Blurring,
    browse::{Arrival, Browsing},
    clipboard::Clipboard,
    collage::{Dial, Workshop},
    console::Console,
    culling::survivor,
    dialog::Dialog,
    drag::Drag,
    editing::Editing,
    frame::Frame,
    improve::Improving,
    links::Links,
    lock::{self, Lock},
    map, measure,
    movie::Movie,
    people::People,
    photo_view::Gesture,
    play::{Playback, Sign, sign},
    player::{Projector, SKIP},
    prompt::Prompting,
    settings::Setting,
    shelf::Shelf,
    sign_in::Signing,
    stage::{SIDEBAR, Stage, TOOLBAR},
    stats::StatsPage,
    suggest::{self, Page, Suggesting},
    text, timeline,
    tray::Tray,
    update::Updates,
    viewer::Compare,
    views::{self, Arrangement, caption_in},
    yearly::Yearly,
    years::{self, month_of},
};
use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    Action, AnyElement, Context, EntityId, ExternalPaths, FocusHandle, FontWeight, KeyDownEvent,
    KeyUpEvent, MouseButton, MouseDownEvent, MouseMoveEvent, PathPromptOptions, PinchEvent,
    PromptLevel, ScrollEvent, SharedString, Task, TouchPhase, Window, actions, canvas, div,
    prelude::*, px, rgb, rgba,
};
use pica_edit::{Curve, auto::Fix};
use pica_grid::{Style, Touch};
use pica_library::{
    Auto, Change, Description, Door, EVERYTHING, Flag, Library, Part, Service, Show, Source, Stack,
    Status, Upscaler, View,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

actions!(
    pica,
    [
        LookAtFolder,
        ConnectAmazon,
        ConnectGoogle,
        ConnectICloud,
        Search,
        Places,
        Info,
        SamePhoto,
        Keep,
        CloseSource,
        ShowEverything,
        ShowLibrary,
        NextSource,
        PreviousSource,
        SelectAll,
        Deselect,
        Download,
        DownloadTo,
        Upload,
        CopyLink,
        ShareLink,
        StopSharing,
        ShowInFinder,
        ShowOnMap,
        ShowThings,
        ShowPeople,
        NamePerson,
        MoreLikeThis,
        Describe,
        Upscale,
        Favorite,
        Hide,
        ShowHidden,
        AddToAlbum,
        Discard,
        Recover,
        ZoomIn,
        ZoomOut,
        First,
        Last,
        PageUp,
        PageDown,
        Left,
        Right,
        Up,
        Down,
        ExtendLeft,
        ExtendRight,
        ExtendUp,
        ExtendDown,
        Open,
        Back,
        Done,
        ToggleEdit,
        NextPhoto,
        PreviousPhoto,
        ActualSize,
        WholePhoto,
        LookAround,
        TinyPlanet,
        ShowOriginal,
        SplitView,
        SideBySide,
        AutoEnhance,
        AutoBrightness,
        AutoContrast,
        AutoColor,
        RotateLeft,
        ChooseFocus,
        RotateRight,
        Mirror,
        Crop,
        SwapShape,
        CopyPhotos,
        PasteEdits,
        PasteSome,
        ResetEdits,
        SaveLook,
        Undo,
        Redo,
        Export,
        More,
        Less,
        MuchMore,
        MuchLess,
        ComparePhotos,
        ShowEdited,
        ShowAll,
        NextArrangement,
        ShowAllOfIt,
        TurnAround,
        SkipGaps,
        ToggleStrip,
        Collect,
        ShowTray,
        ShowIn,
        ToggleStack,
        ToggleStacks,
        TrashRejected,
        Settings,
        CheckForUpdates,
        Statistics,
        ToggleConsole,
        ShowMenu,
        CleanUp,
        AutoPick,
        RejectAll,
        KeepSuggested,
        MakeCollage,
        SaveCollage,
        ShuffleCollage,
        NextKind,
        NextPage,
        TurnPage,
        NextPaper,
        NameCollage,
        AddPhotos,
        TakeOut,
        SaveCollageTo,
        ShowCollages,
        ShowSavedCollage,
        NamePageSize,
        NextBorder,
        ToggleShadow,
        NextCaptions,
        PickColor,
        UseAsBackground,
        MakeLarge,
        ToFront,
        ToBack,
        TurnLeft,
        TurnRight,
        Smaller,
        Larger,
        MoreSpace,
        LessSpace,
        Rounder,
        LessRound,
        UndoCollage,
        RedoCollage,
        SuggestAlbums,
        NextSuggestions,
        PreviousSuggestions,
        OnThisDay,
        LookAtEverything,
        Play,
        SaveShow,
        PauseShow,
        PlayVideo,
        PlayClip,
        SkipBack,
        SkipOn,
        ToggleSound,
        NextEffect,
        PreviousEffect,
        Slower,
        Faster,
        Shuffle,
        ToggleDepth,
        ShowWall,
        ToggleMusic,
        ChooseMusic,
        FullScreen,
        Quit
    ]
);

/// Picks or rejects photos.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct Decide(pub Flag);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct Stars(pub u8);

/// Makes photos larger in a certain way.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct UpscaleWith(pub Upscaler);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct ShowOnly(pub Flag);

/// Shows only what Pica would pick or reject.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct ShowAuto(pub Auto);

#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct ShowStars(pub u8);

/// One of several places, by its number.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct Choose(pub u8);

/// Shows photos as a grid, a gallery or events.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = pica, no_json)]
pub struct Arrange(pub Arrangement);

/// There are two ways to its photos: signing in, and an export.
const GOOGLE: Door = Door {
    id: "google",
    service: "google",
    name: "Google Photos",
};
pub const BACKGROUND: u32 = 0x1a1a1a;
pub const PANEL: u32 = 0x242424;
pub const BORDER: u32 = 0x333333;
pub const HOVER: u32 = 0x2e2e2e;
pub const ACCENT: u32 = 0x0084ff;
/// Words that lead somewhere: the accent, light enough to read.
pub const LINK: u32 = 0x55aaff;
pub const SECONDARY: u32 = 0x888888;

/// How much of the grid a bar at the bottom covers.
const BAR: f32 = 52.0;

pub struct Pica {
    pub library: Rc<Library>,
    pub status: Status,
    pub view: Arc<View>,
    pub arrangement: Arrangement,
    pub stage: Rc<RefCell<Stage>>,
    pub editing: Editing,
    pub browsing: Browsing,
    pub dialog: Option<Dialog>,
    pub stats: StatsPage,
    pub console: Console,
    pub tray: Tray,
    pub play: Playback,
    pub blurring: Blurring,
    pub projector: Projector,
    pub movie: Movie,
    pub suggesting: Suggesting,
    pub prompting: Prompting,
    pub improving: Improving,
    pub people: People,
    pub workshop: Workshop,
    pub shelf: Shelf,
    pub drag: Option<Drag>,
    /// The curve before one of its points was dragged.
    pub dragged_curve: Option<Curve>,
    pub gesture: Gesture,
    pub clipboard: Clipboard,
    pub links: Links,
    pub focus: FocusHandle,
    /// The open or only selected photo, once it has been looked up.
    pub details: Option<(u32, Description)>,
    looking_up: Option<Task<()>>,
    /// A photo to go to as soon as it's in the list, and what happens to it then.
    pub awaited: Option<(u32, Arrival)>,
    pub lock: Lock,
    pub frame: Frame,
    pub signing: Signing,
    pub updates: Updates,
    pub yearly: Yearly,
    /// Shown for a moment. The number tells one from the next.
    pub said: Option<(u64, SharedString)>,
    /// The photo in the middle of each source, or of a part of it, when that was
    /// last shown.
    pub places: HashMap<(Option<i64>, Part, Show), u32>,
    /// A folded stack to compare the shots of, once they're all in the list.
    pub unfolding: Option<u32>,
    /// One that was only unfolded for that.
    pub unfolded: Option<u32>,
    pub measuring: bool,
    /// When the grid started to move by itself.
    moving: Option<Instant>,
}

impl Pica {
    pub fn new(
        dir: &Path,
        services: Vec<Arc<dyn Service>>,
        look_at: Option<PathBuf>,
        measuring: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Self> {
        let library = Library::open_with(services, dir, waker(cx, Self::library_changed))?;
        if let Some(folder) = look_at {
            library.look_at(&folder);
        }
        let ready = waker(cx, |_, cx| cx.notify());
        let stage = Stage::new(&library, ready, window, cx)?;
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        // Waits until everything is saved.
        cx.on_app_quit(|this, cx| {
            this.commit(cx);
            this.stage.borrow_mut().watch.leave();
            this.keep_collage(false);
            this.movie.leave();
            this.library.flush();
            this.library.leave_no_videos();
            this.updates.leave();
            async {}
        })
        .detach();
        Ok(Self {
            stage: Rc::new(RefCell::new(stage)),
            editing: Editing::new(),
            browsing: Browsing::default(),
            library: Rc::new(library),
            status: Status::default(),
            view: Arc::default(),
            arrangement: Arrangement::default(),
            dialog: None,
            stats: StatsPage::default(),
            console: Console::default(),
            tray: Tray::default(),
            play: Playback::default(),
            blurring: Blurring::default(),
            projector: Projector::default(),
            movie: Movie::default(),
            suggesting: Suggesting::default(),
            prompting: Prompting::default(),
            improving: Improving::default(),
            people: People::default(),
            workshop: Workshop::default(),
            shelf: Shelf::default(),
            drag: None,
            dragged_curve: None,
            gesture: Gesture::default(),
            clipboard: Clipboard::default(),
            links: Links::default(),
            focus,
            details: None,
            looking_up: None,
            awaited: None,
            lock: Lock::default(),
            frame: Frame::default(),
            signing: Signing::default(),
            updates: Updates::default(),
            yearly: Yearly::new(None),
            said: None,
            places: HashMap::new(),
            unfolding: None,
            unfolded: None,
            measuring,
            moving: None,
        })
    }

    fn library_changed(&mut self, cx: &mut Context<Self>) {
        let status = self.library.status();
        let online = |status: &Status| -> Vec<(i64, bool)> {
            status.sources.iter().map(|s| (s.id, s.online)).collect()
        };
        if online(&status) != online(&self.status) {
            self.stage.borrow_mut().pictures.retry();
        }
        if status.ready && !self.status.ready {
            if status.was_empty {
                // The first photos came later, and not because the app is slow.
                self.stage.borrow_mut().watch.launched = None;
            }
            self.unfold_sections();
            self.restore_view();
            self.bend_timeline();
            self.set_gaps();
            let film = self.has(Setting::FilmStrip);
            self.stage.borrow_mut().film.jump(film);
            self.begin_updates(cx);
            self.begin_days(cx);
        }
        self.status = status;
        if self.status.ready {
            self.look_into_tray();
        }
        self.tidy_trail();
        self.follow_sign_in(cx);
        for done in self.library.take_done() {
            self.cloud_did(done, cx);
        }
        self.forget_dropped();
        for (photo, full) in self.library.take_resized() {
            self.stage.borrow_mut().pictures.renew(photo, full);
        }
        let updated = self.library.take_updated();
        let view = self.library.view();
        let open = self.current();
        let is = (view.source, view.part.clone(), view.show);
        if self.status.ready && view.photos.is_empty() && is == self.library.shown() {
            // When there are some later, that won't tell how long the app took to start.
            self.stage.borrow_mut().watch.launched = None;
        }
        // Photos that aren't there any more make way for the next.
        let (mut next, mut selected) = (None, None);
        {
            let grid = &mut self.stage.borrow_mut().grid;
            // Another part of the library is only a moment away.
            let last = is == self.library.shown();
            if self.view.source != view.source {
                self.browsing.unfolded.extend(view.source);
            }
            if last && !Arc::ptr_eq(&view.photos, &self.view.photos) {
                let was = (self.view.source, self.view.part.clone(), self.view.show);
                let same_page = suggest::is_same_page(&was.1, &is.1);
                let same = (was.0, was.2) == (is.0, is.2) && same_page;
                let middle = grid.camera.center();
                let middle = (!grid.camera.at_top()).then(|| self.view.photos.get(middle as usize));
                let middle = middle.flatten().copied();
                if !same {
                    match middle {
                        Some(photo) => self.places.insert(was.clone(), photo),
                        None => self.places.remove(&was),
                    };
                    grid.selection.clear();
                }
                let before = grid.photos().clone();
                let cursor = grid.selection.cursor();
                grid.camera
                    .set_style(self.arrangement.style(&view.part, view.show));
                grid.show(views::list(&view), same);
                let gone = |photo: &u32| grid.position_of(*photo).is_none();
                let heir = |photo: u32| {
                    let best = views::best_of(&self.library, grid, photo);
                    best.or_else(|| survivor(photo, &before, &view.photos))
                };
                next = open.filter(gone);
                if same && let Some(photo) = next {
                    next = heir(photo);
                } else if same && grid.selection.count() == 0 {
                    selected = cursor.filter(gone).and_then(heir);
                } else {
                    next = None;
                }
                if !same {
                    let place = |photo: u32| {
                        let position = find(&before, photo)?;
                        views::same_place(&view, photo, *self.view.taken.get(position)?)
                    };
                    let same_photos = (was.0, &was.1) == (is.0, &is.1);
                    let event = match self.view.show {
                        Show::Event(photo) if same_photos => place(photo),
                        _ => None,
                    };
                    let known = self.places.get(&is);
                    let known = known.and_then(|&photo| grid.position_of(photo));
                    // Another view of the same photos goes to where it was in
                    // the one before, unless it goes back.
                    let to = match (view.show, event) {
                        // The map stays where it is.
                        _ if grid.camera.style() == Style::Map => None,
                        (Show::Event(_), _) => None,
                        (_, Some(event)) => known.or(Some(event)),
                        // Albums aren't in the order of time.
                        (Show::Albums(_), _) => known,
                        _ if same_photos && !matches!(was.2, Show::Albums(_)) => {
                            middle.and_then(place)
                        }
                        _ => known,
                    };
                    if let Some(position) = to {
                        grid.camera.jump_to(position);
                    }
                    if let Some(position) = event {
                        if view.show == Show::Events {
                            grid.selection.only(view.photos[position as usize]);
                        }
                        grid.camera.reveal(position);
                    }
                }
                self.view = view;
            }
            grid.refresh(&updated);
        }
        let here = |photo: u32| self.stage.borrow().grid.position_of(photo).is_some();
        let gone = open.is_some_and(|photo| !here(photo));
        if self.go_to_awaited(cx) {
            // That's where the user wants to be.
        } else if let Some(photo) = next {
            self.open_photo(photo, cx);
        } else if gone {
            // With the source it was in, perhaps.
            self.close_photo(cx);
        } else if let Some(photo) = selected {
            self.go_to(photo, true, cx);
        }
        self.sync_table();
        self.count_suggestions();
        self.count_advice();
        self.follow_suggestions(cx);
        self.point_again(cx);
        self.follow_prompt(cx);
        self.follow_days(true, cx);
        self.go_on_searching(cx);
        self.compare_unfolded(cx);
        self.play_awaited(cx);
        self.follow_collage(cx);
        self.follow_copied(cx);
        self.show_gathered();
        self.look_up(cx);
        cx.notify();
    }

    /// Goes to the photo that's to be shown as soon as it's in the list. Returns
    /// whether it is.
    pub fn go_to_awaited(&mut self, cx: &mut Context<Self>) -> bool {
        // Where it's awaited can be a moment away.
        let is = (self.view.source, self.view.part.clone(), self.view.show);
        let awaited = self.awaited.filter(|_| is == self.library.shown());
        let awaited = awaited.and_then(|(photo, arrival)| {
            let grid = &self.stage.borrow().grid;
            // Another version can stand for it, or the best of its stack.
            let shown = |photo: u32| {
                let best = || views::best_of(&self.library, grid, photo);
                grid.position_of(photo).map(|_| photo).or_else(best)
            };
            let versions = || self.library.versions(photo).into_iter().find_map(shown);
            // Or else the card of what it's part of.
            let event = || {
                let taken = self.library.taken(photo)?;
                let at = views::same_place(&self.view, photo, taken)?;
                self.view.photos.get(at as usize).copied()
            };
            let event = || (self.view.show == Show::Events).then(event).flatten();
            Some((shown(photo).or_else(versions).or_else(event)?, arrival))
        });
        let Some((photo, arrival)) = awaited else {
            return false;
        };
        self.awaited = None;
        self.go_to(photo, arrival != Arrival::Seen, cx);
        if self.is_map() && self.current().is_none() && arrival != Arrival::Back {
            // Close enough to see where that is.
            self.with_stage(cx, |stage| {
                if let Some(at) = stage.grid.position_of(photo) {
                    stage.grid.camera.jump_to(at);
                }
            });
        }
        true
    }

    /// Changes what's on screen, then redraws.
    pub fn with_stage(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Stage)) {
        change(&mut self.stage.borrow_mut());
        cx.notify();
    }

    /// Finds out more about the open or selected photo, if it's only one.
    pub fn look_up(&mut self, cx: &mut Context<Self>) {
        self.note_gathered();
        let only = {
            let stage = self.stage.borrow();
            let selection = &stage.grid.selection;
            let only = selection.cursor().filter(|_| selection.count() == 1);
            only.filter(|&photo| selection.contains(photo))
        };
        // It's most likely the next one to be opened.
        self.stage.borrow_mut().expect(only);
        self.follow_prompt(cx);
        let Some(photo) = self.current().or(only) else {
            (self.details, self.looking_up) = (None, None);
            self.library.describe_soon(None);
            self.portray(cx);
            return;
        };
        if self.has(Setting::Info) {
            self.observe(photo, cx);
        }
        let (describe, find) = (self.library.describer(), self.library.home_finder());
        let found = cx.background_spawn(async move {
            let homes = find(photo).unwrap_or_default();
            describe(photo).map(|found| (found, homes))
        });
        self.looking_up = Some(cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.looking_up = None;
                let is_new = found
                    .as_ref()
                    .is_ok_and(|(found, _)| found.caption.is_none());
                let is_new = is_new && this.has(Setting::Info);
                this.library.describe_soon(is_new.then_some(photo));
                let (found, homes) = found.ok().unzip();
                this.details = found.map(|found| (photo, found));
                this.browsing.homes = homes.unwrap_or_default();
                this.portray(cx);
                cx.notify();
            });
        }));
    }

    fn zoom_step(&mut self, steps: isize, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let (x, y) = stage.middle();
            let grid = &mut stage.grid;
            let chosen = grid.selection.cursor();
            let chosen = chosen.and_then(|photo| grid.position_of(photo));
            let camera = &mut grid.camera;
            let (x, y) = match (camera.style(), chosen) {
                (Style::Timeline, Some(at)) => (camera.timeline.hold(at).unwrap_or(x), y),
                (Style::Map, Some(at)) if steps > 0 && camera.map.pin_of(at).is_some() => {
                    camera.map.zoom_on(2.0f64.powi(steps as i32), at);
                    return;
                }
                _ => (x, y),
            };
            camera.step_level(steps, x, y);
        });
    }

    /// Goes on by so many screens, or to the end. That's down, or to the right on the
    /// timeline.
    fn go_far(&mut self, way: f64, screens: f64, cx: &mut Context<Self>) {
        if self.is_showing() {
            return self.leap_on_wall(way, screens, cx);
        }
        self.with_stage(cx, |stage| {
            let screen = stage.middle().1 * 2.0;
            let camera = &mut stage.grid.camera;
            let end = screens == f64::MAX;
            match camera.style() {
                Style::Timeline => camera.timeline.turn(way * screens.min(1e9)),
                Style::Map if end && camera.map.is_whole() => {}
                Style::Map if end => camera.map.show_whole(),
                Style::Map => camera.map.turn(way * screens),
                _ if end => camera.jump_to(if way < 0.0 { 0 } else { u32::MAX }),
                _ => camera.scroll_by(-way * screens * screen),
            }
        });
    }

    /// Moves to another photo.
    pub fn step(&mut self, step: Step, extend: bool, cx: &mut Context<Self>) {
        self.leave_mouse();
        self.with_stage(cx, |stage| {
            let grid = &stage.grid;
            let (count, style) = (grid.camera.count(), grid.camera.style());
            let Some(last) = count.checked_sub(1) else {
                return;
            };
            let cursor = grid.selection.cursor();
            let next = match cursor.and_then(|photo| grid.position_of(photo)) {
                Some(at) => match step {
                    step if matches!(style, Style::Timeline | Style::Map) => {
                        timeline::beside(stage, at, step)
                    }
                    Step::Back => at.saturating_sub(1),
                    Step::On => (at + 1).min(last),
                    Step::Up => grid.camera.layout().beside(at, false, count),
                    Step::Down => grid.camera.layout().beside(at, true, count),
                },
                None => grid.camera.center(),
            };
            match style {
                Style::Map => map::select(stage, next, extend, false),
                _ => select(stage, next, extend, false),
            }
            stage.grid.camera.reveal(next);
        });
        self.look_up(cx);
    }

    fn click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.finish_typing(false, cx);
        if self.is_timeline() {
            self.press_timeline(event, cx);
            return;
        }
        if self.is_map() {
            self.press_map(event, cx);
            return;
        }
        let (shift, mut toggle) = (event.modifiers.shift, event.modifiers.secondary(cx));
        let gathers = self.is_gathering() && !self.is_overview();
        toggle |= gathers;
        let touched = {
            let stage = self.stage.borrow();
            let (x, y) = stage.in_grid(event.position);
            stage.grid.touched(x, y)
        };
        match touched {
            Some(Touch::Stack(photo)) => {
                self.toggle_stack(photo, cx);
                return;
            }
            Some(Touch::Heading(section)) => {
                let twice = event.click_count == 2;
                self.click_heading(section, shift || toggle, twice, cx);
                return;
            }
            // The others are on the timeline.
            _ => {}
        }
        let mut hit = None;
        self.with_stage(cx, |stage| {
            let (x, y) = stage.in_grid(event.position);
            hit = stage.grid.camera.hit(x, y);
            match hit {
                // The second click of two changes nothing about the selection.
                Some(_) if event.click_count == 2 => {}
                Some(at) => select(stage, at, shift, toggle),
                None if gathers => {}
                None => stage.grid.selection.clear(),
            }
        });
        if event.click_count == 2 && !shift && !toggle && hit.is_some() {
            self.enter_photo(cx);
        }
        self.look_up(cx);
    }

    /// Asks where to show the photo below the mouse.
    fn click_right(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let photo = {
            let grid = &self.stage.borrow().grid;
            let (x, y) = self.stage.borrow().in_grid(event.position);
            let at = grid.camera.hit(x, y);
            at.and_then(|at| grid.photos().get(at as usize).copied())
        };
        let busy = self.is_overview() || self.is_gathering();
        let Some(photo) = photo.filter(|_| !busy) else {
            return;
        };
        // Others may be selected for something else.
        if !self.stage.borrow().grid.selection.contains(photo) {
            self.with_stage(cx, |stage| stage.grid.selection.only(photo));
            self.look_up(cx);
        }
        self.find_homes(photo, cx);
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let photos = stage.grid.photos().clone();
            if let Some(&last) = photos.last() {
                stage.grid.selection.range(&photos, last);
            }
        });
        self.look_up(cx);
    }

    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| stage.grid.selection.clear());
        self.look_up(cx);
    }

    fn scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_timeline() {
            self.scroll_timeline(event, cx);
            return;
        }
        if self.is_map() {
            self.scroll_map(event, cx);
            return;
        }
        let delta = f32::from(event.delta.pixel_delta(px(24.0)).y);
        let scale = window.scale_factor();
        self.with_stage(cx, |stage| {
            if event.modifiers.platform || event.modifiers.control {
                let (x, y) = stage.in_grid(event.position);
                stage
                    .grid
                    .camera
                    .zoom_by((delta as f64 * 0.006).exp(), x, y);
                stage.grid.camera.end_zoom();
            } else {
                stage.grid.camera.scroll_by((delta * scale) as f64);
            }
        });
        self.point_at(Some(event.position), cx);
    }

    fn pinch(&mut self, event: &PinchEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let (x, y) = stage.in_grid(event.position);
            stage
                .grid
                .camera
                .zoom_by((1.0 + event.delta as f64).max(0.1), x, y);
            if matches!(event.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                stage.grid.camera.end_zoom();
            }
        });
    }

    pub fn scrub(&mut self, y: gpui::Pixels, cx: &mut Context<Self>) {
        self.with_stage(cx, |stage| {
            let y = f32::from(y) - TOOLBAR;
            let height = stage.grid_height();
            let count = stage.grid.camera.count();
            stage.grid.camera.jump_to(years::position(y, count, height));
        });
    }

    pub fn look_at(&mut self, paths: &[PathBuf]) {
        for path in paths {
            // Of a photo, look at everything next to it.
            match path.parent().filter(|_| !path.is_dir()) {
                Some(folder) => self.library.look_at(folder),
                None => self.library.look_at(path),
            }
        }
    }

    pub fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Look".into()),
        };
        choose(options, cx, |this, paths, _| this.look_at(&paths));
    }

    /// Downloads the selected photos to the same folder as last time.
    fn download(&mut self, ask: bool, cx: &mut Context<Self>) {
        let photos = self.targets();
        if photos.is_empty() || !self.has_cloud() {
            return;
        }
        if let Some(folder) = self.status.downloads.as_ref().filter(|_| !ask) {
            self.library.download(photos, folder);
            return;
        }
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Download Here".into()),
        };
        choose(options, cx, |this, mut paths, _| {
            if let Some(folder) = paths.pop() {
                this.library.download(photos, &folder);
            }
        });
    }

    fn show_in_finder(&mut self, cx: &mut Context<Self>) {
        if self.is_making() {
            match &self.workshop.saved {
                Some(path) => cx.reveal_path(path),
                None => self.say("Save it first", cx),
            }
            return;
        }
        let copies = self.details.iter().flat_map(|(_, photo)| &photo.copies);
        let location = copies.filter_map(|copy| copy.location.as_ref()).next();
        if let Some(location) = location {
            cx.reveal_path(location);
        }
    }

    /// Cloud libraries that could be connected: one for each service, which may be
    /// for another account. Also what to call each.
    pub fn unconnected(&self) -> Vec<(Door, SharedString)> {
        let mut doors: Vec<Door> = self.library.doors().collect();
        let only_export = !doors.contains(&GOOGLE);
        doors.extend(only_export.then_some(GOOGLE));
        // Having an export of a library doesn't mean being connected to it.
        let enough = |s: &&Source| s.connects || only_export && s.service == Some(GOOGLE.id.into());
        let connected: Vec<&Source> = self.status.sources.iter().filter(enough).collect();
        doors.retain(|door| !connected.iter().any(|s| s.door.as_deref() == Some(door.id)));
        doors.dedup_by_key(|door| door.service);
        let offer = |door: Door| {
            let mut same = connected.iter().map(|s| s.service.as_deref());
            let name = match same.any(|service| service == Some(door.service)) {
                true => {
                    let company = door.name.split(' ').next().unwrap_or_default();
                    format!("Another {company} Account…").into()
                }
                false => door.name.into(),
            };
            (door, name)
        };
        doors.into_iter().map(offer).collect()
    }

    /// Shows a cloud library, or says how to get there.
    pub fn connect(&mut self, door: &str, cx: &mut Context<Self>) {
        if self.library.doors().any(|known| known.id == door) {
            self.library.connect(door);
        } else if door == GOOGLE.id {
            self.dialog = Some(Dialog::Takeout);
        }
        cx.notify();
    }

    /// Connects a library of a service again if that's necessary, or else another
    /// one, if there can be more.
    fn connect_service(&mut self, service: &'static str, cx: &mut Context<Self>) {
        let own = self.status.sources.iter();
        let mut own = own.filter(|s| s.connects && s.service.as_deref() == Some(service));
        let broken = own.find(|source| source.trouble.is_some());
        let broken = broken.and_then(|source| source.door.clone());
        let mut free = self.unconnected().into_iter().map(|(door, _)| door);
        let free = free.find(|door| door.service == service);
        let door = broken.unwrap_or_else(|| free.map_or(service, |door| door.id).to_owned());
        self.connect(&door, cx);
    }

    fn has_cloud(&self) -> bool {
        self.status.sources.iter().any(|s| s.service.is_some())
    }

    pub fn source(&self) -> Option<&Source> {
        let shown = self.view.source?;
        self.status.sources.iter().find(|s| s.id == shown)
    }

    fn keep(&mut self) {
        if let Some(source) = self.source().filter(|s| !s.kept) {
            self.library.keep(source.id);
        }
    }

    /// Closes a source. Asks first if it's part of the library.
    pub fn close(&mut self, source: i64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.status.sources.iter().find(|s| s.id == source) else {
            return;
        };
        let id = source.id;
        if !source.kept {
            self.library.close(id);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            &format!("Remove “{}” from Pica?", source.name),
            Some("The photos themselves stay where they are."),
            &["Remove", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if answer.await == Ok(0) {
                let _ = this.update(cx, |this, _| this.library.close(id));
            }
        })
        .detach();
    }

    /// Goes through the library and the sources, in the order of the sidebar.
    fn next_source(&mut self, by: isize) {
        let mut all = vec![Some(EVERYTHING), None];
        all.extend(self.sources_in_order().map(|s| Some(s.id)));
        let now = all.iter().position(|s| *s == self.view.source).unwrap_or(0);
        let next = (now as isize + by).rem_euclid(all.len() as isize);
        self.show_source(all[next as usize]);
    }

    /// Sources being looked at come first.
    pub fn sources_in_order(&self) -> impl Iterator<Item = &Source> {
        let sources = &self.status.sources;
        let looking = sources.iter().filter(|s| !s.kept);
        looking.chain(sources.iter().filter(|s| s.kept))
    }

    /// What moves, loads or is being found out, so that the window will look different in
    /// a moment.
    #[cfg(feature = "shot")]
    pub fn busy_with(&self) -> Vec<&'static str> {
        let stage = self.stage.borrow();
        let all = [
            ("moving", stage.watch.is_moving()),
            ("loading pictures", stage.pictures.is_busy()),
            (
                "the next photo",
                stage.show.as_ref().is_some_and(|show| show.waits()),
            ),
            ("the library", self.library.status().is_busy()),
            ("changing", self.library.is_changing()),
            ("sharpening", self.library.is_sharpening()),
            ("recognizing", self.library.is_recognizing()),
            ("meeting", self.library.is_meeting()),
            ("describing", self.library.is_describing()),
            ("upscaling", self.library.is_any_upscaling()),
            ("looking up", self.looking_up.is_some()),
            ("searching", self.is_searching()),
            ("asking", self.lock.is_asking()),
            ("choosing music", self.play.choosing),
            ("previews", self.editing.previews.is_busy()),
            ("improving", self.improving.is_busy()),
            ("suggesting", self.is_suggesting()),
            ("prompting", self.prompting.is_busy()),
            ("workshop", self.workshop.is_busy()),
            ("shelf", self.shelf.is_busy()),
            ("drawing", self.library.is_drawing()),
            ("catching up", self.library.is_catching_up()),
            ("stacking", self.library.is_stacking()),
            ("clipboard", self.clipboard.is_busy()),
            ("links", self.links.is_busy()),
            ("tray", self.tray.is_busy()),
            ("people", self.people.is_busy()),
            ("updates", self.updates.is_busy()),
            ("looking back", self.is_looking_back()),
        ];
        all.into_iter()
            .filter(|what| what.1)
            .map(|what| what.0)
            .collect()
    }

    fn measure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.view.photos.is_empty() {
            return;
        }
        let started = *self.moving.get_or_insert_with(Instant::now);
        if measure::step(started, self, cx) {
            window.request_animation_frame();
        } else {
            self.measuring = false;
            cx.quit();
        }
    }
}

/// Where to go from a photo.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    Back,
    On,
    Up,
    Down,
}

/// Where a photo is in a list.
fn find(photos: &[u32], photo: u32) -> Option<usize> {
    photos.iter().position(|p| *p == photo)
}

/// Selects the photo at a position, or everything up to it.
pub fn select(stage: &mut Stage, at: u32, extend: bool, toggle: bool) {
    let grid = &mut stage.grid;
    let photos = grid.photos().clone();
    let photo = photos[at as usize];
    let start = grid.selection.start().filter(|_| extend);
    if let Some(start) = start.and_then(|photo| grid.position_of(photo)) {
        let range = start.min(at) as usize..start.max(at) as usize + 1;
        grid.selection.range(&photos[range], photo);
    } else if toggle {
        grid.selection.toggle(photo);
    } else {
        grid.selection.only(photo);
    }
}

/// Something to call from any thread. Then `then` runs on this one, once for any
/// number of calls until it does.
pub fn waker(
    cx: &mut Context<Pica>,
    then: impl Fn(&mut Pica, &mut Context<Pica>) + 'static,
) -> impl Fn() + Send + Sync + 'static {
    let (wake, mut woken) = mpsc::unbounded();
    let waiting = Arc::new(AtomicBool::new(false));
    let asked = waiting.clone();
    cx.spawn(async move |this, cx| {
        while woken.next().await.is_some() {
            waiting.store(false, Ordering::Release);
            if this.update(cx, |this, cx| then(this, cx)).is_err() {
                break;
            }
        }
    })
    .detach();
    move || {
        if !asked.swap(true, Ordering::AcqRel) {
            let _ = wake.unbounded_send(());
        }
    }
}

/// Asks for files or folders. There are none if the user would rather not.
pub fn choose(
    options: PathPromptOptions,
    cx: &mut Context<Pica>,
    then: impl FnOnce(&mut Pica, Vec<PathBuf>, &mut Context<Pica>) + 'static,
) {
    #[cfg(not(feature = "shot"))]
    let answer = cx.prompt_for_paths(options);
    #[cfg(feature = "shot")]
    let answer = {
        let _ = options;
        async { anyhow::Ok(anyhow::Ok(crate::shot::chosen().map(|path| vec![path]))) }
    };
    cx.spawn(async move |this, cx| {
        let paths = answer.await.ok().and_then(Result::ok).flatten();
        let _ = this.update(cx, |this, cx| then(this, paths.unwrap_or_default(), cx));
    })
    .detach();
}

pub fn button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    let label = label.into();
    let button = div()
        .id(id)
        .px(px(9.0))
        .h(px(22.0))
        .flex_none()
        .flex()
        .items_center()
        .rounded_md()
        .bg(rgb(BORDER))
        .hover(|s| s.bg(rgb(0x404040)))
        .child(label.clone());
    called(button, label)
}

/// Hidden runs click on things by what they're called.
pub fn called(
    thing: gpui::Stateful<gpui::Div>,
    name: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    #[cfg(feature = "shot")]
    return thing.child(crate::shot::spot(name));
    #[cfg(not(feature = "shot"))]
    {
        let _ = name;
        thing
    }
}

/// One that fits in a line of small text.
pub fn small(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
) -> gpui::Stateful<gpui::Div> {
    button(id, label).h(px(18.0)).px(px(6.0))
}

pub fn overlay() -> gpui::Div {
    div()
        .absolute()
        .px(px(10.0))
        .py(px(5.0))
        .rounded_md()
        .bg(rgba(0x1a1a1add))
}

/// Has another frame follow this one.
fn go_on(window: &Window, pica: EntityId) {
    #[cfg(feature = "shot")]
    if crate::shot::go_on(pica) {
        return;
    }
    window.on_next_frame(move |_, cx| cx.notify(pica));
}

impl Render for Pica {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.measuring {
            self.measure(window, cx);
        }
        #[cfg(feature = "shot")]
        crate::shot::forget_spots();
        // The photos have the room above the console.
        self.frame.look(window);
        let alone = self.stage.borrow().is_playing();
        let console = px(if alone { 0.0 } else { self.console.height() });
        let mut room = window.viewport_size();
        room.height -= console;
        let has_bar = self.has_sight_bar() || self.is_gathering();
        let (moving, opened, made, panel, ground) = {
            let mut stage = self.stage.borrow_mut();
            stage.watch.frames = self.dialog != Some(Dialog::Stats);
            stage.tray = self.tray.height();
            // The bar with suggestions is always there.
            let covered = match suggest::page_of(&self.view.part) {
                Some(Page::CleanUp | Page::Idea) => BAR * window.scale_factor(),
                None if has_bar || self.view.advice.is_some() => BAR * window.scale_factor(),
                _ if matches!(self.view.part, Part::OnDay(_)) => BAR * window.scale_factor(),
                _ => 0.0,
            };
            stage.grid.camera.set_covered(covered.into());
            let moving = stage.tick(room, window.scale_factor());
            if moving {
                go_on(window, cx.entity_id());
            }
            let panel = stage.panel.is_on();
            (
                moving,
                stage.viewer.is_some().then(|| stage.opened()),
                stage.made(),
                panel,
                stage.ground.element(),
            )
        };
        if panel && self.current().is_some() {
            self.make_previews(cx);
        }
        self.draw_tray(cx);
        self.look_deeper(cx);
        self.follow_video();
        self.look_closer(cx);
        self.follow_show(moving, window, cx);
        let alone = self.stage.borrow().is_playing();
        let entity = cx.entity_id();
        let (stage, library) = (self.stage.clone(), self.library.clone());
        let secret = self.lock.is_open();
        let photos = canvas(
            |_, _, _| {},
            move |_, _, window, cx| {
                if secret {
                    lock::heed(window, cx);
                }
                let mut stage = stage.borrow_mut();
                if stage.draw() {
                    go_on(window, entity);
                }
                if let Some(photos) = stage.grid.take_unsharp() {
                    library.sharpen(photos);
                }
            },
        );
        let root = div()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            .key_context(self.context())
            .text_color(rgb(0xffffff))
            .text_size(px(12.0));
        let above = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(console)
            .child(div().absolute().size_full().children(ground))
            // Keeps the mouse from the view for the photos. AppKit would send it
            // whatever is dragged after a press there, and GPUI wouldn't hear of it.
            .child(div().absolute().size_full().occlude())
            .child(photos.absolute().size_full())
            .when(alone, |above| above.child(self.show_view(cx)));
        if alone {
            let root = self.actions(root, cx).child(above);
            return root.children(self.dialog(cx));
        }
        let above = above
            .when(opened != Some(1.0) && made != Some(1.0), |above| {
                let covered = opened.unwrap_or(0.0).max(made.unwrap_or(0.0));
                above.child(self.browser(1.0 - covered, cx))
            })
            .when_some(made, |above, made| above.child(self.collage_view(made, cx)))
            .when(opened.is_some() && made.is_none(), |above| {
                above.child(self.photo_view(window, cx))
            })
            .children(self.trouble(cx));
        self.actions(root, cx)
            .child(above)
            .children(self.console(cx))
            .children(self.darkness())
            .children(self.dialog(cx))
            .children(self.drag_listener(cx))
            .children(self.edges())
    }
}

impl Pica {
    /// Which keys do what depends on this. See [`crate::keys`].
    fn context(&self) -> &'static str {
        if self.is_showing() && self.dialog.is_none() {
            "play"
        } else if self.editing.typing.is_some() {
            "typing"
        } else if self.dialog == Some(Dialog::Stats) {
            "dialog stats"
        } else if self.dialog == Some(Dialog::Collages) {
            "dialog shelf"
        } else if matches!(self.dialog, Some(Dialog::Homes(_))) {
            "dialog homes"
        } else if self.dialog.is_some() {
            "dialog"
        } else if self.is_making() {
            "collage"
        } else if self.editing.crop.is_some() {
            "photo cropping"
        } else if self.video().is_some() {
            "photo video"
        } else if self.current().is_some() {
            "photo"
        } else if self.is_gathering() {
            "gathering"
        } else {
            "grid"
        }
    }

    fn actions(&self, root: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        /// An action and what it calls.
        macro_rules! on {
            ($root:expr, $($action:ident => |$this:ident, $cx:ident| $do:expr;)*) => {
                $root$(.on_action(cx.listener(|$this, _: &$action, _, $cx| $do)))*
            };
        }
        let root = on!(root,
            LookAtFolder => |this, cx| this.choose_folder(cx);
            ConnectAmazon => |this, cx| this.connect_service("amazon", cx);
            ConnectGoogle => |this, cx| this.connect_service(GOOGLE.service, cx);
            ConnectICloud => |this, cx| this.connect_service("icloud", cx);
            Search => |this, cx| this.start_search(cx);
            Places => |this, cx| this.toggle_places(cx);
            Info => |this, cx| this.toggle_info(cx);
            SamePhoto => |this, cx| this.link_selected(cx);
            Keep => |this, _cx| this.keep();
            ShowEverything => |this, _cx| this.show_source(Some(EVERYTHING));
            ShowLibrary => |this, _cx| this.show_source(None);
            NextSource => |this, _cx| this.next_source(1);
            PreviousSource => |this, _cx| this.next_source(-1);
            SelectAll => |this, cx| this.select_all(cx);
            Deselect => |this, cx| this.deselect(cx);
            Download => |this, cx| this.download(false, cx);
            DownloadTo => |this, cx| this.download(true, cx);
            Upload => |this, cx| this.ask_upload(cx);
            CopyLink => |this, cx| this.copy_link(cx);
            ShareLink => |this, cx| this.ask_link(true, cx);
            StopSharing => |this, cx| this.stop_sharing(cx);
            ShowOnMap => |this, cx| this.show_on_map(cx);
            Favorite => |this, cx| this.toggle_online(Change::Favorite(true), cx);
            Hide => |this, cx| this.toggle_online(Change::Hidden(true), cx);
            ShowHidden => |this, cx| this.go_to_hidden(cx);
            AddToAlbum => |this, cx| this.ask_album(cx);
            Discard => |this, cx| this.discard(cx);
            Recover => |this, cx| this.recover(cx);
            ShowInFinder => |this, cx| this.show_in_finder(cx);
            ShowIn => |this, cx| this.ask_home(cx);
            ShowThings => |this, cx| this.show_things(cx);
            ShowPeople => |this, cx| this.show_people(cx);
            NamePerson => |this, cx| this.name_person(cx);
            MoreLikeThis => |this, cx| this.find_similar(cx);
            Describe => |this, cx| this.describe_photos(cx);
            Upscale => |this, cx| this.upscale(None, cx);
            ZoomIn => |this, cx| match this.current() {
                Some(_) => this.zoom_photo_by(1.5, cx),
                None => this.zoom_step(1, cx),
            };
            ZoomOut => |this, cx| match this.current() {
                Some(_) => this.zoom_photo_by(1.0 / 1.5, cx),
                None => this.zoom_step(-1, cx),
            };
            First => |this, cx| this.go_far(-1.0, f64::MAX, cx);
            Last => |this, cx| this.go_far(1.0, f64::MAX, cx);
            PageUp => |this, cx| this.go_far(-1.0, 0.9, cx);
            PageDown => |this, cx| this.go_far(1.0, 0.9, cx);
            Left => |this, cx| match this.dialog {
                Some(Dialog::Homes(_)) => this.choose_home(|homes| homes.turn(-1), cx),
                Some(Dialog::Stats) => this.step_stats(-1, cx),
                Some(Dialog::Collages) => this.step_shelf(-1, 0, cx),
                _ => this.step(Step::Back, false, cx),
            };
            Right => |this, cx| match this.dialog {
                Some(Dialog::Homes(_)) => this.choose_home(|homes| homes.turn(1), cx),
                Some(Dialog::Stats) => this.step_stats(1, cx),
                Some(Dialog::Collages) => this.step_shelf(1, 0, cx),
                _ => this.step(Step::On, false, cx),
            };
            Up => |this, cx| match this.dialog {
                Some(Dialog::Collages) => this.step_shelf(0, -1, cx),
                Some(_) => this.choose_home(|homes| homes.step(-1), cx),
                None => this.step(Step::Up, false, cx),
            };
            Down => |this, cx| match this.dialog {
                Some(Dialog::Collages) => this.step_shelf(0, 1, cx),
                Some(_) => this.choose_home(|homes| homes.step(1), cx),
                None => this.step(Step::Down, false, cx),
            };
            ExtendLeft => |this, cx| this.step(Step::Back, true, cx);
            ExtendRight => |this, cx| this.step(Step::On, true, cx);
            ExtendUp => |this, cx| this.step(Step::Up, true, cx);
            ExtendDown => |this, cx| this.step(Step::Down, true, cx);
        );
        let root = on!(root,
            Open => |this, cx| match this.is_showing() {
                true if this.is_far() => this.with_show(cx, |show| show.enter()),
                true => this.stop_show(true, cx),
                false => this.enter_photo(cx),
            };
            Play => |this, cx| this.play(cx);
            SaveShow => |this, cx| this.plan_movie(cx);
            Quit => |this, cx| this.quit(cx);
            PauseShow => |this, cx| this.pause_show(cx);
            NextEffect => |this, cx| this.turn_effect(1, cx);
            PreviousEffect => |this, cx| this.turn_effect(-1, cx);
            Slower => |this, cx| match this.is_far() {
                true => this.step_on_wall((0, -1), cx),
                false => this.change_pace(true, cx),
            };
            Faster => |this, cx| match this.is_far() {
                true => this.step_on_wall((0, 1), cx),
                false => this.change_pace(false, cx),
            };
            Shuffle => |this, cx| this.shuffle(cx);
            ToggleDepth => |this, cx| this.toggle_depth(cx);
            ShowWall => |this, cx| this.show_wall(cx);
            ToggleMusic => |this, cx| this.toggle_music(cx);
            ChooseMusic => |this, cx| this.choose_music(cx);
            FullScreen => |this, cx| this.toggle_full(cx);
            Done => |this, cx| match this.dialog {
                Some(_) => this.accept(cx),
                None if this.is_gathering() => {
                    let card = this.stage.borrow().grid.selection.count() > 0;
                    match this.is_overview() && card {
                        true => this.open_selected(cx),
                        false => this.finish_gathering(cx),
                    }
                }
                None => this.finish_cropping(true, cx),
            };
            ToggleEdit => |this, cx| this.toggle_panel(cx);
            NextPhoto => |this, cx| this.turn_page(1, cx);
            PreviousPhoto => |this, cx| this.turn_page(-1, cx);
            ActualSize => |this, cx| this.zoom_photo(None, cx);
            WholePhoto => |this, cx| this.show_whole(cx);
            LookAround => |this, cx| this.look_around(false, cx);
            TinyPlanet => |this, cx| this.look_around(true, cx);
            ShowOriginal => |this, cx| this.hold_original(true, cx);
            SplitView => |this, cx| this.compare(Compare::Split(0.5), cx);
            SideBySide => |this, cx| this.compare(Compare::SideBySide, cx);
            AutoEnhance => |this, cx| this.improve(&Fix::ALL, cx);
            AutoBrightness => |this, cx| this.improve(&[Fix::Brightness], cx);
            AutoContrast => |this, cx| this.improve(&[Fix::Contrast], cx);
            AutoColor => |this, cx| this.improve(&[Fix::Color], cx);
            RotateLeft => |this, cx| this.rotate(false, cx);
            RotateRight => |this, cx| this.rotate(true, cx);
            Mirror => |this, cx| this.mirror(cx);
            Crop => |this, cx| this.start_cropping(cx);
            ChooseFocus => |this, cx| this.choose_focus(cx);
            SwapShape => |this, cx| this.swap_shape(cx);
            CopyPhotos => |this, cx| this.copy(cx);
            PasteEdits => |this, cx| match this.dialog {
                Some(Dialog::SignIn) => this.finish_sign_in(cx),
                Some(_) => {}
                None => this.paste(None, cx),
            };
            PasteSome => |this, cx| this.choose_paste(cx);
            ResetEdits => |this, cx| this.reset(cx);
            SaveLook => |this, cx| this.name_look(cx);
            Undo => |this, cx| this.undo(true, cx);
            Redo => |this, cx| this.undo(false, cx);
            Export => |this, cx| this.ask_export(cx);
            More => |this, cx| this.nudge(true, false, cx);
            Less => |this, cx| this.nudge(false, false, cx);
            MuchMore => |this, cx| this.nudge(true, true, cx);
            MuchLess => |this, cx| this.nudge(false, true, cx);
            ComparePhotos => |this, cx| this.compare_photos(cx);
            PlayVideo => |this, cx| this.play_video(cx);
            PlayClip => |this, cx| this.play_clip(cx);
            SkipBack => |this, cx| this.skip_video(-SKIP, cx);
            SkipOn => |this, cx| this.skip_video(SKIP, cx);
            ToggleSound => |this, cx| this.toggle_sound(cx);
            ShowEdited => |this, cx| this.show_edited(cx);
            ShowAll => |this, cx| this.show_all(cx);
            NextArrangement => |this, cx| match this.dialog {
                Some(_) => this.choose_home(|homes| homes.turn(1), cx),
                None => this.next_arrangement(cx),
            };
            ShowAllOfIt => |this, cx| this.show_all_of_it(cx);
            TurnAround => |this, cx| this.turn_around(cx);
            SkipGaps => |this, cx| this.skip_gaps(cx);
            Collect => |this, cx| this.collect(cx);
            ShowTray => |this, cx| this.show_tray(None, cx);
            ToggleStrip => |this, cx| this.switch(Setting::FilmStrip, cx);
            ToggleStack => |this, cx| this.toggle_this_stack(cx);
            ToggleStacks => |this, cx| this.toggle_stacks(cx);
            TrashRejected => |this, cx| this.trash_unwanted(cx);
            CleanUp => |this, cx| this.clean_up(cx);
            AutoPick => |this, cx| this.follow_auto(Auto::Best, cx);
            RejectAll => |this, cx| this.reject_all(cx);
            KeepSuggested => |this, cx| this.keep_suggested(cx);
            SuggestAlbums => |this, cx| this.suggest_albums(cx);
            NextSuggestions => |this, cx| this.next_suggestions(1, cx);
            PreviousSuggestions => |this, cx| this.next_suggestions(-1, cx);
            OnThisDay => |this, cx| this.show_today(cx);
            LookAtEverything => |this, cx| this.look_at_everything(cx);
            MakeCollage => |this, cx| this.new_collage(cx);
            SaveCollage => |this, cx| this.save_collage(cx);
            ShuffleCollage => |this, cx| this.shuffle_collage(cx);
            NextKind => |this, cx| this.next_kind(cx);
            NextPage => |this, cx| this.next_page(cx);
            TurnPage => |this, cx| this.turn_page_around(cx);
            NextPaper => |this, cx| this.next_paper(cx);
            NameCollage => |this, cx| this.name_collage(cx);
            AddPhotos => |this, cx| this.add_photos(cx);
            TakeOut => |this, cx| match this.dialog {
                Some(_) => this.remove_draft(cx),
                None => this.take_out(cx),
            };
            SaveCollageTo => |this, cx| this.save_collage_elsewhere(cx);
            ShowCollages => |this, cx| this.show_collages(cx);
            ShowSavedCollage => |this, cx| this.show_saved_collage(cx);
            NamePageSize => |this, cx| this.name_page_size(cx);
            NextBorder => |this, cx| this.next_border(cx);
            ToggleShadow => |this, cx| this.toggle_shadow(cx);
            NextCaptions => |this, cx| this.next_captions(cx);
            PickColor => |this, cx| this.pick_color(cx);
            UseAsBackground => |this, cx| this.use_as_background(cx);
            MakeLarge => |this, cx| this.make_large(cx);
            ToFront => |this, cx| this.raise_piece(true, cx);
            ToBack => |this, cx| this.raise_piece(false, cx);
            TurnLeft => |this, cx| this.turn_piece(-1.0, cx);
            TurnRight => |this, cx| this.turn_piece(1.0, cx);
            Smaller => |this, cx| this.grow_piece(-1, cx);
            Larger => |this, cx| this.grow_piece(1, cx);
            MoreSpace => |this, cx| this.turn_dial(Dial::Space, true, cx);
            LessSpace => |this, cx| this.turn_dial(Dial::Space, false, cx);
            Rounder => |this, cx| this.turn_dial(Dial::Round, true, cx);
            LessRound => |this, cx| this.turn_dial(Dial::Round, false, cx);
            UndoCollage => |this, cx| match this.dialog {
                Some(_) => this.restore_draft(cx),
                None => this.undo_collage(true, cx),
            };
            RedoCollage => |this, cx| this.undo_collage(false, cx);
            Settings => |this, cx| this.show_settings(cx);
            CheckForUpdates => |this, cx| this.check_for_updates(cx);
            Statistics => |this, cx| this.toggle_stats(cx);
            ToggleConsole => |this, cx| this.toggle_console(cx);
            ShowMenu => |this, cx| this.show_menu(cx);
        );
        root.on_action(cx.listener(|this, _: &Back, window, cx| this.back(window, cx)))
            .on_action(cx.listener(|this, Decide(flag): &Decide, _, cx| this.decide(*flag, cx)))
            .on_action(cx.listener(|this, Choose(number): &Choose, _, cx| {
                this.choose_home(|homes| homes.choose(*number as usize), cx);
            }))
            .on_action(cx.listener(|this, Stars(n): &Stars, _, cx| this.give_stars(*n, cx)))
            .on_action(cx.listener(|this, ShowAuto(auto): &ShowAuto, _, cx| {
                this.show_auto(*auto, cx);
            }))
            .on_action(cx.listener(|this, UpscaleWith(how): &UpscaleWith, _, cx| {
                this.upscale(Some(*how), cx);
            }))
            .on_action(cx.listener(|this, ShowOnly(flag): &ShowOnly, _, cx| {
                this.show_flag(*flag, cx);
            }))
            .on_action(cx.listener(|this, ShowStars(n): &ShowStars, _, cx| {
                this.show_stars(*n, cx);
            }))
            .on_action(cx.listener(|this, Arrange(to): &Arrange, _, cx| this.arrange(*to, cx)))
            .on_action(
                cx.listener(|this, _: &CloseSource, window, cx| match this.view.source {
                    _ if this.current().is_some() => this.close_photo(cx),
                    None | Some(EVERYTHING) => window.remove_window(),
                    Some(source) => this.close(source, window, cx),
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if this.type_key(event, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "\\" {
                    this.hold_original(false, cx);
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, _| this.look_at(paths.paths())))
            .drag_over::<ExternalPaths>(|style, _, _, _| style.opacity(0.6))
    }

    /// The sidebar, and everything around the grid.
    fn browser(&self, there: f32, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .size_full()
            .opacity(there)
            .flex()
            .child(self.sidebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.toolbar(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .child(self.photos(self.view.photos.is_empty(), cx))
                            .when(!self.is_free(), |row| row.child(self.years(cx))),
                    )
                    .children(self.tray_bar(cx)),
            )
    }
}

impl Pica {
    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, count) = self.heading();
        let looking = self.source().filter(|s| !s.kept);
        let page = suggest::page_of(&self.view.part);
        let (cleaning, ideas) = (page == Some(Page::CleanUp), page == Some(Page::Albums));
        // In a small window, what's needed least makes room for the rest.
        let filter = self.library.filter();
        let mut room = self.stage.borrow().grid_width() - 660.0;
        for (there, width) in [
            (looking.is_some(), 170.0),
            (self.way_out().is_some(), 60.0),
            (self.places().len() > 1, 60.0),
            (!filter.is_off(), 80.0),
            (filter.flag == Some(Flag::Reject), 120.0),
            (self.is_timeline(), 100.0),
            (self.person_shown().is_some(), 80.0),
            (self.own_album_shown().is_some(), 80.0),
        ] {
            room -= if there { width } else { 0.0 };
        }
        let has_order = room >= 0.0;
        let mut fits = |width: f32| {
            room -= width;
            room >= 0.0
        };
        let wall = fits(65.0);
        let has_autos = !self.view.part.is_suggested() && self.albums_shown().is_none();
        let autos = has_autos && fits(200.0);
        let stars = fits(95.0) || filter.stars > 0;
        let long = count.chars().count() as f32 * 6.5;
        let (count, zoom) = (fits(long.max(130.0)).then_some(count), fits(70.0));
        self.as_title(div(), cx)
            .h(px(TOOLBAR))
            .flex_none()
            .px(px(14.0))
            .flex()
            .items_center()
            .gap_2()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .children(self.way_back(cx))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            )
            .children(count.map(|count| {
                div()
                    .text_color(rgb(SECONDARY))
                    .whitespace_nowrap()
                    .child(count)
            }))
            .child(div().flex_1())
            .when(self.view.all > 0, |bar| {
                bar.when(wall, |bar| {
                    bar.child(
                        button("wall", "3D Wall")
                            .on_click(cx.listener(|this, _, _, cx| this.show_wall(cx))),
                    )
                })
                .child(
                    sign("play", Sign::Play).on_click(cx.listener(|this, _, _, cx| this.play(cx))),
                )
                .when(self.albums_shown().is_none() && !cleaning, |bar| {
                    bar.child(self.arrangements(cx))
                })
                .when(has_order && self.can_turn_around(), |bar| {
                    bar.child(self.order(cx))
                })
                .when(self.is_timeline(), |bar| bar.child(self.gaps(cx)))
                .when(!ideas && !cleaning, |bar| {
                    bar.child(self.filter_bar((autos, stars), cx))
                })
            })
            .children(self.name_button(cx))
            .children(self.rename_button(cx))
            // Its photos may be gone, but not other suggestions.
            .when(cleaning, |bar| bar.child(self.fault_bar(cx)))
            .when_some(looking, |bar, source| {
                let id = source.id;
                bar.child(
                    button("keep", "Keep in Library")
                        .bg(rgb(ACCENT))
                        .hover(|s| s.bg(rgb(0x3399ff)))
                        .on_click(cx.listener(move |this, _, _, _| this.library.keep(id))),
                )
                .child(
                    button("close", "Close").on_click(
                        cx.listener(move |this, _, window, cx| this.close(id, window, cx)),
                    ),
                )
            })
            .when(zoom, |bar| {
                let step =
                    |by| cx.listener(move |this: &mut Self, _, _, cx| this.zoom_step(by, cx));
                bar.child(button("out", "−").on_click(step(-1)))
                    .child(button("in", "+").on_click(step(1)))
            })
    }

    fn photos(&self, empty: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let date = self.whereabouts();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(
                div()
                    .id("photos")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_scroll(cx.listener(Self::scroll))
                    .on_pinch(cx.listener(Self::pinch))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::click))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::click_right))
                    .when(!self.is_free(), |photos| {
                        photos
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                if event.pressed_button.is_none() {
                                    this.point_at(Some(event.position), cx);
                                }
                            }))
                            .on_hover(cx.listener(|this, here: &bool, _, cx| {
                                if !here {
                                    this.point_at(None, cx);
                                }
                            }))
                    })
                    .when(self.is_free(), |photos| {
                        photos
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                if event.pressed_button.is_none() {
                                    this.hover(Some(event.position), cx);
                                }
                            }))
                            .on_hover(cx.listener(|this, here: &bool, _, cx| {
                                if !here {
                                    this.hover(None, cx);
                                }
                            }))
                            // Also when the mouse was quicker than the next frame.
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| this.drop_it(cx)),
                            )
                    }),
            )
            .when_some(date, |photos, date| {
                photos.child(
                    overlay()
                        .top(px(10.0))
                        .left(px(10.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(date),
                )
            })
            .when(empty, |photos| photos.child(self.nothing_here(cx)))
            .children(self.prompt(cx))
            .map(|photos| match self.gathering_bar(cx) {
                Some(bar) => photos.child(bar),
                None => photos
                    .children(self.bottom_bar(cx))
                    .children(self.suggestion_bar(cx))
                    .map(|photos| match self.advice_bar(cx) {
                        Some(bar) => photos.child(bar),
                        None => photos
                            .children(self.day_bar(cx))
                            .children(self.sight_bar(cx)),
                    })
                    .children(self.people_bar(cx))
                    .children(self.albums_bar(cx)),
            })
            .children(self.info(cx))
            .children(self.place_list(cx))
            .children(self.saying().map(|words| {
                let above_bar = div().absolute().left_0().right_0().bottom(px(30.0));
                above_bar.child(words)
            }))
    }

    /// What the first photo in view belongs to, if nothing else says so.
    fn whereabouts(&self) -> Option<SharedString> {
        let (first, style, covered) = {
            let stage = self.stage.borrow();
            let layout = stage.grid.camera.layout();
            let first = stage.first();
            let section = self.view.events.partition_point(|e| e.first <= first);
            let heading = layout.heading(section.saturating_sub(1) as u32);
            let style = match stage.grid.camera.style() {
                Style::Cards if !layout.is_rows() => Style::Squares,
                Style::Rows if !layout.is_rows() => Style::Squares,
                style => style,
            };
            (first, style, heading.is_some_and(|area| area.y < 0.0))
        };
        match style {
            Style::Timeline => None,
            Style::Map => self.off_the_map(),
            Style::Squares if self.is_overview() => None,
            Style::Squares => self.date(),
            // It has scrolled out of view.
            _ if covered => {
                let event = self.view.event_at(first)?;
                Some(caption_in(&self.view, event).title.into())
            }
            _ => None,
        }
    }

    /// The date of the first photo in view, as exact as there's use for.
    fn date(&self) -> Option<SharedString> {
        let stage = self.stage.borrow();
        let first = stage.first();
        let month = month_of(&self.view, first)?;
        let day = self.view.day(first)?;
        let large = stage.info.cell_px > 200.0;
        Some(
            if large {
                text::day(day)
            } else {
                text::month(month.year, month.month)
            }
            .into(),
        )
    }

    fn nothing_here(&self, cx: &mut Context<Self>) -> AnyElement {
        let scanning = self.status.scan.is_some();
        let hidden = self.view.all > 0;
        let suggested = self.nothing_suggested().or_else(|| self.nothing_seen());
        let suggested = suggested.filter(|_| !hidden);
        let message = match (self.status.ready, scanning) {
            (false, _) => return div().into_any_element(),
            _ if suggested.is_some() => suggested.unwrap_or_default(),
            _ if let Some(words) = self.nothing_advised() => words,
            _ if let Part::Found(found) = &self.view.part => self.nothing_found(found),
            _ if hidden => "No photos like that here",
            (_, true) => "Looking for photos…",
            _ if self.source().is_some() => "No photos here",
            _ => "Drop a folder here to look at the photos in it",
        };
        // It says so in the sidebar too, but here is where everyone looks.
        let source = self.source().filter(|_| !hidden);
        let trouble = source.and_then(|s| Some((s.door.clone()?, s.trouble.clone()?)));
        let listing = source.and_then(|source| self.listing(source));
        let that_day = self.nothing_that_day().filter(|_| !hidden);
        let message = match (&trouble, listing) {
            _ if that_day.is_some() => that_day.unwrap_or_default(),
            (_, Some(listing)) => listing,
            (Some((_, trouble)), None) => trouble.clone(),
            (None, None) => message.into(),
        };
        let ask = !hidden && !scanning && self.library.shown().1 == Part::All;
        let ask = ask && self.source().is_none() && suggested.is_none();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(rgb(SECONDARY))
            .child(
                div()
                    .max_w(px(420.0))
                    .text_center()
                    .text_size(px(14.0))
                    .child(message),
            )
            .children(trouble.map(|(door, _)| {
                button("again", "Connect Again")
                    .text_color(rgb(0xffffff))
                    .on_click(cx.listener(move |this, _, _, cx| this.connect(&door, cx)))
            }))
            .when(hidden, |middle| {
                middle.child(
                    button("all", "Show All")
                        .text_color(rgb(0xffffff))
                        .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                )
            })
            .when(ask, |middle| {
                middle.child(
                    div()
                        .flex()
                        .gap_2()
                        .text_color(rgb(0xffffff))
                        .child(
                            button("look", "Choose Folder…")
                                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                        )
                        .children(self.unconnected().into_iter().map(|(door, name)| {
                            button(door.id, name)
                                .on_click(cx.listener(|this, _, _, cx| this.connect(door.id, cx)))
                        })),
                )
            })
            .into_any_element()
    }

    /// What went wrong.
    fn trouble(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let error = self.status.error.clone()?;
        let left = if self.current().is_some() || self.is_making() {
            0.0
        } else {
            SIDEBAR
        };
        Some(
            overlay()
                .bottom(px(10.0))
                .left(px(left + 10.0))
                .right(px(10.0))
                .flex()
                .items_center()
                .gap_3()
                .border_1()
                .border_color(rgb(0xd0453a))
                .occlude()
                .child(div().flex_1().min_w_0().child(error))
                .child(
                    button("dismiss", "OK").on_click(cx.listener(|this, _, _, cx| {
                        this.library.dismiss_error();
                        this.status.error = None;
                        cx.notify();
                    })),
                ),
        )
    }

    /// What's selected, and what can be done with it.
    fn bottom_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let count = self.stage.borrow().grid.selection.count();
        if count == 0 || self.status.error.is_some() || self.is_overview() {
            return None;
        }
        let details = self.details.as_ref().filter(|_| count == 1);
        let about = match details {
            Some((_, photo)) => self.about_photo(photo, cx),
            None => div()
                .flex_1()
                .child(format!("{} selected", text::photos(count))),
        };
        let local = details.and_then(|(_, photo)| photo.copies.first());
        let local = local.is_some_and(|copy| copy.location.is_some());
        let cloud = self.has_cloud() && !local;
        let linkable = match details {
            Some((_, photo)) => {
                let others = photo.others.iter().flat_map(|(_, other)| &other.copies);
                let mut all = photo.copies.iter().chain(others);
                all.any(|copy| copy.service.is_some() && !copy.trashed)
            }
            None => self.cloud().is_some(),
        };
        let is_shared = details.is_some() && self.open_link().is_some();
        let stack = details.map_or(Stack::No, |(photo, _)| self.stack_at(*photo));
        let in_trash = self.view.part == Part::Trash;
        let here = self.cloud_for(&Change::Favorite(true));
        let here = here.map(|source| source.drive.clone());
        let copies = details.map_or(&[][..], |(_, photo)| &photo.copies);
        let mut copies = copies
            .iter()
            .filter(|copy| Some(&copy.drive) == here.as_ref());
        let favorite = copies.any(|copy| copy.favorite);
        let trash = Change::Trashed(!in_trash);
        // Below the timeline are its dates, but there's sky above it.
        let sky = self.is_timeline();
        Some(
            overlay()
                .when(sky, |bar| bar.top(px(10.0)))
                .when(!sky, |bar| bar.bottom(px(10.0)))
                .left(px(10.0))
                .right(px(10.0))
                .flex()
                .items_center()
                .gap_3()
                .occlude()
                .child(about)
                .children(self.group_buttons(cx))
                .child(self.judge_bar(details.map(|(photo, _)| *photo), cx))
                .when(count > 1, |bar| {
                    bar.child(
                        sign("play-these", Sign::Play)
                            .on_click(cx.listener(|this, _, _, cx| this.play(cx))),
                    )
                })
                .when(stack != Stack::No, |bar| {
                    let words = match stack {
                        Stack::Folded(_) => "Unfold",
                        _ => "Fold",
                    };
                    bar.child(
                        button("stack", words)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_this_stack(cx))),
                    )
                })
                .when(count > 1 || stack != Stack::No, |bar| {
                    bar.child(
                        button("compare", "Compare")
                            .on_click(cx.listener(|this, _, _, cx| this.compare_photos(cx))),
                    )
                })
                .when(count > 1 && !in_trash, |bar| {
                    bar.child(
                        button("collage", "Collage…")
                            .on_click(cx.listener(|this, _, _, cx| this.make_collage(cx))),
                    )
                })
                .when(count == 1, |bar| {
                    bar.child(
                        button("home", "Show In…")
                            .on_click(cx.listener(|this, _, _, cx| this.ask_home(cx))),
                    )
                })
                .when(
                    !in_trash && self.cloud_allows(&Change::Favorite(true)),
                    |bar| {
                        let change = Change::Favorite(true);
                        bar.child(
                            button("favorite", if favorite { "♥" } else { "♡" })
                                .text_size(px(15.0))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_online(change.clone(), cx);
                                })),
                        )
                    },
                )
                .when(!in_trash, |bar| {
                    bar.child(self.tray_button(cx)).child(
                        button("album", "Album…")
                            .on_click(cx.listener(|this, _, _, cx| this.ask_album(cx))),
                    )
                })
                .children(self.not_them().map(|words| {
                    button("discard", words)
                        .on_click(cx.listener(|this, _, _, cx| this.discard(cx)))
                }))
                .when(
                    self.cloud_allows(&trash) && self.person_shown().is_none(),
                    |bar| {
                        bar.child(match in_trash {
                            true => button("recover", "Put Back")
                                .on_click(cx.listener(|this, _, _, cx| this.recover(cx))),
                            false => button("discard", "⌫")
                                .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                        })
                    },
                )
                .when(local && !self.upload_targets().is_empty(), |bar| {
                    bar.child(
                        button("upload", "Upload…")
                            .on_click(cx.listener(|this, _, _, cx| this.ask_upload(cx))),
                    )
                })
                .when(cloud, |bar| {
                    bar.child(
                        button("download", "Download")
                            .on_click(cx.listener(|this, _, _, cx| this.download(false, cx))),
                    )
                })
                .when(linkable, |bar| {
                    // Nobody should forget what others can see.
                    let words = if is_shared { "Shared…" } else { "Link…" };
                    bar.child(
                        button("link", words)
                            .when(is_shared, |button| button.text_color(rgb(ACCENT)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask_link(is_shared, cx);
                            })),
                    )
                })
                .child(button("copy", "Copy").on_click(cx.listener(|this, _, _, cx| this.copy(cx))))
                .child(
                    button("export", "Export…")
                        .on_click(cx.listener(|this, _, _, cx| this.ask_export(cx))),
                )
                .child(
                    button("edit", "Edit")
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_panel(cx))),
                ),
        )
    }

    /// The strip of years. Click or drag to go somewhere.
    fn years(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let stage = self.stage.borrow();
        let height = stage.grid_height();
        let scrubbing = matches!(self.drag, Some(Drag::Years));
        let count = self.view.photos.len() as u32;
        let here = years::place(stage.grid.camera.progress(), count, height);
        let bubble = scrubbing.then(|| self.date()).flatten();
        let years = years::years(&self.view, height);
        let label = |y: f32, color: u32| {
            div()
                .absolute()
                .top(px(y - 7.0))
                .right(px(10.0))
                .text_size(px(10.0))
                .line_height(px(14.0))
                .text_color(rgb(color))
        };
        div()
            .id("years")
            .relative()
            .w(px(years::WIDTH))
            .h_full()
            .flex_none()
            .bg(rgb(BACKGROUND))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    this.start_drag(Drag::Years, event.position, cx);
                }),
            )
            .children(
                years
                    .into_iter()
                    .map(|(y, year)| label(y, SECONDARY).child(year.to_string())),
            )
            .when(count > 0, |strip| {
                strip.child(
                    div()
                        .absolute()
                        .top(px(here - 1.0))
                        .right_0()
                        .w(px(if scrubbing { 44.0 } else { 8.0 }))
                        .h(px(2.0))
                        .bg(rgb(ACCENT)),
                )
            })
            .when_some(bubble, |strip, date| {
                strip.child(
                    overlay()
                        .top(px((here - 14.0).clamp(4.0, (height - 34.0).max(4.0))))
                        .right(px(years::WIDTH))
                        .bg(rgb(ACCENT))
                        .whitespace_nowrap()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(date),
                )
            })
    }
}
