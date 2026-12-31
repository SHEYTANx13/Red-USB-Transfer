# Verifies the PE machine type of the given executables is AMD64 (0x8664).
# Brief §9: never ship an ARM64 or 32-bit build by accident.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string[]]$Path
)

$ErrorActionPreference = "Stop"

foreach ($exe in $Path) {
    if (-not (Test-Path $exe)) { throw "missing file: $exe" }
    $fs = [System.IO.File]::OpenRead((Resolve-Path $exe))
    try {
        $br = New-Object System.IO.BinaryReader($fs)
        # DOS header: e_lfanew at 0x3C
        $fs.Seek(0x3C, [System.IO.SeekOrigin]::Begin) | Out-Null
        $peOffset = $br.ReadInt32()
        if ($peOffset -le 0 -or $peOffset -ge $fs.Length) { throw "$exe: bad PE offset" }
        $fs.Seek($peOffset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $sig = $br.ReadUInt32()
        if ($sig -ne 0x00004550) { throw "$exe: not a PE image (signature 0x$($sig.ToString('X')))" }
        $machine = $br.ReadUInt16()
        $hex = "0x{0:X4}" -f $machine
        if ($machine -ne 0x8664) { throw "$exe: unexpected machine type $hex (expected 0x8664 AMD64)" }
        Write-Host "OK  $exe  machine=$hex (AMD64)"
    } finally {
        $fs.Dispose()
    }
}
