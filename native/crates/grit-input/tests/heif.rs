//! HEIC/AVIF loading. Needs ffmpeg at run time, like the feature itself.
//!
//! Containers are assembled here around tiny single-colour pictures, so every
//! layout can be tested exactly. `fixtures/` was generated from synthetic
//! patterns: the `.hevc`/`.obu` files with ffmpeg (64x64, lossless, full-range
//! BT.601), e.g.
//! `ffmpeg -f lavfi -i color=c=0xDC1E1E:s=64x64,format=rgb24 -frames:v 1
//! -vf scale=out_color_matrix=bt601:out_range=pc,format=yuv420p -c:v libx265
//! -x265-params info=0:lossless=1:range=full:colormatrix=smpte170m red.hevc`,
//! and `libheif_*`/`libavif_*` with libheif 1.23 and Pillow's libavif, as
//! files from independent writers.

use grit_input::{load, Loaded, Options};
use std::path::PathBuf;

const RED: [u8; 4] = [220, 30, 30, 255];
const GREEN: [u8; 4] = [30, 200, 30, 255];
const BLUE: [u8; 4] = [30, 30, 220, 255];
const WHITE: [u8; 4] = [240, 240, 240, 255];

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn read(name: &str) -> Vec<u8> {
    std::fs::read(fixture(name)).unwrap()
}

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("grit-heif-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn have_ffmpeg() -> bool {
    let found = std::process::Command::new("ffmpeg").arg("-version").output().is_ok();
    if !found {
        eprintln!("skipped: ffmpeg is not installed");
    }
    found
}

fn open(p: &std::path::Path) -> Loaded {
    load(p, &Options::default()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

#[track_caller]
fn near(a: [u8; 4], b: [u8; 4], tol: u8) {
    assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol), "{a:?} != {b:?}");
}

/// Top left, top right, bottom left, bottom right, sampled mid-quadrant.
#[track_caller]
fn quadrants(l: &Loaded, want: [[u8; 4]; 4], tol: u8) {
    let (w, h) = (l.image.width, l.image.height);
    for (i, want) in (0..).zip(want) {
        near(l.image.get(w / 4 + i % 2 * w / 2, h / 4 + i / 2 * h / 2), want, tol);
    }
}

fn bx(kind: &str, body: &[u8]) -> Vec<u8> {
    [&(body.len() as u32 + 8).to_be_bytes(), kind.as_bytes(), body].concat()
}

fn full(kind: &str, version: u8, body: &[u8]) -> Vec<u8> {
    bx(kind, &[&[version, 0, 0, 0], body].concat())
}

