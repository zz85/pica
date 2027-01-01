//! The ways to look at a library: squares, whole photos in rows, what happened, a
//! line of time, or a map. And stacks, where one photo stands for several.

use crate::{
    clean, map,
    settings::Setting,
    suggest::Page,
    text, timeline, why,
    window::{ACCENT, BORDER, Pica, SECONDARY},
};
use gpui::{Context, Div, IntoElement, SharedString, div, prelude::*, px, rgb};
use pica_grid::{Caption, Captions, Grid, List, Style};
use pica_library::{EVERYTHING, Event, Fault, Kind, Library, Part, Show, Stack, View, dates};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Arrangement {
    #[default]
    Grid,
    Gallery,
    Events,
    Timeline,
    Map,
}

/// What the catalog calls the arrangement that was used last.
const SETTING: &str = "arrangement";
/// Whether lists and the timeline begin with what happened first.
const ORDER: &str = "oldest first";
/// Whether the timeline shows time in which nothing was taken.
const GAPS: &str = "timeline gaps";
/// Whether everything is there when the app starts, or only the library.
const HOME: &str = "home";
const ALL: &str = "everything";

impl Arrangement {
    pub const ALL: [Self; 5] = [
        Self::Grid,
        Self::Gallery,
        Self::Events,
        Self::Timeline,
        Self::Map,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::Gallery => "Gallery",
            Self::Events => "Events",
            Self::Timeline => "Timeline",
            Self::Map => "Map",
        }
    }

    pub fn show(self) -> Show {
        match self {
            Self::Grid | Self::Gallery | Self::Timeline | Self::Map => Show::Photos,
            Self::Events => Show::Events,
        }
    }

    /// How the grid shows a part of the library.
    pub fn style(self, part: &Part, show: Show) -> Style {
        match (show, self) {
            (Show::Events | Show::Albums(_), _) => Style::Cards,
            // What's compared belongs next to each other, and to see it whole.
            _ if matches!(part, Part::Faulty(_)) => Style::Rows,
            // What's found comes in the order of how well it fits.
            (_, Self::Timeline) if !matches!(part, Part::Found(_)) => Style::Timeline,
            // What was opened there is shown as photos.
            (_, Self::Map) if matches!(part, Part::Among(_)) => Style::Squares,
            (_, Self::Map) => Style::Map,
            (Show::Photos, Self::Grid) => Style::Squares,
            _ => Style::Rows,
        }
    }
}

/// What to call an event, and what else to say about it.
pub fn caption(event: &Event) -> Caption {
    let days = text::days(event.days);
    let photos = text::photos(event.photos);
    match (&event.name, &event.near) {
        (Some(name), _) => Caption {
            title: match name.is_empty() {
                true => "No name".into(),
                false => name.clone(),
            },
            detail: format!("{days} · {photos}"),
        },
        (None, Some(near)) => Caption {
            title: days,
            detail: format!("{near} · {photos}"),
        },
        (None, None) => Caption {
            title: days,
            detail: photos,
        },
    }
}

/// What the grid needs to know about a view.
pub fn list(view: &Arc<View>) -> List {
    let of = view.clone();
    let captions: Captions = Arc::new(move |number| {
        let event = of.events.get(number as usize);
        let caption = event.map_or(Caption::default(), caption);
        match (of.show, &of.part, event) {
            // People and places are there all the time.
            (Show::Albums(Kind::Album), Part::All | Part::Ideas(_), _) => caption,
            (_, Part::Faulty(faulty), Some(event)) => Caption {
                detail: match faulty.fault {
                    Fault::Double | Fault::Similar => text::days(event.days),
                    _ => text::photos(event.photos),
                },
                ..caption
            },
            (Show::Albums(_), _, Some(event)) | (_, Part::Found(_), Some(event)) => Caption {
                detail: text::photos(event.photos),
                ..caption
            },
            _ => caption,
        }
    });
    let mut list = List {
        captions: Some(captions),
        names: Some(timeline::names(view)),
        details: Some(timeline::details(view)),
        together: Some(map::together(view)),
        doubtful: clean::doubtful(&view.part),
        remarks: why::remarks(&view.part),
        ..List::from(&**view)
    };
    if let Show::Event(_) = view.show {
        // The toolbar says it already.
        list.sections = Arc::default();
    }
    list
}

