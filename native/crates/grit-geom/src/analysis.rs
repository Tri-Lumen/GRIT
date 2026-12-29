//! Luminance, Sobel, non-maximum suppression and contour point selection.

use grit_types::{Image, Point};

use crate::{hash01, GeomSettings, SpatialGrid};

/// A selected point on an image contour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContourPoint {
    /// Source-pixel coordinates.
    pub pos: Point,
    /// Percentile rank of gradient strength among selected points, 0..=1.
    pub strength: f32,
    /// Unit vector along the edge.
    pub tangent: Point,
    /// Connected edge run this point belongs to.
    pub chain: u32,
    /// Position along that run.
    pub order: u32,
}

/// Cacheable result of [`analyze`]. Depends only on the image, the seed and
/// `AnalysisSettings`.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// Source dimensions.
    pub width: u32,
    pub height: u32,
    /// Contour points, strongest first.
    pub points: Vec<ContourPoint>,
    /// Strength-weighted centre of the contours, source pixels.
    pub center: Point,
    /// Coarse luminance field (0..=1) for isolines, engraving and data grids.
    pub(crate) field: Field,
}

/// Downscaled scalar field. Cell `(x, y)` covers `step` source pixels.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Field {
    pub w: usize,
    pub h: usize,
    pub step: f32,
    pub lum: Vec<f32>,
    /// Edge direction per cell, from a smoothed structure tensor.
    pub dir: Vec<Point>,
}

impl Field {
    pub fn to_source(&self, x: f32, y: f32) -> Point {
        [(x + 0.5) * self.step, (y + 0.5) * self.step]
    }
    pub fn cell(&self, p: Point) -> usize {
        let x = ((p[0] / self.step) as usize).min(self.w - 1);
        let y = ((p[1] / self.step) as usize).min(self.h - 1);
        y * self.w + x
    }
}

fn downscale_luma(img: &Image, factor: u32) -> (usize, usize, Vec<f32>) {
    let w = (img.width / factor).max(1) as usize;
    let h = (img.height / factor).max(1) as usize;
    let mut sum = vec![0u32; w * h];
    let mut count = vec![0u32; w * h];
    let f = factor as usize;
    for (y, row) in img.data.chunks_exact(img.width as usize * 4).enumerate() {
        let oy = (y / f).min(h - 1) * w;
        for (x, px) in row.as_chunks::<4>().0.iter().enumerate() {
            // Transparent pixels read as black.
            let l = (54 * px[0] as u32 + 183 * px[1] as u32 + 19 * px[2] as u32) >> 8;
            let i = oy + (x / f).min(w - 1);
            sum[i] += l * px[3] as u32 / 255;
            count[i] += 1;
        }
    }
    let out = sum
        .iter()
        .zip(&count)
        .map(|(&s, &c)| s as f32 / (c.max(1) as f32 * 255.0));
    (w, h, out.collect())
}

fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 {
        return src.to_vec();
    }
    let pass = |src: &[f32], len: usize, lines: usize, step: usize, stride: usize| {
        let mut out = vec![0.0; src.len()];
        for line in 0..lines {
            let at = |i: isize| src[line * stride + (i.clamp(0, len as isize - 1) as usize) * step];
            let r = r as isize;
            let mut acc: f32 = (-r..=r).map(at).sum();
            for i in 0..len {
                out[line * stride + i * step] = acc / (2 * r + 1) as f32;
                acc += at(i as isize + r + 1) - at(i as isize - r);
            }
        }
        out
    };
    let horizontal = pass(src, w, h, 1, w);
    pass(&horizontal, h, w, w, 1)
}

fn sobel(l: &[f32], w: usize, h: usize) -> (Vec<f32>, Vec<f32>) {
    let mut gx = vec![0.0; w * h];
    let mut gy = vec![0.0; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let i = y * w + x;
            let (a, b, c) = (l[i - w - 1], l[i - w], l[i - w + 1]);
            let (d, f) = (l[i - 1], l[i + 1]);
            let (g, hh, k) = (l[i + w - 1], l[i + w], l[i + w + 1]);
            gx[i] = (c + 2.0 * f + k) - (a + 2.0 * d + g);
            gy[i] = (g + 2.0 * hh + k) - (a + 2.0 * b + c);
        }
    }
    (gx, gy)
}

