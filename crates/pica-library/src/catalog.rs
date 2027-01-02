//! The SQLite catalog: the only source of truth about photos.
//!
//! A photo is a picture, identified by its content. A file is a copy of it, on
//! a drive or in a cloud library. A source is a place photos come from. Sources
//! the user keeps make up the library; others are only being looked at, and
//! leave nothing behind when closed.
//!
//! The same photo in several places is one photo with several files if its bytes
//! are the same. If a service made it smaller, or something else changed it, the
//! two are photos of their own, joined as twins. See [`cloud`].

mod albums;
mod captions;
mod cloud;
mod collages;
mod faces;
mod links;
mod review;
mod scenes;
mod texts;

pub use cloud::{Album, Contents, Spot, Twin, Which, Why, fingerprint};
pub use faces::{Before, Face, Person};
pub use links::OpenLink;
pub use review::Paper;

use crate::{
    dates,
    marks::{Flag, Mark},
    media::Details,
    stats::{Bucket, Measure, Timings},
    thumbs::Place,
};
use anyhow::{Result, ensure};
use pica_cloud::Digest;
use pica_edit::{Edit, looks::Preset};
use pica_models::Caption;
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs::Metadata,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const VERSION: i64 = 16;
const SCHEMA: &str = "
CREATE TABLE volume (
    id INTEGER PRIMARY KEY,
    uuid TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL
) STRICT;

-- Folders, whole drives and cloud libraries. They may overlap.
CREATE TABLE source (
    id INTEGER PRIMARY KEY,
    volume INTEGER NOT NULL REFERENCES volume,
    path TEXT NOT NULL,          -- from the top of the drive
    kept INTEGER NOT NULL DEFAULT 0,
    UNIQUE (volume, path)
) STRICT;

CREATE TABLE setting (
    name TEXT PRIMARY KEY,
    value TEXT NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE photo (
    id INTEGER PRIMARY KEY,      -- one more than its place in the tile file
    content BLOB UNIQUE,         -- media::identity. Missing if only in the cloud
    md5 BLOB,                    -- of the whole file, once something has read it
    taken INTEGER NOT NULL,      -- milliseconds since 1970 in local time
    dated INTEGER NOT NULL,      -- dates::Origin
    zone INTEGER,                -- minutes ahead of UTC
    width INTEGER NOT NULL,
    height INTEGER NOT NULL,
    camera TEXT,
    lens TEXT,
    latitude REAL,
    longitude REAL,
    exposure REAL,
    aperture REAL,
    iso INTEGER,
    focal_length REAL,
    thumb INTEGER                -- thumbs::Place
) STRICT;
CREATE INDEX photo_without_thumb ON photo (taken) WHERE thumb IS NULL;
CREATE INDEX photo_md5 ON photo (md5) WHERE md5 IS NOT NULL;

CREATE TABLE file (
    id INTEGER PRIMARY KEY,
    photo INTEGER NOT NULL REFERENCES photo,
    volume INTEGER NOT NULL REFERENCES volume,
    path TEXT NOT NULL,          -- or its ID in the cloud
    name TEXT,                   -- in the cloud only
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,   -- nanoseconds since 1970
    kept INTEGER NOT NULL,       -- inside a kept source
    UNIQUE (volume, path)
) STRICT;
CREATE INDEX file_photo ON file (photo);
CREATE INDEX file_cloud_size ON file (size) WHERE name IS NOT NULL;

-- Files that can't be read, so they aren't tried again until they change.
CREATE TABLE problem (
    volume INTEGER NOT NULL REFERENCES volume,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    message TEXT NOT NULL,
    PRIMARY KEY (volume, path)
) STRICT, WITHOUT ROWID;
";
/// Added in version 2.
const EDITS: &str = "
-- What the user did to photos. The files themselves never change.
CREATE TABLE edit (
    photo INTEGER PRIMARY KEY REFERENCES photo,
    settings TEXT NOT NULL,      -- pica_edit::Edit
    thumb INTEGER,               -- thumbs::Place of the edited picture
    stale INTEGER NOT NULL       -- whether that picture is from before the last change
) STRICT;
-- Presets the user made.
CREATE TABLE look (
    name TEXT PRIMARY KEY,
    settings TEXT NOT NULL       -- pica_edit::Adjust
) STRICT;
";
/// Added in version 3.
const MARKS: &str = "
-- What the user thinks of photos.
CREATE TABLE mark (
    photo INTEGER PRIMARY KEY REFERENCES photo,
    stars INTEGER NOT NULL,      -- 0 to 5
    flag INTEGER NOT NULL        -- 1 is a pick, -1 a reject
) STRICT;
";

/// Added in version 4.
const SHAPES: &str = "
-- Width divided by height of the picture, if that's all we know of its size.
ALTER TABLE photo ADD COLUMN shape REAL;
-- How much two shots taken one after another look alike, in percent. Working that
-- out again takes a while, but nothing else would be lost.
CREATE TABLE likeness (
    photo INTEGER NOT NULL,
    other INTEGER NOT NULL,
    percent INTEGER NOT NULL,
    PRIMARY KEY (photo, other)
) STRICT, WITHOUT ROWID;
CREATE INDEX likeness_other ON likeness (other);
";

/// Added in version 5.
const ACCOUNTS: &str = "
-- Which of the service's sign-ins opens a cloud library. The first if it's nothing.
ALTER TABLE volume ADD COLUMN door TEXT;

-- Google gives the size from before a photo was turned upright. That's noticed when
-- its picture comes in, so these have to come in again.
UPDATE photo SET thumb = NULL WHERE content IS NULL AND id IN (
    SELECT photo FROM file JOIN volume ON volume.id = volume WHERE service = 'google'
);
";

/// Added in version 7.
const TIMINGS: &str = "
-- How long things took, for the statistics.
CREATE TABLE timing (
    day INTEGER NOT NULL,        -- since 1970, where the user was
    what TEXT NOT NULL,          -- stats::Measure
    service TEXT NOT NULL,       -- which one it came from, or nothing
    bucket INTEGER NOT NULL,     -- stats::start_of
    count INTEGER NOT NULL,
    micros INTEGER NOT NULL,     -- all of them together
    longest INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    PRIMARY KEY (day, what, service, bucket)
) STRICT, WITHOUT ROWID;
";

/// Added in version 9.
const SHOTS: &str = "
-- Google's focal length was taken for the aperture, that for the exposure time, and
-- that for the focal length. These are only from there.
CREATE TEMP TABLE google AS SELECT DISTINCT photo FROM file
    JOIN volume ON volume.id = volume WHERE service = 'google';
CREATE TEMP TABLE other AS SELECT DISTINCT photo FROM file
    JOIN volume ON volume.id = volume WHERE service IS NOT 'google';
UPDATE photo SET (focal_length, aperture, exposure) = (aperture, exposure, focal_length)
    WHERE content IS NULL AND id IN google AND id NOT IN other;
-- Of the others, only some are wrong. Nothing has such a short focal length.
UPDATE photo SET (focal_length, aperture, exposure) = (NULL, NULL, NULL)
    WHERE focal_length < 1 AND id IN google AND id IN other;
DROP TABLE google;
DROP TABLE other;
";

const CLOUDS: &str = "
-- The service of a cloud library, such as 'amazon'. Its uuid also has whose it is.
ALTER TABLE volume ADD COLUMN service TEXT;
UPDATE volume SET service = 'amazon' WHERE uuid = 'amazon';

-- What only a cloud library says about a file.
ALTER TABLE file ADD COLUMN flags INTEGER NOT NULL DEFAULT 0; -- cloud::FAVORITE and so on
ALTER TABLE file ADD COLUMN uploaded INTEGER;                 -- milliseconds since 1970, UTC

-- Checksums of whole files, of every kind that some service gives. They tell
-- which photo a file in the cloud is.
CREATE TABLE digest (
    kind INTEGER NOT NULL,       -- pica_cloud::Digest
    value BLOB NOT NULL,
    photo INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    PRIMARY KEY (kind, value)
) STRICT, WITHOUT ROWID;
CREATE INDEX digest_photo ON digest (photo);
INSERT OR IGNORE INTO digest
    SELECT 1, md5, id FROM photo WHERE md5 IS NOT NULL ORDER BY content IS NULL, id;
DROP INDEX photo_md5;
ALTER TABLE photo DROP COLUMN md5;

-- Albums in cloud libraries, and the people, places and things found there.
CREATE TABLE album (
    id INTEGER PRIMARY KEY,
    volume INTEGER NOT NULL REFERENCES volume,
    kind INTEGER NOT NULL,       -- pica_cloud::Kind
    node TEXT NOT NULL,          -- what the service calls it
    name TEXT NOT NULL,
    photos INTEGER NOT NULL,     -- as many as the service says
    asked INTEGER,               -- how many that was when it told which ones
    UNIQUE (volume, kind, node)
) STRICT;
CREATE TABLE album_file (
    album INTEGER NOT NULL REFERENCES album ON DELETE CASCADE,
    file INTEGER NOT NULL REFERENCES file ON DELETE CASCADE,
    PRIMARY KEY (album, file)
) STRICT, WITHOUT ROWID;
CREATE INDEX album_file_file ON album_file (file);

-- Pairs of photos that are the same shot, or aren't although it looks like it.
CREATE TABLE twin (
    photo INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    other INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    same INTEGER NOT NULL,
    why INTEGER NOT NULL,        -- cloud::Why
    PRIMARY KEY (photo, other),
    CHECK (photo < other)
) STRICT, WITHOUT ROWID;
CREATE INDEX twin_other ON twin (other);
";

/// Added in version 13.
const VIDEOS: &str = "
-- How long a video is. Zero if that's not known, and nothing for photos.
ALTER TABLE photo ADD COLUMN seconds REAL;
-- Moving parts of Live Photos. They belong to a photo in the same folder.
CREATE TABLE companion (
    volume INTEGER NOT NULL REFERENCES volume,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    photo TEXT NOT NULL,         -- the path of that photo
    PRIMARY KEY (volume, path)
) STRICT, WITHOUT ROWID;
";

/// Tells whether a file has changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub size: i64,
    /// The time of its last change. In the cloud, a checksum of all that's said
    /// about it.
    pub modified: i64,
}

