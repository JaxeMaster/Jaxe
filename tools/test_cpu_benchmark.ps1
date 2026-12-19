# Score synthetic laps with the real launcher and scorer, without running a game.
. "$PSScriptRoot\test_shader_workers.ps1"
$watch = Join-Path $Root 'bench-watch.ps1'
$Root = Join-Path ([IO.Path]::GetTempPath()) ('jaxe-cpu-' + [guid]::NewGuid())
$logs = New-Item -ItemType Directory -Path (Join-Path $Root 'logs') -Force
$state = Join-Path $logs.FullName 'cpu-balance.json'
$Defaults.CompileThreads = 'Auto'
$Defaults.Extra = ''
$Defaults.Engine = 'Newest'
$hw.Gen = 'RDNA4'
$hw.Gpu = 'AMD Radeon RX 9070 XT'
$hw.Cpu = 'AMD Ryzen 7 5800X3D 8-Core Processor'
$hw.Threads = 16
$Version = 'test'
$bench = [ordered]@{}
foreach ($k in $Defaults.Keys) { $bench[$k] = $Defaults[$k] }
$bench._Bench = '1'

function Invoke-TestLap([bool]$Balanced, [int]$Fps, [int]$Low, [string]$Ending = 'finished') {
    $launch = Get-Launch $hw $bench
    if ($launch.Env.Contains('JAXE_APU_WORKERS') -ne $Balanced) { throw 'Wrong worker profile during lap' }
    $dir = $launch.Env.JAXE_DRIVE_DIR
    $lines = @('lap 1 start unix=100.0', "fly: $Ending unix=125.0")
    if ($Ending -eq 'respawn') { $lines += 'DEATH/RESPAWN', 'fly: finished unix=125.0' }
    $lines | Set-Content -LiteralPath (Join-Path $dir 'tp-log.txt')
    'done' | Set-Content -LiteralPath $launch.Env.JAXE_DRIVE_DONE
    $rows = foreach ($second in 100..125) {
        $value = if ($second -lt 105) { 1 } elseif ($second -eq 105) { $Low } else { $Fps }
        "$($second * 1000),$value,24,80,10,5"
    }
    @('unix_ms,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms') + $rows |
        Set-Content -LiteralPath (Join-Path $logs.FullName 'perf-test.csv')
    # Never enumerate or stop the user's game, even if a different session is running.
    function Get-Process { return }
    function Stop-Process { }
    function Start-Sleep { }
    & $watch -Dir $dir -Root $Root -Quiet
    if ((Split-Path -Parent $dir) -ne $logs.FullName) { throw 'Unexpected benchmark path' }
    Remove-Item -LiteralPath $dir -Recurse -Force
}

try {
    $bench._Bench = 'custom'
    if ((Get-RyzenBalance $hw $bench).Trial) { throw 'Custom benchmark entered comparison' }
    $bench._Bench = '1'
    $bench.Extra = 'JAXE_APU_WORKERS=1'
    if ((Get-RyzenBalance $hw $bench).Trial) { throw 'Extra override entered comparison' }
    $bench.Extra = ''
    Invoke-TestLap $true 60 40 'failed'
    Invoke-TestLap $true 60 40 'respawn'
    if (Test-Path -LiteralPath $state) { throw 'Failed run or respawn counted' }
    'broken json' | Set-Content -LiteralPath $state
    foreach ($case in @(@(55,40,$true), @(50,40,$false), @(48,40,$false), @(55,30,$false))) {
        Invoke-TestLap $true $case[0] $case[1]
        if (!(Get-Launch $hw $Defaults).Env.Contains('JAXE_APU_WORKERS')) { throw 'Trial changed normal play too early' }
        Invoke-TestLap $false 50 40
        $saved = Get-Content -LiteralPath $state -Raw | ConvertFrom-Json
        if ($saved.Enabled -isnot [bool] -or $saved.Enabled -ne $case[2] -or
            (Get-Launch $hw $Defaults).Env.Contains('JAXE_APU_WORKERS') -ne $case[2]) { throw "Wrong saved choice for $case" }
        if ((Get-RyzenBalance $hw $bench).Trial) { throw 'Repeated the comparison after a decision' }
        $hw.DriverVersion = 'different'
        if (!(Get-RyzenBalance $hw $bench).Trial) { throw 'Carried a result over to a different driver' }
        $hw.DriverVersion = ''
        $Version += '.1'
        if (!(Get-RyzenBalance $hw $bench).Trial) { throw 'Stale results survived an update' }
    }
    Write-Output 'Ryzen benchmark selection, failed laps, overrides and update checks passed.'
} finally {
    if ((Split-Path -Parent $Root) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        (Split-Path -Leaf $Root) -match '^jaxe-cpu-[a-f0-9-]{36}$') { Remove-Item -LiteralPath $Root -Recurse -Force }
}
