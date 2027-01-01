//! Amazon Photos against a made-up service on this computer. Nothing here
//! reads the Keychain or leaves the machine.

mod server;

use md5::{Digest as _, Md5};
use pica_cloud::{Change, Digest, Kind, Service, Size, Trouble, Upload, amazon::Amazon};
use serde_json::{Value, json};
use server::{Reply, Request};
use std::{
    collections::HashMap,
    collections::HashSet,
    fs,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};
use zeroize::Zeroizing;

const META: &str = "cdws.eu-west-1.amazonaws.com";
const STORAGE: &str = "bucket.s3.eu-west-1.amazonaws.com";

#[derive(Default)]
struct Fake {
    /// The refresh token that counts.
    refresh: String,
    /// The access tokens that count.
    tokens: Vec<String>,
    issued: usize,
    nodes: Vec<Value>,
    originals: HashMap<String, Vec<u8>>,
    /// Answers with this status, so many times.
    failing: Option<(u16, u32)>,
    /// Breaks off the next list of changes.
    cut: bool,
    asked: Vec<String>,
}

fn answer(fake: &mut Fake, request: &Request) -> Option<Reply> {
    let json = |status: u16, value: Value| Some(Reply::new(status, value.to_string()));
    let url = url::Url::parse(&request.url).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let (host, path) = (url.host_str().unwrap(), url.path());
    fake.asked.push(format!("{} {host}{path}", request.method));
    assert_eq!(request.header("user-agent"), "photo-browser/1");
    let token = request.header("x-amz-access-token");
    if host == "api.amazon.com" {
        let form: HashMap<_, _> = url::form_urlencoded::parse(&request.body).collect();
        assert_eq!((path, token), ("/auth/token", ""));
        assert_eq!(form["source_token_type"], "refresh_token");
        if form["source_token"] != fake.refresh {
            return json(400, json!({"error": "invalid_grant"}));
        }
        fake.issued += 1;
        let token = format!("token-{}", fake.issued);
        fake.tokens.push(token.clone());
        return json(200, json!({"access_token": token, "expires_in": 3600}));
    }
    if host == STORAGE {
        // A signed link is all it takes, so nothing else may be sent along.
        assert_eq!((token, request.header("cookie")), ("", ""));
        let id = path.trim_start_matches('/');
        return Some(Reply::new(200, fake.originals[id].clone()));
    }
    if !fake.tokens.iter().any(|t| t == token) {
        return json(401, json!({"message": "no"}));
    }
    if let Some((status, left)) = &mut fake.failing {
        let status = *status;
        *left -= 1;
        if *left == 0 {
            fake.failing = None;
        }
        return Some(Reply::new(status, "busy").with("Retry-After", "0"));
    }
    let node = |id: &str| {
        let mut found = fake.nodes.iter().rev();
        found.find(|node| node["id"] == id).cloned()
    };
    if request.method != "GET" && !path.ends_with("/changes") {
        return change(fake, request, host, path, &query);
    }
    match (host, path) {
        ("drive.amazonaws.com", "/drive/v1/account/endpoint") => json(
            200,
            json!({"metadataUrl": format!("https://{META}/drive/v1/"),
                "downloadServiceUrl": "https://download-photos.amazon.de/",
                "thumbnailServiceUrl": "https://thumbnails-photos.amazon.de/",
                "uploadServiceUrl": "https://upload-photos.amazon.de/",
                "marketplaceAtSignup": "M"}),
        ),
        (META, "/drive/v1/changes") => {
            let body: Value = serde_json::from_str(request.text()).unwrap();
            let known: usize = match body["checkpoint"].as_str() {
                Some(at) => at.parse().unwrap(),
                None => 0,
            };
            // Two at a time.
            let new = &fake.nodes[known..fake.nodes.len().min(known + 2)];
            let mut text = String::new();
            if !new.is_empty() {
                let next = (known + new.len()).to_string();
                let chunk = json!({"statusCode": 200, "nodes": new, "checkpoint": next});
                text += &format!("{chunk}\n");
            }
            if !std::mem::take(&mut fake.cut) {
                text += "{\"end\":true}\n";
            }
            Some(Reply::new(200, text))
        }
        (META, "/drive/v1/nodes") if query["filters"] == "isRoot:true" => json(
            200,
            json!({"data": [{"id": "root", "ownerId": "me", "isRoot": true}]}),
        ),
        (META, "/drive/v1/search") => {
            let offset = query.get("offset").map_or(0, |n| n.parse().unwrap());
            let limit: usize = query["limit"].parse().unwrap();
            assert!(query["filters"].starts_with("type:(PHOTOS OR VIDEOS)"));
            let wanted = |node: &&Value| match query["filters"].split_once("people:") {
                Some((_, who)) => node["who"] == *who,
                None => query
                    .get("searchText")
                    .is_none_or(|text| node["what"] == **text),
            };
            let all: Vec<_> = fake.nodes.iter().filter(wanted).collect();
            let page: Vec<_> = all.iter().skip(offset).take(limit).collect();
            json(
                200,
                json!({"count": all.len(), "data": page, "aggregations": {"people":
                    [{"match": "c1", "count": 2, "searchData": {"clusterName": "Ada"}}]}}),
            )
        }
        ("thumbnails-photos.amazon.de", path) => {
            assert_eq!(query["ownerId"], "me");
            let (size, high) = query["viewBox"].split_once(',').unwrap();
            assert_eq!(size, high);
            let size = if size == "600" { "" } else { size };
            match path.strip_prefix("/v1/thumbnail/").unwrap() {
                "odd" => Some(Reply::new(200, "<html>")),
                id => Some(Reply::new(
                    200,
                    [b"\xff\xd8\xff", id.as_bytes(), size.as_bytes()].concat(),
                )),
            }
        }
        ("download-photos.amazon.de", path) => {
            let id = path.strip_prefix("/v2/download/signed/").unwrap();
            let link = match id {
                "astray" => "https://example.org/x".into(),
                id => format!("https://{STORAGE}/{id}?signature=secret"),
            };
            Some(Reply::new(302, "").with("Location", link))
        }
        (META, path) if path.ends_with("/children") => {
            assert_eq!(query["filters"], "kind:ASSET AND status:AVAILABLE");
            let mut clip = photo("clip", b"it moves");
            clip["name"] = json!("IMG_1.MOV");
            clip["assetProperties"] = json!({"assetType": "LIVE_VIDEO"});
            json(200, json!({"data": [clip]}))
        }
        (META, path) => match path.strip_prefix("/drive/v1/nodes/").and_then(node) {
            Some(node) => json(200, node),
            None => json(404, json!({"message": "no such node"})),
        },
        _ => panic!("unexpected request to {}", request.url),
    }
}

