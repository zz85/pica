//! What can be done with Pica's own albums themselves: give them another name, or remove
//! them. Those of a cloud library stay as they are.

use crate::{
    browse,
    dialog::{Dialog, typed},
    editing::Field,
    window::{Pica, button, overlay},
};
use gpui::{Context, Div, Stateful, div, prelude::*, px};
use pica_library::{Kind, Part};

impl Pica {
    /// Whether the page of albums is shown.
    fn is_albums_page(&self) -> bool {
        self.albums_shown() == Some(Kind::Album) && self.view.part == Part::All
    }

    /// The album whose photos are shown, if it's one of Pica's own.
    pub fn own_album_shown(&self) -> Option<i64> {
        match self.view.part {
            Part::Album(album) => Some(album).filter(|album| self.view.own.contains(album)),
            _ => None,
        }
    }

    /// Albums that are selected in a list of them, whoever's they are.
    pub fn chosen_albums(&self) -> Vec<i64> {
        if self.albums_shown().is_none() {
            return Vec::new();
        }
        let grid = &self.stage.borrow().grid;
        let photos = grid.selection.among(grid.photos());
        let at = photos.iter().filter_map(|photo| grid.position_of(*photo));
        at.filter_map(|at| self.view.albums.get(at as usize).copied())
            .collect()
    }

    /// Pica's own among the selected albums.
    fn chosen_own(&self) -> Vec<i64> {
        let mut albums = match self.is_albums_page() {
            true => self.chosen_albums(),
            false => Vec::new(),
        };
        albums.retain(|album| self.view.own.contains(album));
        albums
    }

    /// Why nothing can be done with the selected albums.
    fn say_why_not(&mut self, cx: &mut Context<Self>) {
        let words = match self.chosen_albums().is_empty() {
            true => "Select an album first",
            false => "This one is in a cloud library. Pica only changes its own albums",
        };
        self.say(words, cx);
    }

    /// Asks for another name for the selected album, or for the one on screen. Returns
    /// whether that's what the user can mean.
    pub fn rename_album(&mut self, cx: &mut Context<Self>) -> bool {
        let nothing = self.stage.borrow().grid.selection.count() == 0;
        let shown = self.own_album_shown();
        let shown = shown.filter(|_| nothing && self.current().is_none());
        if !self.is_albums_page() && shown.is_none() {
            return false;
        }
        match (shown, &self.chosen_own()[..]) {
            (Some(album), _) | (None, &[album]) => self.ask_album_name(album, cx),
            (None, []) => self.say_why_not(cx),
            (None, _) => self.say("Select only one album to rename it", cx),
        }
        true
    }

    fn ask_album_name(&mut self, album: i64, cx: &mut Context<Self>) {
        let name = match self.view.albums.iter().position(|one| *one == album) {
            Some(at) => self.view.events[at].name.clone(),
            None => self.view.name.clone(),
        };
        self.dialog = Some(Dialog::Rename(album));
        self.start_typing(Field::AlbumName, name.unwrap_or_default(), cx);
    }

    pub fn album_name_field(&self) -> Div {
        let typing = self.editing.typing.as_ref();
        typed(typing.filter(|typing| typing.what == Field::AlbumName))
    }

    /// Removes the selected albums from a list of them. Returns whether that's what is
    /// on screen.
    pub fn discard_albums(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.is_albums_page() {
            return false;
        }
        let albums = self.chosen_own();
        match albums.is_empty() {
            true => self.say_why_not(cx),
            false => self.library.remove_albums(albums, true, false),
        }
        true
    }

    /// What can be done with the selected albums.
    pub fn albums_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let albums = self.chosen_own();
        if albums.is_empty() || self.status.error.is_some() {
            return None;
        }
        let words = format!(
            "{} selected",
            browse::count(Kind::Album, albums.len() as u32)
        );
        let rename = button("rename", "Rename…").on_click(cx.listener(|this, _, _, cx| {
            this.rename_album(cx);
        }));
        let remove = button("remove", "Remove").on_click(cx.listener(|this, _, _, cx| {
            this.discard_albums(cx);
        }));
        Some(
            overlay()
                .bottom(px(10.0))
                .left(px(10.0))
                .right(px(10.0))
                .min_h(px(32.0))
                .flex()
                .items_center()
                .gap_3()
                .occlude()
                .child(div().flex_1().min_w_0().truncate().child(words))
                .when(albums.len() == 1, |bar| bar.child(rename))
                .child(remove),
        )
    }

    /// The button that gives the album on screen another name.
    pub fn rename_button(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let album = self.own_album_shown()?;
        Some(
            button("rename", "Rename…")
                .on_click(cx.listener(move |this, _, _, cx| this.ask_album_name(album, cx))),
        )
    }
}
