//! The window of a company's page, in the process that's only there for it. GTK and WebKitGTK
//! are found while it runs: https://webkitgtk.org/reference/webkit2gtk/stable

use super::{BY_HAND, CANCELLED, SIGNED_IN};
#[cfg(feature = "shot")]
use super::{LOADED, LOADING, PICTURE, PRESS};
use crate::webpage::{BOTTOM, Cookie, Place, Site, TOP, WIDTH, Way};
use libloading::Library;
use std::{
    cell::Cell,
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong, c_void},
    io::{BufRead as _, Write as _, stdin, stdout},
    ptr::{null, null_mut},
    thread,
};

/// Any of their objects.
type Object = *mut c_void;
type Callback = *const c_void;
/// A yes or no.
type Flag = c_int;

/// The one for the browser, and the one that closes the window.
pub const BUTTONS: [&str; 2] = ["Use My Browser…", "Cancel"];

/// How often to look whether the user is signed in, in milliseconds.
const OFTEN: c_uint = 400;
const ESCAPE: c_uint = 0xff1b;

/// Like the rest of Pica. In a window of its own, GTK also draws the title.
const LOOKS: &str = "
    window, headerbar { background: #242424; }
    label { color: #cccccc; font-size: 12px; }
    #address { color: #ffffff; font-weight: bold; }
    button { background: #333333; color: #ffffff; border: none; box-shadow: none;
             text-shadow: none; font-size: 13px; }
    button:active { background: #444444; }
    button:focus { box-shadow: inset 0 0 0 1px #0084ff; }
";

macro_rules! calls {
    ($($(#[$when:meta])? fn $name:ident($($part:ty),*) $(-> $result:ty)?;)*) => {
        /// What's needed of both, by the names they have there.
        struct Calls {
            $($(#[$when])? $name: unsafe extern "C" fn($($part),*) $(-> $result)?,)*
            /// Only where GTK knows X11.
            over_x11: Option<unsafe extern "C" fn(Object, c_ulong) -> Object>,
        }

        impl Calls {
            /// None if something is missing, as in a version that's too old.
            ///
            /// # Safety
            ///
            /// It has to be WebKitGTK, whose functions these are. What it needs itself, such
            /// as GTK, is found through it.
            unsafe fn find(library: &Library) -> Option<Self> {
                // SAFETY: they're as declared there.
                unsafe {
                    Some(Self {
                        $($(#[$when])? $name: {
                            let name = concat!(stringify!($name), "\0");
                            *library.get(name.as_bytes()).ok()?
                        },)*
                        over_x11: library
                            .get(b"gdk_x11_window_foreign_new_for_display\0")
                            .ok()
                            .map(|found| *found),
                    })
                }
            }
        }
    };
}

calls! {
    #[cfg(feature = "shot")] fn cairo_create(Object) -> Object;
    #[cfg(feature = "shot")] fn cairo_destroy(Object);
    #[cfg(feature = "shot")] fn cairo_image_surface_create(c_int, c_int, c_int) -> Object;
    #[cfg(feature = "shot")] fn cairo_image_surface_get_data(Object) -> *const u8;
    #[cfg(feature = "shot")] fn cairo_image_surface_get_stride(Object) -> c_int;
    #[cfg(feature = "shot")] fn cairo_surface_destroy(Object);
    #[cfg(feature = "shot")] fn cairo_surface_flush(Object);
    fn g_error_free(*mut Trouble);
    #[cfg(feature = "shot")] fn g_idle_add(Callback, *mut c_void) -> c_uint;
    fn g_list_free(*mut List);
    fn g_set_prgname(*const c_char);
    fn g_signal_connect_data(Object, *const c_char, Callback, *mut c_void, Callback, c_uint) -> c_ulong;
    fn g_timeout_add(c_uint, Callback, *mut c_void) -> c_uint;
    fn gdk_display_get_default() -> Object;
    fn gdk_event_get_keyval(Object, *mut c_uint) -> Flag;
    fn gdk_screen_get_default() -> Object;
    fn gdk_window_set_transient_for(Object, Object);
    fn gtk_box_new(c_int, c_int) -> Object;
    fn gtk_box_pack_end(Object, Object, Flag, Flag, c_uint);
    fn gtk_box_pack_start(Object, Object, Flag, Flag, c_uint);
    fn gtk_button_new_with_label(*const c_char) -> Object;
    fn gtk_container_add(Object, Object);
    fn gtk_css_provider_load_from_data(Object, *const c_char, isize, *mut *mut Trouble) -> Flag;
    fn gtk_css_provider_new() -> Object;
    fn gtk_init_check(*mut c_int, *mut c_void) -> Flag;
    fn gtk_label_new(*const c_char) -> Object;
    fn gtk_label_set_line_wrap(Object, Flag);
    fn gtk_label_set_text(Object, *const c_char);
    fn gtk_label_set_xalign(Object, f32);
    fn gtk_label_set_yalign(Object, f32);
    fn gtk_main();
    fn gtk_show_uri_on_window(Object, *const c_char, c_uint, *mut *mut Trouble) -> Flag;
    fn gtk_style_context_add_provider_for_screen(Object, Object, c_uint);
    #[cfg(feature = "shot")] fn gtk_widget_draw(Object, Object);
    #[cfg(feature = "shot")] fn gtk_widget_get_allocated_height(Object) -> c_int;
    #[cfg(feature = "shot")] fn gtk_widget_get_allocated_width(Object) -> c_int;
    fn gtk_widget_get_window(Object) -> Object;
    fn gtk_widget_grab_focus(Object);
    fn gtk_widget_realize(Object);
    fn gtk_widget_set_margin_bottom(Object, c_int);
    fn gtk_widget_set_margin_end(Object, c_int);
    fn gtk_widget_set_margin_start(Object, c_int);
    fn gtk_widget_set_margin_top(Object, c_int);
    fn gtk_widget_set_name(Object, *const c_char);
    fn gtk_widget_set_size_request(Object, c_int, c_int);
    fn gtk_widget_show_all(Object);
    fn gtk_window_new(c_int) -> Object;
    fn gtk_window_set_default_size(Object, c_int, c_int);
    fn gtk_window_set_focus_on_map(Object, Flag);
    fn gtk_window_set_position(Object, c_int);
    fn gtk_window_set_title(Object, *const c_char);
    fn soup_cookie_free(Object);
    fn soup_cookie_get_domain(Object) -> *const c_char;
    fn soup_cookie_get_name(Object) -> *const c_char;
    fn soup_cookie_get_value(Object) -> *const c_char;
    fn webkit_cookie_manager_get_all_cookies(Object, Object, Callback, *mut c_void);
    fn webkit_cookie_manager_get_all_cookies_finish(Object, Object, *mut *mut Trouble) -> *mut List;
    fn webkit_cookie_manager_set_accept_policy(Object, c_int);
    fn webkit_download_cancel(Object);
    fn webkit_navigation_action_get_navigation_type(Object) -> c_int;
    fn webkit_navigation_action_get_request(Object) -> Object;
    fn webkit_navigation_policy_decision_get_navigation_action(Object) -> Object;
    fn webkit_permission_request_deny(Object);
    fn webkit_policy_decision_ignore(Object);
    fn webkit_policy_decision_use(Object);
    fn webkit_settings_set_hardware_acceleration_policy(Object, c_int);
    fn webkit_uri_request_get_uri(Object) -> *const c_char;
    fn webkit_web_context_get_cookie_manager(Object) -> Object;
    fn webkit_web_context_new_ephemeral() -> Object;
    fn webkit_web_view_get_settings(Object) -> Object;
    fn webkit_web_view_get_uri(Object) -> *const c_char;
    fn webkit_web_view_load_uri(Object, *const c_char);
    fn webkit_web_view_new_with_context(Object) -> Object;
    fn webkit_web_view_stop_loading(Object);
}

#[repr(C)]
struct List {
    data: *mut c_void,
    next: *mut List,
    before: *mut List,
}

#[repr(C)]
struct Trouble {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

/// A page stopped because of what [`Keeper::decides`] said, or on its way to somewhere else.
const STOPPED: [c_int; 2] = [102, 302];

struct Keeper {
    calls: Calls,
    site: &'static Site,
    /// It's told once.
    is_over: Cell<bool>,
    window: Object,
    web: Object,
    cookies: Object,
    address: Object,
    about: Object,
}

thread_local! {
    static KEEPER: Cell<Option<&'static Keeper>> = const { Cell::new(None) };
}

/// For what GTK calls. All of it happens on the one thread that made the window.
fn with<T>(what: impl FnOnce(&Keeper) -> T) -> Option<T> {
    KEEPER.get().map(what)
}

/// A line for Pica.
fn tell(line: &str) {
    let mut out = stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn words(text: &str) -> CString {
    CString::new(text.replace('\0', " ")).unwrap_or_default()
}

/// # Safety
///
/// It has to be null, or a text that ends in a zero.
unsafe fn read(text: *const c_char) -> String {
    match text.is_null() {
        true => String::new(),
        // SAFETY: as above.
        false => unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned(),
    }
}

impl Keeper {
    fn finish(&self, outcome: &str) {
        if !self.is_over.replace(true) {
            // Pica closes this, as soon as it has read that.
            tell(outcome);
        }
    }

    fn say(&self, text: &str) {
        // SAFETY: the label is there as long as the window is, which goes for all below.
        unsafe { (self.calls.gtk_label_set_text)(self.about, words(text).as_ptr()) };
    }

    fn open_in_browser(&self, address: &str) {
        // While the app works by itself, nothing else opens.
        if !cfg!(feature = "shot") {
            let (calls, mut trouble) = (&self.calls, null_mut());
            // SAFETY: the address ends in a zero, and an error is freed once.
            unsafe {
                let address = words(address);
                let (window, address) = (self.window, address.as_ptr());
                (calls.gtk_show_uri_on_window)(window, address, 0, &mut trouble);
                if !trouble.is_null() {
                    (calls.g_error_free)(trouble);
                }
            }
        }
    }

    /// Whether the view goes there. `new` if it would be in a window of its own. WebKitGTK
    /// doesn't tell whether it's about all of the page or a part of it, so what may only be
    /// a part is looked at once more as it comes, see [`arrives`](Self::arrives).
    fn decides(&self, address: &str, new: bool, asked: bool) -> bool {
        let Some(place) = Place::of(address) else {
            return false;
        };
        let way = |whole| self.site.way(&place.scheme, &place.host, whole, asked);
        match way(true) {
            Way::Here if !new => return true,
            Way::Here | Way::Out if asked => self.open_in_browser(address),
            _ if !new && way(false) == Way::Here => return true,
            _ if !new => self.say(&self.site.elsewhere()),
            _ => {}
        }
        false
    }

    /// All of the page comes from somewhere else, or is there.
    fn arrives(&self, is_there: bool) {
        // SAFETY: the address is there until the next one is.
        let address = unsafe { read((self.calls.webkit_web_view_get_uri)(self.web)) };
        let Some(place) = Place::of(&address).filter(|place| place.scheme != "about") else {
            return;
        };
        let way = self.site.way(&place.scheme, &place.host, true, false);
        if way != Way::Here {
            self.say(&self.site.elsewhere());
            // SAFETY: as above.
            unsafe { (self.calls.webkit_web_view_stop_loading)(self.web) };
        } else if is_there {
            self.say(&self.site.words(&place.path));
            let host = words(&place.host);
            // SAFETY: as above.
            unsafe { (self.calls.gtk_label_set_text)(self.address, host.as_ptr()) };
        }
    }

    /// Ends this if the cookies are there.
    ///
    /// # Safety
    ///
    /// Each in the list has to be a cookie.
    unsafe fn look_at(&self, all: *mut List) {
        let (calls, mut cookies, mut at) = (&self.calls, Vec::new(), all);
        // SAFETY: both texts are there until the cookie is freed, which happens once.
        let address = unsafe {
            while let Some(one) = at.as_ref() {
                cookies.push(Cookie {
                    name: read((calls.soup_cookie_get_name)(one.data)),
                    value: read((calls.soup_cookie_get_value)(one.data)),
                    domain: read((calls.soup_cookie_get_domain)(one.data)),
                });
                (calls.soup_cookie_free)(one.data);
                at = one.next;
            }
            (calls.g_list_free)(all);
            read((calls.webkit_web_view_get_uri)(self.web))
        };
        let host = Place::of(&address).map(|place| place.host);
        if let Some(found) = self.site.find(&host.unwrap_or_default(), &cookies) {
            self.finish(&format!("{SIGNED_IN}{found}"));
        }
    }
}

extern "C" fn on_policy(_: Object, decision: Object, kind: c_int, _: *mut c_void) -> Flag {
    const NEW_WINDOW: c_int = 1;
    const ANSWER: c_int = 2;
    const LINK: c_int = 0;
    if kind == ANSWER {
        // What it can't show becomes a download, which ends right away.
        return 0;
    }
    with(|keeper| {
        let calls = &keeper.calls;
        // SAFETY: it's about a page on its way, and the address is there for as long as this
        // takes.
        unsafe {
            let action = (calls.webkit_navigation_policy_decision_get_navigation_action)(decision);
            let request = (calls.webkit_navigation_action_get_request)(action);
            let address = read((calls.webkit_uri_request_get_uri)(request));
            let new = kind == NEW_WINDOW;
            let asked = new || (calls.webkit_navigation_action_get_navigation_type)(action) == LINK;
            match keeper.decides(&address, new, asked) {
                true => (calls.webkit_policy_decision_use)(decision),
                false => (calls.webkit_policy_decision_ignore)(decision),
            }
        }
    });
    1
}

extern "C" fn on_load(_: Object, event: c_int, _: *mut c_void) {
    const COMMITTED: c_int = 2;
    const FINISHED: c_int = 3;
    with(|keeper| {
        if event != FINISHED {
            keeper.arrives(event == COMMITTED);
        }
        #[cfg(feature = "shot")]
        if !keeper.is_over.get() {
            tell(if event == FINISHED { LOADED } else { LOADING });
        }
    });
}

extern "C" fn on_failure(
    _: Object,
    _: c_int,
    _: *const c_char,
    trouble: *const Trouble,
    _: *mut c_void,
) -> Flag {
    with(|keeper| {
        // SAFETY: it's there for as long as this takes.
        let Some(trouble) = (unsafe { trouble.as_ref() }) else {
            return;
        };
        if !STOPPED.contains(&trouble.code) {
            // SAFETY: the same.
            let why = unsafe { read(trouble.message) };
            let company = keeper.site.company;
            keeper.say(&format!("Can't open {company}'s page. {why}"));
        }
    });
    1
}

/// WebKit's own process is gone.
extern "C" fn on_crash(_: Object, _: c_int, _: *mut c_void) {
    with(|keeper| keeper.finish(BY_HAND));
}

/// The camera, where somebody is, and so on.
extern "C" fn on_wish(_: Object, request: Object, _: *mut c_void) -> Flag {
    // SAFETY: it's the request of a page.
    with(|keeper| unsafe { (keeper.calls.webkit_permission_request_deny)(request) });
    1
}

extern "C" fn on_download(_: Object, download: Object, _: *mut c_void) {
    // SAFETY: it has just begun.
    with(|keeper| unsafe { (keeper.calls.webkit_download_cancel)(download) });
}

extern "C" fn on_browser(_: Object, _: *mut c_void) {
    with(|keeper| keeper.finish(BY_HAND));
}

extern "C" fn on_cancel(_: Object, _: *mut c_void) {
    with(|keeper| keeper.finish(CANCELLED));
}

extern "C" fn on_close(_: Object, _: Object, _: *mut c_void) -> Flag {
    with(|keeper| keeper.finish(CANCELLED));
    1
}

extern "C" fn on_key(_: Object, event: Object, _: *mut c_void) -> Flag {
    let is_escape = with(|keeper| {
        let mut key = 0;
        // SAFETY: it's what somebody has just typed.
        unsafe { (keeper.calls.gdk_event_get_keyval)(event, &mut key) };
        if key == ESCAPE {
            keeper.finish(CANCELLED);
        }
        key == ESCAPE
    });
    is_escape.unwrap_or(false).into()
}

/// The view doesn't always say when a cookie comes, and the page goes on loading after that,
/// so it has to be asked now and then.
extern "C" fn on_time(_: *mut c_void) -> Flag {
    with(|keeper| {
        let (ask, cookies) = (
            keeper.calls.webkit_cookie_manager_get_all_cookies,
            keeper.cookies,
        );
        // SAFETY: the answer comes on this thread, too.
        unsafe { ask(cookies, null_mut(), on_cookies as Callback, null_mut()) };
    });
    1
}

extern "C" fn on_cookies(cookies: Object, result: Object, _: *mut c_void) {
    with(|keeper| {
        let (calls, mut trouble) = (&keeper.calls, null_mut());
        // SAFETY: this is how the answer is read, and the list is ours then.
        unsafe {
            let finish = calls.webkit_cookie_manager_get_all_cookies_finish;
            let all = finish(cookies, result, &mut trouble);
            if !trouble.is_null() {
                (calls.g_error_free)(trouble);
            }
            keeper.look_at(all);
        }
    });
}

/// Shows the page until Pica closes it. None if that doesn't work here. `room` is how high
/// it can be.
pub fn show(site: &'static Site, address: &str, room: f64, over: Option<u32>) -> Option<()> {
    // SAFETY: that's what these files are, and they stay for as long as the process does.
    let calls = unsafe {
        let names = ["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"];
        let library = names.iter().find_map(|name| Library::new(name).ok())?;
        let calls = Calls::find(&library)?;
        std::mem::forget(library);
        calls
    };
    // SAFETY: all of it happens on this thread. Texts end in a zero, and GTK copies them.
    // What's made belongs to the window, which is never closed.
    unsafe {
        // Its windows are some of Pica's.
        (calls.g_set_prgname)(c"io.github.zz85.pica".as_ptr());
        if (calls.gtk_init_check)(null_mut(), null_mut()) == 0 {
            return None;
        }
        let looks = (calls.gtk_css_provider_new)();
        let (text, length) = (LOOKS.as_ptr().cast(), LOOKS.len() as isize);
        let mut trouble = null_mut();
        (calls.gtk_css_provider_load_from_data)(looks, text, length, &mut trouble);
        if !trouble.is_null() {
            eprintln!("GTK doesn't know how: {}", read((*trouble).message));
            (calls.g_error_free)(trouble);
        }
        // Before the user's own.
        const FIRST: c_uint = 800;
        let screen = (calls.gdk_screen_get_default)();
        (calls.gtk_style_context_add_provider_for_screen)(screen, looks, FIRST);

        const CENTER: c_int = 1;
        let window = (calls.gtk_window_new)(0);
        let title = words(&format!("Sign in to {}", site.company));
        (calls.gtk_window_set_title)(window, title.as_ptr());
        (calls.gtk_window_set_default_size)(window, WIDTH as c_int, room as c_int);
        (calls.gtk_window_set_position)(window, CENTER);
        (calls.gtk_window_set_focus_on_map)(window, (!cfg!(feature = "shot")).into());

        // Only in memory, and not shared with anything.
        let context = (calls.webkit_web_context_new_ephemeral)();
        let cookies = (calls.webkit_web_context_get_cookie_manager)(context);
        // Apple's form is from elsewhere at Apple, and has some, too.
        const ALL: c_int = 0;
        (calls.webkit_cookie_manager_set_accept_policy)(cookies, ALL);
        let web = (calls.webkit_web_view_new_with_context)(context);
        // Some drivers leave it white, and a form is drawn in no time without them.
        const NEVER: c_int = 2;
        let settings = (calls.webkit_web_view_get_settings)(web);
        (calls.webkit_settings_set_hardware_acceleration_policy)(settings, NEVER);

        let label = |text: &str| (calls.gtk_label_new)(words(text).as_ptr());
        let around = |part, [top, sides, bottom]: [c_int; 3]| {
            (calls.gtk_widget_set_margin_top)(part, top);
            (calls.gtk_widget_set_margin_start)(part, sides);
            (calls.gtk_widget_set_margin_end)(part, sides);
            (calls.gtk_widget_set_margin_bottom)(part, bottom);
        };
        let host = label(&format!("Opening {}'s page…", site.company));
        (calls.gtk_widget_set_name)(host, c"address".as_ptr());
        (calls.gtk_widget_set_size_request)(host, -1, TOP as c_int);
        let about = label(&site.words(""));
        (calls.gtk_label_set_line_wrap)(about, 1);
        (calls.gtk_label_set_xalign)(about, 0.0);
        (calls.gtk_label_set_yalign)(about, 0.0);
        around(about, [8, 16, 0]);
        const BUTTON: c_int = 30;
        let about_height = BOTTOM as c_int - BUTTON - 8 - 6 - 8;
        (calls.gtk_widget_set_size_request)(about, WIDTH as c_int - 32, about_height);
        let [browser, cancel] =
            BUTTONS.map(|title| (calls.gtk_button_new_with_label)(words(title).as_ptr()));
        let row = (calls.gtk_box_new)(0, 0);
        around(row, [6, 10, 8]);
        (calls.gtk_widget_set_size_request)(row, -1, BUTTON);
        (calls.gtk_box_pack_start)(row, browser, 0, 0, 0);
        (calls.gtk_box_pack_end)(row, cancel, 0, 0, 0);
        let all = (calls.gtk_box_new)(1, 0);
        for (part, grows) in [(host, 0), (web, 1), (about, 0), (row, 0)] {
            (calls.gtk_box_pack_start)(all, part, grows, grows, 0);
        }
        (calls.gtk_container_add)(window, all);

        let on = |who: Object, what: &CStr, then: Callback| {
            (calls.g_signal_connect_data)(who, what.as_ptr(), then, null_mut(), null(), 0);
        };
        on(web, c"decide-policy", on_policy as Callback);
        on(web, c"load-changed", on_load as Callback);
        on(web, c"load-failed", on_failure as Callback);
        on(web, c"web-process-terminated", on_crash as Callback);
        on(web, c"permission-request", on_wish as Callback);
        on(context, c"download-started", on_download as Callback);
        on(browser, c"clicked", on_browser as Callback);
        on(cancel, c"clicked", on_cancel as Callback);
        on(window, c"delete-event", on_close as Callback);
        on(window, c"key-press-event", on_key as Callback);

        (calls.gtk_widget_realize)(window);
        let display = (calls.gdk_display_get_default)();
        if let (Some(over), Some(find)) = (over, calls.over_x11) {
            let over = find(display, over.into());
            if !over.is_null() {
                let own = (calls.gtk_widget_get_window)(window);
                (calls.gdk_window_set_transient_for)(own, over);
            }
        }
        (calls.gtk_widget_show_all)(window);
        (calls.gtk_widget_grab_focus)(web);
        let keeper = Keeper {
            calls,
            site,
            is_over: Cell::new(false),
            window,
            web,
            cookies,
            address: host,
            about,
        };
        KEEPER.set(Some(Box::leak(Box::new(keeper))));
    }
    with(|keeper| {
        let (calls, address) = (&keeper.calls, words(address));
        // From here on, nobody waits for this thread but GTK.
        hear(
            #[cfg(feature = "shot")]
            calls.g_idle_add,
        );
        // SAFETY: as above.
        unsafe {
            (calls.webkit_web_view_load_uri)(keeper.web, address.as_ptr());
            (calls.g_timeout_add)(OFTEN, on_time as Callback, null_mut());
            (calls.gtk_main)();
        }
    })
}

/// Closes the page as soon as Pica doesn't want it any more, or is gone.
fn hear(#[cfg(feature = "shot")] later: unsafe extern "C" fn(Callback, *mut c_void) -> c_uint) {
    thread::spawn(move || {
        for line in stdin().lock().lines().map_while(Result::ok) {
            #[cfg(feature = "shot")]
            // SAFETY: GTK takes that from any thread, and calls back once on its own. The
            // line is ours again there.
            unsafe {
                let line = Box::into_raw(Box::new(line));
                later(look::on_ask as Callback, line.cast());
            }
            #[cfg(not(feature = "shot"))]
            drop(line);
        }
        // Nothing of it is on the disk, so there's nothing to clear up.
        std::process::exit(0);
    });
}

/// For the app that works by itself.
#[cfg(feature = "shot")]
mod look {
    use super::*;

    /// Does what one line asks for.
    pub extern "C" fn on_ask(line: *mut c_void) -> Flag {
        // SAFETY: it's the one from above, which comes here once.
        let line = unsafe { Box::from_raw(line.cast::<String>()) };
        with(|keeper| match line.strip_prefix(PRESS) {
            Some(title) if BUTTONS[0].starts_with(title) => keeper.finish(BY_HAND),
            Some(_) => keeper.finish(CANCELLED),
            None if *line == PICTURE => picture(keeper),
            None => {}
        });
        0
    }

    /// Sends what's in the window, without its frame.
    fn picture(keeper: &Keeper) {
        const WITH_ALPHA: c_int = 0;
        let (calls, window) = (&keeper.calls, keeper.window);
        // SAFETY: the picture has so many lines, each as long as it says, until it's freed.
        let (width, height, mut pixels) = unsafe {
            let width = (calls.gtk_widget_get_allocated_width)(window);
            let height = (calls.gtk_widget_get_allocated_height)(window);
            let picture = (calls.cairo_image_surface_create)(WITH_ALPHA, width, height);
            let pen = (calls.cairo_create)(picture);
            (calls.gtk_widget_draw)(window, pen);
            (calls.cairo_destroy)(pen);
            (calls.cairo_surface_flush)(picture);
            let line = (calls.cairo_image_surface_get_stride)(picture) as usize;
            let start = (calls.cairo_image_surface_get_data)(picture);
            let mut pixels = Vec::new();
            if !start.is_null() {
                let all = std::slice::from_raw_parts(start, line * height as usize);
                for line in all.chunks_exact(line) {
                    pixels.extend_from_slice(&line[..width as usize * 4]);
                }
            }
            (calls.cairo_surface_destroy)(picture);
            (width, height, pixels)
        };
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        tell(&format!("{PICTURE} {width} {height}"));
        let mut out = stdout().lock();
        let _ = out.write_all(&pixels).and_then(|()| out.flush());
    }
}
