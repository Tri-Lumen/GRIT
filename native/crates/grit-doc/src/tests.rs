use super::*;

fn source() -> Image {
    let mut img = Image::new(320, 240);
    for y in 0..240 {
        for x in 0..320 {
            img.put(x, y, [(x * 255 / 319) as u8, (y * 255 / 239) as u8, 90, 255]);
        }
    }
    img
}

fn cpu() -> Renderer {
    Renderer { use_gpu: false, ..Renderer::default() }
}

fn render(doc: &Document) -> Image {
    cpu().render(&source(), 1, doc, Frame::default(), None).image
}

fn mask(combine: Combine, shape: Shape) -> Mask {
    Mask { parts: vec![Part { combine, shape }], invert: false }
}

fn at(m: &Mask, x: usize, y: usize) -> f32 {
    m.rasterize(&source(), None, None)[y * 320 + x]
}

#[test]
fn every_shape_selects_the_expected_side() {
    let linear = mask(Combine::Add, Shape::Linear { from: [0.0, 0.5], to: [1.0, 0.5] });
    assert!(at(&linear, 1, 100) > 0.99 && at(&linear, 318, 100) < 0.01);
    let radial = mask(Combine::Add, Shape::Radial { center: [0.5, 0.5], radius: 0.2, feather: 0.5 });
    assert_eq!((at(&radial, 160, 120), at(&radial, 5, 5)), (1.0, 0.0));
    let luma = mask(Combine::Add, Shape::Luma { low: 0.5, high: 1.0, softness: 0.05 });
    assert!(at(&luma, 310, 230) > 0.99 && at(&luma, 5, 5) < 0.01);
    let colour = mask(Combine::Add, Shape::Colour { rgb: [0, 0, 90], tolerance: 0.1, softness: 0.05 });
    assert!(at(&colour, 1, 1) > 0.99 && at(&colour, 318, 238) < 0.01);
    let dab = Stroke { points: vec![[0.25, 0.5], [0.75, 0.5]], radius: 0.05, hardness: 0.8, erase: false };
    let mut rub = dab.clone();
    rub.points = vec![[0.5, 0.5]];
    rub.erase = true;
    let brush = mask(Combine::Add, Shape::Brush { strokes: vec![dab, rub] });
    assert_eq!((at(&brush, 100, 120), at(&brush, 160, 120), at(&brush, 100, 40)), (1.0, 0.0, 0.0));
}

#[test]
fn parts_combine_and_invert() {
    let left = Shape::Luma { low: 0.0, high: 0.4, softness: 0.0 };
    let all = Shape::Luma { low: 0.0, high: 1.0, softness: 0.0 };
    let dot = Shape::Radial { center: [0.5, 0.5], radius: 0.2, feather: 0.0 };
    let mut m = Mask { parts: vec![Part { combine: Combine::Add, shape: all }, Part { combine: Combine::Subtract, shape: dot.clone() }], invert: false };
    assert_eq!((at(&m, 160, 120), at(&m, 5, 5)), (0.0, 1.0));
    m.invert = true;
    assert_eq!((at(&m, 160, 120), at(&m, 5, 5)), (1.0, 0.0));
    let both = Mask { parts: vec![Part { combine: Combine::Add, shape: left }, Part { combine: Combine::Intersect, shape: dot }], invert: false };
    assert_eq!(at(&both, 5, 5), 0.0);
    // starting with Subtract means "everything except"
    let but = mask(Combine::Subtract, Shape::Radial { center: [0.5, 0.5], radius: 0.2, feather: 0.0 });
    assert_eq!((at(&but, 160, 120), at(&but, 5, 5)), (0.0, 1.0));
    assert!(Mask::default().is_everywhere());
}

#[test]
fn default_document_matches_the_plain_dither_pipeline() {
    let s = Settings::default();
    let want = grit_core::upscale_nearest(&grit_core::process(&source(), &s), s.cell as u32);
    assert!(render(&Document::default()) == want);
}

#[test]
fn hidden_and_transparent_layers_change_nothing() {
    let mut doc = Document { layers: vec![] };
    assert!(render(&doc) == source());
    let mut tone = Tone::default();
    tone.levels.black = 100.0;
    doc.layers.push(Layer::new(Kind::Adjust(tone)));
    assert!(render(&doc) != source());
    doc.layers[0].visible = false;
    assert!(render(&doc) == source());
    doc.layers[0].visible = true;
    doc.layers[0].opacity = 0.0;
    assert!(render(&doc) == source());
}

#[test]
fn a_mask_limits_a_layer() {
    let mut tone = Tone::default();
    tone.levels.out_white = 0.0;
    let mut layer = Layer::new(Kind::Adjust(tone));
    layer.mask = mask(Combine::Add, Shape::Radial { center: [0.5, 0.5], radius: 0.2, feather: 0.0 });
    let doc = Document { layers: vec![layer] };
    let out = cpu().render(&source(), 1, &doc, Frame::default(), Some(0));
    assert_eq!(out.image.get(160, 120), [0, 0, 0, 255]);
    assert_eq!(out.image.get(3, 3), source().get(3, 3));
    assert_eq!(out.mask.unwrap()[120 * 320 + 160], 1.0);
}

