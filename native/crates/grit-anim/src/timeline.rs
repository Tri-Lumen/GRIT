use serde::{Deserialize, Serialize};

use crate::Binding;

pub const MAX_TRACKS: usize = 256;
/// Per track.
pub const MAX_KEYS: usize = 1000;
pub const MAX_BINDINGS: usize = 128;
pub(crate) const MAX_PATH: usize = 200;
const MAX_DURATION: f32 = 3600.0;
const MIN_DURATION: f32 = 0.01;

/// A parameter value. In JSON: `true`, `1.5` or `[r, g, b, a]`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Bool(bool),
    Number(f64),
    /// Alpha is ignored by parameters without it.
    Colour([u8; 4]),
}

impl Default for Value {
    fn default() -> Self {
        Value::Number(0.0)
    }
}

/// Shape of the segment from a key to the next one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Easing {
    Hold,
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// A curve through the neighbouring keys that never overshoots them.
    Smooth,
}

impl Easing {
    pub const ALL: [Easing; 6] = [Self::Hold, Self::Linear, Self::EaseIn, Self::EaseOut, Self::EaseInOut, Self::Smooth];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hold => "Hold",
            Self::Linear => "Linear",
            Self::EaseIn => "Ease in",
            Self::EaseOut => "Ease out",
            Self::EaseInOut => "Ease in/out",
            Self::Smooth => "Smooth",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Key {
    /// Seconds.
    pub time: f32,
    pub value: Value,
    pub easing: Easing,
}

/// Keys for one parameter, in any order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub path: String,
    pub enabled: bool,
    pub keys: Vec<Key>,
}

