//! Geometry generation for each layer.

use std::f32::consts::{PI, TAU};

use grit_types::{Layer, Point, Primitive, Rgba};
use spade::{DelaunayTriangulation, Point2, Triangulation};

use crate::motion::Motion;
use crate::{hash01, Analysis, AudioLevels, ContourPoint, GeomSettings, LayerStyle, SpatialGrid};
use crate::{GridKind, LinkMode, NodeShape, StudioMode};

struct Ctx<'a> {
    a: &'a Analysis,
    s: &'a GeomSettings,
    audio: AudioLevels,
    motion: Motion,
    /// Source pixels per settings unit.
    unit: f32,
    w: f32,
    h: f32,
    /// Contour points after per-point motion, same order as `a.points`.
    pos: Vec<Point>,
}

/// Build all enabled layers, back to front. `audio` values are clamped to 0..=1.
pub fn layers(a: &Analysis, s: &GeomSettings, time: f32, audio: AudioLevels) -> Vec<Layer> {
    if a.width == 0 || a.height == 0 {
        return Vec::new();
    }
    let c = |v: f32| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let audio = AudioLevels {
        bass: c(audio.bass),
        mid: c(audio.mid),
        high: c(audio.high),
        beat: c(audio.beat),
    };
    let (w, h) = (a.width as f32, a.height as f32);
    let unit = w.max(h) / 1000.0;
    let motion = Motion::new(&s.motion, time, s.seed, w, h, unit);
    let pos = a
        .points
        .iter()
        .enumerate()
        .map(|(i, p)| motion.point(i, p))
        .collect();
    let ctx = Ctx {
        a,
        s,
        audio,
        motion,
        unit,
        w,
        h,
        pos,
    };

    type Build = fn(&Ctx) -> Vec<Primitive>;
    let table: [(&'static str, &LayerStyle, Build); 7] = [
        ("grid", &s.grid.style, structural_grid),
        ("studio", &s.studio.style, studio),
        ("links", &s.links.style, links),
        ("nodes", &s.nodes.style, nodes),
        ("anchors", &s.anchors.style, anchors),
        ("chain", &s.chain.style, chain),
        ("labels", &s.labels.style, labels),
    ];
    let mut out: Vec<Layer> = table
        .into_iter()
        .enumerate()
        .filter(|(_, (_, style, _))| style.enabled)
        .map(|(depth, (name, style, build))| {
            let mut primitives = build(&ctx);
            ctx.motion.apply(depth, &mut primitives);
            Layer {
                name,
                blend: style.blend,
                opacity: style.opacity.clamp(0.0, 1.0),
                primitives,
            }
        })
        .collect();
    if let Some(sweep) = ctx.motion.sweep_line() {
        out.push(sweep);
    }
    out
}

fn scale_alpha(color: Rgba, k: f32) -> Rgba {
    [
        color[0],
        color[1],
        color[2],
        (color[3] as f32 * k.clamp(0.0, 1.0)).round() as u8,
    ]
}

fn line(a: Point, b: Point, width: f32, color: Rgba) -> Primitive {
    Primitive::Line { a, b, width, color }
}

fn path(points: Vec<Point>, closed: bool, width: f32, color: Rgba) -> Primitive {
    Primitive::Polyline {
        points,
        closed,
        width,
        color,
    }
}

fn rect(c: Point, hx: f32, hy: f32) -> Vec<Point> {
    vec![
        [c[0] - hx, c[1] - hy],
        [c[0] + hx, c[1] - hy],
        [c[0] + hx, c[1] + hy],
        [c[0] - hx, c[1] + hy],
    ]
}

fn diamond(c: Point, r: f32) -> Vec<Point> {
    vec![
        [c[0], c[1] - r],
        [c[0] + r, c[1]],
        [c[0], c[1] + r],
        [c[0] - r, c[1]],
    ]
}

/// Four L-shaped corner marks of a square of half-size `r`.
fn brackets(out: &mut Vec<Primitive>, c: Point, r: f32, width: f32, color: Rgba) {
    let arm = r * 0.5;
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let k = [c[0] + sx * r, c[1] + sy * r];
        out.push(path(
            vec![[k[0] - sx * arm, k[1]], k, [k[0], k[1] - sy * arm]],
            false,
            width,
            color,
        ));
    }
}

