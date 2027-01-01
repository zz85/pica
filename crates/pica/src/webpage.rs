//! A company's own page for signing in, in a sheet over Pica's window.
//!
//! The page asks for the password, and WebKit shows it in a process of its own.
//! Pica adds nothing to the page and doesn't look into it. What it knows is the
//! address, which is always on screen, and the cookies that a sign-in ends with.
//! Everything else is forgotten when the sheet closes, because nothing of it is ever
//! on the disk.
//!
//! The view says what it is: WebKit on macOS. Google doesn't want anything to
//! sign in under the name of another browser, and may turn away this one. Then
//! the user's own browser is the way.

use block2::{DynBlock, RcBlock};
use futures::channel::mpsc::UnboundedSender;
use gpui::Window;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, NSObjectProtocol, ProtocolObject, Sel},
    sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSApplication,
    NSBackingStoreType, NSButton, NSColor, NSEvent, NSEventModifierFlags, NSFont, NSTextAlignment,
    NSTextField, NSView, NSWindow, NSWindowStyleMask, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSError, NSHTTPCookie, NSObject, NSPoint, NSRect, NSSize, NSString, NSURL,
    NSURLRequest,
};
use objc2_web_kit::{
    WKHTTPCookieStore, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationType, WKUIDelegate, WKWebView, WKWebViewConfiguration,
    WKWebsiteDataStore, WKWindowFeatures,
};
use std::{
    cell::{Cell, OnceCell},
    ptr::NonNull,
};

const WIDTH: f64 = 460.0;
const HEIGHT: f64 = 720.0;
/// The address above the page, and what's said below it.
const TOP: f64 = 36.0;
const BOTTOM: f64 = 104.0;

/// One whose page it can be.
#[derive(Debug)]
pub struct Site {
    pub company: &'static str,
    /// What's said below the page.
    about: &'static str,
    /// Whether all of the page may come from this host.
    is_home: fn(&str) -> bool,
    /// Who parts of it may come from, such as the question whether it's a person.
    parts: &'static [&'static str],
    /// What the address says about how it's going. Nothing else is known.
    trouble: fn(&str) -> Option<&'static str>,
    /// Ends the sign-in.
    cookie: &'static str,
    /// Who else gets cookies that are necessary, if one isn't enough.
    others: Option<&'static str>,
}

pub static GOOGLE: Site = Site {
    company: "Google",
    about: "Only Google sees your password. Pica gets a sign-in that could open your whole \
         Google account. It uses that for photos only, and keeps it in this Mac's Keychain.",
    is_home: is_google,
    parts: &["google.com", "youtube.com"],
    trouble: trouble_at_google,
    cookie: "oauth_token",
    others: None,
};

pub static APPLE: Site = Site {
    company: "Apple",
    about: "Only Apple sees your password. Choose “Keep me signed in”. Pica gets a sign-in that \
         could open all of your iCloud. It uses that for photos only, and keeps it in this Mac's \
         Keychain.",
    is_home: |host| matches!(host, "www.icloud.com" | "idmsa.apple.com"),
    parts: &["apple.com", "icloud.com", "cdn-apple.com"],
    trouble: |_| None,
    cookie: "X-APPLE-WEBAUTH-TOKEN",
    others: Some("setup.icloud.com"),
};

const REFUSED: &str = "Google doesn't let this account sign in here. Your browser can do it.";
const NO_PASSKEYS: &str = "Passkeys and security keys don't work in here. Choose “Try another way”, \
     or use your browser.";

/// What came of it.
pub enum Outcome {
    /// The value of the cookie, or all of them.
    SignedIn(String),
    Cancelled,
    /// The user would rather do it in a browser.
    ByHand,
}

/// Where a link or a page leads.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Here,
    /// To the user's browser.
    Out,
    Nowhere,
}

/// Google's sign-in also passes by its addresses in other countries and YouTube's.
fn is_google(host: &str) -> bool {
    let is_country = |end: &str| {
        let end = end
            .strip_prefix("co.")
            .or(end.strip_prefix("com."))
            .unwrap_or(end);
        end == "com" || end.len() == 2 && end.bytes().all(|b| b.is_ascii_lowercase())
    };
    let google = host.strip_prefix("accounts.google.");
    host == "accounts.youtube.com" || google.is_some_and(is_country)
}

