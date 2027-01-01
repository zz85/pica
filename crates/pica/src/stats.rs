//! The statistics: how much was looked at, and how long everything took.
//!
//! All times are drawn on one scale, so that each can be compared with any other.

use crate::{
    dialog::{Dialog, chip},
    system, text,
    watch::BUDGET,
    window::{ACCENT, BACKGROUND, BORDER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    Bounds, Context, Div, FontFeatures, FontWeight, MouseMoveEvent, Pixels, SharedString, Task,
    Window, canvas, div, fill, linear_color_stop, linear_gradient, point, prelude::*, px, relative,
    rgb, rgba, size,
};
use pica_library::stats::{BUCKETS, Measure, Report, Since, Timing, Timings, start_of};
use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

const RANGES: [(Since, &str); 4] = [
    (Since::Launch, "Since launch"),
    (Since::Today, "Today"),
    (Since::Month, "30 days"),
    (Since::Ever, "All time"),
];
/// Numbers come in this often while they're on screen.
const NEWS: Duration = Duration::from_secs(1);
/// The scale goes from a tenth of a millisecond to 100 seconds.
const DECADES: i32 = 6;
const MARKS: [&str; 7] = ["0.1 ms", "1", "10", "0.1 s", "1", "10", "100 s"];
const ROW: f32 = 24.0;
/// How far up the table fades into what's below it.
const FADE: f32 = 26.0;
/// Widths of the columns with numbers.
const NUMBER: f32 = 62.0;

/// What's in the table, by where it belongs.
const TABLE: [(&str, &[(Measure, &str)]); 5] = [
    (
        "What you wait for",
        &[
            (Measure::Appear, "Until a photo shows"),
            (Measure::Sharp, "Until it's sharp"),
            (Measure::Unsharp, "Left before it was"),
            (Measure::View, "How long it stays open"),
            (Measure::Rebuild, "Another list for the grid"),
            (Measure::Search, "Search"),
            (Measure::SearchCloud, "What a cloud adds to it"),
            (Measure::Launch, "Launch"),
        ],
    ),
    (
        "Frames. The line is at 8.3 ms, for 120 a second",
        &[
            (Measure::Frame, "Making a frame"),
            (Measure::Gap, "From one to the next"),
        ],
    ),
    (
        "Loading",
        &[
            (Measure::Preview, "Thumbnail, in the grid"),
            (Measure::OpenThumb, "Thumbnail, of an open photo"),
            (Measure::OpenDrive, "Original on a drive"),
            (Measure::OpenMemory, "Cloud photo, from memory"),
            (Measure::OpenDisk, "Cloud photo, from the disk"),
            (Measure::OpenCloud, "Cloud photo, fetched"),
            (Measure::ToGpu, "Pixels to the GPU"),
        ],
    ),
    (
        "From the cloud, and back to it",
        &[
            (Measure::FetchSmall, "Preview"),
            (Measure::FetchScreen, "Window size"),
            (Measure::FetchFull, "Every pixel"),
            (Measure::Download, "Original file"),
            (Measure::FetchFailed, "Failed"),
            (Measure::Upload, "Upload"),
        ],
    ),
    (
        "In the background",
        &[
            (Measure::Read, "Reading a new file"),
            (Measure::Sharpen, "Making a thumbnail"),
            (Measure::Develop, "The same after an edit"),
            (Measure::Export, "Exporting a photo"),
        ],
    ),
];

#[derive(Default)]
pub struct StatsPage {
    since: Since,
    report: Option<Report>,
    /// The bar under the mouse: whose it is, and which.
    pointed: Option<(SharedString, usize)>,
    /// Where the bars are in the window. All rows have the same place from left to
    /// right.
    strip: Rc<Cell<Bounds<Pixels>>>,
    following: Option<Task<()>>,
}

impl Pica {
    pub fn toggle_stats(&mut self, cx: &mut Context<Self>) {
        if self.dialog.take_if(|open| *open == Dialog::Stats).is_none() {
            self.commit(cx);
            self.dialog = Some(Dialog::Stats);
            self.follow_stats(cx);
        }
        cx.notify();
    }

    fn show_stats_since(&mut self, since: Since, cx: &mut Context<Self>) {
        (self.stats.since, self.stats.pointed) = (since, None);
        self.follow_stats(cx);
        cx.notify();
    }

    /// Goes to a longer or shorter time.
    pub fn step_stats(&mut self, by: isize, cx: &mut Context<Self>) {
        let now = RANGES.iter().position(|range| range.0 == self.stats.since);
        let to = now.unwrap_or(0).saturating_add_signed(by);
        self.show_stats_since(RANGES[to.min(RANGES.len() - 1)].0, cx);
    }

    /// Keeps the numbers up to date for as long as they're on screen.
    fn follow_stats(&mut self, cx: &mut Context<Self>) {
        self.stats.following = Some(cx.spawn(async move |this, cx| {
            loop {
                let wanted = this.update(cx, |this, _| {
                    let open = this.dialog == Some(Dialog::Stats);
                    open.then(|| (this.library.reporter(), this.stats.since))
                });
                let Ok(Some((report, since))) = wanted else {
                    return;
                };
                let found = cx.background_spawn(async move { report(since) }).await;
                let _ = this.update(cx, |this, cx| {
                    match found {
                        Ok(mut found) => {
                            // It's never the same twice, and nobody needs to know.
                            found.memory = found.memory.next_multiple_of(10_000_000);
                            if this.stats.report.as_ref() == Some(&found) {
                                return;
                            }
                            this.stats.report = Some(found);
                        }
                        Err(error) => this.library.warn(format!("{error:#}")),
                    }
                    cx.notify();
                });
                cx.background_executor().timer(NEWS).await;
            }
        }));
    }

    pub fn stats_page(&self, cx: &mut Context<Self>) -> Div {
        let range = |(since, label): (Since, &'static str)| {
            chip(label, label, since == self.stats.since)
                .on_click(cx.listener(move |this, _, _, cx| this.show_stats_since(since, cx)))
        };
        let page = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .gap(px(6.0))
                    .children(RANGES.map(range))
                    .child(div().flex_1())
                    .child(
                        button("console", "Console").on_click(cx.listener(|this, _, _, cx| {
                            this.dialog = None;
                            this.console.open = false;
                            this.toggle_console(cx);
                        })),
                    ),
            );
        let Some(report) = &self.stats.report else {
            return page;
        };
        page.child(tiles(&report.timings))
            .child(self.stats_table(&report.timings, cx))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child(format!(
                        "Thumbnails take {} on the disk, tiles {}, cloud photos you've opened {} \
                         and the catalog {}. Pica uses {} of memory. These numbers never leave {}.",
                        text::bytes(report.thumbs),
                        text::bytes(report.tiles),
                        text::bytes(report.closeups),
                        text::bytes(report.catalog),
                        text::bytes(report.memory),
                        system::COMPUTER,
                    )),
            )
    }

    fn stats_table(&self, timings: &Timings, cx: &mut Context<Self>) -> Div {
        let groups = TABLE.iter().filter_map(|(title, measures)| {
            let rows: Vec<_> = measures
                .iter()
                .flat_map(|(measure, label)| self.rows(timings, *measure, label))
                .map(|(name, measure, timing)| self.stats_row(name, measure, timing, cx))
                .collect();
            let title = div()
                .pt(px(12.0))
                .pb(px(2.0))
                .text_size(px(11.0))
                .text_color(rgb(SECONDARY))
                .child(*title);
            (!rows.is_empty()).then(|| div().child(title).children(rows))
        });
        let heading = |label: &'static str| number(label.into()).text_color(rgb(SECONDARY));
        let marks = MARKS.iter().enumerate().map(|(at, mark)| {
            let mark = div().absolute().child(*mark);
            match at as i32 {
                0 => mark.left_0(),
                DECADES => mark.right_0(),
                at => mark
                    .left(relative(at as f32 / DECADES as f32))
                    .w(px(40.0))
                    .ml(px(-20.0))
                    .text_center(),
            }
        });
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .font_features(FontFeatures(Arc::new(vec![("tnum".into(), 1)])))
            .child(
                line()
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child(name("".into()))
                    .child(heading("Times"))
                    .child(heading("Data"))
                    .child(strip().relative().h(px(16.0)).children(marks))
                    .child(heading("Median"))
                    .child(heading("95%"))
                    .child(heading("99%"))
                    .child(heading("Longest")),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("timings")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .children(groups)
                            .child(div().h(px(FADE))),
                    )
                    // Shows that there's more below.
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .w_full()
                            .h(px(FADE))
                            .bg(linear_gradient(
                                0.0,
                                linear_color_stop(rgb(PANEL), 0.0),
                                linear_color_stop(rgba(PANEL << 8), 1.0),
                            )),
                    ),
            )
    }

    /// One for what was timed, or one for each service.
    fn rows<'a>(
        &self,
        timings: &'a Timings,
        measure: Measure,
        label: &'static str,
    ) -> Vec<(SharedString, Measure, &'a Timing)> {
        let row = |(service, timing): (&str, &'a Timing)| {
            let mut doors = self.library.doors();
            let known = doors.find(|door| door.service == service);
            let name = match (service, known) {
                ("", _) => label.into(),
                (_, Some(door)) => format!("{label}, {}", door.name).into(),
                (_, None) => format!("{label}, {service}").into(),
            };
            (name, measure, timing)
        };
        timings.services(measure).map(row).collect()
    }

    fn stats_row(
        &self,
        label: SharedString,
        measure: Measure,
        timing: &Timing,
        cx: &mut Context<Self>,
    ) -> Div {
        let bars = Rc::new(bars(timing));
        let pointed = self.stats.pointed.as_ref();
        let pointed = pointed.filter(|(whose, _)| *whose == label);
        let pointed = pointed.and_then(|(_, at)| Some((*at, *bars.get(*at)?)));
        let budget = matches!(measure, Measure::Frame | Measure::Gap).then_some(BUDGET);
        let drawn = {
            let (bars, lit) = (bars.clone(), pointed.map(|(at, _)| at));
            let place = self.stats.strip.clone();
            canvas(
                move |bounds, _, _| place.set(bounds),
                move |bounds, _, window, _| paint(&bars, lit, budget, bounds, window),
            )
            .size_full()
        };
        let place = self.stats.strip.clone();
        let whose = label.clone();
        let point = move |this: &mut Self, event: &MouseMoveEvent, cx: &mut Context<Self>| {
            let place = place.get();
            let at = (event.position.x - place.left()) / place.size.width;
            let pointed = nearest(&bars, at).map(|bar| (whose.clone(), bar));
            if this.stats.pointed != pointed {
                this.stats.pointed = pointed;
                cx.notify();
            }
        };
        let count = timing.count();
        let data = match timing.bytes() {
            0 => String::new(),
            bytes => text::bytes(bytes),
        };
        let time = |time: Duration| number(text::took(time));
        line()
            .h(px(ROW))
            .child(name(label.clone()))
            .child(number(text::thousands(count.min(u32::MAX as u64) as u32)))
            .child(number(data).text_color(rgb(SECONDARY)))
            .child(
                strip()
                    .id(label)
                    .relative()
                    .h_full()
                    .on_mouse_move(cx.listener(move |this, event, _, cx| point(this, event, cx)))
                    .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                        if !inside {
                            this.stats.pointed = None;
                            cx.notify();
                        }
                    }))
                    .child(drawn)
                    .children(pointed.map(|(_, bar)| about(bar, count))),
            )
            .child(time(timing.within(0.5)))
            .child(time(timing.within(0.95)))
            .child(time(timing.within(0.99)))
            .child(time(timing.longest()))
    }
}

