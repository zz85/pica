//! One click each for better brightness, contrast and color, or for all of them.
//!
//! They only move sliders. What a photo needs is found out while it's open, so that the
//! buttons say what's done already and what's fine as it is.

use crate::{
    dialog::chip,
    text,
    window::{Pica, SECONDARY},
};
use gpui::{AppContext as _, Context, Div, IntoElement, Stateful, Task, div, prelude::*, px, rgb};
use pica_edit::{
    Edit,
    auto::{Fix, Remedy},
};

#[derive(Default)]
pub struct Improving {
    /// What the open photo needs, if that can be told.
    remedy: Option<(u32, Remedy)>,
    looking: Option<Task<()>>,
    working: Option<Task<()>>,
}

impl Improving {
    /// Whether it may look different in a moment.
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.looking.is_some() || self.working.is_some()
    }

    pub fn forget(&mut self) {
        self.remedy = None;
    }
}

/// What a button says about a photo.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Need {
    Open,
    Done,
    /// There's nothing to do.
    Fine,
}

fn need(remedy: &Remedy, fixes: &[Fix], edit: &Edit) -> Need {
    if remedy.is_open(fixes, edit) {
        return Need::Open;
    }
    match fixes.iter().any(|fix| remedy.is_done(*fix, edit)) {
        true => Need::Done,
        false => Need::Fine,
    }
}

impl Pica {
    /// Finds out what the open photo needs.
    pub fn examine(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else { return };
        let known = self.improving.remedy.as_ref();
        if known.is_some_and(|(of, _)| *of == photo) {
            return;
        }
        self.improving.remedy = None;
        if self.video().is_some() {
            self.improving.looking = None;
            return;
        }
        let examine = self.library.examiner();
        let work = cx.background_spawn(async move { examine(photo) });
        self.improving.looking = Some(cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.improving.looking = None;
                this.improving.remedy = found.map(|remedy| (photo, remedy));
                cx.notify();
            });
        }));
    }

    /// Improves photos by themselves, or takes that back if it's done to all of them.
    pub fn improve(&mut self, fixes: &'static [Fix], cx: &mut Context<Self>) {
        self.commit(cx);
        let photos = self.targets();
        if photos.is_empty() || !self.can_edit(&photos, cx) || self.improving.working.is_some() {
            return;
        }
        if let ([photo], Some((of, remedy))) = (&photos[..], &self.improving.remedy)
            && photo == of
        {
            let mut edit = self.edit_of(*photo);
            let on = remedy.is_open(fixes, &edit);
            remedy.switch(fixes, on, &mut edit);
            self.have_improved(fixes, (vec![(*photo, edit)], on), cx);
            return;
        }
        let enhance = self.library.enhancer();
        let work = cx.background_spawn(async move { enhance(&photos, fixes) });
        self.improving.working = Some(cx.spawn(async move |this, cx| {
            let improved = work.await;
            let _ = this.update(cx, |this, cx| {
                this.improving.working = None;
                this.commit(cx);
                this.have_improved(fixes, improved, cx);
                // It may have been too early for that when it was opened.
                this.examine(cx);
            });
        }));
    }

    fn have_improved(
        &mut self,
        fixes: &[Fix],
        (edits, on): (Vec<(u32, Edit)>, bool),
        cx: &mut Context<Self>,
    ) {
        let (all, changed) = (edits.len(), self.apply(edits, cx));
        let words = match (changed, fixes) {
            _ if all == 0 => "There's no preview of this to go by yet".to_owned(),
            (0, [fix]) if all == 1 => {
                let what = fix.label().to_lowercase();
                format!("Its {what} is fine as it is")
            }
            (0, _) => "There's nothing to improve here".to_owned(),
            // Anybody can see that.
            _ if self.current().is_some() && changed == 1 => return,
            _ => {
                let count = text::photos(changed as u32);
                match on {
                    true => format!("{count} improved. ⌘Z undoes that"),
                    false => format!("No longer improved: {count}. ⌘Z undoes that"),
                }
            }
        };
        self.say(words, cx);
    }

    fn improvement(
        &self,
        label: &'static str,
        fixes: &'static [Fix],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let known = self.improving.remedy.as_ref();
        let known = known.filter(|(of, _)| Some(*of) == self.current());
        let need = known.map(|(_, remedy)| need(remedy, fixes, &self.editing.now));
        chip(
            ("improve", fixes.len() * 10 + fixes[0] as usize),
            label,
            need == Some(Need::Done),
        )
        .when(need == Some(Need::Fine), |chip| {
            chip.text_color(rgb(SECONDARY)).opacity(0.6)
        })
        .on_click(cx.listener(move |this, _, _, cx| this.improve(fixes, cx)))
    }

    /// The button for all of them.
    pub fn auto_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        self.improvement("Auto", &Fix::ALL, cx)
    }

    /// The same with one for each.
    pub fn improvements(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.auto_button(cx);
        let each = [
            (Fix::Brightness, &[Fix::Brightness]),
            (Fix::Contrast, &[Fix::Contrast]),
            (Fix::Color, &[Fix::Color]),
        ];
        let each = each.map(|(fix, only)| self.improvement(fix.label(), only, cx));
        let wide = |chip: Stateful<Div>| chip.flex_grow(1.0).justify_center().px(px(4.0));
        div()
            .flex()
            .gap(px(6.0))
            .child(wide(all))
            .children(each.map(wide))
    }
}
