//! Describes a photo in a sentence and a few words.
//!
//! That's LFM3-VL-2B by Liquid AI: one part sees the photo, and one goes on with a
//! text, a piece of a word at a time.

use crate::{files::CAPTIONS, picture, pretend, runtime};
use anyhow::{Context as _, Result, anyhow, ensure};
use ort::{
    session::{Session, SessionInputValue},
    value::{DynValue, Tensor},
};
use pica_edit::Pixels;
use std::{borrow::Cow, path::Path};
use tokenizers::{DecodeOptions, Tokenizer};

const QUESTION: &str = "Return only JSON: {\"caption\": one short sentence saying what is in \
                        the photo, \"tags\": [5 different lowercase keywords]}";
/// Stands for a part of the photo.
const PHOTO: i64 = 125_030;
/// The model has said all it wanted to.
const END: i64 = 124_900;
/// How many numbers there are for each token.
const NUMBERS: usize = 2048;
/// It has said more than enough by then.
const LONGEST: usize = 110;
/// The longest side of a photo that it sees. It could take larger ones, and also a
/// lot longer.
pub const SIDE: u32 = 512;
/// No photo has fewer pixels.
const FEWEST: f64 = 65_536.0;
/// The photo is cut into squares, of which four become one token.
const PATCH: usize = 16;
const TOKEN: usize = 2 * PATCH;

/// What a photo shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Caption {
    pub text: String,
    pub tags: Vec<String>,
}

/// Describes photos. Without a model, it only pretends to.
pub struct Writer(Option<Parts>);

struct Parts {
    eye: Session,
    words: Session,
    model: Session,
    tokenizer: Tokenizer,
    /// What the model remembers from one word to the next: what that's called as it
    /// goes in and as it comes out, and its size before the first word.
    memory: Vec<(String, String, Vec<usize>)>,
}

impl Writer {
    /// `folder` has the files of [`CAPTIONS`].
    pub fn open(folder: &Path, threads: usize) -> Result<Self> {
        if pretend::is_in(folder) {
            return Ok(Self(None));
        }
        Ok(Self(Some(Parts::open(folder, threads)?)))
    }

    /// Takes a second or two. `go_on` is asked after every word.
    pub fn describe(&mut self, photo: &Pixels, go_on: impl Fn() -> bool) -> Result<Caption> {
        match &mut self.0 {
            Some(parts) => parts.describe(photo, go_on),
            None => Ok(pretend::describe(photo)),
        }
    }
}

impl Parts {
    fn open(folder: &Path, threads: usize) -> Result<Self> {
        let [eye, words, model, tokenizer, ..] = &CAPTIONS;
        let open = |file: &crate::files::File| runtime::open(&file.path(folder), threads);
        let tokenizer = runtime::tokenizer(&tokenizer.path(folder))?;
        let model = open(model)?;
        let memory = model.inputs().iter().filter_map(|input| {
            let name = input.name();
            let after = match name.strip_prefix("past_key_values") {
                Some(rest) => format!("present{rest}"),
                None => format!("present{}", name.strip_prefix("past")?),
            };
            let shape = input.dtype().tensor_shape()?;
            // How many photos, and how many words so far, isn't fixed.
            let known = |(at, size): (usize, &i64)| match at {
                0 => 1,
                _ => (*size).max(0) as usize,
            };
            let shape = shape.iter().enumerate().map(known).collect();
            Some((name.to_owned(), after, shape))
        });
        Ok(Self {
            memory: memory.collect(),
            eye: open(eye)?,
            words: open(words)?,
            model,
            tokenizer,
        })
    }

