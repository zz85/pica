//! What the user did to a photo. Plain values, so that edits are easy to store,
//! compare, copy to other photos and undo.

use crate::{curve::Curve, frame::Frame};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser::SerializeMap};
use serde_json::{Map, Value};
use std::sync::Arc;

/// Settings that belong together, in panels and when copying.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Look,
    Light,
    Color,
    Curves,
    Mixer,
    Toning,
    Effects,
    Lens,
    Frame,
}

impl Group {
    pub const ALL: [Self; 9] = [
        Self::Look,
        Self::Light,
        Self::Color,
        Self::Curves,
        Self::Mixer,
        Self::Toning,
        Self::Effects,
        Self::Lens,
        Self::Frame,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Look => "Look",
            Self::Light => "Light",
            Self::Color => "Color",
            Self::Curves => "Curves",
            Self::Mixer => "Color Mixer",
            Self::Toning => "Split Toning",
            Self::Effects => "Effects",
            Self::Lens => "Lens Blur",
            Self::Frame => "Crop & Rotate",
        }
    }
}

struct Info {
    key: &'static str,
    label: &'static str,
    group: Group,
    range: (f32, f32),
}

/// One adjustable value. Zero always means no change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Slider(u8);

macro_rules! sliders {
    ($($name:ident $key:literal $label:literal $group:ident $low:literal $high:literal;)*) => {
        #[allow(clippy::upper_case_acronyms, non_camel_case_types)]
        enum Index { $($name),* }
        impl Slider {
            $(pub const $name: Self = Self(Index::$name as u8);)*
        }
        const SLIDERS: &[Info] = &[$(Info {
            key: $key,
            label: $label,
            group: Group::$group,
            range: ($low as f32, $high as f32),
        }),*];
    };
}

sliders! {
    FILL_LIGHT "fill_light" "Fill Light" Light 0 1;
    EXPOSURE "exposure" "Exposure" Light -3 3;
    CONTRAST "contrast" "Contrast" Light -1 1;
    HIGHLIGHTS "highlights" "Highlights" Light -1 1;
    SHADOWS "shadows" "Shadows" Light -1 1;
    WHITES "whites" "Whites" Light -1 1;
    BLACKS "blacks" "Blacks" Light -1 1;
    TEMPERATURE "temperature" "Temperature" Color -1 1;
    TINT "tint" "Tint" Color -1 1;
    VIBRANCE "vibrance" "Vibrance" Color -1 1;
    SATURATION "saturation" "Saturation" Color -1 1;
    CLARITY "clarity" "Clarity" Effects -1 1;
    FADE "fade" "Fade" Effects 0 1;
    VIGNETTE "vignette" "Vignette" Effects -1 1;
    GRAIN "grain" "Grain" Effects 0 1;
    // What isn't in focus. That's what the photo is about, or what's behind or before it.
    BLUR "blur" "Blur" Lens 0 1;
    FOCUS "focus" "Focus" Lens -1 1;
    // Hues are parts of a full turn.
    SHADOW_HUE "shadow_hue" "Shadow Hue" Toning 0 1;
    SHADOW_TINT "shadow_tint" "Shadows" Toning 0 1;
    HIGHLIGHT_HUE "highlight_hue" "Highlight Hue" Toning 0 1;
    HIGHLIGHT_TINT "highlight_tint" "Highlights" Toning 0 1;
    TONING_BALANCE "toning_balance" "Balance" Toning -1 1;
    // Three for each band, in the order of `Band`.
    RED_HUE "red_hue" "Red" Mixer -1 1;
    RED_SATURATION "red_saturation" "Red" Mixer -1 1;
    RED_LIGHT "red_light" "Red" Mixer -1 1;
    ORANGE_HUE "orange_hue" "Orange" Mixer -1 1;
    ORANGE_SATURATION "orange_saturation" "Orange" Mixer -1 1;
    ORANGE_LIGHT "orange_light" "Orange" Mixer -1 1;
    YELLOW_HUE "yellow_hue" "Yellow" Mixer -1 1;
    YELLOW_SATURATION "yellow_saturation" "Yellow" Mixer -1 1;
    YELLOW_LIGHT "yellow_light" "Yellow" Mixer -1 1;
    GREEN_HUE "green_hue" "Green" Mixer -1 1;
    GREEN_SATURATION "green_saturation" "Green" Mixer -1 1;
    GREEN_LIGHT "green_light" "Green" Mixer -1 1;
    AQUA_HUE "aqua_hue" "Aqua" Mixer -1 1;
    AQUA_SATURATION "aqua_saturation" "Aqua" Mixer -1 1;
    AQUA_LIGHT "aqua_light" "Aqua" Mixer -1 1;
    BLUE_HUE "blue_hue" "Blue" Mixer -1 1;
    BLUE_SATURATION "blue_saturation" "Blue" Mixer -1 1;
    BLUE_LIGHT "blue_light" "Blue" Mixer -1 1;
    PURPLE_HUE "purple_hue" "Purple" Mixer -1 1;
    PURPLE_SATURATION "purple_saturation" "Purple" Mixer -1 1;
    PURPLE_LIGHT "purple_light" "Purple" Mixer -1 1;
    MAGENTA_HUE "magenta_hue" "Magenta" Mixer -1 1;
    MAGENTA_SATURATION "magenta_saturation" "Magenta" Mixer -1 1;
    MAGENTA_LIGHT "magenta_light" "Magenta" Mixer -1 1;
}

