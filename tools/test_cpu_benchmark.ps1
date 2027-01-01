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

function Invoke-TestLap([bool]$Balanced, [int]$Fps, [int]$Low, [string]$Ending = 'finished', [string]$Identity) {
    $launch = Get-Launch $hw $bench
    if ($launch.Env.Contains('JAXE_CPU_BALANCED') -ne $Balanced) { throw 'Wrong worker profile during lap' }
    $dir = $launch.Env.JAXE_DRIVE_DIR
    $lines = @('lap 1 start unix=100.0', "fly: $Ending unix=125.0")
    if ($Ending -eq 'respawn') { $lines += 'DEATH/RESPAWN', 'fly: finished unix=125.0' }
    if ($Ending -eq 'stalled') { $lines = @('lap 1 start unix=100.0', 'viewport check invalid stalled=true', 'fly: finished unix=125.0') }
    elseif ($Ending -eq 'missing') { $lines = @('lap 1 start unix=100.0', 'fly: finished unix=125.0') }
    else { $lines += 'viewport check pass tracked=195 samples=195' }
    if ($Ending -ne 'legacy') {
        if ($Ending -eq 'oldlens') { $lines += 'detached camera v1, route heading' }
        else { $lines += 'detached camera v2, route heading' }
        if ($Ending -eq 'cut') { $lines += 'detached=true camera mismatches=1' }
        else { $lines += 'detached=true camera mismatches=0' }
    }
    if ($Ending -in 'cut', 'legacy', 'cleanup', 'oldlens') { $lines += 'fly: finished unix=125.0' }
    $lines | Set-Content -LiteralPath (Join-Path $dir 'tp-log.txt')
    if ($Ending -eq 'timeout') { [IO.File]::WriteAllText((Join-Path $Dir 'tp-log.txt'), 'STOP: the world was not reached in 600 s') }
    $done = if ($Ending -eq 'timeout') { 'STOP: the world was not reached in 600 s' } elseif ($Ending -eq 'cleanup') { 'STOP: camera release failed' } else { 'drive benchmark done' }
    $done | Set-Content -LiteralPath $launch.Env.JAXE_DRIVE_DONE
    $rows = foreach ($second in 100..125) {
        $value = if ($second -lt 105) { 1 } elseif ($second -eq 105) { $Low } else { $Fps }
        # Both zero and 42 are genuine readings. The other rows have no usable CPU sample.
        $cpu = switch ($Ending) {
            'legacy' { if ($second -eq 118) { '0.0' } elseif ($second -eq 119) { '42.0' } else { '' } }
            'oldlens' { if ($second -eq 118) { 'NaN' } elseif ($second -eq 119) { 'bad' } else { '' } }
            default { '80' }
        }
        $active = if ($Ending -eq 'focus' -and $second -eq 109) { 0 } elseif ($Ending -eq 'unknown') { '' } else { 1 }
        "$($second * 1000),$value,24,$cpu,10,5,$active"
    }
    $run = (Split-Path -Leaf $dir) -replace '^bench-', ''
    @('unix_ms,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms,window_foreground') + $rows |
        Set-Content -LiteralPath (Join-Path $logs.FullName "perf-$run.csv")
    # Never enumerate or stop the user's game. Include a second launcher session
    # and newer CSV with identical timestamps so "latest log" would silently win.
    $params = @{}
    $calls = [Collections.Generic.List[int]]::new()
    function Get-Process([int]$Id) {
        $calls.Add($Id)
        if ($Identity -ne 'gone' -and $Id -eq $child.Id) { $child }
    }
    function Stop-Process { throw 'Unexpected process enumeration' }
    function Start-Sleep { }
    if ($Identity) {
        $exe = Join-Path $Root 'bin\jaxe.exe'
        $child = [pscustomobject]@{
            Id = 151; Handle = 1; Path = $exe; StartTime = (Get-Date); HasExited = $false; Stopped = $false
        }
        $child | Add-Member ScriptMethod Kill { $this.Stopped = $true }
        $child | Add-Member ScriptMethod Dispose {}
        $params = @{ GameId = $child.Id; GameStartTicks = $child.StartTime.ToUniversalTime().Ticks; GamePath = $exe }
        switch ($Identity) {
            'reused' { $child.StartTime = $child.StartTime.AddTicks(1) }
            'different' { $child.Path = Join-Path $Root 'another-install\bin\jaxe.exe' }
            'exited' { $child.HasExited = $true }
            'missing-log' { Remove-Item -LiteralPath (Join-Path $logs.FullName "perf-$run.csv") }
        }
        $other = Join-Path $logs.FullName 'perf-other.csv'
        @('unix_ms,fps,present_p99_ms,process_cpu_pct,preparing_ms,gpu_wait_ms,window_foreground') +
            @(foreach ($s in 100..125) { "$($s * 1000),98.5,23,80,10,5,1" }) | Set-Content -LiteralPath $other
        [IO.File]::SetLastWriteTimeUtc($other, [DateTime]::UtcNow.AddMinutes(1))
    }
    & $watch -Dir $dir -Root $Root -Quiet @params
    if ($Identity) {
        $result = Get-Content -LiteralPath (Join-Path $dir 'result.txt') -Raw
        if ($calls.Count -ne 1 -or $calls[0] -ne 151 -or
            $child.Stopped -ne ($Identity -in 'valid','missing-log')) { throw "Wrong child handling ($Identity)" }
        if ($Identity -eq 'valid') {
            if ($result -notmatch 'avg 48[.,]5 fps' -or !$result.Contains("perf-$run.csv")) { throw "Wrong CSV in $result" }
        } elseif ($result -notmatch 'Unscored drive' -or $result -match 'avg [0-9]' -or (Test-Path -LiteralPath $state)) {
            throw "Ambiguous run scored or saved ($Identity)"
        }
    } elseif ($calls.Count) { throw 'Offline scoring touched a process' }
    if (!$Identity -and $Ending -in 'legacy', 'oldlens', 'finished') {
        $result = Get-Content -LiteralPath (Join-Path $dir 'result.txt') -Raw
        $expected = switch ($Ending) { 'legacy' { '21%' } 'oldlens' { 'N/A' } default { '80%' } }
        if (!$result.Contains("process CPU $expected")) { throw "Expected CPU $expected in $result" }
    }
    if ($Ending -eq 'timeout') {
        $result = Get-Content (Join-Path $Dir 'result.txt') -Raw
        if ($result -notmatch 'world was not reached in 600 s' -or $result -match 'camera check|avg [0-9]|perf log|never started') { throw 'Wrong timeout result' }
    }
    if ($Ending -in 'cut', 'cleanup', 'focus', 'unknown') {
        $result = Get-Content -LiteralPath (Join-Path $dir 'result.txt') -Raw
        if ($result -notmatch 'Unscored drive' -or $result -match 'avg [0-9]') { throw "Scored an invalid benchmark ($Ending)" }
    }
    if ((Split-Path -Parent $dir) -ne $logs.FullName) { throw 'Unexpected benchmark path' }
    Remove-Item -LiteralPath $dir -Recurse -Force
}

