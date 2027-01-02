//! Changing how photos look: the one that's open, or all that are selected.

use crate::{
    browse::Arrival,
    dialog::Dialog,
    drag::Drag,
    movie::Plan,
    previews::Previews,
    settings::Setting,
    viewer::Compare,
    window::{Pica, choose},
};
use gpui::{Context, PathPromptOptions, ScrollHandle, Window};
use pica_edit::{
    Channel, Edit, Frame, Group, MOST_ANGLE, Slider,
    history::{Change, History},
};
use pica_library::{Before, Faulty, Idea, Mark, Model, Recipe, Trashed};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// A key held longer than this shows the original only until it's let go.
const TAP: Duration = Duration::from_millis(300);

/// What the setting with the last way to export is called.
const RECIPE: &str = "export";

/// The sections of the panel that are unfolded at first.
pub const SECTIONS: [Group; 4] = [Group::Look, Group::Light, Group::Color, Group::Curves];

#[derive(Default)]
pub struct Editing {
    /// What is done to the open photo. Ahead of the library during a change.
    pub now: Edit,
    /// What it was before the change being made, like dragging a slider.
    before: Option<Edit>,
    /// Shown instead, while the mouse is over a look.
    pub trying: Option<Edit>,
    /// Changes to the open photo go to every selected one.
    pub together: bool,
    pub crop: Option<Cropping>,
    pub history: History<Step>,
    copied: Option<Edit>,
    pub typing: Option<Typing>,
    /// The control under the mouse, for the arrow keys.
    pub pointed: Option<Control>,
    pub previews: Previews,
    /// Since when the key for the original is held.
    held: Option<Instant>,
    /// What the panel shows.
    pub channel: usize,
    pub part: usize,
    pub kind: usize,
    pub open: Vec<Group>,
    /// How far it's scrolled.
    pub sections: ScrollHandle,
}

/// Something that can be undone.
#[derive(Clone, PartialEq)]
pub enum Step {
    Edits(Vec<Change<Edit>>),
    Marks(Vec<Change<Mark>>),
    Trash(Vec<Trashed>),
    /// Something that was done to photos in a cloud library.
    Cloud {
        source: i64,
        change: pica_library::Change,
        photos: Vec<u32>,
    },
    /// Links that began to work for anyone, or stopped.
    Shared {
        source: i64,
        links: Vec<i64>,
        on: bool,
    },
    /// Another name for one of Pica's own albums.
    Renamed {
        album: i64,
        before: String,
        now: String,
    },
    /// Albums of Pica's own that were removed.
    Removed(Vec<i64>),
    /// Photos that have to stay, and what the page suggested before and after that, if
    /// it was one.
    Spare {
        photos: Vec<u32>,
        page: Option<(Arc<Faulty>, Arc<Faulty>)>,
    },
    /// Albums that shouldn't be suggested.
    Decline(Vec<Arc<Idea>>),
    /// What was known about people on the other side of this step.
    People(Rc<RefCell<Before>>),
    /// What was in the tray.
    Tray {
        before: Vec<u32>,
        after: Vec<u32>,
    },
}

impl Editing {
    pub fn new() -> Self {
        Self {
            open: SECTIONS.to_vec(),
            ..Default::default()
        }
    }
}

/// Cropping in progress.
#[derive(Clone, Copy, Debug)]
pub struct Cropping {
    /// Width for each unit of height, if that's fixed.
    pub shape: Option<f32>,
    /// To go back to.
    start: Frame,
}

/// A value that can be dragged, typed or stepped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Slider(Slider),
    /// How much of the look.
    Amount,
    Angle,
}

/// Text being typed.
pub struct Typing {
    pub what: Field,
    pub text: String,
    /// The first key replaces what's there.
    pub fresh: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Value(Control),
    LookName,
    Search,
    /// The name of an album in a cloud library.
    Album,
    /// What a collage says.
    Title,
    /// How large it is.
    PageSize,
    /// What somebody is called.
    Person,
    /// What one of Pica's own albums is called from now on.
    AlbumName,
}

impl Control {
    pub fn range(self) -> (f32, f32) {
        match self {
            Self::Slider(slider) => slider.range(),
            Self::Amount => (0.0, 1.0),
            Self::Angle => (-MOST_ANGLE, MOST_ANGLE),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Slider(slider) => slider.label(),
            Self::Amount => "Amount",
            Self::Angle => "Straighten",
        }
    }

    pub fn get(self, edit: &Edit) -> f32 {
        match self {
            Self::Slider(slider) => edit.adjust.get(slider),
            Self::Amount => edit.look.as_ref().map_or(0.0, |look| look.amount),
            Self::Angle => edit.frame.angle,
        }
    }

