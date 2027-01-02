//! Music for slideshows and their videos: which songs, and when they're heard.
//! [`pica_library::music`] plays them.

use crate::{
    culling::part,
    dialog::{chip, row},
    play::ALONE,
    slides::Slides,
    window::{BORDER, Pica, choose},
};
use gpui::{
    AppContext as _, Context, Div, PathPromptOptions, SharedString, div, prelude::*, px, rgb,
};
use pica_library::music::{self, Player};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What the catalog calls the choice of songs.
const MUSIC: &str = "slideshow music";
/// From 0 to 1.
const LOUD: f32 = 0.8;
/// How many letters of a song's name there's room for.
const LETTERS: usize = 24;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Music {
    /// What the user chose the last time.
    songs: Vec<PathBuf>,
    /// They can do without for a while.
    on: bool,
}

impl Music {
    /// What's to be heard.
    pub fn heard(self) -> Vec<PathBuf> {
        match self.on {
            true => self.songs,
            false => Vec::new(),
        }
    }

    /// What these songs are, in short.
    fn name(&self) -> Option<SharedString> {
        match &self.songs[..] {
            [] => None,
            [song] => {
                let name = song.file_stem().unwrap_or_default().to_string_lossy();
                let mut short: String = name.chars().take(LETTERS).collect();
                if short.len() < name.len() {
                    short = format!("{}…", short.trim_end());
                }
                Some(short.into())
            }
            songs => Some(format!("{} songs", songs.len()).into()),
        }
    }
}

/// Songs while they're heard.
pub struct Heard {
    songs: Vec<PathBuf>,
    player: Player,
    plays: bool,
}

impl Pica {
    pub fn music(&self) -> Music {
        let music = self.library.setting(MUSIC);
        let music = music.and_then(|music| serde_json::from_str(&music).ok());
        music.unwrap_or_default()
    }

    fn set_music(&mut self, music: &Music, cx: &mut Context<Self>) {
        if let Ok(music) = serde_json::to_string(music) {
            self.library.set_setting(MUSIC, &music);
        }
        self.with_show(cx, Slides::wake);
    }

    /// With or without music. The first time, asks for some.
    pub fn toggle_music(&mut self, cx: &mut Context<Self>) {
        let mut music = self.music();
        let Some(name) = music.name() else {
            return self.choose_music(cx);
        };
        music.on = !music.on;
        self.set_music(&music, cx);
        let words = match music.on {
            true => format!("Slideshows have music: {name}"),
            false => "Slideshows have no music now".to_owned(),
        };
        self.say(words, cx);
    }

    /// Asks for songs, or folders of them.
    pub fn choose_music(&mut self, cx: &mut Context<Self>) {
        if self.play.choosing {
            return;
        }
        let mut resumes = false;
        self.with_show(cx, |show| {
            resumes = show.is_playing();
            show.play(false);
        });
        // The panel would be behind a slideshow that fills the screen.
        self.play.choosing = true;
        let options = PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Choose Music".into()),
        };
        choose(options, cx, move |this, chosen, cx| {
            this.play.choosing = !chosen.is_empty();
            if resumes {
                this.with_show(cx, |show| show.play(true));
            }
            cx.notify();
            if chosen.is_empty() {
                return;
            }
            let found = cx.background_spawn(async move { music::find(&chosen) });
            cx.spawn(async move |this, cx| {
                let (songs, wrong) = found.await;
                let _ = this.update(cx, |this, cx| {
                    this.play.choosing = false;
                    if let Some(wrong) = wrong {
                        this.library.warn(format!("{wrong:#}."));
                    }
                    if !songs.is_empty() {
                        this.set_music(&Music { songs, on: true }, cx);
                    }
                });
            })
            .detach();
        });
    }

    /// Has the songs heard if they should be now: `plays` if there's no pause.
    pub fn follow_music(&mut self, on: bool, plays: bool) {
        // Nobody asked for sounds while the app works by itself.
        let songs = match on && !ALONE {
            true => self.music().heard(),
            false => Vec::new(),
        };
        let heard = &mut self.play.heard;
        if heard.as_ref().is_some_and(|heard| heard.songs != songs) {
            *heard = None;
        }
        // A slideshow that has a pause from the start is quiet.
        if heard.is_none() && plays && !songs.is_empty() {
            let warn = self.library.warner();
            let trouble = move |error| warn(format!("{error:#}."));
            *heard = Some(Heard {
                player: Player::start(songs.clone(), LOUD, trouble),
                songs,
                plays: true,
            });
        }
        if let Some(heard) = heard.as_mut().filter(|heard| heard.plays != plays) {
            heard.plays = plays;
            heard.player.play(plays);
        }
    }

    /// The buttons for that in a slideshow.
    pub fn music_buttons(&self, cx: &Context<Self>) -> Div {
        let music = self.music();
        let several = music.name().is_some();
        div()
            .flex()
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                part("music", if several { "Music" } else { "Music…" }, music.on)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_music(cx))),
            )
            .when(several, |group| {
                group.child(
                    part("choose music", "…", false)
                        .on_click(cx.listener(|this, _, _, cx| this.choose_music(cx))),
                )
            })
    }

    /// The same for a video.
    pub fn music_row(&self, cx: &mut Context<Self>) -> Div {
        let music = self.music();
        let mut choices = vec![(false, "None".into())];
        choices.extend(music.name().map(|name| (true, name)));
        row(
            "Music",
            choices,
            music.on,
            |this, on, cx| {
                let music = Music { on, ..this.music() };
                this.set_music(&music, cx);
            },
            cx,
        )
        .child(
            chip("choose music", "Choose…", false)
                .ml(px(6.0))
                .on_click(cx.listener(|this, _, _, cx| this.choose_music(cx))),
        )
    }
}
