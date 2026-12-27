//! wgpu compute acceleration of the parallel parts of `grit_core::process`.
//!
//! [`Gpu::process`] returns exactly what the CPU returns, or `None` when the
//! settings are not handled here. Exactness does not depend on the GPU's float
//! precision being bit-compatible: the shader flags every pixel close to a
//! rounding or nearest-colour boundary and those are redone in f64 on the CPU.

// pixel loops read more plainly as chunks of 4 than as array chunks
#![allow(unknown_lints, clippy::chunks_exact_to_as_chunks)]

use grit_core::{adjust, effects, jsm, ordered, tables};
use grit_core::{Distance, Effect, Image, Matcher, Mode, Mulberry, PalMap, Rgb, Settings};
use rayon::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use wgpu::util::DeviceExt;

#[inline]
fn lum(r: f64, g: f64, b: f64) -> f64 {
    0.299 * r + 0.587 * g + 0.114 * b
}

pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    adapter: Option<wgpu::AdapterInfo>,
    flagged: AtomicUsize,
}

#[repr(C)]
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    w: u32,
    h: u32,
    adjust: u32,
    matching: u32,
    tw: u32,
    th: u32,
    ox: u32,
    oy: u32,
    npal: u32,
    tone: u32,
    invert: u32,
    pad: u32,
    sat: f32,
    gcr: f32,
    pad2: [f32; 2],
}

/// What the matching stage does, with the f64 data needed to redo a pixel.
enum Stage {
    /// Image mode: adjust only.
    Pass,
    Ordered {
        matcher: Matcher,
        /// Offsets, a `tw` x `th` tile indexed at `(x + ox, y + oy)`.
        off: Vec<f64>,
        /// Luminance-sorted palette when matching by tone.
        tone: Option<Vec<Rgb>>,
    },
    /// Four `w * h` planes of thresholds.
    Cmyk { thr: Vec<f64>, gcr: f64 },
}

fn tone_colour(sorted: &[Rgb], v: u8) -> Rgb {
    let n = sorted.len() as f64;
    let i = jsm::round(f64::from(v) / 255.0 * (n - 1.0)).clamp(0.0, n - 1.0);
    sorted[i as usize]
}

/// OKLab in f64 for the palette entries the shader compares against.
fn oklab(c: Rgb) -> [f64; 3] {
    let [r, g, b] = c.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

fn supported_algo(s: &Settings) -> Option<&'static str> {
    let key = s.algo.strip_prefix("ord:")?;
    tables::ORDERED.iter().find(|e| e.0 == key).map(|e| e.0)
}

fn finite(s: &Settings) -> bool {
    [
        s.bright, s.contrast, s.gamma, s.sat, s.noise, s.spread, s.bias, s.tvamt, s.ucr, s.htangle,
        s.htfreq, s.htink, s.htgain,
    ]
    .iter()
    .all(|v| v.is_finite())
        && s.gamma > 0.0
}

