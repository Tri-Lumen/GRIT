//! HEIC/HEIF and AVIF still images.
//!
//! The container is parsed here and only the coded pictures (HEVC or AV1) are
//! handed to ffmpeg. That way tiled "grid" images, rotation, mirroring,
//! cropping, alpha and colour profiles do not depend on how much of HEIF the
//! installed ffmpeg understands.
//!
//! References: ISO/IEC 14496-12 (boxes), 23008-12 (HEIF), 14496-15 (hvcC).

use crate::{check_size, ffmpeg, finish, raster, Loaded, Metadata, Options};
use image::metadata::Orientation;
use image::{imageops, DynamicImage, RgbaImage};
use std::path::Path;

pub(crate) enum Error {
    /// Not a layout this reader handles; ffmpeg may still open the file itself.
    Unsupported(String),
    Failed(String),
}

impl From<String> for Error {
    fn from(e: String) -> Self {
        Error::Failed(e)
    }
}

fn unsupported<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(Error::Unsupported(why.into()))
}

/// Largest number of items or properties accepted in one file.
const MAX_ENTRIES: usize = 100_000;

type Kind = [u8; 4];

/// Big-endian reader that never reads past its slice.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        match self.0.split_at_checked(n) {
            Some((a, b)) => {
                self.0 = b;
                Ok(a)
            }
            None => unsupported("the container is truncated"),
        }
    }
    /// An unsigned integer of `n` bytes, 0..=8.
    fn uint(&mut self, n: usize) -> Result<u64, Error> {
        if n > 8 {
            return unsupported("bad integer size");
        }
        Ok(self.take(n)?.iter().fold(0, |v, &b| v << 8 | u64::from(b)))
    }
    fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.uint(1)? as u8)
    }
    fn u16(&mut self) -> Result<u16, Error> {
        Ok(self.uint(2)? as u16)
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(self.uint(4)? as u32)
    }
    fn kind(&mut self) -> Result<Kind, Error> {
        Ok(self.u32()?.to_be_bytes())
    }
    /// Version and flags of a "full box".
    fn full(&mut self) -> Result<(u8, u32), Error> {
        let v = self.u32()?;
        Ok(((v >> 24) as u8, v & 0x00ff_ffff))
    }
    /// The next box as (type, payload), or `None` at the end.
    fn next_box(&mut self) -> Result<Option<(Kind, Bytes<'a>)>, Error> {
        if self.0.len() < 8 {
            return Ok(None);
        }
        let mut size = u64::from(self.u32()?);
        let kind = self.kind()?;
        let mut header = 8;
        if size == 1 {
            size = self.uint(8)?;
            header = 16;
        }
        let body = if size == 0 {
            self.0.len()
        } else {
            match size.checked_sub(header).and_then(|n| usize::try_from(n).ok()) {
                Some(n) => n,
                None => return unsupported("bad box size"),
            }
        };
        Ok(Some((kind, Bytes(self.take(body)?))))
    }
}

struct Item<'a> {
    id: u32,
    kind: Kind,
    /// 0: offsets into the file, 1: into the `idat` box.
    method: u8,
    extents: Vec<(u64, u64)>,
    /// Indices into `Meta::properties`, in association order.
    props: Vec<usize>,
    refs: Vec<(Kind, Vec<u32>)>,
    idat: &'a [u8],
}

struct Meta<'a> {
    file: &'a [u8],
    primary: u32,
    items: std::collections::HashMap<u32, Item<'a>>,
    properties: Vec<(Kind, Bytes<'a>)>,
    /// Item to the alpha auxiliary image that belongs to it.
    alpha: std::collections::HashMap<u32, u32>,
}

