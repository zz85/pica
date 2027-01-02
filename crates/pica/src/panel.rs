//! The panel with everything that can be done to a photo.

use crate::{
    dialog::{caret, chip},
    drag::Drag,
    editing::{Control, Field},
    settings::Setting,
    stage::{PANEL as WIDTH, TOOLBAR},
    window::{ACCENT, BACKGROUND, BORDER, HOVER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, IntoElement, MouseButton, MouseDownEvent,
    ObjectFit, PathBuilder, Pixels, Point, Rgba, SharedString, Stateful, Window, canvas, div, fill,
    img, linear_color_stop, linear_gradient, point, prelude::*, px, quad, rgb, rgba, size,
};
use pica_edit::{BAND_HUES, BANDS, Channel, Edit, Group, Histogram, Slider, looks::Preset};
use std::{cell::Cell, rc::Rc, sync::Arc};

const PAD: f32 = 14.0;
const KNOB: f32 = 12.0;
const CURVES: f32 = 200.0;
/// How close to a point of a curve counts, in points.
const REACH: f32 = 11.0;
/// What the mixer's colors look like.
const BAND_COLORS: [u32; BANDS] = [
    0xe5484d, 0xf0883a, 0xe5c33a, 0x5cb85c, 0x3cc4c0, 0x4a8cf0, 0x8e6cf0, 0xe05ab4,
];
const CHANNEL_COLORS: [u32; 4] = [0xe8e8e8, 0xff5a52, 0x4cd062, 0x5a96ff];
const PARTS: [&str; 3] = ["Hue", "Saturation", "Light"];

/// What a slider's track looks like.
pub enum Track {
    /// Filled from zero to the value.
    Plain,
    From(Rgba, Rgba),
    AllHues,
}

impl Pica {
    /// The panel, given how much of it is there.
    pub fn panel(&self, there: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.stage.borrow().grid.selection.count();
        div()
            .absolute()
            .top(px(TOOLBAR))
            .bottom_0()
            .right(px((there - 1.0) * WIDTH))
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER))
            .occlude()
            .children(self.docked_info(cx))
            .child(self.histogram())
            .when(selected > 1, |panel| panel.child(self.many(selected, cx)))
            .child(div().px(px(PAD)).pt(px(10.0)).child(self.improvements(cx)))
            .child(self.commands(cx))
            .child(
                div()
                    .id("adjustments")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.editing.sections)
                    .children(Group::ALL.map(|group| self.section(group, cx))),
            )
    }

    fn histogram(&self) -> impl IntoElement {
        let histogram = self.stage.borrow().histogram.clone();
        div().px(px(PAD)).pt(px(PAD)).child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    window.paint_quad(fill(bounds, rgb(BACKGROUND)).corner_radii(px(4.0)));
                    if let Some(histogram) = &histogram {
                        for (levels, color) in histogram.result[..3].iter().zip([1, 2, 3]) {
                            let color = CHANNEL_COLORS[color] << 8 | 0x70;
                            paint_levels(levels, bounds, rgba(color), window);
                        }
                        paint_levels(&histogram.result[3], bounds, rgba(0xffffff28), window);
                    }
                },
            )
            .w_full()
            .h(px(76.0)),
        )
    }

    /// Which photos changes go to, when several are selected.
    fn many(&self, selected: u32, cx: &mut Context<Self>) -> impl IntoElement {
        let together = self.editing.together;
        let label = |on: bool| if on { "All selected" } else { "Only this" };
        let choose = |on: bool, cx: &mut Context<Self>| {
            chip(("together", on as usize), label(on), on == together).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.editing.together = on;
                    cx.notify();
                },
            ))
        };
        div()
            .px(px(PAD))
            .pt(px(10.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(SECONDARY))
                    .child(crate::text::photos(selected)),
            )
            .child(choose(true, cx))
            .child(choose(false, cx))
    }

    fn commands(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let command = |id: &'static str, label: &'static str| {
            button(id, label).flex_1().justify_center().px(px(4.0))
        };
        let dim = |on: bool, button: Stateful<Div>| {
            button.when(!on, |b| b.text_color(rgb(SECONDARY)).opacity(0.6))
        };
        let changed = !self.editing.now.is_default();
        let copied = self.copied().is_some();
        div()
            .p(px(PAD))
            .py(px(10.0))
            .flex()
            .gap(px(6.0))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                dim(changed, command("copy", "Copy"))
                    .on_click(cx.listener(|this, _, _, cx| this.copy_edits(cx))),
            )
            .child(dim(copied, command("paste", "Paste")).on_click(cx.listener(
                |this, event: &ClickEvent, _, cx| {
                    if event.modifiers().shift || event.modifiers().alt {
                        this.choose_paste(cx);
                    } else {
                        this.paste(None, cx);
                    }
                },
            )))
            .child(
                dim(changed, command("reset", "Reset"))
                    .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
            )
    }

    fn section(&self, group: Group, cx: &mut Context<Self>) -> AnyElement {
        let open = self.editing.open.contains(&group);
        let changed = self.editing.now.has(group);
        let name: SharedString = format!("section {}", group.label()).into();
        let header = div()
            .id(name.clone())
            .group(name.clone())
            .h(px(30.0))
            .px(px(PAD))
            .flex()
            .items_center()
            .gap(px(6.0))
            .hover(|s| s.bg(rgb(HOVER)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let open = &mut this.editing.open;
                match open.iter().position(|g| *g == group) {
                    Some(at) => _ = open.remove(at),
                    None => open.push(group),
                }
                cx.notify();
            }))
            .child(div().w(px(8.0)).text_color(rgb(SECONDARY)).child(if open {
                "▾"
            } else {
                "▸"
            }))
            .child(div().child(group.label()))
            .when(changed, |header| {
                header.child(div().size(px(5.0)).rounded_full().bg(rgb(ACCENT)))
            })
            .child(div().flex_1())
            .when(changed, |header| {
                header.child(
                    div()
                        .id("clear")
                        .invisible()
                        .group_hover(name, |s| s.visible())
                        .text_color(rgb(SECONDARY))
                        .hover(|s| s.text_color(rgb(0xffffff)))
                        .child("Reset")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.set(cx, |edit| edit.take(group, &Edit::default()));
                        })),
                )
            });
        let content = open.then(|| {
            let content = match group {
                Group::Look => self.looks(cx),
                Group::Curves => self.curves(cx),
                Group::Mixer => self.mixer(cx),
                Group::Frame => self.frame(cx),
                Group::Lens => self.lens(cx),
                _ => self.sliders(Slider::in_group(group), cx),
            };
            div().px(px(PAD)).pb(px(12.0)).child(content)
        });
        div()
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(header)
            .children(content)
            .into_any_element()
    }

    pub fn sliders(&self, sliders: impl Iterator<Item = Slider>, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(sliders.map(|slider| {
                let track = match slider {
                    Slider::TEMPERATURE => Track::From(rgb(0x3f7fe0), rgb(0xe0a03f)),
                    Slider::TINT => Track::From(rgb(0x4fae5a), rgb(0xc65ac0)),
                    Slider::SATURATION | Slider::VIBRANCE => {
                        Track::From(rgb(0x707070), rgb(0xe0554f))
                    }
                    Slider::SHADOW_HUE | Slider::HIGHLIGHT_HUE => Track::AllHues,
                    Slider::SHADOW_TINT => Track::From(rgb(0x555555), self.hue(Slider::SHADOW_HUE)),
                    Slider::HIGHLIGHT_TINT => {
                        Track::From(rgb(0x555555), self.hue(Slider::HIGHLIGHT_HUE))
                    }
                    _ => Track::Plain,
                };
                self.slider(Control::Slider(slider), slider.label(), track, cx)
            }))
    }

    /// The color a hue slider stands for.
    fn hue(&self, slider: Slider) -> Rgba {
        hue_color(self.editing.now.adjust.get(slider) * 360.0)
    }

    /// A label, a value to click on and type, and a track to drag along.
    fn slider(
        &self,
        control: Control,
        label: &'static str,
        track: Track,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = control.get(&self.editing.now);
        let id = match control {
            Control::Slider(slider) => slider.key(),
            Control::Amount => "amount",
            Control::Angle => "angle",
        };
        let typing = self.editing.typing.as_ref();
        let typing = typing.filter(|t| t.what == Field::Value(control));
        let name = div()
            .id((id, 0usize))
            .flex_1()
            .text_color(rgb(if value == control.rest() {
                0xb0b0b0
            } else {
                0xffffff
            }))
            .child(label)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    this.set(cx, |edit| control.set(edit, control.rest()));
                }
            }));
        let number = match typing {
            Some(typing) => div()
                .flex()
                .items_center()
                .px(px(4.0))
                .rounded_sm()
                .bg(rgb(BACKGROUND))
                .when(typing.fresh, |field| field.bg(rgb(0x1f4a75)))
                .child(SharedString::from(typing.text.clone()))
                .child(caret())
                .into_any_element(),
            None => {
                let text = control.text(value);
                div()
                    .id((id, 1usize))
                    .px(px(4.0))
                    .rounded_sm()
                    .text_color(rgb(if value == 0.0 { SECONDARY } else { 0xffffff }))
                    .hover(|s| s.bg(rgb(BORDER)))
                    .child(SharedString::from(text.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let text = text.trim_end_matches('°').to_owned();
                        this.start_typing(Field::Value(control), text, cx);
                    }))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(16.0))
                    .text_size(px(11.0))
                    .flex()
                    .items_center()
                    .child(name)
                    .child(number),
            )
            .child(self.track(control, id, track, cx))
    }

    /// The part of a slider that's dragged. As wide as there's room.
    fn track(
        &self,
        control: Control,
        id: &'static str,
        track: Track,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (low, high) = control.range();
        let place = |value: f32| (value - low) / (high - low);
        let (at, zero) = (place(control.get(&self.editing.now)), place(0.0));
        let line = Rc::new(Cell::new(Bounds::default()));
        let dragging = matches!(self.drag, Some(Drag::Slide(c, _)) if c == control);
        div()
            .id((id, 2usize))
            .h(px(18.0))
            .w_full()
            .child(knob_line(line.clone(), track, (zero, at), dragging))
            .on_hover(cx.listener(move |this, over: &bool, _, _| {
                if *over {
                    this.editing.pointed = Some(control);
                } else if this.editing.pointed == Some(control) {
                    this.editing.pointed = None;
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count == 2 {
                        this.set(cx, |edit| control.set(edit, control.rest()));
                    } else {
                        this.start_drag(Drag::Slide(control, line.get()), event.position, cx);
                    }
                }),
            )
    }

    /// The slider for straightening, for the bar below a crop.
    pub fn angle_slider(&self, cx: &mut Context<Self>) -> Div {
        self.slider(Control::Angle, Control::Angle.label(), Track::Plain, cx)
    }

    fn looks(&self, cx: &mut Context<Self>) -> Div {
        let used = self.editing.now.look.as_ref();
        let together = self.has(Setting::AllLooks);
        // With all looks, it's above them and never leaves. Below would be far
        // away, and looks shouldn't move under the mouse.
        let amount = (together || used.is_some()).then(|| {
            let slider = self.slider(Control::Amount, "Amount", Track::Plain, cx);
            slider.when(used.is_none(), |slider| slider.opacity(0.4))
        });
        let all = self.all_looks();
        let mut kinds: Vec<&str> = all.iter().map(|look| look.0).collect();
        kinds.dedup();
        let shown = self.editing.kind.min(kinds.len() - 1);
        let short = |kind: &str| if kind == "Black & White" { "B&W" } else { kind }.to_owned();
        let tabs = kinds.iter().enumerate().map(|(at, kind)| {
            tab(("kind", at), short(kind), at == shown).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.editing.kind = at;
                    cx.notify();
                },
            ))
        });
        let tile = |(at, (kind, preset)): (usize, &(&str, Preset))| {
            let on = used.is_some_and(|look| look.name == preset.name);
            let look = (!on).then(|| preset.look(1.0));
            let edit = Edit {
                look: look.clone().or(used.cloned()),
                ..self.editing.now.clone()
            };
            let name = preset.name.clone();
            self.look_tile(at, &preset.name, on)
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    this.try_edit(over.then(|| edit.clone()), cx);
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let look = look.clone();
                    this.set(cx, |edit| edit.look = look);
                }))
                .when(*kind == "Mine", |tile| {
                    tile.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| this.delete_look(&name, cx)),
                    )
                })
        };
        let of_kind = |kind: &str| -> Vec<_> {
            let looks = all.iter().enumerate().filter(|look| look.1.0 == kind);
            looks.map(tile).collect()
        };
        let tiles = |kind: &str| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .when(together, |looks| {
                    looks.child(small_text(kind.to_owned()).pt(px(2.0)))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.0))
                        .children(of_kind(kind)),
                )
                .when(kind == "Mine", |looks| {
                    looks.child(small_text("Right-click a look to remove it."))
                })
        };
        let looks = div().flex().flex_col().gap(px(8.0));
        let looks = if together {
            looks
                .children(amount)
                .children(kinds.iter().map(|kind| tiles(kind)))
        } else {
            looks
                .child(div().flex().gap(px(4.0)).children(tabs))
                .child(tiles(kinds[shown]))
                .children(amount)
        };
        looks.child(
            div().flex().child(
                button("save", "Save as a Look…")
                    .on_click(cx.listener(|this, _, _, cx| this.name_look(cx))),
            ),
        )
    }

    fn look_tile(&self, at: usize, name: &str, on: bool) -> Stateful<Div> {
        let picture = self.editing.previews.get(name);
        div()
            .id(("look", at))
            .w(px(
                // Rounded up, the third one in a row would be in the next.
                ((WIDTH - 1.0 - 2.0 * PAD - 12.0) / 3.0).floor(),
            ))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .h(px(56.0))
                    .w_full()
                    .rounded_md()
                    .overflow_hidden()
                    .bg(rgb(BACKGROUND))
                    .border_2()
                    .border_color(if on { rgb(ACCENT) } else { rgba(0) })
                    .hover(|s| s.border_color(rgb(if on { ACCENT } else { 0x666666 })))
                    .children(picture.map(|picture| {
                        img(picture)
                            .size_full()
                            .rounded_sm()
                            .object_fit(ObjectFit::Cover)
                    })),
            )
            .child(
                small_text(name.to_owned())
                    .truncate()
                    .when(on, |text| text.text_color(rgb(0xffffff))),
            )
    }

    fn curves(&self, cx: &mut Context<Self>) -> Div {
        let shown = self.editing.channel;
        let adjust = &self.editing.now.adjust;
        let tabs = ["All", "Red", "Green", "Blue"]
            .into_iter()
            .enumerate()
            .map(|(at, name)| {
                let changed = !adjust.curve(Channel::ALL[at]).is_straight();
                tab(("channel", at), name, at == shown)
                    .when(changed && at != shown, |tab| {
                        tab.text_color(rgb(CHANNEL_COLORS[at]))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.editing.channel = at;
                        cx.notify();
                    }))
            });
        let curves = Channel::ALL.map(|channel| adjust.curve(channel).clone());
        let histogram = self.stage.borrow().histogram.clone();
        let held = match self.drag {
            Some(Drag::Curve { point, .. }) => Some(point),
            _ => None,
        };
        let square = Rc::new(Cell::new(Bounds::default()));
        let measured = square.clone();
        let editor = div()
            .h(px(CURVES))
            .w_full()
            .child(
                canvas(
                    move |bounds, _, _| measured.set(bounds),
                    move |bounds, _, window, _| {
                        paint_grid(bounds, window);
                        if let Some(histogram) = &histogram {
                            paint_before(histogram, shown, bounds, window);
                        }
                        for at in (0..4).filter(|at| *at != shown) {
                            if !curves[at].is_straight() {
                                paint_curve(&curves[at], bounds, CHANNEL_COLORS[at], 0x60, window);
                            }
                        }
                        paint_curve(&curves[shown], bounds, CHANNEL_COLORS[shown], 0xff, window);
                        for (at, &p) in curves[shown].points().iter().enumerate() {
                            let r = if held == Some(at) { 5.0 } else { 4.0 };
                            let dot = Bounds::centered_at(
                                on_curve(p, bounds),
                                size(px(2.0 * r), px(2.0 * r)),
                            );
                            window.paint_quad(quad(
                                dot,
                                px(r),
                                rgb(if held == Some(at) {
                                    0xffffff
                                } else {
                                    BACKGROUND
                                }),
                                px(1.5),
                                rgb(CHANNEL_COLORS[shown]),
                                Default::default(),
                            ));
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.grab_curve(square.get(), event, cx);
                }),
            );
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().gap(px(4.0)).children(tabs))
            .child(editor)
            .child(small_text(
                "Click to add a point. Drag it out, or double-click, to remove it.",
            ))
    }

    /// Takes hold of a point on the curve, or adds one.
    fn grab_curve(
        &mut self,
        square: Bounds<Pixels>,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        let channel = self.channel();
        let mut curve = self.editing.now.adjust.curve(channel).clone();
        let distance = |p: &(f32, f32)| {
            let away = on_curve(*p, square) - event.position;
            f32::from(away.x).hypot(f32::from(away.y))
        };
        let near = (0..curve.points().len())
            .map(|at| (distance(&curve.points()[at]), at))
            .filter(|(distance, _)| *distance < REACH)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if event.click_count == 2 {
            if let Some((_, at)) = near {
                curve.remove(at);
                self.set(cx, |edit| edit.adjust.set_curve(channel, curve));
            }
            return;
        }
        let point = match near {
            Some((_, at)) => at,
            None => {
                let x = f32::from(event.position.x - square.left()) / f32::from(square.size.width);
                curve.add(x, curve.at(x))
            }
        };
        self.dragged_curve = Some(curve);
        let drag = Drag::Curve {
            channel,
            point,
            square,
        };
        self.start_drag(drag, event.position, cx);
    }

    fn mixer(&self, cx: &mut Context<Self>) -> Div {
        let part = self.editing.part;
        let sliders = (0..BANDS).map(|band| {
            let slider = Slider::mixer(band, part);
            let color = rgb(BAND_COLORS[band]);
            let track = match part {
                0 => Track::From(
                    hue_color(BAND_HUES[band] - 30.0),
                    hue_color(BAND_HUES[band] + 30.0),
                ),
                1 => Track::From(rgb(0x777777), color),
                _ => Track::From(rgb(0x202020), mix(color, rgb(0xffffff), 0.5)),
            };
            self.slider(Control::Slider(slider), slider.label(), track, cx)
        });
        let sliders: Vec<Div> = sliders.collect();
        let tabs = PARTS.into_iter().enumerate().map(|(at, name)| {
            tab(("part", at), name, at == part).on_click(cx.listener(move |this, _, _, cx| {
                this.editing.part = at;
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(div().flex().gap(px(4.0)).children(tabs))
            .child(div().flex().flex_col().gap(px(2.0)).children(sliders))
    }

    fn frame(&self, cx: &mut Context<Self>) -> Div {
        let on = self.editing.crop.is_some();
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.0))
            .child(
                chip("crop", "Crop & Straighten", on)
                    .on_click(cx.listener(|this, _, _, cx| this.start_cropping(cx))),
            )
            .child(
                button("left", "↺")
                    .text_size(px(15.0))
                    .on_click(cx.listener(|this, _, _, cx| this.rotate(false, cx))),
            )
            .child(
                button("right", "↻")
                    .text_size(px(15.0))
                    .on_click(cx.listener(|this, _, _, cx| this.rotate(true, cx))),
            )
            .child(
                button("mirror", "Mirror").on_click(cx.listener(|this, _, _, cx| this.mirror(cx))),
            )
    }
}

/// A line with a knob on it, as wide as there's room. `line` says where that is.
pub fn knob_line(
    line: Rc<Cell<Bounds<Pixels>>>,
    track: Track,
    (zero, at): (f32, f32),
    dragging: bool,
) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            let inset = px(KNOB / 2.0);
            let middle = bounds.center().y;
            line.set(Bounds {
                origin: point(bounds.left() + inset, middle - px(1.5)),
                size: size(bounds.size.width - inset * 2.0, px(3.0)),
            });
            line.get()
        },
        move |_, line, window, _| {
            paint_track(line, &track, (zero, at), window);
            let x = line.left() + line.size.width * at;
            let knob = Bounds::centered_at(point(x, line.center().y), size(px(KNOB), px(KNOB)));
            let color = if dragging { 0xffffff } else { 0xd8d8d8 };
            window.paint_quad(quad(
                knob,
                px(KNOB / 2.0),
                rgb(color),
                px(1.5),
                rgb(PANEL),
                Default::default(),
            ));
        },
    )
    .size_full()
}

