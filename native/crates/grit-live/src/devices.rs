//! Capture device enumeration.

use crate::proc::{drain, end, ffmpeg, strings, Os};
use crate::{Error, Result};
use grit_media::Tools;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Video,
    Audio,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Pass this to [`crate::CameraSource::Device`] or
    /// [`crate::AudioSource::Microphone`].
    pub id: String,
    /// Human-readable label.
    pub name: String,
    pub kind: DeviceKind,
}

impl Device {
    /// Whether the device looks like it carries the computer's own output
    /// (a PulseAudio monitor, "Stereo Mix", or a virtual loopback driver).
    pub fn is_loopback(&self) -> bool {
        let n = self.name.to_lowercase();
        self.kind == DeviceKind::Audio
            && (self.id.ends_with(".monitor")
                || [
                    "stereo mix",
                    "what u hear",
                    "monitor of",
                    "blackhole",
                    "soundflower",
                    "loopback",
                    "cable output",
                    "virtual-audio-capturer",
                ]
                .iter()
                .any(|k| n.contains(k)))
    }
}

/// List capture devices. Blocks while ffmpeg queries the drivers (up to ten
/// seconds); no device is opened.
pub fn list_devices(kind: DeviceKind) -> Result<Vec<Device>> {
    let tools = Tools::locate()?;
    let os = Os::current();
    let out = run(&tools, &list_args(os, kind))?;
    let devices = match os {
        Os::Windows => parse_dshow(&out.stderr),
        Os::Mac => parse_avfoundation(&out.stderr),
        Os::Linux => {
            if out.ok {
                parse_sources(&out.stdout, kind)
            } else {
                return Err(Error::Ffmpeg { context: "listing devices".into(), stderr: out.stderr });
            }
        }
    };
    Ok(devices.into_iter().filter(|d| d.kind == kind).collect())
}

/// [`list_devices`] on a background thread.
pub fn list_devices_async(kind: DeviceKind) -> mpsc::Receiver<Result<Vec<Device>>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(list_devices(kind));
    });
    rx
}

fn list_args(os: Os, kind: DeviceKind) -> Vec<String> {
    match os {
        Os::Windows => strings(&["-list_devices", "true", "-f", "dshow", "-i", "dummy"]),
        Os::Mac => strings(&["-f", "avfoundation", "-list_devices", "true", "-i", ""]),
        Os::Linux => strings(&[
            "-sources",
            match kind {
                DeviceKind::Video => "v4l2",
                DeviceKind::Audio => "pulse",
            },
        ]),
    }
}

struct Output {
    ok: bool,
    stdout: String,
    stderr: String,
}

