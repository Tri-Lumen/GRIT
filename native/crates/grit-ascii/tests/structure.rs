//! Edge glyphs and ANSI export, neither of which index.html has.

use grit_ascii::*;
use grit_core::{Image, Settings};

/// White where `lit(x, y)`, black elsewhere.
fn shape(lit: impl Fn(u32, u32) -> bool) -> Image {
    let mut img = Image::new(200, 200);
    for y in 0..200 {
        for x in 0..200 {
            let g = if lit(x, y) { 255 } else { 0 };
            img.put(x, y, [g, g, g, 255]);
        }
    }
    img
}

fn draw(src: &Image, a: &AsciiSettings) -> String {
    grid(src, &Settings::default(), a).txt()
}

fn edged() -> AsciiSettings {
    AsciiSettings {
        cols: 21.0,
        edges: true,
        ..AsciiSettings::default()
    }
}

#[test]
fn strokes_follow_the_edge() {
    type Lit = fn(u32, u32) -> bool;
    let cases: [(&str, Lit); 4] = [
        ("|", |x, _| x > 100),
        ("-_", |_, y| y > 100),
        ("/", |x, y| x + y > 200),
        ("\\", |x, y| x > y),
    ];
    for (want, lit) in cases {
        let out = draw(&shape(lit), &edged());
        let strokes: Vec<char> = out.chars().filter(|c| "|/-\\_".contains(*c)).collect();
        // the ramp has its own '-'; flat black and white never use it
        assert!(strokes.len() >= 8, "{want}: {out}");
        let hits = strokes.iter().filter(|c| want.contains(**c)).count();
        assert!(hits * 10 >= strokes.len() * 9, "{want}: {out}");
    }
}

#[test]
fn off_by_default_and_flat_areas_untouched() {
    assert!(!AsciiSettings::default().edges);
    let flat = shape(|_, _| true);
    let off = AsciiSettings {
        edges: false,
        ..edged()
    };
    assert_eq!(draw(&flat, &edged()), draw(&flat, &off));
    let split = shape(|x, _| x > 100);
    assert!(!draw(&split, &off).contains('|'));
    let braille = |edges| AsciiSettings {
        charset: "braille".into(),
        edges,
        ..edged()
    };
    assert_eq!(draw(&split, &braille(true)), draw(&split, &braille(false)));
}

#[test]
fn edge_settings_round_trip_and_old_documents_load() {
    let mut c = Config::default();
    assert!(!to_json(&c).contains("\"edge"));
    assert!(c.set("edges", "true") && c.set("edgeamt", "80"));
    let back = from_json(&to_json(&c), &Config::default()).unwrap();
    assert_eq!(back.ascii, c.ascii);

    let mut old = serde_json::to_value(AsciiSettings::default()).unwrap();
    old.as_object_mut().unwrap().remove("edges");
    old.as_object_mut().unwrap().remove("edgeamt");
    let old: AsciiSettings = serde_json::from_value(old).unwrap();
    assert_eq!(old, AsciiSettings::default());
}

#[test]
fn ansi_colours_and_resets() {
    let g = Grid {
        cols: 3,
        rows: 2,
        lines: vec!["ab\x1b".into(), "def".into()],
        colors: Some(vec![
            [255, 0, 0],
            [255, 0, 0],
            [0, 0, 255],
            [128, 128, 128],
            [0, 0, 0],
            [255, 255, 255],
        ]),
    };
    let clear = AsciiSettings {
        atrans: true,
        ..AsciiSettings::default()
    };
    assert_eq!(
        g.ansi(&clear, AnsiDepth::TrueColor),
        "\x1b[38;2;255;0;0mab\x1b[38;2;0;0;255m \x1b[0m\n\
         \x1b[38;2;128;128;128md\x1b[38;2;0;0;0me\x1b[38;2;255;255;255mf\x1b[0m"
    );
    assert_eq!(
        g.ansi(&clear, AnsiDepth::Indexed256),
        "\x1b[38;5;196mab\x1b[38;5;21m \x1b[0m\n\
         \x1b[38;5;244md\x1b[38;5;16me\x1b[38;5;231mf\x1b[0m"
    );
    let flat = Grid { colors: None, ..g };
    let a = AsciiSettings {
        afg: "#ffffff".into(),
        abg: "#000000".into(),
        ..AsciiSettings::default()
    };
    assert_eq!(
        flat.ansi(&a, AnsiDepth::Indexed256),
        "\x1b[48;5;16m\x1b[38;5;231mab \x1b[0m\n\x1b[48;5;16m\x1b[38;5;231mdef\x1b[0m"
    );
}
