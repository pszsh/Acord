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

Write-Host "Built: $exe"
