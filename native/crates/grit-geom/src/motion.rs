//! Time-based animation. Everything is a pure function of `time`.

use std::f32::consts::TAU;

use grit_types::{BlendMode, Layer, Point, Primitive, Rgba};

use crate::{hash01, ContourPoint, MotionMode, MotionSettings};

pub(crate) struct Motion {
    mode: MotionMode,
    /// time * speed
    phase: f32,
    amount: f32,
    seed: u64,
    w: f32,
    h: f32,
    unit: f32,
}

impl Motion {
    pub fn new(s: &MotionSettings, time: f32, seed: u64, w: f32, h: f32, unit: f32) -> Self {
        let phase = time * s.speed;
        let amount = s.amount.clamp(0.0, 1.0);
        let off = !phase.is_finite() || amount <= 0.0;
        Self {
            mode: if off { MotionMode::Off } else { s.mode },
            phase: if off { 0.0 } else { phase },
            amount,
            seed,
            w,
            h,
            unit,
        }
    }

    /// Animated position of contour point `i`.
    pub fn point(&self, i: usize, p: &ContourPoint) -> Point {
        let [x, y] = p.pos;
        let amp = self.amount * self.unit;
        let rnd = |salt| hash01(self.seed, i as u64, salt);
        match self.mode {
            MotionMode::ContourFlow => {
                let k = (TAU * (self.phase + rnd(30))).sin() * 16.0 * amp;
                [x + p.tangent[0] * k, y + p.tangent[1] * k]
            }
            MotionMode::Orbit => {
                let dir = if rnd(31) < 0.5 { -1.0 } else { 1.0 };
                let a = TAU * (self.phase * dir + rnd(32));
                let r = (4.0 + 20.0 * rnd(33)) * amp;
                [x + a.cos() * r, y + a.sin() * r]
            }
            MotionMode::EdgeWave => {
                let k = (TAU * (self.phase - p.order as f32 / 40.0)).sin() * 18.0 * amp;
                [x + p.tangent[1] * k, y - p.tangent[0] * k]
            }
            MotionMode::Assemble => {
                // Fly in from a scattered start during the first cycle, then hold.
                let t = (self.phase.clamp(0.0, 1.0) * 1.3 - 0.3 * rnd(34)).clamp(0.0, 1.0);
                let k = 1.0 - t * t * (3.0 - 2.0 * t);
                let from = [rnd(35) * self.w, rnd(36) * self.h];
                [
                    x + (from[0] - x) * k * self.amount,
                    y + (from[1] - y) * k * self.amount,
                ]
            }
            _ => [x, y],
        }
    }

    /// Size multiplier for a shape at `p`.
    pub fn pulse(&self, p: Point) -> f32 {
        if self.mode != MotionMode::Pulse {
            return 1.0;
        }
        let d = (p[0] - self.w * 0.5).hypot(p[1] - self.h * 0.5) / self.w.max(self.h);
        1.0 + self.amount * (TAU * (self.phase - d * 2.0)).sin()
    }

    /// Extra rotation in radians for arcs and the circle chain.
    pub fn spin(&self) -> f32 {
        match self.mode {
            MotionMode::Orbit => TAU * self.phase,
            _ => 0.0,
        }
    }

    /// 0..1 sawtooth used to slide isolines and engraving strokes.
    pub fn flow_phase(&self) -> f32 {
        match self.mode {
            MotionMode::ContourFlow => self.phase.rem_euclid(1.0),
            _ => 0.0,
        }
    }

    /// Whole-layer effects. `depth` is the layer's back-to-front slot.
    pub fn apply(&self, depth: usize, prims: &mut [Primitive]) {
        match self.mode {
            MotionMode::Parallax => {
                let k = (depth as f32 - 2.0) * 7.0 * self.unit * self.amount;
                let dx = (TAU * self.phase).sin() * k;
                let dy = (TAU * self.phase).cos() * k * 0.5;
                for p in prims {
                    for_points(p, |q| *q = [q[0] + dx, q[1] + dy]);
                }
            }
            MotionMode::GlitchSlice => {
                // New slice offsets eight times per cycle.
                let tick = (self.phase * 8.0).floor() as i64 as u64;
                let band = (self.h / 18.0).max(1.0);
                for p in prims {
                    let mid = bounds_mid(p);
                    let b = (mid[1] / band).floor() as i64 as u64;
                    let key = b.wrapping_add(tick.wrapping_mul(1009));
                    if hash01(self.seed, key, 40) < 0.3 {
                        let dx =
                            (hash01(self.seed, key, 41) - 0.5) * 120.0 * self.unit * self.amount;
                        for_points(p, |q| q[0] += dx);
                    }
                }
            }
            MotionMode::ScanSweep => {
                let at = self.sweep_x();
                let tail = self.w * 0.35;
                for p in prims {
                    // Bright just behind the sweep, fading with distance.
                    let behind = (at - bounds_mid(p)[0]).rem_euclid(self.w + tail);
                    let lit = (1.0 - behind / tail).clamp(0.0, 1.0);
                    let k = 1.0 - self.amount * (1.0 - lit) * 0.9;
                    let c = color_mut(p);
                    c[3] = (c[3] as f32 * k).round() as u8;
                }
            }
            _ => {}
        }
    }

    fn sweep_x(&self) -> f32 {
        self.phase.rem_euclid(1.0) * self.w
    }

    pub fn sweep_line(&self) -> Option<Layer> {
        if self.mode != MotionMode::ScanSweep {
            return None;
        }
        let x = self.sweep_x();
        let a = (220.0 * self.amount) as u8;
        Some(Layer {
            name: "sweep",
            blend: BlendMode::Screen,
            opacity: 1.0,
            primitives: vec![Primitive::Line {
                a: [x, 0.0],
                b: [x, self.h],
                width: 2.0 * self.unit,
                color: [255, 255, 255, a],
            }],
        })
    }
}

fn for_points(p: &mut Primitive, mut f: impl FnMut(&mut Point)) {
    match p {
        Primitive::Line { a, b, .. } => {
            f(a);
            f(b);
        }
        Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => {
            points.iter_mut().for_each(f)
        }
        Primitive::Circle { center, .. } => f(center),
        Primitive::Text { pos, .. } => f(pos),
    }
}

fn bounds_mid(p: &Primitive) -> Point {
    match p {
        Primitive::Line { a, b, .. } => [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5],
        Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => {
            points.get(points.len() / 2).copied().unwrap_or_default()
        }
        Primitive::Circle { center, .. } => *center,
        Primitive::Text { pos, .. } => *pos,
    }
}

fn color_mut(p: &mut Primitive) -> &mut Rgba {
    match p {
        Primitive::Line { color, .. }
        | Primitive::Polyline { color, .. }
        | Primitive::Circle { color, .. }
        | Primitive::Text { color, .. } => color,
        Primitive::Polygon { fill, .. } => fill,
    }
}
