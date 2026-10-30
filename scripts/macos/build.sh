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

export MACOSX_DEPLOYMENT_TARGET=14.0

echo "Building Rust workspace (release)..."
cargo build --release -p acord-shell

bundle_app "$CARGO_TARGET_DIR/release/acord" "$APP"

echo "Built: $APP"
