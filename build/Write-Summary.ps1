# Final CI diagnostics helper: turns the gates ledger + safe metadata into
# a Markdown job summary ($GITHUB_STEP_SUMMARY). Runs with if:always() so a
# failure anywhere upstream still leaves evidence (update plan §4).
# This script contains no secrets and reads no secret material.
param(
    [string]$Phase = 'build'
)

$ErrorActionPreference = 'Continue'
$dir = Join-Path $env:RUNNER_TEMP 'rusbt-ci-diagnostics'

$lines = New-Object System.Collections.Generic.List[string]
$lines.Add("## RUSBT CI gates ($Phase)")
$lines.Add("")
$lines.Add("| run | $env:GITHUB_RUN_ID / attempt $env:GITHUB_RUN_ATTEMPT |")
$lines.Add("| ref | $env:GITHUB_REF ($env:GITHUB_EVENT_NAME) |")
$lines.Add("| SHA length | $($env:GITHUB_SHA.Length) chars (64 = SHA-256 repo) |")
$lines.Add("")

$ledger = Join-Path $dir 'gates.tsv'
if (Test-Path $ledger) {
    $lines.Add("| gate | exit code | result |")
    $lines.Add("|---|---|---|")
    foreach ($row in Get-Content $ledger) {
        $parts = $row -split "`t"
        if ($parts.Count -ge 2) {
            $gate = $parts[0]; $code = $parts[1]
            $res = if ($code -eq '0') { 'PASS' } else { 'FAIL' }
            $lines.Add("| $gate | $code | $res |")
        }
    }
}
else {
    $lines.Add("No gates ledger found (checkout may have failed before any gate ran).")
}

$pc = Join-Path $dir 'pre-checkout.txt'
if (Test-Path $pc) {
    $lines.Add("")
    $lines.Add('<details><summary>pre-checkout metadata</summary>')
    $lines.Add("")
    $lines.Add('```')
    foreach ($l in Get-Content $pc) { $lines.Add($l) }
    $lines.Add('```')
    $lines.Add('</details>')
}

if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value ($lines -join "`n")
}
$lines -join "`n" | Set-Content -Path (Join-Path $dir 'summary.md')
exit 0
