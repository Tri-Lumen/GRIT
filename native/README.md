# GRIT native

Rust + wgpu/egui rewrite of GRIT. `../index.html` is still the complete tool and
the reference for the dither pipeline.

```bash
cargo run --release -p grit-app                      # window
cargo run --release -p grit-app -- photo.jpg         # window, with a file
cargo run --release -p grit-app -- --render testcard out.png   # headless (.svg: overlay only)
cargo test --release --workspace
```

Video, audio and MP4/GIF export need `ffmpeg` and `ffprobe` on PATH (or
`GRIT_FFMPEG`). MP4 needs a build with `libx264`.

Linux also needs `libxkbcommon-x11-0` and a Vulkan or GL driver.

| Crate | Contents |
|---|---|
| `grit-types` | Image, blend modes, vector primitives |
| `grit-core` | Dither pipeline ported from `index.html`, checked against goldens made by the JS |
| `grit-geom` | Contour analysis and the geometry overlay layers, PNG and SVG rendering |
| `grit-fx` | Print and source effects |
| `grit-gpu` | Compute-shader path for the parallel parts of the dither pipeline |
| `grit-media` | ffmpeg-based audio analysis, video reading, encoding, output formats |
| `grit-detect` | On-device faces, mesh, person mask, pose and objects (bundled models, see its `MODELS.md`) |
| `grit-input` | RAW and other still formats. RAW uses `rawler` (LGPL-2.1) behind the `raw` feature |
| `grit-ascii` | ASCII mode, the 47 looks and settings JSON |
| `grit-tone` | Histogram, levels and curves |
| `grit-system` | OS light/dark and accent colour |
| `grit-theme` | The four interface styles and the animated change between them |
| `grit-doc` | The layer stack and masks |
| `grit-anim` | Keyframes and modulation |
| `grit-print` | Spot-colour separations, pen-plotter vectors, palette files |
| `grit-live` | Camera, microphone, MIDI and OSC input |
| `grit-share` | Spout, Syphon and virtual-camera output |
| `grit-update` | Signed updates from GitHub releases |
| `grit-ofx` | OpenFX plugin for video editors |
| `grit-app` | The window and the clip exporter |

## The window

Presets, snapshots and history on the left, the picture in the middle, histogram,
layers, mask and settings on the right, open files along the bottom. The first
launch runs onboarding.

Layers are applied bottom to top: levels and curves, dither, ASCII, print
effects, geometry, detection, separations and plotter. Each has opacity, a blend
mode and a mask made of gradient, radial, brush, luminance, colour, subject and
depth parts. Layers, masks, snapshots and animation are saved in `.grit` files,
and the last session is restored at launch.

## Command line

    grit-app --render <input|testcard> <out.png|out.svg> [document.grit]
    grit-app --watch <in folder> <out folder> [document.grit]
    grit-app --style mac --mode light --demo --screenshot out.png

## Not verified on hardware

Spout, Syphon and virtual-camera output, camera, microphone and MIDI capture,
the OpenFX plugin in a shipping host, and GPU rendering on a real GPU.
Installers and code signing are described in `packaging/README.md`; the OpenFX
bundle in `crates/grit-ofx/README.md`.
