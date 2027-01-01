//! Signing in to a cloud library whose service has a page for that.
//!
//! The page opens over the window, and Pica goes on by itself once the user is
//! signed in. If that doesn't work for an account, their own browser does it, and
//! they copy what it gets.

use crate::{
    dialog::Dialog,
    webpage::{GOOGLE, Outcome, Page, Site},
    window::{Pica, SECONDARY, button, native},
};
use futures::{
    StreamExt as _,
    channel::mpsc::{self, UnboundedSender},
    future::{Either, select},
};
use gpui::{AsyncApp, Context, Div, SharedString, WeakEntity, div, prelude::*, px, rgb};
use std::time::Duration;

/// How often to look whether the user is signed in.
const OFTEN: Duration = Duration::from_millis(400);

#[derive(Default)]
pub struct Signing {
    /// Tells the service's page what's next, while it's open.
    page: Option<UnboundedSender<Outcome>>,
    /// The user would rather use their browser.
    by_hand: bool,
    /// What the service is called.
    name: SharedString,
}

impl Pica {
    /// Shows how to sign in as soon as that's necessary, and stops when it isn't.
    pub fn follow_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(sign_in) = &self.status.sign_in {
            let door = self.library.doors().find(|door| door.id == sign_in.door);
            self.signing.name = door.map_or("", |door| door.name).into();
        }
        match (&self.status.sign_in, &self.dialog) {
            (Some(sign_in), None) if self.signing.page.is_none() => {
                let is_new = !sign_in.busy && sign_in.error.is_none();
                if !is_new || !self.open_sign_in_page(cx) {
                    self.dialog = Some(Dialog::SignIn);
                }
            }
            (Some(_), _) => {}
            (None, dialog) => {
                // Cancelling closes it first, so this is the end of it.
                if *dialog == Some(Dialog::SignIn) {
                    self.dialog = None;
                    if self.status.error.is_none() {
                        let name = self.signing.name.clone();
                        self.say(format!("Signed in to {name}"), cx);
                    }
                }
                if let Some(page) = std::mem::take(&mut self.signing).page {
                    let _ = page.unbounded_send(Outcome::Cancelled);
                }
            }
        }
    }

    /// Opens the page over the window, unless it has to be done by hand. Returns
    /// whether it does.
    fn open_sign_in_page(&mut self, cx: &mut Context<Self>) -> bool {
        let sign_in = self.status.sign_in.as_ref().filter(|s| !s.busy);
        let sign_in = sign_in.filter(|s| !self.signing.by_hand && Site::at(s.page).is_some());
        let Some((door, address)) = sign_in.map(|s| (s.door, s.page)) else {
            return false;
        };
        let (tell, mut told) = mpsc::unbounded();
        self.signing.page = Some(tell.clone());
        // AppKit calls back at once when a sheet opens or closes. So both happen
        // here, where nothing of the app is borrowed.
        let page = async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let over = cx.update(|cx| {
                let window = cx.windows().first().copied()?;
                window.update(cx, |_, window, _| native(window)).ok()?
            });
            let page = match cfg!(feature = "shot") {
                // While the app works by itself, nothing is ever shown.
                true => Page::open(address, None, tell),
                false => over.and_then(|over| Page::open(address, Some(over), tell)),
            };
            let outcome = match &page {
                Some(page) => loop {
                    let pause = cx.background_executor().timer(OFTEN);
                    match select(told.next(), pause).await {
                        Either::Left((outcome, _)) => break outcome,
                        Either::Right(_) => page.look_for_token(),
                    }
                },
                None => Some(Outcome::ByHand),
            };
            drop(page);
            let _ = this.update(cx, |this, cx| {
                this.signing.page = None;
                match outcome {
                    Some(Outcome::SignedIn(token)) => {
                        this.dialog = Some(Dialog::SignIn);
                        this.library.sign_in(door, token);
                    }
                    Some(Outcome::ByHand) => {
                        this.signing.by_hand = true;
                        this.dialog = Some(Dialog::SignIn);
                    }
                    Some(Outcome::Cancelled) | None => this.library.cancel_sign_in(),
                }
                cx.notify();
            });
        };
        cx.spawn(page).detach();
        true
    }

    /// Opens the page once more, or goes on with what the user has copied.
    pub fn go_on_signing_in(&mut self, cx: &mut Context<Self>) {
        // Until that has worked.
        self.dialog = match self.open_sign_in_page(cx) {
            true => None,
            false => {
                self.finish_sign_in(cx);
                Some(Dialog::SignIn)
            }
        };
    }

    /// Goes on with what the user has copied.
    pub fn finish_sign_in(&mut self, cx: &mut Context<Self>) {
        if let Some(sign_in) = self.status.sign_in.as_ref().filter(|s| !s.busy) {
            let copied = clipboard(cx).unwrap_or_default();
            self.library.sign_in(sign_in.door, copied);
        }
    }

    /// Whether the user brings something back from their browser.
    pub fn signs_in_by_hand(&self) -> bool {
        let page = self.status.sign_in.as_ref().map(|sign_in| sign_in.page);
        self.signing.by_hand || !page.is_some_and(|page| Site::at(page).is_some())
    }

    pub fn sign_in_title(&self) -> String {
        format!("Sign in to {}", self.signing.name)
    }

    pub fn sign_in_steps(&self, cx: &mut Context<Self>) -> Div {
        let Some(sign_in) = &self.status.sign_in else {
            return div();
        };
        let words = |text: &'static str| div().text_color(rgb(SECONDARY)).child(text);
        let step = |number: &'static str, text: &'static str| {
            let number = div().flex_none().w(px(16.0)).child(number);
            let text = div().flex_1().min_w_0().child(text);
            div().w_full().flex().child(number).child(text)
        };
        let page = sign_in.page;
        let by_hand = self.signs_in_by_hand();
        let company = Site::at(page).unwrap_or(&GOOGLE).company;
        let is_google = company == GOOGLE.company;
        let [intro, first, second, about] = match is_google {
            true => [
                "Google has no official way in, so Pica signs in as an Android phone would.",
                "Sign in on Google's page and choose “I agree”. The page then never finishes \
                 loading, which is fine.",
                "Open your browser's developer tools with ⌥⌘I. Under Application, or Storage, \
                 find the cookies of accounts.google.com, and copy the value of oauth_token.",
                "This sign-in can open your whole Google account, not only photos. Pica only \
                 uses it for photos, keeps it in this Mac's Keychain, and forgets it when you \
                 remove the library here.",
            ],
            false => [
                "Apple has no official way in, so Pica signs in as your browser would.",
                "Sign in on Apple's page, and choose “Keep me signed in”.",
                "Open your browser's developer tools with ⌥⌘I, and reload the page. Under \
                 Network, choose what comes from setup.icloud.com, and copy all of the Cookie \
                 line of its request.",
                "This sign-in can open all of your iCloud, not only photos. Pica only uses it \
                 for photos, keeps it in this Mac's Keychain, and forgets it when you remove the \
                 library here.",
            ],
        };
        let steps = [
            step("1", first),
            step("2", second),
            step("3", "Come back and paste it here."),
        ];
        let browser = match by_hand {
            true => button("page", format!("Open {company}'s Page"))
                .on_click(move |_, _, cx| cx.open_url(page)),
            false => {
                button("browser", "Use My Browser…").on_click(cx.listener(|this, _, _, cx| {
                    this.signing.by_hand = true;
                    cx.notify();
                }))
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(words(intro))
            .when(by_hand, |all| all.children(steps))
            .child(words(about))
            .children(match (sign_in.busy, &sign_in.error) {
                (true, _) => Some(div().child("Signing in…")),
                (false, Some(error)) => Some(div().text_color(rgb(0xff7a70)).child(error.clone())),
                (false, None) => None,
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(browser)
                    .children(is_google.then(|| {
                        button("takeout", "Use a Takeout…").on_click(cx.listener(
                            |this, _, _, cx| {
                                this.dialog = Some(Dialog::Takeout);
                                this.library.cancel_sign_in();
                                cx.notify();
                            },
                        ))
                    })),
            )
    }
}

fn clipboard(cx: &mut Context<Pica>) -> Option<String> {
    #[cfg(feature = "shot")]
    if let Some(copied) = crate::shot::copied() {
        return Some(copied.into());
    }
    cx.read_from_clipboard()?.text()
}
