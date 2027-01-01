//! Sharp thumbnails, decoded from JPEG on worker threads when cells are large.
//!
//! The wanted list is replaced every frame, nearest to the middle first, so
//! photos that scrolled away are never decoded.

use crate::rows::{NARROWEST, WIDEST};
use anyhow::{Context, Result, ensure};
use pica_library::{
    Place, Thumbs, around, priority,
    stats::{Measure, Stats},
    tiles,
};
use std::{
    collections::HashSet,
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
};

/// Width divided by height, in steps small enough not to be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shape(u16);

impl Shape {
    /// The shape a photo has when it's shown whole.
    pub fn new(shape: f32) -> Self {
        Self((shape.clamp(NARROWEST, WIDEST) * 1024.0).round() as u16)
    }

    pub fn value(&self) -> f32 {
        self.0 as f32 / 1024.0
    }

    /// How wide a whole photo is at a height, and into how many squares it's
    /// cut. Neighbors share two columns, so that the cuts can't be seen.
    pub fn cut(&self, size: u32) -> (u32, u32) {
        let width = (self.value() * size as f32).round() as u32;
        // Being squeezed a little is better than another square for the rest.
        let pieces = width.saturating_sub(size / 16 + 2).div_ceil(size - 2);
        let pieces = pieces.max(1);
        (width.min(pieces * (size - 2) + 2), pieces)
    }
}

/// A part of a photo, in steps too small to be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Spot([u16; 4]);

impl Spot {
    const ALL: f32 = u16::MAX as f32;

    pub fn new(place: Place) -> Self {
        let edges = [place.left, place.top, place.width, place.height];
        Self(edges.map(|part| (part.clamp(0.0, 1.0) * Self::ALL).round() as u16))
    }

    fn place(self) -> Place {
        let [left, top, width, height] = self.0.map(|part| f32::from(part) / Self::ALL);
        Place {
            left,
            top,
            width,
            height,
        }
    }
}

/// What to show of a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cut {
    /// The square in the middle.
    Middle,
    /// The square around something.
    Around(Spot),
    Whole(Shape),
}

impl Cut {
    /// Into how many squares it's cut.
    pub fn pieces(self, size: u32) -> u32 {
        match self {
            Self::Middle | Self::Around(_) => 1,
            Self::Whole(shape) => shape.cut(size).1,
        }
    }
}

/// Decodes a part of a JPEG, or all of it, to RGBA that is `size` pixels high. Returns
/// how wide it is as well.
pub fn decode(jpeg: &[u8], size: u32, cut: Cut) -> Result<(Vec<u8>, u32)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let rgb = decoder.decode().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let (width, height) = decoder.dimensions().context("no dimensions")?;
    ensure!(width > 0 && height > 0, "an empty thumbnail");
    let (shape, out) = match cut {
        Cut::Middle | Cut::Around(_) => (1.0, size),
        Cut::Whole(shape) => (shape.value(), shape.cut(size).0),
    };
    let (across, down) = if let Cut::Around(spot) = cut {
        let (left, top, side) = around(spot.place(), (width as u32, height as u32));
        let axis = |from: u32| Axis::new(from as usize, side as usize, size as usize);
        (axis(left), axis(top))
    } else {
        // The largest part of that shape, from the middle.
        let wide = ((height as f32 * shape).round() as usize).clamp(1, width);
        let high = ((width as f32 / shape).round() as usize).clamp(1, height);
        (
            Axis::middle(width, wide, out as usize),
            Axis::middle(height, high, size as usize),
        )
    };
    let small = shrink(&rgb, width, &across, &down);
    let to = (out as usize, size as usize);
    Ok((stretch(small, (across.count, down.count), to), out))
}

/// How pixels in one direction are averaged.
struct Axis {
    start: usize,
    step: usize,
    /// How many are left.
    count: usize,
}

impl Axis {
    /// Goes from a `part` that begins somewhere to no less than `out` pixels, and
    /// less than twice as many.
    fn new(from: usize, part: usize, out: usize) -> Self {
        // Rounding can make a thumbnail a pixel larger than it should be, which
        // isn't worth blurring all of it for.
        let step = (part / out).max(1);
        let exact = part / step >= out && part / step - out <= out / 64;
        let count = if exact { out } else { part / step };
        Self {
            start: from + (part - step * count) / 2,
            step,
            count,
        }
    }

