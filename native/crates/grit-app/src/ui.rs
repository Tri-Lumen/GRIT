//! The window: presets, history and layers around the picture, with rendering
//! on a worker thread.

use crate::export::{self, Audio, Clip, Input};
use crate::onboarding::Onboarding;
use crate::update::Updater;
use crate::panels::{self, Brush};
use crate::prefs::Prefs;
use crate::theme::{self, color};
use crate::widgets::{self, choose, section, slider, toggle};
use crate::live::Live;
use crate::motion::{self, Motion};
use crate::{batch, canvas, project, source};
use egui::{Color32, Key, TextureHandle, TextureOptions, Ui};
use grit_anim::{Animator, Timeline};
use grit_ascii::{Config, ExportSettings, Look, ViewMode};
use grit_doc::{Combine, Document, Frame as RenderFrame, Kind, Layer, Part, Renderer, Shape};
use grit_media::{AudioAnalysis, FrameReader, OutputPreset, ReadOptions};
use grit_theme::{Morph, Style, Tokens};
use grit_tone::Histogram;
use grit_types::{BlendMode, Image};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Command-line choices. They override saved preferences without saving them.
#[derive(Default)]
pub struct Options {
    pub open: Option<PathBuf>,
    pub style: Option<Style>,
    pub dark: Option<bool>,
    pub onboarding: bool,
    pub demo: bool,
    pub screenshot: Option<PathBuf>,
}

#[derive(Clone, Copy, PartialEq)]
enum Compare {
    Off,
    Before,
    Split,
}

/// What the session file holds: the stack, the picture and the snapshots.
type SessionState = (Document, Option<PathBuf>, Vec<project::Snapshot>, Timeline);

struct Request {
    src: Arc<Image>,
    source_id: u64,
    doc: Document,
    time: f32,
    audio: grit_geom::AudioLevels,
    show_mask: Option<usize>,
    use_gpu: bool,
}

struct Rendered {
    image: Image,
    /// The image with the mask tinted, when one is being shown.
    tinted: Option<Image>,
    histogram: Histogram,
    took: Duration,
    used_gpu: bool,
    warning: Option<String>,
}

fn spawn_worker(ctx: egui::Context) -> (Sender<Request>, Receiver<Rendered>) {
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
            renderer.use_gpu = req.use_gpu;
            let frame = RenderFrame { time: req.time, audio: req.audio, number: None };
            let out = renderer.render(&req.src, req.source_id, &req.doc, frame, req.show_mask);
            let tinted = out.mask.map(|mask| {
                let mut img = out.image.clone();
                for (p, m) in img.data.as_chunks_mut::<4>().0.iter_mut().zip(mask) {
                    let a = m * 0.55;
                    for (c, red) in p.iter_mut().zip([255.0, 40.0, 40.0]) {
                        *c = (f32::from(*c) * (1.0 - a) + red * a) as u8;
                    }
                }
                img
            });
            let done = Rendered {
                histogram: Histogram::of(&out.image),
                image: out.image,
                tinted,
                took: start.elapsed(),
                used_gpu: renderer.used_gpu,
                warning: renderer.warning.clone(),
            };
            if out_tx.send(done).is_err() {
                break;
            }
            ctx.request_repaint();
        }
    });
    (tx, out_rx)
}

/// Follows the operating system's light/dark and accent settings.
fn watch_system(ctx: egui::Context) -> Receiver<grit_system::System> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let now = grit_system::read();
            if last != Some(now) {
                if tx.send(now).is_err() {
                    break;
                }
                ctx.request_repaint();
                last = Some(now);
            }
            std::thread::sleep(Duration::from_secs(4));
        }
    });
    rx
}

/// Results from the loading, saving and export threads.
enum Event {
    Audio(PathBuf, Result<AudioAnalysis, String>),
    Progress(u64),
    Exported(Result<String, String>),
    Saved(Result<String, String>),
}

struct Exporting {
    cancel: Arc<AtomicBool>,
    frames: u64,
}

struct Item {
    /// `None` is the test card.
    path: Option<PathBuf>,
    thumb: TextureHandle,
}

/// One undo step: the layers and how they are animated.
struct Step {
    label: String,
    doc: Document,
    timeline: Timeline,
}

struct History {
    entries: Vec<Step>,
    at: usize,
    changed: Option<Instant>,
}

impl History {
    fn new(doc: &Document, timeline: &Timeline) -> Self {
        Self { entries: vec![Step { label: "Start".into(), doc: doc.clone(), timeline: timeline.clone() }], at: 0, changed: None }
    }

    fn is_current(&self, doc: &Document, timeline: &Timeline) -> bool {
        let step = &self.entries[self.at];
        step.doc == *doc && step.timeline == *timeline
    }

    fn push(&mut self, label: String, doc: &Document, timeline: &Timeline) {
        if self.is_current(doc, timeline) {
            return;
        }
        self.entries.truncate(self.at + 1);
        self.entries.push(Step { label, doc: doc.clone(), timeline: timeline.clone() });
        if self.entries.len() > 60 {
            self.entries.remove(0);
        }
        self.at = self.entries.len() - 1;
    }

    /// A short description of what differs from the current entry.
    fn describe(&self, doc: &Document) -> String {
        let old = &self.entries[self.at].doc;
        if doc.layers.len() > old.layers.len() {
            return "Add layer".into();
        }
        if doc.layers.len() < old.layers.len() {
            return "Remove layer".into();
        }
        match doc.layers.iter().zip(&old.layers).find(|(a, b)| a != b) {
            Some((a, b)) if a.mask != b.mask => format!("{}: mask", a.name),
            Some((a, _)) => a.name.clone(),
            None => "Animation".into(),
        }
    }
}

pub struct App {
    prefs: Prefs,
    /// False for command-line runs, which must not overwrite saved choices.
    persist: bool,
    system: grit_system::System,
    system_rx: Receiver<grit_system::System>,
    morph: Morph,
    fonts_for: Option<Style>,
    onboarding: Option<Onboarding>,
    updater: Updater,

