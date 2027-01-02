//! GStreamer, with which Linux reads and writes videos and music, and has them heard. Most
//! desktops come with it, so it's only looked for once it's needed:
//! https://gstreamer.freedesktop.org/documentation/gstreamer
//!
//! What it does is written as a line of elements, each of which hands on to the next.

use crate::{
    frames::Format,
    media::Unknown,
    movie::Movie,
    music::{SAMPLES, Tape, named},
    sound::{Output, Resampler, Track, both_ears},
};
use anyhow::{Context, Result, anyhow, ensure};
use libloading::Library;
use pica_edit::elsewhere::{Colors, Surface};
use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    fmt,
    os::unix::ffi::OsStrExt as _,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    slice,
    sync::LazyLock,
    time::{Duration, Instant},
};

type Object = *mut c_void;
/// A yes or no.
type Flag = c_int;

/// Parts of a second that times are counted in, and what stands for no time.
const PARTS: f64 = 1e9;
const NEVER: u64 = u64::MAX;
const TIME: c_int = 3;
/// How long to wait before looking whether something went wrong.
const PATIENCE: u64 = 10_000_000;
/// If nothing comes for this long, nothing will.
const LONGEST: Duration = Duration::from_secs(30);

/// What an element is asked to be.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Gone = 1,
    Paused = 3,
    Playing = 4,
}

#[repr(C)]
struct Trouble {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

/// What everything that's handed around begins with.
#[repr(C)]
struct Head {
    _kind: usize,
    _numbers: [c_uint; 3],
    _functions: [*const c_void; 3],
    _own: (c_uint, *const c_void),
}

/// Some pictures or samples, and when they come.
#[repr(C)]
struct Buffer {
    _head: Head,
    _pool: Object,
    at: u64,
    _stored: u64,
    takes: u64,
}

#[repr(C)]
struct Message {
    _head: Head,
    kind: c_int,
}

/// Which times count, and where they are in all of it.
#[repr(C)]
struct Segment {
    _flags: c_int,
    _rates: [f64; 2],
    _format: c_int,
    _before: [u64; 2],
    start: u64,
    stop: u64,
    time: u64,
}

#[repr(C)]
struct Map {
    _memory: Object,
    _flags: c_int,
    data: *const u8,
    size: usize,
    _most: usize,
    _own: [Object; 8],
}

macro_rules! calls {
    ($(fn $name:ident($($part:ty),*) $(-> $result:ty)?;)*) => {
        /// What's needed of it, by the names it has there.
        struct Calls {
            $($name: unsafe extern "C" fn($($part),*) $(-> $result)?,)*
            set: unsafe extern "C" fn(Object, *const c_char, ...),
        }

        impl Calls {
            /// # Safety
            ///
            /// It has to be GStreamer, whose functions these are.
            unsafe fn find(library: &Library) -> Result<Self, libloading::Error> {
                // SAFETY: they're as declared there.
                unsafe {
                    Ok(Self {
                        $($name: *library.get(concat!(stringify!($name), "\0").as_bytes())?,)*
                        set: *library.get(b"g_object_set\0")?,
                    })
                }
            }
        }
    };
}

calls! {
    fn g_error_free(*mut Trouble);
    fn g_free(*mut c_void);
    fn g_quark_to_string(u32) -> *const c_char;
    fn gst_app_sink_is_eos(Object) -> Flag;
    fn gst_app_sink_try_pull_sample(Object, u64) -> Object;
    fn gst_app_src_end_of_stream(Object) -> c_int;
    fn gst_app_src_get_current_level_bytes(Object) -> u64;
    fn gst_app_src_push_buffer(Object, *mut Buffer) -> c_int;
    fn gst_bin_get_by_name(Object, *const c_char) -> Object;
    fn gst_buffer_copy_region(*mut Buffer, c_int, usize, usize) -> *mut Buffer;
    fn gst_buffer_map(*mut Buffer, *mut Map, c_int) -> Flag;
    fn gst_buffer_new_allocate(Object, usize, Object) -> *mut Buffer;
    fn gst_buffer_unmap(*mut Buffer, *mut Map);
    fn gst_bus_timed_pop_filtered(Object, u64, c_int) -> *mut Message;
    fn gst_caps_get_structure(Object, c_uint) -> Object;
    fn gst_element_factory_find(*const c_char) -> Object;
    fn gst_element_get_bus(Object) -> Object;
    fn gst_element_query_duration(Object, c_int, *mut i64) -> Flag;
    fn gst_element_query_position(Object, c_int, *mut i64) -> Flag;
    fn gst_element_seek_simple(Object, c_int, c_int, i64) -> Flag;
    fn gst_element_set_state(Object, c_int) -> c_int;
    fn gst_init_check(*mut c_int, *mut c_void, *mut *mut Trouble) -> Flag;
    fn gst_message_parse_error(*mut Message, *mut *mut Trouble, *mut *mut c_char);
    fn gst_mini_object_unref(*mut c_void);
    fn gst_object_ref_sink(Object) -> Object;
    fn gst_object_unref(Object);
    fn gst_parse_launch(*const c_char, *mut *mut Trouble) -> Object;
    fn gst_sample_get_buffer(Object) -> *mut Buffer;
    fn gst_sample_get_caps(Object) -> Object;
    fn gst_sample_get_segment(Object) -> *const Segment;
    fn gst_structure_get_fraction(Object, *const c_char, *mut c_int, *mut c_int) -> Flag;
    fn gst_structure_get_int(Object, *const c_char, *mut c_int) -> Flag;
    fn gst_structure_get_string(Object, *const c_char) -> *const c_char;
}

static CALLS: LazyLock<Option<Calls>> = LazyLock::new(|| {
    // SAFETY: that's what this file is, and it stays. Everything else is found through it.
    unsafe {
        let library = Library::new("libgstapp-1.0.so.0").ok()?;
        let calls = Calls::find(&library).ok()?;
        std::mem::forget(library);
        let mut trouble = null_mut();
        if (calls.gst_init_check)(null_mut(), null_mut(), &mut trouble) == 0 {
            eprintln!("GStreamer doesn't start: {}", calls.words(trouble));
            return None;
        }
        Some(calls)
    }
});

fn calls() -> Result<&'static Calls> {
    let missing = || Unknown("it takes GStreamer, which isn't installed".into());
    Ok(CALLS.as_ref().ok_or_else(missing)?)
}

