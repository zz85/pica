//! What cloud libraries have, and which photos are the same shot.
//!
//! A file in the cloud is matched to a photo by its checksum, when the service
//! gives one. That's certain, so the two are one photo. Everything else is a
//! guess that can be taken back: the photos stay apart and are joined as twins.

use super::{Catalog, Copy, KEPT, Outcome, Recorded, Source, albums::GONE, id, inside, slot};
use crate::dates::{self, Origin};
use anyhow::Result;
use pica_cloud::{Change, Digest, Item, Kind};
use rusqlite::{OptionalExtension, params};
use std::collections::HashSet;

/// Added in version 14.
pub(super) const LISTS: &str = "
-- What a cloud library's list called itself, once all of it was here.
ALTER TABLE source ADD COLUMN mark TEXT;
-- To count those, among a million others.
CREATE INDEX file_flagged ON file (volume, flags, photo) WHERE flags & 11 <> 0;
";

/// Bits of `file.flags`.
const FAVORITE: i64 = 1;
const HIDDEN: i64 = 2;
const REDUCED: i64 = 4;
const TRASHED: i64 = 8;

/// Why two photos are thought to be the same shot, or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The user said so, which nothing else overrules.
    Told = 0,
    /// Taken at the same moment, with the same name and shape.
    Name = 1,
    /// Taken at the same moment, and they look the same.
    Look = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Twin {
    pub photo: u32,
    pub other: u32,
    pub same: bool,
    pub why: Why,
}

/// An album, person, place or thing in a cloud library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Album {
    pub id: i64,
    pub volume: i64,
    pub kind: Kind,
    /// What the service calls it.
    pub node: String,
    pub name: String,
    /// How many photos the service says it has.
    pub photos: u32,
    /// Whether it has to be asked again which ones those are.
    pub outdated: bool,
}

/// How much there is of what only cloud libraries have.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub favorites: u32,
    pub hidden: u32,
    pub trashed: u32,
    /// What links show to anyone who has them.
    pub shared: u32,
    /// Drives have those, too.
    pub videos: u32,
    /// Albums, people, places and things.
    pub albums: [u32; 4],
}

/// Which photos of a source are meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    /// Those that aren't hidden, or in the trash.
    Shown,
    Favorites,
    Hidden,
    Trashed,
    /// Those that a link shows to anyone who has it.
    Shared,
    Album(i64),
}

/// A checksum of what a service says about a photo, to notice when that changes.
pub fn fingerprint(item: &Item) -> i64 {
    let mut says = format!("{item:?}");
    // Photos are what they were before there were videos.
    if item.seconds.is_none() {
        says = says.replacen(", seconds: None", "", 1);
    }
    let hash = blake3::hash(says.as_bytes());
    i64::from_le_bytes(hash.as_bytes()[..8].try_into().expect("8 bytes"))
}

/// When a photo in the cloud was taken, as far as anyone can tell.
fn date(item: &Item) -> (i64, Origin) {
    if let Some(taken) = item.taken {
        return (taken, Origin::Camera);
    }
    match dates::from_name(&item.name) {
        Some(taken) => (taken, Origin::FileName),
        None => (item.uploaded.unwrap_or(0), Origin::FileTime),
    }
}

/// A place where a photo is.
pub struct Spot {
    pub file: i64,
    pub volume: i64,
    pub path: String,
    pub in_cloud: bool,
    pub hidden: bool,
    pub trashed: bool,
}

/// An album, person, place or thing that a photo belongs to.
pub struct AlbumWith {
    pub id: i64,
    pub kind: Kind,
    pub name: String,
    /// One of Pica's.
    pub is_own: bool,
}

impl Catalog {
    /// The cloud library of somebody at a service. Nobody's in particular if all
    /// that's known about it is an export.
    pub fn cloud(&self, service: &str, owner: &str, name: &str) -> Result<i64> {
        let uuid = format!("{service}:{owner}");
        // Once, there could only be one, so nobody wrote down whose it was.
        self.db.execute(
            "UPDATE volume SET uuid = ?1 WHERE uuid = ?2
             AND NOT EXISTS (SELECT 1 FROM volume WHERE uuid = ?1)",
            params![uuid, service],
        )?;
        Ok(self
            .db
            .prepare_cached(
                "INSERT INTO volume (uuid, name, service) VALUES (?, ?, ?)
                 ON CONFLICT (uuid) DO UPDATE SET name = excluded.name RETURNING id",
            )?
            .query_row(params![uuid, name, service], |r| r.get(0))?)
    }