    doc: Document,
    selected: usize,
    mask_part: Option<usize>,
    brush: Brush,
    show_mask: bool,
    history: History,

    src: Arc<Image>,
    source_id: u64,
    items: Vec<Item>,
    current: usize,

    time: f32,
    playing: bool,
    last_tick: Instant,
    compare: Compare,
    divider: f32,
    snapshots: Vec<project::Snapshot>,
    /// A layer copied with "Copy", ready to paste.
    copied: Option<Layer>,
    timeline: Timeline,
    motion: Motion,
    animator: Animator,
    live: Live,

    tx: Sender<Request>,
    rx: Receiver<Rendered>,
    busy: bool,
    sent: Option<(u64, Document, f32, Option<usize>, bool)>,
    histogram: Option<Histogram>,
    output_size: (u32, u32),
    texture: Option<TextureHandle>,
    source_texture: Option<(u64, TextureHandle)>,
    took: Duration,
    used_gpu: bool,
    status: String,

    video: Option<PathBuf>,
    video_at: f64,
    video_len: f64,
    audio: Option<(PathBuf, Arc<AudioAnalysis>)>,
    preset: Option<OutputPreset>,
    fps: f64,
    seconds: f64,
    recipe: batch::Recipe,
    watching: Option<Arc<AtomicBool>>,
    events: (Sender<Event>, Receiver<Event>),
    exporting: Option<Exporting>,

    /// The `.grit` file in use, and the stack as it was last saved there.
    file: Option<PathBuf>,
    saved: Document,
    /// The last session written to disk, and when.
    session: (Option<SessionState>, Instant),

    screenshot: Option<PathBuf>,
    frames: u32,
    shot: (Sender<Arc<egui::ColorImage>>, Receiver<Arc<egui::ColorImage>>),
}

fn has_ext(path: &Path, exts: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|v| e.eq_ignore_ascii_case(v)))
}

const VIDEO: [&str; 3] = ["mp4", "mov", "webm"];
const AUDIO: [&str; 3] = ["mp3", "wav", "m4a"];

fn video_frame(path: &Path, at: f64) -> Result<(Image, f64), String> {
    let mut r = FrameReader::open(path, ReadOptions { max_size: Some((1920, 1920)), fps: None, start: at }).map_err(|e| e.to_string())?;
    let len = r.info().duration;
    let frame = r.next_frame().map_err(|e| e.to_string())?.ok_or("no frame at that time")?;
    Ok((frame, len))
}

fn texture(ctx: &egui::Context, name: &str, img: &Image) -> TextureHandle {
    // graphics cards limit texture size, so very large renders are shown reduced
    let max = ctx.input(|i| i.max_texture_side).min(8192) as u32;
    let longest = img.width.max(img.height);
    let reduced = (longest > max).then(|| {
        let k = f64::from(max) / f64::from(longest);
        grit_core::resize(img, (f64::from(img.width) * k) as u32, (f64::from(img.height) * k) as u32)
    });
    let img = reduced.as_ref().unwrap_or(img);
    let pixels = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.data);
    ctx.load_texture(name, pixels, TextureOptions::NEAREST)
}

fn thumbnail(ctx: &egui::Context, img: &Image) -> TextureHandle {
    let k = 120.0 / f64::from(img.width.max(img.height).max(1));
    let small = grit_core::resize(img, ((f64::from(img.width) * k) as u32).max(1), ((f64::from(img.height) * k) as u32).max(1));
    texture(ctx, "thumb", &small)
}

