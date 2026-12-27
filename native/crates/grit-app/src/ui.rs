//! The window: controls on the left, preview on the right, rendering on a worker thread.

use crate::export::{self, Audio, Clip, Input};
use crate::pipeline::{Job, Renderer};
use crate::source;
use egui::{Color32, ComboBox, Slider, TextureOptions, Ui};
use grit_core::{Effect, Settings};
use grit_fx::{CurtainDirection, MemoryProgram, PortraitTreatment, SourceTreatment, PALETTES};
use grit_geom::{AudioLevels, GridKind, LayerStyle, LinkMode, MotionMode, NodeShape, StudioMode};
use grit_media::{AudioAnalysis, FrameReader, OutputPreset, ReadOptions};
use grit_types::{BlendMode, Image};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Request {
    src: Arc<Image>,
    source_id: u64,
    job: Job,
    time: f32,
    audio: AudioLevels,
}

/// Results from the loading and export threads.
enum Event {
    Audio(PathBuf, Result<AudioAnalysis, String>),
    Progress(u64),
    Exported(Result<String, String>),
}

struct Exporting {
    cancel: Arc<AtomicBool>,
    frames: u64,
}

struct Frame {
    image: Image,
    took: Duration,
    used_gpu: bool,
}

fn spawn_worker(ctx: egui::Context) -> (Sender<Request>, Receiver<Frame>) {
    let (tx, rx) = channel::<Request>();
    let (out_tx, out_rx) = channel();
    std::thread::spawn(move || {
        let mut renderer = Renderer::default();
        while let Ok(mut req) = rx.recv() {
            // only the newest request matters
            while let Ok(newer) = rx.try_recv() {
                req = newer;
            }
            let start = Instant::now();
            let image = renderer.render(&req.src, req.source_id, &req.job, req.time, req.audio);
            if out_tx.send(Frame { image, took: start.elapsed(), used_gpu: renderer.used_gpu }).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (tx, out_rx)
}

pub struct App {
    job: Job,
    src: Arc<Image>,
    source_id: u64,
    time: f32,
    playing: bool,
    last_tick: Instant,
    tx: Sender<Request>,
    rx: Receiver<Frame>,
    busy: bool,
    sent: Option<(u64, Job, f32)>,
    shown: Option<Image>,
    texture: Option<egui::TextureHandle>,
    took: Duration,
    used_gpu: bool,
    status: String,
    /// Set when the source is a video; `src` is then the frame at `video_at`.
    video: Option<PathBuf>,
    video_at: f64,
    video_len: f64,
    audio: Option<(PathBuf, Arc<AudioAnalysis>)>,
    preset: Option<OutputPreset>,
    fps: f64,
    seconds: f64,
    events: (Sender<Event>, Receiver<Event>),
    exporting: Option<Exporting>,
}

fn is_video(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mp4", "mov", "webm"].iter().any(|v| e.eq_ignore_ascii_case(v)))
}

fn is_audio(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mp3", "wav", "m4a"].iter().any(|v| e.eq_ignore_ascii_case(v)))
}

fn video_frame(path: &Path, at: f64) -> Result<(Image, f64), String> {
    let mut r = FrameReader::open(path, ReadOptions { max_size: Some((1920, 1920)), fps: None, start: at }).map_err(|e| e.to_string())?;
    let len = r.info().duration;
    let frame = r.next_frame().map_err(|e| e.to_string())?.ok_or("no frame at that time")?;
    Ok((frame, len))
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let (tx, rx) = spawn_worker(cc.egui_ctx.clone());
        let mut app = Self {
            job: Job::default(),
            src: Arc::new(source::test_card()),
            source_id: 1,
            time: 0.0,
            playing: false,
            last_tick: Instant::now(),
            tx,
            rx,
            busy: false,
            sent: None,
            shown: None,
            texture: None,
            took: Duration::ZERO,
            used_gpu: false,
            status: "Test card loaded. Drop an image, video or audio file.".into(),
            video: None,
            video_at: 0.0,
            video_len: 0.0,
            audio: None,
            preset: None,
            fps: 30.0,
            seconds: 5.0,
            events: channel(),
            exporting: None,
        };
        if let Some(p) = open {
            app.open(&p);
        }
        app
    }

    fn set_source(&mut self, img: Image) {
        self.src = Arc::new(img);
        self.source_id += 1;
    }

    fn open(&mut self, path: &Path) {
        if is_audio(path) {
            return self.open_audio(path.to_owned());
        }
        let loaded = if is_video(path) {
            video_frame(path, 0.0).map(|(img, len)| (img, Some(len)))
        } else {
            source::load(path).map(|img| (img, None))
        };
        match loaded {
            Ok((img, len)) => {
                self.status = format!("{} ({}×{})", path.display(), img.width, img.height);
                self.video = len.map(|_| path.to_owned());
                self.video_len = len.unwrap_or(0.0);
                self.video_at = 0.0;
                self.set_source(img);
            }
            Err(e) => self.status = format!("Could not open {}: {e}", path.display()),
        }
    }

    fn open_audio(&mut self, path: PathBuf) {
        self.status = format!("Analysing {}…", path.display());
        let tx = self.events.0.clone();
        std::thread::spawn(move || {
            let result = AudioAnalysis::from_file(&path).map_err(|e| e.to_string());
            let _ = tx.send(Event::Audio(path, result));
        });
    }

    fn export_clip(&mut self, ext: &str) {
        let Some(out) = rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(format!("grit.{ext}")).save_file() else { return };
        let clip = Clip {
            input: match &self.video {
                Some(p) => Input::Video(p.clone()),
                None => Input::Still(self.src.clone()),
            },
            job: self.job.clone(),
            audio: self.audio.as_ref().map(|(p, a)| Audio { path: p.clone(), analysis: a.clone() }),
            preset: self.preset,
            fps: self.fps,
            seconds: self.seconds,
            out,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.exporting = Some(Exporting { cancel: cancel.clone(), frames: 0 });
        let tx = self.events.0.clone();
        std::thread::spawn(move || {
            let progress = tx.clone();
            let result = export::run(&clip, &cancel, |n| {
                let _ = progress.send(Event::Progress(n));
            });
            let result = result.map(|n| format!("Saved {} ({n} frames)", clip.out.display()));
            let _ = tx.send(Event::Exported(result));
        });
    }

    fn handle_events(&mut self) {
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                Event::Audio(path, Ok(a)) => {
                    let bpm = a.bpm().map_or("unknown".into(), |b| format!("{b:.0}"));
                    self.status = format!("{} loaded, BPM {bpm}", path.display());
                    self.audio = Some((path, Arc::new(a)));
                    self.sent = None;
                }
                Event::Audio(path, Err(e)) => self.status = format!("Could not read {}: {e}", path.display()),
                Event::Progress(n) => {
                    if let Some(x) = &mut self.exporting {
                        x.frames = n;
                    }
                }
                Event::Exported(r) => {
                    self.exporting = None;
                    self.status = r.unwrap_or_else(|e| format!("Export failed: {e}"));
                }
            }
        }
    }

    fn clip_controls(&mut self, ui: &mut Ui) {
        if let Some(path) = self.video.clone() {
            let r = ui.add(Slider::new(&mut self.video_at, 0.0..=self.video_len.max(0.0)).text("Video position"));
            if r.drag_stopped() || (r.changed() && !r.dragged()) {
                match video_frame(&path, self.video_at) {
                    Ok((img, _)) => self.set_source(img),
                    Err(e) => self.status = e,
                }
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Audio…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Audio", &["mp3", "wav", "m4a"]).pick_file() {
                    self.open_audio(p);
                }
            }
            if self.audio.is_some() && ui.button("Remove audio").clicked() {
                self.audio = None;
                self.sent = None;
            }
        });
        let label = self.preset.map_or("Source size", |p| p.label());
        ComboBox::from_label("Format").selected_text(label).show_ui(ui, |ui| {
            ui.selectable_value(&mut self.preset, None, "Source size");
            for p in OutputPreset::ALL {
                ui.selectable_value(&mut self.preset, Some(p), p.label());
            }
        });
        ui.add(Slider::new(&mut self.fps, 10.0..=60.0).integer().text("Frames per second"));
        if self.video.is_none() {
            ui.add(Slider::new(&mut self.seconds, 1.0..=30.0).text("Seconds"));
        }
        if let Some(x) = &self.exporting {
            ui.label(format!("Exporting: {} frames", x.frames));
            if ui.button("Cancel").clicked() {
                x.cancel.store(true, Ordering::Relaxed);
            }
        } else {
            ui.horizontal(|ui| {
                if ui.button("Export MP4").clicked() {
                    self.export_clip("mp4");
                }
                if ui.button("Export GIF").clicked() {
                    self.export_clip("gif");
                }
            });
        }
    }

    fn export_png(&mut self) {
        let Some(img) = &self.shown else { return };
        let Some(path) = rfd::FileDialog::new().add_filter("PNG", &["png"]).set_file_name("grit.png").save_file() else { return };
        self.status = match source::save_png(&path, img) {
            Ok(()) => format!("Saved {}", path.display()),
            Err(e) => format!("Save failed: {e}"),
        };
    }

    fn export_svg(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name("grit.svg").save_file() else { return };
        let svg = Renderer::default().svg(&self.src, &self.job, self.time);
        self.status = match std::fs::write(&path, svg) {
            Ok(()) => format!("Saved {} (overlay only)", path.display()),
            Err(e) => format!("Save failed: {e}"),
        };
    }

    fn controls(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.button("Open…").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("Images and video", &["png", "jpg", "jpeg", "webp", "gif", "bmp", "mp4", "mov", "webm"]).pick_file() {
                    self.open(&p);
                }
            }
            if ui.button("Test card").clicked() {
                self.video = None;
                self.set_source(source::test_card());
            }
            if ui.button("Save PNG").clicked() {
                self.export_png();
            }
            if ui.button("Save SVG").clicked() {
                self.export_svg();
            }
        });
        dither_controls(ui, &mut self.job);
        source_controls(ui, &mut self.job);
        overlay_controls(ui, &mut self.job);
        ui.collapsing("Motion", |ui| {
            let m = &mut self.job.geom.motion;
            pick(ui, "Mode", &mut m.mode, &[
                MotionMode::Off, MotionMode::ContourFlow, MotionMode::Pulse, MotionMode::ScanSweep, MotionMode::Parallax,
                MotionMode::Assemble, MotionMode::Orbit, MotionMode::EdgeWave, MotionMode::GlitchSlice,
            ]);
            ui.add(Slider::new(&mut m.speed, 0.0..=2.0).text("Speed"));
            ui.add(Slider::new(&mut m.amount, 0.0..=1.0).text("Amount"));
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.playing, "Play");
                if ui.button("Rewind").clicked() {
                    self.time = 0.0;
                }
                ui.label(format!("{:.1} s", self.time));
            });
        });
        ui.collapsing("Video, audio and export", |ui| self.clip_controls(ui));
    }
}

