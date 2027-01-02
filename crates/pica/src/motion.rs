//! Things that move by themselves.

/// Goes from 0 to 1 or back in a set time.
#[derive(Clone, Copy, Debug)]
pub struct Glide {
    at: f32,
    to: f32,
    seconds: f32,
}

impl Glide {
    pub fn new(seconds: f32) -> Self {
        Self {
            at: 0.0,
            to: 0.0,
            seconds,
        }
    }

    /// Is there at once, or gone.
    pub fn jump(&mut self, there: bool) {
        self.go(there);
        self.at = self.to;
    }

    pub fn go(&mut self, there: bool) {
        self.to = if there { 1.0 } else { 0.0 };
    }

    /// Whether it's at 1, or on the way.
    pub fn is_on(&self) -> bool {
        self.to > 0.0
    }

    /// Whether it's at 0 and stays there.
    pub fn is_off(&self) -> bool {
        self.at == 0.0 && self.to == 0.0
    }

    /// Moves on. Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64) -> bool {
        let step = seconds as f32 / self.seconds;
        self.at += (self.to - self.at).clamp(-step, step);
        self.at != self.to
    }

    /// Where it is, starting and stopping gently.
    pub fn value(&self) -> f32 {
        self.at * self.at * (3.0 - 2.0 * self.at)
    }
}

/// Seconds since the last frame, for things that move.
pub fn since(last: &mut Option<std::time::Instant>, moving: bool) -> f64 {
    let now = std::time::Instant::now();
    let step = last.replace(now).map(|last| (now - last).as_secs_f64());
    match step {
        // Something in motion doesn't jump, but where frames are slow, it goes on.
        Some(step) if moving => step.min(0.1),
        // After a pause, starts with a single step.
        step => step.filter(|step| *step < 0.1).unwrap_or(1.0 / 120.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn slow_frames_go_on_and_pauses_do_not_count() {
        let step = |ago: u64, moving: bool| {
            let mut last = Instant::now().checked_sub(Duration::from_millis(ago));
            since(&mut last, moving)
        };
        assert_eq!(step(500, true), 0.1);
        assert_eq!(step(500, false), 1.0 / 120.0);
        for moving in [true, false] {
            assert!((0.02..0.1).contains(&step(20, moving)));
            assert_eq!(since(&mut None, moving), 1.0 / 120.0);
        }
    }

    #[test]
    fn goes_there_and_back_in_time() {
        let mut glide = Glide::new(0.2);
        assert!(glide.is_off() && !glide.tick(0.1));
        glide.go(true);
        assert!(glide.tick(0.1) && (glide.value() - 0.5).abs() < 1e-3);
        assert!(!glide.tick(0.15) && glide.value() == 1.0);
        glide.go(false);
        assert!(glide.tick(0.05) && !glide.is_on() && !glide.is_off());
        assert!(!glide.tick(1.0) && glide.is_off());
    }
}
