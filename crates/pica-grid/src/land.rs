//! The world below the photos of the map: land and water, borders, main roads, and
//! the names of countries and towns.
//!
//! It comes with Pica, because asking a service for a map tells it where the user
//! has been. The outlines are from Natural Earth, <https://www.naturalearthdata.com>,
//! which is in the public domain. See `data/pack-land.py`.

use earcut::Earcut;
use pica_library::places::places;
use rayon::prelude::*;
use std::{f64::consts::PI, ops::Range};

static DATA: &[u8] = include_bytes!("../data/land.bin");
/// How wide the world is in pixels when each of these takes over. They leave out
/// what's too small to see then.
pub const DETAILS: [f64; 4] = [0.0, 5_000.0, 20_000.0, 80_000.0];
/// How far outlines can be from where they should be, in pixels.
const OFF: f64 = 0.6;
/// The world is divided into so many parts each way, so that only those in view
/// have to be drawn.
const CELLS: [f32; 4] = [4.0, 8.0, 32.0, 64.0];

/// What the world is made of, from back to front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    Land,
    Built,
    Lakes,
    SmallRoads,
    Roads,
    States,
    Shores,
    Borders,
}

impl Layer {
    pub const ALL: [Self; 8] = [
        Self::Land,
        Self::Built,
        Self::Lakes,
        Self::SmallRoads,
        Self::Roads,
        Self::States,
        Self::Shores,
        Self::Borders,
    ];

    /// Whether it's filled, and not only lines.
    pub fn is_area(self) -> bool {
        matches!(self, Self::Land | Self::Built | Self::Lakes)
    }

    /// How wide the world has to be in points to have room for it.
    pub fn from(self) -> f64 {
        match self {
            Self::Land | Self::Lakes | Self::Shores | Self::Borders => 0.0,
            Self::States => 5_000.0,
            Self::Roads => 9_000.0,
            Self::Built => 12_000.0,
            Self::SmallRoads => 50_000.0,
        }
    }
}

/// Outlines as they come: rings around areas, or lines.
type Shape = Vec<Vec<(f64, f64)>>;

/// Triangles or lines of one layer, for one range of zooms.
#[derive(Debug)]
pub struct Part {
    pub layer: Layer,
    pub detail: usize,
    pub chunks: Vec<Chunk>,
}

/// What's in one part of the world.
#[derive(Clone, Debug)]
pub struct Chunk {
    /// Left, top, right and bottom.
    pub area: [f32; 4],
    /// Which indices, or which lines.
    pub run: Range<u32>,
}

#[derive(Default)]
pub struct Land {
    pub points: Vec<[f32; 2]>,
    /// Three for each triangle.
    pub indices: Vec<u32>,
    /// Both ends of each.
    pub lines: Vec<[f32; 4]>,
    pub parts: Vec<Part>,
}

/// Something with a name on the map.
#[derive(Clone, Copy, Debug)]
pub struct Name {
    pub at: (f64, f64),
    pub name: &'static str,
    /// How wide the world has to be in points to have room for it.
    pub from: f64,
}

pub struct Names {
    /// Those that need less room come first.
    pub countries: Vec<Name>,
    pub towns: Vec<Name>,
}

/// Where a latitude and longitude are on a map that is 1 wide and 1 high, in
/// Mercator's projection. The poles are beyond its edges.
pub fn place((latitude, longitude): (f32, f32)) -> (f64, f64) {
    let up = (latitude as f64).clamp(-85.051, 85.051).to_radians();
    let y = 0.5 - (PI / 4.0 + up / 2.0).tan().ln() / (2.0 * PI);
    let x = longitude as f64 / 360.0 + 0.5;
    (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
}

/// Reads the numbers of the file.
struct Reader {
    data: &'static [u8],
    /// The last point, in thousandths of a degree.
    last: (i32, i32),
}

impl Reader {
    fn take(&mut self, count: usize) -> &'static [u8] {
        let (taken, left) = self.data.split_at(count);
        self.data = left;
        taken
    }

    fn fixed<const N: usize>(&mut self) -> [u8; N] {
        self.take(N).try_into().expect("as many as asked for")
    }

    fn number(&mut self) -> u32 {
        let (mut value, mut shift) = (0, 0);
        loop {
            let [byte] = self.fixed();
            value |= u32::from(byte & 127) << shift;
            shift += 7;
            if byte < 128 {
                return value;
            }
        }
    }

    fn signed(&mut self) -> i32 {
        let value = self.number();
        (value >> 1) as i32 ^ -((value & 1) as i32)
    }

    fn shapes(&mut self) -> Vec<Shape> {
        let count = u32::from_le_bytes(self.fixed());
        let point = |reader: &mut Self| {
            reader.last.0 += reader.signed();
            reader.last.1 += reader.signed();
            let (x, y) = reader.last;
            place((y as f32 / 1000.0, x as f32 / 1000.0))
        };
        let line = |reader: &mut Self| {
            let points = reader.number();
            (0..points).map(|_| point(reader)).collect()
        };
        let shape = |reader: &mut Self| {
            reader.last = (0, 0);
            let lines = reader.number();
            (0..lines).map(|_| line(reader)).collect()
        };
        (0..count).map(|_| shape(self)).collect()
    }
}

