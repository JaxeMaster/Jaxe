# Exercise the launcher and F10 file handoff without starting a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
            $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|FlareChoices)$')) {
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
$Root = Join-Path $env:TEMP ('jaxe-sharpen-' + [guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Root 'bin'
$DataRoot = Join-Path $Root 'data'
$TitleId = 'synthetic'
$Ini = Join-Path $Root 'jaxe.ini'
$file = Join-Path $DataRoot "$TitleId\settings.ini"
$stamp = Join-Path $DataRoot "$TitleId\launcher-wrote.ini"
$hw = @{Gpu='RX 7800 XT'; Gen='RDNA3'; IsAMD=$true; VramGB=16; RamGB=32; Threads=16}
$levels = 'off','0.1','0.2','0.3','0.4','0.5','0.6','0.7','0.8','0.9','1.0'
function Set-F10Sharpening($value) {
    $text = [IO.File]::ReadAllText($file) -replace '(?m)^upscaler_sharpening = [^\r\n]*', "upscaler_sharpening = $value"
    [IO.File]::WriteAllText($file, $text)
}
function Write-Sharpening {
    $game = (Get-Launch $hw $s).Game
    Set-GameSettings $game
}
function Assert-Sharpening($pick, $value) {
    if ($s.D_upscaler_sharpening -ne $pick) { throw "Expected pick $pick, got $($s.D_upscaler_sharpening)" }
    $lines = @([IO.File]::ReadAllLines($file) -match '^upscaler_sharpening = ')
    if ($lines.Count -ne 1 -or $lines[0] -ne "upscaler_sharpening = $value" -or
        "upscaler_sharpening=$value" -notin [IO.File]::ReadAllLines($stamp)) {
        throw "Expected sharpening $value in game and stamp, got $lines"
    }
}
try {
    [void][IO.Directory]::CreateDirectory($Bin)
    $s = [ordered]@{}
    foreach ($key in $Defaults.Keys) { $s[$key] = $Defaults[$key] }
    $s.GameDir = $Root
    $s.SmoothOnce = '6'
    $s.Profile = 'High end'
    $choices = @{D_upscaler_sharpening = @('Profile') + $levels}
    Save-Settings $s
    Write-Sharpening
    Assert-Sharpening Profile 1
    'PASS unchanged profile'
    # Import from pre-upgrade stamps that only recorded the game's value.
    $older = [IO.File]::ReadAllLines($stamp) -notmatch '^pick_D_upscaler_sharpening='
    [IO.File]::WriteAllLines($stamp, [string[]]$older)
    Set-F10Sharpening '0.5'
    if (!(Sync-FromGameNow)) { throw 'Upgrade lost F10 change' }
    $unrelated = [IO.File]::ReadAllLines($stamp) -notmatch '^(pick_D_)?upscaler_sharpening='
    if (Compare-Object @($older -notmatch '^upscaler_sharpening=') $unrelated) { throw 'Unrelated marker changed' }
    if (Sync-FromGameNow) { throw 'Imported the same F10 value twice' }
    'PASS migration, unchanged markers and repeat activation'
    # The game can stay open across several launcher activations.
    foreach ($value in '0.2','0.6','1') {
        Set-F10Sharpening $value
        if (!(Sync-FromGameNow)) { throw "Missed a second F10 change to $value before Play" }
        $s = Load-Settings
    }
    Write-Sharpening
    Assert-Sharpening '1.0' '1.0'
    $s.D_upscaler_sharpening = 'Profile'
    Write-Sharpening
    'PASS repeated live sync and returning to the starting strength'
    foreach ($live in $true,$false) {
        if (!$live) { $choices = $null }
        foreach ($level in $levels) {
            $f10 = if ($level -eq '1.0') { '1' } else { $level }
            Set-F10Sharpening $f10
            if ($live -and !(Sync-FromGameNow)) { throw "Live sync missed $f10" }
            Write-Sharpening
            $s = Load-Settings
            Write-Sharpening
            Assert-Sharpening $level $level
        }
        Set-F10Sharpening default
        if ($live) { [void](Sync-FromGameNow) }
        Write-Sharpening
        Assert-Sharpening off off
        $s.D_upscaler_sharpening = 'Profile'
        Set-F10Sharpening '0.5'
        if ($live -and (Sync-FromGameNow)) { throw 'Pending Profile reset lost' }
        Write-Sharpening
        Assert-Sharpening Profile 1
        "PASS 11 levels, F10 default, restart and pending Profile reset, live sync $live"
    }
    Set-F10Sharpening '0.8'
    $s.D_upscaler_sharpening = '1.0'
    if (Sync-FromGameNow) { throw 'Pending same-strength launcher selection lost' }
    Write-Sharpening
    Assert-Sharpening '1.0' '1.0'
    Set-F10Sharpening 'invalid'
    Write-Sharpening
    Assert-Sharpening '1.0' '1.0'
    Set-F10Sharpening '0.3'
    Set-GameSettings (Get-Launch $hw $s).Game -TuneStep
    Assert-Sharpening '1.0' '1.0'
    'PASS pending pick, invalid file and Tune isolation'
    $s.FrameGen = 'Off'
    $s.D_upscaler_sharpening = 'Profile'
    $s.Upscaler = 'FSR'
    Write-Sharpening
    Assert-Sharpening Profile 1
    foreach ($mode in 'SR','RR') {
        $s.Upscaler = "ANR $mode (Experimental)"
        Save-Settings $s
        $s = Load-Settings
        if ((Get-Launch $hw $s).Env.JAXE_ANR -ne $mode.ToLower()) { throw "ANR $mode not selected" }
        Write-Sharpening
        Assert-Sharpening Profile '0.2'
        if (Sync-FromGameNow) { throw 'ANR default became a manual setting' }
        foreach ($pick in 'off','0.4','1.0') {
            $s.D_upscaler_sharpening = $pick
            Write-Sharpening
            Assert-Sharpening $pick $pick
        }
        Set-F10Sharpening '0.7'
        [void](Sync-FromGameNow)
        $s = Load-Settings
        Write-Sharpening
        Assert-Sharpening '0.7' '0.7'
        $s.D_upscaler_sharpening = 'Profile'
        Write-Sharpening
        Assert-Sharpening Profile '0.2'
        $s.Upscaler = if ($mode -eq 'SR') { 'FSR' } else { 'DLSS' }
        Write-Sharpening
        Assert-Sharpening Profile 1
    }
    $s.Upscaler = 'FSR'
    $s.FrameGen = 'ANR 2x (Native)'
    if ((Get-Launch $hw $s).Env.JAXE_FRAME_GENERATOR -ne 'anr') { throw 'ANR FG not selected' }
    Write-Sharpening
    Assert-Sharpening Profile 1
    $hw.VramGB = 8
    if ((Get-Profile $hw $s) -ne 'Low end') { throw 'Expected Low end profile' }
    Write-Sharpening
    Assert-Sharpening Profile 1
    $s.Upscaler = 'ANR RR (Experimental)'
    Write-Sharpening
    Assert-Sharpening Profile '0.2'
    $s.Upscaler = 'FSR'
    Write-Sharpening
    Assert-Sharpening Profile 1
    'PASS ANR SR/RR profile, manual and F10 sharpening, deselection and standalone FG'
} finally {
    foreach ($path in $file, $stamp, $Ini, (Split-Path $file), $DataRoot, $Bin, $Root) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}
