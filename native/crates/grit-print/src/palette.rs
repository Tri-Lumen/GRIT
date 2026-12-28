//! Palette files. Parsers accept untrusted bytes: they never panic and they
//! bound input size, colour count and name length.

use crate::Error;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

/// Largest input [`parse`] accepts.
pub const MAX_BYTES: usize = 4 << 20;
/// Most colours a parsed palette may hold.
pub const MAX_COLORS: usize = 4096;
const MAX_NAME: usize = 128;

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Swatch {
    pub name: String,
    pub rgb: [u8; 3],
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<Swatch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub enum Format {
    /// One `#rrggbb` per line.
    #[default]
    Hex,
    Gpl,
    Ase,
    Pal,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Hex, Format::Gpl, Format::Ase, Format::Pal];

    pub fn extension(self) -> &'static str {
        match self {
            Format::Hex => "hex",
            Format::Gpl => "gpl",
            Format::Ase => "ase",
            Format::Pal => "pal",
        }
    }

    /// Guess from the content; anything unrecognised is treated as a hex list.
    pub fn detect(bytes: &[u8]) -> Format {
        let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        if b.starts_with(b"ASEF") {
            Format::Ase
        } else if b.starts_with(b"GIMP Palette") {
            Format::Gpl
        } else if b.starts_with(b"JASC-PAL") {
            Format::Pal
        } else {
            Format::Hex
        }
    }
}

fn err(m: impl Into<String>) -> Error {
    Error::Palette(m.into())
}

/// Parse with the format detected from the content. A palette with no colours
/// is an error.
pub fn parse(bytes: &[u8]) -> Result<Palette, Error> {
    parse_as(bytes, Format::detect(bytes))
}

pub fn parse_as(bytes: &[u8], format: Format) -> Result<Palette, Error> {
    if bytes.len() > MAX_BYTES {
        return Err(err("file is too large"));
    }
    let p = if format == Format::Ase {
        parse_ase(bytes)?
    } else {
        let b = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        // old GIMP palettes may hold Latin-1 names, so be lossy
        let text = String::from_utf8_lossy(b);
        match format {
            Format::Gpl => parse_gpl(&text)?,
            Format::Pal => parse_pal(&text)?,
            _ => parse_hex_list(&text)?,
        }
    };
    if p.colors.is_empty() {
        return Err(err("no colours found"));
    }
    Ok(p)
}

fn clean(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn push(p: &mut Palette, name: &str, rgb: [u8; 3]) -> Result<(), Error> {
    if p.colors.len() >= MAX_COLORS {
        return Err(err("too many colours"));
    }
    p.colors.push(Swatch { name: clean(name), rgb });
    Ok(())
}

/// `#rgb`, `#rrggbb`, `#rrggbbaa`, `0x…` or bare 6/8 digits. Alpha is dropped.
fn hex_color(t: &str) -> Option<[u8; 3]> {
    let (body, prefixed) = match t
        .strip_prefix('#')
        .or_else(|| t.strip_prefix("0x"))
        .or_else(|| t.strip_prefix("0X"))
    {
        Some(b) => (b, true),
        None => (t, false),
    };
    if !body.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(body, 16).ok()?;
    let v = match body.len() {
        3 if prefixed => {
            return Some([(v >> 8) as u8 * 17, (v >> 4 & 15) as u8 * 17, (v & 15) as u8 * 17])
        }
        6 => v,
        8 => v >> 8,
        _ => return None,
    };
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn parse_hex_list(text: &str) -> Result<Palette, Error> {
    let mut p = Palette::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.starts_with(';') || line.starts_with("//") {
            continue;
        }
        for t in line.split([',', ';', ' ', '\t']).filter(|t| !t.is_empty()) {
            let rgb = hex_color(t)
                .ok_or_else(|| err(format!("line {}: not a hex colour", n + 1)))?;
            push(&mut p, "", rgb)?;
        }
    }
    Ok(p)
}

fn triple<'a>(it: &mut impl Iterator<Item = &'a str>) -> Option<[u8; 3]> {
    let mut c = [0u8; 3];
    for v in &mut c {
        *v = it.next()?.parse().ok()?;
    }
    Some(c)
}

fn parse_gpl(text: &str) -> Result<Palette, Error> {
    let mut lines = text.lines().enumerate();
    if lines.next().map(|l| l.1.trim()) != Some("GIMP Palette") {
        return Err(err("missing GIMP Palette header"));
    }
    let mut p = Palette::default();
    for (n, line) in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("Columns:") {
            continue;
        }
        if let Some(name) = line.strip_prefix("Name:") {
            p.name = clean(name);
            continue;
        }
        let mut it = line.split_whitespace();
        let rgb = triple(&mut it).ok_or_else(|| err(format!("line {}: bad colour", n + 1)))?;
        let name = it.take(MAX_NAME).collect::<Vec<_>>().join(" ");
        push(&mut p, &name, rgb)?;
    }
    Ok(p)
}

