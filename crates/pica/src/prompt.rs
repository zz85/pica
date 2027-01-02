//! Says on a photo what Pica would do with it, while the mouse rests on it or it's the
//! one that's selected. A click agrees.
//!
//! Only what's around the photo is looked at for that, so it makes no difference how
//! large the library is.

use crate::{
    culling::GREEN,
    settings::Setting,
    why::{self, DOUBTFUL},
    window::{Pica, SECONDARY},
};
use gpui::{
    Animation, AnimationExt as _, AppContext as _, Context, Div, ElementId, FontWeight,
    IntoElement, MouseButton, Pixels, Point, Stateful, Task, div, prelude::*, px, rgb, rgba,
};
use pica_library::{Advice, Among, Auto, Flag, Mark, Part, Readiness, Scope, Search, Show, Stack};
use std::{collections::HashSet, sync::Arc, time::Duration};

/// How long the mouse has to be on a photo.
const REST: Duration = Duration::from_millis(150);
/// The same after a click has brought another one there. It may have been the first of
/// two.
const LONG_REST: Duration = Duration::from_millis(450);
/// How many photos on each side of one are looked at with it.
const AROUND: usize = 60;
/// How wide photos have to be, in points, for all there is to say and do, for both of
/// what to do and why, or for the reason alone.
const WIDE: f32 = 210.0;
const NARROW: f32 = 160.0;
const TOO_NARROW: f32 = 90.0;
/// What a bar at the bottom covers.
const BAR: f32 = 52.0;

/// What's known about the photos that the user is looking at.
#[derive(Default)]
pub struct Prompting {
    /// Where the mouse is, and on which photo.
    at: Option<Point<Pixels>>,
    over: Option<u32>,
    /// It has rested there.
    rested: Option<u32>,
    resting: Option<Task<()>>,
    around: Option<(HashSet<u32>, Arc<Advice>)>,
    asking: Option<Task<()>>,
    /// The user has decided something since then.
    pub is_stale: bool,
}

impl Prompting {
    /// Whether something may come up in a moment.
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.resting.is_some() || self.asking.is_some()
    }

    /// Forgets everything about photos, which may be others by now.
    pub fn forget(&mut self) {
        *self = Self {
            at: self.at,
            ..Self::default()
        };
    }

    /// Never says again that these could go.
    pub fn keep(&mut self, photos: &[u32]) {
        if let Some((_, advice)) = &mut self.around {
            *advice = Arc::new(advice.without(photos));
        }
    }
}

