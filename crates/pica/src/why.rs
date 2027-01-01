//! Says in words why a photo could go, or why it stays: in one or two on the photo in
//! the grid, and in a sentence when it's open.

use crate::{
    photo_view::{mark, tag},
    text,
    window::{Pica, overlay},
};
use gpui::{Context, FontWeight, IntoElement, div, prelude::*, px, rgb};
use pica_grid::{Remark, Remarks};
use pica_library::{Auto, Fault, Flag, Part, Verdict, View, Why};
use std::sync::Arc;

/// The color of the mark on photos that could go.
pub const DOUBTFUL: u32 = 0xff9f0a;

/// What to write on the photos of a page, or on those that Pica would reject.
pub fn remarks(view: &View) -> Option<Remarks> {
    if let (Some(Auto::Rejects), Some(advice)) = (view.filter.auto, &view.advice) {
        let advice = advice.clone();
        return Some(Arc::new(move |photo| {
            let (_, verdict) = advice.reject(photo)?;
            Some(Remark {
                words: in_short(verdict),
                stays: false,
            })
        }));
    }
    let Part::Faulty(faulty) = &view.part else {
        return None;
    };
    let faulty = faulty.clone();
    Some(Arc::new(move |photo| {
        faulty.verdict(photo).map(|verdict| Remark {
            words: in_short(verdict),
            stays: !verdict.goes,
        })
    }))
}

/// The most important reason.
pub fn in_short(verdict: &Verdict) -> &'static str {
    let Some(why) = verdict.why.first() else {
        return "";
    };
    match (verdict.goes, why) {
        (true, why) => match why {
            Why::Pixels(..) => "Smaller",
            Why::Bytes(..) => "Smaller file",
            Why::Camera => "No camera data",
            Why::Heic => "Not HEIC",
            Why::Elsewhere | Why::Alike => "One too many",
            Why::Picked | Why::Starred | Why::Edited | Why::Liked => "You like another",
            Why::Looks => "Looks worse",
            Why::Faces => "Faces worse",
            Why::Sharp => "Less sharp",
            Why::Dark => "Too dark",
            Why::Flat => "Empty",
            Why::Blurry => "Blurry",
            Why::Named | Why::Screen => "Screenshot",
            Why::Paper => "Note",
            Why::Extra(..) | Why::Aside | Why::Deeper => "Extra copy",
            // These only speak for a photo.
            Why::Another | Why::Kept | Why::Unsure => "",
        },
        (false, why) => match why {
            Why::Pixels(..) => "Stays · largest",
            Why::Bytes(..) => "Stays · largest file",
            Why::Camera => "Stays · camera data",
            Why::Heic => "Stays · HEIC",
            Why::Elsewhere => "Stays · also elsewhere",
            Why::Picked => "Stays · your pick",
            Why::Starred => "Stays · your stars",
            Why::Edited => "Stays · edited",
            Why::Liked => "Stays · you like it",
            Why::Looks => "Stays · looks better",
            Why::Faces => "Stays · better faces",
            Why::Sharp | Why::Blurry => "Stays · sharper",
            Why::Dark | Why::Flat => "Stays · better light",
            Why::Another => "Stays · shows more",
            Why::Kept => "Stays · you said so",
            _ => "Stays",
        },
    }
}

/// "0.5 MP instead of 2.5 MP", unless they look the same.
fn instead(own: String, other: String) -> String {
    match own == other {
        true => String::new(),
        false => format!(": {own} instead of {other}"),
    }
}

fn pixels(own: u64, other: u64) -> String {
    let least = if own.min(other) < 10_000_000 { 1 } else { 0 };
    let size = |area: u64, digits: usize| format!("{:.digits$} MP", area as f64 / 1e6);
    // As exact as it has to be to see that they're different.
    let clear = (least..least + 2).find(|digits| size(own, *digits) != size(other, *digits));
    let digits = clear.unwrap_or(least + 2);
    instead(size(own, digits), size(other, digits))
}

fn bytes(own: u64, other: u64) -> String {
    instead(text::bytes(own), text::bytes(other))
}

