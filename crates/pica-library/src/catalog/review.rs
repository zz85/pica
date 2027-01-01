//! What was found out about photos, for suggesting which could go and what could
//! be an album, and what the user said to that.

use super::{Catalog, albums::GONE, id, slot};
use crate::{
    dates,
    glance::{Glance, Print},
};
use anyhow::Result;
use rusqlite::{Row, params};
use std::collections::{HashMap, HashSet};

/// Added in version 8.
pub(super) const REVIEW: &str = "
-- What was seen in a photo. Looking again takes a while, but nothing else would be
-- lost.
CREATE TABLE glance (
    photo INTEGER PRIMARY KEY REFERENCES photo ON DELETE CASCADE,
    beauty REAL NOT NULL,        -- glance::Glance, for all of these
    note INTEGER NOT NULL,
    faces REAL,
    sharp REAL NOT NULL,
    dark REAL NOT NULL,
    bright REAL NOT NULL,
    print BLOB NOT NULL,
    hash INTEGER NOT NULL
) STRICT;
-- Photos that could be the same picture twice, and whether they are.
CREATE TABLE double (
    photo INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    other INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    same INTEGER NOT NULL,
    PRIMARY KEY (photo, other)
) STRICT, WITHOUT ROWID;
CREATE INDEX double_other ON double (other);

-- Photos that the user wants to keep whatever speaks against them.
CREATE TABLE spared (
    photo INTEGER PRIMARY KEY REFERENCES photo ON DELETE CASCADE
) STRICT;
-- Ideas for albums that the user didn't like: when their photos were taken.
CREATE TABLE declined (
    first INTEGER NOT NULL,
    last INTEGER NOT NULL,
    PRIMARY KEY (first, last)
) STRICT, WITHOUT ROWID;

-- Photos in albums of Pica itself. They can be from anywhere.
CREATE TABLE album_photo (
    album INTEGER NOT NULL REFERENCES album ON DELETE CASCADE,
    photo INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    PRIMARY KEY (album, photo)
) STRICT, WITHOUT ROWID;
CREATE INDEX album_photo_photo ON album_photo (photo);
";

/// A copy of a photo, and what matters for whether it's needed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Paper {
    pub photo: u32,
    pub volume: i64,
    /// From the top of the drive, or its name in the cloud.
    pub path: String,
    pub size: i64,
    pub modified: i64,
    pub is_cloud: bool,
    pub is_favorite: bool,
    /// Where the date comes from, as a [`crate::dates::Origin`].
    pub dated: i64,
    pub has_camera: bool,
    /// Width and height of the photo, or zero.
    pub pixels: (u32, u32),
}

/// Up to so many photos are looked up one by one.
const ONE_BY_ONE: usize = 4000;

