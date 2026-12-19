# Exercise Tune through the launcher's settings log, without a window or a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'Invoke-Tune','Set-RadeonLighting','Test-RadeonLightingFiles','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Set-StreamPolicy','Select-PlayEngine','Start-Game','Start-Benchmark','Confirm-Rx6000Bench','Initialize-BenchmarkSave','Get-SaveSlots','Get-SaveAccount','Sync-FromGame','Sync-FromGameNow','Read-Form','Save-Settings',
    'Set-GameSettings','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-LinkedFrameGen','Get-Profile','Get-Series',
    'Get-SeriesProfile','Get-ThemeHex','Get-UltrawideSize','Remove-Star','Get-GameResolution',
    'Get-GameUltrawide','Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey',
    'Set-UploadPolicy','Set-StreamPolicy','Set-RadeonLighting','Write-LauncherSettings','Protect-ReportSecrets'
foreach ($fn in $ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $functions}, $true)) {
    . ([scriptblock]::Create($fn.Extent.Text))
}
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|TuneSteps|BenchPreset)$') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}

function Test-Ready { $true }
function Get-Process {}
function Start-Sleep {}
function Use-Engine {}
function Remove-OldMods {}
function Set-Vise {}
function Set-Sixm {}
function Set-Kerosene {}
function Get-Agility { $true }
function Initialize-Cache { $script:cacheRates += @($s.FrameRate) }
function Install-BundledSave {}
function Test-OldEngine { $false }
function Test-Rx6000Package { $false }
function Backup-LaunchSave { }
function Test-WindowsHdr { $false }
function Repair-OwnOptiScaler {}
function Set-OptiScaler { $true }
function Get-Val($control) { $control }
function Set-Val($key) { $boxes[$key] = $s[$key] }
function Show-Tier { if (!$boxes) { throw 'Tried to refresh a missing window' }; Read-Form }
function TL($key,$fallback) { $fallback }
function Show-Msg($text) { $script:messages += @($text); 'Yes' }
function Measure-RunFps($log) {
    if (!$log -or !(Test-Path -LiteralPath $log -PathType Leaf)) { throw 'Tune lost its run log' }
    $readings.Dequeue()
}
function Start-Process($FilePath,$RedirectStandardError) {
    if ($FilePath -eq 'powershell') { $script:watchers++; return }
    if ($env:JAXE_INPUT_SCRIPT -and $env:JAXE_DATA_DIR -ne $DataRoot) { throw 'Tune used the benchmark data folder' }
    if ($script:failStart) { throw 'Simulated launch failure' }
    Set-Content -LiteralPath $RedirectStandardError -Value ''
    $log = $RedirectStandardError -replace 'run-([\d-]+)\.log\.err$', 'settings-$1.txt'
    $runs.Add((Get-Content -LiteralPath $log))
    if ($env:JAXE_INPUT_SCRIPT) {
        $script:inputPath = $env:JAXE_INPUT_SCRIPT
        $steps = Get-Content -LiteralPath $inputPath
        if (@($steps -match 'press A').Count -ne 4 -or !($steps -match 'stick r')) { throw 'Incomplete input' }
    }
    [pscustomobject]@{ HasExited = $true }
}

