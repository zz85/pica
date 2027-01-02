//! Pica, a photo browser and editor.
//!
//!   pica [folder] [--library <dir>] [--measure]
//!
//! Looks at a folder if given one. `--library` uses another library than your
//! own. `--measure` scrolls, zooms and edits by itself, reports how smooth that
//! was, and quits.
//!
//! Built with `--features shot`, `--shot <png> [--press "cmd-a right"] [--after 3]`
//! waits some seconds, presses keys, saves a picture of the window and quits.
//! `--measure` works without a screen then, and includes GPUI's work and the time
//! the GPU takes for the photos.
//! `click:x,y`, `double:x,y`, `move:x,y` and `drag:x,y>x,y` use the mouse.
//! `--cloud amazon=<folder>` uses a folder in place of a cloud service. What's in
//! there is described in `pica-cloud/src/pretend.rs`. `--updates <folder>` has a
//! newer Pica come from there, as in `pica-cloud/src/release.rs`. `--today 2026-03-04`
//! takes that day for today, and `--window 1000x560` makes it as large as that.

// Without a console of its own. Tests read what it says.
#![cfg_attr(all(windows, not(feature = "shot")), windows_subsystem = "windows")]

mod advice;
mod albums;
mod around;
mod blur;
mod browse;
mod clean;
mod clipboard;
mod clouds;
mod collage;
mod console;
mod craft;
mod crop;
mod culling;
mod dialog;
mod drag;
mod editing;
mod films;
mod frame;
mod gather;
mod ground;
mod homes;
mod improve;
mod info;
mod keys;
mod links;
mod lock;
mod making;
mod map;
mod measure;
mod motion;
mod movie;
mod music;
mod panel;
mod people;
mod photo_view;
mod pictures;
mod play;
mod player;
mod previews;
mod prompt;
mod reel;
mod relief;
mod settings;
mod shelf;
#[cfg(feature = "shot")]
mod shot;
mod sidebar;
mod sight;
mod sign_in;
mod slides;
mod space;
mod stage;
mod stats;
mod suggest;
mod system;
mod table;
mod text;
mod timeline;
mod trash;
mod tray;
mod update;
mod upscale;
mod viewer;
mod views;
mod wall;
mod watch;
mod webpage;
mod why;
mod window;
mod yearly;
mod years;

use anyhow::{Context as _, Result, bail};
use gpui::{
    App, Bounds, TitlebarOptions, WindowBounds, WindowDecorations, WindowOptions, WindowingRequest,
    point, prelude::*, px, size,
};
use gpui_platform::application;
#[cfg(not(feature = "shot"))]
use pica_library::update::Releases;
use std::{path::PathBuf, time::Instant};
use update::Updates;
use window::{Pica, Quit};

/// How large the window is at first.
const WINDOW: gpui::Size<gpui::Pixels> = size(px(1440.0), px(900.0));

struct Options {
    folder: Option<PathBuf>,
    library: PathBuf,
    measure: bool,
    #[cfg(feature = "shot")]
    shot: shot::Shot,
}

fn options(args: impl Iterator<Item = String>) -> Result<Options> {
    let mut options = Options {
        folder: None,
        library: system::library().context("no home folder")?,
        measure: false,
        #[cfg(feature = "shot")]
        shot: shot::Shot::default(),
    };
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--measure" => options.measure = true,
            "--library" => {
                options.library = args.next().context("--library needs a folder")?.into()
            }
            #[cfg(feature = "shot")]
            "--shot" | "--press" | "--after" | "--cloud" | "--updates" | "--today" | "--window"
            | "--videos" => {
                let value = args.next().context("missing value")?;
                options.shot.set(&arg, value)?;
            }
            _ if arg.starts_with('-') || options.folder.is_some() => {
                bail!("usage: pica [folder] [--library <dir>] [--measure]")
            }
            folder => options.folder = Some(folder.into()),
        }
    }
    Ok(options)
}

fn main() {
    let started = Instant::now();
    #[cfg(windows)]
    system::join_console();
    #[cfg(target_os = "linux")]
    webpage::serve();
    let options = options(std::env::args().skip(1)).unwrap_or_else(|error| {
        eprintln!("{error:#}");
        std::process::exit(2);
    });
    // Tests start the app many times, while the user does something else.
    #[cfg(feature = "shot")]
    let hidden = options.shot.is_wanted(options.measure);
    #[cfg(not(feature = "shot"))]
    let hidden = false;
    let app = match hidden && system::DRAWS_UNSEEN {
        true => application().with_windowing(WindowingRequest::Headless),
        false => application(),
    };
    ground::prepare();
    app.run(move |cx: &mut App| {
        cx.bind_keys(keys::keys());
        cx.set_menus(keys::menus());
        cx.on_action(|_: &Quit, cx| cx.quit());
        // A newer one goes on with the same library.
        let library = std::path::absolute(&options.library);
        let library = library.unwrap_or_else(|_| options.library.clone());
        cx.set_restart_arguments(vec!["--library".into(), library.into()]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let window = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, WINDOW, cx))),
            window_min_size: Some(size(px(1000.0), px(560.0))),
            titlebar: Some(TitlebarOptions {
                title: Some("Pica".into()),
                appears_transparent: system::OWN_TITLE,
                traffic_light_position: Some(point(px(12.0), px(12.0))),
            }),
            focus: !hidden,
            show: !(hidden && system::DRAWS_UNSEEN),
            window_background: system::BACKGROUND,
            window_decorations: Some(WindowDecorations::Server),
            // The name of its .desktop file on Linux, see scripts/package.sh.
            app_id: Some("io.github.zz85.pica".into()),
            ..Default::default()
        };
        let opened = cx.open_window(window, move |window, cx| {
            cx.new(|cx| {
                let Options {
                    folder,
                    library,
                    measure,
                    #[cfg(feature = "shot")]
                    shot,
                } = options;
                #[cfg(feature = "shot")]
                let services = shot.services(measure);
                #[cfg(not(feature = "shot"))]
                let services = pica_library::services();
                #[cfg(feature = "shot")]
                let releases = shot.releases(measure);
                #[cfg(not(feature = "shot"))]
                let releases = (!measure).then_some(Releases::GitHub);
                #[cfg(feature = "shot")]
                let today = shot.today;
                #[cfg(feature = "shot")]
                shot.take(measure, window, cx);
                let pica = Pica::new(&library, services, folder, measure, window, cx);
                let mut pica = pica.unwrap_or_else(|error| {
                    eprintln!("can't open {}: {error:#}", library.display());
                    std::process::exit(1);
                });
                pica.stage.borrow_mut().watch.launched = Some(started);
                pica.updates = Updates::new(releases);
                #[cfg(feature = "shot")]
                {
                    pica.yearly = yearly::Yearly::new(today);
                }
                pica
            })
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                eprintln!("can't open a window: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        if !hidden {
            cx.activate(true);
        }
    });
}
