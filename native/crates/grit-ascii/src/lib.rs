//! GRIT's ASCII mode, presets and settings transport, ported from `index.html`.
//!
//! The dithering is `grit_core`'s: the source is sampled at one pixel per
//! character (2x4 for braille), dithered against an N-level gray ramp where N
//! is the charset length, and each level picks a glyph.

// pixel loops read more plainly as chunks of 4 than as array chunks
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

mod config;
mod edges;
mod export;
mod raster;
mod tables;

pub use config::{
    apply_look, from_json, look, looks, to_json, Config, ExportSettings, SizeMode, ViewMode,
    SIZE_PRESETS,
};
pub use export::AnsiDepth;
pub use raster::{missing_glyphs, render_grid};

use grit_core::{Distance, Image, Mode, PalMap, Rgb, Settings};

/// A built-in character set. `ramp` is ordered densest first.
#[derive(Debug, PartialEq, Eq)]
pub struct Charset {
    pub key: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub ramp: &'static str,
    pub braille: bool,
    pub custom: bool,
}

/// A built-in preset: a sparse set of control values applied over the defaults.
#[derive(Debug, PartialEq, Eq)]
pub struct Look {
    pub key: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    pub description: &'static str,
    pub colormode: &'static str,
    pub mode: &'static str,
    /// `(control id, value)`, as [`grit_core::Settings::set`] takes them.
    pub cfg: &'static [(&'static str, &'static str)],
}

pub fn charsets() -> &'static [Charset] {
    tables::CHARSETS
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AsciiColor {
    /// One ink colour, `afg`.
    #[default]
    Flat,
    /// Each character takes the adjusted source colour under it.
    Source,
    /// Sampled, then quantized to the current palette.
    Palette,
}

impl AsciiColor {
    pub fn key(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::Source => "source",
            Self::Palette => "palette",
        }
    }
    pub fn from_key(k: &str) -> Option<Self> {
        [Self::Flat, Self::Source, Self::Palette]
            .into_iter()
            .find(|c| c.key() == k)
    }
}

/// The ASCII-only controls. Field docs give the HTML control id where it differs.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AsciiSettings {
    /// `acols`
    pub cols: f64,
    /// Key into [`charsets`]; unknown keys give an all-blank ramp.
    pub charset: String,
    /// The ramp used by the `custom` charset.
    pub custom: String,
    pub rampinv: bool,
    /// Keep only this many ramp steps; below 2 keeps all.
    pub cdepth: f64,
    /// -100..=100, slides the luminance-to-glyph mapping.
    pub choff: f64,
    pub fsize: f64,
    /// Line height as a multiple of `fsize`.
    pub lh: f64,
    /// CSS font stack. Carried for the HTML/SVG exports and the JSON round
    /// trip; rasterising always uses the bundled faces.
    pub font: String,
    /// `acolor`
    pub ink: AsciiColor,
    /// Ink colour, `#rrggbb`.
    pub afg: String,
    /// Paper colour, `#rrggbb`.
    pub abg: String,
    /// Transparent background.
    pub atrans: bool,
    /// Whole-number output multiplier; see [`ExportSettings::scale`].
    pub scale: u32,
    /// Draw `| / - \ _` in cells crossed by a strong edge. Ignored for braille.
    /// Not in index.html.
    #[serde(default)]
    pub edges: bool,
    /// 0..=100; higher picks up fainter edges.
    #[serde(default = "default_edgeamt")]
    pub edgeamt: f64,
}

fn default_edgeamt() -> f64 {
    50.0
}

impl Default for AsciiSettings {
    fn default() -> Self {
        Self {
            cols: 110.0,
            charset: "classic".into(),
            custom: "@%#*+=-:. ".into(),
            rampinv: false,
            cdepth: 0.0,
            choff: 0.0,
            fsize: 12.0,
            lh: 1.0,
            font: "\"Cascadia Mono\", ui-monospace, monospace".into(),
            ink: AsciiColor::Flat,
            afg: "#D9DBD5".into(),
            abg: "#171717".into(),
            atrans: false,
            scale: 1,
            edges: false,
            edgeamt: default_edgeamt(),
        }
    }
}

