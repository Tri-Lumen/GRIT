//! Parameter definitions, and reading them back into grit-core [`Settings`].

use crate::ffi::*;
use crate::host::Suites;
use grit_core::{Settings, Temporal};
use std::ffi::{c_int, CStr, CString};

// Choice parameters are saved in projects as an index, so these orders are
// frozen. Anything grit-core adds later is shown after them until it is
// appended here.
const ALGO_ORDER: &str =
    "ed:fs ed:ffs ed:jjn ed:stucki ed:atkinson ed:burkes ed:sierra3 ed:sierra2 ed:sierraL ed:stevenson \
    ed:fan ed:shiaufan ed:shiaufan2 ed:atkinson6 ed:burkeslite ed:pigeon ed:riemersma ed:smear \
    ed:fall ed:diagdrift ed:updown ed:split ed:ostro ord:bayer2 ord:bayer4 ord:bayer8 \
    ord:bayer16 ord:bayer32 ord:cluster4 ord:cluster6 ord:cluster16 ord:halftone8 ord:spiral8 \
    ord:cross8 ord:mezzo ord:magic3 ord:hline ord:vline ord:diag ord:check ord:screen ord:ign \
    ord:blue16 ord:blue32 ord:blue ord:sine ord:rings ord:spiralmod ord:plasma ord:weave \
    ord:moire ord:white ord:none";
const PALETTE_ORDER: &str =
    "duo gray gameboy gbpocket cga cga16 win16 c64 spectrum msx apple2 teletext pico8 nes vboy \
    nokia mac1bit obradinn amber green vapor cyber ice rust paper riso risofluo cmykpal duoblor \
    duopkteal cyanotype sepia selenium platinum warmgray coolgray sweetie solar";

