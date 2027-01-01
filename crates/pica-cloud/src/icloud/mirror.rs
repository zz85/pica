//! Everything iCloud has told us about the library, kept on disk.
//!
//! iCloud tells what changed since a token, so after the first time there's little to
//! ask. That list has no order, so the first time begins with the newest photos, for
//! something to look at while the rest comes in.

use super::{
    api::{Api, Forgotten, OWN, Zone},
    records::{self, Asset, Master, Record},
};
use crate::{
    Album, Arrived, Item, Kind, Listing,
    notes::{self, Batches, CHANGES, Format, INSIDE, What, touch},
};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
};

const FORMAT: Format = Format {
    app: 0x5049_4331,
    schema: SCHEMA,
    changes: &[(1, &[CHANGES, INSIDE])],
};
/// A zone is read in full, which is a walk with a number. Whatever such a walk didn't
/// come by isn't there any more.
const SCHEMA: &str = "
CREATE TABLE state(singleton INTEGER PRIMARY KEY CHECK(singleton=1) DEFAULT 1,
 owner TEXT NOT NULL);
CREATE TABLE zone(name TEXT PRIMARY KEY, owner TEXT, token TEXT,
 walk INTEGER NOT NULL DEFAULT 1, whole INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
CREATE TABLE asset(id TEXT PRIMARY KEY, zone TEXT NOT NULL, master TEXT NOT NULL,
 taken INTEGER, about TEXT NOT NULL, walk INTEGER NOT NULL);
CREATE INDEX asset_master ON asset(master);
CREATE INDEX asset_taken ON asset(zone, taken);
CREATE TABLE master(id TEXT PRIMARY KEY, zone TEXT NOT NULL, about TEXT NOT NULL,
 walk INTEGER NOT NULL);
CREATE TABLE album(id TEXT PRIMARY KEY, zone TEXT NOT NULL, about TEXT NOT NULL,
 walk INTEGER NOT NULL);
PRAGMA application_id=1346978609;";
/// The first time, as many photos as these come before the rest.
const FIRST: usize = 2000;
const PHOTOS: &str =
    "SELECT asset.id, asset.about, master.about FROM asset JOIN master ON master.id=asset.master";

/// What something is called in all of iCloud. In the user's own library, that's its name.
pub fn id(zone: &str, name: &str) -> String {
    match zone {
        OWN => name.to_owned(),
        _ => format!("{zone}:{name}"),
    }
}

/// The library that something is in, and its name there.
pub fn split(id: &str) -> (&str, &str) {
    id.split_once(':').unwrap_or((OWN, id))
}

pub struct Mirror(Connection);

/// A photo, and what its master is called.
pub struct Pair {
    pub asset: String,
    pub master: String,
}

impl Mirror {
    pub fn open(path: &Path, owner: &str) -> Result<Self> {
        Ok(Self(notes::open(path, owner, &FORMAT)?))
    }

    /// Asks what changed, and hands over what's different from what there was `since`.
    pub fn update(
        &mut self,
        api: &Api,
        since: Option<&str>,
        arrived: &mut Arrived,
    ) -> Result<Listing> {
        let whole = notes::begin(&mut self.0, since)?;
        self.hand_over(whole, arrived)?;
        let (zones, is_sure) = api.zones()?;
        if is_sure {
            self.keep_only(&zones)?;
        }
        for zone in &zones {
            self.sync(api, zone, arrived)?;
        }
        self.listing(whole)
    }

    /// What's known already, from a list that broke off or was lost.
    fn hand_over(&self, whole: bool, arrived: &mut Arrived) -> Result<()> {
        let mut photos = Batches::new(arrived);
        if whole {
            let mut query = self.0.prepare(PHOTOS)?;
            let mut rows = query.query([])?;
            while let Some(row) = rows.next()? {
                photos.add(read_item(row)?)?;
            }
        } else {
            for id in notes::changed(&self.0, What::Photo, true)? {
                item(&self.0, &id)?.map_or(Ok(()), |item| photos.add(item))?;
            }
        }
        photos.finish()
    }

    fn listing(&mut self, whole: bool) -> Result<Listing> {
        let all = |db: &Connection| ids(db, "SELECT id FROM album", "");
        notes::listing(&mut self.0, whole, all, |db, id| {
            let name = notes::text(db, "SELECT about FROM album WHERE id=?1", id)?;
            let Some(name) = name else { return Ok(None) };
            let inside = "SELECT asset.id FROM inside JOIN asset ON asset.id=photo
                 JOIN master ON master.id=asset.master WHERE album=?1";
            let album = Album {
                kind: Kind::Album,
                id: id.to_owned(),
                name,
                photos: 0,
            };
            Ok(Some((album, ids(db, inside, id)?)))
        })
    }

    /// Forgets libraries that others don't share any more.
    fn keep_only(&mut self, zones: &[Zone]) -> Result<()> {
        for name in ids(&self.0, "SELECT name FROM zone", "")? {
            if zones.iter().any(|zone| zone.name == name) {
                continue;
            }
            let tx = self.0.transaction()?;
            forget(&tx, &name, i64::MAX)?;
            outside(&tx, &name)?;
            tx.execute("DELETE FROM zone WHERE name=?1", [name])?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Asks for changes in one library until there are none.
    fn sync(&mut self, api: &Api, zone: &Zone, arrived: &mut Arrived) -> Result<()> {
        self.0.execute(
            "INSERT INTO zone(name, owner) VALUES(?1, ?2)
             ON CONFLICT DO UPDATE SET owner=excluded.owner",
            params![zone.name, zone.owner],
        )?;
        let (mut token, whole): (Option<String>, bool) = self.0.query_row(
            "SELECT token, whole FROM zone WHERE name=?1",
            [&zone.name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if token.is_none() && !whole {
            self.begin(api, zone, arrived)?;
        }
        let mut restarted = false;
        loop {
            let page = match api.changes(zone, token.as_deref()) {
                Err(error) if error.is::<Forgotten>() && !restarted => {
                    restarted = true;
                    token = None;
                    self.restart(&zone.name)?;
                    continue;
                }
                page => page?,
            };
            let is_new = token.as_deref() != Some(&page.token);
            arrived(self.save(&zone.name, &page.records, Some(&page.token))?)?;
            token = Some(page.token);
            if !page.more {
                return self.finish(&zone.name);
            }
            ensure!(is_new, "iCloud repeats itself");
        }
    }

    /// Has the newest photos come first. They come once more with all others.
    fn begin(&mut self, api: &Api, zone: &Zone, arrived: &mut Arrived) -> Result<()> {
        let mut count = 0;
        while count < FIRST {
            let page = api.newest(zone, count)?;
            let photos = page.iter().filter(|r| r["recordType"] == records::ASSET);
            let photos = photos.count();
            if photos == 0 {
                break;
            }
            count += photos;
            arrived(self.save(&zone.name, &page, None)?)?;
        }
        Ok(())
    }

    /// Starts over. What's here stays until it's clear that it's gone.
    fn restart(&mut self, zone: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        tx.execute(
            "UPDATE zone SET token=NULL, whole=0, walk=walk+1 WHERE name=?1",
            [zone],
        )?;
        // These have no number, but nobody sees albums before the end.
        outside(&tx, zone)?;
        tx.commit()?;
        Ok(())
    }

    fn finish(&mut self, zone: &str) -> Result<()> {
        let tx = self.0.transaction()?;
        let query = "UPDATE zone SET whole=1 WHERE name=?1 AND whole=0 RETURNING walk";
        let walk = tx.query_row(query, [zone], |r| r.get(0)).optional()?;
        if let Some(walk) = walk {
            forget(&tx, zone, walk)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Takes in records, and where to go on after them. Without that, they still have
    /// to be confirmed. Returns the photos that are new or different.
    fn save(&mut self, zone: &str, records: &[Value], token: Option<&str>) -> Result<Vec<Item>> {
        let tx = self.0.transaction()?;
        let query = "SELECT walk FROM zone WHERE name=?1";
        let walk: i64 = tx.query_row(query, [zone], |r| r.get(0))?;
        let mut page = Taking {
            db: &tx,
            zone,
            walk: if token.is_some() { walk } else { walk - 1 },
            photos: BTreeSet::new(),
        };
        for record in records.iter().filter_map(records::read) {
            page.take(record)?;
        }
        let mut items = Vec::new();
        for id in page.photos {
            let item = item(&tx, &id)?;
            touch(&tx, What::Photo, &id, item.is_some())?;
            items.extend(item);
        }
        if token.is_some() {
            let query = "UPDATE zone SET token=?2 WHERE name=?1";
            tx.execute(query, params![zone, token])?;
        }
        tx.commit()?;
        Ok(items)
    }

    pub fn find(&self, id: &str) -> Result<Option<(Asset, Master)>> {
        let query = format!("{PHOTOS} WHERE asset.id=?1");
        let mut query = self.0.prepare_cached(&query)?;
        let found = query.query_row([id], |r| Ok((r.get(1)?, r.get(2)?)));
        let found: Option<(String, String)> = found.optional()?;
        let read = |(asset, master): (String, String)| -> Result<_> {
            Ok((
                serde_json::from_str(&asset)?,
                serde_json::from_str(&master)?,
            ))
        };
        found.map(read).transpose()
    }

    /// Who made the library with this name.
    pub fn zone(&self, name: &str) -> Result<Option<Zone>> {
        let query = "SELECT owner FROM zone WHERE name=?1";
        let owner = self.0.query_row(query, [name], |r| r.get(0)).optional()?;
        Ok(owner.map(|owner| Zone {
            name: name.to_owned(),
            owner,
        }))
    }

    /// A photo and those taken just before and after it, in the same library, by their
    /// names there.
    pub fn around(&self, id: &str, many: usize) -> Result<Vec<Pair>> {
        let (zone, _) = split(id);
        let pair = |r: &Row| {
            let (asset, master): (String, String) = (r.get(0)?, r.get(1)?);
            let name = |id: &str| split(id).1.to_owned();
            Ok(Pair {
                asset: name(&asset),
                master: name(&master),
            })
        };
        let mut found = HashMap::new();
        let queries = [
            "SELECT id, master FROM asset WHERE id=?1 AND zone=?2 LIMIT ?3",
            "SELECT id, master FROM asset WHERE zone=?2 AND
             taken < (SELECT taken FROM asset WHERE id=?1) ORDER BY taken DESC LIMIT ?3",
            "SELECT id, master FROM asset WHERE zone=?2 AND id<>?1 AND
             taken >= (SELECT taken FROM asset WHERE id=?1) ORDER BY taken LIMIT ?3",
        ];
        for query in queries {
            let mut query = self.0.prepare_cached(query)?;
            for near in query.query_map(params![id, zone, many as i64 / 2], pair)? {
                let near = near?;
                found.insert(near.asset.clone(), near);
            }
        }
        Ok(found.into_values().collect())
    }
}

/// Records on their way in.
struct Taking<'a> {
    db: &'a Connection,
    zone: &'a str,
    walk: i64,
    /// Those that may be different now.
    photos: BTreeSet<String>,
}

impl Taking<'_> {
    fn id(&self, name: &str) -> String {
        id(self.zone, name)
    }

    fn take(&mut self, record: Record) -> Result<()> {
        match record {
            Record::Master(name, master) => {
                let id = self.id(&name);
                if self.put("master", &id, &serde_json::to_string(&master)?)? {
                    let query = "SELECT id FROM asset WHERE master=?1";
                    for photo in ids(self.db, query, &id)? {
                        self.is_different(photo)?;
                    }
                }
            }
            Record::Asset(name, mut asset) => {
                let id = self.id(&name);
                asset.master = self.id(&asset.master);
                if self.put("asset", &id, &serde_json::to_string(&asset)?)? {
                    let query = "UPDATE asset SET master=?2, taken=?3 WHERE id=?1";
                    self.db.prepare_cached(query)?.execute(params![
                        id,
                        asset.master,
                        asset.taken
                    ])?;
                    self.is_different(id)?;
                }
            }
            Record::Album(name, title) => {
                let id = self.id(&name);
                if self.put("album", &id, &title)? {
                    touch(self.db, What::Album, &id, true)?;
                }
            }
            Record::Inside { photo, album } => {
                notes::put(self.db, &self.id(&album), &self.id(&photo), true)?;
            }
            Record::Outside { photo, album } => {
                notes::put(self.db, &self.id(&album), &self.id(&photo), false)?;
            }
            Record::Gone(name) => {
                let id = self.id(&name);
                if remove(self.db, "asset", &id)? {
                    self.is_different(id)?;
                } else if remove(self.db, "album", &id)? {
                    touch(self.db, What::Album, &id, true)?;
                } else if remove(self.db, "master", &id)? {
                    self.photos
                        .extend(ids(self.db, "SELECT id FROM asset WHERE master=?1", &id)?);
                }
            }
        }
        Ok(())
    }

    /// Returns whether it's new or not what it was.
    fn put(&self, table: &str, id: &str, about: &str) -> Result<bool> {
        let query = format!("SELECT about FROM {table} WHERE id=?1");
        if notes::text(self.db, &query, id)?.as_deref() == Some(about) {
            let query = format!("UPDATE {table} SET walk=max(walk, ?2) WHERE id=?1 AND walk<?2");
            self.db
                .prepare_cached(&query)?
                .execute(params![id, self.walk])?;
            return Ok(false);
        }
        let query = match table {
            "asset" => {
                "INSERT INTO asset(id, zone, about, walk, master) VALUES(?1, ?2, ?3, ?4, '')
                 ON CONFLICT DO UPDATE SET about=excluded.about, walk=excluded.walk"
            }
            "master" => {
                "INSERT INTO master(id, zone, about, walk) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT DO UPDATE SET about=excluded.about, walk=excluded.walk"
            }
            _ => {
                "INSERT INTO album(id, zone, about, walk) VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT DO UPDATE SET about=excluded.about, walk=excluded.walk"
            }
        };
        self.db
            .prepare_cached(query)?
            .execute(params![id, self.zone, about, self.walk])?;
        Ok(true)
    }

    /// Whoever keeps albums only knows of photos that are there. So if one appears, its
    /// albums have to be told again.
    fn is_different(&mut self, photo: String) -> Result<()> {
        for album in ids(self.db, "SELECT album FROM inside WHERE photo=?1", &photo)? {
            touch(self.db, What::Album, &album, true)?;
        }
        self.photos.insert(photo);
        Ok(())
    }
}

/// The IDs that a query finds for one text.
fn ids(db: &Connection, query: &str, key: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(query)?;
    let ids = match query.parameter_count() {
        0 => query.query_map([], |r| r.get(0))?.collect(),
        _ => query
            .query_map([key], |r| r.get(0))?
            .collect::<Result<_, _>>(),
    };
    Ok(ids?)
}

fn read_item(row: &Row) -> Result<Item> {
    let asset: Asset = serde_json::from_str(row.get_ref(1)?.as_str()?)?;
    let master: Master = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
    Ok(records::item(row.get_ref(0)?.as_str()?, &asset, &master))
}

fn item(db: &Connection, id: &str) -> Result<Option<Item>> {
    let query = format!("{PHOTOS} WHERE asset.id=?1");
    let mut query = db.prepare_cached(&query)?;
    let mut rows = query.query([id])?;
    rows.next()?.map(read_item).transpose()
}

fn remove(db: &Connection, table: &str, id: &str) -> Result<bool> {
    let query = format!("DELETE FROM {table} WHERE id=?1");
    Ok(db.prepare_cached(&query)?.execute([id])? > 0)
}

/// Whatever a walk didn't come by is gone.
fn forget(db: &Connection, zone: &str, walk: i64) -> Result<()> {
    for (table, what) in [
        ("asset", Some(What::Photo)),
        ("album", Some(What::Album)),
        ("master", None),
    ] {
        let query = format!("DELETE FROM {table} WHERE zone=?1 AND walk<?2 RETURNING id");
        let gone: Vec<String> = db
            .prepare(&query)?
            .query_map(params![zone, walk], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        for id in &gone {
            match what {
                Some(What::Photo) => touch(db, What::Photo, id, false)?,
                Some(What::Album) => touch(db, What::Album, id, true)?,
                None => {}
            }
        }
    }
    Ok(())
}

/// Forgets what's in the albums of a library.
fn outside(db: &Connection, zone: &str) -> Result<()> {
    let inside = match zone {
        OWN => "instr(album, ':') = 0".to_owned(),
        _ => "substr(album, 1, length(?1) + 1) = ?1 || ':'".to_owned(),
    };
    let albums = format!("SELECT DISTINCT album FROM inside WHERE {inside}");
    for album in ids(db, &albums, zone)? {
        touch(db, What::Album, &album, true)?;
    }
    let query = format!("DELETE FROM inside WHERE {inside}");
    match zone {
        OWN => db.execute(&query, [])?,
        _ => db.execute(&query, [zone])?,
    };
    Ok(())
}
