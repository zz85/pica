//! Newer versions of Pica itself, from where everybody gets it.
//!
//! Only asks when the user wants that, and says nothing about them or their photos.
//! The answer only has to say which version is the newest, and how to tell that its
//! file is the right one: where it is, is known here.

use crate::{
    Stop,
    fetch::{Wanted, ask, fetch},
};
use anyhow::{Context as _, Result, bail, ensure};
use serde::Deserialize;
use std::{fmt, io::Read, path::Path};

const LATEST: &str = "https://api.github.com/repos/zz85/pica/releases/latest";
/// What people can read about them, and where their files are.
const RELEASES: &str = "https://github.com/zz85/pica/releases";
const HOSTS: &[&str] = &["api.github.com", "github.com", ".githubusercontent.com"];
/// Every release has one for each system. `scripts/install.sh` and `install.ps1` get the
/// same ones.
pub const FILE: &str = if cfg!(target_os = "macos") {
    "Pica.zip"
} else if cfg!(windows) {
    "Pica-windows-x86_64.zip"
} else {
    "Pica-linux-x86_64.tar.gz"
};
/// More than that isn't an answer.
const ANSWER: u64 = 4 << 20;

/// Such as 0.2.0. Newer ones are greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// The one that this is.
    pub fn own() -> Self {
        // All of Pica has the same.
        Self::parse(env!("CARGO_PKG_VERSION")).expect("a version has three numbers")
    }

    /// Nothing if it's not exactly three numbers.
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.split('.').map(|number| {
            let is_plain = number.bytes().all(|b| b.is_ascii_digit());
            number.parse().ok().filter(|_| is_plain)
        });
        let version = Self(numbers.next()??, numbers.next()??, numbers.next()??);
        numbers.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A version that anybody can have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// Of its file, in bytes.
    pub size: u64,
    sha256: String,
}

impl Release {
    /// What's new in it, for a browser.
    pub fn page(&self) -> String {
        format!("{RELEASES}/tag/v{}", self.version)
    }
}

/// Where releases come from.
#[derive(Clone, Debug)]
pub enum Releases {
    GitHub,
    /// A folder with the same file and, in `latest.json`, the same answer.
    #[cfg(feature = "pretend")]
    Folder(std::path::PathBuf),
}

impl Releases {
    /// The newest one. May be older than this one.
    pub fn latest(&self, stop: &Stop) -> Result<Release> {
        let answer = match self {
            Self::GitHub => {
                let answer = ask(LATEST, HOSTS, 0, stop).context("can't reach GitHub")?;
                match answer.status() {
                    200 => {}
                    403 | 429 => bail!("GitHub was asked too often from here. Try it later"),
                    status => bail!("GitHub says HTTP {status}"),
                }
                let mut text = Vec::new();
                answer.take(ANSWER).read_to_end(&mut text)?;
                text
            }
            #[cfg(feature = "pretend")]
            Self::Folder(folder) => std::fs::read(folder.join("latest.json"))?,
        };
        understand(&answer)
    }

    /// Saves its file, once it's complete and right. `came` hears how much of it there
    /// is.
    pub fn download(
        &self,
        release: &Release,
        to: &Path,
        stop: &Stop,
        came: impl FnMut(u64),
    ) -> Result<()> {
        let url = match self {
            Self::GitHub => format!("{RELEASES}/download/v{}/{FILE}", release.version),
            #[cfg(feature = "pretend")]
            Self::Folder(folder) => {
                std::fs::copy(folder.join(FILE), to)?;
                return Ok(());
            }
        };
        let wanted = Wanted {
            url: &url,
            hosts: HOSTS,
            size: release.size,
            sha256: &release.sha256,
        };
        fetch(&wanted, to, stop, came)
    }
}

fn understand(answer: &[u8]) -> Result<Release> {
    #[derive(Deserialize)]
    struct Answer {
        tag_name: String,
        assets: Vec<Asset>,
    }
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        digest: Option<String>,
    }
    let answer: Answer = serde_json::from_slice(answer).context("GitHub says something else")?;
    let version = answer.tag_name.strip_prefix('v').and_then(Version::parse);
    let version = version.context("the newest release has no version")?;
    let file = answer.assets.into_iter().find(|asset| asset.name == FILE);
    let file = file.with_context(|| format!("Pica {version} has no {FILE}"))?;
    let digest = file.digest.unwrap_or_default();
    let sha256 = digest.strip_prefix("sha256:").unwrap_or_default();
    let is_whole = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(
        is_whole,
        "nothing says what {FILE} of Pica {version} should be"
    );
    Ok(Release {
        version,
        size: file.size,
        sha256: sha256.to_ascii_lowercase(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_order() {
        let of = |text: &str| Version::parse(text);
        assert!(of("0.10.0") > of("0.9.12") && of("1.0.0") > of("0.10.0"));
        assert_eq!(of("0.2.0").unwrap().to_string(), "0.2.0");
        assert_eq!(Version::own().to_string(), env!("CARGO_PKG_VERSION"));
        for odd in [
            "", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.x", "1.+2.3", "1..3",
        ] {
            assert_eq!(of(odd), None, "{odd}");
        }
    }

    #[test]
    fn a_release_without_a_checksum_is_none() {
        let sum = "AB".repeat(32);
        let say = |tag: &str, name: &str, digest: &str| {
            let asset = format!(r#"{{"name":"{name}","size":9,"digest":{digest},"id":1}}"#);
            let text = format!(r#"{{"tag_name":"{tag}","draft":false,"assets":[{asset}]}}"#);
            understand(text.as_bytes()).map_err(|error| format!("{error:#}"))
        };
        let good = format!(r#""sha256:{sum}""#);
        let release = say("v0.3.1", FILE, &good).unwrap();
        assert_eq!(
            (release.version, release.size, release.sha256.as_str()),
            (Version(0, 3, 1), 9, "ab".repeat(32).as_str())
        );
        assert!(release.page().ends_with("/releases/tag/v0.3.1"));
        for (tag, name, digest, why) in [
            ("nightly", FILE, good.as_str(), "no version"),
            ("v0.3.1/../x", FILE, &good, "no version"),
            ("v0.3.1", "Other.zip", &good, "has no"),
            ("v0.3.1", FILE, "null", "nothing says"),
            ("v0.3.1", FILE, r#""sha256:12""#, "nothing says"),
            ("v0.3.1", FILE, r#""md5:12""#, "nothing says"),
        ] {
            let error = say(tag, name, digest).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
        assert!(understand(b"<html>").is_err());
    }
}