impl Stamp {
    pub fn of(info: &Metadata) -> Self {
        Self {
            size: info.len() as i64,
            modified: crate::system::modified(info),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: i64,
    pub volume: i64,
    pub drive: String,
    /// The service, if it's a cloud library.
    pub service: Option<String>,
    /// Which of the service's sign-ins opens it.
    pub door: Option<String>,
    /// Whose it is, if there are several libraries of that service.
    pub owner: Option<String>,
    /// All that's known about that library comes from an export. Nobody is signed
    /// in to it.
    pub exported: bool,
    pub path: String,
    pub kept: bool,
}

impl Source {
    /// The folder's name, or the drive's when it's all of it.
    pub fn name(&self) -> &str {
        match self.path.rsplit('/').next() {
            Some("") | None => &self.drive,
            Some(last) => last,
        }
    }

    /// The drive or cloud library, called what no other is.
    pub fn title(&self) -> String {
        match &self.owner {
            Some(owner) => format!("{} ({owner})", self.drive),
            None => self.drive.clone(),
        }
    }

    /// Whether [`place`] tells which photos are in it. Those of a folder have to be looked
    /// up, and so do they if there are so many drives that some can't be told apart.
    pub fn is_told_apart(&self) -> bool {
        self.path.is_empty() && self.volume < 64
    }

    /// Whether a file or folder is in it.
    pub fn contains(&self, volume: i64, path: &str) -> bool {
        self.volume == volume && Path::new(path).starts_with(&self.path)
    }
}

/// A file about to be recorded.
pub struct Found {
    pub path: String,
    pub stamp: Stamp,
    pub content: [u8; 16],
    pub digests: Vec<Digest>,
    pub taken: i64,
    pub dated: dates::Origin,
    pub details: Details,
}

/// What became of a file, and of the photo it held before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub recorded: Recorded,
    /// A photo that lost this file to another one.
    pub left: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The first copy of a photo, or a photo that was changed in place.
    New(u32),
    /// Another copy of a photo we have.
    Copy(u32),
}

/// What the timeline needs to know about a photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub taken: i64,
    /// Whether a kept source has a copy, plugged in or not. One that's hidden
    /// there doesn't count.
    pub kept: bool,
    /// The same for any source.
    pub shown: bool,
    /// The drives and cloud libraries that have a copy, as [`place`] says.
    pub places: u64,
    /// Those of them where it isn't hidden.
    pub seen: u64,
    /// Width divided by height, without edits. Zero if that's not known.
    pub shape: f32,
    /// How many it has, or zero.
    pub pixels: u32,
    /// Latitude and longitude.
    pub place: Option<(f32, f32)>,
    /// The drive and the folder it's in.
    pub folder: Option<(i64, String)>,
    /// How long it is, if it's a video.
    pub seconds: Option<f32>,
    /// A camera said when it was taken.
    pub timed: bool,
    /// It says which one it's from.
    pub by_camera: bool,
}

impl Facts {
    fn read(r: &Row) -> rusqlite::Result<Self> {
        let [width, height]: [f32; 2] = [r.get(2)?, r.get(3)?];
        let place = r.get::<_, Option<f32>>(5)?.zip(r.get(6)?);
        Ok(Self {
            taken: r.get(1)?,
            kept: false,
            shown: false,
            places: 0,
            seen: 0,
            shape: match width > 0.0 && height > 0.0 {
                true => width / height,
                false => r.get::<_, Option<f32>>(4)?.unwrap_or(0.0),
            },
            pixels: (width * height) as u32,
            // Cameras without a signal say they're in the Gulf of Guinea.
            place: place.filter(|place| *place != (0.0, 0.0)),
            folder: None,
            seconds: r.get(7)?,
            timed: r.get::<_, i64>(8)? == dates::Origin::Camera as i64,
            by_camera: r.get(9)?,
        })
    }

    /// Takes note of a copy: whether it's kept, its drive, its path on there, and
    /// whether it's hidden.
    fn add_file(&mut self, r: &Row) -> rusqlite::Result<()> {
        // What's in a service's trash isn't really there any more.
        let Some(volume) = r.get(1)? else {
            return Ok(());
        };
        let path = r.get_ref(2)?.as_str_or_null()?;
        let shown = !r.get::<_, bool>(3)?;
        self.kept |= shown && r.get(0)?;
        self.shown |= shown;
        self.places |= place(volume);
        self.seen |= if shown { place(volume) } else { 0 };
        let folder = path.and_then(|path| Some(path.rsplit_once('/')?.0));
        if self.folder.is_none() {
            self.folder = folder.map(|folder| (volume, folder.to_owned()));
        }
        Ok(())
    }
}

/// The bit that stands for a drive or cloud library in [`Facts::places`]. Should
/// anyone ever have more than 64, the last ones share theirs.
pub fn place(volume: i64) -> u64 {
    1 << (volume - 1).clamp(0, 63)
}

/// A photo and where it is, for showing to the user.
#[derive(Clone, Debug)]
pub struct Description {
    pub taken: i64,
    pub dated: i64,
    pub details: Details,
    /// Never empty. The one to open comes first.
    pub copies: Vec<Copy>,
    /// Pica's own albums that it's in.
    pub albums: Vec<String>,
    /// Links that show it to anyone who has them, the newest first.
    pub links: Vec<OpenLink>,
    /// What a model has to say about it, if the user wanted to know.
    pub caption: Option<Caption>,
    /// The numbers of the [`THINGS`](pica_models::THINGS) in it.
    pub things: Vec<u8>,
    /// Who's in it, from left to right.
    pub faces: Vec<crate::faces::Portrait>,
    /// Other versions of the same shot.
    pub others: Vec<(u32, Description)>,
    /// Where it probably was, going by photos from around the same time, if neither it
    /// nor another version says so.
    pub guess: Option<(f64, f64)>,
}

impl Description {
    /// The latitude and longitude of where it was taken, if it or another version
    /// says so.
    pub fn position(&self) -> Option<(f64, f64)> {
        let own = |photo: &Self| photo.details.latitude.zip(photo.details.longitude);
        // Cameras without a signal say they're in the Gulf of Guinea.
        let own = |photo: &Self| own(photo).filter(|at| *at != (0.0, 0.0));
        own(self).or_else(|| self.others.iter().find_map(|(_, other)| own(other)))
    }
}

/// One of the places where a photo is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copy {
    pub volume: i64,
    pub drive: String,
    /// The service, if it's in the cloud.
    pub service: Option<String>,
    /// From the top of the drive, or its name in the cloud.
    pub path: String,
    /// The whole path, if its drive is plugged in.
    pub location: Option<PathBuf>,
    pub size: i64,
    pub uploaded: Option<i64>,
    pub favorite: bool,
    pub hidden: bool,
    /// In the service's trash.
    pub trashed: bool,
    /// The service made it smaller.
    pub reduced: bool,
    /// Albums it's in there.
    pub albums: Vec<String>,
}

pub struct Catalog {
    db: Connection,
}

/// Where a file row is inside the source row `s`.
const IN_SOURCE: &str = "s.volume = file.volume AND
    (s.path = '' OR (file.path >= s.path || '/' AND file.path < s.path || '0'))";

/// Whether volume `?2` and path `?3` are in a kept source.
const KEPT: &str = "EXISTS (SELECT 1 FROM source s WHERE s.kept AND s.volume = ?2 AND
    (s.path = '' OR (?3 >= s.path || '/' AND ?3 < s.path || '0')))";

