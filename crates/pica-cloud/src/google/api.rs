//! Requests to Google Photos, as its Android app makes them.

use super::{
    items,
    phone::{self, ANDROID, APP, MAKE, MODEL},
    wire::{Fields, Message, check_receipt},
};
use crate::{
    OnItsWay, Stop,
    http::{self, Body, Headers, HttpStatus, Incoming},
    pacing::Pacing,
    session::Session,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use flate2::read::MultiGzDecoder;
use reqwest::Method;
use serde_json::Value as Json;
use sha1::{Digest as _, Sha1};
use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// The token goes to these three and nowhere else.
const DATA: &str = "https://photosdata-pa.googleapis.com";
const UPLOADS: &str = "https://photos.googleapis.com/data/upload/uploadmedia/interactive";
const PREVIEWS: &str = "https://ap2.googleusercontent.com/gpa";

/// What the app's requests are called.
mod name {
    pub const LIST: &str = "6439526531001121323/18047484249733410717";
    pub const FIND: &str = "6439526531001121323/5084965799730810217";
    pub const ADD: &str = "6439526531001121323/16538846908252377752";
    pub const NEW_ALBUM: &str = "6439526531001121323/8386163679468898444";
    pub const ADD_TO_ALBUM: &str = "6439526531001121323/484917746253879292";
    pub const FAVORITE: &str = "6439526531001121323/5144645502632292153";
    pub const ARCHIVE: &str = "6439526531001121323/6715446385130606868";
    pub const TRASH: &str = "6439526531001121323/17490284929287180316";
    pub const LINKS: &str = "$rpc/social.frontend.photos.preparedownloaddata.v1.\
         PhotosPrepareDownloadDataService/PhotosPrepareDownload";
}

const CALL_GAP: Duration = Duration::from_millis(100);
const PICTURE_GAP: Duration = Duration::from_millis(50);
/// The most that Google takes.
const MAX_UPLOAD: u64 = 200 << 20;
/// A page of a list, once it's unpacked.
const MAX_PAGE: u64 = 512 << 20;

pub struct Api {
    pub stop: Stop,
    pub session: Session,
    calls: Pacing,
    pictures: Pacing,
}

struct Call<'a> {
    method: Method,
    url: &'a str,
    body: Content<'a>,
    extra: &'a [(&'static str, &'a str)],
    pacing: &'a Pacing,
    urgent: bool,
}

enum Content<'a> {
    None,
    Message(&'a Message),
    File(&'a ToSend),
}

/// A file on its way to the library.
pub struct ToSend {
    path: PathBuf,
    size: u64,
    sha1: [u8; 20],
}

impl ToSend {
    pub fn new(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let size = file.metadata()?.len();
        ensure!(size <= MAX_UPLOAD, "Google Photos takes up to 200 MB");
        let sum: Sha1 = crate::sum(&mut file)?;
        Ok(Self {
            path: path.to_owned(),
            size,
            sha1: sum.finalize().into(),
        })
    }

    pub fn sha1(&self) -> &[u8; 20] {
        &self.sha1
    }
}

/// What a photo is called, and when it was taken, for those that don't say so
/// themselves.
pub struct About<'a> {
    pub name: &'a str,
    pub at: SystemTime,
}

/// Which part of the list to ask for.
#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    /// What has changed since a list, or everything.
    First { since: Option<&'a str> },
    Next {
        since: Option<&'a str>,
        from: &'a str,
    },
}

/// The app's own requests for the list. They mostly say which details to send.
/// These are from <https://github.com/xob0t/google_photos_mobile_client>.
static FIRST: LazyLock<Json> =
    LazyLock::new(|| serde_json::from_str(include_str!("state.json")).unwrap_or_default());
static NEXT: LazyLock<Json> =
    LazyLock::new(|| serde_json::from_str(include_str!("page.json")).unwrap_or_default());

impl Part<'_> {
    fn request(self) -> Result<Message> {
        let mut request = match self {
            Self::First { .. } => FIRST.clone(),
            Self::Next { .. } => NEXT.clone(),
        };
        match self {
            Self::First { since } => request["1"]["6"] = since.unwrap_or_default().into(),
            Self::Next { since, from } => {
                request["1"]["4"] = from.into();
                if let Some(since) = since {
                    request["1"]["6"] = since.into();
                }
            }
        }
        Message::from_json(&request)
    }
}