fn nodes(x: &Ctx) -> Vec<Primitive> {
    let n = &x.s.nodes;
    let color = n.style.color;
    let boost = 1.0 + 0.8 * x.audio.bass + 0.6 * x.audio.beat;
    let (lo, hi) = (n.min_size.max(0.0), n.max_size.max(n.min_size.max(0.0)));
    let width = n.stroke.max(0.0) * x.unit;
    let mut out = Vec::new();
    for (i, (p, &c)) in x.a.points.iter().zip(&x.pos).enumerate() {
        let h = n.hierarchy.clamp(0.0, 1.0);
        let level = 0.5 * (1.0 - h) + p.strength.powi(3) * h;
        let jitter =
            1.0 + n.variation.clamp(0.0, 1.0) * (hash01(x.s.seed, i as u64, 2) * 2.0 - 1.0);
        let size = ((lo + (hi - lo) * level) * jitter).clamp(lo, hi);
        let r = size * 0.5 * x.unit * boost * x.motion.pulse(c);
        let shape = match n.shape {
            NodeShape::Mixed => [
                NodeShape::Circle,
                NodeShape::Square,
                NodeShape::Diamond,
                NodeShape::Cross,
                NodeShape::Bracket,
            ][(hash01(x.s.seed, i as u64, 3) * 5.0) as usize % 5],
            other => other,
        };
        let outline = |out: &mut Vec<Primitive>, points: Vec<Point>| {
            out.push(if width > 0.0 {
                path(points, true, width, color)
            } else {
                Primitive::Polygon {
                    points,
                    fill: color,
                }
            });
        };
        if r > 0.0 {
            match shape {
                NodeShape::Circle => out.push(Primitive::Circle {
                    center: c,
                    radius: r,
                    width,
                    color,
                }),
                NodeShape::Square => outline(&mut out, rect(c, r * 0.85, r * 0.85)),
                NodeShape::Diamond => outline(&mut out, diamond(c, r)),
                NodeShape::Cross => {
                    let w = width.max(x.unit);
                    out.push(line([c[0] - r, c[1]], [c[0] + r, c[1]], w, color));
                    out.push(line([c[0], c[1] - r], [c[0], c[1] + r], w, color));
                }
                NodeShape::Bracket => brackets(&mut out, c, r, width.max(x.unit), color),
                NodeShape::Mixed => unreachable!("resolved above"),
            }
        }
        if n.point_radius > 0.0 {
            let radius = n.point_radius * x.unit;
            out.push(Primitive::Circle {
                center: c,
                radius,
                width: 0.0,
                color,
            });
        }
    }
    out
}

