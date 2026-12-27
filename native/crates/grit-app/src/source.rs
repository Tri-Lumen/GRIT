//! Loading images and the built-in test card.

use grit_types::Image;
use std::path::Path;

pub fn load(path: &Path) -> Result<Image, String> {
    grit_input::load(path, &grit_input::Options::default()).map(|l| l.image)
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
