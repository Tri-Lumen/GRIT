//! The twelve reorderable effect passes. All work in place on RGB and leave
//! alpha alone.

use crate::jsm::{self, clamp_u8, Mulberry};
use crate::palette::lum;
use crate::settings::{Effect, Settings};
use grit_types::Image;
use rayon::prelude::*;

const GAUSS: [f64; 9] = [1., 2., 1., 2., 4., 2., 1., 2., 1.];

#[inline]
fn clampi(v: i64, max: usize) -> usize {
    v.clamp(0, max as i64 - 1) as usize
}

fn lum_at(d: &[u8], o: usize) -> f64 {
    lum(d[o].into(), d[o + 1].into(), d[o + 2].into())
}

fn convolve(d: &mut [u8], w: usize, h: usize, k: &[f64; 9], div: f64) {
    let src = d.to_vec();
    d.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [0.0f64; 3];
            for (i, &wt) in k.iter().enumerate() {
                let yy = clampi(y as i64 + i as i64 / 3 - 1, h);
                let xx = clampi(x as i64 + i as i64 % 3 - 1, w);
                let p = (yy * w + xx) * 4;
                for c in 0..3 {
                    sum[c] += f64::from(src[p + c]) * wt;
                }
            }
            for c in 0..3 {
                px[c] = clamp_u8(sum[c] / div);
            }
        }
    });
}

fn edge(d: &mut [u8], w: usize, h: usize, amt: f64) {
    const KX: [f64; 9] = [-1., 0., 1., -2., 0., 2., -1., 0., 1.];
    const KY: [f64; 9] = [-1., -2., -1., 0., 0., 0., 1., 2., 1.];
    let src = d.to_vec();
    d.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let (mut gx, mut gy) = (0.0, 0.0);
            for i in 0..9 {
                let yy = clampi(y as i64 + i as i64 / 3 - 1, h);
                let xx = clampi(x as i64 + i as i64 % 3 - 1, w);
                let l = lum_at(&src, (yy * w + xx) * 4);
                gx += l * KX[i];
                gy += l * KY[i];
            }
            let m = 255f64.min(jsm::hypot(gx, gy));
            for c in px.iter_mut().take(3) {
                *c = clamp_u8(f64::from(*c) * (1.0 - amt) + m * amt);
            }
        }
    });
}

fn posterize(d: &mut [u8], levels: f64) {
    if levels < 2.0 {
        return;
    }
    let step = 255.0 / (levels - 1.0);
    for p in d.chunks_exact_mut(4) {
        for c in p.iter_mut().take(3) {
            *c = clamp_u8(jsm::round(f64::from(*c) / step) * step);
        }
    }
}

fn bloom(d: &mut [u8], w: usize, h: usize, amt: f64) {
    let mut bright = vec![0u8; d.len()];
    for (b, p) in bright.chunks_exact_mut(4).zip(d.chunks_exact(4)) {
        let l = lum_at(p, 0);
        let t = if l > 150.0 { (l - 150.0) / 105.0 } else { 0.0 };
        for c in 0..3 {
            b[c] = clamp_u8(f64::from(p[c]) * t);
        }
        b[3] = 255;
    }
    convolve(&mut bright, w, h, &GAUSS, 16.0);
    convolve(&mut bright, w, h, &GAUSS, 16.0);
    for (p, b) in d.chunks_exact_mut(4).zip(bright.chunks_exact(4)) {
        for c in 0..3 {
            p[c] = clamp_u8(255f64.min(f64::from(p[c]) + f64::from(b[c]) * amt));
        }
    }
}

fn chroma(d: &mut [u8], w: usize, h: usize, amt: f64) {
    let src = d.to_vec();
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let k = amt * 0.05;
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = ((x as f64 - cx) * k, (y as f64 - cy) * k);
            let rx = clampi(jsm::round(x as f64 + dx) as i64, w);
            let ry = clampi(jsm::round(y as f64 + dy) as i64, h);
            let bx = clampi(jsm::round(x as f64 - dx) as i64, w);
            let by = clampi(jsm::round(y as f64 - dy) as i64, h);
            let o = (y * w + x) * 4;
            d[o] = src[(ry * w + rx) * 4];
            d[o + 2] = src[(by * w + bx) * 4 + 2];
        }
    }
}

fn jpeg(d: &mut [u8], w: usize, h: usize, q: f64) {
    const B: usize = 8;
    for by in (0..h).step_by(B) {
        for bx in (0..w).step_by(B) {
            let (x1, y1) = (w.min(bx + B), h.min(by + B));
            let mut sum = [0.0f64; 3];
            for y in by..y1 {
                for x in bx..x1 {
                    for c in 0..3 {
                        sum[c] += f64::from(d[(y * w + x) * 4 + c]);
                    }
                }
            }
            let n = ((x1 - bx) * (y1 - by)) as f64;
            let mean = sum.map(|s| s / n);
            for y in by..y1 {
                for x in bx..x1 {
                    let on_edge = x == bx || y == by || x == x1 - 1 || y == y1 - 1;
                    let ring = if on_edge { 1.0 + q * 0.5 } else { 1.0 };
                    for c in 0..3 {
                        let p = &mut d[(y * w + x) * 4 + c];
                        *p = clamp_u8((f64::from(*p) * (1.0 - q) + mean[c] * q) * ring);
                    }
                }
            }
        }
    }
}

