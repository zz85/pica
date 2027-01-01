//! On this day: what was taken on the same date in the years before, one year after
//! the other, and the closest days that have something, too.

use crate::{
    browse::Hop,
    text,
    views::Arrangement,
    window::{Pica, button, overlay},
};
use gpui::{AppContext as _, Context, FontWeight, IntoElement, Task, div, prelude::*, px};
use pica_library::{EVERYTHING, LookBack, Part, dates};
use std::time::{Duration, Instant};

/// How often to see whether it's tomorrow. A Mac that sleeps doesn't count hours.
const MINUTE: Duration = Duration::from_secs(60);
/// How long to wait before looking through a library that changes once more.
const FEWEST_REST: Duration = Duration::from_millis(500);
const LONGEST_REST: Duration = Duration::from_secs(60);

pub struct Yearly {
    today: i32,
    /// Whether it's always the same day.
    stands: bool,
    /// What there is for today, and for the day on screen.
    known: Vec<LookBack>,
    /// Looks for that, and rests afterwards.
    asking: Option<Task<()>>,
    is_asking: bool,
    /// The library has changed since the last time.
    is_stale: bool,
}

impl Yearly {
    /// Takes another day for today, if there is one.
    pub fn new(day: Option<i32>) -> Self {
        Self {
            today: day.unwrap_or_else(dates::today),
            stands: day.is_some(),
            known: Vec::new(),
            asking: None,
            is_asking: false,
            is_stale: false,
        }
    }

    fn known(&self, day: i32) -> Option<&LookBack> {
        self.known.iter().find(|known| known.day == day)
    }

    pub fn is_today(&self, day: i32) -> bool {
        day == self.today
    }

    /// How much there is for today.
    pub fn count(&self) -> u32 {
        self.known(self.today).map_or(0, |known| known.photos)
    }
}

impl Pica {
    /// The day that's looked back at.
    pub fn day_shown(&self) -> Option<i32> {
        match self.library.shown().1 {
            Part::OnDay(day) => Some(day),
            _ => None,
        }
    }

    /// Whether what's on the page isn't all known yet.
    #[cfg(feature = "shot")]
    pub fn is_looking_back(&self) -> bool {
        let yearly = &self.yearly;
        yearly.is_asking || yearly.is_stale && self.day_shown().is_some()
    }