    fn describe(&mut self, photo: &Pixels, go_on: impl Fn() -> bool) -> Result<Caption> {
        let (seen, count) = self.see(photo)?;
        let before = runtime::tokens(
            &self.tokenizer,
            "<|startoftext|><|im_start|>user\n<|vision_start|>",
        )?;
        let after =
            format!("<|vision_end|>{QUESTION}<|im_end|>\n<|im_start|>assistant\n<think></think>");
        let mut tokens = before.clone();
        tokens.extend(std::iter::repeat_n(PHOTO, count));
        tokens.extend(runtime::tokens(&self.tokenizer, &after)?);
        let mut input = self.numbers(&tokens)?;
        input[before.len() * NUMBERS..][..seen.len()].copy_from_slice(&seen);

        let empty = |(before, _, shape): &(String, String, Vec<usize>)| -> Result<_> {
            // The runtime can't take nothing from here, but can make it itself.
            let memory = Tensor::<f32>::new(&Default::default(), shape.clone())?;
            Ok((before.clone(), memory.into_dyn()))
        };
        let mut memory: Vec<(String, DynValue)> =
            self.memory.iter().map(empty).collect::<Result<_>>()?;
        for (_, memory) in &mut memory {
            let (_, numbers) = memory.try_extract_tensor_mut::<f32>()?;
            numbers.fill(0.0);
        }
        let mut length = tokens.len();
        let mut said: Vec<u32> = Vec::new();
        while said.len() < LONGEST {
            ensure!(go_on(), "it was stopped");
            let new = input.len() / NUMBERS;
            let mut all: Vec<(Cow<str>, SessionInputValue)> = vec![
                (
                    "inputs_embeds".into(),
                    Tensor::from_array(([1, new, NUMBERS], input))?.into(),
                ),
                (
                    "attention_mask".into(),
                    Tensor::from_array(([1, length], vec![1i64; length]))?.into(),
                ),
                (
                    // Only what comes after the last word matters.
                    "num_logits_to_keep".into(),
                    Tensor::from_array(((), vec![1i64]))?.into(),
                ),
            ];
            all.extend(memory.into_iter().map(|(name, m)| (name.into(), m.into())));
            let mut found = self.model.run(all)?;
            let next = {
                let (_, chances) = found["logits"].try_extract_tensor::<f32>()?;
                let best = chances.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
                best.context("the model said nothing")?.0 as i64
            };
            if next == END {
                break;
            }
            said.push(next as u32);
            let remember = |(before, after, _): &(String, String, Vec<usize>)| {
                let memory = found.remove(after).context("the model forgot everything")?;
                Ok((before.clone(), memory))
            };
            memory = self.memory.iter().map(remember).collect::<Result<_>>()?;
            drop(found);
            length += 1;
            input = numbers(&mut self.words, &[next])?;
        }
        let said = self.tokenizer.decode(&said, &DecodeOptions::default());
        let said = said.map_err(|error| anyhow!("{error}"))?;
        read(&said).with_context(|| format!("the model said something else: {said}"))
    }

    fn numbers(&mut self, tokens: &[i64]) -> Result<Vec<f32>> {
        numbers(&mut self.words, tokens)
    }

    /// The photo as numbers that stand between those of words, and for how many.
    fn see(&mut self, photo: &Pixels) -> Result<(Vec<f32>, usize)> {
        let (width, height) = size(photo.width, photo.height);
        let pixels = picture::fit(photo, (width, height));
        let (across, down) = (width / PATCH, height / PATCH);
        let mut input = Vec::with_capacity(width * height * 6);
        for token in 0..across * down / 4 {
            let (left, top) = (token % (across / 2) * 2, token / (across / 2) * 2);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let first = (top + dy) * PATCH * width + (left + dx) * PATCH;
                for color in 0..3 {
                    // It knows videos, too. In a photo, nothing moves.
                    for _ in 0..2 {
                        for row in 0..PATCH {
                            let row = &pixels[first + row * width..][..PATCH];
                            input.extend(row.iter().map(|pixel| pixel[color] / 127.5 - 1.0));
                        }
                    }
                }
            }
        }
        let patches = Tensor::from_array(([across * down, 6 * PATCH * PATCH], input))?;
        let grid = Tensor::from_array(([1, 3], vec![1, down as i64, across as i64]))?;
        let found = self.eye.run(ort::inputs![
            "pixel_values" => patches,
            "image_grid_thw" => grid,
        ])?;
        let (_, seen) = found["image_features"].try_extract_tensor::<f32>()?;
        let count = across * down / 4;
        ensure!(seen.len() == count * NUMBERS, "the model saw too little");
        Ok((seen.to_vec(), count))
    }
}

fn numbers(words: &mut Session, tokens: &[i64]) -> Result<Vec<f32>> {
    let input = Tensor::from_array(([1, tokens.len()], tokens.to_vec()))?;
    let found = words.run(ort::inputs!["input_ids" => input])?;
    let (_, numbers) = found["inputs_embeds"].try_extract_tensor::<f32>()?;
    ensure!(numbers.len() == tokens.len() * NUMBERS, "a word is missing");
    Ok(numbers.to_vec())
}

