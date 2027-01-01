//! Signing in on a service's page, which is one on this computer.

use super::{clouds::*, *};
use pica_cloud::pretend;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

const TOKEN: &str = "oauth2_4/only-pretend";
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

fn holds(folder: &Path, secret: &str) -> bool {
    fs::read_dir(folder).unwrap().flatten().any(|entry| {
        let path = entry.path();
        match path.is_dir() {
            true => holds(&path, secret),
            false => {
                let content = fs::read(&path).unwrap();
                content
                    .windows(secret.len())
                    .any(|part| part == secret.as_bytes())
            }
        }
    })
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
    assert!(browser.starts_with("Mozilla/5.0 (Macintosh; ") && browser.contains(" AppleWebKit/"));
    for other in [
        "Chrome", "Firefox", "Safari", "Android", "Mobile", "Pica", "pica",
    ] {
        assert!(!browser.contains(other), "{browser}");
    }
    // The token isn't written anywhere, nor said.
    assert!(!holds(&desk.dir.join("library"), TOKEN));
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
        "{CONNECT} wait:1 page:Cancel {CONNECT} wait:1 page:Cancel"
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