/// Where to go in a view that shows something else than the one before, given a
/// photo that was in it and the day it was taken.
pub fn same_place(view: &View, photo: u32, day: i32) -> Option<u32> {
    if let Some(at) = view.photos.iter().position(|p| *p == photo) {
        return Some(at as u32);
    }
    // They are sorted by time, and so are events.
    let before = |(first, last): (i32, i32)| match view.oldest_first {
        true => last < day,
        false => first > day,
    };
    let at = match view.show {
        Show::Events => view.events.partition_point(|event| before(event.days)),
        _ => (view.taken).partition_point(|taken| before((dates::day(*taken), dates::day(*taken)))),
    };
    let last = view.photos.len().checked_sub(1)?;
    Some(at.min(last) as u32)
}

/// The photo that's shown for one that's folded away.
pub fn best_of(library: &Library, grid: &Grid, photo: u32) -> Option<u32> {
    let shown = |photo: &u32| {
        let position = grid.position_of(*photo)?;
        grid.list().stacks.get(position as usize)
    };
    let folded = |photo: &u32| matches!(shown(photo), Some(Stack::Folded(_)));
    library.stack_of(photo).into_iter().find(folded)
}

impl Pica {
    /// Goes on as it was when the app was closed.
    pub fn restore_view(&mut self) {
        let name = self.library.setting(SETTING);
        let same = |a: &Arrangement| Some(a.name()) == name.as_deref();
        self.arrangement = Arrangement::ALL.into_iter().find(same).unwrap_or_default();
        self.fold_stacks();
        let oldest_first = self.library.setting(ORDER).as_deref() == Some("on");
        self.library.begin_with_oldest(oldest_first);
        self.library.show_part(self.arrangement.show());
        let sources = self.library.status().sources;
        let everything = match self.library.setting(HOME).as_deref() {
            Some(home) => home == ALL,
            // Nothing is part of the library yet.
            None => !sources.is_empty() && !sources.iter().any(|source| source.kept),
        };
        if everything {
            // Even if a folder that was asked for is on screen before that.
            self.browsing.unfolded.insert(EVERYTHING);
            if self.library.shown().0.is_none() {
                self.library.show(Some(EVERYTHING));
            }
        }
    }

    /// Shows one source, everything, or the library.
    pub fn show_source(&self, source: Option<i64>) {
        match source {
            Some(EVERYTHING) => self.library.set_setting(HOME, ALL),
            None => self.library.set_setting(HOME, "library"),
            // Single sources come and go.
            Some(_) => {}
        }
        self.library.show(source);
    }

    /// Whether each photo stands for an event or an album. Then there's nothing to
    /// do with it but open that.
    pub fn is_overview(&self) -> bool {
        matches!(self.view.show, Show::Events | Show::Albums(_))
    }

    pub fn set_arrangement(&mut self, to: Arrangement) {
        self.arrangement = to;
        self.library.set_setting(SETTING, to.name());
    }

    pub fn arrange(&mut self, to: Arrangement, cx: &mut Context<Self>) {
        let page = self.page();
        if page == Some(Page::CleanUp) {
            return;
        }
        self.set_arrangement(to);
        let from_map = to == Arrangement::Map && matches!(self.view.part, Part::Among(_));
        if page == Some(Page::Albums) || from_map {
            self.go_out(cx);
        } else if self.library.shown().2 != to.show() {
            // The rest happens once the library has found out what that is.
            self.library.show_part(to.show());
        } else {
            let style = to.style(&self.view.part, self.view.show);
            self.with_stage(cx, |stage| stage.grid.camera.set_style(style));
        }
        cx.notify();
    }

    /// Whether what's shown is sorted by time. What was found begins with what fits
    /// best, and people with those who are there most.
    pub fn can_turn_around(&self) -> bool {
        !matches!(self.view.part, Part::Found(_) | Part::Faulty(_))
            && !matches!(self.view.show, Show::Albums(kind) if kind != Kind::Album)
    }

    /// Has everything begin at the other end of time.
    pub fn turn_around(&mut self, cx: &mut Context<Self>) {
        let oldest_first = self.library.setting(ORDER).as_deref() != Some("on");
        let value = if oldest_first { "on" } else { "off" };
        self.library.set_setting(ORDER, value);
        self.library.begin_with_oldest(oldest_first);
        let words = match oldest_first {
            true => "Oldest first",
            false => "Newest first",
        };
        self.say(words, cx);
    }

    /// Leaves out the time between photos on the timeline, or shows it again.
    pub fn skip_gaps(&mut self, cx: &mut Context<Self>) {
        if !self.is_timeline() {
            return;
        }
        let shown = self.library.setting(GAPS).as_deref() == Some("off");
        let value = if shown { "on" } else { "off" };
        self.library.set_setting(GAPS, value);
        self.set_gaps();
        cx.notify();
    }

    /// Does what the setting says.
    pub fn set_gaps(&self) {
        let skips = self.library.setting(GAPS).as_deref() == Some("off");
        let camera = &mut self.stage.borrow_mut().grid.camera;
        camera.timeline.skip_gaps(skips);
    }

