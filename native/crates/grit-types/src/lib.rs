//! Shared contract between the engine crates. Keep small and dependency-free.

/// Straight (non-premultiplied) RGBA8, row-major, no padding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, data: vec![0; width as usize * height as usize * 4] }
    }
    pub fn filled(width: u32, height: u32, rgba: [u8; 4]) -> Self {
        Self { width, height, data: rgba.repeat(width as usize * height as usize) }
    }
    #[inline]
    pub fn idx(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * 4
    }
    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [u8; 4] {
        let i = self.idx(x, y);
        [self.data[i], self.data[i + 1], self.data[i + 2], self.data[i + 3]]
    }
    #[inline]
    pub fn put(&mut self, x: u32, y: u32, rgba: [u8; 4]) {
        let i = self.idx(x, y);
        self.data[i..i + 4].copy_from_slice(&rgba);
    }
}

pub type Rgba = [u8; 4];
pub type Point = [f32; 2];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Screen,
    Multiply,
    Overlay,
    SoftLight,
    HardLight,
    ColorDodge,
    ColorBurn,
    Lighten,
    Darken,
    Difference,
    Exclusion,
    Luminosity,
}

impl BlendMode {
    pub const ALL: [BlendMode; 13] = [
        Self::Normal, Self::Screen, Self::Multiply, Self::Overlay, Self::SoftLight,
        Self::HardLight, Self::ColorDodge, Self::ColorBurn, Self::Lighten, Self::Darken,
        Self::Difference, Self::Exclusion, Self::Luminosity,
    ];
}

/// Vector primitive in source-pixel coordinates.
#[derive(Clone, Debug, PartialEq)]
pub enum Primitive {
    Line { a: Point, b: Point, width: f32, color: Rgba },
    Polyline { points: Vec<Point>, closed: bool, width: f32, color: Rgba },
    Polygon { points: Vec<Point>, fill: Rgba },
    /// `width == 0.0` means filled.
    Circle { center: Point, radius: f32, width: f32, color: Rgba },
    Text { pos: Point, size: f32, text: String, color: Rgba },
}

/// One composited layer of the geometry overlay, drawn in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: &'static str,
    pub blend: BlendMode,
    /// 0..=1
    pub opacity: f32,
    pub primitives: Vec<Primitive>,
}
