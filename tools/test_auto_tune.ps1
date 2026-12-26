# Exercise Tune through the launcher's settings log, without a window or a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'Invoke-Tune','Wait-TuneStep','Set-RadeonLighting','Test-RadeonLightingFiles','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Set-StreamPolicy','Select-PlayEngine','Start-Game','Start-Benchmark','Confirm-Rx6000Bench','Initialize-BenchmarkSave','Get-SaveSlots','Get-SaveAccount','Sync-FromGame','Sync-FromGameNow','Read-Form','Save-Settings',
    'Set-GameSettings','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-LinkedFrameGen','Get-Profile','Get-ProfileDisplay','Get-Series',
    'Get-SeriesProfile','Get-ThemeHex','Get-UltrawideSize','Remove-Star','Get-GameResolution',
    'Get-GameUltrawide','Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey',
    'Set-UploadPolicy','Set-StreamPolicy','Set-RadeonLighting','Write-LauncherSettings','Protect-ReportSecrets','Set-StoryQuicksave','Read-ViseMenuProfile'
$functions += 'Get-FlickerPlan','Set-FlickerPlan','Get-ViseInfo','Get-ViseMenuKey','Get-Sha256','Write-PlayHistory'
$functions += 'Get-PlayRecovery','Complete-PlayRecovery','Save-PlayRecovery'
$functions += 'Get-CrashContext','Protect-ReportText'
$functions += 'Get-RecipeId','Get-RecipeKeys','Save-PlayRecipe','Restore-PlayRecipe','Get-LaunchPreview',
    'Get-SaveIdentities','Get-ActiveIdentity','Set-SaveIdentity','Get-IdentityList','New-SaveIdentity','Copy-IdentityFolder','Write-ProfileRecord'
