<#
.SYNOPSIS
Installs the verified Windows x86_64 CLI archive from a release directory.
.EXAMPLE
./install.ps1 -BaseUrl $releaseUrl -InstallDir $binDir
#>
param(
    [string] $BaseUrl = $env:CODE_EXPLORER_BASE_URL,
    [string] $InstallDir = $env:CODE_EXPLORER_INSTALL_DIR
)
$ErrorActionPreference = 'Stop'
if (-not $BaseUrl) { throw 'Supply -BaseUrl or CODE_EXPLORER_BASE_URL.' }
if (-not $InstallDir) { $InstallDir = Join-Path $HOME '.local/bin' }
$asset = 'code-explorer-windows-x86_64.zip'
$url = $BaseUrl.TrimEnd('/') + '/' + $asset
$temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
$stage = $null
[void] [IO.Directory]::CreateDirectory($temp)
try {
    $archive = Join-Path $temp $asset
    $manifest = "$archive.sha256"
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $archive
    Invoke-WebRequest -UseBasicParsing -Uri "$url.sha256" -OutFile $manifest
    $pattern = '\A([0-9a-fA-F]{64})(?:[ \t]+\*?' + [regex]::Escape($asset) + ')?[ \t]*(?:\r?\n)?\z'
    $match = [regex]::Match([IO.File]::ReadAllText($manifest), $pattern)
    if (-not $match.Success) { throw 'Invalid SHA-256 manifest.' }
    if ((Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash -ne $match.Groups[1].Value) {
        throw 'SHA-256 mismatch.'
    }

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        $entry = $zip.GetEntry('code-explorer.exe')
        if (-not $entry -or $entry.Length -eq 0) { throw 'Missing executable in archive.' }
        $dest = [IO.Directory]::CreateDirectory($InstallDir).FullName
        $stage = Join-Path $dest ('.code-explorer.' + [Guid]::NewGuid())
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $stage)
    } finally { $zip.Dispose() }

    $binary = Join-Path $dest 'code-explorer.exe'
    if ([IO.File]::Exists($binary)) {
        [IO.File]::Replace($stage, $binary, [NullString]::Value)
    } else {
        [IO.File]::Move($stage, $binary)
    }
    Write-Output "Installed $binary"
} finally {
    if ($stage -and [IO.File]::Exists($stage)) { [IO.File]::Delete($stage) }
    [IO.Directory]::Delete($temp, $true)
}
