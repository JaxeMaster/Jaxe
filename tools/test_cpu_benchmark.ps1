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
Set-TestCpu AuthenticAMD 'AMD Ryzen 7 5800X3D 8-Core Processor' 8 16
$Version = 'test'
$bench = [ordered]@{}
foreach ($k in $Defaults.Keys) { $bench[$k] = $Defaults[$k] }
$bench._Bench = '1'

function Invoke-TestLap([bool]$Balanced, [int]$Fps, [int]$Low, [string]$Ending = 'finished') {
    $launch = Get-Launch $hw $bench
    if ($launch.Env.Contains('JAXE_CPU_BALANCED') -ne $Balanced) { throw 'Wrong worker profile during lap' }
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
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Custom benchmark entered comparison' }
    $bench._Bench = '1'
    $bench.Extra = 'JAXE_APU_WORKERS=1'
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Extra override entered comparison' }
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
        if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Repeated the comparison after a decision' }
        $hw.DriverVersion = 'different'
        if (!(Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Carried a result over to a different driver' }
        $hw.DriverVersion = ''
        $Version += '.1'
        if (!(Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Stale results survived an update' }
    }
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700H' 14 20 6
    Invoke-TestLap $true 50 40
    Invoke-TestLap $false 50 40
    if ((Get-Launch $hw $Defaults).Env.JAXE_DSTORAGE_WORKERS -ne 8) { throw 'Intel trial result ignored' }
    $Defaults.Extra = 'JAXE_CPU_BALANCED=1'
    if ((Get-Launch $hw $Defaults).Env.JAXE_DSTORAGE_WORKERS -ne 5) { throw 'Matching Intel override ignored' }
    $Defaults.Extra = ''
    # An impossible 12700H layout cannot inherit any profile.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700H' 16 20 4
    Assert-Workers '' 0 0 0 8
    # Same SKU and logical count, but Windows now reports separate LP cores.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6
    Invoke-TestLap $true 50 40
    Invoke-TestLap $false 50 40
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6 8
    Assert-Workers 'Intel hybrid' 0 0 0 5
    # On a Radeon the title limit is the only change for this laptop.
    # The second lap must restore the standard limit, including after a loss.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-13500H' 12 16 4
    Invoke-TestLap $true 45 40
    Invoke-TestLap $false 50 40
    if ((Get-Launch $hw $Defaults).Env.JAXE_TITLE_PRIO_CLAMP -ne 1) { throw 'Laptop title ceiling survived a loss' }
    # A previous verdict for this exact CPU with HT on cannot disable its HT-off plan.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900HX' 24 32 8
    $hw.IsAMD = $false
    $hw.Gpu = 'NVIDIA GeForce RTX 4070'
    $hw.Gen = 'Other'
    $hw.RamGB = 32
    Invoke-TestLap $true 45 40
    Invoke-TestLap $false 50 40
    if ((Get-Launch $hw $Defaults).Env.Contains('JAXE_PRELOAD_THREADS')) { throw 'Negative verdict ignored' }
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900HX' 24 24 8
    Assert-Workers 'Intel hybrid' 16 0 0 6
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900HX' 24 32 8
    $again = Get-Launch $hw $Defaults
    if ($again.CpuPolicy -ne 'Intel hybrid off' -or $again.Env.Contains('JAXE_CPU_BALANCED') -or
        $again.Env.JAXE_DSTORAGE_WORKERS -ne 8) { throw 'Lost the saved HT-on verdict' }
    Write-Output 'Ryzen and Intel benchmark selection, failed laps, overrides and update checks passed.'
} finally {
    if ((Split-Path -Parent $Root) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        (Split-Path -Leaf $Root) -match '^jaxe-cpu-[a-f0-9-]{36}$') { Remove-Item -LiteralPath $Root -Recurse -Force }
}
