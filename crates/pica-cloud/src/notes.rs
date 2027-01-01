//! What a service has said about a library, kept on disk, so that next time it
//! only has to say what changed.
//!
//! The same is true for whoever asked: the notes remember what's different from the
//! last time that was handed over. So it costs as much as there is news, however
//! large the library is.

use crate::{Album, Arrived, Item, Listing};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::HashSet, io, path::Path, time::Duration};

/// Goes up when Pica takes something else from what's in the notes of any service.
/// Then all of it is handed over once more.
const READS: u32 = 1;
/// As many photos as are handed over at once.
const BATCH: usize = 4096;

/// The notes of one service.
pub struct Format {
    /// Tells them from those of others.
    pub app: i32,
    /// Has a table `state` with an `owner`.
    pub schema: &'static str,
    /// What came later, and the version that has it.
    pub changes: &'static [(i32, &'static [&'static str])],
}

/// A part of every service's notes. Where `there` isn't set, it's gone.
pub const CHANGES: &str = "
CREATE TABLE handed(name TEXT NOT NULL, revision INTEGER NOT NULL, since INTEGER NOT NULL);
INSERT INTO handed VALUES(lower(hex(randomblob(8))), 1, 1);
CREATE TABLE changed(kind INTEGER NOT NULL, id TEXT NOT NULL, there INTEGER NOT NULL,
 revision INTEGER NOT NULL, PRIMARY KEY(kind, id)) WITHOUT ROWID;";

/// For those that say what's in an album by naming the album and the photo.
pub const INSIDE: &str = "
CREATE TABLE inside(album TEXT NOT NULL, photo TEXT NOT NULL, PRIMARY KEY(album, photo))
 WITHOUT ROWID;
CREATE INDEX inside_photo ON inside(photo);";

#[derive(Clone, Copy)]
pub enum What {
    Photo = 0,
    Album = 1,
}

/// Opens the notes about an account. Those about another one are replaced.
pub fn open(path: &Path, owner: &str, format: &Format) -> Result<Connection> {
    if let Ok(Some(db)) = try_open(path, owner, format) {
        return Ok(db);
    }
    // Nothing is lost: the service tells it all again.
    for end in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(end);
        match std::fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    try_open(path, owner, format)?.context("can't keep notes about the library")
}

fn try_open(path: &Path, owner: &str, format: &Format) -> Result<Option<Connection>> {
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(10))?;
    // IDs have no order, so a page of a list changes the file in hundreds of places.
    // Most of these change again soon, which is why it's only brought up to date after
    // 64 MB. That halves the time for a first list of a few hundred thousand photos.
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
         PRAGMA wal_autocheckpoint=16384;",
    )?;
    let app: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let empty = "SELECT COUNT(*)=0 FROM sqlite_schema";
    if app == 0 && db.query_row(empty, [], |r| r.get(0))? {
        let tx = db.transaction()?;
        tx.execute_batch(format.schema)?;
        tx.execute("INSERT INTO state(owner) VALUES(?1)", [owner])?;
        tx.commit()?;
    } else if app != format.app {
        return Ok(None);
    }
    let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (after, change) in format.changes {
        if version < *after {
            let tx = db.transaction()?;
            change.iter().try_for_each(|part| tx.execute_batch(part))?;
            tx.execute_batch(&format!("PRAGMA user_version={after}"))?;
            tx.commit()?;
        }
    }
    let stored: String = db.query_row("SELECT owner FROM state", [], |r| r.get(0))?;
    Ok((stored == owner).then_some(db))
}