fn number(field: u32, value: u64) -> Message {
    Message::default().int(field, value)
}

fn text(field: u32, value: &str) -> Message {
    Message::default().text(field, value)
}

fn inside(field: u32, message: Message) -> Message {
    Message::default().message(field, &message)
}

fn nothing() -> Message {
    Message::default()
}

/// Which phone it is. Some requests want to know.
fn device() -> Message {
    text(3, MODEL).text(4, MAKE).int(5, ANDROID)
}

fn since_1970(at: SystemTime) -> Duration {
    at.duration_since(UNIX_EPOCH).unwrap_or_default()
}

impl Api {
    pub fn new(session: Session) -> Self {
        Self {
            stop: Stop::default(),
            session,
            calls: Pacing::new(CALL_GAP),
            pictures: Pacing::new(PICTURE_GAP),
        }
    }

    /// Asks for part of the list. Returns the whole answer.
    pub fn list(&self, part: Part) -> Result<Vec<u8>> {
        let url = format!("{DATA}/{}", name::LIST);
        let request = part.request()?;
        let packed = [("accept-encoding", "gzip")];
        let extra = [&ASKING[..], &packed].concat();
        let call = Call {
            body: Content::Message(&request),
            extra: &extra,
            urgent: false,
            ..self.call(&url)
        };
        let body = self.repeat(&call, |answer| answer.body())?;
        if !body.starts_with(&[0x1f, 0x8b]) {
            return Ok(body);
        }
        let mut whole = Vec::new();
        let mut unpacked = MultiGzDecoder::new(&body[..]).take(MAX_PAGE + 1);
        unpacked.read_to_end(&mut whole)?;
        ensure!(whole.len() as u64 <= MAX_PAGE, "the list is too long");
        Ok(whole)
    }

    /// Asks something, or tells the service to do something that can be done
    /// again without making a difference.
    fn ask(&self, name: &str, request: &Message) -> Result<Vec<u8>> {
        let url = format!("{DATA}/{name}");
        let call = Call {
            body: Content::Message(request),
            extra: &ASKING,
            ..self.call(&url)
        };
        self.repeat(&call, |answer| answer.body())
    }

    /// Tells the service to do something that would add up.
    fn tell_once(&self, name: &str, request: &Message) -> Result<Vec<u8>> {
        let url = format!("{DATA}/{name}");
        let call = Call {
            body: Content::Message(request),
            extra: &ASKING,
            ..self.call(&url)
        };
        let (status, body) = http::do_once(&self.stop, || self.once(&call))?;
        match status {
            200..=299 => Ok(body),
            _ => Err(io::Error::other(refusal(status, &body)).into()),
        }
    }

    /// The key of a file in the library.
    pub fn find(&self, sha1: &[u8]) -> Result<Option<String>> {
        let sum = inside(1, Message::default().bytes(1, sha1));
        let answer = self.ask(name::FIND, &inside(1, sum.message(2, &nothing())))?;
        let key = Fields::new(&answer)?.text(&[1, 2, 2, 1]);
        Ok(key.filter(|key| items::is_key(key)).map(str::to_owned))
    }

    pub fn favorite(&self, twin: &str, on: bool) -> Result<()> {
        let request = inside(1, text(2, twin))
            .message(2, &number(1, if on { 1 } else { 2 }))
            .message(3, &inside(1, inside(19, nothing())));
        self.ask(name::FAVORITE, &request).map(drop)
    }

    pub fn archive(&self, twins: &[&str], on: bool) -> Result<()> {
        let what = number(1, if on { 1 } else { 2 });
        let request = Message::default()
            .each(1, twins, |twin| text(1, twin).message(2, &what))
            .int(3, 1);
        self.ask(name::ARCHIVE, &request).map(drop)
    }

