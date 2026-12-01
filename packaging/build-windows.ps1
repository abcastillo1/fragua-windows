# Build Fragua for Windows: dist\Fragua\fragua.exe and dist\Fragua-windows-x64.zip.
#
# Needs Rust (MSVC toolchain) and Visual Studio 2022 Build Tools with "Desktop development
# with C++" (compiler, Windows SDK, and the CMake/Ninja that some dependencies build with).
#
#   powershell -ExecutionPolicy Bypass -File packaging\build-windows.ps1 [-Fast]
#
# -Fast uses the `fastrelease` profile (no LTO, incremental): much quicker rebuilds.

param([switch]$Fast)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# CMake from the VS Build Tools when it isn't on PATH (opus is built with it).
if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $vs = if (Test-Path $vswhere) { & $vswhere -latest -products * -property installationPath } else { $null }
    $cm = if ($vs) { Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake' } else { $null }
    if ($cm -and (Test-Path "$cm\CMake\bin\cmake.exe")) {
        $env:PATH = "$cm\CMake\bin;$cm\Ninja;$env:PATH"
    } else {
        throw 'CMake not found: install VS Build Tools with "Desktop development with C++", or CMake.'
    }
}
# opus' CMakeLists predates CMake 4's minimum policy version.
$env:CMAKE_POLICY_VERSION_MINIMUM = '3.5'

$profile = if ($Fast) { 'fastrelease' } else { 'release' }
cargo build --profile $profile -p juan-terminal
if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }

$dist = Join-Path $root 'dist'
$app = Join-Path $dist 'Fragua'
New-Item -ItemType Directory -Force $app | Out-Null
Copy-Item "target\$profile\fragua.exe" "$app\fragua.exe" -Force
$zip = Join-Path $dist 'Fragua-windows-x64.zip'
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path $app -DestinationPath $zip
Write-Host "Built $app\fragua.exe and $zip"
