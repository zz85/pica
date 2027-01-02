//! Songs where the system only decodes them, and has them heard.

use super::Speaker;
pub(crate) use crate::decoder::Song;
use crate::{
    decoder::{Sound, speakers},
    sound::Voice,
};
use anyhow::Result;
use std::path::Path;

/// A song that can be heard. If there are no speakers, it's over at once.
pub fn speaker(path: &Path) -> Result<Voice> {
    // So that one that can't be played is known now.
    Song::open(path)?;
    let path = path.to_owned();
    Ok(Voice::new(move || Sound::open(&path), speakers, |_, _| {}))
}

impl Speaker for Voice {
    fn play(&self) -> bool {
        Self::play(self, true);
        true
    }

    fn pause(&self) {
        Self::play(self, false);
    }

    fn is_playing(&self) -> bool {
        !self.is_over()
    }

    fn turn(&self, loud: f32, seconds: f64) {
        Self::turn(self, loud, seconds);
    }
}
