use grit_input::{load, save, save_jpeg, save_png, Image, Loaded, Options, SaveOptions};
use image::{ImageEncoder, ImageFormat};
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("grit-input-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn file(name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir().join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn open(p: &Path) -> Loaded {
    load(p, &Options::default()).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn near(a: [u8; 4], b: [u8; 4], tol: u8) {
    assert!(a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol), "{a:?} != {b:?}");
}

/// Left half red, right half blue, 40x20.
fn halves() -> image::RgbaImage {
    image::RgbaImage::from_fn(40, 20, |x, _| {
        image::Rgba(if x < 20 { [220, 30, 30, 255] } else { [30, 30, 220, 255] })
    })
}

fn encode(img: &image::DynamicImage, fmt: ImageFormat) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, fmt).unwrap();
    out.into_inner()
}

#[test]
fn raster_formats_load() {
    let rgba = image::DynamicImage::ImageRgba8(halves());
    let rgb = image::DynamicImage::ImageRgb8(rgba.to_rgb8());
    for (ext, fmt, img) in [
        ("png", ImageFormat::Png, &rgba),
        ("jpg", ImageFormat::Jpeg, &rgb),
        ("webp", ImageFormat::WebP, &rgba),
        ("gif", ImageFormat::Gif, &rgba),
        ("bmp", ImageFormat::Bmp, &rgb),
        ("qoi", ImageFormat::Qoi, &rgba),
        ("tga", ImageFormat::Tga, &rgba),
        ("tiff", ImageFormat::Tiff, &rgba),
        ("ppm", ImageFormat::Pnm, &rgb),
    ] {
        let loaded = open(&file(&format!("h.{ext}"), &encode(img, fmt)));
        assert_eq!(loaded.original_size, (40, 20), "{ext}");
        near(loaded.image.get(5, 5), [220, 30, 30, 255], 8);
        near(loaded.image.get(35, 5), [30, 30, 220, 255], 8);
    }
}

#[test]
fn sixteen_bit_and_hdr() {
    let wide = image::ImageBuffer::from_pixel(4, 4, image::Rgb([65535u16, 32768, 0]));
    let loaded = open(&file("w.tif", &encode(&image::DynamicImage::ImageRgb16(wide), ImageFormat::Tiff)));
    assert_eq!(loaded.metadata.bit_depth, Some(16));
    near(loaded.image.get(0, 0), [255, 128, 0, 255], 1);

    // Linear values: 0.214 is mid grey in sRGB, 16.0 is far over white.
    let hdr = image::Rgb32FImage::from_fn(16, 16, |x, _| image::Rgb([if x < 8 { 0.214 } else { 16.0 }; 3]));
    let hdr = image::DynamicImage::ImageRgb32F(hdr);
    for (name, fmt) in [("a.exr", ImageFormat::OpenExr), ("a.hdr", ImageFormat::Hdr)] {
        let p = file(name, &encode(&hdr, fmt));
        let loaded = open(&p);
        let (mid, bright) = (loaded.image.get(2, 2)[0], loaded.image.get(12, 2)[0]);
        assert!(bright >= 250 && mid > 60 && mid < 135, "{name}: {mid} {bright}");
        let darker = load(&p, &Options { exposure_ev: -2.0, ..Options::default() }).unwrap();
        assert!(darker.image.get(2, 2)[0] < mid);
    }
}

#[test]
fn exif_orientation_and_metadata() {
    // Big-endian TIFF with one IFD entry: Orientation = 6 (rotate 90 clockwise).
    let exif = vec![
        b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0, 0, 0, 0, 0,
    ];
    let rgb = image::DynamicImage::ImageRgba8(halves()).to_rgb8();
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
    enc.set_exif_metadata(exif).unwrap();
    enc.write_image(&rgb, 40, 20, image::ExtendedColorType::Rgb8).unwrap();
    let loaded = open(&file("o.jpg", &out));
    assert_eq!(loaded.original_size, (20, 40));
    assert_eq!(loaded.metadata.orientation, Some(6));
    near(loaded.image.get(10, 5), [220, 30, 30, 255], 8);
    near(loaded.image.get(10, 35), [30, 30, 220, 255], 8);
}

