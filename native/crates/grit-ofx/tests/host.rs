//! Loads the built plug-in into `mock_host.c` (compiled here against the real
//! OpenFX headers) and checks the pixels against grit-core.
#![cfg(target_os = "linux")]

use grit_core::{Settings, Temporal};
use grit_types::Image;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const MANIFEST: &str = env!("CARGO_MANIFEST_DIR");

fn scratch() -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ofx");
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The cdylib cargo built for this test run. Classic cargo layouts put it beside
/// the test binary; the newer one gives each unit its own `<hash>/out`. The copy
/// in the profile directory is not used: `cargo test` leaves it stale.
fn plugin() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let here = exe.parent().unwrap();
    let siblings = here
        .parent()
        .and_then(Path::parent)
        .filter(|_| here.ends_with("out"))
        .and_then(|units| std::fs::read_dir(units).ok())
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path().join("out")));
    std::iter::once(here.to_path_buf())
        .chain(siblings)
        .map(|d| d.join("libgrit_ofx.so"))
        .filter(|p| p.exists())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
        .expect("libgrit_ofx.so not built")
}

fn mock_host() -> &'static Path {
    static HOST: OnceLock<PathBuf> = OnceLock::new();
    HOST.get_or_init(|| {
        let exe = scratch().join("mock_host");
        let st = Command::new(std::env::var("CC").unwrap_or_else(|_| "cc".into()))
            .args(["-std=gnu11", "-Wall", "-Werror", "-g", "-I"])
            .arg(format!("{MANIFEST}/third_party/openfx/include"))
            .arg(format!("{MANIFEST}/tests/mock_host.c"))
            .arg("-o")
            .arg(&exe)
            .arg("-ldl")
            .status()
            .expect("a C compiler is needed for this test");
        assert!(st.success(), "mock_host.c failed to compile");
        exe
    })
}

/// A source with a left-to-right luminance ramp, some colour, and varying
/// alpha. Rows are top-down.
fn source(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / (w - 1).max(1)) as u8;
            let a = 255 - (y * 3 % 128) as u8;
            img.put(x, y, [v, v.saturating_add((y % 7) as u8), v, a]);
        }
    }
    img
}

#[derive(Clone, Copy, PartialEq)]
enum Depth {
    Byte,
    Short,
    Float,
}

impl Depth {
    fn name(self) -> &'static str {
        match self {
            Depth::Byte => "byte",
            Depth::Short => "short",
            Depth::Float => "float",
        }
    }
    fn bpp(self) -> usize {
        match self {
            Depth::Byte => 4,
            Depth::Short => 8,
            Depth::Float => 16,
        }
    }
    fn encode(self, c: u8, out: &mut Vec<u8>) {
        match self {
            Depth::Byte => out.push(c),
            Depth::Short => out.extend((u16::from(c) * 257).to_ne_bytes()),
            Depth::Float => out.extend((f32::from(c) / 255.0).to_ne_bytes()),
        }
    }
    fn decode(self, b: &[u8]) -> u8 {
        match self {
            Depth::Byte => b[0],
            Depth::Short => {
                let v = u16::from_ne_bytes([b[0], b[1]]);
                assert_eq!(v % 257, 0, "not an expanded 8-bit value");
                (v / 257) as u8
            }
            Depth::Float => (f32::from_ne_bytes(b.try_into().unwrap()) * 255.0).round() as u8,
        }
    }
}

struct Run {
    /// Top-down RGBA8, decoded from the host buffer.
    image: Image,
    raw: Vec<u8>,
    log: String,
}

impl Run {
    fn status(&self) -> i32 {
        let line = self.log.lines().find(|l| l.starts_with("render ")).unwrap();
        line[7..].parse().unwrap()
    }
}

fn run(name: &str, src: &Image, depth: Depth, args: &[&str]) -> Run {
    let (input, output) = (
        scratch().join(format!("{name}.in")),
        scratch().join(format!("{name}.out")),
    );
    let (w, h) = (src.width, src.height);
    let mut bytes = Vec::new();
    for y in (0..h).rev() {
        for x in 0..w {
            for c in src.get(x, y) {
                depth.encode(c, &mut bytes);
            }
        }
    }
    std::fs::write(&input, bytes).unwrap();
    let out = Command::new(mock_host())
        .arg(plugin())
        .arg(format!("in={}", input.display()))
        .arg(format!("out={}", output.display()))
        .arg(format!("w={w}"))
        .arg(format!("h={h}"))
        .arg(format!("depth={}", depth.name()))
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{name}: {}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let raw = std::fs::read(&output).unwrap();
    let mut image = Image::new(w, h);
    // only meaningful where the plug-in wrote (the whole image by default)
    let windowed = args.iter().any(|a| a.starts_with("win="));
    if !windowed && !args.contains(&"abort=1") && !args.contains(&"comps=alpha") {
        for y in 0..h {
            for x in 0..w {
                let at = ((h - 1 - y) * w + x) as usize * depth.bpp();
                let n = depth.bpp() / 4;
                let px = std::array::from_fn(|c| depth.decode(&raw[at + c * n..at + (c + 1) * n]));
                image.put(x, y, px);
            }
        }
    }
    Run {
        image,
        raw,
        log: String::from_utf8(out.stdout).unwrap(),
    }
}

