//! Ties the catalog, thumbnails and background work together.

use crate::{
    EVERYTHING,
    advice::Advice,
    captions::{self, Captions},
    catalog::{self, Catalog, Contents, Description, Facts, Person, Twin, Which, Why, place},
    changes::{self, Done, OWN, Request, What},
    clips::Clip,
    closeup::{self, Closeups},
    cloud,
    drafts::{self, Draft, Drafts},
    edits::{self, Darkroom},
    events::{self, Group, NOWHERE, Name},
    export::{self, Collage, Copied, Order, Recipe},
    faces::{self, Faces, Portrayed, Puzzle, Say, Who},
    glances::{self, Glances},
    homes::{self, Home},
    ideas::{Idea, Ideas},
    import::{self, Message},
    links::{self, Linkable},
    log::{Line, Topic, count},
    lookout::THREADS,
    marks::{Auto, Filter, Flag, Mark, Marks},
    media::{Opened, open_thumb},
    models::{self, Models, Readiness},
    people::LEAST,
    photo_set::PhotoSet,
    places::{Town, places},
    priority,
    review::{Review, Scope, Search},
    scenes::Scenes,
    search::{self, Findings, Found},
    sharpen,
    sight::{self, Sight},
    similar::{self, Sketch},
    stacks::Stacks,
    stats::{Measure, Report, Since, Stats},
    subject::{self, Subject},
    system::{HAS_AMAZON, HAS_CLOUDS, HAS_VISION, resolve, room},
    texts::Texts,
    thumbs::Thumbs,
    tiles::TileStore,
    transfers::{self, Journey, Original},
    trash::{self, Rejects, Trashed},
    upscale::{self, Upscaled, Upscales, Upscaling},
    versions::{self, Versions},
    view::{
        self, Album, AlbumPhoto, Part, Shots, Show, View, Wish, album_of, covers, is_same_name,
    },
    volumes,
    whereabouts::Lookup,
    yearly::LookBack,
};
use anyhow::{Context, Result};
use pica_cloud::{About, Change, Kind, Service, amazon::Amazon, google::Google, icloud::ICloud};
use pica_edit::{
    Depth, Edit, Pixels, Scene,
    auto::{Fix, Remedy},
    looks::Preset,
};
use pica_models::{Gauge, THINGS, Upscaler, files::Model};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// While importing, the timeline is sorted again at most this often.
const VIEW_INTERVAL: Duration = Duration::from_millis(250);

/// Photos with their new edits, and whether they're improved now or back to how they were.
pub type Improved = (Vec<(u32, Edit)>, bool);

/// What the library is doing, for showing to the user.
#[derive(Clone, Debug, Default)]
pub struct Status {
    /// Photos have been loaded from the catalog.
    pub ready: bool,
    /// There were none in there yet.
    pub was_empty: bool,
    pub sources: Vec<Source>,
    pub scan: Option<Progress>,
    pub download: Option<Progress>,
    pub upload: Option<Progress>,
    /// Photos in a cloud library that are being changed.
    pub change: Option<Progress>,
    pub export: Option<Progress>,
    pub trash: Option<Progress>,
    /// Photos being looked at for suggestions.
    pub look: Option<Progress>,
    /// The same for finding out what's in them, if there are many.
    pub recognize: Option<Progress>,
    /// Photos being searched for people.
    pub meet: Option<Progress>,
    /// Photos being described in words.
    pub describe: Option<Progress>,
    /// A photo that's being made larger.
    pub upscale: Option<Upscaling>,
    /// Which of [`Model::ALL`] are there.
    pub models: [Readiness; Model::ALL.len()],
    /// Previews that are fetched for suggestions.
    pub fetch: Option<Progress>,
    /// Photos in view still waiting for a sharp thumbnail.
    pub unsharp: u32,
    /// Files that couldn't be read.
    pub problems: u32,
    /// How many albums Pica itself has.
    pub albums: u32,
    /// How many people it has found that are worth showing.
    pub people: u32,
    /// Where originals from the cloud were saved last time.
    pub downloads: Option<PathBuf>,
    /// Cloud libraries whose lists are being read, by source, and how many photos
    /// have come in.
    pub listing: BTreeMap<i64, u32>,
    /// What the user has to do before a cloud library can be shown.
    pub sign_in: Option<SignIn>,
    /// What they have to do on another device of theirs. A cloud library waits for it.
    pub ask: Option<String>,
    /// Something the user should know about.
    pub error: Option<String>,
}

impl Status {
    /// Whether there's still something going on.
    pub fn is_busy(&self) -> bool {
        let all = [
            &self.scan,
            &self.download,
            &self.upload,
            &self.change,
            &self.export,
            &self.trash,
            &self.look,
            &self.recognize,
            &self.meet,
            &self.describe,
            &self.fetch,
        ];
        let is_coming = |model: &Readiness| matches!(model, Readiness::Coming(_));
        !self.ready
            || all.into_iter().any(Option::is_some)
            || self.upscale.is_some()
            || !self.listing.is_empty()
            || self.models.iter().any(is_coming)
            || self.sign_in.as_ref().is_some_and(|sign_in| sign_in.busy)
    }

    pub fn model(&self, model: Model) -> Readiness {
        self.models[model as usize]
    }

    /// Whether there's somebody who can say what photos are worth.
    pub fn judge(&self) -> Readiness {
        match HAS_VISION {
            true => Readiness::Ready,
            false => self.model(Model::Sight),
        }
    }
}

/// Signing in to a service on a page of its own, from where the user brings
/// back something to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// Which of [`Library::doors`] it's for.
    pub door: &'static str,
    pub page: &'static str,
    /// Waiting for the service to accept what was copied.
    pub busy: bool,
    /// Why it didn't.
    pub error: Option<String>,
}

/// A way to connect to a cloud service. If there can be several accounts, there
/// are several with the same service and name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Door {
    /// Identifies it.
    pub id: &'static str,
    pub service: &'static str,
    pub name: &'static str,
}

/// Where photos come from: a folder, a whole drive or a cloud library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: i64,
    pub name: String,
    /// The drive or cloud library, called what no other is.
    pub drive: String,
    /// Whose library it is, if there are several of the same service.
    pub owner: Option<String>,
    /// The bit that stands for its drive or cloud library in
    /// [`Filter`](crate::Filter).
    pub place: u64,
    /// The service, if it's a cloud library.
    pub service: Option<String>,
    /// Which of [`Library::doors`] leads there.
    pub door: Option<String>,
    /// Whether there's still such a door. If not, all we have is what an export
    /// said.
    pub connects: bool,
    /// Why it can't be reached, or isn't up to date.
    pub trouble: Option<String>,
    /// Whether the service finds photos by what's in them.
    pub can_search: bool,
    /// What the user can do there right now.
    pub can: Can,
    /// What only cloud libraries have.
    pub contents: Contents,
    /// Part of the library, rather than just being looked at.
    pub kept: bool,
    /// Whether its drive is plugged in, or the cloud can be reached.
    pub online: bool,
    pub photos: u32,
    /// Photos in it that the library doesn't have.
    pub new: u32,
}

/// What can be done to the photos in a cloud library.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Can {
    pub upload: bool,
    /// Make links that work for anyone.
    pub share: bool,
    pub favorite: bool,
    pub hide: bool,
    pub trash: bool,
    /// Put photos in albums, and take them out.
    pub add: bool,
    pub remove: bool,
}

