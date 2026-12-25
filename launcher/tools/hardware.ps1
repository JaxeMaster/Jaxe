# Runs the PowerShell launcher's own functions for the hardware, the GPU check, the automatic settings and the page file
# on the cases of src-tauri/tests/hardware.rs, which compares the answers with this launcher's.
param(
    [Parameter(Mandatory)][string]$Release,
    # A JSON file with the cases. The answers are printed, as JSON in the same order.
    [Parameter(Mandatory)][string]$Cases
)
. (Join-Path $PSScriptRoot 'source.ps1')

foreach ($name in 'Get-CpuLayout', 'Get-GpuGeneration', 'Update-ProfileAdapter', 'Get-RamNotice', 'Get-Hardware', 'Initialize-ProfileHardware',
    'ConvertFrom-GpuProbe', 'Get-RebarSystem', 'Get-RebarDriver', 'Get-RebarDetails', 'Reset-AutoSettings', 'Set-Pagefile32',
    'Load-Settings', 'Save-Settings', 'Get-UserSwitches', 'Read-TitleInfo', 'Set-Title') {
    . (New-Piece (Find-Function $name).Extent.Text.Replace('[Environment]::ProcessorCount', '$processorCount'))
}
function Find-Piece([scriptblock]$test, $in = $main) {
    $piece = $in.Find($test, $true)
    if (!$piece) { throw "The launcher has no $test" }
    New-Piece $piece.Extent.Text
}
. (Find-Piece { param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'Defaults' })
. (Find-Piece { param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'LinkedUw' })
$firstRun = Find-Piece { param($n) $n -is [Management.Automation.Language.IfStatementAst] -and $n.Extent.Text -like 'if ($firstEver *' }
$dialog = Find-Function 'New-RebarDialog'
$guides = Find-Piece { param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -like '$guide, $url*' } $dialog
$meanings = Find-Piece { param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'meaning' } $dialog
$click = $main.Find({ param($n) $n -is [Management.Automation.Language.InvokeMemberExpressionAst] -and $n.Extent.Text -like '$autoBtn.Add_Click*' }, $true)
$detect = New-Piece $click.Arguments[0].ScriptBlock.Extent.Text.Trim().TrimStart('{').TrimEnd('}')
Set-StrictMode -Off

# The processor records come from the case instead of from Windows; everything after that is the launcher's.
$layout = (Find-Function 'Get-CpuLayout').Find({ param($n) $n -is [Management.Automation.Language.StringConstantExpressionAst] -and $n.Value -like '*CpuLayout Parse*' }, $true).Value
$read = 'public static CpuLayout Read() {'
if (!$layout.Contains($read)) { throw 'CpuLayout.Read has changed' }
$sample = "public static byte[] Records; public static ulong Allowed;`n$read return Records == null ? null : Parse(Records, Records.Length, Allowed); }`npublic static CpuLayout FromWindows() {"
Add-Type -Namespace jaxeLauncher -Name CpuLayout -MemberDefinition $layout.Replace($read, $sample)
Add-Type -TypeDefinition 'namespace jaxeUi { public static class Native { public static int Type; public static bool GetFirmwareType(ref uint type) { type = (uint)Type; return Type >= 0; } } }'

# Windows, as the case has it.
$case = $null
function Get-CimInstance {
    [CmdletBinding()] param([Parameter(Position = 0)][string]$ClassName, [string]$Query, [string]$Filter)
    if ($Query) {
        if ($case.rejectQueries) { throw 'Invalid query' }
        $ClassName = [regex]::Match($Query, 'FROM (\w+)').Groups[1].Value
    }
    if ($case.missing -contains $ClassName) { throw 'Invalid class' }
    $rows = $case.wmi.$ClassName
    if ($Filter -match "DeviceID = '(..)'") { $rows = $rows | Where-Object DeviceID -eq $Matches[1] }
    $rows
}
function Get-ChildItem { [CmdletBinding()] param($Path) for ($i = 0; $i -lt @($case.drivers).Count; $i++) { [pscustomobject]@{ PSPath = "$i" } } }
function Get-ItemProperty {
    [CmdletBinding()] param([Parameter(Position = 0)]$Path, $LiteralPath)
    if ($LiteralPath) { if ($case.registry) { return $case.registry }; throw 'No such key' }
    $driver = $case.drivers[[int]$Path]
    [pscustomobject]@{ DriverDesc = $driver.name; 'HardwareInformation.qwMemorySize' = $driver.bytes }
}
$said = New-Object Collections.ArrayList
$answer = 'OK'
function Show-Msg($text) { [void]$said.Add([string]$text); $answer }
function TL($key, $english) { $english }

function Show-Hardware($hw) {
    $l = $hw.CpuLayout
    [ordered]@{
        gpu = [string]$hw.Gpu; generation = $hw.Gen; isAmd = [bool]$hw.IsAMD; driver = [string]$hw.DriverVersion
        vramGb = [int]$hw.VramGB; classicVramGb = [int]$hw.ClassicVramGB; ramGb = [int]$hw.RamGB; ramNotice = "$($hw.RamNotice)"
        threads = $hw.Threads; cpu = $hw.Cpu; cpuVendor = $hw.CpuVendor; adapters = @($hw.VideoControllers).Count
        cpuLayout = $(if ($l) { @($l.Cores, $l.Threads, $l.Fast, $l.FastThreads, $l.Classes, $l.Middle) -join ',' } else { '' })
    }
}
function Read-Adapters($list) {
    @(foreach ($a in $list) { [pscustomobject]@{ Name = $a.name; PNPDeviceID = $a.pnpId; DriverVersion = $a.driver; DriverDate = $(if ($a.driverDate) { [datetime]$a.driverDate }) } })
}
function Read-Settings($changes) {
    $s = [ordered]@{}
    foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
    foreach ($p in $changes.PSObject.Properties) { $s[$p.Name] = $p.Value }
    $s
}
function Show-Changes($s) {
    $changes = [ordered]@{}
    foreach ($k in $s.Keys) { if ($s[$k] -cne $Defaults[$k]) { $changes[$k] = $s[$k] } }
    $changes
}