impl<'a> Meta<'a> {
    fn parse(file: &'a [u8]) -> Result<Self, Error> {
        let mut top = Bytes(file);
        let meta = loop {
            match top.next_box()? {
                Some((k, body)) if &k == b"meta" => break body,
                Some(_) => {}
                None => return unsupported("no still image in the file"),
            }
        };
        let mut boxes = meta;
        boxes.full()?;

        let mut primary = None;
        let mut idat: &[u8] = &[];
        let (mut iinf, mut iloc, mut iref, mut iprp) = (None, None, None, None);
        while let Some((kind, mut body)) = boxes.next_box()? {
            match &kind {
                b"pitm" => {
                    let (version, _) = body.full()?;
                    primary = Some(body.uint(if version == 0 { 2 } else { 4 })? as u32);
                }
                b"idat" => idat = body.0,
                b"iinf" => iinf = Some(body),
                b"iloc" => iloc = Some(body),
                b"iref" => iref = Some(body),
                b"iprp" => iprp = Some(body),
                _ => {}
            }
        }
        let (Some(primary), Some(mut iinf), Some(mut iloc)) = (primary, iinf, iloc) else {
            return unsupported("the image directory is incomplete");
        };

        let mut items = std::collections::HashMap::new();
        let (version, _) = iinf.full()?;
        iinf.uint(if version == 0 { 2 } else { 4 })?;
        while let Some((kind, mut body)) = iinf.next_box()? {
            let (version, _) = body.full()?;
            if &kind != b"infe" || version < 2 {
                continue;
            }
            let id = body.uint(if version == 2 { 2 } else { 4 })? as u32;
            body.u16()?; // protection
            let item = Item { id, kind: body.kind()?, method: 0, extents: vec![], props: vec![], refs: vec![], idat };
            items.insert(id, item);
            if items.len() > MAX_ENTRIES {
                return unsupported("too many items");
            }
        }

        let (version, _) = iloc.full()?;
        if version > 2 {
            return unsupported("unknown item location version");
        }
        let sizes = iloc.u16()?;
        let nibble = |shift: u16| usize::from((sizes >> shift) & 15);
        let (offset_size, length_size, base_size) = (nibble(12), nibble(8), nibble(4));
        let index_size = if version == 0 { 0 } else { nibble(0) };
        let count = iloc.uint(if version < 2 { 2 } else { 4 })? as usize;
        let mut total_extents = 0;
        for _ in 0..count.min(MAX_ENTRIES) {
            let id = iloc.uint(if version < 2 { 2 } else { 4 })? as u32;
            let method = if version == 0 { 0 } else { (iloc.u16()? & 15) as u8 };
            iloc.u16()?; // data reference
            let base = iloc.uint(base_size)?;
            let n = usize::from(iloc.u16()?);
            total_extents += n;
            if total_extents > MAX_ENTRIES {
                return unsupported("too many extents");
            }
            let mut extents = Vec::new();
            for _ in 0..n {
                iloc.uint(index_size)?;
                let offset = base.saturating_add(iloc.uint(offset_size)?);
                extents.push((offset, iloc.uint(length_size)?));
            }
            if let Some(item) = items.get_mut(&id) {
                item.method = method;
                item.extents = extents;
            }
        }

        if let Some(mut iref) = iref {
            let (version, _) = iref.full()?;
            let id_size = if version == 0 { 2 } else { 4 };
            let mut seen = 0;
            while let Some((kind, mut body)) = iref.next_box()? {
                let from = body.uint(id_size)? as u32;
                let n = body.u16()?;
                seen += usize::from(n) + 1;
                if seen > MAX_ENTRIES {
                    return unsupported("too many references");
                }
                let to = (0..n).map(|_| body.uint(id_size).map(|v| v as u32)).collect::<Result<Vec<_>, _>>()?;
                if let Some(item) = items.get_mut(&from) {
                    item.refs.push((kind, to));
                }
            }
        }

        let mut properties = Vec::new();
        if let Some(mut iprp) = iprp {
            while let Some((kind, mut body)) = iprp.next_box()? {
                if &kind == b"ipco" {
                    while let Some(property) = body.next_box()? {
                        properties.push(property);
                        if properties.len() > MAX_ENTRIES {
                            return unsupported("too many properties");
                        }
                    }
                } else if &kind == b"ipma" {
                    let (version, flags) = body.full()?;
                    let mut seen = 0;
                    for _ in 0..body.u32()? {
                        let id = body.uint(if version == 0 { 2 } else { 4 })? as u32;
                        let n = body.u8()?;
                        seen += usize::from(n) + 1;
                        if seen > MAX_ENTRIES {
                            return unsupported("too many property associations");
                        }
                        for _ in 0..n {
                            // The top bit only says whether the property is essential.
                            let index = if flags & 1 != 0 { body.u16()? & 0x7fff } else { u16::from(body.u8()? & 0x7f) };
                            if let (Some(item), Some(i)) = (items.get_mut(&id), usize::from(index).checked_sub(1)) {
                                item.props.push(i);
                            }
                        }
                    }
                }
            }
        }
        let mut meta = Meta { file, primary, items, properties, alpha: Default::default() };
        for item in meta.items.values() {
            let is_alpha = meta.property(item, b"auxC").is_some_and(|b| {
                let urn = b.0.get(4..).unwrap_or_default().split(|&c| c == 0).next().unwrap_or_default();
                matches!(urn, b"urn:mpeg:hevc:2015:auxid:1" | b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha")
            });
            if is_alpha {
                for (_, masters) in item.refs.iter().filter(|r| &r.0 == b"auxl") {
                    for &master in masters {
                        meta.alpha.insert(master, item.id);
                    }
                }
            }
        }
        Ok(meta)
    }

    fn item(&self, id: u32) -> Result<&Item<'a>, Error> {
        self.items.get(&id).map_or_else(|| unsupported("a referenced item is missing"), Ok)
    }

