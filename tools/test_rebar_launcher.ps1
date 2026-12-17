# Load only launcher helpers. No window, settings file or game needed.
param([string]$ProbeExe)
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($fn in $ast.FindAll({
    param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $n.Name -in 'Set-UploadPolicy','ConvertFrom-GpuProbe','Start-RebarProbe','New-Chip','New-Tb','New-Stack','Res'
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
if ($ProbeExe) {
    Add-Type -AssemblyName PresentationFramework
    $ExeMain = (Resolve-Path $ProbeExe).Path
    $Bin = Split-Path $ExeMain
    $script:uiDpCache = @{}
    $script:barChip = New-Chip 'Waiting'
    Start-RebarProbe
    $timeout = [Diagnostics.Stopwatch]::StartNew()
    while ($script:barTimer.IsEnabled -and $timeout.ElapsedMilliseconds -lt 10000) {
        [Windows.Threading.Dispatcher]::CurrentDispatcher.Invoke([action]{}, [Windows.Threading.DispatcherPriority]::Background)
        Start-Sleep -Milliseconds 30
    }
    if ($script:barChip.Label.Text -eq 'Waiting') { throw 'No live probe result' }
    $script:barChip.Label.Text
    $script:barChip.ToolTip
}
'Launcher checks passed'
