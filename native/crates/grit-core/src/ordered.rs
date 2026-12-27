//! Ordered-dither thresholds: matrices, parametric functions, the halftone
//! screen and the void-and-cluster blue noise tiles.

use crate::jsm::{self, Mulberry};
use crate::settings::HtShape;
use std::f64::consts::PI;
use std::sync::OnceLock;

/// Seed for the blue noise initial pattern. The HTML tool uses `Math.random()`
/// (so its tile differs every session); here it is fixed.
pub const BLUE_NOISE_SEED: u32 = 1;

/// Square-or-rectangular threshold tile, values in (0, 1).
pub struct Matrix {
    pub w: usize,
    pub h: usize,
    pub t: Vec<f64>,
}

impl Matrix {
    fn norm(n: usize, ranks: &[f64]) -> Self {
        let s = ranks.len() as f64;
        Matrix {
            w: n,
            h: ranks.len() / n,
            t: ranks.iter().map(|v| (v + 0.5) / s).collect(),
        }
    }
}

fn bayer(n: usize) -> Vec<f64> {
    let mut m = vec![0.0, 2.0, 3.0, 1.0];
    let mut s = 2;
    while s < n {
        let d = s * 2;
        let mut o = vec![0.0; d * d];
        for y in 0..s {
            for x in 0..s {
                let v = m[y * s + x] * 4.0;
                o[y * d + x] = v;
                o[y * d + x + s] = v + 2.0;
                o[(y + s) * d + x] = v + 3.0;
                o[(y + s) * d + x + s] = v + 1.0;
            }
        }
        m = o;
        s = d;
    }
    m
}

/// Number the cells of an n×n grid 0..n² in ascending order of `f(x, y)`.
fn rank_mat(n: usize, f: impl Fn(usize, usize) -> f64) -> Vec<f64> {
    let mut cells: Vec<(usize, f64)> = (0..n * n).map(|i| (i, f(i % n, i / n))).collect();
    cells.sort_by(|a, b| a.1.total_cmp(&b.1)); // stable, like Array.sort
    let mut m = vec![0.0; n * n];
    for (rank, (i, _)) in cells.into_iter().enumerate() {
        m[i] = rank as f64;
    }
    m
}

/// `>>> 0` applied to an integral double.
fn to_u32(x: f64) -> u32 {
    x.rem_euclid(4_294_967_296.0) as u32
}

/// The deterministic hash behind "mezzotint". Its result is in [-0.5, 0.5)
/// because the final XOR in JS yields a signed 32-bit integer.
fn hash2(x: usize, y: usize) -> f64 {
    let s = to_u32(x as f64 * 374_761_393.0 + y as f64 * 668_265_263.0);
    let a = (s ^ (s >> 13)) as i32;
    let s = to_u32(f64::from(a) * 1_274_126_177.0);
    f64::from((s ^ (s >> 16)) as i32) / 4_294_967_296.0
}

