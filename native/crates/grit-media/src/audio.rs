use crate::tools::{drain, input, Error, Result, Tools};
use std::io::Read;
use std::path::Path;
use std::process::Stdio;

pub const SAMPLE_RATE: u32 = 44_100;
pub const MIN_BPM: f32 = 65.0;
pub const MAX_BPM: f32 = 180.0;

const WIN: usize = 2048;
const HOP: usize = 512;
/// Seconds after the true attack at which a beat pulse would otherwise lag or
/// lead; calibrated against click tracks (flux fires as the window reaches the onset).
const ONSET_LATENCY: f64 = 0.015;
/// Decay time constant of a beat pulse, seconds.
const PULSE_TAU: f64 = 0.12;

/// Mono PCM.
#[derive(Clone, Debug)]
pub struct AudioData {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl AudioData {
    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / self.sample_rate as f64
    }
}

/// Decode any audio ffmpeg understands (mp3, wav, m4a, a video's soundtrack...)
/// to mono f32 at [`SAMPLE_RATE`].
pub fn decode_audio(path: &Path) -> Result<AudioData> {
    let tools = Tools::locate()?;
    let mut cmd = tools.ffmpeg_cmd();
    input(&mut cmd, path)?;
    cmd.args(["-map", "0:a:0", "-ac", "1", "-ar"])
        .arg(SAMPLE_RATE.to_string())
        .args(["-f", "f32le", "-c:a", "pcm_f32le", "pipe:1"])
        .stdout(Stdio::piped());
    if std::env::var_os("GRIT_TRACE").is_some() {
        eprintln!("decode: {cmd:?}");
    }
    let mut child = cmd.spawn()?;
    let log = drain(child.stderr.take());
    let mut bytes = Vec::new();
    let read = child.stdout.take().expect("piped").read_to_end(&mut bytes);
    let status = child.wait()?;
    let stderr = log.join().unwrap_or_default();
    read?;
    if !status.success() || bytes.len() < 4 {
        return Err(Error::Ffmpeg { context: format!("decoding audio from {}", path.display()), stderr });
    }
    let samples = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| {
            let s = f32::from_le_bytes(b);
            if s.is_finite() { s } else { 0.0 }
        })
        .collect();
    Ok(AudioData { sample_rate: SAMPLE_RATE, samples })
}

/// Modulation values at one instant, each 0..=1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Levels {
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    /// 1.0 on a beat, decaying exponentially afterwards.
    pub beat: f32,
}

/// Offline analysis of a whole track.
#[derive(Clone, Debug)]
pub struct AudioAnalysis {
    duration: f64,
    frame_rate: f64,
    bands: Vec<[f32; 3]>,
    onset: Vec<f32>,
    estimated: Option<f32>,
    manual: Option<f32>,
    /// Time of the first grid beat for the active tempo.
    phase: f64,
    offset_ms: f32,
}

impl AudioAnalysis {
    pub fn from_file(path: &Path) -> Result<Self> {
        Ok(Self::new(&decode_audio(path)?))
    }

