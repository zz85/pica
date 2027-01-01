//! What the user can choose about how Pica works. Only things that are a matter
//! of taste: anything else, Pica works out.

use crate::{
    dialog::{Dialog, chip, choices},
    editing::SECTIONS,
    lock,
    window::{ACCENT, HOVER, Pica, SECONDARY},
};
use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};
use pica_edit::Group;
use pica_library::HAS_VISION;
use std::time::Duration;

/// How long taking all shots of a stack can have lasted, in seconds: a burst, a
/// try or two, or everyone in front of the monument, one after the other.
const SPANS: [(u64, &str); 4] = [
    (5, "5 seconds"),
    (30, "30 seconds"),
    (120, "2 minutes"),
    (600, "10 minutes"),
];
const SPAN: &str = "stack seconds";
const USUAL_SPAN: u64 = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    EditAtOnce,
    AllLooks,
    AllSections,
    Stacks,
    Fisheye,
    Hidden,
    FilmStrip,
    ScrollThrough,
    DockedInfo,
    Prompts,
    /// Only where that's possible.
    Updates,
    /// Has a key of its own, so it isn't among the settings.
    Info,
}

impl Setting {
    const ALL: [Self; 11] = [
        Self::EditAtOnce,
        Self::FilmStrip,
        Self::ScrollThrough,
        Self::DockedInfo,
        Self::Prompts,
        Self::AllLooks,
        Self::AllSections,
        Self::Fisheye,
        Self::Hidden,
        Self::Updates,
        // What belongs to it is below it.
        Self::Stacks,
    ];

    /// What the catalog calls it.
    fn name(self) -> &'static str {
        match self {
            Self::EditAtOnce => "edit at once",
            Self::AllLooks => "all looks",
            Self::AllSections => "all sections",
            Self::Stacks => "stacks",
            Self::Fisheye => "fisheye",
            Self::Hidden => "hidden photos",
            Self::FilmStrip => "film strip",
            Self::ScrollThrough => "scroll through",
            Self::DockedInfo => "docked info",
            Self::Prompts => "prompts",
            Self::Updates => "updates",
            Self::Info => "info",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::EditAtOnce => "Open photos ready to edit",
            Self::AllLooks => "Show all looks together",
            Self::AllSections => "Unfold every section",
            Self::Stacks => "Stack similar shots",
            Self::Fisheye => "Bend the timeline around the mouse",
            Self::Hidden => "Offer hidden photos",
            Self::FilmStrip => "Show a strip of photos below an open one",
            Self::ScrollThrough => "Scroll through open photos",
            Self::DockedInfo => "Show Info above the histogram",
            Self::Prompts => "Say on photos what Pica would pick or reject",
            Self::Updates => "Look for newer versions of Pica",
            Self::Info => "Show all about a photo",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::EditAtOnce => "With the adjustments beside them. E hides those.",
            Self::AllLooks => "Film, black & white and the rest in one list, without tabs.",
            Self::AllSections => "Sliders, curves, mixer and all. You can still fold them.",
            Self::Stacks => "The best stands for all of them. S unfolds a stack.",
            Self::Fisheye => "Without this, only the photo below it comes forward.",
            Self::Hidden => "In the sidebar, behind Touch ID or your Mac's password.",
            Self::FilmStrip => "Scroll over it to go past many. V shows or hides it.",
            Self::ScrollThrough => "Up and down goes to the next ones. Without this, it zooms.",
            Self::DockedInfo => "While editing, instead of over the photo. I shows or hides it.",
            Self::Prompts => "While the mouse rests on one, or one is selected.",
            Self::Updates => "Once a day, at GitHub. It learns nothing about your photos.",
            Self::Info => "Where it is, and what's known about it there.",
        }
    }

    /// Whether this system has what it's about.
    fn is_here(self) -> bool {
        match self {
            Self::Prompts => HAS_VISION,
            Self::Hidden => lock::ASKS,
            _ => true,
        }
    }

    /// What it is until the user says otherwise.
    fn is_on_at_first(self) -> bool {
        use Setting::*;
        matches!(self, Stacks | Fisheye | FilmStrip | ScrollThrough | Prompts)
    }
}

impl Pica {
    pub fn has(&self, setting: Setting) -> bool {
        let chosen = self.library.setting(setting.name());
        let is_on = chosen.map_or(setting.is_on_at_first(), |value| value == "on");
        is_on && setting.is_here()
    }

    /// Whether the user hasn't said anything about it.
    pub fn is_undecided(&self, setting: Setting) -> bool {
        self.library.setting(setting.name()).is_none()
    }

