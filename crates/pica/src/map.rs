//! What the mouse and the keys do on the map. Whatever it shows stands for photos
//! that were taken close together: a click selects them, and two open them.

use crate::{drag::Drag, stage::Stage, text, timeline::Throw, window::Pica};
use gpui::{Context, MouseDownEvent, SharedString};
use pica_grid::{Caption, Map, Style, Together};
use pica_library::{Among, Part, Show, View, dates, events};
use std::sync::Arc;

/// How many photos are asked where they are, to find a name for all of them.
const ASKED: usize = 64;

/// What to call the place where some photos were taken.
fn place(view: &View, positions: &[u32]) -> Option<String> {
    let step = positions.len().div_ceil(ASKED).max(1);
    let some = positions.iter().step_by(step);
    let spots = some.filter_map(|at| view.spots.get(*at as usize).copied());
    events::name_places(spots.filter(|at| !at.0.is_nan()))
}

/// What to say about photos below the mouse.
pub fn together(view: &Arc<View>) -> Together {
    let view = view.clone();
    Arc::new(move |positions| {
        let taken = |at: &u32| view.taken.get(*at as usize).copied();
        let days = positions.iter().filter_map(taken);
        let days = days.fold(None, |all: Option<(i64, i64)>, one| {
            let (first, last) = all.unwrap_or((one, one));
            Some((first.min(one), last.max(one)))
        });
        let when = days.map(|(first, last)| match positions.len() {
            1 => text::moment(first),
            _ => text::days((dates::day(first), dates::day(last))),
        });
        let count = (positions.len() > 1).then(|| text::photos(positions.len() as u32));
        let guessed = positions.iter();
        let guessed = guessed.filter(|at| view.guessed.binary_search(at).is_ok());
        let guess = match guessed.count() {
            0 => None,
            all if all == positions.len() => Some("probably here".to_owned()),
            some => Some(format!("{} of them probably", text::thousands(some as u32))),
        };
        let detail: Vec<String> = count.into_iter().chain(guess).chain(when).collect();
        Caption {
            title: place(&view, positions).unwrap_or("Far from any town".into()),
            detail: detail.join(" · "),
        }
    })
}

impl Pica {
    pub fn is_map(&self) -> bool {
        self.stage.borrow().grid.camera.style() == Style::Map
    }

    /// Whether it's the map, with this photo in sight.
    pub fn is_on_map(&self, photo: u32) -> bool {
        let grid = &self.stage.borrow().grid;
        let is_seen = |at| grid.camera.map.pin_of(at).is_some();
        self.is_map() && grid.position_of(photo).is_some_and(is_seen)
    }

    fn with_map(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Map)) {
        self.with_stage(cx, |stage| change(&mut stage.grid.camera.map));
    }

    pub fn press_map(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.hover(Some(event.position), cx);
        let held = event.modifiers;
        if event.click_count == 2 && !held.shift && !held.platform {
            let (x, y) = self.stage.borrow().in_grid(event.position);
            let hit = self.stage.borrow().grid.camera.hit(x, y);
            match hit {
                // The first click has selected it.
                Some(_) if self.is_gathering() => {}
                Some(_) => self.enter_photo(cx),
                None => self.with_map(cx, |map| map.zoom_to(2.0, x, y)),
            }
            return;
        }
        let throw = Throw::new(event);
        self.start_drag(Drag::Throw(throw), event.position, cx);
    }

    /// Selects everything that was clicked, or nothing.
    pub fn click_map(&mut self, (x, y): (f64, f64), add: bool, cx: &mut Context<Self>) {
        let hit = self.stage.borrow().grid.camera.hit(x, y);
        self.with_stage(cx, |stage| match hit {
            Some(at) => select(stage, at, add, add),
            None if add => {}
            None => stage.grid.selection.clear(),
        });
    }

    /// Shows all that was taken in the selected place. Returns whether there's more
    /// than one photo of it.
    pub fn open_spot(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_map() {
            return false;
        }
        let photos = {
            let grid = &self.stage.borrow().grid;
            let cursor = grid.selection.cursor();
            let at = cursor.and_then(|photo| grid.position_of(photo));
            let map = &grid.camera.map;
            let pin = map.pin_of(at.unwrap_or(grid.camera.center()));
            pin.map(|pin| (map.photos_of(pin), map.positions_of(pin).to_vec()))
        };
        let Some((photos, positions)) = photos.filter(|(photos, _)| photos.len() > 1) else {
            return false;
        };
        let (source, part, show) = self.library.shown();
        let among = Among {
            name: place(&self.view, &positions).unwrap_or("Far from any town".into()),
            photos,
            part,
            show,
        };
        let part = Part::Among(Arc::new(among));
        self.show_part_of(source, part, Show::Photos, cx);
        true
    }

    /// How many photos can't be on the map.
    pub fn off_the_map(&self) -> Option<SharedString> {
        let map = &self.stage.borrow().grid.camera.map;
        if map.is_waiting() {
            return None;
        }
        let (all, there) = map.count();
        let words = match all - there {
            0 => return None,
            1 if all == 1 => "This photo doesn't say where it was taken".into(),
            _ if there == 0 => "None of these photos say where they were taken".into(),
            1 => "1 photo doesn't say where it was taken".into(),
            missing => format!("{} don't say where they were taken", text::photos(missing)),
        };
        Some(words.into())
    }
}

/// Selects all photos that the one at this position stands for on the map.
pub fn select(stage: &mut Stage, at: u32, extend: bool, toggle: bool) {
    let grid = &mut stage.grid;
    let map = &grid.camera.map;
    let Some(pin) = map.pin_of(at) else { return };
    let mut photos = map.photos_of(pin);
    let Some(&photo) = grid.photos().get(at as usize) else {
        return;
    };
    if extend || toggle {
        let others = grid.selection.among(grid.photos());
        if toggle && grid.selection.contains(photo) {
            let these: std::collections::HashSet<u32> = photos.drain(..).collect();
            photos.extend(others.into_iter().filter(|other| !these.contains(other)));
            match photos.last().copied() {
                Some(last) => grid.selection.range(&photos, last),
                None => grid.selection.clear(),
            }
            return;
        }
        photos.extend(others);
        photos.sort_unstable();
        photos.dedup();
    }
    grid.selection.range(&photos, photo);
}
