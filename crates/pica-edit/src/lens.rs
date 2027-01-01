//! Which part of a large photo is on screen: all of it, or a closer look.

/// How far in it goes, in screen pixels per photo pixel.
const CLOSEST: f64 = 8.0;
/// Seconds for a zoom by itself to get most of the way.
const PACE: f64 = 0.045;

/// Zoom and position. All lengths are screen pixels, except inside the photo.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lens {
    view: (f64, f64),
    margin: f64,
    photo: (f64, f64),
    now: State,
    going_to: Option<State>,
    /// Which photo it is, and its size without any edit.
    of: Option<(u32, (u32, u32))>,
}

/// Screen pixels per photo pixel, and the photo's pixel in the middle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct State {
    scale: f64,
    x: f64,
    y: f64,
    /// All of the photo, however large the view is.
    fit: bool,
}

impl Lens {
    pub fn new(view: (f64, f64), margin: f64, photo: (u32, u32)) -> Self {
        let mut lens = Self {
            view,
            margin,
            photo: (photo.0 as f64, photo.1 as f64),
            now: State {
                scale: 1.0,
                x: 0.0,
                y: 0.0,
                fit: true,
            },
            going_to: None,
            of: None,
        };
        lens.now = lens.whole();
        lens
    }

    fn whole(&self) -> State {
        let room = |length: f64| (length - 2.0 * self.margin).max(1.0);
        let scale = room(self.view.0) / self.photo.0;
        State {
            // Small photos aren't blown up beyond recognition.
            scale: scale
                .min(room(self.view.1) / self.photo.1)
                .min(CLOSEST / 2.0),
            x: self.photo.0 / 2.0,
            y: self.photo.1 / 2.0,
            fit: true,
        }
    }

    /// Says which photo it is and how large that is without edits. If there are more or
    /// fewer pixels of the same one now, the same part of it stays in view, as large as it
    /// was.
    pub fn follow(&mut self, photo: u32, size: (u32, u32)) {
        let before = self.of.replace((photo, size));
        let Some((_, old)) = before.filter(|before| before.0 == photo) else {
            return;
        };
        let by = |new: u32, old: u32| new as f64 / old.max(1) as f64;
        let (by, down) = (by(size.0, old.0), by(size.1, old.1));
        if by <= 0.0 || (down / by - 1.0).abs() > 0.02 {
            return;
        }
        let change = |state: State| State {
            scale: state.scale / by,
            x: state.x * by,
            y: state.y * by,
            fit: state.fit,
        };
        self.photo = (self.photo.0 * by, self.photo.1 * by);
        self.now = change(self.now);
        self.going_to = self.going_to.map(change);
    }

    /// Changes the view's size, or the photo's after a crop.
    pub fn resize(&mut self, view: (f64, f64), margin: f64, photo: (u32, u32)) {
        let photo = (photo.0 as f64, photo.1 as f64);
        if (view, margin, photo) == (self.view, self.margin, self.photo) {
            return;
        }
        (self.view, self.margin, self.photo) = (view, margin, photo);
        self.going_to = None;
        self.now = self.limited(self.now);
    }

    pub fn is_whole(&self) -> bool {
        self.going_to.unwrap_or(self.now).fit
    }

    /// Screen pixels per photo pixel.
    pub fn scale(&self) -> f64 {
        self.now.scale
    }

    /// The scale it has when it has got there.
    pub fn goal(&self) -> f64 {
        self.going_to.unwrap_or(self.now).scale
    }

    /// The part of the photo that's in view: left, top, width and height, where 1
    /// is all of the photo.
    pub fn seen(&self) -> [f64; 4] {
        let part = |middle: f64, photo: f64, view: f64| {
            let size = (view / self.now.scale / photo).min(1.0);
            let start = middle / photo - size / 2.0;
            (start.clamp(0.0, 1.0 - size), size)
        };
        let (x, width) = part(self.now.x, self.photo.0, self.view.0);
        let (y, height) = part(self.now.y, self.photo.1, self.view.1);
        [x, y, width, height]
    }

    /// Moves a place in the photo to the middle, as far as that goes.
    pub fn center_on(&mut self, x: f64, y: f64) {
        if !self.now.fit {
            self.going_to = None;
            self.now = self.limited(State {
                x: x * self.photo.0,
                y: y * self.photo.1,
                ..self.now
            });
        }
    }

    /// Keeps the photo from leaving the view, and whole ones centered.
    fn limited(&self, state: State) -> State {
        let whole = self.whole();
        if state.fit || state.scale <= whole.scale * 1.001 {
            return whole;
        }
        let limit = |middle: f64, photo: f64, view: f64| {
            let half = view / 2.0 / state.scale;
            if half * 2.0 >= photo {
                photo / 2.0
            } else {
                middle.clamp(half, photo - half)
            }
        };
        State {
            x: limit(state.x, self.photo.0, self.view.0),
            y: limit(state.y, self.photo.1, self.view.1),
            ..state
        }
    }

