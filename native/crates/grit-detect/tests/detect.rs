use grit_detect::*;
use grit_types::Image;

/// Loads and runs every bundled model. Slow without optimisation, so run with
/// `cargo test --release -p grit-detect`.
#[test]
#[cfg_attr(debug_assertions, ignore = "needs --release")]
fn every_model_runs_and_a_blank_image_is_empty() {
    let det = Detector::new().unwrap();
    det.preload().unwrap();
    for (w, h) in [(320, 200), (1, 1), (7, 900)] {
        let img = Image::filled(w, h, [128, 128, 128, 255]);
        let d = det.detect(&img, Wanted::ALL).unwrap();
        assert!(d.faces.is_empty() && d.mesh.is_empty() && d.objects.is_empty());
        assert!(d.mask.as_ref().is_none_or(|m| m.len() == (w * h) as usize));
    }
    // Both segmentation paths, regardless of what auto would pick.
    for model in [SegmentModel::Person, SegmentModel::Salient] {
        let mut det = Detector::new().unwrap();
        det.options.segment_model = model;
        let img = Image::filled(64, 64, [0, 0, 0, 255]);
        det.detect(
            &img,
            Wanted {
                segmentation: true,
                ..Default::default()
            },
        )
        .unwrap();
    }
}

#[test]
fn bad_images_are_errors() {
    let det = Detector::new().unwrap();
    assert!(det.detect(&Image::new(0, 0), Wanted::ALL).is_err());
    let short = Image {
        width: 4,
        height: 4,
        data: vec![0; 3],
    };
    assert!(det.detect(&short, Wanted::ALL).is_err());
}

#[test]
fn focus_rect_covers_faces_and_mask() {
    let mut d = Detections {
        width: 100,
        height: 100,
        ..Default::default()
    };
    assert_eq!(focus_rect(&d), None);
    d.faces.push(Face {
        rect: Rect {
            x: 10.0,
            y: 10.0,
            w: 20.0,
            h: 20.0,
        },
        landmarks: [[0.0; 2]; 5],
        score: 1.0,
    });
    assert_eq!(focus_rect(&d), Some((9, 9, 22, 22)));
    let mut mask = vec![0u8; 10_000];
    for y in 40..80 {
        mask[y * 100 + 40..y * 100 + 90].fill(255);
    }
    d.mask = Some(mask);
    let (x, y, w, h) = focus_rect(&d).unwrap();
    assert!(x <= 10 && y <= 10 && x + w >= 90 && y + h >= 80 && x + w <= 100 && y + h <= 100);
}

#[test]
fn overlay_layers_and_labels() {
    let mut d = Detections {
        width: 500,
        height: 500,
        ..Default::default()
    };
    assert!(overlay(&d, OverlayStyle::default()).is_empty());
    d.objects.push(Object {
        rect: Rect {
            x: 5.0,
            y: 50.0,
            w: 20.0,
            h: 20.0,
        },
        class: 15,
        label: "cat",
        score: 0.87,
    });
    let text = |s| {
        let layers = overlay(&d, s);
        assert_eq!(layers.len(), 1);
        layers[0]
            .primitives
            .iter()
            .find_map(|p| match p {
                grit_types::Primitive::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(text(OverlayStyle::default()), "15:87%");
    assert_eq!(
        text(OverlayStyle {
            label_names: true,
            ..Default::default()
        }),
        "cat 87%"
    );
}
