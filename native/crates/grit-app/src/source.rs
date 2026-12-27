//! Loading and saving images, and the built-in test card.

use grit_types::Image;
use std::path::Path;

/// Larger inputs are scaled down on load, to keep renders responsive.
const MAX_EDGE: u32 = 4096;

pub fn load(path: &Path) -> Result<Image, String> {
    let mut reader = image::ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    reader.limits(limits);
    let mut img = reader.decode().map_err(|e| e.to_string())?;
    if img.width().max(img.height()) > MAX_EDGE {
        img = img.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::Triangle);
    }
    let rgba = img.into_rgba8();
    Ok(Image { width: rgba.width(), height: rgba.height(), data: rgba.into_raw() })
}

pub fn save_png(path: &Path, img: &Image) -> Result<(), String> {
    image::save_buffer_with_format(path, &img.data, img.width, img.height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

/// Gradients, a lit sphere and hard-edged shapes: enough to exercise every stage.
pub fn test_card() -> Image {
    let (w, h) = (960u32, 720u32);
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32, y as f32);
            let mut c = [20.0 + 200.0 * fx / w as f32, 40.0 + 90.0 * fy / h as f32, 120.0];
            let (dx, dy) = ((fx - 360.0) / 220.0, (fy - 340.0) / 220.0);
            let d = dx * dx + dy * dy;
            if d < 1.0 {
                let light = (0.15 + 0.85 * (-0.5 * dx - 0.6 * dy + 0.62 * (1.0 - d).sqrt()).max(0.0)) * 255.0;
                c = [light, light * 0.82, light * 0.65];
            }
            if (640.0..860.0).contains(&fx) && (120.0..340.0).contains(&fy) {
                c = [235.0, 230.0, 215.0];
            }
            if fy > 420.0 && fx > 560.0 && (fx - 560.0) * 0.8 > (600.0 - fy) {
                c = [30.0, 28.0, 36.0];
            }
            if fy > 640.0 {
                c = [(x * 16 / w) as f32 * 17.0; 3];
            }
            img.put(x, y, [c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    img
}
