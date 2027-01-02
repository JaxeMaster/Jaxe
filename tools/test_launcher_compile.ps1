# Use a small child process in place of the compiler, with no game or network access.
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Get-DriverEngine','Initialize-DriverEngine','Sync-RadvRuntimeFile','Get-Sha256',
        'Start-Compile','Get-LaunchDiagnosis','Read-CrashRunTail','New-LogBundle','Protect-ReportSecrets','Protect-ReportText',
        'Read-ReportTail','Copy-LocalReportLog','Add-ReportEvents','Optimize-ReportZip','Write-LauncherSettings'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

Add-Type -AssemblyName System.Windows.Forms
function Use-Engine {}
function TL($key,$fallback) { $fallback }
function Get-Process { $script:processes }
function Initialize-Cache {}
function Get-Launch { @{ Env=@{} } }
function Show-Msg($text) { $script:message = $text }
function Set-UiBusy($on) { $script:busy = $on }
function Start-Process($FilePath,$WorkingDirectory,$ArgumentList,$WindowStyle,
                       $RedirectStandardOutput,$RedirectStandardError,[switch]$PassThru) {
    if ($script:startError) {
        $script:attempts++
        throw [ComponentModel.Win32Exception]::new($script:startError)
    }
    if ($ArgumentList -ne 'precompile' -or !$PassThru) { throw 'Unexpected command' }
    $redirect = @{}
    if ($RedirectStandardOutput) { $redirect.RedirectStandardOutput = $RedirectStandardOutput }
    if ($RedirectStandardError) { $redirect.RedirectStandardError = $RedirectStandardError }
    Microsoft.PowerShell.Management\Start-Process -FilePath $FilePath -WorkingDirectory $WorkingDirectory -WindowStyle Hidden -PassThru @redirect -ArgumentList "-NoProfile -File child.ps1 $exitCode"
}

