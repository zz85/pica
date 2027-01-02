//! Photos in a slideshow that aren't flat: how somebody goes past them, and having them
//! ready for that.

use crate::{
    pictures::{Detail, Pictures},
    viewer::onto,
};
use pica_edit::{Depth, Developer, Edit, Place, Relief, View};
use pica_grid::Area;
use std::{collections::HashMap, f64::consts::TAU};

/// How far the nearest moves against the farthest on each side of the middle, in widths
/// and in heights of the photo, and how much larger it gets.
const ASIDE: f64 = 0.016;
const RISE: f64 = 0.007;
const CLOSER: f64 = 0.03;
/// How far somebody gets around a photo to each side of the middle while it's up, and how far
/// above it or below it, in radians.
const GOES: f64 = 0.26;
const RISES: f64 = 0.06;
/// How much further that goes from one photo to the next.
const SWINGS: f64 = 0.3;
/// What the mouse can add: to the sides, and up and down. This much of what the camera does by
/// itself is less then.
const LOOKS: (f64, f64) = (0.26, 0.14);
const YIELDS: f64 = 0.6;
/// How far what it's about is from the farthest then, in lengths of the photo, and how far the
/// nearest can be from that.
const BEHIND: f64 = 0.34;
const THICK: f64 = 0.7;
/// What stays in its place is this much of the way from the middle of a photo to what it's
/// about. Otherwise, one side of the photo would come very near.
const TOWARDS: f64 = 0.5;
/// How far its edges can be from what it's about, in lengths of the photo.
const APART: f64 = 0.12;
/// How far the nearest moves against the farthest if the mouse goes from the middle to a side,
/// or up or down, as above.
const LEANS: (f64, f64) = (0.07, 0.03);
/// How much of that goes past the edges of a photo, where it's there once more the other way
/// around. So it doesn't have to be much larger.
const PAST: f64 = 0.6;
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
    /// Somebody goes around it, and doesn't only go past it.
    pub around: Option<Around>,
}

/// Going around what's in a photo.
#[derive(Clone, Copy, Debug)]
pub struct Around {
    /// Where that is, with both parts from 0 to 1.
    pub middle: (f64, f64),
    /// From one photo to the next, it's quicker: from -1, where it comes from, to 1, where it
    /// goes.
    pub swing: f64,
    /// How much it covers of what's behind it, from 0 to 1.
    pub covers: f64,
}

/// A photo with its depths on the graphics card.
struct Carved {
    relief: Relief,
    /// How near its edges are.
    rim: f32,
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
                        rim: depth.rim(),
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
        (at, screen, target): (Area, Area, (u32, u32)),
        part: f32,
        stand: Stand,
    ) -> bool {
        let Some(carved) = self.carved.get(&photo) else {
            return false;
        };
        let (view, larger) = view(stand, carved.rim, self.lean, at, screen);
        let place = Place {
            part,
            ..onto(grown(at, larger), target)
        };
        developer.draw_relief(pass, &carved.relief, time, place, view);
        true
    }
}

