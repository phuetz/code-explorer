$ErrorActionPreference = 'Stop'
$session = (Get-Process -Id $PID).SessionId
if ($session -ne 1) { throw "Session interactive 1 attendue, session $session observee" }
. (Join-Path $PSScriptRoot 'env-lot.ps1')
. (Join-Path $PSScriptRoot 'run-check.ps1')
$binary = Join-Path $env:CARGO_TARGET_DIR 'release\code-explorer.exe'
$doctor = Invoke-LotCheck 'session1-doctor-secrets' $binary @('doctor','--secrets')
$targeted = Invoke-LotCheck 'session1-secret-store' 'cargo' @('test','-p','code-explorer-core','--release','--offline','secret_store')
# Use a child shell because the workspace runner returns its native exit code.
& powershell.exe -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot 'run-workspace-isole.ps1') -ExpectedSession 1
$workspace = $LASTEXITCODE
if ($doctor -ne 0) { exit $doctor }
if ($targeted -ne 0) { exit $targeted }
exit $workspace
