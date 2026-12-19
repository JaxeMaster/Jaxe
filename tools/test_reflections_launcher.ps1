# Exercise real launcher choices, config persistence and F10 reconciliation without a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path, [ref]$null, [ref]$null)
$functions = 'Get-Launch','Set-ReflectionSettings','Get-UserSwitches','Load-Settings','Save-Settings','Set-GameSettings',
    'Get-LinkedFrameGen','Set-UploadPolicy','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile',
    'Get-Series','Get-SeriesProfile','Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality',
    'Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex','Set-StreamPolicy','Set-LensEffects',
    'Test-FlareEngine','Get-LensEffectsIssue','Test-MeshGuardGpu','Test-RadeonLightingFiles'
foreach ($node in $ast.EndBlock.Statements) {
    if (($node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in $functions) -or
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
$Root = Join-Path $env:TEMP ('jaxe-reflections-' + [guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Root 'bin'
$DataRoot = Join-Path $Root 'data'
$TitleId = 'synthetic'
$Ini = Join-Path $Root 'jaxe.ini'
$file = Join-Path $DataRoot "$TitleId\settings.ini"
$stamp = Join-Path $DataRoot "$TitleId\launcher-wrote.ini"
$hw = @{Gpu='RX 7800 XT'; Gen='RDNA3'; IsAMD=$true; VramGB=16; RamGB=32; Threads=16}
$choices = @{D_reflection_quality=@('Profile','low','medium','high','ultra'); D_global_illumination_quality=@('Profile','low','medium','high')}
function Assert-Reflection($quality, $full, $gi, [switch]$TuneStep) {
    $game = (Get-Launch $hw $s).Game
    Set-GameSettings $game -TuneStep:$TuneStep
    $expected = @{reflection_quality=$quality; full_size_reflections=$full; global_illumination_quality=$gi}
    foreach ($key in $expected.Keys) {
        $value = $expected[$key]
        if ($game[$key] -ne $value -or "$key = $value" -notin [IO.File]::ReadAllLines($file) -or
            "$key=$value" -notin [IO.File]::ReadAllLines($stamp)) { throw "Expected $key=$value, got $($game[$key])" }
    }
}
function Set-F10Reflection($quality) {
    $text = [IO.File]::ReadAllText($file) -replace '(?m)^reflection_quality = [^\r\n]*', "reflection_quality = $quality"
    [IO.File]::WriteAllText($file, $text)
}
try {
    [void][IO.Directory]::CreateDirectory($Bin)
    $s = [ordered]@{}
    foreach ($key in $Defaults.Keys) { $s[$key] = $Defaults[$key] }
    $s.GameDir = $Root
    $s.SmoothOnce = '6'
    $s.D_global_illumination_quality = 'high'
    $s.D_reflection_quality = 'high'
    Assert-Reflection high off high
    Set-F10Reflection ultra
    Assert-Reflection ultra on high
    $s = Load-Settings
    Assert-Reflection ultra on high
    Set-F10Reflection medium
    Assert-Reflection medium off high
    $s = Load-Settings
    Assert-Reflection medium off high
    'PASS reflection and full-size switch agree on the first write after F10 and on reload'

    Set-F10Reflection ultra
    $s.D_reflection_quality = 'Profile'
    Assert-Reflection medium off high
    if ($s.D_reflection_quality -ne 'Profile') { throw 'F10 replaced an explicit reset to Profile' }
    $guiChoices = $choices
    $choices = $null
    Set-F10Reflection ultra
    Assert-Reflection ultra on high
    Set-F10Reflection invalid
    Assert-Reflection ultra on high
    $choices = $guiChoices
    'PASS explicit reset to Profile, headless Ultra and rejection of an invalid value'

    $s.D_reflection_quality = 'ultra'
    $s.D_global_illumination_quality = 'ultra'
    $s.D_directional_shadow_quality = 'ultra'
    $s.Profile = 'Ultra'
    $s.Console = 'Ultra PC'
    Save-Settings $s
    $s = Load-Settings
    if ($s.D_reflection_quality -ne 'ultra' -or $s.D_global_illumination_quality -ne 'high' -or
        $s.D_directional_shadow_quality -ne 'high' -or $s.Profile -ne 'Auto' -or $s.Console -ne 'Profile') {
        throw 'Incorrect Ultra migration'
    }
    Assert-Reflection ultra on high
    Set-F10Reflection low
    $s.D_reflection_quality = 'high'
    Assert-Reflection high off high
    Set-F10Reflection ultra
    Assert-Reflection high off high -TuneStep
    'PASS Ultra migration, explicit launcher change and Tune isolation'

    $hw.VramGB = 8
    $s.D_global_illumination_quality = 'Profile'
    Assert-Reflection high off medium
    Set-F10Reflection ultra
    Assert-Reflection ultra on high
    Set-F10Reflection high
    Assert-Reflection high off medium
    $s.D_global_illumination_quality = 'medium'
    Set-F10Reflection ultra
    Assert-Reflection ultra on medium
    'PASS Low end GI promotion, release and explicit GI override'

    $s.D_reflection_quality = 'high'
    $s.D_global_illumination_quality = 'Profile'
    Assert-Reflection high off medium
    Set-F10Reflection ultra
    $text = [IO.File]::ReadAllText($file) -replace 'global_illumination_quality = medium', 'global_illumination_quality = low'
    [IO.File]::WriteAllText($file, $text)
    Assert-Reflection ultra on low
    $s = Load-Settings
    Assert-Reflection ultra on low
    'PASS a simultaneous F10 GI choice survives the Ultra change and reload'
} finally {
    if ((Split-Path $Root) -eq $env:TEMP -and (Split-Path $Root -Leaf) -match '^jaxe-reflections-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