/// A document that shows the layers and masks at work, for screenshots.
fn demo_document() -> Document {
    let mut doc = Document::default();
    let mut geometry = Layer::new(Kind::Geometry(Default::default()));
    if let Kind::Geometry(g) = &mut geometry.kind {
        g.nodes.style.color = [255, 190, 40, 255];
        g.links.style.color = [255, 190, 40, 255];
        g.nodes.max_size = 26.0;
        g.nodes.stroke = 2.0;
        g.links.weight = 2.0;
        g.anchors.style.enabled = true;
        g.anchors.style.color = [255, 190, 40, 255];
    }
    geometry.mask.parts.push(Part { combine: Combine::Add, shape: Shape::Radial { center: [0.37, 0.47], radius: 0.34, feather: 0.4 } });
    doc.layers.push(geometry);
    doc
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, options: Options) -> Self {
        let ctx = cc.egui_ctx.clone();
        let persist = options.style.is_none() && options.screenshot.is_none() && !options.onboarding;
        let mut prefs = Prefs::load();
        prefs.style = options.style.unwrap_or(prefs.style);
        prefs.dark = options.dark.or(prefs.dark);
        let first_run = options.onboarding || (!prefs.onboarded && persist);
        let (tx, rx) = spawn_worker(ctx.clone());
        let card = source::test_card();
        let items = vec![Item { path: None, thumb: thumbnail(&ctx, &card) }];
        let doc = if options.demo { demo_document() } else { Document::default() };
        let tokens = grit_theme::tokens(prefs.style, prefs.dark.unwrap_or(true), [0, 120, 212]);
        let mut app = Self {
            persist,
            system: Default::default(),
            system_rx: watch_system(ctx.clone()),
            morph: Morph::new(tokens),
            fonts_for: None,
            onboarding: first_run.then(|| Onboarding::new(0)),
            updater: Updater::default(),
            selected: doc.layers.len() - 1,
            mask_part: options.demo.then_some(0),
            brush: Brush::default(),
            show_mask: false,
            history: History::new(&doc, &Timeline::default()),
            doc,
            src: Arc::new(card),
            source_id: 1,
            items,
            current: 0,
            time: 0.0,
            playing: false,
            last_tick: Instant::now(),
            compare: Compare::Off,
            divider: 0.5,
            snapshots: Vec::new(),
            copied: None,
            timeline: Timeline::default(),
            motion: Motion::default(),
            animator: Animator::default(),
            live: Live::default(),
            tx,
            rx,
            busy: false,
            sent: None,
            histogram: None,
            output_size: (0, 0),
            texture: None,
            source_texture: None,
            took: Duration::ZERO,
            used_gpu: false,
            status: "Drop images, video or audio onto the window.".into(),
            video: None,
            video_at: 0.0,
            video_len: 0.0,
            audio: None,
            preset: None,
            fps: 30.0,
            seconds: 5.0,
            recipe: Default::default(),
            watching: None,
            events: channel(),
            exporting: None,
            file: None,
            saved: Document::default(),
            session: (None, Instant::now()),
            screenshot: options.screenshot,
            frames: 0,
            shot: channel(),
            prefs,
        };
        if persist && !first_run && app.prefs.update_check {
            app.updater.check(&ctx);
        }
        if persist && !options.demo {
            app.restore_session(&ctx);
        }
        if let Some(p) = options.open {
            app.open(&ctx, &p);
        }
        app
    }

    fn set_source(&mut self, img: Image) {
        self.src = Arc::new(img);
        self.source_id += 1;
    }

    fn load_item(&mut self, path: Option<&Path>) -> Result<(), String> {
        let (img, len) = match path {
            None => (source::test_card(), None),
            Some(p) if has_ext(p, &VIDEO) => video_frame(p, 0.0).map(|(img, len)| (img, Some(len)))?,
            Some(p) => (source::load(p)?, None),
        };
        self.status = format!("{} · {}×{}", path.map_or("Test card".into(), |p| p.display().to_string()), img.width, img.height);
        self.video = len.and(path.map(Path::to_path_buf));
        self.video_len = len.unwrap_or(0.0);
        self.video_at = 0.0;
        self.set_source(img);
        Ok(())
    }

    fn open(&mut self, ctx: &egui::Context, path: &Path) {
        if has_ext(path, &AUDIO) {
            return self.open_audio(path.to_owned());
        }
        if has_ext(path, &[project::EXT]) {
            return self.open_project(ctx, path);
        }
        match self.load_item(Some(path)) {
            Ok(()) => {
                let found = self.items.iter().position(|i| i.path.as_deref() == Some(path));
                self.current = found.unwrap_or_else(|| {
                    self.items.push(Item { path: Some(path.to_owned()), thumb: thumbnail(ctx, &self.src) });
                    self.items.len() - 1
                });
            }
            Err(e) => self.status = format!("Could not open {}: {e}", path.display()),
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut types: Vec<&str> = grit_input::extensions().to_vec();
        types.extend(VIDEO);
        types.push(project::EXT);
        for p in rfd::FileDialog::new().add_filter("Images, video and documents", &types).pick_files().unwrap_or_default() {
            self.open(ctx, &p);
        }
    }

    fn source_path(&self) -> Option<&Path> {
        self.items.get(self.current).and_then(|i| i.path.as_deref())
    }

    fn replace_document(&mut self, doc: Document, timeline: Timeline) {
        self.doc = doc;
        self.timeline = timeline;
        self.animator.reset();
        self.history = History::new(&self.doc, &self.timeline);
        self.snapshots.clear();
        self.selected = self.doc.layers.len().saturating_sub(1);
        self.mask_part = None;
    }

    fn open_project(&mut self, ctx: &egui::Context, path: &Path) {
        match project::load(path) {
            Ok(p) => {
                self.saved = p.doc.clone();
                self.replace_document(p.doc, p.timeline);
                self.snapshots = p.snapshots;
                self.file = Some(path.to_owned());
                self.status = format!("Opened {}", path.display());
                match p.source {
                    Some(s) if has_ext(&s, &[project::EXT]) => {}
                    Some(s) if s.is_file() => self.open(ctx, &s),
                    Some(s) => self.status = format!("Opened the layers; the picture {} is missing.", s.display()),
                    None => {}
                }
            }
            Err(e) => self.status = format!("Could not open {}: {e}", path.display()),
        }
    }

    fn save_project(&mut self, choose_name: bool) {
        let chosen = self.file.clone().filter(|_| !choose_name).or_else(|| {
            rfd::FileDialog::new().add_filter("GRIT document", &[project::EXT]).set_file_name("untitled.grit").save_file()
        });
        let Some(path) = chosen else { return };
        match project::save(&path, &project::to_text(&self.doc, self.source_path(), &self.snapshots, &self.timeline)) {
            Ok(()) => {
                self.status = format!("Saved {}", path.display());
                self.saved = self.doc.clone();
                self.file = Some(path);
            }
            Err(e) => self.status = format!("Save failed: {e}"),
        }
    }

    fn restore_session(&mut self, ctx: &egui::Context) {
        let Some(last) = project::session_path().and_then(|p| project::load(&p).ok()) else { return };
        self.replace_document(last.doc, last.timeline);
        self.snapshots = last.snapshots;
        if let Some(s) = last.source.filter(|s| s.is_file() && !has_ext(s, &[project::EXT])) {
            self.open(ctx, &s);
        }
    }

    fn session_is_current(&self) -> bool {
        self.session.0.as_ref().is_some_and(|(doc, source, shots, timeline)| {
            *doc == self.doc && source.as_deref() == self.source_path() && *shots == self.snapshots && *timeline == self.timeline
        })
    }

    /// Keeps the work in progress, so closing the window loses nothing.
    fn keep_session(&mut self, now: bool) {
        if !self.persist || self.session_is_current() || (!now && self.session.1.elapsed() < Duration::from_secs(3)) {
            return;
        }
        let Some(path) = project::session_path() else { return };
        self.session.1 = Instant::now();
        match project::save(&path, &project::to_text(&self.doc, self.source_path(), &self.snapshots, &self.timeline)) {
            Ok(()) => self.session.0 = Some((self.doc.clone(), self.source_path().map(Path::to_path_buf), self.snapshots.clone(), self.timeline.clone())),
            Err(e) => self.status = format!("Could not keep the session: {e}"),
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

    /// Renders and saves off the UI thread, so the file always matches the settings.
    fn save_still(&mut self, ext: &str) {
        let Some(path) = rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(format!("grit.{ext}")).save_file() else { return };
        let (src, doc, time, gpu) = (self.src.clone(), self.now(), self.time, self.prefs.use_gpu);
        let quality = self.recipe.quality;
        let tx = self.events.0.clone();
        std::thread::spawn(move || {
            let mut r = Renderer::default();
            r.use_gpu = gpu;
            let result = match path.extension().and_then(|e| e.to_str()) {
                Some("svg") => r.svg(&src, &doc, time).ok_or("there is no geometry or detection layer to export".into()).and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string())),
                Some(kind @ ("txt" | "html" | "ans")) => ascii_text(&src, &doc, kind).and_then(|s| std::fs::write(&path, s).map_err(|e| e.to_string())),
                _ => {
                    let image = r.render(&src, 1, &doc, RenderFrame { time, ..Default::default() }, None).image;
                    grit_input::save(&path, &image, &grit_input::SaveOptions { jpeg_quality: quality })
                }
            };
            let _ = tx.send(Event::Saved(result.map(|()| format!("Saved {}", path.display()))));
        });
    }

    /// Grayscale plates or plotter SVG from the top visible layer of that kind.
    fn save_print(&mut self, plates: bool) {
        let found = self.doc.layers.iter().enumerate().rev().find(|(_, l)| {
            l.visible && if plates { matches!(l.kind, Kind::Separation(_)) } else { matches!(l.kind, Kind::Plot(_)) }
        });
        let Some((index, layer)) = found else {
            self.status = format!("Add a {} layer first.", if plates { "Separations" } else { "Plotter" });
            return;
        };
        let path = if plates {
            rfd::FileDialog::new().set_title("Folder for the plates").pick_folder()
        } else {
            rfd::FileDialog::new().add_filter("SVG", &["svg"]).set_file_name("plot.svg").save_file()
        };
        let Some(path) = path else { return };
        let kind = layer.kind.clone();
        let (src, doc, time, gpu) = (self.src.clone(), self.now(), self.time, self.prefs.use_gpu);
        let tx = self.events.0.clone();
        self.status = "Exporting…".into();
        std::thread::spawn(move || {
            let mut r = Renderer::default();
            r.use_gpu = gpu;
            let input = r.below(&src, &doc, index, RenderFrame { time, ..Default::default() });
            let result = match kind {
                Kind::Separation(s) => grit_print::separate(&input, &s).and_then(|sep| sep.export_plates(&path).map(drop)).map_err(|e| e.to_string()),
                Kind::Plot(p) => grit_print::plot(&input, &p).map_err(|e| e.to_string()).and_then(|d| std::fs::write(&path, d.to_svg()).map_err(|e| e.to_string())),
                _ => Err("not a print layer".into()),
            };
            let _ = tx.send(Event::Saved(result.map(|()| format!("Saved {}", path.display()))));
        });
    }

    /// The stack as it is at the current time.
    fn now(&mut self) -> Document {
        if self.timeline.is_empty() {
            return self.doc.clone();
        }
        let mut signals = export::signals(self.levels());
        signals.controls = self.live.controls.clone();
        self.animator.apply(&self.doc, &self.timeline, self.time, &signals)
    }

    /// The microphone when it is on, else the loaded audio file.
    fn levels(&self) -> grit_geom::AudioLevels {
        self.live.levels().unwrap_or_else(|| self.audio.as_ref().map_or_else(Default::default, |(_, a)| export::levels(a, self.time)))
    }

    fn batch(&mut self) {
        let paths: Vec<PathBuf> = self.items.iter().filter_map(|i| i.path.clone()).filter(|p| !has_ext(p, &VIDEO)).collect();
        if paths.is_empty() {
            self.status = "Open the images to batch first.".into();
            return;
        }
        let Some(folder) = rfd::FileDialog::new().pick_folder() else { return };
        let (doc, gpu, recipe) = (self.doc.clone(), self.prefs.use_gpu, self.recipe.clone());
        let tx = self.events.0.clone();
        self.status = format!("Exporting {} images…", paths.len());
        std::thread::spawn(move || {
            let mut r = Renderer::default();
            r.use_gpu = gpu;
            let mut failed = Vec::new();
            for (n, path) in paths.iter().enumerate() {
                if let Err(e) = batch::render_file(&mut r, path, &folder, &doc, &recipe, n as u64 + 1) {
                    failed.push(format!("{}: {e}", path.display()));
                }
            }
            let ok = paths.len() - failed.len();
            let result = if failed.is_empty() {
                Ok(format!("Saved {ok} images to {}", folder.display()))
            } else {
                Err(format!("saved {ok}, failed {}", failed.join("; ")))
            };
            let _ = tx.send(Event::Saved(result));
        });
    }

    /// Renders whatever arrives in a folder with the current layers.
    fn start_watching(&mut self) {
        let Some(folder) = rfd::FileDialog::new().set_title("Folder to watch").pick_folder() else { return };
        let Some(out) = rfd::FileDialog::new().set_title("Where to save results").pick_folder() else { return };
        if folder == out {
            self.status = "Choose a different folder for the results.".into();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.watching = Some(cancel.clone());
        let (doc, gpu, recipe) = (self.doc.clone(), self.prefs.use_gpu, self.recipe.clone());
        let tx = self.events.0.clone();
        self.status = format!("Watching {}", folder.display());
        std::thread::spawn(move || {
            batch::watch(&folder, &out, &doc, &recipe, gpu, &cancel, |r| {
                let _ = tx.send(Event::Saved(r.map(|p| format!("Saved {}", p.display()))));
            });
        });
    }

    /// `ext` of "" writes numbered PNG frames into a folder.
    fn export_clip(&mut self, ext: &str) {
        let chosen = if ext.is_empty() {
            rfd::FileDialog::new().pick_folder().map(|f| f.join("grit-frames"))
        } else {
            rfd::FileDialog::new().add_filter(ext, &[ext]).set_file_name(format!("grit.{ext}")).save_file()
        };
        let Some(out) = chosen else { return };
        let clip = Clip {
            input: match &self.video {
                Some(p) => Input::Video(p.clone()),
                None => Input::Still(self.src.clone()),
            },
            doc: self.doc.clone(),
            timeline: self.timeline.clone(),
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
                Event::Saved(r) => self.status = r.unwrap_or_else(|e| format!("Save failed: {e}")),
            }
        }
    }

    fn undo(&mut self, forward: bool) {
        // keep an edit that has not settled yet
        let label = self.history.describe(&self.doc);
        self.history.push(label, &self.doc, &self.timeline);
        self.history.changed = None;
        let at = if forward { (self.history.at + 1).min(self.history.entries.len() - 1) } else { self.history.at.saturating_sub(1) };
        self.go_to(at);
    }

    fn go_to(&mut self, at: usize) {
        self.history.at = at;
        self.doc = self.history.entries[at].doc.clone();
        self.timeline = self.history.entries[at].timeline.clone();
        self.selected = self.selected.min(self.doc.layers.len().saturating_sub(1));
        let parts = self.doc.layers.get(self.selected).map_or(0, |l| l.mask.parts.len());
        self.mask_part = self.mask_part.filter(|&i| i < parts);
    }

    fn record_history(&mut self, ctx: &egui::Context) {
        if self.history.is_current(&self.doc, &self.timeline) {
            self.history.changed = None;
            return;
        }
        let dragging = ctx.input(|i| i.pointer.any_down());
        let since = *self.history.changed.get_or_insert_with(Instant::now);
        if !dragging && since.elapsed() > Duration::from_millis(500) {
            let label = self.history.describe(&self.doc);
            self.history.push(label, &self.doc, &self.timeline);
            self.history.changed = None;
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    /// A preset replaces the first dither or ASCII layer and keeps its mask.
    fn apply_look(&mut self, look: &Look) {
        let base = self.doc.layers.iter().position(|l| matches!(l.kind, Kind::Dither(_) | Kind::Ascii(..)));
        let mut config = Config { mode: ViewMode::Dither, settings: Default::default(), ascii: Default::default(), export: ExportSettings::default() };
        match base.map(|i| &self.doc.layers[i].kind) {
            Some(Kind::Dither(s)) => config.settings = s.clone(),
            Some(Kind::Ascii(s, a)) => {
                config.mode = ViewMode::Ascii;
                config.settings = s.clone();
                config.ascii = a.clone();
            }
            _ => {}
        }
        self.use_config(grit_ascii::apply_look(look, &config));
    }

    fn use_config(&mut self, config: Config) {
        let kind = if config.mode == ViewMode::Ascii {
            Kind::Ascii(config.settings, config.ascii)
        } else {
            Kind::Dither(config.settings)
        };
        let base = self.doc.layers.iter().position(|l| matches!(l.kind, Kind::Dither(_) | Kind::Ascii(..)));
        let i = match base {
            Some(i) => {
                self.doc.layers[i].name = kind.name().into();
                self.doc.layers[i].kind = kind;
                i
            }
            None => {
                self.doc.layers.insert(0, Layer::new(kind));
                self.timeline.remap_layers(|l| Some(l + 1));
                0
            }
        };
        self.selected = i;
        self.mask_part = None;
    }

    fn preset_file(&mut self, save: bool) {
        let base = self.doc.layers.iter().find_map(|l| match &l.kind {
            Kind::Dither(s) => Some(Config { mode: if s.mode == grit_core::Mode::Image { ViewMode::Image } else { ViewMode::Dither }, settings: s.clone(), ascii: Default::default(), export: Default::default() }),
            Kind::Ascii(s, a) => Some(Config { mode: ViewMode::Ascii, settings: s.clone(), ascii: a.clone(), export: Default::default() }),
            _ => None,
        });
        let dialog = rfd::FileDialog::new().add_filter("GRIT settings", &["json"]);
        if save {
            let Some(config) = base else {
                self.status = "Add a dither or ASCII layer to save a preset.".into();
                return;
            };
            let Some(path) = dialog.set_file_name("preset.json").save_file() else { return };
            self.status = match std::fs::write(&path, grit_ascii::to_json(&config)) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("Save failed: {e}"),
            };
        } else {
            let Some(path) = dialog.pick_file() else { return };
            let loaded = std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|text| grit_ascii::from_json(&text, &base.unwrap_or_default()));
            match loaded {
                Ok(config) => self.use_config(config),
                Err(e) => self.status = format!("Could not read {}: {e}", path.display()),
            }
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.horizontal(|ui| {
            ui.strong("GRIT");
            if t.style == Style::Ascii {
                ui.colored_label(color(t.accent), "//DEVELOP");
            }
            ui.add_space(12.0);
            if ui.button("Open").clicked() {
                self.open_dialog(&ui.ctx().clone());
            }
            if ui.button("Save").on_hover_text("Save layers and masks (.grit). Shift: choose a new file").clicked() {
                let choose_name = ui.input(|i| i.modifiers.shift);
                self.save_project(choose_name);
            }
            if ui.add_enabled(self.history.at > 0, egui::Button::new("Undo")).clicked() {
                self.undo(false);
            }
            if ui.add_enabled(self.history.at + 1 < self.history.entries.len(), egui::Button::new("Redo")).clicked() {
                self.undo(true);
            }
            for (mode, name, hint) in [(Compare::Before, "Before", "Show the original"), (Compare::Split, "Split", "Original on the left; drag the divider")] {
                if ui.selectable_label(self.compare == mode, name).on_hover_text(hint).clicked() {
                    self.compare = if self.compare == mode { Compare::Off } else { mode };
                }
            }
            if let Some(name) = self.file.as_ref().and_then(|f| f.file_name()) {
                let dot = if self.doc == self.saved { "" } else { " ●" };
                ui.colored_label(color(t.muted), format!("{}{dot}", name.to_string_lossy()));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Settings").clicked() {
                    self.onboarding = Some(Onboarding::new(0));
                }
                if let Some(v) = self.updater.available() {
                    if ui.button(format!("Update {v}")).clicked() {
                        self.onboarding = Some(Onboarding::new(3));
                    }
                }
                if ui.button("Export PNG").clicked() {
                    self.save_still("png");
                }
            });
        });
    }

    fn left(&mut self, ui: &mut Ui) {
        section(ui, "Presets", true, |ui| {
            let mut chosen = None;
            egui::ScrollArea::vertical().id_salt("looks").max_height(260.0).show(ui, |ui| {
                let mut group = "";
                for look in grit_ascii::looks() {
                    if look.group != group {
                        group = look.group;
                        ui.colored_label(color(widgets::tokens(ui).muted), group);
                    }
                    if ui.selectable_label(false, look.name).on_hover_text(look.description).clicked() {
                        chosen = Some(look);
                    }
                }
            });
            if let Some(look) = chosen {
                self.apply_look(look);
            }
            ui.horizontal(|ui| {
                if ui.button("Import").clicked() {
                    self.preset_file(false);
                }
                if ui.button("Save").clicked() {
                    self.preset_file(true);
                }
                if ui.button("Reset").clicked() {
                    self.doc = Document::default();
                    self.timeline = Timeline::default();
                    self.file = None;
                    self.selected = 0;
                    self.mask_part = None;
                }
            });
        });
        section(ui, "Snapshots", false, |ui| {
            if ui.button("+ Keep current").clicked() && self.snapshots.len() < 40 {
                let name = format!("Version {}", self.snapshots.len() + 1);
                self.snapshots.push((name, self.doc.clone()));
            }
            let (mut restore, mut delete) = (None, None);
            for (i, (name, doc)) in self.snapshots.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    if ui.selectable_label(*doc == self.doc, "▶").on_hover_text("Restore").clicked() {
                        restore = Some(i);
                    }
                    ui.add(egui::TextEdit::singleline(name).desired_width(130.0).char_limit(80));
                    if ui.small_button("×").on_hover_text("Delete").clicked() {
                        delete = Some(i);
                    }
                });
            }
            if let Some(i) = restore {
                self.doc = self.snapshots[i].1.clone();
                self.selected = self.selected.min(self.doc.layers.len().saturating_sub(1));
                self.mask_part = None;
            }
            if let Some(i) = delete {
                self.snapshots.remove(i);
            }
        });
        section(ui, "History", true, |ui| {
            let mut go = None;
            egui::ScrollArea::vertical().id_salt("history").max_height(220.0).show(ui, |ui| {
                for (i, step) in self.history.entries.iter().enumerate().rev() {
                    if ui.selectable_label(i == self.history.at, &step.label).clicked() {
                        go = Some(i);
                    }
                }
            });
            if let Some(i) = go {
                self.go_to(i);
            }
        });
    }

    fn layers(&mut self, ui: &mut Ui) {
        section(ui, "Layers", true, |ui| {
            ui.menu_button("+ Add layer", |ui| {
                for kind in Kind::all() {
                    if ui.button(kind.name()).clicked() {
                        self.doc.layers.push(Layer::new(kind));
                        self.selected = self.doc.layers.len() - 1;
                        self.mask_part = None;
                        ui.close();
                    }
                }
            });
            // top of the list is the top of the stack
            let mut action = None;
            for (i, layer) in self.doc.layers.iter_mut().enumerate().rev() {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut layer.visible, "").on_hover_text("Visible");
                    let mask = if layer.mask.is_everywhere() { "" } else { " ●" };
                    if ui.selectable_label(self.selected == i, format!("{}{mask}", layer.name)).clicked() {
                        action = Some((i, 0));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        for (text, hint, code) in [("×", "Delete", 3), ("v", "Move down", 2), ("^", "Move up", 1)] {
                            if ui.small_button(text).on_hover_text(hint).clicked() {
                                action = Some((i, code));
                            }
                        }
                    });
                });
            }
            let n = self.doc.layers.len();
            if let Some((i, code)) = action {
                match code {
                    1 if i + 1 < n => {
                        self.doc.layers.swap(i, i + 1);
                        self.timeline.remap_layers(|l| Some(if l == i { i + 1 } else if l == i + 1 { i } else { l }));
                        self.selected = i + 1;
                    }
                    2 if i > 0 => {
                        self.doc.layers.swap(i, i - 1);
                        self.timeline.remap_layers(|l| Some(if l == i { i - 1 } else if l + 1 == i { i } else { l }));
                        self.selected = i - 1;
                    }
                    3 => {
                        self.doc.layers.remove(i);
                        self.timeline.remap_layers(|l| (l != i).then(|| if l > i { l - 1 } else { l }));
                        self.selected = self.selected.min(n.saturating_sub(2));
                    }
                    _ => self.selected = i,
                }
                self.mask_part = None;
            }
            ui.horizontal(|ui| {
                let current = self.doc.layers.get(self.selected);
                if ui.add_enabled(current.is_some(), egui::Button::new("Copy")).on_hover_text("Copy this layer").clicked() {
                    self.copied = current.cloned();
                }
                let mut add = None;
                if ui.add_enabled(self.copied.is_some(), egui::Button::new("Paste")).on_hover_text("Add the copied layer above").clicked() {
                    add = self.copied.clone();
                }
                if ui.add_enabled(current.is_some(), egui::Button::new("Duplicate")).clicked() {
                    add = current.cloned();
                }
                if let Some(layer) = add {
                    let at = (self.selected + 1).min(self.doc.layers.len());
                    self.doc.layers.insert(at, layer);
                    self.timeline.remap_layers(|l| Some(if l >= at { l + 1 } else { l }));
                    self.selected = at;
                    self.mask_part = None;
                }
            });
            if let Some(layer) = self.doc.layers.get_mut(self.selected) {
                ui.separator();
                slider(ui, "Opacity", &mut layer.opacity, 0.0..=1.0);
                widgets::pick(ui, "Blend", &mut layer.blend, &BlendMode::ALL);
            }
        });
    }

    fn output_controls(&mut self, ui: &mut Ui) {
        section(ui, "Export", false, |ui| {
            ui.horizontal_wrapped(|ui| {
                for ext in ["png", "jpg", "webp", "tiff", "svg", "txt", "html", "ans"] {
                    if ui.button(ext.to_uppercase()).clicked() {
                        self.save_still(ext);
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Print plates").clicked() {
                    self.save_print(true);
                }
                if ui.button("Plotter SVG").clicked() {
                    self.save_print(false);
                }
            });
            slider(ui, "JPEG quality", &mut self.recipe.quality, 1.0..=100.0);
            ui.separator();
            let kinds = ["png", "jpg", "webp", "tiff"].map(|e| (e, e.to_uppercase()));
            choose(ui, "Batch format", &mut self.recipe.ext, &kinds);
            slider(ui, "Longest edge (0: full)", &mut self.recipe.max_edge, 0.0..=8192.0);
            if ui.button("Batch: all open images").clicked() {
                self.batch();
            }
            match &self.watching {
                Some(cancel) => {
                    if ui.button("Stop watching").clicked() {
                        cancel.store(true, Ordering::Relaxed);
                        self.watching = None;
                        self.status = "Stopped watching.".into();
                    }
                }
                None => {
                    if ui.button("Watch a folder…").clicked() {
                        self.start_watching();
                    }
                }
            }
        });
        section(ui, "Video and audio", false, |ui| {
            if let Some(path) = self.video.clone() {
                let r = slider(ui, "Position (s)", &mut self.video_at, 0.0..=self.video_len.max(0.0));
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    match video_frame(&path, self.video_at) {
                        Ok((img, _)) => self.set_source(img),
                        Err(e) => self.status = e,
                    }
                }
            }
            ui.horizontal(|ui| {
                if ui.button("Add audio").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("Audio", &AUDIO).pick_file() {
                        self.open_audio(p);
                    }
                }
                if self.audio.is_some() && ui.button("Remove audio").clicked() {
                    self.audio = None;
                    self.sent = None;
                }
            });
            ui.horizontal(|ui| {
                toggle(ui, "Play motion", &mut self.playing);
                if ui.button("Rewind").clicked() {
                    self.time = 0.0;
                }
                ui.label(format!("{:.1} s", self.time));
            });
            let mut formats = vec![(None, "Source size".to_owned())];
            formats.extend(OutputPreset::ALL.iter().map(|&p| (Some(p), p.label().to_owned())));
            choose(ui, "Format", &mut self.preset, &formats);
            slider(ui, "Frames/second", &mut self.fps, 10.0..=60.0);
            if self.video.is_none() {
                slider(ui, "Seconds", &mut self.seconds, 1.0..=30.0);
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
                ui.horizontal(|ui| {
                    if ui.button("ProRes (alpha)").clicked() {
                        self.export_clip("mov");
                    }
                    if ui.button("PNG frames").clicked() {
                        self.export_clip("");
                    }
                });
            }
        });
    }

    fn right(&mut self, ui: &mut Ui) {
        if let Some(h) = &self.histogram {
            section(ui, "Histogram", true, |ui| panels::histogram(ui, h));
        }
        self.layers(ui);
        let detection = self.prefs.detection;
        if let Some(layer) = self.doc.layers.get_mut(self.selected) {
            section(ui, "Mask", true, |ui| {
                panels::mask_controls(ui, &mut layer.mask, &mut self.mask_part, &mut self.brush, &mut self.show_mask, detection);
            });
            // each layer keeps its own open panels and curve channel
            ui.push_id(self.selected, |ui| panels::layer_controls(ui, layer, &self.src, self.histogram.as_ref()));
        }
        section(ui, "Animation", false, |ui| {
            motion::controls(ui, &mut self.motion, &mut self.timeline, &self.doc, self.selected, &mut self.time);
        });
        section(ui, "Live input", false, |ui| self.live.controls_ui(ui));
        self.output_controls(ui);
    }

    fn filmstrip(&mut self, ui: &mut Ui, t: &Tokens) {
        egui::ScrollArea::horizontal().show(ui, |ui| {
            ui.horizontal(|ui| {
                let mut pick = None;
                for (i, item) in self.items.iter().enumerate() {
                    let size = item.thumb.resolution_vec2() * (60.0 / item.thumb.resolution_vec2().y.max(1.0));
                    let image = egui::Image::new((item.thumb.id(), size)).corner_radius(theme::radius(t.control_radius.min(10.0)));
                    let button = egui::Button::image(image).selected(i == self.current);
                    let name = item.path.as_ref().map_or("Test card".into(), |p| p.display().to_string());
                    if ui.add(button).on_hover_text(name).clicked() {
                        pick = Some(i);
                    }
                }
                if let Some(i) = pick {
                    let path = self.items[i].path.clone();
                    match self.load_item(path.as_deref()) {
                        Ok(()) => self.current = i,
                        Err(e) => self.status = e,
                    }
                }
            });
        });
    }

    /// Applies the chosen style, animating towards it. Returns this frame's tokens.
    fn restyle(&mut self, ctx: &egui::Context) -> Tokens {
        while let Ok(s) = self.system_rx.try_recv() {
            self.system = s;
        }
        let dark = self.prefs.dark.or(self.system.dark).unwrap_or(true);
        let accent = self.system.accent.unwrap_or([0, 120, 212]);
        self.morph.set(grit_theme::tokens(self.prefs.style, dark, accent));
        if self.morph.tick(ctx.input(|i| i.stable_dt).min(0.1)) {
            ctx.request_repaint();
        }
        let t = self.morph.now();
        if self.fonts_for != Some(t.style) {
            ctx.set_fonts(theme::fonts(t.style));
            self.fonts_for = Some(t.style);
            ctx.request_repaint();
        }
        theme::apply(ctx, &t, dark, self.morph.text_alpha());
        widgets::set_tokens(ctx, t);
        t
    }

    fn send_render(&mut self) {
        let show = (self.show_mask && self.selected < self.doc.layers.len()).then_some(self.selected);
        // one request in flight at a time, so a slider drag cannot queue up a backlog
        let doc = if self.busy { return } else { self.now() };
        let want = (self.source_id, doc.clone(), self.time, show, self.prefs.use_gpu);
        if self.sent.as_ref() != Some(&want) || self.live.levels().is_some() {
            let audio = self.levels();
            let req = Request { src: self.src.clone(), source_id: self.source_id, doc, time: self.time, audio, show_mask: show, use_gpu: self.prefs.use_gpu };
            if self.tx.send(req).is_ok() {
                self.busy = true;
                self.sent = Some(want);
            }
        }
    }

    /// For `--screenshot`: wait until the picture is settled, save it and quit.
    fn take_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot.clone() else { return };
        ctx.request_repaint();
        if let Ok(image) = self.shot.1.try_recv() {
            let data: Vec<u8> = image.pixels().iter().flat_map(Color32::to_array).collect();
            let img = Image { width: image.width() as u32, height: image.height() as u32, data };
            if let Err(e) = grit_input::save_png(&path, &img) {
                eprintln!("grit: {e}");
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            self.screenshot = None;
        } else if !self.busy && self.texture.is_some() {
            self.frames += 1;
            if self.frames == 90 {
                let tx = self.shot.0.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                    let _ = tx.send(image);
                })));
            }
        }
    }
}

