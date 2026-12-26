# Runs the PowerShell launcher's own report functions on made-up cases, for src-tauri/src/reports/tests to compare with.
# Cases and results are JSON files, so that one start of PowerShell does for all of them. Nothing is sent.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Cases,
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off
# Numbers in texts, on every PC.
[Threading.Thread]::CurrentThread.CurrentCulture = 'en-US'

foreach ($name in 'Protect-ReportSecrets', 'Protect-ReportText', 'Read-ReportTail', 'Add-ReportEvents', 'Copy-LocalReportLog',
    'Select-CrashHistory', 'New-LogBundle', 'Write-LauncherSettings', 'Get-CrashContext', 'Get-CrashHeadline', 'Get-LaunchDiagnosis',
    'Get-ReportResultText', 'Read-CrashRunTail', 'Invoke-CrashCheck', 'Remove-OldRunLogs') { . (New-Piece (Find-Function $name).Extent.Text) }
# What the functions reach outside themselves.
function TL($key, $fallback) { $fallback }
function Optimize-ReportZip { }
function Sync-DiscordPresence { }
function Write-CrashDecision($reason) { $script:told.decisions += $reason }
function Save-Logs { }
function Save-Settings { }
function Send-CrashReport { }
function Show-Toast { $script:told.offered = $true }
function Show-Msg($text, $buttons, $icon, $buttonText, $option) {
    $script:told.questions += $text
    if ($option) { $script:told.offered = $true }
    # To the question about the report this saves the logs. So does a Yes to the one that only offers that.
    if ($buttons -eq 'YesNo' -and $text -like '*Save logs to your desktop for a bug report?') { 'Yes' } else { 'No' }
}
function Read-Session($case) {
    if (!$case) { return $null }
    $time = { param($ms) if ($null -ne $ms) { [DateTimeOffset]::FromUnixTimeMilliseconds($ms).UtcDateTime } }
    [pscustomobject]@{ Path = $case.path; Started = (& $time $case.started); BeforeUtc = (& $time $case.before); ProcessId = $case.process }
}

# The cases of one kind; a list that is not there is empty.
function Get-Cases($name) { if ($null -ne $in.$name) { $in.$name } }

$in = [IO.File]::ReadAllText($Cases) | ConvertFrom-Json
$env:USERNAME = $in.user; $env:COMPUTERNAME = $in.pc; $env:USERDOMAIN = $in.domain
$ReportUrl = 'https://relay.invalid'
$result = [ordered]@{ folder = Split-Path -Leaf ([Environment]::GetFolderPath('UserProfile')) }
$result.secrets = @(Get-Cases 'secrets' | ForEach-Object { Protect-ReportSecrets $_ })
$result.texts = @(Get-Cases 'texts' | ForEach-Object { Protect-ReportText $_ })
# With Turkish settings an i has other cases.
[Threading.Thread]::CurrentThread.CurrentCulture = 'tr-TR'
$result.turkish = @(Get-Cases 'turkish' | ForEach-Object { Protect-ReportText $_ })
[Threading.Thread]::CurrentThread.CurrentCulture = 'en-US'
$result.diagnoses = @(Get-Cases 'diagnoses' | ForEach-Object { "$(Get-LaunchDiagnosis $_.tail $_.commit)" })
$result.histories = @(Get-Cases 'histories' | ForEach-Object {
    $session = Read-Session $_.session
    $run = if ($null -ne $_.made) { [pscustomobject]@{ CreationTimeUtc = [DateTimeOffset]::FromUnixTimeMilliseconds($_.made).UtcDateTime } }
    [ordered]@{ all = "$(Select-CrashHistory $_.text $session $run)"; latest = "$(Select-CrashHistory $_.text $session $run -Headline)" }
})
$result.tails = @(Get-Cases 'tails' | ForEach-Object { Read-ReportTail $_.path $_.limit -KeepHardware:([bool]$_.hardware) })
$hw = $in.hardware
$result.headlines = @(Get-Cases 'headlines' | ForEach-Object {
    $Root = $_.root; $DataRoot = $_.data; $TitleId = 'ABCD'
    $session = Read-Session $_.session
    $context = Get-CrashContext $session
    $head = Get-CrashHeadline $session $context
    [ordered]@{
        context = @($context.Version, $context.Engine, $context.Profile, $context.Mode, $context.StartedUtc, $context.Cpu, $context.Gpu, "$($context.RamGB)", "$($context.VramGB)")
        summary = $head.Summary; signature = $head.Signature
    }
})
$result.bundles = @(Get-Cases 'bundles' | ForEach-Object {
    $Root = $_.root; $DataRoot = $_.data; $TitleId = 'ABCD'
    $env:TEMP = $_.temp
    $s = [ordered]@{ Theme = 'Red' }; $choices = @{}
    $entries = [Collections.Generic.List[object]]::new()
    $zip = New-LogBundle $_.tail -Compact:([bool]$_.compact) -Session (Read-Session $_.session)
    if ($zip) {
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($entry in $archive.Entries) {
                $reader = [IO.StreamReader]::new($entry.Open())
                try { $entries.Add(@($entry.FullName, $reader.ReadToEnd())) } finally { $reader.Dispose() }
            }
        } finally { $archive.Dispose() }
        Remove-Item -LiteralPath $zip
    }
    , $entries
})
$result.checks = @(Get-Cases 'checks' | ForEach-Object {
    $Root = $_.root; $DataRoot = $_.data; $TitleId = 'ABCD'
    $script:told = @{ decisions = @(); questions = @(); offered = $false }
    $script:crashExitSummary = $null; $script:crashWithoutLogs = $false
    $s = [ordered]@{ CrashSeen = $_.seen; CrashReports = $_.reports; CrashData = $_.capture; DebugMode = 'Off'; CrashFix = 'Auto' }
    $check = Read-Session $_.session
    foreach ($name in 'code', 'attempts', 'startup') { $check | Add-Member $name $_.$name }
    $boxes = @{}
    $waits = $false
    $check | Add-Member Retry $false; $check | Add-Member Handled $false; $check | Add-Member Sending $false
    Invoke-CrashCheck $check
    [ordered]@{
        decision = $script:told.decisions[0]; questions = $script:told.questions; offered = $script:told.offered
        retry = $check.Retry; seen = [string]$s.CrashSeen
        exit = [string]$script:crashExitSummary; withoutLogs = [bool]$script:crashWithoutLogs
    }
})
if ($in.old) {
    Remove-OldRunLogs 30 $in.old
    $result.old = @(Get-ChildItem -LiteralPath (Join-Path $in.old 'logs') -Recurse -File | ForEach-Object Name | Sort-Object)
}
$words = 'prepare', 'timeout', 'offline', 'http 500', 'channel_error', 'rate_limited'
$result.results = @($words | ForEach-Object { Get-ReportResultText ([pscustomobject]@{ Ok = $false; Error = $_ }) }) +
    @((Get-ReportResultText ([pscustomobject]@{ Ok = $true })), (Get-ReportResultText ([pscustomobject]@{ Ok = $true; Duplicate = $true })))
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject $result -Depth 8 -Compress), [Text.UTF8Encoding]::new($false))
