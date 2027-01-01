//! What the service has told us about the library, kept on disk, so that next
//! time it only has to say what changed.

use super::{
    api::{Api, Part},
    items::{self, Entry},
    wire::Fields,
};
use crate::{Arrived, Item, http::http_status, tidy};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{io, path::Path, time::Duration};

const APP_ID: i32 = 0x50484732;
const SCHEMA: &str = "
CREATE TABLE state(owner TEXT NOT NULL,
 -- What the list so far is up to. Nothing if there's no whole one yet.
 since TEXT,
 -- What it will be up to at the end of the pages that are coming in, and where
 -- the next one starts.
 until TEXT, page TEXT, more INTEGER NOT NULL DEFAULT 0,
 -- Goes up with every list from the start.
 generation INTEGER NOT NULL DEFAULT 0, complete INTEGER NOT NULL DEFAULT 0);
CREATE TABLE item(key TEXT PRIMARY KEY, entry TEXT NOT NULL, generation INTEGER NOT NULL) WITHOUT ROWID;
CREATE TABLE album(key TEXT PRIMARY KEY, other TEXT, name TEXT NOT NULL, generation INTEGER NOT NULL)
 WITHOUT ROWID;
PRAGMA application_id=1346914098;
PRAGMA user_version=3;";
/// The first version took the focal length for the aperture, that for the exposure
/// time, and that for the focal length.
const REPAIR: &str = "BEGIN;
UPDATE item SET entry = json_set(entry,
 '$.focal_length', json_extract(entry, '$.aperture'),
 '$.aperture', json_extract(entry, '$.exposure'),
 '$.exposure', json_extract(entry, '$.focal_length'));
PRAGMA user_version=2;
COMMIT;";
/// The first version didn't read the lens either, and the second left out videos. So
/// all of it is asked for once more. What's known stays until then.
const AGAIN: &str = "BEGIN;
UPDATE state SET since=NULL, until=NULL, page=NULL, generation=generation+1;
PRAGMA user_version=3;
COMMIT;";
/// In case the service never says that it's done.
const ROUNDS: usize = 20;

pub struct Mirror(Connection);

#[derive(Default)]
struct State {
    since: Option<String>,
    until: Option<String>,
    page: Option<String>,
    more: bool,
    complete: bool,
}

/// An album of the user's. Photos can refer to it by either key.
pub struct Album {
    pub key: String,
    pub other: Option<String>,
    pub name: String,
}

