//! What's written in the files of phones and cameras next to the pictures and the sound of a
//! video: when and where it was made, how it has to be turned, and what its colors mean.
//! Those are MP4, MOV and their relatives, which are boxes in boxes.

use crate::system::read_at;
use anyhow::{Context, Result, ensure};
use pica_edit::elsewhere::Colors;
use std::{fs::File, path::Path};

/// Nothing says more than that about hours of video.
const MOST: u64 = 256 << 20;
/// Seconds from 1904, where these files begin to count, to 1970.
const TO_1970: i64 = 2_082_844_800;

#[derive(Debug, Default)]
pub struct Movie {
    /// How large it is to be shown.
    pub size: Option<(u32, u32)>,
    /// How often its pictures have to be turned to the right by a quarter.
    pub turns: u8,
    /// None if it doesn't say, such as those that were written bit by bit.
    pub seconds: Option<f64>,
    /// In milliseconds from 1970, in the world's time.
    pub made: Option<i64>,
    /// Names and texts, with the names that macOS has for them.
    pub says: Vec<(String, String)>,
    pub colors: Option<Colors>,
    /// More than 8 bits for each color.
    pub deep: bool,
}

/// A box, and what comes after it.
struct Part<'a> {
    name: [u8; 4],
    inside: &'a [u8],
}

/// The boxes in some bytes. Ends at the first that's damaged.
fn parts(mut bytes: &[u8]) -> impl Iterator<Item = Part<'_>> {
    std::iter::from_fn(move || {
        let (size, name) = (number(bytes, 0, 4)?, bytes.get(4..8)?.try_into().ok()?);
        let (from, to) = match size {
            0 => (8, bytes.len()),
            1 => (16, number(bytes, 8, 8)?.try_into().ok()?),
            size => (8, size as usize),
        };
        let inside = bytes.get(from..to)?;
        bytes = &bytes[to..];
        Some(Part { name, inside })
    })
}

fn find<'a>(bytes: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(bytes, |bytes, name| {
        parts(bytes)
            .find(|part| part.name == **name)
            .map(|part| part.inside)
    })
}

/// A number of up to 8 bytes.
fn number(bytes: &[u8], at: usize, size: usize) -> Option<u64> {
    let bytes = bytes.get(at..at.checked_add(size)?)?;
    Some(bytes.iter().fold(0, |sum, &byte| sum << 8 | byte as u64))
}

impl Movie {
    /// Reads what there is, which is nothing if it's some other kind of file.
    pub fn read(path: &Path) -> Result<Option<Self>> {
        let file = File::open(path)?;
        let (mut at, all) = (0, file.metadata()?.len());
        while at + 16 <= all {
            let mut head = [0; 16];
            read_at(&file, &mut head, at)?;
            let (from, size) = match number(&head, 0, 4).unwrap_or(0) {
                0 => (8, all - at),
                1 => (16, number(&head, 8, 8).unwrap_or(0)),
                size => (8, size),
            };
            if size < from || !head[4..8].iter().all(|c| (b' '..=b'~').contains(c)) {
                break;
            }
            if &head[4..8] == b"moov" {
                let size = (size - from).min(all - at - from);
                ensure!(size <= MOST, "it's damaged");
                let mut about = vec![0; size as usize];
                read_at(&file, &mut about, at + from)?;
                return Ok(Self::new(&about));
            }
            let Some(next) = at.checked_add(size) else {
                break;
            };
            at = next;
        }
        Ok(None)
    }

