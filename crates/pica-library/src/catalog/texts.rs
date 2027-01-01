//! Reads all the words that photos are found by.

use super::{Catalog, slot};
use anyhow::Result;

impl Catalog {
    /// Changes whenever something else than this connection has changed the catalog.
    pub fn version(&self) -> Result<i64> {
        let version = self
            .db
            .pragma_query_value(None, "data_version", |r| r.get(0));
        Ok(version?)
    }

    /// What each file is called, with its folders if it's on a drive, and its photo.
    pub fn each_name(&self, mut take: impl FnMut(&str, u32)) -> Result<()> {
        let query = "SELECT COALESCE(name, path), photo FROM file";
        let mut query = self.db.prepare_cached(query)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            take(row.get_ref(0)?.as_str()?, slot(row.get(1)?));
        }
        Ok(())
    }

    /// The sentence and the words for each photo that has been described.
    pub fn each_caption(&self, mut take: impl FnMut(&str, &str, u32)) -> Result<()> {
        let query = "SELECT text, tags, photo FROM caption";
        let mut query = self.db.prepare_cached(query)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let (text, tags) = (row.get_ref(0)?.as_str()?, row.get_ref(1)?.as_str()?);
            take(text, tags, slot(row.get(2)?));
        }
        Ok(())
    }

    /// What each photo was taken with, if it says so.
    pub fn each_camera(&self, mut take: impl FnMut(&str, u32)) -> Result<()> {
        let query = "SELECT camera, id FROM photo WHERE camera IS NOT NULL";
        let mut query = self.db.prepare_cached(query)?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            take(row.get_ref(0)?.as_str()?, slot(row.get(1)?));
        }
        Ok(())
    }
}
