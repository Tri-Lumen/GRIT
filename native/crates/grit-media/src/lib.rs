//! Media I/O for GRIT: audio analysis, video decode, clip encoding, output formats.
//!
//! All codec work is done by the system `ffmpeg` / `ffprobe` executables run as
//! subprocesses (never linked). See [`Tools`] for how they are located.

mod audio;
mod encode;
mod format;
mod tools;
mod wav;
mod video;

pub use audio::{decode_audio, AudioAnalysis, AudioData, Levels, MAX_BPM, MIN_BPM, SAMPLE_RATE};
pub use encode::{AudioTrack, CancelToken, Encoder, Mp4Options};
pub use format::{fit, fit_rect, FitMode, OutputPreset, Rect, Resample};
pub use tools::{Error, Result, Tools};
pub use video::{probe, FrameReader, ReadOptions, VideoInfo};
