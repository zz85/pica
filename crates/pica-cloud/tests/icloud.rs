//! iCloud Photos against a made-up service on this computer. Nothing here reads the
//! Keychain or leaves the machine.

mod server;

use base64::{Engine, prelude::BASE64_STANDARD};
use pica_cloud::{
    Change, Item, Service, Size, Trouble, Upload,
    icloud::ICloud,
    pretend::{Known, News},
};
use serde_json::{Map, Value, json};
use server::{Reply, Request};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    sync::{Arc, Mutex},
};

const OWN: &str = "PrimarySync";
const FAMILY: &str = "SharedSync-0-1";
/// 2023-11-14, in the evening.
const DAY: i64 = 1_700_000_000_000;

#[derive(Default)]
struct Fake {
    /// The cookie that counts, by its number. The one before still renews it.
    pass: usize,
    /// Nobody is signed in any more.
    over: bool,
    /// Advanced Data Protection is on. Then there's a key, if the user allows it after so
    /// many questions.
    protected: bool,
    allowed_after: Option<usize>,
    key: String,
    steps: Vec<String>,
    records: BTreeMap<(String, String), Value>,
    /// What has changed, in order.
    log: Vec<(String, String)>,
    /// Goes up when iCloud forgets all tokens.
    era: usize,
    version: usize,
    files: HashMap<String, Vec<u8>>,
    /// Goes up when all links stop working.
    links: usize,
    /// Answers this instead, once.
    failing: Option<(u16, Value)>,
    uploads: BTreeMap<String, Option<Vec<u8>>>,
    asked: Vec<String>,
}

fn value(value: impl Into<Value>) -> Value {
    json!({"value": value.into()})
}

fn encoded(text: &str) -> Value {
    json!({"value": BASE64_STANDARD.encode(text), "type": "ENCRYPTED_BYTES"})
}

impl Fake {
    fn put(&mut self, zone: &str, name: &str, kind: &str, fields: Value) {
        self.version += 1;
        let record = json!({"recordName": name, "recordType": kind, "fields": fields,
            "recordChangeTag": format!("v{}", self.version)});
        self.records.insert((zone.into(), name.into()), record);
        self.log.push((zone.into(), name.into()));
    }

    fn change(&mut self, name: &str, field: &str, now: impl Into<Value>) {
        let record = &self.records[&(OWN.into(), name.into())];
        let (kind, mut fields) = (record["recordType"].clone(), record["fields"].clone());
        fields[field] = value(now);
        self.put(OWN, name, kind.as_str().unwrap(), fields);
    }

    fn purge(&mut self, zone: &str, name: &str) {
        assert!(self.records.remove(&(zone.into(), name.into())).is_some());
        self.log.push((zone.into(), name.into()));
    }

    /// A photo with its file, which was taken so many minutes later than the others.
    fn photo(&mut self, zone: &str, name: &str, minutes: i64, content: &str) {
        let master = format!("{name}-file");
        let picture = |size: &str, side: i64| {
            let kind = format!("resJPEG{size}");
            let file = json!({"size": 1, "downloadURL": format!("{master}.{size}")});
            [
                (format!("{kind}Res"), value(file)),
                (format!("{kind}Width"), value(side)),
                (format!("{kind}Height"), value(side * 3 / 4)),
            ]
        };
        let mut fields: Map<String, Value> = [picture("Thumb", 480), picture("Med", 2048)]
            .into_iter()
            .flatten()
            .collect();
        let size = content.len();
        fields.insert("filenameEnc".into(), encoded(&format!("{name}.JPG")));
        fields.insert("itemType".into(), value("public.jpeg"));
        fields.insert("resOriginalWidth".into(), value(4000));
        fields.insert("resOriginalHeight".into(), value(3000));
        let file = json!({"size": size, "downloadURL": format!("{master}.Original")});
        fields.insert("resOriginalRes".into(), value(file));
        for size in ["Thumb", "Med"] {
            let file = format!("{size} of {name}").into_bytes();
            self.files.insert(format!("{master}.{size}"), file);
        }
        self.files
            .insert(format!("{master}.Original"), content.into());
        // The photo can come before its file.
        let asset = json!({
            "masterRef": value(json!({"recordName": master})),
            "assetDate": value(DAY + minutes * 60_000),
            "addedDate": value(DAY + 1_000_000),
            "timeZoneOffset": value(7200),
            "isFavorite": value(0),
            "isHidden": value(0),
        });
        self.put(zone, name, "CPLAsset", asset);
        self.put(zone, &master, "CPLMaster", Value::Object(fields));
    }

