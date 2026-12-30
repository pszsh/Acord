#!/usr/bin/env bash

if [ -n "${ACORD_BUILD_DIRS_DONE:-}" ]; then
    return 0 2>/dev/null || exit 0
fi
export ACORD_BUILD_DIRS_DONE=1

CLONE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$CLONE/target}"

if [ "$(uname -s)" = Darwin ]; then
    export MACOSX_DEPLOYMENT_TARGET=14.0
fi
