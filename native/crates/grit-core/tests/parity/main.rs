//! Byte-for-byte comparison against outputs produced by the JavaScript in
//! index.html. Regenerate with `node tests/parity/gen_goldens.js`.

use flate2::read::GzDecoder;
use grit_core::{algorithms, extract_palette, palettes, process, Image, Settings};
use std::io::Read;

fn goldens() -> Vec<u8> {
    let mut out = Vec::new();
    GzDecoder::new(&include_bytes!("fixtures/goldens.bin.gz")[..])
        .read_to_end(&mut out)
        .unwrap();
    out
}

const INPUT: usize = 72 * 44 * 4;
const SQUARE: usize = 96 * 96 * 4;

#[test]
fn every_case_matches_the_html_tool() {
    let blob = goldens();
    let input = Image {
        width: 72,
        height: 44,
        data: blob[..INPUT].to_vec(),
    };
    let mut off = INPUT + SQUARE;
    let mut failed = Vec::new();
    let mut count = 0;
    let mut covered = std::collections::HashSet::new();
    for line in include_str!("fixtures/cases.txt").lines() {
        let f: Vec<&str> = line.split('|').collect();
        let [name, w, h, settings, frame, extracted] = f[..] else {
            panic!("bad case {line}")
        };
        let mut s = Settings::default();
        for kv in settings.split(';') {
            let (k, v) = kv.split_once('=').unwrap();
            assert!(s.set(k, v), "{name}: cannot set {kv}");
        }
        s.frame = frame.parse().ok();
        if !extracted.is_empty() {
            s.extracted = Some(
                extracted
                    .split(' ')
                    .map(|c| {
                        let mut it = c.split(',').map(|n| n.parse().unwrap());
                        std::array::from_fn(|_| it.next().unwrap())
                    })
                    .collect(),
            );
        }
        let (w, h): (u32, u32) = (w.parse().unwrap(), h.parse().unwrap());
        let len = (w * h * 4) as usize;
        let want = &blob[off..off + len];
        off += len;
        count += 1;
        covered.insert(s.algo.clone());

        let got = process(&input, &s);
        assert_eq!((got.width, got.height), (w, h), "{name}: size");
        let diff = got.data.iter().zip(want).filter(|(a, b)| a != b).count();
        if diff > 0 {
            failed.push(format!("{name}: {diff} of {len} bytes differ"));
        }
    }
    assert_eq!(off, blob.len(), "unread golden data");
    for (key, _) in algorithms() {
        // native only: index.html has nothing to compare against
        if key != "ed:ostro" {
            assert!(covered.contains(&key), "no golden for {key}");
        }
    }
    println!("{count} image cases compared, {} failed", failed.len());
    assert!(
        failed.is_empty(),
        "{}/{count} cases differ:\n{}",
        failed.len(),
        failed.join("\n")
    );
}

#[test]
fn median_cut_matches() {
    let blob = goldens();
    let square = Image {
        width: 96,
        height: 96,
        data: blob[INPUT..INPUT + SQUARE].to_vec(),
    };
    for line in include_str!("fixtures/extract.txt").lines() {
        let (n, want) = line.split_once('|').unwrap();
        let got: Vec<String> = extract_palette(&square, n.parse().unwrap())
            .iter()
            .map(|c| format!("{},{},{}", c[0], c[1], c[2]))
            .collect();
        assert_eq!(got.join(" "), want, "extract {n}");
    }
}

#[test]
fn catalogue_sizes() {
    assert_eq!(algorithms().len(), 53);
    assert_eq!(palettes().len(), 39);
}
