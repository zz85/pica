//! Media Foundation, with which Windows reads and writes videos and music, and what makes
//! them heard. It's only loaded once it's needed, as some editions of Windows come without
//! it.

use crate::{
    media::Unknown,
    movie::Movie,
    music::{SAMPLES, Tape, named},
    sound::{Output, Resampler, Track, both_ears},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use pica_edit::elsewhere::{Colors, Surface};
use std::{
    ffi::c_void,
    fmt,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    ptr, slice,
    sync::LazyLock,
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11CreateDevice, ID3D11Multithread,
                ID3D11Texture2D,
            },
            Dxgi::IDXGIAdapter,
        },
        Media::{Audio::*, MediaFoundation::*},
        System::{
            Com::{
                CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                StructuredStorage::PROPVARIANT,
            },
            Variant::VT_UI8,
        },
    },
    core::{GUID, HRESULT, Interface, PCWSTR},
};

/// Parts of a second that times are counted in.
pub const PARTS: f64 = 10_000_000.0;
const PICTURES: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const SOUNDS: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
/// How much sound fits into what's waiting to be heard, in seconds.
const ROOM: f64 = 0.2;

type Made = *mut *mut c_void;

/// What's called by its name.
struct Functions {
    attributes: unsafe extern "system" fn(Made, u32) -> HRESULT,
    kind: unsafe extern "system" fn(Made) -> HRESULT,
    sample: unsafe extern "system" fn(Made) -> HRESULT,
    buffer: unsafe extern "system" fn(u32, Made) -> HRESULT,
    file: unsafe extern "system" fn(i32, i32, i32, PCWSTR, Made) -> HRESULT,
    manager: unsafe extern "system" fn(*mut u32, Made) -> HRESULT,
    reader: unsafe extern "system" fn(*mut c_void, *mut c_void, Made) -> HRESULT,
    writer: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, Made) -> HRESULT,
}

static FUNCTIONS: LazyLock<Result<Functions, String>> = LazyLock::new(|| {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
    let load = || -> Result<Functions> {
        // SAFETY: these are Windows' own, and the functions are those that are documented.
        unsafe {
            let open = |name| Library::load_with_flags(name, LOAD_LIBRARY_SEARCH_SYSTEM32);
            let (own, files) = (open("mfplat.dll")?, open("mfreadwrite.dll")?);
            let begin = own.get::<unsafe extern "system" fn(u32, u32) -> HRESULT>(b"MFStartup")?;
            begin(MF_VERSION, MFSTARTUP_FULL).ok()?;
            let functions = Functions {
                attributes: *own.get(b"MFCreateAttributes")?,
                kind: *own.get(b"MFCreateMediaType")?,
                sample: *own.get(b"MFCreateSample")?,
                buffer: *own.get(b"MFCreateMemoryBuffer")?,
                file: *own.get(b"MFCreateFile")?,
                manager: *own.get(b"MFCreateDXGIDeviceManager")?,
                reader: *files.get(b"MFCreateSourceReaderFromByteStream")?,
                writer: *files.get(b"MFCreateSinkWriterFromURL")?,
            };
            // They stay until the end.
            std::mem::forget((own, files));
            Ok(functions)
        }
    };
    load().map_err(|error| format!("{error:#}"))
});

/// Has to come first on every thread.
fn start() -> Result<&'static Functions> {
    thread_local! {
        // Where there's a window, it was set up in another way, which is fine, too.
        // SAFETY: it's for this thread, and stays as long as that.
        static SET_UP: HRESULT = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    }
    SET_UP.with(|_| ());
    let functions = FUNCTIONS.as_ref();
    functions.map_err(|_| anyhow!("this Windows comes without its Media Feature Pack"))
}

/// What Windows makes, or why it can't.
fn made<T: Interface>(make: impl FnOnce(Made) -> HRESULT) -> Result<T> {
    let mut made = ptr::null_mut();
    make(&mut made).ok().map_err(reason)?;
    ensure!(!made.is_null(), "Windows can't do that");
    // SAFETY: it's of that type, and ours.
    Ok(unsafe { T::from_raw(made) })
}

