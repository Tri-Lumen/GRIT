//! Looks and the settings JSON shared with the HTML tool (`CFG_IDS`).

use crate::{round, tables, AsciiColor, AsciiSettings, Look};
use grit_core::{Effect, Mode, Rgb, Settings};
use serde_json::{json, Map, Value};

/// The HTML's three mode tabs. `grit_core::Mode` has no ASCII.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ViewMode {
    #[default]
    Dither,
    Ascii,
    Image,
}

impl ViewMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Dither => "dither",
            Self::Ascii => "ascii",
            Self::Image => "image",
        }
    }
    pub fn from_key(k: &str) -> Option<Self> {
        [Self::Dither, Self::Ascii, Self::Image]
            .into_iter()
            .find(|m| m.key() == k)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SizeMode {
    #[default]
    Multiplier,
    LongEdge,
    Preset,
}

impl SizeMode {
    pub fn key(self) -> &'static str {
        match self {
            Self::Multiplier => "multiplier",
            Self::LongEdge => "longedge",
            Self::Preset => "preset",
        }
    }
}

/// `(key, name, width, height)` of the standard export sizes.
pub const SIZE_PRESETS: [(&str, &str, u32, u32); 8] = [
    ("sq1080", "Square 1080", 1080, 1080),
    ("pt1350", "Portrait 1350", 1080, 1350),
    ("story", "Story 1920", 1080, 1920),
    ("hd", "HD 1920×1080", 1920, 1080),
    ("uhd", "4K 3840×2160", 3840, 2160),
    ("a4", "A4 at 300dpi", 2480, 3508),
    ("a3", "A3 at 300dpi", 3508, 4961),
    ("letter", "Letter at 300dpi", 2550, 3300),
];

/// Controls that shape exports and playback rather than pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportSettings {
    pub sizemode: SizeMode,
    pub oscale: f64,
    pub targetpx: f64,
    pub sizepreset: String,
    pub toclip: bool,
    pub vfps: f64,
    pub vloop: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            sizemode: SizeMode::Multiplier,
            oscale: 1.0,
            targetpx: 2048.0,
            sizepreset: "sq1080".into(),
            toclip: false,
            vfps: 12.0,
            vloop: true,
        }
    }
}

impl ExportSettings {
    /// The whole-number multiplier for an output that is `w` × `h` at 1x.
    pub fn scale(&self, w: u32, h: u32) -> u32 {
        if self.sizemode == SizeMode::Multiplier {
            return round(self.oscale).max(1.0) as u32;
        }
        if w == 0 || h == 0 {
            return 1;
        }
        let (tw, th) = if self.sizemode == SizeMode::LongEdge {
            let t = round(self.targetpx).max(64.0);
            if w >= h {
                (t, f64::INFINITY)
            } else {
                (f64::INFINITY, t)
            }
        } else {
            let p = SIZE_PRESETS
                .iter()
                .find(|p| p.0 == self.sizepreset)
                .unwrap_or(&SIZE_PRESETS[0]);
            (f64::from(p.2), f64::from(p.3))
        };
        (tw / f64::from(w)).min(th / f64::from(h)).floor().max(1.0) as u32
    }
}

/// Everything one settings JSON holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub mode: ViewMode,
    /// `settings.mode` follows `mode` (ASCII uses `Dither`).
    pub settings: Settings,
    pub ascii: AsciiSettings,
    pub export: ExportSettings,
}

impl Config {
    fn set_mode(&mut self, m: ViewMode) {
        self.mode = m;
        self.settings.mode = if m == ViewMode::Image {
            Mode::Image
        } else {
            Mode::Dither
        };
    }

    /// Apply one control value by HTML id. Returns `false`, changing nothing,
    /// for unknown ids or unparsable values.
    pub fn set(&mut self, id: &str, value: &str) -> bool {
        let num = value.parse::<f64>().ok().filter(|v| v.is_finite());
        let flag = value.parse::<bool>().ok();
        macro_rules! put {
            ($f:expr, $v:expr) => {
                match $v {
                    Some(v) => $f = v,
                    None => return false,
                }
            };
        }
        let a = &mut self.ascii;
        let e = &mut self.export;
        match id {
            "mode" => match ViewMode::from_key(value) {
                Some(m) => self.set_mode(m),
                None => return false,
            },
            "acols" => put!(a.cols, num),
            "charset" => a.charset = value.into(),
            "custom" => a.custom = value.into(),
            "rampinv" => put!(a.rampinv, flag),
            "cdepth" => put!(a.cdepth, num),
            "choff" => put!(a.choff, num),
            "fsize" => put!(a.fsize, num),
            "lh" => put!(a.lh, num),
            "font" => a.font = value.into(),
            "acolor" => put!(a.ink, AsciiColor::from_key(value)),
            "afg" => a.afg = value.into(),
            "abg" => a.abg = value.into(),
            "atrans" => put!(a.atrans, flag),
            "edges" => put!(a.edges, flag),
            "edgeamt" => put!(a.edgeamt, num),
            "oscale" => {
                put!(e.oscale, num);
                a.scale = round(e.oscale).clamp(1.0, 64.0) as u32;
            }
            "sizemode" => put!(
                e.sizemode,
                [SizeMode::Multiplier, SizeMode::LongEdge, SizeMode::Preset]
                    .into_iter()
                    .find(|m| m.key() == value)
            ),
            "targetpx" => put!(e.targetpx, num),
            "sizepreset" => e.sizepreset = value.into(),
            "toclip" => put!(e.toclip, flag),
            "vfps" => put!(e.vfps, num),
            "vloop" => put!(e.vloop, flag),
            _ => return self.settings.set(id, value),
        }
        true
    }
}