fn trouble_at_google(path: &str) -> Option<&'static str> {
    if path.ends_with("/rejected") {
        return Some(REFUSED);
    }
    let asks = |how: &str| path.contains(&format!("/challenge/{how}"));
    (asks("pk") || asks("sk")).then_some(NO_PASSKEYS)
}

/// Tests have pages of their own on this computer.
fn is_test(scheme: &str, host: &str) -> bool {
    cfg!(feature = "shot") && (scheme, host) == ("http", "127.0.0.1")
}

impl Site {
    /// Whose page is at this address, if that can be shown here.
    pub fn at(address: &str) -> Option<&'static Self> {
        let url = NSURL::URLWithString(&NSString::from_str(address))?;
        let (scheme, host, path) = parts(&url);
        if is_test(&scheme, &host) {
            return Some(match path.starts_with("/photos") {
                true => &APPLE,
                false => &GOOGLE,
            });
        }
        let mut all = [&GOOGLE, &APPLE].into_iter();
        all.find(|site| scheme == "https" && (site.is_home)(&host))
    }

    /// `whole` if it's about the whole page rather than a part of it, and `asked` if
    /// the user has clicked a link.
    fn way(&self, scheme: &str, host: &str, whole: bool, asked: bool) -> Way {
        let is_of = |name: &&str| host == *name || host.ends_with(&format!(".{name}"));
        match scheme {
            _ if is_test(scheme, host) => Way::Here,
            "https" if (self.is_home)(host) => Way::Here,
            "about" if !whole => Way::Here,
            "https" if !whole && self.parts.iter().any(is_of) => Way::Here,
            "https" if asked => Way::Out,
            _ => Way::Nowhere,
        }
    }

    /// What a finished sign-in leaves behind for the page at this host: the value of the
    /// one cookie, or all that are necessary.
    fn find(&self, host: &str, cookies: &[Cookie]) -> Option<String> {
        let here = |cookie: &&Cookie| belongs(&cookie.domain, host);
        let is_it = |cookie: &&Cookie| cookie.name == self.cookie && !cookie.value.is_empty();
        let found = cookies.iter().filter(here).find(is_it)?;
        let Some(other) = self.others else {
            return Some(found.value.clone());
        };
        let wanted = cookies.iter();
        let wanted = wanted.filter(|cookie| here(cookie) || belongs(&cookie.domain, other));
        let mut all: Vec<String> = wanted
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect();
        all.sort();
        Some(all.join("; "))
    }
}

struct Cookie {
    name: String,
    value: String,
    domain: String,
}

/// Whether a cookie of a domain belongs to the page at this host.
fn belongs(domain: &str, host: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    host == domain || host.ends_with(&format!(".{domain}")) && domain.contains('.')
}

/// Scheme, host and path.
fn parts(url: &NSURL) -> (String, String, String) {
    let text = |part: Option<Retained<NSString>>| part.map(|s| s.to_string()).unwrap_or_default();
    let lower = |part| text(part).to_ascii_lowercase();
    (lower(url.scheme()), lower(url.host()), text(url.path()))
}

struct Ivars {
    site: &'static Site,
    tell: UnboundedSender<Outcome>,
    /// It's told once.
    is_over: Cell<bool>,
    address: OnceCell<Retained<NSTextField>>,
    words: OnceCell<Retained<NSTextField>>,
}