fn line() -> Div {
    div().flex().items_center().gap(px(10.0))
}

fn name(label: SharedString) -> Div {
    div().w(px(250.0)).flex_none().truncate().child(label)
}

fn number(words: String) -> Div {
    div().w(px(NUMBER)).flex_none().text_right().child(words)
}

fn strip() -> Div {
    div().flex_1().min_w_0()
}

/// The most important numbers.
fn tiles(timings: &Timings) -> Div {
    let of = |measure| timings.of(measure);
    let [view, sharp, gap, frame, preview] = [
        Measure::View,
        Measure::Sharp,
        Measure::Gap,
        Measure::Frame,
        Measure::Preview,
    ]
    .map(of);
    let sum = |measures: &[Measure]| {
        let mut all = Timing::default();
        measures.iter().for_each(|measure| all.merge(&of(*measure)));
        all
    };
    let loaded = sum(&[
        Measure::OpenDrive,
        Measure::OpenMemory,
        Measure::OpenDisk,
        Measure::OpenCloud,
    ]);
    let cloud = [
        (Measure::FetchSmall, "Previews, 600 px"),
        (Measure::FetchScreen, "As large as the window"),
        (Measure::FetchFull, "Every pixel, for zooming in"),
        (Measure::Download, "Original files, downloaded"),
    ];
    let fetched = sum(&cloud.map(|(measure, _)| measure));
    let failed = of(Measure::FetchFailed).count();
    let launch = of(Measure::Launch);
    let count = |timing: &Timing| text::thousands(timing.count().min(u32::MAX as u64) as u32);
    let percent = |part: f64| match part * 100.0 {
        percent if percent > 0.0 && percent < 10.0 => format!("{percent:.1}%"),
        percent => format!("{percent:.0}%"),
    };
    let rate = |gap: Duration| format!("{:.0}", 1.0 / gap.as_secs_f64().max(1e-6));
    let tile = |label: &'static str, timing: &Timing, value: String, more: String| {
        let there = timing.count() > 0;
        div()
            .flex_1()
            .min_w_0()
            .px(px(10.0))
            .py(px(7.0))
            .flex()
            .flex_col()
            .rounded_md()
            .bg(rgb(BACKGROUND))
            .child(small(label.into()))
            .child(
                div()
                    .text_size(px(20.0))
                    .line_height(px(26.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if there { value } else { "–".into() }),
            )
            .child(small(if there {
                more.into()
            } else {
                "Nothing yet".into()
            }))
    };
    let row = |tiles: [Div; 4]| div().flex().gap(px(8.0)).children(tiles);
    let seen = [
        tile(
            "Photos viewed",
            &view,
            count(&view),
            format!("typically for {}", text::took(view.within(0.5))),
        ),
        tile(
            "Loaded to view",
            &loaded,
            count(&loaded),
            format!("typically in {}", text::took(loaded.within(0.5))),
        ),
        tile(
            "Thumbnails loaded in the grid",
            &preview,
            count(&preview),
            format!("typically in {}", text::took(preview.within(0.5))),
        ),
        tile(
            "Fetched from the cloud",
            &fetched,
            text::bytes(fetched.bytes()),
            match failed {
                0 => format!("{} files", count(&fetched)),
                failed => format!("{} files, {failed} failed", count(&fetched)),
            },
        ),
    ];
    // Two frames, or one on an ordinary screen.
    let at_once = sharp.part_within(Duration::from_millis(17));
    // The bucket that ends just before the budget does.
    let late = 1.0 - frame.part_within(Duration::from_millis(8));
    let speed = [
        tile(
            "Until a photo is sharp",
            &sharp,
            text::took(sharp.within(0.5)),
            format!("{} were sharp at once", percent(at_once)),
        ),
        tile(
            "Frames a second, moving",
            &gap,
            rate(gap.mean()),
            format!("{} in the slowest 1%", rate(gap.within(0.99))),
        ),
        tile(
            "Making a frame",
            &frame,
            text::took(frame.within(0.5)),
            format!("{} took over 8.2 ms", percent(late)),
        ),
        tile(
            "Launch",
            &launch,
            text::took(launch.within(0.5)),
            "until the first photos show".into(),
        ),
    ];
    let sizes = cloud.map(|(measure, label)| {
        let of = of(measure);
        let each = of.bytes() / of.count().max(1);
        let more = format!("{} × {}", count(&of), text::bytes(each));
        tile(label, &of, text::bytes(of.bytes()), more)
    });
    div()
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(row(seen))
        .when(fetched.count() > 0, |rows| rows.child(row(sizes)))
        .child(row(speed))
}

