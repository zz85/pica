//! Windows, through its own functions.

use super::Priority;
use crate::volumes::{NAMELESS, Volume};
use anyhow::{Result, anyhow, bail, ensure};
use std::{
    ffi::OsString,
    fs::{self, File, Metadata},
    io::{self, Error, ErrorKind},
    os::windows::{
        ffi::{OsStrExt as _, OsStringExt as _},
        fs::{FileExt as _, MetadataExt as _},
        io::AsRawHandle as _,
    },
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::{Arc, OnceLock},
};
use windows::{
    Win32::{
        Foundation::E_ABORT,
        System::Com::{
            CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
            CoInitializeEx, CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOF_NO_UI, FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
            IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
            SHCreateItemFromParsingName, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
        },
    },
    core::{HRESULT, HSTRING, PCWSTR, Ref, Result as Answer, implement},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CopyFileW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM,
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
        SystemInformation::GetSystemDirectoryW,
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

/// A program that comes with Windows. Looked for by its name alone, it could be another one.
pub fn tool(name: &str) -> PathBuf {
    let mut folder = [0; 261];
    // SAFETY: it has the size that's given.
    let length = unsafe { GetSystemDirectoryW(folder.as_mut_ptr(), folder.len() as u32) };
    let folder = folder.get(..length as usize).unwrap_or_default();
    PathBuf::from(OsString::from_wide(folder)).join(name)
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

pub const TRASH: &str = "Recycle Bin";
pub const TO_TRASH: &str = "Move to Recycle Bin";

/// Windows deletes what its Recycle Bin has no room for, or what's on a drive without one.
/// It's asked not to, but the file also has a second name until it's surely in there.
pub fn to_trash(path: &Path) -> Result<PathBuf> {
    with_spare(path, spare(path)?, recycle)
}

fn with_spare(
    path: &Path,
    spare: PathBuf,
    recycle: impl FnOnce(&Path) -> Result<PathBuf>,
) -> Result<PathBuf> {
    let same = |one: &Path| {
        let of = |path: &Path| {
            let info = path.symlink_metadata().ok()?;
            Some((info.is_file(), info.len(), info.last_write_time()))
        };
        of(one).is_some() && of(one) == of(&spare)
    };
    let moved = recycle(path);
    let is_there = moved.as_ref().is_ok_and(|now| same(now));
    if !is_there && !same(path) {
        rename_new(&spare, path)?;
        bail!("its drive has no Recycle Bin, or not enough room in it");
    }
    let _ = fs::remove_file(&spare);
    ensure!(is_there || moved.is_err(), "it's still in its folder");
    moved
}

/// Another name for a file, in the same folder, that isn't one of a photo. Drives of
/// cameras have no such thing, so there it's a copy.
fn spare(path: &Path) -> Result<PathBuf> {
    for number in 1..100 {
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(format!(".pica-{number}"));
        let other = path.with_file_name(name);
        let made = fs::hard_link(path, &other).or_else(|error| match error.kind() {
            ErrorKind::AlreadyExists => Err(error),
            _ => copy_new(path, &other),
        });
        match made {
            // What's left from another time may be all there is of a photo.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            made => return Ok(made.map(|()| other)?),
        }
    }
    bail!("there are too many files of Pica next to it")
}

/// Copies a file with its times, but never onto another one.
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let (source, target) = (text(from), text(to));
    // SAFETY: both end in a zero.
    match unsafe { CopyFileW(source.as_ptr(), target.as_ptr(), 1) } {
        0 => Err(Error::last_os_error()),
        _ => Ok(()),
    }
}

/// Moves a file the way File Explorer does, and says where it is then.
fn recycle(path: &Path) -> Result<PathBuf> {
    let path = HSTRING::from(path);
    // Only threads that say that they're of a certain kind may do this.
    let work = move || {
        // SAFETY: what's made in between is gone before it ends.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
            let moved = recycle_here(&path);
            CoUninitialize();
            moved
        }
    };
    let worker = std::thread::Builder::new().name("recycle bin".into());
    let moved = worker.spawn(work)?.join();
    moved.map_err(|_| anyhow!("Windows couldn't move it"))?
}

fn recycle_here(path: &HSTRING) -> Result<PathBuf> {
    let now = Arc::new(OnceLock::new());
    let witness: IFileOperationProgressSink = Witness { now: now.clone() }.into();
    // SAFETY: the thread is of the right kind, and everything lives until the end.
    let done = unsafe {
        let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        operation.SetOperationFlags(FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_EARLYFAILURE)?;
        let item: IShellItem = SHCreateItemFromParsingName(path, None)?;
        operation.DeleteItem(&item, &witness)?;
        operation.PerformOperations()
    };
    match now.get() {
        Some(Some(now)) => Ok(PathBuf::from(now)),
        Some(None) => bail!("its drive has no Recycle Bin"),
        None => {
            done?;
            bail!("Windows didn't say where it is now")
        }
    }
}

/// Is told what Windows does, and may object.
#[implement(IFileOperationProgressSink)]
struct Witness {
    /// Where the file is, or nothing if it may not go.
    now: Arc<OnceLock<Option<OsString>>>,
}

