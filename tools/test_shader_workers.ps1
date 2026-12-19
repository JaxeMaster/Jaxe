# Run Get-Launch without starting the WPF launcher or installing any DLLs.
$ErrorActionPreference = 'Stop'
$Root = Join-Path $PSScriptRoot '..\release'
$Bin = Join-Path $Root 'bin'
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $Root 'jaxe.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw ($errors -join "`n") }
foreach ($node in $ast.EndBlock.Statements) {
    if (($node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
         $node.Name -in 'Get-LinkedFrameGen','Set-StreamPolicy','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Select-PlayEngine','Test-MeshGuardGpu','Test-WantOldEngine','Set-UploadPolicy','Get-RyzenBalance','Get-Launch','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile','Get-Series','Get-SeriesProfile',
            'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
            'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex') -or
        ($node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
         $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
# Exercise routing as though a separate rollback executable is bundled.
function Test-Rx6000Package($hw, $s) { Test-WantOldEngine $hw $s }
function Test-OldEngine($hw, $s) { Test-WantOldEngine $hw $s }
function Test-Rx6000Package($hw, $s) { Test-WantOldEngine $hw $s }
function Test-WindowsHdr { $false }
$hw = @{ Gen = 'RDNA4'; IsAMD = $true }
$Defaults.Resolution = '1080p'
$hw.Threads = 24
$hw.VramGB = 16
$hw.RamGB = 64
$hw.Gpu = 'AMD Radeon RX 9070 XT'
foreach ($case in @(@('Auto',''), @('Max','max'), @('Fewer','medium'), @('Few','low'))) {
    $Defaults.CompileThreads = $case[0]
    $Defaults.Extra = ''
    $request = (Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS
    if ("$request" -ne $case[1]) { throw "Unexpected worker setting for $($case[0]) = $request" }
}
$Defaults.CompileThreads = 'Max'
$Defaults.Extra = 'JAXE_PRELOAD_THREADS=24'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne '24') {
    throw 'Max overrode the explicit worker request'
}
# Check the actual environment without launching the game.
$Defaults.CompileThreads = 'Auto'
$Defaults.Engine = 'Newest'
foreach ($case in @(@(4,0,0), @(8,2,2), @(12,4,3), @(13,4,3), @(15,5,3), @(16,5,4), @(17,0,0), @(24,0,0))) {
    $hw.Threads = $case[0]
    $hw.Cpu = 'Intel(R) Core(TM) i7'
    $Defaults.Extra = ''
    $map = (Get-Launch $hw $Defaults).Env
    if ($hw.Threads -le 16) {
        if ($map.Contains('JAXE_DSTORAGE_WORKERS')) { throw "Storage budget bypassed on $($hw.Threads) threads" }
    } elseif ($map.JAXE_DSTORAGE_WORKERS -ne 8) { throw 'Large CPU storage policy changed' }
    if ($map.Contains('JAXE_APU_WORKERS') -or $map.Contains('JAXE_SUBRENDER_WORKERS') -or
        $map.Contains('JAXE_PRELOAD_THREADS')) { throw 'Radeon GPU triggered CPU balancing on Intel' }
    $hw.Cpu = 'AMD Ryzen 7 5800X3D 8-Core Processor'
    $map = (Get-Launch $hw $Defaults).Env
    if ($case[1]) {
        if ($map.JAXE_PRELOAD_THREADS -ne $case[1] -or $map.JAXE_APU_WORKERS -ne $case[2] -or
            $map.JAXE_SUBRENDER_WORKERS -ne 5) { throw "Unexpected preset on $($hw.Threads) threads" }
    } elseif ($map.Contains('JAXE_APU_WORKERS') -or $map.Contains('JAXE_SUBRENDER_WORKERS') -or
        $map.Contains('JAXE_PRELOAD_THREADS')) { throw 'Preset applied outside 8-16 threads' }
}
$hw.Threads = 12
$hw.Gen = 'Other'
$hw.Gpu = 'NVIDIA GeForce RTX 4060 Laptop GPU'
$hw.IsAMD = $false
$hw.Cpu = 'AMD Ryzen 5 5600H with Radeon Graphics'
if ((Get-Launch $hw $Defaults).Env.JAXE_APU_WORKERS -ne 3) { throw 'Mobile Ryzen detection depended on the GPU' }
$Defaults.Extra = 'JAXE_CPU_BALANCED=0'
$map = (Get-Launch $hw $Defaults).Env
if ($map.Contains('JAXE_APU_WORKERS') -or $map.Contains('JAXE_SUBRENDER_WORKERS') -or
    $map.Contains('JAXE_PRELOAD_THREADS')) { throw 'Opt-out ignored' }
$hw.Cpu = ''
$Defaults.Extra = ''
if ((Get-Launch $hw $Defaults).Env.Contains('JAXE_APU_WORKERS')) { throw 'Unknown CPU enabled balancing' }
$Defaults.Extra = 'JAXE_CPU_BALANCED=1'
if ((Get-Launch $hw $Defaults).Env.JAXE_APU_WORKERS -ne 3) { throw 'Manual override ignored' }
$hw.IsAMD = $true
$hw.Gen = 'RDNA4'
$hw.Gpu = 'AMD Radeon RX 9070 XT'
$hw.Threads = 16
$hw.Cpu = 'AMD Ryzen 7 5700X3D 8-Core Processor'
$Defaults.Extra = 'APU_WORKERS=0;JAXE_SUBRENDER_WORKERS=7;JAXE_DSTORAGE_WORKERS=8;JAXE_PRELOAD_CPU=6'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_APU_WORKERS -ne '0' -or $map.JAXE_SUBRENDER_WORKERS -ne '7' -or
    $map.JAXE_DSTORAGE_WORKERS -ne '8' -or $map.Contains('JAXE_PRELOAD_THREADS') -or
    $map.JAXE_PRELOAD_CPU -ne '6') { throw 'Explicit worker settings lost precedence' }
$Defaults.CompileThreads = 'Max'
$Defaults.Extra = ''
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') { throw 'Balanced preset overrode Max' }
$hw.Gen = 'RDNA2'
$hw.Gpu = 'AMD Radeon RX 6700 XT'
$hw.VramGB = 12
$Defaults.Extra = ''
$Defaults.Engine = 'Newest'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') {
    throw 'RDNA2 on Newest must use the original Max setting'
}
$Defaults.Engine = 'RX 6000 build'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') {
    throw 'The RX 6000 rollback engine must retain its own Max policy'
}
$Defaults.Extra = 'JAXE_CPU_BALANCED=1'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_DSTORAGE_WORKERS -ne 8 -or $map.Contains('JAXE_APU_WORKERS') -or
    $map.Contains('JAXE_SUBRENDER_WORKERS')) { throw 'RX 6000 rollback worker defaults changed' }
Write-Output 'CPU and shader worker presets, Extra precedence and RX 6000 rollback passed.'