fn small(words: SharedString) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(rgb(SECONDARY))
        .truncate()
        .child(words)
}

/// Times that are drawn together, as parts of the scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bar {
    left: f32,
    right: f32,
    count: u64,
    /// The first bucket in it, and the one after the last.
    from: u8,
    to: u8,
}

/// Where a time is on the scale, from 0 to 1.
fn on_scale(time: Duration) -> f32 {
    let decades = time.as_secs_f32().max(1e-6).log10() + 4.0;
    (decades / DECADES as f32).clamp(0.0, 1.0)
}

/// What's off the scale is in the first and the last bar.
fn bars(timing: &Timing) -> Vec<Bar> {
    let mut bars: Vec<Bar> = Vec::new();
    for (&bucket, times) in &timing.buckets {
        // The last bucket has no end.
        let to = (bucket + 1).min(BUCKETS - 1);
        let (left, right) = (on_scale(start_of(bucket)), on_scale(start_of(to)));
        let off = left == right;
        match bars.last_mut() {
            Some(last) if off && last.left == left => {
                last.count += times.count;
                last.to = to;
            }
            _ => bars.push(Bar {
                left,
                right,
                count: times.count,
                from: bucket,
                to,
            }),
        }
    }
    bars
}

/// The bar closest to a place on the scale, unless they're all far away.
fn nearest(bars: &[Bar], at: f32) -> Option<usize> {
    let far = |bar: &Bar| (bar.left - at).max(at - bar.right).max(0.0);
    let all = bars.iter().map(far).enumerate();
    let (bar, far) = all.min_by(|a, b| a.1.total_cmp(&b.1))?;
    (far < 0.03).then_some(bar)
}

