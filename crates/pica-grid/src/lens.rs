//! A fisheye over a part of the timeline. What's below the mouse is larger, and
//! pushes the rest away instead of covering it.

/// How far that reaches, as a part of the size of a photo. At twice as much,
/// nothing is larger than it was.
const REACH: f64 = 2.0;

#[derive(Clone, Copy, Debug)]
pub struct Lens {
    pub x: f64,
    pub y: f64,
    /// How much larger something is in the middle.
    pub power: f64,
    pub reach: f64,
}

/// Where something is seen through a lens, and how much larger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seen {
    pub x: f64,
    pub y: f64,
    pub size: f64,
}

impl Lens {
    /// Over photos of a size.
    pub fn over((x, y): (f64, f64), cell: f64, power: f64) -> Self {
        let reach = cell * REACH;
        Self { x, y, power, reach }
    }

    /// Photos next to each other also are when seen through it: they get as much
    /// larger as the space between them.
    pub fn see(&self, x: f64, y: f64) -> Seen {
        let (dx, dy) = (x - self.x, y - self.y);
        let far = dx.hypot(dy) / self.reach;
        let more = self.power - 1.0;
        // This fades slowly, so that what has to make room can do so over a long
        // way. If it did in a shorter one, it would be a lot smaller there.
        let pushed = 1.0 + more / (1.0 + far).powi(2);
        Seen {
            x: self.x + dx * pushed,
            y: self.y + dy * pushed,
            size: 1.0 + more * (1.0 - far) / (1.0 + far).powi(3),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_changes_places_or_covers_what_is_next_to_it() {
        for power in [1.0, 1.8, 3.4] {
            let lens = Lens::over((500.0, 500.0), 100.0, power);
            assert_eq!(lens.see(500.0, 500.0).size, power);
            let mut before = lens.see(500.0, 500.0);
            for i in 1..4000 {
                let now = lens.see(500.0 + i as f64, 500.0);
                let step = now.x - before.x;
                assert!(step > 0.85, "{step} at {i}");
                assert!((step - (now.size + before.size) / 2.0).abs() < 0.01);
                before = now;
            }
            let far = lens.see(5000.0, 5000.0);
            assert!((far.x - 5000.0).abs() < 16.0 && (far.size - 1.0).abs() < 0.01);
        }
    }
}
