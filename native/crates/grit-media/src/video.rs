use crate::tools::{drain, input, Error, Result, Tools};
use grit_types::Image;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::process::{Child, ChildStdout, Stdio};
use std::thread::JoinHandle;

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    /// Display size: rotation and pixel aspect ratio applied.
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// Seconds; 0 if the container does not say.
    pub duration: f64,
    pub codec: String,
    pub has_audio: bool,
}

/// Inspect the first real video stream (cover art is ignored).
pub fn probe(path: &Path) -> Result<VideoInfo> {
    let tools = Tools::locate()?;
    let mut cmd = tools.ffprobe_cmd();
    cmd.args(["-v", "error", "-of", "json", "-show_streams", "-show_format"]);
    input(&mut cmd, path)?;
    let out = cmd.stdout(Stdio::piped()).output()?;
    let fail = |stderr: String| Error::Ffmpeg { context: format!("probing {}", path.display()), stderr };
    if !out.status.success() {
        return Err(fail(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    let json: Value = serde_json::from_slice(&out.stdout).map_err(|e| fail(e.to_string()))?;
    let streams = json["streams"].as_array().cloned().unwrap_or_default();
    let v = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1)
        .ok_or_else(|| Error::Invalid(format!("no video stream in {}", path.display())))?;

    let num = |val: &Value| val.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| val.as_f64());
    let ratio = |val: &Value, sep: char| {
        let (n, d) = val.as_str()?.split_once(sep)?;
        let (n, d): (f64, f64) = (n.parse().ok()?, d.parse().ok()?);
        (n > 0.0 && d > 0.0).then(|| n / d)
    };
    let mut width = num(&v["width"]).unwrap_or(0.0);
    let mut height = num(&v["height"]).unwrap_or(0.0);
    width = (width * ratio(&v["sample_aspect_ratio"], ':').unwrap_or(1.0)).round();
    let rotation = v["side_data_list"]
        .as_array()
        .and_then(|l| l.iter().find_map(|d| num(&d["rotation"])))
        .or_else(|| num(&v["tags"]["rotate"]))
        .unwrap_or(0.0);
    if (rotation.round() as i64).rem_euclid(180) == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    if width < 1.0 || height < 1.0 {
        return Err(Error::Invalid(format!("unreadable video size in {}", path.display())));
    }
    Ok(VideoInfo {
        width: width as u32,
        height: height as u32,
        fps: ratio(&v["avg_frame_rate"], '/').or_else(|| ratio(&v["r_frame_rate"], '/')).unwrap_or(30.0),
        duration: num(&v["duration"]).or_else(|| num(&json["format"]["duration"])).unwrap_or(0.0),
        codec: v["codec_name"].as_str().unwrap_or("").to_string(),
        has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
    })
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ReadOptions {
    /// Fit within (width, height), keeping aspect ratio. Never upscales.
    pub max_size: Option<(u32, u32)>,
    /// Resample to this constant rate; default is the source's average rate.
    pub fps: Option<f64>,
    /// Seek this many seconds in before the first frame.
    pub start: f64,
}

/// Streams frames from a video. Constant frame rate: frame `n` is at
/// `start + n / fps()`. Dropping the reader stops ffmpeg.
pub struct FrameReader {
    info: VideoInfo,
    width: u32,
    height: u32,
    fps: f64,
    child: Child,
    stdout: ChildStdout,
    log: Option<JoinHandle<String>>,
    frames: u64,
    done: bool,
}

impl FrameReader {
    pub fn open(path: &Path, opts: ReadOptions) -> Result<FrameReader> {
        let info = probe(path)?;
        let (mut width, mut height) = (info.width, info.height);
        if let Some((mw, mh)) = opts.max_size {
            if mw == 0 || mh == 0 {
                return Err(Error::Invalid("max_size must be non-zero".into()));
            }
            let s = (mw as f64 / width as f64).min(mh as f64 / height as f64).min(1.0);
            width = ((width as f64 * s).round() as u32).clamp(1, mw);
            height = ((height as f64 * s).round() as u32).clamp(1, mh);
        }
        let fps = opts.fps.unwrap_or(info.fps);
        if !(fps.is_finite() && fps > 0.0) {
            return Err(Error::Invalid(format!("bad frame rate {fps}")));
        }
        let tools = Tools::locate()?;
        let mut cmd = tools.ffmpeg_cmd();
        if opts.start > 0.0 {
            cmd.arg("-ss").arg(format!("{:.6}", opts.start));
        }
        input(&mut cmd, path)?;
        cmd.args(["-map", "0:V:0", "-an", "-sn", "-vf"])
            .arg(format!("fps={fps},scale={width}:{height},setsar=1"))
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdout(Stdio::piped());
        let mut child = cmd.spawn()?;
        let log = Some(drain(child.stderr.take()));
        let stdout = child.stdout.take().expect("piped");
        Ok(FrameReader { info, width, height, fps, child, stdout, log, frames: 0, done: false })
    }

    pub fn info(&self) -> &VideoInfo {
        &self.info
    }
    /// Size of the frames produced.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn fps(&self) -> f64 {
        self.fps
    }

    /// The next frame, or `None` at the end of the stream.
    pub fn next_frame(&mut self) -> Result<Option<Image>> {
        if self.done {
            return Ok(None);
        }
        let mut img = Image::new(self.width, self.height);
        let mut filled = 0;
        while filled < img.data.len() {
            match self.stdout.read(&mut img.data[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        if filled == img.data.len() {
            self.frames += 1;
            return Ok(Some(img));
        }
        self.done = true;
        let status = self.child.wait()?;
        let stderr = self.log.take().and_then(|h| h.join().ok()).unwrap_or_default();
        if !status.success() || filled != 0 || self.frames == 0 {
            return Err(Error::Ffmpeg { context: "decoding video".into(), stderr });
        }
        Ok(None)
    }
}

impl Iterator for FrameReader {
    type Item = Result<Image>;
    fn next(&mut self) -> Option<Self::Item> {
        self.next_frame().transpose()
    }
}

impl Drop for FrameReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
