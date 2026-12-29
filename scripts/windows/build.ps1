$ErrorActionPreference = "Stop"

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root
. (Join-Path $PSScriptRoot "_build-dirs.ps1")

Write-Host "Building Rust workspace (release)..."
$tools = @("$env:ACORD_TOOL_PACKAGES" -split " " | Where-Object { $_ } | ForEach-Object { "-p", $_ })
cargo build --release -p acord-shell @tools
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$exe = Join-Path $env:CARGO_TARGET_DIR "release\acord.exe"
if (-not (Test-Path $exe)) { throw "binary not found at $exe" }

# rasterize the SVG icon next to the exe
$svg = Join-Path $root "assets\Acord.svg"
$png = Join-Path (Split-Path -Parent $exe) "icon.png"
if (Test-Path $svg) {
    if (Get-Command rsvg-convert -ErrorAction SilentlyContinue) {
        Write-Host "Rasterizing icon..."
        rsvg-convert --width 256 --height 256 $svg -o $png
    } else {
        Write-Host "rsvg-convert not found on PATH; skipping icon rasterization"
    }
}

Write-Host "Built: $exe"
