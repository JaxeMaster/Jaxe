# Exercise the launcher policy without starting the launcher or changing settings.
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$helper = $ast.Find({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Set-StreamPolicy'
}, $true)
. ([scriptblock]::Create($helper.Extent.Text))
$prior = $env:JAXE_STREAM_PRESSURE_MB
try {
    $env:JAXE_STREAM_PRESSURE_MB = $null
    foreach ($gen in 'RDNA2','RDNA3','Other') {
        foreach ($size in 8,10,12,16) {
            foreach ($mode in 'Series X','Series S') {
                foreach ($budget in 'Auto','3000 MB',"Game's own") {
                    $map = [ordered]@{}
                    $hw = @{Gen=$gen; VramGB=$size; IsAMD=($gen -ne 'Other')}
                    Set-StreamPolicy $hw @{StreamBudget=$budget} $mode $map
                    $auto = $budget -eq 'Auto' -and $size -le 12
                    $trial = $auto -and $gen -eq 'RDNA2' -and $size -ge 10 -and $mode -eq 'Series X'
                    if ($trial -ne ($map.JAXE_STREAM_PRESSURE_MB -eq 3000)) { throw "$gen $size $mode $budget" }
                    if ($auto -ne ($map.JAXE_STREAM_AUTO -eq 1)) { throw 'Auto mismatch' }
                    if ($auto -and $map.JAXE_STREAM_FLOOR_MB -ne $(if ($mode -eq 'Series S') {2000} else {3600})) { throw 'Floor mismatch' }
                }
            }
        }
    }
    $hw = @{Gen='RDNA2'; VramGB=12; IsAMD=$true}
    foreach ($map in @(@{JAXE_STREAM_FLOOR_MB=3800}, @{JAXE_STREAM_PRESSURE_MB='0'}, @{JAXE_STREAM_AUTO='0'})) {
        $copy = $map.Clone()
        Set-StreamPolicy $hw @{StreamBudget='Auto'} 'Series X' $map
        foreach ($key in $copy.Keys) { if ($map[$key] -ne $copy[$key]) { throw "Changed $key" } }
        if ($copy.Contains('JAXE_STREAM_FLOOR_MB') -and $map.Contains('JAXE_STREAM_PRESSURE_MB')) { throw 'Custom floor bypassed' }
    }
    'Stream policy checks passed'
} finally { $env:JAXE_STREAM_PRESSURE_MB = $prior }
