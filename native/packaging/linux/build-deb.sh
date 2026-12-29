#!/usr/bin/env bash
# build-deb.sh BINARY LICENSES_DIR VERSION OUT_DIR
set -euo pipefail
umask 022
[ $# -eq 4 ] || { echo "usage: $0 binary licenses-dir version out-dir" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=common.sh
. "$here/common.sh"
arch=$(dpkg --print-architecture)
version=${3/-/\~}   # 1.0.0-rc1 must sort before 1.0.0
root=$(mktemp -d); trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
install_tree "$root" "$1" "$2"

# the oldest glibc that has every symbol version the binary asks for
glibc=$(objdump -T "$root/usr/bin/grit-app" | grep -o 'GLIBC_[0-9.]*' | cut -d_ -f2 | sort -Vu | tail -1)
# ALSA is linked (not dlopen'ed), and only in builds that include MIDI input.
alsa=
if objdump -p "$root/usr/bin/grit-app" | grep -q 'NEEDED.*libasound\.so'; then
    alsa=', libasound2t64 | libasound2'
fi
# The window, GL and keyboard libraries are dlopen'ed, so nothing can detect them.
mkdir -p "$root/DEBIAN" "$4"
cat > "$root/DEBIAN/control" <<CTL
Package: grit-app
Version: $version
Architecture: $arch
Maintainer: GRIT maintainers <noreply@users.noreply.github.com>
Section: graphics
Priority: optional
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libgl1, libegl1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxrandr2$alsa
Recommends: ffmpeg, libvulkan1, mesa-vulkan-drivers, xdg-desktop-portal, xdg-desktop-portal-gtk | xdg-desktop-portal-backend
Description: GRIT image dithering and ASCII art
 Dithers images and video to limited palettes and renders them as ASCII art.
 FFmpeg is needed for video, audio and HEIC/AVIF files.
CTL
dpkg-deb --root-owner-group -Zxz --build "$root" "$4/grit-app_${version}_${arch}.deb"