    /// Notices when a new day begins.
    pub fn begin_days(&self, cx: &mut Context<Self>) {
        if self.yearly.stands {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MINUTE).await;
                let turn = this.update(cx, |this, cx| {
                    let today = dates::today();
                    if std::mem::replace(&mut this.yearly.today, today) != today {
                        this.follow_days(false, cx);
                        cx.notify();
                    }
                });
                if turn.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Finds out what there is for today and for the day on screen, if that isn't known
    /// or the library has changed.
    pub fn follow_days(&mut self, has_changed: bool, cx: &mut Context<Self>) {
        self.yearly.is_stale |= has_changed;
        if !self.status.ready || self.status.sources.is_empty() {
            self.yearly.is_stale = false;
            return;
        }
        let mut days = vec![self.yearly.today];
        days.extend(self.day_shown().filter(|day| *day != self.yearly.today));
        let yearly = &mut self.yearly;
        let is_known = days.iter().all(|day| yearly.known(*day).is_some());
        let can_wait = !yearly.is_stale || yearly.asking.is_some();
        if yearly.is_asking || is_known && can_wait {
            return;
        }
        (yearly.is_asking, yearly.is_stale) = (true, false);
        let look_back = self.library.look_back();
        let started = Instant::now();
        let found = cx.background_spawn(async move {
            // Asking the same again wouldn't help.
            let nothing = |day| LookBack {
                day,
                ..LookBack::default()
            };
            let look_back = |day| look_back(day).unwrap_or_else(|_| nothing(day));
            days.into_iter().map(look_back).collect::<Vec<_>>()
        });
        yearly.asking = Some(cx.spawn(async move |this, cx| {
            let known = found.await;
            let _ = this.update(cx, |this, cx| {
                this.yearly.is_asking = false;
                if this.yearly.known != known {
                    this.yearly.known = known;
                    cx.notify();
                }
                // It may be another day on screen by now.
                this.follow_days(false, cx);
            });
            let rest = (started.elapsed() * 20).clamp(FEWEST_REST, LONGEST_REST);
            cx.background_executor().timer(rest).await;
            let _ = this.update(cx, |this, cx| {
                this.yearly.asking = None;
                this.follow_days(false, cx);
            });
        }));
    }

    pub fn show_today(&mut self, cx: &mut Context<Self>) {
        self.show_day(self.yearly.today, cx);
    }

    /// Goes to the closest day before or after the one on screen that has something.
    pub fn next_day(&mut self, by: isize, cx: &mut Context<Self>) {
        let known = self.day_shown().and_then(|day| self.yearly.known(day));
        let next = known.and_then(|known| if by < 0 { known.before } else { known.after });
        if let Some(day) = next {
            self.show_day(day, cx);
        }
    }

    fn show_day(&mut self, day: i32, cx: &mut Context<Self>) {
        if self.current().is_some() {
            self.close_photo(cx);
        }
        // A line of years or a map wouldn't show much of it.
        let view = match self.arrangement {
            Arrangement::Timeline | Arrangement::Map if self.day_shown().is_none() => {
                self.plain_arrangement()
            }
            view => view,
        };
        let from = self.library.shown();
        let to = (Some(EVERYTHING), Part::OnDay(day), view.show());
        if from == to {
            return;
        }
        if !self.library.filter().is_off() {
            self.show_all(cx);
        }
        let hop = self.browsing.trail.last_mut();
        match hop.filter(|hop| hop.to == from) {
            // From one day to the next, the way back leads out of both.
            Some(hop) if matches!(from.1, Part::OnDay(_)) => hop.to = to.clone(),
            None if matches!(from.1, Part::OnDay(_)) => {}
            _ => {
                let name = self.heading().0;
                self.browsing.trail.push(Hop {
                    from,
                    name,
                    photo: None,
                    to: to.clone(),
                    view: Some(self.arrangement),
                });
            }
        }
        self.show_list(to, view, cx);
        self.follow_days(false, cx);
    }

    /// What to call the page for a day.
    pub fn day_title(&self, day: i32) -> String {
        match self.yearly.is_today(day) {
            true => "On This Day".into(),
            false => format!("On {}", text::date(day)),
        }
    }

    /// Why the page is empty.
    pub fn nothing_that_day(&self) -> Option<String> {
        let day = self.day_shown()?;
        let date = text::date(day);
        Some(format!(
            "There are no photos from {date} in the years before"
        ))
    }

    /// The day on screen, and where to go from there. It's there while nothing is
    /// selected.
    pub fn day_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let Part::OnDay(day) = self.view.part else {
            return None;
        };
        let unused = self.stage.borrow().grid.selection.count() == 0;
        if self.status.error.is_some() || !unused {
            return None;
        }
        let known = self.yearly.known(day);
        let (before, after) = known.map_or((None, None), |known| (known.before, known.after));
        let today = self.yearly.today;
        let go = |id: &'static str, label: String, to: i32| {
            button(id, label).on_click(cx.listener(move |this, _, _, cx| this.show_day(to, cx)))
        };
        let before = before.map(|day| go("before", format!("‹ {}", text::date(day)), day));
        let back = (day != today).then(|| go("today", "Today".into(), today));
        let after = after.map(|day| go("after", format!("{} ›", text::date(day)), day));
        Some(
            overlay()
                .bottom(px(10.0))
                .left(px(10.0))
                .right(px(10.0))
                .flex()
                .items_center()
                .gap_3()
                .occlude()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(text::date(day)),
                )
                .children(before)
                .children(back)
                .children(after),
        )
    }
}
