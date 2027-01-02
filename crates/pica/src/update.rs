//! Newer versions of Pica: whether to look for them, what there is, and getting it.
//! Nothing is asked for before the user says so, and nothing changes before they do.

use crate::{
    dialog::Dialog,
    settings::Setting,
    sidebar::meter,
    text,
    window::{ACCENT, Pica, SECONDARY, button, small, waker},
};
use anyhow::{Result, anyhow};
use gpui::{Context, Div, Stateful, div, prelude::*, px, rgb};
use pica_library::{
    log::{Line, Topic},
    update::{App, Release, Releases, Replaced, Stop, Version},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// When there was nothing newer, in seconds since 1970.
const LOOKED: &str = "update.looked";
const DAY: u64 = 24 * 60 * 60;
/// How often an open Pica thinks of it. That's also when it tries again.
const ROUND: Duration = Duration::from_secs(60 * 60);
/// How often the user hears how far it is.
const NEWS: Duration = Duration::from_millis(200);

#[derive(Default)]
pub struct Updates {
    /// What to replace, and with what. Nothing for a copy that somebody built.
    from: Option<(App, Releases)>,
    state: State,
    /// Not to be mentioned again until Pica is opened the next time.
    later: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Nothing,
    /// The user may be waiting for it.
    Looking {
        asked: bool,
    },
    Offered(Offer),
    Coming(Coming),
    /// It's in place. What's still running is the old one.
    Ready(Version, #[allow(dead_code)] Replaced),
}

#[derive(Clone)]
struct Offer {
    release: Release,
    /// Or only somebody else may put it there.
    can_change: bool,
}

struct Coming {
    offer: Offer,
    far: Arc<AtomicU64>,
    stop: Arc<Stop>,
    done: Receiver<Result<Replaced>>,
}

impl Updates {
    pub fn new(releases: Option<Releases>) -> Self {
        Self {
            from: releases.and_then(|releases| Some((App::this()?, releases))),
            ..Self::default()
        }
    }

    /// Whether this copy of Pica can be replaced with a newer one.
    pub fn is_possible(&self) -> bool {
        self.from.is_some()
    }

    #[cfg(feature = "shot")]
    pub fn is_busy(&self) -> bool {
        matches!(self.state, State::Looking { .. } | State::Coming(_))
    }

    /// Leaves nothing half done behind, and not the old one either.
    pub fn leave(&mut self) {
        if let State::Coming(coming) = std::mem::take(&mut self.state) {
            coming.stop.stop();
            let _ = coming.done.recv_timeout(Duration::from_secs(5));
        }
    }
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs())
}

impl Pica {
    /// Once the settings are known.
    pub fn begin_updates(&mut self, cx: &mut Context<Self>) {
        let Some((app, _)) = self.updates.from.clone() else {
            return;
        };
        cx.background_spawn(async move { app.sweep() }).detach();
        cx.spawn(async move |this, cx| {
            while this.update(cx, |this, cx| this.look_daily(cx)).is_ok() {
                cx.background_executor().timer(ROUND).await;
            }
        })
        .detach();
    }

    /// Looks for a newer version, if the user wants that and it's time.
    pub fn look_daily(&mut self, cx: &mut Context<Self>) {
        let looked = self.library.setting(LOOKED);
        let looked = looked.and_then(|at| at.parse::<u64>().ok());
        // A clock can also have been wrong.
        let is_time = looked.is_none_or(|at| now().abs_diff(at) >= DAY);
        let is_idle = matches!(self.updates.state, State::Nothing);
        if is_time && is_idle && self.has(Setting::Updates) {
            self.look_for_update(false, cx);
        }
    }

    /// Looks now, because the user asks.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        if !self.updates.is_possible() {
            return self.say("This Pica was built by hand, so it stays as it is", cx);
        }
        match &mut self.updates.state {
            State::Nothing => self.look_for_update(true, cx),
            State::Looking { asked } => *asked = true,
            State::Offered(_) => {
                self.dialog = Some(Dialog::Update);
                cx.notify();
            }
            State::Coming(coming) => {
                let words = format!("Pica {} is on its way", coming.offer.release.version);
                self.say(words, cx);
            }
            State::Ready(version, _) => {
                let words = format!("Pica {version} is in place. It only has to restart");
                self.say(words, cx);
            }
        }
    }

    fn look_for_update(&mut self, asked: bool, cx: &mut Context<Self>) {
        let Some((app, releases)) = self.updates.from.clone() else {
            return;
        };
        self.updates.state = State::Looking { asked };
        let started = Instant::now();
        let found = cx.background_spawn(async move {
            let release = releases.latest(&Stop::default())?;
            anyhow::Ok(Offer {
                release,
                can_change: app.can_change(),
            })
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                this.found_update(found, started.elapsed(), cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn found_update(&mut self, found: Result<Offer>, took: Duration, cx: &mut Context<Self>) {
        let state = std::mem::take(&mut self.updates.state);
        let asked = matches!(state, State::Looking { asked: true });
        let log = &self.library.stats().log;
        match found {
            Ok(offer) => {
                let words = format!("The newest Pica is {}", offer.release.version);
                log.add(Line::new(Topic::Cloud, "GitHub", words).took(took));
                if offer.release.version > Version::own() {
                    self.updates.state = State::Offered(offer);
                    if asked {
                        self.updates.later = false;
                        self.dialog = Some(Dialog::Update);
                    }
                } else {
                    self.library.set_setting(LOOKED, &now().to_string());
                    if asked {
                        let words = format!("Pica {} is the newest", Version::own());
                        self.say(words, cx);
                    }
                }
            }
            Err(error) => {
                let words = format!("Pica couldn't look for a newer version: {error:#}");
                match asked {
                    true => self.library.warn(words),
                    // It tries again by itself.
                    false => log.add(Line::new(Topic::Problem, "GitHub", words)),
                }
            }
        }
        cx.notify();
    }

    /// Gets the newer version, or shows where it is if it can't be put in place.
    pub fn update_pica(&mut self, cx: &mut Context<Self>) {
        let State::Offered(offer) = &self.updates.state else {
            return;
        };
        let offer = offer.clone();
        let Some((app, releases)) = self.updates.from.clone().filter(|_| offer.can_change) else {
            return cx.open_url(&offer.release.page());
        };
        let (far, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(Stop::default()));
        let (tell, (send, done)) = (waker(cx, Self::follow_update), channel());
        let (received, halt) = (far.clone(), stop.clone());
        let release = offer.release.clone();
        thread::spawn(move || {
            let mut told = Instant::now();
            let done = app.replace(&releases, &release, &halt, |bytes| {
                received.store(bytes, Ordering::Relaxed);
                if told.elapsed() > NEWS {
                    told = Instant::now();
                    tell();
                }
            });
            let _ = send.send(done);
            tell();
        });
        self.updates.state = State::Coming(Coming {
            offer,
            far,
            stop,
            done,
        });
        cx.notify();
    }

    fn follow_update(&mut self, cx: &mut Context<Self>) {
        let State::Coming(coming) = &self.updates.state else {
            return;
        };
        let done = match coming.done.try_recv() {
            Ok(done) => done,
            Err(TryRecvError::Empty) => return cx.notify(),
            Err(TryRecvError::Disconnected) => Err(anyhow!("it broke off")),
        };
        let (offer, was_stopped) = (coming.offer.clone(), coming.stop.is_stopped());
        let (version, size) = (offer.release.version, offer.release.size);
        match done {
            Ok(replaced) => {
                let words = format!("Pica {version} is in place");
                let line = Line::new(Topic::App, "Update", words).bytes(size);
                self.library.stats().log.add(line);
                self.updates.state = State::Ready(version, replaced);
            }
            Err(error) => {
                self.updates.state = State::Offered(offer);
                if !was_stopped {
                    let words = format!("Pica couldn't be updated: {error:#}");
                    self.library.warn(words);
                }
            }
        }
        cx.notify();
    }

    /// Opens the new one in place of this one.
    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.movie.is_making() {
            return self.say("A video is being saved. Restart after that", cx);
        }
        if let Some((app, _)) = &self.updates.from {
            cx.set_restart_path(app.program());
            cx.restart();
        }
    }

    /// What there is to say about it at the bottom of the sidebar.
    pub fn update_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.updates.is_possible() || !self.status.ready {
            return None;
        }
        let quiet = |words: String| {
            let words = div().flex_1().min_w_0().truncate().child(words);
            words.text_color(rgb(SECONDARY))
        };
        let row = || div().flex().items_center().gap_2();
        let line = |words: String| row().child(div().flex_1().min_w_0().truncate().child(words));
        let card = div().flex().flex_col().gap(px(4.0));
        let main = |chosen: Stateful<Div>| {
            let chosen = chosen.bg(rgb(ACCENT));
            chosen.hover(|s| s.bg(rgb(0x3399ff)))
        };
        Some(match &self.updates.state {
            State::Coming(coming) => {
                let size = coming.offer.release.size;
                let far = coming.far.load(Ordering::Relaxed);
                let stop = small("stop update", "✕").on_click(cx.listener(|this, _, _, _| {
                    if let State::Coming(coming) = &this.updates.state {
                        coming.stop.stop();
                    }
                }));
                let words = format!("{} of {}", text::bytes(far), text::bytes(size));
                let words = div().flex_none().text_color(rgb(SECONDARY)).child(words);
                let name = format!("Getting Pica {}", coming.offer.release.version);
                card.child(line(name).child(words).child(stop))
                    .child(meter(far as f32 / size.max(1) as f32))
            }
            State::Ready(version, _) => {
                let restart = small("restart", "Restart");
                let restart = restart.on_click(cx.listener(|this, _, _, cx| this.restart(cx)));
                let below = row().child(quiet("Opens the next time".into()));
                card.child(line(format!("Pica {version} is in place")))
                    .child(below.child(main(restart)))
            }
            State::Offered(offer) if !self.updates.later => {
                let later = small("no update", "✕").on_click(cx.listener(|this, _, _, cx| {
                    this.updates.later = true;
                    cx.notify();
                }));
                let update = small("update", "Update…");
                let update =
                    update.on_click(cx.listener(|this, _, _, cx| this.check_for_updates(cx)));
                let below = row().child(quiet(format!("You have {}", Version::own())));
                card.child(line(format!("Pica {} is out", offer.release.version)).child(later))
                    .child(below.child(main(update)))
            }
            _ if self.is_undecided(Setting::Updates) => {
                let answer = |id, label, on| {
                    small(id, label).on_click(
                        cx.listener(move |this, _, _, cx| this.turn(Setting::Updates, on, cx)),
                    )
                };
                let below = row()
                    .child(quiet("Once a day, at GitHub".into()))
                    .child(answer("no updates", "No", false))
                    .child(main(answer("updates", "Yes", true)));
                card.child("Look for newer versions of Pica?").child(below)
            }
            _ => return None,
        })
    }

    /// The title of the question, and what the button says.
    pub fn update_title(&self) -> (String, &'static str) {
        match &self.updates.state {
            State::Offered(offer) => {
                let yes = match offer.can_change {
                    true => "Update",
                    false => "Open GitHub",
                };
                (format!("Update to Pica {}", offer.release.version), yes)
            }
            _ => ("Update".into(), "Done"),
        }
    }

    pub fn explain_update(&self) -> Div {
        let words = |text: String| div().text_color(rgb(SECONDARY)).child(text);
        let all = div().flex().flex_col().items_start().gap(px(10.0));
        let (State::Offered(offer), Some((app, _))) = (&self.updates.state, &self.updates.from)
        else {
            return all;
        };
        let (own, size) = (Version::own(), text::bytes(offer.release.size));
        let folder = app.folder().display();
        let what = match offer.can_change {
            true => format!(
                "You have {own}. The new one comes from github.com, {size}, and takes the place \
                 of this one in {folder}. Your library stays as it is."
            ),
            false => format!(
                "You have {own}. Only somebody else may change what's in {folder}, so Pica can't \
                 put the new one there by itself. GitHub says how to install it."
            ),
        };
        // Its signature only says that nothing was changed since it was made, so to macOS
        // each is another app.
        let signed_in = self.status.sources.iter().any(|source| source.connects);
        let asks = (signed_in && cfg!(target_os = "macos")).then(|| {
            let asks = "After that, macOS asks once more whether Pica may use your sign-ins.";
            words(asks.into())
        });
        let page = offer.release.page();
        let news = button("what's new", "What's New").on_click(move |_, _, cx| cx.open_url(&page));
        all.child(words(what)).children(asks).child(news)
    }
}