    pub fn new(audio: &AudioData) -> Self {
        let sr = audio.sample_rate.max(1) as f64;
        let x = &audio.samples;
        let n_frames = if x.is_empty() { 0 } else { x.len() / HOP + 1 };
        let window: Vec<f32> = (0..WIN)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WIN as f32).cos())
            .collect();
        let edges = [20.0, 250.0, 4000.0, 16000.0].map(|hz| ((hz * WIN as f64 / sr) as usize).clamp(1, WIN / 2));

        let mut bands = Vec::with_capacity(n_frames);
        let mut onset = Vec::with_capacity(n_frames);
        let mut prev = vec![0.0f32; WIN / 2];
        let mut re = vec![0.0f32; WIN];
        let mut im = vec![0.0f32; WIN];
        for f in 0..n_frames {
            // Frame f is centred on sample f * HOP.
            let start = (f * HOP) as isize - (WIN / 2) as isize;
            for i in 0..WIN {
                let j = start + i as isize;
                re[i] = if j >= 0 && (j as usize) < x.len() { x[j as usize] * window[i] } else { 0.0 };
                im[i] = 0.0;
            }
            fft(&mut re, &mut im);
            let mut flux = 0.0;
            let mut band = [0.0f32; 3];
            for k in 1..WIN / 2 {
                let power = re[k] * re[k] + im[k] * im[k];
                let logm = (1.0 + power.sqrt()).ln();
                flux += (logm - prev[k]).max(0.0);
                prev[k] = logm;
                for b in 0..3 {
                    if k >= edges[b] && k < edges[b + 1] {
                        band[b] += power;
                    }
                }
            }
            bands.push(band.map(f32::sqrt));
            onset.push(flux);
        }

        normalise_bands(&mut bands);
        let frame_rate = sr / HOP as f64;
        sharpen_onsets(&mut onset, (frame_rate * 0.25) as usize);
        let mut a = AudioAnalysis {
            duration: audio.duration(),
            frame_rate,
            bands,
            onset,
            estimated: None,
            manual: None,
            phase: 0.0,
            offset_ms: 0.0,
        };
        if let Some((bpm, phase)) = estimate_tempo(&a.onset, frame_rate) {
            a.estimated = Some(bpm);
            a.phase = phase;
        }
        a
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// Tempo found by analysis; `None` for silence or clips too short to tell.
    pub fn estimated_bpm(&self) -> Option<f32> {
        self.estimated
    }

    /// Tempo in use: the manual override if set, else the estimate.
    pub fn bpm(&self) -> Option<f32> {
        self.manual.or(self.estimated)
    }

    /// Override the tempo (20..=400), or `None` to return to the estimate.
    /// The beat grid is re-aligned to the track at the new tempo.
    pub fn set_bpm(&mut self, bpm: Option<f32>) {
        self.manual = bpm.filter(|b| b.is_finite()).map(|b| b.clamp(20.0, 400.0));
        if let Some(b) = self.bpm() {
            self.phase = best_phase(&self.onset, 60.0 * self.frame_rate / b as f64).0
                / self.frame_rate;
        }
    }

    /// Shift the beat grid; positive values make beats land later.
    pub fn set_beat_offset_ms(&mut self, ms: f32) {
        self.offset_ms = if ms.is_finite() { ms } else { 0.0 };
    }

    pub fn beat_offset_ms(&self) -> f32 {
        self.offset_ms
    }

    /// Beat times in seconds within the track, offset applied.
    pub fn beats(&self) -> Vec<f64> {
        let Some(bpm) = self.bpm() else { return Vec::new() };
        let period = 60.0 / bpm as f64;
        let origin = self.phase + ONSET_LATENCY + self.offset_ms as f64 / 1000.0;
        let mut t = origin.rem_euclid(period);
        // A beat a hair before 0 wraps to just under one period; keep it.
        if period - t < 0.03 {
            t = 0.0;
        }
        let mut out = Vec::new();
        while t < self.duration {
            out.push(t);
            t += period;
        }
        out
    }

    /// Levels at `t` seconds. Outside the track everything is zero; use
    /// `t.rem_euclid(duration())` to follow looped audio.
    pub fn levels_at(&self, t: f64) -> Levels {
        if !(t >= 0.0 && t < self.duration) || self.bands.is_empty() {
            return Levels::default();
        }
        let pos = t * self.frame_rate;
        let i = (pos as usize).min(self.bands.len() - 1);
        let j = (i + 1).min(self.bands.len() - 1);
        let w = (pos - i as f64).clamp(0.0, 1.0) as f32;
        let lerp = |b: usize| self.bands[i][b] * (1.0 - w) + self.bands[j][b] * w;
        Levels { bass: lerp(0), mid: lerp(1), high: lerp(2), beat: self.pulse(t) }
    }

    fn pulse(&self, t: f64) -> f32 {
        let Some(bpm) = self.bpm() else { return 0.0 };
        let period = 60.0 / bpm as f64;
        let origin = self.phase + ONSET_LATENCY + self.offset_ms as f64 / 1000.0;
        let mut since = (t - origin).rem_euclid(period);
        if period - since < 1e-9 {
            since = 0.0;
        }
        // No pulse for a grid beat that falls before the track starts.
        if t - since < -0.03 {
            return 0.0;
        }
        (-since / PULSE_TAU).exp() as f32
    }
}

