param([string]$Launcher="$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference='Stop'
$errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path,[ref]$null,[ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($helper in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Test-WantOldEngine','Test-OldEngine','Select-PlayEngine','Set-StreamPolicy'
},$true)) { . ([scriptblock]::Create($helper.Extent.Text)) }
$Bin=Join-Path $env:TEMP ([guid]::NewGuid().ToString())
New-Item -ItemType Directory $Bin | Out-Null
$ExeMain=Join-Path $Bin 'jaxe.exe'
$ExeRx6000=Join-Path $Bin 'jaxe-rx6000.exe'
$Rx6000Stamp=Join-Path $Bin 'jaxe-rx6000.ver'
$Rx6000Ver='3'
$hw=@{Gen='RDNA2';VramGB=12;IsAMD=$true}
$auto=@{Engine='Auto';StreamBudget='Auto'}
try {
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'No engine fallback'}
    New-Item -ItemType File -Path $ExeRx6000 | Out-Null
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Missing stamp'}
    Set-Content $Rx6000Stamp '1'
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Stale stamp'}
    Set-Content $Rx6000Stamp $Rx6000Ver
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'Auto engine'}
    if ((Select-PlayEngine $hw @{Engine='RX 6000 build'}) -ne $ExeRx6000) {throw 'Explicit rollback'}
    if ((Select-PlayEngine $hw @{Engine='Newest'}) -ne $ExeMain) {throw 'Explicit newest'}
    if ((Select-PlayEngine $hw @{Engine='Auto';_Bench=1}) -ne $ExeMain) {throw 'Benchmark'}
    if ((Select-PlayEngine @{Gen='RDNA3'} $auto) -ne $ExeMain) {throw 'Wrong generation'}
    $map=@{JAXE_RX6000_AUTO='0'}
    Set-StreamPolicy $hw $auto 'Series X' $map
    if ($map.Contains('JAXE_STREAM_PRESSURE_MB')) {throw 'Auto opt-out ignored'}
    'RX 6000 engine and rollback checks passed'
} finally {
    foreach ($file in $ExeRx6000,$Rx6000Stamp) { if (Test-Path -LiteralPath $file) {Remove-Item -LiteralPath $file} }
    Remove-Item -LiteralPath $Bin
}