$functions += 'Set-Vise','Initialize-ViseMenuKey','Test-ViseLoader','Remove-ViseLoaders'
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
function Get-Vise { $script:viseAvailable }
function Set-Sixm {}
function Set-Addons {}
function Set-Kerosene($on) { $on -and $script:keroseneAvailable }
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
function Start-Process($FilePath,$RedirectStandardError,$ArgumentList) {
    if ($FilePath -eq 'powershell') { $script:watchers++; return }
    $script:lastArguments = $ArgumentList
    $script:lastStartupProfile = $env:JAXE_STARTUP_PROFILE
    if ($env:JAXE_INPUT_SCRIPT -and $env:JAXE_DATA_DIR -ne $DataRoot) { throw 'Tune used the benchmark data folder' }
    if (($env:JAXE_INPUT_SCRIPT -or $env:JAXE_DRIVE_BENCH) -and $env:JAXE_QUICKSAVE) { throw 'Automated run enabled story hotkeys' }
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
$ViseDir = Join-Path $Root 'vise'
$ViseNeed = @('xinput1_4.dll', 'vise_core.dll', 'plugins\vise-menu.asi')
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
$s.UpscaleQuality = 'Quality'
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
    [void][IO.Directory]::CreateDirectory("$Root\mods")
    [IO.File]::WriteAllText("$Root\mods\quicksave.dll", 'fixture')
    [IO.File]::WriteAllText("$Root\version.txt", '2026.12.22.1')
    Read-Form
    $s.SmoothOnce = '6'
    $marker = Join-Path $Root 'logs\dred-once'
    1..3 | ForEach-Object {
        if ((Get-Launch $hw $s).Env.JAXE_D3D12_DRED -or (Test-Path -LiteralPath $marker)) { throw 'Preview spent first AMD run' }
    }
    # A previous Play enables settings sync. F10 also changed a detail value.
    Set-Content -LiteralPath "$dir\settings.ini" -Value @('frame_rate = 30','lod_scale = 0.5')
    Set-Content -LiteralPath "$dir\launcher-wrote.ini" -Value @('frame_rate=30','lod_scale=default')
    $previewGame = [ordered]@{lod_scale='default'}
    $beforePick = $s.D_lod_scale
    $beforeWrite = [IO.File]::ReadAllText("$dir\launcher-wrote.ini")
    Set-GameSettings $previewGame -PreviewOnly
    if ($previewGame.lod_scale -ne '0.5' -or $beforePick -ne $s.D_lod_scale -or
        [IO.File]::ReadAllText("$dir\launcher-wrote.ini") -cne $beforeWrite) { throw 'Preview lost F10 change or rewrote settings' }
    $readings = [Collections.Queue]::new(@(45,65))
    Invoke-Tune 60 | Out-Null
    if ($runs.Count -ne 2) { throw 'Expected two Tune launches' }
    if ((Test-Path -LiteralPath $marker) -or $env:JAXE_D3D12_DRED) { throw 'Tune used the first AMD capture' }
    foreach ($run in $runs) {
        if (!($run -match '^release=2026\.12\.22\.1 mode=tune startedUtc=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$')) {
            throw 'Tune did not record its launch release, mode and UTC time'
        }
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

    $runs.Clear()
    $s.UpscaleQuality='Native'
    $boxes.FsrVersion='4.1 (FSR 4)'
    $readings = [Collections.Queue]::new(@(45,65))
    Invoke-Tune 60 | Out-Null
    if ($runs.Count -ne 2 -or 'game: upscaler_mode = native' -notin $runs[0] -or
        'game: upscaler_mode = quality' -notin $runs[1] -or 'game: lod_scale = default' -notin $runs[1] -or
        $s.UpscaleQuality -ne 'Quality') { throw 'Tune cut detail before trying Quality' }
    $s.UpscaleQuality='Profile'
    # Low detail already has 0.75 LOD, half grass and medium shadows/reflections.
    $runs.Clear()
    $hw.Gen='RDNA2'; $hw.VramGB=8
    $boxes.FsrVersion='Auto'
    $readings = [Collections.Queue]::new(@(25,27,29,25,24,22))
    Invoke-Tune 60 | Out-Null
    if ($runs.Count -ne 3 -or 'game: upscaler_mode = quality' -notin $runs[0] -or
        'game: small_cull_threshold = 2' -notin $runs[1] -or 'game: small_cull_threshold = 4' -notin $runs[2] -or
        $s.UpscaleQuality -ne 'Quality' -or $s.D_small_cull_threshold -ne '4') { throw "Low tier tested $($runs.Count) steps or lost the best quality" }
    $hw.Gen='RDNA3'; $hw.VramGB=16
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
    $history = "$Root\logs\launcher\play-history.csv"
    $failed = @(Import-Csv -LiteralPath $history)
    if ($failed.Count -ne 1 -or $failed[0].State -ne 'failed') { throw 'Lost failed launch or recorded a Tune step' }
    $xt.Text += ';JAXE_D3D12_DRED=0;JAXE_FRAME_TRACE=1;JAXE_RELEASE=2026.01.01.1'
    Read-Form
    $launched = Start-Game $s $hw
    [IO.File]::WriteAllText("$Root\version.txt", '2026.12.22.2')
    $reported = Get-CrashContext @{Path=$launched.JaxeRunLog}
    if ($reported.Version -ne '2026.12.22.1' -or $reported.Mode -ne 'play' -or $reported.Profile -ne 'RX 7000' -or
        $env:JAXE_RELEASE -ne '2026.01.01.1' -or 'JAXE_RELEASE=<redacted>' -notin $runs[-1]) {
        throw 'Play report used an override or the updated release, or lost its resolved profile'
    }
    $xt.Text = $xt.Text.Replace(';JAXE_RELEASE=2026.01.01.1','')
    'PASS Play report survives a package update and ignores Advanced release overrides'
    if ((Test-Path Env:JAXE_D3D12_DRED) -or (Test-Path -LiteralPath $marker)) { throw 'Advanced DRED opt-out ignored' }
    if ($env:JAXE_FRAME_TRACE -ne '1') { throw 'Advanced trace switch did not reach Play' }
    $xt.Text = $xt.Text.Replace(';JAXE_FRAME_TRACE=1',';JAXE_FRAME_TRACE=0')
    Read-Form
    Start-Game $s $hw | Out-Null
    if ($env:JAXE_FRAME_TRACE -ne '0') { throw 'Play lost the explicit frame trace opt-out' }
    $xt.Text = $xt.Text.Replace(';JAXE_D3D12_DRED=0;JAXE_FRAME_TRACE=0','')
    Read-Form
    Start-Game $s $hw | Out-Null
    if ('JAXE_D3D12_DRED=1' -notin $runs[-1] -or !(Test-Path -LiteralPath $marker) -or
        $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL) { throw 'First AMD game must use DRED alone' }
    if ($env:JAXE_QUICKSAVE -ne '1') { throw 'Normal Play did not enable story hotkeys' }
    if (Test-Path Env:JAXE_FRAME_TRACE) { throw 'Play did not restore automatic capture after removing the override' }
    $played = @(Import-Csv -LiteralPath $history)
    if ($played.Count -ne 4 -or $played[0].State -ne 'started' -or $played[0].FrameRate -ne '75') { throw 'Play history missed resolved settings' }
    if ((Get-Content -LiteralPath $history -Raw) -match 'JAXE_|[\\/]') { throw 'Unexpected path or override in Play history' }
    if ($env:JAXE_INPUT_SCRIPT -or 'game: frame_rate = 75' -notin $runs[-1]) { throw 'Play did not sync normally' }
    if ($script:lastStartupProfile -ne "$Root\bench\save" -or $script:lastArguments[-1] -ne '-skipToIIS') {
        throw 'Skip did not request both startup movies and the read-only profile'
    }
    $boxes.Intro = 'Play'
    Read-Form
    Start-Game $s $hw | Out-Null
    if ($script:lastStartupProfile -or '-skipToIIS' -in $script:lastArguments) { throw 'Play inherited Skip' }
    $boxes.Intro = 'Skip'
    Read-Form
    'PASS Startup screens keeps Intro=Skip and clears both options on Play'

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
    $partial = Join-Path (Split-Path "$profile\$slot") 'v30'
    [void][IO.Directory]::CreateDirectory($partial)
    try { Assert-BenchmarkStopped 'incomplete newer version' } finally { [IO.Directory]::Delete($partial) }
    $locked = [IO.File]::Open("$profile\$slot\0", 'Open', 'Read', 'None')
    try { Assert-BenchmarkStopped 'failed copy' } finally { $locked.Dispose() }
    $id = $TitleId
    $TitleId = ''
    try { Assert-BenchmarkStopped 'missing title ID' } finally { $TitleId = $id }
    $experiment = Get-FlickerPlan $hw $s (Get-Launch $hw $s)
    if ($experiment.Action -ne 'moving') { throw 'Expected a Series X shadow test' }
    $script:flickerTrial = $experiment.Key
    $beforeBench = [IO.File]::ReadAllText("$dir\settings.ini")
    $beforePicks = [IO.File]::ReadAllText("$dir\launcher-wrote.ini")
    Start-Benchmark $s $hw | Out-Null
    if (!($runs[-1] -match '^release=2026\.12\.22\.2 mode=benchmark startedUtc=')) { throw 'Benchmark mislabeled as Play' }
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
    if ($script:lastStartupProfile) { throw 'Benchmark inherited the normal startup profile' }
    if ($env:JAXE_DATA_DIR -eq $firstData) { throw 'Benchmark reused an earlier save' }
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL -or
        $bench.CrashData -ne 'Next game' -or 'CrashData=Next game' -notin (Get-Content -LiteralPath $Ini)) { throw 'Benchmark spent one-time capture' }
    $readings = [Collections.Queue]::new(@(0))
    Invoke-Tune 90 | Out-Null
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL -or
        $s.CrashData -ne 'Next game') { throw 'Tune spent one-time capture' }
    if ($script:flickerTrial -ne $experiment.Key) { throw 'Benchmark or Tune consumed shadow test' }
    $script:failStart = $true
    try { Start-Game $s $hw | Out-Null; throw 'Expected launch failure' }
    catch { if ($_.Exception.Message -ne 'Simulated launch failure') { throw } }
    finally { $script:failStart = $false }
    if ($s.CrashData -ne 'Next game' -or 'CrashData=Next game' -notin (Get-Content -LiteralPath $Ini)) { throw 'Failed launch consumed capture' }
    if ($script:flickerTrial -ne $experiment.Key) { throw 'Failed launch consumed shadow test' }
    $p = Start-Game $s $hw
    if ($env:JAXE_DATA_DIR -ne $DataRoot -or $env:JAXE_DRIVE_BENCH) { throw 'Play inherited the benchmark environment' }
    if ($p.JaxeRunLog -notmatch 'run-(\d{8}-\d{6})\.log\.err$') { throw 'Game handle missing' }
    $stamp = $Matches[1]
    if (!([IO.File]::ReadAllLines("$Root\logs\settings-$stamp.txt") -match '^release=2026\.12\.22\.2 mode=play startedUtc=')) {
        throw 'Play did not record the launch release and mode'
    }
    if ($script:flickerTrial -or 'rt_dynamic_shadows = off' -notin [IO.File]::ReadAllLines("$dir\settings.ini") -or
        "shadowTest=$($experiment.Key) trial" -notin [IO.File]::ReadAllLines("$Root\logs\settings-$stamp.txt") -or
        $s.D_rt_dynamic_shadows -ne 'Profile') { throw 'Play did not deliver the one-game test' }
    if ($env:JAXE_D3D12_DRED -ne '1' -or $env:JAXE_CULL_TRACE -ne "$Root\logs\cull-$stamp.bin" -or
        $env:JAXE_UPLOAD_JOURNAL -ne "$Root\logs\journal-$stamp.bin" -or $boxes.CrashData -ne 'Off' -or
        $s.CrashData -ne 'Off' -or 'CrashData=Off' -notin (Get-Content -LiteralPath $Ini)) { throw 'One-time capture failed' }
    Start-Game $s $hw | Out-Null
    if ($env:JAXE_D3D12_DRED -or $env:JAXE_CULL_TRACE -or $env:JAXE_UPLOAD_JOURNAL) { throw 'One-time capture persisted' }
    if ('rt_dynamic_shadows = default' -notin [IO.File]::ReadAllLines("$dir\settings.ini")) { throw 'Trial persisted on second Play' }
    'PASS trial survives benchmark, Tune and launch failure, applies to one Play and restores Profile'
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

    $gi = @{}
    foreach ($k in $s.Keys) { $gi[$k] = $s[$k] }
    $gi.Console = 'Series S'
    $gi.D_global_illumination_quality = 'low'
    $gi.D_rt_directional_shadows = 'low'
    $gi.D_rt_dynamic_shadows = 'off'
    $experiment = Get-FlickerPlan $hw $gi (Get-Launch $hw $gi)
    if ($experiment.Action -ne 'gi') { throw 'Expected a Series S GI test' }
    $script:flickerTrial = $experiment.Key
    Start-Game $gi $hw | Out-Null
    $written = [IO.File]::ReadAllLines("$dir\settings.ini")
    if ($script:flickerTrial -or ($runs[-1] | Select-Object -First 8) -notcontains "shadowTest=$($experiment.Key) trial" -or
        'global_illumination_quality = medium' -notin $written -or 'rt_directional_shadows = low' -notin $written -or
        'rt_dynamic_shadows = off' -notin $written) { throw 'Play missed the GI test or changed shadows' }
    Start-Game $gi $hw | Out-Null
    if ('global_illumination_quality = low' -notin [IO.File]::ReadAllLines("$dir\settings.ini") -or
        $gi.D_global_illumination_quality -ne 'low') { throw 'GI test persisted on second Play' }
    'PASS Series S Play tests Medium GI once and restores Low'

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
        if ($env:JAXE_QUICKSAVE) { throw 'Multiplayer inherited story hotkeys' }
        $warned = [bool]($script:messages -match 'VISE.*[Mm]ultiplayer')
        if ($warned -ne ($menu -eq 'On')) { throw "Missing or unexpected VISE warning for $menu" }
        $status = if ($menu -eq 'On') { 'left out (multiplayer compatibility file is missing)' } else { 'off' }
        if ($runs[-1] -notcontains "vise: $status") { throw "Unexpected VISE log for $menu in multiplayer" }
        if ($mp.ModMenu -ne $menu -or $mp.Multiplayer -ne 'On') { throw 'Saved multiplayer choices changed' }
    }
    # The saved summary must name what this launch really has. Each case runs the real Play.
    foreach ($sub in 'plugins','scripts','profiles','licenses') { [void][IO.Directory]::CreateDirectory("$ViseDir\$sub") }
    foreach ($file in $ViseNeed) { [IO.File]::WriteAllText("$ViseDir\$file", "vise $file") }
    [void][IO.Directory]::CreateDirectory("$Root\vise-patched")
    $rebuilt = "$Root\vise-patched\vise_core.dll"
    [IO.File]::WriteAllText("$ViseDir\vise-bundle.json", '{"version":"0.4.0"}')
    $missing = ' OFF (multiplayer compatibility file is missing)'
    $failed = ' OFF (setup failed)'
    # multiplayer, compatibility file, VISE installs, Kerosene installs, Mods, mod menu text, Kerosene text
    foreach ($case in @(
        @('On',$true,$true,$true,'On','',''), @('On',$false,$true,$true,'On',$missing,$missing),
        @('On',$true,$false,$true,'On',$failed,''), @('On',$true,$true,$false,'On','',$failed),
        @('Off',$false,$true,$true,'On','',''), @('Off',$false,$false,$false,'On',$failed,$failed),
        @('Off',$false,$true,$true,'Off','',' OFF (Mods is off)'))) {
        $mp.Multiplayer, $file, $script:viseAvailable, $script:keroseneAvailable, $mp.Mods, $viseText, $keroText = $case
        $mp.ModMenu = 'On'; $mp.Kerosene = 'On'
        if ($file) { [IO.File]::WriteAllText($rebuilt, 'rebuilt core') } else { [IO.File]::Delete($rebuilt) }
        $p = Start-Game $mp $hw
        $summary = $runs[-1][1]
        if (!$p -or !"$summary,".Contains(", mod menu$viseText, Kerosene$keroText,")) { throw "Wrong mod menus for $case in: $summary" }
        $running = [bool]($runs[-1] -match '^vise: .*menu key:')
        if ($running -ne !$viseText) { throw "Summary and VISE line disagree for $case" }
    }
    $mp.ModMenu = 'Off'; $mp.Kerosene = 'Off'
    $p = Start-Game $mp $hw
    if ($runs[-1][1] -match 'mod menu|Kerosene') { throw 'Unselected menus in the summary' }
    $mp.Mods = 'On'; $mp.ModMenu = 'On'
    [IO.File]::Delete($rebuilt)
    $script:keroseneAvailable = $false
    [void](Set-Vise $false)
    'PASS launch summary matches the mod menus that were installed'
    # Inspect the actual settings file at process start, including a failed deployment with a stale profile.
    $mp.Multiplayer = 'Off'
    foreach ($sub in 'plugins','scripts','profiles','licenses') { [void][IO.Directory]::CreateDirectory("$ViseDir\$sub") }
    foreach ($file in $ViseNeed) { [IO.File]::WriteAllText("$ViseDir\$file", "vise $file") }
    [void][IO.Directory]::CreateDirectory("$Bin\plugins")
    [IO.File]::WriteAllText("$ViseDir\version.txt", 'v0.9.0')
    $menuFile = "$Bin\plugins\vise-menu-settings.json"
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":117,"theme":1}}')
    $script:viseAvailable = $true
    $proxy = "$Bin\xinput1_4.dll"
    [IO.File]::WriteAllText($proxy, 'another mod')
    $messages = @()
    $p = Start-Game $mp $hw
    if ([IO.File]::ReadAllText($proxy) -ne 'another mod') { throw 'Play replaced a foreign loader' }
    if (!$p -or !($messages -match 'xinput1_4') -or !($runs[-1] -match '^vise: .*xinput1_4.*deployment failed')) {
        throw 'Play must explain the conflict and continue without VISE'
    }
    $mp.ModMenu = 'Off'
    $p = Start-Game $mp $hw
    if ([IO.File]::ReadAllText($proxy) -ne 'another mod') { throw 'Play removed a foreign loader with VISE off' }
    [IO.File]::Delete($proxy)
    $mp.ModMenu = 'On'
    $p = Start-Game $mp $hw
    if ($runs[-1] -match '^vise: .*conflict') { throw 'A resolved conflict stayed in the log' }
    if (!($runs[-1] -match '^vise: .*menu key: Insert \(saved F6\)') -or $env:JAXE_QUICKSAVE) { throw 'Wrong VISE fallback or quickload collision' }
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":119}}')
    $p = Start-Game $mp $hw
    if (!($runs[-1] -match '^vise: .*menu key: F8') -or !$env:JAXE_QUICKSAVE) { throw 'Wrong custom menu key or missing story hotkeys' }
    $script:viseAvailable = $false
    $p = Start-Game $mp $hw
    if (!($runs[-1] -match '^vise: .*deployment failed') -or ($runs[-1] -match '^vise: .*menu key:')) { throw 'Failed VISE deployment advertised a stale key' }
    $script:uiReadyForMsg = $false

    # A cached compatibility file cannot make another VISE version safe for multiplayer.
    $mp.Multiplayer = 'On'
    $script:viseAvailable = $true
    [IO.File]::WriteAllText($rebuilt, 'rebuilt core')
    [IO.File]::WriteAllText("$ViseDir\vise-bundle.json", '{"version":"0.9.10"}')
    $p = Start-Game $mp $hw
    if (!$p -or (Test-Path $proxy) -or ($runs[-1] -match '^vise: .*menu key:')) { throw 'Multiplayer deployed an unpatched VISE core' }
    # A previous single-player launch may still have the real loader locked.
    $mp.Multiplayer = 'Off'
    [void](Start-Game $mp $hw)
    $mp.Multiplayer = 'On'
    $lock = [IO.File]::Open($proxy, 'Open', 'Read', 'Read')
    try {
        $count = $runs.Count
        if ((Start-Game $mp $hw) -or $runs.Count -ne $count) { throw 'Started multiplayer with a locked VISE proxy' }
    } finally { $lock.Dispose() }
    if (!(Start-Game $mp $hw) -or (Test-Path $proxy)) { throw 'Multiplayer retry after unlocking VISE failed' }
    $mp.Multiplayer = 'Off'
    # Command-line -Tune runs before the window and Show-Tier exist.
    $boxes = $null
    $Tune = 90
    $readings = [Collections.Queue]::new(@(65,55))
    $report = Invoke-Tune $Tune
    if ($report -notmatch '65 fps' -or $s.FrameRate -ne '90') { throw 'Missing command-line result' }
    # Drive real Play -> history -> next Play. Only the child process is mocked.
    $NoGui = $false
    $ExeMain = $Exe
    $TitleId = 'AABBCCDD'
    $s.GameDir = $Root
    $s.Multiplayer = 'Off'
    $s.Extra = 'JAXE_DS_TRIGGERS=0;JAXE_RADEON_LIGHTING=0'
    $choices.FrameRate = @('30','60')
    $s.FrameRate = '30'
    $boxes = @{FrameRate='30'}
    [void][IO.Directory]::CreateDirectory($Bin)
    [IO.File]::WriteAllText($Exe,'test engine')
    [IO.File]::WriteAllText("$Root\$GameExeName",'test title')
    $session = Start-Game $s $hw
    if (!$session.JaxeRecovery) { throw 'Play did not track the configuration' }
    $boot = '2026-12-19T15:00:00.000Z  INFO jaxe_gpu::session: boot stage=title elapsed_ms=400'
    $frames = @(1..3 | ForEach-Object { "2026-12-19T15:00:0$_.000Z  INFO jaxe_gpu::host: 30.0 fps, 33.3 ms/frame (test), 7000 draws/frame" })
    [IO.File]::WriteAllLines($session.JaxeRunLog, [string[]](@($boot) + $frames))
    Write-PlayHistory $session.JaxeRunLog 'exited' $null 1 $session.JaxeRecovery
    if (![IO.File]::Exists($session.JaxeRecovery.Path)) { throw 'Sustained gameplay was lost on a later crash' }
    if ([IO.File]::ReadAllText($session.JaxeRecovery.Path) -match 'JAXE_|GameDir|TesterKey') { throw 'Unsafe recovery snapshot' }
    $boxes.FrameRate = $s.FrameRate = '60'
    $failed = Start-Game $s $hw
    [IO.File]::WriteAllLines($failed.JaxeRunLog,[string[]]@($boot,($frames[0] -replace '7000','12')))
    Write-PlayHistory $failed.JaxeRunLog 'exited' $null 1 $failed.JaxeRecovery
    $before = [IO.File]::ReadAllText("$dir\settings.ini")
    $iniBefore = [IO.File]::ReadAllText($Ini)
    $hash = (Get-FileHash -LiteralPath $Exe).Hash
    $TitleId = 'DEADBEEF'
    if ((Get-PlayRecovery $s $hw $hash).Good) { throw 'Profile mismatch reused recovery' }
    $TitleId = 'AABBCCDD'
    if ((Get-PlayRecovery $s $hw ('F'*64)).Good) { throw 'Build mismatch reused recovery' }
    $retry = Start-Game $s $hw
    if ($env:JAXE_RECOVERY_SESSION -ne '1' -or 'game: frame_rate = 30' -notin $runs[-1] -or
        [IO.File]::ReadAllText("$dir\settings-recovery.ini") -notmatch 'frame_rate = 30' -or
        $s.FrameRate -ne '60' -or [IO.File]::ReadAllText("$dir\settings.ini") -cne $before -or
        [IO.File]::ReadAllText($Ini) -cne $iniBefore) { throw 'Recovery failed to isolate the working settings' }
    Complete-PlayRecovery $retry.JaxeRecovery $boot 1
    $normal = Start-Game $s $hw
    if ($env:JAXE_RECOVERY_SESSION -or 'game: frame_rate = 60' -notin $runs[-1]) { throw 'Recovery loop' }
    'PASS Play recovery stays isolated across failure, build and profile changes'
    $script:DefaultData = $DataRoot
    $script:DefaultBackups = $BackupRoot
    $script:IdentityHome = "$Root\identities"
    $Cache = "$Root\cache"
    [void][IO.Directory]::CreateDirectory($Cache)
    Set-SaveIdentity (Get-ActiveIdentity)
    $save = "$TitleId\saves\player\slot\0"
    Write-ProfileRecord "$DataRoot\$save" 'original'
    $empty = New-SaveIdentity 'Empty'
    $copy = New-SaveIdentity 'Copy' -CopyCurrent
    Set-SaveIdentity $copy -Persist
    if ([IO.File]::ReadAllText("$DataRoot\$save") -ne 'original' -or $BackupRoot -eq $DefaultBackups) { throw 'Profile copy did not isolate saves and backups' }
    Write-ProfileRecord "$DataRoot\$save" 'other'
    [void](New-SaveIdentity 'Second' -RenameId $copy)
    if ((Get-IdentityList) -notlike "$copy=Second|*" -or (Get-ActiveIdentity) -ne $copy) { throw 'F10 profile order' }
    Set-SaveIdentity $empty -Persist
    if ([IO.File]::Exists("$DataRoot\$save")) { throw 'New profile inherited saves' }
    foreach ($bad in '..\other','missing') {
        try { Set-SaveIdentity $bad -Persist; throw 'Unexpected selection' } catch { if ($_.Exception.Message -notlike 'Save profile unavailable*') { throw } }
    }
    if ((Get-ActiveIdentity) -ne $empty) { throw 'Invalid selection persisted' }
    Set-SaveIdentity default -Persist
    if ([IO.File]::ReadAllText("$DataRoot\$save") -ne 'original' -or $BackupRoot -ne $DefaultBackups) { throw 'Default save modified' }
    'PASS save profile creation, copy, rename, path rejection and isolation'

    function Confirm-LaunchPreview([string[]]$lines) { $script:previewLines = $lines; $script:allowPlay }
    $script:allowPlay = $true
    $s.Extra += ';JAXE_TEST_TOKEN=private-value'
    $selected = Start-Game $s $hw -Review
    if ("Command  $($lastArguments -join ' ')" -notin $previewLines -or !($previewLines -match '^Game SHA-256  [A-F0-9]{64}$') -or
        ($previewLines -match 'private-value') -or !($previewLines -match '^\[advanced\] JAXE_DS_TRIGGERS=0$') -or
        $env:JAXE_SAVE_IDENTITIES -notlike 'default=Default|*' -or ($runs[-1] -match 'JAXE_SAVE_IDENTITIES')) { throw 'Preview differs from Play or leaks secrets' }
    $path = "$Root\logs\launcher\last-play.json"
    $recipe = [IO.File]::ReadAllText($path)
    if ($recipe -match 'private-value|JAXE_|GameDir' -or ($recipe | ConvertFrom-Json).Values.FrameRate -ne '60') { throw 'Wrong Play snapshot' }
    $count = $runs.Count
    $script:allowPlay = $false
    $boxes.FrameRate = $s.FrameRate = '30'
    $before = [IO.File]::ReadAllText("$dir\settings.ini")
    [void](Start-Game $s $hw -Review)
    if ($runs.Count -ne $count -or [IO.File]::ReadAllText("$dir\settings.ini") -cne $before) { throw 'Cancel started game or changed settings' }
    $script:allowPlay = $true
    [void](Start-Game $s $hw -Replay)
    if ($runs.Count -ne $count + 1 -or $env:JAXE_RECOVERY_SESSION -ne '1' -or 'game: frame_rate = 60' -notin $runs[-1] -or
        [IO.File]::ReadAllText("$dir\settings-recovery.ini") -notmatch 'frame_rate = 60' -or $s.FrameRate -ne '30' -or
        [IO.File]::ReadAllText("$path") -cne $recipe) { throw 'Replay was not isolated' }
    Set-SaveIdentity $copy -Persist
    try { [void](Start-Game $s $hw -Replay); throw 'Replayed wrong profile' } catch { if ($_.Exception.Message -notlike 'The build*') { throw } }
    Set-SaveIdentity default -Persist
    Write-ProfileRecord $path ($recipe.Replace('"FrameRate":','"Extra":'))
    try { [void](Start-Game $s $hw -Replay); throw 'Unsupported replay setting' } catch { if ($_.Exception.Message -notlike '*unsupported setting*') { throw } }
    Write-ProfileRecord $path $recipe
    [IO.File]::WriteAllText("$Root\$GameExeName",'updated title')
    try { [void](Start-Game $s $hw -Replay); throw 'Replayed after update' } catch { if ($_.Exception.Message -notlike 'The build*') { throw } }
    if ($runs.Count -ne $count + 1) { throw 'Rejected replay started game' }
    'PASS resolved preview, cancel, replay and validation'
    # Compare against the last launcher write, even if the version stayed on Auto.
    $boxes = $null
    $s.FrameGen = 'Off'; $s.Taa = 'Default'; $s.FsrVersion = 'Auto'; $s.Upscaler = 'Profile'
    Set-GameSettings (Get-Launch $hw $s).Game
    [IO.File]::WriteAllText("$dir\settings.ini", 'fsr_version = off')
    $s.Upscaler = 'FSR'
    [void](Sync-FromGameNow)
    $launch = Get-Launch $hw $s
    if ($s.Upscaler -ne 'FSR' -or $launch.Env.JAXE_UPSCALER -ne 'fsr' -or $launch.Game.fsr_version -ne '4.1') { throw 'F10 overrode a newer launcher choice' }
    Set-GameSettings $launch.Game
    if ([IO.File]::ReadAllText("$dir\settings.ini") -notmatch 'fsr_version = 4\.1') { throw 'Manual FSR missing from game settings' }
    [IO.File]::WriteAllText("$dir\settings.ini", 'fsr_version = off')
    [void](Sync-FromGameNow)
    if ($s.Upscaler -ne 'Game' -or (Get-Launch $hw $s).Env.JAXE_UPSCALER -ne 'off') { throw 'F10 Off was lost' }
    Set-GameSettings (Get-Launch $hw $s).Game
    [IO.File]::WriteAllText("$dir\settings.ini", 'fsr_version = 3.1')
    $s.Taa = 'Off'
    [void](Sync-FromGameNow)
    if ((Get-Launch $hw $s).Game.taa -ne '0') { throw 'F10 replaced newer TAA Off' }
    Set-GameSettings (Get-Launch $hw $s).Game
    [IO.File]::WriteAllText("$dir\settings.ini", 'fsr_version = 3.1')
    [void](Sync-FromGameNow)
    $launch = Get-Launch $hw $s
    if ($launch.Env.JAXE_UPSCALER -ne 'fsr' -or $launch.Game.fsr_version -ne '3.1' -or $launch.Game.taa -ne 'default') { throw 'F10 FSR did not restore upscaling' }
    'PASS launcher and F10 upscaler changes respect the latest edit'
    # Put a close request on the UI thread after Tune starts its child.
    & {
        $control = [Windows.Forms.Control]::new()
        [void]$control.Handle
        $f = [pscustomobject]@{ Hidden = $false }
        $f | Add-Member ScriptMethod Hide { $this.Hidden = $true }
        $f | Add-Member ScriptMethod Show { $this.Hidden = $false }
        $child = [pscustomobject]@{ HasExited = $false; Waited = 0; Closing = $false }
        $child | Add-Member ScriptMethod WaitForExit {
            param($ms)
            if ($ms -gt 100 -or ++$this.Waited -gt 100) { throw 'Tune blocked the UI' }
            $this.HasExited
        }
        $child | Add-Member ScriptMethod CloseMainWindow {
            $this.Closing = $true
            [void]$control.BeginInvoke([Action]{ $child.HasExited = $true })
            $true
        }
        function Start-Game($s, $hw, $TuneInput) {
            if (!$f.Hidden -or $script:closing) { throw 'Unexpected Tune launch' }
            $env:JAXE_INPUT_SCRIPT = $script:inputPath = $TuneInput
            [void]$control.BeginInvoke([Action]{ $script:closing = $true })
            $child
        }
        function Start-Sleep { throw 'Tune slept on the UI thread' }
        function Save-Settings { throw 'Cancelled Tune saved settings' }
        function Measure-RunFps { throw 'Cancelled Tune measured FPS' }
        try {
            Invoke-Tune 60
            if (!$script:closing -or !$child.Closing -or !$child.HasExited -or !$f.Hidden -or $script:tuning -or
                $env:JAXE_INPUT_SCRIPT -or (Test-Path -LiteralPath $inputPath)) { throw 'Tune close failed to clean up' }
        } finally { $script:closing = $false; $control.Dispose() }
    }
    'PASS Tune services UI requests and closes the child without applying partial settings'
    'Auto Tune checks passed'
} finally {
    $env:TEMP = $oldTemp
    Remove-Item Env:JAXE_* -ErrorAction SilentlyContinue
    foreach ($entry in $oldEnv) { Set-Item "Env:$($entry.Name)" $entry.Value }
    Remove-Item -LiteralPath $Root -Recurse -Force
}