/// Leaves out points that are closer than `reach` to the line between others.
fn simpler(points: &[(f64, f64)], reach: f64) -> Vec<(f64, f64)> {
    let Some(last) = points.len().checked_sub(1).filter(|last| *last > 1) else {
        return points.to_vec();
    };
    let mut keep = vec![false; points.len()];
    (keep[0], keep[last]) = (true, true);
    let mut todo = vec![(0, last)];
    while let Some((first, last)) = todo.pop() {
        let ((x, y), (to_x, to_y)) = (points[first], points[last]);
        let (dx, dy) = (to_x - x, to_y - y);
        let long = dx * dx + dy * dy;
        let mut most = (reach * reach, None);
        for (i, point) in points.iter().enumerate().take(last).skip(first + 1) {
            let (px, py) = (point.0 - x, point.1 - y);
            let part = match long > 0.0 {
                true => ((px * dx + py * dy) / long).clamp(0.0, 1.0),
                false => 0.0,
            };
            let far = (px - part * dx).powi(2) + (py - part * dy).powi(2);
            if far > most.0 {
                most = (far, Some(i));
            }
        }
        if let Some(at) = most.1 {
            keep[at] = true;
            todo.extend([(first, at), (at, last)]);
        }
    }
    let kept = points.iter().zip(keep).filter(|(_, keep)| *keep);
    kept.map(|(point, _)| *point).collect()
}

/// Whether something is large enough to be seen.
fn is_seen(ring: &[(f64, f64)], reach: f64) -> bool {
    let (first, far) = (ring[0], 2.0 * reach);
    let is_far = |point: &(f64, f64)| (point.0 - first.0).hypot(point.1 - first.1) >= far;
    reach == 0.0 || ring.iter().any(is_far)
}

/// Cuts an area into triangles.
fn fill(shape: &Shape, reach: f64, ear: &mut Earcut<f64>) -> (Vec<[f32; 2]>, Vec<u32>) {
    let mut points: Vec<[f64; 2]> = Vec::new();
    let mut holes: Vec<u32> = Vec::new();
    for (i, ring) in shape.iter().enumerate() {
        let ring = simpler(ring, reach);
        // The last point is the first one again.
        if ring.len() < 4 || !is_seen(&ring, reach) {
            match i {
                0 => break,
                _ => continue,
            }
        }
        if i > 0 {
            holes.push(points.len() as u32);
        }
        points.extend(ring[1..].iter().map(|(x, y)| [*x, *y]));
    }
    let mut triangles = Vec::new();
    ear.earcut_slice(&points, &holes, &mut triangles);
    let points = points.iter().map(|p| p.map(|v| v as f32)).collect();
    (points, triangles)
}

/// Sorts what there is by where it is, and tells which part of the world has which.
fn chunks<T: Copy + Send + Sync>(
    all: &mut [T],
    cells: f32,
    each: usize,
    corners: impl Fn(&T) -> [f32; 4] + Sync,
) -> Vec<Chunk> {
    let cell = |one: &T| {
        let [left, top, right, bottom] = corners(one);
        let along = |a: f32, b: f32| ((a + b) / 2.0 * cells) as u32;
        (along(top, bottom), along(left, right))
    };
    all.par_sort_unstable_by_key(|one| cell(one));
    let mut start = 0;
    let mut chunks = Vec::new();
    for together in all.chunk_by(|a, b| cell(a) == cell(b)) {
        let areas = together.iter().map(&corners);
        let area = areas.reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        });
        let end = start + (together.len() * each) as u32;
        chunks.push(Chunk {
            area: area.unwrap_or_default(),
            run: start..end,
        });
        start = end;
    }
    chunks
}

