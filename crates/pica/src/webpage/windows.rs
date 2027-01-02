//! Edge's view, in a window of its own over Pica's, which waits for it. Windows 11 comes with
//! it, and 10 gets it with its updates. Where it's missing, or too old to forget what it was
//! told, the user's own browser is the way.

use super::{BOTTOM, Cookie, HEIGHT, Outcome, Place, Site, TOP, WIDTH, Way};
use futures::channel::mpsc::UnboundedSender;
use gpui::Window;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::{Rc, Weak},
    time::Duration,
};
use tempfile::TempDir;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, BrowserProcessExitedEventHandler,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DownloadStartingEventHandler, GetCookiesCompletedHandler, Microsoft::Web::WebView2::Win32::*,
    MoveFocusRequestedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, SourceChangedEventHandler,
    take_pwstr,
};
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{COLORREF, E_NOTIMPL, E_POINTER, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
            Gdi::{
                CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreatePen, CreateSolidBrush,
                DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_SINGLELINE, DT_VCENTER, DeleteObject,
                DrawTextW, FillRect, HBRUSH, HDC, HFONT, InvalidateRect, OUT_DEFAULT_PRECIS,
                PS_SOLID, RoundRect, SelectObject, SetBkColor, SetBkMode, SetTextColor,
                TRANSPARENT,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
            Input::KeyboardAndMouse::{
                EnableWindow, GetKeyState, SetFocus, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_TAB,
            },
            Shell::ShellExecuteW,
            WindowsAndMessaging::{
                BS_OWNERDRAW, CallWindowProcW, CreateWindowExW, DLGC_WANTALLKEYS, DefWindowProcW,
                DestroyWindow, GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetDlgCtrlID, GetParent,
                GetWindowLongPtrW, GetWindowRect, GetWindowTextW, HMENU, IDC_ARROW, LoadCursorW,
                RegisterClassW, SW_SHOW, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE,
                SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
                SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE,
                WM_COMMAND, WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND,
                WM_GETDLGCODE, WM_KEYDOWN, WM_MOVE, WM_SETFOCUS, WM_SETFONT, WNDCLASSW, WNDPROC,
                WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_POPUP, WS_SYSMENU, WS_TABSTOP,
                WS_VISIBLE,
            },
        },
    },
    core::{BOOL, Error, HSTRING, Interface as _, PCWSTR, PWSTR, Result, w},
};

const CLASS: PCWSTR = w!("PicaSignInPage");
/// The two buttons, as numbers that Windows sends along. Escape has always been the second.
const BY_HAND: usize = 100;
const CANCEL: usize = 2;
/// The user goes on to the next button with Tab, or to the one before.
const GO_ON: u32 = WM_APP + 1;

/// Like the rest of Pica, in the order that Windows has colors in.
const BACKGROUND: COLORREF = COLORREF(0x24_24_24);
const BUTTON: COLORREF = COLORREF(0x33_33_33);
const PRESSED: COLORREF = COLORREF(0x44_44_44);
const ACCENT: COLORREF = COLORREF(0xff_84_00);
const WHITE: COLORREF = COLORREF(0xff_ff_ff);
const QUIET: COLORREF = COLORREF(0xcc_cc_cc);

/// The window that a page is shown over.
pub type Over = HWND;

pub fn over(window: &Window) -> Option<Over> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
        _ => None,
    }
}

/// The view, once it's there.
struct View {
    controller: ICoreWebView2Controller,
    web: ICoreWebView2,
    cookies: ICoreWebView2CookieManager,
}

struct Keeper {
    site: &'static Site,
    tell: UnboundedSender<Outcome>,
    /// It's told once.
    is_over: Cell<bool>,
    is_loading: Cell<bool>,
    parts: Cell<Parts>,
    view: RefCell<Option<View>>,
    brush: HBRUSH,
}

/// The window and what's in it, apart from the view.
#[derive(Clone, Copy, Default)]
struct Parts {
    window: HWND,
    address: HWND,
    about: HWND,
    browser: HWND,
    cancel: HWND,
    fonts: [HFONT; 2],
}

/// Reads a text that's handed over.
fn text(get: impl FnOnce(*mut PWSTR) -> Result<()>) -> Result<String> {
    let mut text = PWSTR::null();
    get(&mut text)?;
    Ok(take_pwstr(text))
}

/// Reads a yes or no.
fn flag(get: impl FnOnce(*mut BOOL) -> Result<()>) -> Result<bool> {
    let mut flag = BOOL(0);
    get(&mut flag)?;
    Ok(flag.as_bool())
}

