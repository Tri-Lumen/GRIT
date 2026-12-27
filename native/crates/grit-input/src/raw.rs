//! Camera RAW: rawler unpacks and demosaics, colour is developed here.
//!
//! White balance from the camera, camera-to-sRGB via the camera colour matrix,
//! clipped highlights, then the sRGB curve. There is no camera-style contrast
//! curve, noise reduction or lens correction.

use crate::{check_size, finish, srgb_encode, Loaded, Metadata, Options};
use image::metadata::Orientation;
use image::{DynamicImage, RgbImage};
use rawler::decoders::{RawDecodeParams, RawMetadata};
use rawler::imgop::chromatic_adaption::adapt_bradford;
use rawler::imgop::develop::{Intermediate, ProcessingStep as Step, RawDevelop};
use rawler::imgop::matrix::{multiply, normalize, pseudo_inverse, transform_1d};
use rawler::imgop::xyz::{Illuminant, SRGB_TO_XYZ_D65};
use rawler::rawsource::RawSource;
use rawler::RawImage;
use std::path::Path;

pub(crate) fn load(path: &Path, ext: &str, opts: &Options) -> Result<Loaded, String> {
    let fail = |e: rawler::RawlerError| format!("RAW: {e}");
    let source = RawSource::new(path).map_err(|e| e.to_string())?;
    let decoder = rawler::get_decoder(&source).map_err(fail)?;
    let params = RawDecodeParams::default();

    // A dummy decode reports the size without unpacking any pixels.
    let probe = decoder.raw_image(&source, &params, true).map_err(fail)?;
    check_size(probe.width as u64, probe.height as u64, opts)?;
    if !matches!(probe.cpp, 1 | 3 | 4) {
        return Err(format!("RAW: {} samples per pixel is not supported", probe.cpp));
    }
    drop(probe);

    let raw = decoder.raw_image(&source, &params, false).map_err(fail)?;
    check_size(raw.width as u64, raw.height as u64, opts)?;
    let info = decoder.raw_metadata(&source, &params).ok();

    let developed = RawDevelop::new_with(&[
        Step::Rescale,
        Step::Demosaic,
        Step::FujiRotate,
        Step::CropActiveArea,
        Step::CropDefault,
    ])
    .develop_intermediate(&raw)
    .map_err(fail)?;

    let mut meta = Metadata { bit_depth: Some(raw.bps.min(32) as u8), ..Metadata::default() };
    if let Some(info) = &info {
        fill(info, &mut meta);
    }
    let known = |s: &String| (!s.is_empty()).then(|| s.clone());
    meta.make = meta.make.or_else(|| known(&raw.clean_make));
    meta.model = meta.model.or_else(|| known(&raw.clean_model));

    let rgb = colour(developed, &raw, opts, &mut meta)?;

    let mut tag = raw.orientation.to_u16();
    if tag <= 1 {
        tag = info.and_then(|i| i.exif.orientation).unwrap_or(1);
    }
    let mut img = DynamicImage::ImageRgb8(rgb);
    if let Some(o) = u8::try_from(tag).ok().and_then(Orientation::from_exif) {
        if o != Orientation::NoTransforms {
            img.apply_orientation(o);
            meta.orientation = Some(tag as u8);
        }
    }
    Ok(finish(img.into_rgba8(), format!("RAW ({})", ext.to_ascii_uppercase()), meta, opts))
}

fn fill(info: &RawMetadata, meta: &mut Metadata) {
    let text = |s: &String| (!s.trim().is_empty()).then(|| s.trim().to_string());
    let e = &info.exif;
    meta.make = text(&info.make);
    meta.model = text(&info.model);
    meta.lens = e.lens_model.as_ref().and_then(text);
    meta.date_time = e.date_time_original.as_ref().and_then(text);
    meta.exposure_time = e.exposure_time.as_ref().map(|r| format!("{}/{}", r.n, r.d));
    let ratio = |n: u32, d: u32| (d != 0).then(|| n as f32 / d as f32);
    meta.f_number = e.fnumber.as_ref().and_then(|r| ratio(r.n, r.d));
    meta.focal_length_mm = e.focal_length.as_ref().and_then(|r| ratio(r.n, r.d));
    meta.iso = e.iso_speed_ratings.map(u32::from).or(e.iso_speed);
}