pub fn small_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(10.0))
        .line_height(px(13.0))
        .text_color(rgb(SECONDARY))
        .child(text.into())
}

fn tab(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    shown: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(20.0))
        .px(px(7.0))
        .flex()
        .items_center()
        .rounded_md()
        .text_size(px(11.0))
        .when(shown, |tab| tab.bg(rgb(BORDER)))
        .when(!shown, |tab| {
            tab.text_color(rgb(SECONDARY))
                .hover(|s| s.text_color(rgb(0xffffff)))
        })
        .child(label.into())
}

fn mix(a: Rgba, b: Rgba, part: f32) -> Rgba {
    let mix = |a: f32, b: f32| a + (b - a) * part;
    Rgba {
        r: mix(a.r, b.r),
        g: mix(a.g, b.g),
        b: mix(a.b, b.b),
        a: 1.0,
    }
}

/// About the color of a hue, in degrees.
fn hue_color(degrees: f32) -> Rgba {
    let from_first = (degrees - BAND_HUES[0]).rem_euclid(360.0);
    let start = |band: usize| BAND_HUES[band] - BAND_HUES[0];
    let band = (1..BANDS).rfind(|&b| start(b) <= from_first).unwrap_or(0);
    let next = (band + 1) % BANDS;
    let width = if next == 0 { 360.0 } else { start(next) } - start(band);
    let part = (from_first - start(band)) / width;
    mix(rgb(BAND_COLORS[band]), rgb(BAND_COLORS[next]), part)
}