    fn middle(length: usize, part: usize, out: usize) -> Self {
        let axis = Self::new(0, part, out);
        Self {
            start: (length - axis.step * axis.count) / 2,
            ..axis
        }
    }
}

fn shrink(rgb: &[u8], width: usize, across: &Axis, down: &Axis) -> Vec<u8> {
    let mut out = vec![255; across.count * down.count * 4];
    let area = (across.step * down.step) as u32;
    for (y, row) in out.chunks_exact_mut(across.count * 4).enumerate() {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let mut sum = [0u32; 3];
            for dy in 0..down.step {
                let line = (down.start + y * down.step + dy) * width;
                let at = (line + across.start + x * across.step) * 3;
                for from in rgb[at..at + across.step * 3].as_chunks::<3>().0 {
                    for c in 0..3 {
                        sum[c] += from[c] as u32;
                    }
                }
            }
            for c in 0..3 {
                pixel[c] = ((sum[c] + area / 2) / area) as u8;
            }
        }
    }
    out
}

/// Resizes an RGBA picture to less than two times smaller, or to anything
/// larger.
fn stretch(from: Vec<u8>, (width, height): (usize, usize), to: (usize, usize)) -> Vec<u8> {
    /// For each pixel, the one before it, the one after, and how far between.
    fn between(from: usize, to: usize) -> impl Iterator<Item = (usize, usize, u32)> {
        let scale = from as f32 / to as f32;
        (0..to).map(move |i| {
            let at = ((i as f32 + 0.5) * scale - 0.5).clamp(0.0, (from - 1) as f32);
            let part = (at.fract() * 256.0).round() as u32;
            (at as usize, (at as usize + 1).min(from - 1), part)
        })
    }
    let mix =
        |a: u8, b: u8, part: u32| ((a as u32 * (256 - part) + b as u32 * part + 128) >> 8) as u8;
    let wide = if width == to.0 {
        from
    } else {
        let across: Vec<_> = between(width, to.0).collect();
        let mut wide = Vec::with_capacity(to.0 * height * 4);
        for row in from.chunks_exact(width * 4) {
            let row = row.as_chunks::<4>().0;
            for &(a, b, part) in &across {
                let (a, b) = (row[a], row[b]);
                wide.extend_from_slice(&std::array::from_fn::<u8, 4, _>(|c| mix(a[c], b[c], part)));
            }
        }
        wide
    };
    if height == to.1 {
        return wide;
    }
    let mut out = Vec::with_capacity(to.0 * to.1 * 4);
    let row = |y: usize| &wide[y * to.0 * 4..][..to.0 * 4];
    for (a, b, part) in between(height, to.1) {
        out.extend(row(a).iter().zip(row(b)).map(|(a, b)| mix(*a, *b, part)));
    }
    out
}