impl Gpu {
    /// `None` when there is no usable adapter. A software adapter counts: check
    /// [`Gpu::is_software`] if the CPU path would be preferable then.
    pub fn new() -> Option<Gpu> {
        pollster::block_on(async {
            let instance = wgpu::Instance::new(
                wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
            );
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    ..Default::default()
                })
                .await
                .ok()?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("grit-gpu"),
                    required_limits: adapter.limits(),
                    ..Default::default()
                })
                .await
                .ok()?;
            let mut gpu = Gpu::from_device(device, queue)?;
            gpu.adapter = Some(adapter.get_info());
            Some(gpu)
        })
    }

    /// Share an existing device (eframe's). `None` if it cannot run compute
    /// shaders.
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Option<Gpu> {
        let limits = device.limits();
        if limits.max_storage_buffers_per_shader_stage < 5
            || limits.max_compute_invocations_per_workgroup < 64
        {
            return None;
        }
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("grit-gpu"),
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if pollster::block_on(scope.pop()).is_some() {
            return None;
        }
        Some(Gpu {
            device,
            queue,
            pipeline,
            adapter: None,
            flagged: AtomicUsize::new(0),
        })
    }

    /// Adapter name and backend; `None` for a shared device.
    pub fn adapter_info(&self) -> Option<&wgpu::AdapterInfo> {
        self.adapter.as_ref()
    }

    /// True when [`Gpu::new`] landed on a CPU rasteriser such as llvmpipe.
    pub fn is_software(&self) -> bool {
        self.adapter
            .as_ref()
            .is_some_and(|a| a.device_type == wgpu::DeviceType::Cpu)
    }

    /// Pixels the last [`Gpu::process`] call had to redo on the CPU.
    pub fn last_flagged(&self) -> usize {
        self.flagged.load(Ordering::Relaxed)
    }

    /// Same result as `grit_core::process`, or `None` if unsupported (error
    /// diffusion, image mode with effects or grain, oversized grids, GPU
    /// failure) and the caller should use the CPU.
    pub fn process(&self, src: &Image, s: &Settings) -> Option<Image> {
        self.flagged.store(0, Ordering::Relaxed);
        if src.width == 0 || src.height == 0 || !finite(s) {
            return None;
        }
        let key = match s.mode {
            Mode::Dither => Some(supported_algo(s)?),
            Mode::Image => None,
        };
        // grain is one sequential PRNG stream and effects are not ported, so
        // either one moves adjust() to the CPU
        let cpu_adjust = s.noise != 0.0
            || Effect::ALL.iter().any(|&e| {
                let a = s.effect_amount(e);
                a != 0.0 && !a.is_nan()
            });
        if cpu_adjust && key.is_none() {
            return None;
        }

        let (w, h) = grit_core::grid_size(src.width, src.height, s);
        let n = w as usize * h as usize;
        let cmyk = key == Some("screen") && s.cmyk;
        let limits = self.device.limits();
        let largest = n as u64 * if cmyk { 16 } else { 4 };
        if largest > limits.max_storage_buffer_binding_size
            || largest > limits.max_buffer_size
            || w.div_ceil(8) > limits.max_compute_workgroups_per_dimension
            || h.div_ceil(8) > limits.max_compute_workgroups_per_dimension
        {
            return None;
        }

        let tv = adjust::temporal(s);
        let seed = (jsm::round(s.fxseed) as i64 + tv.seed) as u32;
        let mut input = grit_core::resize(src, w, h);
        if cpu_adjust {
            adjust::adjust(&mut input, s, seed);
            effects::effects(&mut input, s, seed);
        }

        let mut params = Params {
            w,
            h,
            tw: 1,
            th: 1,
            invert: u32::from(s.invert),
            sat: (s.sat / 100.0) as f32,
            ..Default::default()
        };

        let mut lut = vec![0.0f32; 512];
        if !cpu_adjust {
            params.adjust = if s.mono {
                2
            } else if s.sat / 100.0 != 1.0 {
                3
            } else {
                1
            };
            let mut ramp = Image::new(256, 1);
            for (i, p) in ramp.data.chunks_exact_mut(4).enumerate() {
                p.fill(i as u8);
            }
            adjust::adjust(&mut ramp, s, seed);
            let con = s.contrast / 100.0;
            let k = if con >= 0.0 {
                1.0 / (1.0 - con.min(0.99))
            } else {
                1.0 + con
            };
            for i in 0..256 {
                lut[i] = f32::from(ramp.data[i * 4]);
                let g =
                    jsm::round(255.0 * jsm::pow(i as f64 / 255.0, 1.0 / s.gamma)).clamp(0.0, 255.0);
                lut[256 + i] = ((g - 128.0) * k + 128.0 + s.bright * 2.55) as f32;
            }
        }

        let mut thr: Vec<f32> = vec![0.0];
        let mut pal_gpu: Vec<[f32; 4]> = vec![[0.0; 4]];
        let stage = match key {
            None => Stage::Pass,
            Some(_) if cmyk => {
                params.matching = 3;
                let gcr = s.ucr / 100.0;
                params.gcr = gcr as f32;
                let mut planes = vec![0.0f64; n * 4];
                for (plane, a) in planes.chunks_mut(n).zip([15.0, 75.0, 0.0, 45.0]) {
                    let screen = ordered::Screen::new(
                        (s.htangle + a) % 180.0,
                        s.htfreq,
                        s.htink,
                        s.htgain,
                        s.htshape,
                    );
                    plane.par_iter_mut().enumerate().for_each(|(i, v)| {
                        let t = screen.at((i % w as usize) as f64, (i / w as usize) as f64);
                        *v = (t - 0.5) * s.spread + 0.5;
                    });
                }
                thr = planes.iter().map(|&v| v as f32).collect();
                Stage::Cmyk { thr: planes, gcr }
            }
            Some(key) => {
                let mut pal = grit_core::current_palette(s);
                if pal.is_empty() {
                    pal = vec![[0; 3], [255; 3]];
                }
                let (tw, th, ox, oy, t) = thresholds(key, s, (w, h), (tv.ox, tv.oy), seed);
                (params.tw, params.th, params.ox, params.oy) = (tw, th, ox, oy);
                // by tone: match on a gray ramp, emit the palette entry of equal rank
                let tone = (s.palmap == PalMap::Luma).then(|| {
                    let mut sorted = pal.clone();
                    sorted.sort_by(|a, b| {
                        let l = |c: &Rgb| lum(c[0].into(), c[1].into(), c[2].into());
                        l(a).total_cmp(&l(b))
                    });
                    sorted
                });
                if let Some(sorted) = &tone {
                    let m = sorted.len();
                    pal = (0..m)
                        .map(|i| [jsm::round(i as f64 * 255.0 / 1f64.max(m as f64 - 1.0)) as u8; 3])
                        .collect();
                    params.tone = 1;
                }
                // spread follows the palette actually matched against
                let sp = s.spread * grit_core::step_guess(&pal);
                let bias = s.bias * 1.28 + tv.bias;
                let off: Vec<f64> = t.iter().map(|t| (t + tv.dt - 0.5) * sp + bias).collect();
                thr = off.iter().map(|&v| v as f32).collect();

                params.matching = match s.dist {
                    Distance::Fast => 1,
                    Distance::Perceptual => 2,
                };
                pal_gpu.clear();
                let mut seen = std::collections::HashSet::new();
                for &c in &pal {
                    // a repeated colour can never win, but would always tie
                    if !seen.insert(c) {
                        continue;
                    }
                    let m = match s.dist {
                        Distance::Fast => c.map(f64::from),
                        Distance::Perceptual => oklab(c),
                    };
                    let [r, g, b] = tone.as_ref().map_or(c, |t| tone_colour(t, c[0]));
                    let bits = u32::from_le_bytes([r, g, b, 0]);
                    pal_gpu.push([m[0] as f32, m[1] as f32, m[2] as f32, f32::from_bits(bits)]);
                }
                params.npal = pal_gpu.len() as u32;
                Stage::Ordered {
                    matcher: Matcher::new(&pal, s.dist),
                    off,
                    tone,
                }
            }
        };

        let mut out = self.dispatch(&params, &input, &lut, &thr, &pal_gpu)?;
        self.patch(&mut out, &input, s, &params, &stage);
        Some(out)
    }

    fn dispatch(
        &self,
        params: &Params,
        input: &Image,
        lut: &[f32],
        thr: &[f32],
        pal: &[[f32; 4]],
    ) -> Option<Image> {
        let dev = &self.device;
        let scope = dev.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let init = |contents: &[u8], usage| {
            dev.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let size = input.data.len() as u64;
        let buffer = |usage| {
            dev.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        let storage = wgpu::BufferUsages::STORAGE;
        let inputs = [
            init(bytemuck::bytes_of(params), wgpu::BufferUsages::UNIFORM),
            init(&input.data, storage),
            buffer(storage | wgpu::BufferUsages::COPY_SRC),
            init(bytemuck::cast_slice(lut), storage),
            init(bytemuck::cast_slice(thr), storage),
            init(bytemuck::cast_slice(pal), storage),
        ];
        let read = buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        let entries: Vec<_> = inputs
            .iter()
            .enumerate()
            .map(|(i, b)| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: b.as_entire_binding(),
            })
            .collect();
        let bind = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut enc = dev.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(params.w.div_ceil(8), params.h.div_ceil(8), 1);
        }
        enc.copy_buffer_to_buffer(&inputs[2], 0, &read, 0, size);
        self.queue.submit([enc.finish()]);
        if pollster::block_on(scope.pop()).is_some() {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        read.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        dev.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        rx.recv().ok()?.ok()?;
        let data = read.slice(..).get_mapped_range().ok()?.to_vec();
        Some(Image {
            width: params.w,
            height: params.h,
            data,
        })
    }

    /// Redo flagged pixels in f64 and restore the alpha channel.
    fn patch(&self, out: &mut Image, input: &Image, s: &Settings, p: &Params, stage: &Stage) {
        let mut ids = Vec::new();
        let mut redo = Vec::new();
        for (i, (o, src)) in out
            .data
            .chunks_exact_mut(4)
            .zip(input.data.chunks_exact(4))
            .enumerate()
        {
            if o[3] != 0 {
                ids.push(i);
                redo.extend_from_slice(src);
            }
            o[3] = src[3];
        }
        self.flagged.store(ids.len(), Ordering::Relaxed);
        if ids.is_empty() {
            return;
        }
        let mut redo = Image {
            width: ids.len() as u32,
            height: 1,
            data: redo,
        };
        if p.adjust != 0 {
            // no grain on this path, so pixel order does not matter
            adjust::adjust(&mut redo, s, 0);
        }
        let (w, n) = (p.w as usize, (p.w * p.h) as usize);
        redo.data
            .par_chunks_mut(4)
            .zip(ids.par_iter())
            .for_each(|(px, &i)| match stage {
                Stage::Pass => {}
                Stage::Ordered { matcher, off, tone } => {
                    let x = (i % w + p.ox as usize) % p.tw as usize;
                    let y = (i / w + p.oy as usize) % p.th as usize;
                    let off = off[y * p.tw as usize + x];
                    let mut c = [px[0], px[1], px[2]].map(f64::from);
                    if tone.is_some() {
                        c = [f64::from(jsm::clamp_u8(lum(c[0], c[1], c[2]))); 3];
                    }
                    let mut m = matcher.nearest(c[0] + off, c[1] + off, c[2] + off);
                    if let Some(sorted) = tone {
                        m = tone_colour(sorted, m[0]);
                    }
                    px[..3].copy_from_slice(&m);
                }
                Stage::Cmyk { thr, gcr } => {
                    let [r, g, b] = [px[0], px[1], px[2]].map(|c| f64::from(c) / 255.0);
                    let k = (1.0 - r.max(g).max(b)) * gcr;
                    let inv = 1.0 - k;
                    let sep = |v: f64| {
                        if inv > 0.001 {
                            (1.0 - v - k) / inv
                        } else {
                            0.0
                        }
                    };
                    let amt = [sep(r), sep(g), sep(b), k];
                    let on: [bool; 4] =
                        std::array::from_fn(|c| amt[c].clamp(0.0, 1.0) > thr[c * n + i]);
                    for c in 0..3 {
                        px[c] = if on[c] || on[3] { 0 } else { 255 };
                    }
                }
            });
        for (px, &i) in redo.data.chunks_exact(4).zip(&ids) {
            out.data[i * 4..i * 4 + 3].copy_from_slice(&px[..3]);
        }
    }
}

