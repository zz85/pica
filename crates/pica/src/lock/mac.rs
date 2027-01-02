//! What only macOS can tell.

use block2::RcBlock;
use futures::channel::oneshot;
use gpui::{App, Window};
use objc2::runtime::Bool;
use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
use objc2_foundation::{NSError, NSString};
use objc2_local_authentication::{LAContext, LAPolicy};
use std::{cell::RefCell, time::Duration};

pub const BEHIND: &str = "In the sidebar, behind Touch ID or your Mac's password.";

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

/// macOS knows by itself whether somebody is there.
pub fn heed(_: &mut Window, _: &mut App) {}

/// How long nobody has used the mouse or a key.
pub fn idle() -> Duration {
    let any = CGEventType(u32::MAX);
    let state = CGEventSourceStateID::CombinedSessionState;
    let seconds = CGEventSource::seconds_since_last_event_type(state, any);
    Duration::from_secs_f64(seconds.max(0.0))
}
