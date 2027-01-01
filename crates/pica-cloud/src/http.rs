//! The HTTPS client for every service. It never follows a redirect or keeps a
//! cookie, and its errors leave out the address, because a signed link is a
//! secret.
//!
//! `HTTPS_PROXY`, `NO_PROXY` and `SSL_CERT_FILE` work as they do elsewhere.

use crate::Stop;
use bytes::{Buf, Bytes};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::{
    fmt,
    fs::File,
    future::Future,
    io::{self, Read, Take},
    pin::pin,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const USER_AGENT: &str = "photo-browser/1";
const CONNECT: Duration = Duration::from_secs(20);
/// How long a transfer may go without receiving anything.
const STALL: Duration = Duration::from_secs(60);
/// How often a waiting transfer checks whether it should stop.
const STEP: Duration = Duration::from_millis(250);
/// How often a request is sent before giving up.
const ATTEMPTS: u32 = 5;
const MAX_BODY: usize = 256 << 20;
/// Files are read in pieces of this size while they're sent.
const PIECE: usize = 256 << 10;

struct Network {
    runtime: tokio::runtime::Runtime,
    client: reqwest::Client,
}

static NETWORK: LazyLock<Result<Network, String>> =
    LazyLock::new(|| Network::new().map_err(|e| e.to_string()));

impl Network {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let mut client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            // Callers decide what is safe to repeat.
            .retry(reqwest::retry::never())
            .connect_timeout(CONNECT)
            .pool_idle_timeout(Duration::from_secs(20));
        if let Some(path) = std::env::var_os("SSL_CERT_FILE") {
            let certificates = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|pem| {
                    reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| e.to_string())
                })
                .map_err(|e| format!("could not read SSL_CERT_FILE: {e}"))?;
            client = client.tls_certs_only(certificates);
        }
        Ok(Self {
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("photos-network")
                .enable_all()
                .build()?,
            client: client.build()?,
        })
    }
}

fn network() -> io::Result<&'static Network> {
    NETWORK
        .as_ref()
        .map_err(|e| io::Error::other(format!("could not start networking: {e}")))
}

/// Waits for a network step. `sent` grows while a file is on its way.
fn wait<T>(future: impl Future<Output = T>, stop: &Stop, sent: &AtomicU64) -> io::Result<T> {
    network()?.runtime.block_on(async {
        let mut future = pin!(future);
        let mut waited = Duration::ZERO;
        let mut before = 0;
        loop {
            if let Ok(done) = tokio::time::timeout(STEP, &mut future).await {
                return Ok(done);
            }
            waited += STEP;
            let now = sent.load(Ordering::Relaxed);
            if now != std::mem::replace(&mut before, now) {
                waited = Duration::ZERO;
            }
            if stop.is_stopped() {
                return Err(stopped());
            }
            if waited >= STALL {
                return Err(broken("the server stopped responding"));
            }
        }
    })
}

pub fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "stopped")
}

/// A connection problem, which may not happen again.
fn broken(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, why)
}

fn failure(error: reqwest::Error) -> io::Error {
    if error.is_builder() {
        return io::Error::other("the request could not be built");
    }
    if !error.is_connect() {
        return broken("the connection was interrupted");
    }
    let mut cause = std::error::Error::source(&error);
    while let Some(e) = cause {
        // The TLS layer reports a rejected certificate this way. Repeating wouldn't help.
        if e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::InvalidData)
        {
            return io::Error::other("the server's certificate could not be verified");
        }
        cause = e.source();
    }
    broken("could not connect")
}

#[derive(Default)]
pub struct Headers(HeaderMap);

impl Headers {
    pub fn add(&mut self, name: &'static str, value: &str) -> io::Result<()> {
        self.insert(name, value, false)
    }

    /// Kept out of the client's own debug output.
    pub fn add_secret(&mut self, name: &'static str, value: &str) -> io::Result<()> {
        self.insert(name, value, true)
    }

