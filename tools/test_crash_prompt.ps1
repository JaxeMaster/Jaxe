# Exercise the launcher functions with fake process state, dialogs and delivery.
param([string]$RunLog)
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$names = 'Ask-CrashUpload','Invoke-CrashCheck','Get-LaunchDiagnosis','Write-CrashDecision','Read-CrashRunTail','Send-CrashReport','Get-ReportResultText','Update-GameRunning','Save-Settings'
$names += 'Write-PlayHistory','Select-CrashHistory','Get-BlockedFile'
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
    $script:sentSession = $script:crashSession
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

    $pe32 = 'Error: unsupported image: expected PE32+, found Pe32'
    $write = 'Error: writing C:\Users\Private User\cache\jaxe-image-1234abcdef567890.tmp'
    $full = "$write`r`n`r`nCaused by:`r`n    Speicherplatz fehlt. (os error 112)"
    $noPage = "Error: no page near the image`r`n`r`nCaused by:`r`n    Auslagerungsdatei zu klein."
    foreach ($other in 'Error: unsupported image: expected PE32+, found Elf64',
                       'Error: writing C:\data\save.tmp (os error 112)',
                       "Error: creating D:\data\storage`n`nCaused by:`n    Disk full (os error 112)",
                       "Error: writing D:\data\save.tmp`n`nCaused by:`n    Disk full (os error 112)",
                       "Error: reading a file`nwarning: write failed (os error 112)",
                       "$write`n`nCaused by:`n    Access denied (os error 5)`nwarning: (os error 112)",
                       "$write (os error 1455)", "warning: $write (os error 112)",
                       'Error: no free page near the image', "$noPage (os error 87)`nwarning: (os error 1455)") {
        if (Get-LaunchDiagnosis $other) { throw "Unrelated launch error misclassified: $other" }
    }
    foreach ($case in @(
        @{ Log=$pe32; Match='64-bit.*game' },
        @{ Log=$full; Match='cache.*112' },
        @{ Log="$noPage (os error 1455)"; Match='commit limit.*1455' },
        @{ Log='Error: unknown'; Match='0x00000001' }
    )) {
        $known = $case.Log -ne 'Error: unknown'
        if ($known) { Reset-Case @('OK') @('') } else { Reset-Case @() @('') }
        $s.CrashReports = 'Always'
        [IO.File]::WriteAllText($log, $case.Log)
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=1;JaxeRunLog=$log;StartTime=(Get-Date).AddSeconds(-1)}
        1..5 | ForEach-Object { Update-GameRunning }
        if ($known) { Check-Case 'OK' 1 0 } else { Check-Case '' 1 0 }
        if (!$exitSummary -or $exitSummary -notmatch $case.Match -or $exitSummary -match 'Private User|jaxe-image-' -or $withoutLogs) {
            throw "Incorrect startup report summary: $exitSummary"
        }
    }
    $unsupported = "Error: no table of the pieces' functions for this build (pieces): streamed buffers cannot be bound"
    $barriers = 'Error: Jaxe requires D3D12 enhanced barriers (0x887A0004).'
    foreach ($other in 'Error: Jaxe could not initialize Direct3D 12 (0x887A0004).',
                       'host device: skipping adapter without Shader Model 6.6',
                       'host device: skipping adapter without enhanced barriers',
                       'Error: Jaxe requires D3D12 enhanced barriers (0x887A0005).') {
        if (Get-LaunchDiagnosis $other) { throw "Incorrect barrier diagnosis for $other" }
    }
    # Only a refused folder of the cache itself, with its own cause. The data folder has other names.
    $denied = "Error: creating C:\Users\Private User\cache\images`r`n`r`nCaused by:`r`n    Zugriff verweigert (os error 5)"
    $missing = $denied.Replace('(os error 5)', '(os error 3)')
    foreach ($other in $denied.Replace('cache\images', 'images\0123ABCD\storage'), $missing,
                       "$missing`r`nwarning: (os error 5)", "warning: $denied") {
        if (Get-LaunchDiagnosis $other) { throw "Incorrect cache access diagnosis for $other" }
    }
    $summary = ''
    foreach ($folder in 'images','shaders','dstorage','pipelines') {
        $text = Get-LaunchDiagnosis $denied.Replace('cache\images', "cache\$folder") '' ([ref]$summary)
        if ($text -notmatch "\b$folder\b.*error 5\b.*Shader Cache Folder" -or $summary -notmatch "\b$folder\b.*error 5\b" -or
            "$text $summary" -match 'Private User') { throw "Missing cache access diagnosis for $folder. Got '$text' and '$summary'" }
    }
    $commit = 'streamed memory: the host refused to commit pages of the arena; the hand-out is refused error=Windows (os error 1455)'
    foreach ($case in @(
        @{ Log="$unsupported (build 0123456789abcdef)"; Match='unsupported.*0123456789abcdef' },
        @{ Log=$pe32; Match='64-bit.*game' },
        @{ Log=$full; Match='cache.*112' },
        @{ Log="${write}: Disk full (os error 112)"; Match='cache.*112' },
        @{ Log='Error: Jaxe requires Shader Model 6.6 for legacy mesh emulation.'; Match='Shader Model 6\.6.*driver' },
        @{ Log=$barriers; Match='enhanced barriers.*driver' },
        @{ Log=$denied; Match='images.*error 5' },
        @{ Log='Error: Jaxe could not initialize Direct3D 12 (0x887E0003).'; Match='bin\\D3D12' },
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
        if ($lastText -notmatch $case.Match -or $lastText -match 'Private User|jaxe-image-' -or $offers) { throw "Missing or misclassified diagnosis $lastText" }
    }
    # Keep the first same-run refusal with its own counters, even outside the final MiB.
    $esc = [char]27
    $first = "streamed memory: the host refused to commit pages of the arena len=0x730000 win32_error${esc}[0m=${esc}[0m1455 system_committed_bytes=3145728 system_commit_limit_bytes=4194304"
    $later = "$commit len=0xb0000 system_committed_bytes=5242880 system_commit_limit_bytes=6291456"
    $allocation = 'memory allocation of 3998691 bytes failed'
    $padding = (('x' * 127) + "`n") * 17000
    foreach ($end in $allocation,"$later`n$allocation") {
        Reset-Case @('Cancel')
        [IO.File]::WriteAllText($log, "$first`n$padding$end")
        Ask-CrashUpload
        Check-Case 'YesNoCancel' 0 0
        if ($lastText -notmatch '1455' -or $lastText -notmatch '7536640' -or $lastText -notmatch '3998691' -or
            $lastText -notmatch '3[.,]0.*4[.,]0 MiB' -or $lastText -match '720896|win32_error') {
            throw 'Lost or mixed the first refused request and system commit sample'
        }
    }
    foreach ($other in "$allocation`n$commit","$commit`njaxe: unhandled exception","$commit`ncommand list close failed",
                       "win32_error=1455`nthe host refused to commit pages of the arena`n$allocation") {
        if (Get-LaunchDiagnosis $other) { throw 'Reported an unpaired or later refusal' }
    }
    foreach ($other in "Error: no replacement shaders: unrelated`n$padding$allocation",
                       "$first`n$padding`ntitle: suspending (window closed)",
                       "$first`n$padding`ncommand list close failed") {
        Reset-Case
        [IO.File]::WriteAllText($log, $other)
        Ask-CrashUpload
        Check-Case '' 0 0
    }
    # A missing middle must not turn two partial lines into a matching refusal.
    $part = 'the host refused to commit pages of the arena'
    $head = ('a' * (1MB - $part.Length)) + $part
    $end = " win32_error=1455`n$allocation`n"
    [IO.File]::WriteAllText($log, $head + "`nignored`n" + $end + ('t' * (1MB - $end.Length)))
    $prefix = ''
    $tail = Read-CrashRunTail (Get-Item -LiteralPath $log) ([ref]$prefix)
    if (Get-LaunchDiagnosis $tail $prefix) { throw 'Joined a split refusal across a gap' }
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
    foreach ($notice in 'not responding: the relay has waited 10 s for the card. The run continues.',
                         'responding again: the relay finished waiting') {
        Reset-Case @('Cancel')
        [IO.File]::WriteAllText($record,"unix time 1, process 2`n$failure`nunix time 2, process 3`njaxe: host GPU $notice")
        Ask-CrashUpload
        if ($dialogs.Count -or $s.CrashSeen) { throw "Nonfatal GPU notice was treated as a crash: $notice" }
    }
    'PASS nonfatal GPU wait and recovery do not prompt on restart'
    Reset-Case @('Cancel')
    [IO.File]::WriteAllText($log, 'normal startup')
    [IO.File]::WriteAllText($record,"unix time 1, process 2`n$failure")
    Ask-CrashUpload
    if ($dialogs.Count -or $s.CrashSeen) { throw 'A touched crash history blamed the new session for an old crash' }
    Remove-Item -LiteralPath $log
    Remove-Item -LiteralPath $record

    # Record the launch configuration before in-game edits. A later Play must
    # not absorb a delayed exit or expose arbitrary overrides in the history.
    Reset-Case
    $history = "$Root\logs\launcher\play-history.csv"
    $launch = @{ Game=@{frame_rate=60}; Env=@{JAXE_UPSCALER='fsr'; JAXE_FRAME_GENERATION='2x'; JAXE_FRAME_GENERATOR='fsr'; JAXE_EXTRA='private'} }
    Write-PlayHistory $log 'started' $launch
    $launch.Game.frame_rate=30
    Write-PlayHistory "$Root\logs\run-20261217-205433.log.err" 'started' $launch
    $head = '2026-12-17T20:54:34.120Z  INFO jaxe_gpu::session: boot stage=device elapsed_ms=120'
    $fps = '2026-12-17T20:54:41.120Z  INFO jaxe_gpu::host: 60.5 fps, 16.5 ms/frame'
    $totals = '2026-12-17T20:54:41.120Z  INFO jaxe_gpu::host: hitch totals ge100_ms=4 ge500_ms=2'
    # Even a normal info log can exceed 200 KiB before the first scene.
    $scene = '2026-12-17T20:55:21.120Z  INFO jaxe_gpu::session: boot stage=first_scene elapsed_ms=47120'
    [IO.File]::WriteAllText($log, "$head`n" + ('x' * 220000) + "`n$scene`n" + ('x' * 615000) + "`n$fps`n$totals`n")
    $script:playProcess = [pscustomobject]@{HasExited=$true;StartTime=Get-Date;JaxeRunLog=$log;ExitCode=0;Id=42}
    Update-GameRunning
    $rows = @(Import-Csv -LiteralPath $history)
    if ($rows[0].State -ne 'started' -or $rows[0].FrameRate -ne '30' -or
        $rows[1].State -ne 'exited' -or $rows[1].ExitCode -ne '0' -or $rows[1].FrameRate -ne '60' -or
        $rows[1].FrameGen -ne 'fsr-2x' -or $rows[1].LastBoot -ne 'first_scene' -or $rows[1].BootMs -ne '47120' -or
        $rows[1].LastFps -ne '60.5' -or $rows[1].Ge100ms -ne '4' -or $rows[1].Ge500ms -ne '2') { throw 'History used the wrong launch or missed bounded exit data' }
    foreach ($i in 1..21) { Write-PlayHistory ("run-20261218-0000{0:D2}.log.err" -f $i) 'failed' $launch }
    $rows = @(Import-Csv -LiteralPath $history)
    if ($rows.Count -ne 20 -or $rows[-1].Run -ne '20261218-000002' -or (Get-Content $history -Raw) -match 'private|JAXE_') { throw 'History retention or field filtering failed' }
    'PASS bounded Play history, exit identity and launch-time settings'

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

    # Show only this exit's terminal signature and log basename.
    $image = 'jaxe-image-b99f876b74d4a77f.dll'
    $breakpoint = "jaxe: unhandled exception 0x80000003 at $image+0x4dcbc9d"
    $access = 'jaxe: unhandled exception 0xc0000005 at jaxe.exe+0x45 (write 0xdead)'
    $timeout = 'drive bench: the done file is written (STOP: the world was not reached in 600 s)'
    $lap = 'drive bench: the done file is written (drive benchmark done)'
    # bench-watch closes the game with -1 a few seconds after any marker. The game logs on until then.
    foreach ($marker in $timeout, $lap, $lap.Replace('drive benchmark done', 'STOP: the route has no length')) {
        Reset-Case @()
        [IO.File]::WriteAllText($log, "$marker`nINFO jaxe_gpu::host: 60.0 fps")
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=-1;JaxeRunLog=$log;StartTime=(Get-Date).AddSeconds(-1)}
        1..5 | ForEach-Object { Update-GameRunning }
        if ($dialogs.Count -or $s.CrashSeen) { throw "Benchmark shutdown prompted for a crash: $marker" }
    }
    foreach ($case in @(
        @{ Code=-1; Tail="$timeout`njaxe: panic on thread main" }
        @{ Code=-1073741819; Tail=$timeout }
        @{ Code=-1; Tail="$lap`njaxe: panic on thread main" }
        @{ Code=-1073741819; Tail=$lap }
        @{ Code=-1; Tail='INFO jaxe_gpu::host: 60.0 fps' }
    )) {
        Reset-Case @('Cancel')
        [IO.File]::WriteAllText($log, $case.Tail)
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=$case.Code;JaxeRunLog=$log;StartTime=(Get-Date).AddSeconds(-1)}
        1..5 | ForEach-Object { Update-GameRunning }
        Check-Case 'YesNoCancel' 0 0
    }
    foreach ($case in @(
        @{ Code=-1073741571; Tail='jaxe: unhandled exception 0xc00000fd at jaxe.exe+0x70'; Site='jaxe.exe+0x70'; Mode='Ask' }
        @{ Code=-1073741571; Tail='jaxe: first-chance exception 0xc00000fd at jaxe.exe+0x70'; Mode='Ask' }
        @{ Code=-2147483645; Tail=$breakpoint; Site="$image+0x4dcbc9d"; Mode='Ask' },
        @{ Code=-1073741819; Tail=$access; Site='jaxe.exe+0x45'; Mode='Never' },
        @{ Code=-1073741819; Tail=$breakpoint; Mode='Ask' },
        @{ Code=-2147483645; Tail="$breakpoint`n$access"; Mode='Ask' },
        @{ Code=-2147483645; Tail=$breakpoint.Replace('unhandled','first-chance'); Mode='Ask' },
        @{ Code=-2147483645; Tail=$breakpoint.Replace($image,'C:\Users\Private\bad.dll'); Mode='Ask' }
    )) {
        $never = $case.Mode -eq 'Never'
        if ($never) { Reset-Case @('No') } else { Reset-Case @('Cancel') }
        $s.CrashReports = $case.Mode
        [IO.File]::WriteAllText($log, $case.Tail)
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=$case.Code;JaxeRunLog=$log;StartTime=(Get-Date).AddSeconds(-1)}
        1..5 | ForEach-Object { Update-GameRunning }
        if ($never) { Check-Case 'YesNo' 0 0 } else { Check-Case 'YesNoCancel' 0 0 }
        if (!$lastText.Contains([IO.Path]::GetFileName($log)) -or !$lastText.Contains(('0x{0:X8}' -f $case.Code)) -or
            ($case.Site -and !$lastText.Contains($case.Site)) -or (!$case.Site -and $lastText.Contains('+0x')) -or
            $lastText.Contains($Root) -or $lastText -match 'Private|0xdead') { throw "Wrong exception details: $lastText" }
    }

    # Windows refused a file before the engine could write a line (#1016).
    function Get-WinEvent {
        $script:eventReads++
        if ($case.NoEvent) { throw 'No events were found that match the specified selection criteria.' }
        foreach ($block in @(@('other.dll','other.exe'), @('dxgi.dll','jaxe.exe'), @('older.dll','jaxe.exe'))) {
            $values = 1, "\Device\HarddiskVolume3\Private User\$($block[0])", 1, "\Device\HarddiskVolume3\Private User\$($block[1])"
            [pscustomobject]@{ Properties = @($values | ForEach-Object { [pscustomobject]@{ Value = $_ } }) }
        }
    }
    foreach ($case in @(
        @{ Code=-1058471934; Text='^Windows blocked a file.*\(dxgi\.dll\)$'; Summary='Application Control.*\(0xC0E90002\) dxgi\.dll$' },
        @{ Code=-1058471934; NoEvent=$true; Text='^Windows blocked a file.*browser control\.$'; Summary='Application Control.*\(0xC0E90002\)$' },
        @{ Code=-1058471934; NoLog=$true; Text='^Windows blocked a file.*\(dxgi\.dll\)$'; Summary='Application Control.*\(0xC0E90002\) dxgi\.dll$' },
        @{ Code=-1073741502; Summary='^Game exited unexpectedly \(0xC0000142\)$' }
    )) {
        if ($case.Text) { Reset-Case @('OK') @('') } else { Reset-Case @() @('') }
        $s.CrashReports = 'Always'
        $script:eventReads = 0
        $script:lastText = ''
        [IO.File]::WriteAllText($log, '')
        $path = if ($case.NoLog) { "$log.missing" } else { $log }
        $script:playProcess = [pscustomobject]@{HasExited=$true;ExitCode=$case.Code;JaxeRunLog=$path;StartTime=(Get-Date).AddSeconds(-1)}
        1..5 | ForEach-Object { Update-GameRunning }
        if ($case.Text) { Check-Case 'OK' 1 0 } else { Check-Case '' 1 0 }
        if (($case.Text -and $lastText -notmatch $case.Text) -or $exitSummary -notmatch $case.Summary -or
            "$lastText $exitSummary" -match 'Private|Harddisk|other\.|older' -or $withoutLogs -ne [bool]$case.NoLog -or
            $eventReads -ne [int][bool]$case.Text) {
            throw "Blocked start explained wrongly: '$lastText' / '$exitSummary' / without logs $withoutLogs / $eventReads reads"
        }
    }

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
        $script:crashSession -or $s.CrashSeen -ne [IO.File]::GetLastWriteTimeUtc($log).Ticks.ToString()) { throw 'Mixed sessions' }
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

    # Follow the exit check into the real background worker. Inspect the
    # outgoing metadata and ZIP locally, before creating an HTTP client.
    & {
        Add-Type -AssemblyName System.Windows.Forms
        $helpers = 'Send-Report','Invoke-Background','Read-ReportTail','Protect-ReportSecrets','Protect-ReportText',
            'Get-CrashContext','Select-CrashHistory','Get-CrashHeadline','New-LogBundle','Write-LauncherSettings','Copy-LocalReportLog','Add-ReportEvents','Optimize-ReportZip'
        foreach ($node in $ast.FindAll({param($n)
            $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $helpers
        }, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }
        $upload = $ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-ReportUpload'}, $true)
        $cut = $upload.Extent.Text.IndexOf('Add-Type -AssemblyName System.Net.Http')
        if ($cut -lt 0 -or $cut -ge $upload.Extent.Text.IndexOf('$client.SendAsync')) { throw 'Report transport changed' }
        $inspect = @'
        if ($zip) {
            $archive = [IO.Compression.ZipFile]::OpenRead($zip)
            try {
                $meta.files = @($archive.Entries.Name)
                $history = $archive.GetEntry('crashes.log')
                if ($history) {
                    $reader = [IO.StreamReader]::new($history.Open())
                    try { $meta.history = $reader.ReadToEnd() } finally { $reader.Dispose() }
                }
            } finally { $archive.Dispose() }
        }
        return $meta
    } finally { if ($zip) { Remove-Item -LiteralPath $zip -Force } }
}
'@
        . ([scriptblock]::Create($upload.Extent.Text.Substring(0,$cut) + $inspect))
        function Send-CrashReport { $script:metadata = Send-Report 'crash' }
        $wait = 'jaxe: host GPU not responding: the relay has waited 10 s for the card'
        $current = 'jaxe: unhandled exception current'
        $started = (Get-Date).AddMinutes(-2)
        $stamp = ([DateTimeOffset]$started).ToUnixTimeSeconds()
        $old = "unix time $($stamp - 86400), process 42`njaxe: unhandled exception yesterday`n"
        function Test-CrashMetadata($records, $expected, $stderr = $wait, [switch]$Startup, [switch]$Deferred) {
            Reset-Case
            $s.CrashReports = 'Always'
            $script:metadata = $null
            [IO.File]::WriteAllText($log,$stderr)
            [IO.File]::SetCreationTimeUtc($log,$started.ToUniversalTime())
            [IO.File]::WriteAllText($record,$records)
            if ($Startup) { Ask-CrashUpload }
            else {
                $script:playProcess = [pscustomobject]@{Id=42;HasExited=$true;StartTime=$started;ExitCode=3;JaxeRunLog=$log}
                if ($Deferred) {
                    $script:bgBusy = $true
                    Update-GameRunning
                    $script:bgBusy = $false
                    $script:crashChecks.Peek().BeforeUtc = $started.ToUniversalTime().AddMinutes(1)
                    [IO.File]::WriteAllText($game,'earlier session crash')
                    [IO.File]::SetLastWriteTimeUtc($game,$started.ToUniversalTime().AddSeconds(30))
                }
                Update-GameRunning
            }
            $signature = if ($expected -eq $current) { '60bbce28bb5d4971' } else { '' }
            if ($metadata.kind -ne 'crash' -or $metadata.summary -cne $expected -or $metadata.signature -cne $signature) {
                throw "Expected '$expected', got '$($metadata.summary)' with signature '$($metadata.signature)'"
            }
            $matching = !$Deferred -and $records.Contains("unix time $stamp, process 42")
            if ($metadata.files -notcontains (Split-Path $log -Leaf) -or $metadata.history -match 'yesterday|process 99' -or
                ($metadata.files -contains 'crashes.log') -ne $matching) { throw "Wrong bundle: $($metadata.files)" }
            if (($metadata.files -contains 'timeline-20261217-205432.txt') -ne $stderr.StartsWith('jaxe: ')) {
                throw "Wrong timeline in upload: $($metadata.files)"
            }
        }
        $abnormalExit = 'Game exited unexpectedly (0x00000003)'
        Test-CrashMetadata ($old + "unix time $stamp, process 42`n$wait") $abnormalExit
        Test-CrashMetadata $old $abnormalExit
        Test-CrashMetadata "unix time $stamp, process 42`n$current" $current -Startup
        Test-CrashMetadata "unix time $stamp, process 42`n$current`nunix time $stamp, process 42`n$wait`n$current" $abnormalExit
        Test-CrashMetadata "unix time $stamp, process 42`n$current`nunix time $stamp, process 42" ''
        Test-CrashMetadata $current ''
        Test-CrashMetadata ("unix time $stamp, process 99`n$current") $abnormalExit
        Test-CrashMetadata ("unix time $stamp, process 42`n$current") $current 'device removed diagnostic enabled'
        Test-CrashMetadata ($old + "unix time $stamp, process 42`r`n$current`r`nstack frame") $current
        Test-CrashMetadata ($old + "unix time $stamp, process 42`n$wait") $current $current
        Test-CrashMetadata ($old + "unix time $stamp, process 42`n$wait") $abnormalExit 'ordinary stderr'
        Test-CrashMetadata "unix time $stamp, process 42`n$current`nunix time $($stamp + 60), process 42`n$wait" $current -Deferred
        [IO.File]::WriteAllText($record,"unix time $stamp, process 42`n$current")
        $unknown = Get-CrashHeadline @{Path="$log.missing"}
        if ($unknown.Summary -or $unknown.Signature) { throw 'Grouped a report with no session evidence' }
        $known = Get-CrashHeadline @{Started=$started; ProcessId=42}
        if ($known.Summary -cne $current -or $known.Signature -cne '60bbce28bb5d4971') { throw 'Lost history without stderr' }
        $exit = Invoke-ReportUpload 'crash' '' $false $null 'Exit 3' $false
        if ($exit.summary -ne 'Exit 3' -or $exit.signature) { throw 'Lost explicit exit summary' }
        'PASS crash metadata for waits, stale records, process identity, current exceptions and exit summaries'

        # A launcher update can occur between Play and the startup prompt.
        # The real background worker must use the same session for all three
        # of the message, signature and ZIP, even if a newer run exists.
        Reset-Case
        $Version = '2026.12.22.2'
        $s.Profile = 'High end'
        $hw = @{Cpu='Current CPU'; Gpu='Current GPU'; VramGB=8; RamGB=32}
        $snapshot = "$Root\logs\settings-20261217-205432.txt"
        $engine = 'ab' * 32
        $header = @(
            'Example CPU | 24 threads | 62 GB RAM | AMD Radeon RX 9070 RDNA4 16 GB'
            'RX 9000  |  Series X, 1440p'
            'cpuPolicy=standard'
            "engine=C:\Example\bin\jaxe.exe sha256=$engine rxStamp= flareControl=True"
        ) -join "`n"
        $launch = 'release=2026.12.22.1 mode=play startedUtc=2026-12-22T11:08:32Z'
        [IO.File]::WriteAllText($snapshot, "$header`n$launch`nJAXE_RELEASE=<redacted>")
        [IO.File]::WriteAllText($log,$failure)
        [IO.File]::WriteAllText($record,"$old`nunix time $stamp, process 42`n$failure")
        $s.CrashReports = 'Always'
        Ask-CrashUpload
        if ($metadata.version -ne '2026.12.22.1' -or $metadata.launcher_version -ne $Version -or
            $metadata.engine_sha256 -ne $engine -or $metadata.run_mode -ne 'play' -or
            $metadata.started_utc -ne '2026-12-22T11:08:32Z' -or $metadata.profile -ne 'RX 9000' -or
            $metadata.cpu -ne 'Example CPU' -or $metadata.gpu -ne 'AMD Radeon RX 9070' -or
            $metadata.vram_gb -ne 16 -or $metadata.ram_gb -ne 62) {
            throw "Crash got upload-time metadata: $($metadata | ConvertTo-Json -Compress)"
        }
        $signature = $metadata.signature
        $script:crashSession = @{Path=$log;Started=$started;ProcessId=42}
        [IO.File]::WriteAllText($record,"$old`nunix time $stamp, process 42`n$failure`nunix time $stamp, process 43`nother process")
        $Version = '2026.12.22.3'
        $later = "$Root\logs\run-20261217-205433.log.err"
        [IO.File]::WriteAllText($later,'jaxe: unhandled exception unrelated')
        [IO.File]::SetLastWriteTimeUtc($later,[DateTime]::UtcNow.AddSeconds(5))
        [IO.File]::WriteAllText($game,'stale title crash')
        [IO.File]::SetLastWriteTimeUtc($game,$started.ToUniversalTime().AddDays(-1))
        $again = Send-Report 'crash'
        if (!$signature -or $again.signature -ne $signature -or $again.version -ne '2026.12.22.1' -or
            $again.files -notcontains (Split-Path $snapshot -Leaf) -or $again.files -match '205433|title\.crash\.log') {
            throw "Changed signature or mixed sessions after update: $($again | ConvertTo-Json -Compress)"
        }
        if ($again.history -notmatch 'host GPU failure' -or $again.history -match 'yesterday|other process') {
            throw 'The crash ZIP included history outside the run'
        }
        $selected = '2026-12-22T11:08:33.500Z  INFO jaxe_gpu::host: host device: selected high-performance adapter adapter=AMD Radeon RX 7800 XT vendor=0x1002 vram_mb=16320'
        [IO.File]::WriteAllText($log,"$selected`n" + ('x' * 410000) + "`n$failure")
        $adapter = Send-Report 'crash'
        if ($adapter.gpu -ne 'AMD Radeon RX 7800 XT' -or $adapter.vram_gb -ne 16 -or $adapter.signature -eq $signature) {
            throw 'The selected adapter did not override the launcher estimate for a long run'
        }
        [IO.File]::WriteAllText($log,$failure)
        $feedback = Send-Report 'feedback' 'Feedback only' $false
        if ($feedback.version -ne $Version -or $feedback.gpu -ne $hw.Gpu -or $feedback.profile -ne 'High end' -or
            $feedback.engine_sha256 -or $feedback.signature -or $feedback.files) { throw 'Feedback inherited crash state' }
        $other = $header.Replace($engine, ('cd' * 32))
        [IO.File]::WriteAllText($snapshot, "$other`n$launch")
        if ((Send-Report 'crash').signature -eq $signature) { throw 'Different binaries grouped together' }
        [IO.File]::WriteAllText($snapshot, "$header`nJAXE_RELEASE=<redacted>")
        $legacy = Send-Report 'crash'
        if ($legacy.version -ne 'unknown' -or $legacy.engine_sha256 -ne $engine -or $legacy.run_mode) {
            throw 'Guessed a release or mode for a legacy run'
        }
        [IO.File]::WriteAllText($snapshot, "$header`nrelease=private-token mode=play startedUtc=invalid")
        if ((Send-Report 'crash').version -ne 'unknown') { throw 'Accepted malformed launch metadata' }
        Remove-Item -LiteralPath $snapshot
        $missing = Send-Report 'crash'
        if ($missing.version -ne 'unknown' -or $missing.engine_sha256 -or $missing.profile) { throw 'Guessed missing settings' }
        $script:crashSession = $null
        'PASS launch release, hardware, profile, engine grouping, scoped upload, legacy and feedback'
    }
} finally {
    if ((Resolve-Path $Root).Path -eq $Root -and (Split-Path $Root -Leaf) -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
