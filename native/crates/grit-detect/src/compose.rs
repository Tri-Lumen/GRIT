//! Pure mask composition. A mask is one byte per pixel, 255 = subject. A mask
//! whose length does not match the image leaves the image unchanged.

use grit_types::Image;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskMode {
    /// Keep the subject, make the background transparent.
    ObjectOnly,
    /// Keep the background, cut the subject out.
    BackgroundOnly,
    /// Darken and desaturate the background, both 0..=1.
    Emphasise { dim: f32, desaturate: f32 },
}

fn fits(img: &Image, mask: &[u8]) -> bool {
    mask.len() * 4 == img.data.len()
}

fn mix(a: u8, b: u8, t: u8) -> u8 {
    ((a as u32 * (255 - t as u32) + b as u32 * t as u32 + 127) / 255) as u8
}

pub fn mask_image(img: &Image, mask: &[u8], mode: MaskMode) -> Image {
    let mut out = img.clone();
    if !fits(img, mask) {
        return out;
    }
    for (p, &m) in out.data.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
        match mode {
            MaskMode::ObjectOnly => p[3] = mix(0, p[3], m),
            MaskMode::BackgroundOnly => p[3] = mix(p[3], 0, m),
            MaskMode::Emphasise { dim, desaturate } => {
                let luma = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                let (ds, k) = (desaturate.clamp(0.0, 1.0), 1.0 - dim.clamp(0.0, 1.0));
                for c in p.iter_mut().take(3) {
                    let bg = ((*c as f32 + (luma - *c as f32) * ds) * k).round() as u8;
                    *c = mix(bg, *c, m);
                }
            }
        }
    }
    out
}

/// Subject pixels from `original`, everything else from `processed`: run an
/// effect over the whole frame without touching the subject. Swap the
/// arguments to apply the effect to the subject only.
pub fn protect(original: &Image, processed: &Image, mask: &[u8]) -> Image {
    let mut out = processed.clone();
    if !fits(processed, mask) || original.data.len() != processed.data.len() {
        return out;
    }
    for ((p, o), &m) in out
        .data
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(original.data.as_chunks::<4>().0)
        .zip(mask)
    {
        for c in 0..4 {
            p[c] = mix(p[c], o[c], m);
        }
    }
    out
}

/// Average colour in `block`-sized squares, inside the mask only.
pub fn pixel_blocks(img: &mut Image, mask: &[u8], block: u32) {
    if !fits(img, mask) || block < 2 {
        return;
    }
    for y0 in (0..img.height).step_by(block as usize) {
        for x0 in (0..img.width).step_by(block as usize) {
            let (x1, y1) = (img.width.min(x0 + block), img.height.min(y0 + block));
            let mut sum = [0u64; 4];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (s, v) in sum.iter_mut().zip(img.get(x, y)) {
                        *s += v as u64;
                    }
                }
            }
            let n = ((x1 - x0) * (y1 - y0)) as u64;
            let avg = sum.map(|s| ((s + n / 2) / n) as u8);
            for y in y0..y1 {
                for x in x0..x1 {
                    let m = mask[(y * img.width + x) as usize];
                    let p = img.get(x, y);
                    img.put(x, y, std::array::from_fn(|c| mix(p[c], avg[c], m)));
                }
            }
        }
    }
}

/// Glass-tile refraction inside the mask: each `cell`-sized tile shows its
/// neighbourhood magnified or shrunk about its centre. `strength` 0 is a no-op,
/// positive bulges, negative pinches.
pub fn refraction(img: &mut Image, mask: &[u8], strength: f32, cell: u32) {
    if !fits(img, mask) || cell < 2 || strength == 0.0 {
        return;
    }
    let src = img.clone();
    let c = cell as f32;
    for y in 0..img.height {
        for x in 0..img.width {
            let m = mask[(y * img.width + x) as usize];
            if m == 0 {
                continue;
            }
            let cx = (x / cell) as f32 * c + (c - 1.0) / 2.0;
            let cy = (y / cell) as f32 * c + (c - 1.0) / 2.0;
            let (dx, dy) = (x as f32 - cx, y as f32 - cy);
            let r2 = (dx * dx + dy * dy) / (c * c / 2.0);
            let k = 1.0 - strength * (1.0 - r2);
            let sx = (cx + dx * k).round().clamp(0.0, (img.width - 1) as f32) as u32;
            let sy = (cy + dy * k).round().clamp(0.0, (img.height - 1) as f32) as u32;
            let (p, q) = (src.get(x, y), src.get(sx, sy));
            img.put(x, y, std::array::from_fn(|i| mix(p[i], q[i], m)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> Image {
        let mut i = Image::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                i.put(x, y, [(x * 30) as u8, (y * 30) as u8, 90, 255]);
            }
        }
        i
    }

    fn left_half() -> Vec<u8> {
        (0..64).map(|i| if i % 8 < 4 { 255 } else { 0 }).collect()
    }

    #[test]
    fn modes_respect_mask() {
        let (img, m) = (gradient(), left_half());
        let only = mask_image(&img, &m, MaskMode::ObjectOnly);
        assert_eq!((only.get(0, 0)[3], only.get(7, 0)[3]), (255, 0));
        let bg = mask_image(&img, &m, MaskMode::BackgroundOnly);
        assert_eq!((bg.get(0, 0)[3], bg.get(7, 0)[3]), (0, 255));
        let e = mask_image(
            &img,
            &m,
            MaskMode::Emphasise {
                dim: 1.0,
                desaturate: 0.0,
            },
        );
        assert_eq!(e.get(1, 1), img.get(1, 1));
        assert_eq!(e.get(6, 1), [0, 0, 0, 255]);
        assert_eq!(mask_image(&img, &[0; 3], MaskMode::ObjectOnly), img);
    }

    #[test]
    fn protect_keeps_subject() {
        let (img, m) = (gradient(), left_half());
        let out = protect(&img, &Image::filled(8, 8, [1, 2, 3, 255]), &m);
        assert_eq!(out.get(2, 2), img.get(2, 2));
        assert_eq!(out.get(6, 2), [1, 2, 3, 255]);
    }

    #[test]
    fn blocks_and_refraction_stay_inside_mask() {
        let (img, m) = (gradient(), left_half());
        let mut a = img.clone();
        pixel_blocks(&mut a, &m, 4);
        assert_eq!(a.get(0, 0), a.get(3, 3));
        assert_eq!(a.get(5, 5), img.get(5, 5));
        let mut b = img.clone();
        refraction(&mut b, &m, 0.8, 4);
        assert_ne!(b, img);
        assert!((0..8).all(|y| (4..8).all(|x| b.get(x, y) == img.get(x, y))));
        let mut c = img.clone();
        refraction(&mut c, &m, 0.0, 4);
        assert_eq!(c, img);
    }
}
