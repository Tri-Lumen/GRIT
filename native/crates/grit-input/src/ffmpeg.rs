//! HEIC and AVIF through the system ffmpeg. No shell is involved.

use crate::{check_size, finish, raster, Loaded, Options};
use std::io::{Cursor, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) fn load(path: &Path, kind: &str, opts: &Options) -> Result<Loaded, String> {
    // Absolute and prefixed with "file:", so a name can never be read as an
    // option or a protocol.
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    let mut input = std::ffi::OsString::from("file:");
    input.push(&abs);

    // The largest "ispe" box is the full picture. Builds of ffmpeg without HEIF
    // tile support return one tile, which must not pass as the image.
    let declared = largest_ispe(&std::fs::read(path).map_err(|e| e.to_string())?);
    if let Some((w, h)) = declared {
        check_size(w.into(), h.into(), opts)?;
    }

    let program = opts.ffmpeg.as_deref().unwrap_or(Path::new("ffmpeg"));
    let mut cmd = Command::new(program);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(["-protocol_whitelist", "file,pipe", "-max_pixels"])
        .arg(opts.max_pixels.min(i32::MAX as u64).to_string())
        // Force the MP4/HEIF demuxer so content cannot select a playlist format.
        .args(["-f", "mov", "-i"])
        .arg(&input)
        .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // no console

    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{kind} files need ffmpeg, which was not found"),
        _ => format!("could not run ffmpeg: {e}"),
    })?;
    let cap = opts.max_pixels.saturating_mul(8);
    let out = drain(child.stdout.take(), cap);
    let err = drain(child.stderr.take(), 1 << 16);
    let start = Instant::now();
    let status = loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) => break s,
            None if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("ffmpeg timed out decoding the {kind} file"));
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };
    let png = out.join().map_err(|_| "reading from ffmpeg failed")?;
    let log = err.join().map_err(|_| "reading from ffmpeg failed")?;
    if !status.success() || png.is_empty() {
        let log = String::from_utf8_lossy(&log);
        let last = log.lines().last().unwrap_or("no output");
        return Err(format!("this ffmpeg cannot decode the {kind} file: {last}"));
    }

    let mut reader = image::ImageReader::new(Cursor::new(png));
    reader.set_format(image::ImageFormat::Png);
    let (img, mut meta) = raster::decode(reader, opts)?;
    if let Some((w, h)) = declared {
        let (long, short) = (w.max(h), w.min(h));
        // A few pixels of slack for codecs that pad to block sizes.
        if img.width().max(img.height()) + 64 < long || img.width().min(img.height()) + 64 < short {
            return Err(format!(
                "this ffmpeg only decodes part of the {kind} file ({}x{} of {w}x{h}); a newer version is needed",
                img.width(),
                img.height()
            ));
        }
    }
    meta.bit_depth = None;
    if let Ok(file) = std::fs::File::open(path) {
        if let Ok(exif) = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file)) {
            raster::fill_from_exif(&exif, &mut meta);
        }
    }
    meta.notes.push(format!("{kind} decoded by ffmpeg; colour profile and rotation are as ffmpeg applies them"));
    Ok(finish(img, kind, meta, opts))
}

/// Read a pipe on its own thread so the child never blocks on a full buffer.
fn drain(pipe: Option<impl Read + Send + 'static>, cap: u64) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.by_ref().take(cap).read_to_end(&mut buf);
            let _ = std::io::copy(&mut pipe, &mut std::io::sink());
        }
        buf
    })
}

fn largest_ispe(data: &[u8]) -> Option<(u32, u32)> {
    // Box layout: "ispe", version/flags, width, height.
    data.windows(16)
        .filter(|w| &w[..4] == b"ispe" && w[4..8] == [0; 4])
        .map(|w| {
            let n = |i| u32::from_be_bytes([w[i], w[i + 1], w[i + 2], w[i + 3]]);
            (n(8), n(12))
        })
        .max_by_key(|&(w, h)| u64::from(w) * u64::from(h))
}
