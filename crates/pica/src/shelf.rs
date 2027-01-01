//! Every collage that was made, to go on with it. They're kept by themselves, while
//! something about one changes and when it's closed.

use crate::{
    collage::{finished, say, seen},
    dialog::{Dialog, choices},
    making::{Past, State},
    panel::small_text,
    text,
    window::{ACCENT, BACKGROUND, BORDER, HOVER, Pica, SECONDARY, button},
};
use gpui::{
    AppContext as _, Context, Div, FontWeight, ObjectFit, SharedString, Stateful, Task, div, img,
    prelude::*, px, retain_all, rgb,
};
use pica_library::{Draft, dates};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How many are next to each other.
const COLUMNS: usize = 4;
/// A small picture and what's below it, in points.
const CARD: (f32, f32) = (254.0, 172.0);
/// A change is kept after this long without another.
const SOON: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct Shelf {
    /// The one that keys do something to.
    at: usize,
    /// Those that were removed since the page was opened, to put back.
    removed: Vec<Arc<Draft>>,
    /// Finds out what has to be known to draw those without a small picture.
    drawing: Option<Task<()>>,
}

impl Shelf {
    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        self.drawing.is_some()
    }
}

fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_millis() as i64)
}

impl Pica {
    pub fn drafts(&self) -> Vec<Arc<Draft>> {
        self.library.drafts(self.lock.is_open())
    }

