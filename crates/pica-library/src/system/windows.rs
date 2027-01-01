//! Windows, through its own functions.

use super::Priority;
use crate::volumes::{NAMELESS, Volume};
use anyhow::{Result, bail};
use std::{
    ffi::OsString,
    fs::{File, Metadata},
    io::{self, Error, ErrorKind},
    os::windows::{
        ffi::{OsStrExt as _, OsStringExt as _},
        fs::{FileExt as _, MetadataExt as _},
        io::AsRawHandle as _,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
        GetCompressedFileSizeW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileInformationByHandle,
        GetLogicalDrives, GetVolumeInformationW, INVALID_FILE_SIZE, MoveFileExW,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{FILE_ZERO_DATA_INFORMATION, FSCTL_SET_SPARSE, FSCTL_SET_ZERO_DATA},
        Memory::{PrefetchVirtualMemory, WIN32_MEMORY_RANGE_ENTRY},
        ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        },
        Threading::{
            GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
            THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
        },
        WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOTE, DRIVE_REMOVABLE},
    },
};

fn text(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn mounted() -> Vec<Volume> {
    // SAFETY: it only says which letters are in use.
    let letters = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|letter| letters >> letter & 1 == 1);
    letters
        .filter_map(|letter| describe(&format!("{}:\\", char::from(b'A' + letter))))
        .collect()
}

fn describe(root: &str) -> Option<Volume> {
    let mount = PathBuf::from(root);
    let path = text(&mount);
    let (mut name, mut serial) = ([0u16; 261], 0);
    // SAFETY: the path ends in a zero, and the name has the size that's given.
    unsafe {
        if !matches!(
            GetDriveTypeW(path.as_ptr()),
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_REMOTE
        ) {
            return None;
        }
        let found = GetVolumeInformationW(
            path.as_ptr(),
            name.as_mut_ptr(),
            name.len() as u32,
            &mut serial,
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        );
        // There may be no card in the reader.
        if found == 0 {
            return None;
        }
    }
    let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..end]);
    let name = match name.is_empty() {
        true => root.trim_end_matches('\\').to_owned(),
        false => name,
    };
    Some(Volume {
        uuid: match serial {
            0 => format!("{NAMELESS}{name}"),
            serial => format!("{serial:08X}"),
        },
        name,
        mount,
    })
}

/// Windows puts `\\?\` in front, which nobody else does.
pub fn resolve(path: &Path) -> io::Result<PathBuf> {
    let full = path.canonicalize()?;
    let wide: Vec<u16> = full.as_os_str().encode_wide().collect();
    let prefix: Vec<u16> = r"\\?\".encode_utf16().collect();
    let plain = wide.strip_prefix(&prefix[..]).filter(|rest| {
        // Others, such as those of a network, need it.
        rest.get(1) == Some(&u16::from(b':'))
    });
    Ok(plain.map_or(full.clone(), |plain| OsString::from_wide(plain).into()))
}

pub fn is_private(path: &Path, info: &Metadata) -> bool {
    const SYSTEM: [&str; 5] = [
        "Windows",
        "Program Files",
        "Program Files (x86)",
        "ProgramData",
        "$Recycle.Bin",
    ];
    let is_top = path.parent().is_some_and(|above| above.parent().is_none());
    let name = path.file_name().unwrap_or_default();
    info.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
        || is_top
            && SYSTEM
                .iter()
                .any(|system| name.eq_ignore_ascii_case(system))
}

/// Windows counts tenths of a microsecond from 1601.
pub fn modified(info: &Metadata) -> i64 {
    const TO_1970: i64 = 116_444_736_000_000_000;
    (info.last_write_time() as i64 - TO_1970) * 100
}

pub fn number(file: &File) -> io::Result<(u64, u64)> {
    // SAFETY: the handle is open, and it's filled in if that works.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
            return Err(Error::last_os_error());
        }
        let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
        Ok((info.dwVolumeSerialNumber.into(), index))
    }
}

pub fn on_disk(path: &Path) -> u64 {
    let Ok(info) = path.metadata() else { return 0 };
    let (path, mut high) = (text(path), 0);
    // SAFETY: the path ends in a zero.
    let low = unsafe { GetCompressedFileSizeW(path.as_ptr(), &mut high) };
    match low {
        INVALID_FILE_SIZE => info.len(),
        low => u64::from(high) << 32 | u64::from(low),
    }
}