impl Keeper {
    fn finish(&self, outcome: Outcome) {
        if !self.is_over.replace(true) {
            self.is_loading.set(false);
            let _ = self.tell.unbounded_send(outcome);
        }
    }

    /// Without the view, the user's browser has to do.
    fn need(&self, done: Result<()>) {
        if let Err(error) = done {
            eprintln!("Edge's web view can't show the page: {error}");
            self.finish(Outcome::ByHand);
        }
    }

    fn say(&self, words: &str) {
        set_text(self.parts.get().about, words);
    }

    /// Whether the view goes there. `new` if it would be in a window of its own.
    fn follow(&self, address: &str, whole: bool, new: bool, asked: bool) -> bool {
        let Some(place) = Place::of(address) else {
            return false;
        };
        let way = self.site.way(&place.scheme, &place.host, whole, asked);
        match way {
            Way::Here if !new => return true,
            Way::Here | Way::Out if asked => open_in_browser(address),
            Way::Nowhere if whole && !new => self.say(&self.site.elsewhere()),
            _ => {}
        }
        false
    }

    /// Another address counts from now on, also within a page.
    fn arrived(&self) {
        let view = self.view.borrow();
        let Some(view) = &*view else { return };
        // SAFETY: on the thread of the window, as is all of this.
        let address = text(|to| unsafe { view.web.Source(to) });
        if let Some(place) = address.ok().and_then(|address| Place::of(&address)) {
            self.say(&self.site.words(&place.path));
            set_text(self.parts.get().address, &place.host);
        }
    }

