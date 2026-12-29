//! Nearest-colour matching and the dither traversals.

use crate::adjust::Variation;
use crate::jsm::{self, clamp_u8, Mulberry};
use crate::ordered::{self, Screen};
use crate::ostromoukhov::COEFFS;
use crate::palette::{lum, pal_lum, Rgb};
use crate::settings::{Distance, Settings};
use crate::tables::{Kernel, KERNELS};
use grit_types::Image;
use rayon::prelude::*;

fn srgb_to_oklab(r: f64, g: f64, b: f64) -> [f64; 3] {
    let f = |c: f64| {
        let c = c / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            jsm::pow((c + 0.055) / 1.055, 2.4)
        }
    };
    let (r, g, b) = (f(r), f(g), f(b));
    let l = jsm::cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
    let m = jsm::cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
    let s = jsm::cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

/// A palette prepared for nearest-colour queries under one distance metric.
pub struct Matcher {
    rgb: Vec<[f64; 3]>,
    ok: Vec<[f64; 3]>,
    pal: Vec<Rgb>,
}

impl Matcher {
    /// An empty palette is replaced by black and white.
    pub fn new(pal: &[Rgb], dist: Distance) -> Self {
        let pal = if pal.is_empty() {
            vec![[0; 3], [255; 3]]
        } else {
            pal.to_vec()
        };
        let rgb: Vec<[f64; 3]> = pal.iter().map(|c| c.map(f64::from)).collect();
        let ok = match dist {
            Distance::Fast => Vec::new(),
            Distance::Perceptual => rgb
                .iter()
                .map(|c| srgb_to_oklab(c[0], c[1], c[2]))
                .collect(),
        };
        Matcher { rgb, ok, pal }
    }

    /// The closest palette entry; ties go to the earlier one.
    #[inline]
    pub fn nearest(&self, r: f64, g: f64, b: f64) -> Rgb {
        let (mut bi, mut bd) = (0, f64::INFINITY);
        if self.ok.is_empty() {
            for (i, p) in self.rgb.iter().enumerate() {
                let (dr, dg, db) = (r - p[0], g - p[1], b - p[2]);
                let d = dr * dr * 0.299 + dg * dg * 0.587 + db * db * 0.114;
                if d < bd {
                    (bi, bd) = (i, d);
                }
            }
        } else {
            let q = srgb_to_oklab(
                r.clamp(0.0, 255.0),
                g.clamp(0.0, 255.0),
                b.clamp(0.0, 255.0),
            );
            for (i, p) in self.ok.iter().enumerate() {
                let (d0, d1, d2) = (q[0] - p[0], q[1] - p[1], q[2] - p[2]);
                let d = d0 * d0 + d1 * d1 + d2 * d2;
                if d < bd {
                    (bi, bd) = (i, d);
                }
            }
        }
        self.pal[bi]
    }
}

/// Approximate tonal spacing of a palette, used to scale ordered-dither spread.
pub fn step_guess(pal: &[Rgb]) -> f64 {
    let gray = pal.iter().all(|c| c[0] == c[1] && c[1] == c[2]);
    let n = if gray {
        pal.len() as f64
    } else {
        jsm::round(jsm::cbrt(pal.len() as f64) + 1.0).max(2.0)
    };
    255.0 / (n - 1.0)
}

pub(crate) struct Opts {
    pub strength: f64,
    pub spread: f64,
    pub bias: f64,
    pub serp: bool,
    pub tv: Variation,
    pub seed: u32,
}

impl Opts {
    pub fn new(s: &Settings, tv: Variation, seed: u32) -> Self {
        Opts {
            strength: s.strength / 100.0,
            spread: s.spread,
            bias: s.bias * 1.28,
            serp: s.serp,
            tv,
            seed,
        }
    }
}

fn screen(s: &Settings, angle: f64) -> Screen {
    Screen::new(angle, s.htfreq, s.htink, s.htgain, s.htshape)
}

/// `(key without the "ed:" prefix, display name)`. Not in the generated
/// kernel table because index.html has no counterpart.
pub(crate) const OSTROMOUKHOV: (&str, &str) = ("ostro", "Ostromoukhov");

