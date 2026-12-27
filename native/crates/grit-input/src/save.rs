//! Savers. Each writes to a temporary file and renames it over the target, so a
//! failed save never leaves a truncated file behind.

use grit_types::Image;
use image::{ExtendedColorType, ImageEncoder};
use std::path::Path;

#[derive(Clone, Copy, Debug)]
pub struct SaveOptions {
    /// 1..=100.
    pub jpeg_quality: u8,
}

impl Default for SaveOptions {
    fn default() -> Self {
        Self { jpeg_quality: 92 }
    }
}

/// Choose the format from the extension: png, jpg/jpeg, webp, tif/tiff.
pub fn save(path: &Path, img: &Image, opts: &SaveOptions) -> Result<(), String> {
    match crate::extension(path).as_str() {
        "png" => save_png(path, img),
        "jpg" | "jpeg" => save_jpeg(path, img, opts.jpeg_quality),
        "webp" => save_webp(path, img),
        "tif" | "tiff" => save_tiff(path, img),
        other => Err(format!("cannot save \".{other}\" files; use png, jpg, webp or tiff")),
    }
}

/// 8-bit RGBA; alpha is kept.
pub fn save_png(path: &Path, img: &Image) -> Result<(), String> {
    write(path, img, |out| {
        image::codecs::png::PngEncoder::new(out).write_image(&img.data, img.width, img.height, ExtendedColorType::Rgba8)
    })
}

/// JPEG has no alpha, so transparency is composited over white.
pub fn save_jpeg(path: &Path, img: &Image, quality: u8) -> Result<(), String> {
    let rgb: Vec<u8> = img
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = u32::from(p[3]);
            let over = |c: u8| ((u32::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
            [over(p[0]), over(p[1]), over(p[2])]
        })
        .collect();
    write(path, img, |out| {
        image::codecs::jpeg::JpegEncoder::new_with_quality(out, quality.clamp(1, 100))
            .write_image(&rgb, img.width, img.height, ExtendedColorType::Rgb8)
    })
}

/// Lossless WebP with alpha.
pub fn save_webp(path: &Path, img: &Image) -> Result<(), String> {
    write(path, img, |out| {
        image::codecs::webp::WebPEncoder::new_lossless(out).write_image(
            &img.data,
            img.width,
            img.height,
            ExtendedColorType::Rgba8,
        )
    })
}

/// 8-bit RGBA TIFF.
pub fn save_tiff(path: &Path, img: &Image) -> Result<(), String> {
    write(path, img, |out| {
        image::codecs::tiff::TiffEncoder::new(out).write_image(&img.data, img.width, img.height, ExtendedColorType::Rgba8)
    })
}

fn write(
    path: &Path,
    img: &Image,
    encode: impl FnOnce(&mut std::io::Cursor<Vec<u8>>) -> image::ImageResult<()>,
) -> Result<(), String> {
    let len = u64::from(img.width) * u64::from(img.height) * 4;
    if len == 0 || img.data.len() as u64 != len {
        return Err("image buffer does not match its size".into());
    }
    let mut out = std::io::Cursor::new(Vec::new());
    encode(&mut out).map_err(|e| e.to_string())?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = std::path::PathBuf::from(tmp);
    std::fs::write(&tmp, out.into_inner())
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
}
