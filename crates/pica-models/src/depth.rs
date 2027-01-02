//! How near everything in a photo is.
//!
//! That's the small Depth Anything V2. It can't say how far that is in meters, only what's
//! nearer than what.

use crate::{files::DEPTH, picture::fit, pretend, runtime};
use anyhow::{Context as _, Result, ensure};
use ort::{session::Session, value::Tensor};
use pica_edit::{Depth, Pixels};
use std::path::Path;

/// The model looks at squares of this size.
const PATCH: usize = 14;
/// How many of them there are about, whatever shape a photo has. More of them see finer
/// things, and take longer.
const PATCHES: f64 = 900.0;
/// What's usual for red, green and blue, and how much that varies.
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const SPREAD: [f32; 3] = [0.229, 0.224, 0.225];

/// Says how near things are. Without a model, it only pretends to.
pub struct Gauge(Option<Session>);

impl Gauge {
    /// `folder` has the file of [`DEPTH`].
    pub fn open(folder: &Path, threads: usize) -> Result<Self> {
        if pretend::is_in(folder) {
            return Ok(Self(None));
        }
        Ok(Self(Some(runtime::open(&DEPTH.path(folder), threads)?)))
    }

    /// Takes 0.1 s. The model sees less than what's in a thumbnail.
    pub fn measure(&mut self, photo: &Pixels) -> Result<Depth> {
        ensure!(photo.width > 0 && photo.height > 0, "an empty photo");
        let Some(model) = &mut self.0 else {
            return Ok(pretend::measure(photo));
        };
        let (width, height) = size((photo.width, photo.height));
        let plane = width * height;
        let mut input = vec![0.0; 3 * plane];
        for (at, color) in fit(photo, (width, height)).into_iter().enumerate() {
            for part in 0..3 {
                input[part * plane + at] = (color[part] / 255.0 - MEAN[part]) / SPREAD[part];
            }
        }
        let input = Tensor::from_array(([1, 3, height, width], input))?;
        let output = model.run(ort::inputs![input])?;
        // More for what's nearer.
        let (shape, values) = output["predicted_depth"].try_extract_tensor::<f32>()?;
        let size = match shape[..] {
            [_, height, width] => (width as u32, height as u32),
            _ => (0, 0),
        };
        Depth::new(size, values.to_vec()).context("the model said nothing that makes sense")
    }
}

/// About as many squares for each photo, in its shape.
fn size((width, height): (u32, u32)) -> (usize, usize) {
    let shape = (f64::from(width) / f64::from(height)).clamp(0.25, 4.0);
    let side = |patches: f64| (patches.round() as usize).max(1) * PATCH;
    (
        side((PATCHES * shape).sqrt()),
        side((PATCHES / shape).sqrt()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_photo_gets_as_many_squares() {
        for photo in [(512, 341), (341, 512), (512, 512), (512, 288), (512, 40)] {
            let (width, height) = size(photo);
            assert_eq!((width % PATCH, height % PATCH), (0, 0));
            let count = (width / PATCH) * (height / PATCH);
            assert!((850..950).contains(&count), "{photo:?}: {count}");
        }
        assert_eq!(size((300, 300)), (420, 420));
        let (width, height) = size((600, 400));
        assert!((width as f64 / height as f64 - 1.5).abs() < 0.05);
    }
}
