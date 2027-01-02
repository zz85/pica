//! Develops what a sensor saw, for the files of phones that come without a picture of it,
//! or only with one for lists. Those are all DNG, which says everything that's needed: where
//! the colors are, how dark black is, and what each of them means.
//!
//! What makers of cameras have instead always has a picture in it, see `raw.rs`.

use super::exif::{Entry, Exif};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use std::ops::Range;

type Matrix = [[f64; 3]; 3];
type Color = [f64; 3];

/// From colors in daylight that's a bit warm, in which these files say theirs, to those of
/// Display P3. White stays white.
const TO_WIDE: Matrix = [
    [2.404_043_3, -0.989_896_9, -0.397_631_9],
    [-0.842_226_8, 1.798_848_9, 0.016_048_1],
    [0.048_186_9, -0.097_373_7, 1.273_507_3],
];
const DAYLIGHT: Color = [0.964_22, 1.0, 0.825_21];
/// How eyes get used to another white.
const BRADFORD: Matrix = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
/// There's no sensor with more than this.
const MOST: usize = 1 << 29;

/// How numbers are packed.
#[derive(Clone, Copy, PartialEq)]
enum Packed {
    Not,
    /// As a JPEG that keeps every bit.
    Lossless,
}

/// A file with what the sensor saw.
pub struct Negative {
    file: Exif,
    width: usize,
    height: usize,
    /// One number for each place, or one for each color.
    planes: usize,
    bits: usize,
    packed: Packed,
    /// It comes in parts of this size, and where each of them is.
    part: (usize, usize),
    parts: Vec<Range<usize>>,
    /// What of it has seen light, and of that, what belongs to the photo: left, top, width
    /// and height each.
    lit: [usize; 4],
    photo: [usize; 4],
    /// Red, green or blue for each place of a square of two by two.
    pattern: [usize; 4],
    bends: Vec<u16>,
    /// What's black, for a small area that repeats.
    black: Vec<f32>,
    black_size: (usize, usize),
    white: f32,
    gains: Vec<Gains>,
    /// What white is like for the sensor.
    neutral: Color,
    /// From its colors, of which white is as bright as it gets, to those of Display P3.
    colors: Matrix,
    brighter: f32,
}

/// How much more light is needed where the lens lets less of it through.
struct Gains {
    /// Top, left, bottom and right, and every which row and column.
    area: [usize; 4],
    every: (usize, usize),
    /// Rows and columns of numbers, how far they're apart, and where the first is.
    points: (usize, usize),
    apart: (f64, f64),
    first: (f64, f64),
    plane: Range<usize>,
    planes: usize,
    by: Vec<f32>,
}

struct Lists<'a> {
    file: &'a Exif,
    top: Vec<Entry>,
    own: Vec<Entry>,
}

impl Lists<'_> {
    /// Where an entry is depends on who wrote the file.
    fn entry(&self, tag: u16) -> Option<&Entry> {
        let find = |list: &'_ [Entry]| list.iter().position(|entry| entry.tag == tag);
        match find(&self.own) {
            Some(at) => self.own.get(at),
            None => self.top.get(find(&self.top)?),
        }
    }

    fn all(&self, tag: u16) -> Option<Vec<f64>> {
        let all = self.file.all_numbers(self.entry(tag)?);
        let is_fine = !all.is_empty() && all.iter().all(|n| n.is_finite());
        is_fine.then_some(all)
    }

    fn one(&self, tag: u16) -> Option<f64> {
        self.all(tag).map(|all| all[0])
    }

    fn matrix(&self, tag: u16) -> Option<Matrix> {
        let all: [f64; 9] = self.all(tag)?.try_into().ok()?;
        Some([0, 3, 6].map(|row| [all[row], all[row + 1], all[row + 2]]))
    }
}

impl Negative {
    /// None if it's another kind of file.
    pub fn new(bytes: &[u8]) -> Result<Option<Self>> {
        let Some(file) = Exif::new(bytes) else {
            return Ok(None);
        };
        let top = file.start().map_or(Vec::new(), |at| file.list(at, 0));
        let find = |list: &[Entry], tag: u16| list.iter().find(|e| e.tag == tag).cloned();
        if find(&top, 50706).is_none() {
            return Ok(None);
        }
        let number = |list: &[Entry], tag: u16| file.number(list, tag).unwrap_or(0.0) as i64;
        let is_sensor = |list: &Vec<Entry>| {
            // Not a smaller version of it.
            matches!(number(list, 0x106), 32803 | 34892) && number(list, 0xfe) == 0
        };
        let below = find(&top, 0x14a).map_or(Vec::new(), |entry| file.all_numbers(&entry));
        let below = below.into_iter().map(|at| file.list(at as usize, 0));
        let own = std::iter::once(top.clone()).chain(below).find(is_sensor);
        let own = own.context("there's nothing in it that a sensor saw")?;
        let lists = Lists {
            file: &file,
            top,
            own,
        };
        let negative = Self::read(&lists)?;
        Ok(Some(Self { file, ..negative }))
    }

