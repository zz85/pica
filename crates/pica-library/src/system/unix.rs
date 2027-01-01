//! What macOS and Linux have in common.

use std::{
    ffi::CString,
    fs::{File, Metadata},
    io,
    os::unix::{
        ffi::OsStrExt as _,
        fs::{FileExt as _, MetadataExt as _},
    },
    path::{Path, PathBuf},
};

pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    path.canonicalize()
}

pub fn modified(info: &Metadata) -> i64 {
    info.mtime() * 1_000_000_000 + info.mtime_nsec()
}

pub fn number(file: &File) -> io::Result<(u64, u64)> {
    file.metadata().map(|info| (info.dev(), info.ino()))
}

pub fn on_disk(path: &Path) -> u64 {
    path.metadata().map_or(0, |info| info.blocks() * 512)
}

pub fn read_at(file: &File, into: &mut [u8], at: u64) -> io::Result<()> {
    file.read_exact_at(into, at)
}

pub fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    file.write_all_at(bytes, at)
}

pub fn text(path: &Path) -> io::Result<CString> {
    Ok(CString::new(path.as_os_str().as_bytes())?)
}

pub fn need_soon(bytes: &[u8]) {
    // SAFETY: it only wants to know how large pages are.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    let before = bytes.as_ptr() as usize % page;
    // SAFETY: the page that it starts in is a part of the same map.
    unsafe {
        let start = bytes.as_ptr().sub(before).cast_mut().cast();
        libc::madvise(start, before + bytes.len(), libc::MADV_WILLNEED);
    }
}
