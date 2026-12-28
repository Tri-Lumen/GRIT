use grit_core::Settings;
use grit_doc::{Combine, Document, Kind, Layer, Mask, Part, Shape as MaskShape};
use grit_types::Image;

use crate::*;

const BRIGHT: &str = "layers.0.kind.Dither.bright";

fn key(time: f32, v: f64, easing: Easing) -> Key {
    Key { time, value: Value::Number(v), easing }
}

fn dither(doc: &Document) -> &Settings {
    match &doc.layers[0].kind {
        Kind::Dither(s) => s,
        other => panic!("{other:?}"),
    }
}

fn line(looping: LoopMode, keys: &[Key]) -> Timeline {
    let mut t = Timeline { duration: 4.0, looping, ..Timeline::default() };
    for k in keys {
        assert!(t.set_key(BRIGHT, *k));
    }
    t
}

fn bright(t: &Timeline, time: f32) -> f64 {
    dither(&apply(&Document::default(), t, time, &Signals::default())).bright
}

fn full_document() -> Document {
    let mut doc = Document { layers: Kind::all().map(Layer::new).to_vec() };
    doc.layers.swap(0, 1);
    doc.layers[0].mask = Mask {
        parts: MaskShape::all().into_iter().map(|shape| Part { combine: Combine::Add, shape }).collect(),
        invert: false,
    };
    doc
}

#[test]
fn keys_interpolate_with_each_easing() {
    for (easing, at_quarter) in [
        (Easing::Hold, 0.0),
        (Easing::Linear, 20.0),
        (Easing::EaseIn, 80.0 / 64.0),
        (Easing::EaseOut, 80.0 * 37.0 / 64.0),
        (Easing::EaseInOut, 80.0 * 0.15625),
        (Easing::Smooth, 80.0 * 0.15625),
    ] {
        let t = line(LoopMode::Once, &[key(0.0, 0.0, easing), key(4.0, 80.0, easing)]);
        assert!((bright(&t, 1.0) - at_quarter).abs() < 1e-9, "{easing:?} {}", bright(&t, 1.0));
        assert_eq!(bright(&t, -1.0), 0.0);
        assert_eq!(bright(&t, 9.0), 80.0);
    }
}

#[test]
fn smooth_passes_through_keys_without_overshoot() {
    let s = Easing::Smooth;
    let t = line(LoopMode::Once, &[key(0.0, 0.0, s), key(1.0, 10.0, s), key(2.0, 90.0, s), key(3.0, 90.0, s)]);
    assert_eq!(bright(&t, 1.0), 10.0);
    for i in 0..=300 {
        let v = bright(&t, i as f32 / 100.0);
        assert!((0.0..=90.0).contains(&v), "{v}");
    }
}

#[test]
fn loop_modes() {
    let keys = [key(1.0, 10.0, Easing::Linear), key(3.0, 50.0, Easing::Linear)];
    let plain = line(LoopMode::Loop, &keys);
    assert_eq!(bright(&plain, 3.5), 50.0);
    assert_eq!(bright(&plain, 6.0), bright(&plain, 2.0));
    let seamless = line(LoopMode::Seamless, &keys);
    assert_eq!(bright(&seamless, 0.0), 30.0);
    assert_eq!(bright(&seamless, 3.5), 40.0);
    assert!((bright(&seamless, 3.999) - bright(&seamless, 0.0)).abs() < 0.1);
    assert_eq!(bright(&seamless, -1.0), bright(&seamless, 3.0));
}