    fn data(&self, item: &Item<'a>) -> Result<Vec<u8>, Error> {
        let source = match item.method {
            0 => self.file,
            1 => item.idat,
            _ => return unsupported("unsupported item storage"),
        };
        let mut out = Vec::new();
        for &(offset, length) in &item.extents {
            let start = usize::try_from(offset).ok().filter(|&s| s <= source.len());
            let slice = start.and_then(|s| {
                // A zero length means "to the end".
                let n = if length == 0 { source.len() - s } else { usize::try_from(length).ok()? };
                source.get(s..s.checked_add(n)?)
            });
            let Some(slice) = slice else {
                return Err(Error::Failed("the file is truncated: image data is missing".into()));
            };
            // Extents may overlap, so the total is bounded separately.
            if out.len() + slice.len() > source.len() {
                return unsupported("item extents overlap");
            }
            out.extend_from_slice(slice);
        }
        Ok(out)
    }

    fn properties<'s>(&'s self, item: &'s Item<'a>) -> impl Iterator<Item = (Kind, Bytes<'a>)> + 's {
        item.props.iter().filter_map(|&i| self.properties.get(i).copied())
    }

    fn property(&self, item: &Item<'a>, kind: &Kind) -> Option<Bytes<'a>> {
        self.properties(item).find(|p| &p.0 == kind).map(|p| p.1)
    }

    fn ispe(&self, item: &Item<'a>) -> Option<(u32, u32)> {
        let mut b = self.property(item, b"ispe")?;
        b.full().ok()?;
        Some((b.u32().ok()?, b.u32().ok()?))
    }

    fn refs(item: &Item<'a>, kind: &Kind) -> Vec<u32> {
        item.refs.iter().filter(|r| &r.0 == kind).flat_map(|r| r.1.iter().copied()).collect()
    }

    fn alpha_of(&self, id: u32) -> Option<&Item<'a>> {
        self.items.get(self.alpha.get(&id)?)
    }

    fn premultiplied(&self, master: u32, alpha: u32) -> bool {
        self.items.get(&master).is_some_and(|m| Self::refs(m, b"prem").contains(&alpha))
    }
}

#[derive(Default)]
struct Colour<'a> {
    icc: Option<&'a [u8]>,
    /// Primaries, transfer, matrix, full range.
    nclx: Option<(u16, u16, u16, bool)>,
}

