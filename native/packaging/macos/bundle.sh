#!/usr/bin/env bash
# bundle.sh BINARY LICENSES_DIR VERSION OUT_DIR
# Signs with a Developer ID and notarises when the variables below are set;
# otherwise ad-hoc signs (Apple silicon refuses to run unsigned code).
set -euo pipefail
[ $# -eq 4 ] || { echo "usage: $0 binary licenses-dir version out-dir" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
version=$3
work=$(mktemp -d)
keychain="$work/signing.keychain-db"
cleanup() {
    if [ -f "$keychain" ]; then security delete-keychain "$keychain" || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

app="$work/dmg/GRIT.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$4"
install -m755 "$1" "$app/Contents/MacOS/grit-app"
strip -x "$app/Contents/MacOS/grit-app"
sed "s/@NUMERIC@/${version%%-*}/g" "$here/Info.plist" > "$app/Contents/Info.plist"
cp "$here/../icons/grit.icns" "$app/Contents/Resources/"
cp -R "$2" "$app/Contents/Resources/licenses"
cp -R "$2" "$work/dmg/Third-party licences"
ln -s /Applications "$work/dmg/Applications"

identity=-
sign_args=()
if [ -n "${MACOS_CERTIFICATE_P12_BASE64:-}" ] && [ -n "${MACOS_CERTIFICATE_PASSWORD:-}" ] \
        && [ -n "${MACOS_SIGNING_IDENTITY:-}" ]; then
    pass=$(openssl rand -hex 24)
    printf '%s' "$MACOS_CERTIFICATE_P12_BASE64" | base64 --decode > "$work/cert.p12"
    security create-keychain -p "$pass" "$keychain"
    security set-keychain-settings "$keychain"
    security unlock-keychain -p "$pass" "$keychain"
    security import "$work/cert.p12" -k "$keychain" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
    security set-key-partition-list -S apple-tool:,apple: -s -k "$pass" "$keychain" > /dev/null
    # codesign only finds identities in keychains on the search list
    old=$(security list-keychains -d user | tr -d '"')
    # shellcheck disable=SC2086
    security list-keychains -d user -s "$keychain" $old
    identity=$MACOS_SIGNING_IDENTITY
    sign_args=(--options runtime --timestamp)
else
    echo "macOS signing secrets not set: ad-hoc signature, not notarised"
fi
codesign --force --sign "$identity" ${sign_args[@]+"${sign_args[@]}"} "$app"
codesign --verify --strict "$app"

dmg="$4/GRIT-$version-macos-universal.dmg"
hdiutil create -volname GRIT -srcfolder "$work/dmg" -ov -format UDZO "$dmg"

if [ "$identity" != - ]; then
    codesign --force --sign "$identity" --timestamp "$dmg"
    if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_APP_PASSWORD:-}" ]; then
        xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" \
            --password "$APPLE_APP_PASSWORD" --wait
        # stapler fails unless the submission was accepted
        xcrun stapler staple "$dmg"
    else
        echo "notarisation secrets not set: signed but not notarised"
    fi
fi
