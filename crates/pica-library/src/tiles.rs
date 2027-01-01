//! Tiny thumbnails for every photo, in one memory-mapped file.
//!
//! Tiles are BC7, which the GPU samples without decoding. Each photo has the
//! same picture at three sizes, 5.4 KB in total. The smallest size stays in
//! memory (26 MB per 100K photos), so there is always something to draw.
//!
//! Each size has a column of its own in the file, so that zoomed-out views read only
//! the smallest.

use crate::slots::Slots;
use anyhow::Result;
use intel_tex_2::{RgbaSurface, bc7};
use std::{path::Path, sync::LazyLock};

/// Tile edge in pixels. BC7 takes one byte per pixel.
pub const SIZES: [u32; 3] = [16, 32, 64];
const BYTES: [usize; 3] = [tile_bytes(0), tile_bytes(1), tile_bytes(2)];
const KIND: &[u8; 8] = b"PICATIL2";

pub const fn tile_bytes(level: usize) -> usize {
    (SIZES[level] * SIZES[level]) as usize
}

pub struct TileStore(Slots);

impl TileStore {
    /// Opens a tile file, or starts a new one.
    pub fn open(path: &Path) -> Result<Self> {
        Ok(Self(Slots::open(path, KIND, &BYTES)?))
    }

    /// A photo's tile. Blank if it was never written.
    pub fn tile(&self, level: usize, photo: u32) -> &[u8] {
        static BLANK: [u8; tile_bytes(2)] = [0; tile_bytes(2)];
        self.0
            .get(level, photo)
            .unwrap_or(&BLANK[..tile_bytes(level)])
    }

    /// Writes consecutive photos' tiles for one level. Safe to call in parallel.
    pub fn write(&self, level: usize, first: u32, tiles: &[u8]) -> Result<()> {
        self.0.write(level, first, tiles)
    }

    /// Makes sure nothing is left of a photo that had this number before.
    pub fn clear(&self, photo: u32) -> Result<()> {
        if self.tile(0, photo).iter().any(|&b| b != 0) {
            for level in 0..SIZES.len() {
                self.write(level, photo, &vec![0; tile_bytes(level)])?;
            }
        }
        Ok(())
    }

    /// Leaves written data out of the file cache, so benchmarks read from disk.
    #[cfg(target_os = "macos")]
    pub fn bypass_cache(&self) {
        self.0.bypass_cache();
    }

    /// Reads these photos' tiles into memory, so that using them later doesn't
    /// wait for the disk.
    pub fn load(&self, level: usize, photos: &[u32]) {
        self.0.load(level, photos);
    }

    /// Reads one size of every photo into memory.
    pub fn load_level(&self, level: usize) {
        self.0.load_all(level);
    }

    /// Whether a photo has no picture yet. True of the first block means true
    /// of all of them, because a real one is never all zeros.
    pub fn is_blank(&self, photo: u32) -> bool {
        self.tile(0, photo)[..16] == [0; 16]
    }
}

/// Encodes a 64x64 RGBA picture at every tile size.
pub fn encode(rgba: &[u8]) -> [Vec<u8>; 3] {
    let largest = SIZES[2] as usize;
    assert_eq!(rgba.len(), largest * largest * 4);
    let half = halve(rgba, largest);
    let quarter = halve(&half, largest / 2);
    [
        compress(&quarter, 16),
        compress(&half, 32),
        compress(rgba, 64),
    ]
}

/// Compresses an RGBA picture to BC7. Its sides have to be multiples of four.
pub fn compress(rgba: &[u8], width: u32) -> Vec<u8> {
    let surface = RgbaSurface {
        data: rgba,
        width,
        height: rgba.len() as u32 / 4 / width,
        stride: width * 4,
    };
    bc7::compress_blocks(&bc7::opaque_ultra_fast_settings(), &surface)
}

/// Halves a square sRGB picture, averaging in linear light.
pub fn halve(rgba: &[u8], size: usize) -> Vec<u8> {
    static TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    static TO_SRGB: LazyLock<Vec<u8>> = LazyLock::new(|| {
        (0..=4096)
            .map(|i| {
                let c = i as f32 / 4096.0;
                let s = if c <= 0.0031308 {
                    c * 12.92
                } else {
                    1.055 * c.powf(1.0 / 2.4) - 0.055
                };
                (s * 255.0).round() as u8
            })
            .collect()
    });
    let (to_linear, to_srgb) = (&*TO_LINEAR, &*TO_SRGB);
    let half = size / 2;
    let mut out = vec![255; half * half * 4];
    for y in 0..half {
        for x in 0..half {
            let at = (y * 2 * size + x * 2) * 4;
            for c in 0..3 {
                let sum = to_linear[rgba[at + c] as usize]
                    + to_linear[rgba[at + 4 + c] as usize]
                    + to_linear[rgba[at + size * 4 + c] as usize]
                    + to_linear[rgba[at + size * 4 + 4 + c] as usize];
                out[(y * half + x) * 4 + c] = to_srgb[(sum * 1024.0) as usize];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::SEGMENT;

    #[test]
    fn tiles_come_back_from_the_right_place() {
        let path = std::env::temp_dir().join(format!("pica-tiles-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let fill = |level: usize, photo: u32| (photo % 199) as u8 + level as u8;
        let photos = [0, 1, 57, SEGMENT - 1, SEGMENT, 3 * SEGMENT + 9];
        let check = |store: &TileStore| {
            for level in 0..3 {
                store.load(level, &photos);
                for photo in photos {
                    let tile = store.tile(level, photo);
                    assert_eq!(tile.len(), tile_bytes(level));
                    assert!(tile.iter().all(|&b| b == fill(level, photo)));
                }
                // Never written, in and beyond the file.
                assert!(store.tile(level, 40).iter().all(|&b| b == 0));
                assert!(store.tile(level, 9 * SEGMENT).iter().all(|&b| b == 0));
            }
            store.load_level(0);
            assert!(!store.is_blank(57) && store.is_blank(58) && store.is_blank(9 * SEGMENT));
        };
        {
            let store = TileStore::open(&path).unwrap();
            for level in 0..3 {
                // One run crosses into the next segment.
                let mut run = vec![fill(level, SEGMENT - 1); tile_bytes(level)];
                run.extend(vec![fill(level, SEGMENT); tile_bytes(level)]);
                store.write(level, SEGMENT - 1, &run).unwrap();
                for photo in [0, 1, 57, 3 * SEGMENT + 9] {
                    let tile = vec![fill(level, photo); tile_bytes(level)];
                    store.write(level, photo, &tile).unwrap();
                }
            }
            assert!(store.write(0, 0, &[1, 2, 3]).is_err());
            check(&store);
        }
        check(&TileStore::open(&path).unwrap());
        std::fs::write(&path, b"something else entirely").unwrap();
        assert!(TileStore::open(&path).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn halving_keeps_flat_colors_and_averages_light() {
        let flat = [200, 100, 50, 255].repeat(16);
        assert_eq!(halve(&flat, 4), [200, 100, 50, 255].repeat(4));
        let checker: Vec<u8> = (0..4)
            .flat_map(|i| [if i % 3 == 0 { 255 } else { 0 }; 4])
            .collect();
        // Half the light of white is 188 in sRGB, not 128.
        assert!((halve(&checker, 2)[0] as i32 - 188).abs() <= 1);
    }
}
