//! Pixel memory: the picture is read into cells and "recalled" by one of three
//! programs. Feedback is stateless: it re-reads the programme at earlier time
//! steps with decaying weight instead of keeping a frame buffer.

use crate::palette::Palette;
use crate::util::{hash, luma, mix, mix_rgb, rand, unit};
use grit_types::Image;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MemoryProgram {
    /// Binary cell field.
    #[default]
    Archive,
    /// Horizontal afterimage in the source colours.
    Echo,
    /// Cells drawn as bitmap glyphs chosen by density.
    GlyphCloud,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MemorySettings {
    pub enabled: bool,
    pub program: MemoryProgram,
    /// Cell size in pixels, clamped to 3..=48.
    pub pitch: u32,
    /// Darkness a cell must exceed to be written, 0..=1.
    pub cut: f32,
    /// Trail strength, 0..=1.
    pub feedback: f32,
    /// Displaced recall rectangles, clamped to 0..=10.
    pub windows: u32,
    /// Share of cells that jitter over time, 0..=1. At 0 the programme is still
    /// (recall windows are still too).
    pub entropy: f32,
    pub palette: Palette,
    pub opacity: f32,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            program: MemoryProgram::Archive,
            pitch: 10,
            cut: 0.5,
            feedback: 0.3,
            windows: 3,
            entropy: 0.15,
            palette: Palette::default(),
            opacity: 1.0,
        }
    }
}

/// 5x7 glyphs ordered light to dense; bit 4 is the leftmost column.
const GLYPHS: [[u8; 7]; 9] = [
    [0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 4, 0],
    [0, 4, 0, 0, 0, 4, 0],
    [0, 0, 0, 14, 0, 0, 0],
    [0, 4, 4, 31, 4, 4, 0],
    [17, 10, 4, 4, 4, 10, 17],
    [10, 10, 31, 10, 31, 10, 10],
    [25, 26, 2, 4, 8, 11, 19],
    [14, 17, 23, 21, 23, 16, 14],
];

#[derive(Clone, Copy, Default)]
struct Cell {
    rgb: [f32; 3],
    dark: f32,
    edge: f32,
}

fn read_cells(src: &Image, pitch: usize, cw: usize, ch: usize) -> Vec<Cell> {
    let (w, h) = (src.width as usize, src.height as usize);
    let mut cells = vec![Cell::default(); cw * ch];
    cells.par_chunks_mut(cw).enumerate().for_each(|(cy, row)| {
        for (cx, cell) in row.iter_mut().enumerate() {
            let (mut sum, mut lo, mut hi, mut n) = ([0.0f32; 3], 1.0f32, 0.0f32, 0.0f32);
            for y in cy * pitch..((cy + 1) * pitch).min(h) {
                for x in cx * pitch..((cx + 1) * pitch).min(w) {
                    let p = &src.data[(y * w + x) * 4..][..4];
                    for c in 0..3 {
                        sum[c] += p[c] as f32;
                    }
                    let l = luma(p);
                    lo = lo.min(l);
                    hi = hi.max(l);
                    n += 1.0;
                }
            }
            let rgb = sum.map(|v| v / n);
            let l = (0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2]) / 255.0;
            *cell = Cell { rgb, dark: 1.0 - l, edge: hi - lo };
        }
    });
    cells
}

struct Window {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    dx: usize,
    dy: usize,
}

struct Field<'a> {
    cells: &'a [Cell],
    cw: usize,
    ch: usize,
    windows: Vec<Window>,
    seed: u64,
    step: i64,
    entropy: f32,
}