    fn new(about: &[u8]) -> Option<Self> {
        let mut movie = Self::default();
        let head = find(about, &[b"mvhd"])?;
        // Times have twice the room in newer ones.
        let wide = head.first() == Some(&1);
        let at = |narrow, large| if wide { (large, 8) } else { (narrow, 4) };
        let (made, scale, length) = (at(4, 4), at(12, 20), at(16, 24));
        let made = number(head, made.0, made.1).filter(|&made| made > 0);
        movie.made = made.and_then(|made| {
            i64::try_from(made)
                .ok()?
                .checked_sub(TO_1970)?
                .checked_mul(1000)
        });
        let scale = number(head, scale.0, 4).filter(|&scale| scale > 0)? as f64;
        let length = number(head, length.0, length.1);
        let pieces = find(about, &[b"mvex", b"mehd"]).and_then(|head| {
            let size = if head.first() == Some(&1) { 8 } else { 4 };
            number(head, 4, size)
        });
        // All of the bits mean that nobody knows.
        let known = |&length: &u64| length > 0 && length != u32::MAX as u64 && length < 1 << 62;
        let length = length.filter(known).or(pieces.filter(known));
        movie.seconds = length.map(|length| length as f64 / scale);

        let mut tracks = parts(about).filter(|part| &part.name == b"trak");
        let pictures = tracks.find(|track| {
            let kind = find(track.inside, &[b"mdia", b"hdlr"]);
            kind.and_then(|kind| kind.get(8..12)) == Some(b"vide")
        });
        if let Some(track) = pictures {
            movie.look_at(track.inside);
        }
        if let Some(says) = find(about, &[b"udta"]) {
            for part in parts(says).filter(|part| part.name[0] == 0xa9) {
                let length = number(part.inside, 0, 2).unwrap_or(0) as usize;
                let text = part.inside.get(4..4 + length);
                let text = text.and_then(|text| std::str::from_utf8(text).ok());
                let name = String::from_utf8_lossy(&part.name[1..]);
                movie
                    .says
                    .extend(text.map(|text| (format!("udta/%A9{name}"), text.to_owned())));
            }
        }
        if let Some(says) = find(about, &[b"meta"]) {
            movie.listen(says);
        }
        Some(movie)
    }

    fn look_at(&mut self, track: &[u8]) {
        if let Some(head) = find(track, &[b"tkhd"]) {
            let at = if head.first() == Some(&1) { 52 } else { 40 };
            let side = |at| number(head, at, 4).map(|side| (side as f64 / 65_536.0).round() as u32);
            let turn = |at| number(head, at, 4).map_or(0, |turn| (turn as u32 as i32).signum());
            self.turns = match (turn(at), turn(at + 4)) {
                (0, 1) => 1,
                (-1, 0) => 2,
                (0, -1) => 3,
                _ => 0,
            };
            let size = side(at + 36).zip(side(at + 40));
            let size = size.filter(|size| size.0 > 0 && size.1 > 0);
            self.size = size.map(|(width, height)| match self.turns % 2 {
                0 => (width, height),
                _ => (height, width),
            });
        }
        // How it's compressed: a list, of which all that matters is the first.
        let kinds = find(track, &[b"mdia", b"minf", b"stbl", b"stsd"]);
        let Some(kind) = kinds.and_then(|kinds| parts(kinds.get(8..)?).next()) else {
            return;
        };
        let more = kind.inside.get(78..).unwrap_or_default();
        if let Some(colors) = find(more, &[b"colr"])
            && (colors.starts_with(b"nclx") || colors.starts_with(b"nclc"))
            && let Some(all) = number(colors, 4, 6)
        {
            self.colors = Some(Colors {
                primaries: (all >> 32) as u8,
                curve: (all >> 16) as u8,
                matrix: all as u8,
                full: &colors[..4] == b"nclx" && colors.get(10).is_some_and(|full| full >> 7 == 1),
            });
        }
        // H.265 says so itself. Of the others, those that have more can't be played anyway.
        let bits = find(more, &[b"hvcC"]).and_then(|about| about.get(17));
        self.deep = bits.is_some_and(|bits| bits & 7 > 0);
    }

    /// Reads what's said the way Apple does it: a list of names, and one of what they are.
    fn listen(&mut self, says: &[u8]) {
        // In files that aren't from Apple, there's a version in front.
        let plain = says.get(4..8) == Some(b"hdlr");
        let says = if plain {
            says
        } else {
            says.get(4..).unwrap_or_default()
        };
        let Some((names, values)) = find(says, &[b"keys"]).zip(find(says, &[b"ilst"])) else {
            return;
        };
        let names: Vec<_> = parts(names.get(8..).unwrap_or_default()).collect();
        for value in parts(values) {
            let at = (u32::from_be_bytes(value.name) as usize).checked_sub(1);
            let name = at.and_then(|at| names.get(at));
            let data = find(value.inside, &[b"data"]);
            // Only texts.
            let data = data.filter(|data| number(data, 0, 4) == Some(1));
            let text = data.and_then(|data| std::str::from_utf8(data.get(8..)?).ok());
            if let Some((name, text)) = name.zip(text) {
                let kind = String::from_utf8_lossy(&name.name);
                let name = String::from_utf8_lossy(name.inside);
                self.says.push((format!("{kind}/{name}"), text.to_owned()));
            }
        }
    }