/// How many colors the mixer tells apart.
pub const BANDS: usize = 8;

impl Slider {
    pub const COUNT: usize = SLIDERS.len();

    pub fn all() -> impl Iterator<Item = Self> {
        (0..Self::COUNT as u8).map(Self)
    }

    pub fn in_group(group: Group) -> impl Iterator<Item = Self> {
        Self::all().filter(move |s| s.group() == group)
    }

    /// Hue, saturation or light (0 to 2) of one of the mixer's colors.
    pub fn mixer(band: usize, part: usize) -> Self {
        assert!(band < BANDS && part < 3);
        Self(Self::RED_HUE.0 + (band * 3 + part) as u8)
    }

    pub fn key(self) -> &'static str {
        SLIDERS[self.0 as usize].key
    }

    pub fn label(self) -> &'static str {
        SLIDERS[self.0 as usize].label
    }

    pub fn group(self) -> Group {
        SLIDERS[self.0 as usize].group
    }

    pub fn range(self) -> (f32, f32) {
        SLIDERS[self.0 as usize].range
    }

    pub fn clamp(self, value: f32) -> f32 {
        let (low, high) = self.range();
        if value.is_finite() {
            value.clamp(low, high)
        } else {
            0.0
        }
    }
}

/// Which curve: all colors together, or one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Rgb,
    Red,
    Green,
    Blue,
}

impl Channel {
    pub const ALL: [Self; 4] = [Self::Rgb, Self::Red, Self::Green, Self::Blue];

    fn key(self) -> &'static str {
        ["rgb", "red", "green", "blue"][self as usize]
    }
}

/// Values for every slider, and four curves.
#[derive(Clone, Debug, PartialEq)]
pub struct Adjust {
    values: [f32; Slider::COUNT],
    curves: [Curve; 4],
}

impl Default for Adjust {
    fn default() -> Self {
        Self {
            values: [0.0; Slider::COUNT],
            curves: Default::default(),
        }
    }
}

impl Adjust {
    pub fn get(&self, slider: Slider) -> f32 {
        self.values[slider.0 as usize]
    }

    pub fn set(&mut self, slider: Slider, value: f32) {
        // Leaves nothing behind that looks like zero but isn't.
        let value = (slider.clamp(value) * 1e4).round() / 1e4;
        self.values[slider.0 as usize] = value + 0.0;
    }

    pub fn curve(&self, channel: Channel) -> &Curve {
        &self.curves[channel as usize]
    }

    pub fn set_curve(&mut self, channel: Channel, curve: Curve) {
        self.curves[channel as usize] = curve;
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn write<M: SerializeMap>(&self, map: &mut M) -> Result<(), M::Error> {
        for slider in Slider::all().filter(|&s| self.get(s) != 0.0) {
            map.serialize_entry(slider.key(), &self.get(slider))?;
        }
        let curves = Channel::ALL.map(|c| (c, self.curve(c)));
        let used: Map<String, Value> = curves
            .into_iter()
            .filter(|(_, curve)| !curve.is_straight())
            .map(|(channel, curve)| (channel.key().to_owned(), curve.to_json()))
            .collect();
        if !used.is_empty() {
            map.serialize_entry("curves", &used)?;
        }
        Ok(())
    }

    /// Reads what it knows. A newer version may have written more.
    fn read(map: &Map<String, Value>) -> Self {
        let mut adjust = Self::default();
        for slider in Slider::all() {
            if let Some(value) = map.get(slider.key()).and_then(Value::as_f64) {
                adjust.set(slider, value as f32);
            }
        }
        if let Some(curves) = map.get("curves").and_then(Value::as_object) {
            for channel in Channel::ALL {
                let curve = curves.get(channel.key()).and_then(Curve::from_json);
                adjust.set_curve(channel, curve.unwrap_or_default());
            }
        }
        adjust
    }
}

impl Serialize for Adjust {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut map = to.serialize_map(None)?;
        self.write(&mut map)?;
        map.end()
    }
}

impl<'de> Deserialize<'de> for Adjust {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        Ok(Self::read(&Map::deserialize(from)?))
    }
}

