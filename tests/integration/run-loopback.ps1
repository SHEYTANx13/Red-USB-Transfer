# Loopback integration harness (hosted SIMULATED — not USB4 hardware proof).
# Runs the engine end-to-end selftest on a Windows runner.
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..\..\engine")
cargo build --locked
& ./target/debug/rusbt-engine.exe --selftest-loopback
if ($LASTEXITCODE -ne 0) { throw "loopback selftest failed ($LASTEXITCODE)" }