#[test]
fn icc_profile_is_converted() {
    let mut out = Vec::new();
    let mut enc = image::codecs::png::PngEncoder::new(&mut out);
    enc.set_icc_profile(moxcms::ColorProfile::new_display_p3().encode().unwrap()).unwrap();
    enc.write_image(&[200, 100, 100, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
    let loaded = open(&file("p3.png", &out));
    assert!(loaded.metadata.icc_converted, "{:?}", loaded.metadata.notes);
    // P3 colours are more saturated than the same numbers read as sRGB.
    let p = loaded.image.get(0, 0);
    assert!(p[0] > 208 && p[1] < 100, "{p:?}");
}

#[test]
fn max_edge_and_limits() {
    let p = file("big.png", &encode(&image::DynamicImage::new_rgb8(400, 100), ImageFormat::Png));
    let l = load(&p, &Options { max_edge: 100, ..Options::default() }).unwrap();
    assert_eq!((l.image.width, l.image.height, l.original_size), (100, 25, (400, 100)));
    let e = load(&p, &Options { max_pixels: 1000, ..Options::default() }).unwrap_err();
    assert!(e.contains("too large"), "{e}");
}

#[test]
fn svg_renders_and_ignores_external_files() {
    let secret = file("secret.png", &encode(&image::DynamicImage::ImageRgba8(halves()), ImageFormat::Png));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">
        <rect width="100" height="100" fill="#00ff00"/>
        <image href="{}" x="100" width="100" height="100"/></svg>"##,
        secret.display()
    );
    let l = open(&file("a.svg", svg.as_bytes()));
    assert_eq!((l.image.width, l.image.height, l.original_size), (1024, 512, (200, 100)));
    near(l.image.get(100, 100), [0, 255, 0, 255], 1);
    assert_eq!(l.image.get(800, 256)[3], 0, "external file was read");

    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, svg.as_bytes()).unwrap();
    near(open(&file("a.svgz", &gz.finish().unwrap())).image.get(100, 100), [0, 255, 0, 255], 1);
}

#[test]
fn psd_composite() {
    for depth in [8u16, 16] {
        let mut d = b"8BPS".to_vec();
        d.extend(1u16.to_be_bytes());
        d.extend([0; 6]);
        d.extend(3u16.to_be_bytes()); // channels
        d.extend(2u32.to_be_bytes()); // height
        d.extend(3u32.to_be_bytes()); // width
        d.extend(depth.to_be_bytes());
        d.extend(3u16.to_be_bytes()); // RGB
        d.extend([0; 12]); // three empty sections
        d.extend(0u16.to_be_bytes()); // raw, planar
        for value in [200u8, 100, 50] {
            d.extend(std::iter::repeat_n(value, 6 * usize::from(depth / 8)));
        }
        let l = open(&file(&format!("a{depth}.psd"), &d));
        assert_eq!((l.image.width, l.image.height, l.format.as_str()), (3, 2, "PSD"));
        near(l.image.get(2, 1), [200, 100, 50, 255], 1);
    }
}

#[test]
fn hostile_input_is_an_error_not_a_crash() {
    let png = encode(&image::DynamicImage::ImageRgba8(halves()), ImageFormat::Png);
    // A header claiming 60000x60000.
    let mut bomb = b"BM".to_vec();
    bomb.extend([0; 12]);
    bomb.extend(40u32.to_le_bytes());
    bomb.extend(60_000u32.to_le_bytes());
    bomb.extend(60_000u32.to_le_bytes());
    bomb.extend([1, 0, 24, 0]);
    bomb.extend([0; 24]);
    let cases: [(&str, &[u8]); 10] = [
        ("cut.png", &png[..40]),
        ("junk.jpg", b"not an image at all"),
        ("empty.png", b""),
        ("bomb.bmp", &bomb),
        ("junk.cr2", b"II*\0\x08\0\0\0\0\0\0\0"),
        ("junk.dng", b"II*\0\xff\xff\xff\xff"),
        ("junk.raf", b"FUJIFILMCCD-RAW 0201nonsense"),
        ("junk.psd", b"8BPS\0\x01\0\0\0\0\0\0\0\x03\0\0\0\x02\0\0\0\x02\0\x08\0\x03"),
        ("junk.svg", b"<svg"),
        ("junk.heic", b"\0\0\0\x18ftypheic\0\0\0\0mif1heic"),
    ];
    for (name, bytes) in cases {
        assert!(load(&file(name, bytes), &Options::default()).is_err(), "{name} loaded");
    }
    assert!(load(&dir(), &Options::default()).is_err());
}

