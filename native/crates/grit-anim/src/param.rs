//! Which fields of a document can be animated, under what names and ranges.

use grit_core::Effect;
use grit_doc::{Document, Layer, Shape as MaskShape};
use serde_json::Value as Json;

use crate::Value;

/// One animatable parameter.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub path: String,
    pub label: String,
    /// What the document holds now.
    pub value: Value,
    pub min: f64,
    pub max: f64,
}

/// A part of a layer that is serialized, edited and read back as one piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Visible,
    Opacity,
    Invert,
    Kind,
    Mask(usize),
}

/// `(layer, part, path inside the part)`.
pub(crate) fn split(path: &str) -> Option<(usize, Part, &str)> {
    let (layer, rest) = path.strip_prefix("layers.")?.split_once('.')?;
    let layer = layer.parse().ok()?;
    Some(match rest {
        "visible" => (layer, Part::Visible, ""),
        "opacity" => (layer, Part::Opacity, ""),
        "mask.invert" => (layer, Part::Invert, ""),
        _ => match rest.strip_prefix("kind.") {
            Some(inner) => (layer, Part::Kind, inner),
            None => {
                let (index, inner) = rest.strip_prefix("mask.parts.")?.split_once(".shape.")?;
                (layer, Part::Mask(index.parse().ok()?), inner)
            }
        },
    })
}

pub(crate) fn read(layer: &Layer, part: Part) -> Option<Json> {
    match part {
        Part::Visible => serde_json::to_value(layer.visible),
        Part::Opacity => serde_json::to_value(layer.opacity),
        Part::Invert => serde_json::to_value(layer.mask.invert),
        Part::Kind => serde_json::to_value(&layer.kind),
        // brush strokes can be huge and hold nothing that is listed
        Part::Mask(i) => match &layer.mask.parts.get(i)?.shape {
            MaskShape::Brush { .. } => return None,
            shape => serde_json::to_value(shape),
        },
    }
    .ok()
}

/// Leaves the layer alone if the edited value no longer fits.
pub(crate) fn write(layer: &mut Layer, part: Part, value: Json) {
    fn put<T: serde::de::DeserializeOwned>(slot: &mut T, value: Json) {
        if let Ok(v) = serde_json::from_value(value) {
            *slot = v;
        }
    }
    match part {
        Part::Visible => put(&mut layer.visible, value),
        Part::Opacity => put(&mut layer.opacity, value),
        Part::Invert => put(&mut layer.mask.invert, value),
        Part::Kind => put(&mut layer.kind, value),
        Part::Mask(i) => {
            if let Some(p) = layer.mask.parts.get_mut(i) {
                put(&mut p.shape, value);
            }
        }
    }
}