fn colour<'a>(meta: &Meta<'a>, item: &Item<'a>) -> Colour<'a> {
    let mut out = Colour::default();
    for (kind, mut b) in meta.properties(item) {
        if &kind != b"colr" {
            continue;
        }
        match b.kind() {
            Ok(k) if &k == b"prof" || &k == b"rICC" => out.icc = Some(b.0),
            Ok(k) if &k == b"nclx" => {
                if let (Ok(p), Ok(t), Ok(m), Ok(r)) = (b.u16(), b.u16(), b.u16(), b.u8()) {
                    out.nclx = Some((p, t, m, r & 0x80 != 0));
                }
            }
            _ => {}
        }
    }
    out
}

/// swscale options that make ffmpeg follow the container's colour description,
/// which overrides whatever the bitstream says.
fn scale_filter(nclx: Option<(u16, u16, u16, bool)>) -> String {
    let mut filter = String::from("scale=out_range=full");
    if let Some((_, _, matrix, full)) = nclx {
        filter += if full { ":in_range=full" } else { ":in_range=limited" };
        let name = match matrix {
            1 => Some("bt709"),
            4 => Some("fcc"),
            5 | 6 => Some("bt601"),
            7 => Some("smpte240m"),
            9 | 10 => Some("bt2020"),
            _ => None,
        };
        if let Some(name) = name {
            filter += &format!(":in_color_matrix={name}");
        }
    }
    filter + ",format=rgb24"
}

#[derive(Clone, Copy, PartialEq)]
enum Codec {
    Hevc,
    Av1,
}

/// One coded picture as a stretch of elementary stream.
struct Tile {
    codec: Codec,
    data: Vec<u8>,
    width: u32,
    height: u32,
    bit_depth: u8,
}

fn coded_tile<'a>(meta: &Meta<'a>, item: &Item<'a>, opts: &Options) -> Result<Tile, Error> {
    let Some((width, height)) = meta.ispe(item) else {
        return unsupported("an image has no size");
    };
    check_size(width.into(), height.into(), opts)?;
    match &item.kind {
        b"hvc1" => {
            let Some(mut config) = meta.property(item, b"hvcC") else {
                return unsupported("HEVC image without a decoder configuration");
            };
            let head = config.take(22)?;
            let length_size = usize::from(head[21] & 3) + 1;
            // MP4-style length prefixes become Annex B start codes, with the
            // parameter sets in front of every picture.
            let mut data = Vec::new();
            let annex_b = |data: &mut Vec<u8>, nal: &[u8]| {
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(nal);
            };
            for _ in 0..config.u8()? {
                config.u8()?; // NAL type
                for _ in 0..config.u16()? {
                    let n = config.u16()?;
                    annex_b(&mut data, config.take(n.into())?);
                }
            }
            let coded = meta.data(item)?;
            let mut coded = Bytes(&coded);
            while !coded.0.is_empty() {
                let n = coded.uint(length_size)? as usize;
                annex_b(&mut data, coded.take(n)?);
            }
            Ok(Tile { codec: Codec::Hevc, data, width, height, bit_depth: (head[17] & 7) + 8 })
        }
        b"av01" => {
            let flags = meta.property(item, b"av1C").and_then(|b| b.0.get(2).copied()).unwrap_or(0);
            let bit_depth = match (flags & 0x40 != 0, flags & 0x20 != 0) {
                (false, _) => 8,
                (true, false) => 10,
                (true, true) => 12,
            };
            // AVIF requires each item to carry its own sequence header.
            Ok(Tile { codec: Codec::Av1, data: meta.data(item)?, width, height, bit_depth })
        }
        other => unsupported(format!("\"{}\" images are not handled", String::from_utf8_lossy(other))),
    }
}

