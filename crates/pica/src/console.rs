//! The console: what just happened, line by line, below the photos.

use crate::{
    dialog::chip,
    text,
    window::{BACKGROUND, BORDER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    ClipboardItem, Context, Div, FontWeight, IntoElement, Rgba, SharedString, Task,
    UniformListScrollHandle, div, prelude::*, px, rgb, uniform_list,
};
use pica_library::{
    log::{Line, Topic},
    stats::{Measure, Timings},
};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

pub const HEIGHT: f32 = 190.0;
const ROW: f32 = 16.0;
/// It looks for new lines this often.
const NEWS: Duration = Duration::from_millis(200);
/// How fast something comes in is an average of so many seconds.
const LATELY: i64 = 5;

/// Which lines to show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Which {
    #[default]
    All,
    Cloud,
    Problems,
}

const CHOICES: [(Which, &str); 3] = [
    (Which::All, "Everything"),
    (Which::Cloud, "Cloud"),
    (Which::Problems, "Problems"),
];

#[derive(Default)]
pub struct Console {
    pub open: bool,
    which: Which,
    lines: Arc<Vec<Arc<Line>>>,
    traffic: SharedString,
    /// How many lines there had been the last time.
    seen: Option<u64>,
    place: UniformListScrollHandle,
    following: Option<Task<()>>,
}

impl Console {
    /// How much of the window it takes.
    pub fn height(&self) -> f32 {
        if self.open { HEIGHT } else { 0.0 }
    }
}

impl Pica {
    pub fn toggle_console(&mut self, cx: &mut Context<Self>) {
        self.console.open = !self.console.open;
        self.console.following = None;
        if self.console.open {
            self.show_lines(self.console.which, cx);
            self.console.following = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(NEWS).await;
                    let updated = this.update(cx, |this, cx| {
                        if this.update_console() {
                            this.stage.borrow_mut().watch.quiet = true;
                            cx.notify();
                        }
                    });
                    if updated.is_err() {
                        return;
                    }
                }
            }));
        }
        cx.notify();
    }

    fn show_lines(&mut self, which: Which, cx: &mut Context<Self>) {
        (self.console.which, self.console.seen) = (which, None);
        self.update_console();
        self.console.place.scroll_to_bottom();
        cx.notify();
    }

    /// Returns whether there's anything new to show.
    fn update_console(&mut self) -> bool {
        let (stats, console) = (self.library.stats(), &mut self.console);
        let said = stats.log.said();
        let news = console.seen.replace(said) != Some(said);
        let loading = stats.log.loading.load(Ordering::Relaxed);
        let now = Line::new(Topic::App, "", "").at;
        // It's still coming in, or has just stopped.
        if !news && loading == 0 && console.traffic.is_empty() {
            return false;
        }
        let all = stats.log.lines();
        let traffic = traffic(&stats.now(), speed(&all, now), loading);
        let changed = news || *console.traffic != traffic;
        console.traffic = traffic.into();
        if news {
            // Someone who has scrolled up is reading.
            let follow = console.place.is_scrolled_to_end() != Some(false);
            let which = console.which;
            let wanted = |line: &Arc<Line>| match which {
                Which::All => true,
                Which::Cloud => line.topic == Topic::Cloud,
                Which::Problems => line.topic == Topic::Problem,
            };
            console.lines = Arc::new(all.into_iter().filter(wanted).collect());
            if follow {
                console.place.scroll_to_bottom();
            }
        }
        changed
    }

    fn copy_lines(&mut self, cx: &mut Context<Self>) {
        let lines: Vec<String> = self.console.lines.iter().map(|line| plain(line)).collect();
        // While the app works by itself, the clipboard is the user's.
        if !cfg!(feature = "shot") {
            cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        }
        self.say(format!("{} lines copied", lines.len()), cx);
    }

    pub fn console(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.console.open {
            return None;
        }
        let which = |(which, label): (Which, &'static str)| {
            chip(label, label, which == self.console.which)
                .on_click(cx.listener(move |this, _, _, cx| this.show_lines(which, cx)))
        };
        let bar = div()
            .h(px(30.0))
            .flex_none()
            .px(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .bg(rgb(PANEL))
            .border_y_1()
            .border_color(rgb(BORDER))
            .text_size(px(11.0))
            .child(
                div()
                    .pr(px(4.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Console"),
            )
            .children(CHOICES.map(which))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(6.0))
                    .truncate()
                    .text_right()
                    .text_color(rgb(0xb0b0b0))
                    .child(self.console.traffic.clone()),
            )
            .child(
                button("copy lines", "Copy")
                    .on_click(cx.listener(|this, _, _, cx| this.copy_lines(cx))),
            )
            .child(
                button("close console", "✕")
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_console(cx))),
            );
        let lines = self.console.lines.clone();
        let count = lines.len();
        let list = uniform_list("lines", count, move |range, _, _| {
            lines[range].iter().map(|line| row(line)).collect()
        });
        Some(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .w_full()
                .h(px(HEIGHT))
                .occlude()
                .flex()
                .flex_col()
                .bg(rgb(BACKGROUND))
                .child(bar)
                .child(
                    list.track_scroll(&self.console.place)
                        .flex_1()
                        .min_h_0()
                        .font_family("Menlo")
                        .text_size(px(10.5))
                        .line_height(px(ROW)),
                ),
        )
    }
}