/// Does what the user asked for. The list of changes gets the new version.
fn change(
    fake: &mut Fake,
    request: &Request,
    host: &str,
    path: &str,
    query: &HashMap<String, String>,
) -> Option<Reply> {
    let json = |status: u16, value: Value| Some(Reply::new(status, value.to_string()));
    if host == "upload-photos.amazon.de" {
        assert_eq!((&*request.method, path), ("POST", "/v2/upload"));
        assert_eq!(query["fileSize"], request.body.len().to_string());
        assert_eq!(query["conflictResolution"], "RENAME");
        let mut new = photo("new", &request.body);
        assert_eq!(
            request.header("x-amzn-file-md5"),
            new["contentProperties"]["md5"].as_str().unwrap()
        );
        let same =
            |node: &&Value| node["contentProperties"]["md5"] == new["contentProperties"]["md5"];
        if let Some(there) = fake.nodes.iter().find(same) {
            return json(
                409,
                json!({"errorCode": "DuplicatesConflictError",
                    "errorDetails": {"conflictNodeIds": [there["id"]]}}),
            );
        }
        new["name"] = json!(query["name"]);
        new["contentProperties"]["contentDate"] = json!(query["contentDate"]);
        fake.nodes.push(new.clone());
        return json(201, new);
    }
    let path: Vec<&str> = path
        .strip_prefix("/drive/v1/")
        .unwrap()
        .split('/')
        .collect();
    let body: Value = serde_json::from_slice(&request.body).unwrap_or_default();
    let latest = |id: &str| fake.nodes.iter().rfind(|node| node["id"] == id).cloned();
    let mut new = Vec::new();
    let mut answer = json!({});
    match (&*request.method, &path[..]) {
        ("PATCH", ["nodes", id]) => {
            let Some(mut node) = latest(id) else {
                return json(404, json!({"message": "no such node"}));
            };
            for (name, on) in body["settings"].as_object().unwrap() {
                node["settings"][name] = on.clone();
            }
            new.push(node);
        }
        ("PUT", ["trash", id]) | ("POST", ["trash", id, "restore"]) => {
            let Some(mut node) = latest(id) else {
                return json(404, json!({"message": "no such node"}));
            };
            node["status"] = json!(if path.len() == 2 {
                "TRASH"
            } else {
                "AVAILABLE"
            });
            new.push(node);
        }
        ("POST", ["nodes"]) => {
            assert_eq!(body["kind"], "VISUAL_COLLECTION");
            new.push(
                json!({"id": "made", "ownerId": "me", "kind": "VISUAL_COLLECTION",
                "status": "AVAILABLE", "name": body["name"]}),
            );
            answer = json!({"id": "made"});
        }
        ("PATCH", ["nodes", album, "children"]) => {
            for id in body["value"].as_array().unwrap() {
                let id = id.as_str().unwrap();
                let Some(mut node) = latest(id) else {
                    answer["errorMap"][id] = json!("gone");
                    continue;
                };
                let inside = if body["op"] == "add" {
                    vec![album]
                } else {
                    vec![]
                };
                node["parentMap"] = json!({"VISUAL_COLLECTION": inside});
                new.push(node);
            }
        }
        _ => panic!("unexpected {} of {}", request.method, request.url),
    }
    fake.nodes.extend(new);
    json(200, answer)
}