impl Default for Track {
    fn default() -> Self {
        Self { path: String::new(), enabled: true, keys: Vec::new() }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopMode {
    /// Holds the first and last frames outside the timeline.
    Once,
    #[default]
    Loop,
    /// Loops, and each track also eases from its last key back to its first.
    /// Keys at or after the duration are ignored.
    Seamless,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeline {
    /// Seconds.
    pub duration: f32,
    pub looping: LoopMode,
    pub tracks: Vec<Track>,
    /// The modulation matrix. Bindings on one parameter add up, on top of its
    /// track if it has one.
    pub bindings: Vec<Binding>,
}

impl Default for Timeline {
    fn default() -> Self {
        Self { duration: 5.0, looping: LoopMode::Loop, tracks: Vec::new(), bindings: Vec::new() }
    }
}

impl Timeline {
    /// The duration actually used: finite and within 0.01 s to 1 hour.
    pub fn length(&self) -> f32 {
        if self.duration.is_finite() {
            self.duration.clamp(MIN_DURATION, MAX_DURATION)
        } else {
            Self::default().duration
        }
    }

    /// Where `time` falls on the timeline.
    pub fn local_time(&self, time: f32) -> f32 {
        let time = if time.is_finite() { time } else { 0.0 };
        match self.looping {
            LoopMode::Once => time.clamp(0.0, self.length()),
            _ => time.rem_euclid(self.length()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.bindings.is_empty()
    }

    pub fn track(&self, path: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.path == path)
    }

    /// Adds a key, replacing one at (nearly) the same time, and keeps the
    /// track sorted. Returns `false` if a limit prevents it.
    pub fn set_key(&mut self, path: &str, key: Key) -> bool {
        if path.len() > MAX_PATH || !key.time.is_finite() {
            return false;
        }
        let index = match self.tracks.iter().position(|t| t.path == path) {
            Some(i) => i,
            None if self.tracks.len() < MAX_TRACKS => {
                self.tracks.push(Track { path: path.into(), ..Track::default() });
                self.tracks.len() - 1
            }
            None => return false,
        };
        let keys = &mut self.tracks[index].keys;
        if let Some(k) = keys.iter_mut().find(|k| (k.time - key.time).abs() < 1e-4) {
            *k = key;
        } else if keys.len() < MAX_KEYS {
            let at = keys.partition_point(|k| k.time <= key.time);
            keys.insert(at, key);
        } else {
            return false;
        }
        true
    }

    /// Follows layers that moved or were removed: `new_index(old)` is where the
    /// layer now is, or `None` to drop what addressed it.
    pub fn remap_layers(&mut self, new_index: impl Fn(usize) -> Option<usize>) {
        let remap = |path: &mut String| {
            let Some((index, rest)) = path.strip_prefix("layers.").and_then(|p| p.split_once('.')) else { return true };
            let Ok(index) = index.parse::<usize>() else { return true };
            match new_index(index) {
                Some(n) => {
                    *path = format!("layers.{n}.{rest}");
                    true
                }
                None => false,
            }
        };
        self.tracks.retain_mut(|t| remap(&mut t.path));
        self.bindings.retain_mut(|b| remap(&mut b.path));
    }

    /// Applies the limits and replaces non-finite numbers.
    pub fn sanitize(&mut self) {
        let finite = |v: f32, or: f32| if v.is_finite() { v } else { or };
        self.duration = self.length();
        self.tracks.truncate(MAX_TRACKS);
        self.tracks.retain(|t| t.path.len() <= MAX_PATH);
        for t in &mut self.tracks {
            t.keys.truncate(MAX_KEYS);
            t.keys.retain(|k| k.time.is_finite() && !matches!(k.value, Value::Number(v) if !v.is_finite()));
            t.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
        }
        self.bindings.truncate(MAX_BINDINGS);
        self.bindings.retain(|b| b.path.len() <= MAX_PATH);
        for b in &mut self.bindings {
            b.amount = finite(b.amount, 0.0);
            b.offset = finite(b.offset, 0.0);
            b.smoothing = finite(b.smoothing, 0.0).clamp(0.0, 60.0);
            b.min = b.min.filter(|v| v.is_finite());
            b.max = b.max.filter(|v| v.is_finite());
            b.source.sanitize();
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// Missing fields take their defaults; the result is sanitized.
    pub fn from_json(text: &str) -> Result<Self, String> {
        if text.len() > 16 << 20 {
            return Err("the timeline file is too large".into());
        }
        let mut t: Timeline = serde_json::from_str(text).map_err(|e| format!("not a GRIT timeline: {e}"))?;
        t.sanitize();
        Ok(t)
    }
}

/// A value as channels, so numbers and colours interpolate the same way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Channels {
    Scalar(f64),
    Colour([f64; 4]),
}

impl From<Value> for Channels {
    fn from(v: Value) -> Self {
        match v {
            Value::Bool(b) => Channels::Scalar(f64::from(u8::from(b))),
            Value::Number(n) => Channels::Scalar(n),
            Value::Colour(c) => Channels::Colour(c.map(f64::from)),
        }
    }
}

/// The nearest key strictly after (or before) `t`. `period` wraps the search.
fn neighbour(keys: &[Key], t: f32, after: bool, period: Option<f32>, limit: f32) -> Option<(f32, Key)> {
    let usable = || keys.iter().take(MAX_KEYS).filter(|k| k.time.is_finite() && k.time < limit);
    let better = |a: f32, b: f32| if after { a < b } else { a > b };
    let mut best: Option<(f32, Key)> = None;
    for k in usable() {
        if better(t, k.time) && best.is_none_or(|(at, _)| !better(at, k.time)) {
            best = Some((k.time, *k));
        }
    }
    if best.is_none() {
        let period = period?;
        // wrap to the far end of the previous or next cycle
        for k in usable() {
            let at = if after { k.time + period } else { k.time - period };
            if best.is_none_or(|(b, _)| !better(b, at)) {
                best = Some((at, *k));
            }
        }
    }
    best
}

impl Track {
    /// The value at `time` seconds on the timeline, or `None` with no keys.
    pub(crate) fn sample(&self, time: f32, looping: LoopMode, length: f32) -> Option<Channels> {
        let seamless = looping == LoopMode::Seamless;
        let any_inside = self.keys.iter().take(MAX_KEYS).any(|k| k.time < length);
        let limit = if seamless && any_inside { length } else { f32::INFINITY };
        let period = (seamless && any_inside).then_some(length);
        // `next_up` makes a key exactly at `time` count as the one before
        let prev = neighbour(&self.keys, time.next_up(), false, period, limit);
        let next = neighbour(&self.keys, time, true, period, limit);
        let (a, b) = match (prev, next) {
            (Some(a), Some(b)) => (a, b),
            (Some(k), None) | (None, Some(k)) => return Some(k.1.value.into()),
            (None, None) => return None,
        };
        let span = b.0 - a.0;
        let from: Channels = a.1.value.into();
        if span <= 0.0 || a.1.easing == Easing::Hold {
            return Some(from);
        }
        let to: Channels = b.1.value.into();
        let x = f64::from(((time - a.0) / span).clamp(0.0, 1.0));
        let outer = (a.1.easing == Easing::Smooth).then(|| {
            (neighbour(&self.keys, a.0, false, period, limit), neighbour(&self.keys, b.0, true, period, limit))
        });
        let mix = |channel: usize| -> Option<f64> {
            let get = |c: Channels| match c {
                Channels::Scalar(v) => (channel == 0).then_some(v),
                Channels::Colour(c) => Some(c[channel]),
            };
            let (p, q) = (get(from)?, get(to)?);
            let eased = match a.1.easing {
                Easing::Hold => 0.0,
                Easing::Linear => x,
                Easing::EaseIn => x * x * x,
                Easing::EaseOut => 1.0 - (1.0 - x).powi(3),
                Easing::EaseInOut => x * x * (3.0 - 2.0 * x),
                Easing::Smooth => {
                    let span = f64::from(span);
                    let slope = (q - p) / span;
                    // harmonic mean of the slopes either side; flat at turns and ends
                    let tangent = |other: Option<f64>| match other {
                        Some(o) if o * slope > 0.0 => 2.0 * o * slope / (o + slope),
                        _ => 0.0,
                    };
                    let (before, after) = outer?;
                    let m0 = tangent(before.and_then(|k| Some((p - get(k.1.value.into())?) / f64::from((a.0 - k.0).max(1e-6)))));
                    let m1 = tangent(after.and_then(|k| Some((get(k.1.value.into())? - q) / f64::from((k.0 - b.0).max(1e-6)))));
                    let (x2, x3) = (x * x, x * x * x);
                    let v = (2.0 * x3 - 3.0 * x2 + 1.0) * p
                        + (x3 - 2.0 * x2 + x) * span * m0
                        + (-2.0 * x3 + 3.0 * x2) * q
                        + (x3 - x2) * span * m1;
                    // rounding must not carry it past either key
                    return Some(v.clamp(p.min(q), p.max(q)));
                }
            };
            Some(p + (q - p) * eased)
        };
        Some(match from {
            Channels::Scalar(v) => Channels::Scalar(mix(0).unwrap_or(v)),
            Channels::Colour(c) => Channels::Colour(std::array::from_fn(|i| mix(i).unwrap_or(c[i]))),
        })
    }
}
