//! Collages that the user can go on with.

use super::{Catalog, id, slot};
use crate::drafts::Draft;
use anyhow::Result;
use rusqlite::params;
use std::path::{Path, PathBuf};

/// Added in version 12.
pub(super) const COLLAGES: &str = "
-- How each is laid out, which only the app can read, and where it was saved as a
-- picture, if it was.
CREATE TABLE collage (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    changed INTEGER NOT NULL,
    state TEXT NOT NULL,
    file TEXT
) STRICT;
CREATE TABLE collage_photo (
    collage INTEGER NOT NULL REFERENCES collage ON DELETE CASCADE,
    photo INTEGER NOT NULL REFERENCES photo,
    PRIMARY KEY (collage, photo)
) STRICT, WITHOUT ROWID;
CREATE INDEX collage_photo_photo ON collage_photo (photo);
";

impl Catalog {
    /// All of them, the one that was changed last first.
    pub fn collages(&self) -> Result<Vec<Draft>> {
        let mut query = self
            .db
            .prepare("SELECT id, title, changed, state, file FROM collage ORDER BY changed DESC")?;
        let rows = query.query_map([], |r| {
            Ok(Draft {
                id: r.get(0)?,
                title: r.get(1)?,
                changed: r.get(2)?,
                photos: Vec::new(),
                state: r.get(3)?,
                file: r.get::<_, Option<String>>(4)?.map(PathBuf::from),
                preview: None,
            })
        })?;
        let mut all: Vec<Draft> = rows.collect::<Result<_, _>>()?;
        let mut query = self
            .db
            .prepare("SELECT photo FROM collage_photo WHERE collage = ?")?;
        for draft in &mut all {
            let photos = query.query_map([draft.id], |r| r.get(0).map(slot))?;
            draft.photos = photos.collect::<Result<_, _>>()?;
        }
        Ok(all)
    }

    /// Saves one, in place of what it was before. Its photos stay in the catalog from
    /// then on, even if nobody has a copy of them for a while.
    pub fn set_collage(&self, draft: &Draft) -> Result<()> {
        let file = draft.file.as_deref().map(Path::to_string_lossy);
        self.db
            .prepare_cached("INSERT OR REPLACE INTO collage VALUES (?, ?, ?, ?, ?)")?
            .execute(params![
                draft.id,
                draft.title,
                draft.changed,
                draft.state,
                file
            ])?;
        self.db
            .prepare_cached("DELETE FROM collage_photo WHERE collage = ?")?
            .execute([draft.id])?;
        let mut add = self
            .db
            .prepare_cached("INSERT OR IGNORE INTO collage_photo VALUES (?, ?)")?;
        for photo in &draft.photos {
            add.execute([draft.id, id(*photo)])?;
        }
        Ok(())
    }

    pub fn delete_collage(&self, id: i64) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM collage WHERE id = ?")?
            .execute([id])?;
        Ok(())
    }
}
