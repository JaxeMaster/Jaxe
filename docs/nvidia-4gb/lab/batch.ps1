# Several benchmark laps in a row. Each item: @{ Name; Set (added to the tuned set); Extra (added); Keys }. -Quick: 40 m/s, 20 s settle.
param([Parameter(Mandatory)][string]$Plan, [switch]$Quick)
. "$PSScriptRoot\sets.ps1"
$items = & ([scriptblock]::Create((Get-Content -Raw $Plan)))
$pace = if ($Quick) { ';JAXE_DRIVE_SPEED=40;JAXE_DRIVE_SETTLE=20' } else { '' }
foreach ($i in $items) {
    $set = $TunedSet + $(if ($i.Set) { ';' + $i.Set })
    & "$PSScriptRoot\bench.ps1" -Name $i.Name -Set $set -Extra ("$Demand$pace;JAXE_COMPACT_HEAPS=1;JAXE_DLSS_PRESET=K" + $(if ($i.Extra) { ';' + $i.Extra })) -Keys ([string]$i.Keys) -MaxMin 15 |
        Where-Object { $_ -match '^(lap|INCOMPLETE|LAP|PROBLEM)' } | ForEach-Object { "$($i.Name): $_" }
    Start-Sleep 5
}
