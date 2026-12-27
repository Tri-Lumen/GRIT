use grit_fx::*;
use grit_types::{BlendMode, Image};

/// Gradient background with a saturated square, so there are tones and contours.
fn card(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / w.max(2).saturating_sub(1).max(1)).min(255) as u8;
            let square = x > w / 3 && x < 2 * w / 3 && y > h / 3 && y < 2 * h / 3;
            img.put(x, y, if square { [200, 40, 90, 255] } else { [v, v, (y % 256) as u8, 255] });
        }
    }
    img
}

fn memory(program: MemoryProgram) -> FxSettings {
    FxSettings {
        memory: MemorySettings { enabled: true, program, ..Default::default() },
        ..Default::default()
    }
}

fn portrait(treatment: PortraitTreatment) -> FxSettings {
    FxSettings {
        portrait: PortraitSettings { enabled: true, treatment, ..Default::default() },
        ..Default::default()
    }
}

fn cases() -> Vec<(&'static str, FxSettings)> {
    let curtain = |direction| FxSettings {
        curtain: CurtainSettings { enabled: true, direction, ..Default::default() },
        ..Default::default()
    };
    let source = |source| FxSettings { source, ..Default::default() };
    vec![
        ("archive", memory(MemoryProgram::Archive)),
        ("echo", memory(MemoryProgram::Echo)),
        ("glyphs", memory(MemoryProgram::GlyphCloud)),
        ("curtain-down", curtain(CurtainDirection::Down)),
        ("curtain-up", curtain(CurtainDirection::Up)),
        ("curtain-both", curtain(CurtainDirection::Both)),
        ("halftone", portrait(PortraitTreatment::Halftone)),
        ("engrave", portrait(PortraitTreatment::Engrave)),
        ("portrait-source", portrait(PortraitTreatment::Source)),
        ("hybrid", source(SourceSettings { treatment: SourceTreatment::Hybrid, ..Default::default() })),
        ("duotone", source(SourceSettings { treatment: SourceTreatment::Duotone, ..Default::default() })),
        ("faded", source(SourceSettings { opacity: 0.5, ..Default::default() })),
        (
            "scanlines",
            FxSettings { scanlines: ScanlineSettings { strength: 0.5, ..Default::default() }, ..Default::default() },
        ),
        ("grain", FxSettings { grain: GrainSettings { amount: 0.3 }, ..Default::default() }),
    ]
}

#[test]
fn default_is_identity() {
    let mut img = card(97, 61);
    img.data[3] = 17; // alpha is preserved too
    assert_eq!(apply(&img, &FxSettings::default(), 0.0), img);
    assert_eq!(apply(&img, &FxSettings { seed: 9, ..Default::default() }, 12.5), img);
}

#[test]
fn every_effect_changes_pixels_and_is_deterministic() {
    let img = card(160, 120);
    let all = cases();
    let outputs: Vec<Image> = all
        .iter()
        .map(|(name, s)| {
            let a = apply(&img, s, 0.75);
            assert_eq!((a.width, a.height, a.data.len()), (160, 120, img.data.len()), "{name}");
            assert_ne!(a, img, "{name} did nothing");
            assert_eq!(a, apply(&img, s, 0.75), "{name} is not deterministic");
            a
        })
        .collect();
    for i in 0..outputs.len() {
        for j in i + 1..outputs.len() {
            assert_ne!(outputs[i], outputs[j], "{} == {}", all[i].0, all[j].0);
        }
    }
}

#[test]
fn seed_and_time_drive_animation() {
    let img = card(200, 150);
    let mut animated = vec![
        memory(MemoryProgram::Archive),
        memory(MemoryProgram::Echo),
        memory(MemoryProgram::GlyphCloud),
        portrait(PortraitTreatment::Engrave),
    ];
    animated.extend(cases().into_iter().filter(|c| c.0.starts_with("curtain") || c.0 == "grain").map(|c| c.1));
    for s in animated {
        assert_ne!(apply(&img, &s, 0.0), apply(&img, &s, 2.3), "{s:?} ignores time");
    }
    for s in [memory(MemoryProgram::Archive), cases()[3].1.clone(), cases()[13].1.clone()] {
        let other = FxSettings { seed: 1234, ..s.clone() };
        assert_ne!(apply(&img, &s, 1.0), apply(&img, &other, 1.0), "{s:?} ignores seed");
    }
}

#[test]
fn entropy_zero_is_still() {
    let img = card(120, 90);
    let mut s = memory(MemoryProgram::Echo);
    s.memory.entropy = 0.0;
    assert_eq!(apply(&img, &s, 0.0), apply(&img, &s, 5.0));
}

#[test]
fn memory_parameters_matter() {
    let img = card(160, 120);
    let base = memory(MemoryProgram::Archive);
    let out = apply(&img, &base, 0.0);
    let changed = |f: fn(&mut MemorySettings)| {
        let mut s = base.clone();
        f(&mut s.memory);
        apply(&img, &s, 0.0)
    };
    assert_ne!(changed(|m| m.pitch = 24), out);
    assert_ne!(changed(|m| m.cut = 0.8), out);
    assert_ne!(changed(|m| m.feedback = 0.95), out);
    assert_ne!(changed(|m| m.windows = 0), out);
    assert_ne!(changed(|m| m.windows = 10), out);
    assert_ne!(changed(|m| m.palette = PALETTES[2].1), out);
    assert_eq!(changed(|m| m.opacity = 0.0), img);
}

