//! Clip export: a still (animated by motion and audio) or a video, rendered frame by frame.

use grit_anim::{Animator, Signals, Timeline};
use grit_doc::{Document, Frame, Renderer};
use grit_geom::AudioLevels;
use grit_media::{fit, AudioAnalysis, AudioTrack, Encoder, FitMode, FrameReader, Mp4Options, OutputPreset, ReadOptions, Resample};
use grit_types::Image;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub enum Input {
    Still(Arc<Image>),
    Video(PathBuf),
}

/// What modulation bindings listen to.
pub fn signals(audio: AudioLevels) -> Signals {
    Signals { rms: (audio.bass + audio.mid + audio.high) / 3.0, audio, ..Signals::default() }
}

pub struct Audio {
    pub path: PathBuf,
    pub analysis: Arc<AudioAnalysis>,
}

pub fn levels(analysis: &AudioAnalysis, t: f32) -> AudioLevels {
    let d = analysis.duration();
    let t = if d > 0.0 { f64::from(t).rem_euclid(d) } else { 0.0 };
    let l = analysis.levels_at(t);
    AudioLevels { bass: l.bass, mid: l.mid, high: l.high, beat: l.beat }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClipFormat {
    Mp4,
    Gif,
    ProRes,
    Frames,
}

impl ClipFormat {
    /// From the file name; a name without an extension is a folder of frames.
    fn of(path: &std::path::Path) -> Self {
        match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("gif") => Self::Gif,
            Some("mov") => Self::ProRes,
            Some("mp4") => Self::Mp4,
            _ => Self::Frames,
        }
    }

    fn keeps_alpha(self) -> bool {
        matches!(self, Self::ProRes | Self::Frames)
    }
}

pub struct Clip {
    pub input: Input,
    pub doc: Document,
    pub timeline: Timeline,
    pub audio: Option<Audio>,
    pub preset: Option<OutputPreset>,
    pub fps: f64,
    /// Length for stills; videos run to their end.
    pub seconds: f64,
    pub out: PathBuf,
}

/// Returns the number of frames written. `progress` gets the running count.
pub fn run(clip: &Clip, cancel: &AtomicBool, mut progress: impl FnMut(u64)) -> Result<u64, String> {
    let err = |e: grit_media::Error| e.to_string();
    let mut reader = match &clip.input {
        Input::Video(p) => Some(FrameReader::open(p, ReadOptions { max_size: Some((3840, 3840)), fps: Some(clip.fps), start: 0.0 }).map_err(err)?),
        Input::Still(_) => None,
    };
    let still_frames = (clip.seconds * clip.fps).round().max(1.0) as u64;
    let format = ClipFormat::of(&clip.out);
    let mut renderer = Renderer::default();
    let mut encoder: Option<Encoder> = None;
    let mut n = 0u64;
    let mut animator = Animator::default();
    loop {
        // dropping the encoder removes the partial file
        if cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let frame;
        let src: &Image = match (&clip.input, &mut reader) {
            (Input::Still(img), _) if n < still_frames => img,
            (Input::Video(_), Some(r)) => match r.next_frame().map_err(err)? {
                Some(f) => {
                    frame = f;
                    &frame
                }
                None => break,
            },
            _ => break,
        };
        let t = (n as f64 / clip.fps) as f32;
        let audio = clip.audio.as_ref().map_or_else(Default::default, |a| levels(&a.analysis, t));
        let source_id = if reader.is_some() { n + 1 } else { 1 };
        let frame_info = Frame { time: t, audio, number: Some(n as u32) };
        let doc = animator.apply(&clip.doc, &clip.timeline, t, &signals(audio));
        let mut out = renderer.render(src, source_id, &doc, frame_info, None).image;
        if let Some(p) = clip.preset {
            let (w, h) = p.size();
            let bars = if format.keeps_alpha() { 0 } else { 255 };
            let mode = FitMode::Contain { background: [0, 0, 0, bars] };
            // dithered cells must never be smoothed
            let resample = if clip.doc.has_cells() { Resample::Nearest } else { Resample::Smooth };
            out = fit(&out, w, h, mode, resample);
        }
        if encoder.is_none() {
            let audio = clip.audio.as_ref().map(|a| AudioTrack { path: a.path.clone(), offset: 0.0, looped: true });
            let e = match format {
                ClipFormat::Gif => Encoder::gif(&clip.out, out.width, out.height, clip.fps),
                ClipFormat::ProRes => Encoder::prores(&clip.out, out.width, out.height, clip.fps, audio),
                // `out` is a folder of numbered frames
                ClipFormat::Frames => Encoder::png_sequence(&clip.out, out.width, out.height),
                ClipFormat::Mp4 => Encoder::mp4(&clip.out, out.width, out.height, clip.fps, Mp4Options { bitrate: None, audio }),
            };
            encoder = Some(e.map_err(err)?);
        }
        encoder.as_mut().expect("created above").push(&out).map_err(err)?;
        n += 1;
        progress(n);
    }
    let encoder = encoder.ok_or("Nothing to export")?;
    encoder.finish().map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_exports_to_mp4_and_video_round_trips() {
        let dir = std::env::temp_dir().join(format!("grit-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("a.mp4");
        let mut clip = Clip {
            input: Input::Still(Arc::new(crate::source::test_card())),
            doc: Document::default(),
            timeline: Timeline::default(),
            audio: None,
            preset: Some(OutputPreset::Square),
            fps: 10.0,
            seconds: 0.5,
            out: first.clone(),
        };
        let cancel = AtomicBool::new(false);
        assert_eq!(run(&clip, &cancel, |_| {}).unwrap(), 5);
        let info = grit_media::probe(&first).unwrap();
        assert_eq!((info.width, info.height), (1080, 1080));

        clip.input = Input::Video(first);
        clip.preset = None;
        clip.out = dir.join("b.gif");
        assert_eq!(run(&clip, &cancel, |_| {}).unwrap(), 5);

        cancel.store(true, Ordering::Relaxed);
        clip.out = dir.join("c.mp4");
        assert!(run(&clip, &cancel, |_| {}).is_err());
        assert!(!clip.out.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