const NO_WORDS: &str = "Windows doesn't know its format";

/// Says it in words.
pub fn reason(error: windows::core::Error) -> anyhow::Error {
    let unknown = [
        MF_E_INVALIDMEDIATYPE,
        MF_E_TOPO_CODEC_NOT_FOUND,
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
        MF_E_UNSUPPORTED_FORMAT,
    ];
    if unknown.contains(&error.code()) {
        return Unknown(NO_WORDS.into()).into();
    }
    // It has no words for most of these.
    match error.message() {
        text if text.trim().is_empty() => anyhow!("Windows says {}", error.code()),
        text => anyhow!("{}", text.trim()),
    }
}

pub fn attributes() -> Result<IMFAttributes> {
    let functions = start()?;
    // SAFETY: it's made as documented. That goes for all of these.
    made(|made| unsafe { (functions.attributes)(made, 8) })
}

pub fn kind(of: &GUID, subtype: &GUID) -> Result<IMFMediaType> {
    let functions = start()?;
    let kind: IMFMediaType = made(|made| unsafe { (functions.kind)(made) })?;
    unsafe {
        kind.SetGUID(&MF_MT_MAJOR_TYPE, of)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
    }
    Ok(kind)
}

/// Memory that `fill` has written to.
pub fn buffer(size: usize, fill: impl FnOnce(&mut [u8])) -> Result<IMFMediaBuffer> {
    let functions = start()?;
    let length = u32::try_from(size)?;
    let buffer: IMFMediaBuffer = made(|made| unsafe { (functions.buffer)(length, made) })?;
    // SAFETY: there's that much room, and nobody else has it yet.
    unsafe {
        let mut start = ptr::null_mut();
        buffer.Lock(&mut start, None, None).map_err(reason)?;
        fill(slice::from_raw_parts_mut(start, size));
        buffer.Unlock().map_err(reason)?;
        buffer.SetCurrentLength(length).map_err(reason)?;
    }
    Ok(buffer)
}

/// Something that comes at a time and takes some, in seconds.
pub fn sample(buffer: &IMFMediaBuffer, at: f64, takes: f64) -> Result<IMFSample> {
    let functions = start()?;
    let sample: IMFSample = made(|made| unsafe { (functions.sample)(made) })?;
    let parts = |seconds: f64| (seconds * PARTS).round() as i64;
    unsafe {
        sample.AddBuffer(buffer).map_err(reason)?;
        sample.SetSampleTime(parts(at)).map_err(reason)?;
        // So that the next one begins exactly where it ends.
        let length = parts(at + takes) - parts(at);
        sample.SetSampleDuration(length).map_err(reason)?;
    }
    Ok(sample)
}

fn file(path: &Path, access: MF_FILE_ACCESSMODE, mode: MF_FILE_OPENMODE) -> Result<IMFByteStream> {
    let functions = start()?;
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let name = PCWSTR(name.as_ptr());
    made(|made| unsafe { (functions.file)(access.0, mode.0, MF_FILEFLAGS_NONE.0, name, made) })
}

/// A file that wasn't there before, and what writes a video into it.
pub fn writer(path: &Path, attributes: &IMFAttributes) -> Result<(IMFByteStream, IMFSinkWriter)> {
    let functions = start()?;
    let file = file(path, MF_ACCESSMODE_READWRITE, MF_OPENMODE_FAIL_IF_EXIST)?;
    let writer = made(|made| unsafe {
        let (file, attributes) = (file.as_raw(), attributes.as_raw());
        (functions.writer)(PCWSTR::null(), file, attributes, made)
    });
    Ok((file, writer?))
}

/// What a graphics card needs to help with that, if there's one.
struct Device(IMFDXGIDeviceManager);

// SAFETY: it's made to be shared by threads.
unsafe impl Send for Device {}
unsafe impl Sync for Device {}

