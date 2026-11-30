# Packs a built iAi as the zip a Windows user downloads, unpacks and runs
# (iAi-windows.zip, a folder iAi inside): the app, the libraries it starts
# with, the licences, the browser extension and a short guide. No AI models:
# Help > Model AI... says which are missing and fetches those that may be.
# Run by .github/workflows/release.yml; by hand:
#
#   powershell -File scripts\package_windows.ps1 -From target\release -To target\update
param(
    [string]$From = "target\release",
    [Parameter(Mandatory = $true)][string]$To
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$stage = Join-Path ([System.IO.Path]::GetTempPath()) ("iai-zip-" + [guid]::NewGuid().ToString("N"))
$app = Join-Path $stage "iAi"
New-Item -ItemType Directory -Force $app | Out-Null
New-Item -ItemType Directory -Force $To | Out-Null
$To = (Resolve-Path $To).Path

try {
    Copy-Item (Join-Path $From "iai.exe") $app

    # Cargo leaves a dependency's library under deps.
    $raw = Join-Path (Join-Path $From "deps") "iai_raw.dll"
    if (-not (Test-Path $raw)) { $raw = Join-Path $From "iai_raw.dll" }
    if (-not (Test-Path $raw)) { throw "no iai_raw.dll under ${From}: build the app first" }
    Copy-Item $raw $app

    # The ONNX Runtime build script puts it beside the exe, as a link to its
    # own cache: the file itself is copied.
    $directml = Join-Path $From "DirectML.dll"
    if (-not (Test-Path $directml)) { throw "no DirectML.dll under $From" }
    [System.IO.File]::Copy((Resolve-Path $directml).Path, (Join-Path $app "DirectML.dll"))

    # The Visual C++ runtime, for a machine that has not got it: from the
    # redistributable folder of Visual Studio where there is one.
    $crt = Get-ChildItem "$env:ProgramFiles\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC14*.CRT",
        "${env:ProgramFiles(x86)}\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\x64\Microsoft.VC14*.CRT" `
        -Directory -ErrorAction SilentlyContinue | Sort-Object FullName | Select-Object -Last 1
    $crtFrom = if ($crt) { $crt.FullName } else { "$env:SystemRoot\System32" }
    foreach ($name in "MSVCP140.dll", "MSVCP140_1.dll", "VCRUNTIME140.dll", "VCRUNTIME140_1.dll") {
        Copy-Item (Join-Path $crtFrom $name) $app
    }

    foreach ($name in "LICENSE", "THIRD_PARTY.md", "licenses", "extension") {
        Copy-Item (Join-Path $root $name) $app -Recurse
    }
    New-Item -ItemType Directory -Force (Join-Path $app "models") | Out-Null
    Copy-Item (Join-Path $root "models\README.txt") (Join-Path $app "models")
    Copy-Item (Join-Path $root "assets\huong_dan_cai_windows.txt") (Join-Path $app "HUONG_DAN.txt")

    $zip = Join-Path $To "iAi-windows.zip"
    if (Test-Path $zip) { Remove-Item $zip }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [System.IO.Compression.ZipFile]::CreateFromDirectory(
        $stage, $zip, [System.IO.Compression.CompressionLevel]::Optimal, $false)
    Write-Host ("{0}: {1:N1} MB" -f $zip, ((Get-Item $zip).Length / 1MB))
} finally {
    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue
}
