//! Albums of Pica itself. They are like those of a cloud library, in a volume that
//! isn't a drive, but have photos in them instead of files, from anywhere.

use super::{Album, Catalog, id};
use anyhow::{Context, Result, ensure};
use pica_cloud::Kind;
use rusqlite::{OptionalExtension, params};

/// The volume these albums are in.
pub(super) const PICA: &str = "pica";
/// Where they are once the user has removed them, until Pica starts again. So that
/// can be undone, and photos that find each other meanwhile stay together.
const REMOVED: &str = "pica-removed";
/// What's there, for queries that go through the photos in albums.
pub(super) const GONE: &str = "(SELECT album.id FROM album WHERE album.volume =
     (SELECT volume.id FROM volume WHERE uuid = 'pica-removed'))";

impl Catalog {
    /// Where Pica's own albums are, if there are any.
    pub fn own_volume(&self) -> Result<Option<i64>> {
        Ok(self
            .db
            .prepare_cached("SELECT id FROM volume WHERE uuid = ?")?
            .query_row([PICA], |r| r.get(0))
            .optional()?)
    }

    /// Without the people that Pica knows, which nobody fills by hand.
    pub fn own_albums(&self) -> Result<Vec<Album>> {
        let mut albums = match self.own_volume()? {
            Some(volume) => self.albums(volume)?,
            None => Vec::new(),
        };
        albums.retain(|album| album.kind == Kind::Album);
        Ok(albums)
    }

    /// Makes an album in Pica. There can be several of the same name.
    pub fn new_own_album(&self, name: &str) -> Result<i64> {
        self.new_own(Kind::Album, name)
    }

    pub(super) fn new_own(&self, kind: Kind, name: &str) -> Result<i64> {
        let volume = self.volume(PICA, "Pica")?;
        let mut album = self.db.prepare_cached(
            "INSERT INTO album (volume, kind, node, name, photos, asked)
             VALUES (?1, ?2, hex(randomblob(16)), ?3, 0, 0) RETURNING id",
        )?;
        let row = params![volume, kind.number(), name];
        let album: i64 = album.query_row(row, |r| r.get(0))?;
        // Others are known by what a service calls them, and these by their number.
        self.db
            .prepare_cached("UPDATE album SET node = id WHERE id = ?")?
            .execute([album])?;
        Ok(album)
    }

    /// Whether an album is one of Pica's own.
    pub fn is_own_album(&self, album: i64) -> Result<bool> {
        let mut query = self.db.prepare_cached(
            "SELECT 1 FROM album JOIN volume ON volume.id = volume
             WHERE album.id = ? AND kind = ? AND uuid = ?",
        )?;
        Ok(query.exists(params![album, Kind::Album.number(), PICA])?)
    }

    /// Calls one of Pica's own albums something else. Returns what it was called.
    pub fn rename_own_album(&self, album: i64, name: &str) -> Result<String> {
        ensure!(self.is_own_album(album)?, "This album is gone");
        let before = self.album_name(album)?;
        self.db
            .prepare_cached("UPDATE album SET name = ? WHERE id = ?")?
            .execute(params![name, album])?;
        Ok(before.unwrap_or_default())
    }

    /// Removes one of Pica's own albums, or brings it back as it was. Nothing happens
    /// to its photos. Returns what it's called.
    pub fn remove_own_album(&self, album: i64, remove: bool) -> Result<String> {
        let here = self.volume(PICA, "Pica")?;
        let gone = self.volume(REMOVED, "Pica")?;
        let (from, to) = if remove { (here, gone) } else { (gone, here) };
        self.db
            .prepare_cached(
                "UPDATE album SET volume = ? WHERE id = ? AND kind = ? AND volume = ?
                 RETURNING name",
            )?
            .query_row(params![to, album, Kind::Album.number(), from], |r| r.get(0))
            .optional()?
            .context("This album is gone")
    }

    /// Forgets the albums that were removed, for good.
    pub fn forget_removed_albums(&self) -> Result<()> {
        // Deleting nothing would still wait for others who write.
        let is_gone = format!("SELECT 1 FROM album WHERE id IN {GONE}");
        if self.db.prepare(&is_gone)?.exists([])? {
            self.db
                .execute(&format!("DELETE FROM album WHERE id IN {GONE}"), [])?;
        }
        Ok(())
    }

    /// Puts photos into an album of Pica's own, or takes them out. Returns those
    /// that weren't like that before.
    pub fn fill_own_album(&self, album: i64, photos: &[u32], inside: bool) -> Result<Vec<u32>> {
        ensure!(self.is_own_album(album)?, "This album is gone");
        let mut change = self.db.prepare_cached(match inside {
            true => "INSERT OR IGNORE INTO album_photo SELECT ?1, id FROM photo WHERE id = ?2",
            false => "DELETE FROM album_photo WHERE album = ?1 AND photo = ?2",
        })?;
        let mut changed = Vec::new();
        for &photo in photos {
            if change.execute([album, id(photo)])? > 0 {
                changed.push(photo);
            }
        }
        self.db
            .prepare_cached(
                "UPDATE album SET (photos, asked) =
                     (SELECT COUNT(*), COUNT(*) FROM album_photo WHERE album = ?1)
                 WHERE id = ?1",
            )?
            .execute([album])?;
        Ok(changed)
    }

    /// Names of Pica's own albums that a photo is in.
    pub(super) fn own_albums_of(&self, photo: u32) -> Result<Vec<String>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT name FROM album_photo JOIN album ON album.id = album
             WHERE photo = ? AND album NOT IN {GONE} ORDER BY name",
        ))?;
        let rows = query.query_map([id(photo)], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
