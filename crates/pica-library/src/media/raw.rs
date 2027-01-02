//! Finds the picture that cameras put into files with undeveloped sensor data. It's what
//! the photo looked like on the camera, and nothing is developed here.

use super::exif::Exif;
use anyhow::{Context, Result, ensure};
use std::{collections::HashSet, fs::File, ops::Range, path::Path};

/// Everything that says where something is comes early in these files, and the rest isn't
/// needed. Most of it is what the sensor saw.
const HEAD: u64 = 1 << 20;
/// Smaller pictures are for lists in the camera, so there may be a better one that only
/// its maker knows how to find.
const SMALL: u32 = 1000;
/// The place of an entry with a picture in Panasonic's files.
const PANASONIC: u16 = 0x2e;

/// What's used of such a file.
pub struct Raw {
    pub jpeg: Vec<u8>,
    /// What the camera says, unless that's in the picture itself.
    pub exif: Option<Vec<u8>>,
    /// How large the photo is, on its side if the picture is. The picture can be smaller.
    pub full: (u32, u32),
    /// Whether the picture is only for lists in the camera.
    pub is_for_lists: bool,
}

/// Where things are, as far as the beginning of a file says.
#[derive(Default)]
struct Found {
    pictures: Vec<Range<u64>>,
    /// Sizes of anything in there.
    sizes: Vec<(u32, u32)>,
    exif: Option<Vec<u8>>,
    /// Whether some of it is further back in the file.
    goes_on: bool,
}

impl Raw {
    /// Whether the picture is only one for lists, and there should be a better one.
    pub fn is_small(&self) -> bool {
        self.is_for_lists && self.full.0.max(self.full.1) > SMALL
    }
}

pub fn open(path: &Path) -> Result<Raw> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    let part = |range: Range<u64>| -> Result<Vec<u8>> {
        ensure!(
            range.start < range.end && range.end <= size,
            "the file is cut off"
        );
        let mut bytes = vec![0; (range.end - range.start) as usize];
        super::read_at(&file, &mut bytes, range.start)?;
        Ok(bytes)
    };
    let mut head = part(0..size.min(HEAD))?;
    let mut found = look(&head);
    if found.goes_on && size > HEAD {
        head = part(0..size)?;
        found = look(&head);
    }
    // The one with the most in it is the largest. Some are what the sensor saw instead,
    // packed in a way of its own.
    found
        .pictures
        .sort_by_key(|at| std::cmp::Reverse(at.end - at.start));
    found.pictures.dedup();
    let mut best = None;
    for at in &found.pictures {
        let start = part(at.start..at.end.min(at.start + HEAD)).unwrap_or_default();
        if let Some(own) = size_of(&start) {
            let jpeg = if at.end - at.start > HEAD {
                part(at.clone())?
            } else {
                start
            };
            best = Some((jpeg, own));
            break;
        }
    }
    let is_small = |own: (u32, u32)| own.0.max(own.1) < SMALL;
    if best.as_ref().is_none_or(|(_, own)| is_small(*own)) {
        let all = if size > head.len() as u64 {
            part(0..size)?
        } else {
            head
        };
        if let Some((at, own)) = search(&all) {
            let area = |size: (u32, u32)| u64::from(size.0) * u64::from(size.1);
            if best
                .as_ref()
                .is_none_or(|(_, other)| area(own) > area(*other))
            {
                best = Some((all[at].to_vec(), own));
            }
        }
    }
    let (jpeg, own) = best.context("the camera put no picture into it")?;
    Ok(Raw {
        is_for_lists: is_small(own),
        full: full(own, &found.sizes),
        exif: found.exif,
        jpeg,
    })
}

/// How large a photo is, given the size of its picture and of everything else.
fn full(own: (u32, u32), sizes: &[(u32, u32)]) -> (u32, u32) {
    let shape = |(width, height): (u32, u32)| f64::from(width) / f64::from(height);
    let same = |size: &&(u32, u32)| (shape(**size) / shape(own) - 1.0).abs() < 0.05;
    let largest = sizes.iter().filter(same).map(|size| size.0).max();
    // Sensors have a few more rows than what comes out of them.
    match largest.filter(|width| *width > own.0 + own.0 / 10) {
        Some(width) => (width, (f64::from(width) / shape(own)).round() as u32),
        None => own,
    }
}

