//! The controls for each kind of layer, the histogram, curves and mask editor.

use crate::theme::{color, radius};
use crate::widgets::{choose, colour, pick, section, slider, tabs, toggle, tokens};
use egui::{Color32, Sense, Stroke, Ui};
use grit_ascii::{AsciiColor, AsciiSettings};
use grit_core::{Distance, Effect, HtShape, Mode, PalMap, RampCurve, Settings, Temporal};
use grit_doc::{Combine, DetectSettings, Kind, Layer, Mask, Part, Shape};
use grit_fx::{CurtainDirection, FxSettings, MemoryProgram, PortraitTreatment, SourceTreatment, PALETTES};
use grit_geom::{GeomSettings, GridKind, LayerStyle, LinkMode, MotionMode, NodeShape, StudioMode};
use grit_print::{DotShape, Ink, PlotSettings, PlotStyle, Screening, SepSettings};
use grit_tone::{Histogram, Tone};
use grit_types::BlendMode;

fn keyed<T: Copy + PartialEq>(all: &[T], key: fn(T) -> &'static str) -> Vec<(T, String)> {
    all.iter()
        .map(|&v| {
            let mut name = key(v).to_owned();
            if let Some(first) = name.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            (v, name)
        })
        .collect()
}

pub fn histogram(ui: &mut Ui, h: &Histogram) {
    let t = tokens(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 72.0), Sense::hover());
    ui.painter().rect_filled(rect, radius(t.control_radius), color(t.background));
    draw_bins(ui, rect, h, 150);
    let (low, high) = h.clipping();
    ui.colored_label(color(t.muted), format!("Clipping: shadows {:.1}% · highlights {:.1}%", low * 100.0, high * 100.0));
}

fn draw_bins(ui: &Ui, rect: egui::Rect, h: &Histogram, alpha: u8) {
    let peak = h.peak() as f32;
    for (bins, rgb) in [(&h.r, [235, 60, 60]), (&h.g, [50, 190, 80]), (&h.b, [60, 110, 240])] {
        let ink = Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha);
        // four values per bar keeps it cheap to draw and readable
        for (i, four) in bins.chunks(4).enumerate() {
            let n = four.iter().sum::<u32>() as f32 / 4.0;
            let height = (n / peak).min(1.0) * (rect.height() - 2.0);
            let x = rect.left() + i as f32 * rect.width() / 64.0;
            let bar = egui::Rect::from_min_max(
                egui::pos2(x, rect.bottom() - height),
                egui::pos2(x + rect.width() / 64.0, rect.bottom()),
            );
            ui.painter().rect_filled(bar, radius(0.0), ink);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Default)]
enum Channel {
    #[default]
    Rgb,
    R,
    G,
    B,
}

/// Click to add a point, drag to move it, right-click to remove it.
fn curves(ui: &mut Ui, tone: &mut Tone, histogram: Option<&Histogram>) {
    let t = tokens(ui);
    let id = ui.make_persistent_id("curve");
    let mut channel: Channel = ui.data_mut(|d| *d.get_temp_mut_or_default(id));
    tabs(ui, &mut channel, &[(Channel::Rgb, "RGB"), (Channel::R, "R"), (Channel::G, "G"), (Channel::B, "B")]);
    ui.data_mut(|d| d.insert_temp(id, channel));
    let curve = match channel {
        Channel::Rgb => &mut tone.master,
        Channel::R => &mut tone.r,
        Channel::G => &mut tone.g,
        Channel::B => &mut tone.b,
    };
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 150.0), Sense::click_and_drag());
    ui.painter().rect_filled(rect, radius(t.control_radius), color(t.background));
    if let Some(h) = histogram {
        draw_bins(ui, rect, h, 40);
    }
    for i in 1..4 {
        let f = i as f32 / 4.0;
        let line = Stroke::new(1.0, color(t.rule).gamma_multiply(0.6));
        ui.painter().vline(rect.left() + f * rect.width(), rect.y_range(), line);
        ui.painter().hline(rect.x_range(), rect.top() + f * rect.height(), line);
    }
    let to_screen = |p: [f32; 2]| egui::pos2(rect.left() + p[0] * rect.width(), rect.bottom() - p[1] * rect.height());
    let from_screen = |p: egui::Pos2| {
        [((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0), ((rect.bottom() - p.y) / rect.height()).clamp(0.0, 1.0)]
    };
    let near = |curve: &grit_tone::Curve, p: egui::Pos2| curve.points().iter().position(|&q| to_screen(q).distance(p) < 10.0);
    let held = id.with("held");
    if let Some(p) = response.interact_pointer_pos() {
        if response.secondary_clicked() {
            if let Some(i) = near(curve, p) {
                curve.remove(i);
            }
        } else if response.drag_started() || response.clicked() {
            let i = near(curve, p).unwrap_or_else(|| {
                let [x, y] = from_screen(p);
                curve.insert(x, y)
            });
            ui.data_mut(|d| d.insert_temp(held, i));
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if let Some(i) = ui.data(|d| d.get_temp::<usize>(held)) {
                let [x, y] = from_screen(p);
                curve.move_point(i, x, y);
            }
        }
    }
    let line: Vec<egui::Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|x| to_screen([x, curve.eval(x)])).collect();
    ui.painter().add(egui::Shape::line(line, Stroke::new(2.0, color(t.accent))));
    for &p in curve.points() {
        ui.painter().circle(to_screen(p), 3.5, color(t.background), Stroke::new(1.5, color(t.accent)));
    }
}