    fn read(lists: &Lists) -> Result<Self> {
        let size = |tag: u16| lists.one(tag).map(|n| n as usize);
        let (width, height) = size(0x100).zip(size(0x101)).context("no size")?;
        let area = width.checked_mul(height).unwrap_or(0);
        ensure!((1..MOST).contains(&area), "no sensor is like that");
        let planes = size(0x115).unwrap_or(1);
        let has_pattern = lists.one(0x106) == Some(32803.0);
        ensure!(planes == if has_pattern { 1 } else { 3 }, "other colors");
        let bits = size(0x102).unwrap_or(1);
        ensure!((8..=16).contains(&bits), "{bits} bits");
        let packed = match size(0x103) {
            None | Some(1) => Packed::Not,
            Some(7) => Packed::Lossless,
            Some(other) => bail!("it's packed in a way that isn't known here ({other})"),
        };
        ensure!(
            size(0x11c).unwrap_or(1) == 1,
            "colors apart from each other"
        );
        let part = match size(0x142).zip(size(0x143)) {
            Some(tile) => tile,
            None => (width, size(0x116).unwrap_or(height).min(height)),
        };
        ensure!(
            part.0 > 0 && part.1 > 0 && part.0 * part.1 < MOST,
            "no parts"
        );
        let starts = lists.all(0x144).or_else(|| lists.all(0x111));
        let sizes = lists.all(0x145).or_else(|| lists.all(0x117));
        let (starts, sizes) = starts.zip(sizes).context("no parts")?;
        let parts = starts.iter().zip(&sizes);
        let parts: Vec<_> = parts
            .map(|(start, size)| *start as usize..(start + size) as usize)
            .collect();
        ensure!(
            parts.len() >= width.div_ceil(part.0) * height.div_ceil(part.1),
            "some of it is missing"
        );

        // Top, left, bottom and right.
        let lit = lists.all(50829).filter(|all| all.len() == 4);
        let lit = lit.map_or([0, 0, width, height], |all| {
            let [top, left, bottom, right] = [0, 1, 2, 3].map(|i| all[i] as usize);
            let (right, bottom) = (right.min(width), bottom.min(height));
            let size = (right.saturating_sub(left), bottom.saturating_sub(top));
            [left, top, size.0, size.1]
        });
        let pair = |tag: u16| {
            let all = lists.all(tag).filter(|all| all.len() == 2);
            all.map(|all| (all[0].max(0.0) as usize, all[1].max(0.0) as usize))
        };
        let (left, top) = pair(50719).unwrap_or((0, 0));
        let (wide, high) = pair(50720).unwrap_or((lit[2], lit[3]));
        let wide = wide.min(lit[2].saturating_sub(left));
        let high = high.min(lit[3].saturating_sub(top));
        ensure!(wide >= 8 && high >= 8, "nothing of it is a photo");

        let mut pattern = [0, 1, 1, 2];
        if has_pattern {
            ensure!(pair(33421) == Some((2, 2)), "another pattern of colors");
            let own = lists.all(33422).unwrap_or_default();
            let own: [usize; 4] = own
                .iter()
                .map(|color| *color as usize)
                .collect::<Vec<_>>()
                .try_into()
                .ok()
                .context("another pattern of colors")?;
            let mut sorted = own;
            sorted.sort_unstable();
            // Each green is next to the others, so that the other two are across.
            let across = own[0] + own[3] == 2 && own[1] + own[2] == 2;
            ensure!(
                sorted == [0, 1, 1, 2] && across,
                "another pattern of colors"
            );
            pattern = own;
        }
        let black_size = pair(50713).filter(|size| size.0 * size.1 > 0);
        let black_size = black_size.unwrap_or((1, 1));
        ensure!(
            black_size.0.max(black_size.1) <= 64,
            "another pattern of black"
        );
        let count = black_size.0 * black_size.1 * planes;
        let mut black = lists.all(50714).unwrap_or_else(|| vec![0.0]);
        if black.len() < count {
            black = vec![black[0]; count];
        }
        let black: Vec<f32> = black.iter().map(|level| *level as f32).collect();
        let white = lists.one(50717).unwrap_or((1u32 << bits) as f64 - 1.0) as f32;
        let darkest = black.iter().copied().fold(0.0, f32::max);
        ensure!(white > darkest, "nothing is brighter than black");
        let bends = lists.all(50712).unwrap_or_default();
        let gains = lists
            .entry(51009)
            .map_or(Vec::new(), |entry| gains(lists.file.bytes_of(entry)));

        let (neutral, colors) = colors(lists)?;
        let more = lists.one(50730).unwrap_or(0.0) + lists.one(51109).unwrap_or(0.0);
        Ok(Self {
            file: Exif::new(b"II\x2a\0").expect("an empty one"),
            width,
            height,
            planes,
            bits,
            packed,
            part,
            parts,
            lit,
            photo: [left, top, wide, high],
            pattern,
            bends: bends.iter().map(|n| *n as u16).collect(),
            black,
            black_size,
            white,
            gains,
            neutral,
            colors,
            brighter: 2f64.powf(more.clamp(-5.0, 5.0)) as f32,
        })
    }

    /// How large the photo is, on its side if the phone was held like that.
    pub fn size(&self) -> (u32, u32) {
        (self.photo[2] as u32, self.photo[3] as u32)
    }

    pub fn exif(&self) -> &Exif {
        &self.file
    }

