//! Photos in a slideshow that aren't flat: how somebody goes past them, and having them
//! ready for that.

use crate::{
    pictures::{Detail, Pictures},
    viewer::onto,
};
use pica_edit::{Depth, Developer, Edit, Place, Relief, View};
use pica_grid::Area;
use std::collections::HashMap;

/// How far the nearest moves against the farthest on each side of the middle, in widths
/// and in heights of the photo, and how much larger it gets.
const ASIDE: f64 = 0.016;
const RISE: f64 = 0.007;
const CLOSER: f64 = 0.03;
/// How much of that the mouse can add.
const LEAN: f64 = 1.0;
/// How fast the view follows the mouse, in parts of the way for each second.
const FOLLOWS: f64 = 5.0;

/// Where somebody is who goes past a photo.
#[derive(Clone, Copy, Debug)]
pub struct Stand {
    /// Each photo is passed in another way.
    pub turn: u32,
    /// How much of the way is behind them, from 0 to 1.
    pub part: f64,
    /// How near is what stays in its place.
    pub pivot: f32,
    /// How much depth there is, from 0 to 1.
    pub deep: f64,
}

/// A photo with its depths on the graphics card.
struct Carved {
    relief: Relief,
    edit: Edit,
    /// What it was made from, and for which size.
    longest: u32,
    wanted: f64,
}

#[derive(Default)]
pub struct Reliefs {
    /// None for a photo that nobody can tell about.
    depths: HashMap<u32, Option<Depth>>,
    carved: HashMap<u32, Carved>,
    /// Where the mouse is, from -1 to 1 to each side, and where the view has got to.
    mouse: [f64; 2],
    lean: [f64; 2],
}

impl Reliefs {
    /// Says how near everything in a photo is. Others are forgotten, unless they're to stay.
    pub fn know(&mut self, photo: u32, depth: Option<Depth>, stays: impl Fn(u32) -> bool) {
        self.depths.retain(|photo, _| stays(*photo));
        self.carved.remove(&photo);
        self.depths.insert(photo, depth);
    }

    pub fn knows(&self, photo: u32) -> bool {
        self.depths.contains_key(&photo)
    }

    /// How near a place in a photo is, if that's known. Both parts go from 0 to 1.
    pub fn near(&self, photo: u32, at: (f64, f64)) -> Option<f32> {
        Some(self.depths.get(&photo)?.as_ref()?.at(at))
    }

    /// The mouse is there now, from -1 to 1 to each side.
    pub fn look(&mut self, x: f64, y: f64) {
        self.mouse = [x, y].map(|v| v.clamp(-1.0, 1.0));
    }

    /// Follows the mouse. Returns whether it's still on its way.
    pub fn tick(&mut self, seconds: f64) -> bool {
        let part = 1.0 - (-seconds * FOLLOWS).exp();
        let mut moves = false;
        for (at, to) in self.lean.iter_mut().zip(self.mouse) {
            *at += (to - *at) * part;
            moves |= (to - *at).abs() > 0.002;
        }
        moves
    }

    /// Only keeps what's wanted, and makes what's missing of that: the photo, its edit, how
    /// many pixels its longer side has on the screen, and whether it's there already. Of those
    /// that aren't, it makes no more than one at a time.
    pub fn carve(
        &mut self,
        developer: &Developer,
        pictures: &mut Pictures,
        wanted: &[(u32, Edit, f64, bool)],
    ) {
        self.carved
            .retain(|photo, _| wanted.iter().any(|one| one.0 == *photo));
        for (photo, edit, longest, now) in wanted {
            let Some(Some(depth)) = self.depths.get(photo) else {
                continue;
            };
            let Some(picture) = pictures.get(*photo) else {
                continue;
            };
            if !now && picture.detail < Detail::Screen && !picture.limited {
                continue;
            }
            let is_good = |made: &Carved| {
                let larger = made.longest < picture.longest || made.wanted * 1.1 < *longest;
                made.edit == *edit && !larger
            };
            if self.carved.get(photo).is_some_and(is_good) {
                continue;
            }
            let (from, size) = (picture.longest, (longest * (1.0 + ASIDE)).ceil() as u32);
            let Some(print) = picture.print(0) else {
                continue;
            };
            match developer.relief(print, edit, depth, size) {
                Ok(relief) => {
                    let made = Carved {
                        relief,
                        edit: edit.clone(),
                        longest: from,
                        wanted: *longest,
                    };
                    self.carved.insert(*photo, made);
                }
                Err(_) => _ = self.depths.insert(*photo, None),
            }
            if !now {
                break;
            }
        }
    }

