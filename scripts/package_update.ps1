# Packs a built iai.exe (with the RAW library it loads, iai_raw.dll, and its
# iai.pdb) as the app's "Cập nhật" expects to find them in a release: each
# file gzipped, and update.json describing them (see src/update.rs). Run by
# .github/workflows/release.yml; by hand, to rehearse:
#
#   powershell -File scripts\package_update.ps1 -From target\release -To target\update
#
# The exe says which build it is and which library file it loads
# (`iai.exe --build-info`), so update.json cannot disagree with what the
# installed app will believe of itself.
param(
    [string]$From = "target\release",
    [Parameter(Mandatory = $true)][string]$To
)

$ErrorActionPreference = "Stop"

function Compress-GZip([string]$Source, [string]$Target) {
    $in = [System.IO.File]::OpenRead($Source)
    try {
        $out = [System.IO.File]::Create($Target)
        try {
            $gzip = New-Object System.IO.Compression.GZipStream(
                $out, [System.IO.Compression.CompressionLevel]::Optimal)
            try { $in.CopyTo($gzip) } finally { $gzip.Dispose() }
        } finally { $out.Dispose() }
    } finally { $in.Dispose() }
}

$exe = Join-Path $From "iai.exe"
if (-not (Test-Path $exe)) { throw "no ${exe}: build the app first" }
New-Item -ItemType Directory -Force $To | Out-Null
$To = (Resolve-Path $To).Path

$build = (& $exe --build-info | Out-String) | ConvertFrom-Json
if (-not $build.commit -or [uint64]$build.time -eq 0) {
    throw "the exe does not know which build it is: $($build | ConvertTo-Json -Compress)"
}

# A build that loads its RAW decoders from a library file must not also have
# them inside the exe: they are LGPL, and the file is where whoever has the app
# can put their own in their place. Texts of rawloader's own tell where its
# code went.
if ($build.library) {
    $latin1 = [System.Text.Encoding]::GetEncoding(28591)
    $library = Join-Path (Join-Path $From "deps") $build.library
    if (-not (Test-Path $library)) { $library = Join-Path $From $build.library }
    if (-not (Test-Path $library)) { throw "no $($build.library): build the app first" }
    $inExe = $latin1.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $exe).Path))
    $inLibrary = $latin1.GetString([System.IO.File]::ReadAllBytes((Resolve-Path $library).Path))
    foreach ($mark in @("Couldn't find a decoder for this file", "Error parsing all.toml")) {
        if ($inLibrary.IndexOf($mark, [System.StringComparison]::Ordinal) -lt 0) {
            throw "$($build.library) does not hold rawloader (no `"$mark`"): this check no longer tells anything"
        }
        if ($inExe.IndexOf($mark, [System.StringComparison]::Ordinal) -ge 0) {
            throw "iai.exe holds rawloader (`"$mark`"): the RAW decoders are to be in $($build.library) alone"
        }
    }
    $inExe = $null; $inLibrary = $null
}

# The exe, then the library it cannot open a RAW file without, then symbols.
$names = @("iai.exe")
if ($build.library) { $names += $build.library }
$names += "iai.pdb"

$files = @()
foreach ($name in $names) {
    $source = Join-Path $From $name
    if ($name -eq $build.library) {
        # Cargo leaves a dependency's library under deps; that one is of this
        # build, whatever else lies beside the exe.
        $built = Join-Path (Join-Path $From "deps") $name
        if (Test-Path $built) { $source = $built }
    }
    if (-not (Test-Path $source)) {
        if ($name -ne "iai.pdb") { throw "no ${source}" }
        Write-Host "no ${source}: the release goes without symbols"
        continue
    }
    $source = (Resolve-Path $source).Path
    $asset = "$name.gz"
    $packed = Join-Path $To $asset
    Compress-GZip $source $packed
    $files += [ordered]@{
        name   = $name
        asset  = $asset
        bytes  = (Get-Item $packed).Length
        sha256 = (Get-FileHash $source -Algorithm SHA256).Hash.ToLowerInvariant()
    }
}

# What is new, entry by entry: the app shows those it has not got before the
# person decides to update.
$release = [ordered]@{
    commit = $build.commit
    time   = [uint64]$build.time
    files  = $files
    notes  = @($build.notes)
}
$json = $release | ConvertTo-Json -Depth 6
# No byte-order mark: the app reads this as plain JSON.
[System.IO.File]::WriteAllText((Join-Path $To "update.json"), $json, (New-Object System.Text.UTF8Encoding($false)))
Write-Host $json