    fn album(&mut self, name: &str, title: &str) {
        let fields = json!({"albumNameEnc": encoded(title), "albumType": value(0)});
        self.put(OWN, name, "CPLAlbum", fields);
    }

    fn inside(&mut self, photo: &str, album: &str) {
        let fields = json!({"itemId": value(photo), "containerId": value(album)});
        let name = format!("{photo}-IN-{album}");
        self.put(OWN, &name, "CPLContainerRelation", fields);
    }

    /// What somebody gets who wants only some fields of a record.
    fn show(&self, zone: &str, name: &str, keys: &Value) -> Value {
        let Some(record) = self.records.get(&(zone.into(), name.into())) else {
            return json!({"recordName": name, "recordType": null, "deleted": true});
        };
        let keys: BTreeSet<&str> = keys
            .as_array()
            .unwrap()
            .iter()
            .flat_map(Value::as_str)
            .collect();
        let mut record = record.clone();
        let fields = record["fields"].as_object_mut().unwrap();
        fields.retain(|name, _| keys.contains(&**name));
        for field in fields.values_mut() {
            if let Some(file) = field["value"]["downloadURL"].as_str() {
                let host = match file.contains("astray") {
                    true => "example.org",
                    false => "cvws.icloud-content.com",
                };
                let link = format!("https://{host}/B/{file}/${{f}}?o={}", self.links);
                field["value"]["downloadURL"] = link.into();
            }
        }
        record
    }
}

fn fine(answer: Value) -> Option<Reply> {
    Some(Reply::new(200, answer.to_string()))
}