/// All reasons.
fn in_full(fault: Fault, verdict: &Verdict) -> String {
    let why = &verdict.why;
    let other = verdict.other.as_deref().unwrap_or("another one");
    match (fault, verdict.goes) {
        (Fault::Copied, _) => copied(why),
        (Fault::Double, true) => {
            let but = why.first().map_or(String::new(), |why| match why {
                Why::Pixels(own, other) => format!("but smaller{}", pixels(*own, *other)),
                Why::Bytes(own, other) => format!("but in a smaller file{}", bytes(*own, *other)),
                Why::Camera => "but without what a camera writes into it".into(),
                Why::Heic => "which is in the format of a phone, HEIC".into(),
                Why::Elsewhere => "which is also somewhere else".into(),
                liked => liked_words(liked)
                    .map_or("and just as good. One is enough".into(), |words| {
                        format!("which {words}")
                    }),
            });
            format!("Same picture as {other}, {but}")
        }
        (Fault::Similar, true) => match &why[..] {
            [Why::Alike] => format!("Like {other}, and about as good. One is enough"),
            [one] if liked_words(one).is_some() => {
                let words = liked_words(one).unwrap_or_default();
                format!("Like {other}, which {words}")
            }
            all => {
                let words = list(all, |why| match why {
                    Why::Looks => "Apple's Vision rates it lower",
                    Why::Faces => "people came out worse",
                    Why::Sharp => "less sharp",
                    Why::Blurry => "blurry",
                    Why::Dark => "too dark",
                    Why::Flat => "hardly anything on it",
                    Why::Paper => "more of a note",
                    _ => "",
                });
                format!("Not as good as {other}: {words}")
            }
        },
        (Fault::Blurry | Fault::Note, true) => {
            let words = list(why, |why| match why {
                Why::Dark => "too dark to see much",
                Why::Flat => "nearly the same tone everywhere",
                Why::Blurry => "not even its sharpest part is sharp",
                Why::Named => "it's called a screenshot",
                Why::Screen => "it's as large as a screen and not from a camera",
                Why::Paper => "it looks like a page, a receipt or a screen",
                _ => "",
            });
            capital(&words)
        }
        (_, false) => {
            let better = list(why, |why| match why {
                Why::Looks => "Apple's Vision rates it higher",
                Why::Faces => "people came out better",
                Why::Sharp | Why::Blurry => "sharper",
                Why::Dark | Why::Flat => "better light",
                Why::Paper => "less of a note",
                _ => "",
            });
            if !better.is_empty() {
                return format!("Better than what could go: {better}");
            }
            let words = why.iter().map(|why| match why {
                Why::Pixels(own, other) => format!("It's the largest{}", pixels(*own, *other)),
                Why::Bytes(own, other) => {
                    format!("It's the largest file{}", bytes(*own, *other))
                }
                Why::Camera => "It still has what a camera wrote into it".into(),
                Why::Heic => "It's in the format of a phone, HEIC".into(),
                Why::Elsewhere => "It's also somewhere else".into(),
                Why::Another => "It shows something that the others don't".into(),
                Why::Kept => "You said so".into(),
                Why::Unsure => "Nobody knows how many pixels it has, and its file is larger".into(),
                liked => match liked_words(liked) {
                    Some("you picked") => "You picked it".into(),
                    Some("you edited") => "You edited it".into(),
                    Some(words) => format!("It {words}"),
                    None => "It's as good as the others, and one is enough".into(),
                },
            });
            words.collect::<Vec<_>>().join(". ")
        }
    }
}

/// After "which", or nearly all of them after "it".
fn liked_words(why: &Why) -> Option<&'static str> {
    Some(match why {
        Why::Picked => "you picked",
        Why::Edited => "you edited",
        Why::Starred => "has stars",
        Why::Liked => "is a favorite or in an album",
        _ => return None,
    })
}

/// What's said about some reasons, one after another and each once.
fn list(why: &[Why], words: fn(&Why) -> &'static str) -> String {
    let mut all: Vec<&str> = Vec::new();
    for words in why.iter().map(words) {
        if !words.is_empty() && !all.contains(&words) {
            all.push(words);
        }
    }
    all.join(", ")
}