enum Algo {
    Diffuse(&'static Kernel),
    Ordered(&'static str),
    /// Error diffusion with coefficients chosen by the input level.
    Variable,
}

/// Unknown keys fall back to Floyd–Steinberg.
fn parse_algo(key: &str) -> Algo {
    if let Some(k) = key.strip_prefix("ord:") {
        if let Some(e) = crate::tables::ORDERED.iter().find(|e| e.0 == k) {
            return Algo::Ordered(e.0);
        }
    }
    let k = key.strip_prefix("ed:").unwrap_or("");
    if k == OSTROMOUKHOV.0 {
        return Algo::Variable;
    }
    Algo::Diffuse(KERNELS.iter().find(|e| e.key == k).unwrap_or(&KERNELS[0]))
}

/// Dither `img` in place against `pal` with the algorithm `s.algo`.
pub(crate) fn dither_pixels(img: &mut Image, pal: &[Rgb], s: &Settings, o: &Opts) {
    let (w, h) = (img.width as usize, img.height as usize);
    if w == 0 || h == 0 {
        return;
    }
    let m = Matcher::new(pal, s.dist);
    let bias = o.bias + o.tv.bias;
    match parse_algo(&s.algo) {
        Algo::Ordered(key) => {
            let sp = o.spread * step_guess(pal);
            let put = |px: &mut [u8], t: f64| {
                let off = (t + o.tv.dt - 0.5) * sp + bias;
                let c = m.nearest(
                    f64::from(px[0]) + off,
                    f64::from(px[1]) + off,
                    f64::from(px[2]) + off,
                );
                px[..3].copy_from_slice(&c);
            };
            if key == "white" {
                // one PRNG stream in raster order
                let mut rnd = Mulberry::new(o.seed);
                for px in img.data.chunks_exact_mut(4) {
                    put(px, rnd.next());
                }
                return;
            }
            let matrix = ordered::matrix(key);
            let ht = (key == "screen").then(|| screen(s, s.htangle));
            img.data
                .par_chunks_mut(w * 4)
                .enumerate()
                .for_each(|(y, row)| {
                    let yy = y as i64 + o.tv.oy;
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        let xx = x as i64 + o.tv.ox;
                        let t = if let Some(mx) = matrix {
                            let ty = yy.rem_euclid(mx.h as i64) as usize;
                            let tx = xx.rem_euclid(mx.w as i64) as usize;
                            mx.t[ty * mx.w + tx]
                        } else if let Some(ht) = &ht {
                            ht.at(xx as f64, yy as f64)
                        } else {
                            ordered::threshold_fn(key, xx, yy, w, h)
                        };
                        put(px, t);
                    }
                });
        }
        Algo::Diffuse(k) if k.curve => riemersma(img, &m, o),
        Algo::Diffuse(k) => diffuse(img, &m, k, o, bias),
        Algo::Variable => ostromoukhov(img, &m, o, bias),
    }
}

fn diffuse(img: &mut Image, m: &Matcher, k: &Kernel, o: &Opts, bias: f64) {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut buf: Vec<[f32; 3]> = img
        .data
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]].map(|c| (f64::from(c) + bias) as f32))
        .collect();
    for y in 0..h {
        let rev = o.serp && y & 1 == 1;
        for n in 0..w {
            let x = if rev { w - 1 - n } else { n };
            let p = y * w + x;
            let old = buf[p].map(f64::from);
            let c = m.nearest(old[0], old[1], old[2]).map(f64::from);
            buf[p] = c.map(|v| v as f32);
            let err: [f64; 3] = std::array::from_fn(|i| (old[i] - c[i]) * o.strength);
            for &(dx, dy, wt) in k.taps {
                let nx = x as i64 + i64::from(if rev { -dx } else { dx });
                let ny = y + dy as usize;
                if nx < 0 || nx >= w as i64 || ny >= h {
                    continue;
                }
                let f = wt / k.div;
                let q = &mut buf[ny * w + nx as usize];
                for i in 0..3 {
                    q[i] = (f64::from(q[i]) + err[i] * f) as f32;
                }
            }
        }
    }
    for (px, v) in img.data.chunks_exact_mut(4).zip(&buf) {
        for i in 0..3 {
            px[i] = clamp_u8(v[i].into());
        }
    }
}

/// Ostromoukhov's variable-coefficient error diffusion. Each channel takes the
/// weights for its own input level, so gray input behaves as in the paper.
fn ostromoukhov(img: &mut Image, m: &Matcher, o: &Opts, bias: f64) {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut buf: Vec<[f32; 3]> = img
        .data
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]].map(|c| (f64::from(c) + bias) as f32))
        .collect();
    for y in 0..h {
        let rev = o.serp && y & 1 == 1;
        let ahead: i64 = if rev { -1 } else { 1 };
        for n in 0..w {
            let x = if rev { w - 1 - n } else { n };
            let p = y * w + x;
            let old = buf[p].map(f64::from);
            let c = m.nearest(old[0], old[1], old[2]).map(f64::from);
            buf[p] = c.map(|v| v as f32);
            for i in 0..3 {
                // the level comes from the input, not the error-laden value
                let level = clamp_u8(f64::from(img.data[p * 4 + i]) + bias);
                let taps = COEFFS[usize::from(level.min(255 - level))];
                let sum: f64 = taps.iter().map(|&t| f64::from(t)).sum();
                let err = (old[i] - c[i]) * o.strength;
                let targets = [(ahead, 0), (-ahead, 1), (0, 1)];
                for ((dx, dy), wt) in targets.into_iter().zip(taps) {
                    let nx = x as i64 + dx;
                    if nx < 0 || nx >= w as i64 || y + dy >= h {
                        continue;
                    }
                    let q = &mut buf[(y + dy) * w + nx as usize][i];
                    *q = (f64::from(*q) + err * f64::from(wt) / sum) as f32;
                }
            }
        }
    }
    for (px, v) in img.data.chunks_exact_mut(4).zip(&buf) {
        for i in 0..3 {
            px[i] = clamp_u8(v[i].into());
        }
    }
}

