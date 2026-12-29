//! `cargo run --release -p grit-gpu --example bench`

// grit-core allows this too
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

use grit_core::{Distance, Image, Mode, Settings};
use std::time::Instant;

fn time(mut f: impl FnMut()) -> f64 {
    f();
    let mut v: Vec<f64> = (0..7)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let Some(gpu) = grit_gpu::Gpu::new() else {
        println!("no adapter");
        return;
    };
    println!(
        "adapter: {:?}",
        gpu.adapter_info().map(|a| (&a.name, a.device_type))
    );
    let mut src = Image::new(1920, 1080);
    let mut r = grit_core::Mulberry::new(1);
    for p in src.data.chunks_exact_mut(4) {
        p.fill((r.next() * 256.0) as u8);
        p[1] = (r.next() * 256.0) as u8;
        p[3] = 255;
    }
    let base = Settings {
        algo: "ord:bayer8".into(),
        cols: 1920.0,
        mono: false,
        ..Settings::default()
    };
    let cases = [
        ("bayer8 duo rgb", base.clone()),
        (
            "bayer8 cga16 rgb",
            Settings {
                palette: "cga16".into(),
                ..base.clone()
            },
        ),
        (
            "bayer8 cga16 oklab",
            Settings {
                palette: "cga16".into(),
                dist: Distance::Perceptual,
                ..base.clone()
            },
        ),
        (
            "screen cmyk",
            Settings {
                algo: "ord:screen".into(),
                cmyk: true,
                ..base.clone()
            },
        ),
        (
            "image adjust",
            Settings {
                mode: Mode::Image,
                contrast: 20.0,
                sat: 130.0,
                ..base.clone()
            },
        ),
    ];
    println!("1920x1080, median of 7, ms (includes upload and readback)");
    for (name, s) in cases {
        let cpu = time(|| {
            std::hint::black_box(grit_core::process(&src, &s));
        });
        let g = time(|| {
            std::hint::black_box(gpu.process(&src, &s).unwrap());
        });
        println!(
            "{name:<20} cpu {cpu:8.1}  gpu {g:8.1}  redone {}",
            gpu.last_flagged()
        );
    }
}