#[test]
fn hostile_inputs_do_not_panic() {
    let sizes = [(0, 0), (0, 5), (1, 1), (1, 40), (40, 1), (2, 2), (7, 3)];
    for (w, h) in sizes {
        let img = card(w, h);
        for (_, mut s) in cases() {
            s.memory.pitch = u32::MAX;
            s.memory.windows = u32::MAX;
            apply(&img, &s, f32::NAN);
            s.memory.pitch = 0;
            s.memory.cut = f32::NAN;
            s.portrait.width = f32::INFINITY;
            s.portrait.backdrop_blur = 1.0;
            s.scanlines.spacing = 0;
            s.scanlines.speed = f32::INFINITY;
            apply(&img, &s, -1e30);
            apply(&img, &s, f32::MAX);
        }
    }
    let bad = Image { width: 4, height: 4, data: vec![0; 3] };
    assert_eq!(apply(&bad, &cases()[0].1, 0.0), bad);
}

fn one(px: [u8; 4]) -> Image {
    Image::filled(1, 1, px)
}

fn blended(b: [u8; 4], s: [u8; 4], mode: BlendMode, o: f32) -> [u8; 4] {
    let mut d = one(b);
    blend(&mut d, &one(s), mode, o);
    d.get(0, 0)
}

#[test]
fn blend_modes_match_hand_computed_values() {
    use BlendMode::*;
    // Backdrop (51, 102, 204) = (0.2, 0.4, 0.8); source (153, 51, 102) = (0.6, 0.2, 0.4).
    let cb = [51, 102, 204, 255];
    let cs = [153, 51, 102, 255];
    let expected: [(BlendMode, [u8; 3]); 13] = [
        (Normal, [153, 51, 102]),
        // b + s - bs = .68, .52, .88
        (Screen, [173, 133, 224]),
        // bs = .12, .08, .32
        (Multiply, [31, 20, 82]),
        // HardLight(s, b): b<=.5 -> 2bs = .24, .16; b=.8 -> screen(.4,.6) = .76
        (Overlay, [61, 41, 194]),
        // s=.6: d(.2)=.448, .2+.2*.248=.2496; s=.2: .4-.6*.4*.6=.256; s=.4: .8-.2*.8*.2=.768
        (SoftLight, [64, 65, 196]),
        // s=.6 -> screen(.2,.2)=.36; 2bs=.16; 2bs=.64
        (HardLight, [92, 41, 163]),
        // b/(1-s) = .5, .5, 1 (clamped from 1.33)
        (ColorDodge, [128, 128, 255]),
        // 1 - min(1,(1-b)/s) = 0 (1.33), 0 (3), .5
        (ColorBurn, [0, 0, 128]),
        (Lighten, [153, 102, 204]),
        (Darken, [51, 51, 102]),
        // |b-s| = .4, .2, .4
        (Difference, [102, 51, 102]),
        // b+s-2bs = .56, .44, .56
        (Exclusion, [143, 112, 143]),
        // Lum(cs)=.342, Lum(cb)=.384, d=-.042 -> .158, .358, .758
        (Luminosity, [40, 91, 193]),
    ];
    assert_eq!(expected.map(|e| e.0), BlendMode::ALL);
    for (mode, rgb) in expected {
        assert_eq!(blended(cb, cs, mode, 1.0), [rgb[0], rgb[1], rgb[2], 255], "{mode:?}");
    }
}

#[test]
fn blend_edge_cases() {
    use BlendMode::*;
    let black = [0, 0, 0, 255];
    let white = [255, 255, 255, 255];
    assert_eq!(blended(black, white, ColorDodge, 1.0), black);
    assert_eq!(blended(white, black, ColorBurn, 1.0), white);
    assert_eq!(blended([100, 100, 100, 255], white, ColorDodge, 1.0), white);
    assert_eq!(blended([100, 100, 100, 255], black, ColorBurn, 1.0), black);
    // Luminosity clipping: red backdrop, white source -> white; black source -> black.
    assert_eq!(blended([255, 0, 0, 255], white, Luminosity, 1.0), white);
    assert_eq!(blended([255, 0, 0, 255], black, Luminosity, 1.0), black);
    // ClipColor high side: SetLum(red, .59): (1.29,.29,.29) -> (1, .414, .414)
    assert_eq!(blended([255, 0, 0, 255], [0, 255, 0, 255], Luminosity, 1.0), [255, 106, 106, 255]);
}

#[test]
fn blend_alpha_and_opacity() {
    use BlendMode::*;
    let cb = [200, 100, 0, 255];
    for mode in BlendMode::ALL {
        assert_eq!(blended(cb, [9, 9, 9, 0], mode, 1.0), cb);
        assert_eq!(blended(cb, [9, 9, 9, 255], mode, 0.0), cb);
        // Over a transparent backdrop every mode shows the source.
        assert_eq!(blended([0, 0, 0, 0], [10, 20, 30, 255], mode, 1.0), [10, 20, 30, 255], "{mode:?}");
    }
    assert_eq!(blended(cb, [0, 100, 200, 255], Normal, 0.5), [100, 100, 100, 255]);
    // as = .5, ab = .5: ao = .75; Cs' = .5*1 + .5*(1*0) = .5 (multiply, black backdrop)
    // Co = (.5*.5 + 0) / .75 = 1/3
    let half = 128u8;
    let got = blended([0, 0, 0, half], [255, 255, 255, half], Multiply, 1.0);
    assert!((84..=86).contains(&got[0]) && (191..=193).contains(&got[3]), "{got:?}");
}

#[test]
fn blend_mismatched_sizes_touch_only_overlap() {
    let mut d = Image::filled(3, 3, [0, 0, 0, 255]);
    blend(&mut d, &Image::filled(2, 4, [255, 255, 255, 255]), BlendMode::Normal, 1.0);
    assert_eq!(d.get(1, 2), [255; 4]);
    assert_eq!(d.get(2, 0), [0, 0, 0, 255]);
    blend(&mut d, &Image::new(0, 0), BlendMode::Normal, 1.0);
}
