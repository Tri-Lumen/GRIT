//! A tiny original stroke font for coordinate labels.
//!
//! Glyphs sit on a 4 x 6 grid; each pair of digits in a stroke is one `x y`
//! vertex and strokes are separated by spaces.

use grit_types::Point;

fn glyph(c: char) -> &'static str {
    match c {
        '0' => "103041453616050110",
        '1' => "112026 1636",
        '2' => "01103041420646",
        '3' => "004022324345361605",
        '4' => "3630 300444",
        '5' => "400002324345361605",
        '6' => "3010010516364544331304",
        '7' => "004016",
        '8' => "103041423313020110 133344453616050413",
        '9' => "4233130201103041453616",
        '.' => "2526",
        ',' => "2516",
        ':' => "2122 2425",
        '-' => "1333",
        '+' => "1333 2224",
        '/' => "0640",
        '(' => "30212536",
        ')' => "10212516",
        '%' => "0640 0111 3545",
        '#' => "1016 3036 0242 0444",
        'X' | 'x' => "0046 4006",
        'Y' | 'y' => "002340 2326",
        _ => "",
    }
}

/// Horizontal advance per character, as a fraction of the font size.
pub const ADVANCE: f32 = 0.6;

/// Polylines for `text`. `pos` is the left end of the baseline; `size` is the
/// font size, with glyphs 0.7 `size` tall. Unknown characters leave a gap.
pub fn text_strokes(pos: Point, size: f32, text: &str) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    let (sx, sy) = (size * 0.44 / 4.0, size * 0.7 / 6.0);
    for (i, c) in text.chars().enumerate() {
        let ox = pos[0] + i as f32 * ADVANCE * size;
        for stroke in glyph(c).split(' ') {
            let d: Vec<f32> = stroke.bytes().map(|b| (b - b'0') as f32).collect();
            let pts: Vec<Point> = d
                .as_chunks::<2>()
                .0
                .iter()
                .map(|v| [ox + v[0] * sx, pos[1] - (6.0 - v[1]) * sy])
                .collect();
            if pts.len() > 1 {
                out.push(pts);
            }
        }
    }
    out
}

pub(crate) fn stroke_width(size: f32) -> f32 {
    size * 0.09
}