/// `(tile width, tile height, x offset, y offset, thresholds)` for a screen.
fn thresholds(
    key: &str,
    s: &Settings,
    (w, h): (u32, u32),
    (ox, oy): (i64, i64),
    seed: u32,
) -> (u32, u32, u32, u32, Vec<f64>) {
    if let Some(m) = ordered::matrix(key) {
        let wrap = |o: i64, n: usize| o.rem_euclid(n as i64) as u32;
        return (
            m.w as u32,
            m.h as u32,
            wrap(ox, m.w),
            wrap(oy, m.h),
            m.t.clone(),
        );
    }
    if key == "none" {
        return (1, 1, 0, 0, vec![0.5]);
    }
    let (wu, n) = (w as usize, w as usize * h as usize);
    let t = if key == "white" {
        let mut rnd = Mulberry::new(seed);
        (0..n).map(|_| rnd.next()).collect()
    } else {
        // function screens are evaluated in f64 here, not in the shader
        let screen = (key == "screen")
            .then(|| ordered::Screen::new(s.htangle, s.htfreq, s.htink, s.htgain, s.htshape));
        (0..n)
            .into_par_iter()
            .map(|i| {
                let (x, y) = ((i % wu) as i64 + ox, (i / wu) as i64 + oy);
                match &screen {
                    Some(ht) => ht.at(x as f64, y as f64),
                    None => ordered::threshold_fn(key, x, y, wu, h as usize),
                }
            })
            .collect()
    };
    (w, h, 0, 0, t)
}
