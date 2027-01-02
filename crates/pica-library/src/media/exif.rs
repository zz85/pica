//! What cameras write about a photo. It's laid out like a TIFF file: lists of entries
//! with a number each, which say where their values are.
//!
//! Most files with sensor data are made the same way, see `raw.rs`.

use crate::dates;
use anyhow::{Result, ensure};
use std::ops::Range;

const MAKE: u16 = 0x10f;
const MODEL: u16 = 0x110;
pub const ORIENTATION: u16 = 0x112;
/// Leads to a list of what's about taking the photo.
const DETAILS: u16 = 0x8769;
/// Leads to one of where that was.
const PLACE: u16 = 0x8825;
/// In the camera maker's own words.
const NOTE: u16 = 0x927c;
/// How each kind of camera tells its color space, among the details.
const RELATED: u16 = 0xa005;

pub struct Exif {
    bytes: Vec<u8>,
    /// Whether the largest part of a number comes first.
    big: bool,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub tag: u16,
    kind: u16,
    count: usize,
    pub value: Range<usize>,
}

/// An entry to write: tag, kind, how many, and the value.
type Said = (u16, u16, usize, Vec<u8>);

/// What it says, as far as anybody here wants to know.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub taken: Option<i64>,
    pub zone: Option<i32>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub exposure: Option<f64>,
    pub aperture: Option<f64>,
    pub iso: Option<i64>,
    pub focal_length: Option<f64>,
    /// How to turn it upright: from 1, which means that it is already, to 8.
    pub orientation: u32,
    /// What a Live Photo has in common with its clip.
    pub pairing: Option<String>,
    /// Its colors are in the space of Adobe RGB, if nothing else says what they are.
    pub is_adobe: bool,
}

fn bytes_of(kind: u16) -> usize {
    match kind {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 => 8,
        _ => 0,
    }
}

