//! The photo library: catalog, thumbnails, drives and import.
//!
//! Nothing here knows about the screen. [`Library`] does all its work on its
//! own threads and says when something changed. Everything the UI calls on it
//! returns at once, except where noted.

#[cfg(not(target_os = "macos"))]
mod absent;
mod advice;
mod cache;
mod captions;
pub mod catalog;
mod changes;
#[cfg(any(target_os = "macos", windows))]
pub mod clips;
mod closeup;
mod cloud;
pub mod dates;
mod drafts;
mod edits;
pub mod events;
mod export;
mod faces;
#[cfg(windows)]
mod foundation;
pub mod glance;
mod glances;
mod homes;
mod ideas;
mod import;
mod library;
mod links;
pub mod log;
mod lookout;
pub mod marks;
pub mod media;
mod models;
/// A Mac reads that by itself, but here it can be tried.
#[cfg(any(windows, all(test, target_os = "macos")))]
mod movie;
#[cfg(any(target_os = "macos", windows))]
pub mod music;
pub mod people;
mod photo_set;
pub mod places;
pub mod priority;
mod review;
mod search;
mod sharpen;
mod sight;
pub mod similar;
mod slots;
#[cfg(any(windows, all(test, target_os = "macos")))]
mod sound;
mod stacks;
pub mod stats;
pub mod subject;
mod system;
mod takeout;
mod texts;
pub mod thumbs;
pub mod tiles;
mod transfers;
mod trash;
#[cfg(target_os = "macos")]
pub mod update;
mod upscale;
mod versions;
#[cfg(any(target_os = "macos", windows))]
pub mod video;
mod view;
#[cfg_attr(target_os = "macos", path = "vision/mac.rs")]
#[cfg_attr(not(target_os = "macos"), path = "vision/other.rs")]
mod vision;
/// Other systems' way, which can be tried here, too.
#[cfg(all(test, target_os = "macos"))]
#[path = "vision/other.rs"]
mod vision_elsewhere;
pub mod volumes;
#[cfg(all(feature = "watch", any(target_os = "macos", windows)))]
pub mod watch;
mod whereabouts;
mod why;
mod yearly;

#[cfg(not(target_os = "macos"))]
pub use absent::update;
#[cfg(target_os = "linux")]
pub use absent::{clips, music, video};
pub use advice::Advice;
pub use catalog::{Album, Before, Contents, Copy, Description, OpenLink};
pub use changes::{Did, Done, OWN};
pub use drafts::Draft;
pub use export::{Collage, Copied, Format, Quality, Recipe, Says};
pub use faces::{Guess, Portrait, Puzzle, Say, Who, around};
pub use homes::Home;
pub use ideas::{Idea, Ideas, Share};
pub use library::{Can, Door, Improved, Library, Progress, SignIn, Source, Status, Told, services};
pub use links::{Linkable, MOST_LINKED};
pub use marks::{Auto, Filter, Flag, Mark, Marks};
pub use models::Readiness;
pub use photo_set::PhotoSet;
pub use pica_cloud::{About, Change, Kind, Link, Service};
pub use pica_models::{Caption, Place, THINGS, Upscaler, files::Model};
pub use review::{Fault, Faulty, Review, Scope, Search};
pub use search::{Findings, Found};
pub use system::{
    HAS_AMAZON, HAS_CLOUDS, HAS_UPDATES, HAS_VIDEOS, HAS_VISION, TO_TRASH, TRASH, on_disk,
};
pub use thumbs::Thumbs;
pub use tiles::TileStore;
pub use transfers::{Journey, Original};
pub use trash::{Rejects, Trashed};
pub use upscale::{Upscaled, Upscaling};
pub use view::{Among, EVERYTHING, Event, Folder, Month, Part, Show, Stack, View, thing_of};
pub use why::{Verdict, Why};
pub use yearly::LookBack;