static DEVICE: LazyLock<Option<Device>> = LazyLock::new(|| {
    let open = || -> Result<Device> {
        let functions = start()?;
        // SAFETY: as documented.
        unsafe {
            let mut device = None;
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
            let device = device.context("no device")?;
            let together: ID3D11Multithread = device.GetImmediateContext()?.cast()?;
            let _ = together.SetMultithreadProtected(true);
            let mut token = 0;
            let manager: IMFDXGIDeviceManager = made(|made| (functions.manager)(&mut token, made))?;
            manager.ResetDevice(&device, token)?;
            Ok(Device(manager))
        }
    };
    open().ok()
});

/// Who helps with reading the pictures of a video.
#[derive(Clone, Copy, PartialEq)]
enum Help {
    /// The graphics card, which is fast and saves power.
    Card,
    None,
    /// Something that makes what's needed from what comes out, for old formats.
    Converter,
}

fn reader(path: &Path, help: Help) -> Result<IMFSourceReader> {
    let functions = start()?;
    let wishes = attributes()?;
    unsafe {
        wishes.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        match help {
            Help::Card => {
                let device = DEVICE.as_ref().context("there's no graphics card")?;
                wishes.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &device.0)?;
            }
            Help::None => {}
            Help::Converter => {
                wishes.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            }
        }
    }
    let file = file(path, MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST)?;
    made(|made| unsafe { (functions.reader)(file.as_raw(), wishes.as_raw(), made) })
}

/// Only reads one kind of what's in a file. Returns what that is.
fn select(reader: &IMFSourceReader, stream: u32) -> Result<IMFMediaType> {
    unsafe {
        let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        reader.SetStreamSelection(all, false).map_err(reason)?;
        let selected = reader.SetStreamSelection(stream, true);
        let kind = selected.and_then(|_| reader.GetNativeMediaType(stream, 0));
        kind.map_err(|_| Nothing(stream).into())
    }
}

/// None of that is in a file, for all that Windows knows.
#[derive(Debug)]
struct Nothing(u32);

impl fmt::Display for Nothing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self.0 {
            PICTURES => "there are no pictures in it",
            _ => "there's no sound in it",
        })
    }
}

impl std::error::Error for Nothing {}

/// What comes next, and when, in seconds. `changed` is called when it's in another form from
/// now on.
fn next(
    reader: &IMFSourceReader,
    stream: u32,
    mut changed: impl FnMut(IMFMediaType) -> Result<()>,
) -> Result<Option<(f64, IMFSample)>> {
    loop {
        let (mut from, mut flags, mut time, mut sample) = (0, 0, 0, None);
        // SAFETY: there's room for all of them.
        unsafe {
            let (from, flags) = (Some(&raw mut from), Some(&raw mut flags));
            let (time, sample) = (Some(&raw mut time), Some(&raw mut sample));
            let read = reader.ReadSample(stream, 0, from, flags, time, sample);
            read.map_err(reason)?;
        }
        let said = |flag: MF_SOURCE_READER_FLAG| flags & flag.0 as u32 != 0;
        ensure!(!said(MF_SOURCE_READERF_ERROR), "it's damaged");
        if said(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED) {
            changed(unsafe { reader.GetCurrentMediaType(stream) }.map_err(reason)?)?;
        }
        if let Some(sample) = sample {
            return Ok(Some((time as f64 / PARTS, sample)));
        }
        if said(MF_SOURCE_READERF_ENDOFSTREAM) {
            return Ok(None);
        }
    }
}

fn go_to(reader: &IMFSourceReader, to: f64) -> Result<()> {
    let to = PROPVARIANT::from((to.max(0.0) * PARTS) as i64);
    // SAFETY: that's how it's documented.
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &to) }.map_err(reason)
}

/// Two numbers in one.
fn pair(kind: &IMFMediaType, name: &GUID) -> Option<(u32, u32)> {
    let both = unsafe { kind.GetUINT64(name) }.ok()?;
    Some(((both >> 32) as u32, both as u32))
}

