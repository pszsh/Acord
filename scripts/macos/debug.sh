#!/usr/bin/env bash
set -euo pipefail


ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
source "$ROOT/scripts/_build-dirs.sh"
source "$ROOT/scripts/macos/_bundle.sh"
cd "$ROOT"

case "$(uname -s)" in
    Darwin) ;;
    *) echo "wrong platform: $(uname -s) — use cargo xtask debug" >&2; exit 1;;
esac

APP="$ROOT/build/bin/Acord.app"

export RUST_BACKTRACE=1

echo "Building Rust workspace (debug)..."
cargo build -p acord-shell -p acord-quicklook

bundle_app "$CARGO_TARGET_DIR/debug/acord" "$CARGO_TARGET_DIR/debug/acord-preview" "$APP"

pkill -f "Acord.app/Contents/MacOS/Acord" 2>/dev/null || true
sleep 0.3

echo
echo "Launching $APP/Contents/MacOS/Acord — Rust panics will print below."
echo "(Ctrl+C to exit, or quit Acord normally.)"
echo "----------------------------------------------------------"
exec "$APP/Contents/MacOS/Acord"
