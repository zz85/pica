//! Requests to iCloud, as its web page makes them.

use super::{
    records::{LINKED, LISTED, Link},
    sign_in::{self, Account, BROWSER, HOME, LOCKED},
};
use crate::{
    OnItsWay, Stop,
    http::{self, Body, Headers, HttpStatus, Incoming},
    pacing::Pacing,
    session::{Session, SignInError, is_refusal, is_sign_in_error},
};
use anyhow::{Context, Result, bail, ensure};
use reqwest::Method;
use serde_json::{Value, json};
use sha1::Sha1;
use std::{
    fs::File,
    io,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, UNIX_EPOCH},
};
use url::Url;

const DATABASE: &str = "database/1/com.apple.photos.cloud/production";
/// Where the files are. Links there work without a sign-in.
const CONTENT: &str = "icloud-content.com";
/// The user's own library.
pub const OWN: &str = "PrimarySync";
/// Libraries that several people share are called this, and a number.
const SHARED: &str = "SharedSync-";
const CALL_GAP: Duration = Duration::from_millis(50);
/// As many records as iCloud gives at once.
const PAGE: usize = 200;
/// The most that it takes in one go.
const MAX_UPLOAD: u64 = 4 << 30;

/// A library: the user's, or one that they share with others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    /// Who made it, if that's somebody else.
    pub owner: Option<String>,
}

impl Zone {
    pub fn own() -> Self {
        Self {
            name: OWN.into(),
            owner: None,
        }
    }

    fn id(&self) -> Value {
        match &self.owner {
            Some(owner) => json!({"zoneName": self.name, "ownerRecordName": owner}),
            None => json!({"zoneName": self.name}),
        }
    }

    /// The part of iCloud that it's in.
    fn part(&self) -> &'static str {
        match self.owner {
            Some(_) => "shared",
            None => "private",
        }
    }
}

/// What has changed in a library.
pub struct Page {
    pub records: Vec<Value>,
    /// Where to go on from.
    pub token: String,
    pub more: bool,
}

/// iCloud doesn't know where a list was any more.
#[derive(Debug)]
pub struct Forgotten;

impl std::fmt::Display for Forgotten {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("iCloud wants to start the list over")
    }
}

impl std::error::Error for Forgotten {}

pub struct Api {
    pub stop: Stop,
    pub session: Session,
    account: Arc<Mutex<Option<Account>>>,
    calls: Pacing,
}

impl Api {
    pub fn new(session: Session, account: Arc<Mutex<Option<Account>>>) -> Self {
        Self {
            stop: Stop::default(),
            session,
            account,
            calls: Pacing::new(CALL_GAP),
        }
    }

    /// Whose library it is, once something was asked.
    pub fn account(&self) -> io::Result<Account> {
        let account = self.account.lock().unwrap().clone();
        account.ok_or_else(|| io::Error::other("nobody is signed in"))
    }

    /// Asks the database about something. It can be asked again if it doesn't answer.
    fn ask(&self, part: &str, what: &str, body: &Value, urgent: bool) -> Result<Value> {
        let body = body.to_string();
        let once = || {
            self.calls.wait(urgent, &self.stop)?;
            let answer = self.session.with_token(&self.stop, |cookies| {
                let account = self.account()?;
                if account.is_protected && !sign_in::is_unlocked(cookies) {
                    return Err(locked());
                }
                let mut url = self.address(&account.database, &[DATABASE, part, what])?;
                let more = [("getCurrentSyncToken", "true"), ("remapEnums", "true")];
                url.query_pairs_mut().extend_pairs(more);
                let headers = sign_in::headers(cookies)?;
                let post = Method::POST;
                http::send(post, url.as_str(), headers, Body::Text(&body), &self.stop)
            })?;
            self.check(answer)
        };
        let answer = http::repeat(
            &self.stop,
            once,
            |answer| answer.body(),
            |status, body| self.refusal(status, body),
        );
        let answer = match answer {
            Err(error)
                if http::http_status(&error) == Some(403) && self.account()?.is_protected =>
            {
                Err(locked())
            }
            answer => answer,
        }?;
        serde_json::from_slice(&answer).context("iCloud's answer makes no sense")
    }