fn answer(fake: &mut Fake, request: &Request) -> Option<Reply> {
    let url = url::Url::parse(&request.url).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let (host, path) = (url.host_str().unwrap(), url.path());
    fake.asked.push(format!("{host}{path}"));
    if host.ends_with("icloud-content.com") {
        // The link is all it takes, so nothing else may be sent along.
        assert_eq!(request.header("cookie"), "");
        if let Some(client) = path.strip_prefix("/upload/") {
            let place = fake.uploads.get_mut(client).unwrap();
            *place = Some(request.body.clone());
            return fine(json!({"singleFile": {"receipt": client, "size": request.body.len()}}));
        }
        assert_eq!(request.header("user-agent"), "photo-browser/1");
        if query["o"] != fake.links.to_string() {
            return Some(Reply::new(410, ""));
        }
        let (file, rest) = path.strip_prefix("/B/").unwrap().split_once('/').unwrap();
        assert_eq!(rest, "photo");
        return Some(Reply::new(200, fake.files[file].clone()));
    }

    // Everything else wants the cookies, and looks like the page.
    assert_eq!(request.header("origin"), "https://www.icloud.com");
    let browser = request.header("user-agent");
    let is_the_systems = match cfg!(windows) {
        true => browser.contains("(Windows NT ") && browser.contains(" Edg/"),
        false => browser.ends_with("(KHTML, like Gecko)"),
    };
    assert!(is_the_systems, "{browser}");
    assert_eq!(query["clientId"].len(), 36);
    let cookies = request.header("cookie").split("; ");
    let cookies: HashMap<&str, &str> = cookies.map(|c| c.split_once('=').unwrap()).collect();
    assert_eq!(cookies["other"], "\"a=b\"");
    let pass: Option<usize> = cookies["X-APPLE-WEBAUTH-TOKEN"].parse().ok();
    let pass = pass.filter(|_| !fake.over);
    if host == "setup.icloud.com" {
        if pass.is_none_or(|pass| pass + 1 < fake.pass) {
            return Some(Reply::new(421, "{}"));
        }
        let what = path.strip_prefix("/setup/ws/1/").unwrap();
        if what == "validate" {
            assert_eq!(request.text(), "null");
            fake.pass += 1;
            let answer = json!({
                "dsInfo": {"appleId": "Me@Example.com", "dsid": "17"},
                "webservices": {
                    "ckdatabasews": {"url": "https://p1-ckdatabasews.icloud.com:443",
                        "pcsRequired": fake.protected},
                    "photosupload": {"url": "https://p1-photosupload.icloud.com:443"},
                },
            });
            let cookie = format!("X-APPLE-WEBAUTH-TOKEN={}; Path=/; Secure", fake.pass);
            return Some(fine(answer)?.with("Set-Cookie", cookie));
        }
        fake.steps.push(what.into());
        return match what {
            "requestWebAccessState" => {
                let asked = fake.steps.iter().filter(|s| **s == *what).count();
                let allowed = fake.allowed_after.is_some_and(|after| asked > after);
                fine(json!({"isWebAccessAllowed": fake.allowed_after.is_some(),
                    "isDeviceConsentedForPCS": allowed}))
            }
            "requestPCS" => {
                assert!(request.text().contains("\"appName\":\"photos\""));
                fake.key = format!("key{}", fake.steps.len());
                let key = format!("X-APPLE-WEBAUTH-PCS-Photos={}; Secure", fake.key);
                Some(fine(json!({"status": "success"}))?.with("Set-Cookie", key))
            }
            _ => fine(json!({})),
        };
    }
    if pass != Some(fake.pass) {
        return Some(Reply::new(
            401,
            r#"{"serverErrorCode": "AUTHENTICATION_FAILED"}"#,
        ));
    }
    if fake.protected && cookies.get("X-APPLE-WEBAUTH-PCS-Photos") != Some(&&*fake.key) {
        return Some(Reply::new(423, "{}"));
    }
    if let Some((status, answer)) = fake.failing.take() {
        return Some(Reply::new(status, answer.to_string()));
    }
    let body: Value = serde_json::from_str(request.text()).unwrap();
    assert_eq!(query["dsid"], "17");
    if host == "p1-photosupload.icloud.com" {
        return upload(fake, path, &body);
    }
    assert_eq!(host, "p1-ckdatabasews.icloud.com");
    assert!(request.header("content-type").starts_with("text/plain"));
    let start = "/database/1/com.apple.photos.cloud/production/";
    let (part, what) = path.strip_prefix(start).unwrap().split_once('/').unwrap();
    if what == "changes/database" {
        assert_eq!(body, json!({}));
        let zone = |name: &str| json!({"zoneID": {"zoneName": name, "ownerRecordName": "_them"}});
        let has_family = fake.records.keys().any(|(zone, _)| zone == FAMILY);
        let zones = match part {
            "private" => vec![zone(OWN), zone("CMM-other")],
            _ if has_family => vec![zone(FAMILY)],
            _ => vec![],
        };
        return fine(json!({"zones": zones, "moreComing": false}));
    }
    let wanted = match what {
        "changes/zone" => &body["zones"][0],
        _ => &body,
    };
    let zone = wanted["zoneID"]["zoneName"].as_str().unwrap();
    assert_eq!(part, if zone == OWN { "private" } else { "shared" });
    let owner = &wanted["zoneID"]["ownerRecordName"];
    assert_eq!(owner.is_null(), zone == OWN);
    let keys = &wanted["desiredKeys"];
    match what {
        "changes/zone" => {
            // Each link is a secret, so a list only has those that it can't do without.
            assert!(!keys.to_string().contains("resJPEGThumbRes"));
            let token = wanted["syncToken"].as_str();
            let (era, from) = token.map_or(("", "0"), |token| token.split_once('-').unwrap());
            let from: usize = from.parse().unwrap();
            if token.is_some() && era != fake.era.to_string() {
                let error = json!({"serverErrorCode": "BAD_REQUEST",
                    "reason": "Unknown sync continuation type"});
                return fine(json!({"zones": [error]}));
            }
            // Three at a time. Those of other libraries leave gaps.
            let to = fake.log.len().min(from + 3);
            let records = fake.log[from..to].iter().filter(|(z, _)| z == zone);
            let records: Vec<Value> = records
                .map(|(_, name)| fake.show(zone, name, keys))
                .collect();
            fine(
                json!({"zones": [{"zoneID": wanted["zoneID"], "records": records,
                "syncToken": format!("{}-{to}", fake.era), "moreComing": to < fake.log.len()}]}),
            )
        }
        "records/query" => {
            let kind = &body["query"]["recordType"];
            assert_eq!(*kind, "CPLAssetAndMasterByAssetDateWithoutHiddenOrDeleted");
            let filters = body["query"]["filterBy"].as_array().unwrap();
            let rank = filters[0]["fieldValue"]["value"].as_u64().unwrap() as usize;
            let when = |r: &Value| r["fields"]["assetDate"]["value"].as_i64();
            let mut photos: Vec<&Value> = fake
                .records
                .iter()
                .filter(|((z, _), r)| z == zone && r["recordType"] == "CPLAsset")
                .map(|(_, record)| record)
                .collect();
            photos.sort_by_key(|record| std::cmp::Reverse(when(record)));
            let mut records = Vec::new();
            for photo in photos.into_iter().skip(rank).take(2) {
                let name = photo["recordName"].as_str().unwrap();
                records.push(fake.show(zone, &format!("{name}-file"), keys));
                records.push(fake.show(zone, name, keys));
            }
            fine(json!({"records": records}))
        }
        "records/lookup" => {
            let names = body["records"].as_array().unwrap();
            let names = names
                .iter()
                .map(|record| record["recordName"].as_str().unwrap());
            let records: Vec<Value> = names
                .map(
                    |name| match fake.records.contains_key(&(zone.into(), name.into())) {
                        true => fake.show(zone, name, keys),
                        false => json!({"recordName": name, "serverErrorCode": "NOT_FOUND"}),
                    },
                )
                .collect();
            fine(json!({"records": records}))
        }
        "records/modify" => modify(fake, &body),
        _ => panic!("unexpected request to {}", request.url),
    }
}