impl Can {
    fn of(service: &dyn Service) -> Self {
        let album = |inside| Change::Album {
            id: String::new(),
            inside,
        };
        Self {
            upload: service.can_upload(),
            share: service.can_share(),
            favorite: service.can(&Change::Favorite(true)),
            hide: service.can(&Change::Hidden(true)),
            trash: service.can(&Change::Trashed(true)),
            add: service.can(&album(true)),
            remove: service.can(&album(false)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub name: String,
    pub done: u32,
    pub total: u32,
    pub failed: u32,
}

/// How to get at the files of a drive or cloud library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    Mounted(PathBuf),
    /// Through this one of [`Shared::services`].
    Cloud(usize),
}

/// Per-photo facts the timeline is made from, indexed by photo.
#[derive(Default)]
pub(crate) struct Columns {
    pub taken: Vec<i64>,
    pub kept: Vec<bool>,
    pub shown: Vec<bool>,
    /// The drives and cloud libraries each is in.
    pub places: Vec<u64>,
    /// Those of them where it isn't hidden.
    pub seen: Vec<u64>,
    /// Width divided by height, without edits.
    pub shapes: Vec<f32>,
    pub pixels: Vec<u32>,
    pub towns: Vec<Option<Town>>,
    /// Latitude and longitude, or NaN.
    pub spots: Vec<(f32, f32)>,
    /// Which of the folders below each is in.
    pub folders: Vec<u32>,
    pub names: Vec<String>,
    pub numbers: HashMap<(i64, String), u32>,
    /// How long each video is, in seconds. Zero if that's not known.
    pub videos: Arc<HashMap<u32, f32>>,
    /// Those whose date is from a camera, and those that say which one.
    pub timed: Vec<bool>,
    pub by_camera: Vec<bool>,
    /// How often they have changed.
    pub changes: u64,
}

/// What a slideshow has to know about a photo.
#[derive(Clone, Debug, Default)]
pub struct Told {
    pub edit: Edit,
    /// In milliseconds since 1970, by the clock there.
    pub taken: Option<i64>,
    /// How long it is, if it's a video. Zero if that's not known.
    pub seconds: Option<f64>,
    /// How wide it is for its height, as it's seen with its edit. Zero if that's not known.
    pub shape: f32,
}

/// Nobody knows where it was.
const NO_SPOT: (f32, f32) = (f32::NAN, f32::NAN);

/// A place, rounded to about 100 m. Many photos are taken at each.
fn spot(place: (f32, f32)) -> (i32, i32) {
    let round = |degrees: f32| (degrees * 1000.0).round() as i32;
    (round(place.0), round(place.1))
}

impl Columns {
    fn new(facts: Vec<Facts>) -> Self {
        let spots: HashSet<(i32, i32)> =
            facts.iter().filter_map(|f| Some(spot(f.place?))).collect();
        let town = |spot: (i32, i32)| {
            let at = (spot.0 as f32 / 1000.0, spot.1 as f32 / 1000.0);
            (spot, places().town_at(at))
        };
        let towns: HashMap<_, _> = spots.into_par_iter().map(town).collect();
        let mut columns = Self::default();
        for (photo, facts) in (0..).zip(facts) {
            let town = facts.place.and_then(|place| towns[&spot(place)]);
            columns.write(photo, facts, town);
        }
        columns
    }

    pub fn set(&mut self, photo: u32, facts: Facts) {
        let town = facts.place.and_then(|place| places().town_at(place));
        self.write(photo, facts, town);
    }

    fn write(&mut self, photo: u32, facts: Facts, town: Option<Town>) {
        let at = photo as usize;
        if self.taken.len() <= at {
            self.taken.resize(at + 1, 0);
            self.kept.resize(at + 1, false);
            self.shown.resize(at + 1, false);
            self.places.resize(at + 1, 0);
            self.seen.resize(at + 1, 0);
            self.shapes.resize(at + 1, 0.0);
            self.pixels.resize(at + 1, 0);
            self.towns.resize(at + 1, None);
            self.spots.resize(at + 1, NO_SPOT);
            self.folders.resize(at + 1, NOWHERE);
            self.timed.resize(at + 1, false);
            self.by_camera.resize(at + 1, false);
        }
        if facts.seconds != self.videos.get(&photo).copied() {
            let videos = Arc::make_mut(&mut self.videos);
            match facts.seconds {
                Some(seconds) => videos.insert(photo, seconds),
                None => videos.remove(&photo),
            };
        }
        self.changes += 1;
        self.timed[at] = facts.timed;
        self.by_camera[at] = facts.by_camera;
        self.taken[at] = facts.taken;
        self.kept[at] = facts.kept;
        self.shown[at] = facts.shown;
        self.places[at] = facts.places;
        self.seen[at] = facts.seen;
        self.shapes[at] = facts.shape;
        self.pixels[at] = facts.pixels;
        self.towns[at] = town;
        self.spots[at] = facts.place.unwrap_or(NO_SPOT);
        self.folders[at] = facts.folder.map_or(NOWHERE, |folder| {
            let number = self.numbers.len() as u32;
            let name = folder.1.rsplit('/').next().unwrap_or_default().to_owned();
            *self.numbers.entry(folder).or_insert_with(|| {
                self.names.push(name);
                number
            })
        });
    }

    fn set_shape(&mut self, photo: u32, shape: f32) {
        if let Some(own) = self.shapes.get_mut(photo as usize) {
            *own = shape;
        }
    }
}

#[derive(Default)]
struct Rebuild {
    needed: bool,
    /// The user is waiting for it.
    urgent: bool,
    /// It's being made.
    underway: bool,
    wish: Wish,
}

pub(crate) struct Shared {
    pub dir: PathBuf,
    pub tiles: Arc<TileStore>,
    pub thumbs: Arc<Thumbs>,
    /// All changes go through this one. Can be busy for a while, so the UI
    /// thread stays away from it.
    pub catalog: Mutex<Catalog>,
    pub reader: Mutex<Catalog>,
    pub columns: RwLock<Columns>,
    /// What photos are found by, if somebody has looked for any.
    texts: Mutex<Option<Arc<Texts>>>,
    pub status: Mutex<Status>,
    pub online: RwLock<HashMap<i64, Reach>>,
    pub sharpener: sharpen::Queue,
    pub closeups: Closeups,
    pub stacks: Stacks,
    pub whereabouts: Lookup,
    pub glances: Glances,
    pub sight: Sight,
    pub faces: Faces,
    pub captions: Captions,
    pub upscales: Upscales,
    pub models: Models,
    /// How near things are, for photos that are blurred.
    pub scenes: Scenes,
    pub versions: Versions,
    pub drafts: Drafts,
    /// What the user did to photos. Those that aren't here are untouched.
    pub edits: RwLock<HashMap<u32, Arc<Edit>>>,
    pub darkroom: Darkroom,
    pub marks: Arc<Marks>,
    /// Presets the user made.
    pub looks: RwLock<Vec<Preset>>,
    /// What the user chose, by name.
    pub settings: RwLock<HashMap<String, String>>,
    /// Cloud libraries that can be connected to.
    pub services: Vec<Arc<dyn Service>>,
    /// Why some of them can't be used, by volume.
    pub troubles: Mutex<HashMap<i64, String>>,
    /// Whose turn it is to say which sources there are.
    updating: Mutex<()>,
    /// Sources closed while they may still be importing.
    pub closed: Mutex<HashSet<i64>>,
    pub closing: AtomicBool,
    pub changed: Box<dyn Fn() + Send + Sync>,
    pub stats: Arc<Stats>,
    /// Counts what the user has done to cloud libraries.
    pub changes: AtomicU64,
    /// How much of what they want there is still to do.
    pub wanted: AtomicU32,
    /// What came of that since the UI last asked.
    pub done: Mutex<Vec<Done>>,
    /// A collage that was saved since then.
    pub made: Mutex<Option<PathBuf>>,
    /// Photos that were to be copied, and are ready since then.
    pub copied: Mutex<Option<Copied>>,
    /// Photos whose picture was replaced since the UI last asked.
    updated: Mutex<Vec<u32>>,
    /// Photos that are gone for good. Others may get their numbers.
    dropped: Mutex<Vec<u32>>,
    view: Mutex<Arc<View>>,
    /// What Pica would pick and reject, of what was asked last.
    pub advice: Mutex<Option<Arc<Advice>>>,
    rebuild: (Mutex<Rebuild>, Condvar),
    /// What importing and cloud libraries were asked for and haven't taken up yet.
    asked: AtomicU32,
}

/// Where the tray is among the settings.
const TRAY: &str = "tray";

pub struct Library {
    shared: Arc<Shared>,
    import: Sender<Message>,
    /// One for each service.
    clouds: Vec<Sender<cloud::Message>>,
    transfers: Option<Sender<transfers::Order>>,
    changes: Option<Sender<Request>>,
    edits: Sender<edits::Message>,
    export: Option<Sender<Order>>,
    thread: Option<JoinHandle<()>>,
}

/// The shape of a photo once it's turned and cropped, from its own.
fn framed(edit: &Edit, own: f32) -> f32 {
    const WIDTH: f32 = 10_000.0;
    if own <= 0.0 {
        return own;
    }
    let size = (WIDTH as u32, ((WIDTH / own) as u32).max(1));
    let (width, height) = edit.frame.size(size);
    width as f32 / height.max(1) as f32
}

/// The color at a place in a picture, or rather of a few pixels there.
fn color_at(pixels: &Pixels, (across, down): (f64, f64)) -> [u8; 3] {
    let near = |part: f64, size: u32| {
        let at = (part.clamp(0.0, 1.0) * size as f64) as u32;
        at.saturating_sub(1)..(at + 2).min(size)
    };
    let (mut sum, mut count) = ([0u32; 3], 0);
    for y in near(down, pixels.height) {
        for x in near(across, pixels.width) {
            let at = 4 * (y * pixels.width + x) as usize;
            for (sum, value) in sum.iter_mut().zip(&pixels.rgba[at..]) {
                *sum += *value as u32;
            }
            count += 1;
        }
    }
    sum.map(|sum| ((sum + count / 2) / count.max(1)) as u8)
}

/// The services that Pica can connect to, with the user's own sign-ins. Only the app
/// itself asks for them.
pub fn services() -> Vec<Arc<dyn Service>> {
    if !HAS_CLOUDS {
        return Vec::new();
    }
    let amazon = HAS_AMAZON.then(|| Arc::new(Amazon::default()) as Arc<dyn Service>);
    let google = Google::accounts().map(|google| Arc::new(google) as Arc<dyn Service>);
    let icloud = ICloud::accounts().map(|icloud| Arc::new(icloud) as Arc<dyn Service>);
    amazon.into_iter().chain(google).chain(icloud).collect()
}

impl Library {
    /// Opens a library that never connects to a service, for tests and benchmarks.
    /// With [`services`], it would carry on with the user's own sign-ins as soon as
    /// it knows a cloud library, even a pretend one.
    pub fn open(dir: &Path, changed: impl Fn() + Send + Sync + 'static) -> Result<Self> {
        Self::open_with(Vec::new(), dir, changed)
    }

    /// Opens a library, or starts one in an empty folder. It can connect to these
    /// services. Photos appear in the view shortly after. `changed` is called from
    /// background threads.
    pub fn open_with(
        services: Vec<Arc<dyn Service>>,
        dir: &Path,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("creating the folder {}", dir.display()))?;
        let dir = resolve(dir)?;
        let database = dir.join("catalog.db");
        let catalog = Catalog::open(&database)?;
        catalog.forget_removed_albums()?;
        // What was borrowed from the cloud when Pica ended all of a sudden.
        let _ = std::fs::remove_dir_all(dir.join(transfers::ON_THE_WAY));
        let shared = Arc::new(Shared {
            tiles: Arc::new(TileStore::open(&dir.join("tiles"))?),
            thumbs: Arc::new(Thumbs::open(&dir.join("thumbs"))?),
            catalog: Mutex::new(catalog),
            reader: Mutex::new(Catalog::open(&database)?),
            sight: Sight::open(&dir.join("sight"))?,
            faces: Faces::open(&dir.join("faces"))?,
            captions: Captions::default(),
            upscales: Upscales::open(dir.join("upscaled")),
            models: Models::new(&dir),
            scenes: Scenes::default(),
            columns: RwLock::default(),
            texts: Mutex::default(),
            status: Mutex::default(),
            online: RwLock::default(),
            closeups: Closeups::new(dir.join("closeups")),
            drafts: Drafts::new(dir.join("drafts")),
            dir,
            sharpener: sharpen::Queue::default(),
            stacks: Stacks::default(),
            whereabouts: Lookup::default(),
            glances: Glances::default(),
            versions: Versions::default(),
            edits: RwLock::default(),
            darkroom: Darkroom::default(),
            marks: Arc::default(),
            looks: RwLock::default(),
            settings: RwLock::default(),
            services,
            troubles: Mutex::default(),
            updating: Mutex::default(),
            closed: Mutex::default(),
            closing: AtomicBool::new(false),
            changed: Box::new(changed),
            stats: Arc::default(),
            changes: AtomicU64::new(0),
            wanted: AtomicU32::new(0),
            done: Mutex::default(),
            made: Mutex::default(),
            copied: Mutex::default(),
            updated: Mutex::default(),
            dropped: Mutex::default(),
            view: Mutex::default(),
            advice: Mutex::default(),
            rebuild: Default::default(),
            asked: AtomicU32::new(0),
        });
        let (import, import_inbox) = channel();
        let (clouds, cloud_inboxes) = shared.services.iter().map(|_| channel()).unzip();
        let (transfers, transfers_inbox) = channel();
        let (changes, changes_inbox) = channel();
        let (edits, edits_inbox) = channel();
        let (export, export_inbox) = channel();
        let inboxes = Inboxes {
            import: import_inbox,
            clouds: cloud_inboxes,
            transfers: transfers_inbox,
            changes: changes_inbox,
            edits: edits_inbox,
            export: export_inbox,
        };
        let thread = {
            let (shared, import) = (shared.clone(), import.clone());
            thread::Builder::new()
                .name("library".into())
                .spawn(move || {
                    priority::loading();
                    if let Err(error) = shared.run(import, inboxes) {
                        shared.report(&error);
                    }
                })?
        };
        Ok(Self {
            shared,
            import,
            clouds,
            transfers: Some(transfers),
            changes: Some(changes),
            edits,
            export: Some(export),
            thread: Some(thread),
        })
    }

    pub fn tiles(&self) -> &Arc<TileStore> {
        &self.shared.tiles
    }

    pub fn thumbs(&self) -> &Arc<Thumbs> {
        &self.shared.thumbs
    }

    pub fn view(&self) -> Arc<View> {
        self.shared.view.lock().unwrap().clone()
    }

    /// Whether there'll be another one in a moment, or something the user asked for
    /// hasn't begun yet. Its status only says what has.
    pub fn is_catching_up(&self) -> bool {
        let rebuild = self.shared.rebuild.0.lock().unwrap();
        rebuild.needed || rebuild.underway || self.shared.asked.load(Ordering::Relaxed) > 0
    }

    /// Whether more similar shots may become stacks in a moment.
    pub fn is_stacking(&self) -> bool {
        self.shared.stacks.is_busy()
    }

    fn ask_importer(&self, message: Message) {
        self.shared.ask();
        let _ = self.import.send(message);
    }

    pub fn status(&self) -> Status {
        self.shared.status.lock().unwrap().clone()
    }

    /// Photos whose picture was replaced since the last call.
    pub fn take_updated(&self) -> Vec<u32> {
        std::mem::take(&mut self.shared.updated.lock().unwrap())
    }

    /// Photos forgotten since the last call. Their numbers can come to mean
    /// others, so nothing should refer to them any more.
    pub fn take_dropped(&self) -> Vec<u32> {
        std::mem::take(&mut self.shared.dropped.lock().unwrap())
    }

    /// Shows what's in a folder or on a drive, without adding it to the library.
    pub fn look_at(&self, path: &Path) {
        self.ask_importer(Message::Open(path.to_owned(), false));
    }

    /// Makes a source part of the library, and keeps up with changes to it.
    pub fn keep(&self, source: i64) {
        // Importing can take long, and isn't waited for when Pica is quit.
        let _ = self.edits.send(edits::Message::KeepSource(source));
        self.ask_importer(Message::Keep(source));
    }

    /// Stops showing a source. Doesn't touch the photos in it.
    pub fn close(&self, source: i64) {
        self.shared.closed.lock().unwrap().insert(source);
        self.ask_importer(Message::Close(source));
    }

    /// Shows one source, [`EVERYTHING`](crate::EVERYTHING), or the library.
    pub fn show(&self, source: Option<i64>) {
        self.shared.rebuild_now(|wish| wish.go_to(source));
    }

    /// Shows photos, one of each event, those of one event, or albums.
    pub fn show_part(&self, show: Show) {
        self.shared.rebuild_now(|wish| wish.show = show);
    }

    /// Shows some of the photos in a source, or in the library.
    pub fn show_only(&self, source: Option<i64>, part: Part, show: Show) {
        if let Part::Album(album) = part {
            for cloud in &self.clouds {
                self.shared.ask();
                let _ = cloud.send(cloud::Message::Open(album));
            }
        }
        self.shared
            .rebuild_now(|wish| (wish.source, wish.part, wish.show) = (source, part, show));
    }

    /// What is shown, or will be in a moment.
    pub fn shown(&self) -> (Option<i64>, Part, Show) {
        let wish = &self.shared.rebuild.0.lock().unwrap().wish;
        (wish.source, wish.part.clone(), wish.show)
    }

    /// Finds photos by words in a source, or in the library, for another thread.
    /// Asks the services that can look into photos, too, and tells what it has found so
    /// far. That ends if nobody takes it.
    pub fn searcher(
        &self,
    ) -> impl Fn(Option<i64>, &str, &mut Findings) -> Result<Found> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |source, words, tell| {
            let (started, mut waited) = (Instant::now(), None);
            let mut wait = |found: &Found, is_all: bool| {
                if waited.is_none() && (is_all || !found.photos.is_empty()) {
                    waited = Some(started.elapsed());
                    shared.stats.note(Measure::Search, started.elapsed());
                }
            };
            let found = search::search(&shared, source, words, &mut |found| {
                wait(found, false);
                tell(found.clone())
            })?;
            wait(&found, true);
            let took = started.elapsed();
            let words = format!("“{words}”: {}", count(found.photos.len(), "photo"));
            let line = Line::new(Topic::App, "Search", words);
            shared.stats.log.add(line.took(took));
            Ok(found)
        }
    }

