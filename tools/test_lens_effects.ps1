# Run in a fresh Windows PowerShell or pwsh STA process. No game or visible window.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Build = "$PSScriptRoot\..\target")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase, System.Windows.Forms
$Root = Split-Path (Resolve-Path $Launcher).Path
$Bin = (Resolve-Path $Build).Path
$ExeMain = Join-Path $Bin 'release\jaxe.exe'
if (!(Test-Path -LiteralPath $ExeMain)) {
    $Bin = Join-Path $Bin 'bin'
    $ExeMain = Join-Path $Bin 'jaxe.exe'
}
$ExeRx6000 = Join-Path $Bin 'jaxe-rx6000.exe'
$hw = @{Gen='RDNA4'; IsAMD=$true; VramGB=16}
$script:FlareEngines = @{}
$script:i18n = @{English=@{}}
$errors = $null
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
# Load the real helper functions, without running launcher startup, hardware probes or downloads.
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -or
        $n -is [Management.Automation.Language.AssignmentStatementAst]
}, $false)) {
    if (($node -is [Management.Automation.Language.FunctionDefinitionAst] -and
            $node.Name -notin 'Test-WindowsHdr','Get-UltrawideSize','Show-Tier') -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
            $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|FlareChoices|help|ModCatalog)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Test-WindowsHdr { $false }
function Get-UltrawideSize { $null }
function Show-Tier {
    Read-Form
    . $lensVisibility
}
$s = [ordered]@{}
foreach ($key in $Defaults.Keys) { $s[$key] = $Defaults[$key] }
$s.Engine = 'Newest'
$s.Resolution = '1080p'
$source = $ast.Extent.Text
$start = $source.IndexOf('$selectedEngine = Select-PlayEngine $hw $s')
$end = $source.IndexOf('$launchSummary = try', $start)
$lensVisibility = [scriptblock]::Create($source.Substring($start, $end - $start))
$script:searchActive = $false
$start = $source.IndexOf('# ---- the application and its look ----')
$end = $source.IndexOf('$script:uiApp.Resources.MergedDictionaries.Add', $start)
$end = $source.IndexOf("`n", $end)
. ([scriptblock]::Create($source.Substring($start, $end - $start)))
$start = $source.IndexOf('$script:uiSetting = $false', $end)
$end = $source.IndexOf('# A folder from the Explorer-style picker', $start)
. ([scriptblock]::Create($source.Substring($start, $end - $start)))
$script:uiRows = @{}
$boxes = @{}; $choices = @{}; $labels = @{}; $keyPage = @{}
$pDe = [pscustomobject]@{ Key='Detail'; Body=(New-Stack); Sections=(New-Object Collections.ArrayList) }
$start = $source.IndexOf('$script:lensSection = New-UiSection')
$end = $source.IndexOf('# =============================== Neural Rendering', $start)
. ([scriptblock]::Create($source.Substring($start, $end - $start)))
# Exercise the real reflection controls, including opening Detail after Ultra was saved.
$start = $source.IndexOf('$sec = New-UiSection $pDe ''Lighting and shadows''')
$end = $source.IndexOf('$sec = New-UiSection $pDe ''Effects''', $start)
$s.D_reflection_quality = 'ultra'
$s.D_global_illumination_quality = 'medium'
. ([scriptblock]::Create($source.Substring($start, $end - $start)))
$script:ready = $true
Initialize-SettingsPage $pDe
$gi = $boxes.D_global_illumination_quality
if ($gi.IsEnabled -or (Remove-Star (Get-Val $gi)) -ne 'high') {
    throw 'Saved Ultra must show GI High when the Detail page opens'
}
Show-Tier
if ($s.D_global_illumination_quality -ne 'medium') { throw 'Reading the form overwrote saved Medium' }
$boxes.D_reflection_quality.SelectedIndex = 3
foreach ($pick in 0,1,2,3) {
    $gi.SelectedIndex = $pick
    $saved = $s.D_global_illumination_quality
    $boxes.D_reflection_quality.SelectedIndex = 4
    Read-Form
    if ($gi.IsEnabled -or (Remove-Star (Get-Val $gi)) -ne 'high' -or
        $s.D_global_illumination_quality -ne $saved) { throw "Ultra lost GI choice $saved" }
    $boxes.D_reflection_quality.SelectedIndex = 3
    if (!$gi.IsEnabled -or $gi.SelectedIndex -ne $pick) { throw "Failed to restore GI choice $saved" }
}
$boxes.D_reflection_quality.SelectedIndex = 0
$gi.SelectedIndex = 0
'WPF Ultra locks GI to High and restores Profile, Low, Medium and High'

$performance = 'JAXE_SUBMIT_AHEAD','JAXE_SEND_AS_PREPARED','JAXE_FOLD_SENDS','JAXE_ASYNC_RESIDENT'
$baseline = Get-Launch $hw $s
foreach ($key in $performance) {
    if ($baseline.Env[$key] -ne 1) { throw "Missing current engine default $key" }
}
$previousExtra = $s.Extra
$s.Extra = (($performance + 'JAXE_AMD_SKIP_LENS_PREPASS','JAXE_GI_REFLECT_FIX','JAXE_CULL_FIRST','JAXE_AMD_PLAIN_BRANCHES') | ForEach-Object { "$_=0" }) -join ';'
$comparison = Get-Launch $hw $s
foreach ($entry in $s.Extra -split ';') {
    $key = $entry.Split('=')[0]
    if ("$($comparison.Env[$key])" -ne '0') { throw "Lost comparison setting $key" }
}
$s.Extra = $previousExtra

function Assert-Settings($expected, $rows) {
    $visible = @($script:lensSection.Items | Where-Object { $_.Border.Visibility -eq 'Visible' })
    if ($visible.Count -ne $rows) { throw "Expected $rows visible rows. Got $($visible.Key -join ', ')" }
    $launch = Get-Launch $hw $s
    $keys = @($launch.Env.Keys | Where-Object { $_ -match '^JAXE_(FOCUSED_FLARES|STARBURST|LENS_GHOSTS|SOFT_BLOOM|GLARE_PRECISION|BLOOM_PRECISION|EXPOSURE_WAIT|UPSCALER_AUTO_EXPOSURE)$' })
    if ($keys.Count -ne $expected.Count) { throw "Unexpected controls for $($s.LensEffects) $keys" }
    foreach ($k in $expected.Keys) {
        if ($launch.Env[$k] -cne $expected[$k]) { throw "Incorrect $k for $($s.LensEffects)" }
    }
    if ($launch.Game.lens_flare_intensity -ne '1.0') { throw 'Master slider overwritten' }
}

if (!$boxes.LensEffects.IsEnabled) { throw $script:uiRows.LensEffects.Hint.Text }
if ($s.LensEffects -ne 'Focused' -or $boxes.LensEffects.SelectedIndex -ne 3) { throw 'Expected Focused by default' }
Assert-Settings @{JAXE_FOCUSED_FLARES='1'} 2
if ((Get-Launch $hw $s -ForGame).Env.JAXE_FOCUSED_FLARES -ne '1') { throw 'Play lost the default' }
$s.Extra = 'JAXE_FOCUSED_FLARES=0'
Assert-Settings @{JAXE_FOCUSED_FLARES='0'} 2
$s.Extra = ''
$boxes.LensEffects.SelectedIndex = 0
Assert-Settings @{JAXE_FOCUSED_FLARES='0'} 2
$boxes.LensEffects.SelectedIndex = 3
Assert-Settings @{JAXE_FOCUSED_FLARES='1'} 2
$boxes.LensEffects.SelectedIndex = 1
Assert-Settings @{JAXE_FOCUSED_FLARES='0';JAXE_STARBURST='65';JAXE_LENS_GHOSTS='50';JAXE_SOFT_BLOOM='1'} 2
$boxes.LensEffects.SelectedIndex = 2
Assert-Settings @{JAXE_FOCUSED_FLARES='0'} 7
if ($script:uiRows.StarburstStrength.ProfBtn.Visibility -ne 'Collapsed') { throw 'Unexpected profile button' }
foreach ($index in 0..20) {
    $boxes.StarburstStrength.Value = $index
    $boxes.GhostStrength.Value = 20 - $index
    $envMap = @{}
    Set-LensEffects $hw $s $envMap
    $stars = if ($envMap.ContainsKey('JAXE_STARBURST')) { [int]$envMap.JAXE_STARBURST } else { 100 }
    $ghosts = if ($envMap.ContainsKey('JAXE_LENS_GHOSTS')) { [int]$envMap.JAXE_LENS_GHOSTS } else { 100 }
    if ($stars -ne 5 * $index -or $ghosts -ne 100 - 5 * $index) { throw "Gain mismatch at $index" }
}
$boxes.StarburstStrength.Value = 5
$boxes.GhostStrength.Value = 0
$boxes.LensBloom.SelectedIndex = 1
$boxes.LensPrecision.SelectedIndex = 3
$boxes.LensExposure.SelectedIndex = 3
$custom = @{JAXE_FOCUSED_FLARES='0';JAXE_STARBURST='25';JAXE_LENS_GHOSTS='0';JAXE_SOFT_BLOOM='1';JAXE_GLARE_PRECISION='1'
    JAXE_BLOOM_PRECISION='1';JAXE_EXPOSURE_WAIT='1';JAXE_UPSCALER_AUTO_EXPOSURE='1'}
Assert-Settings $custom 7
$Ini = [IO.Path]::GetTempFileName()
try {
    $s.GameDir = $Root
    foreach ($profile in @(
        @{Lines=@(); Expected='Focused'}
        @{Lines=@('LensEffects=Native'); Expected='Focused'}
        @{Lines=@('LensEffects=Native','StarburstStrength=25%'); Expected='Native'}
        @{Lines=@('LensEffects=Native','Extra=JAXE_LENS_GHOSTS=20'); Expected='Native'}
        @{Lines=@('LensEffects=Soft'); Expected='Soft'}
        @{Lines=@('LensEffects=Custom'); Expected='Custom'}
    )) {
        @("GameDir=$Root") + $profile.Lines | Set-Content -LiteralPath $Ini -Encoding UTF8
        $loaded = Load-Settings
        if ($loaded.LensEffects -ne $profile.Expected) { throw "Upgrade lost $($profile.Expected)" }
        $loaded.LensEffects = 'Native'
        Save-Settings $loaded
        $restored = Load-Settings
        if ($restored.LensEffects -ne 'Native' -or (Get-Launch $hw $restored).Env.JAXE_FOCUSED_FLARES -ne '0') {
            throw 'Native rollback lost on restart'
        }
    }
    Save-Settings $s
    $loaded = Load-Settings
    foreach ($key in $script:lensSection.Items.Key) {
        if ($loaded[$key] -ne $s[$key]) { throw "Saved value lost for $key" }
    }
} finally { Remove-Item -LiteralPath $Ini }
$boxes.LensEffects.SelectedIndex = 0
Assert-Settings @{JAXE_FOCUSED_FLARES='0'} 2
$boxes.LensEffects.SelectedIndex = 2
Assert-Settings $custom 7
$s.Extra = 'JAXE_LENS_GHOSTS=20'
$custom.JAXE_LENS_GHOSTS='20'
Assert-Settings $custom 7
$s.Extra = ''
$script:lensSection.Wrap.Measure([Windows.Size]::new(820, 1200))
if ($script:lensSection.Wrap.DesiredSize.Height -le 0) { throw 'Empty section' }
# RX 6000 Auto uses the current executable with a separate shader directory.
# A stale stamp or an explicit rollback still selects the legacy executable.
$alternate = $ExeRx6000
$originalBin = $Bin
$Bin = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$ExeRx6000 = Join-Path $Bin 'jaxe-rx6000.exe'
$Rx6000Stamp = Join-Path $Bin 'jaxe-rx6000.ver'
$shaders = Join-Path $Bin 'shader-replace-rx6000'
$Rx6000Ver = '3'
try {
    [void][IO.Directory]::CreateDirectory($shaders)
    [IO.File]::WriteAllText("$shaders\fixture.compute.dxil",'fixture')
    [IO.File]::WriteAllText($ExeRx6000,'fixture')
    $hw.Gen = 'RDNA2'
    $s.Engine = 'Auto'
    [IO.File]::WriteAllText($Rx6000Stamp, $Rx6000Ver)
    $boxes.LensEffects.SelectedIndex = 3
    Assert-Settings @{JAXE_FOCUSED_FLARES='1'} 2
    $boxes.LensEffects.SelectedIndex = 1
    $boxes.D_lens_flare_intensity.Value = 10
    Show-Tier
    $launch = Get-Launch $hw $s
    if (!$script:flareVisible -or !$boxes.LensEffects.IsEnabled -or
        $script:uiRows.D_lens_flare_intensity.Border.Visibility -ne 'Visible' -or
        $launch.Game.lens_flare_intensity -ne '0.5' -or
        $launch.Env.JAXE_SHADER_REPLACE -ne (Join-Path $Bin 'shader-replace-rx6000') -or
        $launch.Env.JAXE_STARBURST -ne '65' -or $launch.Env.JAXE_LENS_GHOSTS -ne '50' -or
        $launch.Env.JAXE_SOFT_BLOOM -ne '1') { throw 'RX 6000 Auto lost lens settings' }
    $boxes.D_lens_flare_intensity.Value = 20
    $boxes.LensEffects.SelectedIndex = 2
    $custom.JAXE_LENS_GHOSTS = '0'
    Assert-Settings $custom 7
    [IO.File]::WriteAllText($Rx6000Stamp, '2')
    Show-Tier
    if ($script:flareVisible -or $boxes.LensEffects.IsEnabled -or
        (Get-Launch $hw $s).Env.Contains('JAXE_FOCUSED_FLARES') -or (Get-Launch $hw $s).Env.JAXE_STARBURST) { throw 'Legacy engine received lens controls' }
    $hw.Gen = 'RDNA4'
    $s.Engine = 'RX 6000 build'
    $boxes.D_reflection_quality.SelectedIndex = 4
    if (!$gi.IsEnabled -or $gi.SelectedIndex -ne 0) { throw 'Legacy engine incorrectly locked GI' }
    $boxes.D_reflection_quality.SelectedIndex = 0
    $legacy = Get-Launch $hw $s
    foreach ($key in $performance) {
        if ($legacy.Env.Contains($key)) { throw "Legacy package received $key" }
    }
    Update-LensEffectsView
} finally {
    Remove-Item -LiteralPath "$shaders\fixture.compute.dxil", $ExeRx6000, $Rx6000Stamp -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $shaders, $Bin -ErrorAction SilentlyContinue
    $Bin = $originalBin
    $ExeRx6000 = $alternate
}
if ($boxes.LensEffects.IsEnabled -or $script:uiRows.LensEffects.Hint.Text -notmatch 'Newest') { throw 'Missing engine guidance' }
'WPF lens controls, presets, launch mapping, custom restore and engine guidance passed'
