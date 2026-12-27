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
| `grit-app` | The window and the clip exporter |

## Not yet ported or built

- Subject, person, face and pose detection (needs a choice of models to bundle).
- ASCII mode, the look presets, preset JSON, history/undo, command palette.
- Installers and code signing.
- Windows and macOS have only the CI workflow; nothing has been run on them here.
