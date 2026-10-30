#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
source "$ROOT/scripts/_build-dirs.sh"
source "$ROOT/scripts/macos/_bundle.sh"
cd "$ROOT"

case "$(uname -s)" in
    Darwin) ;;
    *) echo "wrong platform: $(uname -s) — use cargo xtask build-universal" >&2; exit 1;;
esac

APP="$ROOT/build/bin/Acord.app"
export MACOSX_DEPLOYMENT_TARGET=14.0

echo "Building Rust workspace (Universal)..."
rustup target add aarch64-apple-darwin x86_64-apple-darwin

cargo build --release -p acord-shell --target aarch64-apple-darwin
cargo build --release -p acord-shell --target x86_64-apple-darwin

mkdir -p "$CARGO_TARGET_DIR/universal"
lipo -create \
  "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/acord" \
  "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/acord" \
  -output "$CARGO_TARGET_DIR/universal/acord"

bundle_app "$CARGO_TARGET_DIR/universal/acord" "$APP"

echo "Built Universal App: $APP"
