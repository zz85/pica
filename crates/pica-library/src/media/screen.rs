//! What a screen has to be told for a color, if it isn't one that takes everything for sRGB.

use moxcms::{ColorProfile, Layout, RenderingIntent, TransformOptions};

/// How many steps there are for red, green and blue each.
const STEPS: usize = 33;

/// What to tell a screen with this profile for [`STEPS`]³ colors of Display P3, all of them
/// with their curves. Red changes first and blue last, and each has a fourth number that
/// means nothing. None if that's the same as for sRGB, or if the profile is of no use.
pub fn colors_of(profile: &[u8]) -> Option<Vec<[f32; 4]>> {
    let screen = ColorProfile::new_from_slice(profile).ok()?;
    let (own, usual) = (table(&screen)?, table(&ColorProfile::new_srgb())?);
    let far = |(a, b): (&[f32; 4], &[f32; 4])| (0..3).any(|i| (a[i] - b[i]).abs() > 1.0 / 255.0);
    own.iter().zip(&usual).any(far).then_some(own)
}

fn table(screen: &ColorProfile) -> Option<Vec<[f32; 4]>> {
    let step = |n: usize| n as f32 / (STEPS - 1) as f32;
    let all: Vec<f32> = (0..STEPS.pow(3))
        .flat_map(|n| {
            let (red, green) = (n % STEPS, n / STEPS % STEPS);
            [step(red), step(green), step(n / STEPS / STEPS), 1.0]
        })
        .collect();
    let options = TransformOptions {
        rendering_intent: RenderingIntent::RelativeColorimetric,
        ..TransformOptions::default()
    };
    let wide = ColorProfile::new_display_p3();
    let transform = wide.create_transform_f32(Layout::Rgba, screen, Layout::Rgba, options);
    let mut seen = vec![0.0; all.len()];
    transform.ok()?.transform(&all, &mut seen).ok()?;
    let clean = |color: &[f32; 4]| {
        color.map(|n| {
            if n.is_finite() {
                n.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
    };
    Some(seen.as_chunks().0.iter().map(clean).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(table: &[[f32; 4]], [r, g, b]: [usize; 3]) -> [f32; 3] {
        let [r, g, b, _] = table[(b * STEPS + g) * STEPS + r];
        [r, g, b]
    }

    fn is(found: [f32; 3], wanted: [f32; 3]) {
        let near = |(a, b): (f32, f32)| (a - b).abs() < 0.006;
        let all = found.into_iter().zip(wanted).all(near);
        assert!(all, "{found:?} instead of {wanted:?}");
    }

    #[test]
    fn screens_are_told_what_their_profiles_say() {
        let (top, half) = (STEPS - 1, STEPS / 2);
        // What nobody has to do anything for.
        assert!(colors_of(&ColorProfile::new_srgb().encode().unwrap()).is_none());
        for broken in [&b""[..], b"not a profile", &[0; 4096]] {
            assert!(colors_of(broken).is_none());
        }

        // A screen that shows all of Display P3 gets everything as it is.
        let same = colors_of(&ColorProfile::new_display_p3().encode().unwrap()).unwrap();
        for color in [[0, 0, 0], [top, 0, 0], [half, 7, top], [3, top, 20]] {
            is(at(&same, color), color.map(|n| n as f32 / top as f32));
        }

        // One with more green than red, and with a curve of its own.
        let adobe = colors_of(&ColorProfile::new_adobe_rgb().encode().unwrap()).unwrap();
        is(at(&adobe, [0, 0, 0]), [0.0; 3]);
        is(at(&adobe, [top; 3]), [1.0; 3]);
        // Half of sRGB's curve is 0.214 of the light.
        is(at(&adobe, [half; 3]), [0.214f32.powf(1.0 / 2.2); 3]);
        let green = at(&adobe, [0, top, 0]);
        assert!(
            green[1] > 0.95 && (0.3..0.7).contains(&green[0]),
            "{green:?}"
        );
    }
}
