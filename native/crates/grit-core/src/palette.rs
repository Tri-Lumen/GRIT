//! Palettes, tone curves, depth resampling and median cut extraction.

use crate::jsm;
use crate::settings::{RampCurve, Settings};
use crate::tables::{PaletteKind, PALETTES};
use grit_types::Image;

pub type Rgb = [u8; 3];

#[inline]
pub(crate) fn lum(r: f64, g: f64, b: f64) -> f64 {
    0.299 * r + 0.587 * g + 0.114 * b
}

pub(crate) fn pal_lum(c: &Rgb) -> f64 {
    lum(c[0].into(), c[1].into(), c[2].into())
}

fn curve(c: RampCurve, t: f64) -> f64 {
    match c {
        RampCurve::Linear => t,
        RampCurve::Gamma => jsm::pow(t, 1.0 / 1.6),
        RampCurve::SCurve => t * t * (3.0 - 2.0 * t),
        RampCurve::Film => {
            ((t * (2.51 * t + 0.03)) / (t * (2.43 * t + 0.59) + 0.14)).clamp(0.0, 1.0)
        }
    }
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    std::array::from_fn(|j| {
        let (a, b) = (f64::from(a[j]), f64::from(b[j]));
        jsm::round(a + (b - a) * t) as u8
    })
}

/// Resample a palette to `depth` tonal stops (no-op below 2 or at its own size).
pub fn apply_depth(pal: Vec<Rgb>, depth: f64, rc: RampCurve) -> Vec<Rgb> {
    let d = jsm::round(depth);
    if d < 2.0 || d as usize == pal.len() || pal.is_empty() {
        return pal;
    }
    let mut s = pal;
    s.sort_by(|a, b| pal_lum(a).total_cmp(&pal_lum(b)));
    let d = d as usize;
    let last = s.len() - 1;
    (0..d)
        .map(|i| {
            let t = curve(rc, i as f64 / (d - 1) as f64) * last as f64;
            let lo = t.floor() as usize;
            let hi = last.min(lo + 1);
            mix(s[lo], s[hi], t - lo as f64)
        })
        .collect()
}

/// The palette a render with these settings quantizes to. Unknown keys fall
/// back to two-tone.
pub fn current_palette(s: &Settings) -> Vec<Rgb> {
    let kind = PALETTES
        .iter()
        .find(|p| p.0 == s.palette)
        .map_or(&PaletteKind::Duo, |p| &p.2);
    // when depth is resampling it owns the curve, or it gets applied twice
    let rc = if jsm::round(s.depth) >= 2.0 {
        RampCurve::Linear
    } else {
        s.rampcurve
    };
    let levels = jsm::round(s.levels).max(2.0) as usize;
    let at = |i: usize| curve(rc, i as f64 / (levels - 1) as f64);
    let pal = match kind {
        PaletteKind::Duo if levels <= 2 => vec![s.c0, s.c1],
        PaletteKind::Duo => (0..levels).map(|i| mix(s.c0, s.c1, at(i))).collect(),
        PaletteKind::Gray => (0..levels)
            .map(|i| [jsm::round(at(i) * 255.0) as u8; 3])
            .collect(),
        PaletteKind::Extracted => s
            .extracted
            .clone()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| vec![[0; 3], [255; 3]]),
        PaletteKind::Fixed(c) => c.to_vec(),
    };
    apply_depth(pal, s.depth, s.rampcurve)
}

/// Median cut over a 96×96 reduction of `src`, as the "Extract" button does.
pub fn extract_palette(src: &Image, n: usize) -> Vec<Rgb> {
    if src.width == 0 || src.height == 0 {
        return Vec::new();
    }
    let small = crate::resize::resize(src, 96, 96);
    let first: Vec<Rgb> = small
        .data
        .chunks_exact(4)
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    let mut boxes = vec![first];
    while boxes.len() < n {
        boxes.sort_by_key(|b| std::cmp::Reverse(b.len()));
        let mut b = boxes.remove(0);
        if b.len() < 2 {
            boxes.push(b);
            break;
        }
        let (mut ch, mut best) = (0, -1i32);
        for c in 0..3 {
            let mn = b.iter().map(|p| p[c]).min().unwrap_or(0);
            let mx = b.iter().map(|p| p[c]).max().unwrap_or(0);
            if i32::from(mx) - i32::from(mn) > best {
                best = i32::from(mx) - i32::from(mn);
                ch = c;
            }
        }
        b.sort_by_key(|p| p[ch]);
        let tail = b.split_off(b.len() >> 1);
        boxes.push(b);
        boxes.push(tail);
    }
    boxes
        .iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let mut t = [0u64; 3];
            for p in b {
                for c in 0..3 {
                    t[c] += u64::from(p[c]);
                }
            }
            std::array::from_fn(|c| jsm::round(t[c] as f64 / b.len() as f64) as u8)
        })
        .collect()
}
