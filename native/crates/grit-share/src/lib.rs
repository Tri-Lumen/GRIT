//! Publishes rendered frames to other applications for live use: Spout on
//! Windows, Syphon on macOS, a v4l2loopback virtual camera on Linux.
//!
//! ```no_run
//! # use grit_types::Image;
//! let mut sender = grit_share::Sender::new("GRIT")?;
//! sender.send(&Image::filled(640, 480, [255, 0, 0, 255]))?;
//! // dropping the sender withdraws it
//! # Ok::<(), grit_share::Error>(())
//! ```
//!
//! [`Sender::send`] copies the frame and returns; a worker thread publishes it.
//! If the worker is busy, only the newest frame is kept.
//!
//! * **Windows (Spout):** BGRA8 D3D11 shared texture on the default adapter,
//!   registered the way the Spout2 SDK does it. A receiver running on a
//!   different GPU cannot open the texture. A taken name gets `_1`, `_2`, ...
//!   appended; see [`Sender::name`].
//! * **macOS (Syphon):** `Syphon.framework` is loaded at run time, from
//!   `$GRIT_SYPHON_FRAMEWORK` (path to the `.framework`), the app bundle's
//!   `Contents/Frameworks`, or `Library/Frameworks`. It is not shipped here.
//!   Receivers started after the sender find it only if the process's main
//!   run loop is running, as it is in any windowed app.
//! * **Linux (v4l2loopback):** needs the kernel module, e.g.
//!   `sudo modprobe v4l2loopback exclusive_caps=1 card_label=GRIT`. Frames are
//!   YUYV, so colour is halved horizontally, and alpha is composited over black.
//!   `$GRIT_V4L2_DEVICE` picks a device. The camera keeps the name given to the
//!   module; the sender name only chooses between several loopback devices.

mod pixels;
#[cfg(any(windows, test))]
mod spout_registry;

#[cfg(windows)]
#[path = "spout.rs"]
mod backend;
#[cfg(target_os = "macos")]
#[path = "syphon.rs"]
mod backend;
#[cfg(all(
    target_os = "linux",
    any(
        target_arch = "x86",
        target_arch = "x86_64",
        target_arch = "arm",
        target_arch = "aarch64",
        target_arch = "riscv64"
    )
))]
#[path = "v4l2.rs"]
mod backend;
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        target_os = "linux",
        any(
            target_arch = "x86",
            target_arch = "x86_64",
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "riscv64"
        )
    )
)))]
#[path = "unsupported.rs"]
mod backend;

use grit_types::Image;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

/// Largest accepted frame side (the Direct3D 11 and Metal texture limit).
pub const MAX_SIDE: u32 = 16384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Spout,
    Syphon,
    V4l2Loopback,
    None,
}

/// Whether frames can be shared on this machine right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Support {
    pub available: bool,
    pub protocol: Protocol,
    /// Human-readable: what would be used, or why nothing can be.
    pub detail: String,
}

