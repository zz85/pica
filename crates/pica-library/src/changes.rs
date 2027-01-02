//! Does to photos online what the user asks for.
//!
//! This has a thread of its own, so that it doesn't wait for a list to come in
//! or for downloads. The catalog follows as soon as the service has agreed.

use crate::{
    catalog::{self, Catalog},
    cloud::unreachable,
    library::{Progress, Reach, Shared},
    links,
    log::{Line, Topic},
    priority,
};
use anyhow::{Context, Result};
use pica_cloud::{Album, Change, Kind, Link, Outcome, Service, Trouble};
use std::{
    sync::{Arc, atomic::Ordering, mpsc::Receiver},
    time::Instant,
};

/// Something to do to photos in a cloud library.
pub struct Request {
    pub source: i64,
    pub photos: Vec<u32>,
    pub what: What,
    /// Whether this undoes something, or does it again.
    pub again: bool,
}

pub enum What {
    Change(Change),
    /// Put them into a new album of this name.
    NewAlbum(String),
    /// Make a link that shows them to anyone who has it.
    Share,
    /// Have some of those links show nothing any more, or the same photos again.
    SetShared(Vec<i64>, bool),
    /// Call one of Pica's own albums something else.
    Rename(i64, String),
    /// Remove some of Pica's own albums, or bring them back.
    Remove(Vec<i64>, bool),
}

/// What came of something the user asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    /// The cloud library it was about.
    pub source: i64,
    /// What that's called.
    pub name: String,
    pub did: Did,
    /// Whether that was to undo something, or to do it again.
    pub again: bool,
    /// The photos that are different now.
    pub photos: Vec<u32>,
    /// How many aren't, although they should be.
    pub failed: u32,
    /// Why the first of those isn't.
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Did {
    /// Also what the album is called, if it's about one.
    Change(Change, Option<String>),
    Upload {
        /// Photos the library had before.
        there: u32,
        /// Live Photos that arrived without their clip.
        without_clip: u32,
    },
    /// A link shows the photos to anyone who has it now. Also its number.
    Shared(i64, Link),
    /// Such links show nothing any more, or the same again. Those that didn't change are
    /// left out.
    SetShared { links: Vec<i64>, on: bool },
    /// One of Pica's own albums has another name.
    Renamed {
        album: i64,
        before: String,
        now: String,
    },
    /// Some of Pica's own albums are gone, or back. Nothing happened to their photos.
    Removed {
        albums: Vec<i64>,
        names: Vec<String>,
        gone: bool,
    },
}

/// Stands for Pica's own albums where a source is asked for.
pub const OWN: i64 = -1;

/// As many photos as are changed before the catalog hears of it.
const BATCH: usize = 100;

pub fn run(shared: &Shared, inbox: Receiver<Request>) {
    priority::loading();
    for request in inbox {
        if shared.closing() {
            return;
        }
        let done = carry_out(shared, request);
        shared.status.lock().unwrap().change = None;
        match done {
            Ok(done) => {
                shared.done.lock().unwrap().push(done);
                (shared.changed)();
            }
            Err(error) => shared.report(&error),
        }
        shared.wanted.fetch_sub(1, Ordering::Release);
    }
}

/// A cloud library that can be reached.
pub struct Reached {
    pub source: catalog::Source,
    pub service: Arc<dyn Service>,
}

/// Finds the service behind a source.
pub fn reach(shared: &Shared, source: i64) -> Result<Reached> {
    let sources = shared.catalog.lock().unwrap().sources()?;
    let source = sources.into_iter().find(|s| s.id == source);
    let source = source.context("This library was closed")?;
    let online = shared.online.read().unwrap();
    match online.get(&source.volume) {
        Some(Reach::Cloud(number)) => Ok(Reached {
            service: shared.services[*number].clone(),
            source,
        }),
        _ => anyhow::bail!("{} can't be reached right now", source.title()),
    }
}

/// Changes one of Pica's own albums, or makes one. Returns what that did, and the photos
/// that are different now.
fn change_album(catalog: &Catalog, what: What, photos: &[u32]) -> Result<(Did, Vec<u32>)> {
    let (id, inside) = match what {
        What::NewAlbum(name) => (catalog.new_own_album(&name)?, true),
        What::Change(Change::Album { id, inside }) => {
            (id.parse().context("This album is gone")?, inside)
        }
        What::Change(_) | What::Share | What::SetShared(..) => {
            anyhow::bail!("Only a cloud library can do that")
        }
        What::Rename(album, now) => {
            let before = catalog.rename_own_album(album, &now)?;
            return Ok((Did::Renamed { album, before, now }, Vec::new()));
        }
        What::Remove(albums, gone) => {
            let names = albums.iter();
            let names = names.map(|album| catalog.remove_own_album(*album, gone));
            let names = names.collect::<Result<_>>()?;
            let did = Did::Removed {
                albums,
                names,
                gone,
            };
            return Ok((did, Vec::new()));
        }
    };
    let photos = catalog.fill_own_album(id, photos, inside)?;
    let name = catalog.album_name(id)?;
    let id = id.to_string();
    Ok((Did::Change(Change::Album { id, inside }, name), photos))
}

fn change_own(shared: &Shared, request: Request) -> Result<Done> {
    let mut catalog = shared.catalog.lock().unwrap();
    let (did, photos) =
        catalog.transaction(|catalog| change_album(catalog, request.what, &request.photos))?;
    drop(catalog);
    shared.rebuild_view();
    shared.update_sources()?;
    Ok(Done {
        source: OWN,
        name: "Pica".into(),
        did,
        again: request.again,
        photos,
        failed: 0,
        error: None,
    })
}

