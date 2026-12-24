# Offline shader preparation with the exact JAXE_* switches of the newest benchmark (so the cache keys match), more workers.
param([Parameter(Mandatory)][string]$GameDir, [int]$Workers = 13, [string]$Extra = '', [string]$Cache = "$env:LOCALAPPDATA\jaxe\cache")
$root = Split-Path $PSScriptRoot
if (Get-Process jaxe -ErrorAction SilentlyContinue) { throw 'jaxe is already running' }
$from = Get-ChildItem "$root\logs" -Filter 'settings-*.txt' | Sort-Object LastWriteTime | Select-Object -Last 1
Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" }
Get-Content $from.FullName | Where-Object { $_ -match '^(JAXE_\w+)=(.*)$' -and $_ -notmatch '<redacted>|DRIVE_|PERF_LOG|JAXE_DATA_DIR' } | ForEach-Object { if ($_ -match '^(JAXE_\w+)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] } }
$env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = "$env:LOCALAPPDATA\jaxe\data"
$env:JAXE_GAME_DIR = $GameDir; $env:JAXE_LAUNCHER_DIR = $root
$env:JAXE_FSR_PATH = "$root\bin\fsr"; $env:JAXE_DLSS_PATH = "$root\bin\dlss"; $env:JAXE_PRELOAD_THREADS = $Workers
foreach ($kv in $Extra -split ';') { if ($kv -match '^(JAXE_\w+)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] } }
Push-Location $root
& "$root\bin\jaxe.exe" precompile 2> "$PSScriptRoot\precompile.err" | Tee-Object "$PSScriptRoot\precompile.log" | Select-Object -Last 3
"exit $LASTEXITCODE"
Pop-Location
