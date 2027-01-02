//! Links to photos in cloud libraries. Some are only for the user, who has to be signed
//! in there. Others show the photos to anyone who has them, until the user stops that.

use crate::{
    catalog::{self, Catalog, OpenLink},
    changes::{Did, Done, Reached, lost},
    library::Shared,
    log::{Line, Topic, count},
};
use anyhow::{Context, Result, ensure};
use pica_cloud::Service;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

/// As many photos as links are made for at once. Nobody means to show all they have to
/// anyone, and that would only be one key away.
pub const MOST_LINKED: usize = 500;

/// Which links there can be to some photos.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Linkable {
    /// What shows some of them to the user.
    pub pages: Vec<String>,
    /// The cloud library that can show all of them to anyone, and what it's called.
    pub sharer: Option<(i64, String)>,
    /// The link that does so already.
    pub link: Option<OpenLink>,
}

/// A photo as it is in a cloud library.
struct There {
    photo: u32,
    node: String,
    name: String,
}

/// The same shot in different files, this one first.
fn versions(shared: &Shared, photo: u32) -> Vec<u32> {
    let mut all = shared.versions.groups().all(photo);
    all.sort_by_key(|other| *other != photo);
    all
}

/// What a cloud library has of a photo, which may be another version.
fn there(shared: &Shared, catalog: &Catalog, volume: i64, photo: u32) -> Result<Option<There>> {
    for photo in versions(shared, photo) {
        if let Some((node, name)) = catalog.node_in(volume, photo)? {
            return Ok(Some(There { photo, node, name }));
        }
    }
    Ok(None)
}

/// The cloud libraries, and first the one that the user looks at. Then those that can be
/// reached. What's only known from an export has other names for its photos.
fn clouds(
    shared: &Shared,
    catalog: &Catalog,
    first: Option<i64>,
) -> Result<Vec<(catalog::Source, Arc<dyn Service>)>> {
    let online = shared.online.read().unwrap().clone();
    let sources = catalog.sources()?.into_iter().filter(|s| !s.exported);
    let clouds = sources.filter_map(|source| {
        let mut services = shared.services.iter();
        let service = services.find(|s| Some(s.door()) == source.door.as_deref())?;
        Some((source, service.clone()))
    });
    let mut clouds: Vec<_> = clouds.collect();
    clouds.sort_by_key(|(source, _)| {
        let is_away = !online.contains_key(&source.volume);
        (Some(source.id) != first, is_away)
    });
    Ok(clouds)
}

pub fn pages(shared: &Shared, photos: &[u32], source: Option<i64>) -> Result<Vec<String>> {
    let mut found = Vec::new();
    let reader = shared.reader.lock().unwrap();
    let clouds = clouds(shared, &reader, source)?;
    for &photo in photos {
        for (source, service) in &clouds {
            if let Some(there) = there(shared, &reader, source.volume, photo)? {
                found.push((service, there.node));
                break;
            }
        }
    }
    drop(reader);
    let found = found.into_iter();
    found.map(|(service, node)| service.page(&node)).collect()
}

pub fn linkable(shared: &Shared, photos: &[u32], source: Option<i64>) -> Result<Linkable> {
    let reader = shared.reader.lock().unwrap();
    let mut can = Linkable::default();
    for (source, service) in clouds(shared, &reader, source)? {
        let found = photos.iter();
        let found = found.map(|photo| there(shared, &reader, source.volume, *photo));
        let found: Vec<There> = found.filter_map(Result::transpose).collect::<Result<_>>()?;
        if !found.is_empty() {
            can.pages.push(source.title());
        }
        let has_all = !photos.is_empty() && found.len() == photos.len();
        if can.sharer.is_none() && has_all && service.can_share() {
            can.sharer = Some((source.id, source.title()));
            let found: Vec<u32> = found.iter().map(|there| there.photo).collect();
            can.link = reader.link_to(source.volume, &found)?;
        }
    }
    Ok(can)
}

/// Links, by their numbers, and the source that each of them is in.
pub type BySource = Vec<(i64, Vec<i64>)>;

