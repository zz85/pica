//! Models that say what's in a photo, and some that make it larger. They run on this Mac.
//! Most do on the CPU, because the graphics card is there to draw.
//!
//! Which files they need is in [`files`]. This never fetches anything itself.

mod captions;
mod depth;
mod faces;
pub mod files;
mod picture;
pub mod pretend;
mod runtime;
mod sight;
pub mod taste;
mod things;
mod upscale;

pub use captions::{Caption, Writer};
pub use depth::Gauge;
pub use faces::{Face, Faces, Look, Place};
pub use sight::{Eye, Meaning, Reader};
pub use things::{Alike, Phrase, THINGS, Thing, things, version};
pub use upscale::{Enlarger, Upscaler};
