# Exercise the launcher functions with fake process state, dialogs and delivery.
param([string]$RunLog)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$names = 'Ask-CrashUpload','Read-CrashRunTail','Send-CrashReport','Get-ReportResultText','Update-GameRunning','Save-Settings'
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $names
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

function Get-Process { if ($script:observed) { [pscustomobject]@{Id=42; StartTime=(Get-Date)} } }
function Get-CimInstance { [pscustomobject]@{CommandLine=$script:observed} }
function Set-GameRunningLook { }
function Update-PlayState { }
function Update-Folder { }
function Update-LastSession { }
function Update-UiNow { }
function Set-UiBusy($on) { $script:busy = $on }
function TL($key,$fallback) { $fallback }
function Get-Val($box) { $box }
function Save-Logs { $script:saves++ }
function Show-Msg($text,$buttons='OK') {
    if ($script:busy) { throw 'Dialog opened while busy' }
    $script:dialogs += $buttons
    if (!$answers.Count) { throw "Unexpected dialog $text" }
    $answers.Dequeue()
}
function Send-Report($kind) {
    if ($kind -ne 'crash' -or !$results.Count) { throw 'Unexpected upload' }
    $script:sends++
    $code = $results.Dequeue()
    [pscustomobject]@{Ok = !$code; Error = $code}
}
function Reset-Case([string[]]$buttons = @(), [string[]]$replies = @()) {
    $script:answers = [Collections.Queue]::new($buttons)
    $script:results = [Collections.Queue]::new($replies)
    $script:s = [ordered]@{CrashReports='Ask'; CrashSeen=''; CrashFix='Auto'}
    $script:boxes = @{}
    $script:dialogs = @()
    $script:saves = 0
    $script:sends = 0
    $script:gameRunning = $false
    $script:playProcess = $null
    $script:observed = $null
    $script:ReportUrl = 'https://example.invalid'
}
function Check-Case($expected, $uploads, $local) {
    if (($dialogs -join ',') -ne $expected -or $sends -ne $uploads -or $saves -ne $local -or
        $answers.Count -or $results.Count -or $busy) { throw "Got $dialogs, $sends uploads, $saves saves. Expected $expected, $uploads, $local." }
}
$TitleId = 'TEST'
$Root = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$DataRoot = Join-Path $Root 'data'
$Ini = Join-Path $Root 'jaxe.ini'
$hw = @{Gen='RDNA2';IsAMD=$true}
$log = "$Root\logs\run-20261217-205432.log.err"
$record = "$DataRoot\TEST\crashes.log"
$game = "$DataRoot\TEST\temp\title.crash.log"
New-Item -ItemType Directory "$Root\logs","$DataRoot\TEST\temp" | Out-Null
try {
    Reset-Case
    Ask-CrashUpload
    $failure = 'jaxe: host GPU failure: host GPU device removed after 5 submissions (0x887A0006)'
    [IO.File]::WriteAllText($log, "device removed diagnostic enabled`njaxe: first-chance exception`ntitle: suspending (quit)")
    Ask-CrashUpload
    Check-Case '' 0 0

    # A missing crash record must not suppress a terminal failure. A running
    # game defers the prompt. Multiple timer ticks and reopening do not repeat it.
    Reset-Case @('Cancel')
    if ($RunLog) { [IO.File]::Copy((Resolve-Path $RunLog).Path, $log, $true) }
    else { [IO.File]::WriteAllText($log, ('x' * 2MB) + "`n$failure") }
    [IO.File]::SetLastWriteTimeUtc($log, [DateTime]::UtcNow)
    $script:playProcess = [pscustomobject]@{HasExited=$false;StartTime=(Get-Date)}
    Update-GameRunning
    Ask-CrashUpload
    if (!$script:gameRunning -or $dialogs.Count) { throw 'Prompted before exit' }
    $script:playProcess.HasExited = $true
    Update-GameRunning
    Update-GameRunning
    $s.CrashSeen = ((Get-Content $Ini | Where-Object { $_ -like 'CrashSeen=*' }) -split '=')[1]
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0

    # A launcher opened during a run can observe the process via CIM. A shader
    # compiler should never count as a run, even though its executable matches.
    Reset-Case @('Yes','Cancel') @('offline')
    $script:observed = 'jaxe.exe precompile'
    Update-GameRunning
    if ($script:gameRunning) { throw 'Precompile counted as a run' }
    $script:observed = 'jaxe.exe run game.exe --execute'
    Update-GameRunning
    if (!$script:gameRunning) { throw 'Existing run missed' }
    $script:observed = $null
    Update-GameRunning
    Ask-CrashUpload
    Check-Case 'YesNoCancel,YesNoCancel' 1 0

    Reset-Case
    $NoGui = $true
    Ask-CrashUpload
    $NoGui = $false
    $script:closing = $true
    Ask-CrashUpload
    $script:closing = $false
    if ($s.CrashSeen) { throw 'Skipped prompt consumed a report' }
    Check-Case '' 0 0

    # A crash can beat the first poll. Only retry after an explicit Yes.
    Reset-Case @('Yes','Yes','OK') @('timeout','')
    $script:playProcess = [pscustomobject]@{HasExited=$true}
    Update-GameRunning
    Check-Case 'YesNoCancel,YesNoCancel,OK' 2 0

    Reset-Case @('No') @('offline')
    $s.CrashReports = 'Always'
    Ask-CrashUpload
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 1 1

    Reset-Case @('Yes','Yes') @('rate_limited')
    Ask-CrashUpload
    Check-Case 'YesNoCancel,YesNo' 1 1

    Reset-Case @('Yes')
    $s.CrashReports = 'Always'
    $boxes.CrashReports = 'Never'
    Ask-CrashUpload
    Check-Case 'YesNo' 0 1

    Reset-Case @() @('')
    $s.CrashReports = 'Always'
    [IO.File]::WriteAllText($record, $failure)
    Ask-CrashUpload
    Remove-Item -LiteralPath $record
    Ask-CrashUpload
    Check-Case '' 1 0

    Reset-Case
    [IO.File]::SetLastWriteTimeUtc($log,[DateTime]::UtcNow.AddDays(-3))
    Ask-CrashUpload
    Ask-CrashUpload
    Check-Case '' 0 0

    Reset-Case
    [IO.File]::WriteAllText($game,'old crash')
    [IO.File]::WriteAllText($log,'title: suspending (window closed)')
    Ask-CrashUpload
    Check-Case '' 0 0
    Reset-Case @('No')
    Remove-Item -LiteralPath $log
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 1

    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log, ('x' * 1MB) + "`njaxe: unhandled exception 0xc0000005", [Text.Encoding]::Unicode)
    $s.CrashSeen = (Get-Item $game).LastWriteTimeUtc.Ticks.ToString()
    [IO.File]::SetLastWriteTimeUtc($log,[DateTime]::UtcNow.AddSeconds(1))
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0
    # A later crash still prompts even after declining the previous one.
    $answers.Enqueue('Cancel')
    [IO.File]::SetLastWriteTimeUtc($log,[DateTime]::UtcNow.AddSeconds(2))
    Ask-CrashUpload
    Check-Case 'YesNoCancel,YesNoCancel' 0 0
    'PASS crash detection, exit, startup, settings, retry and local fallback'
} finally {
    if ((Resolve-Path $Root).Path -eq $Root -and (Split-Path $Root -Leaf) -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
