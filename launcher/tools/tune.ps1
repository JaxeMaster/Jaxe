# Runs the PowerShell launcher's own Measure-RunFps, Invoke-Tune and Start-Benchmark, and bench-watch.ps1, on made-up
# logs with a simulated clock. src-tauri/src/tune/parity.rs writes the cases and compares the results.
param(
    [Parameter(Mandatory)][string]$Release,
    # The cases as JSON, and where the results go.
    [Parameter(Mandatory)][string]$In,
    [Parameter(Mandatory)][string]$Out,
    # An empty folder to work in.
    [Parameter(Mandatory)][string]$Work
)
. (Join-Path $PSScriptRoot 'source.ps1')
# The launcher itself runs without it.
Set-StrictMode -Off
# Numbers as in English, whatever this PC speaks.
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture

foreach ($name in 'Measure-RunFps', 'Wait-TuneStep', 'Invoke-Tune', 'Get-Profile', 'Get-GameQuality', 'Get-GameFsrVersion', 'Start-Benchmark', 'Confirm-Rx6000Bench') {
    . (New-Piece (Find-Function $name).Extent.Text)
}
. (New-Piece (Find-Function 'Get-ProfileDisplay').Extent.Text.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$TestScreen'))
foreach ($name in 'TuneSteps', 'BenchPreset', 'LinkedQuality', 'LinkedFsr', 'LinkedRate', 'HighGame', 'LowGame') {
    $piece = $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
    . (New-Piece $piece.Extent.Text)
}

# Global, because bench-watch.ps1 is a script with variables of its own.
$start = [datetime]::new(2026, 12, 19, 12, 0, 0)
$global:clock = $start
$global:run = $null
function Get-Date($Format) { if ($Format) { $global:clock.ToString($Format) } else { $global:clock } }
function Get-Elapsed { ($global:clock - $global:run.At).TotalSeconds }
function Start-Sleep($Seconds) {
    $global:clock = $global:clock.AddSeconds($Seconds)
    if ($global:run -and $global:run.Case.late -and !$global:run.Late -and (Get-Elapsed) -ge $global:run.Case.lateAt) {
        [IO.File]::AppendAllText($global:run.Log, $global:run.Case.late)
        $global:run.Late = $true
    }
}
function Stop-Process([Parameter(ValueFromPipeline)]$InputObject, $Id, [switch]$Force) { process { if ($Id) { $global:run.Killed = $true } } }
function Get-Process { }
function Test-Ready { $true }
function Initialize-Cache { }
function Sync-FromGame { }
function Save-Settings { $script:saves++ }
function TL($key, $text) { $text }
function Show-Msg($text) { $script:told += $text; 'Yes' }
# What the game gets, as far as Tune compares it. The rules around it have tests of their own.
function Get-Launch($hw, $s) {
    $table = if ((Get-Profile $hw $s) -eq 'Low end') { $LowGame } else { $HighGame }
    $quality = if ($s.UpscaleQuality -eq 'Profile') { (Get-ProfileDisplay $hw $s).Quality } else { $s.UpscaleQuality }
    $game = @{
        upscaler_mode = Get-GameQuality $quality
        fsr_version = Get-GameFsrVersion $(if ($s.FsrVersion -eq 'Auto') { '4.1 (FSR 4)' } else { $s.FsrVersion })
    }
    foreach ($key in 'lod_scale', 'grass_lod', 'small_cull_threshold') { $game[$key] = if ($s["D_$key"] -eq 'Profile') { $table[$key] } else { $s["D_$key"] } }
    @{ Game = $game }
}
function Get-Pairs($table) { , [object[]]@(foreach ($k in $table.Keys) { , [string[]]@($k, [string]$table[$k]) }) }
function New-Settings($pairs) { $t = [ordered]@{}; foreach ($pair in $pairs) { $t[$pair[0]] = [string]$pair[1] }; $t }

function Start-Game($s, $hw, [string]$TuneInput) {
    if ($s.Contains('_Bench')) { $script:bench = $s; return }
    $case = $script:case.runs[$script:ran.Count]
    $log = Join-Path $Work ('run-{0}.log.err' -f ($script:ran.Count + 1))
    $global:run = @{ At = $global:clock; Case = $case; Log = $log; Late = $false; Closed = $false; Killed = $false; Settings = (Get-Pairs $s)
        Input = [string[]][IO.File]::ReadAllLines($TuneInput); InputPath = $TuneInput }
    $script:ran += $script:run
    if ($case.start -eq 'fails') { throw 'Simulated launch failure' }
    if ($case.start -eq 'refused') { return }
    [IO.File]::Delete($log)
    if ($null -ne $case.log) { [IO.File]::WriteAllText($log, $case.log) }
    $p = [pscustomobject]@{ Id = 7; JaxeRunLog = $log }
    $p | Add-Member ScriptProperty HasExited { $global:run.Closed -or ($null -ne $global:run.Case.exitsAt -and (Get-Elapsed) -ge $global:run.Case.exitsAt) }
    $p | Add-Member ScriptMethod CloseMainWindow { if (!$global:run.Case.deaf) { $global:run.Closed = $true }; $true }
    $p | Add-Member ScriptMethod Kill { $global:run.Killed = $true; $global:run.Closed = $true }
    $p | Add-Member ScriptMethod WaitForExit {
        param($ms)
        if ($this.HasExited) { return $true }
        $seconds = $ms / 1000
        if ($null -ne $global:run.Case.exitsAt) {
            $seconds = [Math]::Min([double]$seconds, [double]($global:run.Case.exitsAt - (Get-Elapsed)))
        }
        Start-Sleep $seconds
        $this.HasExited
    }
    $p
}

$cases = [IO.File]::ReadAllText($In) | ConvertFrom-Json
$result = [ordered]@{
    rates = [string[]]$LinkedRate.Keys
    preset = Get-Pairs $BenchPreset
}

$result.logs = [object[]]@(foreach ($path in $cases.logs) { @{ started = [bool](Measure-RunFps $path -Started); fps = Get-Given (Measure-RunFps $path) } })

$oldTemp = $env:TEMP
$Root = $Work
$env:TEMP = $Work
$Tune = 0
$NoGui = $true
$result.tunes = [object[]]@(foreach ($case in $cases.tunes) {
    $global:clock = $start
    $script:ran = @(); $script:told = @(); $script:saves = 0; $global:run = $null
    $hw = @{ Gen = $case.gen; Gpu = $case.gpu; VramGB = $case.vram; RamGB = 32; Threads = 16 }
    $TestScreen = @{ Width = $case.width; Height = [int]($case.width * 9 / 16) }
    $s = New-Settings $case.settings
    $display = Get-ProfileDisplay $hw $s
    $table = if ((Get-Profile $hw $s) -eq 'Low end') { $LowGame } else { $HighGame }
    $problem = $null
    $script:case = $case
    try { Invoke-Tune $case.target } catch { $problem = $_.Exception.Message }
    @{
        quality = $display.Quality; above = $display.MonitorAboveQuality
        detail = [string[]]@($table.lod_scale, $table.grass_lod, $table.small_cull_threshold)
        problem = $problem; told = [string[]]$script:told; saves = $script:saves; settings = Get-Pairs $s
        seconds = ($global:clock - $start).TotalSeconds
        runs = [object[]]@($script:ran | ForEach-Object { @{ settings = $_.Settings; input = $_.Input; killed = $_.Killed; leftInput = [IO.File]::Exists($_.InputPath) } })
        files = [string[]]@(Get-ChildItem -LiteralPath (Join-Path $Work 'logs') -Filter 'tune-*.txt' -ErrorAction SilentlyContinue | ForEach-Object { [IO.File]::ReadAllText($_.FullName); $_.Delete() })
    }
})
$global:run = $null

$result.presets = [object[]]@(foreach ($case in $cases.presets) {
    $env:JAXE_BENCH_SET = $case.own
    $script:bench = $null
    Start-Benchmark (New-Settings $case.settings) @{} | Out-Null
    , (Get-Pairs $script:bench)
})
$env:JAXE_BENCH_SET = $null
$env:TEMP = $oldTemp

# The scorer runs with PowerShell's own settings, as a program of its own.
$ErrorActionPreference = 'Continue'
$watch = Join-Path $Release 'bench-watch.ps1'
$result.laps = [object[]]@(foreach ($lap in $cases.laps) {
    $global:clock = $start
    & $watch -Dir $lap.dir -Root $lap.root -Quiet
    $state = Join-Path (Join-Path $lap.root 'logs') 'cpu-balance.json'
    @{
        seconds = ($global:clock - $start).TotalSeconds
        result = [string[]][IO.File]::ReadAllLines((Join-Path $lap.dir 'result.txt'))
        balance = Get-Given $(if ([IO.File]::Exists($state)) { [IO.File]::ReadAllText($state) })
    }
})
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject $result -Depth 8 -Compress), (New-Object Text.UTF8Encoding $false))
