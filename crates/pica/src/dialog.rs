//! Questions that need more than a click.

use crate::{
    clouds::Choice,
    editing::{Field, Typing},
    homes::Homes,
    links::Linking,
    movie::Plan,
    people::Naming,
    sight,
    suggest::Wish,
    trash,
    window::{ACCENT, BACKGROUND, BORDER, PANEL, Pica, SECONDARY, button},
};
use gpui::{
    Context, Div, FontWeight, IntoElement, MouseButton, SharedString, Stateful, div, prelude::*,
    px, relative, rgb, rgba,
};
use pica_edit::Group;
use pica_library::{Format, Model, Quality, Recipe, Rejects, Says, TO_TRASH};

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    /// What to paste.
    Paste(Vec<Group>),
    /// How to save photos, and which.
    Export(Recipe, Vec<u32>),
    /// What a video of a slideshow is going to be like.
    Movie(Plan),
    /// Whether to stop the one that's being made, and to quit then.
    StopMovie(bool),
    SaveLook,
    Settings,
    Stats,
    /// Every collage that can be gone on with.
    Collages,
    /// How to get an export of Google Photos.
    Takeout,
    /// How to sign in to the service that wants it.
    SignIn,
    /// What to move, and what was shown before the question.
    Trash(Rejects, Option<trash::Before>),
    /// Which album of a cloud library to put photos in.
    Album(Choice),
    /// Where to show a photo.
    Homes(Homes),
    /// The cloud library to send photos to.
    Upload(i64),
    /// Who a link to photos should be for.
    Link(Linking),
    /// Whether to download it.
    Model(Model),
    /// The same for the one that says what photos are worth, and what was asked for.
    Judge(Wish),
    /// Who somebody is.
    Person(Naming),
    /// What to call one of Pica's own albums.
    Rename(i64),
    /// Whether to replace Pica with a newer one.
    Update,
    /// Everything that can be done, and which of the menus is open.
    Menu(usize),
}

const SIZES: [(Option<u32>, &str); 4] = [
    (None, "Full size"),
    (Some(4096), "4096 px"),
    (Some(2048), "2048 px"),
    (Some(1280), "1280 px"),
];
const FORMATS: [(Format, &str); 4] = [
    (Format::Jpeg, "JPEG"),
    (Format::Heic, "HEIC"),
    (Format::Png, "PNG"),
    (Format::Original, "Original"),
];
const QUALITIES: [(Quality, &str); 3] = [
    (Quality::Best, "Best"),
    (Quality::High, "High"),
    (Quality::Small, "Small file"),
];
const DETAILS: [(Says, &str); 3] = [
    (Says::Everything, "All"),
    (Says::NoPlace, "No location"),
    (Says::Nothing, "None"),
];

impl Pica {
    /// Goes through a list of places, or to the one with a number.
    pub fn choose_home(&mut self, how: impl FnOnce(&mut Homes) -> bool, cx: &mut Context<Self>) {
        let Some(Dialog::Homes(homes)) = &mut self.dialog else {
            return;
        };
        if how(homes) {
            self.accept(cx);
        }
        cx.notify();
    }

    /// Does what the dialog is about.
    pub fn accept(&mut self, cx: &mut Context<Self>) {
        match self.dialog.take() {
            Some(Dialog::Paste(groups)) => self.paste(Some(&groups), cx),
            Some(Dialog::Export(recipe, photos)) => self.export(recipe, photos, cx),
            Some(Dialog::Movie(plan)) => self.save_movie(plan, cx),
            Some(Dialog::StopMovie(quits)) => {
                self.stop_movie();
                if quits {
                    cx.quit();
                }
            }
            Some(Dialog::SaveLook) => self.finish_typing(true, cx),
            Some(Dialog::Trash(rejects, before)) => self.trash(rejects, before, cx),
            Some(Dialog::Takeout) => self.choose_folder(cx),
            Some(Dialog::SignIn) => self.go_on_signing_in(cx),
            Some(Dialog::Homes(homes)) => self.go_home(homes, cx),
            Some(Dialog::Collages) => self.open_draft(cx),
            Some(Dialog::Update) => self.update_pica(cx),
            Some(Dialog::Model(model)) => self.get_model(model, cx),
            Some(Dialog::Judge(wish)) => {
                self.get_model(Model::Sight, cx);
                self.grant(wish, cx);
            }
            Some(Dialog::Link(linking)) => self.finish_link(linking, cx),
            Some(Dialog::Upload(source)) => self.library.upload(self.targets(), source),
            Some(album @ Dialog::Album(_)) => {
                self.dialog = Some(album);
                self.finish_typing(true, cx);
            }
            Some(name @ (Dialog::Person(_) | Dialog::Rename(_))) => {
                self.dialog = Some(name);
                self.finish_typing(true, cx);
            }
            // Those apply as soon as they change.
            Some(Dialog::Settings | Dialog::Stats | Dialog::Menu(_)) | None => {}
        }
        cx.notify();
    }