/// Probes the system. Not free (it opens devices or libraries), so call it when
/// building UI, not every frame.
pub fn support() -> Support {
    backend::support()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Sharing is not possible here.
    Unsupported(String),
    /// Zero-sized, larger than [`MAX_SIDE`], or the data length does not match.
    BadFrame { width: u32, height: u32, len: usize },
    /// The operating system or driver refused something.
    Backend(String),
    /// The worker thread is gone; make a new sender.
    Stopped,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unsupported(why) => write!(f, "frame sharing unsupported: {why}"),
            Error::BadFrame { width, height, len } => {
                write!(f, "bad frame: {width}x{height} with {len} bytes")
            }
            Error::Backend(why) => write!(f, "frame sharing failed: {why}"),
            Error::Stopped => f.write_str("frame sharing has stopped"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// One platform's publisher. Created, used and dropped on the worker thread.
trait Backend {
    fn publish(&mut self, frame: &Image) -> Result<()>;
    /// The name receivers see.
    fn name(&self) -> String;
}

#[derive(Default)]
struct State {
    pending: Option<Image>,
    spare: Option<Image>,
    stop: bool,
    dead: bool,
    error: Option<Error>,
    name: String,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A live output. Dropping it withdraws it from receivers.
pub struct Sender {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Sender {
    pub fn new(name: &str) -> Result<Sender> {
        let name = name.to_owned();
        Self::spawn(move || backend::open(&name))
    }

    fn spawn<B: Backend>(open: impl FnOnce() -> Result<B> + Send + 'static) -> Result<Sender> {
        let shared = Arc::new(Shared::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let theirs = shared.clone();
        let worker = std::thread::Builder::new()
            .name("grit-share".into())
            .spawn(move || match open() {
                Ok(backend) => {
                    theirs.lock().name = backend.name();
                    let _ = ready_tx.send(Ok(()));
                    run(&theirs, backend);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| Error::Backend(e.to_string()))?;
        ready_rx.recv().map_err(|_| Error::Stopped)??;
        Ok(Sender { shared, worker: Some(worker) })
    }

    /// Queues a copy of `frame` and returns without waiting for any receiver.
    /// Failures while publishing show up in [`Sender::last_error`].
    pub fn send(&mut self, frame: &Image) -> Result<()> {
        let bad = Error::BadFrame { width: frame.width, height: frame.height, len: frame.data.len() };
        if !valid(frame) {
            return Err(bad);
        }
        let mut copy = {
            let mut state = self.shared.lock();
            if state.dead {
                return Err(Error::Stopped);
            }
            state.spare.take().unwrap_or_else(|| Image::new(0, 0))
        };
        (copy.width, copy.height) = (frame.width, frame.height);
        pixels::refill(&mut copy.data, frame.data.len())?.copy_from_slice(&frame.data);
        let mut state = self.shared.lock();
        if let Some(dropped) = state.pending.replace(copy) {
            state.spare = Some(dropped);
        }
        drop(state);
        self.shared.wake.notify_one();
        Ok(())
    }

    /// The error from the most recently published frame, if it failed.
    pub fn last_error(&self) -> Option<Error> {
        self.shared.lock().error.clone()
    }

    /// The name receivers see. On Windows it can differ from the one asked for,
    /// and is settled only once the first frame has been published.
    pub fn name(&self) -> String {
        self.shared.lock().name.clone()
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn valid(frame: &Image) -> bool {
    let side = 1..=MAX_SIDE;
    side.contains(&frame.width)
        && side.contains(&frame.height)
        && (frame.width as u64) * (frame.height as u64) * 4 == frame.data.len() as u64
}

/// Marks the sender dead however the worker ends, panics included.
struct Obituary<'a>(&'a Shared);

impl Drop for Obituary<'_> {
    fn drop(&mut self) {
        self.0.lock().dead = true;
    }
}

fn run(shared: &Shared, mut backend: impl Backend) {
    let _obituary = Obituary(shared);
    loop {
        let frame = {
            let mut state = shared.lock();
            loop {
                if state.stop {
                    return;
                }
                if let Some(frame) = state.pending.take() {
                    break frame;
                }
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let result = backend.publish(&frame);
        let name = backend.name();
        let mut state = shared.lock();
        state.error = result.err();
        state.name = name;
        state.spare = Some(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, SyncSender};

    struct Fake {
        seen: SyncSender<(u32, u32, u8)>,
        go: Receiver<()>,
        dropped: mpsc::Sender<()>,
    }

    impl Backend for Fake {
        fn publish(&mut self, f: &Image) -> Result<()> {
            self.seen.send((f.width, f.height, f.data[0])).unwrap();
            let _ = self.go.recv();
            match f.data[0] {
                99 => Err(Error::Backend("no".into())),
                100 => panic!("backend bug (expected in this test)"),
                _ => Ok(()),
            }
        }
        fn name(&self) -> String {
            "fake".into()
        }
    }
    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = self.dropped.send(());
        }
    }

    type Handles = (Sender, Receiver<(u32, u32, u8)>, mpsc::Sender<()>, Receiver<()>);

    fn fake() -> Handles {
        let (seen_tx, seen) = mpsc::sync_channel(64);
        let (go_tx, go) = mpsc::channel();
        let (dropped_tx, dropped) = mpsc::channel();
        let s = Sender::spawn(move || Ok(Fake { seen: seen_tx, go, dropped: dropped_tx })).unwrap();
        (s, seen, go_tx, dropped)
    }

    fn frame(w: u32, h: u32, v: u8) -> Image {
        Image::filled(w, h, [v; 4])
    }

    #[test]
    fn busy_worker_gets_only_the_newest_frame() {
        let (mut s, seen, go, dropped) = fake();
        assert_eq!(s.name(), "fake");
        s.send(&frame(2, 2, 1)).unwrap();
        assert_eq!(seen.recv().unwrap(), (2, 2, 1));
        // the worker is now stuck in publish; these must not block
        for v in 2..=20 {
            s.send(&frame(v as u32, 3, v)).unwrap();
        }
        go.send(()).unwrap();
        assert_eq!(seen.recv().unwrap(), (20, 3, 20));
        drop(go);
        drop(s);
        dropped.try_recv().expect("backend dropped before Sender::drop returned");
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn hostile_frames_are_refused() {
        let (mut s, seen, ..) = fake();
        let lies = [
            Image { width: 0, height: 0, data: vec![] },
            Image { width: 0, height: 5, data: vec![] },
            Image { width: u32::MAX, height: u32::MAX, data: vec![0; 4] },
            Image { width: MAX_SIDE + 1, height: 1, data: vec![0; (MAX_SIDE as usize + 1) * 4] },
            Image { width: 4, height: 4, data: vec![0; 63] },
            Image { width: 4, height: 4, data: vec![0; 65] },
            Image { width: 1 << 31, height: 1 << 31, data: vec![] },
        ];
        for bad in &lies {
            assert!(matches!(s.send(bad), Err(Error::BadFrame { .. })));
        }
        assert!(seen.try_recv().is_err());
    }

    #[test]
    fn publish_errors_are_reported_and_a_panic_stops_the_sender() {
        let (mut s, seen, go, _dropped) = fake();
        let wait = |f: &dyn Fn() -> bool| {
            while !f() {
                std::thread::yield_now();
            }
        };
        s.send(&frame(1, 1, 99)).unwrap();
        seen.recv().unwrap();
        go.send(()).unwrap();
        wait(&|| s.last_error() == Some(Error::Backend("no".into())));
        s.send(&frame(1, 1, 1)).unwrap();
        seen.recv().unwrap();
        go.send(()).unwrap();
        wait(&|| s.last_error().is_none());
        s.send(&frame(1, 1, 100)).unwrap();
        seen.recv().unwrap();
        go.send(()).unwrap();
        wait(&|| s.shared.lock().dead);
        assert_eq!(s.send(&frame(1, 1, 1)), Err(Error::Stopped));
    }

    #[test]
    fn open_failure_reaches_the_caller() {
        let r = Sender::spawn(|| Err::<Fake, _>(Error::Unsupported("x".into())));
        assert_eq!(r.err(), Some(Error::Unsupported("x".into())));
    }

    #[test]
    fn support_and_new_agree() {
        let support = support();
        assert!(!support.detail.is_empty());
        if !support.available {
            assert!(Sender::new("GRIT test").is_err());
        }
    }
}