    /// Draws a photo from where somebody is. Without depths, it says so and does nothing.
    /// `time` is for a photo that's there more than once.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        (photo, time): (u32, usize),
        (at, target): (Area, (u32, u32)),
        part: f32,
        stand: Stand,
    ) -> bool {
        let Some(carved) = self.carved.get(&photo) else {
            return false;
        };
        let (view, larger) = view(stand, self.lean);
        let place = Place {
            part,
            ..onto(grown(at, larger), target)
        };
        developer.draw_relief(pass, &carved.relief, time, place, view);
        true
    }
}

/// From where the photo is seen, and how much larger it has to be, so that there's something
/// of it everywhere.
fn view(stand: Stand, lean: [f64; 2]) -> (View, f64) {
    let Stand {
        turn,
        part,
        pivot,
        deep,
    } = stand;
    let way = 2.0 * part.clamp(0.0, 1.0) - 1.0;
    let sign = |on: bool| if on { 1.0 } else { -1.0 };
    let (right, up) = (sign(turn.is_multiple_of(2)), sign(turn % 4 < 2));
    let aside = [
        ASIDE * (right * way + LEAN * lean[0]),
        RISE * (right * up * way + LEAN * lean[1]),
    ];
    let closer = CLOSER * (1.0 + up * way) / 2.0;
    let reach = f64::from(pivot.max(1.0 - pivot));
    let view = View {
        aside: aside.map(|aside| (deep * aside) as f32),
        closer: (deep * closer) as f32,
        pivot,
    };
    let most = ASIDE * (1.0 + LEAN);
    let larger = (1.0 + deep * CLOSER * reach) / (1.0 - 2.0 * deep * most * reach);
    (view, larger - 1.0)
}

/// Larger by a part of its size, around its middle.
fn grown(area: Area, by: f64) -> Area {
    let (width, height) = (area.width * by, area.height * by);
    Area {
        x: area.x - width / 2.0,
        y: area.y - height / 2.0,
        width: area.width + width,
        height: area.height + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_sees_past_the_edge_of_a_photo() {
        for turn in 0..4 {
            for (part, x, y) in [(0.0, -1.0, -1.0), (0.5, 0.0, 1.0), (1.0, 1.0, 1.0)] {
                for pivot in [0.0, 0.3, 0.7, 1.0] {
                    let stand = Stand {
                        turn,
                        part,
                        pivot,
                        deep: 1.0,
                    };
                    let (view, larger) = view(stand, [x, y]);
                    for (depth, corner) in [(0.0, -0.5), (0.0, 0.5), (1.0, -0.5), (1.0, 0.5)] {
                        let from = depth - pivot;
                        for aside in view.aside {
                            // What the shader does, for the edges of the frame.
                            let at = corner / (1.0 + larger as f32);
                            let hit = at * (1.0 - view.closer * from) + aside * from;
                            assert!(hit.abs() < 0.50001, "{turn} {part} {pivot}: {hit}");
                        }
                    }
                }
            }
        }
        // Without any depth, it's the photo.
        let flat = Stand {
            turn: 1,
            part: 0.3,
            pivot: 0.4,
            deep: 0.0,
        };
        let (view, larger) = view(flat, [1.0, 1.0]);
        assert_eq!((view.aside, view.closer, larger), ([0.0; 2], 0.0, 0.0));
    }
}