    /// Finds photos by their names, places and dates only, while somebody still types.
    /// Without words, it just gets ready.
    pub fn name_finder(&self) -> impl Fn(Option<i64>, &str) -> Result<Found> + Send + 'static {
        let shared = self.shared.clone();
        move |source, words| {
            let started = Instant::now();
            let found = search::find(&shared, source, words)?;
            if !found.words.is_empty() {
                shared.stats.note(Measure::Search, started.elapsed());
            }
            Ok(found)
        }
    }

    /// Finds photos in a source, or in the library, that look like another one, for
    /// another thread.
    pub fn similar_finder(&self) -> impl Fn(Option<i64>, u32) -> Result<Found> + Send + 'static {
        let shared = self.shared.clone();
        move |source, photo| {
            let started = Instant::now();
            let found = search::similar(&shared, source, photo)?;
            shared.stats.note(Measure::Search, started.elapsed());
            Ok(found)
        }
    }

    /// Downloads a model, because the user wants to have it. How far that is, and
    /// whether it can be used, is in the status.
    pub fn get_model(&self, model: Model) {
        if self.status().model(model) == Readiness::Missing {
            self.shared.set_readiness(model, Readiness::Coming(0));
            self.shared.models.get(model);
        }
    }

    pub fn stop_model(&self, model: Model) {
        if self.status().model(model) != Readiness::Ready {
            self.shared.models.stop(model);
            if model == Model::Upscalers {
                self.shared.upscales.clear();
            }
            self.shared.set_readiness(model, Readiness::Missing);
        }
    }

    /// Whether more is about to be known about what's in photos.
    pub fn is_recognizing(&self) -> bool {
        self.is_ready(Model::Sight) && self.shared.sight.lookout.is_busy()
    }

    /// The same for who's in them.
    pub fn is_meeting(&self) -> bool {
        self.is_ready(Model::Faces) && self.shared.faces.lookout.is_busy()
    }

    /// Changes what's known about people, for another thread. Returns what takes that
    /// back.
    pub fn listener(&self) -> impl Fn(Say) -> Result<catalog::Before> + Send + 'static {
        let shared = self.shared.clone();
        move |say| shared.hear(say)
    }

    /// Finds out who somebody could be, for another thread.
    pub fn ponderer(&self) -> impl Fn(Who) -> Result<Puzzle> + Send + 'static {
        let shared = self.shared.clone();
        move |who| shared.ponder(who)
    }

    /// Cuts faces out of thumbnails, for another thread.
    pub fn portrayer(
        &self,
    ) -> impl Fn(&[(u32, pica_models::Place)], u32) -> Vec<Option<Pixels>> + Send + 'static {
        let shared = self.shared.clone();
        move |faces, size| shared.cut_out(faces, size)
    }

    /// Whether a caption is about to come.
    pub fn is_describing(&self) -> bool {
        self.is_ready(Model::Captions) && self.shared.captions.is_busy()
    }

    fn is_ready(&self, model: Model) -> bool {
        self.shared.status.lock().unwrap().model(model) == Readiness::Ready
    }

    /// Writes captions for photos that have none, as soon as there's the model. If
    /// that's what it's doing for all of these, it stops. Returns how many are to
    /// come.
    pub fn describe_in_words(&self, photos: &[u32]) -> u32 {
        let count = self.shared.captions.toggle(photos);
        (self.shared.changed)();
        count
    }

    /// Writes a caption for the photo that the user is looking at, if there's none
    /// and there is a model.
    pub fn describe_soon(&self, photo: Option<u32>) {
        self.shared.captions.look_at(photo);
    }

    /// Makes photos larger, as soon as there's the model. Videos stay as they are, and so
    /// does what already is like that. Returns how many are to come.
    pub fn upscale(&self, photos: &[u32], how: Upscaler) -> u32 {
        let videos = self.shared.columns.read().unwrap().videos.clone();
        let photos = photos.iter().copied().filter(|p| !videos.contains_key(p));
        let count = self.shared.upscales.ask(&photos.collect::<Vec<_>>(), how);
        (self.shared.changed)();
        count
    }

    /// The larger version of a photo, if there's one.
    pub fn upscaled(&self, photo: u32) -> Option<Upscaled> {
        self.shared.upscales.of(photo)
    }

    /// Whether any of these is about to become larger.
    pub fn is_upscaling(&self, photos: &[u32]) -> bool {
        self.shared.upscales.is_coming(photos)
    }

    /// Whether any photo is about to become larger.
    pub fn is_any_upscaling(&self) -> bool {
        self.is_ready(Model::Upscalers) && self.shared.upscales.is_busy()
    }

    pub fn stop_upscaling(&self, photos: &[u32]) {
        self.shared.upscales.stop(photos);
        (self.shared.changed)();
    }

    /// Goes back to what photos have by themselves. What was made of them is deleted, and
    /// can be made again.
    pub fn downscale(&self, photos: &[u32]) {
        self.shared.upscales.forget(photos);
        (self.shared.changed)();
    }

    /// Photos that have become larger or smaller since the last call, and their sizes.
    pub fn take_resized(&self) -> Vec<(u32, (u32, u32))> {
        self.shared.upscales.take_resized()
    }

    /// Shows only the best of several shots of the same thing that were all taken
    /// within this time, or everything. The first time, it takes a while until all
    /// of them are found. After that, another time only takes a moment.
    pub fn fold(&self, within: Option<Duration>) {
        self.shared.stacks.turn(within);
        self.shared.rebuild_now(|wish| {
            wish.fold = within.is_some();
            wish.unfolded.clear();
        });
    }

    /// Whether lists begin with what happened first, or with the newest photos.
    pub fn begin_with_oldest(&self, oldest_first: bool) {
        self.shared
            .rebuild_now(|wish| wish.oldest_first = oldest_first);
    }

    /// Shows all of the stack a photo is in, or only its best again.
    pub fn unfold(&self, photo: u32, unfold: bool) {
        let photos = self.stack_of(photo);
        self.shared.rebuild_now(|wish| {
            if unfold {
                wish.unfolded.insert(photo);
            } else {
                photos.iter().for_each(|p| _ = wish.unfolded.remove(p));
            }
        });
    }

    /// Whether that's how the stack of a photo is shown, or will be in a moment.
    pub fn is_unfolded(&self, photo: u32) -> bool {
        let photos = self.stack_of(photo);
        let wish = &self.shared.rebuild.0.lock().unwrap().wish;
        photos.iter().any(|photo| wish.unfolded.contains(photo))
    }

    /// All photos of the stack a photo is in, or just that one.
    pub fn stack_of(&self, photo: u32) -> Vec<u32> {
        let stacks = self.shared.stacks.all();
        match stacks.get(photo as usize).copied().flatten() {
            Some(stack) => {
                let same = (0..).zip(stacks.iter()).filter(|(_, s)| **s == Some(stack));
                same.map(|(photo, _)| photo).collect()
            }
            None => vec![photo],
        }
    }

    /// Which photos are shown, or will be in a moment.
    pub fn filter(&self) -> Filter {
        self.shared.rebuild.0.lock().unwrap().wish.filter
    }

    /// Shows only some of the photos, in every source.
    pub fn set_filter(&self, filter: Filter) {
        self.shared.rebuild_now(|wish| wish.filter = filter);
    }

    /// What the user thinks of each photo, and whether it's edited.
    pub fn marks(&self) -> &Arc<Marks> {
        &self.shared.marks
    }

    /// Changes stars and flags, for all versions of a shot. [`marks`](Self::marks)
    /// knows at once.
    pub fn set_marks(&self, marks: Vec<(u32, Mark)>) {
        let marks = self.for_all_versions(marks);
        for (photo, mark) in &marks {
            self.shared.marks.set(*photo, *mark);
        }
        let photos: Vec<u32> = marks.iter().map(|mark| mark.0).collect();
        let _ = self.edits.send(edits::Message::Mark(marks));
        self.shared.refilter(&photos);
    }

    /// Finds out which photos could go, for another thread. The first time, it
    /// begins to look at those that the search is about, and `look` in the status
    /// says how far that is. After that, there's more to find.
    pub fn reviewer(&self) -> impl Fn(&Scope, Search) -> Result<Review> + Send + Sync + 'static {
        let (shared, saved) = (self.shared.clone(), self.saved());
        move |scope, search| {
            saved();
            shared.review(scope, search)
        }
    }

    /// Tells what there is to look back at on a day, from another thread.
    pub fn look_back(&self) -> impl Fn(i32) -> Result<LookBack> + Send + 'static {
        let shared = self.shared.clone();
        move |day| shared.look_back(day)
    }

    /// Never suggests again that some photos could go, or takes that back.
    pub fn spare(&self, photos: Vec<u32>, spare: bool) {
        let _ = self.edits.send(edits::Message::Spare(photos, spare));
    }

    /// Gets previews of photos that aren't on screen, so that Pica can look at
    /// them. Those that were asked for before, and aren't there yet, are left out.
    pub fn fetch(&self, photos: &[u32]) {
        self.shared.sharpener.ask(photos);
        self.shared.status.lock().unwrap().fetch = None;
    }

    /// Finds albums there could be, for another thread. More is to come as with
    /// [`reviewer`](Self::reviewer).
    pub fn idea_finder(&self) -> impl Fn(&Scope) -> Result<Ideas> + Send + Sync + 'static {
        let (shared, saved) = (self.shared.clone(), self.saved());
        move |scope| {
            saved();
            shared.ideas(scope)
        }
    }

    /// Chooses the best photos of an idea again, for another thread.
    pub fn chooser(&self) -> impl Fn(&Idea) -> Result<Idea> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |idea| shared.choose_again(idea)
    }

    /// What [`Filter::auto`] is about, now or in a moment.
    pub fn scope(&self) -> Scope {
        Scope::of(&self.shared.rebuild.0.lock().unwrap().wish)
    }

    /// Finds out which photos Pica would pick and which it would reject, for another
    /// thread. More is to come as with [`reviewer`](Self::reviewer).
    pub fn adviser(&self) -> impl Fn(&Scope, Search) -> Result<Advice> + Send + Sync + 'static {
        let (shared, saved) = (self.shared.clone(), self.saved());
        move |scope, search| {
            saved();
            shared.advise(scope, search)
        }
    }

    /// Goes by this from now on. Until somebody says so, [`Filter::auto`] goes by what
    /// was known when it was set.
    pub fn follow_advice(&self, advice: Arc<Advice>) {
        let is_shown = advice.scope == self.scope() && self.filter().auto.is_some();
        *self.shared.advice.lock().unwrap() = Some(advice);
        if is_shown {
            self.shared.rebuild_now(|_| {});
        }
    }

    /// Looks at some photos before anybody asks what to do with them. Those without a
    /// preview have to wait until they have one.
    pub fn look_ahead(&self, photos: &[u32]) {
        self.shared.stacks.start();
        self.shared.glances.start_with(photos);
    }

    /// Adds the other photos of the stacks that some of these stand for, unless those
    /// are hidden.
    pub fn with_stacks(&self, photos: &[u32], folded: &[u32]) -> Vec<u32> {
        let stacks = self.shared.stacks.all();
        let stack = |photo: &u32| stacks.get(*photo as usize).copied().flatten();
        let folded: HashSet<_> = folded.iter().filter_map(stack).collect();
        let columns = self.shared.columns.read().unwrap();
        let others = (0..).zip(stacks.iter()).filter(|(photo, stack)| {
            let is_shown = columns.shown.get(*photo as usize).copied().unwrap_or(false);
            is_shown && stack.is_some_and(|stack| folded.contains(&stack))
        });
        let mut all: Vec<u32> = others.map(|(photo, _)| photo).collect();
        all.extend(photos);
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Never suggests an album again, or takes that back.
    pub fn decline(&self, idea: &Idea, decline: bool) {
        let _ = self.edits.send(edits::Message::Decline(idea.span, decline));
    }

    /// Finds files that are on a drive more than once, for another thread: all but
    /// one copy of each of these photos in a source, in the library, or anywhere.
    pub fn extra_finder(
        &self,
    ) -> impl Fn(Option<i64>, &[u32]) -> Result<Rejects> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |source, photos| trash::collect_extra(&shared, source, photos)
    }

    /// Finds what's rejected in a source, or in the library, for another thread.
    pub fn rejects(&self) -> impl Fn(Option<i64>) -> Result<Rejects> + Send + 'static {
        let shared = self.shared.clone();
        move |source| trash::collect(&shared, source)
    }

    /// Moves rejected photos to the Trash, for another thread. Returns the files
    /// that are there now.
    pub fn trasher(&self) -> impl FnOnce(Rejects) -> Vec<Trashed> + Send + 'static {
        let shared = self.shared.clone();
        move |rejects| trash::put(&shared, &rejects)
    }

    /// Takes files out of the Trash again, for another thread. Returns how many
    /// are back.
    pub fn restorer(&self) -> impl FnOnce(&[Trashed]) -> u32 + Send + 'static {
        let (shared, import) = (self.shared.clone(), self.import.clone());
        move |files| trash::put_back(&shared, &import, files)
    }

    /// Every way to connect to a cloud library.
    pub fn doors(&self) -> impl Iterator<Item = Door> {
        self.shared.services.iter().map(|service| Door {
            id: service.door(),
            service: service.id(),
            name: service.name(),
        })
    }

    /// Shows what's in a cloud library, or looks again after trouble. If the user
    /// has to sign in first, `sign_in` in the status says where.
    pub fn connect(&self, door: &str) {
        self.tell_cloud(door, cloud::Message::Connect { asked: true });
    }

    /// Goes on with what the user copied after signing in.
    pub fn sign_in(&self, door: &str, code: String) {
        self.tell_cloud(door, cloud::Message::SignIn(code.into()));
    }

    /// The user doesn't want to sign in after all.
    pub fn cancel_sign_in(&self) {
        self.shared.status.lock().unwrap().sign_in = None;
        (self.shared.changed)();
    }

    fn tell_cloud(&self, door: &str, message: cloud::Message) {
        let mut services = self.shared.services.iter().zip(&self.clouds);
        if let Some((_, inbox)) = services.find(|(service, _)| service.door() == door) {
            self.shared.ask();
            let _ = inbox.send(message);
        }
    }

    /// Saves originals from the cloud in a folder, which joins the library. That
    /// folder is `downloads` in the status from then on.
    pub fn download(&self, photos: Vec<u32>, to: &Path) {
        if let Some(transfers) = &self.transfers {
            let to = to.to_owned();
            let _ = transfers.send(transfers::Order::Download { photos, to });
        }
    }

    /// Adds originals to a cloud library, also from another one. What came of it
    /// is in [`take_done`](Self::take_done), as for the next two.
    pub fn upload(&self, photos: Vec<u32>, source: i64) {
        if let Some(transfers) = &self.transfers {
            let _ = transfers.send(transfers::Order::Upload { photos, source });
        }
    }

    /// Does something to photos in one cloud library. Copies elsewhere stay as
    /// they are. For [`OWN`], it can only be about one of Pica's own albums.
    pub fn change(&self, source: i64, change: Change, photos: Vec<u32>) {
        self.request(source, photos, What::Change(change), false);
    }

    /// Does the same to undo something, or to do it again.
    pub fn change_again(&self, source: i64, change: Change, photos: Vec<u32>) {
        self.request(source, photos, What::Change(change), true);
    }

    /// Makes an album in a cloud library, or in Pica for [`OWN`], with these
    /// photos in it.
    pub fn new_album(&self, source: i64, name: &str, photos: Vec<u32>) {
        self.request(source, photos, What::NewAlbum(name.to_owned()), false);
    }

    /// Calls one of Pica's own albums something else. `again` if that undoes something.
    pub fn rename_album(&self, album: i64, name: &str, again: bool) {
        self.request(OWN, Vec::new(), What::Rename(album, name.to_owned()), again);
    }

    /// Removes some of Pica's own albums, or brings them back. Their photos stay where
    /// they are. What's removed can only come back until Pica quits.
    pub fn remove_albums(&self, albums: Vec<i64>, remove: bool, again: bool) {
        self.request(OWN, Vec::new(), What::Remove(albums, remove), again);
    }

    /// Makes a link that shows these photos in a cloud library to anyone who has it. At
    /// most [`MOST_LINKED`](crate::MOST_LINKED), and all of them have to be there.
    pub fn share(&self, source: i64, photos: Vec<u32>) {
        self.request(source, photos, What::Share, false);
    }

    /// Has links show nothing any more, or the same photos again. `again` if that undoes
    /// something, or does it again.
    pub fn set_shared(&self, source: i64, links: Vec<i64>, on: bool, again: bool) {
        self.request(source, Vec::new(), What::SetShared(links, on), again);
    }

    /// Finds out which links there can be to some photos, for another thread. The
    /// source is the one that the user is looking at.
    pub fn linker(&self) -> impl Fn(&[u32], Option<i64>) -> Result<Linkable> + Send + 'static {
        let shared = self.shared.clone();
        move |photos, source| links::linkable(&shared, photos, source)
    }

    /// Where the user sees photos in a browser, once they're signed in there. Also for
    /// another thread, and without those that are in no cloud library.
    pub fn pages(&self) -> impl Fn(&[u32], Option<i64>) -> Result<Vec<String>> + Send + 'static {
        let shared = self.shared.clone();
        move |photos, source| links::pages(&shared, photos, source)
    }

    /// The links that show any of these photos to anyone, by the cloud library they're
    /// in. Also for another thread.
    pub fn open_links(&self) -> impl Fn(&[u32]) -> Result<links::BySource> + Send + 'static {
        let shared = self.shared.clone();
        move |photos| links::open(&shared, photos)
    }

    fn request(&self, source: i64, photos: Vec<u32>, what: What, again: bool) {
        if let Some(changes) = &self.changes {
            self.shared.wanted.fetch_add(1, Ordering::Relaxed);
            let _ = changes.send(Request {
                source,
                photos,
                what,
                again,
            });
        }
    }

    /// Where a collage was saved, if that happened since the last call.
    pub fn take_made(&self) -> Option<PathBuf> {
        self.shared.made.lock().unwrap().take()
    }

    /// Whether something the user asked for in an album or a cloud library isn't done
    /// yet, or nobody has heard that it is.
    pub fn is_changing(&self) -> bool {
        let waits = self.shared.wanted.load(Ordering::Acquire) > 0;
        waits || !self.shared.done.lock().unwrap().is_empty()
    }

    /// What was done to cloud libraries since the last call.
    pub fn take_done(&self) -> Vec<Done> {
        std::mem::take(&mut self.shared.done.lock().unwrap())
    }

    /// Finds out whether something was done to all of these photos in a cloud
    /// library before, for another thread. Albums aren't looked at.
    pub fn already(&self) -> impl Fn(i64, &Change, &[u32]) -> Result<bool> + Send + 'static {
        let shared = self.shared.clone();
        move |source, change, photos| {
            let reader = shared.reader.lock().unwrap();
            let sources = reader.sources()?;
            let source = sources.iter().find(|s| s.id == source);
            let volume = source.context("This library was closed")?.volume;
            for &photo in photos {
                if !reader.is_already(volume, change, photo)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }

    /// Asks a cloud library what it sees in a photo, for another thread. None if
    /// the photo isn't in one that can be reached.
    pub fn observer(&self) -> impl Fn(u32) -> Result<Option<About>> + Send + 'static {
        let shared = self.shared.clone();
        move |photo| {
            let nodes = shared.reader.lock().unwrap().nodes(photo)?;
            let online = shared.online.read().unwrap().clone();
            let mut found = nodes.into_iter().filter_map(|(volume, node, _)| {
                let Reach::Cloud(service) = online.get(&volume)? else {
                    return None;
                };
                Some((shared.services[*service].clone(), node))
            });
            let Some((service, node)) = found.next() else {
                return Ok(None);
            };
            Ok(Some(service.about(&node)?))
        }
    }

    /// Lists the user's albums in a cloud library, or for [`OWN`] those of Pica
    /// itself, for another thread.
    pub fn albums(&self) -> impl Fn(i64) -> Result<Vec<catalog::Album>> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |source| {
            let reader = shared.reader.lock().unwrap();
            let mut albums = match source {
                // One that's empty is as good as gone.
                OWN => reader
                    .own_albums()?
                    .into_iter()
                    .filter(|a| a.photos > 0)
                    .collect(),
                source => {
                    let sources = reader.sources()?;
                    let source = sources.iter().find(|s| s.id == source);
                    reader.albums(source.context("This library was closed")?.volume)?
                }
            };
            albums.retain(|album| album.kind == Kind::Album);
            albums.sort_by_cached_key(|album| album.name.to_lowercase());
            Ok(albums)
        }
    }

    /// All versions of the shot in a photo: the same picture in different bytes.
    pub fn versions(&self, photo: u32) -> Vec<u32> {
        self.shared.versions.groups().all(photo)
    }

    fn for_all_versions<T: Clone>(&self, changes: Vec<(u32, T)>) -> Vec<(u32, T)> {
        let groups = self.shared.versions.groups();
        if groups.is_empty() {
            return changes;
        }
        let all = |(photo, change): (u32, T)| {
            let all = groups.all(photo).into_iter();
            all.map(move |photo| (photo, change.clone()))
        };
        changes.into_iter().flat_map(all).collect()
    }

    /// Says that photos are the same shot, or that the first isn't the same as the
    /// others. This always counts for more than what was found out.
    pub fn link(&self, photos: &[u32], same: bool) {
        let mut twins = Vec::new();
        for (i, &photo) in photos.iter().enumerate() {
            let others = photos[i + 1..].iter().filter(|other| **other != photo);
            twins.extend(others.map(|&other| Twin {
                photo,
                other,
                same,
                why: Why::Told,
            }));
            if !same {
                break;
            }
        }
        let _ = self.edits.send(edits::Message::Link(twins));
    }

    /// What was done to a photo, if anything.
    pub fn edit(&self, photo: u32) -> Option<Arc<Edit>> {
        self.shared.edit(photo)
    }

    /// Changes what is done to photos. [`edit`](Self::edit) knows at once;
    /// saving and new thumbnails follow. All versions of a shot get the same.
    /// Originals are never touched, and videos stay as they are.
    pub fn set_edits(&self, edits: Vec<(u32, Edit)>) {
        let edits = edits.into_iter();
        let edits = edits.filter(|(photo, _)| self.video(*photo).is_none());
        let edits = edits.map(|(photo, edit)| (photo, Arc::new(edit)));
        let edits = self.for_all_versions(edits.collect());
        let mut all = self.shared.edits.write().unwrap();
        let mut reshaped = false;
        for (photo, edit) in &edits {
            let before = if edit.is_default() {
                all.remove(photo)
            } else {
                all.insert(*photo, edit.clone())
            };
            reshaped |= edit.frame != before.map(|edit| edit.frame).unwrap_or_default();
            self.shared.marks.set_edited(*photo, !edit.is_default());
        }
        drop(all);
        if reshaped {
            self.shared.rebuild_now(|_| {});
        } else {
            let photos: Vec<u32> = edits.iter().map(|edit| edit.0).collect();
            self.shared.refilter(&photos);
        }
        let _ = self.edits.send(edits::Message::Save(edits));
    }

    /// Waits until all edits and statistics are saved, for quitting.
    pub fn flush(&self) {
        self.saved()();
    }

    /// The same for another thread, so that what it reads has all of the user's
    /// decisions in it.
    fn saved(&self) -> impl Fn() + Send + Sync + 'static {
        let edits = self.edits.clone();
        move || {
            let (send, done) = channel();
            if edits.send(edits::Message::Flush(send)).is_ok() {
                let _ = done.recv_timeout(Duration::from_secs(5));
            }
        }
    }

    /// Opens photos without their edits, for another thread: just the thumbnail,
    /// or the original with its longest side limited.
    pub fn opener(&self) -> impl Fn(u32, Option<u32>) -> Result<Opened> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo, longest| shared.open_photo(photo, longest)
    }

    /// Makes small pictures of what a photo would look like with other edits,
    /// for another thread. They fit in a square of this size.
    pub fn previewer(
        &self,
    ) -> impl Fn(u32, &[Edit], u32) -> Result<Vec<Pixels>> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo, edits, longest| {
            let small = edits::small(&shared, photo)?;
            let developer = shared.darkroom.developer()?;
            let original = shared.load(&developer, photo, &small, edits)?;
            let develop = |edit: &Edit| {
                let size = edit.frame.size((small.width, small.height));
                developer.develop(&original, edit, edits::shrink(size, None, longest))
            };
            edits.iter().map(develop).collect()
        }
    }

    /// Finds out what would improve a photo, for another thread. There's nothing if it
    /// can't be opened.
    pub fn examiner(&self) -> impl Fn(u32) -> Option<Remedy> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo| Remedy::of(&edits::small(&shared, photo).ok()?)
    }

    /// Improves photos, for another thread, or puts them back if that was done to all
    /// of them. Leaves out photos that can't be opened.
    pub fn enhancer(&self) -> impl Fn(&[u32], &[Fix]) -> Improved + Send + Sync + 'static {
        let (shared, examine) = (self.shared.clone(), self.examiner());
        move |photos, fixes| {
            let look = |&photo: &u32| {
                let remedy = examine(photo)?;
                let edit = shared.edit(photo).map(|e| (*e).clone()).unwrap_or_default();
                Some((photo, remedy, edit))
            };
            let all: Vec<_> = photos.par_iter().filter_map(look).collect();
            let on = all
                .par_iter()
                .any(|(_, remedy, edit)| remedy.is_open(fixes, edit));
            let switch = |(photo, remedy, mut edit): (u32, Remedy, Edit)| {
                remedy.switch(fixes, on, &mut edit);
                (photo, edit)
            };
            (all.into_par_iter().map(switch).collect(), on)
        }
    }

    /// Finds shots of the same thing around a photo in a list, for another
    /// thread. The photo itself is one of them.
    pub fn finder(&self) -> impl Fn(u32, &[u32]) -> Vec<u32> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo, list| {
            let Some(at) = list.iter().position(|p| *p == photo) else {
                return vec![photo];
            };
            // No more than this can matter.
            let first = at.saturating_sub(100);
            let list = &list[first..list.len().min(at + 100)];
            let at = at - first;
            let taken: Vec<i64> = {
                let columns = shared.columns.read().unwrap();
                let taken = |photo: &u32| columns.taken.get(*photo as usize).copied();
                list.iter().map(|p| taken(p).unwrap_or(0)).collect()
            };
            let near = similar::nearby(at, &taken);
            let sketch = |&photo: &u32| Some(Sketch::new(&edits::small(&shared, photo).ok()?));
            let sketches: Vec<_> = list[near.clone()].par_iter().map(sketch).collect();
            let found = similar::alike(at - near.start, &sketches);
            found.into_iter().map(|i| list[near.start + i]).collect()
        }
    }

    /// What the user chose, once the library is ready. Nothing if they never did.
    pub fn setting(&self, name: &str) -> Option<String> {
        self.shared.settings.read().unwrap().get(name).cloned()
    }

    /// Remembers a choice. [`setting`](Self::setting) knows at once.
    pub fn set_setting(&self, name: &str, value: &str) {
        let (name, value) = (name.to_owned(), value.to_owned());
        let mut settings = self.shared.settings.write().unwrap();
        settings.insert(name.clone(), value.clone());
        let _ = self.edits.send(edits::Message::Setting(name, value));
    }

    /// Photos that the user has put together from anywhere, in that order. Some can be
    /// out of sight.
    pub fn tray(&self) -> Vec<u32> {
        self.shared.tray()
    }

    pub fn set_tray(&self, photos: &[u32]) {
        let photos = serde_json::to_string(photos).expect("numbers are fine");
        self.set_setting(TRAY, &photos);
    }

    /// Leaves out photos that are hidden, in a trash, or nowhere any more.
    pub fn in_sight(&self, photos: &[u32]) -> Vec<u32> {
        let columns = self.shared.columns.read().unwrap();
        let is_shown = |photo: &u32| columns.shown.get(*photo as usize) == Some(&true);
        photos.iter().copied().filter(is_shown).collect()
    }

    /// Presets the user made, by name.
    pub fn looks(&self) -> Vec<Preset> {
        self.shared.looks.read().unwrap().clone()
    }

    /// Keeps a preset, in place of one with the same name.
    pub fn save_look(&self, look: Preset) {
        let mut looks = self.shared.looks.write().unwrap();
        looks.retain(|l| l.name != look.name);
        let at = looks.partition_point(|l| l.name.to_lowercase() < look.name.to_lowercase());
        looks.insert(at, look.clone());
        let _ = self.edits.send(edits::Message::SaveLook(look));
    }

    /// Photos that use it stay as they are.
    pub fn delete_look(&self, name: &str) {
        self.shared
            .looks
            .write()
            .unwrap()
            .retain(|l| l.name != name);
        let _ = self.edits.send(edits::Message::DeleteLook(name.to_owned()));
    }

    /// Saves photos with their edits as new files. Never replaces a file.
    pub fn export(&self, photos: Vec<u32>, folder: &Path, recipe: Recipe) {
        self.order(export::What::Photos { photos, recipe }, folder);
    }

    /// Makes files like those from exporting, for the clipboard. See
    /// [`take_copied`](Self::take_copied).
    pub fn copy(&self, photos: Vec<u32>, recipe: Recipe) {
        self.order(export::What::Copies { photos, recipe }, &self.shared.dir);
    }

    /// Photos to put on the clipboard, if they have become ready since the last call.
    pub fn take_copied(&self) -> Option<Copied> {
        self.shared.copied.lock().unwrap().take()
    }

    /// Saves one picture of several photos as a new JPEG file. The photos stay as
    /// they are.
    pub fn make_collage(&self, collage: Collage, folder: &Path) {
        self.order(export::What::Collage(collage), folder);
    }

    fn order(&self, what: export::What, folder: &Path) {
        if let Some(export) = &self.export {
            let folder = folder.to_owned();
            let _ = export.send(Order { what, folder });
        }
    }

    /// Tells the user something that has to stay until they've read it.
    pub fn warn(&self, words: String) {
        self.warner()(words);
    }

    /// [Warns](Self::warn) from another thread.
    pub fn warner(&self) -> impl Fn(String) + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |words| {
            let line = Line::new(Topic::Problem, "Pica", words.clone());
            shared.stats.log.add(line);
            shared.status.lock().unwrap().error = Some(words);
            (shared.changed)();
        }
    }

    pub fn dismiss_error(&self) {
        self.shared.status.lock().unwrap().error = None;
    }

    /// Says which photos are waiting on screen, most wanted first.
    pub fn sharpen(&self, photos: &[u32]) {
        self.shared.sharpener.want(photos);
    }

    /// Whether thumbnails are being made.
    pub fn is_sharpening(&self) -> bool {
        self.shared.sharpener.is_busy()
    }

    /// Looks a photo up. Reads from disk, so not for the UI thread.
    pub fn describe(&self, photo: u32) -> Result<Description> {
        self.describer()(photo)
    }

    /// Finds every list that a photo is in, on another thread.
    pub fn home_finder(&self) -> impl Fn(u32) -> Result<Vec<Home>> + Send + 'static {
        let shared = self.shared.clone();
        move |photo| homes::find(&shared, photo)
    }

    /// Tells what a slideshow has to know about a photo, on another thread.
    pub fn teller(&self) -> impl Fn(u32) -> Told + Send + 'static {
        let shared = self.shared.clone();
        move |photo| {
            let edit = shared.edit(photo).as_deref().cloned();
            let edit = edit.unwrap_or_default();
            let columns = shared.columns.read().unwrap();
            let own = columns.shapes.get(photo as usize).copied();
            Told {
                shape: framed(&edit, own.unwrap_or(0.0)),
                edit,
                taken: columns.taken.get(photo as usize).copied(),
                seconds: columns.videos.get(&photo).map(|seconds| *seconds as f64),
            }
        }
    }

    /// When a photo was taken, in milliseconds since 1970 by the clock there.
    pub fn taken(&self, photo: u32) -> Option<i64> {
        let columns = self.shared.columns.read().unwrap();
        columns.taken.get(photo as usize).copied()
    }

    /// Width for each unit of height, as a photo is seen with its crop. Zero if
    /// nobody knows that yet.
    pub fn shape(&self, photo: u32) -> f32 {
        let own = self.shared.columns.read().unwrap();
        let own = own.shapes.get(photo as usize).copied().unwrap_or(0.0);
        let edit = self.shared.edit(photo);
        edit.map_or(own, |edit| framed(&edit, own))
    }

    /// How long it is in seconds, if it's a video. Zero if that's not known.
    pub fn video(&self, photo: u32) -> Option<f32> {
        let columns = self.shared.columns.read().unwrap();
        columns.videos.get(&photo).copied()
    }

    /// Says whether a photo is a Live Photo, for another thread. That may have to look at
    /// its file.
    pub fn mover(&self) -> impl Fn(u32) -> bool + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo| transfers::moves(&shared, photo).unwrap_or(false)
    }

    /// Gets a video or the moving part of a Live Photo ready to be played, for another
    /// thread. One that's only in the cloud comes from there first, and doesn't stay for
    /// long.
    pub fn projector(&self) -> impl Fn(u32, &Journey) -> Result<Clip> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo, journey| {
            let original = transfers::moving(&shared, photo, journey)?;
            Clip::open(&original.file, original.on_the_way)
        }
    }

    /// Gets the file of a video for another app, on another thread. One that's only in the
    /// cloud comes from there first, and stays for as long as somebody has what this returns.
    pub fn lender(&self) -> impl Fn(u32, &Journey) -> Result<Original> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo, journey| transfers::lend(&shared, photo, journey)
    }

    /// Removes what came from the cloud only to be watched, because Pica quits.
    pub fn leave_no_videos(&self) {
        self.shared.closeups.forget_videos();
        // One that's still on may be there, too.
        let _ = std::fs::remove_dir_all(self.shared.dir.join(transfers::ON_THE_WAY));
    }

    /// Finds what a photo is of, looking at its thumbnail, on another thread.
    pub fn subject_finder(&self) -> impl Fn(u32) -> Result<Option<Subject>> + Send + 'static {
        let shared = self.shared.clone();
        move |photo| {
            let faces = match HAS_VISION {
                true => Vec::new(),
                false => shared.faces_shown(photo),
            };
            subject::find(&shared.thumbs.read(photo)?, &faces)
        }
    }

    /// For finding out how near everything in a photo is, as it looks with its edit, which
    /// needs [`Model::Depth`]. The model stays open for as long as this is kept.
    pub fn gauge(&self) -> impl Fn(u32) -> Result<Depth> + Send + Sync + 'static {
        let (shared, gauge) = (self.shared.clone(), Mutex::new(None));
        move |photo| {
            let thumb = open_thumb(&shared.thumbs.read(photo)?)?;
            let mut gauge = gauge.lock().unwrap();
            let gauge = match &mut *gauge {
                Some(gauge) => gauge,
                none => none.insert(Gauge::open(&shared.models.folder, THREADS)?),
            };
            gauge.measure(&thumb)
        }
    }

    /// Finds out how near everything in a photo is before any edit, for those that blur
    /// what isn't in focus, on another thread. It's kept from then on. None without
    /// [`Model::Depth`].
    pub fn sounder(&self) -> impl Fn(u32) -> Result<Option<Arc<Scene>>> + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |photo| shared.scene(photo)
    }

    /// Collages that can be gone on with, the one that was changed last first. Those
    /// with a photo that's hidden aren't mentioned otherwise.
    pub fn drafts(&self, with_hidden: bool) -> Vec<Arc<Draft>> {
        drafts::seen(&self.shared, with_hidden)
    }

    /// Keeps a collage as it is now. If it's known already, it still has the file it
    /// was saved as, and its small picture.
    pub fn keep_draft(&self, draft: Draft) {
        let draft = self.shared.drafts.keep(draft);
        let _ = self.edits.send(edits::Message::KeepDraft(draft));
    }

    /// Forgets one. Its photos, and what it was saved as, stay where they are.
    pub fn drop_draft(&self, id: i64) {
        self.shared.drafts.forget(id);
        let _ = self.edits.send(edits::Message::DropDraft(id));
    }

    /// Makes a small picture of one that's kept.
    pub fn draw_draft(&self, id: i64, collage: Collage) {
        self.shared.drafts.begin();
        self.order(export::What::Preview(collage, id), &self.shared.dir);
    }

    /// Whether some of those pictures are still missing.
    pub fn is_drawing(&self) -> bool {
        self.shared.drafts.is_drawing()
    }

    /// The folder that all of it is in.
    pub fn dir(&self) -> &Path {
        &self.shared.dir
    }

    /// Tells the color of a photo at a place in it, on another thread. The place is
    /// from 0 to 1 across and down, and the photo as it is with its edit.
    pub fn color_finder(&self) -> impl Fn(u32, (f64, f64)) -> Result<[u8; 3]> + Send + 'static {
        let shared = self.shared.clone();
        move |photo, at| {
            let mut pixels = edits::small(&shared, photo)?;
            if let Some(edit) = shared.edit(photo) {
                pixels = edits::develop_small(&shared, photo, pixels, &edit)?;
            }
            Ok(color_at(&pixels, at))
        }
    }

    /// [`describe`](Self::describe), for taking to another thread.
    pub fn describer(&self) -> impl Fn(u32) -> Result<Description> + Send + 'static {
        let shared = self.shared.clone();
        move |photo| {
            let online: HashMap<i64, Reach> = shared.online.read().unwrap().clone();
            let reader = shared.reader.lock().unwrap();
            let describe = |photo: u32| -> Result<Description> {
                // A copy on a drive says more than one in the cloud.
                let mut found = reader.describe(photo, |volume| match online.get(&volume) {
                    Some(Reach::Mounted(_)) => 2,
                    Some(Reach::Cloud(_)) => 1,
                    None => 0,
                })?;
                found.things = shared.sight.things(photo);
                found.faces = shared.faces.in_photo(photo);
                for copy in &mut found.copies {
                    if let Some(Reach::Mounted(mount)) = online.get(&copy.volume) {
                        copy.location = Some(volumes::place(mount, &copy.path));
                    }
                }
                Ok(found)
            };
            let mut found = describe(photo)?;
            found.guess = {
                let columns = shared.columns.read().unwrap();
                let guess = shared.whereabouts.get(&columns).spot(photo);
                guess.map(|(latitude, longitude)| (latitude as f64, longitude as f64))
            };
            for other in shared.versions.groups().all(photo) {
                if other != photo {
                    found
                        .others
                        .extend(describe(other).map(|found| (other, found)));
                }
            }
            if found.position().is_some() {
                found.guess = None;
            }
            Ok(found)
        }
    }

    /// Where the UI takes note of what it has timed.
    pub fn stats(&self) -> &Arc<Stats> {
        &self.shared.stats
    }

    /// Tells what was timed, for another thread.
    pub fn reporter(&self) -> impl Fn(Since) -> Result<Report> + Send + use<> {
        let shared = self.shared.clone();
        move |since| shared.stats.report(&shared, since)
    }

    /// Files that couldn't be read, and why. Reads from disk.
    pub fn problems(&self) -> Result<Vec<(String, String)>> {
        self.shared.reader.lock().unwrap().problems()
    }
}