fn dist(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Each point to its `k` nearest neighbours within `reach`, each pair once.
fn nearest_pairs(pos: &[Point], w: f32, h: f32, reach: f32, k: usize) -> Vec<(usize, usize)> {
    let mut grid = SpatialGrid::new(w, h, reach);
    for (i, &p) in pos.iter().enumerate() {
        grid.insert(p, i);
    }
    let mut pairs = Vec::new();
    let mut near = Vec::new();
    for (i, &p) in pos.iter().enumerate() {
        near.clear();
        grid.visit(p, reach, |j| {
            let d = dist(p, pos[j]);
            if j != i && d <= reach {
                near.push((d, j));
            }
        });
        near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        pairs.extend(near.iter().take(k).map(|&(_, j)| (i.min(j), i.max(j))));
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

fn delaunay_pairs(pos: &[Point], reach: f32) -> Vec<(usize, usize)> {
    let mut tri: DelaunayTriangulation<Point2<f64>> = DelaunayTriangulation::new();
    let mut owner = Vec::with_capacity(pos.len());
    for (i, p) in pos.iter().enumerate() {
        let Ok(handle) = tri.insert(Point2::new(p[0] as f64, p[1] as f64)) else {
            continue;
        };
        // Coincident points return the existing vertex.
        if handle.index() == owner.len() {
            owner.push(i);
        }
    }
    let mut pairs: Vec<(usize, usize)> = tri
        .undirected_edges()
        .map(|e| {
            let [a, b] = e.vertices();
            let (a, b) = (owner[a.fix().index()], owner[b.fix().index()]);
            (a.min(b), a.max(b))
        })
        .filter(|&(a, b)| dist(pos[a], pos[b]) <= reach)
        .collect();
    pairs.sort_unstable();
    pairs
}

fn chain_pairs(points: &[ContourPoint], pos: &[Point], reach: f32) -> Vec<(usize, usize)> {
    let mut ids: Vec<usize> = (0..points.len()).collect();
    ids.sort_unstable_by_key(|&i| (points[i].chain, points[i].order));
    ids.windows(2)
        .filter(|w| points[w[0]].chain == points[w[1]].chain && dist(pos[w[0]], pos[w[1]]) <= reach)
        .map(|w| (w[0].min(w[1]), w[0].max(w[1])))
        .collect()
}

/// Every point to its nearest hub; hubs are strong, widely spaced points.
fn radial_pairs(pos: &[Point], reach: f32) -> Vec<(usize, usize)> {
    let mut hubs: Vec<usize> = Vec::new();
    for i in 0..pos.len() {
        if hubs.len() >= 12 {
            break;
        }
        if hubs.iter().all(|&h| dist(pos[h], pos[i]) > reach * 2.0) {
            hubs.push(i);
        }
    }
    (0..pos.len())
        .filter_map(|i| {
            let h = *hubs
                .iter()
                .min_by(|&&a, &&b| dist(pos[a], pos[i]).total_cmp(&dist(pos[b], pos[i])))?;
            (h != i && dist(pos[h], pos[i]) <= reach * 3.0).then_some((h, i))
        })
        .collect()
}

fn links(x: &Ctx) -> Vec<Primitive> {
    let l = &x.s.links;
    let reach = l.max_distance.max(0.0) * x.unit * (1.0 + x.audio.mid);
    if reach <= 0.0 || x.pos.len() < 2 {
        return Vec::new();
    }
    let pos = &x.pos;
    let pairs = match l.mode {
        LinkMode::Proximity => nearest_pairs(pos, x.w, x.h, reach, 3),
        LinkMode::Orthogonal => nearest_pairs(pos, x.w, x.h, reach, 2),
        LinkMode::Delaunay => delaunay_pairs(pos, reach),
        LinkMode::EdgeChain => chain_pairs(&x.a.points, pos, reach),
        LinkMode::Radial => radial_pairs(pos, reach),
        LinkMode::Hybrid => {
            let mut p = chain_pairs(&x.a.points, pos, reach);
            p.extend(delaunay_pairs(pos, reach * 0.6));
            p.sort_unstable();
            p.dedup();
            p
        }
    };
    let width = l.weight.max(0.0) * x.unit;
    pairs
        .into_iter()
        .filter_map(|(i, j)| {
            let score = 0.5 * (x.a.points[i].strength + x.a.points[j].strength);
            if score < l.confidence {
                return None;
            }
            let color = scale_alpha(l.style.color, 0.35 + 0.65 * score);
            let (a, b) = (pos[i], pos[j]);
            Some(if l.mode == LinkMode::Orthogonal {
                let elbow = if (i + j) % 2 == 0 {
                    [b[0], a[1]]
                } else {
                    [a[0], b[1]]
                };
                path(vec![a, elbow, b], false, width, color)
            } else {
                line(a, b, width, color)
            })
        })
        .collect()
}

/// Strongest points that are at least `apart` from one another.
fn spaced(pos: &[Point], count: usize, apart: f32) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for i in 0..pos.len() {
        if out.len() >= count {
            break;
        }
        if out.iter().all(|&j| dist(pos[i], pos[j]) >= apart) {
            out.push(i);
        }
    }
    out
}

fn arc(c: Point, r: f32, from: f32, sweep: f32) -> Vec<Point> {
    let steps = (sweep.abs() * 12.0).ceil().max(2.0) as usize;
    (0..=steps)
        .map(|k| {
            let a = from + sweep * k as f32 / steps as f32;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

fn anchors(x: &Ctx) -> Vec<Primitive> {
    let s = &x.s.anchors;
    let kinds: Vec<u8> = [s.arcs, s.boxes, s.crosshairs]
        .iter()
        .enumerate()
        .filter_map(|(k, &on)| on.then_some(k as u8))
        .collect();
    if kinds.is_empty() {
        return Vec::new();
    }
    let size = s.size.max(0.0) * x.unit * (1.0 + 0.5 * x.audio.bass);
    let width = s.weight.max(0.0) * x.unit;
    let color = s.style.color;
    let mut out = Vec::new();
    for (n, i) in spaced(&x.pos, s.count.min(256), size * 2.5)
        .into_iter()
        .enumerate()
    {
        let c = x.pos[i];
        let r = size * (0.7 + 0.6 * hash01(x.s.seed, i as u64, 4)) * x.motion.pulse(c);
        let turn = hash01(x.s.seed, i as u64, 5) * TAU + x.motion.spin();
        match kinds[n % kinds.len()] {
            0 => {
                out.push(path(arc(c, r, turn, PI * 1.3), false, width, color));
                out.push(path(
                    arc(c, r * 0.72, turn + PI, PI * 0.7),
                    false,
                    width,
                    color,
                ));
                out.push(path(
                    arc(c, r * 1.22, turn + 0.4, PI * 0.35),
                    false,
                    width,
                    color,
                ));
            }
            1 => {
                brackets(&mut out, c, r, width, color);
                out.push(path(rect(c, r * 0.62, r * 0.62), true, width * 0.6, color));
            }
            _ => {
                for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                    let inner = [c[0] + dx * r * 0.3, c[1] + dy * r * 0.3];
                    let outer = [c[0] + dx * r * 1.3, c[1] + dy * r * 1.3];
                    out.push(line(inner, outer, width, color));
                }
                out.push(Primitive::Circle {
                    center: c,
                    radius: r * 0.62,
                    width,
                    color,
                });
            }
        }
    }
    out
}

/// Where two circle outlines cross.
pub(crate) fn intersections(a: Point, ra: f32, b: Point, rb: f32) -> Option<[Point; 2]> {
    let d = dist(a, b);
    if d <= 1e-4 || d > ra + rb || d < (ra - rb).abs() {
        return None;
    }
    let along = (ra * ra - rb * rb + d * d) / (2.0 * d);
    let off = (ra * ra - along * along).max(0.0).sqrt();
    let (ux, uy) = ((b[0] - a[0]) / d, (b[1] - a[1]) / d);
    let m = [a[0] + ux * along, a[1] + uy * along];
    Some([
        [m[0] - uy * off, m[1] + ux * off],
        [m[0] + uy * off, m[1] - ux * off],
    ])
}

fn chain(x: &Ctx) -> Vec<Primitive> {
    let s = &x.s.chain;
    let count = s.count.clamp(3, 15) as usize;
    let base = s.base_radius.max(0.0) * x.unit * (1.0 + 0.35 * x.audio.beat);
    let ratio = s.ratio.clamp(0.5, 2.0);
    let angle = s.angle.to_radians() + x.motion.spin() * 0.25;
    let dir = [angle.cos(), angle.sin()];
    let mut radii = Vec::with_capacity(count);
    let mut at = Vec::with_capacity(count);
    let mut travel = 0.0;
    for i in 0..count {
        let r = base * ratio.powi(i as i32);
        if i > 0 {
            travel += (radii[i - 1] + r) * 0.72;
        }
        radii.push(r);
        at.push(travel);
    }
    let mid = s.center.unwrap_or(x.a.center);
    let circles: Vec<(Point, f32)> = at
        .iter()
        .zip(&radii)
        .map(|(&t, &r)| {
            let t = t - travel * 0.5;
            let c = [mid[0] + dir[0] * t, mid[1] + dir[1] * t];
            (c, r * x.motion.pulse(c))
        })
        .collect();
    let width = s.weight.max(0.0) * x.unit;
    let color = s.style.color;
    let mut out: Vec<Primitive> = circles
        .iter()
        .map(|&(center, radius)| Primitive::Circle {
            center,
            radius,
            width,
            color,
        })
        .collect();
    if s.intersections {
        for i in 0..count {
            for j in i + 1..count {
                let (a, b) = (circles[i], circles[j]);
                for center in intersections(a.0, a.1, b.0, b.1).into_iter().flatten() {
                    let radius = width * 2.2;
                    out.push(Primitive::Circle {
                        center,
                        radius,
                        width: 0.0,
                        color,
                    });
                }
            }
        }
    }
    out
}

fn labels(x: &Ctx) -> Vec<Primitive> {
    let s = &x.s.labels;
    let size = s.size.max(0.0) * x.unit;
    let color = s.style.color;
    let mut out = Vec::new();
    for i in spaced(&x.pos, s.count.min(512), size * 7.0) {
        let c = x.pos[i];
        // Flip the callout inward where it would run off the image.
        let width = 9.0 * crate::ADVANCE * size;
        let left = c[0] + size * 1.1 + width > x.w;
        let below = c[1] - size * 1.8 < 0.0;
        let elbow = [
            c[0] + if left { -size * 1.1 } else { size * 1.1 },
            c[1] + if below { size * 1.8 } else { -size * 1.1 },
        ];
        let corner = [if left { elbow[0] - width } else { elbow[0] }, elbow[1]];
        out.push(line(
            c,
            elbow,
            (0.6 * x.unit).max(0.5),
            scale_alpha(color, 0.6),
        ));
        // Coordinates report the underlying contour point, not the animated one.
        let p = x.a.points[i].pos;
        out.push(Primitive::Text {
            pos: corner,
            size,
            text: format!("{:04}:{:04}", p[0].round() as i32, p[1].round() as i32),
            color,
        });
    }
    out
}

fn structural_grid(x: &Ctx) -> Vec<Primitive> {
    let s = &x.s.grid;
    let cols = s.modules.clamp(1, 64) as usize;
    let cell = x.w / cols as f32;
    let rows = ((x.h / cell).round() as usize).clamp(1, 256);
    let ch = x.h / rows as f32;
    let gutter = (s.gutter.max(0.0) * x.unit).min(cell.min(ch) * 0.8);
    let width = s.weight.max(0.0) * x.unit;
    let color = s.style.color;
    let empty = s.negative_space.clamp(0.0, 1.0);
    let rnd = |i: usize, salt| hash01(x.s.seed, i as u64, salt);
    let mut out = Vec::new();
    match s.kind {
        GridKind::Measure => {
            for i in 0..=cols {
                let gx = i as f32 * cell;
                for j in 0..rows {
                    if rnd(j * (cols + 1) + i, 10) >= empty {
                        out.push(line(
                            [gx, j as f32 * ch],
                            [gx, (j + 1) as f32 * ch],
                            width,
                            color,
                        ));
                    }
                }
            }
            for j in 0..=rows {
                let gy = j as f32 * ch;
                for i in 0..cols {
                    if rnd(j * cols + i, 11) >= empty {
                        out.push(line(
                            [i as f32 * cell, gy],
                            [(i + 1) as f32 * cell, gy],
                            width,
                            color,
                        ));
                    }
                }
            }
            // Rulers: ten ticks per module along the top and left edges.
            let tick = 9.0 * x.unit;
            for i in 0..=cols * 10 {
                let t = if i % 10 == 0 {
                    tick * 2.0
                } else if i % 5 == 0 {
                    tick * 1.4
                } else {
                    tick
                };
                let gx = i as f32 * cell / 10.0;
                out.push(line([gx, 0.0], [gx, t], width, color));
            }
            for j in 0..=rows * 10 {
                let t = if j % 10 == 0 {
                    tick * 2.0
                } else if j % 5 == 0 {
                    tick * 1.4
                } else {
                    tick
                };
                let gy = j as f32 * ch / 10.0;
                out.push(line([0.0, gy], [t, gy], width, color));
            }
        }
        GridKind::Editorial => {
            for i in 0..cols {
                let (l, r) = (
                    i as f32 * cell + gutter * 0.5,
                    (i + 1) as f32 * cell - gutter * 0.5,
                );
                out.push(line([l, 0.0], [l, x.h], width, color));
                out.push(line([r, 0.0], [r, x.h], width, color));
                if rnd(i, 12) >= empty {
                    let y = (rnd(i, 13) * rows as f32).floor() * ch;
                    let bar = vec![
                        [l, y],
                        [r, y],
                        [r, y + gutter.max(width)],
                        [l, y + gutter.max(width)],
                    ];
                    out.push(Primitive::Polygon {
                        points: bar,
                        fill: scale_alpha(color, 0.6),
                    });
                }
            }
            for frac in [0.08, 0.382, 0.618, 0.92] {
                out.push(line(
                    [0.0, x.h * frac],
                    [x.w, x.h * frac],
                    width * 1.5,
                    color,
                ));
            }
        }
        GridKind::Fragment | GridKind::Data => {
            for j in 0..rows {
                for i in 0..cols {
                    let n = j * cols + i;
                    if rnd(n, 14) < empty {
                        continue;
                    }
                    let c = [(i as f32 + 0.5) * cell, (j as f32 + 0.5) * ch];
                    let (hx, hy) = ((cell - gutter) * 0.5, (ch - gutter) * 0.5);
                    let k = rect(c, hx, hy);
                    if s.kind == GridKind::Fragment {
                        let side = (rnd(n, 15) * 4.0) as usize % 4;
                        let keep = 2 + (rnd(n, 16) * 2.0) as usize;
                        let pts = (0..keep).map(|m| k[(side + m) % 4]).collect();
                        out.push(path(pts, false, width, color));
                    } else {
                        data_cell(x, &mut out, c, [hx, hy], width);
                    }
                }
            }
        }
    }
    out
}

/// A cell frame with five bars sampling luminance across it, and its mean value.
fn data_cell(x: &Ctx, out: &mut Vec<Primitive>, c: Point, half: [f32; 2], width: f32) {
    let color = x.s.grid.style.color;
    let [hx, hy] = half;
    out.push(path(rect(c, hx, hy), true, width, scale_alpha(color, 0.6)));
    let bar = hx * 2.0 / 5.0;
    let mut mean = 0.0;
    for b in 0..5 {
        let l = c[0] - hx + bar * b as f32;
        let v = x.a.field.lum[x.a.field.cell([l + bar * 0.5, c[1]])];
        mean += v / 5.0;
        let (bl, br, bot) = (l + bar * 0.2, l + bar * 0.8, c[1] + hy);
        let top = bot - hy * 0.8 * v;
        out.push(Primitive::Polygon {
            points: vec![[bl, top], [br, top], [br, bot], [bl, bot]],
            fill: scale_alpha(color, 0.7),
        });
    }
    out.push(Primitive::Text {
        pos: [c[0] - hx * 0.85, c[1] - hy * 0.45],
        size: (hy * 0.35).min(14.0 * x.unit),
        text: format!("{:03}", (mean * 255.0).round() as u32),
        color,
    });
}

fn studio(x: &Ctx) -> Vec<Primitive> {
    match x.s.studio.mode {
        StudioMode::Isolines => isolines(x),
        StudioMode::Engraving => engraving(x),
    }
}

/// Marching squares over the coarse luminance field, segments joined into paths.
fn isolines(x: &Ctx) -> Vec<Primitive> {
    let f = &x.a.field;
    let (w, h) = (f.w, f.h);
    if w < 2 || h < 2 {
        return Vec::new();
    }
    let extra = (x.audio.high * 8.0).round() as u32;
    let levels = (x.s.studio.levels.clamp(4, 32) + extra).min(32);
    let width = x.s.studio.weight.max(0.0) * x.unit;
    let color = x.s.studio.style.color;
    let shift = x.motion.flow_phase();
    let mut out = Vec::new();
    for k in 0..levels {
        let iso = (k as f32 + 0.25 + 0.75 * shift) / levels as f32;
        // Vertices live on field edges: id = cell * 2 (horizontal) or + 1 (vertical).
        let mut adj = vec![[u32::MAX; 2]; w * h * 2];
        let mut used = Vec::new();
        for cy in 0..h - 1 {
            for cx in 0..w - 1 {
                let i = cy * w + cx;
                let v = [f.lum[i], f.lum[i + 1], f.lum[i + w + 1], f.lum[i + w]];
                let case = v
                    .iter()
                    .enumerate()
                    .fold(0, |m, (b, &v)| m | ((v > iso) as usize) << b);
                if case == 0 || case == 15 {
                    continue;
                }
                let e = [i * 2, (i + 1) * 2 + 1, (i + w) * 2, i * 2 + 1]; // top right bottom left
                let saddle_high = v.iter().sum::<f32>() * 0.25 > iso;
                let segs: &[(usize, usize)] = match case {
                    1 | 14 => &[(3, 0)],
                    2 | 13 => &[(0, 1)],
                    3 | 12 => &[(3, 1)],
                    4 | 11 => &[(1, 2)],
                    6 | 9 => &[(0, 2)],
                    7 | 8 => &[(3, 2)],
                    5 if saddle_high => &[(0, 1), (2, 3)],
                    5 => &[(3, 0), (1, 2)],
                    10 if saddle_high => &[(3, 0), (1, 2)],
                    _ => &[(0, 1), (2, 3)],
                };
                for &(a, b) in segs {
                    for (from, to) in [(e[a], e[b]), (e[b], e[a])] {
                        let slot = &mut adj[from];
                        if slot[0] == u32::MAX {
                            slot[0] = to as u32;
                            used.push(from);
                        } else {
                            slot[1] = to as u32;
                        }
                    }
                }
            }
        }
        let vertex = |id: usize| {
            let (i, vertical) = (id / 2, id % 2 == 1);
            let (cx, cy) = (i % w, i / w);
            let j = if vertical { i + w } else { i + 1 };
            let t = ((iso - f.lum[i]) / (f.lum[j] - f.lum[i])).clamp(0.0, 1.0);
            let (dx, dy) = if vertical { (0.0, t) } else { (t, 0.0) };
            f.to_source(cx as f32 + dx, cy as f32 + dy)
        };
        let mut seen = vec![false; adj.len()];
        // Open paths first (start at degree-1 ends), then closed loops.
        for open in [true, false] {
            for &start in &used {
                if seen[start] || (open && adj[start][1] != u32::MAX) {
                    continue;
                }
                let mut pts = vec![vertex(start)];
                seen[start] = true;
                let mut at = start;
                while let Some(&next) = adj[at]
                    .iter()
                    .find(|&&n| n != u32::MAX && !seen[n as usize])
                {
                    at = next as usize;
                    seen[at] = true;
                    pts.push(vertex(at));
                }
                if pts.len() > 2 {
                    let closed = !open && adj[at].contains(&(start as u32));
                    out.push(path(pts, closed, width, color));
                }
            }
        }
    }
    out
}

/// Streamlines along the edge-tangent field; darker areas get heavier strokes.
fn engraving(x: &Ctx) -> Vec<Primitive> {
    let f = &x.a.field;
    let s = &x.s.studio;
    let spacing = (s.spacing.max(3.0) * x.unit).max(2.0);
    let step = (spacing * 0.5).max(f.step);
    let half = ((s.length.max(0.0) * x.unit / step) * 0.5).clamp(1.0, 200.0) as usize;
    let weight = s.weight.max(0.0) * x.unit * (1.0 + x.audio.high);
    let (cols, rows) = (
        (x.w / spacing).ceil() as usize,
        (x.h / spacing).ceil() as usize,
    );
    let flow = x.motion.flow_phase() * spacing * 2.0;
    let mut out = Vec::new();
    for j in 0..rows.min(600) {
        for i in 0..cols.min(600) {
            let n = (j * cols + i) as u64;
            let mut seed = [
                (i as f32 + hash01(x.s.seed, n, 20)) * spacing,
                (j as f32 + hash01(x.s.seed, n, 21)) * spacing,
            ];
            let d = f.dir[f.cell(seed)];
            seed = [seed[0] + d[0] * flow, seed[1] + d[1] * flow];
            let inside = |p: Point| p[0] >= 0.0 && p[1] >= 0.0 && p[0] < x.w && p[1] < x.h;
            if !inside(seed) {
                continue;
            }
            let dark = 1.0 - f.lum[f.cell(seed)];
            if dark < 0.12 {
                continue;
            }
            let trace = |sign: f32| {
                let mut p = seed;
                let mut prev = [d[0] * sign, d[1] * sign];
                let mut pts = Vec::with_capacity(half);
                for _ in 0..half {
                    let mut v = f.dir[f.cell(p)];
                    // The field is a line field: keep heading the same way.
                    if v[0] * prev[0] + v[1] * prev[1] < 0.0 {
                        v = [-v[0], -v[1]];
                    }
                    p = [p[0] + v[0] * step, p[1] + v[1] * step];
                    if !inside(p) {
                        break;
                    }
                    prev = v;
                    pts.push(p);
                }
                pts
            };
            let mut pts = trace(-1.0);
            pts.reverse();
            pts.push(seed);
            pts.extend(trace(1.0));
            if pts.len() > 1 {
                out.push(path(pts, false, weight * (0.3 + 1.2 * dark), s.style.color));
            }
        }
    }
    out
}