/// Starts handing over what's different from `since`. Returns whether that's
/// everything, because these notes know nothing about that.
pub fn begin(db: &mut Connection, since: Option<&str>) -> Result<bool> {
    let tx = db.transaction()?;
    let (name, revision, first): (String, i64, i64) =
        tx.query_row("SELECT name, revision, since FROM handed", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    let of_these = since.and_then(|since| since.strip_prefix(&format!("{READS}:{name}:")));
    let since = of_these.and_then(|since| since.parse().ok());
    let since = since.filter(|since| (first..revision).contains(since));
    if let Some(since) = since {
        // Whoever has that doesn't need what came before.
        tx.execute("DELETE FROM changed WHERE revision <= ?1", [since])?;
        tx.execute("UPDATE handed SET since = ?1", [since])?;
    }
    tx.commit()?;
    Ok(since.is_none())
}

/// Ends it. What's returned stands for everything that was handed over until now.
pub fn end(db: &mut Connection, whole: bool) -> Result<String> {
    let tx = db.transaction()?;
    if whole {
        tx.execute("DELETE FROM changed", [])?;
        tx.execute("UPDATE handed SET since = revision", [])?;
    }
    let mark = tx.query_row(
        "UPDATE handed SET revision = revision + 1 RETURNING name, revision - 1",
        [],
        |r| {
            let (name, revision) = (r.get::<_, String>(0)?, r.get::<_, i64>(1)?);
            Ok(format!("{READS}:{name}:{revision}"))
        },
    )?;
    tx.commit()?;
    Ok(mark)
}

/// Takes note that something is new, different or gone.
pub fn touch(db: &Connection, what: What, id: &str, there: bool) -> Result<()> {
    db.prepare_cached(
        "INSERT OR REPLACE INTO changed VALUES(?1, ?2, ?3, (SELECT revision FROM handed))",
    )?
    .execute(params![what as i64, id, there])?;
    Ok(())
}

/// What has changed, of those that are there or gone.
pub fn changed(db: &Connection, what: What, there: bool) -> Result<Vec<String>> {
    let mut query = db.prepare_cached("SELECT id FROM changed WHERE kind=?1 AND there=?2")?;
    let ids = query.query_map(params![what as i64, there], |r| r.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// Says which albums a photo is in now.
pub fn set_inside<'a>(
    db: &Connection,
    photo: &str,
    albums: impl Iterator<Item = &'a str>,
) -> Result<()> {
    let now: HashSet<&str> = albums.collect();
    let before: HashSet<String> = db
        .prepare_cached("SELECT album FROM inside WHERE photo=?1")?
        .query_map([photo], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for album in before.iter().filter(|album| !now.contains(&***album)) {
        put(db, album, photo, false)?;
    }
    for album in now.into_iter().filter(|album| !before.contains(*album)) {
        put(db, album, photo, true)?;
    }
    Ok(())
}

/// Puts a photo in an album, or takes it out.
pub fn put(db: &Connection, album: &str, photo: &str, inside: bool) -> Result<()> {
    let query = match inside {
        true => "INSERT OR IGNORE INTO inside VALUES(?1, ?2)",
        false => "DELETE FROM inside WHERE album=?1 AND photo=?2",
    };
    db.prepare_cached(query)?.execute([album, photo])?;
    touch(db, What::Album, album, true)
}

/// The photos in an album.
pub fn inside(db: &Connection, album: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached("SELECT photo FROM inside WHERE album=?1")?;
    let photos = query.query_map([album], |r| r.get(0))?;
    Ok(photos.collect::<Result<_, _>>()?)
}

/// Hands over photos a few thousand at a time.
pub struct Batches<'a, 'b> {
    waiting: Vec<Item>,
    arrived: &'a mut Arrived<'b>,
}

impl<'a, 'b> Batches<'a, 'b> {
    pub fn new(arrived: &'a mut Arrived<'b>) -> Self {
        Self {
            waiting: Vec::new(),
            arrived,
        }
    }

    pub fn add(&mut self, item: Item) -> Result<()> {
        self.waiting.push(item);
        match self.waiting.len() {
            BATCH => (self.arrived)(std::mem::take(&mut self.waiting)),
            _ => Ok(()),
        }
    }

    pub fn finish(self) -> Result<()> {
        (self.arrived)(self.waiting)
    }
}

/// Puts together what's left to say once all photos have arrived. `all` are the
/// albums there are, and `find` has one, with its photos.
pub fn listing(
    db: &mut Connection,
    whole: bool,
    all: impl FnOnce(&Connection) -> Result<Vec<String>>,
    find: impl Fn(&Connection, &str) -> Result<Option<(Album, Vec<String>)>>,
) -> Result<Listing> {
    let mut listing = Listing {
        whole,
        gone: changed(db, What::Photo, false)?,
        ..Listing::default()
    };
    let albums = match whole {
        true => all(db)?,
        false => changed(db, What::Album, true)?,
    };
    let mut seen = HashSet::new();
    for id in albums {
        match find(db, &id)? {
            Some((mut album, photos)) => {
                // Some go by several names.
                if seen.insert(album.id.clone()) {
                    album.photos = photos.len() as u32;
                    listing.albums.push((album, photos));
                }
            }
            None => listing.gone_albums.push(id),
        }
    }
    listing.mark = end(db, whole)?;
    Ok(listing)
}

/// One text, if there's a row for it.
pub fn text(db: &Connection, query: &str, key: &str) -> Result<Option<String>> {
    let found = db.prepare_cached(query)?.query_row([key], |r| r.get(0));
    Ok(found.optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format {
        app: 77,
        schema: "CREATE TABLE state(owner TEXT NOT NULL); PRAGMA application_id=77;",
        changes: &[(1, &[CHANGES, INSIDE])],
    };

    fn sorted(mut ids: Vec<String>) -> Vec<String> {
        ids.sort();
        ids
    }

    #[test]
    fn only_what_changed_is_handed_over() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.sqlite3");
        let mut db = open(&path, "me", &FORMAT).unwrap();
        let photo = |db: &Connection, id, there| touch(db, What::Photo, id, there).unwrap();
        photo(&db, "a", true);
        assert!(begin(&mut db, None).unwrap());
        photo(&db, "b", true);
        let first = end(&mut db, true).unwrap();

        // Nothing is new.
        assert!(!begin(&mut db, Some(&first)).unwrap());
        assert!(changed(&db, What::Photo, true).unwrap().is_empty());
        photo(&db, "b", false);
        photo(&db, "c", true);
        let second = end(&mut db, false).unwrap();
        photo(&db, "d", true);

        // Pica ended before it could take note of that, so it's told again.
        drop(db);
        let mut db = open(&path, "me", &FORMAT).unwrap();
        assert!(!begin(&mut db, Some(&first)).unwrap());
        let there = changed(&db, What::Photo, true).unwrap();
        assert_eq!(sorted(there), ["c", "d"]);
        assert_eq!(changed(&db, What::Photo, false).unwrap(), ["b"]);
        assert!(!begin(&mut db, Some(&second)).unwrap());
        assert_eq!(changed(&db, What::Photo, true).unwrap(), ["d"]);

        // What's forgotten can't be told again, and nobody can have what's to come.
        for since in [&*first, "", "x", &second.replace(':', ";")] {
            assert!(begin(&mut db, Some(since)).unwrap(), "{since}");
        }
        let (start, _) = second.rsplit_once(':').unwrap();
        assert!(begin(&mut db, Some(&format!("{start}:3"))).unwrap());
        assert!(begin(&mut db, Some(&format!("9{second}"))).unwrap());
        // Somebody else's notes, or new ones.
        drop(db);
        let mut db = open(&path, "someone", &FORMAT).unwrap();
        assert!(begin(&mut db, Some(&second)).unwrap());
    }

    #[test]
    fn albums_change_with_what_is_in_them() {
        let folder = tempfile::tempdir().unwrap();
        let mut db = open(&folder.path().join("notes"), "me", &FORMAT).unwrap();
        let news = |db: &mut Connection| {
            let albums = sorted(changed(db, What::Album, true).unwrap());
            end(db, true).unwrap();
            albums
        };
        set_inside(&db, "a", ["x", "y"].into_iter()).unwrap();
        assert_eq!(news(&mut db), ["x", "y"]);
        set_inside(&db, "a", ["y", "x", "y"].into_iter()).unwrap();
        assert!(news(&mut db).is_empty());
        set_inside(&db, "a", ["y", "z"].into_iter()).unwrap();
        assert_eq!(news(&mut db), ["x", "z"]);
        put(&db, "y", "b", true).unwrap();
        assert_eq!(sorted(inside(&db, "y").unwrap()), ["a", "b"]);
        assert!(inside(&db, "x").unwrap().is_empty());
        set_inside(&db, "a", [].into_iter()).unwrap();
        assert_eq!(news(&mut db), ["y", "z"]);
    }
}
