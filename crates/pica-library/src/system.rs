//! What every system does in its own way: drives, moving files, and how much room there
//! is. Each has the same functions, in a file of its own.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as own;
#[cfg(target_os = "macos")]
use mac as own;
#[cfg(windows)]
use windows as own;

use crate::volumes::Volume;
use anyhow::Result;
use std::{
    fs::{File, Metadata},
    io,
    path::{Path, PathBuf},
};

/// Drives that are plugged in right now.
pub fn mounted() -> Vec<Volume> {
    own::mounted()
}

/// The same path without links in it, the way drives are called.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    own::resolve(path)
}

/// Whether a folder isn't the user's own, such as those of the system and of apps.
pub fn is_private(path: &Path, info: &Metadata) -> bool {
    own::is_private(path, info)
}

/// The time of a file's last change, in nanoseconds from 1970.
pub fn modified(info: &Metadata) -> i64 {
    own::modified(info)
}

/// What a file has that no other one has, whatever it's called.
pub fn number(file: &File) -> io::Result<(u64, u64)> {
    own::number(file)
}

/// What a file takes on its drive. It can have holes, which take no room.
pub fn on_disk(path: &Path) -> u64 {
    own::on_disk(path)
}

/// Bytes free on the drive a folder is on.
pub fn room(folder: &Path) -> u64 {
    own::room(folder)
}

/// Gives a part of a file back to the drive, if that can do it. It's zeros then.
pub fn forget_part(file: &File, start: u64, end: u64) {
    own::forget_part(file, start, end);
}

/// Says that everything in a folder can be fetched again.
pub fn keep_out_of_backups(folder: &Path) {
    own::keep_out_of_backups(folder);
}

/// Moves a file, but never onto another one.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    own::rename_new(from, to)
}

/// Whether videos and music can be played and written.
pub const HAS_VIDEOS: bool = cfg!(any(target_os = "macos", windows));
/// Whether the system itself finds faces, and says how good photos are. Elsewhere, Pica's
/// own models do, once the user has got them.
pub const HAS_VISION: bool = cfg!(target_os = "macos");
/// Whether there's a safe place for the sign-ins of cloud libraries, and a page to sign in
/// on.
pub const HAS_CLOUDS: bool = cfg!(any(target_os = "macos", windows));
/// Whether the sign-in of Amazon's own app can be found.
pub const HAS_AMAZON: bool = cfg!(target_os = "macos");
/// Whether the app can replace itself with a newer one.
pub const HAS_UPDATES: bool = cfg!(target_os = "macos");

/// What the Trash is called, and moving something there.
pub const TRASH: &str = own::TRASH;
pub const TO_TRASH: &str = own::TO_TRASH;

/// Moves a file to the Trash, and returns where it is now.
pub fn to_trash(path: &Path) -> Result<PathBuf> {
    own::to_trash(path)
}

/// Says that a file that was there in the Trash has come back.
pub fn left_trash(was: &Path) {
    own::left_trash(was);
}

/// What the system's own tools call the app's memory.
pub fn memory() -> u64 {
    own::memory()
}

/// How much something matters that a thread does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    Drawing,
    Loading,
    Background,
}

pub fn set_priority(priority: Priority) {
    own::set_priority(priority);
}

/// Reads a part of a file, wherever others are reading.
pub fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<()> {
    own::read_at(file, into, at)
}

/// The same for writing.
pub fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    own::write_at(file, bytes, at)
}

/// Has a part of a file that's mapped into memory read from the disk.
pub fn need_soon(bytes: &[u8]) {
    own::need_soon(bytes);
}
