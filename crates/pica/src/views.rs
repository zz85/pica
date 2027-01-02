//! The ways to look at a library: squares, whole photos in rows, what happened, a
//! line of time, or a map. And stacks, where one photo stands for several.

use crate::{
    browse::{self, Arrival, Hop},
    clean, map,
    settings::Setting,
    suggest::Page,
    text, timeline, why,
    window::{ACCENT, BORDER, Pica, SECONDARY, called},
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

    pub fn name(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::Gallery => "Gallery",
            Self::Events => "Events",
            Self::Timeline => "Timeline",
            Self::Map => "Map",
        }
    }

    /// The one that's so many further, and after the last the first again.
    pub fn beside(self, by: isize) -> Self {
        let all = Self::ALL;
        let now = all.iter().position(|one| *one == self).unwrap_or(0);
        all[(now as isize + by).rem_euclid(all.len() as isize) as usize]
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
            // How long ago it was is above each row.
            (_, Self::Grid) if matches!(part, Part::OnDay(_)) => Style::Rows,
            // What's found comes in the order of how well it fits.
            (_, Self::Timeline) if !matches!(part, Part::Found(_)) => Style::Timeline,
            // What was opened there is shown as photos.
            (_, Self::Map) if matches!(part, Part::Among(_)) => Style::Squares,
            (_, Self::Map) => Style::Map,
            (_, Self::Grid) => Style::Squares,
            _ => Style::Rows,
        }
    }
}

