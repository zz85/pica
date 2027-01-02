//! Telling the good photos from the bad: stars, picks and rejects, and showing
//! only some of them.

use crate::{
    browse::by_place,
    editing::Step,
    slides::Slides,
    stage::Stage,
    system,
    table::{MOST, Spot, Table},
    viewer::Compare,
    window::{self, ACCENT, BORDER, Pica, SECONDARY, button, called, overlay},
};
use gpui::{
    Animation, AnimationExt as _, AppContext as _, Context, Div, ElementId, IntoElement, Pixels,
    Point, SharedString, Stateful, div, prelude::*, px, rgb,
};
use pica_edit::history::Change;
use pica_grid::Bits;
use pica_library::{Auto, Filter, Flag, Mark, Stack, TO_TRASH};
use std::time::Duration;

pub const GREEN: u32 = 0x34c759;
const EMPTY: u32 = 0x5a5a5a;

/// What to do when a star is clicked.
type OnStar = fn(&mut Pica, u8, &mut Context<Pica>);

impl Pica {
    /// Photos to be judged: the one that's open, or else all that are selected.
    pub fn judged(&self) -> Vec<u32> {
        if let Some(photo) = self.slide() {
            return vec![photo];
        }
        if self.is_overview() {
            return Vec::new();
        }
        let grid = &self.stage.borrow().grid;
        match self.current() {
            Some(photo) => vec![photo],
            None => grid.selection.among(grid.photos()),
        }
    }

    fn mark(&mut self, cx: &mut Context<Self>, change: impl Fn(Mark) -> Mark) {
        self.mark_these(self.judged(), cx, change);
    }

    pub fn mark_these(
        &mut self,
        photos: Vec<u32>,
        cx: &mut Context<Self>,
        change: impl Fn(Mark) -> Mark,
    ) {
        let marks = self.library.marks();
        let changes = photos.into_iter().map(|photo| {
            let before = marks.get(photo);
            let after = change(before);
            Change {
                photo,
                before,
                after,
            }
        });
        let changes: Vec<_> = changes.filter(|c| c.before != c.after).collect();
        if changes.is_empty() {
            return;
        }
        let set = changes.iter().map(|c| (c.photo, c.after)).collect();
        self.editing.history.push(Step::Marks(changes));
        self.library.set_marks(set);
        self.weigh_again(cx);
        self.count_highlights();
        cx.notify();
    }

    /// Whether rejecting a photo brings up another one of its stack.
    fn hides_others(&self, photo: u32) -> bool {
        let filter = self.library.filter();
        let left = |other: &u32| {
            let mark = self.library.marks().get(*other);
            // It's in the same places, as far as that matters here.
            let there = filter.inside;
            *other != photo && mark.flag() != Flag::Reject && filter.accepts(mark, there)
        };
        matches!(self.stack_at(photo), Stack::Folded(_))
            && self.library.stack_of(photo).iter().any(left)
    }

    /// Picks or rejects photos. That's the end of looking at one, so it goes on
    /// to the next. In a stack, that's the one that's the best now.
    pub fn decide(&mut self, flag: Flag, cx: &mut Context<Self>) {
        let judged = self.judged();
        let stays = match judged[..] {
            [photo] => flag == Flag::Reject && self.hides_others(photo),
            _ => false,
        };
        self.mark(cx, |mark| mark.with_flag(flag));
        self.say_marked(
            match flag {
                Flag::Undecided => "Undecided".into(),
                Flag::Pick => "✓ Picked".into(),
                Flag::Reject => "✕ Rejected".into(),
            },
            cx,
        );
        if self.slide().is_some() {
            // It goes on by itself.
            if flag == Flag::Reject {
                self.with_show(cx, Slides::drop_photo);
            }
            return;
        }
        if flag == Flag::Undecided || stays || self.is_group_done(cx) {
            return;
        }
        if self.is_comparing() && flag == Flag::Reject {
            self.set_aside(cx);
        } else if self.current().is_some() {
            self.turn_page(1, cx);
        } else if self.stage.borrow().grid.selection.count() == 1 {
            self.step(window::Step::On, false, cx);
        }
    }

