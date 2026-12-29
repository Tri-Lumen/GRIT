//! MIDI control-change input.

use crate::{lock, Error, Notify, Result, Status};
use midir::{Ignore, MidiInput, MidiInputConnection};
use std::collections::VecDeque;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CLIENT: &str = "GRIT";
/// Changes kept for [`MidiInputHandle::drain`]; the oldest are discarded beyond this.
const QUEUE: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlChange {
    /// 0..=15 (shown to users as 1..=16).
    pub channel: u8,
    /// 0..=127
    pub controller: u8,
    /// 0..=127
    pub value: u8,
}

impl ControlChange {
    fn parse(message: &[u8]) -> Option<ControlChange> {
        match *message {
            [status @ 0xB0..=0xBF, controller @ 0..=127, value @ 0..=127] => {
                Some(ControlChange { channel: status & 0x0F, controller, value })
            }
            _ => None,
        }
    }

    /// The value scaled to 0..=1.
    pub fn normalised(&self) -> f32 {
        f32::from(self.value) / 127.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiPort {
    /// Pass this to [`MidiInputHandle::start`].
    pub id: String,
    pub name: String,
}

fn client() -> Result<MidiInput> {
    MidiInput::new(CLIENT).map_err(|e| Error::Invalid(format!("MIDI is unavailable: {e}")))
}

/// Input ports present now. Opens none of them.
pub fn list_midi_ports() -> Result<Vec<MidiPort>> {
    let midi = client()?;
    Ok(midi
        .ports()
        .iter()
        .filter_map(|p| Some(MidiPort { id: p.id(), name: midi.port_name(p).ok()? }))
        .collect())
}

struct Shared {
    queue: Mutex<VecDeque<ControlChange>>,
    status: Mutex<Status>,
}

impl Shared {
    fn receive(&self, message: &[u8]) -> bool {
        let Some(cc) = ControlChange::parse(message) else { return false };
        let mut q = lock(&self.queue);
        if q.len() >= QUEUE {
            q.pop_front();
        }
        q.push_back(cc);
        true
    }
}

fn open(id: &str, shared: Arc<Shared>, notify: Option<Notify>) -> Result<MidiInputConnection<()>> {
    let mut midi = client()?;
    midi.ignore(Ignore::All);
    let port = midi
        .find_port_by_id(id)
        .ok_or_else(|| Error::Invalid("that MIDI input is no longer connected".into()))?;
    midi.connect(
        &port,
        "grit-in",
        move |_, message, _| {
            if shared.receive(message) {
                if let Some(n) = &notify {
                    n.call();
                }
            }
        },
        (),
    )
    .map_err(|e| Error::Invalid(format!("could not open MIDI input: {e}")))
}

/// An open MIDI input. Dropping it closes the port.
pub struct MidiInputHandle {
    shared: Arc<Shared>,
    stop: Option<mpsc::Sender<()>>,
    closed: mpsc::Receiver<()>,
}

impl MidiInputHandle {
    /// Returns immediately; the port is opened in the background.
    /// Unplugging is not reported by the OS APIs: re-check [`list_midi_ports`].
    pub fn start(port_id: &str, notify: Option<Notify>) -> Result<MidiInputHandle> {
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            status: Mutex::new(Status::Starting),
        });
        let (stop, stopped) = mpsc::channel::<()>();
        let (done, closed) = mpsc::channel();
        let (s, id) = (shared.clone(), port_id.to_string());
        std::thread::Builder::new().name("grit-midi".into()).spawn(move || {
            match open(&id, s.clone(), notify.clone()) {
                Ok(connection) => {
                    *lock(&s.status) = Status::Running;
                    let _ = stopped.recv(); // returns when the handle is dropped
                    drop(connection);
                    *lock(&s.status) = Status::Stopped;
                }
                Err(e) => {
                    *lock(&s.status) = Status::Failed(e.to_string());
                    if let Some(n) = &notify {
                        n.call();
                    }
                }
            }
            let _ = done.send(());
        })?;
        Ok(MidiInputHandle { shared, stop: Some(stop), closed })
    }

    /// Control changes since the last call, oldest first.
    pub fn drain(&self) -> Vec<ControlChange> {
        lock(&self.shared.queue).drain(..).collect()
    }

    pub fn status(&self) -> Status {
        lock(&self.shared.status).clone()
    }
}

impl Drop for MidiInputHandle {
    fn drop(&mut self) {
        self.stop = None;
        // Normally instant; never hang the caller on a wedged driver.
        let _ = self.closed.recv_timeout(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_control_changes() {
        let cc = ControlChange::parse(&[0xB3, 74, 127]).unwrap();
        assert_eq!(cc, ControlChange { channel: 3, controller: 74, value: 127 });
        assert_eq!(cc.normalised(), 1.0);
        for bad in [&[][..], &[0x90, 60, 100], &[0xB0, 1], &[0xB0, 128, 0], &[0xB0, 1, 2, 3]] {
            assert_eq!(ControlChange::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn queue_keeps_the_newest() {
        let s = Shared { queue: Default::default(), status: Mutex::new(Status::Running) };
        for i in 0..QUEUE + 3 {
            assert!(s.receive(&[0xB0, 1, (i % 128) as u8]));
        }
        let q = lock(&s.queue);
        assert_eq!(q.len(), QUEUE);
        assert_eq!(q.back().unwrap().value, ((QUEUE + 2) % 128) as u8);
    }

    #[test]
    fn unknown_port_fails_without_hanging() {
        // Passes with or without a MIDI subsystem on the machine.
        let _ = list_midi_ports();
        let h = MidiInputHandle::start("no-such-port", None).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while h.status() == Status::Starting {
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(matches!(h.status(), Status::Failed(_)));
    }
}