/// All of it, or nothing.
fn modify(fake: &mut Fake, body: &Value) -> Option<Reply> {
    assert_eq!(
        (&body["atomic"], &body["zoneID"]),
        (&json!(true), &json!({"zoneName": OWN}))
    );
    let operations = body["operations"].as_array().unwrap();
    let refusals: Vec<Option<&str>> = operations
        .iter()
        .map(|operation| {
            let record = &operation["record"];
            let name = record["recordName"].as_str().unwrap();
            let known = fake.records.get(&(OWN.into(), name.into()));
            match (operation["operationType"].as_str().unwrap(), known) {
                ("create", Some(_)) => Some("CONFLICT"),
                ("create", None) => None,
                (_, None) => Some("NOT_FOUND"),
                (_, Some(known))
                    if name == "stubborn"
                        || known["recordChangeTag"] != record["recordChangeTag"] =>
                {
                    Some("CONFLICT")
                }
                _ => None,
            }
        })
        .collect();
    let mut records = Vec::new();
    for (operation, refusal) in operations.iter().zip(&refusals) {
        let record = &operation["record"];
        let name = record["recordName"].as_str().unwrap();
        if refusals.iter().any(Option::is_some) {
            let code = refusal.unwrap_or("ATOMIC_ERROR");
            records.push(json!({"recordName": name, "serverErrorCode": code}));
            continue;
        }
        // Nothing may ever be deleted for good, except which album a photo is in.
        assert_ne!(record["fields"]["isExpunged"]["value"], 1);
        let kind = record["recordType"].as_str().unwrap();
        match operation["operationType"].as_str().unwrap() {
            "create" => fake.put(OWN, name, kind, record["fields"].clone()),
            "update" => {
                let fields = record["fields"].as_object().unwrap();
                assert_eq!(fields.len(), 1);
                let (field, now) = fields.iter().next().unwrap();
                fake.change(name, field, now["value"].clone());
            }
            "delete" => {
                assert!(name.contains("-IN-") && kind == "CPLContainerRelation");
                fake.purge(OWN, name);
            }
            other => panic!("{other}"),
        }
        records.push(json!({"recordName": name, "recordType": kind}));
    }
    fine(json!({"records": records}))
}

