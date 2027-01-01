//! A smooth curve through points, from input to output level.

use serde_json::{Value, json};

/// Points closer together than this would make the curve vertical.
const APART: f32 = 0.01;

/// Goes through all of its points without ever overshooting between them.
/// Without points it's a straight line that changes nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curve(Vec<(f32, f32)>);

impl Curve {
    /// Makes a curve from at least two points. Anything less is straight.
    pub fn new(points: &[(f32, f32)]) -> Self {
        let valid = |p: &&(f32, f32)| p.0.is_finite() && p.1.is_finite();
        let clamp = |p: &(f32, f32)| (p.0.clamp(0.0, 1.0), p.1.clamp(0.0, 1.0));
        let mut points: Vec<_> = points.iter().filter(valid).map(clamp).collect();
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        points.dedup_by(|b, a| b.0 - a.0 < APART * 0.5);
        if points.len() < 2 || points == [(0.0, 0.0), (1.0, 1.0)] {
            points.clear();
        }
        Self(points)
    }

    pub fn is_straight(&self) -> bool {
        self.0.is_empty()
    }

    pub fn points(&self) -> &[(f32, f32)] {
        if self.0.is_empty() {
            &[(0.0, 0.0), (1.0, 1.0)]
        } else {
            &self.0
        }
    }

