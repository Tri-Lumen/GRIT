//! Pixel conversions from straight RGBA8. No scaling here ever smooths.

#![cfg_attr(not(test), allow(dead_code))] // each platform uses its own subset

use crate::{Error, Result};
use grit_types::Image;

/// Makes `buf` exactly `len` bytes, reporting rather than aborting on exhaustion.
pub fn refill(buf: &mut Vec<u8>, len: usize) -> Result<&mut [u8]> {
    buf.clear();
    buf.try_reserve(len).map_err(|_| Error::Backend(format!("out of memory for {len} bytes")))?;
    buf.resize(len, 0);
    Ok(buf)
}

/// RGBA to BGRA, optionally bottom row first. `out` must be as long as the data.
pub fn bgra(img: &Image, flip: bool, out: &mut [u8]) {
    let row = img.width as usize * 4;
    for (y, dst) in out.chunks_exact_mut(row).enumerate() {
        let sy = if flip { img.height as usize - 1 - y } else { y };
        let src = img.data[sy * row..][..row].as_chunks::<4>().0;
        for (d, &[r, g, b, a]) in dst.as_chunks_mut::<4>().0.iter_mut().zip(src) {
            *d = [b, g, r, a];
        }
    }
}

/// Where the source lands inside a `dw` x `dh` frame: `(x, y, width, height)`.
/// Whole-number upscale when it fits, aspect-preserving nearest downscale when
/// it does not, centred either way.
pub fn fit(sw: u32, sh: u32, dw: u32, dh: u32) -> (u32, u32, u32, u32) {
    let k = (dw / sw).min(dh / sh);
    let (w, h) = if k >= 1 {
        (sw * k, sh * k)
    } else if dw as u64 * sh as u64 <= dh as u64 * sw as u64 {
        (dw, ((sh as u64 * dw as u64 / sw as u64) as u32).max(1))
    } else {
        (((sw as u64 * dh as u64 / sh as u64) as u32).max(1), dh)
    };
    ((dw - w) / 2, (dh - h) / 2, w, h)
}

/// Writes `img` into a YUYV (BT.601, limited range) frame of `dw` x `dh` with
/// `stride` bytes per row, fitted as [`fit`] describes on black. `dw` must be
/// even, `stride >= dw * 2` and `out.len() >= stride * dh`.
pub fn yuyv(img: &Image, dw: u32, dh: u32, stride: usize, out: &mut [u8]) {
    let (ox, oy, w, h) = fit(img.width, img.height, dw, dh);
    let sample = |x: u32, y: u32| -> [i32; 3] {
        if x < ox || y < oy || x - ox >= w || y - oy >= h {
            return [0; 3];
        }
        let sx = ((x - ox) as u64 * img.width as u64 / w as u64) as u32;
        let sy = ((y - oy) as u64 * img.height as u64 / h as u64) as u32;
        let [r, g, b, a] = img.get(sx, sy);
        [r, g, b].map(|c| (c as u32 * a as u32 / 255) as i32)
    };
    let luma = |[r, g, b]: [i32; 3]| (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
    for (y, row) in out.chunks_exact_mut(stride).take(dh as usize).enumerate() {
        for (pair, d) in row[..dw as usize * 2].as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = pair as u32 * 2;
            let (a, b) = (sample(x, y as u32), sample(x + 1, y as u32));
            let [r, g, bl] = [0, 1, 2].map(|i| (a[i] + b[i] + 1) / 2);
            let u = ((-38 * r - 74 * g + 112 * bl + 128) >> 8) + 128;
            let v = ((112 * r - 94 * g - 18 * bl + 128) >> 8) + 128;
            *d = [luma(a), u as u8, luma(b), v as u8];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_rows() -> Image {
        Image { width: 1, height: 2, data: vec![1, 2, 3, 4, 5, 6, 7, 8] }
    }

    #[test]
    fn bgra_swaps_and_flips() {
        let mut out = [0; 8];
        bgra(&two_rows(), false, &mut out);
        assert_eq!(out, [3, 2, 1, 4, 7, 6, 5, 8]);
        bgra(&two_rows(), true, &mut out);
        assert_eq!(out, [7, 6, 5, 8, 3, 2, 1, 4]);
    }

    #[test]
    fn fit_stays_inside_and_scales_by_whole_numbers() {
        assert_eq!(fit(10, 10, 10, 10), (0, 0, 10, 10));
        assert_eq!(fit(10, 10, 35, 20), (7, 0, 20, 20));
        assert_eq!(fit(100, 50, 10, 10), (0, 2, 10, 5));
        for (sw, sh, dw, dh) in [(1, 16384, 48, 32), (16384, 1, 2, 2), (641, 479, 640, 480)] {
            let (x, y, w, h) = fit(sw, sh, dw, dh);
            assert!(w >= 1 && h >= 1 && x + w <= dw && y + h <= dh);
        }
    }

    #[test]
    fn yuyv_known_colours() {
        let mut out = [0; 4];
        for (rgb, want) in
            [([0, 0, 0], [16, 128, 16, 128]), ([255, 255, 255], [235, 128, 235, 128]), ([255, 0, 0], [82, 90, 82, 240])]
        {
            yuyv(&Image::filled(2, 1, [rgb[0], rgb[1], rgb[2], 255]), 2, 1, 4, &mut out);
            assert_eq!(out, want);
        }
        yuyv(&Image::filled(2, 1, [255, 255, 255, 0]), 2, 1, 4, &mut out);
        assert_eq!(out, [16, 128, 16, 128]);
    }

    #[test]
    fn yuyv_pads_with_black_and_respects_stride() {
        let mut out = [7; 2 * 10];
        yuyv(&Image::filled(1, 1, [255; 4]), 4, 1, 10, &mut out[..10]);
        let (x, ..) = fit(1, 1, 4, 1);
        assert_eq!(x, 1);
        assert_eq!([out[0], out[2], out[4], out[6]], [16, 235, 16, 16]);
        assert_eq!(&out[8..], &[7; 12]);
    }
}