    /// Makes the view, which is there a little later.
    fn prepare(
        self: &Rc<Self>,
        environment: Option<ICoreWebView2Environment>,
        folder: TempDir,
        address: String,
    ) -> Result<()> {
        let environment = environment.ok_or(Error::from_hresult(E_POINTER))?;
        // Those before this one would remember everything.
        let environment: ICoreWebView2Environment10 = environment.cast()?;
        let keeper = Rc::downgrade(self);
        // SAFETY: on the thread of the window, which is there.
        unsafe {
            let options = environment.CreateCoreWebView2ControllerOptions()?;
            options.SetIsInPrivateModeEnabled(true)?;
            clear_up(environment.cast()?, folder)?;
            let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |result, controller| {
                    match (keeper.upgrade(), controller) {
                        (Some(keeper), controller) => {
                            let controller = controller.ok_or(Error::from_hresult(E_POINTER));
                            let shown = result.and(controller);
                            keeper.need(shown.and_then(|view| keeper.show(view, &address)));
                        }
                        // The page was closed meanwhile.
                        (None, Some(controller)) => controller.Close()?,
                        (None, None) => {}
                    }
                    Ok(())
                },
            ));
            let window = self.parts.get().window;
            environment.CreateCoreWebView2ControllerWithOptions(window, &options, &created)
        }
    }

    fn show(self: &Rc<Self>, controller: ICoreWebView2Controller, address: &str) -> Result<()> {
        // SAFETY: on the thread of the window.
        unsafe {
            let web = controller.CoreWebView2()?;
            let profile = web.cast::<ICoreWebView2_13>()?.Profile()?;
            if !flag(|to| profile.IsInPrivateModeEnabled(to))? {
                return Err(Error::from_hresult(E_NOTIMPL));
            }
            let settings: ICoreWebView2Settings4 = web.Settings()?.cast()?;
            settings.SetIsPasswordAutosaveEnabled(false)?;
            settings.SetIsGeneralAutofillEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            self.listen(&controller, &web)?;
            let cookies = web.cast::<ICoreWebView2_2>()?.CookieManager()?;
            let start = HSTRING::from(address);
            *self.view.borrow_mut() = Some(View {
                controller: controller.clone(),
                web: web.clone(),
                cookies,
            });
            self.place();
            controller.SetIsVisible(true)?;
            web.Navigate(&start)?;
            if !cfg!(feature = "shot") {
                controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)?;
            }
            Ok(())
        }
    }

    /// Hears what the page wants. None of it keeps this alive.
    fn listen(
        self: &Rc<Self>,
        controller: &ICoreWebView2Controller,
        web: &ICoreWebView2,
    ) -> Result<()> {
        let mut token = 0;
        let start = |whole: bool| {
            let keeper = Rc::downgrade(self);
            NavigationStartingEventHandler::create(Box::new(move |_, event| {
                let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                    return Ok(());
                };
                // SAFETY: on the thread of the window, with an event that's there.
                unsafe {
                    let goes = text(|to| event.Uri(to))
                        .is_ok_and(|address| keeper.follow(&address, whole, false, false));
                    if whole && goes {
                        keeper.is_loading.set(true);
                    }
                    event.SetCancel(!goes)
                }
            }))
        };
        let keeper = Rc::downgrade(self);
        let arrived = SourceChangedEventHandler::create(Box::new(move |_, _| {
            if let Some(keeper) = keeper.upgrade() {
                keeper.arrived();
            }
            Ok(())
        }));
        let keeper = Rc::downgrade(self);
        let completed = NavigationCompletedEventHandler::create(Box::new(move |_, event| {
            let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                return Ok(());
            };
            keeper.is_loading.set(false);
            let mut status = COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN;
            // SAFETY: as above.
            let works = unsafe {
                event.WebErrorStatus(&mut status)?;
                flag(|to| event.IsSuccess(to))?
            };
            // Going somewhere else before a page is there counts as an error, too. And what
            // a server calls an error has a page, which says more.
            let is_offline = [
                COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT,
                COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED,
                COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED,
                COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE,
                COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT,
            ]
            .contains(&status);
            if !works && is_offline {
                let company = keeper.site.company;
                keeper.say(&format!(
                    "Can't open {company}'s page. Is this computer online?"
                ));
            }
            Ok(())
        }));
        let keeper = Rc::downgrade(self);
        let window = NewWindowRequestedEventHandler::create(Box::new(move |_, event| {
            let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                return Ok(());
            };
            // SAFETY: as above.
            unsafe {
                event.SetHandled(true)?;
                let asked = flag(|to| event.IsUserInitiated(to))?;
                keeper.follow(&text(|to| event.Uri(to))?, true, true, asked);
            }
            Ok(())
        }));
        let permission = PermissionRequestedEventHandler::create(Box::new(|_, event| {
            // SAFETY: as above. Neither the camera nor anything else is for signing in.
            event.map_or(Ok(()), |event| unsafe {
                event.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)
            })
        }));
        let download = DownloadStartingEventHandler::create(Box::new(|_, event| {
            // SAFETY: as above.
            event.map_or(Ok(()), |event| unsafe { event.SetCancel(true) })
        }));
        let keeper = Rc::downgrade(self);
        let failed = ProcessFailedEventHandler::create(Box::new(move |_, event| {
            let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                return Ok(());
            };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
            // SAFETY: as above.
            unsafe { event.ProcessFailedKind(&mut kind)? };
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                keeper.finish(Outcome::ByHand);
            }
            Ok(())
        }));
        let keeper = Rc::downgrade(self);
        let key = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, event| {
            let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                return Ok(());
            };
            let (mut kind, mut key) = (COREWEBVIEW2_KEY_EVENT_KIND(0), 0);
            // SAFETY: as above.
            unsafe {
                event.KeyEventKind(&mut kind)?;
                event.VirtualKey(&mut key)?;
                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && key == u32::from(VK_ESCAPE.0) {
                    event.SetHandled(true)?;
                    keeper.finish(Outcome::Cancelled);
                }
            }
            Ok(())
        }));
        let keeper = Rc::downgrade(self);
        let leave = MoveFocusRequestedEventHandler::create(Box::new(move |_, event| {
            let (Some(keeper), Some(event)) = (keeper.upgrade(), event) else {
                return Ok(());
            };
            let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT;
            let parts = keeper.parts.get();
            // SAFETY: as above.
            unsafe {
                event.Reason(&mut reason)?;
                let _ = SetFocus(Some(match reason {
                    COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS => parts.cancel,
                    _ => parts.browser,
                }));
                event.SetHandled(true)
            }
        }));
        // SAFETY: as above. They're gone with the view.
        unsafe {
            web.add_NavigationStarting(&start(true), &mut token)?;
            web.add_FrameNavigationStarting(&start(false), &mut token)?;
            web.add_SourceChanged(&arrived, &mut token)?;
            web.add_NavigationCompleted(&completed, &mut token)?;
            web.add_NewWindowRequested(&window, &mut token)?;
            web.add_PermissionRequested(&permission, &mut token)?;
            web.add_ProcessFailed(&failed, &mut token)?;
            web.cast::<ICoreWebView2_4>()?
                .add_DownloadStarting(&download, &mut token)?;
            controller.add_AcceleratorKeyPressed(&key, &mut token)?;
            controller.add_MoveFocusRequested(&leave, &mut token)
        }
    }

    /// Puts everything where it belongs, as large as this screen needs it.
    fn place(&self) {
        let mut parts = self.parts.get();
        let (size, scale) = measure(parts.window);
        let at = |points: f64| (points * scale).round() as i32;
        let [width, height] = size;
        let old = std::mem::replace(
            &mut parts.fonts,
            [font(12.0 * scale, 600), font(11.0 * scale, 400)],
        );
        self.parts.set(parts);
        // SAFETY: all of these windows are ours, and so are the fonts.
        unsafe {
            let (left, wide) = (at(16.0), width - at(32.0));
            for (part, font, left, top, width, height) in [
                (parts.address, 0, left, at(10.0), wide, at(18.0)),
                (parts.about, 1, left, height - at(92.0), wide, at(46.0)),
                (
                    parts.browser,
                    0,
                    at(10.0),
                    height - at(38.0),
                    at(150.0),
                    at(30.0),
                ),
                (
                    parts.cancel,
                    0,
                    width - at(100.0),
                    height - at(38.0),
                    at(90.0),
                    at(30.0),
                ),
            ] {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(part, None, left, top, width, height, flags);
                let font = WPARAM(parts.fonts[font].0 as usize);
                SendMessageW(part, WM_SETFONT, Some(font), Some(LPARAM(1)));
            }
            for font in old {
                let _ = DeleteObject(font.into());
            }
            if let Some(view) = &*self.view.borrow() {
                let _ = view.controller.SetBounds(RECT {
                    left: 0,
                    top: at(TOP),
                    right: width,
                    bottom: height - at(BOTTOM),
                });
            }
        }
    }

    /// What Windows tells the window. None if that's nothing special.
    fn hear(&self, message: u32, word: WPARAM, long: LPARAM) -> Option<LRESULT> {
        let parts = self.parts.get();
        // SAFETY: each message has in it what Windows says it has.
        unsafe {
            match message {
                WM_COMMAND if word.0 & 0xffff == BY_HAND => self.finish(Outcome::ByHand),
                WM_COMMAND if word.0 & 0xffff == CANCEL => self.finish(Outcome::Cancelled),
                // It closes with the page.
                WM_CLOSE => self.finish(Outcome::Cancelled),
                WM_SETFOCUS => self.focus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC),
                GO_ON => {
                    let (back, from) = (word.0 == 1, HWND(long.0 as *mut _));
                    match (from == parts.browser, back) {
                        (true, false) => _ = SetFocus(Some(parts.cancel)),
                        (false, true) => _ = SetFocus(Some(parts.browser)),
                        (true, true) => self.focus(COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS),
                        (false, false) => self.focus(COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT),
                    }
                }
                WM_MOVE => {
                    if let Some(view) = &*self.view.borrow() {
                        let _ = view.controller.NotifyParentWindowPositionChanged();
                    }
                }
                WM_DPICHANGED => {
                    let to = &*(long.0 as *const RECT);
                    let (width, height) = (to.right - to.left, to.bottom - to.top);
                    let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                    let window = parts.window;
                    let _ = SetWindowPos(window, None, to.left, to.top, width, height, flags);
                    self.place();
                }
                WM_CTLCOLORSTATIC => {
                    let (canvas, part) = (HDC(word.0 as *mut _), HWND(long.0 as *mut _));
                    SetTextColor(canvas, if part == parts.about { QUIET } else { WHITE });
                    SetBkColor(canvas, BACKGROUND);
                    return Some(LRESULT(self.brush.0 as isize));
                }
                WM_ERASEBKGND => {
                    let mut area = RECT::default();
                    GetClientRect(parts.window, &mut area).ok()?;
                    FillRect(HDC(word.0 as *mut _), &area, self.brush);
                    return Some(LRESULT(1));
                }
                WM_DRAWITEM => draw(&*(long.0 as *const DRAWITEMSTRUCT), parts.fonts[0]),
                _ => return None,
            }
        }
        Some(LRESULT(0))
    }

    fn focus(&self, reason: COREWEBVIEW2_MOVE_FOCUS_REASON) {
        if let Some(view) = &*self.view.borrow() {
            // SAFETY: on the thread of the window.
            let _ = unsafe { view.controller.MoveFocus(reason) };
        }
    }
}

