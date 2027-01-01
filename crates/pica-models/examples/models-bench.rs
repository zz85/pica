//! Measures the models: how fast they are, and how often they're right.
//!
//! ```text
//! models-bench speed <models> <photos>      how long each takes
//! models-bench captions <models> <photos>   what it writes about them
//! models-bench look <models> <photos> <to>  what each photo means, as a file
//! models-bench read <models> <lines> <to>   the same for each line of a text
//! models-bench things <models>              what THINGS mean, for the assets
//! models-bench faces <models> <photos> <to> all faces in photos, as a file of lines
//! ```

use anyhow::{Context as _, Result, bail};
use pica_edit::Pixels;
use pica_models::{Eye, Faces, Meaning, Reader, THINGS, Writer};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["speed", models, photos] => speed(models.as_ref(), photos.as_ref()),
        ["captions", models, photos] => captions(models.as_ref(), photos.as_ref()),
        ["look", models, photos, to] => look(models.as_ref(), photos.as_ref(), to.as_ref()),
        ["read", models, lines, to] => read(models.as_ref(), lines.as_ref(), to.as_ref()),
        ["things", models] => things(models.as_ref()),
        ["faces", models, photos, to] => faces(models.as_ref(), photos.as_ref(), to.as_ref()),
        _ => bail!("see the top of models-bench.rs"),
    }
}

fn photos(folder: &Path) -> Result<Vec<PathBuf>> {
    let mut all = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in folder.read_dir()? {
            let path = entry?.path();
            let kind = path.extension().and_then(|kind| kind.to_str());
            match kind {
                _ if path.is_dir() => folders.push(path),
                Some("jpg" | "jpeg" | "png") => all.push(path),
                _ => (),
            }
        }
    }
    all.sort();
    Ok(all)
}

/// Opens a photo no larger than the thumbnails that Pica has.
fn open(path: &Path) -> Result<Pixels> {
    let photo = image::open(path).with_context(|| path.display().to_string())?;
    let photo = photo.thumbnail(512, 512).to_rgba8();
    Ok(Pixels {
        width: photo.width(),
        height: photo.height(),
        rgba: photo.into_raw(),
    })
}

fn ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

fn speed(models: &Path, folder: &Path) -> Result<()> {
    let photos: Vec<Pixels> = photos(folder)?
        .iter()
        .take(48)
        .map(|path| open(path))
        .collect::<Result<_>>()?;
    for threads in [1, 2, 4, 6] {
        for batch in [1, 8] {
            let mut eye = Eye::open(models, threads)?;
            eye.look(&photos[..1])?;
            let started = Instant::now();
            for photos in photos.chunks(batch) {
                eye.look(photos)?;
            }
            let each = ms(started) / photos.len() as f64;
            println!("photos: {threads} threads, {batch} at once: {each:.1} ms each");
        }
    }
    let started = Instant::now();
    let mut reader = Reader::open(models, 4)?;
    println!("words: opened in {:.0} ms", ms(started));
    for words in ["a dog", "two boats in a harbor at sunset"] {
        let started = Instant::now();
        reader.read(words)?;
        println!("words: \"{words}\" in {:.1} ms", ms(started));
    }
    Ok(())
}

fn captions(models: &Path, folder: &Path) -> Result<()> {
    let started = Instant::now();
    let mut writer = Writer::open(models, 6)?;
    println!("opened in {:.0} ms", ms(started));
    for path in photos(folder)? {
        let photo = open(&path)?;
        let started = Instant::now();
        let caption = writer.describe(&photo, || true);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        println!("{name} {:.0} ms: {caption:?}", ms(started));
    }
    Ok(())
}

fn look(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    let mut eye = Eye::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    let mut largest = 0;
    for paths in photos(folder)?.chunks(8) {
        let photos: Vec<Pixels> = paths.iter().map(|path| open(path)).collect::<Result<_>>()?;
        for meaning in eye.look(&photos)? {
            largest = largest.max(
                meaning
                    .0
                    .iter()
                    .map(|n| n.unsigned_abs())
                    .max()
                    .unwrap_or(0),
            );
            all.extend(meaning.0.map(|number| number as u8));
        }
    }
    println!("the largest number is {largest}");
    Ok(std::fs::write(to, all)?)
}

fn read(models: &Path, lines: &Path, to: &Path) -> Result<()> {
    let mut reader = Reader::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    for line in std::fs::read_to_string(lines)?.lines() {
        all.extend(reader.read(line)?.0.map(|number| number as u8));
    }
    Ok(std::fs::write(to, all)?)
}

fn things(models: &Path) -> Result<()> {
    let mut reader = Reader::open(models, 4)?;
    let mut all: Vec<u8> = Vec::new();
    for thing in &THINGS {
        let phrases = thing.phrases.iter().map(|words| reader.read(words));
        let meaning = Meaning::of_all(&phrases.collect::<Result<Vec<_>>>()?)?;
        all.extend(meaning.0.map(|number| number as u8));
    }
    let to = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/things.i8");
    Ok(std::fs::write(to, all)?)
}

/// For each face its photo, place, how sure and how clear it is, and what it looks like.
fn faces(models: &Path, folder: &Path, to: &Path) -> Result<()> {
    let started = Instant::now();
    let mut faces = Faces::open(models, 4)?;
    println!("opened in {:.0} ms", ms(started));
    let mut lines = String::new();
    let (mut count, mut took) = (0, 0.0);
    let photos = photos(folder)?;
    for path in &photos {
        let photo = open(path)?;
        let started = Instant::now();
        let found = faces.find(&photo, 0.0)?;
        took += ms(started);
        count += found.len();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        for face in found {
            let place = face.place;
            let place = [place.left, place.top, place.width, place.height];
            let look = face.look.0.map(|n| n.to_string()).join(" ");
            let (sure, clear) = (face.sure, face.clear);
            lines += &format!("{name}\t{place:?}\t{sure:.3}\t{clear:.2}\t{look}\n");
        }
    }
    let each = took / photos.len().max(1) as f64;
    println!(
        "{count} faces in {} photos, {each:.1} ms each",
        photos.len()
    );
    Ok(std::fs::write(to, lines)?)
}
