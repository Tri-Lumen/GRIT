//! `adjust()` and the temporal variation used for clips.

use crate::jsm::{self, Mulberry};
use crate::palette::lum;
use crate::settings::{Settings, Temporal};
use grit_types::Image;
use rayon::prelude::*;

/// Per-frame offsets applied to the threshold field.
#[derive(Clone, Copy, Default)]
pub struct Variation {
    pub ox: i64,
    pub oy: i64,
    pub dt: f64,
    pub bias: f64,
    pub seed: i64,
}

pub fn temporal(s: &Settings) -> Variation {
    let z = Variation::default();
    let amt = s.tvamt / 100.0;
    let Some(frame) = s.frame else { return z };
    if amt == 0.0 {
        return z;
    }
    let f = f64::from(frame);
    let r = |x: f64| jsm::round(x) as i64;
    let seed = i64::from(frame) * 7919;
    match s.tvar {
        Temporal::Off => z,
        Temporal::Noise => Variation { seed, ..z },
        Temporal::Drift => Variation {
            ox: r(f * amt * 3.0),
            ..z
        },
        Temporal::Roll => Variation {
            oy: r(f * amt * 3.0),
            ..z
        },
        Temporal::Diag => Variation {
            ox: r(f * amt * 2.0),
            oy: r(f * amt * 2.0),
            ..z
        },
        Temporal::Spin => Variation {
            ox: r(jsm::cos(f * 0.3) * amt * 8.0),
            oy: r(jsm::sin(f * 0.3) * amt * 8.0),
            ..z
        },
        Temporal::Jitter => Variation {
            dt: (Mulberry::new(frame.wrapping_add(1)).next() - 0.5) * amt,
            seed,
            ..z
        },
        Temporal::Pulse => Variation {
            dt: jsm::sin(f * 0.4) * amt * 0.5,
            ..z
        },
        Temporal::Flicker => Variation {
            bias: jsm::sin(f * 0.7) * amt * 40.0,
            ..z
        },
        Temporal::Sweep => Variation {
            bias: ((f * amt * 8.0) % 80.0) - 40.0,
            ..z
        },
    }
}

/// Brightness, contrast, gamma, saturation / mono, grain and invert, in place.
pub fn adjust(img: &mut Image, s: &Settings, seed: u32) {
    let bri = s.bright * 2.55;
    let con = s.contrast / 100.0;
    let k = if con >= 0.0 {
        1.0 / (1.0 - con.min(0.99))
    } else {
        1.0 + con
    };
    let sat = s.sat / 100.0;
    let grain = s.noise * 1.28;
    let gl: [f64; 256] = std::array::from_fn(|i| {
        jsm::round(255.0 * jsm::pow(i as f64 / 255.0, 1.0 / s.gamma)).clamp(0.0, 255.0)
    });
    let px = |p: &mut [u8], rnd: Option<&mut Mulberry>| {
        let [mut r, mut g, mut b] =
            [p[0], p[1], p[2]].map(|c| (gl[c as usize] - 128.0) * k + 128.0 + bri);
        if s.mono {
            let l = lum(r, g, b);
            (r, g, b) = (l, l, l);
        } else if sat != 1.0 {
            let l = lum(r, g, b);
            (r, g, b) = (l + (r - l) * sat, l + (g - l) * sat, l + (b - l) * sat);
        }
        if let Some(rnd) = rnd {
            let n = (rnd.next() - 0.5) * grain;
            r += n;
            g += n;
            b += n;
        }
        if s.invert {
            (r, g, b) = (255.0 - r, 255.0 - g, 255.0 - b);
        }
        p[0] = jsm::clamp_u8(r);
        p[1] = jsm::clamp_u8(g);
        p[2] = jsm::clamp_u8(b);
    };
    if grain != 0.0 {
        // the PRNG is one stream across the image, so this stays sequential
        let mut rnd = Mulberry::new(seed);
        for p in img.data.chunks_exact_mut(4) {
            px(p, Some(&mut rnd));
        }
    } else {
        img.data.par_chunks_mut(4096).for_each(|c| {
            for p in c.chunks_exact_mut(4) {
                px(p, None);
            }
        });
    }
}
