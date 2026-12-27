//! Blend modes as defined by W3C Compositing and Blending Level 1.

use crate::util::unit;
use grit_types::{BlendMode, Image};
use rayon::prelude::*;

#[inline]
fn screen(b: f32, s: f32) -> f32 {
    b + s - b * s
}

#[inline]
fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b * 2.0 * s
    } else {
        screen(b, 2.0 * s - 1.0)
    }
}

#[inline]
fn soft_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        b - (1.0 - 2.0 * s) * b * (1.0 - b)
    } else {
        let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
        b + (2.0 * s - 1.0) * (d - b)
    }
}

#[inline]
fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    let mut c = c.map(|v| v + d);
    let l = lum(c);
    let lo = c[0].min(c[1]).min(c[2]);
    let hi = c[0].max(c[1]).max(c[2]);
    if lo < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - lo));
    }
    if hi > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (hi - l));
    }
    c
}

/// Per-channel modes, monomorphised per mode so the match is out of the loop.
fn run<F>(dst: &mut Image, src: &Image, opacity: f32, f: F)
where
    F: Fn([f32; 3], [f32; 3]) -> [f32; 3] + Sync,
{
    let (w, h) = (dst.width.min(src.width) as usize, dst.height.min(src.height) as usize);
    if w == 0 || h == 0 {
        return;
    }
    let (dw, sw) = (dst.width as usize * 4, src.width as usize * 4);
    dst.data
        .par_chunks_exact_mut(dw)
        .zip(src.data.par_chunks_exact(sw))
        .for_each(|(d, s)| {
            for (d, s) in d.as_chunks_mut::<4>().0.iter_mut().zip(s.as_chunks::<4>().0).take(w) {
                let a_s = s[3] as f32 / 255.0 * opacity;
                if a_s <= 0.0 {
                    continue;
                }
                let a_b = d[3] as f32 / 255.0;
                let cb = [d[0], d[1], d[2]].map(|v| v as f32 / 255.0);
                let cs = [s[0], s[1], s[2]].map(|v| v as f32 / 255.0);
                let mixed = f(cb, cs);
                let a_o = a_s + a_b * (1.0 - a_s);
                for c in 0..3 {
                    let cs2 = (1.0 - a_b) * cs[c] + a_b * mixed[c];
                    let co = (a_s * cs2 + a_b * cb[c] * (1.0 - a_s)) / a_o;
                    d[c] = (co * 255.0 + 0.5) as u8;
                }
                d[3] = (a_o * 255.0 + 0.5) as u8;
            }
        });
}

#[inline]
fn each(f: impl Fn(f32, f32) -> f32 + Sync) -> impl Fn([f32; 3], [f32; 3]) -> [f32; 3] + Sync {
    move |b, s| [f(b[0], s[0]), f(b[1], s[1]), f(b[2], s[2])]
}

/// Composite `src` over `dst` (source-over) with a blend mode and an extra
/// opacity on the source. Images are aligned at the top left; only the
/// overlapping region changes.
pub fn blend(dst: &mut Image, src: &Image, mode: BlendMode, opacity: f32) {
    let o = unit(opacity);
    if o <= 0.0 || !crate::util::well_formed(dst) || !crate::util::well_formed(src) {
        return;
    }
    use BlendMode as M;
    match mode {
        M::Normal => run(dst, src, o, each(|_, s| s)),
        M::Screen => run(dst, src, o, each(screen)),
        M::Multiply => run(dst, src, o, each(|b, s| b * s)),
        M::Overlay => run(dst, src, o, each(|b, s| hard_light(s, b))),
        M::SoftLight => run(dst, src, o, each(soft_light)),
        M::HardLight => run(dst, src, o, each(hard_light)),
        M::ColorDodge => run(
            dst,
            src,
            o,
            each(|b, s| {
                if b <= 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }),
        ),
        M::ColorBurn => run(
            dst,
            src,
            o,
            each(|b, s| {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }),
        ),
        M::Lighten => run(dst, src, o, each(f32::max)),
        M::Darken => run(dst, src, o, each(f32::min)),
        M::Difference => run(dst, src, o, each(|b, s| (b - s).abs())),
        M::Exclusion => run(dst, src, o, each(|b, s| b + s - 2.0 * b * s)),
        M::Luminosity => run(dst, src, o, |b, s| set_lum(b, lum(s))),
    }
}
