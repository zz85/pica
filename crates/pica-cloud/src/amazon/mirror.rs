//! Everything Amazon has told us about the library, kept on disk.

use super::{
    api::{self, Api},
    nodes,
};
use crate::{
    Arrived, Item, Listing,
    http::{backoff, http_status},
    notes::{self, Batches, CHANGES, Format, INSIDE, What, touch},
};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::MultiGzDecoder;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::Value;
use std::{
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

const MAX_LINE: u64 = 64 << 20;
const FORMAT: Format = Format {
    app: 0x50484d31,
    schema: SCHEMA,
    changes: &[(2, &[CHANGES, INSIDE, PARENTS])],
};
const SCHEMA: &str = "
CREATE TABLE state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),owner TEXT NOT NULL,
 checkpoint TEXT,generation INTEGER NOT NULL DEFAULT 0,rebuilding INTEGER NOT NULL DEFAULT 1,
 caught_up INTEGER NOT NULL DEFAULT 0);
CREATE TABLE nodes(id TEXT PRIMARY KEY,status TEXT NOT NULL,raw TEXT NOT NULL,generation INTEGER NOT NULL);
CREATE INDEX nodes_status ON nodes(status);
CREATE TABLE recent(sequence INTEGER PRIMARY KEY,cursor TEXT UNIQUE NOT NULL);
PRAGMA application_id=1346915633;
PRAGMA user_version=1;";
/// Albums and folders that photos are in, as [`nodes::parents`] has them.
const PARENTS: &str = "
INSERT OR IGNORE INTO inside
 SELECT value, nodes.id FROM nodes, json_each(raw, '$.parents')
  WHERE status IN ('AVAILABLE','TRASH') AND raw->>'$.kind'='FILE' AND json_each.type='text'
 UNION SELECT parent.value, nodes.id
  FROM nodes, json_each(raw, '$.parentMap') AS kind, json_each(kind.value) AS parent
  WHERE status IN ('AVAILABLE','TRASH') AND raw->>'$.kind'='FILE' AND kind.type='array'
   AND parent.type='text';";
/// The latest version of the library, also while a newer one comes in.
const CURRENT: &str = "status IN ('AVAILABLE','TRASH') AND
    (generation=(SELECT generation FROM state) OR (SELECT rebuilding=0 FROM state))";