fn upload(fake: &mut Fake, path: &str, body: &Value) -> Option<Reply> {
    assert_eq!(body["zoneName"], OWN);
    match path {
        "/photosupload/createUploadUrl" => {
            let (client, size) = body["assets"].as_object().unwrap().iter().next().unwrap();
            assert!(size.as_u64().unwrap() > 0);
            fake.uploads.insert(client.clone(), None);
            let place = format!("https://p1-content.icloud-content.com:443/upload/{client}?t=1");
            fine(json!({"uploadUrls": {client: place}}))
        }
        "/photosupload/putAsset" => {
            let file = &body["files"][0];
            let client = file["singleFileUploadRequest"]["receipt"].as_str().unwrap();
            let content = fake.uploads[client].clone().unwrap();
            let name = file["fileName"]
                .as_str()
                .unwrap()
                .strip_suffix(".JPG")
                .unwrap();
            let mut files = fake.files.iter();
            let known =
                files.find(|(name, known)| name.ends_with(".Original") && **known == content);
            let known =
                known.map(|(name, _)| name.strip_suffix("-file.Original").unwrap().to_owned());
            let status = if known.is_some() { 409 } else { 200 };
            let photo = known.unwrap_or_else(|| {
                fake.photo(OWN, name, 60, std::str::from_utf8(&content).unwrap());
                name.to_owned()
            });
            fine(
                json!([{"cplAsset": photo, "cplMaster": format!("{photo}-file"),
                "response": {"status": status}}]),
            )
        }
        _ => panic!("unexpected request to {path}"),
    }
}

fn trouble(error: anyhow::Error) -> String {
    error.downcast::<Trouble>().unwrap().0
}

