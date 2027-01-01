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
        $n.Name -in 'Set-UploadPolicy','ConvertFrom-GpuProbe','Start-RebarProbe','Set-RebarStatus','Update-RebarDisplay',
            'Get-RebarSystem','Get-RebarDetails','Get-RebarDriver','Get-Hardware','Get-GpuGeneration','Get-CpuLayout','New-RebarButton','New-RebarDialog',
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
Set-UploadPolicy @{ DirectPieces='Off' } $map
if (!$map.ContainsKey('JAXE_PIECES_DIRECT') -or $map.JAXE_PIECES_DIRECT -ne 0) { throw 'Saved direct geometry opt-out' }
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

# The launcher's profile and the engine's active GPU can be different.
$igpu = @{ Name='Intel UHD'; PNPDeviceID='PCI\VEN_8086&DEV_1234&SUBSYS_0000'; DriverVersion='31.0.1.2'; DriverDate=[datetime]::Today }
$card = @{ Name='NVIDIA GeForce'; PNPDeviceID='PCI\VEN_10DE&DEV_2684&SUBSYS_0000'; DriverVersion='32.0.15.6789'; DriverDate=[datetime]::Today.AddDays(-181) }
$hw = @{ Gpu=$igpu.Name; VideoControllers=@($igpu,$card) }
$dx = "JAXE_DXGI`tdiscrete`t10DE:2684`t24576`tyes`tNVIDIA GeForce`r`n"
$vk = "JAXE_VK`tdiscrete`t1.4.333`tNVIDIA 567.89`r`n"
$active = ConvertFrom-GpuProbe "${dx}${vk}JAXE_GPU`tfull`t24576`t24576`tyes`tNVIDIA GeForce"
$info = Get-RebarDetails $active $current
if (!$info.OldDriver -or $info.Tip -notlike '*Dedicated GPU*1.4.333*NVIDIA 567.89*32.0.15.6789*181 days old*Intel UHD*' -or
    $info.Tip -like '*31.0.1.2*' -or $info.Tip -like '*SUBSYS*' -or $info.Color -ne 'GoodBrush') { throw 'Hybrid GPU or old driver diagnosis' }
$integrated = ConvertFrom-GpuProbe ("JAXE_DXGI`tuma`t8086:1234`t128`tyes`tIntel UHD`n" +
    "JAXE_VK`tintegrated`t1.3.200`tIntel`nJAXE_GPU`tshared`t0`t128`tyes`tIntel UHD")
$info = Get-RebarDetails $integrated $current
if ($info.Label -notlike '*Integrated GPU*' -or $info.Firmware -or $info.OldDriver -or
    $info.Tip -notlike '*iGPU*31.0.1.2*High performance*' -or $info.Tip -like '*32.0.15.6789*') { throw 'iGPU diagnosed as dedicated' }
foreach ($kind in 'uma','software','remote','unknown') {
    $result = ConvertFrom-GpuProbe "JAXE_DXGI`t$kind`t8086:1234`t128`tyes`tIntel UHD" 'Timed out'
    if ($result.State -eq 'likely' -or $result.Tip -notlike '*Timed out*') { throw "Assumed ReBAR for $kind" }
}
$missing = ConvertFrom-GpuProbe ("${dx}JAXE_VK_ERROR`tCannot load vulkan-1.dll.`n" +
    "JAXE_GPU`tunknown`t0`t24576`tyes`tNVIDIA GeForce")
if ($missing.State -ne 'likely' -or $missing.Tip -notlike '*24576 MiB*vulkan-1.dll*' -or
    $missing.Tip -like '*Vulkan estimate*' -or (Get-RebarDetails $missing $current).Firmware) { throw 'DirectX fallback' }
$interrupted = ConvertFrom-GpuProbe $dx 'The GPU check exited with code 7.'
if ($interrupted.State -ne 'likely' -or $interrupted.Tip -notlike '*NVIDIA GeForce*code 7*') { throw 'Lost DXGI report on exit' }
$noUpload = $dx.Replace("`tyes`t","`tno`t")
$unmatched = ConvertFrom-GpuProbe ("${noUpload}JAXE_VK_ERROR`tNo LUID match.`n" +
    "JAXE_GPU`tunknown`t0`t24576`tno`tNVIDIA GeForce")
if ($unmatched.State -ne 'unknown' -or $unmatched.Label -eq 'ReBAR: Unknown' -or
    $unmatched.Tip -notlike '*No LUID match*' -or (Get-RebarDetails $unmatched $current).Firmware) { throw 'Unmatched Vulkan adapter' }
$noHeap = ConvertFrom-GpuProbe "${noUpload}${vk}JAXE_GPU`tunknown`t0`t24576`tno`tNVIDIA GeForce"
if ($noHeap.Tip -notlike '*no CPU-visible local VRAM*') { throw 'Missing heap diagnosis' }
$duplicate = Get-RebarDriver $active @{VideoControllers=@($card,$card)}
if ($duplicate.Text -notlike '*multiple matching*' -or $duplicate.Old) { throw 'Ambiguous driver' }
$savedHardware = $hw
$radeon = @{ Name='AMD Radeon RX 9070 XT'; PNPDeviceID='PCI\VEN_1002&DEV_7550&SUBSYS_0000'; DriverVersion='32.0.1.2' }
$hw = @{ Gpu='NVIDIA GeForce RTX 5090'; VideoControllers=@($radeon) }
$differentName = ConvertFrom-GpuProbe "JAXE_DXGI`tdiscrete`t1002:7550`t16191`tyes`tNVIDIA GeForce RTX 5090"
$info = Get-RebarDetails $differentName $current
if ($info.Tip -notlike '*RTX 5090*1002:7550*RX 9070 XT*' -or $info.Tip -like '*SUBSYS*' -or
    $info.Tip -like '*different adapter*') { throw 'Missing Windows name for a matching PCI device' }