/// `(key, label)` in the frozen order, newcomers last.
fn stable(frozen: &str, available: Vec<(String, &'static str)>) -> Vec<(String, &'static str)> {
    let rank = |k: &str| frozen.split_whitespace().position(|f| f == k);
    let mut out = available;
    out.sort_by_key(|(k, _)| rank(k).unwrap_or(usize::MAX));
    out
}

pub fn algorithm_choices() -> Vec<(String, &'static str)> {
    stable(ALGO_ORDER, grit_core::algorithms())
}

/// The extracted-from-image palette is left out: re-extracting on every frame
/// would make the colours flicker.
pub fn palette_choices() -> Vec<(String, &'static str)> {
    let all = grit_core::palettes()
        .into_iter()
        .filter(|p| p.0 != "custom")
        .map(|(k, n)| (k.to_owned(), n))
        .collect();
    stable(PALETTE_ORDER, all)
}

const ANIMATIONS: &[&CStr] = &[
    c"Off",
    c"Animated noise",
    c"Drift horizontal",
    c"Roll vertical",
    c"Drift diagonal",
    c"Spin",
    c"Jitter",
    c"Pulse",
    c"Flicker",
    c"Sweep",
];

enum Kind {
    Int { def: c_int, min: c_int, max: c_int },
    Double { def: f64, min: f64, max: f64 },
    Bool(bool),
    Choice { def: c_int, options: Vec<CString> },
    Rgb([u8; 3]),
}

struct Def {
    name: &'static CStr,
    label: &'static CStr,
    hint: &'static CStr,
    kind: Kind,
}

fn labels(v: Vec<(String, &'static str)>) -> Vec<CString> {
    v.into_iter()
        .map(|(_, n)| CString::new(n).unwrap_or_default())
        .collect()
}

fn definitions() -> Vec<Def> {
    let d = Settings::default();
    let def = |name, label, hint, kind| Def {
        name,
        label,
        hint,
        kind,
    };
    let int = |def, min, max| Kind::Int { def, min, max };
    let dbl = |def, min, max| Kind::Double { def, min, max };
    vec![
        def(
            c"algorithm",
            c"Algorithm",
            c"Dither algorithm",
            Kind::Choice {
                def: 0,
                options: labels(algorithm_choices()),
            },
        ),
        def(
            c"cellSize",
            c"Cell size (px)",
            c"Size of one dither cell in full-resolution pixels",
            int(d.cell as c_int, 1, 48),
        ),
        def(
            c"gridColumns",
            c"Grid columns",
            c"If above 0, overrides cell size: cells are sized to give about this many columns",
            int(0, 0, 4096),
        ),
        def(
            c"palette",
            c"Palette",
            c"Colours to dither to",
            Kind::Choice {
                def: 0,
                options: labels(palette_choices()),
            },
        ),
        def(
            c"ink",
            c"Ink",
            c"Dark colour of the two-tone palette",
            Kind::Rgb(d.c0),
        ),
        def(
            c"paper",
            c"Paper",
            c"Light colour of the two-tone palette",
            Kind::Rgb(d.c1),
        ),
        def(
            c"levels",
            c"Levels",
            c"Tone steps for the two-tone and grayscale palettes",
            int(d.levels as c_int, 2, 16),
        ),
        def(
            c"mono",
            c"Monochrome",
            c"Convert to grey before dithering",
            Kind::Bool(d.mono),
        ),
        def(
            c"brightness",
            c"Brightness",
            c"Applied before dithering",
            dbl(d.bright, -100.0, 100.0),
        ),
        def(
            c"contrast",
            c"Contrast",
            c"Applied before dithering",
            dbl(d.contrast, -100.0, 100.0),
        ),
        def(
            c"gamma",
            c"Gamma",
            c"Applied before dithering",
            dbl(d.gamma, 0.2, 3.0),
        ),
        def(
            c"saturation",
            c"Saturation",
            c"Used when Monochrome is off",
            dbl(d.sat, 0.0, 200.0),
        ),
        def(
            c"invert",
            c"Invert",
            c"Invert before dithering",
            Kind::Bool(d.invert),
        ),
        def(
            c"strength",
            c"Strength",
            c"Error diffusion amount, or pattern spread for ordered algorithms",
            dbl(d.strength, 0.0, 150.0),
        ),
        def(
            c"serpentine",
            c"Serpentine scan",
            c"Error diffusion only",
            Kind::Bool(d.serp),
        ),
        def(
            c"grain",
            c"Grain",
            c"Noise added before dithering",
            dbl(d.noise, 0.0, 100.0),
        ),
        def(
            c"animation",
            c"Animation",
            c"Varies the dither with the frame number. Animated noise moves the grain",
            Kind::Choice {
                def: 0,
                options: ANIMATIONS.iter().map(|&s| s.to_owned()).collect(),
            },
        ),
        def(
            c"animationAmount",
            c"Animation amount",
            c"",
            dbl(d.tvamt, 0.0, 100.0),
        ),
        def(
            c"seed",
            c"Seed",
            c"Seed for grain and white noise",
            int(d.fxseed as c_int, 0, 999),
        ),
    ]
}

pub fn define(s: &Suites, set: OfxParamSetHandle) -> Result<(), OfxStatus> {
    let param = |ty: &CStr, name: &CStr| {
        let mut h = std::ptr::null_mut();
        // SAFETY: `set` is the descriptor's parameter set.
        let st = unsafe { (s.param.param_define)(set, ty.as_ptr(), name.as_ptr(), &mut h) };
        if st == STAT_OK {
            Ok(s.props(h))
        } else {
            Err(st)
        }
    };
    let defs = definitions();
    for d in &defs {
        let ty = match d.kind {
            Kind::Int { .. } => PARAM_INTEGER,
            Kind::Double { .. } => PARAM_DOUBLE,
            Kind::Bool(_) => PARAM_BOOLEAN,
            Kind::Choice { .. } => PARAM_CHOICE,
            Kind::Rgb(_) => PARAM_RGB,
        };
        let p = param(ty, d.name)?;
        p.set_str(PROP_LABEL, 0, d.label)?;
        p.set_str(PARAM_PROP_HINT, 0, d.hint)?;
        match &d.kind {
            Kind::Int { def, min, max } => {
                p.set_int(PARAM_PROP_DEFAULT, 0, *def)?;
                p.set_int(PARAM_PROP_MIN, 0, *min)?;
                p.set_int(PARAM_PROP_MAX, 0, *max)?;
                p.set_int(PARAM_PROP_DISPLAY_MIN, 0, *min)?;
                p.set_int(PARAM_PROP_DISPLAY_MAX, 0, *max)?;
            }
            Kind::Double { def, min, max } => {
                p.set_double(PARAM_PROP_DEFAULT, 0, *def)?;
                p.set_double(PARAM_PROP_MIN, 0, *min)?;
                p.set_double(PARAM_PROP_MAX, 0, *max)?;
                p.set_double(PARAM_PROP_DISPLAY_MIN, 0, *min)?;
                p.set_double(PARAM_PROP_DISPLAY_MAX, 0, *max)?;
            }
            Kind::Bool(def) => p.set_int(PARAM_PROP_DEFAULT, 0, c_int::from(*def))?,
            Kind::Choice { def, options } => {
                for (i, o) in options.iter().enumerate() {
                    p.set_str(PARAM_PROP_CHOICE_OPTION, i, o)?;
                }
                p.set_int(PARAM_PROP_DEFAULT, 0, *def)?;
            }
            Kind::Rgb(c) => {
                for (i, &v) in c.iter().enumerate() {
                    p.set_double(PARAM_PROP_DEFAULT, i, f64::from(v) / 255.0)?;
                }
            }
        }
    }
    let page = param(PARAM_PAGE, c"Controls")?;
    for (i, d) in defs.iter().enumerate() {
        page.set_str(PARAM_PROP_PAGE_CHILD, i, d.name)?;
    }
    Ok(())
}

/// Everything a render needs from the parameters.
pub struct Look {
    pub settings: Settings,
    pub cell: u32,
    pub columns: u32,
}

/// Read the parameters as they stand at `time`.
pub fn read(s: &Suites, set: OfxParamSetHandle, time: f64) -> Result<Look, OfxStatus> {
    let handle = |name: &CStr| {
        let mut h = std::ptr::null_mut();
        // SAFETY: `set` is the live instance's parameter set.
        let st =
            unsafe { (s.param.param_get_handle)(set, name.as_ptr(), &mut h, std::ptr::null_mut()) };
        if st == STAT_OK {
            Ok(h)
        } else {
            Err(st)
        }
    };
    // SAFETY (all three readers): the variadic out pointers match the
    // parameter's declared type, per OfxParameterSuiteV1::paramGetValue.
    let int = |name: &CStr| {
        let h = handle(name)?;
        let mut v: c_int = 0;
        let st = unsafe { (s.param.param_get_value_at_time)(h, time, &mut v as *mut c_int) };
        if st == STAT_OK {
            Ok(v)
        } else {
            Err(st)
        }
    };
    let dbl = |name: &CStr| {
        let h = handle(name)?;
        let mut v = 0.0f64;
        let st = unsafe { (s.param.param_get_value_at_time)(h, time, &mut v as *mut f64) };
        if st == STAT_OK {
            Ok(if v.is_finite() { v } else { 0.0 })
        } else {
            Err(st)
        }
    };
    let rgb = |name: &CStr| {
        let h = handle(name)?;
        let mut v = [0.0f64; 3];
        let [r, g, b] = &mut v;
        let st = unsafe {
            (s.param.param_get_value_at_time)(h, time, r as *mut f64, g as *mut f64, b as *mut f64)
        };
        if st == STAT_OK {
            Ok(v.map(|c| (c * 255.0).round() as u8))
        } else {
            Err(st)
        }
    };

    let pick = |list: Vec<(String, &str)>, i: c_int| {
        usize::try_from(i)
            .ok()
            .and_then(|i| list.into_iter().nth(i))
            .map(|c| c.0)
    };
    let mut st = Settings::default();
    if let Some(a) = pick(algorithm_choices(), int(c"algorithm")?) {
        st.algo = a;
    }
    if let Some(p) = pick(palette_choices(), int(c"palette")?) {
        st.palette = p;
    }
    st.c0 = rgb(c"ink")?;
    st.c1 = rgb(c"paper")?;
    st.levels = f64::from(int(c"levels")?.clamp(2, 16));
    st.mono = int(c"mono")? != 0;
    st.bright = dbl(c"brightness")?;
    st.contrast = dbl(c"contrast")?;
    st.gamma = dbl(c"gamma")?.max(0.01);
    st.sat = dbl(c"saturation")?;
    st.invert = int(c"invert")? != 0;
    st.strength = dbl(c"strength")?;
    st.spread = st.strength / 100.0;
    st.serp = int(c"serpentine")? != 0;
    st.noise = dbl(c"grain")?;
    st.tvar = usize::try_from(int(c"animation")?)
        .ok()
        .and_then(|i| Temporal::ALL.get(i).copied())
        .unwrap_or(Temporal::Off);
    st.tvamt = dbl(c"animationAmount")?;
    st.fxseed = f64::from(int(c"seed")?);
    st.frame = (st.tvar != Temporal::Off).then(|| frame_number(time));
    Ok(Look {
        settings: st,
        cell: int(c"cellSize")?.clamp(1, 48) as u32,
        columns: int(c"gridColumns")?.clamp(0, 4096) as u32,
    })
}

fn frame_number(time: f64) -> u32 {
    // negative times are legal in OFX timelines; wrap them
    (time.round() as i64).rem_euclid(i64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choice_orders_cover_the_engine() {
        for (frozen, live) in [
            (ALGO_ORDER, algorithm_choices()),
            (PALETTE_ORDER, palette_choices()),
        ] {
            // append new engine keys to the frozen list; never reorder it
            let frozen: Vec<&str> = frozen.split_whitespace().collect();
            let live: Vec<&str> = live.iter().map(|c| c.0.as_str()).collect();
            assert_eq!(frozen, live);
        }
        assert_eq!(ANIMATIONS.len(), Temporal::ALL.len());
    }
}