impl Land {
    /// Reads all of it, which takes a moment.
    pub fn read() -> Self {
        let mut reader = Reader {
            data: DATA,
            last: (0, 0),
        };
        assert_eq!(&reader.fixed(), b"PICALND1");
        let mut next = || reader.shapes();
        let [land, lakes, built, roads, small_roads, states, borders] =
            std::array::from_fn(|_| next());
        let shores: Vec<Shape> = land.iter().chain(&lakes).cloned().collect();
        let mut all = Self::default();
        for (detail, from) in DETAILS.into_iter().enumerate() {
            let until = DETAILS.get(detail + 1).copied();
            let reach = until.map_or(0.0, |until| OFF / until);
            for (layer, shapes) in [
                (Layer::Land, &land),
                (Layer::Built, &built),
                (Layer::Lakes, &lakes),
                (Layer::SmallRoads, &small_roads),
                (Layer::Roads, &roads),
                (Layer::States, &states),
                (Layer::Shores, &shores),
                (Layer::Borders, &borders),
            ] {
                // There are at most three pixels to a point.
                if until.is_some_and(|until| layer.from() >= until) {
                    continue;
                }
                let _ = from;
                match layer.is_area() {
                    true => all.add_areas(layer, detail, shapes, reach),
                    false => all.add_lines(layer, detail, shapes, reach),
                }
            }
        }
        all
    }

    fn add_areas(&mut self, layer: Layer, detail: usize, shapes: &[Shape], reach: f64) {
        let filled: Vec<_> = shapes
            .par_iter()
            .map_init(Earcut::new, |ear, shape| fill(shape, reach, ear))
            .collect();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        for (points, indices) in filled {
            let first = self.points.len() as u32;
            self.points.extend(points);
            let (three, _) = indices.as_chunks::<3>();
            triangles.extend(three.iter().map(|corners| corners.map(|i| first + i)));
        }
        let points = &self.points;
        let mut parts = chunks(&mut triangles, CELLS[detail], 3, |corners| {
            let [a, b, c] = corners.map(|i| points[i as usize]);
            [
                a[0].min(b[0]).min(c[0]),
                a[1].min(b[1]).min(c[1]),
                a[0].max(b[0]).max(c[0]),
                a[1].max(b[1]).max(c[1]),
            ]
        });
        shift(&mut parts, self.indices.len());
        self.indices.extend(triangles.as_flattened());
        self.parts.push(Part {
            layer,
            detail,
            chunks: parts,
        });
    }

    fn add_lines(&mut self, layer: Layer, detail: usize, shapes: &[Shape], reach: f64) {
        let all: Vec<&Vec<(f64, f64)>> = shapes.iter().flatten().collect();
        // The edge of the map isn't a shore.
        let at_edge = |a: (f64, f64), b: (f64, f64)| {
            let near = |v: f64| !(1e-5..=1.0 - 1e-5).contains(&v);
            near(a.0) && near(b.0) || near(a.1) && near(b.1)
        };
        let cut = |points: &&Vec<(f64, f64)>| -> Vec<[f32; 4]> {
            if points.is_empty() || !is_seen(points, reach) {
                return Vec::new();
            }
            let points = simpler(points, reach);
            let ends = points.array_windows().filter(|[a, b]| !at_edge(*a, *b));
            ends.map(|[a, b]| [a.0, a.1, b.0, b.1].map(|v| v as f32))
                .collect()
        };
        let mut lines: Vec<[f32; 4]> = all.par_iter().flat_map_iter(cut).collect();
        let mut parts = chunks(&mut lines, CELLS[detail], 1, |[x, y, to_x, to_y]| {
            [x.min(*to_x), y.min(*to_y), x.max(*to_x), y.max(*to_y)]
        });
        shift(&mut parts, self.lines.len());
        self.lines.extend(lines);
        self.parts.push(Part {
            layer,
            detail,
            chunks: parts,
        });
    }
}

fn shift(chunks: &mut [Chunk], by: usize) {
    for chunk in chunks {
        chunk.run = chunk.run.start + by as u32..chunk.run.end + by as u32;
    }
}

impl Names {
    pub fn read() -> Self {
        let mut reader = Reader {
            data: DATA,
            last: (0, 0),
        };
        reader.take(8);
        for _ in 0..7 {
            reader.shapes();
        }
        let count = u16::from_le_bytes(reader.fixed());
        let mut country = || {
            let [x, y] = [(); 2].map(|_| i16::from_le_bytes(reader.fixed()) as f32 / 100.0);
            let [least, length] = reader.fixed();
            let name = std::str::from_utf8(reader.take(length as usize));
            Name {
                at: place((y, x)),
                name: name.expect("names are UTF-8"),
                // Maps on the web begin with a world of 256 points, and each step
                // doubles that.
                from: 256.0 * 2f64.powf(least as f64 / 10.0 + 0.3),
            }
        };
        let countries = (0..count).map(|_| country()).collect();
        let places = places();
        let mut towns: Vec<Name> = places
            .towns()
            .map(|town| Name {
                at: place(places.position(town)),
                name: places.name(town),
                from: room_for(places.people(town)),
            })
            .collect();
        towns.par_sort_by(|a, b| a.from.total_cmp(&b.from));
        Self { countries, towns }
    }
}