struct Inboxes {
    import: Receiver<Message>,
    clouds: Vec<Receiver<cloud::Message>>,
    transfers: Receiver<transfers::Order>,
    changes: Receiver<Request>,
    edits: Receiver<edits::Message>,
    export: Receiver<Order>,
}

impl Drop for Library {
    fn drop(&mut self) {
        self.shared.close();
        let _ = self.import.send(Message::Quit);
        for cloud in &self.clouds {
            let _ = cloud.send(cloud::Message::Quit);
        }
        self.transfers = None;
        self.changes = None;
        // Everything sent before this is still saved.
        let _ = self.edits.send(edits::Message::Quit);
        self.export = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.leave_no_videos();
    }
}

impl Shared {
    /// Says that something is on its way to importing or a cloud library.
    pub fn ask(&self) {
        self.asked.fetch_add(1, Ordering::Relaxed);
    }

    /// It's done, or has a status of its own by now.
    pub fn took_up(&self) {
        self.asked.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn closing(&self) -> bool {
        self.closing.load(Ordering::Relaxed)
    }

    fn close(&self) {
        self.closing.store(true, Ordering::Relaxed);
        self.sharpener.wake();
        self.stacks.wake();
        self.glances.wake();
        self.sight.lookout.wake();
        self.faces.lookout.wake();
        self.captions.wake();
        self.upscales.wake();
        self.models.close();
        self.versions.wake();
        self.rebuild_view();
        self.services.iter().for_each(|service| service.stop());
    }

    /// Tells the user about something that went wrong.
    pub fn report(&self, error: &anyhow::Error) {
        if !self.closing() {
            let why = format!("{error:#}");
            self.stats
                .log
                .add(Line::new(Topic::Problem, "Pica", why.clone()));
            self.status.lock().unwrap().error = Some(why);
            (self.changed)();
        }
    }

    fn run(&self, import: Sender<Message>, inboxes: Inboxes) -> Result<()> {
        let ((facts, thumbs), edits, stale) = {
            let catalog = self.catalog.lock().unwrap();
            for (photo, mark) in catalog.marks()? {
                self.marks.set(photo, mark);
            }
            *self.looks.write().unwrap() = catalog.looks()?;
            *self.settings.write().unwrap() = catalog.settings()?;
            self.stacks.load(catalog.likenesses()?);
            self.glances.load(&catalog)?;
            self.versions.load(&catalog)?;
            self.drafts.load(&catalog)?;
            catalog.forget_nobody()?;
            self.faces.load(&catalog)?;
            (catalog.facts()?, catalog.edits()?, catalog.stale()?)
        };
        let edits = edits
            .into_iter()
            .map(|(photo, edit)| (photo, Arc::new(edit)))
            .inspect(|(photo, _)| self.marks.set_edited(*photo, true));
        self.edits.write().unwrap().extend(edits);
        self.sharpener.develop(&stale);
        self.thumbs.set_all(thumbs);
        let empty = facts.is_empty();
        *self.columns.write().unwrap() = Columns::new(facts);
        self.look_for_models();
        let wish = self.rebuild.0.lock().unwrap().wish.clone();
        self.publish_view(&wish)?;
        {
            let mut status = self.status.lock().unwrap();
            (status.ready, status.was_empty) = (true, empty);
        }
        (self.changed)();
        thread::scope(|scope| {
            scope.spawn(|| self.keep_view_fresh());
            for _ in 0..sharpen::THREADS {
                scope.spawn(|| sharpen::work(self));
            }
            let to_import = import.clone();
            scope.spawn(|| crate::stacks::run(self));
            scope.spawn(|| glances::run(self));
            scope.spawn(|| sight::run(self));
            scope.spawn(|| faces::run(self));
            scope.spawn(|| captions::run(self));
            scope.spawn(|| upscale::run(self));
            scope.spawn(|| models::run(self));
            scope.spawn(|| versions::run(self));
            for (service, inbox) in inboxes.clouds.into_iter().enumerate() {
                scope.spawn(move || cloud::run(self, service, inbox));
            }
            scope.spawn(move || transfers::deliver(self, &to_import, inboxes.transfers));
            scope.spawn(move || changes::run(self, inboxes.changes));
            scope.spawn(move || edits::run(self, inboxes.edits));
            scope.spawn(move || export::run(self, inboxes.export));
            let result = import::run(self, import, inboxes.import);
            if let Err(error) = &result {
                self.report(error);
            }
            // Also when importing failed, or the scope would wait forever.
            self.close();
            result
        })?;
        self.free_retired();
        Ok(())
    }

    pub fn rebuild_view(&self) {
        self.rebuild.0.lock().unwrap().needed = true;
        self.rebuild.1.notify_one();
    }

    /// There may be more on a page with things or people.
    pub fn show_kind(&self, kind: Kind) {
        let is_shown = {
            let wish = &self.rebuild.0.lock().unwrap().wish;
            let is_one = match kind {
                Kind::Thing => matches!(wish.part, Part::Thing(_)),
                _ => matches!(wish.part, Part::Album(_)),
            };
            is_one || wish.show == Show::Albums(kind)
        };
        if is_shown {
            self.rebuild_view();
        }
    }

    /// Changes what's shown, or how, right away.
    pub fn rebuild_now(&self, change: impl FnOnce(&mut Wish)) {
        let mut rebuild = self.rebuild.0.lock().unwrap();
        change(&mut rebuild.wish);
        (rebuild.needed, rebuild.urgent) = (true, true);
        self.rebuild.1.notify_one();
    }

    /// Looks again at which photos pass the filter, and which are the best of
    /// their stack, after these have changed.
    fn refilter(&self, photos: &[u32]) {
        let (filter, fold) = {
            let wish = &self.rebuild.0.lock().unwrap().wish;
            (wish.filter, wish.fold)
        };
        let stacks = self.stacks.all();
        let stacked = |photo: &u32| stacks.get(*photo as usize).is_some_and(|s| s.is_some());
        if !filter.is_off() || fold && photos.iter().any(stacked) {
            self.rebuild_now(|_| {});
        }
    }

    /// Switches to another view, if `from` is what's being shown.
    pub fn switch_view(&self, from: Option<Option<i64>>, to: Option<i64>) {
        let mut rebuild = self.rebuild.0.lock().unwrap();
        if from.is_none_or(|from| rebuild.wish.source == from) {
            rebuild.wish.go_to(to);
            rebuild.urgent = true;
        }
        if from.is_none() {
            // Something new shouldn't look empty.
            rebuild.wish.filter = Filter::default();
        }
    }

    fn keep_view_fresh(&self) {
        priority::loading();
        let mut next = Instant::now();
        loop {
            let wish = {
                let mut rebuild = self.rebuild.0.lock().unwrap();
                loop {
                    if self.closing() {
                        return;
                    }
                    let wait = next.saturating_duration_since(Instant::now());
                    if rebuild.needed && (wait.is_zero() || rebuild.urgent) {
                        break;
                    }
                    rebuild = if rebuild.needed {
                        self.rebuild.1.wait_timeout(rebuild, wait).unwrap().0
                    } else {
                        self.rebuild.1.wait(rebuild).unwrap()
                    };
                }
                (rebuild.needed, rebuild.urgent, rebuild.underway) = (false, false, true);
                rebuild.wish.clone()
            };
            let started = Instant::now();
            if let Err(error) = self.publish_view(&wish) {
                self.report(&error);
            }
            // Leaves most of the time to the work that causes these.
            next = started + VIEW_INTERVAL.max(started.elapsed() * 4);
            (self.changed)();
            self.rebuild.0.lock().unwrap().underway = false;
        }
    }

    fn publish_view(&self, wish: &Wish) -> Result<()> {
        let started = Instant::now();
        let view = match wish.show {
            Show::Albums(kind) => self.view_albums(wish, kind),
            _ => self.view_photos(wish),
        }?;
        let took = started.elapsed();
        self.stats.note(Measure::Rebuild, took);
        let words = format!("The grid shows {}", count(view.photos.len(), "photo"));
        let line = Line::new(Topic::App, "Library", words);
        self.stats.log.add(line.took(took));
        let unsharp = self.thumbs.count_missing(&view.photos);
        self.status.lock().unwrap().unsharp = unsharp;
        *self.view.lock().unwrap() = Arc::new(view);
        Ok(())
    }

    fn view_albums(&self, wish: &Wish, kind: Kind) -> Result<View> {
        let mut albums = Vec::new();
        let mut faces = HashMap::new();
        let mut covers: HashSet<u32> = HashSet::new();
        let mut own_albums = HashSet::new();
        if let Part::Ideas(ideas) = &wish.part {
            covers.extend(ideas.iter().map(|idea| idea.cover));
            let ideas = (0..).zip(ideas.iter());
            albums.extend(ideas.map(|(id, idea)| (id, idea.name.clone(), idea.best.clone())));
        } else {
            if kind == Kind::Thing {
                let own = THINGS.iter().zip(self.with_things(wish)?).enumerate();
                albums.extend(
                    own.map(|(at, (thing, photos))| (album_of(at), thing.name.to_owned(), photos)),
                );
            }
            if kind == Kind::Person {
                faces = self.faces.portraits();
                albums.extend(self.with_people(wish, &faces)?);
            }
            let own = albums.len();
            let reader = self.reader.lock().unwrap();
            let sources = reader.sources()?.into_iter();
            let clouds = sources.filter(|s| s.service.is_some() && view::covers(wish.source, s));
            let mut volumes: Vec<i64> = clouds.map(|source| source.volume).collect();
            // People are there already, with their faces.
            if wish.is_combined() && kind != Kind::Person {
                let albums = reader.own_albums()?.into_iter();
                own_albums.extend(albums.map(|album| album.id));
                volumes.extend(reader.own_volume()?);
            }
            for volume in volumes {
                let members = reader.members(volume, kind)?;
                let mut photos: HashMap<i64, Vec<u32>> = HashMap::new();
                for of_album in members.chunk_by(|a, b| a.0 == b.0) {
                    let of_album_photos = of_album.iter().map(|member| member.1).collect();
                    photos.insert(of_album[0].0, of_album_photos);
                }
                for album in reader.albums(volume)? {
                    let Some(photos) = photos.remove(&album.id) else {
                        continue;
                    };
                    // What a service calls the same is the same.
                    let mut known = albums[..own].iter_mut();
                    match known.find(|own| is_same_name(&own.1, &album.name)) {
                        Some(own) => own.2.extend(photos),
                        None => albums.push((album.id, album.name, photos)),
                    }
                }
            }
        }
        // What Pica would pick is different in each of them.
        let filter = Filter {
            auto: None,
            ..wish.filter
        };
        let edited = self.edited_shapes();
        let columns = self.columns.read().unwrap();
        let albums = albums.into_iter().map(|(id, name, photos)| {
            let faces = faces.get(&id);
            let photos = photos.into_iter().filter_map(|photo| {
                let own = *columns.shapes.get(photo as usize)?;
                let edit = edited.get(&photo);
                let face = faces.and_then(|faces| faces.get(&photo));
                let found = AlbumPhoto {
                    taken: columns.taken[photo as usize],
                    photo,
                    shape: edit.map_or(own, |edit| edit(own)),
                    mark: self.marks.get(photo),
                    fit: match face {
                        Some((good, _)) => good.max(1.0) as u16,
                        None => covers.contains(&photo).into(),
                    },
                    // After it was cropped or turned, the face is somewhere else.
                    part: face.map(|face| face.1).filter(|_| edit.is_none()),
                };
                let places = columns.places[photo as usize];
                filter.accepts(found.mark, places).then_some(found)
            });
            let mut photos: Vec<AlbumPhoto> = photos.collect();
            photos.sort_unstable_by_key(|p| std::cmp::Reverse((p.taken, p.photo)));
            photos.dedup_by_key(|photo| photo.photo);
            Album {
                id,
                kind,
                name,
                photos,
            }
        });
        let people = self.faces.people().into_iter().map(|person| person.id);
        Ok(View {
            people: match kind {
                Kind::Person => Arc::new(people.collect()),
                _ => Arc::default(),
            },
            own: Arc::new(own_albums),
            ..View::of_albums(wish, albums.collect())
        })
    }

    /// For each of [`THINGS`], the photos that have it.
    fn with_things(&self, wish: &Wish) -> Result<Vec<Vec<u32>>> {
        self.among_shown(wish, |is_there| self.sight.with_things(is_there))
    }

    /// People that Pica has found and that are worth showing, with their photos.
    fn with_people(
        &self,
        wish: &Wish,
        faces: &HashMap<i64, HashMap<u32, Portrayed>>,
    ) -> Result<Vec<(i64, String, Vec<u32>)>> {
        let mut people = self.faces.people();
        people.retain(|person| {
            let photos = faces.get(&person.id).map_or(0, HashMap::len);
            !person.ignored && photos >= if person.name.is_empty() { LEAST } else { 1 }
        });
        // Always the same way, if two are there equally often.
        people.sort_by_cached_key(|person| (person.name.to_lowercase(), person.id));
        self.among_shown(wish, |is_there| {
            let photos = |person: Person| {
                let photos = faces[&person.id].keys().copied();
                let photos = photos.filter(|photo| is_there(*photo)).collect();
                (person.id, person.name, photos)
            };
            people.into_iter().map(photos).collect()
        })
    }

    /// Does something with what tells whether a photo is in a source, or in the
    /// library, and neither hidden nor in the trash.
    fn among_shown<T>(
        &self,
        wish: &Wish,
        act: impl FnOnce(&dyn Fn(u32) -> bool) -> T,
    ) -> Result<T> {
        let all = self.shown_in(wish.source)?;
        Ok(act(&|photo| all.contains(photo)))
    }

    /// All photos of what's shown, without those that are hidden or in the trash.
    pub fn shown_in(&self, source: Option<i64>) -> Result<PhotoSet> {
        let all = match source {
            None => self.columns.read().unwrap().kept.clone(),
            Some(EVERYTHING) => self.columns.read().unwrap().shown.clone(),
            Some(_) => {
                let reader = self.reader.lock().unwrap();
                let sources = reader.sources()?;
                let Some(source) = sources.iter().find(|s| covers(source, s)) else {
                    return Ok(PhotoSet::default());
                };
                if !source.is_told_apart() {
                    let photos = reader.photos_of(source, Which::Shown)?;
                    return Ok(photos.into_iter().collect());
                }
                let here = catalog::place(source.volume);
                let columns = self.columns.read().unwrap();
                columns.seen.iter().map(|seen| seen & here != 0).collect()
            }
        };
        Ok(all.into())
    }

    /// The words that photos are found by, as they are now.
    pub fn texts(&self) -> Result<Arc<Texts>> {
        let mut texts = self.texts.lock().unwrap();
        let reader = self.reader.lock().unwrap();
        let version = reader.version()?;
        if let Some(texts) = texts.as_ref().filter(|texts| texts.version == version) {
            return Ok(texts.clone());
        }
        let new = Arc::new(Texts::read(&reader, version)?);
        *texts = Some(new.clone());
        Ok(new)
    }

    /// The photos of a part, and what it's called. None for all there are, of the
    /// library or of everything.
    fn members(&self, wish: &Wish) -> Result<(Option<Vec<u32>>, Option<String>)> {
        let which = match &wish.part {
            Part::All if wish.is_combined() => return Ok((None, None)),
            Part::All => {
                let photos = self.shown_in(wish.source)?;
                return Ok((Some(photos.iter().collect()), None));
            }
            Part::Favorites => Which::Favorites,
            Part::Videos => {
                let videos = self.columns.read().unwrap().videos.clone();
                let videos = videos.keys().copied();
                let shown =
                    self.among_shown(wish, |is_there| videos.filter(|v| is_there(*v)).collect());
                return Ok((Some(shown?), None));
            }
            Part::Hidden => Which::Hidden,
            Part::Trash => Which::Trashed,
            Part::Shared => Which::Shared,
            Part::Album(album) if let Some(person) = self.faces.person(*album) => {
                let of = self.faces.photos(*album).into_iter();
                let photos =
                    self.among_shown(wish, |is_there| of.filter(|p| is_there(*p)).collect());
                let photos = self.with_namesakes(wish, Kind::Person, &person.name, photos?)?;
                return Ok((Some(photos), Some(person.name)));
            }
            Part::Album(album) => {
                let reader = self.reader.lock().unwrap();
                let photos = reader.photos_in_album(*album)?;
                return Ok((Some(photos), reader.album_name(*album)?));
            }
            Part::Thing(number) => {
                let number = usize::from(*number);
                let name = THINGS.get(number).context("Pica doesn't know that")?.name;
                let photos = self.with_things(wish)?.swap_remove(number);
                let photos = self.with_namesakes(wish, Kind::Thing, name, photos)?;
                return Ok((Some(photos), Some(name.to_owned())));
            }
            Part::Folder(folder) => {
                let reader = self.reader.lock().unwrap();
                let photos = reader.photos_in_folder(folder.volume, &folder.path)?;
                let name = folder
                    .path
                    .rsplit('/')
                    .next()
                    .filter(|name| !name.is_empty());
                return Ok((Some(photos), name.map(str::to_owned)));
            }
            Part::Found(found) => {
                return Ok((Some(found.photos.clone()), Some(found.words.clone())));
            }
            Part::Faulty(faulty) => return Ok((Some(faulty.photos.clone()), None)),
            // Those are albums.
            Part::Ideas(_) => return Ok((Some(Vec::new()), None)),
            Part::Among(among) => {
                return Ok((Some(among.photos.clone()), Some(among.name.clone())));
            }
            Part::Tray(photos) => return Ok((Some(photos.to_vec()), None)),
            Part::OnDay(day) => return Ok((Some(self.on_day(wish, *day)?), None)),
            Part::Idea(idea, share) => {
                let photos = idea.photos(*share).clone();
                return Ok((Some(photos), Some(idea.name.clone())));
            }
        };
        let reader = self.reader.lock().unwrap();
        let mut photos = Vec::new();
        for source in reader.sources()? {
            if covers(wish.source, &source) {
                photos.extend(reader.photos_of(&source, which)?);
            }
        }
        if wish.is_combined() {
            photos.sort_unstable();
            photos.dedup();
        }
        Ok((Some(photos), None))
    }

    /// Adds the photos of what services call the same.
    fn with_namesakes(
        &self,
        wish: &Wish,
        kind: Kind,
        name: &str,
        mut photos: Vec<u32>,
    ) -> Result<Vec<u32>> {
        if !name.is_empty() {
            let reader = self.reader.lock().unwrap();
            for source in reader.sources()?.iter().filter(|s| covers(wish.source, s)) {
                if source.service.is_some() {
                    photos.extend(reader.members_called(source.volume, kind, name)?);
                }
            }
        }
        photos.sort_unstable();
        photos.dedup();
        Ok(photos)
    }

    /// Of several versions of a shot, keeps only the best one in a list. But among
    /// what's rejected, all are shown: they're about to go to the Trash, and what
    /// makes them versions may have been a guess.
    fn only_best(&self, wish: &Wish, columns: &Columns, clouds: u64, list: &mut Vec<(i64, u32)>) {
        let groups = self.versions.groups();
        let rejected = wish.filter.flag == Some(Flag::Reject);
        if groups.is_empty() || rejected || wish.part.is_chosen() {
            return;
        }
        let rank = |photo: u32| {
            let places = columns.places[photo as usize];
            let accepted = wish.filter.accepts(self.marks.get(photo), places);
            let pixels = columns.pixels[photo as usize];
            // One on a drive opens faster, and nobody has touched it.
            (accepted, pixels, places & !clouds != 0)
        };
        let mut best: HashMap<u32, u32> = HashMap::new();
        for (_, photo) in list.iter() {
            if let Some(group) = groups.of(*photo) {
                let now = best.entry(group).or_insert(*photo);
                if rank(*photo) > rank(*now) {
                    *now = *photo;
                }
            }
        }
        list.retain(|(_, photo)| groups.of(*photo).is_none_or(|group| best[&group] == *photo));
    }

    pub(crate) fn view_photos(&self, wish: &Wish) -> Result<View> {
        let auto = wish.filter.auto.filter(|_| !wish.part.is_suggested());
        let advice = match auto {
            Some(auto) => Some((auto, self.advice(wish)?)),
            None => None,
        };
        let (members, name) = self.members(wish)?;
        let services = self.reader.lock().unwrap().services()?;
        let clouds = services.iter().fold(0, |all, one| all | place(one.0));
        let edited = self.edited_shapes();
        // None of those that could go can stand for others.
        let folds = wish.fold && auto != Some(Auto::Rejects) && !wish.part.is_chosen();
        let stacks = match folds {
            true => self.stacks.all(),
            false => Arc::default(),
        };
        let columns = self.columns.read().unwrap();
        let mut photos: Vec<(i64, u32)> = match &members {
            Some(members) => members
                .iter()
                .filter_map(|&photo| Some((*columns.taken.get(photo as usize)?, photo)))
                .collect(),
            None => {
                let there = match wish.source {
                    Some(_) => &columns.shown,
                    None => &columns.kept,
                };
                let all = there.iter().zip(&columns.taken).zip(0..);
                all.filter(|((there, _), _)| **there)
                    .map(|((_, taken), photo)| (*taken, photo))
                    .collect()
            }
        };
        // These have an order of their own, and are divided into parts.
        let found = match &wish.part {
            Part::Found(found) => Some((&found.photos, &found.parts)),
            Part::Faulty(faulty) => Some((&faulty.photos, &faulty.parts)),
            _ => {
                photos.par_sort_unstable_by(|a, b| b.cmp(a));
                None
            }
        };
        self.only_best(wish, &columns, clouds, &mut photos);
        let sections = found.map(|(found, parts)| {
            // Some of what was found may have gone.
            let left: HashSet<u32> = photos.iter().map(|photo| photo.1).collect();
            let (mut first, mut start) = (0, 0);
            let part = |(name, count): &(String, u32)| {
                let photos = &found[start..start + *count as usize];
                start += *count as usize;
                let count = photos.iter().filter(|photo| left.contains(photo)).count() as u32;
                first += count;
                Group {
                    photos: first - count..first,
                    name: Name::Called(name.clone()),
                }
            };
            parts.iter().map(part).collect()
        });
        let groups = self.versions.groups();
        let places = |photo: &(i64, u32)| {
            let all = groups.all(photo.1).into_iter();
            all.fold(0, |all, one| {
                all | columns.places.get(one as usize).copied().unwrap_or(0)
            })
        };
        let places = match wish.filter.inside | wish.filter.outside {
            0 => vec![0; photos.len()],
            _ => photos.par_iter().map(places).collect(),
        };
        let of = |photo: &(i64, u32)| photo.1 as usize;
        // A copy that was sent to someone may have lost what another one still knows.
        let spot = |photo: &(i64, u32)| {
            let own = columns.spots[of(photo)];
            if !own.0.is_nan() || groups.of(photo.1).is_none() {
                return own;
            }
            let others = groups.all(photo.1).into_iter();
            let mut others = others.filter_map(|one| columns.spots.get(one as usize));
            others.find(|at| !at.0.is_nan()).copied().unwrap_or(own)
        };
        let whereabouts = self.whereabouts.get(&columns);
        let mut spots: Vec<(f32, f32)> = photos.iter().map(spot).collect();
        let mut guessed = Vec::new();
        for (at, (spot, photo)) in (0..).zip(spots.iter_mut().zip(&photos)) {
            if spot.0.is_nan()
                && let Some(guess) = whereabouts.spot(photo.1)
            {
                *spot = guess;
                guessed.push(at);
            }
        }
        let town = |photo: &(i64, u32)| {
            let own = columns.towns[of(photo)];
            own.or_else(|| whereabouts.town(photo.1))
        };
        let looks = self.glances.looks(columns.taken.len());
        let shape = |photo: &(i64, u32)| {
            let own = columns.shapes[of(photo)];
            let edit = edited.get(&photo.1).map(|edit| edit(own));
            edit.unwrap_or(own)
        };
        let facts = events::Facts {
            taken: photos.iter().map(|photo| photo.0).collect(),
            towns: photos.iter().map(town).collect(),
            folders: photos.iter().map(|p| columns.folders[of(p)]).collect(),
        };
        let groups = match wish.part {
            Part::OnDay(_) => Some(events::by_year(&facts)),
            _ => sections,
        };
        let marks: Vec<Mark> = photos.iter().map(|p| self.marks.get(p.1)).collect();
        let advised = advice.iter().flat_map(|(auto, advice)| {
            let is_pick = |mark: &Mark| *auto != Auto::Rejects && mark.flag() == Flag::Pick;
            let all = photos.iter().zip(&marks);
            all.map(move |(photo, mark)| advice.is(*auto, photo.1) || is_pick(mark))
        });
        let shots = Shots {
            facts,
            advised: advised.collect(),
            shapes: photos.iter().map(shape).collect(),
            spots,
            guessed,
            marks,
            stacks: photos
                .iter()
                .map(|p| stacks.get(of(p)).copied().flatten())
                .collect(),
            looks: photos.iter().map(|photo| looks[of(photo)]).collect(),
            places,
            groups,
            photos: photos.iter().map(|photo| photo.1).collect(),
        };
        let folder = |number: u32| columns.names[number as usize].clone();
        let person = match wish.part {
            Part::Album(album) => self.faces.person(album).map(|person| person.id),
            _ => None,
        };
        let own = match wish.part {
            Part::Album(album) if self.reader.lock().unwrap().is_own_album(album)? => Some(album),
            _ => None,
        };
        Ok(View {
            name,
            advice: advice.map(|own| own.1),
            own: Arc::new(own.into_iter().collect()),
            people: Arc::new(person.into_iter().collect()),
            videos: columns.videos.clone(),
            ..View::new(wish, &shots, folder)
        })
    }

    /// For each photo that was turned or cropped, what that does to its shape.
    fn edited_shapes(&self) -> HashMap<u32, impl Fn(f32) -> f32 + use<>> {
        let edits = self.edits.read().unwrap();
        let changed = edits
            .iter()
            .filter(|(_, edit)| edit.frame != Edit::default().frame);
        let shape = |(photo, edit): (&u32, &Arc<Edit>)| {
            let edit = edit.clone();
            (*photo, move |own: f32| framed(&edit, own))
        };
        changed.map(shape).collect()
    }

    /// Tells the UI about the sources.
    pub fn update_sources(&self) -> Result<()> {
        // Or somebody slow would put back what was there before.
        let _turn = self.updating.lock().unwrap();
        let catalog = self.catalog.lock().unwrap();
        let online = self.online.read().unwrap().clone();
        let troubles = self.troubles.lock().unwrap().clone();
        let mut sources = Vec::new();
        for source in catalog.sources()? {
            let (photos, new) = self.count(&catalog, &source)?;
            let service = match online.get(&source.volume) {
                Some(Reach::Cloud(number)) => Some(&self.services[*number]),
                _ => None,
            };
            let contents = match source.service {
                Some(_) => catalog.contents(source.volume)?,
                None => Contents::default(),
            };
            sources.push(Source {
                id: source.id,
                name: source.name().to_owned(),
                place: place(source.volume),
                contents: Contents {
                    videos: self.count_videos(&catalog, &source)?,
                    ..contents
                },
                connects: {
                    let mut services = self.services.iter();
                    let same = |s: &Arc<dyn Service>| Some(s.door()) == source.door.as_deref();
                    !source.exported && services.any(same)
                },
                drive: source.title(),
                service: source.service,
                door: source.door,
                owner: source.owner,
                trouble: troubles.get(&source.volume).cloned(),
                can_search: service.is_some_and(|service| service.can_search()),
                can: service
                    .map(|service| Can::of(&**service))
                    .unwrap_or_default(),
                kept: source.kept,
                online: online.contains_key(&source.volume),
                photos,
                new,
            });
        }
        let problems = catalog.problems()?.len() as u32;
        let own = catalog.own_albums()?.into_iter();
        let own = own.filter(|album| album.photos > 0).count() as u32;
        let people = catalog.count_shown_people(LEAST)?;
        drop(catalog);
        let mut status = self.status.lock().unwrap();
        (status.albums, status.people) = (own, people);
        (status.sources, status.problems) = (sources, problems);
        drop(status);
        (self.changed)();
        Ok(())
    }

    /// How many photos a source has, and how many of those the library lacks. Memory
    /// knows that a hundred times sooner than the catalog, which others wait for.
    fn count(&self, catalog: &Catalog, source: &catalog::Source) -> Result<(u32, u32)> {
        if !source.is_told_apart() {
            return catalog.count(source);
        }
        let here = place(source.volume);
        let columns = self.columns.read().unwrap();
        let there = columns.seen.iter().zip(&columns.kept);
        let (mut photos, mut new) = (0, 0);
        for (seen, kept) in there {
            let is_here = seen & here != 0;
            photos += u32::from(is_here);
            new += u32::from(is_here && !kept);
        }
        Ok((photos, new))
    }

    /// How many videos a source has, without those that are hidden or in the trash.
    fn count_videos(&self, catalog: &Catalog, source: &catalog::Source) -> Result<u32> {
        let videos = self.columns.read().unwrap().videos.clone();
        if videos.is_empty() {
            return Ok(0);
        }
        let count = match source.is_told_apart() {
            true => {
                let here = place(source.volume);
                let columns = self.columns.read().unwrap();
                let is_here = |video: &&u32| columns.seen[**video as usize] & here != 0;
                videos.keys().filter(is_here).count()
            }
            false => {
                let photos = catalog.photos_of(source, Which::Shown)?;
                photos.iter().filter(|p| videos.contains_key(p)).count()
            }
        };
        Ok(count as u32)
    }

    /// Remembers what the catalog has to say about some photos.
    pub fn know(&self, facts: Vec<(u32, Facts)>) {
        let mut columns = self.columns.write().unwrap();
        for (photo, facts) in facts {
            columns.set(photo, facts);
        }
    }

    /// Remembers the shape of a photo, as its picture has it. Returns whether
    /// that's news.
    pub fn know_shape(&self, catalog: &Catalog, photo: u32, shape: f32) -> Result<bool> {
        match catalog.size(photo)? {
            None => catalog.set_shape(photo, shape)?,
            // Google gives the size from before the photo was turned upright.
            Some(size) if closeup::is_turned(size, shape) => {
                catalog.set_size(photo, (size.1, size.0))?;
            }
            Some(_) => return Ok(false),
        }
        self.columns.write().unwrap().set_shape(photo, shape);
        Ok(true)
    }

    /// Brings memory in line with the catalog for photos that lost a file.
    pub fn check_kept(&self, catalog: &Catalog, photos: &[u32]) -> Result<()> {
        let mut facts = Vec::with_capacity(photos.len());
        for &photo in photos {
            // Nobody has a copy of one that's gone.
            facts.push((photo, catalog.facts_of(photo)?.unwrap_or_default()));
        }
        self.know(facts);
        self.upscales.check(catalog, photos)
    }

    /// What's in the tray.
    fn tray(&self) -> Vec<u32> {
        let settings = self.settings.read().unwrap();
        let photos = settings.get(TRAY);
        let photos = photos.and_then(|photos| serde_json::from_str(photos).ok());
        photos.unwrap_or_default()
    }

    /// Drops the photos in a list that nobody has a copy of.
    pub fn drop_orphans(&self, catalog: &mut Catalog, photos: &[u32]) -> Result<()> {
        let tray = self.tray();
        let dropped = catalog.transaction(|catalog| {
            let mut dropped = Vec::new();
            for &photo in photos {
                // What the user just did may not be saved yet.
                let is_marked = self.marks.get(photo).said() != Mark::default();
                let is_used = self.drafts.has(photo) || tray.contains(&photo);
                if is_marked || self.edit(photo).is_some() || is_used {
                    continue;
                }
                // Neither may be that a mark was taken back.
                catalog.set_mark(photo, Mark::default())?;
                if let Some(thumbs) = catalog.drop_photo(photo)? {
                    dropped.push((photo, thumbs));
                }
            }
            Ok(dropped)
        })?;
        let gone: Vec<u32> = dropped.iter().map(|d| d.0).collect();
        self.stacks.forget(&gone);
        self.glances.forget(&gone);
        self.sight.forget(&gone)?;
        self.upscales.forget(&gone);
        self.faces.forget(catalog, &gone)?;
        let groups = self.versions.groups();
        if gone.iter().any(|photo| groups.of(*photo).is_some()) {
            self.versions.load(catalog)?;
        }
        if !gone.is_empty() {
            // It would be about others that get their numbers.
            *self.advice.lock().unwrap() = None;
        }
        self.dropped.lock().unwrap().extend(gone);
        for (photo, thumbs) in dropped {
            self.thumbs.set(photo, None);
            thumbs.into_iter().for_each(|thumb| self.thumbs.free(thumb));
        }
        self.check_kept(catalog, photos)
    }

    /// Says that photos look different from now on.
    pub fn picture_changed(&self, photo: u32) {
        self.updated.lock().unwrap().push(photo);
    }

    /// Bytes free where the library is.
    pub fn room(&self) -> u64 {
        room(&self.dir)
    }
}