fn look(head: &[u8]) -> Found {
    if head.starts_with(b"FUJIFILMCCD-RAW ") {
        return look_at_fuji(head).unwrap_or_default();
    }
    if head.get(4..12) == Some(b"ftypcrx ") {
        return look_in_boxes(head).unwrap_or_default();
    }
    look_in_lists(head).unwrap_or_default()
}

fn long(bytes: &[u8], at: usize) -> Option<u64> {
    let bytes = bytes.get(at..)?.first_chunk()?;
    Some(u32::from_be_bytes(*bytes).into())
}

fn short(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
}

/// Fujifilm's start with where the picture is, and with a list about the sensor.
fn look_at_fuji(head: &[u8]) -> Option<Found> {
    /// How much of it is the photo: rows first, then how long they are.
    const CROPPED: u16 = 0x111;
    let (at, size) = (long(head, 84)?, long(head, 88)?);
    let mut found = Found {
        pictures: std::iter::once(at..at + size).collect(),
        ..Found::default()
    };
    // The list comes after the picture.
    let list = long(head, 92)? as usize;
    found.goes_on = list >= head.len();
    let mut at = list.checked_add(4)?;
    for _ in 0..long(head, list).unwrap_or(0).min(64) {
        let (tag, size) = (short(head, at)?, short(head, at + 2)?);
        if tag == CROPPED && size == 4 {
            let (height, width) = (short(head, at + 4)?, short(head, at + 6)?);
            found.sizes.push((width.into(), height.into()));
        }
        at += 4 + usize::from(size);
    }
    Some(found)
}

/// Nearly all of them are made like TIFF files, which have lists that lead to others.
fn look_in_lists(head: &[u8]) -> Option<Found> {
    // Some makers have a number of their own where that says what it is.
    let mut bytes = head.to_vec();
    match head.get(..4)? {
        b"MM\0\x2a" | b"II\x2a\0" => {}
        [b'I', b'I', ..] => bytes[2..4].copy_from_slice(b"\x2a\0"),
        [b'M', b'M', ..] => bytes[2..4].copy_from_slice(b"\0\x2a"),
        _ => return None,
    }
    let exif = Exif::new(&bytes)?;
    let mut found = Found::default();
    let mut waiting = vec![exif.start()?];
    let mut seen = HashSet::new();
    while let Some(at) = waiting.pop() {
        if seen.len() == 32 || !seen.insert(at) {
            continue;
        }
        found.goes_on |= at >= bytes.len();
        let list = exif.list_all(at, 0);
        let is_here = |range: &Range<usize>| range.end <= bytes.len();
        let value = |tag: u16| {
            let entry = list.iter().find(|e| e.tag == tag)?;
            Some(exif.numbers(entry)).filter(|all| !all.is_empty())
        };
        let one = |tag: u16| {
            let all = value(tag).filter(|all| all.len() == 1)?;
            Some(all[0] as u64)
        };
        found.goes_on |= list.iter().any(|e| e.tag == 0x14a && !is_here(&e.value));
        waiting.extend(exif.next(at));
        // Lists of other versions of it, and what's about taking the photo.
        for tag in [0x14a, 0x8769] {
            waiting.extend(value(tag).into_iter().flatten().map(|at| at as usize));
        }
        for (width, height) in [(0x100, 0x101), (0xa002, 0xa003)] {
            let size = one(width).zip(one(height));
            let size = size.map(|(width, height)| (width as u32, height as u32));
            found.sizes.extend(size.filter(|s| s.0 > 0 && s.1 > 0));
        }
        // Where the photo starts and ends on Panasonic's sensors.
        let edges = one(5).zip(one(7)).zip(one(4).zip(one(6)));
        let inside = edges.and_then(|((left, right), (top, bottom))| {
            Some((
                right.checked_sub(left)? as u32,
                bottom.checked_sub(top)? as u32,
            ))
        });
        if let (Some(_), Some(size)) = (list.iter().find(|e| e.tag == PANASONIC), inside) {
            found
                .sizes
                .extend(Some(size).filter(|s| s.0 > 0 && s.1 > 0));
        }
        let own = list.iter().find(|e| e.tag == PANASONIC);
        let own = own.map(|e| e.value.start as u64..e.value.end as u64);
        let between = |start: u16, size: u16| {
            let (start, size) = one(start).zip(one(size))?;
            Some(start..start.checked_add(size)?)
        };
        // What the sensor saw has the same kind of entry as a picture.
        let is_sensor = matches!(one(0x106), Some(32803 | 34892));
        let strip = between(0x111, 0x117).filter(|_| !is_sensor);
        let pictures = [own, strip, between(0x201, 0x202)];
        found.pictures.extend(pictures.into_iter().flatten());
    }
    found.exif = Some(bytes);
    Some(found)
}