fn adjust(ui: &mut Ui, tone: &mut Tone, hist: Option<&Histogram>) {
    curves(ui, tone, hist);
    let l = &mut tone.levels;
    slider(ui, "Black in", &mut l.black, 0.0..=254.0);
    slider(ui, "Midtones", &mut l.gamma, 0.2..=5.0);
    slider(ui, "White in", &mut l.white, 1.0..=255.0);
    slider(ui, "Black out", &mut l.out_black, 0.0..=255.0);
    slider(ui, "White out", &mut l.out_white, 0.0..=255.0);
    if ui.button("Reset").clicked() {
        *tone = Tone::default();
    }
}

fn tone_controls(ui: &mut Ui, s: &mut Settings) {
    section(ui, "Tone", true, |ui| {
        ui.horizontal(|ui| {
            toggle(ui, "Mono", &mut s.mono);
            toggle(ui, "Invert", &mut s.invert);
        });
        slider(ui, "Brightness", &mut s.bright, -100.0..=100.0);
        slider(ui, "Contrast", &mut s.contrast, -100.0..=100.0);
        slider(ui, "Gamma", &mut s.gamma, 0.2..=3.0);
        slider(ui, "Saturation", &mut s.sat, 0.0..=200.0);
        slider(ui, "Grain", &mut s.noise, 0.0..=100.0);
        slider(ui, "Seed", &mut s.fxseed, 1.0..=99.0);
    });
    section(ui, "Effect passes", false, |ui| {
        let order = s.effect_order();
        for (i, &e) in order.iter().enumerate() {
            ui.horizontal(|ui| {
                // passes run top to bottom
                if ui.add_enabled(i > 0, egui::Button::new("^").small()).on_hover_text("Run earlier").clicked() {
                    let mut o = order.clone();
                    o.swap(i, i - 1);
                    s.fxorder = o;
                }
                ui.vertical(|ui| {
                    slider(ui, e.name(), s.effect_amount_mut(e), 0.0..=e.max());
                });
            });
        }
        if ui.button("Default order").clicked() {
            s.fxorder = Effect::ALL.to_vec();
        }
    });
}

fn palette_controls(ui: &mut Ui, s: &mut Settings) {
    section(ui, "Palette", true, |ui| {
        let all: Vec<(String, String)> = grit_core::palettes().iter().map(|p| (p.0.to_owned(), p.1.to_owned())).collect();
        choose(ui, "Palette", &mut s.palette, &all);
        ui.horizontal(|ui| {
            ui.colored_label(color(tokens(ui).muted), "Two-tone inks");
            ui.color_edit_button_srgb(&mut s.c0);
            ui.color_edit_button_srgb(&mut s.c1);
        });
        choose(ui, "Mapping", &mut s.palmap, &keyed(PalMap::ALL, PalMap::key));
        choose(ui, "Ramp curve", &mut s.rampcurve, &keyed(RampCurve::ALL, RampCurve::key));
        choose(ui, "Distance", &mut s.dist, &keyed(Distance::ALL, Distance::key));
        slider(ui, "Levels", &mut s.levels, 2.0..=16.0);
        slider(ui, "Depth", &mut s.depth, 0.0..=8.0);
        slider(ui, "Colours", &mut s.ncol, 2.0..=32.0);
        ui.horizontal(|ui| {
            if ui.button("Import…").on_hover_text("Hex list, GIMP .gpl, Adobe .ase or .pal").clicked() {
                import_palette(ui, s);
            }
            if ui.button("Export…").clicked() {
                export_palette(ui, s);
            }
        });
        let problem = ui.data(|d| d.get_temp::<String>(egui::Id::unique("palette problem")));
        if let Some(p) = problem {
            ui.colored_label(color(tokens(ui).muted), p);
        }
    });
}