fn paint(
    bars: &[Bar],
    lit: Option<usize>,
    budget: Option<Duration>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    let x = |part: f32| bounds.left() + bounds.size.width * part;
    let mut rect = |left: Pixels, top: f32, width: Pixels, height: f32, color: u32| {
        let place = Bounds::new(point(left, bounds.top() + px(top)), size(width, px(height)));
        window.paint_quad(fill(place, rgb(color)));
    };
    for decade in 0..=DECADES {
        let at = x(decade as f32 / DECADES as f32);
        rect(at - px(0.5), 0.0, px(1.0), ROW, BORDER);
    }
    let most = bars.iter().map(|bar| bar.count).max().unwrap_or(1);
    let room = ROW - 5.0;
    for (at, bar) in bars.iter().enumerate() {
        let height = (room * bar.count as f32 / most as f32).max(1.0);
        let width = (x(bar.right) - x(bar.left) - px(1.0)).max(px(2.0));
        let color = if lit == Some(at) { 0x99ceff } else { ACCENT };
        let left = x(bar.left).min(bounds.right() - width);
        rect(left, ROW - height, width, height, color);
    }
    if let Some(budget) = budget {
        for dash in 0..3 {
            let top = dash as f32 * ROW / 3.0 + 1.0;
            rect(x(on_scale(budget)), top, px(1.5), ROW / 3.0 - 3.0, 0xbbbbbb);
        }
    }
}