/// What [`Facts::add_file`] reads. 2 is `cloud::HIDDEN`, and 8 `cloud::TRASHED`.
const ABOUT_FILE: &str = "kept, IIF(flags & 8, NULL, volume), IIF(name IS NULL, path, NULL),
    flags & 10 <> 0";

/// Paths inside a folder sort between these two.
fn inside(folder: &str) -> (String, String) {
    if folder.is_empty() {
        (String::new(), char::MAX.to_string())
    } else {
        // "0" is the character after "/".
        (format!("{folder}/"), format!("{folder}0"))
    }
}

pub fn slot(id: i64) -> u32 {
    (id - 1) as u32
}

fn id(photo: u32) -> i64 {
    photo as i64 + 1
}

impl Catalog {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // A power cut can lose the last moments, never damage the file.
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.set_prepared_statement_cache_capacity(64);
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        ensure!(
            version <= VERSION,
            "this library was made by a newer version of Pica"
        );
        let changes = [
            SCHEMA,
            EDITS,
            MARKS,
            SHAPES,
            CLOUDS,
            ACCOUNTS,
            TIMINGS,
            review::REVIEW,
            SHOTS,
            captions::CAPTIONS,
            faces::FACES,
            collages::COLLAGES,
            VIDEOS,
            cloud::LISTS,
            links::LINKS,
            scenes::SCENES,
        ];
        for (before, change) in changes.iter().enumerate() {
            let after = before + 1;
            if version < after as i64 {
                db.execute_batch(&format!(
                    "BEGIN; {change} PRAGMA user_version = {after}; COMMIT;"
                ))?;
            }
        }
        Ok(Self { db })
    }

    /// Runs changes together: all of them are saved, or none.
    pub fn transaction<T>(&mut self, change: impl FnOnce(&Self) -> Result<T>) -> Result<T> {
        self.db.execute_batch("BEGIN IMMEDIATE")?;
        let result = change(self).and_then(|value| {
            self.db.execute_batch("COMMIT")?;
            Ok(value)
        });
        if result.is_err() && !self.db.is_autocommit() {
            self.db.execute_batch("ROLLBACK")?;
        }
        result
    }

    pub fn volume(&self, uuid: &str, name: &str) -> Result<i64> {
        Ok(self
            .db
            .prepare_cached(
                "INSERT INTO volume (uuid, name) VALUES (?, ?)
                 ON CONFLICT (uuid) DO UPDATE SET name = excluded.name RETURNING id",
            )?
            .query_row(params![uuid, name], |r| r.get(0))?)
    }

    pub fn volumes(&self) -> Result<HashMap<String, i64>> {
        let mut query = self.db.prepare_cached("SELECT uuid, id FROM volume")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn sources(&self) -> Result<Vec<Source>> {
        let mut query = self.db.prepare_cached(
            "SELECT source.id, volume, name, path, kept, service, uuid = service || ':',
                 COALESCE(door, service), substr(uuid, length(service) + 2)
             FROM source JOIN volume ON volume.id = volume ORDER BY source.id",
        )?;
        let rows = query.query_map([], |r| {
            Ok(Source {
                id: r.get(0)?,
                volume: r.get(1)?,
                drive: r.get(2)?,
                path: r.get(3)?,
                kept: r.get(4)?,
                service: r.get(5)?,
                exported: r.get::<_, Option<bool>>(6)?.unwrap_or(false),
                door: r.get(7)?,
                owner: r.get(8)?,
            })
        })?;
        let mut sources = rows.collect::<Result<Vec<Source>, _>>()?;
        let live = sources.iter().filter(|source| !source.exported);
        let services: Vec<_> = live.filter_map(|source| source.service.clone()).collect();
        for source in &mut sources {
            let same = services
                .iter()
                .filter(|s| Some(*s) == source.service.as_ref());
            if same.count() < 2 || source.owner.as_deref() == Some("") {
                source.owner = None;
            }
        }
        Ok(sources)
    }

    /// Notes which of the service's sign-ins opens a cloud library.
    pub fn set_door(&self, volume: i64, door: &str) -> Result<()> {
        self.db.execute(
            "UPDATE volume SET door = ? WHERE id = ?",
            params![door, volume],
        )?;
        Ok(())
    }

    pub fn add_source(&self, volume: i64, path: &str) -> Result<i64> {
        Ok(self.db.query_row(
            "INSERT INTO source (volume, path) VALUES (?, ?)
             ON CONFLICT (volume, path) DO UPDATE SET path = path RETURNING id",
            params![volume, path],
            |r| r.get(0),
        )?)
    }

    /// Makes a source part of the library.
    pub fn keep_source(&self, source: &Source) -> Result<()> {
        let (first, last) = inside(&source.path);
        self.db
            .execute("UPDATE source SET kept = 1 WHERE id = ?", [source.id])?;
        self.db.execute(
            "UPDATE file SET kept = 1 WHERE volume = ? AND path >= ? AND path < ?",
            params![source.volume, first, last],
        )?;
        Ok(())
    }

    /// Forgets a source, and its files that are in no other. Returns the photos
    /// that may have lost a copy.
    pub fn close_source(&self, source: &Source) -> Result<Vec<u32>> {
        let (first, last) = inside(&source.path);
        let range = params![source.volume, first, last];
        let photos = self.photos_in(source)?;
        self.db
            .execute("DELETE FROM source WHERE id = ?", [source.id])?;
        self.db.execute(
            &format!(
                "DELETE FROM file WHERE volume = ? AND path >= ? AND path < ?
                 AND NOT EXISTS (SELECT 1 FROM source s WHERE {IN_SOURCE})"
            ),
            range,
        )?;
        self.db.execute(
            &format!(
                "UPDATE file SET kept = EXISTS (SELECT 1 FROM source s WHERE s.kept AND {IN_SOURCE})
                 WHERE volume = ? AND path >= ? AND path < ?"
            ),
            range,
        )?;
        for table in ["problem", "companion"] {
            let query = format!("DELETE FROM {table} WHERE volume = ? AND path >= ? AND path < ?");
            self.db.execute(&query, range)?;
        }
        Ok(photos)
    }

    /// Drops a photo nobody has a copy of. Returns its thumbnails, if it's gone.
    /// One that was edited or marked, or put in an album or on a collage, stays, so that
    /// isn't lost when it's back.
    pub fn drop_photo(&self, photo: u32) -> Result<Option<Vec<Place>>> {
        let (original, edited) = self.thumbs(photo)?;
        // An edit that was taken back only waits for its thumbnail to be redone.
        self.db
            .prepare_cached(
                "DELETE FROM edit WHERE photo = ?1 AND settings = ?2
                 AND NOT EXISTS (SELECT 1 FROM file WHERE photo = ?1)
                 AND NOT EXISTS (SELECT 1 FROM mark WHERE photo = ?1)",
            )?
            .execute(params![id(photo), Edit::default().to_json()])?;
        let dropped = self
            .db
            .prepare_cached(
                "DELETE FROM photo WHERE id = ?1
                 AND NOT EXISTS (SELECT 1 FROM file WHERE photo = ?1)
                 AND NOT EXISTS (SELECT 1 FROM edit WHERE photo = ?1)
                 AND NOT EXISTS (SELECT 1 FROM mark WHERE photo = ?1)
                 AND NOT EXISTS (SELECT 1 FROM album_photo WHERE photo = ?1)
                 AND NOT EXISTS (SELECT 1 FROM collage_photo WHERE photo = ?1)",
            )?
            .execute([id(photo)])?;
        if dropped > 0 {
            // Another photo may get its number.
            self.forget_likeness(id(photo))?;
        }
        let thumbs = original.into_iter().chain(edited);
        Ok((dropped > 0).then(|| thumbs.collect()))
    }

    pub fn setting(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .db
            .prepare_cached("SELECT value FROM setting WHERE name = ?")?
            .query_row([name], |r| r.get(0))
            .optional()?)
    }

    pub fn settings(&self) -> Result<HashMap<String, String>> {
        let mut query = self.db.prepare("SELECT name, value FROM setting")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_setting(&self, name: &str, value: &str) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO setting VALUES (?, ?)")?
            .execute([name, value])?;
        Ok(())
    }

    /// Adds to what was timed on a day.
    pub fn add_timings(&self, day: i32, new: &Timings) -> Result<()> {
        let mut add = self.db.prepare_cached(
            "INSERT INTO timing VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT DO UPDATE SET
                 count = count + excluded.count,
                 micros = micros + excluded.micros,
                 longest = MAX(longest, excluded.longest),
                 bytes = bytes + excluded.bytes",
        )?;
        for ((measure, service), timing) in &new.0 {
            for (at, b) in &timing.buckets {
                let [count, micros, longest, bytes] =
                    [b.count, b.micros, b.longest, b.bytes].map(|n| n as i64);
                let name = measure.name();
                add.execute(params![
                    day, name, service, at, count, micros, longest, bytes
                ])?;
            }
        }
        Ok(())
    }

    /// Everything timed on a day or after it.
    pub fn timings(&self, first: i32) -> Result<Timings> {
        let mut query = self.db.prepare_cached(
            "SELECT what, service, bucket, SUM(count), SUM(micros), MAX(longest), SUM(bytes)
             FROM timing WHERE day >= ? GROUP BY what, service, bucket",
        )?;
        let mut rows = query.query([first])?;
        let mut all = Timings::default();
        while let Some(r) = rows.next()? {
            // Another version may have timed something that this one doesn't know.
            let Some(measure) = Measure::named(r.get_ref(0)?.as_str()?) else {
                continue;
            };
            let [count, micros, longest, bytes]: [i64; 4] =
                [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?];
            let bucket = Bucket {
                count: count as u64,
                micros: micros as u64,
                longest: longest as u64,
                bytes: bytes as u64,
            };
            let what = (measure, Cow::Owned(r.get(1)?));
            all.0.entry(what).or_default().add(r.get(2)?, bucket);
        }
        Ok(all)
    }

    /// Photos with a copy in a source.
    pub fn photos_in(&self, source: &Source) -> Result<Vec<u32>> {
        let (first, last) = inside(&source.path);
        let mut query = self.db.prepare_cached(
            "SELECT DISTINCT photo FROM file WHERE volume = ? AND path >= ? AND path < ?",
        )?;
        let rows = query.query_map(params![source.volume, first, last], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many photos a source has, and how many of those the library lacks.
    pub fn count(&self, source: &Source) -> Result<(u32, u32)> {
        let (first, last) = inside(&source.path);
        Ok(self
            .db
            .prepare_cached(
                "SELECT COUNT(*), COALESCE(SUM(NOT EXISTS (
                     SELECT 1 FROM file WHERE photo = own AND kept)), 0)
                 FROM (SELECT DISTINCT photo AS own FROM file
                       WHERE volume = ? AND path >= ? AND path < ? AND flags & 10 = 0)",
            )?
            .query_row(params![source.volume, first, last], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?)
    }

    /// Every file already dealt with in a source, readable or not.
    pub fn known(&self, source: &Source) -> Result<HashMap<String, Stamp>> {
        let (first, last) = inside(&source.path);
        let mut query = self.db.prepare_cached(
            "SELECT path, size, modified FROM file WHERE volume = ?1 AND path >= ?2 AND path < ?3
             UNION ALL
             SELECT path, size, modified FROM problem
             WHERE volume = ?1 AND path >= ?2 AND path < ?3
             UNION ALL
             SELECT path, size, modified FROM companion
             WHERE volume = ?1 AND path >= ?2 AND path < ?3",
        )?;
        let rows = query.query_map(params![source.volume, first, last], |r| {
            let stamp = Stamp {
                size: r.get(1)?,
                modified: r.get(2)?,
            };
            Ok((r.get(0)?, stamp))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The moving parts of Live Photos in a source, and the photo that each belongs to.
    pub fn companions(&self, source: &Source) -> Result<HashMap<String, String>> {
        let (first, last) = inside(&source.path);
        let mut query = self.db.prepare_cached(
            "SELECT path, photo FROM companion WHERE volume = ? AND path >= ? AND path < ?",
        )?;
        let rows = query.query_map(params![source.volume, first, last], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The moving parts of the Live Photo with this path.
    pub fn companions_of(&self, volume: i64, photo: &str) -> Result<Vec<(String, Stamp)>> {
        let stem = photo.rsplit_once('.').map_or(photo, |(stem, _)| stem);
        // They have the same name. What comes after a dot is a slash.
        let mut query = self.db.prepare_cached(
            "SELECT path, size, modified FROM companion
             WHERE volume = ?1 AND path >= ?2 || '.' AND path < ?2 || '/' AND photo = ?3",
        )?;
        let rows = query.query_map(params![volume, stem, photo], |r| {
            let stamp = Stamp {
                size: r.get(1)?,
                modified: r.get(2)?,
            };
            Ok((r.get(0)?, stamp))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records that a file is the moving part of a photo. Returns the photo that it was
    /// taken for, if it was there first.
    pub fn record_companion(
        &self,
        volume: i64,
        path: &str,
        stamp: Stamp,
        photo: &str,
    ) -> Result<Option<u32>> {
        let before = self.forget(volume, path)?;
        self.db
            .prepare_cached("INSERT INTO companion VALUES (?, ?, ?, ?, ?)")?
            .execute(params![volume, path, stamp.size, stamp.modified, photo])?;
        Ok(before)
    }

    /// Forgets what's known about a file that isn't a photo of its own.
    fn forget_other(&self, volume: i64, path: &str) -> Result<()> {
        for query in [
            "DELETE FROM problem WHERE volume = ? AND path = ?",
            "DELETE FROM companion WHERE volume = ? AND path = ?",
        ] {
            let mut query = self.db.prepare_cached(query)?;
            query.execute(params![volume, path])?;
        }
        Ok(())
    }

    /// The photo with this content, if we have it.
    pub fn find(&self, content: &[u8; 16]) -> Result<Option<u32>> {
        Ok(self
            .db
            .prepare_cached("SELECT id FROM photo WHERE content = ?")?
            .query_row([content.as_slice()], |r| Ok(slot(r.get(0)?)))
            .optional()?)
    }

    /// Records a file and the photo in it.
    pub fn record(&self, volume: i64, found: &Found) -> Result<Outcome> {
        self.forget_other(volume, &found.path)?;
        let before: Option<i64> = self
            .db
            .prepare_cached("SELECT photo FROM file WHERE volume = ? AND path = ?")?
            .query_row(params![volume, found.path], |r| r.get(0))
            .optional()?;
        let same = self.find(&found.content)?;
        let mut cloud = None;
        for digest in found.digests.iter().filter(|_| same.is_none()) {
            cloud = cloud.or(self.find_digest(digest)?);
        }
        let recorded = match (same, before) {
            (Some(photo), _) => Recorded::Copy(photo),
            // The original of a photo we only knew from the cloud. Now we can
            // read all of it.
            (None, _) if cloud.is_some() => {
                self.write_photo(cloud.map(id), found)?;
                Recorded::New(cloud.unwrap_or_default())
            }
            // Changed in place, by another editor perhaps. Still the same photo,
            // unless an unchanged copy exists elsewhere.
            (None, Some(photo)) if self.copies(slot(photo))? == 1 => {
                self.write_photo(Some(photo), found)?;
                Recorded::New(slot(photo))
            }
            (None, _) => Recorded::New(slot(self.write_photo(None, found)?)),
        };
        let (Recorded::New(photo) | Recorded::Copy(photo)) = recorded;
        self.db
            .prepare_cached(&format!(
                "INSERT INTO file (photo, volume, path, size, modified, kept)
                 VALUES (?1, ?2, ?3, ?4, ?5, {KEPT})
                 ON CONFLICT (volume, path) DO UPDATE SET
                 photo = excluded.photo, size = excluded.size, modified = excluded.modified"
            ))?
            .execute(params![
                id(photo),
                volume,
                found.path,
                found.stamp.size,
                found.stamp.modified
            ])?;
        self.use_better_date(photo, found.taken, found.dated)?;
        Ok(Outcome {
            recorded,
            left: before.map(slot).filter(|&b| b != photo),
        })
    }

    /// Takes a date from another copy if it's more reliable than what we have.
    /// Uses this date if it comes from somewhere better than the one we have.
    pub fn use_better_date(&self, photo: u32, taken: i64, dated: dates::Origin) -> Result<()> {
        self.db
            .prepare_cached("UPDATE photo SET taken = ?1, dated = ?2 WHERE id = ?3 AND dated > ?2")?
            .execute(params![taken, dated as i64, id(photo)])?;
        Ok(())
    }

    fn write_photo(&self, replace: Option<i64>, found: &Found) -> Result<i64> {
        let d = &found.details;
        if let Some(photo) = replace {
            self.db
                .prepare_cached("UPDATE edit SET stale = 1 WHERE photo = ?")?
                .execute([photo])?;
            self.forget_likeness(photo)?;
            self.forget_glance(photo)?;
            self.forget_caption(photo)?;
            self.forget_what_it_was(photo)?;
        }
        let photo = self
            .db
            .prepare_cached(
                "INSERT INTO photo (id, content, taken, dated, zone, width, height, camera, lens,
                     latitude, longitude, exposure, aperture, iso, focal_length, seconds)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                 ON CONFLICT (id) DO UPDATE SET
                     content = excluded.content,
                     taken = IIF(dated < excluded.dated, taken, excluded.taken),
                     dated = MIN(dated, excluded.dated),
                     zone = excluded.zone, width = excluded.width, height = excluded.height,
                     camera = excluded.camera, lens = excluded.lens,
                     -- Someone may have told a service where it was taken.
                     latitude = IIF(content IS NULL, COALESCE(excluded.latitude, latitude),
                         excluded.latitude),
                     longitude = IIF(content IS NULL, COALESCE(excluded.longitude, longitude),
                         excluded.longitude),
                     exposure = excluded.exposure, aperture = excluded.aperture,
                     iso = excluded.iso, focal_length = excluded.focal_length,
                     seconds = excluded.seconds, thumb = NULL, shape = NULL
                 RETURNING id",
            )?
            .query_row(
                params![
                    replace,
                    found.content.as_slice(),
                    found.taken,
                    found.dated as i64,
                    d.zone,
                    d.width,
                    d.height,
                    d.camera,
                    d.lens,
                    d.latitude,
                    d.longitude,
                    d.exposure,
                    d.aperture,
                    d.iso,
                    d.focal_length,
                    d.seconds,
                ],
                |r| r.get(0),
            )?;
        for digest in &found.digests {
            self.add_digest(slot(photo), digest)?;
        }
        Ok(photo)
    }

    pub fn record_problem(
        &self,
        volume: i64,
        path: &str,
        stamp: Stamp,
        message: &str,
    ) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO problem VALUES (?, ?, ?, ?, ?)")?
            .execute(params![volume, path, stamp.size, stamp.modified, message])?;
        Ok(())
    }

    pub fn problems(&self) -> Result<Vec<(String, String)>> {
        let mut query = self
            .db
            .prepare_cached("SELECT path, message FROM problem ORDER BY path")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Forgets a file that is gone. Returns the photo it was a copy of.
    pub fn forget(&self, volume: i64, path: &str) -> Result<Option<u32>> {
        self.forget_other(volume, path)?;
        self.forget_photo(volume, path)
    }

    /// Forgets which photo a file holds, because it can't be read any more.
    pub fn forget_photo(&self, volume: i64, path: &str) -> Result<Option<u32>> {
        Ok(self
            .db
            .prepare_cached("DELETE FROM file WHERE volume = ? AND path = ? RETURNING photo")?
            .query_row(params![volume, path], |r| Ok(slot(r.get(0)?)))
            .optional()?)
    }

    pub fn copies(&self, photo: u32) -> Result<u32> {
        Ok(self
            .db
            .prepare_cached("SELECT COUNT(*) FROM file WHERE photo = ?")?
            .query_row([id(photo)], |r| r.get(0))?)
    }

    pub fn set_thumb(&self, photo: u32, place: Place) -> Result<()> {
        self.db
            .prepare_cached("UPDATE photo SET thumb = ? WHERE id = ?")?
            .execute(params![place.number(), id(photo)])?;
        Ok(())
    }

    pub fn edits(&self) -> Result<HashMap<u32, Edit>> {
        let mut query = self.db.prepare("SELECT photo, settings FROM edit")?;
        let rows = query.query_map([], |r| Ok((slot(r.get(0)?), r.get::<_, String>(1)?)))?;
        let mut edits = HashMap::new();
        for row in rows {
            let (photo, settings) = row?;
            let edit = Edit::from_json(&settings)?;
            if !edit.is_default() {
                edits.insert(photo, edit);
            }
        }
        Ok(edits)
    }

    /// Saves an edit, unless the photo is gone. Undoing everything leaves an empty
    /// one until the photo has its original picture back.
    pub fn set_edit(&self, photo: u32, edit: &Edit) -> Result<()> {
        self.db
            .prepare_cached(
                "INSERT INTO edit (photo, settings, stale)
                 SELECT id, ?2, 1 FROM photo WHERE id = ?1
                 ON CONFLICT (photo) DO UPDATE SET settings = excluded.settings, stale = 1",
            )?
            .execute(params![id(photo), edit.to_json()])?;
        Ok(())
    }

    pub fn marks(&self) -> Result<Vec<(u32, Mark)>> {
        let mut query = self.db.prepare("SELECT photo, stars, flag FROM mark")?;
        let rows = query.query_map([], |r| {
            let flag = match r.get(2)? {
                1 => Flag::Pick,
                -1 => Flag::Reject,
                _ => Flag::Undecided,
            };
            let mark = Mark::default().with_stars(r.get(1)?).with_flag(flag);
            Ok((slot(r.get(0)?), mark))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_mark(&self, photo: u32, mark: Mark) -> Result<()> {
        let flag = match mark.flag() {
            Flag::Undecided => 0,
            Flag::Pick => 1,
            Flag::Reject => -1,
        };
        if mark.said() == Mark::default() {
            self.db
                .prepare_cached("DELETE FROM mark WHERE photo = ?")?
                .execute([id(photo)])?;
        } else {
            self.db
                .prepare_cached(
                    "INSERT OR REPLACE INTO mark (photo, stars, flag)
                     SELECT id, ?2, ?3 FROM photo WHERE id = ?1",
                )?
                .execute(params![id(photo), mark.stars(), flag])?;
        }
        Ok(())
    }

    pub fn looks(&self) -> Result<Vec<Preset>> {
        let mut query = self
            .db
            .prepare("SELECT name, settings FROM look ORDER BY name COLLATE NOCASE")?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (name, settings) = row?;
            let adjust = Arc::new(serde_json::from_str(&settings)?);
            Ok(Preset { name, adjust })
        })
        .collect()
    }

    /// Saves a preset, in place of one with the same name.
    pub fn set_look(&self, look: &Preset) -> Result<()> {
        let settings = serde_json::to_string(&*look.adjust)?;
        self.db.execute(
            "INSERT OR REPLACE INTO look (name, settings) VALUES (?, ?)",
            params![look.name, settings],
        )?;
        Ok(())
    }

    pub fn delete_look(&self, name: &str) -> Result<()> {
        self.db.execute("DELETE FROM look WHERE name = ?", [name])?;
        Ok(())
    }

    /// Photos whose picture is from before their last edit.
    pub fn stale(&self) -> Result<Vec<u32>> {
        let mut query = self.db.prepare("SELECT photo FROM edit WHERE stale")?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Thumbnails of the original and of the edited photo.
    pub fn thumbs(&self, photo: u32) -> Result<(Option<Place>, Option<Place>)> {
        let place = |r: &Row, at| -> rusqlite::Result<Option<Place>> {
            Ok(r.get::<_, Option<i64>>(at)?.and_then(Place::from_number))
        };
        Ok(self
            .db
            .prepare_cached(
                "SELECT photo.thumb, edit.thumb FROM photo
                 LEFT JOIN edit ON edit.photo = photo.id WHERE photo.id = ?",
            )?
            .query_row([id(photo)], |r| Ok((place(r, 0)?, place(r, 1)?)))
            .optional()?
            .unwrap_or_default())
    }

    /// Records the picture of an edited photo, or that an edit is gone without a
    /// trace. Returns false if there's no such edit.
    pub fn set_developed(&self, photo: u32, thumb: Option<Place>) -> Result<bool> {
        let changed = match thumb {
            Some(thumb) => self
                .db
                .prepare_cached("UPDATE edit SET thumb = ?, stale = 0 WHERE photo = ?")?
                .execute(params![thumb.number(), id(photo)])?,
            None => self
                .db
                .prepare_cached("DELETE FROM edit WHERE photo = ?")?
                .execute([id(photo)])?,
        };
        Ok(changed > 0)
    }

    /// Width and height, if they're known.
    pub fn size(&self, photo: u32) -> Result<Option<(u32, u32)>> {
        let size = self
            .db
            .prepare_cached("SELECT width, height FROM photo WHERE id = ?")?
            .query_row([id(photo)], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        Ok(size.filter(|size| *size != (0, 0)))
    }

    pub fn set_size(&self, photo: u32, (width, height): (u32, u32)) -> Result<()> {
        self.db
            .prepare_cached("UPDATE photo SET width = ?, height = ? WHERE id = ?")?
            .execute(params![width, height, id(photo)])?;
        Ok(())
    }

    /// Kept photos without a sharp thumbnail, newest first.
    pub fn without_thumb(
        &self,
        limit: usize,
        usable: impl Fn(u32, i64) -> bool,
    ) -> Result<Vec<u32>> {
        let mut query = self.db.prepare_cached(
            "SELECT photo.id, volume FROM photo JOIN file ON file.photo = photo.id
             WHERE thumb IS NULL AND kept ORDER BY taken DESC",
        )?;
        let mut rows = query.query([])?;
        let mut photos = Vec::new();
        while let Some(row) = rows.next()? {
            let photo = slot(row.get(0)?);
            if photos.last() != Some(&photo) && usable(photo, row.get(1)?) {
                photos.push(photo);
                if photos.len() == limit {
                    break;
                }
            }
        }
        Ok(photos)
    }

    /// Where the copies of a photo are: drive, path and stamp.
    pub fn files(&self, photo: u32) -> Result<Vec<(i64, String, Stamp)>> {
        let mut query = self
            .db
            .prepare_cached("SELECT volume, path, size, modified FROM file WHERE photo = ?")?;
        let rows = query.query_map([id(photo)], |r| {
            let stamp = Stamp {
                size: r.get(2)?,
                modified: r.get(3)?,
            };
            Ok((r.get(0)?, r.get(1)?, stamp))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What a file is called, here or in the cloud.
    pub fn file_name(&self, volume: i64, path: &str) -> Result<Option<String>> {
        let mut query = self.db.prepare_cached(
            "SELECT COALESCE(name, path) FROM file WHERE volume = ? AND path = ?",
        )?;
        let name: Option<String> = query
            .query_row(params![volume, path], |r| r.get(0))
            .optional()?;
        Ok(name.map(|name| name.rsplit('/').next().unwrap_or_default().to_owned()))
    }

    /// Facts about every photo, by its number, and the thumbnails to show.
    pub fn facts(&self) -> Result<(Vec<Facts>, Vec<u64>)> {
        let (mut facts, mut thumbs) = (Vec::new(), Vec::new());
        let mut query = self.db.prepare(
            "SELECT id, taken, width, height, shape, latitude, longitude, seconds,
                 dated, camera IS NOT NULL, COALESCE(edit.thumb, photo.thumb)
             FROM photo LEFT JOIN edit ON edit.photo = photo.id ORDER BY id",
        )?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let at = slot(row.get(0)?) as usize;
            facts.resize(at, Facts::default());
            thumbs.resize(at, 0);
            facts.push(Facts::read(row)?);
            thumbs.push(row.get::<_, Option<i64>>(10)?.unwrap_or(0) as u64);
        }
        let mut query = self
            .db
            .prepare(&format!("SELECT {ABOUT_FILE}, photo FROM file"))?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let facts: &mut Facts = &mut facts[slot(row.get(4)?) as usize];
            facts.add_file(row)?;
        }
        Ok((facts, thumbs))
    }

    /// Facts about one photo. None if it's gone.
    pub fn facts_of(&self, photo: u32) -> Result<Option<Facts>> {
        let found = self
            .db
            .prepare_cached(
                "SELECT id, taken, width, height, shape, latitude, longitude, seconds,
                     dated, camera IS NOT NULL
                 FROM photo WHERE id = ?",
            )?
            .query_row([id(photo)], Facts::read)
            .optional()?;
        let Some(mut facts) = found else {
            return Ok(None);
        };
        let query = format!("SELECT {ABOUT_FILE} FROM file WHERE photo = ?");
        let mut query = self.db.prepare_cached(&query)?;
        let mut rows = query.query([id(photo)])?;
        while let Some(row) = rows.next()? {
            facts.add_file(row)?;
        }
        Ok(Some(facts))
    }

    /// Remembers the shape of a photo whose size isn't known.
    pub fn set_shape(&self, photo: u32, shape: f32) -> Result<()> {
        self.db
            .prepare_cached("UPDATE photo SET shape = ? WHERE id = ?")?
            .execute(params![shape, id(photo)])?;
        Ok(())
    }

    /// How much pairs of photos look alike, in percent.
    pub fn likenesses(&self) -> Result<Vec<(u32, u32, u8)>> {
        let mut query = self
            .db
            .prepare("SELECT photo, other, percent FROM likeness")?;
        let rows = query.query_map([], |r| Ok((slot(r.get(0)?), slot(r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_likeness(&self, photo: u32, other: u32, percent: u8) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO likeness VALUES (?, ?, ?)")?
            .execute(params![id(photo), id(other), percent])?;
        Ok(())
    }

    fn forget_likeness(&self, photo: i64) -> Result<()> {
        for query in [
            "DELETE FROM likeness WHERE photo = ?",
            "DELETE FROM likeness WHERE other = ?",
        ] {
            self.db.prepare_cached(query)?.execute([photo])?;
        }
        Ok(())
    }

    /// Describes a photo. The copy with the highest rank comes first.
    pub fn describe(&self, photo: u32, rank: impl Fn(i64) -> u8) -> Result<Description> {
        let (taken, dated, details) = self
            .db
            .prepare_cached(
                "SELECT taken, dated, zone, width, height, camera, lens, latitude, longitude,
                     exposure, aperture, iso, focal_length, seconds
                 FROM photo WHERE id = ?",
            )?
            .query_row([id(photo)], |r| {
                let details = Details {
                    taken: None,
                    zone: r.get(2)?,
                    width: r.get(3)?,
                    height: r.get(4)?,
                    camera: r.get(5)?,
                    lens: r.get(6)?,
                    latitude: r.get(7)?,
                    longitude: r.get(8)?,
                    exposure: r.get(9)?,
                    aperture: r.get(10)?,
                    iso: r.get(11)?,
                    focal_length: r.get(12)?,
                    seconds: r.get(13)?,
                };
                Ok((r.get(0)?, r.get(1)?, details))
            })?;
        let mut copies = self.describe_copies(photo)?;
        ensure!(!copies.is_empty(), "this photo has no files left");
        copies.sort_by_key(|copy| std::cmp::Reverse(rank(copy.volume)));
        Ok(Description {
            taken,
            dated,
            details,
            copies,
            albums: self.own_albums_of(photo)?,
            links: self.links_with(photo)?,
            caption: self.caption(photo)?,
            things: Vec::new(),
            faces: Vec::new(),
            others: Vec::new(),
            guess: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was recorded, and which photo lost the file.
    fn record(c: &Catalog, volume: i64, found: &Found) -> (Recorded, Option<u32>) {
        let outcome = c.record(volume, found).unwrap();
        (outcome.recorded, outcome.left)
    }

    fn catalog() -> (Catalog, i64) {
        let catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let volume = catalog.volume("ABC", "Photos").unwrap();
        (catalog, volume)
    }

    fn found(path: &str, content: u8) -> Found {
        Found {
            path: path.into(),
            stamp: Stamp {
                size: 1,
                modified: 2,
            },
            content: [content; 16],
            taken: content as i64 * 1000,
            dated: dates::Origin::Camera,
            digests: Vec::new(),
            details: Details {
                width: 40,
                height: 30,
                camera: Some("Test".into()),
                ..Default::default()
            },
        }
    }

    fn source(c: &Catalog, volume: i64, path: &str) -> Source {
        let id = c.add_source(volume, path).unwrap();
        c.sources()
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap()
    }

    #[test]
    fn a_library_from_before_there_were_several_clouds_is_taken_over() {
        let path = std::env::temp_dir().join(format!("pica-catalog-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let old = Connection::open(&path).unwrap();
        for change in [SCHEMA, EDITS, MARKS, SHAPES] {
            old.execute_batch(change).unwrap();
        }
        // The first is on a drive and at Amazon, the second only there, and a copy
        // of the first was read before anyone knew that it's the same.
        old.execute_batch(
            "INSERT INTO volume VALUES (1, 'ABC', 'Photos'), (2, 'amazon', 'Amazon Photos');
             INSERT INTO source VALUES (1, 1, 'Trip', 1), (2, 2, '', 1);
             INSERT INTO photo (id, content, md5, taken, dated, width, height) VALUES
                 (1, zeroblob(16), x'01010101010101010101010101010101', 5000, 1, 40, 30),
                 (2, NULL, x'02020202020202020202020202020202', 6000, 1, 40, 30),
                 (3, x'09', x'01010101010101010101010101010101', 7000, 1, 40, 30);
             INSERT INTO file (photo, volume, path, name, size, modified, kept) VALUES
                 (1, 1, 'Trip/a.jpg', NULL, 501, 1, 1), (1, 2, 'node1', 'a.jpg', 501, 1, 1),
                 (2, 2, 'node2', 'b.jpg', 502, 1, 1), (3, 1, 'Trip/c.jpg', NULL, 501, 1, 1);
             INSERT INTO mark VALUES (2, 4, 1);
             PRAGMA user_version = 4;",
        )
        .unwrap();
        drop(old);

        let c = Catalog::open(&path).unwrap();
        assert_eq!(c.facts().unwrap().0.len(), 3);
        let md5 = |n| pica_cloud::Digest::Md5([n; 16]);
        assert_eq!(c.find_digest(&md5(1)).unwrap(), Some(0));
        assert_eq!(c.find_digest(&md5(2)).unwrap(), Some(1));
        assert_eq!(c.marks().unwrap().len(), 1);
        // Signing in tells whose photos they were all along.
        assert_eq!(c.cloud("amazon", "me", "Amazon Photos").unwrap(), 2);
        assert_eq!(c.cloud("amazon", "you", "Amazon Photos").unwrap(), 3);
        let sources = c.sources().unwrap();
        assert_eq!(sources[1].service.as_deref(), Some("amazon"));
        assert!(sources[0].service.is_none() && sources.iter().all(|s| s.kept));
        assert_eq!(c.at_node(2, "node2").unwrap(), Some(1));
        drop(c);
        // Once is enough.
        assert!(Catalog::open(&path).is_ok());
        for end in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", path.display()));
        }
    }

    fn kept(c: &Catalog) -> Vec<bool> {
        c.facts().unwrap().0.into_iter().map(|f| f.kept).collect()
    }

    #[test]
    fn copies_are_one_photo() {
        let (c, volume) = catalog();
        let other = c.volume("DEF", "Laptop").unwrap();
        c.keep_source(&source(&c, other, "b")).unwrap();
        let first = record(&c, volume, &found("a/1.jpg", 1));
        assert_eq!(first, (Recorded::New(0), None));
        assert_eq!(kept(&c), [false]);
        let copy = record(&c, other, &found("b/1.jpg", 1));
        assert_eq!(copy, (Recorded::Copy(0), None));
        assert_eq!((c.copies(0).unwrap(), kept(&c)), (2, vec![true]));
        let first = |best| c.describe(0, |v| (v == best) as u8).unwrap().copies[0].clone();
        assert_eq!(first(other).path, "b/1.jpg");
        assert_eq!(first(volume).drive, "Photos");

        // The last copy goes, and the photo's row waits for it to come back.
        assert_eq!(c.forget(volume, "a/1.jpg").unwrap(), Some(0));
        assert_eq!(c.forget(other, "b/1.jpg").unwrap(), Some(0));
        assert_eq!(kept(&c), [false]);
        let back = record(&c, other, &found("b/new/place.jpg", 1));
        assert_eq!((back, kept(&c)), ((Recorded::Copy(0), None), vec![true]));
    }

    #[test]
    fn changing_a_file_keeps_its_photo_unless_a_copy_needs_it() {
        let (c, volume) = catalog();
        record(&c, volume, &found("1.jpg", 1));
        c.set_thumb(0, Place::from_number(77).unwrap()).unwrap();
        let edited = record(&c, volume, &found("1.jpg", 2));
        assert_eq!(edited, (Recorded::New(0), None));
        let (facts, thumbs) = c.facts().unwrap();
        assert_eq!((facts[0].taken, facts.len(), thumbs), (2000, 1, vec![0]));

        record(&c, volume, &found("copy.jpg", 2));
        let split = record(&c, volume, &found("copy.jpg", 3));
        assert_eq!(split, (Recorded::New(1), Some(0)));
        // And changed back: the file moves over, leaving nothing behind.
        let joined = record(&c, volume, &found("copy.jpg", 2));
        assert_eq!(joined, (Recorded::Copy(0), Some(1)));
        assert_eq!((c.copies(0).unwrap(), c.copies(1).unwrap()), (2, 0));
    }

    #[test]
    fn closing_a_source_keeps_what_others_show() {
        let (c, volume) = catalog();
        let library = source(&c, volume, "photos/trip");
        c.keep_source(&library).unwrap();
        // Looking at the whole drive, and once more at part of the library.
        let drive = source(&c, volume, "");
        let day = source(&c, volume, "photos/trip/day 1");
        assert_eq!(source(&c, volume, "photos/trip").id, library.id);
        for (path, content) in [
            ("photos/trip/day 1/1.jpg", 1),
            ("photos/trip/day 2/2.jpg", 2),
            ("photos/trip 2/3.jpg", 3),
            ("elsewhere/copy of 1.jpg", 1),
            ("elsewhere/4.jpg", 4),
        ] {
            record(&c, volume, &found(path, content));
        }
        c.record_problem(volume, "elsewhere/bad.jpg", found("", 0).stamp, "no")
            .unwrap();
        assert_eq!(kept(&c), [true, true, false, false]);
        assert_eq!(c.count(&drive).unwrap(), (4, 2));
        assert_eq!(c.count(&day).unwrap(), (1, 0));
        assert_eq!(c.known(&drive).unwrap().len(), 6);

        assert_eq!(c.close_source(&drive).unwrap().len(), 4);
        assert_eq!(c.known(&library).unwrap().len(), 2);
        assert_eq!(c.copies(0).unwrap(), 1);
        assert!(c.problems().unwrap().is_empty());
        assert_eq!(c.drop_photo(0).unwrap(), None);
        for gone in [2, 3] {
            assert_eq!(c.drop_photo(gone).unwrap(), Some(vec![]));
        }
        assert_eq!(kept(&c), [true, true]);

        // Closing the library leaves only the part that is still being shown.
        c.close_source(&library).unwrap();
        assert_eq!(c.known(&day).unwrap().len(), 1);
        assert_eq!(kept(&c), [false, false]);
        assert_eq!(c.sources().unwrap(), [day]);
    }

    #[test]
    fn facts_say_where_a_photo_is_from() {
        let (c, volume) = catalog();
        c.keep_source(&source(&c, volume, "trips")).unwrap();
        let mut greece = found("trips/Greece/1.jpg", 1);
        greece.details.latitude = Some(36.4);
        greece.details.longitude = Some(25.4);
        record(&c, volume, &greece);
        let mut named = found("2.jpg", 2);
        named.dated = dates::Origin::FileName;
        record(&c, volume, &named);
        let mut lost = found("trips/3.jpg", 3);
        (lost.details.latitude, lost.details.longitude) = (Some(0.0), Some(0.0));
        lost.details.camera = None;
        record(&c, volume, &lost);
        let expected = [
            Facts {
                taken: 1000,
                shown: true,
                kept: true,
                shape: 40.0 / 30.0,
                pixels: 1200,
                place: Some((36.4, 25.4)),
                places: place(volume),
                seen: place(volume),
                folder: Some((volume, "trips/Greece".into())),
                seconds: None,
                timed: true,
                by_camera: true,
            },
            Facts {
                taken: 2000,
                shown: true,
                places: place(volume),
                seen: place(volume),
                shape: 40.0 / 30.0,
                pixels: 1200,
                by_camera: true,
                ..Facts::default()
            },
            Facts {
                taken: 3000,
                shown: true,
                kept: true,
                shape: 40.0 / 30.0,
                pixels: 1200,
                place: None,
                places: place(volume),
                seen: place(volume),
                folder: Some((volume, "trips".into())),
                seconds: None,
                timed: true,
                by_camera: false,
            },
        ];
        assert_eq!(c.facts().unwrap().0, expected);
        for (photo, facts) in (0..).zip(expected) {
            assert_eq!(c.facts_of(photo).unwrap(), Some(facts));
        }
        assert_eq!(c.facts_of(9).unwrap(), None);
    }

    #[test]
    fn likeness_goes_with_the_photo() {
        let (c, volume) = catalog();
        for i in 0..4 {
            record(&c, volume, &found(&format!("{i}.jpg"), i));
        }
        for (photo, other, percent) in [(0, 1, 90), (1, 2, 20), (2, 3, 80), (2, 3, 81)] {
            c.set_likeness(photo, other, percent).unwrap();
        }
        assert_eq!(
            c.likenesses().unwrap(),
            [(0, 1, 90), (1, 2, 20), (2, 3, 81)]
        );
        c.forget(volume, "1.jpg").unwrap();
        c.drop_photo(1).unwrap().unwrap();
        assert_eq!(c.likenesses().unwrap(), [(2, 3, 81)]);
        // Changed in place, so it's another picture.
        record(&c, volume, &found("3.jpg", 77));
        assert!(c.likenesses().unwrap().is_empty());
    }

    #[test]
    fn edits_outlive_files_and_follow_their_photo() {
        use pica_edit::Slider;
        let edit = |exposure: f32| {
            let mut edit = Edit::default();
            edit.adjust.set(Slider::EXPOSURE, exposure);
            edit
        };
        let place = |n| Place::from_number(n).unwrap();
        let (c, volume) = catalog();
        record(&c, volume, &found("1.jpg", 1));
        c.set_thumb(0, place(70)).unwrap();
        assert!(!c.set_developed(0, Some(place(71))).unwrap());
        c.set_edit(0, &edit(1.0)).unwrap();
        assert_eq!(
            (c.stale().unwrap(), c.facts().unwrap().1),
            (vec![0], vec![70])
        );
        assert!(c.set_developed(0, Some(place(71))).unwrap());
        assert!(c.stale().unwrap().is_empty());
        assert_eq!(c.facts().unwrap().1, [71]);
        assert_eq!(c.thumbs(0).unwrap(), (Some(place(70)), Some(place(71))));

        // Gone, and back somewhere else.
        c.forget(volume, "1.jpg").unwrap();
        assert_eq!(c.drop_photo(0).unwrap(), None);
        let back = record(&c, volume, &found("elsewhere/1.jpg", 1));
        assert_eq!(back.0, Recorded::Copy(0));
        assert_eq!(c.edits().unwrap()[&0], edit(1.0));

        // An edited photo in the cloud turns out to be one we have.
        let amazon = c.cloud("amazon", "me", "Amazon Photos").unwrap();
        let digest = Digest::Md5([9; 16]);
        let item = pica_cloud::Item {
            id: "n".into(),
            digest: Some(digest),
            ..Default::default()
        };
        c.record_item(amazon, &item).unwrap();
        c.set_edit(1, &edit(-1.0)).unwrap();
        record(&c, volume, &found("2.jpg", 2));
        assert_eq!(c.set_digest(2, &digest).unwrap(), Some((2, 1)));
        assert_eq!(c.edits().unwrap()[&2], edit(-1.0));
        assert_eq!(
            (c.stale().unwrap(), c.drop_photo(1).unwrap()),
            (vec![2], Some(vec![]))
        );

        // So do marks. Without any copy or work on it, a photo goes.
        let mark = Mark::default().with_stars(3).with_flag(Flag::Reject);
        record(&c, volume, &found("3.jpg", 3));
        c.set_mark(3, mark).unwrap();
        c.forget(volume, "3.jpg").unwrap();
        assert_eq!(c.drop_photo(3).unwrap(), None);
        assert_eq!(c.marks().unwrap(), [(3, mark)]);
        c.set_mark(3, Mark::default()).unwrap();
        assert!(c.marks().unwrap().is_empty() && c.drop_photo(3).unwrap().is_some());

        // There's nothing to say about a photo that's gone.
        c.set_mark(3, mark).unwrap();
        c.set_edit(3, &edit(1.0)).unwrap();
        assert!(c.marks().unwrap().is_empty() && !c.edits().unwrap().contains_key(&3));

        // Undone.
        c.set_edit(0, &Edit::default()).unwrap();
        assert!(!c.edits().unwrap().contains_key(&0) && c.stale().unwrap().contains(&0));
        assert!(c.set_developed(0, None).unwrap() && !c.stale().unwrap().contains(&0));
        assert_eq!(c.facts().unwrap().1[0], 70);

        // Undone and gone before its thumbnail was redone, so both are free now.
        c.set_edit(0, &edit(1.0)).unwrap();
        c.set_developed(0, Some(place(72))).unwrap();
        c.set_edit(0, &Edit::default()).unwrap();
        assert_eq!(c.drop_photo(0).unwrap(), None);
        c.forget(volume, "elsewhere/1.jpg").unwrap();
        assert_eq!(c.drop_photo(0).unwrap(), Some(vec![place(70), place(72)]));
        assert_eq!(c.stale().unwrap(), [2]);
    }

    #[test]
    fn timings_add_up_over_days() {
        let (c, _) = catalog();
        let timing = |at, count, longest| {
            let mut timing = crate::stats::Timing::default();
            timing.add(
                at,
                Bucket {
                    count,
                    micros: count * longest,
                    longest,
                    bytes: count,
                },
            );
            timing
        };
        let of = |all: &[(Measure, &'static str, _)]| {
            let all = all.iter().cloned();
            Timings(all.map(|(m, s, t)| ((m, Cow::Borrowed(s)), t)).collect())
        };
        let one = of(&[
            (Measure::Frame, "", timing(40, 5, 900)),
            (Measure::FetchFull, "google", timing(60, 1, 90_000)),
        ]);
        let other = of(&[(Measure::Frame, "", timing(40, 2, 950))]);
        assert_eq!(c.timings(i32::MIN).unwrap(), Timings::default());
        c.add_timings(100, &one).unwrap();
        c.add_timings(100, &other).unwrap();
        c.add_timings(103, &other).unwrap();
        let count = |first| c.timings(first).unwrap().of(Measure::Frame).count();
        assert_eq!([100, 101, 104].map(count), [9, 2, 0]);
        let all = c.timings(100).unwrap();
        let frame = all.of(Measure::Frame).buckets[&40];
        assert_eq!((frame.micros, frame.longest, frame.bytes), (8300, 950, 9));
        let services: Vec<_> = all.services(Measure::FetchFull).map(|s| s.0).collect();
        assert_eq!(services, ["google"]);
        // From another version.
        c.db.execute_batch("INSERT INTO timing VALUES (100, 'warp', '', 1, 1, 1, 1, 1)")
            .unwrap();
        assert_eq!(c.timings(100).unwrap(), all);
    }

    #[test]
    fn older_catalogs_are_brought_up_to_date() {
        let dir = std::env::temp_dir().join(format!("pica-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("catalog.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(&format!("{SCHEMA} PRAGMA user_version = 1;"))
            .unwrap();
        old.execute_batch(
            "INSERT INTO volume (uuid, name) VALUES ('A', 'B'), ('amazon', 'Amazon Photos');
             INSERT INTO photo (content, md5, taken, dated, width, height)
             VALUES (NULL, x'07070707070707070707070707070707', 1, 1, 0, 0),
                    (x'01', NULL, 1, 1, 0, 0),
                    (x'02', x'07070707070707070707070707070707', 1, 1, 0, 0);",
        )
        .unwrap();
        drop(old);
        for _ in 0..2 {
            let c = Catalog::open(&path).unwrap();
            assert_eq!(c.volumes().unwrap()["A"], 1);
            assert!(c.edits().unwrap().is_empty());
            // The one that was read counts, not the one that's only in the cloud.
            let sum = c.find_digest(&Digest::Md5([7; 16])).unwrap();
            assert_eq!(sum, Some(2));
            assert_eq!(c.services().unwrap(), [(2, "amazon".into())]);
        }
        let newer = Connection::open(&path).unwrap();
        newer.execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(Catalog::open(&path).is_err());
        drop(newer);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_google_said_about_a_shot_is_put_right() {
        let dir = std::env::temp_dir().join(format!("pica-shots-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("catalog.db");
        drop(Catalog::open(&path).unwrap());
        let old = Connection::open(&path).unwrap();
        // Only at Google, there and at Amazon, on a drive, and at Amazon only.
        old.execute_batch(
            "INSERT INTO volume (id, uuid, name, service) VALUES
                 (1, 'A', 'Disk', NULL), (2, 'google:me', 'G', 'google'), (3, 'amazon:me', 'A', 'amazon');
             INSERT INTO photo (id, content, taken, dated, width, height, focal_length, aperture, exposure)
             VALUES (1, NULL, 1, 1, 0, 0, 0.008, 6.8, 1.8), (2, NULL, 1, 1, 0, 0, 0.008, 6.8, 1.8),
                    (3, x'01', 1, 1, 0, 0, 50, 4, 0.01), (4, NULL, 1, 1, 0, 0, 24, 2.8, 0.5);
             INSERT INTO file (photo, volume, path, name, size, modified, kept) VALUES
                 (1, 2, 'a', 'a', 1, 1, 1), (2, 2, 'b', 'b', 1, 1, 1), (2, 3, 'b', 'b', 1, 1, 1),
                 (3, 1, 'c', NULL, 1, 1, 1), (3, 2, 'c', 'c', 1, 1, 1), (4, 3, 'd', 'd', 1, 1, 1);
             DROP VIEW own_member; DROP TABLE stranger; DROP TABLE ignored;
             DROP TABLE face; DROP TABLE faced; DROP TABLE caption;
             DROP TABLE collage_photo; DROP TABLE collage;
             DROP TABLE companion; ALTER TABLE photo DROP COLUMN seconds;
             DROP INDEX file_flagged; ALTER TABLE source DROP COLUMN mark;
             DROP TABLE link_file; DROP TABLE link; DROP TABLE scene;
             PRAGMA user_version = 8;",
        )
        .unwrap();
        drop(old);
        for _ in 0..2 {
            let c = Catalog::open(&path).unwrap();
            let shot = |photo| {
                let d = c.describe(photo, |_| 0).unwrap().details;
                (d.focal_length, d.aperture, d.exposure)
            };
            assert_eq!(shot(0), (Some(6.8), Some(1.8), Some(0.008)));
            assert_eq!(shot(1), (None, None, None));
            assert_eq!(shot(2), (Some(50.0), Some(4.0), Some(0.01)));
            assert_eq!(shot(3), (Some(24.0), Some(2.8), Some(0.5)));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_change_leaves_nothing_behind() {
        let (mut c, volume) = catalog();
        let failed: Result<()> = c.transaction(|c| {
            c.record(volume, &found("1.jpg", 1))?;
            anyhow::bail!("disk on fire")
        });
        assert!(failed.is_err() && c.facts().unwrap().0.is_empty());
        c.transaction(|c| c.record(volume, &found("1.jpg", 1)))
            .unwrap();
        assert_eq!(c.facts().unwrap().0[0].taken, 1000);
    }
}
