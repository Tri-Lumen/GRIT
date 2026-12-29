use std::collections::BTreeMap;

use grit_doc::Document;
use serde_json::{json, Value as Json};

use crate::param::{self, Part};
use crate::timeline::Channels;
use crate::{Binding, Signals, Source, Timeline, Value, MAX_BINDINGS, MAX_TRACKS};

/// [`apply`] with memory, so audio and control bindings can be smoothed.
#[derive(Clone, Debug, Default)]
pub struct Animator {
    /// Smoothed level of each binding, with the path it belonged to.
    levels: Vec<Option<(String, f32)>>,
    last: Option<f32>,
}

impl Animator {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Call once per frame. Going back in time restarts the smoothing, except
    /// across the end of a looping timeline.
    pub fn apply(&mut self, doc: &Document, timeline: &Timeline, time: f32, signals: &Signals) -> Document {
        let time = if time.is_finite() { time } else { 0.0 };
        let elapsed = self.last.and_then(|last| {
            let dt = time - last;
            if dt >= 0.0 {
                Some(dt)
            } else {
                // a host that wraps its clock at the loop point
                let wrapped = dt + timeline.length();
                (timeline.looping != crate::LoopMode::Once && (0.0..0.5).contains(&wrapped)).then_some(wrapped)
            }
        });
        self.last = Some(time);
        self.levels.resize(timeline.bindings.len().min(MAX_BINDINGS), None);
        let levels = &mut self.levels;
        run(doc, timeline, time, signals, |i, b, raw| {
            if matches!(b.source, Source::Lfo(_)) || b.smoothing.is_nan() || b.smoothing <= 0.0 {
                levels[i] = None;
                return raw;
            }
            let value = match (&levels[i], elapsed) {
                (Some((path, old)), Some(dt)) if *path == b.path => old + (raw - old) * (1.0 - (-dt / b.smoothing).exp()),
                _ => raw,
            };
            levels[i] = Some((b.path.clone(), value));
            value
        })
    }
}

/// `doc` as it looks `time` seconds in. Paths that match nothing are ignored.
pub fn apply(doc: &Document, timeline: &Timeline, time: f32, signals: &Signals) -> Document {
    let time = if time.is_finite() { time } else { 0.0 };
    run(doc, timeline, time, signals, |_, _, raw| raw)
}

#[derive(Default)]
struct Ops<'a> {
    keyed: Option<Channels>,
    bound: Vec<(&'a Binding, f64)>,
}

fn run(
    doc: &Document,
    timeline: &Timeline,
    time: f32,
    signals: &Signals,
    mut smooth: impl FnMut(usize, &Binding, f32) -> f32,
) -> Document {
    let local = timeline.local_time(time);
    let length = timeline.length();
    // grouped so that each part of a layer is converted only once
    let mut parts: BTreeMap<(usize, Part), BTreeMap<&str, Ops>> = BTreeMap::new();
    for track in timeline.tracks.iter().take(MAX_TRACKS).filter(|t| t.enabled) {
        let Some((layer, part, _)) = param::split(&track.path) else { continue };
        let Some(value) = track.sample(local, timeline.looping, length) else { continue };
        parts.entry((layer, part)).or_default().entry(&track.path).or_default().keyed = Some(value);
    }
    for (i, b) in timeline.bindings.iter().take(MAX_BINDINGS).enumerate() {
        if !b.enabled {
            continue;
        }
        let Some((layer, part, _)) = param::split(&b.path) else { continue };
        let level = smooth(i, b, b.level(time, timeline, signals));
        let finite = |v: f32| if v.is_finite() { f64::from(v) } else { 0.0 };
        let delta = finite(b.offset) + finite(b.amount) * finite(level);
        parts.entry((layer, part)).or_default().entry(&b.path).or_default().bound.push((b, delta));
    }

    let mut out = doc.clone();
    for ((index, part), paths) in parts {
        let Some(layer) = out.layers.get_mut(index) else { continue };
        let Some(mut json) = param::read(layer, part) else { continue };
        let mut changed = false;
        for (path, ops) in paths {
            let Some((_, _, inner)) = param::split(path) else { continue };
            let Some(node) = param::lookup(&mut json, inner) else { continue };
            let key = param::field(path, "");
            let Some(current) = param::value_of(key, node) else { continue };
            if let Some(new) = resolve(path, current, &ops) {
                changed |= store(node, current, new);
            }
        }
        if changed {
            param::write(layer, part, json);
        }
    }
    out
}

/// The animated value, of the same type as `current`.
fn resolve(path: &str, current: Value, ops: &Ops) -> Option<Value> {
    Some(match current {
        Value::Colour(c) => {
            let mut c = match ops.keyed {
                Some(Channels::Colour(k)) => k,
                _ => c.map(f64::from),
            };
            for (b, delta) in &ops.bound {
                let t = delta.clamp(0.0, 1.0);
                for (v, to) in c.iter_mut().zip(b.colour) {
                    *v += (f64::from(to) - *v) * t;
                }
            }
            Value::Colour(c.map(|v| v.round().clamp(0.0, 255.0) as u8))
        }
        Value::Bool(on) => {
            let mut v = match ops.keyed {
                Some(Channels::Scalar(k)) => k,
                _ => f64::from(u8::from(on)),
            };
            v += ops.bound.iter().map(|(_, d)| d).sum::<f64>();
            Value::Bool(v >= 0.5)
        }
        Value::Number(n) => {
            let keyed = match ops.keyed {
                Some(Channels::Scalar(k)) => Some(k),
                _ => None,
            };
            if keyed.is_none() && ops.bound.is_empty() {
                return None;
            }
            let (lo, hi) = param::range(path, n);
            let mut v = keyed.unwrap_or(n);
            for (b, delta) in &ops.bound {
                v += delta;
                if let Some(min) = b.min.filter(|m| m.is_finite()) {
                    v = v.max(f64::from(min));
                }
                if let Some(max) = b.max.filter(|m| m.is_finite()) {
                    v = v.min(f64::from(max));
                }
            }
            if !v.is_finite() {
                return None;
            }
            Value::Number(v.clamp(lo, hi))
        }
    })
}

/// Writes `new` in the JSON form the node already has.
fn store(node: &mut Json, old: Value, new: Value) -> bool {
    if old == new {
        return false;
    }
    *node = match new {
        Value::Bool(b) => Json::Bool(b),
        // whole-number fields only read back from whole numbers
        Value::Number(v) if node.is_u64() || node.is_i64() => json!(v.round() as i64),
        Value::Number(v) => json!(v),
        Value::Colour(c) => match node {
            Json::String(_) => json!(format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])),
            Json::Array(a) => json!(&c[..a.len().min(4)]),
            _ => return false,
        },
    };
    true
}
