# Preserve the Windows profile: DPAPI must run as the desktop user, not a fake HOME.
$LotRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$env:CARGO_HOME = Join-Path $LotRoot '_qa\cargo-home'
$env:CARGO_TARGET_DIR = Join-Path $LotRoot '.flotte\target'
$env:ORT_CACHE_DIR = Join-Path $LotRoot '.flotte\cache\ort'
$env:TEMP = Join-Path $LotRoot '_qa\tmp'
$env:TMP = $env:TEMP
$env:GIT_CEILING_DIRECTORIES = $env:TEMP
# Isolate LM Resizer without redirecting APPDATA or USERPROFILE in its children.
$env:LM_RESIZER_STATE_DIR = Join-Path $LotRoot '.flotte\qa\home\lm-resizer'
New-Item -ItemType Directory -Force -Path $env:CARGO_HOME,$env:TEMP,$env:LM_RESIZER_STATE_DIR | Out-Null
# ort-sys ignores its native cache when this variable is set. Cargo stays offline.
Remove-Item Env:CARGO_NET_OFFLINE -ErrorAction SilentlyContinue
[IO.File]::WriteAllText((Join-Path $env:CARGO_HOME 'config.toml'), "[net]`noffline = true`n", [Text.UTF8Encoding]::new($false))
Set-Location -LiteralPath $LotRoot
