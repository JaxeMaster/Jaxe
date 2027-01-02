# What the PowerShell launcher finds out about the PC it runs on, for src-tauri/tests/this_pc.rs. Unlike hardware.ps1 it
# asks Windows itself. Only reads.
param(
    [Parameter(Mandatory)][string]$Release,
    # What an engine's `gpu-probe` said, to be judged with the real driver and Windows. Optional.
    [string]$Report
)
. (Join-Path $PSScriptRoot 'source.ps1')

foreach ($name in 'Get-CpuLayout', 'Get-GpuGeneration', 'Update-ProfileAdapter', 'Get-RamNotice', 'Get-Hardware', 'Initialize-ProfileHardware',
    'ConvertFrom-GpuProbe', 'Get-RebarSystem', 'Get-RebarDriver', 'Get-RebarDetails', 'Test-WindowsHdr') {
    . (New-Piece (Find-Function $name).Extent.Text)
}
# source.ps1 is stricter than the launcher, which reads fields that are not there.
Set-StrictMode -Off
Add-Type -AssemblyName System.Windows.Forms
Add-Type -TypeDefinition 'namespace jaxeUi { using System.Runtime.InteropServices; public static class Native { [DllImport("kernel32.dll")] public static extern bool GetFirmwareType(out uint type); } }'

function Show-Hardware($hw) {
    $l = $hw.CpuLayout
    [ordered]@{
        gpu = [string]$hw.Gpu; generation = $hw.Gen; isAmd = [bool]$hw.IsAMD; driver = [string]$hw.DriverVersion
        vramGb = [int]$hw.VramGB; classicVramGb = [int]$hw.ClassicVramGB; ramGb = [int]$hw.RamGB; ramNotice = "$($hw.RamNotice)"
        threads = $hw.Threads; cpu = $hw.Cpu; cpuVendor = $hw.CpuVendor
        cpuLayout = $(if ($l) { @($l.Cores, $l.Threads, $l.Fast, $l.FastThreads, $l.Classes, $l.Middle) -join ',' } else { '' })
        adapters = @($hw.VideoControllers | ForEach-Object {
            @($_.Name, $_.PNPDeviceID, $_.DriverVersion, $(if ($_.DriverDate) { $_.DriverDate.ToString('yyyy-MM-dd') })) -join '|' })
    }
}

$hw = Get-Hardware
$read = Show-Hardware $hw
$s = @{ ProfileRules = 'Classic' }
Initialize-ProfileHardware
$system = Get-RebarSystem
$bounds = [Windows.Forms.Screen]::PrimaryScreen.Bounds
$details = $null
if ($Report) {
    $hw = $script:updatedHardware
    $result = ConvertFrom-GpuProbe ([IO.File]::ReadAllText($Report)) 'The check failed.'
    if ($result) {
        $d = Get-RebarDetails $result $system
        $details = [ordered]@{ state = $d.State; label = $d.Label; tip = $d.Tip -replace "`r"; changed = Update-ProfileAdapter $hw $result; after = Show-Hardware $hw }
    }
}
ConvertTo-Json -Depth 6 -Compress ([ordered]@{
    read = $read; classic = Show-Hardware $script:classicHardware
    system = "$($system.Build)|$($system.Windows)|$($system.Boot)"
    screen = "$($bounds.Width)x$($bounds.Height)"; hdr = [bool](Test-WindowsHdr); details = $details
})
