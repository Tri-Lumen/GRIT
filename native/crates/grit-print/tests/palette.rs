use grit_print::palette::*;

fn sample() -> Palette {
    let sw = |n: &str, rgb| Swatch { name: n.into(), rgb };
    Palette {
        name: "Tëst set".into(),
        colors: vec![sw("Ink black", [0, 0, 0]), sw("Röd 🎨", [255, 17, 3]), sw("", [9, 128, 255])],
    }
}

#[test]
fn round_trips() {
    let p = sample();
    for f in Format::ALL {
        let bytes = write(&p, f);
        assert_eq!(Format::detect(&bytes), f);
        let q = parse(&bytes).unwrap();
        let rgb = |p: &Palette| p.colors.iter().map(|c| c.rgb).collect::<Vec<_>>();
        assert_eq!(rgb(&q), rgb(&p), "{f:?}");
        if matches!(f, Format::Gpl | Format::Ase) {
            assert_eq!(q, p, "{f:?}");
        }
    }
}

#[test]
fn hex_variants() {
    let p = parse(b"\xef\xbb\xbf; comment\n#fff, 0x102030\r\nAABBCC #11223344;\n").unwrap();
    let got: Vec<[u8; 3]> = p.colors.iter().map(|c| c.rgb).collect();
    assert_eq!(got, [[255; 3], [16, 32, 48], [170, 187, 204], [17, 34, 51]]);
    for bad in ["", "fff", "#12345", "hello", "#+12345", "#gg0000", "#ééé"] {
        assert!(parse(bad.as_bytes()).is_err(), "{bad}");
    }
}

#[test]
fn foreign_ase_models() {
    let mut out = b"ASEF\0\x01\0\0\0\0\0\x03".to_vec();
    for (model, vals) in [
        (b"Gray", vec![0.5f32]),
        (b"CMYK", vec![0.0, 1.0, 1.0, 0.0]),
        (b"LAB ", vec![1.0, 0.0, 0.0]),
    ] {
        let mut body = vec![0, 1, 0, 0];
        body.extend(model);
        body.extend(vals.iter().flat_map(|v| v.to_be_bytes()));
        body.extend([0, 0]);
        out.extend([0, 1]);
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    }
    let got: Vec<[u8; 3]> = parse(&out).unwrap().colors.iter().map(|c| c.rgb).collect();
    assert_eq!(got[0], [128; 3]);
    assert_eq!(got[1], [255, 0, 0]);
    assert!(got[2].iter().all(|&c| c > 250), "{:?}", got[2]);
}

#[test]
fn malformed_files_are_errors() {
    for bad in [
        &b"ASEF"[..],
        b"ASEF\0\x01\0\0\xff\xff\xff\xff",
        b"ASEF\0\x01\0\0\0\0\0\x01\0\x01\xff\xff\xff\xff",
        b"GIMP Palette\n1 2\n",
        b"GIMP Palette\n1 2 256\n",
        b"JASC-PAL\n0100\n99999999999999999999\n",
        b"JASC-PAL\n0100\n2\n1 2 3\n",
    ] {
        assert!(parse(bad).is_err(), "{bad:?}");
    }
    assert!(parse(&vec![b' '; MAX_BYTES + 1]).is_err());
    assert!(parse("#000000\n".repeat(MAX_COLORS + 1).as_bytes()).is_err());
}

#[test]
fn fuzzed_input_never_panics() {
    let mut x = 0x2545_f491u32;
    let mut rnd = move || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as usize
    };
    for f in Format::ALL {
        let base = write(&sample(), f);
        for _ in 0..4000 {
            let mut b = base.clone();
            for _ in 0..1 + rnd() % 8 {
                let i = rnd() % b.len();
                b[i] = rnd() as u8;
            }
            b.truncate(rnd() % (b.len() + 1));
            for g in Format::ALL {
                let _ = parse_as(&b, g);
            }
        }
    }
}