fn hilbert(n: usize, d: usize) -> (usize, usize) {
    let (mut t, mut x, mut y) = (d, 0usize, 0usize);
    let mut s = 1;
    while s < n {
        let rx = 1 & (t >> 1);
        let ry = 1 & (t ^ rx);
        if ry == 0 {
            if rx == 1 {
                x = s - 1 - x;
                y = s - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        x += s * rx;
        y += s * ry;
        t >>= 2;
        s *= 2;
    }
    (x, y)
}

/// Error diffusion along a Hilbert curve with a decaying error queue. As in the
/// HTML, the temporal bias is not applied here.
fn riemersma(img: &mut Image, m: &Matcher, o: &Opts) {
    const L: usize = 16;
    const RATIO: f64 = 16.0;
    let (w, h) = (img.width as usize, img.height as usize);
    let mut wt = [0.0f32; L];
    let mut tot = 0.0f64;
    for (i, v) in wt.iter_mut().enumerate() {
        *v = jsm::pow(RATIO, i as f64 / (L - 1) as f64) as f32;
        tot += f64::from(*v);
    }
    for v in &mut wt {
        *v = (f64::from(*v) / tot) as f32;
    }
    let n = w.max(h).next_power_of_two();
    let mut queue = [[0.0f32; 3]; L];
    let mut qi = 0;
    for s in 0..n * n {
        let (x, y) = hilbert(n, s);
        if x >= w || y >= h {
            continue;
        }
        let mut e = [0.0f64; 3];
        for (k, &wk) in wt.iter().enumerate() {
            let q = queue[(qi + k) % L];
            for i in 0..3 {
                e[i] += f64::from(q[i]) * f64::from(wk);
            }
        }
        let o4 = (y * w + x) * 4;
        let sv: [f64; 3] = std::array::from_fn(|i| f64::from(img.data[o4 + i]) + e[i] + o.bias);
        let c = m.nearest(sv[0], sv[1], sv[2]);
        img.data[o4..o4 + 3].copy_from_slice(&c);
        queue[qi] = std::array::from_fn(|i| ((sv[i] - f64::from(c[i])) * o.strength) as f32);
        qi = (qi + 1) % L;
    }
}

/// Dither on tone, then map each level onto the palette by luminance rank.
pub(crate) fn dither_by_tone(img: &mut Image, pal: &[Rgb], s: &Settings, o: &Opts) {
    let n = pal.len();
    if n == 0 {
        return;
    }
    let mut sorted = pal.to_vec();
    sorted.sort_by(|a, b| pal_lum(a).total_cmp(&pal_lum(b)));
    let ramp: Vec<Rgb> = (0..n)
        .map(|i| [jsm::round(i as f64 * 255.0 / 1f64.max(n as f64 - 1.0)) as u8; 3])
        .collect();
    for p in img.data.chunks_exact_mut(4) {
        let l = clamp_u8(lum(p[0].into(), p[1].into(), p[2].into()));
        p[..3].fill(l);
    }
    dither_pixels(img, &ramp, s, o);
    for p in img.data.chunks_exact_mut(4) {
        let i = jsm::round(f64::from(p[0]) / 255.0 * (n as f64 - 1.0)).clamp(0.0, n as f64 - 1.0);
        p[..3].copy_from_slice(&sorted[i as usize]);
    }
}

/// Four rotated 1-bit screens multiplied together like inks.
pub(crate) fn cmyk_screen(img: &mut Image, s: &Settings, o: &Opts) {
    let w = img.width as usize;
    if w == 0 {
        return;
    }
    let gcr = s.ucr / 100.0;
    let plates = [15.0, 75.0, 0.0, 45.0].map(|a| screen(s, (s.htangle + a) % 180.0));
    img.data
        .par_chunks_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let [r, g, b] = [px[0], px[1], px[2]].map(|c| f64::from(c) / 255.0);
                let k = (1.0 - r.max(g).max(b)) * gcr;
                let inv = 1.0 - k;
                let sep = |v: f64| {
                    if inv > 0.001 {
                        (1.0 - v - k) / inv
                    } else {
                        0.0
                    }
                };
                let amt = [sep(r), sep(g), sep(b), k];
                let on: [bool; 4] = std::array::from_fn(|i| {
                    let t = plates[i].at(x as f64, y as f64);
                    amt[i].clamp(0.0, 1.0) > (t - 0.5) * o.spread + 0.5
                });
                for c in 0..3 {
                    px[c] = if on[c] || on[3] { 0 } else { 255 };
                }
            }
        });
}
