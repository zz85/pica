//! Photos that have their moving part in the same file, after the picture. Pixels and
//! Galaxies make them like that.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    ops::Range,
    path::Path,
};

/// What a photo says about itself is near its start, within so many bytes.
const ABOUT: u64 = 256 << 10;

/// Where the moving part of a photo is in its file, if it's there.
pub fn inside(photo: &Path) -> io::Result<Option<Range<u64>>> {
    let mut file = File::open(photo)?;
    let end = file.metadata()?.len();
    let mut about = Vec::new();
    (&file).take(ABOUT).read_to_end(&mut about)?;
    let length = length(&String::from_utf8_lossy(&about));
    let Some(start) = length.and_then(|length| end.checked_sub(length)) else {
        return Ok(None);
    };
    // Apps that change a photo may leave the movie out, but not what's said about it.
    let mut head = [0; 8];
    file.seek(SeekFrom::Start(start))?;
    let is_movie = file.read_exact(&mut head).is_ok() && &head[4..] == b"ftyp";
    Ok(is_movie.then_some(start..end))
}

/// How long the movie is at the end of a photo, going by the photo's XMP.
fn length(about: &str) -> Option<u64> {
    let number = |text: &str, name: &str| {
        let (_, rest) = text.split_once(name)?;
        let rest = rest.trim_start_matches(['=', '"', '\'', '>', ' ']);
        let end = rest.find(|c: char| !c.is_ascii_digit());
        rest[..end.unwrap_or(rest.len())].parse().ok()
    };
    // It lists what's in the file. This comes up in other places, too.
    let listed = about.match_indices("MotionPhoto").find_map(|(at, _)| {
        let item = &about[about[..at].rfind("<rdf:li")?..];
        number(&item[..item.find("</rdf:li")?], "Item:Length")
    });
    // That's what it was called at first.
    listed.or_else(|| number(about, "GCamera:MicroVideoOffset"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVIE: &[u8] = b"\0\0\0\x14ftypisom  it moves";

    fn photo(xmp: &str, movie: &[u8]) -> Option<Range<u64>> {
        let file = tempfile::NamedTempFile::new().unwrap();
        let data = [b"\xff\xd8\xff\xe1", xmp.as_bytes(), &[0xfe; 999], movie];
        std::fs::write(file.path(), data.concat()).unwrap();
        let found = inside(file.path()).unwrap();
        let size = file.path().metadata().unwrap().len();
        found.inspect(|found| assert_eq!(*found, size - MOVIE.len() as u64..size))
    }

    #[test]
    fn a_movie_is_found_after_the_picture() {
        let length = MOVIE.len();
        let now = format!(
            r#"<rdf:Description GCamera:MotionPhoto="1"><dc:subject><rdf:li>a</rdf:li></dc:subject>
            <rdf:li rdf:parseType="Resource"><Container:Item Item:Mime="image/jpeg"
             Item:Semantic="Primary" Item:Length="7"/></rdf:li><rdf:li rdf:parseType="Resource">
            <Container:Item Item:Length="{length}" Item:Semantic="MotionPhoto"/></rdf:li>"#
        );
        let before = format!(r#"GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{length}""#);
        for xmp in [now, before] {
            assert!(photo(&xmp, MOVIE).is_some(), "{xmp}");
            // It was taken out, and the photo doesn't know.
            assert_eq!(photo(&xmp, b""), None);
        }
        assert_eq!(photo("", MOVIE), None);
        assert_eq!(photo("GCamera:MicroVideoOffset=\"99999999\"", MOVIE), None);
        assert_eq!(photo("GCamera:MicroVideoOffset=\"2\"", MOVIE), None);
    }
}
