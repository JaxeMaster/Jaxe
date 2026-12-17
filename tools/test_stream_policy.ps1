# Check the actual launcher function without starting a game or writing settings.
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$helper = $ast.Find({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Set-StreamPolicy'
}, $true)
. ([scriptblock]::Create($helper.Extent.Text))
$prior = @{}
try {
    foreach ($key in 'JAXE_STREAM_KEEP_TOTAL','JAXE_MEMORY_AUTO','JAXE_STREAM_AUTO','JAXE_STREAM_FLOOR_MB','JAXE_STREAM_PRESSURE_MB','JAXE_VRAM_TARGET_PCT') {
        $prior[$key] = [Environment]::GetEnvironmentVariable($key)
        [Environment]::SetEnvironmentVariable($key,$null)
    }
    foreach ($gen in 'RDNA1','RDNA2','RDNA3','NVIDIA','Intel') {
        foreach ($size in 0,6,8,10,12,16) {
            foreach ($mode in 'Series X','Series S') {
                foreach ($budget in 'Auto','3000 MB',"Game's own") {
                    foreach ($management in 'Auto','Off') {
                        $map = [ordered]@{}
                        $hw = @{Gen=$gen; VramGB=$size; IsAMD=($gen -like 'RDNA*')}
                        Set-StreamPolicy $hw @{StreamBudget=$budget;MemoryManagement=$management} $mode $map
                        if ($map.Contains('JAXE_STREAM_KEEP_TOTAL') -ne ($hw.IsAMD -and $budget -eq 'Auto')) { throw 'Phone budget mismatch' }
                        if ($map.JAXE_MEMORY_AUTO -ne [int]($management -eq 'Auto')) { throw 'Profile mismatch' }
                        if ($map.Contains('JAXE_VRAM_TARGET_PCT') -or $map.Contains('JAXE_STREAM_PRESSURE_MB')) { throw 'Runtime profile bypassed' }
                        if ($budget -eq 'Auto') {
                            if ($map.Contains('JAXE_STREAM_AUTO')) { throw 'Forced automatic pool' }
                            if ($map.Contains('JAXE_STREAM_FLOOR_MB')) { throw 'Runtime floor bypassed' }
                        } elseif ($map.JAXE_STREAM_AUTO -ne 0) { throw 'Manual pool override' }
                    }
                }
            }
        }
    }
    $map = @{}
    Set-StreamPolicy @{VramGB=4} @{StreamBudget='Auto'} 'Series S' $map
    if ($map.JAXE_STREAM_AUTO -ne 1 -or $map.JAXE_VRAM_TARGET_PCT -ne 88) { throw 'Legacy small-card behavior changed' }
    $map = @{JAXE_MEMORY_AUTO=0; JAXE_STREAM_FLOOR_MB=3800; JAXE_VRAM_TARGET_PCT=82}
    Set-StreamPolicy $hw @{StreamBudget='Auto'} 'Series X' $map
    if ($map.JAXE_MEMORY_AUTO -ne 0 -or $map.JAXE_STREAM_FLOOR_MB -ne 3800 -or $map.Contains("JAXE_STREAM_PRESSURE_MB") -or $map.JAXE_VRAM_TARGET_PCT -ne 82) { throw 'Manual override lost' }
    $map = @{JAXE_VRAM_RECLAIM=1}
    Set-StreamPolicy @{VramGB=16} @{StreamBudget='Auto'} 'Series S' $map
    if ($map.JAXE_STREAM_AUTO -ne 1 -or $map.JAXE_STREAM_FLOOR_MB -ne 2000) { throw 'Explicit reclaim opt-in lost' }
    $map = @{JAXE_VRAM_RECLAIM=1; JAXE_STREAM_AUTO=0}
    Set-StreamPolicy @{VramGB=16} @{StreamBudget='Auto'} 'Series X' $map
    if ($map.JAXE_STREAM_AUTO -ne 0) { throw 'Manual opt-out lost' }
    $env:JAXE_MEMORY_AUTO='0'
    $map=@{}
    Set-StreamPolicy $hw @{StreamBudget='Auto'} 'Series X' $map
    if ($map.Contains('JAXE_MEMORY_AUTO')) { throw 'Environment override lost' }
    'Stream policy checks passed'
} finally {
    foreach ($key in $prior.Keys) { [Environment]::SetEnvironmentVariable($key,$prior[$key]) }
}
