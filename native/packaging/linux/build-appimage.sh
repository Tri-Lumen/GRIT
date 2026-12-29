#!/usr/bin/env bash
# build-appimage.sh BINARY LICENSES_DIR VERSION OUT_DIR
# APPIMAGETOOL may point at an appimagetool; otherwise it must be on PATH.
set -euo pipefail
umask 022
[ $# -eq 4 ] || { echo "usage: $0 binary licenses-dir version out-dir" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=common.sh
. "$here/common.sh"
dir=$(mktemp -d); trap 'rm -rf "$dir"' EXIT
app="$dir/GRIT.AppDir"
install_tree "$app" "$1" "$2"
cp "$here/GRIT.desktop" "$app/"
cp "$here/../icons/grit-256.png" "$app/grit-app.png"
ln -s grit-app.png "$app/.DirIcon"
ln -s usr/bin/grit-app "$app/AppRun"
chmod 755 "$app"
mkdir -p "$4"
# no FUSE on CI runners
ARCH=$(uname -m) APPIMAGE_EXTRACT_AND_RUN=1 \
    "${APPIMAGETOOL:-appimagetool}" --no-appstream "$app" "$4/GRIT-$3-$(uname -m).AppImage"