    /// Moves photos to the trash, or out of it. There's another number that
    /// deletes them for good, which mustn't ever be here.
    pub fn trash(&self, twins: &[&str], on: bool) -> Result<()> {
        let (what, how) = if on { (1, 1) } else { (3, 2) };
        let mut details = inside(2, nothing()).message(3, &inside(1, nothing()));
        if on {
            let more = inside(1, nothing());
            details = details.message(4, &nothing()).message(5, &more);
        }
        let app = number(1, APP).text(2, &ANDROID.to_string());
        let mut request = number(2, what);
        for twin in twins {
            request = request.text(3, twin);
        }
        let request = request
            .int(4, how)
            .message(8, &inside(4, details))
            .message(9, &number(1, 5).message(2, &app));
        self.ask(name::TRASH, &request).map(drop)
    }

    /// Makes an album with these photos in it. Returns its key.
    pub fn new_album(&self, title: &str, keys: &[&str]) -> Result<String> {
        let now = since_1970(SystemTime::now()).as_secs();
        let request = text(1, title)
            .int(2, now)
            .int(3, 1)
            .each(4, keys, |key| inside(1, text(1, key)))
            .message(6, &nothing())
            .message(7, &number(1, 3))
            .message(8, &device());
        let answer = self.tell_once(name::NEW_ALBUM, &request)?;
        let key = Fields::new(&answer)?.text(&[1, 1]);
        let key = key.filter(|key| items::is_key(key));
        Ok(key.context("the new album has no key")?.to_owned())
    }

    pub fn add_to_album(&self, album: &str, keys: &[&str]) -> Result<()> {
        let now = since_1970(SystemTime::now()).as_secs();
        let mut request = Message::default();
        for key in keys {
            request = request.text(1, key);
        }
        let request = request
            .text(2, album)
            .message(5, &number(1, 2))
            .message(6, &device())
            .int(7, now);
        self.ask(name::ADD_TO_ALBUM, &request).map(drop)
    }

    /// Sends a file. It isn't in the library before [`add`](Self::add).
    /// Returns a receipt for it.
    pub fn send_file(&self, file: &ToSend) -> Result<Vec<u8>> {
        let request = number(1, 2).int(2, 2).int(3, 1).int(4, 3).int(7, file.size);
        let sum = format!("sha1={}", BASE64_STANDARD.encode(file.sha1));
        let size = file.size.to_string();
        let extra = [("x-goog-hash", &*sum), ("x-upload-content-length", &size)];
        let call = Call {
            body: Content::Message(&request),
            extra: &extra,
            ..self.call(UPLOADS)
        };
        let id = self.repeat(&call, |answer| {
            Ok(answer.header("x-guploader-uploadid").to_owned())
        })?;
        ensure!(!id.is_empty(), "Google Photos didn't let us upload");
        let mut url = url::Url::parse(UPLOADS)?;
        url.query_pairs_mut().append_pair("upload_id", &id);
        let call = Call {
            method: Method::PUT,
            body: Content::File(file),
            ..self.call(url.as_str())
        };
        let receipt = self.repeat(&call, |answer| answer.body())?;
        check_receipt(&receipt)?;
        Ok(receipt)
    }

    /// Puts a sent file into the library, maybe with the clip of a Live Photo.
    /// Returns its key, and what its twin is called.
    pub fn add(
        &self,
        about: &About,
        (still, receipt): (&ToSend, &[u8]),
        clip: Option<(&ToSend, &[u8])>,
    ) -> Result<(String, String)> {
        let at = since_1970(about.at);
        let when = number(1, at.as_secs());
        let photo = Message::default()
            .bytes(1, receipt)
            .text(2, about.name)
            .bytes(3, &still.sha1);
        // 7 asks for the original, and 10 for its full quality.
        let request = match clip {
            None => {
                let when = when.int(2, 46_000_000);
                let photo = photo.message(4, &when).int(7, 3).int(10, 1);
                inside(1, photo)
                    .message(2, &device())
                    .bytes(3, &[0x01, 0x03])
            }
            Some((clip, receipt)) => {
                let when = when.int(2, at.subsec_nanos().into());
                let photo = photo.message(5, &when).message(6, &when);
                let clip = Message::default().bytes(1, receipt).bytes(2, &clip.sha1);
                inside(1, photo.int(7, 3).int(10, 1).message(24, &clip))
                    .message(2, &device())
                    .bytes(5, &BASE64_STANDARD.decode(LIVE_DETAILS)?)
            }
        };
        let answer = match self.tell_once(name::ADD, &request) {
            Ok(answer) => answer,
            Err(error) => {
                // It may have worked all the same.
                let lost = error.downcast_ref::<io::Error>();
                if lost.is_some_and(|e| e.kind() == io::ErrorKind::ConnectionAborted)
                    && let Some(key) = self.find(&still.sha1)?
                {
                    return Ok((key, items::twin(&still.sha1)));
                }
                return Err(error);
            }
        };
        let items = Fields::new(&answer)?;
        let item = items
            .all(1)
            .filter_map(|item| item.at(&[3]))
            .find_map(|item| Some((item.text(&[1]).filter(|key| items::is_key(key))?, item)));
        let (key, item) = item.context("Google Photos didn't keep the photo")?;
        let twin = item.text(&[2, 21, 1]);
        let twin = twin.map_or_else(|| items::twin(&still.sha1), str::to_owned);
        Ok((key.to_owned(), twin))
    }

