//! Raster compositing (tiny-skia coverage, W3C blend maths) and SVG export.

use std::fmt::Write;
use std::sync::Mutex;

use grit_types::{BlendMode, Image, Layer, Point, Primitive, Rgba};
use tiny_skia::{
    FillRule, LineCap, LineJoin, Paint, Path, PathBuilder, PixmapMut, Stroke, Transform,
};

use crate::font::{stroke_width, text_strokes, ADVANCE};

fn poly_path(pb: &mut PathBuilder, points: &[Point], closed: bool) {
    let Some(first) = points.first() else { return };
    pb.move_to(first[0], first[1]);
    for p in &points[1..] {
        pb.line_to(p[0], p[1]);
    }
    if closed {
        pb.close();
    }
}

/// Height of one raster band. Fixed, so output does not depend on core count.
const BAND: usize = 128;

/// Conservative output-pixel box of a primitive: x0, y0, x1, y1.
fn bounds(p: &Primitive, sx: f32, sy: f32) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    let mut add = |q: Point, r: f32| {
        b = [
            b[0].min(q[0] - r),
            b[1].min(q[1] - r),
            b[2].max(q[0] + r),
            b[3].max(q[1] + r),
        ];
    };
    match p {
        Primitive::Line { a, b, width, .. } => {
            add(*a, *width);
            add(*b, *width);
        }
        Primitive::Polyline { points, width, .. } => points.iter().for_each(|&q| add(q, *width)),
        Primitive::Polygon { points, .. } => points.iter().for_each(|&q| add(q, 0.0)),
        Primitive::Circle {
            center,
            radius,
            width,
            ..
        } => add(*center, radius + width),
        Primitive::Text {
            pos, size, text, ..
        } => {
            add(*pos, *size);
            add(
                [
                    pos[0] + text.chars().count() as f32 * ADVANCE * size,
                    pos[1],
                ],
                *size,
            );
        }
    }
    [
        b[0] * sx - 2.0,
        b[1] * sy - 2.0,
        b[2] * sx + 2.0,
        b[3] * sy + 2.0,
    ]
}

struct Canvas<'a> {
    pix: PixmapMut<'a>,
    scale: Transform,
}

impl Canvas<'_> {
    fn fill(&mut self, path: Option<Path>, color: Rgba) {
        let Some(path) = path else { return };
        self.pix
            .fill_path(&path, &paint(color), FillRule::Winding, self.scale, None);
    }

    fn stroke(&mut self, path: Option<Path>, width: f32, color: Rgba) {
        let Some(path) = path else { return };
        if width.is_nan() || width <= 0.0 {
            return;
        }
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        self.pix
            .stroke_path(&path, &paint(color), &stroke, self.scale, None);
    }

    fn draw(&mut self, p: &Primitive) {
        let mut pb = PathBuilder::new();
        match p {
            Primitive::Line { a, b, width, color } => {
                poly_path(&mut pb, &[*a, *b], false);
                self.stroke(pb.finish(), *width, *color);
            }
            Primitive::Polyline {
                points,
                closed,
                width,
                color,
            } => {
                poly_path(&mut pb, points, *closed);
                self.stroke(pb.finish(), *width, *color);
            }
            Primitive::Polygon { points, fill } => {
                poly_path(&mut pb, points, true);
                self.fill(pb.finish(), *fill);
            }
            Primitive::Circle {
                center,
                radius,
                width,
                color,
            } => {
                let path = PathBuilder::from_circle(center[0], center[1], *radius);
                if *width > 0.0 {
                    self.stroke(path, *width, *color);
                } else {
                    self.fill(path, *color);
                }
            }
            Primitive::Text {
                pos,
                size,
                text,
                color,
            } => {
                for s in text_strokes(*pos, *size, text) {
                    poly_path(&mut pb, &s, false);
                }
                self.stroke(pb.finish(), stroke_width(*size), *color);
            }
        }
    }
}

fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], c[3]);
    p.anti_alias = true;
    p
}