    pub fn give_stars(&mut self, stars: u8, cx: &mut Context<Self>) {
        self.mark(cx, |mark| mark.with_stars(stars));
        let words = match stars {
            0 => "No stars".into(),
            _ => "★".repeat(stars as usize),
        };
        self.say_marked(words, cx);
    }

    /// Clicking on what's there already takes it away.
    fn click_star(&mut self, stars: u8, cx: &mut Context<Self>) {
        let marks = self.library.marks();
        let all = self.judged();
        let same = all.iter().all(|&photo| marks.get(photo).stars() == stars);
        self.give_stars(if same { 0 } else { stars }, cx);
    }

    fn click_flag(&mut self, flag: Flag, cx: &mut Context<Self>) {
        let marks = self.library.marks();
        let all = self.judged();
        let same = all.iter().all(|&photo| marks.get(photo).flag() == flag);
        let flag = if same { Flag::Undecided } else { flag };
        self.mark(cx, |mark| mark.with_flag(flag));
    }

    /// Whether several photos are selected, and the open one is among them.
    pub fn is_choice(&self) -> bool {
        let selection = &self.stage.borrow().grid.selection;
        let inside = |photo| selection.contains(photo);
        selection.count() > 1 && self.current().is_none_or(inside)
    }

    pub fn is_comparing(&self) -> bool {
        let stage = self.stage.borrow();
        stage.viewer.as_ref().is_some_and(|v| v.table.is_some())
    }