    /// A JPEG that fits in a square of this size.
    pub fn picture(&self, key: &str, size: u32, urgent: bool) -> Result<Vec<u8>> {
        let url = format!("{PREVIEWS}/{key}=k-sg-w{size}-h{size}-rj-no");
        let data = self.repeat(
            &Call {
                method: Method::GET,
                pacing: &self.pictures,
                urgent,
                ..self.call(&url)
            },
            |answer| answer.body(),
        )?;
        ensure!(
            data.starts_with(&[0xff, 0xd8, 0xff]) || data.starts_with(b"\x89PNG"),
            "Google Photos didn't send a picture"
        );
        Ok(data)
    }

    /// Where an original can be had for a while, and where its clip is, if it's a
    /// photo that has one.
    pub fn links(&self, key: &str) -> Result<(String, Option<String>)> {
        let details = inside(2, nothing())
            .message(3, &nothing())
            .message(5, &inside(1, nothing()).int(3, 0));
        let details = inside(1, inside(7, inside(2, nothing()))).message(5, &details);
        let request = inside(1, inside(1, text(1, key))).message(2, &details);
        let answer = self.ask(name::LINKS, &request)?;
        let answer = Fields::new(&answer)?;
        let kinds = answer.at(&[1, 5]).unwrap_or_default();
        // Of a photo, or else of a video.
        let original = kinds.text(&[2, 6]).or_else(|| kinds.text(&[3, 5]));
        let original = original.context("Google Photos doesn't give out the original")?;
        // There can be several. The app takes the one that's marked like this.
        let clip = kinds.all(5).find(|clip| clip.int(&[1]) == Some(1));
        let clip = clip.or_else(|| kinds.at(&[5]));
        let clip = clip.and_then(|clip| clip.text(&[2, 5]));
        Ok((original.to_owned(), clip.map(str::to_owned)))
    }

    /// Saves what's behind a link. Returns its size and checksum.
    pub fn fetch(
        &self,
        link: &str,
        file: &mut File,
        on_its_way: &OnItsWay,
    ) -> Result<(u64, [u8; 20])> {
        let send = || {
            let mut link = link.to_owned();
            for _ in 0..4 {
                check_link(&link)?;
                self.calls.wait(true, &self.stop)?;
                // The link is all it takes, so our token stays here.
                let none = Headers::default();
                let answer = http::send(Method::GET, &link, none, Body::Empty, &self.stop)?;
                if !matches!(answer.status(), 301 | 302 | 303 | 307 | 308) {
                    return Ok(answer);
                }
                let next = url::Url::parse(&link).and_then(|l| l.join(answer.header("location")));
                link = next.map_err(io::Error::other)?.into();
            }
            Err(io::Error::other("the download leads in circles"))
        };
        let save = |answer: Incoming| crate::receive::<Sha1>(answer, file, on_its_way);
        let (size, sum) = http::repeat(&self.stop, send, save, refusal)?;
        Ok((size, sum.finalize().into()))
    }

    fn call<'a>(&'a self, url: &'a str) -> Call<'a> {
        Call {
            method: match url.starts_with(PREVIEWS) {
                true => Method::GET,
                false => Method::POST,
            },
            url,
            body: Content::None,
            extra: &[],
            pacing: &self.calls,
            urgent: true,
        }
    }