    pub fn switch(&mut self, setting: Setting, cx: &mut Context<Self>) {
        self.turn(setting, !self.has(setting), cx);
    }

    pub fn turn(&mut self, setting: Setting, on: bool, cx: &mut Context<Self>) {
        let value = if on { "on" } else { "off" };
        self.library.set_setting(setting.name(), value);
        match setting {
            // Right away, to see what it does.
            Setting::EditAtOnce if self.current().is_some() => {
                self.stage.borrow_mut().panel.go(on);
                self.make_previews(cx);
            }
            Setting::AllSections => self.unfold_sections(),
            Setting::Stacks => self.fold_stacks(),
            Setting::Prompts => self.follow_prompt(cx),
            Setting::Fisheye => self.bend_timeline(),
            Setting::Hidden => self.lock_hidden(cx),
            Setting::FilmStrip => self.stage.borrow_mut().film.go(on),
            Setting::Updates => self.look_daily(cx),
            Setting::EditAtOnce
            | Setting::AllLooks
            | Setting::ScrollThrough
            | Setting::DockedInfo
            | Setting::Info => {}
        }
        cx.notify();
    }

    pub fn bend_timeline(&self) {
        let bends = self.has(Setting::Fisheye);
        self.stage.borrow_mut().grid.camera.timeline.bend(bends);
    }

    /// How long a stack can have taken, in seconds.
    fn stack_span(&self) -> u64 {
        let chosen = self.library.setting(SPAN);
        chosen.and_then(|s| s.parse().ok()).unwrap_or(USUAL_SPAN)
    }

    /// Folds similar shots, or doesn't, as the user wants it.
    pub fn fold_stacks(&self) {
        let span = Duration::from_secs(self.stack_span());
        self.library.fold(self.has(Setting::Stacks).then_some(span));
    }

    fn set_stack_span(&mut self, seconds: u64, cx: &mut Context<Self>) {
        self.library.set_setting(SPAN, &seconds.to_string());
        self.fold_stacks();
        cx.notify();
    }

    /// Unfolds the sections of the panel that should be at first.
    pub fn unfold_sections(&mut self) {
        self.editing.open = match self.has(Setting::AllSections) {
            true => Group::ALL.to_vec(),
            false => SECTIONS.to_vec(),
        };
    }

    pub fn show_settings(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.dialog = Some(Dialog::Settings);
        cx.notify();
    }

    pub fn settings(&self, cx: &mut Context<Self>) -> Div {
        let mut all = Setting::ALL.to_vec();
        all.retain(|setting| setting.is_here());
        all.retain(|setting| *setting != Setting::Updates || self.updates.is_possible());
        // In a low window, they can be scrolled.
        div().min_h_0().mx(px(-8.0)).flex().flex_col().child(
            div()
                .id("settings")
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(all.into_iter().map(|setting| self.setting(setting, cx)))
                .when(self.has(Setting::Stacks), |all| {
                    all.child(self.span_choices(cx))
                })
                .child(self.upscaler_choices(cx)),
        )
    }

    /// Belongs to the setting above it.
    fn span_choices(&self, cx: &mut Context<Self>) -> Div {
        let now = self.stack_span();
        let choice = |(seconds, label): (u64, &'static str)| {
            chip(("span", seconds), label, seconds == now)
                .on_click(cx.listener(move |this, _, _, cx| this.set_stack_span(seconds, cx)))
        };
        div()
            .flex_none()
            .px(px(8.0))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child("If all were taken within this time. 5 seconds only finds bursts."),
            )
            .child(choices(SPANS.map(choice)))
    }

    fn setting(&self, setting: Setting, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(setting.name())
            .flex_none()
            .p(px(8.0))
            .flex()
            .items_center()
            .gap(px(14.0))
            .rounded_md()
            .hover(|s| s.bg(rgb(HOVER)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(setting.label())
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(SECONDARY))
                            .child(setting.explanation()),
                    ),
            )
            .child(switch(self.has(setting)))
            .on_click(cx.listener(move |this, _, _, cx| this.switch(setting, cx)))
    }
}

fn switch(on: bool) -> Div {
    div()
        .flex_none()
        .w(px(30.0))
        .h(px(18.0))
        .p(px(2.0))
        .flex()
        .when(on, |track| track.justify_end())
        .rounded_full()
        .bg(rgb(if on { ACCENT } else { 0x4a4a4a }))
        .child(div().size(px(14.0)).rounded_full().bg(rgb(0xffffff)))
}