    /// Puts the selected photos beside each other, or goes back to one. If only
    /// one is selected, similar shots join it, or else the next photo.
    pub fn compare_photos(&mut self, cx: &mut Context<Self>) {
        if self.is_comparing() {
            self.leave_table();
            cx.notify();
            return;
        }
        if self.current().is_none() {
            self.select_group(cx);
            self.open_selected(cx);
        }
        let Some(photo) = self.current() else { return };
        if self.editing.crop.is_some() {
            self.finish_cropping(true, cx);
        }
        if !self.is_choice() && matches!(self.stack_at(photo), Stack::Folded(_)) {
            self.unfolding = Some(photo);
            self.library.unfold(photo, true);
            return;
        }
        if self.is_choice() {
            self.lay_out(false, cx);
            return;
        }
        // Here it's known already what it's like.
        if let Some(group) = self.group_of(photo).filter(|group| group.len() > 1) {
            self.with_stage(cx, |stage| stage.grid.selection.range(&group, photo));
            self.lay_out(true, cx);
            return;
        }
        let find = self.library.finder();
        let list = self.stage.borrow().grid.photos().clone();
        let found = cx.background_spawn(async move {
            let found = find(photo, &list);
            if found.len() > 1 {
                return found;
            }
            let at = list.iter().position(|p| *p == photo).unwrap_or(0);
            let first = at.min(list.len().saturating_sub(2));
            list.iter().copied().skip(first).take(2).collect()
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if this.current() == Some(photo) && !this.is_comparing() && !this.is_choice() {
                    let select = |stage: &mut Stage| stage.grid.selection.range(&found, photo);
                    this.with_stage(cx, select);
                    this.lay_out(true, cx);
                }
            });
        })
        .detach();
    }

    /// Goes on with a comparison once all of a stack is in the list.
    pub fn compare_unfolded(&mut self, cx: &mut Context<Self>) {
        let ready = |photo: &u32| !matches!(self.stack_at(*photo), Stack::Folded(_));
        let Some(photo) = self.unfolding.filter(ready) else {
            return;
        };
        self.unfolding = None;
        if self.current() == Some(photo) && !self.is_comparing() {
            self.unfolded = Some(photo);
            self.compare_photos(cx);
        }
    }

    /// Shows the selected photos beside each other.
    fn lay_out(&mut self, gathered: bool, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else { return };
        let photos = {
            let grid = &self.stage.borrow().grid;
            grid.selection.among(grid.photos())
        };
        if photos.len() < 2 {
            return;
        }
        // Of too many, those around this one.
        let at = photos.iter().position(|p| *p == photo).unwrap_or(0);
        let first = at.saturating_sub(MOST / 2);
        let first = first.min(photos.len().saturating_sub(MOST));
        let photos = photos.into_iter().skip(first).take(MOST);
        let photos = photos.map(|photo| (photo, self.edit_of(photo))).collect();
        self.with_stage(cx, |stage| {
            let from = stage.room.photo;
            if let Some(viewer) = &mut stage.viewer {
                viewer.compare = Compare::No;
                viewer.table = Some(Table::new(photos, photo, from, gathered));
            }
        });
    }

    /// Goes back from a comparison to one photo. Photos that were gathered for it
    /// aren't selected any more, so that the next photo is the next one again.
    pub fn leave_table(&mut self) {
        let current = self.current();
        let stage = &mut *self.stage.borrow_mut();
        let Some(viewer) = &mut stage.viewer else {
            return;
        };
        if let Some(table) = viewer.table.take() {
            viewer.lens.show_whole();
            if let Some(photo) = current.filter(|_| table.gathered) {
                stage.grid.selection.only(photo);
            }
            if let Some(photo) = self.unfolded.take() {
                self.library.unfold(photo, false);
            }
        }
    }

    /// Takes the open photo out of the comparison. The last one stays open.
    fn set_aside(&mut self, cx: &mut Context<Self>) {
        let Some(photo) = self.current() else { return };
        let spots = |pica: &Self| -> Vec<u32> {
            let stage = pica.stage.borrow();
            let table = stage.viewer.as_ref().and_then(|v| v.table.as_ref());
            table.map_or(Vec::new(), |t| t.spots.iter().map(|s| s.photo).collect())
        };
        let before = spots(self);
        let left: Vec<u32> = before.iter().copied().filter(|p| *p != photo).collect();
        let Some(next) = survivor(photo, &before, &left) else {
            return;
        };
        {
            let selection = &mut self.stage.borrow_mut().grid.selection;
            if selection.contains(photo) {
                selection.toggle(photo);
            }
        }
        self.open_photo(next, cx);
    }

    /// Keeps the comparison in line with the selection and the edits.
    pub fn sync_table(&mut self) {
        let current = self.current();
        let photos: Option<Vec<_>> = {
            let stage = self.stage.borrow();
            let table = stage.viewer.as_ref().and_then(|v| v.table.as_ref());
            table.map(|table| {
                let spots = table.spots.iter().map(|spot| spot.photo);
                let left = spots.filter(|&photo| stage.grid.selection.contains(photo));
                left.map(|photo| (photo, self.edit_of(photo))).collect()
            })
        };
        let Some(photos) = photos else { return };
        let here = photos.iter().any(|(photo, _)| Some(*photo) == current);
        if photos.len() < 2 || !here {
            self.leave_table();
        } else if let Some(viewer) = &mut self.stage.borrow_mut().viewer
            && let Some(table) = &mut viewer.table
        {
            table.set(photos);
        }
    }

    /// Goes to the photo that was clicked on in a comparison.
    pub fn click_table(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let clicked = {
            let stage = self.stage.borrow();
            let (x, y) = stage.pixels(at);
            let table = stage.viewer.as_ref().and_then(|v| v.table.as_ref());
            table.and_then(|table| Some(table.spots[table.hit(x, y)?].photo))
        };
        if let Some(photo) = clicked.filter(|photo| Some(*photo) != self.current()) {
            self.open_photo(photo, cx);
        }
    }

    /// Around the photos of a comparison: which one is up, and their marks.
    pub fn table_marks(&self) -> Option<impl IntoElement> {
        let stage = self.stage.borrow();
        let viewer = stage.viewer.as_ref()?;
        let scale = stage.room.scale;
        let spot = |spot: &Spot| {
            let area = spot.area?;
            let points = |v: f64| px((v / scale) as f32);
            let mark = self.library.marks().get(spot.photo);
            let flag = match mark.flag() {
                Flag::Pick => "✓ ",
                Flag::Reject => "✕ ",
                Flag::Undecided => "",
            };
            let words = format!("{flag}{}", "★".repeat(mark.stars() as usize));
            Some(
                div()
                    .absolute()
                    .left(points(area.x))
                    .top(points(area.y))
                    .w(points(area.width))
                    .h(points(area.height))
                    .overflow_hidden()
                    .when(spot.photo == viewer.photo, |s| {
                        s.border_2().border_color(rgb(ACCENT))
                    })
                    .when(!words.is_empty(), |s| {
                        s.child(overlay().left(px(8.0)).bottom(px(8.0)).child(words))
                    })
                    .children(self.short_why(spot.photo)),
            )
        };
        let spots = viewer.table.as_ref()?.spots.iter().filter_map(spot);
        Some(div().absolute().size_full().children(spots))
    }

    /// Says what became of the open photo, which may be gone already. In the grid
    /// it's drawn on the photos.
    fn say_marked(&mut self, words: String, cx: &mut Context<Self>) {
        if self.current().or(self.slide()).is_some() {
            self.say(words, cx);
        }
    }

    /// Shows a few words for a moment.
    pub fn say(&mut self, words: impl Into<SharedString>, cx: &mut Context<Self>) {
        let number = self.said.as_ref().map_or(0, |said| said.0 + 1);
        self.said = Some((number, system::with_keys(words.into())));
        cx.notify();
    }

    pub fn change_filter(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Filter)) {
        self.awaited = None;
        let mut filter = self.library.filter();
        change(&mut filter);
        self.library.set_filter(filter);
        cx.notify();
    }

    /// Shows only photos with this flag, or all of them again.
    pub fn show_flag(&mut self, flag: Flag, cx: &mut Context<Self>) {
        self.change_filter(cx, |filter| {
            filter.flag = (filter.flag != Some(flag)).then_some(flag);
            filter.auto = None;
        });
    }

    pub fn show_stars(&mut self, stars: u8, cx: &mut Context<Self>) {
        self.change_filter(cx, |filter| {
            filter.stars = if filter.stars == stars { 0 } else { stars };
        });
    }

    pub fn show_edited(&mut self, cx: &mut Context<Self>) {
        self.change_filter(cx, |filter| filter.edited = !filter.edited);
    }

    pub fn show_all(&mut self, cx: &mut Context<Self>) {
        self.change_filter(cx, |filter| *filter = Filter::default());
    }

    /// Five stars, of which some are full.
    fn stars(&self, id: &'static str, full: u8, click: OnStar, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .children((1..=Mark::MOST_STARS).map(|star| {
                let color = if star <= full { 0xffffff } else { EMPTY };
                div()
                    .id(ElementId::NamedInteger(id.into(), star as u64))
                    .px(px(1.5))
                    .text_size(px(14.0))
                    .text_color(rgb(color))
                    .hover(|s| s.text_color(rgb(0xc8c8c8)))
                    .child("★")
                    .on_click(cx.listener(move |this, _, _, cx| click(this, star, cx)))
            }))
    }

    /// Buttons for judging a photo, or several if none is given.
    pub fn judge_bar(&self, photo: Option<u32>, cx: &mut Context<Self>) -> impl IntoElement {
        let mark = photo.map_or(Mark::default(), |photo| self.library.marks().get(photo));
        let flag = |id: &'static str, sign: &'static str, flag: Flag, color: u32| {
            button(id, sign)
                .when(mark.flag() == flag, |b| {
                    b.bg(rgb(color)).hover(move |s| s.bg(rgb(color)))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.click_flag(flag, cx)))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.0))
            .child(flag("pick", "✓", Flag::Pick, GREEN))
            .child(flag("reject", "✕", Flag::Reject, 0x8a3a34))
            .child(
                self.stars("star", mark.stars(), Self::click_star, cx)
                    .pl_1(),
            )
    }

    /// Chooses which photos are shown. What needs most room can be left out.
    pub fn filter_bar(
        &self,
        (autos, stars): (bool, bool),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let filter = self.library.filter();
        let flag = |id: &'static str, label: &'static str, flag: Flag| {
            part(id, label, filter.flag == Some(flag))
                .on_click(cx.listener(move |this, _, _, cx| this.show_flag(flag, cx)))
        };
        let auto = |id: &'static str, label: &'static str, auto: Auto, on: bool| {
            part(id, label, on).on_click(cx.listener(move |this, _, _, cx| {
                this.show_auto(auto, cx);
            }))
        };
        let autos = autos.then(|| {
            let is_picks = matches!(filter.auto, Some(Auto::Best | Auto::Each));
            let is_rejects = filter.auto == Some(Auto::Rejects);
            div()
                .flex()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .child(auto("auto picks", "Auto Picks", Auto::Best, is_picks))
                .child(auto(
                    "auto rejects",
                    "Auto Rejects",
                    Auto::Rejects,
                    is_rejects,
                ))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .when(filter.flag == Some(Flag::Reject), |bar| {
                bar.child(
                    part("trash", format!("{TO_TRASH}…"), false)
                        .on_click(cx.listener(|this, _, _, cx| this.ask_trash(cx))),
                )
            })
            .when(!filter.is_off(), |bar| {
                bar.child(
                    part("everything", "Show All", false)
                        .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                )
            })
            .child(
                div()
                    .flex()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(flag("picks", "Picks", Flag::Pick))
                    .child(flag("undecided", "Undecided", Flag::Undecided))
                    .child(flag("rejects", "Rejects", Flag::Reject))
                    .child(
                        part("edited", "Edited", filter.edited)
                            .on_click(cx.listener(|this, _, _, cx| this.show_edited(cx))),
                    ),
            )
            .children(autos)
            .when(self.places().len() > 1, |bar| {
                bar.child(
                    part("where", "Where", by_place(&filter))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_places(cx))),
                )
            })
            .children(stars.then(|| self.stars("least", filter.stars, Self::show_stars, cx)))
    }

    /// What there is to say, for as long as it takes to read. What the user has to do
    /// elsewhere stays until that's done.
    pub fn saying(&self) -> Option<impl IntoElement> {
        let words = |words: SharedString| {
            let words = overlay().relative().text_size(px(14.0)).child(words);
            words.whitespace_nowrap()
        };
        let words = match &self.status.ask {
            Some(ask) => words(ask.clone().into()).into_any_element(),
            None => {
                let (number, said) = self.said.clone()?;
                let time = Duration::from_millis(800 + 40 * said.chars().count() as u64);
                let id = ElementId::NamedInteger("said".into(), number);
                words(said)
                    .with_animation(id, Animation::new(time), |words, part| {
                        words.opacity(((1.0 - part) * 4.0).min(1.0))
                    })
                    .into_any_element()
            }
        };
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(24.0))
                .flex()
                .justify_center()
                .child(words),
        )
    }
}