fn photo(id: &str, content: &[u8]) -> Value {
    let sum = Md5::digest(content);
    let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
    json!({"id": id, "ownerId": "me", "kind": "FILE", "status": "AVAILABLE",
        "name": "IMG_1.JPG", "parents": ["root"], "contentProperties": {
            "contentType": "image/jpeg", "size": content.len(), "md5": sum,
            "contentDate": "2026-01-31T12:00:00.000Z"}})
}

/// Videos come with the photos. This is a part of the only test, because there's only one
/// service at a time.
fn watch_videos(fake: &Mutex<Fake>) {
    let temp = tempfile::tempdir().unwrap();
    let original = vec![9; 400_000];
    let mut video = photo("film", &original);
    video["name"] = json!("IMG_2.MOV");
    video["what"] = json!("a boat");
    let about = &mut video["contentProperties"];
    about["contentType"] = json!("video/quicktime");
    about["video"] = json!({"width": 1080, "height": 1920, "rotate": 90, "duration": 12.5});
    // The clip of a Live Photo is a part of something else.
    let mut clip = video.clone();
    clip["id"] = json!("clip");
    clip["kind"] = json!("ASSET");
    *fake.lock().unwrap() = Fake {
        refresh: "good".into(),
        nodes: vec![video, clip, photo("still", b"x")],
        originals: HashMap::from([("film".into(), original.clone())]),
        ..Fake::default()
    };
    let amazon = Amazon::with_token(|_| Ok(Zeroizing::new("good".into())));
    amazon.connect().unwrap();
    let listing = amazon.list(temp.path(), &mut |_| Ok(())).unwrap();
    let mut all: Vec<_> = listing
        .items
        .iter()
        .map(|item| (&*item.id, item.seconds, item.width, item.height))
        .collect();
    all.sort_by_key(|item| item.0);
    assert_eq!(
        all,
        [("film", Some(12.5), 1080, 1920), ("still", None, 0, 0)]
    );
    let mut boats = Vec::new();
    let found = amazon.search("a boat", &mut |ids| {
        boats.extend(ids);
        Ok(())
    });
    found.unwrap();
    assert_eq!(boats, ["film"]);

    // It tells how far it is, and nothing is left of it if nobody wants the rest.
    let folder = temp.path().join("downloads");
    fs::create_dir(&folder).unwrap();
    let there = Mutex::new(Vec::new());
    let count = |bytes: u64, most: u64| {
        there.lock().unwrap().push(bytes);
        bytes < most
    };
    let stopped = amazon.download("film", &folder, &|bytes| count(bytes, 100_000));
    assert!(stopped.is_err());
    let so_far = std::mem::take(&mut *there.lock().unwrap());
    assert!(*so_far.last().unwrap() < 300_000, "{so_far:?}");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
    let saved = amazon.download("film", &folder, &|bytes| count(bytes, u64::MAX));
    assert!(fs::read(saved.unwrap().file).unwrap() == original);
    let all = there.into_inner().unwrap();
    assert!(all.is_sorted() && all.last() == Some(&400_000), "{all:?}");
}

