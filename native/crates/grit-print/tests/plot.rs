use grit_print::*;

const STYLES: [PlotStyle; 4] =
    [PlotStyle::Hatch, PlotStyle::CrossHatch, PlotStyle::Stipple, PlotStyle::Contour];

/// Black disc with a soft edge on white.
fn disc() -> Image {
    let mut img = Image::new(64, 48);
    for y in 0..48 {
        for x in 0..64 {
            let d = ((x as f32 - 32.0).powi(2) + (y as f32 - 24.0).powi(2)).sqrt();
            let v = ((d - 10.0) * 25.0).clamp(0.0, 255.0) as u8;
            img.put(x, y, [v, v, v, 255]);
        }
    }
    img
}

fn length(d: &Drawing) -> f32 {
    d.layers
        .iter()
        .flat_map(|l| &l.paths)
        .flat_map(|p| p.windows(2))
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

#[test]
fn all_styles_stay_on_the_page_and_are_deterministic() {
    for style in STYLES {
        let s = PlotSettings { style, width_mm: 100.0, margin_mm: 5.0, ..Default::default() };
        let d = plot(&disc(), &s).unwrap();
        assert_eq!(d, plot(&disc(), &s).unwrap());
        assert!(!d.layers[0].paths.is_empty(), "{style:?}");
        for p in d.layers[0].paths.iter().flatten() {
            assert!(p[0] >= 4.0 && p[0] <= 96.0, "{style:?} {p:?}");
            assert!(p[1] >= 4.0 && p[1] <= d.height_mm - 4.0, "{style:?} {p:?}");
        }
    }
}

#[test]
fn white_draws_nothing_and_darker_draws_more() {
    for style in STYLES {
        let s = PlotSettings { style, ..Default::default() };
        let white = plot(&Image::filled(8, 8, [255; 4]), &s).unwrap();
        assert!(white.layers[0].paths.is_empty(), "{style:?}");
    }
    for style in &STYLES[..3] {
        let s = PlotSettings { style: *style, ..Default::default() };
        let l = |v| length(&plot(&Image::filled(8, 8, [v, v, v, 255]), &s).unwrap());
        assert!(l(40) > l(140) && l(140) > l(220), "{style:?}");
    }
}

#[test]
fn contours_are_closed() {
    let s = PlotSettings { style: PlotStyle::Contour, contour_levels: 3, ..Default::default() };
    let d = plot(&disc(), &s).unwrap();
    assert_eq!(d.layers[0].paths.len(), 3);
    for p in &d.layers[0].paths {
        assert!(p.len() > 20);
        assert_eq!(p.first(), p.last());
    }
}

#[test]
fn ordering_shortens_travel_and_keeps_every_path() {
    let paths: Vec<Polyline> = (0..2000u32)
        .map(|i| {
            let k = i.wrapping_mul(2_654_435_761);
            let (x, y) = ((k % 997) as f32, (k / 997 % 991) as f32);
            vec![[x, y], [x + 1.0, y]]
        })
        .collect();
    let out = order_paths(paths.clone());
    assert_eq!(out.len(), paths.len());
    assert!(pen_travel(&out) < pen_travel(&paths) / 5.0);
    let key = |v: &[Polyline]| {
        let mut k: Vec<String> = v
            .iter()
            .map(|p| {
                let mut p = p.clone();
                p.sort_by(|a, b| a[0].total_cmp(&b[0]));
                format!("{p:?}")
            })
            .collect();
        k.sort();
        k
    };
    assert_eq!(key(&out), key(&paths));
    assert!(order_paths(vec![vec![], vec![]]).is_empty());
    assert_eq!(order_paths(vec![vec![[1.0, 1.0]; 2]; 3]).len(), 3);
}

#[test]
fn svg_is_in_millimetres_with_a_layer_per_ink() {
    let s = PlotSettings {
        inks: vec![Ink::new("A<\"&\u{1}", [255, 0, 0]), Ink::new("Black", [0; 3])],
        ..Default::default()
    };
    let d = plot(&disc(), &s).unwrap();
    let svg = d.to_svg();
    assert!(svg.contains("width=\"200.000mm\""));
    assert_eq!(svg.matches("inkscape:groupmode=\"layer\"").count(), 2);
    assert!(svg.contains("inkscape:label=\"1 A&lt;&quot;&amp;\""));
    assert!(svg.contains("inkscape:label=\"2 Black\""));
    assert!(!svg.contains("NaN"));
    let img = d.preview(100);
    assert_eq!(img.width, 100);
    assert!(img.data.chunks(4).any(|p| p[..3] != [255; 3]));
}

#[test]
fn hostile_settings_do_not_panic() {
    for style in STYLES {
        let s = PlotSettings {
            style,
            width_mm: f32::NAN,
            margin_mm: 1e9,
            pen_mm: -1.0,
            spacing_mm: 0.0,
            angle_deg: f32::INFINITY,
            contour_levels: u32::MAX,
            ink_economy: f32::NAN,
            ..Default::default()
        };
        plot(&disc(), &s).unwrap();
        plot(&Image::new(3000, 1), &s).unwrap();
        plot(&Image::new(1, 1), &s).unwrap();
    }
    let s = PlotSettings { inks: vec![], ..Default::default() };
    assert!(plot(&disc(), &s).is_err());
}