    /// The same view from closer or further, keeping what's at a point there.
    fn zoomed(&self, from: State, scale: f64, (x, y): (f64, f64)) -> State {
        let scale = scale.clamp(self.whole().scale, CLOSEST.max(self.whole().scale));
        let (x, y) = (x - self.view.0 / 2.0, y - self.view.1 / 2.0);
        self.limited(State {
            scale,
            x: from.x + x / from.scale - x / scale,
            y: from.y + y / from.scale - y / scale,
            fit: false,
        })
    }

    pub fn zoom_by(&mut self, factor: f64, at: (f64, f64)) {
        self.going_to = None;
        self.now = self.zoomed(self.now, self.now.scale * factor, at);
    }

    /// Goes to a scale by itself.
    pub fn zoom_to(&mut self, scale: f64, at: (f64, f64)) {
        self.going_to = Some(self.zoomed(self.now, scale, at));
    }

    /// Goes from the whole photo to its actual pixels, or back.
    pub fn toggle(&mut self, at: (f64, f64)) {
        if self.is_whole() {
            // On a small photo, that would hardly be a difference.
            let scale = if self.now.scale > 0.75 {
                2.0 * self.now.scale
            } else {
                1.0
            };
            self.zoom_to(scale, at);
        } else {
            self.show_whole();
        }
    }

    pub fn show_whole(&mut self) {
        self.going_to = Some(self.whole());
    }

    pub fn move_by(&mut self, x: f64, y: f64) {
        if !self.now.fit {
            self.going_to = None;
            self.now = self.limited(State {
                x: self.now.x - x / self.now.scale,
                y: self.now.y - y / self.now.scale,
                ..self.now
            });
        }
    }

    /// Moves on. Returns whether there's more to come.
    pub fn tick(&mut self, seconds: f64) -> bool {
        let Some(to) = self.going_to else {
            return false;
        };
        let part = 1.0 - (-seconds / PACE).exp();
        let scale = self.now.scale * (to.scale / self.now.scale).powf(part);
        // Moving in step with the scale makes one point stay in place.
        let moved = if (to.scale / self.now.scale - 1.0).abs() < 1e-3 {
            1.0
        } else {
            (1.0 / self.now.scale - 1.0 / scale) / (1.0 / self.now.scale - 1.0 / to.scale)
        };
        self.now = State {
            scale,
            x: self.now.x + (to.x - self.now.x) * moved,
            y: self.now.y + (to.y - self.now.y) * moved,
            fit: false,
        };
        if (to.scale / scale - 1.0).abs() < 2e-3 {
            self.now = to;
            self.going_to = None;
        }
        self.going_to.is_some()
    }

