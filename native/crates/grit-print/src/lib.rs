//! Print production: spot-colour separations, pen-plotter vectors and palette
//! files. Pure functions over [`Image`]; nothing here touches a UI, and the only
//! file-system access is [`Separation::export_plates`]. The same input and
//! settings always give the same bytes.
//!
//! # Entry points for the app
//!
//! **Layer kinds** (both take an image and settings that serialise with serde):
//! - [`render_print`]`(&Image, &SepSettings)` -> composite overprint preview at
//!   source size.
//! - [`plot`]`(&Image, &PlotSettings)` -> [`Drawing`];
//!   [`Drawing::preview`] rasterises it for the canvas.
//!
//! **Export options:**
//! - [`separate`] then [`Separation::plate_pngs`] (name + bytes) or
//!   [`Separation::export_plates`] (writes into a directory).
//! - [`plot`] then [`Drawing::to_svg`]: millimetre SVG, one Inkscape layer per
//!   ink.
//! - [`palette::write`] / [`palette::parse`]: hex list, GIMP `.gpl`, Adobe
//!   `.ase`, JASC `.pal`.
//!
//! # Colour model
//!
//! Inks are transparent (riso, process-style screen inks). [`Ink::color`] is how
//! a solid of that ink looks on the chosen paper. Coverages combine
//! multiplicatively in linear light (Demichel/Neugebauer for uncorrelated
//! dots). Opaque inks, dot gain and ink limits are not modelled.

// pixel loops read more plainly as chunks of 4 than as array chunks
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

mod color;
pub mod palette;
mod plot;
mod separate;

pub use grit_types::Image;
pub use plot::{
    order_paths, pen_travel, plot, Drawing, PlotLayer, PlotSettings, PlotStyle, Polyline,
};
pub use separate::{
    render_print, separate, DotShape, Plate, Screening, SepSettings, Separation,
};

use serde::{Deserialize, Serialize};

/// Most inks a separation or drawing may use.
pub const MAX_INKS: usize = 6;

/// One spot colour or pen.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ink {
    pub name: String,
    /// sRGB of a solid of this ink on the paper.
    pub color: [u8; 3],
}

impl Ink {
    pub fn new(name: impl Into<String>, color: [u8; 3]) -> Self {
        Ink { name: name.into(), color }
    }
}

/// Everything that can go wrong. No function in this crate panics on bad input.
#[derive(Debug)]
pub enum Error {
    /// Wrong number of inks for the operation.
    InkCount { got: usize, min: usize, max: usize },
    /// Empty, inconsistent or oversized image.
    BadImage(&'static str),
    /// Malformed or oversized palette data.
    Palette(String),
    Png(png::EncodingError),
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::InkCount { got, min, max } => {
                write!(f, "need {min} to {max} inks, got {got}")
            }
            Error::BadImage(m) => write!(f, "bad image: {m}"),
            Error::Palette(m) => write!(f, "bad palette: {m}"),
            Error::Png(e) => write!(f, "PNG encoding failed: {e}"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<png::EncodingError> for Error {
    fn from(e: png::EncodingError) -> Self {
        Error::Png(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// File-name safe form of an ink name.
pub(crate) fn slug(s: &str) -> String {
    let out: String = s
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let out = out.trim_matches('-');
    if out.is_empty() {
        "ink".into()
    } else {
        out.into()
    }
}