pub fn set_pair(kind: &IMFMediaType, name: &GUID, both: (u32, u32)) -> Result<()> {
    let both = (both.0 as u64) << 32 | both.1 as u64;
    unsafe { kind.SetUINT64(name, both) }.map_err(reason)
}

fn number(kind: &IMFMediaType, name: &GUID) -> Option<u32> {
    unsafe { kind.GetUINT32(name) }.ok()
}

/// What the pictures of a video are like once they're decoded.
struct Format {
    stored: (u32, u32),
    /// Left, top, width and height.
    seen: [u32; 4],
    row: Option<usize>,
    deep: bool,
    colors: Colors,
    /// How wide each of its pixels is, for one that's as high.
    wide: f64,
}

impl Format {
    fn new(kind: &IMFMediaType, says: Option<Colors>) -> Result<Self> {
        let stored = pair(kind, &MF_MT_FRAME_SIZE).context("its pictures have no size")?;
        let (width, height) = stored;
        ensure!(width > 0 && height > 0, "its pictures have no size");
        let seen = [MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_GEOMETRIC_APERTURE];
        let seen = seen.iter().find_map(|name| {
            let mut area = [0; 16];
            // SAFETY: there's room for it.
            unsafe { kind.GetBlob(name, &mut area, None) }.ok()?;
            let offset = |at: usize| i16::from_le_bytes([area[at], area[at + 1]]);
            let side = |at: usize| u32::from_le_bytes(area[at..at + 4].try_into().unwrap());
            let (left, top) = (offset(2).try_into().ok()?, offset(6).try_into().ok()?);
            let seen: [u32; 4] = [left, top, side(8), side(12)];
            let inside = |from: u32, much: u32, all| {
                much > 0 && from.checked_add(much).is_some_and(|end| end <= all)
            };
            (inside(seen[0], seen[2], width) && inside(seen[1], seen[3], height)).then_some(seen)
        });
        let deep = unsafe { kind.GetGUID(&MF_MT_SUBTYPE) }.map_err(reason)? == MFVideoFormat_P010;
        let row = number(kind, &MF_MT_DEFAULT_STRIDE);
        let wide = pair(kind, &MF_MT_PIXEL_ASPECT_RATIO).filter(|wide| wide.0 > 0 && wide.1 > 0);
        Ok(Self {
            stored,
            seen: seen.unwrap_or([0, 0, width, height]),
            row: row.and_then(|row| usize::try_from(row as i32).ok()),
            deep,
            colors: says.unwrap_or_else(|| Self::colors(kind, height)),
            wide: wide.map_or(1.0, |wide| wide.0 as f64 / wide.1 as f64),
        })
    }

    /// For files that don't say it: what's in the pictures themselves, or what's usual.
    #[allow(non_upper_case_globals, reason = "that's what Windows calls them")]
    fn colors(kind: &IMFMediaType, height: u32) -> Colors {
        let number = |name| number(kind, name).map(|number| number as i32);
        let usual = Colors::default();
        let primaries = number(&MF_MT_VIDEO_PRIMARIES).map(MFVideoPrimaries);
        let curve = number(&MF_MT_TRANSFER_FUNCTION).map(MFVideoTransferFunction);
        let matrix = number(&MF_MT_YUV_MATRIX).map(MFVideoTransferMatrix);
        let range = number(&MF_MT_VIDEO_NOMINAL_RANGE).map(MFNominalRange);
        Colors {
            primaries: match primaries {
                Some(MFVideoPrimaries_BT2020) => 9,
                Some(MFVideoPrimaries_DCI_P3) => 12,
                _ => usual.primaries,
            },
            curve: match curve {
                Some(MFVideoTransFunc_sRGB) => 13,
                Some(MFVideoTransFunc_2084) => 16,
                Some(MFVideoTransFunc_HLG) => 18,
                _ => usual.curve,
            },
            matrix: match matrix {
                Some(MFVideoTransferMatrix_BT709) => 1,
                Some(MFVideoTransferMatrix_BT601) => 6,
                Some(MFVideoTransferMatrix_BT2020_10 | MFVideoTransferMatrix_BT2020_12) => 9,
                // Small ones are from before the others.
                _ if height <= 576 => 6,
                _ => usual.matrix,
            },
            full: range == Some(MFNominalRange_0_255),
        }
    }

