//! The words that photos are found by, in memory. They're read from the catalog
//! before the first search, and again after something has changed.

use crate::{catalog::Catalog, photo_set::PhotoSet};
use anyhow::Result;
use memchr::memmem;
use std::collections::HashMap;

/// What comes after each text. It's in no name of a file.
const END: char = '\0';

pub struct Texts {
    /// That of the catalog when it was read.
    pub version: i64,
    /// What files are called, with their folders or as a service says.
    names: Lines,
    /// What a model says about photos. Each word has a space before it.
    captions: Lines,
    /// Each camera with its photos.
    cameras: Vec<(String, Vec<u32>)>,
}

/// Many texts in one piece, in lowercase, and the photo that each is about.
#[derive(Default)]
struct Lines {
    text: String,
    ends: Vec<usize>,
    photos: Vec<u32>,
}

impl Lines {
    fn push(&mut self, text: &str, photo: u32) {
        match text.is_ascii() {
            true => {
                let start = self.text.len();
                self.text.push_str(text);
                self.text[start..].make_ascii_lowercase();
            }
            false => self.text.push_str(&text.to_lowercase()),
        }
        self.text.push(END);
        self.ends.push(self.text.len());
        self.photos.push(photo);
    }

    /// Adds the photos of all texts that have this in them.
    fn find(&self, part: &str, found: &mut PhotoSet) {
        let finder = memmem::Finder::new(part.as_bytes());
        let (text, mut at, mut line) = (self.text.as_bytes(), 0, 0);
        while let Some(next) = finder.find(&text[at..]) {
            while self.ends[line] <= at + next {
                line += 1;
            }
            found.insert(self.photos[line]);
            // Once in each is enough.
            at = self.ends[line];
        }
    }
}

impl Texts {
    pub fn read(catalog: &Catalog, version: i64) -> Result<Self> {
        let (mut names, mut captions) = (Lines::default(), Lines::default());
        catalog.each_name(|name, photo| names.push(name, photo))?;
        catalog.each_caption(|text, tags, photo| {
            let words = format!(" {text} {tags}").replace('\n', " ");
            captions.push(&words, photo);
        })?;
        let mut cameras: HashMap<String, Vec<u32>> = HashMap::new();
        catalog.each_camera(|camera, photo| match cameras.get_mut(camera) {
            Some(photos) => photos.push(photo),
            None => _ = cameras.insert(camera.to_owned(), vec![photo]),
        })?;
        let cameras = cameras.into_iter();
        let cameras = cameras.map(|(camera, photos)| (camera.to_lowercase(), photos));
        Ok(Self {
            version,
            names,
            captions,
            cameras: cameras.collect(),
        })
    }

    /// Adds the photos with a word, in lowercase, in the name of a file, a folder or
    /// the camera, or in what a model says about them.
    pub fn find(&self, word: &str, found: &mut PhotoSet) {
        self.names.find(word, found);
        // Anywhere in it, "car" would find every scarf.
        self.captions.find(&format!(" {word}"), found);
        for (camera, photos) in &self.cameras {
            if camera.contains(word) {
                found.extend(photos.iter().copied());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_found_in_the_right_lines() {
        let mut lines = Lines::default();
        for (photo, text) in (10..).zip(["Trips/Ärger.JPG", "ab", "", "b.jpg.JPG", "trips"]) {
            lines.push(text, photo);
        }
        let found = |part: &str| {
            let mut found = PhotoSet::default();
            lines.find(part, &mut found);
            found.iter().collect::<Vec<_>>()
        };
        assert_eq!(found("trips"), [10, 14]);
        assert_eq!(found("ärger"), [10]);
        assert_eq!(found("jpg"), [10, 13]);
        assert_eq!(found("b"), [11, 13]);
        // Not from the end of one to the beginning of the next.
        assert!(found("abb").is_empty() && found("x").is_empty());
        let mut none = PhotoSet::default();
        Lines::default().find("a", &mut none);
        assert!(none.is_empty());
    }
}