#[test]
fn colours_bools_integers_and_masks() {
    let doc = full_document();
    let mut t = Timeline { duration: 2.0, looping: LoopMode::Once, ..Timeline::default() };
    let c = |time, value| Key { time, value, easing: Easing::Linear };
    for (path, a, b) in [
        ("layers.0.kind.Dither.c0", Value::Colour([0, 0, 0, 255]), Value::Colour([200, 100, 50, 255])),
        ("layers.2.kind.Ascii.1.afg", Value::Colour([0, 0, 0, 255]), Value::Colour([200, 100, 50, 255])),
        ("layers.0.visible", Value::Bool(true), Value::Bool(false)),
        ("layers.0.opacity", Value::Number(0.0), Value::Number(1.0)),
        ("layers.0.kind.Dither.imgres", Value::Number(100.0), Value::Number(201.0)),
        ("layers.0.mask.parts.1.shape.Radial.radius", Value::Number(0.2), Value::Number(0.4)),
        ("layers.0.mask.parts.0.shape.Linear.from.0", Value::Number(0.0), Value::Number(1.0)),
        ("layers.3.kind.Print.memory.pitch", Value::Number(4.0), Value::Number(1e30)),
    ] {
        t.set_key(path, c(0.0, a));
        t.set_key(path, c(2.0, b));
    }
    let out = apply(&doc, &t, 1.0, &Signals::default());
    assert_eq!(dither(&out).c0, [100, 50, 25]);
    assert_eq!(dither(&out).imgres, 151);
    assert_eq!(out.layers[0].opacity, 0.5);
    assert!(out.layers[0].visible);
    assert!(!apply(&doc, &t, 1.5, &Signals::default()).layers[0].visible);
    match &out.layers[2].kind {
        Kind::Ascii(_, a) => assert_eq!(a.afg, "#643219"),
        other => panic!("{other:?}"),
    }
    match &out.layers[0].mask.parts[1].shape {
        MaskShape::Radial { radius, .. } => assert!((radius - 0.3).abs() < 1e-6),
        other => panic!("{other:?}"),
    }
    match &out.layers[3].kind {
        Kind::Print(fx) => assert_eq!(fx.memory.pitch, 48),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_listed_parameter_can_be_animated() {
    let doc = full_document();
    let params = parameters(&doc);
    assert!(params.len() > 150, "{}", params.len());
    let mut paths: Vec<&str> = params.iter().map(|p| p.path.as_str()).collect();
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), params.len());
    for p in &params {
        assert!(p.min <= p.max && !p.label.is_empty(), "{p:?}");
        let target = match p.value {
            Value::Bool(b) => Value::Bool(!b),
            Value::Colour(c) => Value::Colour([!c[0], c[1], c[2], c[3]]),
            Value::Number(v) => {
                assert!((p.min..=p.max).contains(&v), "default outside range: {p:?}");
                // curve endpoints in x would merge with their neighbour
                Value::Number(if v == p.max { (p.min + p.max) / 2.0 } else { p.max })
            }
        };
        let mut t = Timeline::default();
        assert!(t.set_key(&p.path, Key { time: 0.0, value: target, easing: Easing::Hold }));
        let out = apply(&doc, &t, 0.0, &Signals::default());
        let curve_x = p.path.contains(".Adjust.") && p.label.ends_with("input");
        assert!(out != doc || curve_x, "no effect: {p:?}");
    }
    assert!(params.iter().any(|p| p.label == "1 Dither: Brightness"));
}