/// Deletes the view's folder as soon as its processes don't need it any more. There are no
/// cookies in it, but other things that are of no use later.
fn clear_up(environment: ICoreWebView2Environment5, folder: TempDir) -> Result<()> {
    let mut token = 0;
    // So that there's somebody left to tell.
    let mut left = Some((environment.clone(), folder));
    let exited = BrowserProcessExitedEventHandler::create(Box::new(move |_, _| {
        drop(left.take());
        Ok(())
    }));
    // SAFETY: on the thread of the window.
    unsafe { environment.add_BrowserProcessExited(&exited, &mut token) }
}

/// An empty folder for the view. Those that Pica couldn't clear up are deleted after a day.
fn folder() -> Option<TempDir> {
    let all: PathBuf = std::env::temp_dir().join("Pica sign-in");
    std::fs::create_dir_all(&all).ok()?;
    for old in std::fs::read_dir(&all).into_iter().flatten().flatten() {
        let age = old.metadata().and_then(|about| about.modified());
        let age = age.ok().and_then(|changed| changed.elapsed().ok());
        if age.is_some_and(|age| age > Duration::from_secs(86_400)) {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
    tempfile::tempdir_in(all).ok()
}

/// While the app works by itself, nothing opens on the user's screen.
fn open_in_browser(address: &str) {
    if !cfg!(feature = "shot") && address.starts_with("https://") {
        let none = PCWSTR::null();
        // SAFETY: all texts end in a zero.
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                &HSTRING::from(address),
                none,
                none,
                SW_SHOWNORMAL,
            )
        };
    }
}