fn paint_track(line: Bounds<Pixels>, track: &Track, (zero, at): (f32, f32), window: &mut Window) {
    let round = px(1.5);
    let part = |from: f32, to: f32| {
        let left = line.left() + line.size.width * from.min(to);
        Bounds {
            origin: point(left, line.top()),
            size: size(line.size.width * (from - to).abs(), line.size.height),
        }
    };
    let gradient = |from: Rgba, to: Rgba| {
        linear_gradient(
            90.0,
            linear_color_stop(from, 0.0),
            linear_color_stop(to, 1.0),
        )
    };
    match track {
        Track::Plain => {
            window.paint_quad(fill(line, rgb(0x484848)).corner_radii(round));
            window.paint_quad(fill(part(zero, at), rgb(ACCENT)).corner_radii(round));
        }
        Track::From(from, to) => {
            window.paint_quad(fill(line, gradient(*from, *to)).corner_radii(round));
        }
        Track::AllHues => {
            const STEPS: usize = 12;
            for step in 0..STEPS {
                let [from, to] = [step, step + 1].map(|s| s as f32 / STEPS as f32);
                let colors = gradient(hue_color(from * 360.0), hue_color(to * 360.0));
                window.paint_quad(fill(part(from, to), colors));
            }
        }
    }
}