impl Exif {
    /// The name in front is only there in some files.
    pub fn new(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"Exif\0\0").unwrap_or(bytes);
        let big = match bytes.get(..4)? {
            b"MM\0\x2a" => true,
            b"II\x2a\0" => false,
            _ => return None,
        };
        let bytes = bytes.to_vec();
        Some(Self { bytes, big })
    }

    fn short(&self, at: usize) -> Option<u16> {
        let bytes = *self.bytes.get(at..)?.first_chunk()?;
        Some(match self.big {
            true => u16::from_be_bytes(bytes),
            false => u16::from_le_bytes(bytes),
        })
    }

    fn long(&self, at: usize) -> Option<u32> {
        let bytes = *self.bytes.get(at..)?.first_chunk()?;
        Some(match self.big {
            true => u32::from_be_bytes(bytes),
            false => u32::from_le_bytes(bytes),
        })
    }

    /// The entries of a list, as far as they're inside. `base` is what places are
    /// counted from.
    pub fn list(&self, at: usize, base: usize) -> Vec<Entry> {
        let mut all = self.list_all(at, base);
        all.retain(|entry| entry.value.end <= self.bytes.len());
        all
    }

    /// The same, with those whose values come later in the file than there are bytes.
    pub fn list_all(&self, at: usize, base: usize) -> Vec<Entry> {
        let count = self.short(at).unwrap_or(0) as usize;
        let one = |number: usize| {
            let at = at + 2 + number * 12;
            let (tag, kind) = (self.short(at)?, self.short(at + 2)?);
            let count = self.long(at + 4)? as usize;
            let size = count.checked_mul(bytes_of(kind))?;
            let start = match size {
                0..=4 => at + 8,
                _ => base.checked_add(self.long(at + 8)? as usize)?,
            };
            let value = start..start.checked_add(size)?;
            (size > 0).then_some(Entry {
                tag,
                kind,
                count,
                value,
            })
        };
        (0..count).filter_map(one).collect()
    }

    fn first(&self) -> Vec<Entry> {
        self.start().map_or(Vec::new(), |at| self.list(at, 0))
    }

    /// Where the first list is.
    pub fn start(&self) -> Option<usize> {
        self.long(4).map(|at| at as usize)
    }

    /// Where the list after this one is, if there's one.
    pub fn next(&self, at: usize) -> Option<usize> {
        let count = self.short(at)? as usize;
        let next = self.long(at + 2 + count * 12)? as usize;
        (next > 0).then_some(next)
    }

    /// A list that an entry leads to.
    fn below(&self, list: &[Entry], tag: u16) -> Vec<Entry> {
        let at = self.number(list, tag).filter(|at| *at >= 8.0);
        at.map_or(Vec::new(), |at| self.list(at as usize, 0))
    }

    fn text(&self, list: &[Entry], tag: u16) -> Option<String> {
        let entry = list.iter().find(|e| e.tag == tag && e.kind == 2)?;
        let bytes = &self.bytes[entry.value.clone()];
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        let text = String::from_utf8_lossy(&bytes[..end]).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    pub fn numbers(&self, entry: &Entry) -> Vec<f64> {
        self.first_numbers(entry, 64)
    }

    /// Even if there are a lot of them.
    pub fn all_numbers(&self, entry: &Entry) -> Vec<f64> {
        self.first_numbers(entry, usize::MAX)
    }

    pub fn bytes_of(&self, entry: &Entry) -> &[u8] {
        self.bytes.get(entry.value.clone()).unwrap_or_default()
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn is_big(&self) -> bool {
        self.big
    }

    fn first_numbers(&self, entry: &Entry, most: usize) -> Vec<f64> {
        let size = bytes_of(entry.kind);
        let signed = |at| self.long(at).map(|n| f64::from(n as i32));
        let one = |number: usize| {
            let at = entry.value.start + number * size;
            Some(match entry.kind {
                1 | 7 => f64::from(*self.bytes.get(at)?),
                3 => f64::from(self.short(at)?),
                4 | 13 => f64::from(self.long(at)?),
                5 => f64::from(self.long(at)?) / f64::from(self.long(at + 4)?),
                9 => signed(at)?,
                10 => signed(at)? / signed(at + 4)?,
                _ => return None,
            })
        };
        (0..entry.count.min(most)).map_while(one).collect()
    }

    pub fn number(&self, list: &[Entry], tag: u16) -> Option<f64> {
        let entry = list.iter().find(|e| e.tag == tag)?;
        let first = self.numbers(entry).first().copied();
        first.filter(|n| n.is_finite())
    }

    pub fn about(&self) -> About {
        let first = self.first();
        let details = self.below(&first, DETAILS);
        let place = self.below(&first, PLACE);

        let (mut taken, mut zone) = (None, None);
        // When it was taken, and otherwise when it was turned into a file.
        for (date, fraction, offset) in [(0x9003, 0x9291, 0x9011), (0x9004, 0x9292, 0x9012)] {
            let fraction = self.text(&details, fraction);
            let date = self.text(&details, date);
            taken = date.and_then(|d| dates::from_exif(&d, fraction.as_deref()));
            if taken.is_some() {
                let offset = self.text(&details, offset);
                zone = offset.and_then(|z| dates::zone(&z));
                break;
            }
        }
        // Degrees, minutes and seconds.
        let degrees = |value: u16, side: u16, negative: &str, limit: f64| {
            let entry = place.iter().find(|e| e.tag == value)?;
            let parts = self.numbers(entry);
            let all = parts.iter().zip([1.0, 60.0, 3600.0]);
            // Those that aren't known are sometimes zero of zero.
            let sum: f64 = all.map(|(n, part)| n / part).filter(|n| !n.is_nan()).sum();
            let known = parts.first().is_some_and(|n| n.is_finite());
            let is_negative = self.text(&place, side).as_deref() == Some(negative);
            let sum = if is_negative { -sum } else { sum };
            (known && sum.abs() <= limit).then_some(sum)
        };
        let latitude = degrees(2, 1, "S", 90.0);
        let longitude = degrees(4, 3, "W", 180.0);
        let orientation = self.number(&first, ORIENTATION).unwrap_or(1.0) as u32;
        let related = self.below(&details, RELATED);
        About {
            make: self.text(&first, MAKE),
            model: self.text(&first, MODEL),
            lens: self.text(&details, 0xa434),
            taken,
            zone,
            latitude,
            longitude,
            exposure: self.number(&details, 0x829a),
            aperture: self.number(&details, 0x829d),
            iso: self.number(&details, 0x8827).map(|iso| iso as i64),
            focal_length: self.number(&details, 0x920a),
            orientation: match orientation {
                1..=8 => orientation,
                _ => 1,
            },
            pairing: self.pairing(&details),
            is_adobe: self.text(&related, 1).as_deref() == Some("R03"),
        }
    }

    /// Apple's own list starts after a name, and counts places from that name on.
    fn pairing(&self, details: &[Entry]) -> Option<String> {
        const HEAD: &[u8] = b"Apple iOS\0\0\x01MM";
        let note = details.iter().find(|e| e.tag == NOTE)?;
        let start = note.value.start;
        let inside = &self.bytes[note.value.clone()];
        if !inside.starts_with(HEAD) {
            return None;
        }
        let note = Self {
            bytes: self.bytes.clone(),
            big: true,
        };
        let text = note.text(&note.list(start + HEAD.len(), start), 0x11)?;
        (text.len() >= 16).then_some(text)
    }

    /// Puts together what Canon has in a file of its own each: about the camera, the photo,
    /// and the place.
    pub fn joined(top: &Self, middle: &Self, bottom: Option<&Self>) -> Vec<u8> {
        let all = |part: &Self, tags: &dyn Fn(u16) -> bool| -> Vec<Said> {
            let list = part.first();
            let list = list.iter().filter(|e| tags(e.tag) && e.tag != NOTE);
            part.said(list)
        };
        let leads = |tag| tag != DETAILS && tag != PLACE;
        let bottom = bottom.filter(|bottom| bottom.big == top.big);
        top.written(
            all(top, &leads),
            all(middle, &leads),
            bottom.map_or(Vec::new(), |bottom| all(bottom, &|_| true)),
        )
    }

    fn said<'a>(&self, list: impl Iterator<Item = &'a Entry>) -> Vec<Said> {
        list.map(|e| (e.tag, e.kind, e.count, self.bytes[e.value.clone()].to_vec()))
            .collect()
    }

    fn as_long(&self, n: u32) -> Vec<u8> {
        match self.big {
            true => n.to_be_bytes().to_vec(),
            false => n.to_le_bytes().to_vec(),
        }
    }

    fn as_short(&self, n: u16) -> Vec<u8> {
        match self.big {
            true => n.to_be_bytes().to_vec(),
            false => n.to_le_bytes().to_vec(),
        }
    }

    /// Lists one after the other, each with its values behind it.
    fn written(&self, mut top: Vec<Said>, middle: Vec<Said>, bottom: Vec<Said>) -> Vec<u8> {
        let length = |list: &[Said], more: usize| {
            let far = list.iter().map(|e| e.3.len()).filter(|size| *size > 4);
            2 + (list.len() + more) * 12
                + 4
                + far.map(|size| size.next_multiple_of(2)).sum::<usize>()
        };
        let leads = 1 + usize::from(!bottom.is_empty());
        let middle_at = 8 + length(&top, leads);
        let bottom_at = middle_at + length(&middle, 0);
        top.push((DETAILS, 4, 1, self.as_long(middle_at as u32)));
        if !bottom.is_empty() {
            top.push((PLACE, 4, 1, self.as_long(bottom_at as u32)));
        }
        let mut out = match self.big {
            true => b"MM\0\x2a".to_vec(),
            false => b"II\x2a\0".to_vec(),
        };
        out.extend(self.as_long(8));
        for (number, mut list) in [top, middle, bottom].into_iter().enumerate() {
            if number == 2 && list.is_empty() {
                continue;
            }
            list.sort_by_key(|entry| entry.0);
            let mut far = Vec::new();
            let values = out.len() + 2 + list.len() * 12 + 4;
            out.extend(self.as_short(list.len() as u16));
            for (tag, kind, count, mut value) in list {
                out.extend(self.as_short(tag));
                out.extend(self.as_short(kind));
                out.extend(self.as_long(count as u32));
                if value.len() <= 4 {
                    value.resize(4, 0);
                    out.extend(value);
                } else {
                    out.extend(self.as_long((values + far.len()) as u32));
                    far.extend(value);
                    far.resize(far.len().next_multiple_of(2), 0);
                }
            }
            out.extend([0; 4]);
            out.extend(far);
        }
        out
    }

    /// The same for a copy of the photo that's upright and has this size, in a new list.
    /// Leaves out what wouldn't be true any more, such as the small picture in it, and
    /// where it was taken unless that's wanted.
    pub fn for_copy(&self, size: (u32, u32), with_place: bool) -> Result<Vec<u8>> {
        // Where else pictures are in the file, and how they're stored there.
        const PICTURES: [Range<u16>; 5] = [
            0xfe..0x10e,
            0x111..0x11a,
            0x11c..0x128,
            0x13c..0x213,
            0x828d..0x8298,
        ];
        let first = self.first();
        let details = self.below(&first, DETAILS);
        let place = self.below(&first, PLACE);

        let keep = |entry: &&Entry| {
            let tag = entry.tag;
            let own = [ORIENTATION, DETAILS, PLACE, RELATED, 0xa002, 0xa003];
            // Others count places from the start of the file, and that's not here.
            let inside = &self.bytes[entry.value.clone()];
            let movable = tag != NOTE || inside.starts_with(b"Apple iOS\0");
            !own.contains(&tag) && movable && !PICTURES.iter().any(|range| range.contains(&tag))
                // Lightroom's, which also say where it was.
                && !matches!(tag, 0x2bc | 0x83bb | 0x8649 | 0xc4a5)
                && tag < 0xc000
        };
        let copied = |list: &[Entry]| self.said(list.iter().filter(keep));
        let (mut top, mut middle) = (copied(&first), copied(&details));
        // Those of Panasonic's sensors.
        top.retain(|entry| entry.0 >= PICTURES[0].start);
        let bottom = if with_place { copied(&place) } else { vec![] };
        top.push((ORIENTATION, 3, 1, self.as_short(1)));
        middle.push((0xa002, 4, 1, self.as_long(size.0)));
        middle.push((0xa003, 4, 1, self.as_long(size.1)));
        let out = self.written(top, middle, bottom);
        // There's no more room in a JPEG.
        ensure!(out.len() < 65_500, "the camera wrote too much about it");
        Ok(out)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Tag, kind, how many, and the value.
    pub type Entry<'a> = (u16, u16, u32, &'a [u8]);

    /// Lists with these entries.
    pub fn exif(big: bool, lists: [&[Entry]; 3]) -> Vec<u8> {
        let number = |n: u32| match big {
            true => n.to_be_bytes(),
            false => n.to_le_bytes(),
        };
        let short = |n: u16| match big {
            true => n.to_be_bytes(),
            false => n.to_le_bytes(),
        };
        let mut out = if big { b"MM\0\x2a" } else { b"II\x2a\0" }.to_vec();
        out.extend(number(8));
        let mut leads = Vec::new();
        for (at, list) in lists.iter().enumerate() {
            let more = if at == 0 { 2 } else { 0 };
            out.extend(short((list.len() + more) as u16));
            let mut far = Vec::new();
            let values = out.len() + (list.len() + more) * 12 + 4;
            for (tag, kind, count, value) in *list {
                out.extend([short(*tag), short(*kind)].concat());
                out.extend(number(*count));
                let mut value = value.to_vec();
                if value.len() > 4 {
                    out.extend(number((values + far.len()) as u32));
                    far.extend(value);
                } else {
                    value.resize(4, 0);
                    out.extend(value);
                }
            }
            for tag in [DETAILS, PLACE].iter().take(more) {
                out.extend([short(*tag), short(4)].concat());
                out.extend(number(1));
                leads.push(out.len());
                out.extend([0; 4]);
            }
            out.extend([0; 4]);
            out.extend(far);
            if let Some(lead) = leads.get(at) {
                let next = number(out.len() as u32);
                out[*lead..lead + 4].copy_from_slice(&next);
            }
        }
        out
    }

    fn parts(big: bool, all: &[(u32, u32)]) -> Vec<u8> {
        let numbers = all.iter().flat_map(|(a, b)| [*a, *b]);
        let bytes = numbers.flat_map(|n| match big {
            true => n.to_be_bytes(),
            false => n.to_le_bytes(),
        });
        bytes.collect()
    }

    const PLACE_NUMBERS: [(u32, u32); 3] = [(59, 1), (54, 1), (3600, 100)];

    fn example(big: bool) -> Vec<u8> {
        let six = if big { [0, 6] } else { [6, 0] };
        let iso = if big { [1, 144] } else { [144, 1] };
        let place = parts(big, &PLACE_NUMBERS);
        let east = parts(big, &[(10, 1), (30, 1), (0, 0)]);
        exif(
            big,
            [
                &[
                    (MAKE, 2, 6, b"Canon\0"),
                    (MODEL, 2, 9, b"EOS R5  \0"),
                    (ORIENTATION, 3, 1, &six),
                    (0x201, 4, 1, &[9; 4]),
                ],
                &[
                    (0x829a, 5, 1, &parts(big, &[(1, 250)])),
                    (0x8827, 3, 1, &iso),
                    (0x9003, 2, 20, b"2026:07:04 12:30:15\0"),
                    (0x9011, 2, 7, b"+02:00\0"),
                    (0x9291, 2, 3, b"25\0"),
                    (NOTE, 7, 8, b"Canon's!"),
                    (0xa434, 2, 9, b"RF 50 mm\0"),
                ],
                &[
                    (1, 2, 2, b"S\0"),
                    (2, 5, 3, &place),
                    (3, 2, 2, b"E\0"),
                    (4, 5, 3, &east),
                ],
            ],
        )
    }

    /// What a camera could say about a photo.
    #[cfg(target_os = "macos")]
    pub fn of_a_camera() -> Vec<u8> {
        example(true)
    }

    #[test]
    fn what_a_camera_says_is_read_and_copied() {
        for big in [true, false] {
            let bytes = example(big);
            let place = parts(big, &PLACE_NUMBERS);
            let exif = Exif::new(&[b"Exif\0\0", &bytes[..]].concat()).unwrap();
            let about = exif.about();
            assert_eq!(about.make.as_deref(), Some("Canon"));
            assert_eq!(about.model.as_deref(), Some("EOS R5"));
            assert_eq!(about.lens.as_deref(), Some("RF 50 mm"));
            assert_eq!((about.exposure, about.iso), (Some(1.0 / 250.0), Some(400)));
            assert_eq!((about.orientation, about.zone), (6, Some(120)));
            let taken = dates::from_exif("2026:07:04 12:30:15", Some("25"));
            assert!(taken.is_some() && about.taken == taken);
            assert!((about.latitude.unwrap() + 59.91).abs() < 1e-9);
            assert!((about.longitude.unwrap() - 10.5).abs() < 1e-9);

            let copy = exif.for_copy((800, 600), true).unwrap();
            let copied = Exif::new(&copy).unwrap();
            let upright = About {
                orientation: 1,
                ..about.clone()
            };
            assert_eq!(copied.about(), upright);
            assert!(!copy.windows(8).any(|part| part == b"Canon's!"));
            let details = copied.below(&copied.first(), DETAILS);
            assert_eq!(copied.number(&details, 0xa002), Some(800.0));
            assert_eq!(copied.number(&copied.first(), 0x201), None);

            // Nothing of the place is left anywhere.
            let copy = exif.for_copy((800, 600), false).unwrap();
            let nowhere = About {
                latitude: None,
                longitude: None,
                ..upright
            };
            assert_eq!(Exif::new(&copy).unwrap().about(), nowhere);
            assert!(!copy.windows(place.len()).any(|part| part == place));
        }
    }

    #[test]
    fn damaged_ones_say_less() {
        assert!(Exif::new(b"").is_none() && Exif::new(b"not one at all").is_none());
        let bytes = exif(true, [&[(MAKE, 2, 6, b"Canon\0")], &[], &[]]);
        for end in 4..bytes.len() {
            Exif::new(&bytes[..end]).unwrap().about();
        }
        // One that leads to itself, and one with far too many entries.
        let mut round = bytes.clone();
        round[8 + 2 + 12 + 8..][..4].copy_from_slice(&8u32.to_be_bytes());
        Exif::new(&round).unwrap().about();
        let mut many = bytes;
        many[8..10].copy_from_slice(&[255, 255]);
        assert_eq!(Exif::new(&many).unwrap().about().make.unwrap(), "Canon");
    }
}
