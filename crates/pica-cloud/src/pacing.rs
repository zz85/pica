//! Keeps requests far enough apart. Work nobody is waiting for lets the user's
//! own requests go first.

use crate::{
    Stop,
    http::{Incoming, retry_delay},
};
use std::{
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

/// Nothing starts this soon after a user's request unless the user asked for it.
const QUIET: Duration = Duration::from_secs(1);
/// But it always continues after this long, so browsing can't stop it for good.
const LONGEST: Duration = Duration::from_secs(5);
/// The longest break that a service gets.
const LONGEST_BREAK: Duration = Duration::from_secs(180);

pub struct Pacing {
    /// Between the starts of two requests.
    gap: Duration,
    clock: Mutex<Clock>,
}

#[derive(Clone, Copy, Default)]
struct Clock {
    /// When the next request may start.
    next: Option<Instant>,
    /// When the user last asked for something.
    asked: Option<Instant>,
}

impl Clock {
    /// How long to wait before asking again whether to start. Work nobody waits
    /// for passes the time when it began to wait.
    fn wait(&self, now: Instant, idle_since: Option<Instant>) -> Duration {
        let early = self
            .next
            .map_or(Duration::ZERO, |next| next.saturating_duration_since(now));
        if !early.is_zero() {
            return early;
        }
        match (idle_since, self.asked) {
            (Some(since), Some(asked)) if now.duration_since(since) < LONGEST => {
                (asked + QUIET).saturating_duration_since(now)
            }
            _ => Duration::ZERO,
        }
    }

    fn started(&mut self, now: Instant, gap: Duration, urgent: bool) {
        self.next = Some(now + gap);
        if urgent {
            self.asked = Some(now);
        }
    }
}

impl Pacing {
    pub fn new(gap: Duration) -> Self {
        Self {
            gap,
            clock: Mutex::default(),
        }
    }

    /// Waits for this request's turn.
    pub fn wait(&self, urgent: bool, stop: &Stop) -> io::Result<()> {
        let since = (!urgent).then(Instant::now);
        loop {
            let delay = {
                let mut clock = self.clock.lock().unwrap();
                let now = Instant::now();
                let delay = clock.wait(now, since);
                if delay.is_zero() {
                    clock.started(now, self.gap, urgent);
                    return Ok(());
                }
                delay
            };
            if !stop.sleep(delay) {
                return Err(crate::http::stopped());
            }
        }
    }

    /// Slows down if the answer says so.
    pub fn heed(&self, answer: &Incoming) {
        if matches!(answer.status(), 429 | 503) {
            let wait = retry_delay(answer.header("retry-after"));
            self.defer(wait.unwrap_or(Duration::from_secs(1)).min(LONGEST_BREAK));
        }
    }

    /// The service asked for a break.
    pub fn defer(&self, delay: Duration) {
        let mut clock = self.clock.lock().unwrap();
        let next = Instant::now() + delay;
        clock.next = Some(clock.next.map_or(next, |now| now.max(next)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_work_waits_for_the_user_but_never_stops() {
        let gap = Duration::from_millis(200);
        // Runs a simulated clock, and returns how long each request waited.
        let waited = |clock: &mut Clock, now: &mut Instant, urgent: bool| {
            let started = *now;
            loop {
                let delay = clock.wait(*now, (!urgent).then_some(started));
                if delay.is_zero() {
                    break;
                }
                *now += delay;
            }
            clock.started(*now, gap, urgent);
            *now - started
        };
        let (mut clock, mut now) = (Clock::default(), Instant::now());
        assert_eq!(waited(&mut clock, &mut now, false), Duration::ZERO);
        assert_eq!(waited(&mut clock, &mut now, false), gap);
        // The user only waits for their turn, and then has a second of peace.
        assert_eq!(waited(&mut clock, &mut now, true), gap);
        assert_eq!(waited(&mut clock, &mut now, false), QUIET);
        assert_eq!(waited(&mut clock, &mut now, false), gap);

        // Someone who asks for something all the time slows it down, no more.
        let started = now;
        loop {
            clock.started(now, gap, true);
            if clock.wait(now + gap, Some(started)).is_zero() {
                break;
            }
            now += Duration::from_millis(300);
        }
        assert!((LONGEST..LONGEST + QUIET).contains(&(now + gap - started)));
    }

    #[test]
    fn a_break_holds_everyone_back() {
        let pacing = Pacing::new(Duration::ZERO);
        let stop = Stop::default();
        pacing.defer(Duration::from_millis(60));
        let started = Instant::now();
        pacing.wait(true, &stop).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(60));
        pacing.defer(Duration::from_secs(100));
        stop.stop();
        assert!(pacing.wait(true, &stop).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
