//! Keeps up with cloud libraries.
//!
//! Every service has a thread, which reads its list and asks what's in its
//! albums. All of it ends up in the catalog, so the photos stay in the timeline
//! while the service can't be reached.

use crate::{
    catalog::{self, Recorded, fingerprint},
    library::{Progress, Reach, Shared, SignIn},
    log::{Line, Topic, count},
    media, priority,
};
use anyhow::{Context, Result, ensure};
use pica_cloud::{Item, Kind, Listing, Service, Trouble};
use rayon::prelude::*;
use std::{
    collections::HashSet,
    sync::{
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub enum Message {
    /// Look at the library there, or look again.
    Connect {
        /// Whether the user wants it now.
        asked: bool,
    },
    /// The user has signed in on the service's page, and copied this there.
    SignIn(Zeroizing<String>),
    /// The user has opened this album.
    Open(i64),
    Quit,
}

const BATCH: usize = 4096;
/// As many albums as are saved at once.
const ALBUMS: usize = 64;
/// New photos show up after this, if the app stays open that long.
const AGAIN: Duration = Duration::from_secs(3600);
/// While a list comes in, more photos appear this often.
const OFTEN: Duration = Duration::from_secs(1);

/// Follows one account at a service.
pub fn run(shared: &Shared, service: usize, inbox: Receiver<Message>) {
    priority::background();
    let mut keeper = Keeper {
        shared,
        service: &*shared.services[service],
        number: service,
        inbox,
        opened: None,
        copied: None,
        again: false,
        done: false,
    };
    // Connected before, so carry on.
    let mut next = match keeper.known() {
        Ok(true) => Some(Message::Connect { asked: false }),
        Ok(false) => None,
        Err(error) => {
            shared.report(&error);
            None
        }
    };
    // Whether the next one is from the user.
    let mut is_asked = false;
    while !keeper.done {
        let result = match next.take() {
            Some(Message::Connect { asked }) => keeper.connect(asked, asked),
            Some(Message::SignIn(code)) => keeper.sign_in(&code),
            Some(Message::Open(album)) => keeper.open(album),
            Some(Message::Quit) => return,
            None => {
                next = match keeper.inbox.recv_timeout(AGAIN) {
                    Ok(message) => {
                        is_asked = true;
                        Some(message)
                    }
                    // Not if it needs the user to do something about it.
                    Err(RecvTimeoutError::Timeout) => {
                        let again = Message::Connect { asked: false };
                        keeper.is_online().then_some(again)
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                continue;
            }
        };
        if let Err(error) = result {
            shared.report(&error);
        }
        if std::mem::take(&mut is_asked) {
            shared.took_up();
        }
        // Opened while something else was going on.
        let copied = keeper.copied.take().map(Message::SignIn);
        next = copied.or_else(|| keeper.opened.take().map(Message::Open));
        if next.is_none() && std::mem::take(&mut keeper.again) {
            next = Some(Message::Connect { asked: true });
        }
    }
}

struct Keeper<'a> {
    shared: &'a Shared,
    service: &'a dyn Service,
    number: usize,
    inbox: Receiver<Message>,
    opened: Option<i64>,
    copied: Option<Zeroizing<String>>,
    /// The user asked for the list while it was being read.
    again: bool,
    done: bool,
}

impl Keeper<'_> {
    fn sources(&self) -> Result<Vec<catalog::Source>> {
        let mut sources = self.shared.catalog.lock().unwrap().sources()?;
        let door = Some(self.service.door());
        sources.retain(|s| s.door.as_deref() == door && !s.exported);
        Ok(sources)
    }

    /// Somebody's library, if another sign-in leads there already.
    fn known_elsewhere(&self, owner: &str) -> Result<Option<catalog::Source>> {
        let catalog = self.shared.catalog.lock().unwrap();
        let known = catalog.find_cloud(self.service.id(), owner)?;
        Ok(known.filter(|source| source.door.as_deref() != Some(self.service.door())))
    }

    /// Whether another sign-in works for the same library. Then this one is of no
    /// use, and the user has to choose another account.
    fn is_double(&self, owner: &str) -> Result<bool> {
        let Some(other) = self.known_elsewhere(owner)? else {
            return Ok(false);
        };
        if !self
            .shared
            .online
            .read()
            .unwrap()
            .contains_key(&other.volume)
        {
            return Ok(false);
        }
        self.service.sign_out()?;
        let why = format!("{owner} is connected already. Sign in with another account");
        self.ask_to_sign_in(Some(why));
        Ok(true)
    }

    fn known(&self) -> Result<bool> {
        Ok(!self.sources()?.is_empty())
    }

    fn is_online(&self) -> bool {
        let online = self.shared.online.read().unwrap();
        online.values().any(|r| *r == Reach::Cloud(self.number))
    }

    /// Whether to go on with something that takes a while.
    fn goes_on(&mut self, source: i64) -> bool {
        while let Ok(message) = self.inbox.try_recv() {
            self.shared.took_up();
            match message {
                // Nobody counts any more.
                Message::Quit => self.done = true,
                Message::Open(album) => self.opened = Some(album),
                Message::SignIn(code) => self.copied = Some(code),
                // What's being read now may be from before what the user did there.
                Message::Connect { asked } => self.again |= asked,
            }
        }
        let closed = self.shared.closed.lock().unwrap().contains(&source);
        !self.done && !self.shared.closing() && !closed
    }

    /// Asks the user to sign in, if that's what's missing. Returns whether it is.
    fn ask_to_sign_in(&self, error: Option<String>) -> bool {
        let Some(page) = self.service.sign_in_page() else {
            return false;
        };
        self.shared.status.lock().unwrap().sign_in = Some(SignIn {
            door: self.service.door(),
            page,
            busy: false,
            error,
        });
        (self.shared.changed)();
        true
    }

    fn sign_in(&mut self, code: &str) -> Result<()> {
        let busy = |busy| {
            let mut status = self.shared.status.lock().unwrap();
            if let Some(sign_in) = &mut status.sign_in {
                (sign_in.busy, sign_in.error) = (busy, None);
            }
            drop(status);
            (self.shared.changed)();
        };
        busy(true);
        let owner = match self.service.sign_in(code) {
            Ok(owner) => owner,
            Err(error) => {
                // It may have had a sign-in before, which still works.
                let error = format!("{error:#}");
                if self.shared.closing() || self.ask_to_sign_in(Some(error.clone())) {
                    return Ok(());
                }
                busy(false);
                anyhow::bail!(error);
            }
        };
        if self.is_double(&owner)? {
            return Ok(());
        }
        self.shared.status.lock().unwrap().sign_in = None;
        self.connect(false, true)
    }

    /// Asks the user's other devices, if that's what the service wants.
    fn unlock(&self) -> Result<()> {
        let ask = |words: Option<&str>| {
            let words = words.map(str::to_owned);
            let before = std::mem::replace(&mut self.shared.status.lock().unwrap().ask, words);
            (self.shared.changed)();
            before
        };
        let unlocked = self.service.unlock(&|words| _ = ask(Some(words)));
        ask(None);
        unlocked
    }

    /// `asked` if the user wants it, so that they can sign in again, and `is_there` if
    /// they're at the Mac.
    fn connect(&mut self, asked: bool, is_there: bool) -> Result<()> {
        let shared = self.shared;
        let before = self.sources()?;
        if asked {
            // It's another try, and shouldn't look like the last one.
            let mut troubles = shared.troubles.lock().unwrap();
            troubles.retain(|volume, _| before.iter().all(|source| source.volume != *volume));
            drop(troubles);
            shared.update_sources()?;
        }
        let started = Instant::now();
        let unlocked = if is_there { self.unlock() } else { Ok(()) };
        let owner = match unlocked.and_then(|()| self.service.connect()) {
            Ok(owner) => {
                self.log("Connected".into(), started);
                owner
            }
            Err(_) if shared.closing() => return Ok(()),
            Err(_) if asked && self.ask_to_sign_in(None) => return Ok(()),
            Err(error) if before.is_empty() => return Err(error),
            Err(error) => {
                for source in before {
                    unreachable(shared, source.volume, format!("{error:#}"))?;
                }
                return Ok(());
            }
        };
        if self.is_double(&owner)? {
            return Ok(());
        }
        if let Some(other) = self.known_elsewhere(&owner)? {
            // That sign-in doesn't work any more, so this one takes over.
            let mut services = shared.services.iter();
            let old = services.find(|s| Some(s.door()) == other.door.as_deref());
            old.map_or(Ok(()), |old| old.sign_out())?;
        }
        let source = {
            let catalog = shared.catalog.lock().unwrap();
            let volume = catalog.cloud(self.service.id(), &owner, self.service.name())?;
            catalog.set_door(volume, self.service.door())?;
            let id = catalog.add_source(volume, "")?;
            let sources = catalog.sources()?;
            let source = sources.into_iter().find(|s| s.id == id);
            source.context("no cloud library")?
        };
        let known = |other: &catalog::Source| other.volume == source.volume;
        for other in before.iter().filter(|other| !known(other)) {
            let why = format!("Someone else is signed in to {}", self.service.name());
            unreachable(shared, other.volume, why)?;
        }
        // From here on previews can be fetched, while the list is being updated.
        let reach = Reach::Cloud(self.number);
        shared.online.write().unwrap().insert(source.volume, reach);
        shared.troubles.lock().unwrap().remove(&source.volume);
        if !before.iter().any(known) {
            shared.switch_view(None, Some(source.id));
            // Right away, because it can take minutes until there are photos.
            shared.rebuild_view();
        }
        shared.sharpener.refresh();
        shared.update_sources()?;

        let updated = self.update(&source);
        shared.status.lock().unwrap().scan = None;
        if let Err(error) = updated {
            if shared.closing() {
                return Ok(());
            }
            self.gone_wrong(source.volume, &error.context("Can't update the list"))?;
        }
        shared.update_sources()
    }

    /// Tells the user next to the library's name, not in the middle of the screen.
    fn gone_wrong(&self, volume: i64, error: &anyhow::Error) -> Result<()> {
        if error.chain().any(|e| e.is::<Trouble>()) {
            return unreachable(self.shared, volume, format!("{error:#}"));
        }
        let why = format!("{error:#}");
        let line = Line::new(Topic::Problem, self.service.name(), why.clone());
        self.shared.stats.log.add(line);
        self.shared.troubles.lock().unwrap().insert(volume, why);
        self.shared.update_sources()
    }

    /// Brings what's known of a library in line with its list. That's as much work as
    /// there is news, unless it's the first time.
    fn update(&mut self, source: &catalog::Source) -> Result<()> {
        let changes = self.shared.changes.load(Ordering::Relaxed);
        let listing = self.read_list(source);
        let mut status = self.shared.status.lock().unwrap();
        status.listing.remove(&source.id);
        drop(status);
        (self.shared.changed)();
        if !self.goes_on(source.id) {
            return Ok(());
        }
        let (listing, listed) = listing?;
        let is_new = !listed.is_empty()
            || !listing.gone.is_empty()
            || !listing.albums.is_empty()
            || !listing.gone_albums.is_empty();
        self.finish_list(source, listing, &listed)?;
        if is_new {
            self.shared.rebuild_view();
            self.shared.versions.look_again();
        }
        self.shared.update_sources()?;
        recognise(self.shared)?;
        if self.shared.changes.load(Ordering::Relaxed) != changes && self.goes_on(source.id) {
            // The user did something meanwhile that may not be in the list.
            return self.update(source);
        }
        self.find_groups(source)
    }

    /// Asks for the list, and saves and shows the photos as they come in. Returns what
    /// else it said, and the IDs of those photos.
    fn read_list(&mut self, source: &catalog::Source) -> Result<(Listing, HashSet<String>)> {
        let (shared, service) = (self.shared, self.service);
        let tell = |photos: usize| {
            let mut status = shared.status.lock().unwrap();
            status.listing.insert(source.id, photos as u32);
            drop(status);
            (shared.changed)();
        };
        tell(0);
        let since = shared.catalog.lock().unwrap().list_mark(source.id)?;
        let started = Instant::now();
        let (mut listed, mut waiting) = (HashSet::new(), Vec::new());
        let mut shown: Option<Instant> = None;
        let listing = service.list(&shared.dir, since.as_deref(), &mut |items| {
            listed.extend(items.iter().map(|item| item.id.clone()));
            tell(listed.len());
            waiting.extend(items);
            if waiting.is_empty() || shown.is_some_and(|at| at.elapsed() < OFTEN) {
                return Ok(());
            }
            ensure!(self.goes_on(source.id), "stopped");
            self.log(
                format!("The list so far: {}", count(listed.len(), "photo")),
                started,
            );
            self.add(source, std::mem::take(&mut waiting))?;
            shown = Some(Instant::now());
            shared.sharpener.refresh();
            shared.update_sources()
        });
        if self.goes_on(source.id) {
            // If it broke off, that's better than nothing.
            self.add(source, waiting)?;
        }
        let listing = listing?;
        let photos = count(listed.len(), "photo");
        let albums = count(listing.albums.len(), "album");
        let words = match (listing.whole, listed.len() + listing.gone.len()) {
            (true, _) => format!("The whole list: {photos}, {albums}"),
            (_, 0) if listing.albums.is_empty() => "Nothing is new".into(),
            _ => format!("What's new: {photos}, {albums}"),
        };
        self.log(words, started);
        Ok((listing, listed))
    }

    /// Tells the console about something that has taken since `started`.
    fn log(&self, words: String, started: Instant) {
        let line = Line::new(Topic::Cloud, self.service.name(), words);
        self.shared.stats.log.add(line.took(started.elapsed()));
    }

    /// Saves photos that are new, or not what they were.
    fn add(&mut self, source: &catalog::Source, mut items: Vec<Item>) -> Result<()> {
        let shared = self.shared;
        // The last one counts, if it came twice.
        let mut seen = HashSet::with_capacity(items.len());
        items.reverse();
        items.retain(|item| seen.insert(item.id.clone()));
        let prints: Vec<i64> = items.par_iter().map(fingerprint).collect();
        let mut is_new = Vec::with_capacity(items.len());
        for (items, prints) in items.chunks(BATCH).zip(prints.chunks(BATCH)) {
            let catalog = shared.catalog.lock().unwrap();
            for (item, print) in items.iter().zip(prints) {
                is_new.push(!catalog.is_known(source.volume, &item.id, *print)?);
            }
        }
        let mut is_new = is_new.into_iter();
        items.retain(|_| is_new.next() == Some(true));
        // Newest last, like folders of dated files.
        items.par_sort_by(|a, b| (a.taken, &a.id).cmp(&(b.taken, &b.id)));
        let mut progress = Progress {
            name: source.title(),
            done: 0,
            total: items.len() as u32,
            failed: 0,
        };
        for batch in items.chunks(BATCH) {
            if !self.goes_on(source.id) {
                break;
            }
            let mut catalog = shared.catalog.lock().unwrap();
            let outcomes = catalog.transaction(|catalog| {
                let record = |item| catalog.record_item(source.volume, item);
                batch.iter().map(record).collect::<Result<Vec<_>>>()
            })?;
            let photos = outcomes.iter().map(|o| match o.recorded {
                Recorded::New(photo) | Recorded::Copy(photo) => photo,
            });
            shared.check_kept(&catalog, &photos.collect::<Vec<_>>())?;
            let left: Vec<u32> = outcomes.iter().filter_map(|o| o.left).collect();
            shared.drop_orphans(&mut catalog, &left)?;
            drop(catalog);
            for item in batch {
                shared.closeups.forget(source.volume, &item.id);
            }
            for outcome in &outcomes {
                // This place may have held another photo in an earlier session.
                if let Recorded::New(photo) = outcome.recorded {
                    shared.tiles.clear(photo)?;
                    shared.sight.forget(&[photo])?;
                    shared.upscales.forget(&[photo]);
                }
            }
            progress.done += batch.len() as u32;
            if items.len() > BATCH {
                shared.status.lock().unwrap().scan = Some(progress.clone());
            }
            shared.rebuild_view();
        }
        shared.status.lock().unwrap().scan = None;
        Ok(())
    }

    /// Takes in what a list says after its photos: what's gone, and the albums. Once
    /// that's done, the next one can go on from there.
    fn finish_list(
        &self,
        source: &catalog::Source,
        listing: Listing,
        listed: &HashSet<String>,
    ) -> Result<()> {
        let (shared, volume) = (self.shared, source.volume);
        let mut catalog = shared.catalog.lock().unwrap();
        let mut gone = listing.gone;
        if listing.whole {
            gone.extend(catalog.unlisted(volume, listed)?);
        }
        let photos = catalog.transaction(|catalog| {
            let mut photos = Vec::new();
            for node in &gone {
                photos.extend(catalog.forget(volume, node)?);
            }
            Ok(photos)
        })?;
        shared.drop_orphans(&mut catalog, &photos)?;
        drop(catalog);
        for node in &gone {
            shared.closeups.forget(volume, node);
        }
        if !photos.is_empty() {
            shared.sharpener.refresh();
        }
        let mut before = Vec::new();
        if listing.whole {
            let catalog = shared.catalog.lock().unwrap();
            before = catalog.albums(volume)?;
            before.retain(|album| album.kind == Kind::Album);
        }
        let there = listing.albums.iter().map(|(album, _)| &album.id);
        let there: HashSet<&String> = there.collect();
        let mut gone = listing.gone_albums;
        gone.extend(before.into_iter().map(|album| album.node));
        gone.retain(|node| !there.contains(node));
        // A few at a time, because others need the catalog, too.
        for albums in listing.albums.chunks(ALBUMS) {
            shared.catalog.lock().unwrap().transaction(|catalog| {
                for (album, photos) in albums {
                    let id = catalog.add_album(volume, album)?;
                    catalog.set_members(volume, id, photos)?;
                }
                Ok(())
            })?;
        }
        shared.catalog.lock().unwrap().transaction(|catalog| {
            for node in &gone {
                catalog.forget_album(volume, node)?;
            }
            catalog.set_list_mark(source.id, &listing.mark)
        })
    }

    /// Asks which people, places and things the service has found, and then for
    /// the photos of those that have changed.
    fn find_groups(&mut self, source: &catalog::Source) -> Result<()> {
        let shared = self.shared;
        let started = Instant::now();
        let groups = self.service.groups()?;
        if !groups.is_empty() {
            let words = format!("{} people, places and things", groups.len());
            self.log(words, started);
        }
        let kinds = [Kind::Person, Kind::Place, Kind::Thing];
        let mut catalog = shared.catalog.lock().unwrap();
        catalog.transaction(|c| c.set_albums(source.volume, &kinds, &groups))?;
        let mut outdated = catalog.albums(source.volume)?;
        drop(catalog);
        shared.update_sources()?;
        outdated.retain(|album| album.outdated);
        for album in outdated {
            if !self.goes_on(source.id) {
                return Ok(());
            }
            // Someone is waiting for this one.
            if let Some(opened) = self.opened.take() {
                self.open(opened)?;
            }
            self.ask(&album)?;
        }
        Ok(())
    }

    /// Asks for the photos of an album the user has opened, if that's necessary.
    fn open(&mut self, album: i64) -> Result<()> {
        for source in self.sources()? {
            let albums = self.shared.catalog.lock().unwrap().albums(source.volume)?;
            let found = albums.into_iter().find(|a| a.id == album && a.outdated);
            if let Some(album) = found
                && let Err(error) = self.ask(&album)
            {
                self.gone_wrong(source.volume, &error)?;
            }
        }
        Ok(())
    }

    fn ask(&self, album: &catalog::Album) -> Result<()> {
        let started = Instant::now();
        let nodes = self.service.members(album.kind, &album.node)?;
        let words = format!("“{}”: {}", album.name, count(nodes.len(), "photo"));
        self.log(words, started);
        let mut catalog = self.shared.catalog.lock().unwrap();
        catalog.transaction(|c| c.set_members(album.volume, album.id, &nodes))?;
        drop(catalog);
        self.shared.rebuild_view();
        Ok(())
    }
}

/// Remembers why a cloud library can't be used. What's known about it stays
/// visible.
pub fn unreachable(shared: &Shared, volume: i64, why: String) -> Result<()> {
    let line = Line::new(Topic::Problem, "Pica", format!("Not connected: {why}"));
    shared.stats.log.add(line);
    shared.online.write().unwrap().remove(&volume);
    shared.troubles.lock().unwrap().insert(volume, why);
    shared.update_sources()
}

/// Finds photos we have on a drive that are also in the cloud.
fn recognise(shared: &Shared) -> Result<()> {
    let photos = shared.catalog.lock().unwrap().without_digest()?;
    for batch in photos.chunks(64) {
        if shared.closing() {
            return Ok(());
        }
        let mut found = Vec::new();
        for &photo in batch {
            let files = shared.catalog.lock().unwrap().files(photo)?;
            if let Some(path) = shared.on_drive(&files) {
                found.push((photo, path));
            }
        }
        let digests: Vec<_> = found
            .par_iter()
            .filter_map(|(photo, path)| Some((*photo, media::digests(path).ok()?)))
            .collect();
        for (photo, digests) in digests {
            shared.know_digests(photo, &digests)?;
        }
    }
    Ok(())
}
