//! Videos in a slideshow. Each is opened before it's its turn, so that it starts at once.
//! [`crate::slides`] says what they should do, and here they do it.

use crate::{
    pictures::Pictures,
    play::ALONE,
    player::{LONGEST, plays_here},
    slides::{Film, heard},
    stage::Stage,
    window::Pica,
};
use anyhow::Result;
use gpui::{AppContext as _, Context, Task};
use pica_library::{
    Journey,
    clips::{Clip, Playing},
};
use std::{collections::HashMap, sync::Arc};

/// One that's being opened, or is there.
struct Reel {
    journey: Arc<Journey>,
    playing: Option<Playing>,
    /// What it was told last.
    plays: bool,
    /// It isn't at its start any more.
    begun: bool,
    loud: f64,
    quiet: bool,
    _opening: Task<()>,
}

impl Drop for Reel {
    fn drop(&mut self) {
        self.journey.end();
    }
}

#[derive(Default)]
pub struct Films {
    reels: HashMap<u32, Reel>,
    /// None of them is to be heard.
    quiet: bool,
}

impl Films {
    /// Has every film do what it should, to be called for every frame. Returns whether one of
    /// them has yet to show something, and those that can't go on.
    pub fn follow(
        &mut self,
        wanted: &[Film],
        pictures: &mut Pictures,
    ) -> (bool, Vec<(u32, String)>) {
        self.reels.retain(|photo, _| {
            let stays = wanted.iter().any(|film| film.photo == *photo);
            if !stays {
                pictures.rewind(*photo);
            }
            stays
        });
        let (mut busy, mut stuck) = (false, Vec::new());
        for film in wanted {
            let Some(reel) = self.reels.get_mut(&film.photo) else {
                continue;
            };
            let Some(playing) = &mut reel.playing else {
                continue;
            };
            if film.plays != reel.plays {
                reel.plays = film.plays;
                // After its end, it would begin again. macOS can take several frames to say
                // where a video is, so nobody asks.
                if !film.plays || film.at < playing.seconds() {
                    playing.play(film.plays);
                }
            }
            reel.begun |= film.plays;
            if reel.begun && film.at == 0.0 && !film.plays {
                // It was on before, and is going to be again.
                reel.begun = false;
                playing.seek(0.0);
            }
            if self.quiet != reel.quiet {
                reel.quiet = self.quiet;
                playing.mute(ALONE || reel.quiet);
            }
            if film.loud != reel.loud {
                reel.loud = film.loud;
                playing.turn(heard(film.loud));
            }
            playing.look();
            busy |= !pictures.is_lit(film.photo);
            stuck.extend(playing.trouble().map(|why| (film.photo, why)));
        }
        (busy, stuck)
    }

    /// Those that nobody has begun to open.
    fn missing(&self, wanted: &[Film]) -> Vec<u32> {
        let photos = wanted.iter().map(|film| film.photo);
        photos
            .filter(|photo| !self.reels.contains_key(photo))
            .collect()
    }
}

impl Stage {
    /// Has a video show its pictures here. It has a pause at first.
    pub fn project(&mut self, clip: Clip, (photo, live): (u32, bool)) -> Result<Playing> {
        let size = clip.fit(self.room.size.0.max(self.room.size.1).min(LONGEST));
        let screen = self.pictures.screen((photo, live), clip.size, size)?;
        Playing::new(clip, !ALONE, size, screen)
    }
}

impl Pica {
    /// Opens the videos that a slideshow is about to need. Either they are heard, or the music.
    pub fn open_films(&mut self, cx: &mut Context<Self>) {
        let quiet = self.videos_are_quiet() || !self.music().heard().is_empty();
        self.stage.borrow_mut().films.quiet = quiet;
        let missing = {
            let stage = self.stage.borrow();
            let show = stage.show.as_ref();
            show.map_or(Vec::new(), |show| stage.films.missing(&show.films()))
        };
        if !plays_here() {
            // Nobody should wait for what can't be played, or pay for getting it.
            if let Some(show) = &mut self.stage.borrow_mut().show {
                missing
                    .into_iter()
                    .for_each(|photo| show.stand_still(photo));
            }
            return;
        }
        for photo in missing {
            let journey = Arc::new(Journey::default());
            let (open, on_it) = (self.library.projector(), journey.clone());
            let opened = cx.background_spawn(async move { open(photo, &on_it) });
            let opening = cx.spawn(async move |this, cx| {
                let opened = opened.await;
                let _ = this.update(cx, |this, cx| this.show_film(photo, opened, cx));
            });
            self.stage.borrow_mut().films.reels.insert(
                photo,
                Reel {
                    journey,
                    playing: None,
                    plays: false,
                    begun: false,
                    loud: 1.0,
                    quiet: false,
                    _opening: opening,
                },
            );
        }
    }

    fn show_film(&mut self, photo: u32, opened: Result<Clip>, cx: &mut Context<Self>) {
        let stage = &mut *self.stage.borrow_mut();
        match opened.and_then(|clip| stage.project(clip, (photo, false))) {
            Ok(playing) => {
                if let Some(reel) = stage.films.reels.get_mut(&photo) {
                    reel.playing = Some(playing);
                }
            }
            Err(error) => {
                if let Some(show) = &mut stage.show {
                    show.stand_still(photo);
                }
                self.library.warn(format!("{error:#}."));
            }
        }
        cx.notify();
    }
}
