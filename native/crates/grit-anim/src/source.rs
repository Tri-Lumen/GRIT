use std::collections::BTreeMap;
use std::f64::consts::TAU;

use grit_geom::AudioLevels;
use serde::{Deserialize, Serialize};

use crate::Timeline;

const MAX_NAME: usize = 128;
const SMOOTH_SAMPLES: u32 = 16;

/// What the host is hearing and receiving at this moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Signals {
    /// Band and beat levels, 0..=1.
    pub audio: AudioLevels,
    /// Overall loudness, 0..=1.
    pub rms: f32,
    /// External controls by name (a MIDI CC, an OSC address, ...), normally
    /// 0..=1; values are limited to -1..=1.
    pub controls: BTreeMap<String, f32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    #[default]
    Sine,
    Triangle,
    Saw,
    Square,
    /// A new seeded random level each cycle.
    Random,
}

impl Shape {
    pub const ALL: [Shape; 5] = [Self::Sine, Self::Triangle, Self::Saw, Self::Square, Self::Random];

    pub fn name(self) -> &'static str {
        match self {
            Self::Sine => "Sine",
            Self::Triangle => "Triangle",
            Self::Saw => "Saw",
            Self::Square => "Square",
            Self::Random => "Random steps",
        }
    }
}

/// Output is -1..=1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lfo {
    pub shape: Shape,
    /// Cycles per second.
    pub rate: f32,
    /// Start offset in cycles.
    pub phase: f32,
    /// For random steps.
    pub seed: u64,
    /// Round the rate to a whole number of cycles per timeline, so loops join.
    pub align: bool,
}

impl Default for Lfo {
    fn default() -> Self {
        Self { shape: Shape::Sine, rate: 1.0, phase: 0.0, seed: 1, align: true }
    }
}

fn hash(seed: u64, step: i64) -> f64 {
    // splitmix64
    let mut z = seed.wrapping_add((step as u64).wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

impl Lfo {
    /// The level at `time`; `length` is the timeline's, used when aligned.
    pub fn value(&self, time: f32, length: f32) -> f32 {
        let finite = |v: f32| if v.is_finite() { f64::from(v) } else { 0.0 };
        let (mut time, length) = (finite(time), finite(length).max(0.01));
        let mut rate = finite(self.rate).clamp(0.0, 1000.0);
        let mut cycles = 0.0;
        if self.align && rate > 0.0 {
            cycles = (rate * length).round().max(1.0);
            rate = cycles / length;
            time = time.rem_euclid(length);
        }
        let p = time * rate + finite(self.phase);
        let v = match self.shape {
            Shape::Sine => (TAU * p.rem_euclid(1.0)).sin(),
            Shape::Triangle => 1.0 - 4.0 * ((p + 0.25).rem_euclid(1.0) - 0.5).abs(),
            Shape::Saw => 2.0 * (p + 0.5).rem_euclid(1.0) - 1.0,
            Shape::Square => {
                if p.rem_euclid(1.0) < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            Shape::Random => {
                // the nudge keeps a step boundary from rounding into the step before
                let mut step = (p + 1e-6).floor();
                if cycles > 0.0 {
                    step = step.rem_euclid(cycles);
                }
                2.0 * hash(self.seed, step as i64) - 1.0
            }
        };
        v as f32
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Band {
    #[default]
    Bass,
    Mid,
    High,
    Rms,
    Beat,
}

impl Band {
    pub const ALL: [Band; 5] = [Self::Bass, Self::Mid, Self::High, Self::Rms, Self::Beat];

    pub fn name(self) -> &'static str {
        match self {
            Self::Bass => "Bass",
            Self::Mid => "Mid",
            Self::High => "High",
            Self::Rms => "Loudness",
            Self::Beat => "Beat",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Source {
    Lfo(Lfo),
    Audio(Band),
    /// A key of [`Signals::controls`]; 0 while the host has not supplied it.
    Control(String),
}

impl Default for Source {
    fn default() -> Self {
        Source::Lfo(Lfo::default())
    }
}

impl Source {
    pub(crate) fn sanitize(&mut self) {
        match self {
            Source::Lfo(l) => {
                l.rate = if l.rate.is_finite() { l.rate.clamp(0.0, 1000.0) } else { 0.0 };
                l.phase = if l.phase.is_finite() { l.phase } else { 0.0 };
            }
            Source::Audio(_) => {}
            Source::Control(name) => {
                if let Some((end, _)) = name.char_indices().nth(MAX_NAME) {
                    name.truncate(end);
                }
            }
        }
    }
}

/// Moves a parameter by `offset + amount * source`, in the parameter's units.
///
/// A switch is on when its value (0 or 1) plus that is at least 0.5. A colour
/// is mixed toward `colour` by that fraction, limited to 0..=1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Binding {
    pub path: String,
    pub enabled: bool,
    pub source: Source,
    pub amount: f32,
    pub offset: f32,
    /// Limits on the result, inside the parameter's own range.
    pub min: Option<f32>,
    pub max: Option<f32>,
    /// Seconds. LFOs are averaged over this window; audio and controls are
    /// only smoothed through an [`crate::Animator`].
    pub smoothing: f32,
    pub colour: [u8; 4],
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            path: String::new(),
            enabled: true,
            source: Source::default(),
            amount: 0.0,
            offset: 0.0,
            min: None,
            max: None,
            smoothing: 0.0,
            colour: [255, 255, 255, 255],
        }
    }
}

impl Binding {
    /// The source level before amount and offset, without stateful smoothing.
    pub(crate) fn level(&self, time: f32, timeline: &Timeline, signals: &Signals) -> f32 {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        match &self.source {
            Source::Lfo(lfo) => {
                let length = timeline.length();
                let window = if self.smoothing.is_finite() { self.smoothing.clamp(0.0, 60.0) } else { 0.0 };
                if window <= 0.0 {
                    return lfo.value(time, length);
                }
                let step = window / SMOOTH_SAMPLES as f32;
                (0..SMOOTH_SAMPLES).map(|i| lfo.value(time - step * i as f32, length)).sum::<f32>() / SMOOTH_SAMPLES as f32
            }
            Source::Audio(band) => unit(match band {
                Band::Bass => signals.audio.bass,
                Band::Mid => signals.audio.mid,
                Band::High => signals.audio.high,
                Band::Rms => signals.rms,
                Band::Beat => signals.audio.beat,
            }),
            Source::Control(name) => {
                signals.controls.get(name).copied().filter(|v| v.is_finite()).map_or(0.0, |v| v.clamp(-1.0, 1.0))
            }
        }
    }
}
