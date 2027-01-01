# Only the launcher supplies a child identity. Offline scoring never touches a process.
param([Parameter(Mandatory)][string]$Dir, [string]$Root, [int]$MaxMin = 25, [switch]$Quiet,
    [int]$GameId, [long]$GameStartTicks, [string]$GamePath)
if (-not $Root) { $Root = Split-Path -Parent $MyInvocation.MyCommand.Path }
# Compare complete, death-free laps only. Reading the trial from this run's
# directory prevents a failed or unrelated benchmark from changing the choice.
function Save-CpuTrial($Dir, $Root, $Fps, $Low) {
    $path = Join-Path $Dir 'cpu-trial.json'
    if (![IO.File]::Exists($path)) { return }
    try {
        $trial = Get-Content -LiteralPath $path -Raw -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop
        if (!$trial.Key -or $Fps -le 0 -or $Low -le 0) { return }
        if (!$trial.Fps) {
            $result = @{ Key = $trial.Key; Camera = 'detached-v2'; Fps = $Fps; Low = $Low }
            $message = 'CPU balancing was on. Run the benchmark again to compare it with the original worker settings.'
        } else {
            # Allow for run-to-run noise and reject a drop in 1% lows.
            $keep = $trial.Fps -ge (1.02 * $Fps) -and $trial.Low -ge $Low
            $result = @{ Key = $trial.Key; Enabled = $keep }
            $state = if ($keep) { 'on' } else { 'off' }
            $message = 'CPU balancing set to {0}. Balanced {1:N1} FPS (1% low {2:N1}), original {3:N1} FPS (1% low {4:N1}).' -f $state, $trial.Fps, $trial.Low, $Fps, $Low
        }
        $result | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Root 'logs\cpu-balance.json') -Encoding UTF8 -ErrorAction Stop
        $message
    } catch { 'Could not save the CPU benchmark comparison.' }
}

$done = Join-Path $Dir 'done.txt'
$logs = Join-Path $Root 'logs'
$failure = $null
$csv = $null
if ((Split-Path -Leaf $Dir) -notmatch '^bench-([0-9]{8}-[0-9]{6}-[a-fA-F0-9]{32})$') {
    $failure = 'Missing benchmark run ID.'
} else {
    $csvPath = Join-Path $logs "perf-$($Matches[1]).csv"
}
if (!$failure -and ($PSBoundParameters.ContainsKey('GameId') -or $GameStartTicks -or $GamePath)) {
    $game = $null
    try {
        if ($GameId -le 0 -or $GameStartTicks -le 0 -or
            $GamePath -notin @((Join-Path $Root 'bin\jaxe.exe'), (Join-Path $Root 'bin\jaxe-rx6000.exe'))) {
            throw 'Invalid benchmark child identity.'
        }
        $game = Get-Process -Id $GameId -ErrorAction Stop
        # Pin the handle before checking identity and keep it through termination.
        # Looking up the PID again could target a different process after exit.
        if (!$game -or !$game.Handle -or $game.HasExited -or $game.Id -ne $GameId -or
            $game.StartTime.ToUniversalTime().Ticks -ne $GameStartTicks -or $game.Path -ne $GamePath) {
            throw 'Benchmark child unavailable or changed.'
        }
        $until = (Get-Date).AddMinutes($MaxMin)
        while (!(Test-Path -LiteralPath $done) -and !$game.HasExited -and (Get-Date) -lt $until) {
            Start-Sleep 2
        }
        if (!$game.HasExited) { Start-Sleep 2 }
        if (!$game.HasExited) { $game.Kill() }
        if (!(Test-Path -LiteralPath $done)) { $failure = 'Benchmark ended without a completion marker.' }
    } catch {
        $failure = 'Could not verify or close the benchmark child.'
    } finally {
        if ($game) { $game.Dispose() }
    }
}
if (!$failure) { $csv = Get-Item -LiteralPath $csvPath -ErrorAction SilentlyContinue }

$tp = Join-Path $Dir 'tp-log.txt'
$lines = if (Test-Path -LiteralPath $tp) { Get-Content -LiteralPath $tp } else { @() }
$start = $lines | Where-Object { $_ -match 'lap 1 start(ed)? unix=([\d.]+)' } | Select-Object -First 1 | ForEach-Object { [double]([regex]::Match($_, 'unix=([\d.]+)').Groups[1].Value) }
$end = $lines | Where-Object { $_ -match '(finished|stopped|failed).*unix=([\d.]+)' } | Select-Object -Last 1 | ForEach-Object { [double]([regex]::Match($_, 'unix=([\d.]+)').Groups[1].Value) }
$deaths = @($lines | Where-Object { $_ -match 'DEATH/RESPAWN' }).Count