define_class!(
    // SAFETY: NSObject can be subclassed, and there's no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PicaSignInPage"]
    #[ivars = Ivars]
    struct Keeper;

    unsafe impl NSObjectProtocol for Keeper {}

    // SAFETY: these are as WebKit declares them.
    unsafe impl WKNavigationDelegate for Keeper {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide(
            &self,
            _: &WKWebView,
            action: &WKNavigationAction,
            answer: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            answer.call((match self.follow(action) {
                Way::Here => WKNavigationActionPolicy::Allow,
                _ => WKNavigationActionPolicy::Cancel,
            },));
        }

        #[unsafe(method(webView:didCommitNavigation:))]
        fn arrived(&self, web: &WKWebView, _: Option<&WKNavigation>) {
            // SAFETY: it's called on the main thread, as is all of this.
            if let Some(url) = unsafe { web.URL() } {
                let (_, host, path) = parts(&url);
                let site = self.ivars().site;
                self.say((site.trouble)(&path).unwrap_or(site.about));
                self.show_address(&host);
            }
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed(&self, _: &WKWebView, _: Option<&WKNavigation>, error: &NSError) {
            // Stopping a page on its way to somewhere else counts as an error, too.
            let is_stopped = error.code() == 102 || error.code() == -999;
            if !is_stopped {
                let company = self.ivars().site.company;
                let why = error.localizedDescription();
                self.say(&format!("Can't open {company}'s page. {why}"));
            }
        }
    }

    // SAFETY: as above.
    unsafe impl WKUIDelegate for Keeper {
        #[unsafe(method_id(webView:createWebViewWithConfiguration:forNavigationAction:windowFeatures:))]
        fn open_window(
            &self,
            _: &WKWebView,
            _: &WKWebViewConfiguration,
            _: &WKNavigationAction,
            _: &WKWindowFeatures,
        ) -> Option<Retained<WKWebView>> {
            // Where it leads was decided before.
            None
        }
    }

    impl Keeper {
        #[unsafe(method(cancelSignIn:))]
        fn cancel(&self, _: Option<&AnyObject>) {
            self.finish(Outcome::Cancelled);
        }

        #[unsafe(method(signInByHand:))]
        fn by_hand(&self, _: Option<&AnyObject>) {
            self.finish(Outcome::ByHand);
        }
    }
);

impl Keeper {
    fn new(
        site: &'static Site,
        tell: UnboundedSender<Outcome>,
        mtm: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(Ivars {
            site,
            tell,
            is_over: Cell::new(false),
            address: OnceCell::new(),
            words: OnceCell::new(),
        });
        // SAFETY: that's how every NSObject starts.
        unsafe { msg_send![super(this), init] }
    }

    fn finish(&self, outcome: Outcome) {
        if !self.ivars().is_over.replace(true) {
            let _ = self.ivars().tell.unbounded_send(outcome);
        }
    }

    fn say(&self, words: &str) {
        if let Some(field) = self.ivars().words.get() {
            field.setStringValue(&NSString::from_str(words));
        }
    }

    fn show_address(&self, host: &str) {
        if let Some(field) = self.ivars().address.get() {
            field.setStringValue(&NSString::from_str(host));
        }
    }

    fn follow(&self, action: &WKNavigationAction) -> Way {
        // SAFETY: on the main thread, with an action that's there.
        let (url, frame, kind) = unsafe {
            let frame = action.targetFrame().map(|frame| frame.isMainFrame());
            (action.request().URL(), frame, action.navigationType())
        };
        let Some(url) = url else {
            return Way::Nowhere;
        };
        let (scheme, host, _) = parts(&url);
        // Without a frame, it wants a window of its own.
        let is_new = frame.is_none();
        let asked = is_new || kind == WKNavigationType::LinkActivated;
        let site = self.ivars().site;
        let way = match site.way(&scheme, &host, frame.unwrap_or(true), asked) {
            Way::Here if is_new => Way::Out,
            way => way,
        };
        match way {
            Way::Here => {}
            Way::Out => open_in_browser(&url),
            Way::Nowhere if frame == Some(true) => self.say(&format!(
                "This account signs in on a page that isn't {}'s. Use your browser for it.",
                site.company
            )),
            Way::Nowhere => {}
        }
        way
    }
}

/// While the app works by itself, nothing opens on the user's screen.
fn open_in_browser(url: &NSURL) {
    if !cfg!(feature = "shot") {
        NSWorkspace::sharedWorkspace().openURL(url);
    }
}

define_class!(
    // SAFETY: NSWindow can be subclassed, and there's no Drop.
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    #[name = "PicaSignInSheet"]
    struct Sheet;

    impl Sheet {
        /// The menu has Pica's commands. Here, its keys are those of every text field.
        #[unsafe(method(performKeyEquivalent:))]
        fn key(&self, event: &NSEvent) -> bool {
            self.takes(event)
                // SAFETY: the same event for the same method.
                || unsafe { msg_send![super(self), performKeyEquivalent: event] }
        }
    }
);

fn editing(typed: &str, shift: bool) -> Option<Sel> {
    Some(match (typed, shift) {
        ("x", false) => sel!(cut:),
        ("c", false) => sel!(copy:),
        ("v", _) => sel!(paste:),
        ("a", false) => sel!(selectAll:),
        ("z", false) => sel!(undo:),
        ("z", true) => sel!(redo:),
        _ => return None,
    })
}

impl Sheet {
    /// Whether a key was for a text field here, or for Pica behind it.
    fn takes(&self, event: &NSEvent) -> bool {
        let held = event.modifierFlags() & NSEventModifierFlags::DeviceIndependentFlagsMask;
        let held = held & !NSEventModifierFlags::CapsLock;
        let typed = event.charactersIgnoringModifiers();
        let typed = typed
            .map(|typed| typed.to_string().to_lowercase())
            .unwrap_or_default();
        if held.contains(NSEventModifierFlags::Command) {
            let shift = held.contains(NSEventModifierFlags::Shift);
            if let Some(action) = editing(&typed, shift) {
                let app = NSApplication::sharedApplication(self.mtm());
                let sender: &AnyObject = self;
                // SAFETY: these take the sender and nothing else.
                return unsafe { app.sendAction_to_from(action, None, Some(sender)) };
            }
            // To quit or hide the app is fine. Nothing else gets to what's behind.
            let is_letter = typed.chars().all(char::is_alphanumeric) && !typed.is_empty();
            if is_letter && !matches!(&*typed, "q" | "h") {
                return true;
            }
        }
        false
    }

    fn new(size: NSSize, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        let area = NSRect::new(NSPoint::ZERO, size);
        // SAFETY: a window like any other. It isn't on a screen until it's told to.
        let this: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithContentRect: area,
                styleMask: NSWindowStyleMask::Titled,
                backing: NSBackingStoreType::Buffered,
                defer: true
            ]
        };
        // SAFETY: it's kept as long as it's used, and AppKit mustn't free it, too.
        unsafe { this.setReleasedWhenClosed(false) };
        this.setPreventsApplicationTerminationWhenModal(false);
        // SAFETY: the name is a constant set up by the framework.
        let dark = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua });
        this.setAppearance(dark.as_deref());
        this
    }
}

