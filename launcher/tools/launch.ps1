# Runs the PowerShell launcher's own Get-Launch, with everything it calls, over many PCs and settings.
# src-tauri/tests/launch.rs makes the cases and compares the results with what this launcher plans.
param(
    [Parameter(Mandatory)][string]$Release,
    # The installs and PCs in JSON, then a case in JSON on each line. The test says what is in them.
    [Parameter(Mandatory)][string]$Cases,
    # Gets a line for each case, its parts separated by U+001E and U+001F.
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')
# source.ps1 is stricter than the launcher, which reads fields that are not there.
Set-StrictMode -Off

# What only the PC can answer, and two tables without an order, which get one: the order they were filled in. In pairs:
# what is there, what replaces it.
$bounds = '[System.Windows.Forms.Screen]::PrimaryScreen.Bounds'
$swaps = @{
    'Get-Launch' = '$extra = @{}', '$extra = [ordered]@{}', '$extra.ContainsKey(', '$extra.Contains('
    'Get-CpuWorkerPlan' = '$flags = @{}', '$flags = [ordered]@{}'
    'Get-ProfileDisplay' = $bounds, '$testScreen'
    'Get-UltrawideSize' = $bounds, '$testScreen'
}
foreach ($name in 'Test-WantOldEngine', 'Test-Rx6000Package', 'Test-OldEngine', 'Select-PlayEngine', 'Test-FlareEngine', 'Remove-Star',
    'Get-ProfileDisplay', 'Get-Series', 'Get-SeriesProfile', 'Get-Profile', 'Get-ThemeHex', 'Resolve-AmdNrQuick', 'Get-LinkedFrameGen',
    'Set-RadeonLighting', 'Test-MeshGuardGpu', 'Set-UploadPolicy', 'Set-StreamPolicy', 'Get-LensEffectsIssue', 'Set-LensEffects',
    'Get-IntelModel', 'Get-CpuWorkerPlan', 'Get-CpuBalance', 'Set-ReflectionSettings', 'Get-UltrawideSize', 'Get-GameDisplay',
    'Get-GameResolution', 'Get-GameUltrawide', 'Get-GameQuality', 'Get-GameFsrVersion', 'Set-FrameGenKey', 'Get-Launch', 'Get-LaunchPreview', 'Protect-ReportSecrets') {
    $text = (Find-Function $name).Extent.Text
    $pairs = $swaps[$name]
    for ($n = 0; $n -lt $pairs.Count; $n += 2) {
        $from, $to = $pairs[$n, ($n + 1)]
        if (!$text.Contains($from)) { throw "$name no longer has: $from" }
        $text = $text.Replace($from, $to)
    }
    . (New-Piece $text)
}
function Get-Assignment([string]$name) {
    $piece = $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
    if (!$piece) { throw "The launcher no longer sets `$$name" }
    New-Piece $piece.Extent.Text
}
foreach ($name in 'GameKeys', 'HighGame', 'LowGame', 'UltraGame', 'SeriesProfiles', 'Rx6000Ver', 'LinkedQuality', 'LinkedFsr',
    'LinkedFrameGen', 'LinkedRes', 'LinkedUw', 'LinkedDisplay', 'LinkedRate', 'LinkedFov', 'LinkedAntiLag') { . (Get-Assignment $name) }
$places = foreach ($name in 'Root', 'Bin', 'Exe', 'ExeMain', 'ExeRx6000', 'Rx6000Stamp', 'UwDir', 'UwIni', 'Version') { Get-Assignment $name }
$FlareEngines = @{}

# Get-Launch makes the benchmark's folder and writes a file into it. This launcher does that apart from the plan.
function New-Item { }
function Set-Content { param($LiteralPath, $Encoding, [Parameter(ValueFromPipeline)]$Value) process { $script:trial += "$Value" } }
function Test-WindowsHdr { $script:testHdr }

$json = [IO.File]::ReadAllLines($Cases)
$given = $json[0] | ConvertFrom-Json
$field = [string][char]0x1E; $part = [string][char]0x1F
function Join-Table($table, $keys) { @(foreach ($k in $keys) { "$k=$($table[$k])" }) -join $part }
function New-Hardware($h) {
    if (!$h) { return }
    $c = $h.layout
    [pscustomobject]@{ Gpu = $h.gpu; Gen = $h.gen; IsAMD = [bool]$h.amd; DriverVersion = $h.driver; VramGB = [int]$h.vram
        ClassicVramGB = $h.classicVram; RamGB = [int]$h.ram; Threads = [int]$h.threads; Cpu = $h.cpu; CpuVendor = $h.vendor
        CpuLayout = if ($c) { [pscustomobject]@{ Cores = [int]$c[0]; Threads = [int]$c[1]; Fast = [int]$c[2]; FastThreads = [int]$c[3]; Classes = [int]$c[4]; Middle = [int]$c[5] } } }
}
Remove-Item env:JAXE_*
$now = -1
$lines = New-Object Collections.Generic.List[string]
# First the Intel processors it knows, which the names of the PCs alone would not show.
[void](Get-IntelModel 'Intel Core i5-12400F')
$lines.Add((@($IntelLayouts.Values | ForEach-Object { $_.Model, $_.Fast, $_.Efficient, $_.LP, $_.Threads -join ' ' }) -join $part))
foreach ($line in ($json | Select-Object -Skip 1)) {
    $case = $line | ConvertFrom-Json
    if ($case.room -ne $now) {
        $now = $case.room
        $room = $given.rooms[$now]
        $ReleaseRoot = $room.root
        foreach ($piece in $places) { . $piece }
        $DataRoot = $room.data; $Cache = $room.cache; $TitleId = $room.title; $GameExeName = $room.exe
        $IdentityName = 'Default'
        $FlareEngines.Clear()
    }
    $hw = New-Hardware $given.machines[$case.machine]
    if ($null -ne $case.updated) {
        # Classic plans for the adapter Windows named, and knows the one the engine named.
        $updatedHardware = New-Hardware $given.machines[$case.updated]; $classicHardware = $hw
    } else { $updatedHardware = $hw; $classicHardware = $hw.PSObject.Copy() }
    $testScreen = @{ Width = [int]$case.screen[0]; Height = [int]$case.screen[1] }
    $testHdr = $case.hdr
    $env:RUST_LOG = $case.rustLog
    $IrradianceLimit = $case.options -contains 'limit'; $Rx6700Test = $case.options -contains 'rx6700'
    $MeshGuardTest = $case.options -contains 'guard'; $MeshLaneTest = $case.options -contains 'lane'

    $s = [ordered]@{}
    foreach ($pair in $given.defaults) { $s[$pair[0]] = $pair[1] }
    foreach ($set in $case.settings) { $s[$set[0]] = $set[1] }
    if ($case.bench) { $s['_Bench'] = $case.bench }
    $menus = if ($case.menus) { @{ Vise = $case.menus[0]; Kerosene = $case.menus[1] } }
    $trial = ''
    # Whether the quick neural setup changes something.
    $resolved = Resolve-AmdNrQuick $s $hw
    $neural = @(foreach ($k in $s.Keys) { if ($s[$k] -cne $resolved[$k]) { "$k=$($resolved[$k])" } }) -join $part
    $engine = Select-PlayEngine $hw $s
    $lens = !(Get-LensEffectsIssue $hw $s)
    try {
        $l = Get-Launch $hw $s -ForGame:($case.play) -Menus $menus
        $opti = if ($l.Opti) { $l.Opti.Mode, $l.Opti.Count, $l.Opti.Upscaler, $l.Opti.Fsr31 -join '|' }
        $suite = if ($l.AmdNr) { @(foreach ($p in $l.AmdNr.PSObject.Properties) { "$($p.Name)=$($p.Value)" }) -join $part }
        $first = if ($trial) { $t = $trial | ConvertFrom-Json; "$($t.Key)$part$($t.Fps)$part$($t.Low)" }
        $preview = $null; $dry = $null
        if ($case.preview) {
            # As Start-Game does. Windows has no variable without a value.
            foreach ($k in $l.Env.Keys) { if ("$($l.Env[$k])") { Set-Item "env:$k" "$($l.Env[$k])" } }
            $preview = @(Get-LaunchPreview $s $hw $l $engine (@('run') + $l.Cmd) -Resolved) -join $part
            Remove-Item env:JAXE_*
            $dry = @(Get-LaunchPreview $s $hw) -join $part
        }
        # In quotes: an if without a result is left out of a list.
        $lines.Add((@(
            'plan', $neural, $engine, $lens, (Join-Table $l.Env $l.Env.Keys), ($l.Cmd -join $part),
            (Join-Table $l.Game ($l.Game.Keys | Sort-Object)), $l.Summary, "$opti", "$suite", $l.Release, $l.FirstDred, $l.CaptureOnce,
            $l.CpuPolicy, "$($l.FlickerEngine)", $l.NvidiaMeshAvailable, $l.LightingAvailable, $l.LightingDefault,
            ($l.LightingConflicts -join $part), "$($s['_Bench'])", "$first", "$preview", "$dry") -join $field))
    } catch { $lines.Add(('error', $neural, "$_" -join $field)) }
}
[IO.File]::WriteAllText($Out, (($lines -join "`n") -replace "`r", ''), (New-Object Text.UTF8Encoding $false))
