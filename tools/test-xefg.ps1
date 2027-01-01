# Run Get-Launch without starting the WPF launcher or installing any DLLs.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$Root = Join-Path $PSScriptRoot '..\release'
$Bin = Join-Path $Root 'bin'
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $Root 'jaxe.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw ($errors -join "`n") }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -in 'Set-UploadPolicy','Set-StreamPolicy') {
        . ([scriptblock]::Create($node.Extent.Text))
        continue
    }
    if (($node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
         $node.Name -in 'Get-LinkedFrameGen','Set-UploadPolicy','Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Set-ReflectionSettings','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile','Get-ProfileDisplay','Get-Series','Get-SeriesProfile',
            'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
            'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex','Set-UploadPolicy','Set-LensEffects') -or
        ($node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
         $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
function Test-OldEngine { $false }
function Test-Rx6000Package { $false }
function Test-WindowsHdr { $false }
$hw = @{ Gen = 'RDNA4'; IsAMD = $true }
$Defaults.Resolution = '1080p'
foreach ($n in 3,4) {
    foreach ($suite in 'Off','On','Quick') {
        $Defaults.AmdNrEnabled = if ($suite -eq 'On') { 'On' } else { 'Off' }
        $Defaults.AmdNrQuickNr = if ($suite -eq 'Quick') { 'On' } else { 'Off' }
        $Defaults.AmdNrFgMode = 'Off'
        $Defaults.FrameGen = "XeSS ${n}x (OptiScaler)"
        $launch = Get-Launch $hw $Defaults
        if ($launch.Env.JAXE_XESS_FG -ne "$n" -or $launch.Env.JAXE_XESS_FG_UNCAPPED -ne 1) {
            throw "Wrong XeFG request for ${n}x, suite $suite"
        }
        if ($suite -eq 'Off') {
            if ($launch.AmdNr -or $launch.Opti.Mode -ne 'xefg' -or $launch.Opti.Count -ne $n) {
                throw "Wrong standalone OptiScaler configuration for ${n}x"
            }
        } elseif ($launch.Opti -or $launch.AmdNr.FgMode -ne "XeFG ${n}x" -or $launch.AmdNr.Count -ne $n) {
            throw "Expected XeFG ${n}x, got '$($launch.AmdNr.FgMode)' with suite $suite"
        }
        $Defaults.FrameGen = "XeSS ${n}x"
        $launch = Get-Launch $hw $Defaults
        if ($launch.Opti -or $launch.Env.JAXE_XESS_FG_UNCAPPED -or $launch.Env.JAXE_XESS_FG -ne "$n" -or
            ($launch.AmdNr -and $launch.AmdNr.FgMode -ne 'Off')) {
            throw "Native ${n}x changed with suite $suite"
        }
    }
}
'XeFG launch settings passed'

foreach ($n in 3,4,5,6) {
    $neural = "XeFG ${n}x"
    $display = Get-LinkedFrameGen AmdNrFgMode $neural
    $provider = if ($n -le 4) { 'OptiScaler' } else { 'AMD-NR' }
    if ($display -ne "XeSS ${n}x ($provider)" -or (Get-LinkedFrameGen FrameGen $display) -ne $neural) {
        throw "Frame generation controls disagree for $neural"
    }
    $Defaults.AmdNrEnabled = 'On'
    $Defaults.AmdNrQuickNr = 'Off'
    $Defaults.FrameGen = $display
    $Defaults.AmdNrFgMode = $neural
    $launch = Get-Launch $hw $Defaults
    if ($launch.AmdNr.FgMode -ne $neural -or $launch.Env.JAXE_XESS_FG_UNCAPPED -ne 1 -or
        $launch.Env.JAXE_XESS_FG -ne "$n") { throw "Neural selection lost for $neural" }
}
foreach ($n in 3,4) {
    $Defaults.FrameGen = "XeSS ${n}x"
    $Defaults.AmdNrFgMode = "XeFG ${n}x"
    $launch = Get-Launch $hw $Defaults
    if ($launch.Env.JAXE_XESS_FG_UNCAPPED -ne 1) { throw "Lost saved Neural selection for ${n}x" }
    if ((Get-LinkedFrameGen FrameGen $Defaults.FrameGen) -ne 'Off') { throw "Native ${n}x linked to suite" }
}
'XeFG control and saved settings checks passed'

foreach ($n in 5,6) {
    $Defaults.FrameGen = "XeSS ${n}x (AMD-NR)"
    $Defaults.AmdNrEnabled = 'Off'
    $Defaults.AmdNrQuickNr = 'Off'
    $Defaults.AmdNrRuntime = 'Mochi (Direct D3D12 ACO)'
    $launch = Get-Launch $hw $Defaults
    if ($launch.AmdNr.Runtime -ne 'Off' -or $launch.AmdNr.Count -ne $n) { throw "Saved runtime activated for XeFG ${n}x only" }
    $Defaults.AmdNrQuickNr = 'On'
    if ((Get-Launch $hw $Defaults).AmdNr.Runtime -ne $Defaults.AmdNrRuntime) { throw "Quick setup lost with XeFG ${n}x" }
    $Defaults['_Bench'] = '1'
    if ((Get-Launch $hw $Defaults).AmdNr) { throw "AMD-NR active in benchmark with XeFG ${n}x" }
    $Defaults.Remove('_Bench')
}
$Defaults.AmdNrRuntime = 'Off'
'Frame generation alone leaves neural rendering off'

$hw.Gen = 'RDNA3'
foreach ($n in 2,3,4) {
    foreach ($suite in 'Off','On','Quick') {
        $Defaults.AmdNrEnabled = if ($suite -eq 'On') { 'On' } else { 'Off' }
        $Defaults.AmdNrQuickNr = if ($suite -eq 'Quick') { 'On' } else { 'Off' }
        $Defaults.AmdNrFgMode = 'XeFG 4x'
        $Defaults.FrameGen = "ANR ${n}x (OptiScaler)"
        $launch = Get-Launch $hw $Defaults
        if ($launch.AmdNr -or $launch.Opti.Mode -ne 'anr' -or $launch.Opti.Count -ne $n -or
            $launch.Env.JAXE_FRAME_GENERATOR -ne 'dlss' -or $launch.Env.JAXE_FRAME_GENERATION -ne "${n}x" -or
            $launch.Env.JAXE_XESS_FG -or $launch.Env.JAXE_FG_LABEL -ne 'ANR') {
            throw "ANR ${n}x lost its launch configuration with suite $suite"
        }
    }
}
'ANR launch settings passed'

# The native preset must not reactivate saved AMD-NR effects or need the proxy.
$hw.Gen = 'RDNA4'
$Defaults.AmdNrEnabled = 'On'
$Defaults.AmdNrRuntime = 'Daniel NeuralHub'
$Defaults.AmdNrQuickNr = 'Native Mochi'
$Defaults.FrameGen = 'Off'
$Defaults.Upscaler = 'FSR'
foreach ($case in @(@('Balanced','pre,100,0'),@('Quality','post,100,0'),@('Low latency','pre,75,0'))) {
    $Defaults.AmdNrQuickPreset = $case[0]
    $launch = Get-Launch $hw $Defaults
    if ($launch.Env.JAXE_NATIVE_NR -ne $case[1] -or $launch.AmdNr -or $launch.Opti) {
        throw "Expected standalone Native Mochi for $($case[0]), got $($launch.Env.JAXE_NATIVE_NR)"
    }
}
$Defaults.AmdNrQuickPreset = 'Custom'
$Defaults.AmdNrWorkingScale = '67%'
$Defaults.AmdNrPlacement = 'After upscaling (Sharper)'
$Defaults.AmdNrInterleave = 'On (Faster)'
if ((Get-Launch $hw $Defaults).Env.JAXE_NATIVE_NR -ne 'post,67,1') { throw 'Native Custom did not use existing settings' }
$Defaults['_Bench'] = '1'
if ((Get-Launch $hw $Defaults).Env.JAXE_NATIVE_NR) { throw 'Native setup during benchmark' }
$Defaults.Remove('_Bench')
$Defaults.Upscaler = 'XeSS'
$Defaults.FrameGen = 'XeSS 6x (AMD-NR)'
$launch = Get-Launch $hw $Defaults
if ($launch.Env.JAXE_UPSCALER -ne 'xess' -or $launch.AmdNr.Runtime -ne 'Off' -or
    $launch.AmdNr.Count -ne 6 -or !$launch.Env.JAXE_NATIVE_NR) { throw 'AMD-NR FG must not stack two neural passes' }
$Defaults.FrameGen = 'Off'
$Defaults.Upscaler = 'Off'
if ((Get-Launch $hw $Defaults).Env.JAXE_NATIVE_NR) { throw 'Explicit upscaler off must win' }
$Defaults.Upscaler = 'FSR'
$hw.Gen = 'RDNA2'
if ((Get-Launch $hw $Defaults).Env.JAXE_NATIVE_NR) { throw 'RX 6000 cannot load the native runtime' }
$hw.Gen = 'RDNA3'
$Defaults.AmdNrQuickNr = 'On'
$launch = Get-Launch $hw $Defaults
if ($launch.Env.JAXE_NATIVE_NR -or $launch.AmdNr.Runtime -ne 'Daniel NeuralHub') { throw 'Legacy profile lost' }
'Native Mochi presets, compatibility and legacy routing passed'