    /// For those whose size is only known from elsewhere.
    pub fn of(path: &Path) -> Result<Self> {
        Ok(Self::read(path)
            .context("it can't be read")?
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(name: &[u8], inside: &[&[u8]]) -> Vec<u8> {
        let inside = inside.concat();
        let size = (inside.len() as u32 + 8).to_be_bytes();
        [&size[..], name, &inside].concat()
    }

    /// The way an Android phone would write one: filmed upright, in HDR, and its length is
    /// only known from its pieces.
    fn android() -> Vec<u8> {
        let times = [
            [0; 4],
            (TO_1970 as u32 + 1_700_000_000).to_be_bytes(),
            [0; 4],
            1000u32.to_be_bytes(),
            [0; 4],
        ];
        let matrix = [0i32, 1 << 16, 0, -(1 << 16), 0, 0, 0, 0, 1 << 30];
        let matrix = matrix.map(i32::to_be_bytes).concat();
        let size = [1920u32 << 16, 1080 << 16].map(u32::to_be_bytes).concat();
        let colors = [&b"nclx"[..], &[0, 9, 0, 18, 0, 9, 0x80]].concat();
        let mut bits = [0; 23];
        bits[17] = 0xfa;
        let kind = part(
            b"hvc1",
            &[
                &[0; 78],
                &part(b"hvcC", &[&bits]),
                &part(b"colr", &[&colors]),
            ],
        );
        let list = part(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1], &kind]);
        let track = |handler: &[u8], head: &[u8], list: &[u8]| {
            let handler = part(b"hdlr", &[&[0; 8], handler, &[0; 13]]);
            let inside = part(b"minf", &[&part(b"stbl", &[list])]);
            let media = part(b"mdia", &[&handler, &inside]);
            part(b"trak", &[&part(b"tkhd", &[head]), &media])
        };
        let sound = track(b"soun", &[0; 84], &[]);
        let pictures = track(b"vide", &[&[0; 40][..], &matrix, &size].concat(), &list);
        let pieces = part(
            b"mvex",
            &[&part(b"mehd", &[&[0; 4], &2500u32.to_be_bytes()])],
        );
        let place = b"+35.6586+139.7454/";
        let place = part(b"\xa9xyz", &[&[0, 18, 0x15, 0xc7], place]);
        let names = part(b"mdta", &[b"com.android.model"]);
        let names = part(b"keys", &[&[0, 0, 0, 0, 0, 0, 0, 1], &names]);
        let value = part(b"data", &[&[0, 0, 0, 1, 0, 0, 0, 0], b"Pixel 9"]);
        let values = part(b"ilst", &[&part(&[0, 0, 0, 1], &[&value])]);
        let handler = part(b"hdlr", &[&[0; 25]]);
        let says = part(b"meta", &[&[0; 4], &handler, &names, &values]);
        part(
            b"moov",
            &[
                &part(b"mvhd", &[&times.concat(), &[0; 80]]),
                &sound,
                &pictures,
                &pieces,
                &part(b"udta", &[&place]),
                &says,
            ],
        )
    }

    fn read(bytes: &[u8]) -> Option<Movie> {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.mp4");
        std::fs::write(&path, bytes).unwrap();
        Movie::read(&path).unwrap()
    }

    #[test]
    fn what_a_phone_writes_is_understood() {
        // What's filmed comes first, with a size that could be larger than 4 GB.
        let mut film = 1u32.to_be_bytes().to_vec();
        film.extend(b"mdat");
        film.extend(1016u64.to_be_bytes());
        film.extend([7; 1000]);
        let all = [part(b"ftyp", &[b"mp42", &[0; 4]]), film, android()].concat();
        let movie = read(&all).unwrap();
        assert_eq!((movie.size, movie.turns), (Some((1080, 1920)), 1));
        assert_eq!(movie.seconds, Some(2.5));
        assert_eq!(movie.made, Some(1_700_000_000_000));
        let colors = movie.colors.unwrap();
        assert_eq!((colors.primaries, colors.curve, colors.matrix), (9, 18, 9));
        assert!(colors.full && movie.deep);
        let says = [
            ("udta/%A9xyz", "+35.6586+139.7454/"),
            ("mdta/com.android.model", "Pixel 9"),
        ];
        assert_eq!(movie.says, says.map(|(a, b)| (a.to_owned(), b.to_owned())));
    }

    #[test]
    fn what_is_damaged_does_no_harm() {
        assert!(read(b"once upon a time, there was a video").is_none());
        assert!(read(b"").is_none());
        let whole = android();
        for end in (0..whole.len()).step_by(3) {
            read(&whole[..end]);
        }
        // Every number could be anything.
        for at in 0..whole.len() {
            for value in [0, 1, 0x7f, 0xff] {
                let mut wrong = whole.clone();
                wrong[at] = value;
                read(&wrong);
            }
        }
    }
}
