//! Parity with index.html; regenerate with `node tests/gen_goldens.js`.

use grit_ascii::*;
use grit_core::{Image, Mulberry};
use serde_json::Value;
use std::io::Read;

fn goldens() -> Value {
    let mut s = String::new();
    flate2::read::GzDecoder::new(&include_bytes!("fixtures/goldens.json.gz")[..])
        .read_to_string(&mut s)
        .unwrap();
    serde_json::from_str(&s).unwrap()
}

/// The generator in gen_goldens.js.
fn test_image(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    let mut rnd = Mulberry::new(12345);
    for y in 0..h {
        for x in 0..w {
            let g = (f64::from(x) / f64::from(w - 1) * 255.0 + 0.5).floor() as u8;
            let c = if f64::from(y) < f64::from(h) / 4.0 {
                [g, g, g]
            } else if f64::from(y) < f64::from(h) / 2.0 {
                let b = (f64::from(y) / f64::from(h - 1) * 255.0 + 0.5).floor() as u8;
                [g, 255 - g, b]
            } else if f64::from(y) < f64::from(h) * 3.0 / 4.0 {
                if ((x >> 3) + (y >> 3)) & 1 == 1 {
                    [230, 40, 60]
                } else {
                    [20, 180, 200]
                }
            } else {
                std::array::from_fn(|_| (rnd.next() * 256.0) as u8)
            };
            img.put(x, y, [c[0], c[1], c[2], 255]);
        }
    }
    img
}

fn text(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_owned)
}

fn config(cfg: &Value) -> Config {
    let mut c = Config::default();
    for (k, v) in cfg.as_object().unwrap() {
        assert!(c.set(k, &text(v)), "rejected {k}={v}");
    }
    c
}

#[test]
fn glyph_grid_matches_js() {
    let g = goldens();
    let cases = g["cases"].as_array().unwrap();
    let mut bad = Vec::new();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut c = config(&case["cfg"]);
        c.settings.frame = case["frame"].as_u64().map(|f| f as u32);
        let cols = case["cols"].as_u64().unwrap() as u32;
        let rows = case["rows"].as_u64().unwrap() as u32;
        let src = if case["braille"].as_bool().unwrap() {
            test_image(cols * 2, rows * 4)
        } else {
            test_image(cols, rows)
        };
        let got = grid_sized(&src, &c.settings, &c.ascii, cols, rows);
        let lines: Vec<&str> = case["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        if got.lines != lines {
            bad.push(format!("{name}: lines"));
        }
        let colors: Option<Vec<[u8; 3]>> = serde_json::from_value(case["colors"].clone()).unwrap();
        if got.colors != colors {
            bad.push(format!("{name}: colours"));
        }
    }
    println!("{} cases, {} mismatches", cases.len(), bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn looks_match_apply_look() {
    let g = goldens();
    let want = g["looks"].as_object().unwrap();
    assert_eq!(looks().len(), want.len());
    let dirty = from_json(
        r##"{"bright":"40","charset":"hex","mode":"ascii"}"##,
        &Config::default(),
    )
    .unwrap();
    for l in looks() {
        assert_eq!(apply_look(l, &dirty), config(&want[l.key]), "{}", l.key);
    }
}

#[test]
fn json_matches_html_defaults_and_round_trips() {
    let g = goldens();
    let mine: Value = serde_json::from_str(&to_json(&Config::default())).unwrap();
    let theirs = g["defaults"].as_object().unwrap();
    let mine = mine.as_object().unwrap();
    assert_eq!(
        mine.keys().collect::<std::collections::BTreeSet<_>>(),
        theirs.keys().collect()
    );
    for (k, v) in theirs {
        assert_eq!(&mine[k], v, "{k}");
    }
    let mut start = Config::default();
    start.settings.extracted = Some(vec![[1, 2, 3], [4, 5, 6]]);
    for l in looks() {
        let c = apply_look(l, &start);
        let back = from_json(&to_json(&c), &Config::default()).unwrap();
        // fxorder is written out in full
        assert_eq!(to_json(&back), to_json(&c), "{}", l.key);
        assert_eq!(back.ascii, c.ascii);
        assert_eq!(back.mode, c.mode);
    }
    assert!(from_json("nope", &start).is_err());
    assert!(from_json("[1]", &start).is_err());
    let c = from_json(r#"{"cols":200,"zzz":"1","gamma":"x"}"#, &start).unwrap();
    assert_eq!((c.settings.cols, c.settings.gamma), (200.0, 1.0));
}
