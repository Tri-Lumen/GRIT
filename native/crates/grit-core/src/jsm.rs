//! JavaScript numeric semantics. Every place where Rust's defaults differ from
//! what V8 does in `index.html` goes through here.

pub use libm::{atan2, exp};

// V8 implements Math.sin/cos/cbrt/pow with the original Sun fdlibm routines,
// which differ from both glibc and the `libm` crate in the last bit for a few
// percent of inputs. These are straight ports.
//
// Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
// Developed at SunSoft, a Sun Microsystems, Inc. business. Permission to use,
// copy, modify, and distribute this software is freely granted, provided that
// this notice is preserved.

#[inline]
fn hi(x: f64) -> i32 {
    (x.to_bits() >> 32) as i32
}
#[inline]
fn with_hi(x: f64, h: i32) -> f64 {
    f64::from_bits((u64::from(h as u32) << 32) | (x.to_bits() & 0xffff_ffff))
}
#[inline]
fn clear_lo(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & 0xffff_ffff_0000_0000)
}

#[allow(clippy::excessive_precision)]
fn kernel_sin(x: f64, y: f64) -> f64 {
    const S1: f64 = -1.66666666666666324348e-01;
    const S2: f64 = 8.33333333332248946124e-03;
    const S3: f64 = -1.98412698298579493134e-04;
    const S4: f64 = 2.75573137070700676789e-06;
    const S5: f64 = -2.50507602534068634195e-08;
    const S6: f64 = 1.58969099521155010221e-10;
    if (hi(x) & 0x7fff_ffff) < 0x3e40_0000 {
        return x;
    }
    let z = x * x;
    let v = z * x;
    let r = S2 + z * (S3 + z * (S4 + z * (S5 + z * S6)));
    x - ((z * (0.5 * y - v * r) - y) - v * S1)
}

#[allow(clippy::excessive_precision)]
fn kernel_cos(x: f64, y: f64) -> f64 {
    const C1: f64 = 4.16666666666666019037e-02;
    const C2: f64 = -1.38888888888741095749e-03;
    const C3: f64 = 2.48015872894767294178e-05;
    const C4: f64 = -2.75573143513906633035e-07;
    const C5: f64 = 2.08757232129817482790e-09;
    const C6: f64 = -1.13596475577881948265e-11;
    let ix = hi(x) & 0x7fff_ffff;
    if ix < 0x3e40_0000 {
        return 1.0;
    }
    let z = x * x;
    let r = z * (C1 + z * (C2 + z * (C3 + z * (C4 + z * (C5 + z * C6)))));
    if ix < 0x3fd3_3333 {
        return 1.0 - (0.5 * z - (z * r - x * y));
    }
    let qx = if ix > 0x3fe9_0000 {
        0.28125
    } else {
        f64::from_bits(u64::from((ix - 0x0020_0000) as u32) << 32)
    };
    let hz = 0.5 * z - qx;
    let a = 1.0 - qx;
    a - (hz - (z * r - x * y))
}

/// Reduce to `n * pi/2 + y0 + y1`. Covers |x| up to 2^19 * pi/2, far beyond any
/// angle the pipeline produces.
#[allow(clippy::excessive_precision)]
fn rem_pio2(x: f64) -> (i32, f64, f64) {
    const INVPIO2: f64 = std::f64::consts::FRAC_2_PI;
    const P1: f64 = 1.57079632673412561417e+00;
    const P1T: f64 = 6.07710050650619224932e-11;
    const P2: f64 = 6.07710050630396597660e-11;
    const P2T: f64 = 2.02226624879595063154e-21;
    const P3: f64 = 2.02226624871116645580e-21;
    const P3T: f64 = 8.47842766036889956997e-32;
    if (hi(x) & 0x7fff_ffff) <= 0x3fe9_21fb {
        return (0, x, 0.0);
    }
    let t = x.abs();
    let fnn = (t * INVPIO2 + 0.5).floor();
    let mut r = t - fnn * P1;
    let mut w = fnn * P1T;
    let j = (hi(t) >> 20) & 0x7ff;
    let exp_gap = |y: f64| j - ((hi(y) >> 20) & 0x7ff);
    let mut y0 = r - w;
    if exp_gap(y0) > 16 {
        let prev = r;
        w = fnn * P2;
        r = prev - w;
        w = fnn * P2T - ((prev - r) - w);
        y0 = r - w;
        if exp_gap(y0) > 49 {
            let prev = r;
            w = fnn * P3;
            r = prev - w;
            w = fnn * P3T - ((prev - r) - w);
            y0 = r - w;
        }
    }
    let y1 = (r - y0) - w;
    if x < 0.0 {
        (-(fnn as i32), -y0, -y1)
    } else {
        (fnn as i32, y0, y1)
    }
}

