//! Requests to Amazon Photos.

use crate::{
    OnItsWay, Stop,
    http::{self, Body, Headers, HttpStatus, Incoming},
    pacing::Pacing,
    session::Session,
};
use anyhow::{Context, Result, anyhow};
use md5::{Digest as _, Md5};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

const ROUTER: &str = "https://drive.amazonaws.com/drive/v1/account/endpoint";
/// Accounts of this store have their originals behind another address.
const OLD_STORE: &str = "AAHKV2X7AFYLW";
const PREVIEWS: &str = "https://thumbnails-photos.amazon.com";
/// The sites that Amazon Photos has services for, and what it calls their stores.
const SITES: [(&str, &str); 10] = [
    ("amazon.com", "ATVPDKIKX0DER"),
    ("amazon.ca", "A2EUQ1WTGCTBG2"),
    ("amazon.co.uk", "A1F83G8C2ARO7P"),
    ("amazon.de", "A1PA6795UKMFR9"),
    ("amazon.fr", "A13V1IB3VIYZZH"),
    ("amazon.it", "APJ6JRA9NG5V4"),
    ("amazon.es", "A1RKKUPIHCS9HS"),
    ("amazon.co.jp", "A1VC38T7YXB528"),
    ("amazon.com.au", "A39IBJ37TRP1C6"),
    ("amazon.cn", OLD_STORE),
];
/// What Amazon calls something that only holds what a link shows.
pub const SHARE: &str = "SHARED_COLLECTION";
/// Five questions a second is plenty for one person.
const CALL_GAP: Duration = Duration::from_millis(200);
/// Previews come from a service that's made for whole pages of them.
const PICTURE_GAP: Duration = Duration::from_millis(50);

pub struct Api {
    pub stop: Stop,
    pub session: Session,
    calls: Pacing,
    pictures: Pacing,
    bases: Mutex<Option<Arc<Bases>>>,
}

/// Where this account's services are.
struct Bases {
    metadata: String,
    previews: String,
    originals: Option<String>,
    uploads: Option<String>,
    store: String,
}

/// What to ask for, and how.
#[derive(Clone)]
struct Call<'a> {
    method: Method,
    url: &'a str,
    body: Content<'a>,
    accept: &'a str,
    pacing: &'a Pacing,
    urgent: bool,
}

#[derive(Clone, Copy)]
enum Content<'a> {
    None,
    Json(&'a str),
    File(&'a FileToSend<'a>),
}

/// A file on its way to the library.
pub struct FileToSend<'a> {
    pub path: &'a Path,
    pub size: u64,
    pub md5: [u8; 16],
}

impl Api {
    pub fn new(session: Session) -> Self {
        Self {
            stop: Stop::default(),
            session,
            calls: Pacing::new(CALL_GAP),
            pictures: Pacing::new(PICTURE_GAP),
            bases: Mutex::default(),
        }
    }

    /// Forgets everything about the account, because the next sign-in may be
    /// another one.
    pub fn reset(&self) {
        self.session.reset();
        *self.bases.lock().unwrap() = None;
    }

    fn bases(&self) -> Result<Arc<Bases>> {
        // Held meanwhile, so that several threads don't all ask.
        let mut bases = self.bases.lock().unwrap();
        if let Some(bases) = &*bases {
            return Ok(bases.clone());
        }
        let found: Value = serde_json::from_slice(&self.get(&self.call(ROUTER))?)?;
        let address = |name: &str| {
            let address = found[name].as_str().filter(|address| !address.is_empty());
            address.map(base_of).transpose()
        };
        let store = found["marketplaceAtSignup"].as_str().unwrap_or("unknown");
        let content = address("contentUrl")?;
        let originals = match store {
            OLD_STORE => content,
            _ => address("downloadServiceUrl")?.or(content),
        };
        let new = Arc::new(Bases {
            metadata: address("metadataUrl")?.context("Amazon Photos gave no address")?,
            previews: address("thumbnailServiceUrl")?.unwrap_or_else(|| PREVIEWS.into()),
            originals,
            uploads: address("uploadServiceUrl")?,
            store: store.to_owned(),
        });
        *bases = Some(new.clone());
        Ok(new)
    }