/// What a page is shown over.
pub fn over(window: &Window) -> Option<Retained<NSWindow>> {
    crate::system::native(window)
}

/// The open page. It closes when this is dropped, which must not happen while
/// the app is borrowed, as AppKit calls back.
pub struct Page {
    sheet: Retained<Sheet>,
    over: Option<Retained<NSWindow>>,
    web: Retained<WKWebView>,
    store: Retained<WKHTTPCookieStore>,
    keeper: Retained<Keeper>,
}

impl Page {
    /// Opens it over a window, or out of sight if there's none.
    pub fn open(
        address: &str,
        over: Option<Retained<NSWindow>>,
        tell: UnboundedSender<Outcome>,
    ) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let site = Site::at(address)?;
        let url = NSURL::URLWithString(&NSString::from_str(address))?;
        let keeper = Keeper::new(site, tell, mtm);
        // As high as there's room for.
        let room = over
            .as_ref()
            .map_or(HEIGHT, |over| over.frame().size.height - 80.0);
        let size = NSSize::new(WIDTH, room.clamp(480.0, HEIGHT));
        let sheet = Sheet::new(size, mtm);

        // SAFETY: all of it happens on the main thread, and what WebKit only refers
        // to, the keeper, is in the same struct.
        let (web, store) = unsafe {
            let setup = WKWebViewConfiguration::new(mtm);
            // Only in memory, and not shared with anything.
            let data = WKWebsiteDataStore::nonPersistentDataStore(mtm);
            setup.setWebsiteDataStore(&data);
            setup
                .preferences()
                .setJavaScriptCanOpenWindowsAutomatically(false);
            #[cfg(feature = "shot")]
            look::keep_quiet(&setup.preferences());
            let area = NSRect::new(
                NSPoint::new(0.0, BOTTOM),
                NSSize::new(size.width, size.height - TOP - BOTTOM),
            );
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), area, &setup);
            web.setNavigationDelegate(Some(ProtocolObject::from_ref(&*keeper)));
            web.setUIDelegate(Some(ProtocolObject::from_ref(&*keeper)));
            web.setAllowsLinkPreview(false);
            let store = data.httpCookieStore();
            (web, store)
        };
        let content = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, size));
        let address = words(&format!("Opening {}'s page…", site.company), mtm);
        address.setAlignment(NSTextAlignment::Center);
        address.setFont(Some(&NSFont::boldSystemFontOfSize(12.0)));
        address.setFrame(NSRect::new(
            NSPoint::new(16.0, size.height - TOP + 9.0),
            NSSize::new(size.width - 32.0, 17.0),
        ));
        let about = words(site.about, mtm);
        about.setTextColor(Some(&NSColor::secondaryLabelColor()));
        about.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        about.setFrame(NSRect::new(
            NSPoint::new(16.0, 46.0),
            NSSize::new(size.width - 32.0, 46.0),
        ));
        // SAFETY: the keeper has both methods, and they take the sender.
        let button = |title: &str, action: Sel| unsafe {
            let title = NSString::from_str(title);
            NSButton::buttonWithTitle_target_action(&title, Some(&keeper), Some(action), mtm)
        };
        let browser = button("Use My Browser…", sel!(signInByHand:));
        let cancel = button("Cancel", sel!(cancelSignIn:));
        cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
        browser.setFrame(NSRect::new(
            NSPoint::new(10.0, 8.0),
            NSSize::new(150.0, 30.0),
        ));
        cancel.setFrame(NSRect::new(
            NSPoint::new(size.width - 100.0, 8.0),
            NSSize::new(90.0, 30.0),
        ));
        for view in [&***address, &***about, &***browser, &***cancel, &**web] {
            content.addSubview(view);
        }
        let _ = keeper.ivars().address.set(address);
        let _ = keeper.ivars().words.set(about);
        sheet.setContentView(Some(&content));
        sheet.makeFirstResponder(Some(&web));
        // SAFETY: on the main thread.
        unsafe { web.loadRequest(&NSURLRequest::requestWithURL(&url)) };
        if let Some(over) = &over {
            over.beginSheet_completionHandler(&sheet, None);
        }
        let page = Self {
            sheet,
            over,
            web,
            store,
            keeper,
        };
        #[cfg(feature = "shot")]
        look::opened(&page);
        Some(page)
    }
}