fn import_palette(ui: &mut Ui, s: &mut Settings) {
    let Some(path) = rfd::FileDialog::new().add_filter("Palettes", &["hex", "txt", "gpl", "ase", "pal"]).pick_file() else { return };
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let loaded = if size > grit_print::palette::MAX_BYTES as u64 {
        Err("the file is too large".to_owned())
    } else {
        std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| grit_print::palette::parse(&b).map_err(|e| e.to_string()))
    };
    let problem = match loaded {
        Ok(p) if !p.colors.is_empty() => {
            s.extracted = Some(p.colors.iter().map(|c| c.rgb).collect());
            s.palette = "custom".into();
            s.mono = false;
            None
        }
        Ok(_) => Some("Import failed: no colours in the file.".to_owned()),
        Err(e) => Some(format!("Import failed: {e}")),
    };
    note(ui, problem);
}

fn export_palette(ui: &mut Ui, s: &Settings) {
    use grit_print::palette::{Format, Palette, Swatch};
    let mut dialog = rfd::FileDialog::new().set_file_name("palette.gpl");
    for f in Format::ALL {
        dialog = dialog.add_filter(f.extension().to_uppercase(), &[f.extension()]);
    }
    let Some(path) = dialog.save_file() else { return };
    let format = path
        .extension()
        .and_then(|e| e.to_str())
        .and_then(|e| Format::ALL.into_iter().find(|f| f.extension().eq_ignore_ascii_case(e)))
        .unwrap_or(Format::Gpl);
    let colors = grit_core::current_palette(s).into_iter().enumerate().map(|(i, rgb)| Swatch { name: format!("Colour {}", i + 1), rgb }).collect();
    let bytes = grit_print::palette::write(&Palette { name: "GRIT".into(), colors }, format);
    note(ui, std::fs::write(&path, bytes).err().map(|e| format!("Export failed: {e}")));
}

fn note(ui: &Ui, problem: Option<String>) {
    let id = egui::Id::unique("palette problem");
    ui.data_mut(|d| match problem {
        Some(p) => {
            d.insert_temp(id, p);
        }
        None => {
            d.remove::<String>(id);
        }
    });
}

/// Which groups Randomize leaves alone.
#[derive(Clone, Copy, Default)]
struct Locks {
    algorithm: bool,
    palette: bool,
    tone: bool,
}

/// Picks new values for every group that is not locked.
fn shuffle(s: &mut Settings, locks: (bool, bool, bool), mut seed: u64) {
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n.max(1) as u64) as usize
    };
    let (algorithm, palette, tone) = locks;
    if !algorithm {
        let all = grit_core::algorithms();
        s.algo = all[next(all.len())].0.clone();
        s.cell = (1 + next(5)) as f64;
        s.serp = next(2) == 0;
    }
    if !palette {
        let all = grit_core::palettes();
        s.palette = all[next(all.len())].0.to_owned();
        s.mono = false;
    }
    if !tone {
        s.bright = next(41) as f64 - 20.0;
        s.contrast = next(51) as f64 - 15.0;
    }
}

fn randomize(ui: &mut Ui, s: &mut Settings) {
    let id = egui::Id::unique("random locks");
    let mut locks = ui.data(|d| d.get_temp::<Locks>(id)).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        if ui.button("Randomize").clicked() {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
            shuffle(s, (locks.algorithm, locks.palette, locks.tone), now | 1);
        }
        ui.colored_label(color(tokens(ui).muted), "Lock");
        ui.checkbox(&mut locks.algorithm, "Algorithm");
        ui.checkbox(&mut locks.palette, "Palette");
        ui.checkbox(&mut locks.tone, "Tone");
    });
    ui.data_mut(|d| d.insert_temp(id, locks));
}

