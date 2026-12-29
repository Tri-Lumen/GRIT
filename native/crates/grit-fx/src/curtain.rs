//! Spectral curtain: colour at strong contours is dragged vertically.

use crate::util::{gradient, luma, mix, rand, unit};
use grit_types::Image;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CurtainDirection {
    #[default]
    Down,
    Up,
    Both,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CurtainSettings {
    pub enabled: bool,
    pub direction: CurtainDirection,
    /// Share of columns that carry a curtain, 0..=1.
    pub density: f32,
    /// Longest streak as a share of image height, 0..=1. Streaks breathe with time.
    pub length: f32,
    /// Gradient magnitude a contour needs to start a streak, 0..=1.
    pub threshold: f32,
    pub opacity: f32,
}

impl Default for CurtainSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            direction: CurtainDirection::Down,
            density: 0.6,
            length: 0.25,
            threshold: 0.18,
            opacity: 0.85,
        }
    }
}

pub(crate) fn apply(img: &mut Image, src: &Image, s: &CurtainSettings, seed: u64, time: f32) {
    let opacity = unit(s.opacity);
    let density = unit(s.density);
    let length = unit(s.length);
    if opacity <= 0.0 || density <= 0.0 || length <= 0.0 {
        return;
    }
    let (w, h) = (src.width as usize, src.height as usize);
    // Column-major luma, so each column is read contiguously.
    let mut lum = vec![0.0f32; w * h];
    lum.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        for (y, l) in col.iter_mut().enumerate() {
            *l = luma(&src.data[(y * w + x) * 4..]);
        }
    });
    let threshold = unit(s.threshold).max(0.01);
    let (down, up) = (
        s.direction != CurtainDirection::Up,
        s.direction != CurtainDirection::Down,
    );
    // Streak layer, stored column by column so columns can run in parallel.
    let mut layer = vec![[0u8; 4]; w * h];
    layer.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        if rand(seed ^ 0x6375_7274, x as u64, 0) >= density {
            return;
        }
        let phase = rand(seed, x as u64, 1) * std::f32::consts::TAU;
        let reach = length
            * h as f32
            * (0.35 + 0.65 * rand(seed, x as u64, 2))
            * (0.8 + 0.2 * (time * 1.7 + phase).sin());
        let reach = reach.max(1.0);
        let mut pass = |ys: &mut dyn Iterator<Item = usize>| {
            let (mut colour, mut left) = ([0u8; 3], 0.0f32);
            // The colour is taken from just before the contour, so that it is
            // carried across onto the other side.
            let (mut before, mut on_edge) = (None, false);
            for y in ys {
                if left > 0.0 {
                    let a = (left / reach * 255.0) as u8;
                    if a > col[y][3] {
                        col[y] = [colour[0], colour[1], colour[2], a];
                    }
                    left -= 1.0;
                }
                // Transposed plane: rows and columns swap in the lookup.
                let edge = gradient(&lum, h, w, y, x) >= threshold;
                if edge && !on_edge {
                    let p = &src.data[(before.unwrap_or(y) * w + x) * 4..][..4];
                    if p[3] > 0 {
                        colour = [p[0], p[1], p[2]];
                        left = reach;
                    }
                }
                on_edge = edge;
                before = Some(y);
            }
        };
        if down {
            pass(&mut (0..h));
        }
        if up {
            pass(&mut (0..h).rev());
        }
    });
    img.data.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = layer[x * h + y];
            if c[3] > 0 {
                let a = c[3] as f32 / 255.0 * opacity;
                for k in 0..3 {
                    px[k] = mix(px[k], c[k], a);
                }
                px[3] = mix(px[3], 255, a);
            }
        }
    });
}