$Root = Join-Path $env:TEMP ('jaxe-precompile-test-' + [guid]::NewGuid().ToString('N'))
$Exe = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
$old = @(Get-ChildItem Env:JAXE_*)
$s = @{}
$script:uiBusy = $true
$script:uiBusySub = @{Text=''}
$TitleId = $null
$oldTemp = $env:TEMP
[void][IO.Directory]::CreateDirectory($Root)
try {
    $env:TEMP = $Root
    [IO.File]::WriteAllLines("$Root\child.ps1", [string[]]@(
        '[Console]::WriteLine("precompile: job 2/4")',
        '[Console]::Error.WriteLine("diagnostic for attempt $($args[0])")',
        '[Console]::Error.WriteLine("JAXE_TEST_TOKEN=synthetic-secret")',
        'if ($args[0] -eq 1) { [Console]::Error.WriteLine("Error: no replacement shaders: none of these folders exists: missing") }',
        'if ($args[0] -eq 2) { [Console]::Error.WriteLine("Error: precompile stalled during Compiling pipelines (60620 / 60621  99%) after 60s without progress") }',
        'if ($args[0] -eq 4) { [Console]::Error.WriteLine("Error: precompile incomplete after 7 driver or memory failures") }',
        'exit ([int]$args[0])'
    ))
    $engine = $Exe
    $Exe = Join-Path $Root 'missing.exe'
    Start-Compile
    if ($message -notmatch 'missing') { throw 'No message for missing executable' }
    $script:barPid = 21
    $script:processes = @([pscustomobject]@{Id=21},[pscustomobject]@{Id=22})
    Start-Compile
    if ($message -notmatch 'Close the game') { throw 'Real game should still block the compiler' }
    $script:processes = $script:processes[0]
    $ExeMain = $Exe
    [IO.File]::WriteAllText($Exe, 'current')
    [IO.File]::WriteAllText("$Exe.new", 'pending')
    Start-Compile
    if ($message -notmatch 'GPU check' -or [IO.File]::ReadAllText($Exe) -ne 'current' -or
        ![IO.File]::Exists("$Exe.new")) { throw 'Tried to replace the running probe executable' }
    # Simulate cancelling Windows' prompt on a downloaded engine. Do not execute the fixture.
    $Exe = "$Root\marked.exe"
    [IO.File]::WriteAllText($Exe, 'fixture')
    Set-Content -LiteralPath $Exe -Stream Zone.Identifier -Value 'ZoneId=3' -Encoding ascii -NoNewline
    $script:attempts = 0
    $script:startError = 1223
    Start-Compile
    if ($script:attempts -ne 1 -or $message -notmatch 'Shader compilation was canceled' -or
        $script:busy -or $script:bgBusy -or $script:compilePid -or
        (Get-Content -LiteralPath $Exe -Stream Zone.Identifier -Raw) -ne 'ZoneId=3') {
        throw "Windows cancellation was not handled safely - $message"
    }
    $script:startError = 5
    Start-Compile
    if ($script:attempts -ne 2 -or $message -notmatch 'Could not start the shader compiler') {
        throw 'An access error was mistaken for a canceled prompt'
    }
    $script:startError = 0
    'PASS cancellation preserves the marker and access errors stay distinct'
    $Exe = $engine
    $exitCode = 0
    Start-Compile
    if ($message -notmatch 'Shaders compiled|Shader cache prepared') { throw "Probe blocked compilation - $message" }
    $script:barPid = $null
    $script:processes = $null
    $exitCode = 2
    Start-Compile
    if ($message -notmatch '60 seconds' -or $message -notmatch 'Compile Shaders' -or
        $message -notmatch 'Save Logs' -or $script:busy -or $script:bgBusy) { throw "No stall recovery prompt - $message" }
    if (Get-LaunchDiagnosis 'unrelated precompile stalled during a previous run') { throw 'Unrelated stall text matched' }
    $exitCode = 4
    Start-Compile
    if ($message -notmatch 'Driver or memory failures \(7\)' -or $message -notmatch 'Compile Shaders' -or
        $message -notmatch 'Save Logs' -or $script:busy -or $script:bgBusy) { throw "No compiler recovery prompt - $message" }
    foreach ($line in @(
        'Error: precompile incomplete after 0 driver or memory failures',
        'Error: precompile incomplete after 7 driver or memory failures in an old log',
        'previous Error: precompile incomplete after 7 driver or memory failures'
    )) {
        if (Get-LaunchDiagnosis $line) { throw "Unrelated compiler text matched - $line" }
    }
    $Version = '2026.12.18.17'
    $expectedHash = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256).Hash
    foreach ($exitCode in 3, 0, 1) {
        Start-Compile
        if ($script:busy -or $script:bgBusy) { throw 'Busy state stuck' }
        $expected = @{3='Nothing to (compile|prepare)';0='Shaders compiled|Shader cache prepared';1='error \(code 1\)'}
        if ($script:message -notmatch $expected[$exitCode]) { throw "Wrong outcome for $exitCode - $message" }
    }
    if ($message -notmatch 'shader-replace') { throw 'Missing setup diagnosis for compiler' }
    # A launcher update between Compile and Save Logs must not relabel an old failure.
    $Version = '2026.12.18.18'
    # Ordinary gameplay logs cannot push the failed compile out of the manual export.
    [void][IO.Directory]::CreateDirectory("$Root\logs")
    foreach ($i in 1..8) { [IO.File]::WriteAllText("$Root\logs\other-$i.log", "ordinary") }
    foreach ($compact in $false,$true) {
        $path = New-LogBundle -Compact:$compact
        if (!$path) { throw 'Missing ZIP' }
        $zip = [IO.Compression.ZipFile]::OpenRead($path)
        try {
            $entries = @($zip.Entries | Where-Object Name -like 'precompile-*')
            if ($entries.Count -ne 3) { throw "Expected stdout, stderr and exit code, got $($entries.Count)" }
            $lines = foreach ($entry in $entries) {
                $reader = [IO.StreamReader]::new($entry.Open())
                try { $reader.ReadToEnd() } finally { $reader.Dispose() }
            }
            $text = $lines -join ' '
            if ($text -notmatch 'job 2/4' -or $text -notmatch 'diagnostic for attempt 1' -or
                $text -notmatch 'exit_code=1' -or $text -match 'attempt [03]|synthetic-secret') { throw 'Mismatched or unredacted compile output' }
            if (!$text.Contains('launcher_version=2026.12.18.17') -or !$text.Contains("engine_sha256=$expectedHash") -or
                $text -notmatch 'started_utc=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d+Z' -or $text.Contains($Exe)) {
                throw 'Missing or incorrect build identity or timestamp in the compile record'
            }
        } finally { $zip.Dispose() }
    }
    $game = Join-Path $Root 'logs\run-20261217-123456.log.err'
    [IO.File]::WriteAllText($game, 'game')
    foreach ($path in (New-LogBundle -TailChars 4096),(New-LogBundle -Session @{Path=$game})) {
        $zip = [IO.Compression.ZipFile]::OpenRead($path)
        try {
            if ($zip.Entries.Name -match '^precompile-') { throw 'Unrelated compiler logs in game report' }
        } finally { $zip.Dispose() }
    }
    # Metadata failures must never block the compile or copy arbitrary text from version.txt.
    function Get-FileHash { throw 'Read denied' }
    $Version = 'untrusted-version-text'
    $exitCode = 0
    Start-Compile
    $result = Get-ChildItem -LiteralPath "$Root\logs\compile" -Filter '*.txt' | Sort-Object Name -Descending | Select-Object -First 1
    $status = [IO.File]::ReadAllText($result.FullName)
    if (!$status.Contains('exit_code=0') -or !$status.Contains('engine_sha256=unknown') -or
        !$status.Contains('launcher_version=unknown') -or $status.Contains($Version)) { throw 'Invalid metadata fallback' }
    'PASS missing engine, precompile success, empty list, failure, local exports, build identity and game report isolation'
} finally {
    $env:TEMP = $oldTemp
    Remove-Item Env:JAXE_* -ErrorAction SilentlyContinue
    foreach ($e in $old) { Set-Item "Env:$($e.Name)" $e.Value }
    if ((Split-Path $Root -Parent) -eq $oldTemp -and (Split-Path $Root -Leaf) -like 'jaxe-precompile-test-*') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