/// Some part of it isn't there. Says what to install, in words that a search finds.
pub fn lacks(what: &str) -> Unknown {
    let plugins = "“good”, “bad”, “ugly” and “libav”";
    Unknown(format!(
        "GStreamer needs more of its plugins for {what}: {plugins}"
    ))
}

/// None of that is in a file, which is a word for pictures or sound.
#[derive(Debug)]
struct Nothing;

impl fmt::Display for Nothing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("there's nothing of that in it")
    }
}

impl std::error::Error for Nothing {}

impl Calls {
    /// Reads an error and frees it.
    ///
    /// # Safety
    ///
    /// It has to be null, or one that nobody else has.
    unsafe fn words(&self, trouble: *mut Trouble) -> String {
        // SAFETY: as above.
        unsafe {
            let Some(what) = trouble.as_ref() else {
                return "it doesn't say why".into();
            };
            let words = read(what.message).unwrap_or_default();
            (self.g_error_free)(trouble);
            words
        }
    }
}

/// # Safety
///
/// It has to be null, or a text that ends in a zero.
unsafe fn read(text: *const c_char) -> Option<String> {
    // SAFETY: as above.
    let text = (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) });
    text.map(|text| text.to_string_lossy().into_owned())
}

/// Whether there's an element with this name.
pub fn has(element: &str) -> bool {
    let Ok(calls) = calls() else { return false };
    let name = CString::new(element).unwrap_or_default();
    // SAFETY: the name ends in a zero, and what's found is given back.
    unsafe {
        let found = (calls.gst_element_factory_find)(name.as_ptr());
        if !found.is_null() {
            (calls.gst_object_unref)(found);
        }
        !found.is_null()
    }
}

