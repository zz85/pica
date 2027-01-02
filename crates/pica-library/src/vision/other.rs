//! Says what's in photos without anything from the system: Pica's own models have looked
//! at them already, and this only makes sense of what they said.

use crate::{
    glance::{Glance, Hearsay, Print, came_out},
    subject::Subject,
};
use anyhow::{Context as _, Result};
use pica_models::{Meaning, Place, taste};
use std::sync::LazyLock;

/// What a photo is worth, going by what it means and how sharp it is.
pub fn glance(_: &[u8], sharp: f32, heard: &Hearsay) -> Result<Glance> {
    /// From here on, more isn't better.
    const SHARP: f32 = 1.5;
    /// What it costs if nothing is sharp at all. The model sees photos so small that it
    /// hardly notices.
    const BLURRED: f32 = 0.6;
    let meaning = heard.meaning.as_ref();
    let meaning = meaning.context("no model has looked at this photo")?;
    let blurred = (1.0 - sharp / SHARP).max(0.0);
    Ok(Glance {
        beauty: (taste::beauty(meaning) - BLURRED * blurred).max(-1.0),
        is_note: taste::is_note(meaning),
        faces: came_out(&heard.faces),
        print: print_of(meaning),
        ..Glance::default()
    })
}

const NUMBERS: usize = Meaning::SIZE;
/// Always the same, because prints are kept.
static DIRECTIONS: LazyLock<Vec<[i32; NUMBERS]>> = LazyLock::new(|| {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut sign = || {
        // Xorshift.
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        if state >> 63 == 0 { 1 } else { -1 }
    };
    let mut one = || std::array::from_fn(|_| sign());
    (0..256).map(|_| one()).collect()
});

/// Asks in 256 random directions which way a meaning points.
fn print_of(meaning: &[i8; NUMBERS]) -> Print {
    let mut bits = [0; 4];
    for (at, signs) in DIRECTIONS.iter().enumerate() {
        let one = |(value, sign): (&i8, &i32)| i32::from(*value) * sign;
        let sum: i32 = meaning.iter().zip(signs).map(one).sum();
        bits[at / 64] |= u64::from(sum > 0) << (at % 64);
    }
    Print(bits)
}

/// What a photo is of: the people on it, if Pica knows where they are. Of anything else,
/// the middle is closer to what people look at than simple ways to find what stands out.
pub fn subject(_: &[u8], faces: &[Place]) -> Result<Option<Subject>> {
    let part = |face: &Place| {
        let (left, top) = (face.left.clamp(0.0, 1.0), face.top.clamp(0.0, 1.0));
        Subject {
            x: left.into(),
            y: top.into(),
            width: ((face.left + face.width).clamp(0.0, 1.0) - left).into(),
            height: ((face.top + face.height).clamp(0.0, 1.0) - top).into(),
            people: true,
        }
    };
    Ok(Subject::of_people(faces.iter().map(part).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the pretend model says about one color.
    fn meaning(color: [u8; 3]) -> [i8; NUMBERS] {
        let photo = pica_edit::Pixels::from_fn(8, 8, |_, _| color);
        pica_models::pretend::look(&photo).0
    }

    fn face(left: f32, height: f32, clear: f32) -> (Place, f32) {
        let place = Place {
            left,
            top: 0.25,
            width: height / 2.0,
            height,
        };
        (place, clear)
    }

    #[test]
    fn what_a_photo_means_says_what_it_is_worth() {
        let (snow, sea) = (meaning([240; 3]), meaning([40, 90, 200]));
        let look = |meaning, sharp, faces| {
            let heard = Hearsay {
                meaning: Some(meaning),
                faces,
            };
            glance(&[], sharp, &heard).unwrap()
        };
        let sharp = look(snow, 2.5, Vec::new());
        assert_eq!(sharp, look(snow, 1.6, Vec::new()));
        assert!((-1.0..=1.0).contains(&sharp.beauty) && !sharp.is_note);
        assert_eq!(sharp.faces, None);
        // The same out of focus is worse, and still of the same thing.
        let blurred = look(snow, 0.3, Vec::new());
        assert!(blurred.beauty < sharp.beauty - 0.4);
        assert_eq!(blurred.print.apart(sharp.print), 0);
        assert!(look(sea, 2.5, Vec::new()).print.apart(sharp.print) > 40);
        // People count for more the larger and clearer they are.
        let came_out = |faces| look(snow, 2.5, faces).faces.unwrap();
        let (near, far) = (face(0.1, 0.4, 24.0), face(0.7, 0.1, 24.0));
        let vague = face(0.1, 0.4, 16.0);
        assert!(came_out(vec![near]) > came_out(vec![far]));
        assert!(came_out(vec![near]) > came_out(vec![near, far]));
        assert!(came_out(vec![near, far]) > came_out(vec![vague, far]));
        // Nobody can say anything about what no model has seen.
        assert!(glance(&[], 2.5, &Hearsay::default()).is_err());
    }

    #[test]
    fn people_are_the_subject_but_not_those_far_away() {
        let places = |faces: &[(Place, f32)]| faces.iter().map(|f| f.0).collect::<Vec<_>>();
        let (one, two, far) = (
            face(0.1, 0.4, 20.0),
            face(0.5, 0.3, 20.0),
            face(0.9, 0.1, 20.0),
        );
        let found = subject(&[], &places(&[one, two, far])).unwrap().unwrap();
        assert!(found.people);
        assert!((found.x - 0.1).abs() < 1e-6 && (found.width - 0.55).abs() < 1e-6);
        assert!((found.y - 0.25).abs() < 1e-6 && (found.height - 0.4).abs() < 1e-6);
        // Half of this one is outside.
        let edge = subject(&[], &places(&[face(0.9, 0.4, 20.0)])).unwrap();
        assert!((edge.unwrap().width - 0.1).abs() < 1e-6);
        assert_eq!(subject(&[], &[]).unwrap(), None);
    }
}
