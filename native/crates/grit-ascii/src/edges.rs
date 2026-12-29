//! Structure-aware glyphs: cells crossed by a strong, one-directional edge get
//! a stroke that follows it, from each cell's gradient structure tensor.

use crate::{raster::cell_size, AsciiSettings};
use grit_core::Settings;

/// Samples per cell, across and down.
const SW: u32 = 4;
const SH: u32 = 8;
/// Share of the gradient energy that must agree on one direction.
const COHERENCE: f64 = 0.5;

/// Row-major replacement glyph per cell; `None` keeps the tonal one.
pub(crate) fn glyphs(
    src: &grit_core::Image,
    s: &Settings,
    a: &AsciiSettings,
    cols: u32,
    rows: u32,
) -> Vec<Option<char>> {
    // tone controls shape the edges; grain would only invent them
    let s = Settings {
        mono: true,
        noise: 0.0,
        ..s.clone()
    };
    let (w, h) = (cols * SW, rows * SH);
    let mut img = grit_core::resize(src, w, h);
    grit_core::adjust::adjust(&mut img, &s, 0);
    let lum = |x: u32, y: u32, dx: i64, dy: i64| {
        let x = (i64::from(x) + dx).clamp(0, i64::from(w) - 1) as u32;
        let y = (i64::from(y) + dy).clamp(0, i64::from(h) - 1) as u32;
        f64::from(img.get(x, y)[0])
    };

    let amount = if a.edgeamt.is_finite() {
        a.edgeamt.clamp(0.0, 100.0)
    } else {
        50.0
    };
    // RMS gradient per sample; a sharp full-contrast edge inside a cell is ~90
    let threshold = 4.0 + (100.0 - amount) * 0.7;
    let (cw, ch) = cell_size(a);
    // sample steps are not square on screen
    let (sx, sy) = (f64::from(SW) / cw, f64::from(SH) / ch);

    (0..rows * cols)
        .map(|i| {
            let (x0, y0) = (i % cols * SW, i / cols * SH);
            let (mut xx, mut yy, mut xy, mut at) = (0.0, 0.0, 0.0, 0.0);
            for y in 0..SH {
                for x in 0..SW {
                    let p = |dx, dy| lum(x0 + x, y0 + y, dx, dy);
                    let gx = (p(1, -1) + 2.0 * p(1, 0) + p(1, 1)
                        - p(-1, -1)
                        - 2.0 * p(-1, 0)
                        - p(-1, 1))
                        / 8.0;
                    let gy = (p(-1, 1) + 2.0 * p(0, 1) + p(1, 1)
                        - p(-1, -1)
                        - 2.0 * p(0, -1)
                        - p(1, -1))
                        / 8.0;
                    xx += gx * gx;
                    yy += gy * gy;
                    xy += gx * gy;
                    at += gy * gy * (f64::from(y) + 0.5) / f64::from(SH);
                }
            }
            if ((xx + yy) / f64::from(SW * SH)).sqrt() < threshold {
                return None;
            }
            let low = yy > 0.0 && at / yy > 0.75;
            let (xx, yy, xy) = (xx * sx * sx, yy * sy * sy, xy * sx * sy);
            if (xx - yy).hypot(2.0 * xy) < COHERENCE * (xx + yy) {
                return None;
            }
            // direction of the gradient, y down; the stroke is perpendicular
            let deg = 0.5 * (2.0 * xy).atan2(xx - yy).to_degrees();
            Some(if deg.abs() <= 22.5 {
                '|'
            } else if deg.abs() >= 67.5 {
                if low {
                    '_'
                } else {
                    '-'
                }
            } else if deg > 0.0 {
                '/'
            } else {
                '\\'
            })
        })
        .collect()
}
