//! Making photos larger: what the user can ask for, and seeing how far it is.

use crate::{
    dialog::{Dialog, chip, choices},
    photo_view::mark,
    text,
    window::{Pica, SECONDARY},
};
use gpui::{Context, Div, FontWeight, IntoElement, div, prelude::*, px, rgb};
use pica_library::{Model, Readiness, Upscaler, Upscaling};

/// The setting for the one that the user wants.
const CHOICE: &str = "upscaler";

pub fn name(how: Upscaler) -> &'static str {
    match how {
        Upscaler::Restore => "Restore, 2×",
        Upscaler::RestoreMore => "Restore, 4×",
        Upscaler::Careful => "Careful, 2×",
    }
}

fn explanation(how: Upscaler) -> &'static str {
    match how {
        Upscaler::Restore => "Takes away noise and draws fine detail. For most photos.",
        Upscaler::RestoreMore => "The same, four times as wide and high. For tiny photos.",
        Upscaler::Careful => "Adds less, in a fraction of the time. For sharp photos.",
    }
}

/// How far it is, in words and as a part of 100.
pub fn progress(now: &Upscaling) -> (String, u32) {
    let percent = |part: f32| (part * 100.0) as u32;
    match now.total {
        0 | 1 => (format!("{}%", percent(now.part)), percent(now.part)),
        total => {
            let at = (now.done + 1).min(total);
            let all = (now.done as f32 + now.part) / total as f32;
            (format!("{at} of {total}"), percent(all))
        }
    }
}

impl Pica {
    /// The one that the user wants if they don't say so.
    fn upscaler(&self) -> Upscaler {
        let chosen = self.library.setting(CHOICE);
        let chosen = chosen.and_then(|id| Upscaler::of(&id));
        chosen.unwrap_or_default()
    }

    fn choose_upscaler(&mut self, how: Upscaler, cx: &mut Context<Self>) {
        self.library.set_setting(CHOICE, how.id());
        cx.notify();
    }

    /// Makes the open or selected photos larger, in a certain way or the one from before.
    /// Without a certain one, it also stops that, or goes back to their own pixels.
    pub fn upscale(&mut self, how: Option<Upscaler>, cx: &mut Context<Self>) {
        let mut photos = self.targets();
        if photos.is_empty() {
            return self.say("Select photos first", cx);
        }
        photos.retain(|photo| self.library.video(*photo).is_none());
        if photos.is_empty() {
            return self.say("Videos can't be upscaled", cx);
        }
        if let Some(how) = how {
            self.choose_upscaler(how, cx);
        } else if self.library.is_upscaling(&photos) {
            self.library.stop_upscaling(&photos);
            return self.say("Stopped upscaling", cx);
        } else if photos.iter().all(|p| self.library.upscaled(*p).is_some()) {
            self.library.downscale(&photos);
            return self.say("Back to the original pixels", cx);
        }
        if self.status.model(Model::Upscalers) == Readiness::Missing {
            self.dialog = Some(Dialog::Model(Model::Upscalers));
            return cx.notify();
        }
        self.begin_upscaling(cx);
    }

    /// The model is there, or on its way.
    pub fn begin_upscaling(&mut self, cx: &mut Context<Self>) {
        let how = self.upscaler();
        let photos = self.targets();
        match self.library.upscale(&photos, how) {
            0 if !self.library.is_upscaling(&photos) => {
                self.say(format!("Already upscaled with “{}”", name(how)), cx);
            }
            // The open one says so itself.
            0 | 1 if self.current().is_some() => {}
            count => {
                let words = format!("Upscaling {}. ⇧E stops it", text::photos(count));
                self.say(words, cx);
            }
        }
        cx.notify();
    }

    /// Says that the open photo is larger than it was, or about to be.
    pub fn upscale_mark(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let photo = self.current()?;
        if self.editing.crop.is_some() || self.is_comparing() {
            return None;
        }
        let now = self.status.upscale.filter(|now| now.photo == photo);
        let is_ready = self.status.model(Model::Upscalers) == Readiness::Ready;
        let (words, does) = match (now, self.library.upscaled(photo)) {
            (Some(now), _) => (format!("Upscaling… {:.0}%", now.part * 100.0), "Stop"),
            _ if self.library.is_upscaling(&[photo]) => {
                let waits = match is_ready {
                    true => "Waiting for other photos",
                    false => "Getting the model",
                };
                (format!("{waits}…"), "Stop")
            }
            (_, Some(larger)) => (format!("Upscaled {}×", larger.how.times()), "Undo"),
            _ => return None,
        };
        let mark = mark("upscaled", false)
            .flex_none()
            .child(words)
            .child(div().font_weight(FontWeight::SEMIBOLD).child(does))
            .child(div().opacity(0.6).child("⇧E"))
            .on_click(cx.listener(|this, _, _, cx| this.upscale(None, cx)));
        Some(mark)
    }

    /// What the info card says about it.
    pub fn about_upscaled(&self, photo: u32) -> Option<String> {
        let larger = self.library.upscaled(photo)?;
        let (width, height) = larger.size;
        let how = name(larger.how);
        Some(format!("Upscaled to {width} × {height} with “{how}”"))
    }

    /// Which one it is from now on, for the settings.
    pub fn upscaler_choices(&self, cx: &mut Context<Self>) -> Div {
        let now = self.upscaler();
        let choice = |how: Upscaler| {
            chip(how.id(), name(how), how == now)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_upscaler(how, cx)))
        };
        div()
            .flex_none()
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child("Upscale photos with")
            .child(choices(Upscaler::ALL.map(choice)))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child(explanation(now)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_how_far_it_is() {
        let now = |part, done, total| {
            let photo = 7;
            progress(&Upscaling {
                photo,
                part,
                done,
                total,
            })
        };
        assert_eq!(now(0.431, 0, 1), ("43%".into(), 43));
        assert_eq!(now(0.5, 1, 4), ("2 of 4".into(), 37));
    }
}