pub fn room(folder: &Path) -> u64 {
    let (path, mut free) = (text(folder), 0);
    // SAFETY: the path ends in a zero.
    let known = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, null_mut(), null_mut()) };
    if known == 0 { 0 } else { free }
}

pub fn forget_part(file: &File, start: u64, end: u64) {
    let part = FILE_ZERO_DATA_INFORMATION {
        FileOffset: start as i64,
        BeyondFinalZero: end as i64,
    };
    let (handle, mut done) = (file.as_raw_handle(), 0);
    // SAFETY: the handle is open, and `part` is what the second call takes.
    unsafe {
        let none = null_mut();
        let sparse = DeviceIoControl(
            handle,
            FSCTL_SET_SPARSE,
            none,
            0,
            none,
            0,
            &mut done,
            null_mut(),
        );
        // Without that, it would only write zeros.
        if sparse != 0 {
            DeviceIoControl(
                handle,
                FSCTL_SET_ZERO_DATA,
                (&raw const part).cast(),
                size_of_val(&part) as u32,
                none,
                0,
                &mut done,
                null_mut(),
            );
        }
    }
}

/// Backups only ever have what the user chose.
pub fn keep_out_of_backups(_: &Path) {}

pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (source, target) = (text(from), text(to));
    // SAFETY: both end in a zero. Without any flag, it fails if something is there.
    match unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 0) } {
        0 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// What goes to the Recycle Bin can't be brought back from here yet, and from some drives
/// it would be gone for good.
pub const HAS_TRASH: bool = false;

pub fn to_trash(_: &Path) -> Result<PathBuf> {
    bail!("there's no Trash here")
}

pub fn left_trash(_: &Path) {}

/// The Task Manager says something similar.
pub fn memory() -> u64 {
    // SAFETY: it has the size that's given, and is filled in if that works.
    unsafe {
        let mut usage: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = size_of_val(&usage) as u32;
        let to = (&raw mut usage).cast::<PROCESS_MEMORY_COUNTERS>();
        match GetProcessMemoryInfo(GetCurrentProcess(), to, size) {
            0 => 0,
            _ => usage.PrivateUsage as u64,
        }
    }
}

pub fn set_priority(priority: Priority) {
    // Whoever is below others gets no time at all while those are busy, and that can be
    // any other program.
    let level = match priority {
        Priority::Drawing => THREAD_PRIORITY_ABOVE_NORMAL,
        Priority::Loading => THREAD_PRIORITY_NORMAL,
        Priority::Background => THREAD_PRIORITY_BELOW_NORMAL,
    };
    // SAFETY: only changes the calling thread's scheduling.
    unsafe { SetThreadPriority(GetCurrentThread(), level) };
}

/// Changes where the file itself would be read next, but nobody reads it that way.
pub fn read_at(file: &File, mut into: &mut [u8], mut at: u64) -> io::Result<()> {
    while !into.is_empty() {
        match file.seek_read(into, at) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(read) => {
                into = &mut into[read..];
                at += read as u64;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, at) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(written) => {
                bytes = &bytes[written..];
                at += written as u64;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_number_and_never_replaced() {
        let folder = tempfile::tempdir().unwrap();
        let (one, two) = (folder.path().join("a.jpg"), folder.path().join("b.jpg"));
        std::fs::write(&one, "one").unwrap();
        std::fs::write(&two, "two").unwrap();
        let of = |path: &Path| number(&File::open(path).unwrap()).unwrap();
        assert_ne!(of(&one), of(&two));
        // Small letters and capital ones are the same here.
        assert_eq!(of(&one), of(&folder.path().join("A.JPG")));
        let error = rename_new(&one, &two).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&two).unwrap(), b"two");
        let full = resolve(&one).unwrap();
        assert!(!full.to_str().unwrap().starts_with(r"\\?\"), "{full:?}");
    }
}

pub fn need_soon(bytes: &[u8]) {
    let range = WIN32_MEMORY_RANGE_ENTRY {
        VirtualAddress: bytes.as_ptr().cast_mut().cast(),
        NumberOfBytes: bytes.len(),
    };
    // SAFETY: there's one range, and it's only read.
    unsafe { PrefetchVirtualMemory(GetCurrentProcess(), 1, &range, 0) };
}