/// `source` supplies colours for the Extract button.
fn dither(ui: &mut Ui, s: &mut Settings, source: &grit_types::Image) {
    let mut mode = s.mode;
    tabs(ui, &mut mode, &[(Mode::Dither, "Dither"), (Mode::Image, "Image only")]);
    s.mode = mode;
    tone_controls(ui, s);
    if s.mode == Mode::Image {
        section(ui, "Size", true, |ui| {
            slider(ui, "Max edge (0=src)", &mut s.imgres, 0.0..=4096.0);
            slider(ui, "Pixel size", &mut s.imgpx, 1.0..=32.0);
        });
        return;
    }
    section(ui, "Dither", true, |ui| {
        let all: Vec<(String, String)> = grit_core::algorithms().into_iter().map(|a| (a.0, a.1.to_owned())).collect();
        choose(ui, "Algorithm", &mut s.algo, &all);
        slider(ui, "Grid", &mut s.cols, 16.0..=1200.0);
        slider(ui, "Cell", &mut s.cell, 1.0..=16.0);
        slider(ui, "Strength", &mut s.strength, 0.0..=100.0);
        slider(ui, "Spread", &mut s.spread, 0.0..=3.0);
        slider(ui, "Bias", &mut s.bias, -100.0..=100.0);
        toggle(ui, "Serpentine", &mut s.serp);
        choose(ui, "Time variation", &mut s.tvar, &keyed(Temporal::ALL, Temporal::key));
        slider(ui, "Time amount", &mut s.tvamt, 0.0..=100.0);
    });
    randomize(ui, s);
    palette_controls(ui, s);
    if ui.button("Extract palette from image").clicked() {
        s.extracted = Some(grit_core::extract_palette(source, s.ncol as usize));
        s.palette = "custom".into();
        s.mono = false;
    }
    section(ui, "Halftone screen", false, |ui| {
        choose(ui, "Dot shape", &mut s.htshape, &keyed(HtShape::ALL, HtShape::key));
        slider(ui, "Angle", &mut s.htangle, 0.0..=90.0);
        slider(ui, "Frequency", &mut s.htfreq, 2.0..=24.0);
        slider(ui, "Ink", &mut s.htink, 50.0..=200.0);
        slider(ui, "Dot gain", &mut s.htgain, -50.0..=50.0);
        toggle(ui, "CMYK screen", &mut s.cmyk);
        slider(ui, "UCR", &mut s.ucr, 0.0..=100.0);
    });
}

fn ascii(ui: &mut Ui, s: &mut Settings, a: &mut AsciiSettings) {
    section(ui, "ASCII", true, |ui| {
        let sets: Vec<(String, String)> = grit_ascii::charsets().iter().map(|c| (c.key.to_owned(), c.name.to_owned())).collect();
        choose(ui, "Character set", &mut a.charset, &sets);
        if a.charset == "custom" {
            ui.text_edit_singleline(&mut a.custom);
        }
        slider(ui, "Columns", &mut a.cols, 20.0..=400.0);
        slider(ui, "Font size", &mut a.fsize, 4.0..=32.0);
        slider(ui, "Line height", &mut a.lh, 0.6..=1.6);
        slider(ui, "Ramp depth", &mut a.cdepth, 0.0..=64.0);
        slider(ui, "Ramp offset", &mut a.choff, 0.0..=32.0);
        choose(ui, "Ink", &mut a.ink, &keyed(&[AsciiColor::Flat, AsciiColor::Source, AsciiColor::Palette], AsciiColor::key));
        ui.horizontal(|ui| {
            ui.colored_label(color(tokens(ui).muted), "Text / paper");
            for hex in [&mut a.afg, &mut a.abg] {
                let mut rgb = parse_hex(hex);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    *hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                }
            }
        });
        toggle(ui, "Invert ramp", &mut a.rampinv);
        toggle(ui, "Line glyphs on edges", &mut a.edges);
        if a.edges {
            slider(ui, "Edge amount", &mut a.edgeamt, 0.0..=100.0);
        }
        toggle(ui, "Transparent paper", &mut a.atrans);
        slider(ui, "Output scale", &mut a.scale, 1.0..=4.0);
    });
    tone_controls(ui, s);
    palette_controls(ui, s);
}