impl Page {
    /// Ends this if the cookies are there. WebKit doesn't always say when it comes, and
    /// the page goes on loading after that, so this has to be asked now and then.
    pub fn look_for_token(&self) {
        // SAFETY: on the main thread, as is all of this.
        let url = unsafe { self.web.URL() };
        let host = url.map(|url| parts(&url).1).unwrap_or_default();
        let keeper = self.keeper.clone();
        let found = RcBlock::new(move |all: NonNull<NSArray<NSHTTPCookie>>| {
            // SAFETY: WebKit hands it over for as long as this takes.
            let all = unsafe { all.as_ref() };
            let read = |cookie: Retained<NSHTTPCookie>| Cookie {
                name: cookie.name().to_string(),
                value: cookie.value().to_string(),
                domain: cookie.domain().to_string(),
            };
            let all: Vec<Cookie> = all.iter().map(read).collect();
            if let Some(found) = keeper.ivars().site.find(&host, &all) {
                keeper.finish(Outcome::SignedIn(found));
            }
        });
        // SAFETY: the answer comes on the main thread, too.
        unsafe { self.store.getAllCookies(&found) };
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        #[cfg(feature = "shot")]
        look::closed();
        // SAFETY: on the main thread, where it was made.
        unsafe {
            self.web.stopLoading();
            self.web.setNavigationDelegate(None);
            self.web.setUIDelegate(None);
        }
        if let Some(over) = &self.over {
            over.endSheet(&self.sheet);
        }
        self.sheet.orderOut(None);
        self.sheet.setContentView(None);
    }
}

fn words(text: &str, mtm: MainThreadMarker) -> Retained<NSTextField> {
    NSTextField::wrappingLabelWithString(&NSString::from_str(text), mtm)
}

/// For the app that works by itself: what a person would see and click. The sheet
/// is never on a screen then.
#[cfg(feature = "shot")]
pub mod look {
    use super::*;
    use futures::channel::oneshot;
    use image::{RgbaImage, imageops};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::NSDictionary;
    use objc2_web_kit::WKPreferences;
    use std::cell::RefCell;

    thread_local! {
        static OPEN: RefCell<Option<(Retained<Sheet>, Retained<WKWebView>)>> =
            const { RefCell::new(None) };
    }

    /// Signing in to Apple can also happen in a window of macOS. Nobody would see who wants
    /// that, or why.
    pub fn keep_quiet(preferences: &WKPreferences) {
        let setter = sel!(_setExtensibleSSOEnabled:);
        if preferences.respondsToSelector(setter) {
            // SAFETY: it's there, and takes a yes or no.
            unsafe { msg_send![preferences, _setExtensibleSSOEnabled: false] }
        }
    }

    pub fn opened(page: &Page) {
        OPEN.set(Some((page.sheet.clone(), page.web.clone())));
    }

