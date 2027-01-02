//! One photo, large: where it is on screen, and drawing it there.

use crate::{
    around::Around,
    crop::CropView,
    motion::Glide,
    pictures::{Detail, Picture, Pictures, Want},
    stage::Room,
    table::Table,
};
use pica_edit::{Developer, Edit, Lens, Place, Slider};
use pica_grid::Area;

/// Seconds for a photo to grow out of the grid.
const OPENING: f32 = 0.22;
/// How long that waits for a picture to show.
const PATIENCE: f64 = 0.15;
/// Between the two photos of a comparison, in pixels.
const GAP: f64 = 4.0;
/// Around a photo while cropping, in points. Handles and the bar go here.
const CROP_MARGIN: f64 = 72.0;
/// The most room for the overview, and what's left around it, in points.
const MAP: (f64, f64) = (170.0, 130.0);
const MAP_MARGIN: f64 = 12.0;

/// How the original is shown next to the edited photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Compare {
    No,
    /// Only the original.
    Original,
    /// The original on the left of a line, at this part of the width.
    Split(f64),
    SideBySide,
}

pub struct Viewer {
    pub photo: u32,
    pub edit: Edit,
    /// Photos the user could go to next, most likely first.
    pub nearby: Vec<u32>,
    pub compare: Compare,
    /// Shown instead, if several photos are compared.
    pub table: Option<Table>,
    pub lens: Lens,
    /// From the photo's place in the grid to the full view.
    pub opened: Glide,
    /// From the normal view to all of the photo with a crop on it.
    pub cropping: Glide,
    /// Somebody looks around in the photo.
    pub around: Option<Around>,
    /// The overview, while a photo is only partly in view.
    map: Glide,
    /// What's on screen. The photo before, until this one is there.
    drawn: Option<(u32, Edit)>,
    waited: f64,
}

impl Viewer {
    pub fn new(photo: u32, edit: Edit) -> Self {
        let mut opened = Glide::new(OPENING);
        opened.go(true);
        Self {
            photo,
            edit,
            nearby: Vec::new(),
            compare: Compare::No,
            table: None,
            lens: Lens::new((1.0, 1.0), 0.0, (1, 1)),
            opened,
            cropping: Glide::new(0.18),
            around: None,
            map: Glide::new(0.18),
            drawn: None,
            waited: 0.0,
        }
    }

    /// The part of the view that the edited photo has to itself.
    pub fn own(&self, view: Area) -> Area {
        if self.compare != Compare::SideBySide || !self.cropping.is_off() {
            return view;
        }
        let width = ((view.width - GAP) / 2.0).max(1.0);
        Area {
            x: view.x + view.width - width,
            width,
            ..view
        }
    }

    /// Moves on, and follows changes to the photo and the view. Returns whether
    /// there's more to come.
    pub fn tick(&mut self, seconds: f64, pictures: &mut Pictures, room: &Room) -> bool {
        let ready = pictures.get(self.photo).is_some();
        if ready {
            self.drawn = Some((self.photo, self.edit.clone()));
        }
        let laid = self.table.as_mut().is_some_and(|table| {
            table.tick(seconds, pictures, (room.photo, room.margin, room.scale))
        });
        let own = self.own(room.photo);
        if let Some((photo, edit)) = &self.drawn
            && let Some(picture) = pictures.get(*photo)
        {
            let size = edit.frame.size(picture.full);
            self.lens.follow(*photo, picture.full);
            self.lens.resize((own.width, own.height), room.margin, size);
        }
        self.waited += seconds;
        let start = ready || self.waited > PATIENCE || !self.opened.is_on();
        let opening = !start || self.opened.tick(seconds);
        let cropping = self.cropping.tick(seconds);
        let moving = self.lens.tick(seconds) | self.tick_around(seconds, pictures, room);
        self.map.go(self.needs_map());
        moving | self.map.tick(seconds) | opening | cropping | laid
    }

