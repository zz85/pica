//! What a model says about photos.

use super::{Catalog, id};
use anyhow::Result;
use pica_models::Caption;
use rusqlite::{OptionalExtension, params};

/// Added in version 10.
pub(super) const CAPTIONS: &str = "
-- A sentence about a photo, and words for what's in it, one in each line.
CREATE TABLE caption (
    photo INTEGER PRIMARY KEY REFERENCES photo ON DELETE CASCADE,
    text TEXT NOT NULL,
    tags TEXT NOT NULL
) STRICT;
";

impl Catalog {
    pub fn caption(&self, photo: u32) -> Result<Option<Caption>> {
        let mut query = self
            .db
            .prepare_cached("SELECT text, tags FROM caption WHERE photo = ?")?;
        let caption = query.query_row([id(photo)], |r| {
            let tags: String = r.get(1)?;
            Ok(Caption {
                text: r.get(0)?,
                tags: tags.lines().map(str::to_owned).collect(),
            })
        });
        Ok(caption.optional()?)
    }

    pub fn set_caption(&self, photo: u32, caption: &Caption) -> Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO caption VALUES (?, ?, ?)")?
            .execute(params![id(photo), caption.text, caption.tags.join("\n")])?;
        Ok(())
    }

    pub(super) fn forget_caption(&self, photo: i64) -> Result<()> {
        self.db
            .prepare_cached("DELETE FROM caption WHERE photo = ?")?
            .execute([photo])?;
        Ok(())
    }
}