/// A preset laid under the user's own adjustments. Its settings are part of the
/// edit, so photos stay the same when a preset is changed or deleted.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub name: String,
    pub amount: f32,
    pub adjust: Arc<Adjust>,
}

/// Everything done to a photo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub look: Option<Look>,
    pub adjust: Adjust,
    pub frame: Frame,
}

impl Edit {
    /// Only the crop and the turns.
    pub fn unedited(&self) -> Self {
        Self {
            frame: self.frame,
            ..Default::default()
        }
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("edits have only text keys")
    }

    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }

    /// Whether something isn't in focus, which needs a [`Scene`](crate::Scene).
    pub fn is_blurred(&self) -> bool {
        let look = self.look.as_ref();
        let look = look.map_or(0.0, |look| look.amount * look.adjust.get(Slider::BLUR));
        self.adjust.get(Slider::BLUR) + look > 0.0
    }

    /// Whether a group has been changed.
    pub fn has(&self, group: Group) -> bool {
        self.differs(&Self::default(), group)
    }

    /// Whether two edits differ in a group.
    pub fn differs(&self, other: &Self, group: Group) -> bool {
        match group {
            Group::Look => self.look != other.look,
            Group::Frame => self.frame != other.frame,
            Group::Curves => self.adjust.curves != other.adjust.curves,
            _ => Slider::in_group(group).any(|s| self.adjust.get(s) != other.adjust.get(s)),
        }
    }

    /// Takes a group over from another edit.
    pub fn take(&mut self, group: Group, from: &Self) {
        match group {
            Group::Look => self.look = from.look.clone(),
            Group::Frame => self.frame = from.frame,
            Group::Curves => self.adjust.curves = from.adjust.curves.clone(),
            _ => {
                for slider in Slider::in_group(group) {
                    self.adjust.set(slider, from.adjust.get(slider));
                }
            }
        }
    }

    /// The look and the user's own adjustments as one, for a new preset.
    pub fn flattened(&self) -> Adjust {
        let own = &self.adjust;
        let Some(look) = &self.look else {
            return own.clone();
        };
        let (amount, look) = (look.amount.clamp(0.0, 1.0), &*look.adjust);
        let mut all = Adjust::default();
        for slider in Slider::all() {
            all.set(slider, own.get(slider) + amount * look.get(slider));
        }
        // Tints are directions, so they can't just be added up.
        for (hue, tint) in [
            (Slider::SHADOW_HUE, Slider::SHADOW_TINT),
            (Slider::HIGHLIGHT_HUE, Slider::HIGHLIGHT_TINT),
        ] {
            let part = |adjust: &Adjust, amount: f32| {
                let (sin, cos) = (adjust.get(hue) * std::f32::consts::TAU).sin_cos();
                let strength = adjust.get(tint) * amount;
                (cos * strength, sin * strength)
            };
            let (a, b) = (part(own, 1.0), part(look, amount));
            let (x, y) = (a.0 + b.0, a.1 + b.1);
            all.set(hue, (y.atan2(x) / std::f32::consts::TAU).rem_euclid(1.0));
            all.set(tint, x.hypot(y));
        }
        // The look's curves come first, then the user's.
        let mixed = |channel, x: f32| x + amount * (look.curve(channel).at(x) - x);
        let plain = Channel::ALL[1..]
            .iter()
            .all(|&c| look.curve(c).is_straight());
        for channel in Channel::ALL {
            let through = |x: f32| match channel {
                Channel::Rgb if plain => own.curve(channel).at(mixed(channel, x)),
                Channel::Rgb => mixed(channel, x),
                _ if plain => own.curve(channel).at(x),
                _ => own
                    .curve(channel)
                    .at(own.curve(Channel::Rgb).at(mixed(channel, x))),
            };
            let mut at: Vec<f32> = (0..=24).map(|i| i as f32 / 24.0).collect();
            at.extend(look.curve(channel).points().iter().map(|p| p.0));
            at.extend(own.curve(channel).points().iter().map(|p| p.0));
            let points: Vec<_> = at.into_iter().map(|x| (x, through(x))).collect();
            if points.iter().any(|p| (p.0 - p.1).abs() > 1e-4) {
                all.set_curve(channel, Curve::new(&points));
            }
        }
        all
    }

    /// Repeats what was changed between two edits, and leaves the rest alone.
    pub fn follow(&mut self, before: &Self, after: &Self) {
        for slider in Slider::all() {
            if before.adjust.get(slider) != after.adjust.get(slider) {
                self.adjust.set(slider, after.adjust.get(slider));
            }
        }
        for channel in Channel::ALL {
            if before.adjust.curve(channel) != after.adjust.curve(channel) {
                let curve = after.adjust.curve(channel).clone();
                self.adjust.set_curve(channel, curve);
            }
        }
        for group in [Group::Look, Group::Frame] {
            if before.differs(after, group) {
                self.take(group, after);
            }
        }
    }
}

