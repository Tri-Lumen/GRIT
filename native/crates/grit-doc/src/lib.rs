//! A picture as a stack of layers. Each layer processes everything beneath it
//! and is mixed back in through its mask, opacity and blend mode.
//!
//! The canvas starts at the source size. The first dither or ASCII layer sets
//! the size from there up (grid × cell), so its cells are never resampled.

mod mask;

pub use mask::{Combine, Mask, Part, Shape, Stroke};

use grit_ascii::AsciiSettings;
use grit_core::{Mode, Settings};
use grit_detect::{Detector, Wanted};
use grit_fx::FxSettings;
use grit_geom::{Analysis, AnalysisSettings, AudioLevels, GeomSettings};
use grit_tone::Tone;
use grit_types::{BlendMode, Image};

const MAX_EDGE: u32 = 8192;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// Levels and curves.
    Adjust(Tone),
    /// Dithering, or plain image adjustments when `mode` is `Image`.
    Dither(Settings),
    Ascii(Settings, AsciiSettings),
    /// Source treatment and print effects.
    Print(FxSettings),
    Geometry(GeomSettings),
}

impl Kind {
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Adjust(_) => "Levels + curves",
            Kind::Dither(s) if s.mode == Mode::Image => "Image",
            Kind::Dither(_) => "Dither",
            Kind::Ascii(..) => "ASCII",
            Kind::Print(_) => "Print effects",
            Kind::Geometry(_) => "Geometry",
        }
    }

    /// One of each, with starting values.
    pub fn all() -> [Kind; 5] {
        [
            Kind::Adjust(Tone::default()),
            Kind::Dither(Settings::default()),
            Kind::Ascii(Settings::default(), AsciiSettings::default()),
            Kind::Print(FxSettings::default()),
            Kind::Geometry(GeomSettings::default()),
        ]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: BlendMode,
    pub mask: Mask,
    pub kind: Kind,
}

impl Layer {
    pub fn new(kind: Kind) -> Self {
        Self {
            name: kind.name().into(),
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            mask: Mask::default(),
            kind,
        }
    }
}

/// Bottom layer first.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub layers: Vec<Layer>,
}

impl Default for Document {
    fn default() -> Self {
        Self { layers: vec![Layer::new(Kind::Dither(Settings::default()))] }
    }
}