/// What a bar stands for, above it.
fn about(bar: Bar, of: u64) -> Div {
    let (from, to) = (start_of(bar.from), start_of(bar.to));
    let times = match bar.count {
        1 => "Once".into(),
        n => format!("{} times", text::thousands(n.min(u32::MAX as u64) as u32)),
    };
    let share = bar.count as f64 * 100.0 / of.max(1) as f64;
    let more = match bar.from == bar.to {
        true => format!("over {}", text::took(from)),
        false => format!("{} to {}, {share:.0}%", text::took(from), text::took(to)),
    };
    let middle = (bar.left + bar.right) / 2.0;
    let label = div()
        .absolute()
        .bottom(px(ROW + 2.0))
        .px(px(8.0))
        .py(px(3.0))
        .flex()
        .gap(px(6.0))
        .rounded_md()
        .bg(rgb(PANEL))
        .border_1()
        .border_color(rgb(0x4a4a4a))
        .whitespace_nowrap()
        .child(times)
        .child(div().text_color(rgb(0xaaaaaa)).child(more));
    match middle < 0.5 {
        true => label.left(relative(middle)),
        false => label.right(relative(1.0 - middle)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pica_library::stats::Stats;

    fn timing(times: &[u64]) -> Timing {
        let stats = Stats::default();
        for micros in times {
            stats.note(Measure::Frame, Duration::from_micros(*micros));
        }
        stats.now().of(Measure::Frame)
    }

    #[test]
    fn bars_are_where_their_times_are() {
        let bars = bars(&timing(&[3, 40, 1000, 1010, 30_000, 200_000_000, u64::MAX]));
        let counts: Vec<u64> = bars.iter().map(|bar| bar.count).collect();
        assert_eq!(counts, [2, 2, 1, 2]);
        // Off the scale on both sides.
        assert_eq!((bars[0].left, bars[0].right), (0.0, 0.0));
        assert_eq!((bars[3].left, bars[3].right), (1.0, 1.0));
        let near = |a: f32, b: f32| (a - b).abs() < 0.02;
        assert!(near(bars[1].left, 1.0 / 6.0) && near(bars[2].left, 2.47 / 6.0));

        let at = |place| nearest(&bars, place);
        assert_eq!(
            [at(0.0), at(0.17), at(0.3), at(0.99)],
            [Some(0), Some(1), None, Some(3)]
        );
    }
}