pub struct Mirror {
    db: Connection,
    owner: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chunk {
    #[serde(default)]
    nodes: Vec<Value>,
    checkpoint: Option<String>,
    status_code: Option<u16>,
    #[serde(default)]
    end: bool,
    #[serde(default)]
    reset: bool,
}

/// The answer broke off, or made no sense. What came before that is saved.
#[derive(Debug)]
struct Broken(&'static str);

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Broken {}

impl Mirror {
    pub fn open(path: &Path, owner: &str) -> Result<Self> {
        api::check_id(owner)?;
        Ok(Self {
            db: notes::open(path, owner, &FORMAT)?,
            owner: owner.to_owned(),
        })
    }

    fn checkpoint(&self) -> Result<Option<String>> {
        let query = "SELECT checkpoint FROM state";
        Ok(self.db.query_row(query, [], |r| r.get(0))?)
    }

    /// Takes in one answer, gzipped or not. Returns whether it had anything new.
    /// Each chunk is saved as it comes in.
    fn read(&mut self, input: &mut dyn Read, arrived: &mut Arrived) -> Result<bool> {
        let mut input = BufReader::new(input);
        let gzipped = input.fill_buf()?.first() == Some(&0x1f);
        let reader: Box<dyn Read + '_> = match gzipped {
            true => Box::new(MultiGzDecoder::new(input)),
            false => Box::new(input),
        };
        let mut reader = BufReader::new(reader);
        let mut line = Vec::new();
        let (mut any, mut end) = (false, false);
        self.db.execute("UPDATE state SET caught_up=0", [])?;
        loop {
            line.clear();
            if (&mut reader)
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            ensure!(line.len() as u64 <= MAX_LINE, Broken("a line is too long"));
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            ensure!(!end, Broken("something came after the end"));
            let chunk: Chunk =
                serde_json::from_slice(&line).map_err(|_| Broken("a line makes no sense"))?;
            let fine = chunk.status_code == Some(200) || chunk.end && chunk.status_code.is_none();
            ensure!(fine, "Amazon Photos couldn't list what changed");
            let checkpoint = chunk.checkpoint.as_deref().filter(|c| !c.is_empty());
            ensure!(
                chunk.nodes.is_empty() || checkpoint.is_some(),
                Broken("a chunk has no checkpoint")
            );
            any |= !chunk.nodes.is_empty();
            end = chunk.end;
            arrived(self.save(chunk)?)?;
        }
        ensure!(end, Broken("the answer broke off"));
        Ok(any)
    }

    /// Returns the photos in it.
    fn save(&mut self, chunk: Chunk) -> Result<Vec<Item>> {
        let tx = self.db.transaction()?;
        let mut photos = Vec::new();
        if chunk.reset {
            tx.execute("DELETE FROM recent", [])?;
            tx.execute(
                "UPDATE state SET generation=generation+1,rebuilding=1,checkpoint=NULL",
                [],
            )?;
        }
        for mut node in chunk.nodes {
            let id = node["id"].as_str().context("a node has no ID")?.to_owned();
            api::check_id(&id)?;
            let status = node["status"].as_str().context("a node has no status")?;
            let status = status.to_owned();
            // Someone else's now, so an older version mustn't stay either.
            if node["ownerId"].as_str().is_some_and(|o| o != self.owner) {
                tx.prepare_cached("DELETE FROM nodes WHERE id=?1")?
                    .execute([&id])?;
                is_gone(&tx, &id)?;
                continue;
            }
            strip_transient(&mut node);
            let is_there = matches!(&*status, "AVAILABLE" | "TRASH");
            match nodes::photo(&node).filter(|_| is_there) {
                Some(photo) => {
                    photos.push(photo);
                    touch(&tx, What::Photo, &id, true)?;
                    notes::set_inside(&tx, &id, nodes::parents(&node))?;
                }
                None if is_there => {
                    touch(&tx, What::Photo, &id, false)?;
                    touch(&tx, What::Album, &id, true)?;
                    notes::set_inside(&tx, &id, [].into_iter())?;
                }
                None => is_gone(&tx, &id)?,
            }
            tx.prepare_cached(
                "INSERT INTO nodes(id,status,raw,generation)
                 VALUES (?1,?2,?3,(SELECT generation FROM state))
                 ON CONFLICT(id) DO UPDATE SET
                 status=excluded.status,raw=excluded.raw,generation=excluded.generation",
            )?
            .execute(params![id, status, node.to_string()])?;
        }
        if let Some(cursor) = chunk.checkpoint {
            tx.execute(
                "INSERT OR REPLACE INTO recent(cursor) VALUES(?1)",
                [&cursor],
            )?;
            tx.execute(
                "DELETE FROM recent WHERE sequence NOT IN
                 (SELECT sequence FROM recent ORDER BY sequence DESC LIMIT 4)",
                [],
            )?;
            tx.execute("UPDATE state SET checkpoint=?1", [cursor])?;
        }
        tx.commit()?;
        Ok(photos)
    }

    /// Nothing is new any more. What wasn't mentioned in a new version is gone.
    fn finish(&mut self) -> Result<()> {
        let tx = self.db.transaction()?;
        let gone = tx
            .prepare(
                "UPDATE nodes SET status='GONE' WHERE generation <
                 (SELECT generation FROM state WHERE rebuilding=1) RETURNING id",
            )?
            .query_map([], |r| r.get(0))?
            .collect::<Result<Vec<String>, _>>()?;
        gone.iter().try_for_each(|id| is_gone(&tx, id))?;
        tx.execute("UPDATE state SET caught_up=1,rebuilding=0", [])?;
        tx.commit()?;
        Ok(())
    }

    /// The service didn't like a checkpoint, so goes back to the one before.
    fn rewind(&mut self) -> Result<Option<String>> {
        let tx = self.db.transaction()?;
        let now = "DELETE FROM recent WHERE cursor=(SELECT checkpoint FROM state)";
        tx.execute(now, [])?;
        let before = "SELECT cursor FROM recent ORDER BY sequence DESC LIMIT 1";
        let before: Option<String> = tx.query_row(before, [], |r| r.get(0)).optional()?;
        if before.is_none() {
            // A listing from the start is all there is, even if it doesn't say so.
            tx.execute("UPDATE state SET generation=generation+1,rebuilding=1", [])?;
        }
        tx.execute("UPDATE state SET checkpoint=?1,caught_up=0", [&before])?;
        tx.commit()?;
        Ok(before)
    }

    /// Asks for changes until there are none, and hands over what's different from what
    /// there was `since`.
    pub fn update(
        &mut self,
        api: &Api,
        since: Option<&str>,
        arrived: &mut Arrived,
    ) -> Result<Listing> {
        let whole = notes::begin(&mut self.db, since)?;
        self.hand_over(whole, arrived)?;
        self.sync(api, arrived)?;
        self.listing(whole)
    }

    /// What's known already, from a list that broke off or was lost.
    fn hand_over(&self, whole: bool, arrived: &mut Arrived) -> Result<()> {
        let mut photos = Batches::new(arrived);
        if whole {
            let query = format!("SELECT raw FROM nodes WHERE {CURRENT}");
            let mut query = self.db.prepare(&query)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                let node = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
                nodes::photo(&node).map_or(Ok(()), |photo| photos.add(photo))?;
            }
        } else {
            for id in notes::changed(&self.db, What::Photo, true)? {
                let photo = self.find(&id)?.as_ref().and_then(nodes::photo);
                photo.map_or(Ok(()), |photo| photos.add(photo))?;
            }
        }
        photos.finish()
    }