try {
    foreach ($case in 'reused','different','gone','exited','missing-log','valid') {
        Invoke-TestLap $true 49 39 -Identity $case
    }
    if (!(Test-Path -LiteralPath $state)) { throw 'The verified run did not save its CPU comparison' }
    Remove-Item -LiteralPath $state
    $bench.DepthOfField = 'On'
    $bench.Extra = 'JAXE_DOF=on'
    if ((Get-Launch $hw $bench).Env.JAXE_DOF -ne 'off') { throw 'Detached benchmark inherited gameplay focus blur' }
    $bench.Extra = 'JAXE_DRIVE_CAMERA=0;JAXE_DOF=on'
    if ((Get-Launch $hw $bench).Env.JAXE_DOF -ne 'on') { throw 'Legacy camera lost its override' }
    if ($bench.DepthOfField -ne 'On') { throw 'Changed saved depth of field' }
    $play = [ordered]@{}
    foreach ($k in $Defaults.Keys) { $play[$k] = $Defaults[$k] }
    $play.DepthOfField = 'On'
    if ((Get-Launch $hw $play).Env.JAXE_DOF -ne 'on') { throw 'Play lost its depth of field' }
    # The engine keeps the game's blur when the key is absent, so Off has to be sent.
    $play.DepthOfField = 'Off'
    foreach ($forGame in $false, $true) {
        $play.Extra = ''
        if ((Get-Launch $hw $play -ForGame:$forGame).Env.JAXE_DOF -ne 'off') { throw "Depth of field Off was not sent (Play: $forGame)" }
        $play.Extra = 'JAXE_DOF=on'
        if ((Get-Launch $hw $play -ForGame:$forGame).Env.JAXE_DOF -ne 'on') { throw "Depth of field Off beat the Advanced override (Play: $forGame)" }
    }
    $bench.Mods = 'On'
    $bench.Extra = 'JAXE_NO_MODS=0'
    if ((Get-Launch $hw $bench).Env.JAXE_NO_MODS -ne '1') { throw 'Scored drive inherited Play mods' }
    $bench._Bench = 'custom'
    if ((Get-Launch $hw $bench).Env.JAXE_NO_MODS -ne '0') { throw 'Custom drive lost override' }
    $bench.Extra = ''
    if ((Get-Launch $hw $bench).Env.JAXE_NO_MODS -eq '1') { throw 'Custom drive lost enabled mods' }
    if ($bench.Mods -ne 'On') { throw 'Benchmark changed saved mod selection' }
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Custom benchmark entered comparison' }
    $bench._Bench = '1'
    $bench.Extra = 'JAXE_APU_WORKERS=1'
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial) { throw 'Extra override entered comparison' }
    $bench.Extra = ''
    Invoke-TestLap $true 60 40 'failed'
    Invoke-TestLap $true 60 40 'respawn'
    Invoke-TestLap $true 60 40 'stalled'
    Invoke-TestLap $true 60 40 'missing'
    Invoke-TestLap $true 60 40 'unknown'
    Invoke-TestLap $true 60 40 'focus'
    Invoke-TestLap $true 60 40 'cut'
    Invoke-TestLap $true 60 40 'cleanup'
    Invoke-TestLap $true 60 40 'timeout'
    Invoke-TestLap $true 60 40 'legacy'
    Invoke-TestLap $true 60 40 'oldlens'
    if (Test-Path -LiteralPath $state) { throw 'Failed, respawn or legacy camera run counted' }
    $key = (Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial.Key
    @{ Key = $key; Fps = 60; Low = 42 } | ConvertTo-Json | Set-Content -LiteralPath $state
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial.Fps) { throw 'Reused previous player-warp score' }
    @{ Key = $key; Camera = 'detached-v1'; Fps = 60; Low = 42 } | ConvertTo-Json | Set-Content -LiteralPath $state
    if ((Get-CpuBalance $hw $bench (Get-CpuWorkerPlan $hw)).Trial.Fps) { throw 'Reused previous lens score' }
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
    # An impossible 12700H layout cannot inherit a CPU profile. The GPU still selects async recording.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700H' 16 20 4
    Assert-Workers '' 0 0 5 8
    # Same SKU and logical count, but Windows now reports separate LP cores.
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6
    Invoke-TestLap $true 50 40
    Invoke-TestLap $false 50 40
    Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6 8
    Assert-Workers 'Intel hybrid' 0 0 5 5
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