    pub fn closed() {
        OPEN.set(None);
    }

    fn open() -> Option<(Retained<Sheet>, Retained<WKWebView>)> {
        OPEN.with_borrow(Clone::clone)
    }

    pub fn is_loading() -> bool {
        // SAFETY: on the main thread, as it's only there.
        open().is_some_and(|(_, web)| unsafe { web.isLoading() })
    }

    /// Clicks the button whose title begins like this.
    pub fn press(title: &str) -> bool {
        let content = open().and_then(|(sheet, _)| sheet.contentView());
        let buttons = content.into_iter().flat_map(|content| content.subviews());
        let mut buttons = buttons.filter_map(|view| view.downcast::<NSButton>().ok());
        let button = buttons.find(|button| button.title().to_string().starts_with(title));
        // SAFETY: it's one of ours, and there.
        button
            .map(|button| unsafe { button.performClick(None) })
            .is_some()
    }

    fn read(picture: &NSBitmapImageRep) -> Option<RgbaImage> {
        let none = NSDictionary::new();
        // SAFETY: there are no options that could have a wrong type.
        let png = unsafe {
            picture.representationUsingType_properties(NSBitmapImageFileType::PNG, &none)
        };
        Some(image::load_from_memory(&png?.to_vec()).ok()?.to_rgba8())
    }

