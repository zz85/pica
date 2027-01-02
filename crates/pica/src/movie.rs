//! Saving slideshows as videos: what the user says about one, and how far it is.
//! [`crate::reel`] makes it.

use crate::{
    dialog::{Dialog, row},
    play::{Goal, seed},
    reel::{Made, Order, Supply, Talk, make},
    sidebar::meter,
    slides::{Choice, Effect, SECONDS, length},
    system::{self, Awake},
    text,
    window::{Pica, SECONDARY, choose, small, waker},
};
use anyhow::Result;
use gpui::{Context, Div, PathPromptOptions, SharedString, div, prelude::*, px, rgb};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, channel},
    },
    thread,
    time::Duration,
};

/// What the catalog calls the choice of a screen.
const SCREEN: &str = "video";

/// What it's going to be watched on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screen {
    shape: Shape,
    /// 4K.
    large: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Shape {
    #[default]
    Wide,
    Square,
    Tall,
}

impl Screen {
    /// In pixels.
    fn size(self) -> (u32, u32) {
        let (long, short) = if self.large {
            (3840, 2160)
        } else {
            (1920, 1080)
        };
        match self.shape {
            Shape::Wide => (long, short),
            Shape::Square => (short, short),
            Shape::Tall => (short, long),
        }
    }
}

/// A video that hasn't been started.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub photos: Vec<u32>,
    name: SharedString,
    screen: Screen,
    /// They aren't in the order of the video yet.
    shuffled: bool,
    /// The slideshow goes on if there won't be one.
    resumes: bool,
}

#[derive(Default)]
pub struct Movie {
    making: Option<Making>,
    /// The last one, until the user has seen it.
    made: Option<Made>,
}

struct Making {
    name: SharedString,
    photos: u32,
    talk: Arc<Talk>,
    done: Receiver<Result<Option<Made>>>,
    /// The Mac doesn't go to sleep in the middle of it.
    _awake: Awake,
}

impl Movie {
    pub fn is_making(&self) -> bool {
        self.making.is_some()
    }

    /// Others may get the numbers of these photos.
    pub fn forget(&self, photos: &HashSet<u32>) {
        if let Some(making) = &self.making {
            making.talk.forget(photos);
        }
    }

    /// Leaves nothing half done behind.
    pub fn leave(&mut self) {
        if let Some(making) = self.making.take() {
            making.talk.stop();
            let _ = making.done.recv_timeout(Duration::from_secs(5));
        }
    }
}

impl Pica {
    /// Asks what a video should be like of what's playing, or of what would be.
    pub fn plan_movie(&mut self, cx: &mut Context<Self>) {
        if self.movie.is_making() {
            self.dialog = Some(Dialog::StopMovie(false));
            cx.notify();
            return;
        }
        if !self.is_showing() {
            return self.prepare_to_play(Goal::Movie, cx);
        }
        let mut plan = None;
        self.with_show(cx, |show| {
            plan = Some((show.list().to_vec(), show.is_playing()));
            show.play(false);
        });
        if let Some((photos, resumes)) = plan {
            self.ask_movie(photos, false, resumes, cx);
        }
    }

    pub fn ask_movie(
        &mut self,
        photos: Vec<u32>,
        shuffled: bool,
        resumes: bool,
        cx: &mut Context<Self>,
    ) {
        let last = self.library.setting(SCREEN);
        let last = last.and_then(|screen| serde_json::from_str(&screen).ok());
        self.dialog = Some(Dialog::Movie(Plan {
            photos,
            name: self.heading().0,
            screen: last.unwrap_or_default(),
            shuffled,
            resumes,
        }));
        cx.notify();
    }

    /// Goes on with the slideshow.
    pub fn drop_movie_plan(&mut self, plan: &Plan, cx: &mut Context<Self>) {
        if plan.resumes {
            self.with_show(cx, |show| show.play(true));
        }
    }