/// A histogram as a filled shape.
fn paint_levels(levels: &[f32], bounds: Bounds<Pixels>, color: Rgba, window: &mut Window) {
    let mut path = PathBuilder::fill();
    path.move_to(bounds.bottom_left());
    let step = bounds.size.width / (levels.len() - 1) as f32;
    for (i, level) in levels.iter().enumerate() {
        // Rare levels should be seen, too.
        let height = bounds.size.height * level.sqrt() * 0.96;
        path.line_to(point(
            bounds.left() + step * i as f32,
            bounds.bottom() - height,
        ));
    }
    path.line_to(bounds.bottom_right());
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn paint_grid(bounds: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(fill(bounds, rgb(BACKGROUND)).corner_radii(px(4.0)));
    for quarter in 1..4 {
        let part = quarter as f32 / 4.0;
        let (x, y) = (
            bounds.left() + bounds.size.width * part,
            bounds.top() + bounds.size.height * part,
        );
        let across = Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.0)));
        let down = Bounds::new(point(x, bounds.top()), size(px(1.0), bounds.size.height));
        for line in [across, down] {
            window.paint_quad(fill(line, rgba(0xffffff12)));
        }
    }
    let mut diagonal = PathBuilder::stroke(px(1.0));
    diagonal.move_to(bounds.bottom_left());
    diagonal.line_to(bounds.top_right());
    if let Ok(path) = diagonal.build() {
        window.paint_path(path, rgba(0xffffff20));
    }
}

