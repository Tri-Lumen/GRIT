use crate::palette::Palette;
use crate::util::{hash, luma, mix, unit};
use grit_types::Image;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SourceTreatment {
    #[default]
    Original,
    /// Source mixed with its palette-mapped tone (ink, accent, paper).
    Hybrid,
    /// Tone mapped straight from ink (dark) to paper (light).
    Duotone,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SourceSettings {
    pub treatment: SourceTreatment,
    pub palette: Palette,
    /// Palette share in `Hybrid`, 0..=1.
    pub hybrid_mix: f32,
    /// Opacity of the source over `paper`, 0..=1. Below 1 the covered pixels
    /// become more opaque; at 1 alpha is left alone.
    pub opacity: f32,
    pub paper: [u8; 3],
}

impl Default for SourceSettings {
    fn default() -> Self {
        Self {
            treatment: SourceTreatment::Original,
            palette: Palette::default(),
            hybrid_mix: 0.5,
            opacity: 1.0,
            paper: [236, 232, 222],
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ScanlineSettings {
    /// Darkening of the dark half of each line pair, 0 (off) ..=1.
    pub strength: f32,
    /// Line period in pixels, at least 2.
    pub spacing: u32,
    /// Downward drift in pixels per second.
    pub speed: f32,
}

impl Default for ScanlineSettings {
    fn default() -> Self {
        Self { strength: 0.0, spacing: 4, speed: 0.0 }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GrainSettings {
    /// 0 (off) ..=1. Re-seeded 24 times per second of `time`.
    pub amount: f32,
}

pub(crate) fn treat(src: &Image, s: &SourceSettings) -> Image {
    let mut out = src.clone();
    let opacity = unit(s.opacity);
    if s.treatment == SourceTreatment::Original && opacity >= 1.0 {
        return out;
    }
    let p = s.palette;
    let amount = unit(s.hybrid_mix);
    out.data.par_chunks_exact_mut(4).for_each(|px| {
        let l = luma(px);
        match s.treatment {
            SourceTreatment::Original => {}
            SourceTreatment::Duotone => {
                for c in 0..3 {
                    px[c] = mix(p.ink[c], p.paper[c], l);
                }
            }
            SourceTreatment::Hybrid => {
                for c in 0..3 {
                    let tone = if l < 0.5 {
                        mix(p.ink[c], p.accent[c], l * 2.0)
                    } else {
                        mix(p.accent[c], p.paper[c], l * 2.0 - 1.0)
                    };
                    px[c] = mix(px[c], tone, amount);
                }
            }
        }
        if opacity < 1.0 {
            let a = px[3] as f32 / 255.0;
            for (v, &paper) in px.iter_mut().zip(&s.paper) {
                *v = mix(paper, *v, opacity * a);
            }
            px[3] = 255;
        }
    });
    out
}

pub(crate) fn scanlines(img: &mut Image, s: &ScanlineSettings, time: f32) {
    let strength = unit(s.strength);
    if strength <= 0.0 {
        return;
    }
    let period = s.spacing.max(2) as i64;
    let drift = (time as f64 * s.speed as f64).floor() as i64;
    let keep = 1.0 - strength;
    let row = img.width as usize * 4;
    img.data.par_chunks_exact_mut(row).enumerate().for_each(|(y, line)| {
        if (y as i64).wrapping_sub(drift).rem_euclid(period) >= period / 2 {
            for px in line.as_chunks_mut::<4>().0 {
                for v in &mut px[..3] {
                    *v = (*v as f32 * keep + 0.5) as u8;
                }
            }
        }
    });
}

pub(crate) fn grain(img: &mut Image, s: &GrainSettings, seed: u64, time: f32) {
    let amp = unit(s.amount) * 96.0;
    if amp <= 0.0 {
        return;
    }
    let frame = (time as f64 * 24.0).floor() as i64 as u64;
    let seed = hash(seed, frame, 0x6772_6169);
    let w = img.width as usize;
    img.data.par_chunks_exact_mut(w * 4).enumerate().for_each(|(y, line)| {
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let r = (hash(seed, x as u64, y as u64) >> 48) as f32 / 65535.0;
            let d = (r - 0.5) * amp;
            for v in &mut px[..3] {
                *v = (*v as f32 + d).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
}