    fn call<'a>(&'a self, url: &'a str) -> Call<'a> {
        Call {
            method: Method::GET,
            url,
            body: Content::None,
            accept: "application/json",
            pacing: &self.calls,
            urgent: true,
        }
    }

    /// An address of the metadata service.
    fn metadata(&self, path: &[&str], query: &[(&str, &str)]) -> Result<url::Url> {
        let mut url = url::Url::parse(&self.bases()?.metadata)?;
        extend(&mut url, path)?;
        url.query_pairs_mut()
            .append_pair("resourceVersion", "V2")
            .append_pair("ContentType", "JSON")
            .extend_pairs(query);
        Ok(url)
    }

    /// Asks the metadata service something.
    pub fn ask(&self, path: &[&str], query: &[(&str, &str)], urgent: bool) -> Result<Value> {
        let url = self.metadata(path, query)?;
        let body = self.get(&Call {
            urgent,
            ..self.call(url.as_str())
        })?;
        parse(&body)
    }

    /// Tells the metadata service to do something that can be done again
    /// without making a difference.
    pub fn tell(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value> {
        let url = self.metadata(path, query)?;
        let body = body.map(|body| body.to_string());
        let answer = self.get(&Call {
            method,
            body: body.as_deref().map_or(Content::None, Content::Json),
            ..self.call(url.as_str())
        })?;
        parse(&answer)
    }

    /// Makes an album with nothing in it. Returns its ID.
    pub fn new_album(&self, name: &str) -> Result<String> {
        let url = self.metadata(&["nodes"], &[])?;
        let body = json!({"kind": "VISUAL_COLLECTION", "name": name}).to_string();
        let (status, answer) = self.do_once(&Call {
            method: Method::POST,
            body: Content::Json(&body),
            ..self.call(url.as_str())
        })?;
        let album = check(status, &answer)?;
        let id = album["id"].as_str().context("the new album has no ID")?;
        check_id(id)?;
        Ok(id.to_owned())
    }

    /// Where the user sees their library in a browser.
    pub fn site(&self) -> Result<String> {
        let bases = self.bases()?;
        let site = SITES.iter().find(|site| site.1 == bases.store);
        let (site, _) = site.unwrap_or(&SITES[0]);
        Ok(format!("https://www.{site}/photos"))
    }

    /// Makes what Amazon's own site puts photos in to share them. Nobody knows its
    /// address yet, and there's nothing in it. Returns its ID and that address.
    pub fn new_share(&self, name: &str) -> Result<(String, String)> {
        let post = |path: &str, body: Value| -> Result<Value> {
            let (url, body) = (self.metadata(&[path], &[])?, body.to_string());
            let (status, answer) = self.do_once(&Call {
                method: Method::POST,
                body: Content::Json(&body),
                ..self.call(url.as_str())
            })?;
            check(status, &answer)
        };
        let made = post("nodes", json!({"kind": SHARE, "name": name}))?;
        let id = made["id"].as_str().context("the new link has no ID")?;
        check_id(id)?;
        // Usually it says so right away.
        let share = match made["shareId"].as_str() {
            Some(share) => share.to_owned(),
            None => {
                let shared = post("shares", json!({"nodeId": id}))?;
                let share = shared["shareId"].as_str();
                share.context("the new link has no address")?.to_owned()
            }
        };
        check_id(&share)?;
        Ok((id.to_owned(), format!("{}/share/{share}", self.site()?)))
    }

    /// Adds a file to the library. Returns its ID, and whether it was there
    /// already.
    pub fn upload(
        &self,
        file: &FileToSend,
        name: &str,
        taken: Option<&str>,
    ) -> Result<(String, bool)> {
        let bases = self.bases()?;
        let base = bases.uploads.as_deref();
        let mut url = url::Url::parse(base.context("the account has no upload service")?)?;
        extend(&mut url, &["v2", "upload"])?;
        url.query_pairs_mut()
            .append_pair("name", name)
            .append_pair("fileSize", &file.size.to_string())
            .append_pair("conflictResolution", "RENAME")
            .extend_pairs(taken.map(|taken| ("contentDate", taken)));
        let (status, answer) = self.do_once(&Call {
            method: Method::POST,
            body: Content::File(file),
            ..self.call(url.as_str())
        })?;
        if status == 409 {
            let body: Value = serde_json::from_slice(&answer).unwrap_or_default();
            let there = body["errorDetails"]["conflictNodeIds"][0].as_str();
            if let ("DuplicatesConflictError", Some(id)) =
                (body["errorCode"].as_str().unwrap_or_default(), there)
            {
                check_id(id)?;
                return Ok((id.to_owned(), true));
            }
        }
        let node = check(status, &answer)?;
        let id = node["id"].as_str().context("the new photo has no ID")?;
        check_id(id)?;
        Ok((id.to_owned(), false))
    }

    /// Whose library this is.
    pub fn owner(&self) -> Result<String> {
        let query = [("filters", "isRoot:true"), ("limit", "1")];
        let found = self.ask(&["nodes"], &query, true)?;
        let root = &found["data"][0];
        let owner = root["ownerId"].as_str().filter(|_| root["isRoot"] == true);
        let owner = owner.context("Amazon Photos didn't say whose library this is")?;
        check_id(owner)?;
        Ok(owner.to_owned())
    }

    /// A JPEG that fits in a square of this size.
    pub fn picture(&self, id: &str, owner: &str, size: u32, urgent: bool) -> Result<Vec<u8>> {
        check_id(id)?;
        let mut url = url::Url::parse(&self.bases()?.previews)?;
        extend(&mut url, &["v1", "thumbnail", id])?;
        url.query_pairs_mut()
            .append_pair("viewBox", &format!("{size},{size}"))
            .append_pair("ownerId", owner);
        let data = self.get(&Call {
            accept: "image/*,*/*;q=0.5",
            pacing: &self.pictures,
            urgent,
            ..self.call(url.as_str())
        })?;
        anyhow::ensure!(
            data.starts_with(&[0xff, 0xd8, 0xff]) || data.starts_with(b"\x89PNG"),
            "Amazon Photos didn't send a picture"
        );
        Ok(data)
    }

    /// Writes an original to a file. Returns its size and MD5.
    pub fn original(
        &self,
        id: &str,
        owner: &str,
        file: &mut File,
        on_its_way: &OnItsWay,
    ) -> Result<(u64, [u8; 16])> {
        check_id(id)?;
        let bases = self.bases()?;
        let base = bases.originals.as_deref();
        let mut url = url::Url::parse(base.context("the account has no download service")?)?;
        if bases.store == OLD_STORE {
            extend(&mut url, &["nodes", id, "content"])?;
        } else {
            extend(&mut url, &["v2", "download", "signed", id])?;
            url.query_pairs_mut().append_pair("ownerId", owner);
        }
        let mut write = |answer: Incoming| -> io::Result<(u64, [u8; 16])> {
            let (size, sum) = crate::receive::<Md5>(answer, file, on_its_way)?;
            Ok((size, sum.finalize().into()))
        };
        let call = Call {
            accept: "*/*",
            ..self.call(url.as_str())
        };
        self.repeat(&call, |answer| {
            if answer.status() != 302 {
                return Ok(Ok(write(answer)?));
            }
            // The file itself is in storage, which mustn't get our token.
            let mut target = url::Url::parse(url.as_str())
                .and_then(|url| url.join(answer.header("location")))
                .map_err(io::Error::other)?;
            for _ in 0..8 {
                check_storage(&target)?;
                self.calls.wait(true, &self.stop)?;
                let none = Headers::default();
                let get = Method::GET;
                let answer = http::send(get, target.as_str(), none, Body::Empty, &self.stop)?;
                match answer.status() {
                    200 => return Ok(Ok(write(answer)?)),
                    302 | 307 => {
                        let next = target.join(answer.header("location"));
                        target = next.map_err(io::Error::other)?;
                    }
                    // The link has run out, perhaps. The next one is new.
                    401 | 403 | 408 | 429 | 500..=599 => {
                        return Err(io::Error::from(io::ErrorKind::ConnectionAborted));
                    }
                    status => return Ok(Err(anyhow!("storage answered with HTTP {status}"))),
                }
            }
            Ok(Err(anyhow!("storage sent us in circles")))
        })?
    }

    /// Asks for what has changed since a checkpoint, and reads the answer while
    /// it comes in.
    pub fn changes<T>(
        &self,
        checkpoint: Option<&str>,
        read: impl FnOnce(&mut dyn Read) -> Result<T>,
    ) -> Result<T> {
        let mut body = serde_json::json!({
            "resourceVersion": "V2", "chunkSize": 2000, "includePurged": "true"
        });
        if let Some(checkpoint) = checkpoint {
            body["checkpoint"] = checkpoint.into();
        }
        let body = body.to_string();
        let url = format!("{}/changes?resourceVersion=V2", self.bases()?.metadata);
        let mut read = Some(read);
        let call = Call {
            method: Method::POST,
            body: Content::Json(&body),
            urgent: false,
            ..self.call(&url)
        };
        let answer = self.once(&call)?;
        let status = answer.status();
        let read = read.take().filter(|_| status == 200);
        match read {
            Some(read) => read(&mut { answer }),
            None => Err(io::Error::other(refusal(status, &[])).into()),
        }
    }

    fn get(&self, call: &Call) -> Result<Vec<u8>> {
        self.repeat(call, |answer| answer.body())
    }

    /// Sends a request until it works, unless there's no point.
    fn repeat<T>(&self, call: &Call, read: impl FnMut(Incoming) -> io::Result<T>) -> Result<T> {
        Ok(http::repeat(&self.stop, || self.once(call), read, refusal)?)
    }

    /// Sends a request that would make another photo or album each time.
    fn do_once(&self, call: &Call) -> Result<(u16, Vec<u8>)> {
        Ok(http::do_once(&self.stop, || self.once(call))?)
    }

    fn once(&self, call: &Call) -> io::Result<Incoming<'_>> {
        let send = |token: &str| self.send(call, token);
        self.session.with_token(&self.stop, send)
    }

