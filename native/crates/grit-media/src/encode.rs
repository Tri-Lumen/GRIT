use crate::tools::{drain, file_arg, input, Error, Result, Tools};
use grit_types::Image;
use std::borrow::Cow;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Cancels an encode from another thread (also during [`Encoder::finish`]).
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Clone, Debug)]
pub struct AudioTrack {
    pub path: PathBuf,
    /// Seconds. Positive delays the audio (leading silence); negative skips
    /// that far into the track.
    pub offset: f64,
    /// Repeat audio that is shorter than the video.
    pub looped: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Mp4Options {
    /// Video bitrate in bits/s; `None` uses constant quality (CRF 18).
    pub bitrate: Option<u64>,
    pub audio: Option<AudioTrack>,
}

fn check_audio(audio: Option<&AudioTrack>) -> Result<()> {
    if let Some(a) = audio {
        if !a.path.is_file() {
            return Err(Error::Invalid(format!("no such audio file: {}", a.path.display())));
        }
        if !a.offset.is_finite() {
            return Err(Error::Invalid("audio offset must be finite".into()));
        }
    }
    Ok(())
}

enum Kind {
    Mp4(Mp4Options),
    /// ProRes 4444 in QuickTime, which keeps alpha.
    ProRes(Option<AudioTrack>),
    Gif,
    Png,
}

/// Push frames, then [`finish`](Self::finish). Output appears at the
/// destination only on success; cancelling or dropping removes partial files
/// and leaves any existing destination untouched.
pub struct Encoder {
    tools: Tools,
    kind: Kind,
    dest: PathBuf,
    /// Private directory beside the destination holding all intermediates.
    work: PathBuf,
    width: u32,
    height: u32,
    fps: f64,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    log: Option<JoinHandle<String>>,
    frames: u64,
    cancel: CancelToken,
}

impl Encoder {
    /// H.264 / yuv420p MP4. Odd frame sizes are made even by repeating the
    /// last column/row (no resampling). Alpha is flattened onto black.
    pub fn mp4(path: &Path, width: u32, height: u32, fps: f64, opts: Mp4Options) -> Result<Encoder> {
        check_audio(opts.audio.as_ref())?;
        Self::start(Kind::Mp4(opts), path, width, height, fps)
    }

    /// ProRes 4444 `.mov` with alpha, for compositing over other footage.
    pub fn prores(path: &Path, width: u32, height: u32, fps: f64, audio: Option<AudioTrack>) -> Result<Encoder> {
        check_audio(audio.as_ref())?;
        Self::start(Kind::ProRes(audio), path, width, height, fps)
    }

    /// Looping GIF with one palette for the whole clip and no added dithering.
    pub fn gif(path: &Path, width: u32, height: u32, fps: f64) -> Result<Encoder> {
        Self::start(Kind::Gif, path, width, height, fps)
    }

    /// `dir/frame_000001.png`, ... (alpha kept). `dir` is created if needed.
    pub fn png_sequence(dir: &Path, width: u32, height: u32) -> Result<Encoder> {
        Self::start(Kind::Png, dir, width, height, 30.0)
    }