#[test]
fn savers_round_trip() {
    let mut img = Image::filled(8, 8, [10, 200, 90, 255]);
    img.put(0, 0, [255, 0, 0, 0]);
    for name in ["s.png", "s.webp", "s.tiff"] {
        let p = dir().join(name);
        save(&p, &img, &SaveOptions::default()).unwrap();
        assert_eq!(open(&p).image, img, "{name}");
    }
    let p = dir().join("s.jpg");
    save_jpeg(&p, &img, 100).unwrap();
    near(open(&p).image.get(6, 6), [10, 200, 90, 255], 6);
    assert!(save(&dir().join("s.xyz"), &img, &SaveOptions::default()).is_err());
    assert!(save_png(&dir().join("bad.png"), &Image { width: 9, height: 9, data: vec![0; 4] }).is_err());
}

#[test]
fn support_is_judged_by_extension() {
    for name in ["a.CR3", "a.nef", "a.Jpg", "a.heic", "a.svg", "a.psd"] {
        assert!(grit_input::is_supported(Path::new(name)), "{name}");
    }
    assert!(!grit_input::is_supported(Path::new("a.txt")));
    assert!(!grit_input::is_supported(Path::new("noext")));
}

#[test]
fn avif_through_ffmpeg() {
    let png = file("av.png", &encode(&image::DynamicImage::ImageRgba8(halves()), ImageFormat::Png));
    let avif = dir().join("av.avif");
    let made = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&png)
        .args(["-vf", "scale=160:80", "-c:v", "libaom-av1", "-still-picture", "1", "-pix_fmt", "yuv444p"])
        .arg(&avif)
        .status();
    if !matches!(made, Ok(s) if s.success()) {
        eprintln!("skipped: ffmpeg cannot write AVIF here");
        return;
    }
    let l = open(&avif);
    assert_eq!((l.format.as_str(), l.original_size), ("AVIF", (160, 80)));
    near(l.image.get(20, 20), [220, 30, 30, 255], 20);
    let e = load(&avif, &Options { ffmpeg: Some("/no/such/ffmpeg".into()), ..Options::default() }).unwrap_err();
    assert!(e.contains("need ffmpeg"), "{e}");
}

/// TIFF type, count and value bytes.
#[cfg(feature = "raw")]
type Entry = (u16, usize, Vec<u8>);