/// From where a photo is seen, and how much larger or smaller it has to be than in its place,
/// so that there's something of it everywhere, or all of it is on the screen.
/// `rim` is how near its edges are.
fn view(stand: Stand, rim: f32, lean: [f64; 2], at: Area, screen: Area) -> (View, f64) {
    let Stand {
        turn,
        part,
        pivot,
        deep,
        around,
    } = stand;
    let way = 2.0 * part.clamp(0.0, 1.0) - 1.0;
    let sign = |on: bool| if on { 1.0 } else { -1.0 };
    let (right, up) = (sign(turn.is_multiple_of(2)), sign(turn % 4 < 2));
    if let Some(Around {
        middle,
        swing,
        covers,
    }) = around
    {
        // Always the same way around, so that one photo goes on where the last one ended.
        // A panorama isn't as deep as it's wide.
        let narrow = at.width.min(at.height) / at.width.max(at.height).max(1.0);
        let thick = (BEHIND / f64::from(pivot).max(1e-3)).min(THICK) * (1.6 * narrow).min(1.0);
        let apart = (APART / thick.max(1e-3)) as f32;
        let stays = |middle: f64| (0.5 + TOWARDS * (middle - 0.5)) as f32;
        let turned = |across: f64, down: f64| View {
            turn: [across, down].map(|angle| (deep * angle) as f32),
            around: [stays(middle.0), stays(middle.1)],
            thick: (deep * thick) as f32,
            pivot,
            framed: covers as f32,
            // What's far away would take it to the sides, and it'd have to be small for that.
            rim: pivot + (rim - pivot).clamp(-apart, apart),
            ..View::default()
        };
        let own = |lean: f64| 1.0 - YIELDS * lean.abs();
        let across = GOES * own(lean[0]) * way + SWINGS * swing - LOOKS.0 * lean[0];
        // From above: what's near is below on most photos, and nobody sees past that then.
        let above = RISES * (0.5 + 0.5 * (way * TAU / 4.0).cos());
        let down = above * own(lean[1]) - LOOKS.1 * lean[1];
        // However far somebody goes, it's the same size, and all of it is there.
        let most = |goes: f64, looks: f64| goes.max(goes * own(1.0) + looks);
        let (most_across, most_down) = (most(GOES, LOOKS.0), most(RISES, LOOKS.1));
        // What's nearer is larger, so a corner can be further out before the end of the way,
        // and by a pixel or two between these.
        let ways = (0..15).map(|i| (f64::from(i % 5) / 2.0 - 1.0, f64::from(i / 5) - 1.0));
        let views = ways.map(|(x, y)| turned(x * most_across, y * most_down));
        let fits = views.map(|view| fitting(&view, at, screen));
        return (turned(across, down), fits.fold(1.0, f64::min) - 1.0);
    }
    // That's as far for a tall photo.
    let leans = LEANS.0 * (at.height / at.width.max(1.0)).clamp(1.0, 1.5);
    let aside = [
        ASIDE * right * way + leans * lean[0],
        RISE * right * up * way + LEANS.1 * lean[1],
    ];
    let closer = CLOSER * (1.0 + up * way) / 2.0;
    let reach = f64::from(pivot.max(1.0 - pivot));
    let view = View {
        aside: aside.map(|aside| (deep * aside) as f32),
        closer: (deep * closer) as f32,
        pivot,
        ..View::default()
    };
    let most = ASIDE + (1.0 - PAST) * leans;
    let larger = (1.0 + deep * CLOSER * reach) / (1.0 - 2.0 * deep * most * reach);
    (view, larger - 1.0)
}