struct Item {
    kind: &'static str,
    data: Vec<u8>,
    props: Vec<Vec<u8>>,
    refs: Vec<(&'static str, Vec<u16>)>,
    in_idat: bool,
}

/// A HEIF file. Item IDs count from 1.
fn heif(brand: &str, primary: u16, items: &[Item]) -> Vec<u8> {
    let ftyp = bx("ftyp", &[brand.as_bytes(), &[0; 4], b"mif1", brand.as_bytes()].concat());
    let mut ipco: Vec<Vec<u8>> = Vec::new();
    let mut ipma = (items.len() as u32).to_be_bytes().to_vec();
    let mut iinf = (items.len() as u16).to_be_bytes().to_vec();
    let mut iref = Vec::new();
    let mut idat = Vec::new();
    for (id, item) in (1u16..).zip(items) {
        iinf.extend(full("infe", 2, &[&id.to_be_bytes()[..], &[0, 0], item.kind.as_bytes(), &[0]].concat()));
        ipma.extend(id.to_be_bytes());
        ipma.push(item.props.len() as u8);
        for p in &item.props {
            let index = ipco.iter().position(|q| q == p).unwrap_or_else(|| {
                ipco.push(p.clone());
                ipco.len() - 1
            });
            ipma.push(index as u8 + 1);
        }
        for (kind, to) in &item.refs {
            let mut body = [id.to_be_bytes(), (to.len() as u16).to_be_bytes()].concat();
            body.extend(to.iter().flat_map(|t| t.to_be_bytes()));
            iref.extend(bx(kind, &body));
        }
    }
    let meta = |mdat_at: usize, idat: &mut Vec<u8>| {
        idat.clear();
        let mut at = mdat_at;
        // Version 1, four-byte offsets and lengths.
        let mut iloc = vec![0x44, 0x00];
        iloc.extend((items.len() as u16).to_be_bytes());
        for (id, item) in (1u16..).zip(items) {
            let offset = if item.in_idat { idat.len() } else { at };
            iloc.extend(id.to_be_bytes());
            iloc.extend([0, u8::from(item.in_idat), 0, 0, 0, 1]);
            iloc.extend((offset as u32).to_be_bytes());
            iloc.extend((item.data.len() as u32).to_be_bytes());
            if item.in_idat {
                idat.extend(&item.data);
            } else {
                at += item.data.len();
            }
        }
        let body = [
            full("hdlr", 0, &[&[0; 4][..], b"pict", &[0; 13]].concat()),
            full("pitm", 0, &primary.to_be_bytes()),
            full("iloc", 1, &iloc),
            full("iinf", 0, &iinf),
            full("iref", 0, &iref),
            bx("iprp", &[bx("ipco", &ipco.concat()), full("ipma", 0, &ipma)].concat()),
            bx("idat", idat),
        ]
        .concat();
        full("meta", 0, &body)
    };
    let length = meta(0, &mut idat).len();
    let meta = meta(ftyp.len() + length + 8, &mut idat);
    let mdat: Vec<u8> = items.iter().filter(|i| !i.in_idat).flat_map(|i| i.data.clone()).collect();
    [ftyp, meta, bx("mdat", &mdat)].concat()
}

fn ispe(w: u32, h: u32) -> Vec<u8> {
    full("ispe", 0, &[w.to_be_bytes(), h.to_be_bytes()].concat())
}

/// An `hvc1` item from an Annex B stream.
fn hevc(name: &str) -> Item {
    let stream = read(&format!("{name}.hevc"));
    let starts: Vec<usize> = (0..stream.len() - 2).filter(|&i| stream[i..i + 3] == [0, 0, 1]).collect();
    let (mut sets, mut count, mut data) = (Vec::new(), 0u8, Vec::new());
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(stream.len());
        let mut nal = &stream[start + 3..end];
        while nal.last() == Some(&0) {
            nal = &nal[..nal.len() - 1];
        }
        let kind = (nal[0] >> 1) & 63;
        if (32..=34).contains(&kind) {
            sets.extend([kind, 0, 1]);
            sets.extend((nal.len() as u16).to_be_bytes());
            sets.extend(nal);
            count += 1;
        } else {
            data.extend((nal.len() as u32).to_be_bytes());
            data.extend(nal);
        }
    }
    let mut config = vec![0u8; 23];
    config[0] = 1;
    config[1] = 4; // range extensions profile (lossless)
    config[16] = if name == "gray" { 0xfc } else { 0xfd }; // chroma 4:0:0 or 4:2:0
    config[17] = 0xf8; // 8 bit luma
    config[18] = 0xf8; // and chroma
    config[21] = 3; // four-byte lengths
    config[22] = count;
    config.extend(sets);
    Item { kind: "hvc1", data, props: vec![bx("hvcC", &config), ispe(64, 64)], refs: vec![], in_idat: false }
}

fn av1(name: &str) -> Item {
    let props = vec![bx("av1C", &[0x81, 0, 0, 0]), ispe(64, 64)];
    Item { kind: "av01", data: read(&format!("{name}.obu")), props, refs: vec![], in_idat: false }
}

/// A grid item over the items `ids`, stored in `idat` as real writers do.
fn grid(rows: u8, cols: u8, width: u16, height: u16, ids: Vec<u16>) -> Item {
    let data = [&[0, 0, rows - 1, cols - 1][..], &width.to_be_bytes(), &height.to_be_bytes()].concat();
    let props = vec![ispe(width.into(), height.into())];
    Item { kind: "grid", data, props, refs: vec![("dimg", ids)], in_idat: true }
}

/// Red, green / blue, white in four tiles, followed by the grid as item 5.
fn four() -> Vec<Item> {
    let mut items: Vec<Item> = ["red", "green", "blue", "white"].map(hevc).into();
    items.push(grid(2, 2, 128, 128, vec![1, 2, 3, 4]));
    items
}

fn load_items(name: &str, primary: u16, items: &[Item]) -> Loaded {
    open(&file(name, &heif("heic", primary, items)))
}

