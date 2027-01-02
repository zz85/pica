//! Google Photos against a made-up service on this computer. Nothing here
//! reads the Keychain or leaves the machine.
//!
//! It has its own few lines for Google's messages, so that a mistake in the
//! crate's can't hide.

mod server;

use flate2::{Compression, write::GzEncoder};
use pica_cloud::{
    Change, Digest, Item, Kind, Service, Size, Trouble, Upload,
    google::Google,
    pretend::{Known, News},
};
use server::{Reply, Request};
use sha1::{Digest as _, Sha1};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    io::Write,
    sync::{Arc, Mutex},
};

/// An inner message, a text, or anything else that has a length.
fn part(field: u64, value: impl AsRef<[u8]>) -> Vec<u8> {
    let value = value.as_ref();
    let length = varint(value.len() as u64);
    [varint(field << 3 | 2), length, value.to_vec()].concat()
}

fn int(field: u64, value: i64) -> Vec<u8> {
    [varint(field << 3), varint(value as u64)].concat()
}

fn fixed(field: u64, value: [u8; 4]) -> Vec<u8> {
    [varint(field << 3 | 5), value.to_vec()].concat()
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while value > 127 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
    out
}

/// A message at the end of a path.
fn deep(path: &[u64], inner: impl AsRef<[u8]>) -> Vec<u8> {
    let start = inner.as_ref().to_vec();
    path.iter().rev().fold(start, |inner, n| part(*n, inner))
}

/// Everything in a request, with numbers as text.
fn fields(mut data: &[u8]) -> Vec<(u64, Vec<u8>)> {
    fn number(data: &mut &[u8]) -> u64 {
        let mut value = 0;
        for shift in (0..).step_by(7) {
            let byte = data[0];
            *data = &data[1..];
            value |= u64::from(byte & 127) << shift;
            if byte < 128 {
                break;
            }
        }
        value
    }
    let mut found = Vec::new();
    while !data.is_empty() {
        let tag = number(&mut data);
        let value = number(&mut data);
        let value = match tag & 7 {
            0 => value.to_string().into_bytes(),
            2 => {
                let (value, rest) = data.split_at(value as usize);
                data = rest;
                value.to_vec()
            }
            kind => panic!("unexpected kind {kind}"),
        };
        found.push((tag >> 3, value));
    }
    found
}

fn all(data: &[u8], path: &[u64]) -> Vec<Vec<u8>> {
    let (first, rest) = path.split_first().unwrap();
    let here = fields(data).into_iter().filter(|(n, _)| n == first);
    here.flat_map(|(_, value)| match rest {
        [] => vec![value],
        rest => all(&value, rest),
    })
    .collect()
}

fn texts(data: &[u8], path: &[u64]) -> Vec<String> {
    let text = |value| String::from_utf8(value).unwrap();
    all(data, path).into_iter().map(text).collect()
}

/// The only one, or nothing.
fn text(data: &[u8], path: &[u64]) -> String {
    let mut all = texts(data, path);
    assert!(all.len() < 2, "several at {path:?}");
    all.pop().unwrap_or_default()
}

#[derive(Clone, Default)]
struct Photo {
    key: String,
    twin: String,
    name: String,
    content: Vec<u8>,
    clip: Vec<u8>,
    /// How long it is in milliseconds, if it's a video.
    length: Option<i64>,
    /// An album that has a copy of it.
    copy_in: Option<String>,
    favorite: bool,
    archived: bool,
    trashed: bool,
    /// More about it, as it is.
    more: Vec<u8>,
}

impl Photo {
    fn new(key: &str, content: &[u8]) -> Self {
        Self {
            key: key.into(),
            twin: format!("twin:{key}"),
            name: format!("{key}.jpg"),
            content: content.into(),
            ..Self::default()
        }
    }