fn blue_noise(n: usize) -> Matrix {
    let nn = n * n;
    let sig = 1.9f64;
    let r = 6.min(n >> 1) as isize;
    let mut kernel = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            kernel.push(jsm::exp(-((dx * dx + dy * dy) as f64) / (2.0 * sig * sig)));
        }
    }
    let ni = n as isize;
    let splat = |energy: &mut [f64], i: usize, sign: f64| {
        let (x, y) = ((i % n) as isize, (i / n) as isize);
        let mut k = 0;
        for dy in -r..=r {
            let yy = (y + dy).rem_euclid(ni) as usize;
            for dx in -r..=r {
                let xx = (x + dx).rem_euclid(ni) as usize;
                energy[yy * n + xx] += sign * kernel[k];
                k += 1;
            }
        }
    };
    let tightest = |bin: &[bool], energy: &[f64]| {
        let (mut bi, mut bv) = (None, f64::NEG_INFINITY);
        for i in 0..nn {
            if bin[i] && energy[i] > bv {
                bv = energy[i];
                bi = Some(i);
            }
        }
        bi
    };
    let largest_void = |bin: &[bool], energy: &[f64]| {
        let (mut bi, mut bv) = (None, f64::INFINITY);
        for i in 0..nn {
            if !bin[i] && energy[i] < bv {
                bv = energy[i];
                bi = Some(i);
            }
        }
        bi
    };

    let mut energy = vec![0.0f64; nn];
    let mut bin = vec![false; nn];
    let m = 1usize.max(jsm::round(nn as f64 / 10.0) as usize);
    let mut order: Vec<usize> = (0..nn).collect();
    let mut rnd = Mulberry::new(BLUE_NOISE_SEED);
    for i in (1..nn).rev() {
        let j = (rnd.next() * (i + 1) as f64) as usize;
        order.swap(i, j);
    }
    for &i in &order[..m] {
        bin[i] = true;
        splat(&mut energy, i, 1.0);
    }

    // phase 0: relax the initial pattern
    for _ in 0..nn {
        let Some(c) = tightest(&bin, &energy) else {
            break;
        };
        bin[c] = false;
        splat(&mut energy, c, -1.0);
        let Some(v) = largest_void(&bin, &energy) else {
            break;
        };
        if v == c {
            bin[c] = true;
            splat(&mut energy, c, 1.0);
            break;
        }
        bin[v] = true;
        splat(&mut energy, v, 1.0);
    }

    let mut rank: Vec<i64> = vec![-1; nn];
    let (proto, pe) = (bin.clone(), energy.clone());

    // phase 1: rank downwards by removing the tightest cluster
    for r in (0..m).rev() {
        let Some(c) = tightest(&bin, &energy) else {
            break;
        };
        bin[c] = false;
        splat(&mut energy, c, -1.0);
        rank[c] = r as i64;
    }

    // phase 2: from the prototype, fill the largest void
    bin.copy_from_slice(&proto);
    energy.copy_from_slice(&pe);
    for r in m..nn {
        let Some(v) = largest_void(&bin, &energy) else {
            break;
        };
        bin[v] = true;
        splat(&mut energy, v, 1.0);
        rank[v] = r as i64;
    }
    let mut fill = nn as i64 - 1;
    for r in rank.iter_mut() {
        if *r < 0 {
            *r = fill;
            fill -= 1;
        }
    }
    let ranks: Vec<f64> = rank.iter().map(|&r| r as f64).collect();
    Matrix::norm(n, &ranks)
}

const CLUSTER4: [f64; 16] = [
    12., 5., 6., 13., 4., 0., 1., 7., 11., 3., 2., 8., 15., 10., 9., 14.,
];
#[rustfmt::skip]
const CLUSTER8: [f64; 64] = [
    24., 10., 12., 26., 35., 47., 49., 37.,
     8.,  0.,  2., 14., 45., 59., 61., 51.,
    22.,  6.,  4., 16., 43., 57., 63., 53.,
    30., 20., 18., 28., 33., 41., 55., 39.,
    34., 46., 48., 36., 25., 11., 13., 27.,
    44., 58., 60., 50.,  9.,  1.,  3., 15.,
    42., 56., 62., 52., 23.,  7.,  5., 17.,
    32., 40., 54., 38., 31., 21., 19., 29.,
];
const HLINE: [f64; 16] = [
    0., 1., 2., 3., 8., 9., 10., 11., 4., 5., 6., 7., 12., 13., 14., 15.,
];
const DIAG: [f64; 16] = [
    0., 8., 2., 10., 12., 4., 14., 6., 3., 11., 1., 9., 15., 7., 13., 5.,
];

