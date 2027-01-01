//! Hidden photos stay out of sight. They're only mentioned if the user wants that,
//! and only shown once macOS says that it's them: with Touch ID, a watch or the
//! password of the Mac. Pica has no password of its own, and learns none.

use crate::{settings::Setting, window::Pica};
use futures::channel::oneshot;
use gpui::{Context, Task};
use pica_library::{EVERYTHING, Part};
use std::time::{Duration, Instant};

/// They're locked again when nobody has looked at them for this long.
const AWAY: Duration = Duration::from_secs(60);
/// The same if they're on screen, but nobody touches the Mac.
const IDLE: Duration = Duration::from_secs(180);
const CHECK: Duration = Duration::from_secs(5);

/// Whether hidden photos can be seen.
#[derive(Default)]
pub struct Lock {
    /// When somebody last looked at them, if it's open.
    open: Option<Instant>,
    asking: Option<Task<()>>,
    watching: Option<Task<()>>,
}

impl Lock {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    #[cfg(feature = "shot")]
    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// Whether it's time to lock them again. `idle` is how long nobody has touched
    /// the Mac.
    fn is_over(&mut self, on_screen: bool, playing: bool, idle: Duration) -> bool {
        let Some(seen) = &mut self.open else {
            return true;
        };
        if on_screen {
            *seen = Instant::now();
            return idle >= IDLE && !playing;
        }
        seen.elapsed() >= AWAY
    }
}

impl Pica {
    /// Whether something hidden is on screen, or will be in a moment.
    fn shows_hidden(&self) -> bool {
        self.library.shown().1 == Part::Hidden
    }

    /// Hidden photos of the source on screen, for a key.
    pub fn go_to_hidden(&mut self, cx: &mut Context<Self>) {
        if self.has(Setting::Hidden) {
            let source = self.library.shown().0;
            self.show_hidden(source.or(Some(EVERYTHING)), cx);
        }
    }

    /// Shows hidden photos, after making sure that it's the user who wants that.
    pub fn show_hidden(&mut self, source: Option<i64>, cx: &mut Context<Self>) {
        if self.lock.is_open() {
            let show = self.arrangement.show();
            self.show_part_of(source, Part::Hidden, show, cx);
            return;
        }
        let answer = who::ask("show your hidden photos");
        self.lock.asking = Some(cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.lock.asking = None;
                match answer {
                    Ok(true) => {
                        this.lock.open = Some(Instant::now());
                        this.watch_lock(cx);
                        this.show_hidden(source, cx);
                    }
                    Ok(false) => {}
                    Err(why) => this.say(why, cx),
                }
            });
        }));
    }

    fn watch_lock(&mut self, cx: &mut Context<Self>) {
        self.lock.watching = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK).await;
                let still = this.update(cx, |this, cx| {
                    let (on_screen, playing) = (this.shows_hidden(), this.is_showing());
                    let over = this.lock.is_over(on_screen, playing, who::idle());
                    if over {
                        this.lock_hidden(cx);
                    }
                    !over
                });
                if !still.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Locks them again, and leaves if they're on screen.
    pub fn lock_hidden(&mut self, cx: &mut Context<Self>) {
        self.lock.open = None;
        self.places.retain(|(_, part, _), _| *part != Part::Hidden);
        if self.shows_hidden() {
            self.go_out(cx);
        }
        cx.notify();
    }
}

#[cfg(feature = "shot")]
use pretend as who;
#[cfg(not(feature = "shot"))]
use system as who;

/// What only macOS can tell.
#[cfg_attr(feature = "shot", allow(dead_code))]
mod system {
    use super::*;
    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
    use objc2_foundation::{NSError, NSString};
    use objc2_local_authentication::{LAContext, LAPolicy};
    use std::cell::RefCell;

    /// Whether the person in front of the Mac is its user. An error says why that
    /// can't be found out.
    pub fn ask(reason: &str) -> impl Future<Output = Result<bool, String>> + use<> {
        let (sender, receiver) = oneshot::channel();
        let policy = LAPolicy::DeviceOwnerAuthentication;
        // SAFETY: these can be called from any thread, and the answer comes once.
        let context = unsafe { LAContext::new() };
        let can = unsafe { context.canEvaluatePolicy_error(policy) };
        if can.is_ok() {
            let sender = RefCell::new(Some(sender));
            let answer = RcBlock::new(move |yes: Bool, _: *mut NSError| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(yes.as_bool());
                }
            });
            let reason = NSString::from_str(reason);
            unsafe {
                context.evaluatePolicy_localizedReason_reply(policy, &reason, &answer);
            }
        }
        async move {
            // Letting go of it would take the question back.
            let _context = context;
            can.map_err(|_| "Your Mac needs a password for that".to_owned())?;
            Ok(receiver.await.unwrap_or(false))
        }
    }

    /// How long nobody has used the mouse or a key.
    pub fn idle() -> Duration {
        let any = CGEventType(u32::MAX);
        let state = CGEventSourceStateID::CombinedSessionState;
        let seconds = CGEventSource::seconds_since_last_event_type(state, any);
        Duration::from_secs_f64(seconds.max(0.0))
    }
}

/// While the app works by itself, nobody is asked anything.
#[cfg(feature = "shot")]
pub mod pretend {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        static ANSWER: Cell<bool> = const { Cell::new(false) };
    }

    /// What the user would say from now on.
    pub fn answer(yes: bool) {
        ANSWER.set(yes);
    }

    pub fn ask(_: &str) -> impl Future<Output = Result<bool, String>> + use<> {
        let (sender, receiver) = oneshot::channel();
        let _ = sender.send(ANSWER.get());
        async move { Ok(receiver.await.unwrap_or(false)) }
    }

    pub fn idle() -> Duration {
        Duration::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_photos_are_locked_again() {
        let second = Duration::from_secs(1);
        let mut lock = Lock::default();
        assert!(!lock.is_open() && lock.is_over(true, false, Duration::ZERO));
        // On screen, it stays open as long as somebody is there, or something plays.
        let before = Instant::now() - AWAY - second;
        lock.open = Some(before);
        assert!(!lock.is_over(true, false, IDLE - second));
        assert!(lock.open > Some(before));
        assert!(lock.is_over(true, false, IDLE));
        assert!(!lock.is_over(true, true, IDLE));
        // Elsewhere, it doesn't matter what else is going on.
        assert!(!lock.is_over(false, false, IDLE));
        lock.open = Some(before);
        assert!(lock.is_over(false, true, Duration::ZERO));
    }
}