/// How large a photo can be so that it's on the screen with all of its corners, seen from
/// there. 1 if it can stay as it is.
fn fitting(view: &View, at: Area, screen: Area) -> f64 {
    let size = [at.width, at.height].map(|v| v as f32);
    let corners = [[0.0, 0.0], [0.0, 1.0], [1.0, 0.0], [1.0, 1.0]];
    let corners = corners.map(|corner| {
        view.shown(corner, size, view.rim)
            .map(|v| f64::from(v) - 0.5)
    });
    // How far it is from the middle of the photo to each side, and how far it can be.
    let (x, y) = at.middle();
    let sides = [
        (0, -1.0, x - screen.x, at.width),
        (0, 1.0, screen.x + screen.width - x, at.width),
        (1, -1.0, y - screen.y, at.height),
        (1, 1.0, screen.y + screen.height - y, at.height),
    ];
    let fits = sides.into_iter().map(|(way, sign, room, long)| {
        let far = corners.iter().map(|corner| sign * corner[way]);
        room / (long * far.fold(1e-6, f64::max))
    });
    fits.fold(1.0, f64::min)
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

    const SCREEN: Area = Area {
        x: 0.0,
        y: 0.0,
        width: 1440.0,
        height: 900.0,
    };

    /// As large as it can be in the middle of the screen, or with something of it everywhere.
    fn whole(width: f64, height: f64, covers: bool) -> Area {
        let (x, y) = (SCREEN.width / width, SCREEN.height / height);
        let scale = if covers { x.max(y) } else { x.min(y) };
        let (width, height) = (width * scale, height * scale);
        Area {
            x: (SCREEN.width - width) / 2.0,
            y: (SCREEN.height - height) / 2.0,
            width,
            height,
        }
    }

    fn all_of<const A: usize, const B: usize, T: Copy, U: Copy>(
        first: [T; A],
        second: [U; B],
    ) -> impl Iterator<Item = (T, U)> {
        let with = move |a| second.into_iter().map(move |b| (a, b));
        first.into_iter().flat_map(with)
    }

    #[test]
    fn nobody_sees_past_the_edge_of_a_photo() {
        let stands = all_of([0.0, 0.5, 1.0], [0.0, 0.3, 0.7, 1.0]);
        for (turn, (part, pivot)) in stands.flat_map(|one| [0, 1, 2, 3].map(|turn| (turn, one))) {
            let stand = Stand {
                turn,
                part,
                pivot,
                deep: 1.0,
                around: None,
            };
            for (size, lean) in all_of(
                [(3.0, 2.0), (2.0, 3.0)],
                [[0.0; 2], [-1.0, -1.0], [0.0, 1.0], [1.0, 1.0]],
            ) {
                let at = whole(size.0, size.1, true);
                let (view, larger) = view(stand, 0.5, lean, at, SCREEN);
                assert!((0.0..0.2).contains(&larger), "{larger}");
                // By itself, it never gets there. The mouse goes a little further, where the
                // photo is there once more.
                let most = if lean == [0.0; 2] { 0.5 } else { 0.57 };
                for (depth, corner) in all_of([0.0, 1.0], [-0.5, 0.5]) {
                    let from = depth - pivot;
                    for aside in view.aside {
                        // What the shader does, for the edges of the frame.
                        let at = corner / (1.0 + larger as f32);
                        let hit = at * (1.0 - view.closer * from) + aside * from;
                        assert!(hit.abs() < most + 1e-5, "{turn} {part} {pivot}: {hit}");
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
            around: None,
        };
        let (seen, larger) = view(flat, 0.5, [1.0, 1.0], whole(3.0, 2.0, true), SCREEN);
        assert_eq!((seen.aside, seen.closer, larger), ([0.0; 2], 0.0, 0.0));
        let around = Some(Around {
            middle: (0.2, 0.7),
            swing: 1.0,
            covers: 1.0,
        });
        let stand = Stand { around, ..flat };
        let (seen, larger) = view(stand, 0.5, [1.0, 1.0], whole(3.0, 2.0, false), SCREEN);
        assert!(seen.turn == [0.0; 2] && seen.thick == 0.0 && larger.abs() < 1e-4);
    }

    #[test]
    fn all_of_a_photo_is_on_the_screen_while_somebody_goes_around_it() {
        let middles = [(0.5, 0.5), (0.1, 0.9), (0.8, 0.3)];
        let sizes = [(3.0, 2.0), (2.0, 3.0), (16.0, 10.0), (8.0, 1.0)];
        let stands = [(0, 0.05, 0.9), (1, 0.5, 0.0), (2, 1.0, 0.1), (3, 0.8, 0.8)];
        for ((middle, size), (turn, pivot, rim)) in
            all_of(middles, sizes).flat_map(|one| stands.map(|stand| (one, stand)))
        {
            let place = whole(size.0, size.1, false);
            let long = [place.width as f32, place.height as f32];
            let at = |step: i32| {
                // It swings in, is up, and swings out.
                let part = step as f64 / 400.0;
                let (came, left) = (1.0 - part / 0.2, (part - 0.8) / 0.2);
                let swing = left.max(0.0).powi(2) - came.max(0.0).powi(2);
                let around = Some(Around {
                    middle,
                    swing,
                    covers: 1.0,
                });
                let stand = Stand {
                    turn,
                    part,
                    pivot,
                    deep: 1.0,
                    around,
                };
                let lean = [(part * 9.0).sin(), (part * 7.0).cos()];
                let (view, larger) = view(stand, rim, lean, place, SCREEN);
                (view, larger, swing)
            };
            let mut last = at(0);
            for step in 0..=400 {
                let (view, larger, swing) = at(step);
                let moved = [0, 1].map(|i| (view.turn[i] - last.0.turn[i]).abs());
                assert!(moved[0].max(moved[1]) < 0.02, "{step}: {moved:?}");
                // It's always the same size, and large enough to see something.
                assert!(
                    larger == last.1 && (-0.35..=0.0).contains(&larger),
                    "{size:?} {middle:?} {pivot}: {larger}"
                );
                last = (view, larger, swing);
                let drawn = grown(place, larger);
                for corner in all_of([0.0, 1.0], [0.0, 1.0]) {
                    let corner: [f32; 2] = corner.into();
                    let shown = view.shown(corner, long, view.rim);
                    let hit = view.sight(shown, long, view.rim);
                    let off = (hit[0] - corner[0]).abs().max((hit[1] - corner[1]).abs());
                    assert!(off < 1e-3, "{hit:?} isn't {corner:?}");
                    // While it comes and goes, a corner can be past the edge.
                    if swing != 0.0 {
                        continue;
                    }
                    let x = drawn.x + f64::from(shown[0]) * drawn.width;
                    let y = drawn.y + f64::from(shown[1]) * drawn.height;
                    let is = (-5.0..=SCREEN.width + 5.0).contains(&x)
                        && (-5.0..=SCREEN.height + 5.0).contains(&y);
                    assert!(is, "{size:?} {middle:?} {pivot} {step}: {x} {y}");
                }
            }
        }
    }
}