/// The tile for a matrix-based screen, built once. `None` for function screens.
pub fn matrix(key: &str) -> Option<&'static Matrix> {
    macro_rules! cached {
        ($e:expr) => {{
            static M: OnceLock<Matrix> = OnceLock::new();
            Some(M.get_or_init(|| $e))
        }};
    }
    match key {
        "bayer2" => cached!(Matrix::norm(2, &bayer(2))),
        "bayer4" => cached!(Matrix::norm(4, &bayer(4))),
        "bayer8" => cached!(Matrix::norm(8, &bayer(8))),
        "bayer16" => cached!(Matrix::norm(16, &bayer(16))),
        "bayer32" => cached!(Matrix::norm(32, &bayer(32))),
        "cluster4" => cached!(Matrix::norm(4, &CLUSTER4)),
        "cluster6" => cached!(Matrix::norm(6, &rank_mat(6, |x, y| cdist(x, y, 6)))),
        "cluster16" => cached!(Matrix::norm(16, &rank_mat(16, |x, y| cdist(x, y, 16)))),
        "halftone8" => cached!(Matrix::norm(8, &CLUSTER8)),
        "spiral8" => cached!(Matrix::norm(
            8,
            &rank_mat(8, |x, y| {
                let (dx, dy) = (x as f64 - 3.5, y as f64 - 3.5);
                let mut a = jsm::atan2(dy, dx);
                if a < 0.0 {
                    a += PI * 2.0;
                }
                a + jsm::hypot(dx, dy) * 0.9
            })
        )),
        "cross8" => cached!(Matrix::norm(
            8,
            &rank_mat(8, |x, y| {
                let (a, b) = ((x % 8) as f64 - 4.0, (y % 8) as f64 - 4.0);
                a.abs().min(b.abs()) + hash2(x, y) * 0.4
            })
        )),
        "mezzo" => cached!(Matrix::norm(8, &rank_mat(8, hash2))),
        "magic3" => cached!(Matrix::norm(3, &[7., 0., 5., 2., 4., 6., 3., 8., 1.])),
        "hline" => cached!(Matrix::norm(4, &HLINE)),
        "vline" => cached!(Matrix::norm(4, &{
            let mut t = [0.0; 16];
            for (i, v) in t.iter_mut().enumerate() {
                *v = HLINE[(i % 4) * 4 + i / 4];
            }
            t
        })),
        "diag" => cached!(Matrix::norm(4, &DIAG)),
        "check" => cached!(Matrix::norm(2, &[0., 2., 3., 1.])),
        "blue16" => cached!(blue_noise(16)),
        "blue32" => cached!(blue_noise(32)),
        "blue" => cached!(blue_noise(64)),
        _ => None,
    }
}

fn cdist(x: usize, y: usize, n: usize) -> f64 {
    let c = (n as f64 - 1.0) / 2.0;
    let (dx, dy) = (x as f64 - c, y as f64 - c);
    jsm::hypot(dx, dy) + jsm::atan2(dy, dx) * 1e-6
}

/// The adjustable halftone screen, baked from its five controls.
#[derive(Clone, Copy)]
pub struct Screen {
    ca: f64,
    sa: f64,
    freq: f64,
    ink: f64,
    gain: f64,
    shape: HtShape,
}

impl Screen {
    pub fn new(angle_deg: f64, freq: f64, ink: f64, gain: f64, shape: HtShape) -> Self {
        let ang = angle_deg * PI / 180.0;
        Screen {
            ca: jsm::cos(ang),
            sa: jsm::sin(ang),
            freq: freq.max(2.0),
            ink: ink / 100.0,
            gain: gain / 100.0,
            shape,
        }
    }

