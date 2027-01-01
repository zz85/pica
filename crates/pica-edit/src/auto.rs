//! One click to a better photo. Sets ordinary sliders, so the user can see what
//! was done and change it.

use crate::{
    Edit, Pixels, Slider,
    color::{apply, decode, encode, luma, oklab, white_balance},
};

/// How many tones are remembered of a photo.
const TONES: usize = 256;

/// What can be improved with one click.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fix {
    Brightness,
    Contrast,
    Color,
}

impl Fix {
    /// In this order, because contrast depends on how bright it gets.
    pub const ALL: [Self; 3] = [Self::Brightness, Self::Contrast, Self::Color];

    pub fn label(self) -> &'static str {
        match self {
            Self::Brightness => "Brightness",
            Self::Contrast => "Contrast",
            Self::Color => "Color",
        }
    }
}

/// What a photo needs, going by a small version of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Remedy {
    /// From the darkest to the brightest, evenly spread over the photo.
    tones: Vec<f32>,
    /// Temperature and tint that take a cast away.
    cast: (f32, f32),
    /// How colorful it is.
    chroma: f32,
}

impl Remedy {
    /// Looks at a photo without its edits. There's none for one without pixels.
    pub fn of(pixels: &Pixels) -> Option<Self> {
        let light: Vec<[f32; 3]> = pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .step_by((pixels.rgba.len() / 4 / 40_000).max(1))
            .map(|p| [p[0], p[1], p[2]].map(|v| decode(v as f32 / 255.0)))
            .collect();
        if light.is_empty() {
            return None;
        }
        let mut tones: Vec<f32> = light.iter().map(|&c| encode(luma(c))).collect();
        tones.sort_unstable_by(f32::total_cmp);
        let last = tones.len() - 1;
        let chroma = light.iter().map(|&c| {
            let [_, a, b] = oklab(c);
            a.hypot(b)
        });
        Some(Self {
            tones: (0..TONES).map(|i| tones[i * last / (TONES - 1)]).collect(),
            cast: neutral(&light),
            chroma: chroma.sum::<f32>() / light.len() as f32,
        })
    }

    /// The tone that a part of the photo is darker than.
    fn at(&self, part: f32) -> f32 {
        self.tones[((TONES - 1) as f32 * part) as usize]
    }

    /// What one of them comes down to, with everything else that's done to the photo.
    fn values(&self, fix: Fix, edit: &Edit) -> Vec<(Slider, f32)> {
        let mut values = match fix {
            Fix::Brightness => self.brightness().to_vec(),
            Fix::Contrast => self.contrast(edit.adjust.get(Slider::EXPOSURE)).to_vec(),
            Fix::Color => {
                // A black and white photo stays that way.
                let dull = ((0.09 - self.chroma) * 4.0).clamp(0.0, 0.3);
                vec![
                    (Slider::TEMPERATURE, self.cast.0),
                    (Slider::TINT, self.cast.1),
                    (
                        Slider::VIBRANCE,
                        if self.chroma < 0.006 { 0.0 } else { dull },
                    ),
                ]
            }
        };
        for (_, value) in &mut values {
            *value = (*value * 100.0).round() / 100.0;
        }
        values
    }

    fn brightness(&self) -> [(Slider, f32); 3] {
        // Goes for the middle, and anything near it is fine. Only part of the way, because
        // dark and light photos may be meant that way. The brightest parts limit it.
        let middle = self.at(0.5).max(0.05);
        let wanted = (decode(middle.clamp(0.46, 0.54)) / decode(middle)).log2() * 0.55;
        // If nothing in it is bright, somebody gave it too little light.
        let white = (decode(0.9) / decode(self.at(0.995)).max(0.01)).log2() * 0.6;
        let wanted = wanted.max(white.min(wanted * 2.0));
        let room = (1.0 / decode(self.at(0.98)).max(0.02)).log2() + 0.35;
        let exposure = wanted.clamp(-0.25, 2.5).min(room.max(0.0));
        // Not darker if there's no white in it yet.
        let least = if self.at(0.995) < 0.96 { 0.0 } else { exposure };
        let exposure = seen(exposure.max(least));

        let part = |is: &dyn Fn(f32) -> bool| {
            let tones = self.tones.iter().filter(|&&tone| is(after(tone, exposure)));
            tones.count() as f32 / TONES as f32
        };
        let (dark, bright) = (part(&|tone| tone < 0.2), part(&|tone| tone > 0.85));
        [
            (Slider::EXPOSURE, exposure),
            (
                Slider::SHADOWS,
                seen(((dark - 0.14) * 1.1).clamp(0.0, 0.45)),
            ),
            (
                Slider::HIGHLIGHTS,
                seen(-((bright - 0.1) * 1.4).clamp(0.0, 0.45)),
            ),
        ]
    }

    /// Stretches a photo that has no black or white, and then what's in between if it's
    /// still flat.
    fn contrast(&self, exposure: f32) -> [(Slider, f32); 3] {
        let at = |part: f32| after(self.at(part), exposure);
        let (black, white) = (at(0.005), at(0.995));
        let blacks = -((black - 0.02) / 0.2 / (1.0 - black).powi(3)).clamp(0.0, 1.0) * 0.75;
        let whites = ((0.97 - white) / 0.25 / white.powi(3).max(0.1)).clamp(0.0, 1.0) * 0.75;
        // As the sliders do it.
        let stretched =
            |tone: f32| tone + whites * 0.25 * tone.powi(3) + blacks * 0.2 * (1.0 - tone).powi(3);
        let spread = stretched(at(0.9)) - stretched(at(0.1));
        // That pulls tones away from the middle, so most of them have to be around there.
        // Otherwise, a dark photo would only get darker.
        let around = (1.5 - (stretched(at(0.5)) - 0.5).abs() * 5.0).clamp(0.0, 1.0);
        let contrast = ((0.5 / spread.max(0.05) - 1.0) * 0.5).clamp(0.0, 0.5) * around;
        [
            (Slider::CONTRAST, seen(contrast)),
            (Slider::BLACKS, seen(blacks)),
            (Slider::WHITES, seen(whites)),
        ]
    }

