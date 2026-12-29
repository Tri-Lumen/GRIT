//! SVG rasterisation. External files and URLs referenced by the SVG are never read.

use crate::{check_size, finish, Loaded, Metadata, Options};
use resvg::{tiny_skia, usvg};
use std::io::Read;
use std::path::Path;

const MAX_SVG_BYTES: u64 = 32 << 20;
/// Small drawings are rasterised up to this long edge, since vectors scale freely.
const MIN_RASTER_EDGE: f32 = 1024.0;

pub(crate) fn load(path: &Path, opts: &Options) -> Result<Loaded, String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&data[..])
            .take(MAX_SVG_BYTES + 1)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        out
    } else {
        data
    };
    if data.len() as u64 > MAX_SVG_BYTES {
        return Err("SVG is larger than 32 MiB".into());
    }
    let opts = opts.clone();
    // Deeply nested documents recurse; give them a roomy stack of their own.
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || render(&data, &opts))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "the SVG renderer crashed".to_string())?
}

fn render(data: &[u8], opts: &Options) -> Result<Loaded, String> {
    let default_data = usvg::ImageHrefResolver::default_data_resolver();
    // System fonts are loaded once, the first time a document has text.
    static FONTS: std::sync::LazyLock<usvg::FontdbResolver> = std::sync::LazyLock::new(usvg::FontdbResolver::system);
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            // Embedded bitmaps only, and only modest ones; no nested SVG.
            resolve_data: Box::new(move |mime, bytes, o, r| {
                let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
                    .with_guessed_format()
                    .ok()?
                    .into_dimensions()
                    .ok()?;
                if u64::from(w) * u64::from(h) > 40_000_000 {
                    return None;
                }
                default_data(mime, bytes, o, r)
            }),
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &*FONTS,
    };
    let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &resolvers).map_err(|e| format!("SVG: {e}"))?;

    let size = tree.size();
    let long = size.width().max(size.height());
    if !long.is_finite() || long <= 0.0 {
        return Err("SVG has no usable size".into());
    }
    let cap = if opts.max_edge > 0 { opts.max_edge as f32 } else { f32::INFINITY };
    let scale = long.max(MIN_RASTER_EDGE).min(cap) / long;
    let w = (size.width() * scale).round().max(1.0) as u32;
    let h = (size.height() * scale).round().max(1.0) as u32;
    check_size(w.into(), h.into(), opts)?;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or("SVG is too large")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());

    let straight: Vec<u8> = pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect();
    let img = image::RgbaImage::from_raw(w, h, straight).ok_or("SVG render failed")?;
    let mut loaded = finish(img, "SVG", Metadata::default(), opts);
    loaded.original_size = (size.width().round() as u32, size.height().round() as u32);
    Ok(loaded)
}