    /// Something about the collage isn't what it was. That's kept in a moment.
    pub fn collage_changed(&mut self, cx: &mut Context<Self>) {
        self.workshop.saved = None;
        self.workshop.keeping = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SOON).await;
            let _ = this.update(cx, |this, _| this.keep_collage(false));
        }));
    }

    /// Keeps the collage as it is now, if that's new or `in_any_case`. Returns
    /// whether it did.
    pub fn keep_collage(&mut self, in_any_case: bool) -> bool {
        let mut stage = self.stage.borrow_mut();
        let Some(making) = stage.making.as_mut().filter(|making| making.is_laid_out()) else {
            return false;
        };
        let kept = &mut making.kept;
        if kept.state.as_ref() == Some(&making.state) && (kept.draft.is_some() || !in_any_case) {
            return false;
        }
        let Ok(state) = serde_json::to_string(&making.state) else {
            return false;
        };
        let now = now();
        self.library.keep_draft(Draft {
            id: *kept.draft.get_or_insert(now),
            title: making.state.design.title.trim().to_owned(),
            changed: now,
            photos: making.state.photos.clone(),
            state,
            file: None,
            preview: None,
        });
        kept.state = Some(making.state.clone());
        kept.is_drawn = false;
        true
    }

    /// Keeps the collage for later, before it's closed, and makes a small picture.
    pub fn put_away_collage(&mut self, cx: &mut Context<Self>) {
        self.keep_collage(false);
        let id = {
            let mut stage = self.stage.borrow_mut();
            let kept = stage.making.as_mut().map(|making| &mut making.kept);
            let new = kept.filter(|kept| kept.draft.is_some() && !kept.is_drawn);
            new.and_then(|kept| {
                kept.is_drawn = true;
                kept.draft
            })
        };
        if let Some((id, collage)) = id.zip(self.finished_collage()) {
            self.library.draw_draft(id, collage);
            self.say("Kept in Collages, to go on with it later", cx);
        }
    }

    /// Shows all of them, or starts the first one.
    pub fn show_collages(&mut self, cx: &mut Context<Self>) {
        if self.is_gathering() || self.is_making() {
            return;
        }
        if self.drafts().is_empty() {
            return self.make_collage(cx);
        }
        self.commit(cx);
        self.shelf = Shelf::default();
        self.dialog = Some(Dialog::Collages);
        self.draw_missing(cx);
        cx.notify();
    }

    /// Makes small pictures of those that have none, because Pica was quit.
    fn draw_missing(&mut self, cx: &mut Context<Self>) {
        let drafts = self.drafts();
        let missing = drafts.iter().filter(|draft| draft.preview.is_none());
        let missing = missing.filter_map(|draft| {
            let state: State = serde_json::from_str(&draft.state).ok()?;
            let known = self.facts(&state.photos).0;
            Some((draft.id, state, known))
        });
        let mut missing: Vec<_> = missing.collect();
        if missing.is_empty() {
            return;
        }
        let (find, describe) = (self.library.subject_finder(), self.library.describer());
        let ready = cx.background_spawn(async move {
            for (_, state, known) in &mut missing {
                for photo in &state.photos {
                    let subject = find(*photo).ok().flatten().map(seen);
                    known
                        .entry(*photo)
                        .and_modify(|known| known.subject = subject);
                }
            }
            let text = |state: &State, photo| {
                let said = describe(photo).map(|photo| say(&photo));
                said.map_or(String::new(), |said| {
                    said.text(state.design.captions()).to_owned()
                })
            };
            let ready = missing.into_iter();
            let ready = ready.map(|(id, state, known)| {
                (id, finished(&state, &known, |photo| text(&state, photo)))
            });
            ready.collect::<Vec<_>>()
        });
        self.shelf.drawing = Some(cx.spawn(async move |this, cx| {
            let ready = ready.await;
            let _ = this.update(cx, |this, _| {
                this.shelf.drawing = None;
                for (id, collage) in ready {
                    this.library.draw_draft(id, collage);
                }
            });
        }));
    }

    /// Goes to the next one, or to the row below.
    pub fn step_shelf(&mut self, across: isize, down: isize, cx: &mut Context<Self>) {
        let last = self.drafts().len().saturating_sub(1);
        let to = self
            .shelf
            .at
            .checked_add_signed(across + down * COLUMNS as isize);
        self.shelf.at = to.filter(|to| *to <= last).unwrap_or(self.shelf.at);
        cx.notify();
    }

    /// Opens the one that was chosen, as it was when it was closed.
    pub fn open_draft(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        let drafts = self.drafts();
        let Some(draft) = drafts.get(self.shelf.at) else {
            return self.make_collage(cx);
        };
        if self.current().is_some() {
            self.close_photo(cx);
        }
        match serde_json::from_str::<State>(&draft.state) {
            Ok(state) => self.go_on_with(
                Past::kept(draft.id, state, draft.preview.is_some()),
                None,
                cx,
            ),
            // Another version of Pica made it.
            Err(_) => {
                let mut photos = draft.photos.clone();
                photos.sort_by_key(|photo| self.library.taken(*photo));
                self.start_collage(photos, cx);
            }
        }
    }

    /// Starts another one, with the photos that are selected.
    pub fn new_collage(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        self.make_collage(cx);
    }

    /// Forgets the one that was chosen. What it was saved as stays.
    pub fn remove_draft(&mut self, cx: &mut Context<Self>) {
        let drafts = self.drafts();
        if let Some(draft) = drafts.get(self.shelf.at) {
            self.library.drop_draft(draft.id);
            self.shelf.removed.push(draft.clone());
            self.shelf.at = self.shelf.at.min(drafts.len().saturating_sub(2));
            cx.notify();
        }
    }

    /// Puts back the one that was removed last.
    pub fn restore_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.shelf.removed.pop() {
            let id = draft.id;
            self.library.keep_draft(Arc::unwrap_or_clone(draft));
            let at = self.drafts().iter().position(|draft| draft.id == id);
            self.shelf.at = at.unwrap_or(0);
            cx.notify();
        }
    }

    /// Leaves for the folder that the chosen one was saved in.
    pub fn show_saved(&mut self, cx: &mut Context<Self>) {
        let drafts = self.drafts();
        let file = drafts
            .get(self.shelf.at)
            .and_then(|draft| draft.file.as_deref());
        match file.and_then(|file| file.parent()) {
            Some(folder) => {
                self.library.look_at(folder);
                self.dialog = None;
                cx.notify();
            }
            None => self.say("That one wasn't saved as a picture yet", cx),
        }
    }

    /// The page with all of them.
    pub fn shelf_page(&self, cx: &mut Context<Self>) -> Div {
        let drafts = self.drafts();
        let selected = match self.is_overview() {
            true => 0,
            false => self.targets().len(),
        };
        let new = match selected {
            0 | 1 => "New Collage…".into(),
            count => format!("New Collage of {}", text::photos(count as u32)),
        };
        let removed = self.shelf.removed.len();
        let hint = match (drafts.len(), removed) {
            (0, 0) => "There's none yet.",
            (_, 0) => {
                "Click one to go on with it. ⌫ removes the one with the blue edge, and J shows \
                 the folder it was saved in."
            }
            _ => "Its photos and what it was saved as are still there.",
        };
        let cards = drafts.iter().enumerate();
        let cards: Vec<_> = cards.map(|(at, draft)| self.card(at, draft, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .min_h_0()
            .child(
                choices([])
                    .items_center()
                    .child(
                        button("new collage", new)
                            .on_click(cx.listener(|this, _, _, cx| this.new_collage(cx))),
                    )
                    .when(removed > 0, |row| {
                        row.child(
                            button("put back", "Put Back")
                                .on_click(cx.listener(|this, _, _, cx| this.restore_draft(cx))),
                        )
                    })
                    .child(small_text(hint)),
            )
            .child(
                div()
                    .id("collages")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(
                        div()
                            // They're only in memory while the page is open.
                            .image_cache(retain_all("pictures of collages"))
                            .flex()
                            .flex_wrap()
                            .gap(px(12.0))
                            .children(cards),
                    ),
            )
    }

    fn card(&self, at: usize, draft: &Draft, cx: &mut Context<Self>) -> Stateful<Div> {
        let day = {
            let changed = UNIX_EPOCH + Duration::from_millis(draft.changed.max(0) as u64);
            text::moment(dates::from_file_time(changed))
        };
        let title: SharedString = match draft.title.is_empty() {
            true => "Untitled".into(),
            false => draft.title.clone().into(),
        };
        let mut about = format!("{}, {day}", text::photos(draft.photos.len() as u32));
        if draft.file.is_some() {
            about += ", saved";
        }
        let is_chosen = at == self.shelf.at;
        div()
            .id(("collage", at))
            .w(px(CARD.0))
            .p(px(6.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .rounded_md()
            .border_2()
            .border_color(rgb(if is_chosen { ACCENT } else { BORDER }))
            .hover(|card| card.bg(rgb(HOVER)))
            .child(
                div()
                    .h(px(CARD.1))
                    .w_full()
                    .rounded_sm()
                    .bg(rgb(BACKGROUND))
                    .overflow_hidden()
                    .children(draft.preview.clone().map(|path| {
                        img(path)
                            .w(px(CARD.0 - 16.0))
                            .h(px(CARD.1))
                            // Otherwise it's as high as its own shape says.
                            .aspect_ratio((CARD.0 - 16.0) / CARD.1)
                            .object_fit(ObjectFit::Contain)
                    })),
            )
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child(about),
            )
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if std::mem::replace(&mut this.shelf.at, at) != at {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.shelf.at = at;
                this.open_draft(cx);
            }))
    }
}
