//! Puts photos and words in one space, where those that mean the same are close.
//!
//! That's SigLIP 2 by Google, with an image encoder and a text encoder.

use crate::{
    files::{PHOTOS, WORDS},
    picture, pretend, runtime,
};
use anyhow::{Context as _, Result, ensure};
use ort::{session::Session, value::Tensor};
use pica_edit::Pixels;
use std::path::Path;
use tokenizers::Tokenizer;

/// How many numbers say what something means.
const NUMBERS: usize = 768;
/// Width and height of a photo as the model wants it.
const SIDE: usize = 224;
/// How many tokens it was trained with, no matter how short the text is.
const TOKENS: usize = 64;

/// What a photo or a phrase means: a direction. The smaller the angle between two,
/// the more they have in common.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Meaning(pub [i8; Self::SIZE]);

impl Meaning {
    pub const SIZE: usize = NUMBERS;
    /// How long each is. Two of the numbers are always about half of that, and none is
    /// larger, so all of them fit into 8 bits.
    const LENGTH: f32 = 200.0;

    pub fn new(numbers: &[f32]) -> Result<Self> {
        ensure!(
            numbers.len() == NUMBERS && numbers.iter().all(|n| n.is_finite()),
            "the model said nothing that makes sense"
        );
        let length = numbers.iter().map(|n| n * n).sum::<f32>().sqrt().max(1e-6);
        let whole = |at: usize| (numbers[at] / length * Self::LENGTH).round() as i8;
        Ok(Self(std::array::from_fn(whole)))
    }

    /// The middle of several.
    pub fn of_all(all: &[Self]) -> Result<Self> {
        let sum = |at: usize| all.iter().map(|one| f32::from(one.0[at])).sum();
        Self::new(&std::array::from_fn::<f32, NUMBERS, _>(sum))
    }

    /// How much two have in common, from -1 to 1. For a photo and words, 0.1 is a lot.
    pub fn like(&self, other: &Self) -> f32 {
        like(&self.0, &other.0)
    }
}

impl std::fmt::Debug for Meaning {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Meaning({:?}…)", &self.0[..4])
    }
}

/// The same for numbers that are kept somewhere else.
pub fn like(one: &[i8; NUMBERS], other: &[i8; NUMBERS]) -> f32 {
    let pairs = one.iter().zip(other);
    let sum: i32 = pairs.map(|(a, b)| i32::from(*a) * i32::from(*b)).sum();
    sum as f32 / (Meaning::LENGTH * Meaning::LENGTH)
}

/// Looks at photos. Without a model, it only pretends to.
pub struct Eye(Option<Session>);

impl Eye {
    /// `folder` has the files of [`PHOTOS`].
    pub fn open(folder: &Path, threads: usize) -> Result<Self> {
        if pretend::is_in(folder) {
            return Ok(Self(None));
        }
        Ok(Self(Some(runtime::open(&PHOTOS.path(folder), threads)?)))
    }

    /// Says what photos mean. They are squeezed into a square, which is what the
    /// model knows, so thumbnails are large enough.
    pub fn look(&mut self, photos: &[Pixels]) -> Result<Vec<Meaning>> {
        const PLANE: usize = SIDE * SIDE;
        let Some(model) = &mut self.0 else {
            return Ok(photos.iter().map(pretend::look).collect());
        };
        let mut input = vec![0.0; photos.len() * 3 * PLANE];
        for (photo, input) in photos.iter().zip(input.as_chunks_mut::<{ 3 * PLANE }>().0) {
            for (at, pixel) in picture::fit(photo, (SIDE, SIDE)).into_iter().enumerate() {
                for (color, value) in pixel.into_iter().enumerate() {
                    input[color * PLANE + at] = value / 127.5 - 1.0;
                }
            }
        }
        let input = Tensor::from_array(([photos.len(), 3, SIDE, SIDE], input))?;
        meanings(model, "pixel_values", input.into_dyn(), photos.len())
    }
}

/// Reads words. Without a model, it only pretends to.
pub struct Reader(Option<(Session, Tokenizer)>);

impl Reader {
    /// `folder` has the files of [`WORDS`].
    pub fn open(folder: &Path, threads: usize) -> Result<Self> {
        if pretend::is_in(folder) {
            return Ok(Self(None));
        }
        let [model, tokenizer] = WORDS;
        let tokenizer = runtime::tokenizer(&tokenizer.path(folder))?;
        let model = runtime::open(&model.path(folder), threads)?;
        Ok(Self(Some((model, tokenizer))))
    }

    /// Says what a phrase means, such as "two dogs on a beach".
    pub fn read(&mut self, words: &str) -> Result<Meaning> {
        // It was trained with photos and what's written about them.
        self.read_all(&format!("this is a photo of {}.", words.trim()))
    }

    /// The same for what could be written below a photo, as it is.
    pub fn read_all(&mut self, words: &str) -> Result<Meaning> {
        /// Ends every text, and fills up what's left after it.
        const END: i64 = 1;
        const NOTHING: i64 = 0;
        let Some((model, tokenizer)) = &mut self.0 else {
            return Ok(pretend::read(words));
        };
        let tokens = runtime::tokens(tokenizer, &words.to_lowercase())?.into_iter();
        let mut input: Vec<i64> = tokens.take(TOKENS - 1).chain([END]).collect();
        input.resize(TOKENS, NOTHING);
        let input = Tensor::from_array(([1, TOKENS], input))?;
        let all = meanings(model, "input_ids", input.into_dyn(), 1)?;
        all.first().copied().context("the model said nothing")
    }
}

fn meanings(
    model: &mut Session,
    name: &'static str,
    input: ort::value::DynValue,
    count: usize,
) -> Result<Vec<Meaning>> {
    let found = model.run(ort::inputs![name => input])?;
    let (_, numbers) = found["pooler_output"].try_extract_tensor::<f32>()?;
    ensure!(
        numbers.len() == count * NUMBERS,
        "the model said too little"
    );
    let photos = numbers.as_chunks::<NUMBERS>().0;
    photos.iter().map(|of| Meaning::new(of)).collect()
}