    fn insert(&mut self, name: &'static str, value: &str, secret: bool) -> io::Result<()> {
        let mut value = HeaderValue::from_str(value).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid value for the {name} header"),
            )
        })?;
        value.set_sensitive(secret);
        self.0.insert(HeaderName::from_static(name), value);
        Ok(())
    }
}

pub enum Body<'a> {
    Empty,
    Json(&'a str),
    Text(&'a str),
    Form(&'a str),
    Protobuf(&'a [u8]),
    /// So many bytes of a file.
    File(File, u64),
}

/// Reads a file while it's being sent, so that it's never in memory as a whole.
fn stream(file: Take<File>, sent: Arc<AtomicU64>) -> reqwest::Body {
    let next = |(mut file, sent): (Take<File>, Arc<AtomicU64>)| async move {
        let mut piece = vec![0; PIECE];
        let read = tokio::task::block_in_place(|| file.read(&mut piece));
        match read {
            Ok(0) => None,
            Ok(count) => {
                piece.truncate(count);
                sent.fetch_add(count as u64, Ordering::Relaxed);
                Some((Ok(Bytes::from(piece)), (file, sent)))
            }
            Err(error) => Some((Err(error), (file, sent))),
        }
    };
    reqwest::Body::wrap_stream(futures_util::stream::unfold((file, sent), next))
}

/// Sends one request and waits for its status and headers.
pub fn send<'a>(
    method: reqwest::Method,
    url: &str,
    mut headers: Headers,
    body: Body,
    stop: &'a Stop,
) -> io::Result<Incoming<'a>> {
    let sent = Arc::new(AtomicU64::new(0));
    let (body, kind) = match body {
        Body::Empty => (None, None),
        Body::Json(text) => (Some(text.to_owned().into()), Some("application/json")),
        Body::Text(text) => {
            let kind = "text/plain;charset=UTF-8";
            (Some(text.to_owned().into()), Some(kind))
        }
        Body::Form(text) => {
            let kind = "application/x-www-form-urlencoded";
            (Some(text.to_owned().into()), Some(kind))
        }
        Body::Protobuf(data) => {
            let kind = "application/x-protobuf";
            (Some(data.to_owned().into()), Some(kind))
        }
        Body::File(file, size) => {
            headers.add("content-length", &size.to_string())?;
            let body = stream(file.take(size), sent.clone());
            (Some(body), Some("application/octet-stream"))
        }
    };
    if let Some(kind) = kind {
        headers.add("content-type", kind)?;
    }
    let mut request = network()?.client.request(method, url).headers(headers.0);
    if let Some(body) = body {
        request = request.body::<reqwest::Body>(body);
    }
    let response = wait(request.send(), stop, &sent)?.map_err(failure)?;
    Ok(Incoming {
        response,
        stop,
        chunk: Bytes::new(),
    })
}

/// A response whose body hasn't been read yet.
pub struct Incoming<'a> {
    response: reqwest::Response,
    stop: &'a Stop,
    chunk: Bytes,
}

impl Incoming<'_> {
    pub fn status(&self) -> u16 {
        self.response.status().as_u16()
    }

    /// A header's text, or nothing if it is missing.
    pub fn header(&self, name: &str) -> &str {
        let value = self.response.headers().get(name);
        value.and_then(|v| v.to_str().ok()).unwrap_or_default()
    }

    /// What every header with this name says.
    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        let values = self.response.headers().get_all(name).into_iter();
        values.filter_map(|value| value.to_str().ok())
    }

    /// The next part of the body. Empty at the end.
    fn next(&mut self) -> io::Result<Bytes> {
        let next = wait(self.response.chunk(), self.stop, &AtomicU64::new(0))?;
        let next = next.map_err(failure)?;
        Ok(next.unwrap_or_default())
    }

    pub fn body(mut self) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        loop {
            let chunk = self.next()?;
            if chunk.is_empty() {
                return Ok(body);
            }
            if body.len() + chunk.len() > MAX_BODY {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "the response is too large",
                ));
            }
            body.extend_from_slice(&chunk);
        }
    }
}