    fn repeat<T>(&self, call: &Call, read: impl FnMut(Incoming) -> io::Result<T>) -> Result<T> {
        Ok(http::repeat(&self.stop, || self.once(call), read, refusal)?)
    }

    fn once(&self, call: &Call) -> io::Result<Incoming<'_>> {
        let send = |token: &str| self.send(call, token);
        self.session.with_token(&self.stop, send)
    }

    fn send(&self, call: &Call, token: &str) -> io::Result<Incoming<'_>> {
        let mut headers = Headers::default();
        let token = zeroize::Zeroizing::new(format!("Bearer {token}"));
        headers.add_secret("authorization", &token)?;
        headers.add("user-agent", phone::PHOTOS)?;
        headers.add("accept-language", "en_US")?;
        for (name, value) in call.extra {
            headers.add(name, value)?;
        }
        let body = match call.body {
            Content::None => Body::Empty,
            Content::Message(message) => Body::Protobuf(message.as_bytes()),
            Content::File(file) => Body::File(File::open(&file.path)?, file.size),
        };
        call.pacing.wait(call.urgent, &self.stop)?;
        let answer = http::send(call.method.clone(), call.url, headers, body, &self.stop)?;
        call.pacing.heed(&answer);
        Ok(answer)
    }
}

/// The app sends these along with every question.
const ASKING: [(&str, &str); 2] = [
    ("x-goog-ext-173412678-bin", "CgcIAhClARgC"),
    ("x-goog-ext-174067345-bin", "CgIIAg=="),
];

/// Which details the app wants to know about a new Live Photo. This is from
/// <https://github.com/xob0t/gotohp>.
const LIVE_DETAILS: &str = include_str!("live.txt").trim_ascii_end();

/// What the service says when it doesn't do something.
fn refusal(status: u16, body: &[u8]) -> HttpStatus {
    let detail = Fields::new(body).ok().and_then(|said| said.text(&[2]));
    HttpStatus {
        service: super::NAME,
        status,
        detail: detail.and_then(crate::tidy),
    }
}

/// Links lead to where Google keeps files.
fn check_link(link: &str) -> io::Result<()> {
    let ours = url::Url::parse(link).is_ok_and(|url| {
        let known = |host: &str| {
            [".googleusercontent.com", ".usercontent.google.com"]
                .iter()
                .any(|end| host.ends_with(end))
        };
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && url.host_str().is_some_and(known)
    });
    if ours {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "a download leads somewhere unexpected",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_for_the_list_say_where_to_start() {
        let read = |part: Part| part.request().unwrap();
        let first = read(Part::First { since: None });
        let fields = Fields::new(first.as_bytes()).unwrap();
        // It's there, but empty.
        assert_eq!(fields.bytes(&[1, 6]), Some(&[][..]));
        assert_eq!(fields.int(&[1, 7]), Some(2));
        assert!(!fields.has(&[1, 4]));
        let next = read(Part::Next {
            since: Some("s"),
            from: "f",
        });
        let fields = Fields::new(next.as_bytes()).unwrap();
        assert_eq!(fields.text(&[1, 4]), Some("f"));
        assert_eq!(fields.text(&[1, 6]), Some("s"));
        // Nothing in them belongs to whoever wrote them down.
        assert_eq!(fields.bytes(&[1, 20, 2]), Some(&[][..]));
        let details = BASE64_STANDARD.decode(LIVE_DETAILS).unwrap();
        assert!(Fields::new(&details).is_ok());
    }

    #[test]
    fn files_only_come_from_google() {
        for fine in [
            "https://lh3.googleusercontent.com/a=d",
            "https://photos.fife.usercontent.google.com/pw/x",
        ] {
            assert!(check_link(fine).is_ok());
        }
        for wrong in [
            "http://lh3.googleusercontent.com/a",
            "https://lh3.googleusercontent.com.evil.org/a",
            "https://evilgoogleusercontent.com/a",
            "https://me@lh3.googleusercontent.com/a",
            "https://lh3.googleusercontent.com:8443/a",
            "file:///etc/passwd",
            "",
        ] {
            assert!(check_link(wrong).is_err(), "{wrong}");
        }
    }
}
