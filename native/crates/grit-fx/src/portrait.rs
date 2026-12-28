//! Portrait window: a framed rectangle keeps the subject readable while the
//! rest of the composite falls back.

use crate::palette::Palette;
use crate::util::{luma_plane, mix_rgb, unit};
use grit_types::Image;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PortraitTreatment {
    #[default]
    Halftone,
    Engrave,
    /// The treated source, sharpened according to `detail`.
    Source,
}

/// Region of interest in source pixels, e.g. a detected face.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FocusRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PortraitSettings {
    pub enabled: bool,
    /// Sets the window centre and aspect ratio. `None` centres a 4:5 window.
    pub focus: Option<FocusRect>,
    /// Ask the host to set `focus` to the largest detected face.
    pub track_face: bool,
    pub treatment: PortraitTreatment,
    /// Window width as a share of image width, clamped to 0.1..=0.7.
    pub width: f32,
    /// Blur outside the window, 0..=1 (1 is a radius of 2% of the long edge).
    pub backdrop_blur: f32,
    /// 0..=1. Finer screen or lines, or more sharpening.
    pub detail: f32,
    pub palette: Palette,
}

impl Default for PortraitSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            focus: None,
            track_face: false,
            treatment: PortraitTreatment::Halftone,
            width: 0.36,
            backdrop_blur: 0.5,
            detail: 0.5,
            palette: Palette::default(),
        }
    }
}

/// Window as (x, y, width, height), always inside a `w` x `h` image.
fn window(s: &PortraitSettings, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let share = if s.width.is_finite() { s.width.clamp(0.1, 0.7) } else { 0.36 };
    let ww = ((w as f32 * share).round() as usize).clamp(1, w);
    let usable = s.focus.filter(|f| {
        [f.x, f.y, f.width, f.height].iter().all(|v| v.is_finite()) && f.width > 0.0 && f.height > 0.0
    });
    let (cx, cy, aspect) = match usable {
        Some(f) => (
            f.x + f.width / 2.0,
            f.y + f.height / 2.0,
            (f.height / f.width).clamp(0.5, 2.0),
        ),
        None => (w as f32 / 2.0, h as f32 / 2.0, 1.25),
    };
    let wh = ((ww as f32 * aspect).round() as usize).clamp(1, h);
    let place = |c: f32, size: usize, limit: usize| {
        (c - size as f32 / 2.0).round().clamp(0.0, (limit - size) as f32) as usize
    };
    (place(cx, ww, w), place(cy, wh, h), ww, wh)
}

/// One horizontal box blur pass with clamped edges, writing the transpose.
/// Two calls therefore blur both axes and restore orientation.
fn blur_transpose(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize, passes: usize) {
    // dst is h wide and w tall.
    let rows: Vec<Vec<[u8; 4]>> = src
        .par_chunks_exact(w * 4)
        .map(|line| {
            let mut cur: Vec<[u8; 4]> = line.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2], p[3]]).collect();
            let mut next = cur.clone();
            let n = (2 * r + 1) as u32;
            for _ in 0..passes {
                let at = |i: isize| cur[i.clamp(0, w as isize - 1) as usize];
                let mut sum = [0u32; 4];
                for i in -(r as isize)..=r as isize {
                    let p = at(i);
                    for c in 0..4 {
                        sum[c] += p[c] as u32;
                    }
                }
                for (x, out) in next.iter_mut().enumerate() {
                    for c in 0..4 {
                        out[c] = ((sum[c] + n / 2) / n) as u8;
                    }
                    let add = at(x as isize + r as isize + 1);
                    let sub = at(x as isize - r as isize);
                    for c in 0..4 {
                        sum[c] = sum[c] + add[c] as u32 - sub[c] as u32;
                    }
                }
                std::mem::swap(&mut cur, &mut next);
            }
            cur
        })
        .collect();
    dst.par_chunks_exact_mut(h * 4).enumerate().for_each(|(x, col)| {
        for (y, p) in col.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p.copy_from_slice(&rows[y][x]);
        }
    });
}

/// Approximate Gaussian blur. Wide radii are computed on a box-reduced copy and
/// scaled back up bilinearly, which looks the same and costs far less.
fn blur(img: &mut Image, r: usize) {
    let (w, h) = (img.width as usize, img.height as usize);
    let f = (r / 6).clamp(1, 8).min(w).min(h);
    let (sw, sh) = (w.div_ceil(f), h.div_ceil(f));
    let mut small = vec![0u8; sw * sh * 4];
    if f == 1 {
        small.copy_from_slice(&img.data);
    } else {
        small.par_chunks_exact_mut(sw * 4).enumerate().for_each(|(sy, line)| {
            for (sx, out) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let (mut sum, mut n) = ([0u32; 4], 0);
                for y in sy * f..((sy + 1) * f).min(h) {
                    for x in sx * f..((sx + 1) * f).min(w) {
                        for (s, &v) in sum.iter_mut().zip(&img.data[(y * w + x) * 4..][..4]) {
                            *s += v as u32;
                        }
                        n += 1;
                    }
                }
                *out = sum.map(|s| ((s + n / 2) / n) as u8);
            }
        });
    }
    let sr = ((r + f / 2) / f).max(1);
    let mut tmp = vec![0u8; small.len()];
    blur_transpose(&small, &mut tmp, sw, sh, sr, 3);
    blur_transpose(&tmp, &mut small, sh, sw, sr, 3);
    if f == 1 {
        img.data.copy_from_slice(&small);
        return;
    }
    // Source position of each destination column: two neighbours and a weight.
    let taps = |len: usize, limit: usize| -> Vec<(usize, usize, u32)> {
        (0..len)
            .map(|i| {
                let c = ((i as f32 + 0.5) / f as f32 - 0.5).clamp(0.0, (limit - 1) as f32);
                let lo = c as usize;
                (lo, (lo + 1).min(limit - 1), ((c - lo as f32) * 256.0) as u32)
            })
            .collect()
    };
    let (xs, ys) = (taps(w, sw), taps(h, sh));
    img.data.par_chunks_exact_mut(w * 4).zip(ys).for_each(|(line, (y0, y1, wy))| {
        let (top, bottom) = (&small[y0 * sw * 4..][..sw * 4], &small[y1 * sw * 4..][..sw * 4]);
        for (px, &(x0, x1, wx)) in line.as_chunks_mut::<4>().0.iter_mut().zip(&xs) {
            for c in 0..4 {
                let a = top[x0 * 4 + c] as u32 * (256 - wx) + top[x1 * 4 + c] as u32 * wx;
                let b = bottom[x0 * 4 + c] as u32 * (256 - wx) + bottom[x1 * 4 + c] as u32 * wx;
                px[c] = ((a * (256 - wy) + b * wy + 32768) >> 16) as u8;
            }
        }
    });
}

