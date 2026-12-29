//! Pen-plotter renderings as polylines in millimetres.

use crate::{color, slug, Error, Image, Ink, MAX_INKS};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Points in millimetres, origin top left.
pub type Polyline = Vec<[f32; 2]>;

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum PlotStyle {
    #[default]
    Hatch,
    CrossHatch,
    Stipple,
    Contour,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlotSettings {
    /// 1 to [`MAX_INKS`] pens; each becomes a layer.
    pub inks: Vec<Ink>,
    pub paper: [u8; 3],
    pub style: PlotStyle,
    /// Page width; height follows the image aspect. Margins are inside it.
    pub width_mm: f32,
    pub margin_mm: f32,
    pub pen_mm: f32,
    /// Line pitch for a solid tone (hatching), or dot pitch (stipple). Raised
    /// if needed to keep at most 2000 lines or dots along the long side.
    pub spacing_mm: f32,
    /// Hatch angle of the first ink; each later ink adds 30 degrees.
    pub angle_deg: f32,
    /// Number of iso-lines per ink for [`PlotStyle::Contour`], 1..=32.
    pub contour_levels: u32,
    pub ink_economy: f32,
    /// Reorder paths to shorten pen-up travel.
    pub optimize: bool,
    /// Stipple jitter.
    pub seed: u32,
}

impl Default for PlotSettings {
    fn default() -> Self {
        PlotSettings {
            inks: vec![Ink::new("Black", [0x14, 0x14, 0x14])],
            paper: [255, 255, 255],
            style: PlotStyle::Hatch,
            width_mm: 200.0,
            margin_mm: 10.0,
            pen_mm: 0.3,
            spacing_mm: 0.8,
            angle_deg: 45.0,
            contour_levels: 8,
            ink_economy: 0.0,
            optimize: true,
            seed: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlotLayer {
    pub ink: Ink,
    pub paths: Vec<Polyline>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drawing {
    pub width_mm: f32,
    pub height_mm: f32,
    pub pen_mm: f32,
    pub paper: [u8; 3],
    pub layers: Vec<PlotLayer>,
}

/// A coverage plane addressed in millimetres over the drawable area.
struct Field<'a> {
    cov: &'a [u8],
    w: usize,
    h: usize,
    /// drawable size in mm
    dw: f32,
    dh: f32,
}

impl Field<'_> {
    /// Bilinear coverage in 0..=1; zero outside the drawable area.
    fn at(&self, x: f32, y: f32) -> f32 {
        if x < 0.0 || y < 0.0 || x > self.dw || y > self.dh {
            return 0.0;
        }
        let fx = (x / self.dw * self.w as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = (y / self.dh * self.h as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let p = |x: usize, y: usize| f32::from(self.cov[y * self.w + x]) / 255.0;
        let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
        let bot = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
        top * (1.0 - ty) + bot * ty
    }
}

fn finite_or(v: f32, d: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        d
    }
}

pub fn plot(src: &Image, s: &PlotSettings) -> Result<Drawing, Error> {
    let n = s.inks.len();
    if !(1..=MAX_INKS).contains(&n) {
        return Err(Error::InkCount { got: n, min: 1, max: MAX_INKS });
    }
    color::check_image(src)?;
    let width = finite_or(s.width_mm, 200.0).clamp(10.0, 5000.0);
    let margin = finite_or(s.margin_mm, 0.0).clamp(0.0, width * 0.4);
    let dw = width - 2.0 * margin;
    // extreme aspect ratios are squashed rather than producing an unbounded page
    let dh = (dw * src.height as f32 / src.width as f32).clamp(1.0, 5000.0);
    let pen = finite_or(s.pen_mm, 0.3).clamp(0.05, 10.0);
    let spacing = finite_or(s.spacing_mm, 0.8).max(dw.max(dh) / 2000.0).clamp(0.1, 100.0);
    let angle = finite_or(s.angle_deg, 45.0);

    let planes = color::unmix(src, s.paper, &s.inks, s.ink_economy);
    let layers = planes
        .iter()
        .zip(&s.inks)
        .enumerate()
        .map(|(i, (cov, ink))| {
            let f = Field { cov, w: src.width as usize, h: src.height as usize, dw, dh };
            let a = angle + 30.0 * i as f32;
            let mut paths = match s.style {
                PlotStyle::Hatch => hatch(&f, spacing, a, |c| c),
                PlotStyle::CrossHatch => {
                    let mut p = hatch(&f, spacing, a, |c| (c * 2.0).min(1.0));
                    p.extend(hatch(&f, spacing, a + 90.0, |c| c * 2.0 - 1.0));
                    p
                }
                PlotStyle::Stipple => {
                    stipple(&f, spacing, pen, s.seed.wrapping_add(i as u32 * 7919))
                }
                PlotStyle::Contour => contour(&f, spacing, s.contour_levels.clamp(1, 32)),
            };
            for p in paths.iter_mut().flatten() {
                p[0] += margin;
                p[1] += margin;
            }
            if s.optimize {
                paths = order_paths(paths);
            }
            PlotLayer { ink: ink.clone(), paths }
        })
        .collect();
    Ok(Drawing {
        width_mm: width,
        height_mm: dh + 2.0 * margin,
        pen_mm: pen,
        paper: s.paper,
        layers,
    })
}

/// Parallel lines whose density follows tone: line `k` only draws where the
/// tone exceeds its threshold, and thresholds cycle in bit-reversed order.
fn hatch(f: &Field, spacing: f32, angle: f32, tone: impl Fn(f32) -> f32) -> Vec<Polyline> {
    const T: [f32; 8] = [0.5, 4.5, 2.5, 6.5, 1.5, 5.5, 3.5, 7.5];
    let (sin, cos) = angle.to_radians().sin_cos();
    let (cx, cy) = (f.dw / 2.0, f.dh / 2.0);
    let half = (cx * cx + cy * cy).sqrt();
    let lines = (half / spacing).ceil() as i32;
    let step = (spacing / 2.0).min(1.0);
    let steps = (2.0 * half / step).ceil() as i32;
    let mut out = Vec::new();
    for k in -lines..=lines {
        let off = k as f32 * spacing;
        let thr = T[k.rem_euclid(8) as usize] / 8.0;
        let point = |i: i32| {
            let t = i as f32 * step - half;
            [cx + t * cos - off * sin, cy + t * sin + off * cos]
        };
        let mut run: Option<([f32; 2], [f32; 2])> = None;
        for i in 0..=steps {
            let p = point(i);
            if tone(f.at(p[0], p[1])) > thr {
                run = Some((run.map_or(p, |r| r.0), p));
            } else if let Some((a, b)) = run.take() {
                if a != b {
                    out.push(vec![a, b]);
                }
            }
        }
        if let Some((a, b)) = run {
            if a != b {
                out.push(vec![a, b]);
            }
        }
    }
    out
}

/// Error-diffused dots on a jittered grid. Each dot is a very short stroke.
fn stipple(f: &Field, spacing: f32, pen: f32, seed: u32) -> Vec<Polyline> {
    let cols = ((f.dw / spacing) as usize).max(1);
    let rows = ((f.dh / spacing) as usize).max(1);
    let (sx, sy) = (f.dw / cols as f32, f.dh / rows as f32);
    let mut rnd = grit_core::Mulberry::new(seed);
    let mut err = vec![0.0f32; cols + 2];
    let mut next = vec![0.0f32; cols + 2];
    let mut out = Vec::new();
    let dash = (pen * 0.1).min(sx / 4.0);
    for y in 0..rows {
        let rev = y & 1 == 1;
        for n in 0..cols {
            let x = if rev { cols - 1 - n } else { n };
            let (px, py) = ((x as f32 + 0.5) * sx, (y as f32 + 0.5) * sy);
            let v = f.at(px, py) + err[x + 1];
            let on = v > 0.5;
            let e = v - if on { 1.0 } else { 0.0 };
            let (ahead, behind) = if rev { (x, x + 2) } else { (x + 2, x) };
            err[ahead] += e * 7.0 / 16.0;
            next[behind] += e * 3.0 / 16.0;
            next[x + 1] += e * 5.0 / 16.0;
            next[ahead] += e / 16.0;
            // drawn for every cell so dot positions do not depend on tone elsewhere
            let jx = (rnd.next() as f32 - 0.5) * sx * 0.5;
            let jy = (rnd.next() as f32 - 0.5) * sy * 0.5;
            if on && f.at(px, py) > 0.01 {
                out.push(vec![[px + jx - dash / 2.0, py + jy], [px + jx + dash / 2.0, py + jy]]);
            }
        }
        std::mem::swap(&mut err, &mut next);
        next.fill(0.0);
    }
    out
}

/// Marching squares over the tone field, segments chained into polylines.
fn contour(f: &Field, spacing: f32, levels: u32) -> Vec<Polyline> {
    let long = f.dw.max(f.dh);
    let cell = (spacing / 2.0).max(long / 1000.0);
    let nx = (f.dw / cell).ceil() as usize + 1;
    let ny = (f.dh / cell).ceil() as usize + 1;
    let (sx, sy) = (f.dw / (nx - 1) as f32, f.dh / (ny - 1) as f32);
    // a ring of zeros outside closes contours that reach the border
    let (gw, gh) = (nx + 2, ny + 2);
    let mut g = vec![0.0f32; gw * gh];
    for y in 0..ny {
        for x in 0..nx {
            g[(y + 1) * gw + x + 1] =
                f.at((x as f32 * sx).min(f.dw), (y as f32 * sy).min(f.dh));
        }
    }
    let mut out = Vec::new();
    for l in 0..levels {
        let iso = (l as f32 + 0.5) / levels as f32;
        // edge id: 2 * node index, +1 for the vertical edge below the node
        let point = |e: usize| {
            let (i, vert) = (e / 2, e & 1);
            let j = if vert == 1 { i + gw } else { i + 1 };
            let t = ((iso - g[i]) / (g[j] - g[i])).clamp(0.0, 1.0);
            let (mut x, mut y) = ((i % gw) as f32, (i / gw) as f32);
            if vert == 1 {
                y += t;
            } else {
                x += t;
            }
            [((x - 1.0) * sx).clamp(0.0, f.dw), ((y - 1.0) * sy).clamp(0.0, f.dh)]
        };
        let mut segs: Vec<[usize; 2]> = Vec::new();
        for y in 0..gh - 1 {
            for x in 0..gw - 1 {
                let i = y * gw + x;
                let c = [g[i], g[i + 1], g[i + gw + 1], g[i + gw]].map(|v| v > iso);
                let edges = [2 * i, 2 * (i + 1) + 1, 2 * (i + gw), 2 * i + 1];
                let cut: Vec<usize> =
                    (0..4).filter(|&k| c[k] != c[(k + 1) % 4]).map(|k| edges[k]).collect();
                match cut[..] {
                    [a, b] => segs.push([a, b]),
                    [t, r, b, l] => {
                        let mid = (g[i] + g[i + 1] + g[i + gw] + g[i + gw + 1]) / 4.0;
                        if (mid > iso) == c[0] {
                            segs.extend([[t, r], [b, l]]);
                        } else {
                            segs.extend([[t, l], [r, b]]);
                        }
                    }
                    _ => {}
                }
            }
        }
        out.extend(chain(&segs).into_iter().map(|ids| {
            ids.into_iter().map(point).collect::<Polyline>()
        }));
    }
    out
}

/// Join segments that share an edge id. Every id has at most two segments.
fn chain(segs: &[[usize; 2]]) -> Vec<Vec<usize>> {
    let mut adj: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (s, e) in segs.iter().enumerate() {
        for &v in e {
            adj.entry(v).or_default().push(s);
        }
    }
    let mut used = vec![false; segs.len()];
    let mut out = Vec::new();
    for s in 0..segs.len() {
        if used[s] {
            continue;
        }
        used[s] = true;
        let mut line = segs[s].to_vec();
        for _ in 0..2 {
            while let Some(&end) = line.last() {
                let Some(&next) = adj[&end].iter().find(|&&t| !used[t]) else {
                    break;
                };
                used[next] = true;
                let [a, b] = segs[next];
                line.push(if a == end { b } else { a });
            }
            line.reverse();
        }
        out.push(line);
    }
    out
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

/// Total pen-up distance, starting from the origin.
pub fn pen_travel(paths: &[Polyline]) -> f64 {
    let mut at = [0.0, 0.0];
    let mut total = 0.0;
    for p in paths {
        if let (Some(&a), Some(&b)) = (p.first(), p.last()) {
            total += f64::from(dist2(at, a).sqrt());
            at = b;
        }
    }
    total
}

/// Greedy nearest-endpoint ordering; paths may be reversed. Never returns an
/// order with more travel than the input. Empty paths are dropped.
pub fn order_paths(paths: Vec<Polyline>) -> Vec<Polyline> {
    let paths: Vec<Polyline> = paths.into_iter().filter(|p| !p.is_empty()).collect();
    if paths.len() < 2 {
        return paths;
    }
    let ends: Vec<[f32; 2]> = paths
        .iter()
        .flat_map(|p| [p[0], p[p.len() - 1]])
        .collect();
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for e in &ends {
        for c in 0..2 {
            lo[c] = lo[c].min(e[c]);
            hi[c] = hi[c].max(e[c]);
        }
    }
    let extent = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-3);
    let side = ((paths.len() as f32).sqrt().ceil() as i32).clamp(1, 512);
    let size = extent / side as f32;
    let cell = |p: [f32; 2]| {
        [0, 1].map(|c| (((p[c] - lo[c]) / size) as i32).clamp(0, side - 1))
    };
    let mut grid: Vec<Vec<usize>> = vec![Vec::new(); (side * side) as usize];
    for (i, &e) in ends.iter().enumerate() {
        let c = cell(e);
        grid[(c[1] * side + c[0]) as usize].push(i);
    }
    let mut order = Vec::with_capacity(paths.len());
    let mut used = vec![false; paths.len()];
    let mut at = [0.0f32, 0.0];
    for _ in 0..paths.len() {
        let c = cell(at);
        let mut best: Option<(f32, usize)> = None;
        for r in 0..side {
            // a hit in ring r can still be beaten only by rings closer than it
            if let Some((d, _)) = best {
                if d.sqrt() <= (r - 1).max(0) as f32 * size {
                    break;
                }
            }
            for y in (c[1] - r).max(0)..=(c[1] + r).min(side - 1) {
                let edge = (y - c[1]).abs() == r;
                let stride = if edge || r == 0 { 1 } else { 2 * r };
                let mut x = c[0] - r;
                while x <= c[0] + r {
                    if x >= 0 && x < side {
                        let bucket = &mut grid[(y * side + x) as usize];
                        bucket.retain(|&e| !used[e / 2]);
                        for &e in bucket.iter() {
                            let d = dist2(at, ends[e]);
                            if best.is_none_or(|(bd, be)| d < bd || (d == bd && e < be)) {
                                best = Some((d, e));
                            }
                        }
                    }
                    x += stride;
                }
            }
        }
        let Some((_, e)) = best else { break };
        used[e / 2] = true;
        at = ends[e ^ 1];
        order.push(e);
    }
    let sorted: Vec<Polyline> = order
        .iter()
        .map(|&e| {
            let mut p = paths[e / 2].clone();
            if e & 1 == 1 {
                p.reverse();
            }
            p
        })
        .collect();
    if sorted.len() == paths.len() && pen_travel(&sorted) <= pen_travel(&paths) {
        sorted
    } else {
        paths
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\u{fffe}' | '\u{ffff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

impl Drawing {
    /// SVG in millimetres with one Inkscape layer per ink. Layer labels start
    /// with the 1-based layer number, which plotter tools use for selection.
    pub fn to_svg(&self) -> String {
        let (w, h) = (self.width_mm, self.height_mm);
        let mut s = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:inkscape=\"http://www.inkscape.org/namespaces/inkscape\" \
             width=\"{w:.3}mm\" height=\"{h:.3}mm\" viewBox=\"0 0 {w:.3} {h:.3}\">\n"
        );
        for (i, l) in self.layers.iter().enumerate() {
            let [r, g, b] = l.ink.color;
            let n = i + 1;
            let _ = writeln!(
                s,
                "<g inkscape:groupmode=\"layer\" id=\"layer{n}-{}\" inkscape:label=\"{n} {}\" \
                 fill=\"none\" stroke=\"#{r:02x}{g:02x}{b:02x}\" stroke-width=\"{:.3}\" \
                 stroke-linecap=\"round\" stroke-linejoin=\"round\" style=\"mix-blend-mode:multiply\">",
                slug(&l.ink.name),
                xml_escape(&l.ink.name),
                self.pen_mm
            );
            for p in l.paths.iter().filter(|p| p.len() > 1) {
                s.push_str("<path d=\"");
                for (k, pt) in p.iter().enumerate() {
                    let c = if k == 0 { 'M' } else { 'L' };
                    let _ = write!(s, "{c}{:.3} {:.3}", pt[0], pt[1]);
                }
                s.push_str("\"/>\n");
            }
            s.push_str("</g>\n");
        }
        s.push_str("</svg>\n");
        s
    }

    /// A quick aliased raster with 1 px strokes, `width` pixels wide (both
    /// sides capped at 4096). Strokes replace what is under them.
    pub fn preview(&self, width: u32) -> Image {
        let w = width.clamp(1, 4096);
        let k = w as f32 / self.width_mm.max(1e-3);
        let h = ((self.height_mm * k).round() as u32).clamp(1, 4096);
        let [r, g, b] = self.paper;
        let mut img = Image::filled(w, h, [r, g, b, 255]);
        for l in &self.layers {
            let [r, g, b] = l.ink.color;
            for p in &l.paths {
                for seg in p.windows(2) {
                    let a = [seg[0][0] * k, seg[0][1] * k];
                    let d = [seg[1][0] * k - a[0], seg[1][1] * k - a[1]];
                    let n = d[0].abs().max(d[1].abs()).ceil().clamp(1.0, 8192.0) as u32;
                    for i in 0..=n {
                        let t = i as f32 / n as f32;
                        let (x, y) = (a[0] + d[0] * t, a[1] + d[1] * t);
                        if x >= 0.0 && y >= 0.0 && (x as u32) < w && (y as u32) < h {
                            img.put(x as u32, y as u32, [r, g, b, 255]);
                        }
                    }
                }
            }
        }
        img
    }
}
