//! What Google has told us about the library, kept on disk.

use super::{
    api::{Api, Part},
    items::{self, Entry},
    wire::Fields,
};
use crate::{
    Album, Arrived, Item, Kind, Listing,
    http::http_status,
    notes::{self, Batches, CHANGES, Format, What, touch},
    tidy,
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{io, path::Path};

const FORMAT: Format = Format {
    app: 0x50484732,
    schema: SCHEMA,
    changes: &[(2, &[REPAIR]), (3, &[AGAIN]), (4, &[CHANGES, PARTS])],
};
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
const REPAIR: &str = "
UPDATE item SET entry = json_set(entry,
 '$.focal_length', json_extract(entry, '$.aperture'),
 '$.aperture', json_extract(entry, '$.exposure'),
 '$.exposure', json_extract(entry, '$.focal_length'));";
/// The first version didn't read the lens either, and the second left out videos. So
/// all of it is asked for once more. What's known stays until then.
const AGAIN: &str = "
UPDATE state SET since=NULL, until=NULL, page=NULL, generation=generation+1;";
/// Finds photos by their twins, albums and places. An album has copies of its photos,
/// and the twin tells of which.
const PARTS: &str = "
ALTER TABLE item ADD COLUMN twin TEXT AS (COALESCE(entry->>'$.twin', ''));
ALTER TABLE item ADD COLUMN copy INTEGER AS (COALESCE(entry->>'$.copy', 0));
ALTER TABLE item ADD COLUMN album TEXT AS (entry->>'$.album');
ALTER TABLE item ADD COLUMN place TEXT AS (entry->>'$.place[0]');
ALTER TABLE item ADD COLUMN place_name TEXT AS (entry->>'$.place[1]');
CREATE INDEX item_twin ON item(twin, copy, album);
CREATE INDEX item_album ON item(album, twin) WHERE album IS NOT NULL;
CREATE INDEX item_place ON item(place, place_name, twin) WHERE place IS NOT NULL AND copy = 0;";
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

impl Mirror {
    pub fn open(path: &Path, owner: &str) -> Result<Self> {
        Ok(Self(notes::open(path, owner, &FORMAT)?))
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
                    replace(&tx, key, Some(&entry))?;
                    photos.extend((!entry.copy).then(|| entry.item(key)));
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
            touch(&tx, What::Album, key, true)?;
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
            let old = format!(
                "SELECT key FROM {table} WHERE generation < (SELECT generation FROM state)"
            );
            let keys = tx
                .prepare(&old)?
                .query_map([], |r| r.get(0))?
                .collect::<Result<Vec<String>, _>>()?;
            keys.iter().try_for_each(|key| forget(&tx, key))?;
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

    /// Asks for changes until there are none, and hands over what's different from what
    /// there was `since`.
    pub fn update(
        &mut self,
        api: &Api,
        since: Option<&str>,
        arrived: &mut Arrived,
    ) -> Result<Listing> {
        let whole = notes::begin(&mut self.0, since)?;
        self.hand_over(whole, arrived)?;
        self.sync(api, arrived)?;
        self.listing(whole)
    }

    /// What's known already, from a list that broke off or was lost.
    fn hand_over(&self, whole: bool, arrived: &mut Arrived) -> Result<()> {
        let mut photos = Batches::new(arrived);
        if whole {
            let query = "SELECT key, entry FROM item WHERE copy = 0";
            let mut query = self.0.prepare(query)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let entry: Entry = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
                photos.add(entry.item(row.get_ref(0)?.as_str()?))?;
            }
        } else {
            for id in notes::changed(&self.0, What::Photo, true)? {
                let Some((key, _)) = items::split(&id) else {
                    continue;
                };
                if let Some(entry) = self.find(key)? {
                    photos.add(entry.item(key))?;
                }
            }
        }
        photos.finish()
    }

    fn listing(&mut self, whole: bool) -> Result<Listing> {
        ensure!(self.state()?.complete, "the list isn't complete");
        let all = |db: &Connection| {
            let mut query = db.prepare("SELECT key FROM album")?;
            let keys = query.query_map([], |r| r.get(0))?;
            Ok(keys.collect::<Result<_, _>>()?)
        };
        let mut listing = notes::listing(&mut self.0, whole, all, album)?;
        // Google makes many things that it calls the same but doesn't fill.
        let empty = listing
            .albums
            .extract_if(.., |(_, photos)| photos.is_empty());
        let empty: Vec<String> = empty.map(|(album, _)| album.id).collect();
        listing.gone_albums.extend(empty);
        Ok(listing)
    }

    fn sync(&mut self, api: &Api, arrived: &mut Arrived) -> Result<()> {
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

    /// The places where photos were taken, going by Google.
    pub fn places(&self) -> Result<Vec<Album>> {
        let mut query = self.0.prepare(
            "SELECT place, MIN(place_name), COUNT(*) FROM item
             WHERE place IS NOT NULL AND copy = 0 GROUP BY place",
        )?;
        let places = query.query_map([], |r| {
            Ok(Album {
                kind: Kind::Place,
                id: r.get(0)?,
                name: r.get(1)?,
                photos: r.get(2)?,
            })
        })?;
        Ok(places.collect::<Result<_, _>>()?)
    }

    pub fn in_place(&self, place: &str) -> Result<Vec<String>> {
        ids(
            &self.0,
            "SELECT key, twin FROM item WHERE place = ?1 AND place IS NOT NULL AND copy = 0",
            place,
        )
    }

    pub fn find(&self, key: &str) -> Result<Option<Entry>> {
        let entry = notes::text(&self.0, "SELECT entry FROM item WHERE key=?1", key)?;
        Ok(entry
            .map(|entry| serde_json::from_str(&entry))
            .transpose()?)
    }
}

fn ids(db: &Connection, query: &str, of: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(query)?;
    let ids = query.query_map([of], |r| {
        Ok(items::id(r.get_ref(0)?.as_str()?, r.get_ref(1)?.as_str()?))
    })?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// An album of the user's, by either of its keys. Photos can refer to both.
fn album(db: &Connection, key: &str) -> Result<Option<(Album, Vec<String>)>> {
    let find = "SELECT key, other, name FROM album WHERE key=?1 OR other=?1 ORDER BY key<>?1";
    let found = db.prepare_cached(find)?.query_row([key], |r| {
        let album = Album {
            id: r.get(0)?,
            name: r.get(2)?,
            ..Album::default()
        };
        Ok((album, r.get::<_, Option<String>>(1)?))
    });
    let Some((album, other)) = found.optional()? else {
        return Ok(None);
    };
    let inside = "SELECT DISTINCT p.key, p.twin FROM item c JOIN item p ON p.twin = c.twin
         WHERE c.album = ?1 AND c.album IS NOT NULL AND p.copy = 0";
    let mut photos = ids(db, inside, &album.id)?;
    if let Some(other) = other {
        photos.extend(ids(db, inside, &other)?);
        photos.sort_unstable();
        photos.dedup();
    }
    Ok(Some((album, photos)))
}

/// Writes down what's new about a photo, or that it's gone, and what that means for
/// the albums.
fn replace(tx: &Connection, key: &str, now: Option<&Entry>) -> Result<()> {
    let before = "SELECT twin, copy, album FROM item WHERE key=?1";
    let before = tx.prepare_cached(before)?.query_row([key], |r| {
        let before: (String, bool, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?);
        Ok(before)
    });
    let before = before.optional()?;
    let same = match (&before, now) {
        (Some((twin, copy, _)), Some(now)) => *twin == now.twin && *copy == now.copy,
        (None, None) => return Ok(()),
        _ => false,
    };
    // Copies make these albums have photos with that twin, which is different now.
    let with_twin = |twin: &str| -> Result<()> {
        let albums = "SELECT DISTINCT album FROM item WHERE twin=?1 AND album IS NOT NULL";
        let mut albums = tx.prepare_cached(albums)?;
        let albums = albums.query_map([twin], |r| r.get(0))?;
        for album in albums.collect::<Result<Vec<String>, _>>()? {
            touch(tx, What::Album, &album, true)?;
        }
        Ok(())
    };
    if let Some((twin, copy, album)) = &before {
        if !copy && !same {
            touch(tx, What::Photo, &items::id(key, twin), false)?;
            with_twin(twin)?;
        }
        let stays = same && now.is_some_and(|now| now.album == *album);
        if let Some(album) = album
            && !stays
        {
            touch(tx, What::Album, album, true)?;
        }
    }
    let Some(now) = now else {
        tx.prepare_cached("DELETE FROM item WHERE key=?1")?
            .execute([key])?;
        return Ok(());
    };
    tx.prepare_cached(
        "INSERT OR REPLACE INTO item(key, entry, generation)
         VALUES (?1, ?2, (SELECT generation FROM state))",
    )?
    .execute(params![key, serde_json::to_string(now)?])?;
    if !now.copy {
        touch(tx, What::Photo, &items::id(key, &now.twin), true)?;
        if !same {
            with_twin(&now.twin)?;
        }
    }
    let stays = same && before.is_some_and(|before| before.2 == now.album);
    match &now.album {
        Some(album) if !stays => touch(tx, What::Album, album, true),
        _ => Ok(()),
    }
}

fn forget(tx: &Connection, key: &str) -> Result<()> {
    replace(tx, key, None)?;
    let album = tx
        .prepare_cached("DELETE FROM album WHERE key=?1")?
        .execute([key])?;
    match album {
        0 => Ok(()),
        _ => touch(tx, What::Album, key, true),
    }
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
        let mut keys = mirror.0.prepare("SELECT key FROM item").unwrap();
        let keys = keys.query_map([], |r| r.get(0)).unwrap();
        keys.collect::<Result<_, _>>().unwrap()
    }

    /// Everything that's known so far.
    fn names(mirror: &Mirror) -> Vec<String> {
        let mut names = Vec::new();
        let hand_over = mirror.hand_over(true, &mut |photos| {
            names.extend(photos.into_iter().map(|photo| photo.name));
            Ok(())
        });
        hand_over.unwrap();
        names
    }

    /// Notes like an earlier version left them.
    fn old(path: &Path, version: i32, rows: &str) {
        let db = Connection::open(path).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(&format!(
            "INSERT INTO state(owner, since, complete) VALUES ('me', 't1', 1);
             {rows} PRAGMA user_version={version};"
        ))
        .unwrap();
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
        // 6.8 mm, f/1.8 and 1/120 s, as the first version understood it.
        old(
            &path,
            1,
            r#"INSERT INTO item VALUES
                 ('a', '{"name":"a.jpg","aperture":6.8,"exposure":1.8,"focal_length":0.008333334}', 0),
                 ('b', '{"name":"b.jpg","aperture":null,"exposure":null,"focal_length":null}', 0);"#,
        );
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
        let row = r#"INSERT INTO item VALUES ('a', '{"name":"a.jpg","aperture":1.8}', 0);"#;
        old(&path, 2, row);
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
        assert_eq!(names(&mirror), ["a.jpg", "b.jpg"]);
        // Half a list isn't one.
        assert!(mirror.listing(true).is_err());
        drop(mirror);

        let mut mirror = Mirror::open(&path, "me").unwrap();
        let talk = [("- p2", answer(&["c"], &[], "", "", false))];
        // The first page said there's more.
        assert!(run(&mut mirror, &talk).unwrap());
        assert_eq!(keys(&mirror), ["a", "b", "c"]);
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
        let mut mirror = Mirror::open(&path, "someone").unwrap();
        assert!(!mirror.has_begun().unwrap());
        assert!(names(&mirror).is_empty() && mirror.listing(true).is_err());
    }

    /// A photo, or its copy in an album.
    fn entry(twin: &str, album: Option<&str>, copy: bool) -> Entry {
        Entry {
            twin: twin.into(),
            copy,
            album: album.map(str::to_owned),
            name: format!("{twin}.jpg"),
            place: (!copy).then(|| ("berlin".into(), "Berlin".into())),
            ..Entry::default()
        }
    }

    #[test]
    fn it_says_what_changed_in_albums_too() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("google.sqlite3");
        let rows = [
            ("a", entry("A", None, false)),
            ("b", entry("B", None, false)),
            ("a2", entry("A", Some("trip"), true)),
            ("b2", entry("B", Some("trip-too"), true)),
            ("e2", entry("E", Some("trip"), true)),
        ];
        let rows = rows.map(|(key, entry)| {
            let entry = serde_json::to_string(&entry).unwrap();
            format!("INSERT INTO item VALUES ('{key}', '{entry}', 0);")
        });
        // Notes from before they knew what has changed.
        let albums = "INSERT INTO album VALUES ('trip', 'trip-too', 'Trip', 0),
             ('empty', NULL, 'Empty', 0);";
        old(&path, 3, &[&*rows.concat(), albums].concat());
        let mut mirror = Mirror::open(&path, "me").unwrap();
        assert!(notes::begin(&mut mirror.0, None).unwrap());
        assert_eq!(names(&mirror), ["A.jpg", "B.jpg"]);
        let first = mirror.listing(true).unwrap();
        assert!(first.whole && first.gone.is_empty());
        let of = |listing: &Listing| {
            let albums = listing.albums.iter();
            let albums = albums.map(|(album, photos)| (album.id.clone(), photos.join(" ")));
            (albums.collect::<Vec<_>>(), listing.gone_albums.join(" "))
        };
        let trip = |photos: &str| vec![("trip".to_owned(), photos.to_owned())];
        assert_eq!(of(&first), (trip("a:A b:B"), "empty".into()));
        assert_eq!(first.albums[0].0.photos, 2);
        let places = mirror.places().unwrap();
        assert_eq!((&*places[0].name, places[0].photos), ("Berlin", 2));
        assert_eq!(mirror.in_place("berlin").unwrap(), ["a:A", "b:B"]);

        let mut since = first.mark;
        let mut next = |change: &dyn Fn(&Connection) -> Result<()>| {
            change(&mirror.0).unwrap();
            assert!(!notes::begin(&mut mirror.0, Some(&since)).unwrap());
            let mut photos = Vec::new();
            let hand_over = mirror.hand_over(false, &mut |items| {
                photos.extend(items.into_iter().map(|item| item.id));
                Ok(())
            });
            hand_over.unwrap();
            let listing = mirror.listing(false).unwrap();
            since = listing.mark.clone();
            (photos.join(" "), listing.gone.join(" "), of(&listing))
        };
        let none = || (Vec::new(), String::new());
        assert_eq!(next(&|_| Ok(())), ("".into(), "".into(), none()));
        let set =
            |key: &'static str, entry: Entry| move |db: &Connection| replace(db, key, Some(&entry));
        // A favorite is the same photo, and in the same albums.
        let favorite = Entry {
            favorite: true,
            ..entry("A", None, false)
        };
        assert_eq!(next(&set("a", favorite)), ("a:A".into(), "".into(), none()));
        // The album had it before it was there.
        assert_eq!(
            next(&set("e", entry("E", None, false))),
            ("e:E".into(), "".into(), (trip("a:A b:B e:E"), "".into()))
        );
        // It's another one now.
        assert_eq!(
            next(&set("b", entry("C", None, false))),
            ("b:C".into(), "b:B".into(), (trip("a:A e:E"), "".into()))
        );
        // Only the copy goes.
        assert_eq!(
            next(&|db| forget(db, "e2")),
            ("".into(), "".into(), (trip("a:A"), "".into()))
        );
        assert_eq!(
            next(&|db| forget(db, "a")),
            ("".into(), "a:A".into(), (Vec::new(), "trip".into()))
        );
        assert_eq!(
            next(&|db| forget(db, "trip")),
            ("".into(), "".into(), (Vec::new(), "trip".into()))
        );
    }
}
