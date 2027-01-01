//! Faces that Pica has found, and whose they are.
//!
//! A person is an album of Pica's own. It has faces in it instead of photos, so a
//! photo that's only looked at isn't kept because somebody is on it.

use super::{Album, Catalog, albums::PICA, id, slot};
use anyhow::Result;
use pica_cloud::Kind;
use pica_models::Place;
use rusqlite::params;

/// Added in version 11.
pub(super) const FACES: &str = "
-- Faces in photos. What each looks like is in a file of its own, by its number.
CREATE TABLE face (
    -- One more than its place in there. Never another's, as undoing refers to it.
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    photo INTEGER NOT NULL REFERENCES photo ON DELETE CASCADE,
    left REAL NOT NULL,          -- these are parts of the photo's width and height
    top REAL NOT NULL,
    width REAL NOT NULL,
    height REAL NOT NULL,
    clear REAL NOT NULL,         -- pica_models::Face
    person INTEGER REFERENCES album ON DELETE SET NULL,
    told INTEGER NOT NULL        -- whether the user said whose it is
) STRICT;
CREATE INDEX face_photo ON face (photo);
CREATE INDEX face_person ON face (person) WHERE person IS NOT NULL;
-- Photos that were searched for faces, also if there are none.
CREATE TABLE faced (
    photo INTEGER PRIMARY KEY REFERENCES photo ON DELETE CASCADE
) STRICT;
-- Who a face isn't, because the user said so.
CREATE TABLE stranger (
    face INTEGER NOT NULL REFERENCES face ON DELETE CASCADE,
    person INTEGER NOT NULL REFERENCES album ON DELETE CASCADE,
    PRIMARY KEY (face, person)
) STRICT, WITHOUT ROWID;
CREATE INDEX stranger_person ON stranger (person);
-- People that the user doesn't want to see.
CREATE TABLE ignored (
    person INTEGER PRIMARY KEY REFERENCES album ON DELETE CASCADE
) STRICT;
-- Which photos are in what's Pica's own.
CREATE VIEW own_member AS
    SELECT album, photo FROM album_photo
    UNION ALL SELECT person, photo FROM face WHERE person IS NOT NULL;
";

/// A face and whose it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub photo: u32,
    pub place: Place,
    pub clear: f32,
    pub person: Option<i64>,
    /// The user said so.
    pub told: bool,
}

/// Somebody in the user's photos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: i64,
    /// Empty as long as nobody has said it.
    pub name: String,
    pub ignored: bool,
}

/// What the catalog had to say about people before the user said something else, so
/// that it can be taken back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Before {
    /// Whose some faces were, and whether the user had said so.
    pub faces: Vec<(u32, Option<i64>, bool)>,
    pub people: Vec<Person>,
    /// Whether it was known that a face isn't somebody's.
    pub strangers: Vec<(u32, i64, bool)>,
}

