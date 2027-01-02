//! Works out from an edit what the shader has to do.
//!
//! Everything that treats channels one by one becomes a table, so any number of
//! curves costs the same. The mixer becomes a table by hue.

use crate::{
    color::{self, apply, luma},
    curve::Curve,
    edit::{Adjust, BANDS, Channel, Edit, Slider},
};
use half::f16;

pub const TABLE: usize = 1024;

/// Hues of the mixer's colors in Oklab, in degrees.
pub const BAND_HUES: [f32; BANDS] = [25.0, 55.0, 100.0, 140.0, 195.0, 255.0, 300.0, 340.0];
/// How far a mixer slider can turn a hue, in degrees.
const MOST_TURN: f32 = 30.0;
/// Where highlights start to bend instead of being cut off, in linear light.
pub const KNEE: f32 = 0.5;

/// What an edit comes down to, once its look is mixed in.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub values: Adjust,
    /// White balance and exposure, on linear light.
    pub light: color::Matrix,
    /// How strongly highlights bend, so that white stays white.
    pub bend: f32,
    /// How much brighter gray gets.
    pub gain: f32,
    pub shadow_tint: [f32; 2],
    pub highlight_tint: [f32; 2],
    pub balance: f32,
    pub flags: u32,
    /// Two rows: red, green and blue curves, then turn, saturation and light by hue.
    pub tables: Vec<[f16; 4]>,
}

pub const LIGHT: u32 = 1;
pub const LOCAL: u32 = 2;
pub const CURVES: u32 = 4;
pub const COLOR: u32 = 8;
pub const VIGNETTE: u32 = 16;
pub const GRAIN: u32 = 32;
pub const HAZE: u32 = 64;

impl Recipe {
    pub fn new(edit: &Edit) -> Self {
        let own = &edit.adjust;
        let nothing = Adjust::default();
        let (look, amount) = match &edit.look {
            Some(look) => (&*look.adjust, look.amount.clamp(0.0, 1.0)),
            None => (&nothing, 0.0),
        };
        let mut values = Adjust::default();
        for slider in Slider::all() {
            values.set(slider, own.get(slider) + amount * look.get(slider));
        }
        let get = |slider| values.get(slider);

        let exposure = get(Slider::EXPOSURE).exp2();
        let light = color::white_balance(get(Slider::TEMPERATURE), get(Slider::TINT))
            .map(|row| row.map(|v| v * exposure));
        let white = apply(&light, [1.0; 3]);
        let most = white.into_iter().fold(1.0, f32::max);
        let bend = if most < 1.0001 {
            0.0
        } else {
            1.0 / (1.0 - KNEE) - 1.0 / (most - KNEE)
        };

        let tint = |hue: Slider, tint: Slider| {
            let part = |adjust: &Adjust, amount: f32| {
                let (sin, cos) = (adjust.get(hue) * std::f32::consts::TAU).sin_cos();
                let strength = adjust.get(tint) * amount * 0.12;
                [cos * strength, sin * strength]
            };
            let (a, b) = (part(own, 1.0), part(look, amount));
            [a[0] + b[0], a[1] + b[1]]
        };
        let shadow_tint = tint(Slider::SHADOW_HUE, Slider::SHADOW_TINT);
        let highlight_tint = tint(Slider::HIGHLIGHT_HUE, Slider::HIGHLIGHT_TINT);

        let any = |sliders: &[Slider]| sliders.iter().any(|&s| get(s) != 0.0);
        let mixed = (0..BANDS * 3).any(|i| get(Slider::mixer(i / 3, i % 3)) != 0.0);
        let curved = Channel::ALL
            .iter()
            .any(|&c| !own.curve(c).is_straight() || amount > 0.0 && !look.curve(c).is_straight());
        let mut flags = 0;
        for (flag, used) in [
            (
                LIGHT,
                any(&[Slider::EXPOSURE, Slider::TEMPERATURE, Slider::TINT]),
            ),
            (
                LOCAL,
                any(&[
                    Slider::FILL_LIGHT,
                    Slider::HIGHLIGHTS,
                    Slider::SHADOWS,
                    Slider::CLARITY,
                ]),
            ),
            (
                CURVES,
                curved
                    || any(&[
                        Slider::CONTRAST,
                        Slider::WHITES,
                        Slider::BLACKS,
                        Slider::FADE,
                    ]),
            ),
            (
                COLOR,
                mixed
                    || any(&[Slider::SATURATION, Slider::VIBRANCE])
                    || [shadow_tint, highlight_tint] != [[0.0; 2]; 2],
            ),
            (VIGNETTE, any(&[Slider::VIGNETTE])),
            (GRAIN, any(&[Slider::GRAIN])),
            (HAZE, any(&[Slider::BLUR])),
        ] {
            flags |= if used { flag } else { 0 };
        }

        let mut tables = Vec::with_capacity(TABLE * 2);
        let channels = [Channel::Red, Channel::Green, Channel::Blue]
            .map(|channel| channel_table(own, look, amount, channel, &values));
        tables.extend((0..TABLE).map(|i| {
            let [r, g, b] = [0, 1, 2].map(|c: usize| f16::from_f32(channels[c][i]));
            [r, g, b, f16::ONE]
        }));
        tables.extend((0..TABLE).map(|i| {
            let [turn, saturation, light] = mix_at(&values, i as f32 / (TABLE - 1) as f32);
            [turn, saturation, light, 0.0].map(f16::from_f32)
        }));
        Self {
            light,
            bend,
            gain: luma(white),
            shadow_tint,
            highlight_tint,
            balance: get(Slider::TONING_BALANCE),
            flags,
            tables,
            values,
        }
    }
}