fn capital(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

fn copied(why: &[Why]) -> String {
    let [Why::Extra(copy, stays), because @ ..] = why else {
        return String::new();
    };
    if copy == stays {
        return format!("The same file is in {copy} twice, and one is enough");
    }
    let because = match because {
        [Why::Aside] => "which is called like a folder for copies",
        [Why::Deeper] => "which is further down",
        _ => "as one is enough",
    };
    format!("The same file is in {stays} and {copy}. It could go from {copy}, {because}")
}

impl Pica {
    /// The same as in the grid, on one of several photos that are compared.
    pub fn short_why(&self, photo: u32) -> Option<impl IntoElement + use<>> {
        let Remark { words, stays } = remarks(&self.view)?(photo)?;
        let is_rejected = self.library.marks().get(photo).flag() == Flag::Reject;
        let color = if stays { 0xffffff } else { DOUBTFUL };
        let words = overlay().left(px(8.0)).top(px(8.0)).child(words);
        (!(stays && is_rejected)).then(|| words.text_color(rgb(color)))
    }

    /// Says why the open photo could go, or why it stays. Together with others, a click
    /// shows all of them next to each other.
    pub fn why_mark(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.editing.crop.is_some() || self.is_comparing() {
            return None;
        }
        let photo = self.current()?;
        let (fault, verdict) = match (&self.view.part, self.auto()) {
            (Part::Faulty(faulty), _) => (faulty.fault, faulty.verdict(photo)?),
            (_, Some(Auto::Rejects)) => self.view.advice.as_ref()?.reject(photo)?,
            _ => return None,
        };
        let (color, head) = match (verdict.goes, fault) {
            (true, Fault::Copied) => (DOUBTFUL, "Extra copy"),
            (true, _) => (DOUBTFUL, "Could go"),
            (false, _) => (0xffffff, "Stays"),
        };
        let words = [
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(head),
            div().min_w_0().child(in_full(fault, verdict)),
        ];
        // All of it has to be there, also in a narrow window.
        let tall =
            |own: gpui::Stateful<gpui::Div>| own.h_auto().min_h(px(24.0)).min_w_0().py(px(3.0));
        Some(match self.group_of(photo) {
            Some(_) => tall(mark("why", false))
                .children(words)
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Compare"),
                )
                .child(div().flex_none().opacity(0.6).child("C"))
                .on_click(cx.listener(|this, _, _, cx| this.compare_photos(cx))),
            None => tall(tag("why", false)).children(words),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn goes(why: &[Why]) -> Verdict {
        Verdict {
            goes: true,
            why: why.to_vec(),
            other: Some("IMG_1.jpg".into()),
        }
    }

    fn stays(why: &[Why]) -> Verdict {
        Verdict {
            goes: false,
            why: why.to_vec(),
            other: None,
        }
    }

    #[test]
    fn reasons_are_said_in_words() {
        use Fault::{Blurry, Copied, Double, Note, Similar};
        let extra = Why::Extra("“backup”".into(), "“Trip”".into());
        let twice = Why::Extra("“Trip”".into(), "“Trip”".into());
        let small = Why::Pixels(480_000, 12_200_000);
        for (fault, verdict, short, full) in [
            (
                Double,
                goes(&[small]),
                "Smaller",
                "Same picture as IMG_1.jpg, but smaller: 0.5 MP instead of 12.2 MP",
            ),
            (
                Double,
                goes(&[Why::Pixels(12_100_000, 12_200_000)]),
                "Smaller",
                "Same picture as IMG_1.jpg, but smaller: 12.1 MP instead of 12.2 MP",
            ),
            (
                Double,
                goes(&[Why::Starred]),
                "You like another",
                "Same picture as IMG_1.jpg, which has stars",
            ),
            (
                Double,
                goes(&[Why::Alike]),
                "One too many",
                "Same picture as IMG_1.jpg, and just as good. One is enough",
            ),
            (
                Double,
                stays(&[Why::Picked, Why::Bytes(3_200_000, 400_000)]),
                "Stays · your pick",
                "You picked it. It's the largest file: 3.2 MB instead of 400 KB",
            ),
            (
                Similar,
                goes(&[Why::Blurry, Why::Faces]),
                "Blurry",
                "Not as good as IMG_1.jpg: blurry, people came out worse",
            ),
            (
                Similar,
                goes(&[Why::Picked]),
                "You like another",
                "Like IMG_1.jpg, which you picked",
            ),
            (
                Similar,
                stays(&[Why::Blurry, Why::Looks, Why::Sharp]),
                "Stays · sharper",
                "Better than what could go: sharper, Apple's Vision rates it higher",
            ),
            (
                Blurry,
                goes(&[Why::Dark, Why::Blurry]),
                "Too dark",
                "Too dark to see much, not even its sharpest part is sharp",
            ),
            (
                Note,
                goes(&[Why::Named, Why::Screen]),
                "Screenshot",
                "It's called a screenshot, it's as large as a screen and not from a camera",
            ),
            (
                Copied,
                goes(&[extra, Why::Aside]),
                "Extra copy",
                "The same file is in “Trip” and “backup”. It could go from “backup”, \
                 which is called like a folder for copies",
            ),
            (
                Copied,
                goes(&[twice]),
                "Extra copy",
                "The same file is in “Trip” twice, and one is enough",
            ),
        ] {
            assert_eq!(in_short(&verdict), short);
            assert_eq!(in_full(fault, &verdict), full);
        }
    }
}