impl Field<'_> {
    /// The cell recalled at grid position (cx, cy), `age` steps in the past.
    fn recall(&self, cx: usize, cy: usize, age: i64) -> Cell {
        let (mut x, mut y) = (cx, cy);
        for w in &self.windows {
            if cx >= w.x && cx < w.x + w.w && cy >= w.y && cy < w.y + w.h {
                x = (x + w.dx) % self.cw;
                y = (y + w.dy) % self.ch;
            }
        }
        if self.entropy > 0.0 {
            let step = (self.step - age) as u64;
            let row = hash(self.seed, step, cy as u64);
            // Whole-row slips, plus single cells that lose their address.
            if ((row & 0xFFFF) as f32) < self.entropy * 0.35 * 65536.0 {
                x = (x + (row >> 32) as usize % 7) % self.cw;
            }
            let pos = (cy * self.cw + cx) as u64;
            if rand(self.seed ^ 0x656e_7472, step, pos) < self.entropy * 0.25 {
                x = hash(self.seed, pos, step) as usize % self.cw;
            }
        }
        self.cells[y * self.cw + x]
    }

    fn window_frame(&self, cx: usize, cy: usize) -> bool {
        self.windows.iter().any(|w| {
            let (r, b) = (w.x + w.w - 1, w.y + w.h - 1);
            cx >= w.x && cx <= r && cy >= w.y && cy <= b && (cx == w.x || cx == r || cy == w.y || cy == b)
        })
    }
}

fn windows(n: u32, seed: u64, cw: usize, ch: usize, drift: i64) -> Vec<Window> {
    (0..n.min(10) as u64)
        .map(|i| {
            let r = |k: u64| hash(seed ^ 0x7769_6e64, i, k) as usize;
            let w = (cw / 10 + r(0) % (cw / 5 + 1)).clamp(1, cw);
            let h = (ch / 14 + r(1) % (ch / 6 + 1)).clamp(1, ch);
            let slide = drift.rem_euclid(cw as i64) as usize * (1 + r(6) % 3);
            Window {
                x: (r(2) % (cw - w + 1) + slide) % (cw - w + 1),
                y: r(3) % (ch - h + 1),
                w,
                h,
                dx: r(4) % cw,
                dy: r(5) % ch,
            }
        })
        .collect()
}

pub(crate) fn apply(img: &mut Image, src: &Image, s: &MemorySettings, seed: u64, time: f32) {
    let opacity = unit(s.opacity);
    if opacity <= 0.0 {
        return;
    }
    let pitch = s.pitch.clamp(3, 48) as usize;
    let (w, h) = (src.width as usize, src.height as usize);
    let (cw, ch) = (w.div_ceil(pitch), h.div_ceil(pitch));
    let cells = read_cells(src, pitch, cw, ch);
    let entropy = unit(s.entropy);
    let step = (time as f64 * 12.0).floor() as i64;
    let drift = if entropy > 0.0 { step / 6 } else { 0 };
    let field = Field {
        cells: &cells,
        cw,
        ch,
        windows: windows(s.windows, seed, cw, ch, drift),
        seed,
        step,
        entropy,
    };
    let cut = unit(s.cut);
    let feedback = unit(s.feedback);
    match s.program {
        MemoryProgram::Archive => archive(img, &field, s.palette, pitch, cut, feedback, opacity),
        MemoryProgram::Echo => echo(img, &field, s.palette, pitch, cut, feedback, opacity),
        MemoryProgram::GlyphCloud => glyphs(img, &field, s.palette, pitch, cut, feedback, opacity),
    }
}

/// Darkness of a position including decayed reads of earlier steps and of the
/// cells to its left, plus the age at which it won.
fn trace(f: &Field, cx: usize, cy: usize, feedback: f32) -> (f32, usize) {
    let mut best = (f.recall(cx, cy, 0).dark, 0);
    let mut weight = 1.0;
    for k in 1..=6usize {
        weight *= feedback;
        if weight < 0.05 {
            break;
        }
        let v = f.recall(cx.saturating_sub(k), cy, k as i64).dark * weight;
        if v > best.0 {
            best = (v, k);
        }
    }
    best
}

fn archive(img: &mut Image, f: &Field, p: Palette, pitch: usize, cut: f32, feedback: f32, opacity: f32) {
    // 0 = paper, 1 = ink, 2 = accent
    let states: Vec<u8> = (0..f.cw * f.ch)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % f.cw, i / f.cw);
            let (v, age) = trace(f, cx, cy, feedback);
            if v > cut {
                if age > 0 || f.recall(cx, cy, 0).edge > 0.35 { 2 } else { 1 }
            } else if f.window_frame(cx, cy) {
                2
            } else {
                0
            }
        })
        .collect();
    let gap = usize::from(pitch >= 4);
    let row = img.width as usize * 4;
    img.data.par_chunks_exact_mut(row).enumerate().for_each(|(y, line)| {
        let cy = y / pitch;
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let inside = x % pitch < pitch - gap && y % pitch < pitch - gap;
            let colour = match states[cy * f.cw + x / pitch] {
                1 if inside => p.ink,
                2 if inside => p.accent,
                _ => p.paper,
            };
            mix_rgb(px, colour, opacity);
            px[3] = mix(px[3], 255, opacity);
        }
    });
}

