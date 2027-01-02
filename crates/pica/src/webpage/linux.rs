//! WebKit's view, in a window that belongs to another process: this same program, which
//! does nothing else then. See [`serve`].
//!
//! GTK wants to be the only one that runs a program's windows, and so does GPUI. And what a
//! company's page does can't get at anything of Pica's from over there. What comes back is
//! one line: the sign-in, or that the user would rather not.
//!
//! WebKitGTK comes with most desktops. Where it's missing, the user's own browser is the way.

#[path = "gtk.rs"]
mod gtk;

use super::{HEIGHT, Outcome, Site};
use futures::channel::mpsc::UnboundedSender;
use gpui::Window;
use std::{
    io::{BufRead as _, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};
use wgpu::rwh::{HasWindowHandle, RawWindowHandle};

/// What starts a page instead of Pica. After it come the address, how high the window can
/// be, and what it's shown over.
const SERVE: &str = "--sign-in-page";
/// What the page says at the end, or `SIGNED_IN` and what it ends with.
const CANCELLED: &str = "cancelled";
const BY_HAND: &str = "by hand";
const SIGNED_IN: &str = "signed in ";
/// What it says as it goes, and what it's asked for, while the app works by itself.
#[cfg(feature = "shot")]
const LOADING: &str = "loading";
#[cfg(feature = "shot")]
const LOADED: &str = "loaded";
#[cfg(feature = "shot")]
const PRESS: &str = "press ";
#[cfg(feature = "shot")]
const PICTURE: &str = "picture";

/// What a page is shown over.
pub struct Over {
    /// Only X11 has numbers for windows. Wayland doesn't tell others where one is.
    number: Option<u32>,
    height: f64,
}

pub fn over(window: &Window) -> Option<Over> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let number = match handle.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        _ => None,
    };
    Some(Over {
        number,
        height: f32::from(window.viewport_size().height).into(),
    })
}

/// Shows a page if that's what this process is for, and doesn't come back then.
pub fn serve() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some(SERVE) {
        return;
    }
    let address = args.next().unwrap_or_default();
    let mut number = || args.next().and_then(|number| number.parse::<u32>().ok());
    let height = number().map_or(HEIGHT, f64::from);
    let ended = Site::at(&address).and_then(|site| gtk::show(site, &address, height, number()));
    if ended.is_none() {
        println!("{BY_HAND}");
    }
    std::process::exit(0);
}

/// The open page. It closes when this is dropped.
pub struct Page {
    child: Option<Child>,
    /// The page closes as soon as nobody is at the other end, whatever happens to Pica.
    asks: Arc<Mutex<Option<ChildStdin>>>,
}

impl Page {
    pub fn open(address: &str, over: Option<Over>, tell: UnboundedSender<Outcome>) -> Option<Self> {
        Site::at(address)?;
        let (number, room) = over.map_or((None, HEIGHT), |over| (over.number, over.height - 80.0));
        // This program, also if a newer one has taken its place.
        let mut page = Command::new("/proc/self/exe");
        let height = room.clamp(480.0, HEIGHT) as u32;
        page.args([SERVE, address, &height.to_string()]);
        if let Some(number) = number {
            // To be over a window of X11, it has to be one, too.
            page.arg(number.to_string()).env("GDK_BACKEND", "x11");
        }
        let started = page.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn();
        let mut child = match started {
            Ok(child) => child,
            Err(error) => {
                eprintln!("can't open a page: {error}");
                return None;
            }
        };
        let (asks, says) = (child.stdin.take()?, child.stdout.take()?);
        let page = Self {
            child: Some(child),
            asks: Arc::new(Mutex::new(Some(asks))),
        };
        #[cfg(feature = "shot")]
        look::opened(&page.asks);
        thread::spawn(move || {
            let outcome = listen(says).unwrap_or(Outcome::ByHand);
            #[cfg(feature = "shot")]
            look::closed();
            let _ = tell.unbounded_send(outcome);
        });
        Some(page)
    }

