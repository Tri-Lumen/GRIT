//! Histogram, levels and tone curves.

// pixel loops read more plainly as chunks of 4
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

use grit_types::Image;

/// Pixel counts per 8-bit value. Fully transparent pixels are ignored.
#[derive(Clone, Debug, PartialEq)]
pub struct Histogram {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub luma: [u32; 256],
    pub total: u32,
}

impl Histogram {
    pub fn of(img: &Image) -> Self {
        let mut h = Self { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256], total: 0 };
        for p in img.data.chunks_exact(4).filter(|p| p[3] != 0) {
            let luma = (299 * u32::from(p[0]) + 587 * u32::from(p[1]) + 114 * u32::from(p[2]) + 500) / 1000;
            h.r[p[0] as usize] += 1;
            h.g[p[1] as usize] += 1;
            h.b[p[2] as usize] += 1;
            h.luma[luma as usize] += 1;
            h.total += 1;
        }
        h
    }

    /// Tallest bin ignoring pure black and white, so clipping does not flatten the graph.
    pub fn peak(&self) -> u32 {
        [&self.r, &self.g, &self.b]
            .iter()
            .flat_map(|c| c[1..255].iter().copied())
            .max()
            .unwrap_or(0)
            .max(1)
    }

    /// Fraction of pixels (by luminance) crushed to black and blown to white.
    pub fn clipping(&self) -> (f32, f32) {
        let t = self.total.max(1) as f32;
        (self.luma[0] as f32 / t, self.luma[255] as f32 / t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Levels {
    /// Input black and white points, 0..=255.
    pub black: f32,
    pub white: f32,
    /// Midtone gamma; above 1 brightens.
    pub gamma: f32,
    pub out_black: f32,
    pub out_white: f32,
}

impl Default for Levels {
    fn default() -> Self {
        Self { black: 0.0, white: 255.0, gamma: 1.0, out_black: 0.0, out_white: 255.0 }
    }
}

impl Levels {
    fn map(&self, v: f32) -> f32 {
        let span = (self.white - self.black).max(1.0);
        let n = ((v - self.black) / span).clamp(0.0, 1.0);
        let n = n.powf(1.0 / self.gamma.clamp(0.05, 20.0));
        self.out_black + n * (self.out_white - self.out_black)
    }
}

/// A tone curve through control points in 0..=1, kept sorted by x.
/// Interpolation is monotone cubic, so it never overshoots between points.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(from = "Vec<[f32; 2]>", into = "Vec<[f32; 2]>")]
pub struct Curve {
    points: Vec<[f32; 2]>,
}

impl Default for Curve {
    fn default() -> Self {
        Self { points: vec![[0.0, 0.0], [1.0, 1.0]] }
    }
}

/// Rebuilt point by point, so a damaged file cannot make an invalid curve.
impl From<Vec<[f32; 2]>> for Curve {
    fn from(points: Vec<[f32; 2]>) -> Self {
        if points.len() < 2 {
            return Self::default();
        }
        let mut curve = Self { points: Vec::new() };
        for [x, y] in points.into_iter().take(64) {
            curve.insert(x, y);
        }
        if curve.points.len() < 2 {
            return Self::default();
        }
        curve
    }
}

impl From<Curve> for Vec<[f32; 2]> {
    fn from(c: Curve) -> Self {
        c.points
    }
}

/// Points closer than this in x are merged.
const MIN_GAP: f32 = 1.0 / 255.0;

impl Curve {
    pub fn points(&self) -> &[[f32; 2]] {
        &self.points
    }

    pub fn is_identity(&self) -> bool {
        self.points.iter().all(|p| p[0] == p[1]) && self.points[0][0] == 0.0 && self.points[self.points.len() - 1][0] == 1.0
    }

    /// Adds a point, or replaces one at (nearly) the same x. Returns its index.
    pub fn insert(&mut self, x: f32, y: f32) -> usize {
        let (x, y) = (unit(x), unit(y));
        if let Some(i) = self.points.iter().position(|p| (p[0] - x).abs() < MIN_GAP) {
            self.points[i][1] = y;
            return i;
        }
        let i = self.points.partition_point(|p| p[0] < x);
        self.points.insert(i, [x, y]);
        i
    }

    /// Moves a point without letting it pass its neighbours.
    pub fn move_point(&mut self, i: usize, x: f32, y: f32) {
        if i >= self.points.len() {
            return;
        }
        let lo = if i == 0 { 0.0 } else { self.points[i - 1][0] + MIN_GAP };
        let hi = self.points.get(i + 1).map_or(1.0, |p| p[0] - MIN_GAP);
        self.points[i] = [unit(x).clamp(lo, hi.max(lo)), unit(y)];
    }

    /// The last two points cannot be removed.
    pub fn remove(&mut self, i: usize) {
        if self.points.len() > 2 && i < self.points.len() {
            self.points.remove(i);
        }
    }

    pub fn eval(&self, x: f32) -> f32 {
        let p = &self.points;
        let n = p.len();
        if x <= p[0][0] {
            return p[0][1];
        }
        if x >= p[n - 1][0] {
            return p[n - 1][1];
        }
        let i = p.partition_point(|q| q[0] <= x) - 1;
        let slope = |k: usize| (p[k + 1][1] - p[k][1]) / (p[k + 1][0] - p[k][0]);
        // Fritsch-Carlson tangents
        let tangent = |k: usize| {
            if k == 0 {
                slope(0)
            } else if k == n - 1 {
                slope(n - 2)
            } else {
                let (a, b) = (slope(k - 1), slope(k));
                if a * b <= 0.0 {
                    0.0
                } else {
                    2.0 * a * b / (a + b)
                }
            }
        };
        let h = p[i + 1][0] - p[i][0];
        let t = (x - p[i][0]) / h;
        let (t2, t3) = (t * t, t * t * t);
        let y = (2.0 * t3 - 3.0 * t2 + 1.0) * p[i][1]
            + (t3 - 2.0 * t2 + t) * h * tangent(i)
            + (-2.0 * t3 + 3.0 * t2) * p[i + 1][1]
            + (t3 - t2) * h * tangent(i + 1);
        unit(y)
    }
}

fn unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Levels first, then the per-channel curves, then the master curve.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Tone {
    pub levels: Levels,
    pub master: Curve,
    pub r: Curve,
    pub g: Curve,
    pub b: Curve,
}

impl Tone {
    pub fn is_identity(&self) -> bool {
        self.levels == Levels::default() && [&self.master, &self.r, &self.g, &self.b].iter().all(|c| c.is_identity())
    }

    fn table(&self, channel: &Curve) -> [u8; 256] {
        std::array::from_fn(|i| {
            let v = self.levels.map(i as f32) / 255.0;
            (self.master.eval(channel.eval(v)) * 255.0).round() as u8
        })
    }

    /// Alpha is untouched.
    pub fn apply(&self, img: &mut Image) {
        if self.is_identity() {
            return;
        }
        let t = [self.table(&self.r), self.table(&self.g), self.table(&self.b)];
        for p in img.data.chunks_exact_mut(4) {
            for c in 0..3 {
                p[c] = t[c][p[c] as usize];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp() -> Image {
        let mut img = Image::new(256, 1);
        for x in 0..256 {
            img.put(x, 0, [x as u8, x as u8, x as u8, 255]);
        }
        img
    }

    #[test]
    fn histogram_counts_and_ignores_transparent() {
        let mut img = ramp();
        img.put(0, 0, [0, 0, 0, 0]);
        let h = Histogram::of(&img);
        assert_eq!(h.total, 255);
        assert_eq!((h.r[0], h.r[128], h.luma[255]), (0, 1, 1));
    }

    #[test]
    fn identity_changes_nothing() {
        let mut img = ramp();
        let mut tone = Tone::default();
        tone.master.insert(0.5, 0.5);
        tone.apply(&mut img);
        assert_eq!(img, ramp());
        // and the curve itself is exact through the midpoint
        for i in 0..256 {
            assert!((tone.master.eval(i as f32 / 255.0) - i as f32 / 255.0).abs() < 1e-5);
        }
    }

    #[test]
    fn levels_clip_and_gamma_brightens() {
        let mut img = ramp();
        let tone = Tone { levels: Levels { black: 50.0, white: 200.0, gamma: 2.0, ..Levels::default() }, ..Tone::default() };
        tone.apply(&mut img);
        assert_eq!((img.get(50, 0)[0], img.get(200, 0)[0]), (0, 255));
        assert!(img.get(125, 0)[0] > 127);
    }

    #[test]
    fn curve_stays_monotone_and_points_cannot_cross() {
        let mut c = Curve::default();
        c.insert(0.3, 0.1);
        c.insert(0.35, 0.9);
        let mut last = 0.0;
        for i in 0..=1000 {
            let y = c.eval(i as f32 / 1000.0);
            assert!(y >= last - 1e-6, "dips at {i}");
            last = y;
        }
        c.move_point(1, 0.99, 0.2);
        assert!(c.points().windows(2).all(|w| w[0][0] < w[1][0]));
        c.remove(1);
        c.remove(1);
        c.remove(0);
        assert_eq!(c.points().len(), 2);
    }
}