    pub fn at(&self, x: f64, y: f64) -> f64 {
        let rx = (x * self.ca + y * self.sa) / self.freq;
        let ry = (y * self.ca - x * self.sa) / self.freq;
        let u = (rx - rx.floor()) * 2.0 - 1.0;
        let v = (ry - ry.floor()) * 2.0 - 1.0;
        let s = match self.shape {
            HtShape::Round => jsm::hypot(u, v) / std::f64::consts::SQRT_2,
            HtShape::Square => u.abs().max(v.abs()),
            HtShape::Diamond => (u.abs() + v.abs()) / 2.0,
            HtShape::Ellipse => jsm::hypot(u * 1.4, v * 0.7) / std::f64::consts::SQRT_2,
            HtShape::Line => v.abs(),
            HtShape::Cross => u.abs().min(v.abs()) * 2.0,
        };
        let mut t = 1f64.min(s / self.ink.max(0.01));
        if self.gain != 0.0 {
            let e = if self.gain > 0.0 {
                1.0 - self.gain * 0.6
            } else {
                1.0 + (-self.gain) * 1.5
            };
            t = jsm::pow(t, e);
        }
        t * 0.98 + 0.01
    }
}

/// Function screens other than the halftone screen and white noise.
pub fn threshold_fn(key: &str, x: i64, y: i64, w: usize, h: usize) -> f64 {
    let (xf, yf) = (x as f64, y as f64);
    let (w, h) = (w as f64, h as f64);
    match key {
        "ign" => {
            let v = 52.982_918_9 * (0.067_110_56 * xf + 0.005_837_15 * yf);
            v - v.floor()
        }
        "sine" => 0.5 + 0.49 * jsm::sin(xf * 0.35 + jsm::sin(yf * 0.12) * 3.0),
        "rings" => (jsm::hypot(xf - w / 2.0, yf - h / 2.0) * 0.3) % 1.0,
        "spiralmod" => {
            let a = jsm::atan2(yf - h / 2.0, xf - w / 2.0);
            let d = jsm::hypot(xf - w / 2.0, yf - h / 2.0);
            ((a / (PI * 2.0) * 4.0 + d * 0.25) % 1.0 + 1.0) % 1.0
        }
        "plasma" => 0.5 + 0.24 * (jsm::sin(xf * 0.9) + jsm::sin(yf * 0.77)),
        "weave" => {
            if ((x >> 2) + (y >> 2)) & 1 != 0 {
                ((x % 8) as f64 + 0.5) / 8.0
            } else {
                ((y % 8) as f64 + 0.5) / 8.0
            }
        }
        "moire" => {
            ((jsm::hypot(xf - w * 0.35, yf - h / 2.0) * 0.4) % 1.0
                + (jsm::hypot(xf - w * 0.65, yf - h / 2.0) * 0.4) % 1.0)
                / 2.0
        }
        _ => 0.5,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// Every threshold of every screen, compared as f64 bit patterns.
    #[test]
    fn thresholds_match_javascript_exactly() {
        let mut blob = Vec::new();
        flate2::read::GzDecoder::new(
            &include_bytes!("../tests/parity/fixtures/thresholds.bin.gz")[..],
        )
        .read_to_end(&mut blob)
        .unwrap();
        let mut vals = blob
            .chunks_exact(8)
            .map(|c| f64::from_le_bytes(c.try_into().unwrap()));
        let mut screens = 0;
        for line in include_str!("../tests/parity/fixtures/thresholds.txt").lines() {
            let f: Vec<&str> = line.split('|').collect();
            let key = f[0];
            let [n, w, h] = [f[1], f[2], f[3]].map(|v| v.parse::<usize>().unwrap());
            let ht = Screen::new(45.0, 6.0, 120.0, 0.0, HtShape::Round);
            for y in 0..n {
                for x in 0..n {
                    let got = if let Some(m) = matrix(key) {
                        m.t[(y % m.h) * m.w + x % m.w]
                    } else if key == "screen" {
                        ht.at(x as f64, y as f64)
                    } else {
                        threshold_fn(key, x as i64, y as i64, w, h)
                    };
                    let want = vals.next().unwrap();
                    assert_eq!(
                        got.to_bits(),
                        want.to_bits(),
                        "{key} at {x},{y}: {got} != {want}"
                    );
                }
            }
            screens += 1;
        }
        assert!(vals.next().is_none());
        assert_eq!(screens, crate::tables::ORDERED.len() - 1); // all but white noise
    }
}
