//! Microphone / system audio capture and rolling analysis.

use crate::devices::{list_devices, Device, DeviceKind};
use crate::proc::{strings, Os, Proc};
use crate::{lock, AudioLevels, Error, Notify, Result, Status};
use grit_media::{AudioAnalysis, AudioData, SAMPLE_RATE};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Rolling window analysed: long enough for a tempo estimate, short enough to
/// re-analyse many times a second.
const WINDOW: usize = SAMPLE_RATE as usize * 4;
/// Span whose loudness decides whether anything is playing: longer than the gap
/// between beats at the slowest tempo, so sparse percussion stays open.
const GATE_SPAN: usize = SAMPLE_RATE as usize;
/// Read this far back from the end, where the analysis window is still full.
const LOOKBACK: f64 = 0.024;
const INTERVAL: Duration = Duration::from_millis(50);

/// Turns a live sample stream into [`AudioLevels`] with
/// [`grit_media::AudioAnalysis`] over the last few seconds. Levels are
/// auto-gained against that window.
///
/// [`AudioCapture`] drives one; it is public for apps with their own samples.
pub struct Analyser {
    ring: VecDeque<f32>,
    /// RMS below this is silence (no auto-gaining of room noise).
    gate: f32,
}

impl Default for Analyser {
    fn default() -> Self {
        Analyser::new(-55.0)
    }
}

impl Analyser {
    /// `gate_db` is the level, in dBFS, below which everything reads as zero.
    pub fn new(gate_db: f32) -> Self {
        Analyser { ring: VecDeque::new(), gate: 10f32.powf(gate_db / 20.0) }
    }

    /// Append mono samples at [`grit_media::SAMPLE_RATE`].
    pub fn push(&mut self, samples: &[f32]) {
        let samples = &samples[samples.len().saturating_sub(WINDOW)..];
        let excess = (self.ring.len() + samples.len()).saturating_sub(WINDOW);
        self.ring.drain(..excess);
        self.ring.extend(samples.iter().map(|s| if s.is_finite() { *s } else { 0.0 }));
    }

    /// Levels and tempo now. Costs a few milliseconds.
    pub fn analyse(&self) -> (AudioLevels, Option<f32>) {
        self.snapshot().map_or((AudioLevels::default(), None), |a| measure(&a))
    }

    /// The window to analyse, or `None` when it is effectively silent.
    fn snapshot(&self) -> Option<AudioData> {
        let n = self.ring.len().min(GATE_SPAN);
        let power: f32 = self.ring.iter().rev().take(n).map(|s| s * s).sum();
        if n == 0 || (power / n as f32).sqrt() < self.gate {
            return None;
        }
        Some(AudioData { sample_rate: SAMPLE_RATE, samples: self.ring.iter().copied().collect() })
    }
}

fn measure(audio: &AudioData) -> (AudioLevels, Option<f32>) {
    let a = AudioAnalysis::new(audio);
    let l = a.levels_at((a.duration() - LOOKBACK).max(0.0));
    (AudioLevels { bass: l.bass, mid: l.mid, high: l.high, beat: l.beat }, a.bpm())
}

#[derive(Clone, Debug, PartialEq)]
pub enum AudioSource {
    /// A [`crate::Device::id`], or `None` for the default microphone.
    Microphone(Option<String>),
    /// What the computer is playing. Linux uses the default output's monitor.
    /// Windows and macOS have no such input built in: this picks "Stereo Mix"
    /// or an installed virtual cable (BlackHole, VB-Cable...) and fails if
    /// there is none.
    SystemAudio,
    /// A sine at this many hertz, for use without a microphone.
    TestTone(f32),
}

#[derive(Clone, Debug)]
pub struct AudioConfig {
    pub source: AudioSource,
    /// Silence threshold in dBFS.
    pub gate_db: f32,
    /// Called after each analysis update.
    pub notify: Option<Notify>,
}

impl AudioConfig {
    pub fn new(source: AudioSource) -> Self {
        AudioConfig { source, gate_db: -55.0, notify: None }
    }
}

