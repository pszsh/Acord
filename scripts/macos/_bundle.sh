#!/usr/bin/env bash

app_icon() {
    local icns="$ROOT/build/AppIcon.icns"
    [ -f "$icns" ] && [ "$ROOT/assets/Acord.svg" -ot "$icns" ] && return 0
    command -v rsvg-convert >/dev/null || { echo "ERROR: rsvg-convert missing (brew install librsvg)" >&2; exit 1; }
    local iconset="$ROOT/build/AppIcon.iconset"
    rm -rf "$iconset"
    mkdir -p "$iconset"
    local size
    for size in 16 32 128 256 512; do
        rsvg-convert --width="$size" --height="$size" "$ROOT/assets/Acord.svg" -o "$iconset/icon_${size}x${size}.png"
        rsvg-convert --width="$((size * 2))" --height="$((size * 2))" "$ROOT/assets/Acord.svg" -o "$iconset/icon_${size}x${size}@2x.png"
    done
    iconutil -c icns "$iconset" -o "$icns"
    rm -rf "$iconset"
}

bundle_preview() {
    local binary="$1" appex="$2"
    mkdir -p "$appex/Contents/MacOS"
    cp "$ROOT/macos/AcordPreview.plist" "$appex/Contents/Info.plist"
    cp "$binary" "$appex/Contents/MacOS/AcordPreview"
    codesign --force --sign - --entitlements "$ROOT/macos/AcordPreview.entitlements" "$appex"
}

bundle_app() {
    local binary="$1" preview="$2" app="$3"
    app_icon
    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/PlugIns"
    cp "$ROOT/macos/Info.plist" "$app/Contents/Info.plist"
    cp "$ROOT/build/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
    cp "$binary" "$app/Contents/MacOS/Acord"
    bundle_preview "$preview" "$app/Contents/PlugIns/AcordPreview.appex"
    codesign --force --sign - "$app"
}
