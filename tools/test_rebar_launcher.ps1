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
            'Get-RebarSystem','Get-RebarDetails','Get-Hardware','New-RebarButton','New-RebarDialog',
            'Get-UiOwner','New-UiDialog','Add-DialogButton','TL'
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
if ($unavailable.Color -ne 'GoodBrush') { throw 'Unavailable uploads changed the ReBAR status' }
$unknown = ConvertFrom-GpuProbe "JAXE_GPU`tfull`t16304`t16191`tunknown`tTest GPU"
if ($unknown.Color -ne 'GoodBrush') { throw 'Unverified uploads changed the ReBAR status' }
$noVulkan = ConvertFrom-GpuProbe "JAXE_GPU`tunknown`t0`t16191`tyes`tTest GPU"
if ($noVulkan.Tip -notlike '*upload support: yes*' -or $noVulkan.Tip -like '*firmware*') { throw 'No Vulkan' }
# Full VRAM visibility and unavailable uploads can coexist on an older OS.
$hw = @{Gpu='Test GPU'; DriverVersion='32.0.1.2'}
$old = @{ Windows='Windows 10 22H2'; Build=19045; Boot='UEFI' }
$current = @{ Windows='Windows 11 24H2'; Build=26100; Boot='UEFI' }
$info = Get-RebarDetails $unavailable $old
if ($info.UploadColor -ne 'WarnBrush' -or $info.Action -notlike '*19045*26080*24H2*' -or
    $info.Firmware -or $info.Tip -notlike '*Windows 10 22H2*UEFI*32.0.1.2*') { throw 'Windows 10 diagnosis' }
foreach ($build in 22631,26079,26080,26100) {
    $info = Get-RebarDetails $unavailable @{Windows='Windows 11'; Build=$build; Boot='UEFI'}
    if (($info.UploadText -like '*newer Windows*') -ne ($build -lt 26080) -or
        ($info.Action -like '*meets the build*') -ne ($build -ge 26080)) { throw "Windows build $build" }
}
if ((Get-RebarDetails $unavailable @{}).Action -notlike '*winver*') { throw 'Missing Windows build' }
if ((Get-RebarDetails $full $old).UploadText -notlike '*supported' -or
    (Get-RebarDetails $unknown $old).UploadText -notlike '*unverified') { throw 'Build overrode D3D12' }
$limited = ConvertFrom-GpuProbe "JAXE_GPU`tlimited`t256`t16384`tno`tOther GPU"
$info = Get-RebarDetails $limited $current
if ($info.Tip -like '*32.0.1.2*' -or $info.Firmware -notlike '*UEFI*Above 4G*') { throw 'Wrong adapter or boot guidance' }
if ((Get-RebarDetails $limited @{Boot='Legacy BIOS'}).Firmware -notlike '*legacy*prevent Windows*') { throw 'Legacy boot warning' }
if ((Get-RebarDetails $limited @{}).Firmware -notlike '*msinfo32*') { throw 'Missing boot mode' }
if ($TestUi -or $ProbeExe) {
    $s = @{ Theme='Purple'; Language='English' }
    $script:i18n = @{ English=@{} }
    $source = $ast.Extent.Text
    $start = $source.IndexOf('Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase')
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
        Set-RebarStatus $record $current
        $barChip.Measure([Windows.Size]::new(334, 200))
        $barChip.Arrange([Windows.Rect]::new(0, 0, 334, $barChip.DesiredSize.Height))
        if (!$barChip.IsEnabled -or $barChip.Label.Text -ne $record.Label -or
            $barChip.Uploads.Text -notlike "*$summary" -or !$barChip.ToolTip.Contains($record.Tip) -or
            $barChip.Uploads.Foreground -ne (Sty $barChip.Tag.UploadColor) -or
            $barChip.Label.ActualHeight -le 0 -or $barChip.Label.Foreground -ne (Sty $record.Color)) {
            throw "Status row for $state"
        }
        $dlg = New-RebarDialog $barChip.Tag
        if (([uri]$dlg.Foot.Children[0].Tag).Host -ne $domain) { throw "Wrong guide for $gpu" }
        if (([uri]$dlg.Foot.Children[1].Tag).Host -ne 'devblogs.microsoft.com') { throw 'Missing DirectX requirements' }
        if ($state -in 'shared','unknown' -and $barChip.Tag.Firmware) { throw "Firmware advice for $state" }
        $dlg.Win.Close()
    }
    Set-RebarStatus $unavailable $old
    if ($barChip.Label.Foreground -ne (Sty 'GoodBrush') -or $barChip.Uploads.Foreground -ne (Sty 'WarnBrush') -or
        $barChip.Uploads.Text -notlike '*newer Windows*') { throw 'Windows 10 status row' }
    $dlg = New-RebarDialog $barChip.Tag
    $copy = $dlg.Body.Children[0].Content.Children | Where-Object { $_ -is [Windows.Controls.Border] }
    if ($copy.Child.Children[1].Tag -ne ($unavailable.Label + [Environment]::NewLine + $barChip.ToolTip)) {
        throw 'Diagnostic copy must match the displayed readings'
    }
    $dlg.Win.Close()
    $ExeMain = Join-Path $PSScriptRoot 'missing-engine.exe'
    Start-RebarProbe
    if (!$barChip.IsEnabled -or $barChip.Tag.State -ne 'unknown' -or
        $barChip.Uploads.Text -notlike '*unverified') { throw 'Failed probe should still offer help' }
    $dlg = New-RebarDialog $barChip.Tag
    if (!$dlg.Foot.Children[0].Tag) { throw 'Missing help without an adapter name' }
    $dlg.Win.Close()
}
if ($ProbeExe) {
    $hw = Get-Hardware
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
