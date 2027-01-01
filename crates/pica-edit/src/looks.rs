//! The presets that come with Pica. They're the ones from the first version.

use crate::edit::{Adjust, Channel, Look, Slider};
use std::sync::{Arc, LazyLock};

type Points = &'static [(f32, f32)];

/// A named set of adjustments, to lay under a photo's own.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub adjust: Arc<Adjust>,
}

impl Preset {
    pub fn look(&self, amount: f32) -> Look {
        Look {
            name: self.name.clone(),
            amount: amount.clamp(0.0, 1.0),
            adjust: self.adjust.clone(),
        }
    }
}

/// Every built-in preset, with the kind it is.
pub fn film() -> &'static [(&'static str, Preset)] {
    static ALL: LazyLock<Vec<(&str, Preset)>> = LazyLock::new(|| {
        let make = |(kind, name, curves, sliders): &Recipe| {
            let mut adjust = Adjust::default();
            for (channel, points) in Channel::ALL.into_iter().zip(curves) {
                adjust.set_curve(channel, crate::curve::Curve::new(points));
            }
            for &(slider, value) in *sliders {
                adjust.set(slider, value);
            }
            let preset = Preset {
                name: (*name).to_owned(),
                adjust: Arc::new(adjust),
            };
            (*kind, preset)
        };
        RECIPES.iter().map(make).collect()
    });
    &ALL
}

/// Kind, name, curves (all, red, green, blue) and sliders.
type Recipe = (
    &'static str,
    &'static str,
    [Points; 4],
    &'static [(Slider, f32)],
);

const NONE: Points = &[];
const FILM: &str = "Film";
const MONO: &str = "Black & White";
const CINEMA: &str = "Cinematic";
const CREATIVE: &str = "Creative";

