# One benchmark lap through the launcher's own Run benchmark. -Set uses its JAXE_BENCH_SET override; -Extra goes to jaxe.ini's Extra.
# -Keys: title settings the launcher does not manage (k=v;k=v), put in the data folder's settings.ini for this run only.
param([string]$Name = 'run', [string]$Set = '', [string]$Extra = '', [string]$Keys = '', [int]$MaxMin = 25)
$root = Split-Path $PSScriptRoot
if (Get-Process jaxe -ErrorAction SilentlyContinue) { throw 'jaxe is already running' }
$ini = Join-Path $root 'jaxe.ini'
$lines = @(Get-Content $ini | Where-Object { $_ -notmatch '^Extra=' }) + "Extra=$Extra"
$lines | Set-Content $ini -Encoding utf8
$before = @(Get-ChildItem "$root\logs" -Directory -Filter 'bench-*' -ErrorAction SilentlyContinue | ForEach-Object Name)
if ($Set) { $env:JAXE_BENCH_SET = $Set } else { Remove-Item Env:JAXE_BENCH_SET -ErrorAction SilentlyContinue }
$own = "$env:LOCALAPPDATA\jaxe\data\7952987A\settings.ini"
$had = if (Test-Path $own) { [IO.File]::ReadAllBytes($own) }
if ($Keys) { [IO.File]::WriteAllLines($own, [string[]](@($had ? (Get-Content $own) : @()) + ($Keys -split ';' | ForEach-Object { $_ -replace '=', ' = ' }))) }
$gpu = Start-Process nvidia-smi -ArgumentList '--query-gpu=timestamp,utilization.gpu,memory.used,clocks.gr,power.draw,temperature.gpu,clocks_event_reasons.active,enforced.power.limit', '--format=csv,noheader', '-l', '2' -RedirectStandardOutput "$PSScriptRoot\$Name-gpu.csv" -WindowStyle Hidden -PassThru
$stop = "$PSScriptRoot\$Name-power.stop"
[void](Start-Process pwsh -ArgumentList '-NoProfile', '-File', "`"$PSScriptRoot\power.ps1`"", '-Out', "`"$PSScriptRoot\$Name-power.csv`"", '-Stop', "`"$stop`"" -WindowStyle Hidden)
Push-Location $root
powershell -NoProfile -STA -ExecutionPolicy Bypass -File .\jaxe.ps1 -NoGui -Benchmark
Pop-Location
# The launcher has copied the file into the run's own data folder by now.
if ($had) { [IO.File]::WriteAllBytes($own, $had) } elseif ($Keys) { Remove-Item $own }
$until = (Get-Date).AddMinutes($MaxMin); $dir = $null
while ((Get-Date) -lt $until) {
    $dir = Get-ChildItem "$root\logs" -Directory -Filter 'bench-*' -ErrorAction SilentlyContinue | Where-Object Name -NotIn $before | Select-Object -Last 1
    if ($dir -and (Test-Path "$($dir.FullName)\result.txt")) { break }
    Start-Sleep 2
}
Stop-Process -Id $gpu.Id -ErrorAction SilentlyContinue
[IO.File]::WriteAllText($stop, '')
# Only this run's result box (the launcher's watcher, matched by its folder).
if ($dir) { Get-CimInstance Win32_Process -Filter "Name='powershell.exe'" | Where-Object { $_.CommandLine -like "*bench-watch.ps1*$($dir.Name)*" } | ForEach-Object { Stop-Process -Id $_.ProcessId } }
$csv = Get-ChildItem "$root\logs" -Filter 'perf-*.csv' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
$log = Get-ChildItem "$root\logs" -Filter 'run-*.log.err' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime | Select-Object -Last 1
"$Name | set=$Set | keys=$Keys | extra=$Extra | $($dir.Name) | $($log.Name)"
if ($dir -and $csv) { $score = (python -I "$PSScriptRoot\score.py" $dir.FullName $csv.FullName "$PSScriptRoot\$Name-gpu.csv" "$PSScriptRoot\$Name-power.csv") -join ' '; $score; "$Name`t$Set`t$Keys`t$Extra`t$($dir.Name)`t$($log.Name)`t$score" | Add-Content "$PSScriptRoot\scores.tsv" }
if ($log) { Select-String -LiteralPath $log.FullName -Pattern 'device removed|0x887A|panicked|unhandled exception|out of memory|0x8007000E|: refused' | Where-Object Line -NotMatch 'advisor' | Select-Object -First 5 | ForEach-Object { 'PROBLEM: ' + $_.Line.Substring(0, [Math]::Min(300, $_.Line.Length)) } }
if ($dir) { Get-Content "$($dir.FullName)\result.txt"; "$Name`t$Set`t$Keys`t$Extra`t$($dir.Name)`t$((Get-Content "$($dir.FullName)\result.txt")[0..2] -join ' / ')" | Add-Content "$PSScriptRoot\results.tsv" }