impl Mirror {
    /// Opens the notes about an account. Those about another one are replaced.
    pub fn open(path: &Path, owner: &str) -> Result<Self> {
        if let Ok(Some(mirror)) = Self::try_open(path, owner) {
            return Ok(mirror);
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
        Self::try_open(path, owner)?.context("can't keep notes about the library")
    }

    fn try_open(path: &Path, owner: &str) -> Result<Option<Self>> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;",
        )?;
        let app: i32 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let empty = "SELECT COUNT(*)=0 FROM sqlite_schema";
        if app == 0 && db.query_row(empty, [], |r| r.get(0))? {
            let tx = db.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.execute("INSERT INTO state(owner) VALUES(?1)", [owner])?;
            tx.commit()?;
        } else if app != APP_ID {
            return Ok(None);
        }
        let version: i32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (before, change) in [(2, REPAIR), (3, AGAIN)] {
            if version < before {
                db.execute_batch(change)?;
            }
        }
        let stored: String = db.query_row("SELECT owner FROM state", [], |r| r.get(0))?;
        Ok((stored == owner).then_some(Self(db)))
    }

    fn state(&self) -> Result<State> {
        let query = "SELECT since, until, page, more, complete FROM state";
        Ok(self.0.query_row(query, [], |r| {
            Ok(State {
                since: r.get(0)?,
                until: r.get(1)?,
                page: r.get(2)?,
                more: r.get(3)?,
                complete: r.get(4)?,
            })
        })?)
    }

    /// Saves one answer. Returns the photos in it.
    fn save(&mut self, answer: &[u8], first: bool) -> Result<Vec<Item>> {
        let answer = Fields::new(answer)?.at(&[1]).unwrap_or_default();
        let tx = self.0.transaction()?;
        let mut photos = Vec::new();
        for item in answer.all(2) {
            match items::read(item) {
                Some((key, Some(entry))) => {
                    photos.extend((!entry.copy).then(|| entry.item(key)));
                    tx.prepare_cached(
                        "INSERT OR REPLACE INTO item
                         VALUES (?1, ?2, (SELECT generation FROM state))",
                    )?
                    .execute(params![key, serde_json::to_string(&entry)?])?;
                }
                // It may have been a photo of the user's before.
                Some((key, None)) => forget(&tx, key)?,
                None => {}
            }
        }
        for album in answer.all(3) {
            let Some(key) = album.text(&[1]).filter(|key| items::is_key(key)) else {
                continue;
            };
            let Some(name) = album.text(&[2, 5]).and_then(tidy) else {
                forget(&tx, key)?;
                continue;
            };
            tx.prepare_cached(
                "INSERT OR REPLACE INTO album
                 VALUES (?1, ?2, ?3, (SELECT generation FROM state))",
            )?
            .execute(params![key, album.text(&[4, 2, 3]), name])?;
        }
        for gone in answer.all(9) {
            // Different kinds of things are in different places, and keys are
            // unique among all of them.
            for path in [&[1, 2, 1][..], &[1, 5, 2], &[1, 7, 1]] {
                gone.text(path).map_or(Ok(()), |key| forget(&tx, key))?;
            }
        }
        // The first page says how far the list will go. The others repeat it, or
        // don't say.
        if first {
            let more = answer.int(&[7]) == Some(2);
            let until = answer.text(&[6]);
            tx.execute("UPDATE state SET until=?1, more=?2", params![until, more])?;
        }
        tx.execute("UPDATE state SET page=?1", [answer.text(&[1])])?;
        tx.commit()?;
        Ok(photos)
    }

    /// That was the last page. Returns whether there's a newer list already.
    fn finish(&mut self) -> Result<bool> {
        let state = self.state()?;
        let tx = self.0.transaction()?;
        for table in ["item", "album"] {
            let gone = "WHERE generation < (SELECT generation FROM state)";
            tx.execute(&format!("DELETE FROM {table} {gone}"), [])?;
        }
        tx.execute(
            "UPDATE state SET since=COALESCE(until, since), until=NULL, page=NULL, complete=1",
            [],
        )?;
        tx.commit()?;
        Ok(state.more && state.until.is_some() && state.until != state.since)
    }

    /// Forgets how far it got, but not what it knows until it knows better.
    fn start_over(&mut self) -> Result<()> {
        let query = "UPDATE state SET since=NULL, until=NULL, page=NULL, generation=generation+1";
        self.0.execute(query, [])?;
        Ok(())
    }

    /// Asks for changes until there are none.
    pub fn sync(&mut self, api: &Api, arrived: &mut Arrived) -> Result<()> {
        arrived(self.unfinished()?)?;
        let mut restarted = false;
        for _ in 0..ROUNDS {
            match self.round(|part| api.list(part), arrived) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                // It doesn't remember what we have, or never understood.
                Err(error) if !restarted && is_forgotten(&error) && self.has_begun()? => {
                    restarted = true;
                    self.start_over()?;
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// The photos of a list that broke off.
    fn unfinished(&self) -> Result<Vec<Item>> {
        let mut photos = Vec::new();
        if !self.state()?.complete {
            self.visit(|key, entry| photos.extend((!entry.copy).then(|| entry.item(key))))?;
        }
        Ok(photos)
    }

    fn has_begun(&self) -> Result<bool> {
        let state = self.state()?;
        Ok(state.since.is_some() || state.page.is_some())
    }

    /// Goes through one list of changes, from where it broke off if it did.
    fn round(
        &mut self,
        ask: impl Fn(Part) -> Result<Vec<u8>>,
        arrived: &mut Arrived,
    ) -> Result<bool> {
        let State { since, page, .. } = self.state()?;
        let since = since.as_deref();
        let mut page = page;
        if page.is_none() {
            arrived(self.save(&ask(Part::First { since })?, true)?)?;
            page = self.state()?.page;
        }
        while let Some(from) = page {
            arrived(self.save(&ask(Part::Next { since, from: &from })?, false)?)?;
            page = self.state()?.page;
            ensure!(page.as_ref() != Some(&from), "Google Photos repeats itself");
        }
        self.finish()
    }

    /// Goes through all photos there are.
    pub fn each(&self, visit: impl FnMut(&str, Entry)) -> Result<()> {
        ensure!(self.state()?.complete, "the list isn't complete");
        self.visit(visit)
    }

    fn visit(&self, mut visit: impl FnMut(&str, Entry)) -> Result<()> {
        let mut query = self.0.prepare("SELECT key, entry FROM item")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let entry = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
            visit(row.get_ref(0)?.as_str()?, entry);
        }
        Ok(())
    }

    pub fn albums(&self) -> Result<Vec<Album>> {
        let mut query = self.0.prepare("SELECT key, other, name FROM album")?;
        let albums = query.query_map([], |r| {
            Ok(Album {
                key: r.get(0)?,
                other: r.get(1)?,
                name: r.get(2)?,
            })
        })?;
        Ok(albums.collect::<Result<_, _>>()?)
    }

    pub fn find(&self, key: &str) -> Result<Option<Entry>> {
        let query = "SELECT entry FROM item WHERE key=?1";
        let entry: Option<String> = self.0.query_row(query, [key], |r| r.get(0)).optional()?;
        Ok(entry
            .map(|entry| serde_json::from_str(&entry))
            .transpose()?)
    }
}

fn forget(tx: &Connection, key: &str) -> Result<()> {
    for query in [
        "DELETE FROM item WHERE key=?1",
        "DELETE FROM album WHERE key=?1",
    ] {
        tx.prepare_cached(query)?.execute([key])?;
    }
    Ok(())
}

/// Whether the service has no use for what we told it about the last list.
fn is_forgotten(error: &anyhow::Error) -> bool {
    let io = error.downcast_ref::<io::Error>();
    matches!(io.and_then(http_status), Some(400 | 404 | 410 | 412))
}

#[cfg(test)]
mod tests {
    use super::{super::wire::Message, *};
    use crate::http::HttpStatus;
    use std::cell::RefCell;

    fn photo(key: &str) -> Message {
        let still = Message::default().message(2, &Message::default());
        let about = Message::default().text(4, &format!("{key}.jpg"));
        let photo = Message::default().text(1, key).message(2, &about);
        photo.message(5, &still)
    }

    struct Page<'a> {
        photos: &'a [&'a str],
        gone: &'a [&'a str],
        next: &'a str,
        until: &'a str,
        more: bool,
    }

    fn page(page: Page) -> Vec<u8> {
        let inner = Message::default()
            .text(1, page.next)
            .each(2, page.photos, |key| photo(key))
            .text(6, page.until)
            .int(7, if page.more { 2 } else { 1 })
            .each(9, page.gone, |key| {
                let key = Message::default().text(1, key);
                let what = Message::default().int(1, 1).message(2, &key);
                Message::default().message(1, &what)
            });
        Message::default().message(1, &inner).as_bytes().to_vec()
    }

    fn keys(mirror: &Mirror) -> Vec<String> {
        let mut keys = Vec::new();
        mirror.each(|key, _| keys.push(key.to_owned())).unwrap();
        keys
    }

    /// Answers these questions, in this order.
    fn run(mirror: &mut Mirror, talk: &[(&str, Option<Vec<u8>>)]) -> Result<bool> {
        let left = RefCell::new(talk.iter());
        let ask = |part: Part| {
            let mut left = left.borrow_mut();
            let (asked, answer) = left.next().expect("one question too many");
            let since = |since: Option<&str>| since.unwrap_or("-").to_owned();
            let question = match part {
                Part::First { since: s } => since(s),
                Part::Next { since: s, from } => format!("{} {from}", since(s)),
            };
            assert_eq!(question, *asked);
            answer.clone().ok_or_else(|| {
                let status = HttpStatus {
                    service: "Google Photos",
                    status: 400,
                    detail: None,
                };
                io::Error::other(status).into()
            })
        };
        let result = mirror.round(ask, &mut |_| Ok(()));
        assert!(left.borrow_mut().next().is_none());
        result
    }

    #[test]
    fn what_was_read_wrong_is_put_right() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("google.sqlite3");
        drop(Mirror::open(&path, "me").unwrap());
        let old = Connection::open(&path).unwrap();
        // 6.8 mm, f/1.8 and 1/120 s, as the first version understood it.
        old.execute_batch(
            r#"INSERT INTO item VALUES
                 ('a', '{"name":"a.jpg","aperture":6.8,"exposure":1.8,"focal_length":0.008333334}', 0),
                 ('b', '{"name":"b.jpg","aperture":null,"exposure":null,"focal_length":null}', 0);
               UPDATE state SET since='t1', complete=1;
               PRAGMA user_version=1;"#,
        )
        .unwrap();
        drop(old);
        for _ in 0..2 {
            let mirror = Mirror::open(&path, "me").unwrap();
            let entry = mirror.find("a").unwrap().unwrap();
            let shot = (entry.focal_length, entry.aperture, entry.exposure);
            assert_eq!(shot, (Some(6.8), Some(1.8), Some(0.008333334)));
            assert_eq!(mirror.find("b").unwrap().unwrap().aperture, None);
            // It's all there, and asked for again.
            assert_eq!(keys(&mirror), ["a", "b"]);
            assert!(!mirror.has_begun().unwrap());
        }
    }

    #[test]
    fn a_list_from_before_there_were_videos_is_asked_for_again() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("google.sqlite3");
        drop(Mirror::open(&path, "me").unwrap());
        let old = Connection::open(&path).unwrap();
        let before = r#"INSERT INTO item VALUES ('a', '{"name":"a.jpg","aperture":1.8}', 0);
             UPDATE state SET since='t1', complete=1;
             PRAGMA user_version=2;"#;
        old.execute_batch(before).unwrap();
        drop(old);
        let mut mirror = Mirror::open(&path, "me").unwrap();
        assert_eq!(keys(&mirror), ["a"]);
        assert_eq!(mirror.find("a").unwrap().unwrap().aperture, Some(1.8));
        let all = Page {
            photos: &["a", "film"],
            gone: &[],
            next: "",
            until: "t2",
            more: false,
        };
        assert!(!run(&mut mirror, &[("-", Some(page(all)))]).unwrap());
        drop(mirror);
        // Only once.
        let mirror = Mirror::open(&path, "me").unwrap();
        assert_eq!(keys(&mirror), ["a", "film"]);
        assert!(mirror.has_begun().unwrap());
    }

    #[test]
    fn a_list_goes_on_where_it_broke_off() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("google.sqlite3");
        let mut mirror = Mirror::open(&path, "me").unwrap();
        let answer = |photos, gone, next, until, more| {
            Some(page(Page {
                photos,
                gone,
                next,
                until,
                more,
            }))
        };
        let talk = [
            ("-", answer(&["a", "b"], &[], "p2", "t1", true)),
            ("- p2", None),
        ];
        assert!(is_forgotten(&run(&mut mirror, &talk).unwrap_err()));
        let photos = mirror.unfinished().unwrap();
        assert_eq!([&*photos[0].name, &photos[1].name], ["a.jpg", "b.jpg"]);
        // Half a list isn't one.
        assert!(mirror.each(|_, _| {}).is_err());
        drop(mirror);

        let mut mirror = Mirror::open(&path, "me").unwrap();
        let talk = [("- p2", answer(&["c"], &[], "", "", false))];
        // The first page said there's more.
        assert!(run(&mut mirror, &talk).unwrap());
        assert_eq!(keys(&mirror), ["a", "b", "c"]);
        assert!(mirror.unfinished().unwrap().is_empty());
        let talk = [
            ("t1", answer(&["d"], &["a"], "p2", "t2", false)),
            ("t1 p2", answer(&[], &["b"], "", "", false)),
        ];
        assert!(!run(&mut mirror, &talk).unwrap());
        assert_eq!(keys(&mirror), ["c", "d"]);
        assert_eq!(mirror.find("c").unwrap().unwrap().name, "c.jpg");
        assert!(mirror.find("a").unwrap().is_none());

        // From the start, everything stays until the new list is whole.
        assert!(mirror.has_begun().unwrap());
        mirror.start_over().unwrap();
        let talk = [
            ("-", answer(&["d"], &[], "p2", "t3", false)),
            ("- p2", None),
        ];
        assert!(run(&mut mirror, &talk).is_err());
        assert_eq!(keys(&mirror), ["c", "d"]);
        let talk = [("- p2", answer(&["e"], &[], "", "", false))];
        assert!(!run(&mut mirror, &talk).unwrap());
        assert_eq!(keys(&mirror), ["d", "e"]);

        drop(mirror);
        let mirror = Mirror::open(&path, "someone").unwrap();
        assert!(!mirror.has_begun().unwrap());
        assert!(mirror.each(|_, _| {}).is_err());
    }
}
