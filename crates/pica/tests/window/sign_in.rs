//! Signing in on a service's page, which is one on this computer.

use super::{clouds::*, *};
use pica_cloud::pretend;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

const TOKEN: &str = "oauth2_4/only-pretend";
/// The cookie that ends signing in to Apple.
const APPLES: &str = "X-APPLE-WEBAUTH-TOKEN";
const PURPLE: [u8; 3] = [120, 40, 140];

/// What the page was asked for.
#[derive(Clone, Debug)]
struct Asked {
    path: String,
    browser: String,
    cookies: String,
}

/// A page like Google's, which goes on to another by itself, as if somebody had
/// typed their name and password.
struct Site {
    address: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Site {
    fn new(next: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/EmbeddedSetup", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let log = log.clone();
                std::thread::spawn(move || answer(stream, next, &log));
            }
        });
        Self { address, asked }
    }

    /// The same for Apple, where all cookies count.
    fn apple(next: &'static str, name: &str, locked: Option<u64>) -> (Self, Desk) {
        let site = Self::new(next);
        let address = site.address.replace("/EmbeddedSetup", "/photos/");
        let icloud = pretend::Library {
            owner: "me".into(),
            code: format!("{APPLES}=\"a=b\"; also=1; visitor=7"),
            page: Some(address),
            locked,
            photos: vec![photo("red", 4)],
            ..pretend::Library::default()
        };
        let desk = Desk::with_clouds(name, &[("icloud", &icloud, &[("red.png", RED, 600)])]);
        (site, desk)
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().unwrap().clone()
    }

    fn desk(&self, name: &str) -> Desk {
        let google = pretend::Library {
            owner: "me".into(),
            code: TOKEN.into(),
            page: Some(self.address.clone()),
            photos: vec![photo("red", 4)],
            ..pretend::Library::default()
        };
        Desk::with_clouds(name, &[("google", &google, &[("red.png", RED, 600)])])
    }
}

fn answer(mut stream: TcpStream, next: &str, log: &Mutex<Vec<Asked>>) {
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    let Some(Ok(first)) = lines.next() else {
        return;
    };
    let path = first.split(' ').nth(1).unwrap().to_owned();
    let (mut browser, mut cookies) = (String::new(), String::new());
    for line in lines
        .map_while(Result::ok)
        .take_while(|line| !line.is_empty())
    {
        let (name, value) = line.split_once(": ").unwrap();
        match &*name.to_lowercase() {
            "user-agent" => browser = value.into(),
            "cookie" => cookies = value.into(),
            _ => {}
        }
    }
    let (status, headers, script) = match &*path {
        // Apple's stays where it is, and something in it signs in.
        "/photos/" => (
            "200 OK",
            "Set-Cookie: visitor=7; Path=/\r\n".into(),
            format!("setTimeout(() => fetch('{next}'), 200)"),
        ),
        "/accountLogin" => (
            "200 OK",
            format!(
                "Set-Cookie: {APPLES}=\"a=b\"; Path=/; HttpOnly\r\nSet-Cookie: also=1; Path=/\r\n"
            ),
            String::new(),
        ),
        "/EmbeddedSetup" => (
            "302 Found",
            "Location: /v3/signin/identifier\r\nSet-Cookie: visitor=7; Path=/; HttpOnly\r\n".into(),
            String::new(),
        ),
        "/v3/signin/identifier" if !next.is_empty() => (
            "200 OK",
            String::new(),
            format!("setTimeout(() => location = '{next}', 200)"),
        ),
        // It never finishes loading after that.
        "/consent" => (
            "200 OK",
            format!("Set-Cookie: oauth_token={TOKEN}; Path=/; HttpOnly\r\n"),
            "new Image().src = '/never'".into(),
        ),
        "/never" => {
            std::thread::sleep(Duration::from_secs(60));
            return;
        }
        _ => ("200 OK", String::new(), String::new()),
    };
    log.lock().unwrap().push(Asked {
        path,
        browser,
        cookies,
    });
    let [r, g, b] = PURPLE;
    let page = format!(
        "<!doctype html><title>Sign in</title><body style='background: rgb({r},{g},{b})'>\
         <script>{script}</script>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{headers}Content-Type: text/html\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{page}",
        page.len()
    );
}

#[test]
fn signing_in_happens_over_the_window() {
    let site = Site::new("/consent");
    let desk = site.desk("sign-in-page");
    let (output, picture) = desk.run(&format!("{CONNECT} wait:3"));
    let picture = image::open(picture).unwrap().to_rgba8();
    assert_eq!(name(at(&picture, PHOTOS[0])), "red");
    let asked = site.asked();
    let paths: Vec<&str> = asked.iter().map(|asked| &*asked.path).collect();
    let all = ["/EmbeddedSetup", "/v3/signin/identifier", "/consent"];
    assert!(all.iter().all(|path| paths.contains(path)), "{paths:?}");

    // It says what it is, always the same, and nothing else.
    let browser = &asked[0].browser;
    assert!(
        asked.iter().all(|asked| asked.browser == *browser),
        "{asked:?}"
    );
    let (own, others): (_, &[&str]) = if cfg!(windows) {
        (["Windows NT ", " Edg/"], &["Firefox"])
    } else if cfg!(target_os = "linux") {
        // That's what WebKitGTK is called everywhere.
        (["X11; Linux ", " AppleWebKit/"], &["Chrome", "Firefox"])
    } else {
        (["Macintosh; ", " AppleWebKit/"], &["Chrome", "Safari"])
    };
    assert!(own.iter().all(|own| browser.contains(own)), "{browser}");
    for other in ["Android", "Mobile", "Pica", "pica"].iter().chain(others) {
        assert!(!browser.contains(other), "{browser}");
    }
    // The token isn't written anywhere, nor said.
    assert!(!holds(&desk.dir.join("library"), TOKEN));
    // That's where Edge has what it can't do without. There's nothing like it on a Mac.
    let edges = std::env::temp_dir().join("Pica sign-in");
    assert!(!edges.exists() || !holds(&edges, TOKEN));
    for said in [output.stdout, output.stderr] {
        assert!(!String::from_utf8_lossy(&said).contains(TOKEN));
    }
}