pub fn open(shared: &Shared, photos: &[u32]) -> Result<BySource> {
    let reader = shared.reader.lock().unwrap();
    let sources = reader.sources()?;
    let mut all: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    for photo in photos.iter().flat_map(|photo| versions(shared, *photo)) {
        for link in reader.links_with(photo)? {
            let mut sources = sources.iter();
            if let Some(source) = sources.find(|source| source.volume == link.volume) {
                all.entry(source.id).or_default().insert(link.id);
            }
        }
    }
    let all = all.into_iter();
    Ok(all
        .map(|(source, links)| (source, links.into_iter().collect()))
        .collect())
}

/// Shows photos to anyone who has the link that comes out of this.
pub fn share(shared: &Shared, reached: &Reached, photos: Vec<u32>) -> Result<Done> {
    let Reached { source, service } = reached;
    let (volume, title) = (source.volume, source.title());
    ensure!(
        service.can_share(),
        "{title} can't make links for others here"
    );
    ensure!(
        photos.len() <= MOST_LINKED,
        "A link can show up to {MOST_LINKED} photos"
    );
    let mut shown: Vec<There> = Vec::new();
    {
        let catalog = shared.catalog.lock().unwrap();
        for photo in photos {
            let there = there(shared, &catalog, volume, photo)?;
            let there = there.with_context(|| format!("Some of these aren't in {title}"))?;
            if shown.iter().all(|other| other.node != there.node) {
                shown.push(there);
            }
        }
    }
    let name = match &shown[..] {
        [] => anyhow::bail!("There's nothing to share"),
        [one] => one.name.clone(),
        [first, others @ ..] => format!("{} and {} more", first.name, others.len()),
    };
    let nodes: Vec<String> = shown.iter().map(|there| there.node.clone()).collect();
    let started = Instant::now();
    let link = service.share(&name, &nodes);
    let link = link.inspect_err(|error| lost(shared, volume, error));
    let link = link.context("No link was made")?;
    let since = jiff::Timestamp::now().as_millisecond();
    let known = {
        let mut catalog = shared.catalog.lock().unwrap();
        catalog.transaction(|catalog| catalog.add_link(volume, &link, &nodes, since))
    };
    // One that Pica doesn't know of could never be stopped here.
    let known = known.inspect_err(|_| _ = service.set_shared(&link.id, &nodes, false))?;
    let words = format!("Shared {} with a link", count(nodes.len(), "photo"));
    let line = Line::new(Topic::Cloud, service.name(), words);
    shared.stats.log.add(line.took(started.elapsed()));
    shared.rebuild_view();
    shared.update_sources()?;
    let mut photos: Vec<u32> = shown.iter().map(|there| there.photo).collect();
    photos.sort_unstable();
    Ok(Done {
        source: source.id,
        name: title,
        did: Did::Shared(known, link),
        again: false,
        photos,
        failed: 0,
        error: None,
    })
}

/// Stops links, or has them show the same photos again.
pub fn set_shared(
    shared: &Shared,
    reached: &Reached,
    links: Vec<i64>,
    on: bool,
    again: bool,
) -> Result<Done> {
    let Reached { source, service } = reached;
    let (mut photos, mut changed) = (BTreeSet::new(), Vec::new());
    let (mut failed, mut why) = (0, None);
    for number in links {
        let (link, inside) = {
            let catalog = shared.catalog.lock().unwrap();
            (catalog.link(number)?, catalog.photos_in_link(number)?)
        };
        let Some((link, nodes)) = link.filter(|(link, _)| link.volume == source.volume) else {
            continue;
        };
        let started = Instant::now();
        if let Err(error) = service.set_shared(&link.link.id, &nodes, on) {
            lost(shared, source.volume, &error);
            let error = format!("{error:#}");
            let line = Line::new(Topic::Problem, service.name(), error.clone());
            shared.stats.log.add(line);
            failed += link.photos;
            why.get_or_insert(error);
            continue;
        }
        shared.catalog.lock().unwrap().set_link(number, on)?;
        let what = if on {
            "Shared again"
        } else {
            "No longer shared"
        };
        let words = format!("{what}: {}", count(nodes.len(), "photo"));
        let line = Line::new(Topic::Cloud, service.name(), words);
        shared.stats.log.add(line.took(started.elapsed()));
        changed.push(number);
        photos.extend(inside);
    }
    shared.rebuild_view();
    shared.update_sources()?;
    Ok(Done {
        source: source.id,
        name: source.title(),
        did: Did::SetShared { links: changed, on },
        again,
        photos: photos.into_iter().collect(),
        failed,
        error: why,
    })
}