/// Keep only gradient maxima across the edge direction.
fn suppress(mag: &[f32], gx: &[f32], gy: &[f32], w: usize, h: usize, threshold: f32) -> Vec<bool> {
    let mut keep = vec![false; w * h];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let i = y * w + x;
            let m = mag[i];
            if m <= threshold {
                continue;
            }
            let (ax, ay) = (gx[i].abs(), gy[i].abs());
            let off = if ay <= ax * 0.4142 {
                1
            } else if ax <= ay * 0.4142 {
                w
            } else if gx[i] * gy[i] > 0.0 {
                w + 1
            } else {
                w - 1
            };
            // `>=` on one side only, so a two-pixel plateau keeps one pixel.
            keep[i] = m >= mag[i - off] && m > mag[i + off];
        }
    }
    keep
}

/// Walk 8-connected edge pixels, giving each a `(run, position)` pair.
fn trace_chains(edges: &[bool], w: usize, h: usize) -> Vec<(u32, u32)> {
    const N: [(isize, isize); 8] = [
        (1, 0),
        (0, 1),
        (-1, 0),
        (0, -1),
        (1, 1),
        (-1, 1),
        (-1, -1),
        (1, -1),
    ];
    let mut ids = vec![(u32::MAX, 0); w * h];
    let neighbour = |ids: &[(u32, u32)], i: usize| {
        let (x, y) = ((i % w) as isize, (i / w) as isize);
        N.iter().find_map(|&(dx, dy)| {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w as isize || ny >= h as isize {
                return None;
            }
            let j = ny as usize * w + nx as usize;
            (edges[j] && ids[j].0 == u32::MAX).then_some(j)
        })
    };
    let mut chain = 0;
    // First start runs at endpoints so open contours are walked end to end,
    // then sweep up the closed loops and leftover branches.
    for endpoints_only in [true, false] {
        for start in 0..w * h {
            if !edges[start] || ids[start].0 != u32::MAX {
                continue;
            }
            if endpoints_only {
                let (x, y) = ((start % w) as isize, (start / w) as isize);
                let degree = N
                    .iter()
                    .filter(|&&(dx, dy)| {
                        let (nx, ny) = (x + dx, y + dy);
                        nx >= 0
                            && ny >= 0
                            && nx < w as isize
                            && ny < h as isize
                            && edges[ny as usize * w + nx as usize]
                    })
                    .count();
                if degree != 1 {
                    continue;
                }
            }
            let mut i = start;
            let mut order = 0;
            loop {
                ids[i] = (chain, order);
                order += 1;
                match neighbour(&ids, i) {
                    Some(j) => i = j,
                    None => break,
                }
            }
            chain += 1;
        }
    }
    ids
}

/// Coarse luminance and edge-direction field.
fn build_field(lum: &[f32], w: usize, h: usize, factor: u32) -> Field {
    let shrink = (w.max(h) as f32 / 480.0).ceil().max(1.0) as usize;
    let (fw, fh) = ((w / shrink).max(1), (h / shrink).max(1));
    let mut out = vec![0.0; fw * fh];
    for y in 0..fh {
        for x in 0..fw {
            let mut s = 0.0;
            let mut n = 0.0;
            for yy in y * shrink..((y + 1) * shrink).min(h) {
                for xx in x * shrink..((x + 1) * shrink).min(w) {
                    s += lum[yy * w + xx];
                    n += 1.0;
                }
            }
            out[y * fw + x] = s / f32::max(n, 1.0);
        }
    }
    let (gx, gy) = sobel(&out, fw, fh);
    let r = 4;
    let product = |a: &[f32], b: &[f32]| -> Vec<f32> {
        box_blur(
            &a.iter().zip(b).map(|(a, b)| a * b).collect::<Vec<_>>(),
            fw,
            fh,
            r,
        )
    };
    let (xx, yy, xy) = (product(&gx, &gx), product(&gy, &gy), product(&gx, &gy));
    let dir = (0..fw * fh)
        .map(|i| {
            // Dominant gradient angle, turned a quarter to run along the edge.
            let a = 0.5 * (2.0 * xy[i]).atan2(xx[i] - yy[i]) + std::f32::consts::FRAC_PI_2;
            [a.cos(), a.sin()]
        })
        .collect();
    Field {
        w: fw,
        h: fh,
        step: (factor as usize * shrink) as f32,
        lum: out,
        dir,
    }
}

