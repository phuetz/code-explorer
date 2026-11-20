param([int]$ExpectedSession = 1)
$ErrorActionPreference = 'Stop'
$session = (Get-Process -Id $PID).SessionId
if ($session -ne $ExpectedSession) { throw "Session $ExpectedSession attendue, session $session observee" }
. (Join-Path $PSScriptRoot 'env-lot.ps1')
. (Join-Path $PSScriptRoot 'run-check.ps1')
# Cargo's cache and temporary repositories live under _qa, outside secret_scan.
# Hide the parent index too: a temporary repository must not inherit this index.
$index = Join-Path $LotRoot '.codeexplorer'
$savedIndex = Join-Path $LotRoot '_qa\index-du-lot'
foreach ($path in @($index, $savedIndex)) {
    if (-not ([IO.Path]::GetFullPath($path)).StartsWith($LotRoot + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw "Chemin hors depot : $path"
    }
}
if (Test-Path -LiteralPath $savedIndex) { throw 'Sauvegarde QA deja presente ; ne pas ecraser' }
$moved = $false
try {
    if (Test-Path -LiteralPath $index) {
        Move-Item -LiteralPath $index -Destination $savedIndex
        $moved = $true
    }
    $code = Invoke-LotCheck "session$session-workspace-isole" 'cargo' @('test','--workspace','--release','--offline','--no-fail-fast')
} finally {
    if ($moved) { Move-Item -LiteralPath $savedIndex -Destination $index }
}
exit $code