    fn write(&self) -> Vec<u8> {
        let mut about = [
            part(4, &self.name),
            int(7, 1_700_000_000_000),
            int(8, 3_600_000),
            int(9, 1_700_000_100_000),
            int(10, self.content.len() as i64),
            deep(&[13, 1], Sha1::digest(&self.content)),
            deep(&[21, 1], &self.twin),
            deep(&[30], int(1, 1)),
            self.more.clone(),
        ]
        .concat();
        for (field, on) in [(29, self.archived), (31, self.favorite)] {
            about.extend(deep(&[field], int(1, if on { 1 } else { 2 })));
        }
        if self.trashed {
            about.extend(deep(&[16], int(3, 1_700_000_200_000)));
        }
        if let Some(album) = &self.copy_in {
            about.extend([deep(&[1, 1], album), part(5, int(1, 27))].concat());
        }
        let camera = [part(1, "Canon"), part(2, "Canon EOS R5"), int(6, 200)];
        let shot = [
            part(3, "RF24-70mm F2.8 L IS USM"),
            fixed(4, 35f32.to_le_bytes()),
            fixed(5, 2.8f32.to_le_bytes()),
            fixed(7, 0.004f32.to_le_bytes()),
            camera.concat(),
        ]
        .concat();
        let still = [int(1, 6000), int(2, 4000), part(5, shot)].concat();
        let mut kind = match self.length {
            None => [int(1, 1), deep(&[2, 1, 9], still)].concat(),
            Some(length) => {
                let about = [int(1, length), int(4, 1920), int(5, 1080)].concat();
                let video = [deep(&[2, 9], still), part(4, about)].concat();
                [int(1, 2), part(3, video)].concat()
            }
        };
        if !self.clip.is_empty() {
            kind.extend(deep(&[5, 2, 4], int(1, 3000)));
        }
        let position = [
            fixed(1, 525_200_000i32.to_le_bytes()),
            fixed(2, (-134_050_000i32).to_le_bytes()),
        ];
        let place = [deep(&[2, 1], "Berlin"), part(3, "berlin")].concat();
        let place = [part(1, position.concat()), part(5, place)].concat();
        [
            part(1, &self.key),
            part(2, about),
            part(5, kind),
            part(17, place),
        ]
        .concat()
    }
}

#[derive(Default)]
struct Fake {
    /// Works once.
    cookie: String,
    /// The phone's sign-in that counts.
    lasting: String,
    phones: Vec<String>,
    /// What each host was told about who asks, and the phones that asked for access.
    names: BTreeSet<(String, String)>,
    numbers: BTreeSet<String>,
    /// The access tokens that count.
    tokens: Vec<String>,
    issued: usize,
    /// What has changed, in order. These go into a list as they are.
    log: Vec<Vec<u8>>,
    photos: Vec<Photo>,
    /// Doesn't know where a list was any more.
    forgetful: bool,
    /// Answers this instead, once.
    failing: Option<(u16, &'static str)>,
    /// Takes a new photo, and then hangs up.
    hang_up: bool,
    uploads: Vec<Vec<u8>>,
    asked: Vec<String>,
}

impl Fake {
    fn log(&mut self, photo: &Photo) {
        self.log.push(part(2, photo.write()));
    }

