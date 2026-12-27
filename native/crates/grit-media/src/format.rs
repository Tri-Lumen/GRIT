use grit_types::{Image, Rgba};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputPreset {
    /// 4:5, 1080x1350
    Portrait,
    /// 9:16, 1080x1920
    Story,
    /// 1:1, 1080x1080
    Square,
    /// 16:9, 1920x1080
    Wide,
    /// 16:9, 3840x2160
    Uhd4k,
}

impl OutputPreset {
    pub const ALL: [OutputPreset; 5] = [Self::Portrait, Self::Story, Self::Square, Self::Wide, Self::Uhd4k];

    pub fn size(self) -> (u32, u32) {
        match self {
            Self::Portrait => (1080, 1350),
            Self::Story => (1080, 1920),
            Self::Square => (1080, 1080),
            Self::Wide => (1920, 1080),
            Self::Uhd4k => (3840, 2160),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Portrait => "Portrait 4:5",
            Self::Story => "Story 9:16",
            Self::Square => "Square 1:1",
            Self::Wide => "Wide 16:9",
            Self::Uhd4k => "4K 16:9",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitMode {
    /// Whole image visible, bars filled with `background`.
    Contain { background: Rgba },
    /// Target filled, overflow cropped from the centre.
    Cover,
    Stretch,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resample {
    /// For dithered or pixel art; the default.
    #[default]
    Nearest,
    /// Area-aware triangle filter, for photographic sources.
    Smooth,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The source region to take and the destination region to fill.
pub fn fit_rect(src: (u32, u32), dst: (u32, u32), mode: FitMode) -> (Rect, Rect) {
    let full = |(w, h): (u32, u32)| Rect { x: 0, y: 0, w, h };
    let (sw, sh, dw, dh) = (src.0 as u64, src.1 as u64, dst.0 as u64, dst.1 as u64);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return (full(src), full(dst));
    }
    let div = |a: u64, b: u64, max: u64| ((a + b / 2) / b).clamp(1, max) as u32;
    let centred = |w: u32, h: u32, of: (u32, u32)| Rect { x: (of.0 - w) / 2, y: (of.1 - h) / 2, w, h };
    let wider = sw * dh > dw * sh;
    match mode {
        FitMode::Stretch => (full(src), full(dst)),
        FitMode::Contain { .. } => {
            let (w, h) = if wider { (dst.0, div(dw * sh, sw, dh)) } else { (div(dh * sw, sh, dw), dst.1) };
            (full(src), centred(w, h, dst))
        }
        FitMode::Cover => {
            let (w, h) = if wider { (div(sh * dw, dh, sw), src.1) } else { (src.0, div(sw * dh, dw, sh)) };
            (centred(w, h, src), full(dst))
        }
    }
}

/// Place `img` on a `width` x `height` canvas.
pub fn fit(img: &Image, width: u32, height: u32, mode: FitMode, resample: Resample) -> Image {
    let background = match mode {
        FitMode::Contain { background } => background,
        _ => [0, 0, 0, 255],
    };
    let mut out = Image::filled(width, height, background);
    if img.width == 0 || img.height == 0 || width == 0 || height == 0 {
        return out;
    }
    let (s, d) = fit_rect((img.width, img.height), (width, height), mode);
    match resample {
        Resample::Nearest => {
            for y in 0..d.h {
                let sy = s.y + ((2 * y as u64 + 1) * s.h as u64 / (2 * d.h as u64)) as u32;
                for x in 0..d.w {
                    let sx = s.x + ((2 * x as u64 + 1) * s.w as u64 / (2 * d.w as u64)) as u32;
                    out.put(d.x + x, d.y + y, img.get(sx, sy));
                }
            }
        }
        Resample::Smooth => {
            let xs = weights(s.x, s.w, d.w);
            let ys = weights(s.y, s.h, d.h);
            for (y, (y0, wy)) in ys.iter().enumerate() {
                for (x, (x0, wx)) in xs.iter().enumerate() {
                    let mut sum = [0.0f32; 4];
                    for (j, &b) in wy.iter().enumerate() {
                        for (i, &a) in wx.iter().enumerate() {
                            let p = img.get(x0 + i as u32, y0 + j as u32);
                            // Average in premultiplied space so clear pixels add no colour.
                            let pa = a * b * p[3] as f32;
                            for c in 0..3 {
                                sum[c] += p[c] as f32 * pa;
                            }
                            sum[3] += pa;
                        }
                    }
                    let mut px = [0u8; 4];
                    if sum[3] > 0.0 {
                        for c in 0..3 {
                            px[c] = (sum[c] / sum[3]).round().min(255.0) as u8;
                        }
                        px[3] = sum[3].round().min(255.0) as u8;
                    }
                    out.put(d.x + x as u32, d.y + y as u32, px);
                }
            }
        }
    }
    out
}

/// Per destination pixel: first source index and normalised weights.
fn weights(start: u32, src: u32, dst: u32) -> Vec<(u32, Vec<f32>)> {
    let scale = src as f32 / dst as f32;
    let radius = scale.max(1.0);
    (0..dst)
        .map(|i| {
            let c = (i as f32 + 0.5) * scale - 0.5;
            let lo = ((c - radius).floor() as i64).max(0) as u32;
            let hi = ((c + radius).ceil() as i64).clamp(0, src as i64 - 1) as u32;
            let mut w: Vec<f32> = (lo..=hi).map(|k| (1.0 - (k as f32 - c).abs() / radius).max(0.0)).collect();
            let total: f32 = w.iter().sum();
            w.iter_mut().for_each(|v| *v /= total);
            (start + lo, w)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects() {
        let bars = FitMode::Contain { background: [0; 4] };
        assert_eq!(fit_rect((1920, 1080), (1080, 1080), bars).1, Rect { x: 0, y: 236, w: 1080, h: 608 });
        assert_eq!(fit_rect((1920, 1080), (1080, 1080), FitMode::Cover).0, Rect { x: 420, y: 0, w: 1080, h: 1080 });
        for p in OutputPreset::ALL {
            let (s, d) = fit_rect((333, 777), p.size(), FitMode::Cover);
            assert!(s.x + s.w <= 333 && s.y + s.h <= 777);
            assert_eq!((d.w, d.h), p.size());
        }
    }

    #[test]
    fn nearest_adds_no_colours_and_smooth_averages() {
        let mut img = Image::filled(2, 2, [0, 0, 0, 255]);
        img.put(1, 0, [255, 255, 255, 255]);
        img.put(0, 1, [255, 255, 255, 255]);
        let up = fit(&img, 7, 7, FitMode::Cover, Resample::Nearest);
        assert!(up.data.chunks(4).all(|p| p[0] == 0 || p[0] == 255));
        let down = fit(&img, 1, 1, FitMode::Stretch, Resample::Smooth);
        assert!((down.get(0, 0)[0] as i32 - 128).abs() <= 1);
        let flat = fit(&Image::filled(31, 17, [9, 99, 199, 255]), 100, 5, FitMode::Stretch, Resample::Smooth);
        assert!(flat.data.chunks(4).all(|p| p == [9, 99, 199, 255]));
    }
}