impl Read for Incoming<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.chunk.is_empty() {
            self.chunk = self.next()?;
        }
        let n = buffer.len().min(self.chunk.len());
        self.chunk.copy_to_slice(&mut buffer[..n]);
        Ok(n)
    }
}

/// A service said that it didn't do something.
#[derive(Debug)]
pub struct HttpStatus {
    /// Who said so.
    pub service: &'static str,
    pub status: u16,
    /// Why, in a few words.
    pub detail: Option<String>,
}

impl fmt::Display for HttpStatus {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} answered with HTTP {}", self.service, self.status)?;
        match &self.detail {
            Some(detail) => write!(f, ": {detail}"),
            None => Ok(()),
        }
    }
}

impl std::error::Error for HttpStatus {}

pub fn http_status(error: &io::Error) -> Option<u16> {
    Some(error.get_ref()?.downcast_ref::<HttpStatus>()?.status)
}

/// Sends a request until it works, unless there's no point.
pub fn repeat<'a, T>(
    stop: &Stop,
    send: impl Fn() -> io::Result<Incoming<'a>>,
    mut read: impl FnMut(Incoming) -> io::Result<T>,
    refusal: impl Fn(u16, &[u8]) -> HttpStatus,
) -> io::Result<T> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let last = attempt == ATTEMPTS;
        let result = send().and_then(|answer| {
            let status = answer.status();
            if matches!(status, 200..=299 | 302) {
                return Ok(Ok(read(answer)?));
            }
            let body = answer.body().unwrap_or_default();
            Ok(Err(refusal(status, &body)))
        });
        match result {
            Ok(Ok(done)) => return Ok(done),
            Ok(Err(error)) if last || !matches!(error.status, 408 | 429 | 500..=599) => {
                return Err(io::Error::other(error));
            }
            Err(error) if last || error.kind() != io::ErrorKind::ConnectionAborted => {
                return Err(error);
            }
            _ => {}
        }
        if !stop.sleep(backoff(attempt - 1)) {
            return Err(stopped());
        }
    }
}

/// Sends a request that would do something again each time, so it only tries
/// again if the service says that it did nothing. Returns what it answered,
/// whatever that is.
pub fn do_once<'a>(
    stop: &Stop,
    send: impl Fn() -> io::Result<Incoming<'a>>,
) -> io::Result<(u16, Vec<u8>)> {
    let mut attempt = 0;
    loop {
        let answer = send()?;
        let status = answer.status();
        let body = answer.body()?;
        attempt += 1;
        if status != 429 || attempt == ATTEMPTS {
            return Ok((status, body));
        }
        if !stop.sleep(backoff(attempt)) {
            return Err(stopped());
        }
    }
}

/// A Retry-After value, in seconds or as a date.
pub fn retry_delay(text: &str) -> Option<Duration> {
    let text = text.trim();
    if let Ok(seconds) = text.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let at = jiff::fmt::rfc2822::parse(text).ok()?;
    let left = at.timestamp().as_millisecond() - jiff::Timestamp::now().as_millisecond();
    Some(Duration::from_millis(left.max(0) as u64))
}

pub fn backoff(attempt: u32) -> Duration {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let jitter = now.unwrap_or_default().subsec_millis() % 250;
    Duration::from_millis((1000 << attempt.min(6)) + u64::from(jitter))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_are_given_in_seconds_or_as_a_date() {
        assert_eq!(retry_delay(" 7 "), Some(Duration::from_secs(7)));
        assert_eq!(
            retry_delay("Wed, 21 Oct 2015 07:28:00 GMT"),
            Some(Duration::ZERO)
        );
        assert_eq!(retry_delay(""), None);
    }
}