/// Separable blend functions on straight colour, 0..=1.
fn channel(mode: BlendMode, b: f32, s: f32) -> f32 {
    use BlendMode::*;
    let screen = |a: f32, c: f32| a + c - a * c;
    let hard = |b: f32, s: f32| {
        if s <= 0.5 {
            b * 2.0 * s
        } else {
            screen(b, 2.0 * s - 1.0)
        }
    };
    match mode {
        Normal | Luminosity => s,
        Screen => screen(b, s),
        Multiply => b * s,
        Overlay => hard(s, b),
        HardLight => hard(b, s),
        SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        ColorDodge => {
            if b <= 0.0 {
                0.0
            } else if s >= 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        ColorBurn => {
            if b >= 1.0 {
                1.0
            } else if s <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        Lighten => b.max(s),
        Darken => b.min(s),
        Difference => (b - s).abs(),
        Exclusion => b + s - 2.0 * b * s,
    }
}

fn blend(mode: BlendMode, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    if mode != BlendMode::Luminosity {
        return [0, 1, 2].map(|i| channel(mode, b[i], s[i]));
    }
    // Backdrop hue and saturation, source luminance, clipped back into gamut.
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let l = lum(s);
    let d = l - lum(b);
    let mut c = b.map(|v| v + d);
    let lo = c[0].min(c[1]).min(c[2]);
    let hi = c[0].max(c[1]).max(c[2]);
    if lo < 0.0 {
        c = c.map(|v| l + (v - l) * l / (l - lo));
    }
    if hi > 1.0 {
        c = c.map(|v| l + (v - l) * (1.0 - l) / (hi - l));
    }
    c
}

/// Composite one premultiplied layer pixel over a straight RGBA destination.
fn over(dst: &mut [u8], src: [u8; 4], mode: BlendMode, opacity: f32) {
    let sa = src[3] as f32;
    let a_s = sa / 255.0 * opacity;
    let cs = [0, 1, 2].map(|i| (src[i] as f32 / sa).min(1.0));
    let a_b = dst[3] as f32 / 255.0;
    let cb = [0, 1, 2].map(|i| dst[i] as f32 / 255.0);
    let mixed = blend(mode, cb, cs);
    let a_o = a_s + a_b * (1.0 - a_s);
    if a_o <= 0.0 {
        return;
    }
    for i in 0..3 {
        let c = a_s * (1.0 - a_b) * cs[i] + a_s * a_b * mixed[i] + (1.0 - a_s) * a_b * cb[i];
        dst[i] = (c / a_o * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
    }
    dst[3] = (a_o * 255.0 + 0.5) as u8;
}

/// Nearest-neighbour resize.
fn resize(img: &Image, w: u32, h: u32) -> Image {
    if (w, h) == (img.width, img.height) {
        return img.clone();
    }
    let xs: Vec<usize> = (0..w as u64)
        .map(|x| (x * img.width as u64 / w as u64) as usize)
        .collect();
    let mut data = Vec::with_capacity(w as usize * h as usize * 4);
    for y in 0..h as u64 {
        let sy = (y * img.height as u64 / h as u64) as usize * img.width as usize;
        for &sx in &xs {
            let i = (sy + sx) * 4;
            data.extend_from_slice(&img.data[i..i + 4]);
        }
    }
    Image {
        width: w,
        height: h,
        data,
    }
}

/// Draw every layer into one horizontal band of the output, starting at row `y0`.
fn render_band(
    out: &mut [u8],
    w: usize,
    y0: usize,
    layers: &[(&Layer, Vec<[f32; 4]>)],
    sx: f32,
    sy: f32,
) {
    let h = out.len() / (w * 4);
    let mut scratch = vec![0u8; out.len()];
    for (layer, boxes) in layers {
        let mut dirty = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let Some(pix) = PixmapMut::from_bytes(&mut scratch, w as u32, h as u32) else {
            return;
        };
        let scale = Transform::from_row(sx, 0.0, 0.0, sy, 0.0, -(y0 as f32));
        let mut canvas = Canvas { pix, scale };
        for (p, b) in layer.primitives.iter().zip(boxes) {
            if b[3] >= y0 as f32 && b[1] <= (y0 + h) as f32 {
                dirty = [
                    dirty[0].min(b[0]),
                    dirty[1].min(b[1]),
                    dirty[2].max(b[2]),
                    dirty[3].max(b[3]),
                ];
                canvas.draw(p);
            }
        }
        let x0 = dirty[0].clamp(0.0, w as f32) as usize;
        let x1 = (dirty[2].clamp(0.0, w as f32).ceil() as usize).max(x0);
        let top = (dirty[1] - y0 as f32).clamp(0.0, h as f32) as usize;
        let bottom = (dirty[3] - y0 as f32).clamp(0.0, h as f32).ceil() as usize;
        for y in top..bottom {
            let span = (y * w + x0) * 4..(y * w + x1) * 4;
            // Geometry is sparse, so only covered pixels pay for blending.
            let src_row = scratch[span.clone()].as_chunks_mut::<4>().0;
            let dst_row = out[span].as_chunks_mut::<4>().0;
            for (src, dst) in src_row.iter_mut().zip(dst_row) {
                if src[3] != 0 {
                    over(dst, *src, layer.blend, layer.opacity.min(1.0));
                    src.fill(0);
                }
            }
        }
    }
}

/// Render `layers` over `base`. The output is `base` size times `scale`
/// (clamped to 1..=16384 pixels a side); primitives scale with it.
pub fn composite(base: &Image, layers: &[Layer], scale: f32) -> Image {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    if base.width == 0 || base.height == 0 {
        return base.clone();
    }
    let side = |v: u32| ((v as f32 * scale).round() as u32).clamp(1, 16384);
    let (w, h) = (side(base.width), side(base.height));
    let mut out = resize(base, w, h);
    let (sx, sy) = (w as f32 / base.width as f32, h as f32 / base.height as f32);
    let visible: Vec<(&Layer, Vec<[f32; 4]>)> = layers
        .iter()
        .filter(|l| l.opacity > 0.0)
        .map(|l| (l, l.primitives.iter().map(|p| bounds(p, sx, sy)).collect()))
        .collect();
    if visible.is_empty() {
        return out;
    }
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(16);
    let w = w as usize;
    let bands = Mutex::new(out.data.chunks_mut(w * 4 * BAND).enumerate());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let next = bands.lock().unwrap_or_else(|e| e.into_inner()).next();
                let Some((i, band)) = next else { break };
                render_band(band, w, i * BAND, &visible, sx, sy);
            });
        }
    });
    out
}