impl IFileOperationProgressSink_Impl for Witness_Impl {
    fn PreDeleteItem(&self, flags: u32, _: Ref<IShellItem>) -> Answer<()> {
        // Otherwise it would be deleted.
        match flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 {
            0 => {
                let _ = self.now.set(None);
                Err(E_ABORT.into())
            }
            _ => Ok(()),
        }
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: HRESULT,
        made: Ref<IShellItem>,
    ) -> Answer<()> {
        if let Some(made) = made.as_ref() {
            // SAFETY: the text is copied before it's given back.
            unsafe {
                let name = made.GetDisplayName(SIGDN_FILESYSPATH)?;
                let _ = self.now.set(Some(OsString::from_wide(name.as_wide())));
                CoTaskMemFree(Some(name.as_ptr().cast()));
            }
        }
        Ok(())
    }

    // None of these happen, or matter.
    fn StartOperations(&self) -> Answer<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> Answer<()> {
        Ok(())
    }
    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Answer<()> {
        Ok(())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Answer<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Answer<()> {
        Ok(())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Answer<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> Answer<()> {
        Ok(())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Answer<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> Answer<()> {
        Ok(())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> Answer<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> Answer<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> Answer<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Answer<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Answer<()> {
        Ok(())
    }
}

/// Next to `$RABC.jpg` is `$IABC.jpg`, which says where it was. It would be about nothing
/// now.
pub fn left_trash(was: &Path) {
    let name = was.file_name().and_then(|name| name.to_str());
    if let Some(rest) = name.and_then(|name| name.strip_prefix("$R")) {
        let _ = fs::remove_file(was.with_file_name(format!("$I{rest}")));
    }
}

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

pub fn need_soon(bytes: &[u8]) {
    let range = WIN32_MEMORY_RANGE_ENTRY {
        VirtualAddress: bytes.as_ptr().cast_mut().cast(),
        NumberOfBytes: bytes.len(),
    };
    // SAFETY: there's one range, and it's only read.
    unsafe { PrefetchVirtualMemory(GetCurrentProcess(), 1, &range, 0) };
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
    fn names(folder: &Path) -> Vec<String> {
        let all = fs::read_dir(folder).unwrap();
        let mut all: Vec<_> = all
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        all.sort();
        all
    }

    #[test]
    fn a_file_goes_to_the_recycle_bin_and_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = resolve(folder.path()).unwrap().join("Sea & sky.jpg");
        fs::write(&path, "sea").unwrap();
        let before = number(&File::open(&path).unwrap()).unwrap();
        let now = to_trash(&path).unwrap();
        assert!(names(folder.path()).is_empty());
        let (name, bin) = (now.file_name().unwrap(), now.parent().unwrap());
        assert!(now.to_str().unwrap().contains("$Recycle.Bin"), "{now:?}");
        assert_eq!(fs::read(&now).unwrap(), b"sea");
        assert_eq!(number(&File::open(&now).unwrap()).unwrap(), before);
        let note = bin.join(name.to_str().unwrap().replacen("$R", "$I", 1));
        assert!(note.exists(), "{:?}", names(bin));

        rename_new(&now, &path).unwrap();
        left_trash(&now);
        assert!(!note.exists());
        assert_eq!(fs::read(&path).unwrap(), b"sea");
        assert!(to_trash(&folder.path().join("nothing.jpg")).is_err());
        assert_eq!(names(folder.path()), ["Sea & sky.jpg"]);
    }

    #[test]
    fn what_windows_deletes_is_still_there() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.jpg");
        fs::write(&path, "one").unwrap();
        let of = |path: &Path| path.metadata().unwrap().last_write_time();
        let time = of(&path);
        // What's left from another time stays as it is.
        fs::write(folder.path().join("a.jpg.pica-1"), "old").unwrap();
        let linked = || spare(&path).unwrap();
        let copied = || {
            let other = folder.path().join("copy");
            copy_new(&path, &other).unwrap();
            other
        };
        let ways: [&dyn Fn() -> PathBuf; 2] = [&linked, &copied];
        let delete = |path: &Path| -> Result<PathBuf> {
            fs::remove_file(path)?;
            Ok(folder.path().join("nowhere"))
        };
        for spare in ways {
            assert!(with_spare(&path, spare(), delete).is_err());
            assert_eq!((fs::read(&path).unwrap(), of(&path)), (b"one".into(), time));
            assert_eq!(names(folder.path()), ["a.jpg", "a.jpg.pica-1"]);
        }
        // It may also do nothing at all.
        for spare in ways {
            assert!(with_spare(&path, spare(), |_| bail!("no")).is_err());
            assert_eq!(names(folder.path()), ["a.jpg", "a.jpg.pica-1"]);
        }
        assert!(copy_new(&path, &folder.path().join("a.jpg.pica-1")).is_err());
        assert_eq!(
            fs::read(folder.path().join("a.jpg.pica-1")).unwrap(),
            b"old"
        );
    }
}
