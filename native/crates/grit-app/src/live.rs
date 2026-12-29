//! Camera, microphone, MIDI and OSC. Nothing is opened until asked for.

use crate::theme::color;
use crate::widgets::{choose, tokens};
use egui::Ui;
use grit_live::{
    list_devices_async, list_midi_ports, AudioCapture, AudioConfig, AudioLevels, AudioSource, Camera, CameraConfig, CameraSource, Device, DeviceKind, MidiInputHandle, MidiPort, Notify,
    OscBind, OscReceiver, Status,
};
use grit_types::Image;
use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;

/// Distinct OSC addresses remembered; a flood of new ones is ignored.
const MAX_CONTROLS: usize = 512;

#[derive(Default)]
struct DeviceList {
    devices: Vec<Device>,
    pending: Option<Receiver<grit_live::Result<Vec<Device>>>>,
    chosen: String,
}

pub struct Live {
    cameras: DeviceList,
    microphones: DeviceList,
    camera: Option<Camera>,
    audio: Option<AudioCapture>,
    midi_ports: Vec<MidiPort>,
    midi_chosen: String,
    midi: Option<MidiInputHandle>,
    osc: Option<OscReceiver>,
    osc_port: u16,
    osc_lan: bool,
    /// Latest value of every controller, by the name bindings use.
    pub controls: BTreeMap<String, f32>,
    problem: Option<String>,
    /// Frames go to other apps while this is open.
    output: Option<grit_share::Sender>,
    /// Set when a new receiver needs the current picture.
    pub resend: bool,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            cameras: Default::default(),
            microphones: Default::default(),
            camera: None,
            audio: None,
            midi_ports: Vec::new(),
            midi_chosen: String::new(),
            midi: None,
            osc: None,
            osc_port: 9000,
            osc_lan: false,
            controls: BTreeMap::new(),
            problem: None,
            output: None,
            resend: false,
        }
    }
}

fn notify(ctx: &egui::Context) -> Option<Notify> {
    let ctx = ctx.clone();
    Some(Notify::new(move || ctx.request_repaint()))
}

impl Live {
    pub fn active(&self) -> bool {
        self.camera.is_some() || self.audio.is_some() || self.midi.is_some() || self.osc.is_some()
    }

    /// Passes a finished render to whoever is receiving.
    pub fn publish(&mut self, frame: &Image) {
        let Some(out) = &mut self.output else { return };
        let failed = out.send(frame).err().map(|e| e.to_string()).or_else(|| out.last_error().map(|e| e.to_string()));
        if let Some(e) = failed {
            self.problem = Some(format!("Output: {e}"));
            self.output = None;
        }
    }

    pub fn levels(&self) -> Option<AudioLevels> {
        self.audio.as_ref().map(AudioCapture::levels)
    }

    fn set(&mut self, name: String, value: f32) {
        if value.is_finite() && (self.controls.len() < MAX_CONTROLS || self.controls.contains_key(&name)) {
            self.controls.insert(name, value);
        }
    }

    /// Collects what has arrived. Returns a new camera frame if there is one.
    pub fn poll(&mut self) -> Option<Image> {
        for list in [&mut self.cameras, &mut self.microphones] {
            if let Some(result) = list.pending.as_ref().and_then(|r| r.try_recv().ok()) {
                list.pending = None;
                match result {
                    Ok(devices) => {
                        if !devices.iter().any(|d| d.id == list.chosen) {
                            list.chosen = devices.first().map(|d| d.id.clone()).unwrap_or_default();
                        }
                        list.devices = devices;
                    }
                    Err(e) => self.problem = Some(e.to_string()),
                }
            }
        }
        let changes = self.midi.as_ref().map(MidiInputHandle::drain).unwrap_or_default();
        for c in changes {
            self.set(format!("cc{}", c.controller), c.normalised());
        }
        let messages = self.osc.as_ref().map(OscReceiver::drain).unwrap_or_default();
        for m in messages {
            if let Some(v) = m.args.first().and_then(|a| a.as_f32()) {
                self.set(m.address, v);
            }
        }
        // a device that failed is closed, and says why
        let failed = |s: Status| match s {
            Status::Failed(why) => Some(why),
            _ => None,
        };
        if let Some(why) = self.camera.as_ref().and_then(|c| failed(c.status())) {
            self.problem = Some(format!("Camera: {why}"));
            self.camera = None;
        }
        if let Some(why) = self.audio.as_ref().and_then(|c| failed(c.status())) {
            self.problem = Some(format!("Audio: {why}"));
            self.audio = None;
        }
        self.camera.as_ref().and_then(Camera::latest_frame)
    }

    fn device_picker(ui: &mut Ui, name: &str, list: &mut DeviceList, kind: DeviceKind) {
        ui.horizontal(|ui| {
            if ui.button(format!("Find {name}s")).clicked() {
                list.pending = Some(list_devices_async(kind));
            }
            if list.pending.is_some() {
                ui.spinner();
            }
        });
        if !list.devices.is_empty() {
            let options: Vec<(String, String)> = list.devices.iter().map(|d| (d.id.clone(), d.name.clone())).collect();
            choose(ui, name, &mut list.chosen, &options);
        }
    }

