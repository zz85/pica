//! The list of places photos come from, and what's going on with them.

use crate::{
    stage::{SIDEBAR, TOOLBAR},
    suggest::{self, Page},
    text, upscale,
    window::{ACCENT, BORDER, HOVER, PANEL, Pica, SECONDARY, button},
};
use gpui::{AnyElement, Context, Div, SharedString, Stateful, div, prelude::*, px, relative, rgb};
use pica_library::{Auto, EVERYTHING, HAS_VISION, Part, Progress, Source};

impl Pica {
    pub fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (clouds, drives): (Vec<&Source>, Vec<&Source>) =
            self.sources_in_order().partition(|s| s.service.is_some());
        let (looking, kept): (Vec<&Source>, Vec<&Source>) =
            drives.into_iter().partition(|s| !s.kept);
        let collages = match self.drafts().is_empty() {
            true => "Collage…",
            false => "Collages",
        };
        let section = |name: &'static str| {
            div()
                .px(px(8.0))
                .pt(px(14.0))
                .pb(px(4.0))
                .text_size(px(11.0))
                .text_color(rgb(SECONDARY))
                .child(name)
        };
        let shown = |source: Option<i64>| self.view.source == source && self.part_name().is_none();
        let library = row("library", "Library", shown(None))
            .on_click(cx.listener(|this, _, _, _| this.show_source(None)));
        let (parts, fold) = self.folded("everything".into(), EVERYTHING, cx);
        let everything = row("all photos", "All Photos", shown(Some(EVERYTHING)))
            .group("everything")
            .children(fold)
            .on_click(cx.listener(|this, _, _, _| this.show_source(Some(EVERYTHING))));
        div()
            .w(px(SIDEBAR))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            // The window's own buttons are here.
            .child(
                self.as_title(div(), cx)
                    .h(px(TOOLBAR))
                    .flex_none()
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .children(self.corner(cx)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(8.0))
                    .pb(px(8.0))
                    .child(self.search_field(cx)),
            )
            .child(
                div()
                    .id("sources")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.0))
                    .child(everything)
                    .children(parts)
                    .child(library)
                    .children(self.parts(None, cx))
                    .when(
                        self.status.ready && !self.status.sources.is_empty(),
                        |list| {
                            let page = suggest::page_of(&self.view.part);
                            let is_idea = matches!(page, Some(Page::Albums | Page::Idea));
                            let is_picks = matches!(self.auto(), Some(Auto::Best | Auto::Each));
                            let count = Some(self.yearly.count()).filter(|count| *count > 0);
                            let is_day = matches!(self.view.part, Part::OnDay(_));
                            let quiet = rgb(if is_day { 0xffffff } else { SECONDARY });
                            list.child(section("Suggestions"))
                                .child(
                                    row("on this day", "On This Day", is_day)
                                        .children(count.map(|count| {
                                            let count = text::thousands(count);
                                            div().flex_none().text_color(quiet).child(count)
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.show_today(cx);
                                        })),
                                )
                                .children(HAS_VISION.then(|| {
                                    row("clean up", "Clean Up", page == Some(Page::CleanUp))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if this.page() != Some(Page::CleanUp) {
                                                this.clean_up(cx);
                                            }
                                        }))
                                }))
                                .children(HAS_VISION.then(|| {
                                    row("auto picks", "Auto Picks", is_picks).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.show_auto(Auto::Best, cx);
                                        },
                                    ))
                                }))
                                .children(HAS_VISION.then(|| {
                                    row("ideas", "Albums", is_idea).on_click(
                                        cx.listener(|this, _, _, cx| this.suggest_albums(cx)),
                                    )
                                }))
                        },
                    )
                    .when(!clouds.is_empty(), |list| {
                        list.child(section("In the cloud"))
                            .children(clouds.iter().map(|s| self.source_row(s, cx)))
                    })
                    .when(!looking.is_empty(), |list| {
                        list.child(section("Looking at"))
                            .children(looking.into_iter().map(|s| self.source_row(s, cx)))
                    })
                    .when(!kept.is_empty(), |list| {
                        list.child(section("In the library"))
                            .children(kept.into_iter().map(|s| self.source_row(s, cx)))
                    })
                    .child(section("Add"))
                    .child(
                        row("look", "Look at Folder…", false)
                            .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                    )
                    .children(self.unconnected().into_iter().map(|(door, name)| {
                        row(door.id, name, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.connect(door.id, cx)))
                    })),
            )
            .children(self.activity(cx))
            .child(
                div()
                    .flex_none()
                    .p(px(8.0))
                    .child(
                        row("collages", collages, self.is_gathering())
                            .on_click(cx.listener(|this, _, _, cx| this.show_collages(cx))),
                    )
                    .child(
                        row("stats", "Statistics", false)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_stats(cx))),
                    )
                    .child(
                        row("settings", "Settings…", false)
                            .on_click(cx.listener(|this, _, _, cx| this.show_settings(cx))),
                    ),
            )
    }

    /// What's below a row, unless that's folded, and the button for that. It's there
    /// while the mouse is.
    fn folded(
        &self,
        group: SharedString,
        id: i64,
        cx: &mut Context<Self>,
    ) -> (Vec<Stateful<Div>>, Option<Stateful<Div>>) {
        let unfolded = self.browsing.unfolded.contains(&id);
        let mut parts = self.parts(Some(id), cx);
        let fold = (!parts.is_empty()).then(|| {
            div()
                .id(("fold", id as u64))
                .px(px(4.0))
                .rounded_sm()
                .invisible()
                .group_hover(group, |s| s.visible())
                .hover(|s| s.bg(rgb(BORDER)))
                .child(if unfolded { "⌄" } else { "›" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.fold(id, cx);
                }))
        });
        if !unfolded {
            parts.clear();
        }
        (parts, fold)
    }

    fn source_row(&self, source: &Source, cx: &mut Context<Self>) -> AnyElement {
        let id = source.id;
        let open = self.view.source == Some(id);
        let shown = open && self.part_name().is_none();
        let mut about = Vec::new();
        about.extend(source.owner.clone());
        if source.service.is_some() {
            if !source.connects {
                about.push("From a Google Takeout".into());
            } else if source.trouble.is_none() && !source.online {
                about.push("Connecting…".into());
            }
            about.extend(self.listing(source));
        } else if !source.online {
            about.push(format!("{} isn't plugged in", source.drive));
        }
        if source.new > 0 && !source.kept {
            about.push(match source.new == source.photos {
                true => "All new".into(),
                false => format!("{} new", text::thousands(source.new)),
            });
        }
        let group: SharedString = format!("source {id}").into();
        let (parts, fold) = self.folded(group.clone(), id, cx);
        let close = div()
            .id(("close", id as u64))
            .px(px(4.0))
            .rounded_sm()
            .invisible()
            .group_hover(group.clone(), |s| s.visible())
            .hover(|s| s.bg(rgb(BORDER)))
            .child("×")
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close(id, window, cx);
            }));
        let dim = !source.online && (source.connects || source.service.is_none());
        div()
            .group(group)
            .child(
                row(("source", id as u64), source.name.clone(), shown)
                    .when(dim && !shown, |row| row.text_color(rgb(0xaaaaaa)))
                    .children(fold)
                    .child(close)
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(if shown { 0xffffff } else { SECONDARY }))
                            .child(text::thousands(source.photos)),
                    )
                    .on_click(cx.listener(move |this, _, _, _| this.show_source(Some(id)))),
            )
            .children(source.trouble.clone().map(|trouble| {
                let door = source.door.clone().unwrap_or_default();
                div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(5.0))
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child(trouble)
                    .child(
                        button(("again", id as u64), "Connect Again")
                            .text_color(rgb(0xffffff))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.connect(&door, cx);
                            })),
                    )
            }))
            .children(about.into_iter().map(|words| {
                div()
                    .px(px(8.0))
                    .pb(px(3.0))
                    .text_size(px(11.0))
                    .text_color(rgb(SECONDARY))
                    .child(words)
            }))
            .children(parts)
            .into_any_element()
    }

    /// Work in progress, at the bottom.
    fn activity(&self, cx: &mut Context<Self>) -> Option<Div> {
        let status = &self.status;
        let mut lines = Vec::new();
        let named = |verb: &str, p: &Progress| {
            let (done, total) = (text::thousands(p.done), text::thousands(p.total));
            (
                format!("{verb} {}", p.name).trim_end().to_owned(),
                format!("{done} of {total}"),
                p.done,
                p.total,
            )
        };
        lines.extend(status.scan.as_ref().map(|p| named("Reading", p)));
        lines.extend(
            status
                .download
                .as_ref()
                .map(|p| named("Downloading from", p)),
        );
        lines.extend(status.upload.as_ref().map(|p| named("Uploading to", p)));
        lines.extend(status.change.as_ref().map(|p| named("Changing", p)));
        lines.extend(status.export.as_ref().map(|p| named("Exporting to", p)));
        lines.extend(status.trash.as_ref().map(|p| named("Moving to", p)));
        lines.extend(status.fetch.as_ref().map(|p| named("Fetching previews", p)));
        lines.extend(status.look.as_ref().map(|p| named("Looking at photos", p)));
        lines.extend(self.models_coming());
        lines.extend(
            status
                .recognize
                .as_ref()
                .map(|p| named("Finding what's in photos", p)),
        );
        lines.extend(status.meet.as_ref().map(|p| named("Finding people", p)));
        lines.extend(
            status
                .describe
                .as_ref()
                .map(|p| named("Describing photos", p)),
        );
        lines.extend(status.upscale.as_ref().map(|now| {
            let (words, percent) = upscale::progress(now);
            ("Upscaling photos".to_owned(), words, percent, 100)
        }));
        let shown = self.view.photos.len() as u32;
        let reading = !lines.is_empty();
        // Those in the cloud only come when they're in view.
        let kept = match self.source() {
            Some(source) => source.kept && source.service.is_none(),
            None => self.view.source.is_none(),
        };
        if status.unsharp > 0 && !reading && kept {
            let left = format!("{} left", text::thousands(status.unsharp));
            let done = shown.saturating_sub(status.unsharp);
            lines.push(("Sharpening thumbnails".into(), left, done, shown));
        }
        let (movie, update) = (self.movie_line(cx), self.update_line(cx));
        let quiet = movie.is_none() && update.is_none();
        if lines.is_empty() && status.problems == 0 && quiet {
            return None;
        }
        let bar = |(what, far, done, total): (String, String, u32, u32)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().child(what))
                        .child(div().flex_none().text_color(rgb(SECONDARY)).child(far)),
                )
                .child(meter(done as f32 / total.max(1) as f32))
        };
        let problems = (status.problems > 0).then(|| {
            let files = match status.problems {
                1 => "1 file".into(),
                n => format!("{} files", text::thousands(n)),
            };
            div()
                .text_color(rgb(SECONDARY))
                .child(format!("{files} couldn't be read"))
        });
        Some(
            div()
                .flex_none()
                .p(px(14.0))
                .flex()
                .flex_col()
                .gap_2()
                .text_size(px(11.0))
                .border_t_1()
                .border_color(rgb(BORDER))
                .children(movie)
                .children(lines.into_iter().map(bar))
                .children(problems)
                .children(update),
        )
    }
}

/// How far something is, from 0 to 1.
pub fn meter(far: f32) -> Div {
    let done = div().h_full().rounded_full().bg(rgb(ACCENT));
    let bar = div().h(px(3.0)).rounded_full().bg(rgb(BORDER));
    bar.child(done.w(relative(far)))
}

/// One line to click on.
fn row(
    id: impl Into<gpui::ElementId>,
    name: impl Into<SharedString>,
    shown: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(26.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .gap_1()
        .rounded_md()
        .when(shown, |row| row.bg(rgb(ACCENT)))
        .when(!shown, |row| row.hover(|s| s.bg(rgb(HOVER))))
        .child(div().flex_1().min_w_0().truncate().child(name.into()))
}