fn pick<T: Copy + PartialEq + std::fmt::Debug>(ui: &mut Ui, label: &str, value: &mut T, all: &[T]) {
    ComboBox::from_label(label).selected_text(format!("{value:?}")).show_ui(ui, |ui| {
        for &v in all {
            ui.selectable_value(value, v, format!("{v:?}"));
        }
    });
}

fn dither_controls(ui: &mut Ui, job: &mut Job) {
    egui::CollapsingHeader::new("Dither").show(ui, |ui| {
        ui.checkbox(&mut job.dither, "Enabled");
        ui.checkbox(&mut job.use_gpu, "Use GPU (ordered dithers)");
        let s: &mut Settings = &mut job.core;
        let algos = grit_core::algorithms();
        let name = algos.iter().find(|a| a.0 == s.algo).map_or("", |a| a.1);
        ComboBox::from_label("Algorithm").selected_text(name).show_ui(ui, |ui| {
            for (key, name) in &algos {
                ui.selectable_value(&mut s.algo, key.clone(), *name);
            }
        });
        let pals = grit_core::palettes();
        let name = pals.iter().find(|p| p.0 == s.palette).map_or("", |p| p.1);
        ComboBox::from_label("Palette").selected_text(name).show_ui(ui, |ui| {
            for (key, name) in &pals {
                ui.selectable_value(&mut s.palette, (*key).to_owned(), *name);
            }
        });
        ui.checkbox(&mut s.mono, "Mono");
        ui.add(Slider::new(&mut s.cols, 16.0..=1200.0).integer().text("Grid"));
        ui.add(Slider::new(&mut s.cell, 1.0..=16.0).integer().text("Cell"));
        ui.add(Slider::new(&mut s.strength, 0.0..=100.0).text("Strength"));
        ui.add(Slider::new(&mut s.bright, -100.0..=100.0).text("Brightness"));
        ui.add(Slider::new(&mut s.contrast, -100.0..=100.0).text("Contrast"));
        ui.add(Slider::new(&mut s.gamma, 0.2..=3.0).text("Gamma"));
        ui.add(Slider::new(&mut s.sat, 0.0..=200.0).text("Saturation"));
        ui.checkbox(&mut s.invert, "Invert");
        ui.collapsing("Effect passes", |ui| {
            for &e in Effect::ALL {
                let max = e.max();
                ui.add(Slider::new(s.effect_amount_mut(e), 0.0..=max).text(e.name()));
            }
        });
    });
}