/// What goes into the curves, behind them.
fn paint_before(
    histogram: &Arc<Histogram>,
    channel: usize,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    // Light comes last there.
    let levels = &histogram.before_curves[(channel + 3) % 4];
    let color = CHANNEL_COLORS[channel] << 8 | 0x22;
    paint_levels(levels, bounds, rgba(color), window);
}

fn on_curve((x, y): (f32, f32), square: Bounds<Pixels>) -> Point<Pixels> {
    point(
        square.left() + square.size.width * x,
        square.bottom() - square.size.height * y,
    )
}

fn paint_curve(
    curve: &pica_edit::Curve,
    bounds: Bounds<Pixels>,
    color: u32,
    alpha: u32,
    window: &mut Window,
) {
    const STEPS: usize = 100;
    let mut path = PathBuilder::stroke(px(1.5));
    for (i, y) in curve.sample(STEPS + 1).into_iter().enumerate() {
        let at = on_curve((i as f32 / STEPS as f32, y), bounds);
        if i == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, rgba(color << 8 | alpha));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hues_go_through_every_color() {
        for (hue, color) in BAND_HUES.into_iter().zip(BAND_COLORS) {
            assert_eq!(hue_color(hue), mix(rgb(color), rgb(color), 0.0));
            assert_eq!(hue_color(hue + 360.0), hue_color(hue));
        }
        // Between the last color and the first one.
        let between = hue_color(2.5);
        assert!(between.r > 0.85 && between.b > 0.4 && between.b < 0.65);
    }
}