/// Something that's ours until this goes away.
struct Own(Object, &'static Calls);

impl Drop for Own {
    fn drop(&mut self) {
        // SAFETY: it was given to us once, and nobody uses it after this.
        unsafe { (self.1.gst_object_unref)(self.0) };
    }
}

/// Elements that work together. They do so on threads of their own.
pub struct Line {
    calls: &'static Calls,
    all: Own,
    bus: Own,
    /// What it should find in a file: "video" or "audio".
    wants: Option<&'static str>,
}

// SAFETY: GStreamer's objects can be used from any thread.
unsafe impl Send for Line {}

impl Line {
    /// Makes them as they're described. `file` is where the element called that reads or
    /// writes.
    pub fn new(description: &str, file: Option<&Path>) -> Result<Self> {
        let calls = calls()?;
        let description = CString::new(description)?;
        // SAFETY: texts end in a zero, and what's made is ours.
        unsafe {
            let mut trouble = null_mut();
            let all = (calls.gst_parse_launch)(description.as_ptr(), &mut trouble);
            let all = (!all.is_null()).then(|| Own((calls.gst_object_ref_sink)(all), calls));
            if !trouble.is_null() {
                eprintln!("GStreamer: {}", calls.words(trouble));
                // An element that isn't there is the only thing that can be wrong with it.
                return Err(lacks("that").into());
            }
            let all = all.context("GStreamer can't do that")?;
            let bus = Own((calls.gst_element_get_bus)(all.0), calls);
            let line = Self {
                calls,
                all,
                bus,
                wants: None,
            };
            if let Some(file) = file {
                let path = CString::new(file.as_os_str().as_bytes())?;
                let element = line.part(c"file")?;
                let end = null::<c_char>();
                (calls.set)(element.0, c"location".as_ptr(), path.as_ptr(), end);
            }
            Ok(line)
        }
    }

    fn part(&self, name: &CStr) -> Result<Own> {
        // SAFETY: the name ends in a zero, and what's found is ours, too.
        let found = unsafe { (self.calls.gst_bin_get_by_name)(self.all.0, name.as_ptr()) };
        ensure!(!found.is_null(), "a part is missing");
        Ok(Own(found, self.calls))
    }

    fn go(&self, to: State) -> Result<()> {
        // SAFETY: it's there. That goes for all of these.
        let done = unsafe { (self.calls.gst_element_set_state)(self.all.0, to as c_int) };
        match done {
            0 => Err(self
                .trouble()
                .unwrap_or_else(|| anyhow!("it doesn't start"))),
            _ => Ok(()),
        }
    }

    /// What went wrong, if something did.
    pub fn trouble(&self) -> Option<anyhow::Error> {
        self.said(0).and_then(Result::err)
    }

    /// Waits for the end, or for something that goes wrong. None if neither has come after
    /// so many parts of a second.
    fn said(&self, wait: u64) -> Option<Result<()>> {
        const END: c_int = 1;
        const ERROR: c_int = 2;
        let calls = self.calls;
        // SAFETY: a message is ours, and so is what's read from it.
        unsafe {
            let message = (calls.gst_bus_timed_pop_filtered)(self.bus.0, wait, END | ERROR);
            let kind = message.as_ref()?.kind;
            let said = match kind {
                ERROR => {
                    let (mut trouble, mut more) = (null_mut(), null_mut());
                    (calls.gst_message_parse_error)(message, &mut trouble, &mut more);
                    let details = read(more).unwrap_or_default();
                    (calls.g_free)(more.cast());
                    Err(self.reason(trouble, &details))
                }
                _ => Ok(()),
            };
            (calls.gst_mini_object_unref)(message.cast());
            Some(said)
        }
    }

    /// Says it in words. `details` are for those who made it.
    ///
    /// # Safety
    ///
    /// See [`Calls::words`].
    unsafe fn reason(&self, trouble: *mut Trouble, details: &str) -> anyhow::Error {
        // SAFETY: as above, and the names of kinds are there forever.
        let (kind, code, words) = unsafe {
            let about = trouble
                .as_ref()
                .map(|trouble| (trouble.domain, trouble.code));
            let (kind, code) = about.unwrap_or_default();
            let kind = read((self.calls.g_quark_to_string)(kind)).unwrap_or_default();
            (kind, code, self.calls.words(trouble))
        };
        let is_wanted = self
            .wants
            .is_none_or(|kind| details.contains(&format!("({kind}/")));
        match (&*kind, code) {
            // There's no decoder for what's in it, which may also be something that nobody
            // has asked for.
            ("gst-core-error-quark", 12) if is_wanted => lacks("its format").into(),
            ("gst-core-error-quark", 12) => Nothing.into(),
            // Nobody knows what it is, or there's nothing for it.
            ("gst-stream-error-quark", 4..=6) => lacks("its format").into(),
            _ => anyhow!("{words}"),
        }
    }

    /// Adds something to what an element hands on. It's from this moment on, and takes so
    /// long, in seconds.
    pub fn push(&self, name: &CStr, packet: &Packet, at: f64, takes: f64) -> Result<()> {
        /// Everything there is, without a copy of what's in it.
        const SHARED: c_int = 15;
        let parts = |seconds: f64| (seconds * PARTS).round() as u64;
        let element = self.part(name)?;
        // SAFETY: the copy is ours until it's handed over.
        let went = unsafe {
            let calls = self.calls;
            let copy = (calls.gst_buffer_copy_region)(packet.0, SHARED, 0, usize::MAX);
            let buffer = copy.as_mut().context("there's no memory left")?;
            buffer.at = parts(at);
            // So that the next one begins exactly where it ends.
            buffer.takes = parts(at + takes) - buffer.at;
            (calls.gst_app_src_push_buffer)(element.0, copy)
        };
        match went {
            0 => Ok(()),
            _ => Err(self
                .trouble()
                .unwrap_or_else(|| anyhow!("it doesn't take more"))),
        }
    }

    /// How many bytes an element hasn't handed on yet.
    pub fn waiting(&self, name: &CStr) -> Result<u64> {
        let element = self.part(name)?;
        Ok(unsafe { (self.calls.gst_app_src_get_current_level_bytes)(element.0) })
    }

    /// There's no more for this element.
    pub fn end(&self, name: &CStr) -> Result<()> {
        let element = self.part(name)?;
        unsafe { (self.calls.gst_app_src_end_of_stream)(element.0) };
        Ok(())
    }

    pub fn start(&self) -> Result<()> {
        self.go(State::Playing)
    }

    /// Waits until all of it is done.
    pub fn finish(&self) -> Result<()> {
        loop {
            if let Some(said) = self.said(PATIENCE) {
                return said;
            }
        }
    }
}

impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.go(State::Gone);
    }
}

