# Exercise Tune through the launcher's settings log, without a window or a game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'Invoke-Tune','Wait-TuneStep','Set-RadeonLighting','Test-RadeonLightingFiles','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Set-StreamPolicy','Select-PlayEngine','Start-Game','Start-Benchmark','Confirm-Rx6000Bench','Initialize-BenchmarkSave','Get-SaveSlots','Get-SaveAccount','Sync-FromGame','Sync-FromGameNow','Sync-FromRestart','Read-Form','Save-Settings',
    'Set-GameSettings','Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-LinkedFrameGen','Get-Profile','Get-ProfileDisplay','Get-Series',
    'Get-SeriesProfile','Get-ThemeHex','Get-UltrawideSize','Remove-Star','Get-GameResolution',
    'Get-GameUltrawide','Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey',
    'Set-UploadPolicy','Set-StreamPolicy','Set-RadeonLighting','Write-LauncherSettings','Protect-ReportSecrets','Set-StoryQuicksave','Read-ViseMenuProfile'
$functions += 'Get-FlickerPlan','Set-FlickerPlan','Get-ViseInfo','Get-ViseMenuKey','Get-Sha256','Write-PlayHistory'
$functions += 'Get-DriverEngine','Initialize-DriverEngine','Sync-RadvRuntimeFile','Get-RadvFsrProvider'
$functions += 'Get-ManagedWinmmStamp','Get-PlayRecovery','Complete-PlayRecovery','Save-PlayRecovery'
$functions += 'Get-CrashContext','Protect-ReportText','Resolve-NativeFsrPath'
$functions += 'Get-RecipeId','Get-RecipeKeys','Save-PlayRecipe','Restore-PlayRecipe','Get-LaunchPreview',
    'Get-SaveIdentities','Get-ActiveIdentity','Set-SaveIdentity','Get-IdentityList','New-SaveIdentity','Copy-IdentityFolder','Write-ProfileRecord'