#[test]
fn grid_is_assembled_and_cropped_to_its_canvas() {
    if !have_ffmpeg() {
        return;
    }
    let mut items: Vec<Item> = ["red", "green", "blue", "white"].map(hevc).into();
    items.push(grid(2, 3, 150, 100, vec![1, 2, 3, 4, 1, 2]));
    let l = load_items("crop.heic", 5, &items);
    assert_eq!((l.format.as_str(), l.original_size, l.metadata.orientation), ("HEIC", (150, 100), None));
    assert_eq!(l.metadata.bit_depth, Some(8));
    for (x, y, want) in [(10, 10, RED), (70, 10, GREEN), (140, 10, BLUE), (10, 80, WHITE), (70, 80, RED), (149, 99, GREEN)] {
        near(l.image.get(x, y), want, 4);
    }
}

#[test]
fn many_tiles_keep_their_order() {
    if !have_ffmpeg() {
        return;
    }
    let colours = [RED, GREEN, BLUE, WHITE];
    let pick = |i: u16| (i * 7 + i / 8) % 4;
    let mut items: Vec<Item> = ["red", "green", "blue", "white"].map(hevc).into();
    items.push(grid(8, 8, 512, 512, (0..64).map(|i| pick(i) + 1).collect()));
    let l = load_items("many.heic", 5, &items);
    for i in 0..64u16 {
        let (x, y) = (u32::from(i % 8) * 64 + 32, u32::from(i / 8) * 64 + 32);
        near(l.image.get(x, y), colours[usize::from(pick(i))], 4);
    }
}

#[test]
fn rotation_and_mirroring() {
    if !have_ffmpeg() {
        return;
    }
    let irot = |a: u8| bx("irot", &[a]);
    let imir = |m: u8| bx("imir", &[m]);
    let (r, g, b, w) = (RED, GREEN, BLUE, WHITE);
    // Angles are anti-clockwise. Mirror 0 swaps top and bottom, 1 left and right.
    let cases = [
        (vec![irot(1)], [g, w, r, b], 8),
        (vec![irot(2)], [w, b, g, r], 3),
        (vec![irot(3)], [b, r, w, g], 6),
        (vec![imir(0)], [b, w, r, g], 4),
        (vec![imir(1)], [g, r, w, b], 2),
        (vec![irot(1), imir(1)], [w, g, b, r], 7),
        (vec![imir(1), irot(1)], [r, b, g, w], 5),
    ];
    for (i, (turns, want, orientation)) in cases.into_iter().enumerate() {
        let mut items = four();
        items[4].props.extend(turns);
        let l = load_items(&format!("turn{i}.heic"), 5, &items);
        quadrants(&l, want, 4);
        assert_eq!(l.metadata.orientation, Some(orientation), "case {i}");
    }
}

#[test]
fn clean_aperture_crops() {
    if !have_ffmpeg() {
        return;
    }
    let mut items = four();
    // 64x64, centred on the bottom left tile.
    let values: [i32; 8] = [64, 1, 64, 1, -32, 1, 32, 1];
    items[4].props.push(bx("clap", &values.map(i32::to_be_bytes).concat()));
    let l = load_items("clap.heic", 5, &items);
    assert_eq!(l.original_size, (64, 64));
    quadrants(&l, [BLUE; 4], 4);
}

#[test]
fn alpha_plain_and_premultiplied() {
    if !have_ffmpeg() {
        return;
    }
    let auxc = full("auxC", 0, b"urn:mpeg:hevc:2015:auxid:1\0");
    for premultiplied in [false, true] {
        let mut alpha = hevc("gray");
        alpha.props.push(auxc.clone());
        alpha.refs.push(("auxl", vec![1]));
        let mut colour = hevc("red");
        if premultiplied {
            colour.refs.push(("prem", vec![2]));
        }
        let l = load_items(&format!("alpha{premultiplied}.heic"), 1, &[colour, alpha]);
        let want = if premultiplied { [255, 60, 60, 128] } else { [220, 30, 30, 128] };
        near(l.image.get(32, 32), want, 5);
    }
}

#[test]
fn av1_grid() {
    if !have_ffmpeg() {
        return;
    }
    let items = [av1("red"), av1("blue"), grid(1, 2, 128, 64, vec![1, 2])];
    let l = open(&file("g.avif", &heif("avif", 3, &items)));
    assert_eq!((l.format.as_str(), l.original_size), ("AVIF", (128, 64)));
    near(l.image.get(32, 32), RED, 4);
    near(l.image.get(96, 32), BLUE, 4);
}

