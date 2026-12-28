# shellcheck shell=bash
# Sourced by the Linux builders: lays out /usr under $1.
install_tree() {  # root binary licenses-dir
    local here root=$1 size
    here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
    install -Dm755 "$2" "$root/usr/bin/grit-app"
    strip "$root/usr/bin/grit-app"
    install -Dm644 "$here/GRIT.desktop" "$root/usr/share/applications/GRIT.desktop"
    for size in 16 24 32 48 64 128 256 512; do
        install -Dm644 "$here/../icons/grit-$size.png" \
            "$root/usr/share/icons/hicolor/${size}x${size}/apps/grit-app.png"
    done
    mkdir -p "$root/usr/share/doc/grit-app"
    cp -r "$3" "$root/usr/share/doc/grit-app/licenses"
    cp "$3/THIRD-PARTY.md" "$root/usr/share/doc/grit-app/copyright"
    chmod -R u=rwX,go=rX "$root/usr"
}
