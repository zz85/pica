//! Reads and writes HEIC with libheif, if that's installed. It's looked for when the first
//! one is opened, so Pica also starts without it.
//!
//! libheif is under the LGPL, and that's why it stays a library of its own. Writing takes
//! an encoder, which it may not have. Pica comes with kvazaar on Windows. x265 is under the
//! GPL, so that's only used if somebody has installed it on Linux.

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    marker::PhantomData,
    ptr::{null, null_mut},
    sync::{LazyLock, OnceLock},
};

/// What every call says about how it went.
#[repr(C)]
struct Said {
    code: c_int,
    detail: c_int,
    message: *const c_char,
}

/// Colors in numbers that are the same in every format.
#[repr(C)]
struct Codes {
    version: u8,
    primaries: c_int,
    transfer: c_int,
    matrix: c_int,
    // More follows, which nobody here wants to know.
}

/// Red, green and blue next to each other, and how opaque it is.
const RGB: c_int = 1;
const RGBA: c_int = 11;
const TOGETHER: c_int = 10;
/// The same without how opaque it is, and what HEIC is made of.
const SOLID: c_int = 10;
const HEVC: c_int = 1;

/// Takes what was written.
#[repr(C)]
struct Writer {
    version: c_int,
    write: unsafe extern "C" fn(Pointer, *const c_void, usize, *mut c_void) -> Said,
}

type Pointer = *mut c_void;

/// The functions that are needed here.
struct Heif {
    context_alloc: unsafe extern "C" fn() -> Pointer,
    context_free: unsafe extern "C" fn(Pointer),
    read_memory: unsafe extern "C" fn(Pointer, *const c_void, usize, *const c_void) -> Said,
    primary: unsafe extern "C" fn(Pointer, *mut Pointer) -> Said,
    handle_release: unsafe extern "C" fn(Pointer),
    handle_width: unsafe extern "C" fn(Pointer) -> c_int,
    handle_height: unsafe extern "C" fn(Pointer) -> c_int,
    thumbnail_ids: unsafe extern "C" fn(Pointer, *mut u32, c_int) -> c_int,
    thumbnail: unsafe extern "C" fn(Pointer, u32, *mut Pointer) -> Said,
    decode: unsafe extern "C" fn(Pointer, *mut Pointer, c_int, c_int, *const c_void) -> Said,
    plane: unsafe extern "C" fn(Pointer, c_int, *mut c_int) -> *const u8,
    image_width: unsafe extern "C" fn(Pointer, c_int) -> c_int,
    image_height: unsafe extern "C" fn(Pointer, c_int) -> c_int,
    image_release: unsafe extern "C" fn(Pointer),
    profile_size: unsafe extern "C" fn(Pointer) -> usize,
    profile: unsafe extern "C" fn(Pointer, *mut c_void) -> Said,
    codes: unsafe extern "C" fn(Pointer, *mut *mut Codes) -> Said,
    codes_free: unsafe extern "C" fn(*mut Codes),
    metadata_ids: unsafe extern "C" fn(Pointer, *const c_char, *mut u32, c_int) -> c_int,
    metadata_size: unsafe extern "C" fn(Pointer, u32) -> usize,
    metadata: unsafe extern "C" fn(Pointer, u32, *mut c_void) -> Said,
    has_encoder: unsafe extern "C" fn(c_int) -> c_int,
    encoder: unsafe extern "C" fn(Pointer, c_int, *mut Pointer) -> Said,
    encoder_release: unsafe extern "C" fn(Pointer),
    set_quality: unsafe extern "C" fn(Pointer, c_int) -> Said,
    image_create: unsafe extern "C" fn(c_int, c_int, c_int, c_int, *mut Pointer) -> Said,
    add_plane: unsafe extern "C" fn(Pointer, c_int, c_int, c_int, c_int) -> Said,
    plane_mut: unsafe extern "C" fn(Pointer, c_int, *mut c_int) -> *mut u8,
    set_profile: unsafe extern "C" fn(Pointer, *const c_char, *const c_void, usize) -> Said,
    encode: unsafe extern "C" fn(Pointer, Pointer, Pointer, *const c_void, *mut Pointer) -> Said,
    add_exif: unsafe extern "C" fn(Pointer, Pointer, *const c_void, c_int) -> Said,
    write: unsafe extern "C" fn(Pointer, *const Writer, *mut c_void) -> Said,
    _library: Library,
}

