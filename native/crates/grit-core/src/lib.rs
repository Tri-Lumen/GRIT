//! The GRIT pixel pipeline, ported from `index.html`:
//! downscale to grid -> adjust -> effects -> dither.

// pixel loops read more plainly as chunks of 4 than as array chunks
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

/// Shared with `grit-gpu`; not a stable API.
#[doc(hidden)]
pub mod adjust;
/// Shared with `grit-gpu`; not a stable API.
#[doc(hidden)]
pub mod effects;
/// Shared with `grit-gpu`; not a stable API.
#[doc(hidden)]
pub mod jsm;
/// Shared with `grit-gpu`; not a stable API.
#[doc(hidden)]
pub mod ordered;
mod ostromoukhov;
mod palette;
mod quantize;
mod resize;
mod settings;
/// Shared with `grit-gpu`; not a stable API.
#[doc(hidden)]
pub mod tables;

pub use grit_types::Image;
pub use jsm::Mulberry;
pub use ordered::BLUE_NOISE_SEED;
pub use palette::{apply_depth, current_palette, extract_palette, Rgb};
pub use quantize::{step_guess, Matcher};
pub use resize::{resize, upscale_nearest};
pub use settings::{Distance, Effect, HtShape, Mode, PalMap, RampCurve, Settings, Temporal};

/// `(key, display name)` of every dither algorithm, in UI order. Keys carry the
/// `ed:` / `ord:` prefix that [`Settings::algo`] expects.
pub fn algorithms() -> Vec<(String, &'static str)> {
    let ed = tables::KERNELS
        .iter()
        .map(|k| (format!("ed:{}", k.key), k.name))
        .chain([quantize::OSTROMOUKHOV].map(|(k, name)| (format!("ed:{k}"), name)));
    let ord = tables::ORDERED
        .iter()
        .map(|o| (format!("ord:{}", o.0), o.1));
    ed.chain(ord).collect()
}

/// `(key, display name)` of every palette, in UI order.
pub fn palettes() -> Vec<(&'static str, &'static str)> {
    tables::PALETTES.iter().map(|p| (p.0, p.1)).collect()
}

/// The size [`process`] returns for a source of `width` × `height`: the cell
/// grid in dither mode, the working block grid in image mode.
pub fn grid_size(width: u32, height: u32, s: &Settings) -> (u32, u32) {
    let (w, h) = (width.max(1), height.max(1));
    // capped at the HTML canvas limit so a bad value cannot exhaust memory
    let at_least_1 = |v: f64| jsm::round(v).clamp(1.0, 8192.0) as u32;
    match s.mode {
        Mode::Dither => {
            let cols = at_least_1(s.cols);
            let rows = at_least_1(f64::from(cols) * f64::from(h) / f64::from(w));
            (cols, rows)
        }
        Mode::Image => {
            let t = s.imgres.min(8192);
            let long = w.max(h);
            let (bw, bh) = if t == 0 || long <= t {
                (w, h)
            } else {
                let k = f64::from(t) / f64::from(long);
                (at_least_1(f64::from(w) * k), at_least_1(f64::from(h) * k))
            };
            let px = jsm::round(s.imgpx).max(1.0);
            (
                at_least_1(f64::from(bw) / px),
                at_least_1(f64::from(bh) / px),
            )
        }
    }
}

/// Render `src` at grid resolution. Upscale the result with
/// [`upscale_nearest`] (by `cell`, or `imgpx` in image mode).
pub fn process(src: &Image, s: &Settings) -> Image {
    if src.width == 0 || src.height == 0 {
        return Image::new(0, 0);
    }
    let (cols, rows) = grid_size(src.width, src.height, s);
    let tv = adjust::temporal(s);
    let seed = (jsm::round(s.fxseed) as i64 + tv.seed) as u32;

    let mut img = resize::resize(src, cols, rows);
    adjust::adjust(&mut img, s, seed);
    effects::effects(&mut img, s, seed);
    if s.mode == Mode::Image {
        return img;
    }
    let pal = current_palette(s);
    let o = quantize::Opts::new(s, tv, seed);
    if s.algo == "ord:screen" && s.cmyk {
        quantize::cmyk_screen(&mut img, s, &o);
    } else if s.palmap == PalMap::Luma {
        quantize::dither_by_tone(&mut img, &pal, s, &o);
    } else {
        quantize::dither_pixels(&mut img, &pal, s, &o);
    }
    img
}
