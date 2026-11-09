function Get-LotSha256 {
    param([string]$Path)
    $hasher = [Security.Cryptography.SHA256]::Create()
    $stream = $null
    try {
        $stream = [IO.File]::OpenRead($Path)
        return [BitConverter]::ToString($hasher.ComputeHash($stream)).Replace('-', '')
    } finally {
        if ($stream) { $stream.Dispose() }
        $hasher.Dispose()
    }
}

function Invoke-LotCheck {
    param([string]$Name, [string]$Executable, [string[]]$Arguments)
    $ErrorActionPreference = 'Stop'
    $directory = Join-Path $LotRoot '.flotte\preuves\reprise'
    New-Item -ItemType Directory -Force -Path $directory | Out-Null
    $base = Join-Path $directory $Name
    $started = Get-Date
    $json = & lm-resizer exec --json -- $Executable @Arguments 2> "$base.lmr-stderr.txt"
    if (-not $json) { throw "LM Resizer n'a pas produit de capture pour $Name" }
    $json | Set-Content -LiteralPath "$base.lmr.json" -Encoding utf8
    $capture = ($json -join "`n") | ConvertFrom-Json
    if ($null -eq $capture.exit_code) { throw "Code natif absent de la capture pour $Name" }
    $hint = [regex]::Match($capture.tee_hint, '\[(?:raw|tee):\s*([^\]]+)\]').Groups[1].Value
    if (-not $hint) { throw "Original LM Resizer absent pour $Name" }
    $tees = @(Get-ChildItem -LiteralPath (Join-Path $env:LM_RESIZER_STATE_DIR 'tee') -File |
        Where-Object { $_.Name.StartsWith($hint) })
    if ($tees.Count -ne 1) { throw "Original LM Resizer ambigu ou absent pour $Name" }
    # Copy raw bytes; shell redirection would change encoding on Windows PowerShell 5.
    Copy-Item -LiteralPath $tees[0].FullName -Destination "$base.complet.txt"
    # Hash only explicitly addressed binaries, not ambiguous PATH entries or app aliases.
    $executableHash = $null
    if ([IO.Path]::IsPathRooted($Executable)) {
        $executableHash = Get-LotSha256 $Executable
    }
    $record = [ordered]@{
        command = $capture.command
        executable_sha256 = $executableHash
        head = (& git rev-parse HEAD).Trim()
        session = (Get-Process -Id $PID).SessionId
        started = $started.ToString('o')
        finished = (Get-Date).ToString('o')
        exit_code = [int]$capture.exit_code
        original_bytes = $capture.original_bytes
        compressed_bytes = $capture.compressed_bytes
        tee = $tees[0].Name
        sha256 = Get-LotSha256 "$base.complet.txt"
    }
    $record | ConvertTo-Json | Set-Content -LiteralPath "$base.resultat.json" -Encoding utf8
    Write-Host $capture.output
    Write-Host ($record | ConvertTo-Json -Compress)
    return [int]$capture.exit_code
}