$functions += 'Set-Vise','Initialize-ViseMenuKey','Test-ViseLoader','Remove-ViseLoaders'
foreach ($fn in $ast.FindAll({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $functions}, $true)) {
    . ([scriptblock]::Create($fn.Extent.Text))
}
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles|NativeFsrHashes|TuneSteps|BenchPreset)$') {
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
    $script:lastEngine = $FilePath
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
    $boxes.Intro = 'Play'
    Read-Form
    $beforePicks = [IO.File]::ReadAllText("$dir\launcher-wrote.ini")
    Start-Benchmark $s $hw | Out-Null
    foreach ($line in 'game: frame_rate = 60','game: frame_gen = off','game: resolution = 1920x1080') {
        if ($line -notin $runs[-1]) {
            $actual = $runs[-1] -match '^game: (frame_rate|frame_gen|resolution) ='
            throw "Benchmark lost $line after reading Play settings ($actual)"
        }
    }
    if ($script:lastArguments[-2] -ne '--' -or $script:lastArguments[-1] -ne '-skipToIIS' -or
        $script:lastStartupProfile -or $s.Intro -ne 'Play') { throw 'Benchmark must skip the intro independently of Play' }
    if (!($runs[-1] -match '^release=2026\.12\.22\.2 mode=benchmark startedUtc=')) { throw 'Benchmark mislabeled as Play' }
    if ([IO.File]::ReadAllText("$dir\settings.ini") -cne $beforeBench -or
        [IO.File]::ReadAllText("$dir\launcher-wrote.ini") -cne $beforePicks -or
        ![IO.File]::Exists("$env:JAXE_DATA_DIR\$TitleId\settings.ini")) { throw 'Benchmark modified normal settings' }
    if ($script:watchers -ne 1 -or $env:JAXE_DRIVE_BENCH -ne '1' -or
        $env:JAXE_DATA_DIR -eq $DataRoot -or [IO.File]::ReadAllText("$env:JAXE_DATA_DIR\$TitleId\saves\$account\$slot\0") -ne 'bundled' -or
        [IO.File]::ReadAllText("$personal\0") -ne 'personal') { throw 'Benchmark save isolation failed' }
    $firstData = $env:JAXE_DATA_DIR
    $boxes.FrameGen = 'Off'
    foreach ($pick in 'Upscaler=Game', 'Taa=Native TAA (no upscaler)') {
        $started = $runs.Count
        $script:messages = @()
        $env:JAXE_BENCH_SET = $pick
        Start-Benchmark $s $hw | Out-Null
        if ($runs.Count -ne $started -or $script:watchers -ne 1 -or !($script:messages -match 'detached.*FSR')) {
            throw "Detached drive must explain the missing upscaler before either child starts ($pick)"
        }
    }
    $NoGui = $true
    try {
        $env:JAXE_BENCH_SET = 'Upscaler=Off'
        try { Start-Benchmark $s $hw | Out-Null; throw 'Headless drive continued' }
        catch { if ($_.Exception.Message -notmatch 'detached.*FSR') { throw } }
    } finally { $NoGui = $false }
    $boxes.FrameGen = 'FSR 2x'
    $boxes.Intro = 'Skip'
    $env:JAXE_BENCH_SET = 'Intro=Play;FrameRate=30'
    Start-Benchmark $s $hw | Out-Null
    if ('game: frame_rate = 30' -notin $runs[-1]) { throw 'Benchmark ignored explicit FrameRate=30' }
    if ('-skipToIIS' -in $script:lastArguments) { throw 'Benchmark ignored explicit Intro=Play' }
    Read-Form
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
    & {
        $radv = @{}
        foreach ($key in $s.Keys) { $radv[$key] = $s[$key] }
        $radv.GraphicsDriver = 'RADV (Experimental)'
        $folder = "$Bin\radv"
        [void][IO.Directory]::CreateDirectory($folder)
        [void][IO.Directory]::CreateDirectory("$Bin\D3D12")
        [IO.File]::WriteAllText("$Bin\D3D12\D3D12Core.dll", 'sdk')
        $hashes = @{}
        foreach ($dll in 'd3d12.dll','d3d12core.dll','dxgi.dll','d3d11.dll','amdxc64.dll','vulkan-1.dll','vulkan_radeon.dll','z-1.dll') {
            [IO.File]::WriteAllText("$folder\$dll", $dll)
            $hashes[$dll] = Get-Sha256 "$folder\$dll"
        }
        [IO.File]::WriteAllText("$folder\sha256.json", ($hashes | ConvertTo-Json))
        function Get-RadvFsrProvider {}
        [void](Start-Game $radv $hw)
        if ($script:lastEngine -ne "$folder\jaxe.exe" -or [IO.File]::ReadAllText($script:lastEngine) -ne 'test engine' -or
            [IO.File]::ReadAllText("$folder\D3D12\D3D12Core.dll") -ne 'sdk') { throw 'Incorrect RADV Play directory' }
        if ($script:lastArguments -contains '--radv-vise') { throw 'RADV loaded VISE with the menu off' }
        $radv.ModMenu = 'On'
        if (!(Start-Game $radv $hw)) { throw 'Expected Play to start' }
        if ($script:lastArguments -notcontains '--radv-vise' -or
            [array]::IndexOf($script:lastArguments, '--radv-vise') -ge [array]::IndexOf($script:lastArguments, '--') -or
            !($runs[-1] -match '^vise: .*menu key: F8') -or (Test-Path -LiteralPath "$folder\xinput1_4.dll")) {
            throw 'RADV Play did not select the shared VISE installation and saved key'
        }
        $radv.GraphicsDriver = 'DX12'
        if (!(Start-Game $radv $hw)) { throw 'Expected Play to start' }
        if ($script:lastArguments -contains '--radv-vise' -or !($runs[-1] -match '^vise: .*menu key: F8')) {
            throw 'Switching to DX12 changed the key or requested a second VISE load'
        }
        $radv.GraphicsDriver = 'RADV (Experimental)'
        $script:viseAvailable = $false
        if (!(Start-Game $radv $hw)) { throw 'Expected Play to start' }
        if ($script:lastArguments -contains '--radv-vise') { throw 'RADV requested VISE after failed deployment' }
        $script:viseAvailable = $true
        $radv.Multiplayer = 'On'
        if (!(Start-Game $radv $hw)) { throw 'Expected Play to start' }
        if ($script:lastArguments -contains '--radv-vise') { throw 'RADV requested VISE in multiplayer' }
        $radv.Multiplayer = 'Off'
        $radv.ModMenu = 'Off'
        Write-Output 'PASS RADV shares the verified VISE installation and respects the menu setting, deployment failure and multiplayer'
        [IO.File]::WriteAllText("$folder\d3d11.dll", 'corrupt')
        $script:lastEngine = $null
        [void](Start-Game $radv $hw)
        if ($script:lastEngine -or $script:messages[-1] -notmatch 'd3d11.dll') { throw 'Corrupt RADV D3D11 accepted' }
        [IO.File]::WriteAllText("$folder\d3d11.dll", 'd3d11.dll')
        [IO.File]::WriteAllText("$folder\dxgi.dll", 'corrupt')
        $script:lastEngine = $null
        [void](Start-Game $radv $hw)
        if ($script:lastEngine -or $script:messages[-1] -notmatch 'dxgi.dll') { throw 'Corrupt RADV pack accepted' }
    }
    $session = Start-Game $s $hw
    if ($script:lastEngine -ne $Exe) { throw 'DX12 did not return to the native engine' }
    if (!$session.JaxeRecovery) { throw 'Play did not track the configuration' }
    $boot = '2026-12-19T15:00:00.000Z  INFO jaxe_gpu::session: boot stage=title elapsed_ms=400'
    $frames = @(1..3 | ForEach-Object { "2026-12-19T15:00:0$_.000Z  INFO jaxe_gpu::host: 30.0 fps, 33.3 ms/frame (test), 7000 draws/frame" })
    Complete-PlayRecovery $session.JaxeRecovery ((@($boot) + $frames) -join "`n") 0
    if ($session.JaxeRecovery.Good) { throw 'Loading frames alone saved a recovery recipe' }
    $world = '2026-12-19T15:00:04.000Z  INFO jaxe_hle::benchfly: play world confirmed'
    [IO.File]::WriteAllLines($session.JaxeRunLog, [string[]](@($boot,$world) + $frames))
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
    $savedExtra = $s.Extra
    $savedFG = $s.FrameGen
    $s.Extra += ';JAXE_GPU_RECOVERY=0'
    $disabled = Get-PlayRecovery $s $hw $hash
    if (!$disabled -or $disabled.GpuRetry) { throw 'GPU recovery opt-out ignored' }
    $xt.Text = $s.Extra = $savedExtra
    $choices.FrameGen = @('Off','FSR 2x')
    $s.FrameGen = 'FSR 2x'
    $gpu = Start-Game $s $hw
    $hang = '2026-12-19T15:00:10.000Z ERROR jaxe_gpu::host: queue failed; device removed: GPU hung (0x887A0006)'
    $gpuLog = [string[]](@($boot,$world) + $frames + @($hang))
    [IO.File]::WriteAllLines($gpu.JaxeRunLog,$gpuLog)
    Write-PlayHistory $gpu.JaxeRunLog 'exited' $null 1 $gpu.JaxeRecovery
    $badLog = [IO.File]::ReadAllText($gpu.JaxeRunLog)
    $safe = Start-Game $s $hw
    if (!$safe.JaxeRecovery.Retry -or $safe.JaxeRecovery.Retry.FrameGen -ne 'Off' -or
        $env:JAXE_RECOVERY_SESSION -ne '1' -or $env:JAXE_DRIVING_TRIALS -ne '0' -or
        $env:JAXE_FRAME_GENERATION -or $env:JAXE_XESS_FG -or 'game: frame_rate = 30' -notin $runs[-1] -or
        $s.FrameRate -ne '60' -or $s.FrameGen -ne 'FSR 2x' -or
        [IO.File]::ReadAllText($gpu.JaxeRunLog) -cne $badLog) { throw 'Hang retry failed to isolate the session' }
    Complete-PlayRecovery $safe.JaxeRecovery $badLog 1
    $normal = Start-Game $s $hw
    if ($normal.JaxeRecovery.Retry -or $env:JAXE_DRIVING_TRIALS -or
        'game: frame_rate = 60' -notin $runs[-1]) { throw 'GPU recovery loop' }
    $plan = $normal.JaxeRecovery
    # The host appends the removal reason after the command notes, which
    # can span hundreds of outstanding lists in a single log line.
    $detail = 'host GPU device removed after 38 submissions sent ahead of 263 lists' +
        ('; list 1 of 263, of its 8: dispatch' * 40) + '; device removed: GPU hung (0x887A0006)'
    foreach ($prefix in '2026-12-19T15:00:10.000Z ERROR jaxe_gpu::host: ','jaxe: host GPU failure: ') {
        Complete-PlayRecovery $plan ($prefix + $detail) 1
        if (!(Get-PlayRecovery $s $hw $hash).Retry) { throw 'Long device removal lost the hang retry' }
        Complete-PlayRecovery $plan ($prefix + $detail.Replace('device removed: GPU hung','note: GPU hung')) 1
        if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'A command note triggered recovery' }
    }
    & {
        $Bin = Join-Path $Root 'proxy-test'
        $Root = $Bin
        [void][IO.Directory]::CreateDirectory("$Bin\optiscaler")
        [IO.File]::WriteAllText("$Bin\optiscaler\OptiScaler.dll",'managed')
        [IO.File]::WriteAllText("$Bin\winmm.dll",'managed')
        [IO.File]::WriteAllText("$Bin\OptiScaler.ini",'config')
        $stamp = (Get-FileHash -LiteralPath "$Bin\OptiScaler.ini").Hash
        [IO.File]::WriteAllText("$Bin\OptiScaler.jaxe",$stamp)
        $sample = @('jaxe: unhandled exception 0xe06d7363 at KERNELBASE.dll+0x11 (C++ bad_optional_access thrown)',
            '  #0  KERNELBASE.dll+0x11','  #1  VCRUNTIME140.dll+0x22','  #2  winmm.dll+0x4e21e') -join [Environment]::NewLine
        $probe = Get-PlayRecovery $s $hw $hash
        Complete-PlayRecovery $probe $sample 1
        $once = Get-PlayRecovery $s $hw $hash
        if ($once.Retry.FrameGen -ne 'Off' -or $once.Retry.Upscaler -ne 'FSR' -or
            $once.Retry.AmdNrEnabled -ne 'Off' -or $s.FrameGen -ne 'FSR 2x' -or
            (Get-PlayRecovery $s $hw $hash).Retry) { throw 'Proxy recovery was not isolated to one launch' }
        Complete-PlayRecovery $probe $sample 1
        [IO.File]::WriteAllText("$Bin\winmm.dll",'manual')
        if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'Replacement DLL triggered proxy recovery' }
    }
    & {
        $withMenu = @{}
        foreach ($k in $s.Keys) { $withMenu[$k] = $s[$k] }
        $withMenu.ModMenu = 'On'
        $probe = Get-PlayRecovery $withMenu $hw $hash
        $radio = @('jaxe: unhandled exception 0xc0000005 at d3d11.dll+0xf94b (read 0x0: unmapped)',
            '  #0  d3d11.dll+0xf94b','  #1  d3d11.dll+0xea51','  #2  d3d11.dll+0xd899',
            '  #3  d3d11.dll+0x819be','  #4  gta6-custom-radio.asi+0x10930b') -join [Environment]::NewLine
        foreach ($other in $radio.Replace('unhandled','first chance'),$radio.Replace('gta6-custom-radio.asi','DiscordHook64.dll')) {
            Complete-PlayRecovery $probe $other 1
            if ((Get-PlayRecovery $withMenu $hw $hash).Retry) { throw 'Unrelated stack triggered VISE recovery' }
        }
        $voice = @('jaxe: unhandled exception 0xc0000005 at mgv_voice.asi+0x11fb (read 0x8: unmapped)',
            '  #0  mgv_voice.asi+0x11fb','  #1  mgv_voice.asi+0x1560') -join [Environment]::NewLine
        foreach ($other in $voice.Replace('unhandled','first chance'),$voice.Replace('0x1560','0x1561')) {
            Complete-PlayRecovery $probe $other 1
            if ((Get-PlayRecovery $withMenu $hw $hash).Retry) { throw 'Unrelated voice stack triggered recovery' }
        }
        Complete-PlayRecovery $probe $voice 1
        $voiceRetry = Get-PlayRecovery $withMenu $hw $hash
        if (!$voiceRetry.CleanPlay -or $voiceRetry.Retry.ModMenu -ne 'Off' -or $voiceRetry.Retry.Mods -ne 'Off' -or
            $withMenu.ModMenu -ne 'On' -or (Get-PlayRecovery $withMenu $hw $hash).Retry) {
            throw 'Voice retry should skip direct mods and managed VISE once'
        }
        $direct = $withMenu.Clone()
        $direct.ModMenu = 'Off'
        $direct.Mods = 'On'
        $directPlan = Get-PlayRecovery $direct $hw $hash
        Complete-PlayRecovery $directPlan $voice 1
        $directRetry = Get-PlayRecovery $direct $hw $hash
        if (!$directRetry.CleanPlay -or $directRetry.Retry.Mods -ne 'Off' -or $direct.Mods -ne 'On' -or
            $directRetry.Retry.FrameGen -ne $direct.FrameGen -or (Get-PlayRecovery $direct $hw $hash).Retry) {
            throw 'Direct voice retry should work without VISE and leave frame generation alone'
        }
        $radvMenu = $withMenu.Clone()
        $radvMenu.GraphicsDriver = 'RADV (Experimental)'
        $overlayProbe = Get-PlayRecovery $radvMenu $hw $hash
        $overlay = (($radio -split '\r?\n')[0..3] + @('  #3  d3d11.dll+0x83226',
            '  #4  DiscordHook64.dll+0x13c00','  #5  DiscordHook64.dll+0x2064b',
            '  #6  vulkan_radeon.dll+0x1810a4')) -join [Environment]::NewLine
        foreach ($other in $overlay.Replace('unhandled','first chance'),$overlay.Replace('0x2064b','0x2064c')) {
            Complete-PlayRecovery $overlayProbe $other 1
            if ((Get-PlayRecovery $radvMenu $hw $hash).Retry) { throw 'Unrelated stack triggered DX12 retry' }
        }
        Complete-PlayRecovery $overlayProbe $overlay 1
        $native = Get-PlayRecovery $radvMenu $hw $hash
        if ($native.Retry.GraphicsDriver -ne 'DX12 (Default)' -or $native.Retry.ModMenu -ne 'On' -or
            $radvMenu.GraphicsDriver -ne 'RADV (Experimental)' -or (Get-PlayRecovery $radvMenu $hw $hash).Retry) {
            throw 'Overlay recovery should change only the backend once'
        }
        Complete-PlayRecovery $probe $radio 1
        $retry = Get-PlayRecovery $withMenu $hw $hash
        if (!$retry.CleanPlay -or $retry.Retry.ModMenu -ne 'Off' -or $withMenu.ModMenu -ne 'On' -or
            $retry.Retry.FrameGen -ne $withMenu.FrameGen -or (Get-PlayRecovery $withMenu $hw $hash).Retry) {
            throw 'Radio recovery should disable only managed VISE once'
        }
    }
    $image = 'jaxe-image-0123456789abcdef.dll'
    $bp = @("jaxe: unhandled exception 0x80000003 at $image+0x55aa57a",
        "  #0  $image+0x55aa57a","  #1  $image+0x69dfa","  #2  $image+0x4fac3d7") -join [Environment]::NewLine
    foreach ($other in $bp.Replace('unhandled','first chance'),$bp.Replace('0x69dfa','0x69dfb')) {
        Complete-PlayRecovery $plan $other 1
        if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'Unrelated break triggered clean Play' }
    }
    Complete-PlayRecovery $plan $bp 1
    $clean = Start-Game $s $hw
    if (!$clean.JaxeRecovery.CleanPlay -or $clean.JaxeRecovery.Retry.ModMenu -ne 'Off' -or
        $env:JAXE_NO_MODS -ne '1' -or $env:JAXE_FRAME_GENERATION -or $env:JAXE_XESS_FG -or
        $s.FrameGen -ne 'FSR 2x') { throw 'Breakpoint retry failed to isolate the session' }
    Complete-PlayRecovery $clean.JaxeRecovery $bp 1
    if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'Breakpoint retry loop' }
    $relay = '2026-12-19T15:00:10.000Z ERROR jaxe_gpu::host: relay: GetDeviceRemovedReason returned 0x887A0006 at submission 84'
    Complete-PlayRecovery $plan $relay 1
    if (!(Get-PlayRecovery $s $hw $hash).Retry) { throw 'Relay hang did not offer recovery' }
    foreach ($pair in 'UINT64_MAX (removal signal), compute 11','10, compute UINT64_MAX (removal signal)') {
        $signal = "2026-12-19T15:00:10.000Z WARN jaxe_gpu::stall:   stall: relay: 258 lists, completed before landing graphics $pair"
        $probe = $plan.Clone()
        $probe.Good = $null
        Complete-PlayRecovery $probe ((@($boot,$world) + $frames + $signal) -join "`n") 1
        if ($probe.Good -or (Get-PlayRecovery $s $hw $hash).Retry) { throw 'Removal fence became a baseline or a hang' }
    }
    $probe.Good = [ordered]@{}
    foreach ($key in $probe.Picks.Keys) { $probe.Good[$key] = $probe.Picks[$key] }
    $probe.Good.FrameRate = '30'
    Complete-PlayRecovery $probe $signal 1
    $previous = Get-PlayRecovery $s $hw $hash
    if (!$previous.Retry -or $previous.Retry.FrameRate -ne '30' -or
        $previous.Retry.FrameGen -ne $s.FrameGen) { throw 'Removal signal lost the last working profile' }
    if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'Repeated removal recovery' }
    foreach ($case in @(@($relay,0),@(($relay -replace '887A0006','887A0005'),1),@("note: $relay",1))) {
        Complete-PlayRecovery $plan $case[0] $case[1]
        if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'False relay hang recovery' }
    }
    foreach ($case in @(@($badLog,0),@(($badLog -replace '887A0006','887A0005'),1),@('GPU hung (0x887A0006)',1))) {
        Complete-PlayRecovery $plan $case[0] $case[1]
        if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'False GPU recovery' }
    }
    Save-PlayRecovery $plan $plan.Picks ([DateTimeOffset]::UtcNow.AddDays(-2).ToUnixTimeSeconds())
    if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'Stale GPU recovery' }
    Complete-PlayRecovery $plan $badLog 1
    $s.FrameRate = '30'
    if ((Get-PlayRecovery $s $hw $hash).Retry) { throw 'GPU recovery after changing settings' }
    $s.FrameRate = '60'
    $xt.Text = $s.Extra = $savedExtra
    $s.FrameGen = $savedFG
    $choices.Remove('FrameGen')
    'PASS One-start GPU hang recovery, consumer, normal exit, stale reports and changed settings'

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
    & {
        # The old executable lacks the Series S upscaler fallback. Exercise the
        # actual launch resolver with an inert engine and no settings import.
        $s = @{} + $s
        $hw = @{ Gen='RDNA2'; Gpu='RX 6600'; VramGB=8; RamGB=16; Threads=8; IsAMD=$true }
        $ExeRx6000 = Join-Path $Bin 'jaxe-rx6000.exe'
        $Rx6000Stamp = Join-Path $Bin 'jaxe-rx6000.ver'
        [IO.File]::WriteAllText($ExeRx6000, 'old test engine')
        $Exe = $ExeRx6000
        function Test-OldEngine { $Exe -eq $ExeRx6000 }
        function Sync-FromGame {}
        function Update-PlayPackages {}
        $s.Console = 'Series S'
        $s.Ultrawide = 'Off'
        $s.Upscaler = 'FSR'
        $s.FrameGen = 'Off'
        $s.Multiplayer = 'Off'
        $s.GraphicsDriver = 'DirectX 12'
        $s.Extra = 'JAXE_DS_TRIGGERS=0;JAXE_RADEON_LIGHTING=0'
        $s.Engine = 'RX 6000 build'
        $NoGui = $false
        foreach ($size in '936p','1440p') {
            $s.Resolution = $size
            $s.Taa = if ($size -eq '936p') { 'Off' } else { 'Native TAA (no upscaler)' }
            $started = $runs.Count
            $script:messages = @()
            Start-Game $s $hw | Out-Null
            if ($runs.Count -ne $started -or !($script:messages -match 'Series S.*1080p') -or $s.Resolution -ne $size) {
                throw "Missing legacy Series S warning at $size ($($script:messages))"
            }
        }
        $NoGui = $true
        try { Start-Game $s $hw | Out-Null; throw 'Headless legacy Play continued' }
        catch { if ($_.Exception.Message -notmatch 'Series S.*1080p') { throw } }
        foreach ($override in '1664 X 936','invalid','1x1') {
            $pick = $s.Clone()
            if ($override -eq '1664 X 936') { $pick.Resolution = '1080p' }
            $pick.Extra += ";JAXE_RESOLUTION=$override"
            try { Start-Game $pick $hw | Out-Null; throw "Unsafe override passed: $override" }
            catch { if ($_.Exception.Message -notmatch 'Series S.*1080p') { throw } }
        }
        foreach ($case in '1080p','Override','Series X','FSR','Newest') {
            $pick = $s.Clone()
            switch ($case) {
                '1080p' { $pick.Resolution = '1080p' }
                'Override' { $pick.Extra += ';JAXE_RESOLUTION=1920x1080' }
                'Series X' { $pick.Console = 'Series X' }
                'FSR' { $pick.Taa = 'Default' }
                'Newest' { $pick.Engine = 'Newest'; $Exe = $ExeMain }
            }
            $started = $runs.Count
            Start-Game $pick $hw | Out-Null
            if ($runs.Count -ne $started + 1 -or $script:lastEngine -ne $Exe) { throw "Blocked $case control" }
        }
    }
    'PASS legacy Series S native size warning, headless launch and compatible controls'
    # Use the real Play and proxy paths with inert files. Start-Process still captures the child settings.
    & {
        foreach ($fn in $ast.EndBlock.Statements) {
            if ($fn -is [Management.Automation.Language.FunctionDefinitionAst] -and
                $fn.Name -in 'Set-OptiScaler','Test-CustomFsrProvider','Test-NoExcuseFiles','Get-Fp8Pin','Update-OptiFile','Test-OwnOptiFg') {
                . ([scriptblock]::Create($fn.Extent.Text))
            }
        }
        $NoGui = $true
        function Update-PlayPackages {}
        function Get-Xess { $true }
        function Get-Anr { $true }
        & {
            $s = @{} + $s
            $s.Upscaler = 'ANR RR (Experimental)'
            $s.FrameGen = 'ANR 6x (Native)'
            $s.Profile = 'High end'
            $s.D_upscaler_sharpening = 'Profile'
            $s.Taa = 'Default'
            $s.AmdNrEnabled = 'On'
            $s.Multiplayer = 'Off'
            $expected = Get-Launch $hw $s
            if ($expected.Env.JAXE_ANR -ne 'rr' -or $expected.Env.JAXE_FRAME_GENERATOR -ne 'anr' -or
                $expected.AmdNr -or $expected.Opti) { throw 'ANR did not win the explicit selection' }
            foreach ($guard in 'Multiplayer','_Bench') {
                $limited = $s.Clone()
                $limited[$guard] = 'On'
                $blocked = Get-Launch $hw $limited
                if ($blocked.Env.JAXE_ANR -or $blocked.Env.JAXE_FRAME_GENERATOR -eq 'anr') { throw "ANR escaped $guard" }
            }
            [void](Start-Game $s $hw)
            if ($env:JAXE_ANR -or $env:JAXE_FRAME_GENERATOR -eq 'anr' -or 'game: frame_generation = off' -notin $runs[-1] -or
                'game: upscaler_sharpening = 1' -notin $runs[-1]) {
                throw 'Missing SDK did not fall back'
            }
            [void][IO.Directory]::CreateDirectory("$Bin\anr\programs")
            [IO.File]::WriteAllText("$Bin\anr\path_table.json", '{}')
            [IO.File]::WriteAllText("$Bin\anr\anr.dll", 'inert fixture')
            $hashFile = ${function:Get-Sha256}
            function Get-Sha256($path) {
                if ($path -eq "$Bin\anr\anr.dll") { return '0e0ced1f3478ab19bc9285a57acace6ef1be29283011ecec486aac61e0a1b6f8' }
                & $hashFile $path
            }
            [void](Start-Game $s $hw)
            if ($env:JAXE_ANR -ne 'rr' -or $env:JAXE_FRAME_GENERATOR -ne 'anr' -or $env:JAXE_FRAME_GENERATION -ne '6x' -or
                'game: frame_gen = default' -notin $runs[-1] -or 'game: upscaler_sharpening = 0.2' -notin $runs[-1]) {
                throw 'ANR did not reach the child settings'
            }
            $s.Upscaler = 'FSR'
            $s.FrameGen = 'Off'
            $s.AmdNrEnabled = 'Off'
            [void](Start-Game $s $hw)
            if ($env:JAXE_ANR -or $env:JAXE_FRAME_GENERATOR -eq 'anr') { throw 'Native ANR persisted after deselection' }
            'PASS native ANR Play, missing SDK, offline guards and stock fallback'
        }
        $s.Upscaler = 'DittoSR (Experimental)'
        $s.FsrVersion = '4.1 (FSR 4)'
        $s.UpscaleQuality = 'Balanced'
        [void][IO.Directory]::CreateDirectory("$Root\optiscaler")
        Copy-Item -LiteralPath "$PSScriptRoot\..\release\optiscaler\OptiScaler.ini" -Destination "$Root\optiscaler"
        [IO.File]::WriteAllText("$Root\optiscaler\OptiScaler.dll", 'inert proxy')
        [void](Start-Game $s $hw)
        if (!($runs[-1] -match 'DittoSR unavailable') -or 'game: frame_gen = off' -notin $runs[-1] -or
            'game: fsr_version = 3.1' -notin $runs[-1] -or (Test-Path -LiteralPath "$Bin\winmm.dll")) { throw 'Missing DittoSR did not fall back to FSR alone' }
        if ($env:JAXE_UPSCALER_VARIANT) { throw 'Missing DLL kept a provider label' }
        $folder = "$Bin\OptiScaler\custom\DittoSR\ffx"
        [void][IO.Directory]::CreateDirectory($folder)
        $provider = "$folder\amd_fidelityfx_dx12.dll"
        [IO.File]::WriteAllText($provider, 'inert provider')
        $DittoSrHash = Get-Sha256 $provider
        [void](Start-Game $s $hw)
        if ('JAXE_UPSCALER=fsr' -notin $runs[-1] -or 'game: upscaler_mode = balanced' -notin $runs[-1] -or
            'Dx12Upscaler=DittoSR' -cnotin [IO.File]::ReadAllLines("$Bin\OptiScaler.ini") -or
            [IO.File]::ReadAllText("$Bin\winmm.dll") -ne 'inert proxy') { throw 'Play did not configure DittoSR' }
        if ($env:JAXE_UPSCALER_VARIANT -ne 'dittosr' -or $env:JAXE_UPSCALER_MODULE -ne $provider) { throw 'Play lost the DittoSR overlay identity' }
        $s.Upscaler = 'FSR 4.1.2 Lite (Experimental)'
        [void](Start-Game $s $hw)
        if ($env:JAXE_UPSCALER_VARIANT -ne 'lite' -or $env:JAXE_UPSCALER_MODULE -ne "$Bin\winmm.dll") { throw 'Play lost Lite' }
        $s.Upscaler = 'FSR'
        [void](Start-Game $s $hw)
        if ($env:JAXE_UPSCALER_VARIANT -or $env:JAXE_UPSCALER_MODULE) { throw 'Stale upscaler on return to stock' }
        if ('game: fsr_version = 4.1' -notin $runs[-1] -or (Test-Path -LiteralPath "$Bin\winmm.dll") -or
            (Test-Path -LiteralPath "$Bin\OptiScaler.ini") -or !(Test-Path -LiteralPath $provider)) { throw 'Play did not restore saved FSR' }
        $hw = $hw.Clone()
        $hw.Gen = 'RDNA3'
        $hw.Gpu = 'RX 7800 XT'
        $hw.IsAMD = $true
        $s.Upscaler = 'NoExcuse-SR'
        $s.NoExcuseMode = 'Quality'
        [void](Start-Game $s $hw)
        if (!($runs[-1] -match 'NoExcuse-SR unavailable') -or ($runs[-1] -match 'NoExcuse-SR requested') -or
            $env:JAXE_UPSCALER_VARIANT -or (Test-Path "$Bin\winmm.dll")) { throw 'Play did not fall back without NoExcuse-SR' }
        $stock = "$Bin\fsr"
        $nx = "$Bin\OptiScaler\custom\NoExcuse-SR\ffx"
        $fp8 = "$Bin\fsr-exact\rx9000"
        foreach ($folder in $nx,$stock,$fp8) { [void][IO.Directory]::CreateDirectory($folder) }
        foreach ($part in 'loader','framegeneration','upscaler') {
            $file = "amd_fidelityfx_$($part)_dx12.dll"
            [IO.File]::WriteAllText("$stock\$file", $part)
            [IO.File]::WriteAllText("$fp8\$file", $part)
        }
        $StockFsr412Hash = Get-Sha256 "$stock\$file"
        [IO.File]::WriteAllText("$nx\$file", 'external provider')
        $NoExcuseHash = Get-Sha256 "$nx\$file"
        Copy-Item -LiteralPath "$stock\$file" -Destination "$nx\amd_fidelityfx_upscaler_dx12_orig.dll"
        $data = [byte[]]::new(105)
        [Buffer]::BlockCopy([int[]]@(0x33523446,2,1,0,0,0,0,1,104),0,$data,0,36)
        [IO.File]::WriteAllBytes("$nx\fsr412_rdna3_opt.bin",$data)
        [void](Start-Game $s $hw)
        if ($env:JAXE_UPSCALER_VARIANT -ne 'noexcuse' -or $env:JAXE_UPSCALER_MODULE -ne "$nx\$file" -or
            $env:JAXE_FSR_PATH -ne $stock -or 'Dx12Upscaler=NoExcuse-SR' -cnotin [IO.File]::ReadAllLines("$Bin\OptiScaler.ini")) {
            throw 'Play lost NoExcuse-SR'
        }
        $int8 = "$Bin\fsr-exact\rx7000"
        [void][IO.Directory]::CreateDirectory($int8)
        foreach ($part in 'loader','framegeneration') {
            Copy-Item -LiteralPath "$stock\amd_fidelityfx_$($part)_dx12.dll" -Destination $int8
        }
        [IO.File]::WriteAllText("$int8\$file", 'verified INT8')
        $NativeFsrHashes.rx7000 = Get-Sha256 "$int8\$file"
        foreach ($pick in 'Profile','FSR 4 INT8 Exact (RX 6000/7000)','FSR') {
            $s.Upscaler = $pick
            [void](Start-Game $s $hw)
            if ($pick -like '*INT8*') {
                if ($env:JAXE_FSR_PATH -ne $int8 -or $env:JAXE_UPSCALER_VARIANT -ne 'exact' -or
                    $env:JAXE_UPSCALER_MODULE -ne "$int8\$file" -or 'game: fsr_version = 4.1' -notin $runs[-1]) { throw 'Play lost INT8 Exact' }
            } elseif ($env:JAXE_FSR_PATH -ne $stock -or $env:JAXE_UPSCALER_VARIANT -or $env:JAXE_UPSCALER_MODULE) {
                throw "Play leaked a modified provider into $pick"
            }
        }
        $s.Upscaler = 'NoExcuse-SR'
        [void](Start-Game $s $hw)
        $hw.Gen = 'RDNA4'
        $hw.Gpu = 'RX 9070 XT'
        $s.Upscaler = 'FSR 4 FP8 Exact (RX 9000)'
        [IO.File]::WriteAllText("$fp8\$file", 'verified FP8')
        [IO.File]::WriteAllText("$Root\fp8-exact.sha256", (Get-Sha256 "$fp8\$file"))
        [void](Start-Game $s $hw)
        if ($env:JAXE_UPSCALER_VARIANT -ne 'fp8-exact' -or $env:JAXE_UPSCALER_MODULE -ne "$fp8\$file" -or
            $env:JAXE_FSR_PATH -ne $fp8 -or (Test-Path "$Bin\winmm.dll")) { throw 'Play did not switch from NoExcuse-SR to native FP8' }
        [IO.File]::AppendAllText("$fp8\$file", 'changed')
        [void](Start-Game $s $hw)
        if ($env:JAXE_UPSCALER_VARIANT -or $env:JAXE_UPSCALER_MODULE -or $env:JAXE_FSR_PATH -ne $stock -or
            !($runs[-1] -match 'FP8 Exact missing or unverified')) { throw 'Play kept a stale FP8 path or overlay' }
        'PASS Play with a separate NoExcuse-SR installation, native FP8 and fallback to stock'
        . "$PSScriptRoot\..\release\launcher\noexcuse-fg.ps1"
        $s.Upscaler = 'FSR'
        $s.FrameGen = 'NoExcuse-FG (OptiScaler)'
        [void](Start-Game $s $hw)
        if (!($runs[-1] -match 'NoExcuse-FG unavailable') -or 'game: frame_gen = off' -notin $runs[-1] -or
            $env:JAXE_FRAME_GENERATION -or $env:JAXE_FG_ROUTE) { throw 'Missing NoExcuse-FG must leave generation off' }
        $fgDir = Get-NoExcuseFgFolder -Create
        $FgCoreHash = Get-Sha256 "$stock\$FgDll"
        [IO.File]::Copy("$stock\$FgDll", "$fgDir\fsr402_core.dll")
        [IO.File]::WriteAllText("$fgDir\$FgDll", 'fixture')
        [IO.File]::WriteAllText("$fgDir\jaxe-fg.txt", "v2.3.4 $('a'*64) $(Get-Sha256 "$fgDir\$FgDll")")
        [void](Start-Game $s $hw)
        if ($env:JAXE_FRAME_GENERATOR -ne 'fsr' -or $env:JAXE_FRAME_GENERATION -ne '2x' -or
            $env:JAXE_FSR_FG_SWAPCHAIN -ne '1' -or $env:JAXE_EVEN_PACING -or $env:JAXE_XESS_FG -or
            $env:JAXE_FG_ROUTE -ne 'noexcuse-fg' -or $env:JAXE_FG_MODULE -ne "$fgDir\$FgDll" -or
            'game: frame_gen = default' -notin $runs[-1]) { throw 'Play lost NoExcuse-FG input or overlay' }
        $config = [IO.File]::ReadAllLines("$Bin\OptiScaler.ini")
        foreach ($line in 'Enabled=true','FGInput=fsrfg','FGOutput=fsrfg','Provider=NoExcuse-FG','LoadAsiPlugins=false','UseFfxInputs=true') {
            if ($line -cnotin $config) { throw "NoExcuse-FG missing $line" }
        }
        $s.Multiplayer = 'On'
        if ((Get-Launch $hw $s).Opti) { throw 'Multiplayer enabled NoExcuse-FG' }
        $s.Multiplayer = 'Off'
        $s.AmdNrEnabled = 'On'
        $s.AmdNrFgMode = 'XeFG 6x'
        $pick = Get-Launch $hw $s
        if ($pick.Opti.Mode -ne 'noexcuse-fg' -or $pick.AmdNr -or $pick.Env.JAXE_XESS_FG) { throw 'Stale AMD-NR displaced NoExcuse-FG' }
        $s.AmdNrEnabled = 'Off'
        $s.AmdNrFgMode = 'Off'
        $prior = $s.Extra
        foreach ($switch in 'JAXE_DRIVE_BENCH=1','JAXE_XESS_FG=2','JAXE_FSR_FG_SWAPCHAIN=0') {
            $s.Extra = "$prior;$switch"
            if ((Get-Launch $hw $s).Opti) { throw "NoExcuse-FG ignored $switch" }
        }
        $s.Extra = $prior
        $other = $hw.Clone(); $other.IsAMD = $false
        if ((Get-Launch $other $s).Opti) { throw 'Non-AMD device enabled NoExcuse-FG' }
        $s.FrameGen = 'Off'
        [void](Start-Game $s $hw)
        if ($env:JAXE_FG_ROUTE -or $env:JAXE_FSR_FG_SWAPCHAIN -or [IO.File]::Exists("$Bin\winmm.dll") -or
            ![IO.File]::Exists("$fgDir\$FgDll")) { throw 'NoExcuse-FG opt-out did not restore Off' }
        $s.FrameGen = 'NoExcuse-FG (OptiScaler)'
        [IO.File]::WriteAllText("$Bin\OptiScaler.ini", 'manual')
        [void](Start-Game $s $hw)
        if ($env:JAXE_FG_ROUTE -or $env:JAXE_FRAME_GENERATION -or
            [IO.File]::ReadAllText("$Bin\OptiScaler.ini") -ne 'manual') { throw 'Manual OptiScaler displaced' }
        [IO.File]::Delete("$Bin\OptiScaler.ini")
        'PASS Play NoExcuse-FG swap chain, manual configuration and opt-out'
        $hw.Gen = 'RDNA3'
        $hw.Gpu = 'RX 7800 XT'
        foreach ($fg in 'XeSS 3x (OptiScaler)','ANR 2x (OptiScaler)','XeSS 2x','FSR 2x','Off') {
            $s.FrameGen = $fg
            [void](Start-Game $s $hw)
            if ($fg -like 'ANR*') {
                if ($env:JAXE_FG_ROUTE -ne 'anr' -or $env:JAXE_FG_MODULE -notlike '*\dlssg\nvngx_dlssg.dll') { throw 'ANR provider lost' }
            } elseif ($fg -like '*OptiScaler*') {
                if ($env:JAXE_FG_ROUTE -ne 'xefg-opti' -or $env:JAXE_FG_MODULE -ne "$Bin\winmm.dll") { throw 'XeFG proxy lost' }
            } elseif ($env:JAXE_FG_ROUTE -or $env:JAXE_FG_MODULE -or $env:JAXE_FG_LABEL) { throw "Stale FG label for $fg" }
        }
        function Get-Anr { $false }
        $s.FrameGen = 'ANR 2x (OptiScaler)'
        [void](Start-Game $s $hw)
        if ($env:JAXE_FRAME_GENERATOR -ne 'fsr' -or $env:JAXE_FG_ROUTE -or $env:JAXE_FG_LABEL) { throw 'ANR label survived fallback to FSR' }
        $s.FrameGen = 'Off'
        'PASS Play fallback, DittoSR, Lite, stock FSR and independent frame generation routes'
    }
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
