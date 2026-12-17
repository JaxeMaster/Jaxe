# Use -STA with -TestUi or -ProbeExe for the actual WPF controls. No visible window, settings file or game.
param([string]$ProbeExe, [switch]$TestUi)
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($fn in $ast.FindAll({
    param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $n.Name -in 'Set-UploadPolicy','ConvertFrom-GpuProbe','Start-RebarProbe','Set-RebarStatus',
            'New-RebarButton','New-RebarDialog','Get-UiOwner','New-UiDialog','Add-DialogButton','TL'
}, $true)) { . ([scriptblock]::Create($fn.Extent.Text)) }

# Settings saved by older launchers have no UploadMode.
$map = [ordered]@{}
Set-UploadPolicy @{} $map
if ($map.JAXE_FEED_DIRECT -ne 1 -or $map.Contains('JAXE_GPU_UPLOAD')) { throw 'Missing automatic feed default' }
foreach ($mode in 'Auto','Staged','Off') {
    $map = @{}
    Set-UploadPolicy @{ UploadMode=$mode } $map
    if ($map.JAXE_FEED_DIRECT -ne [int]($mode -eq 'Auto')) { throw "Feed mode $mode" }
    if ($map.ContainsKey('JAXE_GPU_UPLOAD') -ne ($mode -eq 'Off')) { throw "Upload mode $mode" }
}
$map = @{}
Set-UploadPolicy @{ DirectObjects='On'; DirectPieces='On'; UploadReserve='1024 MB' } $map
if ($map.JAXE_OBJECT_DIRECT -ne 1 -or $map.JAXE_PIECES_DIRECT -ne 1 -or $map.JAXE_UPLOAD_RESERVE_MB -ne 1024) { throw 'Overrides' }
foreach ($mode in 'Auto','Off','On') {
    $map = @{ JAXE_OBJECT_DIRECT=1 }
    Set-UploadPolicy @{ DirectObjects=$mode } $map
    if ($map.JAXE_OBJECT_DIRECT -ne [int]($mode -ne 'Off')) { throw "RDNA preset ignored DirectObjects $mode" }
}
if (ConvertFrom-GpuProbe 'unsupported command') { throw 'Invalid probe accepted' }
foreach ($state in 'full','partial','limited','shared','unknown') {
    $record = ConvertFrom-GpuProbe "log`r`nJAXE_GPU`t$state`t256`t16384`tno`tTest GPU`r`n"
    if ($record.Label -notlike "ReBAR: $state*" -or $record.Tip -notlike '*Test GPU*') { throw $state }
    if ($state -eq 'limited' -and $record.Color -ne 'WarnBrush') { throw 'Missing warning' }
}
$full = ConvertFrom-GpuProbe "JAXE_GPU`tfull`t16304`t16191`tyes`tTest GPU"
if ($full.Tip -notlike '*Vulkan*16304 MiB*DXGI*16191 MiB*') { throw 'Separate memory measurements' }
if ($full.Color -ne 'GoodBrush') { throw 'Full with upload support' }
$unavailable = ConvertFrom-GpuProbe "JAXE_GPU`tfull`t16304`t16191`tno`tTest GPU"
if ($unavailable.Color -ne 'WarnBrush' -or $unavailable.Tip -like '*firmware*') { throw 'Full without uploads' }
$unknown = ConvertFrom-GpuProbe "JAXE_GPU`tfull`t16304`t16191`tunknown`tTest GPU"
if ($unknown.Color -ne 'TextBrush') { throw 'Unverified D3D12 capability' }
$noVulkan = ConvertFrom-GpuProbe "JAXE_GPU`tunknown`t0`t16191`tyes`tTest GPU"
if ($noVulkan.Tip -notlike '*upload support: yes*' -or $noVulkan.Tip -like '*firmware*') { throw 'No Vulkan' }
if ($TestUi -or $ProbeExe) {
    Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase
    $s = @{ Theme='Purple'; Language='English' }
    $script:i18n = @{ English=@{} }
    $hw = @{}
    $source = $ast.Extent.Text
    $start = $source.IndexOf('# ---- the application and its look ----')
    $end = $source.IndexOf('# A folder from the Explorer-style picker', $start)
    . ([scriptblock]::Create($source.Substring($start, $end - $start)))
    $script:barChip = New-RebarButton
    if ($barChip.IsEnabled) { throw 'Details enabled before probe' }
    foreach ($case in @(
        @('full', 'yes', 'AMD Radeon', 'www.amd.com', 'supported'),
        @('full', 'no', 'AMD Radeon', 'www.amd.com', 'unavailable'),
        @('limited', 'no', 'NVIDIA GeForce', 'www.nvidia.com', 'unavailable'),
        @('partial', 'unknown', 'Intel Arc', 'www.intel.com', 'unverified'),
        @('shared', 'no', 'Test GPU', 'microsoft.github.io', 'unavailable'),
        @('unknown', 'yes', 'Test GPU', 'microsoft.github.io', 'supported')
    )) {
        $state, $upload, $gpu, $domain, $summary = $case
        $visible = @{ full=16384; partial=8192; limited=256; shared=0; unknown=0 }[$state]
        $record = ConvertFrom-GpuProbe "JAXE_GPU`t$state`t$visible`t16384`t$upload`t$gpu"
        Set-RebarStatus $record
        $barChip.Measure([Windows.Size]::new(334, 200))
        $barChip.Arrange([Windows.Rect]::new(0, 0, 334, $barChip.DesiredSize.Height))
        if (!$barChip.IsEnabled -or $barChip.Label.Text -ne $record.Label -or
            $barChip.Uploads.Text -notlike "*$summary" -or $barChip.ToolTip -ne $record.Tip -or
            $barChip.Label.ActualHeight -le 0 -or $barChip.Label.Foreground -ne (Sty $record.Color)) {
            throw "Status row for $state"
        }
        $dlg = New-RebarDialog $barChip.Tag
        if (([uri]$dlg.Foot.Children[0].Tag).Host -ne $domain) { throw "Wrong guide for $gpu" }
        $dlg.Win.Close()
    }
    $ExeMain = Join-Path $PSScriptRoot 'missing-engine.exe'
    Start-RebarProbe
    if (!$barChip.IsEnabled -or $barChip.Tag.State -ne 'unknown' -or
        $barChip.Uploads.Text -notlike '*unverified') { throw 'Failed probe should still offer help' }
    $dlg = New-RebarDialog $barChip.Tag
    if (!$dlg.Foot.Children[0].Tag) { throw 'Missing help without an adapter name' }
    $dlg.Win.Close()
}
if ($ProbeExe) {
    $ExeMain = (Resolve-Path $ProbeExe).Path
    $Bin = Split-Path $ExeMain
    $script:barChip = New-RebarButton
    Start-RebarProbe
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    while ($script:barTimer.IsEnabled -and $timeout.ElapsedMilliseconds -lt 10000) {
        [Windows.Threading.Dispatcher]::CurrentDispatcher.Invoke([action]{}, [Windows.Threading.DispatcherPriority]::Background)
        Start-Sleep -Milliseconds 30
    }
    if (!$barChip.IsEnabled -or !$barChip.Tag.Gpu) { throw 'No live probe result' }
    $script:barChip.Label.Text
    $script:barChip.ToolTip
}
'Launcher checks passed'