    /// Slows down if the answer says so, and tells when only the user can help.
    fn check<'a>(&self, answer: Incoming<'a>) -> io::Result<Incoming<'a>> {
        self.calls.heed(&answer);
        match answer.status() {
            // It's new, and still isn't good enough.
            status if is_refusal(status) => Err(self.session.end()),
            423 => Err(locked()),
            _ => Ok(answer),
        }
    }

    fn refusal(&self, status: u16, body: &[u8]) -> HttpStatus {
        let answer: Value = serde_json::from_slice(body).unwrap_or_default();
        let code = answer["serverErrorCode"].as_str();
        if let Some(seconds) = answer["retryAfter"].as_f64() {
            let wait = Duration::from_secs_f64(seconds.clamp(0.0, 180.0));
            self.calls.defer(wait);
        }
        HttpStatus {
            service: super::NAME,
            status: match code {
                Some(code) if is_busy(code) => 503,
                Some("ACCESS_DENIED") => 403,
                _ => status,
            },
            detail: code.and_then(crate::session::code),
        }
    }

    /// An address with what every request says about who asks.
    fn address(&self, base: &str, path: &[&str]) -> io::Result<Url> {
        let account = self.account()?;
        let url = format!("{base}/{}", path.join("/"));
        let mut url = Url::parse(&url).map_err(io::Error::other)?;
        let mut query = url.query_pairs_mut();
        query.extend_pairs(sign_in::common(&account.client));
        query.append_pair("dsid", &account.number);
        drop(query);
        Ok(url)
    }

    /// The user's library, and those that are shared with them. Also whether that's
    /// certain to be all.
    pub fn zones(&self) -> Result<(Vec<Zone>, bool)> {
        let own = self.ask("private", "changes/database", &json!({}), false)?;
        let mut zones = Vec::new();
        for zone in listed(&own)? {
            let name = zone["zoneID"]["zoneName"].as_str().unwrap_or_default();
            if zone["deleted"] != true && (name == OWN || name.starts_with(SHARED)) {
                zones.push(Zone {
                    name: name.to_owned(),
                    owner: None,
                });
            }
        }
        // It's the one that matters, so it comes first.
        zones.sort_by_key(|zone| zone.name != OWN);
        ensure!(
            zones.first().is_some_and(|zone| zone.name == OWN),
            "iCloud Photos isn't turned on for this account"
        );
        // Not everybody has this, and the rest works without.
        let others = self.ask("shared", "changes/database", &json!({}), false);
        let others = match others.and_then(|others| listed(&others)) {
            Ok(others) => others,
            Err(error) if is_over(&error) => return Err(error),
            Err(_) => return Ok((zones, false)),
        };
        for zone in others {
            let (name, owner) = (
                &zone["zoneID"]["zoneName"],
                &zone["zoneID"]["ownerRecordName"],
            );
            let (Some(name), Some(owner)) = (name.as_str(), owner.as_str()) else {
                continue;
            };
            let is_new = zones.iter().all(|known| known.name != name);
            if zone["deleted"] != true && name.starts_with(SHARED) && is_new {
                zones.push(Zone {
                    name: name.to_owned(),
                    owner: Some(owner.to_owned()),
                });
            }
        }
        Ok((zones, true))
    }

    /// What's different since a token, or everything there is.
    pub fn changes(&self, zone: &Zone, since: Option<&str>) -> Result<Page> {
        let mut wanted = json!({"zoneID": zone.id(), "resultsLimit": PAGE, "desiredKeys": LISTED});
        if let Some(since) = since {
            wanted["syncToken"] = since.into();
        }
        let body = json!({"zones": [wanted]});
        let mut answer = self.ask(zone.part(), "changes/zone", &body, false)?;
        let mut answer = answer["zones"][0].take();
        match answer["serverErrorCode"].as_str() {
            None => {}
            Some("BAD_REQUEST") if since.is_some() => bail!(Forgotten),
            Some("ACCESS_DENIED") if self.account()?.is_protected => bail!(locked()),
            Some(code) => bail!(self.zone_trouble(code)),
        }
        let token = answer["syncToken"].as_str();
        let token = token.filter(|token| !token.is_empty());
        Ok(Page {
            token: token
                .context("iCloud didn't say where its list ends")?
                .to_owned(),
            more: answer["moreComing"] == true,
            records: match answer["records"].take() {
                Value::Array(records) => records,
                _ => bail!("iCloud's list makes no sense"),
            },
        })
    }

    fn zone_trouble(&self, code: &str) -> io::Error {
        io::Error::other(HttpStatus {
            service: super::NAME,
            status: if is_busy(code) { 503 } else { 400 },
            detail: crate::session::code(code),
        })
    }

    /// Photos in the order they were taken, the newest first, from this one on.
    pub fn newest(&self, zone: &Zone, from: usize) -> Result<Vec<Value>> {
        let filter = |name: &str, kind: &str, value: Value| {
            json!({"fieldName": name, "comparator": "EQUALS",
                "fieldValue": {"type": kind, "value": value}})
        };
        let filters = [
            filter("startRank", "INT64", json!(from)),
            filter("direction", "STRING", json!("ASCENDING")),
        ];
        let kind = "CPLAssetAndMasterByAssetDateWithoutHiddenOrDeleted";
        let body = json!({
            "query": {"recordType": kind, "filterBy": filters},
            "resultsLimit": PAGE,
            "desiredKeys": LISTED,
            "zoneID": zone.id(),
        });
        records(self.ask(zone.part(), "records/query", &body, false)?)
    }

    /// Records by their names, without those that aren't there any more.
    fn look_up(
        &self,
        zone: &Zone,
        names: &[&str],
        keys: &[&str],
        urgent: bool,
    ) -> Result<Vec<Value>> {
        ensure!(names.len() <= PAGE, "too many at once");
        let names: Vec<Value> = names
            .iter()
            .map(|name| json!({"recordName": name}))
            .collect();
        let body = json!({"records": names, "zoneID": zone.id(), "desiredKeys": keys});
        let mut found = records(self.ask(zone.part(), "records/lookup", &body, urgent)?)?;
        found.retain(|record| record["serverErrorCode"].is_null() && record["deleted"] != true);
        Ok(found)
    }

    /// The same, with links to what's in them.
    pub fn links(&self, zone: &Zone, names: &[&str], urgent: bool) -> Result<Vec<Value>> {
        self.look_up(zone, names, LINKED, urgent)
    }

    /// The versions of these records, by their names. Changing one takes the latest.
    pub fn versions(&self, names: &[&str]) -> Result<Vec<Value>> {
        self.look_up(
            &Zone::own(),
            names,
            &["isFavorite", "isHidden", "isDeleted"],
            true,
        )
    }

    /// Changes several records of the user's own library, or none. Returns what iCloud
    /// says about each.
    pub fn modify(&self, operations: &[Value]) -> Result<Vec<Value>> {
        let body = json!({"operations": operations, "zoneID": Zone::own().id(), "atomic": true});
        records(self.ask("private", "records/modify", &body, true)?)
    }

    /// Fetches a file, which has to have the size that iCloud says. Nobody there is told
    /// who asks: the link is all it takes.
    pub fn fetch(&self, link: &Link, file: &mut File, on_its_way: &OnItsWay) -> Result<()> {
        let mut save = |answer: Incoming<'_>| crate::receive::<Sha1>(answer, file, on_its_way);
        let (size, _) = self.follow(link, &mut save)?;
        ensure!(size == link.size, "it arrived damaged");
        Ok(())
    }

    pub fn picture(&self, link: &Link) -> Result<Vec<u8>> {
        self.follow(link, &mut |answer| answer.body())
    }

    fn follow<T>(&self, link: &Link, read: &mut dyn FnMut(Incoming) -> io::Result<T>) -> Result<T> {
        // A browser would put a file's name there.
        let address = link.address.replace("${f}", "photo");
        ensure!(
            sign_in::ours(&address, CONTENT).is_some(),
            "unexpected link"
        );
        let get = || {
            http::send(
                Method::GET,
                &address,
                Headers::default(),
                Body::Empty,
                &self.stop,
            )
        };
        Ok(http::repeat(&self.stop, get, read, refused_link)?)
    }

    /// Adds a file to the user's library. Returns the photo's name, and whether it was
    /// there before.
    pub fn upload(
        &self,
        path: &Path,
        name: &str,
        zone: &jiff::tz::TimeZone,
    ) -> Result<(String, bool)> {
        let file = std::fs::metadata(path)?;
        ensure!(
            file.len() <= MAX_UPLOAD,
            "iCloud Photos takes files of up to 4 GB here"
        );
        let client = sign_in::uuid()?;
        let wanted = json!({"zoneName": OWN, "assets": {&client: file.len()}});
        let place = self.tell_uploads("createUploadUrl", &wanted)?;
        let place = place["uploadUrls"][&client].as_str();
        let place = place.context("iCloud has no place for the file")?;
        let is_fine = ["icloud.com", CONTENT].map(|domain| sign_in::ours(place, domain));
        ensure!(is_fine.iter().any(Option::is_some), "unexpected link");

        let send = || {
            let mut headers = Headers::default();
            headers.add("user-agent", BROWSER)?;
            headers.add("origin", HOME)?;
            let body = Body::File(File::open(path)?, file.len());
            http::send(Method::POST, place, headers, body, &self.stop)
        };
        let (status, answer) = http::do_once(&self.stop, send)?;
        if !matches!(status, 200..=299) {
            bail!(io::Error::other(refused_link(status, &answer)));
        }
        let mut receipt: Value = serde_json::from_slice(&answer).context("unexpected answer")?;
        let changed = file.modified()?;
        let changed = changed.duration_since(UNIX_EPOCH).unwrap_or_default();
        // In minutes, and the other way round than most.
        let behind = -zone.to_offset(jiff::Timestamp::now()).seconds() / 60;
        let entry = json!({
            "fileName": name,
            "lastModDate": changed.as_millis() as u64,
            "timeZoneOffset": behind,
            "singleFileUploadRequest": receipt["singleFile"].take(),
        });
        let wanted = json!({
            "zoneName": OWN,
            "files": [entry],
            "localTimeZoneId": zone.iana_name().unwrap_or("UTC"),
            "importGroup": client,
        });
        let answer = self.tell_uploads("putAsset", &wanted)?;
        let answer = &answer[0];
        let status = answer["response"]["status"].as_u64().unwrap_or(200);
        let was_there = status == 409;
        ensure!(
            was_there || status < 400,
            "iCloud Photos didn't take it ({status})"
        );
        let asset = answer["cplAsset"]
            .as_str()
            .context("iCloud didn't say what it's called")?;
        Ok((asset.to_owned(), was_there))
    }

    /// Asks the part of iCloud that takes files. Not again, unless it did nothing.
    fn tell_uploads(&self, what: &str, body: &Value) -> Result<Value> {
        let body = body.to_string();
        let send = || {
            self.calls.wait(true, &self.stop)?;
            let answer = self.session.with_token(&self.stop, |cookies| {
                let account = self.account()?;
                let base = account.uploads.as_deref();
                let base = base.ok_or_else(|| io::Error::other("iCloud takes no photos"))?;
                let url = self.address(base, &["photosupload", what])?;
                let headers = sign_in::headers(cookies)?;
                let post = Method::POST;
                http::send(post, url.as_str(), headers, Body::Json(&body), &self.stop)
            })?;
            self.check(answer)
        };
        let (status, answer) = http::do_once(&self.stop, send)?;
        if !matches!(status, 200..=299) {
            bail!(io::Error::other(self.refusal(status, &answer)));
        }
        serde_json::from_slice(&answer).context("iCloud's answer makes no sense")
    }
}

