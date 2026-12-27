//! The four interface styles as data, and the animated change between them.
//!
//! Every style fills the same [`Tokens`], so one set of panels can be drawn in
//! any of them. Numbers and colours interpolate; fonts and widget shapes cannot,
//! so those swap at the midpoint while text is dimmed.

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Ascii,
    Mac,
    WinUi,
    Material,
}

impl Style {
    pub const ALL: [Style; 4] = [Self::Ascii, Self::Mac, Self::WinUi, Self::Material];
    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ASCII",
            Self::Mac => "macOS",
            Self::WinUi => "Windows 11",
            Self::Material => "Material",
        }
    }
}

/// How sliders, toggles and tabs are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Blocks,
    RoundKnob,
    RingKnob,
    BarHandle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub font_size: f32,
    pub radius: f32,
    pub control_radius: f32,
    pub gap: f32,
    pub padding: f32,
    pub border: f32,
    pub track: f32,
    pub knob: f32,
    pub background: Rgb,
    pub panel: Rgb,
    pub card: Rgb,
    pub rule: Rgb,
    pub text: Rgb,
    pub muted: Rgb,
    pub stage: Rgb,
    pub groove: Rgb,
    /// The system accent, adjusted to read against this background.
    pub accent: Rgb,
    pub selection: Rgb,
    // discrete: these swap rather than interpolate
    pub style: Style,
    pub shape: Shape,
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8)
}

const fn hex(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

const WHITE: Rgb = [255; 3];
const BLACK: Rgb = [0; 3];

pub fn tokens(style: Style, dark: bool, accent: Rgb) -> Tokens {
    let pick = |d: u32, l: u32| hex(if dark { d } else { l });
    let lift = |amount: f32| mix(accent, if dark { WHITE } else { BLACK }, amount);
    let base = |sizes: [f32; 8], colors: [Rgb; 8], shape| Tokens {
        font_size: sizes[0],
        radius: sizes[1],
        control_radius: sizes[2],
        gap: sizes[3],
        padding: sizes[4],
        border: sizes[5],
        track: sizes[6],
        knob: sizes[7],
        background: colors[0],
        panel: colors[1],
        card: colors[2],
        rule: colors[3],
        text: colors[4],
        muted: colors[5],
        stage: colors[6],
        groove: colors[7],
        accent,
        selection: accent,
        style,
        shape,
    };
    match style {
        Style::Ascii => {
            let c = [
                pick(0x101010, 0xf4f4f4), pick(0x151515, 0xffffff), pick(0x151515, 0xffffff), pick(0x4c4c4c, 0xb4b4b4),
                pick(0xf0f0f0, 0x151515), pick(0x909090, 0x5f5f5f), pick(0x0b0b0b, 0xe4e4e4), pick(0x343434, 0xd4d4d4),
            ];
            let mut t = base([12.0, 0.0, 0.0, 14.0, 10.0, 1.0, 14.0, 0.0], c, Shape::Blocks);
            t.accent = lift(if dark { 0.38 } else { 0.15 });
            t.selection = mix(t.panel, accent, if dark { 0.26 } else { 0.16 });
            t
        }
        Style::Mac => {
            let c = [
                pick(0x262628, 0xececee), pick(0x2c2c2e, 0xf6f6f7), pick(0x363638, 0xffffff), pick(0x48484a, 0xd1d1d6),
                pick(0xf5f5f7, 0x1d1d1f), pick(0xaeaeb2, 0x6b6b70), pick(0x1c1c1e, 0xdcdce0), pick(0x545458, 0xd1d1d6),
            ];
            let mut t = base([12.5, 10.0, 6.0, 10.0, 10.0, 0.5, 4.0, 15.0], c, Shape::RoundKnob);
            t.selection = mix(t.card, accent, 0.8);
            t
        }
        Style::WinUi => {
            let c = [
                pick(0x202020, 0xf3f3f3), pick(0x272727, 0xf9f9f9), pick(0x2d2d2d, 0xffffff), pick(0x3a3a3a, 0xe5e5e5),
                pick(0xffffff, 0x1a1a1a), pick(0xc5c5c5, 0x5d5d5d), pick(0x1a1a1a, 0xebebeb), pick(0x8a8a8a, 0x868686),
            ];
            let mut t = base([12.5, 7.0, 4.0, 6.0, 12.0, 1.0, 4.0, 18.0], c, Shape::RingKnob);
            t.accent = if dark { lift(0.4) } else { accent };
            t.selection = mix(t.card, t.text, if dark { 0.08 } else { 0.05 });
            t
        }
        Style::Material => {
            let tint = |d: u32, l: u32, amount: f32| mix(pick(d, l), accent, amount);
            let c = [
                tint(0x131316, 0xffffff, 0.06), tint(0x18181c, 0xfbfbfe, 0.07), tint(0x202025, 0xffffff, 0.11), pick(0x46464f, 0xc6c6d0),
                pick(0xe4e1e6, 0x1b1b1f), pick(0xc5c5d0, 0x46464f), tint(0x0e0e11, 0xe8e8ec, if dark { 0.0 } else { 0.09 }), tint(0x2b2b31, 0xffffff, 0.27),
            ];
            let mut t = base([13.0, 18.0, 20.0, 10.0, 14.0, 0.0, 12.0, 4.0], c, Shape::BarHandle);
            t.accent = if dark { lift(0.45) } else { accent };
            t.selection = mix(t.card, accent, if dark { 0.42 } else { 0.24 });
            t
        }
    }
}

/// `t` in 0..=1. Endpoints are exact.
pub fn lerp(a: &Tokens, b: &Tokens, t: f32) -> Tokens {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 1.0 };
    let f = |x: f32, y: f32| x + (y - x) * t;
    let c = |x, y| mix(x, y, t);
    let d = if t < 0.5 { a } else { b };
    Tokens {
        font_size: f(a.font_size, b.font_size),
        radius: f(a.radius, b.radius),
        control_radius: f(a.control_radius, b.control_radius),
        gap: f(a.gap, b.gap),
        padding: f(a.padding, b.padding),
        border: f(a.border, b.border),
        track: f(a.track, b.track),
        knob: f(a.knob, b.knob),
        background: c(a.background, b.background),
        panel: c(a.panel, b.panel),
        card: c(a.card, b.card),
        rule: c(a.rule, b.rule),
        text: c(a.text, b.text),
        muted: c(a.muted, b.muted),
        stage: c(a.stage, b.stage),
        groove: c(a.groove, b.groove),
        accent: c(a.accent, b.accent),
        selection: c(a.selection, b.selection),
        style: d.style,
        shape: d.shape,
    }
}