struct State {
    analyser: Analyser,
    fresh: bool,
    closed: bool,
    levels: AudioLevels,
    bpm: Option<f32>,
    updated: Instant,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// A running capture. Dropping it stops ffmpeg and releases the device.
pub struct AudioCapture {
    proc: Proc,
    shared: Arc<Shared>,
}

impl AudioCapture {
    /// Returns immediately; problems with the device show up in
    /// [`AudioCapture::status`].
    pub fn start(config: AudioConfig) -> Result<AudioCapture> {
        let os = Os::current();
        check(os, &config.source)?;
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                analyser: Analyser::new(config.gate_db),
                fresh: false,
                closed: false,
                levels: AudioLevels::default(),
                bpm: None,
                updated: Instant::now(),
            }),
            wake: Condvar::new(),
        });

        let analysis = shared.clone();
        let notify = config.notify.clone();
        std::thread::Builder::new()
            .name("grit-analysis".into())
            .spawn(move || analyse_loop(&analysis, notify))?;

        let feed = shared.clone();
        let done = shared.clone();
        let (source, end) = (config.source, config.notify);
        let proc = Proc::start(
            "grit-audio",
            move |_| {
                let source = resolve(os, source, || list_devices(DeviceKind::Audio))?;
                audio_args(os, &source)
            },
            move |mut stdout, proc| {
                let mut buf = [0u8; 8192];
                let mut held = 0; // bytes of an incomplete sample
                let mut samples = Vec::with_capacity(buf.len() / 4);
                loop {
                    let n = match stdout.read(&mut buf[held..]) {
                        Ok(0) => break,
                        Ok(n) => held + n,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    if proc.stopping() {
                        break;
                    }
                    let (whole, rest) = buf[..n].as_chunks::<4>();
                    samples.clear();
                    samples.extend(whole.iter().map(|&b| f32::from_le_bytes(b)));
                    held = rest.len();
                    buf.copy_within(n - held..n, 0);
                    let mut s = lock(&feed.state);
                    s.analyser.push(&samples);
                    s.fresh = true;
                    drop(s);
                    feed.wake.notify_one();
                    proc.set_running();
                }
            },
            move || {
                let mut s = lock(&done.state);
                s.closed = true;
                s.levels = AudioLevels::default();
                drop(s);
                done.wake.notify_one();
                if let Some(n) = end {
                    n.call();
                }
            },
        );
        match proc {
            Ok(proc) => Ok(AudioCapture { proc, shared }),
            Err(e) => {
                close(&shared);
                Err(e)
            }
        }
    }

    /// The latest levels; zero until audio arrives, when silent, or if the
    /// stream has stalled.
    pub fn levels(&self) -> AudioLevels {
        let s = lock(&self.shared.state);
        if s.updated.elapsed() > Duration::from_millis(500) {
            AudioLevels::default()
        } else {
            s.levels
        }
    }

    /// Tempo estimate from the last few seconds, if there is a beat to find.
    pub fn bpm(&self) -> Option<f32> {
        lock(&self.shared.state).bpm
    }

    pub fn status(&self) -> Status {
        self.proc.status()
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        close(&self.shared);
    }
}

fn close(shared: &Shared) {
    lock(&shared.state).closed = true;
    shared.wake.notify_one();
}