#[test]
fn a_library_is_opened_listed_changed_and_filled() {
    let temp = tempfile::tempdir().unwrap();
    let fake = Arc::new(Mutex::new(Fake {
        pass: 1,
        ..Fake::default()
    }));
    let own = fake.clone();
    server::start(temp.path(), move |request| {
        // A failed check in there must not hide behind a closed connection.
        let mut fake = own.lock().unwrap_or_else(|_| std::process::abort());
        answer(&mut fake, request)
    });
    let fake = || fake.lock().unwrap();
    let asked = |name: &str| {
        let fake = fake();
        fake.asked.iter().filter(|a| a.contains(name)).count()
    };
    {
        let mut fake = fake();
        for (at, name) in ["a", "b", "c", "burst", "double", "film", "live", "turned"]
            .into_iter()
            .enumerate()
        {
            fake.photo(OWN, name, at as i64, name);
        }
        fake.change("a", "isFavorite", 1);
        fake.change("burst", "burstFlags", 2);
        fake.change("double", "remappedRef", json!({"recordName": "a"}));
        fake.change("film-file", "itemType", "com.apple.quicktime-movie");
        fake.change("film", "duration", 61.5);
        fake.change("turned-file", "originalOrientation", 6);
        fake.change("turned-file", "resJPEGThumbWidth", 360);
        fake.change("turned-file", "resJPEGThumbHeight", 480);
        let clip = json!({"size": 8, "downloadURL": "live-file.Clip"});
        fake.change("live-file", "resOriginalVidComplRes", clip);
        let kind = "com.apple.quicktime-movie";
        fake.change("live-file", "resOriginalVidComplFileType", kind);
        fake.files
            .insert("live-file.Clip".into(), b"it moves".into());
        fake.album("trip", "Trip");
        fake.album("empty", "Empty");
        fake.put(
            OWN,
            "folder",
            "CPLAlbum",
            json!({"albumNameEnc": encoded("Folder"), "albumType": value(3)}),
        );
        fake.inside("a", "trip");
        fake.inside("live", "trip");
        fake.inside("burst", "trip");
    }

    // Nobody is signed in yet.
    let icloud = ICloud::forgetful();
    let page = icloud.sign_in_page().unwrap();
    assert!(page.starts_with("https://www.icloud.com/"));
    assert_eq!(
        trouble(icloud.connect().unwrap_err()),
        "Sign in to iCloud Photos"
    );
    assert!(icloud.sign_in("other=1").is_err());
    assert_eq!(asked(""), 0);
    let error = icloud
        .sign_in("X-APPLE-WEBAUTH-TOKEN=wrong; other=\"a=b\"")
        .unwrap_err();
    assert!(error.to_string().contains("didn't accept"), "{error}");
    assert!(icloud.sign_in_page().is_some());
    let owner = icloud.sign_in("Cookie: other=\"a=b\"; X-APPLE-WEBAUTH-TOKEN=1");
    assert_eq!(owner.unwrap(), "me@example.com");
    assert_eq!(icloud.sign_in_page(), None);
    assert_eq!(icloud.connect().unwrap(), "me@example.com");
    let page = |id: &str| icloud.page(id).unwrap();
    let start = "https://www.icloud.com/photos/#/i";
    assert_eq!(page("A1-b"), format!("{start},pz,A1-b"));
    assert_eq!(page("SharedSync-1:a/b+c"), format!("{start},sz,a%2Fb%2Bc"));

    // The newest photos come first, and then all of them.
    let notes = temp.path().join("notes");
    fs::create_dir(&notes).unwrap();
    let mut order: Vec<String> = Vec::new();
    let first = icloud.list(&notes, None, &mut |photos| {
        order.extend(photos.into_iter().map(|photo| photo.id));
        Ok(())
    });
    assert!(first.unwrap().whole);
    // Nothing that's the same comes twice.
    assert_eq!(order, ["live", "turned", "film", "c", "a", "b"]);
    // Whoever lost what came in gets it again, from the notes.
    let mut known = Known::default();
    let update = |known: &mut Known| known.update(&icloud, &notes).unwrap();
    assert!(update(&mut known).whole);
    let ids = |known: &Known| known.items.keys().cloned().collect::<Vec<_>>().join(" ");
    assert_eq!(ids(&known), "a b c film live turned");
    let a = &known.items["a"];
    let expected = Item {
        id: "a".into(),
        name: "a.JPG".into(),
        size: 1,
        taken: Some(DAY + 7_200_000),
        uploaded: Some(DAY + 1_000_000),
        width: 4000,
        height: 3000,
        favorite: true,
        ..Item::default()
    };
    assert_eq!(*a, expected);
    let sides = |id: &str| (known.items[id].width, known.items[id].height);
    assert_eq!(sides("turned"), (3000, 4000));
    assert_eq!(known.items["film"].seconds, Some(61.5));
    assert_eq!(known.items["live"].seconds, None);
    let album = |known: &Known, id: &str| {
        let (album, photos) = known.albums.get(id)?;
        assert_eq!(album.photos as usize, photos.len());
        Some(format!("{}: {}", album.name, photos.join(" ")))
    };
    assert_eq!(album(&known, "trip").unwrap(), "Trip: a live");
    assert_eq!(album(&known, "empty").unwrap(), "Empty: ");
    assert_eq!(known.albums.len(), 2);

    // Next time, it only asks for what's new, which is nothing.
    let before = (asked("changes/zone"), asked("records/"));
    assert_eq!(update(&mut known), News::default());
    assert_eq!(
        (asked("changes/zone"), asked("records/")),
        (before.0 + 1, before.1)
    );
    {
        let mut fake = fake();
        fake.change("b", "isHidden", 1);
        fake.change("c", "isDeleted", 1);
        // The user has picked this frame after all.
        fake.change("burst", "burstFlags", 10);
        fake.purge(OWN, "live-IN-trip");
        fake.purge(OWN, "empty");
        fake.purge(OWN, "turned");
        fake.purge(OWN, "turned-file");
        fake.photo(FAMILY, "theirs", 3, "theirs");
    }
    let news = update(&mut known);
    let theirs = format!("{FAMILY}:theirs");
    assert_eq!(news.photos, [&*theirs, "b", "burst", "c"]);
    assert!(!news.whole && known.items["b"].hidden && known.items["c"].trashed);
    assert_eq!(ids(&known), format!("{theirs} a b burst c film live"));
    assert_eq!(album(&known, "trip").unwrap(), "Trip: a burst");
    assert_eq!(known.albums.len(), 1);

    // iCloud doesn't know where we were, so the list starts over. What's gone since then
    // is only missing from it.
    {
        let mut fake = fake();
        for name in ["film", "film-file", "a-IN-trip"] {
            fake.records.remove(&(OWN.into(), name.into())).unwrap();
        }
        fake.log
            .retain(|(_, name)| !name.starts_with("film") && name != "a-IN-trip");
        fake.era += 1;
    }
    let news = update(&mut known);
    assert_eq!(news.photos, Vec::<String>::new());
    assert_eq!(ids(&known), format!("{theirs} a b burst c live"));
    assert_eq!(album(&known, "trip").unwrap(), "Trip: burst");
    // The others don't share theirs any more.
    fake().records.retain(|(zone, _), _| zone == OWN);
    update(&mut known);
    assert_eq!(ids(&known), "a b burst c live");

    // Photos next to each other get their links at once.
    let before = asked("records/lookup");
    let picture = |id: &str, size| {
        let picture = icloud.picture(id, size, true);
        picture.map(|bytes| String::from_utf8(bytes).unwrap())
    };
    assert_eq!(picture("a", Size::Small).unwrap(), "Thumb of a");
    assert_eq!(picture("c", Size::Screen(1440)).unwrap(), "Med of c");
    assert_eq!(picture("live", Size::Full(4000)).unwrap(), "live");
    assert_eq!(asked("records/lookup"), before + 1);
    fake().links += 1;
    assert_eq!(picture("a", Size::Small).unwrap(), "Thumb of a");
    assert_eq!(asked("records/lookup"), before + 2);
    assert!(picture("nobody", Size::Small).is_err());
    {
        let mut fake = fake();
        let file = json!({"size": 1, "downloadURL": "astray"});
        fake.change("b-file", "resJPEGThumbRes", file);
        fake.links += 1;
    }
    let error = picture("b", Size::Small).unwrap_err().to_string();
    assert!(error.contains("unexpected link") && !error.contains("example"));
    assert_eq!(asked("example.org"), 0);

    // Originals come with their clips, and only whole.
    let folder = temp.path().join("photos");
    fs::create_dir(&folder).unwrap();
    assert!(icloud.moves("live") && !icloud.moves("a"));
    let saved = icloud.download("live", &folder, &|_| true).unwrap();
    assert!(saved.whole && saved.file.ends_with("live.JPG"));
    assert_eq!(fs::read(&saved.file).unwrap(), b"live");
    assert_eq!(fs::read(folder.join("live.mov")).unwrap(), b"it moves");
    let clip = icloud.clip("live", &folder, &|_| true).unwrap();
    assert_eq!(fs::read(clip).unwrap(), b"it moves");
    fake()
        .files
        .insert("a-file.Original".into(), b"less or more".into());
    let error = icloud.download("a", &folder, &|_| true).unwrap_err();
    assert!(
        format!("{error:#}").contains("a.JPG: it arrived damaged"),
        "{error:#}"
    );
    assert!(icloud.download("live", &folder, &|_| false).is_err());
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 3);

    // What the user does to photos takes one request for what's there and another for
    // the change.
    let names = |names: &str| names.split(' ').map(str::to_owned).collect::<Vec<_>>();
    let change = |change: &Change, ids: &str| {
        let mut outcome = icloud.change(change, &names(ids));
        outcome.done.sort();
        (outcome.done.join(" "), outcome.error.map(|e| e.to_string()))
    };
    let all = |done: &str| (done.to_owned(), None);
    let before = asked("records/");
    assert_eq!(change(&Change::Favorite(true), "a b live"), all("a b live"));
    assert_eq!(asked("records/"), before + 2);
    assert_eq!(change(&Change::Hidden(false), "b"), all("b"));
    assert_eq!(change(&Change::Trashed(true), "a live"), all("a live"));
    assert_eq!(change(&Change::Trashed(false), "a c live"), all("a c live"));
    update(&mut known);
    let is = |known: &Known, what: fn(&Item) -> bool| {
        let items = known.items.values().filter(|item| what(item));
        items.map(|item| &*item.id).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(is(&known, |item| item.favorite), "a b live");
    assert_eq!(is(&known, |item| item.hidden || item.trashed), "");
    // One that's gone or refused doesn't stop the others.
    fake().photo(OWN, "stubborn", 9, "no");
    let some = Some("iCloud Photos refused some of them".to_owned());
    let (done, error) = change(&Change::Favorite(false), "a nobody stubborn live");
    assert_eq!((&*done, error), ("a live", some));
    let (done, error) = change(&Change::Trashed(true), &format!("{theirs} b"));
    assert!(done.is_empty() && error.unwrap().contains("Shared Library"));

    let inside = |inside| Change::Album {
        id: "trip".into(),
        inside,
    };
    // Also if some were inside already.
    assert_eq!(change(&inside(true), "a burst c"), all("a burst c"));
    assert_eq!(change(&inside(false), "burst live"), all("burst live"));
    let (id, outcome) = icloud.new_album("Sea 🌊", &names("b c")).unwrap();
    assert_eq!(outcome.done, ["b", "c"]);
    update(&mut known);
    assert_eq!(album(&known, "trip").unwrap(), "Trip: a c");
    assert_eq!(album(&known, &id).unwrap(), "Sea 🌊: b c");
    assert!(icloud.can(&inside(false)) && icloud.can_upload());

    let file = temp.path().join("new.jpg");
    fs::write(&file, "brand new").unwrap();
    let new = Upload {
        file,
        name: "new.JPG".into(),
        ..Upload::default()
    };
    let added = icloud.upload(&new).unwrap();
    assert!(added.id == "new" && !added.was_there && !added.with_clip);
    let again = icloud.upload(&new).unwrap();
    assert!(again.id == "new" && again.was_there);
    assert_eq!(update(&mut known).photos, ["new"]);
    assert_eq!(known.items["new"].name, "new.JPG");

    // It waits if iCloud is busy.
    for status in [200, 400, 503] {
        let busy = json!({"serverErrorCode": "THROTTLED", "retryAfter": 0});
        let busy = match status {
            200 => json!({"zones": [busy]}),
            _ => busy,
        };
        fake().failing = Some((status, busy));
        let news = known.update(&icloud, &notes);
        assert_eq!(news.is_ok(), status != 200, "{status}");
    }

    // The sign-in is renewed as necessary, once for everybody.
    fake().pass += 1;
    let before = asked("/validate");
    let gone = RefCell::new(0);
    std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| scope.spawn(|| icloud.change(&Change::Favorite(true), &names("a b"))))
            .collect();
        for thread in threads {
            *gone.borrow_mut() += 2 - thread.join().unwrap().done.len();
        }
    });
    assert_eq!(asked("/validate"), before + 1);
    // They all change the same photos, so some of them can come too late.
    assert!(*gone.borrow() < 8);

    // Advanced Data Protection needs the user's device, but only when they ask for it.
    fake().protected = true;
    let said = RefCell::new(Vec::new());
    let tell = |words: &str| said.borrow_mut().push(words.to_owned());
    let locked = trouble(icloud.connect().unwrap_err());
    assert!(locked.contains("Advanced Data Protection"), "{locked}");
    assert!(icloud.sign_in_page().is_none() && fake().steps.is_empty());
    let error = icloud.unlock(&tell).unwrap_err().to_string();
    assert!(error.contains("Access iCloud Data on the Web"), "{error}");
    assert!(said.borrow().is_empty());
    {
        let mut fake = fake();
        fake.steps.clear();
        fake.allowed_after = Some(1);
    }
    icloud.unlock(&tell).unwrap();
    assert_eq!(said.borrow().len(), 1);
    let steps = [
        "requestWebAccessState",
        "enableDeviceConsentForPCS",
        "requestWebAccessState",
        "generateSessionIdToken",
        "requestPCS",
    ];
    assert_eq!(fake().steps, steps);
    assert_eq!(icloud.connect().unwrap(), "me@example.com");
    assert_eq!(update(&mut known).photos, ["a"]);
    // That ends after a while. Then the user's device still remembers it.
    fake().key = "new".into();
    let locked = trouble(known.update(&icloud, &notes).unwrap_err());
    assert!(locked.contains("Advanced Data Protection"), "{locked}");
    icloud.unlock(&tell).unwrap();
    icloud.connect().unwrap();
    assert_eq!(said.borrow().len(), 1);
    icloud.unlock(&tell).unwrap();
    assert_eq!(asked("requestPCS"), 2);

    // Once Apple doesn't want the sign-in any more, the user has to do it again.
    icloud.connect().unwrap();
    fake().over = true;
    let over = trouble(known.update(&icloud, &notes).unwrap_err());
    assert!(over.contains("no longer accepts"), "{over}");
    assert!(icloud.sign_in_page().is_some());
    icloud.sign_out().unwrap();
    fake().over = false;
    assert_eq!(
        trouble(icloud.connect().unwrap_err()),
        "Sign in to iCloud Photos"
    );

    // Nothing that opens anything is in the notes.
    for entry in fs::read_dir(&notes).unwrap() {
        let content = fs::read(entry.unwrap().path()).unwrap();
        for secret in ["icloud-content", "WEBAUTH", "key"] {
            let found = content
                .windows(secret.len())
                .any(|w| w == secret.as_bytes());
            assert!(!found, "{secret}");
        }
    }
    icloud.stop();
    assert!(icloud.connect().is_err());
}