    fn change(&mut self, twins: &[String], change: impl Fn(&mut Photo)) {
        let mut photos = std::mem::take(&mut self.photos);
        for photo in photos.iter_mut().filter(|p| twins.contains(&p.twin)) {
            change(photo);
            self.log(photo);
        }
        self.photos = photos;
    }
}

fn answer(fake: &mut Fake, request: &Request) -> Option<Reply> {
    let url = url::Url::parse(&request.url).unwrap();
    let query: HashMap<_, _> = url.query_pairs().into_owned().collect();
    let (host, path) = (url.host_str().unwrap(), url.path());
    fake.asked.push(format!("{} {host}{path}", request.method));
    let name = (host.into(), request.header("user-agent").into());
    fake.names.insert(name);
    let body = &request.body;
    let fine = |body: Vec<u8>| Some(Reply::new(200, body));
    if path == "/auth" {
        let form: HashMap<_, _> = url::form_urlencoded::parse(body).into_owned().collect();
        let refuse = || Some(Reply::new(403, "Error=BadAuthentication\n"));
        if host == "android.clients.google.com" {
            if form["Token"] != std::mem::take(&mut fake.cookie) {
                return refuse();
            }
            fake.phones.push(form["androidId"].clone());
            fake.lasting = format!("aas_et/{}", fake.phones.len());
            let token = &fake.lasting;
            return fine(format!("Token={token}\nEmail=Me@Example.com\n").into());
        }
        assert_eq!(host, "android.googleapis.com");
        assert_eq!(request.header("device"), form["androidId"]);
        fake.numbers.insert(form["androidId"].clone());
        if form["Token"] != fake.lasting || form["Email"] != "Me@Example.com" {
            return refuse();
        }
        fake.issued += 1;
        let token = format!("ya29.{}", fake.issued);
        fake.tokens.push(token.clone());
        return fine(format!("Auth={token}\nExpiry=99999999999\n").into());
    }
    let authorization = request.header("authorization");
    if host == "lh3.googleusercontent.com" {
        // The link is all it takes, so nothing else may be sent along.
        assert_eq!((authorization, request.header("cookie")), ("", ""));
        if let Some(key) = path.strip_prefix("/again/") {
            let link = format!("/{key}");
            return Some(Reply::new(302, "").with("Location", link));
        }
        let (key, clip) = match path[1..].strip_suffix("=clip") {
            Some(key) => (key, true),
            None => (&path[1..], false),
        };
        let photo = fake.photos.iter().find(|p| p.key == key)?;
        return fine(match clip {
            true => photo.clip.clone(),
            false => photo.content.clone(),
        });
    }
    let token = authorization.strip_prefix("Bearer ").unwrap();
    if !fake.tokens.iter().any(|t| t == token) {
        return Some(Reply::new(401, ""));
    }
    if let Some((status, why)) = fake.failing.take() {
        return Some(Reply::new(status, [int(1, 9), part(2, why)].concat()));
    }
    assert!(request.header("user-agent").contains("Pixel 8"));
    match host {
        "ap2.googleusercontent.com" => {
            let (key, size) = path.strip_prefix("/gpa/").unwrap().split_once('=').unwrap();
            let size = size.strip_prefix("k-sg-w").unwrap();
            let (size, rest) = size.split_once("-h").unwrap();
            assert_eq!(rest, format!("{size}-rj-no"));
            let size = if size == "600" { "" } else { size };
            return fine([b"\xff\xd8\xff", key.as_bytes(), size.as_bytes()].concat());
        }
        "photos.googleapis.com" => {
            assert_eq!(path, "/data/upload/uploadmedia/interactive");
            if request.method == "PUT" {
                let number: usize = query["upload_id"].parse().unwrap();
                let announced = &fake.uploads[number];
                let sum: [u8; 20] = Sha1::digest(body).into();
                assert_eq!(announced[..20], sum);
                assert_eq!(announced[20..], body.len().to_be_bytes());
                fake.uploads[number] = body.clone();
                // It has to come back as it is, also what isn't known.
                let receipt = [int(1, 2), part(2, [number as u8, 0xff]), int(9, 5)];
                return fine(receipt.concat());
            }
            let sum = request.header("x-goog-hash").strip_prefix("sha1=").unwrap();
            let mut announced = from_base64(sum);
            let size: u64 = text(body, &[7]).parse().unwrap();
            assert_eq!(request.header("x-upload-content-length"), size.to_string());
            announced.extend(size.to_be_bytes());
            fake.uploads.push(announced);
            let id = (fake.uploads.len() - 1).to_string();
            return Some(Reply::new(200, "").with("X-GUploader-UploadID", id));
        }
        "photosdata-pa.googleapis.com" => {}
        _ => panic!("unexpected request to {}", request.url),
    }
    assert_eq!(request.header("content-type"), "application/x-protobuf");
    assert_eq!(request.header("x-goog-ext-174067345-bin"), "CgIIAg==");
    let what = path.rsplit('/').next().unwrap();
    match what {
        "18047484249733410717" => list(fake, request),
        "5084965799730810217" => {
            let sum = &all(body, &[1, 1, 1])[0];
            let mut photos = fake.photos.iter();
            let found = photos.find(|p| Sha1::digest(&p.content)[..] == sum[..]);
            fine(found.map_or(Vec::new(), |p| deep(&[1, 2, 2, 1], &p.key)))
        }
        "16538846908252377752" => add(fake, body),
        "8386163679468898444" => {
            assert_eq!(text(body, &[8, 3]), "Pixel 8");
            let name = text(body, &[1]);
            let album = [part(1, "made"), deep(&[2, 5], name)].concat();
            fake.log.push(part(3, album));
            fill(fake, "made", &texts(body, &[4, 1, 1]));
            fine(deep(&[1, 1], "made"))
        }
        "484917746253879292" => {
            fill(fake, &text(body, &[2]), &texts(body, &[1]));
            fine(Vec::new())
        }
        "5144645502632292153" => {
            let on = text(body, &[2, 1]) == "1";
            fake.change(&[text(body, &[1, 2])], |photo| photo.favorite = on);
            fine(Vec::new())
        }
        "6715446385130606868" => {
            for one in all(body, &[1]) {
                let on = text(&one, &[2, 1]) == "1";
                fake.change(&[text(&one, &[1])], |photo| photo.archived = on);
            }
            fine(Vec::new())
        }
        "17490284929287180316" => {
            let on = match (&*text(body, &[2]), &*text(body, &[4])) {
                ("1", "1") => true,
                ("3", "2") => false,
                // Two would delete them for good.
                other => panic!("{other:?} isn't about the trash"),
            };
            fake.change(&texts(body, &[3]), |photo| photo.trashed = on);
            fine(Vec::new())
        }
        "PhotosPrepareDownload" => {
            let key = text(body, &[1, 1, 1]);
            let photo = fake.photos.iter().find(|p| p.key == key).unwrap();
            let host = match &*photo.key {
                "astray" => "https://example.org",
                _ => "https://lh3.googleusercontent.com",
            };
            let link = format!("{host}/again/{key}");
            let mut links = match photo.length {
                // With edits, if it had any, and as it was.
                None => part(
                    2,
                    [part(5, format!("{link}=edited")), part(6, link)].concat(),
                ),
                Some(_) => part(3, part(5, link)),
            };
            // A Pixel's is in the same file.
            if !photo.clip.is_empty() && key != "pixel" {
                for (kind, name) in [(2, "other"), (1, "clip")] {
                    let link = deep(&[2, 5], format!("{host}/{key}={name}"));
                    links.extend(part(5, [int(1, kind), link].concat()));
                }
            }
            fine(deep(&[1, 5], links))
        }
        _ => panic!("unexpected request to {}", request.url),
    }
}

/// Two changes at a time, since the last list or from the start.
fn list(fake: &mut Fake, request: &Request) -> Option<Reply> {
    let body = &request.body;
    let (since, page) = (text(body, &[1, 6]), text(body, &[1, 4]));
    if !since.is_empty() && std::mem::take(&mut fake.forgetful) {
        return Some(Reply::new(400, part(2, "sync token is too old")));
    }
    let start = |token: &str| token[1..].parse::<usize>().unwrap();
    let from = match (&*page, &*since) {
        ("", "") => 0,
        ("", since) => start(since),
        (page, _) => start(page),
    };
    let to = fake.log.len().min(from + 2);
    let mut answer = fake.log[from..to].concat();
    if to < fake.log.len() {
        answer.extend(part(1, format!("p{to}")));
    }
    if page.is_empty() {
        answer.extend(part(6, format!("s{}", fake.log.len())));
        // The first time, there's a second round with nothing new in it.
        answer.extend(int(7, if since.is_empty() { 2 } else { 1 }));
    }
    let answer = part(1, answer);
    if request.header("accept-encoding") != "gzip" || from % 4 == 0 {
        return Some(Reply::new(200, answer));
    }
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed.write_all(&answer).unwrap();
    Some(Reply::new(200, packed.finish().unwrap()))
}

fn add(fake: &mut Fake, body: &[u8]) -> Option<Reply> {
    assert_eq!(
        (text(body, &[2, 3]), text(body, &[2, 4])),
        ("Pixel 8".into(), "Google".into())
    );
    // The original, at full quality.
    assert_eq!(
        (text(body, &[1, 7]), text(body, &[1, 10])),
        ("3".into(), "1".into())
    );
    let sent = |receipt: Vec<u8>, sum: Vec<u8>| {
        assert_eq!(text(&receipt, &[9]), "5");
        let number = all(&receipt, &[2])[0][0] as usize;
        let content = fake.uploads[number].clone();
        assert_eq!(Sha1::digest(&content)[..], sum[..]);
        content
    };
    let content = sent(all(body, &[1, 1]).remove(0), all(body, &[1, 3]).remove(0));
    let clip = all(body, &[1, 24]).pop();
    let clip = clip.map(|clip| sent(all(&clip, &[1]).remove(0), all(&clip, &[2]).remove(0)));
    // 2026-01-31T12:00:00 by the clock of whoever runs this, give or take a day.
    let when = if clip.is_some() { 5 } else { 4 };
    let when: i64 = text(body, &[1, when, 1]).parse().unwrap();
    assert!((when - 1_769_860_800).abs() < 86_400, "{when}");
    let photo = Photo {
        name: text(body, &[1, 2]),
        clip: clip.unwrap_or_default(),
        ..Photo::new(&format!("new{}", fake.photos.len()), &content)
    };
    let answer = deep(&[1, 3], photo.write());
    fake.log(&photo);
    fake.photos.push(photo);
    let hung_up = std::mem::take(&mut fake.hang_up);
    let mut reply = Reply::new(200, answer);
    reply.cut = hung_up.then_some(3);
    Some(reply)
}

fn fill(fake: &mut Fake, album: &str, keys: &[String]) {
    for key in keys {
        let photo = fake.photos.iter().find(|p| p.key == *key).unwrap();
        let copy = Photo {
            key: format!("{key}-in-{album}"),
            copy_in: Some(album.into()),
            ..photo.clone()
        };
        fake.log(&copy);
    }
}

fn from_base64(text: &str) -> Vec<u8> {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let text = text.trim_end_matches('=');
    let mut bits = String::new();
    for c in text.bytes() {
        let digit = digits.iter().position(|d| *d == c).unwrap();
        bits += &format!("{digit:06b}");
    }
    let (bytes, _) = bits.as_bytes().as_chunks::<8>();
    let byte = |b: &[u8; 8]| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 2).unwrap();
    bytes.iter().map(byte).collect()
}