    /// Whether there's anything to improve.
    pub fn is_needed(&self, fix: Fix, edit: &Edit) -> bool {
        self.values(fix, edit).iter().any(|own| own.1 != 0.0)
    }

    /// Whether that's done, and the user has changed nothing about it since then.
    pub fn is_done(&self, fix: Fix, edit: &Edit) -> bool {
        let values = self.values(fix, edit);
        let is_there = |own: &(Slider, f32)| (edit.adjust.get(own.0) - own.1).abs() < 1e-3;
        values.iter().any(|own| own.1 != 0.0) && values.iter().all(is_there)
    }

    /// Whether any of these is left to do.
    pub fn is_open(&self, fixes: &[Fix], edit: &Edit) -> bool {
        let is_left = |fix: &Fix| self.is_needed(*fix, edit) && !self.is_done(*fix, edit);
        fixes.iter().any(is_left)
    }

    /// Improves some of it, or puts that back to how it was taken. What's fine is left
    /// alone, and so is everything else.
    pub fn switch(&self, fixes: &[Fix], on: bool, edit: &mut Edit) {
        let done = Fix::ALL.map(|fix| self.is_done(fix, edit));
        for (fix, was_done) in Fix::ALL.into_iter().zip(done) {
            let values = self.values(fix, edit);
            let is_one = fixes.contains(&fix);
            // With another brightness, it takes another contrast.
            if !was_done && !(is_one && values.iter().any(|own| own.1 != 0.0)) {
                continue;
            }
            for (slider, value) in values {
                edit.adjust
                    .set(slider, if is_one && !on { 0.0 } else { value });
            }
        }
    }
}

/// Leaves out what nobody would see, so that a photo that's fine isn't edited for it.
fn seen(value: f32) -> f32 {
    if value.abs() < 0.08 { 0.0 } else { value }
}

/// Where a tone ends up with more or less light, roughly.
fn after(tone: f32, exposure: f32) -> f32 {
    encode((decode(tone) * exposure.exp2()).min(1.0))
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
    // A bit too much against green already looks wrong, on clouds and on skin.
    (best.0 * 0.6, (best.1 * 0.4).clamp(-0.12, 0.12))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enhanced(color: impl Fn(u32, u32) -> [u8; 3]) -> Edit {
        let mut edit = Edit::default();
        let remedy = Remedy::of(&Pixels::from_fn(200, 100, color)).unwrap();
        remedy.switch(&Fix::ALL, true, &mut edit);
        edit
    }

    #[test]
    fn a_good_photo_is_left_alone() {
        let edit = enhanced(|x, _| [(x * 255 / 199) as u8; 3]);
        // Gray all over, so it isn't given any color either.
        assert_eq!(edit, Edit::default());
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

    #[test]
    fn each_of_them_comes_and_goes_by_itself() {
        let pixels = Pixels::from_fn(200, 100, |x, _| {
            let level = 40 + (x / 4) as u8;
            [level, level, level + 14]
        });
        let remedy = Remedy::of(&pixels).unwrap();
        let mut edit = Edit::default();
        edit.adjust.set(Slider::CLARITY, 0.3);
        let taken = edit.clone();
        assert!(remedy.is_open(&Fix::ALL, &edit));
        for fix in Fix::ALL {
            remedy.switch(&[fix], true, &mut edit);
            for other in Fix::ALL {
                assert_eq!(
                    remedy.is_done(other, &edit),
                    other == fix,
                    "{fix:?} {other:?}"
                );
            }
            remedy.switch(&[fix], false, &mut edit);
            assert_eq!(edit, taken);
        }
        // In any order, it's the same as all at once.
        let mut all = edit.clone();
        remedy.switch(&Fix::ALL, true, &mut all);
        for fix in [Fix::Contrast, Fix::Color, Fix::Brightness] {
            remedy.switch(&[fix], true, &mut edit);
        }
        assert_eq!(edit, all);
        assert!(!remedy.is_open(&Fix::ALL, &edit));
        // What the user changes isn't Pica's any more.
        edit.adjust.set(Slider::WHITES, 0.1);
        assert!(!remedy.is_done(Fix::Contrast, &edit) && remedy.is_done(Fix::Color, &edit));
        assert!(remedy.is_open(&Fix::ALL, &edit));
    }

    #[test]
    fn what_is_fine_keeps_what_the_user_did() {
        let pixels = Pixels::from_fn(256, 100, |x, _| [x as u8; 3]);
        let remedy = Remedy::of(&pixels).unwrap();
        assert!(!remedy.is_needed(Fix::Color, &Edit::default()));
        let mut edit = Edit::default();
        edit.adjust.set(Slider::TEMPERATURE, 0.4);
        for on in [true, false] {
            remedy.switch(&[Fix::Color], on, &mut edit);
            assert_eq!(edit.adjust.get(Slider::TEMPERATURE), 0.4);
        }
    }
}
