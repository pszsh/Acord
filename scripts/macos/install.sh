#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
source "$ROOT/scripts/_build-dirs.sh"
cd "$ROOT"

case "$(uname -s)" in
    Darwin) ;;
    *) echo "wrong platform: $(uname -s) — use cargo xtask install" >&2; exit 1;;
esac

DEST="/Applications/Acord.app"

bash "$ROOT/scripts/macos/build.sh"

# kill running instance
pkill -f "Acord.app/Contents/MacOS/Acord" 2>/dev/null || true
sleep 0.5

echo "Installing to $DEST..."
rm -rf "$DEST"
cp -R "$ROOT/build/bin/Acord.app" "$DEST"
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$DEST"

echo "Installed: $DEST"
