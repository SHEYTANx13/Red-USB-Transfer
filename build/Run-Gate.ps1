# Reusable CI gate wrapper: runs one command, tees its output into a
# run-specific diagnostics directory under RUNNER_TEMP, appends the exit
# code to a gates ledger, and re-raises the ORIGINAL exit code so a failing
# gate is never hidden (update plan §4). Never dumps secrets or env vars.
#
# Usage (from a workflow step):
#   ./build/Run-Gate.ps1 -Name go-test -Command { go test -count=1 ./... }
param(
    [Parameter(Mandatory = $true)][string]$Name,
    [Parameter(Mandatory = $true)][scriptblock]$Command
)

$ErrorActionPreference = 'Continue'
$dir = Join-Path $env:RUNNER_TEMP 'rusbt-ci-diagnostics'
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$log = Join-Path $dir ("{0}.log" -f $Name)
$ledger = Join-Path $dir 'gates.tsv'

Write-Host "=== [rusbt-gate] $Name ==="
& $Command 2>&1 | Tee-Object -FilePath $log
# Capture $LASTEXITCODE immediately: Tee-Object is a cmdlet and does not
# reset it, but nothing later in this script may run a native command
# before this value is read.
$exit = $LASTEXITCODE

Add-Content -Path $ledger -Value ("{0}`t{1}" -f $Name, $exit)

if ($exit -ne 0) {
    # Emit only the tail to the Actions log; the full log goes to the
    # diagnostics artifact uploaded by the if:always() finalizer step.
    Write-Host "--- tail of $Name.log ---"
    Get-Content $log -Tail 40 | ForEach-Object { Write-Host $_ }
    Write-Host "::error::gate '$Name' failed with exit code $exit"
    exit $exit
}
Write-Host "=== [rusbt-gate] $Name OK ==="
exit 0