/// Elementary stream for ffmpeg: Annex B for HEVC, IVF for AV1.
fn stream(tiles: &[Tile]) -> Vec<u8> {
    let mut out = Vec::new();
    if tiles[0].codec == Codec::Av1 {
        out.extend_from_slice(b"DKIF\0\0\x20\0AV01");
        out.extend((tiles[0].width.min(0xffff) as u16).to_le_bytes());
        out.extend((tiles[0].height.min(0xffff) as u16).to_le_bytes());
        for v in [25u32, 1, tiles.len() as u32, 0] {
            out.extend(v.to_le_bytes());
        }
    }
    for (i, tile) in tiles.iter().enumerate() {
        if tile.codec == Codec::Av1 {
            out.extend((tile.data.len() as u32).to_le_bytes());
            out.extend((i as u64).to_le_bytes());
        }
        out.extend_from_slice(&tile.data);
    }
    out
}

/// Decode every tile to RGB, all in one ffmpeg run where possible.
fn decode_tiles(tiles: &[Tile], filter: &str, opts: &Options) -> Result<Vec<RgbaImage>, String> {
    let run = |part: &[Tile]| -> Result<Vec<RgbaImage>, String> {
        // PNM frames carry their own size, so the output needs no guessing.
        let pixels: u64 = part.iter().map(|t| u64::from(t.width) * u64::from(t.height)).sum();
        let format = if part[0].codec == Codec::Hevc { "hevc" } else { "ivf" };
        // No frame rate option: its name differs between ffmpeg versions, and
        // evenly timed input is neither dropped nor repeated.
        let args = ["-vf", filter, "-f", "image2pipe", "-c:v", "ppm", "pipe:1"];
        // Coded pictures are padded to block sizes, so leave some headroom.
        let max_pixels = opts.max_pixels.clamp(1 << 22, i32::MAX as u64).to_string();
        let input = ["-max_pixels", &max_pixels, "-f", format, "-i", "pipe:0"];
        let cap = pixels.saturating_mul(4).saturating_add(1 << 20);
        let out = ffmpeg::run(opts, &input, &args, Some(stream(part)), cap)?;
        read_ppm(&out)
    };
    let mut frames = run(tiles)?;
    if frames.len() != tiles.len() && tiles.len() > 1 {
        frames = Vec::new();
        for tile in tiles.chunks(1) {
            frames.extend(run(tile)?.into_iter().take(1));
        }
    }
    if frames.len() != tiles.len() {
        return Err("ffmpeg did not return every picture".into());
    }
    for (frame, tile) in frames.iter_mut().zip(tiles) {
        if frame.width() < tile.width || frame.height() < tile.height {
            return Err("a decoded picture is smaller than the file declares".into());
        }
        if frame.dimensions() != (tile.width, tile.height) {
            *frame = imageops::crop_imm(frame, 0, 0, tile.width, tile.height).to_image();
        }
    }
    Ok(frames)
}

/// A concatenation of binary PPM images, as ffmpeg writes them.
fn read_ppm(mut data: &[u8]) -> Result<Vec<RgbaImage>, String> {
    let bad = || "unexpected output from ffmpeg".to_string();
    let mut frames = Vec::new();
    while !data.is_empty() {
        let mut lines = data.splitn(4, |&c| c == b'\n');
        let (magic, size, max, rest) = (lines.next(), lines.next(), lines.next(), lines.next());
        let (Some(b"P6"), Some(size), Some(b"255"), Some(rest)) = (magic, size, max, rest) else {
            return Err(bad());
        };
        let size = std::str::from_utf8(size).map_err(|_| bad())?;
        let (w, h) = size.split_once(' ').ok_or_else(bad)?;
        let (w, h): (u32, u32) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
        let len = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(3)).ok_or_else(bad)?;
        let (rgb, rest) = rest.split_at_checked(len).ok_or_else(bad)?;
        data = rest;
        let rgba = rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
        frames.push(RgbaImage::from_raw(w, h, rgba).ok_or_else(bad)?);
    }
    Ok(frames)
}

/// A decoded image item before its rotation, mirroring and cropping.
struct Picture<'a> {
    image: RgbaImage,
    colour: Colour<'a>,
    bit_depth: u8,
    notes: Vec<String>,
}

