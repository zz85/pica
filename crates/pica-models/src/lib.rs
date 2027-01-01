//! Models that say what's in a photo. They run on this Mac, on the CPU, because the
//! graphics card is there to draw.
//!
//! Which files they need is in [`files`]. This never fetches anything itself.

mod captions;
mod faces;
pub mod files;
mod picture;
pub mod pretend;
mod runtime;
mod sight;
mod things;

pub use captions::{Caption, Writer};
pub use faces::{Face, Faces, Look, Place};
pub use sight::{Eye, Meaning, Reader};
pub use things::{Alike, Phrase, THINGS, Thing, things, version};
