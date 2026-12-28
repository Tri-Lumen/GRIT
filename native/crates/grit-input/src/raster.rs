//! Formats handled by the `image` crate, plus flattened PSD.

use crate::{check_size, finish, srgb_encode, Loaded, Metadata, Options};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::path::Path;

pub(crate) fn load(path: &Path, opts: &Options) -> Result<Loaded, String> {
    let reader = ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    let format = reader.format().ok_or("unrecognised image format")?;
    let (img, meta) = decode(reader, opts)?;
    Ok(finish(img, format_name(format), meta, opts))
}

fn format_name(f: ImageFormat) -> String {
    match f {
        ImageFormat::Jpeg => "JPEG".into(),
        ImageFormat::Tiff => "TIFF".into(),
        ImageFormat::WebP => "WEBP".into(),
        ImageFormat::OpenExr => "EXR".into(),
        ImageFormat::Hdr => "HDR".into(),
        other => format!("{other:?}").to_ascii_uppercase(),
    }
}

/// Decode with limits, then apply colour profile and orientation.
pub(crate) fn decode<R: std::io::BufRead + std::io::Seek>(
    mut reader: ImageReader<R>,
    opts: &Options,
) -> Result<(RgbaImage, Metadata), String> {
    let format = reader.format();
    let max_alloc = opts.max_pixels.saturating_mul(16);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(65_535);
    limits.max_image_height = Some(65_535);
    limits.max_alloc = Some(max_alloc);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    check_size(w.into(), h.into(), opts)?;
    if decoder.total_bytes() > max_alloc {
        return Err(format!("image is too large ({w}x{h})"));
    }

    let color = decoder.original_color_type();
    let icc = decoder.icc_profile().ok().flatten();
    let exif = decoder.exif_metadata().ok().flatten();
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);

    let mut meta = Metadata {
        bit_depth: Some((color.bits_per_pixel() / u16::from(color.channel_count().max(1))) as u8),
        ..Metadata::default()
    };
    if let Some(exif) = exif {
        read_exif(exif, &mut meta);
    }
    if matches!(format, Some(ImageFormat::Gif)) {
        meta.notes.push("only the first frame of a GIF is loaded".into());
    }

    let decoded = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let gray = !decoded.color().has_color();
    let mut img = match decoded {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
            meta.notes.push("high dynamic range source was tone mapped".into());
            tone_map(decoded.into_rgba32f(), opts.exposure_ev)
        }
        other => other.into_rgba8(),
    };
    if let Some(icc) = icc {
        match to_srgb(&mut img, &icc, gray) {
            Ok(()) => meta.icc_converted = true,
            Err(e) => meta.notes.push(format!("colour profile ignored: {e}")),
        }
    }
    if orientation != Orientation::NoTransforms {
        meta.orientation = Some(orientation.to_exif());
        let mut dynamic = DynamicImage::ImageRgba8(img);
        dynamic.apply_orientation(orientation);
        img = dynamic.into_rgba8();
    }
    Ok((img, meta))
}

pub(crate) fn to_srgb(img: &mut RgbaImage, icc: &[u8], gray: bool) -> Result<(), String> {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let source = ColorProfile::new_from_slice(icc).map_err(|e| e.to_string())?;
    let layout = match source.color_space {
        DataColorSpace::Rgb if !gray => Layout::Rgba,
        DataColorSpace::Gray if gray => Layout::GrayAlpha,
        other => return Err(format!("{other:?} profile does not match the decoded pixels")),
    };
    let transform = source
        .create_transform_8bit(layout, &ColorProfile::new_srgb(), Layout::Rgba, TransformOptions::default())
        .map_err(|e| e.to_string())?;
    let input: Vec<u8> = if gray {
        img.pixels().flat_map(|p| [p.0[0], p.0[3]]).collect()
    } else {
        img.as_raw().clone()
    };
    let mut output = vec![0u8; img.as_raw().len()];
    transform.transform(&input, &mut output).map_err(|e| e.to_string())?;
    img.copy_from_slice(&output);
    Ok(())
}

