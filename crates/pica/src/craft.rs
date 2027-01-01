//! What's around a collage in the making: its toolbar, its panel, and the edges of
//! photos that something can be done to. What that does is in [`crate::collage`].

use crate::{
    collage::{BORDERS, CAPTIONS, Dial, PAGES, PAPERS, is_page, page_size},
    dialog::{caret, chip, choices},
    drag::Drag,
    editing::Field,
    making::{Making, Outline},
    panel::{Track, knob_line, small_text},
    stage::{PANEL as WIDTH, TOOLBAR},
    system, text,
    window::{ACCENT, BACKGROUND, BORDER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    Bounds, Context, CursorStyle, Div, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathBuilder, Pixels, SharedString, Window, canvas, div, point, prelude::*, px,
    quad, rgb, rgba, size,
};
use pica_edit::collage::{Design, Kind, TO_FRAME};
use std::{cell::Cell, rc::Rc};

/// The corner that turns a photo, in points.
const KNOB: f32 = 14.0;

impl Pica {
    /// Everything around the page, given how much of it is there.
    pub fn collage_view(&self, there: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let (outlines, count, scale) = {
            let stage = self.stage.borrow();
            let making = stage.making.as_ref();
            (
                making.map_or(Vec::new(), Making::outlines),
                making.map_or(0, |making| making.state.photos.len()),
                stage.room.scale,
            )
        };
        let edges = canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                for outline in &outlines {
                    paint_outline(outline, scale, window);
                }
            },
        );
        let progress = self.status.export.as_ref().filter(|_| self.workshop.saving);
        let words = match progress {
            Some(progress) => format!("Saving {} of {}", progress.done, progress.total),
            None if self.workshop.saving => "Saving".into(),
            None => text::photos(count as u32),
        };
        let bar = self
            .as_title(div(), cx)
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TOOLBAR))
            .px(px(14.0))
            .flex()
            .items_center()
            .gap_2()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .opacity(there)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Collage"))
            .child(div().text_color(rgb(SECONDARY)).child(words))
            .child(
                button("more photos", "Add Photos…")
                    .on_click(cx.listener(|this, _, _, cx| this.add_photos(cx))),
            )
            .child(div().flex_1())
            .child(
                button("cancel", "Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.close_collage(cx))),
            )
            .child(
                button("save elsewhere", "Save To…")
                    .on_click(cx.listener(|this, _, _, cx| this.save_collage_elsewhere(cx))),
            )
            .child(
                button("save", "Save")
                    .bg(rgb(ACCENT))
                    .hover(|s| s.bg(rgb(0x3399ff)))
                    .on_click(cx.listener(|this, _, _, cx| this.save_collage(cx))),
            );
        div()
            .absolute()
            .size_full()
            .occlude()
            .when(self.workshop.picking, |page| {
                page.cursor(CursorStyle::Crosshair)
            })
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none() {
                    this.point_at_piece(event.position, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.press_piece(event, cx);
                }),
            )
            // A tap is over before anything else listens for its end.
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.is_some() {
                        this.drop_it(cx);
                    }
                }),
            )
            .child(edges.absolute().size_full())
            .child(bar)
            .children(self.collage_panel(there, cx))
            .children(self.saying())
    }

    fn collage_panel(&self, there: f32, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let state = self
            .workshop
            .planned
            .clone()
            .or_else(|| self.making_state())?;
        let design = &state.design;
        let kinds = Kind::ALL.map(|kind| {
            chip(kind.name(), kind.name(), kind == design.kind)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_kind(kind, cx)))
        });
        let pages = PAGES.map(|(name, shape)| {
            chip(name, name, is_page(design.shape, shape))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_page(shape, cx)))
        });
        let turn = button("turn", if design.shape < 1.0 { "Tall" } else { "Wide" })
            .on_click(cx.listener(|this, _, _, cx| this.turn_page_around(cx)));
        let borders = BORDERS.map(|(name, border)| {
            chip(("border", border as usize), name, border == design.border())
                .on_click(cx.listener(move |this, _, _, cx| this.choose_border(border, cx)))
        });
        let shadow = chip("shadow", "Shadow", design.shadow())
            .on_click(cx.listener(|this, _, _, cx| this.toggle_shadow(cx)));
        let captions = CAPTIONS.map(|(name, captions)| {
            let is_on = captions == design.captions();
            chip(("captions", captions as usize), name, is_on)
                .on_click(cx.listener(move |this, _, _, cx| this.choose_captions(captions, cx)))
        });
        let own_size = "As large as the photos";
        let size = page_size(design).unwrap_or_default();
        let size = self.words_field(Field::PageSize, &size, own_size, cx);
        let title = self.words_field(Field::Title, &design.title, "None", cx);
        let saved =
            self.workshop.saved.as_ref().map(|path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let path = path.clone();
                let folder = path.parent().and_then(|folder| folder.file_name());
                let folder = folder.unwrap_or_default().to_string_lossy();
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(8.0))
                    .child(format!("Saved in {folder} as {name}"))
                    .child(
                        choices([])
                            .child(
                                button("finder", system::SHOW_FILE)
                                    .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            )
                            .child(button("collages", "Show in Pica").on_click(
                                cx.listener(|this, _, _, cx| this.show_saved_collage(cx)),
                            )),
                    )
            });
        let hints = match (self.workshop.picking, design.kind) {
            (true, _) => "Click on a photo to give its color there to the page.".into(),
            (_, Kind::Pile) => {
                "Drag photos to where you want them. Click one, and its corner turns and \
                 resizes it."
                    .into()
            }
            (_, Kind::Frame) if state.photos.len() < TO_FRAME => {
                format!("It takes {TO_FRAME} photos to go all around the large one.")
            }
            _ => "Drag a photo onto another, and they trade places. Click one for more.".into(),
        };
        let panel = div()
            .id("collage panel")
            .absolute()
            .top(px(TOOLBAR))
            .bottom_0()
            .right(px((there - 1.0) * WIDTH))
            .w(px(WIDTH))
            .p(px(14.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER))
            .overflow_y_scroll()
            .occlude()
            // Or the photos behind it would be pressed.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(section(
                "Layout",
                choices(kinds).child(
                    button("shuffle", "Shuffle")
                        .on_click(cx.listener(|this, _, _, cx| this.shuffle_collage(cx))),
                ),
            ))
            .child(section("Page", choices(pages).child(turn)).child(size))
            .child(self.dial(Dial::Space, "Space", design.space, cx))
            .child(self.dial(Dial::Round, "Round corners", design.round, cx))
            .child(section("Around photos", choices(borders).child(shadow)))
            .when(design.takes_captions(), |panel| {
                panel.child(section("Below photos", choices(captions)))
            })
            .child(section("Background", self.papers(design, cx)))
            .child(section("Title", title))
            .children(self.chosen_piece(design, cx))
            .child(small_text(hints))
            .children(saved);
        Some(panel)
    }

    /// Colors for the page, one of which can be from a photo.
    fn papers(&self, design: &Design, cx: &mut Context<Self>) -> Div {
        let own = (!PAPERS.contains(&design.paper)).then_some(design.paper);
        let papers = PAPERS.into_iter().chain(own).enumerate();
        let papers = papers.map(|(at, paper)| {
            let [r, g, b] = paper.map(u32::from);
            let is_on = paper == design.paper && !design.backdrop;
            div()
                .id(("paper", at))
                .size(px(24.0))
                .rounded_md()
                .bg(rgb(r << 16 | g << 8 | b))
                .border_2()
                .border_color(rgb(if is_on { ACCENT } else { BORDER }))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_paper(paper, cx)))
        });
        let papers: Vec<_> = papers.collect();
        div().flex().gap(px(6.0)).children(papers).child(
            chip("pick", "Pick", self.workshop.picking)
                .h(px(24.0))
                .on_click(cx.listener(|this, _, _, cx| this.pick_color(cx))),
        )
    }

    /// What can be done to the photo that was clicked.
    fn chosen_piece(&self, design: &Design, cx: &mut Context<Self>) -> Option<Div> {
        let is_large = {
            let stage = self.stage.borrow();
            let making = stage.making.as_ref()?;
            making.state.is_large(making.chosen()?) && design.kind.has_large()
        };
        let is_pile = design.kind == Kind::Pile;
        let all = choices([])
            .when(is_pile, |all| {
                all.child(
                    button("to front", "To Front")
                        .on_click(cx.listener(|this, _, _, cx| this.raise_piece(true, cx))),
                )
                .child(
                    button("to back", "To Back")
                        .on_click(cx.listener(|this, _, _, cx| this.raise_piece(false, cx))),
                )
            })
            .when(!is_pile && !is_large, |all| {
                all.child(
                    button("make large", "Make It Large")
                        .on_click(cx.listener(|this, _, _, cx| this.make_large(cx))),
                )
            })
            .child(
                button("as background", "Use as Background")
                    .on_click(cx.listener(|this, _, _, cx| this.use_as_background(cx))),
            )
            .child(
                button("take out", "Take Out")
                    .on_click(cx.listener(|this, _, _, cx| this.take_out(cx))),
            );
        Some(section("This photo", all))
    }

    /// Words that can be typed. `none` stands there if there aren't any.
    fn words_field(
        &self,
        what: Field,
        words: &str,
        none: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let typing = self.editing.typing.as_ref();
        let typing = typing.filter(|typing| typing.what == what);
        let shown: SharedString = match typing {
            Some(typing) => typing.text.clone().into(),
            None if words.is_empty() => none.into(),
            None => words.to_owned().into(),
        };
        let fresh = typing.is_some_and(|typing| typing.fresh) && !shown.is_empty();
        let field = div()
            .id(none)
            .h(px(28.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded_md()
            .bg(rgb(BACKGROUND))
            .border_1()
            .border_color(rgb(if typing.is_some() { ACCENT } else { BORDER }))
            .overflow_hidden()
            .whitespace_nowrap()
            .when(typing.is_none() && words.is_empty(), |field| {
                field.text_color(rgb(SECONDARY))
            })
            .child(
                div()
                    .when(fresh, |words| words.bg(rgb(0x1f4a75)))
                    .child(shown),
            )
            .when(typing.is_some() && !fresh, |field| field.child(caret()))
            .on_click(cx.listener(move |this, _, _, cx| {
                let typed = this.editing.typing.as_ref();
                if typed.is_some_and(|typing| typing.what == what) {
                    return;
                }
                this.finish_typing(true, cx);
                match what {
                    Field::PageSize => this.name_page_size(cx),
                    _ => this.name_collage(cx),
                }
            }));
        div().child(field)
    }

    fn dial(&self, dial: Dial, name: &'static str, value: f64, cx: &mut Context<Self>) -> Div {
        let line = Rc::new(Cell::new(Bounds::default()));
        let held = matches!(self.drag, Some(Drag::Dial(d, _)) if d == dial);
        let number = format!("{:.0}", value * 100.0);
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(16.0))
                    .text_size(px(11.0))
                    .flex()
                    .child(div().flex_1().text_color(rgb(SECONDARY)).child(name))
                    .child(number),
            )
            .child(
                div()
                    .id((name, 0usize))
                    .h(px(18.0))
                    .w_full()
                    .child(knob_line(
                        line.clone(),
                        Track::Plain,
                        (0.0, value as f32),
                        held,
                    ))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.finish_typing(true, cx);
                            this.note_collage(cx);
                            this.start_drag(Drag::Dial(dial, line.get()), event.position, cx);
                        }),
                    ),
            )
    }
}

fn section(name: &'static str, content: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(small_text(name))
        .child(content)
}

/// Draws around a photo, however it's turned. `scale` is how many pixels there are in
/// a point.
fn paint_outline(outline: &Outline, scale: f64, window: &mut Window) {
    let place = |(x, y): (f64, f64)| point(px((x / scale) as f32), px((y / scale) as f32));
    let mut path = PathBuilder::stroke(px(2.0));
    let corners = outline.corners.map(place);
    path.move_to(corners[0]);
    for corner in &corners[1..] {
        path.line_to(*corner);
    }
    path.close();
    if let Ok(path) = path.build() {
        let color = match outline.is_chosen {
            true => rgb(ACCENT),
            false => rgba(0xffffff90),
        };
        window.paint_path(path, color);
    }
    if let Some(knob) = outline.knob {
        let place: Bounds<Pixels> = Bounds::centered_at(place(knob), size(px(KNOB), px(KNOB)));
        window.paint_quad(quad(
            place,
            px(KNOB / 2.0),
            rgb(0xffffff),
            px(3.0),
            rgb(ACCENT),
            Default::default(),
        ));
    }
}