#[test]
fn a_page_for_signing_in_leaves_nothing_behind() {
    let site = Site::new("");
    let desk = site.desk("sign-in-left");
    // The page is in the middle, with its address above it and words below.
    let open = desk.after(&format!("{CONNECT} wait:1"));
    assert!(
        near(at(&open, (720, 300)), PURPLE),
        "{:?}",
        at(&open, (720, 300))
    );
    assert!(has_words(&open, 640, 8, 160, 20) && has_words(&open, 510, 625, 420, 50));
    assert_eq!(name(at(&open, PHOTOS[0])), "nothing");
    let before = site.asked().len();
    let left = desk.after(&format!(
        "{CONNECT} wait:3 page:Cancel {CONNECT} wait:3 page:Cancel"
    ));
    assert!(!near(at(&left, (720, 300)), PURPLE));
    // Within a visit it has cookies, but not from the one before.
    let asked = site.asked().split_off(before);
    let of = |path: &str| -> Vec<String> {
        let asked = asked.iter().filter(|asked| asked.path == path);
        asked.map(|asked| asked.cookies.clone()).collect()
    };
    assert_eq!(of("/EmbeddedSetup"), ["", ""]);
    assert_eq!(of("/v3/signin/identifier"), ["visitor=7", "visitor=7"]);
}

#[test]
fn the_users_browser_helps_when_the_page_refuses() {
    let site = Site::new("/v3/signin/rejected");
    let desk = site.desk("sign-in-refused");
    let steps = format!("{CONNECT} wait:2 page:Use copied:{TOKEN} cmd-v");
    assert_eq!(desk.colors(&steps, PHOTOS), "red");
    // What's wrong with the token is said, and the page can be opened again.
    let site = Site::new("/consent");
    let desk = site.desk("sign-in-again");
    let library = desk.dir.join("google");
    let mut google = pretend::Library::load(&library).unwrap();
    google.code = "another".into();
    google.save(&library).unwrap();
    let wrong = desk.after(&format!("{CONNECT} wait:3"));
    let red = |p: &&image::Rgba<u8>| p[0] > 200 && p[1] < 150 && p[2] < 140;
    assert!(wrong.pixels().filter(red).count() > 100);
    desk.after(&format!("{CONNECT} wait:3 enter wait:3"));
    let visits = site
        .asked()
        .into_iter()
        .filter(|asked| asked.path == "/consent");
    assert_eq!(visits.count(), 3);
}

#[test]
fn apples_page_signs_in_with_all_its_cookies() {
    let (site, desk) = Site::apple("/accountLogin", "sign-in-apple", None);
    let (output, picture) = desk.run("cmd-shift-i wait:3");
    let picture = image::open(picture).unwrap().to_rgba8();
    assert_eq!(name(at(&picture, PHOTOS[0])), "red");
    let paths: Vec<String> = site.asked().into_iter().map(|asked| asked.path).collect();
    assert!(
        ["/photos/", "/accountLogin"]
            .iter()
            .all(|path| paths.contains(&path.to_string()))
    );
    assert!(!holds(&desk.dir.join("library"), APPLES));
    for said in [output.stdout, output.stderr] {
        assert!(!String::from_utf8_lossy(&said).contains(APPLES));
    }

    // The same with what's copied from a browser.
    let (_site, desk) = Site::apple("/nothing", "sign-in-apple-by-hand", None);
    let copied = format!("copied:{APPLES}=\"a=b\";also=1;visitor=7");
    let mut icloud = pretend::Library::load(&desk.dir.join("icloud")).unwrap();
    icloud.code = copied.strip_prefix("copied:").unwrap().into();
    icloud.save(&desk.dir.join("icloud")).unwrap();
    let steps = format!("{CONNECT} wait:1 page:Use {copied} cmd-v");
    assert_eq!(desk.colors(&steps, PHOTOS), "red");
}

#[test]
fn what_to_do_on_another_device_is_said_until_its_done() {
    let (_site, desk) = Site::apple("/accountLogin", "sign-in-locked", Some(8000));
    // Where that it's signed in would be too short to reach.
    let words = |picture: &RgbaImage| has_words(picture, 600, 818, 100, 24);
    let waiting = desk.after(&format!("{CONNECT} wait:4 now:"));
    assert!(words(&waiting), "it doesn't say that it waits");
    assert_eq!(name(at(&waiting, PHOTOS[0])), "nothing");
    let (_site, desk) = Site::apple("/accountLogin", "sign-in-unlocked", Some(1000));
    let done = desk.after(&format!("{CONNECT} wait:2"));
    assert_eq!(name(at(&done, PHOTOS[0])), "red");
    assert!(!words(&done));
}
