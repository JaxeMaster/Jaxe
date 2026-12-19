# Run with Windows PowerShell or pwsh. Only the packaging functions are loaded.
$ErrorActionPreference = 'Stop'
$source = (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'New-LogBundle','Optimize-ReportZip','Protect-ReportSecrets','Protect-ReportText','Read-ReportTail','Copy-LocalReportLog','Get-CrashHeadline',
    'Write-LauncherSettings','Export-LogFiles','Save-Logs','Invoke-Background'
$ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $functions}, $true) |
    ForEach-Object { . ([scriptblock]::Create($_.Extent.Text)) }

# Exercise the real await and error handling without contacting a relay.
& {
    $upload = $ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Invoke-ReportUpload'}, $true)
    $send = '$client.SendAsync($req)'
    if (!$upload.Extent.Text.Contains($send)) { throw 'Report transport changed' }
    . ([scriptblock]::Create($upload.Extent.Text.Replace($send, '$failedTask')))
    $ReportUrl = 'local-test'
    $s = @{}
    $socket = [IO.IOException]::new('Connection closed')
    $timeout = [TimeoutException]::new('Response deadline exceeded', $socket)
    $nested = [Threading.Tasks.TaskCanceledException]::new('Request canceled', $timeout)
    foreach ($case in @(
        @{Failure=$nested; Expected='timeout'}
        @{Failure=$timeout; Expected='timeout'}
        @{Failure=[OperationCanceledException]::new(); Expected='timeout'}
        @{Failure=$socket; Expected='offline'}
    )) {
        $failedTask = [Threading.Tasks.Task]::FromException($case.Failure)
        $result = Invoke-ReportUpload 'feedback' '' $false $null '' $false
        if ($result.Ok -or $result.Error -ne $case.Expected) { throw "Expected $($case.Expected), got $($result.Error)" }
    }
    'PASS report timeout and ordinary connection failure'
}