/// Cuts a picture into squares that share two columns, and compresses them. The
/// last one can be narrower.
fn cut(rgba: &[u8], width: u32, size: u32) -> Vec<Piece> {
    let pieces = (width - 2).div_ceil(size - 2).max(1);
    let row = width as usize * 4;
    (0..pieces)
        .map(|piece| {
            let from = piece * (size - 2);
            let columns = size.min(width - from);
            // Compression works on blocks of four.
            let whole = columns.next_multiple_of(4);
            let mut part = Vec::with_capacity((whole * size * 4) as usize);
            for line in rgba.chunks_exact(row) {
                let line = &line[from as usize * 4..][..columns as usize * 4];
                part.extend_from_slice(line);
                for _ in columns..whole {
                    part.extend_from_slice(&line[line.len() - 4..]);
                }
            }
            Piece {
                width: whole,
                blocks: tiles::compress(&part, whole),
            }
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Want {
    pub photo: u32,
    pub size: u32,
    pub cut: Cut,
}

/// Part of a picture, as high as it is.
pub struct Piece {
    pub width: u32,
    /// BC7 blocks, a quarter the size of plain pixels.
    pub blocks: Vec<u8>,
}

pub struct Decoded {
    pub want: Want,
    /// From left to right. Empty if decoding failed.
    pub pieces: Vec<Piece>,
}

#[derive(Default)]
struct Queue {
    /// Most wanted last.
    wanted: Vec<Want>,
    closed: bool,
}

pub struct Decoder {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    done: Receiver<Decoded>,
    busy: Arc<Mutex<HashSet<Want>>>,
}

impl Decoder {
    pub fn new(thumbs: Arc<Thumbs>, stats: &Arc<Stats>, threads: usize) -> Self {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let busy = Arc::new(Mutex::new(HashSet::new()));
        let (send, done) = channel();
        for _ in 0..threads {
            let (queue, busy, send) = (queue.clone(), busy.clone(), send.clone());
            let (thumbs, stats) = (thumbs.clone(), stats.clone());
            thread::Builder::new()
                .name("thumbnail".into())
                .spawn(move || work(&queue, &busy, (&thumbs, &stats), &send))
                .expect("starting a decoder thread");
        }
        Self { queue, done, busy }
    }

    /// Replaces everything still waiting to be decoded. Most wanted first.
    pub fn want(&self, mut wanted: Vec<Want>) {
        {
            let busy = self.busy.lock().unwrap();
            wanted.retain(|w| !busy.contains(w));
        }
        wanted.reverse();
        let any = !wanted.is_empty();
        self.queue.0.lock().unwrap().wanted = wanted;
        if any {
            self.queue.1.notify_all();
        }
    }

    pub fn next(&self) -> Option<Decoded> {
        let decoded = self.done.try_recv().ok()?;
        self.busy.lock().unwrap().remove(&decoded.want);
        Some(decoded)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.queue.0.lock().unwrap().closed = true;
        self.queue.1.notify_all();
    }
}

fn work(
    (queue, ready): &(Mutex<Queue>, Condvar),
    busy: &Mutex<HashSet<Want>>,
    (thumbs, stats): (&Thumbs, &Stats),
    done: &Sender<Decoded>,
) {
    priority::loading();
    loop {
        let want = {
            let mut queue = queue.lock().unwrap();
            loop {
                if queue.closed {
                    return;
                }
                if let Some(want) = queue.wanted.pop() {
                    // Marked while the queue is locked, so a new list can't repeat it.
                    busy.lock().unwrap().insert(want);
                    break want;
                }
                queue = ready.wait(queue).unwrap();
            }
        };
        let pieces = || {
            let jpeg = thumbs.read(want.photo)?;
            let (rgba, width) = decode(&jpeg, want.size, want.cut)?;
            Ok(cut(&rgba, width, want.size))
        };
        let pieces = stats.time(Measure::Preview, pieces).unwrap_or_default();
        if done.send(Decoded { want, pieces }).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dark on the left, light on the right, at any thumbnail size.
    #[test]
    fn decoding_shows_the_whole_middle_square() {
        for (width, height) in [(512, 768), (513, 512), (900, 400), (320, 240), (90, 60)] {
            let (middle, short) = (width / 2, width.min(height));
            let picture = image::RgbImage::from_fn(width, height, |x, _| {
                let outside = x.abs_diff(middle) > short / 2 + 1;
                let light = if outside {
                    0
                } else if x < middle {
                    60
                } else {
                    200
                };
                image::Rgb([light; 3])
            });
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
                .encode_image(&picture)
                .unwrap();
            for size in [128, 256, 512] {
                let (out, width) = decode(&jpeg, size, Cut::Middle).unwrap();
                assert_eq!((width, out.len()), (size, (size * size * 4) as usize));
                let row = &out[(size * size * 2) as usize..][..(size * 4) as usize];
                let at = |part: f32| row[(size as f32 * part) as usize * 4];
                for (part, want) in [(0.06, 60), (0.42, 60), (0.58, 200), (0.94, 200)] {
                    let got = at(part);
                    assert!(
                        got.abs_diff(want) <= 6,
                        "{width}x{height} at {size}: {got} at {part}"
                    );
                }
            }
        }
        assert!(decode(b"not a picture", 128, Cut::Middle).is_err());
    }

    #[test]
    fn a_face_is_in_the_middle_of_its_square() {
        // White on grey, with black around it that shouldn't be there.
        let (width, height) = (512u32, 384u32);
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            let far = x.abs_diff(400).max(y.abs_diff(100));
            image::Rgb(
                [if far < 25 {
                    240
                } else if far < 50 {
                    120
                } else {
                    0
                }; 3],
            )
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&picture)
            .unwrap();
        let face = Place {
            left: 375.0 / 512.0,
            top: 75.0 / 384.0,
            width: 50.0 / 512.0,
            height: 50.0 / 384.0,
        };
        let cut = Cut::Around(Spot::new(face));
        for size in [32, 128, 256] {
            let (out, width) = decode(&jpeg, size, cut).unwrap();
            assert_eq!((width, out.len()), (size, (size * size * 4) as usize));
            let at = |x: f32, y: f32| {
                let at = |part: f32| (size as f32 * part) as usize;
                out[(at(y) * size as usize + at(x)) * 4]
            };
            for (x, y, want) in [
                (0.5, 0.5, 240),
                (0.3, 0.7, 240),
                (0.05, 0.5, 120),
                (0.95, 0.5, 120),
                (0.5, 0.05, 120),
                (0.95, 0.95, 120),
            ] {
                let got = at(x, y);
                assert!(got.abs_diff(want) < 12, "{got} at {x}, {y} in {size}");
            }
        }
    }

    /// Gets lighter from left to right, so each column can be told by its color.
    fn gradient(width: u32, height: u32) -> Vec<u8> {
        let light = |x: u32| ((x as f32 + 0.5) / width as f32 * 255.0) as u8;
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            let edge = y < height / 50 || y >= height - height / 50;
            image::Rgb([light(x), light(x), if edge { 255 } else { 0 }])
        });
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 97)
            .encode_image(&picture)
            .unwrap();
        jpeg
    }

    #[test]
    fn whole_photos_are_cut_into_squares_that_overlap() {
        for (width, height) in [
            (768, 512),
            (683, 512),
            (384, 512),
            (512, 512),
            (513, 512),
            (2048, 340),
            (2048, 170),
            (512, 2048),
            (300, 200),
        ] {
            let jpeg = gradient(width, height);
            let shape = Shape::new(width as f32 / height as f32);
            // One this narrow loses its top and bottom.
            let uncut = width * 2 >= height;
            for size in [128, 256, 512] {
                let what = format!("{width}x{height} at {size}");
                let (rgba, columns) = decode(&jpeg, size, Cut::Whole(shape)).unwrap();
                assert_eq!(rgba.len() as u32, columns * size * 4, "{what}");
                let (expected, count) = shape.cut(size);
                assert_eq!(columns, expected, "{what}");
                let squeezed = shape.value() * size as f32 / columns as f32;
                assert!((0.99..1.08).contains(&squeezed), "{what}: {squeezed}");
                let row = &rgba[(columns * size / 2 * 4) as usize..][..columns as usize * 4];
                for (x, pixel) in row.as_chunks::<4>().0.iter().enumerate() {
                    let light = (x as f32 + 0.5) / columns as f32 * 255.0;
                    let off = (pixel[0] as f32 - light).abs();
                    assert!(off < 6.0 && pixel[2] < 40, "{what}: {pixel:?} at {x}");
                }
                assert_eq!(rgba[2] > 128, uncut, "{what}: {:?}", &rgba[..4]);

                let pieces = cut(&rgba, columns, size);
                assert_eq!(pieces.len() as u32, count, "{what}");
                let mut covered = 0;
                for (i, piece) in pieces.iter().enumerate() {
                    assert_eq!(piece.blocks.len() as u32, piece.width * size, "{what}");
                    assert!(piece.width == size || i as u32 == count - 1, "{what}");
                    covered = i as u32 * (size - 2) + piece.width;
                }
                assert!((columns..columns + 4).contains(&covered), "{what}");
            }
        }
        assert_eq!(Shape::new(1.0).cut(512), (512, 1));
        assert_eq!(Shape::new(1.333).cut(512).1, 2);
        assert_eq!(Shape::new(90.0).cut(256).1, 13);
    }
}
