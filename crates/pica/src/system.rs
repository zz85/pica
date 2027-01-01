//! What every system does in its own way for the interface. Each has the same functions, in
//! a file of its own.

#[cfg_attr(target_os = "macos", path = "system/mac.rs")]
#[cfg_attr(target_os = "linux", path = "system/linux.rs")]
#[cfg_attr(windows, path = "system/windows.rs")]
mod own;

#[cfg(not(target_os = "macos"))]
mod other;

pub use own::*;