fn source_controls(ui: &mut Ui, job: &mut Job) {
    ui.collapsing("Print and source effects", |ui| {
        let fx = &mut job.fx;
        pick(ui, "Source", &mut fx.source.treatment, &[SourceTreatment::Original, SourceTreatment::Hybrid, SourceTreatment::Duotone]);
        let ink_name = PALETTES.iter().find(|p| p.1 == fx.source.palette).map_or("Custom", |p| p.0);
        ComboBox::from_label("Inks").selected_text(ink_name).show_ui(ui, |ui| {
            for (name, p) in PALETTES {
                if ui.selectable_label(fx.source.palette == *p, *name).clicked() {
                    fx.source.palette = *p;
                    fx.memory.palette = *p;
                    fx.portrait.palette = *p;
                }
            }
        });
        ui.add(Slider::new(&mut fx.source.opacity, 0.0..=1.0).text("Source opacity"));
        ui.separator();
        ui.checkbox(&mut fx.memory.enabled, "Pixel memory");
        ui.add_enabled_ui(fx.memory.enabled, |ui| {
            pick(ui, "Program", &mut fx.memory.program, &[MemoryProgram::Archive, MemoryProgram::Echo, MemoryProgram::GlyphCloud]);
            ui.add(Slider::new(&mut fx.memory.pitch, 3..=48).text("Cell pitch"));
            ui.add(Slider::new(&mut fx.memory.cut, 0.0..=1.0).text("Binary cut"));
            ui.add(Slider::new(&mut fx.memory.feedback, 0.0..=1.0).text("Feedback"));
            ui.add(Slider::new(&mut fx.memory.windows, 0..=10).text("Windows"));
            ui.add(Slider::new(&mut fx.memory.entropy, 0.0..=1.0).text("Entropy"));
            ui.add(Slider::new(&mut fx.memory.opacity, 0.0..=1.0).text("Opacity"));
        });
        ui.checkbox(&mut fx.curtain.enabled, "Spectral curtain");
        ui.add_enabled_ui(fx.curtain.enabled, |ui| {
            pick(ui, "Direction", &mut fx.curtain.direction, &[CurtainDirection::Down, CurtainDirection::Up, CurtainDirection::Both]);
            ui.add(Slider::new(&mut fx.curtain.density, 0.0..=1.0).text("Density"));
            ui.add(Slider::new(&mut fx.curtain.length, 0.0..=1.0).text("Length"));
            ui.add(Slider::new(&mut fx.curtain.opacity, 0.0..=1.0).text("Opacity"));
        });
        ui.checkbox(&mut fx.portrait.enabled, "Portrait window");
        ui.add_enabled_ui(fx.portrait.enabled, |ui| {
            pick(ui, "Treatment", &mut fx.portrait.treatment, &[PortraitTreatment::Halftone, PortraitTreatment::Engrave, PortraitTreatment::Source]);
            ui.add(Slider::new(&mut fx.portrait.width, 0.1..=0.7).text("Width"));
            ui.add(Slider::new(&mut fx.portrait.backdrop_blur, 0.0..=1.0).text("Backdrop blur"));
            ui.add(Slider::new(&mut fx.portrait.detail, 0.0..=1.0).text("Detail"));
        });
        ui.separator();
        ui.add(Slider::new(&mut fx.scanlines.strength, 0.0..=1.0).text("Scanlines"));
        ui.add(Slider::new(&mut fx.grain.amount, 0.0..=1.0).text("Grain"));
    });
}