    pub fn next_arrangement(&mut self, cx: &mut Context<Self>) {
        let all = Arrangement::ALL;
        let now = all.iter().position(|a| *a == self.arrangement).unwrap_or(0);
        self.arrange(all[(now + 1) % all.len()], cx);
    }

    /// Shows only what belongs to the same event as a photo.
    pub fn open_event(&mut self, photo: u32, cx: &mut Context<Self>) {
        self.library.show_part(Show::Event(photo));
        cx.notify();
    }

    /// The event that is open.
    pub fn event(&self) -> Option<&Event> {
        let inside = matches!(self.view.show, Show::Event(_));
        self.view.events.first().filter(|_| inside)
    }

    /// Selects everything below a heading. Clicking twice shows it by itself.
    pub fn click_heading(&mut self, section: u32, add: bool, twice: bool, cx: &mut Context<Self>) {
        let Some(event) = self.view.events.get(section as usize) else {
            return;
        };
        let run = self.view.positions(event);
        let photos = &self.view.photos[run.start as usize..run.end as usize];
        let Some(&first) = photos.first() else {
            return;
        };
        if twice && self.event().is_none() && self.page() != Some(Page::CleanUp) {
            self.open_event(first, cx);
            return;
        }
        let photos = photos.to_vec();
        self.with_stage(cx, |stage| {
            let grid = &mut stage.grid;
            let mut all = photos;
            if add {
                all.extend(grid.selection.among(grid.photos()));
            }
            grid.selection.range(&all, first);
        });
        self.look_up(cx);
    }

    /// How many shots a photo in the list stands for.
    pub fn stack_at(&self, photo: u32) -> Stack {
        let stage = self.stage.borrow();
        let position = stage.grid.position_of(photo);
        let stack = position.and_then(|at| stage.grid.list().stacks.get(at as usize));
        stack.copied().unwrap_or_default()
    }

    /// Shows all of a stack, or only the best one again.
    pub fn toggle_stack(&mut self, photo: u32, cx: &mut Context<Self>) {
        let unfold = !self.library.is_unfolded(photo);
        self.library.unfold(photo, unfold);
        cx.notify();
    }

    /// The same for the photo that's open, or was clicked last.
    pub fn toggle_this_stack(&mut self, cx: &mut Context<Self>) {
        let open = self.current();
        let cursor = self.stage.borrow().grid.selection.cursor();
        let cursor = cursor.filter(|_| !self.is_overview());
        // All of them are there while they're compared.
        let Some(photo) = open.or(cursor).filter(|_| !self.is_comparing()) else {
            return;
        };
        if open.is_some() && self.stack_at(photo) == Stack::No {
            let why = match self.has(Setting::Stacks) {
                true => "There are no similar shots of this one",
                false => "Stacks are off. ⇧S turns them on",
            };
            return self.say(why, cx);
        }
        self.toggle_stack(photo, cx);
    }

    pub fn toggle_stacks(&mut self, cx: &mut Context<Self>) {
        self.switch(Setting::Stacks, cx);
        let on = self.has(Setting::Stacks);
        self.say(if on { "Stacks" } else { "No stacks" }, cx);
    }

    /// What's shown, and how much of it there is.
    pub fn heading(&self) -> (SharedString, SharedString) {
        if let Some(event) = self.event() {
            let Caption { title, detail } = caption(event);
            return (title.into(), detail.into());
        }
        let title = self.source().map(|source| match source.service {
            Some(_) => source.drive.clone(),
            None => source.name.clone(),
        });
        let title = title.unwrap_or_else(|| match self.view.source {
            Some(_) => "All Photos".into(),
            None => "Library".into(),
        });
        let title = match self.part_name() {
            Some(part) => part.to_string(),
            None => title,
        };
        let view = &self.view;
        if matches!(view.part, Part::Faulty(_) | Part::Ideas(_)) {
            return (title.into(), self.suggesting.about.clone());
        }
        let all = match view.part {
            Part::Videos => text::videos(view.all),
            _ => text::photos(view.all),
        };
        let count = if let Some(kind) = self.albums_shown() {
            crate::browse::count(kind, view.events.len() as u32)
        } else if self.is_overview() {
            text::events(view.events.len() as u32)
        } else if view.filter.is_off() {
            // Those that are in a stack are there, too.
            all
        } else {
            let shown = view.events.iter().map(|event| event.photos).sum();
            format!("{} of {all}", text::thousands(shown))
        };
        let count = match &view.part {
            Part::Found(found) if let Some(service) = found.asking => {
                format!("{count}, and {service} is still looking")
            }
            _ => count,
        };
        (title.into(), count.into())
    }