fn set_text(part: HWND, words: &str) {
    // SAFETY: the text ends in a zero, and it's fine if the window is gone.
    let _ = unsafe { SetWindowTextW(part, &HSTRING::from(words)) };
}

fn font(size: f64, weight: i32) -> HFONT {
    // SAFETY: the name ends in a zero.
    unsafe {
        CreateFontW(
            -size.round() as i32,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            DEFAULT_PITCH.0.into(),
            w!("Segoe UI"),
        )
    }
}

/// How large it is inside, and how many pixels a point has there.
fn measure(window: HWND) -> ([i32; 2], f64) {
    let mut area = RECT::default();
    // SAFETY: both only look at it.
    let dpi = unsafe {
        let _ = GetClientRect(window, &mut area);
        GetDpiForWindow(window)
    };
    ([area.right, area.bottom], f64::from(dpi.max(96)) / 96.0)
}

/// A button.
fn draw(item: &DRAWITEMSTRUCT, font: HFONT) {
    let (canvas, mut area) = (item.hDC, item.rcItem);
    let is = |state| item.itemState.0 & state != 0;
    let inside = if is(ODS_SELECTED.0) { PRESSED } else { BUTTON };
    let around = if is(ODS_FOCUS.0) { ACCENT } else { inside };
    let mut words = [0; 64];
    // SAFETY: what's made here is deleted here, after the canvas has its own things back.
    unsafe {
        let behind = CreateSolidBrush(BACKGROUND);
        FillRect(canvas, &area, behind);
        let (brush, pen) = (CreateSolidBrush(inside), CreatePen(PS_SOLID, 1, around));
        let was = [
            SelectObject(canvas, brush.into()),
            SelectObject(canvas, pen.into()),
            SelectObject(canvas, font.into()),
        ];
        let round = (area.bottom - area.top) / 3;
        let _ = RoundRect(
            canvas,
            area.left,
            area.top,
            area.right,
            area.bottom,
            round,
            round,
        );
        SetBkMode(canvas, TRANSPARENT);
        SetTextColor(canvas, WHITE);
        let count = GetWindowTextW(item.hwndItem, &mut words) as usize;
        let how = DT_CENTER | DT_VCENTER | DT_SINGLELINE;
        DrawTextW(canvas, &mut words[..count], &mut area, how);
        for thing in was {
            SelectObject(canvas, thing);
        }
        for thing in [behind.into(), brush.into(), pen.into()] {
            let _ = DeleteObject(thing);
        }
    }
}

/// What Windows calls for the window.
extern "system" fn hear(window: HWND, message: u32, word: WPARAM, long: LPARAM) -> LRESULT {
    // SAFETY: the page keeps the keeper until after it has taken it from here.
    unsafe {
        let keeper = GetWindowLongPtrW(window, GWLP_USERDATA) as *const Keeper;
        let heard = keeper
            .as_ref()
            .and_then(|keeper| keeper.hear(message, word, long));
        heard.unwrap_or_else(|| DefWindowProcW(window, message, word, long))
    }
}

