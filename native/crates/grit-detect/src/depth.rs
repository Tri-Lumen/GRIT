//! Monocular depth: Depth Anything V2 Small, int8.

use crate::geom::{sample_grid, upscale_mask, Affine};
use crate::model::{run, Plan};
use crate::Result;
use anyhow::{anyhow, Context};
use grit_types::Image;
use std::sync::{Mutex, PoisonError};
use tract_onnx::prelude::*;

const BYTES: &[u8] = include_bytes!("../models/depth_anything_v2_small_int8.onnx");

/// ViT patch size: both input sides must be multiples of it.
const PATCH: usize = 14;
/// The long side of the model input, in patches (518 px, the training size).
const LONG: usize = 37;
/// Short-side floor in patches; thinner images are stretched to reach it.
const SHORT: usize = 10;
/// Prepared plans kept, one per input shape.
const KEPT: usize = 4;

/// Where the depth model comes from and whether it can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthModelInfo {
    pub name: &'static str,
    pub licence: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    /// Always true: the model is compiled in, nothing needs downloading.
    pub installed: bool,
}

/// Status of the depth model.
pub fn depth_model() -> DepthModelInfo {
    DepthModelInfo {
        name: "Depth Anything V2 Small (int8)",
        licence: "Apache-2.0",
        url: "https://huggingface.co/onnx-community/depth-anything-v2-small/resolve/4472b7362082ad9968fee890ca0f1e5aca36b93d/onnx/model_int8.onnx",
        sha256: "01aa7a23de3f4a0ee1a2bb9997e6918104c85a9f95dea46d27b9b3fb0c6b9001",
        size: BYTES.len() as u64,
        installed: true,
    }
}

type Shape = (usize, usize);

/// Most recently used last.
#[derive(Default)]
pub struct Plans(Mutex<Vec<(Shape, Plan)>>);

impl Plans {
    fn get(&self, shape: Shape) -> Result<Plan> {
        // Held while building so concurrent callers do not build twice.
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let plan = match kept.iter().position(|(s, _)| *s == shape) {
            Some(i) => kept.remove(i).1,
            None => build(shape)
                .map_err(|e| anyhow!("{e:#}"))
                .context("loading bundled depth model")?,
        };
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((shape, plan.clone()));
        Ok(plan)
    }
}

fn build((w, h): Shape) -> TractResult<Plan> {
    let mut bytes = BYTES;
    // The export's declared shapes use a symbolic batch size that tract cannot
    // reconcile with a concrete input, so they are ignored and re-inferred.
    tract_onnx::onnx()
        .with_ignore_value_info(true)
        .with_ignore_output_shapes(true)
        .model_for_read(&mut bytes)?
        .with_input_fact(0, f32::fact([1, 3, h, w]).into())?
        .into_optimized()?
        .into_runnable()
}

/// Model input size: aspect preserved as nearly as whole patches allow.
fn input_shape(width: u32, height: u32) -> Shape {
    let long = width.max(height) as f32;
    let side = |s: u32| {
        let patches = (s as f32 / long * LONG as f32).round() as usize;
        patches.clamp(SHORT, LONG) * PATCH
    };
    (side(width), side(height))
}

pub fn estimate(plans: &Plans, img: &Image) -> Result<Vec<u8>> {
    let (w, h) = input_shape(img.width, img.height);
    let map = Affine([
        img.width as f32 / w as f32,
        0.0,
        0.0,
        0.0,
        img.height as f32 / h as f32,
        0.0,
    ]);
    let rgb = sample_grid(img, map, w, h, 0.0);
    const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
    const STD: [f32; 3] = [0.229, 0.224, 0.225];
    let mut data = vec![0.0f32; w * h * 3];
    for (c, plane) in data.chunks_exact_mut(w * h).enumerate() {
        for (i, v) in plane.iter_mut().enumerate() {
            *v = (rgb[i * 3 + c] / 255.0 - MEAN[c]) / STD[c];
        }
    }
    let input = Tensor::from_shape(&[1, 3, h, w], &data)?;
    let mut out = run(&plans.get((w, h))?, input)?;
    let mut depth = out.swap_remove(0);
    anyhow::ensure!(depth.len() == w * h, "unexpected depth output");

    // The model predicts inverse depth: larger is nearer.
    let (lo, hi) = depth
        .iter()
        .fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    let range = (hi - lo).max(1e-6);
    for v in &mut depth {
        *v = (*v - lo) / range;
    }
    Ok(upscale_mask(&depth, w, h, img.width, img.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_shape_keeps_aspect_in_whole_patches() {
        assert_eq!(input_shape(1000, 1000), (518, 518));
        assert_eq!(input_shape(640, 480), (518, 392));
        assert_eq!(input_shape(1080, 1920), (294, 518));
        assert_eq!(input_shape(1, 1), (518, 518));
        assert_eq!(input_shape(7, 900), (140, 518));
    }
}