#[test]
fn layers_above_the_first_dither_keep_its_canvas() {
    let coarse = Settings { cols: 40.0, cell: 7.0, ..Settings::default() };
    let fine = Settings { cols: 500.0, cell: 3.0, ..Settings::default() };
    let mut doc = Document { layers: vec![Layer::new(Kind::Dither(coarse))] };
    let base = render(&doc);
    assert_eq!(base.width, 280);
    for kind in Kind::all() {
        doc.layers.push(Layer::new(kind));
    }
    doc.layers[2] = Layer::new(Kind::Dither(fine));
    let out = render(&doc);
    assert_eq!((out.width, out.height), (base.width, base.height));
}

#[test]
fn geometry_has_vector_output_only_when_present() {
    let mut r = cpu();
    assert!(r.svg(&source(), &Document::default(), 0.0).is_none());
    let doc = Document { layers: vec![Layer::new(Kind::Geometry(GeomSettings::default()))] };
    assert!(r.svg(&source(), &doc, 0.0).unwrap().contains("<svg"));
    assert!(render(&doc) != source());
}

#[test]
fn subject_masks_run_the_bundled_model() {
    let mut layer = Layer::new(Kind::Adjust(Tone::default()));
    layer.mask = mask(Combine::Add, Shape::Subject);
    let doc = Document { layers: vec![layer] };
    let mut r = cpu();
    let out = r.render(&source(), 1, &doc, Frame::default(), Some(0));
    assert_eq!(r.warning, None);
    assert_eq!(out.mask.map(|m| m.len()), Some(320 * 240));
}

#[test]
fn documents_round_trip() {
    let mut doc = Document { layers: Kind::all().into_iter().map(Layer::new).collect() };
    let mut tone = Tone::default();
    tone.master.insert(0.25, 0.6);
    doc.layers[0].kind = Kind::Adjust(tone);
    doc.layers[1].mask = Mask { parts: Shape::all().into_iter().map(|shape| Part { combine: Combine::Intersect, shape }).collect(), invert: true };
    doc.layers[1].blend = BlendMode::Screen;
    doc.layers[3].opacity = 0.25;
    doc.layers[4].visible = false;
    assert_eq!(from_json(&to_json(&doc)).unwrap(), doc);
}

#[test]
fn old_partial_and_hostile_documents() {
    let partial = r#"{"grit":1,"layers":[{"kind":{"Dither":{"cols":64}}},{"kind":{"Ascii":[{},{"cols":1e12}]}},
        {"kind":{"Adjust":{"master":[]}},"opacity":9}]}"#;
    let doc = from_json(partial).unwrap();
    let Kind::Dither(s) = &doc.layers[0].kind else { panic!() };
    assert_eq!((s.cols, s.cell), (64.0, Settings::default().cell));
    let Kind::Ascii(_, a) = &doc.layers[1].kind else { panic!() };
    assert_eq!(a.cols, 800.0);
    assert_eq!(doc.layers[2].opacity, 1.0);
    let Kind::Adjust(t) = &doc.layers[2].kind else { panic!() };
    assert!(t.is_identity());
    for bad in ["", "[]", "{}", r#"{"grit":9,"layers":[]}"#, r#"{"grit":1,"layers":[{}]}"#, r#"{"grit":1,"layers":[{"kind":{"Nope":{}}}]}"#] {
        assert!(from_json(bad).is_err(), "{bad}");
    }
}

#[test]
fn detection_layers_run_and_draw_nothing_on_an_empty_picture() {
    let blank = Image::filled(320, 240, [90, 90, 90, 255]);
    let all = DetectSettings { mesh: true, skeleton: true, objects: true, ..DetectSettings::default() };
    let doc = Document { layers: vec![Layer::new(Kind::Detect(all))] };
    let mut r = cpu();
    let out = r.render(&blank, 1, &doc, Frame::default(), None);
    assert_eq!(r.warning, None);
    assert_eq!(out.image, blank);
    assert!(r.svg(&blank, &doc, 0.0).is_none_or(|s| !s.contains("<path")));
}

#[test]
fn print_layers_render_at_canvas_size() {
    for kind in [Kind::Separation(Default::default()), Kind::Plot(Default::default())] {
        let doc = Document { layers: vec![Layer::new(kind)] };
        let mut r = cpu();
        let out = r.render(&source(), 1, &doc, Frame::default(), None).image;
        assert_eq!(r.warning, None);
        assert_eq!((out.width, out.height), (320, 240));
        assert_ne!(out, source());
        assert_eq!(r.below(&source(), &doc, 0, Frame::default()), source());
    }
}

#[test]
fn depth_masks_run_the_bundled_model() {
    let mut layer = Layer::new(Kind::Adjust(Tone::default()));
    layer.mask = mask(Combine::Add, Shape::Depth { low: 0.5, high: 1.0, softness: 0.1 });
    let doc = Document { layers: vec![layer] };
    let mut r = cpu();
    let out = r.render(&source(), 1, &doc, Frame::default(), Some(0));
    assert_eq!(r.warning, None);
    let weights = out.mask.unwrap();
    assert!(weights.iter().any(|&v| v > 0.9) && weights.iter().any(|&v| v < 0.1));
}