/// How wide the world has to be in points before a town with so many people is
/// worth its name.
fn room_for(people: f32) -> f64 {
    // Two million at 4,000, 50,000 at 64,000 and a thousand at a million.
    let step = (6.3 - people.max(1.0).log10() as f64) / 0.41 + 12.0;
    2f64.powf(step.max(11.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a place is on something that's filled.
    fn is_on(land: &Land, layer: Layer, detail: usize, at: (f32, f32)) -> bool {
        let (x, y) = place(at);
        let (x, y) = (x as f32, y as f32);
        let mut parts = land.parts.iter();
        let part = parts.find(|part| (part.layer, part.detail) == (layer, detail));
        let near = part.unwrap().chunks.iter().filter(|chunk| {
            let [left, top, right, bottom] = chunk.area;
            (left..=right).contains(&x) && (top..=bottom).contains(&y)
        });
        near.flat_map(|chunk| {
            land.indices[chunk.run.start as usize..chunk.run.end as usize]
                .as_chunks::<3>()
                .0
        })
        .any(|corners| {
            let [a, b, c] = corners.map(|i| land.points[i as usize]);
            let side =
                |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
            let sides = [side(a, b), side(b, c), side(c, a)];
            sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0)
        })
    }

    #[test]
    fn land_and_water_are_where_they_should_be() {
        let land = Land::read();
        for detail in 0..DETAILS.len() {
            for (at, there) in [
                ((48.86, 2.35), true),
                ((-33.5, 149.0), true),
                ((64.9, -18.6), true),
                ((-80.0, 60.0), true),
                ((69.0, 179.0), true),
                ((40.0, -40.0), false),
                ((0.0, -140.0), false),
                ((35.0, 18.0), false),
            ] {
                assert_eq!(
                    is_on(&land, Layer::Land, detail, at),
                    there,
                    "{detail}: {at:?}"
                );
            }
        }
        assert!(is_on(&land, Layer::Lakes, 0, (47.7, -87.5)));
        assert!(is_on(&land, Layer::Built, 3, (48.86, 2.35)));
        assert!(!is_on(&land, Layer::Built, 3, (46.0, 7.5)));
        // Fewer points suffice from far away.
        let lines = |detail| {
            let shores = land.parts.iter();
            let shores = shores.filter(|p| p.layer == Layer::Shores && p.detail == detail);
            let runs = shores.flat_map(|part| &part.chunks);
            runs.map(|chunk| chunk.run.len()).sum::<usize>()
        };
        let lines = [0, 1, 2, 3].map(lines);
        assert!(lines[0] * 5 < lines[3] && lines.is_sorted(), "{lines:?}");
        for part in &land.parts {
            for [left, top, right, bottom] in part.chunks.iter().map(|chunk| chunk.area) {
                assert!(0.0 <= left && left <= right && right <= 1.0);
                assert!(0.0 <= top && top <= bottom && bottom <= 1.0);
            }
        }
    }

    #[test]
    fn important_names_come_first() {
        let names = Names::read();
        let from = |list: &[Name], name: &str| {
            let found = list.iter().find(|one| one.name == name);
            found.unwrap_or_else(|| panic!("no {name}")).from
        };
        let countries = |name| from(&names.countries, name);
        assert!(countries("France") < countries("Luxembourg"));
        let towns = |name| from(&names.towns, name);
        assert!(towns("Tokyo") < towns("Kyoto") && towns("Kyoto") < towns("Zermatt"));
        assert!(names.towns.is_sorted_by(|a, b| a.from <= b.from));
        let paris = names
            .towns
            .iter()
            .find(|town| town.name == "Paris")
            .unwrap();
        let (x, y) = place((48.8566, 2.3522));
        assert!((paris.at.0 - x).abs() < 1e-4 && (paris.at.1 - y).abs() < 1e-4);
    }

    #[test]
    fn the_middle_of_the_map_is_on_the_equator() {
        assert_eq!(place((0.0, 0.0)), (0.5, 0.5));
        let (_, north) = place((85.051, 0.0));
        assert!(north < 0.001);
        assert!((place((60.0, 0.0)).1 - 0.2904).abs() < 0.001);
        assert_eq!(place((0.0, -180.0)).0, 0.0);
    }
}