#[test]
fn a_library_is_listed_searched_previewed_and_downloaded() {
    let temp = tempfile::tempdir().unwrap();
    let (first, second) = (b"the first original".to_vec(), vec![7; 300_000]);
    let mut in_album = photo("second", &second);
    in_album["parentMap"] = json!({"VISUAL_COLLECTION": ["trip"], "FOLDER": ["root"]});
    in_album["who"] = json!("(c1)");
    let mut found = photo("first", &first);
    found["what"] = json!("a dog");
    let mut damaged = photo("damaged", b"what it was");
    damaged["contentProperties"]["size"] = json!(3);
    let album = json!({"id": "trip", "ownerId": "me", "kind": "VISUAL_COLLECTION",
        "status": "AVAILABLE", "name": "Lisbon"});
    let trashed = json!({"id": "old", "ownerId": "me", "kind": "FILE", "status": "TRASH"});
    let fake = Arc::new(Mutex::new(Fake {
        refresh: "good".into(),
        nodes: vec![
            album,
            found,
            in_album,
            trashed,
            damaged,
            photo("astray", b"x"),
        ],
        originals: HashMap::from([
            ("first".into(), first.clone()),
            ("second".into(), second.clone()),
            ("damaged".into(), b"what it wasn't".to_vec()),
        ]),
        cut: true,
        ..Fake::default()
    }));
    let service = fake.clone();
    server::start(temp.path(), move |request| {
        answer(&mut service.lock().unwrap(), request)
    });
    let asked = || std::mem::take(&mut fake.lock().unwrap().asked);

    // The copy of the sign-in is out of date, so the original is read again.
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let amazon = Amazon::with_token(move |refused| {
        counted.fetch_add(1, Ordering::Relaxed);
        Ok(Zeroizing::new(
            if refused { "good" } else { "stale" }.into(),
        ))
    });
    assert_eq!(amazon.connect().unwrap(), "me");
    assert_eq!(reads.load(Ordering::Relaxed), 2);

    let mut arrived = HashSet::new();
    let listing = amazon
        .list(temp.path(), &mut |photos| {
            arrived.extend(photos.into_iter().map(|photo| photo.id));
            Ok(())
        })
        .unwrap();
    let listed = listing.items.iter().map(|item| item.id.clone());
    assert!(listed.collect::<HashSet<_>>().is_subset(&arrived));
    let mut ids: Vec<&str> = listing.items.iter().map(|item| &*item.id).collect();
    ids.sort();
    assert_eq!(ids, ["astray", "damaged", "first", "second"]);
    let item = listing
        .items
        .iter()
        .find(|item| item.id == "first")
        .unwrap();
    assert_eq!(item.digest, Some(Digest::Md5(Md5::digest(&first).into())));
    let (album, photos) = &listing.albums[0];
    assert_eq!(
        (&*album.name, album.photos, &photos[..]),
        ("Lisbon", 1, &["second".into()][..])
    );

    // Next time, it only asks what's new.
    asked();
    fake.lock().unwrap().nodes.push(photo("third", b"new"));
    assert_eq!(
        amazon
            .list(temp.path(), &mut |_| Ok(()))
            .unwrap()
            .items
            .len(),
        5
    );
    let changes = asked().iter().filter(|a| a.ends_with("/changes")).count();
    assert_eq!(changes, 2);

    let groups = amazon.groups().unwrap();
    assert_eq!(
        (groups[0].kind, &*groups[0].name, groups[0].photos),
        (Kind::Person, "Ada", 2)
    );
    assert_eq!(
        amazon.members(Kind::Person, &groups[0].id).unwrap(),
        ["second"]
    );
    let search = |words| {
        let mut pages = Vec::new();
        let found = amazon.search(words, &mut |ids| {
            pages.push(ids);
            Ok(())
        });
        found.unwrap();
        pages
    };
    assert_eq!(search("a dog").concat(), ["first"]);
    assert!(search("a cat").concat().is_empty());
    // What was found comes page by page, and no more than anybody takes.
    let many = (0..450).map(|n| {
        let mut one = photo(&format!("many-{n}"), b"x");
        one["what"] = json!("many");
        one
    });
    let before = fake.lock().unwrap().nodes.clone();
    fake.lock().unwrap().nodes.extend(many);
    let searches = || asked().iter().filter(|a| a.ends_with("/search")).count();
    assert!(search("many").iter().map(Vec::len).eq([200, 200, 50]));
    // Each time, it counts those since the last.
    assert!(searches() > 0);
    let enough = amazon.search("many", &mut |_| anyhow::bail!("enough"));
    assert!(enough.is_err() && searches() == 1);
    fake.lock().unwrap().nodes = before;

    // An outage passes, and so does an old token.
    fake.lock().unwrap().failing = Some((503, 1));
    assert_eq!(
        amazon.picture("first", Size::Small, true).unwrap(),
        b"\xff\xd8\xfffirst"
    );
    fake.lock().unwrap().tokens.clear();
    assert!(amazon.picture("second", Size::Small, false).is_ok());
    let odd = amazon.picture("odd", Size::Small, true).unwrap_err();
    assert!(!odd.is::<Trouble>(), "{odd:#}");
    assert!(amazon.picture("../x", Size::Small, true).is_err());

    // It has some sizes ready, and others take longer.
    let sizes = [Size::Screen(900), Size::Screen(3072), Size::Full(6000)];
    for (size, wide) in sizes.into_iter().zip(["1024", "2048", "6000"]) {
        let picture = amazon.picture("first", size, true).unwrap();
        assert_eq!(picture, [b"\xff\xd8\xfffirst", wide.as_bytes()].concat());
    }

    let folder = temp.path().join("downloads");
    fs::create_dir(&folder).unwrap();
    let paths = ["first", "second"].map(|id| amazon.download(id, &folder, &|_| true).unwrap().file);
    assert_eq!(
        paths,
        [folder.join("IMG_1.JPG"), folder.join("IMG_1 (2).JPG")]
    );
    assert!(fs::read(&paths[0]).unwrap() == first && fs::read(&paths[1]).unwrap() == second);
    let error = amazon.download("damaged", &folder, &|_| true).unwrap_err();
    assert!(error.to_string().contains("damaged"), "{error:#}");
    let error = amazon.download("astray", &folder, &|_| true).unwrap_err();
    assert!(error.to_string().contains("unexpected"), "{error:#}");
    assert!(amazon.download("nothing", &folder, &|_| true).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
    let sent = asked();
    assert!(sent.iter().all(|a| !a.contains("example.org")), "{sent:?}");
    let only_reads = |a: &&String| a.starts_with("GET ") || a.ends_with("/auth/token");
    assert!(sent.iter().all(|a| only_reads(&a)), "{sent:?}");

    changed_and_undone(&amazon, &fake, temp.path());

    // Signed out everywhere: nothing works until the user does something.
    {
        let mut fake = fake.lock().unwrap();
        fake.tokens.clear();
        fake.refresh = "another".into();
    }
    for error in [
        amazon.picture("first", Size::Small, true).unwrap_err(),
        amazon.connect().unwrap_err(),
    ] {
        assert!(error.is::<Trouble>(), "{error:#}");
        assert!(error.to_string().contains("Sign in"), "{error:#}");
    }

    // Closing the app doesn't wait for an outage to end.
    fake.lock().unwrap().refresh = "good".into();
    amazon.connect().unwrap();
    fake.lock().unwrap().failing = Some((500, 1000));
    let started = std::time::Instant::now();
    std::thread::scope(|scope| {
        let waiting = scope.spawn(|| amazon.picture("first", Size::Small, true));
        std::thread::sleep(std::time::Duration::from_millis(300));
        amazon.stop();
        assert!(waiting.join().unwrap().is_err());
    });
    assert!(started.elapsed().as_secs() < 3);

    watch_videos(&fake);
}

/// What the user does to photos arrives, and can be taken back.
fn changed_and_undone(amazon: &Amazon, fake: &Mutex<Fake>, temp: &Path) {
    let ids = |ids: &[&str]| -> Vec<String> { ids.iter().map(|id| (*id).to_owned()).collect() };
    let both = ids(&["first", "second"]);
    let all = [
        Change::Favorite(true),
        Change::Hidden(true),
        Change::Trashed(true),
    ];
    let make = |change: &Change, on: bool| {
        assert!(amazon.can(change));
        let mut outcome = amazon.change(change, &both);
        outcome.done.sort();
        assert!(
            outcome.done == both && outcome.error.is_none(),
            "{outcome:?}"
        );
        let fake = fake.lock().unwrap();
        let node = fake.nodes.iter().rfind(|node| node["id"] == "first");
        let node = node.unwrap();
        let is = match change {
            Change::Favorite(_) => node["settings"]["favorite"] == true,
            Change::Hidden(_) => node["settings"]["hidden"] == true,
            _ => node["status"] == "TRASH",
        };
        assert_eq!(is, on, "{change:?}");
    };
    all.iter().for_each(|change| make(change, true));
    let listing = amazon.list(temp, &mut |_| Ok(())).unwrap();
    let first = listing.items.iter().find(|item| item.id == "first");
    let first = first.unwrap();
    assert!(first.favorite && first.hidden && first.trashed);
    all.iter()
        .for_each(|change| make(&change.opposite(), false));

    // One that's gone doesn't keep the others from changing.
    let mixed = ids(&["first", "nowhere", "../x"]);
    let outcome = amazon.change(&Change::Favorite(true), &mixed);
    assert_eq!(outcome.done, ["first"]);
    assert!(outcome.error.is_some());

    let (album, outcome) = amazon
        .new_album("Porto", &ids(&["first", "nowhere"]))
        .unwrap();
    assert_eq!((&*album, &outcome.done[..]), ("made", &ids(&["first"])[..]));
    assert!(outcome.error.unwrap().to_string().contains("refused"));
    let inside = |id: &str| {
        let fake = fake.lock().unwrap();
        let node = fake.nodes.iter().rfind(|node| node["id"] == id);
        node.unwrap()["parentMap"]["VISUAL_COLLECTION"].clone()
    };
    assert_eq!(inside("first"), json!(["made"]));
    let out = Change::Album {
        id: album,
        inside: false,
    };
    assert_eq!(amazon.change(&out, &ids(&["first"])).done, ["first"]);
    assert_eq!(inside("first"), json!([]));
    assert_eq!(amazon.change(&out.opposite(), &both).done, both);

    // Larger than one piece, so that it's sent in several.
    let file = temp.join("new.jpg");
    let content: Vec<u8> = (0..1_000_000u32).map(|n| (n % 251) as u8).collect();
    fs::write(&file, &content).unwrap();
    let upload = Upload {
        file: file.clone(),
        name: "Sea & sky.jpg".into(),
        taken: Some(1_767_268_800_123),
        clip: None,
    };
    assert!(amazon.can_upload());
    let sent = amazon.upload(&upload).unwrap();
    assert_eq!((&*sent.id, sent.was_there), ("new", false));
    let listing = amazon.list(temp, &mut |_| Ok(())).unwrap();
    let first = listing.items.iter().find(|item| item.id == "first");
    let first = first.unwrap();
    assert!(first.favorite && !first.hidden && !first.trashed);
    let mut albums = listing.albums.into_iter();
    let (album, mut photos) = albums.find(|(album, _)| album.id == "made").unwrap();
    photos.sort();
    assert_eq!((&*album.name, photos), ("Porto", both));
    let new = listing.items.iter().find(|item| item.id == "new").unwrap();
    assert_eq!((&*new.name, new.taken), ("Sea & sky.jpg", upload.taken));
    assert_eq!(new.digest, Some(Digest::Md5(Md5::digest(&content).into())));
    let again = amazon.upload(&upload).unwrap();
    assert_eq!((&*again.id, again.was_there), ("new", true));
    // An upload that fails isn't repeated, because it could have arrived.
    fake.lock().unwrap().failing = Some((500, 1));
    assert!(amazon.upload(&upload).is_err());
    assert!(fake.lock().unwrap().failing.is_none());

    // The clip of a Live Photo comes along, under the same name.
    let mut moving = photo("live", b"it stands still");
    moving["childAssetTypeInfo"] = json!([{"assetType": "LIVE_VIDEO"}]);
    {
        let mut fake = fake.lock().unwrap();
        fake.nodes.push(moving);
        let originals = [("live", &b"it stands still"[..]), ("clip", b"it moves")];
        let originals = originals.map(|(id, data)| (id.to_owned(), data.to_owned()));
        fake.originals.extend(originals);
    }
    let folder = temp.join("live");
    fs::create_dir(&folder).unwrap();
    let path = amazon.download("live", &folder, &|_| true).unwrap().file;
    assert_eq!(path, folder.join("IMG_1.JPG"));
    assert_eq!(fs::read(folder.join("IMG_1.mov")).unwrap(), b"it moves");
    // Or alone, for whoever only wants to see that.
    amazon.list(temp, &mut |_| Ok(())).unwrap();
    assert!(amazon.moves("live") && !amazon.moves("first") && !amazon.moves("nothing"));
    let clip = amazon.clip("live", &folder, &|_| true).unwrap();
    assert_eq!(clip, folder.join("clip.mov"));
    assert_eq!(fs::read(&clip).unwrap(), b"it moves");
    fs::remove_file(clip).unwrap();
    fake.lock()
        .unwrap()
        .originals
        .insert("clip".into(), vec![1]);
    assert!(amazon.download("live", &folder, &|_| true).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
}
