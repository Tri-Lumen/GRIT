//! YuNet face boxes and the MediaPipe 478-point face mesh.

use crate::geom::{iou, nms, sample, Affine};
use crate::model::{nchw, run, Models};
use crate::{Face, FaceMesh, Options, Rect, Result};
use grit_types::Image;
use std::sync::OnceLock;
use tract_onnx::prelude::*;

const DET: usize = 640;

/// One YuNet pass with the image's long side scaled to `long` input pixels.
fn pass(models: &Models, img: &Image, long: usize, threshold: f32) -> Result<Vec<Face>> {
    let scale = img.width.max(img.height) as f32 / long as f32;
    let rgb = sample(img, Affine::scale(scale), DET, 0.0);
    let out = run(models.yunet()?, nchw(&rgb, DET, true, |_, v| v)?)?;
    anyhow::ensure!(out.len() == 12, "unexpected YuNet outputs");
    let mut faces = Vec::new();
    for (i, stride) in [8usize, 16, 32].into_iter().enumerate() {
        let cols = DET / stride;
        let (cls, obj, bbox, kps) = (&out[i], &out[3 + i], &out[6 + i], &out[9 + i]);
        for k in 0..cols * cols {
            let score = (cls[k].clamp(0.0, 1.0) * obj[k].clamp(0.0, 1.0)).sqrt();
            if score < threshold {
                continue;
            }
            let (c, r) = ((k % cols) as f32, (k / cols) as f32);
            let st = stride as f32;
            let px = |v: f32| v * st * scale;
            let b = &bbox[k * 4..k * 4 + 4];
            let (w, h) = (px(b[2].exp()), px(b[3].exp()));
            let rect = Rect {
                x: px(c + b[0]) - w / 2.0,
                y: px(r + b[1]) - h / 2.0,
                w,
                h,
            };
            let mut landmarks = [[0.0; 2]; 5];
            for (n, p) in landmarks.iter_mut().enumerate() {
                *p = [px(c + kps[k * 10 + 2 * n]), px(r + kps[k * 10 + 2 * n + 1])];
            }
            faces.push(Face {
                rect,
                landmarks,
                score,
            });
        }
    }
    Ok(faces)
}

pub fn detect(models: &Models, img: &Image, opt: &Options) -> Result<Vec<Face>> {
    let mut faces = pass(models, img, DET, opt.face_threshold)?;
    // YuNet misses faces much larger than ~300 input pixels; a half-size pass finds them.
    faces.extend(pass(models, img, DET / 2, opt.face_threshold)?);
    let mut faces = nms(
        faces,
        |f| f.score,
        |a, b| iou(&a.rect, &b.rect) > 0.3,
        opt.max_faces,
    );
    for f in &mut faces {
        f.rect = f.rect.clamped(img.width, img.height);
    }
    Ok(faces)
}

/// Triangles of MediaPipe's canonical face model.
fn triangles() -> &'static [[u16; 3]] {
    static T: OnceLock<Vec<[u16; 3]>> = OnceLock::new();
    T.get_or_init(|| {
        include_str!("../models/canonical_face_model.obj")
            .lines()
            .filter_map(|l| l.strip_prefix("f "))
            .filter_map(|l| {
                let mut it = l
                    .split_whitespace()
                    .filter_map(|v| v.split('/').next()?.parse::<u16>().ok()?.checked_sub(1));
                Some([it.next()?, it.next()?, it.next()?])
            })
            .collect()
    })
}

pub fn mesh(models: &Models, img: &Image, face: &Face) -> Result<Option<FaceMesh>> {
    const N: usize = 256;
    let [right, left, ..] = face.landmarks;
    let angle = (left[1] - right[1]).atan2(left[0] - right[0]);
    let side = face.rect.w.max(face.rect.h) * 1.5;
    if side < 8.0 {
        return Ok(None);
    }
    let map = Affine::crop(face.rect.center(), side, angle, N);
    let rgb: Vec<f32> = sample(img, map, N, 0.0).iter().map(|v| v / 255.0).collect();
    let out = run(models.mesh()?, Tensor::from_shape(&[1, N, N, 3], &rgb)?)?;
    anyhow::ensure!(
        out.len() >= 2 && out[0].len() == 478 * 3,
        "unexpected face mesh outputs"
    );
    let score = 1.0 / (1.0 + (-out[1][0]).exp());
    if score < 0.5 {
        return Ok(None);
    }
    let zoom = map.zoom();
    Ok(Some(FaceMesh {
        points: out[0]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| map.apply(p[0], p[1]))
            .collect(),
        depth: out[0]
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p[2] * zoom)
            .collect(),
        triangles: triangles(),
        score,
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn canonical_triangles_parse() {
        let t = super::triangles();
        assert_eq!(t.len(), 898);
        assert!(t.iter().flatten().all(|&i| i < 468));
    }
}
