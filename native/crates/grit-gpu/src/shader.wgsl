// One pass: optional adjust(), then nearest-palette ordered dither or CMYK
// screening. f32 cannot reproduce the CPU's f64 rounding at decision
// boundaries, so any pixel within an error margin of one is flagged in the
// output alpha byte and recomputed on the CPU.

struct Params {
    w: u32, h: u32,
    adjust: u32,   // 0 none, 1 per-channel table, 2 mono, 3 saturation
    matching: u32, // 0 none, 1 rgb, 2 oklab, 3 cmyk
    tw: u32, th: u32, ox: u32, oy: u32,
    npal: u32, tone: u32, invert: u32, _pad: u32,
    sat: f32, gcr: f32, _pad2: f32, _pad3: f32,
}

@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> src: array<u32>;
@group(0) @binding(2) var<storage, read_write> dst: array<u32>;
// [0..256] exact result for r=g=b pixels (or per channel), [256..512] pre-mix values
@group(0) @binding(3) var<storage, read> lut: array<f32>;
// dither offsets, or four CMYK threshold planes
@group(0) @binding(4) var<storage, read> thr: array<f32>;
// xyz: match coordinates, w: output colour bits
@group(0) @binding(5) var<storage, read> pal: array<vec4<f32>>;

var<private> flag: bool;

fn adjust(c: vec3<u32>) -> vec3<u32> {
    if (p.adjust == 1u || (c.r == c.g && c.g == c.b)) {
        return vec3<u32>(u32(lut[c.r]), u32(lut[c.g]), u32(lut[c.b]));
    }
    let a = vec3<f32>(lut[256u + c.r], lut[256u + c.g], lut[256u + c.b]);
    let l = 0.299 * a.r + 0.587 * a.g + 0.114 * a.b;
    var v = vec3<f32>(l);
    if (p.adjust == 3u) { v = vec3<f32>(l) + (a - vec3<f32>(l)) * p.sat; }
    if (p.invert != 0u) { v = vec3<f32>(255.0) - v; }
    let mag = max(max(abs(a.r), abs(a.g)), abs(a.b)) * (1.0 + abs(p.sat));
    let eps = 1e-3 + mag * 1e-6;
    let near = abs(fract(v) - vec3<f32>(0.5)) < vec3<f32>(eps);
    let inside = (v > vec3<f32>(-1.0)) & (v < vec3<f32>(256.0));
    if (any(near & inside)) { flag = true; }
    // round() is ties-to-even, as Uint8ClampedArray
    return vec3<u32>(clamp(round(v), vec3<f32>(0.0), vec3<f32>(255.0)));
}

fn linear(c: f32) -> f32 {
    let u = c / 255.0;
    if (u <= 0.04045) { return u / 12.92; }
    return pow((u + 0.055) / 1.055, 2.4);
}

fn cube_root(x: f32) -> f32 {
    if (x <= 0.0) { return 0.0; }
    let y = pow(x, 1.0 / 3.0);
    return y - (y * y * y - x) / (3.0 * y * y);
}

fn oklab(q: vec3<f32>) -> vec3<f32> {
    let c = clamp(q, vec3<f32>(0.0), vec3<f32>(255.0));
    let r = linear(c.r);
    let g = linear(c.g);
    let b = linear(c.b);
    let l = cube_root(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
    let m = cube_root(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
    let s = cube_root(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
    return vec3<f32>(
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s);
}

fn nearest(query: vec3<f32>, off: f32) -> u32 {
    var q = query;
    var weight = vec3<f32>(0.299, 0.587, 0.114);
    var dq = 3e-4 + abs(off) * 3e-7;
    var floor_tol = 1e-6;
    if (p.matching == 2u) {
        q = oklab(query);
        weight = vec3<f32>(1.0);
        dq = 3e-5;
        floor_tol = 1e-8;
    }
    var best = 0u;
    var d1 = 3.0e38;
    var d2 = 3.0e38;
    for (var i = 0u; i < p.npal; i++) {
        let e = q - pal[i].xyz;
        let d = dot(e * e, weight);
        if (d < d1) {
            d2 = d1;
            d1 = d;
            best = i;
        } else if (d < d2) {
            d2 = d;
        }
    }
    if (p.npal > 1u && d2 - d1 <= 4.0 * sqrt(d2) * dq + d2 * 4e-6 + floor_tol) { flag = true; }
    return bitcast<u32>(pal[best].w);
}

fn cmyk(c: vec3<u32>, i: u32) -> u32 {
    let v = vec3<f32>(c) / 255.0;
    let k = (1.0 - max(max(v.r, v.g), v.b)) * p.gcr;
    let inv = 1.0 - k;
    var sep = vec3<f32>(0.0);
    if (inv > 0.001) { sep = (vec3<f32>(1.0 - k) - v) / inv; }
    if (abs(inv - 0.001) < 1e-5) { flag = true; }
    let amt = clamp(vec4<f32>(sep, k), vec4<f32>(0.0), vec4<f32>(1.0));
    let n = p.w * p.h;
    let t = vec4<f32>(thr[i], thr[n + i], thr[2u * n + i], thr[3u * n + i]);
    let tol = 2e-5 + 3e-6 / max(inv, 0.001);
    if (any(abs(amt - t) <= vec4<f32>(tol))) { flag = true; }
    let on = amt > t;
    var out = 0u;
    if (!(on.x || on.w)) { out |= 0xffu; }
    if (!(on.y || on.w)) { out |= 0xff00u; }
    if (!(on.z || on.w)) { out |= 0xff0000u; }
    return out;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let word = src[i];
    var c = vec3<u32>(word & 0xffu, (word >> 8u) & 0xffu, (word >> 16u) & 0xffu);
    flag = false;
    if (p.adjust != 0u) { c = adjust(c); }
    var out = c.r | (c.g << 8u) | (c.b << 16u);
    if (p.matching == 3u) {
        out = cmyk(c, i);
    } else if (p.matching != 0u) {
        if (p.tone != 0u) {
            let n = 299u * c.r + 587u * c.g + 114u * c.b;
            if (n % 1000u == 500u) { flag = true; }
            c = vec3<u32>((n + 500u) / 1000u);
        }
        let off = thr[((id.y + p.oy) % p.th) * p.tw + (id.x + p.ox) % p.tw];
        out = nearest(vec3<f32>(c) + vec3<f32>(off), off);
    }
    if (flag) { out |= 0x01000000u; }
    dst[i] = out;
}
