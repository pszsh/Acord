#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
source "$ROOT/scripts/_build-dirs.sh"
source "$ROOT/scripts/macos/_bundle.sh"
cd "$ROOT"

case "$(uname -s)" in
    Darwin) ;;
    *) echo "wrong platform: $(uname -s) — use cargo xtask build" >&2; exit 1;;
esac

APP="$ROOT/build/bin/Acord.app"

TOOLS=""
for package in ${ACORD_TOOL_PACKAGES:-}; do TOOLS="$TOOLS -p $package"; done

echo "Building Rust workspace (release)..."
cargo build --release -p acord-shell -p acord-quicklook $TOOLS

bundle_app "$CARGO_TARGET_DIR/release/acord" "$CARGO_TARGET_DIR/release/acord-preview" "$APP"

echo "Built: $APP"