/// What it calls for a button, which otherwise only knows the space bar.
extern "system" fn press(button: HWND, message: u32, word: WPARAM, long: LPARAM) -> LRESULT {
    let is = |key: u16| message == WM_KEYDOWN && word.0 == usize::from(key);
    // SAFETY: the button has what was called before in it, and is in a window.
    unsafe {
        if let Ok(window) = GetParent(button) {
            let number = GetDlgCtrlID(button);
            let press = |number| SendMessageW(window, WM_COMMAND, Some(WPARAM(number)), None);
            if message == WM_GETDLGCODE {
                return LRESULT(DLGC_WANTALLKEYS as isize);
            } else if is(VK_ESCAPE.0) {
                return press(CANCEL);
            } else if is(VK_RETURN.0) {
                return press(number as usize);
            } else if is(VK_TAB.0) {
                let back = usize::from(GetKeyState(VK_SHIFT.0.into()) < 0);
                let from = LPARAM(button.0 as isize);
                return SendMessageW(window, GO_ON, Some(WPARAM(back)), Some(from));
            }
        }
        let before: WNDPROC = std::mem::transmute(GetWindowLongPtrW(button, GWLP_USERDATA));
        CallWindowProcW(before, button, message, word, long)
    }
}

/// The open page. It closes when this is dropped, which must not happen while the app is
/// borrowed, as Windows calls back.
pub struct Page {
    keeper: Rc<Keeper>,
    over: Option<Over>,
}

impl Page {
    /// Opens it over a window, or in the corner of the screen if there's none.
    pub fn open(address: &str, over: Option<Over>, tell: UnboundedSender<Outcome>) -> Option<Self> {
        let site = Site::at(address)?;
        let folder = folder()?;
        // SAFETY: on the thread of the other windows. The brush is deleted with the page.
        let keeper = Rc::new(Keeper {
            site,
            tell,
            is_over: Cell::new(false),
            is_loading: Cell::new(true),
            parts: Cell::default(),
            view: RefCell::default(),
            brush: unsafe { CreateSolidBrush(BACKGROUND) },
        });
        let page = Self { keeper, over };
        let keeper = &page.keeper;
        build(keeper, over).ok()?;
        #[cfg(feature = "shot")]
        look::opened(keeper);
        let (weak, address) = (Rc::downgrade(keeper), address.to_owned());
        let data = HSTRING::from(folder.path());
        let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                if let Some(keeper) = weak.upgrade() {
                    let ready = result.and_then(|()| keeper.prepare(environment, folder, address));
                    keeper.need(ready);
                }
                Ok(())
            },
        ));
        // SAFETY: on the thread of the other windows, which goes on to hear messages.
        let begun = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data, None, &created)
        };
        keeper.need(begun);
        Some(page)
    }

    /// Ends this if the cookies are there. The view doesn't say when one comes, and the page
    /// goes on loading after that, so this has to be asked now and then.
    pub fn look_for_token(&self) {
        let view = self.keeper.view.borrow();
        let Some(view) = &*view else { return };
        let keeper: Weak<Keeper> = Rc::downgrade(&self.keeper);
        let found = GetCookiesCompletedHandler::create(Box::new(move |result, all| {
            result?;
            let (Some(keeper), Some(all)) = (keeper.upgrade(), all) else {
                return Ok(());
            };
            keeper.look_at(&all)
        }));
        // SAFETY: on the thread of the window. Without an address, it's all there are.
        let _ = unsafe { view.cookies.GetCookies(PCWSTR::null(), &found) };
    }
}

impl Keeper {
    fn look_at(&self, all: &ICoreWebView2CookieList) -> Result<()> {
        let mut cookies = Vec::new();
        // SAFETY: on the thread of the window, with a list that's there.
        let address = unsafe {
            let mut count = 0;
            all.Count(&mut count)?;
            for number in 0..count {
                let cookie = all.GetValueAtIndex(number)?;
                cookies.push(Cookie {
                    name: text(|to| cookie.Name(to))?,
                    value: text(|to| cookie.Value(to))?,
                    domain: text(|to| cookie.Domain(to))?,
                });
            }
            let view = self.view.borrow();
            let Some(view) = &*view else { return Ok(()) };
            text(|to| view.web.Source(to))?
        };
        let host = Place::of(&address).map(|place| place.host);
        if let Some(found) = self.site.find(&host.unwrap_or_default(), &cookies) {
            self.finish(Outcome::SignedIn(found));
        }
        Ok(())
    }
}