    /// The sheet with the page in it, this many pixels for each point.
    pub async fn picture(scale: f32) -> Option<RgbaImage> {
        let (sheet, web) = open()?;
        let content = sheet.contentView()?;
        let area = content.bounds();
        let around = content.bitmapImageRepForCachingDisplayInRect(area)?;
        content.cacheDisplayInRect_toBitmapImageRep(area, &around);
        let (sender, receiver) = oneshot::channel();
        let sender = Cell::new(Some(sender));
        let done = RcBlock::new(move |image: *mut NSImage, _: *mut NSError| {
            // SAFETY: WebKit hands it over for as long as this takes.
            let data = unsafe { image.as_ref() }.and_then(|image| image.TIFFRepresentation());
            let page = data.and_then(|data| NSBitmapImageRep::imageRepWithData(&data));
            if let Some(sender) = sender.take() {
                let _ = sender.send(page.and_then(|page| read(&page)));
            }
        });
        // SAFETY: on the main thread.
        unsafe { web.takeSnapshotWithConfiguration_completionHandler(None, &done) };
        let page = receiver.await.ok()??;
        let size = |points: f64| (points as f32 * scale).round() as u32;
        let fit = |picture: &RgbaImage, width, height| {
            let filter = imageops::FilterType::Triangle;
            imageops::resize(picture, size(width), size(height), filter)
        };
        let mut all = RgbaImage::from_pixel(
            size(area.size.width),
            size(area.size.height),
            [40, 40, 40, 255].into(),
        );
        let around = fit(&read(&around)?, area.size.width, area.size.height);
        imageops::overlay(&mut all, &around, 0, 0);
        let place = web.frame().size;
        let page = fit(&page, place.width, place.height);
        imageops::replace(&mut all, &page, 0, size(TOP).into());
        Some(all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a page's own address leads.
    fn page(site: &Site, address: &str) -> Way {
        let (scheme, rest) = address.split_once("://").unwrap();
        let host = rest.split('/').next().unwrap();
        site.way(scheme, host, true, false)
    }

    #[test]
    fn only_googles_sign_in_opens_here() {
        for address in [
            "https://accounts.google.com/EmbeddedSetup",
            "https://accounts.google.de/accounts/SetSID",
            "https://accounts.google.co.uk/accounts/SetSID",
            "https://accounts.google.com.sg/accounts/SetSID",
            "https://accounts.youtube.com/accounts/SetSID",
        ] {
            assert_eq!(page(&GOOGLE, address), Way::Here, "{address}");
        }
        for address in [
            "http://accounts.google.com/EmbeddedSetup",
            "https://accounts.google.com.example.org/EmbeddedSetup",
            "https://accounts.google.evil.com/EmbeddedSetup",
            "https://accounts.google./EmbeddedSetup",
            "https://accounts-google.com/EmbeddedSetup",
            "https://myaccount.google.com/",
            "https://www.icloud.com/photos/",
            "https://sso.example.org/saml",
            "file:///etc/passwd",
            "about://blank",
        ] {
            assert_eq!(page(&GOOGLE, address), Way::Nowhere, "{address}");
        }
        // Help opens in the browser, but only after a click.
        let way = |scheme, host, whole, asked| GOOGLE.way(scheme, host, whole, asked);
        assert_eq!(way("https", "support.google.com", true, true), Way::Out);
        assert_eq!(way("mailto", "", true, true), Way::Nowhere);
        // Parts of the page can come from elsewhere at Google.
        assert_eq!(way("https", "www.google.com", false, false), Way::Here);
        assert_eq!(way("about", "", false, false), Way::Here);
        assert_eq!(way("https", "example.org", false, false), Way::Nowhere);

        let company = |address| Site::at(address).map(|site| site.company);
        let google = "https://accounts.google.com/EmbeddedSetup";
        assert_eq!(company(google), Some("Google"));
        for other in [
            "https://accounts.google.com@example.org/EmbeddedSetup",
            "https://example.com/sign-in",
            "",
        ] {
            assert_eq!(company(other), None, "{other}");
        }
    }

    #[test]
    fn only_apples_sign_in_opens_here() {
        let photos = "https://www.icloud.com/photos/";
        assert_eq!(Site::at(photos).unwrap().company, "Apple");
        assert_eq!(page(&APPLE, photos), Way::Here);
        for address in [
            "http://www.icloud.com/photos/",
            "https://www.icloud.com.example.org/",
            "https://accounts.google.com/",
            "https://www.apple.com/",
        ] {
            assert_eq!(page(&APPLE, address), Way::Nowhere, "{address}");
        }
        // The form is a part of it, from elsewhere at Apple.
        let way = |host, asked| APPLE.way("https", host, false, asked);
        assert_eq!(way("idmsa.apple.com", false), Way::Here);
        assert_eq!(way("appleid.cdn-apple.com", false), Way::Here);
        assert_eq!(way("apple.com.example.org", false), Way::Nowhere);
        assert_eq!(
            APPLE.way("https", "support.apple.com", true, true),
            Way::Out
        );
    }

    #[test]
    fn a_cookie_counts_where_it_belongs() {
        let host = "accounts.google.com";
        assert!(belongs(host, host) && belongs(".google.com", host));
        for other in [
            "accounts.youtube.com",
            "gle.com",
            "com",
            "",
            "x.accounts.google.com",
        ] {
            assert!(!belongs(other, host), "{other}");
        }
    }

    #[test]
    fn a_sign_in_ends_with_its_cookies() {
        let cookies = |all: &[(&str, &str, &str)]| -> Vec<Cookie> {
            let cookie = |(name, value, domain): &(&str, &str, &str)| Cookie {
                name: (*name).into(),
                value: (*value).into(),
                domain: (*domain).into(),
            };
            all.iter().map(cookie).collect()
        };
        let google = "accounts.google.com";
        let mut all = vec![("other", "1", ".google.com"), ("oauth_token", "", google)];
        assert_eq!(GOOGLE.find(google, &cookies(&all)), None);
        all.push(("oauth_token", "x", "example.org"));
        assert_eq!(GOOGLE.find(google, &cookies(&all)), None);
        all.push(("oauth_token", "y", google));
        assert_eq!(GOOGLE.find(google, &cookies(&all)).unwrap(), "y");

        let apple = "www.icloud.com";
        let mut all = vec![
            ("b", "2", ".icloud.com"),
            ("a", "1", "setup.icloud.com"),
            ("c", "3", "www.icloud.com"),
            ("theirs", "4", "idmsa.apple.com"),
        ];
        assert_eq!(APPLE.find(apple, &cookies(&all)), None);
        all.push(("X-APPLE-WEBAUTH-TOKEN", "\"v=1:t=x\"", ".icloud.com"));
        assert_eq!(
            APPLE.find(apple, &cookies(&all)).unwrap(),
            "X-APPLE-WEBAUTH-TOKEN=\"v=1:t=x\"; a=1; b=2; c=3"
        );
    }

    #[test]
    fn the_address_tells_what_goes_wrong() {
        let trouble = GOOGLE.trouble;
        assert_eq!(trouble("/v3/signin/rejected"), Some(REFUSED));
        assert_eq!(
            trouble("/v3/signin/challenge/pk/presend"),
            Some(NO_PASSKEYS)
        );
        assert_eq!(trouble("/v3/signin/challenge/pwd"), None);
        assert_eq!(trouble("/v3/signin/identifier"), None);
    }
}