/// Scale each band to its own 98th percentile, then apply fast-attack/slow-release.
/// A floor relative to the loudest band keeps leakage in an empty band near zero.
fn normalise_bands(bands: &mut [[f32; 3]]) {
    let p98 = |b: usize| {
        let mut v: Vec<f32> = bands.iter().map(|f| f[b]).collect();
        v.sort_by(f32::total_cmp);
        v.get(v.len().saturating_sub(1) * 98 / 100).copied().unwrap_or(0.0)
    };
    let peaks = [p98(0), p98(1), p98(2)];
    let floor = (peaks.iter().fold(0.0f32, |a, &b| a.max(b)) * 0.1).max(1e-2);
    let mut held = [0.0f32; 3];
    for frame in bands.iter_mut() {
        for b in 0..3 {
            let v = (frame[b] / peaks[b].max(floor)).clamp(0.0, 1.0);
            held[b] = v.max(held[b] * 0.85);
            frame[b] = held[b];
        }
    }
}

/// Subtract a local mean and half-wave rectify, leaving attack peaks.
fn sharpen_onsets(onset: &mut [f32], radius: usize) {
    let mut sum = vec![0.0f64; onset.len() + 1];
    for (i, &v) in onset.iter().enumerate() {
        sum[i + 1] = sum[i] + v as f64;
    }
    for (i, v) in onset.iter_mut().enumerate() {
        let lo = i.saturating_sub(radius);
        let hi = (i + radius + 1).min(sum.len() - 1);
        *v = (*v - ((sum[hi] - sum[lo]) / (hi - lo) as f64) as f32).max(0.0);
    }
}

fn sample(v: &[f32], pos: f64) -> f32 {
    let i = pos as usize;
    let w = (pos - i as f64) as f32;
    let at = |i: usize| v.get(i).copied().unwrap_or(0.0);
    at(i) * (1.0 - w) + at(i + 1) * w
}

/// Comb filter: the phase (in frames) whose grid collects the most onset energy,
/// and the mean energy per grid point.
fn best_phase(onset: &[f32], period: f64) -> (f64, f32) {
    let mut best = (0.0, -1.0f32);
    let mut phase = 0.0;
    while phase < period {
        let mut t = phase;
        let (mut sum, mut n) = (0.0, 0u32);
        while t < onset.len() as f64 {
            sum += sample(onset, t);
            n += 1;
            t += period;
        }
        let score = sum / n.max(1) as f32;
        if score > best.1 {
            best = (phase, score);
        }
        phase += 0.5;
    }
    best
}

/// Autocorrelation for a coarse tempo, then a comb search to refine tempo and phase.
/// Returns (bpm, first beat time in seconds).
fn estimate_tempo(onset: &[f32], rate: f64) -> Option<(f32, f64)> {
    let lag_of = |bpm: f64| 60.0 * rate / bpm;
    // Need at least two of the slowest periods, and something to correlate.
    if (onset.len() as f64) < 2.0 * lag_of(MIN_BPM as f64) || onset.iter().all(|&v| v < 1e-3) {
        return None;
    }
    let ac = |lag: f64| -> f64 {
        let n = onset.len().saturating_sub(lag.ceil() as usize);
        if n == 0 {
            return 0.0;
        }
        (0..n).map(|i| (onset[i] * sample(onset, i as f64 + lag)) as f64).sum::<f64>() / n as f64
    };
    let mut best = (0.0, f64::MIN);
    let mut bpm = MIN_BPM as f64;
    while bpm <= MAX_BPM as f64 {
        let lag = lag_of(bpm);
        // Log-normal prior around 125 BPM settles half/double-time ambiguity.
        let prior = (-0.5 * ((bpm / 125.0).log2() / 0.9).powi(2)).exp();
        let score = (ac(lag) + 0.5 * ac(2.0 * lag)) * prior;
        if score > best.1 {
            best = (bpm, score);
        }
        bpm += 0.5;
    }
    let coarse = best.0;
    let mut fine = (coarse, 0.0, f32::MIN);
    for step in -40..=40 {
        let bpm = (coarse + step as f64 * 0.05).clamp(MIN_BPM as f64, MAX_BPM as f64);
        let (phase, score) = best_phase(onset, lag_of(bpm));
        if score > fine.2 {
            fine = (bpm, phase, score);
        }
    }
    Some((fine.0 as f32, fine.1 / rate))
}