fn echo(img: &mut Image, f: &Field, p: Palette, pitch: usize, cut: f32, feedback: f32, opacity: f32) {
    let taps = 1 + (feedback * 11.0).round() as usize;
    let cells: Vec<[u8; 3]> = (0..f.cw * f.ch)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % f.cw, i / f.cw);
            let mut rgb = p.paper.map(|v| v as f32);
            // Oldest first so fresher copies land on top.
            for k in (0..taps).rev() {
                if k > cx {
                    continue;
                }
                let c = f.recall(cx - k, cy, k as i64);
                if c.dark > cut {
                    let a = 1.0 - k as f32 / taps as f32;
                    for (v, &s) in rgb.iter_mut().zip(&c.rgb) {
                        *v += (s - *v) * a;
                    }
                }
            }
            if f.window_frame(cx, cy) {
                for (v, &a) in rgb.iter_mut().zip(&p.accent) {
                    *v += (a as f32 - *v) * 0.6;
                }
            }
            rgb.map(|v| (v + 0.5) as u8)
        })
        .collect();
    let row = img.width as usize * 4;
    img.data.par_chunks_exact_mut(row).enumerate().for_each(|(y, line)| {
        let cy = y / pitch;
        // A paper seam between rows keeps the smear reading as separate tracks.
        let seam = pitch >= 6 && y % pitch == pitch - 1;
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let colour = if seam { p.paper } else { cells[cy * f.cw + x / pitch] };
            mix_rgb(px, colour, opacity);
            px[3] = mix(px[3], 255, opacity);
        }
    });
}

fn glyphs(img: &mut Image, f: &Field, p: Palette, pitch: usize, cut: f32, feedback: f32, opacity: f32) {
    let picks: Vec<(u8, bool)> = (0..f.cw * f.ch)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % f.cw, i / f.cw);
            let (v, age) = trace(f, cx, cy, feedback);
            let frame = f.window_frame(cx, cy);
            if v <= cut {
                return (u8::from(frame) * 3, frame);
            }
            let t = (v - cut) / (1.0 - cut).max(1e-3);
            let glyph = 1 + (t * 7.0).round().clamp(0.0, 7.0) as u8;
            (glyph, frame || age > 0 || f.recall(cx, cy, 0).edge > 0.35)
        })
        .collect();
    // One blank column and row of spacing around the 5x7 face.
    let col: Vec<usize> = (0..pitch).map(|x| x * 6 / pitch).collect();
    let line_of: Vec<usize> = (0..pitch).map(|y| y * 8 / pitch).collect();
    // Below 6 px the spacing would swallow strokes, so map onto the bare face.
    let (col, line_of) = if pitch < 8 {
        (
            (0..pitch).map(|x| x * 5 / pitch).collect(),
            (0..pitch).map(|y| y * 7 / pitch).collect(),
        )
    } else {
        (col, line_of)
    };
    let row = img.width as usize * 4;
    img.data.par_chunks_exact_mut(row).enumerate().for_each(|(y, line)| {
        let cy = y / pitch;
        let gy = line_of[y % pitch];
        for (x, px) in line.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let (g, hot) = picks[cy * f.cw + x / pitch];
            let gx = col[x % pitch];
            let on = gy < 7 && gx < 5 && GLYPHS[g as usize][gy] >> (4 - gx) & 1 == 1;
            let colour = match (on, hot) {
                (true, true) => p.accent,
                (true, false) => p.ink,
                _ => p.paper,
            };
            mix_rgb(px, colour, opacity);
            px[3] = mix(px[3], 255, opacity);
        }
    });
}