    fn listing(&mut self, whole: bool) -> Result<Listing> {
        ensure!(self.is_whole()?, "the list isn't complete");
        let all = |db: &Connection| {
            let query = "SELECT id FROM nodes WHERE raw->>'$.kind' = 'VISUAL_COLLECTION'";
            let mut query = db.prepare(query)?;
            let ids = query.query_map([], |r| r.get(0))?;
            Ok(ids.collect::<Result<_, _>>()?)
        };
        notes::listing(&mut self.db, whole, all, |db, id| {
            let album = find(db, id)?.as_ref().and_then(nodes::album);
            // The rest are folders.
            let album = album.map(|album| Ok((album, notes::inside(db, id)?)));
            album.transpose()
        })
    }

    fn sync(&mut self, api: &Api, arrived: &mut Arrived) -> Result<()> {
        let (mut failures, mut rewinds, mut restarted) = (0, 0, false);
        loop {
            let before = self.checkpoint()?;
            match api.changes(before.as_deref(), |answer| self.read(answer, arrived)) {
                Ok(false) => return self.finish(),
                Ok(true) => {
                    ensure!(self.checkpoint()? != before, "Amazon Photos repeats itself");
                    failures = 0;
                }
                Err(error) => {
                    let io = error.downcast_ref::<io::Error>();
                    let status = io.and_then(http_status);
                    let broken = error.is::<Broken>()
                        || io.is_some_and(|e| {
                            use io::ErrorKind::{ConnectionAborted, InvalidData, UnexpectedEof};
                            matches!(e.kind(), ConnectionAborted | InvalidData | UnexpectedEof)
                        });
                    let passing = matches!(status, Some(408 | 429 | 500..=599)) || broken;
                    if self.checkpoint()? != before {
                        failures = 0;
                    }
                    if passing && failures < 4 {
                        if !api.stop.sleep(backoff(failures)) {
                            bail!("stopped");
                        }
                        failures += 1;
                    } else if (status == Some(400) || broken) && before.is_some() && !restarted {
                        if rewinds >= 3 {
                            self.db.execute("DELETE FROM recent", [])?;
                        }
                        restarted = self.rewind()?.is_none();
                        rewinds += 1;
                        failures = 0;
                    } else {
                        return Err(error);
                    }
                }
            }
        }
    }

    /// What the service says about something, going by the last list.
    pub fn find(&self, id: &str) -> Result<Option<Value>> {
        find(&self.db, id)
    }

