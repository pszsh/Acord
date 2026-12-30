if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) "target"
}