/// What to call an event, and what else to say about it.
pub fn caption(event: &Event) -> Caption {
    let days = text::days(event.days());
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

/// The same for where that is: what's called by its name there, what was found, or how
/// long ago it was.
pub fn caption_in(view: &View, event: &Event) -> Caption {
    let caption = caption(event);
    match (view.show, &view.part) {
        (_, Part::OnDay(day)) => {
            let year = |day: i32| i32::from(dates::civil(day).0);
            let ago = year(*day) - year(event.days().1);
            let of = event.near.iter().map(String::as_str);
            let (days, photos) = (text::days(event.days()), text::photos(event.photos));
            let parts: Vec<&str> = [&*days].into_iter().chain(of).chain([&*photos]).collect();
            Caption {
                title: format!("{} ago", text::years(ago.unsigned_abs())),
                detail: parts.join(" · "),
            }
        }
        // People and places are there all the time.
        (Show::Albums(Kind::Album), Part::All | Part::Ideas(_)) => caption,
        (_, Part::Faulty(faulty)) => Caption {
            detail: match faulty.fault {
                Fault::Double | Fault::Similar => text::days(event.days()),
                _ => text::photos(event.photos),
            },
            ..caption
        },
        (Show::Albums(_), _) | (_, Part::Found(_)) => Caption {
            detail: text::photos(event.photos),
            ..caption
        },
        _ => caption,
    }
}

/// What the grid needs to know about a view.
pub fn list(view: &Arc<View>) -> List {
    let of = view.clone();
    let captions: Captions = Arc::new(move |number| {
        let event = of.events.get(number as usize);
        event.map_or(Caption::default(), |event| caption_in(&of, event))
    });
    let mut list = List {
        captions: Some(captions),
        names: Some(timeline::names(view)),
        details: Some(timeline::details(view)),
        together: Some(map::together(view)),
        doubtful: clean::doubtful(&view.part),
        remarks: why::remarks(view),
        ..List::from(&**view)
    };
    if let Show::Event(_) = view.show {
        // The toolbar says it already.
        list.sections = Arc::default();
    }
    list
}

/// Where to go in a view that shows something else than the one before, given a
/// photo that was in it and when it was taken.
pub fn same_place(view: &View, photo: u32, taken: i64) -> Option<u32> {
    if let Some(at) = view.photos.iter().position(|p| *p == photo) {
        return Some(at as u32);
    }
    // They are sorted by time, and so are events.
    let before = |(first, last): (i64, i64)| match view.oldest_first {
        true => last < taken,
        false => first > taken,
    };
    let at = match view.show {
        Show::Events => view.events.partition_point(|event| before(event.taken)),
        _ => view.taken.partition_point(|taken| before((*taken, *taken))),
    };
    let last = view.photos.len().checked_sub(1)?;
    Some(at.min(last) as u32)
}

/// All arrangements next to each other, and what happens when one is chosen.
pub fn arrangements(
    now: Arrangement,
    choose: impl Fn(&mut Pica, Arrangement, &mut Context<Pica>) + Copy + 'static,
    cx: &mut Context<Pica>,
) -> Div {
    let one = |arrangement: Arrangement| {
        let on = arrangement == now;
        let one = div()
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
            .on_click(cx.listener(move |this, _, _, cx| choose(this, arrangement, cx)));
        called(one, arrangement.name())
    };
    div()
        .flex()
        .flex_none()
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .children(Arrangement::ALL.map(one))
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

    /// The photo that was selected last.
    pub fn cursor(&self) -> Option<u32> {
        let selection = &self.stage.borrow().grid.selection;
        let cursor = selection.cursor();
        cursor.filter(|photo| selection.contains(*photo))
    }

    fn set_arrangement(&mut self, to: Arrangement) {
        let now = self.arrangement;
        if to == now {
            return;
        }
        if let Arrangement::Grid | Arrangement::Gallery = now {
            self.browsing.plain = now;
        }
        self.arrangement = to;
        self.library.set_setting(SETTING, to.name());
    }

    /// How to show a list to somebody who wants to see what's in it: neither as a map
    /// nor as a line.
    pub fn plain_arrangement(&self) -> Arrangement {
        match self.arrangement {
            now @ (Arrangement::Grid | Arrangement::Gallery) => now,
            // What was opened there looks like that.
            Arrangement::Events => Arrangement::Gallery,
            Arrangement::Timeline | Arrangement::Map => self.browsing.plain,
        }
    }

    /// Shows a list, arranged in some way. If it's there already, it only looks
    /// different then.
    pub fn show_list(&mut self, list: browse::List, to: Arrangement, cx: &mut Context<Self>) {
        self.set_arrangement(to);
        let is_here = list == self.library.shown()
            && (list.0, &list.1, list.2) == (self.view.source, &self.view.part, self.view.show);
        let style = to.style(&list.1, list.2);
        self.show_part_of(list.0, list.1, list.2, cx);
        if is_here {
            self.with_stage(cx, |stage| stage.grid.camera.set_style(style));
            self.go_to_awaited(cx);
        }
    }

    pub fn arrange(&mut self, to: Arrangement, cx: &mut Context<Self>) {
        let page = self.page();
        if page == Some(Page::CleanUp) {
            return;
        }
        self.set_arrangement(to);
        let shown = self.library.shown();
        // That's where the way back would have led.
        let is_back = |hop: &mut Hop| hop.from == shown && hop.to == shown && hop.view == Some(to);
        self.browsing.trail.pop_if(is_back);
        // An event that's open stays.
        let is_kept = matches!(shown.2, Show::Event(_)) && to != Arrangement::Events;
        if let Some(photo) = self.cursor().filter(|photo| self.is_on_map(*photo)) {
            // It would be anywhere otherwise.
            self.awaited = Some((photo, Arrival::Seen));
        }
        let from_map = to == Arrangement::Map && matches!(self.view.part, Part::Among(_));
        if page == Some(Page::Albums) || from_map {
            self.go_out(cx);
        } else if shown.2 != to.show() && !is_kept {
            // The rest happens once the library has found out what that is.
            self.library.show_part(to.show());
        } else {
            let style = to.style(&self.view.part, self.view.show);
            self.with_stage(cx, |stage| stage.grid.camera.set_style(style));
            self.go_to_awaited(cx);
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
        self.arrange(self.arrangement.beside(1), cx);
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
            let Caption { title, detail } = caption_in(&self.view, event);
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
        } else if let Part::OnDay(day) = view.part
            && view.filter.is_off()
        {
            let years = text::years(view.events.len() as u32);
            // Other days are in the title.
            match self.yearly.is_today(day) {
                true if view.all == 0 => text::date(day),
                true => format!("{} · {all} from {years}", text::date(day)),
                false => format!("{all} from {years}"),
            }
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
    pub fn arrangements(&self, cx: &mut Context<Self>) -> Div {
        arrangements(self.arrangement, Self::arrange, cx)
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

    const DAY: i64 = 86_400_000;

    fn event(days: (i32, i32), name: Option<&str>, near: Option<&str>) -> Event {
        Event {
            first: 0,
            photos: 214,
            taken: (i64::from(days.0) * DAY, i64::from(days.1) * DAY),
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
    fn what_was_taken_on_this_day_says_how_long_ago() {
        let on = |year, month, date| dates::from_civil(year, month, date).unwrap();
        let view = View {
            part: Part::OnDay(on(2026, 2, 28)),
            ..View::default()
        };
        let caption = |days, near| {
            let Caption { title, detail } = caption_in(&view, &event(days, None, near));
            format!("{title} | {detail}")
        };
        let day = on(2025, 2, 28);
        assert_eq!(
            caption((day, day), Some("Oslo")),
            "1 year ago | 28 February 2025 · Oslo · 214 photos"
        );
        let leap = (on(2024, 2, 28), on(2024, 2, 29));
        assert_eq!(
            caption(leap, None),
            "2 years ago | 28–29 February 2024 · 214 photos"
        );
    }

    #[test]
    fn the_same_place_is_found_in_another_view() {
        let days = [90, 80, 80, 70, 40, 40, 39];
        let photos = View {
            photos: Arc::new([10, 11, 12, 13, 14, 15, 16]),
            taken: days.iter().map(|day| *day as i64 * DAY).collect(),
            ..View::default()
        };
        let at = |days, first| Event {
            first,
            ..event(days, None, None)
        };
        let events = View {
            photos: Arc::new([11, 15]),
            taken: Arc::new([80 * DAY, 40 * DAY]),
            events: Arc::new([at((70, 90), 0), at((39, 40), 1)]),
            show: Show::Events,
            ..View::default()
        };
        // To the event a photo is in, and back to the photo that stands for it.
        for (photo, day) in (10..17).zip(days) {
            let event = same_place(&events, photo, i64::from(day) * DAY).unwrap();
            assert_eq!(event, (day < 60) as u32, "{photo}");
            let cover = events.photos[event as usize];
            let back = same_place(&photos, cover, events.taken[event as usize]);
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
        assert_eq!(same_place(&photos, 99, 75 * DAY), Some(3));
        assert_eq!(same_place(&photos, 99, 0), Some(6));
        assert_eq!(same_place(&View::default(), 99, 0), None);
    }
}
