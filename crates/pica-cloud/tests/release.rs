//! Looks for a newer Pica at a server that stands in for GitHub, and gets it.

mod server;

use pica_cloud::{
    Stop,
    release::{FILE, Releases, Version},
};
use server::{Reply, Request};
use sha2::{Digest, Sha256};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[test]
fn a_newer_version_comes_from_github() {
    let temp = tempfile::tempdir().unwrap();
    let file: Vec<u8> = (0..400_000u32).map(|n| (n * 5 % 241) as u8).collect();
    let sum = Sha256::digest(&file).into_iter();
    let sum: String = sum.map(|b| format!("{b:02x}")).collect();
    let size = file.len();
    // What GitHub says next, and what its storage has.
    let latest = Arc::new(Mutex::new((200, String::new())));
    let stored = Arc::new(Mutex::new(file.clone()));
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (own, has, all) = (latest.clone(), stored.clone(), asked.clone());
    let downloads = "https://github.com/zz85/pica/releases/download";
    server::start(temp.path(), move |request: &Request| {
        all.lock().unwrap().push(request.url.clone());
        // Nothing says who asks, or what for.
        let names: Vec<&str> = request.headers.keys().map(String::as_str).collect();
        assert_eq!(names, ["accept", "host", "user-agent"]);
        assert_eq!(request.header("user-agent"), "photo-browser/1");
        assert_eq!((request.method.as_str(), request.body.len()), ("GET", 0));
        Some(match request.url.as_str() {
            "https://api.github.com/repos/zz85/pica/releases/latest" => {
                let (status, text) = own.lock().unwrap().clone();
                Reply::new(status, text)
            }
            url if url == format!("{downloads}/v9.1.0/{FILE}") => {
                let to = "https://release-assets.githubusercontent.com/some/file?key=1";
                Reply::new(302, "").with("Location", to)
            }
            "https://release-assets.githubusercontent.com/some/file?key=1" => {
                Reply::new(200, has.lock().unwrap().clone())
            }
            _ => Reply::new(404, "nothing here"),
        })
    });
    let say = |status: u16, tag: &str| {
        // Where its file is, it can't choose.
        let text = format!(
            r#"{{"tag_name":"{tag}","html_url":"https://example.com","assets":[{{"name":"{FILE}",
            "size":{size},"digest":"sha256:{sum}","browser_download_url":"https://example.com"}}]}}"#
        );
        *latest.lock().unwrap() = (status, text);
    };
    let go = Stop::default();
    let look = || Releases::GitHub.latest(&go);

    say(200, "v9.1.0");
    let release = look().unwrap();
    assert!(release.version > Version::own());
    assert_eq!(release.version.to_string(), "9.1.0");
    assert_eq!(release.size, size as u64);
    let to = temp.path().join(FILE);
    let mut heard = 0;
    let get = |heard: &mut u64| {
        let done = Releases::GitHub.download(&release, &to, &go, |bytes| *heard = bytes);
        done.map_err(|error| format!("{error:#}"))
    };
    assert_eq!(get(&mut heard), Ok(()));
    assert!(fs::read(&to).unwrap() == file && heard == size as u64);

    // What isn't the same to the last byte is never there.
    fs::remove_file(&to).unwrap();
    stored.lock().unwrap()[1234] ^= 1;
    assert!(get(&mut heard).unwrap_err().contains("isn't the file"));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);

    for (status, why) in [(403, "too often"), (404, "HTTP 404"), (500, "HTTP 500")] {
        say(status, "v9.1.0");
        let error = format!("{:#}", look().unwrap_err());
        assert!(error.contains(why), "{error}");
    }
    let asked = asked.lock().unwrap();
    assert!(asked.iter().all(|url| !url.contains("example.com")));
    // Once for each look: one that fails isn't repeated until the next.
    let looks = asked.iter().filter(|url| url.ends_with("/latest"));
    assert_eq!(looks.count(), 4);
}
