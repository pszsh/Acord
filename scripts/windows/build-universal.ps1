$ErrorActionPreference = "Stop"

$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root
. (Join-Path $PSScriptRoot "_build-dirs.ps1")

$buildDir = Join-Path $root "build\bin"
New-Item -ItemType Directory -Force -Path $buildDir | Out-Null

Write-Host "Building Rust architectures..."
rustup target add x86_64-pc-windows-msvc aarch64-pc-windows-msvc

cargo build --release -p acord-shell --target x86_64-pc-windows-msvc
cargo build --release -p acord-shell --target aarch64-pc-windows-msvc

$exeX64 = Join-Path $env:CARGO_TARGET_DIR "x86_64-pc-windows-msvc\release\acord.exe"
$exeArm64 = Join-Path $env:CARGO_TARGET_DIR "aarch64-pc-windows-msvc\release\acord.exe"

Copy-Item $exeX64 -Destination (Join-Path $buildDir "acord_x64.exe")
Copy-Item $exeArm64 -Destination (Join-Path $buildDir "acord_arm64.exe")

Write-Host "Built binaries to: $buildDir"
