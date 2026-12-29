//! The controls every panel is built from. One set of panels, drawn per style.

use crate::theme::{color, radius};
use egui::emath::Numeric;
use egui::{Align2, FontId, Response, Sense, Stroke, StrokeKind, Ui};
use grit_theme::{Shape, Tokens};
use std::ops::RangeInclusive;

/// The tokens in use this frame.
pub fn tokens(ui: &Ui) -> Tokens {
    ui.data(|d| d.get_temp(egui::Id::NULL)).expect("set at the start of each frame")
}

pub fn set_tokens(ctx: &egui::Context, t: Tokens) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, t));
}

/// A titled, collapsible panel.
pub fn section(ui: &mut Ui, title: &str, open: bool, body: impl FnOnce(&mut Ui)) {
    let t = tokens(ui);
    let id = ui.make_persistent_id(("section", title));
    let mut shown = ui.data_mut(|d| *d.get_temp_mut_or(id, open));
    let ascii = t.style == grit_theme::Style::Ascii;
    egui::Frame::new()
        .fill(color(t.card))
        .stroke(Stroke::new(t.border, color(t.rule)))
        .corner_radius(radius(t.radius))
        .inner_margin(t.padding.min(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let arrow = if shown { "▾" } else { "▸" };
            let text = if ascii { format!("[ {} ] {arrow}", title.to_uppercase()) } else { format!("{title}  {arrow}") };
            let header = egui::RichText::new(text).strong().size(t.font_size + if ascii { -1.0 } else { 1.0 });
            if ui.add(egui::Label::new(header).sense(Sense::click()).selectable(false)).clicked() {
                shown = !shown;
                ui.data_mut(|d| d.insert_temp(id, shown));
            }
            if shown {
                ui.add_space(2.0);
                body(ui);
            }
        });
    ui.add_space((t.gap - 4.0).max(0.0));
}

const LABEL: f32 = 104.0;
const NUMBER: f32 = 52.0;

fn label(ui: &mut Ui, text: &str) {
    let t = tokens(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(LABEL, 20.0), Sense::hover());
    ui.painter().with_clip_rect(rect).text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(t.font_size),
        color(t.muted),
    );
}

/// A labelled slider with a number box for typing an exact value.
pub fn slider<N: Numeric>(ui: &mut Ui, name: &str, value: &mut N, range: RangeInclusive<f64>) -> Response {
    let t = tokens(ui);
    let (low, high) = (*range.start(), *range.end());
    let span = (high - low).max(f64::EPSILON);
    let decimals = if N::INTEGRAL || span >= 20.0 { 0 } else { 2 };
    ui.horizontal(|ui| {
        label(ui, name);
        let width = (ui.available_width() - NUMBER - ui.spacing().item_spacing.x).max(40.0);
        let (rect, mut response) = ui.allocate_exact_size(egui::vec2(width, 20.0), Sense::click_and_drag());
        if let Some(p) = response.interact_pointer_pos() {
            let inset = t.knob / 2.0;
            let at = f64::from((p.x - rect.left() - inset) / (rect.width() - 2.0 * inset).max(1.0)).clamp(0.0, 1.0);
            let mut v = low + at * span;
            if N::INTEGRAL || decimals == 0 {
                v = v.round();
            }
            if v != value.to_f64() {
                *value = N::from_f64(v);
                response.mark_changed();
            }
        }
        let at = ((value.to_f64() - low) / span).clamp(0.0, 1.0) as f32;
        draw_slider(ui, &t, rect, at);
        let number = ui.add_sized(
            [NUMBER, 20.0],
            egui::DragValue::new(value).range(range).speed(span / 300.0).max_decimals(decimals),
        );
        response | number
    })
    .inner
}