$run = @{
    generation = { Get-GpuGeneration $case.name }
    hardware = {
        $processorCount = $case.threads
        [jaxeLauncher.CpuLayout]::Records = $(if ($case.records) { [Convert]::FromBase64String($case.records) })
        [jaxeLauncher.CpuLayout]::Allowed = [uint64]$case.allowed
        $hw = Get-Hardware
        $before = Show-Hardware $hw
        $rules = foreach ($s in @{ ProfileRules = 'Classic' }, @{ ProfileRules = 'Updated' }) {
            $script:hw = $hw = $hw.PSObject.Copy()
            Initialize-ProfileHardware
            Show-Hardware $script:hw
            $hw.ClassicVramGB = $before.classicVramGb
        }
        [ordered]@{ read = $before; rules = @($rules) }
    }
    system = {
        [jaxeUi.Native]::Type = $case.firmware
        $r = Get-RebarSystem
        "$($r.Build)|$($r.Windows)|$($r.Boot)"
    }
    probe = {
        $result = ConvertFrom-GpuProbe $case.text $case.failure
        if (!$result) { return 'none' }
        $c = $case.hardware
        $hw = [pscustomobject]@{ Gpu = $c.gpu; Gen = Get-GpuGeneration $c.gpu; IsAMD = $c.isAmd; DriverVersion = $c.driver; VramGB = $c.vramGb; VideoControllers = Read-Adapters $c.adapters }
        $details = Get-RebarDetails $result ([pscustomobject]@{ Build = $case.build; Windows = $case.windows; Boot = $case.boot })
        $result.State = $details.State
        . $guides
        . $meanings
        $changed = Update-ProfileAdapter $hw $result
        [ordered]@{
            state = $details.State; label = $details.Label; tone = $details.Color; tip = $details.Tip -replace "`r"; notice = $details.Notice -replace "`r"
            firmware = $details.Firmware; oldDriver = $details.OldDriver; uploads = $details.UploadText; uploadsWarn = $details.UploadColor -eq 'WarnBrush'
            action = $details.Action; meaning = $meaning; guide = $guide; guideUrl = $url; driversUrl = [string]$drivers
            changed = $changed; gpu = $hw.Gpu; generation = $hw.Gen; isAmd = $hw.IsAMD; driver = [string]$hw.DriverVersion; vramGb = [int]$hw.VramGB
        }
    }
    first = {
        $Root = $case.root; $script:Ini = Join-Path $Root 'jaxe.ini'; $script:savedExtra = $null
        $NoGui = $false; $hw = @{ Gpu = 'A GPU'; RamGB = 32 }
        function Initialize-TitleData { }
        function Write-LauncherDiagnostic($what, $problem) { throw $problem }
        $firstEver = -not (Test-Path -LiteralPath $script:Ini)
        $s = Load-Settings
        . $firstRun
        , @([IO.File]::ReadAllLines($script:Ini))
    }
    reset = {
        $s = Read-Settings $case.settings
        Reset-AutoSettings $s
        Show-Changes $s
    }
    detect = {
        $script:updatedHardware = [pscustomobject]@{ Gpu = $case.gpu; Gen = Get-GpuGeneration $case.gpu; IsAMD = $case.gpu -match 'AMD|Radeon' }
        $s = Read-Settings $case.settings
        $xt = $null; $boxes = @{}; $uiProfNoteText = @{ Text = $case.note }
        function Save-Settings { }
        function Show-Tier { }
        function Get-Launch { @{ Summary = $case.summary } }
        $answer = 'Yes'
        . $detect
        [ordered]@{ said = $said[0].Replace("`n`n", "`n"); changes = Show-Changes $s }
    }
    page = {
        $commands = New-Object Collections.ArrayList
        function Select-PagefileDrive { $case.drive }
        function Start-Process {
            param($Program, $Verb, $WindowStyle, [switch]$Wait, [switch]$PassThru, $ArgumentList)
            $encoded = ($ArgumentList -split ' ')[-1]
            [void]$commands.Add([Text.Encoding]::Unicode.GetString([Convert]::FromBase64String($encoded)).Replace("`r", ''))
            if ($null -eq $case.exit) { throw 'The operation was canceled by the user.' }
            if ($case.after) { $case.wmi | Add-Member -Force Win32_PageFileSetting $case.after }
            [pscustomobject]@{ ExitCode = $case.exit }
        }
        Set-Pagefile32
        [ordered]@{ said = @($said); commands = @($commands) }
    }
}

$results = foreach ($case in (Get-Content -Raw -LiteralPath $Cases | ConvertFrom-Json)) {
    $said.Clear()
    , (. { param($what) & $run[$what] } $case.what)
}
ConvertTo-Json -InputObject @($results) -Depth 6 -Compress