/// One choice of several.
pub fn part(id: &'static str, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    let label = label.into();
    let part = div()
        .id(id)
        .px(px(8.0))
        .h(px(20.0))
        .flex()
        .flex_none()
        .items_center()
        .rounded_md()
        .whitespace_nowrap()
        .text_color(rgb(if on { 0xffffff } else { SECONDARY }))
        .when(on, |part| part.bg(rgb(ACCENT)))
        .hover(|s| s.text_color(rgb(0xffffff)))
        .child(label.clone());
    called(part, label)
}

/// The photo to go to when one has left the list: the next one that's still
/// there, or else the last one before it.
pub fn survivor(photo: u32, before: &[u32], now: &[u32]) -> Option<u32> {
    let at = before.iter().position(|p| *p == photo)?;
    let here: Bits = now.iter().copied().collect();
    let after = before[at..].iter().chain(before[..at].iter().rev());
    after.copied().find(|p| here.contains(*p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_photo_takes_the_place_of_one_that_left() {
        let before = [9, 4, 7, 2, 5];
        assert_eq!(survivor(7, &before, &[9, 4, 5]), Some(5));
        assert_eq!(survivor(5, &before, &[9, 4, 7]), Some(7));
        assert_eq!(survivor(4, &before, &[1, 3]), None);
        assert_eq!(survivor(8, &before, &[9]), None);
    }
}