    /// Copies a picture to where the graphics card that draws gets it from.
    fn surface(&self, picture: &IMFSample, turns: u8) -> Result<Surface> {
        // SAFETY: it's only read, and only while it's locked.
        unsafe {
            let buffer = match picture.GetBufferCount().map_err(reason)? {
                1 => picture.GetBufferByIndex(0),
                _ => picture.ConvertToContiguousBuffer(),
            };
            let buffer = buffer.map_err(reason)?;
            let (mut start, mut length) = (ptr::null_mut(), 0);
            if let Ok(flat) = buffer.cast::<IMF2DBuffer2>() {
                let (mut first, mut row) = (ptr::null_mut(), 0);
                flat.Lock2DSize(
                    MF2DBuffer_LockFlags_Read,
                    &mut first,
                    &mut row,
                    &mut start,
                    &mut length,
                )
                .map_err(reason)?;
                let all = slice::from_raw_parts(start, length as usize);
                let row = usize::try_from(row).unwrap_or(0);
                let copied = self.copy(all, row, lines_of(&buffer), turns);
                let _ = flat.Unlock2D();
                return copied;
            }
            buffer
                .Lock(&mut start, None, Some(&mut length))
                .map_err(reason)?;
            let all = slice::from_raw_parts(start, length as usize);
            let row = self.row.unwrap_or(self.least());
            let copied = self.copy(all, row, None, turns);
            let _ = buffer.Unlock();
            copied
        }
    }

    /// How many bytes one line needs.
    fn least(&self) -> usize {
        self.stored.0.next_multiple_of(2) as usize * if self.deep { 2 } else { 1 }
    }

    /// `lines` is how many of them there are in the first plane, if that's known.
    fn copy(&self, all: &[u8], row: usize, lines: Option<usize>, turns: u8) -> Result<Surface> {
        let (needed, height) = (self.least(), self.stored.1 as usize);
        ensure!(row >= needed, "its pictures are stored in some other way");
        let colors = lines.unwrap_or((all.len() / row * 2 / 3).max(height));
        let half = height.div_ceil(2);
        let mut bytes = Vec::with_capacity(needed * (height + half));
        for line in (0..height).chain(colors..colors + half) {
            let line = all.get(line * row..line * row + needed);
            bytes.extend_from_slice(line.context("a picture is too short")?);
        }
        Ok(Surface {
            bytes,
            row: needed,
            stored: self.stored,
            seen: self.seen,
            deep: self.deep,
            turns,
            colors: self.colors,
        })
    }
}

/// How many lines there are for a picture on the graphics card, which can be more than it
/// needs.
fn lines_of(buffer: &IMFMediaBuffer) -> Option<usize> {
    let buffer: IMFDXGIBuffer = buffer.cast().ok()?;
    let mut texture = ptr::null_mut();
    // SAFETY: what comes back is of that type, and ours.
    unsafe {
        buffer
            .GetResource(&ID3D11Texture2D::IID, &mut texture)
            .ok()?;
        let texture = (!texture.is_null()).then(|| ID3D11Texture2D::from_raw(texture))?;
        let mut about = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut about);
        Some(about.Height as usize)
    }
}

/// The pictures of a video, one after the other.
pub struct Film {
    path: PathBuf,
    reader: IMFSourceReader,
    help: Help,
    format: Format,
    /// What the file says about them.
    colors: Option<Colors>,
    deep: bool,
    turns: u8,
    size: (u32, u32),
    seconds: Option<f64>,
    has_sound: bool,
    /// Where it was asked to go, and the last picture since.
    from: f64,
    last: Option<f64>,
}

/// One that isn't in memory yet.
pub type Picture = IMFSample;

// SAFETY: Windows' readers can be used on any thread that's set up for it, one at a time.
unsafe impl Send for Film {}