/// Exposure, then extended Reinhard on luminance with the white point at the
/// 99.5th percentile. Images that already fit in 0..=1 are only gamma encoded.
fn tone_map(mut img: image::Rgba32FImage, ev: f32) -> RgbaImage {
    let gain = 2f32.powf(ev);
    let luma = |p: &[f32]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
    for p in img.pixels_mut() {
        for c in &mut p.0[..3] {
            // NaN and negatives become black, infinities a large finite value.
            *c = (c.max(0.0) * gain).min(1e6);
        }
    }
    let mut samples: Vec<f32> = img.pixels().step_by(7).map(|p| luma(&p.0)).collect();
    samples.sort_by(f32::total_cmp);
    let white = samples.get(samples.len().saturating_sub(1) * 995 / 1000).copied().unwrap_or(1.0);
    let mut out = RgbaImage::new(img.width(), img.height());
    for (src, dst) in img.pixels().zip(out.pixels_mut()) {
        let l = luma(&src.0);
        let scale = if white > 1.0 && l > 0.0 { (1.0 + l / (white * white)) / (1.0 + l) } else { 1.0 };
        for i in 0..3 {
            dst.0[i] = srgb_encode(src.0[i] * scale);
        }
        dst.0[3] = (src.0[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
    }
    out
}

pub(crate) fn read_exif(raw: Vec<u8>, meta: &mut Metadata) {
    if let Ok(exif) = exif::Reader::new().read_raw(raw) {
        fill_from_exif(&exif, meta);
    }
}

pub(crate) fn fill_from_exif(exif: &exif::Exif, meta: &mut Metadata) {
    use exif::{In, Tag, Value};
    let field = |tag| exif.get_field(tag, In::PRIMARY);
    let text = |tag| match &field(tag)?.value {
        Value::Ascii(v) => {
            let s = String::from_utf8_lossy(v.first()?).trim_end_matches('\0').trim().to_string();
            (!s.is_empty()).then_some(s)
        }
        _ => None,
    };
    let ratio = |tag| match &field(tag)?.value {
        Value::Rational(v) => v.first().map(|r| r.to_f64() as f32).filter(|f| f.is_finite()),
        _ => None,
    };
    meta.make = text(Tag::Make);
    meta.model = text(Tag::Model);
    meta.lens = text(Tag::LensModel);
    meta.date_time = text(Tag::DateTimeOriginal).or_else(|| text(Tag::DateTime));
    meta.exposure_time = field(Tag::ExposureTime).map(|f| f.display_value().to_string());
    meta.f_number = ratio(Tag::FNumber);
    meta.iso = field(Tag::PhotographicSensitivity).and_then(|f| f.value.get_uint(0));
    meta.focal_length_mm = ratio(Tag::FocalLength);
}

/// The flattened composite stored in the file; layers are not re-composited.
pub(crate) fn load_psd(path: &Path, opts: &Options) -> Result<Loaded, String> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    // Colour mode sits at offset 24: 1 gray, 3 RGB. CMYK would be misread as RGBA.
    let mode = data.get(24..26).map(|b| u16::from_be_bytes([b[0], b[1]]));
    if !matches!(mode, Some(1 | 3)) {
        return Err("only RGB and grayscale PSD files are supported".into());
    }
    let zopts = DecoderOptions::default().set_max_width(65_535).set_max_height(65_535);
    let mut decoder = zune_psd::PSDDecoder::new_with_options(ZCursor::new(&data[..]), zopts);
    decoder.decode_headers().map_err(|e| format!("PSD: {e:?}"))?;
    let (w, h) = decoder.dimensions().ok_or("PSD has no size")?;
    check_size(w as u64, h as u64, opts)?;
    let channels = match decoder.colorspace() {
        Some(ColorSpace::RGB) => 3,
        Some(ColorSpace::RGBA) => 4,
        Some(ColorSpace::Luma) => 1,
        Some(ColorSpace::LumaA) => 2,
        other => return Err(format!("unsupported PSD colour layout {other:?}")),
    };
    let raw = decoder.decode_raw().map_err(|e| format!("PSD: {e:?}"))?;
    let pixels = w * h;
    let sample = raw.len() / (pixels * channels);
    if !matches!(sample, 1 | 2) || raw.len() != pixels * channels * sample {
        return Err("PSD pixel data has an unexpected length".into());
    }
    // 16-bit samples come back in native order; keep the high byte.
    let high = if sample == 2 && cfg!(target_endian = "little") { 1 } else { 0 };
    let at = |i: usize| raw[i * sample + high];
    let mut img = RgbaImage::new(w as u32, h as u32);
    for (i, p) in img.pixels_mut().enumerate() {
        let c = |n: usize| at(i * channels + n);
        p.0 = match channels {
            1 => [c(0), c(0), c(0), 255],
            2 => [c(0), c(0), c(0), c(1)],
            3 => [c(0), c(1), c(2), 255],
            _ => [c(0), c(1), c(2), c(3)],
        };
    }
    let meta = Metadata {
        bit_depth: Some(sample as u8 * 8),
        notes: vec!["PSD: flattened composite; embedded colour profile not applied".into()],
        ..Metadata::default()
    };
    Ok(finish(img, "PSD", meta, opts))
}
