//! Gets the models that the user has asked for, and knows which are there.
//!
//! They're large, and come from somewhere else, so nothing is fetched before
//! somebody has said so.

use crate::{
    library::Shared,
    log::{Line, Topic},
    priority,
    system::room,
};
use anyhow::{Context, Result, ensure};
use pica_cloud::{
    Stop,
    fetch::{self, MODELS, Wanted},
};
use pica_models::{files::Model, pretend};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

/// A folder to use instead of the one in the library.
const VARIABLE: &str = "PICA_MODELS";
/// What has to stay free on the disk.
const SPARE: u64 = 2 << 30;
/// The rest of a model comes the next time Pica starts, unless this is empty.
const WANTED: &str = "wanted";

/// Whether a model can be used.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Readiness {
    #[default]
    Missing,
    /// So many of its bytes are there.
    Coming(u64),
    Ready,
}

pub struct Models {
    pub folder: PathBuf,
    state: Mutex<State>,
    asked: Condvar,
}

#[derive(Default)]
struct State {
    wanted: Vec<Model>,
    /// Ends the download that's going on.
    stop: Option<(Model, Arc<Stop>)>,
}

fn setting(model: Model) -> &'static str {
    match model {
        Model::Sight => "model.sight",
        Model::Captions => "model.captions",
        Model::Faces => "model.faces",
        Model::Upscalers => "model.upscalers",
        Model::Depth => "model.depth",
    }
}

impl Models {
    pub fn new(library: &Path) -> Self {
        let folder = std::env::var_os(VARIABLE).map(PathBuf::from);
        Self {
            folder: folder.unwrap_or_else(|| library.join("models")),
            state: Mutex::default(),
            asked: Condvar::new(),
        }
    }

    pub fn is_ready(&self, model: Model) -> bool {
        model.missing(&self.folder).is_empty()
    }

    pub fn get(&self, model: Model) {
        let mut state = self.state.lock().unwrap();
        if !state.wanted.contains(&model) {
            state.wanted.push(model);
            self.asked.notify_all();
        }
    }

    /// Stops getting a model. What's there of it stays.
    pub fn stop(&self, model: Model) {
        let mut state = self.state.lock().unwrap();
        state.wanted.retain(|wanted| *wanted != model);
        if let Some((_, stop)) = state.stop.as_ref().filter(|(now, _)| *now == model) {
            stop.stop();
        }
    }

    pub fn close(&self) {
        let state = self.state.lock().unwrap();
        if let Some((_, stop)) = &state.stop {
            stop.stop();
        }
        self.asked.notify_all();
    }
}

impl Shared {
    pub fn set_readiness(&self, model: Model, readiness: Readiness) {
        self.status.lock().unwrap().models[model as usize] = readiness;
        (self.changed)();
    }

    /// Remembers whether a model is still to come.
    fn set_wanted(&self, model: Model, is_wanted: bool) -> Result<()> {
        let value = if is_wanted { WANTED } else { "" };
        let mut settings = self.settings.write().unwrap();
        settings.insert(setting(model).into(), value.into());
        drop(settings);
        let catalog = self.catalog.lock().unwrap();
        catalog.set_setting(setting(model), value)
    }

    /// Says which models are there, and goes on with those that broke off.
    pub fn look_for_models(&self) {
        for model in Model::ALL {
            let is_ready = self.models.is_ready(model);
            let settings = self.settings.read().unwrap();
            let is_wanted = settings.get(setting(model)).is_some_and(|v| v == WANTED);
            drop(settings);
            let readiness = match (is_ready, is_wanted) {
                (true, _) => Readiness::Ready,
                (_, true) => Readiness::Coming(0),
                _ => Readiness::Missing,
            };
            self.status.lock().unwrap().models[model as usize] = readiness;
            if is_wanted && !is_ready {
                self.models.get(model);
            }
        }
    }
}

pub fn run(shared: &Shared) {
    priority::background();
    let models = &shared.models;
    loop {
        let (model, stop) = {
            let mut state = models.state.lock().unwrap();
            loop {
                if shared.closing() {
                    return;
                }
                if let Some(model) = state.wanted.first().copied() {
                    let stop = Arc::new(Stop::default());
                    state.stop = Some((model, stop.clone()));
                    break (model, stop);
                }
                state = models.asked.wait(state).unwrap();
            }
        };
        let started = Instant::now();
        let done = shared
            .set_wanted(model, true)
            .and_then(|()| get(shared, model, &stop));
        {
            let mut state = models.state.lock().unwrap();
            state.stop = None;
            state.wanted.retain(|wanted| *wanted != model);
        }
        if shared.closing() {
            return;
        }
        // Without a connection, it goes on the next time.
        if done.is_ok() || stop.is_stopped() {
            let forgotten = shared.set_wanted(model, false);
            forgotten.unwrap_or_else(|error| shared.report(&error));
        }
        match done {
            Ok(()) => {
                let line = Line::new(Topic::App, "Model", model.name().to_owned());
                let line = line.bytes(model.size()).took(started.elapsed());
                shared.stats.log.add(line);
                shared.set_readiness(model, Readiness::Ready);
                shared.sight.lookout.look_again();
                shared.faces.lookout.look_again();
                shared.captions.wake();
                shared.upscales.wake();
            }
            Err(error) => {
                shared.set_readiness(model, Readiness::Missing);
                if model == Model::Upscalers {
                    shared.upscales.clear();
                }
                if !stop.is_stopped() {
                    shared.report(&error.context("The model couldn't be downloaded"));
                }
            }
        }
    }
}

fn get(shared: &Shared, model: Model, stop: &Stop) -> Result<()> {
    let folder = &shared.models.folder;
    std::fs::create_dir_all(folder)
        .with_context(|| format!("can't write to {}", folder.display()))?;
    if pretend::IS_ON {
        for step in 0..4 {
            shared.set_readiness(model, Readiness::Coming(model.size() / 4 * step));
            thread::sleep(Duration::from_millis(50));
        }
        ensure!(!stop.is_stopped(), "stopped");
        return Ok(pretend::put(folder)?);
    }
    let missing = model.missing(folder);
    let mut there = model.size() - missing.iter().map(|file| file.size).sum::<u64>();
    let known: u64 = missing
        .iter()
        .map(|file| fetch::received(&file.path(folder)).min(file.size))
        .sum();
    let left = model.size() - there - known;
    ensure!(
        room(folder) >= left + SPARE,
        "there isn't enough room on the disk"
    );
    let mut told = Instant::now();
    for file in missing {
        let url = file.url();
        let wanted = Wanted {
            url: &url,
            hosts: MODELS,
            size: file.size,
            sha256: file.sha256,
        };
        fetch::fetch(&wanted, &file.path(folder), stop, |received| {
            if told.elapsed() > NEWS {
                told = Instant::now();
                shared.set_readiness(model, Readiness::Coming(there + received));
            }
        })?;
        there += file.size;
    }
    Ok(())
}

/// How often the user hears how far it is.
const NEWS: Duration = Duration::from_millis(200);