    fn needs_map(&self) -> bool {
        let [.., width, height] = self.lens.seen();
        let partly = !self.lens.is_whole() && width.min(height) < 0.98;
        let flat = self.table.is_none() && self.around.is_none();
        partly && flat && self.opened.is_on() && !self.cropping.is_on()
    }

    /// Where the overview is, and the part of it that's in view.
    pub fn map(&self, room: &Room) -> Option<(Area, Area)> {
        if self.map.is_off() || self.around.is_some() {
            return None;
        }
        let [.., width, height] = self.lens.place();
        let margin = MAP_MARGIN * room.scale;
        let fit = (MAP.0 * room.scale / width).min(MAP.1 * room.scale / height);
        let (width, height) = ((width * fit).round(), (height * fit).round());
        // It comes in from the side.
        let away = (1.0 - self.map.value() as f64) * (width + margin);
        let map = Area {
            x: (room.photo.x + margin - away).round(),
            y: room.photo.y + room.photo.height - margin - height,
            width,
            height,
        };
        let [x, y, across, down] = self.lens.seen();
        let seen = Area {
            x: map.x + x * width,
            y: map.y + y * height,
            width: across * width,
            height: down * height,
        };
        Some((map, seen))
    }

    /// Changes the zoom around a place in the window, or else the middle.
    pub fn look(
        &mut self,
        at: Option<(f64, f64)>,
        view: Area,
        change: impl Fn(&mut Lens, (f64, f64)),
    ) {
        if let Some(table) = &mut self.table {
            table.look(at, change);
            return;
        }
        let own = self.own(view);
        // Both photos of a comparison zoom the same way.
        let at = at.map_or((own.width / 2.0, own.height / 2.0), |(x, y)| {
            let x = if x < own.x { x - view.x } else { x - own.x };
            (x, y - own.y)
        });
        change(&mut self.lens, at);
    }

    /// Whether a place in the window is on the photo, and not beside it. Several
    /// that are compared have nothing beside them.
    pub fn is_on(&self, (x, y): (f64, f64), view: Area) -> bool {
        if self.table.is_some() || self.around.is_some() {
            return true;
        }
        let own = self.own(view);
        let left = if x < own.x { view.x } else { own.x };
        let [across, down, width, height] = self.lens.place();
        let photo = Area {
            x: left + across,
            y: own.y + down,
            width,
            height,
        };
        photo.contains(x, y)
    }

    /// Which place on the photo is at one in the window, with both from 0 to 1. None if
    /// that's beside it, or if there's more than this photo.
    pub fn place_at(&self, (x, y): (f64, f64), view: Area) -> Option<(f64, f64)> {
        if self.table.is_some() || self.around.is_some() {
            return None;
        }
        let own = self.own(view);
        let left = if x < own.x { view.x } else { own.x };
        let [across, down, width, height] = self.lens.place();
        let at = ((x - left - across) / width, (y - own.y - down) / height);
        let inside = |v: f64| (0.0..1.0).contains(&v);
        (inside(at.0) && inside(at.1)).then_some(at)
    }

    /// The lens of the photo that's open.
    pub fn lens(&self) -> &Lens {
        let spots = self.table.iter().flat_map(|table| &table.spots);
        let own = spots.into_iter().find(|spot| spot.photo == self.photo);
        own.map_or(&self.lens, |spot| &spot.lens)
    }

    pub fn show_edit(&mut self, edit: &Edit) {
        self.edit = edit.clone();
        let spots = self.table.iter_mut().flat_map(|table| &mut table.spots);
        for spot in spots.filter(|spot| spot.photo == self.photo) {
            spot.edit = edit.clone();
        }
    }

