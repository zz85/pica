//! Thread priorities, so background work never delays a frame.

use crate::system::{Priority, set_priority};

/// Drawing waits for this thread.
pub fn drawing() {
    set_priority(Priority::Drawing);
}

/// Someone is waiting to see this, but frames come first.
pub fn loading() {
    set_priority(Priority::Loading);
}

/// Nobody is waiting for this.
pub fn background() {
    set_priority(Priority::Background);
}
