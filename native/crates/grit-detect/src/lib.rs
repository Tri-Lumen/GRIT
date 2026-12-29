//! On-device subject detection with bundled, permissively licensed models.
//!
//! Everything runs through `tract` (pure Rust): no native libraries, no
//! network. All coordinates are in source-image pixels. Model provenance and
//! licences are in `MODELS.md`.
//!
//! Build with optimisations: tract in an unoptimised build is unusably slow.

mod compose;
mod depth;
mod face;
mod geom;
mod model;
mod objects;
mod overlay;
mod pose;
mod segment;

use grit_types::{Image, Point};

pub use depth::{depth_model, DepthModelInfo};

pub use compose::{mask_image, pixel_blocks, protect, refraction, MaskMode};
pub use overlay::{overlay, OverlayStyle};

pub type Result<T> = anyhow::Result<T>;

/// Which analyses to run. Unrequested results are left empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub faces: bool,
    pub mesh: bool,
    pub segmentation: bool,
    pub pose: bool,
    pub objects: bool,
}

impl Wanted {
    pub const ALL: Wanted = Wanted {
        faces: true,
        mesh: true,
        segmentation: true,
        pose: true,
        objects: true,
    };
}

/// Which segmentation model produces the mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SegmentModel {
    /// People model when a face or person is found, salient-object model otherwise.
    #[default]
    Auto,
    /// PP-HumanSeg: people only.
    Person,
    /// U2-Netp: the most salient thing, whatever it is.
    Salient,
}

/// Thresholds and limits. `Default` is sensible for photographs.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub face_threshold: f32,
    pub object_threshold: f32,
    /// Mean keypoint score below which a pose is discarded.
    pub pose_threshold: f32,
    pub max_faces: usize,
    pub max_poses: usize,
    pub segment_model: SegmentModel,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            face_threshold: 0.7,
            object_threshold: 0.35,
            pose_threshold: 0.25,
            max_faces: 16,
            max_poses: 6,
            segment_model: SegmentModel::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn union(self, o: Rect) -> Rect {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Rect {
            x,
            y,
            w: (self.x + self.w).max(o.x + o.w) - x,
            h: (self.y + self.h).max(o.y + o.h) - y,
        }
    }
    pub fn center(&self) -> Point {
        [self.x + self.w / 2.0, self.y + self.h / 2.0]
    }
    pub fn area(&self) -> f32 {
        self.w.max(0.0) * self.h.max(0.0)
    }
    pub(crate) fn clamped(self, width: u32, height: u32) -> Rect {
        let x0 = self.x.clamp(0.0, width as f32);
        let y0 = self.y.clamp(0.0, height as f32);
        let x1 = (self.x + self.w).clamp(0.0, width as f32);
        let y1 = (self.y + self.h).clamp(0.0, height as f32);
        Rect {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        }
    }
}

/// A detected face. Landmarks: the subject's right eye, left eye, nose tip,
/// right mouth corner, left mouth corner.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub rect: Rect,
    pub landmarks: [Point; 5],
    pub score: f32,
}