#[test]
fn print_layers_keep_signed_offsets_and_ink_colours() {
    let mut doc = Document { layers: Kind::all().map(Layer::new).to_vec() };
    let at = doc.layers.iter().position(|l| matches!(l.kind, Kind::Separation(_))).unwrap();
    if let Kind::Separation(s) = &mut doc.layers[at].kind {
        s.offsets = vec![[0, 0]];
    }
    let offset = format!("layers.{at}.kind.Separation.offsets.0.1");
    let ink = format!("layers.{at}.kind.Separation.inks.0.color");
    let params = parameters(&doc);
    assert!(params.iter().any(|p| p.path == offset && p.label.ends_with("Offset 1 y")));
    assert!(params.iter().any(|p| p.path == ink && p.label.ends_with("Inks / 1 / Colour")));
    let mut t = Timeline::default();
    t.set_key(&offset, key(0.0, -5.0, Easing::Hold));
    t.set_key(&ink, Key { time: 0.0, value: Value::Colour([9, 8, 7, 255]), easing: Easing::Hold });
    match &apply(&doc, &t, 0.0, &Signals::default()).layers[at].kind {
        Kind::Separation(s) => {
            assert_eq!(s.offsets, vec![[0, -5]]);
            assert_eq!(s.inks[0].color, [9, 8, 7]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn lfo_shapes_are_deterministic_and_loop() {
    for shape in Shape::ALL {
        let lfo = Lfo { shape, rate: 0.7, ..Lfo::default() };
        for i in 0..200 {
            let t = i as f32 * 0.0371;
            let v = lfo.value(t, 4.0);
            assert!((-1.0..=1.0).contains(&v));
            assert_eq!(v, lfo.value(t, 4.0));
            assert!((v - lfo.value(t + 4.0, 4.0)).abs() < 1e-3, "{shape:?} at {t}");
        }
    }
    let l = |shape| Lfo { shape, rate: 1.0, ..Lfo::default() };
    assert!((l(Shape::Sine).value(0.25, 4.0) - 1.0).abs() < 1e-6);
    assert!((l(Shape::Triangle).value(0.25, 4.0) - 1.0).abs() < 1e-6);
    assert_eq!(l(Shape::Saw).value(0.0, 4.0), 0.0);
    assert_eq!(l(Shape::Square).value(0.75, 4.0), -1.0);
}

#[test]
fn bindings_amount_offset_clamp_and_sources() {
    let mut signals = Signals::default();
    signals.audio.bass = 0.5;
    signals.controls.insert("cc1".into(), 1.0);
    let bind = |source, amount, offset| Binding { path: BRIGHT.into(), source, amount, offset, ..Binding::default() };
    let run = |bindings: Vec<Binding>| {
        let t = Timeline { bindings, ..Timeline::default() };
        dither(&apply(&Document::default(), &t, 0.0, &signals)).bright
    };
    assert_eq!(run(vec![bind(Source::Audio(Band::Bass), 40.0, 5.0)]), 25.0);
    assert_eq!(run(vec![bind(Source::Control("cc1".into()), 40.0, 0.0), bind(Source::Audio(Band::Bass), 10.0, 0.0)]), 45.0);
    assert_eq!(run(vec![bind(Source::Control("none".into()), 40.0, 0.0)]), 0.0);
    assert_eq!(run(vec![bind(Source::Control("cc1".into()), 1e9, 0.0)]), 100.0);
    let clamped = Binding { max: Some(7.0), min: Some(20.0), ..bind(Source::Control("cc1".into()), 40.0, 0.0) };
    assert_eq!(run(vec![clamped]), 7.0);
}

#[test]
fn animator_smooths_controls() {
    let t = Timeline {
        bindings: vec![Binding {
            path: BRIGHT.into(),
            source: Source::Control("k".into()),
            amount: 100.0,
            smoothing: 1.0,
            ..Binding::default()
        }],
        ..Timeline::default()
    };
    let doc = Document::default();
    let mut signals = Signals::default();
    let mut a = Animator::default();
    assert_eq!(dither(&a.apply(&doc, &t, 0.0, &signals)).bright, 0.0);
    signals.controls.insert("k".into(), 1.0);
    let v = dither(&a.apply(&doc, &t, 1.0, &signals)).bright;
    assert!((v - 63.2).abs() < 0.1, "{v}");
}

#[test]
fn hostile_input_is_bounded() {
    let many = format!(r#"{{"tracks":[{}]}}"#, vec![r#"{"path":"x"}"#; 1000].join(","));
    assert_eq!(Timeline::from_json(&many).unwrap().tracks.len(), MAX_TRACKS);
    assert!(Timeline::from_json("[").is_err());
    let t = Timeline::from_json(
        r#"{"duration":-5,"tracks":[{"path":"layers.99999999999999999999.opacity","keys":[{}]},
        {"path":"layers.0.kind.Dither.cols","keys":[{"time":1e39,"value":1e300},{"value":1e308}]},
        {"path":"layers.0.kind.Dither.c0","keys":[{"value":3}]},
        {"path":"layers.0.kind.Dither.nothing.at.all","keys":[{"value":3}]},
        {"path":"layers.0.mask.parts.7.shape.Radial.radius","keys":[{"value":3}]}],
        "bindings":[{"path":"layers.0.kind.Dither.cell","amount":1e38,"offset":1e38,"smoothing":1e38,"source":{"Lfo":{"rate":1e38,"phase":1e38}}}]}"#,
    )
    .unwrap();
    for time in [0.0, f32::NAN, f32::INFINITY, -1e30, 1e30] {
        let out = apply(&Document::default(), &t, time, &Signals { rms: f32::NAN, ..Signals::default() });
        assert!(dither(&out).cols <= 1200.0 && dither(&out).cell <= 16.0);
    }
}

#[test]
fn json_round_trip_and_remap() {
    let mut t = line(LoopMode::Seamless, &[key(0.0, 1.0, Easing::Smooth)]);
    t.set_key("layers.1.opacity", Key { time: 1.0, value: Value::Bool(true), easing: Easing::Hold });
    t.set_key("layers.1.kind.Dither.c0", Key { time: 1.0, value: Value::Colour([1, 2, 3, 4]), easing: Easing::Hold });
    t.bindings.push(Binding { path: BRIGHT.into(), source: Source::Audio(Band::Beat), ..Binding::default() });
    assert_eq!(Timeline::from_json(&t.to_json()).unwrap(), t);
    assert_eq!(Timeline::from_json("{}").unwrap(), Timeline::default());
    t.remap_layers(|i| (i == 1).then_some(0));
    assert_eq!(t.tracks.len(), 2);
    assert!(t.tracks.iter().all(|t| t.path.starts_with("layers.0.")));
    assert!(t.bindings.is_empty());
}

#[test]
fn an_animated_document_renders() {
    let doc = Document::default();
    let t = line(LoopMode::Loop, &[key(0.0, -50.0, Easing::Linear), key(2.0, 50.0, Easing::Linear)]);
    let mut source = Image::new(64, 64);
    source.data.fill(128);
    let mut renderer = grit_doc::Renderer::default();
    renderer.use_gpu = false;
    let mut at = |time| {
        let d = apply(&doc, &t, time, &Signals::default());
        renderer.render(&source, 1, &d, grit_doc::Frame::default(), None).image
    };
    assert_ne!(at(0.0).data, at(2.0).data);
}
