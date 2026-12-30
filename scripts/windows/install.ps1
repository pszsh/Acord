$ErrorActionPreference = "Stop"

& (Join-Path $PSScriptRoot "build.ps1")

$release = Join-Path $env:CARGO_TARGET_DIR "release"
$appDir = Join-Path $env:LOCALAPPDATA "Programs\Acord"
$exe = Join-Path $appDir "Acord.exe"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "Acord.lnk"

$running = @(Get-Process -Name Acord -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
if ($running) {
    $running | Stop-Process -Force
    $running | Wait-Process
}

New-Item -ItemType Directory -Force -Path $appDir | Out-Null
$old = Join-Path $appDir "Acord.old.exe"
Remove-Item $old -Force -ErrorAction SilentlyContinue
if (Test-Path $exe) { Move-Item $exe -Destination $old -Force }
Copy-Item (Join-Path $release "acord.exe") -Destination $exe -Force
Remove-Item $old -Force -ErrorAction SilentlyContinue

$link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
$link.TargetPath = $exe
$link.WorkingDirectory = $env:USERPROFILE
$link.Description = "Native markdown editor with Cordial expressions and tables"
$link.Save()

Write-Host "Installed:"
Write-Host "  binary     -> $exe"
Write-Host "  start menu -> $shortcut"
