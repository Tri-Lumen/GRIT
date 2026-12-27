//! Glyph rasterisation with the bundled faces (see `assets/LICENSES.txt`).

use crate::{hex, AsciiSettings, Grid};
use ab_glyph::{point, Font, FontRef, GlyphId, PxScale};
use grit_core::Image;
use std::collections::HashMap;
use std::sync::OnceLock;

/// Per-side limit of the output, matching the HTML's canvas limit.
const LIMIT: f64 = 8192.0;

/// DejaVu Sans Mono first, then GNU Unifont for what it lacks.
fn fonts() -> &'static [FontRef<'static>; 3] {
    static F: OnceLock<[FontRef<'static>; 3]> = OnceLock::new();
    F.get_or_init(|| {
        let load = |b: &'static [u8]| FontRef::try_from_slice(b).expect("bundled font");
        [
            load(include_bytes!("../assets/DejaVuSansMono.ttf")),
            load(include_bytes!("../assets/unifont-subset.otf")),
            load(include_bytes!("../assets/unifont-upper-subset.otf")),
        ]
    })
}

fn lookup(c: char) -> Option<(&'static FontRef<'static>, GlyphId)> {
    fonts().iter().find_map(|f| {
        let id = f.glyph_id(c);
        (id.0 != 0).then_some((f, id))
    })
}

/// Characters of `ramp` that no bundled face can draw (they render blank).
pub fn missing_glyphs(ramp: &[char]) -> Vec<char> {
    ramp.iter()
        .copied()
        .filter(|&c| !c.is_whitespace() && lookup(c).is_none())
        .collect()
}

fn em(f: &FontRef) -> f64 {
    f.units_per_em().map_or(1000.0, f64::from)
}

fn advance(c: char, fsize: f64) -> f64 {
    lookup(c).map_or(fsize * 0.6, |(f, id)| {
        f64::from(f.h_advance_unscaled(id)) / em(f) * fsize
    })
}

fn font_size(a: &AsciiSettings) -> f64 {
    if a.fsize.is_finite() {
        a.fsize.clamp(1.0, 256.0)
    } else {
        12.0
    }
}

/// `(width, height)` of one character cell at 1x. The width is that of the
/// widest glyph the ramp can draw, so double-width scripts stay on the grid.
pub(crate) fn cell_size(a: &AsciiSettings) -> (f64, f64) {
    let fsize = font_size(a);
    let cw = if a.is_braille() {
        advance('\u{28ff}', fsize)
    } else {
        a.chars()
            .into_iter()
            .map(|c| advance(c, fsize))
            .fold(advance('M', fsize), f64::max)
    };
    (cw.max(1.0), (fsize * a.lh).max(1.0))
}

/// Coverage of one glyph, positioned relative to its pen position's whole pixel.
struct Bitmap {
    x: i64,
    y: i64,
    w: usize,
    cov: Vec<u8>,
}

const SUB: f64 = 4.0;

/// Braille is drawn as raised dots only: Unifont also inks the unraised
/// positions, which greys out the whole picture. `w` and `h` are the em box,
/// `top` its offset from the pen position.
fn braille(bits: u32, w: f64, h: f64, top: f64, fx: f64, fy: f64) -> Bitmap {
    const DOTS: [(f64, f64); 8] = [
        (0., 0.),
        (0., 1.),
        (0., 2.),
        (1., 0.),
        (1., 1.),
        (1., 2.),
        (0., 3.),
        (1., 3.),
    ];
    let y0 = (top + fy).floor();
    let (bw, bh) = (w.ceil() as usize + 2, h.ceil() as usize + 2);
    let mut cov = vec![0u8; bw * bh];
    let radius = (w / 4.0).min(h / 8.0) * 0.7;
    for (i, (dx, dy)) in DOTS.iter().enumerate() {
        if bits & (1 << i) == 0 {
            continue;
        }
        let cx = fx + w * (0.25 + 0.5 * dx);
        let cy = top + fy - y0 + h * (0.125 + 0.25 * dy);
        for (p, v) in cov.iter_mut().enumerate() {
            let d = ((p % bw) as f64 + 0.5 - cx).hypot((p / bw) as f64 + 0.5 - cy);
            let c = ((radius + 0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            *v = (*v).max(c);
        }
    }
    Bitmap {
        x: 0,
        y: y0 as i64,
        w: bw,
        cov,
    }
}

fn bitmap(c: char, size: f64, base: f64, fx: f32, fy: f32) -> Option<Bitmap> {
    let (font, id) = lookup(c)?;
    if ('\u{2800}'..='\u{28ff}').contains(&c) {
        let w = advance(c, size);
        let bits = c as u32 - 0x2800;
        return Some(braille(bits, w, size, -base, fx.into(), fy.into()));
    }
    let scale = PxScale::from((size * f64::from(font.height_unscaled()) / em(font)) as f32);
    let glyph = id.with_scale_and_position(scale, point(fx, fy));
    let outline = font.outline_glyph(glyph)?;
    let b = outline.px_bounds();
    let (w, h) = (b.width() as usize, b.height() as usize);
    let mut cov = vec![0u8; w * h];
    outline.draw(|x, y, v| {
        if let Some(p) = cov.get_mut(y as usize * w + x as usize) {
            *p = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    });
    Some(Bitmap {
        x: b.min.x as i64,
        y: b.min.y as i64,
        w,
        cov,
    })
}

/// Draw a grid. The output is `ceil(cols * cell) + 2 * pad` at 1x, times
/// `a.scale`, reduced as needed to stay within 8192 px a side.
pub fn render_grid(g: &Grid, a: &AsciiSettings) -> Image {
    if g.cols == 0 || g.rows == 0 {
        return Image::new(0, 0);
    }
    let (cw, ch) = cell_size(a);
    let fsize = font_size(a);
    let pad = crate::round(fsize * 0.5);
    let bw = (f64::from(g.cols) * cw).ceil() + pad * 2.0;
    let bh = (f64::from(g.rows) * ch).ceil() + pad * 2.0;
    let mut scale = f64::from(a.scale.max(1));
    while scale > 1.0 && (bw * scale > LIMIT || bh * scale > LIMIT) {
        scale -= 1.0;
    }
    // a grid too big even at 1x is shrunk to fit rather than left blank
    scale *= (LIMIT / (bw * scale)).min(LIMIT / (bh * scale)).min(1.0);
    let (w, h) = ((bw * scale).floor() as u32, (bh * scale).floor() as u32);
    let paper = hex(&a.abg);
    let mut img = if a.atrans {
        Image::new(w, h)
    } else {
        Image::filled(w, h, [paper[0], paper[1], paper[2], 255])
    };

    // textBaseline = 'top': the baseline sits below the top of the em box by
    // the primary face's ascent share
    let main = &fonts()[0];
    let ascent = f64::from(main.ascent_unscaled());
    let descent = -f64::from(main.descent_unscaled());
    let base = fsize * ascent / (ascent + descent);

    let flat = hex(&a.afg);
    let mut cache: HashMap<(char, u8, u8), Option<Bitmap>> = HashMap::new();
    for (r, line) in g.lines.iter().enumerate() {
        let py = (pad + r as f64 * ch + base) * scale;
        for (c, glyph) in line.chars().enumerate() {
            if glyph == ' ' {
                continue;
            }
            let px = (pad + c as f64 * cw) * scale;
            let (ix, iy) = (px.floor(), py.floor());
            let sx = ((px - ix) * SUB) as u8;
            let sy = ((py - iy) * SUB) as u8;
            let bm = cache.entry((glyph, sx, sy)).or_insert_with(|| {
                bitmap(
                    glyph,
                    fsize * scale,
                    base * scale,
                    f32::from(sx) / SUB as f32,
                    f32::from(sy) / SUB as f32,
                )
            });
            let Some(bm) = bm else { continue };
            let ink = g
                .colors
                .as_ref()
                .map_or(flat, |v| v[r * g.cols as usize + c]);
            blit(&mut img, bm, ix as i64, iy as i64, ink);
        }
    }
    img
}

/// Source-over in straight alpha.
fn blit(img: &mut Image, bm: &Bitmap, ox: i64, oy: i64, ink: [u8; 3]) {
    for (i, &cov) in bm.cov.iter().enumerate() {
        if cov == 0 {
            continue;
        }
        let x = ox + bm.x + (i % bm.w) as i64;
        let y = oy + bm.y + (i / bm.w) as i64;
        if x < 0 || y < 0 || x >= i64::from(img.width) || y >= i64::from(img.height) {
            continue;
        }
        let at = img.idx(x as u32, y as u32);
        let d = &mut img.data[at..at + 4];
        let sa = u32::from(cov);
        let da = u32::from(d[3]) * (255 - sa) / 255;
        let oa = sa + da;
        for k in 0..3 {
            d[k] = ((u32::from(ink[k]) * sa + u32::from(d[k]) * da + oa / 2) / oa) as u8;
        }
        d[3] = oa as u8;
    }
}
