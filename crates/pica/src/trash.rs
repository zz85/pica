//! Moving rejected photos to the Trash. Only ever when asked for, and after
//! showing what would go.

use crate::{
    dialog::Dialog,
    editing::Step,
    text,
    window::{Pica, SECONDARY},
};
use gpui::{AppContext as _, Context, Div, div, prelude::*, px, rgb};
use pica_library::{Filter, Flag, Part, Rejects, Show, TRASH, Trashed};

/// What's shown while the question is asked.
const REJECTED: Filter = Filter {
    flag: Some(Flag::Reject),
    auto: None,
    stars: 0,
    edited: false,
    inside: 0,
    outside: 0,
};

/// What was shown before the question.
#[derive(Clone, Debug, PartialEq)]
pub struct Before {
    filter: Filter,
    part: Part,
    show: Show,
}

impl Pica {
    /// Shows what's rejected here, and asks whether to move it to the Trash.
    pub fn ask_trash(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let source = self.view.source;
        let find = self.library.rejects();
        let found = cx.background_spawn(async move { find(source) });
        cx.spawn(async move |this, cx| {
            let found = found.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.dialog.is_some() || this.view.source != source {
                    return;
                }
                if found.photos == 0 {
                    this.say(nothing(found.out_of_reach), cx);
                    return;
                }
                if this.current().is_some() {
                    this.close_photo(cx);
                }
                // Also what's in none of the albums or events that are open.
                let (_, part, show) = this.library.shown();
                let before = Before {
                    filter: this.library.filter(),
                    part,
                    show,
                };
                this.library.show_only(source, Part::All, Show::Photos);
                this.change_filter(cx, |filter| *filter = REJECTED);
                this.dialog = Some(Dialog::Trash(found, Some(before)));
                cx.notify();
            });
        })
        .detach();
    }

    /// Moves what was shown to the Trash.
    pub fn trash(&mut self, rejects: Rejects, before: Option<Before>, cx: &mut Context<Self>) {
        let put = self.library.trasher();
        let (wanted, are_extra) = (rejects.files(), rejects.are_extra);
        let trashed = cx.background_spawn(async move { put(rejects) });
        cx.spawn(async move |this, cx| {
            let trashed = trashed.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(before) = before {
                    this.stop_showing_rejects(before, cx);
                }
                this.suggesting.is_stale = true;
                let moved = trashed.len() as u32;
                let stays = match wanted.saturating_sub(moved) {
                    left @ 1.. if are_extra => {
                        let (are, stay) = match left {
                            1 => ("isn't quite the same as the other copy", "stays"),
                            _ => ("aren't quite the same as the other copy", "stay"),
                        };
                        Some(format!("{} {are}, and {stay}", files(left)))
                    }
                    _ => None,
                };
                if trashed.is_empty() {
                    return this.say(stays.unwrap_or_default(), cx);
                }
                let them = if moved == 1 { "it" } else { "them" };
                let words = format!("{} moved to the {TRASH}. ⌘Z puts {them} back", files(moved));
                this.say(stays.map_or(words.clone(), |s| format!("{words}. {s}")), cx);
                this.editing.history.push(Step::Trash(trashed));
            });
        })
        .detach();
    }

    /// Shows what was shown before the question, unless the user has moved on.
    pub fn stop_showing_rejects(&mut self, before: Before, cx: &mut Context<Self>) {
        if self.library.filter() == REJECTED {
            self.change_filter(cx, |filter| *filter = before.filter);
            let source = self.library.shown().0;
            self.library.show_only(source, before.part, before.show);
        }
    }

    pub fn put_back(&mut self, trashed: Vec<Trashed>, cx: &mut Context<Self>) {
        let restore = self.library.restorer();
        let restored = cx.background_spawn(async move { restore(&trashed) });
        cx.spawn(async move |this, cx| {
            let restored = restored.await;
            let _ = this.update(cx, |this, cx| {
                if restored > 0 {
                    this.say(format!("{} put back", files(restored)), cx);
                }
            });
        })
        .detach();
    }
}

fn files(n: u32) -> String {
    match n {
        1 => "1 file".into(),
        n => format!("{} files", text::thousands(n)),
    }
}

/// Why there's nothing to move.
fn nothing(out_of_reach: u32) -> &'static str {
    match out_of_reach {
        0 => "Nothing is rejected here",
        _ => "What's rejected here isn't on a drive that's plugged in",
    }
}

/// How the question starts.
pub fn title(rejects: &Rejects) -> String {
    if rejects.are_extra {
        let copies = match rejects.files() {
            1 => "1 extra copy".into(),
            n => format!("{} extra copies", text::thousands(n)),
        };
        return format!("Move {copies} to the {TRASH}?");
    }
    let photos = match rejects.photos {
        1 => "1 rejected photo".into(),
        n => format!("{} rejected photos", text::thousands(n)),
    };
    format!("Move {photos} to the {TRASH}?")
}

/// What the user should know before answering.
fn facts(rejects: &Rejects) -> Vec<String> {
    let mut facts = vec![format!(
        "{}, {}. You can undo this.",
        files(rejects.files()),
        text::bytes(rejects.bytes)
    )];
    if rejects.are_extra {
        facts.push("One copy of each photo stays, with your edits and marks.".into());
        facts.push("Pica compares every byte before it moves a file.".into());
        return facts;
    }
    match rejects.elsewhere {
        0 => {}
        1 => facts.push("1 has another copy, which stays.".into()),
        n => facts.push(format!(
            "{} have another copy, which stays.",
            text::thousands(n)
        )),
    }
    match rejects.out_of_reach {
        0 => {}
        1 => facts.push("1 more isn't on a drive that's plugged in. It stays too.".into()),
        n => facts.push(format!(
            "{} more aren't on a drive that's plugged in. They stay too.",
            text::thousands(n)
        )),
    }
    facts
}

pub fn explain(rejects: &Rejects) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_color(rgb(SECONDARY))
        .children(facts(rejects))
}