    pub fn dialog(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let dialog = self.dialog.as_ref()?;
        let photos = crate::text::photos(self.targets().len() as u32);
        let get;
        let (title, yes): (String, &str) = match dialog {
            Dialog::Paste(_) => (format!("Paste to {photos}"), "Paste"),
            Dialog::Export(_, own) => {
                let photos = crate::text::photos(own.len() as u32);
                (format!("Export {photos}"), "Choose Folder…")
            }
            Dialog::Movie(_) => ("Save Slideshow as a Video".into(), "Choose Folder…"),
            Dialog::StopMovie(quits) => {
                let yes = if *quits { "Quit" } else { "Stop It" };
                ("A video is being saved".into(), yes)
            }
            Dialog::SaveLook => ("Save as a Look".into(), "Save"),
            Dialog::Trash(rejects, _) => (trash::title(rejects), TO_TRASH),
            Dialog::Settings => ("Settings".into(), "Done"),
            Dialog::Stats => ("Statistics".into(), "Done"),
            Dialog::Collages => ("Collages".into(), "Open"),
            Dialog::Takeout => ("Google Takeout".into(), "Choose Folder…"),
            Dialog::SignIn => {
                let yes = match self.signs_in_by_hand() {
                    true => "Paste and Sign In",
                    false => "Sign In…",
                };
                (self.sign_in_title(), yes)
            }
            Dialog::Album(choice) => {
                let photos = crate::text::photos(choice.photos());
                (format!("Add {photos} to an Album"), "Add")
            }
            Dialog::Homes(_) => ("Show in".into(), "Show"),
            Dialog::Upload(_) => (format!("Upload {photos}"), "Upload"),
            Dialog::Link(linking) => (linking.title(), linking.yes()),
            Dialog::Model(model) => {
                let title;
                (title, get) = sight::title(*model);
                (title.into(), get.as_str())
            }
            Dialog::Judge(_) => {
                get = sight::title(Model::Sight).1;
                ("Let Pica Look at Your Photos".into(), get.as_str())
            }
            Dialog::Person(naming) => (Self::naming_title(naming), "Done"),
            Dialog::Rename(_) => ("Rename the Album".into(), "Rename"),
            Dialog::Update => self.update_title(),
            Dialog::Menu(_) => ("Menu".into(), "Done"),
        };
        let content = match dialog {
            Dialog::Paste(groups) => self.paste_choices(groups, cx),
            Dialog::Export(recipe, _) => self.export_choices(*recipe, cx),
            Dialog::Movie(plan) => self.movie_choices(plan, cx),
            Dialog::StopMovie(_) => {
                let words = "It isn't done yet. If it stops now, there won't be one.";
                div().text_color(rgb(SECONDARY)).child(words)
            }
            Dialog::SaveLook => self.name_field(),
            Dialog::Trash(rejects, _) => trash::explain(rejects),
            Dialog::Settings => self.settings(cx),
            Dialog::Stats => self.stats_page(cx),
            Dialog::Collages => self.shelf_page(cx),
            Dialog::Takeout => explain_takeout(),
            Dialog::SignIn => self.sign_in_steps(cx),
            Dialog::Album(choice) => self.album_choices(choice, cx),
            Dialog::Homes(homes) => self.home_choices(homes, cx),
            Dialog::Upload(source) => self.upload_choices(*source, cx),
            Dialog::Link(linking) => self.link_choices(linking, cx),
            Dialog::Model(model) => sight::explain(*model),
            Dialog::Judge(_) => sight::explain_judge(),
            Dialog::Person(naming) => self.naming(naming, cx),
            Dialog::Rename(_) => self.album_name_field(),
            Dialog::Update => self.explain_update(),
            Dialog::Menu(shown) => self.menu_page(*shown, cx),
        };
        let card =
            div()
                .w(px(match dialog {
                    Dialog::Settings | Dialog::SignIn => 420.0,
                    Dialog::Export(..) | Dialog::Movie(_) => 420.0,
                    Dialog::Stats | Dialog::Collages => 1120.0,
                    Dialog::Menu(_) => 560.0,
                    _ => 340.0,
                }))
                .max_w(relative(0.96))
                .max_h(relative(0.94))
                .p(px(18.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .rounded_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(BORDER))
                .shadow_lg()
                .occlude()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(content)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .when(
                            !matches!(dialog, Dialog::Settings | Dialog::Stats | Dialog::Menu(_)),
                            |answers| {
                                answers.child(button("cancel", "Cancel").on_click(
                                    cx.listener(|this, _, window, cx| this.back(window, cx)),
                                ))
                            },
                        )
                        .when_some(self.recipe(), |answers, recipe| {
                            answers.child(button("copy like this", "Copy").on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.keep_recipe(&recipe);
                                    if let Some(Dialog::Export(_, photos)) = this.dialog.take() {
                                        this.copy_photos(photos, recipe, cx);
                                    }
                                    cx.notify();
                                },
                            )))
                        })
                        .child(
                            button("yes", yes.to_owned())
                                .bg(rgb(ACCENT))
                                .hover(|s| s.bg(rgb(0x3399ff)))
                                .on_click(cx.listener(|this, _, _, cx| this.accept(cx))),
                        ),
                );
        Some(
            div()
                .absolute()
                .size_full()
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .bg(rgba(0x00000080))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.back(window, cx)),
                )
                .child(card.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())),
        )
    }

    fn paste_choices(&self, groups: &[Group], cx: &mut Context<Self>) -> Div {
        let choice = |group: Group| {
            let on = groups.contains(&group);
            let used = self.copied().is_some_and(|copied| copied.has(group));
            chip(("group", group as usize), group.label(), on)
                .when(!used && !on, |chip| chip.text_color(rgb(SECONDARY)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(Dialog::Paste(groups)) = &mut this.dialog {
                        match groups.iter().position(|g| *g == group) {
                            Some(at) => _ = groups.remove(at),
                            None => groups.push(group),
                        }
                    }
                    cx.notify();
                }))
        };
        choices(Group::ALL.map(choice))
    }

    /// The one being made up, if the dialog is for exporting.
    fn recipe(&self) -> Option<Recipe> {
        match self.dialog {
            Some(Dialog::Export(recipe, _)) => Some(recipe),
            _ => None,
        }
    }

    fn change_recipe(&mut self, change: impl FnOnce(&mut Recipe)) {
        if let Some(Dialog::Export(recipe, _)) = &mut self.dialog {
            change(recipe);
        }
    }

    fn export_choices(&self, recipe: Recipe, cx: &mut Context<Self>) -> Div {
        let made = recipe.format != Format::Original;
        let lossy = matches!(recipe.format, Format::Jpeg | Format::Heic);
        // One line each, and every row stays, so that nothing moves below the mouse.
        let words = match recipe.format {
            Format::Jpeg => "With your edits. The originals stay as they are.",
            Format::Heic => "With your edits. Small, but not every app can open it.",
            Format::Png => "With your edits, exact to the last pixel, and large.",
            Format::Original => "The files as they are, without your edits.",
        };
        let matters = |matters: bool, row: Div| row.when(!matters, |row| row.opacity(0.35));
        fn named<T: Copy, const N: usize>(all: [(T, &'static str); N]) -> [(T, SharedString); N] {
            all.map(|(value, name)| (value, name.into()))
        }
        let format = |this: &mut Self, format, _: &mut Context<Self>| {
            this.change_recipe(|recipe| recipe.format = format);
        };
        let longest = |this: &mut Self, longest, _: &mut Context<Self>| {
            this.change_recipe(|recipe| recipe.longest = longest);
        };
        let quality = |this: &mut Self, quality, _: &mut Context<Self>| {
            this.change_recipe(|recipe| recipe.quality = quality);
        };
        let says = |this: &mut Self, says, _: &mut Context<Self>| {
            this.change_recipe(|recipe| recipe.says = says);
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(row(
                "Format",
                named(FORMATS)
                    .into_iter()
                    .filter(|(format, _)| format.is_here()),
                recipe.format,
                format,
                cx,
            ))
            .child(matters(
                made,
                row("Size", named(SIZES), recipe.longest, longest, cx),
            ))
            .child(matters(
                lossy,
                row("Quality", named(QUALITIES), recipe.quality, quality, cx),
            ))
            .child(matters(
                made,
                row("Details", named(DETAILS), recipe.says, says, cx),
            ))
            .child(div().text_color(rgb(SECONDARY)).child(words))
    }

    fn name_field(&self) -> Div {
        let typing = self.editing.typing.as_ref();
        typed(typing.filter(|t| t.what == Field::LookName))
    }
}

/// A field with what's being typed.
pub fn typed(typing: Option<&Typing>) -> Div {
    let (text, fresh) = typing.map_or((String::new(), false), |t| (t.text.clone(), t.fresh));
    let fresh = fresh && !text.is_empty();
    div()
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .rounded_md()
        .bg(rgb(BACKGROUND))
        .border_1()
        .border_color(rgb(ACCENT))
        .child(
            div()
                .when(fresh, |text| text.bg(rgb(0x1f4a75)))
                .child(SharedString::from(text)),
        )
        .when(!fresh, |field| field.child(caret()))
}

fn explain_takeout() -> Div {
    let words = |text: &'static str| div().text_color(rgb(SECONDARY)).child(text);
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(10.0))
        .child(words(
            "Google gives you a copy of all your photos. Order one, unpack it, and choose \
             the folder.",
        ))
        .child(words(
            "Your albums, people, favorites and archive come with it. Photos that you have \
             elsewhere, too, are recognized.",
        ))
        .child(
            button("takeout", "Open Google Takeout")
                .on_click(|_, _, cx| cx.open_url("https://takeout.google.com/settings/takeout")),
        )
}

/// Where typed text goes.
pub fn caret() -> Div {
    div().w(px(1.0)).h(px(13.0)).bg(rgb(0xffffff))
}

pub fn choices(chips: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div().flex().flex_wrap().gap(px(6.0)).children(chips)
}

/// A name and one chip for each choice.
pub fn row<T: Copy + PartialEq + 'static>(
    name: &'static str,
    all: impl IntoIterator<Item = (T, SharedString)>,
    now: T,
    set: impl Fn(&mut Pica, T, &mut Context<Pica>) + Clone + 'static,
    cx: &mut Context<Pica>,
) -> Div {
    let choice = |(at, (value, label)): (usize, (T, SharedString))| {
        let set = set.clone();
        chip((name, at), label, value == now).on_click(cx.listener(move |this, _, _, cx| {
            set(this, value, cx);
            cx.notify();
        }))
    };
    let name = div()
        .w(px(64.0))
        .flex_none()
        .text_color(rgb(SECONDARY))
        .child(name);
    let chips = all.into_iter().enumerate().map(choice);
    div()
        .flex()
        .items_center()
        .child(name)
        .child(choices(chips))
}

/// Something that's on or off.
pub fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> Stateful<Div> {
    button(id, label).when(on, |chip| {
        chip.bg(rgb(ACCENT)).hover(|s| s.bg(rgb(0x3399ff)))
    })
}
