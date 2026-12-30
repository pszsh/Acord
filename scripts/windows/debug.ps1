$ErrorActionPreference = "Stop"

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root
. (Join-Path $PSScriptRoot "_build-dirs.ps1")

Write-Host "Building Rust workspace (debug)..."
$env:RUST_BACKTRACE = "1"
cargo build -p acord-shell
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$exe = Join-Path $env:CARGO_TARGET_DIR "debug\acord.exe"
if (-not (Test-Path $exe)) { throw "binary not found at $exe" }

# foreground exec, panic output stays in the terminal
Write-Host "Launching $exe ..."
& $exe