pub(crate) fn apply(img: &mut Image, base: &Image, s: &PortraitSettings, time: f32) {
    let (w, h) = (img.width as usize, img.height as usize);
    let radius = (unit(s.backdrop_blur) * w.max(h) as f32 * 0.02).round() as usize;
    if radius > 0 {
        blur(img, radius);
    }
    let (x0, y0, ww, wh) = window(s, w, h);
    let detail = unit(s.detail);
    let p = s.palette;
    let lum = luma_plane(base);
    // Screen size follows the window so the look holds across resolutions.
    let pitch = (ww as f32 / (30.0 + 110.0 * detail)).max(3.0);
    let border = (w.min(h) / 300).max(1);
    let phase = time * 1.5;
    let (sin, cos) = std::f32::consts::FRAC_PI_4.sin_cos();

    img.data
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .skip(y0)
        .take(wh)
        .for_each(|(y, line)| {
            for x in x0..x0 + ww {
                let px = &mut line[x * 4..x * 4 + 4];
                let i = y * w + x;
                let (lx, ly) = ((x - x0) as f32, (y - y0) as f32);
                match s.treatment {
                    PortraitTreatment::Source => {
                        px.copy_from_slice(&base.data[i * 4..i * 4 + 4]);
                        let near = lum[y * w + x.saturating_sub(1)]
                            + lum[y * w + (x + 1).min(w - 1)]
                            + lum[y.saturating_sub(1) * w + x]
                            + lum[(y + 1).min(h - 1) * w + x];
                        let lift = (lum[i] - near / 4.0) * detail * 2.0 * 255.0;
                        for v in &mut px[..3] {
                            *v = (*v as f32 + lift).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                    PortraitTreatment::Halftone => {
                        // Dot grid rotated 45 degrees; tone sampled at the dot centre
                        // so each dot stays round.
                        let u = (lx * cos + ly * sin) / pitch;
                        let v = (-lx * sin + ly * cos) / pitch;
                        let (cu, cv) = (u.floor() + 0.5, v.floor() + 0.5);
                        let sx = x0 as f32 + (cu * cos - cv * sin) * pitch;
                        let sy = y0 as f32 + (cu * sin + cv * cos) * pitch;
                        let sx = (sx.max(0.0) as usize).min(w - 1);
                        let sy = (sy.max(0.0) as usize).min(h - 1);
                        let dark = 1.0 - lum[sy * w + sx];
                        let radius = (dark / std::f32::consts::PI).sqrt() * 1.15;
                        let dist = ((u - cu).powi(2) + (v - cv).powi(2)).sqrt();
                        let cover = unit((radius - dist) * pitch + 0.5);
                        px.copy_from_slice(&[p.paper[0], p.paper[1], p.paper[2], 255]);
                        mix_rgb(px, p.ink, cover);
                    }
                    PortraitTreatment::Engrave => {
                        let dark = 1.0 - lum[i];
                        // Lines bend with the tone, like a burin following form.
                        let wave = (lx / (pitch * 6.0) * std::f32::consts::TAU + phase).sin() * 0.25;
                        let t = (ly / (pitch * 1.4) + wave + lum[i] * 0.6).rem_euclid(1.0);
                        let dist = (t - 0.5).abs() * 2.0;
                        let cover = unit((dark - dist) * pitch * 0.7 + 0.5);
                        px.copy_from_slice(&[p.paper[0], p.paper[1], p.paper[2], 255]);
                        mix_rgb(px, p.ink, cover);
                    }
                }
                if x < x0 + border || x >= x0 + ww - border.min(ww) || y < y0 + border || y >= y0 + wh - border.min(wh) {
                    px.copy_from_slice(&[p.accent[0], p.accent[1], p.accent[2], 255]);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_stays_inside() {
        let mut s = PortraitSettings::default();
        assert_eq!(window(&s, 100, 200), (32, 78, 36, 45));
        s.focus = Some(FocusRect { x: 90.0, y: -50.0, width: 40.0, height: 40.0 });
        s.width = 5.0;
        assert_eq!(window(&s, 100, 50), (30, 0, 70, 50));
        s.focus = Some(FocusRect { x: f32::NAN, y: 0.0, width: 1.0, height: 1.0 });
        s.width = f32::NAN;
        assert_eq!(window(&s, 1, 1), (0, 0, 1, 1));
    }
}
