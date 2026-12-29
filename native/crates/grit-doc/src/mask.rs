//! Masks say where a layer applies. Coordinates are fractions of the canvas, so
//! a mask means the same thing on a preview and on a full-size export. Lengths
//! (radius, brush size) are fractions of the long edge, so circles stay round.

use grit_types::Image;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Combine {
    #[default]
    Add,
    Subtract,
    Intersect,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stroke {
    pub points: Vec<[f32; 2]>,
    pub radius: f32,
    /// 0 is fully soft, 1 has a hard edge.
    pub hardness: f32,
    pub erase: bool,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Shape {
    /// Full at `from`, fading to nothing at `to`.
    Linear { from: [f32; 2], to: [f32; 2] },
    Radial { center: [f32; 2], radius: f32, feather: f32 },
    Brush { strokes: Vec<Stroke> },
    /// Source brightness between `low` and `high`, 0..=1.
    Luma { low: f32, high: f32, softness: f32 },
    Colour { rgb: [u8; 3], tolerance: f32, softness: f32 },
    /// The people or main subject, found by the on-device model.
    Subject,
    /// Distance from the camera, estimated on device: 0 is farthest, 1 nearest.
    Depth { low: f32, high: f32, softness: f32 },
}

impl Shape {
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Linear { .. } => "Gradient",
            Shape::Radial { .. } => "Radial",
            Shape::Brush { .. } => "Brush",
            Shape::Luma { .. } => "Luminance range",
            Shape::Colour { .. } => "Colour range",
            Shape::Subject => "Subject",
            Shape::Depth { .. } => "Depth range",
        }
    }

    /// One of each, with starting values.
    pub fn all() -> [Shape; 7] {
        [
            Shape::Linear { from: [0.5, 0.2], to: [0.5, 0.8] },
            Shape::Radial { center: [0.5, 0.5], radius: 0.3, feather: 0.5 },
            Shape::Brush { strokes: Vec::new() },
            Shape::Luma { low: 0.5, high: 1.0, softness: 0.1 },
            Shape::Colour { rgb: [200, 120, 80], tolerance: 0.2, softness: 0.1 },
            Shape::Subject,
            Shape::Depth { low: 0.5, high: 1.0, softness: 0.15 },
        ]
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Part {
    pub combine: Combine,
    pub shape: Shape,
}

/// No parts means everywhere.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mask {
    pub parts: Vec<Part>,
    pub invert: bool,
}

fn smooth(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 1 inside `[low, high]`, fading over `soft` outside it.
fn band(v: f32, low: f32, high: f32, soft: f32) -> f32 {
    let outside = (low - v).max(v - high);
    if outside <= 0.0 {
        1.0
    } else {
        smooth(1.0 - outside / soft.max(1e-4))
    }
}

impl Mask {
    pub fn is_everywhere(&self) -> bool {
        self.parts.is_empty() && !self.invert
    }

    pub fn needs_subject(&self) -> bool {
        self.parts.iter().any(|p| p.shape == Shape::Subject)
    }

    pub fn needs_depth(&self) -> bool {
        self.parts.iter().any(|p| matches!(p.shape, Shape::Depth { .. }))
    }

    /// One weight per pixel of `source`, which must already be canvas sized.
    /// `subject` is a mask of the same size; without it Subject selects nothing.
    pub fn rasterize(&self, source: &Image, subject: Option<&[u8]>, depth: Option<&[u8]>) -> Vec<f32> {
        let (w, h) = (source.width as usize, source.height as usize);
        let n = w * h;
        let starts_full = self.parts.first().is_none_or(|p| p.combine != Combine::Add);
        let mut out = vec![if starts_full { 1.0f32 } else { 0.0 }; n];
        let long = w.max(h).max(1) as f32;
        for part in &self.parts {
            let weights = weights(&part.shape, source, [subject, depth], w, h, long);
            for (o, v) in out.iter_mut().zip(weights) {
                *o = match part.combine {
                    Combine::Add => *o + v * (1.0 - *o),
                    Combine::Subtract => *o * (1.0 - v),
                    Combine::Intersect => *o * v,
                };
            }
        }
        if self.invert {
            out.iter_mut().for_each(|o| *o = 1.0 - *o);
        }
        out
    }
}

fn weights(shape: &Shape, source: &Image, [subject, depth]: [Option<&[u8]>; 2], w: usize, h: usize, long: f32) -> Vec<f32> {
    let n = w * h;
    // pixel centre in pixels
    let at = |i: usize| [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5];
    let px = |p: [f32; 2]| [p[0] * w as f32, p[1] * h as f32];
    let rgb = |i: usize| &source.data[i * 4..i * 4 + 3];
    match shape {
        Shape::Linear { from, to } => {
            let (a, b) = (px(*from), px(*to));
            let d = [b[0] - a[0], b[1] - a[1]];
            let len2 = (d[0] * d[0] + d[1] * d[1]).max(1e-6);
            (0..n)
                .map(|i| {
                    let p = at(i);
                    smooth(1.0 - ((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2)
                })
                .collect()
        }
        Shape::Radial { center, radius, feather } => {
            let c = px(*center);
            let r = (radius * long).max(0.5);
            let soft = (feather.clamp(0.0, 1.0) * r).max(0.5);
            (0..n)
                .map(|i| {
                    let p = at(i);
                    let d = (p[0] - c[0]).hypot(p[1] - c[1]);
                    smooth((r - d) / soft)
                })
                .collect()
        }
        Shape::Brush { strokes } => {
            let mut out = vec![0.0f32; n];
            for s in strokes {
                paint(&mut out, s, w, h, long);
            }
            out
        }
        Shape::Luma { low, high, softness } => (0..n)
            .map(|i| {
                let c = rgb(i);
                let v = (0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])) / 255.0;
                band(v, *low, *high, *softness)
            })
            .collect(),
        Shape::Colour { rgb: key, tolerance, softness } => (0..n)
            .map(|i| {
                let c = rgb(i);
                let d2: f32 = (0..3).map(|k| (f32::from(c[k]) - f32::from(key[k])).powi(2)).sum();
                // 0 for the same colour, 1 for black against white
                band(d2.sqrt() / 441.7, 0.0, *tolerance, *softness)
            })
            .collect(),
        Shape::Subject => match subject {
            Some(m) if m.len() == n => m.iter().map(|&v| f32::from(v) / 255.0).collect(),
            _ => vec![0.0; n],
        },
        Shape::Depth { low, high, softness } => match depth {
            Some(m) if m.len() == n => m.iter().map(|&v| band(f32::from(v) / 255.0, *low, *high, *softness)).collect(),
            _ => vec![0.0; n],
        },
    }
}

/// A stroke is the union of discs swept along its segments, so crossing over
/// itself does not build up.
fn paint(out: &mut [f32], s: &Stroke, w: usize, h: usize, long: f32) {
    let r = (s.radius * long).max(0.5);
    let soft = ((1.0 - s.hardness.clamp(0.0, 1.0)) * r).max(0.5);
    let pts: Vec<[f32; 2]> = s.points.iter().map(|p| [p[0] * w as f32, p[1] * h as f32]).collect();
    let mut cover = vec![0.0f32; out.len()];
    let single = [pts.first().copied().unwrap_or_default(); 2];
    let segments: Vec<[[f32; 2]; 2]> = match pts.len() {
        0 => return,
        1 => vec![single],
        _ => pts.windows(2).map(|p| [p[0], p[1]]).collect(),
    };
    for [a, b] in segments {
        let clampx = |v: f32| (v.max(0.0) as usize).min(w);
        let clampy = |v: f32| (v.max(0.0) as usize).min(h);
        let d = [b[0] - a[0], b[1] - a[1]];
        let len2 = d[0] * d[0] + d[1] * d[1];
        for y in clampy(a[1].min(b[1]) - r)..clampy(a[1].max(b[1]) + r + 1.0) {
            for x in clampx(a[0].min(b[0]) - r)..clampx(a[0].max(b[0]) + r + 1.0) {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let t = if len2 > 0.0 { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let dist = (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1]);
                let v = smooth((r - dist) / soft);
                let c = &mut cover[y * w + x];
                *c = c.max(v);
            }
        }
    }
    for (o, c) in out.iter_mut().zip(cover) {
        *o = if s.erase { *o * (1.0 - c) } else { *o + c * (1.0 - *o) };
    }
}