/// Makes the window and everything in it but the view.
fn build(keeper: &Rc<Keeper>, over: Option<Over>) -> Result<()> {
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    // SAFETY: all names end in a zero. The window only gets to the keeper while the page
    // holds on to it.
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        // After the first time, it's there already.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(hear),
            hInstance: module,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: CLASS,
            ..WNDCLASSW::default()
        });
        let mut behind = RECT::default();
        let dpi = match over {
            Some(over) => {
                GetWindowRect(over, &mut behind)?;
                GetDpiForWindow(over).max(96)
            }
            None => 96,
        };
        let scale = f64::from(dpi) / 96.0;
        let at = |points: f64| (points * scale).round() as i32;
        // As high as there's room for.
        let room = match over {
            Some(_) => f64::from(behind.bottom - behind.top) / scale - 80.0,
            None => HEIGHT,
        };
        let mut area = RECT {
            right: at(WIDTH),
            bottom: at(room.clamp(480.0, HEIGHT)),
            ..RECT::default()
        };
        AdjustWindowRectExForDpi(&mut area, style, false, WINDOW_EX_STYLE(0), dpi)?;
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let middle = (behind.left + behind.right - width) / 2;
        let title = HSTRING::from(format!("Sign in to {}", keeper.site.company));
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS,
            &title,
            style,
            middle.max(0),
            (behind.top + at(40.0)).max(0),
            width,
            height,
            over,
            None,
            Some(module),
            None,
        )?;
        let mut parts = Parts {
            window,
            ..Parts::default()
        };
        keeper.parts.set(parts);
        let dark = BOOL(1);
        let size = size_of_val(&dark) as u32;
        let dark = (&raw const dark).cast();
        // Before Windows 10 of 2020, the title stays white.
        let _ = DwmSetWindowAttribute(window, DWMWA_USE_IMMERSIVE_DARK_MODE, dark, size);
        // In the middle, and without special meaning for "&".
        const CENTER: u32 = 1;
        const PLAIN: u32 = 0x80;
        let part = |class, words: &str, style: u32, number: usize| {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(words),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(window),
                Some(HMENU(number as *mut _)),
                Some(module),
                None,
            )
        };
        let opening = format!("Opening {}'s page…", keeper.site.company);
        parts.address = part(w!("STATIC"), &opening, CENTER | PLAIN, 0)?;
        parts.about = part(w!("STATIC"), &keeper.site.words(""), PLAIN, 0)?;
        let button = BS_OWNERDRAW as u32 | WS_TABSTOP.0;
        parts.browser = part(w!("BUTTON"), "Use My Browser…", button, BY_HAND)?;
        parts.cancel = part(w!("BUTTON"), "Cancel", button, CANCEL)?;
        for button in [parts.browser, parts.cancel] {
            let before = SetWindowLongPtrW(button, GWLP_WNDPROC, press as *const () as isize);
            SetWindowLongPtrW(button, GWLP_USERDATA, before);
        }
        keeper.parts.set(parts);
        SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(keeper) as isize);
        keeper.place();
        if let Some(over) = over {
            // What's behind waits.
            let _ = EnableWindow(over, false);
        }
        let how = match cfg!(feature = "shot") {
            true => SW_SHOWNOACTIVATE,
            false => SW_SHOW,
        };
        let _ = ShowWindow(window, how);
        let _ = InvalidateRect(Some(window), None, true);
        Ok(())
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        #[cfg(feature = "shot")]
        look::closed();
        let parts = self.keeper.parts.get();
        let view = self.keeper.view.borrow_mut().take();
        // SAFETY: on the thread of the window. From here on, it doesn't get to the keeper.
        unsafe {
            if let Some(view) = view {
                let _ = view.controller.Close();
            }
            // First, so that Windows goes back to it and not to another app.
            if let Some(over) = self.over {
                let _ = EnableWindow(over, true);
            }
            if !parts.window.is_invalid() {
                SetWindowLongPtrW(parts.window, GWLP_USERDATA, 0);
                let _ = DestroyWindow(parts.window);
            }
            if let Some(over) = self.over.filter(|_| !cfg!(feature = "shot")) {
                let _ = SetForegroundWindow(over);
            }
            for font in parts.fonts {
                let _ = DeleteObject(font.into());
            }
            let _ = DeleteObject(self.keeper.brush.into());
        }
    }
}