static HEIF: LazyLock<Option<Heif>> = LazyLock::new(|| {
    // What comes with Pica is next to it.
    let beside = std::env::current_exe().ok();
    let beside = beside.as_deref().and_then(|own| own.parent());
    let names: &[&str] = match std::env::consts::OS {
        "windows" => &["heif.dll", "libheif.dll"],
        _ => &["libheif.so.1"],
    };
    let own = beside.into_iter().flat_map(|folder| {
        let below = ["", "lib", "../lib/pica"];
        let all = below.into_iter().map(|below| folder.join(below));
        all.flat_map(|folder| names.iter().map(move |name| folder.join(name)))
    });
    let own = own.filter(|path| path.is_file());
    // Windows would also look where anybody can put something, so there it has to be that.
    let installed: &[&str] = if cfg!(windows) { &[] } else { names };
    own.chain(installed.iter().map(Into::into))
        // SAFETY: libheif does nothing special when it's loaded.
        .find_map(|name| unsafe { Heif::new(Library::new(name).ok()?) })
});

impl Heif {
    /// None if it's too old.
    ///
    /// SAFETY: it has to be libheif.
    unsafe fn new(library: Library) -> Option<Self> {
        unsafe {
            macro_rules! find {
                ($name:literal) => {
                    *library.get(concat!($name, "\0").as_bytes()).ok()?
                };
            }
            // Older ones get ready by themselves.
            type Start = unsafe extern "C" fn(*const c_void) -> Said;
            if let Ok(start) = library.get::<Start>(b"heif_init\0") {
                start(null());
            }
            Some(Self {
                context_alloc: find!("heif_context_alloc"),
                context_free: find!("heif_context_free"),
                read_memory: find!("heif_context_read_from_memory_without_copy"),
                primary: find!("heif_context_get_primary_image_handle"),
                handle_release: find!("heif_image_handle_release"),
                handle_width: find!("heif_image_handle_get_width"),
                handle_height: find!("heif_image_handle_get_height"),
                thumbnail_ids: find!("heif_image_handle_get_list_of_thumbnail_IDs"),
                thumbnail: find!("heif_image_handle_get_thumbnail"),
                decode: find!("heif_decode_image"),
                plane: find!("heif_image_get_plane_readonly"),
                image_width: find!("heif_image_get_width"),
                image_height: find!("heif_image_get_height"),
                image_release: find!("heif_image_release"),
                profile_size: find!("heif_image_handle_get_raw_color_profile_size"),
                profile: find!("heif_image_handle_get_raw_color_profile"),
                codes: find!("heif_image_handle_get_nclx_color_profile"),
                codes_free: find!("heif_nclx_color_profile_free"),
                metadata_ids: find!("heif_image_handle_get_list_of_metadata_block_IDs"),
                metadata_size: find!("heif_image_handle_get_metadata_size"),
                metadata: find!("heif_image_handle_get_metadata"),
                has_encoder: find!("heif_have_encoder_for_format"),
                encoder: find!("heif_context_get_encoder_for_format"),
                encoder_release: find!("heif_encoder_release"),
                set_quality: find!("heif_encoder_set_lossy_quality"),
                image_create: find!("heif_image_create"),
                add_plane: find!("heif_image_add_plane"),
                plane_mut: find!("heif_image_get_plane"),
                set_profile: find!("heif_image_set_raw_color_profile"),
                encode: find!("heif_context_encode_image"),
                add_exif: find!("heif_context_add_exif_metadata"),
                write: find!("heif_context_write"),
                _library: library,
            })
        }
    }
}

fn check(said: Said) -> Result<()> {
    if said.code == 0 {
        return Ok(());
    }
    if said.message.is_null() {
        bail!("libheif can't do that");
    }
    // SAFETY: it's a text that libheif never frees.
    let message = unsafe { CStr::from_ptr(said.message) };
    bail!("libheif says: {}", message.to_string_lossy())
}

