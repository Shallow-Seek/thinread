#!/bin/sh
# Builds dist/Thinread.app: the release reader, an icon made from
# assets/icons/logo.png and an Info.plist that registers PDF and DjVu files.
# Usage: packaging/macos/build-app.sh [--debug]
set -eu
cd "$(dirname "$0")/../.."

profile=release
if [ "${1:-}" = "--debug" ]; then
    profile=debug
    cargo build --locked
else
    cargo build --locked --release
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
app=dist/Thinread.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/thinread" "$app/Contents/MacOS/thinread"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"

iconset=$(mktemp -d)/Thinread.iconset
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/icons/logo.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    if [ "$double" -le 512 ]; then
        sips -z "$double" "$double" assets/icons/logo.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
    else
        cp assets/icons/logo.png "$iconset/icon_${size}x${size}@2x.png"
    fi
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Thinread.icns"
rm -rf "$(dirname "$iconset")"

# Ad-hoc signature, so Apple Silicon runs it and Finder accepts it locally.
codesign --force --sign - "$app"
# Tell Launch Services about the new bundle so Open With lists it.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$app" || true
echo "Built $app ($version, $profile)"