/// For the app that works by itself: what a person would see and click.
#[cfg(feature = "shot")]
pub mod look {
    use super::*;
    use futures::channel::oneshot;
    use image::{RgbaImage, imageops};
    use webview2_com::CapturePreviewCompletedHandler;
    use windows::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, GdiFlush,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::Com::{IStream, STREAM_SEEK_SET},
        UI::Shell::SHCreateMemStream,
    };

    thread_local! {
        static OPEN: RefCell<Weak<Keeper>> = const { RefCell::new(Weak::new()) };
    }

    pub(super) fn opened(keeper: &Rc<Keeper>) {
        OPEN.set(Rc::downgrade(keeper));
    }

    pub fn closed() {
        OPEN.set(Weak::new());
    }

    fn open() -> Option<Rc<Keeper>> {
        OPEN.with_borrow(Weak::upgrade)
    }

    pub fn is_loading() -> bool {
        open().is_some_and(|keeper| keeper.is_loading.get())
    }

    /// Clicks the button whose title begins like this.
    pub fn press(title: &str) -> bool {
        let Some(keeper) = open() else { return false };
        let parts = keeper.parts.get();
        for (button, number) in [(parts.browser, BY_HAND), (parts.cancel, CANCEL)] {
            let mut words = [0; 64];
            // SAFETY: the button is there as long as the keeper has it.
            unsafe {
                let count = GetWindowTextW(button, &mut words) as usize;
                if String::from_utf16_lossy(&words[..count]).starts_with(title) {
                    SendMessageW(parts.window, WM_COMMAND, Some(WPARAM(number)), None);
                    return true;
                }
            }
        }
        false
    }

    /// The window without its frame, and without what the view shows.
    fn around(window: HWND) -> Option<RgbaImage> {
        let ([width, height], _) = measure(window);
        // SAFETY: the picture has the size that's given, and is read before it's deleted.
        unsafe {
            let about = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // From the top.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..BITMAPINFOHEADER::default()
                },
                ..BITMAPINFO::default()
            };
            let canvas = CreateCompatibleDC(None);
            let mut pixels = std::ptr::null_mut();
            let picture =
                CreateDIBSection(Some(canvas), &about, DIB_RGB_COLORS, &mut pixels, None, 0)
                    .ok()?;
            let was = SelectObject(canvas, picture.into());
            let _ = PrintWindow(window, canvas, PRINT_WINDOW_FLAGS(1));
            let _ = GdiFlush();
            let size = (width * height * 4) as usize;
            let mut rgba = std::slice::from_raw_parts(pixels.cast::<u8>(), size).to_vec();
            SelectObject(canvas, was);
            let _ = DeleteObject(picture.into());
            let _ = DeleteDC(canvas);
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            RgbaImage::from_raw(width as u32, height as u32, rgba)
        }
    }

    fn read(stream: &IStream) -> Option<RgbaImage> {
        let (mut png, mut part) = (Vec::new(), vec![0u8; 1 << 16]);
        // SAFETY: each part has the size that's given.
        unsafe {
            stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
            loop {
                let mut count = 0;
                let size = part.len() as u32;
                let read = stream.Read(part.as_mut_ptr().cast(), size, Some(&mut count));
                read.ok().ok()?;
                if count == 0 {
                    break;
                }
                png.extend_from_slice(&part[..count as usize]);
            }
        }
        Some(image::load_from_memory(&png).ok()?.to_rgba8())
    }

    /// The window with the page in it. It's as large on the screen as Pica's.
    pub async fn picture(_: f32) -> Option<RgbaImage> {
        let keeper = open()?;
        let window = keeper.parts.get().window;
        let mut all = around(window)?;
        let web = keeper.view.borrow().as_ref()?.web.clone();
        let (sender, receiver) = oneshot::channel();
        // SAFETY: on the thread of the window.
        let stream = unsafe {
            let stream = SHCreateMemStream(None)?;
            let done = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                let _ = sender.send(result.is_ok());
                Ok(())
            }));
            let png = COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG;
            web.CapturePreview(png, &stream, &done).ok()?;
            stream
        };
        if receiver.await.ok()? {
            let (_, scale) = measure(window);
            imageops::replace(&mut all, &read(&stream)?, 0, (TOP * scale).round() as i64);
        }
        Some(all)
    }
}