fn row(line: &Line) -> Div {
    let color: Rgba = rgb(match line.topic {
        Topic::Cloud => 0xe6e6e6,
        Topic::App => 0xa0a0a0,
        Topic::Problem => 0xff8a80,
    });
    let quiet = |width: f32| {
        div()
            .w(px(width))
            .flex_none()
            .truncate()
            .text_color(rgb(SECONDARY))
    };
    let (bytes, took) = numbers(line);
    div()
        .w_full()
        .h(px(ROW))
        .px(px(10.0))
        .flex()
        .gap(px(10.0))
        .child(quiet(80.0).child(clock(line.at)))
        .child(quiet(90.0).child(line.who))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_color(color)
                .child(line.words.clone()),
        )
        .child(quiet(60.0).text_right().child(bytes))
        .child(quiet(60.0).text_right().child(took))
}

/// The bytes and the time, if there's any use for them.
fn numbers(line: &Line) -> (String, String) {
    let bytes = match line.bytes {
        0 => String::new(),
        bytes => text::bytes(bytes),
    };
    (bytes, line.took.map(text::took).unwrap_or_default())
}

/// The time of day.
fn clock(at: i64) -> String {
    let at = at.rem_euclid(86_400_000);
    let (seconds, millis) = (at / 1000, at % 1000);
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    format!("{hours:02}:{minutes:02}:{:02}.{millis:03}", seconds % 60)
}

fn plain(line: &Line) -> String {
    let (bytes, took) = numbers(line);
    let parts = [&clock(line.at), line.who, &line.words, &bytes, &took];
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<&str>>().join("  ")
}

/// Bytes a second that came from services lately, or went there.
fn speed(lines: &[Arc<Line>], now: i64) -> u64 {
    let lately = lines.iter().rev();
    let lately = lately.take_while(|line| line.at > now - LATELY * 1000);
    let cloud = lately.filter(|line| line.topic == Topic::Cloud);
    cloud.map(|line| line.bytes).sum::<u64>() / LATELY as u64
}

/// What has come from services since the launch, by size.
fn traffic(timings: &Timings, speed: u64, loading: usize) -> String {
    let sizes = [
        (Measure::FetchSmall, "Previews"),
        (Measure::FetchScreen, "Window size"),
        (Measure::FetchFull, "Every pixel"),
        (Measure::Download, "Originals"),
        (Measure::Upload, "Uploads"),
    ];
    let mut parts: Vec<String> = Vec::new();
    for (measure, label) in sizes {
        let of = timings.of(measure);
        if of.count() > 0 {
            let count = text::thousands(of.count().min(u32::MAX as u64) as u32);
            parts.push(format!("{label} {count}, {}", text::bytes(of.bytes())));
        }
    }
    if loading > 0 {
        parts.push(format!("{loading} loading"));
    }
    if speed > 0 {
        parts.push(format!("{}/s", text::bytes(speed)));
    }
    parts.join("   ·   ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::stats::Stats;

    fn line(topic: Topic, at: i64, bytes: u64) -> Arc<Line> {
        let line = Line::new(topic, "Amazon Photos", "a.jpg: preview").bytes(bytes);
        Arc::new(Line { at, ..line })
    }

    #[test]
    fn lines_read_well_elsewhere() {
        let at = 20_000 * 86_400_000 + ((9 * 60 + 5) * 60 + 7) * 1000 + 42;
        let one = line(Topic::Cloud, at, 61_000);
        assert_eq!(
            plain(&one),
            "09:05:07.042  Amazon Photos  a.jpg: preview  61 KB"
        );
        let took = Line::clone(&one).bytes(0).took(Duration::from_millis(80));
        assert!(plain(&took).ends_with("preview  80 ms"));
    }

    #[test]
    fn traffic_is_told_by_size() {
        let stats = Stats::default();
        assert_eq!(traffic(&stats.now(), 0, 0), "");
        let took = Duration::from_millis(100);
        for _ in 0..3 {
            stats.note_from(Measure::FetchSmall, "amazon", took, 50_000);
        }
        stats.note_from(Measure::Download, "google", took, 4_000_000);
        assert_eq!(
            traffic(&stats.now(), 30_000, 2),
            "Previews 3, 150 KB   ·   Originals 1, 4.0 MB   ·   2 loading   ·   30 KB/s"
        );
    }

    #[test]
    fn only_what_came_lately_counts_for_the_speed() {
        let lines = [
            line(Topic::Cloud, 1000, 9_000_000),
            line(Topic::App, 9000, 9_000_000),
            line(Topic::Cloud, 9500, 40_000),
            line(Topic::Cloud, 9900, 60_000),
        ];
        assert_eq!(speed(&lines, 10_000), 20_000);
        assert_eq!(speed(&lines, 60_000), 0);
    }
}