    fn start(kind: Kind, dest: &Path, width: u32, height: u32, fps: f64) -> Result<Encoder> {
        if width == 0 || height == 0 {
            return Err(Error::Invalid("frame size must be non-zero".into()));
        }
        if !(fps.is_finite() && fps > 0.0 && fps <= 1000.0) {
            return Err(Error::Invalid(format!("bad frame rate {fps}")));
        }
        let tools = Tools::locate()?;
        let parent = match kind {
            Kind::Png => {
                std::fs::create_dir_all(dest)?;
                dest
            }
            _ => dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")),
        };
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let work = parent.join(format!(
            ".grit-part-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&work)?;
        let mut enc = Encoder {
            tools,
            kind,
            dest: dest.to_path_buf(),
            work,
            width,
            height,
            fps,
            child: None,
            stdin: None,
            log: None,
            frames: 0,
            cancel: CancelToken::default(),
        };
        enc.spawn_sink()?; // on error, Drop removes the work directory
        Ok(enc)
    }

    /// The ffmpeg process that consumes raw frames on stdin.
    fn spawn_sink(&mut self) -> Result<()> {
        let (w, h) = self.coded_size();
        let mut cmd = self.tools.ffmpeg_cmd();
        cmd.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-s"])
            .arg(format!("{w}x{h}"))
            .arg("-framerate")
            .arg(self.fps.to_string())
            .args(["-i", "pipe:0", "-an"]);
        match &self.kind {
            Kind::Mp4(o) => {
                cmd.args(["-vf", "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p"])
                    .args(["-c:v", "libx264", "-preset", "medium"])
                    .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
                    .args(["-color_trc", "bt709", "-color_range", "tv"]);
                match o.bitrate {
                    Some(b) => cmd.arg("-b:v").arg(b.max(1000).to_string()),
                    None => cmd.args(["-crf", "18"]),
                };
                cmd.args(["-movflags", "+faststart", "-f", "mp4"]).arg(file_arg(&self.work.join("video.mp4")));
            }
            Kind::ProRes(_) => {
                cmd.args(["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"])
                    .args(["-vendor", "apl0", "-f", "mov"])
                    .arg(file_arg(&self.work.join("video.mov")));
            }
            Kind::Gif => {
                // Lossless intermediate: the palette needs two passes over the clip.
                cmd.args(["-c:v", "ffv1", "-f", "matroska"]).arg(file_arg(&self.work.join("frames.mkv")));
            }
            Kind::Png => {
                // image2 expands '%' in the whole path, so escape the directory.
                let dir = self.work.to_str().ok_or_else(|| Error::Invalid("non-UTF-8 output path".into()))?;
                let mut pattern = OsString::from("file:");
                pattern.push(dir.replace('%', "%%"));
                pattern.push("/frame_%06d.png");
                cmd.args(["-c:v", "png", "-pix_fmt", "rgba", "-f", "image2"]).arg(pattern);
            }
        }
        cmd.stdin(Stdio::piped());
        let mut child = cmd.spawn()?;
        self.log = Some(drain(child.stderr.take()));
        self.stdin = child.stdin.take();
        self.child = Some(child);
        Ok(())
    }

    fn coded_size(&self) -> (u32, u32) {
        match self.kind {
            Kind::Mp4(_) => (self.width + self.width % 2, self.height + self.height % 2),
            _ => (self.width, self.height),
        }
    }

    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    pub fn frames_written(&self) -> u64 {
        self.frames
    }

    pub fn push(&mut self, frame: &Image) -> Result<()> {
        if self.cancel.is_cancelled() {
            self.cleanup();
            return Err(Error::Cancelled);
        }
        let expected = self.width as usize * self.height as usize * 4;
        if (frame.width, frame.height) != (self.width, self.height) || frame.data.len() != expected {
            return Err(Error::Invalid(format!(
                "frame is {}x{}, encoder expects {}x{}",
                frame.width, frame.height, self.width, self.height
            )));
        }
        let bytes = match self.kind {
            Kind::Mp4(_) => prepare_video_frame(frame),
            _ => Cow::Borrowed(&frame.data[..]),
        };
        let Some(pipe) = self.stdin.as_mut() else {
            return Err(Error::Invalid("encoder is closed".into()));
        };
        if let Err(e) = pipe.write_all(&bytes) {
            // ffmpeg died; report its reason rather than "broken pipe".
            let err = self.wait_sink().err().unwrap_or(Error::Io(e));
            self.cleanup();
            return Err(err);
        }
        self.frames += 1;
        Ok(())
    }

    fn wait_sink(&mut self) -> Result<()> {
        drop(self.stdin.take());
        let Some(mut child) = self.child.take() else {
            return Err(Error::Invalid("encoder is closed".into()));
        };
        let log = self.log.take();
        wait(&mut child, log, &self.cancel, "encoding")
    }

    fn run(&self, mut cmd: Command, context: &str) -> Result<()> {
        if std::env::var_os("GRIT_TRACE").is_some() {
            eprintln!("{context}: {cmd:?}");
        }
        let mut child = cmd.spawn()?;
        let log = drain(child.stderr.take());
        wait(&mut child, Some(log), &self.cancel, context)
    }

    /// Flush, mux, and move the result into place. Returns the frame count.
    pub fn finish(mut self) -> Result<u64> {
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if self.frames == 0 {
            return Err(Error::Invalid("no frames were written".into()));
        }
        self.wait_sink()?;
        match &self.kind {
            Kind::Mp4(o) => {
                let video = self.work.join("video.mp4");
                let result = match &o.audio {
                    Some(a) => {
                        let muxed = self.work.join("muxed.mp4");
                        self.mux(&video, a, "mp4", &muxed)?;
                        muxed
                    }
                    None => video,
                };
                std::fs::rename(result, &self.dest)?;
            }
            Kind::ProRes(audio) => {
                let video = self.work.join("video.mov");
                let result = match audio {
                    Some(a) => {
                        let muxed = self.work.join("muxed.mov");
                        self.mux(&video, a, "mov", &muxed)?;
                        muxed
                    }
                    None => video,
                };
                std::fs::rename(result, &self.dest)?;
            }
            Kind::Gif => {
                let frames = self.work.join("frames.mkv");
                // Not a .png: ffmpeg would expand '%' in the directory name of an image file.
                let palette = self.work.join("palette.mkv");
                let mut cmd = self.tools.ffmpeg_cmd();
                input(&mut cmd, &frames)?;
                cmd.args(["-vf", "palettegen=stats_mode=full", "-frames:v", "1", "-c:v", "png", "-f", "matroska"])
                    .arg(file_arg(&palette));
                self.run(cmd, "building GIF palette")?;
                let gif = self.work.join("out.gif");
                let mut cmd = self.tools.ffmpeg_cmd();
                input(&mut cmd, &frames)?;
                input(&mut cmd, &palette)?;
                cmd.args(["-lavfi", "paletteuse=dither=none", "-loop", "0", "-f", "gif"]).arg(file_arg(&gif));
                self.run(cmd, "writing GIF")?;
                std::fs::rename(gif, &self.dest)?;
            }
            Kind::Png => {
                for i in 1..=self.frames {
                    let name = format!("frame_{i:06}.png");
                    std::fs::rename(self.work.join(&name), self.dest.join(&name))?;
                }
            }
        }
        Ok(self.frames)
    }

    fn mux(&self, video: &Path, audio: &AudioTrack, container: &str, out: &Path) -> Result<()> {
        let duration = self.frames as f64 / self.fps;
        // Looping, delay and trim are done on the samples here. ffmpeg's
        // `-stream_loop` and filters hung on some Windows and macOS builds.
        let decoded = self.work.join("decoded.wav");
        let mut cmd = self.tools.ffmpeg_cmd();
        input(&mut cmd, &audio.path)?;
        cmd.args(["-map", "0:a:0", "-c:a", "pcm_s16le", "-rf64", "never", "-f", "wav"]).arg(file_arg(&decoded));
        self.run(cmd, "decoding audio")?;
        let fitted = self.work.join("fitted.wav");
        std::fs::write(&fitted, crate::wav::fit(&std::fs::read(&decoded)?, audio.offset, audio.looped, duration)?)?;

        let mut cmd = self.tools.ffmpeg_cmd();
        input(&mut cmd, video)?;
        input(&mut cmd, &fitted)?;
        // The default AAC coder stalls on newer ffmpeg builds (Windows and
        // macOS CI) when the track goes from digital silence into sound.
        cmd.args(["-map", "0:v:0", "-map", "1:a:0", "-c:v", "copy"])
            .args(["-c:a", "aac", "-aac_coder", "fast", "-b:a", "192k", "-t"])
            .arg(format!("{duration:.6}"))
            .args(["-movflags", "+faststart", "-f", container])
            .arg(file_arg(out));
        self.run(cmd, "muxing audio")
    }

    /// Stop and delete everything written so far.
    pub fn cancel(mut self) {
        self.cancel.cancel();
        self.cleanup();
    }

    fn cleanup(&mut self) {
        drop(self.stdin.take());
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        // Windows refuses to delete a file that is still open, which lasts a
        // moment after a kill (longer if ffmpeg was started through a shim).
        for _ in 0..100 {
            match std::fs::remove_dir_all(&self.work) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(50)),
                _ => break,
            }
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.cleanup();
    }
}

fn wait(child: &mut Child, log: Option<JoinHandle<String>>, cancel: &CancelToken, context: &str) -> Result<()> {
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Cancelled);
        }
        if let Some(s) = child.try_wait()? {
            break s;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let stderr = log.and_then(|h| h.join().ok()).unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(Error::Ffmpeg { context: context.into(), stderr })
    }
}

/// Flatten alpha onto black and pad to even dimensions by edge replication.
fn prepare_video_frame(f: &Image) -> Cow<'_, [u8]> {
    let (w, h) = (f.width as usize, f.height as usize);
    let opaque = f.data.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    if opaque && w % 2 == 0 && h % 2 == 0 {
        return Cow::Borrowed(&f.data);
    }
    let (ew, eh) = (w + w % 2, h + h % 2);
    let mut out = Vec::with_capacity(ew * eh * 4);
    for y in 0..eh {
        let row = &f.data[y.min(h - 1) * w * 4..][..w * 4];
        for x in 0..ew {
            let p = &row[x.min(w - 1) * 4..][..4];
            let a = p[3] as u16;
            let c = |v: u8| ((v as u16 * a + 127) / 255) as u8;
            out.extend_from_slice(&[c(p[0]), c(p[1]), c(p[2]), 255]);
        }
    }
    Cow::Owned(out)
}