impl Document {
    pub fn has_cells(&self) -> bool {
        self.layers.iter().any(|l| l.visible && matches!(&l.kind, Kind::Dither(s) if s.mode == Mode::Dither))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Frame {
    pub time: f32,
    pub audio: AudioLevels,
    /// Clip frame number; `None` for stills.
    pub number: Option<u32>,
}

#[derive(PartialEq)]
struct Key {
    source: u64,
    layer: usize,
    size: (u32, u32),
    seed: u64,
    analysis: AnalysisSettings,
}

/// Keeps what is expensive and does not change from frame to frame.
pub struct Renderer {
    pub use_gpu: bool,
    /// Whether any dither pass of the last render ran on the GPU.
    pub used_gpu: bool,
    /// Why the last render could not do something it was asked to.
    pub warning: Option<String>,
    gpu: Option<Option<grit_gpu::Gpu>>,
    geometry: Vec<(Key, Analysis)>,
    detector: Option<Detector>,
    subject: Option<(u64, (u32, u32), Vec<u8>)>,
}

impl Default for Renderer {
    fn default() -> Self {
        Self { use_gpu: true, used_gpu: false, warning: None, gpu: None, geometry: Vec::new(), detector: None, subject: None }
    }
}

/// A finished render, plus the weights of one layer's mask if asked for.
pub struct Output {
    pub image: Image,
    pub mask: Option<Vec<f32>>,
}

/// Copies `src` to `w` × `h`, cropping or repeating the last row and column.
fn crop_or_extend(src: &Image, w: u32, h: u32) -> Image {
    let mut out = Image::new(w, h);
    if src.width == 0 || src.height == 0 {
        return out;
    }
    for y in 0..h {
        let from = src.idx(0, y.min(src.height - 1));
        let to = out.idx(0, y);
        let n = w.min(src.width) as usize * 4;
        out.data[to..to + n].copy_from_slice(&src.data[from..from + n]);
        for x in src.width..w {
            let p = src.get(src.width - 1, y.min(src.height - 1));
            out.put(x, y, p);
        }
    }
    out
}

impl Renderer {
    fn dither_small(&mut self, input: &Image, s: &Settings) -> Image {
        if self.use_gpu {
            // a software adapter is slower than the CPU path, so it is not used
            let gpu = self.gpu.get_or_insert_with(|| grit_gpu::Gpu::new().filter(|g| !g.is_software()));
            if let Some(out) = gpu.as_ref().and_then(|g| g.process(input, s)) {
                self.used_gpu = true;
                return out;
            }
        }
        grit_core::process(input, s)
    }

    fn subject(&mut self, source: &Image, source_id: u64, size: (u32, u32)) -> Option<Vec<u8>> {
        if let Some((id, at, m)) = &self.subject {
            if (*id, *at) == (source_id, size) {
                return Some(m.clone());
            }
        }
        if self.detector.is_none() {
            match Detector::new() {
                Ok(d) => self.detector = Some(d),
                Err(e) => {
                    self.warning = Some(format!("Subject detection is unavailable: {e}"));
                    return None;
                }
            }
        }
        let sized = grit_core::resize(source, size.0, size.1);
        let wanted = Wanted { faces: false, mesh: false, segmentation: true, pose: false, objects: false };
        match self.detector.as_ref()?.detect(&sized, wanted) {
            Ok(found) => {
                let mask = found.mask?;
                self.subject = Some((source_id, size, mask.clone()));
                Some(mask)
            }
            Err(e) => {
                self.warning = Some(format!("Subject detection failed: {e}"));
                None
            }
        }
    }

    /// `source_id` must change whenever `source` does. `show_mask` asks for the
    /// weights of that layer's mask at canvas size.
    pub fn render(&mut self, source: &Image, source_id: u64, doc: &Document, frame: Frame, show_mask: Option<usize>) -> Output {
        self.used_gpu = false;
        self.warning = None;
        let mut canvas = source.clone();
        // the untouched source at canvas size, for masks and geometry analysis
        let mut sized: Option<Image> = None;
        let mut sized_canvas = false;
        let mut shown = None;
        for (index, layer) in doc.layers.iter().enumerate() {
            let wanted = show_mask == Some(index);
            if !layer.visible && !wanted {
                continue;
            }
            let establishes = !sized_canvas && matches!(&layer.kind, Kind::Ascii(..) | Kind::Dither(Settings { mode: Mode::Dither, .. }));
            let processed = layer.visible.then(|| match &layer.kind {
                Kind::Adjust(tone) => {
                    let mut out = canvas.clone();
                    tone.apply(&mut out);
                    out
                }
                Kind::Dither(settings) => {
                    let mut s = settings.clone();
                    s.frame = frame.number;
                    let longest = canvas.width.max(canvas.height);
                    if s.mode == Mode::Image {
                        let small = self.dither_small(&canvas, &s);
                        let cell = (s.imgpx.max(1.0) as u32).min((MAX_EDGE / small.width.max(small.height).max(1)).max(1));
                        let up = grit_core::upscale_nearest(&small, cell);
                        grit_core::resize(&up, canvas.width, canvas.height)
                    } else if establishes {
                        let small = self.dither_small(&canvas, &s);
                        let max = MAX_EDGE / small.width.max(small.height).max(1);
                        grit_core::upscale_nearest(&small, (s.cell.max(1.0) as u32).min(max.max(1)))
                    } else {
                        // the canvas is fixed: a whole cell size, then trim the remainder
                        let cell = (s.cell.max(1.0) as u32).min(longest.max(1));
                        s.cols = f64::from((canvas.width / cell).max(1));
                        let small = self.dither_small(&canvas, &s);
                        crop_or_extend(&grit_core::upscale_nearest(&small, cell), canvas.width, canvas.height)
                    }
                }
                Kind::Ascii(settings, ascii) => {
                    let mut s = settings.clone();
                    s.frame = frame.number;
                    let out = grit_ascii::render(&canvas, &s, ascii).image;
                    if establishes {
                        out
                    } else {
                        grit_core::resize(&out, canvas.width, canvas.height)
                    }
                }
                Kind::Print(fx) => grit_fx::apply(&canvas, fx, frame.time),
                Kind::Geometry(geom) => {
                    let key = Key {
                        source: source_id,
                        layer: index,
                        size: (canvas.width, canvas.height),
                        seed: geom.seed,
                        analysis: geom.analysis.clone(),
                    };
                    if !self.geometry.iter().any(|(k, _)| *k == key) {
                        self.geometry.retain(|(k, _)| k.layer != index);
                        let at_size = grit_core::resize(source, canvas.width, canvas.height);
                        self.geometry.push((key, grit_geom::analyze(&at_size, geom)));
                    }
                    let analysis = &self.geometry.iter().find(|(k, _)| k.layer == index).expect("just added").1;
                    let drawn = grit_geom::layers(analysis, geom, frame.time, frame.audio);
                    grit_geom::composite(&canvas, &drawn, 1.0)
                }
            });
            let size = processed.as_ref().map_or((canvas.width, canvas.height), |p| (p.width, p.height));
            if size != (canvas.width, canvas.height) {
                canvas = grit_core::resize(&canvas, size.0, size.1);
            }
            if establishes && layer.visible {
                sized_canvas = true;
            }
            let plain = layer.opacity >= 1.0 && layer.blend == BlendMode::Normal && layer.mask.is_everywhere();
            if plain && !wanted {
                if let Some(p) = processed {
                    canvas = p;
                }
                continue;
            }
            if sized.as_ref().is_none_or(|s| (s.width, s.height) != size) {
                sized = Some(grit_core::resize(source, size.0, size.1));
            }
            let subject = if layer.mask.needs_subject() { self.subject(source, source_id, size) } else { None };
            let weights = layer.mask.rasterize(sized.as_ref().expect("filled above"), subject.as_deref());
            if let Some(mut top) = processed {
                for (p, &v) in top.data.as_chunks_mut::<4>().0.iter_mut().zip(&weights) {
                    p[3] = (f32::from(p[3]) * v).round() as u8;
                }
                grit_fx::blend(&mut canvas, &top, layer.blend, layer.opacity);
            }
            if wanted {
                shown = Some((weights, size));
            }
        }
        // a later layer may have changed the size since the mask was taken
        let mask = shown.and_then(|(w, size)| (size == (canvas.width, canvas.height)).then_some(w));
        Output { image: canvas, mask }
    }

    /// Vector output of the visible geometry layers, or `None` if there are none.
    pub fn svg(&mut self, source: &Image, doc: &Document, time: f32) -> Option<String> {
        let geom = doc.layers.iter().rev().find_map(|l| match &l.kind {
            Kind::Geometry(g) if l.visible => Some(g),
            _ => None,
        })?;
        let a = grit_geom::analyze(source, geom);
        let drawn = grit_geom::layers(&a, geom, time, AudioLevels::default());
        Some(grit_geom::to_svg(&drawn, source.width, source.height))
    }
}

#[cfg(test)]
mod tests;

/// The graphics adapter's name, and whether it is only software.
pub fn gpu_name() -> Option<(String, bool)> {
    let gpu = grit_gpu::Gpu::new()?;
    let name = gpu.adapter_info()?.name.clone();
    Some((name, gpu.is_software()))
}
