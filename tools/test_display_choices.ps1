# Use the actual profile, synchronization and launch functions with private settings.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|BenchPreset|FlareChoices)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
foreach ($fn in $ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Read-Form'}, $true)) {
    . ([scriptblock]::Create($fn.Extent.Text))
}
function Set-Title { $true }
function Get-Val($box) { $box.Value }
$Root = Join-Path ([IO.Path]::GetTempPath()) ('jaxe-display-' + [guid]::NewGuid())
$Ini = Join-Path $Root 'jaxe.ini'
$DataRoot = Join-Path $Root 'data'
$TitleId = 'AABBCCDD'
$dir = Join-Path $DataRoot $TitleId
$UwIni = Join-Path $Root 'uw-options.ini'
$hw = @{ Gen='RDNA3'; Gpu='RX 7800 XT'; VramGB=16; RamGB=32; Threads=16; IsAMD=$true }
$NoGui = $true
$errorsFound = @()
try {
    [void][IO.Directory]::CreateDirectory($dir)
    $s = $Defaults
    $s.GameDir = $Root
    $s.UpscaleQuality = 'Quality'
    $s.ModMenu = 'Off'
    $s.Profile = 'High'
    foreach ($key in $LinkedUw.Keys) {
        if ($key -eq 'Off' -or $key -like 'Auto*') { continue }
        $s.Ultrawide = 'Off'
        $s.Resolution = $key
        Save-Settings $s
        $s = Load-Settings
        $l = Get-Launch $hw $s
        $want = $LinkedUw[$key]
        if ($l.Game.ultrawide -ne $want -or $l.Env.JAXE_ULTRAWIDE -ne $want) {
            $errorsFound += "$key emitted $($l.Game.resolution), $($l.Env.JAXE_ULTRAWIDE)"
        }
    }
    $s.Ultrawide = 'Auto (this monitor)'
    $s.Resolution = '1080p'
    # Stand in for a 3440x1440 primary desktop only.
    $original = (Get-Command Get-UltrawideSize).ScriptBlock
    function Get-UltrawideSize($pick) {
        if ($pick -like 'Auto*') { return 'auto' }
        & $original $pick
    }
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s
    if ($l.Game.resolution -ne '1920x1080' -or $l.Env.JAXE_ULTRAWIDE -ne 'auto') {
        $errorsFound += "Auto uses $($l.Game.resolution) instead of 1920x1080"
    }
    if ($errorsFound.Count) { throw ($errorsFound -join ', ') }
    $boxes = @{ Resolution = @{Value='5120x1440 (32:9)'} }
    Read-Form
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s
    if ($l.Game.ultrawide -ne '5120x1440') { throw 'New size lost to legacy Auto' }
    $boxes.Resolution.Value = '1080p'
    Read-Form
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s
    if ($l.Game.resolution -ne '1920x1080' -or $l.Env.JAXE_ULTRAWIDE -ne 'off') { throw 'Legacy override survived normal choice' }
    $boxes = @{}
    $s.CameraFov = '1.25'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s
    if ($l.Game.fov_scale -ne '1.25') { throw 'Launcher FOV did not reach Play' }
    Set-GameSettings $l.Game
    $path = Join-Path $dir 'settings.ini'
    $text = [IO.File]::ReadAllText($path) -replace '(?m)^ultrawide[ \t]*=.*','ultrawide=3440x1440'
    if ($text -notmatch '(?m)^fov_scale[ \t]*=[ \t]*1\.25\s*$') { throw 'FOV missing in settings.ini' }
    foreach ($factor in '0.85','1.75') {
        # Start each F10 edit from a fresh Play snapshot.
        Set-GameSettings (Get-Launch $hw $s).Game
        $text = $text -replace '(?m)^fov_scale[ \t]*=.*',"fov_scale=$factor"
        [IO.File]::WriteAllText($path,$text)
        if (!(Sync-FromGameNow)) { throw 'Missed F10 wide change' }
        $s = Load-Settings
        if ((Get-Launch $hw $s).Env.JAXE_ULTRAWIDE -ne '3440x1440') { throw 'F10 size did not survive restart' }
        if ($s.CameraFov -ne $factor -or (Get-Launch $hw $s).Game.fov_scale -ne $factor) {
            throw 'F10 camera setting lost on Play'
        }
    }
    'All six fixed choices, legacy Auto, mode switches, FOV, F10 and restart passed'
    # F10 can turn off what the launcher started as XeSS 3x. The linked AMD-NR row must follow,
    # or the suite asks for 3x again at the next Play.
    function Set-F10FrameGen($value) {
        $text = [IO.File]::ReadAllText($path) -replace '(?m)^frame_gen[ \t]*=[^\r\n]*', "frame_gen = $value"
        [IO.File]::WriteAllText($path, $text)
    }
    foreach ($suite in 'On','Off') {
        $s.Upscaler = 'XeSS'; $s.FrameRate = '30'; $s.AmdNrEnabled = $suite
        $s.FrameGen = 'XeSS 3x (OptiScaler)'; $s.AmdNrFgMode = 'XeFG 3x'
        Save-Settings $s
        Set-GameSettings (Get-Launch $hw $s).Game
        if ((Sync-FromGameNow) -or $s.AmdNrFgMode -ne 'XeFG 3x' -or (Get-Launch $hw $s).Env.JAXE_XESS_FG -ne '3') {
            throw "Frame generation changed without an F10 edit, suite $suite"
        }
        # A newer pick in the launcher wins over the edit in the game.
        Set-F10FrameGen 'off'
        $s.FrameGen = 'XeSS 4x (OptiScaler)'; $s.AmdNrFgMode = 'XeFG 4x'
        if ((Sync-FromGameNow) -or $s.AmdNrFgMode -ne 'XeFG 4x') { throw "F10 replaced a newer launcher pick, suite $suite" }
        Set-GameSettings (Get-Launch $hw $s).Game
        foreach ($edit in @('off','Off',$null), @('xess 2x','XeSS 2x','2')) {
            Set-F10FrameGen $edit[0]
            if (!(Sync-FromGameNow)) { throw "Missed F10 frame generation $($edit[0]), suite $suite" }
            $s = Load-Settings
            $l = Get-Launch $hw $s
            if ($s.FrameGen -ne $edit[1] -or $s.AmdNrFgMode -ne 'Off' -or $l.Env.JAXE_XESS_FG -ne $edit[2] -or $l.Env.JAXE_FRAME_GENERATION) {
                throw "F10 $($edit[0]), suite ${suite}: rows '$($s.FrameGen)' and '$($s.AmdNrFgMode)', next Play requests '$($l.Env.JAXE_XESS_FG)'"
            }
            Set-GameSettings $l.Game
        }
    }
    'F10 frame generation, linked AMD-NR row, newer launcher pick and switching back on passed'
} finally {
    if ((Split-Path -Leaf $Root) -match '^jaxe-display-[0-9a-f-]{36}$' -and
        (Split-Path -Parent $Root) -eq [IO.Path]::GetTempPath().TrimEnd('\','/')) {
        [IO.Directory]::Delete($Root, $true)
    }
}
