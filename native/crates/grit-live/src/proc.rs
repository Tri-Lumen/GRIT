//! Supervision of a capture subprocess.

use crate::{lock, Error, Result};
use grit_media::Tools;
use std::io::Read;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// State of a live input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Opening the device; nothing has arrived yet. A permission prompt may be showing.
    Starting,
    Running,
    /// The input could not be opened or stopped unexpectedly.
    Failed(String),
    Stopped,
}

pub(crate) struct Shared {
    stop: AtomicBool,
    child: Mutex<Option<Child>>,
    status: Mutex<Status>,
}

impl Shared {
    pub(crate) fn set_running(&self) {
        let mut s = lock(&self.status);
        if *s == Status::Starting {
            *s = Status::Running;
        }
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

/// An ffmpeg process whose stdout is consumed on a background thread.
pub(crate) struct Proc {
    shared: Arc<Shared>,
}

impl Proc {
    /// `args` and `consume` run on the worker thread. `consume` should return
    /// only when the stream ends.
    pub(crate) fn start(
        name: &str,
        args: impl FnOnce(&Tools) -> Result<Vec<String>> + Send + 'static,
        consume: impl FnOnce(ChildStdout, &Shared) + Send + 'static,
        on_end: impl FnOnce() + Send + 'static,
    ) -> Result<Proc> {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            child: Mutex::new(None),
            status: Mutex::new(Status::Starting),
        });
        let s = shared.clone();
        std::thread::Builder::new().name(name.into()).spawn(move || {
            let outcome = run(&s, args, consume);
            let mut status = lock(&s.status);
            *status = match outcome {
                _ if s.stopping() => Status::Stopped,
                Ok(()) => Status::Stopped,
                Err(e) => Status::Failed(e.to_string()),
            };
            drop(status);
            on_end();
        })?;
        Ok(Proc { shared })
    }

    pub(crate) fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }

    #[cfg(test)]
    pub(crate) fn pid(&self) -> Option<u32> {
        lock(&self.shared.child).as_ref().map(Child::id)
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        let child = lock(&self.shared.child).take();
        if let Some(child) = child {
            end(child);
        }
    }
}

fn run(
    shared: &Shared,
    args: impl FnOnce(&Tools) -> Result<Vec<String>>,
    consume: impl FnOnce(ChildStdout, &Shared),
) -> Result<()> {
    let tools = Tools::locate()?;
    let args = args(&tools)?;
    if shared.stopping() {
        return Ok(());
    }
    let mut child = ffmpeg(&tools)
        .args(["-loglevel", "error"])
        .args(&args)
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().expect("piped");
    let log = drain(child.stderr.take());
    {
        let mut slot = lock(&shared.child);
        if shared.stopping() {
            drop(slot);
            end(child);
            return Ok(());
        }
        *slot = Some(child);
    }
    consume(stdout, shared);
    if let Some(child) = lock(&shared.child).take() {
        end(child);
    }
    if shared.stopping() {
        return Ok(());
    }
    let stderr = log.join().unwrap_or_default();
    Err(Error::Ffmpeg { context: "live capture".into(), stderr })
}

pub(crate) fn ffmpeg(tools: &Tools) -> Command {
    let mut c = Command::new(&tools.ffmpeg);
    c.args(["-hide_banner", "-nostdin"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Kill and reap, without ever holding up the caller for long.
pub(crate) fn end(mut child: Child) {
    let _ = child.kill();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    // Stuck in a driver call: reap it whenever it lets go.
    std::thread::spawn(move || child.wait());
}

/// Collect the tail of a stream on a thread so the child never blocks on it.
pub(crate) fn drain(stream: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
    std::thread::spawn(move || {
        const KEEP: usize = 32 * 1024;
        let mut tail = Vec::new();
        if let Some(mut r) = stream {
            let mut buf = [0u8; 4096];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > KEEP {
                    tail.drain(..tail.len() - KEEP);
                }
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

/// The OS whose capture devices are being addressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Os {
    Windows,
    Mac,
    Linux,
}

impl Os {
    pub(crate) fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

pub(crate) fn strings(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}