$out = @()
$camera = @($lines | Where-Object { $_ -match 'viewport check (pass|invalid) ' })
$validView = $camera.Count -eq 1 -and $camera[0] -match 'viewport check pass '
$detached = @($lines -match 'detached camera v[0-9]+,').Count -gt 0
$currentView = @($lines -match 'detached camera v2,').Count -eq 1
if ($detached) {
    $checks = @($lines -match 'detached=true camera mismatches=')
    $validView = $validView -and $checks.Count -eq 1 -and $checks[0] -match 'mismatches=0\s*$' -and
        (Test-Path -LiteralPath $done) -and ([string](Get-Content -LiteralPath $done -Raw)).Trim() -eq 'drive benchmark done'
}
$reason = if (Test-Path -LiteralPath $done) { ([string](Get-Content -LiteralPath $done -Raw)).Trim() }
$timedOut = !$start -and $reason -match '^STOP: the world was not reached in (\d+) s$'
if ($timedOut) {
    $out += "Unscored drive. The world was not reached in $($Matches[1]) s."
}
elseif (!$validView) { $out += 'Unscored drive. The camera check failed or was missing.' }
if ($camera.Count) { $out += $camera[-1] }
if ($timedOut) { $out += 'See tp-log.txt and the run log for loading details.' }
elseif ($failure) { $out += "Unscored drive. $failure" }
elseif (!$csv -or $csv.PSIsContainer) { $out += 'Unscored drive. No matching performance log. Check that the engine supports benchmark logging.' }
elseif (!$validView) { $out += 'Discard this lap and check tp-log.txt.' }
elseif (-not $start) { $out += "The fly never started (see $tp and the run log)." }
else {
    if (-not $end) { $end = [double]::MaxValue }
    $lapRows = @(Import-Csv -LiteralPath $csv.FullName | Where-Object { $t = [double]$_.unix_ms / 1000; $t -ge $start -and $t -le $end })
    $rows = @($lapRows | Where-Object { [double]$_.unix_ms / 1000 -ge ($start + 5) -and [double]$_.fps -gt 0 })
    $badFocus = @($lapRows | Where-Object { $_.window_foreground -ne '1' }).Count
    if ($badFocus) { $out += "Unscored drive. Game window focus lost or unverified in $badFocus of $($lapRows.Count) samples." }
    elseif ($rows.Count -lt 10) { $out += "Too few perf rows in the lap window ($($rows.Count))." }
    else {
        $fps = @($rows | ForEach-Object { [double]$_.fps } | Sort-Object)
        $p99 = @($rows | ForEach-Object { [double]$_.present_p99_ms } | Sort-Object)
        $avg = ($fps | Measure-Object -Average).Average
        $low1 = $fps[[math]::Floor($fps.Count * 0.01)]
        $low5 = $fps[[math]::Floor($fps.Count * 0.05)]
        $at60 = 100 * @($fps | Where-Object { $_ -ge 58 }).Count / $fps.Count
        $worstMs = $p99[-1]
        $out += ('avg {0:N1} fps | 1% low {1:N1} | 5% low {2:N1} | seconds at 58+ fps {3:N0}% | worst p99 frame {4:N1} ms | {5} s | deaths {6}' -f $avg, $low1, $low5, $at60, $worstMs, $fps.Count, $deaths)
        # A stale snapshot leaves this cell blank. Casting it to double would
        # count the entire missing sample as zero, especially during stalls.
        $cpu = ($rows | ForEach-Object {
            $value = 0.0
            if ([double]::TryParse($_.process_cpu_pct, [Globalization.NumberStyles]::Float,
                    [Globalization.CultureInfo]::InvariantCulture, [ref]$value) -and
                    $value -ge 0 -and $value -le 100) { $value }
        } | Measure-Object -Average).Average
        $cpuText = if ($null -eq $cpu) { 'N/A' } else { '{0:N0}%' -f $cpu }
        $prep = ($rows | ForEach-Object { [double]$_.preparing_ms } | Measure-Object -Average).Average
        $gw = ($rows | ForEach-Object { [double]$_.gpu_wait_ms } | Measure-Object -Average).Average
        $out += ('host: preparing {0:N1} ms, waiting for card {1:N1} ms, process CPU {2}' -f $prep, $gw, $cpuText)
        if ($currentView -and $validView -and !$deaths -and (Test-Path -LiteralPath $done) -and ($lines -match 'finished.*unix=') -and
            !($lines -match '(stopped|failed).*unix=')) {
            $comparison = Save-CpuTrial $Dir $Root $avg $low1
            if ($comparison) { $out += $comparison }
        }
    }
}
if (!$timedOut -and $csv) { $out += "perf log: $($csv.FullName)" }
$out | Set-Content -LiteralPath (Join-Path $Dir 'result.txt') -Encoding UTF8
if (-not $Quiet) {
    Add-Type -AssemblyName PresentationFramework
    [void][Windows.MessageBox]::Show(($out -join "`n`n"), 'jaxe benchmark result')
}
