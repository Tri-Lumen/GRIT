# grit-ofx: GRIT dithering as an OpenFX plug-in

An OpenFX image effect (`app.grit.Dither`, shown as **GRIT Dither** in the
**GRIT** group) running the same engine as the app, `grit-core`.

## Build and bundle

```bash
cd native
cargo test -p grit-ofx                 # Linux; needs a C compiler
crates/grit-ofx/bundle.sh              # -> target/ofx/GritDither.ofx.bundle
```

```
GritDither.ofx.bundle/
  Contents/
    Info.plist                  used by macOS
    <arch>/GritDither.ofx       Linux-x86-64, Linux-aarch64, MacOS, Win64 or Win-arm64ec
    Resources/OpenFX-LICENSE.md
```

`bundle.sh` packages for the machine it runs on (use Git Bash on Windows). For
a universal macOS binary, build both targets, join them with `lipo`, and pass
the result as `LIBRARY=<path>`. Distributed macOS builds also need signing and
notarising, which the script does not do.

## Install

Copy the whole `.ofx.bundle` directory, then restart the host.

| OS | Directory |
|---|---|
| Windows | `C:\Program Files\Common Files\OFX\Plugins\` |
| macOS | `/Library/OFX/Plugins/` |
| Linux | `/usr/OFX/Plugins/` |

Hosts also search the directories in `OFX_PLUGIN_PATH` (`;` separated on
Windows, `:` elsewhere). DaVinci Resolve lists the effect under OpenFX in the
Effects library; Natron has its own plug-in path setting as well.

## Parameters

| Parameter | Notes |
|---|---|
| Algorithm | Every `grit-core` algorithm |
| Cell size (px) | In full-resolution pixels; follows the host's proxy/render scale |
| Grid columns | 0 = off. Otherwise picks the whole-pixel cell size closest to this many columns |
| Palette, Ink, Paper, Levels | Ink/Paper drive the two-tone palette; Levels drives it and grayscale |
| Monochrome, Brightness, Contrast, Gamma, Saturation, Invert, Grain | Applied before dithering |
| Strength | Error-diffusion amount; pattern spread for ordered algorithms |
| Serpentine scan | Error diffusion only |
| Animation, Animation amount | Varies the dither by frame number. For moving grain: Grain above 0 and Animation = Animated noise |
| Seed | Grain and white noise |

## Behaviour worth knowing

- **Depths:** 8-bit, 16-bit and float RGBA. The engine works in 8-bit, so
  higher depths are quantised to 8-bit on the way in and float values are
  clipped to 0..1. Alpha passes through at full resolution.
- **Colour space:** pixel values are used as the host supplies them. The looks
  assume display-referred (sRGB / Rec.709-like) values, not scene-linear.
- **Whole frames:** error diffusion depends on every earlier pixel, so tiling is
  off and each render dithers the whole source, whatever window was asked for.
  It runs on the CPU.
- **Temporal stability:** error-diffusion patterns change wherever the picture
  does, which can shimmer on video. Ordered and blue-noise algorithms are steadier.
- **Palettes with no pure black or white:** as in the app, error diffusion does
  not clamp its accumulated error. A large black area with a lifted ink (or a
  large white area with a tinted paper) can swallow small detail that follows
  it, for example under letterbox bars. Ordered algorithms do not do this.
- **Not included:** the app's effect stack, CMYK and halftone screen settings,
  and the extracted-from-image palette.
- **Saved projects** store algorithm and palette as list positions. Their order
  is frozen in `src/params.rs`; a test fails until new engine entries are
  appended there.

## Testing

`tests/mock_host.c` is a small host compiled against the real headers. It loads
the built plug-in, runs load, describe, describeInContext, createInstance, the
clip preference and region actions, and render, and rejects unknown property
names, type mismatches, unreleased images and stray writes. `tests/host.rs`
compares its output with `grit-core`.

The bundle has also been loaded and rendered in the OpenFX project's
`HostSupport` sample host (`hostDemo`, patched to select this plug-in and to
return parameter defaults). **It has not been tried in DaVinci Resolve, Natron,
Nuke or any other shipping host, and has only been built and run on Linux x86-64.**

## Licence

`third_party/openfx/` holds unmodified headers from
[AcademySoftwareFoundation/openfx](https://github.com/AcademySoftwareFoundation/openfx)
(commit `aace78e`), BSD 3-Clause; the text is in `third_party/openfx/LICENSE.md`
and is copied into the bundle. A binary distribution must keep it.
