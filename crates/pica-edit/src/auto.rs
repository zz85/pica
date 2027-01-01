//! One click to a better photo. Sets ordinary sliders, so the user can see what
//! was done and change it.

use crate::{
    Edit, Pixels, Slider,
    color::{apply, decode, encode, luma, oklab, white_balance},
};

/// Improves light and color, going by a small version of the photo. Leaves
/// everything else alone.
pub fn enhance(edit: &mut Edit, pixels: &Pixels) {
    let light: Vec<[f32; 3]> = pixels
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .step_by((pixels.rgba.len() / 4 / 40_000).max(1))
        .map(|p| [p[0], p[1], p[2]].map(|v| decode(v as f32 / 255.0)))
        .collect();
    if light.is_empty() {
        return;
    }
    let mut set = |slider, value: f32| edit.adjust.set(slider, (value * 100.0).round() / 100.0);

    let (temperature, tint) = neutral(&light);
    set(Slider::TEMPERATURE, temperature);
    set(Slider::TINT, tint);

    let mut tones: Vec<f32> = light.iter().map(|&c| encode(luma(c))).collect();
    tones.sort_unstable_by(f32::total_cmp);
    let at = |part: f32| tones[((tones.len() - 1) as f32 * part) as usize];

    // Exposure goes for the middle, but only part of the way, because dark and
    // light photos may be meant that way. The brightest parts limit it.
    let middle = at(0.5).max(0.05);
    let wanted = (decode(0.46) / decode(middle)).log2() * 0.45;
    let room = (1.0 / decode(at(0.98)).max(0.02)).log2() + 0.35;
    let exposure = wanted.clamp(-0.25, 1.2).min(room.max(0.0));
    // Not darker if there's no white in it yet.
    let least = if at(0.995) < 0.96 { 0.0 } else { exposure };
    let exposure = exposure.max(least);
    let exposure = if exposure.abs() < 0.08 { 0.0 } else { exposure };
    set(Slider::EXPOSURE, exposure);

    // Where tones end up after that, roughly.
    let after = |tone: f32| encode((decode(tone) * exposure.exp2()).min(1.0));
    let dark = tones.iter().filter(|&&t| after(t) < 0.2).count() as f32 / tones.len() as f32;
    let bright = tones.iter().filter(|&&t| after(t) > 0.85).count() as f32 / tones.len() as f32;
    set(Slider::SHADOWS, ((dark - 0.12) * 1.1).clamp(0.0, 0.45));
    set(
        Slider::HIGHLIGHTS,
        -((bright - 0.08) * 1.4).clamp(0.0, 0.45),
    );

    // Stretches a photo that has no black or white.
    let (black, white) = (after(at(0.005)), after(at(0.995)));
    let blacks = -((black - 0.02) / 0.2 / (1.0 - black).powi(3)).clamp(0.0, 0.9) * 0.7;
    let whites = ((0.97 - white) / 0.25 / white.powi(3).max(0.1)).clamp(0.0, 0.9) * 0.7;
    set(Slider::BLACKS, blacks);
    set(Slider::WHITES, whites);

    let chroma = light.iter().map(|&c| {
        let [_, a, b] = oklab(c);
        a.hypot(b)
    });
    let chroma = chroma.sum::<f32>() / light.len() as f32;
    // A black and white photo stays that way.
    let dull = ((0.09 - chroma) * 4.0).clamp(0.0, 0.3);
    set(Slider::VIBRANCE, if chroma < 0.006 { 0.0 } else { dull });
}

