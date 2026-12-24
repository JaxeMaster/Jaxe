# Pictures of the benchmark's still start scene (clock frozen at noon), then the game is closed. ~2 min a variant.
# -Hold N (8 or more): the player's own view for N s first, and pictures of it (<Name>-g): the filling station the save starts at.
# -Drive N: also N pictures, one every 3 s, once the car drives (the settle time is cut to 30 s for it).
# -Set is added to the tuned set, -Extra to its switches. -Bare: neither, only what is given.
param([Parameter(Mandatory)][string]$Name, [string]$Set = '', [string]$Extra = '', [string]$Keys = '', [switch]$Bare, [int]$Wait = 22, [int]$Count = 12, [int]$GapMs = 90, [int]$Drive = 0, [string]$Grab = '', [int]$Hold = 0)
. "$PSScriptRoot\sets.ps1"
$root = Split-Path $PSScriptRoot
$allSet = if ($Bare) { $Set } else { "$TunedSet;$Set" }; $allExtra = if ($Bare) { "$Demand;$Extra" } else { "$Demand;JAXE_COMPACT_HEAPS=1;JAXE_DLSS_PRESET=K;$Extra" }
if ($Drive) { $allExtra += ';JAXE_DRIVE_SETTLE=30' }
if ($Hold) { $allExtra += ";JAXE_DRIVE_HOLD=$Hold" }
$job = Start-Process pwsh -ArgumentList '-NoProfile', '-File', "`"$PSScriptRoot\bench.ps1`"", '-Name', $Name, '-Set', "`"$allSet`"", '-Extra', "`"$allExtra`"", '-Keys', "`"$Keys`"", '-MaxMin', '6' -WindowStyle Hidden -PassThru -RedirectStandardOutput "$PSScriptRoot\$Name-bench.txt"
$from = Get-Date; $log = $null; $early = $false
while (((Get-Date) - $from).TotalSeconds -lt 600) {
    $log = Get-ChildItem "$root\logs\bench-*\tp-log.txt" -ErrorAction SilentlyContinue | Where-Object LastWriteTime -gt $from | Sort-Object LastWriteTime | Select-Object -Last 1
    if ($Hold -and $log -and !$early -and (Select-String -LiteralPath $log.FullName -Pattern "the player's own view" -Quiet)) { $early = $true; Start-Sleep ($Hold - 7); & "$PSScriptRoot\shoot.ps1" -Name "$Name-g" -Count 12 -GapMs 90; python "$PSScriptRoot\flicker.py" "$Name-g" }
    if ($log -and (Select-String -LiteralPath $log.FullName -Pattern 'settling|STOP' -Quiet)) { break }
    Start-Sleep 1
}
if (!$log -or (Select-String -LiteralPath $log.FullName -Pattern 'STOP' -Quiet)) { "$Name never settled"; return }
Start-Sleep $Wait
& "$PSScriptRoot\shoot.ps1" -Name $Name -Count $Count -GapMs $GapMs
if ($Grab) {
    New-Item -ItemType File "$Grab\now" | Out-Null
    $until = (Get-Date).AddSeconds(100)
    while ((Get-Date) -lt $until -and !(Test-Path "$Grab\frame-*-bytes.txt")) { Start-Sleep 1 }
    Start-Sleep 3
    "captured: $((Get-ChildItem $Grab).Count) files"
}
if ($Drive) {
    $until = (Get-Date).AddSeconds(40)
    while ((Get-Date) -lt $until -and !(Select-String -LiteralPath $log.FullName -Pattern 'lap 1 start' -Quiet)) { Start-Sleep 1 }
    Start-Sleep 3
    & "$PSScriptRoot\shoot.ps1" -Name "$Name-d" -Count $Drive -GapMs 3000
}
$run = Get-ChildItem "$root\logs" -Filter 'run-*.log.err' | Sort-Object LastWriteTime | Select-Object -Last 1
Select-String -LiteralPath $run.FullName -Pattern ' fps, ' | Select-Object -Last 3 | ForEach-Object { ($_.Line -replace "\x1b\[[0-9;]*m", '' -replace '^.{11}(.{8}).*host: ', '$1 ').Substring(0, 130) }
Get-Process jaxe -ErrorAction SilentlyContinue | Where-Object Path -eq "$root\bin\jaxe.exe" | Stop-Process -Force
$job.WaitForExit(90000) | Out-Null
python "$PSScriptRoot\flicker.py" $Name
