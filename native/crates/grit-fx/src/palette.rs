/// Three-colour scheme used by the programs, the portrait window and the
/// hybrid / duotone source treatments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub ink: [u8; 3],
    pub paper: [u8; 3],
    pub accent: [u8; 3],
}

const fn pal(ink: [u8; 3], paper: [u8; 3], accent: [u8; 3]) -> Palette {
    Palette { ink, paper, accent }
}

/// Named palettes. The first entry is the default.
pub const PALETTES: &[(&str, Palette)] = &[
    ("Toner", pal([20, 19, 18], [236, 232, 222], [222, 72, 40])),
    ("Kiln", pal([54, 24, 18], [242, 220, 186], [214, 126, 34])),
    ("Tidepool", pal([10, 34, 48], [202, 232, 224], [0, 150, 160])),
    ("Lichen", pal([28, 38, 24], [214, 220, 184], [128, 150, 44])),
    ("Night Shift", pal([222, 226, 240], [16, 16, 30], [255, 84, 168])),
    ("Phosphor Attic", pal([120, 255, 140], [6, 18, 10], [255, 214, 90])),
    ("Cobalt Press", pal([24, 46, 150], [240, 238, 232], [240, 90, 70])),
];

impl Default for Palette {
    fn default() -> Self {
        PALETTES[0].1
    }
}
