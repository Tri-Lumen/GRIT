//! Bundled model files and their lazily built tract plans.

use crate::Result;
use anyhow::{anyhow, Context};
use std::sync::OnceLock;
use tract_onnx::prelude::*;

pub type Plan = std::sync::Arc<TypedRunnableModel>;

#[derive(Default)]
struct Slot(OnceLock<std::result::Result<Plan, String>>);

impl Slot {
    fn get(&self, name: &str, build: fn() -> TractResult<Plan>) -> Result<&Plan> {
        self.0
            .get_or_init(|| build().map_err(|e| format!("{e:#}")))
            .as_ref()
            .map_err(|e| anyhow!("{e}"))
            .with_context(|| format!("loading bundled model {name}"))
    }
}

macro_rules! models {
    ($($field:ident = $loader:ident, $file:literal;)*) => {
        #[derive(Default)]
        pub struct Models { $($field: Slot,)* }

        impl Models {
            $(pub fn $field(&self) -> Result<&Plan> {
                self.$field.get($file, || $loader(include_bytes!(concat!("../models/", $file))))
            })*

            pub fn preload(&self) -> Result<()> {
                $(self.$field()?;)*
                Ok(())
            }
        }
    };
}

models! {
    yunet = onnx, "face_detection_yunet_2023mar.onnx";
    mesh = tflite, "face_landmarks_detector.tflite";
    human = onnx, "pphumanseg_2023mar.onnx";
    salient = onnx, "u2netp.onnx";
    movenet = onnx, "movenet_singlepose_lightning.onnx";
    yolox = onnx, "yolox_nano.onnx";
}

fn onnx(mut bytes: &[u8]) -> TractResult<Plan> {
    tract_onnx::onnx()
        .model_for_read(&mut bytes)?
        .into_optimized()?
        .into_runnable()
}

fn tflite(mut bytes: &[u8]) -> TractResult<Plan> {
    tract_tflite::tflite()
        .model_for_read(&mut bytes)?
        .into_optimized()?
        .into_runnable()
}

/// Planar `1×3×S×S` input from interleaved RGB, applying `f(channel, value)`.
/// `bgr` swaps the channel order; `channel` is always the output index.
pub fn nchw(rgb: &[f32], size: usize, bgr: bool, f: impl Fn(usize, f32) -> f32) -> Result<Tensor> {
    let n = size * size;
    let mut data = vec![0.0f32; n * 3];
    for (c, plane) in data.chunks_exact_mut(n).enumerate() {
        let src = if bgr { 2 - c } else { c };
        for (i, v) in plane.iter_mut().enumerate() {
            *v = f(c, rgb[i * 3 + src]);
        }
    }
    Tensor::from_shape(&[1, 3, size, size], &data)
}

/// Run a single-input plan and copy every output out as `f32`.
pub fn run(plan: &Plan, input: Tensor) -> Result<Vec<Vec<f32>>> {
    let outputs = plan.run(tvec!(input.into()))?;
    outputs
        .iter()
        .map(|t| Ok(t.to_plain_array_view::<f32>()?.iter().copied().collect()))
        .collect()
}
