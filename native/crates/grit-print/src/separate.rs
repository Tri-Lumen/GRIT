//! Spot-colour separations.

use crate::color::{self, Model};
use crate::{slug, Error, Image, Ink, MAX_INKS};
use grit_core::{Mode, Settings};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum DotShape {
    #[default]
    Round,
    Square,
    Line,
}

/// How each plate is turned into printable tone.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum Screening {
    /// Continuous grayscale plates (riso drivers screen these themselves).
    #[default]
    Continuous,
    /// AM halftone. `cell` is the dot period in pixels; `angle` is added to the
    /// per-ink screen angles 15, 75, 0, 45, 30, 60.
    Halftone { cell: f32, angle: f32, shape: DotShape },
    /// 1-bit dither with a [`grit_core::algorithms`] key. Each ink is mirrored
    /// differently first so the dot patterns do not stack. Images over 8192 px
    /// on a side are rejected.
    Dither { algo: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SepSettings {
    /// 2 to [`MAX_INKS`], in print order.
    pub inks: Vec<Ink>,
    pub paper: [u8; 3],
    pub screening: Screening,
    /// 0..=1. Higher trades colour accuracy for less ink on the sheet.
    pub ink_economy: f32,
    /// Largest simulated misregistration in pixels. Each ink after the first
    /// gets an offset derived from `seed`. Affects the composite only.
    pub registration: f32,
    /// Explicit per-ink `[dx, dy]` composite offsets; where present these
    /// replace the seeded ones.
    pub offsets: Vec<[i32; 2]>,
    pub seed: u32,
}

impl Default for SepSettings {
    /// Fluorescent pink and blue on white, a common riso pair.
    fn default() -> Self {
        SepSettings {
            inks: vec![
                Ink::new("Blue", [0x00, 0x78, 0xbf]),
                Ink::new("Fluorescent Pink", [0xff, 0x48, 0xb0]),
            ],
            paper: [255, 255, 255],
            screening: Screening::Continuous,
            ink_economy: 0.0,
            registration: 0.0,
            offsets: Vec::new(),
            seed: 1,
        }
    }
}

/// One ink's printing plate.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub ink: Ink,
    /// Row-major, 0 = no ink, 255 = solid.
    pub coverage: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Separation {
    pub width: u32,
    pub height: u32,
    pub paper: [u8; 3],
    pub plates: Vec<Plate>,
    /// Composite offset of each plate in pixels.
    pub offsets: Vec<[i32; 2]>,
}

pub fn separate(src: &Image, s: &SepSettings) -> Result<Separation, Error> {
    let n = s.inks.len();
    if !(2..=MAX_INKS).contains(&n) {
        return Err(Error::InkCount { got: n, min: 2, max: MAX_INKS });
    }
    color::check_image(src)?;
    let (w, h) = (src.width, src.height);
    if matches!(s.screening, Screening::Dither { .. }) && (w > 8192 || h > 8192) {
        return Err(Error::BadImage("dithered plates are limited to 8192 px"));
    }
    let planes = color::unmix(src, s.paper, &s.inks, s.ink_economy);
    let plates = planes
        .into_iter()
        .zip(&s.inks)
        .enumerate()
        .map(|(i, (cov, ink))| Plate {
            ink: ink.clone(),
            coverage: match &s.screening {
                Screening::Continuous => cov,
                &Screening::Halftone { cell, angle, shape } => {
                    halftone(&cov, w, cell, angle, i, shape)
                }
                Screening::Dither { algo } => dither(&cov, w, h, algo, i),
            },
        })
        .collect();
    Ok(Separation { width: w, height: h, paper: s.paper, plates, offsets: offsets(s) })
}

/// Separate and composite in one step, for use as a layer.
pub fn render_print(src: &Image, s: &SepSettings) -> Result<Image, Error> {
    let mut out = separate(src, s)?.composite();
    for (o, i) in out.data.chunks_exact_mut(4).zip(src.data.chunks_exact(4)) {
        o[3] = i[3];
    }
    Ok(out)
}

fn offsets(s: &SepSettings) -> Vec<[i32; 2]> {
    let r = if s.registration.is_finite() { s.registration.clamp(0.0, 1000.0) } else { 0.0 };
    let mut rnd = grit_core::Mulberry::new(s.seed);
    (0..s.inks.len())
        .map(|i| {
            let seeded = if i == 0 {
                [0, 0]
            } else {
                [0, 1].map(|_| ((rnd.next() as f32 * 2.0 - 1.0) * r).round() as i32)
            };
            s.offsets.get(i).copied().unwrap_or(seeded)
        })
        .collect()
}

/// Thresholds are the rank of the spot function over a cell, so printed area
/// equals requested coverage for every dot shape.
fn halftone(cov: &[u8], w: u32, cell: f32, angle: f32, ink: usize, shape: DotShape) -> Vec<u8> {
    const S: usize = 128;
    let spot = |u: f32, v: f32| match shape {
        DotShape::Round => u * u + v * v,
        DotShape::Square => u.abs().max(v.abs()),
        DotShape::Line => v.abs(),
    };
    let mut table: Vec<f32> = (0..S * S)
        .map(|k| {
            spot(
                ((k % S) as f32 + 0.5) / S as f32 - 0.5,
                ((k / S) as f32 + 0.5) / S as f32 - 0.5,
            )
        })
        .collect();
    table.sort_by(f32::total_cmp);
    let cell = if cell.is_finite() { cell.clamp(2.0, 512.0) } else { 8.0 };
    let base = [15.0, 75.0, 0.0, 45.0, 30.0, 60.0][ink % 6];
    let angle = if angle.is_finite() { angle } else { 0.0 };
    let (sin, cos) = (base + angle).to_radians().sin_cos();
    cov.iter()
        .enumerate()
        .map(|(i, &c)| {
            let x = (i % w as usize) as f32 + 0.5;
            let y = (i / w as usize) as f32 + 0.5;
            let u = (x * cos + y * sin) / cell;
            let v = (y * cos - x * sin) / cell;
            let val = spot(u - u.floor() - 0.5, v - v.floor() - 0.5);
            let t = table.partition_point(|&t| t < val) as f32 / table.len() as f32;
            if f32::from(c) / 255.0 > t {
                255
            } else {
                0
            }
        })
        .collect()
}

fn dither(cov: &[u8], w: u32, h: u32, algo: &str, ink: usize) -> Vec<u8> {
    // bit 0 mirrors x, bit 1 mirrors y, bit 2 transposes
    let t = [0u8, 1, 2, 3, 4, 7][ink % 6];
    let (tw, th) = if t & 4 != 0 { (h, w) } else { (w, h) };
    let map = |x: u32, y: u32| {
        let (mut x, mut y) = if t & 4 != 0 { (y, x) } else { (x, y) };
        if t & 1 != 0 {
            x = w - 1 - x;
        }
        if t & 2 != 0 {
            y = h - 1 - y;
        }
        y as usize * w as usize + x as usize
    };
    let mut img = Image::new(tw, th);
    for y in 0..th {
        for x in 0..tw {
            let v = 255 - cov[map(x, y)];
            img.put(x, y, [v, v, v, 255]);
        }
    }
    let settings = Settings {
        mode: Mode::Dither,
        cols: f64::from(tw),
        algo: algo.to_owned(),
        c0: [0; 3],
        c1: [255; 3],
        ..Settings::default()
    };
    let res = grit_core::process(&img, &settings);
    let mut out = vec![0; cov.len()];
    for y in 0..th.min(res.height) {
        for x in 0..tw.min(res.width) {
            out[map(x, y)] = if res.get(x, y)[0] < 128 { 255 } else { 0 };
        }
    }
    out
}

impl Separation {
    /// Simulated overprint on the paper, with registration offsets.
    pub fn composite(&self) -> Image {
        let inks: Vec<Ink> = self.plates.iter().map(|p| p.ink.clone()).collect();
        let model = Model::new(self.paper, &inks);
        let (w, h) = (i64::from(self.width), i64::from(self.height));
        let mut out = Image::new(self.width, self.height);
        for (i, px) in out.data.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as i64 % w, i as i64 / w);
            let cov = self.plates.iter().enumerate().map(|(n, p)| {
                let o = self.offsets.get(n).copied().unwrap_or([0, 0]);
                let (sx, sy) = (x - i64::from(o[0]), y - i64::from(o[1]));
                if sx < 0 || sy < 0 || sx >= w || sy >= h {
                    0.0
                } else {
                    p.coverage
                        .get((sy * w + sx) as usize)
                        .map_or(0.0, |&c| f32::from(c) / 255.0)
                }
            });
            let rgb = model.mix(cov).map(color::to_srgb);
            px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    }

    /// `(file name, PNG bytes)` per plate. Plates are 8-bit grayscale with
    /// black meaning ink, as print shops expect; offsets are not applied.
    pub fn plate_pngs(&self) -> Result<Vec<(String, Vec<u8>)>, Error> {
        self.plates
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let gray: Vec<u8> = p.coverage.iter().map(|c| 255 - c).collect();
                let mut bytes = Vec::new();
                let mut enc = png::Encoder::new(&mut bytes, self.width, self.height);
                enc.set_color(png::ColorType::Grayscale);
                enc.set_depth(png::BitDepth::Eight);
                let mut wr = enc.write_header()?;
                wr.write_image_data(&gray)?;
                wr.finish()?;
                Ok((format!("plate-{}-{}.png", i + 1, slug(&p.ink.name)), bytes))
            })
            .collect()
    }

    /// Write the plate PNGs into `dir` (created if missing).
    pub fn export_plates(&self, dir: &Path) -> Result<Vec<PathBuf>, Error> {
        std::fs::create_dir_all(dir)?;
        self.plate_pngs()?
            .into_iter()
            .map(|(name, bytes)| {
                let path = dir.join(name);
                std::fs::write(&path, bytes)?;
                Ok(path)
            })
            .collect()
    }
}
