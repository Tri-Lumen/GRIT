use grit_types::Image;

pub fn well_formed(img: &Image) -> bool {
    img.data.len() == img.width as usize * img.height as usize * 4
}

/// Clamp to 0..=1, mapping NaN to 0.
#[inline]
pub fn unit(v: f32) -> f32 {
    if v > 0.0 {
        v.min(1.0)
    } else {
        0.0
    }
}

/// Rec. 601 luma, 0..=1.
#[inline]
pub fn luma(p: &[u8]) -> f32 {
    (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0
}

#[inline]
pub fn mix(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t + 0.5) as u8
}

#[inline]
pub fn mix_rgb(dst: &mut [u8], rgb: [u8; 3], t: f32) {
    for c in 0..3 {
        dst[c] = mix(dst[c], rgb[c], t);
    }
}

/// SplitMix64 finaliser over a seed and two coordinates.
#[inline]
pub fn hash(seed: u64, a: u64, b: u64) -> u64 {
    let mut z = seed
        .wrapping_add(a.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(b.wrapping_mul(0xD1B5_4A32_D192_ED03))
        .wrapping_add(0x632B_E59B_D9B4_E019);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Uniform 0..1 from [`hash`].
#[inline]
pub fn rand(seed: u64, a: u64, b: u64) -> f32 {
    (hash(seed, a, b) >> 40) as f32 / (1u64 << 24) as f32
}

/// Luma plane of an image, row-major.
pub fn luma_plane(img: &Image) -> Vec<f32> {
    use rayon::prelude::*;
    img.data.par_chunks_exact(4).map(luma).collect()
}

/// Central-difference gradient magnitude, roughly 0..=1.
#[inline]
pub fn gradient(l: &[f32], w: usize, h: usize, x: usize, y: usize) -> f32 {
    let gx = l[y * w + (x + 1).min(w - 1)] - l[y * w + x.saturating_sub(1)];
    let gy = l[(y + 1).min(h - 1) * w + x] - l[y.saturating_sub(1) * w + x];
    (gx * gx + gy * gy).sqrt().min(1.0)
}