fn parse_hex(s: &str) -> [u8; 3] {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

fn print_effects(ui: &mut Ui, fx: &mut FxSettings) {
    section(ui, "Source treatment", true, |ui| {
        pick(ui, "Treatment", &mut fx.source.treatment, &[SourceTreatment::Original, SourceTreatment::Hybrid, SourceTreatment::Duotone]);
        let inks: Vec<(grit_fx::Palette, String)> = PALETTES.iter().map(|p| (p.1, p.0.to_owned())).collect();
        if choose(ui, "Ink set", &mut fx.source.palette, &inks) {
            fx.memory.palette = fx.source.palette;
            fx.portrait.palette = fx.source.palette;
        }
        slider(ui, "Opacity", &mut fx.source.opacity, 0.0..=1.0);
        slider(ui, "Hybrid mix", &mut fx.source.hybrid_mix, 0.0..=1.0);
        slider(ui, "Scanlines", &mut fx.scanlines.strength, 0.0..=1.0);
        slider(ui, "Grain", &mut fx.grain.amount, 0.0..=1.0);
    });
    section(ui, "Pixel memory", false, |ui| {
        let m = &mut fx.memory;
        toggle(ui, "Enabled", &mut m.enabled);
        pick(ui, "Program", &mut m.program, &[MemoryProgram::Archive, MemoryProgram::Echo, MemoryProgram::GlyphCloud]);
        slider(ui, "Cell pitch", &mut m.pitch, 3.0..=48.0);
        slider(ui, "Binary cut", &mut m.cut, 0.0..=1.0);
        slider(ui, "Feedback", &mut m.feedback, 0.0..=1.0);
        slider(ui, "Windows", &mut m.windows, 0.0..=10.0);
        slider(ui, "Entropy", &mut m.entropy, 0.0..=1.0);
        slider(ui, "Opacity", &mut m.opacity, 0.0..=1.0);
    });
    section(ui, "Spectral curtain", false, |ui| {
        let c = &mut fx.curtain;
        toggle(ui, "Enabled", &mut c.enabled);
        pick(ui, "Direction", &mut c.direction, &[CurtainDirection::Down, CurtainDirection::Up, CurtainDirection::Both]);
        slider(ui, "Density", &mut c.density, 0.0..=1.0);
        slider(ui, "Length", &mut c.length, 0.0..=1.0);
        slider(ui, "Threshold", &mut c.threshold, 0.0..=1.0);
        slider(ui, "Opacity", &mut c.opacity, 0.0..=1.0);
    });
    section(ui, "Portrait window", false, |ui| {
        let p = &mut fx.portrait;
        toggle(ui, "Enabled", &mut p.enabled);
        toggle(ui, "Follow face", &mut p.track_face);
        pick(ui, "Treatment", &mut p.treatment, &[PortraitTreatment::Halftone, PortraitTreatment::Engrave, PortraitTreatment::Source]);
        slider(ui, "Width", &mut p.width, 0.1..=0.7);
        slider(ui, "Backdrop blur", &mut p.backdrop_blur, 0.0..=1.0);
        slider(ui, "Detail", &mut p.detail, 0.0..=1.0);
    });
}

/// Toggle, opacity, blend and ink for one overlay element, then its own controls.
fn element<T>(ui: &mut Ui, name: &str, settings: &mut T, style: fn(&mut T) -> &mut LayerStyle, body: impl FnOnce(&mut Ui, &mut T)) {
    section(ui, name, false, |ui| {
        let st = style(settings);
        toggle(ui, "Enabled", &mut st.enabled);
        slider(ui, "Opacity", &mut st.opacity, 0.0..=1.0);
        pick(ui, "Blend", &mut st.blend, &BlendMode::ALL);
        let mut rgb = [st.color[0], st.color[1], st.color[2]];
        if colour(ui, "Ink", &mut rgb) {
            st.color = [rgb[0], rgb[1], rgb[2], st.color[3]];
        }
        body(ui, settings);
    });
}

/// The ink list shared by separations and the plotter.
fn inks(ui: &mut Ui, inks: &mut Vec<Ink>, least: usize) {
    let mut delete = None;
    let many = inks.len() > least;
    for (i, ink) in inks.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.color_edit_button_srgb(&mut ink.color);
            ui.add(egui::TextEdit::singleline(&mut ink.name).desired_width(160.0).char_limit(40));
            if many && ui.small_button("×").on_hover_text("Remove ink").clicked() {
                delete = Some(i);
            }
        });
    }
    if let Some(i) = delete {
        inks.remove(i);
    }
    if inks.len() < grit_print::MAX_INKS && ui.button("+ Ink").clicked() {
        inks.push(Ink::new(format!("Ink {}", inks.len() + 1), [0, 150, 90]));
    }
}

