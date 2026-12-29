//! Documents as JSON. Settings missing from a file take their defaults, so
//! documents saved by an older version still open, and numbers are bounded so a
//! damaged or hostile file cannot ask for an enormous render.

use crate::{Document, Kind, Layer, Shape};
use serde_json::{json, Map, Value};

const VERSION: u64 = 1;
const MAX_LAYERS: usize = 32;
const MAX_STROKE_POINTS: usize = 20_000;

pub fn to_json(doc: &Document) -> String {
    let body = serde_json::to_value(doc).expect("documents have only string keys");
    let mut out = json!({ "grit": VERSION });
    out.as_object_mut().expect("an object").extend(body.as_object().expect("a struct").clone());
    serde_json::to_string_pretty(&out).expect("valid")
}

/// Values from `over` replace those in `base`; objects are merged key by key.
/// `null` keeps the default, which is also how a non-finite number is written.
fn merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(slot) => merge(slot, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (_, Value::Null) => {}
        (b, o) => *b = o.clone(),
    }
}

fn layer(value: &Value) -> Result<Layer, String> {
    let kinds: Map<String, Value> = value.get("kind").and_then(Value::as_object).cloned().ok_or("a layer has no kind")?;
    let (tag, settings) = kinds.iter().next().ok_or("a layer has no kind")?;
    let default = Kind::all()
        .into_iter()
        .map(|k| serde_json::to_value(k).expect("serializable"))
        .find(|k| k.get(tag).is_some())
        .ok_or_else(|| format!("unknown layer kind {tag:?}: was this saved by a newer version?"))?;
    let kind_name = serde_json::from_value::<Kind>(default.clone()).map_err(|e| e.to_string())?;
    let mut base = serde_json::to_value(Layer::new(kind_name)).map_err(|e| e.to_string())?;
    // the kind is an enum, so merge inside the matching variant
    let mut kind = default;
    match (kind.get_mut(tag), settings) {
        // ASCII holds a pair: dither settings and text settings
        (Some(Value::Array(a)), Value::Array(b)) => a.iter_mut().zip(b).for_each(|(a, b)| merge(a, b)),
        (Some(a), b) => merge(a, b),
        (None, _) => {}
    }
    let mut rest = value.clone();
    if let Some(o) = rest.as_object_mut() {
        o.remove("kind");
    }
    merge(&mut base, &rest);
    base["kind"] = kind;
    let mut layer: Layer = serde_json::from_value(base).map_err(|e| format!("damaged layer: {e}"))?;
    bound(&mut layer);
    Ok(layer)
}

fn bound(layer: &mut Layer) {
    layer.opacity = layer.opacity.clamp(0.0, 1.0);
    layer.mask.parts.truncate(32);
    for part in &mut layer.mask.parts {
        if let Shape::Brush { strokes } = &mut part.shape {
            strokes.truncate(2000);
            for s in strokes {
                s.points.truncate(MAX_STROKE_POINTS);
                s.radius = s.radius.clamp(0.0, 1.0);
            }
        }
    }
    let settings = |s: &mut grit_core::Settings| {
        s.cols = s.cols.clamp(1.0, 4096.0);
        s.cell = s.cell.clamp(1.0, 64.0);
        s.imgpx = s.imgpx.clamp(1.0, 256.0);
        s.imgres = s.imgres.min(8192);
        s.levels = s.levels.clamp(2.0, 256.0);
        s.ncol = s.ncol.clamp(2.0, 256.0);
        for e in grit_core::Effect::ALL {
            let v = s.effect_amount_mut(*e);
            *v = v.clamp(0.0, e.max());
        }
    };
    match &mut layer.kind {
        Kind::Dither(s) => settings(s),
        Kind::Ascii(s, a) => {
            settings(s);
            a.cols = a.cols.clamp(1.0, 800.0);
            a.fsize = a.fsize.clamp(2.0, 64.0);
            a.lh = a.lh.clamp(0.5, 3.0);
            a.scale = a.scale.clamp(1, 8);
        }
        Kind::Geometry(g) => {
            g.analysis.max_edge = g.analysis.max_edge.clamp(16, 2048);
            g.analysis.max_points = g.analysis.max_points.min(10_000);
            g.analysis.blur = g.analysis.blur.min(32);
            g.analysis.min_spacing = g.analysis.min_spacing.max(2.0);
            g.anchors.count = g.anchors.count.min(200);
            g.chain.count = g.chain.count.min(100);
            g.labels.count = g.labels.count.min(1000);
            g.grid.modules = g.grid.modules.clamp(1, 200);
            g.studio.levels = g.studio.levels.min(64);
            g.studio.spacing = g.studio.spacing.max(2.0);
        }
        Kind::Print(fx) => {
            fx.memory.pitch = fx.memory.pitch.clamp(2, 256);
            fx.memory.windows = fx.memory.windows.min(64);
        }
        Kind::Detect(d) => d.width = d.width.clamp(0.0, 64.0),
        Kind::Separation(s) => {
            s.inks.truncate(grit_print::MAX_INKS);
            s.offsets.truncate(grit_print::MAX_INKS);
        }
        Kind::Plot(p) => p.inks.truncate(grit_print::MAX_INKS),
        Kind::Adjust(_) => {}
    }
}

pub fn from_json(text: &str) -> Result<Document, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("not a GRIT document: {e}"))?;
    match value.get("grit").and_then(Value::as_u64) {
        Some(1..=VERSION) => {}
        Some(v) => return Err(format!("this document is version {v}; update GRIT to open it")),
        None => return Err("not a GRIT document".into()),
    }
    let layers = value.get("layers").and_then(Value::as_array).ok_or("the document has no layers list")?;
    if layers.len() > MAX_LAYERS {
        return Err(format!("too many layers ({})", layers.len()));
    }
    Ok(Document { layers: layers.iter().map(layer).collect::<Result<_, _>>()? })
}
