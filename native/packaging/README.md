# Packaging the native app

`.github/workflows/package.yml` builds the installers. It runs by hand (Actions
tab, once the workflow is on the default branch), on `v*` tags, and on pull
requests that touch this folder or the workflow. Results are workflow
artifacts; nothing is attached to a release or published.

| Platform | Output |
|---|---|
| Windows x64 | `GRIT-<version>-windows-x64-setup.exe` (Inno Setup, per-user by default) |
| macOS 11+ | `GRIT-<version>-macos-universal.dmg` holding `GRIT.app` |
| Linux x86_64 | `grit-app_<version>_amd64.deb`, `GRIT-<version>-x86_64.AppImage` |

The version comes from a `v1.2.3` tag, otherwise from `native/Cargo.toml`.

## Signing secrets

Add these under Settings, Secrets and variables, Actions. Without them the
build still succeeds. Pull request builds are never signed.

### macOS

Signing needs an Apple Developer Program membership and all of the first three;
notarisation also needs the last three.

| Secret | Value |
|---|---|
| `MACOS_CERTIFICATE_P12_BASE64` | "Developer ID Application" certificate with its private key, exported as `.p12`, then `base64 -i cert.p12` |
| `MACOS_CERTIFICATE_PASSWORD` | password set on that `.p12` |
| `MACOS_SIGNING_IDENTITY` | e.g. `Developer ID Application: Your Name (TEAMID1234)` |
| `APPLE_ID` | Apple ID e-mail used for notarisation |
| `APPLE_TEAM_ID` | the ten-character team ID |
| `APPLE_APP_PASSWORD` | an app-specific password for that Apple ID (account.apple.com) |

Without them the app is ad-hoc signed, and on first launch users must allow it
under System Settings, Privacy & Security ("Open Anyway").

### Windows

| Secret | Value |
|---|---|
| `WINDOWS_CERTIFICATE_PFX_BASE64` | code-signing certificate and key as `.pfx`, base64 encoded |
| `WINDOWS_CERTIFICATE_PASSWORD` | password of the `.pfx` |

This signs the program and the installer (not the generated uninstaller).
Certificates issued since mid-2023 usually keep the key on a hardware token or
cloud service and cannot be exported as `.pfx`; those need the signing step in
`windows/sign.ps1` replaced with the vendor's tool. Without signing, SmartScreen
warns on first run.

### Linux

Nothing to add; the packages are not signed.

## FFmpeg

Not bundled. The app finds `ffmpeg` on `PATH` and its onboarding says how to
install it. The macOS bundle sets `PATH` in `Info.plist` so Homebrew and
MacPorts installs are found when launched from Finder. The `.deb` recommends it.

## Licences

`licenses.py` collects, per target, the licences of the bundled fonts and models
and of every linked Rust crate. Every package installs that folder:

- Windows: `licenses\` in the install folder
- macOS: `GRIT.app/Contents/Resources/licenses` and at the top of the `.dmg`
- Linux: `/usr/share/doc/grit-app/licenses` (inside the AppImage too)

Crates that ship no licence file get the standard text for their declared
licence with their listed authors. The script fails if it has no text to use.

To decide before distributing: `rawler` (RAW decoding) is **LGPL-2.1** and is
linked statically. LGPL section 6 then requires that recipients can rebuild the
app against a modified `rawler`, in practice by making GRIT's source (or object
files) available to them. Shipping the licence text alone does not satisfy that.
The alternative is to turn off `grit-input`'s `raw` feature (a change to
`grit-app`'s dependency line), which drops RAW support.

## Icon

`icons/make_icons.py` draws it (needs Pillow) and writes the committed PNG, ICO
and ICNS files. The installers and shortcuts use it. Two things would need a
change in `grit-app`, not here: embedding it in the `.exe` itself, and setting
the running window's icon on Windows and Linux/X11.

## Building locally (Linux)

```bash
cd native
cargo build --release --locked -p grit-app
python3 packaging/licenses.py /tmp/licenses x86_64-unknown-linux-gnu
bash packaging/linux/build-deb.sh target/release/grit-app /tmp/licenses 0.1.0 dist
bash packaging/linux/build-appimage.sh target/release/grit-app /tmp/licenses 0.1.0 dist   # needs appimagetool, desktop-file-utils
```

A `.deb` built locally requires the glibc of the machine that built it; CI
builds on Ubuntu 22.04.

## Releases and the updater

Pushing a tag `vX.Y.Z` attaches the installers and `SHA256SUMS` to the release.
The app downloads an update only if that list is signed with the project's
Ed25519 key. To set the key up once, on your own computer:

    openssl genpkey -algorithm ed25519 -out grit-update.pem
    openssl pkey -in grit-update.pem -pubout -outform DER | tail -c 32 | base64

Put the second command's output in `crates/grit-update/release-key.pub` and
commit it. Put the whole of `grit-update.pem` in the repository secret
`UPDATE_SIGNING_KEY`, keep a copy offline and never commit it. Without a key the
app only says that a new version exists and links to it. Losing the key means
users have to install one release by hand.

The native app's first tag must be above its current version (0.1.0).
