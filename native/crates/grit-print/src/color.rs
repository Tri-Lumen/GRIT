//! Linear-light conversion and subtractive unmixing.

use crate::{Error, Image, Ink};
use rayon::prelude::*;

/// LUT nodes per sRGB axis.
const N: usize = 33;
const SWEEPS: usize = 60;

pub(crate) fn to_linear(c: f32) -> f32 {
    let c = c / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub(crate) fn to_srgb(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let v = if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Paper and ink transmittances in linear light.
pub(crate) struct Model {
    pub paper: [f32; 3],
    /// `1 - transmittance`: how much of each channel a solid ink removes.
    pub absorb: Vec<[f32; 3]>,
}

impl Model {
    pub fn new(paper: [u8; 3], inks: &[Ink]) -> Self {
        let paper = paper.map(|c| to_linear(c.into()));
        let absorb = inks
            .iter()
            .map(|i| {
                std::array::from_fn(|c| {
                    let t = to_linear(i.color[c].into()) / paper[c].max(1e-4);
                    1.0 - t.clamp(0.0, 1.0)
                })
            })
            .collect();
        Model { paper, absorb }
    }

    /// Reflectance of paper under the given coverages.
    #[inline]
    pub fn mix(&self, cov: impl Iterator<Item = f32>) -> [f32; 3] {
        let mut r = self.paper;
        for (a, d) in cov.zip(&self.absorb) {
            for c in 0..3 {
                r[c] *= 1.0 - a * d[c];
            }
        }
        r
    }

    /// Coverages whose mix is closest to `target` (linear RGB).
    ///
    /// Bounded least squares, weighted to approximate error in a cube-root
    /// (lightness-like) space, solved by coordinate descent from several starts
    /// because the product model is not convex. `ridge` favours less ink.
    fn solve(&self, target: [f32; 3], ridge: f32) -> [f32; 6] {
        let n = self.absorb.len().min(6);
        let w2: [f32; 3] = target.map(|t| (t + 0.02).powf(-4.0 / 3.0));
        let cost = |a: &[f32; 6]| {
            let r = self.mix(a[..n].iter().copied());
            let fit: f32 = (0..3).map(|c| w2[c] * (r[c] - target[c]).powi(2)).sum();
            fit + ridge * a[..n].iter().map(|v| v * v).sum::<f32>()
        };
        let mut best = ([0.0f32; 6], f32::INFINITY);
        for start in 0..n + 2 {
            let mut a = [0.0f32; 6];
            if start == n + 1 {
                a[..n].fill(0.5);
            } else if start > 0 {
                a[start - 1] = 1.0;
            }
            for _ in 0..SWEEPS {
                let mut moved = 0.0f32;
                for i in 0..n {
                    let others = self.mix((0..n).map(|j| if j == i { 0.0 } else { a[j] }));
                    let (mut num, mut den) = (0.0, ridge);
                    for c in 0..3 {
                        let k = others[c] * self.absorb[i][c];
                        num += w2[c] * k * (others[c] - target[c]);
                        den += w2[c] * k * k;
                    }
                    let v = if den > 1e-12 { (num / den).clamp(0.0, 1.0) } else { 0.0 };
                    moved = moved.max((v - a[i]).abs());
                    a[i] = v;
                }
                if moved < 1e-4 {
                    break;
                }
            }
            let c = cost(&a);
            if c < best.1 {
                best = (a, c);
            }
        }
        best.0
    }
}

pub(crate) fn check_image(img: &Image) -> Result<(), Error> {
    if img.width == 0 || img.height == 0 {
        return Err(Error::BadImage("zero size"));
    }
    let px = u64::from(img.width) * u64::from(img.height);
    if px > 1 << 28 {
        return Err(Error::BadImage("too large"));
    }
    if img.data.len() as u64 != px * 4 {
        return Err(Error::BadImage("data length does not match size"));
    }
    Ok(())
}

/// One coverage plane (0 = bare paper, 255 = solid) per ink. Alpha is
/// flattened onto the paper colour.
pub(crate) fn unmix(img: &Image, paper: [u8; 3], inks: &[Ink], economy: f32) -> Vec<Vec<u8>> {
    let model = Model::new(paper, inks);
    let economy = if economy.is_finite() { economy.clamp(0.0, 1.0) } else { 0.0 };
    let ridge = 2e-4 + economy * 0.2;
    let level = |i: usize| to_linear(i as f32 * 255.0 / (N - 1) as f32);
    let lut: Vec<[f32; 6]> = (0..N * N * N)
        .into_par_iter()
        .map(|k| model.solve([level(k / (N * N)), level(k / N % N), level(k % N)], ridge))
        .collect();

    let px: Vec<[f32; 6]> = img
        .data
        .par_chunks(4)
        .map(|p| {
            let al = f32::from(p[3]) / 255.0;
            let pos: [(usize, f32); 3] = std::array::from_fn(|c| {
                let v = f32::from(p[c]) * al + f32::from(paper[c]) * (1.0 - al);
                let f = v / 255.0 * (N - 1) as f32;
                let i = (f as usize).min(N - 2);
                (i, f - i as f32)
            });
            let mut out = [0.0f32; 6];
            for corner in 0..8usize {
                let (mut w, mut k) = (1.0, 0);
                for (c, &(i, f)) in pos.iter().enumerate() {
                    let hi = corner >> c & 1;
                    w *= if hi == 1 { f } else { 1.0 - f };
                    k = k * N + i + hi;
                }
                for (o, v) in out.iter_mut().zip(&lut[k]) {
                    *o += w * v;
                }
            }
            out
        })
        .collect();

    (0..inks.len())
        .map(|i| px.iter().map(|a| (a[i] * 255.0).round().clamp(0.0, 255.0) as u8).collect())
        .collect()
}