/// The plug-in's documented behaviour, rebuilt from grit-core alone.
fn expected(src: &Image, s: &Settings, cell: u32) -> Image {
    let (cols, rows) = (src.width.div_ceil(cell), src.height.div_ceil(cell));
    let mut padded = Image::new(cols * cell, rows * cell);
    for y in 0..padded.height {
        for x in 0..padded.width {
            padded.put(x, y, src.get(x.min(src.width - 1), y.min(src.height - 1)));
        }
    }
    let mut s = s.clone();
    s.cols = f64::from(cols);
    let grid = grit_core::process(&padded, &s);
    assert_eq!((grid.width, grid.height), (cols, rows));
    let mut out = src.clone();
    for y in 0..src.height {
        for x in 0..src.width {
            let c = grid.get(x / cell, y / cell);
            out.put(x, y, [c[0], c[1], c[2], src.get(x, y)[3]]);
        }
    }
    out
}

#[test]
fn every_depth_and_layout_matches_the_engine() {
    let src = source(37, 23); // neither side is a multiple of the cell
    let want = expected(&src, &Settings::default(), 4);
    for depth in [Depth::Byte, Depth::Short, Depth::Float] {
        for (pad, neg) in [(0, 0), (13, 0), (0, 1), (13, 1)] {
            let name = format!("layout-{}-{pad}-{neg}", depth.name());
            let r = run(
                &name,
                &src,
                depth,
                &[&format!("pad={pad}"), &format!("neg={neg}"), "org=-5,11"],
            );
            assert_eq!(r.status(), 0, "{name}");
            assert_eq!(r.image, want, "{name}");
        }
    }
}

#[test]
fn ramp_density_rises_and_colours_are_from_the_palette() {
    let src = source(128, 64);
    let r = run("ramp", &src, Depth::Byte, &["p.cellSize=1"]);
    let (ink, paper) = (Settings::default().c0, Settings::default().c1);
    let mut lit = [0u32; 8];
    for y in 0..64 {
        for x in 0..128 {
            let p = r.image.get(x, y);
            assert!([p[0], p[1], p[2]] == ink || [p[0], p[1], p[2]] == paper);
            lit[x as usize / 16] += u32::from([p[0], p[1], p[2]] == paper);
        }
    }
    assert!(lit.windows(2).all(|w| w[0] < w[1]), "{lit:?}");
}

#[test]
fn parameters_reach_the_engine() {
    let src = source(48, 32);
    let algos = grit_core::algorithms().len();
    let r = run("describe", &src, Depth::Byte, &[]);
    assert!(r
        .log
        .contains(&format!("param algorithm OfxParamTypeChoice {algos}\n")));
    for name in [
        "cellSize",
        "gridColumns",
        "palette",
        "brightness",
        "contrast",
        "strength",
    ] {
        assert!(r.log.contains(&format!("param {name} ")), "{name}");
    }

    let bayer4 = grit_core::algorithms()
        .iter()
        .position(|a| a.0 == "ord:bayer4")
        .unwrap();
    // game boy is third in the palette list
    let r = run(
        "params",
        &src,
        Depth::Byte,
        &[
            &format!("p.algorithm={bayer4}"),
            "p.palette=2",
            "p.brightness=20",
            "p.contrast=30",
            "p.strength=60",
            "p.cellSize=3",
            "p.mono=0",
        ],
    );
    let s = Settings {
        algo: "ord:bayer4".into(),
        palette: "gameboy".into(),
        bright: 20.0,
        contrast: 30.0,
        strength: 60.0,
        spread: 0.6,
        mono: false,
        ..Settings::default()
    };
    assert_eq!(r.image, expected(&src, &s, 3));

    let r = run("rgb", &src, Depth::Byte, &["p.ink=1,0,0", "p.paper=0,0,1"]);
    let s = Settings {
        c0: [255, 0, 0],
        c1: [0, 0, 255],
        ..Settings::default()
    };
    assert_eq!(r.image, expected(&src, &s, 4));
}

