//! Webcam capture.

use crate::proc::{strings, Os, Proc};
use crate::{lock, Error, Notify, Result, Status};
use grit_types::Image;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CameraSource {
    /// A [`crate::Device::id`] from [`crate::list_devices`].
    Device(String),
    /// ffmpeg's moving test card, for use without a camera.
    TestPattern,
}

/// How a camera whose shape differs from the requested size is fitted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// Fill the frame, cropping the overflow.
    #[default]
    Cover,
    /// Show everything, padded with black.
    Contain,
}

#[derive(Clone, Debug)]
pub struct CameraConfig {
    pub source: CameraSource,
    /// Size of every delivered frame, 1..=4096 each.
    pub width: u32,
    pub height: u32,
    /// Maximum delivery rate, 1..=120. Also the rate requested on macOS.
    pub fps: u32,
    pub fit: Fit,
    /// Called after each new frame.
    pub notify: Option<Notify>,
}

impl CameraConfig {
    pub fn new(source: CameraSource) -> Self {
        CameraConfig { source, width: 640, height: 480, fps: 30, fit: Fit::Cover, notify: None }
    }
}

#[derive(Default)]
struct Slot {
    frame: Mutex<Option<Image>>,
    count: AtomicU64,
}

/// A running capture. Dropping it stops ffmpeg and releases the camera.
pub struct Camera {
    proc: Proc,
    slot: Arc<Slot>,
}

impl Camera {
    /// Returns immediately; the device is opened in the background and problems
    /// with it show up in [`Camera::status`].
    pub fn start(config: CameraConfig) -> Result<Camera> {
        let args = video_args(Os::current(), &config)?;
        let slot = Arc::new(Slot::default());
        let out = slot.clone();
        let (w, h, notify) = (config.width, config.height, config.notify.clone());
        let end = config.notify;
        let proc = Proc::start(
            "grit-camera",
            move |_| Ok(args),
            move |mut stdout, shared| {
                while let Some(img) = read_frame(&mut stdout, w, h) {
                    if shared.stopping() {
                        break;
                    }
                    // Newest wins: an untaken frame is replaced.
                    *lock(&out.frame) = Some(img);
                    out.count.fetch_add(1, Ordering::SeqCst);
                    shared.set_running();
                    if let Some(n) = &notify {
                        n.call();
                    }
                }
            },
            move || {
                if let Some(n) = end {
                    n.call();
                }
            },
        )?;
        Ok(Camera { proc, slot })
    }

    /// Take the newest frame, or `None` if nothing new arrived since last time.
    pub fn latest_frame(&self) -> Option<Image> {
        lock(&self.slot.frame).take()
    }

    /// Frames received so far, including ones that were replaced before being taken.
    pub fn frames_received(&self) -> u64 {
        self.slot.count.load(Ordering::SeqCst)
    }

    pub fn status(&self) -> Status {
        self.proc.status()
    }
}

/// One whole RGBA frame, or `None` at the end of the stream.
fn read_frame(r: &mut impl Read, width: u32, height: u32) -> Option<Image> {
    let mut img = Image::new(width, height);
    r.read_exact(&mut img.data).ok()?;
    Some(img)
}

