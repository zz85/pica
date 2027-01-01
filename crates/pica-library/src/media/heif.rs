//! Reads HEIC with libheif, if that's installed. It's looked for when the first one is
//! opened, so Pica also starts without it.
//!
//! libheif is under the LGPL, and that's why it stays a library of its own.

use anyhow::{Context as _, Result, bail, ensure};
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    marker::PhantomData,
    ptr::{null, null_mut},
    sync::LazyLock,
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
        bail!("libheif can't read it");
    }
    // SAFETY: it's a text that libheif never frees.
    let message = unsafe { CStr::from_ptr(said.message) };
    bail!("libheif says: {}", message.to_string_lossy())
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