    fn send(&self, call: &Call, token: &str) -> io::Result<Incoming<'_>> {
        check_service(call.url)?;
        let mut headers = Headers::default();
        headers.add_secret("x-amz-access-token", token)?;
        headers.add("accept", call.accept)?;
        let body = match call.body {
            Content::None => Body::Empty,
            Content::Json(text) => Body::Json(text),
            Content::File(file) => {
                headers.add("x-amzn-file-md5", &hex(&file.md5))?;
                Body::File(File::open(file.path)?, file.size)
            }
        };
        if call.url.contains("/changes?") {
            headers.add("accept-encoding", "gzip")?;
        }
        call.pacing.wait(call.urgent, &self.stop)?;
        let answer = http::send(call.method.clone(), call.url, headers, body, &self.stop)?;
        call.pacing.heed(&answer);
        Ok(answer)
    }
}

fn extend(url: &mut url::Url, path: &[&str]) -> Result<()> {
    url.path_segments_mut()
        .map_err(|_| anyhow!("invalid service address"))?
        .pop_if_empty()
        .extend(path);
    Ok(())
}

fn parse(body: &[u8]) -> Result<Value> {
    if body.trim_ascii().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(body).context("Amazon Photos gave an unexpected answer")
}

/// What the service says when it doesn't do something.
fn refusal(status: u16, body: &[u8]) -> HttpStatus {
    let detail = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        let text = |names: [&str; 2]| names.iter().find_map(|n| v.get(n)?.as_str());
        let parts = [text(["errorCode", "code"]), text(["message", "Message"])];
        let parts: Vec<&str> = parts.into_iter().flatten().collect();
        let line = parts.join(": ");
        let line: String = line.chars().filter(|c| !c.is_control()).take(200).collect();
        (!line.is_empty()).then_some(line)
    });
    HttpStatus {
        service: super::NAME,
        status,
        detail,
    }
}