    /// Pictures this view needs, most wanted first.
    pub fn wants(&self, pictures: &mut Pictures) -> Vec<Want> {
        if let Some(table) = &self.table {
            return table.wants(self.photo, pictures);
        }
        let mut wants = vec![(self.photo, Detail::Thumb), (self.photo, Detail::Screen)];
        if let Some(picture) = pictures.get(self.photo) {
            let longest = picture.full.0.max(picture.full.1) as f64;
            let around = self.around.as_ref();
            let scale = around.map_or(self.lens.scale(), |around| around.scale(longest));
            // Also when a small crop fills the screen.
            if picture.longest as f64 * 1.05 < longest * scale.min(1.0) {
                wants.push((self.photo, Detail::Full));
            }
        }
        wants.extend(self.nearby.iter().map(|&photo| (photo, Detail::Thumb)));
        let next = self.nearby.iter().take(2);
        wants.extend(next.map(|&photo| (photo, Detail::Screen)));
        // Stays until there's something else to show.
        wants.extend(self.drawn.iter().map(|drawn| (drawn.0, Detail::Thumb)));
        wants
    }

    /// While cropping, how the crop is seen now, and where it is on screen.
    pub fn crop(&self, pictures: &mut Pictures, room: &Room) -> Option<(CropView, Area)> {
        let picture = pictures.get(self.photo)?;
        let (view, margin) = (room.photo, CROP_MARGIN * room.scale);
        let cropping = CropView::new(self.edit.frame, picture.full, view, margin);
        let part = self.cropping.value() as f64;
        let [x, y, width, height] = self.lens.place();
        let normal = Area {
            x: view.x + x,
            y: view.y + y,
            width,
            height,
        };
        Some((cropping, normal.towards(cropping.rect(), part)))
    }

    /// Draws the photo. `cell` is its place in the grid.
    pub fn draw(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        cell: Area,
        room: &Room,
    ) {
        let inside = self.around.as_ref().is_some_and(Around::is_all);
        if !inside || self.opened.value() < 1.0 {
            self.draw_photo(pass, developer, pictures, cell, room);
        }
        self.draw_around(pass, developer, pictures, room);
        if let Some((map, _)) = self.map(room)
            && let Some((photo, edit)) = &self.drawn
            && let Some(picture) = pictures.get(*photo)
            && scissor(pass, map, room.size)
        {
            let original = (self.compare == Compare::Original).then(|| edit.unedited());
            let edit = original.as_ref().unwrap_or(edit);
            developer.draw(pass, &mut picture.map, edit, onto(map, room.size));
        }
    }

    /// Draws what somebody sees who looks around in the photo, over the photo itself.
    fn draw_around(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        room: &Room,
    ) {
        if let Some(around) = &self.around
            && let Some((photo, edit)) = &self.drawn
            && around.photo == *photo
            && let Some(picture) = pictures.get(*photo)
            && scissor(pass, room.photo, room.size)
        {
            let original = (self.compare == Compare::Original).then(|| edit.unedited());
            let edit = original.as_ref().unwrap_or(edit);
            let place = Place {
                part: around.opened.value() * self.opened.value(),
                ..onto(room.photo, room.size)
            };
            // There's no overview now that would need the other one.
            let print = match self.compare {
                Compare::Original => &mut picture.before,
                _ => &mut picture.map,
            };
            developer.draw_around(pass, print, edit, (&around.globe, &around.gaze), place);
        }
    }

