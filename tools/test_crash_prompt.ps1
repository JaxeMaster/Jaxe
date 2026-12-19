# Exercise the launcher functions with fake process state, dialogs and delivery.
param([string]$RunLog)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$names = 'Ask-CrashUpload','Invoke-CrashCheck','Get-LaunchDiagnosis','Write-CrashDecision','Read-CrashRunTail','Send-CrashReport','Get-ReportResultText','Update-GameRunning','Save-Settings'
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $names
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

function Get-Process { if ($script:observed) { [pscustomobject]@{Id=42; StartTime=(Get-Date)} } }
function Get-CimInstance { [pscustomobject]@{CommandLine=$script:observed} }
function Set-GameRunningLook { }
function Update-PlayState { }
function Update-Folder { }
function Update-LastSession { }
function Update-ViseMenuLabel { }
function Update-UiNow { }
function Set-UiBusy($on) { $script:busy = $on }
function TL($key,$fallback) { $fallback }
function Get-Val($box) { $box }
function Set-Val($key) { $boxes[$key] = $s[$key] }
function Show-Toast($text) { $script:toast = $text }
function Save-Logs { $script:saves++ }
function Show-Msg($text,$buttons='OK',$icon,$buttonText,$option) {
    if ($script:busy) { throw 'Dialog opened while busy' }
    if ($script:failOpen) { $script:failOpen = $false; throw 'Simulated dialog failure' }
    if ($script:reenter) {
        $script:reenter = $false
        $script:seenAtPrompt = $s.CrashSeen
        Ask-CrashUpload
    }
    if ($option) {
        $script:offers++
        if ($option.Checked) { throw 'Preselected GPU capture' }
        $option.Checked = $script:chooseCapture
    }
    $script:lastText = $text
    $script:dialogs += $buttons
    if (!$answers.Count) { throw "Unexpected dialog $text" }
    $answers.Dequeue()
}
function Send-Report($kind) {
    if ($kind -ne 'crash' -or !$results.Count) { throw 'Unexpected upload' }
    $script:seenAtSend = $s.CrashSeen
    $script:exitSummary = $script:crashExitSummary
    $script:withoutLogs = $script:crashWithoutLogs
    $script:sentSession = $script:deferredCrash
    $script:sends++
    $code = $results.Dequeue()
    [pscustomobject]@{Ok = !$code; Error = $code}
}
function Reset-Case([string[]]$buttons = @(), [string[]]$replies = @()) {
    $script:answers = [Collections.Queue]::new($buttons)
    $script:results = [Collections.Queue]::new($replies)
    $script:s = [ordered]@{CrashReports='Ask'; CrashSeen=''; CrashFix='Auto'; CrashData='Off'; DebugMode='Off'}
    $script:offers = 0
    $script:chooseCapture = $false
    $script:toast = ''
    $script:boxes = @{}
    $script:dialogs = @()
    $script:saves = 0
    $script:sends = 0
    $script:gameRunning = $false
    $script:playProcess = $null
    $script:crashChecks = [Collections.Queue]::new()
    $script:sentSession = $null
    $script:restartPids = @()
    $script:gameStart = $null
    $script:failOpen = $false
    $script:reenter = $false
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

    $unsupported = "Error: no table of the pieces' functions for this build (pieces): streamed buffers cannot be bound"
    $commit = 'streamed memory: the host refused to commit pages of the arena; the hand-out is refused error=Windows (os error 1455)'
    foreach ($case in @(
        @{ Log="$unsupported (build 0123456789abcdef)"; Match='unsupported.*0123456789abcdef' },
        @{ Log='jaxe: host GPU failure: no compatible hardware adapter selected; D3D12 returned a software adapter'; Match='hardware GPU' },
        @{ Log='Error: no replacement shaders: none of these folders exists: bin\shader-replace'; Match='shader-replace' },
        @{ Log="Error: the replacement shaders' folder custom cannot be read: error"; Match='JAXE_SHADER_REPLACE' },
        @{ Log="The D3D12 SDK version configuration of the host exe is invalid. (0x887E0003)`nError: no D3D12 device"; Match='bin\\D3D12' },
        @{ Log=$unsupported; Match='unsupported.*game build' },
        @{ Log="win32_error=1455 len=0xb0000 streamed memory: the host refused to commit pages of the arena`nmemory allocation of 4507122 bytes failed"; Match='commit limit.*1455' },
        @{ Log="$commit`n memory allocation of 3998691 bytes failed"; Match='commit limit.*1455' }
    )) {
        Reset-Case @('Cancel')
        [IO.File]::WriteAllText($log, $case.Log)
        Ask-CrashUpload
        Check-Case 'YesNoCancel' 0 0
        if ($lastText -notmatch $case.Match -or $offers) { throw "Missing or misclassified diagnosis $lastText" }
    }
    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log,"jaxe: unhandled exception`nmemory allocation of 3395589 bytes failed")
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0
    if ($lastText -match '1455|shader-replace') { throw 'Inferred a specific cause from allocation size alone' }
    Reset-Case
    [IO.File]::WriteAllText($log, "$commit`ntitle: suspending (quit)")
    Ask-CrashUpload
    Check-Case '' 0 0

    Reset-Case @('No')
    $s.CrashReports = 'Never'
    [IO.File]::WriteAllText($log, $unsupported)
    Ask-CrashUpload
    Check-Case 'YesNo' 0 0
    if ($lastText -notmatch 'unsupported.*game build') { throw 'Missing local diagnosis' }

    # The optional checkbox shares the existing prompt. Only a deliberate
    # send or save arms the next game, never closing or cancelling.
    [IO.File]::WriteAllText($log,$failure)
    foreach ($case in @(
        @{ Mode='Ask'; Buttons=@('Yes','OK'); Responses=@(''); Choose=$true; Arm=$true; Dialogs='YesNoCancel,OK'; Sends=1; Saves=0 },
        @{ Mode='Ask'; Buttons=@('No'); Choose=$true; Arm=$true; Dialogs='YesNoCancel'; Sends=0; Saves=1 },
        @{ Mode='Ask'; Buttons=@('No'); Choose=$false; Arm=$false; Dialogs='YesNoCancel'; Sends=0; Saves=1 },
        @{ Mode='Ask'; Buttons=@('Cancel'); Choose=$true; Arm=$false; Dialogs='YesNoCancel'; Sends=0; Saves=0 },
        @{ Mode='Never'; Buttons=@('Yes'); Choose=$true; Arm=$true; Dialogs='YesNo'; Sends=0; Saves=1 },
        @{ Mode='Never'; Buttons=@('No'); Choose=$true; Arm=$false; Dialogs='YesNo'; Sends=0; Saves=0 }
    )) {
        Reset-Case $case.Buttons @($case.Responses | Where-Object { $null -ne $_ })
        $s.CrashReports = $case.Mode
        $boxes.CrashData = 'Off'
        $script:chooseCapture = $case.Choose
        Ask-CrashUpload
        Check-Case $case.Dialogs $case.Sends $case.Saves
        $expected = if ($case.Arm) { 'Next game' } else { 'Off' }
        if ($script:offers -ne 1 -or $s.CrashData -ne $expected -or $boxes.CrashData -ne $expected -or
            "CrashData=$expected" -notin (Get-Content $Ini) -or $s.CrashReports -ne $case.Mode) { throw 'Wrong GPU capture consent' }
    }
    Reset-Case @() @('')
    $s.CrashReports = 'Always'
    Ask-CrashUpload
    Check-Case '' 1 0
    if ($s.CrashData -ne 'Off' -or $script:toast -notlike '*Next game*') { throw 'Automatic report should only show a tip' }
    foreach ($setting in 'On','Next game','Debug') {
        Reset-Case @('Cancel')
        if ($setting -eq 'Debug') { $boxes.DebugMode = 'On' } else { $boxes.CrashData = $setting }
        Ask-CrashUpload
        Check-Case 'YesNoCancel' 0 0
        if ($script:offers) { throw 'Offered duplicate diagnostics' }
    }
    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log,"device removed diagnostic enabled`njaxe: unhandled exception 0xc0000005")
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0
    if ($script:offers) { throw 'Offered GPU capture on a CPU crash' }
    Remove-Item -LiteralPath $log
    foreach ($gpuLast in $false,$true) {
        Reset-Case @('Cancel')
        $latest = if ($gpuLast) { $failure } else { 'jaxe: panic on thread main' }
        [IO.File]::WriteAllText($record,"unix time 1, process 2`n$failure`nunix time 2, process 3`n$latest")
        Ask-CrashUpload
        Check-Case 'YesNoCancel' 0 0
        if ([bool]$script:offers -ne $gpuLast) { throw 'Used the wrong GPU crash record' }
    }
    Remove-Item -LiteralPath $record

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
    Remove-Item -LiteralPath $game
    $diag = "$Root\logs\launcher\crash-prompt.log"
    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log,'ERROR jaxe::copyback: copies back: no readback buffer; stopping')
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0

    # Keep a process handle alive the way the launcher must on Windows PowerShell.
    Reset-Case @('Cancel')
    $code = "[Console]::Error.WriteLine('jaxe: first-chance exception 0xc0000005'); [Environment]::Exit(-1073741819)"
    $encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($code))
    $child = Start-Process -FilePath ([Diagnostics.Process]::GetCurrentProcess().MainModule.FileName) -WindowStyle Hidden -ArgumentList "-NoProfile -EncodedCommand $encoded" -RedirectStandardError $log -PassThru
    [void]$child.Handle
    $child | Add-Member -NotePropertyName JaxeRunLog -NotePropertyValue $log
    $script:playProcess = $child
    if (!$child.WaitForExit(20000)) { throw 'Test child did not exit' }
    Update-GameRunning
    $child.Dispose()
    if ($script:lastText -notmatch '0xC0000005') { throw 'Missing exit code' }
    Update-GameRunning
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0

    Reset-Case
    $script:restartPids = @(17)
    $script:playProcess = [pscustomobject]@{Id=17;HasExited=$true;ExitCode=-1}
    Update-GameRunning
    Check-Case '' 0 0
    if ($s.CrashSeen) { throw 'Forced restart consumed a report' }

    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log,$failure)
    $handle = [IO.File]::Open($log,'Open','ReadWrite','None')
    try {
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=0;JaxeRunLog=$log}
        Update-GameRunning
        if ($dialogs.Count -or !$script:crashChecks.Count -or $s.CrashSeen) { throw 'Did not wait for locked run' }
    } finally { $handle.Dispose() }
    Update-GameRunning
    Update-GameRunning
    Check-Case 'YesNoCancel' 0 0

    Reset-Case @('Cancel')
    $handle = [IO.File]::Open($log,'Open','ReadWrite','ReadWrite')
    try { Ask-CrashUpload } finally { $handle.Dispose() }
    Check-Case 'YesNoCancel' 0 0

    Reset-Case @('Cancel')
    $script:failOpen = $true
    Ask-CrashUpload
    if ($s.CrashSeen -or !$script:crashChecks.Count) { throw 'Failed dialog consumed report' }
    $script:reenter = $true
    Update-GameRunning
    if ($script:seenAtPrompt -or !$s.CrashSeen) { throw 'CrashSeen changed at the wrong time' }
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0

    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log, 'title: suspending (window closed)')
    [IO.File]::SetLastWriteTimeUtc($log,[DateTime]::UtcNow.AddSeconds(-90))
    [IO.File]::WriteAllText($game,'fresh title crash')
    Ask-CrashUpload
    Check-Case 'YesNoCancel' 0 0
    Reset-Case @('Cancel')
    $script:gameStart = (Get-Date).AddSeconds(-30)
    [IO.File]::SetLastWriteTimeUtc($log,[DateTime]::UtcNow.AddSeconds(1))
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=0;JaxeRunLog=$log}
    Update-GameRunning
    Check-Case 'YesNoCancel' 0 0
    Remove-Item -LiteralPath $game

    Reset-Case @('Cancel')
    Remove-Item -LiteralPath $log
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=0;JaxeRunLog=$log}
    Update-GameRunning
    [IO.File]::WriteAllText($log,$failure)
    Update-GameRunning
    Check-Case 'YesNoCancel' 0 0

    # An abnormal exit that never produced a log must not attach an older run.
    Reset-Case @() @('')
    $s.CrashReports = 'Always'
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=3;JaxeRunLog="$log.missing"}
    1..5 | ForEach-Object { Update-GameRunning }
    if (!$script:withoutLogs -or $script:exitSummary -notmatch '0x00000003' -or $script:seenAtSend) { throw 'Incorrect exit-only report' }
    Check-Case '' 1 0

    # Relaunch during a retry. The old exit still prompts once, after the
    # second game closes, and the second game's clean log does not suppress it.
    Reset-Case @('Cancel')
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=3;JaxeRunLog="$log.missing"}
    Update-GameRunning
    $script:playProcess = [pscustomobject]@{HasExited=$false;StartTime=(Get-Date);ExitCode=0;JaxeRunLog=$log}
    Update-GameRunning
    if ($dialogs.Count -or $script:crashChecks.Count -ne 1) { throw 'Relaunch lost or interrupted a pending report' }
    [IO.File]::WriteAllText($log,'title: suspending (quit)')
    $script:playProcess.HasExited = $true
    1..5 | ForEach-Object { Update-GameRunning }
    if ($script:crashChecks.Count -or $script:lastText -notmatch '0x00000003') { throw 'Missing deferred exit' }
    Check-Case 'YesNoCancel' 0 0

    # Both games crash. The second title record must not become the first
    # exit's evidence, even if a background job held the checks until now.
    Reset-Case @('Yes','OK','Cancel') @('')
    $script:bgBusy = $true
    [IO.File]::WriteAllText($log,$failure)
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=3;JaxeRunLog=$log}
    $second = "$Root\logs\run-20261217-205433.log.err"
    $script:observed = 'jaxe.exe run game.exe --execute'
    Update-GameRunning
    $nextStart = $script:gameStart
    [IO.File]::WriteAllText($second,'jaxe: unhandled exception')
    [IO.File]::WriteAllText($game,'second crash')
    [IO.File]::SetLastWriteTimeUtc($game,$nextStart.ToUniversalTime().AddSeconds(1))
    $script:observed = $null
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=5;JaxeRunLog=$second}
    Update-GameRunning
    if ($script:crashChecks.Count -ne 2 -or $dialogs.Count) { throw 'Missing queued exit' }
    $script:bgBusy = $false
    Update-GameRunning
    if ($script:sentSession.Path -ne $log -or $script:sentSession.BeforeUtc -ne $nextStart.ToUniversalTime() -or
        $script:deferredCrash -or $s.CrashSeen -ne [IO.File]::GetLastWriteTimeUtc($log).Ticks.ToString()) { throw 'Mixed sessions' }
    Update-GameRunning
    Update-GameRunning
    if ($script:crashChecks.Count -or $script:lastText -notmatch '0x00000005') { throw 'Lost second crash' }
    Check-Case 'YesNoCancel,OK,YesNoCancel' 1 0
    Remove-Item -LiteralPath $game,$second

    Reset-Case @('Yes') @('daily_limit')
    $s.CrashReports = 'Always'
    Ask-CrashUpload
    if ($script:lastText -notmatch '00:00 UTC' -or $script:seenAtSend -or !$s.CrashSeen) { throw 'Daily limit failed' }
    Check-Case 'YesNo' 1 1
    Reset-Case
    [IO.File]::WriteAllText($log, 'ordinary log with no fatal marker')
    $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=0;JaxeRunLog=$log}
    1..5 | ForEach-Object { Update-GameRunning }
    Check-Case '' 0 0
    $history = [IO.File]::ReadAllText($diag)
    if ($script:crashChecks.Count -or $history -notmatch 'skip: no crash evidence' -or $history -notmatch 'retry 1' -or
        $history -notmatch 'delivery failed: daily_limit' -or $history.Contains($Root)) { throw 'Incorrect diagnostic history' }
    'PASS crash detection, exit, startup, settings, retry and local fallback'
} finally {
    if ((Resolve-Path $Root).Path -eq $Root -and (Split-Path $Root -Leaf) -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