/// Kept off the reader thread so analysis never backs up the pipe; it always
/// works on the newest samples and skips whatever it missed.
fn analyse_loop(shared: &Shared, notify: Option<Notify>) {
    loop {
        let mut s = lock(&shared.state);
        while !s.fresh && !s.closed {
            s = shared.wake.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.closed {
            return;
        }
        s.fresh = false;
        let window = s.analyser.snapshot();
        drop(s);

        let started = Instant::now();
        let (levels, bpm) = window.as_ref().map_or((AudioLevels::default(), None), measure);
        {
            let mut s = lock(&shared.state);
            if s.closed {
                return;
            }
            (s.levels, s.bpm, s.updated) = (levels, bpm, Instant::now());
        }
        if let Some(n) = &notify {
            n.call();
        }
        std::thread::sleep(INTERVAL.saturating_sub(started.elapsed()));
    }
}

fn check(os: Os, source: &AudioSource) -> Result<()> {
    match source {
        AudioSource::Microphone(Some(id))
            if id.is_empty() || id.contains('\0') || (os != Os::Linux && id.contains(':')) =>
        {
            Err(Error::Invalid(format!("not an audio device id: {id:?}")))
        }
        AudioSource::TestTone(hz) if !(hz.is_finite() && *hz > 0.0) => {
            Err(Error::Invalid(format!("bad test tone frequency {hz}")))
        }
        _ => Ok(()),
    }
}

/// Fill in the device where the OS has no name for "default" or "system audio".
fn resolve(
    os: Os,
    source: AudioSource,
    list: impl FnOnce() -> Result<Vec<Device>>,
) -> Result<AudioSource> {
    let pick = match (&source, os) {
        (AudioSource::SystemAudio, Os::Windows | Os::Mac) => list()?
            .into_iter()
            .find(Device::is_loopback)
            .ok_or_else(|| {
                Error::Invalid(
                    "no loopback device found: enable Stereo Mix, or install a virtual \
                     audio cable such as BlackHole (macOS) or VB-Cable (Windows)"
                        .into(),
                )
            })?,
        (AudioSource::Microphone(None), Os::Windows) => list()?
            .into_iter()
            .find(|d| !d.is_loopback())
            .ok_or_else(|| Error::Invalid("no microphone found".into()))?,
        _ => return Ok(source),
    };
    Ok(AudioSource::Microphone(Some(pick.id)))
}

fn audio_args(os: Os, source: &AudioSource) -> Result<Vec<String>> {
    check(os, source)?;
    let mut a = strings(&["-fflags", "nobuffer", "-flags", "low_delay"]);
    let unresolved = || Error::Invalid("audio device was not resolved".into());
    let device = match source {
        AudioSource::TestTone(hz) => {
            a.extend(strings(&["-re", "-f", "lavfi", "-i"]));
            a.push(format!("sine=frequency={hz}:sample_rate={SAMPLE_RATE}:samples_per_frame=1024"));
            None
        }
        AudioSource::Microphone(id) => Some(match (os, id.as_deref()) {
            (Os::Windows, Some(id)) => ("dshow", format!("audio={id}")),
            (Os::Windows, None) => return Err(unresolved()),
            (Os::Mac, id) => ("avfoundation", format!("none:{}", id.unwrap_or("default"))),
            (Os::Linux, id) => ("pulse", id.unwrap_or("default").to_string()),
        }),
        AudioSource::SystemAudio => match os {
            Os::Linux => Some(("pulse", "@DEFAULT_MONITOR@".to_string())),
            _ => return Err(unresolved()),
        },
    };
    if let Some((format, input)) = device {
        a.extend(strings(&["-f", format]));
        // Small device buffers, so levels track the sound closely.
        match os {
            Os::Windows => a.extend(strings(&["-audio_buffer_size", "30"])),
            Os::Linux => a.extend(strings(&["-fragment_size", "4096"])),
            Os::Mac => {}
        }
        a.push("-i".into());
        a.push(input);
    }
    a.extend(strings(&["-vn", "-ac", "1", "-ar"]));
    a.push(SAMPLE_RATE.to_string());
    a.extend(strings(&["-f", "f32le", "-c:a", "pcm_f32le", "-flush_packets", "1", "pipe:1"]));
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "timing; run with --release --ignored --nocapture"]
    fn analysis_cost() {
        let mut a = Analyser::default();
        a.push(&sine(220.0, 0.5, 4.0));
        let t = Instant::now();
        for _ in 0..50 {
            a.analyse();
        }
        println!("analyse: {:?}", t.elapsed() / 50);
    }

    fn input(os: Os, s: AudioSource) -> (String, String) {
        let a = audio_args(os, &s).unwrap();
        let after = |f: &str| a[a.iter().position(|x| x == f).unwrap() + 1].clone();
        (after("-f"), after("-i"))
    }

    #[test]
    fn arguments_per_os() {
        use AudioSource::{Microphone, SystemAudio};
        let pair = |f: &str, i: &str| (f.to_string(), i.to_string());
        let id = |s: &str| Microphone(Some(s.into()));
        assert_eq!(input(Os::Linux, Microphone(None)), pair("pulse", "default"));
        assert_eq!(input(Os::Linux, SystemAudio), pair("pulse", "@DEFAULT_MONITOR@"));
        assert_eq!(input(Os::Mac, Microphone(None)), pair("avfoundation", "none:default"));
        assert_eq!(input(Os::Mac, id("2")), pair("avfoundation", "none:2"));
        assert_eq!(input(Os::Windows, id("Mic (USB)")), pair("dshow", "audio=Mic (USB)"));
        assert!(audio_args(Os::Windows, &Microphone(None)).is_err());
        assert!(audio_args(Os::Windows, &id("x:video=y")).is_err());
        assert!(audio_args(Os::Linux, &AudioSource::TestTone(f32::NAN)).is_err());
    }

    #[test]
    fn system_audio_picks_a_loopback_device() {
        let devices = || {
            Ok(["Microphone", "Stereo Mix (Realtek)"]
                .map(|n| Device { id: n.into(), name: n.into(), kind: DeviceKind::Audio })
                .to_vec())
        };
        let got = |s| resolve(Os::Windows, s, devices).unwrap();
        assert_eq!(
            got(AudioSource::SystemAudio),
            AudioSource::Microphone(Some("Stereo Mix (Realtek)".into()))
        );
        assert_eq!(
            got(AudioSource::Microphone(None)),
            AudioSource::Microphone(Some("Microphone".into()))
        );
        assert!(resolve(Os::Mac, AudioSource::SystemAudio, || Ok(vec![])).is_err());
    }

    fn sine(hz: f32, amp: f32, secs: f32) -> Vec<f32> {
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .map(|i| (std::f32::consts::TAU * hz * i as f32 / SAMPLE_RATE as f32).sin() * amp)
            .collect()
    }

    #[test]
    fn bands_follow_the_signal_and_quiet_is_gated() {
        let mut a = Analyser::default();
        assert_eq!(a.analyse().0, AudioLevels::default());
        a.push(&sine(80.0, 0.5, 2.0));
        let l = a.analyse().0;
        assert!(l.bass > 0.8 && l.high < 0.2, "{l:?}");
        a.push(&sine(8000.0, 0.5, 4.0));
        let l = a.analyse().0;
        assert!(l.high > 0.8 && l.bass < 0.2, "{l:?}");
        a.push(&sine(80.0, 0.0005, 1.1));
        assert_eq!(a.analyse().0, AudioLevels::default());
        a.push(&vec![f32::NAN; WINDOW + 1]);
        assert_eq!(a.analyse().0, AudioLevels::default());
        assert_eq!(a.ring.len(), WINDOW);
    }

    #[test]
    fn live_clicks_pulse_on_the_beat() {
        let mut clicks = vec![0.0f32; SAMPLE_RATE as usize * 8];
        let period = SAMPLE_RATE as usize / 2; // 120 bpm
        for start in (0..clicks.len()).step_by(period) {
            for i in 0..1500 {
                clicks[start + i] = (i as f32 * 0.4).sin() * (-(i as f32) / 250.0).exp();
            }
        }
        let mut a = Analyser::new(-80.0);
        let step = SAMPLE_RATE as usize / 20;
        let (mut on, mut off) = (vec![], vec![]);
        let mut bpm = None;
        for (i, chunk) in clicks.chunks(step).enumerate() {
            a.push(chunk);
            let end = (i + 1) * step;
            if end < SAMPLE_RATE as usize * 5 {
                continue;
            }
            let (l, b) = a.analyse();
            bpm = b;
            match end % period {
                p if p == step => on.push(l.beat),
                p if p == period / 2 + step => off.push(l.beat),
                _ => {}
            }
        }
        assert!((bpm.unwrap() - 120.0).abs() < 1.5, "{bpm:?}");
        assert!(on.iter().all(|&v| v > 0.5), "{on:?}");
        assert!(off.iter().all(|&v| v < 0.2), "{off:?}");
    }

    #[test]
    fn test_tone_through_ffmpeg_and_drop() {
        let cap = AudioCapture::start(AudioConfig::new(AudioSource::TestTone(100.0))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while cap.levels().bass < 0.5 {
            assert!(Instant::now() < deadline, "{:?} {:?}", cap.status(), cap.levels());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(cap.status(), Status::Running);
        let shared = Arc::downgrade(&cap.shared);
        let t = Instant::now();
        drop(cap);
        assert!(t.elapsed() < Duration::from_secs(1));
        // Reader and analysis threads both exit.
        while shared.strong_count() > 0 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
