//! First launch: pick a style, see what the hardware offers, add extras.

use crate::update::Updater;
use crate::prefs::Prefs;
use crate::theme::color;
use crate::widgets::{tabs, toggle, tokens};
use grit_theme::Style;
use std::sync::mpsc::{channel, Receiver};

/// What this computer offers, gathered off the UI thread.
pub struct Hardware {
    pub gpu: Option<(String, bool)>,
    pub cores: usize,
    pub ffmpeg: bool,
}

fn probe() -> Receiver<Hardware> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let gpu = grit_doc::gpu_name();
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let ffmpeg = grit_media::Tools::locate().is_ok();
        let _ = tx.send(Hardware { gpu, cores, ffmpeg });
    });
    rx
}

fn ffmpeg_command() -> &'static str {
    if cfg!(windows) {
        "winget install Gyan.FFmpeg"
    } else if cfg!(target_os = "macos") {
        "brew install ffmpeg"
    } else {
        "sudo apt install ffmpeg"
    }
}

pub struct Onboarding {
    pub step: usize,
    pending: Receiver<Hardware>,
    hardware: Option<Hardware>,
}

const TITLES: [&str; 4] = ["Choose how GRIT looks", "Your hardware", "Extras", "Defaults"];

impl Onboarding {
    pub fn new(step: usize) -> Self {
        Self { step: step.min(3), pending: probe(), hardware: None }
    }

    /// Returns true when the user has finished.
    pub fn show(&mut self, ctx: &egui::Context, prefs: &mut Prefs, updater: &mut Updater) -> bool {
        if let Ok(h) = self.pending.try_recv() {
            self.hardware = Some(h);
        } else if self.hardware.is_none() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        let mut done = false;
        egui::Modal::new(egui::Id::unique("onboarding")).show(ctx, |ui| {
            ui.set_width(640.0);
            ui.set_height(330.0);
            let t = tokens(ui);
            ui.horizontal(|ui| {
                for i in 0..4 {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(154.0, 4.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, color(if i <= self.step { t.accent } else { t.groove }));
                }
            });
            ui.add_space(8.0);
            ui.heading(TITLES[self.step]);
            ui.add_space(6.0);
            let muted = color(t.muted);
            match self.step {
                0 => style_step(ui, prefs),
                1 => match &self.hardware {
                    None => {
                        ui.colored_label(muted, "Checking…");
                    }
                    Some(h) => {
                        let gpu = match &h.gpu {
                            Some((name, false)) => format!("{name}: used for ordered dithering"),
                            Some((name, true)) => format!("{name} is software only, so the processor is used"),
                            None => "None found, so the processor is used".into(),
                        };
                        for (what, value) in [
                            ("Graphics", gpu),
                            ("Processor", format!("{} threads: dithering, effects, detection", h.cores)),
                            ("Video and audio", if h.ffmpeg { "ffmpeg found" } else { "ffmpeg not found" }.into()),
                        ] {
                            ui.horizontal(|ui| {
                                ui.colored_label(muted, what);
                                ui.label(value);
                            });
                        }
                    }
                },
                2 => {
                    let found = self.hardware.as_ref().is_some_and(|h| h.ffmpeg);
                    ui.strong("Video and audio (ffmpeg)");
                    if found {
                        ui.colored_label(muted, "Installed.");
                    } else {
                        ui.colored_label(muted, "Needed for video, audio and MP4/GIF export. Run this in a terminal:");
                        ui.horizontal(|ui| {
                            ui.code(ffmpeg_command());
                            if ui.button("Copy").clicked() {
                                ui.ctx().copy_text(ffmpeg_command().into());
                            }
                            if ui.button("Check again").clicked() {
                                self.hardware = None;
                                self.pending = probe();
                            }
                        });
                    }
                    ui.add_space(10.0);
                    toggle(ui, "Subject detection in masks", &mut prefs.detection);
                    ui.colored_label(muted, "The models are included with the app and run on this computer.");
                }
                _ => {
                    toggle(ui, "Use the graphics processor when it can help", &mut prefs.use_gpu);
                    ui.add_space(10.0);
                    toggle(ui, "Check for updates when GRIT starts", &mut prefs.update_check);
                    ui.colored_label(muted, "This asks GitHub for the latest release. Nothing about you or your pictures is sent.");
                    updater.show(ui, muted);
                    ui.add_space(10.0);
                    ui.colored_label(muted, "You can reopen this from Settings.");
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
                ui.horizontal(|ui| {
                    let next = if self.step == 3 { "Start editing" } else { "Continue" };
                    if ui.button(next).clicked() {
                        if self.step == 3 {
                            done = true;
                        } else {
                            self.step += 1;
                        }
                    }
                    if ui.add_enabled(self.step > 0, egui::Button::new("Back")).clicked() {
                        self.step -= 1;
                    }
                });
            });
        });
        done
    }
}

fn style_step(ui: &mut egui::Ui, prefs: &mut Prefs) {
    let t = tokens(ui);
    ui.horizontal(|ui| {
        for s in Style::ALL {
            let note = match s {
                Style::Ascii => "[x] ████░░",
                Style::Mac => "Rounded",
                Style::WinUi => "WinUI 3 look",
                Style::Material => "Tonal",
            };
            let chosen = prefs.style == s;
            let button = egui::Button::new(format!("{}\n\n{note}", s.name()))
                .min_size(egui::vec2(150.0, 100.0))
                .fill(color(if chosen { t.selection } else { t.card }))
                .stroke(egui::Stroke::new(2.0, color(if chosen { t.accent } else { t.rule })));
            if ui.add(button).clicked() {
                prefs.style = s;
            }
        }
    });
    ui.add_space(8.0);
    tabs(ui, &mut prefs.dark, &[(None, "Follow system"), (Some(false), "Light"), (Some(true), "Dark")]);
    ui.colored_label(color(t.muted), "The accent colour follows the system.");
}
