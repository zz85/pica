//! Gets a file from a server that behaves in every way it can.

mod server;

use pica_cloud::{
    Stop,
    fetch::{MODELS, Wanted, fetch, received},
};
use server::{Reply, Request};
use sha2::{Digest, Sha256};
use std::{
    fs,
    sync::{Arc, Mutex},
};

#[test]
fn a_file_comes_in_parts_and_is_checked() {
    let temp = tempfile::tempdir().unwrap();
    let file: Vec<u8> = (0..3_000_000u32).map(|n| (n * 7 % 251) as u8).collect();
    let sha256 = Sha256::digest(&file)
        .into_iter()
        .map(|b| format!("{b:02x}"));
    let sha256: String = sha256.collect();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (own, all) = (file.clone(), asked.clone());
    server::start(temp.path(), move |request: &Request| {
        let from = request.header("range").to_owned();
        all.lock()
            .unwrap()
            .push((request.url.clone(), from.clone()));
        // Nobody has to know who asks.
        assert_eq!(request.header("cookie"), "");
        assert_eq!(request.header("authorization"), "");
        assert_eq!(request.header("referer"), "");
        let start: usize = match from.strip_prefix("bytes=") {
            Some(from) => from.trim_end_matches('-').parse().unwrap(),
            None => 0,
        };
        let end = own.len();
        let whole = Reply::new(200, own.clone());
        let rest = Reply::new(206, &own[start..])
            .with("Content-Range", format!("bytes {start}-{}/{end}", end - 1));
        Some(match request.url.as_str() {
            "https://huggingface.co/good" => {
                Reply::new(302, "").with("Location", "https://storage.hf.co/good?key=1")
            }
            // Breaks off once.
            "https://storage.hf.co/good?key=1" if start == 0 => Reply {
                cut: Some(1_000_000),
                ..whole
            },
            "https://storage.hf.co/good?key=1" => rest,
            // Doesn't know how to send only a part.
            "https://huggingface.co/whole" => whole,
            "https://huggingface.co/other" => Reply::new(200, vec![1; own.len()]),
            "https://huggingface.co/longer" => Reply::new(200, vec![1; own.len() + 9]),
            "https://huggingface.co/away" => {
                Reply::new(302, "").with("Location", "https://example.com/good")
            }
            "https://huggingface.co/round" => Reply::new(302, "").with("Location", "/round"),
            _ => Reply::new(404, "nothing here"),
        })
    });
    let get = |name: &str, stop: &Stop| {
        let to = temp.path().join(name);
        let url = format!("https://huggingface.co/{name}");
        let wanted = Wanted {
            url: &url,
            hosts: MODELS,
            size: file.len() as u64,
            sha256: &sha256,
        };
        let mut heard = Vec::new();
        let done = fetch(&wanted, &to, stop, |bytes| heard.push(bytes));
        let done = done.map_err(|error| format!("{error:#}"));
        (done, fs::read(&to).ok(), heard)
    };
    let go = Stop::default();

    let (done, found, heard) = get("good", &go);
    assert_eq!(done, Ok(()));
    assert!(found.unwrap() == file && heard.is_sorted());
    assert_eq!(heard.last(), Some(&(file.len() as u64)));
    let mut all = std::mem::take(&mut *asked.lock().unwrap());
    let last = all.pop().unwrap();
    // Only what was missing was asked for.
    let start: u64 = last.1["bytes=".len()..last.1.len() - 1].parse().unwrap();
    assert!((1..=1_000_000).contains(&start), "{last:?}");

    // What was there before counts, unless the server starts again.
    let half = temp.path().join("good.part");
    fs::remove_file(temp.path().join("good")).unwrap();
    fs::write(&half, &file[..2_000_000]).unwrap();
    assert_eq!(received(&temp.path().join("good")), 2_000_000);
    let (done, found, heard) = get("good", &go);
    assert_eq!((done, heard[0]), (Ok(()), 2_000_000));
    assert!(found.unwrap() == file && !half.exists());
    fs::write(temp.path().join("whole.part"), &file[..500]).unwrap();
    let (done, found, _) = get("whole", &go);
    assert!(done.is_ok() && found.unwrap() == file);

    // Something else is never kept.
    for (name, why) in [
        ("other", "isn't the file"),
        ("longer", "another file"),
        ("away", "somewhere else"),
        ("round", "in circles"),
        ("missing", "HTTP 404"),
    ] {
        let (done, found, _) = get(name, &go);
        assert!(done.as_ref().unwrap_err().contains(why), "{done:?}");
        assert_eq!(found, None);
    }
    assert!(!temp.path().join("other.part").exists());
    let hosts = asked.lock().unwrap();
    assert!(hosts.iter().all(|(url, _)| !url.contains("example.com")));
    drop(hosts);

    let stop = Stop::default();
    stop.stop();
    let (done, found, _) = get("missing", &stop);
    assert!(done.unwrap_err().contains("stopped") && found.is_none());
}