/// Toggle, opacity, blend mode and ink for one overlay layer, then its own controls.
fn layer<T>(ui: &mut Ui, name: &str, settings: &mut T, style: fn(&mut T) -> &mut LayerStyle, body: impl FnOnce(&mut Ui, &mut T)) {
    ui.push_id(name, |ui| {
        ui.checkbox(&mut style(settings).enabled, name);
        if !style(settings).enabled {
            return;
        }
        ui.indent(name, |ui| {
            let st = style(settings);
            ui.add(Slider::new(&mut st.opacity, 0.0..=1.0).text("Opacity"));
            pick(ui, "Blend", &mut st.blend, &BlendMode::ALL);
            let mut c = Color32::from_rgba_unmultiplied(st.color[0], st.color[1], st.color[2], st.color[3]);
            ui.horizontal(|ui| {
                if ui.color_edit_button_srgba(&mut c).changed() {
                    st.color = c.to_srgba_unmultiplied();
                }
                ui.label("Ink");
            });
            body(ui, settings);
        });
    });
}

fn overlay_controls(ui: &mut Ui, job: &mut Job) {
    egui::CollapsingHeader::new("Geometry overlay").default_open(true).show(ui, |ui| {
        ui.checkbox(&mut job.overlay, "Enabled");
        let g = &mut job.geom;
        ui.add(Slider::new(&mut g.analysis.node_density, 0.0..=1.0).text("Node density"));
        ui.add(Slider::new(&mut g.analysis.edge_threshold, 0.0..=1.0).text("Edge threshold"));
        ui.add(Slider::new(&mut g.analysis.min_spacing, 4.0..=60.0).text("Spacing"));
        ui.add(Slider::new(&mut g.seed, 0..=999).text("Seed"));
        layer(ui, "Nodes", &mut g.nodes, |x| &mut x.style, |ui, n| {
            pick(ui, "Shape", &mut n.shape, &[NodeShape::Circle, NodeShape::Square, NodeShape::Diamond, NodeShape::Cross, NodeShape::Bracket, NodeShape::Mixed]);
            ui.add(Slider::new(&mut n.min_size, 1.0..=40.0).text("Min size"));
            ui.add(Slider::new(&mut n.max_size, 1.0..=80.0).text("Max size"));
            ui.add(Slider::new(&mut n.hierarchy, 0.0..=1.0).text("Hierarchy"));
            ui.add(Slider::new(&mut n.variation, 0.0..=1.0).text("Variation"));
            ui.add(Slider::new(&mut n.stroke, 0.0..=4.0).text("Stroke"));
        });
        layer(ui, "Links", &mut g.links, |x| &mut x.style, |ui, l| {
            pick(ui, "Mode", &mut l.mode, &[LinkMode::Proximity, LinkMode::Delaunay, LinkMode::EdgeChain, LinkMode::Radial, LinkMode::Orthogonal, LinkMode::Hybrid]);
            ui.add(Slider::new(&mut l.max_distance, 10.0..=200.0).text("Max distance"));
            ui.add(Slider::new(&mut l.confidence, 0.0..=0.7).text("Confidence"));
            ui.add(Slider::new(&mut l.weight, 0.2..=4.0).text("Weight"));
        });
        layer(ui, "Anchors", &mut g.anchors, |x| &mut x.style, |ui, a| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut a.arcs, "Arcs");
                ui.checkbox(&mut a.boxes, "Boxes");
                ui.checkbox(&mut a.crosshairs, "Crosshairs");
            });
            ui.add(Slider::new(&mut a.count, 1..=40).text("Count"));
            ui.add(Slider::new(&mut a.size, 10.0..=150.0).text("Size"));
        });
        layer(ui, "Circle chain", &mut g.chain, |x| &mut x.style, |ui, c| {
            ui.add(Slider::new(&mut c.count, 3..=15).text("Count"));
            ui.add(Slider::new(&mut c.angle, -180.0..=180.0).text("Angle"));
            ui.add(Slider::new(&mut c.base_radius, 10.0..=250.0).text("Base radius"));
            ui.add(Slider::new(&mut c.ratio, 0.55..=1.8).text("Ratio"));
            ui.checkbox(&mut c.intersections, "Intersections");
        });
        layer(ui, "Labels", &mut g.labels, |x| &mut x.style, |ui, lb| {
            ui.add(Slider::new(&mut lb.count, 1..=100).text("Count"));
            ui.add(Slider::new(&mut lb.size, 6.0..=30.0).text("Size"));
        });
        layer(ui, "Grid", &mut g.grid, |x| &mut x.style, |ui, r| {
            pick(ui, "Program", &mut r.kind, &[GridKind::Measure, GridKind::Editorial, GridKind::Fragment, GridKind::Data]);
            ui.add(Slider::new(&mut r.modules, 4..=28).text("Modules"));
            ui.add(Slider::new(&mut r.gutter, 0.0..=20.0).text("Gutter"));
            ui.add(Slider::new(&mut r.negative_space, 0.0..=1.0).text("Negative space"));
        });
        layer(ui, "Contour studio", &mut g.studio, |x| &mut x.style, |ui, s| {
            pick(ui, "Method", &mut s.mode, &[StudioMode::Isolines, StudioMode::Engraving]);
            ui.add(Slider::new(&mut s.levels, 4..=32).text("Levels"));
            ui.add(Slider::new(&mut s.spacing, 4.0..=40.0).text("Line spacing"));
            ui.add(Slider::new(&mut s.length, 10.0..=250.0).text("Line length"));
            ui.add(Slider::new(&mut s.weight, 0.2..=4.0).text("Weight"));
        });
    });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let Some(file) = ctx.input(|i| i.raw.dropped_files.first().cloned()) {
            self.open(file.path());
        }

        self.handle_events();
        if self.exporting.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let now = Instant::now();
        if self.playing {
            self.time += now.duration_since(self.last_tick).as_secs_f32().min(0.25);
            ctx.request_repaint();
        }
        self.last_tick = now;

        while let Ok(frame) = self.rx.try_recv() {
            self.busy = false;
            self.took = frame.took;
            self.used_gpu = frame.used_gpu;
            let color = egui::ColorImage::from_rgba_unmultiplied([frame.image.width as usize, frame.image.height as usize], &frame.image.data);
            match &mut self.texture {
                Some(t) => t.set(color, TextureOptions::NEAREST),
                None => self.texture = Some(ctx.load_texture("preview", color, TextureOptions::NEAREST)),
            }
            self.shown = Some(frame.image);
        }

        egui::Panel::left("controls").default_size(340.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.controls(ui));
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{:.0} ms", self.took.as_secs_f32() * 1000.0));
                ui.label(if self.used_gpu { "dither: GPU" } else { "CPU" });
                ui.separator();
                ui.label(&self.status);
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(t) = &self.texture {
                let size = t.resolution_vec2();
                let avail = ui.available_size();
                let k = (avail.x / size.x).min(avail.y / size.y);
                ui.centered_and_justified(|ui| ui.image((t.id(), size * k)));
            }
        });

        // one request in flight at a time, so a slider drag cannot queue up a backlog
        let want = (self.source_id, self.job.clone(), self.time);
        if !self.busy && self.sent.as_ref() != Some(&want) {
            let audio = self.audio.as_ref().map_or_else(Default::default, |(_, a)| export::levels(a, self.time));
            let req = Request { src: self.src.clone(), source_id: self.source_id, job: self.job.clone(), time: self.time, audio };
            if self.tx.send(req).is_ok() {
                self.busy = true;
                self.sent = Some(want);
            }
        }
    }
}
