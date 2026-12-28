//! Properties the goldens cannot cover: resampling, edge sizes, determinism.

use grit_core::{algorithms, process, upscale_nearest, Effect, Image, Mode, Settings};

fn gradient(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let g = (x * 255 / w.max(2).saturating_sub(1).max(1)).min(255) as u8;
            img.put(x, y, [g, g, g, 255]);
        }
    }
    img
}

#[test]
fn downscales_to_the_grid() {
    let out = process(&gradient(640, 480), &Settings::default());
    assert_eq!((out.width, out.height), (160, 120));
}

#[test]
fn degenerate_sizes_do_not_panic() {
    for (w, h) in [(1, 1), (1, 9), (9, 1), (3, 2)] {
        for (key, _) in algorithms() {
            let mut s = Settings {
                algo: key,
                cols: 1.0,
                ..Settings::default()
            };
            for e in Effect::ALL {
                *s.effect_amount_mut(*e) = e.max();
            }
            process(&gradient(w, h), &s);
            s.cols = 16.0;
            process(&gradient(w, h), &s);
        }
    }
    assert_eq!(
        process(&Image::new(0, 0), &Settings::default()),
        Image::new(0, 0)
    );
}

#[test]
fn renders_are_repeatable() {
    let src = gradient(300, 200);
    for algo in ["ord:white", "ord:blue", "ed:fs"] {
        let s = Settings {
            algo: algo.into(),
            noise: 30.0,
            fxslice: 50.0,
            ..Settings::default()
        };
        assert_eq!(process(&src, &s), process(&src, &s), "{algo}");
    }
}

#[test]
fn image_mode_respects_the_ceiling_and_pixel_size() {
    let s = Settings {
        mode: Mode::Image,
        imgres: 480,
        imgpx: 4.0,
        ..Settings::default()
    };
    let out = process(&gradient(960, 640), &s);
    assert_eq!((out.width, out.height), (120, 80));
}

#[test]
fn upscale_repeats_pixels() {
    let src = gradient(5, 3);
    let big = upscale_nearest(&src, 3);
    assert_eq!((big.width, big.height), (15, 9));
    for y in 0..9 {
        for x in 0..15 {
            assert_eq!(big.get(x, y), src.get(x / 3, y / 3));
        }
    }
}

#[test]
fn ostromoukhov_tracks_tone() {
    let s = Settings {
        algo: "ed:ostro".into(),
        cols: 128.0,
        ..Settings::default()
    };
    // the default palette is two-tone, so every pixel is one of two colours
    let out = process(&gradient(128, 64), &s);
    let mut lit = [0u32; 8];
    for y in 0..64 {
        for x in 0..128 {
            let p = out.get(x, y);
            let p = [p[0], p[1], p[2]];
            assert!(p == s.c0 || p == s.c1, "{p:?}");
            lit[x as usize / 16] += u32::from(p == s.c1);
        }
    }
    assert!(lit.windows(2).all(|w| w[0] < w[1]), "{lit:?}");
    let fs = Settings {
        algo: "ed:fs".into(),
        ..s.clone()
    };
    assert_ne!(out, process(&gradient(128, 64), &fs));
}
