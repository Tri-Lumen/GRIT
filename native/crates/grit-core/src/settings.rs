//! Render settings. Field names are the control ids in index.html and values
//! are in the same slider units, so a settings JSON from the HTML tool maps
//! one-to-one through [`Settings::set`].

use crate::palette::Rgb;

macro_rules! keyed_enum {
    ($(#[$m:meta])* $name:ident { $($v:ident = $k:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
        pub enum $name { $($v),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            pub fn key(self) -> &'static str {
                match self { $($name::$v => $k),+ }
            }
            pub fn from_key(k: &str) -> Option<Self> {
                match k { $($k => Some($name::$v),)+ _ => None }
            }
        }
    };
}

keyed_enum!(Mode { Dither = "dither", Image = "image" });
keyed_enum!(PalMap { Rgb = "rgb", Luma = "luma" });
keyed_enum!(RampCurve { Linear = "linear", Gamma = "gamma", SCurve = "scurve", Film = "film" });
keyed_enum!(Distance { Fast = "fast", Perceptual = "perceptual" });
keyed_enum!(HtShape {
    Round = "round", Square = "square", Diamond = "diamond",
    Ellipse = "ellipse", Line = "line", Cross = "cross",
});
keyed_enum!(Temporal {
    Off = "off", Noise = "noise", Drift = "drift", Roll = "roll", Diag = "diag",
    Spin = "spin", Jitter = "jitter", Pulse = "pulse", Flicker = "flicker", Sweep = "sweep",
});
keyed_enum!(
    /// The effect passes, listed in their default order.
    Effect {
        Blur = "blur", Sharpen = "sharp", Edge = "edge", Posterize = "post", Glow = "bloom",
        Chroma = "chroma", Jpeg = "jpeg", Wave = "wave", Sort = "sort", Slice = "slice",
        Scanlines = "scan", Vignette = "vig",
    }
);

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::Blur => "Blur",
            Effect::Sharpen => "Sharpen",
            Effect::Edge => "Edge detect",
            Effect::Posterize => "Posterize",
            Effect::Glow => "Glow",
            Effect::Chroma => "Chromatic aberration",
            Effect::Jpeg => "JPEG glitch",
            Effect::Wave => "Waveform",
            Effect::Sort => "Pixel sort",
            Effect::Slice => "Slice shift",
            Effect::Scanlines => "Scanlines",
            Effect::Vignette => "Vignette",
        }
    }
    /// Slider maximum (the minimum is always 0).
    pub fn max(self) -> f64 {
        match self {
            Effect::Blur => 4.0,
            Effect::Posterize => 16.0,
            _ => 100.0,
        }
    }
}

/// Everything that affects the pixels of a render.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    pub mode: Mode,
    /// `colormode == "mono"` in the HTML.
    pub mono: bool,

    pub bright: f64,
    pub contrast: f64,
    pub gamma: f64,
    pub sat: f64,
    pub noise: f64,
    pub invert: bool,
    pub fxseed: f64,

    pub fxblur: f64,
    pub fxsharp: f64,
    pub fxedge: f64,
    pub fxpost: f64,
    pub fxbloom: f64,
    pub fxchroma: f64,
    pub fxjpeg: f64,
    pub fxwave: f64,
    pub fxsort: f64,
    pub fxslice: f64,
    pub fxscan: f64,
    pub fxvig: f64,
    /// May be partial; see [`Settings::effect_order`].
    pub fxorder: Vec<Effect>,

    pub cols: f64,
    /// Output pixels per cell. Not applied by `process`; pass to `upscale_nearest`.
    pub cell: f64,
    /// `"ed:<key>"` or `"ord:<key>"`, see [`crate::algorithms`].
    pub algo: String,
    pub strength: f64,
    pub spread: f64,
    pub bias: f64,
    pub serp: bool,

    pub htshape: HtShape,
    pub htangle: f64,
    pub htfreq: f64,
    pub htink: f64,
    pub htgain: f64,
    pub cmyk: bool,
    pub ucr: f64,

    /// See [`crate::palettes`].
    pub palette: String,
    pub levels: f64,
    pub depth: f64,
    pub palmap: PalMap,
    pub rampcurve: RampCurve,
    pub dist: Distance,
    pub c0: Rgb,
    pub c1: Rgb,
    pub ncol: f64,
    /// Used by the `custom` palette; fill with [`crate::extract_palette`].
    pub extracted: Option<Vec<Rgb>>,

    pub tvar: Temporal,
    pub tvamt: f64,
    /// Clip frame number; `None` for stills, which disables temporal variation.
    pub frame: Option<u32>,

    /// Image mode long-edge ceiling; 0 means source resolution.
    pub imgres: u32,
    pub imgpx: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Dither,
            mono: true,
            bright: 0.0,
            contrast: 0.0,
            gamma: 1.0,
            sat: 100.0,
            noise: 0.0,
            invert: false,
            fxseed: 7.0,
            fxblur: 0.0,
            fxsharp: 0.0,
            fxedge: 0.0,
            fxpost: 0.0,
            fxbloom: 0.0,
            fxchroma: 0.0,
            fxjpeg: 0.0,
            fxwave: 0.0,
            fxsort: 0.0,
            fxslice: 0.0,
            fxscan: 0.0,
            fxvig: 0.0,
            fxorder: Effect::ALL.to_vec(),
            cols: 160.0,
            cell: 4.0,
            algo: "ed:fs".into(),
            strength: 100.0,
            spread: 1.0,
            bias: 0.0,
            serp: true,
            htshape: HtShape::Round,
            htangle: 45.0,
            htfreq: 6.0,
            htink: 120.0,
            htgain: 0.0,
            cmyk: false,
            ucr: 70.0,
            palette: "duo".into(),
            levels: 2.0,
            depth: 0.0,
            palmap: PalMap::Rgb,
            rampcurve: RampCurve::Linear,
            dist: Distance::Fast,
            c0: [0x14, 0x14, 0x14],
            c1: [0xf4, 0xf1, 0xe8],
            ncol: 8.0,
            extracted: None,
            tvar: Temporal::Off,
            tvamt: 40.0,
            frame: None,
            imgres: 0,
            imgpx: 1.0,
        }
    }
}

