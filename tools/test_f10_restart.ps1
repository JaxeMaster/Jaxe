# F10 > Restart the game starts the launcher again without its window, while the window that started the first game
# stays open. Check the F10 picks after that restart and at the next Play from the window. No game is started.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
            $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|FlareChoices|Star)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Set-Title { $true }
function Test-WindowsHdr { $false }
function Get-UltrawideSize { $null }
function Test-Rx6000Package { $false }
function Test-OldEngine { $false }
function Select-PlayEngine { 'jaxe.exe' }
function Show-Tier {}
function Set-Val($key) { $script:shown[$key] = $s[$key] }

# The Detail rows as the window adds them, so a new row is covered without editing this test.
$rows = @{}
foreach ($call in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Add-Choice' }, $true)) {
    $e = $call.CommandElements
    if ($e[3].Value -like 'D_*') { $rows[$e[3].Value] = @(& ([scriptblock]::Create($e[4].Extent.Text)) | ForEach-Object { Remove-Star $_ }) }
}
if ($rows.Count -lt 15) { throw "Found only $($rows.Count) Detail rows" }

$Root = Join-Path $env:TEMP ('jaxe-f10-restart-' + [guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Root 'bin'
$DataRoot = Join-Path $Root 'data'
$TitleId = 'synthetic'
$Ini = Join-Path $Root 'jaxe.ini'
$file = Join-Path $DataRoot "$TitleId\settings.ini"
$stamp = Join-Path $DataRoot "$TitleId\launcher-wrote.ini"
$hw = @{Gpu='RX 9070 XT'; Gen='RDNA4'; IsAMD=$true; VramGB=16; RamGB=32; Threads=16}
function Get-InFile($key) { ([IO.File]::ReadAllLines($file) -match "^$key = ") -replace '^.* = ' }
function Set-F10($key, $value) {
    [IO.File]::WriteAllText($file, ([IO.File]::ReadAllText($file) -replace "(?m)^$key = [^\r\n]*", "$key = $value"))
}
# The Play button's own order: read the form, save, sync F10, write the game's settings.
function Invoke-Play { Save-Settings $s; [void](Sync-FromGame); Set-GameSettings (Get-Launch $hw $s).Game }
function Open-Window {
    foreach ($path in $file, $stamp, $Ini) { [IO.File]::Delete($path) }
    $script:choices = $rows
    $script:shown = @{}
    $script:xt = @{Text=''}
    $script:savedExtra = ''
    $script:s = [ordered]@{}
    foreach ($key in $Defaults.Keys) { $script:s[$key] = $Defaults[$key] }
    $script:s.GameDir = $Root
    $script:s.SmoothOnce = '6'
    Invoke-Play
}
# A separate process in the real case: it shares only the files with the window.
function Restart-FromF10 {
    $window = $script:s; $extra = $script:savedExtra; $picks = $script:savedPicks
    $script:choices = $null; $script:savedExtra = $null
    try {
        $script:s = Load-Settings
        [void](Sync-FromGame)
        Set-GameSettings (Get-Launch $hw $s).Game
    } finally { $script:s = $window; $script:choices = $rows; $script:savedExtra = $extra; $script:savedPicks = $picks }
    # The player comes back to the window.
    [void](Sync-FromGame)
}
try {
    foreach ($path in $Bin, (Split-Path $file)) { [void][IO.Directory]::CreateDirectory($path) }
    # The window's timer can notice the end of the first game before the second launcher reads the files, or not at all.
    foreach ($windowFirst in $true, $false) {
        $lost = @(); $count = 0
        foreach ($row in $rows.Keys | Sort-Object) {
            $key = $row.Substring(2)
            Open-Window
            $before = Get-InFile $key
            # Skip rows the launcher leaves out of the file until they are used.
            if ($null -eq $before) { continue }
            $pick = @($rows[$row] | Where-Object { $_ -notin 'Profile', $before -and ([string]$_ -replace '\.0$') -ne $before })[0]
            Set-F10 $key $pick
            if ($windowFirst) { [void](Sync-FromGame) }
            Restart-FromF10
            $second = Get-InFile $key
            Invoke-Play
            $third = Get-InFile $key
            $count++
            if ($second -ne $pick -or $third -ne $pick -or $s[$row] -ne $pick) {
                $lost += "$key $before to ${pick}: $second after the restart, $third at the next Play, row $($s[$row])"
            }
        }
        if ($lost.Count) { throw "F10 > Restart the game lost $($lost.Count) of $count picks (window first: $windowFirst)`n$($lost -join "`n")" }
        "PASS $count Detail picks survive a restart from F10 and the next Play, window first: $windowFirst"
    }

    # An edit made in the window after the restart is newer than the pick from F10.
    Open-Window
    Set-F10 'reflection_quality' 'low'
    Restart-FromF10
    $s.D_reflection_quality = 'high'
    Invoke-Play
    if ((Get-InFile 'reflection_quality') -ne 'high' -or (Load-Settings).D_reflection_quality -ne 'high') { throw 'A newer edit in the window lost to F10' }
    # So is a pick set back to what it was before F10.
    Open-Window
    $row = $s.D_reflection_quality; $old = Get-InFile 'reflection_quality'
    Set-F10 'reflection_quality' 'low'
    Restart-FromF10
    if ($s.D_reflection_quality -ne 'low') { throw 'The window did not take the pick from F10' }
    $s.D_reflection_quality = $row
    Invoke-Play
    if ($s.D_reflection_quality -ne $row -or (Get-InFile 'reflection_quality') -ne $old) { throw 'A pick set back in the window lost to F10' }
    # Resolution and Ultrawide are one choice: an edit of one is not mixed with the other from F10.
    Open-Window
    $script:choices = $rows + @{ Resolution = @('1080p','1440p') }
    $s.Resolution = '1080p'
    Save-Settings $s
    [IO.File]::WriteAllText($Ini, ([IO.File]::ReadAllText($Ini) -replace '(?m)^Ultrawide=[^\r\n]*', 'Ultrawide=3440x1440'))
    $s.Resolution = '1440p'
    Sync-FromRestart
    if ($s.Resolution -ne '1440p' -or $s.Ultrawide -ne 'Off') { throw 'An edited resolution was mixed with an ultrawide size from F10' }
    # So is a new preset, and other picks stay as they are.
    Open-Window
    $s.D_particle_quality = 'low'
    Invoke-Play
    Set-F10 'motion_blur' 'on'
    Restart-FromF10
    $s.Console = 'PS5 Pro'
    Invoke-Play
    if ($s.Console -ne 'PS5 Pro' -or $s.D_particle_quality -ne 'low' -or (Get-InFile 'particle_quality') -ne 'low') { throw 'The restart changed unrelated picks' }
    'PASS a newer edit in the window wins and unrelated picks stay'
} finally {
    foreach ($path in $file, $stamp, $Ini) { [IO.File]::Delete($path) }
    foreach ($path in (Split-Path $file), $DataRoot, $Bin, $Root) { if ([IO.Directory]::Exists($path)) { [IO.Directory]::Delete($path) } }
}
