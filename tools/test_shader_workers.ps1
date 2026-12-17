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
         $node.Name -in 'Get-LinkedFrameGen','Set-StreamPolicy','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Select-PlayEngine','Test-MeshGuardGpu','Test-WantOldEngine','Set-UploadPolicy','Get-Launch','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile','Get-Series','Get-SeriesProfile',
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
Write-Output 'Shader worker presets, Extra precedence and RX 6000 rollback passed.'