fn separations(ui: &mut Ui, s: &mut SepSettings) {
    inks(ui, &mut s.inks, 2);
    ui.horizontal(|ui| {
        ui.colored_label(color(tokens(ui).muted), "Paper");
        ui.color_edit_button_srgb(&mut s.paper);
    });
    let halftone = Screening::Halftone { cell: 6.0, angle: 0.0, shape: DotShape::Round };
    let dither = Screening::Dither { algo: "ed:fs".into() };
    let mut which = match s.screening {
        Screening::Continuous => 0,
        Screening::Halftone { .. } => 1,
        Screening::Dither { .. } => 2,
    };
    if choose(ui, "Screening", &mut which, &[(0, "Continuous".into()), (1, "Halftone".into()), (2, "Dither".into())]) {
        s.screening = [Screening::Continuous, halftone, dither][which].clone();
    }
    match &mut s.screening {
        Screening::Continuous => {}
        Screening::Halftone { cell, angle, shape } => {
            pick(ui, "Dot", shape, &[DotShape::Round, DotShape::Square, DotShape::Line]);
            slider(ui, "Dot period", cell, 2.0..=40.0);
            slider(ui, "Angle", angle, 0.0..=90.0);
        }
        Screening::Dither { algo } => {
            let all: Vec<(String, String)> = grit_core::algorithms().into_iter().map(|a| (a.0, a.1.to_owned())).collect();
            choose(ui, "Algorithm", algo, &all);
        }
    }
    slider(ui, "Ink economy", &mut s.ink_economy, 0.0..=1.0);
    slider(ui, "Misregistration", &mut s.registration, 0.0..=20.0);
    slider(ui, "Seed", &mut s.seed, 0.0..=999.0);
}

fn plotter(ui: &mut Ui, p: &mut PlotSettings) {
    pick(ui, "Style", &mut p.style, &[PlotStyle::Hatch, PlotStyle::CrossHatch, PlotStyle::Stipple, PlotStyle::Contour]);
    inks(ui, &mut p.inks, 1);
    ui.horizontal(|ui| {
        ui.colored_label(color(tokens(ui).muted), "Paper");
        ui.color_edit_button_srgb(&mut p.paper);
    });
    slider(ui, "Width (mm)", &mut p.width_mm, 50.0..=1000.0);
    slider(ui, "Margin (mm)", &mut p.margin_mm, 0.0..=50.0);
    slider(ui, "Pen (mm)", &mut p.pen_mm, 0.1..=2.0);
    slider(ui, "Spacing (mm)", &mut p.spacing_mm, 0.3..=6.0);
    slider(ui, "Angle", &mut p.angle_deg, 0.0..=180.0);
    if p.style == PlotStyle::Contour {
        slider(ui, "Levels", &mut p.contour_levels, 1.0..=32.0);
    }
    slider(ui, "Ink economy", &mut p.ink_economy, 0.0..=1.0);
    toggle(ui, "Shorten pen travel", &mut p.optimize);
}

fn detection(ui: &mut Ui, d: &mut DetectSettings) {
    toggle(ui, "Faces", &mut d.faces);
    toggle(ui, "Face mesh", &mut d.mesh);
    toggle(ui, "Body pose", &mut d.skeleton);
    toggle(ui, "Objects", &mut d.objects);
    toggle(ui, "Scores", &mut d.labels);
    let mut rgb = [d.color[0], d.color[1], d.color[2]];
    if colour(ui, "Ink", &mut rgb) {
        d.color = [rgb[0], rgb[1], rgb[2], d.color[3]];
    }
    slider(ui, "Line width", &mut d.width, 0.0..=12.0);
    ui.colored_label(color(tokens(ui).muted), "Models run on this computer. Width 0 is automatic.");
}