impl AsciiSettings {
    fn set_info(&self) -> Option<&'static Charset> {
        tables::CHARSETS.iter().find(|c| c.key == self.charset)
    }

    pub fn is_braille(&self) -> bool {
        self.set_info().is_some_and(|c| c.braille)
    }

    /// The glyph ramp in use, densest first, after character depth. Never empty.
    pub fn chars(&self) -> Vec<char> {
        let info = self.set_info();
        let ramp = match info {
            Some(c) if c.custom => self.custom.as_str(),
            Some(c) => c.ramp,
            None => "",
        };
        let mut chars: Vec<char> = ramp.chars().collect();
        if chars.is_empty() {
            chars.push(' ');
        }
        let d = round(self.cdepth);
        let len = chars.len();
        if d >= 2.0 && d < len as f64 {
            let d = d as usize;
            let div = if d > 2 { (d - 2) as f64 } else { 1.0 };
            let mut out: Vec<char> = (0..d - 1)
                .map(|i| chars[round(i as f64 * (len - 2) as f64 / div) as usize])
                .collect();
            out.push(chars[len - 1]);
            return out;
        }
        chars
    }

    /// Whether dense glyphs stand for bright areas (light ink on dark paper).
    pub fn dense_on_bright(&self) -> bool {
        let paper = if self.atrans {
            128.0
        } else {
            lum(hex(&self.abg))
        };
        let ink = if self.ink == AsciiColor::Flat {
            lum(hex(&self.afg))
        } else {
            255.0 - paper
        };
        (ink > paper) != self.rampinv
    }

    /// Characters across.
    pub fn columns(&self) -> u32 {
        round(self.cols).clamp(1.0, 2000.0) as u32
    }

    /// Characters down for a source of this size, from the measured cell shape.
    pub fn rows(&self, width: u32, height: u32) -> u32 {
        let (cw, ch) = raster::cell_size(self);
        let aspect = f64::from(height.max(1)) / f64::from(width.max(1));
        round(f64::from(self.columns()) * aspect * (cw / ch)).clamp(1.0, 4096.0) as u32
    }
}

/// `Math.round`
pub(crate) fn round(v: f64) -> f64 {
    (v + 0.5).floor()
}

pub(crate) fn lum(c: Rgb) -> f64 {
    0.299 * f64::from(c[0]) + 0.587 * f64::from(c[1]) + 0.114 * f64::from(c[2])
}

