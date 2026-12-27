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
| `grit-app` | The window and the clip exporter |

## Not yet wired into the window

`grit-detect`, `grit-input`, `grit-ascii`, `grit-tone`, `grit-system` and
`grit-theme` are built and tested but the window does not use them yet. That
happens with the UI rebuild; see `../design/prototype/`.

## Not built

- The new layout, onboarding, installers and code signing.
