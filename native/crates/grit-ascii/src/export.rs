//! Text, HTML and SVG output, matching the HTML tool's exporters.

use crate::{hex, raster::cell_size, AsciiOut, AsciiSettings, Grid};
use std::fmt::Write;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `(start column, text, colour)` runs of equal ink along row `r`.
fn runs(g: &Grid, r: usize) -> Vec<(usize, String, Option<[u8; 3]>)> {
    let line = &g.lines[r];
    let Some(colors) = &g.colors else {
        return vec![(0, line.clone(), None)];
    };
    let mut out: Vec<(usize, String, Option<[u8; 3]>)> = Vec::new();
    for (c, ch) in line.chars().enumerate() {
        let col = Some(colors[r * g.cols as usize + c]);
        match out.last_mut() {
            Some(run) if run.2 == col => run.1.push(ch),
            _ => out.push((c, ch.to_string(), col)),
        }
    }
    out
}

/// Colour depth of [`Grid::ansi`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnsiDepth {
    /// 24-bit `38;2;r;g;b`.
    TrueColor,
    /// The xterm 256-colour palette, `38;5;n`.
    Indexed256,
}

/// The nearest entry of the xterm colour cube or gray ramp. Entries 0..16 are
/// skipped because terminal themes redefine them.
fn xterm256(c: [u8; 3]) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let dist = |p: [u8; 3]| -> u32 { (0..3).map(|i| u32::from(c[i].abs_diff(p[i])).pow(2)).sum() };
    let cube = (0..216u8).map(|i| {
        let at = |n: u8| STEPS[usize::from(n)];
        (16 + i, [at(i / 36), at(i / 6 % 6), at(i % 6)])
    });
    let gray = (0..24u8).map(|i| (232 + i, [8 + 10 * i; 3]));
    cube.chain(gray)
        .min_by_key(|e| dist(e.1))
        .map_or(16, |e| e.0)
}

/// `layer` is 38 for ink, 48 for paper.
fn sgr(layer: u8, c: [u8; 3], depth: AnsiDepth) -> String {
    match depth {
        AnsiDepth::TrueColor => format!("\x1b[{layer};2;{};{};{}m", c[0], c[1], c[2]),
        AnsiDepth::Indexed256 => format!("\x1b[{layer};5;{}m", xterm256(c)),
    }
}

fn rgb(c: [u8; 3]) -> String {
    format!("rgb({},{},{})", c[0], c[1], c[2])
}

impl Grid {
    pub fn txt(&self) -> String {
        self.lines.join("\n")
    }

    /// Text with ANSI colour escapes. Flat grids use `afg`; the paper colour
    /// is set unless `atrans`. Every line ends with a reset, and control
    /// characters from a custom ramp become spaces.
    pub fn ansi(&self, a: &AsciiSettings, depth: AnsiDepth) -> String {
        let paper = (!a.atrans).then(|| sgr(48, hex(&a.abg), depth));
        let flat = hex(&a.afg);
        let lines: Vec<String> = (0..self.lines.len())
            .map(|r| {
                let mut out = paper.clone().unwrap_or_default();
                let mut last = String::new();
                for (_, text, col) in runs(self, r) {
                    // neighbouring colours can share one 256-colour index
                    let ink = sgr(38, col.unwrap_or(flat), depth);
                    if ink != last {
                        out.push_str(&ink);
                        last = ink;
                    }
                    out.extend(text.chars().map(|c| if c.is_control() { ' ' } else { c }));
                }
                out.push_str("\x1b[0m");
                out
            })
            .collect();
        lines.join("\n")
    }

    /// A standalone page with one span per colour run. `title` is escaped.
    pub fn html(&self, a: &AsciiSettings, title: &str) -> String {
        let mut body = String::new();
        for r in 0..self.lines.len() {
            for (_, text, col) in runs(self, r) {
                match col {
                    Some(c) => {
                        let _ = write!(
                            body,
                            "<span style=\"color:{}\">{}</span>",
                            rgb(c),
                            esc(&text)
                        );
                    }
                    None => body.push_str(&esc(&text)),
                }
            }
            body.push('\n');
        }
        let bg = if a.atrans {
            "transparent".into()
        } else {
            css(&a.abg)
        };
        format!(
            "<!DOCTYPE html>\n<meta charset=\"utf-8\">\n<title>{}</title>\n<style>body{{margin:0;background:{bg}}}\npre{{margin:0;padding:{}px;font:{}px/{} {};color:{};white-space:pre}}</style>\n<pre>{body}</pre>",
            esc(title),
            crate::round(a.fsize * 0.5),
            a.fsize,
            a.lh,
            css(&a.font),
            css(&a.afg),
        )
    }

    pub fn svg(&self, a: &AsciiSettings) -> String {
        let (cw, ch) = cell_size(a);
        let pad = crate::round(a.fsize * 0.5);
        let w = (f64::from(self.cols) * cw).ceil() + pad * 2.0;
        let h = (f64::from(self.rows) * ch).ceil() + pad * 2.0;
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">\n"
        );
        if !a.atrans {
            let _ = writeln!(
                out,
                "<rect width=\"{w}\" height=\"{h}\" fill=\"{}\"/>",
                esc(&a.abg)
            );
        }
        let _ = writeln!(
            out,
            "<g font-family=\"{}\" font-size=\"{}\" xml:space=\"preserve\" dominant-baseline=\"text-before-edge\">",
            esc(&a.font),
            a.fsize
        );
        for r in 0..self.lines.len() {
            let y = pad + r as f64 * ch;
            for (c, text, col) in runs(self, r) {
                let x = pad + c as f64 * cw;
                let fill = col.map_or_else(|| esc(&a.afg), rgb);
                let _ = writeln!(
                    out,
                    "<text x=\"{x:.2}\" y=\"{y:.2}\" fill=\"{fill}\">{}</text>",
                    esc(&text)
                );
            }
        }
        out.push_str("</g></svg>");
        out
    }
}

/// Settings strings can come from pasted JSON; keep them inside the style block.
fn css(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '<' | '>' | '{' | '}' | ';'))
        .collect()
}

impl AsciiOut {
    /// The character grid, for the exporters on [`Grid`].
    pub fn grid(&self) -> Grid {
        Grid {
            cols: self.cols,
            rows: self.rows,
            lines: self.lines.clone(),
            colors: self.colors.clone(),
        }
    }
    pub fn txt(&self) -> String {
        self.lines.join("\n")
    }
    pub fn ansi(&self, a: &AsciiSettings, depth: AnsiDepth) -> String {
        self.grid().ansi(a, depth)
    }
    pub fn html(&self, a: &AsciiSettings, title: &str) -> String {
        self.grid().html(a, title)
    }
    pub fn svg(&self, a: &AsciiSettings) -> String {
        self.grid().svg(a)
    }
}