/// The same words, when they aren't the first.
fn after_others(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|first| first.to_lowercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

/// What Pica would do with a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prompt {
    /// With the number of photos it's the best of.
    Pick(u32),
    /// With the most important reason.
    Reject(&'static str),
}

impl Pica {
    /// The mouse is somewhere on the photos, or not there any more.
    pub fn point_at(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        self.point_for(at, REST, cx);
    }

    /// There may be another photo now where the mouse is.
    pub fn point_again(&mut self, cx: &mut Context<Self>) {
        self.point_for(self.prompting.at, LONG_REST, cx);
    }

    /// The user goes on with keys, so it's no longer about where the mouse is.
    pub fn leave_mouse(&mut self) {
        (self.prompting.at, self.prompting.over) = (None, None);
        (self.prompting.rested, self.prompting.resting) = (None, None);
    }

    fn point_for(&mut self, at: Option<Point<Pixels>>, rest: Duration, cx: &mut Context<Self>) {
        self.prompting.at = at;
        let over = at.filter(|_| !self.is_free()).and_then(|at| {
            let stage = self.stage.borrow();
            let (x, y) = stage.in_grid(at);
            let position = stage.grid.camera.hit(x, y)?;
            stage.grid.photos().get(position as usize).copied()
        });
        if over == self.prompting.over {
            return;
        }
        self.prompting.over = over;
        if self.prompting.rested.take().is_some() {
            cx.notify();
        }
        if over.is_none() || !self.has(Setting::Prompts) {
            self.prompting.resting = None;
            return;
        }
        self.prompting.resting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |this, cx| {
                this.prompting.resting = None;
                this.prompting.rested = this.prompting.over;
                this.follow_prompt(cx);
                cx.notify();
            });
        }));
    }

    /// The photo that there may be something to say about, and whether that's because
    /// it's selected.
    fn prompted(&self) -> Option<(u32, bool)> {
        let is_elsewhere = self.is_free()
            || self.is_overview()
            || self.is_gathering()
            || self.current().is_some()
            || self.is_making()
            || self.dialog.is_some()
            || self.drag.is_some();
        let part = &self.view.part;
        if is_elsewhere || part.is_suggested() || *part == Part::Trash {
            return None;
        }
        if !self.has(Setting::Prompts) || self.status.judge() != Readiness::Ready {
            return None;
        }
        let stage = self.stage.borrow();
        let selection = &stage.grid.selection;
        let only = selection.cursor().filter(|_| selection.count() == 1);
        let only = only.filter(|photo| selection.contains(*photo));
        let photo = self.prompting.rested.or(only)?;
        let is_open = self.library.marks().get(photo).flag() == Flag::Undecided;
        is_open.then_some((photo, only == Some(photo)))
    }

    /// Why Pica would reject a photo that the user hasn't said anything about.
    pub fn could_go(&self, photo: u32) -> Option<&'static str> {
        if self.library.marks().get(photo) != Mark::default() {
            return None;
        }
        let (_, verdict) = self.advice_on(photo)?.reject(photo)?;
        Some(why::in_short(verdict))
    }

    /// What's known about a photo and those around it.
    fn advice_on(&self, photo: u32) -> Option<&Arc<Advice>> {
        let of_view = self.view.advice.as_ref();
        let around = self.prompting.around.as_ref();
        let around = around.filter(|(photos, _)| photos.contains(&photo));
        of_view.or(around.map(|(_, advice)| advice))
    }

    fn prompt_for(&self, photo: u32) -> Option<Prompt> {
        if let Some(why) = self.could_go(photo) {
            return Some(Prompt::Reject(why));
        }
        let advice = self.advice_on(photo)?;
        let of = advice.pick(photo);
        match self.view.filter.auto {
            Some(Auto::Best | Auto::Each) => Some(Prompt::Pick(of.unwrap_or(1))),
            // As long as Pica hasn't seen the others, it can't tell.
            _ if advice.review.waiting + advice.review.rest > 0 => None,
            _ => of.filter(|of| *of > 1).map(Prompt::Pick),
        }
    }

    /// Finds out what to say about the photo that the user is looking at, unless it's
    /// known already.
    pub fn follow_prompt(&mut self, cx: &mut Context<Self>) {
        let Some((photo, _)) = self.prompted().filter(|_| self.auto().is_none()) else {
            return;
        };
        let known = self.prompting.around.as_ref();
        let is_known = known.is_some_and(|(photos, _)| photos.contains(&photo));
        if is_known && !self.prompting.is_stale || self.prompting.asking.is_some() {
            return;
        }
        self.prompting.is_stale = false;
        let photos = self.around(photo);
        self.library.look_ahead(&photos);
        let among = Among {
            name: String::new(),
            photos: photos.clone(),
            part: Part::All,
            show: Show::Photos,
        };
        let scope = Scope {
            source: self.view.source,
            part: Part::Among(Arc::new(among)),
            ..Scope::default()
        };
        let photos: HashSet<u32> = photos.into_iter().collect();
        let advise = Arc::new(self.library.adviser());
        self.prompting.asking = Some(cx.spawn(async move |this, cx| {
            loop {
                let (advise, scope) = (advise.clone(), scope.clone());
                let found = cx.background_spawn(async move { advise(&scope, Search::Known) });
                let found = found.await;
                let is_done = this.update(cx, |this, cx| {
                    // Asking the same again wouldn't help.
                    let advice = found.unwrap_or_default();
                    let is_looking = advice.review.waiting + advice.review.rest > 0;
                    let is_done = !is_looking && !this.library.is_stacking();
                    this.prompting.around = Some((photos.clone(), Arc::new(advice)));
                    cx.notify();
                    let now = this.prompted().map(|(photo, _)| photo);
                    is_done || now.is_some_and(|photo| !photos.contains(&photo))
                });
                if !matches!(is_done, Ok(false)) {
                    break;
                }
                cx.background_executor().timer(REST * 2).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.prompting.asking = None;
                this.follow_prompt(cx);
            });
        }));
    }

    /// A photo with those before and after it, also if they're folded away.
    fn around(&self, photo: u32) -> Vec<u32> {
        let stage = self.stage.borrow();
        let photos = stage.grid.photos();
        let at = stage.grid.position_of(photo).unwrap_or(0) as usize;
        let near = at.saturating_sub(AROUND)..(at + AROUND).min(photos.len());
        let stacks = &stage.grid.list().stacks;
        let is_folded = |at: &usize| matches!(stacks.get(*at), Some(Stack::Folded(_)));
        let folded: Vec<u32> = near
            .clone()
            .filter(is_folded)
            .map(|at| photos[at])
            .collect();
        self.library.with_stacks(&photos[near], &folded)
    }

    /// What Pica would do with the photo that the user is looking at.
    pub fn prompt(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (photo, is_selected) = self.prompted()?;
        let prompt = self.prompt_for(photo)?;
        let stage = self.stage.borrow();
        let place = stage.grid.camera.place_of(stage.grid.position_of(photo)?);
        let points = |pixels: f64| (pixels / stage.room.scale) as f32;
        let (left, top) = (points(place.x), points(place.y));
        let (width, height) = (points(place.width), points(place.height));
        // All of it has to be seen, and a part of the photo with it.
        let has_bar = self.view.advice.is_some() || stage.grid.selection.count() > 0;
        let end = stage.grid_height() - if has_bar { BAR } else { 0.0 };
        let bottom = (top + height).min(end);
        if width < TOO_NARROW || bottom - top.max(0.0) < 48.0 {
            return None;
        }
        let (color, sign, word) = match prompt {
            Prompt::Pick(_) => (GREEN, "✓", "Pick"),
            Prompt::Reject(_) => (DOUBTFUL, "✕", "Reject"),
        };
        let why = match prompt {
            Prompt::Pick(0 | 1) => String::new(),
            Prompt::Pick(of) => format!("Best of {of}"),
            Prompt::Reject(why) => why.to_owned(),
        };
        // The sign says what to do, too.
        let (word, why) = match why.is_empty() {
            true => (word.to_owned(), None),
            false if width < NARROW => (why, None),
            false => (word.to_owned(), Some(after_others(&why))),
        };
        let button = |id: &'static str| -> Stateful<Div> {
            div()
                .id(id)
                .h(px(24.0))
                .px(px(9.0))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .rounded_full()
                .whitespace_nowrap()
                .bg(rgba(0x1a1a1ae6))
                .border_1()
                .border_color(rgb(color))
                .hover(|s| s.bg(rgb(0x3a3a3a)))
        };
        let agree = button("agree with this")
            .child(div().text_color(rgb(color)).child(sign))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(word))
            .children(why.map(|why| div().text_color(rgb(0xc8c8c8)).child(why)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let flag = match prompt {
                    Prompt::Pick(_) => Flag::Pick,
                    Prompt::Reject(_) => Flag::Reject,
                };
                this.mark_these(vec![photo], cx, |mark| mark.with_flag(flag));
            }));
        let keep = matches!(prompt, Prompt::Reject(_)) && width >= WIDE;
        let keep = keep.then(|| {
            button("keep this")
                .border_color(rgb(SECONDARY))
                .child("Keep")
                .on_click(cx.listener(move |this, _, _, cx| this.keep_these(vec![photo], cx)))
        });
        let buttons = div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(bottom - top - 32.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    // The photo below isn't meant.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(agree)
                    .children(keep),
            );
        let id = ElementId::NamedInteger("prompt".into(), photo.into());
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .h(px(height))
                // One that's selected has an outline already.
                .when(!is_selected, |s| s.border_2().border_color(rgb(color)))
                .child(buttons)
                .with_animation(id, Animation::new(REST), |s, part| s.opacity(part)),
        )
    }
}