/// A minimal Bayer DNG whose "camera" primaries are sRGB, so developing it must
/// give back the colours it was made from despite the white balance.
#[cfg(feature = "raw")]
fn synthetic_dng(orientation: u16) -> Vec<u8> {
    const W: usize = 64;
    const H: usize = 48;
    const PATCHES: [[f32; 3]; 4] = [[0.8, 0.1, 0.1], [0.1, 0.6, 0.1], [0.1, 0.1, 0.8], [0.2158, 0.2158, 0.2158]];
    let neutral = [0.5f32, 1.0, 0.7];
    let (black, white) = (512.0f32, 16383.0f32);
    let mut pixels = Vec::new();
    for y in 0..H {
        for x in 0..W {
            let patch = PATCHES[x * 4 / W];
            let c = [[0, 1], [1, 2]][y % 2][x % 2];
            pixels.extend(((black + patch[c] * neutral[c] * (white - black)).round() as u16).to_le_bytes());
        }
    }

    let short = |v: &[u16]| (3u16, v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
    let long = |v: u32| (4u16, 1, v.to_le_bytes().to_vec());
    let text = |s: &str| (2u16, s.len() + 1, [s.as_bytes(), &[0]].concat());
    let ratios = |kind: u16, v: &[f32]| {
        let bytes = v
            .iter()
            .flat_map(|x| [((x * 10_000.0).round() as i32).to_le_bytes(), 10_000i32.to_le_bytes()].concat())
            .collect::<Vec<u8>>();
        (kind, v.len(), bytes)
    };
    let xyz_to_srgb = [3.2405, -1.5371, -0.4985, -0.9693, 1.8760, 0.0416, 0.0556, -0.2040, 1.0572];
    let mut tags: Vec<(u16, Entry)> = vec![
        (254, long(0)),
        (256, long(W as u32)),
        (257, long(H as u32)),
        (258, short(&[16])),
        (259, short(&[1])),
        (262, short(&[32803])),
        (271, text("GRIT")),
        (272, text("Synthetic")),
        (273, long(0)), // patched below
        (274, short(&[orientation])),
        (277, short(&[1])),
        (278, long(H as u32)),
        (279, long(pixels.len() as u32)),
        (284, short(&[1])),
        (33421, short(&[2, 2])),
        (33422, (1, 4, vec![0, 1, 1, 2])),
        (50706, (1, 4, vec![1, 4, 0, 0])),
        (50708, text("GRIT Synthetic")),
        (50714, short(&[black as u16])),
        (50717, short(&[white as u16])),
        (50721, ratios(10, &xyz_to_srgb)),
        (50728, ratios(5, &neutral)),
        (50778, short(&[21])),
    ];
    let ifd_len = 2 + tags.len() * 12 + 4;
    let mut extra_at = 8 + ifd_len;
    let pixel_at = extra_at + tags.iter().map(|(_, t)| if t.2.len() > 4 { t.2.len() + t.2.len() % 2 } else { 0 }).sum::<usize>();
    tags.iter_mut().find(|t| t.0 == 273).unwrap().1 = long(pixel_at as u32);

    let mut out = b"II*\0\x08\0\0\0".to_vec();
    let mut extra = Vec::new();
    out.extend((tags.len() as u16).to_le_bytes());
    for (tag, (kind, count, mut data)) in tags {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((count as u32).to_le_bytes());
        if data.len() <= 4 {
            data.resize(4, 0);
            out.extend(data);
        } else {
            out.extend((extra_at as u32).to_le_bytes());
            data.resize(data.len() + data.len() % 2, 0);
            extra_at += data.len();
            extra.extend(data);
        }
    }
    out.extend([0; 4]);
    out.extend(extra);
    out.extend(pixels);
    out
}

#[cfg(feature = "raw")]
#[test]
fn synthetic_dng_develops_to_the_right_colours() {
    let p = file("s.dng", &synthetic_dng(1));
    let flat = Options { raw_auto_brighten: false, ..Options::default() };
    let l = load(&p, &flat).unwrap();
    assert_eq!((l.format.as_str(), l.original_size), ("RAW (DNG)", (64, 48)));
    // sRGB encodings of the linear patches.
    for (i, want) in [[231, 89, 89], [89, 203, 89], [89, 89, 231], [128, 128, 128]].iter().enumerate() {
        near(l.image.get(8 + 16 * i as u32, 24), [want[0], want[1], want[2], 255], 3);
    }
    let brighter = load(&p, &Options { exposure_ev: 1.0, ..flat.clone() }).unwrap();
    near(brighter.image.get(56, 24), [176, 176, 176, 255], 3);

    // The brightest patch is 0.8, so auto brightening lifts it towards white.
    assert!(open(&p).image.get(8, 24)[0] > l.image.get(8, 24)[0] + 10);

    let turned = load(&file("r.dng", &synthetic_dng(6)), &flat).unwrap();
    assert_eq!((turned.original_size, turned.metadata.orientation), ((48, 64), Some(6)));
    near(turned.image.get(24, 8), [231, 89, 89, 255], 3);
}