impl Catalog {
    pub fn glances(&self) -> Result<HashMap<u32, Glance>> {
        let mut query = self.db.prepare(
            "SELECT photo, beauty, note, faces, sharp, dark, bright, print, hash FROM glance",
        )?;
        let rows = query.query_map([], |r| {
            let mut print = [0; 4];
            let bytes = r.get_ref(7)?.as_blob()?.as_chunks::<8>().0;
            for (own, bytes) in print.iter_mut().zip(bytes) {
                *own = u64::from_le_bytes(*bytes);
            }
            let glance = Glance {
                beauty: r.get(1)?,
                is_note: r.get(2)?,
                faces: r.get(3)?,
                sharp: r.get(4)?,
                light: (r.get(5)?, r.get(6)?),
                print: Print(print),
                hash: r.get::<_, i64>(8)? as u64,
            };
            Ok((slot(r.get(0)?), glance))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Remembers what a photo is like, unless it's gone.
    pub fn set_glance(&self, photo: u32, glance: &Glance) -> Result<()> {
        let print: Vec<u8> = glance
            .print
            .0
            .iter()
            .flat_map(|n| n.to_le_bytes())
            .collect();
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO glance
                 SELECT id, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9 FROM photo WHERE id = ?1",
            )?
            .execute(params![
                id(photo),
                glance.beauty,
                glance.is_note,
                glance.faces,
                glance.sharp,
                glance.light.0,
                glance.light.1,
                print,
                glance.hash as i64,
            ])?;
        Ok(())
    }

    /// Pairs of photos that could be the same picture, and whether they are.
    pub fn doubles(&self) -> Result<Vec<(u32, u32, bool)>> {
        let mut query = self.db.prepare("SELECT photo, other, same FROM double")?;
        let rows = query.query_map([], |r| Ok((slot(r.get(0)?), slot(r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_double(&self, photo: u32, other: u32, same: bool) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO double SELECT a.id, b.id, ?3 FROM photo a, photo b
                 WHERE a.id = ?1 AND b.id = ?2",
            )?
            .execute(params![id(photo), id(other), same])?;
        Ok(())
    }

    /// Forgets what a photo was like before its picture changed.
    pub(super) fn forget_glance(&self, photo: i64) -> Result<()> {
        for query in [
            "DELETE FROM glance WHERE photo = ?",
            "DELETE FROM double WHERE photo = ?",
            "DELETE FROM double WHERE other = ?",
        ] {
            self.db.prepare_cached(query)?.execute([photo])?;
        }
        Ok(())
    }

    /// Remembers that the user wants to keep photos, or takes that back.
    pub fn spare(&self, photos: &[u32], spare: bool) -> Result<()> {
        let mut query = self.db.prepare_cached(match spare {
            true => "INSERT OR IGNORE INTO spared SELECT id FROM photo WHERE id = ?",
            false => "DELETE FROM spared WHERE photo = ?",
        })?;
        for photo in photos {
            query.execute([id(*photo)])?;
        }
        Ok(())
    }

    /// Photos that the user has said should stay.
    pub fn spared(&self) -> Result<HashSet<u32>> {
        let mut query = self.db.prepare("SELECT photo FROM spared")?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photos in the user's albums, which nobody should suggest to throw away.
    pub fn precious(&self) -> Result<HashSet<u32>> {
        let mut query = self.db.prepare(&format!(
            "SELECT photo FROM album_photo WHERE album NOT IN {GONE}
             UNION SELECT photo FROM album_file JOIN album ON album.id = album
                 JOIN file ON file.id = file WHERE kind = 0",
        ))?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Says no to an idea for an album, or takes that back.
    pub fn decline(&self, (first, last): (i64, i64), decline: bool) -> Result<()> {
        self.db
            .prepare_cached(match decline {
                true => "INSERT OR IGNORE INTO declined VALUES (?, ?)",
                false => "DELETE FROM declined WHERE first = ? AND last = ?",
            })?
            .execute([first, last])?;
        Ok(())
    }

    pub fn declined(&self) -> Result<Vec<(i64, i64)>> {
        let mut query = self.db.prepare("SELECT first, last FROM declined")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photos in each album the user has made, anywhere.
    pub fn in_albums(&self) -> Result<Vec<(i64, u32)>> {
        let mut query = self.db.prepare(&format!(
            "SELECT album, photo FROM album_photo WHERE album NOT IN {GONE}
             UNION SELECT album, photo FROM album_file JOIN album ON album.id = album
                 JOIN file ON file.id = file WHERE kind = 0
             ORDER BY 1",
        ))?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, slot(r.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// All copies of some photos, but for those in a service's trash.
    pub fn papers(&self, photos: &HashSet<u32>) -> Result<Vec<Paper>> {
        const QUERY: &str = "SELECT photo, volume, COALESCE(name, path), size, modified,
                 name IS NOT NULL, flags & 1, dated, camera IS NOT NULL, width, height
             FROM file JOIN photo ON photo.id = photo WHERE flags & 8 = 0";
        let read = |r: &Row| -> rusqlite::Result<Paper> {
            Ok(Paper {
                photo: slot(r.get(0)?),
                volume: r.get(1)?,
                path: r.get(2)?,
                size: r.get(3)?,
                modified: r.get(4)?,
                is_cloud: r.get(5)?,
                is_favorite: r.get(6)?,
                dated: r.get(7)?,
                has_camera: r.get(8)?,
                pixels: (r.get(9)?, r.get(10)?),
            })
        };
        let mut papers = Vec::with_capacity(photos.len());
        if photos.len() <= ONE_BY_ONE {
            let mut query = self
                .db
                .prepare_cached(&format!("{QUERY} AND photo.id = ?"))?;
            for photo in photos {
                for paper in query.query_map([id(*photo)], read)? {
                    papers.push(paper?);
                }
            }
        } else {
            let mut query = self.db.prepare(QUERY)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                if photos.contains(&slot(row.get(0)?)) {
                    papers.push(read(row)?);
                }
            }
        }
        Ok(papers)
    }

    /// Photos whose date isn't from a camera.
    pub fn undated(&self) -> Result<HashSet<u32>> {
        let mut query = self.db.prepare("SELECT id FROM photo WHERE dated <> 1")?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Those of some photos that have more than the date of their file.
    pub fn dated(&self, mut photos: Vec<u32>) -> Result<Vec<u32>> {
        let mut query = self.db.prepare("SELECT dated FROM photo WHERE id = ?1")?;
        let mut how = HashMap::new();
        for photo in &photos {
            let dated: i64 = query.query_row([id(*photo)], |r| r.get(0))?;
            how.insert(*photo, dated);
        }
        photos.retain(|photo| how[photo] != dates::Origin::FileTime as i64);
        Ok(photos)
    }
}
