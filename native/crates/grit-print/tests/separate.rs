use grit_print::*;

fn solid(w: u32, h: u32, c: [u8; 3]) -> Image {
    Image::filled(w, h, [c[0], c[1], c[2], 255])
}

fn ramp(w: u32, h: u32) -> Image {
    let mut img = Image::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let v = (x * 255 / (w - 1)) as u8;
            img.put(x, y, [v, (y * 255 / h) as u8, 255 - v, 255]);
        }
    }
    img
}

fn cmyk() -> Vec<Ink> {
    vec![
        Ink::new("Cyan", [0, 160, 230]),
        Ink::new("Magenta", [230, 0, 130]),
        Ink::new("Yellow", [255, 235, 0]),
        Ink::new("Black", [20, 20, 20]),
    ]
}

fn settings(screening: Screening) -> SepSettings {
    SepSettings { screening, ..SepSettings::default() }
}

fn mean(v: &[u8]) -> f64 {
    v.iter().map(|&c| f64::from(c)).sum::<f64>() / v.len() as f64 / 255.0
}

#[test]
fn paper_needs_no_ink() {
    for paper in [[255, 255, 255], [240, 230, 200]] {
        let s = SepSettings { inks: cmyk(), paper, ..Default::default() };
        let sep = separate(&solid(4, 4, paper), &s).unwrap();
        for p in &sep.plates {
            assert!(mean(&p.coverage) < 0.02, "{} {}", p.ink.name, mean(&p.coverage));
        }
    }
}

#[test]
fn solid_ink_colour_uses_that_plate() {
    let inks = cmyk();
    for (i, ink) in inks.iter().enumerate() {
        let s = SepSettings { inks: inks.clone(), ..Default::default() };
        let sep = separate(&solid(2, 2, ink.color), &s).unwrap();
        assert!(mean(&sep.plates[i].coverage) > 0.85, "{}", ink.name);
        let c = sep.composite().get(0, 0);
        for k in 0..3 {
            assert!((i32::from(c[k]) - i32::from(ink.color[k])).abs() < 16, "{} {c:?}", ink.name);
        }
    }
}

#[test]
fn reachable_overprints_are_reconstructed() {
    let s = SepSettings::default();
    let lin = |c: u8| (f64::from(c) / 255.0).powf(2.2);
    // half of each ink, mixed by the documented model (gamma 2.2 is close enough)
    let target: [u8; 3] = std::array::from_fn(|c| {
        let r: f64 = s.inks.iter().map(|i| 1.0 - 0.5 * (1.0 - lin(i.color[c]))).product();
        (r.powf(1.0 / 2.2) * 255.0).round() as u8
    });
    let got = render_print(&solid(2, 2, target), &s).unwrap().get(0, 0);
    for k in 0..3 {
        assert!((i32::from(got[k]) - i32::from(target[k])).abs() < 14, "{got:?} {target:?}");
    }
}

#[test]
fn economy_reduces_ink() {
    let total = |e| {
        let s = SepSettings { inks: cmyk(), ink_economy: e, ..Default::default() };
        let sep = separate(&solid(2, 2, [60, 60, 60]), &s).unwrap();
        sep.plates.iter().map(|p| mean(&p.coverage)).sum::<f64>()
    };
    assert!(total(1.0) < total(0.0));
}

#[test]
fn screens_preserve_coverage() {
    let img = solid(96, 80, [130, 160, 220]);
    let base = separate(&img, &settings(Screening::Continuous)).unwrap();
    let mut screens = vec![
        Screening::Dither { algo: "ed:fs".into() },
        Screening::Dither { algo: "ord:bayer8".into() },
    ];
    for shape in [DotShape::Round, DotShape::Square, DotShape::Line] {
        screens.push(Screening::Halftone { cell: 7.0, angle: 0.0, shape });
    }
    for sc in screens {
        let sep = separate(&img, &settings(sc.clone())).unwrap();
        for (a, b) in base.plates.iter().zip(&sep.plates) {
            assert!(b.coverage.iter().all(|&c| c == 0 || c == 255));
            let (a, b) = (mean(&a.coverage), mean(&b.coverage));
            assert!((a - b).abs() < 0.06, "{sc:?} {a} {b}");
        }
    }
}

#[test]
fn every_ink_count_and_transform_works() {
    let mut inks = cmyk();
    inks.push(Ink::new("Red", [255, 60, 40]));
    inks.push(Ink::new("Green", [0, 150, 80]));
    let s = SepSettings {
        inks,
        screening: Screening::Dither { algo: "ed:atkinson".into() },
        ..Default::default()
    };
    let a = separate(&ramp(37, 23), &s).unwrap();
    assert_eq!(a.plates.len(), 6);
    assert!(a.plates.iter().all(|p| p.coverage.len() == 37 * 23));
    assert_eq!(a, separate(&ramp(37, 23), &s).unwrap());
}

#[test]
fn registration_moves_only_the_composite() {
    let img = ramp(40, 30);
    let base = separate(&img, &SepSettings::default()).unwrap();
    let s = SepSettings { registration: 6.0, seed: 3, ..Default::default() };
    let moved = separate(&img, &s).unwrap();
    assert_eq!(base.plates, moved.plates);
    assert_eq!(moved.offsets[0], [0, 0]);
    assert_ne!(base.composite(), moved.composite());
    assert_eq!(moved.composite(), separate(&img, &s).unwrap().composite());
    let s = SepSettings { offsets: vec![[0, 0], [1000, 0]], ..Default::default() };
    assert_eq!(separate(&img, &s).unwrap().offsets[1], [1000, 0]);
}

#[test]
fn bad_input_is_an_error() {
    let img = solid(2, 2, [0; 3]);
    for n in [0, 1, 7] {
        let s = SepSettings { inks: vec![Ink::default(); n], ..Default::default() };
        assert!(matches!(separate(&img, &s), Err(Error::InkCount { .. })));
    }
    assert!(separate(&Image::new(0, 0), &SepSettings::default()).is_err());
    let bad = Image { width: 9, height: 9, data: vec![0; 4] };
    assert!(separate(&bad, &SepSettings::default()).is_err());
    let s = settings(Screening::Halftone {
        cell: f32::NAN,
        angle: f32::INFINITY,
        shape: DotShape::Round,
    });
    assert!(separate(&img, &s).is_ok());
}

#[test]
fn plate_pngs_decode_to_inverted_coverage() {
    let mut s = SepSettings::default();
    s.inks[0].name = "../../Ev il".into();
    let sep = separate(&ramp(16, 9), &s).unwrap();
    let dir = std::env::temp_dir().join(format!("grit-print-test-{}", std::process::id()));
    let paths = sep.export_plates(&dir).unwrap();
    assert_eq!(paths[0].file_name().unwrap(), "plate-1-ev-il.png");
    for (path, plate) in paths.iter().zip(&sep.plates) {
        let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (16, 9));
        assert!(buf.iter().zip(&plate.coverage).all(|(&a, &b)| a == 255 - b));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_round_trip_and_default_missing_fields() {
    let s = settings(Screening::Halftone { cell: 9.0, angle: 5.0, shape: DotShape::Line });
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<SepSettings>(&j).unwrap(), s);
    assert_eq!(serde_json::from_str::<SepSettings>("{}").unwrap(), SepSettings::default());
    assert_eq!(serde_json::from_str::<PlotSettings>("{}").unwrap(), PlotSettings::default());
}
