use grit_geom::*;
use grit_types::{BlendMode, Image, Layer, Primitive};

/// Dark field with a bright disc, a grey rectangle and a gradient strip.
fn scene(w: u32, h: u32) -> Image {
    let mut img = Image::filled(w, h, [20, 24, 32, 255]);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            if (fx - 0.35).hypot((fy - 0.45) * h as f32 / w as f32) < 0.18 {
                img.put(x, y, [230, 200, 120, 255]);
            } else if (0.55..0.85).contains(&fx) && (0.25..0.7).contains(&fy) {
                img.put(x, y, [90, 140, 160, 255]);
            } else if fy > 0.82 {
                let v = (fx * 255.0) as u8;
                img.put(x, y, [v, v, v, 255]);
            }
        }
    }
    img
}

fn everything() -> GeomSettings {
    let mut s = GeomSettings::default();
    s.anchors.style.enabled = true;
    s.chain.style.enabled = true;
    s.labels.style.enabled = true;
    s.grid.style.enabled = true;
    s.studio.style.enabled = true;
    s
}

fn coords(p: &Primitive) -> Vec<[f32; 2]> {
    match p {
        Primitive::Line { a, b, .. } => vec![*a, *b],
        Primitive::Polyline { points, .. } | Primitive::Polygon { points, .. } => points.clone(),
        Primitive::Circle { center, .. } => vec![*center],
        Primitive::Text { pos, .. } => vec![*pos],
    }
}

fn build(img: &Image, s: &GeomSettings, t: f32, audio: AudioLevels) -> Vec<Layer> {
    layers(&analyze(img, s), s, t, audio)
}

fn named<'a>(l: &'a [Layer], name: &str) -> &'a Layer {
    l.iter().find(|l| l.name == name).unwrap()
}

const QUIET: AudioLevels = AudioLevels {
    bass: 0.0,
    mid: 0.0,
    high: 0.0,
    beat: 0.0,
};

#[test]
fn deterministic_and_seeded() {
    let img = scene(400, 300);
    let mut s = everything();
    s.motion.mode = MotionMode::GlitchSlice;
    assert_eq!(analyze(&img, &s), analyze(&img, &s));
    let a = build(&img, &s, 1.7, QUIET);
    assert_eq!(a, build(&img, &s, 1.7, QUIET));
    s.seed = 2;
    assert_ne!(a, build(&img, &s, 1.7, QUIET));
}

#[test]
fn points_respect_bounds_spacing_and_density() {
    let img = scene(400, 300);
    let s = GeomSettings::default();
    let a = analyze(&img, &s);
    assert!(a.points.len() > 30, "{}", a.points.len());
    let spacing = s.analysis.min_spacing * 0.4;
    for (i, p) in a.points.iter().enumerate() {
        assert!((0.0..=400.0).contains(&p.pos[0]) && (0.0..=300.0).contains(&p.pos[1]));
        assert!((0.0..=1.0).contains(&p.strength));
        assert!(a.points[i + 1..]
            .iter()
            .all(|q| (p.pos[0] - q.pos[0]).hypot(p.pos[1] - q.pos[1]) >= spacing - 1e-3));
    }
    let mut sparse = s.clone();
    sparse.analysis.node_density = 0.01;
    assert!(analyze(&img, &sparse).points.len() <= 30);
}

#[test]
fn every_layer_and_variant_emits_finite_geometry() {
    let img = scene(400, 300);
    let check = |s: &GeomSettings, what: &str| {
        let out = build(&img, s, 0.3, QUIET);
        for l in &out {
            assert!(!l.primitives.is_empty(), "{} empty ({what})", l.name);
            for q in l.primitives.iter().flat_map(coords) {
                assert!(q[0].is_finite() && q[1].is_finite());
                assert!(
                    (-400.0..800.0).contains(&q[0]) && (-400.0..700.0).contains(&q[1]),
                    "{q:?}"
                );
            }
        }
        out.len()
    };
    assert_eq!(check(&everything(), "default"), 7);
    for shape in [
        NodeShape::Circle,
        NodeShape::Square,
        NodeShape::Diamond,
        NodeShape::Cross,
        NodeShape::Bracket,
        NodeShape::Mixed,
    ] {
        let mut s = everything();
        s.nodes.shape = shape;
        check(&s, "shape");
    }
    for mode in [
        LinkMode::Proximity,
        LinkMode::Delaunay,
        LinkMode::EdgeChain,
        LinkMode::Radial,
        LinkMode::Orthogonal,
        LinkMode::Hybrid,
    ] {
        let mut s = everything();
        s.links.mode = mode;
        check(&s, &format!("{mode:?}"));
    }
    for kind in [
        GridKind::Measure,
        GridKind::Editorial,
        GridKind::Fragment,
        GridKind::Data,
    ] {
        let mut s = everything();
        s.grid.kind = kind;
        s.studio.mode = StudioMode::Engraving;
        check(&s, &format!("{kind:?}"));
    }
}