    pub fn set(self, edit: &mut Edit, value: f32) {
        let (low, high) = self.range();
        let value = value.clamp(low, high);
        match self {
            Self::Slider(slider) => edit.adjust.set(slider, value),
            Self::Amount => {
                if let Some(look) = &mut edit.look {
                    look.amount = value;
                }
            }
            Self::Angle => edit.frame.angle = (value * 100.0).round() / 100.0,
        }
    }

    /// Where a double-click takes it.
    pub fn rest(self) -> f32 {
        if self == Self::Amount { 1.0 } else { 0.0 }
    }

    /// Values as the user sees them, for each unit.
    fn shown_as(self) -> (f32, usize) {
        match self {
            Self::Slider(Slider::EXPOSURE) => (1.0, 2),
            Self::Slider(Slider::SHADOW_HUE | Slider::HIGHLIGHT_HUE) => (360.0, 0),
            Self::Angle => (1.0, 1),
            _ => (100.0, 0),
        }
    }

    pub fn text(self, value: f32) -> String {
        let (scale, digits) = self.shown_as();
        let value = value * scale;
        let zero = value.abs() < 0.5 * 0.1f32.powi(digits as i32);
        let value = if zero { 0.0 } else { value };
        let unit = if scale == 360.0 || self == Self::Angle {
            "°"
        } else {
            ""
        };
        // A plus sign where it could also be a minus.
        if self.range().0 < 0.0 && value > 0.0 {
            format!("+{value:.digits$}{unit}")
        } else {
            format!("{value:.digits$}{unit}")
        }
    }

    pub fn parse(self, text: &str) -> Option<f32> {
        let number = text.trim().trim_end_matches(['°', '%']).replace(',', ".");
        let value: f32 = number.parse().ok()?;
        value.is_finite().then(|| value / self.shown_as().0)
    }

    /// One press of an arrow key.
    fn step(self, large: bool) -> f32 {
        let step = match self {
            Self::Slider(Slider::EXPOSURE) => 0.05,
            Self::Angle => 0.1,
            _ => 0.01,
        };
        if large { step * 10.0 } else { step }
    }
}

impl Pica {
    /// The photo that's open.
    pub fn current(&self) -> Option<u32> {
        let stage = self.stage.borrow();
        stage
            .is_open()
            .then(|| stage.viewer.as_ref()?.photo.into())?
    }

    /// Photos that a command is about: those selected, or the one that's open
    /// if it isn't among them or gets its changes by itself.
    pub fn targets(&self) -> Vec<u32> {
        if self.is_overview() {
            return Vec::new();
        }
        let grid = &self.stage.borrow().grid;
        match self.current() {
            Some(photo) if !self.is_together(photo) => vec![photo],
            _ => grid.selection.among(grid.photos()),
        }
    }

    fn is_together(&self, photo: u32) -> bool {
        let selection = &self.stage.borrow().grid.selection;
        self.editing.together && selection.count() > 1 && selection.contains(photo)
    }

    pub fn edit_of(&self, photo: u32) -> Edit {
        let edit = self.library.edit(photo);
        edit.map(|edit| (*edit).clone()).unwrap_or_default()
    }

    /// Opens a photo, or goes from one to another.
    pub fn open_photo(&mut self, photo: u32, cx: &mut Context<Self>) {
        self.commit(cx);
        let last = self.current();
        let edit = self.edit_of(photo);
        {
            let mut stage = self.stage.borrow_mut();
            let grid = &mut stage.grid;
            if last.is_none() {
                self.editing.together = true;
            }
            grid.selection.go_to(photo);
            let Some(position) = grid.position_of(photo) else {
                return;
            };
            grid.camera.reveal(position);
            let back = last.and_then(|last| grid.position_of(last)) > Some(position);
            let next = |by: i64| self.beside(grid, photo, by);
            let ahead: [i64; 3] = if back { [-1, 1, -2] } else { [1, -1, 2] };
            let nearby = ahead.into_iter().filter_map(next).collect();
            stage.view(photo, edit.clone(), nearby);
        }
        if last != Some(photo) {
            self.stop_cropping();
            self.stop_choosing_focus();
        }
        self.editing.now = edit;
        self.editing.trying = None;
        self.sync_table();
        self.look_up(cx);
        self.make_previews(cx);
        self.examine(cx);
        cx.notify();
    }

    /// The photo some steps away: among those selected if there are several.
    fn beside(&self, grid: &pica_grid::Grid, photo: u32, by: i64) -> Option<u32> {
        let selection = &grid.selection;
        let at = |list: &[u32], position: usize| {
            let next = position as i64 + by;
            list.get(usize::try_from(next).ok()?).copied()
        };
        if selection.count() > 1 && selection.contains(photo) {
            let list = selection.among(grid.photos());
            return at(&list, list.iter().position(|p| *p == photo)?);
        }
        at(grid.photos(), grid.position_of(photo)? as usize)
    }