/// Dense face mesh. `points` holds 478 landmarks (the last 10 are the irises,
/// which no triangle references). `triangles` indexes into `points`.
#[derive(Clone, Debug)]
pub struct FaceMesh {
    pub points: Vec<Point>,
    /// Relative depth per point in source pixels, negative toward the camera.
    pub depth: Vec<f32>,
    pub triangles: &'static [[u16; 3]],
    pub score: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Keypoint {
    pub pos: Point,
    pub score: f32,
}

/// 17 keypoints in COCO order, see [`KEYPOINT_NAMES`].
#[derive(Clone, Debug, PartialEq)]
pub struct Pose {
    pub keypoints: [Keypoint; 17],
    pub score: f32,
}

pub const KEYPOINT_NAMES: [&str; 17] = [
    "nose",
    "left eye",
    "right eye",
    "left ear",
    "right ear",
    "left shoulder",
    "right shoulder",
    "left elbow",
    "right elbow",
    "left wrist",
    "right wrist",
    "left hip",
    "right hip",
    "left knee",
    "right knee",
    "left ankle",
    "right ankle",
];

/// Keypoint index pairs joined by the skeleton.
pub const SKELETON: [(usize, usize); 16] = [
    (0, 1),
    (0, 2),
    (1, 3),
    (2, 4),
    (5, 6),
    (5, 7),
    (7, 9),
    (6, 8),
    (8, 10),
    (5, 11),
    (6, 12),
    (11, 12),
    (11, 13),
    (13, 15),
    (12, 14),
    (14, 16),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Object {
    pub rect: Rect,
    /// COCO class index, 0..80 (0 is "person").
    pub class: usize,
    pub label: &'static str,
    pub score: f32,
}

pub use objects::COCO_LABELS;

#[derive(Clone, Debug, Default)]
pub struct Detections {
    /// Source image size.
    pub width: u32,
    pub height: u32,
    pub faces: Vec<Face>,
    pub mesh: Vec<FaceMesh>,
    /// Subject probability, one byte per source pixel, 255 = subject.
    pub mask: Option<Vec<u8>>,
    pub poses: Vec<Pose>,
    pub objects: Vec<Object>,
}

/// Models load on first use and are then reused. `Detector` is `Send + Sync`,
/// so one instance can serve a worker thread.
#[derive(Default)]
pub struct Detector {
    pub options: Options,
    models: model::Models,
    depth: depth::Plans,
}

impl Detector {
    pub fn new() -> Result<Self> {
        Ok(Self::default())
    }

    /// Load every model now instead of on first use.
    pub fn preload(&self) -> Result<()> {
        self.models.preload()
    }

    /// Monocular relative depth, one byte per source pixel, row-major,
    /// 255 = nearest, 0 = farthest. The scale is stretched to each image's own
    /// range, so values are not comparable between images (or video frames).
    ///
    /// Takes on the order of seconds: call it off the UI thread. Not part of
    /// [`Detector::preload`]; the model is prepared on first use for each
    /// aspect ratio and the last few are kept.
    pub fn depth(&self, image: &Image) -> Result<Vec<u8>> {
        check(image)?;
        depth::estimate(&self.depth, image)
    }

    pub fn detect(&self, image: &Image, wanted: Wanted) -> Result<Detections> {
        let (w, h) = (image.width, image.height);
        check(image)?;
        let opt = &self.options;
        let mut out = Detections {
            width: w,
            height: h,
            ..Default::default()
        };
        let auto_seg = wanted.segmentation && opt.segment_model == SegmentModel::Auto;

        let faces = if wanted.faces || wanted.mesh || auto_seg {
            face::detect(&self.models, image, opt)?
        } else {
            Vec::new()
        };
        if wanted.mesh {
            for f in &faces {
                if let Some(m) = face::mesh(&self.models, image, f)? {
                    out.mesh.push(m);
                }
            }
        }
        let objects = if wanted.objects || wanted.pose || (auto_seg && faces.is_empty()) {
            objects::detect(&self.models, image, opt)?
        } else {
            Vec::new()
        };
        if wanted.pose {
            out.poses = pose::detect(&self.models, image, &objects, opt)?;
        }
        if wanted.segmentation {
            let person = match opt.segment_model {
                SegmentModel::Person => true,
                SegmentModel::Salient => false,
                SegmentModel::Auto => !faces.is_empty() || objects.iter().any(|o| o.class == 0),
            };
            out.mask = segment::detect(&self.models, image, person)?;
        }
        if wanted.faces {
            out.faces = faces;
        }
        if wanted.objects {
            out.objects = objects;
        }
        Ok(out)
    }
}

fn check(image: &Image) -> Result<()> {
    let (w, h) = (image.width, image.height);
    anyhow::ensure!(w > 0 && h > 0, "empty image");
    anyhow::ensure!(
        image.data.len() == w as usize * h as usize * 4,
        "image buffer does not match {w}x{h}"
    );
    Ok(())
}

/// Bounding box of the subject, for smart cropping: `(x, y, width, height)`.
///
/// Uses the mask, else the people/poses, else the most prominent object, and
/// always includes any faces. Padded by 5% and clamped to the image.
pub fn focus_rect(d: &Detections) -> Option<(u32, u32, u32, u32)> {
    let mask = d
        .mask
        .as_deref()
        .and_then(|m| geom::mask_bounds(m, d.width, d.height));
    let people = || {
        let boxes = d.objects.iter().filter(|o| o.class == 0).map(|o| o.rect);
        let poses = d.poses.iter().filter_map(|p| {
            geom::bounds(p.keypoints.iter().filter(|k| k.score > 0.2).map(|k| k.pos))
        });
        boxes.chain(poses).reduce(Rect::union)
    };
    let object = || {
        let weight = |o: &Object| o.score * o.rect.area();
        d.objects
            .iter()
            .max_by(|a, b| weight(a).total_cmp(&weight(b)))
            .map(|o| o.rect)
    };
    let faces = d
        .faces
        .iter()
        .map(|f| f.rect)
        .chain(
            d.mesh
                .iter()
                .filter_map(|m| geom::bounds(m.points.iter().copied())),
        )
        .reduce(Rect::union);
    let subject = mask.or_else(people).or_else(object);
    let r = match (subject, faces) {
        (Some(a), Some(b)) => a.union(b),
        (a, b) => a.or(b)?,
    };
    let (px, py) = (r.w * 0.05, r.h * 0.05);
    let r = Rect {
        x: r.x - px,
        y: r.y - py,
        w: r.w + 2.0 * px,
        h: r.h + 2.0 * py,
    }
    .clamped(d.width, d.height);
    let (x0, y0) = (r.x.floor() as u32, r.y.floor() as u32);
    let (x1, y1) = ((r.x + r.w).ceil() as u32, (r.y + r.h).ceil() as u32);
    let (x1, y1) = (x1.min(d.width), y1.min(d.height));
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}
