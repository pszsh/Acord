#!/usr/bin/env bash
# redirects CARGO_TARGET_DIR to the boot SSD instead of the repo's external disk

built_by="$(basename "${CARGO:-cargo}")"
if [ "$built_by" = spore ]; then
    cargo() { "$CARGO" "$@"; }
fi

if [ -n "${ACORD_BUILD_DIRS_DONE:-}" ]; then
    return 0 2>/dev/null || exit 0
fi
export ACORD_BUILD_DIRS_DONE=1

case "$built_by" in
    spore) export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/acord/spore-target}" ;;
    *) export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-/tmp/acord/target}" ;;
esac
mkdir -p "$CARGO_TARGET_DIR"

if [ "$(uname -s)" = Darwin ]; then
    export MACOSX_DEPLOYMENT_TARGET=14.0
fi
