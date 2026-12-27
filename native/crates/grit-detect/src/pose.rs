//! MoveNet single-pose, run once per detected person (top-down).

use crate::geom::{sample, Affine};
use crate::model::{run, Models};
use crate::{Keypoint, Object, Options, Pose, Result};
use grit_types::Image;
use tract_onnx::prelude::*;

const N: usize = 192;

fn one(models: &Models, img: &Image, map: Affine) -> Result<Pose> {
    let rgb: Vec<i32> = sample(img, map, N, 0.0)
        .iter()
        .map(|v| v.round() as i32)
        .collect();
    let out = run(models.movenet()?, Tensor::from_shape(&[1, N, N, 3], &rgb)?)?;
    anyhow::ensure!(out[0].len() == 17 * 3, "unexpected MoveNet output");
    let mut keypoints = [Keypoint::default(); 17];
    for (k, v) in keypoints.iter_mut().zip(out[0].as_chunks::<3>().0) {
        // Model order is (y, x, score), normalised to the input square.
        *k = Keypoint {
            pos: map.apply(v[1] * N as f32, v[0] * N as f32),
            score: v[2],
        };
    }
    let score = keypoints.iter().map(|k| k.score).sum::<f32>() / 17.0;
    // A joint guessed out in the padding is not in the picture.
    for k in &mut keypoints {
        let [x, y] = k.pos;
        if x < 0.0 || y < 0.0 || x > img.width as f32 || y > img.height as f32 {
            k.score = 0.0;
        }
    }
    Ok(Pose { keypoints, score })
}

pub fn detect(
    models: &Models,
    img: &Image,
    objects: &[Object],
    opt: &Options,
) -> Result<Vec<Pose>> {
    let mut people: Vec<&Object> = objects.iter().filter(|o| o.class == 0).collect();
    people.sort_by(|a, b| b.rect.area().total_cmp(&a.rect.area()));
    people.truncate(opt.max_poses);
    let mut crops: Vec<Affine> = people
        .iter()
        .map(|o| Affine::crop(o.rect.center(), o.rect.w.max(o.rect.h) * 1.25, 0.0, N))
        .collect();
    if crops.is_empty() && opt.max_poses > 0 {
        let c = [img.width as f32 / 2.0, img.height as f32 / 2.0];
        crops.push(Affine::crop(c, img.width.max(img.height) as f32, 0.0, N));
    }
    let mut poses = Vec::new();
    for map in crops {
        let pose = one(models, img, map)?;
        if pose.score >= opt.pose_threshold {
            poses.push(pose);
        }
    }
    Ok(poses)
}
