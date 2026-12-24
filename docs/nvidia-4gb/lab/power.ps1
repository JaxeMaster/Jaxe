# CPU package watts, CPU speed and battery flow every 2 s until the file $Stop exists. Started by bench.ps1.
param([string]$Out, [string]$Stop)
$ctr = '\Energy Meter(RAPL_Package0_PKG)\Power', '\Processor Information(_Total)\% Processor Performance', '\Processor Information(_Total)\% Processor Time'
'time,cpu_w,cpu_ghz,cpu_pct,discharge_w,remaining_wh' | Set-Content $Out
while (!(Test-Path $Stop)) {
    $c = (Get-Counter $ctr -SampleInterval 2 -ErrorAction SilentlyContinue).CounterSamples
    $b = Get-CimInstance -Namespace root/WMI -ClassName BatteryStatus -ErrorAction SilentlyContinue
    if ($c) { '{0:yyyy-MM-dd HH:mm:ss},{1:N1},{2:N2},{3:N0},{4:N1},{5:N2}' -f (Get-Date), ($c[0].CookedValue / 1000), (3.3 * $c[1].CookedValue / 100), $c[2].CookedValue, ($b.DischargeRate / 1000), ($b.RemainingCapacity / 1000) | Add-Content $Out }
}
Remove-Item $Stop
