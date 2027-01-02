//! Links that show photos in a cloud library to anyone who has them.

use super::{Catalog, id, slot};
use anyhow::Result;
use pica_cloud::Link;
use rusqlite::{OptionalExtension, Row, params};
use std::collections::HashSet;

/// Added in version 15.
pub(super) const LINKS: &str = "
-- Links that show photos in a cloud library to anyone who has them.
CREATE TABLE link (
    id INTEGER PRIMARY KEY,
    volume INTEGER NOT NULL REFERENCES volume,
    node TEXT NOT NULL,          -- what the service calls it
    address TEXT NOT NULL,
    since INTEGER NOT NULL,      -- milliseconds since 1970, UTC
    works INTEGER NOT NULL,      -- until the user stops it
    UNIQUE (volume, node)
) STRICT;
-- What they show, by what the service calls it. That stays when a photo is gone here,
-- because the service may still show it.
CREATE TABLE link_file (
    link INTEGER NOT NULL REFERENCES link ON DELETE CASCADE,
    node TEXT NOT NULL,
    PRIMARY KEY (link, node)
) STRICT, WITHOUT ROWID;
CREATE INDEX link_file_node ON link_file (node);
";

/// The files that links show, with those links.
const SHOWN: &str = "link JOIN link_file ON link = link.id
    JOIN file ON file.volume = link.volume AND path = link_file.node";

/// A link that works for anyone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenLink {
    pub id: i64,
    pub volume: i64,
    pub link: Link,
    /// When the user made it, in milliseconds since 1970, UTC.
    pub since: i64,
    /// How many photos it shows.
    pub photos: u32,
}

const OPEN_LINK: &str = "link.id, link.volume, link.node, address, since,
    (SELECT COUNT(*) FROM link_file WHERE link = link.id)";

fn read(r: &Row) -> rusqlite::Result<OpenLink> {
    Ok(OpenLink {
        id: r.get(0)?,
        volume: r.get(1)?,
        link: Link {
            id: r.get(2)?,
            address: r.get(3)?,
        },
        since: r.get(4)?,
        photos: r.get(5)?,
    })
}

impl Catalog {
    /// Remembers a link, and what it shows.
    pub fn add_link(&self, volume: i64, link: &Link, nodes: &[String], since: i64) -> Result<i64> {
        let new = self
            .db
            .prepare_cached(
                "INSERT INTO link (volume, node, address, since, works) VALUES (?, ?, ?, ?, 1)
                 RETURNING id",
            )?
            .query_row(params![volume, link.id, link.address, since], |r| r.get(0))?;
        let mut shows = self
            .db
            .prepare_cached("INSERT OR IGNORE INTO link_file (link, node) VALUES (?, ?)")?;
        for node in nodes {
            shows.execute(params![new, node])?;
        }
        Ok(new)
    }

    /// Notes that a link works for anyone, or not any more.
    pub fn set_link(&self, link: i64, works: bool) -> Result<()> {
        self.db
            .prepare_cached("UPDATE link SET works = ? WHERE id = ?")?
            .execute(params![works, link])?;
        Ok(())
    }

    /// A link that was made here, whether it works or not, and what it shows if it does.
    pub fn link(&self, link: i64) -> Result<Option<(OpenLink, Vec<String>)>> {
        let found = self
            .db
            .prepare_cached(&format!("SELECT {OPEN_LINK} FROM link WHERE id = ?"))?
            .query_row([link], read)
            .optional()?;
        let Some(found) = found else {
            return Ok(None);
        };
        let mut nodes = self
            .db
            .prepare_cached("SELECT node FROM link_file WHERE link = ?")?;
        let nodes = nodes.query_map([link], |r| r.get(0))?;
        Ok(Some((found, nodes.collect::<Result<_, _>>()?)))
    }

    /// The photos that a link shows, as far as they're known here.
    pub fn photos_in_link(&self, link: i64) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT DISTINCT photo FROM {SHOWN} WHERE link.id = ?"
        ))?;
        let rows = query.query_map([link], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Links that show a photo to anyone, the newest first.
    pub fn links_with(&self, photo: u32) -> Result<Vec<OpenLink>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT DISTINCT {OPEN_LINK} FROM {SHOWN} WHERE photo = ? AND works
             ORDER BY since DESC, link.id DESC"
        ))?;
        let rows = query.query_map([id(photo)], read)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A link to a cloud library that works for anyone, and shows these photos and no
    /// others.
    pub fn link_to(&self, volume: i64, photos: &[u32]) -> Result<Option<OpenLink>> {
        let wanted: HashSet<u32> = photos.iter().copied().collect();
        let Some(first) = photos.first() else {
            return Ok(None);
        };
        for link in self.links_with(*first)? {
            // One of its photos may be gone here, but not there.
            if link.volume == volume
                && link.photos as usize == wanted.len()
                && self
                    .photos_in_link(link.id)?
                    .into_iter()
                    .collect::<HashSet<_>>()
                    == wanted
            {
                return Ok(Some(link));
            }
        }
        Ok(None)
    }

    /// The photos in a cloud library that some link shows to anyone. Without those that
    /// are hidden, or in the trash.
    pub fn shared_photos(&self, volume: i64) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(&format!(
            "SELECT DISTINCT photo FROM {SHOWN}
             WHERE link.volume = ? AND works AND flags & 10 = 0"
        ))?;
        let rows = query.query_map([volume], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What a cloud library calls a photo, if it has it and not only in its trash. Also
    /// the name that the user knows.
    pub fn node_in(&self, volume: i64, photo: u32) -> Result<Option<(String, String)>> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT path, name FROM file
                 WHERE volume = ? AND photo = ? AND name IS NOT NULL AND flags & 8 = 0
                 ORDER BY flags & 4, id",
            )?
            .query_row(params![volume, id(photo)], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?)
    }
}
