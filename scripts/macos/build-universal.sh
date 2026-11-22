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

echo "Building Rust workspace (Universal)..."
rustup target add aarch64-apple-darwin x86_64-apple-darwin

cargo build --release -p acord-shell -p acord-quicklook --target aarch64-apple-darwin
cargo build --release -p acord-shell -p acord-quicklook --target x86_64-apple-darwin

mkdir -p "$CARGO_TARGET_DIR/universal"
for binary in acord acord-preview; do
    lipo -create \
      "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/$binary" \
      "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/$binary" \
      -output "$CARGO_TARGET_DIR/universal/$binary"
done

bundle_app "$CARGO_TARGET_DIR/universal/acord" "$CARGO_TARGET_DIR/universal/acord-preview" "$APP"

echo "Built Universal App: $APP"
