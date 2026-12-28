//! Host image buffers, and the pixel path between them and grit-core.

use crate::ffi::*;
use crate::host::{Props, Suites};
use crate::params::{self, Look};
use grit_types::Image;

/// Limit on the frame this will buffer (16k square).
const MAX_PIXELS: usize = 1 << 28;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Depth {
    Byte,
    Short,
    Float,
}

impl Depth {
    fn bytes_per_pixel(self) -> usize {
        match self {
            Depth::Byte => 4,
            Depth::Short => 8,
            Depth::Float => 16,
        }
    }

    /// Read one RGBA pixel as 0..=1 (float input may lie outside that).
    ///
    /// # Safety
    /// `p` must be readable for `bytes_per_pixel()` bytes.
    unsafe fn read(self, p: *const u8) -> [f32; 4] {
        match self {
            Depth::Byte => p
                .cast::<[u8; 4]>()
                .read_unaligned()
                .map(|v| f32::from(v) / 255.0),
            Depth::Short => p
                .cast::<[u16; 4]>()
                .read_unaligned()
                .map(|v| f32::from(v) / 65535.0),
            Depth::Float => p.cast::<[f32; 4]>().read_unaligned(),
        }
    }

    /// Write one RGBA pixel given as 0..=1.
    ///
    /// # Safety
    /// `p` must be writable for `bytes_per_pixel()` bytes.
    unsafe fn write(self, p: *mut u8, v: [f32; 4]) {
        match self {
            Depth::Byte => p.cast::<[u8; 4]>().write_unaligned(v.map(to_u8)),
            Depth::Short => p
                .cast::<[u16; 4]>()
                .write_unaligned(v.map(|c| (c * 65535.0).round() as u16)),
            Depth::Float => p.cast::<[f32; 4]>().write_unaligned(v),
        }
    }
}

// `as` saturates and maps NaN to 0
fn to_u8(c: f32) -> u8 {
    (c * 255.0).round() as u8
}

/// A validated view of a host image. `bounds` is x1, y1, x2, y2 with y upward;
/// `data` addresses pixel (x1, y1) and `row_bytes` may be negative.
struct View {
    data: *mut u8,
    bounds: [i32; 4],
    row_bytes: isize,
    depth: Depth,
    premultiplied: bool,
}

impl View {
    fn new(p: &Props) -> Result<View, OfxStatus> {
        if !p.string_is(PROP_COMPONENTS, COMPONENT_RGBA) {
            return Err(STAT_ERR_IMAGE_FORMAT);
        }
        let depth = match p.string(PROP_PIXEL_DEPTH) {
            Some(s) if s == DEPTH_BYTE => Depth::Byte,
            Some(s) if s == DEPTH_SHORT => Depth::Short,
            Some(s) if s == DEPTH_FLOAT => Depth::Float,
            _ => return Err(STAT_ERR_IMAGE_FORMAT),
        };
        let premultiplied = p.string_is(PROP_PREMULTIPLICATION, PREMULTIPLIED);
        let mut bounds = [0; 4];
        for (i, b) in bounds.iter_mut().enumerate() {
            *b = p.int(PROP_IMAGE_BOUNDS, i)?;
        }
        let row_bytes = p.int(PROP_IMAGE_ROW_BYTES, 0)? as isize;
        let data = p.pointer(PROP_IMAGE_DATA)?.cast::<u8>();
        let v = View {
            data,
            bounds,
            row_bytes,
            depth,
            premultiplied,
        };
        let (w, h) = (v.width(), v.height());
        let ok = !data.is_null()
            && w > 0
            && h > 0
            && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS)
            && (h == 1 || row_bytes.unsigned_abs() >= w * depth.bytes_per_pixel());
        if ok {
            Ok(v)
        } else {
            Err(STAT_FAILED)
        }
    }

    fn width(&self) -> usize {
        (i64::from(self.bounds[2]) - i64::from(self.bounds[0])).max(0) as usize
    }
    fn height(&self) -> usize {
        (i64::from(self.bounds[3]) - i64::from(self.bounds[1])).max(0) as usize
    }

    /// Address of the pixel `dx`, `dy` from the bottom-left of the bounds.
    ///
    /// # Safety
    /// `dx < width()` and `dy < height()`.
    unsafe fn at(&self, dx: usize, dy: usize) -> *mut u8 {
        self.data
            .offset(dy as isize * self.row_bytes + (dx * self.depth.bytes_per_pixel()) as isize)
    }

    /// Copy into a top-down, straight-alpha RGBA8 image.
    fn read(&self) -> Result<Image, OfxStatus> {
        let (w, h) = (self.width(), self.height());
        let mut data = Vec::new();
        data.try_reserve_exact(w * h * 4)
            .map_err(|_| STAT_ERR_MEMORY)?;
        for y in (0..h).rev() {
            for x in 0..w {
                // SAFETY: inside the bounds the host declared.
                let mut p = unsafe { self.depth.read(self.at(x, y)) };
                if self.premultiplied && p[3] > 0.0 {
                    for c in 0..3 {
                        p[c] /= p[3];
                    }
                }
                data.extend_from_slice(&p.map(to_u8));
            }
        }
        Ok(Image {
            width: w as u32,
            height: h as u32,
            data,
        })
    }
}