    /// Goes to the next photo, or back.
    pub fn turn_page(&mut self, by: i64, cx: &mut Context<Self>) {
        if self.is_far() {
            self.step_on_wall((by.signum() as i32, 0), cx);
            return;
        }
        if self.slide().is_some() {
            self.with_show(cx, |show| show.go(by as isize));
            return;
        }
        let Some(photo) = self.current() else { return };
        let next = self.beside(&self.stage.borrow().grid, photo, by);
        if let Some(next) = next {
            self.open_photo(next, cx);
        }
    }

    /// Opens the photo last clicked on.
    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        let cursor = {
            let grid = &self.stage.borrow().grid;
            let middle = grid.photos().get(grid.camera.center() as usize).copied();
            grid.selection.cursor().or(middle)
        };
        match cursor {
            Some(photo) if self.albums_shown().is_some() => self.open_album(photo, cx),
            Some(photo) if self.is_overview() => self.open_event(photo, cx),
            Some(photo) => self.open_photo(photo, cx),
            None => {}
        }
    }

    /// Opens the photo last clicked on, the way the user likes to.
    pub fn enter_photo(&mut self, cx: &mut Context<Self>) {
        if self.open_spot(cx) {
            return;
        }
        self.open_selected(cx);
        if self.has(Setting::EditAtOnce) && self.current().is_some() && self.video().is_none() {
            self.stage.borrow_mut().panel.go(true);
            self.make_previews(cx);
        }
    }

    pub fn close_photo(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.stop_cropping();
        self.stop_choosing_focus();
        self.leave_table();
        self.editing.trying = None;
        self.stage.borrow_mut().close();
        self.look_up(cx);
        cx.notify();
    }

    /// Whether there's a photo among these. If they're all videos, says what's wrong with
    /// that.
    pub fn can_edit(&mut self, photos: &[u32], cx: &mut Context<Self>) -> bool {
        let is_video = |photo: &u32| self.view.videos.contains_key(photo);
        let none = !photos.is_empty() && photos.iter().all(is_video);
        if none {
            self.say("Videos can't be edited yet", cx);
        }
        !none
    }

    /// Shows or hides the adjustments. Opens a photo first if none is.
    pub fn toggle_panel(&mut self, cx: &mut Context<Self>) {
        let show = self.current().is_none() || !self.stage.borrow().panel.is_on();
        if self.current().is_none() {
            self.open_selected(cx);
        }
        if show && !self.can_edit(&self.video().into_iter().collect::<Vec<_>>(), cx) {
            return;
        }
        if self.current().is_some() {
            self.stage.borrow_mut().panel.go(show);
            self.stop_choosing_focus();
            self.make_previews(cx);
        }
        cx.notify();
    }

    /// Changes the open photo, without saving that yet.
    pub fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Edit)) {
        let open: Vec<u32> = self.current().into_iter().collect();
        if open.is_empty() || !self.can_edit(&open, cx) {
            return;
        }
        let editing = &mut self.editing;
        editing.before.get_or_insert_with(|| editing.now.clone());
        editing.trying = None;
        change(&mut editing.now);
        self.stage.borrow_mut().show_edit(&self.editing.now);
        cx.notify();
    }

    /// Saves a change. With several photos selected, the others follow.
    pub fn commit(&mut self, cx: &mut Context<Self>) {
        let Some(before) = self.editing.before.take() else {
            return;
        };
        let (after, Some(current)) = (self.editing.now.clone(), self.current()) else {
            return;
        };
        if before == after {
            return;
        }
        let mut edits = vec![(current, after.clone())];
        // Each photo keeps its own crop.
        if self.is_together(current) && !before.differs(&after, Group::Frame) {
            let others = self.targets().into_iter().filter(|p| *p != current);
            edits.extend(others.map(|photo| {
                let mut edit = self.edit_of(photo);
                edit.follow(&before, &after);
                (photo, edit)
            }));
        }
        self.apply(edits, cx);
    }

    /// Changes and saves at once.
    pub fn set(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Edit)) {
        self.commit(cx);
        self.change(cx, change);
        self.commit(cx);
    }

    /// Does the same to every photo a command is about.
    fn each(&mut self, cx: &mut Context<Self>, change: impl Fn(&mut Edit)) {
        self.commit(cx);
        let photos = self.targets();
        if !self.can_edit(&photos, cx) {
            return;
        }
        let edits = photos.into_iter().map(|photo| {
            let mut edit = self.edit_of(photo);
            change(&mut edit);
            (photo, edit)
        });
        self.apply(edits.collect(), cx);
    }

    /// Saves new edits, in a way that can be undone. Returns how many photos that
    /// changes.
    pub fn apply(&mut self, mut edits: Vec<(u32, Edit)>, cx: &mut Context<Self>) -> usize {
        edits.retain(|(photo, _)| !self.view.videos.contains_key(photo));
        let changes = edits.into_iter().map(|(photo, after)| Change {
            photo,
            before: self.edit_of(photo),
            after,
        });
        let changes: Vec<_> = changes.filter(|c| c.before != c.after).collect();
        let count = changes.len();
        if count > 0 {
            let edits = changes.iter().map(|c| (c.photo, c.after.clone())).collect();
            self.editing.history.push(Step::Edits(changes));
            self.restore(edits, cx);
        }
        count
    }

    fn restore(&mut self, edits: Vec<(u32, Edit)>, cx: &mut Context<Self>) {
        self.library.set_edits(edits);
        self.sync_table();
        if let Some(photo) = self.current() {
            self.editing.now = self.edit_of(photo);
            self.stage.borrow_mut().show_edit(&self.editing.now);
            self.make_previews(cx);
        }
        cx.notify();
    }

    /// Forgets photos that are gone, because others may get their numbers.
    pub fn forget_dropped(&mut self) {
        let dropped: HashSet<u32> = self.library.take_dropped().into_iter().collect();
        if dropped.is_empty() {
            return;
        }
        self.forget_gathered(&dropped);
        self.prompting.forget();
        self.improving.forget();
        if let Some(show) = &mut self.stage.borrow_mut().show {
            show.forget(&dropped);
        }
        self.movie.forget(&dropped);
        if let Some(Dialog::Export(_, photos) | Dialog::Movie(Plan { photos, .. })) =
            &mut self.dialog
        {
            photos.retain(|photo| !dropped.contains(photo));
        }
        self.editing.history.retain(|step| match step {
            Step::Edits(changes) => {
                changes.retain(|change| !dropped.contains(&change.photo));
                !changes.is_empty()
            }
            Step::Marks(changes) => {
                changes.retain(|change| !dropped.contains(&change.photo));
                !changes.is_empty()
            }
            // Files can always go back to where they were, and no face gets the number
            // of one that's gone.
            Step::Trash(_) | Step::Decline(_) | Step::People(_) => true,
            Step::Shared { .. } | Step::Renamed { .. } | Step::Removed(_) => true,
            Step::Tray { before, after } => {
                before.retain(|photo| !dropped.contains(photo));
                after.retain(|photo| !dropped.contains(photo));
                before != after
            }
            Step::Cloud { photos, .. } | Step::Spare { photos, .. } => {
                photos.retain(|photo| !dropped.contains(photo));
                !photos.is_empty()
            }
        });
        self.awaited = self.awaited.filter(|(photo, _)| !dropped.contains(photo));
    }

    pub fn undo(&mut self, back: bool, cx: &mut Context<Self>) {
        self.commit(cx);
        self.forget_dropped();
        let history = &mut self.editing.history;
        let step = if back { history.undo() } else { history.redo() };
        let Some(step) = step.cloned() else { return };
        let photos: Vec<u32> = match step {
            Step::Cloud {
                source,
                change,
                photos,
            } => {
                let change = if back { change.opposite() } else { change };
                self.library.change_again(source, change, photos);
                // It says so once that's done, wherever the user is then.
                return;
            }
            // So do these.
            Step::Shared { source, links, on } => {
                return self.library.set_shared(source, links, on != back, true);
            }
            Step::Renamed { album, before, now } => {
                let name = if back { before } else { now };
                return self.library.rename_album(album, &name, true);
            }
            Step::Removed(albums) => return self.library.remove_albums(albums, !back, true),
            Step::People(before) => return self.undo_people(before, back, cx),
            Step::Tray { before, after } => {
                return self.set_tray(if back { before } else { after }, cx);
            }
            Step::Decline(ideas) => {
                self.set_declined(&ideas, !back);
                self.say(
                    if back {
                        "Suggested again"
                    } else {
                        "Never again"
                    },
                    cx,
                );
                return;
            }
            Step::Spare { photos, page } => {
                let faulty = page.map(|(before, after)| if back { before } else { after });
                let is_seen = match faulty {
                    Some(faulty) => self.spare_again(&photos, &faulty, !back, cx),
                    None => {
                        self.library.spare(photos.clone(), !back);
                        self.weigh_again(cx);
                        false
                    }
                };
                if !is_seen {
                    let them = crate::text::photos(photos.len() as u32);
                    self.say(
                        match back {
                            true => format!("{them} may be suggested again"),
                            false => format!("{them} won't be suggested again"),
                        },
                        cx,
                    );
                    return;
                }
                photos
            }
            Step::Trash(files) => {
                // Going to the Trash again needs the question again.
                history.retain(|step| !matches!(step, Step::Trash(f) if *f == files));
                let photos = files.iter().map(|file| file.photo).collect();
                self.put_back(files, cx);
                photos
            }
            Step::Edits(changes) => {
                let edit = |change: &Change<Edit>| {
                    let edit = if back { &change.before } else { &change.after };
                    (change.photo, edit.clone())
                };
                self.restore(changes.iter().map(edit).collect(), cx);
                changes.iter().map(|change| change.photo).collect()
            }
            Step::Marks(changes) => {
                let mark = |change: &Change<Mark>| {
                    let mark = if back { change.before } else { change.after };
                    (change.photo, mark)
                };
                self.library.set_marks(changes.iter().map(mark).collect());
                self.weigh_again(cx);
                changes.iter().map(|change| change.photo).collect()
            }
        };
        // Nothing should change without being seen.
        if self.current().is_none_or(|photo| !photos.contains(&photo)) {
            self.go_to(photos[0], photos.len() == 1, cx);
        }
        cx.notify();
    }

    /// Shows a photo in the grid, or opens it if another one is. If the filter
    /// is still hiding it, that waits until it's back.
    pub fn go_to(&mut self, photo: u32, select: bool, cx: &mut Context<Self>) {
        let position = self.stage.borrow().grid.position_of(photo);
        let Some(position) = position else {
            let arrival = if select {
                Arrival::Selected
            } else {
                Arrival::Seen
            };
            self.awaited = Some((photo, arrival));
            return;
        };
        if self.current().is_some() {
            self.open_photo(photo, cx);
            return;
        }
        self.with_stage(cx, |stage| {
            if select {
                stage.grid.selection.only(photo);
            }
            stage.grid.camera.reveal(position);
        });
        self.look_up(cx);
    }

    /// Copies photos for other apps, and the edits of one for others here.
    pub fn copy(&mut self, cx: &mut Context<Self>) {
        self.copy_edits(cx);
        self.copy_photos(self.targets(), Recipe::default(), cx);
    }

    pub fn copy_edits(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        let cursor = self.stage.borrow().grid.selection.cursor();
        if let Some(photo) = self.current().or(cursor) {
            self.editing.copied = Some(self.edit_of(photo));
            cx.notify();
        }
    }

    pub fn copied(&self) -> Option<&Edit> {
        self.editing.copied.as_ref()
    }

    /// Makes photos look like the one copied from. Crops stay as they are, unless
    /// groups are given.
    pub fn paste(&mut self, groups: Option<&[Group]>, cx: &mut Context<Self>) {
        let Some(copied) = self.editing.copied.clone() else {
            return;
        };
        let wanted = |group: &Group| match groups {
            Some(groups) => groups.contains(group),
            None => *group != Group::Frame,
        };
        let groups: Vec<Group> = Group::ALL.into_iter().filter(wanted).collect();
        self.each(cx, |edit| {
            for &group in &groups {
                edit.take(group, &copied);
            }
        });
    }

    /// Asks which groups to paste.
    pub fn choose_paste(&mut self, cx: &mut Context<Self>) {
        let Some(copied) = &self.editing.copied else {
            return;
        };
        let mut groups: Vec<Group> = Group::ALL.into_iter().collect();
        groups.retain(|&group| group != Group::Frame && copied.has(group));
        self.dialog = Some(Dialog::Paste(groups));
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        self.stop_cropping();
        self.each(cx, |edit| *edit = Edit::default());
    }

    pub fn rotate(&mut self, right: bool, cx: &mut Context<Self>) {
        self.each(cx, |edit| {
            if right {
                edit.frame.turn_right();
            } else {
                edit.frame.turn_left();
            }
        });
    }

    pub fn mirror(&mut self, cx: &mut Context<Self>) {
        self.each(cx, |edit| edit.frame.mirror());
    }

    pub fn start_cropping(&mut self, cx: &mut Context<Self>) {
        if self.editing.crop.is_some() {
            self.finish_cropping(true, cx);
            return;
        }
        if self.current().is_none() {
            self.open_selected(cx);
        }
        let Some(photo) = self.current() else { return };
        if !self.can_edit(&[photo], cx) {
            return;
        }
        self.commit(cx);
        self.leave_table();
        self.stop_choosing_focus();
        self.editing.crop = Some(Cropping {
            shape: None,
            start: self.editing.now.frame,
        });
        if let Some(viewer) = &mut self.stage.borrow_mut().viewer {
            viewer.cropping.go(true);
            viewer.compare = Compare::No;
            viewer.lens.show_whole();
        }
        cx.notify();
    }

    /// Leaves crop mode, and optionally undoes what was done in it.
    pub fn finish_cropping(&mut self, keep: bool, cx: &mut Context<Self>) {
        self.commit(cx);
        if let Some(crop) = self.editing.crop.filter(|_| !keep) {
            self.set(cx, |edit| edit.frame = crop.start);
        }
        self.stop_cropping();
        cx.notify();
    }

    fn stop_cropping(&mut self) {
        self.editing.crop = None;
        if let Some(viewer) = &mut self.stage.borrow_mut().viewer {
            viewer.cropping.go(false);
        }
    }

    /// Size of the open photo before any edit, once that's known.
    pub fn full_size(&self) -> Option<(u32, u32)> {
        let stage = &mut *self.stage.borrow_mut();
        let photo = stage.viewer.as_ref()?.photo;
        Some(stage.pictures.get(photo)?.full)
    }

    /// Whether the open photo is a larger version, and its own pixels are there as well.
    pub fn has_other_pixels(&self) -> bool {
        let stage = &mut *self.stage.borrow_mut();
        let photo = stage.viewer.as_ref().map(|viewer| viewer.photo);
        let picture = photo.and_then(|photo| stage.pictures.get(photo));
        picture.is_some_and(|picture| picture.has_own)
    }

    /// Crops to a shape, or lets it change freely.
    pub fn crop_to(&mut self, shape: Option<f32>, cx: &mut Context<Self>) {
        let (Some(crop), Some(size)) = (self.editing.crop, self.full_size()) else {
            return;
        };
        self.editing.crop = Some(Cropping { shape, ..crop });
        match shape {
            Some(shape) => self.set(cx, |edit| {
                edit.frame.crop = edit.frame.fitted(size);
                edit.frame.crop_to(shape, size);
            }),
            None => cx.notify(),
        }
    }

    pub fn compare(&mut self, compare: Compare, cx: &mut Context<Self>) {
        if self.editing.crop.is_some() {
            return;
        }
        if compare != Compare::Original {
            self.leave_table();
        }
        if let Some(viewer) = &mut self.stage.borrow_mut().viewer {
            let same = std::mem::discriminant(&viewer.compare) == std::mem::discriminant(&compare);
            viewer.compare = if same { Compare::No } else { compare };
        }
        cx.notify();
    }

    /// A tap switches the original on or off. Holding the key shows it until
    /// it's let go.
    pub fn hold_original(&mut self, down: bool, cx: &mut Context<Self>) {
        if down && self.editing.held.is_none() {
            self.editing.held = Some(Instant::now());
            self.compare(Compare::Original, cx);
        } else if !down && self.editing.held.take().is_some_and(|t| t.elapsed() > TAP) {
            let showing = {
                let stage = self.stage.borrow();
                let viewer = stage.viewer.as_ref();
                viewer.is_some_and(|v| v.compare == Compare::Original)
            };
            if showing {
                self.compare(Compare::Original, cx);
            }
        }
    }

    /// Shows a look while the mouse is over it.
    pub fn try_edit(&mut self, edit: Option<Edit>, cx: &mut Context<Self>) {
        if self.editing.before.is_some() || self.editing.trying == edit {
            return;
        }
        self.editing.trying = edit;
        let shown = self.editing.trying.as_ref().unwrap_or(&self.editing.now);
        self.stage.borrow_mut().show_edit(shown);
        cx.notify();
    }

    /// Moves the control under the mouse a little.
    pub fn nudge(&mut self, up: bool, large: bool, cx: &mut Context<Self>) {
        let Some(control) = self.editing.pointed else {
            return self.climb(up, cx);
        };
        let by = control.step(large) * if up { 1.0 } else { -1.0 };
        self.set(cx, |edit| {
            // Lands on round numbers.
            let value = control.get(edit) + by;
            control.set(edit, (value / by).round() * by);
        });
    }

    pub fn start_typing(&mut self, what: Field, text: String, cx: &mut Context<Self>) {
        self.editing.typing = Some(Typing {
            what,
            text,
            fresh: true,
        });
        cx.notify();
    }

    /// Handles a key while typing. Returns whether it was for that.
    pub fn type_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(typing) = &mut self.editing.typing else {
            return false;
        };
        let key = &event.keystroke;
        match key.key.as_str() {
            "tab" if typing.what == Field::Album => self.next_album_place(cx),
            "enter" | "tab" => self.finish_typing(true, cx),
            "escape" => self.give_up_typing(cx),
            "up" if typing.what == Field::Album => self.step_album(-1),
            "up" if typing.what == Field::Person => self.step_guess(-1),
            "down" if typing.what == Field::Person => self.step_guess(1),
            "down" if typing.what == Field::Album => self.step_album(1),
            "backspace" => {
                if std::mem::take(&mut typing.fresh) {
                    typing.text.clear();
                }
                typing.text.pop();
            }
            _ => {
                let typed = key.key_char.as_deref().unwrap_or_default();
                if key.modifiers.secondary(cx) || typed.is_empty() {
                    return false;
                }
                if std::mem::take(&mut typing.fresh) {
                    typing.text.clear();
                }
                let most = match typing.what {
                    Field::Search | Field::Album | Field::Person | Field::AlbumName => 100,
                    _ => 40,
                };
                if typing.text.chars().count() < most {
                    typing.text.push_str(typed);
                }
            }
        }
        if !matches!(key.key.as_str(), "up" | "down" | "tab") {
            self.album_typed();
            self.person_typed();
            self.title_typed(cx);
            self.search_typed(cx);
        }
        cx.notify();
        true
    }

    pub fn finish_typing(&mut self, keep: bool, cx: &mut Context<Self>) {
        let Some(typing) = self.editing.typing.take() else {
            return;
        };
        match typing.what {
            Field::Value(control) => {
                if let Some(value) = control.parse(&typing.text).filter(|_| keep) {
                    self.set(cx, |edit| control.set(edit, value));
                }
            }
            Field::LookName => {
                self.dialog = None;
                let name = typing.text.trim();
                if keep && !name.is_empty() {
                    self.save_look(name.to_owned(), cx);
                }
            }
            Field::Album => {
                if let Some(Dialog::Album(choice)) = self.dialog.take().filter(|_| keep) {
                    self.add_to_album(choice, &typing.text, cx);
                }
            }
            Field::AlbumName => {
                let name = typing.text.trim();
                if let Some(Dialog::Rename(album)) = self.dialog.take()
                    && keep
                    && !name.is_empty()
                {
                    self.library.rename_album(album, name, false);
                }
            }
            Field::Person => match self.dialog.take() {
                Some(Dialog::Person(naming)) if keep => {
                    self.finish_naming(naming, &typing.text, cx);
                }
                Some(Dialog::Person(naming)) => self.leave_naming(&naming, cx),
                other => self.dialog = other,
            },
            Field::Title => self.set_title(keep.then_some(&*typing.text), cx),
            Field::PageSize if keep => self.set_page_size(&typing.text, cx),
            Field::PageSize => {}
            Field::Search if keep => self.search(&typing.text, cx),
            // What's on screen can stay there.
            Field::Search => self.go_on_searching(cx),
        }
        cx.notify();
    }

    /// Stops typing as if it had never begun.
    fn give_up_typing(&mut self, cx: &mut Context<Self>) {
        let typing = self.editing.typing.as_ref();
        if typing.is_some_and(|typing| typing.what == Field::Search) {
            self.take_back_search(cx);
        }
        self.finish_typing(false, cx);
    }

    /// Asks for a name for the open photo's settings.
    pub fn name_look(&mut self, cx: &mut Context<Self>) {
        let edit = &self.editing.now;
        if self.current().is_none() || edit.flattened().is_default() {
            return;
        }
        let name = edit.look.as_ref().map(|look| format!("My {}", look.name));
        self.dialog = Some(Dialog::SaveLook);
        self.start_typing(Field::LookName, name.unwrap_or("My Look".into()), cx);
    }

    fn save_look(&mut self, name: String, cx: &mut Context<Self>) {
        let preset = pica_edit::looks::Preset {
            name,
            adjust: Arc::new(self.editing.now.flattened()),
        };
        self.library.save_look(preset.clone());
        self.editing.kind = usize::MAX;
        self.set(cx, |edit| {
            edit.look = Some(preset.look(1.0));
            edit.adjust = Default::default();
        });
        self.make_previews(cx);
    }

    pub fn delete_look(&mut self, name: &str, cx: &mut Context<Self>) {
        self.library.delete_look(name);
        cx.notify();
    }

    pub fn ask_export(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.ask_how_to_export(self.targets(), cx);
    }

    pub fn ask_how_to_export(&mut self, photos: Vec<u32>, cx: &mut Context<Self>) {
        if !photos.is_empty() {
            let last = self.library.setting(RECIPE);
            let last = last.and_then(|recipe| serde_json::from_str(&recipe).ok());
            self.dialog = Some(Dialog::Export(last.unwrap_or_default(), photos));
            cx.notify();
        }
    }

    /// Saves photos as new files, in a folder the user picks.
    pub fn export(&mut self, recipe: Recipe, photos: Vec<u32>, cx: &mut Context<Self>) {
        self.keep_recipe(&recipe);
        let options = PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Export Here".into()),
        };
        choose(options, cx, move |this, mut paths, _| {
            if let Some(folder) = paths.pop() {
                this.library.export(photos, &folder, recipe);
            }
        });
    }

    /// Starts with that the next time.
    pub fn keep_recipe(&self, recipe: &Recipe) {
        if let Ok(recipe) = serde_json::to_string(recipe) {
            self.library.set_setting(RECIPE, &recipe);
        }
    }

    /// Goes back one step: out of whatever was started last.
    pub fn back(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.drag = None::<Drag>;
        if self.is_far() && self.dialog.is_none() {
            self.with_show(cx, |show| show.come_back(false));
        } else if self.is_showing() && self.dialog.is_none() {
            self.stop_show(false, cx);
        } else if self.is_making() && self.dialog.is_none() {
            if self.editing.typing.is_some() {
                self.finish_typing(false, cx);
            } else if !self.cancel_piece(cx) {
                self.close_collage(cx);
            }
        } else if let Some(dialog) = self.dialog.take() {
            self.editing.typing = None;
            match dialog {
                Dialog::Trash(_, Some(before)) => self.stop_showing_rejects(before, cx),
                Dialog::SignIn => self.library.cancel_sign_in(),
                Dialog::Movie(plan) => self.drop_movie_plan(&plan, cx),
                Dialog::Model(Model::Depth) => self.resume_show(cx),
                _ => {}
            }
        } else if self.editing.typing.is_some() {
            self.give_up_typing(cx);
        } else if self.editing.crop.is_some() {
            self.finish_cropping(false, cx);
        } else if self.blurring.choosing {
            self.stop_choosing_focus();
        } else if self.is_comparing() {
            self.compare_photos(cx);
        } else if self.is_around() {
            self.leave_around(cx);
        } else if self.current().is_some() {
            // If the panel came with the photo, it leaves with it.
            let panel = self.stage.borrow().panel.is_on();
            if panel && !self.has(Setting::EditAtOnce) {
                self.stage.borrow_mut().panel.go(false);
            } else {
                self.close_photo(cx);
            }
        } else if self.is_gathering() {
            self.stop_gathering(cx);
        } else if self.stage.borrow().grid.selection.count() > 0 {
            self.deselect(cx);
        } else if self.browsing.places {
            self.toggle_places(cx);
        } else if self.auto().is_some() {
            self.change_filter(cx, |filter| filter.auto = None);
        } else if !self.go_out(cx) {
            self.show_all(cx);
        }
        cx.notify();
    }

    pub fn channel(&self) -> Channel {
        Channel::ALL[self.editing.channel]
    }
}

