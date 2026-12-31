# Run against the staged package, without starting a game or writing settings.
param(
    [Parameter(Mandatory)][string]$Package,
    [switch]$Bundled,
    [string]$Reference
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$Bin = (Resolve-Path -LiteralPath "$Package\bin").Path
$launcher = Join-Path $Package $(if ($Bundled) { 'jaxe.ps1' } else { 'jaxe-irradiance-limit.ps1' })
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($launcher, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in 'Set-UploadPolicy','Set-StreamPolicy') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
# Load only settings and pure helpers. Never run the launcher, even when
# testing an unpacked ZIP on a machine with a configured copy of the game.
# The Fixes page is inside the launcher's top-level try block.
$ui = $ast.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.TryStatementAst] }
foreach ($node in @($ast.EndBlock.Statements) + @($ui.Body.Statements)) {
    if (($node -is [Management.Automation.Language.FunctionDefinitionAst] -and
         $node.Name -in 'Set-IrradianceLimitProfile','Set-RadeonLighting','Test-RadeonLightingFiles',
            'Set-UploadPolicy','Test-MeshGuardGpu','Get-UltrawideSize','Update-FixRows','Test-Fix','Test-ExtraSwitch',
            'Get-ExtraItems','Add-ExtraSwitch','Remove-ExtraSwitch','Get-LinkedFrameGen','Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-Profile','Get-ProfileDisplay','Get-Series','Get-SeriesProfile',
            'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
            'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex','Set-UploadPolicy','Set-LensEffects',
            'Select-PlayEngine','Test-FlareEngine','Get-LensEffectsIssue','Test-WantOldEngine') -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
         $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|FixListKeys|FixList)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
$exe = if ($Bundled) { 'jaxe.exe' } else { 'jaxe-irradiance-limit.exe' }
if (!(Test-Path -LiteralPath "$Bin\$exe") -or
    !(Select-String -LiteralPath "$Package\Jaxe-Irradiance-Limit.cmd" -SimpleMatch '-NoGui -IrradianceLimit' -Quiet)) {
    throw 'Missing executable or launcher arguments'
}
# Deliberately start the diagnostic shortcut with conflicting settings.
$launch = @{
    Summary = 'FSR Ultra Quality, 60 fps'
    Game = @{frame_rate='60'; taa='1'; motion_blur='off'; resolution='2560x1440'}
    Env = @{JAXE_PROBE_CHAIN='1'; JAXE_ASYNC_COMPUTE='1'; JAXE_LIGHTING_TAA='1'; JAXE_FRAME_RATE='60'}
}
$launch.Game.directional_shadow_quality = 'medium'
$launch.Game.reflection_quality = 'medium'
$launch.Game.local_shadow_quality = 'medium'
$launch.Game.tex_lod_scale_global = '1.5'
foreach ($flag in 'ALIAS_SHARE','SMART_TRIM','COMPACT_HEAPS','VIEW_RESIDENCY','OBJECT_DIRECT','COPY_ON_GRAPHICS') {
    $launch.Env["JAXE_$flag"] = '1'
}
Set-IrradianceLimitProfile $launch -Bundled:$Bundled
if ($launch.Game.frame_rate -ne '0' -or $launch.Game.taa -ne 'default' -or
    $launch.Game.motion_blur -ne 'default' -or $launch.Game.upscaler_sharpening -ne '0.4' -or
    $launch.Game.reflection_quality -ne 'default' -or $launch.Game.directional_shadow_quality -ne 'default' -or
    $launch.Game.Contains('tex_lod_scale_global') -or $launch.Game.Contains('local_shadow_quality') -or
    $launch.Game.resolution -ne '2560x1440' -or $launch.Summary -notmatch 'uncapped') {
    throw 'Unexpected title settings'
}
# Lighting overrides from the capture. Other settings come from the normal hardware preset.
$expected = @{
    JAXE_SHADER_REPLACE = Join-Path $Bin 'shader-sort-Irradiance-Clear-Half'
    JAXE_FAST_COMPUTE_SHADERS = 'b1317a69b11072be'
    JAXE_LOG = 'info'
    JAXE_PRELOAD_THREADS = '24'
    JAXE_SUBRENDER_WORKERS = '5'
    JAXE_ALIAS_SHARE = '0'
    JAXE_FRAME_RATE = '0'
    JAXE_ASYNC_COMPUTE = '0'
    JAXE_ONE_QUEUE = '0'
    JAXE_BARRIER_ORDER_FIX = '1'
    JAXE_FILTER_STATS = '0'
    JAXE_FINAL_GATHER_0 = '1'
    JAXE_FINAL_GATHER_1 = '1'
    JAXE_FINAL_GATHER_SYNC = '1'
    JAXE_FIXED_PARITY = '1'
    JAXE_GI_HISTORY = '1'
    JAXE_GI_NORMALS = '1'
    JAXE_GUIDE_LEGACY = '0'
    JAXE_IRRADIANCE_GUARD = '1'
    JAXE_IRRADIANCE_LIMIT_TRACE = '1'
    JAXE_LIGHTING_DEEP = '0'
    JAXE_LIGHTING_EDGES = '0'
    JAXE_LIGHTING_MONITOR = '1'
    JAXE_LIGHTING_PROBES = '0'
    JAXE_LIGHTING_STATS = '0'
    JAXE_LIGHTING_SYNC = '0'
    JAXE_LOCAL_SHADOW_ISOLATION = '1'
    JAXE_PROBE_CHAIN = '0'
    JAXE_PROBE_CHAIN_SYNC = '1'
    JAXE_PROBE_WRITERS = '0'
    JAXE_RDNA_REFLECTIONS = '1'
    JAXE_REFLECTION_PROBES = '0'
    JAXE_REFLECTION_RULES = '1'
    JAXE_REFLECTION_SYNC = '1'
    JAXE_REFLECTION_TRACK = '1'
    JAXE_RT_CURRENT_FRAME = '1'
    JAXE_RT_FAST_TRACE = '0'
    JAXE_SIGNED_GUIDE = '1'
}
if ($Bundled) {
    $expected.Remove('JAXE_SHADER_REPLACE')
    $expected.JAXE_RADEON_LIGHTING = '1'
}
foreach ($key in $expected.Keys) {
    if ($launch.Env[$key] -cne $expected[$key]) { throw "Profile mismatch at $key" }
}
if ($launch.Env.Count -ne $expected.Count) { throw 'Unexpected profile overrides' }
Write-Output "Validated $($expected.Count) lighting settings, shader paths and shortcut."

if (!$Bundled) { return }

# Compare the shipped files with a clean build. A count alone won't detect
# FinalGather built without clears, or a stale shader under the right name.
$dir = Join-Path $Bin 'shader-replace'
if (!(Test-RadeonLightingFiles $dir)) { throw 'Incomplete Radeon lighting shader package' }
$built = (Resolve-Path "$PSScriptRoot\..\target\shader-replace").Path
$files = @(Get-ChildItem -LiteralPath $built -File -Recurse)
foreach ($file in $files) {
    $name = $file.FullName.Substring($built.Length + 1)
    if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath (Join-Path $dir $name)).Hash) {
        throw "Stale shader or descriptor in release: $name"
    }
}
if ($files.Count -ne @(Get-ChildItem -LiteralPath $dir -File -Recurse).Count) { throw 'Unexpected shader files in release' }