    /// Chooses the arrangement.
    pub fn arrangements(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let one = |arrangement: Arrangement| -> gpui::Stateful<Div> {
            let on = arrangement == self.arrangement;
            div()
                .id(arrangement.name())
                .px(px(9.0))
                .h(px(20.0))
                .flex()
                .flex_none()
                .items_center()
                .rounded_md()
                .text_color(rgb(if on { 0xffffff } else { SECONDARY }))
                .when(on, |one| one.bg(rgb(BORDER)))
                .hover(|s| s.text_color(rgb(0xffffff)))
                .child(arrangement.name())
                .on_click(cx.listener(move |this, _, _, cx| this.arrange(arrangement, cx)))
        };
        div()
            .flex()
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .children(Arrangement::ALL.map(one))
    }

    /// Says where the list begins, and turns it around.
    pub fn order(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let words = match self.view.oldest_first {
            true => "Oldest first",
            false => "Newest first",
        };
        div()
            .id("order")
            .flex_none()
            // Neither has the rest of the toolbar move.
            .w(px(78.0))
            .text_center()
            .whitespace_nowrap()
            .text_color(rgb(SECONDARY))
            .hover(|s| s.text_color(rgb(0xffffff)))
            .child(words)
            .on_click(cx.listener(|this, _, _, cx| this.turn_around(cx)))
    }

    /// Says whether there are gaps on the timeline, and changes that.
    pub fn gaps(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let skips = self.stage.borrow().grid.camera.timeline.skips_gaps();
        div()
            .id("gaps")
            .flex_none()
            .w(px(78.0))
            .text_center()
            .whitespace_nowrap()
            .text_color(rgb(SECONDARY))
            .hover(|s| s.text_color(rgb(0xffffff)))
            .child(if skips { "Without gaps" } else { "With gaps" })
            .on_click(cx.listener(|this, _, _, cx| this.skip_gaps(cx)))
    }

    /// The way back from an event or album.
    pub fn way_back(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, name) = self.way_out()?;
        Some(
            div()
                .id("leave")
                .flex_none()
                .text_color(rgb(ACCENT))
                .hover(|s| s.text_color(rgb(0x3399ff)))
                .child(format!("‹ {name}"))
                .on_click(cx.listener(|this, _, _, cx| _ = this.go_out(cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(days: (i32, i32), name: Option<&str>, near: Option<&str>) -> Event {
        Event {
            first: 0,
            photos: 214,
            days,
            name: name.map(Into::into),
            near: near.map(Into::into),
            cover: 1,
        }
    }

    #[test]
    fn events_are_called_by_their_place_or_else_their_days() {
        let caption = |days, name, near| {
            let Caption { title, detail } = caption(&event(days, name, near));
            format!("{title} | {detail}")
        };
        assert_eq!(
            caption((0, 3), Some("Lisbon"), None),
            "Lisbon | 1–4 January 1970 · 214 photos"
        );
        assert_eq!(
            caption((0, 0), None, Some("Oslo")),
            "1 January 1970 | Oslo · 214 photos"
        );
        assert_eq!(caption((0, 0), None, None), "1 January 1970 | 214 photos");
    }

    #[test]
    fn the_same_place_is_found_in_another_view() {
        let days = [90, 80, 80, 70, 40, 40, 39];
        let photos = View {
            photos: Arc::new([10, 11, 12, 13, 14, 15, 16]),
            taken: days.iter().map(|day| *day as i64 * 86_400_000).collect(),
            ..View::default()
        };
        let at = |days, first| Event {
            first,
            ..event(days, None, None)
        };
        let events = View {
            photos: Arc::new([11, 15]),
            taken: Arc::new([80 * 86_400_000, 40 * 86_400_000]),
            events: Arc::new([at((70, 90), 0), at((39, 40), 1)]),
            show: Show::Events,
            ..View::default()
        };
        // To the event a photo is in, and back to the photo that stands for it.
        for (photo, day) in (10..17).zip(days) {
            let event = same_place(&events, photo, day).unwrap();
            assert_eq!(event, (day < 60) as u32, "{photo}");
            let cover = events.photos[event as usize];
            let back = same_place(&photos, cover, events.day(event).unwrap());
            assert_eq!(
                back,
                photos
                    .photos
                    .iter()
                    .position(|p| *p == cover)
                    .map(|p| p as u32)
            );
        }
        // One that's hidden is near others of that day.
        assert_eq!(same_place(&photos, 99, 75), Some(3));
        assert_eq!(same_place(&photos, 99, 0), Some(6));
        assert_eq!(same_place(&View::default(), 99, 0), None);
    }
}