    pub fn controls_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        Self::device_picker(ui, "camera", &mut self.cameras, DeviceKind::Video);
        if self.camera.is_some() {
            if ui.button("Stop camera").clicked() {
                self.camera = None;
            }
        } else if !self.cameras.chosen.is_empty() && ui.button("Start camera").clicked() {
            let mut config = CameraConfig::new(CameraSource::Device(self.cameras.chosen.clone()));
            config.width = 960;
            config.height = 720;
            config.notify = notify(&ctx);
            match Camera::start(config) {
                Ok(c) => (self.camera, self.problem) = (Some(c), None),
                Err(e) => self.problem = Some(format!("Camera: {e}")),
            }
        }
        ui.separator();

        Self::device_picker(ui, "microphone", &mut self.microphones, DeviceKind::Audio);
        let mut start = None;
        match &self.audio {
            Some(a) => {
                let l = a.levels();
                let bpm = a.bpm().map_or(String::new(), |b| format!(" · {b:.0} BPM"));
                ui.label(format!("bass {:.2} · mid {:.2} · high {:.2}{bpm}", l.bass, l.mid, l.high));
                if ui.button("Stop listening").clicked() {
                    self.audio = None;
                }
            }
            None => {
                ui.horizontal(|ui| {
                    if ui.button("Listen: microphone").clicked() {
                        let id = Some(self.microphones.chosen.clone()).filter(|c| !c.is_empty());
                        start = Some(AudioSource::Microphone(id));
                    }
                    if ui.button("System sound").clicked() {
                        start = Some(AudioSource::SystemAudio);
                    }
                });
            }
        }
        if let Some(source) = start {
            let mut config = AudioConfig::new(source);
            config.notify = notify(&ctx);
            match AudioCapture::start(config) {
                Ok(a) => (self.audio, self.problem) = (Some(a), None),
                Err(e) => self.problem = Some(format!("Audio: {e}")),
            }
        }
        ui.separator();

        if ui.button("Find MIDI devices").clicked() {
            match list_midi_ports() {
                Ok(ports) => {
                    self.midi_chosen = ports.first().map(|p| p.id.clone()).unwrap_or_default();
                    self.problem = ports.is_empty().then(|| "No MIDI devices found.".into());
                    self.midi_ports = ports;
                }
                Err(e) => self.problem = Some(e.to_string()),
            }
        }
        if !self.midi_ports.is_empty() {
            let options: Vec<(String, String)> = self.midi_ports.iter().map(|p| (p.id.clone(), p.name.clone())).collect();
            choose(ui, "MIDI input", &mut self.midi_chosen, &options);
            if self.midi.is_some() {
                if ui.button("Close MIDI").clicked() {
                    self.midi = None;
                }
            } else if ui.button("Open MIDI").clicked() {
                match MidiInputHandle::start(&self.midi_chosen, notify(&ctx)) {
                    Ok(m) => (self.midi, self.problem) = (Some(m), None),
                    Err(e) => self.problem = Some(e.to_string()),
                }
            }
        }
        ui.separator();

        match &self.osc {
            Some(o) => {
                ui.label(format!("OSC listening on {}", o.local_addr()));
                if ui.button("Close OSC").clicked() {
                    self.osc = None;
                }
            }
            None => {
                ui.horizontal(|ui| {
                    ui.colored_label(color(tokens(ui).muted), "OSC port");
                    ui.add(egui::DragValue::new(&mut self.osc_port).range(1024..=65535));
                    ui.checkbox(&mut self.osc_lan, "From network");
                });
                if ui.button("Open OSC").clicked() {
                    let bind = if self.osc_lan { OscBind::Lan } else { OscBind::Loopback };
                    match OscReceiver::start(bind, self.osc_port, notify(&ctx)) {
                        Ok(o) => (self.osc, self.problem) = (Some(o), None),
                        Err(e) => self.problem = Some(e.to_string()),
                    }
                }
            }
        }
        ui.separator();
        match &self.output {
            Some(out) => {
                ui.label(format!("Sending as “{}”", out.name()));
                if ui.button("Stop sending").clicked() {
                    self.output = None;
                }
            }
            None => {
                if ui.button("Send picture to other apps").on_hover_text("Spout (Windows), Syphon (macOS), virtual camera (Linux)").clicked() {
                    match grit_share::Sender::new("GRIT") {
                        Ok(s) => (self.output, self.problem, self.resend) = (Some(s), None, true),
                        Err(e) => self.problem = Some(format!("Output: {e}")),
                    }
                }
            }
        }
        if !self.controls.is_empty() {
            ui.colored_label(color(tokens(ui).muted), "Use these names in modulation:");
            for (name, v) in self.controls.iter().take(12) {
                ui.label(format!("{name}  {v:.2}"));
            }
        }
        if let Some(p) = &self.problem {
            ui.colored_label(color(tokens(ui).muted), p);
        }
    }
}