$Root = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
$oldTemp = $env:TEMP
$oldName = $env:USERNAME
$TitleId = $null
$choices = $null
New-Item -ItemType Directory "$Root\logs" | Out-Null
try {
    $env:TEMP = $Root
    $env:USERNAME = 'ExampleTester'
    $credentials = @(
        'JAXE_TEST_TOKEN=synthetic-secret', 'jaxe_private_key = "synthetic-secret with spaces"',
        'JAXE_REPORT_URL=https://example.invalid/synthetic-secret', 'JAXE_COOP_NAME=synthetic-secret',
        'JAXE_TEST_CUSTOM=synthetic-secret', 'TesterKey=synthetic-secret',
        'Authorization: Bearer synthetic-secret', 'clipboard jxt_synthetic-secretabcdef',
        'Advanced switches: JAXE_DS_TRIGGERS=0;JAXE_PASSWORD=synthetic-secret'
    )
    foreach ($line in $credentials) {
        if ((Protect-ReportText $line) -match 'synthetic-secret') { throw 'Private value survived text redaction' }
    }
    if ((Protect-ReportSecrets 'JAXE_API_KEY=12345') -match '12345') { throw 'Numeric key survived' }
    if ((Protect-ReportSecrets 'JAXE_MESH_COUNTS=exact') -ne 'JAXE_MESH_COUNTS=exact') { throw 'Diagnostic switch lost' }
    $legacy = "$Root\legacy.txt"
    [IO.File]::WriteAllText($legacy, ('a' * 65530) + "`nJAXE_TEST_TOKEN=" + ('synthetic-secret' * 2000) + "`njaxe: host abort")
    $memory = [IO.MemoryStream]::new()
    try {
        Copy-LocalReportLog $legacy $memory
        $local = [Text.Encoding]::UTF8.GetString($memory.ToArray())
    } finally { $memory.Dispose() }
    foreach ($redacted in $local, (Read-ReportTail $legacy 30000)) {
        if ($redacted -match 'synthetic-secret' -or $redacted -notlike '*<redacted>*jaxe: host abort') { throw 'Split assignment leaked or lost evidence' }
    }
    [IO.File]::WriteAllText($legacy, (("JAXE_TEST_TOKEN=" + ('synthetic-secret' * 2000) + "`n") * 20) + 'jaxe: host abort')
    $redacted = Read-ReportTail $legacy 30000
    if ($redacted -match 'synthetic-secret' -or $redacted -notlike '*jaxe: host abort') { throw 'Dense redaction lost the crash' }
    $path = "$Root\logs\run-test.log.err"
    $tail = " device removed ExampleTester 192.0.2.1 $env:COMPUTERNAME"
    [IO.File]::WriteAllText($path, $tail, [Text.Encoding]::Unicode)
    $small = Read-ReportTail $path 30000
    if ($small -notlike '*device removed user <ip> pc*') { throw 'UTF-16 or redaction failed' }
    $stream = [IO.File]::Create($path)
    try {
        $block = [Text.Encoding]::ASCII.GetBytes(('x' * 65530) + 'EXAMPLETESTER' + ('y' * 65529))
        for ($i = 0; $i -lt 576; $i++) { $stream.Write($block, 0, $block.Length) }
        $bytes = [Text.Encoding]::UTF8.GetBytes("`n" + $tail)
        $stream.Write($bytes, 0, $bytes.Length)
    } finally { $stream.Dispose() }
    if ((Get-CrashHeadline).Summary -notlike 'device removed user <ip> pc*') { throw 'Headline failed' }
    # Unsupported zip entries cause the relay to reject the whole report.
    [IO.File]::WriteAllText("$Root\logs\extra.json", '{}')
    [IO.File]::WriteAllText("$Root\logs\run-[copy].log", 'extra')
    foreach ($cap in 0,400000,120000,30000) {
        $zip = New-LogBundle $cap
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($name in 'extra.json','run-[copy].log') {
                if ([bool]$archive.GetEntry($name) -ne ($cap -eq 0)) { throw "Wrong bundle for $name at cap $cap" }
            }
            $entry = $archive.GetEntry('run-test.log.err')
            $reader = [IO.StreamReader]::new($entry.Open())
            try {
                if ($cap) {
                    if ($entry.Length -gt $cap + 64) { throw 'Oversized tail' }
                    $text = $reader.ReadToEnd()
                    if ($text -match 'ExampleTester' -or $text -notlike '*device removed user <ip> pc') { throw 'Remote redaction failed' }
                } else {
                    $expected = ('x' * 65530) + 'user' + ('y' * 65529)
                    $buf = [char[]]::new($expected.Length)
                    for ($i = 0; $i -lt 576; $i++) {
                        if ($reader.ReadBlock($buf,0,$buf.Length) -ne $buf.Length -or [string]::new($buf) -cne $expected) { throw "Local block $i changed" }
                    }
                    if ($reader.ReadToEnd() -cne ("`n" + $tail.Replace('ExampleTester','user'))) { throw 'Local end changed' }
                }
            } finally { $reader.Dispose() }
        } finally { $archive.Dispose() }
        Write-Output "PASS cap $cap"
    }
    # Compare against an independent level-9 encode on Windows builds that
    # support it. A missing or older tar.exe must leave the .NET ZIP usable.
    $probe = Join-Path $Root 'compression test.zip'
    $archive = [IO.Compression.ZipFile]::Open($probe, 'Create')
    try {
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $source, 'sample.log', 'NoCompression')
    } finally { $archive.Dispose() }
    $expectedZip = Join-Path $Root 'level9.zip'
    $tar = Join-Path ([Environment]::SystemDirectory) 'tar.exe'
    $supported = $false
    if ([IO.File]::Exists($tar)) {
        & $tar --format zip --options 'zip:compression=deflate,zip:compression-level=9' -cf $expectedZip "@$probe" 2>$null
        $supported = $LASTEXITCODE -eq 0
    }
    Optimize-ReportZip $probe
    if ($supported -and (Get-Item -LiteralPath $probe).Length -ne (Get-Item -LiteralPath $expectedZip).Length) {
        throw 'Did not select the level-9 ZIP'
    }
    $archive = [IO.Compression.ZipFile]::OpenRead($probe)
    try {
        $stream = $archive.GetEntry('sample.log').Open()
        try {
            if ((Get-FileHash -InputStream $stream).Hash -ne (Get-FileHash -LiteralPath $source).Hash) { throw 'Recompressed log changed' }
        } finally { $stream.Dispose() }
    } finally { $archive.Dispose() }
    if (Get-ChildItem -LiteralPath $Root -File | Where-Object Name -Like 'compression test.zip.*.zip') { throw 'Left a temporary ZIP' }
    "PASS lossless ZIP optimization (Windows DEFLATE 9 available: $supported)"

    # Keep the full ZIP intact and make a smaller selection for chat. A
    # random capture tests the actual compressed threshold on both hosts.
    $stamp = '20261218-154300'
    $desktop = "$Root\desktop"
    $DataRoot = "$Root\data"
    $TitleId = 'TEST'
    New-Item -ItemType Directory $desktop,"$Root\logs\launcher","$DataRoot\TEST\temp" | Out-Null
    $choices = @{Profile='test';CrashReports='test'}
    $s = @{Profile='RX 6000';CrashReports='Always';TesterKey='secret'}
    $run = "$Root\logs\run-$stamp.log.err"
    $end = "jaxe: host GPU failure: device removed ExampleTester 192.0.2.1 $env:COMPUTERNAME"
    [IO.File]::WriteAllText($run,('a' * 2MB) + "`n$end")
    $older = "$Root\logs\run-20261218-154200.log.err"
    [IO.File]::WriteAllText($older,'previous run')
    [IO.File]::SetLastWriteTimeUtc($older,[IO.File]::GetLastWriteTimeUtc($run))
    [IO.File]::WriteAllLines("$Root\logs\settings-$stamp.txt", [string[]](@('engine=example','JAXE_MEMORY_AUTO=1') + $credentials))
    [IO.File]::WriteAllText("$Root\logs\launcher\crash-prompt.log",'detected: fatal log')
    [IO.File]::WriteAllText("$DataRoot\TEST\temp\app.crash.log",'title crash')
    [IO.File]::WriteAllText("$DataRoot\TEST\crashes.log",'engine crash')
    $simple = Export-LogFiles $desktop
    if (!$simple.Full -or $simple.Share) { throw 'Small report should need one ZIP' }
    $archive = [IO.Compression.ZipFile]::OpenRead($simple.Full)
    try {
        $reader = [IO.StreamReader]::new($archive.GetEntry('current.jaxe.ini').Open())
        try { if ($reader.ReadToEnd().Trim() -ne 'Profile=RX 6000') { throw 'Unsafe current settings' } }
        finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
    Write-LauncherSettings $s "$Root\logs\launcher\launcher-$stamp.jaxe.ini"
    # A small desktop export has no sharing ZIP to fall back on. Six newer
    # files must not crowd the last run or its matching settings out of it.
    [IO.File]::WriteAllText("$Root\logs\run-$stamp.log", 'game output')
    $noise = @(foreach ($n in 1..6) {
        $extra = "$Root\logs\perf-$n.log"
        [IO.File]::WriteAllText($extra, 'performance data')
        [IO.File]::SetLastWriteTimeUtc($extra, [DateTime]::UtcNow.AddMinutes(1))
        $extra
    })
    $crowded = Export-LogFiles $desktop
    if ($crowded.Share) { throw 'Unexpected sharing ZIP for small report' }
    $archive = [IO.Compression.ZipFile]::OpenRead($crowded.Full)
    try {
        $expected = "run-$stamp.log.err","run-$stamp.log","settings-$stamp.txt","launcher-$stamp.jaxe.ini"
        foreach ($name in $expected + (Get-Item -LiteralPath $noise).Name) {
            if (@($archive.Entries | Where-Object FullName -eq $name).Count -ne 1) { throw "Expected one copy of $name in crowded report" }
        }
        if ($archive.GetEntry('current.jaxe.ini')) { throw 'Current settings replaced the session snapshot' }
    } finally { $archive.Dispose() }
    Remove-Item -LiteralPath $noise
    $capture = [byte[]]::new(9MB)
    [Random]::new(7).NextBytes($capture)
    [IO.File]::WriteAllBytes("$Root\logs\journal-$stamp.bin",$capture)
    $large = Export-LogFiles $desktop
    if ($large.FullBytes -le 8MB -or !$large.Share -or $large.ShareBytes -gt 8MB) { throw 'Missing compact ZIP' }
    $archive = [IO.Compression.ZipFile]::OpenRead($large.Full)
    try {
        foreach ($name in $expected) {
            if (@($archive.Entries | Where-Object FullName -eq $name).Count -ne 1) { throw "Expected one copy of $name in full report" }
        }
        $stream = $archive.GetEntry("journal-$stamp.bin").Open()
        $hash = [Security.Cryptography.SHA256]::Create()
        try {
            if ([BitConverter]::ToString($hash.ComputeHash($stream)) -ne [BitConverter]::ToString($hash.ComputeHash($capture))) {
                throw 'Full capture changed'
            }
        } finally { $stream.Dispose(); $hash.Dispose() }
        if ($archive.GetEntry("run-$stamp.log.err").Length -lt 2MB) { throw 'Full log truncated' }
    } finally { $archive.Dispose() }
    $archive = [IO.Compression.ZipFile]::OpenRead($large.Share)
    try {
        foreach ($name in "run-$stamp.log.err","launcher-$stamp.jaxe.ini","settings-$stamp.txt",'app.crash.log','crashes.log','crash-prompt.log') {
            if (!$archive.GetEntry($name)) { throw "Missing $name in compact ZIP" }
        }
        if ($archive.Entries.Name -match '\.bin$|\.json$|run-test') { throw 'Unexpected compact file' }
        $reader = [IO.StreamReader]::new($archive.GetEntry("run-$stamp.log.err").Open())
        try {
            $text = $reader.ReadToEnd()
            if ($text.Length -gt 1MB + 64 -or $text -notlike '*earlier text left out*device removed user <ip> pc') {
                throw 'Missing or unredacted crash detail'
            }
        } finally { $reader.Dispose() }
    } finally { $archive.Dispose() }
    $relay = New-LogBundle 400000
    $archive = [IO.Compression.ZipFile]::OpenRead($relay)
    try {
        if ($archive.Entries.Name -match 'launcher-|crash-prompt|\.bin$|\.json$') { throw 'Desktop-only files in relay' }
    } finally { $archive.Dispose() }
    foreach ($zip in $simple.Full,$crowded.Full,$large.Full,$large.Share,$relay) {
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            $reader = [IO.StreamReader]::new($archive.GetEntry("settings-$stamp.txt").Open())
            try { $text = $reader.ReadToEnd() } finally { $reader.Dispose() }
            if ($text -match 'synthetic-secret' -or $text -notmatch 'JAXE_MEMORY_AUTO=1' -or $text -notmatch '<redacted>') {
                throw 'Private value or missing diagnostic in bundled settings'
            }
        } finally { $archive.Dispose() }
    }
    # Exercise the actual worker. Only UI functions and Explorer are fakes.
    Add-Type -AssemblyName System.Windows.Forms
    function Set-UiBusy($on) { $script:busy = $on }
    function Update-UiNow {}
    function Show-Msg($text) { $script:message = $text }
    function Start-Process($file, $argument) { $script:opened = $argument }
    Save-Logs $desktop
    if ($busy -or $script:bgBusy -or $opened -notlike '*jaxe-share-*.zip*' -or $message -notlike '*jaxe-share-*jaxe-logs-*') {
        throw "Export worker or desktop selection failed: $message"
    }
    # After an immediate relaunch, report only the earlier run, even if a
    # later game has written new title records or a different crash headline.
    $priorStamp = '20261218-154200'
    $session = [pscustomobject]@{ Path=$older; BeforeUtc=[datetime]::UtcNow.AddMinutes(-1); Started=(Get-Date).AddMinutes(-4) }
    [IO.File]::WriteAllText($older,"jaxe: unhandled exception earlier JAXE_TOKEN=synthetic-secret")
    [IO.File]::WriteAllText("$Root\logs\settings-$priorStamp.txt",'JAXE_DS_TRIGGERS=0')
    [IO.File]::SetLastWriteTimeUtc($older,$session.BeforeUtc.AddSeconds(-10))
    $headline = Get-CrashHeadline $session
    if ($headline.Summary -notlike '*exception earlier*' -or $headline.Summary -match 'synthetic-secret') { throw 'Wrong deferred summary' }
    foreach ($zip in (New-LogBundle -Session $session),(New-LogBundle -Compact -Session $session),(New-LogBundle 30000 -Session $session)) {
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            if (!$archive.GetEntry("run-$priorStamp.log.err") -or !$archive.GetEntry("settings-$priorStamp.txt") -or
                ($archive.Entries.Name -match "$stamp|app\.crash\.log|crashes\.log|current\.jaxe\.ini")) { throw 'Mixed deferred log bundles' }
        } finally { $archive.Dispose() }
    }
    # One crash can have a different timestamp and queue depth on every run.
    # The driver error and pipeline are often well past the summary cut.
    $Version = '2026.12.18.9'
    $hw = @{Gpu='RX 6700 XT'}
    function Get-TestSignature($n, $reason, $shader) {
        $trace = "2026-12-18T01:53:$n.001Z ERROR jaxe_gpu::host: host GPU device removed after $n submissions"
        $failure = "jaxe: host GPU failure: host GPU device removed after $n submissions sent ahead of $n lists; "
        $context = 'stopped at command 0 of 24 (op 46), its pipelines {"[compute ' + $shader + ']"}'
        [IO.File]::WriteAllText($run, "$trace`n$failure" + ('x' * 400) + " $context; device removed: GPU error ($reason)")
        $head = Get-CrashHeadline
        if ($head.Summary -notlike 'jaxe: host GPU failure:*' -or $head.Summary.Length -gt 300) { throw 'Wrong headline' }
        $head.Signature
    }
    $signature = Get-TestSignature 12 '0x887A0006' 'e30970f1727063fd'
    if ($signature -ne (Get-TestSignature 18 '0x887A0006' 'e30970f1727063fd') -or
        $signature -eq (Get-TestSignature 18 '0x887A0007' 'e30970f1727063fd') -or
        $signature -eq (Get-TestSignature 18 '0x887A0006' 'a1f6cdf8874960a9')) { throw 'Crash grouping failed' }
    'PASS small and large desktop ZIPs, binary fidelity, sharing, worker and relay isolation'
} finally {
    $env:USERNAME = $oldName
    $env:TEMP = $oldTemp
    if ((Resolve-Path $Root).Path -eq $Root -and (Split-Path $Root -Leaf) -match '^[0-9a-f-]{36}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