    fn draw_photo(
        &self,
        pass: &mut wgpu::RenderPass,
        developer: &Developer,
        pictures: &mut Pictures,
        cell: Area,
        room: &Room,
    ) {
        let (view, target) = (room.photo, room.size);
        if let Some(table) = &self.table {
            let original = self.compare == Compare::Original;
            table.draw(pass, developer, pictures, original, target);
            return;
        }
        let Some((photo, edit)) = &self.drawn else {
            return;
        };
        if !self.cropping.is_off()
            && *photo == self.photo
            && let Some((_, rect)) = self.crop(pictures, room)
        {
            let picture = pictures.get(*photo).expect("the crop needs it, too");
            if scissor(pass, view, target) {
                draw_around(pass, developer, picture, edit, (rect, view), target);
            }
            return;
        }
        let Some(picture) = pictures.get(*photo) else {
            return;
        };
        let own = self.own(view);
        let [x, y, width, height] = self.lens.place();
        let full = Area {
            x: own.x + x,
            y: own.y + y,
            width,
            height,
        };
        let part = self.opened.value() as f64;
        // In the grid, a photo covers its cell and what's outside is cut off.
        let cover = (cell.width / width).max(cell.height / height);
        let small = Area {
            x: cell.x + (cell.width - width * cover) / 2.0,
            y: cell.y + (cell.height - height * cover) / 2.0,
            width: width * cover,
            height: height * cover,
        };
        let at = if part < 1.0 {
            small.towards(full, part)
        } else {
            full
        };
        let seen = |own: Area, full: Area| cell.towards(full.within(own), part);
        let place = |at: Area| onto(at, target);
        let original = edit.unedited();
        let mut both = seen(own, full);
        match self.compare {
            Compare::No => {}
            Compare::Original => {
                if scissor(pass, both, target) {
                    developer.draw(pass, &mut picture.before, &original, place(at));
                }
                return;
            }
            Compare::Split(line) => {
                let line = view.x + view.width * line;
                let left = Area {
                    width: (line - both.x).clamp(0.0, both.width),
                    ..both
                };
                if scissor(pass, left, target) {
                    developer.draw(pass, &mut picture.before, &original, place(at));
                }
                both.x += left.width;
                both.width -= left.width;
            }
            Compare::SideBySide => {
                let by = own.x - view.x;
                let left = |area: Area| Area {
                    x: area.x - by,
                    ..area
                };
                if scissor(pass, seen(left(own), left(full)), target) {
                    developer.draw(pass, &mut picture.before, &original, place(left(at)));
                }
            }
        }
        if scissor(pass, both, target) {
            developer.draw(pass, &mut picture.after, edit, place(at));
        }
    }
}

/// Draws all of a photo that's in view, given where its crop is.
fn draw_around(
    pass: &mut wgpu::RenderPass,
    developer: &Developer,
    picture: &mut Picture,
    edit: &Edit,
    (rect, view): (Area, Area),
    target: (u32, u32),
) {
    let scale = rect.width / edit.frame.size(picture.full).0 as f64;
    let (from, to) = (rect.middle(), view.middle());
    let pixels = |length: f64| (length / scale) as f32;
    let middle = [pixels(to.0 - from.0), pixels(to.1 - from.1)];
    let size = [pixels(view.width), pixels(view.height)];
    let area = edit.frame.area(picture.full, middle, size);
    let mut edit = edit.clone();
    // It belongs to the finished crop, which isn't there yet.
    edit.adjust.set(Slider::VIGNETTE, 0.0);
    if let Some(look) = &mut edit.look {
        std::sync::Arc::make_mut(&mut look.adjust).set(Slider::VIGNETTE, 0.0);
    }
    let place = onto(view, target);
    developer.draw_area(pass, &mut picture.after, &edit, area, place);
}

pub fn onto(at: Area, target: (u32, u32)) -> Place {
    Place::new([at.x, at.y, at.width, at.height].map(|v| v as f32), target)
}

/// Limits drawing to an area. Returns whether anything is left of it.
pub fn scissor(pass: &mut wgpu::RenderPass, area: Area, (width, height): (u32, u32)) -> bool {
    let all = Area {
        x: 0.0,
        y: 0.0,
        width: width as f64,
        height: height as f64,
    };
    let area = area.within(all);
    let (left, top) = (area.x.round() as u32, area.y.round() as u32);
    let right = (area.x + area.width).round() as u32;
    let bottom = (area.y + area.height).round() as u32;
    if right <= left || bottom <= top {
        return false;
    }
    pass.set_scissor_rect(left, top, right - left, bottom - top);
    true
}
