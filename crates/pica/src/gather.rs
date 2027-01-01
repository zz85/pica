//! Choosing photos for a collage. That works anywhere: whatever is chosen stays so
//! while the user goes from one album, event or library to another.

use crate::{
    making::Past,
    text,
    window::{ACCENT, Pica, SECONDARY, button, overlay},
};
use gpui::{Context, Div, div, prelude::*, px, rgb};
use pica_edit::collage::MOST;
use std::collections::HashSet;

pub struct Gathering {
    /// In the order in which they were chosen.
    photos: Vec<u32>,
    /// The collage they're for, if there's one already.
    past: Option<Past>,
}

impl Pica {
    pub fn is_gathering(&self) -> bool {
        self.workshop.gathering.is_some()
    }

    /// Starts choosing, with some that are chosen already.
    pub fn gather(&mut self, photos: Vec<u32>, past: Option<Past>, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        self.workshop.gathering = Some(Gathering { photos, past });
        self.show_gathered();
        cx.notify();
    }

    /// Selects those of them that are on screen.
    pub fn show_gathered(&mut self) {
        let Some(gathering) = &self.workshop.gathering else {
            return;
        };
        if self.is_overview() {
            return;
        }
        let grid = &mut self.stage.borrow_mut().grid;
        let here = |photo: &u32| grid.position_of(*photo).is_some();
        let here: Vec<u32> = gathering.photos.iter().copied().filter(here).collect();
        let cursor = grid.selection.cursor().filter(|photo| here.contains(photo));
        match cursor.or(here.last().copied()) {
            Some(cursor) => grid.selection.range(&here, cursor),
            None => grid.selection.clear(),
        }
    }

    /// Takes note of what's selected now. What isn't on screen stays chosen.
    pub fn note_gathered(&mut self) {
        let overview = self.is_overview();
        let Some(gathering) = self.workshop.gathering.as_mut().filter(|_| !overview) else {
            return;
        };
        let grid = &self.stage.borrow().grid;
        let selection = &grid.selection;
        let stays = |photo: &u32| selection.contains(*photo) || grid.position_of(*photo).is_none();
        gathering.photos.retain(stays);
        let known = gathering.photos.iter().filter(|p| selection.contains(**p));
        if (known.count() as u32) < selection.count() {
            let mut new = selection.among(grid.photos());
            new.retain(|photo| !gathering.photos.contains(photo));
            gathering.photos.extend(new);
        }
    }

    /// Some photos are gone for good.
    pub fn forget_gathered(&mut self, dropped: &HashSet<u32>) {
        if let Some(gathering) = &mut self.workshop.gathering {
            gathering.photos.retain(|photo| !dropped.contains(photo));
        }
    }

    /// Goes back to where it started, as if nothing had been chosen.
    pub fn stop_gathering(&mut self, cx: &mut Context<Self>) {
        let past = self.workshop.gathering.take().and_then(|all| all.past);
        self.deselect(cx);
        if let Some(past) = past {
            self.go_on_with(past, None, cx);
        }
    }

    /// Makes a collage of what was chosen, or goes on with the one it's for.
    pub fn finish_gathering(&mut self, cx: &mut Context<Self>) {
        let count = self
            .workshop
            .gathering
            .as_ref()
            .map_or(0, |g| g.photos.len());
        if count == 0 {
            return self.say("Click photos to choose them", cx);
        }
        if count > MOST {
            return self.say(format!("There's room for {MOST} photos on a collage"), cx);
        }
        let Some(Gathering { photos, past }) = self.workshop.gathering.take() else {
            return;
        };
        match past {
            Some(past) => self.go_on_with(past, Some(photos), cx),
            None => self.start_collage(self.as_it_happened(photos), cx),
        }
    }

    /// Says how many are chosen, instead of what else could be done with them.
    pub fn gathering_bar(&self, cx: &mut Context<Self>) -> Option<Div> {
        let count = self.workshop.gathering.as_ref()?.photos.len();
        let words = match count {
            0 => "Choose photos for a collage".into(),
            _ => format!("{} for the collage", text::photos(count as u32)),
        };
        let hint = match self.is_overview() {
            true => "Open one to choose photos from it",
            false => "Click photos to add them or take them out, here and anywhere else",
        };
        let here = match self.is_overview() {
            true => 0,
            false => self.view.photos.len(),
        };
        let bar = overlay()
            .bottom(px(10.0))
            .left(px(10.0))
            .right(px(10.0))
            .flex()
            .items_center()
            .gap_3()
            .occlude()
            .child(div().whitespace_nowrap().child(words))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(SECONDARY))
                    .child(hint),
            )
            .when((1..=MOST).contains(&here), |bar| {
                bar.child(
                    button("all here", format!("All {here} Here"))
                        .on_click(cx.listener(|this, _, _, cx| this.select_all(cx))),
                )
            })
            .child(
                button("cancel gathering", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.stop_gathering(cx))),
            )
            .child(
                button("gathered", "Make Collage")
                    .when(count > 0, |yes| {
                        yes.bg(rgb(ACCENT)).hover(|s| s.bg(rgb(0x3399ff)))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.finish_gathering(cx))),
            );
        Some(bar)
    }
}
