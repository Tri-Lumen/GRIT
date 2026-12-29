//! Original image effects for GRIT.
//!
//! [`apply`] is a pure function of `(source, settings, time)`: there is no
//! previous-frame state and all randomness comes from [`FxSettings::seed`], so
//! any frame of an animation can be rendered on its own, in any order.
//!
//! Stages run in this order: source treatment, pixel memory, spectral curtain,
//! portrait window, scanline field, grain. Every stage is off by default.
//! Contour and tone analysis always reads the untouched source.

mod blend;
mod curtain;
mod memory;
mod palette;
mod portrait;
mod source;
mod util;

pub use blend::blend;
pub use curtain::{CurtainDirection, CurtainSettings};
pub use memory::{MemoryProgram, MemorySettings};
pub use palette::{Palette, PALETTES};
pub use portrait::{FocusRect, PortraitSettings, PortraitTreatment};
pub use source::{GrainSettings, ScanlineSettings, SourceSettings, SourceTreatment};

use grit_types::Image;

/// All effect settings. `Default` leaves the source byte-for-byte unchanged.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FxSettings {
    pub seed: u64,
    pub source: SourceSettings,
    pub memory: MemorySettings,
    pub curtain: CurtainSettings,
    pub portrait: PortraitSettings,
    pub scanlines: ScanlineSettings,
    pub grain: GrainSettings,
}

/// Render the effect stack. `time` is in seconds, clamped to +/-1e9; non-finite
/// values count as 0.
///
/// The result has the size of `src`. An image with no pixels, or whose data
/// length does not match its size, is returned unchanged.
pub fn apply(src: &Image, s: &FxSettings, time: f32) -> Image {
    if src.width == 0 || src.height == 0 || !util::well_formed(src) {
        return src.clone();
    }
    // Bounded so that frame counters derived from time cannot overflow.
    let time = if time.is_finite() { time.clamp(-1e9, 1e9) } else { 0.0 };
    let mut out = source::treat(src, &s.source);
    if s.memory.enabled {
        memory::apply(&mut out, src, &s.memory, s.seed, time);
    }
    // The portrait window samples the treated source, not the layers above it,
    // so the subject stays readable.
    let base = s.portrait.enabled.then(|| {
        if s.memory.enabled {
            source::treat(src, &s.source)
        } else {
            out.clone()
        }
    });
    if s.curtain.enabled {
        curtain::apply(&mut out, src, &s.curtain, s.seed, time);
    }
    if let Some(base) = base {
        portrait::apply(&mut out, &base, &s.portrait, time);
    }
    source::scanlines(&mut out, &s.scanlines, time);
    source::grain(&mut out, &s.grain, s.seed, time);
    out
}