    /// Asks for a folder and makes the video there.
    pub fn save_movie(&mut self, plan: Plan, cx: &mut Context<Self>) {
        if let Ok(screen) = serde_json::to_string(&plan.screen) {
            self.library.set_setting(SCREEN, &screen);
        }
        if self.is_showing() {
            // It would be in the way, and hide how far the video is.
            self.stop_show(false, cx);
        }
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Save Here".into()),
        };
        choose(options, cx, move |this, mut paths, cx| {
            if let Some(folder) = paths.pop() {
                this.make_movie(plan, folder, cx);
            }
        });
    }

    fn make_movie(&mut self, plan: Plan, folder: PathBuf, cx: &mut Context<Self>) {
        if self.movie.is_making() || plan.photos.is_empty() {
            return;
        }
        let supply = Supply {
            open: Box::new(self.library.opener()),
            look: Box::new(self.library.subject_finder()),
            gauge: Box::new(self.library.gauge()),
            about: Box::new(self.library.teller()),
            film: Arc::new(self.library.projector()),
            stats: self.library.stats().clone(),
        };
        let photos = plan.photos.len() as u32;
        let order = Order {
            photos: plan.photos,
            choice: Choice {
                shuffled: plan.shuffled,
                ..self.choice()
            },
            seed: seed(),
            size: plan.screen.size(),
            folder,
            name: plan.name.to_string(),
            songs: self.music().heard(),
            quiet: self.videos_are_quiet(),
        };
        let talk = Arc::new(Talk::default());
        let (tell, (send, done)) = (waker(cx, Self::follow_movie), channel());
        let teller = talk.clone();
        thread::spawn(move || {
            let made = make(order, supply, &teller, &tell);
            let _ = send.send(made);
            tell();
        });
        self.movie = Movie {
            making: Some(Making {
                name: plan.name,
                photos,
                talk,
                done,
                _awake: Awake::new("Saving a video"),
            }),
            made: None,
        };
        cx.notify();
    }

    /// Says when it's done, or why it won't be.
    fn follow_movie(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(making) = &self.movie.making else {
            return;
        };
        let made = match making.done.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(anyhow::anyhow!("something went wrong")),
            Ok(made) => made,
        };
        self.movie.making = None;
        if matches!(self.dialog, Some(Dialog::StopMovie(_))) {
            self.dialog = None;
        }
        match made {
            Ok(Some(made)) => {
                if let Some(words) = lacks(&made) {
                    self.library.warn(words);
                }
                self.movie.made = Some(made);
                self.say("The video was saved", cx);
            }
            Ok(None) => self.say("Stopped. There's no video", cx),
            Err(error) => {
                let words = format!("The video couldn't be saved: {error:#}");
                self.library.warn(words);
            }
        }
    }

    pub fn stop_movie(&mut self) {
        if let Some(making) = &self.movie.making {
            making.talk.stop();
        }
    }

    /// Quits, but asks first if a video would be lost.
    pub fn quit(&mut self, cx: &mut Context<Self>) {
        let asked = self.dialog == Some(Dialog::StopMovie(true));
        if self.movie.is_making() && !asked {
            self.dialog = Some(Dialog::StopMovie(true));
            cx.notify();
        } else {
            cx.quit();
        }
    }

    /// Shows the last one in Finder.
    fn show_movie(&mut self, cx: &mut Context<Self>) {
        if let Some(made) = self.movie.made.take() {
            cx.reveal_path(&made.path);
        }
        cx.notify();
    }

    /// How far it is, or that it's done.
    pub fn movie_line(&self, cx: &mut Context<Self>) -> Option<Div> {
        let quiet = |words: String| div().flex_none().text_color(rgb(SECONDARY)).child(words);
        let line = |name: String| {
            let name = div().flex_1().min_w_0().truncate().child(name);
            div().flex().items_center().gap_2().child(name)
        };
        if let Some(making) = &self.movie.making {
            let (at, far) = making.talk.at();
            let photos = text::thousands(making.photos);
            let at = format!("{} of {photos}", text::thousands(at as u32));
            let stop = small("stop movie", "✕").on_click(cx.listener(|this, _, _, cx| {
                this.plan_movie(cx);
            }));
            return Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        line(format!("Saving a video of {}", making.name))
                            .child(quiet(at))
                            .child(stop),
                    )
                    .child(meter(far as f32)),
            );
        }
        let made = self.movie.made.as_ref()?;
        let name = made.path.file_name().unwrap_or_default();
        let about = format!(
            "{}, {}",
            text::length(made.seconds),
            text::bytes(made.bytes)
        );
        let show = small("show movie", system::SHOW_FILE)
            .on_click(cx.listener(|this, _, _, cx| this.show_movie(cx)));
        let forget = small("forget movie", "✕").on_click(cx.listener(|this, _, _, cx| {
            this.movie.made = None;
            cx.notify();
        }));
        let below = div().flex().items_center().justify_between().gap_2();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(line(name.to_string_lossy().into_owned()).child(forget))
                .child(below.child(quiet(about)).child(show)),
        )
    }

    fn change_screen(&mut self, change: impl FnOnce(&mut Screen)) {
        if let Some(Dialog::Movie(plan)) = &mut self.dialog {
            change(&mut plan.screen);
        }
    }

    /// What the dialog asks.
    pub fn movie_choices(&self, plan: &Plan, cx: &mut Context<Self>) -> Div {
        let (choice, screen) = (self.choice(), plan.screen);
        let group = self.play.group.unwrap_or(choice.effect.group());
        let groups = Effect::GROUPS.iter().enumerate();
        let groups = groups.map(|(at, (name, _))| (at, (*name).into()));
        // It isn't the time for other questions.
        let there = |effect: &&Effect| **effect != Effect::Perspective || self.has_depth();
        let effects = Effect::GROUPS[group].1.iter().filter(there);
        let effects = effects.map(|effect| (*effect, effect.name().into()));
        let stays = SECONDS.map(|seconds| (seconds, format!("{seconds} s").into()));
        let shapes = [
            (Shape::Wide, "Wide".into()),
            (Shape::Square, "Square".into()),
            (Shape::Tall, "Tall".into()),
        ];
        let sizes = [(false, "1080p".into()), (true, "4K".into())];
        let facts = plan.photos.iter().map(|&photo| {
            let shape = Some(self.library.shape(photo) as f64).filter(|shape| *shape > 0.0);
            let film = self.library.video(photo).map(f64::from);
            (shape, self.library.taken(photo), film)
        });
        let (width, height) = screen.size();
        let long = length(facts, choice, width as f64 / height as f64);
        let shuffled = if plan.shuffled { ", shuffled" } else { "" };
        let is_video = |photo: &u32| self.library.video(*photo).is_some();
        let speaks = !self.videos_are_quiet() && plan.photos.iter().any(is_video);
        let sound = match self.music().heard()[..] {
            [] if speaks => "with the sound of its videos",
            [] => "without sound",
            _ => "with music",
        };
        let words = format!(
            "{}{shuffled}, {} long, {width} × {height}, {sound}.",
            text::photos(plan.photos.len() as u32),
            text::length(long),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(row(
                "Effect",
                groups,
                group,
                |this, group, _| this.play.group = Some(group),
                cx,
            ))
            .child(row(
                "",
                effects,
                choice.effect,
                |this, effect, cx| this.choose_effect(effect, cx),
                cx,
            ))
            .children(
                (self.has_depth() && choice.effect.has_choice_of_depth()).then(|| {
                    row(
                        "Photos",
                        [(false, "Flat".into()), (true, "In 3D".into())],
                        choice.deep,
                        |this, deep, cx| this.set_depth(deep, cx),
                        cx,
                    )
                }),
            )
            .child(row(
                "Each",
                stays,
                choice.seconds,
                |this, seconds, cx| this.choose_slides(cx, |choice| choice.seconds = seconds),
                cx,
            ))
            .child(row(
                "Shape",
                shapes,
                screen.shape,
                |this, shape, _| this.change_screen(|screen| screen.shape = shape),
                cx,
            ))
            .child(row(
                "Size",
                sizes,
                screen.large,
                |this, large, _| this.change_screen(|screen| screen.large = large),
                cx,
            ))
            .child(self.music_row(cx))
            .child(div().text_color(rgb(SECONDARY)).child(words))
    }
}

/// What's wrong with a video, if there's something.
fn lacks(made: &Made) -> Option<String> {
    let photos = |count: usize| text::photos(count as u32);
    let missing = match made.missing {
        0 => None,
        1 => Some("1 photo couldn't be opened, so it isn't in the video.".to_owned()),
        n => Some(format!(
            "{} couldn't be opened, so they aren't in the video.",
            photos(n)
        )),
    };
    let blurred = match made.blurred {
        0 => None,
        n => Some(format!(
            "Of {} there's only a small version now, so the video isn't sharp there.",
            photos(n)
        )),
    };
    let both: Vec<String> = missing.into_iter().chain(blurred).collect();
    (!both.is_empty()).then(|| both.join(" "))
}
