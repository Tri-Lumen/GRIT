//! `cargo run -p grit-geom --release --example demo -- <out-dir>`
//! Renders a synthetic scene to PNG and times the pipeline at 1920x1080.

use std::time::Instant;

use grit_geom::*;
use grit_types::Image;
use tiny_skia::{IntSize, Pixmap};

fn scene(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / h as f32, y as f32 / h as f32);
            let mut c = [30.0 + 40.0 * fy, 30.0 + 20.0 * fy, 55.0 + 30.0 * fy];
            let d = (fx - 0.7).hypot(fy - 0.45);
            if d < 0.3 {
                let k = 1.0 - d * 2.0;
                c = [240.0 * k, 180.0 * k, 90.0 * k];
            }
            let ridge = 0.75 + 0.08 * (fx * 7.0).sin() + 0.04 * (fx * 17.0).sin();
            if fy > ridge {
                c = [20.0, 60.0 - 30.0 * (fy - ridge), 60.0];
            }
            if (1.15..1.5).contains(&fx) && (0.2..0.62).contains(&fy) {
                c = [120.0, 150.0, 165.0];
            }
            img.put(x, y, [c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    img
}

fn save(img: &Image, path: &std::path::Path) {
    let size = IntSize::from_wh(img.width, img.height).expect("size");
    // The demo scene is opaque, so straight and premultiplied agree.
    Pixmap::from_vec(img.data.clone(), size)
        .expect("pixmap")
        .save_png(path)
        .expect("save");
}

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or_else(|| ".".into()));
    let img = scene(1920, 1080);

    let mut s = GeomSettings::default();
    s.links.mode = LinkMode::Hybrid;
    s.nodes.shape = NodeShape::Mixed;
    for style in [
        &mut s.anchors.style,
        &mut s.chain.style,
        &mut s.labels.style,
        &mut s.grid.style,
        &mut s.studio.style,
    ] {
        style.enabled = true;
    }
    s.grid.style.opacity = 0.3;
    s.studio.style.opacity = 0.45;
    s.studio.style.color = [120, 220, 255, 255];
    s.chain.style.color = [255, 210, 120, 255];

    // Worst case: texture everywhere, so the whole point budget gets used.
    let mut busy = img.clone();
    for (i, px) in busy.data.chunks_mut(4).enumerate() {
        let (x, y) = (i % 1920, i / 1920);
        let n = (x / 24 * 7919 + y / 24 * 104_729) % 251;
        px[0] = (px[0] / 2).saturating_add(n as u8 / 2);
        px[1] = (px[1] / 2).saturating_add(n as u8 / 2);
    }

    let time_it = |name: &str, img: &Image, s: &GeomSettings| {
        let mut best = [f64::MAX; 3];
        for _ in 0..5 {
            let t0 = Instant::now();
            let a = analyze(img, s);
            let t1 = Instant::now();
            let l = layers(&a, s, 0.0, AudioLevels::default());
            let t2 = Instant::now();
            std::hint::black_box(composite(img, &l, 1.0));
            let t = [t1 - t0, t2 - t1, t2.elapsed()].map(|d| d.as_secs_f64() * 1e3);
            best = [0, 1, 2].map(|i| best[i].min(t[i]));
        }
        let a = analyze(img, s);
        let l = layers(&a, s, 0.0, AudioLevels::default());
        println!(
            "{name}: analyze {:.1} ms, layers {:.1} ms, composite {:.1} ms ({} points, {} primitives)",
            best[0],
            best[1],
            best[2],
            a.points.len(),
            l.iter().map(|l| l.primitives.len()).sum::<usize>()
        );
        l
    };

    time_it("default", &img, &GeomSettings::default());
    time_it("busy, default", &busy, &GeomSettings::default());
    let l = time_it("all layers", &img, &s);
    time_it("busy, all layers", &busy, &s);
    save(&composite(&img, &l, 1.0), &dir.join("geom_demo.png"));
    std::fs::write(dir.join("geom_demo.svg"), to_svg(&l, 1920, 1080)).expect("svg");

    s.studio.mode = StudioMode::Engraving;
    s.grid.kind = GridKind::Data;
    s.links.mode = LinkMode::Delaunay;
    let l = time_it("engraving + data", &img, &s);
    save(
        &composite(&img, &l, 1.0),
        &dir.join("geom_demo_engraving.png"),
    );
}
