//! What belongs to the window where the system doesn't have it: a menu, and on some
//! desktops of Linux its buttons and edges. On a Mac, nothing here is ever used.

use crate::{
    culling::part,
    dialog::Dialog,
    keys, system,
    window::{HOVER, Pica, SECONDARY, button},
};
use gpui::{
    Action, App, Context, CursorStyle, Decorations, Div, FontWeight, KeyBinding, MenuItem,
    MouseButton, MouseDownEvent, MouseMoveEvent, ResizeEdge, SharedString, Stateful, Window, div,
    prelude::*, px, rgb,
};

/// How far from its edge the window can be taken to make it larger.
const EDGE: f32 = 5.0;

/// What the window has to do by itself.
#[derive(Default)]
pub struct Frame {
    /// Nobody put a title above it, so it has to have its own buttons and edges.
    is_bare: bool,
    /// The toolbar was pressed, and moves the window if the mouse moves.
    held: bool,
}

impl Frame {
    /// Looks at what the desktop does for the window, which can change at any time.
    pub fn look(&mut self, window: &Window) {
        self.is_bare = matches!(window.window_decorations(), Decorations::Client { .. });
    }
}

/// A shortcut, as it's written on the keys.
fn written(binding: &KeyBinding) -> String {
    let mut words = Vec::new();
    for key in binding.keystrokes() {
        let held = key.modifiers();
        let held = [
            (held.control, "Ctrl"),
            (held.alt, "Alt"),
            (held.shift, "Shift"),
        ];
        let held = held.into_iter().filter(|(held, _)| *held);
        let mut parts: Vec<String> = held.map(|(_, name)| name.to_owned()).collect();
        let mut name = key.key().chars();
        let first = name.next().into_iter().flat_map(char::to_uppercase);
        parts.push(first.chain(name).collect());
        words.push(parts.join("+"));
    }
    words.join(" ")
}