/// What iCloud says when it's only busy.
fn is_busy(code: &str) -> bool {
    matches!(
        code,
        "THROTTLED" | "TRY_AGAIN_LATER" | "RETRY_LATER" | "ZONE_BUSY" | "INTERNAL_ERROR"
    )
}

fn locked() -> io::Error {
    SignInError(LOCKED.into()).into()
}

/// Whether nothing works any more.
fn is_over(error: &anyhow::Error) -> bool {
    let io = error.downcast_ref::<io::Error>();
    io.is_some_and(|e| is_sign_in_error(e) || e.kind() == io::ErrorKind::Interrupted)
}

/// Whether the user has to allow it on one of their devices.
pub fn is_locked(error: &anyhow::Error) -> bool {
    is_over(error) && error.to_string() == LOCKED
}

/// Never says which link.
fn refused_link(status: u16, _body: &[u8]) -> HttpStatus {
    HttpStatus {
        service: super::NAME,
        status,
        detail: None,
    }
}

fn listed(answer: &Value) -> Result<Vec<Value>> {
    let zones = answer["zones"].as_array();
    Ok(zones.context("iCloud has no libraries")?.clone())
}

fn records(mut answer: Value) -> Result<Vec<Value>> {
    match answer["records"].take() {
        Value::Array(records) => Ok(records),
        _ => bail!("iCloud's answer makes no sense"),
    }
}
