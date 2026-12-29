//! A virtual camera through v4l2loopback: set the output format, then
//! `write()` whole frames. Layouts and ioctl numbers follow
//! `linux/videodev2.h`.

use crate::{pixels, Backend, Error, Protocol, Result, Support};
use grit_types::Image;
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const HINT: &str = "no free v4l2loopback device (try: sudo modprobe v4l2loopback exclusive_caps=1 card_label=GRIT)";

const BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const CAP_VIDEO_OUTPUT: u32 = 0x2;
const CAP_DEVICE_CAPS: u32 = 0x8000_0000;
const FIELD_NONE: u32 = 1;
const COLORSPACE_SRGB: u32 = 8;
const YUYV: u32 = u32::from_le_bytes(*b"YUYV");

#[repr(C)]
struct Capability {
    driver: [u8; 16],
    card: [u8; 32],
    bus_info: [u8; 32],
    version: u32,
    capabilities: u32,
    device_caps: u32,
    reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PixFormat {
    width: u32,
    height: u32,
    pixelformat: u32,
    field: u32,
    bytesperline: u32,
    sizeimage: u32,
    colorspace: u32,
    private: u32,
    flags: u32,
    ycbcr_enc: u32,
    quantization: u32,
    xfer_func: u32,
}

#[repr(C)]
union FormatUnion {
    pix: PixFormat,
    raw: [u8; 200],
    // the kernel's union holds pointers, which sets its alignment
    align: [usize; 0],
}

#[repr(C)]
struct Format {
    kind: u32,
    fmt: FormatUnion,
}

/// `_IOC` as in `asm-generic/ioctl.h`.
const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | ((b'V' as u32) << 8) | nr
}
const QUERYCAP: u32 = ioc(2, 0, size_of::<Capability>());
const G_FMT: u32 = ioc(3, 4, size_of::<Format>());
const S_FMT: u32 = ioc(3, 5, size_of::<Format>());

