use grit_ascii::*;
use grit_core::{Image, Settings};

/// A shaded sphere over a gradient.
fn scene(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f64 / w as f64, y as f64 / h as f64);
            let (dx, dy) = ((fx - 0.5) * w as f64 / h as f64, fy - 0.5);
            let r = (dx * dx + dy * dy).sqrt() / 0.4;
            let c = if r < 1.0 {
                let l = (1.0 - (dx + 0.15).hypot(dy + 0.15) * 2.2).max(0.05);
                [l * 255.0, l * 150.0, l * 60.0]
            } else {
                [fx * 60.0, fy * 120.0, 60.0 + fx * 120.0]
            };
            img.put(x, y, [c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    img
}

#[test]
fn every_charset_has_glyphs() {
    for cs in charsets().iter().filter(|c| !c.custom) {
        let chars: Vec<char> = if cs.braille {
            (0x2800..=0x28ff).filter_map(char::from_u32).collect()
        } else {
            cs.ramp.chars().collect()
        };
        // U+2800 and U+1680-style blanks have no ink by design
        assert_eq!(missing_glyphs(&chars), Vec::<char>::new(), "{}", cs.key);
    }
}

#[test]
fn renders_and_exports() {
    let src = scene(320, 240);
    let out_dir = std::env::var_os("GRIT_SAMPLES").map(std::path::PathBuf::from);
    for cs in charsets() {
        for ink in [AsciiColor::Flat, AsciiColor::Source] {
            let a = AsciiSettings {
                cols: 48.0,
                charset: cs.key.into(),
                ink,
                ..AsciiSettings::default()
            };
            let o = render(&src, &Settings::default(), &a);
            assert_eq!(o.lines.len() as u32, o.rows);
            assert!(o.lines.iter().all(|l| l.chars().count() as u32 == o.cols));
            assert_eq!(o.colors.is_some(), ink == AsciiColor::Source);
            let paper = [0x17, 0x17, 0x17, 255];
            assert!(o.image.data.chunks(4).any(|p| p != paper), "{}", cs.key);
            if let Some(dir) = &out_dir {
                let path = dir.join(format!("{}-{}.png", cs.key, ink.key()));
                let file = std::fs::File::create(path).unwrap();
                let mut enc = png::Encoder::new(file, o.image.width, o.image.height);
                enc.set_color(png::ColorType::Rgba);
                let mut w = enc.write_header().unwrap();
                w.write_image_data(&o.image.data).unwrap();
            }
        }
    }
}

#[test]
fn text_html_svg() {
    let a = AsciiSettings {
        cols: 10.0,
        charset: "custom".into(),
        custom: "<&> ".into(),
        ink: AsciiColor::Source,
        ..AsciiSettings::default()
    };
    let o = render(&scene(40, 40), &Settings::default(), &a);
    assert_eq!(o.txt().lines().count() as u32, o.rows);
    let html = o.html(&a, "a<b");
    assert!(html.contains("<title>a&lt;b</title>"));
    assert!(html.contains("<span style=\"color:rgb("));
    assert!(!html.contains("<&>"));
    let svg = o.svg(&a);
    assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
    assert!(svg.contains("&quot;Cascadia Mono&quot;"));
}

#[test]
fn edges() {
    let s = Settings::default();
    let empty = render(&Image::new(0, 0), &s, &AsciiSettings::default());
    assert_eq!((empty.image.width, empty.cols), (0, 0));
    // oversized grids stay inside the canvas limit
    let big = AsciiSettings {
        cols: 400.0,
        fsize: 40.0,
        scale: 16,
        atrans: true,
        ..AsciiSettings::default()
    };
    let o = render(&scene(64, 64), &s, &big);
    assert!(o.image.width <= 8192 && o.image.height <= 8192);
    assert_eq!(o.image.get(0, 0)[3], 0);
    let e = ExportSettings {
        sizemode: SizeMode::Preset,
        ..ExportSettings::default()
    };
    assert_eq!(e.scale(300, 200), 3);
}
