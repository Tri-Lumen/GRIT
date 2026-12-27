//! `cargo run --release -p grit-fx --example demo -- <out-dir>`
//! Writes one PNG per effect and prints timings at 1920x1080.

use grit_fx::*;
use grit_types::{BlendMode, Image};
use std::time::Instant;

/// A procedural head-and-shoulders card with tone, colour and hard contours.
fn card(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    let (fw, fh) = (w as f32, h as f32);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 - fw / 2.0) / fh, y as f32 / fh);
            let mut c = [40.0 + 190.0 * x as f32 / fw, 90.0 + 80.0 * v, 190.0 - 110.0 * v];
            if (x * 12 / w).is_multiple_of(2) && v < 0.3 {
                c = [235.0, 220.0, 180.0];
            }
            let ellipse = |cx: f32, cy: f32, rx: f32, ry: f32| ((u - cx) / rx).powi(2) + ((v - cy) / ry).powi(2);
            if ellipse(0.0, 1.05, 0.42, 0.34) < 1.0 {
                c = [30.0, 34.0, 52.0];
            }
            let face = ellipse(0.0, 0.46, 0.19, 0.27);
            if face < 1.0 {
                let shade = 1.0 - 0.55 * ((u + 0.07).powi(2) + (v - 0.38).powi(2)).sqrt() * 2.2;
                c = [232.0 * shade, 176.0 * shade, 140.0 * shade];
            }
            for eye in [-0.075, 0.075] {
                if ellipse(eye, 0.41, 0.034, 0.018) < 1.0 {
                    c = [25.0, 20.0, 20.0];
                }
            }
            if ellipse(0.0, 0.6, 0.07, 0.016) < 1.0 {
                c = [130.0, 40.0, 50.0];
            }
            if ellipse(0.0, 0.25, 0.22, 0.12) < 1.0 {
                c = [55.0, 32.0, 24.0];
            }
            img.put(x, y, [c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    img
}

fn save(path: &std::path::Path, img: &Image) -> Result<(), Box<dyn std::error::Error>> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(file, img.width, img.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&img.data)?;
    Ok(())
}

fn cases() -> Vec<(&'static str, FxSettings)> {
    let d = FxSettings::default;
    let memory = |program, pal: usize| FxSettings {
        memory: MemorySettings { enabled: true, program, palette: PALETTES[pal].1, ..Default::default() },
        ..d()
    };
    let curtain = FxSettings {
        curtain: CurtainSettings { enabled: true, direction: CurtainDirection::Both, ..Default::default() },
        ..d()
    };
    let portrait = |treatment| FxSettings {
        portrait: PortraitSettings { enabled: true, treatment, ..Default::default() },
        ..d()
    };
    let source = |treatment| FxSettings {
        source: SourceSettings { treatment, ..Default::default() },
        ..d()
    };
    let mut full = memory(MemoryProgram::GlyphCloud, 4);
    full.memory.opacity = 0.75;
    full.curtain = curtain.curtain.clone();
    full.portrait = portrait(PortraitTreatment::Engrave).portrait;
    full.scanlines.strength = 0.25;
    full.grain.amount = 0.15;
    vec![
        ("identity", d()),
        ("archive", memory(MemoryProgram::Archive, 0)),
        ("echo", memory(MemoryProgram::Echo, 0)),
        ("glyphs", memory(MemoryProgram::GlyphCloud, 5)),
        ("curtain", curtain.clone()),
        ("halftone", portrait(PortraitTreatment::Halftone)),
        ("engrave", portrait(PortraitTreatment::Engrave)),
        ("portrait-source", portrait(PortraitTreatment::Source)),
        ("hybrid", source(SourceTreatment::Hybrid)),
        ("duotone", source(SourceTreatment::Duotone)),
        (
            "scan-grain",
            FxSettings {
                scanlines: ScanlineSettings { strength: 0.4, spacing: 6, speed: 30.0 },
                grain: GrainSettings { amount: 0.4 },
                ..d()
            },
        ),
        ("full-stack", full),
    ]
}

fn median_ms(mut f: impl FnMut()) -> f64 {
    let mut t: Vec<f64> = (0..11)
        .map(|_| {
            let start = Instant::now();
            f();
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(f64::total_cmp);
    t[t.len() / 2]
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).ok_or("usage: demo <out-dir>")?);
    std::fs::create_dir_all(&dir)?;
    let small = card(640, 480);
    let big = card(1920, 1080);
    for (name, s) in cases() {
        save(&dir.join(format!("{name}.png")), &apply(&small, &s, 0.8))?;
        let ms = median_ms(|| {
            std::hint::black_box(apply(&big, &s, 0.8));
        });
        println!("{name:16} {ms:7.2} ms");
    }
    let layer = apply(&big, &cases()[9].1, 0.0);
    for mode in BlendMode::ALL {
        let mut dst = big.clone();
        let ms = median_ms(|| blend(&mut dst, &layer, mode, 0.7));
        println!("blend {mode:10?} {ms:7.2} ms");
    }
    Ok(())
}