static WRITES: OnceLock<bool> = OnceLock::new();

/// Finds out whether HEIC can be written here. That takes a moment.
pub fn get_ready() {
    // SAFETY: it only takes that number.
    let has = |heif: &Heif| unsafe { (heif.has_encoder)(HEVC) != 0 };
    WRITES.get_or_init(|| HEIF.as_ref().is_some_and(has));
}

/// Whether it can, as far as anybody knows.
pub fn writes() -> bool {
    WRITES.get().copied().unwrap_or(false)
}

/// What colors mean.
pub enum Colors {
    Profile(Vec<u8>),
    /// Primaries, how light they are, and a third number for the way they're stored.
    Codes(u8, u8, u8),
    Unknown,
}

pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A picture in a file, which has to stay in memory for as long.
pub struct Opened<'a> {
    heif: &'static Heif,
    context: Pointer,
    handle: Pointer,
    bytes: PhantomData<&'a [u8]>,
}

impl Drop for Opened<'_> {
    fn drop(&mut self) {
        // SAFETY: both are there, and nobody has them any more.
        unsafe {
            if !self.handle.is_null() {
                (self.heif.handle_release)(self.handle);
            }
            (self.heif.context_free)(self.context);
        }
    }
}

/// SAFETY, for every call below: pointers are to what libheif made and hasn't freed, or
/// to memory with the size it was told.
impl<'a> Opened<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        let heif = HEIF.as_ref();
        let heif = heif.context("HEIC needs libheif, which isn't installed")?;
        unsafe {
            let context = (heif.context_alloc)();
            ensure!(!context.is_null(), "out of memory");
            let mut opened = Self {
                heif,
                context,
                handle: null_mut(),
                bytes: PhantomData,
            };
            let start = bytes.as_ptr().cast();
            check((heif.read_memory)(context, start, bytes.len(), null()))?;
            check((heif.primary)(context, &mut opened.handle))?;
            Ok(opened)
        }
    }

    /// Width and height when it's upright.
    pub fn size(&self) -> (u32, u32) {
        let (width, height) = unsafe {
            (
                (self.heif.handle_width)(self.handle),
                (self.heif.handle_height)(self.handle),
            )
        };
        (width.max(0) as u32, height.max(0) as u32)
    }

    pub fn colors(&self) -> Colors {
        unsafe {
            let size = (self.heif.profile_size)(self.handle);
            if (1..=16 << 20).contains(&size) {
                let mut profile = vec![0u8; size];
                let to = profile.as_mut_ptr().cast();
                if (self.heif.profile)(self.handle, to).code == 0 {
                    return Colors::Profile(profile);
                }
            }
            let mut codes = null_mut();
            if (self.heif.codes)(self.handle, &mut codes).code == 0 && !codes.is_null() {
                let found = &*codes;
                let codes_of = [found.primaries, found.transfer, found.matrix].map(|n| n as u8);
                (self.heif.codes_free)(codes);
                return Colors::Codes(codes_of[0], codes_of[1], codes_of[2]);
            }
            Colors::Unknown
        }
    }

    /// What the camera says about it.
    pub fn exif(&self) -> Option<Vec<u8>> {
        unsafe {
            let (kind, mut id) = (c"Exif".as_ptr(), 0);
            if (self.heif.metadata_ids)(self.handle, kind, &mut id, 1) < 1 {
                return None;
            }
            let size = (self.heif.metadata_size)(self.handle, id);
            if !(8..=16 << 20).contains(&size) {
                return None;
            }
            let mut all = vec![0u8; size];
            let to = all.as_mut_ptr().cast();
            check((self.heif.metadata)(self.handle, id, to)).ok()?;
            // The first number says how much is in front of it.
            let skip = u32::from_be_bytes(*all.first_chunk()?) as usize;
            all.get(skip.checked_add(4)?..).map(<[u8]>::to_vec)
        }
    }

    /// The small picture that's stored with it.
    pub fn preview(&self) -> Option<Decoded> {
        unsafe {
            let (mut id, mut handle) = (0, null_mut());
            if (self.heif.thumbnail_ids)(self.handle, &mut id, 1) < 1 {
                return None;
            }
            check((self.heif.thumbnail)(self.handle, id, &mut handle)).ok()?;
            let decoded = self.decoded(handle);
            (self.heif.handle_release)(handle);
            decoded.ok()
        }
    }

    pub fn picture(&self) -> Result<Decoded> {
        self.decoded(self.handle)
    }

    fn decoded(&self, handle: Pointer) -> Result<Decoded> {
        unsafe {
            let mut image = null_mut();
            check((self.heif.decode)(handle, &mut image, RGB, RGBA, null()))?;
            let (width, height) = (
                (self.heif.image_width)(image, TOGETHER).max(0) as usize,
                (self.heif.image_height)(image, TOGETHER).max(0) as usize,
            );
            let mut stride = 0;
            let plane = (self.heif.plane)(image, TOGETHER, &mut stride);
            let fits = !plane.is_null() && width > 0 && stride as usize >= width * 4;
            let mut rgba = Vec::new();
            if fits {
                rgba.reserve_exact(width * height * 4);
                for row in 0..height {
                    let start = plane.add(row * stride as usize);
                    rgba.extend_from_slice(std::slice::from_raw_parts(start, width * 4));
                }
            }
            (self.heif.image_release)(image);
            ensure!(fits && height > 0, "the picture is damaged");
            Ok(Decoded {
                width: width as u32,
                height: height as u32,
                rgba,
            })
        }
    }
}

