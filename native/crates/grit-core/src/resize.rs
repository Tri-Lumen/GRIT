//! Resampling: the smoothed downscale to grid, and nearest-neighbour upscale.

use grit_types::Image;
use rayon::prelude::*;

/// Source taps (index, weight) for each destination coordinate. Shrinking is an
/// area average; enlarging is bilinear; equal sizes are the identity.
fn taps(src: usize, dst: usize) -> Vec<Vec<(usize, f64)>> {
    let scale = src as f64 / dst as f64;
    (0..dst)
        .map(|d| {
            if src >= dst {
                let (a, b) = (d as f64 * scale, (d + 1) as f64 * scale);
                (a.floor() as usize..(b.ceil() as usize).min(src))
                    .map(|i| (i, (b.min((i + 1) as f64) - a.max(i as f64)) / scale))
                    .collect()
            } else {
                let c = ((d as f64 + 0.5) * scale - 0.5).clamp(0.0, (src - 1) as f64);
                let i = c.floor() as usize;
                let f = c - i as f64;
                vec![(i, 1.0 - f), ((i + 1).min(src - 1), f)]
            }
        })
        .collect()
}

/// Smoothed resize, filtering in premultiplied alpha.
///
/// This stands in for the browser's `drawImage` with high-quality smoothing,
/// whose filter is implementation-defined and so cannot be reproduced exactly.
pub fn resize(src: &Image, width: u32, height: u32) -> Image {
    if (src.width, src.height) == (width, height) {
        return src.clone();
    }
    let mut out = Image::new(width, height);
    if src.width == 0 || src.height == 0 || width == 0 || height == 0 {
        return out;
    }
    let xs = taps(src.width as usize, width as usize);
    let ys = taps(src.height as usize, height as usize);
    let sw = src.width as usize;
    out.data
        .par_chunks_mut(width as usize * 4)
        .zip(ys.par_iter())
        .for_each(|(row, yt)| {
            for (px, xt) in row.chunks_exact_mut(4).zip(&xs) {
                let mut acc = [0.0f64; 4];
                for &(sy, wy) in yt {
                    for &(sx, wx) in xt {
                        let p = &src.data[(sy * sw + sx) * 4..][..4];
                        let a = f64::from(p[3]) * wx * wy;
                        for c in 0..3 {
                            acc[c] += f64::from(p[c]) * a;
                        }
                        acc[3] += a;
                    }
                }
                if acc[3] > 0.0 {
                    for c in 0..3 {
                        px[c] = (acc[c] / acc[3]).round() as u8;
                    }
                }
                px[3] = acc[3].round() as u8;
            }
        });
    out
}

/// Integer nearest-neighbour upscale. A factor of 0 is treated as 1.
pub fn upscale_nearest(img: &Image, factor: u32) -> Image {
    let f = factor.max(1);
    if f == 1 || img.width == 0 || img.height == 0 {
        return img.clone();
    }
    let mut out = Image::new(img.width * f, img.height * f);
    let (sw, f) = (img.width as usize * 4, f as usize);
    out.data
        .par_chunks_mut(sw * f * f)
        .zip(img.data.par_chunks(sw))
        .for_each(|(block, src)| {
            let (first, rest) = block.split_at_mut(sw * f);
            for (dst, p) in first.chunks_exact_mut(4 * f).zip(src.chunks_exact(4)) {
                for q in dst.chunks_exact_mut(4) {
                    q.copy_from_slice(p);
                }
            }
            for row in rest.chunks_exact_mut(sw * f) {
                row.copy_from_slice(first);
            }
        });
    out
}