/// Finds the light that makes things that are nearly gray look gray. Goes only
/// part of the way: evening light should stay warm.
fn neutral(light: &[[f32; 3]]) -> (f32, f32) {
    const NONE: (f32, f32) = (0.0, 0.0);
    // Dark and light grays apart. A pale sky is no reason to change the rest.
    let mut sums = [[0.0; 3]; 2];
    let mut counts = [0; 2];
    for &c in light {
        let [l, a, b] = oklab(c);
        if (0.25..0.95).contains(&l) && a.hypot(b) < 0.06 {
            let half = (l > 0.6) as usize;
            sums[half] = [0, 1, 2].map(|i| sums[half][i] + c[i] / luma(c).max(1e-3));
            counts[half] += 1;
        }
    }
    if counts[0].min(counts[1]) * 20 < light.len() {
        return NONE;
    }
    let grays = [0, 1].map(|i| sums[i].map(|v| v / counts[i] as f32 * 0.2));
    let casts = grays.map(|gray| {
        let [_, a, b] = oklab(gray);
        (a, b)
    });
    let agree = casts[0].0 * casts[1].0 + casts[0].1 * casts[1].1;
    let strength = casts.map(|(a, b)| a.hypot(b));
    let (weaker, gray) = if strength[0] < strength[1] {
        (strength[0], grays[0])
    } else {
        (strength[1], grays[1])
    };
    if weaker < 0.006 || agree < 0.8 * strength[0] * strength[1] {
        return NONE;
    }
    let left = |temperature: f32, tint: f32| {
        let [_, a, b] = oklab(apply(&white_balance(temperature, tint), gray));
        a.hypot(b)
    };
    let (mut best, mut step) = ((0.0f32, 0.0f32), 0.4f32);
    while step > 0.005 {
        let around = [
            (0.0, 0.0),
            (step, 0.0),
            (-step, 0.0),
            (0.0, step),
            (0.0, -step),
        ];
        let next = around
            .map(|by| {
                (
                    (best.0 + by.0).clamp(-1.0, 1.0),
                    (best.1 + by.1).clamp(-1.0, 1.0),
                )
            })
            .into_iter()
            .min_by(|a, b| left(a.0, a.1).total_cmp(&left(b.0, b.1)))
            .unwrap_or(best);
        if next == best {
            step /= 2.0;
        }
        best = next;
    }
    (best.0 * 0.6, best.1 * 0.6)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enhanced(color: impl Fn(u32, u32) -> [u8; 3]) -> Edit {
        let mut edit = Edit::default();
        enhance(&mut edit, &Pixels::from_fn(200, 100, color));
        edit
    }

    #[test]
    fn a_good_photo_is_left_alone() {
        let edit = enhanced(|x, _| [(x * 255 / 199) as u8; 3]);
        for slider in Slider::all() {
            assert!(
                edit.adjust.get(slider).abs() < 0.12,
                "{} {edit:?}",
                slider.key()
            );
        }
    }

    #[test]
    fn a_dark_photo_gets_lighter_and_a_flat_one_gets_contrast() {
        let dark = enhanced(|x, _| [(x / 4) as u8; 3]).adjust;
        assert!(dark.get(Slider::EXPOSURE) > 0.5 && dark.get(Slider::SHADOWS) > 0.1);
        let flat = enhanced(|x, _| [100 + (x / 4) as u8; 3]).adjust;
        assert!(flat.get(Slider::BLACKS) < -0.3 && flat.get(Slider::WHITES) > 0.3);
        let bright = enhanced(|x, _| [255 - (x / 4) as u8; 3]).adjust;
        assert!(bright.get(Slider::EXPOSURE) < -0.1 && bright.get(Slider::SHADOWS) == 0.0);
    }

    #[test]
    fn a_color_cast_is_reduced() {
        let level = |x: u32| 60 + (x / 2) as u8;
        let blue = enhanced(|x, _| [level(x), level(x), level(x) + 14]).adjust;
        assert!(blue.get(Slider::TEMPERATURE) > 0.05, "{blue:?}");
        let green = enhanced(|x, _| [level(x), level(x) + 14, level(x)]).adjust;
        assert!(green.get(Slider::TINT) > 0.05, "{green:?}");
        // All one strong color isn't a cast.
        let red = enhanced(|x, _| [level(x) + 90, 30, 30]).adjust;
        assert_eq!(red.get(Slider::TEMPERATURE), 0.0);
    }
}