/// Decode a coded image or assemble a grid.
fn picture<'a>(meta: &Meta<'a>, item: &Item<'a>, opts: &Options) -> Result<Picture<'a>, Error> {
    let mut colr = colour(meta, item);
    if &item.kind != b"grid" {
        let tile = coded_tile(meta, item, opts)?;
        let bit_depth = tile.bit_depth;
        let image = decode_tiles(&[tile], &scale_filter(colr.nclx), opts)?.swap_remove(0);
        return Ok(Picture { image, colour: colr, bit_depth, notes: vec![] });
    }

    let body = meta.data(item)?;
    let mut b = Bytes(&body);
    b.u8()?; // version
    let size = if b.u8()? & 1 != 0 { 4 } else { 2 };
    let (rows, cols) = (u32::from(b.u8()?) + 1, u32::from(b.u8()?) + 1);
    let (width, height) = (b.uint(size)? as u32, b.uint(size)? as u32);
    check_size(width.into(), height.into(), opts)?;
    let ids = Meta::refs(item, b"dimg");
    if ids.len() != (rows * cols) as usize {
        return Err(Error::Failed("the tile grid is incomplete".into()));
    }
    let children = ids.iter().map(|&id| meta.item(id)).collect::<Result<Vec<_>, _>>()?;
    if colr.icc.is_none() && colr.nclx.is_none() {
        colr = colour(meta, children[0]);
    }
    let tiles = grid_tiles(meta, &children, opts)?;
    let bit_depth = tiles[0].bit_depth;
    // Tiles overhang the canvas by less than one tile per side.
    if u64::from(tiles[0].width) * u64::from(tiles[0].height) * u64::from(rows * cols)
        > opts.max_pixels.saturating_mul(2)
    {
        return Err(Error::Failed(format!("image is too large ({width}x{height})")));
    }
    let mut frames = decode_tiles(&tiles, &scale_filter(colr.nclx), opts)?;

    // Some writers attach transparency and rotation to each tile.
    let mut notes = Vec::new();
    let alphas: Vec<&Item> = children.iter().filter_map(|c| meta.alpha_of(c.id)).collect();
    if meta.alpha_of(item.id).is_none() && alphas.len() == children.len() {
        let decoded = grid_tiles(meta, &alphas, opts)
            .and_then(|t| Ok(decode_tiles(&t, &scale_filter(colour(meta, alphas[0]).nclx), opts)?));
        match decoded {
            Ok(decoded) => {
                for ((frame, a), (child, alpha)) in frames.iter_mut().zip(decoded).zip(children.iter().zip(&alphas)) {
                    merge_alpha(frame, a, meta.premultiplied(child.id, alpha.id));
                }
            }
            Err(Error::Unsupported(e) | Error::Failed(e)) => notes.push(format!("transparency ignored: {e}")),
        }
    }
    for (frame, child) in frames.iter_mut().zip(&children) {
        transform(meta, child, frame, &mut Vec::new());
    }

    let (tw, th) = frames[0].dimensions();
    if frames.iter().any(|f| f.dimensions() != (tw, th)) {
        return unsupported("grid tiles differ from each other");
    }
    if u64::from(tw) * u64::from(cols) < u64::from(width) || u64::from(th) * u64::from(rows) < u64::from(height) {
        return Err(Error::Failed("the tiles do not cover the image".into()));
    }
    let mut image = RgbaImage::new(width, height);
    for (i, frame) in (0..).zip(&frames) {
        imageops::replace(&mut image, frame, (i % cols * tw).into(), (i / cols * th).into());
    }
    Ok(Picture { image, colour: colr, bit_depth, notes })
}

/// The coded tiles of a grid, which must all be alike.
fn grid_tiles<'a>(meta: &Meta<'a>, items: &[&Item<'a>], opts: &Options) -> Result<Vec<Tile>, Error> {
    let mut tiles: Vec<Tile> = Vec::new();
    let mut bytes = 0;
    for item in items {
        let tile = coded_tile(meta, item, opts)?;
        if tiles.first().is_some_and(|f| (f.codec, f.width, f.height) != (tile.codec, tile.width, tile.height)) {
            return unsupported("grid tiles differ from each other");
        }
        bytes += tile.data.len() as u64;
        if bytes > crate::MAX_FILE_BYTES {
            return unsupported("too much tile data");
        }
        tiles.push(tile);
    }
    Ok(tiles)
}

