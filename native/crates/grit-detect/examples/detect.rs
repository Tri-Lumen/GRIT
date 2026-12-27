//! `cargo run --release -p grit-detect --example detect -- OUTDIR PHOTO...`
//! Writes `<name>.overlay.png` and `<name>.mask.png` and prints timings.

use grit_detect::*;
use grit_types::{Image, Point, Primitive};
use std::time::Instant;

fn line(img: &mut Image, a: Point, b: Point, width: f32, c: [u8; 4]) {
    let n = (b[0] - a[0]).hypot(b[1] - a[1]).ceil().max(1.0) as usize;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        dot(
            img,
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
            width / 2.0,
            c,
        );
    }
}

fn dot(img: &mut Image, p: Point, r: f32, c: [u8; 4]) {
    let r = r.max(0.6);
    for y in (p[1] - r).floor() as i64..=(p[1] + r).ceil() as i64 {
        for x in (p[0] - r).floor() as i64..=(p[0] + r).ceil() as i64 {
            let inside = (x as f32 + 0.5 - p[0]).hypot(y as f32 + 0.5 - p[1]) <= r;
            if inside && x >= 0 && y >= 0 && x < img.width as i64 && y < img.height as i64 {
                img.put(x as u32, y as u32, [c[0], c[1], c[2], 255]);
            }
        }
    }
}

fn save(img: &Image, path: &str) {
    image::save_buffer(
        path,
        &img.data,
        img.width,
        img.height,
        image::ExtendedColorType::Rgba8,
    )
    .expect("write png");
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let out = args.next().expect("output directory");
    let detector = Detector::new()?;
    let t = Instant::now();
    detector.preload()?;
    println!("load all models: {:?}", t.elapsed());
    for path in args {
        let rgba = image::open(&path)?.to_rgba8();
        let img = Image {
            width: rgba.width(),
            height: rgba.height(),
            data: rgba.into_raw(),
        };
        let name = std::path::Path::new(&path)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        println!("== {name} {}x{}", img.width, img.height);
        let none = Wanted::default();
        for (what, w) in [
            (
                "faces",
                Wanted {
                    faces: true,
                    ..none
                },
            ),
            ("faces+mesh", Wanted { mesh: true, ..none }),
            (
                "objects",
                Wanted {
                    objects: true,
                    ..none
                },
            ),
            ("objects+pose", Wanted { pose: true, ..none }),
            (
                "seg(auto)",
                Wanted {
                    segmentation: true,
                    ..none
                },
            ),
            ("all", Wanted::ALL),
        ] {
            let t = Instant::now();
            detector.detect(&img, w)?;
            println!("  {what}: {:?}", t.elapsed());
        }
        let d = detector.detect(&img, Wanted::ALL)?;
        for f in &d.faces {
            println!("  face {:.2} {:?}", f.score, f.rect);
        }
        println!(
            "  meshes {} poses {:?}",
            d.mesh.len(),
            d.poses.iter().map(|p| p.score).collect::<Vec<_>>()
        );
        for o in &d.objects {
            println!("  {} {:.2}", o.label, o.score);
        }
        println!("  focus {:?}", focus_rect(&d));
        let mut canvas = img.clone();
        for layer in overlay(&d, OverlayStyle::default()) {
            for p in layer.primitives {
                match p {
                    Primitive::Line { a, b, width, color } => line(&mut canvas, a, b, width, color),
                    Primitive::Polyline {
                        points,
                        closed,
                        width,
                        color,
                    } => {
                        let n = points.len();
                        for i in 0..n - usize::from(!closed) {
                            line(&mut canvas, points[i], points[(i + 1) % n], width, color);
                        }
                    }
                    Primitive::Circle {
                        center,
                        radius,
                        color,
                        ..
                    } => dot(&mut canvas, center, radius, color),
                    _ => {}
                }
            }
        }
        save(&canvas, &format!("{out}/{name}.overlay.png"));
        if let Some(mask) = &d.mask {
            let mut m = mask_image(
                &img,
                mask,
                MaskMode::Emphasise {
                    dim: 0.8,
                    desaturate: 1.0,
                },
            );
            // Tint the subject so the mask edge is easy to judge.
            for (p, &a) in m.data.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
                p[1] = p[1].saturating_add(a / 5);
            }
            save(&m, &format!("{out}/{name}.mask.png"));
        } else {
            println!("  no mask");
        }
    }
    Ok(())
}