fn parse_hex(s: &str) -> Option<Rgb> {
    let v = u32::from_str_radix(s.strip_prefix('#').unwrap_or(s), 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

impl Settings {
    /// The amount of one effect, in slider units.
    pub fn effect_amount(&self, e: Effect) -> f64 {
        match e {
            Effect::Blur => self.fxblur,
            Effect::Sharpen => self.fxsharp,
            Effect::Edge => self.fxedge,
            Effect::Posterize => self.fxpost,
            Effect::Glow => self.fxbloom,
            Effect::Chroma => self.fxchroma,
            Effect::Jpeg => self.fxjpeg,
            Effect::Wave => self.fxwave,
            Effect::Sort => self.fxsort,
            Effect::Slice => self.fxslice,
            Effect::Scanlines => self.fxscan,
            Effect::Vignette => self.fxvig,
        }
    }

    pub fn effect_amount_mut(&mut self, e: Effect) -> &mut f64 {
        match e {
            Effect::Blur => &mut self.fxblur,
            Effect::Sharpen => &mut self.fxsharp,
            Effect::Edge => &mut self.fxedge,
            Effect::Posterize => &mut self.fxpost,
            Effect::Glow => &mut self.fxbloom,
            Effect::Chroma => &mut self.fxchroma,
            Effect::Jpeg => &mut self.fxjpeg,
            Effect::Wave => &mut self.fxwave,
            Effect::Sort => &mut self.fxsort,
            Effect::Slice => &mut self.fxslice,
            Effect::Scanlines => &mut self.fxscan,
            Effect::Vignette => &mut self.fxvig,
        }
    }

    /// `fxorder` with any passes it omits appended in default order.
    pub fn effect_order(&self) -> Vec<Effect> {
        let mut order = self.fxorder.clone();
        order.extend(Effect::ALL.iter().filter(|e| !self.fxorder.contains(e)));
        order
    }

    /// Apply one HTML control value by id (plus `mode` and `colormode`).
    /// Returns `false`, changing nothing, for unknown ids or unparsable values.
    pub fn set(&mut self, id: &str, value: &str) -> bool {
        macro_rules! num {
            ($f:expr) => {
                match value.parse::<f64>() {
                    Ok(v) => $f = v,
                    Err(_) => return false,
                }
            };
        }
        macro_rules! val {
            ($f:expr, $p:expr) => {
                match $p {
                    Some(v) => $f = v,
                    None => return false,
                }
            };
        }
        let flag = value.parse::<bool>().ok();
        match id {
            "mode" => val!(self.mode, Mode::from_key(value)),
            "colormode" => self.mono = value == "mono",
            "bright" => num!(self.bright),
            "contrast" => num!(self.contrast),
            "gamma" => num!(self.gamma),
            "sat" => num!(self.sat),
            "noise" => num!(self.noise),
            "invert" => val!(self.invert, flag),
            "fxseed" => num!(self.fxseed),
            "fxorder" => {
                self.fxorder = value.split(',').filter_map(Effect::from_key).collect();
            }
            "cols" => num!(self.cols),
            "cell" => num!(self.cell),
            "algo" => self.algo = value.into(),
            "strength" => num!(self.strength),
            "spread" => num!(self.spread),
            "bias" => num!(self.bias),
            "serp" => val!(self.serp, flag),
            "htshape" => val!(self.htshape, HtShape::from_key(value)),
            "htangle" => num!(self.htangle),
            "htfreq" => num!(self.htfreq),
            "htink" => num!(self.htink),
            "htgain" => num!(self.htgain),
            "cmyk" => val!(self.cmyk, flag),
            "ucr" => num!(self.ucr),
            "palette" => self.palette = value.into(),
            "levels" => num!(self.levels),
            "depth" => num!(self.depth),
            "palmap" => val!(self.palmap, PalMap::from_key(value)),
            "rampcurve" => val!(self.rampcurve, RampCurve::from_key(value)),
            "dist" => val!(self.dist, Distance::from_key(value)),
            "c0" => val!(self.c0, parse_hex(value)),
            "c1" => val!(self.c1, parse_hex(value)),
            "ncol" => num!(self.ncol),
            "tvar" => val!(self.tvar, Temporal::from_key(value)),
            "tvamt" => num!(self.tvamt),
            "imgres" => val!(
                self.imgres,
                if value == "src" {
                    Some(0)
                } else {
                    value.parse().ok()
                }
            ),
            "imgpx" => num!(self.imgpx),
            _ => match id.strip_prefix("fx").and_then(Effect::from_key) {
                Some(e) => num!(*self.effect_amount_mut(e)),
                None => return false,
            },
        }
        true
    }
}