    fn is_whole(&self) -> Result<bool> {
        let query = "SELECT caught_up FROM state";
        Ok(self.db.query_row(query, [], |r| r.get(0))?)
    }
}

fn find(db: &Connection, id: &str) -> Result<Option<Value>> {
    let query = format!("SELECT raw FROM nodes WHERE id=?1 AND {CURRENT}");
    let raw = notes::text(db, &query, id)?;
    Ok(raw.map(|raw| serde_json::from_str(&raw)).transpose()?)
}

/// Whatever it was.
fn is_gone(tx: &Connection, id: &str) -> Result<()> {
    touch(tx, What::Photo, id, false)?;
    touch(tx, What::Album, id, true)?;
    notes::set_inside(tx, id, [].into_iter())
}

/// Takes out links that would let anyone who reads them in.
fn strip_transient(v: &mut Value) {
    const SECRET: [&str; 10] = [
        "templink",
        "templinks",
        "signedurl",
        "presignedurl",
        "downloadurl",
        "authorization",
        "access_token",
        "refresh_token",
        "cookie",
        "cookies",
    ];
    match v {
        Value::Object(o) => {
            o.retain(|k, _| !SECRET.contains(&k.to_ascii_lowercase().as_str()));
            o.values_mut().for_each(strip_transient);
        }
        Value::Array(a) => a.iter_mut().for_each(strip_transient),
        Value::String(s) if s.starts_with("https://") && s.contains('?') => {
            s.truncate(s.find('?').unwrap_or(s.len()));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    use serde_json::json;
    use std::io::Write;

    fn feed(records: &[Value]) -> Vec<u8> {
        let lines: Vec<String> = records.iter().map(|r| format!("{r}\n")).collect();
        lines.concat().into_bytes()
    }

    fn file(id: &str) -> Value {
        json!({"id": id, "kind": "FILE", "status": "AVAILABLE", "ownerId": "me",
            "futureMetadata": {"unknownField": 7}, "tempLink": "https://invalid/secret"})
    }

    fn ids(mirror: &Mirror) -> Vec<String> {
        let all = ["a", "b", "c", "d"].into_iter();
        let there = all.filter(|id| {
            let node = mirror.find(id).unwrap();
            node.is_some_and(|node| {
                assert!(node["futureMetadata"]["unknownField"] == 7 && node["tempLink"].is_null());
                node["id"] == *id
            })
        });
        there.map(str::to_owned).collect()
    }

    fn photo(id: &str, album: Value) -> Value {
        let mut node = file(id);
        node["name"] = json!(format!("{id}.jpg"));
        node["contentProperties"] = json!({"contentType": "image/jpeg", "size": 7});
        node["parentMap"] = json!({"VISUAL_COLLECTION": album, "FOLDER": ["root"]});
        node["parents"] = json!(["root"]);
        node
    }

    #[test]
    fn an_answer_that_broke_off_goes_on_where_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mirror.db");
        let mut mirror = Mirror::open(&path, "me").unwrap();
        let end = || json!({"end": true});
        let mut body = feed(&[
            json!({"reset": true, "statusCode": 200, "checkpoint": "one",
            "nodes": [file("a"), file("b")]}),
        ]);
        body.extend_from_slice(b"{\"node");
        assert!(
            mirror
                .read(&mut &body[..], &mut |_| Ok(()))
                .unwrap_err()
                .is::<Broken>()
        );
        assert_eq!(mirror.checkpoint().unwrap().as_deref(), Some("one"));
        assert!(mirror.listing(true).is_err());
        drop(mirror);

        let mut mirror = Mirror::open(&path, "me").unwrap();
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        let more = json!({"statusCode": 200, "checkpoint": "two", "nodes": [file("b"), file("c")]});
        gz.write_all(&feed(&[more, end()])).unwrap();
        assert!(
            mirror
                .read(&mut &gz.finish().unwrap()[..], &mut |_| Ok(()))
                .unwrap()
        );
        assert!(
            !mirror
                .read(&mut &feed(&[end()])[..], &mut |_| Ok(()))
                .unwrap()
        );
        mirror.finish().unwrap();
        assert_eq!(ids(&mirror), ["a", "b", "c"]);

        // A new version of everything, where some are gone and one isn't ours.
        let mut other = file("c");
        other["ownerId"] = json!("other");
        let gone = json!({"id": "d", "status": "PURGED"});
        let all = json!({"reset": true, "statusCode": 200, "checkpoint": "three",
            "nodes": [file("b"), other, gone]});
        assert!(
            mirror
                .read(&mut &feed(&[all, end()])[..], &mut |_| Ok(()))
                .unwrap()
        );
        mirror.finish().unwrap();
        assert_eq!(ids(&mirror), ["b"]);
        let failed = json!({"statusCode": 503, "end": true});
        assert!(
            mirror
                .read(&mut &feed(&[failed])[..], &mut |_| Ok(()))
                .is_err()
        );
        assert_eq!(mirror.checkpoint().unwrap().as_deref(), Some("three"));

        // Another account starts from nothing.
        drop(mirror);
        let mirror = Mirror::open(&path, "someone").unwrap();
        assert_eq!(mirror.checkpoint().unwrap(), None);
        std::fs::write(&path, "not a database, but long enough to be looked at").unwrap();
        drop(mirror);
        assert!(Mirror::open(&path, "me").is_ok());
    }

    #[test]
    fn it_says_what_changed_in_albums_too() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("mirror.db");
        let album = |name| {
            json!({"id": "trip", "ownerId": "me", "kind": "VISUAL_COLLECTION",
                "status": "AVAILABLE", "name": name})
        };
        // Notes from before they knew what has changed.
        let old = Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.execute_batch("INSERT INTO state(owner, rebuilding, caught_up) VALUES ('me', 0, 1);")
            .unwrap();
        for node in [
            album("Trip"),
            photo("a", json!(["trip"])),
            photo("b", json!([])),
        ] {
            old.execute(
                "INSERT INTO nodes VALUES (?1, 'AVAILABLE', ?2, 0)",
                params![node["id"].as_str().unwrap(), node.to_string()],
            )
            .unwrap();
        }
        drop(old);

        let mut mirror = Mirror::open(&path, "me").unwrap();
        let mut since: Option<String> = None;
        let mut next = |nodes: Vec<Value>| {
            let chunk = Chunk {
                nodes,
                checkpoint: Some("one".into()),
                status_code: Some(200),
                end: false,
                reset: false,
            };
            mirror.save(chunk).unwrap();
            let whole = notes::begin(&mut mirror.db, since.as_deref()).unwrap();
            let mut photos = Vec::new();
            let hand_over = mirror.hand_over(whole, &mut |items| {
                photos.extend(items.into_iter().map(|item| item.id));
                Ok(())
            });
            hand_over.unwrap();
            photos.sort();
            let listing = mirror.listing(whole).unwrap();
            since = Some(listing.mark);
            let albums = listing.albums.into_iter();
            let albums =
                albums.map(|(album, photos)| format!("{}: {}", album.name, photos.join(" ")));
            let gone = listing.gone.contains(&"a".to_owned());
            (
                whole,
                photos.join(" "),
                gone,
                albums.collect::<Vec<_>>().join(", "),
            )
        };
        let is = |whole, photos: &str, gone, albums: &str| {
            (whole, photos.to_owned(), gone, albums.to_owned())
        };
        assert_eq!(next(Vec::new()), is(true, "a b", false, "Trip: a"));
        assert_eq!(next(Vec::new()), is(false, "", false, ""));
        // The folder that everything is in isn't an album.
        let more = vec![photo("b", json!(["trip"])), photo("c", json!([]))];
        assert_eq!(next(more), is(false, "b c", false, "Trip: a b"));
        assert_eq!(next(vec![album("Ada")]), is(false, "", false, "Ada: a b"));
        let purged = json!({"id": "a", "status": "PURGED"});
        assert_eq!(next(vec![purged]), is(false, "", true, "Ada: b"));
        // It's back, and nobody takes it for gone.
        let back = vec![photo("a", json!(["trip"]))];
        assert_eq!(next(back), is(false, "a", false, "Ada: a b"));
    }
}