/// Cell edge in pixels of an image `w` × `h` rendered at `scale`. Always a
/// whole number, so every cell comes out the same size.
pub fn cell_px(look: &Look, w: u32, h: u32, scale: f64) -> u32 {
    let px = if look.columns > 0 {
        (f64::from(w) / f64::from(look.columns)).round()
    } else {
        (f64::from(look.cell) * scale).round()
    };
    // grit-core caps the grid at 8192 per side
    (px.max(1.0) as u32)
        .max(w.div_ceil(8192))
        .max(h.div_ceil(8192))
}

/// The dithered grid for a whole frame, one pixel per cell, anchored at the
/// top-left. Partial cells on the right and bottom repeat the edge pixels.
pub fn dither(src: &Image, look: &Look, cell: u32) -> Result<Image, OfxStatus> {
    let (cols, rows) = (src.width.div_ceil(cell), src.height.div_ceil(cell));
    let (pw, ph) = (cols * cell, rows * cell);
    let mut s = look.settings.clone();
    s.cols = f64::from(cols);
    if (pw, ph) == (src.width, src.height) {
        return Ok(grit_core::process(src, &s));
    }
    let mut data = Vec::new();
    data.try_reserve_exact(pw as usize * ph as usize * 4)
        .map_err(|_| STAT_ERR_MEMORY)?;
    for y in 0..ph {
        let sy = y.min(src.height - 1);
        let row = &src.data[src.idx(0, sy)..][..src.width as usize * 4];
        data.extend_from_slice(row);
        for _ in src.width..pw {
            data.extend_from_slice(&row[row.len() - 4..]);
        }
    }
    let padded = Image {
        width: pw,
        height: ph,
        data,
    };
    Ok(grit_core::process(&padded, &s))
}

pub fn render(s: &Suites, effect: OfxImageEffectHandle, args: Props) -> Result<(), OfxStatus> {
    let time = args.double(PROP_TIME, 0)?;
    let mut window = [0; 4];
    for (i, v) in window.iter_mut().enumerate() {
        *v = args.int(PROP_RENDER_WINDOW, i)?;
    }
    let scale = args.double(PROP_RENDER_SCALE, 0).unwrap_or(1.0);

    let out_clip = s.clip(effect, CLIP_OUTPUT)?;
    let out_image = s.image(out_clip, time)?;
    let out = View::new(&out_image.props)?;

    // an unconnected or unavailable source counts as transparent black
    let src_clip = s.clip(effect, CLIP_SOURCE)?;
    let src_image = s.image(src_clip, time).ok();
    let src = match &src_image {
        Some(g) => Some(View::new(&g.props)?),
        None => None,
    };

    if s.aborted(effect) {
        return Ok(());
    }
    // error diffusion depends on every earlier pixel, so always dither the
    // whole source frame and copy out the window asked for
    let frame = match &src {
        Some(v) => {
            let look = params::read(s, s.param_set(effect)?, time)?;
            let img = v.read()?;
            let cell = cell_px(&look, img.width, img.height, scale);
            let grid = dither(&img, &look, cell)?;
            Some((img, grid, cell as usize))
        }
        None => None,
    };

    let x1 = window[0].max(out.bounds[0]);
    let y1 = window[1].max(out.bounds[1]);
    let x2 = window[2].min(out.bounds[2]);
    let y2 = window[3].min(out.bounds[3]);
    for y in y1..y2 {
        if s.aborted(effect) {
            break;
        }
        for x in x1..x2 {
            let mut px = [0.0f32; 4];
            if let (Some(v), Some((img, grid, cell))) = (&src, &frame) {
                let sx = i64::from(x) - i64::from(v.bounds[0]);
                // rows from the top of the source
                let sy = i64::from(v.bounds[3]) - 1 - i64::from(y);
                if (0..i64::from(img.width)).contains(&sx)
                    && (0..i64::from(img.height)).contains(&sy)
                {
                    let (sx, sy) = (sx as usize, sy as usize);
                    let c = grid.get(
                        ((sx / cell) as u32).min(grid.width - 1),
                        ((sy / cell) as u32).min(grid.height - 1),
                    );
                    // alpha passes through at full resolution and precision
                    // SAFETY: (sx, height-1-sy) is inside the source bounds.
                    let a = unsafe { v.depth.read(v.at(sx, img.height as usize - 1 - sy)) }[3];
                    px = [c[0], c[1], c[2], 0].map(|c| f32::from(c) / 255.0);
                    px[3] = a;
                    if out.premultiplied {
                        for c in &mut px[..3] {
                            *c *= a.clamp(0.0, 1.0);
                        }
                    }
                }
            }
            let dx = (i64::from(x) - i64::from(out.bounds[0])) as usize;
            let dy = (i64::from(y) - i64::from(out.bounds[1])) as usize;
            // SAFETY: (x, y) was clipped to the output bounds.
            unsafe { out.depth.write(out.at(dx, dy), px) };
        }
    }
    Ok(())
}