impl Film {
    pub fn open(path: &Path, movie: &Movie) -> Result<Self> {
        start()?;
        let mut wrong = None;
        for help in [Help::Card, Help::None, Help::Converter] {
            match Self::with(path, movie, help) {
                Ok(film) => return Ok(film),
                Err(error) => wrong = wrong.filter(|_| help != Help::None).or(Some(error)),
            }
        }
        Err(wrong.expect("it was tried"))
    }

    fn with(path: &Path, movie: &Movie, help: Help) -> Result<Self> {
        let read = Self::read(path, movie.colors, movie.deep, help);
        // Windows leaves out pictures that it knows nothing about.
        let (reader, format) = read.map_err(|error| match movie.size {
            Some(_) if error.is::<Nothing>() => Unknown(NO_WORDS.into()).into(),
            _ => error,
        })?;
        let [_, _, width, height] = format.seen;
        let width = (width as f64 * format.wide).round() as u32;
        let source = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
        // SAFETY: only reads what's known about it.
        let (length, has_sound) = unsafe {
            let length = reader
                .GetPresentationAttribute(source, &MF_PD_DURATION)
                .ok();
            let length = length.and_then(|length| {
                let length = &length.Anonymous.Anonymous;
                (length.vt == VT_UI8).then(|| length.Anonymous.uhVal)
            });
            (length, reader.GetNativeMediaType(SOUNDS, 0).is_ok())
        };
        Ok(Self {
            path: path.to_owned(),
            reader,
            help,
            format,
            colors: movie.colors,
            deep: movie.deep,
            turns: movie.turns,
            size: match movie.turns % 2 {
                0 => (width, height),
                _ => (height, width),
            },
            seconds: length.map(|length| length as f64 / PARTS),
            has_sound,
            from: 0.0,
            last: None,
        })
    }

    fn read(
        path: &Path,
        colors: Option<Colors>,
        deep: bool,
        help: Help,
    ) -> Result<(IMFSourceReader, Format)> {
        let reader = reader(path, help)?;
        let native = select(&reader, PICTURES)?;
        let mut kinds = [MFVideoFormat_NV12, MFVideoFormat_P010];
        if deep {
            kinds.reverse();
        }
        let fits = |subtype: &GUID| -> Result<()> {
            let kind = kind(&MFMediaType_Video, subtype)?;
            // SAFETY: as documented.
            unsafe { reader.SetCurrentMediaType(PICTURES, None, &kind) }.map_err(reason)
        };
        if !kinds.iter().any(|kind| fits(kind).is_ok()) {
            let compressed = unsafe { native.GetGUID(&MF_MT_SUBTYPE) }.unwrap_or_default();
            bail!(Unknown(missing(compressed)));
        }
        // SAFETY: as above.
        let kind = unsafe { reader.GetCurrentMediaType(PICTURES) }.map_err(reason)?;
        let format = Format::new(&kind, colors)?;
        Ok((reader, format))
    }

