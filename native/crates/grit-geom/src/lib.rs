//! Geometry overlay engine: finds image contours and builds vector layers
//! (nodes, links, motifs, grids, isolines) that can be animated, composited
//! over the image or exported as SVG.
//!
//! ```
//! use grit_geom::*;
//! let image = grit_types::Image::filled(64, 64, [0, 0, 0, 255]);
//! let settings = GeomSettings::default();
//! let analysis = analyze(&image, &settings); // cache this per image
//! let layers = layers(&analysis, &settings, 0.0, AudioLevels::default());
//! let out = composite(&image, &layers, 1.0);
//! assert_eq!(out.width, 64);
//! ```

mod analysis;
mod font;
mod layers;
mod motion;
mod render;
mod settings;

pub use analysis::{analyze, Analysis, ContourPoint};
pub use font::{text_strokes, ADVANCE};
pub use layers::layers;
pub use render::{composite, to_svg};
pub use settings::*;

/// Stateless seeded random value in 0..1 for item `i` of stream `salt`.
fn hash01(seed: u64, i: u64, salt: u64) -> f32 {
    // SplitMix64 finaliser over the combined key.
    let mut z = seed
        .wrapping_add(i.wrapping_mul(0x9E37_79B9_7F4A_7C15))
        .wrapping_add(salt.wrapping_mul(0xD1B5_4A32_D192_ED03));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 40) as f32 / (1u64 << 24) as f32
}

/// Uniform bucket grid for neighbour queries. Out-of-range points clamp to the rim.
struct SpatialGrid {
    cell: f32,
    cols: usize,
    rows: usize,
    buckets: Vec<Vec<usize>>,
}

impl SpatialGrid {
    fn new(width: f32, height: f32, reach: f32) -> Self {
        let cell = reach.max(width.max(height) / 512.0).max(1.0);
        let cols = (width / cell).ceil().max(1.0) as usize;
        let rows = (height / cell).ceil().max(1.0) as usize;
        Self {
            cell,
            cols,
            rows,
            buckets: vec![Vec::new(); cols * rows],
        }
    }
    fn coords(&self, x: f32, y: f32) -> (usize, usize) {
        (
            ((x / self.cell).max(0.0) as usize).min(self.cols - 1),
            ((y / self.cell).max(0.0) as usize).min(self.rows - 1),
        )
    }
    fn insert(&mut self, p: [f32; 2], id: usize) {
        let (x, y) = self.coords(p[0], p[1]);
        self.buckets[y * self.cols + x].push(id);
    }
    /// Call `f` for every id whose bucket overlaps the square of radius `r`.
    fn visit(&self, p: [f32; 2], r: f32, mut f: impl FnMut(usize)) {
        let (x0, y0) = self.coords(p[0] - r, p[1] - r);
        let (x1, y1) = self.coords(p[0] + r, p[1] + r);
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.buckets[y * self.cols + x].iter().for_each(|&id| f(id));
            }
        }
    }
}