#[test]
fn colour_description_in_the_container() {
    if !have_ffmpeg() {
        return;
    }
    let tagged = |name: &str, colr: Vec<u8>| {
        let mut item = hevc("red");
        item.props.push(bx("colr", &colr));
        load_items(name, 1, &[item])
    };
    // The picture was coded with BT.601; declaring BT.709 must change the result.
    let l = tagged("709.heic", [&b"nclx"[..], &[0, 1, 0, 13, 0, 1, 0x80]].concat());
    near(l.image.get(32, 32), [236, 48, 27, 255], 3);
    assert!(!l.metadata.icc_converted);

    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    for (name, colr) in [
        ("icc.heic", [&b"prof"[..], &p3].concat()),
        ("p3.heic", [&b"nclx"[..], &[0, 12, 0, 13, 0, 6, 0x80]].concat()),
    ] {
        let l = tagged(name, colr);
        assert!(l.metadata.icc_converted, "{name}: {:?}", l.metadata.notes);
        let p = l.image.get(32, 32);
        assert!(p[0] > 230 && p[1] < 20, "{name}: {p:?}");
    }
}

#[test]
fn exif_is_read_but_does_not_rotate() {
    if !have_ffmpeg() {
        return;
    }
    // Offset to the TIFF header, then Make = "GRI" and Orientation = 6.
    let data = [
        &[0, 0, 0, 0][..],
        b"MM\0*\0\0\0\x08\0\x02",
        &[0x01, 0x0f, 0, 2, 0, 0, 0, 4, b'G', b'R', b'I', 0],
        &[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0],
        &[0; 4],
    ]
    .concat();
    let exif = Item { kind: "Exif", data, props: vec![], refs: vec![("cdsc", vec![1])], in_idat: false };
    let l = load_items("exif.heic", 1, &[hevc("red"), exif]);
    assert_eq!(l.metadata.make.as_deref(), Some("GRI"));
    assert_eq!(l.metadata.orientation, None);
}

#[test]
fn files_from_libheif_and_libavif() {
    if !have_ffmpeg() {
        return;
    }
    let faint = [240, 240, 240, 64];
    let l = open(&fixture("libheif_grid_alpha.heic"));
    assert_eq!(l.original_size, (128, 128));
    quadrants(&l, [RED, GREEN, BLUE, faint], 12);

    // libheif rotates each tile here (90 degrees clockwise), not the assembled
    // picture: the grid keeps its order and each tile turns within its place.
    let l = open(&fixture("libheif_grid_rotated.heic"));
    assert_eq!(l.original_size, (128, 128));
    quadrants(&l, [RED, GREEN, BLUE, WHITE], 12);

    // EXIF orientation 5 written as irot + imir: transposed, 64x96.
    let l = open(&fixture("libavif_alpha_turned.avif"));
    assert_eq!((l.original_size, l.metadata.orientation), ((64, 96), Some(5)));
    quadrants(&l, [RED, BLUE, GREEN, faint], 14);
}

#[test]
fn damaged_and_oversized_files_are_errors() {
    let good = heif("heic", 5, &four());
    let p = file("limit.heic", &good);
    let e = load(&p, &Options { max_pixels: 1000, ..Options::default() }).unwrap_err();
    assert!(e.contains("too large"), "{e}");

    // Cut at every length: an error each time, never a panic or a partial picture.
    for n in (0..good.len()).step_by(7) {
        assert!(load(&file("cut.heic", &good[..n]), &Options::default()).is_err(), "{n} bytes");
    }

    let mut short = four();
    short[4] = grid(2, 2, 128, 128, vec![1, 2, 3]);
    let e = load(&file("short.heic", &heif("heic", 5, &short)), &Options::default()).unwrap_err();
    assert!(e.contains("incomplete"), "{e}");

    let mut small = four();
    small[4] = grid(2, 2, 500, 500, vec![1, 2, 3, 4]);
    let e = load(&file("small.heic", &heif("heic", 5, &small)), &Options::default()).unwrap_err();
    assert!(e.contains("cover"), "{e}");

    if have_ffmpeg() {
        let mut junk = hevc("red");
        junk.data = [&[0, 0, 0, 20][..], &[0x26; 20]].concat();
        assert!(load(&file("junk.heic", &heif("heic", 1, &[junk])), &Options::default()).is_err());
    }
}
