# Runs one lab script with the PC to itself: the helpers hold their builds while MEASURING exists.
#   quiet.ps1 look.ps1 -Name x -Drive 12 -Extra '...'
param([Parameter(Mandatory)][string]$Script, [Parameter(ValueFromRemainingArguments)]$Rest)
$flag = "$PSScriptRoot\MEASURING"
Set-Content -LiteralPath $flag -Value (Get-Date)
try {
    $until = (Get-Date).AddMinutes(4)
    while ((Get-Date) -lt $until -and (Get-Process rustc, clippy-driver, link, rust-lld -ErrorAction SilentlyContinue)) { Start-Sleep 2 }
    $named = @{}
    for ($i = 0; $i -lt $Rest.Count; $i++) {
        $k = ([string]$Rest[$i]).TrimStart('-').TrimEnd(':')
        if ($i + 1 -lt $Rest.Count -and [string]$Rest[$i + 1] -notlike '-*') { $named[$k] = $Rest[++$i] } else { $named[$k] = $true }
    }
    & (Join-Path $PSScriptRoot $Script) @named
    $run = Get-ChildItem (Join-Path (Split-Path $PSScriptRoot) 'logs') -Filter 'run-*.log.err' | Sort-Object LastWriteTime | Select-Object -Last 1
    Select-String -LiteralPath $run.FullName -Pattern 'hardware sample' | Select-Object -Last 3 | ForEach-Object {
        if ($_.Line -match 'process_cpu_pct=(\d+) system_cpu_pct=(\d+).*?gpu_ghz=([\d.]+) gpu_c=(\d+).*?commit_mib=(\d+) commit_limit_mib=(\d+)') { "cpu game $($Matches[1])% all $($Matches[2])%, gpu $($Matches[3]) GHz $($Matches[4]) C, commit $($Matches[5])/$($Matches[6]) MiB" }
    }
} finally { Remove-Item -LiteralPath $flag -ErrorAction SilentlyContinue }
