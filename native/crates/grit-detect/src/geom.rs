//! Image sampling into model input tensors, and small geometry helpers.

use crate::Rect;
use grit_types::{Image, Point};

/// Maps a destination pixel to source pixels: `src = m * [u, v, 1]`.
#[derive(Clone, Copy, Debug)]
pub struct Affine(pub [f32; 6]);

impl Affine {
    pub fn scale(s: f32) -> Affine {
        Affine([s, 0.0, 0.0, 0.0, s, 0.0])
    }

    /// A `dst`×`dst` crop covering a `side`-sized square of the source centred
    /// on `c`, rotated by `angle` radians.
    pub fn crop(c: Point, side: f32, angle: f32, dst: usize) -> Affine {
        let s = side / dst as f32;
        let (sin, cos) = angle.sin_cos();
        let (a, b, d, e) = (cos * s, -sin * s, sin * s, cos * s);
        let half = dst as f32 / 2.0;
        Affine([a, b, c[0] - (a + b) * half, d, e, c[1] - (d + e) * half])
    }

    pub fn apply(&self, u: f32, v: f32) -> Point {
        let m = &self.0;
        [m[0] * u + m[1] * v + m[2], m[3] * u + m[4] * v + m[5]]
    }

    /// Source pixels per destination pixel.
    pub fn zoom(&self) -> f32 {
        self.0[0].hypot(self.0[3])
    }
}

/// Bilinear RGB sample at continuous coordinates (pixel centres at +0.5),
/// clamped to the edge. Transparent pixels composite over black.
fn bilinear(img: &Image, x: f32, y: f32) -> [f32; 3] {
    let (w, h) = (img.width as i64, img.height as i64);
    let (x, y) = (x - 0.5, y - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let mut out = [0.0; 3];
    for (dx, dy, k) in [
        (0, 0, (1.0 - tx) * (1.0 - ty)),
        (1, 0, tx * (1.0 - ty)),
        (0, 1, (1.0 - tx) * ty),
        (1, 1, tx * ty),
    ] {
        let px = (x0 as i64 + dx).clamp(0, w - 1) as u32;
        let py = (y0 as i64 + dy).clamp(0, h - 1) as u32;
        let p = img.get(px, py);
        let a = p[3] as f32 / 255.0;
        for c in 0..3 {
            out[c] += p[c] as f32 * a * k;
        }
    }
    out
}

/// Sample a `size`×`size` RGB grid (0..255, row-major, interleaved) through
/// `map`, supersampling when minifying. Outside the source is `pad`.
pub fn sample(img: &Image, map: Affine, size: usize, pad: f32) -> Vec<f32> {
    sample_grid(img, map, size, size, pad)
}

/// [`sample`] for a `dw`×`dh` grid.
pub fn sample_grid(img: &Image, map: Affine, dw: usize, dh: usize, pad: f32) -> Vec<f32> {
    let n = (map.zoom().ceil() as usize).clamp(1, 6);
    let (w, h) = (img.width as f32, img.height as f32);
    let mut out = Vec::with_capacity(dw * dh * 3);
    for v in 0..dh {
        for u in 0..dw {
            let mut acc = [0.0f32; 3];
            for j in 0..n {
                for i in 0..n {
                    let [x, y] = map.apply(
                        u as f32 + (i as f32 + 0.5) / n as f32,
                        v as f32 + (j as f32 + 0.5) / n as f32,
                    );
                    let p = if x < 0.0 || y < 0.0 || x >= w || y >= h {
                        [pad; 3]
                    } else {
                        bilinear(img, x, y)
                    };
                    for c in 0..3 {
                        acc[c] += p[c];
                    }
                }
            }
            out.extend(acc.map(|a| a / (n * n) as f32));
        }
    }
    out
}

/// Bilinear resize of a single-channel probability map to 8-bit.
pub fn upscale_mask(src: &[f32], sw: usize, sh: usize, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(dw as usize * dh as usize);
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * sh as f32 / dh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * sw as f32 / dw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let top = src[y0 * sw + x0] * (1.0 - tx) + src[y0 * sw + x1] * tx;
            let bot = src[y1 * sw + x0] * (1.0 - tx) + src[y1 * sw + x1] * tx;
            out.push(((top * (1.0 - ty) + bot * ty).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    out
}

pub fn bounds(points: impl IntoIterator<Item = Point>) -> Option<Rect> {
    points
        .into_iter()
        .map(|p| Rect {
            x: p[0],
            y: p[1],
            w: 0.0,
            h: 0.0,
        })
        .reduce(Rect::union)
}

/// Bounds of pixels at or above 50%. `None` if they cover under 0.1%.
pub fn mask_bounds(mask: &[u8], w: u32, h: u32) -> Option<Rect> {
    if w == 0 || mask.len() != w as usize * h as usize {
        return None;
    }
    let (mut x0, mut y0, mut x1, mut y1, mut n) = (w, h, 0, 0, 0usize);
    for (y, row) in mask.chunks_exact(w as usize).enumerate() {
        for (x, _) in row.iter().enumerate().filter(|(_, &m)| m >= 128) {
            let (x, y) = (x as u32, y as u32);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
            n += 1;
        }
    }
    (n * 1000 >= mask.len()).then(|| Rect {
        x: x0 as f32,
        y: y0 as f32,
        w: (x1 - x0) as f32,
        h: (y1 - y0) as f32,
    })
}

pub fn iou(a: &Rect, b: &Rect) -> f32 {
    let w = ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x)).max(0.0);
    let h = ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y)).max(0.0);
    let i = w * h;
    i / (a.area() + b.area() - i).max(1e-6)
}

/// Greedy non-maximum suppression, highest score first.
pub fn nms<T>(
    mut items: Vec<T>,
    score: impl Fn(&T) -> f32,
    same: impl Fn(&T, &T) -> bool,
    max: usize,
) -> Vec<T> {
    items.sort_by(|a, b| score(b).total_cmp(&score(a)));
    let mut keep: Vec<T> = Vec::new();
    for it in items {
        if keep.len() >= max {
            break;
        }
        if !keep.iter().any(|k| same(k, &it)) {
            keep.push(it);
        }
    }
    keep
}