pub(crate) fn lookup<'a>(mut value: &'a mut Json, path: &str) -> Option<&'a mut Json> {
    if path.is_empty() {
        return Some(value);
    }
    for seg in path.split('.') {
        value = match value {
            Json::Object(o) => o.get_mut(seg)?,
            Json::Array(a) => a.get_mut(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(value)
}

fn hex(s: &str) -> Option<[u8; 4]> {
    let s = s.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

/// The animatable value a JSON node holds under field `key`, if any.
pub(crate) fn value_of(key: &str, node: &Json) -> Option<Value> {
    match node {
        Json::Bool(b) => Some(Value::Bool(*b)),
        Json::Number(n) => n.as_f64().map(Value::Number),
        Json::String(s) if matches!(key, "afg" | "abg") => hex(s).map(Value::Colour),
        Json::Array(a) if matches!(key, "c0" | "c1" | "color" | "rgb" | "ink" | "paper" | "accent") => {
            if !(3..=4).contains(&a.len()) {
                return None;
            }
            let mut c = [255u8; 4];
            for (slot, v) in c.iter_mut().zip(a) {
                *slot = u8::try_from(v.as_u64()?).ok()?;
            }
            Some(Value::Colour(c))
        }
        _ => None,
    }
}

/// The field name of a path: its last segment that is not an array index.
pub(crate) fn field<'a>(path: &'a str, fallback: &'a str) -> &'a str {
    path.rsplit('.').find(|s| s.parse::<usize>().is_err()).unwrap_or(fallback)
}

/// Range of a number, from its full document path and current value. Fields
/// with no entry get a modest range around their value.
pub(crate) fn range(path: &str, current: f64) -> (f64, f64) {
    let key = field(path, "");
    let has = |s: &str| path.contains(s);
    if let Some(e) = key.strip_prefix("fx").and_then(Effect::from_key) {
        return (0.0, e.max());
    }
    // curve points and mask coordinates are fractions
    if ["master", "r", "g", "b", "from", "to", "center"].contains(&key) && (has(".kind.Adjust.") || has(".mask.")) {
        return (0.0, 1.0);
    }
    match key {
        "opacity" => (0.0, 1.0),
        // scanline strength and grain amount, unlike dither strength
        "strength" | "amount" if has(".Print.") => (0.0, 1.0),
        "black" => (0.0, 254.0),
        "white" => (1.0, 255.0),
        "out_black" | "out_white" => (0.0, 255.0),
        "gamma" if has(".levels.") => (0.2, 5.0),
        "gamma" => (0.2, 3.0),
        "bright" | "contrast" | "bias" | "choff" => (-100.0, 100.0),
        "sat" => (0.0, 200.0),
        "noise" | "strength" | "tvamt" | "ucr" | "edgeamt" => (0.0, 100.0),
        "fxseed" => (1.0, 99.0),
        "cols" if has(".Ascii.1.") => (20.0, 400.0),
        "cols" => (16.0, 1200.0),
        "cell" if has(".Halftone.") => (2.0, 64.0),
        "cell" => (1.0, 16.0),
        "spread" => (0.0, 3.0),
        "htangle" => (0.0, 90.0),
        "htfreq" => (2.0, 24.0),
        "htink" => (50.0, 200.0),
        "htgain" => (-50.0, 50.0),
        "levels" if has(".Geometry.") => (4.0, 32.0),
        "levels" => (2.0, 16.0),
        "depth" => (0.0, 8.0),
        "ncol" => (2.0, 32.0),
        "imgres" => (0.0, 4096.0),
        "imgpx" => (1.0, 32.0),
        "cdepth" => (0.0, 64.0),
        "fsize" => (4.0, 32.0),
        "lh" => (0.6, 1.6),
        "scale" => (1.0, 4.0),
        "seed" => (0.0, 999.0),
        "ink_economy" => (0.0, 1.0),
        "registration" => (0.0, 32.0),
        "offsets" => (-64.0, 64.0),
        "width_mm" => (20.0, 1000.0),
        "margin_mm" => (0.0, 50.0),
        "pen_mm" => (0.05, 2.0),
        "spacing_mm" => (0.2, 5.0),
        "angle_deg" => (-180.0, 180.0),
        "contour_levels" => (1.0, 32.0),
        "hybrid_mix" | "cut" | "feedback" | "entropy" | "density" | "threshold" | "backdrop_blur" | "detail"
        | "node_density" | "edge_threshold" | "hierarchy" | "variation" | "negative_space" => (0.0, 1.0),
        "amount" => (0.0, 1.0),
        "length" if has(".curtain.") => (0.0, 1.0),
        "length" => (10.0, 250.0),
        "spacing" if has(".scanlines.") => (2.0, 32.0),
        "spacing" => (4.0, 40.0),
        "speed" if has(".scanlines.") => (-200.0, 200.0),
        "speed" => (0.0, 2.0),
        "pitch" => (3.0, 48.0),
        "windows" => (0.0, 10.0),
        "width" if has(".Detect.") => (0.0, 12.0),
        "width" if has(".focus.") => (0.0, 8192.0),
        "width" => (0.1, 0.7),
        "height" | "x" | "y" => (0.0, 8192.0),
        "max_edge" => (64.0, 2048.0),
        "blur" => (0.0, 16.0),
        "max_points" => (0.0, 10_000.0),
        "min_spacing" => (4.0, 60.0),
        "min_size" => (1.0, 40.0),
        "max_size" => (1.0, 80.0),
        "point_radius" => (0.0, 6.0),
        "stroke" => (0.0, 4.0),
        "max_distance" => (10.0, 200.0),
        "confidence" => (0.0, 0.7),
        "weight" => (0.2, 4.0),
        "count" if has(".chain.") => (3.0, 15.0),
        "count" if has(".labels.") => (1.0, 100.0),
        "count" => (1.0, 40.0),
        "size" if has(".labels.") => (6.0, 30.0),
        "size" => (10.0, 150.0),
        "angle" => (-180.0, 180.0),
        "base_radius" => (10.0, 250.0),
        "ratio" => (0.55, 1.8),
        "modules" => (4.0, 28.0),
        "gutter" => (0.0, 20.0),
        "radius" => (0.01, 1.0),
        "feather" => (0.0, 1.0),
        "low" | "high" | "tolerance" => (0.0, 1.0),
        "softness" => (0.0, 0.5),
        _ => {
            let v = if current.is_finite() { current.clamp(-5000.0, 5000.0) } else { 0.0 };
            ((2.0 * v).min(0.0), (2.0 * v).max(1.0))
        }
    }
}

/// Fields that look numeric but are not for animating.
fn skipped(key: &str) -> bool {
    matches!(key, "frame" | "extracted" | "fxorder")
}

fn title(key: &str) -> String {
    if let Some(e) = key.strip_prefix("fx").and_then(Effect::from_key) {
        return e.name().into();
    }
    let known = match key {
        "bright" => "Brightness",
        "sat" => "Saturation",
        "noise" => "Grain",
        "fxseed" => "Seed",
        "cols" => "Columns",
        "cell" => "Cell size",
        "serp" => "Serpentine",
        "htshape" => "Dot shape",
        "htangle" => "Screen angle",
        "htfreq" => "Screen frequency",
        "htink" => "Screen ink",
        "htgain" => "Dot gain",
        "cmyk" => "CMYK",
        "ucr" => "Under-colour removal",
        "ncol" => "Colour count",
        "c0" => "Ink colour",
        "c1" => "Paper colour",
        "color" => "Colour",
        "rgb" => "Key colour",
        "mono" => "Monochrome",
        "tvamt" => "Time variation",
        "imgres" => "Working size",
        "imgpx" => "Pixel size",
        "rampinv" => "Invert ramp",
        "cdepth" => "Ramp depth",
        "choff" => "Ramp offset",
        "fsize" => "Font size",
        "lh" => "Line height",
        "afg" => "Text colour",
        "abg" => "Background colour",
        "atrans" => "Transparent background",
        "edges" => "Edge glyphs",
        "edgeamt" => "Edge sensitivity",
        _ => "",
    };
    if !known.is_empty() {
        return known.into();
    }
    let spaced = key.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// A readable name for the path inside a part.
fn describe(inner: &str) -> String {
    let segs: Vec<&str> = inner.split('.').collect();
    let mut words = Vec::new();
    let mut i = 0;
    while i < segs.len() {
        let s = segs[i];
        // skip the variant tag and the index into the ASCII pair
        if i == 0 && s.starts_with(char::is_uppercase) {
            i += if s == "Ascii" { 2 } else { 1 };
            continue;
        }
        match (s, segs.get(i + 1).and_then(|n| n.parse::<usize>().ok()), segs.get(i + 2)) {
            // curve point
            ("master" | "r" | "g" | "b", Some(point), Some(axis)) => {
                let curve = if s == "master" { "Master".into() } else { s.to_uppercase() };
                let axis = if *axis == "0" { "input" } else { "output" };
                words.push(format!("{curve} curve point {} {axis}", point + 1));
                break;
            }
            ("from" | "to" | "center", Some(axis), _) => {
                words.push(format!("{} {}", title(s), if axis == 0 { "x" } else { "y" }));
                break;
            }
            ("offsets", Some(ink), Some(axis)) => {
                words.push(format!("Offset {} {}", ink + 1, if *axis == "0" { "x" } else { "y" }));
                break;
            }
            _ => words.push(s.parse::<usize>().map_or_else(|_| title(s), |n| (n + 1).to_string())),
        }
        i += 1;
    }
    words.join(" / ")
}

/// Every parameter of `doc` that a track or binding can address, bottom layer
/// first.
pub fn parameters(doc: &Document) -> Vec<Param> {
    let mut out = Vec::new();
    for (i, layer) in doc.layers.iter().enumerate() {
        let name = format!("{} {}", i + 1, layer.name);
        let parts = [Part::Visible, Part::Opacity, Part::Kind, Part::Invert]
            .into_iter()
            .chain((0..layer.mask.parts.len()).map(Part::Mask));
        for part in parts {
            let Some(json) = read(layer, part) else { continue };
            let (path, label) = match part {
                Part::Visible => (format!("layers.{i}.visible"), format!("{name}: Visible")),
                Part::Opacity => (format!("layers.{i}.opacity"), format!("{name}: Opacity")),
                Part::Invert => (format!("layers.{i}.mask.invert"), format!("{name}: Invert mask")),
                Part::Kind => (format!("layers.{i}.kind"), format!("{name}:")),
                Part::Mask(j) => (
                    format!("layers.{i}.mask.parts.{j}.shape"),
                    format!("{name}: {} mask {}:", layer.mask.parts[j].shape.name(), j + 1),
                ),
            };
            walk(&json, path, "", &label, &mut out);
        }
    }
    out
}

fn walk(node: &Json, path: String, inner: &str, label: &str, out: &mut Vec<Param>) {
    let key = field(&path, "");
    if let Some(value) = value_of(key, node) {
        let (min, max) = match value {
            Value::Bool(_) => (0.0, 1.0),
            Value::Colour(_) => (0.0, 255.0),
            Value::Number(v) => range(&path, v),
        };
        let what = describe(inner);
        let label = if what.is_empty() { label.to_string() } else { format!("{label} {what}") };
        out.push(Param { path, label, value, min, max });
        return;
    }
    let mut child = |k: &str, v: &Json| {
        if !skipped(k) {
            let inner = if inner.is_empty() { k.to_string() } else { format!("{inner}.{k}") };
            walk(v, format!("{path}.{k}"), &inner, label, out);
        }
    };
    match node {
        Json::Object(o) => o.iter().for_each(|(k, v)| child(k, v)),
        Json::Array(a) => a.iter().enumerate().for_each(|(i, v)| child(&i.to_string(), v)),
        _ => {}
    }
}