fn css_blend(mode: BlendMode) -> &'static str {
    use BlendMode::*;
    match mode {
        Normal => "normal",
        Screen => "screen",
        Multiply => "multiply",
        Overlay => "overlay",
        SoftLight => "soft-light",
        HardLight => "hard-light",
        ColorDodge => "color-dodge",
        ColorBurn => "color-burn",
        Lighten => "lighten",
        Darken => "darken",
        Difference => "difference",
        Exclusion => "exclusion",
        Luminosity => "luminosity",
    }
}

fn ink(attr: &str, c: Rgba) -> String {
    let mut s = format!("{attr}=\"#{:02x}{:02x}{:02x}\"", c[0], c[1], c[2]);
    if c[3] != 255 {
        let _ = write!(s, " {attr}-opacity=\"{:.3}\"", c[3] as f32 / 255.0);
    }
    s
}

fn path_data(d: &mut String, points: &[Point], closed: bool) {
    for (i, p) in points.iter().enumerate() {
        let _ = write!(
            d,
            "{}{:.2} {:.2}",
            if i == 0 { 'M' } else { 'L' },
            p[0],
            p[1]
        );
    }
    if closed {
        d.push('Z');
    }
}

fn svg_primitive(out: &mut String, p: &Primitive) {
    let stroked = |out: &mut String, d: &str, width: f32, color: Rgba| {
        if width > 0.0 && !d.is_empty() {
            let _ = writeln!(
                out,
                "<path d=\"{d}\" {} stroke-width=\"{width:.2}\"/>",
                ink("stroke", color)
            );
        }
    };
    let mut d = String::new();
    match p {
        Primitive::Line { a, b, width, color } => {
            path_data(&mut d, &[*a, *b], false);
            stroked(out, &d, *width, *color);
        }
        Primitive::Polyline {
            points,
            closed,
            width,
            color,
        } => {
            path_data(&mut d, points, *closed);
            stroked(out, &d, *width, *color);
        }
        Primitive::Polygon { points, fill } => {
            path_data(&mut d, points, true);
            let _ = writeln!(
                out,
                "<path d=\"{d}\" {} stroke=\"none\"/>",
                ink("fill", *fill)
            );
        }
        Primitive::Circle {
            center,
            radius,
            width,
            color,
        } => {
            let paint = if *width > 0.0 {
                format!("{} stroke-width=\"{width:.2}\"", ink("stroke", *color))
            } else {
                format!("{} stroke=\"none\"", ink("fill", *color))
            };
            let _ = writeln!(
                out,
                "<circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{radius:.2}\" {paint}/>",
                center[0], center[1]
            );
        }
        // Outlined with the built-in font so SVG and raster output match.
        Primitive::Text {
            pos,
            size,
            text,
            color,
        } => {
            for s in text_strokes(*pos, *size, text) {
                path_data(&mut d, &s, false);
            }
            stroked(out, &d, stroke_width(*size), *color);
        }
    }
}

/// Standalone transparent SVG of the overlay, in source-pixel coordinates.
pub fn to_svg(layers: &[Layer], width: u32, height: u32) -> String {
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" \
         viewBox=\"0 0 {width} {height}\" fill=\"none\" stroke-linecap=\"round\" \
         stroke-linejoin=\"round\">\n"
    );
    for l in layers {
        let _ = writeln!(
            out,
            "<g id=\"{}\" opacity=\"{:.3}\" style=\"mix-blend-mode:{}\">",
            l.name,
            l.opacity.clamp(0.0, 1.0),
            css_blend(l.blend)
        );
        for p in &l.primitives {
            svg_primitive(&mut out, p);
        }
        out.push_str("</g>\n");
    }
    out.push_str("</svg>\n");
    out
}