# Optional byte comparison to the independently staged #109 capture.
# Normal play omits two non-static FinalGather and five diagnostic variants.
if ($Reference) {
    $referenceDir = (Resolve-Path "$Reference\bin\shader-sort-Irradiance-Clear-Half").Path
    $checked = 0
    foreach ($file in Get-ChildItem -LiteralPath $referenceDir -File -Recurse) {
        $name = $file.FullName.Substring($referenceDir.Length + 1)
        # The optical variants are checked against the build above. The capture predates them.
        if ($name -match '^(vignette\\)?(soft-bloom|focused)\\7c649c422f6208e4\.pixel\.dxil$') { continue }
        if ($name.StartsWith('finalgather\') -or $name.Contains('\counters\')) { continue }
        $candidate = Join-Path $dir "radeon-lighting\$name"
        if (!(Test-Path -LiteralPath $candidate)) { $candidate = Join-Path $dir $name }
        if ((Get-FileHash -LiteralPath $file.FullName).Hash -ne (Get-FileHash -LiteralPath $candidate).Hash) {
            throw "Different from capture: $name"
        }
        $checked++
    }
    if ($checked -ne 162) { throw "Expected 162 reference files, checked $checked" }
    Write-Output "Matched $checked shader and descriptor files from the capture."
}

# Exercise the real Get-Launch path used by Play and Compile Shaders.
function Test-WindowsHdr { $false }
function Test-Rx6000Package($hw, $s) { $s.Engine -eq 'RX 6000 build' }
function Test-OldEngine($hw, $s) { $s.Engine -eq 'RX 6000 build' }
$Root = $Package
$hw = @{ Gen='RDNA4'; IsAMD=$true; VramGB=16; RamGB=62; Threads=24; Gpu='AMD Radeon RX 9070 XT' }
$Defaults.Resolution = '1440p'
$Defaults.UpscaleQuality = 'Ultra Quality'
$ExeMain = Join-Path $Bin $exe
$script:FlareEngines = @{}
foreach ($vendor in 'NVIDIA','Intel') {
    $adapter = @{ Gen='Other'; IsAMD=$false; VramGB=24; RamGB=32; Threads=16; Gpu=$vendor }
    if ((Get-Launch $adapter $Defaults).Env.JAXE_ALIAS_SHARE -ne 1) {
        throw "Alias pool disabled by default on $vendor"
    }
}
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=0'
$focused = Get-Launch $hw $Defaults
if ($focused.Env.JAXE_FOCUSED_FLARES -ne '1' -or $focused.Env.JAXE_RADEON_LIGHTING -or
    $focused.Env.JAXE_STARBURST -or $focused.Env.JAXE_SOFT_BLOOM) {
    throw 'Focused must be the default independently of the Radeon lighting pack'
}
$Defaults.LensEffects = 'Soft'
$soft = Get-Launch $hw $Defaults
if ($soft.Env.JAXE_FOCUSED_FLARES -ne '0' -or $soft.Env.JAXE_STARBURST -ne '65' -or $soft.Env.JAXE_LENS_GHOSTS -ne '50' -or
    $soft.Env.JAXE_SOFT_BLOOM -ne '1' -or $soft.Env.JAXE_RADEON_LIGHTING) {
    throw 'Soft effects must work independently of the Radeon lighting pack'
}
$Defaults.LensEffects = 'Native'
$Defaults.Extra = ''
$Defaults.FrameRate = '60'
$Defaults.CompileThreads = 'Few'
$defaultLaunch = Get-Launch $hw $Defaults
if ($defaultLaunch.Env.JAXE_FOCUSED_FLARES -ne '0') { throw 'Native must opt out of Focused' }
if ($defaultLaunch.Env.Contains('JAXE_FOG_FIX')) { throw 'Launcher must inherit the engine fog default' }
foreach ($mode in '0','1','history','coords') {
    $Defaults.Extra = "JAXE_FOG_FIX=$mode"
    if ((Get-Launch $hw $Defaults).Env.JAXE_FOG_FIX -ne $mode) { throw "Fog mode $mode lost" }
}
if ($defaultLaunch.Env.Contains('JAXE_BORG_FIX')) { throw 'Green history filter must be opt-in' }
foreach ($mode in '0','1') {
    $Defaults.Extra = "JAXE_BORG_FIX=$mode;JAXE_MOTION_DENOISE=spatial"
    $launch = Get-Launch $hw $Defaults
    if ($launch.Env.JAXE_BORG_FIX -ne $mode -or $launch.Env.JAXE_MOTION_DENOISE -ne 'spatial') {
        throw "Green history filter $mode or the selected denoiser was lost"
    }
}
$Defaults.Extra = ''
if ($defaultLaunch.Env.Contains('JAXE_MOTION_DENOISE')) { throw 'Launcher must inherit the engine motion filter default' }
$Defaults.SpeckleFilter = 'On'
if ((Get-Launch $hw $Defaults).Env.JAXE_MOTION_DENOISE -ne '1') { throw 'Speckle filter setting lost' }
$Defaults.Extra = 'JAXE_MOTION_DENOISE=0'
$motion = Get-Launch $hw $Defaults
if ($motion.Env.JAXE_MOTION_DENOISE -ne '0') { throw 'Motion filter opt-out lost' }
$Defaults.SpeckleFilter = 'Off'
foreach ($mode in 'motion','spatial') {
    $Defaults.Extra = "JAXE_MOTION_DENOISE=$mode"
    if ((Get-Launch $hw $Defaults).Env.JAXE_MOTION_DENOISE -ne $mode) { throw "Denoise mode $mode lost" }
}
$Defaults.Extra = 'JAXE_MOTION_DENOISE=1'
$motion = Get-Launch $hw $Defaults
if ($motion.Env.JAXE_MOTION_DENOISE -ne '1' -or $motion.Env.JAXE_RADEON_LIGHTING) {
    throw 'Motion filter must be selectable without Radeon lighting'
}
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=1;JAXE_MOTION_DENOISE=1'
$motion = Get-Launch $hw $Defaults
if ($motion.Env.JAXE_MOTION_DENOISE -ne '1' -or $motion.Env.JAXE_IRRADIANCE_GUARD -ne '1') {
    throw 'Motion filter lost the Radeon irradiance guard'
}
$Defaults.Extra = ''
if (!$defaultLaunch.LightingDefault -and ($defaultLaunch.Env.JAXE_RADEON_LIGHTING -or $defaultLaunch.Env.JAXE_IRRADIANCE_GUARD)) {
    throw 'Unexpected lighting profile on default launch'
}
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
$normal = Get-Launch $hw $Defaults
foreach ($key in $expected.Keys) {
    if ($key -in 'JAXE_LOG','JAXE_PRELOAD_THREADS','JAXE_FRAME_RATE') { continue }
    if ($normal.Env[$key] -cne $expected[$key]) { throw "Normal Play lost $key" }
}
if ($normal.Env.JAXE_OBJECT_DIRECT -ne 1) { throw 'Lighting lost JAXE_OBJECT_DIRECT' }
if ($normal.Env.JAXE_COPY_ON_GRAPHICS) { throw 'Lighting put copies on the graphics queue' }
foreach ($key in 'SMART_TRIM','COMPACT_HEAPS','VIEW_RESIDENCY','SHADER_REPLACE','FRAME_RATE') {
    if ($normal.Env.Contains("JAXE_$key")) { throw "Unexpected default JAXE_$key" }
}
if ($normal.Game.frame_rate -ne '60' -or $normal.Game.upscaler_mode -ne 'ultra quality' -or
    $normal.Game.resolution -ne '2560x1440' -or $normal.Env.JAXE_PRELOAD_THREADS -ne 'low') {
    throw 'Normal Play overwrote display or worker choices'
}
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=0'
$off = Get-Launch $hw $Defaults
if ($off.Env.JAXE_IRRADIANCE_GUARD -or $off.Env.JAXE_RADEON_LIGHTING -or $off.Env.JAXE_ALIAS_SHARE -ne 1 -or
    $off.Env.JAXE_FAST_COMPUTE_SHADERS -ne 1 -or $off.Env.JAXE_RT_FAST_TRACE -ne 1) { throw 'Opt-out failed' }
$Defaults.Extra = 'JAXE_LOG=info;JAXE_IRRADIANCE_LIMIT_TRACE=0'
$custom = Get-Launch $hw $Defaults
if ($custom.Env.JAXE_LOG -ne 'info' -or $custom.Env.JAXE_IRRADIANCE_LIMIT_TRACE -ne '0') { throw 'Extra lost priority' }
$Defaults.Extra = 'JAXE_SHADER_REPLACE=custom'
if ((Get-Launch $hw $Defaults).Env.JAXE_IRRADIANCE_GUARD) { throw 'Changed custom shader directory' }
$Defaults.Extra = ''
foreach ($gen in 'RDNA2','RDNA3.5','Other') {
    $hw.Gen = $gen
    if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw "Unexpected default on $gen" }
}
foreach ($gen in 'RDNA3','RDNA4') {
    $hw.Gen = $gen
    $hw.Gpu = if ($gen -eq 'RDNA3') { 'AMD Radeon RX 7900 GRE' } else { 'AMD Radeon RX 9070 XT' }
    foreach ($gb in 0,8,12,15,16,20,24) {
        $hw.VramGB = $gb
        $result = Get-Launch $hw $Defaults
        # With lighting off, the standard RDNA upload path applies at every size.
        if ($result.Env.JAXE_OBJECT_DIRECT -ne 1 -or $result.Env.JAXE_COPY_ON_GRAPHICS -ne 1) {
            throw "Upload path changed on $gen with $gb GB"
        }
        if ($result.LightingDefault -or $result.Env.JAXE_RADEON_LIGHTING -or $result.Env.JAXE_IRRADIANCE_GUARD -or
            $result.Env.JAXE_ALIAS_SHARE -ne 1) { throw "Default on $gen with $gb GB" }
    }
    $hw.VramGB = 8
    $Defaults.Extra = 'JAXE_RT=off'
    if ((Get-Launch $hw $Defaults).Env.JAXE_ALIAS_SHARE -ne 1) { throw 'RT off disabled alias sharing' }
    $Defaults.Extra = 'JAXE_ALIAS_SHARE=0;JAXE_ALIAS_PACK_SEARCH=0;JAXE_ALIAS_HEAP_MAX_MB=0'
    $optOut = (Get-Launch $hw $Defaults).Env
    foreach ($key in 'JAXE_ALIAS_SHARE','JAXE_ALIAS_PACK_SEARCH','JAXE_ALIAS_HEAP_MAX_MB') {
        if ($optOut[$key] -ne '0') { throw "Lost manual override for $key" }
    }
    $Defaults.Extra = 'JAXE_RT=off;JAXE_ALIAS_SHARE=1;JAXE_STREAM_KEEP_TOTAL=0'
    $manual = (Get-Launch $hw $Defaults).Env
    if ($manual.JAXE_ALIAS_SHARE -ne 1 -or $manual.JAXE_STREAM_KEEP_TOTAL -ne 0) { throw 'Phone override ignored' }
    $Defaults.Extra = ''
    $hw.VramGB = 16
    $Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
    $Defaults.Ultrawide = '3440x1440 (21:9)'
    $Defaults.FrameGen = 'XeSS 2x'
    $Defaults.CrashFix = 'On (all AMD cards)'
    $result = Get-Launch $hw $Defaults
    if ($result.Env.JAXE_IRRADIANCE_GUARD -ne '1' -or $result.Env.JAXE_HEAP_FIRST_LANE -ne 1 -or
        $result.Game.frame_gen -ne 'xess 2x' -or $result.Game.ultrawide -ne '3440x1440') { throw "Lost player settings on $gen" }
    $Defaults.Ultrawide = 'Off'
    $Defaults.FrameGen = 'Off'
    $Defaults.CrashFix = 'Auto'
    $Defaults.Extra = ''
}
$hw.Gen = 'RDNA3'
$hw.Gpu = 'AMD Radeon RX 7900 GRE'
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
foreach ($gen in 'RDNA2','RDNA3','RDNA4') {
    $hw.Gen = $gen
    foreach ($gb in 8,12,16,24) {
        $hw.VramGB = $gb
        $result = Get-Launch $hw $Defaults
        $uploads = $gen -ne 'RDNA2' -and $gb -ge 16
        if (($result.Env.JAXE_OBJECT_DIRECT -eq 1) -ne $uploads) { throw "JAXE_OBJECT_DIRECT on $gen with $gb GB" }
        if ($uploads -and $result.Env.JAXE_COPY_ON_GRAPHICS) { throw "JAXE_COPY_ON_GRAPHICS on $gen with $gb GB" }
    }
}
$hw.Gen = 'RDNA3'
$hw.VramGB = 16
$Defaults.DirectObjects = 'Off'
if ((Get-Launch $hw $Defaults).Env.JAXE_OBJECT_DIRECT -eq 1) { throw 'Ignored DirectObjects Off' }
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=0'
if ((Get-Launch $hw $Defaults).Env.JAXE_OBJECT_DIRECT -ne 0) { throw 'RDNA preset overrode Off without lighting' }
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=0;JAXE_OBJECT_DIRECT=1'
if ((Get-Launch $hw $Defaults).Env.JAXE_OBJECT_DIRECT -ne 1) { throw 'Advanced override lost' }
$Defaults.DirectObjects = 'Auto'
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=1;JAXE_OBJECT_DIRECT=0;JAXE_COPY_ON_GRAPHICS=0'
$result = Get-Launch $hw $Defaults
if ($result.Env.JAXE_OBJECT_DIRECT -ne 0 -or $result.Env.JAXE_COPY_ON_GRAPHICS -ne 0) { throw 'Upload overrides lost' }
foreach ($fast in '1','true','yes','all','on','2dc364df5d3278b8','940c2635dc1312f4','34FB51B8A0312E82','0908c3a85098c08c, f0c91b4d2578f5bf') {
    $Defaults.Extra = "JAXE_RADEON_LIGHTING=1;JAXE_FAST_COMPUTE_SHADERS=$fast;JAXE_GI_HISTORY=0;JAXE_IRRADIANCE_GUARD=0;" +
        'JAXE_ALIAS_SHARE=1;JAXE_ASYNC_COMPUTE=1;JAXE_PROBE_CHAIN=1'
    $result = Get-Launch $hw $Defaults
    if ($result.Env.JAXE_FAST_COMPUTE_SHADERS -ne 'b1317a69b11072be' -or $result.Env.JAXE_GI_HISTORY -ne '1' -or
        $result.Env.JAXE_IRRADIANCE_GUARD -ne '1' -or $result.Env.JAXE_ALIAS_SHARE -ne '0' -or $result.Env.JAXE_ASYNC_COMPUTE -ne '0' -or
        $result.Env.JAXE_PROBE_CHAIN -ne '0' -or $result.LightingConflicts.Count -ne 6 -or $result.Summary -notmatch 'JAXE_FAST_COMPUTE_SHADERS') { throw "Lighting conflict with $fast" }
}
foreach ($fast in 'off','0908c3a85098c08c') {
    $Defaults.Extra = "JAXE_RADEON_LIGHTING=1;JAXE_FAST_COMPUTE_SHADERS=$fast"
    $result = Get-Launch $hw $Defaults
    if ($result.LightingConflicts -or $result.Env.JAXE_FAST_COMPUTE_SHADERS -ne $fast) { throw "Lost safe override $fast" }
}
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=0;JAXE_ALIAS_SHARE=1;JAXE_FAST_COMPUTE_SHADERS=all'
$result = Get-Launch $hw $Defaults
if ($result.Env.JAXE_ALIAS_SHARE -ne '1' -or $result.Env.JAXE_FAST_COMPUTE_SHADERS -ne 'all') { throw 'Opt-out blocked Advanced' }

# Exercise the real Fixes rows without opening a window or saving settings.
function TL($key,$fallback) { $fallback }
function Res {}
function Set-ExtraItems($items) { $xt.Text = $s.Extra = $items -join ';' }
$s = $Defaults
$xt = @{Text=''}
$s.Extra = ''
$script:fixRows = foreach ($fix in $FixList) {
    @{ Fix=$fix; Card=@{}; State=@{Label=@{}}; Apply=@{Label=@{}}; Reset=@{}; Description=@{} }
}
$row = $script:fixRows | Where-Object { $_.Fix.K -eq 'radeonLighting' }
$water = $script:fixRows | Where-Object { $_.Fix.K -eq 'waterTint' }
Update-FixRows
if ($row.State.Label.Text -ne 'Not applied' -or $row.Apply.Label.Text -ne 'Apply' -or $row.Reset.Visibility -ne 'Collapsed' -or
    $water.State.Label.Text -ne 'Not applied' -or $water.Reset.Visibility -ne 'Collapsed') { throw 'Wrong default fix states' }
$xt.Text = $s.Extra = 'JAXE_ALIAS_SHARE=0'
Update-FixRows
if ($water.State.Label.Text -ne 'Applied' -or (Get-Launch $hw $s).Env.JAXE_ALIAS_SHARE -ne 0) {
    throw 'Water tint override lost'
}
$xt.Text = $s.Extra = ''
Update-FixRows
if ($water.State.Label.Text -ne 'Not applied' -or (Get-Launch $hw $s).Env.JAXE_ALIAS_SHARE -ne 1) {
    throw 'Water tint reset did not restore sharing'
}
& {
    $hw = $hw.Clone()
    $s = @{} + $Defaults
    $s.Engine = 'Newest'
    $s.WaveWidth = 'Auto'
    $sight = $script:fixRows | Where-Object { $_.Fix.K -eq 'reticle9000' }
    foreach ($gen in 'RDNA2','RDNA4','RDNA3') {
        $hw.Gen = $gen
        Update-FixRows
        if ($sight.State.Label.Text -ne 'Auto (on)' -or $sight.Reset.Visibility -ne 'Collapsed') { throw "Missing automatic reticle on $gen" }
    }
    foreach ($value in '0','standard','1','extended') {
        Add-ExtraSwitch 'JAXE_ASTRA_RETICLE_RELAY' $value
        Update-FixRows
        $expected = if ($value -in '1','extended') { 'Applied' } else { 'Not applied' }
        if ($sight.State.Label.Text -ne $expected -or $sight.Reset.Visibility -ne 'Visible') { throw "Reticle override $value" }
    }
    Remove-ExtraSwitch 'JAXE_ASTRA_RETICLE_RELAY' '1'
    Update-FixRows
    if ($sight.State.Label.Text -ne 'Auto (on)' -or $s.Extra) { throw 'Reticle reset lost Auto' }
    foreach ($change in @(@{Extra='JAXE_AMD_LEAVE_OUT=06a8af4c912176a2,d36148c34da53e8c'}, @{WaveWidth='32'}, @{Engine='RX 6000 build'}, @{Gen='Other'})) {
        $s.Extra = [string]$change.Extra
        $s.WaveWidth = $change.WaveWidth
        $s.Engine = $change.Engine
        if ($change.Gen) { $hw.Gen = $change.Gen }
        Update-FixRows
        if ($sight.State.Label.Text -ne 'Unavailable' -or $sight.Apply.Visibility -ne 'Collapsed') { throw 'Incompatible reticle offered' }
    }
}
Add-ExtraSwitch 'JAXE_RADEON_LIGHTING' '0'
Update-FixRows
if ($row.State.Label.Text -ne 'Not applied' -or $row.Reset.Visibility -ne 'Visible') { throw 'Opt-out is not resettable' }
Remove-ExtraSwitch 'JAXE_RADEON_LIGHTING' '1'
Update-FixRows
if ($row.State.Label.Text -ne 'Not applied' -or $row.Reset.Visibility -ne 'Collapsed') { throw 'Reset did not restore default' }
Add-ExtraSwitch 'JAXE_RADEON_LIGHTING' '1'
Add-ExtraSwitch 'JAXE_FAST_COMPUTE_SHADERS' '1'
Update-FixRows
if ($row.State.Label.Text -ne 'Applied' -or $row.Description.Text -notmatch 'JAXE_FAST_COMPUTE_SHADERS') { throw 'Missing warning' }
Add-ExtraSwitch 'JAXE_SHADER_REPLACE' 'custom'
Update-FixRows
if ($row.State.Label.Text -ne 'Unavailable' -or $row.Apply.Visibility -ne 'Collapsed') { throw 'False positive with custom shaders' }

$script:IrradianceLimit = $true
$Defaults.Extra = ''
if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw 'Diagnostic shortcut inherited Auto' }
$script:IrradianceLimit = $false
$hw.VramGB = 12
$Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
if ((Get-Launch $hw $Defaults).Env.JAXE_IRRADIANCE_GUARD -ne '1') { throw 'AMD opt-in failed' }
$Defaults.Engine = 'RX 6000 build'
if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw 'Changed old engine' }
$Defaults.Engine = 'Auto'
$hw.IsAMD = $false
$hw.Gen = 'Other'
if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw 'Changed non-AMD GPU' }
Write-Output "Validated $($files.Count) packaged shader files, normal Play, overrides and hardware selection."