fn geometry(ui: &mut Ui, g: &mut GeomSettings) {
    section(ui, "Field", true, |ui| {
        slider(ui, "Node density", &mut g.analysis.node_density, 0.0..=1.0);
        slider(ui, "Edge threshold", &mut g.analysis.edge_threshold, 0.0..=1.0);
        slider(ui, "Spacing", &mut g.analysis.min_spacing, 4.0..=60.0);
        slider(ui, "Seed", &mut g.seed, 0.0..=999.0);
    });
    element(ui, "Nodes", &mut g.nodes, |x| &mut x.style, |ui, n| {
        pick(ui, "Shape", &mut n.shape, &[NodeShape::Circle, NodeShape::Square, NodeShape::Diamond, NodeShape::Cross, NodeShape::Bracket, NodeShape::Mixed]);
        slider(ui, "Min size", &mut n.min_size, 1.0..=40.0);
        slider(ui, "Max size", &mut n.max_size, 1.0..=80.0);
        slider(ui, "Hierarchy", &mut n.hierarchy, 0.0..=1.0);
        slider(ui, "Variation", &mut n.variation, 0.0..=1.0);
        slider(ui, "Point radius", &mut n.point_radius, 0.0..=6.0);
        slider(ui, "Stroke", &mut n.stroke, 0.0..=4.0);
    });
    element(ui, "Links", &mut g.links, |x| &mut x.style, |ui, l| {
        pick(ui, "System", &mut l.mode, &[LinkMode::Proximity, LinkMode::Delaunay, LinkMode::EdgeChain, LinkMode::Radial, LinkMode::Orthogonal, LinkMode::Hybrid]);
        slider(ui, "Max distance", &mut l.max_distance, 10.0..=200.0);
        slider(ui, "Confidence", &mut l.confidence, 0.0..=0.7);
        slider(ui, "Weight", &mut l.weight, 0.2..=4.0);
    });
    element(ui, "Anchors", &mut g.anchors, |x| &mut x.style, |ui, a| {
        ui.horizontal(|ui| {
            toggle(ui, "Arcs", &mut a.arcs);
            toggle(ui, "Boxes", &mut a.boxes);
        });
        toggle(ui, "Crosshairs", &mut a.crosshairs);
        slider(ui, "Count", &mut a.count, 1.0..=40.0);
        slider(ui, "Size", &mut a.size, 10.0..=150.0);
    });
    element(ui, "Circle chain", &mut g.chain, |x| &mut x.style, |ui, c| {
        slider(ui, "Circles", &mut c.count, 3.0..=15.0);
        slider(ui, "Angle", &mut c.angle, -180.0..=180.0);
        slider(ui, "Base radius", &mut c.base_radius, 10.0..=250.0);
        slider(ui, "Ratio", &mut c.ratio, 0.55..=1.8);
        toggle(ui, "Intersections", &mut c.intersections);
    });
    element(ui, "Labels", &mut g.labels, |x| &mut x.style, |ui, l| {
        slider(ui, "Count", &mut l.count, 1.0..=100.0);
        slider(ui, "Size", &mut l.size, 6.0..=30.0);
    });
    element(ui, "Grid", &mut g.grid, |x| &mut x.style, |ui, r| {
        pick(ui, "Program", &mut r.kind, &[GridKind::Measure, GridKind::Editorial, GridKind::Fragment, GridKind::Data]);
        slider(ui, "Modules", &mut r.modules, 4.0..=28.0);
        slider(ui, "Gutter", &mut r.gutter, 0.0..=20.0);
        slider(ui, "Negative space", &mut r.negative_space, 0.0..=1.0);
    });
    element(ui, "Contour studio", &mut g.studio, |x| &mut x.style, |ui, s| {
        pick(ui, "Method", &mut s.mode, &[StudioMode::Isolines, StudioMode::Engraving]);
        slider(ui, "Levels", &mut s.levels, 4.0..=32.0);
        slider(ui, "Line spacing", &mut s.spacing, 4.0..=40.0);
        slider(ui, "Line length", &mut s.length, 10.0..=250.0);
        slider(ui, "Weight", &mut s.weight, 0.2..=4.0);
    });
    section(ui, "Motion", false, |ui| {
        let m = &mut g.motion;
        pick(ui, "Mode", &mut m.mode, &[
            MotionMode::Off, MotionMode::ContourFlow, MotionMode::Pulse, MotionMode::ScanSweep, MotionMode::Parallax,
            MotionMode::Assemble, MotionMode::Orbit, MotionMode::EdgeWave, MotionMode::GlitchSlice,
        ]);
        slider(ui, "Speed", &mut m.speed, 0.0..=2.0);
        slider(ui, "Amount", &mut m.amount, 0.0..=1.0);
    });
}

pub fn layer_controls(ui: &mut Ui, layer: &mut Layer, source: &grit_types::Image, hist: Option<&Histogram>) {
    match &mut layer.kind {
        Kind::Adjust(tone) => section(ui, "Levels + curves", true, |ui| adjust(ui, tone, hist)),
        Kind::Dither(s) => dither(ui, s, source),
        Kind::Ascii(s, a) => ascii(ui, s, a),
        Kind::Print(fx) => print_effects(ui, fx),
        Kind::Geometry(g) => geometry(ui, g),
        Kind::Detect(d) => section(ui, "Detection", true, |ui| detection(ui, d)),
        Kind::Separation(s) => section(ui, "Separations", true, |ui| separations(ui, s)),
        Kind::Plot(p) => section(ui, "Plotter", true, |ui| plotter(ui, p)),
    }
}

