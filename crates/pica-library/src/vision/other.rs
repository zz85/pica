//! There's nothing here that could say what's in a photo, so nobody is offered to ask.

use crate::{glance::Glance, subject::Subject};
use anyhow::{Result, bail};

pub fn glance(_: &[u8]) -> Result<Glance> {
    bail!("nothing here can look at photos yet")
}

pub fn subject(_: &[u8]) -> Result<Option<Subject>> {
    Ok(None)
}