fn quadrant(x: f64, shift: i32) -> f64 {
    if !x.is_finite() {
        return f64::NAN;
    }
    let (n, a, b) = rem_pio2(x);
    match (n.wrapping_add(shift)) & 3 {
        0 => kernel_sin(a, b),
        1 => kernel_cos(a, b),
        2 => -kernel_sin(a, b),
        _ => -kernel_cos(a, b),
    }
}

pub fn sin(x: f64) -> f64 {
    if (hi(x) & 0x7fff_ffff) < 0x3e50_0000 {
        return x;
    }
    quadrant(x, 0)
}

pub fn cos(x: f64) -> f64 {
    quadrant(x, 1)
}

// FreeBSD msun's revision of fdlibm cbrt, which is the one V8 carries.
#[allow(clippy::excessive_precision)]
pub fn cbrt(x: f64) -> f64 {
    const B1: i32 = 715_094_163;
    const B2: i32 = 696_219_795;
    const P0: f64 = 1.87595182427177009643;
    const P1: f64 = -1.88497979543377169875;
    const P2: f64 = 1.621429720105354466140;
    const P3: f64 = -0.758397934778766047570;
    const P4: f64 = 0.145996192886612446982;
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let a = x.abs();
    let hx = hi(a);
    let t = if hx < 0x0010_0000 {
        let t = a * 18_014_398_509_481_984.0; // 2^54
        f64::from_bits(u64::from((hi(t) / 3 + B2) as u32) << 32)
    } else {
        f64::from_bits(u64::from((hx / 3 + B1) as u32) << 32)
    }
    .copysign(x);
    let r = (t * t) * (t / x);
    let t = t * ((P0 + r * (P1 + r * P2)) + ((r * r) * r) * (P3 + r * P4));
    // round away from zero to 23 bits
    let t = f64::from_bits(t.to_bits().wrapping_add(0x8000_0000) & 0xffff_ffff_c000_0000);
    let s = t * t;
    let r = x / s;
    let w = t + t;
    let r = (r - t) / (w + r);
    t + t * r
}