    /// The photo in Display P3: how large it is, and red, green, blue and 255 for each place.
    /// It's half the size if that's enough for its longest side.
    pub fn develop(&self, longest: u32) -> Result<(u32, u32, Vec<u8>)> {
        let light = self.light()?;
        let [left, top, width, height] = self.photo;
        let is_half = self.planes == 1 && width.max(height) / 2 >= longest as usize;
        let (to_width, to_height) = match is_half {
            true => (width / 2, height / 2),
            false => (width, height),
        };
        let green = match self.planes == 1 && !is_half {
            true => self.green(&light),
            false => Vec::new(),
        };
        let mut rgba = vec![255; to_width * to_height * 4];
        let (tones, shades) = (tones(self.brighter), shades());
        let colors = self.colors.map(|row| row.map(|v| v as f32));
        let rows = rgba.par_chunks_mut(to_width * 4).enumerate();
        rows.for_each(|(y, row)| {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let seen = match (self.planes, is_half) {
                    (1, true) => self.whole_square(&light, left + x * 2, top + y * 2),
                    (1, false) => self.at(&light, &green, left + x, top + y),
                    _ => {
                        let at = ((top + y) * self.lit[2] + left + x) * 3;
                        [light[at], light[at + 1], light[at + 2]]
                    }
                };
                let wide = colors.map(|[r, g, b]| r * seen[0] + g * seen[1] + b * seen[2]);
                let toned = tone(wide, &tones);
                for (to, light) in pixel.iter_mut().zip(toned) {
                    *to = shades[(light * (STEPS - 1) as f32 + 0.5) as usize];
                }
            }
        });
        Ok((to_width as u32, to_height as u32, rgba))
    }

    /// How much light there was at each place that has seen any, as a part of what's white.
    fn light(&self) -> Result<Vec<f32>> {
        let numbers = self.numbers()?;
        let [left, top, width, height] = self.lit;
        let planes = self.planes;
        let (rows, columns) = self.black_size;
        let darkest = self.black.iter().copied().fold(0.0, f32::max);
        let scale = 1.0 / (self.white - darkest);
        let by = self.neutral.map(|part| 1.0 / part as f32);
        let mut light = vec![0f32; width * height * planes];
        let lines = light.par_chunks_mut(width * planes).enumerate();
        lines.for_each(|(y, line)| {
            let from = ((top + y) * self.width + left) * planes;
            let seen = &numbers[from..][..width * planes];
            for (at, (to, number)) in line.iter_mut().zip(seen).enumerate() {
                let (x, plane) = (at / planes, at % planes);
                let number = match self.bends.last() {
                    Some(last) => *self.bends.get(*number as usize).unwrap_or(last),
                    None => *number,
                };
                let black = (y % rows * columns + x % columns) * planes + plane;
                *to = (f32::from(number) - self.black[black]) * scale;
            }
            // White is white now. What's brighter has lost its color anyway.
            for (at, to) in line.iter_mut().enumerate() {
                let color = match planes {
                    1 => self.color(at, y),
                    _ => at % 3,
                };
                *to = (*to * by[color]).min(1.0);
            }
            // The lens only dimmed the rest, which still has its color.
            for gains in &self.gains {
                gains.brighten(line, y, (width, height), planes);
            }
        });
        Ok(light)
    }

    fn color(&self, x: usize, y: usize) -> usize {
        self.pattern[y % 2 * 2 + x % 2]
    }

    /// The mean of a square that has all three.
    fn whole_square(&self, light: &[f32], x: usize, y: usize) -> [f32; 3] {
        let mut sums = [0.0; 3];
        for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
            sums[self.color(x, y)] += light[y * self.lit[2] + x];
        }
        [sums[0], sums[1] / 2.0, sums[2]]
    }

    /// A place nearby. What's beyond an edge is as on this side of it, two by two.
    fn beside(&self, x: usize, y: usize, right: isize, down: isize) -> usize {
        let inside = |at: isize, size: usize| {
            let last = size as isize - 1;
            (if at > last { 2 * last - at } else { at.abs() }) as usize
        };
        let (x, y) = (x as isize + right, y as isize + down);
        inside(y, self.lit[3]) * self.lit[2] + inside(x, self.lit[2])
    }

    /// Green for each place. Where the sensor saw another color, it comes from both sides, or
    /// from above and below: more from where there's less of a change, so that edges stay
    /// what they are. That's about how Hamilton and Adams did it in 1997.
    fn green(&self, light: &[f32]) -> Vec<f32> {
        let width = self.lit[2];
        let mut green = light.to_vec();
        let lines = green.par_chunks_mut(width).enumerate();
        lines.for_each(|(y, line)| {
            for x in (usize::from(self.color(0, y) == 1)..width).step_by(2) {
                let here = light[y * width + x];
                let along = |right: isize, down: isize| {
                    let see = |far: isize| light[self.beside(x, y, right * far, down * far)];
                    let bend = 2.0 * here - see(-2) - see(2);
                    let change = (see(-1) - see(1)).abs() + bend.abs() + 1e-4;
                    ((see(-1) + see(1)) / 2.0 + bend / 4.0, change.powi(-2))
                };
                let (across, down) = (along(1, 0), along(0, 1));
                let sum = across.0 * across.1 + down.0 * down.1;
                line[x] = (sum / (across.1 + down.1)).clamp(0.0, 1.0);
            }
        });
        green
    }

    /// The color at a place, of which the sensor only saw one part. How red and blue differ
    /// from green is as around it.
    fn at(&self, light: &[f32], green: &[f32], x: usize, y: usize) -> [f32; 3] {
        let at = y * self.lit[2] + x;
        let mean = |places: &[(isize, isize)]| {
            let differ = places.iter().map(|(right, down)| {
                let at = self.beside(x, y, *right, *down);
                light[at] - green[at]
            });
            green[at] + differ.sum::<f32>() / places.len() as f32
        };
        let mut found = [green[at]; 3];
        let color = self.color(x, y);
        if color == 1 {
            let beside = self.color(x + 1, y);
            found[beside] = mean(&[(-1, 0), (1, 0)]);
            found[2 - beside] = mean(&[(0, -1), (0, 1)]);
        } else {
            found[color] = light[at];
            found[2 - color] = mean(&[(-1, -1), (1, -1), (-1, 1), (1, 1)]);
        }
        found
    }

    /// What the file says for each place, row by row.
    fn numbers(&self) -> Result<Vec<u16>> {
        let (wide, high) = self.part;
        let across = self.width.div_ceil(wide);
        let planes = self.planes;
        let bytes = self.file.bytes();
        let unpack = |range: &Range<usize>| -> Result<Vec<u16>> {
            let part = bytes.get(range.clone()).context("the file is cut off")?;
            match self.packed {
                Packed::Lossless => lossless(part, wide * high * planes),
                Packed::Not => Ok(unpacked(part, wide * planes, self.bits, self.file.is_big())),
            }
        };
        let mut numbers = vec![0; self.width * self.height * planes];
        // One row of parts after the other, so that each thread has lines of its own.
        let bands = numbers.par_chunks_mut(high * self.width * planes);
        bands.enumerate().try_for_each(|(band, lines)| {
            let parts = &self.parts[band * across..(band + 1) * across];
            for (at, part) in parts.iter().enumerate() {
                let part = unpack(part)?;
                let from = at * wide * planes;
                let size = (wide * planes).min(self.width * planes - from);
                let lines = lines.chunks_exact_mut(self.width * planes);
                let mut rows = part.chunks_exact(wide * planes);
                for line in lines {
                    let row = rows.next().context("some of it is missing")?;
                    line[from..from + size].copy_from_slice(&row[..size]);
                }
            }
            anyhow::Ok(())
        })?;
        Ok(numbers)
    }
}

/// Numbers that aren't packed. Each row starts with a new byte.
fn unpacked(bytes: &[u8], wide: usize, bits: usize, big: bool) -> Vec<u16> {
    let row = (wide * bits).div_ceil(8);
    let rows = bytes.chunks_exact(row);
    match bits {
        8 => bytes.iter().map(|byte| u16::from(*byte)).collect(),
        16 => {
            let all = bytes.as_chunks::<2>().0.iter();
            let read = if big {
                u16::from_be_bytes
            } else {
                u16::from_le_bytes
            };
            all.map(|two| read(*two)).collect()
        }
        _ => {
            let read = |row: &[u8], at: usize| {
                let bit = at * bits;
                let byte = |more: usize| u32::from(*row.get(bit / 8 + more).unwrap_or(&0));
                let three = byte(0) << 16 | byte(1) << 8 | byte(2);
                (three >> (24 - bit % 8 - bits) & ((1 << bits) - 1)) as u16
            };
            rows.flat_map(|row| (0..wide).map(move |at| read(row, at)))
                .collect()
        }
    }
}

