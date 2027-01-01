//! Thread priorities, so background work never delays a frame.

/// Drawing waits for this thread.
pub fn drawing() {
    #[cfg(target_os = "macos")]
    set(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE);
}

/// Someone is waiting to see this, but frames come first.
pub fn loading() {
    #[cfg(target_os = "macos")]
    set(libc::qos_class_t::QOS_CLASS_USER_INITIATED);
}

/// Nobody is waiting for this.
pub fn background() {
    #[cfg(target_os = "macos")]
    set(libc::qos_class_t::QOS_CLASS_UTILITY);
}

#[cfg(target_os = "macos")]
fn set(class: libc::qos_class_t) {
    // SAFETY: only changes the calling thread's scheduling.
    unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
}
