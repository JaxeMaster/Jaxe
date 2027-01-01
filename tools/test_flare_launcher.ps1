# Exercise the real launcher functions with disposable settings and no game process.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Engine)
$ErrorActionPreference = 'Stop'
$errors = $null
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    ($n -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $n.Name -in 'Remove-Star','Get-SliderText','Sync-FromGameNow','Sync-FromRestart','Set-GameSettings','Test-FlareEngine','Save-Settings') -or
    ($n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq '$FlareChoices')
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

$script:FlareEngines = @{}
if ($Engine -and !(Test-FlareEngine $Engine)) { throw "Setting missing in $Engine" }
$Root = Join-Path $env:TEMP ('jaxe-optics-' + [guid]::NewGuid().ToString('N'))
$DataRoot = Join-Path $Root 'data'
$TitleId = 'synthetic'
$DataRoot = Join-Path $Root 'data'
$BackupRoot = Join-Path $Root 'backups'
$dir = Join-Path $Root "data\$TitleId"
$Ini = Join-Path $Root 'jaxe.ini'
$file = Join-Path $dir 'settings.ini'
$stamp = Join-Path $dir 'launcher-wrote.ini'
$side = Join-Path $Root 'side.bin'
$choices = $null
$boxes = $null
$s = @{ D_lens_flare_intensity = 'Profile' }
function Get-Launch($hw, $s) {
    $v = $s.D_lens_flare_intensity
    if ($v -eq 'Profile') { $v = '1.0' }
    @{ Game = @{lens_flare_intensity = $v} }
}
function Assert-FlareValue($want) {
    Set-GameSettings (Get-Launch $hw $s).Game
    $lines = @(Get-Content -LiteralPath $file | Where-Object { $_ -match '^lens_flare_intensity =' })
    if ($lines.Count -ne 1 -or $lines[0] -ne "lens_flare_intensity = $want") { throw "Expected $want, got $lines" }
}
New-Item -ItemType Directory -Path $dir -Force | Out-Null
try {
    [IO.File]::WriteAllText($side, ('x' * 65530))
    if (Test-FlareEngine $side) { throw 'Detected unsupported engine' }
    [IO.File]::AppendAllText($side, 'lens_flare_intensity')
    if (!(Test-FlareEngine $side)) { throw 'Missed a key spanning read buffers' }
    if (Test-FlareEngine $side 'JAXE_STARBURST') { throw 'Unexpected second engine setting' }
    [IO.File]::AppendAllText($side, 'JAXE_STARBURST')
    if (!(Test-FlareEngine $side 'JAXE_STARBURST') -or !(Test-FlareEngine $side)) { throw 'Stale engine detection after replacement' }
    if ((Get-SliderText 'D_lens_flare_intensity' 'Profile') -ne '100%') { throw 'Profile default' }
    Assert-FlareValue '1.0'
    if ($FlareChoices.Count -ne 22) { throw 'Expected Profile and 21 slider positions' }
    foreach ($v in $FlareChoices[1..21]) {
        $s.D_lens_flare_intensity = $v
        Assert-FlareValue $v
    }
    $s.D_lens_flare_intensity = 'Profile'
    Set-Content $stamp 'lens_flare_intensity=0.5'
    Set-Content $file 'lens_flare_intensity = 0.5'
    Assert-FlareValue '1.0'
    Set-Content $file 'lens_flare_intensity = 0.5'
    if (!(Sync-FromGameNow) -or $s.D_lens_flare_intensity -ne '0.5') { throw 'F10 choice lost' }
    Assert-FlareValue '0.5'
    Set-GameSettings @{motion_blur='off'}
    Assert-FlareValue '0.5'
    $s.D_lens_flare_intensity = 'Profile'
    Set-Content $file 'lens_flare_intensity = 0.2'
    if (Sync-FromGameNow) { throw 'Pending launcher reset lost' }
    Assert-FlareValue '1.0'
    Remove-Item -LiteralPath $stamp
    Set-Content $file 'lens_flare_intensity = 0.5'
    Assert-FlareValue '0.5'
    'Engine detection, all 21 levels, F10 sync, profile migration, manual values and reset passed'
} finally {
    foreach ($path in $file, $stamp, $Ini, $side, $dir, "$Root\data", $Root) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}