/// An answer to something that was only asked once.
fn check(status: u16, body: &[u8]) -> Result<Value> {
    match status {
        200..=299 => parse(body),
        _ => Err(io::Error::other(refusal(status, body)).into()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

/// IDs become parts of addresses, so they must be nothing else.
pub fn check_id(id: &str) -> io::Result<()> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    if id.is_empty() || id == "." || id == ".." || !id.bytes().all(plain) {
        return Err(invalid("Amazon Photos gave an unexpected ID"));
    }
    Ok(())
}

/// Whether a host belongs to Amazon Photos.
fn is_service(host: &str) -> bool {
    let ours = |prefix: &str| {
        let region = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        prefix == "drive"
            || prefix.ends_with(".drive")
            || prefix
                .strip_prefix("cdws.")
                .is_some_and(|r| !r.is_empty() && r.bytes().all(region))
    };
    let known = [".amazonaws.com", ".amazonaws.com.cn"];
    if known
        .iter()
        .any(|end| host.strip_suffix(end).is_some_and(ours))
    {
        return true;
    }
    let services = ["download-photos", "thumbnails-photos", "upload-photos"];
    host.split_once('.').is_some_and(|(service, site)| {
        services.contains(&service) && SITES.iter().any(|known| known.0 == site)
    })
}

/// Whether an address leads to where the service keeps files.
fn is_storage(host: &str) -> bool {
    let known = [".amazonaws.com", ".amazonaws.com.cn"];
    let Some(prefix) = known.iter().find_map(|end| host.strip_suffix(end)) else {
        return false;
    };
    let mut parts = prefix.rsplit('.');
    let (last, before) = (parts.next().unwrap_or(""), parts.next());
    last == "s3"
        || last.starts_with("s3-")
        || before == Some("s3")
        || before == Some("dualstack") && parts.next() == Some("s3")
}

fn is_plain(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
}

/// The token goes to Amazon Photos and nowhere else.
fn check_service(address: &str) -> io::Result<()> {
    let url = url::Url::parse(address).map_err(|_| invalid("invalid address"))?;
    if is_plain(&url) && url.host_str().is_some_and(is_service) {
        return Ok(());
    }
    Err(invalid("not an address of Amazon Photos"))
}

fn check_storage(url: &url::Url) -> io::Result<()> {
    if is_plain(url) && url.host_str().is_some_and(is_storage) {
        return Ok(());
    }
    Err(invalid("a download leads somewhere unexpected"))
}

/// Checks an address that the service gave us, without the slash at its end.
fn base_of(address: &str) -> Result<String> {
    check_service(address).context("Amazon Photos gave an unexpected address")?;
    Ok(address.trim_end_matches('/').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_token_only_goes_to_amazon_photos() {
        for good in [
            ROUTER,
            "https://cdws.us-east-1.amazonaws.com/drive/v1/nodes?x=1",
            "https://content-na.drive.amazonaws.com/cdproxy",
            "https://download-photos.amazon.co.uk/v2/x",
            "https://thumbnails-photos.amazon.com/v1/thumbnail/x",
            "https://upload-photos.amazon.de/v2/upload?name=x",
        ] {
            assert!(check_service(good).is_ok(), "{good}");
        }
        for bad in [
            "http://drive.amazonaws.com/",
            "https://drive.amazonaws.com.example.org/",
            "https://cdws.a.b.amazonaws.com/",
            "https://bucket.s3.amazonaws.com/x",
            "https://download-photos.example.org/",
            "https://user@drive.amazonaws.com/",
            "https://drive.amazonaws.com:8443/",
            "https://www.amazon.com/",
        ] {
            assert!(check_service(bad).is_err(), "{bad}");
        }
        let storage = |url: &str| check_storage(&url::Url::parse(url).unwrap()).is_ok();
        assert!(storage("https://b.s3.us-east-1.amazonaws.com/x?sig=1"));
        assert!(storage("https://s3-us-west-2.amazonaws.com/b/x"));
        assert!(storage("https://b.s3.dualstack.eu-west-1.amazonaws.com/x"));
        assert!(!storage("https://s3.example.org/x"));
        assert!(!storage("https://ec2.us-east-1.amazonaws.com/x"));
    }

    #[test]
    fn ids_cannot_change_an_address() {
        assert!(check_id("aB3-_.x").is_ok());
        for bad in ["", ".", "..", "a/b", "a?b", "a b", "é"] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }
}