fn carry_out(shared: &Shared, request: Request) -> Result<Done> {
    if request.source == OWN {
        return change_own(shared, request);
    }
    let reached = reach(shared, request.source)?;
    if let What::Share = request.what {
        return links::share(shared, &reached, request.photos);
    }
    if let What::SetShared(links, on) = request.what {
        return links::set_shared(shared, &reached, links, on, request.again);
    }
    let Reached { source, service } = reached;
    let volume = source.volume;
    // The same photo can be there twice.
    let mut nodes = Vec::new();
    {
        let catalog = shared.catalog.lock().unwrap();
        for photo in request.photos {
            let there = catalog.nodes(photo)?.into_iter();
            nodes.extend(there.filter(|node| node.0 == volume).map(|node| node.1));
        }
    }
    let mut progress = Progress {
        name: source.title(),
        done: 0,
        total: nodes.len() as u32,
        failed: 0,
    };
    let mut done = Done {
        source: source.id,
        name: source.title(),
        did: Did::Change(Change::Favorite(true), None),
        again: request.again,
        photos: Vec::new(),
        failed: nodes.len() as u32,
        error: None,
    };
    let mut left = &nodes[..];
    let change = match request.what {
        What::Change(change) => change,
        What::NewAlbum(name) => {
            let (first, rest) = left.split_at(left.len().min(BATCH));
            left = rest;
            let made = service.new_album(&name, first);
            let (node, outcome) = made.inspect_err(|error| lost(shared, volume, error))?;
            let album = Album {
                kind: Kind::Album,
                id: node.clone(),
                name,
                photos: 0,
            };
            shared.catalog.lock().unwrap().add_album(volume, &album)?;
            let change = Change::Album {
                id: node,
                inside: true,
            };
            progress.done = first.len() as u32;
            note(shared, volume, &change, outcome, &mut done)?;
            change
        }
        What::Rename(..) | What::Remove(..) | What::Share | What::SetShared(..) => {
            anyhow::bail!("Pica only does that with its own albums")
        }
    };
    for batch in left.chunks(BATCH) {
        if shared.closing() {
            break;
        }
        if left.len() > BATCH {
            shared.status.lock().unwrap().change = Some(progress.clone());
            (shared.changed)();
        }
        let started = Instant::now();
        let outcome = service.change(&change, batch);
        let words = format!(
            "{}: {} of {}",
            in_words(&change),
            outcome.done.len(),
            batch.len()
        );
        let line = Line::new(Topic::Cloud, service.name(), words);
        shared.stats.log.add(line.took(started.elapsed()));
        progress.done += batch.len() as u32;
        if !note(shared, volume, &change, outcome, &mut done)? {
            break;
        }
        progress.failed = done.failed + progress.done - progress.total;
    }
    done.photos.sort_unstable();
    done.photos.dedup();
    let name = match &change {
        Change::Album { id, .. } => {
            let albums = shared.catalog.lock().unwrap().albums(volume)?;
            let mut albums = albums.into_iter();
            let album = albums.find(|a| a.kind == Kind::Album && a.node == *id);
            album.map(|album| album.name)
        }
        _ => None,
    };
    done.did = Did::Change(change, name);
    shared.update_sources()?;
    Ok(done)
}

fn in_words(change: &Change) -> &'static str {
    match change {
        Change::Favorite(true) => "Marked as favorites",
        Change::Favorite(false) => "No favorites any more",
        Change::Hidden(true) => "Hidden",
        Change::Hidden(false) => "Not hidden any more",
        Change::Trashed(true) => "Moved to its trash",
        Change::Trashed(false) => "Back from its trash",
        Change::Album { inside: true, .. } => "Put in an album",
        Change::Album { inside: false, .. } => "Taken out of an album",
    }
}

/// Brings the catalog in line with what a service has done. Returns whether it's
/// worth going on.
fn note(
    shared: &Shared,
    volume: i64,
    change: &Change,
    outcome: Outcome,
    done: &mut Done,
) -> Result<bool> {
    done.photos
        .extend(apply(shared, volume, change, &outcome.done)?);
    done.failed -= outcome.done.len() as u32;
    let Some(error) = outcome.error else {
        return Ok(true);
    };
    let line = Line::new(Topic::Problem, "Pica", format!("{error:#}"));
    shared.stats.log.add(line);
    lost(shared, volume, &error);
    done.error.get_or_insert_with(|| format!("{error:#}"));
    Ok(!error.is::<Trouble>())
}

/// Notes in the catalog what a service has done to some files. Returns the
/// photos in them.
pub fn apply(shared: &Shared, volume: i64, change: &Change, nodes: &[String]) -> Result<Vec<u32>> {
    shared.changes.fetch_add(1, Ordering::Relaxed);
    let mut catalog = shared.catalog.lock().unwrap();
    let photos = catalog.transaction(|c| c.change(volume, change, nodes))?;
    shared.check_kept(&catalog, &photos)?;
    drop(catalog);
    if let Change::Hidden(true) | Change::Trashed(true) = change {
        let forget = |node: &String| shared.closeups.forget(volume, node);
        nodes.iter().for_each(forget);
    }
    if !photos.is_empty() {
        shared.rebuild_view();
    }
    Ok(photos)
}

/// Remembers it if an error means that nothing works any more.
pub fn lost(shared: &Shared, volume: i64, error: &anyhow::Error) {
    if error.is::<Trouble>()
        && !shared.closing()
        && let Err(error) = unreachable(shared, volume, format!("{error:#}"))
    {
        shared.report(&error);
    }
}
