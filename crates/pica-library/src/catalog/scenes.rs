//! How near everything is in photos that are blurred where they aren't in focus.

use super::{Catalog, id};
use anyhow::Result;
use flate2::{Compression, read::ZlibDecoder, write::ZlibEncoder};
use pica_edit::{Depth, Scene};
use rusqlite::{OptionalExtension, params};
use std::io::{Read, Write};

/// Added in version 16.
pub(super) const SCENES: &str = "
-- How near everything in a photo is before any edit. It stays with the photo, because
-- edits would look different without it, or with what another model says.
CREATE TABLE scene (
    photo INTEGER PRIMARY KEY REFERENCES photo ON DELETE CASCADE,
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    subject REAL NOT NULL,       -- how near what it's about is, from 0 to 1
    depth BLOB NOT NULL          -- a byte for each place, see catalog::scenes
) STRICT;
";

impl Catalog {
    pub fn scene(&self, photo: u32) -> Result<Option<Scene>> {
        let query = "SELECT width, height, subject, depth FROM scene WHERE photo = ?";
        let mut query = self.db.prepare_cached(query)?;
        let found = query.query_row([id(photo)], |r| {
            let depth: Vec<u8> = r.get(3)?;
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, depth))
        });
        let Some((width, height, subject, packed)) = found.optional()? else {
            return Ok(None);
        };
        // One that can't be read is as good as none.
        let depth = unpack(&packed, (width, height));
        Ok(depth.map(|depth| Scene { depth, subject }))
    }

    pub fn set_scene(&self, photo: u32, scene: &Scene) -> Result<()> {
        let Scene { depth, subject } = scene;
        self.db
            .prepare_cached("INSERT OR REPLACE INTO scene VALUES (?, ?, ?, ?, ?)")?
            .execute(params![
                id(photo),
                depth.width,
                depth.height,
                subject,
                pack(depth)?
            ])?;
        Ok(())
    }
}

/// Each byte is how much nearer that place is than the one to the left of it, which makes
/// it a quarter as large.
fn pack(depth: &Depth) -> Result<Vec<u8>> {
    let mut packed = ZlibEncoder::new(Vec::new(), Compression::default());
    for line in depth.near.chunks(depth.width.max(1) as usize) {
        let mut last = 0u8;
        let change = |near: &f32| {
            let now = (near * 255.0).round() as u8;
            now.wrapping_sub(std::mem::replace(&mut last, now))
        };
        packed.write_all(&line.iter().map(change).collect::<Vec<u8>>())?;
    }
    Ok(packed.finish()?)
}

fn unpack(packed: &[u8], (width, height): (u32, u32)) -> Option<Depth> {
    let count = width as usize * height as usize;
    let mut changes = Vec::new();
    let most = count as u64 + 1;
    let mut from = ZlibDecoder::new(packed).take(most);
    from.read_to_end(&mut changes).ok()?;
    if count == 0 || changes.len() != count {
        return None;
    }
    let mut near = Vec::with_capacity(count);
    for line in changes.chunks(width as usize) {
        near.extend(line.iter().scan(0u8, |last, change| {
            *last = last.wrapping_add(*change);
            Some(f32::from(*last) / 255.0)
        }));
    }
    Some(Depth {
        width,
        height,
        near,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depths_come_back_as_they_were() {
        let near = |i: i32| ((i % 60) as f32 / 90.0 + (i / 60 % 7) as f32 / 30.0).min(1.0);
        let depth = Depth {
            width: 60,
            height: 40,
            near: (0..2400).map(near).collect(),
        };
        let packed = pack(&depth).unwrap();
        assert!(packed.len() < 800, "{}", packed.len());
        let back = unpack(&packed, (60, 40)).unwrap();
        let off = |(a, b): (&f32, &f32)| (a - b).abs();
        let worst = back.near.iter().zip(&depth.near).map(off);
        assert!(worst.fold(0.0, f32::max) < 0.003);
        // Anything else isn't taken for depths.
        assert!(unpack(&packed, (60, 41)).is_none() && unpack(&packed[9..], (60, 40)).is_none());
    }
}