/// Something that libheif made, and what frees it.
struct Made(Pointer, unsafe extern "C" fn(Pointer));

impl Made {
    /// SAFETY: what makes it has to put something there that the other can free.
    unsafe fn new(
        free: unsafe extern "C" fn(Pointer),
        make: impl FnOnce(*mut Pointer) -> Said,
    ) -> Result<Self> {
        let mut made = Self(null_mut(), free);
        check(make(&mut made.0))?;
        ensure!(!made.0.is_null(), "out of memory");
        Ok(made)
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: nobody has it any more.
            unsafe { (self.1)(self.0) };
        }
    }
}

/// SAFETY: `to` is the list that [`write`] gives it.
unsafe extern "C" fn keep(_: Pointer, bytes: *const c_void, size: usize, to: *mut c_void) -> Said {
    // SAFETY: libheif has so many of them.
    unsafe {
        let to = &mut *to.cast::<Vec<u8>>();
        to.extend_from_slice(std::slice::from_raw_parts(bytes.cast(), size));
    }
    Said {
        code: 0,
        detail: 0,
        message: c"fine".as_ptr(),
    }
}

/// Writes a picture, of which it takes red, green and blue. `quality` is from 0 to 1, as for
/// a JPEG.
pub fn write(
    (width, height): (u32, u32),
    rgba: &[u8],
    quality: f64,
    profile: &[u8],
    exif: Option<&[u8]>,
) -> Result<Vec<u8>> {
    let heif = HEIF
        .as_ref()
        .context("HEIC needs libheif, which isn't installed")?;
    let row = width as usize * 4;
    ensure!(
        row > 0 && rgba.len() == row * height as usize,
        "nothing to write"
    );
    let (wide, high) = (c_int::try_from(width)?, c_int::try_from(height)?);
    // For libheif, 100 is next to lossless. This looks like a JPEG of that quality, and is
    // about half as large. In a JPEG, steps between colors become this many times as large
    // from one quality to another, and libheif counts how often they double.
    let steps = (200.0 * (1.0 - quality)).max(0.5);
    let quality = (83.0 - 7.2 * steps.log2()).round().clamp(0.0, 100.0) as c_int;
    let mut file = Vec::new();
    // SAFETY: pointers are to what libheif made and nobody has freed, or to memory with the
    // size it's told. Everything goes in the reverse order.
    unsafe {
        let context = (heif.context_alloc)();
        ensure!(!context.is_null(), "out of memory");
        let context = Made(context, heif.context_free);
        let encoder = Made::new(heif.encoder_release, |to| {
            (heif.encoder)(context.0, HEVC, to)
        })
        .map_err(|error| anyhow!("HEIC can't be written here: {error}"))?;
        check((heif.set_quality)(encoder.0, quality))?;
        let image = Made::new(heif.image_release, |to| {
            (heif.image_create)(wide, high, RGB, SOLID, to)
        })?;
        check((heif.add_plane)(image.0, TOGETHER, wide, high, 8))?;
        let mut stride = 0;
        let plane = (heif.plane_mut)(image.0, TOGETHER, &mut stride);
        let (stride, line) = (stride.max(0) as usize, width as usize * 3);
        ensure!(!plane.is_null() && stride >= line, "out of memory");
        for (y, from) in rgba.chunks_exact(row).enumerate() {
            let to = std::slice::from_raw_parts_mut(plane.add(y * stride), line);
            for (to, from) in to
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(from.as_chunks::<4>().0)
            {
                to.copy_from_slice(&from[..3]);
            }
        }
        let start = profile.as_ptr().cast();
        check((heif.set_profile)(
            image.0,
            c"prof".as_ptr(),
            start,
            profile.len(),
        ))?;
        let handle = Made::new(heif.handle_release, |to| {
            (heif.encode)(context.0, image.0, encoder.0, null(), to)
        })?;
        if let Some(exif) = exif {
            let (start, size) = (exif.as_ptr().cast(), c_int::try_from(exif.len())?);
            check((heif.add_exif)(context.0, handle.0, start, size))?;
        }
        let writer = Writer {
            version: 1,
            write: keep,
        };
        let to: *mut Vec<u8> = &mut file;
        check((heif.write)(context.0, &writer, to.cast()))?;
    }
    Ok(file)
}