#[test]
fn a_library_is_opened_listed_changed_and_filled() {
    let temp = tempfile::tempdir().unwrap();
    let fake = Arc::new(Mutex::new(Fake {
        cookie: "oauth2_4/first-cookie".into(),
        ..Fake::default()
    }));
    let own = fake.clone();
    server::start(temp.path(), move |request| {
        // A failed check in there must not hide behind a closed connection.
        let mut fake = own.lock().unwrap_or_else(|_| std::process::abort());
        answer(&mut fake, request)
    });
    let asked = |name: &str| {
        let fake = fake.lock().unwrap();
        fake.asked.iter().filter(|a| a.contains(name)).count()
    };
    let moving = b"\0\0\0\x14ftypqt  it moves";
    {
        let mut fake = fake.lock().unwrap();
        let mut a = Photo::new("a", b"first");
        let mut live = Photo::new("live", b"stands still");
        (a.favorite, live.clip) = (true, moving.to_vec());
        let mut small = Photo::new("small", b"made smaller");
        small.more = [deep(&[35], int(3, 1)), deep(&[13, 1], [7; 20])].concat();
        let mut partner = Photo::new("partner", b"theirs");
        partner.more = deep(&[30], int(1, 3));
        let mut damaged = Photo::new("damaged", b"broken");
        damaged.more = deep(&[13, 1], [8; 20]);
        let astray = Photo::new("astray", b"elsewhere");
        let mut film = Photo::new("film", b"it goes on and on");
        (film.name, film.length) = ("film.mp4".into(), Some(61_500));
        let inside = format!("GCamera:MicroVideoOffset=\"{}\" ", moving.len());
        let mut pixel = Photo::new("pixel", &[inside.as_bytes(), moving].concat());
        pixel.clip = moving.to_vec();
        fake.photos = vec![a, live, small, partner, damaged, astray, film, pixel];
        for photo in fake.photos.clone() {
            fake.log(&photo);
        }
        let album = [part(1, "trip"), deep(&[2, 5], "Trip")].concat();
        let empty = [part(1, "memories"), deep(&[2, 5], "Memories")].concat();
        fake.log.push(part(3, album));
        fake.log.push(part(3, empty));
        fill(&mut fake, "trip", &["a".into(), "live".into()]);
    }

    // Nobody is signed in yet.
    let google = Google::forgetful();
    assert!(
        google
            .sign_in_page()
            .unwrap()
            .starts_with("https://accounts.google.com/")
    );
    let error = google.connect().unwrap_err();
    assert_eq!(
        error.downcast::<Trouble>().unwrap().0,
        "Sign in to Google Photos"
    );
    assert!(google.sign_in("not a cookie\nat all").is_err());
    assert_eq!(asked("/auth"), 0);
    let error = google.sign_in("oauth2_4/somebody-elses").unwrap_err();
    assert!(error.to_string().contains("works once"), "{error}");
    fake.lock().unwrap().cookie = "oauth2_4/first-cookie".into();
    let owner = google.sign_in(" oauth_token=oauth2_4/first-cookie; ");
    assert_eq!(owner.unwrap(), "me@example.com");
    assert_eq!(google.sign_in_page(), None);
    assert_eq!(google.connect().unwrap(), "me@example.com");
    let page = google.page("AF1Qip_x-1:twin").unwrap();
    assert_eq!(page, "https://photos.google.com/photo/AF1Qip_x-1");
    assert!(google.page("a/b:twin").is_err() && !google.can_share());

    // The list comes in pages, and only what's the user's own counts.
    let notes = temp.path().join("notes");
    fs::create_dir(&notes).unwrap();
    let mut arrived = Vec::new();
    let mut pages = 0;
    let first_list = google
        .list(&notes, None, &mut |photos| {
            pages += usize::from(!photos.is_empty());
            arrived.extend(photos);
            Ok(())
        })
        .unwrap();
    assert!(pages > 1);
    assert!(first_list.whole);
    arrived.sort_by(|a, b| a.id.cmp(&b.id));
    // Whoever lost what came in gets it again, from the notes.
    let mut known = Known::default();
    let news = known.update(&google, &notes).unwrap();
    assert!(news.whole);
    let items: Vec<Item> = known.items.values().cloned().collect();
    let ids: Vec<&str> = items.iter().map(|item| &*item.id).collect();
    let id = |key: &str| format!("{key}:twin:{key}");
    assert_eq!(arrived, items);
    assert_eq!(
        ids,
        ["a", "astray", "damaged", "film", "live", "pixel", "small"].map(id)
    );
    let first = &items[0];
    assert_eq!((&*first.name, first.size), ("a.jpg", 5));
    assert_eq!(
        first.digest,
        Some(Digest::Sha1(Sha1::digest(b"first").into()))
    );
    assert_eq!(first.taken, Some(1_700_003_600_000));
    assert_eq!(first.camera.as_deref(), Some("Canon EOS R5"));
    assert_eq!((first.aperture, first.iso), (Some(2.8), Some(200)));
    assert_eq!(
        (first.focal_length, first.exposure),
        (Some(35.0), Some(0.004))
    );
    assert_eq!(first.lens.as_deref(), Some("RF24-70mm F2.8 L IS USM"));
    assert_eq!(first.position, Some((52.52, -13.405)));
    assert!(first.favorite && !first.hidden && !first.trashed);
    assert_eq!(first.seconds, None);
    assert!(items[6].reduced && !items[4].reduced);
    let film = &items[3];
    assert_eq!((&*film.name, film.seconds), ("film.mp4", Some(61.5)));
    assert_eq!((film.width, film.height), (1920, 1080));
    assert_eq!(film.camera.as_deref(), Some("Canon EOS R5"));
    assert_eq!(known.albums.len(), 1);
    let (album, members) = known.albums.values().next().unwrap();
    assert_eq!((&*album.name, album.photos), ("Trip", 2));
    assert_eq!(*members, ["a", "live"].map(id));
    let places = google.groups().unwrap();
    assert_eq!((&*places[0].name, places[0].photos), ("Berlin", 7));
    assert_eq!(google.members(Kind::Place, "berlin").unwrap().len(), 7);
    assert_eq!(
        google.about(&id("a")).unwrap().place.as_deref(),
        Some("Berlin")
    );

    // Next time, it only tells what's new.
    let before = asked("18047484249733410717");
    fake.lock().unwrap().log.push(part(
        9,
        part(1, [int(1, 1), deep(&[2, 1], "damaged")].concat()),
    ));
    let news = known.update(&google, &notes).unwrap();
    assert_eq!(news, News::default());
    assert_eq!(known.items.len(), 6);
    assert_eq!(asked("18047484249733410717"), before + 1);
    // Unless it has forgotten what we know. Then it tells everything.
    fake.lock().unwrap().forgetful = true;
    let news = known.update(&google, &notes).unwrap();
    assert!(!news.whole && known.items.len() == 6, "{news:?}");
    assert!(asked("18047484249733410717") > before + 5);

    // Previews and originals.
    assert_eq!(
        google.picture(&id("a"), Size::Small, true).unwrap(),
        b"\xff\xd8\xffa"
    );
    for (size, wide) in [(Size::Screen(3072), "3072"), (Size::Full(40_000), "16383")] {
        let picture = google.picture(&id("a"), size, true).unwrap();
        assert_eq!(picture, [b"\xff\xd8\xffa", wide.as_bytes()].concat());
    }
    let folder = temp.path().join("downloads");
    fs::create_dir(&folder).unwrap();
    let saved = google.download(&id("a"), &folder, &|_| true).unwrap();
    assert!(saved.whole);
    assert_eq!(fs::read(&saved.file).unwrap(), b"first");
    let saved = google.download(&id("live"), &folder, &|_| true).unwrap();
    assert!(saved.whole);
    assert_eq!(fs::read(saved.file.with_extension("mov")).unwrap(), moving);
    assert!(
        google
            .download(&id("small"), &folder, &|_| true)
            .unwrap()
            .whole
    );
    // Only what moves, or else the file that has it inside.
    assert!(google.moves(&id("live")) && !google.moves(&id("a")) && !google.moves("x"));
    let clip = google.clip(&id("live"), &folder, &|_| true).unwrap();
    assert_eq!(clip, folder.join("clip.mov"));
    assert_eq!(fs::read(clip).unwrap(), moving);
    let pixel = google.clip(&id("pixel"), &folder, &|_| true).unwrap();
    assert_eq!(pixel, folder.join("pixel.jpg"));
    let part = pica_cloud::motion::inside(&pixel).unwrap().unwrap();
    assert_eq!(fs::read(pixel).unwrap()[part.start as usize..], *moving);
    let pixel = google.download(&id("pixel"), &folder, &|_| true).unwrap();
    assert!(pixel.whole);
    // A video is one file, and whoever wanted it can have enough.
    let film = id("film");
    let saved = google.download(&film, &folder, &|_| true).unwrap();
    assert!(saved.whole && saved.file.ends_with("film.mp4"));
    assert_eq!(fs::read(&saved.file).unwrap(), b"it goes on and on");
    assert!(google.download(&film, &folder, &|_| false).is_err());
    let error = google
        .download(&id("astray"), &folder, &|_| true)
        .unwrap_err();
    assert!(
        error.to_string().contains("somewhere unexpected"),
        "{error}"
    );
    assert!(google.download("nothing:x", &folder, &|_| true).is_err());
    assert_eq!(asked("example.org"), 0);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 8);

    // What the user does to photos, and back.
    let state = |known: &Known, key: &str| {
        let item = &known.items[&id(key)];
        (item.favorite, item.hidden, item.trashed)
    };
    let both = ["a", "live"].map(id);
    for (change, expected) in [
        (Change::Favorite(false), (false, false, false)),
        (Change::Hidden(true), (false, true, false)),
        (Change::Trashed(true), (false, true, true)),
        (Change::Trashed(false), (false, true, false)),
        (Change::Hidden(false), (false, false, false)),
        (Change::Favorite(true), (true, false, false)),
    ] {
        assert!(google.can(&change));
        let outcome = google.change(&change, &both);
        assert!(outcome.error.is_none(), "{:?}", outcome.error);
        assert_eq!(outcome.done.len(), 2);
        let news = known.update(&google, &notes).unwrap();
        assert!(!news.whole && both.iter().all(|id| news.photos.contains(id)));
        let states = (state(&known, "a"), state(&known, "live"));
        assert_eq!(states, (expected, expected));
    }
    let (made, outcome) = google.new_album("Best", &both[..1]).unwrap();
    assert_eq!((&*made, outcome.done.len()), ("made", 1));
    let inside = |inside| Change::Album {
        id: "made".into(),
        inside,
    };
    assert_eq!(google.change(&inside(true), &both[1..]).done, both[1..]);
    known.update(&google, &notes).unwrap();
    let mut albums = known.albums.values();
    let best = albums.find(|(album, _)| album.name == "Best");
    assert_eq!(best.unwrap().1.len(), 2);
    // This isn't known, so it doesn't try.
    assert!(!google.can(&inside(false)));
    assert!(google.change(&inside(false), &both).error.is_some());

    // Uploads.
    let file = temp.path().join("IMG_9.HEIC");
    fs::write(&file, "from this Mac").unwrap();
    let upload = Upload {
        file: file.clone(),
        name: "IMG_9.HEIC".into(),
        taken: Some(1_769_860_800_000),
        clip: None,
    };
    let sent = google.upload(&upload).unwrap();
    assert!(!sent.was_there);
    known.update(&google, &notes).unwrap();
    assert!(known.items.contains_key(&sent.id));
    let again = google.upload(&upload).unwrap();
    assert!(again.was_there);
    let clip = temp.path().join("IMG_10.MOV");
    fs::write(&clip, moving).unwrap();
    fs::write(&file, "a live one").unwrap();
    let live = Upload {
        clip: Some(clip),
        ..upload.clone()
    };
    assert!(google.upload(&live).unwrap().with_clip);
    assert_eq!(fake.lock().unwrap().photos.last().unwrap().clip, moving);
    // It got there, although the connection broke. It mustn't be there twice.
    fs::write(&file, "in a tunnel").unwrap();
    fake.lock().unwrap().hang_up = true;
    let count = fake.lock().unwrap().photos.len();
    google.upload(&upload).unwrap();
    assert_eq!(fake.lock().unwrap().photos.len(), count + 1);
    fs::write(&file, "one too many").unwrap();
    google.picture(&id("a"), Size::Small, true).unwrap();
    fake.lock().unwrap().failing = Some((403, "The account is out of storage"));
    let error = google.upload(&upload).unwrap_err();
    assert!(error.to_string().contains("out of storage"), "{error}");

    // An access token runs out, which nobody notices.
    let issued = fake.lock().unwrap().issued;
    fake.lock().unwrap().tokens.clear();
    google.picture(&id("a"), Size::Small, true).unwrap();
    assert_eq!(fake.lock().unwrap().issued, issued + 1);
    // Google ends the sign-in. The user can renew it, as the same phone.
    {
        let mut fake = fake.lock().unwrap();
        fake.tokens.clear();
        fake.lasting = "something else".into();
    }
    let error = google.picture(&id("a"), Size::Small, true).unwrap_err();
    let error = error.downcast::<Trouble>().unwrap().0;
    assert!(error.contains("no longer accepts"), "{error}");
    assert!(google.sign_in_page().is_some());
    fake.lock().unwrap().cookie = "oauth2_4/second-cookie".into();
    google.sign_in("oauth2_4/second-cookie").unwrap();
    assert_eq!(google.sign_in_page(), None);
    google.connect().unwrap();
    google.picture(&id("a"), Size::Small, true).unwrap();
    let phones = fake.lock().unwrap().phones.clone();
    assert_eq!(phones.len(), 2);
    assert_eq!(phones[0], phones[1]);

    // Each host always hears the same name, and they're of one phone: a sign-in
    // that seems to move to another one could be taken for stolen.
    let (names, numbers) = {
        let fake = fake.lock().unwrap();
        (fake.names.clone(), fake.numbers.clone())
    };
    assert_eq!(numbers, BTreeSet::from([phones[0].clone()]));
    let photos = "com.google.android.apps.photos/49029607 (Linux; U; Android 9; en_US; Pixel 8; \
                  Build/PQ2A.190205.001; Cronet/127.0.6510.5) (gzip)";
    let expected = [
        ("android.clients.google.com", "GoogleAuth/1.4"),
        (
            "android.googleapis.com",
            "GoogleAuth/1.4 (Pixel 8 PQ2A.190205.001)",
        ),
        ("ap2.googleusercontent.com", photos),
        // Links to originals, which need no sign-in.
        ("lh3.googleusercontent.com", "photo-browser/1"),
        ("photos.googleapis.com", photos),
        ("photosdata-pa.googleapis.com", photos),
    ];
    let expected = expected.map(|(host, name)| (host.into(), name.into()));
    assert_eq!(names, BTreeSet::from(expected));
    google.sign_out().unwrap();
    assert!(google.sign_in_page().is_some() && google.connect().is_err());
    google.stop();
    assert!(google.picture(&id("a"), Size::Small, true).is_err());
}
