//! What isn't everywhere so far: videos and music on Linux, and replacing the app with a
//! newer one anywhere but on a Mac. Nobody is offered any of that there, see
//! [`crate::HAS_VIDEOS`] and [`update::App::this`].

use anyhow::Result;
use std::convert::Infallible as Never;

#[cfg(target_os = "linux")]
fn nothing<T>() -> Result<T> {
    anyhow::bail!("videos and music can't be used here yet")
}

#[cfg(target_os = "linux")]
pub mod clips {
    use super::*;
    use crate::media::{Details, Picture};
    use pica_edit::Surface;
    use std::{path::Path, sync::Arc};
    use tempfile::TempDir;

    pub struct About {
        pub details: Details,
        pub pairing: Option<String>,
    }

    pub fn about(_: &Path) -> Result<About> {
        nothing()
    }

    pub(crate) fn still(_: &Path, _: u32) -> Result<Picture> {
        nothing()
    }

    pub struct Clip {
        pub size: (u32, u32),
        pub seconds: f64,
        pub has_sound: bool,
        never: Never,
    }

    impl Clip {
        pub fn fit(&self, _: u32) -> (u32, u32) {
            match self.never {}
        }

        pub fn open(_: &Path, _: Option<Arc<TempDir>>) -> Result<Self> {
            nothing()
        }
    }

    pub type Screen = Box<dyn FnMut(Surface) -> Result<()> + Send>;

    pub struct Reading(Never);

    impl Reading {
        pub fn new(clip: Clip, _: (u32, u32), _: Screen) -> Result<Self> {
            match clip.never {}
        }

        pub fn show(&mut self, _: f64) -> Result<()> {
            match self.0 {}
        }

        pub fn hear(&mut self, _: &mut [f32], _: f32) {
            match self.0 {}
        }
    }

    pub struct Playing(Never);

    impl Playing {
        pub fn new(clip: Clip, _: bool, _: (u32, u32), _: Screen) -> Result<Self> {
            match clip.never {}
        }

        pub fn play(&mut self, _: bool) {
            match self.0 {}
        }

        pub fn is_playing(&self) -> bool {
            match self.0 {}
        }

        pub fn at(&self) -> f64 {
            match self.0 {}
        }

        pub fn seconds(&self) -> f64 {
            match self.0 {}
        }

        pub fn size(&self) -> (u32, u32) {
            match self.0 {}
        }

        pub fn has_sound(&self) -> bool {
            match self.0 {}
        }

        pub fn seek(&mut self, _: f64) {
            match self.0 {}
        }

        pub fn mute(&mut self, _: bool) {
            match self.0 {}
        }

        pub fn turn(&mut self, _: f32) {
            match self.0 {}
        }

        pub fn trouble(&self) -> Option<String> {
            match self.0 {}
        }

        pub fn look(&mut self) -> bool {
            match self.0 {}
        }
    }
}

#[cfg(target_os = "linux")]
pub mod music {
    use super::*;
    use std::path::PathBuf;

    pub const SAMPLES: u32 = 48_000;

    pub struct Songs(pub(super) Never);

    impl Songs {
        pub fn open(_: &[PathBuf]) -> Result<Self> {
            nothing()
        }

        pub fn read(&mut self, _: &mut [f32]) -> Result<()> {
            match self.0 {}
        }
    }

    pub fn find(_: &[PathBuf]) -> (Vec<PathBuf>, Option<anyhow::Error>) {
        (Vec::new(), nothing::<Never>().err())
    }

    /// Nothing is ever heard from it.
    pub struct Player(());

    impl Player {
        pub fn start(_: Vec<PathBuf>, _: f32, _: impl Fn(anyhow::Error) + Send + 'static) -> Self {
            Self(())
        }

        pub fn play(&self, _: bool) {}
    }
}

#[cfg(target_os = "linux")]
pub mod video {
    use super::{music::Songs, *};
    use std::path::{Path, PathBuf};

    pub const RATE: u32 = 60;

    pub struct Video(Never);

    pub enum Heard {
        Nothing,
        Songs(Songs),
        Own,
    }

    impl Video {
        pub fn create(_: &Path, _: &str, _: (u32, u32), _: Heard) -> Result<Self> {
            nothing()
        }

        pub fn add(&mut self, _: impl FnOnce(&mut [u8], usize)) -> Result<()> {
            match self.0 {}
        }

        pub fn hear(&mut self, _: &[f32]) {
            match self.0 {}
        }

        pub fn again(&mut self) -> Result<()> {
            match self.0 {}
        }

        pub fn ends_in(&mut self, _: Option<f64>) {
            match self.0 {}
        }

        pub fn seconds(&self) -> f64 {
            match self.0 {}
        }

        pub fn finish(self) -> Result<PathBuf> {
            match self.0 {}
        }
    }
}

pub mod update {
    use super::*;
    pub use pica_cloud::{
        Stop,
        release::{Release, Releases, Version},
    };
    use std::path::Path;

    #[derive(Clone, Debug)]
    pub struct App(Never);

    #[derive(Debug)]
    pub struct Replaced(#[allow(dead_code)] Never);

    impl App {
        pub fn this() -> Option<Self> {
            None
        }

        pub fn path(&self) -> &Path {
            match self.0 {}
        }

        pub fn folder(&self) -> &Path {
            match self.0 {}
        }

        pub fn can_change(&self) -> bool {
            match self.0 {}
        }

        pub fn replace(
            &self,
            _: &Releases,
            _: &Release,
            _: &Stop,
            _: impl FnMut(u64),
        ) -> Result<Replaced> {
            match self.0 {}
        }

        pub fn sweep(&self) {
            match self.0 {}
        }
    }
}