pub fn looks() -> &'static [Look] {
    tables::LOOKS
}

pub fn look(key: &str) -> Option<&'static Look> {
    tables::LOOKS.iter().find(|l| l.key == key)
}

/// The look layered over the defaults, so it always gives the same picture.
/// Only the extracted palette and clip frame survive from `current`.
pub fn apply_look(look: &Look, current: &Config) -> Config {
    let mut c = Config::default();
    for (id, value) in look.cfg {
        c.set(id, value);
    }
    c.set("mode", look.mode);
    c.set("colormode", look.colormode);
    c.settings.extracted = current.settings.extracted.clone();
    c.settings.frame = current.settings.frame;
    c
}

fn hex_of(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

/// The JSON the HTML tool's "Copy settings" produces and accepts.
pub fn to_json(c: &Config) -> String {
    let s = &c.settings;
    let a = &c.ascii;
    let e = &c.export;
    let mut o = Map::new();
    let mut put = |k: &str, v: Value| {
        o.insert(k.into(), v);
    };
    put("mode", json!(c.mode.key()));
    put("colormode", json!(if s.mono { "mono" } else { "color" }));
    // sliders, selects and inputs are strings in the DOM; checkboxes booleans
    for (k, v) in [
        ("bright", s.bright),
        ("contrast", s.contrast),
        ("gamma", s.gamma),
        ("sat", s.sat),
        ("noise", s.noise),
        ("cols", s.cols),
        ("cell", s.cell),
        ("strength", s.strength),
        ("spread", s.spread),
        ("bias", s.bias),
        ("levels", s.levels),
        ("ncol", s.ncol),
        ("acols", a.cols),
        ("fsize", a.fsize),
        ("lh", a.lh),
        ("oscale", e.oscale),
        ("vfps", e.vfps),
        ("depth", s.depth),
        ("htangle", s.htangle),
        ("htfreq", s.htfreq),
        ("htink", s.htink),
        ("htgain", s.htgain),
        ("ucr", s.ucr),
        ("fxseed", s.fxseed),
        ("tvamt", s.tvamt),
        ("choff", a.choff),
        ("cdepth", a.cdepth),
        ("targetpx", e.targetpx),
        ("imgpx", s.imgpx),
    ] {
        put(k, json!(v.to_string()));
    }
    for effect in Effect::ALL {
        put(
            &format!("fx{}", effect.key()),
            json!(s.effect_amount(*effect).to_string()),
        );
    }
    let order: Vec<&str> = s.effect_order().iter().map(|e| e.key()).collect();
    for (k, v) in [
        ("algo", s.algo.as_str()),
        ("palette", &s.palette),
        ("charset", &a.charset),
        ("custom", &a.custom),
        ("font", &a.font),
        ("acolor", a.ink.key()),
        ("afg", &a.afg),
        ("abg", &a.abg),
        ("palmap", s.palmap.key()),
        ("rampcurve", s.rampcurve.key()),
        ("dist", s.dist.key()),
        ("htshape", s.htshape.key()),
        ("fxorder", &order.join(",")),
        ("tvar", s.tvar.key()),
        ("sizemode", e.sizemode.key()),
        ("sizepreset", &e.sizepreset),
    ] {
        put(k, json!(v));
    }
    put("c0", json!(hex_of(s.c0)));
    put("c1", json!(hex_of(s.c1)));
    put(
        "imgres",
        json!(if s.imgres == 0 {
            "src".into()
        } else {
            s.imgres.to_string()
        }),
    );
    for (k, v) in [
        ("invert", s.invert),
        ("serp", s.serp),
        ("cmyk", s.cmyk),
        ("rampinv", a.rampinv),
        ("atrans", a.atrans),
        ("toclip", e.toclip),
        ("vloop", e.vloop),
    ] {
        put(k, json!(v));
    }
    // native only, so left out of untouched settings to match the HTML tool's
    let d = AsciiSettings::default();
    if (a.edges, a.edgeamt) != (d.edges, d.edgeamt) {
        put("edges", json!(a.edges));
        put("edgeamt", json!(a.edgeamt.to_string()));
    }
    if let Some(p) = &s.extracted {
        put("extracted", json!(p));
    }
    Value::Object(o).to_string()
}

/// Apply settings JSON over `base`, as pasting into the HTML tool does: keys
/// that are absent, unknown or unparsable leave the current value.
pub fn from_json(text: &str, base: &Config) -> Result<Config, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let o = v.as_object().ok_or("settings JSON must be an object")?;
    let mut c = base.clone();
    for (k, v) in o {
        match v {
            Value::String(s) => c.set(k, s),
            Value::Number(n) => c.set(k, &n.to_string()),
            Value::Bool(b) => c.set(k, &b.to_string()),
            _ => false,
        };
    }
    if let Some(list) = o.get("extracted").and_then(Value::as_array) {
        let pal: Option<Vec<Rgb>> = list
            .iter()
            .map(|c| {
                let c = c.as_array().filter(|c| c.len() == 3)?;
                let at = |i: usize| c[i].as_u64().map(|v| v.min(255) as u8);
                Some([at(0)?, at(1)?, at(2)?])
            })
            .collect();
        if let Some(p) = pal {
            c.settings.extracted = Some(p);
        }
    }
    Ok(c)
}