    /// What the last list called itself that was taken in from start to end.
    pub fn list_mark(&self, source: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT mark FROM source WHERE id = ?")?
            .query_row([source], |r| r.get(0))?)
    }

    pub fn set_list_mark(&self, source: i64, mark: &str) -> Result<()> {
        self.db
            .prepare_cached("UPDATE source SET mark = ? WHERE id = ?")?
            .execute(params![mark, source])?;
        Ok(())
    }

    /// Whether this is just what's known about a photo in the cloud.
    pub fn is_known(&self, volume: i64, node: &str, fingerprint: i64) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached("SELECT modified = ? FROM file WHERE volume = ? AND path = ?")?
            .query_row(params![fingerprint, volume, node], |r| r.get(0))
            .optional()?
            .unwrap_or(false))
    }

    /// What's known of a cloud library, but isn't in its list any more.
    pub fn unlisted(&self, volume: i64, listed: &HashSet<String>) -> Result<Vec<String>> {
        let mut query = self
            .db
            .prepare_cached("SELECT path FROM file WHERE volume = ?")?;
        let mut rows = query.query([volume])?;
        let mut gone = Vec::new();
        while let Some(row) = rows.next()? {
            let node = row.get_ref(0)?.as_str()?;
            if !listed.contains(node) {
                gone.push(node.to_owned());
            }
        }
        Ok(gone)
    }

    /// The library of somebody at a service, if it's among the sources.
    pub fn find_cloud(&self, service: &str, owner: &str) -> Result<Option<Source>> {
        let volume = self.volumes()?.remove(&format!("{service}:{owner}"));
        let mut sources = self.sources()?.into_iter();
        Ok(sources.find(|source| Some(source.volume) == volume))
    }

    pub fn find_digest(&self, digest: &Digest) -> Result<Option<u32>> {
        Ok(self
            .db
            .prepare_cached("SELECT photo FROM digest WHERE kind = ? AND value = ?")?
            .query_row(params![digest.kind(), digest.bytes()], |r| {
                Ok(slot(r.get(0)?))
            })
            .optional()?)
    }

    pub(super) fn add_digest(&self, photo: u32, digest: &Digest) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR IGNORE INTO digest VALUES (?, ?, ?)")?
            .execute(params![digest.kind(), digest.bytes(), id(photo)])?;
        Ok(())
    }

    /// Whether a file of this many bytes may be in the cloud, so that working out
    /// its checksum is worth reading all of it.
    pub fn may_be_in_cloud(&self, size: i64) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT 1 FROM file JOIN digest ON digest.photo = file.photo
                 WHERE size = ? AND name IS NOT NULL LIMIT 1",
            )?
            .exists([size])?)
    }

    /// Photos on drives that may turn out to be in the cloud, too, as soon as
    /// their checksum is known.
    pub fn without_digest(&self) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT own.photo FROM file c
             JOIN digest ON digest.photo = c.photo
             JOIN file own ON own.size = c.size AND own.name IS NULL
             WHERE c.name IS NOT NULL
             AND NOT EXISTS (SELECT 1 FROM digest d
                             WHERE d.photo = own.photo AND d.kind = digest.kind)",
        )?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records a photo's checksum. If another photo has the same, the two become
    /// one. Returns which one is left, and which has gone.
    pub fn set_digest(&self, photo: u32, digest: &Digest) -> Result<Option<(u32, u32)>> {
        let other = self.find_digest(digest)?.filter(|other| *other != photo);
        self.add_digest(photo, digest)?;
        let Some(other) = other else { return Ok(None) };
        let only_in_cloud = |photo: u32| -> Result<bool> {
            Ok(self
                .db
                .prepare_cached("SELECT content IS NULL FROM photo WHERE id = ?")?
                .query_row([id(photo)], |r| r.get(0))?)
        };
        let (left, gone) = if only_in_cloud(other)? {
            (photo, other)
        } else if only_in_cloud(photo)? {
            (other, photo)
        } else {
            return Ok(None);
        };
        self.merge(left, gone)?;
        Ok(Some((left, gone)))
    }

    /// Gives all that belongs to one photo to another. Its own edit and mark count
    /// for more.
    fn merge(&self, left: u32, gone: u32) -> Result<()> {
        for query in [
            "UPDATE file SET photo = ?1 WHERE photo = ?2",
            "UPDATE digest SET photo = ?1 WHERE photo = ?2",
            "UPDATE OR IGNORE edit SET photo = ?1, stale = 1 WHERE photo = ?2",
            "UPDATE OR IGNORE mark SET photo = ?1 WHERE photo = ?2",
            "UPDATE OR IGNORE album_photo SET photo = ?1 WHERE photo = ?2",
            "UPDATE OR IGNORE spared SET photo = ?1 WHERE photo = ?2",
            "UPDATE OR IGNORE scene SET photo = ?1 WHERE photo = ?2",
        ] {
            self.db
                .prepare_cached(query)?
                .execute(params![id(left), id(gone)])?;
        }
        self.move_faces(id(left), id(gone))?;
        for query in [
            "DELETE FROM edit WHERE photo = ?",
            "DELETE FROM mark WHERE photo = ?",
            "DELETE FROM album_photo WHERE photo = ?",
        ] {
            self.db.prepare_cached(query)?.execute([id(gone)])?;
        }
        for twin in self.twins_of(gone)? {
            let other = twin.photo ^ twin.other ^ gone;
            if other != left {
                self.set_twin(Twin {
                    photo: left,
                    other,
                    ..twin
                })?;
            }
        }
        self.forget_twins(id(gone))
    }

    /// Records a photo in the cloud.
    pub fn record_item(&self, volume: i64, item: &Item) -> Result<Outcome> {
        let before: Option<(i64, i64)> = self
            .db
            .prepare_cached("SELECT photo, size FROM file WHERE volume = ? AND path = ?")?
            .query_row(params![volume, item.id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let same = match &item.digest {
            Some(digest) => self.find_digest(digest)?,
            None => None,
        };
        let recorded = match (same, before) {
            (Some(photo), _) => Recorded::Copy(photo),
            // Nothing says that it's another file now.
            (None, Some((photo, size)))
                if size == item.size as i64
                    && !self.has_other_digest(photo, item.digest.as_ref())? =>
            {
                Recorded::Copy(slot(photo))
            }
            _ => {
                let (taken, dated) = date(item);
                let new = self
                    .db
                    .prepare_cached(
                        "INSERT INTO photo (taken, dated, width, height)
                         VALUES (?, ?, 0, 0) RETURNING id",
                    )?
                    .query_row(params![taken, dated as i64], |r| r.get(0))?;
                Recorded::New(slot(new))
            }
        };
        let (Recorded::New(photo) | Recorded::Copy(photo)) = recorded;
        if let Some(digest) = &item.digest {
            self.add_digest(photo, digest)?;
        }
        self.record_copy(photo, volume, item)?;
        Ok(Outcome {
            recorded,
            left: before.map(|b| slot(b.0)).filter(|&b| b != photo),
        })
    }

    /// Whether a photo can't be the one with this checksum, because it has
    /// another one of that kind.
    fn has_other_digest(&self, photo: i64, digest: Option<&Digest>) -> Result<bool> {
        let Some(digest) = digest else {
            return Ok(false);
        };
        Ok(self
            .db
            .prepare_cached("SELECT 1 FROM digest WHERE photo = ? AND kind = ?")?
            .exists([photo, digest.kind()])?)
    }

    /// Notes what the user did to some files in a cloud library. Returns the
    /// photos that weren't like that before.
    pub fn change(&self, volume: i64, change: &Change, nodes: &[String]) -> Result<Vec<u32>> {
        let (flag, on) = match change {
            Change::Favorite(on) => (FAVORITE, *on),
            Change::Hidden(on) => (HIDDEN, *on),
            Change::Trashed(on) => (TRASHED, *on),
            Change::Album { id, inside } => {
                return self.change_album(volume, id, *inside, nodes);
            }
        };
        let mut set = self.db.prepare_cached(
            "UPDATE file SET flags = flags & ~?1 | ?2
             WHERE volume = ?3 AND path = ?4 AND flags & ?1 != ?2
             RETURNING photo",
        )?;
        let mut photos = Vec::with_capacity(nodes.len());
        for node in nodes {
            let row = params![flag, if on { flag } else { 0 }, volume, node];
            photos.extend(set.query_row(row, |r| Ok(slot(r.get(0)?))).optional()?);
        }
        Ok(photos)
    }

    /// Whether a photo that's there is like a change would leave it.
    pub fn is_already(&self, volume: i64, change: &Change, photo: u32) -> Result<bool> {
        let (flag, on) = match change {
            Change::Favorite(on) => (FAVORITE, *on),
            Change::Hidden(on) => (HIDDEN, *on),
            Change::Trashed(on) => (TRASHED, *on),
            Change::Album { .. } => return Ok(false),
        };
        let others = "SELECT 1 FROM file WHERE volume = ? AND photo = ? AND flags & ? != ?";
        let mut others = self.db.prepare_cached(others)?;
        let others = others.exists(params![volume, id(photo), flag, if on { flag } else { 0 }])?;
        Ok(!others)
    }

    fn change_album(
        &self,
        volume: i64,
        node: &str,
        inside: bool,
        nodes: &[String],
    ) -> Result<Vec<u32>> {
        let album: Option<i64> = self
            .db
            .prepare_cached("SELECT id FROM album WHERE volume = ? AND kind = ? AND node = ?")?
            .query_row(params![volume, Kind::Album.number(), node], |r| r.get(0))
            .optional()?;
        let mut photos = Vec::new();
        let Some(album) = album else {
            return Ok(photos);
        };
        let mut change = self.db.prepare_cached(match inside {
            true => {
                "INSERT OR IGNORE INTO album_file
                 SELECT ?1, id FROM file WHERE volume = ?2 AND path = ?3"
            }
            false => {
                "DELETE FROM album_file WHERE album = ?1 AND file =
                     (SELECT id FROM file WHERE volume = ?2 AND path = ?3)"
            }
        })?;
        for node in nodes {
            if change.execute(params![album, volume, node])? > 0 {
                photos.extend(self.at_node(volume, node)?);
            }
        }
        self.count_album(album)?;
        Ok(photos)
    }

    fn count_album(&self, album: i64) -> Result<()> {
        self.db
            .prepare_cached(
                "UPDATE album SET (photos, asked) =
                     (SELECT COUNT(*), COUNT(*) FROM album_file WHERE album = ?1)
                 WHERE id = ?1",
            )?
            .execute([album])?;
        Ok(())
    }

    /// Records an album, person, place or thing.
    pub fn add_album(&self, volume: i64, album: &pica_cloud::Album) -> Result<i64> {
        let kind = album.kind.number();
        Ok(self
            .db
            .prepare_cached(
                "INSERT INTO album (volume, kind, node, name, photos) VALUES (?, ?, ?, ?, ?)
                 ON CONFLICT (volume, kind, node) DO UPDATE SET
                     name = excluded.name, photos = excluded.photos
                 RETURNING id",
            )?
            .query_row(
                params![volume, kind, album.id, album.name, album.photos],
                |r| r.get(0),
            )?)
    }

    /// Whether a file is in a service's trash.
    pub fn is_trashed(&self, volume: i64, node: &str) -> Result<bool> {
        Ok(self
            .db
            .prepare_cached("SELECT 1 FROM file WHERE volume = ? AND path = ? AND flags & ? <> 0")?
            .exists(params![volume, node, TRASHED])?)
    }

    /// Records that a photo we know is also in the cloud. What the service knows
    /// about it fills gaps.
    pub fn record_copy(&self, photo: u32, volume: i64, item: &Item) -> Result<()> {
        let flags = [
            (item.favorite, FAVORITE),
            (item.hidden, HIDDEN),
            (item.reduced, REDUCED),
            (item.trashed, TRASHED),
        ];
        let flags: i64 = flags.iter().filter(|f| f.0).map(|f| f.1).sum();
        self.db
            .prepare_cached(&format!(
                "INSERT INTO file
                     (photo, volume, path, name, size, modified, flags, uploaded, kept)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, {KEPT})
                 ON CONFLICT (volume, path) DO UPDATE SET
                     photo = excluded.photo, name = excluded.name, size = excluded.size,
                     modified = excluded.modified, flags = excluded.flags,
                     uploaded = excluded.uploaded"
            ))?
            .execute(params![
                id(photo),
                volume,
                item.id,
                item.name,
                item.size as i64,
                fingerprint(item),
                flags,
                item.uploaded,
            ])?;
        let (latitude, longitude) = item.position.unzip();
        self.db
            .prepare_cached(
                "UPDATE photo SET
                     width = IIF(width > 0, width, ?2), height = IIF(height > 0, height, ?3),
                     camera = COALESCE(camera, ?4), lens = COALESCE(lens, ?5),
                     latitude = COALESCE(latitude, ?6), longitude = COALESCE(longitude, ?7),
                     exposure = COALESCE(exposure, ?8), aperture = COALESCE(aperture, ?9),
                     iso = COALESCE(iso, ?10), focal_length = COALESCE(focal_length, ?11),
                     seconds = COALESCE(NULLIF(seconds, 0), ?12, seconds)
                 WHERE id = ?1",
            )?
            .execute(params![
                id(photo),
                item.width,
                item.height,
                item.camera,
                item.lens,
                latitude,
                longitude,
                item.exposure,
                item.aperture,
                item.iso,
                item.focal_length,
                item.seconds,
            ])?;
        let (taken, dated) = date(item);
        self.use_better_date(photo, taken, dated)
    }

    /// The photo that something in the cloud is.
    pub fn at_node(&self, volume: i64, node: &str) -> Result<Option<u32>> {
        Ok(self
            .db
            .prepare_cached("SELECT photo FROM file WHERE volume = ? AND path = ?")?
            .query_row(params![volume, node], |r| Ok(slot(r.get(0)?)))
            .optional()?)
    }

    /// The copies of a photo in cloud libraries, the best first: which, what it's
    /// called there, and its size.
    pub fn nodes(&self, photo: u32) -> Result<Vec<(i64, String, i64)>> {
        let mut query = self.db.prepare_cached(
            "SELECT volume, path, size FROM file
             WHERE photo = ? AND name IS NOT NULL ORDER BY flags & 8, flags & 4, id",
        )?;
        let rows = query.query_map([id(photo)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The service of each cloud library.
    pub fn services(&self) -> Result<Vec<(i64, String)>> {
        let mut query = self
            .db
            .prepare_cached("SELECT id, service FROM volume WHERE service IS NOT NULL")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Some of the photos in a source.
    pub fn photos_of(&self, source: &Source, which: Which) -> Result<Vec<u32>> {
        let (first, last) = inside(&source.path);
        let (mask, value) = match which {
            Which::Shown => (HIDDEN | TRASHED, 0),
            Which::Favorites => (FAVORITE | HIDDEN | TRASHED, FAVORITE),
            Which::Hidden => (HIDDEN | TRASHED, HIDDEN),
            Which::Trashed => (TRASHED, TRASHED),
            Which::Shared => return self.shared_photos(source.volume),
            Which::Album(album) => return self.photos_in_album(album),
        };
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT photo FROM file
             WHERE volume = ? AND path >= ? AND path < ? AND flags & ? = ?",
        )?;
        let rows = query.query_map(params![source.volume, first, last, mask, value], |r| {
            Ok(slot(r.get(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photos that are right in a folder, and not in one inside of it.
    pub fn photos_in_folder(&self, volume: i64, path: &str) -> Result<Vec<u32>> {
        let (first, last) = inside(path);
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT photo FROM file
             WHERE volume = ?1 AND path >= ?2 AND path < ?3
                 AND instr(substr(path, length(?2) + 1), '/') = 0",
        )?;
        let rows = query.query_map(params![volume, first, last], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Everywhere a photo is, without what there's to say about that.
    pub fn spots(&self, photo: u32) -> Result<Vec<Spot>> {
        let mut query = self.db.prepare_cached(
            "SELECT id, volume, path, name IS NOT NULL, flags FROM file WHERE photo = ?
             ORDER BY id",
        )?;
        let rows = query.query_map([id(photo)], |r| {
            let flags: i64 = r.get(4)?;
            Ok(Spot {
                file: r.get(0)?,
                volume: r.get(1)?,
                path: r.get(2)?,
                in_cloud: r.get(3)?,
                hidden: flags & HIDDEN != 0,
                trashed: flags & TRASHED != 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The albums, people, places and things that a photo or its file belongs to.
    pub fn albums_with(&self, photo: u32, file: i64) -> Result<Vec<AlbumWith>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT id, kind, name, 0 FROM album_file JOIN album ON album.id = album
                 WHERE file = ?1
             UNION SELECT id, kind, name, 1 FROM own_member JOIN album ON album.id = album
                 WHERE photo = ?2 AND album NOT IN {GONE}
             ORDER BY name",
        ))?;
        let rows = query.query_map(params![file, id(photo)], |r| {
            Ok(AlbumWith {
                id: r.get(0)?,
                kind: Kind::from_number(r.get(1)?).unwrap_or_default(),
                name: r.get(2)?,
                is_own: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Without those that are hidden, or in the trash.
    pub fn photos_in_album(&self, album: i64) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT photo FROM album_file JOIN file ON file.id = file
                 WHERE album = ?1 AND flags & 10 = 0
             UNION SELECT file.photo FROM own_member JOIN file USING (photo)
                 WHERE album = ?1 AND flags & 10 = 0 AND album NOT IN {GONE}",
        ))?;
        let rows = query.query_map([album], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How much there is of everything in a cloud library.
    pub fn contents(&self, volume: i64) -> Result<Contents> {
        let mut contents = self
            .db
            .prepare_cached(
                "SELECT COUNT(DISTINCT IIF(flags & 11 = 1, photo, NULL)),
                     COUNT(DISTINCT IIF(flags & 10 = 2, photo, NULL)),
                     COUNT(DISTINCT IIF(flags & 8 = 8, photo, NULL))
                 FROM file WHERE volume = ? AND flags & 11 <> 0",
            )?
            .query_row([volume], |r| {
                Ok(Contents {
                    favorites: r.get(0)?,
                    hidden: r.get(1)?,
                    trashed: r.get(2)?,
                    ..Contents::default()
                })
            })?;
        contents.shared = self.shared_photos(volume)?.len() as u32;
        let mut query = self
            .db
            .prepare_cached("SELECT kind, COUNT(*) FROM album WHERE volume = ? GROUP BY kind")?;
        let mut rows = query.query([volume])?;
        while let Some(row) = rows.next()? {
            let kind = Kind::from_number(row.get(0)?);
            if let Some(count) = kind.map(|kind| &mut contents.albums[kind as usize]) {
                *count = row.get(1)?;
            }
        }
        Ok(contents)
    }

    /// The albums, people, places and things of a cloud library.
    pub fn albums(&self, volume: i64) -> Result<Vec<Album>> {
        let mut query = self.db.prepare_cached(
            "SELECT id, volume, kind, node, name, photos, asked IS NOT photos
             FROM album WHERE volume = ? ORDER BY photos DESC, id",
        )?;
        let rows = query.query_map([volume], |r| {
            Ok(Album {
                id: r.get(0)?,
                volume: r.get(1)?,
                kind: Kind::from_number(r.get(2)?).unwrap_or_default(),
                node: r.get(3)?,
                name: r.get(4)?,
                photos: r.get(5)?,
                outdated: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The photos of every album of a kind, one album after another.
    pub fn members(&self, volume: i64, kind: Kind) -> Result<Vec<(i64, u32)>> {
        let mut query = self.db.prepare_cached(
            "SELECT album, photo FROM album
                 JOIN album_file ON album = album.id JOIN file ON file.id = file
                 WHERE album.volume = ?1 AND kind = ?2 AND flags & 10 = 0
             UNION SELECT album, file.photo FROM album
                 JOIN own_member ON album = album.id JOIN file USING (photo)
                 WHERE album.volume = ?1 AND kind = ?2 AND flags & 10 = 0
             ORDER BY 1",
        )?;
        let rows = query.query_map(params![volume, kind.number()], |r| {
            Ok((r.get(0)?, slot(r.get(1)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn album_name(&self, album: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT name FROM album WHERE id = ?")?
            .query_row([album], |r| r.get(0))
            .optional()?)
    }

    /// Replaces the list of what a cloud library has of some kinds. Which photos
    /// are in each comes with [`set_members`](Self::set_members).
    pub fn set_albums(
        &self,
        volume: i64,
        kinds: &[Kind],
        albums: &[pica_cloud::Album],
    ) -> Result<Vec<i64>> {
        let add = |album| self.add_album(volume, album);
        let ids: Vec<i64> = albums.iter().map(add).collect::<Result<_>>()?;
        let listed: HashSet<i64> = ids.iter().copied().collect();
        for known in self.albums(volume)? {
            if kinds.contains(&known.kind) && !listed.contains(&known.id) {
                self.db
                    .prepare_cached("DELETE FROM album WHERE id = ?")?
                    .execute([known.id])?;
            }
        }
        Ok(ids)
    }

    /// Forgets an album that isn't there any more.
    pub fn forget_album(&self, volume: i64, node: &str) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM album WHERE volume = ? AND kind = ? AND node = ?")?
            .execute(params![volume, Kind::Album.number(), node])?;
        Ok(())
    }

    /// Says which photos are in an album. Those that aren't known are left out.
    pub fn set_members(&self, volume: i64, album: i64, nodes: &[String]) -> Result<()> {
        let mut find = self
            .db
            .prepare_cached("SELECT id FROM file WHERE volume = ? AND path = ?")?;
        let mut files: HashSet<i64> = HashSet::with_capacity(nodes.len());
        for node in nodes {
            files.extend(
                find.query_row(params![volume, node], |r| r.get::<_, i64>(0))
                    .optional()?,
            );
        }
        let before: HashSet<i64> = self
            .db
            .prepare_cached("SELECT file FROM album_file WHERE album = ?")?
            .query_map([album], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let changes = [
            (
                "DELETE FROM album_file WHERE album = ? AND file = ?",
                before.difference(&files),
            ),
            (
                "INSERT INTO album_file VALUES (?, ?)",
                files.difference(&before),
            ),
        ];
        for (query, files) in changes {
            let mut query = self.db.prepare_cached(query)?;
            for file in files {
                query.execute([album, *file])?;
            }
        }
        self.db
            .prepare_cached("UPDATE album SET asked = photos WHERE id = ?")?
            .execute([album])?;
        Ok(())
    }

    /// Adds photos to an album, person, place or thing, which is made if there's
    /// none of that name.
    pub fn add_to_album(
        &self,
        volume: i64,
        kind: Kind,
        name: &str,
        nodes: &[String],
    ) -> Result<()> {
        let album: i64 = self
            .db
            .prepare_cached(
                "INSERT INTO album (volume, kind, node, name, photos) VALUES (?1, ?2, ?3, ?3, 0)
                 ON CONFLICT (volume, kind, node) DO UPDATE SET name = excluded.name
                 RETURNING id",
            )?
            .query_row(params![volume, kind.number(), name], |r| r.get(0))?;
        let mut add = self.db.prepare_cached(
            "INSERT OR IGNORE INTO album_file
             SELECT ?1, id FROM file WHERE volume = ?2 AND path = ?3",
        )?;
        for node in nodes {
            add.execute(params![album, volume, node])?;
        }
        self.count_album(album)
    }

    /// Every copy of a photo, in the order they were found.
    pub(super) fn describe_copies(&self, photo: u32) -> Result<Vec<Copy>> {
        let mut query = self.db.prepare_cached(
            "SELECT file.id, volume, volume.name, service, COALESCE(file.name, path), size,
                 uploaded, flags
             FROM file JOIN volume ON volume.id = volume WHERE photo = ? ORDER BY file.id",
        )?;
        let found = query.query_map([id(photo)], |r| {
            let flags: i64 = r.get(7)?;
            let copy = Copy {
                volume: r.get(1)?,
                drive: r.get(2)?,
                service: r.get(3)?,
                path: r.get(4)?,
                size: r.get(5)?,
                uploaded: r.get(6)?,
                favorite: flags & FAVORITE != 0,
                hidden: flags & HIDDEN != 0,
                trashed: flags & TRASHED != 0,
                reduced: flags & REDUCED != 0,
                ..Copy::default()
            };
            Ok((r.get(0)?, copy))
        })?;
        let found: Vec<(i64, Copy)> = found.collect::<Result<_, _>>()?;
        let sources = self.sources()?;
        let mut albums = self.db.prepare_cached(
            "SELECT name FROM album_file JOIN album ON album.id = album
             WHERE file = ? AND kind = ? ORDER BY name",
        )?;
        let mut copies = Vec::with_capacity(found.len());
        for (file, copy) in found {
            let names = albums.query_map(params![file, Kind::Album.number()], |r| r.get(0))?;
            let albums = names.collect::<Result<_, _>>()?;
            let source = sources.iter().find(|source| source.volume == copy.volume);
            copies.push(Copy {
                albums,
                drive: source.map_or(copy.drive, |source| source.title()),
                ..copy
            });
        }
        Ok(copies)
    }

    pub fn twins(&self) -> Result<Vec<Twin>> {
        self.read_twins("SELECT photo, other, same, why FROM twin", [])
    }

    pub fn twins_of(&self, photo: u32) -> Result<Vec<Twin>> {
        self.read_twins(
            "SELECT photo, other, same, why FROM twin WHERE photo = ?1 OR other = ?1",
            [id(photo)],
        )
    }

    fn read_twins(&self, query: &str, of: impl rusqlite::Params) -> Result<Vec<Twin>> {
        let mut query = self.db.prepare_cached(query)?;
        let rows = query.query_map(of, |r| {
            Ok(Twin {
                photo: slot(r.get(0)?),
                other: slot(r.get(1)?),
                same: r.get(2)?,
                why: match r.get(3)? {
                    0 => Why::Told,
                    1 => Why::Name,
                    _ => Why::Look,
                },
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records whether two photos are the same shot. A guess never replaces what
    /// the user said.
    pub fn set_twin(&self, twin: Twin) -> Result<()> {
        let (photo, other) = (twin.photo.min(twin.other), twin.photo.max(twin.other));
        self.db
            .prepare_cached(
                "INSERT INTO twin (photo, other, same, why) VALUES (?, ?, ?, ?)
                 ON CONFLICT (photo, other) DO UPDATE SET same = excluded.same, why = excluded.why
                 WHERE excluded.why = 0 OR why <> 0",
            )?
            .execute(params![id(photo), id(other), twin.same, twin.why as i64])?;
        Ok(())
    }

    fn forget_twins(&self, photo: i64) -> Result<()> {
        for query in [
            "DELETE FROM twin WHERE photo = ?",
            "DELETE FROM twin WHERE other = ?",
        ] {
            self.db.prepare_cached(query)?.execute([photo])?;
        }
        Ok(())
    }

    /// Forgets what's only true for what was in a file before it changed.
    pub(super) fn forget_what_it_was(&self, photo: i64) -> Result<()> {
        // Until now it was only seen in the cloud, and nothing has changed.
        let seen: Option<bool> = self
            .db
            .prepare_cached("SELECT content IS NOT NULL FROM photo WHERE id = ?")?
            .query_row([photo], |r| r.get(0))
            .optional()?;
        if seen != Some(true) {
            return Ok(());
        }
        self.db
            .prepare_cached("DELETE FROM digest WHERE photo = ?")?
            .execute([photo])?;
        self.forget_twins(photo)
    }

    /// Photos in albums, and of people, places and things, with this in their name. It's
    /// in lowercase.
    pub fn photos_in_albums_like(&self, word: &str) -> Result<Vec<u32>> {
        let mut query = self
            .db
            .prepare_cached("SELECT id, name FROM album WHERE name <> ''")?;
        let mut rows = query.query([])?;
        let mut photos = Vec::new();
        while let Some(row) = rows.next()? {
            if row.get_ref(1)?.as_str()?.to_lowercase().contains(word) {
                photos.extend(self.photos_in_album(row.get(0)?)?);
            }
        }
        Ok(photos)
    }

    /// The photos of what a cloud library calls like this.
    pub fn members_called(&self, volume: i64, kind: Kind, name: &str) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT photo FROM album
                 JOIN album_file ON album = album.id JOIN file ON file.id = file
                 WHERE album.volume = ? AND kind = ? AND album.name = ? COLLATE NOCASE
                     AND flags & 10 = 0",
        )?;
        let rows = query.query_map(params![volume, kind.number(), name], |r| {
            Ok(slot(r.get(0)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What the copies of a photo are called, on drives and in the cloud.
    pub fn names(&self, photo: u32) -> Result<Vec<String>> {
        let mut query = self
            .db
            .prepare_cached("SELECT COALESCE(name, path) FROM file WHERE photo = ?")?;
        let rows = query.query_map([id(photo)], |r| {
            let path = r.get_ref(0)?.as_str()?;
            Ok(path.rsplit('/').next().unwrap_or(path).to_owned())
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Found, Stamp};
    use super::*;
    use std::path::Path;

    fn catalog() -> (Catalog, i64, i64) {
        let catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let drive = catalog.volume("ABC", "Photos").unwrap();
        let amazon = catalog.cloud("amazon", "me", "Amazon Photos").unwrap();
        (catalog, drive, amazon)
    }

    fn md5(n: u8) -> Digest {
        Digest::Md5([n; 16])
    }

    fn item(id: &str, sum: u8) -> Item {
        Item {
            id: id.into(),
            name: format!("{id}.heic"),
            size: 500 + sum as u64,
            digest: Some(md5(sum)),
            taken: Some(9000),
            ..Item::default()
        }
    }

    #[test]
    fn photos_are_the_same_as_before_there_were_videos() {
        // Otherwise all that was kept of them would be fetched again.
        let before = "Item { id: \"a\", name: \"a.heic\", size: 501, digest: None, \
            taken: Some(9000), uploaded: None, width: 0, height: 0, camera: None, lens: None, \
            exposure: None, aperture: None, iso: None, focal_length: None, position: None, \
            favorite: false, hidden: false, trashed: false, reduced: false }";
        let hash = blake3::hash(before.as_bytes());
        let photo = Item {
            digest: None,
            ..item("a", 1)
        };
        let number = fingerprint(&photo);
        assert_eq!(number.to_le_bytes(), hash.as_bytes()[..8]);
        let video = |seconds| Item {
            seconds: Some(seconds),
            ..photo.clone()
        };
        assert_ne!(fingerprint(&video(1.0)), number);
        assert_ne!(fingerprint(&video(1.0)), fingerprint(&video(2.0)));
    }

    fn found(path: &str, content: u8) -> Found {
        Found {
            path: path.into(),
            stamp: Stamp {
                size: 500 + content as i64,
                modified: 2,
            },
            content: [content; 16],
            digests: Vec::new(),
            taken: content as i64 * 1000,
            dated: Origin::FileTime,
            details: crate::media::Details {
                width: 40,
                height: 30,
                ..Default::default()
            },
        }
    }

    fn record(c: &Catalog, volume: i64, item: &Item) -> (Recorded, Option<u32>) {
        let outcome = c.record_item(volume, item).unwrap();
        (outcome.recorded, outcome.left)
    }

    #[test]
    fn a_file_is_the_same_photo_everywhere() {
        let (c, drive, amazon) = catalog();
        let google = c.cloud("google", "", "Google Photos").unwrap();
        assert_eq!(record(&c, amazon, &item("a", 1)), (Recorded::New(0), None));
        assert_eq!(record(&c, amazon, &item("b", 2)), (Recorded::New(1), None));
        // Uploaded twice, to another service, and listed again.
        for (volume, id) in [(amazon, "c"), (google, "a"), (amazon, "a")] {
            let recorded = record(&c, volume, &item(id, 1));
            assert_eq!(recorded, (Recorded::Copy(0), None));
        }
        assert_eq!(c.copies(0).unwrap(), 3);
        assert_eq!(c.nodes(0).unwrap()[1], (amazon, "c".into(), 501));
        assert_eq!(c.at_node(google, "a").unwrap(), Some(0));
        let places = c.facts_of(0).unwrap().unwrap().places;
        assert_eq!(places, super::super::place(amazon) | 1 << (google - 1));

        // Downloaded, and recognised at once.
        assert!(c.may_be_in_cloud(501).unwrap() && !c.may_be_in_cloud(1).unwrap());
        let mut download = found("a.heic", 1);
        download.digests = vec![md5(1)];
        let outcome = c.record(drive, &download).unwrap();
        assert_eq!(outcome.recorded, Recorded::New(0));
        let facts = c.facts_of(0).unwrap().unwrap();
        assert_eq!((facts.shape, facts.taken), (40.0 / 30.0, 9000));

        // Already here, but only recognised later.
        c.record(drive, &found("mine.heic", 2)).unwrap();
        assert_eq!(c.without_digest().unwrap(), [2]);
        assert_eq!(c.set_digest(2, &md5(2)).unwrap(), Some((2, 1)));
        assert_eq!((c.copies(1).unwrap(), c.copies(2).unwrap()), (0, 2));
        assert_eq!(record(&c, amazon, &item("b", 2)), (Recorded::Copy(2), None));
        assert!(c.without_digest().unwrap().is_empty());

        // It was replaced in the cloud by another picture.
        assert_eq!(
            record(&c, amazon, &item("b", 7)),
            (Recorded::New(3), Some(2))
        );
        // The file changed on the drive, so it's not what's in the cloud.
        c.record(drive, &found("mine.heic", 9)).unwrap();
        assert_eq!(c.find_digest(&md5(2)).unwrap(), None);
    }

    #[test]
    fn a_service_without_checksums_is_taken_at_its_word() {
        let (c, _, _) = catalog();
        let icloud = c.cloud("icloud", "me", "iCloud").unwrap();
        let vague = |size| Item {
            digest: None,
            size,
            ..item("a", 1)
        };
        assert_eq!(record(&c, icloud, &vague(10)), (Recorded::New(0), None));
        assert_eq!(record(&c, icloud, &vague(10)), (Recorded::Copy(0), None));
        // It says what it is after all.
        let sum = Item {
            size: 10,
            ..item("a", 1)
        };
        assert_eq!(record(&c, icloud, &sum), (Recorded::Copy(0), None));
        assert_eq!(c.find_digest(&md5(1)).unwrap(), Some(0));
        assert_eq!(record(&c, icloud, &vague(11)), (Recorded::New(1), Some(0)));
        assert_ne!(fingerprint(&vague(10)), fingerprint(&vague(11)));
    }

    #[test]
    fn a_service_fills_gaps() {
        let (c, drive, amazon) = catalog();
        c.record(drive, &found("a.heic", 1)).unwrap();
        c.set_digest(0, &md5(1)).unwrap();
        let more = Item {
            width: 4000,
            height: 3000,
            camera: Some("Leica".into()),
            position: Some((36.4, 25.4)),
            uploaded: Some(77),
            favorite: true,
            reduced: true,
            ..item("a", 1)
        };
        record(&c, amazon, &more);
        let photo = c.describe(0, |volume| (volume == amazon) as u8).unwrap();
        assert_eq!((photo.details.width, photo.taken), (40, 9000));
        assert_eq!(photo.details.camera.as_deref(), Some("Leica"));
        assert_eq!(photo.details.latitude, Some(36.4));
        let [cloud, local] = &photo.copies[..] else {
            panic!("{photo:?}")
        };
        assert_eq!((&*local.path, local.uploaded), ("a.heic", None));
        assert_eq!(cloud.service.as_deref(), Some("amazon"));
        assert_eq!((cloud.uploaded, cloud.size), (Some(77), 501));
        assert!(cloud.favorite && cloud.reduced && !cloud.hidden);
    }

    #[test]
    fn hidden_photos_only_show_when_asked_for() {
        let (c, drive, amazon) = catalog();
        let source = |volume| {
            c.add_source(volume, "").unwrap();
            let all = c.sources().unwrap();
            all.into_iter().find(|s| s.volume == volume).unwrap()
        };
        let cloud = source(amazon);
        c.keep_source(&cloud).unwrap();
        for (id, sum, favorite, hidden) in [
            ("a", 1, false, false),
            ("b", 2, true, false),
            ("c", 3, true, true),
        ] {
            let item = Item {
                favorite,
                hidden,
                ..item(id, sum)
            };
            record(&c, amazon, &item);
        }
        let which = |which| c.photos_of(&cloud, which).unwrap();
        assert_eq!(which(Which::Shown), [0, 1]);
        assert_eq!(which(Which::Favorites), [1]);
        assert_eq!(which(Which::Hidden), [2]);
        assert_eq!(c.count(&cloud).unwrap(), (2, 0));
        let contents = c.contents(amazon).unwrap();
        assert_eq!((contents.favorites, contents.hidden), (1, 1));
        let kept = || -> Vec<bool> { c.facts().unwrap().0.iter().map(|f| f.kept).collect() };
        assert_eq!(kept(), [true, true, false]);
        // On the drive, nobody hid it.
        c.keep_source(&source(drive)).unwrap();
        c.record(drive, &found("c.heic", 3)).unwrap();
        c.set_digest(3, &md5(3)).unwrap();
        assert_eq!(kept(), [true, true, false, true]);
    }

    #[test]
    fn albums_follow_the_service() {
        let (c, _, amazon) = catalog();
        for (id, sum) in [("a", 1), ("b", 2), ("b again", 2), ("c", 3)] {
            record(&c, amazon, &item(id, sum));
        }
        let album = |kind, id: &str, photos| pica_cloud::Album {
            kind,
            id: id.into(),
            name: format!("The {id}"),
            photos,
        };
        let nodes = |all: &[&str]| -> Vec<String> { all.iter().map(|n| n.to_string()).collect() };
        let trips = [album(Kind::Album, "trip", 4), album(Kind::Album, "home", 0)];
        let ids = c.set_albums(amazon, &[Kind::Album], &trips).unwrap();
        c.set_members(amazon, ids[0], &nodes(&["a", "b", "b again", "unknown"]))
            .unwrap();
        let people = [album(Kind::Person, "ada", 2)];
        let ada = c.set_albums(amazon, &[Kind::Person], &people).unwrap()[0];
        assert_eq!(c.contents(amazon).unwrap().albums, [2, 1, 0, 0]);

        let all = c.albums(amazon).unwrap();
        assert_eq!((&*all[0].name, all[0].outdated), ("The trip", false));
        assert!(all[1].id == ada && all[1].outdated);
        let source = Source {
            id: 1,
            volume: amazon,
            drive: String::new(),
            service: None,
            door: None,
            owner: None,
            exported: false,
            path: String::new(),
            kept: false,
        };
        let photos = c.photos_of(&source, Which::Album(ids[0])).unwrap();
        assert_eq!(photos, [0, 1]);
        assert_eq!(
            c.members(amazon, Kind::Album).unwrap(),
            [(ids[0], 0), (ids[0], 1)]
        );
        let described = c.describe(1, |_| 0).unwrap();
        assert_eq!(described.copies[1].albums, ["The trip"]);

        // One photo more, one less, and one album less.
        c.set_members(amazon, ids[0], &nodes(&["b", "c"])).unwrap();
        let again = c.set_albums(amazon, &[Kind::Album], &trips[..1]).unwrap();
        assert_eq!(again, ids[..1]);
        assert_eq!(c.albums(amazon).unwrap().len(), 2);
        c.forget(amazon, "c").unwrap();
        assert_eq!(
            c.photos_of(&source, Which::Album(ids[0])).unwrap(),
            [1],
            "a deleted photo leaves its albums"
        );
    }

    #[test]
    fn what_the_user_says_about_twins_stands() {
        let (c, drive, amazon) = catalog();
        for (id, sum) in [("a", 1), ("b", 2), ("c", 3)] {
            record(&c, amazon, &item(id, sum));
        }
        let twin = |photo, other, same, why| Twin {
            photo,
            other,
            same,
            why,
        };
        c.set_twin(twin(1, 0, true, Why::Name)).unwrap();
        c.set_twin(twin(0, 1, false, Why::Told)).unwrap();
        c.set_twin(twin(0, 1, true, Why::Look)).unwrap();
        c.set_twin(twin(2, 1, true, Why::Look)).unwrap();
        assert_eq!(
            c.twins().unwrap(),
            [twin(0, 1, false, Why::Told), twin(1, 2, true, Why::Look)]
        );
        // The original turns up on a drive, which is still the same shot.
        c.record(drive, &found("b.heic", 2)).unwrap();
        assert_eq!(c.set_digest(3, &md5(2)).unwrap(), Some((3, 1)));
        assert_eq!(
            c.twins().unwrap(),
            [twin(0, 3, false, Why::Told), twin(2, 3, true, Why::Look)]
        );
        assert!(c.drop_photo(1).unwrap().is_some());
        // Then someone paints over it.
        c.record(drive, &found("b.heic", 99)).unwrap();
        assert_eq!(c.twins_of(3).unwrap().len(), 2, "the cloud still has it");
        c.forget(amazon, "b").unwrap();
        c.record(drive, &found("b.heic", 98)).unwrap();
        c.forget(amazon, "c").unwrap();
        c.drop_photo(2).unwrap().unwrap();
        assert!(c.twins().unwrap().iter().all(|t| t.other == 3));
    }

    #[test]
    fn an_old_cloud_library_gets_an_owner() {
        let (c, _, _) = catalog();
        c.db.execute(
            "INSERT INTO volume (uuid, name, service) VALUES ('icloud', 'iCloud', 'icloud')",
            [],
        )
        .unwrap();
        let before = c.volumes().unwrap()["icloud"];
        assert_eq!(c.cloud("icloud", "me", "iCloud").unwrap(), before);
        assert_ne!(c.cloud("icloud", "you", "iCloud").unwrap(), before);
        assert_eq!(c.volumes().unwrap()["icloud:me"], before);
        assert_eq!(c.services().unwrap().len(), 3);
    }
}