/// Detect contours and pick points. Deterministic for a given image and settings.
pub fn analyze(img: &Image, settings: &GeomSettings) -> Analysis {
    let a = &settings.analysis;
    let (width, height) = (img.width, img.height);
    let center = [width as f32 / 2.0, height as f32 / 2.0];
    let long = width.max(height);
    if width == 0 || height == 0 {
        let field = Field {
            w: 1,
            h: 1,
            step: 1.0,
            lum: vec![0.0],
            dir: vec![[1.0, 0.0]],
        };
        return Analysis {
            width,
            height,
            points: Vec::new(),
            center,
            field,
        };
    }
    let factor = long.div_ceil(a.max_edge.max(64)).max(1);
    let (w, h, raw) = downscale_luma(img, factor);
    let lum = box_blur(&raw, w, h, a.blur.min(16) as usize);
    let (gx, gy) = sobel(&lum, w, h);
    let mag: Vec<f32> = gx
        .iter()
        .zip(&gy)
        .map(|(x, y)| (x * x + y * y).sqrt())
        .collect();
    let max = mag.iter().fold(0.0f32, |m, &v| m.max(v));
    let field = build_field(&lum, w, h, factor);
    // A flat image has no edges; the floor stops rounding noise counting as one.
    let threshold = (a.edge_threshold.clamp(0.0, 1.0) * max).max(0.02);
    let edges = suppress(&mag, &gx, &gy, w, h, threshold);
    let chains = trace_chains(&edges, w, h);

    let mut candidates: Vec<(f32, usize)> = (0..w * h)
        .filter(|&i| edges[i])
        // Seeded jitter varies which of several near-equal pixels wins.
        .map(|i| {
            (
                mag[i] * (0.85 + 0.3 * hash01(settings.seed, i as u64, 1)),
                i,
            )
        })
        .collect();
    candidates.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));

    let unit = long as f32 / 1000.0;
    let spacing = (a.min_spacing.max(1.0) * unit).max(1.0);
    let budget =
        (a.node_density.clamp(0.0, 1.0) * a.max_points.min(20_000) as f32).round() as usize;
    let mut grid = SpatialGrid::new(width as f32, height as f32, spacing);
    let mut picked: Vec<(f32, usize, Point)> = Vec::new();
    for &(_, i) in &candidates {
        if picked.len() >= budget {
            break;
        }
        let pos = [
            (((i % w) as f32 + 0.5) * factor as f32).min(width as f32),
            (((i / w) as f32 + 0.5) * factor as f32).min(height as f32),
        ];
        let mut free = true;
        grid.visit(pos, spacing, |j| {
            let q = picked[j].2;
            free &= (q[0] - pos[0]).hypot(q[1] - pos[1]) >= spacing;
        });
        if free {
            grid.insert(pos, picked.len());
            picked.push((mag[i], i, pos));
        }
    }
    picked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let n = picked.len();
    let points: Vec<ContourPoint> = picked
        .iter()
        .enumerate()
        .map(|(rank, &(m, i, pos))| {
            let inv = 1.0 / m.max(1e-6);
            ContourPoint {
                pos,
                strength: 1.0 - rank as f32 / n as f32,
                tangent: [-gy[i] * inv, gx[i] * inv],
                chain: chains[i].0,
                order: chains[i].1,
            }
        })
        .collect();

    let mut sum = [0.0f32; 3];
    for p in &points {
        sum[0] += p.pos[0] * p.strength;
        sum[1] += p.pos[1] * p.strength;
        sum[2] += p.strength;
    }
    let center = if sum[2] > 0.0 {
        [sum[0] / sum[2], sum[1] / sum[2]]
    } else {
        center
    };
    Analysis {
        width,
        height,
        points,
        center,
        field,
    }
}