fn draw_slider(ui: &Ui, t: &Tokens, rect: egui::Rect, at: f32) {
    let painter = ui.painter();
    let inset = t.knob / 2.0;
    let x = rect.left() + inset + at * (rect.width() - 2.0 * inset);
    let track = egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), t.track));
    let (groove, accent) = (color(t.groove), color(t.accent));
    if t.shape == Shape::Blocks {
        // █ cells with a one-pixel gap
        let mut left = track.left();
        while left + 6.0 <= track.right() {
            let cell = egui::Rect::from_min_size(egui::pos2(left, track.top()), egui::vec2(6.0, track.height()));
            painter.rect_filled(cell, radius(0.0), if left + 3.0 <= x && at > 0.0 { accent } else { groove });
            left += 7.0;
        }
        return;
    }
    painter.rect_filled(track, radius(t.control_radius), groove);
    let filled = egui::Rect::from_min_max(track.min, egui::pos2(x, track.bottom()));
    painter.rect_filled(filled, radius(t.control_radius), accent);
    let centre = egui::pos2(x, rect.center().y);
    match t.shape {
        Shape::RoundKnob => {
            painter.circle(centre, t.knob / 2.0, egui::Color32::WHITE, Stroke::new(0.5, color(t.rule)));
        }
        Shape::RingKnob => {
            painter.circle(centre, t.knob / 2.0, color(t.card), Stroke::new(1.0, color(t.rule)));
            painter.circle_filled(centre, t.knob / 4.0, accent);
        }
        _ => {
            let bar = egui::Rect::from_center_size(centre, egui::vec2(t.knob.max(3.0), 20.0));
            painter.rect(bar.expand(2.0), radius(3.0), color(t.card), Stroke::NONE, StrokeKind::Middle);
            painter.rect_filled(bar, radius(2.0), accent);
        }
    }
}

/// An on/off control: `[x]` in ASCII, a switch elsewhere.
pub fn toggle(ui: &mut Ui, name: &str, on: &mut bool) -> Response {
    let t = tokens(ui);
    let font = FontId::proportional(t.font_size);
    let text_color = ui.visuals().text_color();
    let text = ui.painter().layout_no_wrap(name.to_owned(), font.clone(), text_color);
    let mark = if t.shape == Shape::Blocks { 26.0 } else { 30.0 };
    let (rect, mut response) = ui.allocate_exact_size(egui::vec2(mark + 6.0 + text.size().x, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let painter = ui.painter();
    if t.shape == Shape::Blocks {
        let (glyph, ink) = if *on { ("[x]", color(t.accent)) } else { ("[ ]", color(t.muted)) };
        painter.text(rect.left_center(), Align2::LEFT_CENTER, glyph, font, ink);
    } else {
        let pill = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - 8.0), egui::vec2(mark, 16.0));
        painter.rect_filled(pill, radius(8.0), color(if *on { t.accent } else { t.groove }));
        let knob = egui::pos2(if *on { pill.right() - 8.0 } else { pill.left() + 8.0 }, pill.center().y);
        painter.circle_filled(knob, 6.0, egui::Color32::WHITE);
    }
    painter.galley(egui::pos2(rect.left() + mark + 6.0, rect.center().y - text.size().y / 2.0), text, text_color);
    response
}

/// A labelled drop-down. Returns true when the choice changed.
pub fn choose<T: Clone + PartialEq>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, String)]) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        label(ui, name);
        let current = options.iter().find(|o| o.0 == *value).map_or("Custom", |o| o.1.as_str());
        egui::ComboBox::from_id_salt(name).width(ui.available_width()).selected_text(current).show_ui(ui, |ui| {
            for (v, text) in options {
                if ui.selectable_label(*value == *v, text).clicked() {
                    *value = v.clone();
                    changed = true;
                }
            }
        });
    });
    changed
}

/// [`choose`] for enums whose debug names read well.
pub fn pick<T: Copy + PartialEq + std::fmt::Debug>(ui: &mut Ui, name: &str, value: &mut T, all: &[T]) -> bool {
    let options: Vec<(T, String)> = all.iter().map(|&v| (v, spaced(&format!("{v:?}")))).collect();
    choose(ui, name, value, &options)
}

/// `ContourFlow` → `Contour flow`.
pub fn spaced(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i > 0 && c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn colour(ui: &mut Ui, name: &str, rgb: &mut [u8; 3]) -> bool {
    ui.horizontal(|ui| {
        label(ui, name);
        ui.color_edit_button_srgb(rgb).changed()
    })
    .inner
}

/// A row of mutually exclusive choices.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, all: &[(T, &str)]) {
    ui.horizontal_wrapped(|ui| {
        for &(v, text) in all {
            if ui.selectable_label(*value == v, text).clicked() {
                *value = v;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_spaced() {
        assert_eq!(super::spaced("ContourFlow"), "Contour flow");
        assert_eq!(super::spaced("Normal"), "Normal");
    }
}