fn run(tools: &Tools, args: &[String]) -> Result<Output> {
    let mut child = ffmpeg(tools).args(args).stdout(Stdio::piped()).spawn()?;
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if Instant::now() > deadline {
            end(child);
            return Err(Error::Invalid("timed out listing capture devices".into()));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    Ok(Output {
        ok: status.success(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
    })
}

/// Drop a leading `[component @ address] ` log prefix.
fn unprefix(line: &str) -> &str {
    match line.strip_prefix('[').and_then(|l| l.split_once("] ")) {
        Some((head, rest)) if head.contains('@') => rest,
        _ => line,
    }
}

/// Handles both the sectioned listing (ffmpeg 4) and the `"name" (video)` one.
fn parse_dshow(text: &str) -> Vec<Device> {
    let mut out: Vec<Device> = Vec::new();
    let mut section = None;
    let mut last = 0..0; // entries the next "Alternative name" belongs to
    for line in text.lines() {
        let body = unprefix(line.trim_end()).trim_start();
        if body.starts_with("DirectShow video devices") {
            section = Some(DeviceKind::Video);
        } else if body.starts_with("DirectShow audio devices") {
            section = Some(DeviceKind::Audio);
        } else if let Some(alt) = body.strip_prefix("Alternative name ") {
            let alt = alt.trim().trim_matches('"');
            // ':' separates streams in dshow's input syntax.
            if !alt.is_empty() && !alt.contains(':') {
                out[last.clone()].iter_mut().for_each(|d| d.id = alt.to_string());
            }
            last = 0..0;
        } else if let Some((name, tail)) =
            body.strip_prefix('"').and_then(|r| r.rsplit_once('"'))
        {
            let tail = tail.trim();
            let kinds: Vec<DeviceKind> = if tail.is_empty() {
                section.into_iter().collect()
            } else {
                [("video", DeviceKind::Video), ("audio", DeviceKind::Audio)]
                    .into_iter()
                    .filter(|(k, _)| tail.contains(k))
                    .map(|(_, v)| v)
                    .collect()
            };
            let start = out.len();
            out.extend(kinds.into_iter().map(|kind| Device {
                id: name.to_string(),
                name: name.to_string(),
                kind,
            }));
            last = start..out.len();
        }
    }
    out
}

fn parse_avfoundation(text: &str) -> Vec<Device> {
    let mut out = Vec::new();
    let mut section = None;
    for line in text.lines() {
        let body = unprefix(line.trim_end()).trim_start();
        if body.starts_with("AVFoundation video devices") {
            section = Some(DeviceKind::Video);
        } else if body.starts_with("AVFoundation audio devices") {
            section = Some(DeviceKind::Audio);
        } else if let (Some(kind), Some((index, name))) =
            (section, body.strip_prefix('[').and_then(|r| r.split_once("] ")))
        {
            if !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()) {
                out.push(Device { id: index.to_string(), name: name.to_string(), kind });
            }
        }
    }
    out
}

/// `ffmpeg -sources`: `  id [name]`, `*` marking the default, and on newer
/// builds a trailing `(video)` / `(audio)`.
fn parse_sources(text: &str, kind: DeviceKind) -> Vec<Device> {
    text.lines()
        .skip_while(|l| !l.starts_with("Auto-detected sources"))
        .skip(1)
        .filter_map(|line| {
            let line = line.strip_prefix('*').unwrap_or(line).trim();
            let (id, rest) = line.split_once(" [")?;
            let (name, _) = rest.rsplit_once(']')?;
            (!id.is_empty()).then(|| Device { id: id.to_string(), name: name.to_string(), kind })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, name: &str, kind: DeviceKind) -> Device {
        Device { id: id.into(), name: name.into(), kind }
    }
    use DeviceKind::{Audio, Video};

    #[test]
    fn dshow_sectioned_and_suffixed() {
        let old = r#"[dshow @ 000001] DirectShow video devices (some may be both video and audio devices)
[dshow @ 000001]  "Integrated Camera"
[dshow @ 000001]     Alternative name "@device_pnp_\\?\usb#vid_04f2#global"
[dshow @ 000001] DirectShow audio devices
[dshow @ 000001]  "Microphone (Realtek Audio)"
[dshow @ 000001]     Alternative name "@device_cm_{33D9A762}\wave_{1}"
dummy: Immediate exit requested
"#;
        let new = "[dshow @ 01] \"Integrated Camera\" (video)\r\n\
[dshow @ 01]   Alternative name \"@device_pnp_\\\\?\\usb#vid_04f2#global\"\r\n\
[dshow @ 01] \"Microphone (Realtek Audio)\" (audio)\r\n\
[dshow @ 01]   Alternative name \"@device_cm_{33D9A762}\\wave_{1}\"\r\n\
[dshow @ 01] \"Ghost\" (none)\r\n\
dummy: Immediate exit requested\r\n";
        let want = vec![
            dev(r"@device_pnp_\\?\usb#vid_04f2#global", "Integrated Camera", Video),
            dev(r"@device_cm_{33D9A762}\wave_{1}", "Microphone (Realtek Audio)", Audio),
        ];
        assert_eq!(parse_dshow(old), want);
        assert_eq!(parse_dshow(new), want);
    }

    #[test]
    fn avfoundation() {
        let text = "[AVFoundation indev @ 0x7f8] AVFoundation video devices:
[AVFoundation indev @ 0x7f8] [0] FaceTime HD Camera
[AVFoundation indev @ 0x7f8] [1] Capture screen 0
[AVFoundation indev @ 0x7f8] AVFoundation audio devices:
[AVFoundation indev @ 0x7f8] [0] BlackHole 2ch
: Input/output error
";
        let got = parse_avfoundation(text);
        assert_eq!(got[0], dev("0", "FaceTime HD Camera", Video));
        assert_eq!(got[1], dev("1", "Capture screen 0", Video));
        assert_eq!(got[2], dev("0", "BlackHole 2ch", Audio));
        assert!(got[2].is_loopback() && !got[0].is_loopback());
    }

    #[test]
    fn ffmpeg_sources() {
        let v = "Auto-detected sources for video4linux2,v4l2:
  /dev/video0 [HD Webcam: HD Webcam]
";
        assert_eq!(parse_sources(v, Video), vec![dev("/dev/video0", "HD Webcam: HD Webcam", Video)]);
        let a = "Auto-detected sources for pulse:
* alsa_input.pci-0000.analog-stereo [Built-in Audio Analog Stereo] (audio)
  alsa_output.pci-0000.analog-stereo.monitor [Monitor of Built-in Audio] (audio)
";
        let got = parse_sources(a, Audio);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "alsa_input.pci-0000.analog-stereo");
        assert!(!got[0].is_loopback() && got[1].is_loopback());
        assert!(parse_sources("Cannot list sources: Function not implemented\n", Audio).is_empty());
    }
}
