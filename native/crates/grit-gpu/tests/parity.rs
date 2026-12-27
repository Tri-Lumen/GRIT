//! GPU output must equal `grit_core::process` byte for byte. Skips without an
//! adapter.

// grit-core allows this too
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

use grit_core::{Distance, HtShape, Image, Mode, PalMap, Settings, Temporal};
use grit_gpu::Gpu;
use std::sync::{Mutex, MutexGuard, OnceLock};

fn noise_image(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    let mut r = grit_core::Mulberry::new(99);
    for p in img.data.chunks_exact_mut(4) {
        for c in p.iter_mut() {
            *c = (r.next() * 256.0) as u8;
        }
    }
    img
}

fn ramp_image(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / (w - 1)) as u8;
            let u = (y * 255 / (h - 1)) as u8;
            // grey top half, colour gradient below
            let c = if y < h / 2 {
                [v, v, v, 255]
            } else {
                [v, u, 255 - v, 200]
            };
            img.put(x, y, c);
        }
    }
    img
}

#[derive(Default)]
struct Tally {
    cases: usize,
    pixels: usize,
    flagged: usize,
    bad_cases: Vec<String>,
}

impl Tally {
    fn check(&mut self, gpu: &Gpu, src: &Image, s: &Settings, name: &str) {
        let got = gpu
            .process(src, s)
            .unwrap_or_else(|| panic!("{name}: unsupported"));
        let want = grit_core::process(src, s);
        assert_eq!((got.width, got.height), (want.width, want.height), "{name}");
        let bad = got
            .data
            .chunks_exact(4)
            .zip(want.data.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count();
        self.cases += 1;
        self.pixels += (got.width * got.height) as usize;
        self.flagged += gpu.last_flagged();
        if bad != 0 {
            self.bad_cases.push(format!("{name}: {bad} pixels"));
        }
    }

    fn finish(self, what: &str) {
        eprintln!(
            "{what}: {} cases, {} pixels, {} redone on CPU ({:.3}%), {} mismatched cases",
            self.cases,
            self.pixels,
            self.flagged,
            100.0 * self.flagged as f64 / self.pixels.max(1) as f64,
            self.bad_cases.len()
        );
        assert!(self.bad_cases.is_empty(), "{:#?}", self.bad_cases);
    }
}

fn create() -> Option<Gpu> {
    let g = Gpu::new();
    match &g {
        Some(g) => eprintln!(
            "adapter: {:?}",
            g.adapter_info().map(|a| (&a.name, a.backend))
        ),
        None => eprintln!("SKIPPED: no wgpu adapter"),
    }
    g
}

/// One device shared by all tests, used by one at a time: creating several at
/// once crashed the Windows software adapter in CI.
fn gpu() -> Option<MutexGuard<'static, Gpu>> {
    static GPU: OnceLock<Option<Mutex<Gpu>>> = OnceLock::new();
    let shared = GPU.get_or_init(|| create().map(Mutex::new)).as_ref()?;
    Some(shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

fn base() -> Settings {
    Settings {
        algo: "ord:bayer8".into(),
        cols: 197.0,
        ..Settings::default()
    }
}

fn ordered_keys() -> Vec<String> {
    grit_core::algorithms()
        .into_iter()
        .map(|a| a.0)
        .filter(|k| k.starts_with("ord:"))
        .collect()
}

#[test]
fn every_ordered_algorithm() {
    let Some(gpu) = gpu() else { return };
    let mut t = Tally::default();
    let sources = [noise_image(211, 133), ramp_image(256, 128)];
    for algo in ordered_keys() {
        for (i, src) in sources.iter().enumerate() {
            for (palette, mono) in [("duo", true), ("pico8", false), ("gameboy", true)] {
                for dist in [Distance::Fast, Distance::Perceptual] {
                    let s = Settings {
                        algo: algo.clone(),
                        palette: palette.into(),
                        mono,
                        dist,
                        ..base()
                    };
                    t.check(&gpu, src, &s, &format!("{algo} {palette} {dist:?} src{i}"));
                }
            }
        }
    }
    t.finish("algorithms");
}

#[test]
fn every_palette_and_tone_mapping() {
    let Some(gpu) = gpu() else { return };
    let mut t = Tally::default();
    let src = ramp_image(256, 128);
    let noise = noise_image(197, 120);
    for (palette, _) in grit_core::palettes() {
        for palmap in [PalMap::Rgb, PalMap::Luma] {
            for dist in [Distance::Fast, Distance::Perceptual] {
                let s = Settings {
                    palette: palette.into(),
                    mono: false,
                    palmap,
                    dist,
                    ..base()
                };
                let name = format!("{palette} {palmap:?} {dist:?}");
                t.check(&gpu, &src, &s, &name);
                t.check(&gpu, &noise, &s, &name);
            }
        }
    }
    for levels in [3.0, 16.0, 64.0] {
        for depth in [0.0, 5.0, 32.0] {
            let s = Settings {
                palette: "gray".into(),
                levels,
                depth,
                ..base()
            };
            t.check(&gpu, &src, &s, &format!("gray {levels} depth {depth}"));
        }
    }
    t.finish("palettes");
}

#[test]
fn tone_controls() {
    let Some(gpu) = gpu() else { return };
    let mut t = Tally::default();
    let sources = [noise_image(211, 133), ramp_image(256, 128)];
    let mut r = grit_core::Mulberry::new(5);
    let mut pick = |lo: f64, hi: f64| (lo + r.next() * (hi - lo)).round();
    for i in 0..60 {
        let mut s = Settings {
            mode: if i % 2 == 0 {
                Mode::Image
            } else {
                Mode::Dither
            },
            mono: i % 3 == 0,
            bright: pick(-100.0, 100.0),
            contrast: pick(-100.0, 100.0),
            gamma: pick(3.0, 30.0) / 10.0,
            sat: if i % 5 == 0 { 100.0 } else { pick(0.0, 200.0) },
            invert: i % 4 < 2,
            spread: pick(0.0, 20.0) / 10.0,
            bias: pick(-100.0, 100.0),
            palette: ["duo", "cga", "sweetie"][i % 3].into(),
            ..base()
        };
        // round values are the ones that land on rounding boundaries
        if i % 6 < 2 {
            (s.bright, s.contrast, s.gamma, s.sat) = (10.0, 50.0, 1.0, 50.0);
        }
        t.check(&gpu, &sources[i / 2 % 2], &s, &format!("tone {i}"));
    }
    t.finish("adjust");
}

#[test]
fn temporal_effects_grain_and_screens() {
    let Some(gpu) = gpu() else { return };
    let mut t = Tally::default();
    let src = noise_image(211, 133);
    for &tvar in Temporal::ALL {
        for algo in [
            "ord:bayer4",
            "ord:magic3",
            "ord:rings",
            "ord:screen",
            "ord:white",
        ] {
            for frame in [1, 17] {
                let s = Settings {
                    algo: algo.into(),
                    tvar,
                    frame: Some(frame),
                    ..base()
                };
                t.check(&gpu, &src, &s, &format!("{tvar:?} {algo} {frame}"));
            }
        }
    }
    for &htshape in HtShape::ALL {
        for cmyk in [false, true] {
            for (spread, ucr) in [(1.0, 70.0), (0.0, 100.0), (1.7, 0.0)] {
                let s = Settings {
                    algo: "ord:screen".into(),
                    mono: false,
                    htshape,
                    htgain: 30.0,
                    cmyk,
                    spread,
                    ucr,
                    ..base()
                };
                t.check(
                    &gpu,
                    &src,
                    &s,
                    &format!("{htshape:?} cmyk={cmyk} {spread} {ucr}"),
                );
            }
        }
    }
    let fx = Settings {
        noise: 30.0,
        mono: false,
        ..base()
    };
    t.check(&gpu, &src, &fx, "grain");
    let fx = Settings {
        fxblur: 1.0,
        fxedge: 40.0,
        fxscan: 50.0,
        fxslice: 30.0,
        ..base()
    };
    t.check(&gpu, &src, &fx, "effects");
    t.finish("temporal/screens");
}

#[test]
fn large_grid() {
    let Some(gpu) = gpu() else { return };
    let mut t = Tally::default();
    let src = noise_image(1600, 1000);
    for dist in [Distance::Fast, Distance::Perceptual] {
        let s = Settings {
            cols: 1201.0,
            palette: "cga16".into(),
            mono: false,
            dist,
            ..base()
        };
        t.check(&gpu, &src, &s, &format!("large {dist:?}"));
    }
    t.finish("large");
}

#[test]
fn unsupported_is_none() {
    let Some(gpu) = gpu() else { return };
    let src = ramp_image(64, 32);
    for s in [
        Settings {
            algo: "ed:fs".into(),
            ..base()
        },
        Settings {
            algo: "ord:nope".into(),
            ..base()
        },
        Settings {
            mode: Mode::Image,
            noise: 5.0,
            ..base()
        },
        Settings {
            mode: Mode::Image,
            fxblur: 1.0,
            ..base()
        },
        Settings {
            gamma: f64::NAN,
            ..base()
        },
    ] {
        assert!(gpu.process(&src, &s).is_none(), "{s:?}");
    }
    assert!(gpu.process(&Image::new(0, 0), &base()).is_none());
}
