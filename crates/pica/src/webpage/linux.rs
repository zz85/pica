//! There's nothing yet to show a company's page for signing in with, and no place to keep
//! a sign-in. Nobody is offered cloud libraries here.

use super::Outcome;
use futures::channel::mpsc::UnboundedSender;
use gpui::Window;
use std::convert::Infallible as Never;

/// What a page is shown over.
pub type Over = ();

pub fn over(_: &Window) -> Option<Over> {
    None
}

pub struct Page(Never);

impl Page {
    pub fn open(_: &str, _: Option<Over>, _: UnboundedSender<Outcome>) -> Option<Self> {
        None
    }

    pub fn look_for_token(&self) {
        match self.0 {}
    }
}

#[cfg(feature = "shot")]
pub mod look {
    use image::RgbaImage;

    pub fn is_loading() -> bool {
        false
    }

    pub fn press(_: &str) -> bool {
        false
    }

    pub async fn picture(_: f32) -> Option<RgbaImage> {
        None
    }
}