$hw.Gpu = $active.Gpu
$info = Get-RebarDetails $active $current
if ($info.Tip -notlike '*no matching Windows adapter*RX 9070 XT*' -or $info.Tip -like '*32.0.1.2*') {
    throw 'Keep the only Windows GPU visible without assigning its driver to the wrong adapter'
}
$hw = $savedHardware
$sample = $card.Clone()
$fixture = @{VideoControllers=@($sample)}
$today = [datetime]::new(2026,12,19)
foreach ($days in -1,0,1,180,181) {
    $sample.DriverDate = $today.AddDays(-$days)
    $driver = Get-RebarDriver $active $fixture $today
    if ($driver.Old -ne ($days -gt 180) -or ($days -lt 0 -and $driver.Text -notlike '*future*')) { throw "Driver age $days" }
}
$sample.DriverDate = $null
if ((Get-RebarDriver $active $fixture).Text -notlike '*date unavailable*') { throw 'Missing driver date' }
if ($TestUi -or $ProbeExe) {
    $s = @{ Theme='Purple'; Language='English' }
    $script:i18n = @{ English=@{} }
    $source = $ast.Extent.Text
    . "$PSScriptRoot\..\release\launcher\native.ps1"
    . "$PSScriptRoot\..\release\launcher\styles.ps1"
    $start = $source.IndexOf('$script:uiSetting = $false')
    if ($start -lt 0) { throw 'Missing launcher UI settings initialization' }
    $end = $source.IndexOf('# A folder from the Explorer-style picker', $start)
    if ($end -lt 0) { throw 'Missing launcher UI setup boundary' }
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
        $retry = $dlg.Body.Children[0].Content.Children | Where-Object Name -eq 'RetryGpuProbe'
        if ([bool]$retry -ne ($state -eq 'unknown')) { throw "Retry visibility for $state" }
        if ($state -in 'shared','unknown' -and $barChip.Tag.Firmware) { throw "Firmware advice for $state" }
        $dlg.Win.Close()
    }
    Set-RebarStatus $active $current
    if ($barChip.Notice.Visibility -ne 'Visible' -or
        $barChip.Notice.Text -notlike '*Jaxe uses NVIDIA GeForce*Check for driver updates*') { throw 'Missing GPU or driver notice' }
    $dlg = New-RebarDialog $barChip.Tag
    $row = $dlg.Body.Children[0].Content.Children | Where-Object { $_ -is [Windows.Controls.Grid] }
    if (([uri]$row.Children[1].Tag).Host -ne 'www.nvidia.com') { throw 'Driver link for selected card' }
    $dlg.Win.Close()
    Set-RebarStatus $integrated $current
    if ($barChip.Notice.Visibility -ne 'Collapsed' -or $barChip.Tag.Firmware) { throw 'Stale warning on iGPU' }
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
    if (!$barChip.IsEnabled -or $barChip.Tag.State -ne 'unknown' -or $barChip.ToolTip -notlike '*missing*selection unverified*' -or
        $barChip.Uploads.Text -notlike '*unverified') { throw 'Failed probe should still offer help' }
    $dlg = New-RebarDialog $barChip.Tag
    if (!$dlg.Foot.Children[0].Tag) { throw 'Missing help without an adapter name' }
    $retry = $dlg.Body.Children[0].Content.Children | Where-Object Name -eq 'RetryGpuProbe'
    if (!$retry) { throw 'No retry for a failed probe' }
    $previous = $barChip.Tag
    $retry.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    if ($barChip.Tag -eq $previous -or !$barChip.IsEnabled -or $barChip.Tag.State -ne 'unknown') {
        throw 'Retry did not refresh a failed check'
    }
    $timedOut = ConvertFrom-GpuProbe "JAXE_DXGI`tdiscrete`t1002:1234`t8192`tyes`tTest GPU" 'The GPU check timed out.'
    Set-RebarStatus $timedOut $current
    $dlg = New-RebarDialog $barChip.Tag
    $retry = $dlg.Body.Children[0].Content.Children | Where-Object Name -eq 'RetryGpuProbe'
    if (!$retry -or $barChip.Tag.State -ne 'likely') { throw 'No retry for a partial DXGI report' }
    if (!$ProbeExe) { $dlg.Win.Close() }
}
if ($ProbeExe) {
    $hw = Get-Hardware
    $ExeMain = (Resolve-Path $ProbeExe).Path
    $Bin = Split-Path $ExeMain
    if ($TestUi) {
        $retry.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    } else {
        $script:barChip = New-RebarButton
        Start-RebarProbe
    }
    $firstPid = $script:barPid
    if (!$firstPid -or $barChip.IsEnabled -or $barChip.Tag) { throw 'Expected a fresh asynchronous probe' }
    Start-RebarProbe
    if ($script:barPid -ne $firstPid) { throw 'Duplicate probe launched' }
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    while ($script:barTimer.IsEnabled -and $timeout.ElapsedMilliseconds -lt 33000) {
        [Windows.Threading.Dispatcher]::CurrentDispatcher.Invoke([action]{}, [Windows.Threading.DispatcherPriority]::Background)
        Start-Sleep -Milliseconds 30
    }
    if (!$barChip.IsEnabled -or $barChip.ToolTip -notlike '*Jaxe GPU:*') { throw "No live probe result. $($barChip.ToolTip)" }
    $script:barChip.Label.Text
    $script:barChip.ToolTip
}
'Launcher checks passed'
