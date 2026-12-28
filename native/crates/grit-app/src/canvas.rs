//! The picture, and editing a mask directly on it.

use crate::panels::Brush;
use crate::theme::color;
use crate::widgets::tokens;
use egui::{Pos2, Rect, Sense, Stroke as Line, Ui};
use grit_doc::{Shape, Stroke};
use grit_types::Image;

/// Draws `texture` fitted into the space and lets the pointer edit `shape`.
/// With `split`, `before` covers the picture left of a divider that follows drags.
pub fn show(ui: &mut Ui, texture: &egui::TextureHandle, split: Option<(&egui::TextureHandle, &mut f32)>, shape: Option<&mut Shape>, brush: Brush, source: &Image) {
    let t = tokens(ui);
    let size = texture.resolution_vec2();
    let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let k = ((area.width() - 24.0) / size.x).min((area.height() - 24.0) / size.y).max(0.01);
    let rect = Rect::from_center_size(area.center(), size * k);
    let painter = ui.painter().with_clip_rect(area);
    let whole = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.image(texture.id(), rect, whole, egui::Color32::WHITE);
    if let Some((before, at)) = split {
        if let Some(p) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
            *at = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        }
        let x = rect.left() + *at * rect.width();
        let left = Rect::from_min_max(rect.min, Pos2::new(x, rect.bottom()));
        painter.image(before.id(), left, Rect::from_min_max(Pos2::ZERO, Pos2::new(*at, 1.0)), egui::Color32::WHITE);
        painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Line::new(2.0, color(t.accent)));
        painter.circle_filled(Pos2::new(x, rect.center().y), 6.0, color(t.accent));
        // dragging moves the divider, so the mask is not edited in this view
        return;
    }
    let Some(shape) = shape else { return };

    let norm = |p: Pos2| [(p.x - rect.left()) / rect.width(), (p.y - rect.top()) / rect.height()];
    let screen = |p: [f32; 2]| Pos2::new(rect.left() + p[0] * rect.width(), rect.top() + p[1] * rect.height());
    let long = rect.width().max(rect.height());
    let pointer = response.interact_pointer_pos();
    let origin = ui.input(|i| i.pointer.press_origin());
    let ink = Line::new(1.5, color(t.accent));
    match shape {
        Shape::Linear { from, to } => {
            if let (true, Some(a), Some(b)) = (response.dragged(), origin, pointer) {
                *from = norm(a);
                *to = norm(b);
            }
            painter.line_segment([screen(*from), screen(*to)], ink);
            painter.circle_filled(screen(*from), 5.0, color(t.accent));
            painter.circle_stroke(screen(*to), 5.0, ink);
        }
        Shape::Radial { center, radius, .. } => {
            if let (true, Some(a), Some(b)) = (response.dragged(), origin, pointer) {
                *center = norm(a);
                *radius = (a.distance(b) / long).clamp(0.01, 1.0);
            }
            painter.circle_stroke(screen(*center), *radius * long, ink);
            painter.circle_filled(screen(*center), 4.0, color(t.accent));
        }
        Shape::Brush { strokes } => {
            if let Some(p) = response.hover_pos().or(pointer) {
                painter.circle_stroke(p, brush.radius * long, ink);
            }
            if let Some(p) = pointer {
                let at = norm(p);
                if response.drag_started() || response.clicked() {
                    strokes.push(Stroke { points: vec![at], radius: brush.radius, hardness: brush.hardness, erase: brush.erase });
                } else if response.dragged() {
                    if let Some(s) = strokes.last_mut() {
                        // skip points too close to matter
                        let moved = s.points.last().is_none_or(|q| (q[0] - at[0]).hypot(q[1] - at[1]) > brush.radius * 0.15);
                        if moved {
                            s.points.push(at);
                        }
                    }
                }
            }
        }
        Shape::Colour { rgb, .. } => {
            if let Some(p) = pointer.filter(|p| response.clicked() && rect.contains(*p)) {
                let [x, y] = norm(p);
                let px = source.get(
                    ((x * source.width as f32) as u32).min(source.width.saturating_sub(1)),
                    ((y * source.height as f32) as u32).min(source.height.saturating_sub(1)),
                );
                *rgb = [px[0], px[1], px[2]];
            }
        }
        Shape::Luma { .. } | Shape::Subject | Shape::Depth { .. } => {}
    }
}