fn merge_alpha(image: &mut RgbaImage, mut alpha: RgbaImage, premultiplied: bool) {
    if alpha.dimensions() != image.dimensions() {
        alpha = imageops::resize(&alpha, image.width(), image.height(), imageops::FilterType::Triangle);
    }
    for (p, a) in image.pixels_mut().zip(alpha.pixels()) {
        // Monochrome alpha decodes to equal channels; take the middle one.
        let a = a.0[1];
        if premultiplied && a > 0 {
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8;
            }
        }
        p.0[3] = a;
    }
}

/// Apply `clap`, `irot` and `imir` in the order the file associates them.
fn transform<'a>(meta: &Meta<'a>, item: &Item<'a>, image: &mut RgbaImage, orientation: &mut Vec<Turn>) {
    for (kind, mut b) in meta.properties(item) {
        let turn = match &kind {
            b"irot" => match b.u8().map(|v| v & 3) {
                // The angle is anti-clockwise; `image` rotates clockwise.
                Ok(1) => Turn::Rotate270,
                Ok(2) => Turn::Rotate180,
                Ok(3) => Turn::Rotate90,
                _ => continue,
            },
            b"imir" => match b.u8().map(|v| v & 1) {
                Ok(0) => Turn::FlipVertical,
                Ok(_) => Turn::FlipHorizontal,
                Err(_) => continue,
            },
            b"clap" => {
                if let Some((x, y, w, h)) = clean_aperture(b, image.dimensions()) {
                    *image = imageops::crop_imm(image, x, y, w, h).to_image();
                }
                continue;
            }
            _ => continue,
        };
        *image = turn.apply(image);
        orientation.push(turn);
    }
}

fn clean_aperture(mut b: Bytes, (width, height): (u32, u32)) -> Option<(u32, u32, u32, u32)> {
    let mut ratio = |signed: bool| -> Option<f64> {
        let (n, d) = (b.u32().ok()?, b.u32().ok()?);
        let n = if signed { f64::from(n as i32) } else { f64::from(n) };
        (d != 0).then(|| n / f64::from(d))
    };
    let (w, h, dx, dy) = (ratio(false)?, ratio(false)?, ratio(true)?, ratio(true)?);
    let (w, h) = (w.round(), h.round());
    if !(1.0..=f64::from(width)).contains(&w) || !(1.0..=f64::from(height)).contains(&h) {
        return None;
    }
    // The offsets move the centre of the crop away from the centre of the image.
    let x = (dx + (f64::from(width) - w) / 2.0).round().clamp(0.0, f64::from(width) - w);
    let y = (dy + (f64::from(height) - h) / 2.0).round().clamp(0.0, f64::from(height) - h);
    Some((x as u32, y as u32, w as u32, h as u32))
}

#[derive(Clone, Copy)]
enum Turn {
    Rotate90,
    Rotate180,
    Rotate270,
    FlipHorizontal,
    FlipVertical,
}

impl Turn {
    fn apply(self, img: &RgbaImage) -> RgbaImage {
        match self {
            Turn::Rotate90 => imageops::rotate90(img),
            Turn::Rotate180 => imageops::rotate180(img),
            Turn::Rotate270 => imageops::rotate270(img),
            Turn::FlipHorizontal => imageops::flip_horizontal(img),
            Turn::FlipVertical => imageops::flip_vertical(img),
        }
    }
}

