//! Animation for GRIT documents: a keyframe [`Timeline`], a modulation matrix
//! of [`Binding`]s, and [`apply`], which gives the document as it looks at one
//! moment. [`parameters`] lists what can be animated.
//!
//! Parameters are addressed by dot-separated paths into the JSON form of a
//! [`grit_doc::Document`], for example `layers.0.opacity`,
//! `layers.0.kind.Dither.bright`, `layers.1.kind.Ascii.1.cols` or
//! `layers.0.mask.parts.0.shape.Radial.radius`. Layers are addressed by
//! position, so a host that reorders layers should call
//! [`Timeline::remap_layers`].
//!
//! Everything is a pure function of its arguments, except the smoothing of
//! audio and control sources, which needs the state held by an [`Animator`].
//! Animated values are always clamped to the parameter's range.

mod apply;
mod param;
mod source;
mod timeline;

pub use apply::{apply, Animator};
pub use param::{parameters, Param};
pub use source::{Band, Binding, Lfo, Shape, Signals, Source};
pub use timeline::{Easing, Key, LoopMode, Timeline, Track, Value, MAX_BINDINGS, MAX_KEYS, MAX_TRACKS};

#[cfg(test)]
mod tests;