/// The bits of a JPEG, which has a zero after each byte that could be something else.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
    held: u64,
    count: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.count <= 48 {
            let byte = match self.bytes.get(self.at) {
                Some(0xff) => match self.bytes.get(self.at + 1) {
                    Some(0) => {
                        self.at += 2;
                        0xff
                    }
                    // After the end, or before something else, there's nothing but zeros.
                    _ => 0,
                },
                Some(byte) => {
                    self.at += 1;
                    *byte
                }
                None => 0,
            };
            self.held = self.held << 8 | u64::from(byte);
            self.count += 8;
        }
    }

    fn see(&mut self, bits: u32) -> u32 {
        if self.count < bits {
            self.fill();
        }
        (self.held >> (self.count - bits)) as u32 & ((1 << bits) - 1)
    }

    fn take(&mut self, bits: u32) -> u32 {
        if bits == 0 {
            return 0;
        }
        let seen = self.see(bits);
        self.count -= bits;
        seen
    }

    /// Goes on after a mark between parts that don't know of each other.
    fn restart(&mut self) {
        (self.held, self.count) = (0, 0);
        let rest = self.bytes.get(self.at..).unwrap_or_default();
        let mark = rest
            .windows(2)
            .position(|two| two[0] == 0xff && matches!(two[1], 0xd0..=0xd7));
        self.at += mark.map_or(rest.len(), |mark| mark + 2);
    }
}