#[test]
fn render_scale_and_columns_size_the_cells() {
    let src = source(64, 40);
    let s = Settings::default();
    let half = run("half", &src, Depth::Byte, &["scale=0.5", "p.cellSize=8"]);
    assert_eq!(half.image, expected(&src, &s, 4));
    let cols = run("columns", &src, Depth::Byte, &["p.gridColumns=8"]);
    assert_eq!(cols.image, expected(&src, &s, 8));
    let tiny = run("tiny", &src, Depth::Byte, &["scale=0.01"]);
    assert_eq!(tiny.image, expected(&src, &s, 1));
}

#[test]
fn animation_follows_the_frame_number() {
    let src = source(64, 64);
    let args = |t: u32| {
        [
            format!("time={t}"),
            "p.grain=40".to_owned(),
            "p.animation=1".to_owned(),
            "p.cellSize=2".to_owned(),
        ]
    };
    let at = |name: &str, t| {
        let a = args(t);
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        run(name, &src, Depth::Byte, &a).image
    };
    let (a, b, again) = (at("t3", 3), at("t4", 4), at("t3b", 3));
    assert_ne!(a, b);
    assert_eq!(a, again);
    let s = Settings {
        noise: 40.0,
        tvar: Temporal::Noise,
        frame: Some(3),
        ..Settings::default()
    };
    assert_eq!(a, expected(&src, &s, 2));

    // with animation off the grain holds still
    let still = |t: &str| run(t, &src, Depth::Byte, &[t, "p.grain=40"]).image;
    assert_eq!(still("time=1"), still("time=9"));
}

#[test]
fn only_the_render_window_is_written() {
    let src = source(40, 30);
    let full = run("full", &src, Depth::Byte, &["org=10,20"]);
    // partly outside the image on purpose; the host checks nothing else moved
    let part = run(
        "window",
        &src,
        Depth::Byte,
        &["org=10,20", "win=17,25,90,33", "pad=8", "neg=1"],
    );
    assert_eq!(part.status(), 0);
    for y in 5..13 {
        let row = (y * 40 + 7) * 4..(y * 40 + 40) * 4;
        assert_eq!(part.raw[row.clone()], full.raw[row]);
    }
    assert!(part.raw[..5 * 160].iter().all(|&b| b == 0xab));
}

#[test]
fn premultiplied_alpha_round_trips() {
    let straight = Image::filled(16, 16, [255, 255, 255, 255]);
    let mut pre = straight.clone();
    for p in pre.data.chunks_mut(4) {
        p.copy_from_slice(&[128, 128, 128, 128]);
    }
    let r = run("premult", &pre, Depth::Byte, &["premult=1"]);
    // unpremultiplied to white, dithered to paper, premultiplied again
    let paper = Settings::default().c1;
    let half = |c: u8| (f32::from(c) * 128.0 / 255.0).round() as u8;
    assert_eq!(
        r.image.get(5, 5),
        [half(paper[0]), half(paper[1]), half(paper[2]), 128]
    );
}

#[test]
fn failures_are_status_codes() {
    let src = source(16, 16);
    let none = run("nosource", &src, Depth::Byte, &["nosource=1"]);
    assert_eq!(none.status(), 0);
    assert!(none.raw.iter().all(|&b| b == 0));

    let abort = run("abort", &src, Depth::Byte, &["abort=1"]);
    assert_eq!(abort.status(), 0);
    assert!(abort.raw.iter().all(|&b| b == 0xab));

    // kOfxStatErrImageFormat, for components and depths we did not ask for
    let alpha = run("alpha", &src, Depth::Byte, &["comps=alpha"]);
    assert_eq!(alpha.status(), 1000);
}

/// Property, action and type strings must be spelled as the headers spell them.
#[test]
fn ffi_strings_exist_in_the_headers() {
    let dir = format!("{MANIFEST}/third_party/openfx/include");
    let headers: String = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    let ffi = std::fs::read_to_string(format!("{MANIFEST}/src/ffi.rs")).unwrap();
    let mut seen = 0;
    for part in ffi.split(" = c\"").skip(1) {
        let s = &part[..part.find('"').unwrap()];
        // the RoI property is a documented prefix plus the clip name
        let needle = match s.strip_suffix("Source") {
            Some(prefix) if !prefix.is_empty() => prefix.to_owned(),
            _ => format!("\"{s}\""),
        };
        assert!(headers.contains(&needle), "{s} is not in the headers");
        seen += 1;
    }
    assert!(seen > 50, "only {seen} strings checked");
}