/// fdlibm `pow` for a non-negative base; the pipeline never raises a negative.
#[allow(clippy::excessive_precision)]
pub fn pow(x: f64, y: f64) -> f64 {
    const DP_H: f64 = 5.84962487220764160156e-01;
    const DP_L: f64 = 1.35003920212974897128e-08;
    const L1: f64 = 5.99999999999994648725e-01;
    const L2: f64 = 4.28571428578550184252e-01;
    const L3: f64 = 3.33333329818377432918e-01;
    const L4: f64 = 2.72728123808534006489e-01;
    const L5: f64 = 2.30660745775561754067e-01;
    const L6: f64 = 2.06975017800338417784e-01;
    const P1: f64 = 1.66666666666666019037e-01;
    const P2: f64 = -2.77777777770154933936e-03;
    const P3: f64 = 6.61375632143793436117e-05;
    const P4: f64 = -1.65339022054652515390e-06;
    const P5: f64 = 4.13813679705723846039e-08;
    const LG2: f64 = std::f64::consts::LN_2;
    const LG2_H: f64 = 6.93147182464599609375e-01;
    const LG2_L: f64 = -1.90465429995776804525e-09;
    const OVT: f64 = 8.0085662595372944372e-17;
    const CP: f64 = 9.61796693925975554329e-01;
    const CP_H: f64 = 9.61796700954437255859e-01;
    const CP_L: f64 = -7.02846165095275826516e-09;
    const TWO53: f64 = 9_007_199_254_740_992.0;

    if y == 0.0 {
        return 1.0;
    }
    if x.is_nan() || y.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if y == 1.0 {
        return x;
    }
    if y == 2.0 {
        return x * x;
    }
    if y == 0.5 {
        return x.sqrt();
    }
    if x == 0.0 || x == 1.0 || x.is_infinite() || y.is_infinite() || y.abs() > 1e9 {
        // the exact cases, where every implementation agrees
        return x.powf(y);
    }

    let mut ax = x;
    let mut ix = hi(x);
    let mut n = 0i32;
    if ix < 0x0010_0000 {
        ax *= TWO53;
        n -= 53;
        ix = hi(ax);
    }
    n += (ix >> 20) - 0x3ff;
    let j = ix & 0x000f_ffff;
    ix = j | 0x3ff0_0000;
    let k = if j <= 0x3988e {
        0
    } else if j < 0xbb67a {
        1
    } else {
        n += 1;
        ix -= 0x0010_0000;
        0
    };
    ax = with_hi(ax, ix);
    let (bp, dp_h, dp_l) = if k == 1 {
        (1.5, DP_H, DP_L)
    } else {
        (1.0, 0.0, 0.0)
    };

    let u = ax - bp;
    let v = 1.0 / (ax + bp);
    let ss = u * v;
    let s_h = clear_lo(ss);
    let t_h = with_hi(0.0, ((ix >> 1) | 0x2000_0000) + 0x0008_0000 + (k << 18));
    let t_l = ax - (t_h - bp);
    let s_l = v * ((u - s_h * t_h) - s_h * t_l);
    let mut s2 = ss * ss;
    let mut r = s2 * s2 * (L1 + s2 * (L2 + s2 * (L3 + s2 * (L4 + s2 * (L5 + s2 * L6)))));
    r += s_l * (s_h + ss);
    s2 = s_h * s_h;
    let t_h = clear_lo(3.0 + s2 + r);
    let t_l = r - ((t_h - 3.0) - s2);
    let u = s_h * t_h;
    let v = s_l * t_h + t_l * ss;
    let p_h = clear_lo(u + v);
    let p_l = v - (p_h - u);
    let z_h = CP_H * p_h;
    let z_l = CP_L * p_h + p_l * CP + dp_l;
    let t = f64::from(n);
    let t1 = clear_lo(((z_h + z_l) + dp_h) + t);
    let t2 = z_l - (((t1 - t) - dp_h) - z_h);

    let y1 = clear_lo(y);
    let p_l = (y - y1) * t1 + y * t2;
    let mut p_h = y1 * t1;
    let z = p_l + p_h;
    if z >= 1024.0 {
        if z > 1024.0 || p_l + OVT > z - p_h {
            return f64::INFINITY;
        }
    } else if z <= -1075.0 && (z < -1075.0 || p_l <= z - p_h) {
        return 0.0;
    }

    let j = hi(z);
    let i = j & 0x7fff_ffff;
    let mut k = (i >> 20) - 0x3ff;
    let mut n = 0;
    if i > 0x3fe0_0000 {
        n = j + (0x0010_0000 >> (k + 1));
        k = ((n & 0x7fff_ffff) >> 20) - 0x3ff;
        let t = with_hi(0.0, n & !(0x000f_ffff >> k));
        n = ((n & 0x000f_ffff) | 0x0010_0000) >> (20 - k);
        if j < 0 {
            n = -n;
        }
        p_h -= t;
    }
    let t = clear_lo(p_l + p_h);
    let u = t * LG2_H;
    let v = (p_l - (t - p_h)) * LG2 + t * LG2_L;
    let mut z = u + v;
    let w = v - (z - u);
    let t = z * z;
    let t1 = z - t * (P1 + t * (P2 + t * (P3 + t * (P4 + t * P5))));
    // V8 parenthesises this differently from Sun's original
    let r = (z * t1) / ((t1 - 2.0) - (w + z * w));
    z = 1.0 - (r - z);
    let j = hi(z).wrapping_add(n << 20);
    if (j >> 20) <= 0 {
        z * 2f64.powi(n)
    } else {
        with_hi(z, j)
    }
}