/// The EXIF orientation equivalent to a chain of turns, `None` if it is upright.
fn exif_orientation(turns: &[Turn]) -> Option<u8> {
    let marker = RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8, y as u8, 0, 255]));
    let turned = turns.iter().fold(marker.clone(), |img, t| t.apply(&img));
    (2..=8).find(|&n| {
        let Some(o) = Orientation::from_exif(n) else { return false };
        let mut candidate = DynamicImage::ImageRgba8(marker.clone());
        candidate.apply_orientation(o);
        candidate.into_rgba8() == turned
    })
}

/// Camera fields from the `Exif` item. Its orientation is deliberately unused:
/// in HEIF the `irot` and `imir` properties are what turn the picture.
fn exif(meta: &Meta, primary: u32, out: &mut Metadata) {
    let item = meta
        .items
        .values()
        .filter(|i| &i.kind == b"Exif")
        .min_by_key(|i| (!Meta::refs(i, b"cdsc").contains(&primary), i.id));
    let Some(Ok(data)) = item.map(|i| meta.data(i)) else { return };
    // A 4-byte offset to the TIFF header comes first.
    let mut b = Bytes(&data);
    if let Ok(skip) = b.u32() {
        if b.take(skip as usize).is_ok() {
            raster::read_exif(b.0.to_vec(), out);
        }
    }
}

/// ICC profile if there is one, otherwise the wide-gamut primaries in `nclx`.
fn convert_colour(img: &mut RgbaImage, colour: &Colour, meta: &mut Metadata) {
    use moxcms::ColorProfile;
    let profile = match (colour.icc, colour.nclx) {
        (Some(icc), _) => Some(Ok(icc.to_vec())),
        // Display P3 with the sRGB curve (or one left unspecified).
        (None, Some((12, 2 | 13, _, _))) => Some(ColorProfile::new_display_p3().encode().map_err(|e| e.to_string())),
        (None, Some((_, 16 | 18, _, _))) => {
            meta.notes.push("HDR (PQ or HLG) source; it was not tone mapped".into());
            None
        }
        (None, Some((9 | 12, ..))) => {
            meta.notes.push("wide-gamut colour was not converted to sRGB".into());
            None
        }
        _ => None,
    };
    if let Some(profile) = profile {
        match profile.and_then(|p| raster::to_srgb(img, &p, false)) {
            Ok(()) => meta.icc_converted = true,
            Err(e) => meta.notes.push(format!("colour profile ignored: {e}")),
        }
    }
}

pub(crate) fn load(path: &Path, kind: &str, opts: &Options) -> Result<Loaded, Error> {
    let file = std::fs::read(path).map_err(|e| e.to_string())?;
    let meta = Meta::parse(&file)?;

    // Follow "identity" derivations, which only add transforms.
    let mut chain = vec![meta.item(meta.primary)?];
    while chain.last().is_some_and(|i| &i.kind == b"iden") {
        let item = chain[chain.len() - 1];
        let source = Meta::refs(item, b"dimg");
        if source.len() != 1 || chain.len() > 4 {
            return unsupported("bad derived image");
        }
        chain.push(meta.item(source[0])?);
    }
    let coded = chain[chain.len() - 1];

    let Picture { mut image, colour, bit_depth, notes } = picture(&meta, coded, opts)?;
    let mut out = Metadata { bit_depth: Some(bit_depth), notes, ..Metadata::default() };
    exif(&meta, meta.primary, &mut out);
    convert_colour(&mut image, &colour, &mut out);

    let alpha = chain.iter().find_map(|i| meta.alpha_of(i.id).map(|a| (i.id, a)));
    if let Some((master, alpha)) = alpha {
        match picture(&meta, alpha, opts) {
            Ok(a) => {
                merge_alpha(&mut image, a.image, meta.premultiplied(master, alpha.id));
            }
            Err(Error::Unsupported(e) | Error::Failed(e)) => out.notes.push(format!("transparency ignored: {e}")),
        }
    }

    let mut turns = Vec::new();
    for item in chain.iter().rev() {
        transform(&meta, item, &mut image, &mut turns);
    }
    out.orientation = exif_orientation(&turns);
    out.notes.push(format!("{kind} decoded with ffmpeg"));
    Ok(finish(image, kind, out, opts))
}