/// Length of a style change, in seconds.
pub const DURATION: f32 = 0.55;

/// An in-progress change. A change started mid-way continues from what is on
/// screen, so nothing jumps.
#[derive(Clone, Copy, Debug)]
pub struct Morph {
    from: Tokens,
    to: Tokens,
    elapsed: f32,
}

impl Morph {
    pub fn new(initial: Tokens) -> Self {
        Self { from: initial, to: initial, elapsed: DURATION }
    }
    pub fn target(&self) -> &Tokens {
        &self.to
    }
    pub fn set(&mut self, to: Tokens) {
        if to != self.to {
            self.from = self.now();
            self.to = to;
            self.elapsed = 0.0;
        }
    }
    /// Advances and reports whether another frame is needed.
    pub fn tick(&mut self, dt: f32) -> bool {
        self.elapsed = (self.elapsed + dt.max(0.0)).min(DURATION);
        self.elapsed < DURATION
    }
    fn progress(&self) -> f32 {
        let x = self.elapsed / DURATION;
        x * x * (3.0 - 2.0 * x)
    }
    pub fn now(&self) -> Tokens {
        if self.elapsed >= DURATION {
            self.to
        } else {
            lerp(&self.from, &self.to, self.progress())
        }
    }
    /// Opacity for text: dips while fonts swap, 1 when at rest.
    pub fn text_alpha(&self) -> f32 {
        let p = self.progress();
        if self.elapsed >= DURATION || self.from.style == self.to.style {
            1.0
        } else {
            0.2 + 0.8 * (2.0 * p - 1.0).abs()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENT: Rgb = [0, 120, 212];

    fn every() -> Vec<Tokens> {
        Style::ALL.iter().flat_map(|&s| [true, false].map(|d| tokens(s, d, ACCENT))).collect()
    }

    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let l = |c: Rgb| {
            let v = c.map(|x| {
                let x = f32::from(x) / 255.0;
                if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2]
        };
        (l(a).max(l(b)) + 0.05) / (l(a).min(l(b)) + 0.05)
    }

    #[test]
    fn text_is_readable_in_every_style_and_mode() {
        for t in every() {
            assert!(contrast(t.text, t.card) >= 7.0, "{t:?}");
            assert!(contrast(t.muted, t.card) >= 4.5, "muted {:?}", t.style);
        }
    }

    #[test]
    fn every_transition_starts_and_ends_exactly() {
        for a in every() {
            for b in every() {
                let mut m = Morph::new(a);
                assert_eq!(m.now(), a);
                m.set(b);
                assert_eq!(m.now(), a, "no jump on the first frame");
                let mut frames = 0;
                while m.tick(1.0 / 60.0) {
                    let n = m.now();
                    for v in [n.radius, n.font_size, n.track, n.knob, n.gap] {
                        assert!(v.is_finite() && v >= 0.0);
                    }
                    assert!((0.2..=1.0).contains(&m.text_alpha()));
                    frames += 1;
                    assert!(frames < 100);
                }
                assert_eq!(m.now(), b);
                assert_eq!(m.text_alpha(), 1.0);
            }
        }
    }

    #[test]
    fn interrupting_does_not_jump() {
        let all = every();
        let mut m = Morph::new(all[0]);
        m.set(all[3]);
        m.tick(DURATION / 3.0);
        let before = m.now();
        m.set(all[6]);
        assert_eq!(m.now().radius, before.radius);
        assert_eq!(m.now().background, before.background);
    }
}