/// `Math.round`: ties go towards +infinity, unlike `f64::round`.
#[inline]
pub fn round(x: f64) -> f64 {
    let f = x.floor();
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    if r == 0.0 {
        0.0f64.copysign(x)
    } else {
        r
    }
}

/// Storing a number into a `Uint8ClampedArray`: clamp, then round half to even.
#[inline]
pub fn clamp_u8(x: f64) -> u8 {
    // `as` saturates and maps NaN to 0, as ToUint8Clamp does
    x.round_ties_even() as u8
}

/// V8's two-argument `Math.hypot` (scaled, compensated sum), which is not the
/// same as libm's `hypot` in the last bit.
#[inline]
pub fn hypot(a: f64, b: f64) -> f64 {
    let (a, b) = (a.abs(), b.abs());
    let max = if a > b { a } else { b };
    if max == 0.0 {
        return 0.0;
    }
    let (mut sum, mut comp) = (0.0f64, 0.0f64);
    for v in [a, b] {
        let n = v / max;
        let summand = n * n - comp;
        let prelim = sum + summand;
        comp = (prelim - sum) - summand;
        sum = prelim;
    }
    sum.sqrt() * max
}

/// The seeded PRNG `mulberry()` from index.html.
#[derive(Clone, Debug)]
pub struct Mulberry(u32);

impl Mulberry {
    pub fn new(seed: u32) -> Self {
        Self(seed.wrapping_add(0x6D2B_79F5))
    }

    /// Next value in `[0, 1)`.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let t = self.0;
        let mut r = (t ^ (t >> 15)).wrapping_mul(1 | t);
        r ^= r.wrapping_add((r ^ (r >> 7)).wrapping_mul(61 | r));
        f64::from(r ^ (r >> 14)) / 4_294_967_296.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn math_matches_v8_bit_for_bit() {
        let mut blob = Vec::new();
        flate2::read::GzDecoder::new(&include_bytes!("../tests/parity/fixtures/math.bin.gz")[..])
            .read_to_end(&mut blob)
            .unwrap();
        let v: Vec<f64> = blob
            .chunks_exact(8)
            .map(|c| f64::from_le_bytes(c.try_into().unwrap()))
            .collect();
        let names = [
            "sin", "cos", "atan2", "exp", "cbrt", "pow", "pow1.6", "pow2.4", "pow16", "hypot",
            "round",
        ];
        let mut bad = [0usize; 11];
        for row in v.chunks_exact(15) {
            let [a, b, u, e] = [row[0], row[1], row[2], row[3]];
            let got = [
                sin(a),
                cos(a),
                atan2(a, b),
                exp(-u * 30.0),
                cbrt(u),
                pow(u, e),
                pow(u, 1.0 / 1.6),
                pow(u, 2.4),
                pow(16.0, u),
                hypot(a, b),
                round(a),
            ];
            for i in 0..11 {
                bad[i] += usize::from(got[i].to_bits() != row[4 + i].to_bits());
            }
        }
        let report: Vec<String> = names
            .iter()
            .zip(bad)
            .filter(|(_, n)| *n > 0)
            .map(|(k, n)| format!("{k}: {n}/{}", v.len() / 15))
            .collect();
        assert!(report.is_empty(), "{}", report.join(", "));
    }
}
