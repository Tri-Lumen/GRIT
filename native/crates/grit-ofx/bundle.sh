#!/usr/bin/env bash
# Build the plug-in and assemble GritDither.ofx.bundle.
#
#   bundle.sh [output-dir]            default: native/target/ofx
#
# TARGET=<triple>  cross-compile for another target
# LIBRARY=<path>   package an already built library (e.g. a lipo'd universal
#                  binary on macOS) instead of building one
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workspace="$(cd "$here/../.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-$workspace/target}"
out="${1:-$target_dir/ofx}"
name=GritDither
triple="${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}"

case "$triple" in
  x86_64-*linux*)    arch=Linux-x86-64;  lib=libgrit_ofx.so ;;
  aarch64-*linux*)   arch=Linux-aarch64; lib=libgrit_ofx.so ;;
  *apple-darwin)     arch=MacOS;         lib=libgrit_ofx.dylib ;;
  x86_64-*windows*)  arch=Win64;         lib=grit_ofx.dll ;;
  arm64ec-*windows*) arch=Win-arm64ec;   lib=grit_ofx.dll ;;
  *) echo "no OFX architecture folder for $triple" >&2; exit 1 ;;
esac

if [ -z "${LIBRARY:-}" ]; then
  (cd "$workspace" && cargo build --release -p grit-ofx ${TARGET:+--target "$TARGET"})
  LIBRARY="$target_dir/${TARGET:+$TARGET/}release/$lib"
fi

bundle="$out/$name.ofx.bundle"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/$arch" "$bundle/Contents/Resources"
cp "$LIBRARY" "$bundle/Contents/$arch/$name.ofx"
cp "$here/third_party/openfx/LICENSE.md" "$bundle/Contents/Resources/OpenFX-LICENSE.md"
cp "$workspace/../LICENSE" "$bundle/Contents/Resources/LICENSE"
cp "$here/LICENSE-EXCEPTION.md" "$bundle/Contents/Resources/"

version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$workspace/Cargo.toml" | head -n1)"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>$name.ofx</string>
  <key>CFBundleIdentifier</key><string>app.grit.Dither</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundlePackageType</key><string>BNDL</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleDevelopmentRegion</key><string>English</string>
</dict>
</plist>
PLIST
echo "$bundle"
