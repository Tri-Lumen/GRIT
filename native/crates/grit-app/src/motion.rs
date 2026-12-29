//! Keyframes and modulation: the controls for animating the selected layer.

use crate::theme::color;
use crate::widgets::{choose, slider, tokens};
use egui::Ui;
use grit_anim::{parameters, Band, Binding, Easing, Key, Lfo, LoopMode, Param, Shape, Source, Timeline, Value};
use grit_doc::Document;

/// What is picked in the panel but not part of the document.
#[derive(Default)]
pub struct Motion {
    parameter: String,
}

fn easings() -> Vec<(Easing, String)> {
    Easing::ALL.map(|e| (e, e.name().to_owned())).to_vec()
}

fn source_controls(ui: &mut Ui, source: &mut Source) {
    let mut kind = match source {
        Source::Lfo(_) => 0,
        Source::Audio(_) => 1,
        Source::Control(_) => 2,
    };
    if choose(ui, "Driven by", &mut kind, &[(0, "Oscillator".into()), (1, "Audio".into()), (2, "MIDI / OSC".into())]) {
        *source = match kind {
            0 => Source::Lfo(Lfo::default()),
            1 => Source::Audio(Band::Bass),
            _ => Source::Control("cc1".into()),
        };
    }
    match source {
        Source::Lfo(lfo) => {
            choose(ui, "Shape", &mut lfo.shape, &Shape::ALL.map(|s| (s, s.name().to_owned())));
            slider(ui, "Rate (Hz)", &mut lfo.rate, 0.05..=10.0);
            slider(ui, "Phase", &mut lfo.phase, 0.0..=1.0);
        }
        Source::Audio(band) => {
            choose(ui, "Band", band, &Band::ALL.map(|b| (b, b.name().to_owned())));
        }
        Source::Control(name) => {
            ui.horizontal(|ui| {
                ui.colored_label(color(tokens(ui).muted), "Control");
                ui.add(egui::TextEdit::singleline(name).char_limit(64));
            });
        }
    }
}

fn label_of<'a>(params: &'a [Param], path: &'a str) -> &'a str {
    params.iter().find(|p| p.path == path).map_or(path, |p| &p.label)
}

/// `time` is where new keys go.
pub fn controls(ui: &mut Ui, motion: &mut Motion, timeline: &mut Timeline, doc: &Document, selected: usize, time: &mut f32) {
    let params = parameters(doc);
    slider(ui, "Length (s)", &mut timeline.duration, 0.5..=60.0);
    let loops = [(LoopMode::Loop, "Loop".into()), (LoopMode::Seamless, "Seamless loop".into()), (LoopMode::Once, "Once".into())];
    choose(ui, "Looping", &mut timeline.looping, &loops);
    let mut at = timeline.local_time(*time);
    if slider(ui, "Time (s)", &mut at, 0.0..=f64::from(timeline.length())).changed() {
        *time = at;
    }

    let prefix = format!("layers.{selected}.");
    let mine: Vec<(String, String)> = params.iter().filter(|p| p.path.starts_with(&prefix)).map(|p| (p.path.clone(), p.label.clone())).collect();
    if mine.is_empty() {
        ui.colored_label(color(tokens(ui).muted), "This layer has nothing to animate.");
    } else {
        if !mine.iter().any(|(p, _)| *p == motion.parameter) {
            // start on a number: visibility is rarely what anyone animates first
            let first = params.iter().find(|p| p.path.starts_with(&prefix) && matches!(p.value, Value::Number(_))).map(|p| p.path.clone());
            motion.parameter = first.unwrap_or_else(|| mine[0].0.clone());
        }
        choose(ui, "Parameter", &mut motion.parameter, &mine);
        ui.horizontal(|ui| {
            let current = params.iter().find(|p| p.path == motion.parameter);
            if ui.button("+ Key").on_hover_text("Keep the control's value at this time").clicked() {
                if let Some(p) = current {
                    timeline.set_key(&p.path, Key { time: at, value: p.value, easing: Easing::EaseInOut });
                }
            }
            if ui.button("+ Modulate").on_hover_text("Drive it from an oscillator, audio or a controller").clicked() && timeline.bindings.len() < grit_anim::MAX_BINDINGS {
                if let Some(p) = current {
                    let amount = ((p.max - p.min) * 0.1) as f32;
                    timeline.bindings.push(Binding { path: p.path.clone(), amount, ..Binding::default() });
                }
            }
        });
        ui.colored_label(color(tokens(ui).muted), "Set the control above, move the time, add a key.");
    }

    let mut remove_track = None;
    for (i, track) in timeline.tracks.iter_mut().enumerate() {
        ui.separator();
        ui.push_id(("track", i), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut track.enabled, "").on_hover_text("On");
                ui.label(label_of(&params, &track.path));
                if ui.small_button("×").on_hover_text("Remove all keys").clicked() {
                    remove_track = Some(i);
                }
            });
            let mut remove_key = None;
            for (k, key) in track.keys.iter_mut().enumerate() {
                ui.push_id(k, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut key.time).speed(0.05).range(0.0..=3600.0).suffix(" s"));
                        match &mut key.value {
                            Value::Number(v) => {
                                ui.add(egui::DragValue::new(v).speed(0.1));
                            }
                            Value::Bool(b) => {
                                ui.checkbox(b, "");
                            }
                            Value::Colour(c) => {
                                let mut rgb = [c[0], c[1], c[2]];
                                if ui.color_edit_button_srgb(&mut rgb).changed() {
                                    *c = [rgb[0], rgb[1], rgb[2], c[3]];
                                }
                            }
                        }
                        egui::ComboBox::from_id_salt("ease").selected_text(key.easing.name()).width(80.0).show_ui(ui, |ui| {
                            for (e, name) in easings() {
                                ui.selectable_value(&mut key.easing, e, name);
                            }
                        });
                        if ui.small_button("×").clicked() {
                            remove_key = Some(k);
                        }
                    });
                });
            }
            if let Some(k) = remove_key {
                track.keys.remove(k);
            }
        });
    }
    if let Some(i) = remove_track {
        timeline.tracks.remove(i);
    }
    timeline.tracks.retain(|t| !t.keys.is_empty());

    let mut remove_binding = None;
    for (i, b) in timeline.bindings.iter_mut().enumerate() {
        ui.separator();
        ui.push_id(("binding", i), |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut b.enabled, "").on_hover_text("On");
                ui.label(format!("~ {}", label_of(&params, &b.path)));
                if ui.small_button("×").on_hover_text("Remove").clicked() {
                    remove_binding = Some(i);
                }
            });
            source_controls(ui, &mut b.source);
            let span = params.iter().find(|p| p.path == b.path).map_or(100.0, |p| p.max - p.min);
            slider(ui, "Amount", &mut b.amount, -span..=span);
            slider(ui, "Offset", &mut b.offset, -span..=span);
            slider(ui, "Smoothing (s)", &mut b.smoothing, 0.0..=2.0);
        });
    }
    if let Some(i) = remove_binding {
        timeline.bindings.remove(i);
    }
}