/// Small pictures for the looks, by name.
pub type Images = HashMap<String, Arc<gpui::RenderImage>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_well_and_can_be_typed_back() {
        let text = |slider, value| Control::Slider(slider).text(value);
        assert_eq!(text(Slider::EXPOSURE, 0.35), "+0.35");
        assert_eq!(text(Slider::EXPOSURE, -1.0), "-1.00");
        assert_eq!(text(Slider::CONTRAST, 0.2), "+20");
        assert_eq!(text(Slider::CONTRAST, -0.0001), "0");
        assert_eq!(text(Slider::GRAIN, 0.5), "50");
        assert_eq!(text(Slider::SHADOW_HUE, 0.5), "180°");
        assert_eq!(Control::Angle.text(-1.25), "-1.2°");
        for control in Slider::all()
            .map(Control::Slider)
            .chain([Control::Amount, Control::Angle])
        {
            let (low, high) = control.range();
            for value in [low, 0.0, high * 0.4, high] {
                let back = control.parse(&control.text(value)).unwrap();
                assert!((back - value).abs() < 0.051, "{control:?} {value} {back}");
            }
        }
        assert_eq!(Control::Amount.parse(" 50% "), Some(0.5));
        assert_eq!(Control::Angle.parse("1,5"), Some(1.5));
        assert_eq!(Control::Angle.parse("a lot"), None);
    }

    #[test]
    fn controls_stay_in_range() {
        let mut edit = Edit::default();
        Control::Slider(Slider::TINT).set(&mut edit, 7.0);
        Control::Angle.set(&mut edit, -90.0);
        // There's no look to have more or less of.
        Control::Amount.set(&mut edit, 0.5);
        assert_eq!(edit.adjust.get(Slider::TINT), 1.0);
        assert_eq!((edit.frame.angle, edit.look), (-MOST_ANGLE, None));
    }
}
