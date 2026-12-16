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
         $node.Name -in 'Get-Launch','Resolve-AmdNrQuick','Get-Profile','Get-Series','Get-SeriesProfile',
            'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
            'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex') -or
        ($node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
         $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
function Test-OldEngine { $false }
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