    /// How large it is to be shown.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn seconds(&self) -> Option<f64> {
        self.seconds
    }

    pub fn has_sound(&self) -> bool {
        self.has_sound
    }

    fn next(&mut self) -> Result<Option<(f64, Picture)>> {
        let (format, colors) = (&mut self.format, self.colors);
        next(&self.reader, PICTURES, |kind| {
            *format = Format::new(&kind, colors)?;
            Ok(())
        })
    }

    /// Goes on without the graphics card, which can't do it, or is gone. That's from the
    /// picture at this time on.
    fn without_card(&mut self, at: f64) -> Result<()> {
        (self.reader, self.format) = Self::read(&self.path, self.colors, self.deep, Help::None)?;
        self.help = Help::None;
        match at > 0.0 {
            true => go_to(&self.reader, at),
            false => Ok(()),
        }
    }

    /// The next picture, and when it comes.
    pub fn picture(&mut self) -> Result<Option<(f64, Picture)>> {
        start()?;
        let mut read = self.next();
        if read.is_err() && self.help == Help::Card {
            let last = self.last;
            self.without_card(last.unwrap_or(self.from))?;
            read = self.next();
            while let (Some(last), Ok(Some((at, _)))) = (last, &read)
                && *at <= last
            {
                read = self.next();
            }
        }
        let read = read?;
        self.last = read.as_ref().map(|read| read.0).or(self.last);
        Ok(read)
    }

    /// Brings one into memory. That takes a few milliseconds if it's large.
    pub fn surface(&mut self, picture: Picture) -> Result<Surface> {
        start()?;
        let surface = self.format.surface(&picture, self.turns);
        if surface.is_ok() || self.help != Help::Card {
            return surface;
        }
        let at = unsafe { picture.GetSampleTime() }.map_err(reason)? as f64 / PARTS;
        self.without_card(at)?;
        loop {
            let (now, picture) = self.next()?.context("it's shorter than it was")?;
            if now >= at {
                return self.format.surface(&picture, self.turns);
            }
        }
    }

    /// Goes to the last picture before a moment that's complete by itself.
    pub fn seek(&mut self, to: f64) -> Result<()> {
        start()?;
        (self.from, self.last) = (to, None);
        go_to(&self.reader, to)
    }
}

/// What to do about a format that Windows doesn't know.
fn missing(compressed: GUID) -> String {
    let name = match &compressed
        .data1
        .to_le_bytes()
        .map(|c| c.to_ascii_lowercase())
    {
        b"hevc" | b"hevs" | b"hvc1" | b"hev1" => "HEVC Video Extensions",
        b"av01" => "AV1 Video Extension",
        b"vp90" | b"vp80" => "VP9 Video Extensions",
        _ => return NO_WORDS.into(),
    };
    format!("Windows needs the “{name}” from the Microsoft Store for that")
}

/// A song that's being read.
pub struct Song {
    reader: IMFSourceReader,
    channels: usize,
    /// Or else two bytes for each sample.
    floats: bool,
    resampler: Resampler,
    ended: bool,
}

impl Song {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(path).map_err(|error| named(path, error))
    }

    fn new(path: &Path) -> Result<Self> {
        let reader = reader(path, Help::None)?;
        select(&reader, SOUNDS)?;
        let fits = |subtype: &GUID| -> Result<()> {
            let kind = kind(&MFMediaType_Audio, subtype)?;
            // SAFETY: as documented.
            unsafe {
                if *subtype == MFAudioFormat_PCM {
                    kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                }
                reader
                    .SetCurrentMediaType(SOUNDS, None, &kind)
                    .map_err(reason)
            }
        };
        fits(&MFAudioFormat_Float).or_else(|_| fits(&MFAudioFormat_PCM))?;
        // SAFETY: as above.
        let kind = unsafe { reader.GetCurrentMediaType(SOUNDS) }.map_err(reason)?;
        let (channels, floats, resampler) = Self::format(&kind)?;
        Ok(Self {
            reader,
            channels,
            floats,
            resampler,
            ended: false,
        })
    }

    fn format(kind: &IMFMediaType) -> Result<(usize, bool, Resampler)> {
        let floats =
            unsafe { kind.GetGUID(&MF_MT_SUBTYPE) }.map_err(reason)? == MFAudioFormat_Float;
        let bits = number(kind, &MF_MT_AUDIO_BITS_PER_SAMPLE);
        let fits = bits == Some(if floats { 32 } else { 16 });
        let channels = number(kind, &MF_MT_AUDIO_NUM_CHANNELS).filter(|&all| all > 0);
        let rate = number(kind, &MF_MT_AUDIO_SAMPLES_PER_SECOND).filter(|&rate| rate > 0);
        let (channels, rate) = channels.zip(rate).filter(|_| fits).context("it's odd")?;
        Ok((channels as usize, floats, Resampler::new(rate)))
    }

    /// Adds some samples. Returns when the first of them comes, in seconds, or nothing if
    /// there were none left.
    pub fn read(&mut self, samples: &mut Vec<f32>) -> Result<Option<f64>> {
        start()?;
        if self.ended {
            return Ok(None);
        }
        let (mut changed, before) = (None, samples.len());
        let read = next(&self.reader, SOUNDS, |kind| {
            changed = Some(Self::format(&kind)?);
            Ok(())
        })?;
        if let Some(format) = changed {
            (self.channels, self.floats, self.resampler) = format;
        }
        let Some((at, sound)) = read else {
            self.ended = true;
            self.resampler.end(samples);
            return Ok((samples.len() > before).then_some(0.0));
        };
        // SAFETY: it's only read while it's locked.
        let own: Vec<f32> = unsafe {
            let buffer = sound.ConvertToContiguousBuffer().map_err(reason)?;
            let (mut start, mut length) = (ptr::null_mut(), 0);
            buffer
                .Lock(&mut start, None, Some(&mut length))
                .map_err(reason)?;
            let bytes = slice::from_raw_parts(start, length as usize);
            let own = match self.floats {
                true => {
                    let all = bytes.as_chunks().0.iter();
                    all.map(|&four| f32::from_le_bytes(four)).collect()
                }
                false => {
                    let all = bytes.as_chunks().0.iter();
                    all.map(|&two| i16::from_le_bytes(two) as f32 / 32_768.0)
                        .collect()
                }
            };
            let _ = buffer.Unlock();
            own
        };
        self.resampler
            .push(&both_ears(&own, self.channels), samples);
        Ok(Some(at))
    }

    fn seek(&mut self, to: f64) -> Result<()> {
        start()?;
        // SAFETY: as above.
        let kind = unsafe { self.reader.GetCurrentMediaType(SOUNDS) }.map_err(reason)?;
        (_, _, self.resampler) = Self::format(&kind)?;
        self.ended = false;
        go_to(&self.reader, to)
    }
}