/// The size that a photo is seen at: whole tokens, and not too few.
fn size(width: u32, height: u32) -> (usize, usize) {
    let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let scale = f64::from(SIDE) / width.max(height);
    let (width, height) = (width * scale, height * scale);
    let token = TOKEN as f64;
    let whole = |side: f64| ((side / token).round() as usize).max(1) * TOKEN;
    let (wide, high) = (whole(width), whole(height));
    if (wide * high) as f64 >= FEWEST {
        return (wide, high);
    }
    let scale = (FEWEST / (width * height)).sqrt();
    let whole = |side: f64| (side * scale / token).ceil() as usize * TOKEN;
    (whole(width), whole(height))
}

/// Gets the caption out of what the model said. It's asked for JSON, but may have
/// been cut off, or put something around it.
fn read(said: &str) -> Option<Caption> {
    let start = said.find('{')?;
    let whole = said.rfind('}').map(|end| &said[start..=end]);
    let whole = whole.and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok());
    // Everything between quotes, from the first word for it.
    let quoted = |after: &str| -> Vec<String> {
        let Some((_, rest)) = said.split_once(&format!("\"{after}\"")) else {
            return Vec::new();
        };
        let all = serde_json::Deserializer::from_str(rest.trim_start_matches([':', ' ', '[']));
        let mut all = all.into_iter::<String>();
        let mut found = Vec::new();
        let mut rest = rest.trim_start_matches([':', ' ', '[']);
        while let Some(Ok(text)) = all.next() {
            found.push(text);
            rest = rest[all.byte_offset()..].trim_start_matches([',', ' ']);
            all = serde_json::Deserializer::from_str(rest).into_iter::<String>();
        }
        found
    };
    let (text, tags) = match &whole {
        Some(json) => {
            let tags = json["tags"].as_array().into_iter().flatten();
            let tags = tags.filter_map(|tag| tag.as_str().map(str::to_owned));
            (json["caption"].as_str()?.to_owned(), tags.collect())
        }
        None => (quoted("caption").into_iter().next()?, quoted("tags")),
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim_end_matches('.');
    let mut letters = text.chars();
    let first = letters.next()?;
    let mut caption = Caption {
        text: first.to_uppercase().chain(letters).collect(),
        tags: Vec::new(),
    };
    for tag in tags {
        let tag = tag.replace('_', " ").to_lowercase();
        let tag = tag.split_whitespace().collect::<Vec<_>>().join(" ");
        let fits = !tag.is_empty() && tag.chars().count() <= 40 && caption.tags.len() < 6;
        if fits && !caption.tags.contains(&tag) {
            caption.tags.push(tag);
        }
    }
    Some(caption)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photos_are_cut_into_whole_tokens() {
        assert_eq!(size(4000, 3000), (512, 384));
        assert_eq!(size(3000, 4000), (384, 512));
        assert_eq!(size(100, 100), (512, 512));
        for (width, height) in [(8000, 1000), (1000, 12000), (512, 341), (1, 1)] {
            let (wide, high) = size(width, height);
            assert!(wide % TOKEN == 0 && high % TOKEN == 0);
            assert!((wide * high) as f64 >= FEWEST && wide * high < 400_000);
        }
    }

    #[test]
    fn captions_are_read_however_they_come() {
        let caption = |text: &str, tags: &[&str]| {
            Some(Caption {
                text: text.into(),
                tags: tags.iter().map(|tag| (*tag).into()).collect(),
            })
        };
        let said = r#"{"caption": "two dogs  playing in the snow.", "tags": ["Dog", "snow", "dog", "ice_cream"]}"#;
        let dogs = "Two dogs playing in the snow";
        assert_eq!(read(said), caption(dogs, &["dog", "snow", "ice cream"]));
        let fenced = format!("```json\n{said}\n```");
        assert_eq!(read(&fenced), read(said));
        // It ran out of words.
        let cut = r#"{"caption": "A \"boat\" at sea", "tags": ["boat", "sea", "wa"#;
        assert_eq!(read(cut), caption("A \"boat\" at sea", &["boat", "sea"]));
        let early = r#"{"caption": "A boat at"#;
        assert_eq!(read(early), None);
        // Something that isn't a word.
        let odd = r#"{"caption": "Élan", "tags": [5, "elk"]}"#;
        assert_eq!(read(odd), caption("Élan", &["elk"]));
        assert_eq!(read("I can't do that"), None);
        assert_eq!(read(r#"{"caption": "", "tags": []}"#), None);
    }
}