    /// Left, top, width and height of the photo.
    pub fn place(&self) -> [f64; 4] {
        let (width, height) = (self.photo.0 * self.now.scale, self.photo.1 * self.now.scale);
        let x = self.view.0 / 2.0 - self.now.x * self.now.scale;
        let y = self.view.1 / 2.0 - self.now.y * self.now.scale;
        if self.going_to.is_some() {
            return [x, y, width, height];
        }
        // Whole pixels, so that nothing gets blurry.
        [
            x.round(),
            y.round(),
            width.round().max(1.0),
            height.round().max(1.0),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (f64, f64) = (2000.0, 1200.0);

    fn lens() -> Lens {
        Lens::new(VIEW, 20.0, (4000, 3000))
    }

    /// The photo's pixel at a point on screen.
    fn pixel(lens: &Lens, x: f64, y: f64) -> (f64, f64) {
        let [left, top, width, height] = lens.place();
        ((x - left) / width * 4000.0, (y - top) / height * 3000.0)
    }

    #[test]
    fn starts_with_all_of_the_photo() {
        let mut lens = lens();
        let [x, y, width, height] = lens.place();
        assert_eq!((y, height), (20.0, 1160.0));
        assert!((x + width / 2.0 - 1000.0).abs() <= 1.0 && lens.is_whole());
        // Stays whole when the window or the crop changes.
        lens.resize((1000.0, 1000.0), 0.0, (3000, 3000));
        assert_eq!(lens.place(), [0.0, 0.0, 1000.0, 1000.0]);
        lens.move_by(50.0, 50.0);
        assert_eq!(lens.place(), [0.0, 0.0, 1000.0, 1000.0]);
    }

    #[test]
    fn a_photo_with_more_pixels_stays_where_it_is() {
        let mut lens = lens();
        let place = |lens: &Lens| lens.place().map(f64::round);
        lens.follow(7, (4000, 3000));
        let whole = place(&lens);
        // All of it is still there, and twice as many pixels are half as large.
        let scale = lens.scale();
        lens.follow(7, (8000, 6000));
        lens.resize(VIEW, 20.0, (8000, 6000));
        assert!(lens.is_whole() && place(&lens) == whole);
        assert!((lens.scale() - scale / 2.0).abs() < 1e-9);

        // A part of it, and back to fewer.
        lens.zoom_by(5.0, (300.0, 200.0));
        let (part, scale) = (place(&lens), lens.scale());
        lens.follow(7, (4000, 3000));
        lens.resize(VIEW, 20.0, (4000, 3000));
        assert!(!lens.is_whole() && place(&lens) == part);
        assert!((lens.scale() - scale * 2.0).abs() < 1e-9);

        // Another photo, or another shape, isn't the same one with more pixels.
        for (photo, size) in [(8, (8000, 6000)), (8, (6000, 8000))] {
            lens.follow(photo, size);
            assert_eq!((place(&lens), lens.scale()), (part, scale * 2.0));
        }
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut lens = lens();
        // While there's empty space beside it, the photo is centered instead.
        lens.zoom_by(1.5, (1200.0, 500.0));
        let before = pixel(&lens, 1200.0, 500.0);
        for _ in 0..5 {
            lens.zoom_by(1.2, (1200.0, 500.0));
            let after = pixel(&lens, 1200.0, 500.0);
            assert!((after.0 - before.0).abs() < 3.0 && (after.1 - before.1).abs() < 3.0);
        }
        assert!(!lens.is_whole() && lens.scale() > 1.0);
        lens.move_by(30.0, -10.0);
        let after = pixel(&lens, 1230.0, 490.0);
        assert!((after.0 - before.0).abs() < 3.0 && (after.1 - before.1).abs() < 3.0);
        // As far as it goes, both ways.
        lens.zoom_by(1000.0, (0.0, 0.0));
        assert_eq!(lens.scale(), CLOSEST);
        lens.zoom_by(1e-6, (0.0, 0.0));
        assert!(lens.is_whole());
    }

    #[test]
    fn the_photo_never_leaves_the_view() {
        let mut lens = lens();
        lens.zoom_by(4.0, (1000.0, 600.0));
        lens.move_by(1e6, 1e6);
        assert_eq!((lens.place()[0], lens.place()[1]), (0.0, 0.0));
        lens.move_by(-1e6, -1e6);
        let [x, y, width, height] = lens.place();
        assert!((x + width - VIEW.0).abs() < 2.0 && (y + height - VIEW.1).abs() < 2.0);
    }

    #[test]
    fn a_place_can_be_brought_to_the_middle() {
        let mut lens = lens();
        assert_eq!(lens.seen(), [0.0, 0.0, 1.0, 1.0]);
        lens.center_on(0.2, 0.2);
        assert!(lens.is_whole());
        lens.zoom_to(1.0, (1000.0, 600.0));
        assert_eq!(lens.goal(), 1.0);
        while lens.tick(1.0 / 120.0) {}
        // Half of 4000 pixels, and 1200 of 3000.
        assert_eq!(lens.seen(), [0.25, 0.3, 0.5, 0.4]);
        lens.center_on(0.6, 0.4);
        let [x, y, width, height] = lens.seen();
        assert!((x - 0.35).abs() < 1e-9 && (y - 0.2).abs() < 1e-9);
        assert_eq!((width, height), (0.5, 0.4));
        let middle = pixel(&lens, 1000.0, 600.0);
        assert!((middle.0 - 2400.0).abs() < 2.0 && (middle.1 - 1200.0).abs() < 2.0);
        // Not past the edge.
        lens.center_on(1.5, -1.0);
        assert_eq!(lens.seen(), [0.5, 0.0, 0.5, 0.4]);
    }

    #[test]
    fn toggling_glides_to_actual_pixels_and_back() {
        let mut lens = lens();
        let before = pixel(&lens, 700.0, 800.0);
        lens.toggle((700.0, 800.0));
        assert!(!lens.is_whole());
        let mut frames = 0;
        while lens.tick(1.0 / 120.0) {
            let now = pixel(&lens, 700.0, 800.0);
            assert!((now.0 - before.0).abs() < 2.0 && (now.1 - before.1).abs() < 2.0);
            frames += 1;
        }
        assert!((10..60).contains(&frames), "{frames}");
        assert_eq!(lens.scale(), 1.0);
        assert_eq!(lens.place()[2..], [4000.0, 3000.0]);
        lens.toggle((0.0, 0.0));
        while lens.tick(1.0 / 120.0) {}
        assert!(lens.is_whole() && lens.place()[3] == 1160.0);
    }
}