/// What the pointer does on the picture while a mask part is selected.
#[derive(Clone, Copy, PartialEq)]
pub struct Brush {
    pub radius: f32,
    pub hardness: f32,
    pub erase: bool,
}

impl Default for Brush {
    fn default() -> Self {
        Self { radius: 0.05, hardness: 0.6, erase: false }
    }
}

pub fn mask_controls(ui: &mut Ui, mask: &mut Mask, selected: &mut Option<usize>, brush: &mut Brush, show: &mut bool, detection: bool) {
    ui.horizontal(|ui| {
        toggle(ui, "Show mask", show);
        toggle(ui, "Invert", &mut mask.invert);
    });
    ui.menu_button("+ Add to mask", |ui| {
        for shape in Shape::all() {
            if matches!(shape, Shape::Subject | Shape::Depth { .. }) && !detection {
                continue;
            }
            if ui.button(shape.name()).clicked() {
                mask.parts.push(Part { combine: Combine::Add, shape });
                *selected = Some(mask.parts.len() - 1);
                ui.close();
            }
        }
    });
    if mask.parts.is_empty() {
        ui.colored_label(color(tokens(ui).muted), "No mask: the layer applies everywhere.");
        return;
    }
    let mut remove = None;
    for (i, part) in mask.parts.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            if ui.selectable_label(*selected == Some(i), part.shape.name()).clicked() {
                *selected = Some(i);
            }
            egui::ComboBox::from_id_salt(("combine", i)).width(90.0).selected_text(format!("{:?}", part.combine)).show_ui(ui, |ui| {
                for c in [Combine::Add, Combine::Subtract, Combine::Intersect] {
                    ui.selectable_value(&mut part.combine, c, format!("{c:?}"));
                }
            });
            if ui.small_button("×").on_hover_text("Remove").clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        mask.parts.remove(i);
        *selected = None;
    }
    let Some(part) = selected.and_then(|i| mask.parts.get_mut(i)) else { return };
    let hint = |ui: &mut Ui, text: &str| {
        ui.colored_label(color(tokens(ui).muted), text);
    };
    match &mut part.shape {
        Shape::Linear { .. } => hint(ui, "Drag on the picture from full to none."),
        Shape::Radial { radius, feather, .. } => {
            hint(ui, "Drag on the picture from the centre out.");
            slider(ui, "Radius", radius, 0.01..=1.0);
            slider(ui, "Feather", feather, 0.0..=1.0);
        }
        Shape::Brush { strokes } => {
            hint(ui, "Paint on the picture.");
            slider(ui, "Size", &mut brush.radius, 0.005..=0.3);
            slider(ui, "Hardness", &mut brush.hardness, 0.0..=1.0);
            toggle(ui, "Eraser", &mut brush.erase);
            ui.horizontal(|ui| {
                if ui.button("Undo stroke").clicked() {
                    strokes.pop();
                }
                if ui.button("Clear").clicked() {
                    strokes.clear();
                }
            });
        }
        Shape::Luma { low, high, softness } => {
            slider(ui, "From", low, 0.0..=1.0);
            slider(ui, "To", high, 0.0..=1.0);
            slider(ui, "Softness", softness, 0.0..=0.5);
        }
        Shape::Colour { rgb, tolerance, softness } => {
            hint(ui, "Click the picture to pick the colour.");
            colour(ui, "Colour", rgb);
            slider(ui, "Tolerance", tolerance, 0.0..=1.0);
            slider(ui, "Softness", softness, 0.0..=0.5);
        }
        Shape::Subject => hint(ui, "Selects people or the main subject."),
        Shape::Depth { low, high, softness } => {
            slider(ui, "Far limit", low, 0.0..=1.0);
            slider(ui, "Near limit", high, 0.0..=1.0);
            slider(ui, "Softness", softness, 0.0..=0.5);
            hint(ui, "Estimated distance: 1 is nearest. The first render takes a few seconds.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn randomize_respects_locks() {
        let start = Settings::default();
        for seed in 1..200u64 {
            let mut s = start.clone();
            shuffle(&mut s, (true, true, true), seed * 2_654_435_761);
            assert_eq!(s, start);
            shuffle(&mut s, (true, false, true), seed * 2_654_435_761);
            assert_eq!((&s.algo, s.cell, s.bright), (&start.algo, start.cell, start.bright));
            shuffle(&mut s, (false, false, false), seed * 2_654_435_761);
            assert!((1.0..=5.0).contains(&s.cell));
        }
    }
}