const RECIPES: &[Recipe] = &[
    (
        FILM,
        "Portra 400",
        [
            &[
                (0.0, 0.02),
                (0.25, 0.27),
                (0.5, 0.52),
                (0.75, 0.76),
                (1.0, 0.98),
            ],
            &[
                (0.0, 0.01),
                (0.25, 0.28),
                (0.5, 0.54),
                (0.75, 0.77),
                (1.0, 0.99),
            ],
            NONE,
            &[
                (0.0, 0.03),
                (0.25, 0.24),
                (0.5, 0.48),
                (0.75, 0.74),
                (1.0, 0.97),
            ],
        ],
        &[
            (Slider::EXPOSURE, 0.05),
            (Slider::SATURATION, -0.08),
            (Slider::VIBRANCE, 0.12),
            (Slider::TEMPERATURE, 0.1),
            (Slider::GRAIN, 0.12),
            (Slider::FADE, 0.08),
        ],
    ),
    (
        FILM,
        "Portra 800",
        [
            &[
                (0.0, 0.04),
                (0.2, 0.24),
                (0.5, 0.54),
                (0.8, 0.82),
                (1.0, 0.97),
            ],
            &[(0.0, 0.03), (0.25, 0.3), (0.5, 0.56), (1.0, 0.98)],
            &[(0.0, 0.02), (0.5, 0.52), (1.0, 0.98)],
            &[(0.0, 0.05), (0.25, 0.23), (0.5, 0.47), (1.0, 0.95)],
        ],
        &[
            (Slider::EXPOSURE, 0.08),
            (Slider::SATURATION, -0.05),
            (Slider::VIBRANCE, 0.15),
            (Slider::TEMPERATURE, 0.15),
            (Slider::GRAIN, 0.22),
            (Slider::FADE, 0.12),
        ],
    ),
    (
        FILM,
        "Ektar 100",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.205),
                (0.5, 0.5),
                (0.75, 0.795),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.52),
                (0.75, 0.8),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.2275),
                (0.5, 0.5),
                (0.75, 0.7725),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.23),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
        ],
        &[
            (Slider::SATURATION, 0.2),
            (Slider::VIBRANCE, 0.15),
            (Slider::CLARITY, 0.1),
            (Slider::GRAIN, 0.06),
        ],
    ),
    (
        FILM,
        "Fuji Pro 400H",
        [
            &[
                (0.0, 0.06),
                (0.25, 0.3),
                (0.5, 0.54),
                (0.75, 0.77),
                (1.0, 0.96),
            ],
            &[(0.0, 0.04), (0.5, 0.5), (1.0, 0.97)],
            &[(0.0, 0.06), (0.5, 0.52), (1.0, 0.98)],
            &[(0.0, 0.08), (0.5, 0.54), (1.0, 0.98)],
        ],
        &[
            (Slider::SATURATION, -0.12),
            (Slider::VIBRANCE, 0.05),
            (Slider::TEMPERATURE, -0.05),
            (Slider::FADE, 0.15),
            (Slider::GRAIN, 0.1),
        ],
    ),
    (
        FILM,
        "Cinestill 800T",
        [
            &[
                (0.0, 0.02),
                (0.25, 0.24),
                (0.5, 0.52),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
            &[(0.0, 0.0), (0.5, 0.48), (0.75, 0.76), (1.0, 1.0)],
            &[(0.0, 0.01), (0.5, 0.5), (1.0, 0.99)],
            &[(0.0, 0.04), (0.25, 0.3), (0.5, 0.56), (1.0, 1.0)],
        ],
        &[
            (Slider::TEMPERATURE, -0.2),
            (Slider::TINT, 0.05),
            (Slider::SATURATION, 0.05),
            (Slider::HIGHLIGHTS, 0.1),
            (Slider::GRAIN, 0.18),
        ],
    ),
    (
        FILM,
        "Superia 400",
        [
            &[(0.0, 0.03), (0.5, 0.52), (1.0, 0.98)],
            &[(0.0, 0.02), (0.5, 0.48), (1.0, 0.96)],
            &[(0.0, 0.04), (0.5, 0.54), (1.0, 1.0)],
            &[(0.0, 0.02), (0.5, 0.48), (1.0, 0.95)],
        ],
        &[
            (Slider::SATURATION, -0.05),
            (Slider::TEMPERATURE, 0.05),
            (Slider::TINT, -0.08),
            (Slider::FADE, 0.1),
            (Slider::GRAIN, 0.15),
        ],
    ),
    (
        MONO,
        "Tri-X 400",
        [
            &[
                (0.0, 0.0),
                (0.15, 0.08),
                (0.5, 0.5),
                (0.85, 0.92),
                (1.0, 1.0),
            ],
            NONE,
            NONE,
            NONE,
        ],
        &[
            (Slider::SATURATION, -1.0),
            (Slider::CONTRAST, 0.15),
            (Slider::CLARITY, 0.1),
            (Slider::GRAIN, 0.2),
        ],
    ),
    (
        MONO,
        "HP5 Plus",
        [
            &[
                (0.0, 0.02),
                (0.25, 0.24),
                (0.5, 0.52),
                (0.75, 0.78),
                (1.0, 0.98),
            ],
            NONE,
            NONE,
            NONE,
        ],
        &[
            (Slider::SATURATION, -1.0),
            (Slider::CONTRAST, 0.08),
            (Slider::GRAIN, 0.15),
        ],
    ),
    (
        MONO,
        "Delta 3200",
        [
            &[
                (0.0, 0.04),
                (0.2, 0.18),
                (0.5, 0.54),
                (0.8, 0.86),
                (1.0, 0.98),
            ],
            NONE,
            NONE,
            NONE,
        ],
        &[
            (Slider::SATURATION, -1.0),
            (Slider::CONTRAST, 0.2),
            (Slider::SHADOWS, 0.1),
            (Slider::GRAIN, 0.35),
        ],
    ),
    (
        MONO,
        "T-Max 100",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.235),
                (0.5, 0.5),
                (0.75, 0.765),
                (1.0, 1.0),
            ],
            NONE,
            NONE,
            NONE,
        ],
        &[
            (Slider::SATURATION, -1.0),
            (Slider::CLARITY, 0.15),
            (Slider::GRAIN, 0.05),
        ],
    ),
    (
        MONO,
        "Film Noir",
        [
            &[
                (0.0, 0.0),
                (0.2, 0.05),
                (0.4, 0.35),
                (0.6, 0.65),
                (0.8, 0.9),
                (1.0, 1.0),
            ],
            NONE,
            NONE,
            NONE,
        ],
        &[
            (Slider::SATURATION, -1.0),
            (Slider::CONTRAST, 0.25),
            (Slider::BLACKS, -0.15),
            (Slider::VIGNETTE, 0.3),
            (Slider::GRAIN, 0.12),
        ],
    ),
    (
        MONO,
        "Sepia Tone",
        [
            &[(0.0, 0.05), (0.5, 0.52), (1.0, 0.95)],
            &[(0.0, 0.08), (0.5, 0.58), (1.0, 1.0)],
            &[(0.0, 0.04), (0.5, 0.5), (1.0, 0.92)],
            &[(0.0, 0.0), (0.5, 0.4), (1.0, 0.8)],
        ],
        &[
            (Slider::SATURATION, -0.7),
            (Slider::FADE, 0.1),
            (Slider::GRAIN, 0.08),
        ],
    ),
    (
        CINEMA,
        "Teal & Orange",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.2275),
                (0.5, 0.5),
                (0.75, 0.7725),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.55),
                (0.75, 0.8),
                (1.0, 1.0),
            ],
            &[(0.0, 0.02), (0.5, 0.48), (1.0, 0.96)],
            &[
                (0.0, 0.06),
                (0.25, 0.32),
                (0.5, 0.5),
                (0.75, 0.68),
                (1.0, 0.9),
            ],
        ],
        &[
            (Slider::CONTRAST, 0.1),
            (Slider::SATURATION, 0.1),
            (Slider::VIBRANCE, 0.08),
        ],
    ),
    (
        CINEMA,
        "Blockbuster",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.2125),
                (0.5, 0.5),
                (0.75, 0.7875),
                (1.0, 1.0),
            ],
            &[(0.0, 0.0), (0.5, 0.53), (1.0, 1.0)],
            NONE,
            &[(0.0, 0.02), (0.5, 0.48), (1.0, 0.98)],
        ],
        &[
            (Slider::SATURATION, 0.15),
            (Slider::VIBRANCE, 0.1),
            (Slider::CLARITY, 0.15),
        ],
    ),
    (
        CINEMA,
        "Muted Cinema",
        [
            &[
                (0.0, 0.08),
                (0.25, 0.28),
                (0.5, 0.52),
                (0.75, 0.74),
                (1.0, 0.94),
            ],
            NONE,
            NONE,
            &[(0.0, 0.05), (0.5, 0.52), (1.0, 0.98)],
        ],
        &[
            (Slider::SATURATION, -0.2),
            (Slider::FADE, 0.15),
            (Slider::VIGNETTE, 0.15),
        ],
    ),
    (
        CINEMA,
        "Vintage Cinema",
        [
            &[(0.0, 0.06), (0.5, 0.54), (1.0, 0.95)],
            &[(0.0, 0.04), (0.5, 0.55), (1.0, 1.0)],
            &[(0.0, 0.03), (0.5, 0.5), (1.0, 0.96)],
            &[(0.0, 0.08), (0.5, 0.48), (1.0, 0.88)],
        ],
        &[
            (Slider::SATURATION, -0.1),
            (Slider::TEMPERATURE, 0.12),
            (Slider::FADE, 0.18),
            (Slider::GRAIN, 0.1),
            (Slider::VIGNETTE, 0.2),
        ],
    ),
    (
        CINEMA,
        "Matrix",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
            &[(0.0, 0.0), (0.5, 0.45), (1.0, 0.9)],
            &[(0.0, 0.02), (0.5, 0.55), (1.0, 1.0)],
            &[(0.0, 0.0), (0.5, 0.42), (1.0, 0.85)],
        ],
        &[(Slider::CONTRAST, 0.15), (Slider::TINT, -0.15)],
    ),
    (
        CINEMA,
        "Blade Runner",
        [
            &[
                (0.0, 0.03),
                (0.25, 0.2),
                (0.5, 0.5),
                (0.75, 0.8),
                (1.0, 0.98),
            ],
            &[(0.0, 0.02), (0.5, 0.52), (1.0, 1.0)],
            &[(0.0, 0.0), (0.5, 0.46), (1.0, 0.92)],
            &[(0.0, 0.06), (0.5, 0.56), (1.0, 1.0)],
        ],
        &[
            (Slider::CONTRAST, 0.12),
            (Slider::SATURATION, 0.08),
            (Slider::TEMPERATURE, -0.1),
            (Slider::VIGNETTE, 0.25),
        ],
    ),
    (
        CREATIVE,
        "Cross Process",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.05),
                (0.25, 0.2),
                (0.5, 0.55),
                (0.75, 0.8),
                (1.0, 0.95),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.1),
                (0.25, 0.35),
                (0.5, 0.55),
                (0.75, 0.72),
                (1.0, 0.9),
            ],
        ],
        &[(Slider::SATURATION, 0.15), (Slider::CONTRAST, 0.1)],
    ),
    (
        CREATIVE,
        "Lomo",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.205),
                (0.5, 0.5),
                (0.75, 0.795),
                (1.0, 1.0),
            ],
            &[(0.0, 0.02), (0.5, 0.55), (1.0, 1.0)],
            NONE,
            &[(0.0, 0.0), (0.5, 0.45), (1.0, 0.95)],
        ],
        &[
            (Slider::SATURATION, 0.25),
            (Slider::CONTRAST, 0.15),
            (Slider::VIGNETTE, 0.4),
            (Slider::GRAIN, 0.08),
        ],
    ),
    (
        CREATIVE,
        "Faded Glory",
        [
            &[(0.0, 0.12), (0.5, 0.54), (1.0, 0.88)],
            &[(0.0, 0.1), (0.5, 0.54), (1.0, 0.92)],
            &[(0.0, 0.08), (0.5, 0.52), (1.0, 0.9)],
            &[(0.0, 0.14), (0.5, 0.52), (1.0, 0.85)],
        ],
        &[
            (Slider::SATURATION, -0.25),
            (Slider::FADE, 0.25),
            (Slider::GRAIN, 0.12),
        ],
    ),
    (
        CREATIVE,
        "Infrared",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.2275),
                (0.5, 0.5),
                (0.75, 0.7725),
                (1.0, 1.0),
            ],
            &[(0.0, 0.1), (0.5, 0.65), (1.0, 1.0)],
            &[(0.0, 0.0), (0.5, 0.4), (1.0, 0.85)],
            &[(0.0, 0.0), (0.5, 0.35), (1.0, 0.7)],
        ],
        &[(Slider::CONTRAST, 0.1), (Slider::SATURATION, -0.3)],
    ),
    (
        CREATIVE,
        "Dreamy",
        [
            &[
                (0.0, 0.08),
                (0.25, 0.3),
                (0.5, 0.54),
                (0.75, 0.76),
                (1.0, 0.94),
            ],
            NONE,
            NONE,
            &[(0.0, 0.06), (0.5, 0.54), (1.0, 0.98)],
        ],
        &[
            (Slider::CONTRAST, -0.15),
            (Slider::SATURATION, -0.1),
            (Slider::HIGHLIGHTS, -0.1),
            (Slider::FADE, 0.2),
            (Slider::CLARITY, -0.2),
        ],
    ),
    (
        CREATIVE,
        "Punch",
        [
            &[
                (0.0, 0.0),
                (0.25, 0.1975),
                (0.5, 0.5),
                (0.75, 0.8025),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.2275),
                (0.5, 0.5),
                (0.75, 0.7725),
                (1.0, 1.0),
            ],
            &[
                (0.0, 0.0),
                (0.25, 0.22),
                (0.5, 0.5),
                (0.75, 0.78),
                (1.0, 1.0),
            ],
        ],
        &[
            (Slider::SATURATION, 0.25),
            (Slider::VIBRANCE, 0.2),
            (Slider::CLARITY, 0.2),
        ],
    ),
];