impl Catalog {
    /// Every face, with its number.
    pub fn faces(&self) -> Result<Vec<(u32, Face)>> {
        let mut query = self.db.prepare(
            "SELECT id, photo, left, top, width, height, clear, person, told FROM face ORDER BY id",
        )?;
        let rows = query.query_map([], |r| {
            let face = Face {
                photo: slot(r.get(1)?),
                place: Place {
                    left: r.get(2)?,
                    top: r.get(3)?,
                    width: r.get(4)?,
                    height: r.get(5)?,
                },
                clear: r.get(6)?,
                person: r.get(7)?,
                told: r.get(8)?,
            };
            Ok((slot(r.get(0)?), face))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Photos that were searched for faces.
    pub fn faced(&self) -> Result<Vec<u32>> {
        let mut query = self.db.prepare("SELECT photo FROM faced")?;
        let rows = query.query_map([], |r| Ok(slot(r.get(0)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records the faces of a photo in place of those it had. Returns their numbers.
    pub fn set_faces(&self, photo: u32, faces: &[(Place, f32)]) -> Result<Vec<u32>> {
        self.forget_faces(photo)?;
        self.db
            .prepare_cached("INSERT INTO faced VALUES (?)")?
            .execute([id(photo)])?;
        let mut add = self.db.prepare_cached(
            "INSERT INTO face (photo, left, top, width, height, clear, told)
             VALUES (?, ?, ?, ?, ?, ?, 0) RETURNING id",
        )?;
        let add = |(place, clear): &(Place, f32)| {
            let Place {
                left,
                top,
                width,
                height,
            } = place;
            let row = params![id(photo), left, top, width, height, clear];
            Ok(slot(add.query_row(row, |r| r.get(0))?))
        };
        faces.iter().map(add).collect()
    }

    /// The photo has another picture now.
    pub fn forget_faces(&self, photo: u32) -> Result<()> {
        for query in [
            "UPDATE album SET photos = photos - 1, asked = asked - 1
             WHERE id IN (SELECT person FROM face WHERE photo = ?)",
            "DELETE FROM face WHERE photo = ?",
            "DELETE FROM faced WHERE photo = ?",
        ] {
            self.db.prepare_cached(query)?.execute([id(photo)])?;
        }
        Ok(())
    }

    /// Gives the faces of one photo to another, unless that has some already.
    pub(super) fn move_faces(&self, to: i64, from: i64) -> Result<()> {
        let moved = self
            .db
            .prepare_cached("UPDATE OR IGNORE faced SET photo = ?1 WHERE photo = ?2")?
            .execute([to, from])?;
        if moved > 0 {
            self.db
                .prepare_cached("UPDATE face SET photo = ?1 WHERE photo = ?2")?
                .execute([to, from])?;
        }
        Ok(())
    }

    /// Everyone that Pica knows, with and without a name.
    pub fn own_people(&self) -> Result<Vec<Person>> {
        let mut query = self.db.prepare_cached(
            "SELECT album.id, album.name, person IS NOT NULL FROM album
                 JOIN volume ON volume.id = volume LEFT JOIN ignored ON person = album.id
             WHERE uuid = ? AND kind = ? ORDER BY album.id",
        )?;
        let rows = query.query_map(params![PICA, Kind::Person.number()], |r| {
            Ok(Person {
                id: r.get(0)?,
                name: r.get(1)?,
                ignored: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn new_person(&self, name: &str) -> Result<i64> {
        self.new_own(Kind::Person, name)
    }

    /// Changes who somebody is. If they're gone, they come back.
    pub fn set_person(&self, person: &Person) -> Result<()> {
        let volume = self.volume(PICA, "Pica")?;
        self.db
            .prepare_cached(
                "INSERT INTO album (id, volume, kind, node, name, photos, asked)
                 VALUES (?1, ?2, ?3, ?1, ?4, 0, 0)
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name",
            )?
            .execute(params![
                person.id,
                volume,
                Kind::Person.number(),
                person.name
            ])?;
        let ignore = match person.ignored {
            true => "INSERT OR IGNORE INTO ignored VALUES (?)",
            false => "DELETE FROM ignored WHERE person = ?",
        };
        self.db.prepare_cached(ignore)?.execute([person.id])?;
        Ok(())
    }

    /// Says whose some faces are.
    pub fn set_faces_of(&self, faces: &[u32], person: Option<i64>, told: bool) -> Result<()> {
        let mut set = self
            .db
            .prepare_cached("UPDATE face SET person = ?, told = ? WHERE id = ?")?;
        for face in faces {
            set.execute(params![person, told, id(*face)])?;
        }
        Ok(())
    }

    /// Says that a face isn't somebody's, or that nobody knows.
    pub fn set_stranger(&self, face: u32, person: i64, is_one: bool) -> Result<()> {
        let set = match is_one {
            true => {
                "INSERT OR IGNORE INTO stranger
                 SELECT face.id, album.id FROM face, album WHERE face.id = ? AND album.id = ?"
            }
            false => "DELETE FROM stranger WHERE face = ? AND person = ?",
        };
        self.db.prepare_cached(set)?.execute([id(face), person])?;
        Ok(())
    }

    /// Faces, and who they aren't.
    pub fn strangers(&self) -> Result<Vec<(u32, i64)>> {
        let mut query = self.db.prepare("SELECT face, person FROM stranger")?;
        let rows = query.query_map([], |r| Ok((slot(r.get(0)?), r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Forgets those who aren't on any photo. Nobody should need them any more, because
    /// somebody else can get their number.
    pub fn forget_nobody(&self) -> Result<()> {
        self.db
            .prepare_cached(
                "DELETE FROM album WHERE volume = ?1 AND kind = ?2
                 AND NOT EXISTS (SELECT 1 FROM face WHERE person = album.id)",
            )?
            .execute(params![self.own_volume()?, Kind::Person.number()])?;
        Ok(())
    }

    /// Counts on how many photos everyone is.
    pub fn count_people(&self) -> Result<()> {
        self.db
            .prepare_cached(
                "UPDATE album SET (photos, asked) =
                     (SELECT COUNT(DISTINCT photo), COUNT(DISTINCT photo) FROM face
                      WHERE person = album.id)
                 WHERE volume = ?1 AND kind = ?2",
            )?
            .execute(params![self.own_volume()?, Kind::Person.number()])?;
        Ok(())
    }

    /// Everyone who has a name, also those that only a cloud library knows. The same
    /// one can be there several times.
    pub fn named_people(&self) -> Result<Vec<(i64, String)>> {
        let mut query = self
            .db
            .prepare_cached("SELECT id, name FROM album WHERE kind = ? AND name <> ''")?;
        let rows = query.query_map([Kind::Person.number()], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many people there are to see: those with a name, and those without who are
    /// on so many photos at least.
    pub fn count_shown_people(&self, least: usize) -> Result<u32> {
        Ok(self
            .db
            .prepare_cached(
                "SELECT COUNT(*) FROM album WHERE volume = ? AND kind = ?
                 AND photos >= IIF(name = '', ?, 1)
                 AND NOT EXISTS (SELECT 1 FROM ignored WHERE person = album.id)",
            )?
            .query_row(
                params![self.own_volume()?, Kind::Person.number(), least as i64],
                |r| r.get(0),
            )?)
    }

    /// Those of a cloud library that are on some of the same photos as somebody, with
    /// how many. Photos that are in no such library don't count.
    pub fn people_with(&self, photos: &[u32]) -> Result<Vec<(Album, u32)>> {
        let mut query = self.db.prepare_cached(
            "SELECT album.id, album.volume, album.name, album.photos FROM file
                 JOIN album_file ON file = file.id JOIN album ON album.id = album
             WHERE photo = ? AND kind = ? AND album.name <> '' GROUP BY album.id",
        )?;
        let mut all: Vec<(Album, u32)> = Vec::new();
        for photo in photos {
            let row = params![id(*photo), Kind::Person.number()];
            let rows = query.query_map(row, |r| {
                Ok(Album {
                    id: r.get(0)?,
                    volume: r.get(1)?,
                    kind: Kind::Person,
                    node: String::new(),
                    name: r.get(2)?,
                    photos: r.get(3)?,
                    outdated: false,
                })
            })?;
            for album in rows {
                let album = album?;
                match all.iter_mut().find(|(known, _)| known.id == album.id) {
                    Some((_, count)) => *count += 1,
                    None => all.push((album, 1)),
                }
            }
        }
        all.sort_by_key(|(album, count)| (std::cmp::Reverse(*count), album.id));
        Ok(all)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Found, Stamp};
    use super::*;
    use std::path::Path;

    const SOMEWHERE: Place = Place {
        left: 0.25,
        top: 0.5,
        width: 0.125,
        height: 0.25,
    };

    /// With photos that are only looked at.
    fn catalog(photos: u8) -> (Catalog, i64) {
        let catalog = Catalog::open(Path::new(":memory:")).unwrap();
        let volume = catalog.volume("ABC", "Photos").unwrap();
        for at in 0..photos {
            let found = Found {
                path: format!("{at}.jpg"),
                stamp: Stamp {
                    size: 1,
                    modified: 2,
                },
                content: [at; 16],
                taken: i64::from(at) * 1000,
                dated: crate::dates::Origin::Camera,
                digests: Vec::new(),
                details: Default::default(),
            };
            catalog.record(volume, &found).unwrap();
        }
        (catalog, volume)
    }

    fn counts(c: &Catalog) -> Vec<u32> {
        let mut query =
            c.db.prepare("SELECT photos FROM album ORDER BY id")
                .unwrap();
        let rows = query.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn faces_belong_to_a_photo_and_to_somebody() {
        let (c, volume) = catalog(3);
        let one = c
            .set_faces(0, &[(SOMEWHERE, 20.0), (SOMEWHERE, 9.0)])
            .unwrap();
        let more = c.set_faces(1, &[(SOMEWHERE, 21.0)]).unwrap();
        assert!(c.set_faces(2, &[]).unwrap().is_empty());
        assert_eq!((one, more), (vec![0, 1], vec![2]));
        assert_eq!(c.faced().unwrap(), [0, 1, 2]);
        let ada = c.new_person("Ada").unwrap();
        let bob = c.new_person("").unwrap();
        c.set_faces_of(&[0, 1, 2], Some(ada), false).unwrap();
        c.set_faces_of(&[1], Some(bob), true).unwrap();
        c.set_stranger(1, ada, true).unwrap();
        // Nobody has this face, or knows this person.
        c.set_stranger(9, ada, true).unwrap();
        c.set_stranger(0, 99, true).unwrap();
        assert_eq!(c.strangers().unwrap(), [(1, ada)]);
        let faces = c.faces().unwrap();
        let whose = |at: usize| (faces[at].1.photo, faces[at].1.person, faces[at].1.told);
        assert_eq!(whose(0), (0, Some(ada), false));
        assert_eq!(whose(1), (0, Some(bob), true));
        assert_eq!((faces[2].1.place, faces[2].1.clear), (SOMEWHERE, 21.0));
        c.count_people().unwrap();
        assert_eq!(counts(&c), [2, 1]);

        // Those without a name have to be there more often to be shown.
        let shown = |least| c.count_shown_people(least).unwrap();
        assert_eq!((shown(1), shown(2)), (2, 1));
        let person = |id, name: &str, ignored| Person {
            id,
            name: name.into(),
            ignored,
        };
        c.set_person(&person(ada, "Ada", true)).unwrap();
        c.set_person(&person(bob, "Bob", false)).unwrap();
        assert_eq!(shown(2), 1);
        let everyone = c.own_people().unwrap();
        assert_eq!(
            everyone,
            [person(ada, "Ada", true), person(bob, "Bob", false)]
        );
        let named = [(ada, "Ada".to_owned()), (bob, "Bob".to_owned())];
        assert_eq!(c.named_people().unwrap(), named);
        // They aren't among the albums, and nobody's photos are kept because of them.
        assert!(c.own_albums().unwrap().is_empty());
        assert_eq!(c.photos_in_album(ada).unwrap(), [0, 1]);

        // A photo takes its faces with it, and what's known about them.
        c.forget_faces(0).unwrap();
        assert_eq!((counts(&c), c.faces().unwrap().len()), (vec![1, 0], 1));
        assert!(c.strangers().unwrap().is_empty());
        c.forget_nobody().unwrap();
        assert_eq!(c.own_people().unwrap(), [person(ada, "Ada", true)]);
        c.forget(volume, "1.jpg").unwrap();
        assert!(c.drop_photo(1).unwrap().is_some());
        assert_eq!((c.faces().unwrap(), c.faced().unwrap()), (vec![], vec![2]));

        // Somebody who's gone comes back when that's undone.
        c.set_person(&person(bob, "Bob", false)).unwrap();
        assert!(c.own_people().unwrap().contains(&person(bob, "Bob", false)));
    }

    #[test]
    fn faces_go_with_their_photo_when_two_turn_out_to_be_one() {
        let (c, _) = catalog(3);
        c.set_faces(1, &[(SOMEWHERE, 20.0)]).unwrap();
        c.move_faces(id(0), id(1)).unwrap();
        assert_eq!(c.faces().unwrap()[0].1.photo, 0);
        assert_eq!(c.faced().unwrap(), [0]);
        // It has some already.
        c.set_faces(2, &[(SOMEWHERE, 30.0), (SOMEWHERE, 31.0)])
            .unwrap();
        c.move_faces(id(0), id(2)).unwrap();
        let of: Vec<u32> = c.faces().unwrap().iter().map(|face| face.1.photo).collect();
        assert_eq!(of, [0, 2, 2]);
    }
}
