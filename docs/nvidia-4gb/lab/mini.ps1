# Compile a private pipeline list (mini.py) with the benchmark's switches plus the D3D12 debug layer.
param([Parameter(Mandatory)][string]$GameDir, [Parameter(Mandatory)][string]$Cache, [string]$Extra = '', [string]$Exe = '')
$root = Split-Path $PSScriptRoot
if (!$Exe) { $Exe = "$root\bin\jaxe.exe" }
$from = Get-ChildItem "$root\logs" -Filter 'settings-*.txt' | Sort-Object LastWriteTime | Select-Object -Last 1
Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" }
Get-Content $from.FullName | Where-Object { $_ -match '^JAXE_\w+=' -and $_ -notmatch '<redacted>|DRIVE_|PERF_LOG|JAXE_DATA_DIR' } | ForEach-Object { if ($_ -match '^(JAXE_\w+)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] } }
$env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = "$Cache\data"; $env:JAXE_GAME_DIR = $GameDir
$env:JAXE_LAUNCHER_DIR = $root; $env:JAXE_PRELOAD_THREADS = 2; $env:JAXE_D3D12_DEBUG = 1
foreach ($kv in $Extra -split ';') { if ($kv -match '^(JAXE_\w+)=(.*)$') { if ($Matches[2]) { Set-Item "env:$($Matches[1])" $Matches[2] } else { Remove-Item "env:$($Matches[1])" -ErrorAction SilentlyContinue } } }
Push-Location $root
& $Exe precompile 2> "$Cache\err.txt" | Select-Object -Last 2
"exit $LASTEXITCODE"
Pop-Location
(Get-Content "$Cache\err.txt") -replace "\x1b\[[0-9;]*m", '' | Where-Object { $_ -match 'WARN|ERROR|refused|debug layer|D3D12 ' } | ForEach-Object { $_.Substring(0, [Math]::Min(1200, $_.Length)) }