#[cfg(all(test, not(target_os = "macos")))]
mod tests {
    use super::*;
    use crate::{
        export::Format,
        media::codec::{Original, Picture},
    };
    use pica_edit::Pixels;
    use std::time::Instant;

    /// Hills in front of a sky, with some noise.
    fn hills(x: u32, y: u32) -> [u8; 3] {
        let (across, down) = (f64::from(x) / 90.0, f64::from(y) / 801.0);
        let hill = 0.5 + 0.12 * across.sin() + 0.05 * (across * 3.1).sin();
        let noise = (x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263)) >> 13;
        let noise = f64::from(noise.wrapping_mul(1_274_126_177) >> 24) / 255.0 - 0.5;
        let [r, g, b] = match down < hill {
            true => [90.0 + 120.0 * down, 140.0 + 80.0 * down, 220.0],
            false => {
                let bush = 20.0 * (f64::from(x) / 7.0).sin() * (f64::from(y) / 5.0).cos();
                [70.0 + bush, 110.0 + bush, 50.0 + bush / 2.0]
            }
        };
        [r, g, b].map(|light| (light + 6.0 * noise).clamp(0.0, 255.0) as u8)
    }

    /// How far colors are from what they were, on average.
    fn apart(a: &Pixels, b: &Pixels) -> f64 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let each = a.rgba.iter().zip(&b.rgba).map(|(a, b)| a.abs_diff(*b));
        each.map(f64::from).sum::<f64>() / a.rgba.len() as f64
    }

    #[test]
    fn what_is_written_looks_like_a_jpeg_and_is_smaller() {
        get_ready();
        if !writes() {
            // Windows gets an encoder with Pica. Linux may not have any.
            assert_ne!(std::env::consts::OS, "windows", "there's no encoder");
            return;
        }
        // Encoders like even numbers.
        let photo = Pixels::from_fn(1201, 801, hills);
        let picture = Picture::from_pixels(photo.clone()).unwrap();
        let all = [0.98, 0.92, 0.7].map(|quality| {
            [Format::Jpeg, Format::Heic].map(|format| {
                let started = Instant::now();
                let file = picture.encode(format, quality, None).unwrap();
                let took = started.elapsed();
                let read = Original::from_bytes(&file).unwrap();
                let seen = read.whole().unwrap().pixels().unwrap();
                (file.len(), apart(&seen, &photo), took)
            })
        });
        for [jpeg, heic] in all {
            assert!(heic.0 < jpeg.0 && heic.1 < jpeg.1 * 1.6, "{all:?}");
        }
        assert!(write((0, 0), &[], 0.9, &[], None).is_err());
    }
}
