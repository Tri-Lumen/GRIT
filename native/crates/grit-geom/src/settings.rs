//! Settings for the overlay engine.
//!
//! All lengths (sizes, spacing, distances, stroke widths) are in *units*, where
//! one unit is 1/1000 of the image's long edge. The same settings therefore give
//! the same picture on a small preview and on a full-size export.

use grit_types::{BlendMode, Point, Rgba};

/// Toggle, opacity, blend mode and ink colour shared by every layer.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LayerStyle {
    pub enabled: bool,
    /// 0..=1
    pub opacity: f32,
    pub blend: BlendMode,
    pub color: Rgba,
}

impl LayerStyle {
    fn on(opacity: f32) -> Self {
        Self {
            enabled: true,
            opacity,
            blend: BlendMode::Normal,
            color: [255, 255, 255, 255],
        }
    }
    fn off(opacity: f32) -> Self {
        Self {
            enabled: false,
            ..Self::on(opacity)
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnalysisSettings {
    /// Long edge of the working copy used for edge detection, in pixels.
    pub max_edge: u32,
    /// Box-blur radius applied to luminance before Sobel, working pixels.
    pub blur: u32,
    /// 0..=1, fraction of the strongest gradient a pixel needs to count as an edge.
    pub edge_threshold: f32,
    /// 0..=1, scales the contour point budget (`max_points`).
    pub node_density: f32,
    pub max_points: usize,
    /// Minimum distance between contour points, in units.
    pub min_spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NodeShape {
    #[default]
    Circle,
    Square,
    Diamond,
    Cross,
    Bracket,
    Mixed,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NodeSettings {
    pub style: LayerStyle,
    pub shape: NodeShape,
    pub min_size: f32,
    pub max_size: f32,
    /// 0..=1, how strongly size follows edge strength.
    pub hierarchy: f32,
    /// 0..=1, seeded random size variation.
    pub variation: f32,
    /// Radius of the solid centre dot; 0 disables it.
    pub point_radius: f32,
    /// Outline width; 0 draws filled shapes.
    pub stroke: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum LinkMode {
    #[default]
    Proximity,
    Delaunay,
    EdgeChain,
    Radial,
    Orthogonal,
    Hybrid,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LinkSettings {
    pub style: LayerStyle,
    pub mode: LinkMode,
    pub max_distance: f32,
    /// 0..=1, links between weaker points than this are dropped.
    pub confidence: f32,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AnchorSettings {
    pub style: LayerStyle,
    pub arcs: bool,
    pub boxes: bool,
    pub crosshairs: bool,
    pub count: usize,
    pub size: f32,
    pub weight: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ChainSettings {
    pub style: LayerStyle,
    /// Clamped to 3..=15.
    pub count: u32,
    /// Degrees, 0 = rightwards, positive = downwards.
    pub angle: f32,
    pub base_radius: f32,
    /// Radius of each circle relative to the previous one.
    pub ratio: f32,
    pub intersections: bool,
    pub weight: f32,
    /// Source-pixel centre; `None` uses the salient centre of the image.
    pub center: Option<Point>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LabelSettings {
    pub style: LayerStyle,
    pub count: usize,
    /// Font size in units.
    pub size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum GridKind {
    #[default]
    Measure,
    Editorial,
    Fragment,
    Data,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GridSettings {
    pub style: LayerStyle,
    pub kind: GridKind,
    /// Modules across the width, clamped to 1..=64.
    pub modules: u32,
    pub gutter: f32,
    /// 0..=1, fraction of the structure left empty.
    pub negative_space: f32,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum StudioMode {
    #[default]
    Isolines,
    Engraving,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StudioSettings {
    pub style: LayerStyle,
    pub mode: StudioMode,
    /// Isoline levels, clamped to 4..=32.
    pub levels: u32,
    /// Engraving streamline spacing.
    pub spacing: f32,
    /// Engraving streamline maximum length.
    pub length: f32,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MotionMode {
    #[default]
    Off,
    ContourFlow,
    Pulse,
    ScanSweep,
    Parallax,
    Assemble,
    Orbit,
    EdgeWave,
    GlitchSlice,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MotionSettings {
    pub mode: MotionMode,
    /// Cycles per unit of `time`.
    pub speed: f32,
    /// 0..=1
    pub amount: f32,
}

/// Audio band levels, each 0..=1. All zero leaves the picture untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioLevels {
    /// Scales node and anchor size.
    pub bass: f32,
    /// Scales link reach.
    pub mid: f32,
    /// Adds contour detail and thins/thickens engraving.
    pub high: f32,
    /// Momentary size kick on nodes and circle chain.
    pub beat: f32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GeomSettings {
    pub seed: u64,
    pub analysis: AnalysisSettings,
    pub nodes: NodeSettings,
    pub links: LinkSettings,
    pub anchors: AnchorSettings,
    pub chain: ChainSettings,
    pub labels: LabelSettings,
    pub grid: GridSettings,
    pub studio: StudioSettings,
    pub motion: MotionSettings,
}

impl Default for GeomSettings {
    fn default() -> Self {
        Self {
            seed: 1,
            analysis: AnalysisSettings {
                max_edge: 960,
                blur: 1,
                edge_threshold: 0.12,
                node_density: 0.5,
                max_points: 3000,
                min_spacing: 14.0,
            },
            nodes: NodeSettings {
                style: LayerStyle::on(1.0),
                shape: NodeShape::Circle,
                min_size: 3.0,
                max_size: 14.0,
                hierarchy: 0.6,
                variation: 0.3,
                point_radius: 1.2,
                stroke: 1.0,
            },
            links: LinkSettings {
                style: LayerStyle::on(0.6),
                mode: LinkMode::Proximity,
                max_distance: 45.0,
                confidence: 0.1,
                weight: 0.8,
            },
            anchors: AnchorSettings {
                style: LayerStyle::off(0.9),
                arcs: true,
                boxes: true,
                crosshairs: true,
                count: 6,
                size: 45.0,
                weight: 1.2,
            },
            chain: ChainSettings {
                style: LayerStyle::off(0.8),
                count: 7,
                angle: -20.0,
                base_radius: 45.0,
                ratio: 1.15,
                intersections: true,
                weight: 1.2,
                center: None,
            },
            labels: LabelSettings {
                style: LayerStyle::off(0.9),
                count: 24,
                size: 11.0,
            },
            grid: GridSettings {
                style: LayerStyle::off(0.5),
                kind: GridKind::Measure,
                modules: 12,
                gutter: 8.0,
                negative_space: 0.3,
                weight: 0.8,
            },
            studio: StudioSettings {
                style: LayerStyle::off(0.7),
                mode: StudioMode::Isolines,
                levels: 10,
                spacing: 12.0,
                length: 90.0,
                weight: 0.9,
            },
            motion: MotionSettings {
                mode: MotionMode::Off,
                speed: 0.25,
                amount: 0.5,
            },
        }
    }
}