    /// The page says it by itself.
    pub fn look_for_token(&self) {}
}

/// Waits for what comes of it. None if the page has gone without a word.
fn listen(says: ChildStdout) -> Option<Outcome> {
    let mut says = BufReader::new(says);
    loop {
        let mut line = String::new();
        if says.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end_matches('\n');
        match line {
            CANCELLED => return Some(Outcome::Cancelled),
            BY_HAND => return Some(Outcome::ByHand),
            #[cfg(feature = "shot")]
            LOADING | LOADED => look::is_now(line == LOADING),
            #[cfg(feature = "shot")]
            _ if line.starts_with(PICTURE) => look::receive(line, &mut says)?,
            _ => {
                if let Some(sign_in) = line.strip_prefix(SIGNED_IN) {
                    return Some(Outcome::SignedIn(sign_in.to_owned()));
                }
            }
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.asks.lock().unwrap().take();
        let Some(mut child) = self.child.take() else {
            return;
        };
        // Nobody waits for that, and a page that hangs doesn't stay.
        thread::spawn(move || {
            for _ in 0..20 {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// For the app that works by itself: what a person would see and click.
#[cfg(feature = "shot")]
pub mod look {
    use super::*;
    use futures::channel::oneshot;
    use image::RgbaImage;
    use std::io::{Read as _, Write as _};

    type Asks = Arc<Mutex<Option<ChildStdin>>>;

    struct Open {
        asks: Asks,
        loads: bool,
        picture: Option<oneshot::Sender<RgbaImage>>,
    }

    static OPEN: Mutex<Option<Open>> = Mutex::new(None);

    pub(super) fn opened(asks: &Asks) {
        *OPEN.lock().unwrap() = Some(Open {
            asks: asks.clone(),
            loads: true,
            picture: None,
        });
    }

    pub(super) fn closed() {
        *OPEN.lock().unwrap() = None;
    }

    pub(super) fn is_now(loading: bool) {
        if let Some(open) = &mut *OPEN.lock().unwrap() {
            open.loads = loading;
        }
    }

    pub fn is_loading() -> bool {
        OPEN.lock().unwrap().as_ref().is_some_and(|open| open.loads)
    }

    impl Open {
        fn ask(&self, for_what: &str) -> bool {
            let mut asks = self.asks.lock().unwrap();
            asks.as_mut()
                .is_some_and(|asks| writeln!(asks, "{for_what}").is_ok())
        }
    }

    /// Clicks the button whose title begins like this.
    pub fn press(title: &str) -> bool {
        let open = OPEN.lock().unwrap();
        let is_there = gtk::BUTTONS.iter().any(|button| button.starts_with(title));
        is_there
            && open
                .as_ref()
                .is_some_and(|open| open.ask(&format!("{PRESS}{title}")))
    }

    /// The window with the page in it. It's as large on the screen as Pica's.
    pub async fn picture(_: f32) -> Option<RgbaImage> {
        let (sender, receiver) = oneshot::channel();
        {
            let mut open = OPEN.lock().unwrap();
            let open = open.as_mut()?;
            open.picture = Some(sender);
            open.ask(PICTURE).then_some(())?;
        }
        receiver.await.ok()
    }

    /// Reads a picture: its size in the same line, and then every pixel.
    pub(super) fn receive(line: &str, says: &mut BufReader<ChildStdout>) -> Option<()> {
        let mut size = line.split(' ').skip(1).map(|side| side.parse().ok());
        let (width, height): (u32, u32) = (size.next()??, size.next()??);
        let mut pixels = vec![0; width as usize * height as usize * 4];
        says.read_exact(&mut pixels).ok()?;
        let picture = RgbaImage::from_raw(width, height, pixels)?;
        if let Some(open) = &mut *OPEN.lock().unwrap()
            && let Some(sender) = open.picture.take()
        {
            let _ = sender.send(picture);
        }
        Some(())
    }
}
