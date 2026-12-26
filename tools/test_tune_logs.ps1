# Run the real Auto Tune loop and FPS reader with synthetic logs and a simulated clock.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($fn in $ast.EndBlock.Statements) {
    if ($fn -is [Management.Automation.Language.FunctionDefinitionAst] -and $fn.Name -in 'Invoke-Tune','Wait-TuneStep','Measure-RunFps') {
        . ([scriptblock]::Create($fn.Extent.Text))
    }
}
$Root = Join-Path $env:TEMP ('jaxe [tune] ' + [guid]::NewGuid().ToString('N'))
$oldTemp = $env:TEMP
$hw = @{Gen='RDNA2'}
$TuneSteps = @(@{N='baseline'},@{N='lower';D_lod_scale='0.75'})
$Tune = 60
$start = [datetime]::new(2026,12,19,12,0,0)
function Get-ProfileDisplay { @{Quality='Quality'} }
function Get-Launch($hw,$run) { @{Game=@{lod_scale=$run.D_lod_scale}} }
function Test-Ready { $true }
function Get-Process {}
function Initialize-Cache {}
function Sync-FromGame {}
function Save-Settings { $script:saves++ }
function Get-Date($Format) {
    if ($Format) { return $clock.ToString($Format) }
    $clock
}
function Write-Samples($path, $at, $fps, $draws, $count) {
    $lines = foreach ($i in 0..($count - 1)) {
        $stamp = $at.AddSeconds($i).ToString('yyyy-MM-ddTHH:mm:ss.fffZ')
        "$stamp INFO jaxe_gpu::host: $fps fps, 15 ms/frame (test), $draws draws/frame"
    }
    [IO.File]::AppendAllLines($path, [string[]]$lines)
}
function Start-Game($run, $hw, $TuneInput) {
    $script:runs++
    $script:errFile = "$Root\logs\run-20261219-12000$runs.log.err"
    $process = [pscustomobject]@{HasExited=$true; JaxeRunLog=$errFile}
    if ($case -eq 'no log') { return $process }
    if ($case -eq 'failed start' -and $runs -eq 2) { return }
    if ($case -in 'menu','late') {
        Write-Samples $errFile $start 100 1499 60
        $process.HasExited = $false
        $process | Add-Member ScriptMethod CloseMainWindow { $this.HasExited = $true }
        $process | Add-Member ScriptMethod WaitForExit {
            param($milliseconds)
            Step-TestClock $milliseconds
            $this.HasExited
        }
    } elseif ($case -eq 'short' -and $runs -eq 2) {
        Write-Samples $errFile $start 95 1500 47
    } else {
        $at = if ($case -eq 'midnight') { $start.Date.AddSeconds(86380) } else { $start }
        $speed = if ($runs -eq 1) { 45 } elseif ($case -eq 'closest') { 39 } else { 65 }
        Write-Samples $errFile $at $speed 1500 48
    }
    $process
}
function Step-TestClock($milliseconds) {
    $script:clock = $clock.AddMilliseconds($milliseconds)
    if ($case -eq 'late' -and ($clock - $start).TotalSeconds -eq 123) {
        Write-Samples $errFile $clock 62 1500 48
    }
}
try {
    [void][IO.Directory]::CreateDirectory("$Root\logs")
    $env:TEMP = $Root
    $failed = @()
    foreach ($case in 'normal','closest','midnight','menu','late','short','unrelated','no log','failed start') {
        $clock = $start
        $runs = $saves = 0
        $s = [ordered]@{FrameRate='30';Resolution='1440p';D_lod_scale='0.5'}
        foreach ($file in Get-ChildItem -LiteralPath "$Root\logs" -File) { [IO.File]::Delete($file.FullName) }
        if ($case -in 'unrelated','no log') {
            $other = "$Root\logs\run-20261218-010101.log.err"
            Write-Samples $other $start 99 5000 60
            [IO.File]::SetLastWriteTimeUtc($other, [datetime]::UtcNow.AddDays(1))
        }
        try {
            $report = Invoke-Tune 60
            if ($case -in 'normal','unrelated','midnight') {
                if ($runs -ne 2 -or $saves -ne 1 -or $s.D_lod_scale -ne '0.75' -or
                    $report -notmatch '45 fps' -or $report -notmatch '65 fps' -or $report -match '99 fps') {
                    throw "Expected the second step, got $runs runs and $report"
                }
            } elseif ($case -eq 'closest') {
                if ($runs -ne 2 -or $saves -ne 1 -or $s.D_lod_scale -ne 'Profile' -or
                    $report -notmatch 'kept the closest: baseline') { throw 'Lost best complete result below target' }
            } elseif ($case -eq 'late') {
                if ($runs -ne 1 -or $saves -ne 1 -or $report -notmatch '62 fps' -or ($clock - $start).TotalSeconds -lt 223) {
                    throw "Started timing before the first eligible sample. $report"
                }
            } else {
                $expected = if ($case -in 'short','failed start') { 2 } else { 1 }
                if ($runs -ne $expected -or $saves -or $s.FrameRate -ne '30' -or $s.D_lod_scale -ne '0.5' -or
                    $report -notmatch 'unchanged') { throw "Incomplete run, got $runs starts and $saves saves. $report" }
            }
            $log = @(Get-ChildItem -LiteralPath "$Root\logs" -Filter 'tune-*.txt')
            if ($report -notmatch 'run-20261219-120001\.log\.err' -or $report.Contains($Root)) { throw 'Wrong run log name' }
            if ($log.Count -ne 1 -or $report -notlike "*$($log[0].Name)*" -or
                [IO.File]::ReadAllText($log[0].FullName).Trim() -ne $report.Trim()) { throw 'Missing Tune report location or mismatched content' }
            "PASS $case"
        } catch { $failed += "$case - $($_.Exception.Message)" }
    }
    if ($failed.Count) { throw ($failed -join [Environment]::NewLine) }

    $path = "$Root\logs\shared.log"
    Write-Samples $path $start 62.5 1500 48
    $lock = [IO.File]::Open($path, 'Open', 'ReadWrite', 'None')
    try {
        if (Measure-RunFps $path) { throw 'Scored a locked log' }
    } finally { $lock.Dispose() }
    $writer = [IO.File]::Open($path, 'Open', 'Write', 'ReadWrite')
    try {
        if (!(Measure-RunFps $path -Started) -or (Measure-RunFps $path) -ne 62.5) { throw 'Missed shared log' }
    } finally { $writer.Dispose() }
    'PASS locked and shared logs'
    foreach ($case in @(@(6,5,20),@(5,4,20),@(4,4,30),@(4,5,40))) {
        $slow,$fast,$expected = $case
        [IO.File]::Delete($path)
        Write-Samples $path $start 20 1500 (40 + $slow)
        Write-Samples $path $start.AddSeconds(40 + $slow) 40 1500 $fast
        $actual = Measure-RunFps $path
        if ($actual -ne $expected) { throw "$slow slow and $fast fast readings scored $actual instead of $expected" }
    }
    'PASS odd and even FPS medians'
} finally {
    $env:TEMP = $oldTemp
    if ((Split-Path $Root -Parent) -eq $oldTemp.TrimEnd('\') -and (Split-Path $Root -Leaf) -match '^jaxe \[tune\] [a-f0-9]{32}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