/// Canon's newer ones are made like movies, which are boxes in boxes.
fn look_in_boxes(head: &[u8]) -> Option<Found> {
    const CANON: [u8; 16] = [
        0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a,
        0x48,
    ];
    let mut found = Found::default();
    let (_, movie) = boxes(head).into_iter().find(|one| one.0 == *b"moov")?;
    found.goes_on = movie.len() < 8;
    let mut about = [None, None, None];
    for (name, inside) in boxes(movie) {
        if name == *b"uuid" && inside.starts_with(&CANON) {
            for (name, inside) in boxes(&inside[16..]) {
                let place = match &name {
                    b"CMT1" => 0,
                    b"CMT2" => 1,
                    b"CMT4" => 2,
                    _ => continue,
                };
                about[place] = Exif::new(inside);
            }
        }
        if name != *b"trak" {
            continue;
        }
        let below = |from: &'_ [u8], name: &[u8; 4]| {
            let all = boxes(from);
            all.into_iter()
                .find(|one| one.0 == *name)
                .map(|one| one.1.to_vec())
        };
        let table = below(inside, b"mdia")
            .and_then(|inside| below(&inside, b"minf"))
            .and_then(|inside| below(&inside, b"stbl"));
        let Some(table) = table else { continue };
        // How large all of them are, or else the first one.
        let sizes = below(&table, b"stsz");
        let size = sizes.and_then(|sizes| {
            let all = long(&sizes, 4).filter(|size| *size > 0);
            all.or_else(|| long(&sizes, 12))
        });
        let far = below(&table, b"co64");
        let start = match far {
            Some(far) => far
                .get(8..)
                .and_then(|b| b.first_chunk())
                .map(|b| u64::from_be_bytes(*b)),
            None => below(&table, b"stco").and_then(|near| long(&near, 8)),
        };
        if let Some((start, size)) = start.zip(size) {
            found
                .pictures
                .extend(start.checked_add(size).map(|end| start..end));
        }
    }
    let [Some(camera), Some(photo), place] = about else {
        return Some(found);
    };
    let exif = Exif::joined(&camera, &photo, place.as_ref());
    let sizes = look_in_lists(&exif).map(|found| found.sizes);
    (found.sizes, found.exif) = (sizes.unwrap_or_default(), Some(exif));
    Some(found)
}

/// The boxes in a part of a file, each with its name.
fn boxes(bytes: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut all = Vec::new();
    let mut rest = bytes;
    while let Some(&[a, b, c, d, name @ ..]) = rest.first_chunk::<8>() {
        let (head, size) = match u32::from_be_bytes([a, b, c, d]) {
            0 => (8, rest.len() as u64),
            1 => match rest.get(8..).and_then(|b| b.first_chunk()) {
                Some(size) => (16, u64::from_be_bytes(*size)),
                None => break,
            },
            size => (8, size.into()),
        };
        if size < head as u64 {
            break;
        }
        // The last one may go on behind what's here.
        let end = size.min(rest.len() as u64) as usize;
        all.push((name, rest.get(head..end).unwrap_or(&[])));
        rest = &rest[end..];
    }
    all
}

/// The size of a picture, if this is the beginning of a JPEG that can be shown. What
/// sensors saw can be packed as one that can't.
fn size_of(jpeg: &[u8]) -> Option<(u32, u32)> {
    start_of(jpeg).map(|found| found.0)
}

/// The same, and where the picture itself starts.
fn start_of(jpeg: &[u8]) -> Option<((u32, u32), usize)> {
    let mut rest = jpeg.strip_prefix(&[0xff, 0xd8])?;
    let mut size = None;
    loop {
        let &[0xff, marker, high, low] = rest.first_chunk()? else {
            return None;
        };
        if marker == 0xff {
            rest = &rest[1..];
            continue;
        }
        let length = usize::from(u16::from_be_bytes([high, low]));
        let inside = rest.get(4..2 + length)?;
        match marker {
            0xc0..=0xc2 => {
                let &[bits, a, b, c, d, colors] = inside.first_chunk()?;
                let (height, width) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
                let is_picture = bits == 8 && matches!(colors, 1 | 3) && width > 0 && height > 0;
                size = is_picture.then_some((width.into(), height.into()));
                size?;
            }
            // Anything else that could say how large it is.
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None,
            0xda => return Some((size?, jpeg.len() - rest.len())),
            0xc4 | 0xdb..=0xef | 0xfe => {}
            _ => return None,
        }
        rest = &rest[2 + length..];
    }
}

