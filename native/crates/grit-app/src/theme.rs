//! Turns theme tokens into egui's style and picks each style's typeface.

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use grit_theme::{Rgb, Style, Tokens};
use std::sync::Arc;

pub fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn radius(r: f32) -> CornerRadius {
    CornerRadius::same(r.clamp(0.0, 60.0) as u8)
}

/// The system typeface a style would use natively, where one is installed.
fn system_font(style: Style) -> Option<Vec<u8>> {
    let paths: &[&str] = match style {
        Style::Ascii => &[],
        Style::Mac => &["/System/Library/Fonts/SFNS.ttf", "/usr/share/fonts/opentype/inter/Inter-Regular.otf"],
        Style::WinUi => &["C:\\Windows\\Fonts\\SegUIVar.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"],
        Style::Material => &[
            "/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF/Roboto-Regular.ttf",
            "/usr/share/fonts/truetype/roboto/Roboto-Regular.ttf",
        ],
    };
    paths.iter().find_map(|p| std::fs::read(p).ok())
}

pub fn fonts(style: Style) -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let data = match style {
        Style::Ascii => Some(FontData::from_static(include_bytes!("../assets/jbm-400.ttf"))),
        _ => system_font(style).map(FontData::from_owned),
    };
    if let Some(data) = data {
        f.font_data.insert("ui".into(), Arc::new(data));
        let family = f.families.entry(FontFamily::Proportional).or_default();
        // the built-in fonts stay as fallbacks for symbols
        family.insert(0, "ui".into());
        if style == Style::Ascii {
            f.families.entry(FontFamily::Monospace).or_default().insert(0, "ui".into());
        }
    }
    f
}

pub fn apply(ctx: &egui::Context, t: &Tokens, dark: bool, text_alpha: f32) {
    let mut style = (*ctx.global_style()).clone();
    let text = color(t.text).gamma_multiply(text_alpha);
    let size = t.font_size;
    style.text_styles = [
        (TextStyle::Small, size - 2.0),
        (TextStyle::Body, size),
        (TextStyle::Button, size),
        (TextStyle::Heading, size + 7.0),
        (TextStyle::Monospace, size),
    ]
    .into_iter()
    .map(|(s, px)| {
        let family = if s == TextStyle::Monospace { FontFamily::Monospace } else { FontFamily::Proportional };
        (s, FontId::new(px, family))
    })
    .collect();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(t.padding, 3.0);
    style.spacing.interact_size.y = 20.0;

    let mut v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.override_text_color = Some(text);
    v.panel_fill = color(t.panel);
    v.window_fill = color(t.panel);
    v.window_stroke = Stroke::new(t.border.max(0.5), color(t.rule));
    v.window_corner_radius = radius(t.radius);
    v.menu_corner_radius = radius(t.control_radius.min(12.0));
    v.extreme_bg_color = color(t.background);
    v.faint_bg_color = color(t.card);
    v.selection.bg_fill = color(t.selection);
    v.selection.stroke = Stroke::new(1.0, color(t.accent));
    v.hyperlink_color = color(t.accent);
    let round = radius(t.control_radius);
    let line = Stroke::new(t.border, color(t.rule));
    for (w, fill) in [
        (&mut v.widgets.noninteractive, t.card),
        (&mut v.widgets.inactive, t.card),
        (&mut v.widgets.hovered, t.groove),
        (&mut v.widgets.active, t.selection),
        (&mut v.widgets.open, t.selection),
    ] {
        w.corner_radius = round;
        w.bg_fill = color(fill);
        w.weak_bg_fill = color(fill);
        w.bg_stroke = line;
        w.fg_stroke = Stroke::new(1.0, text);
    }
    v.widgets.hovered.bg_stroke = Stroke::new(t.border.max(1.0), color(t.accent));
    style.visuals = v;
    ctx.set_global_style(style);
}