/// Memory that can be handed on more than once.
pub struct Packet(*mut Buffer, &'static Calls);

// SAFETY: nobody changes what's in there once it's made.
unsafe impl Send for Packet {}
unsafe impl Sync for Packet {}

impl Packet {
    pub fn new(size: usize, fill: impl FnOnce(&mut [u8])) -> Result<Self> {
        const WRITE: c_int = 2;
        let calls = calls()?;
        // SAFETY: there's that much room, and nobody else has it yet.
        unsafe {
            let buffer = (calls.gst_buffer_new_allocate)(null_mut(), size, null_mut());
            ensure!(!buffer.is_null(), "there's no memory left");
            let packet = Self(buffer, calls);
            let mut map = std::mem::zeroed::<Map>();
            ensure!(
                (calls.gst_buffer_map)(buffer, &mut map, WRITE) != 0 && map.size >= size,
                "there's no memory left"
            );
            fill(slice::from_raw_parts_mut(map.data.cast_mut(), size));
            (calls.gst_buffer_unmap)(buffer, &mut map);
            Ok(packet)
        }
    }
}

impl Drop for Packet {
    fn drop(&mut self) {
        // SAFETY: it's ours.
        unsafe { (self.1.gst_mini_object_unref)(self.0.cast()) };
    }
}

/// One picture or some samples that have come out.
pub struct Sample(Object, &'static Calls);

// SAFETY: nobody changes it any more.
unsafe impl Send for Sample {}

impl Drop for Sample {
    fn drop(&mut self) {
        // SAFETY: it's ours.
        unsafe { (self.1.gst_mini_object_unref)(self.0) };
    }
}

impl Sample {
    /// When it comes in the whole video or song, in seconds, and how much of that is before
    /// and after what counts.
    fn time(&self) -> (f64, [f64; 2]) {
        // SAFETY: both are there for as long as the sample is.
        let (buffer, segment) = unsafe {
            let buffer = (self.1.gst_sample_get_buffer)(self.0);
            (
                buffer.as_ref(),
                (self.1.gst_sample_get_segment)(self.0).as_ref(),
            )
        };
        let Some((buffer, segment)) = buffer.filter(|one| one.at != NEVER).zip(segment) else {
            return (0.0, [0.0; 2]);
        };
        let seconds = |parts: u64| parts as f64 / PARTS;
        let takes = match buffer.takes {
            NEVER => 0.0,
            takes => seconds(takes),
        };
        let (at, start) = (seconds(buffer.at), seconds(segment.start));
        let time = match segment.time {
            NEVER => start,
            time => seconds(time),
        };
        let late = match segment.stop {
            NEVER => 0.0,
            stop => at + takes - seconds(stop),
        };
        (
            at - start + time,
            [start - at, late].map(|side| side.max(0.0)),
        )
    }

    /// What's said about what's in it.
    fn about(&self) -> Option<About> {
        // SAFETY: both are there for as long as the sample is.
        unsafe {
            let caps = (self.1.gst_sample_get_caps)(self.0);
            let about = (!caps.is_null()).then(|| (self.1.gst_caps_get_structure)(caps, 0))?;
            (!about.is_null()).then_some(About(about, self.1))
        }
    }

    fn bytes<T>(&self, read: impl FnOnce(&[u8]) -> Result<T>) -> Result<T> {
        const READ: c_int = 1;
        // SAFETY: it's only read while it's mapped.
        unsafe {
            let buffer = (self.1.gst_sample_get_buffer)(self.0);
            let mut map = std::mem::zeroed::<Map>();
            let there = !buffer.is_null() && (self.1.gst_buffer_map)(buffer, &mut map, READ) != 0;
            ensure!(there, "it can't be read");
            let bytes = match map.data.is_null() {
                true => &[],
                false => slice::from_raw_parts(map.data, map.size),
            };
            let done = read(bytes);
            (self.1.gst_buffer_unmap)(buffer, &mut map);
            done
        }
    }
}

/// Names and numbers. Only there as long as the sample that has them.
struct About(Object, &'static Calls);

impl About {
    fn number(&self, name: &CStr) -> Option<u32> {
        let mut number = 0;
        // SAFETY: the name ends in a zero. That goes for all of these.
        let found = unsafe { (self.1.gst_structure_get_int)(self.0, name.as_ptr(), &mut number) };
        (found != 0).then(|| number.try_into().ok())?
    }

    fn ratio(&self, name: &CStr) -> Option<f64> {
        let (mut above, mut below) = (0, 0);
        let get = self.1.gst_structure_get_fraction;
        let found = unsafe { get(self.0, name.as_ptr(), &mut above, &mut below) };
        (found != 0 && above > 0 && below > 0).then(|| above as f64 / below as f64)
    }

    fn text(&self, name: &CStr) -> Option<String> {
        unsafe { read((self.1.gst_structure_get_string)(self.0, name.as_ptr())) }
    }
}

/// What reads a file, up to its pictures or its sound.
struct Reader {
    line: Line,
    out: Own,
    /// The first, which says what the others are like.
    first: Option<Sample>,
}

// SAFETY: as above.
unsafe impl Send for Reader {}

impl Reader {
    /// `kind` is what's wanted of the file, which is "video" or "audio", and `into` how.
    /// Nothing else in it is decoded.
    fn open(path: &Path, kind: &'static str, into: &str) -> Result<Self> {
        // What a graphics card can't do, the computer does by itself.
        let first = Self::with(path, kind, into, "");
        match first {
            Err(error) if kind == "video" && !error.is::<Nothing>() => {
                Self::with(path, kind, into, "force-sw-decoders=true").map_err(|_| error)
            }
            first => first,
        }
    }

    fn with(path: &Path, kind: &'static str, into: &str, how: &str) -> Result<Self> {
        let line = format!(
            "filesrc name=file ! decodebin expose-all-streams=false caps={kind}/x-raw {how} ! \
             {into} ! appsink name=out sync=false max-buffers=2"
        );
        let mut line = Line::new(&line, Some(path))?;
        line.wants = Some(kind);
        let out = line.part(c"out")?;
        line.start()?;
        let mut reader = Self {
            line,
            out,
            first: None,
        };
        reader.first = reader.next()?;
        Ok(reader)
    }

    fn next(&mut self) -> Result<Option<Sample>> {
        if let Some(first) = self.first.take() {
            return Ok(Some(first));
        }
        let (calls, started) = (self.line.calls, Instant::now());
        loop {
            // SAFETY: a sample is ours.
            let sample = unsafe { (calls.gst_app_sink_try_pull_sample)(self.out.0, PATIENCE) };
            if !sample.is_null() {
                return Ok(Some(Sample(sample, calls)));
            }
            if let Some(trouble) = self.line.trouble() {
                return Err(trouble);
            }
            if unsafe { (calls.gst_app_sink_is_eos)(self.out.0) } != 0 {
                return Ok(None);
            }
            ensure!(started.elapsed() < LONGEST, "it takes too long");
        }
    }

    fn seconds(&self) -> Option<f64> {
        let mut parts = 0;
        let (calls, all) = (self.line.calls, self.line.all.0);
        let found = unsafe { (calls.gst_element_query_duration)(all, TIME, &mut parts) };
        (found != 0 && parts > 0).then(|| parts as f64 / PARTS)
    }

    /// Goes to the last moment before this one where it can begin.
    fn seek(&mut self, to: f64) -> Result<()> {
        /// Forget what's on the way, and begin with one that's complete by itself, before it.
        const HOW: c_int = 1 | 4 | 32;
        self.first = None;
        let (calls, all) = (self.line.calls, self.line.all.0);
        let to = (to.max(0.0) * PARTS) as i64;
        let went = unsafe { (calls.gst_element_seek_simple)(all, TIME, HOW, to) };
        if went == 0 {
            let trouble = self.line.trouble();
            return Err(trouble.unwrap_or_else(|| anyhow!("it can't be wound")));
        }
        Ok(())
    }
}

impl Format {
    fn new(about: &About, says: Option<Colors>) -> Result<Self> {
        let sides = about.number(c"width").zip(about.number(c"height"));
        let (width, height) = sides.context("its pictures have no size")?;
        ensure!(width > 0 && height > 0, "its pictures have no size");
        let deep = about.text(c"format").is_some_and(|name| name != "NV12");
        let bytes = if deep { 2 } else { 1 };
        let colors = || colors(about.text(c"colorimetry").as_deref(), height);
        Ok(Self {
            stored: (width, height),
            seen: [0, 0, width, height],
            row: Some((width as usize * bytes).next_multiple_of(4)),
            deep,
            colors: says.unwrap_or_else(colors),
            wide: about.ratio(c"pixel-aspect-ratio").unwrap_or(1.0),
        })
    }
}

/// What colors mean, for files that don't say it themselves. It's four numbers, or a name.
fn colors(says: Option<&str>, height: u32) -> Colors {
    let usual = Colors {
        // Small ones are from before the others.
        matrix: if height <= 576 { 6 } else { 1 },
        ..Colors::default()
    };
    let says = match says.unwrap_or_default() {
        "bt601" => "2:4:16:4",
        "bt709" => "2:3:5:1",
        "sRGB" => "1:1:7:1",
        "bt2020" | "bt2020-10" => "2:6:13:7",
        "bt2100-pq" => "2:6:14:7",
        "bt2100-hlg" => "2:6:15:7",
        other => other,
    };
    let mut numbers = says.split(':').map(|number| number.parse::<u8>().ok());
    let mut next = || numbers.next().flatten();
    let (range, matrix, curve, primaries) = (next(), next(), next(), next());
    Colors {
        primaries: match primaries {
            Some(7) => 9,
            Some(10 | 11) => 12,
            _ => usual.primaries,
        },
        curve: match curve {
            Some(7) => 13,
            Some(14) => 16,
            Some(15) => 18,
            _ => usual.curve,
        },
        matrix: match matrix {
            Some(3) => 1,
            Some(4) => 6,
            Some(6) => 9,
            _ => usual.matrix,
        },
        full: range == Some(1),
    }
}

const NO_PICTURES: &str = "there are no pictures in it";
const NO_SOUND: &str = "there's no sound in it";

/// The pictures of a video, one after the other.
pub struct Film {
    path: PathBuf,
    reader: Reader,
    format: Format,
    /// What the file says about them.
    colors: Option<Colors>,
    turns: u8,
}

/// One that's in memory, in the form that the decoder leaves it in.
pub type Picture = Sample;

impl Film {
    pub fn open(path: &Path, movie: &Movie) -> Result<Self> {
        let into = "videoconvert ! video/x-raw,format={NV12,P010_10LE}";
        let reader = Reader::open(path, "video", into).map_err(|error| match error {
            error if error.is::<Nothing>() => anyhow!(NO_PICTURES),
            error => error,
        })?;
        let first = reader.first.as_ref().context(NO_PICTURES)?;
        let about = first.about().context("it's odd")?;
        let format = Format::new(&about, movie.colors)?;
        Ok(Self {
            path: path.to_owned(),
            reader,
            format,
            colors: movie.colors,
            turns: movie.turns,
        })
    }

    /// How large it is to be shown.
    pub fn size(&self) -> (u32, u32) {
        self.format.size(self.turns)
    }

    pub fn seconds(&self) -> Option<f64> {
        self.reader.seconds()
    }

    /// Takes a moment.
    pub fn has_sound(&self) -> bool {
        Song::new(&self.path).is_ok()
    }

    /// The next picture, and when it comes.
    pub fn picture(&mut self) -> Result<Option<(f64, Picture)>> {
        let sample = self.reader.next()?;
        Ok(sample.map(|sample| (sample.time().0, sample)))
    }

    /// Brings one to where the graphics card gets it from.
    pub fn surface(&mut self, picture: Picture) -> Result<Surface> {
        if let Some(about) = picture.about() {
            self.format = Format::new(&about, self.colors)?;
        }
        let (format, height) = (&self.format, self.format.stored.1 as usize);
        let row = format.row.unwrap_or(format.least());
        let lines = Some(height.next_multiple_of(2));
        picture.bytes(|bytes| format.copy(bytes, row, lines, self.turns))
    }

    /// Goes to the last picture before a moment that's complete by itself.
    pub fn seek(&mut self, to: f64) -> Result<()> {
        self.reader.seek(to)
    }
}

/// A song that's being read.
pub struct Song {
    reader: Box<Reader>,
    /// How many samples there are in a second.
    rate: u32,
    resampler: Resampler,
    ended: bool,
}

impl Song {
    pub fn open(path: &Path) -> Result<Self> {
        Self::new(path).map_err(|error| named(path, error))
    }

    fn new(path: &Path) -> Result<Self> {
        let into = "audioconvert ! audio/x-raw,format=F32LE,layout=interleaved";
        let reader = Reader::open(path, "audio", into).map_err(|error| match error {
            error if error.is::<Nothing>() => anyhow!(NO_SOUND),
            error => error,
        })?;
        let first = reader.first.as_ref().context(NO_SOUND)?;
        let (_, rate) = Self::format(first)?;
        Ok(Self {
            reader: Box::new(reader),
            rate,
            resampler: Resampler::new(rate),
            ended: false,
        })
    }

    /// How many channels there are, and how many samples in a second.
    fn format(sample: &Sample) -> Result<(usize, u32)> {
        let about = sample.about().context("it's odd")?;
        let both = about.number(c"channels").zip(about.number(c"rate"));
        let (channels, rate) = both.context("it's odd")?;
        ensure!(channels > 0 && rate > 0, "it's odd");
        Ok((channels as usize, rate))
    }

    /// Adds some samples. Returns when the first of them comes, in seconds, or nothing if
    /// there were none left.
    pub fn read(&mut self, samples: &mut Vec<f32>) -> Result<Option<f64>> {
        if self.ended {
            return Ok(None);
        }
        let before = samples.len();
        let Some(sound) = self.reader.next()? else {
            self.ended = true;
            self.resampler.end(samples);
            return Ok((samples.len() > before).then_some(0.0));
        };
        let (channels, rate) = Self::format(&sound)?;
        if rate != self.rate {
            (self.rate, self.resampler) = (rate, Resampler::new(rate));
        }
        let (at, outside) = sound.time();
        // What encoders put at both ends isn't for anybody to hear.
        let [early, late] = outside.map(|side| (side * rate as f64).round() as usize * channels);
        let own = sound.bytes(|bytes| {
            let all = bytes.as_chunks().0;
            let to = all.len().saturating_sub(late);
            let counts = all[early.min(to)..to].iter();
            Ok(counts
                .map(|&four| f32::from_le_bytes(four))
                .collect::<Vec<f32>>())
        })?;
        self.resampler.push(&both_ears(&own, channels), samples);
        Ok(Some(at + outside[0]))
    }

    fn seek(&mut self, to: f64) -> Result<()> {
        self.resampler = Resampler::new(self.rate);
        self.ended = false;
        self.reader.seek(to)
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

/// Where sound goes: to what the user has chosen on their desktop.
pub struct Speakers {
    line: Line,
    /// How far what was written goes, in seconds from when it began.
    written: f64,
    plays: bool,
}

/// If it comes too late, the next sound begins this much later than now, in seconds.
const LATE: f64 = 0.02;

/// Ways to where it's heard, from the best on. Those that say how much is kept there have
/// less of it than what's written ahead.
const WAYS: [&str; 3] = [
    "pulsesink buffer-time=60000 latency-time=10000",
    "alsasink buffer-time=60000 latency-time=10000",
    "autoaudiosink",
];

pub fn speakers() -> Result<Speakers> {
    let mut wrong = None;
    for way in WAYS {
        let line = format!(
            "appsrc name=in format=time caps=\"audio/x-raw,format=F32LE,layout=interleaved,\
             channels=2,rate={SAMPLES}\" ! audioconvert ! audioresample ! {way}"
        );
        let open = || -> Result<Speakers> {
            let line = Line::new(&line, None)?;
            // Before that, it takes nothing.
            line.go(State::Paused)?;
            Ok(Speakers {
                line,
                written: 0.0,
                plays: false,
            })
        };
        match open() {
            Ok(speakers) => return Ok(speakers),
            Err(error) => wrong = Some(error),
        }
    }
    Err(wrong.expect("it was tried"))
}

impl Speakers {
    /// How far what's heard is.
    fn heard(&self) -> f64 {
        let (calls, all, mut parts) = (self.line.calls, self.line.all.0, 0);
        let found = unsafe { (calls.gst_element_query_position)(all, TIME, &mut parts) };
        if found == 0 {
            0.0
        } else {
            parts as f64 / PARTS
        }
    }
}

impl Output for Speakers {
    fn left(&mut self) -> Result<usize> {
        if let Some(trouble) = self.line.trouble() {
            return Err(trouble);
        }
        let left = (self.written - self.heard()).max(0.0);
        Ok((left * SAMPLES as f64).round() as usize)
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let packet = Packet::new(size_of_val(samples), |to| {
            for (to, sample) in to.as_chunks_mut().0.iter_mut().zip(samples) {
                *to = sample.to_le_bytes();
            }
        })?;
        if self.plays {
            // What should have been heard already would be left out.
            self.written = self.written.max(self.heard() + LATE);
        }
        let takes = samples.len() as f64 / 2.0 / SAMPLES as f64;
        self.line.push(c"in", &packet, self.written, takes)?;
        self.written += takes;
        Ok(())
    }

    fn go(&mut self, on: bool) -> Result<()> {
        self.plays = on;
        self.line
            .go(if on { State::Playing } else { State::Paused })
    }

    fn forget(&mut self) -> Result<()> {
        // It begins anew.
        self.line.go(State::Gone)?;
        self.line.go(State::Paused)?;
        self.written = 0.0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_colors_mean_is_understood() {
        let numbers = |says: Option<&str>, height| {
            let colors = colors(says, height);
            (colors.primaries, colors.curve, colors.matrix, colors.full)
        };
        let usual = Colors::default();
        let (primaries, curve) = (usual.primaries, usual.curve);
        assert_eq!(numbers(Some("bt709"), 1080), (primaries, curve, 1, false));
        assert_eq!(numbers(Some("bt601"), 480), (primaries, curve, 6, false));
        assert_eq!(numbers(None, 480), (primaries, curve, 6, false));
        assert_eq!(numbers(Some("odd"), 1080), (primaries, curve, 1, false));
        assert_eq!(numbers(Some("1:3:7:1"), 1080), (primaries, 13, 1, true));
        assert_eq!(numbers(Some("bt2100-hlg"), 2160), (9, 18, 9, false));
        assert_eq!(numbers(Some("bt2100-pq"), 2160), (9, 16, 9, false));
        assert_eq!(numbers(Some("2:3:5:11"), 2160), (12, curve, 1, false));
    }

    #[test]
    fn what_is_heard_takes_as_long_as_it_should() {
        // Without speakers, GStreamer pretends.
        let mut speakers = speakers().unwrap();
        let wait = |seconds| std::thread::sleep(Duration::from_secs_f64(seconds));
        let tenth = vec![0.0; 2 * SAMPLES as usize / 10];
        let seconds = |left: usize| left as f64 / SAMPLES as f64;
        for _ in 0..2 {
            for _ in 0..5 {
                speakers.write(&tenth).unwrap();
            }
            assert_eq!(seconds(speakers.left().unwrap()), 0.5);
            speakers.go(true).unwrap();
            let started = Instant::now();
            wait(0.3);
            let left = seconds(speakers.left().unwrap());
            let wanted = 0.5 - started.elapsed().as_secs_f64();
            assert!((-0.02..0.15).contains(&(left - wanted)), "{left} {wanted}");
            // What comes too late is still heard.
            wait(0.5);
            assert_eq!(speakers.left().unwrap(), 0);
            speakers.write(&tenth).unwrap();
            assert!(seconds(speakers.left().unwrap()) >= 0.1);
            speakers.go(false).unwrap();
            speakers.forget().unwrap();
            assert_eq!(speakers.left().unwrap(), 0);
        }
    }
}