fn wave(d: &mut [u8], w: usize, amt: f64) {
    let src = d.to_vec();
    let amp = amt * w as f64 * 0.12;
    for (y, row) in d.chunks_exact_mut(w * 4).enumerate() {
        let sh = jsm::round(jsm::sin(y as f64 * 0.14) * amp) as i64;
        if sh == 0 {
            continue;
        }
        for x in 0..w {
            let s = (y * w + clampi(x as i64 + sh, w)) * 4;
            row[x * 4..x * 4 + 3].copy_from_slice(&src[s..s + 3]);
        }
    }
}

fn sort(d: &mut [u8], w: usize, amt: f64) {
    let lo = (1.0 - amt) * 255.0 * 0.5;
    let hi = 255.0 - (1.0 - amt) * 255.0 * 0.2;
    d.par_chunks_mut(w * 4).for_each(|row| {
        let mut x = 0;
        while x < w {
            while x < w {
                let l = lum_at(row, x * 4);
                if l >= lo && l <= hi {
                    break;
                }
                x += 1;
            }
            let mut end = x;
            while end < w {
                let l = lum_at(row, end * 4);
                if l < lo || l > hi {
                    break;
                }
                end += 1;
            }
            if end > x + 2 {
                let mut run: Vec<([u8; 3], f64)> = (x..end)
                    .map(|i| {
                        let o = i * 4;
                        ([row[o], row[o + 1], row[o + 2]], lum_at(row, o))
                    })
                    .collect();
                run.sort_by(|a, b| a.1.total_cmp(&b.1));
                for (i, (c, _)) in (x..end).zip(run) {
                    row[i * 4..i * 4 + 3].copy_from_slice(&c);
                }
            }
            x = if end > x { end } else { x + 1 };
        }
    });
}

fn slice(d: &mut [u8], w: usize, h: usize, amt: f64, seed: u32) {
    let src = d.to_vec();
    let mut rnd = Mulberry::new(seed);
    let mut y = 0;
    while y < h {
        let band = 1 + (rnd.next() * 1f64.max(h as f64 * 0.12)).floor() as usize;
        let sh = jsm::round((rnd.next() * 2.0 - 1.0) * amt * w as f64 * 0.3) as i64;
        let y1 = h.min(y + band);
        if sh != 0 {
            for yy in y..y1 {
                for x in 0..w {
                    let sx = (x as i64 + sh).rem_euclid(w as i64) as usize;
                    let (o, s) = ((yy * w + x) * 4, (yy * w + sx) * 4);
                    d[o..o + 3].copy_from_slice(&src[s..s + 3]);
                }
            }
        }
        y = y1;
    }
}

fn scanlines(d: &mut [u8], w: usize, amt: f64) {
    let f = 1.0 - amt * 0.8;
    for row in d.chunks_exact_mut(w * 4).skip(1).step_by(2) {
        for p in row.chunks_exact_mut(4) {
            for c in p.iter_mut().take(3) {
                *c = clamp_u8(f64::from(*c) * f);
            }
        }
    }
}

fn vignette(d: &mut [u8], w: usize, h: usize, amt: f64) {
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let r = jsm::hypot(cx, cy);
    d.par_chunks_mut(w * 4).enumerate().for_each(|(y, row)| {
        for (x, p) in row.chunks_exact_mut(4).enumerate() {
            let dist = jsm::hypot(x as f64 - cx, y as f64 - cy);
            let f = 1.0 - amt * jsm::pow(dist / r, 2.2);
            for c in p.iter_mut().take(3) {
                *c = clamp_u8(f64::from(*c) * f);
            }
        }
    });
}

/// Run every non-zero pass in the order the settings give.
pub fn effects(img: &mut Image, s: &Settings, seed: u32) {
    let (w, h) = (img.width as usize, img.height as usize);
    if w == 0 || h == 0 {
        return;
    }
    let d = &mut img.data[..];
    for fx in s.effect_order() {
        let raw = s.effect_amount(fx);
        if raw == 0.0 || raw.is_nan() {
            continue;
        }
        let a = raw / 100.0;
        match fx {
            Effect::Blur => {
                for _ in 0..jsm::round(raw).max(0.0) as u32 {
                    convolve(d, w, h, &GAUSS, 16.0);
                }
            }
            Effect::Sharpen => {
                let k = [0., -a, 0., -a, 1.0 + 4.0 * a, -a, 0., -a, 0.];
                convolve(d, w, h, &k, 1.0);
            }
            Effect::Edge => edge(d, w, h, a),
            Effect::Posterize => posterize(d, jsm::round(raw)),
            Effect::Glow => bloom(d, w, h, a),
            Effect::Chroma => chroma(d, w, h, a),
            Effect::Jpeg => jpeg(d, w, h, a),
            Effect::Wave => wave(d, w, a),
            Effect::Sort => sort(d, w, a),
            Effect::Slice => slice(d, w, h, a, seed),
            Effect::Scanlines => scanlines(d, w, a),
            Effect::Vignette => vignette(d, w, h, a),
        }
    }
}