/// White-balance multipliers, scaled so the smallest is 1. Clipping each channel
/// at 1 afterwards keeps blown highlights neutral instead of magenta.
fn balance<const N: usize>(wb: [f32; 4]) -> [f32; N] {
    let mut out: [f32; N] = std::array::from_fn(|i| if wb[i].is_finite() && wb[i] > 0.0 { wb[i] } else { f32::NAN });
    let green = if out[1].is_nan() { 1.0 } else { out[1] };
    out.iter_mut().filter(|v| v.is_nan()).for_each(|v| *v = green);
    let min = out.iter().copied().fold(f32::INFINITY, f32::min);
    out.map(|v| v / min)
}

/// XYZ-to-camera matrix for D65, if the file or camera database has one.
fn xyz_to_cam(raw: &RawImage) -> Option<Vec<f32>> {
    use Illuminant::*;
    let (illuminant, matrix) = raw.color_matrix_find_first([D65, A, B, C, D50, D55, D75, Daylight, Flash])?;
    if matrix.len() != 9 && matrix.len() != 12 {
        return None;
    }
    if illuminant != D65 && matrix.len() == 9 {
        let square = transform_1d::<3, 3>(&matrix)?;
        return Some(adapt_bradford(&illuminant, &D65, &square).as_flattened().to_vec());
    }
    Some(matrix)
}

/// Camera RGB (N channels) to linear sRGB. Rows of the forward matrix are
/// normalised so that a balanced neutral stays neutral.
fn cam_to_rgb<const N: usize>(flat: &[f32]) -> [[f32; N]; 3] {
    let mut m = [[0.0f32; 3]; N];
    for (row, src) in m.iter_mut().zip(flat.as_chunks::<3>().0) {
        *row = *src;
    }
    pseudo_inverse(normalize(multiply(&m, &SRGB_TO_XYZ_D65)))
}

fn develop<const N: usize>(
    pixels: &[[f32; N]],
    w: usize,
    h: usize,
    wb: [f32; N],
    matrix: [[f32; N]; 3],
    opts: &Options,
) -> Result<RgbImage, String> {
    use rayon::prelude::*;
    let linear = |src: &[f32; N]| -> [f32; 3] {
        let cam: [f32; N] = std::array::from_fn(|i| (src[i] * wb[i]).min(1.0));
        std::array::from_fn(|c| matrix[c].iter().zip(cam).map(|(m, v)| m * v).sum())
    };
    let mut gain = 2f32.powf(opts.exposure_ev);
    if opts.raw_auto_brighten {
        let mut peaks: Vec<f32> = pixels.iter().step_by(31).map(|p| linear(p).into_iter().fold(0.0, f32::max)).collect();
        peaks.sort_by(f32::total_cmp);
        if let Some(&high) = peaks.get(peaks.len().saturating_sub(1) * 99 / 100) {
            gain *= (1.0 / high.max(0.25)).max(1.0);
        }
    }
    // Table lookup is far cheaper than a powf per sample.
    let lut: Vec<u8> = (0..=8192).map(|i| srgb_encode(i as f32 / 8192.0)).collect();
    let mut out = vec![0u8; w * h * 3];
    out.par_chunks_exact_mut(3).zip(pixels.par_iter()).for_each(|(dst, src)| {
        for (d, v) in dst.iter_mut().zip(linear(src)) {
            *d = lut[((v * gain).clamp(0.0, 1.0) * 8192.0 + 0.5) as usize];
        }
    });
    RgbImage::from_raw(w as u32, h as u32, out).ok_or_else(|| "RAW: size mismatch".into())
}

fn colour(developed: Intermediate, raw: &RawImage, opts: &Options, meta: &mut Metadata) -> Result<RgbImage, String> {
    let (w, h) = (developed.dim().w, developed.dim().h);
    let matrix = xyz_to_cam(raw);
    if matrix.is_none() && !matches!(developed, Intermediate::Monochrome(_)) {
        meta.notes.push("no colour matrix for this camera; colours are approximate".into());
    }
    match developed {
        Intermediate::Monochrome(p) => {
            let gray: Vec<[f32; 3]> = p.data.iter().map(|&v| [v; 3]).collect();
            develop(&gray, w, h, [1.0; 3], [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], opts)
        }
        Intermediate::ThreeColor(p) => {
            let m = match &matrix {
                Some(m) => cam_to_rgb::<3>(&m[..9]),
                None => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            };
            develop(&p.data, w, h, balance::<3>(raw.wb_coeffs), m, opts)
        }
        Intermediate::FourColor(p) => {
            let m = match &matrix {
                Some(m) if m.len() == 12 => cam_to_rgb::<4>(m),
                _ => [[1.0, 0.0, 0.0, 0.0], [0.0, 0.5, 0.0, 0.5], [0.0, 0.0, 1.0, 0.0]],
            };
            develop(&p.data, w, h, balance::<4>(raw.wb_coeffs), m, opts)
        }
    }
}