$oldTemp = $env:TEMP
$oldEnv = @(Get-ChildItem Env:JAXE_*)
$Root = Join-Path $oldTemp ("jaxe [tune] " + [guid]::NewGuid())
$Bin = Join-Path $Root 'bin'
$Exe = Join-Path $Bin 'jaxe.exe'
$Ini = Join-Path $Root 'jaxe.ini'
$UwDir = Join-Path $Root 'ultrawide'
$DataRoot = Join-Path $Root 'data'
$TitleId = 'AABBCCDD'
$DataRoot = Join-Path $Root 'data'
$BackupRoot = Join-Path $Root 'backups'
$GameExeName = 'game.exe'
$dir = Join-Path $Root "data\$TitleId"
$hw = @{ Gen='RDNA3'; Gpu='RX 7800 XT'; VramGB=16; RamGB=32; Threads=16; IsAMD=$true }
$s = $Defaults
$s.GameDir = $Root
$s.ModMenu = 'Off'
$s.Extra = 'JAXE_DS_TRIGGERS=0;JAXE_RADEON_LIGHTING=0'  # no lighting shaders in the test folder (#122 default on 16 GB RDNA3)
$xt = @{ Text=$s.Extra }
$boxes = @{ FsrVersion='Auto'; FrameRate='30'; Resolution='1440p'; FrameGen='FSR 2x'; D_lod_scale='0.25' }
$choices = @{ D_lod_scale=@('Profile','0.25','0.5','0.75') }
$cacheRates = @()
$runs = [Collections.Generic.List[object]]::new()
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    $env:TEMP = $Root
    Read-Form
    $s.SmoothOnce = '6'
    $marker = Join-Path $Root 'logs\dred-once'
    1..3 | ForEach-Object {
        if ((Get-Launch $hw $s).Env.JAXE_D3D12_DRED -or (Test-Path -LiteralPath $marker)) { throw 'Preview spent first AMD run' }
    }
    # A previous Play enables settings sync. F10 also changed a detail value.
    Set-Content -LiteralPath "$dir\settings.ini" -Value @('frame_rate = 30','lod_scale = 0.5')
    Set-Content -LiteralPath "$dir\launcher-wrote.ini" -Value @('frame_rate=30','lod_scale=default')
    $readings = [Collections.Queue]::new(@(45,65))
    Invoke-Tune 60 | Out-Null
    if ($runs.Count -ne 2) { throw 'Expected two Tune launches' }
    if ((Test-Path -LiteralPath $marker) -or $env:JAXE_D3D12_DRED) { throw 'Tune used the first AMD capture' }
    foreach ($run in $runs) {
        if (!$inputPath -or "JAXE_INPUT_SCRIPT=$inputPath" -notin $run) { throw 'Missing Tune input script' }
        foreach ($line in 'game: frame_rate = 0','game: frame_gen = off','game: resolution = 1920x1080','JAXE_DS_TRIGGERS=0') {
            if ($line -notin $run) { throw "Missing Tune setting $line" }
        }
    }
    if ($cacheRates.Count -ne 1 -or $cacheRates[0] -ne '30') { throw 'Cache migration could save temporary settings' }
    if ('game: lod_scale = default' -notin $runs[0] -or 'game: lod_scale = default' -notin $runs[1] -or
        'game: fsr_version = 4.1' -notin $runs[0] -or 'game: fsr_version = 3.1' -notin $runs[1]) { throw 'Wrong FSR trial' }
    if ($s.FsrVersion -ne '3.1 (FSR 3)' -or $s.D_lod_scale -ne 'Profile') { throw 'Lost FSR winner' }

    foreach ($case in @(
        @{ Gen='RDNA3'; Pick='Auto'; Fps=@(45,40,65); Saved='Auto'; Last='4.1' },
        @{ Gen='RDNA3'; Pick='Auto'; Fps=@(45,52,65); Saved='3.1 (FSR 3)'; Last='3.1' },
        @{ Gen='RDNA3'; Pick='4.1 (FSR 4)'; Fps=@(45,65); Saved='4.1 (FSR 4)'; Last='4.1' },
        @{ Gen='RDNA3'; Pick='3.1 (FSR 3)'; Fps=@(45,65); Saved='3.1 (FSR 3)'; Last='3.1' },
        @{ Gen='RDNA2'; Pick='Auto'; Fps=@(45,65); Saved='Auto'; Last='4.1' }
    )) {
        $runs.Clear()
        $hw.Gen = $case.Gen
        $boxes.FsrVersion = $case.Pick
        $readings = [Collections.Queue]::new($case.Fps)
        Invoke-Tune 60 | Out-Null
        if ($runs.Count -ne $case.Fps.Count -or $s.FsrVersion -ne $case.Saved -or
            "game: fsr_version = $($case.Last)" -notin $runs[-1] -or 'game: lod_scale = 0.75' -notin $runs[-1]) {
            throw "Wrong detail step for $($case.Gen) $($case.Pick)"
        }
    }
    $hw.Gen = 'RDNA3'
    if ($s.FrameRate -ne '60' -or $s.FrameGen -ne 'FSR 2x' -or $s.D_lod_scale -ne '0.75') { throw 'Wrong result' }
    if ($env:JAXE_INPUT_SCRIPT -or (Test-Path -LiteralPath $inputPath) -or (Select-String -LiteralPath $Ini -SimpleMatch JAXE_INPUT_SCRIPT)) { throw 'Leaked Tune script' }

    $before = Get-Content -LiteralPath $Ini -Raw
    $TuneSteps = @($TuneSteps[0])
    $readings = [Collections.Queue]::new(@(0))
    Invoke-Tune 90 | Out-Null
    if ((Get-Content -LiteralPath $Ini -Raw) -ne $before -or $s.FrameRate -ne '60') { throw 'No reading changed settings' }

    $boxes.FrameRate = '75'
    $script:failStart = $true
    try { Start-Game $s $hw | Out-Null; throw 'Expected launch failure' }
    catch { if ($_.Exception.Message -ne 'Simulated launch failure') { throw } }
    finally { $script:failStart = $false }
    if (Test-Path -LiteralPath $marker) { throw 'Failed launch spent first AMD run' }
    $xt.Text += ';JAXE_D3D12_DRED=0'
    Read-Form
    Start-Game $s $hw | Out-Null
    if ((Test-Path Env:JAXE_D3D12_DRED) -or (Test-Path -LiteralPath $marker)) { throw 'Advanced DRED opt-out ignored' }
    $xt.Text = $xt.Text.Replace(';JAXE_D3D12_DRED=0','')
    Read-Form
    Start-Game $s $hw | Out-Null
    if ('JAXE_D3D12_DRED=1' -notin $runs[-1] -or !(Test-Path -LiteralPath $marker) -or
        $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL) { throw 'First AMD game must use DRED alone' }
    if ($env:JAXE_INPUT_SCRIPT -or 'game: frame_rate = 75' -notin $runs[-1]) { throw 'Play did not sync normally' }

    # Reuse the launcher process. Each Play must pass both opt-outs to the child.
    $s.MemoryManagement = 'Off'
    $s.StreamBudget = "Game's own (6236 MB)"
    foreach ($attempt in 1..3) {
        Start-Game $s $hw | Out-Null
        if ($env:JAXE_D3D12_DRED) { throw 'Repeated automatic DRED' }
        if ('JAXE_MEMORY_AUTO=0' -notin $runs[-1] -or 'JAXE_STREAM_AUTO=0' -notin $runs[-1]) {
            throw "Lost manual memory settings on Play $attempt"
        }
    }
    $s.MemoryManagement = 'Auto'
    $s.StreamBudget = 'Auto'
    Start-Game $s $hw | Out-Null
    if ('JAXE_MEMORY_AUTO=1' -notin $runs[-1] -or ($runs[-1] -match '^JAXE_STREAM_AUTO=')) {
        throw 'Prior manual settings leaked into Auto'
    }

    # Play before a timer tick must poll the previous process before it writes a new log.
    $script:gameTimer = $true
    $script:playProcess = [pscustomobject]@{HasExited=$true}
    function Update-GameRunning {
        $script:polled = @(Get-ChildItem -LiteralPath "$Root\logs" -Filter 'settings-*.txt').Count
        $script:playProcess = $null
    }
    $runCount = @(Get-ChildItem -LiteralPath "$Root\logs" -Filter 'settings-*.txt').Count
    $previous = $xt.Text
    $xt.Text += ';JAXE_TEST_TOKEN=12345;JAXE_TEST_CUSTOM=synthetic-example-only;JAXE_SHADER_REPLACE=synthetic-example-only'
    Read-Form
    Start-Game $s $hw | Out-Null
    if ($script:polled -ne $runCount -or @(Get-ChildItem -LiteralPath "$Root\logs" -Filter 'settings-*.txt').Count -ne ($runCount + 1)) {
        throw 'Play replaced an uncollected process or overwrote an existing log'
    }
    $script:gameTimer = $null
    if ($env:JAXE_TEST_TOKEN -ne '12345' -or $env:JAXE_TEST_CUSTOM -ne 'synthetic-example-only') { throw 'Redaction changed the game environment' }
    if ('JAXE_TEST_TOKEN=<redacted>' -notin $runs[-1] -or 'JAXE_TEST_CUSTOM=<redacted>' -notin $runs[-1] -or
        ($runs[-1] -match 'synthetic-example-only')) { throw 'Advanced values in launch diagnostics' }
    $xt.Text = $previous
    Read-Form

    # A one-game capture survives previews, benchmarks, Tune and failed
    # process creation. A successful launch must reset both UI and disk.
    $boxes.CrashData = 'Next game'
    $choices.CrashData = @('Off','Next game','On')
    Read-Form
    Save-Settings $s
    if ((Write-LauncherSettings $s) -match 'Next game') { throw 'Export included one-time choice' }
    if ((Get-Launch $hw $s).Env.JAXE_D3D12_DRED) { throw 'One-time capture leaked into preview or compile' }
    # Run benchmark must either stage the dedicated slot or start neither child.
    $script:watchers = 0
    $account = Get-SaveAccount
    $profile = "$Root\bench\save\$account"
    $slot = 'SARC0015~f3ad35e1a05a7da0\v29'
    $personal = "$DataRoot\$TitleId\saves\$account\$slot"
    [void][IO.Directory]::CreateDirectory($personal)
    [IO.File]::WriteAllText("$personal\0", 'personal')
    function Assert-BenchmarkStopped($case) {
        $started = $runs.Count
        $script:messages = @()
        Start-Benchmark $s $hw | Out-Null
        if ($runs.Count -ne $started -or $script:watchers -or !($script:messages -match 'SARC0015')) {
            throw "Benchmark must stop before launch and name the missing slot ($case)"
        }
    }
    Assert-BenchmarkStopped 'missing folder'
    $NoGui = $true
    try {
        try { Start-Benchmark $s $hw | Out-Null; throw 'Headless benchmark continued' }
        catch { if ($_.Exception.Message -notmatch 'SARC0015') { throw } }
    } finally { $NoGui = $false }
    [void][IO.Directory]::CreateDirectory($profile)
    Assert-BenchmarkStopped 'empty folder'
    [void][IO.Directory]::CreateDirectory("$profile\$slot")
    $writer = [IO.BinaryWriter]::new([IO.File]::Create("$profile\$slot\manifest"))
    try {
        foreach ($text in 'SARC0015','Benchmark','Save Game Data') {
            $bytes = [Text.Encoding]::UTF8.GetBytes($text)
            $writer.Write([int]$bytes.Length)
            $writer.Write($bytes)
        }
    } finally { $writer.Dispose() }
    Assert-BenchmarkStopped 'missing data'
    [IO.File]::WriteAllText("$profile\$slot\0", 'bundled')
    $locked = [IO.File]::Open("$profile\$slot\0", 'Open', 'Read', 'None')
    try { Assert-BenchmarkStopped 'failed copy' } finally { $locked.Dispose() }
    $id = $TitleId
    $TitleId = ''
    try { Assert-BenchmarkStopped 'missing title ID' } finally { $TitleId = $id }
    $beforeBench = [IO.File]::ReadAllText("$dir\settings.ini")
    $beforePicks = [IO.File]::ReadAllText("$dir\launcher-wrote.ini")
    Start-Benchmark $s $hw | Out-Null
    if ([IO.File]::ReadAllText("$dir\settings.ini") -cne $beforeBench -or
        [IO.File]::ReadAllText("$dir\launcher-wrote.ini") -cne $beforePicks -or
        ![IO.File]::Exists("$env:JAXE_DATA_DIR\$TitleId\settings.ini")) { throw 'Benchmark modified normal settings' }
    if ($script:watchers -ne 1 -or $env:JAXE_DRIVE_BENCH -ne '1' -or
        $env:JAXE_DATA_DIR -eq $DataRoot -or [IO.File]::ReadAllText("$env:JAXE_DATA_DIR\$TitleId\saves\$account\$slot\0") -ne 'bundled' -or
        [IO.File]::ReadAllText("$personal\0") -ne 'personal') { throw 'Benchmark save isolation failed' }
    $firstData = $env:JAXE_DATA_DIR
    $bench = [ordered]@{_Bench=1}
    foreach ($k in $s.Keys) { $bench[$k] = $s[$k] }
    Start-Game $bench $hw | Out-Null
    if ($env:JAXE_DATA_DIR -eq $firstData) { throw 'Benchmark reused an earlier save' }
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL -or
        $bench.CrashData -ne 'Next game' -or 'CrashData=Next game' -notin (Get-Content -LiteralPath $Ini)) { throw 'Benchmark spent one-time capture' }
    $readings = [Collections.Queue]::new(@(0))
    Invoke-Tune 90 | Out-Null
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL -or
        $s.CrashData -ne 'Next game') { throw 'Tune spent one-time capture' }
    $script:failStart = $true
    try { Start-Game $s $hw | Out-Null; throw 'Expected launch failure' }
    catch { if ($_.Exception.Message -ne 'Simulated launch failure') { throw } }
    finally { $script:failStart = $false }
    if ($s.CrashData -ne 'Next game' -or 'CrashData=Next game' -notin (Get-Content -LiteralPath $Ini)) { throw 'Failed launch consumed capture' }
    $p = Start-Game $s $hw
    if ($env:JAXE_DATA_DIR -ne $DataRoot -or $env:JAXE_DRIVE_BENCH) { throw 'Play inherited the benchmark environment' }
    if ($p.JaxeRunLog -notmatch 'run-(\d{8}-\d{6})\.log\.err$') { throw 'Game handle missing' }
    $stamp = $Matches[1]
    if ($env:JAXE_D3D12_DRED -ne '1' -or $env:JAXE_CULL_TRACE -ne "$Root\logs\cull-$stamp.bin" -or
        $env:JAXE_UPLOAD_JOURNAL -ne "$Root\logs\journal-$stamp.bin" -or $boxes.CrashData -ne 'Off' -or
        $s.CrashData -ne 'Off' -or 'CrashData=Off' -notin (Get-Content -LiteralPath $Ini)) { throw 'One-time capture failed' }
    Start-Game $s $hw | Out-Null
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL) { throw 'One-time capture persisted' }
    foreach ($mode in 'CrashData','DebugMode') {
        $boxes[$mode] = 'On'
        Read-Form
        Start-Game $s $hw | Out-Null
        if (!$env:JAXE_D3D12_DRED -or !$env:JAXE_CULL_TRACE -or !$env:JAXE_UPLOAD_JOURNAL -or $s[$mode] -ne 'On') {
            throw "Changed persistent $mode"
        }
        $boxes[$mode] = 'Off'
        Read-Form
    }

    # A missing patched core only excludes a requested menu in multiplayer.
    $script:uiReadyForMsg = $true
    $mp = @{}
    foreach ($k in $s.Keys) { $mp[$k] = $s[$k] }
    $mp.Multiplayer = 'On'
    $mp.Mods = 'On'
    foreach ($menu in 'Off','On') {
        $mp.ModMenu = $menu
        $script:messages = @()
        $p = Start-Game $mp $hw
        $warned = [bool]($script:messages -match 'VISE.*[Mm]ultiplayer')
        if ($warned -ne ($menu -eq 'On')) { throw "Missing or unexpected VISE warning for $menu" }
        if ($mp.ModMenu -ne $menu -or $mp.Multiplayer -ne 'On') { throw 'Saved multiplayer choices changed' }
    }
    $script:uiReadyForMsg = $false

    # Command-line -Tune runs before the window and Show-Tier exist.
    $boxes = $null
    $Tune = 90
    $readings = [Collections.Queue]::new(@(65,55))
    $report = Invoke-Tune $Tune
    if ($report -notmatch '65 fps' -or $s.FrameRate -ne '90') { throw 'Missing command-line result' }
    'Auto Tune checks passed'
} finally {
    $env:TEMP = $oldTemp
    Remove-Item Env:JAXE_* -ErrorAction SilentlyContinue
    foreach ($entry in $oldEnv) { Set-Item "Env:$($entry.Name)" $entry.Value }
    Remove-Item -LiteralPath $Root -Recurse -Force
}