impl Serialize for Edit {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let mut map = to.serialize_map(None)?;
        if let Some(look) = &self.look {
            map.serialize_entry("look", look)?;
        }
        self.adjust.write(&mut map)?;
        if self.frame != Frame::default() {
            map.serialize_entry("frame", &self.frame)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Edit {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let mut map = Map::deserialize(from)?;
        let look = map.remove("look").map(serde_json::from_value).transpose();
        let frame = map.remove("frame").map(serde_json::from_value).transpose();
        Ok(Self {
            look: look.map_err(de::Error::custom)?,
            adjust: Adjust::read(&map),
            frame: frame.map_err(de::Error::custom)?.unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frame::Crop, looks};

    fn edited() -> Edit {
        let mut edit = Edit {
            look: Some(looks::film()[0].1.look(0.8)),
            ..Default::default()
        };
        edit.adjust.set(Slider::EXPOSURE, 0.35);
        edit.adjust.set(Slider::mixer(5, 1), -0.2);
        edit.adjust
            .set_curve(Channel::Red, Curve::new(&[(0.0, 0.1), (1.0, 0.9)]));
        edit.frame.turns = 1;
        edit.frame.angle = -2.5;
        edit.frame.crop = Crop {
            x: 0.4,
            y: 0.5,
            width: 0.5,
            height: 0.25,
        };
        edit
    }

    #[test]
    fn edits_survive_being_stored() {
        let edit = edited();
        let json = edit.to_json();
        assert_eq!(Edit::from_json(&json).unwrap(), edit, "{json}");
        assert!(json.contains(r#""exposure":0.35"#) && json.contains(r#""blue_saturation":-0.2"#));
        assert_eq!(Edit::default().to_json(), "{}");
        assert!(Edit::from_json("{}").unwrap().is_default());

        // From another version, or damaged.
        let odd = r#"{"dehaze":0.5,"contrast":7,"tint":"no","curves":{"red":[[0,0]],"rgb":3}}"#;
        let odd = Edit::from_json(odd).unwrap();
        assert_eq!(odd.adjust.get(Slider::CONTRAST), 1.0);
        assert!(!odd.has(Group::Color) && !odd.has(Group::Curves));
        assert!(
            Edit::from_json(r#"{"frame":{"turns":"x"}}"#).is_err() && Edit::from_json("").is_err()
        );
    }

    #[test]
    fn sliders_are_what_they_say() {
        for slider in Slider::all() {
            let (low, high) = slider.range();
            assert!(low <= 0.0 && high > 0.0);
            assert_eq!(Slider::all().filter(|s| s.key() == slider.key()).count(), 1);
        }
        assert_eq!(Slider::mixer(0, 0), Slider::RED_HUE);
        assert_eq!(Slider::mixer(7, 2), Slider::MAGENTA_LIGHT);
        assert_eq!(Slider::MAGENTA_LIGHT.0 as usize + 1, Slider::COUNT);
        let mut adjust = Adjust::default();
        adjust.set(Slider::TINT, -0.00001);
        assert!(adjust.is_default());
        adjust.set(Slider::TINT, f32::NAN);
        assert!(adjust.is_default());
    }

    #[test]
    fn copying_takes_only_what_was_asked() {
        let from = edited();
        let mut to = Edit::default();
        to.adjust.set(Slider::GRAIN, 0.5);
        to.adjust.set(Slider::CONTRAST, 0.5);
        for group in [Group::Light, Group::Mixer] {
            to.take(group, &from);
        }
        assert_eq!(to.adjust.get(Slider::EXPOSURE), 0.35);
        // All of the group, including what's zero there.
        assert_eq!(to.adjust.get(Slider::CONTRAST), 0.0);
        assert_eq!(to.adjust.get(Slider::GRAIN), 0.5);
        for group in Group::ALL {
            let taken = [Group::Light, Group::Mixer, Group::Effects].contains(&group);
            assert_eq!(to.has(group), taken, "{group:?}");
        }

        // Following repeats a single change.
        let mut after = from.clone();
        after.adjust.set(Slider::SHADOWS, 0.3);
        after.adjust.set_curve(Channel::Red, Curve::default());
        let mut other = Edit::default();
        other.adjust.set(Slider::EXPOSURE, 1.0);
        other.follow(&from, &after);
        assert_eq!(other.adjust.get(Slider::SHADOWS), 0.3);
        assert_eq!(other.adjust.get(Slider::EXPOSURE), 1.0);
        assert!(other.look.is_none() && other.frame == Frame::default());
    }
}
