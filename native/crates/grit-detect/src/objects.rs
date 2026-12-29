//! YOLOX-Nano, 80 COCO classes.

use crate::geom::{iou, nms, sample, Affine};
use crate::model::{nchw, run, Models};
use crate::{Object, Options, Rect, Result};
use grit_types::Image;

const N: usize = 416;

pub const COCO_LABELS: [&str; 80] = [
    "person",
    "bicycle",
    "car",
    "motorcycle",
    "airplane",
    "bus",
    "train",
    "truck",
    "boat",
    "traffic light",
    "fire hydrant",
    "stop sign",
    "parking meter",
    "bench",
    "bird",
    "cat",
    "dog",
    "horse",
    "sheep",
    "cow",
    "elephant",
    "bear",
    "zebra",
    "giraffe",
    "backpack",
    "umbrella",
    "handbag",
    "tie",
    "suitcase",
    "frisbee",
    "skis",
    "snowboard",
    "sports ball",
    "kite",
    "baseball bat",
    "baseball glove",
    "skateboard",
    "surfboard",
    "tennis racket",
    "bottle",
    "wine glass",
    "cup",
    "fork",
    "knife",
    "spoon",
    "bowl",
    "banana",
    "apple",
    "sandwich",
    "orange",
    "broccoli",
    "carrot",
    "hot dog",
    "pizza",
    "donut",
    "cake",
    "chair",
    "couch",
    "potted plant",
    "bed",
    "dining table",
    "toilet",
    "tv",
    "laptop",
    "mouse",
    "remote",
    "keyboard",
    "cell phone",
    "microwave",
    "oven",
    "toaster",
    "sink",
    "refrigerator",
    "book",
    "clock",
    "vase",
    "scissors",
    "teddy bear",
    "hair drier",
    "toothbrush",
];

pub fn detect(models: &Models, img: &Image, opt: &Options) -> Result<Vec<Object>> {
    let scale = img.width.max(img.height) as f32 / N as f32;
    // YOLOX takes unnormalised BGR, letterboxed top-left with grey 114.
    let rgb = sample(img, Affine::scale(scale), N, 114.0);
    let out = run(models.yolox()?, nchw(&rgb, N, true, |_, v| v)?)?;
    let cells: usize = [8, 16, 32].iter().map(|s| (N / s) * (N / s)).sum();
    anyhow::ensure!(out[0].len() == cells * 85, "unexpected YOLOX output");
    let mut rows = out[0].as_chunks::<85>().0.iter();
    let mut found = Vec::new();
    for stride in [8usize, 16, 32] {
        let cols = N / stride;
        for (k, r) in rows.by_ref().take(cols * cols).enumerate() {
            let (class, p) =
                r[5..]
                    .iter()
                    .enumerate()
                    .fold((0, 0.0f32), |a, (i, &v)| if v > a.1 { (i, v) } else { a });
            let score = r[4] * p;
            if score < opt.object_threshold {
                continue;
            }
            let st = stride as f32;
            let cx = ((k % cols) as f32 + r[0]) * st * scale;
            let cy = ((k / cols) as f32 + r[1]) * st * scale;
            let (w, h) = (r[2].exp() * st * scale, r[3].exp() * st * scale);
            let rect = Rect {
                x: cx - w / 2.0,
                y: cy - h / 2.0,
                w,
                h,
            }
            .clamped(img.width, img.height);
            if rect.w >= 1.0 && rect.h >= 1.0 {
                found.push(Object {
                    rect,
                    class,
                    label: COCO_LABELS[class],
                    score,
                });
            }
        }
    }
    Ok(nms(
        found,
        |o| o.score,
        |a, b| a.class == b.class && iou(&a.rect, &b.rect) > 0.45,
        100,
    ))
}
