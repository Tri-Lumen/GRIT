//! Turn detections into vector layers for the app's renderer.

use crate::{geom, Detections, Rect, SKELETON};
use grit_types::{BlendMode, Layer, Primitive, Rgba};

#[derive(Clone, Copy, Debug)]
pub struct OverlayStyle {
    pub mesh: bool,
    pub skeleton: bool,
    pub faces: bool,
    pub objects: bool,
    /// Score captions above boxes.
    pub labels: bool,
    /// The bundled renderer draws only digits and punctuation, so by default a
    /// caption is `NN:PP%` (COCO class index, score). Set this only for a
    /// renderer with letters, to get `cat 87%`.
    pub label_names: bool,
    pub mesh_color: Rgba,
    pub skeleton_color: Rgba,
    pub face_color: Rgba,
    pub object_color: Rgba,
    /// Stroke width in source pixels; 0 picks one from the image size.
    pub width: f32,
    pub opacity: f32,
    pub blend: BlendMode,
}

impl Default for OverlayStyle {
    fn default() -> Self {
        Self {
            mesh: true,
            skeleton: true,
            faces: true,
            objects: true,
            labels: true,
            label_names: false,
            mesh_color: [120, 255, 220, 200],
            skeleton_color: [255, 90, 200, 255],
            face_color: [255, 230, 0, 255],
            object_color: [80, 200, 255, 255],
            width: 0.0,
            opacity: 1.0,
            blend: BlendMode::Normal,
        }
    }
}

/// Minimum keypoint score for a joint or bone to be drawn.
const VISIBLE: f32 = 0.25;

fn boxed(r: Rect, width: f32, color: Rgba) -> Primitive {
    let (x1, y1) = (r.x + r.w, r.y + r.h);
    Primitive::Polyline {
        points: vec![[r.x, r.y], [x1, r.y], [x1, y1], [r.x, y1]],
        closed: true,
        width,
        color,
    }
}

/// Thin strokes on small subjects so they are not painted over.
fn fit(width: f32, extent: f32, ratio: f32) -> f32 {
    width.min((extent / ratio).max(0.5))
}

/// Non-empty layers in draw order: `mesh`, `objects`, `faces`, `skeleton`.
pub fn overlay(d: &Detections, s: OverlayStyle) -> Vec<Layer> {
    let w = if s.width > 0.0 {
        s.width
    } else {
        (d.width.max(d.height) as f32 / 500.0).max(1.0)
    };
    let text_size = w * 7.0;
    let caption = |r: Rect, text: String, color: Rgba| Primitive::Text {
        pos: [r.x, (r.y - text_size - w).max(0.0)],
        size: text_size,
        text,
        color,
    };

    let mut mesh = Vec::new();
    if s.mesh {
        for m in &d.mesh {
            let extent = geom::bounds(m.points.iter().copied()).map_or(0.0, |r| r.w);
            let stroke = fit(w * 0.35, extent, 300.0);
            let mut edges: Vec<(u16, u16)> = m
                .triangles
                .iter()
                .flat_map(|&[a, b, c]| [(a, b), (b, c), (c, a)])
                .map(|(a, b)| (a.min(b), a.max(b)))
                .collect();
            edges.sort_unstable();
            edges.dedup();
            mesh.extend(edges.iter().filter_map(|&(a, b)| {
                Some(Primitive::Line {
                    a: *m.points.get(a as usize)?,
                    b: *m.points.get(b as usize)?,
                    width: stroke,
                    color: s.mesh_color,
                })
            }));
        }
    }

    let mut objects = Vec::new();
    if s.objects {
        for o in &d.objects {
            objects.push(boxed(o.rect, w, s.object_color));
            if s.labels {
                let pct = (o.score * 100.0).round() as u32;
                let text = if s.label_names {
                    format!("{} {pct}%", o.label)
                } else {
                    format!("{:02}:{pct}%", o.class)
                };
                objects.push(caption(o.rect, text, s.object_color));
            }
        }
    }

    let mut faces = Vec::new();
    if s.faces {
        for f in &d.faces {
            faces.push(boxed(f.rect, w, s.face_color));
            faces.extend(f.landmarks.iter().map(|&center| Primitive::Circle {
                center,
                radius: w * 1.2,
                width: 0.0,
                color: s.face_color,
            }));
            if s.labels {
                let text = format!("{}%", (f.score * 100.0).round() as u32);
                faces.push(caption(f.rect, text, s.face_color));
            }
        }
    }

    let mut skeleton = Vec::new();
    if s.skeleton {
        for p in &d.poses {
            let k = &p.keypoints;
            let seen = k.iter().filter(|k| k.score >= VISIBLE).map(|k| k.pos);
            let extent = geom::bounds(seen).map_or(0.0, |r| r.w.max(r.h));
            let bone = fit(w * 1.3, extent, 90.0);
            skeleton.extend(
                SKELETON
                    .iter()
                    .filter(|&&(a, b)| k[a].score >= VISIBLE && k[b].score >= VISIBLE)
                    .map(|&(a, b)| Primitive::Line {
                        a: k[a].pos,
                        b: k[b].pos,
                        width: bone,
                        color: s.skeleton_color,
                    }),
            );
            skeleton.extend(
                k.iter()
                    .filter(|k| k.score >= VISIBLE)
                    .map(|k| Primitive::Circle {
                        center: k.pos,
                        radius: bone * 1.4,
                        width: 0.0,
                        color: s.skeleton_color,
                    }),
            );
        }
    }

    [
        ("mesh", mesh),
        ("objects", objects),
        ("faces", faces),
        ("skeleton", skeleton),
    ]
    .into_iter()
    .filter(|(_, p)| !p.is_empty())
    .map(|(name, primitives)| Layer {
        name,
        blend: s.blend,
        opacity: s.opacity.clamp(0.0, 1.0),
        primitives,
    })
    .collect()
}
