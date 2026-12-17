# Run against the staged package, without starting a game or writing settings.
param([Parameter(Mandatory)][string]$Package)
$ErrorActionPreference = 'Stop'
$Bin = (Resolve-Path -LiteralPath "$Package\bin").Path
$launcher = Join-Path $Package 'jaxe-irradiance-limit.ps1'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($launcher, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$profile = $ast.Find({
    param($node)
    $node -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -eq 'Set-IrradianceLimitProfile'
}, $true)
if (!$profile) { throw 'Missing profile function' }
if (!(Test-Path -LiteralPath "$Bin\jaxe-irradiance-limit.exe") -or
    !(Select-String -LiteralPath "$Package\Jaxe-Irradiance-Limit.cmd" -SimpleMatch '-NoGui -IrradianceLimit' -Quiet)) {
    throw 'Missing executable or launcher arguments'
}
# Only load the profile function. Deliberately start with conflicting settings.
. ([scriptblock]::Create($profile.Extent.Text))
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
Set-IrradianceLimitProfile $launch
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
foreach ($key in $expected.Keys) {
    if ($launch.Env[$key] -cne $expected[$key]) { throw "Profile mismatch at $key" }
}
if ($launch.Env.Count -ne $expected.Count) { throw 'Unexpected profile overrides' }
Write-Output "Validated $($expected.Count) lighting settings, shader paths and shortcut."