/// Looks for the largest picture in all of a file.
fn search(bytes: &[u8]) -> Option<(Range<usize>, (u32, u32))> {
    let starts = memchr::memmem::find_iter(bytes, &[0xff, 0xd8, 0xff]);
    let pictures = starts.filter_map(|start| {
        let (size, data) = start_of(&bytes[start..])?;
        let data = start + data;
        let end = memchr::memmem::find(&bytes[data..], &[0xff, 0xd9])?;
        Some((start..data + end + 2, size))
    });
    pictures.max_by_key(|(_, size)| u64::from(size.0) * u64::from(size.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_os = "macos"))]
    use crate::media::codec::Original;
    use crate::media::exif::{ORIENTATION, tests::exif};
    #[cfg(target_os = "macos")]
    use crate::media::portable::Original;
    use pica_edit::Pixels;

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let rgba = Pixels::from_fn(width, height, |x, _| {
            [if x < width / 2 { 220 } else { 30 }; 3]
        });
        let mut out = Vec::new();
        let (w, h) = (width as u16, height as u16);
        let encoder = jpeg_encoder::Encoder::new(&mut out, 80);
        encoder
            .encode(&rgba.rgba, w, h, jpeg_encoder::ColorType::Rgba)
            .unwrap();
        out
    }

    /// What a sensor saw, packed like a JPEG that nobody can show.
    fn sensor() -> Vec<u8> {
        let head = [0xff, 0xd8, 0xff, 0xc3, 0, 11, 14, 12, 0, 19, 0, 1, 1, 17, 0];
        [&head[..], &[0x5a; 200_000]].concat()
    }

    const PICTURE: usize = 4096;
    const SENSOR: usize = 300_000;

    /// Lists at 8, 408, 808 and so on. Each says where the next one is, if that's so.
    fn lists(name: &[u8], lists: &[(&[(u16, usize)], bool)], picture: &[u8]) -> Vec<u8> {
        let mut file = vec![0; SENSOR];
        file[..4].copy_from_slice(name);
        file[4] = 8;
        for (number, (list, goes_on)) in lists.iter().enumerate() {
            let at = 8 + number * 400;
            file[at..at + 2].copy_from_slice(&(list.len() as u16).to_le_bytes());
            let mut entries: Vec<u8> = Vec::new();
            for (tag, value) in *list {
                // Panasonic's picture is the value of an entry.
                let (kind, count, value) = match *tag {
                    PANASONIC => (7u16, *value, PICTURE),
                    _ => (4, 1, *value),
                };
                entries.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
                entries.extend([count as u32, value as u32].map(u32::to_le_bytes).concat());
            }
            let next = if *goes_on { at + 400 } else { 0 };
            entries.extend((next as u32).to_le_bytes());
            file[at + 2..at + 2 + entries.len()].copy_from_slice(&entries);
        }
        file[PICTURE..PICTURE + picture.len()].copy_from_slice(picture);
        file.extend(sensor());
        file
    }

    fn nikon() -> Vec<u8> {
        let picture = jpeg(1500, 1000);
        let all: [(&[(u16, usize)], bool); 3] = [
            (
                &[(0x100, 160), (0x101, 120), (ORIENTATION, 8), (0x14a, 408)],
                false,
            ),
            (&[(0x201, PICTURE), (0x202, picture.len())], true),
            (
                &[
                    (0x100, 4928),
                    (0x101, 3264),
                    (0x111, SENSOR),
                    (0x117, 200_015),
                ],
                false,
            ),
        ];
        lists(b"II\x2a\0", &all, &picture)
    }

    fn panasonic() -> Vec<u8> {
        let picture = jpeg(1600, 1200);
        let list = [
            (4, 8),
            (5, 8),
            (6, 3008),
            (7, 4008),
            (PANASONIC, picture.len()),
        ];
        lists(b"II\x55\0", &[(&list, false)], &picture)
    }

    /// Nothing in there says where the picture is.
    fn olympus() -> Vec<u8> {
        let mut file = lists(b"IIRO", &[(&[(0x100, 3200), (0x101, 2400)], false)], &[]);
        for (at, size) in [
            (20_000, (160, 120)),
            (60_000, (1200, 900)),
            (200_000, (320, 240)),
        ] {
            let picture = jpeg(size.0, size.1);
            file[at..at + picture.len()].copy_from_slice(&picture);
        }
        file
    }

    fn fuji() -> Vec<u8> {
        let picture = jpeg(1500, 1000);
        let mut file = b"FUJIFILMCCD-RAW 0201".to_vec();
        file.resize(148, 0);
        let list = file.len() + picture.len();
        for (at, value) in [(84, 148), (88, picture.len()), (92, list)] {
            file[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
        }
        file.extend(picture);
        // Two things about the sensor: where the photo starts, and its rows and columns.
        file.extend([
            0, 0, 0, 2, 1, 16, 0, 4, 0, 6, 0, 6, 1, 17, 0, 4, 12, 192, 19, 32,
        ]);
        file.extend(sensor());
        file
    }

    fn part(name: &[u8; 4], inside: &[u8]) -> Vec<u8> {
        let size = (inside.len() as u32 + 8).to_be_bytes();
        [&size[..], name, inside].concat()
    }

    fn canon() -> Vec<u8> {
        let picture = jpeg(1500, 1000);
        let canon: [u8; 16] = [
            0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b,
            0x6a, 0x48,
        ];
        let long = |n: u32| n.to_le_bytes();
        let camera = exif(
            false,
            [
                &[
                    (0x100, 4, 1, &long(6000)),
                    (0x101, 4, 1, &long(4000)),
                    (0x110, 2, 7, b"EOS R8\0"),
                    (ORIENTATION, 3, 1, &[6, 0]),
                ],
                &[],
                &[],
            ],
        );
        let photo = exif(
            false,
            [&[(0x9003, 2, 20, b"2026:07:04 12:30:15\0")], &[], &[]],
        );
        let about = [
            &canon[..],
            &part(b"CMT1", &camera),
            &part(b"CMT2", &photo),
            &part(b"CMT3", b"nobody's business"),
        ];
        let start = part(b"ftyp", b"crx \0\0\0\x01crx isom");
        let movie = |at: u64| {
            let sizes = [
                [0; 4],
                (picture.len() as u32).to_be_bytes(),
                1u32.to_be_bytes(),
            ];
            let places = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &at.to_be_bytes()].concat();
            let table = [part(b"stsz", &sizes.concat()), part(b"co64", &places)].concat();
            let track = part(b"mdia", &part(b"minf", &part(b"stbl", &table)));
            part(
                b"moov",
                &[part(b"uuid", &about.concat()), part(b"trak", &track)].concat(),
            )
        };
        let at = start.len() + movie(0).len() + 8;
        [
            start,
            movie(at as u64),
            part(b"mdat", &[picture.clone(), sensor()].concat()),
        ]
        .concat()
    }

    #[test]
    fn the_picture_in_each_kind_of_file_is_found() {
        let folder = tempfile::tempdir().unwrap();
        // The size of the picture, and of the photo when it's upright.
        for (name, file, own, upright) in [
            ("a.nef", nikon(), (1500, 1000), (3285, 4928)),
            ("a.rw2", panasonic(), (1600, 1200), (4000, 3000)),
            ("a.orf", olympus(), (1200, 900), (3200, 2400)),
            ("a.raf", fuji(), (1500, 1000), (4896, 3264)),
            ("a.cr3", canon(), (1500, 1000), (4000, 6000)),
            ("a.dng", jpeg(700, 500), (700, 500), (700, 500)),
        ] {
            let path = folder.path().join(name);
            std::fs::write(&path, &file).unwrap();
            let original = Original::open(&path).unwrap();
            let picture = original.whole().unwrap();
            assert_eq!(picture.size(), own, "{name}");
            let details = original.details().unwrap();
            assert_eq!((details.width, details.height), upright, "{name}");
            if name == "a.cr3" {
                assert_eq!(details.camera.as_deref(), Some("EOS R8"));
                assert!(details.taken.is_some());
            }
            // Cut off anywhere, it's an error at most.
            for end in (0..file.len()).step_by(file.len() / 40 + 1) {
                std::fs::write(&path, &file[..end]).unwrap();
                let _ = open(&path);
            }
        }
        // There's only what the sensor saw.
        let path = folder.path().join("b.dng");
        std::fs::write(&path, sensor()).unwrap();
        assert!(open(&path).is_err());
    }
}
