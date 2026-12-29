//! Subject masks: PP-HumanSeg for people, U2-Netp for anything salient.

use crate::geom::{sample, upscale_mask, Affine};
use crate::model::{nchw, run, Models};
use crate::Result;
use grit_types::Image;

pub fn detect(models: &Models, img: &Image, person: bool) -> Result<Option<Vec<u8>>> {
    let size = if person { 192 } else { 320 };
    // Both models expect the whole frame stretched to a square.
    let (sx, sy) = (
        img.width as f32 / size as f32,
        img.height as f32 / size as f32,
    );
    let rgb = sample(img, Affine([sx, 0.0, 0.0, 0.0, sy, 0.0]), size, 0.0);
    let n = size * size;
    let prob: Vec<f32> = if person {
        let input = nchw(&rgb, size, false, |_, v| v / 127.5 - 1.0)?;
        let out = run(models.human()?, input)?;
        anyhow::ensure!(out[0].len() == 2 * n, "unexpected PP-HumanSeg output");
        let (bg, fg) = out[0].split_at(n);
        let is_prob = (bg[0] + fg[0] - 1.0).abs() < 1e-3 && bg[0] >= 0.0 && fg[0] >= 0.0;
        bg.iter()
            .zip(fg)
            .map(|(&b, &f)| {
                if is_prob {
                    f
                } else {
                    1.0 / (1.0 + (b - f).exp())
                }
            })
            .collect()
    } else {
        const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
        const STD: [f32; 3] = [0.229, 0.224, 0.225];
        let peak = rgb.iter().fold(1.0f32, |a, &b| a.max(b));
        let input = nchw(&rgb, size, false, |c, v| (v / peak - MEAN[c]) / STD[c])?;
        let mut out = run(models.salient()?, input)?;
        let out = out.swap_remove(0);
        anyhow::ensure!(out.len() == n, "unexpected U2-Netp output");
        out
    };
    // Nothing confidently foreground: report no subject rather than noise.
    if prob.iter().filter(|&&p| p > 0.5).count() * 1000 < n {
        return Ok(None);
    }
    // Firm up the soft edge the low-resolution output leaves after upscaling.
    let prob: Vec<f32> = prob
        .iter()
        .map(|&p| {
            let t = ((p - 0.2) / 0.6).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        })
        .collect();
    Ok(Some(upscale_mask(&prob, size, size, img.width, img.height)))
}