/// What's heard in a video or a song, from any moment on.
pub struct Sound(Tape);

impl Sound {
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(Tape::new(Song::open(path)?)))
    }
}

impl Track for Sound {
    fn read(&mut self, into: &mut [f32]) -> Result<usize> {
        self.0.read(into)
    }

    fn seek(&mut self, to: f64) -> Result<()> {
        self.0.song.seek(to)?;
        self.0.begins_at(to);
        Ok(())
    }
}

/// Where sound goes: to what the user has chosen in Windows.
pub struct Speakers {
    client: IAudioClient,
    writer: IAudioRenderClient,
}

pub fn speakers() -> Result<Speakers> {
    start()?;
    let size = 2 * size_of::<f32>() as u16;
    let format = WAVEFORMATEX {
        // Numbers with a point.
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: SAMPLES,
        nAvgBytesPerSec: SAMPLES * size as u32,
        nBlockAlign: size,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    // SAFETY: as documented, with a format that Windows turns into that of the speakers.
    let open = || unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            (ROOM * PARTS) as i64,
            0,
            &format,
            None,
        )?;
        let writer = client.GetService()?;
        windows::core::Result::Ok(Speakers { client, writer })
    };
    open().map_err(reason)
}

impl Output for Speakers {
    fn left(&mut self) -> Result<usize> {
        // SAFETY: only one thread has it. The same goes for all of these.
        let left = unsafe { self.client.GetCurrentPadding() }.map_err(reason)?;
        Ok(left as usize)
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        let count = samples.len() as u32 / 2;
        if count == 0 {
            return Ok(());
        }
        unsafe {
            let to = self.writer.GetBuffer(count).map_err(reason)?;
            ptr::copy_nonoverlapping(samples.as_ptr(), to.cast(), 2 * count as usize);
            self.writer.ReleaseBuffer(count, 0).map_err(reason)
        }
    }

    fn go(&mut self, on: bool) -> Result<()> {
        unsafe {
            match on {
                true => self.client.Start(),
                false => self.client.Stop(),
            }
        }
        .map_err(reason)
    }

    fn forget(&mut self) -> Result<()> {
        unsafe { self.client.Reset() }.map_err(reason)
    }
}