    /// Adds a point, or takes hold of one that's already there. Returns which.
    pub fn add(&mut self, x: f32, y: f32) -> usize {
        let mut points = self.points().to_vec();
        if let Some(near) = points.iter().position(|p| (p.0 - x).abs() < APART) {
            return near;
        }
        let at = points.partition_point(|p| p.0 < x);
        points.insert(at, (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
        self.0 = points;
        at
    }

    /// Moves a point. It can't pass the ones beside it.
    pub fn move_point(&mut self, at: usize, x: f32, y: f32) {
        let mut points = self.points().to_vec();
        let low = at.checked_sub(1).map_or(0.0, |i| points[i].0 + APART);
        let high = points.get(at + 1).map_or(1.0, |p| p.0 - APART);
        points[at] = (x.max(low).min(high), y.clamp(0.0, 1.0));
        *self = Self::new(&points);
    }

    /// Removes a point, unless it's an end.
    pub fn remove(&mut self, at: usize) {
        if at > 0 && at + 1 < self.0.len() {
            self.0.remove(at);
            *self = Self::new(&std::mem::take(&mut self.0));
        }
    }

    /// The curve at many evenly spaced inputs from 0 to 1.
    pub fn sample(&self, count: usize) -> Vec<f32> {
        let inputs = (0..count).map(|i| i as f32 / (count - 1) as f32);
        if self.is_straight() {
            return inputs.collect();
        }
        let slopes = self.slopes();
        let points = self.points();
        let mut at = 0;
        inputs
            .map(|x| {
                while at + 2 < points.len() && x > points[at + 1].0 {
                    at += 1;
                }
                between(points[at], points[at + 1], (slopes[at], slopes[at + 1]), x)
            })
            .collect()
    }

    pub fn at(&self, x: f32) -> f32 {
        if self.is_straight() {
            return x;
        }
        let points = self.points();
        let at = points[1..points.len() - 1].partition_point(|p| p.0 < x);
        let slopes = self.slopes();
        between(points[at], points[at + 1], (slopes[at], slopes[at + 1]), x)
    }

    /// Slopes at the points, chosen by Fritsch and Carlson's method, so that the
    /// curve only rises where the points do.
    fn slopes(&self) -> Vec<f32> {
        let points = self.points();
        let rise: Vec<f32> = points
            .windows(2)
            .map(|p| (p[1].1 - p[0].1) / (p[1].0 - p[0].0))
            .collect();
        let last = rise.len();
        let mut slopes: Vec<f32> = (0..points.len())
            .map(|i| match i {
                0 => rise[0],
                i if i == last => rise[last - 1],
                i if rise[i - 1] * rise[i] <= 0.0 => 0.0,
                i => (rise[i - 1] + rise[i]) / 2.0,
            })
            .collect();
        for (i, &rise) in rise.iter().enumerate() {
            if rise == 0.0 {
                (slopes[i], slopes[i + 1]) = (0.0, 0.0);
                continue;
            }
            let (a, b) = (slopes[i] / rise, slopes[i + 1] / rise);
            let length = a.hypot(b);
            if length > 3.0 {
                slopes[i] *= 3.0 / length;
                slopes[i + 1] *= 3.0 / length;
            }
        }
        slopes
    }

    pub fn to_json(&self) -> Value {
        let round = |v: f32| (v as f64 * 1e4).round() / 1e4;
        self.0
            .iter()
            .map(|p| json!([round(p.0), round(p.1)]))
            .collect()
    }

    pub fn from_json(json: &Value) -> Option<Self> {
        let points: Option<Vec<_>> = json
            .as_array()?
            .iter()
            .map(|p| Some((p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32)))
            .collect();
        Some(Self::new(&points?))
    }
}

/// Between two points. Flat outside of them.
fn between(a: (f32, f32), b: (f32, f32), slopes: (f32, f32), x: f32) -> f32 {
    let width = b.0 - a.0;
    let t = ((x - a.0) / width).clamp(0.0, 1.0);
    let (t2, t3) = (t * t, t * t * t);
    let y = (2.0 * t3 - 3.0 * t2 + 1.0) * a.1
        + (t3 - 2.0 * t2 + t) * width * slopes.0
        + (3.0 * t2 - 2.0 * t3) * b.1
        + (t3 - t2) * width * slopes.1;
    y.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_through_its_points_without_overshooting() {
        let steep = Curve::new(&[(0.0, 0.0), (0.2, 0.05), (0.3, 0.9), (0.6, 0.9), (1.0, 1.0)]);
        for &(x, y) in steep.points() {
            assert!((steep.at(x) - y).abs() < 1e-5);
        }
        let samples = steep.sample(1001);
        assert!(samples.windows(2).all(|p| p[1] >= p[0] - 1e-6));
        for i in (0..=1000).step_by(37) {
            assert!((samples[i] - steep.at(i as f32 / 1000.0)).abs() < 1e-5);
        }
        assert!(samples[300..=600].iter().all(|y| (y - 0.9).abs() < 1e-5));

        // Going down and up again turns exactly at the points.
        let wave = Curve::new(&[(0.0, 0.5), (0.3, 0.9), (0.6, 0.2), (1.0, 0.6)]);
        let samples = wave.sample(1001);
        let highest = samples.iter().copied().fold(0.0, f32::max);
        let lowest = samples.iter().copied().fold(1.0, f32::min);
        assert!((highest - 0.9).abs() < 1e-5 && (lowest - 0.2).abs() < 1e-5);
    }

    #[test]
    fn straight_lines_change_nothing() {
        for curve in [
            Curve::default(),
            Curve::new(&[(1.0, 1.0), (0.0, 0.0)]),
            Curve::new(&[(0.5, 0.5)]),
            Curve::new(&[(f32::NAN, 0.0), (0.5, 0.5)]),
        ] {
            assert!(curve.is_straight());
            assert_eq!(curve.sample(3), [0.0, 0.5, 1.0]);
        }
        // Flat before the first point and after the last.
        let ends = Curve::new(&[(0.2, 0.0), (0.8, 1.0)]);
        assert_eq!((ends.at(0.1), ends.at(0.9)), (0.0, 1.0));
        assert!((ends.at(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn points_can_be_added_moved_and_removed() {
        let mut curve = Curve::default();
        assert_eq!(curve.add(0.5, 0.7), 1);
        assert_eq!(curve.add(0.505, 0.2), 1);
        assert_eq!(curve.add(0.25, 0.3), 1);
        assert_eq!(curve.points().len(), 4);
        // Stopped by its neighbor.
        curve.move_point(1, 0.9, 1.5);
        assert!((curve.points()[1].0 - 0.49).abs() < 1e-6 && curve.points()[1].1 == 1.0);
        curve.move_point(0, 0.1, 0.0);
        assert_eq!(curve.points()[0], (0.1, 0.0));
        curve.remove(0);
        assert_eq!(curve.points().len(), 4);
        curve.remove(1);
        curve.remove(1);
        assert_eq!(curve.points(), [(0.1, 0.0), (1.0, 1.0)]);
        curve.move_point(0, 0.0, 0.0);
        assert!(curve.is_straight());
    }
}