/// # Safety
/// `T` must be the argument type that `request` encodes.
unsafe fn ioctl<T>(file: &File, request: u32, arg: &mut T) -> std::io::Result<()> {
    loop {
        if libc::ioctl(file.as_raw_fd(), request as _, arg as *mut T) >= 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Opens `path` if it takes video output; returns `(file, driver, card)`.
fn probe(path: &Path) -> Option<(File, String, String)> {
    let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
    // SAFETY: all-integer struct, for which zero is valid.
    let mut cap: Capability = unsafe { std::mem::zeroed() };
    // SAFETY: QUERYCAP writes a `Capability`.
    unsafe { ioctl(&file, QUERYCAP, &mut cap) }.ok()?;
    let caps = if cap.capabilities & CAP_DEVICE_CAPS != 0 { cap.device_caps } else { cap.capabilities };
    (caps & CAP_VIDEO_OUTPUT != 0).then(|| (file, text(&cap.driver), text(&cap.card)))
}

/// Devices held by senders in this process.
static CLAIMED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn claimed() -> std::sync::MutexGuard<'static, BTreeSet<PathBuf>> {
    CLAIMED.lock().unwrap_or_else(|e| e.into_inner())
}

/// The device to use: `$GRIT_V4L2_DEVICE`, else a free loopback, preferring the
/// one whose card label is `name`.
fn find(name: &str, taken: &BTreeSet<PathBuf>) -> Result<(PathBuf, File, String)> {
    if let Some(path) = std::env::var_os("GRIT_V4L2_DEVICE").map(PathBuf::from) {
        if taken.contains(&path) {
            return Err(Error::Unsupported(format!("{} is already in use", path.display())));
        }
        return probe(&path)
            .map(|(file, _, card)| (path.clone(), file, card))
            .ok_or_else(|| Error::Unsupported(format!("{} is not a video output device", path.display())));
    }
    let mut paths: Vec<PathBuf> = std::fs::read_dir("/sys/class/video4linux")
        .map(|d| d.flatten().map(|e| Path::new("/dev").join(e.file_name())).collect())
        .unwrap_or_default();
    paths.sort();
    let mut found = None;
    for path in paths.into_iter().filter(|p| !taken.contains(p)) {
        let Some((file, driver, card)) = probe(&path) else { continue };
        // real output hardware is left alone
        if driver != "v4l2 loopback" {
            continue;
        }
        if card == name {
            return Ok((path, file, card));
        }
        found.get_or_insert((path, file, card));
    }
    found.ok_or_else(|| Error::Unsupported(HINT.into()))
}

/// What the driver settled on.
#[derive(Clone, Copy)]
struct Negotiated {
    width: u32,
    height: u32,
    stride: usize,
    len: usize,
}

fn accept(p: PixFormat) -> Result<Negotiated> {
    let side = 1..=crate::MAX_SIDE + 1;
    let ok = p.pixelformat == YUYV && side.contains(&p.width) && p.width.is_multiple_of(2) && side.contains(&p.height);
    let stride = (p.bytesperline as usize).max(p.width as usize * 2);
    let needed = ok.then(|| stride.checked_mul(p.height as usize)).flatten();
    match needed {
        Some(needed) if stride <= 1 << 17 && needed <= 1 << 30 => Ok(Negotiated {
            width: p.width,
            height: p.height,
            stride,
            len: needed.max((p.sizeimage as usize).min(1 << 30)),
        }),
        _ => Err(Error::Backend(format!(
            "the camera is fixed at an unusable format ({}x{}, {:?})",
            p.width,
            p.height,
            text(&p.pixelformat.to_le_bytes())
        ))),
    }
}

/// Asks for `width` x `height`. The driver may answer with another size, or
/// refuse because a viewer has locked the format; either way the frame is then
/// fitted into what it has.
fn negotiate(file: &File, width: u32, height: u32) -> Result<Negotiated> {
    let width = width + width % 2;
    let pix = PixFormat {
        width,
        height,
        pixelformat: YUYV,
        field: FIELD_NONE,
        bytesperline: width * 2,
        sizeimage: width * 2 * height,
        colorspace: COLORSPACE_SRGB,
        ..Default::default()
    };
    let mut format = Format { kind: BUF_TYPE_VIDEO_OUTPUT, fmt: FormatUnion { raw: [0; 200] } };
    format.fmt.pix = pix;
    // SAFETY: S_FMT and G_FMT read and write a `Format`.
    unsafe {
        if let Err(refused) = ioctl(file, S_FMT, &mut format) {
            ioctl(file, G_FMT, &mut format).map_err(|_| Error::Backend(format!("setting the format: {refused}")))?;
        }
        accept(format.fmt.pix)
    }
}

pub struct Camera {
    path: PathBuf,
    file: Option<File>,
    name: String,
    /// The source size last negotiated for, and the result.
    format: Option<((u32, u32), Negotiated)>,
    scratch: Vec<u8>,
}

impl Backend for Camera {
    fn publish(&mut self, frame: &Image) -> Result<()> {
        let source = (frame.width, frame.height);
        let negotiated = match self.format {
            Some((size, n)) if size == source => n,
            _ => {
                // a new size needs a new handle: the driver pins the old format
                if self.format.take().is_some() {
                    self.file = None;
                }
                if self.file.is_none() {
                    let opened = probe(&self.path);
                    self.file = Some(opened.ok_or_else(|| Error::Backend("the camera went away".into()))?.0);
                }
                let Some(file) = &self.file else { return Ok(()) };
                let n = negotiate(file, source.0, source.1)?;
                self.format = Some((source, n));
                n
            }
        };
        let out = pixels::refill(&mut self.scratch, negotiated.len)?;
        pixels::yuyv(frame, negotiated.width, negotiated.height, negotiated.stride, out);
        let Some(file) = &mut self.file else { return Ok(()) };
        // One write is one frame, so a partial write is not resumed.
        let wrote = file.write(out);
        match wrote {
            Ok(n) if n >= negotiated.stride * negotiated.height as usize => Ok(()),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => Ok(()),
            other => {
                // reopen next time, in case the device was reloaded
                (self.format, self.file) = (None, None);
                Err(Error::Backend(match other {
                    Ok(n) => format!("the camera took only {n} bytes of a frame"),
                    Err(e) => format!("writing to the camera: {e}"),
                }))
            }
        }
    }

    fn name(&self) -> String {
        self.name.clone()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.file = None;
        claimed().remove(&self.path);
    }
}

pub fn support() -> Support {
    let taken = claimed().clone();
    let (available, detail) = match find("", &taken) {
        Ok((path, _, card)) => (true, format!("virtual camera \"{card}\" at {}", path.display())),
        Err(e) => (false, e.to_string()),
    };
    Support { available, protocol: Protocol::V4l2Loopback, detail }
}

pub fn open(name: &str) -> Result<Camera> {
    let mut taken = claimed();
    let (path, file, card) = find(name, &taken)?;
    taken.insert(path.clone());
    Ok(Camera { path, file: Some(file), name: card, format: None, scratch: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values printed by a C program including `linux/videodev2.h` on x86_64.
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn abi_matches_the_kernel_header() {
        assert_eq!(size_of::<Capability>(), 104);
        assert_eq!(size_of::<Format>(), 208);
        assert_eq!(std::mem::offset_of!(Format, fmt), 8);
        assert_eq!(size_of::<PixFormat>(), 48);
        assert_eq!(std::mem::offset_of!(Capability, capabilities), 84);
        assert_eq!((QUERYCAP, G_FMT, S_FMT), (0x8068_5600, 0xC0D0_5604, 0xC0D0_5605));
        assert_eq!(YUYV, 0x5659_5559);
    }

    #[test]
    fn driver_answers_are_checked() {
        let good = PixFormat { width: 640, height: 480, pixelformat: YUYV, ..Default::default() };
        let n = accept(good).unwrap();
        assert_eq!((n.stride, n.len), (1280, 614400));
        for bad in [
            PixFormat { width: 0, ..good },
            PixFormat { width: 641, ..good },
            PixFormat { height: u32::MAX, ..good },
            PixFormat { bytesperline: u32::MAX, ..good },
            PixFormat { pixelformat: 0, ..good },
        ] {
            assert!(accept(bad).is_err());
        }
    }

    #[test]
    fn a_non_video_file_is_not_a_camera() {
        assert!(probe(Path::new("/dev/null")).is_none());
    }
}
