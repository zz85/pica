//! Gets large files that anybody may have: models, and newer versions of Pica.
//!
//! This has nothing to do with anyone's library: nothing that's sent says who asks.
//! What was received stays when it breaks off, and the rest follows next time.

use crate::{
    Stop,
    http::{Body, Headers, Incoming, backoff, send, stopped},
};
use anyhow::{Context as _, Result, bail, ensure};
use reqwest::Method;
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
use url::Url;

/// Where models come from: these, and what ends like the ones with a dot. They send us
/// on to their own storage, but never further.
pub const MODELS: &[&str] = &["huggingface.co", ".huggingface.co", ".hf.co"];
const REDIRECTS: u32 = 5;
/// How often it may break off without anything new.
const ATTEMPTS: u32 = 6;
const PIECE: usize = 1 << 20;

/// A file, and how to tell that it's the right one.
#[derive(Clone, Copy, Debug)]
pub struct Wanted<'a> {
    pub url: &'a str,
    /// Where it may come from, such as [`MODELS`].
    pub hosts: &'a [&'a str],
    pub size: u64,
    /// In hex.
    pub sha256: &'a str,
}

/// Where a file is until all of it is there.
fn part(to: &Path) -> PathBuf {
    to.with_added_extension("part")
}

/// How much of a file was received so far.
pub fn received(to: &Path) -> u64 {
    part(to).metadata().map_or(0, |part| part.len())
}

/// Saves a file under this name once it's complete and right. `came` hears how much
/// of it there is.
pub fn fetch(wanted: &Wanted, to: &Path, stop: &Stop, mut came: impl FnMut(u64)) -> Result<()> {
    let part = part(to);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .with_context(|| format!("can't write to {}", part.display()))?;
    let mut hash = Sha256::new();
    let mut length = 0;
    if file.metadata()?.len() <= wanted.size {
        let mut piece = vec![0; PIECE];
        loop {
            ensure!(!stop.is_stopped(), stopped());
            match file.read(&mut piece)? {
                0 => break,
                count => {
                    hash.update(&piece[..count]);
                    length += count as u64;
                }
            }
        }
    }
    let mut failures = 0;
    while length < wanted.size {
        came(length);
        let before = length;
        match receive(wanted, &mut file, &mut hash, &mut length, stop, &mut came) {
            Ok(()) => ensure!(length <= wanted.size, "it's larger than it should be"),
            Err(error) => {
                failures = if length > before { 1 } else { failures + 1 };
                let again = error.kind() == io::ErrorKind::ConnectionAborted;
                if !again || failures == ATTEMPTS {
                    return Err(error.into());
                }
                ensure!(stop.sleep(backoff(failures - 1)), stopped());
            }
        }
    }
    // A file that was too long before is cut to what's known.
    file.set_len(length)?;
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != wanted.sha256 {
        drop(file);
        fs::remove_file(&part)?;
        bail!("what came isn't the file that Pica knows");
    }
    file.sync_all()?;
    drop(file);
    fs::rename(&part, to).with_context(|| format!("can't write to {}", to.display()))?;
    came(length);
    Ok(())
}

/// Goes on where the file ends.
fn receive(
    wanted: &Wanted,
    file: &mut File,
    hash: &mut Sha256,
    length: &mut u64,
    stop: &Stop,
    came: &mut impl FnMut(u64),
) -> io::Result<()> {
    let mut answer = ask(wanted.url, wanted.hosts, *length, stop)?;
    match answer.status() {
        206 if starts(answer.header("content-range")) == Some(*length) => {}
        // All of it, from the beginning.
        200 => {
            *length = 0;
            *hash = Sha256::new();
        }
        // It may be better in a moment.
        408 | 429 | 500..=599 => {
            let why = format!("the server is busy (HTTP {})", answer.status());
            return Err(io::Error::new(io::ErrorKind::ConnectionAborted, why));
        }
        status => return Err(io::Error::other(format!("the server says HTTP {status}"))),
    }
    file.seek(SeekFrom::Start(*length))?;
    let mut piece = vec![0; PIECE];
    loop {
        // More than there should be isn't written.
        let count = match answer.read(&mut piece)? {
            0 if *length < wanted.size => {
                let why = "the connection was interrupted";
                return Err(io::Error::new(io::ErrorKind::ConnectionAborted, why));
            }
            0 => return Ok(()),
            count if *length + count as u64 > wanted.size => {
                return Err(io::Error::other("the server sends another file"));
            }
            count => count,
        };
        file.write_all(&piece[..count])?;
        hash.update(&piece[..count]);
        *length += count as u64;
        came(*length);
    }
}

/// Where a part of a file starts, as in "bytes 100-199/200".
fn starts(range: &str) -> Option<u64> {
    let (start, _) = range.strip_prefix("bytes ")?.split_once('-')?;
    start.parse().ok()
}

/// Asks for a file from some byte on, wherever it's kept.
pub(crate) fn ask<'a>(
    url: &str,
    hosts: &[&str],
    from: u64,
    stop: &'a Stop,
) -> io::Result<Incoming<'a>> {
    let mut url = Url::parse(url).map_err(io::Error::other)?;
    for _ in 0..=REDIRECTS {
        if !is_known(&url, hosts) {
            return Err(io::Error::other("the server sends us somewhere else"));
        }
        let mut headers = Headers::default();
        if from > 0 {
            headers.add("range", &format!("bytes={from}-"))?;
        }
        let answer = send(Method::GET, url.as_str(), headers, Body::Empty, stop)?;
        if !matches!(answer.status(), 301 | 302 | 303 | 307 | 308) {
            return Ok(answer);
        }
        let next = url.join(answer.header("location"));
        url = next.map_err(io::Error::other)?;
    }
    Err(io::Error::other("the server sends us around in circles"))
}

fn is_known(url: &Url, hosts: &[&str]) -> bool {
    let host = url.host_str().unwrap_or_default();
    let is_ours = hosts.iter().any(|known| match known.starts_with('.') {
        true => host.ends_with(known),
        false => host == *known,
    });
    url.scheme() == "https" && url.port().is_none() && is_ours
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_only_come_from_where_they_should() {
        let known = |url: &str| is_known(&Url::parse(url).unwrap(), MODELS);
        assert!(known("https://huggingface.co/a/b"));
        assert!(known("https://cas-bridge.xethub.hf.co/x?signed=1"));
        assert!(!known("http://huggingface.co/a/b"));
        assert!(!known("https://huggingface.co:444/a"));
        assert!(!known("https://hf.co.example.com/a"));
        assert!(!known("https://evilhf.co/a"));
        assert!(!known("https://github.com/a"));
    }

    #[test]
    fn a_range_says_where_it_starts() {
        assert_eq!(starts("bytes 100-199/200"), Some(100));
        assert_eq!(starts("bytes */200"), None);
        assert_eq!(starts(""), None);
    }
}