/// In-place radix-2 FFT; length must be a power of two.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let (ws, wc) = (-std::f32::consts::TAU / len as f32).sin_cos();
        for start in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for a in start..start + len / 2 {
                let b = a + len / 2;
                let tr = re[b] * cr - im[b] * ci;
                let ti = re[b] * ci + im[b] * cr;
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
                (cr, ci) = (cr * wc - ci * ws, cr * ws + ci * wc);
            }
        }
        len <<= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(bpm: f64, first: f64, secs: f64) -> AudioData {
        let sr = SAMPLE_RATE as f64;
        let mut samples = vec![0.0f32; (secs * sr) as usize];
        let mut t = first;
        while t < secs {
            let s = (t * sr) as usize;
            for i in 0..1500.min(samples.len() - s) {
                samples[s + i] = (i as f32 * 0.4).sin() * (-(i as f32) / 250.0).exp();
            }
            t += 60.0 / bpm;
        }
        AudioData { sample_rate: SAMPLE_RATE, samples }
    }

    #[test]
    fn tempo_and_phase_across_the_range() {
        for bpm in [70.0, 90.0, 120.0, 128.0, 150.0, 174.0] {
            let a = AudioAnalysis::new(&clicks(bpm, 0.2, 20.0));
            let got = a.bpm().unwrap();
            assert!((got as f64 - bpm).abs() < 0.6, "{bpm} -> {got}");
            let period = 60.0 / bpm;
            for b in a.beats() {
                let err = (b - 0.2 + period / 2.0).rem_euclid(period) - period / 2.0;
                assert!(err.abs() < 0.035, "{bpm}: beat {b} off by {err}");
            }
        }
    }

    #[test]
    fn override_and_offset_move_the_grid() {
        let mut a = AudioAnalysis::new(&clicks(120.0, 0.25, 12.0));
        let first = a.beats()[0];
        assert!(a.levels_at(first + 0.001).beat > 0.9);
        assert!(a.levels_at(first + 0.4).beat < 0.1);
        a.set_beat_offset_ms(100.0);
        assert!((a.beats()[0] - first - 0.1).abs() < 1e-6);
        a.set_bpm(Some(60.0));
        assert_eq!(a.bpm(), Some(60.0));
        let b = a.beats();
        assert!((b[1] - b[0] - 1.0).abs() < 1e-9);
        a.set_bpm(None);
        assert!((a.bpm().unwrap() - 120.0).abs() < 0.6);
    }

    #[test]
    fn silence_and_out_of_range_are_zero() {
        let a = AudioAnalysis::new(&AudioData { sample_rate: SAMPLE_RATE, samples: vec![0.0; 441_000] });
        assert_eq!(a.bpm(), None);
        assert_eq!(a.levels_at(3.0), Levels::default());
        assert_eq!(a.levels_at(-1.0), Levels::default());
        assert_eq!(a.levels_at(f64::NAN), Levels::default());
        let e = AudioAnalysis::new(&AudioData { sample_rate: SAMPLE_RATE, samples: vec![] });
        assert_eq!(e.levels_at(0.0), Levels::default());
    }
}
