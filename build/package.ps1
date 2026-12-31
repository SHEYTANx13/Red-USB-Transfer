# Assembles the portable Windows x64 ZIP (brief §7):
#   RUSBT.exe, rusbt-engine.exe, LICENSE, README-portable.txt, VERSION
# then writes RUSBT-portable-win-x64.zip.sha256 next to the archive.
# The ZIP must run without Go/Rust/Node or a dev toolchain installed.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$EnginePath,
    [Parameter(Mandatory = $true)][string]$AppPath,
    [Parameter(Mandatory = $true)][string]$OutDir
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $EnginePath)) { throw "engine missing: $EnginePath" }
if (-not (Test-Path $AppPath)) { throw "app missing: $AppPath" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$stage = Join-Path $env:TEMP ("rusbt-pkg-" + [guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force -Path $stage | Out-Null
try {
    Copy-Item $AppPath (Join-Path $stage "RUSBT.exe")
    Copy-Item $EnginePath (Join-Path $stage "rusbt-engine.exe")
    Copy-Item (Join-Path $PSScriptRoot "..\LICENSE") (Join-Path $stage "LICENSE")
    Copy-Item (Join-Path $PSScriptRoot "portable-readme.txt") (Join-Path $stage "README.txt")

    $meta = [ordered]@{
        name      = "RUSBT"
        version   = $env:GITHUB_REF_NAME
        commit    = $env:GITHUB_SHA
        machine   = "AMD64"
        engine_sha256 = (Get-FileHash (Join-Path $stage "rusbt-engine.exe") -Algorithm SHA256).Hash.ToLower()
        app_sha256    = (Get-FileHash (Join-Path $stage "RUSBT.exe") -Algorithm SHA256).Hash.ToLower()
        built_at  = (Get-Date).ToUniversalTime().ToString("o")
    }
    Set-Content -Path (Join-Path $stage "VERSION.json") -Value ($meta | ConvertTo-Json)

    $zip = Join-Path $OutDir "RUSBT-portable-win-x64.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip -CompressionLevel Optimal

    # Integrity: verify the archive and publish its SHA-256 beside it.
    $test = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        if ($test.Entries.Count -lt 5) { throw "portable ZIP has too few entries: $($test.Entries.Count)" }
        Write-Host "ZIP entries: $($test.Entries.Count)"
    } finally {
        $test.Dispose()
    }
    $hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
    Set-Content -Path "$zip.sha256" -Value "$hash  RUSBT-portable-win-x64.zip"
    $size = (Get-Item $zip).Length
    Write-Host ("Packaged {0} ({1:N0} bytes), sha256={2}" -f $zip, $size, $hash)
} finally {
    Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
}