/// Everything that happens to one channel by itself, in the order it happens.
fn channel_table(
    own: &Adjust,
    look: &Adjust,
    amount: f32,
    channel: Channel,
    values: &Adjust,
) -> Vec<f32> {
    let (whites, blacks) = (values.get(Slider::WHITES), values.get(Slider::BLACKS));
    let contrast = Contrast::new(values.get(Slider::CONTRAST));
    let fade = values.get(Slider::FADE);
    let through = |curve: &Curve, amount: f32, table: Vec<f32>| -> Vec<f32> {
        if curve.is_straight() || amount == 0.0 {
            return table;
        }
        // Slopes are worked out once, not for every entry.
        let samples = curve.sample(4 * TABLE);
        let at = |x: f32| samples[(x * (samples.len() - 1) as f32).round() as usize];
        table
            .into_iter()
            .map(|x| x + amount * (at(x) - x))
            .collect()
    };
    let mut table: Vec<f32> = (0..TABLE).map(|i| i as f32 / (TABLE - 1) as f32).collect();
    table = through(look.curve(Channel::Rgb), amount, table);
    table = through(look.curve(channel), amount, table);
    table = through(own.curve(Channel::Rgb), 1.0, table);
    table = through(own.curve(channel), 1.0, table);
    for x in &mut table {
        *x += whites * 0.25 * x.powi(3) + blacks * 0.2 * (1.0 - *x).powi(3);
        *x = contrast.at(x.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        *x = *x * (1.0 - 0.3 * fade) + 0.08 * fade;
    }
    table
}

/// An S-curve around the middle that keeps black and white where they are.
struct Contrast {
    steepness: f32,
    inverse: bool,
}

impl Contrast {
    fn new(amount: f32) -> Self {
        let inverse = amount < 0.0;
        // How much steeper the middle gets. Down to 0.4, up to 2.
        let slope = if inverse {
            1.0 / (1.0 + 0.6 * amount)
        } else {
            1.0 + amount
        };
        let (mut low, mut high) = (0.0f32, 20.0f32);
        for _ in 0..30 {
            let steepness = (low + high) / 2.0;
            if steepness / 4.0 / (steepness / 4.0).tanh().max(1e-9) < slope {
                low = steepness;
            } else {
                high = steepness;
            }
        }
        Self {
            steepness: low,
            inverse,
        }
    }

    fn at(&self, x: f32) -> f32 {
        let s = self.steepness;
        if s < 1e-3 {
            x
        } else if self.inverse {
            0.5 + 2.0 / s * ((x * 2.0 - 1.0) * (s / 4.0).tanh()).atanh()
        } else {
            0.5 + 0.5 * (s / 2.0 * (x - 0.5)).tanh() / (s / 4.0).tanh()
        }
    }
}

/// What the mixer does to a hue: how far it turns, how much more saturated and
/// how much lighter it gets.
fn mix_at(values: &Adjust, hue: f32) -> [f32; 3] {
    let degrees = hue * 360.0;
    let above = BAND_HUES.iter().position(|&h| h > degrees);
    let next = above.unwrap_or(0);
    let last = (next + BANDS - 1) % BANDS;
    let width = (BAND_HUES[next] - BAND_HUES[last]).rem_euclid(360.0);
    let t = (degrees - BAND_HUES[last]).rem_euclid(360.0) / width;
    let t = t * t * (3.0 - 2.0 * t);
    [0, 1, 2].map(|part| {
        let of = |band| values.get(Slider::mixer(band, part));
        let value = of(last) * (1.0 - t) + of(next) * t;
        if part == 0 {
            value * MOST_TURN.to_radians()
        } else {
            value
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::looks;

    fn adjusted(changes: &[(Slider, f32)]) -> Recipe {
        let mut edit = Edit::default();
        for &(slider, value) in changes {
            edit.adjust.set(slider, value);
        }
        Recipe::new(&edit)
    }

    fn curve(recipe: &Recipe, channel: usize) -> Vec<f32> {
        recipe.tables[..TABLE]
            .iter()
            .map(|e| e[channel].to_f32())
            .collect()
    }

    #[test]
    fn nothing_changes_without_an_edit() {
        let recipe = Recipe::new(&Edit::default());
        assert_eq!((recipe.flags, recipe.bend), (0, 0.0));
        for (i, y) in curve(&recipe, 0).into_iter().enumerate() {
            assert!((y - i as f32 / 1023.0).abs() < 1e-3);
        }
        assert!(
            recipe.tables[TABLE..]
                .iter()
                .all(|e| e[..3] == [f16::ZERO; 3])
        );
    }

    #[test]
    fn tones_always_go_up() {
        for contrast in [-1.0, -0.4, 0.0, 0.3, 1.0] {
            for (whites, blacks) in [(1.0, 1.0), (-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0)] {
                let recipe = adjusted(&[
                    (Slider::CONTRAST, contrast),
                    (Slider::WHITES, whites),
                    (Slider::BLACKS, blacks),
                ]);
                let table = curve(&recipe, 0);
                assert!(
                    table.windows(2).all(|p| p[1] >= p[0]),
                    "{contrast} {whites} {blacks}"
                );
                assert!((0.0..=1.0).contains(&table[0]) && table[TABLE - 1] <= 1.0);
            }
        }
        let slope = |amount| {
            let table = curve(&adjusted(&[(Slider::CONTRAST, amount)]), 1);
            assert!(table[0].abs() < 1e-3 && (table[1023] - 1.0).abs() < 1e-3);
            (table[522] - table[501]) * 1023.0 / 21.0
        };
        assert!((slope(1.0) - 2.0).abs() < 0.05 && (slope(0.25) - 1.25).abs() < 0.05);
        assert!((slope(-1.0) - 0.4).abs() < 0.05);
    }

    #[test]
    fn looks_mix_in_by_their_amount() {
        let (_, portra) = &looks::film()[0];
        let at = |amount: f32| {
            let mut edit = Edit {
                look: Some(portra.look(amount)),
                ..Default::default()
            };
            edit.adjust.set(Slider::SATURATION, 0.1);
            Recipe::new(&edit)
        };
        assert!((at(1.0).values.get(Slider::SATURATION) - 0.02).abs() < 1e-3);
        assert!((at(0.5).values.get(Slider::SATURATION) - 0.06).abs() < 1e-3);
        assert_eq!(at(0.0).flags, COLOR);
        let blue = |recipe: &Recipe| curve(recipe, 2)[0];
        let (none, half, full) = (blue(&at(0.0)), blue(&at(0.5)), blue(&at(1.0)));
        assert!(none == 0.0 && (full - 2.0 * half).abs() < 5e-3 && full > 0.03);
    }

    #[test]
    fn the_mixer_changes_one_color_and_blends_into_the_next() {
        let recipe = adjusted(&[(Slider::mixer(5, 1), -1.0), (Slider::mixer(0, 0), 1.0)]);
        let at = |hue: f32| {
            recipe.tables[TABLE + (hue / 360.0 * 1023.0).round() as usize].map(f16::to_f32)
        };
        assert!((at(255.0)[1] + 1.0).abs() < 1e-2 && at(140.0)[1] == 0.0);
        assert!((at(225.0)[1] + 0.5).abs() < 0.02);
        assert!((at(25.0)[0] - MOST_TURN.to_radians()).abs() < 1e-2);
        // Red reaches across the start of the circle.
        assert!((at(0.0)[0] - at(360.0)[0]).abs() < 1e-2 && at(0.0)[0] > 0.05);
    }

    #[test]
    fn exposure_keeps_white_white() {
        for exposure in [0.5, 1.0, 3.0] {
            let recipe = adjusted(&[(Slider::EXPOSURE, exposure)]);
            let white = apply(&recipe.light, [1.0; 3])[1];
            let over = white - KNEE;
            assert!((KNEE + over / (1.0 + recipe.bend * over) - 1.0).abs() < 1e-3);
        }
        assert_eq!(adjusted(&[(Slider::EXPOSURE, -1.0)]).bend, 0.0);
    }
}
