//! There's nothing yet to ask whether it's the user, so hidden photos stay hidden.

use std::{
    future::{Ready, ready},
    time::Duration,
};

pub fn ask(_: &str) -> Ready<Result<bool, String>> {
    ready(Err("Hidden photos can't be shown here yet".into()))
}

/// How long nobody has used the mouse or a key.
pub fn idle() -> Duration {
    Duration::ZERO
}
