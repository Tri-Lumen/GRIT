//! Live inputs for the GRIT desktop app: webcam, microphone / system audio,
//! OSC over UDP and MIDI control changes.
//!
//! Nothing is opened until a `start` function is called, and dropping the
//! returned handle stops it. Capture runs on background threads; the accessors
//! only take short locks, so they are safe to call from a UI thread every frame.
//! The exception is device listing, which can take seconds: use
//! [`list_devices_async`] from a UI.
//!
//! Webcam and audio capture run the system `ffmpeg` as a subprocess (located by
//! [`grit_media::Tools`]).

mod audio;
mod camera;
mod devices;
mod midi;
mod osc;
mod proc;

pub use audio::{Analyser, AudioCapture, AudioConfig, AudioSource};
pub use camera::{Camera, CameraConfig, CameraSource, Fit};
pub use devices::{list_devices, list_devices_async, Device, DeviceKind};
pub use grit_geom::AudioLevels;
pub use grit_media::{Error, Result};
pub use midi::{list_midi_ports, ControlChange, MidiInputHandle, MidiPort};
pub use osc::{
    encode as osc_encode, parse as osc_parse, OscArg, OscBind, OscError, OscMessage, OscReceiver,
};
pub use proc::Status;

/// Called from a capture thread when something new has arrived, typically to
/// request a repaint. It must return quickly and must not block.
#[derive(Clone)]
pub struct Notify(std::sync::Arc<dyn Fn() + Send + Sync>);

impl Notify {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Notify(std::sync::Arc::new(f))
    }
    pub(crate) fn call(&self) {
        (self.0)()
    }
}

impl std::fmt::Debug for Notify {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Notify")
    }
}

/// Lock a mutex, carrying on if another thread panicked while holding it.
pub(crate) fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