fn parse_pal(text: &str) -> Result<Palette, Error> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if lines.next() != Some("JASC-PAL") || lines.next() != Some("0100") {
        return Err(err("missing JASC-PAL 0100 header"));
    }
    let count: usize = lines
        .next()
        .and_then(|l| l.parse().ok())
        .filter(|&c| c <= MAX_COLORS)
        .ok_or_else(|| err("bad colour count"))?;
    let mut p = Palette::default();
    for _ in 0..count {
        let rgb = lines
            .next()
            .and_then(|l| triple(&mut l.split_whitespace()))
            .ok_or_else(|| err("missing or bad colour line"))?;
        push(&mut p, "", rgb)?;
    }
    Ok(p)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.0.len() {
            return Err(err("truncated ASE file"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut a = [0; N];
        a.copy_from_slice(self.take(N)?);
        Ok(a)
    }
    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_be_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_be_bytes(self.array()?))
    }
    /// A finite float clamped to `lo..=hi`.
    fn f32(&mut self, lo: f32, hi: f32) -> Result<f32, Error> {
        let v = f32::from_be_bytes(self.array()?);
        Ok(if v.is_finite() { v.clamp(lo, hi) } else { 0.0 })
    }
    fn name(&mut self) -> Result<String, Error> {
        let units = usize::from(self.u16()?);
        let raw = self.take(units * 2)?;
        let u = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .take(MAX_NAME);
        Ok(char::decode_utf16(u)
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect())
    }
}

fn byte(v: f32) -> u8 {
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

/// CIE L*a*b* (D50) to sRGB.
fn lab_to_rgb(l: f32, a: f32, b: f32) -> [u8; 3] {
    let fy = (l + 16.0) / 116.0;
    let inv = |t: f32| {
        if t > 6.0 / 29.0 {
            t * t * t
        } else {
            (t - 4.0 / 29.0) * 108.0 / 841.0
        }
    };
    let (x, y, z) = (0.9642 * inv(fy + a / 500.0), inv(fy), 0.8249 * inv(fy - b / 200.0));
    [
        3.1339 * x - 1.6169 * y - 0.4906 * z,
        -0.9785 * x + 1.9160 * y + 0.0334 * z,
        0.0719 * x - 0.2290 * y + 1.4057 * z,
    ]
    .map(crate::color::to_srgb)
}

fn parse_ase(bytes: &[u8]) -> Result<Palette, Error> {
    let mut r = Reader(bytes);
    if r.take(4)? != b"ASEF" {
        return Err(err("missing ASEF signature"));
    }
    if r.u16()? != 1 {
        return Err(err("unsupported ASE version"));
    }
    r.u16()?;
    let blocks = r.u32()?;
    let mut p = Palette::default();
    for _ in 0..blocks {
        let kind = r.u16()?;
        let len = r.u32()? as usize;
        let mut b = Reader(r.take(len)?);
        match kind {
            0xC001 if p.name.is_empty() => p.name = clean(&b.name()?),
            0x0001 => {
                let name = b.name()?;
                let rgb = match &b.array::<4>()? {
                    b"RGB " => [b.f32(0.0, 1.0)?, b.f32(0.0, 1.0)?, b.f32(0.0, 1.0)?].map(byte),
                    b"Gray" => [byte(b.f32(0.0, 1.0)?); 3],
                    b"CMYK" => {
                        let mut c = [0.0; 4];
                        for v in &mut c {
                            *v = b.f32(0.0, 1.0)?;
                        }
                        [c[0], c[1], c[2]].map(|v| byte((1.0 - v) * (1.0 - c[3])))
                    }
                    b"LAB " => {
                        // L is stored as 0..1, a and b in their own units
                        let l = b.f32(0.0, 1.0)? * 100.0;
                        lab_to_rgb(l, b.f32(-128.0, 127.0)?, b.f32(-128.0, 127.0)?)
                    }
                    _ => return Err(err("unknown ASE colour model")),
                };
                push(&mut p, &name, rgb)?;
            }
            _ => {}
        }
    }
    Ok(p)
}

/// Serialise a palette. Hex and JASC cannot carry names.
pub fn write(p: &Palette, format: Format) -> Vec<u8> {
    let mut s = String::new();
    match format {
        Format::Hex => {
            for c in &p.colors {
                let [r, g, b] = c.rgb;
                let _ = writeln!(s, "#{r:02x}{g:02x}{b:02x}");
            }
        }
        Format::Gpl => {
            let _ = write!(s, "GIMP Palette\nName: {}\nColumns: 0\n#\n", clean(&p.name));
            for c in &p.colors {
                let [r, g, b] = c.rgb;
                let _ = writeln!(s, "{r:3} {g:3} {b:3}\t{}", clean(&c.name));
            }
        }
        Format::Pal => {
            let _ = write!(s, "JASC-PAL\r\n0100\r\n{}\r\n", p.colors.len());
            for c in &p.colors {
                let [r, g, b] = c.rgb;
                let _ = write!(s, "{r} {g} {b}\r\n");
            }
        }
        Format::Ase => return write_ase(p),
    }
    s.into_bytes()
}

fn ase_name(name: &str) -> Vec<u8> {
    let units: Vec<u16> = clean(name).encode_utf16().chain([0]).collect();
    let mut out = (units.len() as u16).to_be_bytes().to_vec();
    out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    out
}

fn write_ase(p: &Palette) -> Vec<u8> {
    let mut blocks: Vec<(u16, Vec<u8>)> = Vec::new();
    let group = !clean(&p.name).is_empty();
    if group {
        blocks.push((0xC001, ase_name(&p.name)));
    }
    for c in &p.colors {
        let mut b = ase_name(&c.name);
        b.extend(b"RGB ");
        for v in c.rgb {
            b.extend((f32::from(v) / 255.0).to_be_bytes());
        }
        b.extend(2u16.to_be_bytes()); // "normal" colour, not global or spot
        blocks.push((0x0001, b));
    }
    if group {
        blocks.push((0xC002, Vec::new()));
    }
    let mut out = b"ASEF\x00\x01\x00\x00".to_vec();
    out.extend((blocks.len() as u32).to_be_bytes());
    for (kind, body) in blocks {
        out.extend(kind.to_be_bytes());
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    }
    out
}