/// Unparsable colours read as black, as in the HTML.
pub(crate) fn hex(s: &str) -> Rgb {
    let v = u32::from_str_radix(s.trim().trim_start_matches('#'), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// The character grid of an ASCII render.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    pub cols: u32,
    pub rows: u32,
    /// `rows` strings of `cols` characters each.
    pub lines: Vec<String>,
    /// Row-major ink per character; `None` for flat ink.
    pub colors: Option<Vec<Rgb>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AsciiOut {
    pub image: Image,
    pub lines: Vec<String>,
    /// Row-major ink per character; `None` for flat ink.
    pub colors: Option<Vec<Rgb>>,
    pub cols: u32,
    pub rows: u32,
}

/// Lay out and rasterise `src`. `s.mode`, `s.cols` and `s.cell` are ignored;
/// temporal variation follows `s.frame`.
pub fn render(src: &Image, s: &Settings, a: &AsciiSettings) -> AsciiOut {
    let g = grid(src, s, a);
    let image = render_grid(&g, a);
    AsciiOut {
        image,
        lines: g.lines,
        colors: g.colors,
        cols: g.cols,
        rows: g.rows,
    }
}

/// [`render`] without rasterising, for text-only export.
pub fn grid(src: &Image, s: &Settings, a: &AsciiSettings) -> Grid {
    if src.width == 0 || src.height == 0 {
        return Grid {
            cols: 0,
            rows: 0,
            lines: Vec::new(),
            colors: None,
        };
    }
    grid_sized(src, s, a, a.columns(), a.rows(src.width, src.height))
}

/// [`grid`] with the row count given. Exposed for the parity tests.
#[doc(hidden)]
pub fn grid_sized(src: &Image, s: &Settings, a: &AsciiSettings, cols: u32, rows: u32) -> Grid {
    let braille = a.is_braille();
    let chars = a.chars();
    let bright = a.dense_on_bright();
    let (w, h) = if braille {
        (cols * 2, rows * 4)
    } else {
        (cols, rows)
    };
    let n = if braille { 2 } else { chars.len() };
    let ramp: Vec<Rgb> = (0..n)
        .map(|i| [round(i as f64 * 255.0 / (n.max(2) - 1) as f64) as u8; 3])
        .collect();

    // the ramp dithers in mono against its own gray levels, whatever the
    // dither-mode palette controls say
    let tone = Settings {
        mode: Mode::Dither,
        mono: true,
        cols: f64::from(w),
        palette: "custom".into(),
        extracted: Some(ramp),
        depth: 0.0,
        palmap: PalMap::Rgb,
        cmyk: false,
        ..s.clone()
    };
    let sample = grit_core::resize(src, w, h);
    // `process` derives rows from the sample's aspect, which gives back `h`
    let levels = if n >= 2 {
        Some(grit_core::process(&sample, &tone))
    } else {
        None
    };
    let level = |x: u32, y: u32| levels.as_ref().map_or(0, |d| d.get(x, y)[0]);

    let edges = (a.edges && !braille).then(|| edges::glyphs(src, s, a, cols, rows));
    let lines = (0..rows)
        .map(|r| {
            (0..cols)
                .map(|c| {
                    let edge = edges.as_ref().and_then(|e| e[(r * cols + c) as usize]);
                    if let Some(glyph) = edge {
                        glyph
                    } else if braille {
                        // dots 7 and 8 sit out of sequence
                        const BITS: [[u32; 4]; 2] =
                            [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
                        let mut code = 0;
                        for (dx, col) in BITS.iter().enumerate() {
                            for (dy, bit) in col.iter().enumerate() {
                                let v = level(c * 2 + dx as u32, r * 4 + dy as u32);
                                if (v >= 128) == bright {
                                    code |= bit;
                                }
                            }
                        }
                        char::from_u32(0x2800 + code).unwrap_or(' ')
                    } else {
                        let v = f64::from(level(c, r));
                        let t = if bright { 255.0 - v } else { v };
                        let top = (chars.len() - 1) as f64;
                        let off = a.choff / 100.0 * top;
                        chars[round(t / 255.0 * top + off).clamp(0.0, top) as usize]
                    }
                })
                .collect()
        })
        .collect();

    let colors = (a.ink != AsciiColor::Flat).then(|| colors(src, s, a, cols, rows));
    Grid {
        cols,
        rows,
        lines,
        colors,
    }
}

/// Undithered averages under each character, adjusted in colour.
fn colors(src: &Image, s: &Settings, a: &AsciiSettings, cols: u32, rows: u32) -> Vec<Rgb> {
    let s = Settings {
        mono: false,
        ..s.clone()
    };
    let mut img = grit_core::resize(src, cols, rows);
    let tv = grit_core::adjust::temporal(&s);
    let seed = (round(s.fxseed) as i64 + tv.seed) as u32;
    grit_core::adjust::adjust(&mut img, &s, seed);
    let matcher = (a.ink == AsciiColor::Palette).then(|| {
        let dist: Distance = s.dist;
        grit_core::Matcher::new(&grit_core::current_palette(&s), dist)
    });
    img.data
        .chunks_exact(4)
        .map(|p| match &matcher {
            Some(m) => m.nearest(p[0].into(), p[1].into(), p[2].into()),
            None => [p[0], p[1], p[2]],
        })
        .collect()
}