#[test]
fn disabled_layers_are_absent_and_counts_are_clamped() {
    let img = scene(400, 300);
    let mut s = GeomSettings::default();
    s.nodes.style.enabled = false;
    let names: Vec<_> = build(&img, &s, 0.0, QUIET).iter().map(|l| l.name).collect();
    assert_eq!(names, ["links"]);
    s.chain.style.enabled = true;
    s.chain.intersections = false;
    for (asked, got) in [(1, 3), (99, 15)] {
        s.chain.count = asked;
        assert_eq!(
            named(&build(&img, &s, 0.0, QUIET), "chain")
                .primitives
                .len(),
            got
        );
    }
    s.chain.intersections = true;
    assert!(
        named(&build(&img, &s, 0.0, QUIET), "chain")
            .primitives
            .len()
            > 15
    );
}

#[test]
fn every_motion_mode_moves_and_off_is_still() {
    let img = scene(400, 300);
    let mut s = everything();
    assert_eq!(build(&img, &s, 0.0, QUIET), build(&img, &s, 9.0, QUIET));
    use MotionMode::*;
    for mode in [
        ContourFlow,
        Pulse,
        ScanSweep,
        Parallax,
        Assemble,
        Orbit,
        EdgeWave,
        GlitchSlice,
    ] {
        s.motion.mode = mode;
        assert_ne!(
            build(&img, &s, 0.4, QUIET),
            build(&img, &s, 1.9, QUIET),
            "{mode:?}"
        );
    }
}

#[test]
fn audio_grows_nodes_and_links() {
    let img = scene(400, 300);
    let s = everything();
    let loud = AudioLevels {
        bass: 1.0,
        mid: 1.0,
        high: 1.0,
        beat: 1.0,
    };
    let (q, l) = (build(&img, &s, 0.0, QUIET), build(&img, &s, 0.0, loud));
    let biggest = |v: &[Layer]| {
        named(v, "nodes")
            .primitives
            .iter()
            .fold(0.0f32, |m, p| match p {
                Primitive::Circle { radius, .. } => m.max(*radius),
                _ => m,
            })
    };
    assert!(biggest(&l) > biggest(&q) * 1.5);
    assert!(named(&l, "links").primitives.len() > named(&q, "links").primitives.len());
    assert!(named(&l, "studio").primitives.len() != named(&q, "studio").primitives.len());
}

#[test]
fn composite_changes_pixels_in_every_blend_mode() {
    let img = scene(200, 150);
    let line = Primitive::Line {
        a: [0.0, 75.0],
        b: [200.0, 75.0],
        width: 4.0,
        color: [200, 40, 90, 255],
    };
    for blend in BlendMode::ALL {
        let layer = Layer {
            name: "t",
            blend,
            opacity: 1.0,
            primitives: vec![line.clone()],
        };
        let out = composite(&img, &[layer], 1.0);
        assert_ne!(out, img, "{blend:?}");
        // Pixels away from the stroke are untouched.
        assert_eq!(out.data[..200 * 4 * 60], img.data[..200 * 4 * 60]);
    }
    let layer = |blend, opacity| Layer {
        name: "t",
        blend,
        opacity,
        primitives: vec![line.clone()],
    };
    assert_eq!(composite(&img, &[layer(BlendMode::Normal, 0.0)], 1.0), img);
    let normal = composite(&img, &[layer(BlendMode::Normal, 1.0)], 1.0);
    assert_eq!(normal.get(100, 75), [200, 40, 90, 255]);
    let multiply = composite(&img, &[layer(BlendMode::Multiply, 1.0)], 1.0);
    let under = img.get(100, 75);
    assert_eq!(
        multiply.get(100, 75)[0],
        ((under[0] as u32 * 200 + 127) / 255) as u8
    );
}

#[test]
fn composite_scales_and_handles_degenerate_images() {
    let img = scene(200, 150);
    let l = build(&img, &everything(), 0.0, QUIET);
    let out = composite(&img, &l, 2.0);
    assert_eq!(
        (out.width, out.height, out.data.len()),
        (400, 300, 400 * 300 * 4)
    );
    for (w, h) in [(0, 0), (1, 1), (3, 500)] {
        let tiny = Image::filled(w, h, [0, 0, 0, 255]);
        let l = build(&tiny, &everything(), 1.0, QUIET);
        assert_eq!(composite(&tiny, &l, 1.0).data.len(), tiny.data.len());
    }
}

#[test]
fn svg_contains_each_layer_and_no_nan() {
    let img = scene(400, 300);
    let mut s = everything();
    s.links.style.blend = BlendMode::SoftLight;
    let svg = to_svg(&build(&img, &s, 0.0, QUIET), 400, 300);
    for name in [
        "grid", "studio", "links", "nodes", "anchors", "chain", "labels",
    ] {
        assert!(svg.contains(&format!("<g id=\"{name}\"")));
    }
    assert!(svg.contains("mix-blend-mode:soft-light"));
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
    assert!(svg.trim_end().ends_with("</svg>"));
}

#[test]
fn label_font_covers_digits() {
    for c in "0123456789.,:-+/()%#XY".chars() {
        let strokes = text_strokes([0.0, 10.0], 10.0, &c.to_string());
        assert!(!strokes.is_empty(), "{c}");
        assert!(
            strokes
                .iter()
                .flatten()
                .all(|p| (0.0..=6.0).contains(&p[0]) && (3.0..=10.0).contains(&p[1])),
            "{c}"
        );
    }
}
