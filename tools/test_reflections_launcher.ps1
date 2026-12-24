# Exercise real launcher choices, config persistence and F10 reconciliation without a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path, [ref]$null, [ref]$null)
$functions = 'Get-Launch','Set-ReflectionSettings','Get-UserSwitches','Load-Settings','Save-Settings','Set-GameSettings',
    'Sync-FromGameNow','Get-LinkedFrameGen','Set-UploadPolicy','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile','Get-ProfileDisplay',
    'Get-Series','Get-SeriesProfile','Get-GpuGeneration','Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality',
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
$choices = @{D_reflection_quality=@('Profile','low','medium','high','ultra'); D_global_illumination_quality=@('Profile','low','medium','high');
    D_full_size_glass=@('Profile','off','on'); D_full_size_water=@('Profile','off','on')}
function Assert-Reflection($quality, $full, $gi, [switch]$TuneStep, $Glass = 'off', $Water = 'off') {
    $game = (Get-Launch $hw $s).Game
    Set-GameSettings $game -TuneStep:$TuneStep
    $expected = @{reflection_quality=$quality; full_size_reflections=$full; global_illumination_quality=$gi;
        full_size_glass=$Glass; full_size_water=$Water}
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
    $s.Extra = 'JAXE_REFLECTION_RULES=0;JAXE_GI_REFLECT_FIX=0'
    $s.D_reflection_quality = 'ultra'
    $ultra = Get-Launch $hw $s
    if ($ultra.Env.JAXE_FULL_SIZE_REFLECTIONS -ne '1' -or $ultra.Env.JAXE_RADEON_LIGHTING -eq '1') {
        throw 'Ultra must prepare full-size reflection shaders independently of Radeon lighting'
    }
    $s.D_reflection_quality = 'high'
    $high = Get-Launch $hw $s
    if ($high.Env.JAXE_FULL_SIZE_REFLECTIONS -or $high.Env.JAXE_REFLECTION_RULES -ne '0' -or
        $high.Env.JAXE_GI_REFLECT_FIX -ne '0') { throw 'High must restore manual shader choices' }
    $s.Extra = ''
    'PASS Ultra prepares the full-size shaders without changing High or enabling the lighting package'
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

    $s.D_global_illumination_quality = 'high'
    $s.D_full_size_glass = 'on'
    Save-Settings $s
    $s = Load-Settings
    Assert-Reflection ultra on high -Glass on
    $s.D_full_size_water = 'on'
    Assert-Reflection ultra on high -Glass on -Water on
    $s.D_full_size_glass = 'off'
    Assert-Reflection ultra on high -Water on
    $s.D_reflection_quality = 'high'
    Assert-Reflection high off high -Water on
    $s.D_reflection_quality = 'ultra'
    Assert-Reflection ultra on high -Water on
    'PASS independent opt-ins and saved layer choices while the master switch is off'

    $text = [IO.File]::ReadAllText($file).Replace('full_size_glass = off','full_size_glass = on').Replace('full_size_water = on','full_size_water = default')
    [IO.File]::WriteAllText($file, $text)
    Assert-Reflection ultra on high -Glass on
    $s = Load-Settings
    Assert-Reflection ultra on high -Glass on
    $choices = $null
    $text = [IO.File]::ReadAllText($file).Replace('full_size_glass = on','full_size_glass = off').Replace('full_size_water = off','full_size_water = on')
    [IO.File]::WriteAllText($file, $text)
    Assert-Reflection ultra on high -Water on
    $s = Load-Settings
    Assert-Reflection ultra on high -Water on
    $s.D_full_size_water = 'Profile'
    Assert-Reflection ultra on high
    'PASS F10 changes, default reset, headless launch and reload'

    $choices = $guiChoices
    $text = [IO.File]::ReadAllText($file).Replace('full_size_glass = off','full_size_glass = on').Replace('full_size_water = off','full_size_water = on')
    [IO.File]::WriteAllText($file, $text)
    $s.D_full_size_water = 'off'
    if (!(Sync-FromGameNow) -or $s.D_full_size_glass -ne 'on' -or $s.D_full_size_water -ne 'off') {
        throw 'F10 sync missed glass or replaced a pending water choice'
    }
    Assert-Reflection ultra on high -Glass on
    $text = [IO.File]::ReadAllText($file).Replace('full_size_glass = on','full_size_glass = default').Replace('full_size_water = off','full_size_water = invalid')
    [IO.File]::WriteAllText($file, $text)
    if (!(Sync-FromGameNow) -or $s.D_full_size_glass -ne 'Profile' -or $s.D_full_size_water -ne 'off') {
        throw 'F10 sync lost the default reset or accepted invalid water'
    }
    Assert-Reflection ultra on high
    'PASS sync keeps explicit launcher choices, accepts F10 resets and rejects invalid layers'

    Set-F10Reflection high
    if (!(Sync-FromGameNow) -or (Get-Launch $hw $s).Env.JAXE_FULL_SIZE_REFLECTIONS) {
        throw 'Precompile kept the Ultra variant after leaving Ultra in F10'
    }
    Assert-Reflection high off high
    Set-F10Reflection ultra
    if (!(Sync-FromGameNow) -or (Get-Launch $hw $s).Env.JAXE_FULL_SIZE_REFLECTIONS -ne '1') {
        throw 'Precompile missed the Ultra variant selected by F10'
    }
    Assert-Reflection ultra on high
    Set-F10Reflection high
    $s.D_reflection_quality = 'medium'
    if ((Sync-FromGameNow) -or $s.D_reflection_quality -ne 'medium') {
        throw 'F10 replaced a pending launcher reflection pick'
    }
    'PASS precompile follows F10 reflection changes and respects pending launcher picks'

    foreach ($key in $Defaults.Keys) { $s[$key] = $Defaults[$key] }
    $s.GameDir = $Root
    $s.SmoothOnce = '6'
    $s.Console = 'Series X'
    Assert-Reflection medium off medium
    $series = (Get-Launch $hw $s).Game
    $s.Console = 'PS5 Pro'
    Assert-Reflection default off default
    $lines = [IO.File]::ReadAllLines($file)
    foreach ($key in 'directional_shadow_quality','local_shadow_quality','rt_directional_shadows','motion_blur') {
        if ("$key = default" -notin $lines) { throw "Pro inherited a Series X override for $key" }
    }
    foreach ($key in 'texture_detail','texture_streaming_quality','hair_gpu_memory_budget') {
        if ("$key = $($series[$key])" -notin $lines) { throw "Pro lost the low memory budget for $key" }
    }
    Set-F10Reflection ultra
    Assert-Reflection ultra on default
    Set-F10Reflection high
    $text = [IO.File]::ReadAllText($file).Replace('rt_local_shadows = default','rt_local_shadows = medium')
    $text = $text.Replace('local_shadow_quality = default','local_shadow_quality = high')
    $text = $text.Replace('tex_lod_scale_global = default','tex_lod_scale_global = 1.5')
    [IO.File]::WriteAllText($file, $text)
    Assert-Reflection high off default
    $s.D_rt_directional_shadows = 'low'
    $s.D_global_illumination_quality = 'medium'
    Save-Settings $s
    $s = Load-Settings
    Assert-Reflection high off medium
    $lines = [IO.File]::ReadAllLines($file)
    if ($s.Console -ne 'PS5 Pro' -or 'rt_directional_shadows = low' -notin $lines -or
        'rt_local_shadows = medium' -notin $lines -or 'local_shadow_quality = high' -notin $lines -or
        'tex_lod_scale_global = 1.5' -notin $lines) { throw 'Pro lost launcher or F10 shadow or texture picks' }
    $s.D_rt_directional_shadows = $s.D_global_illumination_quality = $s.D_reflection_quality = 'Profile'
    Assert-Reflection default off default
    $s.Console = 'Series X'
    Assert-Reflection medium off medium
    $lines = [IO.File]::ReadAllLines($file)
    if ('directional_shadow_quality = medium' -notin $lines -or 'motion_blur = off' -notin $lines) {
        throw 'Returning to Series X did not restore the normal launcher defaults'
    }
    'PASS Pro respects memory limits, F10 and Detail overrides, reset and return to Series X'

    # These F10 settings are deferred until the next start. No Detail choice
    # exists to import them into, so each Play must keep the file's choice.
    foreach ($console in 'Series X','Series S') {
        $s.Console = $console
        $picks = @{rt_local_shadows='medium'; rt_lod_light_shadows='on'; bvh_quality='high'}
        $text = [IO.File]::ReadAllText($file)
        foreach ($k in $picks.Keys) {
            $text = $text -replace "(?m)^$k = [^\r\n]*", "$k = $($picks[$k])"
        }
        [IO.File]::WriteAllText($file, $text)
        foreach ($play in 1,2) {
            [void](Sync-FromGameNow)
            Set-GameSettings (Get-Launch $hw $s).Game
            foreach ($k in $picks.Keys) {
                if ("$k = $($picks[$k])" -notin [IO.File]::ReadAllLines($file)) {
                    throw "$console Play $play discarded the pending F10 pick for $k"
                }
            }
        }
        $text = [IO.File]::ReadAllText($file).Replace('rt_local_shadows = medium','rt_local_shadows = default')
        [IO.File]::WriteAllText($file, $text)
        Set-GameSettings (Get-Launch $hw $s).Game
        if ('rt_local_shadows = default' -notin [IO.File]::ReadAllLines($file)) {
            throw "$console did not keep an F10 reset"
        }
    }
    'PASS Series X and S preserve deferred F10 picks across Play and respect reset'
} finally {
    if ((Split-Path $Root) -eq $env:TEMP -and (Split-Path $Root -Leaf) -match '^jaxe-reflections-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
