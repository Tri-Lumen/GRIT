use grit_detect::*;
use grit_types::Image;
use std::time::Instant;

/// A chequered floor receding to a horizon under a plain sky.
fn floor(width: u32, height: u32) -> Image {
    let mut img = Image::new(width, height);
    let horizon = height as f32 * 0.4;
    for y in 0..height {
        for x in 0..width {
            let below = y as f32 + 0.5 - horizon;
            let c = if below <= 0.0 {
                [150, 190, 235, 255]
            } else {
                let z = height as f32 / below;
                let u = (x as f32 - width as f32 / 2.0) / height as f32 * z;
                if ((u * 3.0).floor() + (z * 3.0).floor()) as i64 % 2 == 0 {
                    [200, 180, 150, 255]
                } else {
                    [60, 45, 35, 255]
                }
            };
            img.put(x, y, c);
        }
    }
    img
}

#[test]
#[cfg_attr(debug_assertions, ignore = "needs --release")]
fn depth_matches_input_size_and_near_is_bright() {
    let det = Detector::new().unwrap();
    let img = floor(640, 480);
    for pass in ["first", "repeat"] {
        let t = Instant::now();
        let d = det.depth(&img).unwrap();
        println!("depth 640x480 ({pass}): {:?}", t.elapsed());
        assert_eq!(d.len(), 640 * 480);
        assert_eq!(d.iter().min(), Some(&0));
        assert!(*d.iter().max().unwrap() >= 250);
        let row = |y: usize| {
            d[y * 640..(y + 1) * 640]
                .iter()
                .map(|&v| v as u32)
                .sum::<u32>()
                / 640
        };
        let (sky, far, near) = (row(40), row(230), row(470));
        println!("sky {sky}, far floor {far}, near floor {near}");
        assert!(near > far + 40 && near > sky + 100);
    }
}

#[test]
#[cfg_attr(debug_assertions, ignore = "needs --release")]
fn depth_handles_odd_sizes() {
    let det = Detector::new().unwrap();
    // More shapes than are cached, including one that was evicted.
    for (w, h) in [(1, 1), (7, 900), (900, 7), (320, 200), (200, 320), (1, 1)] {
        let t = Instant::now();
        let d = det
            .depth(&Image::filled(w, h, [128, 128, 128, 255]))
            .unwrap();
        println!("depth {w}x{h}: {:?}", t.elapsed());
        assert_eq!(d.len(), (w * h) as usize);
    }
}

#[test]
fn depth_rejects_bad_images() {
    let det = Detector::new().unwrap();
    assert!(det.depth(&Image::new(0, 0)).is_err());
}

#[test]
fn depth_model_is_bundled() {
    let m = depth_model();
    assert!(m.installed);
    assert_eq!(m.size, 27_258_801);
}