/// Unpacks a JPEG that keeps every bit. Each number only says how far it is from what those
/// before it would make of it.
fn lossless(jpeg: &[u8], most: usize) -> Result<Vec<u16>> {
    /// How long a code is, and how many bits come after it, for any 16 bits.
    type Codes = Vec<(u8, u8)>;
    let mut codes: [Option<Codes>; 4] = Default::default();
    let mut rest = jpeg.strip_prefix(&[0xff, 0xd8]).context("no JPEG")?;
    let (mut frame, mut every) = (None, 0);
    loop {
        let &[0xff, mark, high, low] = rest.first_chunk().context("it's cut off")? else {
            bail!("it's damaged");
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        let inside = rest.get(4..2 + length).context("it's cut off")?;
        rest = &rest[2 + length..];
        match mark {
            0xc3 => {
                let &[bits, a, b, c, d, colors] = inside.first_chunk().context("no size")?;
                let size = [[a, b], [c, d]].map(|two| usize::from(u16::from_be_bytes(two)));
                let names: Vec<u8> = inside[6..].chunks(3).map(|color| color[0]).collect();
                ensure!(
                    (2..=16).contains(&bits) && names.len() == usize::from(colors),
                    "it's damaged"
                );
                frame = Some((u32::from(bits), size[1], size[0], names));
            }
            0xc4 => {
                let mut tables = inside;
                while let Some((&[name], more)) = tables.split_first_chunk::<1>() {
                    let (counts, more) = more.split_first_chunk::<16>().context("no codes")?;
                    let count = counts.iter().map(|n| usize::from(*n)).sum();
                    let (values, more) = more.split_at_checked(count).context("no codes")?;
                    tables = more;
                    let mut all = Vec::with_capacity(1 << 16);
                    let mut values = values.iter();
                    for (length, count) in (1..).zip(counts) {
                        for value in values.by_ref().take(usize::from(*count)) {
                            ensure!(*value <= 16, "it's damaged");
                            let to = all.len() + (1 << (16 - length));
                            ensure!(to <= 1 << 16, "it's damaged");
                            all.resize(to, (length, *value));
                        }
                    }
                    all.resize(1 << 16, (16, 0));
                    *codes.get_mut(usize::from(name & 15)).context("no codes")? = Some(all);
                }
            }
            0xdd => {
                every = usize::from(u16::from_be_bytes([
                    *inside.first().context("")?,
                    *inside.get(1).context("")?,
                ]))
            }
            0xda => {
                let (bits, width, height, names) = frame.context("no size")?;
                let count = usize::from(*inside.first().context("no colors")?);
                ensure!(
                    count == names.len()
                        && (1..=4).contains(&count)
                        && inside.len() >= count * 2 + 4,
                    "colors apart from each other"
                );
                let own = names.iter().map(|name| {
                    let mut all = inside[1..][..count * 2].as_chunks::<2>().0.iter();
                    let table = all.find(|one| one[0] == *name)?[1] >> 4;
                    codes.get(usize::from(table))?.as_ref()
                });
                let own: Vec<&Codes> = own.collect::<Option<_>>().context("no codes")?;
                let (way, fewer) = (inside[1 + count * 2], u32::from(inside[3 + count * 2] & 15));
                ensure!((1..=7).contains(&way) && fewer < bits, "it's damaged");
                let size = width * height * count;
                ensure!((1..=most).contains(&size), "another size");
                let mut bits_of = Bits {
                    bytes: rest,
                    at: 0,
                    held: 0,
                    count: 0,
                };
                let wide = width * count;
                let mut all = vec![0u16; size];
                let middle = 1i32 << (bits - fewer - 1);
                // Where the last part without any before it began.
                let mut began = 0;
                for place in 0..width * height {
                    if every > 0 && place > 0 && place.is_multiple_of(every) {
                        bits_of.restart();
                        began = place;
                    }
                    for (color, codes) in own.iter().enumerate() {
                        let at = place * count + color;
                        let (length, more) = codes[bits_of.see(16) as usize];
                        bits_of.count -= u32::from(length);
                        let off = match more {
                            16 => 32_768,
                            0 => 0,
                            more => {
                                let more = u32::from(more);
                                let value = bits_of.take(more) as i32;
                                if value < 1 << (more - 1) {
                                    value - (1 << more) + 1
                                } else {
                                    value
                                }
                            }
                        };
                        let (x, is_first) = (place % width, place < began + width);
                        let left = |all: &[u16]| i32::from(all[at - count]);
                        let above = |all: &[u16]| i32::from(all[at - wide]);
                        let guess = match (x, is_first) {
                            (_, true) if place == began => middle,
                            (0, _) => above(&all),
                            (_, true) => left(&all),
                            _ => {
                                let (a, b) = (left(&all), above(&all));
                                let c = i32::from(all[at - wide - count]);
                                match way {
                                    1 => a,
                                    2 => b,
                                    3 => c,
                                    4 => a + b - c,
                                    5 => a + ((b - c) >> 1),
                                    6 => b + ((a - c) >> 1),
                                    _ => (a + b) >> 1,
                                }
                            }
                        };
                        all[at] = (guess + off) as u16;
                    }
                }
                if fewer > 0 {
                    all.iter_mut().for_each(|number| *number <<= fewer);
                }
                return Ok(all);
            }
            0xc0..=0xcf => bail!("it's packed in a way that isn't known here"),
            _ => {}
        }
    }
}

/// What has to be done to a photo before it has colors. Of that, only what lenses take
/// away is known here. The rest can be left out, or else it would say so.
fn gains(list: &[u8]) -> Vec<Gains> {
    let long = |at: usize| Some(u32::from_be_bytes(*list.get(at..)?.first_chunk()?) as usize);
    let real = |at: usize| Some(f64::from_be_bytes(*list.get(at..)?.first_chunk()?));
    let mut all = Vec::new();
    let mut at = 4;
    for _ in 0..long(0).unwrap_or(0).min(64) {
        let Some((kind, size)) = long(at).zip(long(at + 12)) else {
            break;
        };
        let from = at + 16;
        at = from + size;
        if kind != 9 {
            continue;
        }
        let gains = || {
            let whole = |number: usize| long(from + number * 4);
            let points = (whole(8)?, whole(9)?);
            let planes = whole(18)?;
            let count = points.0.checked_mul(points.1)?.checked_mul(planes)?;
            let numbers = list.get(from + 76..from + 76 + count.checked_mul(4)?)?;
            let numbers = numbers.as_chunks::<4>().0.iter();
            let plane = whole(4)?;
            (count > 0).then_some(Gains {
                area: [whole(0)?, whole(1)?, whole(2)?, whole(3)?],
                every: (whole(6)?.max(1), whole(7)?.max(1)),
                plane: plane..plane.checked_add(whole(5)?)?,
                points,
                apart: (real(from + 40)?, real(from + 48)?),
                first: (real(from + 56)?, real(from + 64)?),
                planes,
                by: numbers.map(|four| f32::from_be_bytes(*four)).collect(),
            })
        };
        all.extend(gains());
    }
    all
}

impl Gains {
    /// Does that to a line of the photo, which has this size in all.
    fn brighten(&self, line: &mut [f32], y: usize, (width, height): (usize, usize), planes: usize) {
        let [top, left, bottom, right] = self.area;
        if y < top || y >= bottom || !(y - top).is_multiple_of(self.every.0) {
            return;
        }
        // Between which two it is, and how far it is to the second.
        let between = |at: usize, size: usize, first: f64, apart: f64, count: usize| {
            let at = ((at as f64 + 0.5) / size as f64 - first) / apart;
            let at = if at.is_finite() { at } else { 0.0 };
            let at = at.clamp(0.0, (count - 1) as f64);
            let low = (at as usize).min(count.saturating_sub(2));
            (low, (low + 1).min(count - 1), (at - low as f64) as f32)
        };
        let (rows, columns) = self.points;
        let (up, down, far_down) = between(y, height, self.first.0, self.apart.0, rows);
        for x in (left..right.min(width)).step_by(self.every.1) {
            let (before, after, far) = between(x, width, self.first.1, self.apart.1, columns);
            for plane in self.plane.start..self.plane.end.min(planes) {
                let own = (plane - self.plane.start).min(self.planes - 1);
                let by = |row: usize, column: usize| {
                    self.by[(row * columns + column) * self.planes + own]
                };
                let across = |row: usize| by(row, before) * (1.0 - far) + by(row, after) * far;
                let gain = across(up) * (1.0 - far_down) + across(down) * far_down;
                line[x * planes + plane] *= gain;
            }
        }
    }
}

fn times(one: Matrix, other: Matrix) -> Matrix {
    one.map(|row| [0, 1, 2].map(|column| (0..3).map(|i| row[i] * other[i][column]).sum()))
}

fn through(matrix: Matrix, color: Color) -> Color {
    matrix.map(|row| (0..3).map(|i| row[i] * color[i]).sum())
}

fn only(scale: Color) -> Matrix {
    [0, 1, 2].map(|row| [0, 1, 2].map(|column| if row == column { scale[row] } else { 0.0 }))
}

fn inverse(m: Matrix) -> Option<Matrix> {
    let part = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    let parts = [
        [part(1, 1, 2, 2), -part(0, 1, 2, 2), part(0, 1, 1, 2)],
        [-part(1, 0, 2, 2), part(0, 0, 2, 2), -part(0, 0, 1, 2)],
        [part(1, 0, 2, 1), -part(0, 0, 2, 1), part(0, 0, 1, 1)],
    ];
    let whole: f64 = (0..3).map(|i| m[0][i] * parts[i][0]).sum();
    (whole.abs() > 1e-9).then(|| parts.map(|row| row.map(|v| v / whole)))
}

/// How warm a light is, in kelvin, for the numbers that files have for some.
fn warmth(light: i64) -> f64 {
    match light {
        3 | 17 => 2856.0,
        24 => 3200.0,
        2 | 14 => 4150.0,
        15 => 3525.0,
        18 => 4874.0,
        13 | 23 => 5003.0,
        12 => 6400.0,
        10 | 19 => 6774.0,
        21 => 6504.0,
        11 | 22 => 7504.0,
        _ => 5503.0,
    }
}

/// What white is like for the sensor, and what its colors mean: from those in which white
/// is as bright as it gets, to those of Display P3.
fn colors(lists: &Lists) -> Result<(Color, Matrix)> {
    let same = only([1.0; 3]);
    let first = lists
        .matrix(50721)
        .context("it doesn't say what its colors mean")?;
    let second = lists.matrix(50722);
    let [warm, cool] = [50778, 50779].map(|tag| warmth(lists.one(tag).unwrap_or(0.0) as i64));
    // Between what it says for two kinds of light, it's what's nearer.
    let mix = |kelvin: f64, one: Matrix, other: Option<Matrix>| {
        let Some(other) = other.filter(|_| warm != cool) else {
            return one;
        };
        let far = (1.0 / kelvin - 1.0 / cool) / (1.0 / warm - 1.0 / cool);
        let far = far.clamp(0.0, 1.0);
        [0, 1, 2].map(|r| [0, 1, 2].map(|c| one[r][c] * far + other[r][c] * (1.0 - far)))
    };
    let balance = lists.all(50727).and_then(|all| all.try_into().ok());
    let balance = only(balance.unwrap_or([1.0; 3]));
    let calibrations = [50723, 50724].map(|tag| lists.matrix(tag).unwrap_or(same));
    let calibration = |kelvin| times(balance, mix(kelvin, calibrations[0], Some(calibrations[1])));

    let neutral = lists.all(50728).and_then(|all| <Color>::try_from(all).ok());
    let neutral = neutral.filter(|all| all.iter().all(|part| *part > 0.0));
    // Which white that is, and so which light there was. Each says something about the other.
    let mut kelvin = 5003.0;
    let mut white = DAYLIGHT;
    if let Some(neutral) = neutral {
        for _ in 0..20 {
            let to_sensor = times(calibration(kelvin), mix(kelvin, first, second));
            let found = through(inverse(to_sensor).context("no colors")?, neutral);
            white = found.map(|part| part / found[1]);
            let sum: f64 = white.iter().sum();
            let (x, y) = (white[0] / sum, white[1] / sum);
            // What McCamy found in 1992.
            let n = (x - 0.3320) / (0.1858 - y);
            let now = ((449.0 * n + 3525.0) * n + 6823.3) * n + 5520.33;
            let now = now.clamp(1500.0, 20_000.0);
            if (now - kelvin).abs() < 1.0 {
                break;
            }
            kelvin = now;
        }
    }
    let calibration = calibration(kelvin);
    let to_sensor = times(calibration, mix(kelvin, first, second));
    let neutral = neutral.unwrap_or_else(|| through(to_sensor, DAYLIGHT));
    let most = neutral.iter().copied().fold(0.0, f64::max);
    let neutral = neutral.map(|part| part / most);
    ensure!(neutral.iter().all(|part| *part > 0.0), "no colors");

    let forward = lists
        .matrix(50964)
        .map(|one| mix(kelvin, one, lists.matrix(50965)));
    let to_daylight = match forward {
        Some(forward) => {
            let plain = inverse(calibration).context("no colors")?;
            let own = through(plain, neutral).map(|part| 1.0 / part);
            times(times(forward, only(own)), times(plain, only(neutral)))
        }
        None => {
            let from_sensor = inverse(to_sensor).context("no colors")?;
            let eyes = [DAYLIGHT, white].map(|white| through(BRADFORD, white));
            let adapt = only([0, 1, 2].map(|i| eyes[0][i] / eyes[1][i]));
            let back = inverse(BRADFORD).expect("it has one");
            let adapt = times(times(back, adapt), BRADFORD);
            times(times(adapt, from_sensor), only(neutral))
        }
    };
    let colors = times(TO_WIDE, to_daylight);
    // White is as bright as it gets, and there's no color in it.
    let white = through(colors, [1.0; 3]);
    let colors = [0, 1, 2].map(|row| colors[row].map(|part| part / white[row]));
    Ok((neutral, colors))
}

const STEPS: usize = 1 << 14;

fn steps() -> impl Iterator<Item = f64> {
    (0..STEPS).map(|step| step as f64 / (STEPS - 1) as f64)
}

/// What's darker than this is black, as a part of what's white to the sensor.
const DARKEST: f64 = 0.004;

/// How bright something is in the photo, for what the sensor saw. As it was, it would look
/// dull, so nearly all of it gets brighter, and what's dark darker. That's what ImageIO
/// makes of a scale of greys.
fn tones(brighter: f32) -> Vec<f32> {
    let tone = |light: f64| {
        let light = (light - DARKEST) * f64::from(brighter);
        let seen = shade(light.clamp(0.0, 1.0));
        let more = -0.6 + 4.42 * seen - 3.21 * seen * seen;
        light_of(seen + seen * (1.0 - seen) * more) as f32
    };
    steps().map(tone).collect()
}

/// How bright something looks, for how much light there is.
fn shade(light: f64) -> f64 {
    match light {
        ..=0.003_130_8 => light * 12.92,
        _ => 1.055 * light.powf(1.0 / 2.4) - 0.055,
    }
}

fn light_of(shade: f64) -> f64 {
    match shade {
        ..=0.040_45 => shade / 12.92,
        _ => ((shade + 0.055) / 1.055).powf(2.4),
    }
}

/// The bytes for how bright something is.
fn shades() -> Vec<u8> {
    steps()
        .map(|light| (shade(light) * 255.0).round() as u8)
        .collect()
}

/// Goes through the tones with the brightest and the darkest part of a color. The third
/// stays as far between them as it was, so that it's the same color.
fn tone(color: [f32; 3], tones: &[f32]) -> [f32; 3] {
    let look_up = |light: f32| {
        let at = light.clamp(0.0, 1.0) * (STEPS - 1) as f32;
        let low = at as usize;
        let high = (low + 1).min(STEPS - 1);
        tones[low] + (tones[high] - tones[low]) * (at - low as f32)
    };
    let most = color[0].max(color[1]).max(color[2]);
    let least = color[0].min(color[1]).min(color[2]);
    let (to_most, to_least) = (look_up(most), look_up(least));
    let scale = match most - least > 1e-6 {
        true => (to_most - to_least) / (most.min(1.0) - least.max(0.0)).max(1e-6),
        false => 0.0,
    };
    color.map(|part| (to_least + (part.clamp(0.0, 1.0) - least.max(0.0)) * scale).clamp(0.0, 1.0))
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// What a phone makes of light.
    const TO_SENSOR: Matrix = [
        [0.7527, -0.2068, -0.0910],
        [-0.5955, 1.4310, 0.1737],
        [-0.2481, 0.3391, 0.5873],
    ];
    const NEUTRAL: Color = [0.5, 1.0, 0.625];
    const BLACK: f64 = 64.0;
    const WHITE: f64 = 1023.0;
    pub const SIZE: (usize, usize) = (400, 300);

    /// How it's written into the file.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Way {
        Whole,
        /// Ten bits for each number.
        Tight,
        /// Tiles of 128 by 128, each a JPEG that keeps every bit.
        Tiles,
    }

    /// Even parts with colors, as parts of what's white.
    pub fn scene(x: usize, y: usize) -> Color {
        let light = 0.08 + 0.3 * (y / 100) as f64;
        match x / 100 {
            0 => [light; 3],
            1 => [light, light * 0.4, light * 0.3],
            2 => [light * 0.4, light * 0.9, light * 0.4],
            _ => [light * 0.4, light * 0.5, light],
        }
    }

    /// A JPEG with two colors, which are every other number, and a guess from both sides.
    fn packed(numbers: &[u16], side: usize) -> Vec<u8> {
        let wide = (side / 2) as u16;
        let mut out = vec![0xff, 0xd8, 0xff, 0xc4, 0, 36, 0];
        // All of them have five bits, and say how many more there are.
        out.extend([0, 0, 0, 0, 17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend(0..17);
        out.extend([0xff, 0xc3, 0, 14, 16]);
        out.extend([(side as u16).to_be_bytes(), wide.to_be_bytes()].concat());
        out.extend([2, 0, 0x11, 0, 1, 0x11, 0]);
        out.extend([0xff, 0xda, 0, 10, 2, 0, 0, 1, 0, 6, 0, 0]);
        let (mut held, mut count) = (0u64, 0);
        let mut bytes = Vec::new();
        for (at, number) in numbers.iter().enumerate() {
            let (x, y) = (at % side, at / side);
            let see = |left: usize, up: usize| i32::from(numbers[at - left - up * side]);
            let guess = match (x, y) {
                (0..2, 0) => 1 << 15,
                (_, 0) => see(2, 0),
                (0..2, _) => see(0, 1),
                _ => see(0, 1) + ((see(2, 0) - see(2, 1)) >> 1),
            };
            let off = i32::from(*number) - guess;
            let bits = 32 - off.unsigned_abs().leading_zeros();
            let more = if off < 0 { off + (1 << bits) - 1 } else { off };
            held = held << (5 + bits) | u64::from(bits) << bits | more as u64;
            count += 5 + bits;
            while count >= 8 {
                count -= 8;
                let byte = (held >> count) as u8;
                bytes.push(byte);
                bytes.extend((byte == 0xff).then_some(0));
            }
        }
        bytes.push((held << (8 - count)) as u8);
        [&out[..], &bytes, &[0xff, 0xd9]].concat()
    }

    /// The file of a phone that saw this, as parts of what's white. `dimmed` is how much of
    /// the light comes through the lens, from the left to the right.
    pub fn dng(
        way: Way,
        size: (usize, usize),
        scene: impl Fn(usize, usize) -> Color,
        dimmed: [f64; 2],
        jpeg: &[u8],
    ) -> Vec<u8> {
        // What's around the photo: a row above it, which even saw light, and more behind it.
        let (wide, high) = (size.0 + 16, size.1 + 4);
        // Back from the colors of Display P3 to those of the sensor.
        let (_, colors) = known();
        let back = inverse(colors).unwrap();
        let mut numbers = vec![0u16; wide * high];
        for (at, number) in numbers.iter_mut().enumerate() {
            let (x, y) = (at % wide, (at / wide).saturating_sub(1));
            let seen = through(back, scene(x.min(size.0 - 1), y.min(size.1 - 1)));
            let color = [2, 1, 1, 0][y % 2 * 2 + x % 2];
            let far = (x as f64 + 0.5) / wide as f64;
            let lens = 1.0 / (1.0 / dimmed[0] * (1.0 - far) + 1.0 / dimmed[1] * far);
            let light = (seen[color] * NEUTRAL[color] * lens).clamp(0.0, 1.0);
            *number = (BLACK + light * (WHITE - BLACK)).round() as u16;
        }
        let parts: Vec<Vec<u8>> = match way {
            Way::Whole => vec![numbers.iter().flat_map(|n| n.to_le_bytes()).collect()],
            Way::Tight => vec![
                numbers
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|four| {
                        let all = four.iter().fold(0u64, |all, n| all << 10 | u64::from(*n));
                        all.to_be_bytes()[3..].to_vec()
                    })
                    .collect(),
            ],
            Way::Tiles => (0..high.div_ceil(128))
                .flat_map(|row| (0..wide.div_ceil(128)).map(move |column| (row, column)))
                .map(|(row, column)| {
                    let inside = |at: usize| {
                        let x = (column * 128 + at % 128).min(wide - 1);
                        let y = (row * 128 + at / 128).min(high - 1);
                        numbers[y * wide + x]
                    };
                    packed(&(0..128 * 128).map(inside).collect::<Vec<_>>(), 128)
                })
                .collect(),
        };

        // Lenses take a part of the light, and the list says how to bring it back.
        let mut list = [1u32, 9, 0x0103_0000, 0, 76 + 8]
            .map(u32::to_be_bytes)
            .concat();
        let area = [0, 0, high - 1, wide, 0, 1, 1, 1, 1, 2];
        list.extend(area.map(|n| (n as u32).to_be_bytes()).concat());
        list.extend([1.0f64, 1.0, 0.0, 0.0].map(f64::to_be_bytes).concat());
        list.extend(1u32.to_be_bytes());
        list.extend(
            dimmed
                .map(|part| (1.0 / part) as f32)
                .map(f32::to_be_bytes)
                .concat(),
        );

        let long = |n: usize| (n as u32).to_le_bytes().to_vec();
        let ratio = |v: f64| [(v * 1e6) as i32, 1_000_000].map(i32::to_le_bytes).concat();
        let ratios = |all: &[f64]| all.iter().flat_map(|v| ratio(*v)).collect::<Vec<u8>>();
        // Where the parts are is only known once everything in front of them is.
        let file = |from: usize| {
            let starts = parts.iter().scan(from, |at, part| {
                let start = *at;
                *at += part.len();
                Some(start)
            });
            let starts: Vec<u8> = starts.flat_map(long).collect();
            let sizes: Vec<u8> = parts.iter().flat_map(|part| long(part.len())).collect();
            let bits = if way == Way::Tight { 10u16 } else { 16 };
            let packed = if way == Way::Tiles { 7u16 } else { 1 };
            let short = |n: u16| n.to_le_bytes().to_vec();
            let mut all: Vec<(u16, u16, Vec<u8>)> = vec![
                (0xfe, 4, long(0)),
                (0x100, 4, long(wide)),
                (0x101, 4, long(high)),
                (0x102, 3, short(bits)),
                (0x103, 3, short(packed)),
                (0x106, 3, short(32803)),
                (0x10f, 2, b"Phone\0".to_vec()),
                (0x110, 2, b"One\0".to_vec()),
                (0x112, 3, short(6)),
                (0x115, 3, short(1)),
            ];
            if way == Way::Tiles {
                all.push((0x142, 4, long(128)));
                all.push((0x143, 4, long(128)));
                all.push((0x144, 4, starts));
                all.push((0x145, 4, sizes));
            } else {
                all.push((0x111, 4, starts));
                all.push((0x116, 4, long(high)));
                all.push((0x117, 4, sizes));
            }
            if !jpeg.is_empty() {
                let from = from + parts.iter().map(Vec::len).sum::<usize>();
                all.push((0x201, 4, long(from)));
                all.push((0x202, 4, long(jpeg.len())));
            }
            all.extend([
                (33421, 3, [2u16, 2].map(u16::to_le_bytes).concat()),
                (33422, 1, vec![2, 1, 1, 0]),
                (50706, 1, vec![1, 4, 0, 0]),
                (50707, 1, vec![1, 1, 0, 0]),
                (50708, 2, b"Phone One\0".to_vec()),
                (50714, 5, ratio(BLACK)),
                (50717, 3, short(WHITE as u16)),
                (50719, 5, ratios(&[0.0, 0.0])),
                (50720, 5, ratios(&[size.0 as f64, size.1 as f64])),
                (50721, 10, ratios(TO_SENSOR.as_flattened())),
                (50728, 5, ratios(&NEUTRAL)),
                (50730, 10, ratio(0.0)),
                (50778, 3, short(21)),
                (50829, 4, [1, 0, high, wide].map(long).concat()),
                (51009, 7, list.clone()),
            ]);
            all.sort_by_key(|entry| entry.0);
            let mut head = b"II\x2a\0\x08\0\0\0".to_vec();
            head.extend((all.len() as u16).to_le_bytes());
            let mut behind = Vec::new();
            let start = 8 + 2 + all.len() * 12 + 4;
            for (tag, kind, value) in &all {
                let one = match kind {
                    1 | 2 | 7 => 1,
                    3 => 2,
                    4 => 4,
                    _ => 8,
                };
                head.extend([tag.to_le_bytes(), kind.to_le_bytes()].concat());
                head.extend(long(value.len() / one));
                if value.len() > 4 {
                    head.extend(long(start + behind.len()));
                    behind.extend(value);
                    behind.resize(behind.len().next_multiple_of(2), 0);
                } else {
                    head.extend(value);
                    head.resize(head.len() + 4 - value.len(), 0);
                }
            }
            head.extend([0; 4]);
            [head, behind].concat()
        };
        let head = file(file(0).len());
        [&head[..], &parts.concat(), jpeg].concat()
    }

    /// What's said about colors in that file.
    fn known() -> (Color, Matrix) {
        // There's only that in it, and nobody looks at what the sensor saw.
        let ratios = |all: &[f64]| {
            let all = all.iter().map(|v| [(v * 1e6) as i32, 1_000_000]);
            all.flatten()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let mut file = b"II\x2a\0\x08\0\0\0\x02\0".to_vec();
        for (tag, count, at) in [(50721u16, 9u32, 38u32), (50728, 3, 38 + 72)] {
            file.extend([tag.to_le_bytes(), 10u16.to_le_bytes()].concat());
            file.extend([count, at].map(u32::to_le_bytes).concat());
        }
        file.extend([0; 4]);
        file.extend(ratios(TO_SENSOR.as_flattened()));
        file.extend(ratios(&NEUTRAL));
        let file = Exif::new(&file).unwrap();
        let top = file.list(8, 0);
        let lists = Lists {
            file: &file,
            top,
            own: Vec::new(),
        };
        colors(&lists).unwrap()
    }

    /// What the middle of a part of the scene should look like.
    fn wanted(x: usize, y: usize) -> [u8; 3] {
        let light = scene(x, y).map(|part| part as f32);
        let (tones, shades) = (tones(1.0), shades());
        tone(light, &tones).map(|v| shades[(v * (STEPS - 1) as f32 + 0.5) as usize])
    }

    #[test]
    fn colors_come_out_as_they_were() {
        for way in [Way::Whole, Way::Tight, Way::Tiles] {
            for dimmed in [[1.0, 1.0], [0.5, 1.0]] {
                let file = dng(way, SIZE, scene, dimmed, &[]);
                let negative = Negative::new(&file).unwrap().unwrap();
                assert_eq!(negative.size(), (400, 300));
                let about = negative.exif().about();
                assert_eq!(
                    (about.model.as_deref(), about.orientation),
                    (Some("One"), 6)
                );
                for (longest, part) in [(400, 1), (200, 2)] {
                    let (width, height, rgba) = negative.develop(longest).unwrap();
                    assert_eq!((width, height), (400 / part, 300 / part));
                    for (x, y) in (0..4).flat_map(|x| (0..3).map(move |y| (x, y))) {
                        let (x, y) = (50 + x * 100, 50 + y * 100);
                        let at = (y / part as usize * width as usize + x / part as usize) * 4;
                        let (seen, wanted) = (&rgba[at..at + 3], wanted(x, y));
                        // The sensor only knows 960 steps of light.
                        let off = seen.iter().zip(wanted).map(|(a, b)| a.abs_diff(b)).max();
                        assert!(
                            off <= Some(4),
                            "{way:?} {dimmed:?} {x},{y}: {seen:?} {wanted:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn edges_are_sharp_and_have_no_colors() {
        let bars = |x: usize, _| [if (x / 20).is_multiple_of(2) { 0.1 } else { 0.5 }; 3];
        let negative = Negative::new(&dng(Way::Whole, SIZE, bars, [1.0; 2], &[])).unwrap();
        let (_, _, rgba) = negative.unwrap().develop(400).unwrap();
        let row = &rgba[150 * 400 * 4..][..400 * 4];
        let row: Vec<[u8; 4]> = row.as_chunks().0.to_vec();
        let [dark, light] = [10, 30].map(|x| row[x][1]);
        for (x, [r, g, b, _]) in row.iter().enumerate().skip(4).take(392) {
            let (far, colorful) = (
                (x % 20).min(19 - x % 20),
                r.abs_diff(*g).max(b.abs_diff(*g)),
            );
            let wanted = if x / 20 % 2 == 0 { dark } else { light };
            if far >= 2 {
                assert!(g.abs_diff(wanted) <= 2 && colorful <= 3, "{x}: {r} {g} {b}");
            }
            // Green is known at every other place, and that's enough to see where it ends.
            assert!(colorful < 40, "{x}: {r} {g} {b}");
        }
    }

    #[test]
    fn what_is_missing_or_wrong_is_an_error() {
        for way in [Way::Whole, Way::Tight, Way::Tiles] {
            let file = dng(way, SIZE, scene, [0.5, 1.0], &[]);
            let open = |file: &[u8]| -> Result<()> {
                let negative = Negative::new(file)?.context("another kind of file")?;
                negative.develop(100).map(|_| ())
            };
            assert!(open(&file).is_ok());
            assert!(open(&file[..file.len() / 2]).is_err());
            // Nothing of it makes this stop, whatever it says.
            for at in (0..1400).step_by(3).chain((1400..file.len()).step_by(3001)) {
                let mut wrong = file.clone();
                for byte in [0, 0xff] {
                    wrong[at] = byte;
                    let _ = open(&wrong);
                }
            }
        }
        // Others aren't for this.
        assert!(Negative::new(b"\xff\xd8\xff").unwrap().is_none());
    }
}
