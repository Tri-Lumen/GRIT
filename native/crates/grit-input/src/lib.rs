//! Still-image loading and saving.
//!
//! [`load`] turns a file into 8-bit straight-alpha sRGB, applying orientation and
//! embedded colour profiles on the way. Input files are treated as hostile:
//! sizes are checked before pixels are allocated and decoder panics become errors.
//! Loading can take seconds (RAW, SVG, ffmpeg), so call it off the UI thread.

mod ffmpeg;
mod heif;
mod raster;
#[cfg(feature = "raw")]
mod raw;
mod save;
mod vector;

pub use grit_types::Image;
pub use save::{save, save_jpeg, save_png, save_tiff, save_webp, SaveOptions};

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Largest input file that is opened at all.
const MAX_FILE_BYTES: u64 = 1 << 30;

#[derive(Clone, Debug)]
pub struct Options {
    /// Scale down so neither side exceeds this. 0 keeps the source size.
    pub max_edge: u32,
    /// Exposure compensation in stops. Applies to RAW and EXR/HDR only.
    pub exposure_ev: f32,
    /// RAW only: brighten so the top 1% of pixels reaches white (at most two
    /// stops, never darker), much as camera JPEGs do. `exposure_ev` adds to it.
    pub raw_auto_brighten: bool,
    /// Refuse sources with more pixels than this, before decoding them.
    pub max_pixels: u64,
    /// ffmpeg binary for HEIC/AVIF. `None` searches `PATH`.
    pub ffmpeg: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Self { max_edge: 4096, exposure_ev: 0.0, raw_auto_brighten: true, max_pixels: 160_000_000, ffmpeg: None }
    }
}

/// What is known about the source. Every field is best-effort.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metadata {
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub date_time: Option<String>,
    /// As written in EXIF, in seconds, e.g. "1/250".
    pub exposure_time: Option<String>,
    pub f_number: Option<f32>,
    pub iso: Option<u32>,
    pub focal_length_mm: Option<f32>,
    /// Bits per channel in the source.
    pub bit_depth: Option<u8>,
    /// EXIF orientation that was applied (2..=8), or `None` if nothing was rotated.
    pub orientation: Option<u8>,
    /// An embedded ICC profile was converted to sRGB.
    pub icc_converted: bool,
    /// Things the user may want to know, e.g. "only the first frame was loaded".
    pub notes: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Loaded {
    pub image: Image,
    /// Short format name: "PNG", "RAW (CR2)", "HEIC" and so on.
    pub format: String,
    /// Oriented size before any `max_edge` downscale.
    pub original_size: (u32, u32),
    pub metadata: Metadata,
}

const RASTER_EXTS: &[&str] = &[
    "png", "apng", "jpg", "jpeg", "jpe", "jfif", "webp", "gif", "bmp", "qoi", "tga", "tif", "tiff",
    "exr", "hdr", "pnm", "pbm", "pgm", "ppm", "pam", "ico",
];
const OTHER_EXTS: &[&str] = &["svg", "svgz", "psd", "heic", "heif", "hif", "avif"];
#[cfg(feature = "raw")]
const RAW_EXTS: &[&str] = &[
    "ari", "arw", "cr2", "cr3", "crm", "crw", "dcr", "dcs", "dng", "erf", "iiq", "kdc", "mef",
    "mos", "mrw", "nef", "nrw", "orf", "ori", "pef", "qtk", "raf", "raw", "rw2", "rwl", "srw",
    "3fr", "fff", "x3f",
];
#[cfg(not(feature = "raw"))]
const RAW_EXTS: &[&str] = &[];

/// Lower-case extensions for file dialogs. HEIC/AVIF also need ffmpeg at run time.
pub fn extensions() -> &'static [&'static str] {
    static ALL: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| [RASTER_EXTS, OTHER_EXTS, RAW_EXTS].concat())
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Judged by extension only; the file is not opened.
pub fn is_supported(path: &Path) -> bool {
    extensions().contains(&extension(path).as_str())
}

pub fn load(path: &Path, opts: &Options) -> Result<Loaded, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load_inner(path, opts)))
        .unwrap_or_else(|_| Err("the file is damaged or unsupported (the decoder crashed)".into()))
}

fn load_inner(path: &Path, opts: &Options) -> Result<Loaded, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err("file is larger than 1 GiB".into());
    }
    let mut head = Vec::with_capacity(64);
    File::open(path)
        .and_then(|f| f.take(64).read_to_end(&mut head))
        .map_err(|e| e.to_string())?;
    let ext = extension(path);

    // Content first where the magic is unambiguous, so misnamed files still open.
    if head.starts_with(b"8BPS") {
        return raster::load_psd(path, opts);
    }
    if let Some(kind) = heif_brand(&head) {
        return match heif::load(path, kind, opts) {
            Ok(loaded) => Ok(loaded),
            Err(heif::Error::Failed(e)) => Err(e),
            Err(heif::Error::Unsupported(why)) => {
                ffmpeg::load(path, kind, opts).map_err(|e| format!("{e} ({why})"))
            }
        };
    }
    if RAW_EXTS.contains(&ext.as_str()) {
        #[cfg(feature = "raw")]
        return raw::load(path, &ext, opts);
    }
    if ext == "svg" || ext == "svgz" || head.starts_with(b"<svg") || head.starts_with(b"<?xml") {
        return vector::load(path, opts);
    }
    raster::load(path, opts)
}

/// HEIC/AVIF are ISO-BMFF files told apart by the brand in their `ftyp` box.
fn heif_brand(head: &[u8]) -> Option<&'static str> {
    if head.get(4..8) != Some(b"ftyp") {
        return None;
    }
    // Major brand, then compatible brands after the 4-byte minor version.
    let size = u32::from_be_bytes(head[..4].try_into().ok()?) as usize;
    let end = size.min(head.len());
    let brands: Vec<&[u8]> = head
        .get(8..end)?
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(_, b)| b.as_slice())
        .collect();
    if brands.iter().any(|b| matches!(*b, b"avif" | b"avis")) {
        Some("AVIF")
    } else if brands
        .iter()
        .any(|b| matches!(*b, b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"mif1" | b"msf1"))
    {
        Some("HEIC")
    } else {
        None
    }
}

pub(crate) fn check_size(width: u64, height: u64, opts: &Options) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("image has no pixels".into());
    }
    if width > 65_535 || height > 65_535 || width.saturating_mul(height) > opts.max_pixels {
        return Err(format!("image is too large ({width}x{height})"));
    }
    Ok(())
}

/// Apply `max_edge` and hand over the pixels.
pub(crate) fn finish(
    img: image::RgbaImage,
    format: impl Into<String>,
    metadata: Metadata,
    opts: &Options,
) -> Loaded {
    let original_size = img.dimensions();
    let edge = opts.max_edge;
    let img = if edge > 0 && img.width().max(img.height()) > edge {
        image::DynamicImage::ImageRgba8(img)
            .resize(edge, edge, image::imageops::FilterType::Triangle)
            .into_rgba8()
    } else {
        img
    };
    let image = Image { width: img.width(), height: img.height(), data: img.into_raw() };
    Loaded { image, format: format.into(), original_size, metadata }
}

/// Linear light to sRGB-encoded 8 bit.
pub(crate) fn srgb_encode(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0); // NaN stays NaN and casts to 0
    let e = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (e * 255.0 + 0.5) as u8
}