impl Pica {
    /// What's in the corner where a Mac has the window's own buttons.
    pub fn corner(&self, cx: &mut Context<Self>) -> Option<Div> {
        if system::HAS_MENU_BAR {
            return None;
        }
        let own = self.frame.is_bare.then(|| {
            div()
                .flex()
                .gap_1()
                .child(
                    part("close window", "✕", false)
                        .on_click(cx.listener(|this, _, _, cx| this.quit(cx))),
                )
                .child(
                    part("minimize window", "–", false)
                        .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    part("zoom window", "+", false).on_click(|_, window, _| window.zoom_window()),
                )
        });
        let menu = button("menu", "Menu").on_click(cx.listener(|this, _, _, cx| {
            this.show_menu(cx);
        }));
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .children(own)
                .child(menu),
        )
    }

    /// Lets the window be moved by something at its top, if it has no title for that.
    pub fn as_title(&self, bar: Div, cx: &mut Context<Self>) -> Div {
        if !self.frame.is_bare {
            return bar;
        }
        bar.on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, window, _| {
                this.frame.held = true;
                if event.click_count == 2 {
                    window.zoom_window();
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, _| {
            // A click on a button isn't meant for the window.
            if std::mem::take(&mut this.frame.held) && event.dragging() {
                window.start_window_move();
            }
        }))
    }

    /// Where the window can be made larger or smaller, if nobody else does that.
    pub fn edges(&self) -> Option<Div> {
        if !self.frame.is_bare {
            return None;
        }
        use ResizeEdge::*;
        let edge = |edge: ResizeEdge| {
            let (width, corner) = (px(EDGE), px(EDGE * 2.0));
            let side = div().absolute().occlude().cursor(match edge {
                Top | Bottom => CursorStyle::ResizeUpDown,
                Left | Right => CursorStyle::ResizeLeftRight,
                TopLeft | BottomRight => CursorStyle::ResizeUpLeftDownRight,
                TopRight | BottomLeft => CursorStyle::ResizeUpRightDownLeft,
            });
            match edge {
                Top => side.top_0().left_0().right_0().h(width),
                Bottom => side.bottom_0().left_0().right_0().h(width),
                Left => side.left_0().top_0().bottom_0().w(width),
                Right => side.right_0().top_0().bottom_0().w(width),
                TopLeft => side.top_0().left_0().size(corner),
                TopRight => side.top_0().right_0().size(corner),
                BottomLeft => side.bottom_0().left_0().size(corner),
                BottomRight => side.bottom_0().right_0().size(corner),
            }
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                window.start_window_resize(edge);
            })
        };
        // The corners are above the sides.
        let all = [
            Top,
            Bottom,
            Left,
            Right,
            TopLeft,
            TopRight,
            BottomLeft,
            BottomRight,
        ];
        Some(div().absolute().size_full().children(all.map(edge)))
    }

    /// Everything that can be done, with the shortcut for it. The same key closes it.
    pub fn show_menu(&mut self, cx: &mut Context<Self>) {
        self.commit(cx);
        self.dialog = match self.dialog.take() {
            None => Some(Dialog::Menu(0)),
            Some(Dialog::Menu(_)) => None,
            other => other,
        };
        cx.notify();
    }

    /// The menus, and what's in the one with this number.
    pub fn menu_page(&self, shown: usize, cx: &mut Context<Self>) -> Div {
        let mut menus = keys::menus();
        let names: Vec<SharedString> = menus.iter().map(|menu| menu.name.clone()).collect();
        let items = menus.swap_remove(shown.min(names.len() - 1)).items;
        div()
            .min_h_0()
            .h(px(460.0))
            .flex()
            .gap(px(14.0))
            .child(
                div()
                    .w(px(110.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(names.into_iter().enumerate().map(|(at, name)| {
                        line(("menu", at), name)
                            .when(at == shown, |line| line.bg(rgb(HOVER)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.dialog = Some(Dialog::Menu(at));
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    // Another menu starts at its top.
                    .id(("menu items", shown))
                    .flex_1()
                    .min_w_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(self.menu_items(items, &mut 0, cx)),
            )
    }

    fn menu_items(
        &self,
        items: Vec<MenuItem>,
        count: &mut usize,
        cx: &mut Context<Self>,
    ) -> Vec<Div> {
        let mut all = Vec::new();
        for item in items {
            *count += 1;
            match item {
                MenuItem::Separator => all.push(div().flex_none().h(px(9.0))),
                MenuItem::Submenu(menu) => {
                    let name = div().px(px(8.0)).pt(px(8.0)).pb(px(2.0)).flex_none();
                    let name = name.font_weight(FontWeight::SEMIBOLD).child(menu.name);
                    all.push(name);
                    all.extend(self.menu_items(menu.items, count, cx));
                }
                MenuItem::Action { name, action, .. } => {
                    let key = shortcut(&*action, cx);
                    let chosen = cx.listener(move |this, _, window, cx| {
                        this.dialog = None;
                        window.dispatch_action(action.boxed_clone(), cx);
                        cx.notify();
                    });
                    let item = line(("menu item", *count), name)
                        .children(key.map(|key| {
                            div()
                                .flex_none()
                                .text_color(rgb(SECONDARY))
                                .whitespace_nowrap()
                                .child(key)
                        }))
                        .on_click(chosen);
                    all.push(div().flex_none().child(item));
                }
                MenuItem::SystemMenu(_) => {}
            }
        }
        all
    }
}

/// The first one in the list for something, which is the one to remember.
fn shortcut(action: &dyn Action, cx: &App) -> Option<String> {
    let all = cx.key_bindings();
    let all = all.borrow();
    all.bindings_for_action(action).next().map(written)
}

fn line(id: impl Into<gpui::ElementId>, name: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(24.0))
        .px(px(8.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_md()
        .hover(|s| s.bg(rgb(HOVER)))
        .child(div().min_w_0().truncate().child(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::{Export, Open};

    #[test]
    fn shortcuts_are_written_as_on_the_keys() {
        let binding = KeyBinding::new("ctrl-shift-e", Export, None);
        assert_eq!(written(&binding), "Ctrl+Shift+E");
        assert_eq!(written(&KeyBinding::new("space", Open, None)), "Space");
    }
}