/// The text of the top visible ASCII layer, rendered from the source.
fn ascii_text(src: &Image, doc: &Document, kind: &str) -> Result<String, String> {
    let (s, a) = doc
        .layers
        .iter()
        .rev()
        .find_map(|l| match &l.kind {
            Kind::Ascii(s, a) if l.visible => Some((s, a)),
            _ => None,
        })
        .ok_or("there is no ASCII layer to export")?;
    let grid = grit_ascii::grid(src, s, a);
    Ok(match kind {
        "txt" => grid.txt(),
        "ans" => grid.ansi(a, grit_ascii::AnsiDepth::TrueColor),
        _ => grid.html(a, "GRIT"),
    })
}

impl eframe::App for App {
    fn on_exit(&mut self) {
        self.keep_session(true);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let t = self.restyle(&ctx);
        for file in ctx.input(|i| i.raw.dropped_files.clone()) {
            self.open(&ctx, file.path());
        }
        self.handle_events();
        self.updater.poll();
        if self.exporting.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        if let Some(frame) = self.live.poll() {
            self.video = None;
            self.set_source(frame);
        }
        // motion, oscillators and live inputs move on their own clock
        if self.live.active() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        let now = Instant::now();
        if self.playing {
            self.time += now.duration_since(self.last_tick).as_secs_f32().min(0.25);
            ctx.request_repaint();
        }
        self.last_tick = now;

        while let Ok(done) = self.rx.try_recv() {
            self.busy = false;
            self.took = done.took;
            self.used_gpu = done.used_gpu;
            self.output_size = (done.image.width, done.image.height);
            self.live.publish(&done.image);
            self.texture = Some(texture(&ctx, "preview", done.tinted.as_ref().unwrap_or(&done.image)));
            self.histogram = Some(done.histogram);
            if let Some(w) = done.warning {
                self.status = w;
            }
        }
        if self.compare != Compare::Off && self.source_texture.as_ref().is_none_or(|(id, _)| *id != self.source_id) {
            self.source_texture = Some((self.source_id, texture(&ctx, "source", &self.src)));
        }

        if self.onboarding.is_none() && !ctx.egui_wants_keyboard_input() {
            let (undo, redo) = ctx.input(|i| {
                let z = i.modifiers.command && i.key_pressed(Key::Z);
                (z && !i.modifiers.shift, (z && i.modifiers.shift) || (i.modifiers.command && i.key_pressed(Key::Y)))
            });
            if undo {
                self.undo(false);
            }
            if redo {
                self.undo(true);
            }
            let (save, save_as) = ctx.input(|i| {
                let s = i.modifiers.command && i.key_pressed(Key::S);
                (s && !i.modifiers.shift, s && i.modifiers.shift)
            });
            if save || save_as {
                self.save_project(save_as);
            }
            if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::O)) {
                self.open_dialog(&ctx);
            }
        }

        let bar = egui::Frame::new().fill(color(t.panel)).inner_margin(8.0);
        egui::Panel::top("top").frame(bar).show(ui, |ui| self.top_bar(ui, &t));
        egui::Panel::bottom("status").frame(bar).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(format!("{}×{}", self.output_size.0, self.output_size.1));
                ui.colored_label(color(t.muted), &self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("{} · {:.0} ms", if self.used_gpu { "GPU" } else { "CPU" }, self.took.as_secs_f32() * 1000.0));
                });
            });
        });
        egui::Panel::bottom("filmstrip").frame(bar).show(ui, |ui| self.filmstrip(ui, &t));
        let side = egui::Frame::new().fill(color(t.panel)).inner_margin(t.gap);
        egui::Panel::left("left").resizable(false).exact_size(230.0).frame(side).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.left(ui));
        });
        egui::Panel::right("right").resizable(false).exact_size(340.0).frame(side).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.right(ui));
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(color(t.stage))).show(ui, |ui| {
            let original = self.source_texture.as_ref().map(|(_, s)| s);
            let shown = match self.compare {
                Compare::Before => original,
                _ => self.texture.as_ref(),
            };
            if let Some(tex) = shown {
                let split = original.filter(|_| self.compare == Compare::Split).map(|s| (s, &mut self.divider));
                let part = self.mask_part.filter(|_| self.compare == Compare::Off);
                let shape = self
                    .doc
                    .layers
                    .get_mut(self.selected)
                    .and_then(|l| l.mask.parts.get_mut(part?))
                    .map(|p| &mut p.shape);
                canvas::show(ui, tex, split, shape, self.brush, &self.src);
            }
        });

        if let Some(mut onboarding) = self.onboarding.take() {
            let before = self.prefs.clone();
            if onboarding.show(&ctx, &mut self.prefs, &mut self.updater) {
                self.prefs.onboarded = true;
            } else {
                self.onboarding = Some(onboarding);
            }
            if self.prefs != before && self.persist {
                if let Err(e) = self.prefs.save() {
                    self.status = format!("Could not save settings: {e}");
                }
            }
        }

        self.record_history(&ctx);
        self.keep_session(false);
        if self.persist && !self.session_is_current() {
            ctx.request_repaint_after(Duration::from_secs(3));
        }
        if std::mem::take(&mut self.live.resend) {
            self.sent = None;
            ctx.request_repaint();
        }
        self.send_render();
        self.take_screenshot(&ctx);
    }
}