fn video_args(os: Os, c: &CameraConfig) -> Result<Vec<String>> {
    let (w, h, fps) = (c.width, c.height, c.fps);
    if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) || !(1..=120).contains(&fps) {
        return Err(Error::Invalid(format!("bad capture size or rate: {w}x{h} @ {fps}")));
    }
    let bad = |id: &str| Error::Invalid(format!("not a camera id: {id:?}"));
    let mut a = strings(&["-fflags", "nobuffer", "-flags", "low_delay"]);
    match &c.source {
        CameraSource::TestPattern => {
            a.extend(strings(&["-re", "-f", "lavfi", "-i"]));
            a.push(format!("testsrc=size={w}x{h}:rate={fps}"));
        }
        CameraSource::Device(id) => {
            if id.is_empty() || id.contains('\0') {
                return Err(bad(id));
            }
            match os {
                Os::Windows => {
                    if id.contains(':') {
                        return Err(bad(id));
                    }
                    a.extend(strings(&["-f", "dshow", "-rtbufsize", "64M", "-i"]));
                    a.push(format!("video={id}"));
                }
                Os::Mac => {
                    if id.contains(':') {
                        return Err(bad(id));
                    }
                    a.extend(strings(&["-f", "avfoundation", "-framerate"]));
                    a.push(fps.to_string());
                    a.push("-i".into());
                    a.push(format!("{id}:none"));
                }
                Os::Linux => {
                    if !id.starts_with("/dev/") {
                        return Err(bad(id));
                    }
                    a.extend(strings(&["-f", "v4l2", "-i"]));
                    a.push(id.clone());
                }
            }
        }
    }
    let fit = match c.fit {
        Fit::Cover => format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}"),
        Fit::Contain => format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2"
        ),
    };
    a.extend(strings(&["-an", "-sn", "-vf"]));
    a.push(format!("fps={fps},{fit},setsar=1"));
    a.extend(strings(&["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"]));
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn input(os: Os, id: &str) -> Vec<String> {
        let a = video_args(os, &CameraConfig::new(CameraSource::Device(id.into()))).unwrap();
        let from = a.iter().position(|s| s == "-f").unwrap();
        let to = a.iter().position(|s| s == "-i").unwrap() + 2;
        a[from..to].to_vec()
    }

    #[test]
    fn arguments_per_os() {
        assert_eq!(
            input(Os::Windows, "Integrated Camera"),
            ["-f", "dshow", "-rtbufsize", "64M", "-i", "video=Integrated Camera"]
        );
        assert_eq!(input(Os::Mac, "0"), ["-f", "avfoundation", "-framerate", "30", "-i", "0:none"]);
        assert_eq!(input(Os::Linux, "/dev/video0"), ["-f", "v4l2", "-i", "/dev/video0"]);
    }

    #[test]
    fn bad_config_is_rejected() {
        let dev = |os, id: &str| video_args(os, &CameraConfig::new(CameraSource::Device(id.into())));
        assert!(dev(Os::Linux, "http://example.com/x").is_err());
        assert!(dev(Os::Windows, "a:audio=b").is_err());
        assert!(dev(Os::Mac, "").is_err());
        let mut c = CameraConfig::new(CameraSource::TestPattern);
        c.width = 0;
        assert!(Camera::start(c).is_err());
    }

    #[test]
    fn frames_split_across_reads_and_truncation() {
        struct Trickle(Vec<u8>, usize);
        impl Read for Trickle {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                let n = 3.min(b.len()).min(self.0.len() - self.1);
                b[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
                self.1 += n;
                Ok(n)
            }
        }
        let mut r = Trickle((0..40).collect(), 0); // two 2x2 frames and a partial
        assert_eq!(read_frame(&mut r, 2, 2).unwrap().data[0], 0);
        assert_eq!(read_frame(&mut r, 2, 2).unwrap().data[0], 16);
        assert!(read_frame(&mut r, 2, 2).is_none());
    }

    fn wait_for(mut f: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < end, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn test_pattern_delivers_newest_and_stops_on_drop() {
        let notified = Arc::new(AtomicU64::new(0));
        let n = notified.clone();
        let mut c = CameraConfig::new(CameraSource::TestPattern);
        (c.width, c.height) = (64, 48);
        c.notify = Some(Notify::new(move || {
            n.fetch_add(1, Ordering::SeqCst);
        }));
        let cam = Camera::start(c).unwrap();
        wait_for(|| cam.frames_received() >= 5);
        let img = cam.latest_frame().unwrap();
        assert_eq!((img.width, img.height, img.data.len()), (64, 48, 64 * 48 * 4));
        assert!(img.data.chunks(4).all(|p| p[3] == 255));
        assert!(img.data.chunks(4).any(|p| p[..3] != img.data[..3]));
        assert_eq!(cam.status(), Status::Running);
        assert!(notified.load(Ordering::SeqCst) >= 4);
        let pid = cam.proc.pid().unwrap();
        let slot = Arc::downgrade(&cam.slot);
        let t = Instant::now();
        drop(cam);
        assert!(t.elapsed() < Duration::from_secs(1));
        // The worker thread exits, releasing its handle on the frame slot.
        wait_for(|| slot.strong_count() == 0);
        if cfg!(target_os = "linux") {
            assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        }
    }

    #[test]
    fn missing_device_reports_failure() {
        let id = match Os::current() {
            Os::Linux => "/dev/video-grit-missing",
            _ => "999",
        };
        let cam = Camera::start(CameraConfig::new(CameraSource::Device(id.into()))).unwrap();
        wait_for(|| matches!(cam.status(), Status::Failed(_)));
        assert!(cam.latest_frame().is_none());
    }

    #[test]
    fn immediate_drop_is_clean() {
        for _ in 0..5 {
            let cam = Camera::start(CameraConfig::new(CameraSource::TestPattern)).unwrap();
            let slot = Arc::downgrade(&cam.slot);
            drop(cam);
            wait_for(|| slot.strong_count() == 0);
        }
    }
}
