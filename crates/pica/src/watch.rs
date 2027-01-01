//! Times what the user waits for: frames, and photos to become sharp.

use crate::pictures::{Detail, Picture};
use pica_library::{
    log::{Line, Topic},
    stats::{Measure, Stats},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// What a frame may take at 120 a second.
pub const BUDGET: Duration = Duration::from_micros(8333);

pub struct Watch {
    pub stats: Arc<Stats>,
    /// When the app was started, until there are photos to see.
    pub launched: Option<Instant>,
    /// Off while the statistics are on screen, or they'd count themselves.
    pub frames: bool,
    /// The next frame is there to show new lines in the console. Another line about
    /// that one could go on forever.
    pub quiet: bool,
    /// When this frame began.
    began: Instant,
    /// The same of the one before, if it had to be followed by another.
    moving: Option<Instant>,
    open: Option<Open>,
}

/// The photo that's open.
struct Open {
    photo: u32,
    since: Instant,
    seen: bool,
    /// Or it can't get any sharper.
    sharp: bool,
}

impl Watch {
    pub fn new(stats: Arc<Stats>) -> Self {
        Self {
            stats,
            launched: None,
            frames: true,
            quiet: false,
            began: Instant::now(),
            moving: None,
            open: None,
        }
    }

    /// A photo is opened, unless it was open already.
    pub fn open(&mut self, photo: u32) {
        if self.open.as_ref().is_none_or(|open| open.photo != photo) {
            self.leave();
            self.open = Some(Open {
                photo,
                since: Instant::now(),
                seen: false,
                sharp: false,
            });
        }
    }

    /// It's closed, or another one takes its place.
    pub fn leave(&mut self) {
        if let Some(open) = self.open.take() {
            let took = open.since.elapsed();
            self.stats.note(Measure::View, took);
            if !open.sharp {
                self.stats.note(Measure::Unsharp, took);
            }
        }
    }

    /// The app starts to work on a frame.
    pub fn begin(&mut self) {
        self.began = Instant::now();
    }

    /// The frame is on its way to the screen. `waited` for the screen itself,
    /// `busy` if another one has to follow, `photos` if the grid has any.
    pub fn end(&mut self, waited: Duration, busy: bool, photos: bool) {
        if photos && let Some(launched) = self.launched.take() {
            let took = launched.elapsed();
            self.stats.note(Measure::Launch, took);
            let line = Line::new(Topic::App, "Pica", "Started, with photos on screen");
            self.stats.log.add(line.took(took));
        }
        if self.frames {
            let work = self.began.elapsed().saturating_sub(waited);
            self.stats.note(Measure::Frame, work);
            if work > BUDGET && !self.quiet {
                let line = Line::new(Topic::Problem, "Pica", "A slow frame");
                self.stats.log.add(line.took(work));
            }
            if let Some(before) = self.moving {
                self.stats.note(Measure::Gap, self.began - before);
            }
        }
        self.quiet = false;
        self.moving = busy.then_some(self.began);
    }

    /// Whether the last frame has to be followed by another.
    #[cfg(feature = "shot")]
    pub fn is_moving(&self) -> bool {
        self.moving.is_some()
    }

    /// There was no frame after all.
    pub fn skip(&mut self) {
        self.moving = None;
    }

    /// The open photo was drawn with this.
    pub fn drawn(&mut self, picture: Option<&Picture>) {
        let (Some(open), Some(picture)) = (&mut self.open, picture) else {
            return;
        };
        let took = open.since.elapsed();
        if !open.seen {
            open.seen = true;
            self.stats.note(Measure::Appear, took);
        }
        if !open.sharp && picture.detail >= Detail::Screen && !picture.limited {
            open.sharp = true;
            self.stats.note(Measure::Sharp, took);
        }
        // Without its drive, there's no waiting for more.
        open.sharp |= picture.limited;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_and_photos_are_counted_once() {
        let mut watch = Watch::new(Arc::default());
        watch.launched = Some(Instant::now());
        let frame = |watch: &mut Watch, busy, photos| {
            watch.begin();
            watch.end(Duration::ZERO, busy, photos);
        };
        frame(&mut watch, true, false);
        frame(&mut watch, true, true);
        frame(&mut watch, false, true);
        // Nothing moved before this one.
        frame(&mut watch, false, true);
        watch.frames = false;
        frame(&mut watch, true, true);
        let count = |watch: &Watch, measure| watch.stats.now().of(measure).count();
        let counts = [Measure::Launch, Measure::Frame, Measure::Gap];
        assert_eq!(counts.map(|measure| count(&watch, measure)), [1, 4, 2]);

        // Slow ones are told one by one, unless it's the console's own.
        watch.frames = true;
        let told = [false, true, false].map(|quiet| {
            let before = watch.stats.log.said();
            watch.quiet = quiet;
            watch.begin();
            std::thread::sleep(BUDGET * 2);
            watch.end(Duration::ZERO, false, true);
            watch.stats.log.said() - before
        });
        assert_eq!(told, [1, 0, 1]);

        watch.open(7);
        watch.open(7);
        watch.open(8);
        watch.leave();
        watch.leave();
        // Neither was ever drawn.
        let counts = [Measure::View, Measure::Unsharp, Measure::Sharp];
        assert_eq!(counts.map(|measure| count(&watch, measure)), [2, 2, 0]);
    }
}
