# jaxe launcher: picks a profile (High end or Low end), writes the game's settings, runs the game.
# Settings live in jaxe.ini beside this file; every run writes logs\run-<time>.log and logs\settings-<time>.txt.
param([switch]$NoGui, [int]$Tune = 0, [switch]$Benchmark)
$ErrorActionPreference = 'Stop'
# TLS 1.2 for every request from the start: the update check ran before any download set it, and on PCs where
# Windows PowerShell still offers only old TLS the server dropped it ("The underlying connection was closed").
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }
# The .cmd starts PowerShell in a visible console with -NoExit, so that if anything fails before the
# window opens the error stays on screen. Once this script runs, hide that console.
Add-Type -Namespace jaxeLauncher -Name Con -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int c);'
if (-not $NoGui) { [void][jaxeLauncher.Con]::ShowWindow([jaxeLauncher.Con]::GetConsoleWindow(), 0) }
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$Root = $PSScriptRoot
$Bin = Join-Path $Root 'bin'
$Exe = Join-Path $Bin 'jaxe.exe'
$Ini = Join-Path $Root 'jaxe.ini'
$Repo = 'MrEikka/jaxe'
$MirrorRepo = 'JaxeMaster/Jaxe'  # GitHub: where updates are checked for and downloaded from

# The title's executable and title ID come from the game folder's own MicrosoftGame.Config, so any title
# folder the player picks works; nothing title-specific is written here.
function Read-TitleInfo($dir) {
    $cfg = if ($dir) { Join-Path $dir 'MicrosoftGame.Config' } else { $null }
    if (-not $cfg -or -not (Test-Path -LiteralPath $cfg)) { return $null }
    $text = Get-Content -LiteralPath $cfg -Raw
    $exe = [regex]::Match($text, '<Executable\s+Name="([^"]+)"').Groups[1].Value
    $id = [regex]::Match($text, '<TitleId>\s*([0-9A-Fa-f]+)\s*</TitleId>').Groups[1].Value
    if (-not $exe) { return $null }
    [pscustomobject]@{ Exe = $exe; TitleId = $id.ToUpper() }
}
$GameExeName = ''
$TitleId = ''
function Set-Title($dir) {
    $t = Read-TitleInfo $dir
    if ($t) { $script:GameExeName = $t.Exe; $script:TitleId = $t.TitleId }
    [bool]$t
}
$Version = if (Test-Path "$Root\version.txt") { $v = (Get-Content "$Root\version.txt" -Raw).Trim(); if ($v -eq '2026.12.09.1') { '2026.12.09.2' } else { $v } } else { '2026.12.09.2' }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') { [Windows.Forms.MessageBox]::Show($text, 'jaxe', $buttons, $icon) }
# The Detail page marks the top quality choice with a star (U+2605); the game and the saved values never see it.
function Remove-Star($v) { ([string]$v) -replace ('^' + [char]0x2605 + '\s*'), '' }

function Get-Hardware {
    $gpus = @(Get-CimInstance Win32_VideoController | Where-Object { $_.Name -match 'AMD|Radeon|NVIDIA|GeForce|Intel.*Arc' -and $_.Name -notmatch 'Graphics$' })
    if (-not $gpus) { $gpus = @(Get-CimInstance Win32_VideoController) }
    $gpu = $gpus | Select-Object -First 1
    $name = $gpu.Name
    # Real VRAM size: Win32_VideoController caps at 4 GB, the driver key has the 64-bit value.
    $vram = 0
    Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ErrorAction SilentlyContinue | ForEach-Object {
        $p = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue
        $v = $p.'HardwareInformation.qwMemorySize'
        if ($p.DriverDesc -eq $name -and $v -and [uint64]$v -gt $vram) { $vram = [uint64]$v }
    }
    if (-not $vram -and $gpu.AdapterRAM) { $vram = [uint64]$gpu.AdapterRAM }
    $gen = switch -Regex ($name) {
        'RX\s*9\d{3}' { 'RDNA4' } 'RX\s*7\d{3}' { 'RDNA3' } 'RX\s*6\d{3}' { 'RDNA2' } 'Radeon\s*(8\d{2}0S|8\d0M)' { 'RDNA3.5' } default { 'Other' }
    }
    [pscustomobject]@{
        Gpu = $name; Gen = $gen
        VramGB = [math]::Round($vram / 1GB)
        RamGB = [math]::Round((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
        Threads = [Environment]::ProcessorCount
        Cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name.Trim()
    }
}

$Defaults = [ordered]@{
    GameDir = ''; Profile = 'Auto'; Console = 'Profile'; Resolution = 'Profile'; Upscaler = 'Profile'; UpscaleQuality = 'Profile'
    FrameRate = 'Profile'; FrameGen = 'Off'; AntiLag = 'Off'; CrashFix = 'Auto'; Compile = 'Smooth'; ModMenu = 'On'; Window = 'Borderless'
    AutoHideHelp = 'Off'; ShowUltraPill = 'Off'; Controls = 'Auto'; Overlay = 'Off'; Intro = 'Skip'; Ultrawide = 'Off'; Prompts = 'Auto'; FirstPerson = 'Off'; Hdr = 'Off'; FsrVersion = 'Auto'; RayTracing = 'Profile'; CrashData = 'Off'; Extra = ''; Shortcut = ''; CacheDir = ''; SmoothOnce = ''; Theme = 'Purple'; Language = 'English'; UiScale = 'Auto'; CrashSeen = ''; StreamBudget = 'Auto'; Vignette = 'Off'; CompileThreads = 'Auto'; WaveWidth = 'Auto'; Multiplayer = 'Off'; DepthOfField = 'Off'; Ultimate = 'On'; Mods = 'On'; ShaderOptSeen = ''; Kerosene = 'Off'
    D_texture_detail = 'Profile'; D_texture_streaming_quality = 'Profile'; D_lod_scale = 'Profile'; D_grass_lod = 'Profile'; D_small_cull_threshold = 'Profile'; D_directional_shadow_quality = 'Profile'; D_reflection_quality = 'Profile'; D_global_illumination_quality = 'Profile'; D_volumetrics_quality = 'Profile'; D_particle_quality = 'Profile'; D_hair_gpu_memory_budget = 'Profile'; D_rt_directional_shadows = 'Profile'; D_rt_dynamic_shadows = 'Profile'; D_motion_blur = 'Profile'; D_upscaler_sharpening = 'Profile'; D_exposure = 'Profile'
}

# Shader and pipeline cache: one shared folder for every jaxe install and version (%LOCALAPPDATA%\jaxe\cache, where
# most Windows programs keep caches). Entries are named by a hash of the translator that made them, so versions
# share what did not change and never read another's. An install's old cache\ moves there once; a shipped
# cache-pack\ (the release's precompiled shaders and pipeline lists) is merged in once per version.
$Cache = Join-Path $env:LOCALAPPDATA 'jaxe\cache'
# Moves (or, across drives, copies) a cache tree into the shared one. On one drive: folder renames, instant. Across
# drives: robocopy in a window of its own showing progress, so this window never freezes on gigabytes.
function Merge-Tree($from, $to, $move) {
    New-Item -ItemType Directory -Force $to | Out-Null
    $same = ([IO.Path]::GetPathRoot($from)) -eq ([IO.Path]::GetPathRoot($to))
    if ($same -and $move) {
        foreach ($item in Get-ChildItem -LiteralPath $from -Force) {
            $dest = Join-Path $to $item.Name
            if (-not (Test-Path -LiteralPath $dest)) { Move-Item -LiteralPath $item.FullName $dest; continue }
            if ($item.PSIsContainer) { [void](Merge-Tree $item.FullName $dest $true) }
        }
        Remove-Item -LiteralPath $from -Recurse -Force -ErrorAction SilentlyContinue
        return $true
    }
    $flags = if ($move) { '/MOVE' } else { '/XO' }
    $p = Start-Process robocopy -ArgumentList "`"$from`"", "`"$to`"", '/E', $flags, '/MT:8', '/R:1', '/W:1', '/NFL', '/NDL' -PassThru -Wait
    $p.ExitCode -lt 8
}
function Initialize-Cache {
    New-Item -ItemType Directory -Force $Cache | Out-Null
    $old = Join-Path $Root 'cache'
    # An install in %LOCALAPPDATA%\jaxe has the shared cache as its own cache folder: moving it into itself
    # deleted the whole cache at every start (minutes of compiling, nothing kept).
    $isShared = [IO.Path]::GetFullPath($old).TrimEnd('\') -ieq [IO.Path]::GetFullPath($Cache).TrimEnd('\')
    # On another drive: used where it is (made the cache folder) instead of copying gigabytes across drives, which
    # sat at 0% for minutes and, left unfinished, started again at every start.
    $otherDrive = ([IO.Path]::GetPathRoot($old)) -ne ([IO.Path]::GetPathRoot($Cache))
    # (Only while the shared cache has no pipelines yet: one with them is kept, so nothing compiled is lost.)
    $sharedHas = Test-Path -LiteralPath (Join-Path $Cache 'pipelines\created-pipelines.bin')
    $oldNonEmpty = (Test-Path -LiteralPath $old) -and [bool](Get-ChildItem -LiteralPath $old -Force -ErrorAction SilentlyContinue | Select-Object -First 1)
    if (-not $isShared -and $otherDrive -and -not $sharedHas -and -not $s.CacheDir -and $oldNonEmpty) {
        $script:Cache = $old; $s.CacheDir = $old; Save-Settings $s
    } elseif (-not $isShared -and (Test-Path -LiteralPath $old)) {
        if ($f) { $f.Hide() }
        [void](Merge-Tree $old $Cache $true)
        if ($f) { $f.Show() }
    }
    $pack = Join-Path $Root 'cache-pack'
    $stamp = Join-Path $Cache "pack-merged-$Version.txt"
    if ((Test-Path -LiteralPath $pack) -and -not (Test-Path -LiteralPath $stamp)) {
        if ($f) { $f.Hide() }
        if (Merge-Tree $pack $Cache $false) { Set-Content -LiteralPath $stamp (Get-Date -Format s) }
        if ($f) { $f.Show() }
    }
}
function Load-Settings {
    $s = [ordered]@{}; foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
    if (Test-Path -LiteralPath $Ini) { Get-Content -LiteralPath $Ini | Where-Object { $_ -match '^(\w+)=(.*)$' } | ForEach-Object { if ($s.Contains($Matches[1])) { $s[$Matches[1]] = $Matches[2] } } }
    if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }
    if (-not $s.GameDir) {
        foreach ($d in @((Split-Path $Root), $Root)) { if (Read-TitleInfo $d) { $s.GameDir = $d; break } }
    }
    [void](Set-Title $s.GameDir)
    # Smooth is the default (with Complete, pipelines the game meets the first time stop the frame until made, which
    # players read as lag): every install moves to Smooth once; picking Complete again stays.
    # Crash data costs frame rate (a marker before every draw; ~13% measured elsewhere) and many turned it on for a
    # crash report: it goes back Off once, to be picked only to catch a crash.
    # Global illumination at ultra speckles reflections with purple, green and blue dots: not offered, and a saved
    # ultra goes to high.
    # Scripted pad presses are the Tune benchmark's alone: one left in the switches (a Tune ended early) would press
    # A by itself in play.
    if (-not $NoGui) { $s.Extra = (@(($s.Extra -split ';') | Where-Object { $_ -and $_ -notmatch '^\s*JAXE_INPUT_SCRIPT=' }) -join ';') }
    if ($s.D_global_illumination_quality -eq 'ultra') { $s.D_global_illumination_quality = 'high' }
    if ($s.SmoothOnce -notin '3', '4') { $s.Compile = 'Smooth'; $s.CrashData = 'Off'; $s.SmoothOnce = '3' }
    # Once more for the new defaults: frame generation off, and the profile's picture (FSR 4/3.1 at
    # native size, anti-aliasing only, instead of the game's own upscaler, which looked blurry).
    if ($s.SmoothOnce -ne '4') {
        $s.FrameGen = 'Off'; $s.Upscaler = 'Profile'; $s.UpscaleQuality = 'Profile'; $s.Resolution = 'Profile'
        $s.SmoothOnce = '4'
        if ($NoGui -and (Test-Path -LiteralPath $Ini)) { Save-Settings $s }
    }
    $s
}
function Save-Settings($s) { if ($s.Contains('_Bench')) { return }; if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }; $s.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" } | Set-Content $Ini -Encoding UTF8 }

# The game's own graphics settings each profile writes into data\<title id>\settings.ini (`default`: the title's
# own value). High end: the title's own Series X settings, ray tracing included: the picture of the reference run.
# Low end: what lowered memory and GPU time on 8 GB cards / 16 GB RAM (world detail 0.5 was +2.4 fps with clean
# ground; small objects culled sooner; lower-cost shadows, volumetrics, reflections, particles and hair).
$GameKeys = 'texture_detail', 'lod_scale', 'grass_lod', 'small_cull_threshold', 'volumetrics_quality', 'directional_shadow_quality',
    'reflection_quality', 'particle_quality', 'hair_gpu_memory_budget', 'texture_streaming_quality',
    'rt_directional_shadows', 'rt_local_shadows', 'rt_lod_light_shadows', 'rt_dynamic_shadows', 'bvh_quality', 'global_illumination_quality',
    'motion_blur', 'upscaler_sharpening', 'taa'
# High end: the console's detail, draw distance included (0.5 in 07.2 measured within noise, 48.0 vs 47.2 fps, and
# players saw textures and buildings flip between low and high detail).
$HighGame = @{}
$LowGame = @{
    texture_detail = '1 level down'; lod_scale = '0.5'; grass_lod = '0.25'; small_cull_threshold = '2'
    volumetrics_quality = 'low'; directional_shadow_quality = 'low'; reflection_quality = 'low'; particle_quality = 'low'
    hair_gpu_memory_budget = 'low'; texture_streaming_quality = 'low'
    # Global illumination medium: at low the bounce lighting flickered (testers: zero flicker at medium).
    global_illumination_quality = 'medium'
    # Ray-traced shadows stay as the game's: with those of moving things and far lights off, the fallback shadows
    # flickered on bridges and overpasses with the camera still (still-camera test, under 1 fps difference).
}

# Ultra (maxed PC): Series X base with every Detail setting at its top safe value. Global illumination stays high: at ultra it
# speckles the reflections with coloured dots.
$UltraGame = @{
    texture_detail = 'full'; lod_scale = '1.5'; grass_lod = '1.5'; small_cull_threshold = '0'; rt_dynamic_shadows = 'on'
    texture_streaming_quality = 'ultra'; directional_shadow_quality = 'ultra'; reflection_quality = 'ultra'
    volumetrics_quality = 'ultra'; particle_quality = 'ultra'; hair_gpu_memory_budget = 'ultra'; rt_directional_shadows = 'ultra'
    global_illumination_quality = 'high'
}

# Auto: Low end below 12 GB of video memory or 24 GB of RAM.
# Detect best settings: the PC's card, memory and processor to one of the tiers below, from player logs so far.
# - Card memory decides most: past the card's budget the game spills into system RAM and the frame rate halves.
#   12 GB and less cards ran at 10-25 fps on High end and fine on Low end; 16 GB+ hold High end.
# - System RAM: 16 GB PCs (with a browser and Discord open) need Low end; 24 GB+ hold High end.
# - RX 6000 (RDNA2): FSR 4 runs on the driver's fallback path there and costs more, so it renders smaller (Quality).
# - Laptop cards (RX ...M/S) and 6-thread processors: Low end, 40 fps cap for even pacing (the processor is the limit
#   in busy streets: 13-18 fps at 8-11k draws on a 6-core).
# Returns the settings to apply and one line per reason.
function Get-AutoSettings($hw) {
    $set = [ordered]@{ FrameGen = 'Off'; AntiLag = 'On'; Compile = 'Smooth'; CrashFix = 'Auto'; CrashData = 'Off'; Window = 'Borderless'
        Console = 'Profile'; Resolution = 'Profile'; Upscaler = 'Profile'; UpscaleQuality = 'Profile'; FrameRate = 'Profile'; FsrVersion = 'Auto'; StreamBudget = 'Auto' }
    $why = @()
    $laptop = $hw.Gpu -match 'RX\s*\d{4}\s*M\b|Radeon\s*\d{3}M|8\d0M'
    $low = $hw.VramGB -lt 12 -or $hw.RamGB -lt 24 -or $laptop
    $set.Profile = if ($low) { 'Low end' } else { 'High end' }
    if ($hw.VramGB -lt 12) { $why += "$($hw.VramGB) GB graphics memory: Low end (High end needs 12 GB+)" }
    if ($hw.RamGB -lt 24) { $why += "$($hw.RamGB) GB RAM: Low end (High end needs 24 GB+)" }
    if ($laptop) { $why += 'Laptop graphics: Low end' }
    if (-not $low) {
        if ($hw.Gen -eq 'RDNA2' -or $hw.VramGB -lt 16) { $set.UpscaleQuality = 'Quality'; $why += "$(if ($hw.Gen -eq 'RDNA2') { 'RX 6000' } else { "$($hw.VramGB) GB card" }): High end, FSR Quality (renders at 2/3 size)" }
        else { $why += "$($hw.Gen) with $($hw.VramGB) GB and $($hw.RamGB) GB RAM: High end, FSR at native size (sharpest)" }
    }
    if ($hw.Threads -lt 12) { $set.FrameRate = '40'; $why += "$($hw.Threads) processor threads: 40 fps cap (even frame pacing)" }
    $mh = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Height
    if ($mh -lt 1080) { $set.Resolution = 'Monitor'; $why += "Monitor ${mh}p: renders at the monitor's size" }
    $why += 'Anti-Lag 2 on, frame generation off, smooth shader compiles'
    [pscustomobject]@{ Set = $set; Why = $why }
}

# Tune for a frame rate: the profile picked stays, and so does the picture (1080p, FSR 4 at native size: anti-aliasing
# only, Anti-Lag 2); the game runs once per step with less world detail each time (draw distance, grass, small
# objects: what the processor draws each frame; then shadows and reflections), each time loading into the world with
# the camera turning (the busiest view), uncapped. Kept: the most detailed step that reaches the target, else the
# step closest to it. The game restarts between steps: the settings it reads at start can't change while it runs.
# About 3 to 4 minutes a step.
$TuneSteps = @(
    @{ N = "the profile's detail" },
    @{ N = 'draw distance 0.75, grass 0.5'; D_lod_scale = '0.75'; D_grass_lod = '0.5' },
    @{ N = 'draw distance 0.75, grass 0.25, small objects 2'; D_lod_scale = '0.75'; D_grass_lod = '0.25'; D_small_cull_threshold = '2' },
    @{ N = 'draw distance 0.5, grass 0.25, small objects 4'; D_lod_scale = '0.5'; D_grass_lod = '0.25'; D_small_cull_threshold = '4' },
    @{ N = 'as above, shadows and reflections medium'; D_lod_scale = '0.5'; D_grass_lod = '0.25'; D_small_cull_threshold = '4'; D_directional_shadow_quality = 'medium'; D_reflection_quality = 'medium' },
    @{ N = 'as above, FSR Quality (renders at 2/3 size)'; D_lod_scale = '0.5'; D_grass_lod = '0.25'; D_small_cull_threshold = '4'; D_directional_shadow_quality = 'medium'; D_reflection_quality = 'medium'; UpscaleQuality = 'Quality' }
)

function Measure-RunFps($err, $from) {
    $v = @()
    foreach ($line in [IO.File]::ReadAllLines($err)) {
        $line = $line -replace "$([char]27)\[[0-9;]*m", ''
        if ($line -match '(\d\d:\d\d:\d\d)\.\d+Z.*host: ([\d.]+) fps, .*?, (\d+) draws/frame' -and [int]$Matches[3] -ge 1500) {
            $t = [TimeSpan]::Parse($Matches[1])
            if ($null -eq $from) { $from = $t }
            if (($t - $from).TotalSeconds -ge 40) { $v += [double]$Matches[2] }
        }
    }
    if ($v.Count -lt 8) { return $null }
    $v = $v | Sort-Object; $v[[int]($v.Count / 2)]
}

function Invoke-Tune($target) {
    if (-not (Test-Ready $s)) { return }
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not $script:Tune -and (Show-Msg "BENCHMARK: this runs the game as a test, not to play.`n`nThe game starts and closes by itself up to $($TuneSteps.Count) times (about 3-4 minutes each, so up to 25 minutes). Each time it presses through the menus, loads your save and turns the camera around the busiest view, to find the most world detail that holds $target fps on this PC (your profile, 1080p and FSR 4 anti-aliasing stay).`n`nDon't touch the mouse, keyboard or controller until the result shows. Start?" 'YesNo' 'Warning') -ne 'Yes') { return }
    $keep = @{}; foreach ($k in @($s.Keys)) { $keep[$k] = $s[$k] }
    $script = Join-Path $env:TEMP 'jaxe-tune-input.txt'
    # A presses through the start screens (as the test runs: press to start, Continue), then the camera turns.
    Set-Content -LiteralPath $script -Value @('45s press A', '60s press A', '75s press A', '90s press A', '20s stick r 0.6 0') -Encoding ASCII
    $results = @(); $chosen = $null; $best = $null; $bestFps = 0
    if ($f) { $f.Hide() }
    try {
        foreach ($st in $TuneSteps) {
            foreach ($k in $keep.Keys) { $s[$k] = $keep[$k] }
            foreach ($k in @($s.Keys)) { if ($k -like 'D_*') { $s[$k] = 'Profile' } }
            $s.Resolution = '1080p'; $s.Upscaler = 'FSR'; $s.UpscaleQuality = 'Native'; $s.FsrVersion = 'Auto'
            foreach ($k in $st.Keys) { if ($k -ne 'N') { $s[$k] = $st[$k] } }
            $s.FrameRate = 'Uncapped'; $s.FrameGen = 'Off'
            $s.Extra = (@($keep.Extra, "JAXE_INPUT_SCRIPT=$script") | Where-Object { $_ }) -join ';'
            $p = Start-Game $s $hw
            if (-not $p) { break }
            Start-Sleep -Seconds 3
            $err = (Get-ChildItem "$Root\logs\run-*.log.err" | Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
            # Up to 6 minutes to the world (a first start compiles), then 100 s of it.
            $inWorld = $null; $t0 = Get-Date
            while (-not $p.HasExited -and ((Get-Date) - $t0).TotalMinutes -lt 7) {
                Start-Sleep -Seconds 5
                if (-not $inWorld -and (Select-String -LiteralPath $err -Pattern ', (\d{4,}) draws/frame' -Quiet)) { $inWorld = Get-Date }
                if ($inWorld -and ((Get-Date) - $inWorld).TotalSeconds -ge 100) { break }
            }
            if (-not $p.HasExited) { [void]$p.CloseMainWindow(); if (-not $p.WaitForExit(25000)) { Stop-Process -Id $p.Id -Force } }
            $fps = Measure-RunFps $err $null
            $results += "$($st.N): $(if ($fps) { "$fps fps" } else { 'no reading' })"
            if ($fps -and (-not $best -or $fps -gt $bestFps)) { $best = $st; $bestFps = $fps }
            if ($fps -and $fps -ge $target) { $chosen = $st; break }
        }
    } finally {
        foreach ($k in $keep.Keys) { $s[$k] = $keep[$k] }
        Remove-Item -LiteralPath $script -Force -ErrorAction SilentlyContinue
        if ($f) { $f.Show() }
    }
    $last = if ($chosen) { $chosen } elseif ($best) { $best } else { $TuneSteps[0] }
    foreach ($k in @($s.Keys)) { if ($k -like 'D_*') { $s[$k] = 'Profile' } }
    $s.Resolution = '1080p'; $s.Upscaler = 'FSR'; $s.UpscaleQuality = 'Native'
    foreach ($k in $last.Keys) { if ($k -ne 'N') { $s[$k] = $last[$k] } }
    $s.FrameRate = "$target"
    if ($boxes) { foreach ($k in @($boxes.Keys)) { Set-Val $k } }
    # The window's boxes show the tuned values too: Show-Tier (and closing the launcher) read the boxes back into
    # the settings, and stale boxes put the old values back over the tuned ones (testers: "doesn't save").
    if ($boxes) { foreach ($k in @($boxes.Keys)) { if ($s.Contains($k)) { Set-Val $k } } }
    Save-Settings $s; Show-Tier
    $head = if ($chosen) { "Kept: $($chosen.N) (reaches $target fps)." } else { "No step reached $target fps; kept the closest: $($last.N) ($bestFps fps)." }
    $report = "$head`n`n" + ($results -join "`n")
    Set-Content -LiteralPath "$Root\logs\tune-$(Get-Date -Format 'yyyyMMdd-HHmmss').txt" -Value $report
    if ($script:Tune) { $report } else { Show-Msg $report | Out-Null }
}

# Ultra, High end and Low end are returned as picked; only Auto follows the PC (never Ultra: it is a deliberate choice).
function Get-Profile($hw, $s) {
    if ($s.Profile -ne 'Auto') { return $s.Profile }
    if ($hw.VramGB -lt 12 -or $hw.RamGB -lt 24) { 'Low end' } else { 'High end' }
}

# What a launch uses: environment, command line, game settings and a one-line summary.
# Accent and background of each skin as #RRGGBB (same colours as the theme block below); the game's F9/F10 overlays
# get them too. Static so it also works with -NoGui, where the theme block never runs.
function Get-ThemeHex($name) {
    $tbl = @{
        Purple = @('#FFA846', '#3A1A5C'); Red = @('#ED1C24', '#161619'); Midnight = @('#38BDF8', '#131A24')
        Santos = @('#34D399', '#161B19'); Gold = @('#EAB308', '#121216'); Synth = @('#EC4899', '#180E26'); Slate = @('#CBD5E1', '#1C1D21')
    }
    $v = if ($tbl.ContainsKey("$name")) { $tbl["$name"] } else { $tbl['Purple'] }
    [pscustomobject]@{ Accent = $v[0]; Bg = $v[1] }
}
function Get-Launch($hw, $s) {
    $prof = Get-Profile $hw $s
    $low = $prof -eq 'Low end'
    $ultra = $prof -eq 'Ultra'
    $e = [ordered]@{}; $opti = $null
    $game = @{}; foreach ($k in $GameKeys) { $game[$k] = if ($ultra -and $UltraGame[$k]) { $UltraGame[$k] } elseif ($low -and $LowGame[$k]) { $LowGame[$k] } elseif (-not $low -and $HighGame[$k]) { $HighGame[$k] } else { 'default' } }
    # The Detail page's picks over the profile's (each written to the game's settings file).
    # Motion blur off by default on both profiles (players asked; it smears at these frame rates).
    $game['motion_blur'] = 'off'
    foreach ($k in @($s.Keys)) { if ($k -like 'D_*' -and $s[$k] -and $s[$k] -ne 'Profile') { $game[$k.Substring(2)] = (Remove-Star $s[$k]) } }
    $pick = { param($v, $hi, $lo) if ($v -eq 'Profile') { if ($low) { $lo } else { $hi } } else { $v } }
    $console = Remove-Star (& $pick $s.Console 'Series X' 'Series S')
    if ($console -eq 'Ultra PC') { $console = 'Series X' }   # Ultra PC runs the game's native Series X mode
    $rate = & $pick $s.FrameRate '60' '60'
    $res = & $pick $s.Resolution '1080p' '1080p'
    if ($ultra -and $s.Resolution -eq 'Profile') { $res = '1440p' }   # Ultra: 1440p by default
    # Monitor: the primary monitor's height at 16:9, at most 4K (the game's own size). A 4K output on a 1440p
    # monitor drew 2.25x the pixels the monitor shows (RX 9070 XT spin bench: 36 fps 4K, 52 fps 1440p, same look).
    if ($res -eq 'Monitor') {
        $h = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Height
        $res = if ($h -ge 2160) { 'Game' } elseif ($h -ge 1440) { '1440p' } else { '1080p' }
    }
    $up = & $pick $s.Upscaler 'FSR' 'FSR'
    # Low end renders at half size (FSR Performance), as up to 06.13: native at 1080p (07.2-08.1) drew 4x the pixels and
    # weak cards lost the most there (players: 25-40 fps on 06.13, 17-23 after). High end keeps native (anti-aliasing only).
    $uq = & $pick $s.UpscaleQuality 'Quality' 'Performance'
    # Native (anti-aliasing only) is the profiles' pick at 1080p. Above it FSR Quality: 4K renders at 1440p and 1440p
    # at 960p, as before 07.2 (native 4K rendered 2.25x the pixels for a look players could not tell apart).
    if (-not $low -and -not $ultra -and $s.UpscaleQuality -eq 'Profile' -and $res -notin '1080p', '936p', '720p') { $uq = 'Quality' }
    if ($ultra -and $s.UpscaleQuality -eq 'Profile') { $uq = 'Ultra Quality' }   # Ultra: FSR Ultra Quality (0.77x), at every size
    # 30 game, 60 shown: the game runs at its own 30 (its clock steps in 1/30 s, so above 30 everything runs fast),
    # FSR frame generation shows 60. Needs an upscaler of ours; frame generation set here unless one was picked.
    $fg30 = $rate -eq '30 game, 60 shown'
    # The cap goes to the game's settings file (frame_rate), shared with F10's line (live there), not as a switch.
    $game['frame_rate'] = if ($rate -eq 'Uncapped') { '0' } elseif ($fg30) { '30' } else { "$rate" }
    # XeSS frame generation for it (testers: FSR's generated frames came out uneven, looking like 30; XeSS's do not).
    $fgPick = if ($fg30 -and $s.FrameGen -eq 'Off') { 'XeSS 2x' } else { $s.FrameGen }
    $uw = Get-UltrawideSize $s.Ultrawide
    # The output size and the ultrawide mod's size go to the game's settings file (resolution, ultrawide), shared with
    # F10 like the upscaler's lines; under the ultrawide mod the file's resolution is left as it is.
    $game['ultrawide'] = Get-GameUltrawide $s.Ultrawide
    if ($uw) { $e.JAXE_ULTRAWIDE_DLL = $UwDll; $res = "$uw ultrawide" }
    else { $game['resolution'] = Get-GameResolution $res }
    if ($up -in 'FSR', 'XeSS') { $e.JAXE_UPSCALER = $up.ToLower() }
    else { $e.JAXE_UPSCALER = 'off' }  # Game or Off: none of ours
    # The render size (upscaler_mode), the FSR version (fsr_version) and the frame generation line (frame_gen) go to
    # the game's settings file, not as switches: the game's F10 menu changes them live and writes them there, and the
    # launcher takes F10's change at its next start (Sync-FromGame); whichever side changed last wins.
    # Off: no upscaling at all, the game renders at the full output size (its own render scale 1/1; Game keeps its 2/3).
    # (Anything else puts the game's own back: a 1/1 left from an Off pick kept rendering at full size.)
    $game['scaling_mode'] = if ($up -eq 'Off') { '1/1' } else { 'default' }
    # The game's TAA stays its own (0 under FSR in 06.14 left the picture black, blurry and pixelated: the upscaler
    # takes the game's jittered frames). A '0' an earlier version wrote goes back to the default.
    $game['taa'] = 'default'
    # Frame generation needs an upscaler of ours (its inputs come from the upscale): FSR unless one is picked.
    if ($fgPick -ne 'Off' -and $e.JAXE_UPSCALER -notin 'fsr', 'xess') {
        # Frame generation takes its inputs from our upscaler. With the upscaler off it runs FSR at native size
        # (quality 1.0: no upscaling, only the frame generation's inputs).
        $native = ($up -eq 'Off')
        $e.JAXE_UPSCALER = 'fsr'; $up = 'FSR'
        if ($native) { $uq = 'Native' }
    }
    # XeSS frame generation (and OptiFG -> XeFG) takes the frame's inputs only while the layer's own (FSR/DLSS) frame
    # generation is off: a frame_generation=2x left in the game's settings.ini from an earlier pick kept it running and
    # XeSS waiting (testers had to switch the F10 generator to DLSS to free it).
    if ($fgPick -eq 'Off' -or $fgPick -like 'XeSS*') { $game['frame_generation'] = 'off' }
    if ($fgPick -eq 'FSR 2x') {
        $e.JAXE_FRAME_GENERATION = '2x'; $e.JAXE_FRAME_GENERATOR = 'fsr'; $game['frame_generation'] = '2x'; $game['frame_generator'] = 'fsr'
        # FSR 4's (ML) frame generation runs on RX 9000 only; the driver may still offer it to an RX 7000 (7900 XTX:
        # no generated frames). Older cards and other vendors get FSR 3.1's.
        if ($hw.Gen -ne 'RDNA4') { $e.JAXE_FSR_FG_VERSION = '3.1' }
    }
    elseif ($fgPick -match '^XeSS (\d)x \(OptiScaler\)$') {
        # jaxe's own XeSS FG (with XeLL) and OptiScaler's XeFG behind it for the count (Set-OptiScaler).
        $e.JAXE_XESS_FG = $Matches[1]; $e.JAXE_XESS_FG_UNCAPPED = 1
        $opti = [pscustomobject]@{ Mode = 'xefg'; Count = [int]$Matches[1]; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($s.FsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
    }
    elseif ($fgPick -match '^ANR (\d)x \(OptiScaler\)$') {
        # Apex ANR FG (V.B20): jaxe drives NGX DLSS-G (dlssfg.rs) at 2x/3x/4x; OptiScaler intercepts _nvngx.dll and
        # routes FrameGeneration to custom\Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll on any GPU.
        $n = [int]$Matches[1]
        $e.JAXE_FRAME_GENERATION = "${n}x"; $e.JAXE_FRAME_GENERATOR = 'dlss'
        $game['frame_generation'] = "${n}x"; $game['frame_generator'] = 'dlss'
        # Reflex stays off: through OptiScaler's fake nvapi its sleep held every frame ~200 ms (5 fps, tested 12-07).
        $e.JAXE_REFLEX = 'off'; $e.JAXE_FG_LABEL = 'ANR'
        $opti = [pscustomobject]@{ Mode = 'anr'; Count = $n; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($s.FsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
    }
    elseif ($fgPick -match '^XeSS (\d)x$') { $e.JAXE_XESS_FG = $Matches[1] }
    # FSR version picked by hand, on any card (Auto: the newest the driver offers): the upscaler's through the game's
    # settings file (fsr_version, live in F10), frame generation's as a switch.
    if ($s.FsrVersion -match '^(\d\.\d)') {
        if ($e.JAXE_FRAME_GENERATOR -eq 'fsr') { $e.JAXE_FSR_FG_VERSION = $Matches[1] }
    }
    $game['upscaler_mode'] = Get-GameQuality $uq
    # off: the game's own upscaler (Game or Off here); FSR: its version; XeSS: F10 leaves it as started.
    $game['fsr_version'] = if ($up -in 'Game', 'Off') { 'off' } elseif ($up -eq 'FSR') { Get-GameFsrVersion $s.FsrVersion } else { 'default' }
    # Borderless (No Signal fix): for 240Hz+ DSC monitors that go black when the game takes the screen: the window 1px
    # short and no tearing keep Windows composing (a little less smooth; the taskbar can show).
    if ($s.Window -like 'Borderless (*') { $e.JAXE_DISPLAY_MODE = 'borderless'; $e.JAXE_BORDERLESS_SHORT = 1; $e.JAXE_NO_TEARING = 1 }
    else { $e.JAXE_DISPLAY_MODE = $s.Window.ToLower() }
    # The game's own 'borderless' setting (settings.ini, F10) switched a Windowed pick to borderless at once: the
    # launcher's pick decides at every start (the env value wins over the file's; Alt+Enter still switches in game).
    # Shared with F10's display mode line (live), through the settings file: whichever side changed last.
    $game['display_mode'] = Get-GameDisplay $s.Window
    $e.JAXE_CONTROLS = switch ($s.Controls) { 'Mouse and keyboard' { 'mnk' } 'Controller only' { 'pad' } default { 'auto' } }
    # Controller only: the native mouse and keyboard (aim, map, menus, key prompts) off as well.
    if ($s.Controls -eq 'Controller only') { $e.JAXE_MNK = 0 }
    # Button icons in the game: Auto = PlayStation symbols with a PlayStation pad, key caps with Mouse and keyboard,
    # else the game's Xbox ones.
    switch ($s.Prompts) {
        'Keyboard' { $e.JAXE_PROMPTS = 'keys' } 'PlayStation' { $e.JAXE_PROMPTS = 'playstation' } 'Xbox' { $e.JAXE_PROMPTS = 'xbox' }
        default { if ($s.Controls -eq 'Mouse and keyboard') { $e.JAXE_PROMPTS = 'keys' } }
    }
    # Anti-Lag 2: with our FSR frame generation too (it tells the driver each picture's kind and each frame's end,
    # as AMD's SDK asks); not with XeSS's or OptiScaler's, whose own swap chains send none.
    if ($s.AntiLag -eq 'On' -and $fgPick -in 'Off', 'FSR 2x') { $e.JAXE_ANTILAG2 = 1 }
    # Shared with F10's Anti-Lag 2 line (live there).
    $game['anti_lag'] = if ($e.JAXE_ANTILAG2) { 'on' } else { 'off' }
    # AMD crash fix (RX 6000 "device removed" seconds into the world; RX 7000/9000 gun shop, diving and shooting range
    # crashes): descriptor heap indices read as one value per wave, and mesh programs declare the counts they really
    # write. Auto = on for RX 6000 only: on an RX 9070 XT it made shadows under bridges flicker with the camera still
    # (crash fix off: none). On = every AMD card (for those crashes).
    if ($s.CrashFix -eq 'On (all AMD cards)' -or ($s.CrashFix -eq 'Auto' -and $hw.Gen -eq 'RDNA2')) { $e.JAXE_HEAP_FIRST_LANE = 1; $e.JAXE_MESH_COUNTS = 'exact' }
    elseif ($s.CrashFix -eq 'Off') { $e.JAXE_HEAP_FIRST_LANE = 0 }
    if ($s.CrashData -eq 'On') { $e.JAXE_D3D12_DRED = 1 }
    if ($s.Overlay -eq 'On') { $e.JAXE_PERF_OVERLAY = 1 }
    # Frame generation shows a frame begun early to catch up as a judder: frames begin evenly with it.
    if ($s.FrameGen -and $s.FrameGen -ne 'Off') { $e.JAXE_EVEN_PACING = 1 }
    if ($s.Compile -eq 'Smooth') { $e.JAXE_PIPELINE_SMOOTH = 1 }
    # Faster shader translation options (native 16-bit, plain multiply, exact min/max and half rounding) and the
    # graphics heap fed straight from title memory: about +17 % fps on an RX 9070 XT. Extra can override either.
    $e.JAXE_SHADER_OPT = 200959; $e.JAXE_FEED_DIRECT = 1
    # The automatic frame reset after loads (flicker cure) only with 12 GB+: it makes the renderer's resources again,
    # and on 8 GB cards testers saw the frame rate fall after such a change.
    if ($hw.VramGB -lt 12) { $e.JAXE_LOAD_RESET = '0' }
    if ($s.FirstPerson -eq 'On') { $e.JAXE_FIRST_PERSON = 'on' }
    # The Ultimate edition's upgrade and its add-on pack: owned unless the toggle is Off (saves made with their items need them).
    if ($s.Ultimate -eq 'Off') { $e.JAXE_OWNED_ADDONS = '0' }
    # Mods: every .dll / .asi in mods\ is loaded at the game's start (apps/jaxe mods.rs); Off loads none.
    if ($s.Mods -eq 'Off') { $e.JAXE_NO_MODS = '1' }
    # Dark skins (Red, Santos, Gold) give the game's F9/F10 overlays the dark 'red' look instead of the bright purple
    # one; every skin also passes its accent and background colours (#RRGGBB).
    $thx = Get-ThemeHex $s.Theme
    if ($s.Theme -in 'Red', 'Santos', 'Gold') { $e.JAXE_THEME = 'red' }
    $e.JAXE_THEME_ACCENT = $thx.Accent; $e.JAXE_THEME_BG = $thx.Bg
    # Two-player co-op (experimental): loaded and waiting; host or join from its own menu in game (F6), LAN or a VPN.
    $e.JAXE_RELEASE = "$(Get-Content -LiteralPath (Join-Path $Root 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
    # The darkened screen edges are off by default (the final pass's replacement draws none); On brings the game's back.
    if ($s.Vignette -eq 'On') { $e.JAXE_VIGNETTE = 'on' }
    # Depth of field: off by default (JAXE_DOF=on keeps the title's): a few programs translate again once.
    if ($s.DepthOfField -eq 'On') { $e.JAXE_DOF = 'on' }
    # HDR10 output (needs Windows HDR on for the monitor; else the picture stays SDR). SDR menus/HUD at 200 nits.
    if ($s.Hdr -eq 'On') { $e.JAXE_HDR = 1; $e.JAXE_HDR_PAPER_WHITE = 200 }
    # Low end: fewer pipeline compile threads beside the game (less CPU and RAM at once).
    # (Only on smaller CPUs: on 12+ threads fewer workers only made the once-per-version compile slower.)
    if ($low -and $hw.Threads -lt 12) { $e.JAXE_PRELOAD_THREADS = 'medium' }
    # Shader build threads picked by hand (System tab): a crash while the shaders are built (amdxc64 in the log) on
    # some drivers goes away with fewer at once.
    switch ($s.CompileThreads) { 'Max' { $e.JAXE_PRELOAD_THREADS = 'max' } 'Fewer' { $e.JAXE_PRELOAD_THREADS = 'medium' } 'Few' { $e.JAXE_PRELOAD_THREADS = 'low' } }
    # Shader wave width picked by hand (System tab): the host wave size the console's shaders are translated for. Part of the
    # shader cache key, so a change rebuilds every shader once. Auto = the widest the card runs (64 on Radeon).
    if ($s.WaveWidth -in '32', '64') { $e.JAXE_HOST_MAX_WAVE = $s.WaveWidth }
    # Advanced switches: KEY=value pairs separated by ';' (values may contain spaces).
    foreach ($kv in ($s.Extra -split ';')) { if ($kv.Trim() -match '^(JAXE_\w+)=(.*)$') { $e[$Matches[1]] = $Matches[2].Trim() } }
    $e.Remove('JAXE_COOP')
    $cmd = @('--console', $(if ($console -eq 'Series S') { 'series-s' } else { 'series-x' }))
    # Streamed-memory pool, fixed by the card's size. The title's own pool (Series X 6236 MB, Series S 3977 MB) is
    # sized for a console that has all its memory to itself: on a 16 GB card it filled the card and spilled into
    # system RAM (fps halving minutes in); 3.6 GB measured clean there. 07.2 sized it from the memory other programs
    # held at launch, and Windows' counter read 5-6 GB on some idle PCs: 1.6 GB pools on 16 GB cards left the world a
    # low-resolution mosaic (whole walls missing). A number in StreamBudget still sets it by hand.
    # ponytail: fixed table by card size; per-card tuning from player logs if it falls short.
    # Auto as in 06.13, the last build 8 GB players saw the world whole in: 2000 MB on Low end with 8 GB or less,
    # the game's own pool on every other card (the per-card table of 07.2 on capped 10-16 GB cards too, and
    # those reported walls and ground missing). The Streaming memory choice sets any of them by hand.
    $budget = 0
    # Auto: the game manages the pool by the card's memory, from the game's own down to a floor only while the card fills:
    # 3600 MB in Series X mode (2000 left ground and trees missing there), 2000 in Series S mode.
    if ($s.StreamBudget -eq 'Auto' -and $hw.VramGB -lt 10) { $e.JAXE_STREAM_AUTO = 1; $e.JAXE_STREAM_FLOOR_MB = $(if ($console -eq 'Series S') { 2000 } else { 3600 }) }
    if ($s.StreamBudget -match '^\d+$') { $budget = [int]$s.StreamBudget }
    elseif ($s.StreamBudget -match '^(\d+) MB') { $budget = [int]$Matches[1] }
    elseif ($s.StreamBudget -like "Game's own*") { $budget = 0 }
    if ($budget -gt 0) { $cmd += @('--stream-budget', "$budget") }
    # Testing: JAXE_CARD_BUDGET_MB=<MB> in Extra runs the game as if the card's budget were that (an 8 GB card's ~7000).
    if ($s.Extra -match 'JAXE_CARD_BUDGET_MB=(\d+)') { $cmd += @('--card-budget', $Matches[1]) }
    $sum = "$prof  |  $console, $(if ($res -eq 'Game') { "game's own size" } else { $res }), $(if ($up -eq 'Game') { "game's FSR" } else { "$up $uq" }), $rate fps"
    if ($fgPick -ne 'Off') { $sum += " + $($fgPick) frame gen" }
    if ($s.Compile -eq 'Smooth') { $sum += ', smooth compiles' }
    if ($s.ModMenu -eq 'On') { $sum += ', mod menu' }
    if ($s.Kerosene -eq 'On') { $sum += ', Kerosene' }
    if ($e.JAXE_ANTILAG2) { $sum += ', Anti-Lag 2' }
    elseif ($s.AntiLag -eq 'On') { $sum += ', Anti-Lag 2 OFF (it works with frame gen Off or FSR 2x only)' }
    $l = [pscustomobject]@{ Env = $e; Cmd = $cmd; Game = $game; Summary = $sum; Opti = $opti }
    Set-FrameGenKey $l
    $l
}

# ---- The three settings the launcher shares with the game's F10 menu (game key: launcher value <-> file value) ----
# Upscale quality <-> upscaler_mode, FSR version <-> fsr_version, Frame generation <-> frame_gen, Resolution <->
# resolution (not under the ultrawide mod), Ultrawide <-> ultrawide (F10 lists it only when it started with the mod).
# The launcher writes
# them into the game's settings file at Play (Set-GameSettings, which keeps what it wrote in launcher-wrote.ini); F10
# writes there when they change in game. A value in the file other than the one the launcher wrote, while the
# launcher's own pick still gives that one, was changed in F10: the launcher takes it (Sync-FromGame, at its start,
# when its window comes back and before each Play). A pick changed in the launcher since is written over F10's.
$LinkedQuality = [ordered]@{ 'Native' = 'native'; 'Ultra Quality' = 'ultra quality'; 'Quality' = 'quality'; 'Balanced' = 'balanced'; 'Performance' = 'performance'; 'Ultra Performance' = 'ultra performance' }
$LinkedFsr = [ordered]@{ '4.1 (FSR 4)' = '4.1'; '3.1 (FSR 3)' = '3.1' }
$LinkedFrameGen = [ordered]@{ 'Off' = 'off'; 'XeSS 2x' = 'xess 2x'; 'FSR 2x' = 'fsr 3.1 2x' }
$LinkedRes = [ordered]@{ '4K' = '3840x2160'; '1440p' = '2560x1440'; '1080p' = '1920x1080'; '936p' = '1664x936'; '720p' = '1280x720' }
$LinkedUw = [ordered]@{ 'Off' = 'off'; 'Auto (this monitor)' = 'auto'; '2560x1080 (21:9)' = '2560x1080'; '3440x1440 (21:9)' = '3440x1440'; '3840x1600 (21:9)' = '3840x1600'; '5120x2160 (21:9)' = '5120x2160'; '3840x1080 (32:9)' = '3840x1080'; '5120x1440 (32:9)' = '5120x1440' }
# Display mode: Fullscreen is borderless in the game too (jaxe has no exclusive fullscreen); the No Signal fix is
# borderless with its own switches (JAXE_BORDERLESS_SHORT, JAXE_NO_TEARING), kept from the launcher's pick.
$LinkedDisplay = [ordered]@{ 'Windowed' = 'windowed'; 'Borderless' = 'borderless'; 'Fullscreen' = 'fullscreen' }
function Get-GameDisplay($w) { if ($LinkedDisplay.Contains("$w")) { $LinkedDisplay["$w"] } else { 'borderless' } }
$LinkedRate = [ordered]@{ 'Uncapped' = '0'; '30' = '30'; '40' = '40'; '45' = '45'; '60' = '60'; '70' = '70'; '75' = '75'; '90' = '90'; '120' = '120'; '240' = '240' }
$LinkedAntiLag = [ordered]@{ 'Off' = 'off'; 'On' = 'on' }
function Get-GameResolution($res) { if ($LinkedRes.Contains("$res")) { $LinkedRes["$res"] } else { 'default' } }
function Get-GameUltrawide($v) { if ($LinkedUw.Contains("$v")) { $LinkedUw["$v"] } else { 'off' } }
function Get-GameQuality($uq) { if ($LinkedQuality.Contains("$uq")) { $LinkedQuality["$uq"] } else { 'default' } }
function Get-GameFsrVersion($v) { if ($LinkedFsr.Contains("$v")) { $LinkedFsr["$v"] } else { 'default' } }
# The frame generation line from what the launch runs (after its fallbacks): XeSS 2x, FSR 2x or off; the others
# (XeSS 3x/4x, OptiScaler, ANR) are 'default', which F10 leaves as the launcher started it.
function Set-FrameGenKey($l) {
    $xe = "$($l.Env.JAXE_XESS_FG)"
    $l.Game['frame_gen'] = if ($l.Opti) { 'default' }
        elseif ($xe -eq '2') { 'xess 2x' }
        elseif ($xe) { 'default' }
        elseif ($l.Env.JAXE_FRAME_GENERATOR -eq 'fsr' -and $l.Env.JAXE_FRAME_GENERATION -eq '2x') { 'fsr 3.1 2x' }
        elseif ($l.Env.JAXE_FRAME_GENERATION) { 'default' }
        else { 'off' }
}
# F10's changes of the three shared settings into the launcher's picks (see above). Returns whether one was taken.
function Sync-FromGame {
    # Never in the way of the launcher or of Play: a file being written by the game, or anything unexpected, leaves
    # the launcher's picks as they are (the next Play writes them, and the next sync tries again).
    try { Sync-FromGameNow } catch { $false }
}
function Sync-FromGameNow {
    if (-not $TitleId) { return $false }
    $dir = Join-Path $Root "data\$TitleId"
    $file = Join-Path $dir 'settings.ini'; $wroteFile = Join-Path $dir 'launcher-wrote.ini'
    if (-not (Test-Path -LiteralPath $file) -or -not (Test-Path -LiteralPath $wroteFile)) { return $false }
    $inFile = @{}; $wrote = @{}
    foreach ($line in [IO.File]::ReadAllLines($file)) { if ($line -match '^[ \t]*(upscaler_mode|fsr_version|frame_gen|resolution|ultrawide|display_mode|frame_rate|anti_lag)[ \t]*=[ \t]*(.*?)[ \t]*$') { $inFile[$Matches[1]] = $Matches[2] } }
    foreach ($line in [IO.File]::ReadAllLines($wroteFile)) { if ($line -match '^(\w+)=(.*)$') { $wrote[$Matches[1]] = $Matches[2] } }
    # The launcher's picks as its window shows them (a pick changed there and not yet played counts as changed).
    if ($boxes) { try { Read-Form } catch { } }
    $now = (Get-Launch $hw $s).Game
    $links = @(
        @{ Key = 'upscaler_mode'; Pick = 'UpscaleQuality'; Map = $LinkedQuality },
        @{ Key = 'fsr_version'; Pick = 'FsrVersion'; Map = $LinkedFsr },
        @{ Key = 'frame_gen'; Pick = 'FrameGen'; Map = $LinkedFrameGen },
        @{ Key = 'resolution'; Pick = 'Resolution'; Map = $LinkedRes },
        @{ Key = 'ultrawide'; Pick = 'Ultrawide'; Map = $LinkedUw },
        @{ Key = 'display_mode'; Pick = 'Window'; Map = $LinkedDisplay },
        @{ Key = 'frame_rate'; Pick = 'FrameRate'; Map = $LinkedRate },
        @{ Key = 'anti_lag'; Pick = 'AntiLag'; Map = $LinkedAntiLag })
    $taken = $false
    foreach ($ln in $links) {
        $k = $ln.Key
        if (-not $inFile.ContainsKey($k) -or -not $wrote.ContainsKey($k)) { continue }
        $f10 = $inFile[$k]
        # Unchanged in game, or changed in the launcher since its last write (its pick wins at the next Play).
        if ($f10 -eq $wrote[$k] -or "$($now[$k])" -ne $wrote[$k]) { continue }
        # The FSR line sets the upscaler too: off is the game's own (Game), a version is FSR at that version.
        if ($k -eq 'fsr_version') {
            $picks = [ordered]@{}
            if ($f10 -eq 'off') { $picks['Upscaler'] = 'Game' }
            elseif ($f10 -eq 'default') { $picks['FsrVersion'] = 'Auto' }
            elseif ($LinkedFsr.Values -contains $f10) { $picks['Upscaler'] = 'FSR'; $picks['FsrVersion'] = @($LinkedFsr.Keys | Where-Object { $LinkedFsr[$_] -eq $f10 })[0] }
            foreach ($pk in $picks.Keys) { $s[$pk] = $picks[$pk]; $taken = $true; if ($boxes -and $boxes.Contains($pk)) { Set-Val $pk } }
            continue
        }
        $pick = if ($k -eq 'fsr_version' -and $f10 -eq 'default') { 'Auto' }
            elseif ($k -eq 'resolution' -and $f10 -eq 'default') { 'Game' }
            else { @($ln.Map.Keys | Where-Object { $ln.Map[$_] -eq $f10 })[0] }
        if (-not $pick) { continue }
        $s[$ln.Pick] = $pick; $taken = $true
        if ($boxes -and $boxes.Contains($ln.Pick)) { Set-Val $ln.Pick }
    }
    if ($taken) { Save-Settings $s; try { Show-Tier } catch { } }
    $taken
}

# Writes the profile's keys into the game's settings file (the engine writes the full file at its first start;
# a key missing is added under the right section). What it wrote is kept beside it (launcher-wrote.ini): a key whose
# value in the file differs from that while the launcher's own pick did not change since was changed in the game's F10
# menu, and F10's value is kept and taken into the launcher's Detail choice (it used to be written over at every Play).
function Set-GameSettings($game) {
    if (-not $TitleId) { return }
    $dir = Join-Path $Root "data\$TitleId"
    $file = Join-Path $dir 'settings.ini'
    $wroteFile = Join-Path $dir 'launcher-wrote.ini'
    New-Item -ItemType Directory -Force $dir | Out-Null
    $text = if (Test-Path -LiteralPath $file) { [IO.File]::ReadAllText($file) } else { "[untested]`r`n" }
    $wrote = @{}
    if (Test-Path -LiteralPath $wroteFile) { foreach ($l in [IO.File]::ReadAllLines($wroteFile)) { if ($l -match '^(\w+)=(.*)$') { $wrote[$Matches[1]] = $Matches[2] } } }
    $taken = $false
    foreach ($k in @($game.Keys)) { $game[$k] = Remove-Star $game[$k] }
    foreach ($k in @($game.Keys)) {
        $pattern = "(?m)^[ \t]*$k[ \t]*=[ \t]*([^\r\n]*?)[ \t]*\r?$"
        $m = [regex]::Match($text, $pattern)
        $inFile = if ($m.Success) { $m.Groups[1].Value } else { $null }
        $d = "D_$k"
        if ($null -ne $inFile -and $wrote.ContainsKey($k) -and $inFile -ne $wrote[$k] -and $game[$k] -eq $wrote[$k] -and $s.Contains($d) -and $choices.ContainsKey($d) -and @($choices[$d] | Where-Object { (Remove-Star $_) -eq $inFile }).Count -gt 0) {
            $s[$d] = @($choices[$d] | Where-Object { (Remove-Star $_) -eq $inFile })[0]; $game[$k] = $inFile; $taken = $true
            if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            continue
        }
        if ($m.Success) { $text = [regex]::Replace($text, "(?m)^[ \t]*$k[ \t]*=[^\r\n]*", "$k = $($game[$k])") }
        else { $text = $text.TrimEnd() + "`r`n$k = $($game[$k])`r`n" }
    }
    if ($taken) { Save-Settings $s }
    # A moment's lock by another program (an antivirus scan, an editor) is waited out rather than ending Play.
    for ($try = 1; $try -le 5; $try++) {
        try {
            [IO.File]::WriteAllText($file, $text)
            [IO.File]::WriteAllLines($wroteFile, [string[]]@($game.Keys | ForEach-Object { "$_=$($game[$_])" }))
            break
        } catch { if ($try -eq 5) { throw }; Start-Sleep -Milliseconds 200 }
    }
}

function Test-Ready($s) {
    if (-not (Test-Path -LiteralPath $Exe)) { Show-Msg "bin\jaxe.exe is missing from $Root.`nExtract the release zip again (some antivirus tools quarantine it)." 'OK' 'Error' | Out-Null; return $false }
    if (-not $s.GameDir -or -not (Set-Title $s.GameDir) -or -not (Test-Path -LiteralPath (Join-Path $s.GameDir $GameExeName))) { Show-Msg "Pick the game folder first (the one with MicrosoftGame.Config and the game's .exe)." 'OK' 'Warning' | Out-Null; return $false }
    $running = @(Get-Process jaxe -ErrorAction SilentlyContinue)
    if ($running) {
        if ((Show-Msg "The game is already running (it may still be starting, or be stuck with no window).`n`nEnd it and start again?" 'YesNo' 'Question') -ne 'Yes') { return $false }
        $running | Stop-Process -Force -ErrorAction SilentlyContinue
        $running | Wait-Process -Timeout 10 -ErrorAction SilentlyContinue
    }
    $true
}

# A file's SHA-256, or '' where there is none.
function Get-Sha256($path) { if (Test-Path -LiteralPath $path) { (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash } else { '' } }
# Old mods taken out of every install (an update only copies files over, so leftovers stay): Menyoo (the old
# mod menu, it cost frame time) and the Sprint Everywhere script. Menyoo's dxgi.dll in bin\ goes only where it is
# the launcher's (bin\menyooStuff\jaxe-copy.txt holds its hash, or it matches menyoo\dxgi.dll): a dxgi.dll the
# player put there (OptiScaler's usual name) stays, and one moved to bin\yours\ for the menu comes back.
function Remove-OldMods {
    $dll = Join-Path $Bin 'dxgi.dll'
    $mark = Join-Path $Bin 'menyooStuff\jaxe-copy.txt'
    $have = Get-Sha256 $dll
    $ref = if (Test-Path -LiteralPath $mark) { (Get-Content -LiteralPath $mark -Raw).Trim() } else { Get-Sha256 (Join-Path $Root 'menyoo\dxgi.dll') }
    if ($have -and $ref -and $have -eq $ref) {
        Remove-Item -LiteralPath $dll -Force -ErrorAction SilentlyContinue
        $kept = Join-Path $Bin 'yours\dxgi.dll'
        if (Test-Path -LiteralPath $kept) { Move-Item -LiteralPath $kept $Bin -Force -ErrorAction SilentlyContinue }
    }
    foreach ($old in (Join-Path $Bin 'menyooStuff'), (Join-Path $Root 'menyoo'), (Join-Path $Bin 'scripts\SprintEverywhere.luau'), (Join-Path $Root 'vise-scripts\SprintEverywhere.luau')) {
        if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

# VISE (MIT; github.com/letilav0/VISE): the mod menu (F5) and a script extender for Luau mods. Fetched once
# from its release (pinned, hash-checked) into vise\, not shipped. It loads as the xinput1_4.dll proxy beside the exe,
# so it is in bin\ only while the option is on; its own keyboard layer (vise-mnk) and sample plugin stay out (jaxe maps
# the keyboard). Luau mods go in bin\scripts (Tools > Open VISE Scripts Folder). Measured: no frame-time spikes where
# the menu it replaced had them.
# The Play click runs on the window's own thread, so every network step of it runs in a background runspace that the
# window waits for while it keeps painting, for a set time at most; a fetch that fails, or runs out of time, leaves the
# installed copy in use, and a new copy only takes the place of vise\ whole, after it is checked.
$ViseUrl = 'https://github.com/letilav0/VISE/releases/download/v0.3.1/VISE-Runner-Bundle-0.3.1-windows-x64.zip'
$ViseSha = '22FF9FFBA72709A61097597B82C5112A81E2294E123D322492BD9913B0493031'
$ViseDir = Join-Path $Root 'vise'
$ViseRepo = 'letilav0/VISE'
# What a copy of VISE needs to be one (the proxy, its core and its menu), and the hours between two looks for a newer one.
$ViseNeed = @('xinput1_4.dll', 'vise_core.dll', 'plugins\vise-menu.asi')
$ViseCheckHours = 6
$script:viseNote = ''

# Runs $work in a background runspace and waits for its last output for $limitS seconds at most, while the window keeps
# painting (the Play button is off meanwhile, so the click cannot come twice). $null when it failed or ran out of time.
function Invoke-Background([scriptblock]$work, [object[]]$workArgs, [int]$limitS) {
    $ps = $null
    # Nothing is started from a window that is closing (a second wait of one Play, after the first was given up).
    if ($script:closing) { return $null }
    $busy = ($script:play -and $script:play.Enabled)
    $script:bgBusy = $true
    # The window's parts are off while it waits, the window itself is not (it can be moved and closed): a tool or the
    # benchmark clicked meanwhile ran on the settings of the Play that waits (the benchmark wrote its own into them).
    $off = @()
    try {
        if ($busy) { $script:play.Enabled = $false }
        if ($script:f) {
            $off = @($script:f.Controls | Where-Object { $_.Enabled })
            foreach ($c in $off) { $c.Enabled = $false }
            $script:f.UseWaitCursor = $true
        }
        $ps = [powershell]::Create()
        [void]$ps.AddScript($work)
        foreach ($a in $workArgs) { [void]$ps.AddArgument($a) }
        $async = $ps.BeginInvoke()
        $t0 = Get-Date
        while (-not $async.IsCompleted) {
            # Out of time, or the window was closed meanwhile (its closing runs in DoEvents below): the work is given up.
            if ($script:closing -or ((Get-Date) - $t0).TotalSeconds -gt $limitS) { [void]$ps.BeginStop($null, $null); $ps = $null; return $null }
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 30
        }
        @($ps.EndInvoke($async)) | Select-Object -Last 1
    } catch { $null }
    finally {
        if ($ps) { try { $ps.Dispose() } catch { } }
        if ($script:f) { $script:f.UseWaitCursor = $false }
        foreach ($c in $off) { try { $c.Enabled = $true } catch { } }
        if ($busy) { $script:play.Enabled = $true }
        $script:bgBusy = $false
    }
}
# What the background runspace does for a pinned download: the zip at $Url, checked against $Sha, unpacked into $Tmp\x.
# The unpacked folder, or $null.
$PinnedFetch = {
    param($Url, $Sha, $Tmp)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        New-Item -ItemType Directory -Force $Tmp | Out-Null
        $zip = Join-Path $Tmp 'p.zip'
        $h = @{ 'User-Agent' = 'jaxe-launcher' }
        if ($Url -match '/releases/assets/\d+$') { $h['Accept'] = 'application/octet-stream' }  # a release asset by its id
        Invoke-WebRequest $Url -OutFile $zip -UseBasicParsing -Headers $h -TimeoutSec 110
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $Sha) { return $null }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $Tmp 'x')
        Join-Path $Tmp 'x'
    } catch { $null }
}
# What the background runspace does: downloads a VISE Runner zip (the newest release's, checked against that release's
# SHA256SUMS.txt, or the pinned one by its hash) into $Tmp and unpacks it. $Have is the installed release's tag (the
# newest one is only fetched when it differs). The result says what happened, and where the unpacked files are.
$ViseFetch = {
    param($Repo, $Have, $Tmp, $PinnedUrl, $PinnedSha)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $h = @{ 'User-Agent' = 'jaxe-launcher' }
        New-Item -ItemType Directory -Force $Tmp | Out-Null
        $zip = Join-Path $Tmp 'vise.zip'
        if ($Repo) {
            $r = Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest" -Headers $h -TimeoutSec 15
            if ($Have -and $Have -eq $r.tag_name) { return [pscustomobject]@{ State = 'current'; Tag = $r.tag_name } }
            $zipA = @($r.assets | Where-Object { $_.name -like 'VISE-Runner-Bundle-*-windows-x64.zip' }) | Select-Object -First 1
            $sumA = @($r.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' }) | Select-Object -First 1
            if (-not $zipA -or -not $sumA) { return [pscustomobject]@{ State = 'failed'; Why = "release $($r.tag_name) has no Runner zip with a SHA256SUMS.txt" } }
            $sums = Join-Path $Tmp 'sums.txt'
            Invoke-WebRequest $sumA.browser_download_url -OutFile $sums -UseBasicParsing -Headers $h -TimeoutSec 30
            Invoke-WebRequest $zipA.browser_download_url -OutFile $zip -UseBasicParsing -Headers $h -TimeoutSec 60
            $want = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match "^([0-9a-fA-F]{64})\s+\*?$([regex]::Escape($zipA.name))\s*$" } | ForEach-Object { $Matches[1] }) | Select-Object -First 1
            if (-not $want -or (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $want.ToUpper()) { return [pscustomobject]@{ State = 'failed'; Why = "release $($r.tag_name): the download does not match its SHA256SUMS.txt" } }
            $tag = $r.tag_name
        } else {
            Invoke-WebRequest $PinnedUrl -OutFile $zip -UseBasicParsing -Headers $h -TimeoutSec 60
            if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $PinnedSha) { return [pscustomobject]@{ State = 'failed'; Why = 'the download is not the expected file' } }
            $tag = ($PinnedUrl -split '/')[-2]
        }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $Tmp 'x')
        $src = @(Get-ChildItem -LiteralPath (Join-Path $Tmp 'x') -Recurse -Filter 'vise_core.dll') | Select-Object -First 1
        if (-not $src) { return [pscustomobject]@{ State = 'failed'; Why = 'the zip has no vise_core.dll' } }
        [pscustomobject]@{ State = 'new'; Tag = $tag; Src = $src.DirectoryName }
    } catch { [pscustomobject]@{ State = 'failed'; Why = $_.Exception.Message } }
}
# Whether $dir holds a whole copy of VISE (an antivirus tool takes single files out, and a copy can stop halfway).
function Test-ViseTree($dir) {
    foreach ($n in $ViseNeed) { if (-not (Test-Path -LiteralPath (Join-Path $dir $n) -PathType Leaf)) { return $false } }
    $true
}
# vise\ back from vise.old, where an install stopped between its two renames (vise\ gone, the old copy whole there).
function Restore-ViseTree {
    $old = "$ViseDir.old"
    if ((Test-ViseTree $old) -and -not (Test-Path -LiteralPath $ViseDir)) { try { [IO.Directory]::Move($old, $ViseDir) } catch { } }
}
# Puts the unpacked copy in $src in place of vise\ as a whole: it is copied beside vise\ and checked first, so a copy
# that stops halfway, or an antivirus tool that takes a file out of it, leaves the installed one as it was.
# The folders are renamed with [IO.Directory]::Move, which renames a folder as one or throws and leaves it as it was.
# Move-Item does not: where the rename is refused (a file in the folder is open, a console stands in it) it moves the
# files one by one up to the one that is held, and leaves two halves.
function Install-ViseTree($src, $tag) {
    $new = "$ViseDir.new"; $old = "$ViseDir.old"
    try {
        Restore-ViseTree
        if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Recurse -Force }
        # (vise.old goes only while vise\ is there: where it could not be put back just now, it is the one copy left)
        if ((Test-Path -LiteralPath $old) -and (Test-Path -LiteralPath $ViseDir)) { Remove-Item -LiteralPath $old -Recurse -Force }
        New-Item -ItemType Directory -Force $new | Out-Null
        Copy-Item -Path (Join-Path $src '*') -Destination $new -Recurse -Force
        Set-Content -LiteralPath (Join-Path $new 'version.txt') $tag
        Get-ChildItem -LiteralPath $new -Recurse -File | Unblock-File -ErrorAction SilentlyContinue
        if (-not (Test-ViseTree $new)) { throw 'the copy is not whole (an antivirus tool?)' }
        $had = Test-Path -LiteralPath $ViseDir
        if ($had) { [IO.Directory]::Move($ViseDir, $old) }
        try { [IO.Directory]::Move($new, $ViseDir) }
        catch { if ($had -and -not (Test-Path -LiteralPath $ViseDir)) { [IO.Directory]::Move($old, $ViseDir) }; throw }
        Remove-Item -LiteralPath $old -Recurse -Force -ErrorAction SilentlyContinue
        $true
    } catch {
        $script:viseNote += " (install failed: $($_.Exception.Message))"
        Remove-Item -LiteralPath $new -Recurse -Force -ErrorAction SilentlyContinue
        $false
    }
}
# Newest VISE, at most once in $ViseCheckHours (and once a launcher start): its release's Runner zip, checked against the
# release's SHA256SUMS.txt. Offline, slow, or nothing newer: what is in vise\ stays (the pinned version above on a first
# install offline fails). What happened is kept in $script:viseNote, for the run's settings file.
function Update-Vise {
    if ($script:viseChecked) { return }
    $script:viseChecked = $true
    $stamp = Join-Path $ViseDir 'checked.txt'
    $have = if (Test-ViseTree $ViseDir) { "$(Get-Content -LiteralPath (Join-Path $ViseDir 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim() } else { $null }
    $script:viseNote = "VISE $(if ($null -ne $have) { if ($have) { $have } else { 'of an unknown release' } } else { 'not installed' })"
    if ($null -ne $have -and (Test-Path -LiteralPath $stamp) -and (((Get-Date).ToUniversalTime() - (Get-Item -LiteralPath $stamp).LastWriteTimeUtc).TotalHours -lt $ViseCheckHours)) {
        $script:viseNote += '; newer release looked for less than ' + $ViseCheckHours + ' h ago'
        return
    }
    $tmp = Join-Path $env:TEMP "jaxe-vise-$(Get-Random)"
    try {
        # A newer VISE is not worth a long wait (the installed one is used): 45 s at most, the window answering meanwhile.
        $r = Invoke-Background $ViseFetch @($ViseRepo, $have, $tmp, $null, $null) 45
        if (-not $r) { $script:viseNote += '; update check: no answer in time, installed copy used' }
        elseif ($r.State -eq 'current') { $script:viseNote += '; update check: up to date' }
        elseif ($r.State -eq 'new') {
            if (Install-ViseTree $r.Src $r.Tag) { $script:viseNote = "VISE $($r.Tag); $(if ($null -eq $have) { 'installed' } else { 'updated from ' + $(if ($have) { $have } else { 'an earlier copy' }) })" }
            else { $script:viseNote += '; update check: the new copy was not used' }
        } else { $script:viseNote += "; update check failed: $($r.Why)" }
        if (Test-Path -LiteralPath $ViseDir) { Set-Content -LiteralPath $stamp (Get-Date -Format o) -ErrorAction SilentlyContinue }
    } catch { $script:viseNote += "; update check failed: $($_.Exception.Message)" }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Get-Vise {
    Restore-ViseTree
    Update-Vise
    if (Test-ViseTree $ViseDir) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-vise-$(Get-Random)"
    try {
        $r = Invoke-Background $ViseFetch @($null, $null, $tmp, $ViseUrl, $ViseSha) 100
        if (-not $r) { $script:viseNote += '; download: no answer in time'; $script:viseWhy = 'its download did not finish in time (offline, or a slow connection?).'; return $false }
        if ($r.State -ne 'new') { $script:viseNote += "; download failed: $($r.Why)"; $script:viseWhy = "it could not be downloaded ($($r.Why))."; return $false }
        if (-not (Install-ViseTree $r.Src $r.Tag)) { $script:viseWhy = 'its files could not be put in place (an antivirus tool?).'; return $false }
        $script:viseNote = "VISE $($r.Tag); installed"
        $true
    } catch { $script:viseNote += "; download failed: $($_.Exception.Message)"; $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Set-Vise($on) {
    $proxy = Join-Path $Bin 'xinput1_4.dll'
    $core = Join-Path $Bin 'vise_core.dll'
    if ($on -and (Get-Vise)) {
        # Every file that is VISE's own is copied with its failure kept (a file the previous game still holds, or one an
        # antivirus tool took out, used to stay behind silently: an old core with a new menu, or a proxy with no core).
        $bad = @()
        New-Item -ItemType Directory -Force (Join-Path $Bin 'plugins'), (Join-Path $Bin 'scripts') | Out-Null
        $copies = @(@('xinput1_4.dll', ''), @('vise_core.dll', ''), @('vise-bundle.json', ''), @('vise-luau.asi', 'plugins'), @('vise-menu.asi', 'plugins'), @('vise-vfs.asi', 'plugins'))
        foreach ($c in $copies) {
            $sub = $c[1]
            $from = if ($sub) { Join-Path (Join-Path $ViseDir $sub) $c[0] } else { Join-Path $ViseDir $c[0] }
            # The menu rebuilt for jaxe (vise-patched\, MIT): opens on F5 only, no controller open combo (the pad still
            # navigates while it is open). It replaces the release's own after every update.
            if ($c[0] -eq 'vise-menu.asi' -and (Test-Path -LiteralPath (Join-Path $Root 'vise-patched\vise-menu.asi'))) { $from = Join-Path $Root 'vise-patched\vise-menu.asi' }
            $to = if ($sub) { Join-Path (Join-Path $Bin $sub) $c[0] } else { Join-Path $Bin $c[0] }
            if (-not (Test-Path -LiteralPath $from)) { continue }
            try {
                if ((Get-Sha256 $from) -ne (Get-Sha256 $to)) { Copy-Item -LiteralPath $from $to -Force -ErrorAction Stop }
                if ((Get-Sha256 $from) -ne (Get-Sha256 $to)) { throw 'differs after the copy' }
            } catch { $bad += $c[0] }
        }
        if ($bad.Count) {
            # Half of it in bin\ would load at the game's start: the proxy and the core go, so the game starts without VISE.
            foreach ($p in $proxy, $core) { Remove-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue }
            $script:viseWhy = "these files could not be put in bin\ (in use, or taken out by an antivirus tool?): $($bad -join ', ')"
            $script:viseNote += "; not used: $($script:viseWhy)"
            return $false
        }
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'vise.ini'))) { Copy-Item -LiteralPath (Join-Path $ViseDir 'vise.ini') $Bin -ErrorAction SilentlyContinue }
        foreach ($d in 'profiles', 'licenses') { & robocopy (Join-Path $ViseDir $d) (Join-Path $Bin $d) /E /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null }
        # Its scripts (not the examples): the player's own in bin\scripts are never overwritten.
        # Not its sample trainer (F4-F11 and Page Up/Down quick actions: F10 teleported to the waypoint) or the reminder (a log line a second).
        & robocopy (Join-Path $ViseDir 'scripts') (Join-Path $Bin 'scripts') /E /XD examples /XF vise_trainer.luau reminder.luau /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        foreach ($old in 'vise_trainer.luau', 'reminder.luau') { Remove-Item -LiteralPath (Join-Path $Bin "scripts\$old") -Force -ErrorAction SilentlyContinue }
        # Bundled community Luau mods (vise-scripts\): copied without overwriting player edits.
        $bundled = Join-Path $Root 'vise-scripts'
        if (Test-Path -LiteralPath $bundled) {
            & robocopy $bundled (Join-Path $Bin 'scripts') /E /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        }
        # Ensure EarnedIt's overlay and Luau script watcher are enabled unless the player set them explicitly. A vise.ini
        # that cannot be read or written (held by an antivirus tool, say) is left as it is: it must not end the Play click.
        $viseIni = Join-Path $Bin 'vise.ini'
        if (Test-Path -LiteralPath $viseIni) {
            try {
                $iniText = [IO.File]::ReadAllText($viseIni)
                $changedIni = $false
                foreach ($pair in @(@('enable_overlay', 'true'), @('enable_luau_watch', 'true'))) {
                    $k = $pair[0]; $val = $pair[1]
                    if ($iniText -notmatch "(?m)^[ \t]*$k[ \t]*=") {
                        if ($iniText -match '(?m)^\[vise\][ \t]*\r?$') {
                            $iniText = [regex]::Replace($iniText, '(?m)^(\[vise\][ \t]*\r?\n?)', "`$1$k = $val`r`n", 1)
                        } else {
                            $iniText = "[vise]`r`n$k = $val`r`n$iniText"
                        }
                        $changedIni = $true
                    }
                }
                if ($changedIni) { [IO.File]::WriteAllText($viseIni, $iniText, [Text.UTF8Encoding]::new($false)) }
            } catch { $script:viseNote += "; vise.ini not changed: $($_.Exception.Message)" }
        }
        return $true
    }
    # Off (or not available): the proxy and core go, so nothing of it loads; settings and scripts stay.
    foreach ($f in $proxy, $core) { if ((Test-Path -LiteralPath $f) -and (Test-Path -LiteralPath (Join-Path $ViseDir 'vise_core.dll'))) { Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue } }
    $false
}
# One line for the run's settings file: which VISE the game was started with (its release, and the first digits of the
# hash of the core and the menu in bin\), and what the launcher's check for a newer one found.
function Get-ViseInfo {
    # (a file that cannot be read, one the previous game or an antivirus tool holds, is said, not thrown: this line is
    # made while the game is being started)
    $h = { param($p) try { $x = Get-Sha256 $p; if ($x) { $x.Substring(0, 12) } else { 'missing' } } catch { 'unreadable' } }
    "vise: $($script:viseNote); in bin\: vise_core.dll $(& $h (Join-Path $Bin 'vise_core.dll')), vise-menu.asi $(& $h (Join-Path $Bin 'plugins\vise-menu.asi')); its own log is bin\vise.log"
}

# sixm (GPL-3.0; github.com/traidy2222/sixm): online multiplayer with servers and a server browser (F7). It replaces
# the old built-in co-op. Fetched on first use into sixm\, not shipped: its standalone package's mods tree (a host DLL
# the mods folder loader loads, which loads mods\sixm\*.dll), with sixm.dll from its newest release. In mods\ only
# while the option is on. sixm updates itself in game (F8, update now); Tools > Update Multiplayer fetches the newest.
$SixmRepo = 'traidy2222/sixm'
$SixmDir = Join-Path $Root 'sixm'
$SixmNeed = @('sixm_host.dll', 'sixm\sixm.dll')
function Get-Sixm([bool]$fresh = $false) {
    $have = -not @($SixmNeed | Where-Object { -not (Test-Path -LiteralPath (Join-Path $SixmDir "mods\$_")) })
    if ($have -and -not $fresh -and $script:sixmChecked) { return $true }
    $script:sixmChecked = $true
    $tmp = Join-Path $env:TEMP "jaxe-sixm-$(Get-Random)"
    try {
        $haveTag = "$(Get-Content -LiteralPath (Join-Path $SixmDir 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
        # The release lookup and downloads run off the window's thread (done on it, every Play with multiplayer on
        # froze the launcher until they ended). The result: 'current', the new release's tag, or an error text.
        $got = Invoke-Background {
            param($SixmRepo, $have, $haveTag, $tmp)
            $ErrorActionPreference = 'Stop'
            $ProgressPreference = 'SilentlyContinue'
            try {
                New-Item -ItemType Directory -Force $tmp | Out-Null
                [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                $h = @{ 'User-Agent' = 'jaxe-launcher' }
                # Windows PowerShell sends a JSON array down the pipe as one object: kept in a variable first.
                $all = Invoke-RestMethod "https://api.github.com/repos/$SixmRepo/releases?per_page=40" -Headers $h -TimeoutSec 20
                $rels = @($all | Where-Object { -not $_.prerelease -and -not $_.draft })
                # Since p11.35 a release carries sixm_host.dll and sixm.dll as files of their own (the standalone zip is
                # gone), with SHA256SUMS.txt: both come from the newest release that has them, each checked.
                $client = $rels | Where-Object { ($_.assets.name -contains 'sixm.dll') -and ($_.assets.name -contains 'sixm_host.dll') } | Select-Object -First 1
                if (-not $client) { return 'error: no sixm release found' }
                if ($have -and $haveTag -eq $client.tag_name) { return 'current' }
                $sums = @{}
                $s = $client.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' } | Select-Object -First 1
                if ($s) {
                    $f = Join-Path $tmp 'sums.txt'
                    Invoke-WebRequest $s.browser_download_url -OutFile $f -UseBasicParsing -Headers $h -TimeoutSec 60
                    foreach ($l in Get-Content -LiteralPath $f) { if ($l -match '^([0-9a-fA-F]{64})\s+\*?(\S+)$') { $sums[$Matches[2]] = $Matches[1] } }
                }
                $x = Join-Path $tmp 'mods'
                New-Item -ItemType Directory -Force (Join-Path $x 'sixm') | Out-Null
                foreach ($name in 'sixm_host.dll', 'sixm.dll') {
                    $a = $client.assets | Where-Object { $_.name -eq $name } | Select-Object -First 1
                    $out = if ($name -eq 'sixm.dll') { Join-Path $x 'sixm\sixm.dll' } else { Join-Path $x $name }
                    Invoke-WebRequest $a.browser_download_url -OutFile $out -UseBasicParsing -Headers $h -TimeoutSec 300
                    # A file with a sum must match it; GitHub's own digest is the check when the release lists none for it.
                    $want = if ($sums[$name]) { $sums[$name] } elseif ("$($a.digest)" -like 'sha256:*') { "$($a.digest)".Substring(7) } else { '' }
                    if ($want -and (Get-FileHash -LiteralPath $out -Algorithm SHA256).Hash -ne $want.ToUpperInvariant()) { return "error: $name does not match its checksum" }
                }
                $client.tag_name
            } catch { "error: $($_.Exception.Message)" }
        } @($SixmRepo, $have, $haveTag, $tmp) 360
        if ($got -eq 'current') { return $true }
        if (-not $got -or "$got".StartsWith('error:')) { return $have }
        $x = Join-Path $tmp 'mods'
        foreach ($f in $SixmNeed) { if (-not (Test-Path -LiteralPath (Join-Path $x $f))) { throw "the download has no $f" } }
        $to = Join-Path $SixmDir 'mods'
        if (Test-Path -LiteralPath $to) { Remove-Item -LiteralPath $to -Recurse -Force }
        New-Item -ItemType Directory -Force $SixmDir | Out-Null
        Copy-Item -LiteralPath $x $to -Recurse -Force
        Set-Content -LiteralPath (Join-Path $SixmDir 'version.txt') $got
        Get-ChildItem -LiteralPath $SixmDir -Recurse -File | Unblock-File -ErrorAction SilentlyContinue
        $true
    } catch { $have }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Set-Sixm($on) {
    $mods = Join-Path $Root 'mods'
    if ($on -and (Get-Sixm)) {
        $from = Join-Path $SixmDir 'mods'
        # sixm's own in-game update writes a newer sixm.dll into mods\sixm: that copy is kept, not put back.
        foreach ($f in @(Get-ChildItem -LiteralPath $from -Recurse -File)) {
            $rel = $f.FullName.Substring($from.Length).TrimStart('\')
            $to = Join-Path $mods $rel
            if ($rel -eq 'sixm\sixm.dll' -and (Test-Path -LiteralPath $to) -and (Get-Item -LiteralPath $to).LastWriteTime -gt $f.LastWriteTime) { continue }
            New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
            Copy-Item -LiteralPath $f.FullName $to -Force -ErrorAction SilentlyContinue
        }
        return $true
    }
    # Off (or not available): its host goes, so nothing of it loads; its settings and logs in mods\ stay.
    $hostDll = Join-Path $mods 'sixm_host.dll'
    if (Test-Path -LiteralPath $hostDll) { Remove-Item -LiteralPath $hostDll -Force -ErrorAction SilentlyContinue }
    $false
}
function Update-Sixm {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update multiplayer.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Get-Sixm $true)) { Show-Msg 'sixm could not be downloaded (offline?). Try again later.' 'OK' 'Warning' | Out-Null; return }
    $v = "$(Get-Content -LiteralPath (Join-Path $SixmDir 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
    $live = Join-Path $Root 'mods\sixm\sixm.dll'
    if (Test-Path -LiteralPath $live) { Copy-Item -LiteralPath (Join-Path $SixmDir 'mods\sixm\sixm.dll') $live -Force -ErrorAction SilentlyContinue }
    if ($s.Multiplayer -eq 'On') { [void](Set-Sixm $true) }
    Show-Msg "Multiplayer (sixm) updated to $v." | Out-Null
}

# Kerosene (MIT; github.com/ACDevkit/Kerosene): a second mod menu (F12), Off by default. Its host ViceHook.dll and data come
# from the pinned release (hash checked) into kerosene\; the menu itself is our rebuild (kerosene-patched\, the source
# change in kerosene-patched\kerosene.patch): F12 opens it, no pad combo opens it (the pad still navigates it), and its
# quick actions (clean mode, ghost, no-clip, first person) have no key unless the player picks one in its settings.
# On: ViceHook.dll, Kerosene.asi and Kerosene\ go in mods\ (the mods loader loads ViceHook, ViceHook its .asi).
$KeroseneTag = 'v0.10.1-alpha'
$KeroseneUrl = 'https://api.github.com/repos/ACDevkit/Kerosene/releases/assets/857358429'  # v0.10.1-alpha's build for this host
$KeroseneSha = 'EAE4D5C6810EFA65087279B0241FBA6A45CDFAA9B43CEE0549D60D37D0FEF537'
$KeroseneDir = Join-Path $Root 'kerosene'
function Get-Kerosene([bool]$fresh = $false) {
    $have = Test-Path -LiteralPath (Join-Path $KeroseneDir 'mods\ViceHook.dll')
    if ($have -and -not $fresh) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-kerosene-$(Get-Random)"
    $new = "$KeroseneDir.new"
    try {
        $x = Invoke-Background $PinnedFetch @($KeroseneUrl, $KeroseneSha, $tmp) 120
        if (-not $x -or -not (Test-Path -LiteralPath (Join-Path $x 'mods\ViceHook.dll'))) { return $have }
        # The new copy is made whole beside the old one and then takes its place: a failure leaves the old one as it was.
        if (Test-Path -LiteralPath $new) { Remove-Item -LiteralPath $new -Recurse -Force }
        New-Item -ItemType Directory -Force $new | Out-Null
        Copy-Item -LiteralPath (Join-Path $x 'mods') $new -Recurse -Force -ErrorAction Stop
        Set-Content -LiteralPath (Join-Path $new 'version.txt') $KeroseneTag
        if (-not (Test-Path -LiteralPath (Join-Path $new 'mods\ViceHook.dll'))) { return $have }
        if (Test-Path -LiteralPath $KeroseneDir) { Remove-Item -LiteralPath $KeroseneDir -Recurse -Force -ErrorAction Stop }
        [IO.Directory]::Move($new, $KeroseneDir)
        Get-ChildItem -LiteralPath $KeroseneDir -Recurse -File | Unblock-File -ErrorAction SilentlyContinue
        $true
    } catch { Test-Path -LiteralPath (Join-Path $KeroseneDir 'mods\ViceHook.dll') }
    finally {
        foreach ($d in $tmp, $new) { if (Test-Path -LiteralPath $d) { Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue } }
    }
}
function Set-Kerosene($on) {
    $mods = Join-Path $Root 'mods'
    $patched = Join-Path $Root 'kerosene-patched\Kerosene.asi'
    if ($on -and (Test-Path -LiteralPath $patched) -and (Get-Kerosene)) {
        New-Item -ItemType Directory -Force $mods | Out-Null
        Copy-Item -LiteralPath (Join-Path $KeroseneDir 'mods\ViceHook.dll') $mods -Force -ErrorAction SilentlyContinue
        Copy-Item -LiteralPath $patched $mods -Force -ErrorAction SilentlyContinue
        # Its data folder: the player's settings.ini in it is kept.
        & robocopy (Join-Path $KeroseneDir 'mods\Kerosene') (Join-Path $mods 'Kerosene') /E /XF settings.ini /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        return (Test-Path -LiteralPath (Join-Path $mods 'ViceHook.dll'))
    }
    # Off: host and menu go, so nothing of it loads; its settings in mods\Kerosene stay.
    foreach ($f in 'ViceHook.dll', 'Kerosene.asi') { Remove-Item -LiteralPath (Join-Path $mods $f) -Force -ErrorAction SilentlyContinue }
    $false
}
function Update-Kerosene {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update Kerosene.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Get-Kerosene $true)) { Show-Msg 'Kerosene could not be downloaded (offline?). Try again later.' 'OK' 'Warning' | Out-Null; return }
    if ($s.Kerosene -eq 'On') { [void](Set-Kerosene $true) }
    $newer = ''
    try {
        $rel = Invoke-RestMethod 'https://api.github.com/repos/ACDevkit/Kerosene/releases/latest' -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 20
        if ($rel.tag_name -and $rel.tag_name -ne $KeroseneTag) { $newer = " Kerosene $($rel.tag_name) is out upstream: it comes with a jaxe update (rebuilt without the pad combo and quick keys)." }
    } catch {}
    Show-Msg "Kerosene $KeroseneTag is installed and checked.$newer" | Out-Null
}

# DirectX 12 Agility SDK runtime (Microsoft, redistributable) in bin\D3D12. jaxe.exe names the one version it runs with
# (its D3D12SDKVersion export): another D3D12Core.dll there gives no device at all, so the files are kept at exactly
# that version. Each start checks them and fetches that package from nuget.org (hash checked) when missing or not it;
# Tools > Update DirectX does the same on demand. Each jaxe update moves the exe and this pin to the newest SDK.
$AgilityVer = '1.621.0'
$AgilitySha = '560FB6B1904812529FB505A71840674EC1F34BBE48FBA47729170370CDAF0141'
function Test-Agility {
    $core = Join-Path $Bin 'D3D12\D3D12Core.dll'
    (Test-Path -LiteralPath $core) -and "$((Get-Item -LiteralPath $core).VersionInfo.FileVersion)".StartsWith("$AgilityVer.")
}
function Get-Agility([bool]$force = $false) {
    if (-not $force -and (Test-Agility)) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-agility-$(Get-Random)"
    try {
        $x = Invoke-Background $PinnedFetch @("https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/$AgilityVer/microsoft.direct3d.d3d12.$AgilityVer.nupkg", $AgilitySha, $tmp) 120
        if (-not $x) { return (Test-Agility) }
        $src = Join-Path $x 'build\native\bin\x64'
        $to = Join-Path $Bin 'D3D12'
        New-Item -ItemType Directory -Force $to | Out-Null
        foreach ($f in 'D3D12Core.dll', 'd3d12SDKLayers.dll') { Copy-Item -LiteralPath (Join-Path $src $f) $to -Force -ErrorAction Stop }
        Get-ChildItem -LiteralPath $to -File | Unblock-File -ErrorAction SilentlyContinue
        Test-Agility
    } catch { Test-Agility }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Update-Agility {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update DirectX.' 'OK' 'Warning' | Out-Null; return }
    if (Get-Agility $true) { Show-Msg "DirectX 12 Agility SDK $AgilityVer is installed and checked (the version this jaxe build runs with)." | Out-Null }
    else { Show-Msg 'The DirectX 12 Agility SDK could not be downloaded (offline?). Try again later.' 'OK' 'Warning' | Out-Null }
}

# OptiScaler (GPL-3.0, nightly, shipped in optiscaler\): drives (a) OptiFG -> XeFG with XeLL low latency and MFG
# Unlocker (3x/4x on any card) and (b) Apex ANR FG V.B20 via FGInput=nvngxfg + FGNvngxReplacement. Loaded as
# winmm.dll beside the exe only while an OptiScaler pick is on; its ini is written each start with no GPU spoofing
# (spoofed, the layer would take an AMD card for another and drop its AMD crash fixes).
function Set-OptiScaler($opti) {
    $src = Join-Path $Root 'optiscaler'
    $dll = Join-Path $Bin 'winmm.dll'
    $ini = Join-Path $Bin 'OptiScaler.ini'
    $mark = Join-Path $Bin 'OptiScaler.jaxe'
    # A pick of ours over the player's own OptiScaler (no mark: not written by the launcher) is refused: theirs stays.
    if ($opti -and (Test-Path -LiteralPath $ini) -and -not (Test-Path -LiteralPath $mark)) {
        Show-Msg "Your own OptiScaler is installed in bin\ (winmm.dll and OptiScaler.ini). The launcher leaves it as it is, so the launcher's frame generation is off this time: your OptiScaler's own menu (Insert) sets it. Remove your files (winmm.dll, OptiScaler.ini) to use the launcher's picks instead." 'OK' 'Information' | Out-Null
        $script:OwnOpti = $true
        return $false
    }
    if ($opti -and (Test-Path -LiteralPath (Join-Path $src 'OptiScaler.dll'))) {
        Copy-Item -LiteralPath (Join-Path $src 'OptiScaler.dll') $dll -Force
        $n = [int]$opti.Count - 1
        $text = (Get-Content -LiteralPath (Join-Path $src 'OptiScaler.ini') -Raw)
        $own = Join-Path $Bin 'OptiScaler'
        New-Item -ItemType Directory -Force (Join-Path $own 'plugins') | Out-Null
        $libs = @{
            FfxDx12Path = 'fsr\amd_fidelityfx_loader_dx12.dll'
            FfxDx12SRPath = 'fsr\amd_fidelityfx_upscaler_dx12.dll'
            FfxDx12FGPath = 'fsr\amd_fidelityfx_framegeneration_dx12.dll'
        }
        if (Test-Path -LiteralPath (Join-Path $Bin 'xess\libxess.dll')) { $libs['XeSSPath'] = 'xess\libxess.dll' }
        $set = @{
            'Upscalers' = @{ Dx12Upscaler = $(if ($opti.Upscaler -eq 'xess') { 'xess' } else { 'ffx' }) }
            'Spoofing' = @{ Dxgi = 'false'; StreamlineSpoofing = 'false' }
            'Libraries' = $libs
            'Log' = @{ LogToFile = 'false' }
        }
        if ($opti.Fsr31) { $set['FSR'] = @{ UpscalerIndex = '1' } }
        # Its menu on Home: Insert (its default) also opens the mod menu (VISE), so both showed at once.
        $set['Menu'] = @{ ShortcutKey = '0x24' }
        if ($opti.Mode -eq 'anr') {
            $set['FrameGen'] = @{ Enabled = 'true'; FGInput = 'nvngxfg'; FGOutput = 'auto'; FGNvngxReplacement = 'Apex Neural Rendering FG'; DisableHudless = 'false' }
            # EnableDlssInputs hooks _nvngx.dll for jaxe's dlssfg.rs; Ffx/XeSS inputs keep OptiScaler sharpening active.
            $set['Inputs'] = @{ EnableDlssInputs = 'true'; EnableXeSSInputs = 'true'; EnableFsr2Inputs = 'false'; EnableFsr3Inputs = 'false'; EnableFfxInputs = 'true'; UseFfxInputs = 'true' }
            $set['fakenvapi'] = @{ UseFakenvapi = 'true'; ForceReflex = '0'; LowLatencyInput = 'auto'; LowLatencyOutput = 'auto' }
            $set['Plugins'] = @{ LoadAsiPlugins = 'false' }
        } else {
            # jaxe's own XeSS FG (xefg.rs, with XeLL sleep and markers each frame) fed through OptiScaler's XeFG with the
            # MFG Unlocker for 3x/4x on any card, as in 07.1. (OptiFG over jaxe's upscaler failed: XeFG could not make
            # its swap chain over the window's own, 80004005, and the title stayed at the menu; tested 12-07.)
            $set['FrameGen'] = @{ Enabled = 'true'; FGInput = 'xefg'; FGOutput = 'xefg' }
            $set['XeFG'] = @{ InterpolationCount = "$n"; OverrideInterpolationCount = "$n"; IgnoreInitChecks = 'true' }
            $set['Inputs'] = @{ EnableDlssInputs = 'false'; EnableXeSSInputs = 'false'; EnableFsr2Inputs = 'false'; EnableFsr3Inputs = 'false'; EnableFfxInputs = 'false' }
            # MFG Unlocker (MIT, optiscaler\plugins\MFGUnlocker.asi); OptiScaler loads its own XeSS FG files from
            # bin\OptiScaler\ (copies of ours), else its hooks never see jaxe's calls and the 2x limit holds.
            $set['Plugins'] = @{ LoadAsiPlugins = 'true' }
            $asi = Join-Path $src 'plugins\MFGUnlocker.asi'
            if (Test-Path -LiteralPath $asi) { Copy-Item -LiteralPath $asi (Join-Path $own 'plugins') -Force }
            foreach ($f in 'libxess_fg.dll', 'libxell.dll') {
                $from = Join-Path $Bin "xess\$f"
                if ((Test-Path -LiteralPath $from) -and -not (Test-Path -LiteralPath (Join-Path $own $f))) { Copy-Item -LiteralPath $from $own -Force }
            }
        }
        $section = ''
        $out = foreach ($line in ($text -split "`r?`n")) {
            if ($line -match '^\[(\w+)\]') { $section = $Matches[1] }
            elseif ($line -match '^(\w+)=' -and $set.ContainsKey($section) -and $set[$section].ContainsKey($Matches[1])) {
                $line = "$($Matches[1])=$($set[$section][$Matches[1]])"
            }
            $line
        }
        Set-Content -LiteralPath $ini -Value $out -Encoding ASCII
        # What the launcher wrote, so that only that is taken away again below.
        Set-Content -LiteralPath $mark -Value (Get-FileHash -LiteralPath $ini).Hash -Encoding ASCII
        return $true
    }
    # Only what the launcher wrote goes: its mark names the ini it wrote, unchanged since. A winmm.dll / OptiScaler.ini
    # the player installed for their own OptiScaler setup stays, also where it is the same OptiScaler build as ours
    # (the bytes alone took a manual install away at every start: players' own XeFG multi-frame setups).
    if ((Test-Path -LiteralPath $mark) -and (Test-Path -LiteralPath $ini) -and
        (Get-FileHash -LiteralPath $ini).Hash -eq (Get-Content -LiteralPath $mark -TotalCount 1)) {
        foreach ($f in $dll, $ini) { if (Test-Path -LiteralPath $f) { Remove-Item -LiteralPath $f -Force } }
    }
    if (Test-Path -LiteralPath $mark) { Remove-Item -LiteralPath $mark -Force }
    $false
}

# Ultrawide: the community ultrawide mod (wider output sizes with the right field of view and HUD), fetched once from
# its author's GitHub release (pinned, hash-checked) into ultrawide\, not shipped with us. jaxe.exe loads it itself
# (JAXE_ULTRAWIDE_DLL). Its options file is told the size; FOV and HUD settings stay as the player sets them there.
$UwUrl = 'https://github.com/outcome/VI-Ultrawide/releases/download/v0.1.6/dxgi.dll'
$UwSha = '668A2831C01467D7D9375156E5836AEFAF5FCB9A94F9C850ECAC63C3BA7E41DA'
$UwDir = Join-Path $Root 'ultrawide'
$UwDll = Join-Path $UwDir 'ultrawide-mod.dll'
# The size for the setting: Auto takes the primary monitor's own; else the size picked ("3440x1440 (21:9)").
function Get-UltrawideSize($pick) {
    if ($pick -eq 'Off') { return $null }
    if ($pick -like 'Auto*') {
        $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        if ($b.Width / [double]$b.Height -le 1.85) { return $null }
        return "$($b.Width)x$($b.Height)"
    }
    ($pick -split ' ')[0]
}
function Get-UltrawideMod($size) {
    if (-not (Test-Path -LiteralPath $UwDll)) {
        New-Item -ItemType Directory -Force $UwDir | Out-Null
        $tmp = "$UwDll.download"
        try {
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            $ProgressPreference = 'SilentlyContinue'
            Invoke-WebRequest -Uri $UwUrl -OutFile $tmp -UseBasicParsing -TimeoutSec 30
            if ((Get-FileHash -LiteralPath $tmp -Algorithm SHA256).Hash -ne $UwSha) { throw 'hash mismatch' }
            Move-Item -LiteralPath $tmp -Destination $UwDll -Force
        } catch {
            Remove-Item -LiteralPath $tmp -ErrorAction SilentlyContinue
            return $false
        }
    }
    $w, $h = $size -split 'x'
    $ini = Join-Path $UwDir 'uw-options.ini'
    $text = if (Test-Path -LiteralPath $ini) { [IO.File]::ReadAllText($ini) } else { '' }
    foreach ($kv in @(@('auto_res', 'false'), @('res_x', $w), @('res_y', $h))) {
        $pattern = "(?m)^[ \t]*$($kv[0])[ \t]*=.*$"
        if ($text -match $pattern) { $text = [regex]::Replace($text, $pattern, "$($kv[0]) = $($kv[1])") }
        else { $text += "`r`n$($kv[0]) = $($kv[1])`r`n" }
    }
    [IO.File]::WriteAllText($ini, $text)
    $true
}

# Intel XeSS (upscaler and frame generation): fetched once from Intel's own SDK release (pinned, hash-checked) into
# bin\xess with Intel's licence, only when XeSS is picked. Not shipped (its DLLs are ~100 MB).
$XessUrl = 'https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip'
$XessSha = '88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990'
function Get-Xess {
    $dir = Join-Path $Bin 'xess'
    if (@('libxess.dll', 'libxess_fg.dll', 'libxell.dll' | Where-Object { -not (Test-Path -LiteralPath (Join-Path $dir $_)) }).Count -eq 0) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-xess-$(Get-Random)"
    try {
        New-Item -ItemType Directory -Force $tmp, $dir | Out-Null
        $zip = Join-Path $tmp 'xess.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $XessUrl -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 900
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $XessSha) { throw 'hash mismatch' }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'x')
        foreach ($f in 'libxess.dll', 'libxess_fg.dll', 'libxell.dll') { Copy-Item -LiteralPath (Join-Path $tmp "x\bin\$f") $dir -Force }
        Copy-Item -LiteralPath (Join-Path $tmp 'x\LICENSE.txt') (Join-Path $dir 'LICENSE-XeSS.txt') -Force
        $true
    } catch { $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}

# Apex Neural Rendering FG (V.B20): fetched once from its GitHub release (pinned, hash-checked) into
# bin\OptiScaler\custom\Apex Neural Rendering FG, only when ANR is picked. Not shipped (no redistribution licence).
$AnrUrl = 'https://github.com/apex-compute/ANR/releases/download/FG-V.B20/anr-fg-V.B20-addon.zip'
$AnrSha = '750885D982B0E58E815004DA698999F3B85F20C84A28C33CC15AE54E555F70AE'
function Get-Anr {
    $dir = Join-Path $Bin 'OptiScaler\custom\Apex Neural Rendering FG'
    if (Test-Path -LiteralPath (Join-Path $dir 'dlssg\nvngx_dlssg.dll')) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-anr-$(Get-Random)"
    try {
        New-Item -ItemType Directory -Force $tmp, $dir | Out-Null
        $zip = Join-Path $tmp 'anr.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $AnrUrl -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 900
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $AnrSha) { throw 'hash mismatch' }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'x')
        $src = Join-Path $tmp 'x\Apex Neural Rendering FG'
        if (-not (Test-Path -LiteralPath (Join-Path $src 'dlssg\nvngx_dlssg.dll'))) { throw 'unexpected archive layout' }
        # -Path (not -LiteralPath, which takes the * as a name and copied nothing; its error did not stop the try).
        Copy-Item -Path (Join-Path $src '*') -Destination $dir -Recurse -Force -ErrorAction Stop
        Test-Path -LiteralPath (Join-Path $dir 'dlssg\nvngx_dlssg.dll')
    } catch { $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}

# The benchmark preset: one fixed set of settings so runs compare across builds and PCs (Series X, 1080p, FSR native,
# FSR 4, 60 fps cap, no frame generation, no Anti-Lag 2, game's ray tracing with low RT sun shadows, textures 2 levels
# down, LOD 0.5, grass 0.25, low shadows/reflections/volumetrics/hair, no motion blur, no vignette/depth of field, no mods
# menus or multiplayer). It only overrides this launch: jaxe.ini keeps the player's own settings.
$BenchPreset = [ordered]@{
    Profile = 'High end'; Console = 'Series X'; Resolution = '1080p'; Upscaler = 'FSR'; UpscaleQuality = 'Native'; FsrVersion = '4.1 (FSR 4)'
    FrameRate = '60'; FrameGen = 'Off'; AntiLag = 'Off'; Hdr = 'Off'; Ultrawide = 'Off'; Window = 'Borderless'; RayTracing = 'Profile'
    StreamBudget = 'Auto'; Vignette = 'Off'; DepthOfField = 'Off'; ModMenu = 'Off'; Kerosene = 'Off'; Multiplayer = 'Off'; Overlay = 'Off'
    D_texture_detail = '2 levels down'; D_texture_streaming_quality = 'Profile'; D_lod_scale = '0.5'; D_grass_lod = '0.25'; D_small_cull_threshold = '0'
    D_directional_shadow_quality = 'low'; D_reflection_quality = 'low'; D_global_illumination_quality = 'Profile'; D_volumetrics_quality = 'low'
    D_particle_quality = 'Profile'; D_hair_gpu_memory_budget = 'low'; D_rt_directional_shadows = 'low'; D_rt_dynamic_shadows = 'off'
    D_motion_blur = 'off'; D_upscaler_sharpening = 'Profile'; D_exposure = 'Profile'
}
function Start-Benchmark($s, $hw) {
    # _Bench: Save-Settings leaves jaxe.ini alone for this copy.
    $b = [ordered]@{ _Bench = '1' }; foreach ($k in $s.Keys) { $b[$k] = $s[$k] }
    foreach ($k in $BenchPreset.Keys) { if ($b.Contains($k)) { $b[$k] = $BenchPreset[$k] } }
    Start-Game $b $hw
}
function Start-Game($s, $hw) {
    # A second Play (a key, another button) while the window waits for a download of this one's would start it twice.
    if ($script:bgBusy) { return }
    if (-not (Test-Ready $s)) { return }
    # A newer build put beside the exe while the game ran (it cannot be replaced then) takes its place now.
    if (Test-Path -LiteralPath "$Exe.new") { Move-Item -LiteralPath "$Exe.new" $Exe -Force }
    Remove-OldMods
    # The mod menu (VISE) and multiplayer (sixm) together crashed at start (VISE recursed until its stack ran out):
    # with multiplayer on the mod menu stays out.
    $viseOn = $s.ModMenu -eq 'On' -and $s.Multiplayer -ne 'On'
    $script:viseWhy = 'it is not available (offline?).'
    # (the window closed while it waited for the mod menu's download: nothing is said, and below no game is started)
    if ($viseOn -and -not (Set-Vise $true) -and -not $script:closing) { Show-Msg "The mod menu (VISE) could not be used: $($script:viseWhy)`nThe game starts without it." | Out-Null }
    if (-not $viseOn) { [void](Set-Vise $false) }
    # The window was closed while it waited for the mod menu's download: no game is started from a closed launcher.
    if ($script:closing) { return }
    if ($s.Multiplayer -eq 'On' -and $s.Mods -eq 'Off') { Show-Msg 'Multiplayer needs System > Mods (mods folder) On. The game starts without it.' | Out-Null }
    elseif ($s.Multiplayer -eq 'On' -and -not (Set-Sixm $true)) { Show-Msg 'Multiplayer (sixm) could not be downloaded (offline?). The game starts without it.' | Out-Null }
    if ($s.Multiplayer -ne 'On') { [void](Set-Sixm $false) }
    # Kerosene loads through the mods folder; like the mod menu it stays out while multiplayer is on (untested together).
    $keroOn = $s.Kerosene -eq 'On' -and $s.Mods -ne 'Off' -and $s.Multiplayer -ne 'On'
    if ($keroOn -and -not (Set-Kerosene $true)) { Show-Msg 'Kerosene could not be downloaded (offline?). The game starts without it.' | Out-Null }
    if (-not $keroOn) { [void](Set-Kerosene $false) }
    if (-not (Get-Agility)) { Show-Msg "bin\D3D12 is not the DirectX 12 Agility SDK $AgilityVer this build runs with, and it could not be downloaded (offline?). The game may not start: try Tools > Update DirectX when online." 'OK' 'Warning' | Out-Null }
    Initialize-Cache
    Install-BundledSave
    [void](Sync-FromGame)
    $l = Get-Launch $hw $s
    # A DualSense connected: its adaptive triggers, light bar, R2 notch, haptics and touchpad come from jaxe's own HID
    # reader, which only runs while SDL does not read the pads; SDL is pointed at an empty folder so it stays out.
    # Any other pad keeps SDL. JAXE_DS_TRIGGERS=0 or JAXE_DUALSENSE=0 in Extra keeps SDL too.
    if ("$($s.Extra)" -notmatch '(?i)JAXE_(DS_TRIGGERS|DUALSENSE)\s*=\s*(0|off|false|no)\b') {
        # USB ids read VID_054C&PID_0CE6, Bluetooth ones VID&0002054C_PID&0CE6.
        $ds = @(Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match '(?i)VID[_&](0002)?054C[_&]PID[_&](0CE6|0DF2)' })
        if ($ds.Count) { $l.Env.JAXE_SDL_PATH = Join-Path $Bin 'no-sdl' }
    }
    if ($l.Env.JAXE_ULTRAWIDE_DLL -and -not (Get-UltrawideMod (Get-UltrawideSize $s.Ultrawide))) {
        Show-Msg "The ultrawide mod could not be downloaded (offline?). The game starts at the profile's own size, with bars." | Out-Null
        $l.Env.Remove('JAXE_ULTRAWIDE_DLL')
    }
    $needXess = ($l.Env.JAXE_UPSCALER -eq 'xess' -or $l.Env.JAXE_XESS_FG -or ($l.Opti -and $l.Opti.Mode -eq 'xefg'))
    if ($needXess -and -not (Get-Xess)) {
        Show-Msg "Intel's XeSS files could not be downloaded (offline?). FSR is used instead this time." | Out-Null
        if ($l.Env.JAXE_UPSCALER -eq 'xess') {
            $l.Env.JAXE_UPSCALER = 'fsr'
            if ($l.Opti) { $l.Opti.Upscaler = 'fsr' }
        }
        if ($l.Env.JAXE_XESS_FG -or ($l.Opti -and $l.Opti.Mode -eq 'xefg')) {
            if ($l.Env.Contains('JAXE_XESS_FG')) { $l.Env.Remove('JAXE_XESS_FG') }
            if ($l.Opti -and $l.Opti.Mode -eq 'xefg') { $l.Opti = $null }
            $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
            $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
            if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
        }
    }
    if ($l.Opti -and $l.Opti.Mode -eq 'anr' -and -not (Get-Anr)) {
        Show-Msg "Apex ANR FG could not be downloaded (offline?). FSR 2x is used instead this time." | Out-Null
        $l.Opti = $null
        $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
        $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
        if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
    }
    $script:OwnOpti = $false
    if (-not (Set-OptiScaler $l.Opti)) {
        if ($l.Opti -and $script:OwnOpti) {
            # The player's own OptiScaler does the frame generation: none of ours beside it.
            $l.Env.Remove('JAXE_XESS_FG'); $l.Env.Remove('JAXE_XESS_FG_UNCAPPED'); $l.Env.Remove('JAXE_FRAME_GENERATION'); $l.Env.Remove('JAXE_FRAME_GENERATOR')
            $l.Game['frame_generation'] = 'off'
        } elseif ($l.Opti) {
            if ($l.Opti.Mode -eq 'xefg') {
                Show-Msg "OptiScaler is missing from this install (optiscaler\). XeSS 2x is used instead this time." | Out-Null
                $l.Env.JAXE_XESS_FG = 2
            } else {
                Show-Msg "OptiScaler is missing from this install (optiscaler\). FSR 2x is used instead this time." | Out-Null
                $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
                $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
                if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
            }
        }
    }
    Set-FrameGenKey $l
    Set-GameSettings $l.Game
    Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" }
    $env:JAXE_GAME_DIR = $s.GameDir
    $env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = "$Root\data"
    $env:JAXE_FSR_PATH = "$Bin\fsr"; $env:JAXE_DLSS_PATH = "$Bin\dlss"; $env:JAXE_XESS_PATH = "$Bin\xess"
    foreach ($k in $l.Env.Keys) { Set-Item "env:$k" ([string]$l.Env[$k]) }
    New-Item -ItemType Directory -Force "$Root\logs", "$Root\data" | Out-Null
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $log = "$Root\logs\run-$stamp.log"
    @("$($hw.Cpu) | $($hw.Threads) threads | $($hw.RamGB) GB RAM | $($hw.Gpu) $($hw.Gen) $($hw.VramGB) GB", $l.Summary, "command: $($l.Cmd -join ' ')") +
        ($l.Game.GetEnumerator() | Sort-Object Name | ForEach-Object { "game: $($_.Name) = $($_.Value)" }) +
        (Get-ChildItem env: | Where-Object Name -match '^JAXE_' | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) +
        @($(if ($viseOn) { Get-ViseInfo } elseif ($s.ModMenu -eq 'On') { 'vise: left out (multiplayer is on)' } else { 'vise: off' })) |
        Set-Content "$Root\logs\settings-$stamp.txt"
    $a = @('run', "`"$(Join-Path $s.GameDir $GameExeName)`"", '--execute') + $l.Cmd + @('--')
    if ($s.Intro -eq 'Skip') { $a += '-skipToIIS' }
    # Rolling save backup: a copy of data\<title id>\saves before every start; the 3 newest copies are kept.
    try {
        $saveDir = Join-Path $Root "data\$TitleId\saves"
        if ($TitleId -and (Test-Path -LiteralPath $saveDir -PathType Container) -and @(Get-ChildItem -LiteralPath $saveDir -Force -ErrorAction SilentlyContinue).Count) {
            $bkRoot = Join-Path $Root "data\$TitleId\auto-backups"
            New-Item -ItemType Directory -Force $bkRoot | Out-Null
            Copy-Item -LiteralPath $saveDir -Destination (Join-Path $bkRoot "save-$(Get-Date -Format 'yyyyMMdd-HHmmss')") -Recurse -Force -ErrorAction Stop
            Get-ChildItem -LiteralPath $bkRoot -Directory -Filter 'save-*' | Sort-Object Name -Descending | Select-Object -Skip 3 | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
        }
    } catch { }
    # The log is the engine's output (stdout and stderr), as the reference launcher kept it.
    Start-Process -FilePath $Exe -WorkingDirectory $Root -ArgumentList $a -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru
}

function Reset-Shaders {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then use Fix Shaders.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Test-Path -LiteralPath $Cache)) { Show-Msg 'There is no shader cache to reset.' | Out-Null; return }
    $parent = Split-Path $Cache
    $old = Join-Path $parent "cache-old-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
    Move-Item -LiteralPath $Cache $old
    Get-ChildItem -LiteralPath $parent -Directory -Filter 'cache-old-*' | Sort-Object Name -Descending | Select-Object -Skip 1 | Remove-Item -Recurse -Force
    Show-Msg "Shader cache moved to $old. The next start compiles everything again (20 to 30 minutes, once)." | Out-Null
}

# A save shipped with the release (saves\*.zip): put in place at the first start of an install that has none.
function Install-BundledSave {
    if (-not $TitleId) { return }
    $saves = Join-Path $Root "data\$TitleId\saves"
    if (Test-Path -LiteralPath $saves) { if (@(Get-ChildItem -LiteralPath $saves -Recurse -Directory | Where-Object Name -match '^(SARC\d+|Player)~').Count) { return } }
    $zip = @(Get-ChildItem -LiteralPath (Join-Path $Root 'saves') -Filter '*.zip' -ErrorAction SilentlyContinue) | Select-Object -First 1
    if ($zip) { Import-SaveFrom $zip.FullName $true }
}

# Save presets shipped in saves\presets\ (zips): picked by name, put in place (the save there now is backed up).
function Load-SavePreset {
    if (-not (Set-Title $s.GameDir)) { Show-Msg "Pick the game folder first (the one with MicrosoftGame.Config and the game's .exe)." 'OK' 'Warning' | Out-Null; return }
    $dir = Join-Path $Root 'saves\presets'
    $d = New-Object Windows.Forms.OpenFileDialog -Property @{ Filter = 'Save preset|*.zip'; Title = 'Pick a save to start from'; InitialDirectory = $dir }
    if ($d.ShowDialog() -ne 'OK') { return }
    if ((Show-Msg "Load the save '$([IO.Path]::GetFileNameWithoutExtension($d.FileName))'? The save you have now is backed up first." 'YesNo' 'Question') -ne 'Yes') { return }
    Import-SaveFrom $d.FileName $false
}

function Import-Save {
    if (-not (Set-Title $s.GameDir)) { Show-Msg "Pick the game folder first (the one with MicrosoftGame.Config and the game's .exe)." 'OK' 'Warning' | Out-Null; return }
    $d = New-Object Windows.Forms.OpenFileDialog -Property @{ Filter = 'Save zip or another install (jaxe.exe)|*.zip;jaxe.exe'; Title = 'Pick a save zip (SARCxxxx~...zip) or the jaxe.exe of another install' }
    if ($d.ShowDialog() -ne 'OK') { return }
    Import-SaveFrom $d.FileName $false
}

function Import-SaveFrom($file, $quiet) {
    $data = Join-Path $Root 'data'; $id = $TitleId
    $d = [pscustomobject]@{ FileName = $file }
    $here = Join-Path $data $id
    $backup = Join-Path $data "save-backup-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
    $tmp = Join-Path $env:TEMP "jaxe-save-$(Get-Random)"
    $replace = {
        param($src, $part)
        $to = Join-Path $here $part
        if (Test-Path -LiteralPath $to) { New-Item -ItemType Directory -Force $backup | Out-Null; Move-Item -LiteralPath $to (Join-Path $backup (Split-Path $part -Leaf)) }
        New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
        Copy-Item -LiteralPath $src $to -Recurse
    }
    try {
        if ($d.FileName -like '*.exe') {
            $dir = Split-Path $d.FileName
            $mine = [IO.Path]::GetFullPath($here).TrimEnd('\')
            $from = @((Join-Path $dir "data\$id"), (Join-Path (Split-Path $dir) "data\$id"), (Join-Path $env:LOCALAPPDATA "jaxe\data\$id")) |
                Where-Object { [IO.Path]::GetFullPath($_).TrimEnd('\') -ne $mine -and (Test-Path -LiteralPath (Join-Path $_ 'saves')) } | Select-Object -First 1
            if (-not $from) { Show-Msg 'No save for this game found for that install. Nothing was imported.' 'OK' 'Error' | Out-Null; return }
            foreach ($part in 'saves', 'storage') { if (Test-Path -LiteralPath (Join-Path $from $part)) { & $replace (Join-Path $from $part) $part } }
            $what = "the save from $from"
        } else {
            # A save folder as it is (not zipped) is copied the same way as a zip's contents.
            if (Test-Path -LiteralPath $d.FileName -PathType Container) { New-Item -ItemType Directory -Force $tmp | Out-Null; Copy-Item -LiteralPath $d.FileName (Join-Path $tmp 'in') -Recurse }
            else { Expand-Archive -LiteralPath $d.FileName -DestinationPath $tmp }
            $dirs = @(Get-ChildItem -LiteralPath $tmp -Directory -Recurse | Where-Object Name -match '^(SARC\d+|Player)~')
            if (-not $dirs.Count) { Show-Msg 'No save slots found in that zip (expected SARC...~ or Player~ folders). Nothing was imported.' 'OK' 'Error' | Out-Null; return }
            $slot = Join-Path $tmp 'slot'
            New-Item -ItemType Directory -Force $slot | Out-Null
            foreach ($x in $dirs) { Copy-Item -LiteralPath $x.FullName (Join-Path $slot $x.Name) -Recurse }
            & $replace $slot "saves\0009000000000001\00000000-0000-0000-0000-0000$($id.ToLower())"
            $storage = @(Get-ChildItem -LiteralPath $tmp -Directory -Recurse | Where-Object Name -eq 'storage') | Select-Object -First 1
            if ($storage) { & $replace $storage.FullName 'storage' }
            $what = "$($dirs.Count) save folder(s)$(if ($storage) { ' and storage' })"
        }
        $kept = if (Test-Path -LiteralPath $backup) { "`nThe previous save was moved to $backup." } else { '' }
        if (-not $quiet) { Show-Msg "Imported $what.$kept" | Out-Null }
    } catch { if (-not $quiet) { Show-Msg "Import failed: $($_.Exception.Message)" 'OK' 'Error' | Out-Null } }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}

function ConvertTo-Version($tag) { if ("$tag" -match '^v?(\d+(\.\d+){1,3})') { [version]$Matches[1] } }
# The release zip of this build is jaxe-v<version>.zip; it is unpacked over this install, keeping what the
# player made (settings, saves, shader cache, logs).
function Install-Update($r) {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update.' 'OK' 'Warning' | Out-Null; return }
    $asset = @($r.assets | Where-Object { $_.name -like 'jaxe-v*.zip' }) | Select-Object -First 1
    if (-not $asset) { Show-Msg 'The release has no zip for this build. Opening its page instead.' | Out-Null; Start-Process $r.html_url; return }
    $tmp = Join-Path $env:TEMP "jaxe-update-$(Get-Random)"
    $keep = 'jaxe.ini', 'data', 'cache', 'logs', 'ultrawide'
    try {
        New-Item -ItemType Directory -Force $tmp | Out-Null
        $zip = Join-Path $tmp $asset.name
        $out = Join-Path $tmp 'x'
        # Downloaded and unpacked off the window's thread: done on it, the launcher froze ("not responding") for the
        # whole ~95 MB download.
        $got = Invoke-Background {
            param($Url, $Size, $Zip, $Out)
            $ErrorActionPreference = 'Stop'
            $ProgressPreference = 'SilentlyContinue'
            try {
                [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                Invoke-WebRequest $Url -OutFile $Zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 600
                # A download that stopped short is not unpacked over the install.
                $len = (Get-Item -LiteralPath $Zip).Length
                if ($Size -gt 0 -and $len -ne $Size) { return "the download is incomplete ($len of $Size bytes)" }
                Expand-Archive -LiteralPath $Zip -DestinationPath $Out
                'ok'
            } catch { "$($_.Exception.Message)" }
        } @($asset.browser_download_url, [int64]$asset.size, $zip, $out) 900
        if ($got -ne 'ok') { throw $(if ($got) { $got } else { 'the download took too long or was stopped' }) }
        $src = @(Get-ChildItem -LiteralPath $out -Recurse -Filter 'jaxe.ps1' | Sort-Object { $_.FullName.Length }) | Select-Object -First 1
        if (-not $src) { throw 'the zip has no launcher' }
        foreach ($item in Get-ChildItem -LiteralPath $src.DirectoryName -Force) {
            if ($keep -contains $item.Name -and (Test-Path -LiteralPath (Join-Path $Root $item.Name))) { continue }
            Copy-Item -LiteralPath $item.FullName -Destination $Root -Recurse -Force
        }
        Show-Msg "Updated to $($r.tag_name). The launcher starts again." | Out-Null
        Start-Process -FilePath (Join-Path $Root 'jaxe Launcher.cmd') -WorkingDirectory $Root
        if ($f) { $f.Close() }
    } catch { Show-Msg "Update failed: $($_.Exception.Message)`nYour settings and saves were not touched; the release page opens." 'OK' 'Error' | Out-Null; Start-Process $r.html_url }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Check-Update {
    # Updates come from the GitHub releases (downloads from git.gtahub.st stalled just before their end, so the update
    # never finished); git.gtahub.st only when GitHub can't be reached.
    $h = @{ 'User-Agent' = 'jaxe-launcher' }
    try { $r = Invoke-RestMethod "https://api.github.com/repos/$MirrorRepo/releases/latest" -Headers $h -TimeoutSec 10 }
    catch {
        try { $r = Invoke-RestMethod "https://git.gtahub.st/api/v1/repos/$Repo/releases/latest" -Headers $h -TimeoutSec 10 }
        catch { Show-Msg "Could not check for updates: $($_.Exception.Message)" 'OK' 'Warning' | Out-Null; return }
    }
    $asset = @($r.assets | Where-Object { $_.name -like 'jaxe-v*.zip' }) | Select-Object -First 1
    $latest = if ($asset -and $asset.name -match '^jaxe-v(.+)\.zip$') { $Matches[1] } else { $null }
    if (-not $latest) { Show-Msg 'No release of this build yet.' | Out-Null; return }
    $new = ConvertTo-Version $latest; $mine = ConvertTo-Version $Version
    if (-not $mine -or ($new -and $new -gt $mine)) {
        if ((Show-Msg "New version $latest (you have $(if ($Version) { $Version } else { 'an unknown version' })). Install it now?`nYour settings, saves, shader cache and logs stay." 'YesNo' 'Question') -eq 'Yes') { Install-Update $r }
    } else { Show-Msg "You have the latest version ($Version)." | Out-Null }
}

# A desktop shortcut with jaxe's icon, made once (deleting it is respected: jaxe.ini remembers it was made).
function New-DesktopShortcut($s) {
    if ($s.Shortcut -eq 'Made') { return }
    try {
        $lnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'jaxe.lnk'
        $sh = New-Object -ComObject WScript.Shell
        $l = $sh.CreateShortcut($lnk)
        $l.TargetPath = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $l.Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`""
        $l.WorkingDirectory = $Root
        $l.IconLocation = "$(Join-Path $Root 'jaxe.ico'),0"
        $l.Description = 'jaxe launcher'
        $l.Save()
        $s.Shortcut = 'Made'; Save-Settings $s
    } catch { }
}

# The game's settings file back to defaults (the F10 menu's choices included); the launcher's own settings stay.
function Reset-GameSettings {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Set-Title $s.GameDir)) { Show-Msg 'Pick the game folder first.' 'OK' 'Warning' | Out-Null; return }
    $file = Join-Path $Root "data\$TitleId\settings.ini"
    if (Test-Path -LiteralPath $file) { Move-Item -LiteralPath $file "$file.old" -Force }
    Show-Msg "In-game settings reset (the old file is settings.ini.old). The launcher's profile applies at the next Play." | Out-Null
}
# The newest logs and settings in one zip on the desktop, for a bug report (the user name is taken out of paths).
# The newest run logs and settings, plus the crash records: jaxe's crashes.log and the game's own crash report
# (data\<title>\temp\*.crash.log: the mission and its stage, the player's place and vehicle, the scripts running
# when it went down). The user name in paths is replaced. Returns the zip's path (in TEMP) or $null.
function New-LogBundle {
    $logs = Join-Path $Root 'logs'
    $files = @(Get-ChildItem -LiteralPath $logs -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 6)
    if ($TitleId) {
        $data = Join-Path $Root "data\$TitleId"
        $files += @(Get-ChildItem -LiteralPath (Join-Path $data 'temp') -Filter '*.crash.log' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 3)
        $files += @(Get-Item -LiteralPath (Join-Path $data 'crashes.log'), (Join-Path $data 'settings.ini') -ErrorAction SilentlyContinue)
    }
    if (-not $files) { return $null }
    $tmp = Join-Path $env:TEMP "jaxe-logs-$(Get-Random)"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    foreach ($f in $files) {
        $text = [IO.File]::ReadAllText($f.FullName) -replace [regex]::Escape($env:USERNAME), 'user'
        [IO.File]::WriteAllText((Join-Path $tmp $f.Name), $text)
    }
    $zip = Join-Path $env:TEMP "jaxe-logs-$(Get-Date -Format 'yyyyMMdd-HHmmss').zip"
    Compress-Archive -Path (Join-Path $tmp '*') -DestinationPath $zip -Force
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    $zip
}

function Save-Logs {
    $zip = New-LogBundle
    if (-not $zip) { Show-Msg 'There are no logs yet: play once first.' | Out-Null; return }
    $dest = Join-Path ([Environment]::GetFolderPath('Desktop')) (Split-Path $zip -Leaf)
    Move-Item -LiteralPath $zip $dest -Force
    Show-Msg "Logs saved to your desktop:`n$dest`nAttach that zip to your report." | Out-Null
    Start-Process explorer.exe "/select,`"$dest`""
}

# Compiles every shader pipeline earlier runs met, in a window of its own with progress, without the game (all cores).
function Start-Compile {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Test-Path -LiteralPath $Exe)) { return }
    if (Test-Path -LiteralPath "$Exe.new") { Move-Item -LiteralPath "$Exe.new" $Exe -Force }
    Initialize-Cache
    # The game's own switches (the AMD crash fix's change the translated shaders): compiled without them, every
    # pipeline was made again at the next game start on RX 6000 cards (Auto turns the fix on there).
    Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" }
    $l = Get-Launch $hw $s
    foreach ($k in $l.Env.Keys) { Set-Item "env:$k" ([string]$l.Env[$k]) }
    $env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = "$Root\data"; $env:JAXE_GAME_DIR = $s.GameDir
    try { $p = Start-Process -FilePath $Exe -ArgumentList 'precompile' -WorkingDirectory $Root -Wait -PassThru }
    catch { Show-Msg "Windows did not let jaxe.exe start ($($_.Exception.Message)).`nIf a security prompt or your antivirus asked about jaxe.exe, allow it, then Compile Shaders again." 'OK' 'Warning' | Out-Null; return }
    if ($p.ExitCode -eq 3) { Show-Msg "Nothing to compile yet.`nThe list of the game's shaders is made while you play: play once (the first start compiles as it goes), then Compile Shaders makes them all ahead of time after updates." 'OK' 'Information' | Out-Null; return }
    if ($p.ExitCode -ne 0) { Show-Msg "Compiling stopped with an error (code $($p.ExitCode)). Tools > Save Logs and post the zip in bug-reports." 'OK' 'Warning' | Out-Null; return }
    Show-Msg 'Shaders compiled. The game starts without compiling now (until a driver or jaxe update).' | Out-Null
}

# ---------- window ----------
try {
$hw = Get-Hardware
$s = Load-Settings
# Files from a downloaded zip carry Windows' 'from the internet' mark: starting jaxe.exe then asks first, and a
# cancelled prompt broke Compile Shaders ('operation was canceled by the user'). Our own files only.
foreach ($d in $Bin, (Join-Path $Root 'optiscaler')) {
    if (Test-Path -LiteralPath $d) { Get-ChildItem -LiteralPath $d -Recurse -File -ErrorAction SilentlyContinue | Unblock-File -ErrorAction SilentlyContinue }
}
if ($s.CacheDir) { $Cache = $s.CacheDir }
if (-not (Get-Process jaxe -ErrorAction SilentlyContinue)) { Remove-OldMods }
# -Tune <fps>: the tuner without the window (and without its question).
if ($Tune) { Invoke-Tune $Tune; exit }
if ($NoGui) { if ($Benchmark) { Start-Benchmark $s $hw | Out-Null } else { Start-Game $s $hw | Out-Null }; exit }

Add-Type -Namespace jaxeLauncher -Name Dwm -MemberDefinition '[DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(System.IntPtr h, int a, ref int v, int s);'
Add-Type -Namespace jaxeLauncher -Name Win32 -MemberDefinition '[DllImport("user32.dll")] public static extern System.IntPtr SendMessage(System.IntPtr h, int m, int w, int l);'
Add-Type -Namespace jaxeLauncher -Name Ux -MemberDefinition '[DllImport("uxtheme.dll", EntryPoint="#135")] public static extern int SetPreferredAppMode(int mode); [DllImport("uxtheme.dll", EntryPoint="#136")] public static extern void FlushMenuThemes(); [DllImport("uxtheme.dll", CharSet=CharSet.Unicode)] public static extern int SetWindowTheme(System.IntPtr h, string a, string b); [DllImport("user32.dll")] public static extern bool GetScrollInfo(System.IntPtr h, int bar, int[] si);'
# Dark process mode (2 = ForceDark) so native scrollbars/menus use dark styling where Windows supports it.
try { [void][jaxeLauncher.Ux]::SetPreferredAppMode(2); [jaxeLauncher.Ux]::FlushMenuThemes() } catch { }

# ---- Languages (System > Language) ----
# $i18n[<language>][<key>] holds the launcher's texts; T(<key>) gives the text of the picked language, the English one
# when that language has none (Espanol is still empty), and the key itself when English has none either.
# Row labels (lbl.*), help texts (help.*), page titles (page.*), the Play cards (play.*) and the Tools (tool.*) are filled
# into the English table from the very literals that build the UI, so every English text stays exactly what it was.
$LangEs = 'Espa' + [string][char]0xF1 + 'ol'
$LangPt = 'Portugu' + [string][char]0xEA + 's'
$LangFr = 'Fran' + [string][char]0xE7 + 'ais'
$LangRu = -join ([char[]]@(0x420, 0x443, 0x441, 0x441, 0x43A, 0x438, 0x439))
$LangDe = 'Deutsch'
$LangZhS = -join ([char[]]@(0x7B80, 0x4F53, 0x4E2D, 0x6587))
$LangZhT = -join ([char[]]@(0x7E41, 0x9AD4, 0x4E2D, 0x6587))
$LangKo = -join ([char[]]@(0xD55C, 0xAD6D, 0xC5B4))
$LangJa = -join ([char[]]@(0x65E5, 0x672C, 0x8A9E))
$LangTr = 'T' + [string][char]0xFC + 'rk' + [string][char]0xE7 + 'e'
# Language picker labels: bilingual display names. The underlying $i18n key (what jaxe.ini stores and T() reads) is the plain name before the bracket.
$LangShow = [ordered]@{}
$LangShow['English'] = 'English'
$LangShow[$LangEs] = $LangEs + ' (Spanish)'
$LangShow[$LangPt] = $LangPt + ' (Portuguese)'
$LangShow[$LangFr] = $LangFr + ' (French)'
$LangShow[$LangRu] = $LangRu + ' (Russian)'
$LangShow[$LangDe] = $LangDe + ' (German)'
$LangShow[$LangTr] = $LangTr + ' (Turkish)'
$LangShow[$LangZhS] = $LangZhS + ' (Chinese Simplified)'
$LangShow[$LangZhT] = $LangZhT + ' (Chinese Traditional)'
$LangShow[$LangKo] = $LangKo + ' (Korean)'
$LangShow[$LangJa] = $LangJa + ' (Japanese)'
function Get-LangKey($v) { return [string](([string]$v) -replace '\s*\([^)]+\)$', '') }
function Get-LangLabel($v) { $k = Get-LangKey $v; if ($script:LangShow.Contains($k)) { return [string]$script:LangShow[$k] }; return [string]$v }
$i18n = @{}
$i18n['English'] = @{
    'nav.Play' = 'Play'; 'nav.Graphics' = 'Graphics'; 'nav.Detail' = 'Detail'; 'nav.System' = 'System'; 'nav.Tools' = 'Tools'; 'nav.Changelog' = 'Changelog'
    'btn.play' = 'PLAY - F5'; 'btn.resetTab' = 'Reset tab'; 'btn.controls' = '? Controls'; 'btn.switches' = 'Switches'
    'footer.launchWith' = 'LAUNCH WITH'; 'footer.tweak' = 'custom tweak'; 'footer.tweaks' = 'custom tweaks'
    'search.placeholder' = 'Search settings...'
    'slot.Load' = 'Load'; 'slot.Save' = 'Save'; 'slot.word' = 'Slot'
    'slot.load3' = 'Load Slot 3'; 'slot.save3' = 'Save Slot 3'; 'slot.load4' = 'Load Slot 4'; 'slot.save4' = 'Save Slot 4'
    'play.gameFolder' = 'Game folder'; 'play.browse' = 'Browse...'; 'play.openGame' = 'Open Game Folder'; 'play.openSaves' = 'Open Saves/Data'
    'play.profile' = 'Profile'; 'play.detect' = 'Detect best settings for this PC'; 'play.tune' = 'Tune for this fps (runs the game)'
    'play.tuneNote' = 'Tune runs a benchmark: the game restarts several times by itself (up to 25 min).'
    'search.found.one' = '{0} setting found in Graphics, Detail and System. Changes here are live.'
    'search.found.many' = '{0} settings found in Graphics, Detail and System. Changes here are live.'
    'lbl.UiScale' = 'UI scale'
    'help.UiScale' = 'Scales the entire launcher UI (fonts, row heights, sidebar, cards, and buttons) for 1080p, 1440p, or 4K displays. Auto scales smoothly with window width.'
    'tool.Copy Launch Info' = 'Copy Launch Info'; 'tooldesc.Copy Launch Info' = 'Copies your detected GPU/VRAM, active profile, resolution, upscaler, and JAXE_* switches to the clipboard for troubleshooting.'; 'msg.launchInfoCopied' = 'Launch info copied to clipboard!'
}
$i18n[$LangEs] = @{}
# Slots for the other languages: empty until translated; T / TL fall back to English for every missing or empty key.
$i18n[$LangPt] = @{}; $i18n[$LangFr] = @{}; $i18n[$LangRu] = @{}; $i18n[$LangDe] = @{}
$i18n[$LangZhS] = @{}; $i18n[$LangZhT] = @{}; $i18n[$LangKo] = @{}; $i18n[$LangJa] = @{}
$i18n[$LangTr] = @{}
# Espanol: key|text lines, ASCII-safe (\uXXXX escapes, \n = new line). Anything not listed falls back to English.
$esData = @'
nav.Play|Jugar
nav.Graphics|Gr\u00e1ficos
nav.Detail|Detalle
nav.System|Sistema
nav.Tools|Herramientas
nav.Changelog|Novedades
btn.play|JUGAR - F5
btn.resetTab|Reiniciar
btn.controls|? Controles
btn.switches|Variables
footer.launchWith|INICIAR CON
footer.tweak|ajuste personalizado
footer.tweaks|ajustes personalizados
search.placeholder|Buscar ajustes...
search.title|Resultados de b\u00fasqueda
search.none|Ning\u00fan ajuste coincide con tu b\u00fasqueda.
search.found.one|{0} ajuste encontrado en Gr\u00e1ficos, Detalle y Sistema. Los cambios aqu\u00ed son inmediatos.
search.found.many|{0} ajustes encontrados en Gr\u00e1ficos, Detalle y Sistema. Los cambios aqu\u00ed son inmediatos.
slot.Load|Cargar
slot.Save|Guardar
slot.word|Ranura
slot.load3|Cargar Ranura 3
slot.save3|Guardar Ranura 3
slot.load4|Cargar Ranura 4
slot.save4|Guardar Ranura 4
play.gameFolder|Carpeta del juego
play.browse|Examinar...
play.openGame|Carpeta del juego
play.openSaves|Partidas y datos
play.profile|Perfil
play.detect|Detectar mejores ajustes para este PC
play.tune|Ajustar fps (ejecuta el juego)
play.tuneNote|Ajustar ejecuta una prueba: el juego se reinicia solo varias veces (hasta 25 min).
play.prof.High end|Gama alta \u2014 Series X\nDetalle completo y trazado de rayos, 1080p, FSR 4 nativo (solo antialiasing), tope de 60 fps. Para tarjetas de 12 GB+ y 24 GB+ de RAM.
play.prof.Low end|Gama baja \u2014 Series S\n1080p, FSR Performance (mitad de tama\u00f1o), 60 fps, menos detalle del mundo, sombras y memoria de texturas. Para tarjetas de 8 GB+ / 16 GB+ de RAM.
play.prof.Ultra|\u2605 Ultra \u2014 PC al m\u00e1ximo\nSeries X al m\u00e1ximo: 1440p, FSR Ultra Quality (0.77x), 60 fps, trazado de rayos completo y detalle ultra. Recomendado para 16 GB+ de VRAM / 32 GB+ de RAM.
page.Play.title|Jugar
page.Play.sub|Tu PC, la carpeta del juego y el perfil.
page.Graphics.title|Gr\u00e1ficos
page.Graphics.sub|Sobre el perfil ('Profile' mantiene la elecci\u00f3n del perfil).
page.Detail.title|Detalle
page.Detail.sub|Ajustes gr\u00e1ficos propios del juego, sobre el perfil ('Profile' mantiene los del perfil).
page.System.title|Sistema
page.System.sub|Ventana, controles y variables avanzadas.
page.Tools.title|Herramientas
page.Tools.sub|Shaders, partidas, registros y actualizaciones.
page.Changelog.title|Novedades
page.Changelog.sub|Mejoras del launcher personalizado frente a jaxe original
lbl.Console|Perfil de consola
lbl.Resolution|Resoluci\u00f3n
lbl.Upscaler|Escalador
lbl.FsrVersion|Versi\u00f3n de FSR
lbl.UpscaleQuality|Calidad de escalado
lbl.Ultrawide|Ultrapanor\u00e1mico
lbl.FrameRate|L\u00edmite de fps
lbl.FrameGen|Generaci\u00f3n de fotogramas
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|Memoria de streaming
lbl.CrashFix|Correcci\u00f3n de fallos AMD
lbl.D_texture_detail|Texturas
lbl.D_texture_streaming_quality|Streaming de texturas
lbl.D_lod_scale|Detalle del mundo (LOD)
lbl.D_grass_lod|Detalle de hierba
lbl.D_small_cull_threshold|Objetos peque\u00f1os
lbl.D_directional_shadow_quality|Sombras
lbl.D_reflection_quality|Reflejos
lbl.D_global_illumination_quality|Iluminaci\u00f3n global
lbl.D_volumetrics_quality|Niebla y nubes
lbl.D_particle_quality|Part\u00edculas
lbl.D_hair_gpu_memory_budget|Pelo
lbl.D_rt_directional_shadows|Sombras RT del sol
lbl.D_rt_dynamic_shadows|Sombras RT m\u00f3viles
lbl.D_motion_blur|Desenfoque de movimiento
lbl.Vignette|Vi\u00f1eteado
lbl.DepthOfField|Profundidad de campo
lbl.D_upscaler_sharpening|Nitidez
lbl.D_exposure|Exposici\u00f3n (brillo)
lbl.Theme|Tema
lbl.Language|Idioma
lbl.UiScale|Escala de interfaz
help.UiScale|Escala toda la interfaz del launcher (fuentes, altura de filas, barra lateral, tarjetas y botones) para pantallas de 1080p, 1440p o 4K. Auto escala suavemente con el ancho de la ventana.
lbl.AutoHideHelp|Ocultar barra de ayuda
lbl.ShowUltraPill|Mostrar opci\u00f3n Ultra PC
help.ShowUltraPill|Off (predeterminado): mantiene Gr\u00e1ficos > Perfil de consola en Profile, Series X y Series S. On: a\u00f1ade el bot\u00f3n visual \u2605 Ultra PC a Perfil de consola (usa el modo nativo Series X internamente).
lbl.Window|Ventana
lbl.Controls|Controles
lbl.Prompts|Iconos de botones
lbl.FirstPerson|Vista en primera persona
lbl.Overlay|Panel F9 al iniciar
lbl.Compile|Compilar shaders al jugar
lbl.CompileThreads|Hilos de compilaci\u00f3n
lbl.ModMenu|Men\u00fa de mods (VISE, F5)
lbl.Coop|Cooperativo (F6)
lbl.Intro|V\u00eddeos de intro
lbl.Ultimate|Edici\u00f3n Ultimate
lbl.Mods|Mods (carpeta mods)
lbl.CrashData|Datos de fallos
lbl.Extra|Variables avanzadas
help.Console|Lo que el juego cree que es su plataforma. Series X: detalle completo (tarjetas de 12 GB+, 24 GB+ de RAM). Series S: menos memoria y tiempo de GPU (tarjetas de 8 GB+, 16 GB+ de RAM). Ultra (PC al m\u00e1ximo): Series X al m\u00e1ximo (16 GB+ de VRAM, 32 GB+ de RAM). El trazado de rayos sigue activo en todos: el juego lo necesita para su iluminaci\u00f3n.\nProfile: X con High end o Ultra, S con Low end. Se aplica en el pr\u00f3ximo inicio.
help.Resolution|El tama\u00f1o al que el juego dibuja la imagen y el HUD.\nGame: el propio (4K en Series X). Los tama\u00f1os menores son m\u00e1s r\u00e1pidos. Monitor: el tama\u00f1o de este monitor (1440p en un monitor 1440p, como m\u00e1ximo 4K). Profile: Monitor con High end, 1080p con Low end.
help.Upscaler|Lo que escala la imagen renderizada hasta la salida.\nGame: el FSR integrado del juego. FSR: AMD FSR 4 (ML) en la serie RX 9000, o FSR 3.1 en RX 6000/7000, NVIDIA e Intel. XeSS: Intel XeSS (m\u00e1s n\u00edtido en Intel Arc, funciona en cualquier tarjeta). Off: salida nativa sin escalado.\nLa generaci\u00f3n de fotogramas requiere FSR o XeSS.
help.UpscaleQuality|Escala de resoluci\u00f3n interna antes del escalado FSR o XeSS:\n- Native (1.0x): resoluci\u00f3n de salida completa (solo antialiasing \u2014 la imagen m\u00e1s n\u00edtida, mayor coste de GPU)\n- Ultra Quality (0.77x / escala 1.3x): claridad casi nativa con una ligera mejora de fps\n- Quality (0.67x / escala 1.5x): 2/3 por eje (1440p -> 960p, 4K -> 1440p) \u2014 el mejor equilibrio\n- Balanced (0.58x / escala 1.72x): buen punto medio para escenas exigentes\n- Performance (0.50x / escala 2.0x): mitad de resoluci\u00f3n por eje (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / escala 3.0x): un tercio por eje \u2014 m\u00e1ximos fps, imagen m\u00e1s suave\nSolo activo cuando Upscaler es FSR o XeSS. Predeterminado de Profile: Native a 1080p, Quality por encima de 1080p en High end; Performance en Low end.
help.FsrVersion|Elige la versi\u00f3n de AMD FidelityFX Super Resolution usada por el escalado FSR y la generaci\u00f3n de fotogramas FSR 2x.\nAuto: usa FSR 4 en GPU RX 9000 y FSR 3.1 en todas las dem\u00e1s. Elegir 3.1 en una RX 9000 fuerza la ruta anal\u00edtica de shaders, m\u00e1s ligera, si prefieres m\u00e1s fps a la reconstrucci\u00f3n ML.
help.FrameRate|El l\u00edmite de fotogramas. El juego va a velocidad normal con cualquier tasa (sus temporizadores siguen el tiempo real).\n60: predeterminado. Uncapped: lo m\u00e1s r\u00e1pido que d\u00e9 el PC. 30 game, 60 shown: el juego a 30 y generaci\u00f3n de fotogramas FSR hasta 60 (m\u00e1s fluido en PC modestos).\nProfile: 60.
help.FrameGen|Fotogramas extra generados entre los del juego: movimiento m\u00e1s fluido, no m\u00e1s velocidad de juego ni de respuesta. \u00dasalo solo desde unos 40 fps reales; por debajo, emborrona.\nFSR 2x / XeSS 2x: cualquier tarjeta. XeSS 3x / 4x: solo Intel Arc (las dem\u00e1s obtienen 2x). XeSS 3x / 4x (OptiScaler): cualquier tarjeta mediante OptiFG -> XeFG con baja latencia XeLL (Insert abre el men\u00fa). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, se descarga bajo demanda, cualquier tarjeta.\nActiva FSR si el escalador es Game. Desactiva Anti-Lag 2.
help.AntiLag|AMD Radeon Anti-Lag 2: menos retardo entre tu entrada y la imagen.\nSolo tarjetas AMD con controlador de 2024 o posterior (RX 6000 en adelante). Funciona con Frame generation Off o FSR 2x (para 60 estables: frame rate '30 game, 60 shown' con Frame generation FSR 2x); no con XeSS, ANR ni la generaci\u00f3n de fotogramas de OptiScaler.
help.CrashFix|Correcci\u00f3n para tarjetas AMD que se cierran con 'device removed' unos segundos despu\u00e9s de entrar al mundo (sobre todo RX 6000; tambi\u00e9n ayud\u00f3 a una RX 9000 en la tienda de armas).\nAuto: activada en RX 6000. On: en toda tarjeta AMD: el\u00edgela si el juego se cierra en la tienda de armas, al bucear o en el campo de tiro (puede hacer parpadear las sombras en RX 9000). El primer inicio tras un cambio reconstruye los shaders. Off: solo si da problemas. Sin efecto en NVIDIA o Intel.
help.CompileThreads|Cu\u00e1ntos hilos de CPU construyen los shaders (en el primer inicio y mientras juegas). Auto: 3/4 de la CPU (la mitad en CPU peque\u00f1as con Low end). Max: toda (primer inicio m\u00e1s r\u00e1pido). Fewer: la mitad. Few: un cuarto.\nSi el juego se cierra mientras se construyen los shaders (amdxc64 en el registro): prueba Fewer.
help.Coop|Cooperativo para dos jugadores, experimental. On: en el juego pulsa F6 para el men\u00fa cooperativo: un jugador aloja y el otro se une con la direcci\u00f3n del anfitri\u00f3n (misma red, o una VPN como Hamachi o ZeroTier; puerto UDP 7790 abierto en el anfitri\u00f3n).\nAmbos jugadores necesitan esta misma versi\u00f3n. Sus paneles se ven sobre el juego en Borderless o Windowed, no en Fullscreen. Las misiones a\u00fan no se sincronizan.
help.DepthOfField|La profundidad de campo del juego (el fondo o el primer plano se desenfocan alrededor de lo enfocado, al apuntar, en escenas y en la c\u00e1mara del tel\u00e9fono). Desactivada por defecto: todo n\u00edtido. Cambiarla reconstruye unos pocos shaders una vez (segundos).
help.Window|Borderless: llena la pantalla sin cambiar el modo de pantalla (lo mejor con Alt+Tab). Fullscreen: toma la pantalla. Windowed: una ventana normal.\nBorderless (No Signal fix): solo para monitores de 240Hz+ que se quedan en negro ('No Signal') en el juego: hace que Windows siga componiendo la imagen (algo menos fluido).
help.Controls|Auto: rat\u00f3n y teclado con apuntado 1:1 hasta que se use un mando. Mouse and keyboard: siempre. Controller only: rat\u00f3n y teclado desactivados.\nF10 > Controls reasigna teclas en el juego.
help.Overlay|Muestra el panel de rendimiento F9 desde el inicio (fps, escalador, generaci\u00f3n de fotogramas, RT, Anti-Lag, memoria). F9 lo activa o desactiva en el juego de todos modos.
help.Compile|Un shader que se encuentra por primera vez mientras juegas.\nSmooth (predeterminado): sin esperas; los elementos pueden aparecer tarde y un efecto raro y puntual (cara, pelo) puede verse mal hasta repetirse.\nComplete: el juego lo espera: no falta nada, pero va a tirones hasta compilar todos los shaders (antes, Herramientas > Compilar shaders).
help.Theme|Los colores de este launcher y del men\u00fa F10 y el panel F9 del juego.\nPurple: noche ne\u00f3n con siluetas de palmeras. Red: negro y rojo con un tenue tejido de carbono. Midnight: azul pizarra y cian el\u00e9ctrico con una cuadr\u00edcula de micropuntos. Santos: grafito y verde esmeralda con siluetas del horizonte de Los Santos a los lados. Gold: obsidiana y oro de lujo con un tenue patr\u00f3n dorado. Synth: ciruela medianoche y rosa ne\u00f3n con l\u00edneas de cuadr\u00edcula retro. Slate: gris de estudio neutro y limpio con acentos plateados fr\u00edos, sin patr\u00f3n. Red, Santos y Gold dan a los men\u00fas del juego el aspecto oscuro (JAXE_THEME red); los dem\u00e1s conservan los colores del juego. El launcher cambia de color al instante, sin reiniciar.
help.AutoHideHelp|Off (predeterminado): mantiene visible la barra de ayuda inferior en las pesta\u00f1as de ajustes. On: la oculta hasta que el rat\u00f3n pasa directamente sobre una opci\u00f3n.
help.Language|El idioma de los textos del propio launcher: pesta\u00f1as, t\u00edtulos, etiquetas, ayuda y botones. Cambia al instante, sin reiniciar. Los textos que a\u00fan no tienen traducci\u00f3n siguen en ingl\u00e9s.
help.ModMenu|Men\u00fa de mods VISE y extensor de scripts (de terceros, MIT; se descarga una vez). F5 lo abre. Incluye 3 mods Luau en bin\\scripts (Autosave cada 5 min, logros EarnedIt, Nap Mod en bancos/sillas; Herramientas > Abrir scripts de VISE). Solo un jugador sin conexi\u00f3n.\nOff: no se carga en absoluto.
help.Ultrawide|Renderiza en tama\u00f1o ultrapanor\u00e1mico con el campo de visi\u00f3n y el HUD correctos (un mod gratuito de la comunidad, descargado una vez de su autor).\nAuto: el tama\u00f1o propio de este monitor (solo si es m\u00e1s ancho que 16:9). Off: 16:9 con barras negras a los lados. M\u00e1s pesado que 16:9: comb\u00ednalo con FSR o XeSS.\nPuede romper el mapa de pausa; ponlo en Off si algo se ve mal.
help.D_texture_detail|Nitidez de las texturas. Menos ahorra memoria de v\u00eddeo (tarjetas de 8 GB: 1 nivel menos).
help.D_texture_streaming_quality|Con qu\u00e9 rapidez y cantidad el juego carga texturas. M\u00e1s requiere m\u00e1s memoria de v\u00eddeo y velocidad de disco.
help.D_lod_scale|A qu\u00e9 distancia los edificios y objetos conservan todo su detalle. Menos es m\u00e1s r\u00e1pido (0.5 = +2 a 3 fps).
help.D_grass_lod|A qu\u00e9 distancia se dibujan la hierba y las plantas. Menos es m\u00e1s r\u00e1pido.
help.D_small_cull_threshold|Con n\u00fameros m\u00e1s altos, los objetos peque\u00f1os y lejanos se omiten antes (m\u00e1s r\u00e1pido, m\u00e1s pop-in). 0: se dibujan todos.
help.D_directional_shadow_quality|Detalle de las sombras del sol. Gran coste de GPU en ultra.
help.D_reflection_quality|Detalle de los reflejos (agua, cristal, coches).
help.D_global_illumination_quality|Calidad de la luz rebotada. Low es m\u00e1s r\u00e1pido pero parpadea; medium (el propio de Low end) no. Ultra no se ofrece: llena los reflejos de puntos de colores.
help.D_volumetrics_quality|Niebla, nubes y haces de luz. Gran coste de GPU en high y ultra.
help.D_particle_quality|Humo, chispas y explosiones.
help.D_hair_gpu_memory_budget|Detalle del pelo y su memoria de v\u00eddeo.
help.D_rt_directional_shadows|Sombras RT del sol (solo Series X).
help.D_rt_dynamic_shadows|Sombras RT de objetos en movimiento (solo Series X). Off es m\u00e1s r\u00e1pido.
help.D_motion_blur|El desenfoque de movimiento del juego. Desactivado por defecto en todo PC (Profile = off); On lo devuelve.
help.Vignette|Los bordes oscurecidos de la pantalla. Desactivado por defecto en todo PC; On devuelve el del propio juego.
help.D_upscaler_sharpening|Nitidez tras FSR o XeSS. Arrastra el control en pasos del 10%: 0% es desactivado, 100% el m\u00e1s fuerte. Profile: el del propio perfil.
help.RayTracing|La iluminaci\u00f3n, los reflejos y las sombras con trazado de rayos del juego. No es una opci\u00f3n del launcher: sin \u00e9l la iluminaci\u00f3n se vuelve negra.\nOn: el del propio juego. Off: ejecuta el perfil Series S, el modo del juego sin trazado de rayos (el m\u00e1s r\u00e1pido, algo menos de detalle).\nProfile: On con High end (Series X), Off con Low end (Series S).
help.CrashData|Solo cuando el juego se cierra ('device removed'): el controlador guarda lo que hac\u00eda la tarjeta, as\u00ed el registro nombra el shader que fall\u00f3. Un poco m\u00e1s lento. Act\u00edvalo, juega hasta que se cierre y luego Herramientas > Guardar registros y env\u00eda el zip.
help.Hdr|Imagen HDR10 en un monitor HDR. Activa antes HDR en Windows (Configuraci\u00f3n > Sistema > Pantalla > Usar HDR); sin eso la imagen sigue en SDR.\nMen\u00fas y HUD a 200 nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). La generaci\u00f3n de fotogramas funciona con \u00e9l.
help.FirstPerson|Empieza en vista en primera persona (la c\u00e1mara a los ojos del personaje). V (c\u00e1mara: cerca, lejos, primera persona) o el men\u00fa F10 la cambian en el juego.
help.Prompts|Qu\u00e9 iconos de botones muestra el juego. Auto: s\u00edmbolos de PlayStation con un DualSense/DualShock conectado, teclas con Mouse and keyboard, y si no Xbox. Se aplica en el pr\u00f3ximo inicio.
help.Intro|Skip: directo al juego, sin los v\u00eddeos de inicio. Play: los muestra.
help.Ultimate|On: el juego recibe el contenido de la edici\u00f3n Ultimate (la mejora Ultimate y su paquete adicional; las partidas hechas con ellos los necesitan). Off: solo la edici\u00f3n est\u00e1ndar.
help.StreamBudget|Cu\u00e1nta memoria de la tarjeta usa el juego para cargar texturas y edificios. Auto: en tarjetas de 10 GB+, se gestiona mientras juegas con 2 GB de margen sobre el tama\u00f1o r\u00e1pido (3600 MB Series X, 2000 MB Series S); en tarjetas de menos de 10 GB (p. ej. 8 GB), mantiene un fondo fijo (2000 MB Series S / Low end, o hasta un tercio de la tarjeta en Series X). Elige un paso de 100 MB (1600-6000 MB) para ajustarlo a mano. Suelo o paredes borrosos o tard\u00edos: elige m\u00e1s. Los fps se reducen a la mitad tras unos minutos: elige menos.
help.Mods|On: todo mod .dll y .asi de la carpeta mods (Herramientas > Abrir carpeta de mods) se carga al iniciar el juego, as\u00ed los mods se comparten sin una build propia. Off: no se carga ninguno (para probar si un mod causa un problema).
help.D_exposure|Brillo de la imagen final en pasos (EV): por debajo de 0 m\u00e1s oscuro, por encima de 0 m\u00e1s brillante. Arrastra el control en pasos de 0.25 EV (-1.00 a +1.00). Profile: el del propio perfil. Tambi\u00e9n en vivo en el juego (F10 > Picture).
help.Extra|Para pruebas: pares CLAVE=valor separados por ';' (solo nombres JAXE_), aplicados al final sobre todo lo anterior. D\u00e9jalo vac\u00edo salvo que te digan qu\u00e9 poner. Al escribir un nombre JAXE_ se sugieren variables; el bot\u00f3n Variables las lista todas.
tool.Compile Shaders|Compilar shaders
tooldesc.Compile Shaders|Compila ahora todos los shaders que el juego ha encontrado, con todos los n\u00facleos de la CPU, en una ventana con progreso (la primera vez tarda de 10 a 30 minutos). Despu\u00e9s el juego arranca sin compilar.
tool.Save Logs|Guardar registros
tooldesc.Save Logs|Re\u00fane los registros m\u00e1s recientes y los ajustes en un zip en tu escritorio, para un informe de error.
tool.Reset Game Settings|Reiniciar ajustes del juego
tooldesc.Reset Game Settings|Devuelve los ajustes del juego (F10) a sus valores predeterminados. Las opciones del launcher se mantienen.
tool.Fix Shaders|Reparar shaders
tooldesc.Fix Shaders|Aparta la cach\u00e9 de shaders cuando la imagen se ve rota o el juego se cierra al cargar. El pr\u00f3ximo inicio compila todo de nuevo.
tool.Shader Cache Folder|Carpeta de cach\u00e9
tooldesc.Shader Cache Folder|D\u00f3nde se guardan los shaders compilados (varios GB). Predeterminado: %LOCALAPPDATA%\\jaxe\\cache en C:. Elige una carpeta en otra unidad para mover all\u00ed la cach\u00e9; se mueve, no se compila nada de nuevo.
tool.Import Save Folder|Importar carpeta de partida
tooldesc.Import Save Folder|Elige una carpeta (sin comprimir) con tu partida: las carpetas SARC0000~... o una carpeta superior (sirve la carpeta de datos de una instalaci\u00f3n antigua completa). Antes se hace una copia de seguridad de tu partida actual.
tool.Import Save|Importar partida
tooldesc.Import Save|Elige un zip con tu partida (las carpetas SARC0000~..., a cualquier profundidad), o el jaxe.exe de otra instalaci\u00f3n para copiar su partida. Antes se hace una copia de seguridad de tu partida actual.
tool.Reset All Settings|Reiniciar todo
tooldesc.Reset All Settings|Todos los ajustes del launcher vuelven a sus valores predeterminados (la carpeta del juego, la de cach\u00e9 y el tema se mantienen). En el juego, F10 > Controls > Reset restablece tambi\u00e9n los ajustes propios del juego.
tool.Load Save Preset|Cargar partida predefinida
tooldesc.Load Save Preset|Empieza desde una de las partidas incluidas con jaxe (saves\\presets): dos partidas del inicio de la historia, una al 70% o una al 100%. Antes se hace una copia de seguridad de tu partida actual.
tool.Open Mods Folder|Abrir carpeta de mods
tooldesc.Open Mods Folder|Mods: pon aqu\u00ed el .dll o .asi de un mod; se carga la pr\u00f3xima vez que inicies el juego (Sistema > Mods los desactiva todos). Comparte los mods como estos archivos.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames es la generaci\u00f3n de fotogramas del propio controlador gr\u00e1fico: solo AMD Software (Adrenalin) la activa (Gaming > Graphics > AMD Fluid Motion Frames). Esto abre AMD Software. Pon Frame generation en Off aqu\u00ed mientras est\u00e9 activada (dos generadores a la vez emborronan).
tool.Open Logs|Abrir registros
tooldesc.Open Logs|Cada ejecuci\u00f3n escribe un registro y los ajustes exactos que us\u00f3. Adj\u00fantalos al informar de un problema.
tool.Get XeSS|Obtener XeSS
tooldesc.Get XeSS|Descarga e instala Intel XeSS (escalador y generaci\u00f3n de fotogramas) desde la versi\u00f3n oficial de Intel, unos 60 MB. Tambi\u00e9n ocurre solo la primera vez que se elige XeSS.
tool.Get ANR FG|Obtener ANR FG
tooldesc.Get ANR FG|Descarga e instala Apex Neural Rendering FG (V.B20) desde su versi\u00f3n de GitHub en bin\\OptiScaler\\custom. Tambi\u00e9n ocurre solo la primera vez que se elige ANR.
tool.Open VISE Scripts Folder|Abrir scripts de VISE
tooldesc.Open VISE Scripts Folder|Mods Luau de VISE (.luau): ponlos aqu\u00ed; se cargan con el men\u00fa de mods activado (Sistema > Men\u00fa de mods).
tool.Export Settings|Exportar ajustes
tooldesc.Export Settings|Guarda todos los ajustes del launcher en un archivo (para conservarlos, llevarlos a otro PC o compartirlos). La carpeta del juego se deja fuera; la carpeta de cach\u00e9 de shaders tambi\u00e9n.
tool.Import Settings|Importar ajustes
tooldesc.Import Settings|Carga los ajustes del launcher desde un archivo exportado. Tu carpeta del juego, la de cach\u00e9 de shaders y las variables avanzadas se mantienen.
tool.Check Updates|Buscar actualizaciones
tooldesc.Check Updates|Busca una versi\u00f3n m\u00e1s reciente. Tus ajustes, partidas, cach\u00e9 de shaders y registros se mantienen. Nota: al actualizar se sobrescribe jaxe.ps1 con el launcher original, as\u00ed que haz una copia de seguridad o reinstala jaxe+ despu\u00e9s.
msg.resetTab|\u00bfDevolver todos los ajustes de esta pesta\u00f1a a sus valores predeterminados?
msg.resetAll|\u00bfDevolver todos los ajustes del launcher a sus valores predeterminados? (La carpeta del juego, la de cach\u00e9 y el tema se mantienen.)
msg.resetAllDone|Todos los ajustes del launcher han vuelto a sus valores predeterminados.
msg.slotSaved|Opciones actuales guardadas en la ranura {0}.
msg.slotLoaded|Ranura {0} cargada.
msg.slotEmpty|La ranura {0} est\u00e1 vac\u00eda. Configura todo a tu gusto y pulsa antes Guardar ranura {0}.
msg.slotFail|No se pudo guardar la ranura: {0}
ui.close|Cerrar
ctl.title|Controles - teclado, rat\u00f3n y atajos
ctl.note|Distribuci\u00f3n predeterminada (v2026.12.09.2) para la disposici\u00f3n de mando 1/3. Reasigna en vivo en el juego con F10 -> Controls (F10 -> Controls -> Reset restaura los valores predeterminados) o edita bin\\bindings.ini (teclas separadas por comas).
ctl.open|Abrir bindings.ini
ctl.noBindings|bindings.ini a\u00fan no se ha creado. Aparece en la carpeta bin cuando cambias una tecla en el juego (F10 > Controls) o tras el primer inicio del juego con esta versi\u00f3n.
sw.title|Variables - referencia JAXE_
sw.note|Las variables avanzadas son pares CLAVE=valor separados por ';' (solo nombres JAXE_), aplicados al final sobre todo lo dem\u00e1s. Stock = lo que fija el launcher con cada opci\u00f3n en su valor predeterminado; Active = lo que fijar\u00e1 el pr\u00f3ximo inicio con tus opciones (un valor distinto se muestra en el color de acento). Elige una fila, edita el valor y pulsa Insertar variable.
sw.colName|Nombre
sw.colStock|De f\u00e1brica
sw.colActive|Valor activo
sw.colDesc|Qu\u00e9 hace / Impacto en el rendimiento
sw.pick|Elige una variable arriba para ver qu\u00e9 hace.
sw.value|Valor
sw.insert|Insertar variable
sw.status|Haz doble clic en una fila, o pulsa Insertar variable, para a\u00f1adirla a Variables avanzadas.
sw.pickFirst|Elige primero una variable de la lista.
sw.semi|Un valor no puede contener punto y coma.
sw.added|Se a\u00f1adi\u00f3 {0}={1} a Variables avanzadas.
sw.hwYes|Las variables en el color de acento se aplican a tu hardware: {0} ({1}, {2}).
sw.hwNo|Ninguna variable espec\u00edfica de GPU se aplica a tu hardware: {0} ({1}, {2}).
sw.vramUnknown|VRAM desconocida
sw.genUnknown|generaci\u00f3n desconocida
g.On foot|A pie
g.In a vehicle|En veh\u00edculo
g.Everywhere|En todas partes
g.jaxe keys|Teclas de jaxe
g.Launcher hotkeys|Atajos del launcher
g.W A S D / Mouse|W A S D / Rat\u00f3n
g.Left / Right Mouse|Rat\u00f3n izq. / der.
g.Tab (hold)|Tab (mantener)
g.C / Middle Mouse|C / Bot\u00f3n central
g.Caps Lock / Mouse 4|Caps Lock / Rat\u00f3n 4
g.Aircraft|Aeronaves
g.Alt (hold)|Alt (mantener)
g.Move / Look|Mover / Mirar
g.Shoot / Aim|Disparar / Apuntar
g.Sprint|Correr
g.Jump / Climb|Saltar / Trepar
g.Crouch / Stealth|Agacharse / Sigilo
g.Reload / Melee|Recargar / Cuerpo a cuerpo
g.Cover|Cobertura
g.Interact / Talk|Interactuar / Hablar
g.Enter vehicle|Subir al veh\u00edculo
g.Weapon wheel|Rueda de armas
g.Look behind|Mirar atr\u00e1s
g.Focus / Special (LS + RS)|Concentraci\u00f3n / Especial (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|C\u00e1mara: Cerca -> Lejos -> Primera persona -> Cerca
g.Gas / Brake-Reverse / Steer|Acelerar / Frenar-Marcha atr\u00e1s / Girar
g.Handbrake|Freno de mano
g.Leave vehicle|Bajar del veh\u00edculo
g.Horn|Claxon
g.Radio (Left Arrow or 3 too)|Radio (tambi\u00e9n Flecha izquierda o 3)
g.Vehicle weapons (bumpers)|Armas del veh\u00edculo (bumpers)
g.Lean forward / back|Inclinarse adelante / atr\u00e1s
g.B button (vehicle action)|Bot\u00f3n B (acci\u00f3n del veh\u00edculo)
g.W A S D stick, Shift throttle, Ctrl brake|Palanca con W A S D, Shift acelera, Ctrl frena
g.Pause menu / Map|Men\u00fa de pausa / Mapa
g.Phone|Tel\u00e9fono
g.D-pad down|Cruceta abajo
g.D-pad right|Cruceta derecha
g.Accept / Back|Aceptar / Atr\u00e1s
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|El rat\u00f3n mueve el stick derecho (ganz\u00faa, robo de coches, pesca)
g.Right stick by keys|Stick derecho con teclas
g.In-game settings and key rebinding|Ajustes del juego y reasignaci\u00f3n de teclas
g.Performance panel (Full -> FPS only -> Off)|Panel de rendimiento (Completo -> Solo FPS -> Off)
g.Copy the current frame (panel included) to the clipboard|Copia el fotograma actual (con el panel) al portapapeles
g.First-person toggle (also the mod menu when enabled)|Alterna primera persona (tambi\u00e9n el men\u00fa de mods si est\u00e1 activado)
g.Mouse capture toggle|Alterna la captura del rat\u00f3n
g.Co-op menu (when enabled)|Men\u00fa cooperativo (si est\u00e1 activado)
g.Fullscreen / Window|Pantalla completa / Ventana
g.Switch tabs|Cambiar de pesta\u00f1a
g.Cycle tabs|Recorrer pesta\u00f1as
g.Launch (PLAY - F5)|Iniciar (JUGAR - F5)
g.Clear search / Close|Borrar b\u00fasqueda / Cerrar
sw.JAXE_FRAME_RATE|L\u00edmite de fps. 0 = sin l\u00edmite; 30 ejecuta el juego a sus propios 30 para que la generaci\u00f3n de fotogramas muestre 60. L\u00edmites altos cuestan tiempo de GPU.
sw.JAXE_RESOLUTION|Tama\u00f1o al que se dibujan la imagen y el HUD (AnchoxAlto). Sin definir = el tama\u00f1o propio del juego (4K en Series X). Menos es m\u00e1s r\u00e1pido.
sw.JAXE_UPSCALER|Nuestro escalador: fsr, xess u off. La generaci\u00f3n de fotogramas necesita fsr o xess.
sw.JAXE_UPSCALER_SCALE|Escala de render: 1.0 nativo, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. Menos = m\u00e1s r\u00e1pido, m\u00e1s suave.
sw.JAXE_FSR_VERSION|Fuerza la versi\u00f3n de FSR (escalador y generaci\u00f3n de fotogramas). Sin definir = la m\u00e1s nueva que ofrezca el controlador.
sw.JAXE_FRAME_GENERATION|Multiplicador de la generaci\u00f3n de fotogramas, usado con JAXE_FRAME_GENERATOR. Movimiento m\u00e1s fluido, no m\u00e1s velocidad de juego; \u00fasalo desde unos 40 fps reales.
sw.JAXE_FRAME_GENERATOR|Qu\u00e9 generador de fotogramas: fsr o dlss (Apex ANR FG pasa por dlss).
sw.JAXE_FSR_FG_VERSION|Versi\u00f3n de la generaci\u00f3n de fotogramas FSR; 3.1 se usa en tarjetas que no son de la serie RX 9000.
sw.JAXE_XESS_FG|Cantidad de fotogramas de la generaci\u00f3n XeSS (2, 3 o 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: menos retardo de entrada. Funciona con la generaci\u00f3n de fotogramas FSR 2x o sin ella; no con la de XeSS ni la de OptiScaler.
sw.JAXE_REFLEX|Interruptor de Reflex. El launcher lo pone en off para Apex ANR FG (a trav\u00e9s de OptiScaler reten\u00eda cada fotograma unos 200 ms).
sw.JAXE_EVEN_PACING|Inicia los fotogramas de forma uniforme con la generaci\u00f3n de fotogramas, para que uno iniciado antes para ponerse al d\u00eda no se note como tir\u00f3n.
sw.JAXE_DISPLAY_MODE|Modo de ventana: borderless, fullscreen o windowed.
sw.JAXE_BORDERLESS|1 fuerza borderless sobre el ajuste propio del juego; 0 para Windowed. Alt+Enter sigue cambiando en el juego.
sw.JAXE_BORDERLESS_SHORT|Ventana 1 px m\u00e1s corta (la correcci\u00f3n de No Signal para monitores DSC de 240Hz+). Algo menos fluido; puede verse la barra de tareas.
sw.JAXE_NO_TEARING|Modo sin tearing usado con la correcci\u00f3n de No Signal: hace que Windows siga componiendo la pantalla.
sw.JAXE_CONTROLS|Entrada: auto, mnk (rat\u00f3n y teclado) o pad (mando).
sw.JAXE_MNK|0 desactiva el rat\u00f3n y teclado nativos (solo mando).
sw.JAXE_PROMPTS|Iconos de botones: keys, playstation o xbox.
sw.JAXE_FIRST_PERSON|Activa la vista en primera persona (F7 la alterna en el juego).
sw.JAXE_HDR|Salida HDR10. Necesita HDR de Windows activado para el monitor; si no, la imagen sigue en SDR.
sw.JAXE_HDR_PAPER_WHITE|Brillo de los men\u00fas y el HUD SDR en nits mientras HDR est\u00e1 activado.
sw.JAXE_STREAM_AUTO|El juego gestiona el fondo de memoria de streaming seg\u00fan la memoria de la tarjeta, bajando hasta JAXE_STREAM_FLOOR_MB solo mientras la tarjeta se llena.
sw.JAXE_STREAM_FLOOR_MB|M\u00ednimo de ese fondo autom\u00e1tico (3600 Series X, 2000 Series S). Demasiado bajo deja sin suelo ni \u00e1rboles.
sw.JAXE_CARD_BUDGET_MB|Pruebas: ejecuta el juego como si el presupuesto de memoria de la tarjeta fuera de estos MB (el de una tarjeta de 8 GB es de unos 7000).
sw.JAXE_SHADER_OPT|Opciones de traducci\u00f3n de shaders m\u00e1s r\u00e1pida (16 bits nativo, multiplicaci\u00f3n simple, min/max exactos y redondeo de half). Un cambio puede reconstruir los shaders una vez.
sw.JAXE_FEED_DIRECT|Heap gr\u00e1fico alimentado directamente desde la memoria del t\u00edtulo: aproximadamente +17 % de fps en una RX 9070 XT.
sw.JAXE_PIPELINE_SMOOTH|Compilaciones de shaders suaves al jugar (Compile: Smooth): los pipelines que aparecen por primera vez frenan menos el fotograma.
sw.JAXE_PRELOAD_THREADS|Hilos de construcci\u00f3n de shaders: low, medium o max. Menos ayuda cuando una compilaci\u00f3n se cierra (amdxc64) o la CPU y la RAM van justas.
sw.JAXE_LOAD_RESET|0 desactiva el reinicio autom\u00e1tico de fotogramas tras las cargas (el launcher lo activa en tarjetas de menos de 12 GB).
sw.JAXE_HEAP_FIRST_LANE|Correcci\u00f3n de cierres en AMD, parte 1: los \u00edndices del heap de descriptores se leen como un solo valor por wave. 0 lo fuerza a off.
sw.JAXE_MESH_COUNTS|Correcci\u00f3n de cierres en AMD, parte 2: los programas de malla declaran los recuentos que realmente escriben.
sw.JAXE_OWNED_SLAB|Desactiva colocar copias propiedad de la GPU en heaps compartidos para evitar bloqueos de la GPU al cargar el mundo en tarjetas AMD RX 7000 (RDNA 3).
sw.JAXE_D3D12_DRED|Datos de cierres: registra detalles de los cierres de la GPU. Cuesta fps (alrededor de un 13 % medido en otro lugar); \u00fasalo solo para captar un cierre.
sw.JAXE_PERF_OVERLAY|Panel de rendimiento F9 activado al inicio.
sw.JAXE_NO_MODS|1 no carga ning\u00fan mod de la carpeta mods.
sw.JAXE_OWNED_ADDONS|0 = edici\u00f3n Standard: sin contenido de la mejora Ultimate ni del paquete adicional.
sw.JAXE_COOP|Cooperativo para dos jugadores (experimental) cargado y en espera; aloja o \u00fanete con F6, LAN o VPN.
sw.JAXE_VIGNETTE|Devuelve los bordes oscurecidos de la pantalla del juego (desactivados por defecto).
sw.JAXE_DOF|Mantiene la profundidad de campo del t\u00edtulo (desactivada por defecto); unos pocos programas se traducen de nuevo una vez.
sw.JAXE_THEME|Aspecto oscuro para las superposiciones F9 / F10 del juego (lo fijan los temas Red, Santos y Gold).
log.mods|EDICI\u00d3N DE LAUNCHER PERSONALIZADO (FRENTE A JAXE ORIGINAL)\n------------------------------------------------------------\n\n1. Temas y colores\n   - Siete temas en Sistema > Tema: Purple (acento naranja dorado atardecer con siluetas de palmeras abajo a la derecha), Red (carmes\u00ed con un sutil tejido de carbono), Midnight (azul pizarra y cian el\u00e9ctrico con cuadr\u00edcula de micropuntos), Santos (grafito y verde esmeralda con siluetas del horizonte de Los Santos a los lados), Gold (obsidiana y oro de lujo con patr\u00f3n de marca de agua en mosaico), Synth (ciruela outrun y rosa-magenta ne\u00f3n con l\u00edneas de cuadr\u00edcula retro) y Slate (gris de estudio neutro y limpio con acentos plateados fr\u00edos).\n   - El cambio instant\u00e1neo repinta toda la ventana, los controles deslizantes, las tarjetas, los fondos, la barra de acento superior y la barra de t\u00edtulo de Windows 11 en un solo fotograma, sin reiniciar.\n   - Red, Santos y Gold sincronizan las superposiciones F9/F10 del juego en modo oscuro (JAXE_THEME=red), y todos los temas exportan JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).\n   - Escala de la interfaz en Sistema: Auto o 75%-150% escala fuentes, altura de filas, barra lateral, tarjetas y botones para pantallas de 1080p, 1440p o 4K. La barra de ayuda con ocultaci\u00f3n autom\u00e1tica (opcional, desactivada por defecto) solo aparece mientras el puntero est\u00e1 sobre un ajuste.\n   - Indicadores de m\u00e1xima calidad: la tarjeta de perfil \u2605 Ultra - Maxed PC en Jugar y marcas \u2605 en las opciones de m\u00e1xima calidad de Gr\u00e1ficos y Detalle.\n   - T\u00edtulo y logotipo lateral jaxe+ con el color de acento del tema, y barras de desplazamiento oscuras personalizadas en cada p\u00e1gina que siguen el tema.\n   - Variables conscientes de la GPU: la gu\u00eda de Variables resalta las variables JAXE_ que importan para tu GPU detectada.\n   - Copiar info inicio en Herramientas copia al portapapeles tu GPU/VRAM detectada, perfil activo, resoluci\u00f3n, escalador y variables JAXE_ para diagnosticar problemas.\n   - Once idiomas en Sistema > Idioma, con nombres biling\u00fces como Espa\u00f1ol (Spanish): English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. Al elegir uno se traduce todo el launcher al instante, sin reiniciar.\n\n2. Dise\u00f1o adaptable, escala y memoria de ventana\n   - Las p\u00e1ginas se centran horizontalmente hasta un ancho m\u00e1ximo de 1000 px; las fuentes crecen hasta 1.20x y los controles se ensanchan de 420 a 540 px al agrandar la ventana.\n   - La barra inferior (92 -> 62 px) y el bot\u00f3n JUGAR - F5 (56 -> 40 px) se adelgazan gradualmente al maximizar para ganar altura, mientras el panel de ayuda crece din\u00e1micamente (hasta 260 px) para que las descripciones largas nunca se corten.\n   - Ventana con doble b\u00fafer y actualizaci\u00f3n del dise\u00f1o al soltar el redimensionado para un arrastre suave, adem\u00e1s de persistencia en winpos.json del tama\u00f1o, la posici\u00f3n y el estado maximizado.\n\n3. B\u00fasqueda global entre pesta\u00f1as\n   - Cuadro de b\u00fasqueda en la barra lateral (Ctrl+F) con autocompletado que sugiere nombres de ajustes y filtra Gr\u00e1ficos, Detalle y Sistema a la vez en una vista unificada de resultados, con etiquetas [Gr\u00e1ficos], [Detalle] y [Sistema] y controles en vivo.\n   - Vaciar el cuadro, pulsar x o pulsar Esc sale de la b\u00fasqueda y restaura tu pesta\u00f1a anterior.\n\n4. Controles deslizantes personalizados y escalas de escalador restauradas\n   - Controles deslizantes a juego con el tema en Detalle para Nitidez (0% Off a 100% en pasos del 10%) y Exposici\u00f3n (-1.00 a +1.00 EV en pasos de 0.25), cada uno con un bot\u00f3n de alternancia Profile.\n   - Se restauraron Ultra Quality (0.77x) y Ultra Performance (0.33x) en la calidad de escalado y en el escalado al iniciar, adem\u00e1s de tooltips ampliados con las proporciones de FSR/escalador.\n\n5. Seguimiento de ajustes modificados y reinicio por pesta\u00f1a\n   - Los ajustes cambiados muestran un punto de acento y una etiqueta te\u00f1ida, con contadores en vivo de modificados en las pesta\u00f1as Gr\u00e1ficos, Detalle y Sistema, adem\u00e1s de una insignia [n ajustes personalizados] en la barra de inicio.\n   - Los botones Reiniciar de arriba a la derecha devuelven solo los ajustes de esa pesta\u00f1a a sus valores predeterminados, tras una confirmaci\u00f3n.\n\n6. Mejoras de la pesta\u00f1a Jugar, ranuras de perfil personalizadas y copias autom\u00e1ticas\n   - Tarjetas de perfil ampliadas \u2605 Ultra - PC al m\u00e1ximo, Gama alta - Series X y Gama baja - Series S, tama\u00f1o de la cach\u00e9 de shaders en vivo (GB) y contador de mods activos en la tarjeta de hardware, y botones de apertura r\u00e1pida de la carpeta del juego y de Partidas y datos.\n   - Dos ranuras de perfil personalizadas persistentes (Ranura 1 y Ranura 2, guardadas en profiles.json) para cambiar de configuraci\u00f3n completa con un clic.\n   - Copias de seguridad autom\u00e1ticas rotativas de las partidas (data\\<title id>\\auto-backups\\, conservando las 3 copias m\u00e1s recientes) antes de cada inicio.\n\n7. Atajos de teclado, referencias de ? Controles y Variables\n   - Bot\u00f3n JUGAR - F5 para iniciar; 1-6 (o 1-6 del teclado num\u00e9rico) saltan a las pesta\u00f1as; Ctrl+Tab recorre las pesta\u00f1as; F5 o Ctrl+Enter inician; Esc sale de los cuadros de texto o borra la b\u00fasqueda.\n   - El bot\u00f3n ? Controles de Sistema abre una gu\u00eda de teclado, rat\u00f3n, teclas de jaxe y atajos del launcher (v2026.12.09.2) a juego con el tema, con un bot\u00f3n de un clic para abrir bindings.ini.\n   - El bot\u00f3n de engranaje Variables de Sistema lista cada variable JAXE_ que conoce el launcher con su valor de f\u00e1brica, su valor para el pr\u00f3ximo inicio y lo que hace; Insertar variable la a\u00f1ade a Variables avanzadas. El cuadro de Variables avanzadas tambi\u00e9n sugiere nombres de variables en la primera entrada.\n\n8. Registro de cambios de doble vista y mejoras en Herramientas\n   - Alterna entre las notas de Launcher Mods y de Official Release (locales u obtenidas del repositorio del proyecto, con respaldo sin conexi\u00f3n).\n   - Botones de Herramientas m\u00e1s anchos (176 x 42) para que las etiquetas largas nunca se corten, adem\u00e1s de un relleno inferior completo para que el desplazamiento quede libre de la barra de inicio.\n
tool.Copy Launch Info|Copiar info inicio
tooldesc.Copy Launch Info|Copia al portapapeles tu GPU/VRAM detectada, el perfil activo, la resoluci\u00f3n, el escalador y las variables JAXE_* para diagnosticar problemas.
msg.launchInfoCopied|\u00a1Informaci\u00f3n de inicio copiada al portapapeles!
'@
foreach ($esLn in ($esData -split "`r?`n")) { if ($esLn -match '^([^|]+)\|(.*)$') { $i18n[$LangEs][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Francais (complete: core UI, help texts, Tools, dialogs, guides, switches and changelog).
$frData = @'
nav.Play|Jouer
nav.Graphics|Graphismes
nav.Detail|D\u00e9tails
nav.System|Syst\u00e8me
nav.Tools|Outils
nav.Changelog|Nouveaut\u00e9s
btn.play|JOUER - F5
btn.resetTab|R\u00e9initialiser
btn.controls|? Commandes
btn.switches|Variables
footer.launchWith|LANCER AVEC
footer.tweak|r\u00e9glage personnalis\u00e9
footer.tweaks|r\u00e9glages personnalis\u00e9s
search.placeholder|Rechercher un r\u00e9glage...
search.title|R\u00e9sultats de recherche
search.none|Aucun r\u00e9glage ne correspond \u00e0 votre recherche.
search.found.one|{0} r\u00e9glage trouv\u00e9 dans Graphismes, D\u00e9tails et Syst\u00e8me. Les changements sont imm\u00e9diats.
search.found.many|{0} r\u00e9glages trouv\u00e9s dans Graphismes, D\u00e9tails et Syst\u00e8me. Les changements sont imm\u00e9diats.
slot.Load|Charger
slot.Save|Enregistrer
slot.word|Empl.
slot.load3|Charger Empl. 3
slot.save3|Enregistrer Empl. 3
slot.load4|Charger Empl. 4
slot.save4|Enregistrer Empl. 4
play.gameFolder|Dossier du jeu
play.browse|Parcourir...
play.openGame|Dossier du jeu
play.openSaves|Sauvegardes et donn\u00e9es
play.profile|Profil
play.detect|D\u00e9tecter les meilleurs r\u00e9glages pour ce PC
play.tune|Optimiser pour ces FPS (lance le jeu)
play.tuneNote|L'optimisation lance un benchmark : le jeu red\u00e9marre plusieurs fois tout seul (jusqu'\u00e0 25 min).
play.prof.High end|Haut de gamme \u2014 Series X\nD\u00e9tail complet et ray tracing, 1080p, FSR 4 en taille native (anti-aliasing seul), limite de 60 FPS. Pour cartes de 12 Go+ et 24 Go+ de RAM.
play.prof.Low end|Entr\u00e9e de gamme \u2014 Series S\n1080p, FSR Performance (demi-taille), 60 FPS, d\u00e9tail du monde, ombres et m\u00e9moire de textures r\u00e9duits. Pour cartes de 8 Go+ / 16 Go+ de RAM.
play.prof.Ultra|\u2605 Ultra \u2014 PC au maximum\nSeries X au maximum : 1440p, FSR Ultra Quality (0.77x), 60 FPS, ray tracing complet et d\u00e9tail ultra. Recommand\u00e9 pour 16 Go+ de VRAM / 32 Go+ de RAM.
page.Play.title|Jouer
page.Play.sub|Votre PC, le dossier du jeu et le profil.
page.Graphics.title|Graphismes
page.Graphics.sub|Par-dessus le profil ('Profile' garde le choix du profil).
page.Detail.title|D\u00e9tails
page.Detail.sub|R\u00e9glages graphiques propres au jeu, par-dessus le profil ('Profile' garde ceux du profil).
page.System.title|Syst\u00e8me
page.System.sub|Fen\u00eatre, commandes et variables avanc\u00e9es.
page.Tools.title|Outils
page.Tools.sub|Shaders, sauvegardes, journaux et mises \u00e0 jour.
page.Changelog.title|Nouveaut\u00e9s
page.Changelog.sub|Am\u00e9liorations du launcher personnalis\u00e9 par rapport \u00e0 jaxe d'origine
lbl.Console|Profil de console
lbl.Resolution|R\u00e9solution
lbl.Upscaler|Upscaler
lbl.FsrVersion|Version FSR
lbl.UpscaleQuality|Qualit\u00e9 d'upscaling
lbl.Ultrawide|Ultra-large
lbl.FrameRate|Limite de FPS
lbl.FrameGen|G\u00e9n\u00e9ration d'images
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|M\u00e9moire de streaming
lbl.CrashFix|Correctif plantages AMD
lbl.D_texture_detail|Textures
lbl.D_texture_streaming_quality|Streaming des textures
lbl.D_lod_scale|D\u00e9tail du monde (LOD)
lbl.D_grass_lod|D\u00e9tail de l'herbe
lbl.D_small_cull_threshold|Petits objets
lbl.D_directional_shadow_quality|Ombres
lbl.D_reflection_quality|Reflets
lbl.D_global_illumination_quality|\u00c9clairage global
lbl.D_volumetrics_quality|Brume et nuages
lbl.D_particle_quality|Particules
lbl.D_hair_gpu_memory_budget|Cheveux
lbl.D_rt_directional_shadows|Ombres RT du soleil
lbl.D_rt_dynamic_shadows|Ombres RT mobiles
lbl.D_motion_blur|Flou de mouvement
lbl.Vignette|Vignettage
lbl.DepthOfField|Profondeur de champ
lbl.D_upscaler_sharpening|Nettet\u00e9
lbl.D_exposure|Exposition (luminosit\u00e9)
lbl.Theme|Th\u00e8me
lbl.Language|Langue
lbl.UiScale|\u00c9chelle d'interface
help.UiScale|Met \u00e0 l'\u00e9chelle toute l'interface du launcher (polices, hauteur des lignes, barre lat\u00e9rale, cartes et boutons) pour les \u00e9crans 1080p, 1440p ou 4K. Auto s'adapte en douceur \u00e0 la largeur de la fen\u00eatre.
lbl.AutoHideHelp|Masquer la barre d'aide
lbl.ShowUltraPill|Afficher l'option Ultra PC
help.ShowUltraPill|Off (par d\u00e9faut) : garde Graphismes > Profil de console sur Profile, Series X et Series S. On : ajoute le bouton visuel \u2605 Ultra PC au Profil de console (utilise le mode natif Series X en interne).
lbl.Window|Fen\u00eatre
lbl.Controls|Commandes
lbl.Prompts|Ic\u00f4nes des boutons
lbl.FirstPerson|Vue premi\u00e8re personne
lbl.Overlay|Panneau F9 au lancement
lbl.Compile|Compiler shaders en jeu
lbl.CompileThreads|Threads de compilation
lbl.ModMenu|Menu de mods (VISE, F5)
lbl.Coop|Coop\u00e9ration (F6)
lbl.Intro|Vid\u00e9os d'intro
lbl.Ultimate|\u00c9dition Ultimate
lbl.Mods|Mods (dossier mods)
lbl.CrashData|Donn\u00e9es de plantage
lbl.Extra|Variables avanc\u00e9es
help.Console|Ce que le jeu croit \u00eatre sa plateforme. Series X : d\u00e9tail complet (cartes 12 Go+, 24 Go+ de RAM). Series S : moins de m\u00e9moire et de temps GPU (cartes 8 Go+, 16 Go+ de RAM). Ultra (PC au maximum) : Series X pouss\u00e9e \u00e0 fond (16 Go+ de VRAM, 32 Go+ de RAM). Le ray tracing reste activ\u00e9 partout : le jeu en a besoin pour son \u00e9clairage.\nProfile : X avec High end ou Ultra, S avec Low end. Pris en compte au prochain d\u00e9marrage.
help.Resolution|La taille \u00e0 laquelle le jeu dessine l'image et le HUD.\nGame : celle du jeu (4K sur Series X). Les tailles plus petites sont plus rapides. Monitor : la taille de cet \u00e9cran (1440p sur un \u00e9cran 1440p, 4K maximum). Profile : Monitor avec High end, 1080p avec Low end.
help.Upscaler|Ce qui agrandit l'image rendue jusqu'\u00e0 la sortie.\nGame : le FSR int\u00e9gr\u00e9 au jeu. FSR : AMD FSR 4 (ML) sur la s\u00e9rie RX 9000, ou FSR 3.1 sur RX 6000/7000, NVIDIA et Intel. XeSS : Intel XeSS (plus net sur Intel Arc, fonctionne sur toute carte). Off : sortie native, sans upscaling.\nLa g\u00e9n\u00e9ration d'images exige FSR ou XeSS.
help.UpscaleQuality|\u00c9chelle de la r\u00e9solution interne avant l'upscaling FSR ou XeSS :\n- Native (1.0x) : r\u00e9solution de sortie compl\u00e8te (anti-aliasing seul \u2014 l'image la plus nette, co\u00fbt GPU maximal)\n- Ultra Quality (0.77x / \u00e9chelle 1.3x) : clart\u00e9 quasi native avec un l\u00e9ger gain de FPS\n- Quality (0.67x / \u00e9chelle 1.5x) : 2/3 par axe (1440p -> 960p, 4K -> 1440p) \u2014 le meilleur compromis\n- Balanced (0.58x / \u00e9chelle 1.72x) : bon compromis pour les sc\u00e8nes exigeantes\n- Performance (0.50x / \u00e9chelle 2.0x) : la moiti\u00e9 de la r\u00e9solution par axe (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / \u00e9chelle 3.0x) : un tiers par axe \u2014 FPS maximaux, image la plus douce\nActif seulement si l'Upscaler est sur FSR ou XeSS. Par d\u00e9faut du profil : Native en 1080p, Quality au-dessus de 1080p en High end ; Performance en Low end.
help.FsrVersion|Choisit la version d'AMD FidelityFX Super Resolution utilis\u00e9e pour l'upscaling FSR et la g\u00e9n\u00e9ration d'images FSR 2x.\nAuto : FSR 4 sur les GPU RX 9000, FSR 3.1 sur tous les autres. Choisir 3.1 sur une RX 9000 force le chemin analytique, plus l\u00e9ger, si vous pr\u00e9f\u00e9rez plus de FPS \u00e0 la reconstruction ML.
help.FrameRate|La limite d'images par seconde. Le jeu tourne \u00e0 vitesse normale \u00e0 n'importe quelle cadence (ses minuteurs suivent le temps r\u00e9el).\n60 : par d\u00e9faut. Uncapped : aussi vite que le PC le peut. 30 game, 60 shown : le jeu \u00e0 30 et la g\u00e9n\u00e9ration d'images FSR jusqu'\u00e0 60 (plus fluide sur les PC modestes).\nProfile : 60.
help.FrameGen|Images suppl\u00e9mentaires g\u00e9n\u00e9r\u00e9es entre celles du jeu : mouvement plus fluide, pas de vitesse de jeu ni de r\u00e9activit\u00e9 en plus. \u00c0 utiliser seulement \u00e0 partir d'environ 40 FPS r\u00e9els ; en dessous, l'image bave.\nFSR 2x / XeSS 2x : toute carte. XeSS 3x / 4x : Intel Arc uniquement (les autres obtiennent 2x). XeSS 3x / 4x (OptiScaler) : toute carte via OptiFG -> XeFG avec faible latence XeLL (Insert ouvre le menu). ANR 2x / 3x / 4x (OptiScaler) : Apex Neural Rendering FG, t\u00e9l\u00e9charg\u00e9 \u00e0 la demande, toute carte.\nActive FSR si l'upscaler est Game. D\u00e9sactive Anti-Lag 2.
help.AntiLag|AMD Radeon Anti-Lag 2 : moins de d\u00e9lai entre votre commande et l'image.\nCartes AMD avec pilote 2024 ou plus r\u00e9cent uniquement (RX 6000 et plus). Fonctionne avec Frame generation Off ou FSR 2x (pour 60 affich\u00e9s stables : cadence '30 game, 60 shown' avec Frame generation FSR 2x) ; pas avec XeSS, ANR ni la g\u00e9n\u00e9ration d'images d'OptiScaler.
help.CrashFix|Correctif pour les cartes AMD qui plantent avec 'device removed' quelques secondes apr\u00e8s l'entr\u00e9e dans le monde (surtout RX 6000 ; a aussi aid\u00e9 une RX 9000 \u00e0 l'armurerie).\nAuto : activ\u00e9 sur RX 6000. On : toute carte AMD : \u00e0 choisir si le jeu plante \u00e0 l'armurerie, en plong\u00e9e ou au stand de tir (peut faire scintiller les ombres sur RX 9000). Le premier lancement apr\u00e8s un changement reconstruit les shaders. Off : seulement en cas de probl\u00e8me. Sans effet sur NVIDIA ou Intel.
help.CompileThreads|Combien de threads CPU construisent les shaders (au premier lancement et en jouant). Auto : 3/4 du CPU (la moiti\u00e9 sur petits CPU en Low end). Max : tout le CPU (premier lancement le plus rapide). Fewer : la moiti\u00e9. Few : un quart.\nSi le jeu plante pendant la construction des shaders (amdxc64 dans le journal) : essayez Fewer.
help.Coop|Coop\u00e9ration \u00e0 deux joueurs, exp\u00e9rimental. On : en jeu, F6 ouvre le menu coop : un joueur h\u00e9berge, l'autre rejoint avec l'adresse de l'h\u00f4te (m\u00eame r\u00e9seau, ou un VPN comme Hamachi ou ZeroTier ; port UDP 7790 ouvert chez l'h\u00f4te).\nLes deux joueurs doivent avoir cette m\u00eame version. Ses panneaux s'affichent sur le jeu en Borderless ou Windowed, pas en Fullscreen. Les missions ne sont pas encore synchronis\u00e9es.
help.DepthOfField|La profondeur de champ du jeu (l'arri\u00e8re-plan ou le premier plan flous autour de ce qui est net, en vis\u00e9e, en cin\u00e9matique et avec l'appareil photo du t\u00e9l\u00e9phone). D\u00e9sactiv\u00e9e par d\u00e9faut : tout est net. La changer reconstruit quelques shaders une fois (quelques secondes).
help.Window|Borderless : remplit l'\u00e9cran sans changer le mode d'affichage (id\u00e9al avec Alt+Tab). Fullscreen : prend l'affichage. Windowed : une fen\u00eatre normale.\nBorderless (No Signal fix) : seulement pour les \u00e9crans 240Hz+ qui passent au noir ('No Signal') en jeu : Windows continue de composer l'image (un peu moins fluide).
help.Controls|Auto : souris et clavier avec vis\u00e9e 1:1 jusqu'\u00e0 l'usage d'une manette. Mouse and keyboard : toujours. Controller only : souris et clavier d\u00e9sactiv\u00e9s.\nF10 > Controls r\u00e9assigne les touches en jeu.
help.Overlay|Affiche le panneau de performance F9 d\u00e8s le d\u00e9but (FPS, upscaler, g\u00e9n\u00e9ration d'images, RT, Anti-Lag, m\u00e9moire). F9 l'active ou le d\u00e9sactive de toute fa\u00e7on en jeu.
help.Compile|Un shader rencontr\u00e9 pour la premi\u00e8re fois en jouant.\nSmooth (par d\u00e9faut) : aucune attente ; des \u00e9l\u00e9ments peuvent appara\u00eetre en retard, et un effet rare et unique (visage, cheveux) peut sembler faux jusqu'\u00e0 sa r\u00e9p\u00e9tition.\nComplete : le jeu l'attend : rien ne manque, mais \u00e7a saccade jusqu'\u00e0 la compilation de tous les shaders (avant, Outils > Compiler les shaders).
help.Theme|Les couleurs de ce launcher, du menu F10 et du panneau F9 du jeu.\nPurple : nuit n\u00e9on avec silhouettes de palmiers. Red : noir et rouge avec un l\u00e9ger tramage carbone. Midnight : bleu ardoise et cyan \u00e9lectrique avec une grille de micro-points. Santos : graphite et vert \u00e9meraude avec des silhouettes de l'horizon de Los Santos sur les c\u00f4t\u00e9s. Gold : obsidienne et or luxueux avec un motif dor\u00e9 discret. Synth : prune nocturne et rose n\u00e9on avec des lignes de grille r\u00e9tro. Slate : gris studio neutre et net avec des accents argent\u00e9s froids, sans motif. Red, Santos et Gold donnent aux menus du jeu l'aspect sombre (JAXE_THEME red) ; les autres gardent les couleurs du jeu. Le launcher change de couleur aussit\u00f4t, sans red\u00e9marrer.
help.AutoHideHelp|Off (par d\u00e9faut) : garde la barre d'aide du bas visible sur les onglets de r\u00e9glages. On : la masque jusqu'\u00e0 ce que la souris survole directement une option.
help.Language|La langue des textes du launcher lui-m\u00eame : onglets, titres, libell\u00e9s, aide et boutons. Elle change aussit\u00f4t, sans red\u00e9marrer. Les textes sans traduction restent en anglais.
help.ModMenu|Menu de mods VISE et extension de scripts (tiers, MIT ; t\u00e9l\u00e9charg\u00e9 une fois). F5 l'ouvre. Inclut 3 mods Luau dans bin\\scripts (Autosave toutes les 5 min, succ\u00e8s EarnedIt, Nap Mod sur bancs/chaises ; Outils > Ouvrir les scripts VISE). Solo hors ligne uniquement.\nOff : pas charg\u00e9 du tout.
help.Ultrawide|Rend en taille ultra-large avec le bon champ de vision et le bon HUD (un mod communautaire gratuit, t\u00e9l\u00e9charg\u00e9 une fois depuis son auteur).\nAuto : la taille de cet \u00e9cran (seulement s'il est plus large que 16:9). Off : 16:9 avec bandes noires sur les c\u00f4t\u00e9s. Plus lourd que le 16:9 : \u00e0 associer \u00e0 FSR ou XeSS.\nPeut casser la carte de pause ; mettez Off si quelque chose semble anormal.
help.D_texture_detail|Nettet\u00e9 des textures. Moins \u00e9conomise la m\u00e9moire vid\u00e9o (cartes 8 Go : 1 niveau en dessous).
help.D_texture_streaming_quality|Vitesse et quantit\u00e9 de textures charg\u00e9es en continu. Plus exige plus de m\u00e9moire vid\u00e9o et de vitesse de disque.
help.D_lod_scale|\u00c0 quelle distance les b\u00e2timents et objets gardent leur plein d\u00e9tail. Moins est plus rapide (0.5 = +2 \u00e0 3 FPS).
help.D_grass_lod|\u00c0 quelle distance l'herbe et les plantes sont dessin\u00e9es. Moins est plus rapide.
help.D_small_cull_threshold|Avec des nombres plus \u00e9lev\u00e9s, les petits objets lointains sont omis plus t\u00f4t (plus rapide, plus d'apparitions tardives). 0 : tous dessin\u00e9s.
help.D_directional_shadow_quality|D\u00e9tail des ombres du soleil. Gros co\u00fbt GPU en ultra.
help.D_reflection_quality|D\u00e9tail des reflets (eau, verre, voitures).
help.D_global_illumination_quality|Qualit\u00e9 de la lumi\u00e8re rebondie. Low est plus rapide mais scintille ; medium (celui du Low end) non. Ultra n'est pas propos\u00e9 : il pars\u00e8me les reflets de points color\u00e9s.
help.D_volumetrics_quality|Brume, nuages et rayons de lumi\u00e8re. Gros co\u00fbt GPU en high et ultra.
help.D_particle_quality|Fum\u00e9e, \u00e9tincelles et explosions.
help.D_hair_gpu_memory_budget|D\u00e9tail des cheveux et leur m\u00e9moire vid\u00e9o.
help.D_rt_directional_shadows|Ombres du soleil en ray tracing (Series X uniquement).
help.D_rt_dynamic_shadows|Ombres en ray tracing des \u00e9l\u00e9ments mobiles (Series X uniquement). Off est plus rapide.
help.D_motion_blur|Le flou de mouvement du jeu. D\u00e9sactiv\u00e9 par d\u00e9faut sur tout PC (Profile = off) ; on le r\u00e9tablit.
help.Vignette|Les bords assombris de l'\u00e9cran. D\u00e9sactiv\u00e9 par d\u00e9faut sur tout PC ; On r\u00e9tablit celui du jeu.
help.D_upscaler_sharpening|Nettet\u00e9 apr\u00e8s FSR ou XeSS. Faites glisser le curseur par pas de 10 % : 0 % = d\u00e9sactiv\u00e9, 100 % = le plus fort. Profile : celui du profil.
help.RayTracing|L'\u00e9clairage, les reflets et les ombres en ray tracing du jeu. Ce n'est pas un choix du launcher : sans lui, l'\u00e9clairage devient noir.\nOn : celui du jeu. Off : lance le profil Series S, le mode du jeu sans ray tracing (le plus rapide, un peu moins de d\u00e9tail).\nProfile : On avec High end (Series X), Off avec Low end (Series S).
help.CrashData|Seulement quand le jeu plante ('device removed') : le pilote garde ce que faisait la carte, ainsi le journal nomme le shader fautif. Un peu plus lent. Activez-le, jouez jusqu'au plantage, puis Outils > Enregistrer les journaux et envoyez le zip.
help.Hdr|Image HDR10 sur un \u00e9cran HDR. Activez d'abord le HDR dans Windows (Param\u00e8tres > Syst\u00e8me > Affichage > Utiliser HDR) ; sans cela, l'image reste SDR.\nMenus et HUD \u00e0 200 nits (Advanced : JAXE_HDR_PAPER_WHITE=80..500). La g\u00e9n\u00e9ration d'images fonctionne avec.
help.FirstPerson|D\u00e9marre en vue \u00e0 la premi\u00e8re personne (la cam\u00e9ra aux yeux du personnage). V (cam\u00e9ra : proche, \u00e9loign\u00e9e, premi\u00e8re personne) ou le menu F10 la changent en jeu.
help.Prompts|Quelles ic\u00f4nes de boutons le jeu affiche. Auto : symboles PlayStation avec une DualSense/DualShock connect\u00e9e, touches avec Mouse and keyboard, sinon Xbox. Pris en compte au prochain lancement.
help.Intro|Skip : directement dans le jeu, sans les vid\u00e9os de d\u00e9marrage. Play : les affiche.
help.Ultimate|On : le jeu re\u00e7oit le contenu de l'\u00e9dition Ultimate (la mise \u00e0 niveau Ultimate et son pack additionnel ; les sauvegardes faites avec en ont besoin). Off : \u00e9dition standard uniquement.
help.StreamBudget|Quelle part de la m\u00e9moire de la carte le jeu utilise pour charger textures et b\u00e2timents. Auto : sur cartes 10 Go+, g\u00e9r\u00e9 en jouant avec 2 Go de marge sur la taille rapide (3600 Mo Series X, 2000 Mo Series S) ; sur cartes de moins de 10 Go (p. ex. 8 Go), garde un pool fixe (2000 Mo Series S / Low end, ou jusqu'\u00e0 un tiers de la carte en Series X). Choisissez un pas de 100 Mo (1600-6000 Mo) pour r\u00e9gler \u00e0 la main. Sol ou murs flous ou tardifs : choisissez plus. FPS divis\u00e9s par deux apr\u00e8s quelques minutes : choisissez moins.
help.Mods|On : chaque mod .dll et .asi du dossier mods (Outils > Ouvrir le dossier des mods) se charge au d\u00e9marrage du jeu, ainsi les mods se partagent sans build d\u00e9di\u00e9. Off : aucun n'est charg\u00e9 (pour tester si un mod pose probl\u00e8me).
help.D_exposure|Luminosit\u00e9 de l'image finale par pas (EV) : sous 0 plus sombre, au-dessus de 0 plus clair. Faites glisser le curseur par pas de 0.25 EV (-1.00 \u00e0 +1.00). Profile : celui du profil. Aussi en direct en jeu (F10 > Picture).
help.Extra|Pour les tests : paires CL\u00c9=valeur s\u00e9par\u00e9es par ';' (noms JAXE_ uniquement), appliqu\u00e9es en dernier par-dessus tout le reste. Laissez vide sauf indication contraire. Taper un nom JAXE_ propose des variables ; le bouton Variables les liste toutes.
tool.Compile Shaders|Compiler les shaders
tooldesc.Compile Shaders|Compile maintenant tous les shaders rencontr\u00e9s par le jeu, avec tous les c\u0153urs du CPU, dans une fen\u00eatre avec progression (la premi\u00e8re fois, de 10 \u00e0 30 minutes). Ensuite, le jeu d\u00e9marre sans compiler.
tool.Save Logs|Enregistrer les journaux
tooldesc.Save Logs|R\u00e9unit les journaux et r\u00e9glages les plus r\u00e9cents dans un zip sur votre bureau, pour un rapport de bug.
tool.Reset Game Settings|R\u00e9initialiser le jeu
tooldesc.Reset Game Settings|Remet les r\u00e9glages du jeu (F10) par d\u00e9faut. Les choix du launcher sont conserv\u00e9s.
tool.Fix Shaders|R\u00e9parer les shaders
tooldesc.Fix Shaders|Met le cache de shaders de c\u00f4t\u00e9 quand l'image semble cass\u00e9e ou que le jeu plante au chargement. Le prochain lancement recompile tout.
tool.Shader Cache Folder|Dossier du cache
tooldesc.Shader Cache Folder|O\u00f9 sont conserv\u00e9s les shaders compil\u00e9s (plusieurs Go). Par d\u00e9faut : %LOCALAPPDATA%\\jaxe\\cache sur C:. Choisissez un dossier sur un autre disque pour y d\u00e9placer le cache ; il est d\u00e9plac\u00e9, rien n'est recompil\u00e9.
tool.Import Save Folder|Importer un dossier de sauvegarde
tooldesc.Import Save Folder|Choisissez un dossier (non compress\u00e9) contenant votre sauvegarde : les dossiers SARC0000~... ou un dossier au-dessus (le dossier data d'une ancienne installation enti\u00e8re convient). Votre sauvegarde actuelle est d'abord sauvegard\u00e9e.
tool.Import Save|Importer une sauvegarde
tooldesc.Import Save|Choisissez un zip contenant votre sauvegarde (les dossiers SARC0000~..., \u00e0 n'importe quelle profondeur), ou le jaxe.exe d'une autre installation pour copier sa sauvegarde. Votre sauvegarde actuelle est d'abord sauvegard\u00e9e.
tool.Reset All Settings|Tout r\u00e9initialiser
tooldesc.Reset All Settings|Tous les r\u00e9glages du launcher reviennent par d\u00e9faut (le dossier du jeu, celui du cache et le th\u00e8me sont conserv\u00e9s). En jeu, F10 > Controls > Reset remet aussi les r\u00e9glages du jeu.
tool.Load Save Preset|Charger une sauvegarde pr\u00eate
tooldesc.Load Save Preset|Partez d'une des sauvegardes fournies avec jaxe (saves\\presets) : deux sauvegardes du d\u00e9but de l'histoire, une \u00e0 70 % ou une \u00e0 100 %. Votre sauvegarde actuelle est d'abord sauvegard\u00e9e.
tool.Open Mods Folder|Ouvrir le dossier des mods
tooldesc.Open Mods Folder|Mods : placez ici le .dll ou .asi d'un mod ; il se charge au prochain d\u00e9marrage du jeu (Syst\u00e8me > Mods les d\u00e9sactive tous). Partagez les mods sous forme de ces fichiers.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames est la g\u00e9n\u00e9ration d'images du pilote graphique lui-m\u00eame : seul AMD Software (Adrenalin) l'active (Gaming > Graphics > AMD Fluid Motion Frames). Ceci ouvre AMD Software. Mettez Frame generation sur Off ici tant qu'elle est active (deux g\u00e9n\u00e9rateurs \u00e0 la fois bavent).
tool.Open Logs|Ouvrir les journaux
tooldesc.Open Logs|Chaque ex\u00e9cution \u00e9crit un journal et les r\u00e9glages exacts utilis\u00e9s. Joignez-les en signalant un probl\u00e8me.
tool.Get XeSS|Obtenir XeSS
tooldesc.Get XeSS|T\u00e9l\u00e9charge et installe Intel XeSS (upscaler et g\u00e9n\u00e9ration d'images) depuis la version officielle d'Intel, environ 60 Mo. Cela se fait aussi tout seul la premi\u00e8re fois que XeSS est choisi.
tool.Get ANR FG|Obtenir ANR FG
tooldesc.Get ANR FG|T\u00e9l\u00e9charge et installe Apex Neural Rendering FG (V.B20) depuis sa version GitHub dans bin\\OptiScaler\\custom. Cela se fait aussi tout seul la premi\u00e8re fois que ANR est choisi.
tool.Open VISE Scripts Folder|Ouvrir les scripts VISE
tooldesc.Open VISE Scripts Folder|Mods Luau de VISE (.luau) : placez-les ici ; ils se chargent avec le menu de mods activ\u00e9 (Syst\u00e8me > Menu de mods).
tool.Export Settings|Exporter les r\u00e9glages
tooldesc.Export Settings|Enregistre tous les r\u00e9glages du launcher dans un fichier (pour les conserver, les emporter sur un autre PC ou les partager). Le dossier du jeu est exclu ; le dossier du cache de shaders aussi.
tool.Import Settings|Importer les r\u00e9glages
tooldesc.Import Settings|Charge les r\u00e9glages du launcher depuis un fichier export\u00e9. Votre dossier de jeu, celui du cache de shaders et les variables avanc\u00e9es restent tels quels.
tool.Check Updates|Rechercher des mises \u00e0 jour
tooldesc.Check Updates|Cherche une version plus r\u00e9cente. Vos r\u00e9glages, sauvegardes, cache de shaders et journaux sont conserv\u00e9s. Remarque : la mise \u00e0 jour \u00e9crase jaxe.ps1 avec le launcher d'origine ; sauvegardez-le ou r\u00e9installez jaxe+ ensuite.
msg.resetTab|Remettre tous les r\u00e9glages de cet onglet par d\u00e9faut ?
msg.resetAll|Remettre tous les r\u00e9glages du launcher par d\u00e9faut ? (Le dossier du jeu, celui du cache et le th\u00e8me sont conserv\u00e9s.)
msg.resetAllDone|Tous les r\u00e9glages du launcher sont revenus par d\u00e9faut.
msg.slotSaved|Choix actuels enregistr\u00e9s dans l'emplacement {0}.
msg.slotLoaded|Emplacement {0} charg\u00e9.
msg.slotEmpty|L'emplacement {0} est vide. R\u00e9glez tout \u00e0 votre go\u00fbt, puis cliquez d'abord sur Enregistrer l'emplacement {0}.
msg.slotFail|Impossible d'enregistrer l'emplacement : {0}
ui.close|Fermer
ctl.title|Commandes - clavier, souris et raccourcis
ctl.note|Disposition par d\u00e9faut (v2026.12.09.2) pour la disposition de manette 1/3. R\u00e9assignez en direct en jeu via F10 -> Controls (F10 -> Controls -> Reset r\u00e9tablit les valeurs par d\u00e9faut) ou modifiez bin\\bindings.ini (touches s\u00e9par\u00e9es par des virgules).
ctl.open|Ouvrir bindings.ini
ctl.noBindings|bindings.ini n'a pas encore \u00e9t\u00e9 cr\u00e9\u00e9. Il appara\u00eet dans le dossier bin quand vous changez une touche en jeu (F10 > Controls) ou apr\u00e8s le premier lancement du jeu avec cette version.
sw.title|Variables - r\u00e9f\u00e9rence JAXE_
sw.note|Les variables avanc\u00e9es sont des paires CL\u00c9=valeur s\u00e9par\u00e9es par ';' (noms JAXE_ uniquement), appliqu\u00e9es en dernier par-dessus tout le reste. Stock = ce que le launcher d\u00e9finit avec chaque option par d\u00e9faut ; Active = ce que le prochain lancement d\u00e9finira avec vos choix (une valeur diff\u00e9rente s'affiche dans la couleur d'accent). Choisissez une ligne, modifiez la valeur, puis cliquez sur Ins\u00e9rer la variable.
sw.colName|Nom
sw.colStock|Par d\u00e9faut
sw.colActive|Valeur active
sw.colDesc|R\u00f4le / Impact sur les performances
sw.pick|Choisissez une variable ci-dessus pour voir son r\u00f4le.
sw.value|Valeur
sw.insert|Ins\u00e9rer la variable
sw.status|Double-cliquez sur une ligne, ou cliquez sur Ins\u00e9rer la variable, pour l'ajouter aux Variables avanc\u00e9es.
sw.pickFirst|Choisissez d'abord une variable dans la liste.
sw.semi|Une valeur ne peut pas contenir de point-virgule.
sw.added|{0}={1} ajout\u00e9 aux Variables avanc\u00e9es.
sw.hwYes|Les variables dans la couleur d'accent s'appliquent \u00e0 votre mat\u00e9riel : {0} ({1}, {2}).
sw.hwNo|Aucune variable sp\u00e9cifique au GPU ne s'applique \u00e0 votre mat\u00e9riel : {0} ({1}, {2}).
sw.vramUnknown|VRAM inconnue
sw.genUnknown|g\u00e9n\u00e9ration inconnue
g.On foot|\u00c0 pied
g.In a vehicle|En v\u00e9hicule
g.Everywhere|Partout
g.jaxe keys|Touches jaxe
g.Launcher hotkeys|Raccourcis du launcher
g.W A S D / Mouse|W A S D / Souris
g.Left / Right Mouse|Souris gauche / droite
g.Tab (hold)|Tab (maintenir)
g.C / Middle Mouse|C / Clic molette
g.Caps Lock / Mouse 4|Caps Lock / Souris 4
g.Aircraft|A\u00e9ronefs
g.Alt (hold)|Alt (maintenir)
g.Move / Look|Se d\u00e9placer / Regarder
g.Shoot / Aim|Tirer / Viser
g.Sprint|Sprinter
g.Jump / Climb|Sauter / Grimper
g.Crouch / Stealth|S'accroupir / Furtivit\u00e9
g.Reload / Melee|Recharger / Corps \u00e0 corps
g.Cover|Couverture
g.Interact / Talk|Interagir / Parler
g.Enter vehicle|Monter dans le v\u00e9hicule
g.Weapon wheel|Roue des armes
g.Look behind|Regarder derri\u00e8re
g.Focus / Special (LS + RS)|Concentration / Sp\u00e9cial (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|Cam\u00e9ra : Proche -> \u00c9loign\u00e9e -> Premi\u00e8re personne -> Proche
g.Gas / Brake-Reverse / Steer|Acc\u00e9l\u00e9rer / Freiner-Marche arri\u00e8re / Diriger
g.Handbrake|Frein \u00e0 main
g.Leave vehicle|Quitter le v\u00e9hicule
g.Horn|Klaxon
g.Radio (Left Arrow or 3 too)|Radio (aussi Fl\u00e8che gauche ou 3)
g.Vehicle weapons (bumpers)|Armes du v\u00e9hicule (g\u00e2chettes hautes)
g.Lean forward / back|Se pencher en avant / arri\u00e8re
g.B button (vehicle action)|Bouton B (action du v\u00e9hicule)
g.W A S D stick, Shift throttle, Ctrl brake|Stick avec W A S D, Shift acc\u00e9l\u00e8re, Ctrl freine
g.Pause menu / Map|Menu pause / Carte
g.Phone|T\u00e9l\u00e9phone
g.D-pad down|Croix directionnelle bas
g.D-pad right|Croix directionnelle droite
g.Accept / Back|Valider / Retour
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|La souris d\u00e9place le stick droit (crochetage, vol de voiture, p\u00eache)
g.Right stick by keys|Stick droit au clavier
g.In-game settings and key rebinding|R\u00e9glages du jeu et r\u00e9assignation des touches
g.Performance panel (Full -> FPS only -> Off)|Panneau de performance (Complet -> FPS seul -> Off)
g.Copy the current frame (panel included) to the clipboard|Copie l'image actuelle (panneau inclus) dans le presse-papiers
g.First-person toggle (also the mod menu when enabled)|Bascule la premi\u00e8re personne (aussi le menu de mods s'il est activ\u00e9)
g.Mouse capture toggle|Bascule la capture de la souris
g.Co-op menu (when enabled)|Menu coop (s'il est activ\u00e9)
g.Fullscreen / Window|Plein \u00e9cran / Fen\u00eatr\u00e9
g.Switch tabs|Changer d'onglet
g.Cycle tabs|Parcourir les onglets
g.Launch (PLAY - F5)|Lancer (JOUER - F5)
g.Clear search / Close|Effacer la recherche / Fermer
sw.JAXE_FRAME_RATE|Limite d'images par seconde. 0 = sans limite ; 30 fait tourner le jeu \u00e0 ses propres 30 pour que la g\u00e9n\u00e9ration d'images en affiche 60. Les limites \u00e9lev\u00e9es co\u00fbtent du temps GPU.
sw.JAXE_RESOLUTION|Taille \u00e0 laquelle l'image et le HUD sont dessin\u00e9s (LargeurxHauteur). Non d\u00e9fini = la taille du jeu (4K sur Series X). Plus petit est plus rapide.
sw.JAXE_UPSCALER|Notre upscaler : fsr, xess ou off. La g\u00e9n\u00e9ration d'images exige fsr ou xess.
sw.JAXE_UPSCALER_SCALE|\u00c9chelle de rendu : 1.0 natif, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. Moins = plus rapide, plus doux.
sw.JAXE_FSR_VERSION|Force la version de FSR (upscaler et g\u00e9n\u00e9ration d'images). Non d\u00e9fini = la plus r\u00e9cente propos\u00e9e par le pilote.
sw.JAXE_FRAME_GENERATION|Multiplicateur de g\u00e9n\u00e9ration d'images, utilis\u00e9 avec JAXE_FRAME_GENERATOR. Mouvement plus fluide, pas de vitesse de jeu en plus ; \u00e0 utiliser \u00e0 partir d'environ 40 FPS r\u00e9els.
sw.JAXE_FRAME_GENERATOR|Quel g\u00e9n\u00e9rateur d'images : fsr ou dlss (Apex ANR FG passe par dlss).
sw.JAXE_FSR_FG_VERSION|Version de la g\u00e9n\u00e9ration d'images FSR ; 3.1 est utilis\u00e9e sur les cartes autres que la s\u00e9rie RX 9000.
sw.JAXE_XESS_FG|Nombre d'images de la g\u00e9n\u00e9ration XeSS (2, 3 ou 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2 : moins de latence d'entr\u00e9e. Fonctionne avec la g\u00e9n\u00e9ration d'images FSR 2x ou sans ; pas avec celle de XeSS ni d'OptiScaler.
sw.JAXE_REFLEX|Interrupteur Reflex. Le launcher le met sur off pour Apex ANR FG (via OptiScaler, il retenait chaque image d'environ 200 ms).
sw.JAXE_EVEN_PACING|D\u00e9marre les images de fa\u00e7on r\u00e9guli\u00e8re avec la g\u00e9n\u00e9ration d'images, pour qu'une image d\u00e9marr\u00e9e plus t\u00f4t pour rattraper son retard ne se voie pas comme une saccade.
sw.JAXE_DISPLAY_MODE|Mode de fen\u00eatre : borderless, fullscreen ou windowed.
sw.JAXE_BORDERLESS|1 force borderless par-dessus le r\u00e9glage du jeu ; 0 pour Windowed. Alt+Enter bascule toujours en jeu.
sw.JAXE_BORDERLESS_SHORT|Fen\u00eatre plus courte d'1 px (le correctif No Signal pour \u00e9crans DSC 240Hz+). Un peu moins fluide ; la barre des t\u00e2ches peut appara\u00eetre.
sw.JAXE_NO_TEARING|Mode sans tearing utilis\u00e9 avec le correctif No Signal : Windows continue de composer l'\u00e9cran.
sw.JAXE_CONTROLS|Entr\u00e9e : auto, mnk (souris et clavier) ou pad (manette).
sw.JAXE_MNK|0 d\u00e9sactive la souris et le clavier natifs (manette seule).
sw.JAXE_PROMPTS|Ic\u00f4nes de boutons : keys, playstation ou xbox.
sw.JAXE_FIRST_PERSON|Active la vue \u00e0 la premi\u00e8re personne (F7 la bascule en jeu).
sw.JAXE_HDR|Sortie HDR10. Exige le HDR de Windows activ\u00e9 pour l'\u00e9cran ; sinon l'image reste SDR.
sw.JAXE_HDR_PAPER_WHITE|Luminosit\u00e9 des menus et du HUD SDR en nits quand le HDR est activ\u00e9.
sw.JAXE_STREAM_AUTO|Le jeu g\u00e8re le pool de m\u00e9moire de streaming selon la m\u00e9moire de la carte, en descendant jusqu'\u00e0 JAXE_STREAM_FLOOR_MB seulement quand la carte se remplit.
sw.JAXE_STREAM_FLOOR_MB|Plancher de ce pool automatique (3600 Series X, 2000 Series S). Trop bas laisse sol et arbres manquants.
sw.JAXE_CARD_BUDGET_MB|Test : lance le jeu comme si le budget m\u00e9moire de la carte \u00e9tait de ces Mo (celui d'une carte 8 Go est d'environ 7000).
sw.JAXE_SHADER_OPT|Options de traduction de shaders plus rapide (16 bits natif, multiplication simple, min/max exacts et arrondi half). Un changement peut reconstruire les shaders une fois.
sw.JAXE_FEED_DIRECT|Heap graphique aliment\u00e9 directement depuis la m\u00e9moire du titre : environ +17 % de FPS sur une RX 9070 XT.
sw.JAXE_PIPELINE_SMOOTH|Compilations de shaders douces en jeu (Compile : Smooth) : les pipelines rencontr\u00e9s pour la premi\u00e8re fois bloquent moins l'image.
sw.JAXE_PRELOAD_THREADS|Threads de construction des shaders : low, medium ou max. Moins aide quand une compilation plante (amdxc64) ou que CPU et RAM sont justes.
sw.JAXE_LOAD_RESET|0 d\u00e9sactive la r\u00e9initialisation automatique des images apr\u00e8s les chargements (le launcher l'active sur les cartes de moins de 12 Go).
sw.JAXE_HEAP_FIRST_LANE|Correctif de plantages AMD, partie 1 : les indices du heap de descripteurs sont lus comme une seule valeur par wave. 0 force off.
sw.JAXE_MESH_COUNTS|Correctif de plantages AMD, partie 2 : les programmes de mesh d\u00e9clarent les nombres qu'ils \u00e9crivent r\u00e9ellement.
sw.JAXE_OWNED_SLAB|D\u00e9sactive le placement de copies appartenant au GPU dans des heaps partag\u00e9s pour \u00e9viter les blocages du GPU au chargement du monde sur cartes AMD RX 7000 (RDNA 3).
sw.JAXE_D3D12_DRED|Donn\u00e9es de plantage : enregistre les d\u00e9tails des plantages GPU. Co\u00fbte des FPS (environ 13 % mesur\u00e9 ailleurs) ; \u00e0 utiliser seulement pour capturer un plantage.
sw.JAXE_PERF_OVERLAY|Panneau de performance F9 activ\u00e9 au d\u00e9marrage.
sw.JAXE_NO_MODS|1 ne charge aucun mod du dossier mods.
sw.JAXE_OWNED_ADDONS|0 = \u00e9dition Standard : sans le contenu de la mise \u00e0 niveau Ultimate ni du pack additionnel.
sw.JAXE_COOP|Coop\u00e9ration \u00e0 deux joueurs (exp\u00e9rimental) charg\u00e9e et en attente ; h\u00e9bergez ou rejoignez avec F6, LAN ou VPN.
sw.JAXE_VIGNETTE|R\u00e9tablit les bords assombris de l'\u00e9cran du jeu (d\u00e9sactiv\u00e9s par d\u00e9faut).
sw.JAXE_DOF|Garde la profondeur de champ du titre (d\u00e9sactiv\u00e9e par d\u00e9faut) ; quelques programmes sont retraduits une fois.
sw.JAXE_THEME|Aspect sombre pour les surcouches F9 / F10 du jeu (d\u00e9fini par les th\u00e8mes Red, Santos et Gold).
log.mods|\u00c9DITION LAUNCHER PERSONNALIS\u00c9 (PAR RAPPORT \u00c0 JAXE D'ORIGINE)\n------------------------------------------------------------\n\n1. Th\u00e8mes, couleurs et langues\n   - Sept th\u00e8mes dans Syst\u00e8me > Th\u00e8me : Purple (accent or-orang\u00e9 coucher de soleil avec silhouettes de palmiers en bas \u00e0 droite), Red (cramoisi avec un l\u00e9ger tramage carbone), Midnight (bleu ardoise et cyan \u00e9lectrique avec grille de micro-points), Santos (graphite et vert \u00e9meraude avec silhouettes de l'horizon de Los Santos sur les c\u00f4t\u00e9s), Gold (obsidienne et or luxueux avec motif de filigrane en mosa\u00efque), Synth (prune outrun et rose-magenta n\u00e9on avec lignes de grille r\u00e9tro) et Slate (gris studio neutre et net avec accents argent\u00e9s froids).\n   - Le changement instantan\u00e9 repeint toute la fen\u00eatre, les curseurs, les cartes, les fonds, la barre d'accent du haut et la barre de titre de Windows 11 en une seule image, sans red\u00e9marrer.\n   - Red, Santos et Gold synchronisent les surcouches F9/F10 du jeu en mode sombre (JAXE_THEME=red), et tous les th\u00e8mes exportent JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).\n   - \u00c9chelle d'interface dans Syst\u00e8me : Auto ou 75%-150% met \u00e0 l'\u00e9chelle polices, hauteur des lignes, barre lat\u00e9rale, cartes et boutons pour les \u00e9crans 1080p, 1440p ou 4K. La barre d'aide \u00e0 masquage automatique (optionnelle, d\u00e9sactiv\u00e9e par d\u00e9faut) n'appara\u00eet que lorsque le pointeur survole un r\u00e9glage.\n   - Indicateurs de qualit\u00e9 maximale : la carte de profil \u2605 Ultra - Maxed PC dans Jouer et des rep\u00e8res \u2605 sur les choix de qualit\u00e9 maximale dans Graphismes et D\u00e9tails.\n   - Titre et logo lat\u00e9ral jaxe+ \u00e0 la couleur d'accent du th\u00e8me, et barres de d\u00e9filement sombres personnalis\u00e9es sur chaque page, qui suivent le th\u00e8me.\n   - Variables adapt\u00e9es au GPU : le guide des Variables met en avant les variables JAXE_ utiles pour votre GPU d\u00e9tect\u00e9.\n   - Copier diagnostic dans Outils copie dans le presse-papiers votre GPU/VRAM d\u00e9tect\u00e9, le profil actif, la r\u00e9solution, l'upscaler et les variables JAXE_ pour le d\u00e9pannage.\n   - Onze langues dans Syst\u00e8me > Langue, avec des noms bilingues comme Espa\u00f1ol (Spanish) : English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. Un choix retraduit tout le launcher aussit\u00f4t, sans red\u00e9marrer.\n\n2. Mise en page adaptative, \u00e9chelle et m\u00e9moire de fen\u00eatre\n   - Les pages se centrent horizontalement jusqu'\u00e0 une largeur maximale de 1000 px ; les polices grandissent jusqu'\u00e0 1.20x et les contr\u00f4les s'\u00e9largissent de 420 \u00e0 540 px quand la fen\u00eatre grandit.\n   - La barre du bas (92 -> 62 px) et le bouton JOUER - F5 (56 -> 40 px) s'amincissent progressivement en plein \u00e9cran pour gagner de la hauteur, tandis que le panneau d'aide grandit dynamiquement (jusqu'\u00e0 260 px) pour que les longues descriptions ne soient jamais coup\u00e9es.\n   - Fen\u00eatre en double tampon et mise \u00e0 jour de la mise en page au rel\u00e2chement du redimensionnement pour un glissement fluide, plus la m\u00e9morisation dans winpos.json de la taille, de la position et de l'\u00e9tat agrandi.\n\n3. Recherche globale entre onglets\n   - Champ de recherche dans la barre lat\u00e9rale (Ctrl+F) avec saisie semi-automatique qui propose des noms de r\u00e9glages et filtre Graphismes, D\u00e9tails et Syst\u00e8me ensemble dans une vue unifi\u00e9e de r\u00e9sultats, avec les \u00e9tiquettes [Graphismes], [D\u00e9tails] et [Syst\u00e8me] et des contr\u00f4les en direct.\n   - Vider le champ, cliquer sur x ou appuyer sur \u00c9chap quitte la recherche et restaure votre onglet pr\u00e9c\u00e9dent.\n\n4. Curseurs personnalis\u00e9s et \u00e9chelles d'upscaler r\u00e9tablies\n   - Curseurs assortis au th\u00e8me dans D\u00e9tails pour la Nettet\u00e9 (0 % Off \u00e0 100 % par pas de 10 %) et l'Exposition (-1.00 \u00e0 +1.00 EV par pas de 0.25), chacun avec un bouton de bascule Profile.\n   - Ultra Quality (0.77x) et Ultra Performance (0.33x) r\u00e9tablis dans la qualit\u00e9 d'upscaling et l'\u00e9chelle au lancement, plus des infobulles enrichies avec les rapports FSR/upscaler.\n\n5. Suivi des r\u00e9glages modifi\u00e9s et r\u00e9initialisation par onglet\n   - Les r\u00e9glages modifi\u00e9s affichent un point d'accent et une \u00e9tiquette teint\u00e9e, avec des compteurs en direct des modifi\u00e9s sur les onglets Graphismes, D\u00e9tails et Syst\u00e8me, plus un badge [n r\u00e9glages personnalis\u00e9s] dans la barre de lancement.\n   - Les boutons R\u00e9initialiser en haut \u00e0 droite remettent par d\u00e9faut uniquement les r\u00e9glages de cet onglet, apr\u00e8s confirmation.\n\n6. Am\u00e9liorations de l'onglet Jouer, emplacements de profil personnalis\u00e9s et sauvegardes automatiques\n   - Cartes de profil enrichies \u2605 Ultra - PC au maximum, Haut de gamme - Series X et Entr\u00e9e de gamme - Series S, taille du cache de shaders en direct (Go) et compteur de mods actifs sur la carte mat\u00e9riel, et boutons d'ouverture rapide du dossier du jeu et de Sauvegardes/Donn\u00e9es.\n   - Deux emplacements de profil personnalis\u00e9s persistants (Emplacement 1 et 2, enregistr\u00e9s dans profiles.json) pour changer de configuration compl\u00e8te en un clic.\n   - Sauvegardes automatiques tournantes des parties (data\\<title id>\\auto-backups\\, en gardant les 3 copies les plus r\u00e9centes) avant chaque lancement.\n\n7. Raccourcis clavier, r\u00e9f\u00e9rences ? Commandes et Variables\n   - Bouton JOUER - F5 pour lancer ; 1-6 (ou 1-6 du pav\u00e9 num\u00e9rique) sautent aux onglets ; Ctrl+Tab parcourt les onglets ; F5 ou Ctrl+Enter lancent ; \u00c9chap quitte les champs de texte ou efface la recherche.\n   - Le bouton ? Commandes de Syst\u00e8me ouvre un guide assorti au th\u00e8me du clavier, de la souris, des touches jaxe et des raccourcis du launcher (v2026.12.09.2), avec un bouton en un clic pour ouvrir bindings.ini.\n   - Le bouton \u00e0 engrenage Variables de Syst\u00e8me liste chaque variable JAXE_ connue du launcher avec sa valeur par d\u00e9faut, sa valeur pour le prochain lancement et son r\u00f4le ; Ins\u00e9rer la variable l'ajoute aux Variables avanc\u00e9es. Le champ Variables avanc\u00e9es propose aussi des noms de variables \u00e0 la premi\u00e8re saisie.\n\n8. Journal des modifications \u00e0 deux vues et am\u00e9liorations des Outils\n   - Bascule entre les notes de Launcher Mods et d'Official Release (locales ou r\u00e9cup\u00e9r\u00e9es depuis le d\u00e9p\u00f4t du projet, avec repli hors ligne).\n   - Boutons d'Outils plus larges (176 x 42) pour que les libell\u00e9s longs ne soient jamais coup\u00e9s, plus un remplissage bas complet pour que le d\u00e9filement reste d\u00e9gag\u00e9 de la barre de lancement.
tool.Copy Launch Info|Copier diagnostic
tooldesc.Copy Launch Info|Copie dans le presse-papiers votre GPU/VRAM d\u00e9tect\u00e9, le profil actif, la r\u00e9solution, l'upscaler et les variables JAXE_* pour le d\u00e9pannage.
msg.launchInfoCopied|Infos de lancement copi\u00e9es dans le presse-papiers !
'@
foreach ($frLn in ($frData -split "`r?`n")) { if ($frLn -match '^([^|]+)\|(.*)$') { $i18n[$LangFr][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Portugues (first half: core UI; help texts, Tools, guides, changelog fall back to English until Part 2).
$ptData = @'
nav.Play|Jogar
nav.Graphics|Gr\u00e1ficos
nav.Detail|Detalhe
nav.System|Sistema
nav.Tools|Ferramentas
nav.Changelog|Novidades
btn.play|JOGAR - F5
btn.resetTab|Redefinir
btn.controls|? Controles
btn.switches|Vari\u00e1veis
footer.launchWith|INICIAR COM
footer.tweak|ajuste personalizado
footer.tweaks|ajustes personalizados
search.placeholder|Buscar ajustes...
search.title|Resultados da busca
search.none|Nenhum ajuste corresponde \u00e0 sua busca.
search.found.one|{0} ajuste encontrado em Gr\u00e1ficos, Detalhe e Sistema. As altera\u00e7\u00f5es aqui s\u00e3o imediatas.
search.found.many|{0} ajustes encontrados em Gr\u00e1ficos, Detalhe e Sistema. As altera\u00e7\u00f5es aqui s\u00e3o imediatas.
slot.Load|Carregar
slot.Save|Salvar
slot.word|Slot
slot.load3|Carregar Slot 3
slot.save3|Salvar Slot 3
slot.load4|Carregar Slot 4
slot.save4|Salvar Slot 4
play.gameFolder|Pasta do jogo
play.browse|Procurar...
play.openGame|Abrir pasta do jogo
play.openSaves|Abrir saves/dados
play.profile|Perfil
play.detect|Detectar melhores ajustes para este PC
play.tune|Ajustar FPS (executa o jogo)
play.tuneNote|Ajustar executa um benchmark: o jogo reinicia sozinho v\u00e1rias vezes (at\u00e9 25 min).
play.prof.High end|Alto desempenho \u2014 Series X\nDetalhe total e ray tracing, 1080p, FSR 4 em tamanho nativo (s\u00f3 antialiasing), limite de 60 FPS. Para placas de 12 GB+ e 24 GB+ de RAM.
play.prof.Low end|Baixo desempenho \u2014 Series S\n1080p, FSR Performance (metade do tamanho), 60 FPS, menos detalhe do mundo, sombras e mem\u00f3ria de texturas. Para placas de 8 GB+ / 16 GB+ de RAM.
play.prof.Ultra|\u2605 Ultra \u2014 PC no m\u00e1ximo\nSeries X no m\u00e1ximo: 1440p, FSR Ultra Quality (0.77x), 60 FPS, ray tracing completo e detalhe ultra. Recomendado para 16 GB+ de VRAM / 32 GB+ de RAM.
page.Play.title|Jogar
page.Play.sub|Seu PC, a pasta do jogo e o perfil.
page.Graphics.title|Gr\u00e1ficos
page.Graphics.sub|Sobre o perfil ('Profile' mant\u00e9m a escolha do perfil).
page.Detail.title|Detalhe
page.Detail.sub|Ajustes gr\u00e1ficos pr\u00f3prios do jogo, sobre o perfil ('Profile' mant\u00e9m os do perfil).
page.System.title|Sistema
page.System.sub|Janela, controles e vari\u00e1veis avan\u00e7adas.
page.Tools.title|Ferramentas
page.Tools.sub|Shaders, saves, logs e atualiza\u00e7\u00f5es.
page.Changelog.title|Novidades
page.Changelog.sub|Melhorias do launcher personalizado em rela\u00e7\u00e3o ao jaxe original
lbl.Console|Perfil de console
lbl.Resolution|Resolu\u00e7\u00e3o
lbl.Upscaler|Upscaler
lbl.FsrVersion|Vers\u00e3o do FSR
lbl.UpscaleQuality|Qualidade do upscale
lbl.Ultrawide|Ultrawide
lbl.FrameRate|Limite de FPS
lbl.FrameGen|Gera\u00e7\u00e3o de quadros
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|Mem\u00f3ria de streaming
lbl.CrashFix|Corre\u00e7\u00e3o de falhas AMD
lbl.D_texture_detail|Texturas
lbl.D_texture_streaming_quality|Streaming de texturas
lbl.D_lod_scale|Detalhe do mundo (LOD)
lbl.D_grass_lod|Detalhe da grama
lbl.D_small_cull_threshold|Objetos pequenos
lbl.D_directional_shadow_quality|Sombras
lbl.D_reflection_quality|Reflexos
lbl.D_global_illumination_quality|Ilumina\u00e7\u00e3o global
lbl.D_volumetrics_quality|N\u00e9voa e nuvens
lbl.D_particle_quality|Part\u00edculas
lbl.D_hair_gpu_memory_budget|Cabelo
lbl.D_rt_directional_shadows|Sombras RT do sol
lbl.D_rt_dynamic_shadows|Sombras RT m\u00f3veis
lbl.D_motion_blur|Desfoque de movimento
lbl.Vignette|Vinheta
lbl.DepthOfField|Profundidade de campo
lbl.D_upscaler_sharpening|Nitidez
lbl.D_exposure|Exposi\u00e7\u00e3o (brilho)
lbl.Theme|Tema
lbl.Language|Idioma
lbl.UiScale|Escala da interface
help.UiScale|Dimensiona toda a interface do launcher (fontes, altura das linhas, barra lateral, cart\u00f5es e bot\u00f5es) para monitores 1080p, 1440p ou 4K. Auto ajusta suavemente conforme a largura da janela.
lbl.AutoHideHelp|Ocultar barra de ajuda
lbl.ShowUltraPill|Mostrar op\u00e7\u00e3o Ultra PC
help.ShowUltraPill|Off (padr\u00e3o): mant\u00e9m Gr\u00e1ficos > Perfil de console em Profile, Series X e Series S. On: adiciona o bot\u00e3o visual \u2605 Ultra PC ao Perfil de console (usa o modo nativo Series X internamente).
lbl.Window|Janela
lbl.Controls|Controles
lbl.Prompts|\u00cdcones dos bot\u00f5es
lbl.FirstPerson|Primeira pessoa
lbl.Overlay|Painel F9 ao iniciar
lbl.Compile|Compila\u00e7\u00e3o de shaders
lbl.CompileThreads|Threads de shaders
lbl.ModMenu|Menu de mods (VISE, F5)
lbl.Coop|Cooperativo (F6)
lbl.Intro|V\u00eddeos de abertura
lbl.Ultimate|Edi\u00e7\u00e3o Ultimate
lbl.Mods|Mods (pasta mods)
lbl.CrashData|Dados de falhas
lbl.Extra|Vari\u00e1veis avan\u00e7adas
help.Console|O que o jogo acha que \u00e9 a sua plataforma. Series X: detalhe total (placas de 12 GB+, 24 GB+ de RAM). Series S: menos mem\u00f3ria e menos tempo de GPU (placas de 8 GB+, 16 GB+ de RAM). Ultra (PC no m\u00e1ximo): Series X no m\u00e1ximo (16 GB+ de VRAM, 32 GB+ de RAM). O ray tracing continua ativo em todos: o jogo precisa dele para a ilumina\u00e7\u00e3o.\nProfile: X com High end ou Ultra, S com Low end. Vale a partir da pr\u00f3xima inicializa\u00e7\u00e3o.
help.Resolution|O tamanho em que o jogo desenha a imagem e a HUD.\nGame: o do pr\u00f3prio jogo (4K no Series X). Tamanhos menores s\u00e3o mais r\u00e1pidos. Monitor: o tamanho deste monitor (1440p num monitor 1440p, no m\u00e1ximo 4K). Profile: Monitor com High end, 1080p com Low end.
help.Upscaler|O que amplia a imagem renderizada at\u00e9 a sa\u00edda.\nGame: o FSR embutido do jogo. FSR: AMD FSR 4 (ML) na s\u00e9rie RX 9000, ou FSR 3.1 em RX 6000/7000, NVIDIA e Intel. XeSS: Intel XeSS (mais n\u00edtido em Intel Arc, funciona em qualquer placa). Off: sa\u00edda nativa, sem upscaling.\nA gera\u00e7\u00e3o de quadros exige FSR ou XeSS.
help.UpscaleQuality|Escala da resolu\u00e7\u00e3o interna antes do upscaling FSR ou XeSS:\n- Native (1.0x): resolu\u00e7\u00e3o de sa\u00edda completa (s\u00f3 antialiasing \u2014 a imagem mais n\u00edtida, maior custo de GPU)\n- Ultra Quality (0.77x / escala 1.3x): clareza quase nativa com um pequeno ganho de FPS\n- Quality (0.67x / escala 1.5x): 2/3 por eixo (1440p -> 960p, 4K -> 1440p) \u2014 o melhor equil\u00edbrio\n- Balanced (0.58x / escala 1.72x): bom meio-termo para cenas pesadas\n- Performance (0.50x / escala 2.0x): metade da resolu\u00e7\u00e3o por eixo (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / escala 3.0x): um ter\u00e7o por eixo \u2014 FPS m\u00e1ximo, imagem mais suave\nS\u00f3 vale com o Upscaler em FSR ou XeSS. Padr\u00e3o do Profile: Native em 1080p, Quality acima de 1080p no High end; Performance no Low end.
help.FsrVersion|Escolhe a vers\u00e3o do AMD FidelityFX Super Resolution usada no upscaling FSR e na gera\u00e7\u00e3o de quadros FSR 2x.\nAuto: usa FSR 4 em GPUs RX 9000 e FSR 3.1 em todas as outras. Escolher 3.1 numa RX 9000 for\u00e7a o caminho anal\u00edtico, mais leve, se voc\u00ea prefere mais FPS \u00e0 reconstru\u00e7\u00e3o ML.
help.FrameRate|O limite de quadros. O jogo roda em velocidade normal em qualquer taxa (seus timers seguem o tempo real).\n60: padr\u00e3o. Uncapped: o mais r\u00e1pido que o PC aguentar. 30 game, 60 shown: o jogo a 30 e gera\u00e7\u00e3o de quadros FSR at\u00e9 60 (mais fluido em PCs fracos).\nProfile: 60.
help.FrameGen|Quadros extras gerados entre os do jogo: movimento mais fluido, n\u00e3o mais velocidade nem resposta. Use s\u00f3 a partir de uns 40 FPS reais; abaixo disso borra.\nFSR 2x / XeSS 2x: qualquer placa. XeSS 3x / 4x: s\u00f3 Intel Arc (as demais recebem 2x). XeSS 3x / 4x (OptiScaler): qualquer placa via OptiFG -> XeFG com baixa lat\u00eancia XeLL (Insert abre o menu). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, baixado sob demanda, qualquer placa.\nLiga o FSR se o upscaler for Game. Desliga o Anti-Lag 2.
help.AntiLag|AMD Radeon Anti-Lag 2: menos atraso entre o seu comando e a imagem.\nS\u00f3 placas AMD com driver de 2024 ou mais novo (RX 6000 em diante). Funciona com Frame generation Off ou FSR 2x (para 60 est\u00e1veis: frame rate '30 game, 60 shown' com Frame generation FSR 2x); n\u00e3o funciona com XeSS, ANR nem com a gera\u00e7\u00e3o de quadros do OptiScaler.
help.CrashFix|Corre\u00e7\u00e3o para placas AMD que fecham com 'device removed' alguns segundos depois de entrar no mundo (principalmente RX 6000; tamb\u00e9m ajudou uma RX 9000 na loja de armas).\nAuto: ligada nas RX 6000. On: em toda placa AMD: escolha se o jogo fecha na loja de armas, ao mergulhar ou no estande de tiro (pode fazer sombras piscarem na RX 9000). A primeira inicializa\u00e7\u00e3o ap\u00f3s a troca refaz os shaders. Off: s\u00f3 se der problema. Sem efeito em NVIDIA ou Intel.
help.CompileThreads|Quantas threads da CPU constroem os shaders (na primeira inicializa\u00e7\u00e3o e durante o jogo). Auto: 3/4 da CPU (metade em CPUs pequenas com Low end). Max: toda (primeira inicializa\u00e7\u00e3o mais r\u00e1pida). Fewer: metade. Few: um quarto.\nSe o jogo fecha enquanto os shaders s\u00e3o constru\u00eddos (amdxc64 no log): tente Fewer.
help.Coop|Cooperativo para dois jogadores, experimental. On: no jogo, F6 abre o menu co-op: um jogador hospeda e o outro entra com o endere\u00e7o do anfitri\u00e3o (mesma rede, ou uma VPN como Hamachi ou ZeroTier; porta UDP 7790 aberta no anfitri\u00e3o).\nOs dois jogadores precisam desta mesma vers\u00e3o. Os pain\u00e9is aparecem sobre o jogo em Borderless ou Windowed, n\u00e3o em Fullscreen. As miss\u00f5es ainda n\u00e3o s\u00e3o sincronizadas.
help.DepthOfField|A profundidade de campo do jogo (o fundo ou o primeiro plano ficam desfocados ao redor do que est\u00e1 em foco, ao mirar, em cenas e na c\u00e2mera do celular). Desligada por padr\u00e3o: tudo n\u00edtido. Mudar isso refaz alguns shaders uma vez (segundos).
help.Window|Borderless: preenche a tela sem trocar o modo de v\u00eddeo (melhor com Alt+Tab). Fullscreen: assume a tela. Windowed: uma janela normal.\nBorderless (No Signal fix): s\u00f3 para monitores de 240Hz+ que ficam pretos ('No Signal') no jogo: mant\u00e9m o Windows compondo a imagem (um pouco menos fluido).
help.Controls|Auto: mouse e teclado com mira 1:1 at\u00e9 usar um controle. Mouse and keyboard: sempre. Controller only: mouse e teclado desligados.\nF10 > Controls reatribui as teclas no jogo.
help.Overlay|Mostra o painel de desempenho F9 desde o in\u00edcio (FPS, upscaler, gera\u00e7\u00e3o de quadros, RT, Anti-Lag, mem\u00f3ria). O F9 liga e desliga no jogo de qualquer forma.
help.Compile|Um shader encontrado pela primeira vez durante o jogo.\nSmooth (padr\u00e3o): sem esperas; coisas podem aparecer tarde e um efeito raro e \u00fanico (rosto, cabelo) pode ficar errado at\u00e9 se repetir.\nComplete: o jogo espera por ele: nada falta, mas engasga at\u00e9 compilar todos os shaders (antes, Ferramentas > Compilar shaders).
help.Theme|As cores deste launcher e do menu F10 e do painel F9 do jogo.\nPurple: noite neon com silhuetas de palmeiras. Red: preto e vermelho com uma trama de carbono discreta. Midnight: azul-ard\u00f3sia e ciano el\u00e9trico com grade de micropontos. Santos: grafite e verde-esmeralda com silhuetas do horizonte de Los Santos nas laterais. Gold: obsidiana e dourado de luxo com padr\u00e3o dourado discreto. Synth: ameixa da meia-noite e rosa neon com linhas de grade retr\u00f4. Slate: cinza de est\u00fadio neutro e limpo com detalhes prateados frios, sem padr\u00e3o. Red, Santos e Gold d\u00e3o aos menus do jogo o visual escuro (JAXE_THEME red); os demais mant\u00eam as cores do jogo. O launcher muda de cor na hora, sem reiniciar.
help.AutoHideHelp|Off (padr\u00e3o): mant\u00e9m a barra de ajuda inferior vis\u00edvel nas abas de ajustes. On: oculta a barra at\u00e9 o mouse passar diretamente sobre uma op\u00e7\u00e3o.
help.Language|O idioma dos textos do pr\u00f3prio launcher: abas, t\u00edtulos, r\u00f3tulos, ajuda e bot\u00f5es. Muda na hora, sem reiniciar. Textos ainda sem tradu\u00e7\u00e3o continuam em ingl\u00eas.
help.ModMenu|Menu de mods VISE e extensor de scripts (de terceiros, MIT; baixado uma vez). F5 abre. Inclui 3 mods Luau em bin\\scripts (Autosave a cada 5 min, conquistas EarnedIt, Nap Mod em bancos/cadeiras; Ferramentas > Abrir scripts VISE). S\u00f3 single player offline.\nOff: n\u00e3o carrega de jeito nenhum.
help.Ultrawide|Renderiza em tamanho ultrawide com o campo de vis\u00e3o e a HUD corretos (um mod gratuito da comunidade, baixado uma vez do autor).\nAuto: o tamanho deste monitor (s\u00f3 se for mais largo que 16:9). Off: 16:9 com barras pretas nas laterais. Mais pesado que 16:9: combine com FSR ou XeSS.\nPode quebrar o mapa de pausa; deixe em Off se algo parecer errado.
help.D_texture_detail|Nitidez das texturas. Menos economiza mem\u00f3ria de v\u00eddeo (placas de 8 GB: 1 n\u00edvel abaixo).
help.D_texture_streaming_quality|Com que rapidez e quantidade o jogo carrega texturas. Mais exige mais mem\u00f3ria de v\u00eddeo e velocidade de disco.
help.D_lod_scale|A que dist\u00e2ncia pr\u00e9dios e objetos mant\u00eam o detalhe total. Menos \u00e9 mais r\u00e1pido (0.5 = +2 a 3 FPS).
help.D_grass_lod|A que dist\u00e2ncia grama e plantas s\u00e3o desenhadas. Menos \u00e9 mais r\u00e1pido.
help.D_small_cull_threshold|Com n\u00fameros maiores, objetos pequenos e distantes s\u00e3o omitidos mais cedo (mais r\u00e1pido, mais pop-in). 0: todos desenhados.
help.D_directional_shadow_quality|Detalhe das sombras do sol. Grande custo de GPU no ultra.
help.D_reflection_quality|Detalhe dos reflexos (\u00e1gua, vidro, carros).
help.D_global_illumination_quality|Qualidade da luz rebatida. Low \u00e9 mais r\u00e1pido, mas pisca; medium (o do pr\u00f3prio Low end) n\u00e3o. Ultra n\u00e3o \u00e9 oferecido: enche os reflexos de pontos coloridos.
help.D_volumetrics_quality|N\u00e9voa, nuvens e feixes de luz. Grande custo de GPU em high e ultra.
help.D_particle_quality|Fuma\u00e7a, fa\u00edscas e explos\u00f5es.
help.D_hair_gpu_memory_budget|Detalhe do cabelo e sua mem\u00f3ria de v\u00eddeo.
help.D_rt_directional_shadows|Sombras do sol com ray tracing (s\u00f3 Series X).
help.D_rt_dynamic_shadows|Sombras com ray tracing de coisas em movimento (s\u00f3 Series X). Off \u00e9 mais r\u00e1pido.
help.D_motion_blur|O desfoque de movimento do jogo. Desligado por padr\u00e3o em todo PC (Profile = off); on o traz de volta.
help.Vignette|As bordas escurecidas da tela. Desligada por padr\u00e3o em todo PC; On traz a do pr\u00f3prio jogo de volta.
help.D_upscaler_sharpening|Nitidez ap\u00f3s FSR ou XeSS. Arraste o controle em passos de 10%: 0% \u00e9 desligado, 100% o mais forte. Profile: o do pr\u00f3prio perfil.
help.RayTracing|A ilumina\u00e7\u00e3o, os reflexos e as sombras com ray tracing do jogo. N\u00e3o \u00e9 uma escolha do launcher: sem ele a ilumina\u00e7\u00e3o fica preta.\nOn: o do pr\u00f3prio jogo. Off: roda o perfil Series S, o modo do jogo sem ray tracing (o mais r\u00e1pido, um pouco menos de detalhe).\nProfile: On com High end (Series X), Off com Low end (Series S).
help.CrashData|S\u00f3 quando o jogo fecha ('device removed'): o driver guarda o que a placa fazia, assim o log nomeia o shader que falhou. Um pouco mais lento. Ligue, jogue at\u00e9 fechar e depois Ferramentas > Salvar logs e envie o zip.
help.Hdr|Imagem HDR10 em monitor HDR. Ative o HDR no Windows antes (Configura\u00e7\u00f5es > Sistema > V\u00eddeo > Usar HDR); sem isso a imagem continua SDR.\nMenus e HUD a 200 nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). A gera\u00e7\u00e3o de quadros funciona com ele.
help.FirstPerson|Come\u00e7a em vis\u00e3o em primeira pessoa (a c\u00e2mera nos olhos do personagem). V (c\u00e2mera: perto, longe, primeira pessoa) ou o menu F10 trocam no jogo.
help.Prompts|Quais \u00edcones de bot\u00e3o o jogo mostra. Auto: s\u00edmbolos de PlayStation com um DualSense/DualShock conectado, teclas com Mouse and keyboard, sen\u00e3o Xbox. Vale na pr\u00f3xima inicializa\u00e7\u00e3o.
help.Intro|Skip: direto para o jogo, sem os v\u00eddeos de abertura. Play: mostra os v\u00eddeos.
help.Ultimate|On: o jogo recebe o conte\u00fado da edi\u00e7\u00e3o Ultimate (o upgrade Ultimate e seu pacote adicional; saves feitos com eles precisam deles). Off: s\u00f3 a edi\u00e7\u00e3o padr\u00e3o.
help.StreamBudget|Quanta mem\u00f3ria da placa o jogo usa para carregar texturas e pr\u00e9dios. Auto: em placas de 10 GB+, \u00e9 gerenciada durante o jogo com 2 GB de folga sobre o tamanho r\u00e1pido (3600 MB Series X, 2000 MB Series S); em placas abaixo de 10 GB (ex.: 8 GB), mant\u00e9m um pool fixo (2000 MB Series S / Low end, ou at\u00e9 um ter\u00e7o da placa no Series X). Escolha um passo de 100 MB (1600-6000 MB) para ajustar \u00e0 m\u00e3o. Ch\u00e3o ou paredes borrados ou atrasados: escolha maior. FPS caindo pela metade ap\u00f3s alguns minutos: escolha menor.
help.Mods|On: todo mod .dll e .asi da pasta mods (Ferramentas > Abrir pasta de mods) \u00e9 carregado quando o jogo inicia, assim os mods s\u00e3o compartilhados sem uma build pr\u00f3pria. Off: nenhum \u00e9 carregado (para testar se um mod causa problema).
help.D_exposure|Brilho da imagem final em passos (EV): abaixo de 0 mais escuro, acima de 0 mais claro. Arraste o controle em passos de 0.25 EV (-1.00 a +1.00). Profile: o do pr\u00f3prio perfil. Tamb\u00e9m ao vivo no jogo (F10 > Picture).
help.Extra|Para testes: pares CHAVE=valor separados por ';' (s\u00f3 nomes JAXE_), aplicados por \u00faltimo sobre tudo acima. Deixe vazio, a menos que digam o que colocar. Ao digitar um nome JAXE_, aparecem sugest\u00f5es; o bot\u00e3o Vari\u00e1veis lista todas.
tool.Compile Shaders|Compilar shaders
tooldesc.Compile Shaders|Compila agora todos os shaders que o jogo j\u00e1 encontrou, usando todos os n\u00facleos da CPU, numa janela com progresso (a primeira vez leva de 10 a 30 minutos). Depois o jogo inicia sem compilar.
tool.Save Logs|Salvar logs
tooldesc.Save Logs|Re\u00fane os logs e ajustes mais recentes num zip na sua \u00e1rea de trabalho, para um relat\u00f3rio de bug.
tool.Reset Game Settings|Redefinir ajustes do jogo
tooldesc.Reset Game Settings|Volta os ajustes do jogo (F10) ao padr\u00e3o. As escolhas do launcher continuam.
tool.Fix Shaders|Corrigir shaders
tooldesc.Fix Shaders|Move o cache de shaders para o lado quando a imagem parece quebrada ou o jogo fecha ao carregar. A pr\u00f3xima inicializa\u00e7\u00e3o compila tudo de novo.
tool.Shader Cache Folder|Pasta do cache
tooldesc.Shader Cache Folder|Onde os shaders compilados ficam guardados (v\u00e1rios GB). Padr\u00e3o: %LOCALAPPDATA%\\jaxe\\cache no C:. Escolha uma pasta em outra unidade para mover o cache para l\u00e1; ele \u00e9 movido, nada \u00e9 compilado de novo.
tool.Import Save Folder|Importar pasta de save
tooldesc.Import Save Folder|Escolha uma pasta (sem compactar) com o seu save: as pastas SARC0000~... ou uma pasta acima delas (serve a pasta de dados de uma instala\u00e7\u00e3o antiga inteira). Antes \u00e9 feito um backup do seu save atual.
tool.Import Save|Importar save
tooldesc.Import Save|Escolha um zip com o seu save (as pastas SARC0000~..., em qualquer profundidade), ou o jaxe.exe de outra instala\u00e7\u00e3o para copiar o save dela. Antes \u00e9 feito um backup do seu save atual.
tool.Reset All Settings|Redefinir tudo
tooldesc.Reset All Settings|Todos os ajustes do launcher voltam ao padr\u00e3o (a pasta do jogo, a do cache e o tema continuam). No jogo, F10 > Controls > Reset tamb\u00e9m restaura os ajustes do pr\u00f3prio jogo.
tool.Load Save Preset|Carregar save pronto
tooldesc.Load Save Preset|Comece de um dos saves que v\u00eam com o jaxe (saves\\presets): dois saves do in\u00edcio da hist\u00f3ria, um com 70% ou um com 100%. Antes \u00e9 feito um backup do seu save atual.
tool.Open Mods Folder|Abrir pasta de mods
tooldesc.Open Mods Folder|Mods: coloque aqui o .dll ou .asi de um mod; ele carrega na pr\u00f3xima vez que o jogo iniciar (Sistema > Mods desliga todos). Compartilhe mods como esses arquivos.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames \u00e9 a gera\u00e7\u00e3o de quadros do pr\u00f3prio driver de v\u00eddeo: s\u00f3 o AMD Software (Adrenalin) a liga (Gaming > Graphics > AMD Fluid Motion Frames). Isto abre o AMD Software. Deixe Frame generation em Off aqui enquanto ela estiver ligada (dois geradores ao mesmo tempo borram).
tool.Open Logs|Abrir logs
tooldesc.Open Logs|Cada execu\u00e7\u00e3o grava um log e os ajustes exatos que usou. Anexe-os ao relatar um problema.
tool.Get XeSS|Baixar XeSS
tooldesc.Get XeSS|Baixa e instala o Intel XeSS (upscaler e gera\u00e7\u00e3o de quadros) da vers\u00e3o oficial da Intel, cerca de 60 MB. Tamb\u00e9m acontece sozinho na primeira vez que o XeSS \u00e9 escolhido.
tool.Get ANR FG|Baixar ANR FG
tooldesc.Get ANR FG|Baixa e instala o Apex Neural Rendering FG (V.B20) da vers\u00e3o do GitHub em bin\\OptiScaler\\custom. Tamb\u00e9m acontece sozinho na primeira vez que o ANR \u00e9 escolhido.
tool.Open VISE Scripts Folder|Abrir scripts VISE
tooldesc.Open VISE Scripts Folder|Mods Luau do VISE (.luau): coloque-os aqui; eles carregam com o menu de mods ligado (Sistema > Menu de mods).
tool.Export Settings|Exportar ajustes
tooldesc.Export Settings|Salva todos os ajustes do launcher num arquivo (para guardar, levar para outro PC ou compartilhar). A pasta do jogo fica de fora; a pasta do cache de shaders tamb\u00e9m.
tool.Import Settings|Importar ajustes
tooldesc.Import Settings|Carrega os ajustes do launcher de um arquivo exportado. A sua pasta do jogo, a do cache de shaders e as vari\u00e1veis avan\u00e7adas continuam como est\u00e3o.
tool.Check Updates|Buscar atualiza\u00e7\u00f5es
tooldesc.Check Updates|Procura uma vers\u00e3o mais nova. Seus ajustes, saves, cache de shaders e logs continuam. Nota: atualizar sobrescreve o jaxe.ps1 com o launcher original, ent\u00e3o fa\u00e7a backup ou reinstale o jaxe+ depois.
msg.resetTab|Voltar todos os ajustes desta aba ao padr\u00e3o?
msg.resetAll|Voltar todos os ajustes do launcher ao padr\u00e3o? (A pasta do jogo, a do cache e o tema continuam.)
msg.resetAllDone|Todos os ajustes do launcher voltaram ao padr\u00e3o.
msg.slotSaved|Escolhas atuais salvas no Slot {0}.
msg.slotLoaded|Slot {0} carregado.
msg.slotEmpty|O Slot {0} est\u00e1 vazio. Configure tudo do seu jeito e clique antes em Salvar Slot {0}.
msg.slotFail|N\u00e3o foi poss\u00edvel salvar o slot: {0}
ui.close|Fechar
ctl.title|Controles - teclado, mouse e atalhos
ctl.note|Layout padr\u00e3o (v2026.12.09.2) para o layout de controle 1/3. Reatribua ao vivo no jogo com F10 -> Controls (F10 -> Controls -> Reset restaura o padr\u00e3o) ou edite bin\\bindings.ini (teclas separadas por v\u00edrgula).
ctl.open|Abrir bindings.ini
ctl.noBindings|O bindings.ini ainda n\u00e3o foi criado. Ele aparece na pasta bin quando voc\u00ea muda uma tecla no jogo (F10 > Controls) ou depois da primeira inicializa\u00e7\u00e3o do jogo com esta vers\u00e3o.
sw.title|Vari\u00e1veis - refer\u00eancia JAXE_
sw.note|Vari\u00e1veis avan\u00e7adas s\u00e3o pares CHAVE=valor separados por ';' (s\u00f3 nomes JAXE_), aplicados por \u00faltimo sobre tudo o mais. Stock = o que o launcher define com cada op\u00e7\u00e3o no padr\u00e3o; Active = o que a pr\u00f3xima inicializa\u00e7\u00e3o vai definir com as suas escolhas (um valor diferente aparece na cor de destaque). Escolha uma linha, edite o valor e clique em Inserir vari\u00e1vel.
sw.colName|Nome
sw.colStock|Padr\u00e3o
sw.colActive|Valor ativo
sw.colDesc|O que faz / Impacto no desempenho
sw.pick|Escolha uma vari\u00e1vel acima para ver o que ela faz.
sw.value|Valor
sw.insert|Inserir vari\u00e1vel
sw.status|D\u00ea um duplo clique numa linha, ou clique em Inserir vari\u00e1vel, para adicion\u00e1-la \u00e0s Vari\u00e1veis avan\u00e7adas.
sw.pickFirst|Escolha primeiro uma vari\u00e1vel da lista.
sw.semi|Um valor n\u00e3o pode conter ponto e v\u00edrgula.
sw.added|{0}={1} adicionado \u00e0s Vari\u00e1veis avan\u00e7adas.
sw.hwYes|As vari\u00e1veis na cor de destaque se aplicam ao seu hardware: {0} ({1}, {2}).
sw.hwNo|Nenhuma vari\u00e1vel espec\u00edfica de GPU se aplica ao seu hardware: {0} ({1}, {2}).
sw.vramUnknown|VRAM desconhecida
sw.genUnknown|gera\u00e7\u00e3o desconhecida
g.On foot|A p\u00e9
g.In a vehicle|Em ve\u00edculo
g.Everywhere|Em qualquer lugar
g.jaxe keys|Teclas do jaxe
g.Launcher hotkeys|Atalhos do launcher
g.W A S D / Mouse|W A S D / Mouse
g.Left / Right Mouse|Mouse esq. / dir.
g.Tab (hold)|Tab (segurar)
g.C / Middle Mouse|C / Bot\u00e3o do meio
g.Caps Lock / Mouse 4|Caps Lock / Mouse 4
g.Aircraft|Aeronaves
g.Alt (hold)|Alt (segurar)
g.Move / Look|Mover / Olhar
g.Shoot / Aim|Atirar / Mirar
g.Sprint|Correr
g.Jump / Climb|Pular / Escalar
g.Crouch / Stealth|Agachar / Furtivo
g.Reload / Melee|Recarregar / Corpo a corpo
g.Cover|Abrigo
g.Interact / Talk|Interagir / Falar
g.Enter vehicle|Entrar no ve\u00edculo
g.Weapon wheel|Roda de armas
g.Look behind|Olhar para tr\u00e1s
g.Focus / Special (LS + RS)|Foco / Especial (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|C\u00e2mera: Perto -> Longe -> Primeira pessoa -> Perto
g.Gas / Brake-Reverse / Steer|Acelerar / Frear-R\u00e9 / Ester\u00e7ar
g.Handbrake|Freio de m\u00e3o
g.Leave vehicle|Sair do ve\u00edculo
g.Horn|Buzina
g.Radio (Left Arrow or 3 too)|R\u00e1dio (tamb\u00e9m Seta esquerda ou 3)
g.Vehicle weapons (bumpers)|Armas do ve\u00edculo (bumpers)
g.Lean forward / back|Inclinar para frente / tr\u00e1s
g.B button (vehicle action)|Bot\u00e3o B (a\u00e7\u00e3o do ve\u00edculo)
g.W A S D stick, Shift throttle, Ctrl brake|Direcional com W A S D, Shift acelera, Ctrl freia
g.Pause menu / Map|Menu de pausa / Mapa
g.Phone|Celular
g.D-pad down|Direcional para baixo
g.D-pad right|Direcional para a direita
g.Accept / Back|Aceitar / Voltar
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|O mouse move o anal\u00f3gico direito (arrombar, roubar carros, pescar)
g.Right stick by keys|Anal\u00f3gico direito pelas teclas
g.In-game settings and key rebinding|Ajustes do jogo e reatribui\u00e7\u00e3o de teclas
g.Performance panel (Full -> FPS only -> Off)|Painel de desempenho (Completo -> S\u00f3 FPS -> Off)
g.Copy the current frame (panel included) to the clipboard|Copia o quadro atual (com o painel) para a \u00e1rea de transfer\u00eancia
g.First-person toggle (also the mod menu when enabled)|Alterna a primeira pessoa (tamb\u00e9m o menu de mods, se ativado)
g.Mouse capture toggle|Alterna a captura do mouse
g.Co-op menu (when enabled)|Menu co-op (se ativado)
g.Fullscreen / Window|Tela cheia / Janela
g.Switch tabs|Trocar de aba
g.Cycle tabs|Percorrer abas
g.Launch (PLAY - F5)|Iniciar (JOGAR - F5)
g.Clear search / Close|Limpar busca / Fechar
sw.JAXE_FRAME_RATE|Limite de FPS. 0 = sem limite; 30 roda o jogo nos seus pr\u00f3prios 30 para que a gera\u00e7\u00e3o de quadros mostre 60. Limites altos custam tempo de GPU.
sw.JAXE_RESOLUTION|Tamanho em que a imagem e a HUD s\u00e3o desenhadas (LarguraxAltura). Sem definir = o tamanho do pr\u00f3prio jogo (4K no Series X). Menos \u00e9 mais r\u00e1pido.
sw.JAXE_UPSCALER|O nosso upscaler: fsr, xess ou off. A gera\u00e7\u00e3o de quadros exige fsr ou xess.
sw.JAXE_UPSCALER_SCALE|Escala de render: 1.0 nativo, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. Menos = mais r\u00e1pido, mais suave.
sw.JAXE_FSR_VERSION|For\u00e7a a vers\u00e3o do FSR (upscaler e gera\u00e7\u00e3o de quadros). Sem definir = a mais nova que o driver oferecer.
sw.JAXE_FRAME_GENERATION|Multiplicador da gera\u00e7\u00e3o de quadros, usado com JAXE_FRAME_GENERATOR. Movimento mais fluido, n\u00e3o mais velocidade de jogo; use a partir de uns 40 FPS reais.
sw.JAXE_FRAME_GENERATOR|Qual gerador de quadros: fsr ou dlss (o Apex ANR FG passa pelo dlss).
sw.JAXE_FSR_FG_VERSION|Vers\u00e3o da gera\u00e7\u00e3o de quadros FSR; 3.1 \u00e9 usada em placas que n\u00e3o s\u00e3o da s\u00e9rie RX 9000.
sw.JAXE_XESS_FG|Quantidade de quadros da gera\u00e7\u00e3o XeSS (2, 3 ou 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: menos atraso de entrada. Funciona com a gera\u00e7\u00e3o de quadros FSR 2x ou sem ela; n\u00e3o com a do XeSS nem a do OptiScaler.
sw.JAXE_REFLEX|Chave do Reflex. O launcher a deixa em off no Apex ANR FG (pelo OptiScaler ela segurava cada quadro por uns 200 ms).
sw.JAXE_EVEN_PACING|Inicia os quadros de forma uniforme com a gera\u00e7\u00e3o de quadros, para que um quadro iniciado antes para se atualizar n\u00e3o apare\u00e7a como engasgo.
sw.JAXE_DISPLAY_MODE|Modo de janela: borderless, fullscreen ou windowed.
sw.JAXE_BORDERLESS|1 for\u00e7a borderless sobre o ajuste do pr\u00f3prio jogo; 0 para Windowed. Alt+Enter ainda alterna no jogo.
sw.JAXE_BORDERLESS_SHORT|Janela 1 px mais baixa (a corre\u00e7\u00e3o do No Signal para monitores DSC de 240Hz+). Um pouco menos fluido; a barra de tarefas pode aparecer.
sw.JAXE_NO_TEARING|Modo sem tearing usado com a corre\u00e7\u00e3o do No Signal: mant\u00e9m o Windows compondo a tela.
sw.JAXE_CONTROLS|Entrada: auto, mnk (mouse e teclado) ou pad (controle).
sw.JAXE_MNK|0 desliga o mouse e teclado nativos (s\u00f3 controle).
sw.JAXE_PROMPTS|\u00cdcones de bot\u00e3o: keys, playstation ou xbox.
sw.JAXE_FIRST_PERSON|Liga a vis\u00e3o em primeira pessoa (F7 alterna no jogo).
sw.JAXE_HDR|Sa\u00edda HDR10. Exige o HDR do Windows ligado para o monitor; sen\u00e3o a imagem continua SDR.
sw.JAXE_HDR_PAPER_WHITE|Brilho dos menus e da HUD SDR em nits enquanto o HDR est\u00e1 ligado.
sw.JAXE_STREAM_AUTO|O jogo gerencia o pool de mem\u00f3ria de streaming conforme a mem\u00f3ria da placa, baixando at\u00e9 JAXE_STREAM_FLOOR_MB s\u00f3 enquanto a placa enche.
sw.JAXE_STREAM_FLOOR_MB|M\u00ednimo desse pool autom\u00e1tico (3600 Series X, 2000 Series S). Baixo demais deixa o ch\u00e3o e as \u00e1rvores faltando.
sw.JAXE_CARD_BUDGET_MB|Teste: roda o jogo como se o or\u00e7amento de mem\u00f3ria da placa fosse estes MB (o de uma placa de 8 GB \u00e9 de uns 7000).
sw.JAXE_SHADER_OPT|Op\u00e7\u00f5es de tradu\u00e7\u00e3o de shaders mais r\u00e1pida (16 bits nativo, multiplica\u00e7\u00e3o simples, min/max exatos e arredondamento de half). Uma mudan\u00e7a pode refazer os shaders uma vez.
sw.JAXE_FEED_DIRECT|Heap gr\u00e1fico alimentado direto da mem\u00f3ria do t\u00edtulo: cerca de +17 % de FPS numa RX 9070 XT.
sw.JAXE_PIPELINE_SMOOTH|Compila\u00e7\u00f5es de shaders suaves durante o jogo (Compile: Smooth): pipelines vistos pela primeira vez travam menos o quadro.
sw.JAXE_PRELOAD_THREADS|Threads de constru\u00e7\u00e3o de shaders: low, medium ou max. Menos ajuda quando uma compila\u00e7\u00e3o fecha (amdxc64) ou CPU e RAM est\u00e3o apertadas.
sw.JAXE_LOAD_RESET|0 desliga o rein\u00edcio autom\u00e1tico de quadros ap\u00f3s carregamentos (o launcher o liga em placas abaixo de 12 GB).
sw.JAXE_HEAP_FIRST_LANE|Corre\u00e7\u00e3o de falhas na AMD, parte 1: os \u00edndices do heap de descritores s\u00e3o lidos como um \u00fanico valor por wave. 0 for\u00e7a o off.
sw.JAXE_MESH_COUNTS|Corre\u00e7\u00e3o de falhas na AMD, parte 2: os programas de malha declaram as contagens que realmente escrevem.
sw.JAXE_OWNED_SLAB|Desativa colocar c\u00f3pias pertencentes \u00e0 GPU em heaps compartilhados, para evitar travamentos da GPU ao carregar o mundo em placas AMD RX 7000 (RDNA 3).
sw.JAXE_D3D12_DRED|Dados de falhas: registra detalhes das falhas da GPU. Custa FPS (cerca de 13 % medido em outro lugar); use s\u00f3 para capturar uma falha.
sw.JAXE_PERF_OVERLAY|Painel de desempenho F9 ligado ao iniciar.
sw.JAXE_NO_MODS|1 n\u00e3o carrega nenhum mod da pasta mods.
sw.JAXE_OWNED_ADDONS|0 = edi\u00e7\u00e3o Standard: sem conte\u00fado do upgrade Ultimate nem do pacote adicional.
sw.JAXE_COOP|Cooperativo para dois jogadores (experimental) carregado e em espera; hospede ou entre com F6, LAN ou VPN.
sw.JAXE_VIGNETTE|Traz de volta as bordas escurecidas da tela do jogo (desligadas por padr\u00e3o).
sw.JAXE_DOF|Mant\u00e9m a profundidade de campo do t\u00edtulo (desligada por padr\u00e3o); alguns programas s\u00e3o traduzidos de novo uma vez.
sw.JAXE_THEME|Visual escuro para os overlays F9 / F10 do jogo (definido pelos temas Red, Santos e Gold).
log.mods|EDI\u00c7\u00c3O DE LAUNCHER PERSONALIZADO (EM RELA\u00c7\u00c3O AO JAXE ORIGINAL)\n------------------------------------------------------------\n\n1. Temas e cores\n   - Sete temas em Sistema > Tema: Purple (destaque dourado-laranja de p\u00f4r do sol com silhuetas de palmeiras embaixo \u00e0 direita), Red (carmesim com uma trama de carbono sutil), Midnight (azul-ard\u00f3sia e ciano el\u00e9trico com grade de micropontos), Santos (grafite e verde-esmeralda com silhuetas do horizonte de Los Santos nas laterais), Gold (obsidiana e dourado de luxo com padr\u00e3o de marca d'\u00e1gua em mosaico), Synth (ameixa outrun e rosa-magenta neon com linhas de grade retr\u00f4) e Slate (cinza de est\u00fadio neutro e limpo com detalhes prateados frios).\n   - A troca instant\u00e2nea repinta a janela inteira, os controles deslizantes, os cart\u00f5es, os fundos, a barra de destaque superior e a barra de t\u00edtulo do Windows 11 num \u00fanico quadro, sem reiniciar.\n   - Red, Santos e Gold sincronizam os overlays F9/F10 do jogo no modo escuro (JAXE_THEME=red), e todos os temas exportam JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).\n   - Escala da interface em Sistema: Auto ou 75%-150% dimensiona fontes, altura das linhas, barra lateral, cart\u00f5es e bot\u00f5es para telas de 1080p, 1440p ou 4K. A barra de ajuda com oculta\u00e7\u00e3o autom\u00e1tica (opcional, desativada por padr\u00e3o) s\u00f3 aparece enquanto o ponteiro est\u00e1 sobre uma configura\u00e7\u00e3o.\n   - Indicadores de qualidade m\u00e1xima: o cart\u00e3o de perfil \u2605 Ultra - Maxed PC em Jogar e marcas \u2605 nas op\u00e7\u00f5es de qualidade m\u00e1xima de Gr\u00e1ficos e Detalhe.\n   - T\u00edtulo e logotipo lateral jaxe+ na cor de destaque do tema, e barras de rolagem escuras personalizadas em todas as p\u00e1ginas, que acompanham o tema.\n   - Vari\u00e1veis com reconhecimento de GPU: o guia de Vari\u00e1veis destaca as vari\u00e1veis JAXE_ que importam para a sua GPU detectada.\n   - Copiar info in\u00edcio em Ferramentas copia para a \u00e1rea de transfer\u00eancia sua GPU/VRAM detectada, perfil ativo, resolu\u00e7\u00e3o, upscaler e vari\u00e1veis JAXE_ para diagn\u00f3stico.\n   - Onze idiomas em Sistema > Idioma, com nomes bil\u00edngues como Espa\u00f1ol (Spanish): English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. A escolha traduz todo o launcher na hora, sem reiniciar.\n\n2. Layout adapt\u00e1vel, escala e mem\u00f3ria da janela\n   - As p\u00e1ginas se centralizam na horizontal at\u00e9 uma largura m\u00e1xima de 1000 px; as fontes crescem at\u00e9 1.20x e os controles se alargam de 420 para 540 px conforme a janela aumenta.\n   - A barra inferior (92 -> 62 px) e o bot\u00e3o JOGAR - F5 (56 -> 40 px) afinam gradualmente ao maximizar para ganhar altura, enquanto o painel de ajuda cresce dinamicamente (at\u00e9 260 px) para que descri\u00e7\u00f5es longas nunca sejam cortadas.\n   - Janela com buffer duplo e atualiza\u00e7\u00e3o do layout ao soltar o redimensionamento para um arraste suave, al\u00e9m da persist\u00eancia em winpos.json do tamanho, da posi\u00e7\u00e3o e do estado maximizado.\n\n3. Busca global entre abas\n   - Caixa de busca na barra lateral (Ctrl+F) com preenchimento autom\u00e1tico que sugere nomes de ajustes e filtra Gr\u00e1ficos, Detalhe e Sistema ao mesmo tempo numa vis\u00e3o unificada de resultados, com as etiquetas [Gr\u00e1ficos], [Detalhe] e [Sistema] e controles ao vivo.\n   - Esvaziar a caixa, clicar no x ou pressionar Esc sai da busca e restaura a sua aba anterior.\n\n4. Controles deslizantes personalizados e escalas de upscaler restauradas\n   - Controles deslizantes no tema em Detalhe para Nitidez (0% Off a 100% em passos de 10%) e Exposi\u00e7\u00e3o (-1.00 a +1.00 EV em passos de 0.25), cada um com um bot\u00e3o de altern\u00e2ncia Profile.\n   - Ultra Quality (0.77x) e Ultra Performance (0.33x) restaurados na qualidade do upscale e na escala ao iniciar, al\u00e9m de dicas ampliadas com as propor\u00e7\u00f5es do FSR/upscaler.\n\n5. Rastreamento de ajustes modificados e redefini\u00e7\u00e3o por aba\n   - Ajustes alterados mostram um ponto de destaque e um r\u00f3tulo colorido, com contadores ao vivo de modificados nas abas Gr\u00e1ficos, Detalhe e Sistema, al\u00e9m de um selo [n ajustes personalizados] na barra de in\u00edcio.\n   - Os bot\u00f5es Redefinir no canto superior direito voltam ao padr\u00e3o apenas os ajustes daquela aba, ap\u00f3s uma confirma\u00e7\u00e3o.\n\n6. Melhorias da aba Jogar, slots de perfil personalizados e backups autom\u00e1ticos\n   - Cart\u00f5es de perfil ampliados \u2605 Ultra - PC no m\u00e1ximo, Alto desempenho - Series X e Baixo desempenho - Series S, tamanho do cache de shaders ao vivo (GB) e contador de mods ativos no cart\u00e3o de hardware, e bot\u00f5es de abertura r\u00e1pida da pasta do jogo e de Saves/Dados.\n   - Dois slots de perfil personalizados persistentes (Slot 1 e Slot 2, salvos em profiles.json) para trocar de configura\u00e7\u00e3o completa com um clique.\n   - Backups autom\u00e1ticos rotativos dos saves (data\\<title id>\\auto-backups\\, mantendo as 3 c\u00f3pias mais recentes) antes de cada inicializa\u00e7\u00e3o.\n\n7. Atalhos de teclado, refer\u00eancias de ? Controles e Vari\u00e1veis\n   - Bot\u00e3o JOGAR - F5 para iniciar; 1-6 (ou 1-6 do teclado num\u00e9rico) pulam para as abas; Ctrl+Tab percorre as abas; F5 ou Ctrl+Enter iniciam; Esc sai das caixas de texto ou limpa a busca.\n   - O bot\u00e3o ? Controles em Sistema abre um guia no tema de teclado, mouse, teclas do jaxe e atalhos do launcher (v2026.12.09.2), com um bot\u00e3o de um clique para abrir o bindings.ini.\n   - O bot\u00e3o de engrenagem Vari\u00e1veis em Sistema lista cada vari\u00e1vel JAXE_ que o launcher conhece com o seu valor padr\u00e3o, o seu valor para a pr\u00f3xima inicializa\u00e7\u00e3o e o que ela faz; Inserir vari\u00e1vel a adiciona \u00e0s Vari\u00e1veis avan\u00e7adas. A caixa de Vari\u00e1veis avan\u00e7adas tamb\u00e9m sugere nomes de vari\u00e1veis na primeira entrada.\n\n8. Changelog em duas vis\u00f5es e melhorias em Ferramentas\n   - Alterna entre as notas de Launcher Mods e de Official Release (locais ou obtidas do reposit\u00f3rio do projeto, com alternativa offline).\n   - Bot\u00f5es de Ferramentas mais largos (176 x 42) para que r\u00f3tulos longos nunca sejam cortados, al\u00e9m de um preenchimento inferior completo para que a rolagem fique livre da barra de in\u00edcio.
tool.Copy Launch Info|Copiar info in\u00edcio
tooldesc.Copy Launch Info|Copia para a \u00e1rea de transfer\u00eancia sua GPU/VRAM detectada, o perfil ativo, a resolu\u00e7\u00e3o, o upscaler e as vari\u00e1veis JAXE_* para diagn\u00f3stico de problemas.
msg.launchInfoCopied|Informa\u00e7\u00f5es de in\u00edcio copiadas para a \u00e1rea de transfer\u00eancia!
'@
foreach ($ptLn in ($ptData -split "`r?`n")) { if ($ptLn -match '^([^|]+)\|(.*)$') { $i18n[$LangPt][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Chinese Part 1 (core UI): Simplified and Traditional. Help texts, Tools, guides, switches and changelog fall back to English until Part 2.
$ZhSData = @'
nav.Play|\u5f00\u59cb
nav.Graphics|\u56fe\u5f62
nav.Detail|\u7ec6\u8282
nav.System|\u7cfb\u7edf
nav.Tools|\u5de5\u5177
nav.Changelog|\u66f4\u65b0\u65e5\u5fd7
btn.play|\u5f00\u59cb\u6e38\u620f - F5
btn.resetTab|\u91cd\u7f6e\u6b64\u9875
btn.controls|? \u64cd\u4f5c
btn.switches|\u5f00\u5173
footer.launchWith|\u542f\u52a8\u53c2\u6570
footer.tweak|\u9879\u81ea\u5b9a\u4e49\u8c03\u6574
footer.tweaks|\u9879\u81ea\u5b9a\u4e49\u8c03\u6574
search.placeholder|\u641c\u7d22\u8bbe\u7f6e...
search.title|\u641c\u7d22\u7ed3\u679c
search.none|\u6ca1\u6709\u7b26\u5408\u641c\u7d22\u6761\u4ef6\u7684\u8bbe\u7f6e\u3002
search.found.one|\u5728\u56fe\u5f62\u3001\u7ec6\u8282\u548c\u7cfb\u7edf\u4e2d\u627e\u5230 {0} \u9879\u8bbe\u7f6e\u3002\u6b64\u5904\u7684\u66f4\u6539\u5373\u65f6\u751f\u6548\u3002
search.found.many|\u5728\u56fe\u5f62\u3001\u7ec6\u8282\u548c\u7cfb\u7edf\u4e2d\u627e\u5230 {0} \u9879\u8bbe\u7f6e\u3002\u6b64\u5904\u7684\u66f4\u6539\u5373\u65f6\u751f\u6548\u3002
slot.Load|\u8bfb\u53d6
slot.Save|\u4fdd\u5b58
slot.word|\u5b58\u6863\u69fd
slot.load3|\u8bfb\u53d6 \u5b58\u6863\u69fd 3
slot.save3|\u4fdd\u5b58 \u5b58\u6863\u69fd 3
slot.load4|\u8bfb\u53d6 \u5b58\u6863\u69fd 4
slot.save4|\u4fdd\u5b58 \u5b58\u6863\u69fd 4
play.gameFolder|\u6e38\u620f\u6587\u4ef6\u5939
play.browse|\u6d4f\u89c8...
play.openGame|\u6253\u5f00\u6e38\u620f\u6587\u4ef6\u5939
play.openSaves|\u6253\u5f00\u5b58\u6863/\u6570\u636e
play.profile|\u914d\u7f6e\u6863
play.detect|\u68c0\u6d4b\u6b64\u7535\u8111\u7684\u6700\u4f73\u8bbe\u7f6e
play.tune|\u6309\u6b64\u5e27\u7387\u8c03\u4f18\uff08\u4f1a\u8fd0\u884c\u6e38\u620f\uff09
play.tuneNote|\u8c03\u4f18\u4f1a\u8fd0\u884c\u57fa\u51c6\u6d4b\u8bd5\uff1a\u6e38\u620f\u4f1a\u81ea\u52a8\u91cd\u542f\u591a\u6b21\uff08\u6700\u957f 25 \u5206\u949f\uff09\u3002
play.prof.High end|\u9ad8\u7aef \u2014 Series X\n\u6e38\u620f\u5b8c\u6574\u7ec6\u8282\u4e0e\u5149\u7ebf\u8ffd\u8e2a\uff0c1080p\uff0cFSR 4 \u539f\u751f\u5c3a\u5bf8\uff08\u4ec5\u6297\u952f\u9f7f\uff09\uff0c60 fps \u4e0a\u9650\u3002\u9002\u7528\u4e8e 12 GB+ \u663e\u5361\u300124 GB+ \u5185\u5b58\u3002
play.prof.Low end|\u5165\u95e8 \u2014 Series S\n1080p\uff0cFSR Performance\uff08\u534a\u5c3a\u5bf8\uff09\uff0c60 fps\uff0c\u964d\u4f4e\u4e16\u754c\u7ec6\u8282\u3001\u9634\u5f71\u548c\u7eb9\u7406\u5185\u5b58\u3002\u9002\u7528\u4e8e 8 GB+ \u663e\u5361 / 16 GB+ \u5185\u5b58\u3002
play.prof.Ultra|\u2605 Ultra \u2014 \u6ee1\u914d\u7535\u8111\nSeries X \u62c9\u6ee1\uff1a1440p\uff0cFSR Ultra Quality (0.77x)\uff0c60 fps\uff0c\u5b8c\u6574\u5149\u7ebf\u8ffd\u8e2a\u4e0e\u8d85\u9ad8\u7ec6\u8282\u3002\u63a8\u8350 16 GB+ \u663e\u5b58 / 32 GB+ \u5185\u5b58\u3002
page.Play.title|\u5f00\u59cb
page.Play.sub|\u4f60\u7684\u7535\u8111\u3001\u6e38\u620f\u6587\u4ef6\u5939\u548c\u914d\u7f6e\u6863\u3002
page.Graphics.title|\u56fe\u5f62
page.Graphics.sub|\u53e0\u52a0\u5728\u914d\u7f6e\u6863\u4e4b\u4e0a\uff08'Profile' \u6cbf\u7528\u914d\u7f6e\u6863\u7684\u9009\u62e9\uff09\u3002
page.Detail.title|\u7ec6\u8282
page.Detail.sub|\u6e38\u620f\u81ea\u5e26\u7684\u753b\u9762\u8bbe\u7f6e\uff0c\u53e0\u52a0\u5728\u914d\u7f6e\u6863\u4e4b\u4e0a\uff08'Profile' \u6cbf\u7528\u914d\u7f6e\u6863\u7684\u503c\uff09\u3002
page.System.title|\u7cfb\u7edf
page.System.sub|\u7a97\u53e3\u3001\u64cd\u4f5c\u548c\u9ad8\u7ea7\u5f00\u5173\u3002
page.Tools.title|\u5de5\u5177
page.Tools.sub|\u7740\u8272\u5668\u3001\u5b58\u6863\u3001\u65e5\u5fd7\u548c\u66f4\u65b0\u3002
page.Changelog.title|\u66f4\u65b0\u65e5\u5fd7
page.Changelog.sub|\u81ea\u5b9a\u4e49\u542f\u52a8\u5668\u76f8\u8f83\u539f\u7248 jaxe \u7684\u6539\u8fdb
lbl.Console|\u4e3b\u673a\u914d\u7f6e\u6863
lbl.Resolution|\u5206\u8fa8\u7387
lbl.Upscaler|\u8d85\u5206\u8fa8\u7387
lbl.FsrVersion|FSR \u7248\u672c
lbl.UpscaleQuality|\u8d85\u5206\u8d28\u91cf
lbl.Ultrawide|\u8d85\u5bbd\u5c4f
lbl.FrameRate|\u5e27\u7387\u4e0a\u9650
lbl.FrameGen|\u5e27\u751f\u6210
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|\u6d41\u5f0f\u5185\u5b58
lbl.CrashFix|AMD \u5d29\u6e83\u4fee\u590d
lbl.D_texture_detail|\u7eb9\u7406
lbl.D_texture_streaming_quality|\u7eb9\u7406\u6d41\u9001
lbl.D_lod_scale|\u4e16\u754c\u7ec6\u8282 (LOD)
lbl.D_grass_lod|\u8349\u5730\u7ec6\u8282
lbl.D_small_cull_threshold|\u5c0f\u578b\u7269\u4f53
lbl.D_directional_shadow_quality|\u9634\u5f71
lbl.D_reflection_quality|\u53cd\u5c04
lbl.D_global_illumination_quality|\u5168\u5c40\u5149\u7167
lbl.D_volumetrics_quality|\u4f53\u79ef\u96fe\u4e0e\u4e91
lbl.D_particle_quality|\u7c92\u5b50
lbl.D_hair_gpu_memory_budget|\u6bdb\u53d1
lbl.D_rt_directional_shadows|\u5149\u8ffd\u592a\u9633\u9634\u5f71
lbl.D_rt_dynamic_shadows|\u5149\u8ffd\u52a8\u6001\u9634\u5f71
lbl.D_motion_blur|\u52a8\u6001\u6a21\u7cca
lbl.Vignette|\u6697\u89d2
lbl.DepthOfField|\u666f\u6df1
lbl.D_upscaler_sharpening|\u9510\u5316
lbl.D_exposure|\u66dd\u5149\uff08\u4eae\u5ea6\uff09
lbl.Theme|\u4e3b\u9898
lbl.Language|\u8bed\u8a00
lbl.UiScale|\u754c\u9762\u7f29\u653e
lbl.AutoHideHelp|\u81ea\u52a8\u9690\u85cf\u5e2e\u52a9\u680f
lbl.ShowUltraPill|\u663e\u793a Ultra PC \u6309\u94ae
help.ShowUltraPill|Off\uff08\u9ed8\u8ba4\uff09\uff1a\u56fe\u5f62 > \u4e3b\u673a\u914d\u7f6e\u6863\u4ec5\u4fdd\u7559 Profile\u3001Series X \u548c Series S\u3002On\uff1a\u5728\u4e3b\u673a\u914d\u7f6e\u6863\u4e2d\u6dfb\u52a0\u7eaf\u89c6\u89c9\u7684 \u2605 Ultra PC \u6309\u94ae\uff08\u5e95\u5c42\u4ecd\u4ee5\u539f\u751f Series X \u6a21\u5f0f\u8fd0\u884c\uff09\u3002
lbl.Window|\u7a97\u53e3
lbl.Controls|\u64cd\u63a7\u65b9\u5f0f
lbl.Prompts|\u6309\u952e\u56fe\u6807
lbl.FirstPerson|\u7b2c\u4e00\u4eba\u79f0\u89c6\u89d2
lbl.Overlay|\u542f\u52a8\u65f6\u663e\u793a F9 \u9762\u677f
lbl.Compile|\u6e38\u620f\u4e2d\u7f16\u8bd1\u7740\u8272\u5668
lbl.CompileThreads|\u7740\u8272\u5668\u7f16\u8bd1\u7ebf\u7a0b\u6570
lbl.ModMenu|Mod \u83dc\u5355 (VISE, F5)
lbl.Coop|\u5408\u4f5c\u8054\u673a (F6)
lbl.Intro|\u5f00\u573a\u89c6\u9891
lbl.Ultimate|\u7ec8\u6781\u7248
lbl.Mods|Mods\uff08mods \u6587\u4ef6\u5939\uff09
lbl.CrashData|\u5d29\u6e83\u6570\u636e
lbl.Extra|\u9ad8\u7ea7\u5f00\u5173
msg.resetTab|\u5c06\u6b64\u9875\u6240\u6709\u8bbe\u7f6e\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\uff1f
msg.resetAll|\u5c06\u6240\u6709\u542f\u52a8\u5668\u8bbe\u7f6e\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\uff1f\uff08\u6e38\u620f\u6587\u4ef6\u5939\u3001\u7f13\u5b58\u6587\u4ef6\u5939\u548c\u4e3b\u9898\u4fdd\u6301\u4e0d\u53d8\u3002\uff09
msg.resetAllDone|\u6240\u6709\u542f\u52a8\u5668\u8bbe\u7f6e\u5df2\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\u3002
msg.slotSaved|\u5df2\u5c06\u5f53\u524d\u9009\u62e9\u4fdd\u5b58\u5230\u5b58\u6863\u69fd {0}\u3002
msg.slotLoaded|\u5df2\u8bfb\u53d6\u5b58\u6863\u69fd {0}\u3002
msg.slotEmpty|\u5b58\u6863\u69fd {0} \u4e3a\u7a7a\u3002\u8bf7\u5148\u6309\u559c\u597d\u8bbe\u7f6e\u597d\uff0c\u518d\u70b9\u51fb\u201c\u4fdd\u5b58 \u5b58\u6863\u69fd {0}\u201d\u3002
msg.slotFail|\u65e0\u6cd5\u4fdd\u5b58\u5b58\u6863\u69fd\uff1a{0}
ui.close|\u5173\u95ed
ctl.title|\u64cd\u4f5c - \u952e\u76d8\u3001\u9f20\u6807\u4e0e\u5feb\u6377\u952e
ctl.open|\u6253\u5f00 bindings.ini
'@
foreach ($ZhSLn in ($ZhSData -split "`r?`n")) { if ($ZhSLn -match '^([^|]+)\|(.*)$') { $i18n[$LangZhS][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Simplified Chinese Part 2: help texts, Tools, Controls guide, Switches and Launcher Mods changelog.
$ZhSP2Data = @'
help.Console|\u6e38\u620f\u8ba4\u4e3a\u81ea\u5df1\u8fd0\u884c\u5728\u4ec0\u4e48\u4e3b\u673a\u4e0a\u3002Series X\uff1a\u5b8c\u6574\u7ec6\u8282\uff0812 GB+ \u663e\u5361\u300124 GB+ \u5185\u5b58\uff09\u3002Series S\uff1a\u5360\u7528\u66f4\u5c11\u663e\u5b58\u548c GPU \u65f6\u95f4\uff088 GB+ \u663e\u5361\u300116 GB+ \u5185\u5b58\uff09\u3002Ultra\uff08\u9876\u914d PC\uff09\uff1a\u62c9\u6ee1\u7684 Series X\uff0816 GB+ \u663e\u5b58\u300132 GB+ \u5185\u5b58\uff09\u3002\u6240\u6709\u9009\u9879\u4e0b\u5149\u7ebf\u8ffd\u8e2a\u90fd\u4fdd\u6301\u5f00\u542f\uff1a\u6e38\u620f\u7684\u5149\u7167\u9700\u8981\u5b83\u3002\nProfile\uff1aHigh end \u6216 Ultra \u7528 X\uff0cLow end \u7528 S\u3002\u4e0b\u6b21\u542f\u52a8\u65f6\u751f\u6548\u3002
help.Resolution|\u6e38\u620f\u6e32\u67d3\u753b\u9762\u548c HUD \u6240\u7528\u7684\u5c3a\u5bf8\u3002\nGame\uff1a\u6e38\u620f\u81ea\u8eab\u7684\u5c3a\u5bf8\uff08Series X \u4e0a\u4e3a 4K\uff09\u3002\u5c3a\u5bf8\u8d8a\u5c0f\u8d8a\u5feb\u3002Monitor\uff1a\u672c\u663e\u793a\u5668\u7684\u5c3a\u5bf8\uff081440p \u663e\u793a\u5668\u5373 1440p\uff0c\u6700\u9ad8 4K\uff09\u3002Profile\uff1aHigh end \u7528 Monitor\uff0cLow end \u7528 1080p\u3002
help.Upscaler|\u628a\u6e32\u67d3\u753b\u9762\u653e\u5927\u5230\u8f93\u51fa\u5c3a\u5bf8\u6240\u7528\u7684\u65b9\u5f0f\u3002\nGame\uff1a\u6e38\u620f\u5185\u7f6e\u7684 FSR\u3002FSR\uff1aRX 9000 \u7cfb\u5217\u7528 AMD FSR 4 (ML)\uff0cRX 6000/7000\u3001NVIDIA \u548c Intel \u663e\u5361\u7528 FSR 3.1\u3002XeSS\uff1aIntel XeSS\uff08\u5728 Intel Arc \u4e0a\u6700\u9510\u5229\uff0c\u4efb\u4f55\u663e\u5361\u90fd\u80fd\u8fd0\u884c\uff09\u3002Off\uff1a\u539f\u751f\u8f93\u51fa\uff0c\u4e0d\u505a\u653e\u5927\u3002\n\u5e27\u751f\u6210\u9700\u8981 FSR \u6216 XeSS\u3002
help.UpscaleQuality|FSR \u6216 XeSS \u653e\u5927\u4e4b\u524d\u7684\u5185\u90e8\u6e32\u67d3\u5206\u8fa8\u7387\u6bd4\u4f8b\uff1a\n- Native (1.0x)\uff1a\u5b8c\u6574\u8f93\u51fa\u5206\u8fa8\u7387\uff08\u4ec5\u6297\u952f\u9f7f\u2014\u753b\u9762\u6700\u9510\u5229\uff0cGPU \u5f00\u9500\u6700\u9ad8\uff09\n- Ultra Quality (0.77x / 1.3x \u7f29\u653e)\uff1a\u63a5\u8fd1\u539f\u751f\u7684\u6e05\u6670\u5ea6\uff0c\u5e27\u6570\u7565\u6709\u63d0\u5347\n- Quality (0.67x / 1.5x \u7f29\u653e)\uff1a\u6bcf\u8f74 2/3\uff081440p -> 960p\uff0c4K -> 1440p\uff09\u2014\u6700\u4f73\u5e73\u8861\n- Balanced (0.58x / 1.72x \u7f29\u653e)\uff1a\u9762\u5bf9\u5403\u914d\u7f6e\u7684\u573a\u666f\u662f\u4e0d\u9519\u7684\u6298\u4e2d\n- Performance (0.50x / 2.0x \u7f29\u653e)\uff1a\u6bcf\u8f74\u4e00\u534a\u5206\u8fa8\u7387\uff081080p -> 540p\uff0c4K -> 1080p\uff09\n- Ultra Performance (0.33x / 3.0x \u7f29\u653e)\uff1a\u6bcf\u8f74\u4e09\u5206\u4e4b\u4e00\u2014\u5e27\u6570\u6700\u9ad8\uff0c\u753b\u9762\u6700\u8f6f\n\u4ec5\u5728\u653e\u5927\u5668\u8bbe\u4e3a FSR \u6216 XeSS \u65f6\u751f\u6548\u3002Profile \u9ed8\u8ba4\uff1aHigh end \u5728 1080p \u4e0b\u7528 Native\uff0c\u9ad8\u4e8e 1080p \u7528 Quality\uff1bLow end \u7528 Performance\u3002
help.FsrVersion|\u9009\u62e9 FSR \u653e\u5927\u548c FSR 2x \u5e27\u751f\u6210\u6240\u4f7f\u7528\u7684 AMD FidelityFX Super Resolution \u7248\u672c\u3002\nAuto\uff1aRX 9000 \u663e\u5361\u7528 FSR 4\uff0c\u5176\u4ed6\u663e\u5361\u7528 FSR 3.1\u3002\u5728 RX 9000 \u4e0a\u9009 3.1 \u4f1a\u5f3a\u5236\u8d70\u66f4\u8f7b\u91cf\u7684\u89e3\u6790\u7740\u8272\u5668\u8def\u5f84\uff0c\u9002\u5408\u60f3\u7528 ML \u91cd\u5efa\u6362\u53d6\u66f4\u9ad8\u5e27\u6570\u7684\u60c5\u51b5\u3002
help.FrameRate|\u5e27\u7387\u4e0a\u9650\u3002\u6e38\u620f\u5728\u4efb\u4f55\u5e27\u7387\u4e0b\u90fd\u4ee5\u6b63\u5e38\u901f\u5ea6\u8fd0\u884c\uff08\u5176\u8ba1\u65f6\u5668\u8ddf\u968f\u771f\u5b9e\u65f6\u95f4\uff09\u3002\n60\uff1a\u9ed8\u8ba4\u3002Uncapped\uff1a\u7535\u8111\u80fd\u8dd1\u591a\u5feb\u5c31\u591a\u5feb\u300230 game, 60 shown\uff1a\u6e38\u620f\u4ee5 30 \u5e27\u8fd0\u884c\uff0c\u518d\u7528 FSR \u5e27\u751f\u6210\u8865\u5230 60\uff08\u914d\u7f6e\u8f83\u5f31\u7684\u7535\u8111\u4e0a\u66f4\u6d41\u7545\uff09\u3002\nProfile\uff1a60\u3002
help.FrameGen|\u5728\u6e38\u620f\u81ea\u8eab\u7684\u5e27\u4e4b\u95f4\u63d2\u5165\u989d\u5916\u751f\u6210\u7684\u5e27\uff1a\u52a8\u4f5c\u66f4\u6d41\u7545\uff0c\u4f46\u4e0d\u4f1a\u52a0\u5feb\u6e38\u620f\u901f\u5ea6\u6216\u964d\u4f4e\u8f93\u5165\u5ef6\u8fdf\u3002\u771f\u5b9e\u5e27\u6570\u7ea6 40 fps \u4ee5\u4e0a\u518d\u7528\uff0c\u4f4e\u4e8e\u6b64\u4f1a\u4ea7\u751f\u62d6\u5f71\u3002\nFSR 2x / XeSS 2x\uff1a\u4efb\u4f55\u663e\u5361\u3002XeSS 3x / 4x\uff1a\u4ec5\u9650 Intel Arc\uff08\u5176\u4ed6\u663e\u5361\u4e3a 2x\uff09\u3002XeSS 3x / 4x (OptiScaler)\uff1a\u4efb\u4f55\u663e\u5361\uff0c\u7ecf OptiFG -> XeFG \u5e76\u914d\u5408 XeLL \u4f4e\u5ef6\u8fdf\uff08Insert \u6253\u5f00\u83dc\u5355\uff09\u3002ANR 2x / 3x / 4x (OptiScaler)\uff1aApex Neural Rendering FG\uff0c\u6309\u9700\u4e0b\u8f7d\uff0c\u4efb\u4f55\u663e\u5361\u3002\n\u653e\u5927\u5668\u4e3a Game \u65f6\u4f1a\u6253\u5f00 FSR\u3002\u4f1a\u5173\u95ed Anti-Lag 2\u3002
help.AntiLag|AMD Radeon Anti-Lag 2\uff1a\u964d\u4f4e\u8f93\u5165\u5230\u753b\u9762\u4e4b\u95f4\u7684\u5ef6\u8fdf\u3002\n\u4ec5\u9650\u9a71\u52a8\u4e3a 2024 \u5e74\u6216\u66f4\u65b0\u7248\u672c\u7684 AMD \u663e\u5361\uff08RX 6000 \u53ca\u4ee5\u4e0a\uff09\u3002\u53ef\u4e0e\u5e27\u751f\u6210 Off \u6216 FSR 2x \u642d\u914d\uff08\u8981\u7a33\u5b9a\u663e\u793a 60\uff1a\u5e27\u7387\u9009 '30 game, 60 shown' \u5e76\u642d\u914d\u5e27\u751f\u6210 FSR 2x\uff09\uff1b\u4e0d\u9002\u7528\u4e8e XeSS\u3001ANR \u6216 OptiScaler \u5e27\u751f\u6210\u3002
help.CrashFix|\u4fee\u590d\u90e8\u5206 AMD \u663e\u5361\u8fdb\u5165\u6e38\u620f\u4e16\u754c\u51e0\u79d2\u540e\u51fa\u73b0 'device removed' \u5d29\u6e83\u7684\u95ee\u9898\uff08\u4e3b\u8981\u662f RX 6000\uff1bRX 9000 \u5728\u67aa\u5e97\u5904\u4e5f\u6709\u6539\u5584\uff09\u3002\nAuto\uff1aRX 6000 \u5f00\u542f\u3002On\uff1a\u6240\u6709 AMD \u663e\u5361\uff1a\u5982\u679c\u6e38\u620f\u5728\u67aa\u5e97\u3001\u6f5c\u6c34\u6216\u9776\u573a\u5d29\u6e83\u5c31\u9009\u5b83\uff08\u5728 RX 9000 \u4e0a\u53ef\u80fd\u5bfc\u81f4\u9634\u5f71\u95ea\u70c1\uff09\u3002\u66f4\u6539\u540e\u7684\u9996\u6b21\u542f\u52a8\u4f1a\u91cd\u65b0\u6784\u5efa\u7740\u8272\u5668\u3002Off\uff1a\u4ec5\u5728\u5b83\u5f15\u53d1\u95ee\u9898\u65f6\u4f7f\u7528\u3002\u5bf9 NVIDIA \u548c Intel \u65e0\u6548\u3002
help.CompileThreads|\u7528\u591a\u5c11\u4e2a CPU \u7ebf\u7a0b\u6784\u5efa\u7740\u8272\u5668\uff08\u9996\u6b21\u542f\u52a8\u548c\u6e38\u620f\u8fc7\u7a0b\u4e2d\uff09\u3002Auto\uff1aCPU \u7684 3/4\uff08\u5c0f CPU \u914d Low end \u65f6\u4e3a\u4e00\u534a\uff09\u3002Max\uff1a\u5168\u90e8\uff08\u9996\u6b21\u542f\u52a8\u6700\u5feb\uff09\u3002Fewer\uff1a\u4e00\u534a\u3002Few\uff1a\u56db\u5206\u4e4b\u4e00\u3002\n\u5982\u679c\u5728\u6784\u5efa\u7740\u8272\u5668\u65f6\u5d29\u6e83\uff08\u65e5\u5fd7\u4e2d\u51fa\u73b0 amdxc64\uff09\uff1a\u8bd5\u8bd5 Fewer\u3002
help.Coop|\u53cc\u4eba\u5408\u4f5c\uff0c\u5b9e\u9a8c\u6027\u529f\u80fd\u3002On\uff1a\u6e38\u620f\u4e2d\u6309 F6 \u6253\u5f00\u5408\u4f5c\u83dc\u5355\uff1a\u4e00\u540d\u73a9\u5bb6\u505a\u4e3b\u673a\uff0c\u53e6\u4e00\u540d\u7528\u4e3b\u673a\u5730\u5740\u52a0\u5165\uff08\u540c\u4e00\u7f51\u7edc\uff0c\u6216 Hamachi\u3001ZeroTier \u7b49 VPN\uff1b\u4e3b\u673a\u9700\u5f00\u653e UDP \u7aef\u53e3 7790\uff09\u3002\n\u4e24\u4f4d\u73a9\u5bb6\u9700\u4f7f\u7528\u540c\u4e00\u7248\u672c\u3002\u5176\u9762\u677f\u5728 Borderless \u6216 Windowed \u4e0b\u663e\u793a\u5728\u6e38\u620f\u4e0a\u65b9\uff0cFullscreen \u4e0b\u4e0d\u663e\u793a\u3002\u4efb\u52a1\u6682\u4e0d\u540c\u6b65\u3002
help.DepthOfField|\u6e38\u620f\u7684\u666f\u6df1\u6548\u679c\uff08\u5728\u7784\u51c6\u3001\u8fc7\u573a\u52a8\u753b\u548c\u624b\u673a\u76f8\u673a\u4e2d\uff0c\u5bf9\u7126\u7269\u4f53\u5468\u56f4\u7684\u80cc\u666f\u6216\u524d\u666f\u4f1a\u88ab\u865a\u5316\uff09\u3002\u9ed8\u8ba4 Off\uff1a\u4e00\u5207\u90fd\u6e05\u6670\u3002\u66f4\u6539\u4f1a\u4e00\u6b21\u6027\u91cd\u65b0\u6784\u5efa\u5c11\u91cf\u7740\u8272\u5668\uff08\u51e0\u79d2\u949f\uff09\u3002
help.Window|Borderless\uff1a\u94fa\u6ee1\u5c4f\u5e55\u4e14\u4e0d\u6539\u53d8\u663e\u793a\u6a21\u5f0f\uff08\u6700\u9002\u5408 Alt+Tab\uff09\u3002Fullscreen\uff1a\u72ec\u5360\u663e\u793a\u5668\u3002Windowed\uff1a\u666e\u901a\u7a97\u53e3\u3002\nBorderless (No Signal fix)\uff1a\u4ec5\u7528\u4e8e\u5728\u6e38\u620f\u4e2d\u4f1a\u9ed1\u5c4f\uff08'No Signal'\uff09\u7684 240Hz+ \u663e\u793a\u5668\uff1a\u8ba9 Windows \u6301\u7eed\u5408\u6210\u753b\u9762\uff08\u7565\u4e0d\u6d41\u7545\uff09\u3002
help.Controls|Auto\uff1a\u9f20\u6807\u952e\u76d8 1:1 \u7784\u51c6\uff0c\u76f4\u5230\u4f7f\u7528\u624b\u67c4\u4e3a\u6b62\u3002Mouse and keyboard\uff1a\u59cb\u7ec8\u4f7f\u7528\u9f20\u6807\u952e\u76d8\u3002Controller only\uff1a\u5173\u95ed\u9f20\u6807\u952e\u76d8\u3002\nF10 > Controls \u53ef\u5728\u6e38\u620f\u4e2d\u91cd\u65b0\u7ed1\u5b9a\u6309\u952e\u3002
help.Overlay|\u542f\u52a8\u65f6\u5c31\u663e\u793a F9 \u6027\u80fd\u9762\u677f\uff08\u5e27\u7387\u3001\u653e\u5927\u5668\u3001\u5e27\u751f\u6210\u3001RT\u3001Anti-Lag\u3001\u5185\u5b58\uff09\u3002\u65e0\u8bba\u5982\u4f55\uff0c\u6e38\u620f\u4e2d\u90fd\u53ef\u7528 F9 \u5207\u6362\u3002
help.Compile|\u6e38\u620f\u8fc7\u7a0b\u4e2d\u7b2c\u4e00\u6b21\u9047\u5230\u7684\u7740\u8272\u5668\u3002\nSmooth\uff08\u9ed8\u8ba4\uff09\uff1a\u4e0d\u7b49\u5f85\uff1b\u7269\u4f53\u53ef\u80fd\u665a\u4e9b\u624d\u51fa\u73b0\uff0c\u5076\u53d1\u7684\u4e00\u6b21\u6027\u6548\u679c\uff08\u8138\u3001\u5934\u53d1\uff09\u5728\u91cd\u65b0\u5904\u7406\u524d\u53ef\u80fd\u663e\u793a\u5f02\u5e38\u3002\nComplete\uff1a\u6e38\u620f\u4f1a\u7b49\u5f85\u5b83\uff1a\u4e0d\u4f1a\u7f3a\u4e1c\u897f\uff0c\u4f46\u5728\u6240\u6709\u7740\u8272\u5668\u7f16\u8bd1\u5b8c\u4e4b\u524d\u4f1a\u5361\u987f\uff08\u5efa\u8bae\u5148\u7528 \u5de5\u5177 > \u7f16\u8bd1\u7740\u8272\u5668\uff09\u3002
help.Theme|\u6b64\u542f\u52a8\u5668\u4ee5\u53ca\u6e38\u620f F10 \u83dc\u5355\u548c F9 \u9762\u677f\u7684\u914d\u8272\u3002\nPurple\uff1a\u9713\u8679\u591c\u8272\u4e0e\u68d5\u6988\u6811\u526a\u5f71\u3002Red\uff1a\u9ed1\u7ea2\u914d\u8272\uff0c\u5e26\u6de1\u6de1\u7684\u78b3\u7ea4\u7ef4\u7eb9\u7406\u3002Midnight\uff1a\u677f\u5ca9\u6df1\u84dd\u4e0e\u7535\u5149\u9752\uff0c\u5e26\u5fae\u70b9\u9635\u7f51\u683c\u3002Santos\uff1a\u77f3\u58a8\u7070\u4e0e\u7fe0\u7eff\uff0c\u4e24\u4fa7\u6709\u6d1b\u5723\u90fd\u5929\u9645\u7ebf\u526a\u5f71\u3002Gold\uff1a\u9ed1\u66dc\u77f3\u4e0e\u5962\u534e\u91d1\uff0c\u5e26\u6de1\u6de1\u7684\u91d1\u8272\u56fe\u6848\u3002Synth\uff1a\u5348\u591c\u7d2b\u7ea2\u4e0e\u9713\u8679\u73ab\u7ea2\uff0c\u5e26\u590d\u53e4\u7f51\u683c\u7ebf\u3002Slate\uff1a\u5e72\u51c0\u7684\u4e2d\u6027\u5de5\u4f5c\u5ba4\u7070\uff0c\u642d\u914d\u51b7\u94f6\u8272\u70b9\u7f00\uff0c\u65e0\u56fe\u6848\u3002Red\u3001Santos \u548c Gold \u4f1a\u8ba9\u6e38\u620f\u83dc\u5355\u5448\u73b0\u6df1\u8272\u5916\u89c2 (JAXE_THEME red)\uff1b\u5176\u4ed6\u4e3b\u9898\u4fdd\u7559\u6e38\u620f\u81ea\u5e26\u7684\u989c\u8272\u3002\u542f\u52a8\u5668\u4f1a\u7acb\u5373\u6362\u8272\uff0c\u65e0\u9700\u91cd\u542f\u3002
help.AutoHideHelp|Off\uff08\u9ed8\u8ba4\uff09\uff1a\u8bbe\u7f6e\u9875\u5e95\u90e8\u7684\u5e2e\u52a9\u680f\u59cb\u7ec8\u53ef\u89c1\u3002On\uff1a\u9690\u85cf\u5e95\u90e8\u5e2e\u52a9\u680f\uff0c\u76f4\u5230\u9f20\u6807\u60ac\u505c\u5728\u67d0\u4e2a\u8bbe\u7f6e\u9879\u4e0a\u3002
help.Language|\u542f\u52a8\u5668\u81ea\u8eab\u6587\u5b57\u7684\u8bed\u8a00\uff1a\u6807\u7b7e\u9875\u3001\u6807\u9898\u3001\u6807\u7b7e\u3001\u5e2e\u52a9\u548c\u6309\u94ae\u3002\u7acb\u5373\u751f\u6548\uff0c\u65e0\u9700\u91cd\u542f\u3002\u5c1a\u65e0\u7ffb\u8bd1\u7684\u6587\u5b57\u4ecd\u663e\u793a\u82f1\u6587\u3002
help.UiScale|\u7f29\u653e\u6574\u4e2a\u542f\u52a8\u5668\u754c\u9762\uff08\u5b57\u4f53\u3001\u884c\u9ad8\u3001\u4fa7\u8fb9\u680f\u3001\u5361\u7247\u548c\u6309\u94ae\uff09\uff0c\u9002\u914d 1080p\u30011440p \u6216 4K \u663e\u793a\u5668\u3002Auto \u4f1a\u968f\u7a97\u53e3\u5bbd\u5ea6\u5e73\u6ed1\u7f29\u653e\u3002
help.ModMenu|VISE \u6a21\u7ec4\u83dc\u5355\u4e0e\u811a\u672c\u6269\u5c55\u5668\uff08\u7b2c\u4e09\u65b9\uff0cMIT \u534f\u8bae\uff1b\u4ec5\u4e0b\u8f7d\u4e00\u6b21\uff09\u3002\u6309 F5 \u6253\u5f00\u3002\u5185\u542b 3 \u4e2a\u6346\u7ed1\u7684 Luau \u6a21\u7ec4\uff0c\u4f4d\u4e8e bin\\scripts\uff08\u6bcf 5 \u5206\u949f Autosave\u3001EarnedIt \u6210\u5c31\u3001\u957f\u6905/\u6905\u5b50\u4e0a\u7684 Nap Mod\uff1b\u5de5\u5177 > \u6253\u5f00 VISE \u811a\u672c\u6587\u4ef6\u5939\uff09\u3002\u4ec5\u9650\u79bb\u7ebf\u5355\u4eba\u6e38\u620f\u3002\nOff\uff1a\u5b8c\u5168\u4e0d\u52a0\u8f7d\u3002
help.Ultrawide|\u4ee5\u8d85\u5bbd\u5c3a\u5bf8\u6e32\u67d3\uff0c\u5e76\u4f7f\u7528\u6b63\u786e\u7684\u89c6\u91ce\u548c HUD\uff08\u514d\u8d39\u7684\u793e\u533a\u6a21\u7ec4\uff0c\u4ece\u4f5c\u8005\u5904\u4e0b\u8f7d\u4e00\u6b21\uff09\u3002\nAuto\uff1a\u4f7f\u7528\u672c\u663e\u793a\u5668\u81ea\u8eab\u7684\u5c3a\u5bf8\uff08\u4ec5\u5f53\u6bd4 16:9 \u66f4\u5bbd\u65f6\uff09\u3002Off\uff1a16:9\uff0c\u4e24\u4fa7\u7559\u9ed1\u8fb9\u3002\u6bd4 16:9 \u66f4\u5403\u6027\u80fd\uff1a\u5efa\u8bae\u642d\u914d FSR \u6216 XeSS\u3002\n\u53ef\u80fd\u4f1a\u7834\u574f\u6682\u505c\u5730\u56fe\uff1b\u5982\u679c\u663e\u793a\u5f02\u5e38\u8bf7\u8bbe\u4e3a Off\u3002
help.D_texture_detail|\u7eb9\u7406\u6e05\u6670\u5ea6\u3002\u8c03\u4f4e\u53ef\u8282\u7701\u663e\u5b58\uff088 GB \u663e\u5361\uff1a\u964d\u4e00\u7ea7\uff09\u3002
help.D_texture_streaming_quality|\u6e38\u620f\u6d41\u9001\u7eb9\u7406\u7684\u901f\u5ea6\u548c\u6570\u91cf\u3002\u8d8a\u9ad8\u8d8a\u9700\u8981\u66f4\u591a\u663e\u5b58\u548c\u78c1\u76d8\u901f\u5ea6\u3002
help.D_lod_scale|\u5efa\u7b51\u548c\u7269\u4f53\u5728\u591a\u8fdc\u5904\u4fdd\u6301\u5b8c\u6574\u7ec6\u8282\u3002\u8d8a\u4f4e\u8d8a\u5feb\uff080.5 = \u7ea6 +2 \u5230 3 fps\uff09\u3002
help.D_grass_lod|\u8349\u548c\u690d\u7269\u7684\u7ed8\u5236\u8ddd\u79bb\u3002\u8d8a\u4f4e\u8d8a\u5feb\u3002
help.D_small_cull_threshold|\u6570\u503c\u8d8a\u9ad8\uff0c\u8fdc\u5904\u7684\u5c0f\u7269\u4f53\u8d8a\u65e9\u88ab\u8df3\u8fc7\uff08\u66f4\u5feb\uff0c\u4f46\u4f1a\u66f4\u660e\u663e\u5730\u7a81\u7136\u51fa\u73b0\uff09\u30020\uff1a\u5168\u90e8\u7ed8\u5236\u3002
help.D_directional_shadow_quality|\u592a\u9633\u9634\u5f71\u7684\u7ec6\u8282\u3002Ultra \u65f6 GPU \u5f00\u9500\u5f88\u5927\u3002
help.D_reflection_quality|\u53cd\u5c04\u7ec6\u8282\uff08\u6c34\u9762\u3001\u73bb\u7483\u3001\u8f66\u8f86\uff09\u3002
help.D_global_illumination_quality|\u95f4\u63a5\u5149\u7167\u8d28\u91cf\u3002Low \u66f4\u5feb\u4f46\u4f1a\u95ea\u70c1\uff1bmedium\uff08Low end \u81ea\u5e26\uff09\u5219\u4e0d\u4f1a\u3002\u4e0d\u63d0\u4f9b Ultra\uff1a\u5b83\u4f1a\u8ba9\u53cd\u5c04\u51fa\u73b0\u5f69\u8272\u6591\u70b9\u3002
help.D_volumetrics_quality|\u96fe\u3001\u4e91\u548c\u5149\u67f1\u3002high \u548c ultra \u65f6 GPU \u5f00\u9500\u5f88\u5927\u3002
help.D_particle_quality|\u70df\u96fe\u3001\u706b\u82b1\u548c\u7206\u70b8\u3002
help.D_hair_gpu_memory_budget|\u6bdb\u53d1\u7ec6\u8282\u53ca\u5176\u663e\u5b58\u5360\u7528\u3002
help.D_rt_directional_shadows|\u5149\u7ebf\u8ffd\u8e2a\u7684\u592a\u9633\u9634\u5f71\uff08\u4ec5\u9650 Series X\uff09\u3002
help.D_rt_dynamic_shadows|\u79fb\u52a8\u7269\u4f53\u7684\u5149\u7ebf\u8ffd\u8e2a\u9634\u5f71\uff08\u4ec5\u9650 Series X\uff09\u3002Off \u66f4\u5feb\u3002
help.D_motion_blur|\u6e38\u620f\u7684\u52a8\u6001\u6a21\u7cca\u3002\u6240\u6709\u7535\u8111\u9ed8\u8ba4 Off\uff08Profile = off\uff09\uff1bOn \u4f1a\u6062\u590d\u5b83\u3002
help.Vignette|\u5c4f\u5e55\u8fb9\u7f18\u53d8\u6697\u7684\u6548\u679c\u3002\u6240\u6709\u7535\u8111\u9ed8\u8ba4 Off\uff1bOn \u4f1a\u6062\u590d\u6e38\u620f\u81ea\u5e26\u7684\u6548\u679c\u3002
help.D_upscaler_sharpening|FSR \u6216 XeSS \u4e4b\u540e\u7684\u9510\u5316\u3002\u4ee5 10% \u4e3a\u6b65\u957f\u62d6\u52a8\u6ed1\u5757\uff1a0% \u4e3a\u5173\u95ed\uff0c100% \u6700\u5f3a\u3002Profile\uff1a\u4f7f\u7528\u914d\u7f6e\u6863\u81ea\u5e26\u7684\u503c\u3002
help.RayTracing|\u6e38\u620f\u7684\u5149\u7ebf\u8ffd\u8e2a\u5149\u7167\u3001\u53cd\u5c04\u548c\u9634\u5f71\u3002\u4e0d\u662f\u542f\u52a8\u5668\u7684\u53ef\u9009\u9879\uff1a\u5173\u95ed\u540e\u5149\u7167\u4f1a\u53d8\u9ed1\u3002\nOn\uff1a\u6e38\u620f\u81ea\u8eab\u6a21\u5f0f\u3002Off\uff1a\u8fd0\u884c Series S \u914d\u7f6e\uff0c\u5373\u6e38\u620f\u81ea\u5e26\u7684\u65e0\u5149\u8ffd\u6a21\u5f0f\uff08\u6700\u5feb\uff0c\u7ec6\u8282\u7565\u5c11\uff09\u3002\nProfile\uff1aHigh end (Series X) \u4e3a On\uff0cLow end (Series S) \u4e3a Off\u3002
help.CrashData|\u4ec5\u5728\u6e38\u620f\u5d29\u6e83\uff08'device removed'\uff09\u65f6\u4f7f\u7528\uff1a\u9a71\u52a8\u4f1a\u8bb0\u5f55\u663e\u5361\u5f53\u65f6\u5728\u505a\u4ec0\u4e48\uff0c\u8ba9\u65e5\u5fd7\u6307\u51fa\u5d29\u6e83\u7684\u7740\u8272\u5668\u3002\u4f1a\u7a0d\u6162\u4e00\u4e9b\u3002\u5f00\u542f\u540e\u4e00\u76f4\u73a9\u5230\u5d29\u6e83\uff0c\u518d\u7528 \u5de5\u5177 > \u4fdd\u5b58\u65e5\u5fd7 \u5e76\u53d1\u9001\u538b\u7f29\u5305\u3002
help.Hdr|\u5728 HDR \u663e\u793a\u5668\u4e0a\u8f93\u51fa HDR10 \u753b\u9762\u3002\u8bf7\u5148\u5728 Windows \u4e2d\u6253\u5f00 HDR\uff08\u8bbe\u7f6e > \u7cfb\u7edf > \u663e\u793a > HDR\uff09\uff1b\u5426\u5219\u753b\u9762\u4ecd\u4e3a SDR\u3002\n\u83dc\u5355\u548c HUD \u4f4d\u4e8e 200 nits\uff08\u9ad8\u7ea7\uff1aJAXE_HDR_PAPER_WHITE=80..500\uff09\u3002\u53ef\u4e0e\u5e27\u751f\u6210\u914d\u5408\u4f7f\u7528\u3002
help.FirstPerson|\u4ee5\u7b2c\u4e00\u4eba\u79f0\u89c6\u89d2\u5f00\u59cb\uff08\u955c\u5934\u4f4d\u4e8e\u89d2\u8272\u7684\u773c\u775b\u5904\uff09\u3002\u6e38\u620f\u4e2d\u53ef\u6309 V\uff08\u955c\u5934\uff1a\u8fd1\u3001\u8fdc\u3001\u7b2c\u4e00\u4eba\u79f0\uff09\u6216\u7528 F10 \u83dc\u5355\u5207\u6362\u3002
help.Prompts|\u6e38\u620f\u663e\u793a\u54ea\u79cd\u6309\u952e\u56fe\u6807\u3002Auto\uff1a\u8fde\u63a5 DualSense/DualShock \u65f6\u663e\u793a PlayStation \u7b26\u53f7\uff0c\u4f7f\u7528 Mouse and keyboard \u65f6\u663e\u793a\u952e\u5e3d\uff0c\u5426\u5219\u663e\u793a Xbox\u3002\u4e0b\u6b21\u542f\u52a8\u751f\u6548\u3002
help.Intro|Skip\uff1a\u76f4\u63a5\u8fdb\u5165\u6e38\u620f\uff0c\u8df3\u8fc7\u542f\u52a8\u89c6\u9891\u3002Play\uff1a\u64ad\u653e\u5b83\u4eec\u3002
help.Ultimate|On\uff1a\u6e38\u620f\u52a0\u8f7d Ultimate \u7248\u5185\u5bb9\uff08Ultimate \u5347\u7ea7\u53ca\u5176\u9644\u52a0\u5305\uff1b\u7528\u5b83\u4eec\u521b\u5efa\u7684\u5b58\u6863\u9700\u8981\u5b83\u4eec\uff09\u3002Off\uff1a\u4ec5\u6807\u51c6\u7248\u3002
help.StreamBudget|\u6e38\u620f\u628a\u7eb9\u7406\u548c\u5efa\u7b51\u6d41\u9001\u5230\u663e\u5361\u5185\u5b58\u4e2d\u7684\u591a\u5c11\u3002Auto\uff1a10 GB+ \u663e\u5361\u5728\u6e38\u620f\u4e2d\u52a8\u6001\u7ba1\u7406\uff0c\u76f8\u5bf9\u5feb\u901f\u5c3a\u5bf8\u4fdd\u7559 2 GB \u4f59\u91cf\uff08Series X \u4e3a 3600 MB\uff0cSeries S \u4e3a 2000 MB\uff09\uff1b10 GB \u4ee5\u4e0b\u7684\u663e\u5361\uff08\u5982 8 GB\uff09\u4f7f\u7528\u56fa\u5b9a\u5185\u5b58\u6c60\uff08Series S / Low end \u4e3a 2000 MB\uff0cSeries X \u6700\u591a\u4e3a\u663e\u5361\u7684\u4e09\u5206\u4e4b\u4e00\uff09\u3002\u9009\u4e00\u4e2a 100 MB \u6b65\u8fdb\u503c\uff081600-6000 MB\uff09\u53ef\u624b\u52a8\u8c03\u8282\u3002\u5730\u9762/\u5899\u58c1\u6a21\u7cca\u6216\u5ef6\u8fdf\u51fa\u73b0\uff1a\u9009\u5927\u4e00\u4e9b\u3002\u51e0\u5206\u949f\u540e\u5e27\u7387\u51cf\u534a\uff1a\u9009\u5c0f\u4e00\u4e9b\u3002
help.Mods|On\uff1a\u6e38\u620f\u542f\u52a8\u65f6\u52a0\u8f7d mods \u6587\u4ef6\u5939\uff08\u5de5\u5177 > \u6253\u5f00 Mods \u6587\u4ef6\u5939\uff09\u4e2d\u7684\u6240\u6709 .dll \u548c .asi \u6a21\u7ec4\uff0c\u8fd9\u6837\u6a21\u7ec4\u65e0\u9700\u5355\u72ec\u6784\u5efa\u5373\u53ef\u5206\u4eab\u3002Off\uff1a\u5168\u90e8\u4e0d\u52a0\u8f7d\uff08\u7528\u6765\u6d4b\u8bd5\u662f\u4e0d\u662f\u67d0\u4e2a\u6a21\u7ec4\u5bfc\u81f4\u7684\u95ee\u9898\uff09\u3002
help.D_exposure|\u6210\u54c1\u753b\u9762\u7684\u4eae\u5ea6\uff0c\u5355\u4f4d\u4e3a\u6863\uff08EV\uff09\uff1a\u4f4e\u4e8e 0 \u66f4\u6697\uff0c\u9ad8\u4e8e 0 \u66f4\u4eae\u3002\u4ee5 0.25 EV \u4e3a\u6b65\u957f\u62d6\u52a8\u6ed1\u5757\uff08-1.00 \u5230 +1.00\uff09\u3002Profile\uff1a\u4f7f\u7528\u914d\u7f6e\u6863\u81ea\u5e26\u7684\u503c\u3002\u6e38\u620f\u4e2d\u4e5f\u53ef\u5b9e\u65f6\u8c03\u6574\uff08F10 > Picture\uff09\u3002
help.Extra|\u7528\u4e8e\u6d4b\u8bd5\uff1a\u4ee5 ';' \u5206\u9694\u7684 KEY=value \u952e\u503c\u5bf9\uff08\u4ec5\u9650 JAXE_ \u540d\u79f0\uff09\uff0c\u6700\u540e\u5e94\u7528\u5e76\u8986\u76d6\u4ee5\u4e0a\u6240\u6709\u8bbe\u7f6e\u3002\u9664\u975e\u88ab\u544a\u77e5\u8981\u586b\u4ec0\u4e48\uff0c\u5426\u5219\u8bf7\u7559\u7a7a\u3002\u8f93\u5165 JAXE_ \u540d\u79f0\u65f6\u4f1a\u63d0\u793a\u5f00\u5173\uff1b\u201c\u5f00\u5173\u201d\u6309\u94ae\u4f1a\u5217\u51fa\u5168\u90e8\u5f00\u5173\u3002
tool.Compile Shaders|\u7f16\u8bd1\u7740\u8272\u5668
tooldesc.Compile Shaders|\u7acb\u5373\u7f16\u8bd1\u6e38\u620f\u9047\u5230\u8fc7\u7684\u6240\u6709\u7740\u8272\u5668\uff0c\u4f7f\u7528\u5168\u90e8 CPU \u6838\u5fc3\uff0c\u5e76\u5728\u7a97\u53e3\u4e2d\u663e\u793a\u8fdb\u5ea6\uff08\u9996\u6b21\u9700\u8981 10 \u5230 30 \u5206\u949f\uff09\u3002\u4e4b\u540e\u542f\u52a8\u6e38\u620f\u5c31\u4e0d\u518d\u7f16\u8bd1\u3002
tool.Save Logs|\u4fdd\u5b58\u65e5\u5fd7
tooldesc.Save Logs|\u628a\u6700\u65b0\u7684\u65e5\u5fd7\u548c\u8bbe\u7f6e\u6253\u5305\u6210\u4e00\u4e2a zip \u653e\u5230\u684c\u9762\uff0c\u7528\u4e8e\u63d0\u4ea4 bug \u62a5\u544a\u3002
tool.Reset Game Settings|\u91cd\u7f6e\u6e38\u620f\u8bbe\u7f6e
tooldesc.Reset Game Settings|\u628a\u6e38\u620f\u5185 (F10) \u8bbe\u7f6e\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\u3002\u542f\u52a8\u5668\u7684\u9009\u62e9\u4fdd\u6301\u4e0d\u53d8\u3002
tool.Fix Shaders|\u4fee\u590d\u7740\u8272\u5668
tooldesc.Fix Shaders|\u5f53\u753b\u9762\u5f02\u5e38\u6216\u6e38\u620f\u5728\u52a0\u8f7d\u65f6\u5d29\u6e83\u65f6\uff0c\u628a\u7740\u8272\u5668\u7f13\u5b58\u79fb\u5230\u4e00\u8fb9\u3002\u4e0b\u6b21\u542f\u52a8\u4f1a\u91cd\u65b0\u7f16\u8bd1\u6240\u6709\u7740\u8272\u5668\u3002
tool.Shader Cache Folder|\u7740\u8272\u5668\u7f13\u5b58\u6587\u4ef6\u5939
tooldesc.Shader Cache Folder|\u5df2\u7f16\u8bd1\u7740\u8272\u5668\u7684\u5b58\u653e\u4f4d\u7f6e\uff08\u6570 GB\uff09\u3002\u9ed8\u8ba4\uff1aC \u76d8\u7684 %LOCALAPPDATA%\\jaxe\\cache\u3002\u9009\u62e9\u53e6\u4e00\u4e2a\u9a71\u52a8\u5668\u4e0a\u7684\u6587\u4ef6\u5939\u5373\u53ef\u628a\u7f13\u5b58\u79fb\u8fc7\u53bb\uff1b\u662f\u79fb\u52a8\uff0c\u4e0d\u4f1a\u91cd\u65b0\u7f16\u8bd1\u3002
tool.Import Save Folder|\u5bfc\u5165\u5b58\u6863\u6587\u4ef6\u5939
tooldesc.Import Save Folder|\u9009\u62e9\u4e00\u4e2a\u5305\u542b\u4f60\u5b58\u6863\u7684\u6587\u4ef6\u5939\uff08\u672a\u538b\u7f29\uff09\uff1aSARC0000~... \u6587\u4ef6\u5939\uff0c\u6216\u5176\u4e0a\u5c42\u6587\u4ef6\u5939\uff08\u6574\u4e2a\u65e7\u5b89\u88c5\u7684 data \u6587\u4ef6\u5939\u4e5f\u53ef\u4ee5\uff09\u3002\u5f53\u524d\u5b58\u6863\u4f1a\u5148\u5907\u4efd\u3002
tool.Import Save|\u5bfc\u5165\u5b58\u6863
tooldesc.Import Save|\u9009\u62e9\u4e00\u4e2a\u5305\u542b\u4f60\u5b58\u6863\u7684 zip\uff08SARC0000~... \u6587\u4ef6\u5939\uff0c\u4efb\u610f\u5c42\u7ea7\uff09\uff0c\u6216\u53e6\u4e00\u4e2a\u5b89\u88c5\u7684 jaxe.exe \u4ee5\u590d\u5236\u5176\u5b58\u6863\u3002\u5f53\u524d\u5b58\u6863\u4f1a\u5148\u5907\u4efd\u3002
tool.Reset All Settings|\u91cd\u7f6e\u6240\u6709\u8bbe\u7f6e
tooldesc.Reset All Settings|\u628a\u6240\u6709\u542f\u52a8\u5668\u8bbe\u7f6e\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\uff08\u6e38\u620f\u6587\u4ef6\u5939\u3001\u7f13\u5b58\u6587\u4ef6\u5939\u548c\u4e3b\u9898\u4fdd\u6301\u4e0d\u53d8\uff09\u3002\u5728\u6e38\u620f\u4e2d\uff0cF10 > Controls > Reset \u4e5f\u4f1a\u6062\u590d\u6e38\u620f\u81ea\u8eab\u7684\u8bbe\u7f6e\u3002
tool.Load Save Preset|\u8f7d\u5165\u9884\u8bbe\u5b58\u6863
tooldesc.Load Save Preset|\u4ece jaxe \u9644\u5e26\u7684\u5b58\u6863\u5f00\u59cb\uff08saves\\presets\uff09\uff1a\u4e24\u4e2a\u524d\u671f\u5267\u60c5\u5b58\u6863\u3001\u4e00\u4e2a 70% \u5b58\u6863\u6216\u4e00\u4e2a 100% \u5b58\u6863\u3002\u5f53\u524d\u5b58\u6863\u4f1a\u5148\u5907\u4efd\u3002
tool.Open Mods Folder|\u6253\u5f00 Mods \u6587\u4ef6\u5939
tooldesc.Open Mods Folder|Mods\uff1a\u628a\u6a21\u7ec4\u7684 .dll \u6216 .asi \u653e\u5728\u8fd9\u91cc\uff1b\u4e0b\u6b21\u542f\u52a8\u6e38\u620f\u65f6\u52a0\u8f7d\uff08\u7cfb\u7edf > Mods \u53ef\u5168\u90e8\u5173\u95ed\uff09\u3002\u8bf7\u4ee5\u8fd9\u4e9b\u6587\u4ef6\u7684\u5f62\u5f0f\u5206\u4eab\u6a21\u7ec4\u3002
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames \u662f\u663e\u5361\u9a71\u52a8\u81ea\u5e26\u7684\u5e27\u751f\u6210\uff1a\u53ea\u80fd\u5728 AMD Software (Adrenalin) \u4e2d\u5f00\u542f\uff08Gaming > Graphics > AMD Fluid Motion Frames\uff09\u3002\u8fd9\u91cc\u4f1a\u6253\u5f00 AMD Software\u3002\u5f00\u542f\u5b83\u65f6\u8bf7\u628a\u6b64\u5904\u7684\u5e27\u751f\u6210\u8bbe\u4e3a Off\uff08\u4e24\u4e2a\u751f\u6210\u5668\u540c\u65f6\u5de5\u4f5c\u4f1a\u4ea7\u751f\u62d6\u5f71\uff09\u3002
tool.Open Logs|\u6253\u5f00\u65e5\u5fd7
tooldesc.Open Logs|\u6bcf\u6b21\u8fd0\u884c\u90fd\u4f1a\u5199\u5165\u65e5\u5fd7\u548c\u5176\u4f7f\u7528\u7684\u786e\u5207\u8bbe\u7f6e\u3002\u62a5\u544a\u95ee\u9898\u65f6\u8bf7\u9644\u4e0a\u5b83\u4eec\u3002
tool.Get XeSS|\u83b7\u53d6 XeSS
tooldesc.Get XeSS|\u4ece Intel \u5b98\u65b9\u53d1\u5e03\u9875\u4e0b\u8f7d\u5e76\u5b89\u88c5 Intel XeSS\uff08\u653e\u5927\u5668\u548c\u5e27\u751f\u6210\uff09\uff0c\u7ea6 60 MB\u3002\u9996\u6b21\u9009\u62e9 XeSS \u65f6\u4e5f\u4f1a\u81ea\u52a8\u8fdb\u884c\u3002
tool.Get ANR FG|\u83b7\u53d6 ANR FG
tooldesc.Get ANR FG|\u4ece GitHub \u53d1\u5e03\u9875\u4e0b\u8f7d\u5e76\u5b89\u88c5 Apex Neural Rendering FG (V.B20) \u5230 bin\\OptiScaler\\custom\u3002\u9996\u6b21\u9009\u62e9 ANR \u65f6\u4e5f\u4f1a\u81ea\u52a8\u8fdb\u884c\u3002
tool.Open VISE Scripts Folder|\u6253\u5f00 VISE \u811a\u672c\u6587\u4ef6\u5939
tooldesc.Open VISE Scripts Folder|VISE Luau \u6a21\u7ec4 (.luau)\uff1a\u653e\u5728\u8fd9\u91cc\uff1b\u5f00\u542f Mod \u83dc\u5355\u65f6\u52a0\u8f7d\uff08\u7cfb\u7edf > Mod \u83dc\u5355\uff09\u3002
tool.Export Settings|\u5bfc\u51fa\u8bbe\u7f6e
tooldesc.Export Settings|\u628a\u6240\u6709\u542f\u52a8\u5668\u8bbe\u7f6e\u4fdd\u5b58\u4e3a\u6587\u4ef6\uff08\u7528\u4e8e\u4fdd\u5b58\u3001\u8fc1\u79fb\u5230\u53e6\u4e00\u53f0\u7535\u8111\u6216\u5206\u4eab\uff09\u3002\u4e0d\u5305\u542b\u6e38\u620f\u6587\u4ef6\u5939\u548c\u7740\u8272\u5668\u7f13\u5b58\u6587\u4ef6\u5939\u3002
tool.Import Settings|\u5bfc\u5165\u8bbe\u7f6e
tooldesc.Import Settings|\u4ece\u5bfc\u51fa\u7684\u6587\u4ef6\u8f7d\u5165\u542f\u52a8\u5668\u8bbe\u7f6e\u3002\u4f60\u7684\u6e38\u620f\u6587\u4ef6\u5939\u3001\u7740\u8272\u5668\u7f13\u5b58\u6587\u4ef6\u5939\u548c\u9ad8\u7ea7\u5f00\u5173\u4fdd\u6301\u4e0d\u53d8\u3002
tool.Check Updates|\u68c0\u67e5\u66f4\u65b0
tooldesc.Check Updates|\u67e5\u627e\u66f4\u65b0\u7684\u7248\u672c\u3002\u4f60\u7684\u8bbe\u7f6e\u3001\u5b58\u6863\u3001\u7740\u8272\u5668\u7f13\u5b58\u548c\u65e5\u5fd7\u90fd\u4f1a\u4fdd\u7559\u3002\u6ce8\u610f\uff1a\u66f4\u65b0\u4f1a\u7528\u539f\u7248\u542f\u52a8\u5668\u8986\u76d6 jaxe.ps1\uff0c\u8bf7\u5148\u5907\u4efd\uff0c\u6216\u5728\u66f4\u65b0\u540e\u91cd\u65b0\u5b89\u88c5 jaxe+\u3002
g.On foot|\u6b65\u884c
g.In a vehicle|\u9a7e\u9a76\u8f7d\u5177
g.Everywhere|\u901a\u7528
g.jaxe keys|jaxe \u6309\u952e
g.Launcher hotkeys|\u542f\u52a8\u5668\u5feb\u6377\u952e
g.W A S D / Mouse|W A S D / \u9f20\u6807
g.Left / Right Mouse|\u9f20\u6807\u5de6\u952e / \u53f3\u952e
g.Tab (hold)|Tab\uff08\u6309\u4f4f\uff09
g.C / Middle Mouse|C / \u9f20\u6807\u4e2d\u952e
g.Caps Lock / Mouse 4|Caps Lock / \u9f20\u6807\u4fa7\u952e 4
g.Aircraft|\u98de\u884c\u5668
g.Alt (hold)|Alt\uff08\u6309\u4f4f\uff09
g.Move / Look|\u79fb\u52a8 / \u89c6\u89d2
g.Shoot / Aim|\u5c04\u51fb / \u7784\u51c6
g.Sprint|\u51b2\u523a
g.Jump / Climb|\u8df3\u8dc3 / \u6500\u722c
g.Crouch / Stealth|\u8e72\u4e0b / \u6f5c\u884c
g.Reload / Melee|\u6362\u5f39 / \u8fd1\u6218
g.Cover|\u63a9\u4f53
g.Interact / Talk|\u4e92\u52a8 / \u4ea4\u8c08
g.Enter vehicle|\u8fdb\u5165\u8f7d\u5177
g.Weapon wheel|\u6b66\u5668\u8f6e\u76d8
g.Look behind|\u56de\u5934\u770b
g.Focus / Special (LS + RS)|\u4e13\u6ce8 / \u7279\u6b8a\u80fd\u529b (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|\u955c\u5934\uff1a\u8fd1 -> \u8fdc -> \u7b2c\u4e00\u4eba\u79f0 -> \u8fd1
g.Gas / Brake-Reverse / Steer|\u6cb9\u95e8 / \u5239\u8f66-\u5012\u8f66 / \u8f6c\u5411
g.Handbrake|\u624b\u5239
g.Leave vehicle|\u79bb\u5f00\u8f7d\u5177
g.Horn|\u5587\u53ed
g.Radio (Left Arrow or 3 too)|\u7535\u53f0\uff08\u4e5f\u53ef\u7528\u5de6\u65b9\u5411\u952e\u6216 3\uff09
g.Vehicle weapons (bumpers)|\u8f7d\u5177\u6b66\u5668\uff08\u80a9\u952e\uff09
g.Lean forward / back|\u524d\u503e / \u540e\u4ef0
g.B button (vehicle action)|B \u952e\uff08\u8f7d\u5177\u52a8\u4f5c\uff09
g.W A S D stick, Shift throttle, Ctrl brake|W A S D \u6447\u6746\uff0cShift \u6cb9\u95e8\uff0cCtrl \u5239\u8f66
g.Pause menu / Map|\u6682\u505c\u83dc\u5355 / \u5730\u56fe
g.Phone|\u624b\u673a
g.D-pad down|\u5341\u5b57\u952e\u4e0b
g.D-pad right|\u5341\u5b57\u952e\u53f3
g.Accept / Back|\u786e\u8ba4 / \u8fd4\u56de
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|\u9f20\u6807\u63a7\u5236\u53f3\u6447\u6746\uff08\u64ac\u9501\u3001\u52ab\u8f66\u3001\u9493\u9c7c\uff09
g.Right stick by keys|\u7528\u6309\u952e\u4ee3\u66ff\u53f3\u6447\u6746
g.In-game settings and key rebinding|\u6e38\u620f\u5185\u8bbe\u7f6e\u4e0e\u6309\u952e\u91cd\u7ed1\u5b9a
g.Performance panel (Full -> FPS only -> Off)|\u6027\u80fd\u9762\u677f\uff08\u5b8c\u6574 -> \u4ec5 FPS -> \u5173\u95ed\uff09
g.Copy the current frame (panel included) to the clipboard|\u628a\u5f53\u524d\u753b\u9762\uff08\u542b\u9762\u677f\uff09\u590d\u5236\u5230\u526a\u8d34\u677f
g.First-person toggle (also the mod menu when enabled)|\u5207\u6362\u7b2c\u4e00\u4eba\u79f0\uff08\u542f\u7528\u65f6\u4e5f\u662f Mod \u83dc\u5355\uff09
g.Mouse capture toggle|\u5207\u6362\u9f20\u6807\u6355\u83b7
g.Co-op menu (when enabled)|\u5408\u4f5c\u83dc\u5355\uff08\u542f\u7528\u65f6\uff09
g.Fullscreen / Window|\u5168\u5c4f / \u7a97\u53e3
g.Switch tabs|\u5207\u6362\u6807\u7b7e\u9875
g.Cycle tabs|\u5faa\u73af\u5207\u6362\u6807\u7b7e\u9875
g.Launch (PLAY - F5)|\u542f\u52a8\uff08\u5f00\u59cb\u6e38\u620f - F5\uff09
g.Clear search / Close|\u6e05\u9664\u641c\u7d22 / \u5173\u95ed
sw.JAXE_FRAME_RATE|\u5e27\u7387\u4e0a\u9650\u30020 = \u4e0d\u9650\u5236\uff1b30 \u8ba9\u6e38\u620f\u6309\u81ea\u8eab\u7684 30 \u5e27\u8fd0\u884c\uff0c\u4ee5\u4fbf\u5e27\u751f\u6210\u663e\u793a 60\u3002\u66f4\u9ad8\u7684\u4e0a\u9650\u4f1a\u6d88\u8017\u66f4\u591a GPU \u65f6\u95f4\u3002
sw.JAXE_RESOLUTION|\u753b\u9762\u548c HUD \u7684\u6e32\u67d3\u5c3a\u5bf8 (WxH)\u3002\u672a\u8bbe\u7f6e = \u6e38\u620f\u81ea\u8eab\u5c3a\u5bf8\uff08Series X \u4e0a\u4e3a 4K\uff09\u3002\u8d8a\u5c0f\u8d8a\u5feb\u3002
sw.JAXE_UPSCALER|\u6211\u4eec\u7684\u653e\u5927\u5668\uff1afsr\u3001xess \u6216 off\u3002\u5e27\u751f\u6210\u9700\u8981 fsr \u6216 xess\u3002
sw.JAXE_UPSCALER_SCALE|\u6e32\u67d3\u6bd4\u4f8b\uff1a1.0 \u539f\u751f\uff0c0.77 Ultra Quality\uff0c0.6667 Quality\uff0c0.58 Balanced\uff0c0.5 Performance\uff0c0.3333 Ultra Performance\u3002\u8d8a\u4f4e\u8d8a\u5feb\uff0c\u753b\u9762\u8d8a\u8f6f\u3002
sw.JAXE_FSR_VERSION|\u5f3a\u5236\u6307\u5b9a FSR \u7248\u672c\uff08\u653e\u5927\u548c\u5e27\u751f\u6210\uff09\u3002\u672a\u8bbe\u7f6e = \u9a71\u52a8\u63d0\u4f9b\u7684\u6700\u65b0\u7248\u672c\u3002
sw.JAXE_FRAME_GENERATION|\u5e27\u751f\u6210\u500d\u6570\uff0c\u4e0e JAXE_FRAME_GENERATOR \u914d\u5408\u4f7f\u7528\u3002\u52a8\u4f5c\u66f4\u6d41\u7545\uff0c\u4f46\u4e0d\u4f1a\u52a0\u5feb\u6e38\u620f\u901f\u5ea6\uff1b\u771f\u5b9e\u5e27\u6570\u7ea6 40 fps \u4ee5\u4e0a\u518d\u7528\u3002
sw.JAXE_FRAME_GENERATOR|\u4f7f\u7528\u54ea\u79cd\u5e27\u751f\u6210\u5668\uff1afsr \u6216 dlss\uff08Apex ANR FG \u901a\u8fc7 dlss \u5b9e\u73b0\uff09\u3002
sw.JAXE_FSR_FG_VERSION|FSR \u5e27\u751f\u6210\u7248\u672c\uff1bRX 9000 \u7cfb\u5217\u4ee5\u5916\u7684\u663e\u5361\u4f7f\u7528 3.1\u3002
sw.JAXE_XESS_FG|XeSS \u5e27\u751f\u6210\u6570\u91cf\uff082\u30013 \u6216 4\uff09\u3002
sw.JAXE_ANTILAG2|AMD Anti-Lag 2\uff1a\u964d\u4f4e\u8f93\u5165\u5ef6\u8fdf\u3002\u53ef\u4e0e FSR 2x \u5e27\u751f\u6210\u6216\u4e0d\u4f7f\u7528\u5e27\u751f\u6210\u642d\u914d\uff1b\u4e0d\u9002\u7528\u4e8e XeSS \u6216 OptiScaler \u5e27\u751f\u6210\u3002
sw.JAXE_REFLEX|Reflex \u5f00\u5173\u3002\u4f7f\u7528 Apex ANR FG \u65f6\u542f\u52a8\u5668\u4f1a\u5c06\u5176\u5173\u95ed\uff08\u901a\u8fc7 OptiScaler \u65f6\u5b83\u4f1a\u8ba9\u6bcf\u4e00\u5e27\u6ede\u7559\u7ea6 200 \u6beb\u79d2\uff09\u3002
sw.JAXE_EVEN_PACING|\u5728\u5e27\u751f\u6210\u4e0b\u8ba9\u5e27\u5747\u5300\u5f00\u59cb\uff0c\u8fd9\u6837\u4e3a\u8ffd\u8d76\u800c\u63d0\u524d\u5f00\u59cb\u7684\u5e27\u5c31\u4e0d\u4f1a\u8868\u73b0\u4e3a\u6296\u52a8\u3002
sw.JAXE_DISPLAY_MODE|\u7a97\u53e3\u6a21\u5f0f\uff1aborderless\u3001fullscreen \u6216 windowed\u3002
sw.JAXE_BORDERLESS|1 \u5f3a\u5236\u4f7f\u7528\u65e0\u8fb9\u6846\uff0c\u8986\u76d6\u6e38\u620f\u81ea\u8eab\u8bbe\u7f6e\uff1b0 \u4e3a\u7a97\u53e3\u5316\u3002\u6e38\u620f\u4e2d\u4ecd\u53ef\u7528 Alt+Enter \u5207\u6362\u3002
sw.JAXE_BORDERLESS_SHORT|\u7a97\u53e3\u77ee 1 \u50cf\u7d20\uff08\u9488\u5bf9 240Hz+ DSC \u663e\u793a\u5668\u7684 No Signal \u4fee\u590d\uff09\u3002\u7565\u4e0d\u6d41\u7545\uff1b\u4efb\u52a1\u680f\u53ef\u80fd\u4f1a\u663e\u793a\u51fa\u6765\u3002
sw.JAXE_NO_TEARING|\u4e0e No Signal \u4fee\u590d\u914d\u5408\u4f7f\u7528\u7684\u65e0\u6495\u88c2\u6a21\u5f0f\uff1a\u8ba9 Windows \u6301\u7eed\u5408\u6210\u753b\u9762\u3002
sw.JAXE_CONTROLS|\u8f93\u5165\uff1aauto\u3001mnk\uff08\u9f20\u6807\u952e\u76d8\uff09\u6216 pad\uff08\u624b\u67c4\uff09\u3002
sw.JAXE_MNK|0 \u5173\u95ed\u539f\u751f\u9f20\u6807\u952e\u76d8\uff08\u4ec5\u624b\u67c4\uff09\u3002
sw.JAXE_PROMPTS|\u6309\u952e\u56fe\u6807\uff1akeys\u3001playstation \u6216 xbox\u3002
sw.JAXE_FIRST_PERSON|\u5f00\u542f\u7b2c\u4e00\u4eba\u79f0\u89c6\u89d2\uff08\u6e38\u620f\u4e2d\u53ef\u7528 F7 \u5207\u6362\uff09\u3002
sw.JAXE_HDR|HDR10 \u8f93\u51fa\u3002\u9700\u8981\u5728 Windows \u4e2d\u4e3a\u8be5\u663e\u793a\u5668\u5f00\u542f HDR\uff0c\u5426\u5219\u753b\u9762\u4ecd\u4e3a SDR\u3002
sw.JAXE_HDR_PAPER_WHITE|HDR \u5f00\u542f\u65f6\uff0cSDR \u83dc\u5355\u548c HUD \u7684\u4eae\u5ea6\uff08\u5355\u4f4d nits\uff09\u3002
sw.JAXE_STREAM_AUTO|\u6e38\u620f\u6839\u636e\u663e\u5361\u5185\u5b58\u7ba1\u7406\u6d41\u9001\u5185\u5b58\u6c60\uff0c\u4ec5\u5728\u663e\u5b58\u88ab\u5360\u6ee1\u65f6\u624d\u964d\u5230 JAXE_STREAM_FLOOR_MB\u3002
sw.JAXE_STREAM_FLOOR_MB|\u8be5\u81ea\u52a8\u5185\u5b58\u6c60\u7684\u4e0b\u9650\uff08Series X \u4e3a 3600\uff0cSeries S \u4e3a 2000\uff09\u3002\u8fc7\u4f4e\u4f1a\u5bfc\u81f4\u5730\u9762\u548c\u6811\u6728\u7f3a\u5931\u3002
sw.JAXE_CARD_BUDGET_MB|\u6d4b\u8bd5\u7528\uff1a\u8ba9\u6e38\u620f\u6309\u663e\u5361\u5185\u5b58\u9884\u7b97\u4e3a\u6b64 MB \u6570\u8fd0\u884c\uff088 GB \u663e\u5361\u7ea6\u4e3a 7000\uff09\u3002
sw.JAXE_SHADER_OPT|\u66f4\u5feb\u7684\u7740\u8272\u5668\u8f6c\u6362\u9009\u9879\uff08\u539f\u751f 16 \u4f4d\u3001\u666e\u901a\u4e58\u6cd5\u3001\u7cbe\u786e min/max \u548c\u534a\u7cbe\u5ea6\u820d\u5165\uff09\u3002\u66f4\u6539\u53ef\u80fd\u4f1a\u91cd\u65b0\u6784\u5efa\u4e00\u6b21\u7740\u8272\u5668\u3002
sw.JAXE_FEED_DIRECT|\u56fe\u5f62\u5806\u76f4\u63a5\u4ece\u6807\u9898\u5185\u5b58\u4f9b\u7ed9\uff1a\u5728 RX 9070 XT \u4e0a\u7ea6 +17 % fps\u3002
sw.JAXE_PIPELINE_SMOOTH|\u6e38\u620f\u4e2d\u7684\u5e73\u6ed1\u7740\u8272\u5668\u7f16\u8bd1\uff08Compile: Smooth\uff09\uff1a\u9996\u6b21\u9047\u5230\u7684\u7ba1\u7ebf\u5bf9\u5e27\u7684\u62d6\u6162\u66f4\u5c0f\u3002
sw.JAXE_PRELOAD_THREADS|\u7740\u8272\u5668\u6784\u5efa\u7ebf\u7a0b\uff1alow\u3001medium \u6216 max\u3002\u7f16\u8bd1\u5d29\u6e83 (amdxc64) \u6216 CPU\u3001\u5185\u5b58\u7d27\u5f20\u65f6\uff0c\u51cf\u5c11\u7ebf\u7a0b\u6709\u5e2e\u52a9\u3002
sw.JAXE_LOAD_RESET|0 \u5173\u95ed\u52a0\u8f7d\u540e\u7684\u81ea\u52a8\u5e27\u91cd\u7f6e\uff08\u542f\u52a8\u5668\u5728 12 GB \u4ee5\u4e0b\u7684\u663e\u5361\u4e0a\u4f1a\u5c06\u5176\u5f00\u542f\uff09\u3002
sw.JAXE_HEAP_FIRST_LANE|AMD \u5d29\u6e83\u4fee\u590d\uff0c\u7b2c 1 \u90e8\u5206\uff1a\u63cf\u8ff0\u7b26\u5806\u7d22\u5f15\u6309\u6bcf\u4e2a wave \u8bfb\u53d6\u4e3a\u4e00\u4e2a\u503c\u30020 \u5f3a\u5236\u5173\u95ed\u3002
sw.JAXE_MESH_COUNTS|AMD \u5d29\u6e83\u4fee\u590d\uff0c\u7b2c 2 \u90e8\u5206\uff1a\u7f51\u683c\u7a0b\u5e8f\u58f0\u660e\u5176\u5b9e\u9645\u5199\u5165\u7684\u6570\u91cf\u3002
sw.JAXE_OWNED_SLAB|\u7981\u6b62\u628a GPU \u72ec\u5360\u7684\u526f\u672c\u653e\u5165\u5171\u4eab\u5806\uff0c\u4ee5\u9632\u6b62 AMD RX 7000 (RDNA 3) \u663e\u5361\u5728\u4e16\u754c\u52a0\u8f7d\u65f6 GPU \u6302\u8d77\u3002
sw.JAXE_D3D12_DRED|\u5d29\u6e83\u6570\u636e\uff1a\u8bb0\u5f55 GPU \u5d29\u6e83\u8be6\u60c5\u3002\u4f1a\u964d\u4f4e\u5e27\u7387\uff08\u5176\u4ed6\u73af\u5883\u6d4b\u5f97\u7ea6 13 %\uff09\uff1b\u4ec5\u5728\u9700\u8981\u6355\u83b7\u5d29\u6e83\u65f6\u4f7f\u7528\u3002
sw.JAXE_PERF_OVERLAY|\u542f\u52a8\u65f6\u5f00\u542f F9 \u6027\u80fd\u9762\u677f\u3002
sw.JAXE_NO_MODS|1 \u4e0d\u4ece mods \u6587\u4ef6\u5939\u52a0\u8f7d\u4efb\u4f55\u6a21\u7ec4\u3002
sw.JAXE_OWNED_ADDONS|0 = \u6807\u51c6\u7248\uff1a\u6ca1\u6709 Ultimate \u5347\u7ea7\u6216\u9644\u52a0\u5305\u5185\u5bb9\u3002
sw.JAXE_COOP|\u53cc\u4eba\u5408\u4f5c\uff08\u5b9e\u9a8c\u6027\uff09\u5df2\u52a0\u8f7d\u5e76\u7b49\u5f85\uff1b\u7528 F6 \u521b\u5efa\u6216\u52a0\u5165\uff0c\u652f\u6301 LAN \u6216 VPN\u3002
sw.JAXE_VIGNETTE|\u6062\u590d\u6e38\u620f\u7684\u5c4f\u5e55\u8fb9\u7f18\u53d8\u6697\u6548\u679c\uff08\u9ed8\u8ba4\u5173\u95ed\uff09\u3002
sw.JAXE_DOF|\u4fdd\u7559\u6e38\u620f\u7684\u666f\u6df1\uff08\u9ed8\u8ba4\u5173\u95ed\uff09\uff1b\u5c11\u6570\u7740\u8272\u5668\u7a0b\u5e8f\u4f1a\u91cd\u65b0\u8f6c\u6362\u4e00\u6b21\u3002
sw.JAXE_THEME|\u6e38\u620f F9 / F10 \u8986\u76d6\u5c42\u7684\u6df1\u8272\u5916\u89c2\uff08\u7531 Red\u3001Santos \u548c Gold \u4e3b\u9898\u8bbe\u7f6e\uff09\u3002
sw.title|\u5f00\u5173 - JAXE_ \u53c2\u8003
sw.note|\u9ad8\u7ea7\u5f00\u5173\u662f\u4ee5 ';' \u5206\u9694\u7684 KEY=value \u952e\u503c\u5bf9\uff08\u4ec5\u9650 JAXE_ \u540d\u79f0\uff09\uff0c\u6700\u540e\u5e94\u7528\u5e76\u8986\u76d6\u5176\u4ed6\u6240\u6709\u8bbe\u7f6e\u3002\u539f\u59cb\u9ed8\u8ba4\u503c = \u6bcf\u9879\u9009\u62e9\u90fd\u4e3a\u9ed8\u8ba4\u503c\u65f6\u542f\u52a8\u5668\u8bbe\u7f6e\u7684\u503c\uff1b\u5f53\u524d\u751f\u6548\u503c = \u6309\u4f60\u5f53\u524d\u7684\u9009\u62e9\u4e0b\u6b21\u542f\u52a8\u65f6\u8bbe\u7f6e\u7684\u503c\uff08\u4e0d\u540c\u7684\u503c\u4ee5\u5f3a\u8c03\u8272\u663e\u793a\uff09\u3002\u9009\u4e2d\u4e00\u884c\uff0c\u7f16\u8f91\u6570\u503c\uff0c\u7136\u540e\u70b9\u51fb\u201c\u63d2\u5165\u5f00\u5173\u201d\u3002
sw.colName|\u5f00\u5173\u540d\u79f0
sw.colStock|\u539f\u59cb\u9ed8\u8ba4\u503c
sw.colActive|\u5f53\u524d\u751f\u6548\u503c
sw.colDesc|\u4f5c\u7528 / \u6027\u80fd\u5f71\u54cd
sw.pick|\u5728\u4e0a\u65b9\u9009\u62e9\u4e00\u4e2a\u5f00\u5173\uff0c\u67e5\u770b\u5b83\u7684\u4f5c\u7528\u3002
sw.value|\u6570\u503c
sw.insert|\u63d2\u5165\u5f00\u5173
sw.status|\u53cc\u51fb\u67d0\u4e00\u884c\uff0c\u6216\u70b9\u51fb\u201c\u63d2\u5165\u5f00\u5173\u201d\uff0c\u5373\u53ef\u628a\u5b83\u52a0\u5165\u9ad8\u7ea7\u5f00\u5173\u3002
sw.pickFirst|\u8bf7\u5148\u5728\u5217\u8868\u4e2d\u9009\u62e9\u4e00\u4e2a\u5f00\u5173\u3002
sw.semi|\u6570\u503c\u4e0d\u80fd\u5305\u542b\u5206\u53f7\u3002
sw.added|\u5df2\u5c06 {0}={1} \u52a0\u5165\u9ad8\u7ea7\u5f00\u5173\u3002
sw.hwYes|\u4ee5\u5f3a\u8c03\u8272\u663e\u793a\u7684\u5f00\u5173\u9002\u7528\u4e8e\u4f60\u7684\u786c\u4ef6\uff1a{0}\uff08{1}\uff0c{2}\uff09\u3002
sw.hwNo|\u6ca1\u6709\u9002\u7528\u4e8e\u4f60\u786c\u4ef6\u7684 GPU \u4e13\u5c5e\u5f00\u5173\uff1a{0}\uff08{1}\uff0c{2}\uff09\u3002
sw.vramUnknown|\u663e\u5b58\u672a\u77e5
sw.genUnknown|\u67b6\u6784\u672a\u77e5
ctl.note|\u9ed8\u8ba4\u5e03\u5c40 (v2026.12.09.2)\uff0c\u9002\u7528\u4e8e\u624b\u67c4\u5e03\u5c40 1/3\u3002\u53ef\u5728\u6e38\u620f\u4e2d\u901a\u8fc7 F10 -> Controls \u5b9e\u65f6\u91cd\u65b0\u7ed1\u5b9a\uff08F10 -> Controls -> Reset \u6062\u590d\u9ed8\u8ba4\uff09\uff0c\u6216\u7f16\u8f91 bin\\bindings.ini\uff08\u7528\u9017\u53f7\u5206\u9694\u6309\u952e\uff09\u3002
ctl.noBindings|bindings.ini \u5c1a\u672a\u751f\u6210\u3002\u5728\u6e38\u620f\u4e2d\u66f4\u6539\u67d0\u4e2a\u6309\u952e (F10 > Controls) \u540e\uff0c\u6216\u4f7f\u7528\u6b64\u7248\u672c\u9996\u6b21\u542f\u52a8\u6e38\u620f\u540e\uff0c\u5b83\u4f1a\u51fa\u73b0\u5728 bin \u6587\u4ef6\u5939\u4e2d\u3002
log.mods|\u81ea\u5b9a\u4e49\u542f\u52a8\u5668\u7248\u672c\uff08\u5bf9\u6bd4\u539f\u7248 jaxe\uff09\n------------------------------------------------------------\n\n1. \u4e3b\u9898\u3001\u989c\u8272\u4e0e\u8bed\u8a00\n   - \u7cfb\u7edf > \u4e3b\u9898 \u63d0\u4f9b\u4e03\u5957\u4e3b\u9898\uff1aPurple\uff08\u65e5\u843d\u91d1\u6a59\u5f3a\u8c03\u8272\uff0c\u53f3\u4e0b\u89d2\u6709\u68d5\u6988\u6811\u526a\u5f71\uff09\u3001Red\uff08\u6df1\u7ea2\u914d\u6de1\u6de1\u7684\u78b3\u7ea4\u7ef4\u7eb9\u7406\uff09\u3001Midnight\uff08\u677f\u5ca9\u6df1\u84dd\u4e0e\u7535\u5149\u9752\uff0c\u5e26\u5fae\u70b9\u9635\u7f51\u683c\uff09\u3001Santos\uff08\u77f3\u58a8\u7070\u4e0e\u7fe0\u7eff\uff0c\u4e24\u4fa7\u6709\u6d1b\u5723\u90fd\u5929\u9645\u7ebf\u526a\u5f71\uff09\u3001Gold\uff08\u9ed1\u66dc\u77f3\u4e0e\u5962\u534e\u91d1\uff0c\u5e26\u5e73\u94fa\u6c34\u5370\u56fe\u6848\uff09\u3001Synth\uff08\u590d\u53e4\u7d2b\u7ea2\u4e0e\u9713\u8679\u73ab\u7ea2\uff0c\u5e26\u590d\u53e4\u7f51\u683c\u7ebf\uff09\u548c Slate\uff08\u5e72\u51c0\u7684\u4e2d\u6027\u5de5\u4f5c\u5ba4\u7070\uff0c\u642d\u914d\u51b7\u94f6\u8272\u70b9\u7f00\uff09\u3002\n   - \u5b9e\u65f6\u5373\u65f6\u5207\u6362\u4f1a\u5728\u4e00\u5e27\u5185\u91cd\u7ed8\u6574\u4e2a\u7a97\u53e3\u3001\u6ed1\u5757\u3001\u5361\u7247\u3001\u80cc\u666f\u3001\u9876\u90e8\u5f3a\u8c03\u6761\u548c Windows 11 \u6807\u9898\u680f\uff0c\u65e0\u9700\u91cd\u542f\u3002\n   - Red\u3001Santos \u548c Gold \u4f1a\u628a\u6e38\u620f\u5185 F9/F10 \u8986\u76d6\u5c42\u540c\u6b65\u4e3a\u6df1\u8272\u6a21\u5f0f (JAXE_THEME=red)\uff0c\u6bcf\u4e2a\u4e3b\u9898\u90fd\u4f1a\u5bfc\u51fa JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB)\u3002\n   - \u7cfb\u7edf\u4e2d\u7684\u754c\u9762\u7f29\u653e\uff1a\u81ea\u52a8\u6216 75%-150%\uff0c\u4e3a 1080p\u30011440p \u6216 4K \u5c4f\u5e55\u7f29\u653e\u5b57\u4f53\u3001\u884c\u9ad8\u3001\u4fa7\u8fb9\u680f\u3001\u5361\u7247\u548c\u6309\u94ae\u3002\u53ef\u9009\u7684\u201c\u81ea\u52a8\u9690\u85cf\u5e2e\u52a9\u680f\u201d\uff08\u9ed8\u8ba4\u5173\u95ed\uff09\u4ec5\u5728\u6307\u9488\u60ac\u505c\u4e8e\u67d0\u9879\u8bbe\u7f6e\u65f6\u663e\u793a\u5e95\u90e8\u5e2e\u52a9\u680f\u3002\n   - \u6700\u9ad8\u753b\u8d28\u6807\u8bb0\uff1a\u201c\u5f00\u59cb\u201d\u9875\u7684 \u2605 Ultra - Maxed PC \u914d\u7f6e\u5361\uff0c\u4ee5\u53ca\u201c\u56fe\u5f62\u201d\u548c\u201c\u7ec6\u8282\u201d\u4e2d\u6700\u9ad8\u753b\u8d28\u9009\u9879\u4e0a\u7684 \u2605 \u6807\u8bb0\u3002\n   - jaxe+ \u6807\u9898\u548c\u4fa7\u8fb9\u680f\u6807\u5fd7\u91c7\u7528\u4e3b\u9898\u5f3a\u8c03\u8272\uff0c\u6bcf\u4e2a\u9875\u9762\u90fd\u4f7f\u7528\u8ddf\u968f\u4e3b\u9898\u7684\u81ea\u5b9a\u4e49\u6df1\u8272\u6eda\u52a8\u6761\u3002\n   - \u611f\u77e5 GPU \u7684\u5f00\u5173\uff1a\u201c\u5f00\u5173\u201d\u6307\u5357\u4f1a\u9ad8\u4eae\u663e\u793a\u4e0e\u68c0\u6d4b\u5230\u7684 GPU \u76f8\u5173\u7684 JAXE_ \u5f00\u5173\u3002\n   - \u201c\u5de5\u5177\u201d\u4e2d\u7684\u201c\u590d\u5236\u542f\u52a8\u4fe1\u606f\u201d\u4f1a\u628a\u68c0\u6d4b\u5230\u7684 GPU/\u663e\u5b58\u3001\u5f53\u524d\u914d\u7f6e\u3001\u5206\u8fa8\u7387\u3001\u8d85\u5206\u548c JAXE_ \u5f00\u5173\u590d\u5236\u5230\u526a\u8d34\u677f\uff0c\u4fbf\u4e8e\u6392\u67e5\u95ee\u9898\u3002\n   - \u7cfb\u7edf > \u8bed\u8a00\u63d0\u4f9b\u5341\u4e00\u79cd\u8bed\u8a00\uff0c\u663e\u793a\u53cc\u8bed\u540d\u79f0\uff0c\u5982 Espa\u00f1ol (Spanish)\uff1aEnglish, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e\u3002\u9009\u62e9\u540e\u6574\u4e2a\u542f\u52a8\u5668\u7acb\u5373\u5207\u6362\u8bed\u8a00\uff0c\u65e0\u9700\u91cd\u542f\u3002\n\n2. \u54cd\u5e94\u5f0f\u5e03\u5c40\u3001\u7f29\u653e\u4e0e\u7a97\u53e3\u8bb0\u5fc6\n   - \u9875\u9762\u6c34\u5e73\u5c45\u4e2d\uff0c\u6700\u5927\u5bbd\u5ea6 1000 px\uff1b\u5b57\u4f53\u6700\u591a\u653e\u5927\u5230 1.20 \u500d\uff0c\u7a97\u53e3\u53d8\u5927\u65f6\u63a7\u4ef6\u4ece 420 px \u52a0\u5bbd\u5230 540 px\u3002\n   - \u7a97\u53e3\u6700\u5927\u5316\u65f6\uff0c\u5e95\u680f\uff0892 -> 62 px\uff09\u548c \u5f00\u59cb\u6e38\u620f - F5 \u6309\u94ae\uff0856 -> 40 px\uff09\u4f1a\u9010\u6e10\u53d8\u8584\u4ee5\u817e\u51fa\u7eb5\u5411\u7a7a\u95f4\uff0c\u5e2e\u52a9\u9762\u677f\u5219\u52a8\u6001\u589e\u9ad8\uff08\u6700\u9ad8 260 px\uff09\uff0c\u957f\u8bf4\u660e\u6c38\u8fdc\u4e0d\u4f1a\u88ab\u622a\u65ad\u3002\n   - \u53cc\u7f13\u51b2\u7a97\u53e3\uff0c\u62d6\u52a8\u7ed3\u675f (ResizeEnd) \u65f6\u66f4\u65b0\u5e03\u5c40\u4ee5\u4fdd\u8bc1\u62d6\u52a8\u6d41\u7545\uff0c\u5e76\u7528 winpos.json \u4fdd\u5b58\u7a97\u53e3\u5927\u5c0f\u3001\u4f4d\u7f6e\u548c\u6700\u5927\u5316\u72b6\u6001\u3002\n\n3. \u5168\u5c40\u8de8\u6807\u7b7e\u9875\u641c\u7d22\n   - \u4fa7\u8fb9\u680f\u641c\u7d22\u6846 (Ctrl+F) \u5e26\u81ea\u52a8\u8865\u5168\uff0c\u63d0\u793a\u8bbe\u7f6e\u540d\u79f0\uff0c\u5e76\u5728\u7edf\u4e00\u7684\u201c\u641c\u7d22\u7ed3\u679c\u201d\u9875\u4e2d\u540c\u65f6\u7b5b\u9009 \u56fe\u5f62\u3001\u7ec6\u8282 \u548c \u7cfb\u7edf\uff0c\u5e26\u6709 [\u56fe\u5f62]\u3001[\u7ec6\u8282]\u3001[\u7cfb\u7edf] \u6807\u7b7e\u548c\u53ef\u5b9e\u65f6\u64cd\u4f5c\u7684\u63a7\u4ef6\u3002\n   - \u6e05\u7a7a\u641c\u7d22\u6846\u3001\u70b9\u51fb x \u6216\u6309 Esc \u5373\u53ef\u9000\u51fa\u641c\u7d22\u5e76\u56de\u5230\u4e4b\u524d\u7684\u6807\u7b7e\u9875\u3002\n\n4. \u81ea\u5b9a\u4e49\u6ed1\u5757\u4e0e\u6062\u590d\u7684\u653e\u5927\u6bd4\u4f8b\n   - \u7ec6\u8282\u9875\u4e2d\u4e3a \u9510\u5316\uff080% \u5173\u95ed\u5230 100%\uff0c\u4ee5 10% \u4e3a\u6b65\u957f\uff09\u548c \u66dd\u5149\uff08-1.00 \u5230 +1.00 EV\uff0c\u4ee5 0.25 \u4e3a\u6b65\u957f\uff09\u63d0\u4f9b\u4e0e\u4e3b\u9898\u5339\u914d\u7684\u81ea\u5b9a\u4e49\u6ed1\u5757\uff0c\u5404\u5e26\u4e00\u4e2a Profile \u5207\u6362\u6309\u94ae\u3002\n   - \u5728 \u8d85\u5206\u8d28\u91cf \u548c\u542f\u52a8\u7f29\u653e\u4e2d\u6062\u590d\u4e86 Ultra Quality (0.77x) \u548c Ultra Performance (0.33x)\uff0c\u5e76\u6269\u5145\u4e86 FSR/\u653e\u5927\u5668\u6bd4\u4f8b\u7684\u63d0\u793a\u8bf4\u660e\u3002\n\n5. \u4fee\u6539\u9879\u8ffd\u8e2a\u4e0e\u5206\u9875\u91cd\u7f6e\n   - \u5df2\u66f4\u6539\u7684\u8bbe\u7f6e\u4f1a\u663e\u793a\u5f3a\u8c03\u8272\u5706\u70b9\u548c\u7740\u8272\u6807\u7b7e\uff0c\u56fe\u5f62\u3001\u7ec6\u8282\u548c\u7cfb\u7edf\u6807\u7b7e\u9875\u663e\u793a\u5b9e\u65f6\u4fee\u6539\u8ba1\u6570\uff0c\u542f\u52a8\u680f\u4e2d\u8fd8\u6709 [n \u9879\u81ea\u5b9a\u4e49\u8c03\u6574] \u5fbd\u7ae0\u3002\n   - \u53f3\u4e0a\u89d2\u7684 \u91cd\u7f6e\u6b64\u9875 \u6309\u94ae\u5728\u786e\u8ba4\u540e\uff0c\u53ea\u628a\u8be5\u6807\u7b7e\u9875\u7684\u8bbe\u7f6e\u6062\u590d\u4e3a\u9ed8\u8ba4\u503c\u3002\n\n6. \u5f00\u59cb\u9875\u5347\u7ea7\u3001\u81ea\u5b9a\u4e49\u914d\u7f6e\u69fd\u4e0e\u81ea\u52a8\u5907\u4efd\n   - \u6269\u5145\u7684 \u2605 Ultra \u2014 \u6ee1\u914d\u7535\u8111\u3001\u9ad8\u7aef \u2014 Series X \u548c \u5165\u95e8 \u2014 Series S \u9884\u8bbe\u5361\u7247\uff1b\u786c\u4ef6\u5361\u7247\u4e0a\u6709\u5b9e\u65f6\u7740\u8272\u5668\u7f13\u5b58\u5927\u5c0f (GB) \u548c\u5df2\u542f\u7528\u6a21\u7ec4\u8ba1\u6570\uff1b\u8fd8\u6709\u6e38\u620f\u6587\u4ef6\u5939\u548c\u5b58\u6863/\u6570\u636e\u7684\u5feb\u6377\u6253\u5f00\u6309\u94ae\u3002\n   - \u4e24\u4e2a\u6301\u4e45\u7684\u81ea\u5b9a\u4e49\u914d\u7f6e\u69fd\uff08\u5b58\u6863\u69fd 1 \u548c\u5b58\u6863\u69fd 2\uff0c\u4fdd\u5b58\u5728 profiles.json \u4e2d\uff09\uff0c\u4e00\u952e\u5207\u6362\u6574\u5957\u8bbe\u7f6e\u3002\n   - \u6bcf\u6b21\u542f\u52a8\u524d\u81ea\u52a8\u6eda\u52a8\u5907\u4efd\u5b58\u6863\uff08data\\<title id>\\auto-backups\\\uff0c\u4fdd\u7559\u6700\u65b0\u7684 3 \u4efd\uff09\u3002\n\n7. \u952e\u76d8\u5feb\u6377\u952e\u3001? \u64cd\u4f5c \u4e0e \u5f00\u5173\u53c2\u8003\n   - \u5f00\u59cb\u6e38\u620f - F5 \u542f\u52a8\u6309\u94ae\uff1b1-6\uff08\u6216\u5c0f\u952e\u76d8 1-6\uff09\u8df3\u8f6c\u6807\u7b7e\u9875\uff1bCtrl+Tab \u5faa\u73af\u5207\u6362\u6807\u7b7e\u9875\uff1bF5 \u6216 Ctrl+Enter \u542f\u52a8\uff1bEsc \u79bb\u5f00\u6587\u672c\u6846\u6216\u6e05\u9664\u641c\u7d22\u3002\n   - \u7cfb\u7edf\u9875\u7684 ? \u64cd\u4f5c \u6309\u94ae\u4f1a\u6253\u5f00\u4e0e\u4e3b\u9898\u5339\u914d\u7684 v2026.12.09.2 \u952e\u76d8\u3001\u9f20\u6807\u3001jaxe \u6309\u952e\u548c\u542f\u52a8\u5668\u5feb\u6377\u952e\u6307\u5357\uff0c\u5e76\u5e26\u6709\u4e00\u952e\u6253\u5f00 bindings.ini \u7684\u6309\u94ae\u3002\n   - \u7cfb\u7edf\u9875\u7684\u9f7f\u8f6e \u5f00\u5173 \u6309\u94ae\u5217\u51fa\u542f\u52a8\u5668\u5df2\u77e5\u7684\u6bcf\u4e2a JAXE_ \u5f00\u5173\uff0c\u5305\u542b\u5176\u539f\u59cb\u9ed8\u8ba4\u503c\u3001\u4e0b\u6b21\u542f\u52a8\u7684\u503c\u548c\u4f5c\u7528\uff1b\u63d2\u5165\u5f00\u5173 \u4f1a\u628a\u5b83\u52a0\u5165\u9ad8\u7ea7\u5f00\u5173\u3002\u9ad8\u7ea7\u5f00\u5173\u8f93\u5165\u6846\u4e5f\u4f1a\u4e3a\u7b2c\u4e00\u9879\u63d0\u793a\u5f00\u5173\u540d\u79f0\u3002\n\n8. \u53cc\u89c6\u56fe\u66f4\u65b0\u65e5\u5fd7\u4e0e\u5de5\u5177\u9875\u6253\u78e8\n   - \u5728 Launcher Mods \u4e0e Official Release \u8bf4\u660e\u4e4b\u95f4\u5207\u6362\uff08\u672c\u5730\u8bfb\u53d6\uff0c\u6216\u4ece\u9879\u76ee\u4ed3\u5e93\u83b7\u53d6\uff0c\u5e76\u5e26\u79bb\u7ebf\u56de\u9000\uff09\u3002\n   - \u66f4\u5bbd\u7684 176 x 42 \u5de5\u5177\u6309\u94ae\uff0c\u957f\u6807\u7b7e\u4e0d\u4f1a\u88ab\u622a\u65ad\uff0c\u5e76\u5728\u5e95\u90e8\u7559\u8db3\u6eda\u52a8\u7a7a\u767d\uff0c\u907f\u5f00\u542f\u52a8\u680f\u3002
tool.Copy Launch Info|\u590d\u5236\u542f\u52a8\u4fe1\u606f
tooldesc.Copy Launch Info|\u5c06\u68c0\u6d4b\u5230\u7684 GPU/\u663e\u5b58\u3001\u5f53\u524d\u914d\u7f6e\u3001\u5206\u8fa8\u7387\u3001\u8d85\u5206\u548c JAXE_* \u5f00\u5173\u590d\u5236\u5230\u526a\u8d34\u677f\uff0c\u4fbf\u4e8e\u6392\u67e5\u95ee\u9898\u3002
msg.launchInfoCopied|\u542f\u52a8\u4fe1\u606f\u5df2\u590d\u5236\u5230\u526a\u8d34\u677f\uff01
'@
foreach ($ZhSP2Ln in ($ZhSP2Data -split "`r?`n")) { if ($ZhSP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangZhS][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
$ZhTData = @'
nav.Play|\u958b\u59cb
nav.Graphics|\u5716\u5f62
nav.Detail|\u7d30\u7bc0
nav.System|\u7cfb\u7d71
nav.Tools|\u5de5\u5177
nav.Changelog|\u66f4\u65b0\u65e5\u8a8c
btn.play|\u958b\u59cb\u904a\u6232 - F5
btn.resetTab|\u91cd\u8a2d\u6b64\u9801
btn.controls|? \u64cd\u4f5c
btn.switches|\u958b\u95dc
footer.launchWith|\u555f\u52d5\u53c3\u6578
footer.tweak|\u9805\u81ea\u8a02\u8abf\u6574
footer.tweaks|\u9805\u81ea\u8a02\u8abf\u6574
search.placeholder|\u641c\u5c0b\u8a2d\u5b9a...
search.title|\u641c\u5c0b\u7d50\u679c
search.none|\u6c92\u6709\u7b26\u5408\u641c\u5c0b\u689d\u4ef6\u7684\u8a2d\u5b9a\u3002
search.found.one|\u5728\u5716\u5f62\u3001\u7d30\u7bc0\u548c\u7cfb\u7d71\u4e2d\u627e\u5230 {0} \u9805\u8a2d\u5b9a\u3002\u6b64\u8655\u7684\u8b8a\u66f4\u5373\u6642\u751f\u6548\u3002
search.found.many|\u5728\u5716\u5f62\u3001\u7d30\u7bc0\u548c\u7cfb\u7d71\u4e2d\u627e\u5230 {0} \u9805\u8a2d\u5b9a\u3002\u6b64\u8655\u7684\u8b8a\u66f4\u5373\u6642\u751f\u6548\u3002
slot.Load|\u8b80\u53d6
slot.Save|\u5132\u5b58
slot.word|\u5b58\u6a94\u69fd
slot.load3|\u8b80\u53d6 \u5b58\u6a94\u69fd 3
slot.save3|\u5132\u5b58 \u5b58\u6a94\u69fd 3
slot.load4|\u8b80\u53d6 \u5b58\u6a94\u69fd 4
slot.save4|\u5132\u5b58 \u5b58\u6a94\u69fd 4
play.gameFolder|\u904a\u6232\u8cc7\u6599\u593e
play.browse|\u700f\u89bd...
play.openGame|\u958b\u555f\u904a\u6232\u8cc7\u6599\u593e
play.openSaves|\u958b\u555f\u5b58\u6a94/\u8cc7\u6599
play.profile|\u8a2d\u5b9a\u6a94
play.detect|\u5075\u6e2c\u6b64\u96fb\u8166\u7684\u6700\u4f73\u8a2d\u5b9a
play.tune|\u4f9d\u6b64\u5e40\u7387\u8abf\u6821\uff08\u6703\u57f7\u884c\u904a\u6232\uff09
play.tuneNote|\u8abf\u6821\u6703\u57f7\u884c\u57fa\u6e96\u6e2c\u8a66\uff1a\u904a\u6232\u6703\u81ea\u52d5\u91cd\u65b0\u555f\u52d5\u591a\u6b21\uff08\u6700\u9577 25 \u5206\u9418\uff09\u3002
play.prof.High end|\u9ad8\u968e \u2014 Series X\n\u904a\u6232\u5b8c\u6574\u7d30\u7bc0\u8207\u5149\u7dda\u8ffd\u8e64\uff0c1080p\uff0cFSR 4 \u539f\u751f\u5c3a\u5bf8\uff08\u50c5\u6297\u92f8\u9f52\uff09\uff0c60 fps \u4e0a\u9650\u3002\u9069\u7528\u65bc 12 GB+ \u986f\u793a\u5361\u300124 GB+ \u8a18\u61b6\u9ad4\u3002
play.prof.Low end|\u5165\u9580 \u2014 Series S\n1080p\uff0cFSR Performance\uff08\u534a\u5c3a\u5bf8\uff09\uff0c60 fps\uff0c\u964d\u4f4e\u4e16\u754c\u7d30\u7bc0\u3001\u9670\u5f71\u548c\u6750\u8cea\u8a18\u61b6\u9ad4\u3002\u9069\u7528\u65bc 8 GB+ \u986f\u793a\u5361 / 16 GB+ \u8a18\u61b6\u9ad4\u3002
play.prof.Ultra|\u2605 Ultra \u2014 \u6eff\u914d\u96fb\u8166\nSeries X \u5168\u958b\uff1a1440p\uff0cFSR Ultra Quality (0.77x)\uff0c60 fps\uff0c\u5b8c\u6574\u5149\u7dda\u8ffd\u8e64\u8207\u8d85\u9ad8\u7d30\u7bc0\u3002\u5efa\u8b70 16 GB+ \u986f\u793a\u8a18\u61b6\u9ad4 / 32 GB+ \u8a18\u61b6\u9ad4\u3002
page.Play.title|\u958b\u59cb
page.Play.sub|\u4f60\u7684\u96fb\u8166\u3001\u904a\u6232\u8cc7\u6599\u593e\u548c\u8a2d\u5b9a\u6a94\u3002
page.Graphics.title|\u5716\u5f62
page.Graphics.sub|\u758a\u52a0\u5728\u8a2d\u5b9a\u6a94\u4e4b\u4e0a\uff08'Profile' \u6cbf\u7528\u8a2d\u5b9a\u6a94\u7684\u9078\u64c7\uff09\u3002
page.Detail.title|\u7d30\u7bc0
page.Detail.sub|\u904a\u6232\u81ea\u5e36\u7684\u756b\u9762\u8a2d\u5b9a\uff0c\u758a\u52a0\u5728\u8a2d\u5b9a\u6a94\u4e4b\u4e0a\uff08'Profile' \u6cbf\u7528\u8a2d\u5b9a\u6a94\u7684\u503c\uff09\u3002
page.System.title|\u7cfb\u7d71
page.System.sub|\u8996\u7a97\u3001\u64cd\u4f5c\u548c\u9032\u968e\u958b\u95dc\u3002
page.Tools.title|\u5de5\u5177
page.Tools.sub|\u8457\u8272\u5668\u3001\u5b58\u6a94\u3001\u8a18\u9304\u6a94\u548c\u66f4\u65b0\u3002
page.Changelog.title|\u66f4\u65b0\u65e5\u8a8c
page.Changelog.sub|\u81ea\u8a02\u555f\u52d5\u5668\u76f8\u8f03\u539f\u7248 jaxe \u7684\u6539\u9032
lbl.Console|\u4e3b\u6a5f\u8a2d\u5b9a\u6a94
lbl.Resolution|\u89e3\u6790\u5ea6
lbl.Upscaler|\u8d85\u89e3\u6790
lbl.FsrVersion|FSR \u7248\u672c
lbl.UpscaleQuality|\u8d85\u89e3\u6790\u54c1\u8cea
lbl.Ultrawide|\u8d85\u5bec\u87a2\u5e55
lbl.FrameRate|\u5e40\u7387\u4e0a\u9650
lbl.FrameGen|\u5e40\u751f\u6210
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|\u4e32\u6d41\u8a18\u61b6\u9ad4
lbl.CrashFix|AMD \u5d29\u6f70\u4fee\u6b63
lbl.D_texture_detail|\u6750\u8cea
lbl.D_texture_streaming_quality|\u6750\u8cea\u4e32\u6d41
lbl.D_lod_scale|\u4e16\u754c\u7d30\u7bc0 (LOD)
lbl.D_grass_lod|\u8349\u5730\u7d30\u7bc0
lbl.D_small_cull_threshold|\u5c0f\u578b\u7269\u4ef6
lbl.D_directional_shadow_quality|\u9670\u5f71
lbl.D_reflection_quality|\u53cd\u5c04
lbl.D_global_illumination_quality|\u5168\u57df\u5149\u7167
lbl.D_volumetrics_quality|\u9ad4\u7a4d\u9727\u8207\u96f2
lbl.D_particle_quality|\u7c92\u5b50
lbl.D_hair_gpu_memory_budget|\u6bdb\u9aee
lbl.D_rt_directional_shadows|\u5149\u8ffd\u592a\u967d\u9670\u5f71
lbl.D_rt_dynamic_shadows|\u5149\u8ffd\u52d5\u614b\u9670\u5f71
lbl.D_motion_blur|\u52d5\u614b\u6a21\u7cca
lbl.Vignette|\u6697\u89d2
lbl.DepthOfField|\u666f\u6df1
lbl.D_upscaler_sharpening|\u92b3\u5316
lbl.D_exposure|\u66dd\u5149\uff08\u4eae\u5ea6\uff09
lbl.Theme|\u4e3b\u984c
lbl.Language|\u8a9e\u8a00
lbl.UiScale|\u4ecb\u9762\u7e2e\u653e
lbl.AutoHideHelp|\u81ea\u52d5\u96b1\u85cf\u8aaa\u660e\u5217
lbl.ShowUltraPill|\u986f\u793a Ultra PC \u6309\u9215
help.ShowUltraPill|Off\uff08\u9810\u8a2d\uff09\uff1a\u5716\u5f62 > \u4e3b\u6a5f\u8a2d\u5b9a\u6a94\u50c5\u4fdd\u7559 Profile\u3001Series X \u8207 Series S\u3002On\uff1a\u5728\u4e3b\u6a5f\u8a2d\u5b9a\u6a94\u4e2d\u65b0\u589e\u7d14\u8996\u89ba\u7684 \u2605 Ultra PC \u6309\u9215\uff08\u5e95\u5c64\u4ecd\u4ee5\u539f\u751f Series X \u6a21\u5f0f\u57f7\u884c\uff09\u3002
lbl.Window|\u8996\u7a97
lbl.Controls|\u64cd\u63a7\u65b9\u5f0f
lbl.Prompts|\u6309\u9375\u5716\u793a
lbl.FirstPerson|\u7b2c\u4e00\u4eba\u7a31\u8996\u89d2
lbl.Overlay|\u555f\u52d5\u6642\u986f\u793a F9 \u9762\u677f
lbl.Compile|\u904a\u6232\u4e2d\u7de8\u8b6f\u8457\u8272\u5668
lbl.CompileThreads|\u8457\u8272\u5668\u7de8\u8b6f\u57f7\u884c\u7dd2\u6578
lbl.ModMenu|Mod \u9078\u55ae (VISE, F5)
lbl.Coop|\u5408\u4f5c\u9023\u7dda (F6)
lbl.Intro|\u958b\u5834\u5f71\u7247
lbl.Ultimate|\u7d42\u6975\u7248
lbl.Mods|Mods\uff08mods \u8cc7\u6599\u593e\uff09
lbl.CrashData|\u5d29\u6f70\u8cc7\u6599
lbl.Extra|\u9032\u968e\u958b\u95dc
msg.resetTab|\u5c07\u6b64\u9801\u6240\u6709\u8a2d\u5b9a\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\uff1f
msg.resetAll|\u5c07\u6240\u6709\u555f\u52d5\u5668\u8a2d\u5b9a\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\uff1f\uff08\u904a\u6232\u8cc7\u6599\u593e\u3001\u5feb\u53d6\u8cc7\u6599\u593e\u548c\u4e3b\u984c\u4fdd\u6301\u4e0d\u8b8a\u3002\uff09
msg.resetAllDone|\u6240\u6709\u555f\u52d5\u5668\u8a2d\u5b9a\u5df2\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\u3002
msg.slotSaved|\u5df2\u5c07\u76ee\u524d\u7684\u9078\u64c7\u5132\u5b58\u5230\u5b58\u6a94\u69fd {0}\u3002
msg.slotLoaded|\u5df2\u8b80\u53d6\u5b58\u6a94\u69fd {0}\u3002
msg.slotEmpty|\u5b58\u6a94\u69fd {0} \u662f\u7a7a\u7684\u3002\u8acb\u5148\u4f9d\u559c\u597d\u8a2d\u5b9a\u597d\uff0c\u518d\u9ede\u64ca\u300c\u5132\u5b58 \u5b58\u6a94\u69fd {0}\u300d\u3002
msg.slotFail|\u7121\u6cd5\u5132\u5b58\u5b58\u6a94\u69fd\uff1a{0}
ui.close|\u95dc\u9589
ctl.title|\u64cd\u4f5c - \u9375\u76e4\u3001\u6ed1\u9f20\u8207\u5feb\u901f\u9375
ctl.open|\u958b\u555f bindings.ini
'@
foreach ($ZhTLn in ($ZhTData -split "`r?`n")) { if ($ZhTLn -match '^([^|]+)\|(.*)$') { $i18n[$LangZhT][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Traditional Chinese Part 2: help texts, Tools, Controls guide, Switches and Launcher Mods changelog.
$ZhTP2Data = @'
help.Console|\u904a\u6232\u8a8d\u70ba\u81ea\u5df1\u57f7\u884c\u5728\u4ec0\u9ebc\u4e3b\u6a5f\u4e0a\u3002Series X\uff1a\u5b8c\u6574\u7d30\u7bc0\uff0812 GB+ \u986f\u793a\u5361\u300124 GB+ \u8a18\u61b6\u9ad4\uff09\u3002Series S\uff1a\u4f7f\u7528\u8f03\u5c11\u8a18\u61b6\u9ad4\u8207 GPU \u6642\u9593\uff088 GB+ \u986f\u793a\u5361\u300116 GB+ \u8a18\u61b6\u9ad4\uff09\u3002Ultra\uff08\u9802\u898f PC\uff09\uff1a\u62c9\u5230\u6700\u9ad8\u7684 Series X\uff0816 GB+ \u986f\u793a\u8a18\u61b6\u9ad4\u300132 GB+ \u8a18\u61b6\u9ad4\uff09\u3002\u6240\u6709\u9078\u9805\u4e0b\u5149\u7dda\u8ffd\u8e64\u90fd\u4fdd\u6301\u958b\u555f\uff1a\u904a\u6232\u7684\u5149\u7167\u9700\u8981\u5b83\u3002\nProfile\uff1aHigh end \u6216 Ultra \u7528 X\uff0cLow end \u7528 S\u3002\u4e0b\u6b21\u555f\u52d5\u6642\u751f\u6548\u3002
help.Resolution|\u904a\u6232\u6e32\u67d3\u756b\u9762\u548c HUD \u6240\u7528\u7684\u5c3a\u5bf8\u3002\nGame\uff1a\u904a\u6232\u81ea\u8eab\u7684\u5c3a\u5bf8\uff08Series X \u4e0a\u70ba 4K\uff09\u3002\u5c3a\u5bf8\u8d8a\u5c0f\u8d8a\u5feb\u3002Monitor\uff1a\u672c\u87a2\u5e55\u7684\u5c3a\u5bf8\uff081440p \u87a2\u5e55\u5373 1440p\uff0c\u6700\u9ad8 4K\uff09\u3002Profile\uff1aHigh end \u7528 Monitor\uff0cLow end \u7528 1080p\u3002
help.Upscaler|\u628a\u6e32\u67d3\u756b\u9762\u653e\u5927\u5230\u8f38\u51fa\u5c3a\u5bf8\u6240\u7528\u7684\u65b9\u5f0f\u3002\nGame\uff1a\u904a\u6232\u5167\u5efa\u7684 FSR\u3002FSR\uff1aRX 9000 \u7cfb\u5217\u7528 AMD FSR 4 (ML)\uff0cRX 6000/7000\u3001NVIDIA \u548c Intel \u986f\u793a\u5361\u7528 FSR 3.1\u3002XeSS\uff1aIntel XeSS\uff08\u5728 Intel Arc \u4e0a\u6700\u92b3\u5229\uff0c\u4efb\u4f55\u986f\u793a\u5361\u90fd\u80fd\u57f7\u884c\uff09\u3002Off\uff1a\u539f\u751f\u8f38\u51fa\uff0c\u4e0d\u505a\u653e\u5927\u3002\n\u5e40\u751f\u6210\u9700\u8981 FSR \u6216 XeSS\u3002
help.UpscaleQuality|FSR \u6216 XeSS \u653e\u5927\u4e4b\u524d\u7684\u5167\u90e8\u6e32\u67d3\u89e3\u6790\u5ea6\u6bd4\u4f8b\uff1a\n- Native (1.0x)\uff1a\u5b8c\u6574\u8f38\u51fa\u89e3\u6790\u5ea6\uff08\u50c5\u6297\u92f8\u9f52\u2014\u756b\u9762\u6700\u92b3\u5229\uff0cGPU \u958b\u92b7\u6700\u9ad8\uff09\n- Ultra Quality (0.77x / 1.3x \u7e2e\u653e)\uff1a\u63a5\u8fd1\u539f\u751f\u7684\u6e05\u6670\u5ea6\uff0c\u5e40\u6578\u7565\u6709\u63d0\u5347\n- Quality (0.67x / 1.5x \u7e2e\u653e)\uff1a\u6bcf\u8ef8 2/3\uff081440p -> 960p\uff0c4K -> 1440p\uff09\u2014\u6700\u4f73\u5e73\u8861\n- Balanced (0.58x / 1.72x \u7e2e\u653e)\uff1a\u9762\u5c0d\u5403\u914d\u7f6e\u7684\u5834\u666f\u662f\u4e0d\u932f\u7684\u6298\u4e2d\n- Performance (0.50x / 2.0x \u7e2e\u653e)\uff1a\u6bcf\u8ef8\u4e00\u534a\u89e3\u6790\u5ea6\uff081080p -> 540p\uff0c4K -> 1080p\uff09\n- Ultra Performance (0.33x / 3.0x \u7e2e\u653e)\uff1a\u6bcf\u8ef8\u4e09\u5206\u4e4b\u4e00\u2014\u5e40\u6578\u6700\u9ad8\uff0c\u756b\u9762\u6700\u8edf\n\u50c5\u5728\u653e\u5927\u5668\u8a2d\u70ba FSR \u6216 XeSS \u6642\u751f\u6548\u3002Profile \u9810\u8a2d\uff1aHigh end \u5728 1080p \u4e0b\u7528 Native\uff0c\u9ad8\u65bc 1080p \u7528 Quality\uff1bLow end \u7528 Performance\u3002
help.FsrVersion|\u9078\u64c7 FSR \u653e\u5927\u548c FSR 2x \u5e40\u751f\u6210\u6240\u4f7f\u7528\u7684 AMD FidelityFX Super Resolution \u7248\u672c\u3002\nAuto\uff1aRX 9000 \u986f\u793a\u5361\u7528 FSR 4\uff0c\u5176\u4ed6\u986f\u793a\u5361\u7528 FSR 3.1\u3002\u5728 RX 9000 \u4e0a\u9078 3.1 \u6703\u5f37\u5236\u8d70\u66f4\u8f15\u91cf\u7684\u89e3\u6790\u8457\u8272\u5668\u8def\u5f91\uff0c\u9069\u5408\u60f3\u7528 ML \u91cd\u5efa\u63db\u53d6\u66f4\u9ad8\u5e40\u6578\u7684\u60c5\u6cc1\u3002
help.FrameRate|\u5e40\u7387\u4e0a\u9650\u3002\u904a\u6232\u5728\u4efb\u4f55\u5e40\u7387\u4e0b\u90fd\u4ee5\u6b63\u5e38\u901f\u5ea6\u57f7\u884c\uff08\u5176\u8a08\u6642\u5668\u8ddf\u96a8\u771f\u5373\u6642\u9593\uff09\u3002\n60\uff1a\u9810\u8a2d\u3002Uncapped\uff1a\u96fb\u8166\u80fd\u8dd1\u591a\u5feb\u5c31\u591a\u5feb\u300230 game, 60 shown\uff1a\u904a\u6232\u4ee5 30 \u5e40\u57f7\u884c\uff0c\u518d\u7528 FSR \u5e40\u751f\u6210\u88dc\u5230 60\uff08\u914d\u7f6e\u8f03\u5f31\u7684\u96fb\u8166\u4e0a\u66f4\u6d41\u66a2\uff09\u3002\nProfile\uff1a60\u3002
help.FrameGen|\u5728\u904a\u6232\u81ea\u8eab\u7684\u5e40\u4e4b\u9593\u63d2\u5165\u984d\u5916\u751f\u6210\u7684\u5e40\uff1a\u52d5\u4f5c\u66f4\u6d41\u66a2\uff0c\u4f46\u4e0d\u6703\u52a0\u5feb\u904a\u6232\u901f\u5ea6\u6216\u964d\u4f4e\u8f38\u5165\u5ef6\u9072\u3002\u771f\u5be6\u5e40\u6578\u7d04 40 fps \u4ee5\u4e0a\u518d\u7528\uff0c\u4f4e\u65bc\u6b64\u6703\u7522\u751f\u62d6\u5f71\u3002\nFSR 2x / XeSS 2x\uff1a\u4efb\u4f55\u986f\u793a\u5361\u3002XeSS 3x / 4x\uff1a\u50c5\u9650 Intel Arc\uff08\u5176\u4ed6\u986f\u793a\u5361\u70ba 2x\uff09\u3002XeSS 3x / 4x (OptiScaler)\uff1a\u4efb\u4f55\u986f\u793a\u5361\uff0c\u7d93 OptiFG -> XeFG \u4e26\u914d\u5408 XeLL \u4f4e\u5ef6\u9072\uff08Insert \u958b\u555f\u9078\u55ae\uff09\u3002ANR 2x / 3x / 4x (OptiScaler)\uff1aApex Neural Rendering FG\uff0c\u6309\u9700\u4e0b\u8f09\uff0c\u4efb\u4f55\u986f\u793a\u5361\u3002\n\u653e\u5927\u5668\u70ba Game \u6642\u6703\u958b\u555f FSR\u3002\u6703\u95dc\u9589 Anti-Lag 2\u3002
help.AntiLag|AMD Radeon Anti-Lag 2\uff1a\u964d\u4f4e\u8f38\u5165\u5230\u756b\u9762\u4e4b\u9593\u7684\u5ef6\u9072\u3002\n\u50c5\u9650\u9a45\u52d5\u7a0b\u5f0f\u70ba 2024 \u5e74\u6216\u66f4\u65b0\u7248\u672c\u7684 AMD \u986f\u793a\u5361\uff08RX 6000 \u53ca\u4ee5\u4e0a\uff09\u3002\u53ef\u8207\u5e40\u751f\u6210 Off \u6216 FSR 2x \u642d\u914d\uff08\u8981\u7a69\u5b9a\u986f\u793a 60\uff1a\u5e40\u7387\u9078 '30 game, 60 shown' \u4e26\u642d\u914d\u5e40\u751f\u6210 FSR 2x\uff09\uff1b\u4e0d\u9069\u7528\u65bc XeSS\u3001ANR \u6216 OptiScaler \u5e40\u751f\u6210\u3002
help.CrashFix|\u4fee\u5fa9\u90e8\u5206 AMD \u986f\u793a\u5361\u9032\u5165\u904a\u6232\u4e16\u754c\u5e7e\u79d2\u5f8c\u51fa\u73fe 'device removed' \u5d29\u6f70\u7684\u554f\u984c\uff08\u4e3b\u8981\u662f RX 6000\uff1bRX 9000 \u5728\u69cd\u5e97\u8655\u4e5f\u6709\u6539\u5584\uff09\u3002\nAuto\uff1aRX 6000 \u958b\u555f\u3002On\uff1a\u6240\u6709 AMD \u986f\u793a\u5361\uff1a\u5982\u679c\u904a\u6232\u5728\u69cd\u5e97\u3001\u6f5b\u6c34\u6216\u9776\u5834\u5d29\u6f70\u5c31\u9078\u5b83\uff08\u5728 RX 9000 \u4e0a\u53ef\u80fd\u5c0e\u81f4\u9670\u5f71\u9583\u720d\uff09\u3002\u8b8a\u66f4\u5f8c\u7684\u9996\u6b21\u555f\u52d5\u6703\u91cd\u65b0\u7de8\u8b6f\u8457\u8272\u5668\u3002Off\uff1a\u50c5\u5728\u5b83\u5f15\u767c\u554f\u984c\u6642\u4f7f\u7528\u3002\u5c0d NVIDIA \u548c Intel \u7121\u6548\u3002
help.CompileThreads|\u7528\u591a\u5c11\u500b CPU \u57f7\u884c\u7dd2\u7de8\u8b6f\u8457\u8272\u5668\uff08\u9996\u6b21\u555f\u52d5\u548c\u904a\u6232\u904e\u7a0b\u4e2d\uff09\u3002Auto\uff1aCPU \u7684 3/4\uff08\u5c0f CPU \u914d Low end \u6642\u70ba\u4e00\u534a\uff09\u3002Max\uff1a\u5168\u90e8\uff08\u9996\u6b21\u555f\u52d5\u6700\u5feb\uff09\u3002Fewer\uff1a\u4e00\u534a\u3002Few\uff1a\u56db\u5206\u4e4b\u4e00\u3002\n\u5982\u679c\u5728\u7de8\u8b6f\u8457\u8272\u5668\u6642\u5d29\u6f70\uff08\u8a18\u9304\u6a94\u4e2d\u51fa\u73fe amdxc64\uff09\uff1a\u8a66\u8a66 Fewer\u3002
help.Coop|\u96d9\u4eba\u5408\u4f5c\uff0c\u5be6\u9a57\u6027\u529f\u80fd\u3002On\uff1a\u904a\u6232\u4e2d\u6309 F6 \u958b\u555f\u5408\u4f5c\u9078\u55ae\uff1a\u4e00\u540d\u73a9\u5bb6\u505a\u4e3b\u6a5f\uff0c\u53e6\u4e00\u540d\u7528\u4e3b\u6a5f\u4f4d\u5740\u52a0\u5165\uff08\u540c\u4e00\u7db2\u8def\uff0c\u6216 Hamachi\u3001ZeroTier \u7b49 VPN\uff1b\u4e3b\u6a5f\u9700\u958b\u653e UDP \u57e0 7790\uff09\u3002\n\u5169\u4f4d\u73a9\u5bb6\u9700\u4f7f\u7528\u540c\u4e00\u7248\u672c\u3002\u5176\u9762\u677f\u5728 Borderless \u6216 Windowed \u4e0b\u986f\u793a\u5728\u904a\u6232\u4e0a\u65b9\uff0cFullscreen \u4e0b\u4e0d\u986f\u793a\u3002\u4efb\u52d9\u66ab\u4e0d\u540c\u6b65\u3002
help.DepthOfField|\u904a\u6232\u7684\u666f\u6df1\u6548\u679c\uff08\u5728\u7784\u6e96\u3001\u904e\u5834\u52d5\u756b\u548c\u624b\u6a5f\u76f8\u6a5f\u4e2d\uff0c\u5c0d\u7126\u7269\u4ef6\u5468\u570d\u7684\u80cc\u666f\u6216\u524d\u666f\u6703\u88ab\u865b\u5316\uff09\u3002\u9810\u8a2d Off\uff1a\u4e00\u5207\u90fd\u6e05\u6670\u3002\u8b8a\u66f4\u6703\u4e00\u6b21\u6027\u91cd\u65b0\u7de8\u8b6f\u5c11\u91cf\u8457\u8272\u5668\uff08\u5e7e\u79d2\u9418\uff09\u3002
help.Window|Borderless\uff1a\u92ea\u6eff\u87a2\u5e55\u4e14\u4e0d\u6539\u8b8a\u986f\u793a\u6a21\u5f0f\uff08\u6700\u9069\u5408 Alt+Tab\uff09\u3002Fullscreen\uff1a\u7368\u4f54\u87a2\u5e55\u3002Windowed\uff1a\u666e\u901a\u8996\u7a97\u3002\nBorderless (No Signal fix)\uff1a\u50c5\u7528\u65bc\u5728\u904a\u6232\u4e2d\u6703\u9ed1\u756b\u9762\uff08'No Signal'\uff09\u7684 240Hz+ \u87a2\u5e55\uff1a\u8b93 Windows \u6301\u7e8c\u5408\u6210\u756b\u9762\uff08\u7565\u4e0d\u6d41\u66a2\uff09\u3002
help.Controls|Auto\uff1a\u6ed1\u9f20\u9375\u76e4 1:1 \u7784\u6e96\uff0c\u76f4\u5230\u4f7f\u7528\u63a7\u5236\u5668\u70ba\u6b62\u3002Mouse and keyboard\uff1a\u59cb\u7d42\u4f7f\u7528\u6ed1\u9f20\u9375\u76e4\u3002Controller only\uff1a\u95dc\u9589\u6ed1\u9f20\u9375\u76e4\u3002\nF10 > Controls \u53ef\u5728\u904a\u6232\u4e2d\u91cd\u65b0\u7d81\u5b9a\u6309\u9375\u3002
help.Overlay|\u555f\u52d5\u6642\u5c31\u986f\u793a F9 \u6548\u80fd\u9762\u677f\uff08\u5e40\u7387\u3001\u653e\u5927\u5668\u3001\u5e40\u751f\u6210\u3001RT\u3001Anti-Lag\u3001\u8a18\u61b6\u9ad4\uff09\u3002\u7121\u8ad6\u5982\u4f55\uff0c\u904a\u6232\u4e2d\u90fd\u53ef\u7528 F9 \u5207\u63db\u3002
help.Compile|\u904a\u6232\u904e\u7a0b\u4e2d\u7b2c\u4e00\u6b21\u9047\u5230\u7684\u8457\u8272\u5668\u3002\nSmooth\uff08\u9810\u8a2d\uff09\uff1a\u4e0d\u7b49\u5f85\uff1b\u7269\u4ef6\u53ef\u80fd\u665a\u4e9b\u624d\u51fa\u73fe\uff0c\u5076\u767c\u7684\u4e00\u6b21\u6027\u6548\u679c\uff08\u81c9\u3001\u982d\u9aee\uff09\u5728\u91cd\u65b0\u8655\u7406\u524d\u53ef\u80fd\u986f\u793a\u7570\u5e38\u3002\nComplete\uff1a\u904a\u6232\u6703\u7b49\u5f85\u5b83\uff1a\u4e0d\u6703\u7f3a\u6771\u897f\uff0c\u4f46\u5728\u6240\u6709\u8457\u8272\u5668\u7de8\u8b6f\u5b8c\u4e4b\u524d\u6703\u5361\u9813\uff08\u5efa\u8b70\u5148\u7528 \u5de5\u5177 > \u7de8\u8b6f\u8457\u8272\u5668\uff09\u3002
help.Theme|\u6b64\u555f\u52d5\u5668\u4ee5\u53ca\u904a\u6232 F10 \u9078\u55ae\u548c F9 \u9762\u677f\u7684\u914d\u8272\u3002\nPurple\uff1a\u9713\u8679\u591c\u8272\u8207\u68d5\u6ada\u6a39\u526a\u5f71\u3002Red\uff1a\u9ed1\u7d05\u914d\u8272\uff0c\u5e36\u6de1\u6de1\u7684\u78b3\u7e96\u7dad\u6750\u8cea\u3002Midnight\uff1a\u677f\u5ca9\u6df1\u85cd\u8207\u96fb\u5149\u9752\uff0c\u5e36\u5fae\u9ede\u9663\u7db2\u683c\u3002Santos\uff1a\u77f3\u58a8\u7070\u8207\u7fe0\u7da0\uff0c\u5169\u5074\u6709\u6d1b\u8056\u90fd\u5929\u969b\u7dda\u526a\u5f71\u3002Gold\uff1a\u9ed1\u66dc\u77f3\u8207\u5962\u83ef\u91d1\uff0c\u5e36\u6de1\u6de1\u7684\u91d1\u8272\u5716\u6848\u3002Synth\uff1a\u5348\u591c\u7d2b\u7d05\u8207\u9713\u8679\u73ab\u7d05\uff0c\u5e36\u5fa9\u53e4\u7db2\u683c\u7dda\u3002Slate\uff1a\u4e7e\u6de8\u7684\u4e2d\u6027\u5de5\u4f5c\u5ba4\u7070\uff0c\u642d\u914d\u51b7\u9280\u8272\u9ede\u7db4\uff0c\u7121\u5716\u6848\u3002Red\u3001Santos \u548c Gold \u6703\u8b93\u904a\u6232\u9078\u55ae\u5448\u73fe\u6df1\u8272\u5916\u89c0 (JAXE_THEME red)\uff1b\u5176\u4ed6\u4e3b\u984c\u4fdd\u7559\u904a\u6232\u81ea\u5e36\u7684\u984f\u8272\u3002\u555f\u52d5\u5668\u6703\u7acb\u5373\u63db\u8272\uff0c\u7121\u9700\u91cd\u65b0\u555f\u52d5\u3002
help.AutoHideHelp|Off\uff08\u9810\u8a2d\uff09\uff1a\u8a2d\u5b9a\u9801\u5e95\u90e8\u7684\u8aaa\u660e\u5217\u59cb\u7d42\u53ef\u898b\u3002On\uff1a\u96b1\u85cf\u5e95\u90e8\u8aaa\u660e\u5217\uff0c\u76f4\u5230\u6ed1\u9f20\u61f8\u505c\u5728\u67d0\u500b\u8a2d\u5b9a\u9805\u4e0a\u3002
help.Language|\u555f\u52d5\u5668\u81ea\u8eab\u6587\u5b57\u7684\u8a9e\u8a00\uff1a\u6a19\u7c64\u9801\u3001\u6a19\u984c\u3001\u6a19\u7c64\u3001\u8aaa\u660e\u548c\u6309\u9215\u3002\u7acb\u5373\u751f\u6548\uff0c\u7121\u9700\u91cd\u65b0\u555f\u52d5\u3002\u5c1a\u7121\u7ffb\u8b6f\u7684\u6587\u5b57\u4ecd\u986f\u793a\u82f1\u6587\u3002
help.UiScale|\u7e2e\u653e\u6574\u500b\u555f\u52d5\u5668\u4ecb\u9762\uff08\u5b57\u578b\u3001\u884c\u9ad8\u3001\u5074\u908a\u6b04\u3001\u5361\u7247\u548c\u6309\u9215\uff09\uff0c\u9069\u914d 1080p\u30011440p \u6216 4K \u87a2\u5e55\u3002Auto \u6703\u96a8\u8996\u7a97\u5bec\u5ea6\u5e73\u6ed1\u7e2e\u653e\u3002
help.ModMenu|VISE \u6a21\u7d44\u9078\u55ae\u8207\u8173\u672c\u64f4\u5145\u5668\uff08\u7b2c\u4e09\u65b9\uff0cMIT \u6388\u6b0a\uff1b\u50c5\u4e0b\u8f09\u4e00\u6b21\uff09\u3002\u6309 F5 \u958b\u555f\u3002\u5167\u542b 3 \u500b\u6346\u7d81\u7684 Luau \u6a21\u7d44\uff0c\u4f4d\u65bc bin\\scripts\uff08\u6bcf 5 \u5206\u9418 Autosave\u3001EarnedIt \u6210\u5c31\u3001\u9577\u6905/\u6905\u5b50\u4e0a\u7684 Nap Mod\uff1b\u5de5\u5177 > \u958b\u555f VISE \u8173\u672c\u8cc7\u6599\u593e\uff09\u3002\u50c5\u9650\u96e2\u7dda\u55ae\u4eba\u904a\u6232\u3002\nOff\uff1a\u5b8c\u5168\u4e0d\u8f09\u5165\u3002
help.Ultrawide|\u4ee5\u8d85\u5bec\u5c3a\u5bf8\u6e32\u67d3\uff0c\u4e26\u4f7f\u7528\u6b63\u78ba\u7684\u8996\u91ce\u548c HUD\uff08\u514d\u8cbb\u7684\u793e\u7fa4\u6a21\u7d44\uff0c\u5f9e\u4f5c\u8005\u8655\u4e0b\u8f09\u4e00\u6b21\uff09\u3002\nAuto\uff1a\u4f7f\u7528\u672c\u87a2\u5e55\u81ea\u8eab\u7684\u5c3a\u5bf8\uff08\u50c5\u7576\u6bd4 16:9 \u66f4\u5bec\u6642\uff09\u3002Off\uff1a16:9\uff0c\u5169\u5074\u7559\u9ed1\u908a\u3002\u6bd4 16:9 \u66f4\u5403\u6548\u80fd\uff1a\u5efa\u8b70\u642d\u914d FSR \u6216 XeSS\u3002\n\u53ef\u80fd\u6703\u7834\u58de\u66ab\u505c\u5730\u5716\uff1b\u5982\u679c\u986f\u793a\u7570\u5e38\u8acb\u8a2d\u70ba Off\u3002
help.D_texture_detail|\u6750\u8cea\u6e05\u6670\u5ea6\u3002\u8abf\u4f4e\u53ef\u7bc0\u7701\u986f\u793a\u8a18\u61b6\u9ad4\uff088 GB \u986f\u793a\u5361\uff1a\u964d\u4e00\u7d1a\uff09\u3002
help.D_texture_streaming_quality|\u904a\u6232\u4e32\u6d41\u6750\u8cea\u7684\u901f\u5ea6\u548c\u6578\u91cf\u3002\u8d8a\u9ad8\u8d8a\u9700\u8981\u66f4\u591a\u986f\u793a\u8a18\u61b6\u9ad4\u548c\u78c1\u789f\u901f\u5ea6\u3002
help.D_lod_scale|\u5efa\u7bc9\u548c\u7269\u4ef6\u5728\u591a\u9060\u8655\u4fdd\u6301\u5b8c\u6574\u7d30\u7bc0\u3002\u8d8a\u4f4e\u8d8a\u5feb\uff080.5 = \u7d04 +2 \u5230 3 fps\uff09\u3002
help.D_grass_lod|\u8349\u548c\u690d\u7269\u7684\u7e6a\u88fd\u8ddd\u96e2\u3002\u8d8a\u4f4e\u8d8a\u5feb\u3002
help.D_small_cull_threshold|\u6578\u503c\u8d8a\u9ad8\uff0c\u9060\u8655\u7684\u5c0f\u7269\u4ef6\u8d8a\u65e9\u88ab\u8df3\u904e\uff08\u66f4\u5feb\uff0c\u4f46\u6703\u66f4\u660e\u986f\u5730\u7a81\u7136\u51fa\u73fe\uff09\u30020\uff1a\u5168\u90e8\u7e6a\u88fd\u3002
help.D_directional_shadow_quality|\u592a\u967d\u9670\u5f71\u7684\u7d30\u7bc0\u3002Ultra \u6642 GPU \u958b\u92b7\u5f88\u5927\u3002
help.D_reflection_quality|\u53cd\u5c04\u7d30\u7bc0\uff08\u6c34\u9762\u3001\u73bb\u7483\u3001\u8eca\u8f1b\uff09\u3002
help.D_global_illumination_quality|\u9593\u63a5\u5149\u7167\u54c1\u8cea\u3002Low \u66f4\u5feb\u4f46\u6703\u9583\u720d\uff1bmedium\uff08Low end \u81ea\u5e36\uff09\u5247\u4e0d\u6703\u3002\u4e0d\u63d0\u4f9b Ultra\uff1a\u5b83\u6703\u8b93\u53cd\u5c04\u51fa\u73fe\u5f69\u8272\u6591\u9ede\u3002
help.D_volumetrics_quality|\u9727\u3001\u96f2\u548c\u5149\u67f1\u3002high \u548c ultra \u6642 GPU \u958b\u92b7\u5f88\u5927\u3002
help.D_particle_quality|\u7159\u9727\u3001\u706b\u82b1\u548c\u7206\u70b8\u3002
help.D_hair_gpu_memory_budget|\u6bdb\u9aee\u7d30\u7bc0\u53ca\u5176\u986f\u793a\u8a18\u61b6\u9ad4\u4f54\u7528\u3002
help.D_rt_directional_shadows|\u5149\u7dda\u8ffd\u8e64\u7684\u592a\u967d\u9670\u5f71\uff08\u50c5\u9650 Series X\uff09\u3002
help.D_rt_dynamic_shadows|\u79fb\u52d5\u7269\u4ef6\u7684\u5149\u7dda\u8ffd\u8e64\u9670\u5f71\uff08\u50c5\u9650 Series X\uff09\u3002Off \u66f4\u5feb\u3002
help.D_motion_blur|\u904a\u6232\u7684\u52d5\u614b\u6a21\u7cca\u3002\u6240\u6709\u96fb\u8166\u9810\u8a2d Off\uff08Profile = off\uff09\uff1bOn \u6703\u6062\u5fa9\u5b83\u3002
help.Vignette|\u87a2\u5e55\u908a\u7de3\u8b8a\u6697\u7684\u6548\u679c\u3002\u6240\u6709\u96fb\u8166\u9810\u8a2d Off\uff1bOn \u6703\u6062\u5fa9\u904a\u6232\u81ea\u5e36\u7684\u6548\u679c\u3002
help.D_upscaler_sharpening|FSR \u6216 XeSS \u4e4b\u5f8c\u7684\u92b3\u5316\u3002\u4ee5 10% \u70ba\u6b65\u9577\u62d6\u52d5\u6ed1\u584a\uff1a0% \u70ba\u95dc\u9589\uff0c100% \u6700\u5f37\u3002Profile\uff1a\u4f7f\u7528\u8a2d\u5b9a\u6a94\u81ea\u5e36\u7684\u503c\u3002
help.RayTracing|\u904a\u6232\u7684\u5149\u7dda\u8ffd\u8e64\u5149\u7167\u3001\u53cd\u5c04\u548c\u9670\u5f71\u3002\u4e0d\u662f\u555f\u52d5\u5668\u7684\u53ef\u9078\u9805\uff1a\u95dc\u9589\u5f8c\u5149\u7167\u6703\u8b8a\u9ed1\u3002\nOn\uff1a\u904a\u6232\u81ea\u8eab\u6a21\u5f0f\u3002Off\uff1a\u57f7\u884c Series S \u914d\u7f6e\uff0c\u5373\u904a\u6232\u81ea\u5e36\u7684\u7121\u5149\u8ffd\u6a21\u5f0f\uff08\u6700\u5feb\uff0c\u7d30\u7bc0\u7565\u5c11\uff09\u3002\nProfile\uff1aHigh end (Series X) \u70ba On\uff0cLow end (Series S) \u70ba Off\u3002
help.CrashData|\u50c5\u5728\u904a\u6232\u5d29\u6f70\uff08'device removed'\uff09\u6642\u4f7f\u7528\uff1a\u9a45\u52d5\u7a0b\u5f0f\u6703\u8a18\u9304\u986f\u793a\u5361\u7576\u6642\u5728\u505a\u4ec0\u9ebc\uff0c\u8b93\u8a18\u9304\u6a94\u6307\u51fa\u5d29\u6f70\u7684\u8457\u8272\u5668\u3002\u6703\u7a0d\u6162\u4e00\u4e9b\u3002\u958b\u555f\u5f8c\u4e00\u76f4\u73a9\u5230\u5d29\u6f70\uff0c\u518d\u7528 \u5de5\u5177 > \u5132\u5b58\u8a18\u9304\u6a94 \u4e26\u50b3\u9001\u58d3\u7e2e\u6a94\u3002
help.Hdr|\u5728 HDR \u87a2\u5e55\u4e0a\u8f38\u51fa HDR10 \u756b\u9762\u3002\u8acb\u5148\u5728 Windows \u4e2d\u958b\u555f HDR\uff08\u8a2d\u5b9a > \u7cfb\u7d71 > \u986f\u793a > HDR\uff09\uff1b\u5426\u5247\u756b\u9762\u4ecd\u70ba SDR\u3002\n\u9078\u55ae\u548c HUD \u4f4d\u65bc 200 nits\uff08\u9032\u968e\uff1aJAXE_HDR_PAPER_WHITE=80..500\uff09\u3002\u53ef\u8207\u5e40\u751f\u6210\u914d\u5408\u4f7f\u7528\u3002
help.FirstPerson|\u4ee5\u7b2c\u4e00\u4eba\u7a31\u8996\u89d2\u958b\u59cb\uff08\u93e1\u982d\u4f4d\u65bc\u89d2\u8272\u7684\u773c\u775b\u8655\uff09\u3002\u904a\u6232\u4e2d\u53ef\u6309 V\uff08\u93e1\u982d\uff1a\u8fd1\u3001\u9060\u3001\u7b2c\u4e00\u4eba\u7a31\uff09\u6216\u7528 F10 \u9078\u55ae\u5207\u63db\u3002
help.Prompts|\u904a\u6232\u986f\u793a\u54ea\u7a2e\u6309\u9375\u5716\u793a\u3002Auto\uff1a\u9023\u7dda DualSense/DualShock \u6642\u986f\u793a PlayStation \u7b26\u865f\uff0c\u4f7f\u7528 Mouse and keyboard \u6642\u986f\u793a\u9375\u5e3d\uff0c\u5426\u5247\u986f\u793a Xbox\u3002\u4e0b\u6b21\u555f\u52d5\u751f\u6548\u3002
help.Intro|Skip\uff1a\u76f4\u63a5\u9032\u5165\u904a\u6232\uff0c\u8df3\u904e\u555f\u52d5\u5f71\u7247\u3002Play\uff1a\u64ad\u653e\u5b83\u5011\u3002
help.Ultimate|On\uff1a\u904a\u6232\u8f09\u5165 Ultimate \u7248\u5167\u5bb9\uff08Ultimate \u5347\u7d1a\u53ca\u5176\u9644\u52a0\u5305\uff1b\u7528\u5b83\u5011\u5efa\u7acb\u7684\u5b58\u6a94\u9700\u8981\u5b83\u5011\uff09\u3002Off\uff1a\u50c5\u6a19\u6e96\u7248\u3002
help.StreamBudget|\u904a\u6232\u628a\u6750\u8cea\u548c\u5efa\u7bc9\u4e32\u6d41\u5230\u986f\u793a\u5361\u8a18\u61b6\u9ad4\u4e2d\u7684\u591a\u5c11\u3002Auto\uff1a10 GB+ \u986f\u793a\u5361\u5728\u904a\u6232\u4e2d\u52d5\u614b\u7ba1\u7406\uff0c\u76f8\u5c0d\u5feb\u901f\u5c3a\u5bf8\u4fdd\u7559 2 GB \u9918\u91cf\uff08Series X \u70ba 3600 MB\uff0cSeries S \u70ba 2000 MB\uff09\uff1b10 GB \u4ee5\u4e0b\u7684\u986f\u793a\u5361\uff08\u5982 8 GB\uff09\u4f7f\u7528\u56fa\u5b9a\u8a18\u61b6\u9ad4\u6c60\uff08Series S / Low end \u70ba 2000 MB\uff0cSeries X \u6700\u591a\u70ba\u986f\u793a\u5361\u7684\u4e09\u5206\u4e4b\u4e00\uff09\u3002\u9078\u4e00\u500b 100 MB \u6b65\u9032\u503c\uff081600-6000 MB\uff09\u53ef\u624b\u52d5\u8abf\u7bc0\u3002\u5730\u9762/\u7246\u58c1\u6a21\u7cca\u6216\u5ef6\u9072\u51fa\u73fe\uff1a\u9078\u5927\u4e00\u4e9b\u3002\u5e7e\u5206\u9418\u5f8c\u5e40\u7387\u6e1b\u534a\uff1a\u9078\u5c0f\u4e00\u4e9b\u3002
help.Mods|On\uff1a\u904a\u6232\u555f\u52d5\u6642\u8f09\u5165 mods \u8cc7\u6599\u593e\uff08\u5de5\u5177 > \u958b\u555f Mods \u8cc7\u6599\u593e\uff09\u4e2d\u7684\u6240\u6709 .dll \u548c .asi \u6a21\u7d44\uff0c\u9019\u6a23\u6a21\u7d44\u7121\u9700\u55ae\u7368\u7de8\u8b6f\u5373\u53ef\u5206\u4eab\u3002Off\uff1a\u5168\u90e8\u4e0d\u8f09\u5165\uff08\u7528\u4f86\u6e2c\u8a66\u662f\u4e0d\u662f\u67d0\u500b\u6a21\u7d44\u5c0e\u81f4\u7684\u554f\u984c\uff09\u3002
help.D_exposure|\u6210\u54c1\u756b\u9762\u7684\u4eae\u5ea6\uff0c\u55ae\u4f4d\u70ba\u6a94\uff08EV\uff09\uff1a\u4f4e\u65bc 0 \u66f4\u6697\uff0c\u9ad8\u65bc 0 \u66f4\u4eae\u3002\u4ee5 0.25 EV \u70ba\u6b65\u9577\u62d6\u52d5\u6ed1\u584a\uff08-1.00 \u5230 +1.00\uff09\u3002Profile\uff1a\u4f7f\u7528\u8a2d\u5b9a\u6a94\u81ea\u5e36\u7684\u503c\u3002\u904a\u6232\u4e2d\u4e5f\u53ef\u5373\u6642\u8abf\u6574\uff08F10 > Picture\uff09\u3002
help.Extra|\u7528\u65bc\u6e2c\u8a66\uff1a\u4ee5 ';' \u5206\u9694\u7684 KEY=value \u9375\u503c\u5c0d\uff08\u50c5\u9650 JAXE_ \u540d\u7a31\uff09\uff0c\u6700\u5f8c\u61c9\u7528\u4e26\u8986\u84cb\u4ee5\u4e0a\u6240\u6709\u8a2d\u5b9a\u3002\u9664\u975e\u88ab\u544a\u77e5\u8981\u586b\u4ec0\u9ebc\uff0c\u5426\u5247\u8acb\u7559\u7a7a\u3002\u8f38\u5165 JAXE_ \u540d\u7a31\u6642\u6703\u63d0\u793a\u958b\u95dc\uff1b\u300c\u958b\u95dc\u300d\u6309\u9215\u6703\u5217\u51fa\u5168\u90e8\u958b\u95dc\u3002
tool.Compile Shaders|\u7de8\u8b6f\u8457\u8272\u5668
tooldesc.Compile Shaders|\u7acb\u5373\u7de8\u8b6f\u904a\u6232\u9047\u5230\u904e\u7684\u6240\u6709\u8457\u8272\u5668\uff0c\u4f7f\u7528\u5168\u90e8 CPU \u6838\u5fc3\uff0c\u4e26\u5728\u8996\u7a97\u4e2d\u986f\u793a\u9032\u5ea6\uff08\u9996\u6b21\u9700\u8981 10 \u5230 30 \u5206\u9418\uff09\u3002\u4e4b\u5f8c\u555f\u52d5\u904a\u6232\u5c31\u4e0d\u518d\u7de8\u8b6f\u3002
tool.Save Logs|\u5132\u5b58\u8a18\u9304\u6a94
tooldesc.Save Logs|\u628a\u6700\u65b0\u7684\u8a18\u9304\u6a94\u548c\u8a2d\u5b9a\u6253\u5305\u6210\u4e00\u500b zip \u653e\u5230\u684c\u9762\uff0c\u7528\u65bc\u56de\u5831 bug\u3002
tool.Reset Game Settings|\u91cd\u8a2d\u904a\u6232\u8a2d\u5b9a
tooldesc.Reset Game Settings|\u628a\u904a\u6232\u5167 (F10) \u8a2d\u5b9a\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\u3002\u555f\u52d5\u5668\u7684\u9078\u64c7\u4fdd\u6301\u4e0d\u8b8a\u3002
tool.Fix Shaders|\u4fee\u5fa9\u8457\u8272\u5668
tooldesc.Fix Shaders|\u7576\u756b\u9762\u7570\u5e38\u6216\u904a\u6232\u5728\u8f09\u5165\u6642\u5d29\u6f70\u6642\uff0c\u628a\u8457\u8272\u5668\u5feb\u53d6\u79fb\u5230\u4e00\u908a\u3002\u4e0b\u6b21\u555f\u52d5\u6703\u91cd\u65b0\u7de8\u8b6f\u6240\u6709\u8457\u8272\u5668\u3002
tool.Shader Cache Folder|\u8457\u8272\u5668\u5feb\u53d6\u8cc7\u6599\u593e
tooldesc.Shader Cache Folder|\u5df2\u7de8\u8b6f\u8457\u8272\u5668\u7684\u5b58\u653e\u4f4d\u7f6e\uff08\u6578 GB\uff09\u3002\u9810\u8a2d\uff1aC \u69fd\u7684 %LOCALAPPDATA%\\jaxe\\cache\u3002\u9078\u64c7\u53e6\u4e00\u500b\u78c1\u789f\u6a5f\u4e0a\u7684\u8cc7\u6599\u593e\u5373\u53ef\u628a\u5feb\u53d6\u79fb\u904e\u53bb\uff1b\u662f\u79fb\u52d5\uff0c\u4e0d\u6703\u91cd\u65b0\u7de8\u8b6f\u3002
tool.Import Save Folder|\u532f\u5165\u5b58\u6a94\u8cc7\u6599\u593e
tooldesc.Import Save Folder|\u9078\u64c7\u4e00\u500b\u5305\u542b\u4f60\u5b58\u6a94\u7684\u8cc7\u6599\u593e\uff08\u672a\u58d3\u7e2e\uff09\uff1aSARC0000~... \u8cc7\u6599\u593e\uff0c\u6216\u5176\u4e0a\u5c64\u8cc7\u6599\u593e\uff08\u6574\u500b\u820a\u5b89\u88dd\u7684 data \u8cc7\u6599\u593e\u4e5f\u53ef\u4ee5\uff09\u3002\u76ee\u524d\u5b58\u6a94\u6703\u5148\u5099\u4efd\u3002
tool.Import Save|\u532f\u5165\u5b58\u6a94
tooldesc.Import Save|\u9078\u64c7\u4e00\u500b\u5305\u542b\u4f60\u5b58\u6a94\u7684 zip\uff08SARC0000~... \u8cc7\u6599\u593e\uff0c\u4efb\u610f\u5c64\u7d1a\uff09\uff0c\u6216\u53e6\u4e00\u500b\u5b89\u88dd\u7684 jaxe.exe \u4ee5\u8907\u88fd\u5176\u5b58\u6a94\u3002\u76ee\u524d\u5b58\u6a94\u6703\u5148\u5099\u4efd\u3002
tool.Reset All Settings|\u91cd\u8a2d\u6240\u6709\u8a2d\u5b9a
tooldesc.Reset All Settings|\u628a\u6240\u6709\u555f\u52d5\u5668\u8a2d\u5b9a\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\uff08\u904a\u6232\u8cc7\u6599\u593e\u3001\u5feb\u53d6\u8cc7\u6599\u593e\u548c\u4e3b\u984c\u4fdd\u6301\u4e0d\u8b8a\uff09\u3002\u5728\u904a\u6232\u4e2d\uff0cF10 > Controls > Reset \u4e5f\u6703\u6062\u5fa9\u904a\u6232\u81ea\u8eab\u7684\u8a2d\u5b9a\u3002
tool.Load Save Preset|\u8f09\u5165\u5b58\u6a94\u7bc4\u672c
tooldesc.Load Save Preset|\u5f9e jaxe \u9644\u5e36\u7684\u5b58\u6a94\u958b\u59cb\uff08saves\\presets\uff09\uff1a\u5169\u500b\u524d\u671f\u5287\u60c5\u5b58\u6a94\u3001\u4e00\u500b 70% \u5b58\u6a94\u6216\u4e00\u500b 100% \u5b58\u6a94\u3002\u76ee\u524d\u5b58\u6a94\u6703\u5148\u5099\u4efd\u3002
tool.Open Mods Folder|\u958b\u555f Mods \u8cc7\u6599\u593e
tooldesc.Open Mods Folder|Mods\uff1a\u628a\u6a21\u7d44\u7684 .dll \u6216 .asi \u653e\u5728\u9019\u88e1\uff1b\u4e0b\u6b21\u555f\u52d5\u904a\u6232\u6642\u8f09\u5165\uff08\u7cfb\u7d71 > Mods \u53ef\u5168\u90e8\u95dc\u9589\uff09\u3002\u8acb\u4ee5\u9019\u4e9b\u6a94\u6848\u7684\u5f62\u5f0f\u5206\u4eab\u6a21\u7d44\u3002
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames \u662f\u986f\u793a\u5361\u9a45\u52d5\u7a0b\u5f0f\u81ea\u5e36\u7684\u5e40\u751f\u6210\uff1a\u53ea\u80fd\u5728 AMD Software (Adrenalin) \u4e2d\u958b\u555f\uff08Gaming > Graphics > AMD Fluid Motion Frames\uff09\u3002\u9019\u88e1\u6703\u958b\u555f AMD Software\u3002\u958b\u555f\u5b83\u6642\u8acb\u628a\u6b64\u8655\u7684\u5e40\u751f\u6210\u8a2d\u70ba Off\uff08\u5169\u500b\u751f\u6210\u5668\u540c\u6642\u5de5\u4f5c\u6703\u7522\u751f\u62d6\u5f71\uff09\u3002
tool.Open Logs|\u958b\u555f\u8a18\u9304\u6a94
tooldesc.Open Logs|\u6bcf\u6b21\u57f7\u884c\u90fd\u6703\u5beb\u5165\u8a18\u9304\u6a94\u548c\u5176\u4f7f\u7528\u7684\u78ba\u5207\u8a2d\u5b9a\u3002\u5831\u544a\u554f\u984c\u6642\u8acb\u9644\u4e0a\u5b83\u5011\u3002
tool.Get XeSS|\u53d6\u5f97 XeSS
tooldesc.Get XeSS|\u5f9e Intel \u5b98\u65b9\u767c\u5e03\u9801\u4e0b\u8f09\u4e26\u5b89\u88dd Intel XeSS\uff08\u653e\u5927\u5668\u548c\u5e40\u751f\u6210\uff09\uff0c\u7d04 60 MB\u3002\u9996\u6b21\u9078\u64c7 XeSS \u6642\u4e5f\u6703\u81ea\u52d5\u9032\u884c\u3002
tool.Get ANR FG|\u53d6\u5f97 ANR FG
tooldesc.Get ANR FG|\u5f9e GitHub \u767c\u5e03\u9801\u4e0b\u8f09\u4e26\u5b89\u88dd Apex Neural Rendering FG (V.B20) \u5230 bin\\OptiScaler\\custom\u3002\u9996\u6b21\u9078\u64c7 ANR \u6642\u4e5f\u6703\u81ea\u52d5\u9032\u884c\u3002
tool.Open VISE Scripts Folder|\u958b\u555f VISE \u8173\u672c\u8cc7\u6599\u593e
tooldesc.Open VISE Scripts Folder|VISE Luau \u6a21\u7d44 (.luau)\uff1a\u653e\u5728\u9019\u88e1\uff1b\u958b\u555f Mod \u9078\u55ae\u6642\u8f09\u5165\uff08\u7cfb\u7d71 > Mod \u9078\u55ae\uff09\u3002
tool.Export Settings|\u532f\u51fa\u8a2d\u5b9a
tooldesc.Export Settings|\u628a\u6240\u6709\u555f\u52d5\u5668\u8a2d\u5b9a\u5132\u5b58\u70ba\u6a94\u6848\uff08\u7528\u65bc\u5132\u5b58\u3001\u9077\u79fb\u5230\u53e6\u4e00\u81fa\u96fb\u8166\u6216\u5206\u4eab\uff09\u3002\u4e0d\u5305\u542b\u904a\u6232\u8cc7\u6599\u593e\u548c\u8457\u8272\u5668\u5feb\u53d6\u8cc7\u6599\u593e\u3002
tool.Import Settings|\u532f\u5165\u8a2d\u5b9a
tooldesc.Import Settings|\u5f9e\u532f\u51fa\u7684\u6a94\u6848\u8f09\u5165\u555f\u52d5\u5668\u8a2d\u5b9a\u3002\u4f60\u7684\u904a\u6232\u8cc7\u6599\u593e\u3001\u8457\u8272\u5668\u5feb\u53d6\u8cc7\u6599\u593e\u548c\u9032\u968e\u958b\u95dc\u4fdd\u6301\u4e0d\u8b8a\u3002
tool.Check Updates|\u6aa2\u67e5\u66f4\u65b0
tooldesc.Check Updates|\u67e5\u8a62\u66f4\u65b0\u7684\u7248\u672c\u3002\u4f60\u7684\u8a2d\u5b9a\u3001\u5b58\u6a94\u3001\u8457\u8272\u5668\u5feb\u53d6\u548c\u8a18\u9304\u6a94\u90fd\u6703\u4fdd\u7559\u3002\u6ce8\u610f\uff1a\u66f4\u65b0\u6703\u4ee5\u539f\u7248\u555f\u52d5\u5668\u8986\u5beb jaxe.ps1\uff0c\u8acb\u5148\u5099\u4efd\uff0c\u6216\u5728\u66f4\u65b0\u5f8c\u91cd\u65b0\u5b89\u88dd jaxe+\u3002
g.On foot|\u6b65\u884c
g.In a vehicle|\u99d5\u99db\u8f09\u5177
g.Everywhere|\u901a\u7528
g.jaxe keys|jaxe \u6309\u9375
g.Launcher hotkeys|\u555f\u52d5\u5668\u5feb\u6377\u9375
g.W A S D / Mouse|W A S D / \u6ed1\u9f20
g.Left / Right Mouse|\u6ed1\u9f20\u5de6\u9375 / \u53f3\u9375
g.Tab (hold)|Tab\uff08\u6309\u4f4f\uff09
g.C / Middle Mouse|C / \u6ed1\u9f20\u4e2d\u9375
g.Caps Lock / Mouse 4|Caps Lock / \u6ed1\u9f20\u5074\u9375 4
g.Aircraft|\u98db\u884c\u5668
g.Alt (hold)|Alt\uff08\u6309\u4f4f\uff09
g.Move / Look|\u79fb\u52d5 / \u8996\u89d2
g.Shoot / Aim|\u5c04\u64ca / \u7784\u6e96
g.Sprint|\u885d\u523a
g.Jump / Climb|\u8df3\u8e8d / \u6500\u722c
g.Crouch / Stealth|\u8e72\u4e0b / \u6f5b\u884c
g.Reload / Melee|\u63db\u5f48 / \u8fd1\u6230
g.Cover|\u63a9\u9ad4
g.Interact / Talk|\u4e92\u52d5 / \u4ea4\u8ac7
g.Enter vehicle|\u9032\u5165\u8f09\u5177
g.Weapon wheel|\u6b66\u5668\u8f2a\u76e4
g.Look behind|\u56de\u982d\u770b
g.Focus / Special (LS + RS)|\u5c08\u6ce8 / \u7279\u6b8a\u80fd\u529b (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|\u93e1\u982d\uff1a\u8fd1 -> \u9060 -> \u7b2c\u4e00\u4eba\u7a31 -> \u8fd1
g.Gas / Brake-Reverse / Steer|\u6cb9\u9580 / \u715e\u8eca-\u5012\u8eca / \u8f49\u5411
g.Handbrake|\u624b\u715e\u8eca
g.Leave vehicle|\u96e2\u958b\u8f09\u5177
g.Horn|\u5587\u53ed
g.Radio (Left Arrow or 3 too)|\u96fb\u53f0\uff08\u4e5f\u53ef\u7528\u5de6\u65b9\u5411\u9375\u6216 3\uff09
g.Vehicle weapons (bumpers)|\u8f09\u5177\u6b66\u5668\uff08\u80a9\u9375\uff09
g.Lean forward / back|\u524d\u50be / \u5f8c\u4ef0
g.B button (vehicle action)|B \u9375\uff08\u8f09\u5177\u52d5\u4f5c\uff09
g.W A S D stick, Shift throttle, Ctrl brake|W A S D \u6416\u687f\uff0cShift \u6cb9\u9580\uff0cCtrl \u715e\u8eca
g.Pause menu / Map|\u66ab\u505c\u9078\u55ae / \u5730\u5716
g.Phone|\u624b\u6a5f
g.D-pad down|\u5341\u5b57\u9375\u4e0b
g.D-pad right|\u5341\u5b57\u9375\u53f3
g.Accept / Back|\u78ba\u8a8d / \u8fd4\u56de
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|\u6ed1\u9f20\u63a7\u5236\u53f3\u6416\u687f\uff08\u64ac\u9396\u3001\u52ab\u8eca\u3001\u91e3\u9b5a\uff09
g.Right stick by keys|\u7528\u6309\u9375\u4ee3\u66ff\u53f3\u6416\u687f
g.In-game settings and key rebinding|\u904a\u6232\u5167\u8a2d\u5b9a\u8207\u6309\u9375\u91cd\u7d81\u5b9a
g.Performance panel (Full -> FPS only -> Off)|\u6548\u80fd\u9762\u677f\uff08\u5b8c\u6574 -> \u50c5 FPS -> \u95dc\u9589\uff09
g.Copy the current frame (panel included) to the clipboard|\u628a\u76ee\u524d\u756b\u9762\uff08\u542b\u9762\u677f\uff09\u8907\u88fd\u5230\u526a\u8cbc\u7c3f
g.First-person toggle (also the mod menu when enabled)|\u5207\u63db\u7b2c\u4e00\u4eba\u7a31\uff08\u555f\u7528\u6642\u4e5f\u662f Mod \u9078\u55ae\uff09
g.Mouse capture toggle|\u5207\u63db\u6ed1\u9f20\u9396\u5b9a
g.Co-op menu (when enabled)|\u5408\u4f5c\u9078\u55ae\uff08\u555f\u7528\u6642\uff09
g.Fullscreen / Window|\u5168\u87a2\u5e55 / \u8996\u7a97
g.Switch tabs|\u5207\u63db\u6a19\u7c64\u9801
g.Cycle tabs|\u5faa\u74b0\u5207\u63db\u6a19\u7c64\u9801
g.Launch (PLAY - F5)|\u555f\u52d5\uff08\u958b\u59cb\u904a\u6232 - F5\uff09
g.Clear search / Close|\u6e05\u9664\u641c\u5c0b / \u95dc\u9589
sw.JAXE_FRAME_RATE|\u5e40\u7387\u4e0a\u9650\u30020 = \u4e0d\u9650\u5236\uff1b30 \u8b93\u904a\u6232\u6309\u81ea\u8eab\u7684 30 \u5e40\u57f7\u884c\uff0c\u4ee5\u4fbf\u5e40\u751f\u6210\u986f\u793a 60\u3002\u66f4\u9ad8\u7684\u4e0a\u9650\u6703\u6d88\u8017\u66f4\u591a GPU \u6642\u9593\u3002
sw.JAXE_RESOLUTION|\u756b\u9762\u548c HUD \u7684\u6e32\u67d3\u5c3a\u5bf8 (WxH)\u3002\u672a\u8a2d\u5b9a = \u904a\u6232\u81ea\u8eab\u5c3a\u5bf8\uff08Series X \u4e0a\u70ba 4K\uff09\u3002\u8d8a\u5c0f\u8d8a\u5feb\u3002
sw.JAXE_UPSCALER|\u6211\u5011\u7684\u653e\u5927\u5668\uff1afsr\u3001xess \u6216 off\u3002\u5e40\u751f\u6210\u9700\u8981 fsr \u6216 xess\u3002
sw.JAXE_UPSCALER_SCALE|\u6e32\u67d3\u6bd4\u4f8b\uff1a1.0 \u539f\u751f\uff0c0.77 Ultra Quality\uff0c0.6667 Quality\uff0c0.58 Balanced\uff0c0.5 Performance\uff0c0.3333 Ultra Performance\u3002\u8d8a\u4f4e\u8d8a\u5feb\uff0c\u756b\u9762\u8d8a\u8edf\u3002
sw.JAXE_FSR_VERSION|\u5f37\u5236\u6307\u5b9a FSR \u7248\u672c\uff08\u653e\u5927\u548c\u5e40\u751f\u6210\uff09\u3002\u672a\u8a2d\u5b9a = \u9a45\u52d5\u7a0b\u5f0f\u63d0\u4f9b\u7684\u6700\u65b0\u7248\u672c\u3002
sw.JAXE_FRAME_GENERATION|\u5e40\u751f\u6210\u500d\u6578\uff0c\u8207 JAXE_FRAME_GENERATOR \u914d\u5408\u4f7f\u7528\u3002\u52d5\u4f5c\u66f4\u6d41\u66a2\uff0c\u4f46\u4e0d\u6703\u52a0\u5feb\u904a\u6232\u901f\u5ea6\uff1b\u771f\u5be6\u5e40\u6578\u7d04 40 fps \u4ee5\u4e0a\u518d\u7528\u3002
sw.JAXE_FRAME_GENERATOR|\u4f7f\u7528\u54ea\u7a2e\u5e40\u751f\u6210\u5668\uff1afsr \u6216 dlss\uff08Apex ANR FG \u900f\u904e dlss \u5be6\u73fe\uff09\u3002
sw.JAXE_FSR_FG_VERSION|FSR \u5e40\u751f\u6210\u7248\u672c\uff1bRX 9000 \u7cfb\u5217\u4ee5\u5916\u7684\u986f\u793a\u5361\u4f7f\u7528 3.1\u3002
sw.JAXE_XESS_FG|XeSS \u5e40\u751f\u6210\u6578\u91cf\uff082\u30013 \u6216 4\uff09\u3002
sw.JAXE_ANTILAG2|AMD Anti-Lag 2\uff1a\u964d\u4f4e\u8f38\u5165\u5ef6\u9072\u3002\u53ef\u8207 FSR 2x \u5e40\u751f\u6210\u6216\u4e0d\u4f7f\u7528\u5e40\u751f\u6210\u642d\u914d\uff1b\u4e0d\u9069\u7528\u65bc XeSS \u6216 OptiScaler \u5e40\u751f\u6210\u3002
sw.JAXE_REFLEX|Reflex \u958b\u95dc\u3002\u4f7f\u7528 Apex ANR FG \u6642\u555f\u52d5\u5668\u6703\u5c07\u5176\u95dc\u9589\uff08\u900f\u904e OptiScaler \u6642\u5b83\u6703\u8b93\u6bcf\u4e00\u5e40\u6eef\u7559\u7d04 200 \u6beb\u79d2\uff09\u3002
sw.JAXE_EVEN_PACING|\u5728\u5e40\u751f\u6210\u4e0b\u8b93\u5e40\u5747\u52fb\u958b\u59cb\uff0c\u9019\u6a23\u70ba\u8ffd\u8d95\u800c\u63d0\u524d\u958b\u59cb\u7684\u5e40\u5c31\u4e0d\u6703\u8868\u73fe\u70ba\u6296\u52d5\u3002
sw.JAXE_DISPLAY_MODE|\u8996\u7a97\u6a21\u5f0f\uff1aborderless\u3001fullscreen \u6216 windowed\u3002
sw.JAXE_BORDERLESS|1 \u5f37\u5236\u4f7f\u7528\u7121\u908a\u6846\uff0c\u8986\u84cb\u904a\u6232\u81ea\u8eab\u8a2d\u5b9a\uff1b0 \u70ba\u8996\u7a97\u5316\u3002\u904a\u6232\u4e2d\u4ecd\u53ef\u7528 Alt+Enter \u5207\u63db\u3002
sw.JAXE_BORDERLESS_SHORT|\u8996\u7a97\u77ee 1 \u50cf\u7d20\uff08\u91dd\u5c0d 240Hz+ DSC \u87a2\u5e55\u7684 No Signal \u4fee\u5fa9\uff09\u3002\u7565\u4e0d\u6d41\u66a2\uff1b\u5de5\u4f5c\u5217\u53ef\u80fd\u6703\u986f\u793a\u51fa\u4f86\u3002
sw.JAXE_NO_TEARING|\u8207 No Signal \u4fee\u5fa9\u914d\u5408\u4f7f\u7528\u7684\u7121\u6495\u88c2\u6a21\u5f0f\uff1a\u8b93 Windows \u6301\u7e8c\u5408\u6210\u756b\u9762\u3002
sw.JAXE_CONTROLS|\u8f38\u5165\uff1aauto\u3001mnk\uff08\u6ed1\u9f20\u9375\u76e4\uff09\u6216 pad\uff08\u63a7\u5236\u5668\uff09\u3002
sw.JAXE_MNK|0 \u95dc\u9589\u539f\u751f\u6ed1\u9f20\u9375\u76e4\uff08\u50c5\u63a7\u5236\u5668\uff09\u3002
sw.JAXE_PROMPTS|\u6309\u9375\u5716\u793a\uff1akeys\u3001playstation \u6216 xbox\u3002
sw.JAXE_FIRST_PERSON|\u958b\u555f\u7b2c\u4e00\u4eba\u7a31\u8996\u89d2\uff08\u904a\u6232\u4e2d\u53ef\u7528 F7 \u5207\u63db\uff09\u3002
sw.JAXE_HDR|HDR10 \u8f38\u51fa\u3002\u9700\u8981\u5728 Windows \u4e2d\u70ba\u8a72\u87a2\u5e55\u958b\u555f HDR\uff0c\u5426\u5247\u756b\u9762\u4ecd\u70ba SDR\u3002
sw.JAXE_HDR_PAPER_WHITE|HDR \u958b\u555f\u6642\uff0cSDR \u9078\u55ae\u548c HUD \u7684\u4eae\u5ea6\uff08\u55ae\u4f4d nits\uff09\u3002
sw.JAXE_STREAM_AUTO|\u904a\u6232\u6839\u64da\u986f\u793a\u5361\u8a18\u61b6\u9ad4\u7ba1\u7406\u4e32\u6d41\u8a18\u61b6\u9ad4\u6c60\uff0c\u50c5\u5728\u986f\u793a\u8a18\u61b6\u9ad4\u88ab\u4f54\u6eff\u6642\u624d\u964d\u5230 JAXE_STREAM_FLOOR_MB\u3002
sw.JAXE_STREAM_FLOOR_MB|\u8a72\u81ea\u52d5\u8a18\u61b6\u9ad4\u6c60\u7684\u4e0b\u9650\uff08Series X \u70ba 3600\uff0cSeries S \u70ba 2000\uff09\u3002\u904e\u4f4e\u6703\u5c0e\u81f4\u5730\u9762\u548c\u6a39\u6728\u7f3a\u5931\u3002
sw.JAXE_CARD_BUDGET_MB|\u6e2c\u8a66\u7528\uff1a\u8b93\u904a\u6232\u6309\u986f\u793a\u5361\u8a18\u61b6\u9ad4\u9810\u7b97\u70ba\u6b64 MB \u6578\u57f7\u884c\uff088 GB \u986f\u793a\u5361\u7d04\u70ba 7000\uff09\u3002
sw.JAXE_SHADER_OPT|\u66f4\u5feb\u7684\u8457\u8272\u5668\u8f49\u63db\u9078\u9805\uff08\u539f\u751f 16 \u4f4d\u3001\u666e\u901a\u4e58\u6cd5\u3001\u7cbe\u78ba min/max \u548c\u534a\u7cbe\u5ea6\u6368\u5165\uff09\u3002\u8b8a\u66f4\u53ef\u80fd\u6703\u91cd\u65b0\u7de8\u8b6f\u4e00\u6b21\u8457\u8272\u5668\u3002
sw.JAXE_FEED_DIRECT|\u5716\u5f62\u5806\u76f4\u63a5\u5f9e\u6a19\u984c\u8a18\u61b6\u9ad4\u4f9b\u7d66\uff1a\u5728 RX 9070 XT \u4e0a\u7d04 +17% fps\u3002
sw.JAXE_PIPELINE_SMOOTH|\u904a\u6232\u4e2d\u7684\u5e73\u6ed1\u8457\u8272\u5668\u7de8\u8b6f\uff08Compile: Smooth\uff09\uff1a\u9996\u6b21\u9047\u5230\u7684\u7ba1\u7dda\u5c0d\u5e40\u7684\u62d6\u6162\u66f4\u5c0f\u3002
sw.JAXE_PRELOAD_THREADS|\u8457\u8272\u5668\u7de8\u8b6f\u57f7\u884c\u7dd2\uff1alow\u3001medium \u6216 max\u3002\u7de8\u8b6f\u5d29\u6f70 (amdxc64) \u6216 CPU\u3001\u8a18\u61b6\u9ad4\u7dca\u5f35\u6642\uff0c\u6e1b\u5c11\u57f7\u884c\u7dd2\u6709\u8aaa\u660e\u3002
sw.JAXE_LOAD_RESET|0 \u95dc\u9589\u8f09\u5165\u5f8c\u7684\u81ea\u52d5\u5e40\u91cd\u8a2d\uff08\u555f\u52d5\u5668\u5728 12 GB \u4ee5\u4e0b\u7684\u986f\u793a\u5361\u4e0a\u6703\u5c07\u5176\u958b\u555f\uff09\u3002
sw.JAXE_HEAP_FIRST_LANE|AMD \u5d29\u6f70\u4fee\u5fa9\uff0c\u7b2c 1 \u90e8\u5206\uff1a\u63cf\u8ff0\u7b26\u5806\u7d22\u5f15\u6309\u6bcf\u500b wave \u8b80\u53d6\u70ba\u4e00\u500b\u503c\u30020 \u5f37\u5236\u95dc\u9589\u3002
sw.JAXE_MESH_COUNTS|AMD \u5d29\u6f70\u4fee\u5fa9\uff0c\u7b2c 2 \u90e8\u5206\uff1a\u7db2\u683c\u7a0b\u5f0f\u5ba3\u544a\u5176\u5be6\u969b\u5beb\u5165\u7684\u6578\u91cf\u3002
sw.JAXE_OWNED_SLAB|\u7981\u6b62\u628a GPU \u7368\u4f54\u7684\u526f\u672c\u653e\u5165\u5171\u4eab\u5806\uff0c\u4ee5\u9632\u6b62 AMD RX 7000 (RDNA 3) \u986f\u793a\u5361\u5728\u4e16\u754c\u8f09\u5165\u6642 GPU \u7576\u6a5f\u3002
sw.JAXE_D3D12_DRED|\u5d29\u6f70\u8cc7\u6599\uff1a\u8a18\u9304 GPU \u5d29\u6f70\u8a73\u60c5\u3002\u6703\u964d\u4f4e\u5e40\u7387\uff08\u5176\u4ed6\u74b0\u5883\u6e2c\u5f97\u7d04 13%\uff09\uff1b\u50c5\u5728\u9700\u8981\u9396\u5b9a\u5d29\u6f70\u6642\u4f7f\u7528\u3002
sw.JAXE_PERF_OVERLAY|\u555f\u52d5\u6642\u958b\u555f F9 \u6548\u80fd\u9762\u677f\u3002
sw.JAXE_NO_MODS|1 \u4e0d\u5f9e mods \u8cc7\u6599\u593e\u8f09\u5165\u4efb\u4f55\u6a21\u7d44\u3002
sw.JAXE_OWNED_ADDONS|0 = \u6a19\u6e96\u7248\uff1a\u6c92\u6709 Ultimate \u5347\u7d1a\u6216\u9644\u52a0\u5305\u5167\u5bb9\u3002
sw.JAXE_COOP|\u96d9\u4eba\u5408\u4f5c\uff08\u5be6\u9a57\u6027\uff09\u5df2\u8f09\u5165\u4e26\u7b49\u5f85\uff1b\u7528 F6 \u5efa\u7acb\u6216\u52a0\u5165\uff0c\u652f\u63f4 LAN \u6216 VPN\u3002
sw.JAXE_VIGNETTE|\u6062\u5fa9\u904a\u6232\u7684\u87a2\u5e55\u908a\u7de3\u8b8a\u6697\u6548\u679c\uff08\u9810\u8a2d\u95dc\u9589\uff09\u3002
sw.JAXE_DOF|\u4fdd\u7559\u904a\u6232\u7684\u666f\u6df1\uff08\u9810\u8a2d\u95dc\u9589\uff09\uff1b\u5c11\u6578\u8457\u8272\u5668\u7a0b\u5f0f\u6703\u91cd\u65b0\u8f49\u63db\u4e00\u6b21\u3002
sw.JAXE_THEME|\u904a\u6232 F9 / F10 \u8986\u84cb\u5c64\u7684\u6df1\u8272\u5916\u89c0\uff08\u7531 Red\u3001Santos \u548c Gold \u4e3b\u984c\u8a2d\u5b9a\uff09\u3002
sw.title|\u958b\u95dc - JAXE_ \u53c3\u8003
sw.note|\u9032\u968e\u958b\u95dc\u662f\u4ee5 ';' \u5206\u9694\u7684 KEY=value \u9375\u503c\u5c0d\uff08\u50c5\u9650 JAXE_ \u540d\u7a31\uff09\uff0c\u6700\u5f8c\u61c9\u7528\u4e26\u8986\u84cb\u5176\u4ed6\u6240\u6709\u8a2d\u5b9a\u3002\u539f\u59cb\u9810\u8a2d\u503c = \u6bcf\u9805\u9078\u64c7\u90fd\u70ba\u9810\u8a2d\u503c\u6642\u555f\u52d5\u5668\u8a2d\u5b9a\u7684\u503c\uff1b\u76ee\u524d\u751f\u6548\u503c = \u6309\u4f60\u76ee\u524d\u7684\u9078\u64c7\u4e0b\u6b21\u555f\u52d5\u6642\u8a2d\u5b9a\u7684\u503c\uff08\u4e0d\u540c\u7684\u503c\u4ee5\u5f37\u8abf\u8272\u986f\u793a\uff09\u3002\u9078\u4e2d\u4e00\u884c\uff0c\u7de8\u8f2f\u6578\u503c\uff0c\u7136\u5f8c\u9ede\u64ca\u300c\u63d2\u5165\u958b\u95dc\u300d\u3002
sw.colName|\u958b\u95dc\u540d\u7a31
sw.colStock|\u539f\u59cb\u9810\u8a2d\u503c
sw.colActive|\u76ee\u524d\u751f\u6548\u503c
sw.colDesc|\u4f5c\u7528 / \u6548\u80fd\u5f71\u97ff
sw.pick|\u5728\u4e0a\u65b9\u9078\u64c7\u4e00\u500b\u958b\u95dc\uff0c\u6aa2\u8996\u5b83\u7684\u4f5c\u7528\u3002
sw.value|\u6578\u503c
sw.insert|\u63d2\u5165\u958b\u95dc
sw.status|\u96d9\u64ca\u67d0\u4e00\u884c\uff0c\u6216\u9ede\u64ca\u300c\u63d2\u5165\u958b\u95dc\u300d\uff0c\u5373\u53ef\u628a\u5b83\u52a0\u5165\u9032\u968e\u958b\u95dc\u3002
sw.pickFirst|\u8acb\u5148\u5728\u5217\u8868\u4e2d\u9078\u64c7\u4e00\u500b\u958b\u95dc\u3002
sw.semi|\u6578\u503c\u4e0d\u80fd\u5305\u542b\u5206\u865f\u3002
sw.added|\u5df2\u5c07 {0}={1} \u52a0\u5165\u9032\u968e\u958b\u95dc\u3002
sw.hwYes|\u4ee5\u5f37\u8abf\u8272\u986f\u793a\u7684\u958b\u95dc\u9069\u7528\u65bc\u4f60\u7684\u786c\u9ad4\uff1a{0}\uff08{1}\uff0c{2}\uff09\u3002
sw.hwNo|\u6c92\u6709\u9069\u7528\u65bc\u4f60\u786c\u9ad4\u7684 GPU \u5c08\u5c6c\u958b\u95dc\uff1a{0}\uff08{1}\uff0c{2}\uff09\u3002
sw.vramUnknown|\u986f\u793a\u8a18\u61b6\u9ad4\u672a\u77e5
sw.genUnknown|\u67b6\u69cb\u672a\u77e5
ctl.note|\u9810\u8a2d\u4f48\u5c40 (v2026.12.09.2)\uff0c\u9069\u7528\u65bc\u63a7\u5236\u5668\u4f48\u5c40 1/3\u3002\u53ef\u5728\u904a\u6232\u4e2d\u900f\u904e F10 -> Controls \u5373\u6642\u91cd\u65b0\u7d81\u5b9a\uff08F10 -> Controls -> Reset \u6062\u5fa9\u9810\u8a2d\uff09\uff0c\u6216\u7de8\u8f2f bin\\bindings.ini\uff08\u7528\u9017\u865f\u5206\u9694\u6309\u9375\uff09\u3002
ctl.noBindings|bindings.ini \u5c1a\u672a\u751f\u6210\u3002\u5728\u904a\u6232\u4e2d\u8b8a\u66f4\u67d0\u500b\u6309\u9375 (F10 > Controls) \u5f8c\uff0c\u6216\u4f7f\u7528\u6b64\u7248\u672c\u9996\u6b21\u555f\u52d5\u904a\u6232\u5f8c\uff0c\u5b83\u6703\u51fa\u73fe\u5728 bin \u8cc7\u6599\u593e\u4e2d\u3002
log.mods|\u81ea\u8a02\u555f\u52d5\u5668\u7248\u672c\uff08\u5c0d\u6bd4\u539f\u7248 jaxe\uff09\n------------------------------------------------------------\n\n1. \u4e3b\u984c\u3001\u984f\u8272\u8207\u8a9e\u8a00\n   - \u7cfb\u7d71 > \u4e3b\u984c \u63d0\u4f9b\u4e03\u5957\u4e3b\u984c\uff1aPurple\uff08\u65e5\u843d\u91d1\u6a59\u5f37\u8abf\u8272\uff0c\u53f3\u4e0b\u89d2\u6709\u68d5\u6ada\u6a39\u526a\u5f71\uff09\u3001Red\uff08\u6df1\u7d05\u914d\u6de1\u6de1\u7684\u78b3\u7e96\u7dad\u6750\u8cea\uff09\u3001Midnight\uff08\u677f\u5ca9\u6df1\u85cd\u8207\u96fb\u5149\u9752\uff0c\u5e36\u5fae\u9ede\u9663\u7db2\u683c\uff09\u3001Santos\uff08\u77f3\u58a8\u7070\u8207\u7fe0\u7da0\uff0c\u5169\u5074\u6709\u6d1b\u8056\u90fd\u5929\u969b\u7dda\u526a\u5f71\uff09\u3001Gold\uff08\u9ed1\u66dc\u77f3\u8207\u5962\u83ef\u91d1\uff0c\u5e36\u5e73\u92ea\u6d6e\u6c34\u5370\u5716\u6848\uff09\u3001Synth\uff08\u5fa9\u53e4\u7d2b\u7d05\u8207\u9713\u8679\u73ab\u7d05\uff0c\u5e36\u5fa9\u53e4\u7db2\u683c\u7dda\uff09\u548c Slate\uff08\u4e7e\u6de8\u7684\u4e2d\u6027\u5de5\u4f5c\u5ba4\u7070\uff0c\u642d\u914d\u51b7\u9280\u8272\u9ede\u7db4\uff09\u3002\n   - \u5373\u6642\u5207\u63db\u6703\u5728\u4e00\u5e40\u5167\u91cd\u7e6a\u6574\u500b\u8996\u7a97\u3001\u6ed1\u584a\u3001\u5361\u7247\u3001\u80cc\u666f\u3001\u9802\u90e8\u5f37\u8abf\u689d\u548c Windows 11 \u6a19\u984c\u5217\uff0c\u7121\u9700\u91cd\u65b0\u555f\u52d5\u3002\n   - Red\u3001Santos \u548c Gold \u6703\u628a\u904a\u6232\u5167 F9/F10 \u8986\u84cb\u5c64\u540c\u6b65\u70ba\u6df1\u8272\u6a21\u5f0f (JAXE_THEME=red)\uff0c\u6bcf\u500b\u4e3b\u984c\u90fd\u6703\u532f\u51fa JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB)\u3002\n   - \u7cfb\u7d71\u4e2d\u7684\u4ecb\u9762\u7e2e\u653e\uff1a\u81ea\u52d5\u6216 75%-150%\uff0c\u70ba 1080p\u30011440p \u6216 4K \u87a2\u5e55\u7e2e\u653e\u5b57\u578b\u3001\u5217\u9ad8\u3001\u5074\u908a\u6b04\u3001\u5361\u7247\u548c\u6309\u9215\u3002\u53ef\u9078\u7684\u300c\u81ea\u52d5\u96b1\u85cf\u8aaa\u660e\u5217\u300d\uff08\u9810\u8a2d\u95dc\u9589\uff09\u50c5\u5728\u6e38\u6a19\u505c\u7559\u65bc\u67d0\u9805\u8a2d\u5b9a\u6642\u986f\u793a\u5e95\u90e8\u8aaa\u660e\u5217\u3002\n   - \u6700\u9ad8\u756b\u8cea\u6a19\u8a18\uff1a\u300c\u958b\u59cb\u300d\u9801\u7684 \u2605 Ultra - Maxed PC \u8a2d\u5b9a\u5361\uff0c\u4ee5\u53ca\u300c\u5716\u5f62\u300d\u548c\u300c\u7d30\u7bc0\u300d\u4e2d\u6700\u9ad8\u756b\u8cea\u9078\u9805\u4e0a\u7684 \u2605 \u6a19\u8a18\u3002\n   - jaxe+ \u6a19\u984c\u8207\u5074\u908a\u6b04\u6a19\u8a8c\u63a1\u7528\u4e3b\u984c\u5f37\u8abf\u8272\uff0c\u6bcf\u500b\u9801\u9762\u90fd\u4f7f\u7528\u8ddf\u96a8\u4e3b\u984c\u7684\u81ea\u8a02\u6df1\u8272\u6372\u8ef8\u3002\n   - \u611f\u77e5 GPU \u7684\u958b\u95dc\uff1a\u300c\u958b\u95dc\u300d\u6307\u5357\u6703\u9192\u76ee\u6a19\u793a\u8207\u5075\u6e2c\u5230\u7684 GPU \u76f8\u95dc\u7684 JAXE_ \u958b\u95dc\u3002\n   - \u300c\u5de5\u5177\u300d\u4e2d\u7684\u300c\u8907\u88fd\u555f\u52d5\u8cc7\u8a0a\u300d\u6703\u5c07\u5075\u6e2c\u5230\u7684 GPU/\u986f\u793a\u8a18\u61b6\u9ad4\u3001\u76ee\u524d\u8a2d\u5b9a\u6a94\u3001\u89e3\u6790\u5ea6\u3001\u8d85\u89e3\u6790\u548c JAXE_ \u958b\u95dc\u8907\u88fd\u5230\u526a\u8cbc\u7c3f\uff0c\u65b9\u4fbf\u6392\u67e5\u554f\u984c\u3002\n   - \u7cfb\u7d71 > \u8a9e\u8a00\u63d0\u4f9b\u5341\u4e00\u7a2e\u8a9e\u8a00\uff0c\u986f\u793a\u96d9\u8a9e\u540d\u7a31\uff0c\u5982 Espa\u00f1ol (Spanish)\uff1aEnglish, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e\u3002\u9078\u64c7\u5f8c\u6574\u500b\u555f\u52d5\u5668\u7acb\u5373\u5207\u63db\u8a9e\u8a00\uff0c\u7121\u9700\u91cd\u65b0\u555f\u52d5\u3002\n\n2. \u97ff\u61c9\u5f0f\u4f48\u5c40\u3001\u7e2e\u653e\u8207\u8996\u7a97\u8a18\u61b6\n   - \u9801\u9762\u6c34\u5e73\u7f6e\u4e2d\uff0c\u6700\u5927\u5bec\u5ea6 1000 px\uff1b\u5b57\u578b\u6700\u591a\u653e\u5927\u5230 1.20 \u500d\uff0c\u8996\u7a97\u8b8a\u5927\u6642\u63a7\u5236\u9805\u5f9e 420 px \u52a0\u5bec\u5230 540 px\u3002\n   - \u8996\u7a97\u6700\u5927\u5316\u6642\uff0c\u5e95\u90e8\u5217\uff0892 -> 62 px\uff09\u548c \u958b\u59cb\u904a\u6232 - F5 \u6309\u9215\uff0856 -> 40 px\uff09\u6703\u9010\u6f38\u8b8a\u8584\u4ee5\u9a30\u51fa\u7e31\u5411\u7a7a\u9593\uff0c\u8aaa\u660e\u9762\u677f\u5247\u52d5\u614b\u589e\u9ad8\uff08\u6700\u9ad8 260 px\uff09\uff0c\u9577\u8aaa\u660e\u6c38\u9060\u4e0d\u6703\u88ab\u622a\u65b7\u3002\n   - \u96d9\u7de9\u885d\u8996\u7a97\uff0c\u62d6\u52d5\u7d50\u675f (ResizeEnd) \u6642\u66f4\u65b0\u4f48\u5c40\u4ee5\u4fdd\u8b49\u62d6\u52d5\u6d41\u66a2\uff0c\u4e26\u7528 winpos.json \u5132\u5b58\u8996\u7a97\u5927\u5c0f\u3001\u4f4d\u7f6e\u548c\u6700\u5927\u5316\u72c0\u614b\u3002\n\n3. \u5168\u57df\u8de8\u6a19\u7c64\u9801\u641c\u5c0b\n   - \u5074\u908a\u6b04\u641c\u5c0b\u6846 (Ctrl+F) \u5e36\u81ea\u52d5\u88dc\u5168\uff0c\u63d0\u793a\u8a2d\u5b9a\u540d\u7a31\uff0c\u4e26\u5728\u7d71\u4e00\u7684\u300c\u641c\u5c0b\u7d50\u679c\u300d\u9801\u4e2d\u540c\u6642\u7be9\u9078 \u5716\u5f62\u3001\u7d30\u7bc0 \u548c \u7cfb\u7d71\uff0c\u5e36\u6709 [\u5716\u5f62]\u3001[\u7d30\u7bc0]\u3001[\u7cfb\u7d71] \u6a19\u7c64\u548c\u53ef\u5373\u6642\u64cd\u4f5c\u7684\u63a7\u5236\u9805\u3002\n   - \u6e05\u7a7a\u641c\u5c0b\u6846\u3001\u9ede\u64ca x \u6216\u6309 Esc \u5373\u53ef\u9000\u51fa\u641c\u5c0b\u4e26\u56de\u5230\u4e4b\u524d\u7684\u6a19\u7c64\u9801\u3002\n\n4. \u81ea\u8a02\u6ed1\u584a\u8207\u6062\u5fa9\u7684\u653e\u5927\u6bd4\u4f8b\n   - \u7d30\u7bc0\u9801\u4e2d\u70ba \u92b3\u5316\uff080% \u95dc\u9589\u5230 100%\uff0c\u4ee5 10% \u70ba\u6b65\u9577\uff09\u548c \u66dd\u5149\uff08-1.00 \u5230 +1.00 EV\uff0c\u4ee5 0.25 \u70ba\u6b65\u9577\uff09\u63d0\u4f9b\u8207\u4e3b\u984c\u5339\u914d\u7684\u81ea\u8a02\u6ed1\u584a\uff0c\u5404\u5e36\u4e00\u500b Profile \u5207\u63db\u6309\u9215\u3002\n   - \u5728 \u8d85\u89e3\u6790\u54c1\u8cea \u548c\u555f\u52d5\u7e2e\u653e\u4e2d\u6062\u5fa9\u4e86 Ultra Quality (0.77x) \u548c Ultra Performance (0.33x)\uff0c\u4e26\u64f4\u5145\u4e86 FSR/\u653e\u5927\u5668\u6bd4\u4f8b\u7684\u63d0\u793a\u8aaa\u660e\u3002\n\n5. \u4fee\u6539\u9805\u8ffd\u8e64\u8207\u5206\u9801\u91cd\u8a2d\n   - \u5df2\u8b8a\u66f4\u7684\u8a2d\u5b9a\u6703\u986f\u793a\u5f37\u8abf\u8272\u5713\u9ede\u548c\u8457\u8272\u6a19\u7c64\uff0c\u5716\u5f62\u3001\u7d30\u7bc0\u548c\u7cfb\u7d71\u6a19\u7c64\u9801\u986f\u793a\u5373\u6642\u4fee\u6539\u8a08\u6578\uff0c\u555f\u52d5\u5217\u4e2d\u9084\u6709 [n \u9805\u81ea\u8a02\u8abf\u6574] \u5fbd\u7ae0\u3002\n   - \u53f3\u4e0a\u89d2\u7684 \u91cd\u8a2d\u6b64\u9801 \u6309\u9215\u5728\u78ba\u8a8d\u5f8c\uff0c\u53ea\u628a\u8a72\u6a19\u7c64\u9801\u7684\u8a2d\u5b9a\u6062\u5fa9\u70ba\u9810\u8a2d\u503c\u3002\n\n6. \u958b\u59cb\u9801\u5347\u7d1a\u3001\u81ea\u8a02\u69fd\u4f4d\u8207\u81ea\u52d5\u5099\u4efd\n   - \u64f4\u5145\u5f8c\u7684 \u2605 Ultra \u2014 \u6eff\u914d\u96fb\u8166\u3001\u9ad8\u968e \u2014 Series X \u548c \u5165\u9580 \u2014 Series S \u9810\u8a2d\u7d44\u5408\u5361\u7247\uff1b\u786c\u9ad4\u5361\u7247\u4e0a\u6709\u5373\u6642\u8457\u8272\u5668\u5feb\u53d6\u5927\u5c0f (GB) \u548c\u5df2\u555f\u7528\u6a21\u7d44\u8a08\u6578\uff1b\u9084\u6709\u904a\u6232\u8cc7\u6599\u593e\u548c\u5b58\u6a94/\u8cc7\u6599\u7684\u5feb\u6377\u958b\u555f\u6309\u9215\u3002\n   - \u5169\u500b\u6301\u4e45\u7684\u81ea\u8a02\u69fd\u4f4d\uff08\u5b58\u6a94\u69fd 1 \u548c\u5b58\u6a94\u69fd 2\uff0c\u5132\u5b58\u5728 profiles.json \u4e2d\uff09\uff0c\u4e00\u9375\u5207\u63db\u6574\u5957\u8a2d\u5b9a\u3002\n   - \u6bcf\u6b21\u555f\u52d5\u524d\u81ea\u52d5\u6372\u52d5\u5099\u4efd\u5b58\u6a94\uff08data\\<title id>\\auto-backups\\\uff0c\u4fdd\u7559\u6700\u65b0\u7684 3 \u4efd\uff09\u3002\n\n7. \u9375\u76e4\u5feb\u6377\u9375\u3001? \u64cd\u4f5c \u8207 \u958b\u95dc\u53c3\u8003\n   - \u958b\u59cb\u904a\u6232 - F5 \u555f\u52d5\u6309\u9215\uff1b1-6\uff08\u6216\u5c0f\u9375\u76e4 1-6\uff09\u8df3\u8f49\u6a19\u7c64\u9801\uff1bCtrl+Tab \u5faa\u74b0\u5207\u63db\u6a19\u7c64\u9801\uff1bF5 \u6216 Ctrl+Enter \u555f\u52d5\uff1bEsc \u96e2\u958b\u6587\u5b57\u6846\u6216\u6e05\u9664\u641c\u5c0b\u3002\n   - \u7cfb\u7d71\u9801\u7684 ? \u64cd\u4f5c \u6309\u9215\u6703\u958b\u555f\u8207\u4e3b\u984c\u5339\u914d\u7684 v2026.12.09.2 \u9375\u76e4\u3001\u6ed1\u9f20\u3001jaxe \u6309\u9375\u548c\u555f\u52d5\u5668\u5feb\u6377\u9375\u6307\u5357\uff0c\u4e26\u5e36\u6709\u4e00\u9375\u958b\u555f bindings.ini \u7684\u6309\u9215\u3002\n   - \u7cfb\u7d71\u9801\u7684\u9f52\u8f2a \u958b\u95dc \u6309\u9215\u5217\u51fa\u555f\u52d5\u5668\u5df2\u77e5\u7684\u6bcf\u500b JAXE_ \u958b\u95dc\uff0c\u5305\u542b\u5176\u539f\u59cb\u9810\u8a2d\u503c\u3001\u4e0b\u6b21\u555f\u52d5\u7684\u503c\u548c\u4f5c\u7528\uff1b\u63d2\u5165\u958b\u95dc \u6703\u628a\u5b83\u52a0\u5165\u9032\u968e\u958b\u95dc\u3002\u9032\u968e\u958b\u95dc\u8f38\u5165\u6846\u4e5f\u6703\u70ba\u7b2c\u4e00\u9805\u63d0\u793a\u958b\u95dc\u540d\u7a31\u3002\n\n8. \u96d9\u6aa2\u8996\u66f4\u65b0\u65e5\u8a8c\u8207\u5de5\u5177\u9801\u512a\u5316\n   - \u5728 Launcher Mods \u8207 Official Release \u8aaa\u660e\u4e4b\u9593\u5207\u63db\uff08\u672c\u5730\u8b80\u53d6\uff0c\u6216\u5f9e\u5c08\u6848\u5009\u5eab\u53d6\u5f97\uff0c\u4e26\u5e36\u96e2\u7dda\u5f8c\u63f4\uff09\u3002\n   - \u66f4\u5bec\u7684 176 x 42 \u5de5\u5177\u6309\u9215\uff0c\u9577\u6a19\u7c64\u4e0d\u6703\u88ab\u622a\u65b7\uff0c\u4e26\u5728\u5e95\u90e8\u7559\u8db3\u6372\u52d5\u7a7a\u767d\uff0c\u907f\u958b\u555f\u52d5\u5217\u3002
tool.Copy Launch Info|\u8907\u88fd\u555f\u52d5\u8cc7\u8a0a
tooldesc.Copy Launch Info|\u5c07\u5075\u6e2c\u5230\u7684 GPU/\u986f\u793a\u8a18\u61b6\u9ad4\u3001\u76ee\u524d\u8a2d\u5b9a\u6a94\u3001\u89e3\u6790\u5ea6\u3001\u8d85\u89e3\u6790\u548c JAXE_* \u958b\u95dc\u8907\u88fd\u5230\u526a\u8cbc\u7c3f\uff0c\u65b9\u4fbf\u6392\u67e5\u554f\u984c\u3002
msg.launchInfoCopied|\u555f\u52d5\u8cc7\u8a0a\u5df2\u8907\u88fd\u5230\u526a\u8cbc\u7c3f\uff01
'@
foreach ($ZhTP2Ln in ($ZhTP2Data -split "`r?`n")) { if ($ZhTP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangZhT][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Korean and Japanese Part 1 (core UI). Help texts, Tools, guides, switches and changelog fall back to English until Part 2.
$KoData = @'
nav.Play|\ud50c\ub808\uc774
nav.Graphics|\uadf8\ub798\ud53d
nav.Detail|\ub514\ud14c\uc77c
nav.System|\uc2dc\uc2a4\ud15c
nav.Tools|\ub3c4\uad6c
nav.Changelog|\ubcc0\uacbd \ub0b4\uc5ed
btn.play|\ud50c\ub808\uc774 - F5
btn.resetTab|\ud0ed \ucd08\uae30\ud654
btn.controls|? \uc870\uc791
btn.switches|\uc2a4\uc704\uce58
footer.launchWith|\uc2e4\ud589 \uc635\uc158
footer.tweak|\uac1c \uc0ac\uc6a9\uc790 \uc124\uc815
footer.tweaks|\uac1c \uc0ac\uc6a9\uc790 \uc124\uc815
search.placeholder|\uc124\uc815 \uac80\uc0c9...
search.title|\uac80\uc0c9 \uacb0\uacfc
search.none|\uac80\uc0c9\uacfc \uc77c\uce58\ud558\ub294 \uc124\uc815\uc774 \uc5c6\uc2b5\ub2c8\ub2e4.
search.found.one|\uadf8\ub798\ud53d, \ub514\ud14c\uc77c, \uc2dc\uc2a4\ud15c\uc5d0\uc11c \uc124\uc815 {0}\uac1c\ub97c \ucc3e\uc558\uc2b5\ub2c8\ub2e4. \uc5ec\uae30\uc11c \ubc14\uafbc \ub0b4\uc6a9\uc740 \uc989\uc2dc \uc801\uc6a9\ub429\ub2c8\ub2e4.
search.found.many|\uadf8\ub798\ud53d, \ub514\ud14c\uc77c, \uc2dc\uc2a4\ud15c\uc5d0\uc11c \uc124\uc815 {0}\uac1c\ub97c \ucc3e\uc558\uc2b5\ub2c8\ub2e4. \uc5ec\uae30\uc11c \ubc14\uafbc \ub0b4\uc6a9\uc740 \uc989\uc2dc \uc801\uc6a9\ub429\ub2c8\ub2e4.
slot.Load|\ubd88\ub7ec\uc624\uae30
slot.Save|\uc800\uc7a5
slot.word|\uc2ac\ub86f
slot.load3|\ubd88\ub7ec\uc624\uae30 \uc2ac\ub86f 3
slot.save3|\uc800\uc7a5 \uc2ac\ub86f 3
slot.load4|\ubd88\ub7ec\uc624\uae30 \uc2ac\ub86f 4
slot.save4|\uc800\uc7a5 \uc2ac\ub86f 4
play.gameFolder|\uac8c\uc784 \ud3f4\ub354
play.browse|\ucc3e\uc544\ubcf4\uae30...
play.openGame|\uac8c\uc784 \ud3f4\ub354 \uc5f4\uae30
play.openSaves|\uc138\uc774\ube0c/\ub370\uc774\ud130 \uc5f4\uae30
play.profile|\ud504\ub85c\ud544
play.detect|\uc774 PC\uc5d0 \ub9de\ub294 \ucd5c\uc801 \uc124\uc815 \uac10\uc9c0
play.tune|\uc774 FPS\uc5d0 \ub9de\uac8c \ud29c\ub2dd (\uac8c\uc784 \uc2e4\ud589)
play.tuneNote|\ud29c\ub2dd\uc740 \ubca4\uce58\ub9c8\ud06c\ub97c \uc2e4\ud589\ud569\ub2c8\ub2e4. \uac8c\uc784\uc774 \uc5ec\ub7ec \ubc88 \uc790\ub3d9\uc73c\ub85c \uc7ac\uc2dc\uc791\ub429\ub2c8\ub2e4(\ucd5c\ub300 25\ubd84).
play.prof.High end|\ud558\uc774\uc5d4\ub4dc \u2014 Series X\n\uac8c\uc784\uc758 \uc804\uccb4 \ub514\ud14c\uc77c\uacfc \ub808\uc774 \ud2b8\ub808\uc774\uc2f1, 1080p, FSR 4 \ub124\uc774\ud2f0\ube0c \ud06c\uae30(\uc548\ud2f0\uc568\ub9ac\uc5b4\uc2f1\ub9cc), 60 fps \uc81c\ud55c. VRAM 12 GB+ \uadf8\ub798\ud53d\uce74\ub4dc, RAM 24 GB+ \ub300\uc0c1.
play.prof.Low end|\ub85c\uc6b0\uc5d4\ub4dc \u2014 Series S\n1080p, FSR Performance(\uc808\ubc18 \ud06c\uae30), 60 fps, \uc6d4\ub4dc \ub514\ud14c\uc77c\u00b7\uadf8\ub9bc\uc790\u00b7\ud14d\uc2a4\ucc98 \uba54\ubaa8\ub9ac \ub0ae\ucda4. VRAM 8 GB+ \uadf8\ub798\ud53d\uce74\ub4dc / RAM 16 GB+ \ub300\uc0c1.
play.prof.Ultra|\u2605 Ultra \u2014 \ud480\uc635\uc158 PC\nSeries X \ucd5c\ub300\uce58: 1440p, FSR Ultra Quality (0.77x), 60 fps, \ud480 \ub808\uc774 \ud2b8\ub808\uc774\uc2f1\uacfc \uc6b8\ud2b8\ub77c \ub514\ud14c\uc77c. VRAM 16 GB+ / RAM 32 GB+ \uad8c\uc7a5.
page.Play.title|\ud50c\ub808\uc774
page.Play.sub|\ub0b4 PC, \uac8c\uc784 \ud3f4\ub354, \ud504\ub85c\ud544.
page.Graphics.title|\uadf8\ub798\ud53d
page.Graphics.sub|\ud504\ub85c\ud544 \uc704\uc5d0 \ub367\uc50c\uc6c1\ub2c8\ub2e4('Profile'\uc740 \ud504\ub85c\ud544\uc758 \uac12\uc744 \ub530\ub985\ub2c8\ub2e4).
page.Detail.title|\ub514\ud14c\uc77c
page.Detail.sub|\uac8c\uc784 \uc790\uccb4 \uadf8\ub798\ud53d \uc124\uc815\uc73c\ub85c, \ud504\ub85c\ud544 \uc704\uc5d0 \ub367\uc50c\uc6c1\ub2c8\ub2e4('Profile'\uc740 \ud504\ub85c\ud544\uc758 \uac12\uc744 \ub530\ub985\ub2c8\ub2e4).
page.System.title|\uc2dc\uc2a4\ud15c
page.System.sub|\ucc3d, \uc870\uc791, \uace0\uae09 \uc2a4\uc704\uce58.
page.Tools.title|\ub3c4\uad6c
page.Tools.sub|\uc170\uc774\ub354, \uc138\uc774\ube0c, \ub85c\uadf8, \uc5c5\ub370\uc774\ud2b8.
page.Changelog.title|\ubcc0\uacbd \ub0b4\uc5ed
page.Changelog.sub|\uc6d0\ubcf8 jaxe \ub300\ube44 \ucee4\uc2a4\ud140 \ub7f0\ucc98 \uac1c\uc120\uc810
lbl.Console|\ucf58\uc194 \ud504\ub85c\ud544
lbl.Resolution|\ud574\uc0c1\ub3c4
lbl.Upscaler|\uc5c5\uc2a4\ucf00\uc77c\ub7ec
lbl.FsrVersion|FSR \ubc84\uc804
lbl.UpscaleQuality|\uc5c5\uc2a4\ucf00\uc77c \ud488\uc9c8
lbl.Ultrawide|\uc6b8\ud2b8\ub77c\uc640\uc774\ub4dc
lbl.FrameRate|\ud504\ub808\uc784 \uc81c\ud55c
lbl.FrameGen|\ud504\ub808\uc784 \uc0dd\uc131
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|\uc2a4\ud2b8\ub9ac\ubc0d \uba54\ubaa8\ub9ac
lbl.CrashFix|AMD \ud06c\ub798\uc2dc \uc218\uc815
lbl.D_texture_detail|\ud14d\uc2a4\ucc98
lbl.D_texture_streaming_quality|\ud14d\uc2a4\ucc98 \uc2a4\ud2b8\ub9ac\ubc0d
lbl.D_lod_scale|\uc6d4\ub4dc \ub514\ud14c\uc77c (LOD)
lbl.D_grass_lod|\ud480 \ub514\ud14c\uc77c
lbl.D_small_cull_threshold|\uc18c\ud615 \uc624\ube0c\uc81d\ud2b8
lbl.D_directional_shadow_quality|\uadf8\ub9bc\uc790
lbl.D_reflection_quality|\ubc18\uc0ac
lbl.D_global_illumination_quality|\uae00\ub85c\ubc8c \uc77c\ub8e8\ubbf8\ub124\uc774\uc158
lbl.D_volumetrics_quality|\ubcfc\ub958\uba54\ud2b8\ub9ad (\uc548\uac1c\u00b7\uad6c\ub984)
lbl.D_particle_quality|\ud30c\ud2f0\ud074
lbl.D_hair_gpu_memory_budget|\ud5e4\uc5b4
lbl.D_rt_directional_shadows|RT \ud0dc\uc591 \uadf8\ub9bc\uc790
lbl.D_rt_dynamic_shadows|RT \ub3d9\uc801 \uadf8\ub9bc\uc790
lbl.D_motion_blur|\ubaa8\uc158 \ube14\ub7ec
lbl.Vignette|\ube44\ub124\ud2b8
lbl.DepthOfField|\ud53c\uc0ac\uacc4 \uc2ec\ub3c4
lbl.D_upscaler_sharpening|\uc0e4\ud504\ub2dd
lbl.D_exposure|\ub178\ucd9c (\ubc1d\uae30)
lbl.Theme|\ud14c\ub9c8
lbl.Language|\uc5b8\uc5b4
lbl.UiScale|UI \ud06c\uae30
lbl.AutoHideHelp|\ub3c4\uc6c0\ub9d0 \ubc14 \uc790\ub3d9 \uc228\uae40
lbl.ShowUltraPill|Ultra PC \ubc84\ud2bc \ud45c\uc2dc
help.ShowUltraPill|Off(\uae30\ubcf8\uac12): \uadf8\ub798\ud53d > \ucf58\uc194 \ud504\ub85c\ud544\uc744 Profile, Series X, Series S\ub85c \uc720\uc9c0\ud569\ub2c8\ub2e4. On: \ucf58\uc194 \ud504\ub85c\ud544\uc5d0 \uc2dc\uac01\uc801 \ud45c\uc2dc\uc6a9 \u2605 Ultra PC \ubc84\ud2bc\uc744 \ucd94\uac00\ud569\ub2c8\ub2e4(\ub0b4\ubd80\uc801\uc73c\ub85c\ub294 \uae30\ubcf8 Series X \ubaa8\ub4dc\ub85c \uc2e4\ud589).
lbl.Window|\ucc3d \ubaa8\ub4dc
lbl.Controls|\uc785\ub825 \ubc29\uc2dd
lbl.Prompts|\ubc84\ud2bc \uc544\uc774\ucf58
lbl.FirstPerson|1\uc778\uce6d \uc2dc\uc810
lbl.Overlay|\uc2dc\uc791 \uc2dc F9 \uc624\ubc84\ub808\uc774
lbl.Compile|\ud50c\ub808\uc774 \uc911 \uc170\uc774\ub354 \ucef4\ud30c\uc77c
lbl.CompileThreads|\uc170\uc774\ub354 \ube4c\ub4dc \uc2a4\ub808\ub4dc
lbl.ModMenu|\ubaa8\ub4dc \uba54\ub274 (VISE, F5)
lbl.Coop|\ud611\ub3d9 \uba40\ud2f0 (F6)
lbl.Intro|\uc778\ud2b8\ub85c \uc601\uc0c1
lbl.Ultimate|\uc5bc\ud2f0\ubc0b \uc5d0\ub514\uc158
lbl.Mods|\ubaa8\ub4dc (mods \ud3f4\ub354)
lbl.CrashData|\ud06c\ub798\uc2dc \ub370\uc774\ud130
lbl.Extra|\uace0\uae09 \uc2a4\uc704\uce58
msg.resetTab|\uc774 \ud0ed\uc758 \ubaa8\ub4e0 \uc124\uc815\uc744 \uae30\ubcf8\uac12\uc73c\ub85c \ub418\ub3cc\ub9b4\uae4c\uc694?
msg.resetAll|\ubaa8\ub4e0 \ub7f0\ucc98 \uc124\uc815\uc744 \uae30\ubcf8\uac12\uc73c\ub85c \ub418\ub3cc\ub9b4\uae4c\uc694? (\uac8c\uc784 \ud3f4\ub354, \uce90\uc2dc \ud3f4\ub354, \ud14c\ub9c8\ub294 \uc720\uc9c0\ub429\ub2c8\ub2e4.)
msg.resetAllDone|\ubaa8\ub4e0 \ub7f0\ucc98 \uc124\uc815\uc774 \uae30\ubcf8\uac12\uc73c\ub85c \ub3cc\uc544\uac14\uc2b5\ub2c8\ub2e4.
msg.slotSaved|\ud604\uc7ac \uc120\ud0dd\uc744 \uc2ac\ub86f {0}\uc5d0 \uc800\uc7a5\ud588\uc2b5\ub2c8\ub2e4.
msg.slotLoaded|\uc2ac\ub86f {0}\uc744(\ub97c) \ubd88\ub7ec\uc654\uc2b5\ub2c8\ub2e4.
msg.slotEmpty|\uc2ac\ub86f {0}\uc774(\uac00) \ube44\uc5b4 \uc788\uc2b5\ub2c8\ub2e4. \uc6d0\ud558\ub294 \ub300\ub85c \uc124\uc815\ud55c \ub4a4 \uba3c\uc800 \u201c\uc800\uc7a5 \uc2ac\ub86f {0}\u201d\uc744(\ub97c) \ud074\ub9ad\ud558\uc138\uc694.
msg.slotFail|\uc2ac\ub86f\uc744 \uc800\uc7a5\ud558\uc9c0 \ubabb\ud588\uc2b5\ub2c8\ub2e4: {0}
ui.close|\ub2eb\uae30
ctl.title|\uc870\uc791 - \ud0a4\ubcf4\ub4dc, \ub9c8\uc6b0\uc2a4, \ub2e8\ucd95\ud0a4
ctl.open|bindings.ini \uc5f4\uae30
'@
foreach ($KoLn in ($KoData -split "`r?`n")) { if ($KoLn -match '^([^|]+)\|(.*)$') { $i18n[$LangKo][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Korean Part 2: help texts, Tools, Controls guide, Switches and Launcher Mods changelog.
$KoP2Data = @'
help.Console|\uac8c\uc784\uc774 \uc790\uc2e0\uc774 \uc5b4\ub5a4 \uae30\uae30\uc5d0\uc11c \uc2e4\ud589 \uc911\uc774\ub77c\uace0 \uc778\uc2dd\ud560\uc9c0 \uc815\ud569\ub2c8\ub2e4. Series X: \uc804\uccb4 \ub514\ud14c\uc77c(12GB+ \uadf8\ub798\ud53d \uce74\ub4dc, 24GB+ RAM). Series S: \uba54\ubaa8\ub9ac\uc640 GPU \uc2dc\uac04 \uc808\uc57d(8GB+ \uadf8\ub798\ud53d \uce74\ub4dc, 16GB+ RAM). Ultra(\ub9e5\uc2a4 PC): \ucd5c\ub300\ub85c \ub04c\uc5b4\uc62c\ub9b0 Series X(16GB+ VRAM, 32GB+ RAM). \ub808\uc774 \ud2b8\ub808\uc774\uc2f1\uc740 \ubaa8\ub4e0 \uc635\uc158\uc5d0\uc11c \ucf1c\uc9c4 \uc0c1\ud0dc\ub85c \uc720\uc9c0\ub429\ub2c8\ub2e4. \uac8c\uc784 \uc870\uba85\uc5d0 \ud544\uc694\ud558\uae30 \ub54c\ubb38\uc785\ub2c8\ub2e4.\nProfile: High end \ub610\ub294 Ultra\ub294 X, Low end\ub294 S. \ub2e4\uc74c \uc2dc\uc791 \ub54c \uc801\uc6a9\ub429\ub2c8\ub2e4.
help.Resolution|\uac8c\uc784\uc774 \ud654\uba74\uacfc HUD\ub97c \ub80c\ub354\ub9c1\ud558\ub294 \ud06c\uae30\uc785\ub2c8\ub2e4.\nGame: \uac8c\uc784 \uc790\uccb4 \ud06c\uae30(Series X\uc5d0\uc11c\ub294 4K). \ud06c\uae30\uac00 \uc791\uc744\uc218\ub85d \ube60\ub985\ub2c8\ub2e4. Monitor: \uc774 \ubaa8\ub2c8\ud130\uc758 \ud06c\uae30(1440p \ubaa8\ub2c8\ud130\uc5d0\uc11c\ub294 1440p, \ucd5c\ub300 4K). Profile: \ud558\uc774\uc5d4\ub4dc\ub294 Monitor, \ub85c\uc6b0\uc5d4\ub4dc\ub294 1080p.
help.Upscaler|\ub80c\ub354\ub9c1\ub41c \ud654\uba74\uc744 \ucd9c\ub825 \ud574\uc0c1\ub3c4\ub85c \ud0a4\uc6b0\ub294 \ubc29\uc2dd\uc785\ub2c8\ub2e4.\nGame: \uac8c\uc784 \uc790\uccb4 \ub0b4\uc7a5 FSR. FSR: RX 9000 \uc2dc\ub9ac\uc988\ub294 AMD FSR 4 (ML), RX 6000/7000\u00b7NVIDIA\u00b7Intel \uadf8\ub798\ud53d\uce74\ub4dc\ub294 FSR 3.1. XeSS: Intel XeSS(Intel Arc\uc5d0\uc11c \uac00\uc7a5 \uc120\uba85\ud558\uba70 \ubaa8\ub4e0 \uadf8\ub798\ud53d\uce74\ub4dc\uc5d0\uc11c \ub3d9\uc791). Off: \uc5c5\uc2a4\ucf00\uc77c \uc5c6\uc774 \ub124\uc774\ud2f0\ube0c \ucd9c\ub825.\n\ud504\ub808\uc784 \uc0dd\uc131\uc5d0\ub294 FSR \ub610\ub294 XeSS\uac00 \ud544\uc694\ud569\ub2c8\ub2e4.
help.UpscaleQuality|FSR \ub610\ub294 XeSS \uc5c5\uc2a4\ucf00\uc77c \uc804\uc758 \ub0b4\ubd80 \ub80c\ub354\ub9c1 \ud574\uc0c1\ub3c4 \ube44\uc728\uc785\ub2c8\ub2e4.\n- Native (1.0x): \ucd9c\ub825 \ud574\uc0c1\ub3c4 \uadf8\ub300\ub85c(\uc548\ud2f0\uc568\ub9ac\uc5b4\uc2f1\ub9cc \uc801\uc6a9. \uac00\uc7a5 \uc120\uba85\ud558\uc9c0\ub9cc GPU \ubd80\ub2f4 \ucd5c\ub300)\n- Ultra Quality (0.77x / 1.3x \ubc30\uc728): \ub124\uc774\ud2f0\ube0c\uc5d0 \uac00\uae4c\uc6b4 \uc120\uba85\ub3c4\uc5d0 \uc57d\uac04\uc758 FPS \ud5a5\uc0c1\n- Quality (0.67x / 1.5x \ubc30\uc728): \ucd95\ub9c8\ub2e4 2/3(1440p -> 960p, 4K -> 1440p). \uac00\uc7a5 \uade0\ud615 \uc7a1\ud78c \uc120\ud0dd\n- Balanced (0.58x / 1.72x \ubc30\uc728): \ubb34\uac70\uc6b4 \uc7a5\uba74\uc5d0 \uc54c\ub9de\uc740 \uc808\ucda9\uc548\n- Performance (0.50x / 2.0x \ubc30\uc728): \ucd95\ub9c8\ub2e4 \uc808\ubc18(1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / 3.0x \ubc30\uc728): \ucd95\ub9c8\ub2e4 1/3. FPS \ucd5c\ub300, \ud654\uba74\uc740 \uac00\uc7a5 \ud750\ub9bc\nUpscaler\uac00 FSR \ub610\ub294 XeSS\uc77c \ub54c\ub9cc \uc801\uc6a9\ub429\ub2c8\ub2e4. Profile \uae30\ubcf8\uac12: \ud558\uc774\uc5d4\ub4dc\ub294 1080p\uc5d0\uc11c Native, 1080p \ucd08\uacfc\uc5d0\uc11c\ub294 Quality, \ub85c\uc6b0\uc5d4\ub4dc\ub294 Performance.
help.FsrVersion|FSR \uc5c5\uc2a4\ucf00\uc77c\uacfc FSR 2x \ud504\ub808\uc784 \uc0dd\uc131\uc5d0 \uc0ac\uc6a9\ud560 AMD FidelityFX Super Resolution \ubc84\uc804\uc744 \uace0\ub985\ub2c8\ub2e4.\nAuto: RX 9000 GPU\ub294 FSR 4, \uadf8 \uc678 GPU\ub294 FSR 3.1\uc744 \uc0ac\uc6a9\ud569\ub2c8\ub2e4. RX 9000\uc5d0\uc11c 3.1\uc744 \uace0\ub974\uba74 ML \ubcf5\uc6d0 \ub300\uc2e0 \ub354 \uac00\ubcbc\uc6b4 \ubd84\uc11d\ud615 \uc170\uc774\ub354 \uacbd\ub85c\ub97c \uac15\uc81c\ub85c \uc0ac\uc6a9\ud558\ubbc0\ub85c, \ub354 \ub192\uc740 FPS\uac00 \ud544\uc694\ud560 \ub54c \uc720\uc6a9\ud569\ub2c8\ub2e4.
help.FrameRate|\ud504\ub808\uc784 \uc81c\ud55c\uc785\ub2c8\ub2e4. \uac8c\uc784\uc740 \uc5b4\ub5a4 \ud504\ub808\uc784 \ub808\uc774\ud2b8\uc5d0\uc11c\ub3c4 \uc815\uc0c1 \uc18d\ub3c4\ub85c \ub3d9\uc791\ud569\ub2c8\ub2e4(\ud0c0\uc774\uba38\uac00 \uc2e4\uc81c \uc2dc\uac04\uc744 \ub530\ub77c\uac11\ub2c8\ub2e4).\n60: \uae30\ubcf8\uac12. Uncapped: PC\uac00 \ub0bc \uc218 \uc788\ub294 \ucd5c\ub300 \uc18d\ub3c4. 30 game, 60 shown: \uac8c\uc784\uc740 30 \ud504\ub808\uc784\uc73c\ub85c \ub3cc\ub9ac\uace0 FSR \ud504\ub808\uc784 \uc0dd\uc131\uc73c\ub85c 60\uae4c\uc9c0 \ub04c\uc5b4\uc62c\ub9bd\ub2c8\ub2e4(\uc0ac\uc591\uc774 \ub0ae\uc740 PC\uc5d0\uc11c \ub354 \ubd80\ub4dc\ub7ec\uc6c0).\nProfile: 60.
help.FrameGen|\uac8c\uc784 \uace0\uc720 \ud504\ub808\uc784 \uc0ac\uc774\uc5d0 \uc0dd\uc131\ub41c \ud504\ub808\uc784\uc744 \ucd94\uac00\ud569\ub2c8\ub2e4. \uc6c0\uc9c1\uc784\uc740 \ubd80\ub4dc\ub7ec\uc6cc\uc9c0\uc9c0\ub9cc \uac8c\uc784 \uc18d\ub3c4\ub098 \uc785\ub825 \ubc18\uc751\uc740 \ube68\ub77c\uc9c0\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4. \uc2e4\uc81c \ud504\ub808\uc784\uc774 \uc57d 40 fps \uc774\uc0c1\uc77c \ub54c\ub9cc \uc0ac\uc6a9\ud558\uc138\uc694. \uadf8\ubcf4\ub2e4 \ub0ae\uc73c\uba74 \uc794\uc0c1\uc774 \uc0dd\uae41\ub2c8\ub2e4.\nFSR 2x / XeSS 2x: \ubaa8\ub4e0 \uadf8\ub798\ud53d\uce74\ub4dc. XeSS 3x / 4x: Intel Arc \uc804\uc6a9(\ub2e4\ub978 \uadf8\ub798\ud53d\uce74\ub4dc\ub294 2x). XeSS 3x / 4x (OptiScaler): \ubaa8\ub4e0 \uadf8\ub798\ud53d\uce74\ub4dc, OptiFG -> XeFG\uc640 XeLL \uc800\uc9c0\uc5f0 \uc0ac\uc6a9(Insert\ub85c \uba54\ub274 \uc5f4\uae30). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, \ud544\uc694\ud560 \ub54c \ub2e4\uc6b4\ub85c\ub4dc\ub418\uba70 \ubaa8\ub4e0 \uadf8\ub798\ud53d\uce74\ub4dc\uc5d0\uc11c \uc0ac\uc6a9 \uac00\ub2a5.\n\uc5c5\uc2a4\ucf00\uc77c\ub7ec\uac00 Game\uc774\uba74 FSR\uc744 \ucf2d\ub2c8\ub2e4. Anti-Lag 2\ub294 \ub055\ub2c8\ub2e4.
help.AntiLag|AMD Radeon Anti-Lag 2: \uc785\ub825\ubd80\ud130 \ud654\uba74\uc5d0 \ubc18\uc601\ub418\uae30\uae4c\uc9c0\uc758 \uc9c0\uc5f0\uc744 \uc904\uc785\ub2c8\ub2e4.\n2024\ub144 \uc774\ud6c4 \ub4dc\ub77c\uc774\ubc84\ub97c \uc4f0\ub294 AMD \uadf8\ub798\ud53d\uce74\ub4dc(RX 6000 \uc774\uc0c1)\uc5d0\uc11c\ub9cc \ub3d9\uc791\ud569\ub2c8\ub2e4. \ud504\ub808\uc784 \uc0dd\uc131 Off \ub610\ub294 FSR 2x\uc640 \ud568\uaed8 \uc4f8 \uc218 \uc788\uc2b5\ub2c8\ub2e4(60\uc744 \uc548\uc815\uc801\uc73c\ub85c \ud45c\uc2dc\ud558\ub824\uba74 \ud504\ub808\uc784 \ub808\uc774\ud2b8\ub97c '30 game, 60 shown', \ud504\ub808\uc784 \uc0dd\uc131\uc744 FSR 2x\ub85c \uc124\uc815). XeSS, ANR, OptiScaler \ud504\ub808\uc784 \uc0dd\uc131\uacfc\ub294 \ud568\uaed8 \uc4f8 \uc218 \uc5c6\uc2b5\ub2c8\ub2e4.
help.CrashFix|\uc6d4\ub4dc\uc5d0 \ub4e4\uc5b4\uac00\uace0 \uba87 \ucd08 \ub4a4 'device removed'\ub85c \ud06c\ub798\uc2dc\ud558\ub294 AMD \uadf8\ub798\ud53d\uce74\ub4dc\ub97c \uc704\ud55c \uc218\uc815\uc785\ub2c8\ub2e4(\uc8fc\ub85c RX 6000. RX 9000\uc5d0\uc11c\ub3c4 \ucd1d\ud3ec\uc0c1\uc5d0\uc11c \ub3c4\uc6c0\uc774 \ub41c \uc0ac\ub840\uac00 \uc788\uc2b5\ub2c8\ub2e4).\nAuto: RX 6000\uc5d0\uc11c \ucf1c\uc9d0. On: \ubaa8\ub4e0 AMD \uadf8\ub798\ud53d\uce74\ub4dc. \ucd1d\ud3ec\uc0c1, \ub2e4\uc774\ube59, \uc0ac\uaca9\uc7a5\uc5d0\uc11c \ud06c\ub798\uc2dc\uac00 \ub098\uba74 \uc120\ud0dd\ud558\uc138\uc694(RX 9000\uc5d0\uc11c\ub294 \uadf8\ub9bc\uc790\uac00 \uae5c\ube61\uc77c \uc218 \uc788\uc74c). \ubcc0\uacbd \ud6c4 \uccab \uc2e4\ud589\uc5d0\uc11c \uc170\uc774\ub354\ub97c \ub2e4\uc2dc \ube4c\ub4dc\ud569\ub2c8\ub2e4. Off: \uc774 \uc635\uc158 \ub54c\ubb38\uc5d0 \ubb38\uc81c\uac00 \uc0dd\uae38 \ub54c\ub9cc. NVIDIA\uc640 Intel\uc5d0\ub294 \uc601\ud5a5\uc774 \uc5c6\uc2b5\ub2c8\ub2e4.
help.CompileThreads|\uc170\uc774\ub354\ub97c \ube4c\ub4dc\ud558\ub294 \ub370 \uc0ac\uc6a9\ud560 CPU \uc2a4\ub808\ub4dc \uc218\uc785\ub2c8\ub2e4(\uccab \uc2e4\ud589 \uc2dc\uc640 \ud50c\ub808\uc774 \uc911). Auto: CPU\uc758 3/4(\uc18c\ud615 CPU\uc5d0\uc11c \ub85c\uc6b0\uc5d4\ub4dc\uc774\uba74 \uc808\ubc18). Max: \uc804\ubd80(\uccab \uc2e4\ud589\uc774 \uac00\uc7a5 \ube60\ub984). Fewer: \uc808\ubc18. Few: 1/4.\n\uc170\uc774\ub354\ub97c \ube4c\ub4dc\ud558\ub294 \uc911 \ud06c\ub798\uc2dc\uac00 \ub098\uba74(\ub85c\uadf8\uc5d0 amdxc64\uac00 \ubcf4\uc774\ub294 \uacbd\uc6b0) Fewer\ub97c \uc2dc\ub3c4\ud574 \ubcf4\uc138\uc694.
help.Coop|2\uc778 \ud611\ub3d9 \ud50c\ub808\uc774(\uc2e4\ud5d8\uc801 \uae30\ub2a5)\uc785\ub2c8\ub2e4. On: \uac8c\uc784 \uc911 F6\uc744 \ub204\ub974\uba74 \ud611\ub3d9 \uba54\ub274\uac00 \uc5f4\ub9bd\ub2c8\ub2e4. \ud55c \uba85\uc774 \ud638\uc2a4\ud2b8\uac00 \ub418\uace0 \ub2e4\ub978 \ud55c \uba85\uc774 \ud638\uc2a4\ud2b8 \uc8fc\uc18c\ub85c \ucc38\uac00\ud569\ub2c8\ub2e4(\uac19\uc740 \ub124\ud2b8\uc6cc\ud06c \ub610\ub294 Hamachi, ZeroTier \uac19\uc740 VPN. \ud638\uc2a4\ud2b8\ub294 UDP \ud3ec\ud2b8 7790\uc744 \uc5f4\uc5b4\uc57c \ud568).\n\ub450 \ud50c\ub808\uc774\uc5b4 \ubaa8\ub450 \uac19\uc740 \ubc84\uc804\uc774 \ud544\uc694\ud569\ub2c8\ub2e4. \ud328\ub110\uc740 Borderless \ub610\ub294 Windowed\uc5d0\uc11c\ub294 \uac8c\uc784 \uc704\uc5d0 \ud45c\uc2dc\ub418\uace0, Fullscreen\uc5d0\uc11c\ub294 \ud45c\uc2dc\ub418\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4. \ubbf8\uc158\uc740 \uc544\uc9c1 \ub3d9\uae30\ud654\ub418\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.
help.DepthOfField|\uac8c\uc784\uc758 \ud53c\uc0ac\uacc4 \uc2ec\ub3c4\uc785\ub2c8\ub2e4(\uc870\uc900, \ucef7\uc2e0, \ud3f0 \uce74\uba54\ub77c\uc5d0\uc11c \ucd08\uc810\uc774 \ub9de\uc740 \ub300\uc0c1 \uc8fc\ubcc0\uc758 \ubc30\uacbd\uc774\ub098 \uc804\uacbd\uc774 \ud750\ub824\uc9c0\ub294 \ud6a8\uacfc). \uae30\ubcf8\uac12\uc740 Off\ub85c, \ubaa8\ub4e0 \uac83\uc774 \ub610\ub837\ud558\uac8c \ubcf4\uc785\ub2c8\ub2e4. \ubcc0\uacbd\ud558\uba74 \uc170\uc774\ub354 \uba87 \uac1c\ub97c \ud55c \ubc88 \ub2e4\uc2dc \ube4c\ub4dc\ud569\ub2c8\ub2e4(\uba87 \ucd08).
help.Window|Borderless: \ub514\uc2a4\ud50c\ub808\uc774 \ubaa8\ub4dc\ub97c \ubc14\uafb8\uc9c0 \uc54a\uace0 \ud654\uba74\uc744 \uac00\ub4dd \ucc44\uc6c1\ub2c8\ub2e4(Alt+Tab\uc5d0 \uac00\uc7a5 \uc801\ud569). Fullscreen: \ub514\uc2a4\ud50c\ub808\uc774\ub97c \ub3c5\uc810\ud569\ub2c8\ub2e4. Windowed: \uc77c\ubc18 \ucc3d.\nBorderless (No Signal fix): \uac8c\uc784\uc5d0\uc11c \ud654\uba74\uc774 \uae4c\ub9e3\uac8c \ub418\ub294('No Signal') 240Hz+ \ubaa8\ub2c8\ud130 \uc804\uc6a9\uc785\ub2c8\ub2e4. Windows\uac00 \uacc4\uc18d \ud654\uba74\uc744 \ud569\uc131\ud558\uac8c \ud569\ub2c8\ub2e4(\uc57d\uac04 \ub35c \ubd80\ub4dc\ub7ec\uc6c0).
help.Controls|Auto: \ucee8\ud2b8\ub864\ub7ec\ub97c \uc0ac\uc6a9\ud558\uae30 \uc804\uae4c\uc9c0\ub294 \ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc\ub85c 1:1 \uc870\uc900\ud569\ub2c8\ub2e4. Mouse and keyboard: \ud56d\uc0c1 \ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc. Controller only: \ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc \ub054.\n\uac8c\uc784\uc5d0\uc11c F10 > Controls\ub85c \ud0a4\ub97c \ub2e4\uc2dc \uc9c0\uc815\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4.
help.Overlay|\uc2dc\uc791\ud560 \ub54c\ubd80\ud130 F9 \uc131\ub2a5 \uc624\ubc84\ub808\uc774\ub97c \ud45c\uc2dc\ud569\ub2c8\ub2e4(\ud504\ub808\uc784 \ub808\uc774\ud2b8, \uc5c5\uc2a4\ucf00\uc77c\ub7ec, \ud504\ub808\uc784 \uc0dd\uc131, RT, Anti-Lag, \uba54\ubaa8\ub9ac). \uc5b4\ub290 \ucabd\uc774\ub4e0 \uac8c\uc784 \uc911 F9\uc73c\ub85c \ucf1c\uace0 \ub04c \uc218 \uc788\uc2b5\ub2c8\ub2e4.
help.Compile|\ud50c\ub808\uc774 \uc911 \ucc98\uc74c \ub9c8\uc8fc\uce58\ub294 \uc170\uc774\ub354\ub97c \ucc98\ub9ac\ud558\ub294 \ubc29\uc2dd\uc785\ub2c8\ub2e4.\nSmooth(\uae30\ubcf8\uac12): \uae30\ub2e4\ub9ac\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4. \uc624\ube0c\uc81d\ud2b8\uac00 \ub2a6\uac8c \ub098\ud0c0\ub0a0 \uc218 \uc788\uace0, \ub4dc\ubb3c\uac8c \ud55c \ubc88\ub9cc \ub098\uc624\ub294 \ud6a8\uacfc(\uc5bc\uad74, \ud5e4\uc5b4)\ub294 \ub2e4\uc2dc \ucc98\ub9ac\ub418\uae30 \uc804\uae4c\uc9c0 \uc774\uc0c1\ud558\uac8c \ubcf4\uc77c \uc218 \uc788\uc2b5\ub2c8\ub2e4.\nComplete: \uac8c\uc784\uc774 \ucef4\ud30c\uc77c\uc744 \uae30\ub2e4\ub9bd\ub2c8\ub2e4. \ube60\uc9c0\ub294 \uac83\uc740 \uc5c6\uc9c0\ub9cc \ubaa8\ub4e0 \uc170\uc774\ub354\uac00 \ucef4\ud30c\uc77c\ub420 \ub54c\uae4c\uc9c0 \ub04a\uae40\uc774 \uc0dd\uae41\ub2c8\ub2e4(\uba3c\uc800 \ub3c4\uad6c > \uc170\uc774\ub354 \ucef4\ud30c\uc77c\uc744 \uc2e4\ud589\ud558\uc138\uc694).
help.Theme|\uc774 \ub7f0\ucc98\uc640 \uac8c\uc784\uc758 F10 \uba54\ub274, F9 \ud328\ub110\uc758 \uc0c9\uc0c1\uc785\ub2c8\ub2e4.\nPurple: \ub124\uc628 \ub098\uc774\ud2b8\uc640 \uc57c\uc790\uc218 \uc2e4\ub8e8\uc5e3. Red: \ube14\ub799 & \ub808\ub4dc\uc5d0 \uc740\uc740\ud55c \uce74\ubcf8 \ubb34\ub2ac. Midnight: \uc2ac\ub808\uc774\ud2b8 \ub124\uc774\ube44\uc640 \uc77c\ub809\ud2b8\ub9ad \uc2dc\uc548, \ubbf8\uc138 \ub3c4\ud2b8 \uadf8\ub9ac\ub4dc. Santos: \uadf8\ub798\ud30c\uc774\ud2b8\uc640 \uc5d0\uba54\ub784\ub4dc \uadf8\ub9b0, \uc591\uc606\uc5d0 \ub85c\uc2a4 \uc0b0\ud1a0\uc2a4 \uc2a4\uce74\uc774\ub77c\uc778 \uc2e4\ub8e8\uc5e3. Gold: \uc635\uc2dc\ub514\uc5b8\uacfc \ub7ed\uc154\ub9ac \uace8\ub4dc, \uc740\uc740\ud55c \uace8\ub4dc \ud328\ud134. Synth: \ubbf8\ub4dc\ub098\uc774\ud2b8 \ud50c\ub7fc\uacfc \ub124\uc628 \ub85c\uc988, \ub808\ud2b8\ub85c \uadf8\ub9ac\ub4dc \ub77c\uc778. Slate: \uae54\ub054\ud55c \ub274\ud2b8\ub7f4 \uc2a4\ud29c\ub514\uc624 \uadf8\ub808\uc774\uc640 \ucfe8 \uc2e4\ubc84 \ud3ec\uc778\ud2b8, \ud328\ud134 \uc5c6\uc74c. Red, Santos, Gold\ub294 \uac8c\uc784 \uba54\ub274\ub97c \uc5b4\ub450\uc6b4 \ubaa8\uc2b5\uc73c\ub85c \ubc14\uafc9\ub2c8\ub2e4(JAXE_THEME red). \ub098\uba38\uc9c0\ub294 \uac8c\uc784 \uace0\uc720\uc758 \uc0c9\uc744 \uc720\uc9c0\ud569\ub2c8\ub2e4. \ub7f0\ucc98\uc758 \uc0c9\uc740 \uc7ac\uc2dc\uc791 \uc5c6\uc774 \uc989\uc2dc \ubc14\ub01d\ub2c8\ub2e4.
help.AutoHideHelp|Off(\uae30\ubcf8\uac12): \uc124\uc815 \ud0ed\uc5d0\uc11c \ud558\ub2e8 \ub3c4\uc6c0\ub9d0 \ubc14\ub97c \ud56d\uc0c1 \ud45c\uc2dc\ud569\ub2c8\ub2e4. On: \ub9c8\uc6b0\uc2a4\ub97c \uc124\uc815 \uc635\uc158 \ubc14\ub85c \uc704\uc5d0 \uc62c\ub9ac\uae30 \uc804\uae4c\uc9c0 \ud558\ub2e8 \ub3c4\uc6c0\ub9d0 \ubc14\ub97c \uc228\uae41\ub2c8\ub2e4.
help.Language|\ub7f0\ucc98 \uc790\uccb4 \ud14d\uc2a4\ud2b8(\ud0ed, \uc81c\ubaa9, \ub77c\ubca8, \ub3c4\uc6c0\ub9d0, \ubc84\ud2bc)\uc758 \uc5b8\uc5b4\uc785\ub2c8\ub2e4. \uc7ac\uc2dc\uc791 \uc5c6\uc774 \uc989\uc2dc \ubc14\ub01d\ub2c8\ub2e4. \uc544\uc9c1 \ubc88\uc5ed\ub418\uc9c0 \uc54a\uc740 \ud14d\uc2a4\ud2b8\ub294 \uc601\uc5b4\ub85c \ud45c\uc2dc\ub429\ub2c8\ub2e4.
help.UiScale|1080p, 1440p, 4K \ub514\uc2a4\ud50c\ub808\uc774\uc5d0 \ub9de\uac8c \ub7f0\ucc98 UI \uc804\uccb4(\uae00\uaf34, \ud589 \ub192\uc774, \uc0ac\uc774\ub4dc\ubc14, \uce74\ub4dc, \ubc84\ud2bc)\uc758 \ud06c\uae30\ub97c \uc870\uc808\ud569\ub2c8\ub2e4. Auto\ub294 \ucc3d \ub108\ube44\uc5d0 \ub530\ub77c \ubd80\ub4dc\ub7fd\uac8c \uc870\uc808\ub429\ub2c8\ub2e4.
help.ModMenu|VISE \ubaa8\ub4dc \uba54\ub274 \ubc0f \uc2a4\ud06c\ub9bd\ud2b8 \ud655\uc7a5\uae30\uc785\ub2c8\ub2e4(\uc11c\ub4dc\ud30c\ud2f0, MIT \ub77c\uc774\uc120\uc2a4. \ud55c \ubc88\ub9cc \ub2e4\uc6b4\ub85c\ub4dc). F4 \ub610\ub294 Insert\ub85c \uc5fd\ub2c8\ub2e4. bin\\scripts\uc5d0 Luau \ubaa8\ub4dc 3\uac1c\uac00 \ud3ec\ud568\ub418\uc5b4 \uc788\uc2b5\ub2c8\ub2e4(5\ubd84\ub9c8\ub2e4 Autosave, EarnedIt \uc5c5\uc801, \ubca4\uce58/\uc758\uc790\uc5d0\uc11c \uc4f0\ub294 Nap Mod. \ub3c4\uad6c > VISE \uc2a4\ud06c\ub9bd\ud2b8 \ud3f4\ub354 \uc5f4\uae30). \uc624\ud504\ub77c\uc778 \uc2f1\uae00 \ud50c\ub808\uc774 \uc804\uc6a9\uc785\ub2c8\ub2e4.\nOff: \uc544\uc608 \ubd88\ub7ec\uc624\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.
help.Ultrawide|\uc62c\ubc14\ub978 \uc2dc\uc57c\uac01\uacfc HUD\ub85c \uc6b8\ud2b8\ub77c\uc640\uc774\ub4dc \ud06c\uae30\uc5d0\uc11c \ub80c\ub354\ub9c1\ud569\ub2c8\ub2e4(\ubb34\ub8cc \ucee4\ubba4\ub2c8\ud2f0 \ubaa8\ub4dc\uc774\uba70 \uc81c\uc791\uc790 \uc0ac\uc774\ud2b8\uc5d0\uc11c \ud55c \ubc88 \ub2e4\uc6b4\ub85c\ub4dc).\nAuto: \uc774 \ubaa8\ub2c8\ud130 \uc790\uccb4 \ud06c\uae30\ub97c \uc0ac\uc6a9\ud569\ub2c8\ub2e4(16:9\ubcf4\ub2e4 \ub113\uc744 \ub54c\ub9cc). Off: 16:9, \uc591\uc606\uc5d0 \uac80\uc740 \ub760. 16:9\ubcf4\ub2e4 \ubd80\ub2f4\uc774 \ud06c\ubbc0\ub85c FSR \ub610\ub294 XeSS\uc640 \ud568\uaed8 \uc4f0\uc138\uc694.\n\uc77c\uc2dc\uc815\uc9c0 \uc9c0\ub3c4\uac00 \uae68\uc9c8 \uc218 \uc788\uc2b5\ub2c8\ub2e4. \uc774\uc0c1\ud558\uac8c \ubcf4\uc774\uba74 Off\ub85c \ubc14\uafb8\uc138\uc694.
help.D_texture_detail|\ud14d\uc2a4\ucc98 \uc120\uba85\ub3c4\uc785\ub2c8\ub2e4. \ub0ae\ucd9c\uc218\ub85d \ube44\ub514\uc624 \uba54\ubaa8\ub9ac\ub97c \uc544\ub08d\ub2c8\ub2e4(VRAM 8 GB \uadf8\ub798\ud53d\uce74\ub4dc: \ud55c \ub2e8\uacc4 \ub0ae\ucda4).
help.D_texture_streaming_quality|\uac8c\uc784\uc774 \ud14d\uc2a4\ucc98\ub97c \uc5bc\ub9c8\ub098 \ube60\ub974\uac8c, \uc5bc\ub9c8\ub098 \ub9ce\uc774 \uc2a4\ud2b8\ub9ac\ubc0d\ud558\ub294\uc9c0 \uc815\ud569\ub2c8\ub2e4. \ub192\uc744\uc218\ub85d \ube44\ub514\uc624 \uba54\ubaa8\ub9ac\uc640 \ub514\uc2a4\ud06c \uc18d\ub3c4\uac00 \ub354 \ud544\uc694\ud569\ub2c8\ub2e4.
help.D_lod_scale|\uac74\ubb3c\uacfc \uc624\ube0c\uc81d\ud2b8\uac00 \uc5b4\ub290 \uac70\ub9ac\uae4c\uc9c0 \uc804\uccb4 \ub514\ud14c\uc77c\uc744 \uc720\uc9c0\ud558\ub294\uc9c0 \uc815\ud569\ub2c8\ub2e4. \ub0ae\uc744\uc218\ub85d \ube60\ub985\ub2c8\ub2e4(0.5 = \uc57d +2~3 fps).
help.D_grass_lod|\ud480\uacfc \uc2dd\ubb3c\uc774 \uadf8\ub824\uc9c0\ub294 \uac70\ub9ac\uc785\ub2c8\ub2e4. \ub0ae\uc744\uc218\ub85d \ube60\ub985\ub2c8\ub2e4.
help.D_small_cull_threshold|\uac12\uc774 \ub192\uc744\uc218\ub85d \uba40\ub9ac \uc788\ub294 \uc791\uc740 \uc624\ube0c\uc81d\ud2b8\ub97c \ub354 \uc77c\ucc0d \uc0dd\ub7b5\ud569\ub2c8\ub2e4(\ub354 \ube60\ub974\uc9c0\ub9cc \ud31d\uc778\uc774 \ub298\uc5b4\ub0a8). 0: \uc804\ubd80 \uadf8\ub9bc.
help.D_directional_shadow_quality|\ud0dc\uc591 \uadf8\ub9bc\uc790\uc758 \ub514\ud14c\uc77c\uc785\ub2c8\ub2e4. \uc6b8\ud2b8\ub77c\uc5d0\uc11c\ub294 GPU \ubd80\ub2f4\uc774 \ud07d\ub2c8\ub2e4.
help.D_reflection_quality|\ubc18\uc0ac \ub514\ud14c\uc77c\uc785\ub2c8\ub2e4(\ubb3c, \uc720\ub9ac, \uc790\ub3d9\ucc28).
help.D_global_illumination_quality|\uac04\uc811\uad11 \ud488\uc9c8\uc785\ub2c8\ub2e4. Low\ub294 \ub354 \ube60\ub974\uc9c0\ub9cc \uae5c\ube61\uc785\ub2c8\ub2e4. medium(\ub85c\uc6b0\uc5d4\ub4dc \uae30\ubcf8\uac12)\uc740 \uae5c\ube61\uc774\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4. Ultra\ub294 \ubc18\uc0ac\uc5d0 \uc0c9\uc0c9\uc758 \uc810\uc774 \uc0dd\uaca8\uc11c \uc81c\uacf5\ud558\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.
help.D_volumetrics_quality|\uc548\uac1c, \uad6c\ub984, \ube5b\uc904\uae30\uc785\ub2c8\ub2e4. high\uc640 ultra\uc5d0\uc11c\ub294 GPU \ubd80\ub2f4\uc774 \ud07d\ub2c8\ub2e4.
help.D_particle_quality|\uc5f0\uae30, \ubd88\uaf43, \ud3ed\ubc1c\uc785\ub2c8\ub2e4.
help.D_hair_gpu_memory_budget|\ud5e4\uc5b4 \ub514\ud14c\uc77c\uacfc \uadf8\uc5d0 \uc4f0\uc774\ub294 \ube44\ub514\uc624 \uba54\ubaa8\ub9ac\uc785\ub2c8\ub2e4.
help.D_rt_directional_shadows|\ub808\uc774 \ud2b8\ub808\uc774\uc2f1 \ud0dc\uc591 \uadf8\ub9bc\uc790\uc785\ub2c8\ub2e4(Series X \uc804\uc6a9).
help.D_rt_dynamic_shadows|\uc6c0\uc9c1\uc774\ub294 \ub300\uc0c1\uc758 \ub808\uc774 \ud2b8\ub808\uc774\uc2f1 \uadf8\ub9bc\uc790\uc785\ub2c8\ub2e4(Series X \uc804\uc6a9). Off\uac00 \ub354 \ube60\ub985\ub2c8\ub2e4.
help.D_motion_blur|\uac8c\uc784\uc758 \ubaa8\uc158 \ube14\ub7ec\uc785\ub2c8\ub2e4. \ubaa8\ub4e0 PC\uc5d0\uc11c \uae30\ubcf8\uac12\uc740 Off(Profile = off)\uc774\uba70, On\uc73c\ub85c \ud558\uba74 \ub2e4\uc2dc \ucf1c\uc9d1\ub2c8\ub2e4.
help.Vignette|\ud654\uba74 \uac00\uc7a5\uc790\ub9ac\ub97c \uc5b4\ub461\uac8c \ud558\ub294 \ud6a8\uacfc\uc785\ub2c8\ub2e4. \ubaa8\ub4e0 PC\uc5d0\uc11c \uae30\ubcf8\uac12\uc740 Off\uc774\uba70, On\uc73c\ub85c \ud558\uba74 \uac8c\uc784 \uace0\uc720\uc758 \ud6a8\uacfc\uac00 \ub3cc\uc544\uc635\ub2c8\ub2e4.
help.D_upscaler_sharpening|FSR \ub610\ub294 XeSS \uc774\ud6c4\uc5d0 \uc801\uc6a9\ud558\ub294 \uc0e4\ud504\ub2dd\uc785\ub2c8\ub2e4. \uc2ac\ub77c\uc774\ub354\ub97c 10% \ub2e8\uc704\ub85c \ub4dc\ub798\uadf8\ud558\uc138\uc694. 0%\ub294 \ub054, 100%\ub294 \ucd5c\ub300\uc785\ub2c8\ub2e4. Profile: \ud504\ub85c\ud544 \uc790\uccb4 \uac12.
help.RayTracing|\uac8c\uc784\uc758 \ub808\uc774 \ud2b8\ub808\uc774\uc2f1 \uc870\uba85, \ubc18\uc0ac, \uadf8\ub9bc\uc790\uc785\ub2c8\ub2e4. \ub7f0\ucc98\uc5d0\uc11c \uace0\ub974\ub294 \uc635\uc158\uc774 \uc544\ub2d9\ub2c8\ub2e4. \ub044\uba74 \uc870\uba85\uc774 \uc0c8\uae4c\ub9e3\uac8c \ubcc0\ud569\ub2c8\ub2e4.\nOn: \uac8c\uc784 \uace0\uc720 \ubc29\uc2dd. Off: Series S \ud504\ub85c\ud544\ub85c \uc2e4\ud589\ud569\ub2c8\ub2e4. \uac8c\uc784 \uc790\uccb4\uc758 \ub808\uc774 \ud2b8\ub808\uc774\uc2f1 \uc5c6\ub294 \ubaa8\ub4dc\uc785\ub2c8\ub2e4(\uac00\uc7a5 \ube60\ub974\uc9c0\ub9cc \ub514\ud14c\uc77c\uc774 \uc870\uae08 \uc904\uc5b4\ub4e6).\nProfile: \ud558\uc774\uc5d4\ub4dc(Series X)\ub294 On, \ub85c\uc6b0\uc5d4\ub4dc(Series S)\ub294 Off.
help.CrashData|\uac8c\uc784\uc774 \ud06c\ub798\uc2dc\ud560 \ub54c('device removed')\ub9cc \uc0ac\uc6a9\ud558\uc138\uc694. \ub4dc\ub77c\uc774\ubc84\uac00 \uadf8\ub798\ud53d\uce74\ub4dc\uc758 \uc791\uc5c5 \ub0b4\uc5ed\uc744 \uae30\ub85d\ud574 \ub85c\uadf8\uc5d0 \ud06c\ub798\uc2dc\ub97c \uc77c\uc73c\ud0a8 \uc170\uc774\ub354\uac00 \ud45c\uc2dc\ub429\ub2c8\ub2e4. \uc57d\uac04 \ub290\ub824\uc9d1\ub2c8\ub2e4. \ucf1c\uace0 \ud06c\ub798\uc2dc\uac00 \ub0a0 \ub54c\uae4c\uc9c0 \ud50c\ub808\uc774\ud55c \ub4a4, \ub3c4\uad6c > \ub85c\uadf8 \uc800\uc7a5\uc744 \ub204\ub974\uace0 zip\uc744 \ubcf4\ub0b4 \uc8fc\uc138\uc694.
help.Hdr|HDR \ubaa8\ub2c8\ud130\uc5d0\uc11c HDR10 \ud654\uba74\uc744 \ucd9c\ub825\ud569\ub2c8\ub2e4. \uba3c\uc800 Windows\uc5d0\uc11c HDR\uc744 \ucf1c\uc138\uc694(\uc124\uc815 > \uc2dc\uc2a4\ud15c > \ub514\uc2a4\ud50c\ub808\uc774 > HDR \uc0ac\uc6a9). \ucf1c\uc9c0 \uc54a\uc73c\uba74 \ud654\uba74\uc740 SDR\ub85c \uc720\uc9c0\ub429\ub2c8\ub2e4.\n\uba54\ub274\uc640 HUD\ub294 200 nits\uc5d0 \ub9de\ucda5\ub2c8\ub2e4(\uace0\uae09: JAXE_HDR_PAPER_WHITE=80..500). \ud504\ub808\uc784 \uc0dd\uc131\uacfc \ud568\uaed8 \uc4f8 \uc218 \uc788\uc2b5\ub2c8\ub2e4.
help.FirstPerson|1\uc778\uce6d \uc2dc\uc810\uc73c\ub85c \uc2dc\uc791\ud569\ub2c8\ub2e4(\uce74\uba54\ub77c\uac00 \uce90\ub9ad\ud130\uc758 \ub208 \uc704\uce58). \uac8c\uc784\uc5d0\uc11c\ub294 V(\uce74\uba54\ub77c: \uadfc\uac70\ub9ac, \uc6d0\uac70\ub9ac, 1\uc778\uce6d) \ub610\ub294 F10 \uba54\ub274\ub85c \uc804\ud658\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4.
help.Prompts|\uac8c\uc784\uc5d0 \ud45c\uc2dc\ud560 \ubc84\ud2bc \uc544\uc774\ucf58\uc785\ub2c8\ub2e4. Auto: DualSense/DualShock\uac00 \uc5f0\uacb0\ub418\uba74 PlayStation \uae30\ud638, \ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc \uc0ac\uc6a9 \uc2dc \ud0a4\ucea1, \uadf8 \uc678\uc5d0\ub294 Xbox. \ub2e4\uc74c \uc2e4\ud589\ubd80\ud130 \uc801\uc6a9\ub429\ub2c8\ub2e4.
help.Intro|Skip: \uc2dc\uc791 \uc601\uc0c1\uc744 \uac74\ub108\ub6f0\uace0 \ubc14\ub85c \uac8c\uc784\uc73c\ub85c \ub4e4\uc5b4\uac11\ub2c8\ub2e4. Play: \uc2dc\uc791 \uc601\uc0c1\uc744 \uc7ac\uc0dd\ud569\ub2c8\ub2e4.
help.Ultimate|On: \uac8c\uc784\uc774 \uc5bc\ud2f0\ubc0b \uc5d0\ub514\uc158 \ucf58\ud150\uce20(\uc5bc\ud2f0\ubc0b \uc5c5\uadf8\ub808\uc774\ub4dc\uc640 \ucd94\uac00 \ud329)\ub97c \ubd88\ub7ec\uc635\ub2c8\ub2e4. \uc774\ub97c \uc0ac\uc6a9\ud574 \ub9cc\ub4e0 \uc138\uc774\ube0c\uc5d0\ub294 \ud574\ub2f9 \ucf58\ud150\uce20\uac00 \ud544\uc694\ud569\ub2c8\ub2e4. Off: \uc2a4\ud0e0\ub354\ub4dc \uc5d0\ub514\uc158\ub9cc \uc0ac\uc6a9.
help.StreamBudget|\uac8c\uc784\uc774 \ud14d\uc2a4\ucc98\uc640 \uac74\ubb3c\uc744 \uc2a4\ud2b8\ub9ac\ubc0d\ud560 \ub54c \uadf8\ub798\ud53d\uce74\ub4dc \uba54\ubaa8\ub9ac\ub97c \uc5bc\ub9c8\ub098 \uc4f8\uc9c0 \uc815\ud569\ub2c8\ub2e4. Auto: VRAM 10 GB+ \uadf8\ub798\ud53d\uce74\ub4dc\ub294 \ud50c\ub808\uc774 \uc911 \ub3d9\uc801\uc73c\ub85c \uad00\ub9ac\ud558\uba70, \ube60\ub978 \ud06c\uae30 \uae30\uc900\uc73c\ub85c 2 GB \uc5ec\uc720\ub97c \ub461\ub2c8\ub2e4(Series X 3600 MB, Series S 2000 MB). 10 GB \ubbf8\ub9cc \uadf8\ub798\ud53d\uce74\ub4dc(\uc608: 8 GB)\ub294 \uace0\uc815 \ud480\uc744 \uc720\uc9c0\ud569\ub2c8\ub2e4(Series S / \ub85c\uc6b0\uc5d4\ub4dc\ub294 2000 MB, Series X\ub294 \uadf8\ub798\ud53d\uce74\ub4dc\uc758 \ucd5c\ub300 1/3). 100 MB \ub2e8\uc704(1600-6000 MB)\ub85c \uc9c1\uc811 \uc870\uc815\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4. \uc9c0\uba74/\ubcbd\uc774 \ud750\ub9ac\uac70\ub098 \ub2a6\uac8c \ub098\ud0c0\ub098\uba74 \ub354 \ud06c\uac8c, \uba87 \ubd84 \ub4a4 \ud504\ub808\uc784 \ub808\uc774\ud2b8\uac00 \uc808\ubc18\uc73c\ub85c \ub5a8\uc5b4\uc9c0\uba74 \ub354 \uc791\uac8c \uc124\uc815\ud558\uc138\uc694.
help.Mods|On: mods \ud3f4\ub354(\ub3c4\uad6c > \ubaa8\ub4dc \ud3f4\ub354 \uc5f4\uae30)\uc5d0 \uc788\ub294 \ubaa8\ub4e0 .dll, .asi \ubaa8\ub4dc\uac00 \uac8c\uc784 \uc2dc\uc791 \uc2dc \ub85c\ub4dc\ub418\ubbc0\ub85c \ubaa8\ub4dc\ub97c \ubcc4\ub3c4 \ube4c\ub4dc \uc5c6\uc774 \uacf5\uc720\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4. Off: \ud558\ub098\ub3c4 \ub85c\ub4dc\ud558\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4(\ubaa8\ub4dc\uac00 \ubb38\uc81c\uc758 \uc6d0\uc778\uc778\uc9c0 \ud655\uc778\ud560 \ub54c \uc0ac\uc6a9).
help.D_exposure|\ucd5c\uc885 \ud654\uba74\uc758 \ubc1d\uae30\ub97c \uc2a4\ud1b1(EV) \ub2e8\uc704\ub85c \uc870\uc808\ud569\ub2c8\ub2e4. 0 \ubbf8\ub9cc\uc740 \uc5b4\ub461\uac8c, 0 \ucd08\uacfc\ub294 \ubc1d\uac8c \ud569\ub2c8\ub2e4. \uc2ac\ub77c\uc774\ub354\ub97c 0.25 EV \ub2e8\uc704(-1.00 ~ +1.00)\ub85c \ub4dc\ub798\uadf8\ud558\uc138\uc694. Profile: \ud504\ub85c\ud544 \uc790\uccb4 \uac12. \uac8c\uc784 \uc911\uc5d0\ub3c4 \uc2e4\uc2dc\uac04\uc73c\ub85c \uc870\uc808\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4(F10 > Picture).
help.Extra|\ud14c\uc2a4\ud2b8\uc6a9\uc785\ub2c8\ub2e4. ';'\ub85c \uad6c\ubd84\ud55c KEY=value \uc30d(JAXE_ \uc774\ub984\ub9cc \uac00\ub2a5)\uc774\uba70, \uc704\uc758 \ubaa8\ub4e0 \uc124\uc815 \uc704\uc5d0 \ub9c8\uc9c0\ub9c9\uc73c\ub85c \uc801\uc6a9\ub429\ub2c8\ub2e4. \ubb34\uc5c7\uc744 \ub123\uc5b4\uc57c \ud558\ub294\uc9c0 \uc548\ub0b4\ubc1b\uc740 \uacbd\uc6b0\uac00 \uc544\ub2c8\ub77c\uba74 \ube44\uc6cc \ub450\uc138\uc694. JAXE_ \uc774\ub984\uc744 \uc785\ub825\ud558\uba74 \uc2a4\uc704\uce58\uac00 \ucd94\ucc9c\ub418\uba70, \uc2a4\uc704\uce58 \ubc84\ud2bc\uc5d0\uc11c \uc804\uccb4 \ubaa9\ub85d\uc744 \ubcfc \uc218 \uc788\uc2b5\ub2c8\ub2e4.
tool.Compile Shaders|\uc170\uc774\ub354 \ucef4\ud30c\uc77c
tooldesc.Compile Shaders|\uac8c\uc784\uc774 \ub9cc\ub09c \ubaa8\ub4e0 \uc170\uc774\ub354\ub97c \uc9c0\uae08 \ubaa8\ub4e0 CPU \ucf54\uc5b4\ub85c \ucef4\ud30c\uc77c\ud558\uace0, \uc9c4\ud589 \uc0c1\ud669\uc744 \ucc3d\uc5d0 \ud45c\uc2dc\ud569\ub2c8\ub2e4(\ucc98\uc74c\uc5d0\ub294 10~30\ubd84 \uac78\ub9bd\ub2c8\ub2e4). \uc774\ud6c4\uc5d0\ub294 \ucef4\ud30c\uc77c \uc5c6\uc774 \uac8c\uc784\uc774 \uc2dc\uc791\ub429\ub2c8\ub2e4.
tool.Save Logs|\ub85c\uadf8 \uc800\uc7a5
tooldesc.Save Logs|\ucd5c\uc2e0 \ub85c\uadf8\uc640 \uc124\uc815\uc744 \ubc14\ud0d5\ud654\uba74\uc758 zip \ud30c\uc77c \ud558\ub098\ub85c \ubb36\uc2b5\ub2c8\ub2e4. \ubc84\uadf8 \uc81c\ubcf4\uc6a9\uc785\ub2c8\ub2e4.
tool.Reset Game Settings|\uac8c\uc784 \uc124\uc815 \ucd08\uae30\ud654
tooldesc.Reset Game Settings|\uac8c\uc784 \ub0b4(F10) \uc124\uc815\uc744 \uae30\ubcf8\uac12\uc73c\ub85c \ub418\ub3cc\ub9bd\ub2c8\ub2e4. \ub7f0\ucc98\uc5d0\uc11c \uace0\ub978 \uc124\uc815\uc740 \uc720\uc9c0\ub429\ub2c8\ub2e4.
tool.Fix Shaders|\uc170\uc774\ub354 \ubcf5\uad6c
tooldesc.Fix Shaders|\ud654\uba74\uc774 \uae68\uc838 \ubcf4\uc774\uac70\ub098 \uac8c\uc784\uc774 \ub85c\ub529 \uc911 \ud06c\ub798\uc2dc\ud560 \ub54c \uc170\uc774\ub354 \uce90\uc2dc\ub97c \ub530\ub85c \uce58\uc6cc \ub461\ub2c8\ub2e4. \ub2e4\uc74c \uc2e4\ud589 \ub54c \ubaa8\ub4e0 \uc170\uc774\ub354\ub97c \ub2e4\uc2dc \ucef4\ud30c\uc77c\ud569\ub2c8\ub2e4.
tool.Shader Cache Folder|\uc170\uc774\ub354 \uce90\uc2dc \ud3f4\ub354
tooldesc.Shader Cache Folder|\ucef4\ud30c\uc77c\ub41c \uc170\uc774\ub354\uac00 \uc800\uc7a5\ub418\ub294 \uc704\uce58\uc785\ub2c8\ub2e4(\uc218 GB). \uae30\ubcf8\uac12: C:\uc758 %LOCALAPPDATA%\\jaxe\\cache. \ub2e4\ub978 \ub4dc\ub77c\uc774\ube0c\uc758 \ud3f4\ub354\ub97c \uace0\ub974\uba74 \uce90\uc2dc\uac00 \uadf8\ucabd\uc73c\ub85c \uc774\ub3d9\ud569\ub2c8\ub2e4. \uc774\ub3d9\ub9cc \ud558\uba70 \ub2e4\uc2dc \ucef4\ud30c\uc77c\ud558\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.
tool.Import Save Folder|\uc138\uc774\ube0c \ud3f4\ub354 \uac00\uc838\uc624\uae30
tooldesc.Import Save Folder|\uc138\uc774\ube0c\uac00 \ub4e4\uc5b4 \uc788\ub294 \ud3f4\ub354(\uc555\ucd95\ud558\uc9c0 \uc54a\uc740 \uac83)\ub97c \uace0\ub985\ub2c8\ub2e4. SARC0000~... \ud3f4\ub354\uc774\uac70\ub098 \uadf8 \uc0c1\uc704 \ud3f4\ub354\uba74 \ub429\ub2c8\ub2e4(\uc608\uc804 \uc124\uce58\ubcf8\uc758 data \ud3f4\ub354 \uc804\uccb4\ub3c4 \uac00\ub2a5). \ud604\uc7ac \uc138\uc774\ube0c\ub294 \uba3c\uc800 \ubc31\uc5c5\ub429\ub2c8\ub2e4.
tool.Import Save|\uc138\uc774\ube0c \uac00\uc838\uc624\uae30
tooldesc.Import Save|\uc138\uc774\ube0c\uac00 \ub4e4\uc5b4 \uc788\ub294 zip(SARC0000~... \ud3f4\ub354\uac00 \uc5b4\ub290 \uae4a\uc774\uc5d0 \uc788\uc5b4\ub3c4 \ub428) \ub610\ub294 \ub2e4\ub978 \uc124\uce58\ubcf8\uc758 jaxe.exe\ub97c \uace8\ub77c \uadf8 \uc138\uc774\ube0c\ub97c \ubcf5\uc0ac\ud569\ub2c8\ub2e4. \ud604\uc7ac \uc138\uc774\ube0c\ub294 \uba3c\uc800 \ubc31\uc5c5\ub429\ub2c8\ub2e4.
tool.Reset All Settings|\uc804\uccb4 \uc124\uc815 \ucd08\uae30\ud654
tooldesc.Reset All Settings|\ubaa8\ub4e0 \ub7f0\ucc98 \uc124\uc815\uc744 \uae30\ubcf8\uac12\uc73c\ub85c \ub418\ub3cc\ub9bd\ub2c8\ub2e4(\uac8c\uc784 \ud3f4\ub354, \uce90\uc2dc \ud3f4\ub354, \ud14c\ub9c8\ub294 \uc720\uc9c0). \uac8c\uc784\uc5d0\uc11c F10 > Controls > Reset\uc744 \ub204\ub974\uba74 \uac8c\uc784 \uc790\uccb4 \uc124\uc815\ub3c4 \ub418\ub3cc\uc544\uac11\ub2c8\ub2e4.
tool.Load Save Preset|\uc138\uc774\ube0c \ud504\ub9ac\uc14b
tooldesc.Load Save Preset|jaxe\uc5d0 \ud3ec\ud568\ub41c \uc138\uc774\ube0c(saves\\presets) \uc911 \ud558\ub098\ub85c \uc2dc\uc791\ud569\ub2c8\ub2e4. \ucd08\ubc18 \uc2a4\ud1a0\ub9ac \uc138\uc774\ube0c 2\uac1c, \uc9c4\ud589\ub3c4 70% \uc138\uc774\ube0c, 100% \uc138\uc774\ube0c\uac00 \uc788\uc2b5\ub2c8\ub2e4. \ud604\uc7ac \uc138\uc774\ube0c\ub294 \uba3c\uc800 \ubc31\uc5c5\ub429\ub2c8\ub2e4.
tool.Open Mods Folder|\ubaa8\ub4dc \ud3f4\ub354 \uc5f4\uae30
tooldesc.Open Mods Folder|Mods: \ubaa8\ub4dc\uc758 .dll \ub610\ub294 .asi \ud30c\uc77c\uc744 \uc5ec\uae30\uc5d0 \ub123\uc73c\uc138\uc694. \ub2e4\uc74c\uc5d0 \uac8c\uc784\uc744 \uc2dc\uc791\ud560 \ub54c \ub85c\ub4dc\ub429\ub2c8\ub2e4(\uc2dc\uc2a4\ud15c > Mods\uc5d0\uc11c \uc804\ubd80 \ub04c \uc218 \uc788\uc74c). \ubaa8\ub4dc\ub294 \uc774 \ud30c\uc77c \ud615\ud0dc\ub85c \uacf5\uc720\ud558\uc138\uc694.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames\ub294 \uadf8\ub798\ud53d \ub4dc\ub77c\uc774\ubc84 \uc790\uccb4\uc758 \ud504\ub808\uc784 \uc0dd\uc131 \uae30\ub2a5\uc785\ub2c8\ub2e4. AMD Software (Adrenalin)\uc5d0\uc11c\ub9cc \ucf24 \uc218 \uc788\uc2b5\ub2c8\ub2e4(Gaming > Graphics > AMD Fluid Motion Frames). \uc774 \ubc84\ud2bc\uc740 AMD Software\ub97c \uc5fd\ub2c8\ub2e4. \ucf1c \ub454 \ub3d9\uc548\uc5d0\ub294 \uc5ec\uae30\uc11c \ud504\ub808\uc784 \uc0dd\uc131\uc744 Off\ub85c \uc124\uc815\ud558\uc138\uc694(\uc0dd\uc131\uae30 \ub450 \uac1c\uac00 \ub3d9\uc2dc\uc5d0 \ub3d9\uc791\ud558\uba74 \uc794\uc0c1\uc774 \uc0dd\uae41\ub2c8\ub2e4).
tool.Open Logs|\ub85c\uadf8 \uc5f4\uae30
tooldesc.Open Logs|\uc2e4\ud589\ud560 \ub54c\ub9c8\ub2e4 \ub85c\uadf8\uc640 \uc0ac\uc6a9\ud55c \uc815\ud655\ud55c \uc124\uc815\uc774 \uae30\ub85d\ub429\ub2c8\ub2e4. \ubb38\uc81c\ub97c \uc81c\ubcf4\ud560 \ub54c \ud568\uaed8 \ucca8\ubd80\ud574 \uc8fc\uc138\uc694.
tool.Get XeSS|XeSS \ubc1b\uae30
tooldesc.Get XeSS|Intel \uacf5\uc2dd \ub9b4\ub9ac\uc2a4\uc5d0\uc11c Intel XeSS(\uc5c5\uc2a4\ucf00\uc77c\ub7ec\uc640 \ud504\ub808\uc784 \uc0dd\uc131)\ub97c \ub0b4\ub824\ubc1b\uc544 \uc124\uc815\ud569\ub2c8\ub2e4. \uc57d 60 MB. XeSS\ub97c \ucc98\uc74c \uc120\ud0dd\ud560 \ub54c\ub3c4 \uc790\ub3d9\uc73c\ub85c \uc9c4\ud589\ub429\ub2c8\ub2e4.
tool.Get ANR FG|ANR FG \ubc1b\uae30
tooldesc.Get ANR FG|GitHub \ub9b4\ub9ac\uc2a4\uc5d0\uc11c Apex Neural Rendering FG (V.B20)\ub97c \ub0b4\ub824\ubc1b\uc544 bin\\OptiScaler\\custom\uc5d0 \uc124\uc815\ud569\ub2c8\ub2e4. ANR\uc744 \ucc98\uc74c \uc120\ud0dd\ud560 \ub54c\ub3c4 \uc790\ub3d9\uc73c\ub85c \uc9c4\ud589\ub429\ub2c8\ub2e4.
tool.Open VISE Scripts Folder|VISE \uc2a4\ud06c\ub9bd\ud2b8 \ud3f4\ub354
tooldesc.Open VISE Scripts Folder|VISE Luau \ubaa8\ub4dc(.luau)\ub97c \uc5ec\uae30\uc5d0 \ub123\uc73c\uc138\uc694. \ubaa8\ub4dc \uba54\ub274\uac00 \ucf1c\uc838 \uc788\uc73c\uba74 \ud568\uaed8 \ub85c\ub4dc\ub429\ub2c8\ub2e4(\uc2dc\uc2a4\ud15c > \ubaa8\ub4dc \uba54\ub274).
tool.Export Settings|\uc124\uc815 \ub0b4\ubcf4\ub0b4\uae30
tooldesc.Export Settings|\ubaa8\ub4e0 \ub7f0\ucc98 \uc124\uc815\uc744 \ud30c\uc77c\ub85c \uc800\uc7a5\ud569\ub2c8\ub2e4(\ubcf4\uad00\ud558\uac70\ub098 \ub2e4\ub978 PC\ub85c \uc62e\uae30\uac70\ub098 \uacf5\uc720\ud560 \ub54c). \uac8c\uc784 \ud3f4\ub354\uc640 \uc170\uc774\ub354 \uce90\uc2dc \ud3f4\ub354\ub294 \uc81c\uc678\ub429\ub2c8\ub2e4.
tool.Import Settings|\uc124\uc815 \uac00\uc838\uc624\uae30
tooldesc.Import Settings|\ub0b4\ubcf4\ub0b8 \ud30c\uc77c\uc5d0\uc11c \ub7f0\ucc98 \uc124\uc815\uc744 \ubd88\ub7ec\uc635\ub2c8\ub2e4. \uac8c\uc784 \ud3f4\ub354, \uc170\uc774\ub354 \uce90\uc2dc \ud3f4\ub354, \uace0\uae09 \uc2a4\uc704\uce58\ub294 \uadf8\ub300\ub85c \uc720\uc9c0\ub429\ub2c8\ub2e4.
tool.Check Updates|\uc5c5\ub370\uc774\ud2b8 \ud655\uc778
tooldesc.Check Updates|\uc0c8 \ub9b4\ub9ac\uc2a4\uac00 \uc788\ub294\uc9c0 \ud655\uc778\ud569\ub2c8\ub2e4. \uc124\uc815, \uc138\uc774\ube0c, \uc170\uc774\ub354 \uce90\uc2dc, \ub85c\uadf8\ub294 \uadf8\ub300\ub85c \uc720\uc9c0\ub429\ub2c8\ub2e4. \ucc38\uace0: \uc5c5\ub370\uc774\ud2b8\ud558\uba74 jaxe.ps1\uc774 \uae30\ubcf8 \ub7f0\ucc98\ub85c \ub36e\uc5b4\uc4f0\uc5ec\uc9c0\ubbc0\ub85c, \ubc31\uc5c5\ud574 \ub450\uac70\ub098 \uc5c5\ub370\uc774\ud2b8 \ud6c4 jaxe+\ub97c \ub2e4\uc2dc \uc124\uce58\ud558\uc138\uc694.
sw.JAXE_FRAME_RATE|\ud504\ub808\uc784 \uc81c\ud55c. 0 = \uc81c\ud55c \uc5c6\uc74c, 30\uc740 \uac8c\uc784\uc744 \uc790\uccb4 30 \ud504\ub808\uc784\uc73c\ub85c \ub3cc\ub824 \ud504\ub808\uc784 \uc0dd\uc131\uc73c\ub85c 60\uc744 \ud45c\uc2dc\ud569\ub2c8\ub2e4. \uc81c\ud55c\uc774 \ub192\uc744\uc218\ub85d GPU \uc2dc\uac04\uc744 \ub354 \uc501\ub2c8\ub2e4.
sw.JAXE_RESOLUTION|\ud654\uba74\uacfc HUD\ub97c \ub80c\ub354\ub9c1\ud558\ub294 \ud06c\uae30(WxH). \ubbf8\uc124\uc815 = \uac8c\uc784 \uc790\uccb4 \ud06c\uae30(Series X\uc5d0\uc11c\ub294 4K). \uc791\uc744\uc218\ub85d \ube60\ub985\ub2c8\ub2e4.
sw.JAXE_UPSCALER|\uc0ac\uc6a9\ud560 \uc5c5\uc2a4\ucf00\uc77c\ub7ec: fsr, xess \ub610\ub294 off. \ud504\ub808\uc784 \uc0dd\uc131\uc5d0\ub294 fsr \ub610\ub294 xess\uac00 \ud544\uc694\ud569\ub2c8\ub2e4.
sw.JAXE_UPSCALER_SCALE|\ub80c\ub354 \ubc30\uc728: 1.0 \ub124\uc774\ud2f0\ube0c, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. \ub0ae\uc744\uc218\ub85d \ube60\ub974\uace0 \ud654\uba74\uc740 \ub354 \ud750\ub824\uc9d1\ub2c8\ub2e4.
sw.JAXE_FSR_VERSION|FSR \ubc84\uc804\uc744 \uac15\uc81c\ub85c \uc9c0\uc815\ud569\ub2c8\ub2e4(\uc5c5\uc2a4\ucf00\uc77c\ub7ec\uc640 \ud504\ub808\uc784 \uc0dd\uc131). \ubbf8\uc124\uc815 = \ub4dc\ub77c\uc774\ubc84\uac00 \uc81c\uacf5\ud558\ub294 \ucd5c\uc2e0 \ubc84\uc804.
sw.JAXE_FRAME_GENERATION|\ud504\ub808\uc784 \uc0dd\uc131 \ubc30\uc218\ub85c, JAXE_FRAME_GENERATOR\uc640 \ud568\uaed8 \uc0ac\uc6a9\ud569\ub2c8\ub2e4. \uc6c0\uc9c1\uc784\uc740 \ubd80\ub4dc\ub7ec\uc6cc\uc9c0\uc9c0\ub9cc \uac8c\uc784 \uc18d\ub3c4\ub294 \ube68\ub77c\uc9c0\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4. \uc2e4\uc81c \ud504\ub808\uc784\uc774 \uc57d 40 fps \uc774\uc0c1\uc77c \ub54c \uc0ac\uc6a9\ud558\uc138\uc694.
sw.JAXE_FRAME_GENERATOR|\uc0ac\uc6a9\ud560 \ud504\ub808\uc784 \uc0dd\uc131\uae30: fsr \ub610\ub294 dlss (Apex ANR FG\ub294 dlss\ub97c \uac70\uce69\ub2c8\ub2e4).
sw.JAXE_FSR_FG_VERSION|FSR \ud504\ub808\uc784 \uc0dd\uc131 \ubc84\uc804. RX 9000 \uc2dc\ub9ac\uc988\uac00 \uc544\ub2cc \uadf8\ub798\ud53d\uce74\ub4dc\uc5d0\uc11c\ub294 3.1\uc744 \uc0ac\uc6a9\ud569\ub2c8\ub2e4.
sw.JAXE_XESS_FG|XeSS \ud504\ub808\uc784 \uc0dd\uc131 \ubc30\uc218(2, 3 \ub610\ub294 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: \uc785\ub825 \uc9c0\uc5f0 \uac10\uc18c. FSR 2x \ud504\ub808\uc784 \uc0dd\uc131 \ub610\ub294 \ud504\ub808\uc784 \uc0dd\uc131 \uc5c6\uc774 \uc0ac\uc6a9\ud560 \uc218 \uc788\uc73c\uba70, XeSS\ub098 OptiScaler \ud504\ub808\uc784 \uc0dd\uc131\uacfc\ub294 \ud568\uaed8 \uc4f8 \uc218 \uc5c6\uc2b5\ub2c8\ub2e4.
sw.JAXE_REFLEX|Reflex \uc2a4\uc704\uce58. \ub7f0\ucc98\ub294 Apex ANR FG \uc0ac\uc6a9 \uc2dc \uc774\ub97c \ub055\ub2c8\ub2e4(OptiScaler\ub97c \uac70\uce58\uba74 \ubaa8\ub4e0 \ud504\ub808\uc784\uc774 \uc57d 200 ms \uc9c0\uc5f0\ub418\uc5c8\uc2b5\ub2c8\ub2e4).
sw.JAXE_EVEN_PACING|\ud504\ub808\uc784 \uc0dd\uc131 \uc2dc \ud504\ub808\uc784\uc744 \uade0\ub4f1\ud55c \uac04\uaca9\uc73c\ub85c \uc2dc\uc791\ud558\uc5ec, \ub530\ub77c\uc7a1\uc73c\ub824\uace0 \uc77c\ucc0d \uc2dc\uc791\ub41c \ud504\ub808\uc784\uc774 \ub04a\uae40(\uc800\ub354)\uc73c\ub85c \ubcf4\uc774\uc9c0 \uc54a\uac8c \ud569\ub2c8\ub2e4.
sw.JAXE_DISPLAY_MODE|\ucc3d \ubaa8\ub4dc: borderless, fullscreen \ub610\ub294 windowed.
sw.JAXE_BORDERLESS|1\uc740 \uac8c\uc784 \uc790\uccb4 \uc124\uc815\ubcf4\ub2e4 \uc6b0\uc120\ud558\uc5ec \ubcf4\ub354\ub9ac\uc2a4\ub97c \uac15\uc81c\ud558\uace0, 0\uc740 \ucc3d \ubaa8\ub4dc\uc785\ub2c8\ub2e4. \uac8c\uc784 \uc911\uc5d0\ub294 Alt+Enter\ub85c \uacc4\uc18d \uc804\ud658\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4.
sw.JAXE_BORDERLESS_SHORT|\ucc3d \ub192\uc774\ub97c 1 px \uc904\uc785\ub2c8\ub2e4(240Hz+ DSC \ubaa8\ub2c8\ud130\uc758 No Signal \ud574\uacb0\ucc45). \uc57d\uac04 \ub35c \ubd80\ub4dc\ub7ec\uc6b0\uba70 \uc791\uc5c5 \ud45c\uc2dc\uc904\uc774 \ubcf4\uc77c \uc218 \uc788\uc2b5\ub2c8\ub2e4.
sw.JAXE_NO_TEARING|No Signal \ud574\uacb0\ucc45\uacfc \ud568\uaed8 \uc4f0\ub294 \ud2f0\uc5b4\ub9c1 \ubc29\uc9c0 \ubaa8\ub4dc\ub85c, Windows\uac00 \uacc4\uc18d \ud654\uba74\uc744 \ud569\uc131\ud558\uac8c \ud569\ub2c8\ub2e4.
sw.JAXE_CONTROLS|\uc785\ub825 \ubc29\uc2dd: auto, mnk(\ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc) \ub610\ub294 pad(\ucee8\ud2b8\ub864\ub7ec).
sw.JAXE_MNK|0\uc740 \uae30\ubcf8 \ub9c8\uc6b0\uc2a4\uc640 \ud0a4\ubcf4\ub4dc \uc9c0\uc6d0\uc744 \ub055\ub2c8\ub2e4(\ucee8\ud2b8\ub864\ub7ec \uc804\uc6a9).
sw.JAXE_PROMPTS|\ubc84\ud2bc \uc544\uc774\ucf58: keys, playstation \ub610\ub294 xbox.
sw.JAXE_FIRST_PERSON|1\uc778\uce6d \uc2dc\uc810\uc744 \ucf2d\ub2c8\ub2e4(\uac8c\uc784 \uc911 F7\ub85c \uc804\ud658).
sw.JAXE_HDR|HDR10 \ucd9c\ub825. \ud574\ub2f9 \ubaa8\ub2c8\ud130\uc5d0 Windows HDR\uc774 \ucf1c\uc838 \uc788\uc5b4\uc57c \ud558\uba70, \uadf8\ub807\uc9c0 \uc54a\uc73c\uba74 \ud654\uba74\uc740 SDR\ub85c \uc720\uc9c0\ub429\ub2c8\ub2e4.
sw.JAXE_HDR_PAPER_WHITE|HDR\uc774 \ucf1c\uc9c4 \ub3d9\uc548 SDR \uba54\ub274\uc640 HUD\uc758 \ubc1d\uae30(nits \ub2e8\uc704).
sw.JAXE_STREAM_AUTO|\uac8c\uc784\uc774 \uadf8\ub798\ud53d\uce74\ub4dc \uba54\ubaa8\ub9ac\uc5d0 \ub9de\ucdb0 \uc2a4\ud2b8\ub9ac\ubc0d \uba54\ubaa8\ub9ac \ud480\uc744 \uad00\ub9ac\ud558\uba70, \uba54\ubaa8\ub9ac\uac00 \uac00\ub4dd \ucc30 \ub54c\ub9cc JAXE_STREAM_FLOOR_MB\uae4c\uc9c0 \uc904\uc785\ub2c8\ub2e4.
sw.JAXE_STREAM_FLOOR_MB|\uc704 \uc790\ub3d9 \ud480\uc758 \ud558\ud55c\uac12\uc785\ub2c8\ub2e4(Series X 3600, Series S 2000). \ub108\ubb34 \ub0ae\uc73c\uba74 \uc9c0\uba74\uacfc \ub098\ubb34\uac00 \ube60\uc838 \ubcf4\uc785\ub2c8\ub2e4.
sw.JAXE_CARD_BUDGET_MB|\ud14c\uc2a4\ud2b8\uc6a9: \uadf8\ub798\ud53d\uce74\ub4dc \uba54\ubaa8\ub9ac \uc608\uc0b0\uc774 \uc774 MB \uac12\uc778 \uac83\ucc98\ub7fc \uac8c\uc784\uc744 \uc2e4\ud589\ud569\ub2c8\ub2e4(VRAM 8 GB \uadf8\ub798\ud53d\uce74\ub4dc\ub294 \uc57d 7000).
sw.JAXE_SHADER_OPT|\ub354 \ube60\ub978 \uc170\uc774\ub354 \ubcc0\ud658 \uc635\uc158(\ub124\uc774\ud2f0\ube0c 16\ube44\ud2b8, \uc77c\ubc18 \uacf1\uc148, \uc815\ud655\ud55c min/max, \ud558\ud504 \ubc18\uc62c\ub9bc). \ubcc0\uacbd\ud558\uba74 \uc170\uc774\ub354\ub97c \ud55c \ubc88 \ub2e4\uc2dc \ube4c\ub4dc\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4.
sw.JAXE_FEED_DIRECT|\uadf8\ub798\ud53d \ud799\uc744 \ud0c0\uc774\ud2c0 \uba54\ubaa8\ub9ac\uc5d0\uc11c \uc9c1\uc811 \uacf5\uae09\ud569\ub2c8\ub2e4. RX 9070 XT\uc5d0\uc11c \uc57d +17% fps.
sw.JAXE_PIPELINE_SMOOTH|\ud50c\ub808\uc774 \uc911 \uc170\uc774\ub354\ub97c \ubd80\ub4dc\ub7fd\uac8c \ucef4\ud30c\uc77c\ud569\ub2c8\ub2e4(Compile: Smooth). \ucc98\uc74c \ub9cc\ub098\ub294 \ud30c\uc774\ud504\ub77c\uc778\uc774 \ud504\ub808\uc784\uc744 \ub35c \uba48\ucda5\ub2c8\ub2e4.
sw.JAXE_PRELOAD_THREADS|\uc170\uc774\ub354 \ube4c\ub4dc \uc2a4\ub808\ub4dc: low, medium \ub610\ub294 max. \ucef4\ud30c\uc77c \uc911 \ud06c\ub798\uc2dc(amdxc64)\uac00 \ub098\uac70\ub098 CPU\uc640 RAM\uc774 \ubd80\uc871\ud560 \ub54c\ub294 \uc801\uac8c \uc4f0\ub294 \ud3b8\uc774 \ub3c4\uc6c0\uc774 \ub429\ub2c8\ub2e4.
sw.JAXE_LOAD_RESET|0\uc740 \ub85c\ub529 \ud6c4 \uc790\ub3d9 \ud504\ub808\uc784 \ub9ac\uc14b\uc744 \ub055\ub2c8\ub2e4(\ub7f0\ucc98\ub294 VRAM 12 GB \ubbf8\ub9cc \uadf8\ub798\ud53d\uce74\ub4dc\uc5d0\uc11c \uc774\ub97c \ucf2d\ub2c8\ub2e4).
sw.JAXE_HEAP_FIRST_LANE|AMD \ud06c\ub798\uc2dc \uc218\uc815 1\ubd80: \ub514\uc2a4\ud06c\ub9bd\ud130 \ud799 \uc778\ub371\uc2a4\ub97c \uc6e8\uc774\ube0c\ub2f9 \ud558\ub098\uc758 \uac12\uc73c\ub85c \uc77d\uc2b5\ub2c8\ub2e4. 0\uc740 \uac15\uc81c\ub85c \ub055\ub2c8\ub2e4.
sw.JAXE_MESH_COUNTS|AMD \ud06c\ub798\uc2dc \uc218\uc815 2\ubd80: \uba54\uc2dc \ud504\ub85c\uadf8\ub7a8\uc774 \uc2e4\uc81c\ub85c \uae30\ub85d\ud558\ub294 \uac1c\uc218\ub97c \uc120\uc5b8\ud569\ub2c8\ub2e4.
sw.JAXE_OWNED_SLAB|GPU \uc804\uc6a9 \uc0ac\ubcf8\uc744 \uacf5\uc720 \ud799\uc5d0 \ub450\uc9c0 \uc54a\ub3c4\ub85d \ud558\uc5ec, AMD RX 7000 (RDNA 3) \uadf8\ub798\ud53d\uce74\ub4dc\uc5d0\uc11c \uc6d4\ub4dc \ub85c\ub529 \uc911 GPU\uac00 \uba48\ucd94\ub294 \ud604\uc0c1\uc744 \ubc29\uc9c0\ud569\ub2c8\ub2e4.
sw.JAXE_D3D12_DRED|\ud06c\ub798\uc2dc \ub370\uc774\ud130: GPU \ud06c\ub798\uc2dc \uc0c1\uc138 \uc815\ubcf4\ub97c \uae30\ub85d\ud569\ub2c8\ub2e4. \ud504\ub808\uc784 \ub808\uc774\ud2b8\uac00 \ub5a8\uc5b4\uc9d1\ub2c8\ub2e4(\ub2e4\ub978 \ud658\uacbd\uc5d0\uc11c \uc57d 13% \uce21\uc815). \ud06c\ub798\uc2dc\ub97c \uc7a1\uc544\ub0bc \ub54c\ub9cc \uc0ac\uc6a9\ud558\uc138\uc694.
sw.JAXE_PERF_OVERLAY|\uc2dc\uc791\ud560 \ub54c F9 \uc131\ub2a5 \ud328\ub110\uc744 \ucf2d\ub2c8\ub2e4.
sw.JAXE_NO_MODS|1\uc740 mods \ud3f4\ub354\uc758 \ubaa8\ub4dc\ub97c \ud558\ub098\ub3c4 \ub85c\ub4dc\ud558\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.
sw.JAXE_OWNED_ADDONS|0 = \uc2a4\ud0e0\ub354\ub4dc \uc5d0\ub514\uc158: \uc5bc\ud2f0\ubc0b \uc5c5\uadf8\ub808\uc774\ub4dc\uc640 \ucd94\uac00 \ud329 \ucf58\ud150\uce20 \uc5c6\uc74c.
sw.JAXE_COOP|2\uc778 \ud611\ub3d9(\uc2e4\ud5d8\uc801 \uae30\ub2a5)\uc774 \ub85c\ub4dc\ub418\uc5b4 \ub300\uae30 \uc911\uc785\ub2c8\ub2e4. F6\uc73c\ub85c \ud638\uc2a4\ud2b8\ud558\uac70\ub098 \ucc38\uac00\ud558\uba70, LAN \ub610\ub294 VPN\uc744 \uc9c0\uc6d0\ud569\ub2c8\ub2e4.
sw.JAXE_VIGNETTE|\uac8c\uc784\uc758 \uc5b4\ub450\uc6b4 \ud654\uba74 \uac00\uc7a5\uc790\ub9ac \ud6a8\uacfc\ub97c \ub418\uc0b4\ub9bd\ub2c8\ub2e4(\uae30\ubcf8\uac12\uc740 \uaebc\uc9d0).
sw.JAXE_DOF|\ud0c0\uc774\ud2c0\uc758 \ud53c\uc0ac\uacc4 \uc2ec\ub3c4\ub97c \uc720\uc9c0\ud569\ub2c8\ub2e4(\uae30\ubcf8\uac12\uc740 \uaebc\uc9d0). \uc77c\ubd80 \ud504\ub85c\uadf8\ub7a8\uc774 \ud55c \ubc88 \ub2e4\uc2dc \ubcc0\ud658\ub429\ub2c8\ub2e4.
sw.JAXE_THEME|\uac8c\uc784 F9 / F10 \uc624\ubc84\ub808\uc774\uc758 \uc5b4\ub450\uc6b4 \ubaa8\uc2b5(Red, Santos, Gold \ud14c\ub9c8\uac00 \uc124\uc815).
sw.title|\uc2a4\uc704\uce58 - JAXE_ \ub808\ud37c\ub7f0\uc2a4
sw.note|\uace0\uae09 \uc2a4\uc704\uce58\ub294 ';'\ub85c \uad6c\ubd84\ud55c KEY=value \uc30d(JAXE_ \uc774\ub984\ub9cc \uac00\ub2a5)\uc774\uba70, \ub2e4\ub978 \ubaa8\ub4e0 \uc124\uc815 \uc704\uc5d0 \ub9c8\uc9c0\ub9c9\uc73c\ub85c \uc801\uc6a9\ub429\ub2c8\ub2e4. \uae30\ubcf8 = \ubaa8\ub4e0 \uc120\ud0dd\uc774 \uae30\ubcf8\uac12\uc77c \ub54c \ub7f0\ucc98\uac00 \uc124\uc815\ud558\ub294 \uac12, \ud604\uc7ac \uc801\uc6a9 = \uc9c0\uae08 \uc120\ud0dd\ub300\ub85c \ub2e4\uc74c \uc2e4\ud589 \uc2dc \uc124\uc815\ub418\ub294 \uac12(\ub2e4\ub978 \uac12\uc740 \uac15\uc870\uc0c9\uc73c\ub85c \ud45c\uc2dc). \ud589\uc744 \uace0\ub974\uace0 \uac12\uc744 \uc218\uc815\ud55c \ub4a4 '\uc2a4\uc704\uce58 \ucd94\uac00'\ub97c \ub204\ub974\uc138\uc694.
sw.colName|\uc2a4\uc704\uce58 \uc774\ub984
sw.colStock|\uae30\ubcf8\uac12
sw.colActive|\ud604\uc7ac \uc801\uc6a9 \uac12
sw.colDesc|\uae30\ub2a5 / \uc131\ub2a5 \uc601\ud5a5
sw.pick|\uc704\uc5d0\uc11c \uc2a4\uc704\uce58\ub97c \uace0\ub974\uba74 \uae30\ub2a5\uc744 \ubcfc \uc218 \uc788\uc2b5\ub2c8\ub2e4.
sw.value|\uac12
sw.insert|\uc2a4\uc704\uce58 \ucd94\uac00
sw.status|\ud589\uc744 \ub354\ube14\ud074\ub9ad\ud558\uac70\ub098 '\uc2a4\uc704\uce58 \ucd94\uac00'\ub97c \ub204\ub974\uba74 \uace0\uae09 \uc2a4\uc704\uce58\uc5d0 \ucd94\uac00\ub429\ub2c8\ub2e4.
sw.pickFirst|\uba3c\uc800 \ubaa9\ub85d\uc5d0\uc11c \uc2a4\uc704\uce58\ub97c \uace0\ub974\uc138\uc694.
sw.semi|\uac12\uc5d0\ub294 \uc138\ubbf8\ucf5c\ub860\uc744 \ub123\uc744 \uc218 \uc5c6\uc2b5\ub2c8\ub2e4.
sw.added|{0}={1}\uc744(\ub97c) \uace0\uae09 \uc2a4\uc704\uce58\uc5d0 \ucd94\uac00\ud588\uc2b5\ub2c8\ub2e4.
sw.vramUnknown|VRAM \uc54c \uc218 \uc5c6\uc74c
sw.genUnknown|\uc138\ub300 \uc54c \uc218 \uc5c6\uc74c
sw.hwYes|\uac15\uc870\uc0c9\uc73c\ub85c \ud45c\uc2dc\ub41c \uc2a4\uc704\uce58\ub294 \ub0b4 \ud558\ub4dc\uc6e8\uc5b4\uc5d0 \uc801\uc6a9\ub429\ub2c8\ub2e4: {0} ({1}, {2}).
sw.hwNo|\ub0b4 \ud558\ub4dc\uc6e8\uc5b4\uc5d0 \uc801\uc6a9\ub418\ub294 GPU \uc804\uc6a9 \uc2a4\uc704\uce58\uac00 \uc5c6\uc2b5\ub2c8\ub2e4: {0} ({1}, {2}).
ctl.note|\ucee8\ud2b8\ub864\ub7ec \ub808\uc774\uc544\uc6c3 1/3 \uae30\uc900 \uae30\ubcf8 \ubc30\uce58(v2026.12.09.2)\uc785\ub2c8\ub2e4. \uac8c\uc784\uc5d0\uc11c F10 -> Controls\ub85c \uc2e4\uc2dc\uac04\uc73c\ub85c \ud0a4\ub97c \ub2e4\uc2dc \uc9c0\uc815\ud558\uac70\ub098(F10 -> Controls -> Reset\uc73c\ub85c \uae30\ubcf8\uac12 \ubcf5\uc6d0), bin\\bindings.ini\ub97c \uc9c1\uc811 \ud3b8\uc9d1\ud558\uc138\uc694(\ud0a4\ub294 \uc27c\ud45c\ub85c \uad6c\ubd84).
ctl.noBindings|bindings.ini\uac00 \uc544\uc9c1 \ub9cc\ub4e4\uc5b4\uc9c0\uc9c0 \uc54a\uc558\uc2b5\ub2c8\ub2e4. \uac8c\uc784\uc5d0\uc11c \ud0a4\ub97c \ubc14\uafb8\uac70\ub098(F10 > Controls) \uc774 \ubc84\uc804\uc73c\ub85c \uac8c\uc784\uc744 \ucc98\uc74c \uc2e4\ud589\ud558\uace0 \ub098\uba74 bin \ud3f4\ub354\uc5d0 \uc0dd\uc131\ub429\ub2c8\ub2e4.
g.On foot|\ub3c4\ubcf4
g.In a vehicle|\ucc28\ub7c9 \ud0d1\uc2b9 \uc911
g.Everywhere|\uacf5\ud1b5
g.jaxe keys|jaxe \ud0a4
g.Launcher hotkeys|\ub7f0\ucc98 \ub2e8\ucd95\ud0a4
g.W A S D / Mouse|W A S D / \ub9c8\uc6b0\uc2a4
g.Left / Right Mouse|\ub9c8\uc6b0\uc2a4 \uc67c\ucabd / \uc624\ub978\ucabd \ubc84\ud2bc
g.Tab (hold)|Tab (\ub204\ub974\uace0 \uc788\uae30)
g.C / Middle Mouse|C / \ub9c8\uc6b0\uc2a4 \uac00\uc6b4\ub370 \ubc84\ud2bc
g.Caps Lock / Mouse 4|Caps Lock / \ub9c8\uc6b0\uc2a4 4
g.Aircraft|\ud56d\uacf5\uae30
g.Alt (hold)|Alt (\ub204\ub974\uace0 \uc788\uae30)
g.Move / Look|\uc774\ub3d9 / \uc2dc\uc810
g.Shoot / Aim|\uc0ac\uaca9 / \uc870\uc900
g.Sprint|\ub2ec\ub9ac\uae30
g.Jump / Climb|\uc810\ud504 / \uc624\ub974\uae30
g.Crouch / Stealth|\uc6c5\ud06c\ub9ac\uae30 / \uc740\uc2e0
g.Reload / Melee|\uc7ac\uc7a5\uc804 / \uadfc\uc811 \uacf5\uaca9
g.Cover|\uc5c4\ud3d0
g.Interact / Talk|\uc0c1\ud638\uc791\uc6a9 / \ub300\ud654
g.Enter vehicle|\ucc28\ub7c9 \ud0d1\uc2b9
g.Weapon wheel|\ubb34\uae30 \ud720
g.Look behind|\ub4a4\ub3cc\uc544\ubcf4\uae30
g.Focus / Special (LS + RS)|\uc9d1\uc911 / \ud2b9\uc218 \ub2a5\ub825 (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|\uce74\uba54\ub77c: \uadfc\uac70\ub9ac -> \uc6d0\uac70\ub9ac -> 1\uc778\uce6d -> \uadfc\uac70\ub9ac
g.Gas / Brake-Reverse / Steer|\uac00\uc18d / \ube0c\ub808\uc774\ud06c\u00b7\ud6c4\uc9c4 / \uc870\ud5a5
g.Handbrake|\ud578\ub4dc\ube0c\ub808\uc774\ud06c
g.Leave vehicle|\ucc28\ub7c9 \ud558\ucc28
g.Horn|\uacbd\uc801
g.Radio (Left Arrow or 3 too)|\ub77c\ub514\uc624 (Left Arrow \ub610\ub294 3\ub3c4 \uac00\ub2a5)
g.Vehicle weapons (bumpers)|\ucc28\ub7c9 \ubb34\uae30 (\ubc94\ud37c)
g.Lean forward / back|\uc55e / \ub4a4\ub85c \uae30\uc6b8\uc774\uae30
g.B button (vehicle action)|B \ubc84\ud2bc (\ucc28\ub7c9 \ub3d9\uc791)
g.W A S D stick, Shift throttle, Ctrl brake|W A S D \uc2a4\ud2f1, Shift \uc2a4\ub85c\ud2c0, Ctrl \ube0c\ub808\uc774\ud06c
g.Pause menu / Map|\uc77c\uc2dc\uc815\uc9c0 \uba54\ub274 / \uc9c0\ub3c4
g.Phone|\ud734\ub300\ud3f0
g.D-pad down|\ubc29\ud5a5 \ud328\ub4dc \uc544\ub798
g.D-pad right|\ubc29\ud5a5 \ud328\ub4dc \uc624\ub978\ucabd
g.Accept / Back|\ud655\uc778 / \ub4a4\ub85c
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|\ub9c8\uc6b0\uc2a4\uac00 \uc624\ub978\ucabd \uc2a4\ud2f1\uc744 \ub300\uc2e0\ud569\ub2c8\ub2e4 (\uc790\ubb3c\uc1e0 \ub530\uae30, \ucc28\ub7c9 \ud0c8\ucde8, \ub09a\uc2dc)
g.Right stick by keys|\ud0a4\ub85c \uc624\ub978\ucabd \uc2a4\ud2f1 \uc870\uc791
g.In-game settings and key rebinding|\uac8c\uc784 \ub0b4 \uc124\uc815 \ubc0f \ud0a4 \uc7ac\uc9c0\uc815
g.Performance panel (Full -> FPS only -> Off)|\uc131\ub2a5 \ud328\ub110 (\uc804\uccb4 -> FPS\ub9cc -> \ub054)
g.Copy the current frame (panel included) to the clipboard|\ud604\uc7ac \ud654\uba74(\ud328\ub110 \ud3ec\ud568)\uc744 \ud074\ub9bd\ubcf4\ub4dc\uc5d0 \ubcf5\uc0ac
g.First-person toggle (also the mod menu when enabled)|1\uc778\uce6d \uc804\ud658 (\ud65c\uc131\ud654 \uc2dc \ubaa8\ub4dc \uba54\ub274 \uacb8\uc6a9)
g.Mouse capture toggle|\ub9c8\uc6b0\uc2a4 \ucea1\ucc98 \uc804\ud658
g.Co-op menu (when enabled)|\ud611\ub3d9 \uba54\ub274 (\ud65c\uc131\ud654 \uc2dc)
g.Fullscreen / Window|\uc804\uccb4 \ud654\uba74 / \ucc3d \ubaa8\ub4dc
g.Switch tabs|\ud0ed \uc804\ud658
g.Cycle tabs|\ud0ed \uc21c\ud658
g.Launch (PLAY - F5)|\uc2e4\ud589 (\ud50c\ub808\uc774 - F5)
g.Clear search / Close|\uac80\uc0c9 \uc9c0\uc6b0\uae30 / \ub2eb\uae30
log.mods|\ucee4\uc2a4\ud140 \ub7f0\ucc98 \uc5d0\ub514\uc158 (\uae30\ubcf8 JAXE \ub300\ube44)\n------------------------------------------------------------\n\n1. \ud14c\ub9c8\uc640 \uc0c9\uc0c1\n   - \uc2dc\uc2a4\ud15c > \ud14c\ub9c8\uc5d0\uc11c 7\uac00\uc9c0 \ud14c\ub9c8\ub97c \uc120\ud0dd\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4: Purple (\uc120\uc14b \uace8\ub4dc-\uc624\ub80c\uc9c0 \ud3ec\uc778\ud2b8, \uc624\ub978\ucabd \uc544\ub798 \uc57c\uc790\uc218 \uc2e4\ub8e8\uc5e3), Red (\ud06c\ub9bc\uc2a8, \uc740\uc740\ud55c \uce74\ubcf8 \ubb34\ub2ac), Midnight (\uc2ac\ub808\uc774\ud2b8 \ub124\uc774\ube44\uc640 \uc77c\ub809\ud2b8\ub9ad \uc2dc\uc548, \ubbf8\uc138 \ub3c4\ud2b8 \uadf8\ub9ac\ub4dc), Santos (\uadf8\ub798\ud30c\uc774\ud2b8\uc640 \uc5d0\uba54\ub784\ub4dc \uadf8\ub9b0, \uc591\uc606\uc5d0 \ub85c\uc2a4 \uc0b0\ud1a0\uc2a4 \uc2a4\uce74\uc774\ub77c\uc778 \uc2e4\ub8e8\uc5e3), Gold (\uc635\uc2dc\ub514\uc5b8\uacfc \ub7ed\uc154\ub9ac \uace8\ub4dc, \ud0c0\uc77c\ud615 \uc6cc\ud130\ub9c8\ud06c \ud328\ud134), Synth (\uc544\uc6c3\ub7f0 \ud50c\ub7fc\uacfc \ub124\uc628 \ub85c\uc988 \ub9c8\uc820\ud0c0, \ub808\ud2b8\ub85c \uadf8\ub9ac\ub4dc \ub77c\uc778), Slate (\uae54\ub054\ud55c \ub274\ud2b8\ub7f4 \uc2a4\ud29c\ub514\uc624 \uadf8\ub808\uc774\uc640 \ucfe8 \uc2e4\ubc84 \ud3ec\uc778\ud2b8).\n   - \uc2e4\uc2dc\uac04 \uc989\uc2dc \uc804\ud658\uc73c\ub85c \ucc3d \uc804\uccb4, \uc2ac\ub77c\uc774\ub354, \uce74\ub4dc, \ubc30\uacbd, \uc0c1\ub2e8 \uac15\uc870 \ubc14, Windows 11 \uc81c\ubaa9 \ud45c\uc2dc\uc904\uc774 \uc7ac\uc2dc\uc791 \uc5c6\uc774 \ud55c \ud504\ub808\uc784\uc5d0 \ub2e4\uc2dc \uadf8\ub824\uc9d1\ub2c8\ub2e4.\n   - Red, Santos, Gold\ub294 \uac8c\uc784 \ub0b4 F9/F10 \uc624\ubc84\ub808\uc774\ub97c \ub2e4\ud06c \ubaa8\ub4dc\ub85c \ub9de\ucd94\uba70(JAXE_THEME=red), \ubaa8\ub4e0 \ud14c\ub9c8\ub294 JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB)\ub97c \ub0b4\ubcf4\ub0c5\ub2c8\ub2e4.\n   - \uc2dc\uc2a4\ud15c\uc758 UI \ud06c\uae30: \uc790\ub3d9 \ub610\ub294 75%-150%\ub85c 1080p, 1440p, 4K \ud654\uba74\uc5d0 \ub9de\uac8c \uae00\uaf34, \ud589 \ub192\uc774, \uc0ac\uc774\ub4dc\ubc14, \uce74\ub4dc, \ubc84\ud2bc\uc744 \uc870\uc808\ud569\ub2c8\ub2e4. \uc120\ud0dd \uc0ac\ud56d\uc778 \ub3c4\uc6c0\ub9d0 \ubc14 \uc790\ub3d9 \uc228\uae40(\uae30\ubcf8\uac12 \uaebc\uc9d0)\uc740 \ud3ec\uc778\ud130\uac00 \uc124\uc815 \uc704\uc5d0 \uc788\uc744 \ub54c\ub9cc \ud558\ub2e8 \ub3c4\uc6c0\ub9d0 \ubc14\ub97c \ud45c\uc2dc\ud569\ub2c8\ub2e4.\n   - \ucd5c\uace0 \ud654\uc9c8 \ud45c\uc2dc: \ud50c\ub808\uc774 \ud0ed\uc758 \u2605 Ultra - Maxed PC \ud504\ub85c\ud544 \uce74\ub4dc\uc640 \uadf8\ub798\ud53d\u00b7\ub514\ud14c\uc77c\uc758 \ucd5c\uace0 \ud654\uc9c8 \uc635\uc158\uc5d0 \ubd99\ub294 \u2605 \ud45c\uc2dc.\n   - \ud14c\ub9c8 \uac15\uc870\uc0c9\uc758 jaxe+ \uc81c\ubaa9 \ud45c\uc2dc\uc904 \ubc0f \uc0ac\uc774\ub4dc\ubc14 \ub85c\uace0, \ubaa8\ub4e0 \ud398\uc774\uc9c0\uc5d0\uc11c \ud14c\ub9c8\ub97c \ub530\ub974\ub294 \ub9de\ucda4 \ub2e4\ud06c \uc2a4\ud06c\ub864\ubc14.\n   - GPU \uc778\uc2dd \uc2a4\uc704\uce58: \uc2a4\uc704\uce58 \uac00\uc774\ub4dc\uac00 \uac10\uc9c0\ub41c GPU\uc5d0 \uc911\uc694\ud55c JAXE_ \uc2a4\uc704\uce58\ub97c \uac15\uc870 \ud45c\uc2dc\ud569\ub2c8\ub2e4.\n   - \ub3c4\uad6c\uc758 \uc2e4\ud589 \uc815\ubcf4 \ubcf5\uc0ac\ub294 \uac10\uc9c0\ub41c GPU/VRAM, \ud65c\uc131 \ud504\ub85c\ud544, \ud574\uc0c1\ub3c4, \uc5c5\uc2a4\ucf00\uc77c\ub7ec, JAXE_ \uc2a4\uc704\uce58\ub97c \ubb38\uc81c \ud574\uacb0\uc6a9\uc73c\ub85c \ud074\ub9bd\ubcf4\ub4dc\uc5d0 \ubcf5\uc0ac\ud569\ub2c8\ub2e4.\n   - \uc2dc\uc2a4\ud15c > \uc5b8\uc5b4\uc5d0\uc11c Espa\u00f1ol (Spanish)\ucc98\ub7fc \uc774\uc911 \uc5b8\uc5b4 \uc774\ub984\uc73c\ub85c \ud45c\uc2dc\ub418\ub294 11\uac1c \uc5b8\uc5b4: English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. \uc120\ud0dd\ud558\uba74 \ub7f0\ucc98 \uc804\uccb4\uac00 \uc989\uc2dc \ubc14\ub014\uba70 \uc7ac\uc2dc\uc791\uc774 \ud544\uc694 \uc5c6\uc2b5\ub2c8\ub2e4.\n\n2. \ubc18\uc751\ud615 \ub808\uc774\uc544\uc6c3, \ud06c\uae30 \uc870\uc808, \ucc3d \uc0c1\ud0dc \uae30\uc5b5\n   - \ud398\uc774\uc9c0\ub294 \ucd5c\ub300 \ub108\ube44 1000 px\uae4c\uc9c0 \uac00\ub85c \uc911\uc559 \uc815\ub82c\ub429\ub2c8\ub2e4. \ucc3d\uc774 \ucee4\uc9c0\uba74 \uae00\uaf34\uc740 \ucd5c\ub300 1.20\ubc30\uae4c\uc9c0 \ucee4\uc9c0\uace0 \ucee8\ud2b8\ub864\uc740 420 px\uc5d0\uc11c 540 px\ub85c \ub113\uc5b4\uc9d1\ub2c8\ub2e4.\n   - \ucc3d\uc744 \ucd5c\ub300\ud654\ud558\uba74 \uc138\ub85c \uacf5\uac04 \ud655\ubcf4\ub97c \uc704\ud574 \ud558\ub2e8 \ubc14(92 -> 62 px)\uc640 \ud50c\ub808\uc774 - F5 \ubc84\ud2bc(56 -> 40 px)\uc774 \uc810\ucc28 \uc587\uc544\uc9c0\uace0, \ub3c4\uc6c0\ub9d0 \ud328\ub110\uc740 \ub3d9\uc801\uc73c\ub85c \ub298\uc5b4\ub098(\ucd5c\ub300 260 px) \uae34 \uc124\uba85\ub3c4 \uc798\ub9ac\uc9c0 \uc54a\uc2b5\ub2c8\ub2e4.\n   - \ub354\ube14 \ubc84\ud37c\ub9c1 \ucc3d\uacfc ResizeEnd \ub808\uc774\uc544\uc6c3 \uac31\uc2e0\uc73c\ub85c \ubd80\ub4dc\ub7fd\uac8c \ub4dc\ub798\uadf8\ud560 \uc218 \uc788\uc73c\uba70, winpos.json\uc5d0 \ucc3d \ud06c\uae30, \uc704\uce58, \ucd5c\ub300\ud654 \uc0c1\ud0dc\ub97c \uc800\uc7a5\ud569\ub2c8\ub2e4.\n\n3. \uc804\uccb4 \ud0ed \ud1b5\ud569 \uac80\uc0c9\n   - \uc0ac\uc774\ub4dc\ubc14 \uac80\uc0c9\ucc3d(Ctrl+F)\uc740 \uc790\ub3d9 \uc644\uc131\uc73c\ub85c \uc124\uc815 \uc774\ub984\uc744 \ucd94\ucc9c\ud558\uace0, \uadf8\ub798\ud53d, \ub514\ud14c\uc77c, \uc2dc\uc2a4\ud15c\uc744 \ud55c\uaebc\ubc88\uc5d0 \uac80\uc0c9\ud574 \ud1b5\ud569 \uac80\uc0c9 \uacb0\uacfc \ud654\uba74\uc5d0 [\uadf8\ub798\ud53d], [\ub514\ud14c\uc77c], [\uc2dc\uc2a4\ud15c] \ud0dc\uadf8\uc640 \uc2e4\uc2dc\uac04 \ucee8\ud2b8\ub864\ub85c \ubcf4\uc5ec \uc90d\ub2c8\ub2e4.\n   - \uac80\uc0c9\ucc3d\uc744 \ube44\uc6b0\uac70\ub098 x\ub97c \ud074\ub9ad\ud558\uac70\ub098 Esc\ub97c \ub204\ub974\uba74 \uac80\uc0c9\uc744 \uc885\ub8cc\ud558\uace0 \uc774\uc804 \ud0ed\uc73c\ub85c \ub3cc\uc544\uac11\ub2c8\ub2e4.\n\n4. \ucee4\uc2a4\ud140 \uc2ac\ub77c\uc774\ub354\uc640 \ubcf5\uc6d0\ub41c \uc5c5\uc2a4\ucf00\uc77c \ubc30\uc728\n   - \ub514\ud14c\uc77c\uc758 \uc0e4\ud504\ub2dd(0% \ub054 ~ 100%, 10% \ub2e8\uc704)\uacfc \ub178\ucd9c(-1.00 ~ +1.00 EV, 0.25 \ub2e8\uc704)\uc5d0 \ud14c\ub9c8\uc5d0 \ub9de\ucd98 \ucee4\uc2a4\ud140 \uc2ac\ub77c\uc774\ub354\ub97c \uc81c\uacf5\ud558\uba70, \uac01\uac01 Profile \uc804\ud658 \ubc84\ud2bc\uc774 \uc788\uc2b5\ub2c8\ub2e4.\n   - \uc5c5\uc2a4\ucf00\uc77c \ud488\uc9c8\uacfc \uc2e4\ud589 \ubc30\uc728\uc5d0 Ultra Quality (0.77x)\uc640 Ultra Performance (0.33x)\ub97c \ubcf5\uc6d0\ud558\uace0, FSR/\uc5c5\uc2a4\ucf00\uc77c\ub7ec \ubc30\uc728 \uc124\uba85\uc744 \ud655\uc7a5\ud588\uc2b5\ub2c8\ub2e4.\n\n5. \ubcc0\uacbd \uc124\uc815 \ucd94\uc801\uacfc \ud0ed\ubcc4 \ucd08\uae30\ud654\n   - \ubcc0\uacbd\ud55c \uc124\uc815\uc740 \uac15\uc870\uc0c9 \uc810\uacfc \uc0c9\uc774 \uc785\ud600\uc9c4 \ub77c\ubca8\ub85c \ud45c\uc2dc\ub418\uba70, \uadf8\ub798\ud53d, \ub514\ud14c\uc77c, \uc2dc\uc2a4\ud15c \ud0ed\uc5d0\ub294 \uc2e4\uc2dc\uac04 \ubcc0\uacbd \uac1c\uc218\uac00, \uc2e4\ud589 \ubc14\uc5d0\ub294 [n\uac1c \uc0ac\uc6a9\uc790 \uc124\uc815] \ubc30\uc9c0\uac00 \ud45c\uc2dc\ub429\ub2c8\ub2e4.\n   - \uc624\ub978\ucabd \uc704\uc758 \ud0ed \ucd08\uae30\ud654 \ubc84\ud2bc\uc740 \ud655\uc778 \ud6c4 \ud574\ub2f9 \ud0ed\uc758 \uc124\uc815\ub9cc \uae30\ubcf8\uac12\uc73c\ub85c \ub418\ub3cc\ub9bd\ub2c8\ub2e4.\n\n6. \ud50c\ub808\uc774 \ud0ed \uac1c\uc120, \uc0ac\uc6a9\uc790 \ud504\ub85c\ud544 \uc2ac\ub86f, \uc790\ub3d9 \ubc31\uc5c5\n   - \u2605 Ultra - \ud480\uc635\uc158 PC, \ud558\uc774\uc5d4\ub4dc - Series X, \ub85c\uc6b0\uc5d4\ub4dc - Series S \ud504\ub9ac\uc14b \uce74\ub4dc\ub97c \ud655\uc7a5\ud588\uace0, \ud558\ub4dc\uc6e8\uc5b4 \uce74\ub4dc\uc5d0 \uc2e4\uc2dc\uac04 \uc170\uc774\ub354 \uce90\uc2dc \ud06c\uae30(GB)\uc640 \ud65c\uc131 \ubaa8\ub4dc \uc218\ub97c \ud45c\uc2dc\ud558\uba70, \uac8c\uc784 \ud3f4\ub354\uc640 \uc138\uc774\ube0c/\ub370\uc774\ud130\ub97c \ubc14\ub85c \uc5ec\ub294 \ubc84\ud2bc\uc744 \ucd94\uac00\ud588\uc2b5\ub2c8\ub2e4.\n   - \uc601\uad6c \uc0ac\uc6a9\uc790 \ud504\ub85c\ud544 \uc2ac\ub86f 2\uac1c(\uc2ac\ub86f 1, \uc2ac\ub86f 2. profiles.json\uc5d0 \uc800\uc7a5)\ub85c \uc804\uccb4 \uc124\uc815\uc744 \ud55c \ubc88\uc5d0 \uc804\ud658\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4.\n   - \ub9e4 \uc2e4\ud589 \uc804\uc5d0 \uc138\uc774\ube0c\ub97c \uc790\ub3d9\uc73c\ub85c \uc21c\ud658 \ubc31\uc5c5\ud569\ub2c8\ub2e4(data\\<title id>\\auto-backups\\, \ucd5c\uc2e0 3\uac1c \ubcf4\uad00).\n\n7. \ud0a4\ubcf4\ub4dc \ub2e8\ucd95\ud0a4, ? \uc870\uc791, \uc2a4\uc704\uce58 \ub808\ud37c\ub7f0\uc2a4\n   - \ud50c\ub808\uc774 - F5 \uc2e4\ud589 \ubc84\ud2bc, 1-6(\ub610\ub294 \uc22b\uc790\ud328\ub4dc 1-6)\uc73c\ub85c \ud0ed \uc774\ub3d9, Ctrl+Tab\uc73c\ub85c \ud0ed \uc21c\ud658, F5 \ub610\ub294 Ctrl+Enter\ub85c \uc2e4\ud589, Esc\ub85c \ud14d\uc2a4\ud2b8 \uc0c1\uc790\ub97c \ubc97\uc5b4\ub098\uac70\ub098 \uac80\uc0c9 \uc9c0\uc6b0\uae30.\n   - \uc2dc\uc2a4\ud15c\uc758 ? \uc870\uc791 \ubc84\ud2bc\uc740 \ud14c\ub9c8\uc5d0 \ub9de\ucd98 v2026.12.09.2 \ud0a4\ubcf4\ub4dc, \ub9c8\uc6b0\uc2a4, jaxe \ud0a4, \ub7f0\ucc98 \ub2e8\ucd95\ud0a4 \uc548\ub0b4\ub97c \uc5f4\uba70, bindings.ini\ub97c \ud55c \ubc88\uc5d0 \uc5ec\ub294 \ubc84\ud2bc\uc774 \uc788\uc2b5\ub2c8\ub2e4.\n   - \uc2dc\uc2a4\ud15c\uc758 \ud1b1\ub2c8\ubc14\ud034 \uc2a4\uc704\uce58 \ubc84\ud2bc\uc740 \ub7f0\ucc98\uac00 \uc544\ub294 \ubaa8\ub4e0 JAXE_ \uc2a4\uc704\uce58\ub97c \uae30\ubcf8\uac12, \ub2e4\uc74c \uc2e4\ud589 \ub54c\uc758 \uac12, \uae30\ub2a5\uacfc \ud568\uaed8 \ubcf4\uc5ec \uc90d\ub2c8\ub2e4. \uc2a4\uc704\uce58 \ucd94\uac00\ub97c \ub204\ub974\uba74 \uace0\uae09 \uc2a4\uc704\uce58\uc5d0 \ub4e4\uc5b4\uac11\ub2c8\ub2e4. \uace0\uae09 \uc2a4\uc704\uce58 \uc785\ub825\ub780\ub3c4 \uccab \ud56d\ubaa9\uc5d0\uc11c \uc2a4\uc704\uce58 \uc774\ub984\uc744 \ucd94\ucc9c\ud569\ub2c8\ub2e4.\n\n8. \uc774\uc911 \ubcf4\uae30 \ubcc0\uacbd \ub0b4\uc5ed\uacfc \ub3c4\uad6c \ud0ed \ub2e4\ub4ec\uae30\n   - Launcher Mods\uc640 Official Release \ub178\ud2b8 \uc0ac\uc774\ub97c \uc804\ud658\ud560 \uc218 \uc788\uc2b5\ub2c8\ub2e4(\ub85c\uceec \ud30c\uc77c \ub610\ub294 \ud504\ub85c\uc81d\ud2b8 \uc800\uc7a5\uc18c\uc5d0\uc11c \uac00\uc838\uc624\uba70, \uc624\ud504\ub77c\uc778 \ub300\uccb4 \uc9c0\uc6d0).\n   - 176 x 42\ub85c \ub113\ud78c \ub3c4\uad6c \ubc84\ud2bc\uc73c\ub85c \uae34 \ub77c\ubca8\ub3c4 \uc798\ub9ac\uc9c0 \uc54a\uc73c\uba70, \uc2e4\ud589 \ubc14\uc5d0 \uac00\ub9ac\uc9c0 \uc54a\ub3c4\ub85d \ud558\ub2e8 \uc2a4\ud06c\ub864 \uc5ec\ubc31\uc744 \ucda9\ubd84\ud788 \ud655\ubcf4\ud588\uc2b5\ub2c8\ub2e4.\n
tool.Copy Launch Info|\uc2e4\ud589 \uc815\ubcf4 \ubcf5\uc0ac
tooldesc.Copy Launch Info|\uac10\uc9c0\ub41c GPU/VRAM, \ud65c\uc131 \ud504\ub85c\ud544, \ud574\uc0c1\ub3c4, \uc5c5\uc2a4\ucf00\uc77c\ub7ec, JAXE_* \uc2a4\uc704\uce58\ub97c \ubb38\uc81c \ud574\uacb0\uc6a9\uc73c\ub85c \ud074\ub9bd\ubcf4\ub4dc\uc5d0 \ubcf5\uc0ac\ud569\ub2c8\ub2e4.
msg.launchInfoCopied|\uc2e4\ud589 \uc815\ubcf4\uac00 \ud074\ub9bd\ubcf4\ub4dc\uc5d0 \ubcf5\uc0ac\ub418\uc5c8\uc2b5\ub2c8\ub2e4!
'@
foreach ($KoP2Ln in ($KoP2Data -split "`r?`n")) { if ($KoP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangKo][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
$JaData = @'
nav.Play|\u30d7\u30ec\u30a4
nav.Graphics|\u30b0\u30e9\u30d5\u30a3\u30c3\u30af
nav.Detail|\u8a73\u7d30
nav.System|\u30b7\u30b9\u30c6\u30e0
nav.Tools|\u30c4\u30fc\u30eb
nav.Changelog|\u66f4\u65b0\u5c65\u6b74
btn.play|\u30d7\u30ec\u30a4 - F5
btn.resetTab|\u30bf\u30d6\u3092\u30ea\u30bb\u30c3\u30c8
btn.controls|? \u64cd\u4f5c
btn.switches|\u30b9\u30a4\u30c3\u30c1
footer.launchWith|\u8d77\u52d5\u30aa\u30d7\u30b7\u30e7\u30f3
footer.tweak|\u4ef6\u306e\u30ab\u30b9\u30bf\u30e0\u8a2d\u5b9a
footer.tweaks|\u4ef6\u306e\u30ab\u30b9\u30bf\u30e0\u8a2d\u5b9a
search.placeholder|\u8a2d\u5b9a\u3092\u691c\u7d22...
search.title|\u691c\u7d22\u7d50\u679c
search.none|\u691c\u7d22\u306b\u4e00\u81f4\u3059\u308b\u8a2d\u5b9a\u306f\u3042\u308a\u307e\u305b\u3093\u3002
search.found.one|\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u3001\u8a73\u7d30\u3001\u30b7\u30b9\u30c6\u30e0\u3067 {0} \u4ef6\u306e\u8a2d\u5b9a\u304c\u898b\u3064\u304b\u308a\u307e\u3057\u305f\u3002\u3053\u3053\u3067\u306e\u5909\u66f4\u306f\u3059\u3050\u306b\u53cd\u6620\u3055\u308c\u307e\u3059\u3002
search.found.many|\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u3001\u8a73\u7d30\u3001\u30b7\u30b9\u30c6\u30e0\u3067 {0} \u4ef6\u306e\u8a2d\u5b9a\u304c\u898b\u3064\u304b\u308a\u307e\u3057\u305f\u3002\u3053\u3053\u3067\u306e\u5909\u66f4\u306f\u3059\u3050\u306b\u53cd\u6620\u3055\u308c\u307e\u3059\u3002
slot.Load|\u30ed\u30fc\u30c9
slot.Save|\u30bb\u30fc\u30d6
slot.word|\u30b9\u30ed\u30c3\u30c8
slot.load3|\u30ed\u30fc\u30c9 \u30b9\u30ed\u30c3\u30c8 3
slot.save3|\u30bb\u30fc\u30d6 \u30b9\u30ed\u30c3\u30c8 3
slot.load4|\u30ed\u30fc\u30c9 \u30b9\u30ed\u30c3\u30c8 4
slot.save4|\u30bb\u30fc\u30d6 \u30b9\u30ed\u30c3\u30c8 4
play.gameFolder|\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0
play.browse|\u53c2\u7167...
play.openGame|\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3092\u958b\u304f
play.openSaves|\u30bb\u30fc\u30d6/\u30c7\u30fc\u30bf\u3092\u958b\u304f
play.profile|\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb
play.detect|\u3053\u306ePC\u306b\u6700\u9069\u306a\u8a2d\u5b9a\u3092\u691c\u51fa
play.tune|\u3053\u306eFPS\u306b\u5408\u308f\u305b\u3066\u8abf\u6574\uff08\u30b2\u30fc\u30e0\u3092\u5b9f\u884c\uff09
play.tuneNote|\u8abf\u6574\u306f\u30d9\u30f3\u30c1\u30de\u30fc\u30af\u3092\u5b9f\u884c\u3057\u307e\u3059\u3002\u30b2\u30fc\u30e0\u304c\u81ea\u52d5\u3067\u4f55\u5ea6\u304b\u518d\u8d77\u52d5\u3057\u307e\u3059\uff08\u6700\u592725\u5206\uff09\u3002
play.prof.High end|\u30cf\u30a4\u30a8\u30f3\u30c9 \u2014 Series X\n\u30b2\u30fc\u30e0\u672c\u6765\u306e\u30d5\u30eb\u30c7\u30a3\u30c6\u30fc\u30eb\u3068\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u30011080p\u3001FSR 4 \u30cd\u30a4\u30c6\u30a3\u30d6\u30b5\u30a4\u30ba\uff08\u30a2\u30f3\u30c1\u30a8\u30a4\u30ea\u30a2\u30b9\u306e\u307f\uff09\u300160 fps \u4e0a\u9650\u3002VRAM 12 GB+ \u306e\u30ab\u30fc\u30c9\u3001RAM 24 GB+ \u5411\u3051\u3002
play.prof.Low end|\u30ed\u30fc\u30a8\u30f3\u30c9 \u2014 Series S\n1080p\u3001FSR Performance\uff08\u534a\u5206\u306e\u30b5\u30a4\u30ba\uff09\u300160 fps\u3001\u30ef\u30fc\u30eb\u30c9\u8a73\u7d30\u30fb\u5f71\u30fb\u30c6\u30af\u30b9\u30c1\u30e3\u30e1\u30e2\u30ea\u3092\u6291\u3048\u3081\u3002VRAM 8 GB+ \u306e\u30ab\u30fc\u30c9 / RAM 16 GB+ \u5411\u3051\u3002
play.prof.Ultra|\u2605 Ultra \u2014 \u30d5\u30eb\u30b9\u30da\u30c3\u30afPC\nSeries X \u3092\u6700\u5927\u8a2d\u5b9a\u306b\uff1a1440p\u3001FSR Ultra Quality (0.77x)\u300160 fps\u3001\u30d5\u30eb\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u3068\u30a6\u30eb\u30c8\u30e9\u8a73\u7d30\u3002VRAM 16 GB+ / RAM 32 GB+ \u63a8\u5968\u3002
page.Play.title|\u30d7\u30ec\u30a4
page.Play.sub|\u304a\u4f7f\u3044\u306ePC\u3001\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3001\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u3002
page.Graphics.title|\u30b0\u30e9\u30d5\u30a3\u30c3\u30af
page.Graphics.sub|\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u306e\u4e0a\u306b\u91cd\u306d\u307e\u3059\uff08'Profile' \u306f\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u306e\u5024\u3092\u4f7f\u7528\uff09\u3002
page.Detail.title|\u8a73\u7d30
page.Detail.sub|\u30b2\u30fc\u30e0\u56fa\u6709\u306e\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u8a2d\u5b9a\u3067\u3001\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u306e\u4e0a\u306b\u91cd\u306d\u307e\u3059\uff08'Profile' \u306f\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u306e\u5024\u3092\u4f7f\u7528\uff09\u3002
page.System.title|\u30b7\u30b9\u30c6\u30e0
page.System.sub|\u30a6\u30a3\u30f3\u30c9\u30a6\u3001\u64cd\u4f5c\u3001\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u3002
page.Tools.title|\u30c4\u30fc\u30eb
page.Tools.sub|\u30b7\u30a7\u30fc\u30c0\u30fc\u3001\u30bb\u30fc\u30d6\u3001\u30ed\u30b0\u3001\u30a2\u30c3\u30d7\u30c7\u30fc\u30c8\u3002
page.Changelog.title|\u66f4\u65b0\u5c65\u6b74
page.Changelog.sub|\u7d14\u6b63 jaxe \u3068\u6bd4\u3079\u305f\u30ab\u30b9\u30bf\u30e0\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u6539\u826f\u70b9
lbl.Console|\u30b3\u30f3\u30bd\u30fc\u30eb\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb
lbl.Resolution|\u89e3\u50cf\u5ea6
lbl.Upscaler|\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc
lbl.FsrVersion|FSR \u30d0\u30fc\u30b8\u30e7\u30f3
lbl.UpscaleQuality|\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u54c1\u8cea
lbl.Ultrawide|\u30a6\u30eb\u30c8\u30e9\u30ef\u30a4\u30c9
lbl.FrameRate|\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u4e0a\u9650
lbl.FrameGen|\u30d5\u30ec\u30fc\u30e0\u751f\u6210
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|\u30b9\u30c8\u30ea\u30fc\u30df\u30f3\u30b0\u30e1\u30e2\u30ea
lbl.CrashFix|AMD\u30af\u30e9\u30c3\u30b7\u30e5\u4fee\u6b63
lbl.D_texture_detail|\u30c6\u30af\u30b9\u30c1\u30e3
lbl.D_texture_streaming_quality|\u30c6\u30af\u30b9\u30c1\u30e3\u30b9\u30c8\u30ea\u30fc\u30df\u30f3\u30b0
lbl.D_lod_scale|\u30ef\u30fc\u30eb\u30c9\u8a73\u7d30 (LOD)
lbl.D_grass_lod|\u8349\u306e\u8a73\u7d30
lbl.D_small_cull_threshold|\u5c0f\u30aa\u30d6\u30b8\u30a7\u30af\u30c8
lbl.D_directional_shadow_quality|\u5f71
lbl.D_reflection_quality|\u53cd\u5c04
lbl.D_global_illumination_quality|\u30b0\u30ed\u30fc\u30d0\u30eb\u30a4\u30eb\u30df\u30cd\u30fc\u30b7\u30e7\u30f3
lbl.D_volumetrics_quality|\u30dc\u30ea\u30e5\u30e1\u30c8\u30ea\u30c3\u30af\uff08\u9727\u30fb\u96f2\uff09
lbl.D_particle_quality|\u30d1\u30fc\u30c6\u30a3\u30af\u30eb
lbl.D_hair_gpu_memory_budget|\u30d8\u30a2
lbl.D_rt_directional_shadows|RT\u592a\u967d\u306e\u5f71
lbl.D_rt_dynamic_shadows|RT\u52d5\u304f\u5f71
lbl.D_motion_blur|\u30e2\u30fc\u30b7\u30e7\u30f3\u30d6\u30e9\u30fc
lbl.Vignette|\u30d3\u30cd\u30c3\u30c8
lbl.DepthOfField|\u88ab\u5199\u754c\u6df1\u5ea6
lbl.D_upscaler_sharpening|\u30b7\u30e3\u30fc\u30d7\u30cb\u30f3\u30b0
lbl.D_exposure|\u9732\u51fa\uff08\u660e\u308b\u3055\uff09
lbl.Theme|\u30c6\u30fc\u30de
lbl.Language|\u8a00\u8a9e
lbl.UiScale|UI\u30b9\u30b1\u30fc\u30eb
lbl.AutoHideHelp|\u30d8\u30eb\u30d7\u30d0\u30fc\u306e\u81ea\u52d5\u975e\u8868\u793a
lbl.ShowUltraPill|Ultra PC \u30dc\u30bf\u30f3\u3092\u8868\u793a
help.ShowUltraPill|Off\uff08\u65e2\u5b9a\uff09: \u30b0\u30e9\u30d5\u30a3\u30c3\u30af > \u30b3\u30f3\u30bd\u30fc\u30eb\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u3092 Profile\u3001Series X\u3001Series S \u306e\u307f\u306b\u3057\u307e\u3059\u3002On: \u30b3\u30f3\u30bd\u30fc\u30eb\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u306b\u898b\u305f\u76ee\u7528\u306e \u2605 Ultra PC \u30dc\u30bf\u30f3\u3092\u8ffd\u52a0\u3057\u307e\u3059\uff08\u5185\u90e8\u3067\u306f\u6a19\u6e96\u306e Series X \u30e2\u30fc\u30c9\u3067\u52d5\u4f5c\uff09\u3002
lbl.Window|\u30a6\u30a3\u30f3\u30c9\u30a6
lbl.Controls|\u5165\u529b\u65b9\u5f0f
lbl.Prompts|\u30dc\u30bf\u30f3\u30a2\u30a4\u30b3\u30f3
lbl.FirstPerson|\u4e00\u4eba\u79f0\u8996\u70b9
lbl.Overlay|\u8d77\u52d5\u6642\u306eF9\u30aa\u30fc\u30d0\u30fc\u30ec\u30a4
lbl.Compile|\u30d7\u30ec\u30a4\u4e2d\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u30b3\u30f3\u30d1\u30a4\u30eb
lbl.CompileThreads|\u30b7\u30a7\u30fc\u30c0\u30fc\u30d3\u30eb\u30c9\u30b9\u30ec\u30c3\u30c9
lbl.ModMenu|Mod\u30e1\u30cb\u30e5\u30fc (VISE, F5)
lbl.Coop|\u5354\u529b\u30de\u30eb\u30c1 (F6)
lbl.Intro|\u30a4\u30f3\u30c8\u30ed\u52d5\u753b
lbl.Ultimate|\u30a2\u30eb\u30c6\u30a3\u30e1\u30c3\u30c8\u7248
lbl.Mods|Mod\uff08mods\u30d5\u30a9\u30eb\u30c0\uff09
lbl.CrashData|\u30af\u30e9\u30c3\u30b7\u30e5\u30c7\u30fc\u30bf
lbl.Extra|\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1
msg.resetTab|\u3053\u306e\u30bf\u30d6\u306e\u3059\u3079\u3066\u306e\u8a2d\u5b9a\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3059\u304b\uff1f
msg.resetAll|\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u5168\u8a2d\u5b9a\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3059\u304b\uff1f\uff08\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3001\u30ad\u30e3\u30c3\u30b7\u30e5\u30d5\u30a9\u30eb\u30c0\u3001\u30c6\u30fc\u30de\u306f\u305d\u306e\u307e\u307e\u6b8b\u308a\u307e\u3059\u3002\uff09
msg.resetAllDone|\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u5168\u8a2d\u5b9a\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3057\u305f\u3002
msg.slotSaved|\u73fe\u5728\u306e\u9078\u629e\u3092\u30b9\u30ed\u30c3\u30c8 {0} \u306b\u4fdd\u5b58\u3057\u307e\u3057\u305f\u3002
msg.slotLoaded|\u30b9\u30ed\u30c3\u30c8 {0} \u3092\u8aad\u307f\u8fbc\u307f\u307e\u3057\u305f\u3002
msg.slotEmpty|\u30b9\u30ed\u30c3\u30c8 {0} \u306f\u7a7a\u3067\u3059\u3002\u597d\u307f\u306b\u8a2d\u5b9a\u3057\u3066\u304b\u3089\u3001\u5148\u306b\u300c\u30bb\u30fc\u30d6 \u30b9\u30ed\u30c3\u30c8 {0}\u300d\u3092\u30af\u30ea\u30c3\u30af\u3057\u3066\u304f\u3060\u3055\u3044\u3002
msg.slotFail|\u30b9\u30ed\u30c3\u30c8\u3092\u4fdd\u5b58\u3067\u304d\u307e\u305b\u3093\u3067\u3057\u305f: {0}
ui.close|\u9589\u3058\u308b
ctl.title|\u64cd\u4f5c - \u30ad\u30fc\u30dc\u30fc\u30c9\u3001\u30de\u30a6\u30b9\u3001\u30db\u30c3\u30c8\u30ad\u30fc
ctl.open|bindings.ini \u3092\u958b\u304f
'@
foreach ($JaLn in ($JaData -split "`r?`n")) { if ($JaLn -match '^([^|]+)\|(.*)$') { $i18n[$LangJa][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Japanese Part 2: help texts, Tools, Controls guide, Switches and Launcher Mods changelog.
$JaP2Data = @'
help.Console|\u30b2\u30fc\u30e0\u304c\u81ea\u5206\u306e\u52d5\u4f5c\u74b0\u5883\u3092\u3069\u3046\u8a8d\u8b58\u3059\u308b\u304b\u3092\u6c7a\u3081\u307e\u3059\u3002Series X: \u30d5\u30eb\u30c7\u30a3\u30c6\u30fc\u30eb\uff0812 GB\u4ee5\u4e0a\u306e\u30ab\u30fc\u30c9\u300124 GB\u4ee5\u4e0a\u306eRAM\uff09\u3002Series S: \u30e1\u30e2\u30ea\u3068GPU\u6642\u9593\u3092\u7bc0\u7d04\uff088 GB\u4ee5\u4e0a\u306e\u30ab\u30fc\u30c9\u300116 GB\u4ee5\u4e0a\u306eRAM\uff09\u3002Ultra\uff08Maxed PC\uff09: \u9650\u754c\u307e\u3067\u5f15\u304d\u4e0a\u3052\u305fSeries X\uff0816 GB\u4ee5\u4e0a\u306eVRAM\u300132 GB\u4ee5\u4e0a\u306eRAM\uff09\u3002\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u306f\u3059\u3079\u3066\u3067\u30aa\u30f3\u306e\u307e\u307e\u3067\u3059\u3002\u30b2\u30fc\u30e0\u306e\u30e9\u30a4\u30c6\u30a3\u30f3\u30b0\u306b\u5fc5\u8981\u306a\u305f\u3081\u3067\u3059\u3002\nProfile: High end\u307e\u305f\u306fUltra\u306fX\u3001Low end\u306fS\u3002\u6b21\u56de\u306e\u8d77\u52d5\u6642\u306b\u53cd\u6620\u3055\u308c\u307e\u3059\u3002
help.Resolution|\u30b2\u30fc\u30e0\u304c\u6620\u50cf\u3068HUD\u3092\u63cf\u753b\u3059\u308b\u30b5\u30a4\u30ba\u3067\u3059\u3002\nGame: \u30b2\u30fc\u30e0\u672c\u6765\u306e\u30b5\u30a4\u30ba\uff08Series X \u3067\u306f 4K\uff09\u3002\u5c0f\u3055\u3044\u307b\u3069\u9ad8\u901f\u3067\u3059\u3002Monitor: \u3053\u306e\u30e2\u30cb\u30bf\u30fc\u306e\u30b5\u30a4\u30ba\uff081440p\u30e2\u30cb\u30bf\u30fc\u306a\u30891440p\u3001\u6700\u59274K\uff09\u3002Profile: \u30cf\u30a4\u30a8\u30f3\u30c9\u306f Monitor\u3001\u30ed\u30fc\u30a8\u30f3\u30c9\u306f1080p\u3002
help.Upscaler|\u63cf\u753b\u3057\u305f\u6620\u50cf\u3092\u51fa\u529b\u30b5\u30a4\u30ba\u306b\u62e1\u5927\u3059\u308b\u65b9\u5f0f\u3067\u3059\u3002\nGame: \u30b2\u30fc\u30e0\u5185\u8535\u306eFSR\u3002FSR: RX 9000 \u30b7\u30ea\u30fc\u30ba\u306f AMD FSR 4 (ML)\u3001RX 6000/7000\u30fbNVIDIA\u30fbIntel \u306e\u30ab\u30fc\u30c9\u306f FSR 3.1\u3002XeSS: Intel XeSS\uff08Intel Arc \u3067\u6700\u3082\u30b7\u30e3\u30fc\u30d7\u3001\u3069\u306e\u30ab\u30fc\u30c9\u3067\u3082\u52d5\u4f5c\uff09\u3002Off: \u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u306a\u3057\u306e\u30cd\u30a4\u30c6\u30a3\u30d6\u51fa\u529b\u3002\n\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306b\u306f FSR \u307e\u305f\u306f XeSS \u304c\u5fc5\u8981\u3067\u3059\u3002
help.UpscaleQuality|FSR \u307e\u305f\u306f XeSS \u3067\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u3059\u308b\u524d\u306e\u5185\u90e8\u63cf\u753b\u89e3\u50cf\u5ea6\u306e\u6bd4\u7387\u3067\u3059\u3002\n- Native (1.0x): \u51fa\u529b\u89e3\u50cf\u5ea6\u305d\u306e\u307e\u307e\uff08\u30a2\u30f3\u30c1\u30a8\u30a4\u30ea\u30a2\u30b9\u306e\u307f\u3002\u6700\u3082\u30b7\u30e3\u30fc\u30d7\u3060\u304cGPU\u8ca0\u8377\u306f\u6700\u5927\uff09\n- Ultra Quality (0.77x / 1.3x \u62e1\u5927): \u30cd\u30a4\u30c6\u30a3\u30d6\u306b\u8fd1\u3044\u9bae\u660e\u3055\u3067\u3001FPS\u304c\u5c11\u3057\u5411\u4e0a\n- Quality (0.67x / 1.5x \u62e1\u5927): \u5404\u8ef8 2/3\uff081440p -> 960p\u30014K -> 1440p\uff09\u3002\u6700\u3082\u30d0\u30e9\u30f3\u30b9\u304c\u826f\u3044\u8a2d\u5b9a\n- Balanced (0.58x / 1.72x \u62e1\u5927): \u8ca0\u8377\u306e\u9ad8\u3044\u30b7\u30fc\u30f3\u5411\u3051\u306e\u307b\u3069\u3088\u3044\u59a5\u5354\u70b9\n- Performance (0.50x / 2.0x \u62e1\u5927): \u5404\u8ef8 \u534a\u5206\uff081080p -> 540p\u30014K -> 1080p\uff09\n- Ultra Performance (0.33x / 3.0x \u62e1\u5927): \u5404\u8ef8 1/3\u3002FPS\u6700\u5927\u3001\u6620\u50cf\u306f\u6700\u3082\u307c\u3084\u3051\u308b\nUpscaler \u304c FSR \u307e\u305f\u306f XeSS \u306e\u3068\u304d\u306e\u307f\u6709\u52b9\u3067\u3059\u3002Profile \u306e\u65e2\u5b9a\u5024: \u30cf\u30a4\u30a8\u30f3\u30c9\u306f1080p\u3067Native\u30011080p\u8d85\u3067Quality\u3002\u30ed\u30fc\u30a8\u30f3\u30c9\u306fPerformance\u3002
help.FsrVersion|FSR \u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u3068 FSR 2x \u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3067\u4f7f\u3046 AMD FidelityFX Super Resolution \u306e\u30d0\u30fc\u30b8\u30e7\u30f3\u3092\u9078\u3073\u307e\u3059\u3002\nAuto: RX 9000 \u306e GPU \u306f FSR 4\u3001\u305d\u308c\u4ee5\u5916\u306e GPU \u306f FSR 3.1 \u3092\u4f7f\u7528\u3057\u307e\u3059\u3002RX 9000 \u3067 3.1 \u3092\u9078\u3076\u3068\u3001ML \u518d\u69cb\u6210\u306e\u4ee3\u308f\u308a\u306b\u8efd\u91cf\u306a\u89e3\u6790\u7684\u30b7\u30a7\u30fc\u30c0\u30fc\u7d4c\u8def\u3092\u5f37\u5236\u3059\u308b\u305f\u3081\u3001FPS\u3092\u512a\u5148\u3057\u305f\u3044\u3068\u304d\u306b\u6709\u52b9\u3067\u3059\u3002
help.FrameRate|\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u306e\u4e0a\u9650\u3067\u3059\u3002\u30b2\u30fc\u30e0\u306f\u3069\u306e\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u3067\u3082\u901a\u5e38\u306e\u901f\u5ea6\u3067\u52d5\u4f5c\u3057\u307e\u3059\uff08\u30bf\u30a4\u30de\u30fc\u306f\u5b9f\u6642\u9593\u306b\u8ffd\u5f93\u3057\u307e\u3059\uff09\u3002\n60: \u65e2\u5b9a\u5024\u3002Uncapped: PC\u306e\u9650\u754c\u307e\u3067\u300230 game, 60 shown: \u30b2\u30fc\u30e0\u306f30\u3067\u52d5\u304b\u3057\u3001FSR \u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306760\u307e\u3067\u5f15\u304d\u4e0a\u3052\u307e\u3059\uff08\u4f4e\u30b9\u30da\u30c3\u30afPC\u3067\u3088\u308a\u6ed1\u3089\u304b\uff09\u3002\nProfile: 60\u3002
help.FrameGen|\u30b2\u30fc\u30e0\u672c\u6765\u306e\u30d5\u30ec\u30fc\u30e0\u306e\u9593\u306b\u751f\u6210\u30d5\u30ec\u30fc\u30e0\u3092\u633f\u5165\u3057\u307e\u3059\u3002\u52d5\u304d\u306f\u6ed1\u3089\u304b\u306b\u306a\u308a\u307e\u3059\u304c\u3001\u30b2\u30fc\u30e0\u901f\u5ea6\u3084\u5165\u529b\u306e\u53cd\u5fdc\u306f\u901f\u304f\u306a\u308a\u307e\u305b\u3093\u3002\u5b9f\u30d5\u30ec\u30fc\u30e0\u304c\u7d04 40 fps \u4ee5\u4e0a\u306e\u3068\u304d\u3060\u3051\u4f7f\u3063\u3066\u304f\u3060\u3055\u3044\u3002\u305d\u308c\u672a\u6e80\u3067\u306f\u6b8b\u50cf\u304c\u51fa\u307e\u3059\u3002\nFSR 2x / XeSS 2x: \u3069\u306e\u30ab\u30fc\u30c9\u3067\u3082\u53ef\u3002XeSS 3x / 4x: Intel Arc \u5c02\u7528\uff08\u4ed6\u306e\u30ab\u30fc\u30c9\u306f 2x\uff09\u3002XeSS 3x / 4x (OptiScaler): \u3069\u306e\u30ab\u30fc\u30c9\u3067\u3082\u53ef\u3002OptiFG -> XeFG \u3068 XeLL \u4f4e\u9045\u5ef6\u3092\u4f7f\u7528\uff08Insert \u3067\u30e1\u30cb\u30e5\u30fc\u3092\u958b\u304f\uff09\u3002ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG\u3002\u5fc5\u8981\u6642\u306b\u30c0\u30a6\u30f3\u30ed\u30fc\u30c9\u3055\u308c\u3001\u3069\u306e\u30ab\u30fc\u30c9\u3067\u3082\u53ef\u3002\n\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u304c Game \u306e\u5834\u5408\u306f FSR \u3092\u30aa\u30f3\u306b\u3057\u307e\u3059\u3002Anti-Lag 2 \u306f\u30aa\u30d5\u306b\u3057\u307e\u3059\u3002
help.AntiLag|AMD Radeon Anti-Lag 2: \u5165\u529b\u304b\u3089\u6620\u50cf\u306b\u53cd\u6620\u3055\u308c\u308b\u307e\u3067\u306e\u9045\u5ef6\u3092\u6e1b\u3089\u3057\u307e\u3059\u3002\n2024\u5e74\u4ee5\u964d\u306e\u30c9\u30e9\u30a4\u30d0\u30fc\u3092\u4f7f\u3046 AMD \u30ab\u30fc\u30c9\uff08RX 6000 \u4ee5\u4e0a\uff09\u306e\u307f\u5bfe\u5fdc\u3002\u30d5\u30ec\u30fc\u30e0\u751f\u6210 Off \u307e\u305f\u306f FSR 2x \u3068\u4f75\u7528\u3067\u304d\u307e\u3059\uff0860\u3092\u5b89\u5b9a\u3057\u3066\u8868\u793a\u3059\u308b\u306b\u306f\u3001\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u3092 '30 game, 60 shown'\u3001\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3092 FSR 2x \u306b\u8a2d\u5b9a\uff09\u3002XeSS\u3001ANR\u3001OptiScaler \u306e\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3068\u306f\u4f75\u7528\u3067\u304d\u307e\u305b\u3093\u3002
help.CrashFix|\u30ef\u30fc\u30eb\u30c9\u306b\u5165\u3063\u3066\u6570\u79d2\u5f8c\u306b 'device removed' \u3067\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b AMD \u30ab\u30fc\u30c9\u5411\u3051\u306e\u4fee\u6b63\u3067\u3059\uff08\u4e3b\u306b RX 6000\u3002RX 9000 \u3067\u3082\u9283\u7832\u5e97\u3067\u6539\u5584\u3057\u305f\u4f8b\u304c\u3042\u308a\u307e\u3059\uff09\u3002\nAuto: RX 6000 \u3067\u30aa\u30f3\u3002On: \u3059\u3079\u3066\u306e AMD \u30ab\u30fc\u30c9\u3002\u9283\u7832\u5e97\u3001\u30c0\u30a4\u30d3\u30f3\u30b0\u3001\u5c04\u6483\u5834\u3067\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u5834\u5408\u306b\u9078\u3093\u3067\u304f\u3060\u3055\u3044\uff08RX 9000 \u3067\u306f\u5f71\u304c\u3061\u3089\u3064\u304f\u3053\u3068\u304c\u3042\u308a\u307e\u3059\uff09\u3002\u5909\u66f4\u5f8c\u306e\u521d\u56de\u8d77\u52d5\u3067\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u518d\u30d3\u30eb\u30c9\u3057\u307e\u3059\u3002Off: \u3053\u306e\u8a2d\u5b9a\u304c\u554f\u984c\u3092\u8d77\u3053\u3059\u5834\u5408\u306e\u307f\u3002NVIDIA \u3068 Intel \u306b\u306f\u5f71\u97ff\u3057\u307e\u305b\u3093\u3002
help.CompileThreads|\u30b7\u30a7\u30fc\u30c0\u30fc\u306e\u30d3\u30eb\u30c9\u306b\u4f7f\u3046 CPU \u30b9\u30ec\u30c3\u30c9\u6570\u3067\u3059\uff08\u521d\u56de\u8d77\u52d5\u6642\u3068\u30d7\u30ec\u30a4\u4e2d\uff09\u3002Auto: CPU \u306e 3/4\uff08\u5c0f\u578b CPU \u3067\u30ed\u30fc\u30a8\u30f3\u30c9\u306a\u3089\u534a\u5206\uff09\u3002Max: \u5168\u90e8\uff08\u521d\u56de\u8d77\u52d5\u304c\u6700\u901f\uff09\u3002Fewer: \u534a\u5206\u3002Few: 1/4\u3002\n\u30b7\u30a7\u30fc\u30c0\u30fc\u306e\u30d3\u30eb\u30c9\u4e2d\u306b\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u5834\u5408\uff08\u30ed\u30b0\u306b amdxc64 \u304c\u51fa\u308b\u5834\u5408\uff09\u306f Fewer \u3092\u8a66\u3057\u3066\u304f\u3060\u3055\u3044\u3002
help.Coop|2\u4eba\u5354\u529b\u30d7\u30ec\u30a4\uff08\u5b9f\u9a13\u7684\u6a5f\u80fd\uff09\u3067\u3059\u3002On: \u30b2\u30fc\u30e0\u4e2d\u306b F6 \u3067\u5354\u529b\u30e1\u30cb\u30e5\u30fc\u3092\u958b\u304d\u307e\u3059\u30021\u4eba\u304c\u30db\u30b9\u30c8\u306b\u306a\u308a\u3001\u3082\u30461\u4eba\u304c\u30db\u30b9\u30c8\u306e\u30a2\u30c9\u30ec\u30b9\u3067\u53c2\u52a0\u3057\u307e\u3059\uff08\u540c\u3058\u30cd\u30c3\u30c8\u30ef\u30fc\u30af\u3001\u307e\u305f\u306f Hamachi \u3084 ZeroTier \u306a\u3069\u306e VPN\u3002\u30db\u30b9\u30c8\u306f UDP \u30dd\u30fc\u30c8 7790 \u3092\u958b\u653e\uff09\u3002\n\u4e21\u30d7\u30ec\u30a4\u30e4\u30fc\u3068\u3082\u540c\u3058\u30d0\u30fc\u30b8\u30e7\u30f3\u304c\u5fc5\u8981\u3067\u3059\u3002\u30d1\u30cd\u30eb\u306f Borderless \u307e\u305f\u306f Windowed \u3067\u306f\u30b2\u30fc\u30e0\u4e0a\u306b\u8868\u793a\u3055\u308c\u3001Fullscreen \u3067\u306f\u8868\u793a\u3055\u308c\u307e\u305b\u3093\u3002\u30df\u30c3\u30b7\u30e7\u30f3\u306f\u307e\u3060\u540c\u671f\u3055\u308c\u307e\u305b\u3093\u3002
help.DepthOfField|\u30b2\u30fc\u30e0\u306e\u88ab\u5199\u754c\u6df1\u5ea6\u3067\u3059\uff08\u7167\u6e96\u3001\u30ab\u30c3\u30c8\u30b7\u30fc\u30f3\u3001\u30b9\u30de\u30db\u30ab\u30e1\u30e9\u3067\u3001\u30d4\u30f3\u30c8\u306e\u5408\u3063\u305f\u5bfe\u8c61\u306e\u524d\u5f8c\u304c\u307c\u3051\u308b\u52b9\u679c\uff09\u3002\u65e2\u5b9a\u306f Off \u3067\u3001\u3059\u3079\u3066\u304c\u304f\u3063\u304d\u308a\u898b\u3048\u307e\u3059\u3002\u5909\u66f4\u3059\u308b\u3068\u4e00\u90e8\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u4e00\u5ea6\u3060\u3051\u518d\u30d3\u30eb\u30c9\u3057\u307e\u3059\uff08\u6570\u79d2\uff09\u3002
help.Window|Borderless: \u30c7\u30a3\u30b9\u30d7\u30ec\u30a4\u30e2\u30fc\u30c9\u3092\u5909\u3048\u305a\u306b\u753b\u9762\u5168\u4f53\u306b\u8868\u793a\u3057\u307e\u3059\uff08Alt+Tab \u306b\u6700\u9069\uff09\u3002Fullscreen: \u30c7\u30a3\u30b9\u30d7\u30ec\u30a4\u3092\u5360\u6709\u3057\u307e\u3059\u3002Windowed: \u901a\u5e38\u306e\u30a6\u30a3\u30f3\u30c9\u30a6\u3002\nBorderless (No Signal fix): \u30b2\u30fc\u30e0\u4e2d\u306b\u753b\u9762\u304c\u771f\u3063\u6697\u306b\u306a\u308b\uff08'No Signal'\uff09240Hz+ \u30e2\u30cb\u30bf\u30fc\u5c02\u7528\u3067\u3059\u3002Windows \u306b\u5408\u6210\u3092\u7d9a\u3051\u3055\u305b\u307e\u3059\uff08\u5c11\u3057\u6ed1\u3089\u304b\u3055\u304c\u843d\u3061\u307e\u3059\uff09\u3002
help.Controls|Auto: \u30b3\u30f3\u30c8\u30ed\u30fc\u30e9\u30fc\u3092\u4f7f\u3046\u307e\u3067\u306f\u3001\u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\u3067 1:1 \u30a8\u30a4\u30e0\u3002Mouse and keyboard: \u5e38\u306b\u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\u3002Controller only: \u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\u3092\u30aa\u30d5\u3002\n\u30b2\u30fc\u30e0\u5185\u306e F10 > Controls \u3067\u30ad\u30fc\u5272\u308a\u5f53\u3066\u3092\u5909\u66f4\u3067\u304d\u307e\u3059\u3002
help.Overlay|\u8d77\u52d5\u6642\u304b\u3089 F9 \u30d1\u30d5\u30a9\u30fc\u30de\u30f3\u30b9\u30aa\u30fc\u30d0\u30fc\u30ec\u30a4\u3092\u8868\u793a\u3057\u307e\u3059\uff08\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u3001\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u3001\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3001RT\u3001Anti-Lag\u3001\u30e1\u30e2\u30ea\uff09\u3002\u3069\u3061\u3089\u306e\u8a2d\u5b9a\u3067\u3082\u3001\u30b2\u30fc\u30e0\u4e2d\u306f F9 \u3067\u5207\u308a\u66ff\u3048\u3089\u308c\u307e\u3059\u3002
help.Compile|\u30d7\u30ec\u30a4\u4e2d\u306b\u521d\u3081\u3066\u51fa\u4f1a\u3046\u30b7\u30a7\u30fc\u30c0\u30fc\u306e\u6271\u3044\u3067\u3059\u3002\nSmooth\uff08\u65e2\u5b9a\uff09: \u5f85\u305f\u305a\u306b\u9032\u307f\u307e\u3059\u3002\u30aa\u30d6\u30b8\u30a7\u30af\u30c8\u304c\u9045\u308c\u3066\u73fe\u308c\u305f\u308a\u3001\u307e\u308c\u306b\u4e00\u5ea6\u304d\u308a\u306e\u52b9\u679c\uff08\u9854\u3001\u9aea\uff09\u304c\u4f5c\u308a\u76f4\u3055\u308c\u308b\u307e\u3067\u4e71\u308c\u3066\u898b\u3048\u305f\u308a\u3059\u308b\u3053\u3068\u304c\u3042\u308a\u307e\u3059\u3002\nComplete: \u30b2\u30fc\u30e0\u304c\u30b3\u30f3\u30d1\u30a4\u30eb\u3092\u5f85\u3061\u307e\u3059\u3002\u6b20\u3051\u308b\u3082\u306e\u306f\u3042\u308a\u307e\u305b\u3093\u304c\u3001\u3059\u3079\u3066\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u306e\u30b3\u30f3\u30d1\u30a4\u30eb\u304c\u7d42\u308f\u308b\u307e\u3067\u30ab\u30af\u3064\u304d\u307e\u3059\uff08\u5148\u306b \u30c4\u30fc\u30eb > \u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u30b3\u30f3\u30d1\u30a4\u30eb \u3092\u5b9f\u884c\u3057\u3066\u304f\u3060\u3055\u3044\uff09\u3002
help.Theme|\u3053\u306e\u30e9\u30f3\u30c1\u30e3\u30fc\u3068\u3001\u30b2\u30fc\u30e0\u306e F10 \u30e1\u30cb\u30e5\u30fc\30fbF9 \u30d1\u30cd\u30eb\u306e\u914d\u8272\u3067\u3059\u3002\nPurple: \u30cd\u30aa\u30f3\u30ca\u30a4\u30c8\u3068\u30e4\u30b7\u306e\u6728\u306e\u30b7\u30eb\u30a8\u30c3\u30c8\u3002Red: \u30d6\u30e9\u30c3\u30af\uff06\u30ec\u30c3\u30c9\u306b\u3046\u3063\u3059\u3089\u30ab\u30fc\u30dc\u30f3\u67c4\u3002Midnight: \u30b9\u30ec\u30fc\u30c8\u30cd\u30a4\u30d3\u30fc\u3068\u30a8\u30ec\u30af\u30c8\u30ea\u30c3\u30af\u30b7\u30a2\u30f3\u3001\u5fae\u7d30\u306a\u30c9\u30c3\u30c8\u30b0\u30ea\u30c3\u30c9\u3002Santos: \u30b0\u30e9\u30d5\u30a1\u30a4\u30c8\u3068\u30a8\u30e1\u30e9\u30eb\u30c9\u30b0\u30ea\u30fc\u30f3\u3001\u4e21\u5074\u306b\u30ed\u30b9\u30b5\u30f3\u30c8\u30b9\u306e\u30b9\u30ab\u30a4\u30e9\u30a4\u30f3\u3002Gold: \u30aa\u30d6\u30b7\u30c7\u30a3\u30a2\u30f3\u3068\u30e9\u30b0\u30b8\u30e5\u30a2\u30ea\u30fc\u30b4\u30fc\u30eb\u30c9\u3001\u3046\u3063\u3059\u3089\u30b4\u30fc\u30eb\u30c9\u306e\u67c4\u3002Synth: \u30df\u30c3\u30c9\u30ca\u30a4\u30c8\u30d7\u30e9\u30e0\u3068\u30cd\u30aa\u30f3\u30ed\u30fc\u30ba\u3001\u30ec\u30c8\u30ed\u306a\u30b0\u30ea\u30c3\u30c9\u7dda\u3002Slate: \u3059\u3063\u304d\u308a\u3057\u305f\u30cb\u30e5\u30fc\u30c8\u30e9\u30eb\u306a\u30b9\u30bf\u30b8\u30aa\u30b0\u30ec\u30fc\u3068\u30af\u30fc\u30eb\u30b7\u30eb\u30d0\u30fc\u3001\u67c4\u306a\u3057\u3002Red\u3001Santos\u3001Gold \u306f\u30b2\u30fc\u30e0\u306e\u30e1\u30cb\u30e5\u30fc\u3092\u30c0\u30fc\u30af\u306a\u898b\u305f\u76ee\u306b\u3057\u307e\u3059\uff08JAXE_THEME red\uff09\u3002\u305d\u308c\u4ee5\u5916\u306f\u30b2\u30fc\u30e0\u672c\u6765\u306e\u8272\u306e\u307e\u307e\u3067\u3059\u3002\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u8272\u306f\u518d\u8d77\u52d5\u306a\u3057\u3067\u3059\u3050\u306b\u5909\u308f\u308a\u307e\u3059\u3002
help.AutoHideHelp|Off\uff08\u65e2\u5b9a\uff09: \u8a2d\u5b9a\u30bf\u30d6\u306e\u4e0b\u90e8\u30d8\u30eb\u30d7\u30d0\u30fc\u3092\u5e38\u306b\u8868\u793a\u3057\u307e\u3059\u3002On: \u30de\u30a6\u30b9\u304c\u8a2d\u5b9a\u9805\u76ee\u306e\u771f\u4e0a\u306b\u6765\u308b\u307e\u3067\u4e0b\u90e8\u30d8\u30eb\u30d7\u30d0\u30fc\u3092\u96a0\u3057\u307e\u3059\u3002
help.Language|\u30e9\u30f3\u30c1\u30e3\u30fc\u81ea\u8eab\u306e\u6587\u5b57\uff08\u30bf\u30d6\u3001\u30bf\u30a4\u30c8\u30eb\u3001\u30e9\u30d9\u30eb\u3001\u30d8\u30eb\u30d7\u3001\u30dc\u30bf\u30f3\uff09\u306e\u8a00\u8a9e\u3067\u3059\u3002\u518d\u8d77\u52d5\u306a\u3057\u3067\u3059\u3050\u306b\u5207\u308a\u66ff\u308f\u308a\u307e\u3059\u3002\u672a\u7ffb\u8a33\u306e\u30c6\u30ad\u30b9\u30c8\u306f\u82f1\u8a9e\u306e\u307e\u307e\u3067\u3059\u3002
help.UiScale|1080p\u30011440p\u30014K \u30c7\u30a3\u30b9\u30d7\u30ec\u30a4\u306b\u5408\u308f\u305b\u3066\u3001\u30e9\u30f3\u30c1\u30e3\u30fcUI\u5168\u4f53\uff08\u30d5\u30a9\u30f3\u30c8\u3001\u884c\u306e\u9ad8\u3055\u3001\u30b5\u30a4\u30c9\u30d0\u30fc\u3001\u30ab\u30fc\u30c9\u3001\u30dc\u30bf\u30f3\uff09\u3092\u62e1\u5927\u7e2e\u5c0f\u3057\u307e\u3059\u3002Auto \u306f\u30a6\u30a3\u30f3\u30c9\u30a6\u5e45\u306b\u5408\u308f\u305b\u3066\u6ed1\u3089\u304b\u306b\u62e1\u5927\u7e2e\u5c0f\u3057\u307e\u3059\u3002
help.ModMenu|VISE Mod\u30e1\u30cb\u30e5\u30fc\u3068\u30b9\u30af\u30ea\u30d7\u30c8\u30a8\u30af\u30b9\u30c6\u30f3\u30c0\u30fc\u3067\u3059\uff08\u30b5\u30fc\u30c9\u30d1\u30fc\u30c6\u30a3\u88fd\u3001MIT \u30e9\u30a4\u30bb\u30f3\u30b9\u3002\u4e00\u5ea6\u3060\u3051\u30c0\u30a6\u30f3\u30ed\u30fc\u30c9\uff09\u3002F4 \u307e\u305f\u306f Insert \u3067\u958b\u304d\u307e\u3059\u3002bin\\scripts \u306b Luau Mod \u304c3\u3064\u4ed8\u5c5e\u3057\u3066\u3044\u307e\u3059\uff085\u5206\u3054\u3068\u306e Autosave\u3001EarnedIt \u5b9f\u7e3e\u3001\u30d9\u30f3\u30c1\u3084\u6905\u5b50\u3067\u4f7f\u3046 Nap Mod\u3002\u30c4\u30fc\u30eb > VISE\u30b9\u30af\u30ea\u30d7\u30c8\uff09\u3002\u30aa\u30d5\u30e9\u30a4\u30f3\u306e\u30b7\u30f3\u30b0\u30eb\u30d7\u30ec\u30a4\u5c02\u7528\u3067\u3059\u3002\nOff: \u307e\u3063\u305f\u304f\u8aad\u307f\u8fbc\u307f\u307e\u305b\u3093\u3002
help.Ultrawide|\u6b63\u3057\u3044\u8996\u91ce\u89d2\u3068HUD\u3067\u30a6\u30eb\u30c8\u30e9\u30ef\u30a4\u30c9\u30b5\u30a4\u30ba\u306b\u63cf\u753b\u3057\u307e\u3059\uff08\u7121\u6599\u306e\u30b3\u30df\u30e5\u30cb\u30c6\u30a3 Mod \u3067\u3001\u4f5c\u8005\u306e\u30b5\u30a4\u30c8\u304b\u3089\u4e00\u5ea6\u3060\u3051\u30c0\u30a6\u30f3\u30ed\u30fc\u30c9\uff09\u3002\nAuto: \u3053\u306e\u30e2\u30cb\u30bf\u30fc\u81ea\u8eab\u306e\u30b5\u30a4\u30ba\u3092\u4f7f\u7528\uff0816:9 \u3088\u308a\u6a2a\u9577\u306e\u5834\u5408\u306e\u307f\uff09\u3002Off: 16:9\u3001\u5de6\u53f3\u306b\u9ed2\u5e2f\u300216:9 \u3088\u308a\u8ca0\u8377\u304c\u9ad8\u3044\u305f\u3081\u3001FSR \u307e\u305f\u306f XeSS \u3068\u306e\u4f75\u7528\u3092\u304a\u3059\u3059\u3081\u3057\u307e\u3059\u3002\n\u30dd\u30fc\u30ba\u753b\u9762\u306e\u30de\u30c3\u30d7\u304c\u5d29\u308c\u308b\u3053\u3068\u304c\u3042\u308a\u307e\u3059\u3002\u304a\u304b\u3057\u3044\u5834\u5408\u306f Off \u306b\u3057\u3066\u304f\u3060\u3055\u3044\u3002
help.D_texture_detail|\u30c6\u30af\u30b9\u30c1\u30e3\u306e\u9bae\u660e\u3055\u3067\u3059\u3002\u4e0b\u3052\u308b\u3068\u30d3\u30c7\u30aa\u30e1\u30e2\u30ea\u3092\u7bc0\u7d04\u3067\u304d\u307e\u3059\uff08VRAM 8 GB \u306e\u30ab\u30fc\u30c9: 1\u6bb5\u968e\u4e0b\u3052\u308b\uff09\u3002
help.D_texture_streaming_quality|\u30b2\u30fc\u30e0\u304c\u30c6\u30af\u30b9\u30c1\u30e3\u3092\u3069\u308c\u3060\u3051\u901f\u304f\u3001\u3069\u308c\u3060\u3051\u591a\u304f\u30b9\u30c8\u30ea\u30fc\u30df\u30f3\u30b0\u3059\u308b\u304b\u3092\u6c7a\u3081\u307e\u3059\u3002\u9ad8\u3044\u307b\u3069\u30d3\u30c7\u30aa\u30e1\u30e2\u30ea\u3068\u30c7\u30a3\u30b9\u30af\u901f\u5ea6\u304c\u5fc5\u8981\u3067\u3059\u3002
help.D_lod_scale|\u5efa\u7269\u3084\u30aa\u30d6\u30b8\u30a7\u30af\u30c8\u304c\u3069\u306e\u8ddd\u96e2\u307e\u3067\u30d5\u30eb\u30c7\u30a3\u30c6\u30fc\u30eb\u3092\u4fdd\u3064\u304b\u3092\u6c7a\u3081\u307e\u3059\u3002\u4f4e\u3044\u307b\u3069\u9ad8\u901f\u3067\u3059\uff080.5 = \u7d04 +2\u301c3 fps\uff09\u3002
help.D_grass_lod|\u8349\u3084\u690d\u7269\u3092\u63cf\u753b\u3059\u308b\u8ddd\u96e2\u3067\u3059\u3002\u4f4e\u3044\u307b\u3069\u9ad8\u901f\u3067\u3059\u3002
help.D_small_cull_threshold|\u6570\u5024\u304c\u5927\u304d\u3044\u307b\u3069\u3001\u9060\u304f\u306e\u5c0f\u3055\u306a\u30aa\u30d6\u30b8\u30a7\u30af\u30c8\u3092\u65e9\u304f\u7701\u7565\u3057\u307e\u3059\uff08\u9ad8\u901f\u306b\u306a\u308b\u304c\u3001\u30dd\u30c3\u30d7\u30a4\u30f3\u304c\u5897\u3048\u308b\uff09\u30020: \u3059\u3079\u3066\u63cf\u753b\u3002
help.D_directional_shadow_quality|\u592a\u967d\u306e\u5f71\u306e\u30c7\u30a3\u30c6\u30fc\u30eb\u3067\u3059\u3002\u30a6\u30eb\u30c8\u30e9\u3067\u306fGPU\u8ca0\u8377\u304c\u5927\u304d\u304f\u306a\u308a\u307e\u3059\u3002
help.D_reflection_quality|\u53cd\u5c04\u306e\u30c7\u30a3\u30c6\u30fc\u30eb\u3067\u3059\uff08\u6c34\u9762\u3001\u30ac\u30e9\u30b9\u3001\u8eca\uff09\u3002
help.D_global_illumination_quality|\u9593\u63a5\u5149\u306e\u54c1\u8cea\u3067\u3059\u3002Low \u306f\u9ad8\u901f\u3067\u3059\u304c\u3061\u3089\u3064\u304d\u307e\u3059\u3002medium\uff08\u30ed\u30fc\u30a8\u30f3\u30c9\u6a19\u6e96\uff09\u3067\u306f\u3061\u3089\u3064\u304d\u307e\u305b\u3093\u3002Ultra \u306f\u53cd\u5c04\u306b\u8272\u4ed8\u304d\u306e\u6591\u70b9\u304c\u51fa\u308b\u305f\u3081\u63d0\u4f9b\u3057\u3066\u3044\u307e\u305b\u3093\u3002
help.D_volumetrics_quality|\u9727\u3001\u96f2\u3001\u5149\u306e\u7b4b\u3067\u3059\u3002high \u3068 ultra \u3067\u306fGPU\u8ca0\u8377\u304c\u5927\u304d\u304f\u306a\u308a\u307e\u3059\u3002
help.D_particle_quality|\u7159\u3001\u706b\u82b1\u3001\u7206\u767a\u3067\u3059\u3002
help.D_hair_gpu_memory_budget|\u30d8\u30a2\u306e\u30c7\u30a3\u30c6\u30fc\u30eb\u3068\u3001\u305d\u308c\u306b\u4f7f\u3046\u30d3\u30c7\u30aa\u30e1\u30e2\u30ea\u3067\u3059\u3002
help.D_rt_directional_shadows|\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u306b\u3088\u308b\u592a\u967d\u306e\u5f71\u3067\u3059\uff08Series X \u306e\u307f\uff09\u3002
help.D_rt_dynamic_shadows|\u52d5\u304f\u3082\u306e\u306e\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u306e\u5f71\u3067\u3059\uff08Series X \u306e\u307f\uff09\u3002Off \u306e\u307b\u3046\u304c\u9ad8\u901f\u3067\u3059\u3002
help.D_motion_blur|\u30b2\u30fc\u30e0\u306e\u30e2\u30fc\u30b7\u30e7\u30f3\u30d6\u30e9\u30fc\u3067\u3059\u3002\u3059\u3079\u3066\u306ePC\u3067\u65e2\u5b9a\u306f Off\uff08Profile = off\uff09\u3002On \u306b\u3059\u308b\u3068\u5fa9\u6d3b\u3057\u307e\u3059\u3002
help.Vignette|\u753b\u9762\u306e\u56db\u9685\u3092\u6697\u304f\u3059\u308b\u52b9\u679c\u3067\u3059\u3002\u3059\u3079\u3066\u306ePC\u3067\u65e2\u5b9a\u306f Off\u3002On \u306b\u3059\u308b\u3068\u30b2\u30fc\u30e0\u672c\u6765\u306e\u52b9\u679c\u304c\u623b\u308a\u307e\u3059\u3002
help.D_upscaler_sharpening|FSR \u307e\u305f\u306f XeSS \u306e\u3042\u3068\u306b\u9069\u7528\u3059\u308b\u30b7\u30e3\u30fc\u30d7\u30cb\u30f3\u30b0\u3067\u3059\u3002\u30b9\u30e9\u30a4\u30c0\u30fc\u3092 10% \u523b\u307f\u3067\u30c9\u30e9\u30c3\u30b0\u3057\u3066\u304f\u3060\u3055\u3044\u30020% \u306f\u30aa\u30d5\u3001100% \u304c\u6700\u5927\u3067\u3059\u3002Profile: \u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u81ea\u8eab\u306e\u5024\u3002
help.RayTracing|\u30b2\u30fc\u30e0\u306e\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u306b\u3088\u308b\u30e9\u30a4\u30c6\u30a3\u30f3\u30b0\u3001\u53cd\u5c04\u3001\u5f71\u3067\u3059\u3002\u30e9\u30f3\u30c1\u30e3\u30fc\u3067\u9078\u3076\u9805\u76ee\u3067\u306f\u3042\u308a\u307e\u305b\u3093\u3002\u30aa\u30d5\u306b\u3059\u308b\u3068\u30e9\u30a4\u30c6\u30a3\u30f3\u30b0\u304c\u771f\u3063\u9ed2\u306b\u306a\u308a\u307e\u3059\u3002\nOn: \u30b2\u30fc\u30e0\u672c\u6765\u306e\u8a2d\u5b9a\u3002Off: Series S \u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u3067\u5b9f\u884c\u3057\u307e\u3059\u3002\u30b2\u30fc\u30e0\u81ea\u8eab\u306e\u30ec\u30a4\u30c8\u30ec\u30fc\u30b7\u30f3\u30b0\u306a\u3057\u30e2\u30fc\u30c9\u3067\u3059\uff08\u6700\u901f\u3060\u304c\u30c7\u30a3\u30c6\u30fc\u30eb\u306f\u5c11\u3057\u6e1b\u308b\uff09\u3002\nProfile: \u30cf\u30a4\u30a8\u30f3\u30c9\uff08Series X\uff09\u306f On\u3001\u30ed\u30fc\u30a8\u30f3\u30c9\uff08Series S\uff09\u306f Off\u3002
help.CrashData|\u30b2\u30fc\u30e0\u304c\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u3068\u304d\uff08'device removed'\uff09\u3060\u3051\u4f7f\u3044\u307e\u3059\u3002\u30c9\u30e9\u30a4\u30d0\u30fc\u304c\u30ab\u30fc\u30c9\u306e\u52d5\u4f5c\u3092\u8a18\u9332\u3057\u3001\u30ed\u30b0\u306b\u30af\u30e9\u30c3\u30b7\u30e5\u3057\u305f\u30b7\u30a7\u30fc\u30c0\u30fc\u304c\u793a\u3055\u308c\u307e\u3059\u3002\u5c11\u3057\u9045\u304f\u306a\u308a\u307e\u3059\u3002\u30aa\u30f3\u306b\u3057\u3066\u3001\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u307e\u3067\u30d7\u30ec\u30a4\u3057\u305f\u3089\u3001\u30c4\u30fc\u30eb > \u30ed\u30b0\u3092\u4fdd\u5b58 \u3092\u5b9f\u884c\u3057\u3066 zip \u3092\u9001\u3063\u3066\u304f\u3060\u3055\u3044\u3002
help.Hdr|HDR \u30e2\u30cb\u30bf\u30fc\u3067 HDR10 \u6620\u50cf\u3092\u51fa\u529b\u3057\u307e\u3059\u3002\u5148\u306b Windows \u3067 HDR \u3092\u30aa\u30f3\u306b\u3057\u3066\u304f\u3060\u3055\u3044\uff08\u8a2d\u5b9a > \u30b7\u30b9\u30c6\u30e0 > \u30c7\u30a3\u30b9\u30d7\u30ec\u30a4 > HDR \u3092\u4f7f\u3046\uff09\u3002\u30aa\u30f3\u306b\u3057\u306a\u3044\u3068\u6620\u50cf\u306f SDR \u306e\u307e\u307e\u3067\u3059\u3002\n\u30e1\u30cb\u30e5\u30fc\u3068HUD\u306f 200 nits \u3067\u3059\uff08\u8a73\u7d30: JAXE_HDR_PAPER_WHITE=80..500\uff09\u3002\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3068\u4f75\u7528\u3067\u304d\u307e\u3059\u3002
help.FirstPerson|\u4e00\u4eba\u79f0\u8996\u70b9\u3067\u958b\u59cb\u3057\u307e\u3059\uff08\u30ab\u30e1\u30e9\u304c\u30ad\u30e3\u30e9\u30af\u30bf\u30fc\u306e\u76ee\u306e\u4f4d\u7f6e\uff09\u3002\u30b2\u30fc\u30e0\u4e2d\u306f V\uff08\u30ab\u30e1\u30e9: \u8fd1\u3001\u9060\u3001\u4e00\u4eba\u79f0\uff09\u307e\u305f\u306f F10 \u30e1\u30cb\u30e5\u30fc\u3067\u5207\u308a\u66ff\u3048\u3089\u308c\u307e\u3059\u3002
help.Prompts|\u30b2\u30fc\u30e0\u306b\u8868\u793a\u3059\u308b\u30dc\u30bf\u30f3\u30a2\u30a4\u30b3\u30f3\u3067\u3059\u3002Auto: DualSense/DualShock \u63a5\u7d9a\u6642\u306f PlayStation \u306e\u8a18\u53f7\u3001\u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\u4f7f\u7528\u6642\u306f\u30ad\u30fc\u30ad\u30e3\u30c3\u30d7\u3001\u305d\u308c\u4ee5\u5916\u306f Xbox\u3002\u6b21\u56de\u8d77\u52d5\u304b\u3089\u53cd\u6620\u3055\u308c\u307e\u3059\u3002
help.Intro|Skip: \u8d77\u52d5\u6642\u306e\u52d5\u753b\u3092\u30b9\u30ad\u30c3\u30d7\u3057\u3066\u3001\u305d\u306e\u307e\u307e\u30b2\u30fc\u30e0\u306b\u5165\u308a\u307e\u3059\u3002Play: \u52d5\u753b\u3092\u518d\u751f\u3057\u307e\u3059\u3002
help.Ultimate|On: \u30b2\u30fc\u30e0\u304c\u30a2\u30eb\u30c6\u30a3\u30e1\u30c3\u30c8\u7248\u306e\u30b3\u30f3\u30c6\u30f3\u30c4\uff08\u30a2\u30eb\u30c6\u30a3\u30e1\u30c3\u30c8\u30a2\u30c3\u30d7\u30b0\u30ec\u30fc\u30c9\u3068\u8ffd\u52a0\u30d1\u30c3\u30af\uff09\u3092\u8aad\u307f\u8fbc\u307f\u307e\u3059\u3002\u3053\u308c\u3089\u3067\u4f5c\u3063\u305f\u30bb\u30fc\u30d6\u306b\u306f\u305d\u308c\u3089\u304c\u5fc5\u8981\u3067\u3059\u3002Off: \u30b9\u30bf\u30f3\u30c0\u30fc\u30c9\u7248\u306e\u307f\u3002
help.StreamBudget|\u30b2\u30fc\u30e0\u304c\u30c6\u30af\u30b9\u30c1\u30e3\u3084\u5efa\u7269\u306e\u30b9\u30c8\u30ea\u30fc\u30df\u30f3\u30b0\u306b\u4f7f\u3046\u30ab\u30fc\u30c9\u30e1\u30e2\u30ea\u306e\u91cf\u3067\u3059\u3002Auto: VRAM 10 GB+ \u306e\u30ab\u30fc\u30c9\u3067\u306f\u30d7\u30ec\u30a4\u4e2d\u306b\u52d5\u7684\u306b\u7ba1\u7406\u3057\u3001\u9ad8\u901f\u30b5\u30a4\u30ba\u304b\u3089 2 GB \u306e\u4f59\u88d5\u3092\u78ba\u4fdd\u3057\u307e\u3059\uff08Series X \u306f 3600 MB\u3001Series S \u306f 2000 MB\uff09\u300210 GB \u672a\u6e80\u306e\u30ab\u30fc\u30c9\uff08\u4f8b: 8 GB\uff09\u3067\u306f\u56fa\u5b9a\u30d7\u30fc\u30eb\u3092\u7dad\u6301\u3057\u307e\u3059\uff08Series S / \u30ed\u30fc\u30a8\u30f3\u30c9\u306f 2000 MB\u3001Series X \u306f\u30ab\u30fc\u30c9\u306e\u6700\u5927 1/3\uff09\u3002100 MB \u523b\u307f\uff081600-6000 MB\uff09\u3067\u624b\u52d5\u8abf\u6574\u3067\u304d\u307e\u3059\u3002\u5730\u9762\u3084\u58c1\u304c\u307c\u3084\u3051\u308b\u30fb\u9045\u308c\u3066\u8868\u793a\u3055\u308c\u308b\u5834\u5408\u306f\u5927\u304d\u304f\u3001\u6570\u5206\u5f8c\u306b\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u304c\u534a\u6e1b\u3059\u308b\u5834\u5408\u306f\u5c0f\u3055\u304f\u3057\u3066\u304f\u3060\u3055\u3044\u3002
help.Mods|On: mods \u30d5\u30a9\u30eb\u30c0\uff08\u30c4\u30fc\u30eb > Mods\u30d5\u30a9\u30eb\u30c0\u3092\u958b\u304f\uff09\u5185\u306e .dll \u3068 .asi \u306e Mod \u304c\u3059\u3079\u3066\u30b2\u30fc\u30e0\u8d77\u52d5\u6642\u306b\u8aad\u307f\u8fbc\u307e\u308c\u308b\u305f\u3081\u3001Mod \u3092\u500b\u5225\u30d3\u30eb\u30c9\u306a\u3057\u3067\u5171\u6709\u3067\u304d\u307e\u3059\u3002Off: \u4f55\u3082\u8aad\u307f\u8fbc\u307f\u307e\u305b\u3093\uff08Mod \u304c\u554f\u984c\u306e\u539f\u56e0\u304b\u3092\u78ba\u304b\u3081\u308b\u3068\u304d\u306b\u4f7f\u7528\uff09\u3002
help.D_exposure|\u6700\u7d42\u7684\u306a\u6620\u50cf\u306e\u660e\u308b\u3055\u3092\u30b9\u30c8\u30c3\u30d7\uff08EV\uff09\u5358\u4f4d\u3067\u8abf\u6574\u3057\u307e\u3059\u30020 \u672a\u6e80\u306f\u6697\u304f\u30010 \u8d85\u306f\u660e\u308b\u304f\u306a\u308a\u307e\u3059\u3002\u30b9\u30e9\u30a4\u30c0\u30fc\u3092 0.25 EV \u523b\u307f\uff08-1.00\u301c+1.00\uff09\u3067\u30c9\u30e9\u30c3\u30b0\u3057\u3066\u304f\u3060\u3055\u3044\u3002Profile: \u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u81ea\u8eab\u306e\u5024\u3002\u30b2\u30fc\u30e0\u4e2d\u3082\u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u3067\u8abf\u6574\u3067\u304d\u307e\u3059\uff08F10 > Picture\uff09\u3002
help.Extra|\u30c6\u30b9\u30c8\u7528\u3067\u3059\u3002';' \u3067\u533a\u5207\u3063\u305f KEY=value \u306e\u30da\u30a2\uff08JAXE_ \u306e\u540d\u524d\u306e\u307f\uff09\u3067\u3001\u4e0a\u306e\u3059\u3079\u3066\u306e\u8a2d\u5b9a\u306e\u4e0a\u306b\u6700\u5f8c\u306b\u9069\u7528\u3055\u308c\u307e\u3059\u3002\u6307\u793a\u304c\u306a\u3044\u9650\u308a\u7a7a\u306e\u307e\u307e\u306b\u3057\u3066\u304f\u3060\u3055\u3044\u3002JAXE_ \u540d\u3092\u5165\u529b\u3059\u308b\u3068\u30b9\u30a4\u30c3\u30c1\u304c\u5019\u88dc\u8868\u793a\u3055\u308c\u3001\u30b9\u30a4\u30c3\u30c1 \u30dc\u30bf\u30f3\u3067\u5168\u4e00\u89a7\u3092\u898b\u3089\u308c\u307e\u3059\u3002
tool.Compile Shaders|\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u30b3\u30f3\u30d1\u30a4\u30eb
tooldesc.Compile Shaders|\u30b2\u30fc\u30e0\u304c\u3053\u308c\u307e\u3067\u306b\u51fa\u4f1a\u3063\u305f\u3059\u3079\u3066\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u3001\u4eca\u3059\u3050\u5168CPU\u30b3\u30a2\u3067\u30b3\u30f3\u30d1\u30a4\u30eb\u3057\u3001\u9032\u884c\u72b6\u6cc1\u3092\u30a6\u30a3\u30f3\u30c9\u30a6\u306b\u8868\u793a\u3057\u307e\u3059\uff08\u521d\u56de\u306f10\u301c30\u5206\u304b\u304b\u308a\u307e\u3059\uff09\u3002\u4ee5\u964d\u306f\u30b3\u30f3\u30d1\u30a4\u30eb\u306a\u3057\u3067\u30b2\u30fc\u30e0\u304c\u8d77\u52d5\u3057\u307e\u3059\u3002
tool.Save Logs|\u30ed\u30b0\u3092\u4fdd\u5b58
tooldesc.Save Logs|\u6700\u65b0\u306e\u30ed\u30b0\u3068\u8a2d\u5b9a\u30921\u3064\u306e zip \u306b\u307e\u3068\u3081\u3066\u30c7\u30b9\u30af\u30c8\u30c3\u30d7\u306b\u7f6e\u304d\u307e\u3059\u3002\u30d0\u30b0\u5831\u544a\u7528\u3067\u3059\u3002
tool.Reset Game Settings|\u30b2\u30fc\u30e0\u8a2d\u5b9a\u3092\u30ea\u30bb\u30c3\u30c8
tooldesc.Reset Game Settings|\u30b2\u30fc\u30e0\u5185\uff08F10\uff09\u306e\u8a2d\u5b9a\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3059\u3002\u30e9\u30f3\u30c1\u30e3\u30fc\u3067\u306e\u9078\u629e\u306f\u305d\u306e\u307e\u307e\u6b8b\u308a\u307e\u3059\u3002
tool.Fix Shaders|\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u4fee\u5fa9
tooldesc.Fix Shaders|\u6620\u50cf\u304c\u5d29\u308c\u3066\u898b\u3048\u308b\u3068\u304d\u3084\u3001\u30b2\u30fc\u30e0\u304c\u8aad\u307f\u8fbc\u307f\u4e2d\u306b\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u3068\u304d\u306b\u3001\u30b7\u30a7\u30fc\u30c0\u30fc\u30ad\u30e3\u30c3\u30b7\u30e5\u3092\u8107\u306b\u9000\u907f\u3057\u307e\u3059\u3002\u6b21\u56de\u8d77\u52d5\u6642\u306b\u3059\u3079\u3066\u3092\u518d\u30b3\u30f3\u30d1\u30a4\u30eb\u3057\u307e\u3059\u3002
tool.Shader Cache Folder|\u30ad\u30e3\u30c3\u30b7\u30e5\u306e\u4fdd\u5b58\u5148
tooldesc.Shader Cache Folder|\u30b3\u30f3\u30d1\u30a4\u30eb\u6e08\u307f\u30b7\u30a7\u30fc\u30c0\u30fc\u306e\u4fdd\u5b58\u5834\u6240\u3067\u3059\uff08\u6570 GB\uff09\u3002\u65e2\u5b9a: C: \u306e %LOCALAPPDATA%\\jaxe\\cache\u3002\u5225\u306e\u30c9\u30e9\u30a4\u30d6\u306e\u30d5\u30a9\u30eb\u30c0\u3092\u9078\u3076\u3068\u30ad\u30e3\u30c3\u30b7\u30e5\u304c\u305d\u3053\u3078\u79fb\u52d5\u3057\u307e\u3059\u3002\u79fb\u52d5\u3059\u308b\u3060\u3051\u3067\u3001\u518d\u30b3\u30f3\u30d1\u30a4\u30eb\u306f\u3057\u307e\u305b\u3093\u3002
tool.Import Save Folder|\u30bb\u30fc\u30d6\u30d5\u30a9\u30eb\u30c0\u3092\u53d6\u8fbc
tooldesc.Import Save Folder|\u30bb\u30fc\u30d6\u304c\u5165\u3063\u3066\u3044\u308b\u30d5\u30a9\u30eb\u30c0\uff08zip \u3067\u306f\u306a\u3044\u3082\u306e\uff09\u3092\u9078\u3073\u307e\u3059\u3002SARC0000~... \u30d5\u30a9\u30eb\u30c0\u3001\u307e\u305f\u306f\u305d\u306e\u4e0a\u4f4d\u306e\u30d5\u30a9\u30eb\u30c0\u3067\u304b\u307e\u3044\u307e\u305b\u3093\uff08\u53e4\u3044\u30a4\u30f3\u30b9\u30c8\u30fc\u30eb\u306e data \u30d5\u30a9\u30eb\u30c0\u5168\u4f53\u3067\u3082\u53ef\uff09\u3002\u73fe\u5728\u306e\u30bb\u30fc\u30d6\u306f\u5148\u306b\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\u3055\u308c\u307e\u3059\u3002
tool.Import Save|\u30bb\u30fc\u30d6\u3092\u53d6\u308a\u8fbc\u3080
tooldesc.Import Save|\u30bb\u30fc\u30d6\u304c\u5165\u3063\u3066\u3044\u308b zip\uff08SARC0000~... \u30d5\u30a9\u30eb\u30c0\u306f\u3069\u306e\u968e\u5c64\u3067\u3082\u53ef\uff09\u3001\u307e\u305f\u306f\u5225\u306e\u30a4\u30f3\u30b9\u30c8\u30fc\u30eb\u306e jaxe.exe \u3092\u9078\u3093\u3067\u3001\u305d\u306e\u30bb\u30fc\u30d6\u3092\u30b3\u30d4\u30fc\u3057\u307e\u3059\u3002\u73fe\u5728\u306e\u30bb\u30fc\u30d6\u306f\u5148\u306b\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\u3055\u308c\u307e\u3059\u3002
tool.Reset All Settings|\u5168\u8a2d\u5b9a\u3092\u30ea\u30bb\u30c3\u30c8
tooldesc.Reset All Settings|\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u3059\u3079\u3066\u306e\u8a2d\u5b9a\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3059\uff08\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3001\u30ad\u30e3\u30c3\u30b7\u30e5\u30d5\u30a9\u30eb\u30c0\u3001\u30c6\u30fc\u30de\u306f\u7dad\u6301\uff09\u3002\u30b2\u30fc\u30e0\u5185\u3067 F10 > Controls > Reset \u3092\u62bc\u3059\u3068\u3001\u30b2\u30fc\u30e0\u81ea\u8eab\u306e\u8a2d\u5b9a\u3082\u5143\u306b\u623b\u308a\u307e\u3059\u3002
tool.Load Save Preset|\u30d7\u30ea\u30bb\u30c3\u30c8\u30bb\u30fc\u30d6
tooldesc.Load Save Preset|jaxe \u306b\u540c\u68b1\u3055\u308c\u3066\u3044\u308b\u30bb\u30fc\u30d6\uff08saves\\presets\uff09\u304b\u3089\u59cb\u3081\u307e\u3059\u3002\u5e8f\u76e4\u30b9\u30c8\u30fc\u30ea\u30fc\u306e\u30bb\u30fc\u30d62\u3064\u3001\u9032\u884c\u5ea670%\u306e\u30bb\u30fc\u30d6\u3001100%\u306e\u30bb\u30fc\u30d6\u304c\u3042\u308a\u307e\u3059\u3002\u73fe\u5728\u306e\u30bb\u30fc\u30d6\u306f\u5148\u306b\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\u3055\u308c\u307e\u3059\u3002
tool.Open Mods Folder|Mods\u30d5\u30a9\u30eb\u30c0\u3092\u958b\u304f
tooldesc.Open Mods Folder|Mods: Mod \u306e .dll \u307e\u305f\u306f .asi \u30d5\u30a1\u30a4\u30eb\u3092\u3053\u3053\u306b\u7f6e\u3044\u3066\u304f\u3060\u3055\u3044\u3002\u6b21\u56de\u30b2\u30fc\u30e0\u3092\u8d77\u52d5\u3057\u305f\u3068\u304d\u306b\u8aad\u307f\u8fbc\u307e\u308c\u307e\u3059\uff08\u30b7\u30b9\u30c6\u30e0 > Mod \u3067\u3059\u3079\u3066\u30aa\u30d5\u306b\u3067\u304d\u307e\u3059\uff09\u3002Mod \u306f\u3053\u308c\u3089\u306e\u30d5\u30a1\u30a4\u30eb\u306e\u5f62\u3067\u5171\u6709\u3057\u3066\u304f\u3060\u3055\u3044\u3002
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames \u306f\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u30c9\u30e9\u30a4\u30d0\u30fc\u81ea\u8eab\u306e\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u6a5f\u80fd\u3067\u3001AMD Software (Adrenalin) \u3067\u306e\u307f\u30aa\u30f3\u306b\u3067\u304d\u307e\u3059\uff08Gaming > Graphics > AMD Fluid Motion Frames\uff09\u3002\u3053\u306e\u30dc\u30bf\u30f3\u306f AMD Software \u3092\u958b\u304d\u307e\u3059\u3002\u30aa\u30f3\u306b\u3057\u3066\u3044\u308b\u9593\u306f\u3001\u3053\u3053\u3067\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3092 Off \u306b\u3057\u3066\u304f\u3060\u3055\u3044\uff08\u751f\u6210\u5668\u304c2\u3064\u540c\u6642\u306b\u52d5\u304f\u3068\u6b8b\u50cf\u304c\u51fa\u307e\u3059\uff09\u3002
tool.Open Logs|\u30ed\u30b0\u3092\u958b\u304f
tooldesc.Open Logs|\u5b9f\u884c\u306e\u305f\u3073\u306b\u3001\u30ed\u30b0\u3068\u4f7f\u7528\u3057\u305f\u8a2d\u5b9a\u304c\u6b63\u78ba\u306b\u66f8\u304d\u8fbc\u307e\u308c\u307e\u3059\u3002\u554f\u984c\u3092\u5831\u544a\u3059\u308b\u3068\u304d\u306f\u3053\u308c\u3089\u3092\u6dfb\u4ed8\u3057\u3066\u304f\u3060\u3055\u3044\u3002
tool.Get XeSS|XeSS \u3092\u5165\u624b
tooldesc.Get XeSS|Intel \u516c\u5f0f\u306e\u30ea\u30ea\u30fc\u30b9\u304b\u3089 Intel XeSS\uff08\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u3068\u30d5\u30ec\u30fc\u30e0\u751f\u6210\uff09\u3092\u30c0\u30a6\u30f3\u30ed\u30fc\u30c9\u3057\u3066\u30bb\u30c3\u30c8\u30a2\u30c3\u30d7\u3057\u307e\u3059\u3002\u7d04 60 MB\u3002XeSS \u3092\u521d\u3081\u3066\u9078\u3093\u3060\u3068\u304d\u306b\u3082\u81ea\u52d5\u3067\u884c\u308f\u308c\u307e\u3059\u3002
tool.Get ANR FG|ANR FG \u3092\u5165\u624b
tooldesc.Get ANR FG|GitHub \u306e\u30ea\u30ea\u30fc\u30b9\u304b\u3089 Apex Neural Rendering FG (V.B20) \u3092\u30c0\u30a6\u30f3\u30ed\u30fc\u30c9\u3057\u3001bin\\OptiScaler\\custom \u306b\u30bb\u30c3\u30c8\u30a2\u30c3\u30d7\u3057\u307e\u3059\u3002ANR \u3092\u521d\u3081\u3066\u9078\u3093\u3060\u3068\u304d\u306b\u3082\u81ea\u52d5\u3067\u884c\u308f\u308c\u307e\u3059\u3002
tool.Open VISE Scripts Folder|VISE\u30b9\u30af\u30ea\u30d7\u30c8
tooldesc.Open VISE Scripts Folder|VISE Luau Mod\uff08.luau\uff09\u3092\u3053\u3053\u306b\u7f6e\u3044\u3066\u304f\u3060\u3055\u3044\u3002Mod\u30e1\u30cb\u30e5\u30fc\u304c\u30aa\u30f3\u306e\u3068\u304d\u306b\u4e00\u7dd2\u306b\u8aad\u307f\u8fbc\u307e\u308c\u307e\u3059\uff08\u30b7\u30b9\u30c6\u30e0 > Mod\u30e1\u30cb\u30e5\u30fc\uff09\u3002
tool.Export Settings|\u8a2d\u5b9a\u3092\u66f8\u304d\u51fa\u3059
tooldesc.Export Settings|\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u3059\u3079\u3066\u306e\u8a2d\u5b9a\u3092\u30d5\u30a1\u30a4\u30eb\u306b\u4fdd\u5b58\u3057\u307e\u3059\uff08\u4fdd\u7ba1\u3001\u5225\u306ePC\u3078\u306e\u79fb\u884c\u3001\u5171\u6709\u306b\u4f7f\u3048\u307e\u3059\uff09\u3002\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3068\u30b7\u30a7\u30fc\u30c0\u30fc\u30ad\u30e3\u30c3\u30b7\u30e5\u30d5\u30a9\u30eb\u30c0\u306f\u542b\u307e\u308c\u307e\u305b\u3093\u3002
tool.Import Settings|\u8a2d\u5b9a\u3092\u8aad\u307f\u8fbc\u3080
tooldesc.Import Settings|\u66f8\u304d\u51fa\u3057\u305f\u30d5\u30a1\u30a4\u30eb\u304b\u3089\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u8a2d\u5b9a\u3092\u8aad\u307f\u8fbc\u307f\u307e\u3059\u3002\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3001\u30b7\u30a7\u30fc\u30c0\u30fc\u30ad\u30e3\u30c3\u30b7\u30e5\u30d5\u30a9\u30eb\u30c0\u3001\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306f\u305d\u306e\u307e\u307e\u7dad\u6301\u3055\u308c\u307e\u3059\u3002
tool.Check Updates|\u30a2\u30c3\u30d7\u30c7\u30fc\u30c8\u78ba\u8a8d
tooldesc.Check Updates|\u65b0\u3057\u3044\u30ea\u30ea\u30fc\u30b9\u304c\u3042\u308b\u304b\u78ba\u8a8d\u3057\u307e\u3059\u3002\u8a2d\u5b9a\u3001\u30bb\u30fc\u30d6\u3001\u30b7\u30a7\u30fc\u30c0\u30fc\u30ad\u30e3\u30c3\u30b7\u30e5\u3001\u30ed\u30b0\u306f\u305d\u306e\u307e\u307e\u6b8b\u308a\u307e\u3059\u3002\u6ce8\u610f\uff1a\u30a2\u30c3\u30d7\u30c7\u30fc\u30c8\u3059\u308b\u3068 jaxe.ps1 \u304c\u6a19\u6e96\u30e9\u30f3\u30c1\u30e3\u30fc\u3067\u4e0a\u66f8\u304d\u3055\u308c\u308b\u305f\u3081\u3001\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\u3059\u308b\u304b\u3001\u66f4\u65b0\u5f8c\u306b jaxe+ \u3092\u518d\u30a4\u30f3\u30b9\u30c8\u30fc\u30eb\u3057\u3066\u304f\u3060\u3055\u3044\u3002
sw.JAXE_FRAME_RATE|\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u4e0a\u9650\u30020 = \u7121\u5236\u9650\u300130 \u306f\u30b2\u30fc\u30e0\u3092\u672c\u6765\u306e30\u3067\u52d5\u304b\u3057\u3001\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306760\u3092\u8868\u793a\u3057\u307e\u3059\u3002\u4e0a\u9650\u304c\u9ad8\u3044\u307b\u3069GPU\u6642\u9593\u3092\u6d88\u8cbb\u3057\u307e\u3059\u3002
sw.JAXE_RESOLUTION|\u6620\u50cf\u3068HUD\u3092\u63cf\u753b\u3059\u308b\u30b5\u30a4\u30ba\uff08WxH\uff09\u3002\u672a\u8a2d\u5b9a = \u30b2\u30fc\u30e0\u672c\u6765\u306e\u30b5\u30a4\u30ba\uff08Series X \u3067\u306f 4K\uff09\u3002\u5c0f\u3055\u3044\u307b\u3069\u9ad8\u901f\u3067\u3059\u3002
sw.JAXE_UPSCALER|\u4f7f\u7528\u3059\u308b\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc: fsr\u3001xess\u3001\u307e\u305f\u306f off\u3002\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306b\u306f fsr \u304b xess \u304c\u5fc5\u8981\u3067\u3059\u3002
sw.JAXE_UPSCALER_SCALE|\u63cf\u753b\u30b9\u30b1\u30fc\u30eb: 1.0 \u30cd\u30a4\u30c6\u30a3\u30d6\u30010.77 Ultra Quality\u30010.6667 Quality\u30010.58 Balanced\u30010.5 Performance\u30010.3333 Ultra Performance\u3002\u4f4e\u3044\u307b\u3069\u9ad8\u901f\u3067\u3001\u6620\u50cf\u306f\u307c\u3084\u3051\u307e\u3059\u3002
sw.JAXE_FSR_VERSION|FSR \u306e\u30d0\u30fc\u30b8\u30e7\u30f3\u3092\u5f37\u5236\u3057\u307e\u3059\uff08\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u3068\u30d5\u30ec\u30fc\u30e0\u751f\u6210\uff09\u3002\u672a\u8a2d\u5b9a = \u30c9\u30e9\u30a4\u30d0\u30fc\u304c\u63d0\u4f9b\u3059\u308b\u6700\u65b0\u7248\u3002
sw.JAXE_FRAME_GENERATION|\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306e\u500d\u7387\u3067\u3001JAXE_FRAME_GENERATOR \u3068\u4f75\u7528\u3057\u307e\u3059\u3002\u52d5\u304d\u306f\u6ed1\u3089\u304b\u306b\u306a\u308a\u307e\u3059\u304c\u3001\u30b2\u30fc\u30e0\u901f\u5ea6\u306f\u4e0a\u304c\u308a\u307e\u305b\u3093\u3002\u5b9f\u30d5\u30ec\u30fc\u30e0\u304c\u7d04 40 fps \u4ee5\u4e0a\u306e\u3068\u304d\u306b\u4f7f\u3063\u3066\u304f\u3060\u3055\u3044\u3002
sw.JAXE_FRAME_GENERATOR|\u4f7f\u7528\u3059\u308b\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u5668: fsr \u307e\u305f\u306f dlss\uff08Apex ANR FG \u306f dlss \u7d4c\u7531\uff09\u3002
sw.JAXE_FSR_FG_VERSION|FSR \u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306e\u30d0\u30fc\u30b8\u30e7\u30f3\u3002RX 9000 \u30b7\u30ea\u30fc\u30ba\u4ee5\u5916\u306e\u30ab\u30fc\u30c9\u3067\u306f 3.1 \u3092\u4f7f\u7528\u3057\u307e\u3059\u3002
sw.JAXE_XESS_FG|XeSS \u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306e\u679a\u6570\uff082\u30013\u3001\u307e\u305f\u306f 4\uff09\u3002
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: \u5165\u529b\u9045\u5ef6\u3092\u8efd\u6e1b\u3057\u307e\u3059\u3002FSR 2x \u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3001\u307e\u305f\u306f\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u306a\u3057\u3067\u4f7f\u3048\u307e\u3059\u3002XeSS \u3084 OptiScaler \u306e\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u3068\u306f\u4f75\u7528\u3067\u304d\u307e\u305b\u3093\u3002
sw.JAXE_REFLEX|Reflex \u30b9\u30a4\u30c3\u30c1\u3002\u30e9\u30f3\u30c1\u30e3\u30fc\u306f Apex ANR FG \u4f7f\u7528\u6642\u306b\u3053\u308c\u3092\u30aa\u30d5\u306b\u3057\u307e\u3059\uff08OptiScaler \u7d4c\u7531\u3060\u3068\u5168\u30d5\u30ec\u30fc\u30e0\u304c\u7d04 200 ms \u6ede\u7559\u3057\u305f\u305f\u3081\uff09\u3002
sw.JAXE_EVEN_PACING|\u30d5\u30ec\u30fc\u30e0\u751f\u6210\u6642\u306b\u30d5\u30ec\u30fc\u30e0\u3092\u5747\u7b49\u306a\u9593\u9694\u3067\u958b\u59cb\u3057\u3001\u9045\u308c\u3092\u53d6\u308a\u623b\u3059\u305f\u3081\u306b\u65e9\u304f\u59cb\u307e\u3063\u305f\u30d5\u30ec\u30fc\u30e0\u304c\u30b8\u30e3\u30c0\u30fc\u3068\u3057\u3066\u898b\u3048\u306a\u3044\u3088\u3046\u306b\u3057\u307e\u3059\u3002
sw.JAXE_DISPLAY_MODE|\u30a6\u30a3\u30f3\u30c9\u30a6\u30e2\u30fc\u30c9: borderless\u3001fullscreen\u3001\u307e\u305f\u306f windowed\u3002
sw.JAXE_BORDERLESS|1 \u306f\u30b2\u30fc\u30e0\u81ea\u8eab\u306e\u8a2d\u5b9a\u3088\u308a\u512a\u5148\u3057\u3066\u30dc\u30fc\u30c0\u30fc\u30ec\u30b9\u3092\u5f37\u5236\u3057\u30010 \u306f Windowed \u306b\u3057\u307e\u3059\u3002\u30b2\u30fc\u30e0\u4e2d\u306f Alt+Enter \u3067\u5207\u308a\u66ff\u3048\u3089\u308c\u307e\u3059\u3002
sw.JAXE_BORDERLESS_SHORT|\u30a6\u30a3\u30f3\u30c9\u30a6\u306e\u9ad8\u3055\u3092 1 px \u77ed\u304f\u3057\u307e\u3059\uff08240Hz+ DSC \u30e2\u30cb\u30bf\u30fc\u306e No Signal \u5bfe\u7b56\uff09\u3002\u5c11\u3057\u6ed1\u3089\u304b\u3055\u304c\u843d\u3061\u3001\u30bf\u30b9\u30af\u30d0\u30fc\u304c\u898b\u3048\u308b\u3053\u3068\u304c\u3042\u308a\u307e\u3059\u3002
sw.JAXE_NO_TEARING|No Signal \u5bfe\u7b56\u3068\u4f75\u7528\u3059\u308b\u30c6\u30a3\u30a2\u30ea\u30f3\u30b0\u9632\u6b62\u30e2\u30fc\u30c9\u3067\u3001Windows \u306b\u753b\u9762\u306e\u5408\u6210\u3092\u7d9a\u3051\u3055\u305b\u307e\u3059\u3002
sw.JAXE_CONTROLS|\u5165\u529b: auto\u3001mnk\uff08\u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\uff09\u3001\u307e\u305f\u306f pad\uff08\u30b3\u30f3\u30c8\u30ed\u30fc\u30e9\u30fc\uff09\u3002
sw.JAXE_MNK|0 \u306f\u30cd\u30a4\u30c6\u30a3\u30d6\u306e\u30de\u30a6\u30b9\u3068\u30ad\u30fc\u30dc\u30fc\u30c9\u5bfe\u5fdc\u3092\u30aa\u30d5\u306b\u3057\u307e\u3059\uff08\u30b3\u30f3\u30c8\u30ed\u30fc\u30e9\u30fc\u5c02\u7528\uff09\u3002
sw.JAXE_PROMPTS|\u30dc\u30bf\u30f3\u30a2\u30a4\u30b3\u30f3: keys\u3001playstation\u3001\u307e\u305f\u306f xbox\u3002
sw.JAXE_FIRST_PERSON|\u4e00\u4eba\u79f0\u8996\u70b9\u3092\u30aa\u30f3\u306b\u3057\u307e\u3059\uff08\u30b2\u30fc\u30e0\u4e2d\u306f F7 \u3067\u5207\u308a\u66ff\u3048\uff09\u3002
sw.JAXE_HDR|HDR10 \u51fa\u529b\u3002\u305d\u306e\u30e2\u30cb\u30bf\u30fc\u3067 Windows \u306e HDR \u3092\u30aa\u30f3\u306b\u3059\u308b\u5fc5\u8981\u304c\u3042\u308a\u307e\u3059\u3002\u30aa\u30d5\u3060\u3068\u6620\u50cf\u306f SDR \u306e\u307e\u307e\u3067\u3059\u3002
sw.JAXE_HDR_PAPER_WHITE|HDR \u30aa\u30f3\u6642\u306e SDR \u30e1\u30cb\u30e5\u30fc\u3068HUD\u306e\u660e\u308b\u3055\uff08nits \u5358\u4f4d\uff09\u3002
sw.JAXE_STREAM_AUTO|\u30b2\u30fc\u30e0\u304c\u30ab\u30fc\u30c9\u306e\u30e1\u30e2\u30ea\u306b\u5408\u308f\u305b\u3066\u30b9\u30c8\u30ea\u30fc\u30df\u30f3\u30b0\u30e1\u30e2\u30ea\u30d7\u30fc\u30eb\u3092\u7ba1\u7406\u3057\u3001\u30e1\u30e2\u30ea\u304c\u57cb\u307e\u308b\u3068\u304d\u3060\u3051 JAXE_STREAM_FLOOR_MB \u307e\u3067\u4e0b\u3052\u307e\u3059\u3002
sw.JAXE_STREAM_FLOOR_MB|\u3053\u306e\u81ea\u52d5\u30d7\u30fc\u30eb\u306e\u4e0b\u9650\u3067\u3059\uff08Series X \u306f 3600\u3001Series S \u306f 2000\uff09\u3002\u4f4e\u3059\u304e\u308b\u3068\u5730\u9762\u3084\u6728\u304c\u6b20\u3051\u307e\u3059\u3002
sw.JAXE_CARD_BUDGET_MB|\u30c6\u30b9\u30c8\u7528: \u30ab\u30fc\u30c9\u306e\u30e1\u30e2\u30ea\u4e88\u7b97\u304c\u3053\u306e MB \u5024\u3067\u3042\u308b\u304b\u306e\u3088\u3046\u306b\u30b2\u30fc\u30e0\u3092\u5b9f\u884c\u3057\u307e\u3059\uff08VRAM 8 GB \u306e\u30ab\u30fc\u30c9\u3067\u306f\u7d04 7000\uff09\u3002
sw.JAXE_SHADER_OPT|\u3088\u308a\u9ad8\u901f\u306a\u30b7\u30a7\u30fc\u30c0\u30fc\u5909\u63db\u30aa\u30d7\u30b7\u30e7\u30f3\uff08\u30cd\u30a4\u30c6\u30a3\u30d6 16 \u30d3\u30c3\u30c8\u3001\u901a\u5e38\u306e\u4e57\u7b97\u3001\u6b63\u78ba\u306a min/max\u3001\u30cf\u30fc\u30d5\u4e38\u3081\uff09\u3002\u5909\u66f4\u3059\u308b\u3068\u4e00\u5ea6\u30b7\u30a7\u30fc\u30c0\u30fc\u3092\u518d\u30d3\u30eb\u30c9\u3059\u308b\u3053\u3068\u304c\u3042\u308a\u307e\u3059\u3002
sw.JAXE_FEED_DIRECT|\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u30d2\u30fc\u30d7\u3092\u30bf\u30a4\u30c8\u30eb\u30e1\u30e2\u30ea\u304b\u3089\u76f4\u63a5\u4f9b\u7d66\u3057\u307e\u3059\u3002RX 9070 XT \u3067\u7d04 +17% fps\u3002
sw.JAXE_PIPELINE_SMOOTH|\u30d7\u30ec\u30a4\u4e2d\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u30b3\u30f3\u30d1\u30a4\u30eb\u3092\u6ed1\u3089\u304b\u306b\u3057\u307e\u3059\uff08Compile: Smooth\uff09\u3002\u521d\u3081\u3066\u51fa\u4f1a\u3046\u30d1\u30a4\u30d7\u30e9\u30a4\u30f3\u306b\u3088\u308b\u30d5\u30ec\u30fc\u30e0\u306e\u505c\u6b62\u304c\u6e1b\u308a\u307e\u3059\u3002
sw.JAXE_PRELOAD_THREADS|\u30b7\u30a7\u30fc\u30c0\u30fc\u30d3\u30eb\u30c9\u306e\u30b9\u30ec\u30c3\u30c9\u6570: low\u3001medium\u3001\u307e\u305f\u306f max\u3002\u30b3\u30f3\u30d1\u30a4\u30eb\u4e2d\u306b\u30af\u30e9\u30c3\u30b7\u30e5\u3059\u308b\u5834\u5408\uff08amdxc64\uff09\u3084\u3001CPU \u3068 RAM \u306b\u4f59\u88d5\u304c\u306a\u3044\u5834\u5408\u306f\u5c11\u306a\u3044\u307b\u3046\u304c\u6709\u52b9\u3067\u3059\u3002
sw.JAXE_LOAD_RESET|0 \u306f\u8aad\u307f\u8fbc\u307f\u5f8c\u306e\u81ea\u52d5\u30d5\u30ec\u30fc\u30e0\u30ea\u30bb\u30c3\u30c8\u3092\u30aa\u30d5\u306b\u3057\u307e\u3059\uff08\u30e9\u30f3\u30c1\u30e3\u30fc\u306f VRAM 12 GB \u672a\u6e80\u306e\u30ab\u30fc\u30c9\u3067\u30aa\u30f3\u306b\u3057\u307e\u3059\uff09\u3002
sw.JAXE_HEAP_FIRST_LANE|AMD \u30af\u30e9\u30c3\u30b7\u30e5\u4fee\u6b63 \u305d\u306e1: \u30c7\u30a3\u30b9\u30af\u30ea\u30d7\u30bf\u30d2\u30fc\u30d7\u306e\u30a4\u30f3\u30c7\u30c3\u30af\u30b9\u3092\u30a6\u30a7\u30fc\u30d6\u3054\u3068\u306b1\u3064\u306e\u5024\u3068\u3057\u3066\u8aad\u307f\u307e\u3059\u30020 \u3067\u5f37\u5236\u30aa\u30d5\u3002
sw.JAXE_MESH_COUNTS|AMD \u30af\u30e9\u30c3\u30b7\u30e5\u4fee\u6b63 \u305d\u306e2: \u30e1\u30c3\u30b7\u30e5\u30d7\u30ed\u30b0\u30e9\u30e0\u304c\u5b9f\u969b\u306b\u66f8\u304d\u8fbc\u3080\u6570\u3092\u5ba3\u8a00\u3057\u307e\u3059\u3002
sw.JAXE_OWNED_SLAB|GPU \u5c02\u6709\u306e\u30b3\u30d4\u30fc\u3092\u5171\u6709\u30d2\u30fc\u30d7\u306b\u7f6e\u304b\u306a\u3044\u3088\u3046\u306b\u3057\u3001AMD RX 7000 (RDNA 3) \u30ab\u30fc\u30c9\u3067\u30ef\u30fc\u30eb\u30c9\u8aad\u307f\u8fbc\u307f\u4e2d\u306bGPU\u304c\u30cf\u30f3\u30b0\u3059\u308b\u306e\u3092\u9632\u304e\u307e\u3059\u3002
sw.JAXE_D3D12_DRED|\u30af\u30e9\u30c3\u30b7\u30e5\u30c7\u30fc\u30bf: GPU \u30af\u30e9\u30c3\u30b7\u30e5\u306e\u8a73\u7d30\u3092\u8a18\u9332\u3057\u307e\u3059\u3002\u30d5\u30ec\u30fc\u30e0\u30ec\u30fc\u30c8\u304c\u4e0b\u304c\u308a\u307e\u3059\uff08\u4ed6\u74b0\u5883\u3067\u7d04 13% \u3092\u8a08\u6e2c\uff09\u3002\u30af\u30e9\u30c3\u30b7\u30e5\u3092\u6355\u6349\u3057\u305f\u3044\u3068\u304d\u3060\u3051\u4f7f\u3063\u3066\u304f\u3060\u3055\u3044\u3002
sw.JAXE_PERF_OVERLAY|\u8d77\u52d5\u6642\u306b F9 \u30d1\u30d5\u30a9\u30fc\u30de\u30f3\u30b9\u30d1\u30cd\u30eb\u3092\u30aa\u30f3\u306b\u3057\u307e\u3059\u3002
sw.JAXE_NO_MODS|1 \u306f mods \u30d5\u30a9\u30eb\u30c0\u306e Mod \u3092\u4f55\u3082\u8aad\u307f\u8fbc\u307f\u307e\u305b\u3093\u3002
sw.JAXE_OWNED_ADDONS|0 = \u30b9\u30bf\u30f3\u30c0\u30fc\u30c9\u7248: \u30a2\u30eb\u30c6\u30a3\u30e1\u30c3\u30c8\u30a2\u30c3\u30d7\u30b0\u30ec\u30fc\u30c9\u3068\u8ffd\u52a0\u30d1\u30c3\u30af\u306e\u30b3\u30f3\u30c6\u30f3\u30c4\u306a\u3057\u3002
sw.JAXE_COOP|2\u4eba\u5354\u529b\uff08\u5b9f\u9a13\u7684\uff09\u304c\u8aad\u307f\u8fbc\u307e\u308c\u3066\u5f85\u6a5f\u4e2d\u3067\u3059\u3002F6 \u3067\u30db\u30b9\u30c8\u307e\u305f\u306f\u53c2\u52a0\u3057\u3001LAN \u307e\u305f\u306f VPN \u306b\u5bfe\u5fdc\u3057\u307e\u3059\u3002
sw.JAXE_VIGNETTE|\u30b2\u30fc\u30e0\u306e\u753b\u9762\u56db\u9685\u3092\u6697\u304f\u3059\u308b\u52b9\u679c\u3092\u5fa9\u6d3b\u3055\u305b\u307e\u3059\uff08\u65e2\u5b9a\u306f\u30aa\u30d5\uff09\u3002
sw.JAXE_DOF|\u30bf\u30a4\u30c8\u30eb\u306e\u88ab\u5199\u754c\u6df1\u5ea6\u3092\u7dad\u6301\u3057\u307e\u3059\uff08\u65e2\u5b9a\u306f\u30aa\u30d5\uff09\u3002\u4e00\u90e8\u306e\u30d7\u30ed\u30b0\u30e9\u30e0\u304c\u4e00\u5ea6\u3060\u3051\u518d\u5909\u63db\u3055\u308c\u307e\u3059\u3002
sw.JAXE_THEME|\u30b2\u30fc\u30e0\u306e F9 / F10 \u30aa\u30fc\u30d0\u30fc\u30ec\u30a4\u306e\u30c0\u30fc\u30af\u306a\u898b\u305f\u76ee\uff08Red\u3001Santos\u3001Gold \u30c6\u30fc\u30de\u3067\u8a2d\u5b9a\uff09\u3002
sw.title|\u30b9\u30a4\u30c3\u30c1 - JAXE_ \u30ea\u30d5\u30a1\u30ec\u30f3\u30b9
sw.note|\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306f ';' \u3067\u533a\u5207\u3063\u305f KEY=value \u306e\u30da\u30a2\uff08JAXE_ \u306e\u540d\u524d\u306e\u307f\uff09\u3067\u3001\u4ed6\u306e\u3059\u3079\u3066\u306e\u8a2d\u5b9a\u306e\u4e0a\u306b\u6700\u5f8c\u306b\u9069\u7528\u3055\u308c\u307e\u3059\u3002\u6a19\u6e96\u5024 = \u3059\u3079\u3066\u306e\u9078\u629e\u304c\u65e2\u5b9a\u306e\u3068\u304d\u306b\u30e9\u30f3\u30c1\u30e3\u30fc\u304c\u8a2d\u5b9a\u3059\u308b\u5024\u3001\u73fe\u5728\u306e\u5024 = \u73fe\u5728\u306e\u9078\u629e\u3067\u6b21\u56de\u8d77\u52d5\u6642\u306b\u8a2d\u5b9a\u3055\u308c\u308b\u5024\uff08\u7570\u306a\u308b\u5024\u306f\u30a2\u30af\u30bb\u30f3\u30c8\u30ab\u30e9\u30fc\u3067\u8868\u793a\uff09\u3002\u884c\u3092\u9078\u3073\u3001\u5024\u3092\u7de8\u96c6\u3057\u3066\u3001\u300c\u30b9\u30a4\u30c3\u30c1\u3092\u8ffd\u52a0\u300d\u3092\u62bc\u3057\u3066\u304f\u3060\u3055\u3044\u3002
sw.colName|\u30b9\u30a4\u30c3\u30c1\u540d
sw.colStock|\u6a19\u6e96\u5024
sw.colActive|\u73fe\u5728\u306e\u5024
sw.colDesc|\u6a5f\u80fd / \u30d1\u30d5\u30a9\u30fc\u30de\u30f3\u30b9\u3078\u306e\u5f71\u97ff
sw.pick|\u4e0a\u306e\u30b9\u30a4\u30c3\u30c1\u3092\u9078\u3076\u3068\u3001\u305d\u306e\u6a5f\u80fd\u304c\u8868\u793a\u3055\u308c\u307e\u3059\u3002
sw.value|\u5024
sw.insert|\u30b9\u30a4\u30c3\u30c1\u3092\u8ffd\u52a0
sw.status|\u884c\u3092\u30c0\u30d6\u30eb\u30af\u30ea\u30c3\u30af\u3059\u308b\u304b\u300c\u30b9\u30a4\u30c3\u30c1\u3092\u8ffd\u52a0\u300d\u3092\u62bc\u3059\u3068\u3001\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306b\u8ffd\u52a0\u3055\u308c\u307e\u3059\u3002
sw.pickFirst|\u5148\u306b\u30ea\u30b9\u30c8\u304b\u3089\u30b9\u30a4\u30c3\u30c1\u3092\u9078\u3093\u3067\u304f\u3060\u3055\u3044\u3002
sw.semi|\u5024\u306b\u30bb\u30df\u30b3\u30ed\u30f3\u306f\u4f7f\u3048\u307e\u305b\u3093\u3002
sw.added|{0}={1} \u3092\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306b\u8ffd\u52a0\u3057\u307e\u3057\u305f\u3002
sw.vramUnknown|VRAM \u4e0d\u660e
sw.genUnknown|\u4e16\u4ee3\u4e0d\u660e
sw.hwYes|\u30a2\u30af\u30bb\u30f3\u30c8\u30ab\u30e9\u30fc\u306e\u30b9\u30a4\u30c3\u30c1\u306f\u304a\u4f7f\u3044\u306e\u30cf\u30fc\u30c9\u30a6\u30a7\u30a2\u306b\u9069\u7528\u3055\u308c\u307e\u3059: {0} ({1}, {2})\u3002
sw.hwNo|\u304a\u4f7f\u3044\u306e\u30cf\u30fc\u30c9\u30a6\u30a7\u30a2\u306b\u9069\u7528\u3055\u308c\u308b GPU \u5c02\u7528\u30b9\u30a4\u30c3\u30c1\u306f\u3042\u308a\u307e\u305b\u3093: {0} ({1}, {2})\u3002
ctl.note|\u30b3\u30f3\u30c8\u30ed\u30fc\u30e9\u30fc\u30ec\u30a4\u30a2\u30a6\u30c8 1/3 \u5411\u3051\u306e\u65e2\u5b9a\u914d\u7f6e (v2026.12.09.2) \u3067\u3059\u3002\u30b2\u30fc\u30e0\u5185\u306e F10 -> Controls \u3067\u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u306b\u30ad\u30fc\u5272\u308a\u5f53\u3066\u3092\u5909\u66f4\u3059\u308b\u304b\uff08F10 -> Controls -> Reset \u3067\u521d\u671f\u5024\u306b\u623b\u3059\uff09\u3001bin\\bindings.ini \u3092\u76f4\u63a5\u7de8\u96c6\u3057\u3066\u304f\u3060\u3055\u3044\uff08\u30ad\u30fc\u306f\u30ab\u30f3\u30de\u533a\u5207\u308a\uff09\u3002
ctl.noBindings|bindings.ini \u306f\u307e\u3060\u4f5c\u6210\u3055\u308c\u3066\u3044\u307e\u305b\u3093\u3002\u30b2\u30fc\u30e0\u5185\u3067\u30ad\u30fc\u3092\u5909\u66f4\u3059\u308b\u304b (F10 > Controls)\u3001\u3053\u306e\u30d0\u30fc\u30b8\u30e7\u30f3\u3067\u30b2\u30fc\u30e0\u3092\u521d\u3081\u3066\u8d77\u52d5\u3059\u308b\u3068\u3001bin \u30d5\u30a9\u30eb\u30c0\u306b\u4f5c\u6210\u3055\u308c\u307e\u3059\u3002
g.On foot|\u5f92\u6b69
g.In a vehicle|\u4e57\u308a\u7269\u306b\u4e57\u3063\u3066\u3044\u308b\u3068\u304d
g.Everywhere|\u5171\u901a
g.jaxe keys|jaxe \u30ad\u30fc
g.Launcher hotkeys|\u30e9\u30f3\u30c1\u30e3\u30fc\u306e\u30db\u30c3\u30c8\u30ad\u30fc
g.W A S D / Mouse|W A S D / \u30de\u30a6\u30b9
g.Left / Right Mouse|\u30de\u30a6\u30b9\u5de6 / \u53f3\u30dc\u30bf\u30f3
g.Tab (hold)|Tab\uff08\u9577\u62bc\u3057\uff09
g.C / Middle Mouse|C / \u30de\u30a6\u30b9\u4e2d\u30dc\u30bf\u30f3
g.Caps Lock / Mouse 4|Caps Lock / \u30de\u30a6\u30b9 4
g.Aircraft|\u822a\u7a7a\u6a5f
g.Alt (hold)|Alt\uff08\u9577\u62bc\u3057\uff09
g.Move / Look|\u79fb\u52d5 / \u8996\u70b9
g.Shoot / Aim|\u5c04\u6483 / \u30a8\u30a4\u30e0
g.Sprint|\u30c0\u30c3\u30b7\u30e5
g.Jump / Climb|\u30b8\u30e3\u30f3\u30d7 / \u3088\u3058\u767b\u308a
g.Crouch / Stealth|\u3057\u3083\u304c\u3080 / \u30b9\u30c6\u30eb\u30b9
g.Reload / Melee|\u30ea\u30ed\u30fc\u30c9 / \u8fd1\u63a5\u653b\u6483
g.Cover|\u30ab\u30d0\u30fc
g.Interact / Talk|\u8abf\u3079\u308b / \u8a71\u3059
g.Enter vehicle|\u4e57\u8eca
g.Weapon wheel|\u30a6\u30a7\u30dd\u30f3\u30db\u30a4\u30fc\u30eb
g.Look behind|\u5f8c\u308d\u3092\u898b\u308b
g.Focus / Special (LS + RS)|\u30d5\u30a9\u30fc\u30ab\u30b9 / \u30b9\u30da\u30b7\u30e3\u30eb (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|\u30ab\u30e1\u30e9: \u8fd1 -> \u9060 -> \u4e00\u4eba\u79f0 -> \u8fd1
g.Gas / Brake-Reverse / Steer|\u30a2\u30af\u30bb\u30eb / \u30d6\u30ec\u30fc\u30ad\u30fb\u5f8c\u9000 / \u30cf\u30f3\u30c9\u30eb
g.Handbrake|\u30cf\u30f3\u30c9\u30d6\u30ec\u30fc\u30ad
g.Leave vehicle|\u964d\u8eca
g.Horn|\u30af\u30e9\u30af\u30b7\u30e7\u30f3
g.Radio (Left Arrow or 3 too)|\u30e9\u30b8\u30aa (Left Arrow \u307e\u305f\u306f 3 \u3067\u3082\u53ef)
g.Vehicle weapons (bumpers)|\u8eca\u8f09\u6b66\u5668\uff08\u30d0\u30f3\u30d1\u30fc\uff09
g.Lean forward / back|\u524d / \u5f8c\u308d\u306b\u50be\u3051\u308b
g.B button (vehicle action)|B \u30dc\u30bf\u30f3\uff08\u4e57\u308a\u7269\u306e\u30a2\u30af\u30b7\u30e7\u30f3\uff09
g.W A S D stick, Shift throttle, Ctrl brake|W A S D \u30b9\u30c6\u30a3\u30c3\u30af\u3001Shift \u30b9\u30ed\u30c3\u30c8\u30eb\u3001Ctrl \u30d6\u30ec\u30fc\u30ad
g.Pause menu / Map|\u30dd\u30fc\u30ba\u30e1\u30cb\u30e5\u30fc / \u30de\u30c3\u30d7
g.Phone|\u30b9\u30de\u30fc\u30c8\u30d5\u30a9\u30f3
g.D-pad down|\u5341\u5b57\u30ad\u30fc\u4e0b
g.D-pad right|\u5341\u5b57\u30ad\u30fc\u53f3
g.Accept / Back|\u6c7a\u5b9a / \u623b\u308b
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|\u30de\u30a6\u30b9\u304c\u53f3\u30b9\u30c6\u30a3\u30c3\u30af\u306e\u4ee3\u308f\u308a\u306b\u306a\u308a\u307e\u3059\uff08\u30d4\u30c3\u30ad\u30f3\u30b0\u3001\u8eca\u306e\u5f37\u596a\u3001\u91e3\u308a\uff09
g.Right stick by keys|\u30ad\u30fc\u3067\u53f3\u30b9\u30c6\u30a3\u30c3\u30af\u64cd\u4f5c
g.In-game settings and key rebinding|\u30b2\u30fc\u30e0\u5185\u8a2d\u5b9a\u3068\u30ad\u30fc\u5272\u308a\u5f53\u3066\u5909\u66f4
g.Performance panel (Full -> FPS only -> Off)|\u30d1\u30d5\u30a9\u30fc\u30de\u30f3\u30b9\u30d1\u30cd\u30eb\uff08\u30d5\u30eb -> FPS\u306e\u307f -> \u30aa\u30d5\uff09
g.Copy the current frame (panel included) to the clipboard|\u73fe\u5728\u306e\u753b\u9762\uff08\u30d1\u30cd\u30eb\u8fbc\u307f\uff09\u3092\u30af\u30ea\u30c3\u30d7\u30dc\u30fc\u30c9\u306b\u30b3\u30d4\u30fc
g.First-person toggle (also the mod menu when enabled)|\u4e00\u4eba\u79f0\u5207\u308a\u66ff\u3048\uff08\u6709\u52b9\u6642\u306f Mod\u30e1\u30cb\u30e5\u30fc\u3082\u517c\u306d\u308b\uff09
g.Mouse capture toggle|\u30de\u30a6\u30b9\u30ad\u30e3\u30d7\u30c1\u30e3\u306e\u5207\u308a\u66ff\u3048
g.Co-op menu (when enabled)|\u5354\u529b\u30e1\u30cb\u30e5\u30fc\uff08\u6709\u52b9\u6642\uff09
g.Fullscreen / Window|\u30d5\u30eb\u30b9\u30af\u30ea\u30fc\u30f3 / \u30a6\u30a3\u30f3\u30c9\u30a6
g.Switch tabs|\u30bf\u30d6\u5207\u308a\u66ff\u3048
g.Cycle tabs|\u30bf\u30d6\u3092\u9806\u306b\u5207\u308a\u66ff\u3048
g.Launch (PLAY - F5)|\u8d77\u52d5\uff08\u30d7\u30ec\u30a4 - F5\uff09
g.Clear search / Close|\u691c\u7d22\u3092\u30af\u30ea\u30a2 / \u9589\u3058\u308b
log.mods|\u30ab\u30b9\u30bf\u30e0\u30e9\u30f3\u30c1\u30e3\u30fc\u7248\uff08\u7d14\u6b63 JAXE \u3068\u306e\u9055\u3044\uff09\n------------------------------------------------------------\n\n1. \u30c6\u30fc\u30de\u3068\u8272\n   - \u30b7\u30b9\u30c6\u30e0 > \u30c6\u30fc\u30de\u30677\u3064\u306e\u30c6\u30fc\u30de\u3092\u9078\u3079\u307e\u3059: Purple\uff08\u30b5\u30f3\u30bb\u30c3\u30c8\u306e\u30b4\u30fc\u30eb\u30c9\u30aa\u30ec\u30f3\u30b8\u306e\u30a2\u30af\u30bb\u30f3\u30c8\u3068\u3001\u53f3\u4e0b\u306e\u30e4\u30b7\u306e\u6728\u306e\u30b7\u30eb\u30a8\u30c3\u30c8\uff09\u3001Red\uff08\u30af\u30ea\u30e0\u30be\u30f3\u306b\u3055\u308a\u3052\u306a\u3044\u30ab\u30fc\u30dc\u30f3\u67c4\uff09\u3001Midnight\uff08\u30b9\u30ec\u30fc\u30c8\u30cd\u30a4\u30d3\u30fc\u3068\u30a8\u30ec\u30af\u30c8\u30ea\u30c3\u30af\u30b7\u30a2\u30f3\u3001\u5fae\u7d30\u306a\u30c9\u30c3\u30c8\u30b0\u30ea\u30c3\u30c9\uff09\u3001Santos\uff08\u30b0\u30e9\u30d5\u30a1\u30a4\u30c8\u3068\u30a8\u30e1\u30e9\u30eb\u30c9\u30b0\u30ea\u30fc\u30f3\u3001\u4e21\u5074\u306b\u30ed\u30b9\u30b5\u30f3\u30c8\u30b9\u306e\u30b9\u30ab\u30a4\u30e9\u30a4\u30f3\u306e\u30b7\u30eb\u30a8\u30c3\u30c8\uff09\u3001Gold\uff08\u30aa\u30d6\u30b7\u30c7\u30a3\u30a2\u30f3\u3068\u30e9\u30b0\u30b8\u30e5\u30a2\u30ea\u30fc\u30b4\u30fc\u30eb\u30c9\u3001\u30bf\u30a4\u30eb\u72b6\u306e\u30a6\u30a9\u30fc\u30bf\u30fc\u30de\u30fc\u30af\u67c4\uff09\u3001Synth\uff08\u30a2\u30a6\u30c8\u30e9\u30f3\u306e\u30d7\u30e9\u30e0\u3068\u30cd\u30aa\u30f3\u30ed\u30fc\u30ba\u30de\u30bc\u30f3\u30bf\u3001\u30ec\u30c8\u30ed\u306a\u30b0\u30ea\u30c3\u30c9\u7dda\uff09\u3001Slate\uff08\u3059\u3063\u304d\u308a\u3057\u305f\u30cb\u30e5\u30fc\u30c8\u30e9\u30eb\u306a\u30b9\u30bf\u30b8\u30aa\u30b0\u30ec\u30fc\u3068\u30af\u30fc\u30eb\u30b7\u30eb\u30d0\u30fc\u306e\u30a2\u30af\u30bb\u30f3\u30c8\uff09\u3002\n   - \u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u306e\u5373\u6642\u5207\u308a\u66ff\u3048\u3067\u3001\u30a6\u30a3\u30f3\u30c9\u30a6\u5168\u4f53\u3001\u30b9\u30e9\u30a4\u30c0\u30fc\u3001\u30ab\u30fc\u30c9\u3001\u80cc\u666f\u3001\u4e0a\u90e8\u306e\u30a2\u30af\u30bb\u30f3\u30c8\u30d0\u30fc\u3001Windows 11 \u306e\u30bf\u30a4\u30c8\u30eb\u30d0\u30fc\u304c\u3001\u518d\u8d77\u52d5\u306a\u3057\u30671\u30d5\u30ec\u30fc\u30e0\u306e\u3046\u3061\u306b\u518d\u63cf\u753b\u3055\u308c\u307e\u3059\u3002\n   - Red\u3001Santos\u3001Gold \u306f\u30b2\u30fc\u30e0\u5185\u306e F9/F10 \u30aa\u30fc\u30d0\u30fc\u30ec\u30a4\u3092\u30c0\u30fc\u30af\u30e2\u30fc\u30c9\u306b\u63c3\u3048\uff08JAXE_THEME=red\uff09\u3001\u3059\u3079\u3066\u306e\u30c6\u30fc\u30de\u304c JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB) \u3092\u51fa\u529b\u3057\u307e\u3059\u3002\n   - \u30b7\u30b9\u30c6\u30e0\u306eUI\u30b9\u30b1\u30fc\u30eb: \u81ea\u52d5\u307e\u305f\u306f75%-150%\u3067\u30011080p\u30011440p\u30014K\u753b\u9762\u306b\u5408\u308f\u305b\u3066\u30d5\u30a9\u30f3\u30c8\u3001\u884c\u306e\u9ad8\u3055\u3001\u30b5\u30a4\u30c9\u30d0\u30fc\u3001\u30ab\u30fc\u30c9\u3001\u30dc\u30bf\u30f3\u3092\u62e1\u5927\u7e2e\u5c0f\u3057\u307e\u3059\u3002\u4efb\u610f\u306e\u30d8\u30eb\u30d7\u30d0\u30fc\u81ea\u52d5\u975e\u8868\u793a\uff08\u65e2\u5b9a\u306f\u30aa\u30d5\uff09\u306f\u3001\u30dd\u30a4\u30f3\u30bf\u30fc\u304c\u8a2d\u5b9a\u306e\u4e0a\u306b\u3042\u308b\u3068\u304d\u3060\u3051\u4e0b\u90e8\u306e\u30d8\u30eb\u30d7\u30d0\u30fc\u3092\u8868\u793a\u3057\u307e\u3059\u3002\n   - \u6700\u9ad8\u753b\u8cea\u306e\u76ee\u5370: \u30d7\u30ec\u30a4\u30bf\u30d6\u306e \u2605 Ultra - Maxed PC \u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u30ab\u30fc\u30c9\u3068\u3001\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u304a\u3088\u3073\u8a73\u7d30\u306e\u6700\u9ad8\u753b\u8cea\u30aa\u30d7\u30b7\u30e7\u30f3\u306b\u4ed8\u304f \u2605 \u30de\u30fc\u30af\u3002\n   - \u30c6\u30fc\u30de\u306e\u30a2\u30af\u30bb\u30f3\u30c8\u8272\u306e jaxe+ \u30bf\u30a4\u30c8\u30eb\u3068\u30b5\u30a4\u30c9\u30d0\u30fc\u30ed\u30b4\u3001\u3059\u3079\u3066\u306e\u30da\u30fc\u30b8\u3067\u30c6\u30fc\u30de\u306b\u8ffd\u5f93\u3059\u308b\u30ab\u30b9\u30bf\u30e0\u30c0\u30fc\u30af\u30b9\u30af\u30ed\u30fc\u30eb\u30d0\u30fc\u3002\n   - GPU\u5bfe\u5fdc\u306e\u30b9\u30a4\u30c3\u30c1: \u30b9\u30a4\u30c3\u30c1\u30ac\u30a4\u30c9\u304c\u3001\u691c\u51fa\u3055\u308c\u305fGPU\u306b\u91cd\u8981\u306a JAXE_ \u30b9\u30a4\u30c3\u30c1\u3092\u5f37\u8abf\u8868\u793a\u3057\u307e\u3059\u3002\n   - \u30c4\u30fc\u30eb\u306e\u300c\u8d77\u52d5\u60c5\u5831\u3092\u30b3\u30d4\u30fc\u300d\u306f\u3001\u691c\u51fa\u3055\u308c\u305fGPU/VRAM\u3001\u6709\u52b9\u306a\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u3001\u89e3\u50cf\u5ea6\u3001\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u3001JAXE_ \u30b9\u30a4\u30c3\u30c1\u3092\u30c8\u30e9\u30d6\u30eb\u30b7\u30e5\u30fc\u30c6\u30a3\u30f3\u30b0\u7528\u306b\u30af\u30ea\u30c3\u30d7\u30dc\u30fc\u30c9\u3078\u30b3\u30d4\u30fc\u3057\u307e\u3059\u3002\n   - \u30b7\u30b9\u30c6\u30e0 > \u8a00\u8a9e\u3067\u306f Espa\u00f1ol (Spanish) \u306e\u3088\u3046\u306a\u30d0\u30a4\u30ea\u30f3\u30ac\u30eb\u540d\u3067 11 \u8a00\u8a9e\u3092\u8868\u793a: English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e\u3002\u9078\u629e\u3059\u308b\u3068\u30e9\u30f3\u30c1\u30e3\u30fc\u5168\u4f53\u304c\u5373\u5ea7\u306b\u5207\u308a\u66ff\u308f\u308a\u3001\u518d\u8d77\u52d5\u306f\u4e0d\u8981\u3067\u3059\u3002\n\n2. \u30ec\u30b9\u30dd\u30f3\u30b7\u30d6\u30ec\u30a4\u30a2\u30a6\u30c8\u3001\u30b9\u30b1\u30fc\u30ea\u30f3\u30b0\u3001\u30a6\u30a3\u30f3\u30c9\u30a6\u72b6\u614b\u306e\u8a18\u61b6\n   - \u30da\u30fc\u30b8\u306f\u6700\u5927\u5e45 1000 px \u307e\u3067\u6a2a\u65b9\u5411\u306b\u4e2d\u592e\u63c3\u3048\u3055\u308c\u307e\u3059\u3002\u30a6\u30a3\u30f3\u30c9\u30a6\u304c\u5927\u304d\u304f\u306a\u308b\u3068\u3001\u30d5\u30a9\u30f3\u30c8\u306f\u6700\u5927 1.20 \u500d\u307e\u3067\u62e1\u5927\u3057\u3001\u30b3\u30f3\u30c8\u30ed\u30fc\u30eb\u306f 420 px \u304b\u3089 540 px \u306b\u5e83\u304c\u308a\u307e\u3059\u3002\n   - \u30a6\u30a3\u30f3\u30c9\u30a6\u3092\u6700\u5927\u5316\u3059\u308b\u3068\u3001\u7e26\u65b9\u5411\u306e\u4f59\u88d5\u3092\u78ba\u4fdd\u3059\u308b\u305f\u3081\u4e0b\u90e8\u30d0\u30fc\uff0892 -> 62 px\uff09\u3068\u30d7\u30ec\u30a4 - F5 \u30dc\u30bf\u30f3\uff0856 -> 40 px\uff09\u304c\u5f90\u3005\u306b\u7d30\u304f\u306a\u308a\u3001\u30d8\u30eb\u30d7\u30d1\u30cd\u30eb\u306f\u52d5\u7684\u306b\u4f38\u3073\u3066\uff08\u6700\u5927 260 px\uff09\u9577\u3044\u8aac\u660e\u3082\u5207\u308c\u307e\u305b\u3093\u3002\n   - \u30c0\u30d6\u30eb\u30d0\u30c3\u30d5\u30a1\u306e\u30a6\u30a3\u30f3\u30c9\u30a6\u3068 ResizeEnd \u3067\u306e\u30ec\u30a4\u30a2\u30a6\u30c8\u66f4\u65b0\u3067\u30c9\u30e9\u30c3\u30b0\u304c\u6ed1\u3089\u304b\u306b\u306a\u308a\u3001winpos.json \u306b\u30a6\u30a3\u30f3\u30c9\u30a6\u306e\u30b5\u30a4\u30ba\u3001\u4f4d\u7f6e\u3001\u6700\u5927\u5316\u72b6\u614b\u3092\u4fdd\u5b58\u3057\u307e\u3059\u3002\n\n3. \u30bf\u30d6\u6a2a\u65ad\u306e\u30b0\u30ed\u30fc\u30d0\u30eb\u691c\u7d22\n   - \u30b5\u30a4\u30c9\u30d0\u30fc\u306e\u691c\u7d22\u30dc\u30c3\u30af\u30b9 (Ctrl+F) \u306f\u30aa\u30fc\u30c8\u30b3\u30f3\u30d7\u30ea\u30fc\u30c8\u3067\u8a2d\u5b9a\u540d\u3092\u63d0\u6848\u3057\u3001\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u3001\u8a73\u7d30\u3001\u30b7\u30b9\u30c6\u30e0\u3092\u307e\u3068\u3081\u3066\u691c\u7d22\u3057\u3066\u3001[\u30b0\u30e9\u30d5\u30a3\u30c3\u30af]\u3001[\u8a73\u7d30]\u3001[\u30b7\u30b9\u30c6\u30e0] \u306e\u30bf\u30b0\u3068\u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u306e\u30b3\u30f3\u30c8\u30ed\u30fc\u30eb\u4ed8\u304d\u3067\u7d71\u5408\u691c\u7d22\u7d50\u679c\u753b\u9762\u306b\u8868\u793a\u3057\u307e\u3059\u3002\n   - \u691c\u7d22\u30dc\u30c3\u30af\u30b9\u3092\u7a7a\u306b\u3059\u308b\u3001x \u3092\u30af\u30ea\u30c3\u30af\u3059\u308b\u3001\u307e\u305f\u306f Esc \u3092\u62bc\u3059\u3068\u691c\u7d22\u3092\u7d42\u4e86\u3057\u3001\u5143\u306e\u30bf\u30d6\u306b\u623b\u308a\u307e\u3059\u3002\n\n4. \u30ab\u30b9\u30bf\u30e0\u30b9\u30e9\u30a4\u30c0\u30fc\u3068\u5fa9\u6d3b\u3057\u305f\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u500d\u7387\n   - \u8a73\u7d30\u30bf\u30d6\u306e\u30b7\u30e3\u30fc\u30d7\u30cb\u30f3\u30b0\uff080% \u30aa\u30d5\u301c100%\u300110% \u523b\u307f\uff09\u3068\u9732\u51fa\uff08-1.00\u301c+1.00 EV\u30010.25 \u523b\u307f\uff09\u306b\u3001\u30c6\u30fc\u30de\u306b\u5408\u308f\u305b\u305f\u30ab\u30b9\u30bf\u30e0\u30b9\u30e9\u30a4\u30c0\u30fc\u3092\u7528\u610f\u3057\u3001\u305d\u308c\u305e\u308c\u306b Profile \u5207\u308a\u66ff\u3048\u30dc\u30bf\u30f3\u304c\u4ed8\u304d\u307e\u3059\u3002\n   - \u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30eb\u54c1\u8cea\u3068\u8d77\u52d5\u6642\u306e\u30b9\u30b1\u30fc\u30ea\u30f3\u30b0\u306b Ultra Quality (0.77x) \u3068 Ultra Performance (0.33x) \u3092\u5fa9\u6d3b\u3055\u305b\u3001FSR/\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u306e\u500d\u7387\u30d2\u30f3\u30c8\u3082\u62e1\u5145\u3057\u307e\u3057\u305f\u3002\n\n5. \u5909\u66f4\u3057\u305f\u8a2d\u5b9a\u306e\u8ffd\u8de1\u3068\u30bf\u30d6\u3054\u3068\u306e\u30ea\u30bb\u30c3\u30c8\n   - \u5909\u66f4\u3057\u305f\u8a2d\u5b9a\u306b\u306f\u30a2\u30af\u30bb\u30f3\u30c8\u30ab\u30e9\u30fc\u306e\u30c9\u30c3\u30c8\u3068\u8272\u4ed8\u304d\u306e\u30e9\u30d9\u30eb\u304c\u8868\u793a\u3055\u308c\u3001\u30b0\u30e9\u30d5\u30a3\u30c3\u30af\u3001\u8a73\u7d30\u3001\u30b7\u30b9\u30c6\u30e0\u306e\u5404\u30bf\u30d6\u306b\u306f\u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u306e\u5909\u66f4\u6570\u304c\u3001\u8d77\u52d5\u30d0\u30fc\u306b\u306f [n \u4ef6\u306e\u30ab\u30b9\u30bf\u30e0\u8a2d\u5b9a] \u30d0\u30c3\u30b8\u304c\u8868\u793a\u3055\u308c\u307e\u3059\u3002\n   - \u53f3\u4e0a\u306e\u30bf\u30d6\u3092\u30ea\u30bb\u30c3\u30c8\u30dc\u30bf\u30f3\u306f\u3001\u78ba\u8a8d\u5f8c\u306b\u305d\u306e\u30bf\u30d6\u306e\u8a2d\u5b9a\u3060\u3051\u3092\u521d\u671f\u5024\u306b\u623b\u3057\u307e\u3059\u3002\n\n6. \u30d7\u30ec\u30a4\u30bf\u30d6\u306e\u5f37\u5316\u3001\u30ab\u30b9\u30bf\u30e0\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u30b9\u30ed\u30c3\u30c8\u3001\u81ea\u52d5\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\n   - \u2605 Ultra - \u30d5\u30eb\u30b9\u30da\u30c3\u30afPC\u3001\u30cf\u30a4\u30a8\u30f3\u30c9 - Series X\u3001\u30ed\u30fc\u30a8\u30f3\u30c9 - Series S \u306e\u30d7\u30ea\u30bb\u30c3\u30c8\u30ab\u30fc\u30c9\u3092\u62e1\u5f35\u3057\u3001\u30cf\u30fc\u30c9\u30a6\u30a7\u30a2\u30ab\u30fc\u30c9\u306b\u30ea\u30a2\u30eb\u30bf\u30a4\u30e0\u306e\u30b7\u30a7\u30fc\u30c0\u30fc\u30ad\u30e3\u30c3\u30b7\u30e5\u30b5\u30a4\u30ba (GB) \u3068\u6709\u52b9\u306a Mod \u6570\u3092\u8868\u793a\u3001\u30b2\u30fc\u30e0\u30d5\u30a9\u30eb\u30c0\u3068\u30bb\u30fc\u30d6/\u30c7\u30fc\u30bf\u3092\u958b\u304f\u30af\u30a4\u30c3\u30af\u30dc\u30bf\u30f3\u3082\u8ffd\u52a0\u3057\u307e\u3057\u305f\u3002\n   - \u6c38\u7d9a\u7684\u306a\u30ab\u30b9\u30bf\u30e0\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u30b9\u30ed\u30c3\u30c8\u30922\u3064\uff08\u30b9\u30ed\u30c3\u30c8 1 \u3068\u30b9\u30ed\u30c3\u30c8 2\u3002profiles.json \u306b\u4fdd\u5b58\uff09\u7528\u610f\u3057\u3001\u30ef\u30f3\u30af\u30ea\u30c3\u30af\u3067\u5168\u8a2d\u5b9a\u3092\u5207\u308a\u66ff\u3048\u3089\u308c\u307e\u3059\u3002\n   - \u8d77\u52d5\u306e\u305f\u3073\u306b\u3001\u30bb\u30fc\u30d6\u3092\u81ea\u52d5\u3067\u30ed\u30fc\u30ea\u30f3\u30b0\u30d0\u30c3\u30af\u30a2\u30c3\u30d7\u3057\u307e\u3059\uff08data\\<title id>\\auto-backups\\\u3001\u6700\u65b03\u4ef6\u3092\u4fdd\u6301\uff09\u3002\n\n7. \u30ad\u30fc\u30dc\u30fc\u30c9\u30b7\u30e7\u30fc\u30c8\u30ab\u30c3\u30c8\u3001? \u64cd\u4f5c\u3001\u30b9\u30a4\u30c3\u30c1\u30ea\u30d5\u30a1\u30ec\u30f3\u30b9\n   - \u30d7\u30ec\u30a4 - F5 \u306e\u8d77\u52d5\u30dc\u30bf\u30f3\u30011-6\uff08\u307e\u305f\u306f\u30c6\u30f3\u30ad\u30fc\u306e 1-6\uff09\u3067\u30bf\u30d6\u79fb\u52d5\u3001Ctrl+Tab \u3067\u30bf\u30d6\u5207\u308a\u66ff\u3048\u3001F5 \u307e\u305f\u306f Ctrl+Enter \u3067\u8d77\u52d5\u3001Esc \u3067\u30c6\u30ad\u30b9\u30c8\u30dc\u30c3\u30af\u30b9\u3092\u629c\u3051\u308b\u30fb\u691c\u7d22\u3092\u30af\u30ea\u30a2\u3002\n   - \u30b7\u30b9\u30c6\u30e0\u306e ? \u64cd\u4f5c \u30dc\u30bf\u30f3\u3067\u3001\u30c6\u30fc\u30de\u306b\u5408\u308f\u305b\u305f v2026.12.09.2 \u306e\u30ad\u30fc\u30dc\u30fc\u30c9\u3001\u30de\u30a6\u30b9\u3001jaxe \u30ad\u30fc\u3001\u30e9\u30f3\u30c1\u30e3\u30fc\u30db\u30c3\u30c8\u30ad\u30fc\u306e\u30ac\u30a4\u30c9\u304c\u958b\u304d\u3001bindings.ini \u3092\u30ef\u30f3\u30af\u30ea\u30c3\u30af\u3067\u958b\u304f\u30dc\u30bf\u30f3\u3082\u4ed8\u3044\u3066\u3044\u307e\u3059\u3002\n   - \u30b7\u30b9\u30c6\u30e0\u306e\u6b6f\u8eca\u306e\u30b9\u30a4\u30c3\u30c1\u30dc\u30bf\u30f3\u306f\u3001\u30e9\u30f3\u30c1\u30e3\u30fc\u304c\u628a\u63e1\u3057\u3066\u3044\u308b\u3059\u3079\u3066\u306e JAXE_ \u30b9\u30a4\u30c3\u30c1\u3092\u3001\u6a19\u6e96\u5024\u3001\u6b21\u56de\u8d77\u52d5\u6642\u306e\u5024\u3001\u6a5f\u80fd\u3068\u3068\u3082\u306b\u4e00\u89a7\u8868\u793a\u3057\u307e\u3059\u3002\u30b9\u30a4\u30c3\u30c1\u3092\u8ffd\u52a0\u3092\u62bc\u3059\u3068\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306b\u5165\u308a\u307e\u3059\u3002\u8a73\u7d30\u30b9\u30a4\u30c3\u30c1\u306e\u5165\u529b\u6b04\u3082\u3001\u6700\u521d\u306e\u9805\u76ee\u3067\u30b9\u30a4\u30c3\u30c1\u540d\u3092\u63d0\u6848\u3057\u307e\u3059\u3002\n\n8. 2\u753b\u9762\u306e\u66f4\u65b0\u5c65\u6b74\u3068\u30c4\u30fc\u30eb\u30bf\u30d6\u306e\u4ed5\u4e0a\u3052\n   - Launcher Mods \u3068 Official Release \u306e\u30ce\u30fc\u30c8\u3092\u5207\u308a\u66ff\u3048\u3089\u308c\u307e\u3059\uff08\u30ed\u30fc\u30ab\u30eb\u3001\u307e\u305f\u306f\u30d7\u30ed\u30b8\u30a7\u30af\u30c8\u306e\u30ea\u30dd\u30b8\u30c8\u30ea\u304b\u3089\u53d6\u5f97\u3002\u30aa\u30d5\u30e9\u30a4\u30f3\u6642\u306e\u30d5\u30a9\u30fc\u30eb\u30d0\u30c3\u30af\u4ed8\u304d\uff09\u3002\n   - \u5e45\u3092 176 x 42 \u306b\u5e83\u3052\u305f\u30c4\u30fc\u30eb\u30dc\u30bf\u30f3\u3067\u3001\u9577\u3044\u30e9\u30d9\u30eb\u3082\u5207\u308c\u305a\u3001\u8d77\u52d5\u30d0\u30fc\u306b\u96a0\u308c\u306a\u3044\u3088\u3046\u4e0b\u90e8\u306e\u30b9\u30af\u30ed\u30fc\u30eb\u4f59\u767d\u3082\u5341\u5206\u306b\u78ba\u4fdd\u3057\u307e\u3057\u305f\u3002\n
tool.Copy Launch Info|\u8d77\u52d5\u60c5\u5831\u3092\u30b3\u30d4\u30fc
tooldesc.Copy Launch Info|\u691c\u51fa\u3055\u308c\u305fGPU/VRAM\u3001\u6709\u52b9\u306a\u30d7\u30ed\u30d5\u30a1\u30a4\u30eb\u3001\u89e3\u50cf\u5ea6\u3001\u30a2\u30c3\u30d7\u30b9\u30b1\u30fc\u30e9\u30fc\u3001JAXE_* \u30b9\u30a4\u30c3\u30c1\u3092\u30c8\u30e9\u30d6\u30eb\u30b7\u30e5\u30fc\u30c6\u30a3\u30f3\u30b0\u7528\u306b\u30af\u30ea\u30c3\u30d7\u30dc\u30fc\u30c9\u3078\u30b3\u30d4\u30fc\u3057\u307e\u3059\u3002
msg.launchInfoCopied|\u8d77\u52d5\u60c5\u5831\u3092\u30af\u30ea\u30c3\u30d7\u30dc\u30fc\u30c9\u306b\u30b3\u30d4\u30fc\u3057\u307e\u3057\u305f\uff01
'@
foreach ($JaP2Ln in ($JaP2Data -split "`r?`n")) { if ($JaP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangJa][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Russian and German Part 1 (core UI). Help texts, Tools, guides, switches and changelog fall back to English until Part 2.
$RuData = @'
nav.Play|\u0418\u0433\u0440\u0430\u0442\u044c
nav.Graphics|\u0413\u0440\u0430\u0444\u0438\u043a\u0430
nav.Detail|\u0414\u0435\u0442\u0430\u043b\u0438
nav.System|\u0421\u0438\u0441\u0442\u0435\u043c\u0430
nav.Tools|\u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b
nav.Changelog|\u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u044f
btn.play|\u0418\u0413\u0420\u0410\u0422\u042c - F5
btn.resetTab|\u0421\u0431\u0440\u043e\u0441\u0438\u0442\u044c \u0432\u043a\u043b\u0430\u0434\u043a\u0443
btn.controls|? \u041a\u043d\u043e\u043f\u043a\u0438
btn.switches|\u041a\u043b\u044e\u0447\u0438
footer.launchWith|\u0417\u0410\u041f\u0423\u0421\u041a \u0421
footer.tweak|\u043f\u043e\u043b\u044c\u0437. \u043d\u0430\u0441\u0442\u0440.
footer.tweaks|\u043f\u043e\u043b\u044c\u0437. \u043d\u0430\u0441\u0442\u0440.
search.placeholder|\u041f\u043e\u0438\u0441\u043a \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a...
search.title|\u0420\u0435\u0437\u0443\u043b\u044c\u0442\u0430\u0442\u044b \u043f\u043e\u0438\u0441\u043a\u0430
search.none|\u041d\u0435\u0442 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a, \u043f\u043e\u0434\u0445\u043e\u0434\u044f\u0449\u0438\u0445 \u043f\u043e\u0434 \u0437\u0430\u043f\u0440\u043e\u0441.
search.found.one|\u041d\u0430\u0439\u0434\u0435\u043d\u043e \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a: {0} (\u0413\u0440\u0430\u0444\u0438\u043a\u0430, \u0414\u0435\u0442\u0430\u043b\u0438 \u0438 \u0421\u0438\u0441\u0442\u0435\u043c\u0430). \u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u044f \u0437\u0434\u0435\u0441\u044c \u043f\u0440\u0438\u043c\u0435\u043d\u044f\u044e\u0442\u0441\u044f \u0441\u0440\u0430\u0437\u0443.
search.found.many|\u041d\u0430\u0439\u0434\u0435\u043d\u043e \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a: {0} (\u0413\u0440\u0430\u0444\u0438\u043a\u0430, \u0414\u0435\u0442\u0430\u043b\u0438 \u0438 \u0421\u0438\u0441\u0442\u0435\u043c\u0430). \u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u044f \u0437\u0434\u0435\u0441\u044c \u043f\u0440\u0438\u043c\u0435\u043d\u044f\u044e\u0442\u0441\u044f \u0441\u0440\u0430\u0437\u0443.
slot.Load|\u0417\u0430\u0433\u0440\u0443\u0437\u0438\u0442\u044c
slot.Save|\u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c
slot.word|\u0441\u043b\u043e\u0442
slot.load3|\u0417\u0430\u0433\u0440\u0443\u0437\u0438\u0442\u044c \u0441\u043b\u043e\u0442 3
slot.save3|\u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u0441\u043b\u043e\u0442 3
slot.load4|\u0417\u0430\u0433\u0440\u0443\u0437\u0438\u0442\u044c \u0441\u043b\u043e\u0442 4
slot.save4|\u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u0441\u043b\u043e\u0442 4
play.gameFolder|\u041f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b
play.browse|\u041e\u0431\u0437\u043e\u0440...
play.openGame|\u041f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b
play.openSaves|\u0421\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f
play.profile|\u041f\u0440\u043e\u0444\u0438\u043b\u044c
play.detect|\u041f\u043e\u0434\u043e\u0431\u0440\u0430\u0442\u044c \u043b\u0443\u0447\u0448\u0438\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0434\u043b\u044f \u044d\u0442\u043e\u0433\u043e \u041f\u041a
play.tune|\u041d\u0430\u0441\u0442\u0440\u043e\u0438\u0442\u044c \u043f\u043e\u0434 \u044d\u0442\u043e\u0442 FPS (\u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442 \u0438\u0433\u0440\u0443)
play.tuneNote|\u041d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0430 \u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442 \u0431\u0435\u043d\u0447\u043c\u0430\u0440\u043a: \u0438\u0433\u0440\u0430 \u0441\u0430\u043c\u0430 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0443\u0441\u0442\u0438\u0442\u0441\u044f \u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u0440\u0430\u0437 (\u0434\u043e 25 \u043c\u0438\u043d\u0443\u0442).
play.prof.High end|\u0422\u043e\u043f-\u0443\u0440\u043e\u0432\u0435\u043d\u044c \u2014 Series X\n\u041f\u043e\u043b\u043d\u0430\u044f \u0434\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f \u0438 \u0442\u0440\u0430\u0441\u0441\u0438\u0440\u043e\u0432\u043a\u0430 \u043b\u0443\u0447\u0435\u0439, 1080p, FSR 4 Quality, 60 fps. \u041e\u0442 12 \u0413\u0411 VRAM \u0438 24 \u0413\u0411 \u041e\u0417\u0423.
play.prof.Low end|\u0411\u044e\u0434\u0436\u0435\u0442\u043d\u044b\u0439 \u2014 Series S\n1080p, FSR Performance (\u043f\u043e\u043b\u043e\u0432\u0438\u043d\u0430 \u0440\u0430\u0437\u043c\u0435\u0440\u0430), 60 fps, \u0441\u043d\u0438\u0436\u0435\u043d\u043d\u0430\u044f \u0434\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f \u043c\u0438\u0440\u0430, \u0442\u0435\u043d\u0435\u0439 \u0438 \u043f\u0430\u043c\u044f\u0442\u0438 \u0442\u0435\u043a\u0441\u0442\u0443\u0440. \u0414\u043b\u044f \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442 \u043e\u0442 8 GB, \u041e\u0417\u0423 \u043e\u0442 16 GB.
play.prof.Ultra|\u2605 Ultra \u2014 \u041c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u044b\u0439 \u041f\u041a\nSeries X \u043d\u0430 \u043c\u0430\u043a\u0441\u0438\u043c\u0443\u043c\u0435: 1440p, FSR Ultra Quality (0.77x), 60 fps, \u043f\u043e\u043b\u043d\u0430\u044f \u0442\u0440\u0430\u0441\u0441\u0438\u0440\u043e\u0432\u043a\u0430 \u043b\u0443\u0447\u0435\u0439 \u0438 \u0443\u043b\u044c\u0442\u0440\u0430-\u0434\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f. \u0420\u0435\u043a\u043e\u043c\u0435\u043d\u0434\u0443\u0435\u0442\u0441\u044f \u043e\u0442 16 GB \u0432\u0438\u0434\u0435\u043e\u043f\u0430\u043c\u044f\u0442\u0438 \u0438 32 GB \u041e\u0417\u0423.
page.Play.title|\u0418\u0433\u0440\u0430\u0442\u044c
page.Play.sub|\u0412\u0430\u0448 \u041f\u041a, \u043f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b \u0438 \u043f\u0440\u043e\u0444\u0438\u043b\u044c.
page.Graphics.title|\u0413\u0440\u0430\u0444\u0438\u043a\u0430
page.Graphics.sub|\u041f\u043e\u0432\u0435\u0440\u0445 \u043f\u0440\u043e\u0444\u0438\u043b\u044f ('Profile' \u043e\u0441\u0442\u0430\u0432\u043b\u044f\u0435\u0442 \u0432\u044b\u0431\u043e\u0440 \u043f\u0440\u043e\u0444\u0438\u043b\u044f).
page.Detail.title|\u0414\u0435\u0442\u0430\u043b\u0438
page.Detail.sub|\u0421\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0435 \u0433\u0440\u0430\u0444\u0438\u0447\u0435\u0441\u043a\u0438\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0438\u0433\u0440\u044b \u043f\u043e\u0432\u0435\u0440\u0445 \u043f\u0440\u043e\u0444\u0438\u043b\u044f ('Profile' \u043e\u0441\u0442\u0430\u0432\u043b\u044f\u0435\u0442 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u044f \u043f\u0440\u043e\u0444\u0438\u043b\u044f).
page.System.title|\u0421\u0438\u0441\u0442\u0435\u043c\u0430
page.System.sub|\u041e\u043a\u043d\u043e, \u0443\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 \u0438 \u0440\u0430\u0441\u0448\u0438\u0440\u0435\u043d\u043d\u044b\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438.
page.Tools.title|\u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b
page.Tools.sub|\u0428\u0435\u0439\u0434\u0435\u0440\u044b, \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f, \u043b\u043e\u0433\u0438 \u0438 \u043e\u0431\u043d\u043e\u0432\u043b\u0435\u043d\u0438\u044f.
page.Changelog.title|\u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u044f
page.Changelog.sub|\u0423\u043b\u0443\u0447\u0448\u0435\u043d\u0438\u044f \u043a\u0430\u0441\u0442\u043e\u043c\u043d\u043e\u0433\u043e \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u043f\u043e \u0441\u0440\u0430\u0432\u043d\u0435\u043d\u0438\u044e \u0441 \u043e\u0440\u0438\u0433\u0438\u043d\u0430\u043b\u044c\u043d\u044b\u043c jaxe
lbl.Console|\u041f\u0440\u043e\u0444\u0438\u043b\u044c \u043a\u043e\u043d\u0441\u043e\u043b\u0438
lbl.Resolution|\u0420\u0430\u0437\u0440\u0435\u0448\u0435\u043d\u0438\u0435
lbl.Upscaler|\u0410\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440
lbl.FsrVersion|\u0412\u0435\u0440\u0441\u0438\u044f FSR
lbl.UpscaleQuality|\u041a\u0430\u0447\u0435\u0441\u0442\u0432\u043e \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0430
lbl.Ultrawide|\u0423\u043b\u044c\u0442\u0440\u0430\u0448\u0438\u0440\u043e\u043a\u0438\u0439
lbl.FrameRate|\u041b\u0438\u043c\u0438\u0442 FPS
lbl.FrameGen|\u0413\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|\u041f\u0430\u043c\u044f\u0442\u044c \u0441\u0442\u0440\u0438\u043c\u0438\u043d\u0433\u0430
lbl.CrashFix|\u0424\u0438\u043a\u0441 \u0441\u0431\u043e\u0435\u0432 AMD
lbl.D_texture_detail|\u0422\u0435\u043a\u0441\u0442\u0443\u0440\u044b
lbl.D_texture_streaming_quality|\u0421\u0442\u0440\u0438\u043c\u0438\u043d\u0433 \u0442\u0435\u043a\u0441\u0442\u0443\u0440
lbl.D_lod_scale|\u0414\u0435\u0442\u0430\u043b\u0438 \u043c\u0438\u0440\u0430 (LOD)
lbl.D_grass_lod|\u0422\u0440\u0430\u0432\u0430
lbl.D_small_cull_threshold|\u041c\u0435\u043b\u043a\u0438\u0435 \u043e\u0431\u044a\u0435\u043a\u0442\u044b
lbl.D_directional_shadow_quality|\u0422\u0435\u043d\u0438
lbl.D_reflection_quality|\u041e\u0442\u0440\u0430\u0436\u0435\u043d\u0438\u044f
lbl.D_global_illumination_quality|\u0413\u043b\u043e\u0431\u0430\u043b\u044c\u043d\u043e\u0435 \u043e\u0441\u0432\u0435\u0449\u0435\u043d\u0438\u0435
lbl.D_volumetrics_quality|\u0422\u0443\u043c\u0430\u043d \u0438 \u043e\u0431\u043b\u0430\u043a\u0430
lbl.D_particle_quality|\u0427\u0430\u0441\u0442\u0438\u0446\u044b
lbl.D_hair_gpu_memory_budget|\u0412\u043e\u043b\u043e\u0441\u044b
lbl.D_rt_directional_shadows|RT-\u0442\u0435\u043d\u0438 \u043e\u0442 \u0441\u043e\u043b\u043d\u0446\u0430
lbl.D_rt_dynamic_shadows|RT-\u0442\u0435\u043d\u0438 \u043e\u0442 \u0434\u0432\u0438\u0436\u0435\u043d\u0438\u044f
lbl.D_motion_blur|\u0420\u0430\u0437\u043c\u044b\u0442\u0438\u0435 \u0434\u0432\u0438\u0436\u0435\u043d\u0438\u044f
lbl.Vignette|\u0412\u0438\u043d\u044c\u0435\u0442\u043a\u0430
lbl.DepthOfField|\u0413\u043b\u0443\u0431\u0438\u043d\u0430 \u0440\u0435\u0437\u043a\u043e\u0441\u0442\u0438
lbl.D_upscaler_sharpening|\u0420\u0435\u0437\u043a\u043e\u0441\u0442\u044c
lbl.D_exposure|\u042d\u043a\u0441\u043f\u043e\u0437\u0438\u0446\u0438\u044f (\u044f\u0440\u043a\u043e\u0441\u0442\u044c)
lbl.Theme|\u0422\u0435\u043c\u0430
lbl.Language|\u042f\u0437\u044b\u043a
lbl.UiScale|\u041c\u0430\u0441\u0448\u0442\u0430\u0431 \u0438\u043d\u0442\u0435\u0440\u0444\u0435\u0439\u0441\u0430
lbl.AutoHideHelp|\u0410\u0432\u0442\u043e\u0441\u043a\u0440\u044b\u0442\u0438\u0435 \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043e\u043a
lbl.ShowUltraPill|\u041a\u043d\u043e\u043f\u043a\u0430 Ultra PC
help.ShowUltraPill|Off (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e): \u043e\u0441\u0442\u0430\u0432\u043b\u044f\u0435\u0442 \u0432 \u0413\u0440\u0430\u0444\u0438\u043a\u0430 > \u041f\u0440\u043e\u0444\u0438\u043b\u044c \u043a\u043e\u043d\u0441\u043e\u043b\u0438 \u0442\u043e\u043b\u044c\u043a\u043e Profile, Series X \u0438 Series S. On: \u0434\u043e\u0431\u0430\u0432\u043b\u044f\u0435\u0442 \u0432\u0438\u0437\u0443\u0430\u043b\u044c\u043d\u0443\u044e \u043a\u043d\u043e\u043f\u043a\u0443 \u2605 Ultra PC (\u0432\u043d\u0443\u0442\u0440\u0438 \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442 \u0440\u0435\u0436\u0438\u043c Series X).
lbl.Window|\u041e\u043a\u043d\u043e
lbl.Controls|\u0423\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435
lbl.Prompts|\u0417\u043d\u0430\u0447\u043a\u0438 \u043a\u043d\u043e\u043f\u043e\u043a
lbl.FirstPerson|\u0412\u0438\u0434 \u043e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430
lbl.Overlay|\u041e\u0432\u0435\u0440\u043b\u0435\u0439 F9 \u043f\u0440\u0438 \u0437\u0430\u043f\u0443\u0441\u043a\u0435
lbl.Compile|\u0428\u0435\u0439\u0434\u0435\u0440\u044b \u0432 \u0438\u0433\u0440\u0435
lbl.CompileThreads|\u041f\u043e\u0442\u043e\u043a\u0438 \u0441\u0431\u043e\u0440\u043a\u0438 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432
lbl.ModMenu|\u041c\u043e\u0434-\u043c\u0435\u043d\u044e (VISE, F5)
lbl.Coop|\u041a\u043e\u043e\u043f\u0435\u0440\u0430\u0442\u0438\u0432 (F6)
lbl.Intro|\u0412\u0441\u0442\u0443\u043f\u0438\u0442\u0435\u043b\u044c\u043d\u044b\u0435 \u0440\u043e\u043b\u0438\u043a\u0438
lbl.Ultimate|Ultimate-\u0438\u0437\u0434\u0430\u043d\u0438\u0435
lbl.Mods|\u041c\u043e\u0434\u044b (\u043f\u0430\u043f\u043a\u0430 mods)
lbl.CrashData|\u0414\u0430\u043d\u043d\u044b\u0435 \u0441\u0431\u043e\u0435\u0432
lbl.Extra|\u0414\u043e\u043f. \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438
msg.resetTab|\u0421\u0431\u0440\u043e\u0441\u0438\u0442\u044c \u0432\u0441\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u044d\u0442\u043e\u0439 \u0432\u043a\u043b\u0430\u0434\u043a\u0438 \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e?
msg.resetAll|\u0421\u0431\u0440\u043e\u0441\u0438\u0442\u044c \u0432\u0441\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e? (\u041f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b, \u043f\u0430\u043f\u043a\u0430 \u043a\u044d\u0448\u0430 \u0438 \u0442\u0435\u043c\u0430 \u0441\u043e\u0445\u0440\u0430\u043d\u044f\u0442\u0441\u044f.)
msg.resetAllDone|\u0412\u0441\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u0441\u0431\u0440\u043e\u0448\u0435\u043d\u044b \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e.
msg.slotSaved|\u0422\u0435\u043a\u0443\u0449\u0438\u0439 \u0432\u044b\u0431\u043e\u0440 \u0441\u043e\u0445\u0440\u0430\u043d\u0451\u043d \u0432 \u0441\u043b\u043e\u0442 {0}.
msg.slotLoaded|\u0421\u043b\u043e\u0442 {0} \u0437\u0430\u0433\u0440\u0443\u0436\u0435\u043d.
msg.slotEmpty|\u0421\u043b\u043e\u0442 {0} \u043f\u0443\u0441\u0442. \u041d\u0430\u0441\u0442\u0440\u043e\u0439\u0442\u0435 \u0432\u0441\u0451 \u043a\u0430\u043a \u043d\u0443\u0436\u043d\u043e, \u0437\u0430\u0442\u0435\u043c \u0441\u043d\u0430\u0447\u0430\u043b\u0430 \u043d\u0430\u0436\u043c\u0438\u0442\u0435 \u00ab\u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u0441\u043b\u043e\u0442 {0}\u00bb.
msg.slotFail|\u041d\u0435 \u0443\u0434\u0430\u043b\u043e\u0441\u044c \u0441\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u0441\u043b\u043e\u0442: {0}
ui.close|\u0417\u0430\u043a\u0440\u044b\u0442\u044c
ctl.title|\u0423\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 - \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0430, \u043c\u044b\u0448\u044c \u0438 \u0433\u043e\u0440\u044f\u0447\u0438\u0435 \u043a\u043b\u0430\u0432\u0438\u0448\u0438
ctl.open|\u041e\u0442\u043a\u0440\u044b\u0442\u044c bindings.ini
'@
foreach ($RuLn in ($RuData -split "`r?`n")) { if ($RuLn -match '^([^|]+)\|(.*)$') { $i18n[$LangRu][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# Russian Part 2: help texts, Tools, Controls guide, Switches reference and changelog.
$RuP2Data = @'
help.UiScale|\u041c\u0430\u0441\u0448\u0442\u0430\u0431\u0438\u0440\u0443\u0435\u0442 \u0432\u0435\u0441\u044c \u0438\u043d\u0442\u0435\u0440\u0444\u0435\u0439\u0441 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 (\u0448\u0440\u0438\u0444\u0442\u044b, \u0432\u044b\u0441\u043e\u0442\u0443 \u0441\u0442\u0440\u043e\u043a, \u0431\u043e\u043a\u043e\u0432\u0443\u044e \u043f\u0430\u043d\u0435\u043b\u044c, \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0438 \u0438 \u043a\u043d\u043e\u043f\u043a\u0438) \u0434\u043b\u044f \u0434\u0438\u0441\u043f\u043b\u0435\u0435\u0432 1080p, 1440p \u0438\u043b\u0438 4K. Auto \u043f\u043b\u0430\u0432\u043d\u043e \u043c\u0430\u0441\u0448\u0442\u0430\u0431\u0438\u0440\u0443\u0435\u0442 \u043f\u043e \u0448\u0438\u0440\u0438\u043d\u0435 \u043e\u043a\u043d\u0430.
help.Console|\u0427\u0442\u043e \u0438\u0433\u0440\u0430 \u0441\u0447\u0438\u0442\u0430\u0435\u0442 \u0441\u0432\u043e\u0435\u0439 \u043f\u043b\u0430\u0442\u0444\u043e\u0440\u043c\u043e\u0439. Series X: \u043f\u043e\u043b\u043d\u0430\u044f \u0434\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f (\u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b \u043e\u0442 12 \u0413\u0411, \u043e\u0442 24 \u0413\u0411 \u041e\u0417\u0423). Series S: \u043c\u0435\u043d\u044c\u0448\u0435 \u043f\u0430\u043c\u044f\u0442\u0438 \u0438 \u0432\u0440\u0435\u043c\u0435\u043d\u0438 GPU (\u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b \u043e\u0442 8 \u0413\u0411, \u043e\u0442 16 \u0413\u0411 \u041e\u0417\u0423). Ultra (\u043c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u044b\u0439 \u041f\u041a): Series X \u043d\u0430 \u043c\u0430\u043a\u0441\u0438\u043c\u0443\u043c\u0435 (\u043e\u0442 16 \u0413\u0411 \u0432\u0438\u0434\u0435\u043e\u043f\u0430\u043c\u044f\u0442\u0438, \u043e\u0442 32 \u0413\u0411 \u041e\u0417\u0423). \u0422\u0440\u0430\u0441\u0441\u0438\u0440\u043e\u0432\u043a\u0430 \u043b\u0443\u0447\u0435\u0439 \u043e\u0441\u0442\u0430\u0451\u0442\u0441\u044f \u0432\u043a\u043b\u044e\u0447\u0451\u043d\u043d\u043e\u0439 \u0432\u0435\u0437\u0434\u0435: \u0438\u0433\u0440\u0435 \u043e\u043d\u0430 \u043d\u0443\u0436\u043d\u0430 \u0434\u043b\u044f \u043e\u0441\u0432\u0435\u0449\u0435\u043d\u0438\u044f.\nProfile: X \u043f\u0440\u0438 High end \u0438\u043b\u0438 Ultra, S \u043f\u0440\u0438 Low end. \u041f\u0440\u0438\u043c\u0435\u043d\u044f\u0435\u0442\u0441\u044f \u043f\u0440\u0438 \u0441\u043b\u0435\u0434\u0443\u044e\u0449\u0435\u043c \u0437\u0430\u043f\u0443\u0441\u043a\u0435.
help.Resolution|\u0420\u0430\u0437\u043c\u0435\u0440, \u0432 \u043a\u043e\u0442\u043e\u0440\u043e\u043c \u0438\u0433\u0440\u0430 \u0440\u0435\u043d\u0434\u0435\u0440\u0438\u0442 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0443 \u0438 HUD.\nGame: \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0440\u0430\u0437\u043c\u0435\u0440 \u0438\u0433\u0440\u044b (4K \u043d\u0430 Series X). \u041c\u0435\u043d\u044c\u0448\u0435 \u2014 \u0431\u044b\u0441\u0442\u0440\u0435\u0435. Monitor: \u0440\u0430\u0437\u043c\u0435\u0440 \u044d\u0442\u043e\u0433\u043e \u043c\u043e\u043d\u0438\u0442\u043e\u0440\u0430 (1440p \u043d\u0430 \u043c\u043e\u043d\u0438\u0442\u043e\u0440\u0435 1440p, \u043c\u0430\u043a\u0441\u0438\u043c\u0443\u043c 4K). Profile: Monitor \u043f\u0440\u0438 High end, 1080p \u043f\u0440\u0438 Low end.
help.Upscaler|\u0427\u0442\u043e \u0440\u0430\u0441\u0442\u044f\u0433\u0438\u0432\u0430\u0435\u0442 \u043e\u0442\u0440\u0435\u043d\u0434\u0435\u0440\u0435\u043d\u043d\u0443\u044e \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0443 \u0434\u043e \u0432\u044b\u0445\u043e\u0434\u043d\u043e\u0433\u043e \u0440\u0430\u0437\u043c\u0435\u0440\u0430.\nGame: \u0432\u0441\u0442\u0440\u043e\u0435\u043d\u043d\u044b\u0439 FSR \u0438\u0433\u0440\u044b. FSR: AMD FSR 4 (ML) \u043d\u0430 RX 9000, \u043b\u0438\u0431\u043e FSR 3.1 \u043d\u0430 RX 6000/7000, NVIDIA \u0438 Intel. XeSS: Intel XeSS (\u0441\u0430\u043c\u044b\u0439 \u0447\u0451\u0442\u043a\u0438\u0439 \u043d\u0430 Intel Arc, \u0440\u0430\u0431\u043e\u0442\u0430\u0435\u0442 \u043d\u0430 \u043b\u044e\u0431\u043e\u0439 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u0435). Off: \u043d\u0430\u0442\u0438\u0432\u043d\u044b\u0439 \u0432\u044b\u0432\u043e\u0434 \u0431\u0435\u0437 \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0430.\n\u0413\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432 \u043d\u0443\u0436\u0435\u043d FSR \u0438\u043b\u0438 XeSS.
help.UpscaleQuality|\u0412\u043d\u0443\u0442\u0440\u0435\u043d\u043d\u0438\u0439 \u043c\u0430\u0441\u0448\u0442\u0430\u0431 \u0440\u0435\u043d\u0434\u0435\u0440\u0430 \u043f\u0435\u0440\u0435\u0434 \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u043e\u043c FSR \u0438\u043b\u0438 XeSS:\n- Native (1.0x): \u043f\u043e\u043b\u043d\u043e\u0435 \u0432\u044b\u0445\u043e\u0434\u043d\u043e\u0435 \u0440\u0430\u0437\u0440\u0435\u0448\u0435\u043d\u0438\u0435 (\u0442\u043e\u043b\u044c\u043a\u043e \u0441\u0433\u043b\u0430\u0436\u0438\u0432\u0430\u043d\u0438\u0435) \u2014 \u0441\u0430\u043c\u0430\u044f \u0447\u0451\u0442\u043a\u0430\u044f \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430, \u043c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u0430\u044f \u043d\u0430\u0433\u0440\u0443\u0437\u043a\u0430 \u043d\u0430 GPU\n- Ultra Quality (0.77x / \u043c\u0430\u0441\u0448\u0442\u0430\u0431 1.3x): \u043f\u043e\u0447\u0442\u0438 \u043d\u0430\u0442\u0438\u0432\u043d\u0430\u044f \u0447\u0451\u0442\u043a\u043e\u0441\u0442\u044c \u0441 \u043d\u0435\u0431\u043e\u043b\u044c\u0448\u0438\u043c \u043f\u0440\u0438\u0440\u043e\u0441\u0442\u043e\u043c FPS\n- Quality (0.67x / \u043c\u0430\u0441\u0448\u0442\u0430\u0431 1.5x): 2/3 \u043f\u043e \u043a\u0430\u0436\u0434\u043e\u0439 \u043e\u0441\u0438 (1440p -> 960p, 4K -> 1440p) \u2014 \u043b\u0443\u0447\u0448\u0438\u0439 \u0431\u0430\u043b\u0430\u043d\u0441\n- Balanced (0.58x / \u043c\u0430\u0441\u0448\u0442\u0430\u0431 1.72x): \u0445\u043e\u0440\u043e\u0448\u0438\u0439 \u043a\u043e\u043c\u043f\u0440\u043e\u043c\u0438\u0441\u0441 \u0434\u043b\u044f \u0442\u044f\u0436\u0451\u043b\u044b\u0445 \u0441\u0446\u0435\u043d\n- Performance (0.50x / \u043c\u0430\u0441\u0448\u0442\u0430\u0431 2.0x): \u043f\u043e\u043b\u043e\u0432\u0438\u043d\u0430 \u043f\u043e \u043a\u0430\u0436\u0434\u043e\u0439 \u043e\u0441\u0438 (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / \u043c\u0430\u0441\u0448\u0442\u0430\u0431 3.0x): \u0442\u0440\u0435\u0442\u044c \u043f\u043e \u043a\u0430\u0436\u0434\u043e\u0439 \u043e\u0441\u0438 \u2014 \u043c\u0430\u043a\u0441\u0438\u043c\u0443\u043c FPS, \u0441\u0430\u043c\u0430\u044f \u043c\u044f\u0433\u043a\u0430\u044f \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430\n\u0420\u0430\u0431\u043e\u0442\u0430\u0435\u0442, \u0442\u043e\u043b\u044c\u043a\u043e \u0435\u0441\u043b\u0438 Upscaler \u2014 FSR \u0438\u043b\u0438 XeSS. \u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432 Profile: Native \u043d\u0430 1080p, Quality \u0432\u044b\u0448\u0435 1080p \u043f\u0440\u0438 High end; Performance \u043f\u0440\u0438 Low end.
help.FsrVersion|\u0412\u0435\u0440\u0441\u0438\u044f AMD FidelityFX Super Resolution \u0434\u043b\u044f \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0430 FSR \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432 FSR 2x.\nAuto: FSR 4 \u043d\u0430 RX 9000 \u0438 FSR 3.1 \u043d\u0430 \u0432\u0441\u0435\u0445 \u043e\u0441\u0442\u0430\u043b\u044c\u043d\u044b\u0445 GPU. \u0412\u044b\u0431\u043e\u0440 3.1 \u043d\u0430 RX 9000 \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0431\u043e\u043b\u0435\u0435 \u043b\u0451\u0433\u043a\u0438\u0439 \u0430\u043d\u0430\u043b\u0438\u0442\u0438\u0447\u0435\u0441\u043a\u0438\u0439 \u0448\u0435\u0439\u0434\u0435\u0440\u043d\u044b\u0439 \u043f\u0443\u0442\u044c \u2014 \u0434\u043b\u044f \u0431\u043e\u043b\u044c\u0448\u0435\u0433\u043e FPS \u0432\u043c\u0435\u0441\u0442\u043e ML-\u0440\u0435\u043a\u043e\u043d\u0441\u0442\u0440\u0443\u043a\u0446\u0438\u0438.
help.FrameRate|\u041b\u0438\u043c\u0438\u0442 \u0447\u0430\u0441\u0442\u043e\u0442\u044b \u043a\u0430\u0434\u0440\u043e\u0432. \u0418\u0433\u0440\u0430 \u0438\u0434\u0451\u0442 \u0441 \u043d\u043e\u0440\u043c\u0430\u043b\u044c\u043d\u043e\u0439 \u0441\u043a\u043e\u0440\u043e\u0441\u0442\u044c\u044e \u043f\u0440\u0438 \u043b\u044e\u0431\u043e\u043c FPS (\u0435\u0451 \u0442\u0430\u0439\u043c\u0435\u0440\u044b \u0441\u043b\u0435\u0434\u0443\u044e\u0442 \u0440\u0435\u0430\u043b\u044c\u043d\u043e\u043c\u0443 \u0432\u0440\u0435\u043c\u0435\u043d\u0438).\n60: \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e. Uncapped: \u043a\u0430\u043a \u043c\u043e\u0436\u043d\u043e \u0431\u044b\u0441\u0442\u0440\u0435\u0435. 30 game, 60 shown: \u0438\u0433\u0440\u0430 \u043d\u0430 30 \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432 FSR \u0434\u043e 60 (\u043f\u043b\u0430\u0432\u043d\u0435\u0435 \u043d\u0430 \u0441\u043b\u0430\u0431\u044b\u0445 \u041f\u041a).\nProfile: 60.
help.FrameGen|\u0414\u043e\u043f\u043e\u043b\u043d\u0438\u0442\u0435\u043b\u044c\u043d\u044b\u0435 \u043a\u0430\u0434\u0440\u044b \u043c\u0435\u0436\u0434\u0443 \u043a\u0430\u0434\u0440\u0430\u043c\u0438 \u0441\u0430\u043c\u043e\u0439 \u0438\u0433\u0440\u044b: \u0434\u0432\u0438\u0436\u0435\u043d\u0438\u0435 \u043f\u043b\u0430\u0432\u043d\u0435\u0435, \u043d\u043e \u0441\u043a\u043e\u0440\u043e\u0441\u0442\u044c \u0438\u0433\u0440\u044b \u0438 \u043e\u0442\u043a\u043b\u0438\u043a \u0432\u0432\u043e\u0434\u0430 \u043d\u0435 \u0440\u0430\u0441\u0442\u0443\u0442. \u0412\u043a\u043b\u044e\u0447\u0430\u0439\u0442\u0435 \u043e\u0442 \u043f\u0440\u0438\u043c\u0435\u0440\u043d\u043e 40 \u0440\u0435\u0430\u043b\u044c\u043d\u044b\u0445 fps; \u043d\u0438\u0436\u0435 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u0441\u043c\u0430\u0437\u044b\u0432\u0430\u0435\u0442\u0441\u044f.\nFSR 2x / XeSS 2x: \u043b\u044e\u0431\u0430\u044f \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u0430. XeSS 3x / 4x: \u0442\u043e\u043b\u044c\u043a\u043e Intel Arc (\u043d\u0430 \u0434\u0440\u0443\u0433\u0438\u0445 \u043a\u0430\u0440\u0442\u0430\u0445 \u0431\u0443\u0434\u0435\u0442 2x). XeSS 3x / 4x (OptiScaler): \u043b\u044e\u0431\u0430\u044f \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u0430 \u0447\u0435\u0440\u0435\u0437 OptiFG -> XeFG \u0441 \u043d\u0438\u0437\u043a\u043e\u0439 \u0437\u0430\u0434\u0435\u0440\u0436\u043a\u043e\u0439 XeLL (Insert \u043e\u0442\u043a\u0440\u044b\u0432\u0430\u0435\u0442 \u043c\u0435\u043d\u044e). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, \u0441\u043a\u0430\u0447\u0438\u0432\u0430\u0435\u0442\u0441\u044f \u043f\u043e \u0437\u0430\u043f\u0440\u043e\u0441\u0443, \u043b\u044e\u0431\u0430\u044f \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u0430.\n\u0412\u043a\u043b\u044e\u0447\u0430\u0435\u0442 FSR, \u0435\u0441\u043b\u0438 \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440 \u2014 Game. \u041e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442 Anti-Lag 2.
help.AntiLag|AMD Radeon Anti-Lag 2: \u043c\u0435\u043d\u044c\u0448\u0435 \u0437\u0430\u0434\u0435\u0440\u0436\u043a\u0430 \u043c\u0435\u0436\u0434\u0443 \u0432\u0430\u0448\u0438\u043c \u0432\u0432\u043e\u0434\u043e\u043c \u0438 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u043e\u0439.\n\u0422\u043e\u043b\u044c\u043a\u043e \u043a\u0430\u0440\u0442\u044b AMD \u0441 \u0434\u0440\u0430\u0439\u0432\u0435\u0440\u043e\u043c 2024 \u0433\u043e\u0434\u0430 \u0438\u043b\u0438 \u043d\u043e\u0432\u0435\u0435 (RX 6000 \u0438 \u0432\u044b\u0448\u0435). \u0420\u0430\u0431\u043e\u0442\u0430\u0435\u0442 \u043f\u0440\u0438 Frame generation Off \u0438\u043b\u0438 FSR 2x (\u0434\u043b\u044f \u0441\u0442\u0430\u0431\u0438\u043b\u044c\u043d\u044b\u0445 60 \u043d\u0430 \u044d\u043a\u0440\u0430\u043d\u0435: \u0447\u0430\u0441\u0442\u043e\u0442\u0430 '30 game, 60 shown' \u0441 Frame generation FSR 2x); \u043d\u0435 \u0440\u0430\u0431\u043e\u0442\u0430\u0435\u0442 \u0441 XeSS, ANR \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0435\u0439 \u043a\u0430\u0434\u0440\u043e\u0432 OptiScaler.
help.CrashFix|\u0418\u0441\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 \u0434\u043b\u044f \u043a\u0430\u0440\u0442 AMD, \u043a\u043e\u0442\u043e\u0440\u044b\u0435 \u0432\u044b\u043b\u0435\u0442\u0430\u044e\u0442 \u0441 'device removed' \u0447\u0435\u0440\u0435\u0437 \u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u0441\u0435\u043a\u0443\u043d\u0434 \u043f\u043e\u0441\u043b\u0435 \u0432\u0445\u043e\u0434\u0430 \u0432 \u043c\u0438\u0440 (\u0432 \u043e\u0441\u043d\u043e\u0432\u043d\u043e\u043c RX 6000; \u043f\u043e\u043c\u043e\u0433\u043b\u043e \u0438 RX 9000 \u0432 \u043e\u0440\u0443\u0436\u0435\u0439\u043d\u043e\u043c \u043c\u0430\u0433\u0430\u0437\u0438\u043d\u0435).\nAuto: \u0432\u043a\u043b\u044e\u0447\u0435\u043d\u043e \u0434\u043b\u044f RX 6000. On: \u0434\u043b\u044f \u0432\u0441\u0435\u0445 \u043a\u0430\u0440\u0442 AMD \u2014 \u0432\u044b\u0431\u0438\u0440\u0430\u0439\u0442\u0435, \u0435\u0441\u043b\u0438 \u0438\u0433\u0440\u0430 \u0432\u044b\u043b\u0435\u0442\u0430\u0435\u0442 \u0432 \u043e\u0440\u0443\u0436\u0435\u0439\u043d\u043e\u043c \u043c\u0430\u0433\u0430\u0437\u0438\u043d\u0435, \u043f\u0440\u0438 \u043d\u044b\u0440\u044f\u043d\u0438\u0438 \u0438\u043b\u0438 \u0432 \u0442\u0438\u0440\u0435 (\u043d\u0430 RX 9000 \u043c\u043e\u0436\u0435\u0442 \u0432\u044b\u0437\u044b\u0432\u0430\u0442\u044c \u043c\u0435\u0440\u0446\u0430\u043d\u0438\u0435 \u0442\u0435\u043d\u0435\u0439). \u041f\u0435\u0440\u0432\u044b\u0439 \u0437\u0430\u043f\u0443\u0441\u043a \u043f\u043e\u0441\u043b\u0435 \u0441\u043c\u0435\u043d\u044b \u043f\u0435\u0440\u0435\u0441\u043e\u0431\u0438\u0440\u0430\u0435\u0442 \u0448\u0435\u0439\u0434\u0435\u0440\u044b. Off: \u0442\u043e\u043b\u044c\u043a\u043e \u0435\u0441\u043b\u0438 \u0432\u044b\u0437\u044b\u0432\u0430\u0435\u0442 \u043f\u0440\u043e\u0431\u043b\u0435\u043c\u044b. \u041d\u0435 \u0432\u043b\u0438\u044f\u0435\u0442 \u043d\u0430 NVIDIA \u0438 Intel.
help.CompileThreads|\u0421\u043a\u043e\u043b\u044c\u043a\u043e \u043f\u043e\u0442\u043e\u043a\u043e\u0432 CPU \u0441\u043e\u0431\u0438\u0440\u0430\u044e\u0442 \u0448\u0435\u0439\u0434\u0435\u0440\u044b (\u043f\u0440\u0438 \u043f\u0435\u0440\u0432\u043e\u043c \u0437\u0430\u043f\u0443\u0441\u043a\u0435 \u0438 \u0432\u043e \u0432\u0440\u0435\u043c\u044f \u0438\u0433\u0440\u044b). Auto: 3/4 CPU (\u043f\u043e\u043b\u043e\u0432\u0438\u043d\u0430 \u043d\u0430 \u0441\u043b\u0430\u0431\u044b\u0445 CPU \u043f\u0440\u0438 Low end). Max: \u0432\u0441\u0435 (\u0441\u0430\u043c\u044b\u0439 \u0431\u044b\u0441\u0442\u0440\u044b\u0439 \u043f\u0435\u0440\u0432\u044b\u0439 \u0437\u0430\u043f\u0443\u0441\u043a). Fewer: \u043f\u043e\u043b\u043e\u0432\u0438\u043d\u0430. Few: \u0447\u0435\u0442\u0432\u0435\u0440\u0442\u044c.\n\u0415\u0441\u043b\u0438 \u0432\u044b\u043b\u0435\u0442 \u043f\u0440\u043e\u0438\u0441\u0445\u043e\u0434\u0438\u0442 \u043f\u0440\u0438 \u0441\u0431\u043e\u0440\u043a\u0435 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 (amdxc64 \u0432 \u043b\u043e\u0433\u0435), \u043f\u043e\u043f\u0440\u043e\u0431\u0443\u0439\u0442\u0435 Fewer.
help.Coop|\u041a\u043e\u043e\u043f\u0435\u0440\u0430\u0442\u0438\u0432 \u043d\u0430 \u0434\u0432\u043e\u0438\u0445, \u044d\u043a\u0441\u043f\u0435\u0440\u0438\u043c\u0435\u043d\u0442\u0430\u043b\u044c\u043d\u043e. On: \u0432 \u0438\u0433\u0440\u0435 \u043d\u0430\u0436\u043c\u0438\u0442\u0435 F6 \u0434\u043b\u044f \u043c\u0435\u043d\u044e \u043a\u043e\u043e\u043f\u0435\u0440\u0430\u0442\u0438\u0432\u0430: \u043e\u0434\u0438\u043d \u0438\u0433\u0440\u043e\u043a \u0441\u043e\u0437\u0434\u0430\u0451\u0442 \u0438\u0433\u0440\u0443, \u0434\u0440\u0443\u0433\u043e\u0439 \u043f\u043e\u0434\u043a\u043b\u044e\u0447\u0430\u0435\u0442\u0441\u044f \u043f\u043e \u0430\u0434\u0440\u0435\u0441\u0443 \u0445\u043e\u0441\u0442\u0430 (\u0442\u0430 \u0436\u0435 \u0441\u0435\u0442\u044c \u0438\u043b\u0438 VPN \u0432\u0440\u043e\u0434\u0435 Hamachi \u0438\u043b\u0438 ZeroTier; \u043d\u0430 \u0445\u043e\u0441\u0442\u0435 \u043e\u0442\u043a\u0440\u044b\u0442 UDP-\u043f\u043e\u0440\u0442 7790).\n\u0423 \u043e\u0431\u043e\u0438\u0445 \u0438\u0433\u0440\u043e\u043a\u043e\u0432 \u0434\u043e\u043b\u0436\u043d\u0430 \u0431\u044b\u0442\u044c \u043e\u0434\u043d\u0430 \u0438 \u0442\u0430 \u0436\u0435 \u0432\u0435\u0440\u0441\u0438\u044f. \u0415\u0433\u043e \u043f\u0430\u043d\u0435\u043b\u0438 \u043e\u0442\u043e\u0431\u0440\u0430\u0436\u0430\u044e\u0442\u0441\u044f \u043f\u043e\u0432\u0435\u0440\u0445 \u0438\u0433\u0440\u044b \u0432 Borderless \u0438\u043b\u0438 Windowed, \u043d\u043e \u043d\u0435 \u0432 Fullscreen. \u041c\u0438\u0441\u0441\u0438\u0438 \u043f\u043e\u043a\u0430 \u043d\u0435 \u0441\u0438\u043d\u0445\u0440\u043e\u043d\u0438\u0437\u0438\u0440\u0443\u044e\u0442\u0441\u044f.
help.DepthOfField|\u0413\u043b\u0443\u0431\u0438\u043d\u0430 \u0440\u0435\u0437\u043a\u043e\u0441\u0442\u0438 \u0438\u0433\u0440\u044b (\u0444\u043e\u043d \u0438\u043b\u0438 \u043f\u0435\u0440\u0435\u0434\u043d\u0438\u0439 \u043f\u043b\u0430\u043d \u0440\u0430\u0437\u043c\u044b\u0432\u0430\u044e\u0442\u0441\u044f \u0432\u043e\u043a\u0440\u0443\u0433 \u043f\u0440\u0435\u0434\u043c\u0435\u0442\u0430 \u0432 \u0444\u043e\u043a\u0443\u0441\u0435: \u043f\u0440\u0438 \u043f\u0440\u0438\u0446\u0435\u043b\u0438\u0432\u0430\u043d\u0438\u0438, \u0432 \u043a\u0430\u0442\u0441\u0446\u0435\u043d\u0430\u0445 \u0438 \u0432 \u043a\u0430\u043c\u0435\u0440\u0435 \u0442\u0435\u043b\u0435\u0444\u043e\u043d\u0430). \u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e Off: \u0432\u0441\u0451 \u0447\u0451\u0442\u043a\u043e. \u0421\u043c\u0435\u043d\u0430 \u043e\u0434\u0438\u043d \u0440\u0430\u0437 \u043f\u0435\u0440\u0435\u0441\u043e\u0431\u0438\u0440\u0430\u0435\u0442 \u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 (\u0441\u0435\u043a\u0443\u043d\u0434\u044b).
help.Window|Borderless: \u0437\u0430\u043f\u043e\u043b\u043d\u044f\u0435\u0442 \u044d\u043a\u0440\u0430\u043d \u0431\u0435\u0437 \u0441\u043c\u0435\u043d\u044b \u0440\u0435\u0436\u0438\u043c\u0430 \u0434\u0438\u0441\u043f\u043b\u0435\u044f (\u043b\u0443\u0447\u0448\u0435 \u0432\u0441\u0435\u0433\u043e \u0434\u043b\u044f Alt+Tab). Fullscreen: \u0437\u0430\u043d\u0438\u043c\u0430\u0435\u0442 \u0434\u0438\u0441\u043f\u043b\u0435\u0439. Windowed: \u043e\u0431\u044b\u0447\u043d\u043e\u0435 \u043e\u043a\u043d\u043e.\nBorderless (No Signal fix): \u0442\u043e\u043b\u044c\u043a\u043e \u0434\u043b\u044f \u043c\u043e\u043d\u0438\u0442\u043e\u0440\u043e\u0432 240 \u0413\u0446+, \u0443 \u043a\u043e\u0442\u043e\u0440\u044b\u0445 \u0432 \u0438\u0433\u0440\u0435 \u043f\u0440\u043e\u043f\u0430\u0434\u0430\u0435\u0442 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 ('No Signal'): Windows \u043f\u0440\u043e\u0434\u043e\u043b\u0436\u0430\u0435\u0442 \u043a\u043e\u043c\u043f\u043e\u043d\u043e\u0432\u0430\u0442\u044c \u0438\u0437\u043e\u0431\u0440\u0430\u0436\u0435\u043d\u0438\u0435 (\u0447\u0443\u0442\u044c \u043c\u0435\u043d\u0435\u0435 \u043f\u043b\u0430\u0432\u043d\u043e).
help.Controls|Auto: \u043c\u044b\u0448\u044c \u0438 \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0430 \u0441 \u043f\u0440\u0438\u0446\u0435\u043b\u043e\u043c 1:1, \u043f\u043e\u043a\u0430 \u043d\u0435 \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442\u0441\u044f \u0433\u0435\u0439\u043c\u043f\u0430\u0434. Mouse and keyboard: \u0432\u0441\u0435\u0433\u0434\u0430. Controller only: \u043c\u044b\u0448\u044c \u0438 \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0430 \u043e\u0442\u043a\u043b\u044e\u0447\u0435\u043d\u044b.\nF10 > Controls \u043f\u0435\u0440\u0435\u043d\u0430\u0437\u043d\u0430\u0447\u0430\u0435\u0442 \u043a\u043b\u0430\u0432\u0438\u0448\u0438 \u0432 \u0438\u0433\u0440\u0435.
help.Overlay|\u041f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u043e\u0432\u0435\u0440\u043b\u0435\u0439 \u043f\u0440\u043e\u0438\u0437\u0432\u043e\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e\u0441\u0442\u0438 F9 \u0441 \u0441\u0430\u043c\u043e\u0433\u043e \u043d\u0430\u0447\u0430\u043b\u0430 (\u0447\u0430\u0441\u0442\u043e\u0442\u0430 \u043a\u0430\u0434\u0440\u043e\u0432, \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440, \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432, RT, Anti-Lag, \u043f\u0430\u043c\u044f\u0442\u044c). \u0412 \u0438\u0433\u0440\u0435 F9 \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0438 \u0432\u044b\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0435\u0433\u043e \u0432 \u043b\u044e\u0431\u043e\u043c \u0441\u043b\u0443\u0447\u0430\u0435.
help.Compile|\u0428\u0435\u0439\u0434\u0435\u0440, \u0432\u0441\u0442\u0440\u0435\u0447\u0435\u043d\u043d\u044b\u0439 \u0432\u043f\u0435\u0440\u0432\u044b\u0435 \u0432\u043e \u0432\u0440\u0435\u043c\u044f \u0438\u0433\u0440\u044b.\nSmooth (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e): \u0431\u0435\u0437 \u043e\u0436\u0438\u0434\u0430\u043d\u0438\u0439; \u043e\u0431\u044a\u0435\u043a\u0442\u044b \u043c\u043e\u0433\u0443\u0442 \u043f\u043e\u0434\u0433\u0440\u0443\u0436\u0430\u0442\u044c\u0441\u044f \u0441 \u043e\u043f\u043e\u0437\u0434\u0430\u043d\u0438\u0435\u043c, \u0430 \u0440\u0435\u0434\u043a\u0438\u0439 \u0440\u0430\u0437\u043e\u0432\u044b\u0439 \u044d\u0444\u0444\u0435\u043a\u0442 (\u043b\u0438\u0446\u043e, \u0432\u043e\u043b\u043e\u0441\u044b) \u043c\u043e\u0436\u0435\u0442 \u0432\u044b\u0433\u043b\u044f\u0434\u0435\u0442\u044c \u043d\u0435\u0432\u0435\u0440\u043d\u043e, \u043f\u043e\u043a\u0430 \u043d\u0435 \u043f\u0435\u0440\u0435\u0440\u0438\u0441\u0443\u0435\u0442\u0441\u044f.\nComplete: \u0438\u0433\u0440\u0430 \u0436\u0434\u0451\u0442 \u0448\u0435\u0439\u0434\u0435\u0440: \u043d\u0438\u0447\u0435\u0433\u043e \u043d\u0435 \u043f\u0440\u043e\u043f\u0430\u0434\u0430\u0435\u0442, \u043d\u043e \u0431\u0443\u0434\u0443\u0442 \u043f\u043e\u0434\u0432\u0438\u0441\u0430\u043d\u0438\u044f, \u043f\u043e\u043a\u0430 \u0432\u0441\u0435 \u0448\u0435\u0439\u0434\u0435\u0440\u044b \u043d\u0435 \u0441\u043a\u043e\u043c\u043f\u0438\u043b\u0438\u0440\u043e\u0432\u0430\u043d\u044b (\u0441\u043d\u0430\u0447\u0430\u043b\u0430 \u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b > \u041a\u043e\u043c\u043f\u0438\u043b\u044f\u0446\u0438\u044f \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432).
help.Theme|\u0426\u0432\u0435\u0442\u0430 \u044d\u0442\u043e\u0433\u043e \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430, \u0430 \u0442\u0430\u043a\u0436\u0435 \u0438\u0433\u0440\u043e\u0432\u043e\u0433\u043e \u043c\u0435\u043d\u044e F10 \u0438 \u043f\u0430\u043d\u0435\u043b\u0438 F9.\nPurple: \u043d\u0435\u043e\u043d\u043e\u0432\u0430\u044f \u043d\u043e\u0447\u044c \u0441 \u0441\u0438\u043b\u0443\u044d\u0442\u0430\u043c\u0438 \u043f\u0430\u043b\u044c\u043c. Red: \u0447\u0451\u0440\u043d\u044b\u0439 \u0441 \u043a\u0440\u0430\u0441\u043d\u044b\u043c \u0438 \u043b\u0451\u0433\u043a\u0438\u043c \u043a\u0430\u0440\u0431\u043e\u043d\u043e\u0432\u044b\u043c \u043f\u043b\u0435\u0442\u0435\u043d\u0438\u0435\u043c. Midnight: \u0442\u0451\u043c\u043d\u043e-\u0441\u0438\u043d\u0438\u0439 \u0441\u043b\u0430\u043d\u0435\u0446 \u0438 \u044d\u043b\u0435\u043a\u0442\u0440\u0438\u043a-\u0446\u0438\u0430\u043d \u0441 \u0441\u0435\u0442\u043a\u043e\u0439 \u0438\u0437 \u043c\u0438\u043a\u0440\u043e\u0442\u043e\u0447\u0435\u043a. Santos: \u0433\u0440\u0430\u0444\u0438\u0442 \u0438 \u0438\u0437\u0443\u043c\u0440\u0443\u0434\u043d\u043e-\u0437\u0435\u043b\u0451\u043d\u044b\u0439 \u0441 \u0441\u0438\u043b\u0443\u044d\u0442\u0430\u043c\u0438 \u0433\u043e\u0440\u043e\u0434\u0441\u043a\u043e\u0433\u043e \u0433\u043e\u0440\u0438\u0437\u043e\u043d\u0442\u0430 \u041b\u043e\u0441-\u0421\u0430\u043d\u0442\u043e\u0441\u0430 \u043f\u043e \u0431\u043e\u043a\u0430\u043c. Gold: \u043e\u0431\u0441\u0438\u0434\u0438\u0430\u043d \u0438 \u0440\u043e\u0441\u043a\u043e\u0448\u043d\u043e\u0435 \u0437\u043e\u043b\u043e\u0442\u043e \u0441 \u043b\u0451\u0433\u043a\u0438\u043c \u0437\u043e\u043b\u043e\u0442\u044b\u043c \u0443\u0437\u043e\u0440\u043e\u043c. Synth: \u043f\u043e\u043b\u0443\u043d\u043e\u0447\u043d\u0430\u044f \u0441\u043b\u0438\u0432\u0430 \u0438 \u043d\u0435\u043e\u043d\u043e\u0432\u043e-\u0440\u043e\u0437\u043e\u0432\u044b\u0439 \u0441 \u0440\u0435\u0442\u0440\u043e-\u0441\u0435\u0442\u043a\u043e\u0439. Slate: \u0447\u0438\u0441\u0442\u044b\u0439 \u043d\u0435\u0439\u0442\u0440\u0430\u043b\u044c\u043d\u044b\u0439 \u0441\u0442\u0443\u0434\u0438\u0439\u043d\u044b\u0439 \u0441\u0435\u0440\u044b\u0439 \u0441 \u0445\u043e\u043b\u043e\u0434\u043d\u044b\u043c\u0438 \u0441\u0435\u0440\u0435\u0431\u0440\u0438\u0441\u0442\u044b\u043c\u0438 \u0430\u043a\u0446\u0435\u043d\u0442\u0430\u043c\u0438, \u0431\u0435\u0437 \u0443\u0437\u043e\u0440\u0430. Red, Santos \u0438 Gold \u043f\u0440\u0438\u0434\u0430\u044e\u0442 \u043c\u0435\u043d\u044e \u0438\u0433\u0440\u044b \u0442\u0451\u043c\u043d\u044b\u0439 \u0432\u0438\u0434 (JAXE_THEME red); \u043e\u0441\u0442\u0430\u043b\u044c\u043d\u044b\u0435 \u043e\u0441\u0442\u0430\u0432\u043b\u044f\u044e\u0442 \u0446\u0432\u0435\u0442\u0430 \u0438\u0433\u0440\u044b. \u041b\u0430\u0443\u043d\u0447\u0435\u0440 \u043c\u0435\u043d\u044f\u0435\u0442 \u0446\u0432\u0435\u0442 \u0441\u0440\u0430\u0437\u0443, \u0431\u0435\u0437 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0443\u0441\u043a\u0430.
help.AutoHideHelp|Off (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e): \u043d\u0438\u0436\u043d\u044f\u044f \u043f\u0430\u043d\u0435\u043b\u044c \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043e\u043a \u0432\u0441\u0435\u0433\u0434\u0430 \u0432\u0438\u0434\u043d\u0430 \u043d\u0430 \u0432\u043a\u043b\u0430\u0434\u043a\u0430\u0445 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a. On: \u043f\u0430\u043d\u0435\u043b\u044c \u0441\u043a\u0440\u044b\u0442\u0430, \u043f\u043e\u043a\u0430 \u043a\u0443\u0440\u0441\u043e\u0440 \u043d\u0435 \u043e\u043a\u0430\u0436\u0435\u0442\u0441\u044f \u043f\u0440\u044f\u043c\u043e \u043d\u0430\u0434 \u043f\u0430\u0440\u0430\u043c\u0435\u0442\u0440\u043e\u043c.
help.Language|\u042f\u0437\u044b\u043a \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0445 \u0442\u0435\u043a\u0441\u0442\u043e\u0432 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430: \u0432\u043a\u043b\u0430\u0434\u043a\u0438, \u0437\u0430\u0433\u043e\u043b\u043e\u0432\u043a\u0438, \u043f\u043e\u0434\u043f\u0438\u0441\u0438, \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043a\u0438 \u0438 \u043a\u043d\u043e\u043f\u043a\u0438. \u041c\u0435\u043d\u044f\u0435\u0442\u0441\u044f \u0441\u0440\u0430\u0437\u0443, \u0431\u0435\u0437 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0443\u0441\u043a\u0430. \u0422\u0435\u043a\u0441\u0442\u044b, \u0443 \u043a\u043e\u0442\u043e\u0440\u044b\u0445 \u0435\u0449\u0451 \u043d\u0435\u0442 \u043f\u0435\u0440\u0435\u0432\u043e\u0434\u0430, \u043e\u0441\u0442\u0430\u044e\u0442\u0441\u044f \u043d\u0430 \u0430\u043d\u0433\u043b\u0438\u0439\u0441\u043a\u043e\u043c.
help.ModMenu|\u041c\u043e\u0434-\u043c\u0435\u043d\u044e VISE \u0438 \u0440\u0430\u0441\u0448\u0438\u0440\u0438\u0442\u0435\u043b\u044c \u0441\u043a\u0440\u0438\u043f\u0442\u043e\u0432 (\u0441\u0442\u043e\u0440\u043e\u043d\u043d\u0438\u0439, MIT; \u0441\u043a\u0430\u0447\u0438\u0432\u0430\u0435\u0442\u0441\u044f \u043e\u0434\u0438\u043d \u0440\u0430\u0437). \u041e\u0442\u043a\u0440\u044b\u0432\u0430\u0435\u0442\u0441\u044f \u043f\u043e F4 \u0438\u043b\u0438 Insert. \u0412\u043a\u043b\u044e\u0447\u0430\u0435\u0442 3 \u0432\u0441\u0442\u0440\u043e\u0435\u043d\u043d\u044b\u0445 Luau-\u043c\u043e\u0434\u0430 \u0432 bin\\scripts (Autosave \u043a\u0430\u0436\u0434\u044b\u0435 5 \u043c\u0438\u043d, \u0434\u043e\u0441\u0442\u0438\u0436\u0435\u043d\u0438\u044f EarnedIt \u043d\u0430 F5, Nap Mod \u043d\u0430 \u0441\u043a\u0430\u043c\u0435\u0439\u043a\u0430\u0445/\u0441\u0442\u0443\u043b\u044c\u044f\u0445; \u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b > \u041e\u0442\u043a\u0440\u044b\u0442\u044c \u0441\u043a\u0440\u0438\u043f\u0442\u044b VISE). \u0422\u043e\u043b\u044c\u043a\u043e \u043e\u0444\u043b\u0430\u0439\u043d-\u043e\u0434\u0438\u043d\u043e\u0447\u043d\u0430\u044f \u0438\u0433\u0440\u0430.\nOff: \u043d\u0435 \u0437\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442\u0441\u044f \u0432\u043e\u043e\u0431\u0449\u0435.
help.Ultrawide|\u0420\u0435\u043d\u0434\u0435\u0440 \u0432 \u0443\u043b\u044c\u0442\u0440\u0430\u0448\u0438\u0440\u043e\u043a\u0438\u0439 \u0440\u0430\u0437\u043c\u0435\u0440 \u0441 \u043f\u0440\u0430\u0432\u0438\u043b\u044c\u043d\u044b\u043c \u043f\u043e\u043b\u0435\u043c \u0437\u0440\u0435\u043d\u0438\u044f \u0438 HUD (\u0431\u0435\u0441\u043f\u043b\u0430\u0442\u043d\u044b\u0439 \u043c\u043e\u0434 \u0441\u043e\u043e\u0431\u0449\u0435\u0441\u0442\u0432\u0430, \u0441\u043a\u0430\u0447\u0438\u0432\u0430\u0435\u0442\u0441\u044f \u043e\u0434\u0438\u043d \u0440\u0430\u0437 \u0443 \u0430\u0432\u0442\u043e\u0440\u0430).\nAuto: \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0440\u0430\u0437\u043c\u0435\u0440 \u044d\u0442\u043e\u0433\u043e \u043c\u043e\u043d\u0438\u0442\u043e\u0440\u0430 (\u0442\u043e\u043b\u044c\u043a\u043e \u0435\u0441\u043b\u0438 \u0448\u0438\u0440\u0435 16:9). Off: 16:9 \u0441 \u0447\u0451\u0440\u043d\u044b\u043c\u0438 \u043f\u043e\u043b\u043e\u0441\u0430\u043c\u0438 \u043f\u043e \u0431\u043e\u043a\u0430\u043c. \u0422\u044f\u0436\u0435\u043b\u0435\u0435, \u0447\u0435\u043c 16:9: \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0439\u0442\u0435 \u0432\u043c\u0435\u0441\u0442\u0435 \u0441 FSR \u0438\u043b\u0438 XeSS.\n\u041c\u043e\u0436\u0435\u0442 \u043b\u043e\u043c\u0430\u0442\u044c \u043a\u0430\u0440\u0442\u0443 \u0432 \u043c\u0435\u043d\u044e \u043f\u0430\u0443\u0437\u044b; \u0435\u0441\u043b\u0438 \u0447\u0442\u043e-\u0442\u043e \u0432\u044b\u0433\u043b\u044f\u0434\u0438\u0442 \u043d\u0435\u0432\u0435\u0440\u043d\u043e, \u043f\u043e\u0441\u0442\u0430\u0432\u044c\u0442\u0435 Off.
help.D_texture_detail|\u0427\u0451\u0442\u043a\u043e\u0441\u0442\u044c \u0442\u0435\u043a\u0441\u0442\u0443\u0440. \u041d\u0438\u0436\u0435 \u2014 \u044d\u043a\u043e\u043d\u043e\u043c\u0438\u0442 \u0432\u0438\u0434\u0435\u043e\u043f\u0430\u043c\u044f\u0442\u044c (\u043a\u0430\u0440\u0442\u044b 8 \u0413\u0411: \u043d\u0430 1 \u0443\u0440\u043e\u0432\u0435\u043d\u044c \u043d\u0438\u0436\u0435).
help.D_texture_streaming_quality|\u041a\u0430\u043a \u0431\u044b\u0441\u0442\u0440\u043e \u0438 \u0432 \u043a\u0430\u043a\u043e\u043c \u043e\u0431\u044a\u0451\u043c\u0435 \u0438\u0433\u0440\u0430 \u043f\u043e\u0434\u0433\u0440\u0443\u0436\u0430\u0435\u0442 \u0442\u0435\u043a\u0441\u0442\u0443\u0440\u044b. \u0412\u044b\u0448\u0435 \u2014 \u043d\u0443\u0436\u043d\u043e \u0431\u043e\u043b\u044c\u0448\u0435 \u0432\u0438\u0434\u0435\u043e\u043f\u0430\u043c\u044f\u0442\u0438 \u0438 \u0441\u043a\u043e\u0440\u043e\u0441\u0442\u0438 \u0434\u0438\u0441\u043a\u0430.
help.D_lod_scale|\u041d\u0430 \u043a\u0430\u043a\u043e\u043c \u0440\u0430\u0441\u0441\u0442\u043e\u044f\u043d\u0438\u0438 \u0437\u0434\u0430\u043d\u0438\u044f \u0438 \u043e\u0431\u044a\u0435\u043a\u0442\u044b \u0441\u043e\u0445\u0440\u0430\u043d\u044f\u044e\u0442 \u043f\u043e\u043b\u043d\u0443\u044e \u0434\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044e. \u041d\u0438\u0436\u0435 \u2014 \u0431\u044b\u0441\u0442\u0440\u0435\u0435 (0.5 = +2\u20133 fps).
help.D_grass_lod|\u041d\u0430 \u043a\u0430\u043a\u043e\u043c \u0440\u0430\u0441\u0441\u0442\u043e\u044f\u043d\u0438\u0438 \u0440\u0438\u0441\u0443\u044e\u0442\u0441\u044f \u0442\u0440\u0430\u0432\u0430 \u0438 \u0440\u0430\u0441\u0442\u0435\u043d\u0438\u044f. \u041d\u0438\u0436\u0435 \u2014 \u0431\u044b\u0441\u0442\u0440\u0435\u0435.
help.D_small_cull_threshold|\u0427\u0435\u043c \u0431\u043e\u043b\u044c\u0448\u0435 \u0447\u0438\u0441\u043b\u043e, \u0442\u0435\u043c \u0440\u0430\u043d\u044c\u0448\u0435 \u043f\u0440\u043e\u043f\u0430\u0434\u0430\u044e\u0442 \u043c\u0435\u043b\u043a\u0438\u0435 \u0434\u0430\u043b\u0451\u043a\u0438\u0435 \u043e\u0431\u044a\u0435\u043a\u0442\u044b (\u0431\u044b\u0441\u0442\u0440\u0435\u0435, \u043d\u043e \u0437\u0430\u043c\u0435\u0442\u043d\u0435\u0435 pop-in). 0: \u0440\u0438\u0441\u0443\u044e\u0442\u0441\u044f \u0432\u0441\u0435.
help.D_directional_shadow_quality|\u0414\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f \u0442\u0435\u043d\u0435\u0439 \u043e\u0442 \u0441\u043e\u043b\u043d\u0446\u0430. \u041d\u0430 ultra \u0441\u0438\u043b\u044c\u043d\u043e \u043d\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442 GPU.
help.D_reflection_quality|\u0414\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f \u043e\u0442\u0440\u0430\u0436\u0435\u043d\u0438\u0439 (\u0432\u043e\u0434\u0430, \u0441\u0442\u0435\u043a\u043b\u043e, \u043c\u0430\u0448\u0438\u043d\u044b).
help.D_global_illumination_quality|\u041a\u0430\u0447\u0435\u0441\u0442\u0432\u043e \u043e\u0442\u0440\u0430\u0436\u0451\u043d\u043d\u043e\u0433\u043e \u0441\u0432\u0435\u0442\u0430. Low \u0431\u044b\u0441\u0442\u0440\u0435\u0435, \u043d\u043e \u043c\u0435\u0440\u0446\u0430\u0435\u0442; medium (\u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0443 Low end) \u2014 \u043d\u0435\u0442. Ultra \u043d\u0435 \u043f\u0440\u0435\u0434\u043b\u0430\u0433\u0430\u0435\u0442\u0441\u044f: \u043e\u043d \u043f\u043e\u043a\u0440\u044b\u0432\u0430\u0435\u0442 \u043e\u0442\u0440\u0430\u0436\u0435\u043d\u0438\u044f \u0446\u0432\u0435\u0442\u043d\u044b\u043c\u0438 \u0442\u043e\u0447\u043a\u0430\u043c\u0438.
help.D_volumetrics_quality|\u0422\u0443\u043c\u0430\u043d, \u043e\u0431\u043b\u0430\u043a\u0430 \u0438 \u043b\u0443\u0447\u0438 \u0441\u0432\u0435\u0442\u0430. \u0421\u0438\u043b\u044c\u043d\u0430\u044f \u043d\u0430\u0433\u0440\u0443\u0437\u043a\u0430 \u043d\u0430 GPU \u043d\u0430 high \u0438 ultra.
help.D_particle_quality|\u0414\u044b\u043c, \u0438\u0441\u043a\u0440\u044b \u0438 \u0432\u0437\u0440\u044b\u0432\u044b.
help.D_hair_gpu_memory_budget|\u0414\u0435\u0442\u0430\u043b\u0438\u0437\u0430\u0446\u0438\u044f \u0432\u043e\u043b\u043e\u0441 \u0438 \u0437\u0430\u043d\u0438\u043c\u0430\u0435\u043c\u0430\u044f \u0438\u043c\u0438 \u0432\u0438\u0434\u0435\u043e\u043f\u0430\u043c\u044f\u0442\u044c.
help.D_rt_directional_shadows|RT-\u0442\u0435\u043d\u0438 \u043e\u0442 \u0441\u043e\u043b\u043d\u0446\u0430 (\u0442\u043e\u043b\u044c\u043a\u043e Series X).
help.D_rt_dynamic_shadows|RT-\u0442\u0435\u043d\u0438 \u043e\u0442 \u0434\u0432\u0438\u0436\u0443\u0449\u0438\u0445\u0441\u044f \u043e\u0431\u044a\u0435\u043a\u0442\u043e\u0432 (\u0442\u043e\u043b\u044c\u043a\u043e Series X). Off \u0431\u044b\u0441\u0442\u0440\u0435\u0435.
help.D_motion_blur|\u0420\u0430\u0437\u043c\u044b\u0442\u0438\u0435 \u0434\u0432\u0438\u0436\u0435\u043d\u0438\u044f \u0432 \u0438\u0433\u0440\u0435. \u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u043e \u043d\u0430 \u043b\u044e\u0431\u043e\u043c \u041f\u041a (Profile = off); On \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0435\u0433\u043e.
help.Vignette|\u0417\u0430\u0442\u0435\u043c\u043d\u0451\u043d\u043d\u044b\u0435 \u043a\u0440\u0430\u044f \u044d\u043a\u0440\u0430\u043d\u0430. \u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u043e \u043d\u0430 \u043b\u044e\u0431\u043e\u043c \u041f\u041a; On \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u0443\u044e \u0432\u0438\u043d\u044c\u0435\u0442\u043a\u0443 \u0438\u0433\u0440\u044b.
help.D_upscaler_sharpening|\u0420\u0435\u0437\u043a\u043e\u0441\u0442\u044c \u043f\u043e\u0441\u043b\u0435 FSR \u0438\u043b\u0438 XeSS. \u0414\u0432\u0438\u0433\u0430\u0439\u0442\u0435 \u043f\u043e\u043b\u0437\u0443\u043d\u043e\u043a \u0448\u0430\u0433\u0430\u043c\u0438 \u043f\u043e 10%: 0% \u2014 \u0432\u044b\u043a\u043b., 100% \u2014 \u043c\u0430\u043a\u0441\u0438\u043c\u0443\u043c. Profile: \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u043e\u0435 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043f\u0440\u043e\u0444\u0438\u043b\u044f.
help.RayTracing|\u0422\u0440\u0430\u0441\u0441\u0438\u0440\u043e\u0432\u043a\u0430 \u043b\u0443\u0447\u0435\u0439 \u0432 \u0438\u0433\u0440\u0435: \u043e\u0441\u0432\u0435\u0449\u0435\u043d\u0438\u0435, \u043e\u0442\u0440\u0430\u0436\u0435\u043d\u0438\u044f \u0438 \u0442\u0435\u043d\u0438. \u042d\u0442\u043e \u043d\u0435 \u0432\u044b\u0431\u043e\u0440 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430: \u043f\u0440\u0438 \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u0438\u0438 \u043e\u0441\u0432\u0435\u0449\u0435\u043d\u0438\u0435 \u0441\u0442\u0430\u043d\u043e\u0432\u0438\u0442\u0441\u044f \u0447\u0451\u0440\u043d\u044b\u043c.\nOn: \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0440\u0435\u0436\u0438\u043c \u0438\u0433\u0440\u044b. Off: \u043f\u0440\u043e\u0444\u0438\u043b\u044c Series S \u2014 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0440\u0435\u0436\u0438\u043c \u0438\u0433\u0440\u044b \u0431\u0435\u0437 \u0442\u0440\u0430\u0441\u0441\u0438\u0440\u043e\u0432\u043a\u0438 \u043b\u0443\u0447\u0435\u0439 (\u0441\u0430\u043c\u044b\u0439 \u0431\u044b\u0441\u0442\u0440\u044b\u0439, \u0447\u0443\u0442\u044c \u043c\u0435\u043d\u044c\u0448\u0435 \u0434\u0435\u0442\u0430\u043b\u0435\u0439).\nProfile: On \u043f\u0440\u0438 High end (Series X), Off \u043f\u0440\u0438 Low end (Series S).
help.CrashData|\u0422\u043e\u043b\u044c\u043a\u043e \u043a\u043e\u0433\u0434\u0430 \u0438\u0433\u0440\u0430 \u0432\u044b\u043b\u0435\u0442\u0430\u0435\u0442 ('device removed'): \u0434\u0440\u0430\u0439\u0432\u0435\u0440 \u0437\u0430\u043f\u043e\u043c\u0438\u043d\u0430\u0435\u0442, \u0447\u0442\u043e \u0434\u0435\u043b\u0430\u043b\u0430 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u0430, \u043f\u043e\u044d\u0442\u043e\u043c\u0443 \u0432 \u043b\u043e\u0433\u0435 \u0443\u043a\u0430\u0437\u0430\u043d \u0448\u0435\u0439\u0434\u0435\u0440, \u0432\u044b\u0437\u0432\u0430\u0432\u0448\u0438\u0439 \u0441\u0431\u043e\u0439. \u041d\u0435\u043c\u043d\u043e\u0433\u043e \u043c\u0435\u0434\u043b\u0435\u043d\u043d\u0435\u0435. \u0412\u043a\u043b\u044e\u0447\u0438\u0442\u0435, \u0438\u0433\u0440\u0430\u0439\u0442\u0435 \u0434\u043e \u0432\u044b\u043b\u0435\u0442\u0430, \u0437\u0430\u0442\u0435\u043c \u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b > \u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u043b\u043e\u0433\u0438 \u0438 \u043e\u0442\u043f\u0440\u0430\u0432\u044c\u0442\u0435 zip.
help.Hdr|\u041a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 HDR10 \u043d\u0430 HDR-\u043c\u043e\u043d\u0438\u0442\u043e\u0440\u0435. \u0421\u043d\u0430\u0447\u0430\u043b\u0430 \u0432\u043a\u043b\u044e\u0447\u0438\u0442\u0435 HDR \u0432 Windows (\u041f\u0430\u0440\u0430\u043c\u0435\u0442\u0440\u044b > \u0421\u0438\u0441\u0442\u0435\u043c\u0430 > \u0414\u0438\u0441\u043f\u043b\u0435\u0439 > \u0418\u0441\u043f\u043e\u043b\u044c\u0437\u043e\u0432\u0430\u0442\u044c HDR); \u0431\u0435\u0437 \u044d\u0442\u043e\u0433\u043e \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u043e\u0441\u0442\u0430\u0451\u0442\u0441\u044f SDR.\n\u041c\u0435\u043d\u044e \u0438 HUD \u0434\u0435\u0440\u0436\u0430\u0442\u0441\u044f \u043d\u0430 200 \u043d\u0438\u0442 (Advanced: JAXE_HDR_PAPER_WHITE=80..500). \u0413\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432 \u0441 \u043d\u0438\u043c \u0440\u0430\u0431\u043e\u0442\u0430\u0435\u0442.
help.FirstPerson|\u0421\u0442\u0430\u0440\u0442 \u0441 \u0432\u0438\u0434\u043e\u043c \u043e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430 (\u043a\u0430\u043c\u0435\u0440\u0430 \u043d\u0430 \u0443\u0440\u043e\u0432\u043d\u0435 \u0433\u043b\u0430\u0437 \u043f\u0435\u0440\u0441\u043e\u043d\u0430\u0436\u0430). \u0412 \u0438\u0433\u0440\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0435\u0442\u0441\u044f \u043a\u043b\u0430\u0432\u0438\u0448\u0435\u0439 V (\u043a\u0430\u043c\u0435\u0440\u0430: \u0431\u043b\u0438\u0437\u043a\u043e, \u0434\u0430\u043b\u0435\u043a\u043e, \u043e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430) \u0438\u043b\u0438 \u043c\u0435\u043d\u044e F10.
help.Prompts|\u041a\u0430\u043a\u0438\u0435 \u0437\u043d\u0430\u0447\u043a\u0438 \u043a\u043d\u043e\u043f\u043e\u043a \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u0438\u0433\u0440\u0430. Auto: \u0441\u0438\u043c\u0432\u043e\u043b\u044b PlayStation \u043f\u0440\u0438 \u043f\u043e\u0434\u043a\u043b\u044e\u0447\u0451\u043d\u043d\u043e\u043c DualSense/DualShock, \u043a\u043b\u0430\u0432\u0438\u0448\u0438 \u043f\u0440\u0438 Mouse and keyboard, \u0438\u043d\u0430\u0447\u0435 Xbox. \u041f\u0440\u0438\u043c\u0435\u043d\u044f\u0435\u0442\u0441\u044f \u043f\u0440\u0438 \u0441\u043b\u0435\u0434\u0443\u044e\u0449\u0435\u043c \u0437\u0430\u043f\u0443\u0441\u043a\u0435.
help.Intro|Skip: \u0441\u0440\u0430\u0437\u0443 \u0432 \u0438\u0433\u0440\u0443, \u043c\u0438\u043d\u0443\u044f \u0441\u0442\u0430\u0440\u0442\u043e\u0432\u044b\u0435 \u0440\u043e\u043b\u0438\u043a\u0438. Play: \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u0438\u0445.
help.Ultimate|On: \u0438\u0433\u0440\u0430 \u043f\u043e\u043b\u0443\u0447\u0430\u0435\u0442 \u043a\u043e\u043d\u0442\u0435\u043d\u0442 \u0438\u0437\u0434\u0430\u043d\u0438\u044f Ultimate (\u0443\u043b\u0443\u0447\u0448\u0435\u043d\u0438\u0435 Ultimate \u0438 \u0435\u0433\u043e \u0434\u043e\u043f\u043e\u043b\u043d\u0438\u0442\u0435\u043b\u044c\u043d\u044b\u0439 \u043f\u0430\u043a\u0435\u0442; \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f, \u0441\u0434\u0435\u043b\u0430\u043d\u043d\u044b\u0435 \u0441 \u043d\u0438\u043c\u0438, \u0442\u0440\u0435\u0431\u0443\u044e\u0442 \u0438\u0445). Off: \u0442\u043e\u043b\u044c\u043a\u043e \u0441\u0442\u0430\u043d\u0434\u0430\u0440\u0442\u043d\u043e\u0435 \u0438\u0437\u0434\u0430\u043d\u0438\u0435.
help.StreamBudget|\u0421\u043a\u043e\u043b\u044c\u043a\u043e \u043f\u0430\u043c\u044f\u0442\u0438 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b \u0438\u0433\u0440\u0430 \u043e\u0442\u0432\u043e\u0434\u0438\u0442 \u043f\u043e\u0434 \u0441\u0442\u0440\u0438\u043c\u0438\u043d\u0433 \u0442\u0435\u043a\u0441\u0442\u0443\u0440 \u0438 \u0437\u0434\u0430\u043d\u0438\u0439. Auto: \u043d\u0430 \u043a\u0430\u0440\u0442\u0430\u0445 \u043e\u0442 10 \u0413\u0411 \u0443\u043f\u0440\u0430\u0432\u043b\u044f\u0435\u0442\u0441\u044f \u0432\u043e \u0432\u0440\u0435\u043c\u044f \u0438\u0433\u0440\u044b \u0441 \u0437\u0430\u043f\u0430\u0441\u043e\u043c 2 \u0413\u0411 \u043e\u0442 \u0431\u044b\u0441\u0442\u0440\u043e\u0433\u043e \u0440\u0430\u0437\u043c\u0435\u0440\u0430 (3600 \u041c\u0411 Series X, 2000 \u041c\u0411 Series S); \u043d\u0430 \u043a\u0430\u0440\u0442\u0430\u0445 \u0434\u043e 10 \u0413\u0411 (\u043d\u0430\u043f\u0440\u0438\u043c\u0435\u0440, 8 \u0413\u0411) \u0434\u0435\u0440\u0436\u0438\u0442 \u0444\u0438\u043a\u0441\u0438\u0440\u043e\u0432\u0430\u043d\u043d\u044b\u0439 \u043f\u0443\u043b (2000 \u041c\u0411 Series S / Low end, \u043b\u0438\u0431\u043e \u0434\u043e \u0442\u0440\u0435\u0442\u0438 \u043a\u0430\u0440\u0442\u044b \u0432 Series X). \u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u0448\u0430\u0433 100 \u041c\u0411 (1600\u20136000 \u041c\u0411) \u0434\u043b\u044f \u0440\u0443\u0447\u043d\u043e\u0439 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438. \u0420\u0430\u0437\u043c\u044b\u0442\u044b\u0435 \u0438\u043b\u0438 \u0437\u0430\u043f\u043e\u0437\u0434\u0430\u043b\u044b\u0435 \u0437\u0435\u043c\u043b\u044f/\u0441\u0442\u0435\u043d\u044b: \u0432\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u0431\u043e\u043b\u044c\u0448\u0435. \u0427\u0430\u0441\u0442\u043e\u0442\u0430 \u043a\u0430\u0434\u0440\u043e\u0432 \u043f\u0430\u0434\u0430\u0435\u0442 \u0432\u0434\u0432\u043e\u0435 \u0447\u0435\u0440\u0435\u0437 \u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u043c\u0438\u043d\u0443\u0442: \u0432\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u043c\u0435\u043d\u044c\u0448\u0435.
help.Mods|On: \u043a\u0430\u0436\u0434\u044b\u0439 \u043c\u043e\u0434 .dll \u0438 .asi \u0438\u0437 \u043f\u0430\u043f\u043a\u0438 mods (\u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u044b > \u041e\u0442\u043a\u0440\u044b\u0442\u044c \u043f\u0430\u043f\u043a\u0443 \u043c\u043e\u0434\u043e\u0432) \u0437\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442\u0441\u044f \u043f\u0440\u0438 \u0437\u0430\u043f\u0443\u0441\u043a\u0435 \u0438\u0433\u0440\u044b, \u0442\u0430\u043a \u0447\u0442\u043e \u043c\u043e\u0434\u0430\u043c\u0438 \u043c\u043e\u0436\u043d\u043e \u0434\u0435\u043b\u0438\u0442\u044c\u0441\u044f \u0431\u0435\u0437 \u043e\u0442\u0434\u0435\u043b\u044c\u043d\u043e\u0439 \u0441\u0431\u043e\u0440\u043a\u0438. Off: \u043d\u0438\u0447\u0435\u0433\u043e \u043d\u0435 \u0437\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442\u0441\u044f (\u0447\u0442\u043e\u0431\u044b \u043f\u0440\u043e\u0432\u0435\u0440\u0438\u0442\u044c, \u043d\u0435 \u0432\u0438\u043d\u043e\u0432\u0430\u0442 \u043b\u0438 \u043c\u043e\u0434).
help.D_exposure|\u042f\u0440\u043a\u043e\u0441\u0442\u044c \u0433\u043e\u0442\u043e\u0432\u043e\u0439 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0438 \u0432 \u0441\u0442\u0443\u043f\u0435\u043d\u044f\u0445 (EV): \u043d\u0438\u0436\u0435 0 \u2014 \u0442\u0435\u043c\u043d\u0435\u0435, \u0432\u044b\u0448\u0435 0 \u2014 \u044f\u0440\u0447\u0435. \u0414\u0432\u0438\u0433\u0430\u0439\u0442\u0435 \u043f\u043e\u043b\u0437\u0443\u043d\u043e\u043a \u0448\u0430\u0433\u0430\u043c\u0438 \u043f\u043e 0.25 EV (\u043e\u0442 -1.00 \u0434\u043e +1.00). Profile: \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u043e\u0435 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043f\u0440\u043e\u0444\u0438\u043b\u044f. \u0422\u0430\u043a\u0436\u0435 \u043c\u0435\u043d\u044f\u0435\u0442\u0441\u044f \u0432 \u0438\u0433\u0440\u0435 (F10 > Picture).
help.Extra|\u0414\u043b\u044f \u0442\u0435\u0441\u0442\u043e\u0432: \u043f\u0430\u0440\u044b \u041a\u041b\u042e\u0427=\u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u0447\u0435\u0440\u0435\u0437 ';' (\u0442\u043e\u043b\u044c\u043a\u043e \u0438\u043c\u0435\u043d\u0430 JAXE_), \u043f\u0440\u0438\u043c\u0435\u043d\u044f\u044e\u0442\u0441\u044f \u043f\u043e\u0441\u043b\u0435\u0434\u043d\u0438\u043c\u0438 \u043f\u043e\u0432\u0435\u0440\u0445 \u0432\u0441\u0435\u0433\u043e \u0432\u044b\u0448\u0435. \u041e\u0441\u0442\u0430\u0432\u044c\u0442\u0435 \u043f\u0443\u0441\u0442\u044b\u043c, \u0435\u0441\u043b\u0438 \u043d\u0435 \u0437\u043d\u0430\u0435\u0442\u0435, \u0447\u0442\u043e \u0441\u044e\u0434\u0430 \u0432\u0432\u043e\u0434\u0438\u0442\u044c. \u0412\u0432\u043e\u0434 \u0438\u043c\u0435\u043d\u0438 JAXE_ \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438; \u043a\u043d\u043e\u043f\u043a\u0430 \u00ab\u041a\u043b\u044e\u0447\u0438\u00bb \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u0438\u0445 \u0432\u0441\u0435.
tool.Compile Shaders|\u041a\u043e\u043c\u043f\u0438\u043b\u044f\u0446\u0438\u044f \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432
tooldesc.Compile Shaders|\u041a\u043e\u043c\u043f\u0438\u043b\u0438\u0440\u0443\u0435\u0442 \u0441\u0435\u0439\u0447\u0430\u0441 \u0432\u0441\u0435 \u0448\u0435\u0439\u0434\u0435\u0440\u044b, \u043a\u043e\u0442\u043e\u0440\u044b\u0435 \u0432\u0441\u0442\u0440\u0435\u0447\u0430\u043b\u0430 \u0438\u0433\u0440\u0430, \u043d\u0430 \u0432\u0441\u0435\u0445 \u044f\u0434\u0440\u0430\u0445 CPU, \u0432 \u043e\u043a\u043d\u0435 \u0441 \u043f\u0440\u043e\u0433\u0440\u0435\u0441\u0441\u043e\u043c (\u0432 \u043f\u0435\u0440\u0432\u044b\u0439 \u0440\u0430\u0437 \u044d\u0442\u043e \u0437\u0430\u043d\u0438\u043c\u0430\u0435\u0442 10\u201330 \u043c\u0438\u043d\u0443\u0442). \u041f\u043e\u0441\u043b\u0435 \u044d\u0442\u043e\u0433\u043e \u0438\u0433\u0440\u0430 \u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442\u0441\u044f \u0431\u0435\u0437 \u043a\u043e\u043c\u043f\u0438\u043b\u044f\u0446\u0438\u0438.
tool.Save Logs|\u0421\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u043b\u043e\u0433\u0438
tooldesc.Save Logs|\u0421\u043a\u043b\u0430\u0434\u044b\u0432\u0430\u0435\u0442 \u0441\u0432\u0435\u0436\u0438\u0435 \u043b\u043e\u0433\u0438 \u0438 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0432 \u043e\u0434\u0438\u043d zip \u043d\u0430 \u0440\u0430\u0431\u043e\u0447\u0435\u043c \u0441\u0442\u043e\u043b\u0435 \u2014 \u0434\u043b\u044f \u0431\u0430\u0433-\u0440\u0435\u043f\u043e\u0440\u0442\u0430.
tool.Reset Game Settings|\u0421\u0431\u0440\u043e\u0441 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a \u0438\u0433\u0440\u044b
tooldesc.Reset Game Settings|\u0412\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0432\u043d\u0443\u0442\u0440\u0438\u0438\u0433\u0440\u043e\u0432\u044b\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 (F10) \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e. \u0412\u044b\u0431\u043e\u0440 \u0432 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0435 \u0441\u043e\u0445\u0440\u0430\u043d\u044f\u0435\u0442\u0441\u044f.
tool.Fix Shaders|\u0418\u0441\u043f\u0440\u0430\u0432\u0438\u0442\u044c \u0448\u0435\u0439\u0434\u0435\u0440\u044b
tooldesc.Fix Shaders|\u041e\u0442\u043a\u043b\u0430\u0434\u044b\u0432\u0430\u0435\u0442 \u043a\u044d\u0448 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 \u0432 \u0441\u0442\u043e\u0440\u043e\u043d\u0443, \u0435\u0441\u043b\u0438 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u0432\u044b\u0433\u043b\u044f\u0434\u0438\u0442 \u0441\u043b\u043e\u043c\u0430\u043d\u043d\u043e\u0439 \u0438\u043b\u0438 \u0438\u0433\u0440\u0430 \u0432\u044b\u043b\u0435\u0442\u0430\u0435\u0442 \u043f\u0440\u0438 \u0437\u0430\u0433\u0440\u0443\u0437\u043a\u0435. \u0421\u043b\u0435\u0434\u0443\u044e\u0449\u0438\u0439 \u0437\u0430\u043f\u0443\u0441\u043a \u043a\u043e\u043c\u043f\u0438\u043b\u0438\u0440\u0443\u0435\u0442 \u0432\u0441\u0451 \u0437\u0430\u043d\u043e\u0432\u043e.
tool.Shader Cache Folder|\u041f\u0430\u043f\u043a\u0430 \u043a\u044d\u0448\u0430 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432
tooldesc.Shader Cache Folder|\u0413\u0434\u0435 \u0445\u0440\u0430\u043d\u044f\u0442\u0441\u044f \u0441\u043a\u043e\u043c\u043f\u0438\u043b\u0438\u0440\u043e\u0432\u0430\u043d\u043d\u044b\u0435 \u0448\u0435\u0439\u0434\u0435\u0440\u044b (\u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u0413\u0411). \u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e: %LOCALAPPDATA%\\jaxe\\cache \u043d\u0430 \u0434\u0438\u0441\u043a\u0435 C:. \u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u043f\u0430\u043f\u043a\u0443 \u043d\u0430 \u0434\u0440\u0443\u0433\u043e\u043c \u0434\u0438\u0441\u043a\u0435, \u0447\u0442\u043e\u0431\u044b \u043f\u0435\u0440\u0435\u043d\u0435\u0441\u0442\u0438 \u043a\u044d\u0448 \u0442\u0443\u0434\u0430; \u043e\u043d \u043f\u0435\u0440\u0435\u043d\u043e\u0441\u0438\u0442\u0441\u044f, \u043d\u0438\u0447\u0435\u0433\u043e \u043d\u0435 \u043a\u043e\u043c\u043f\u0438\u043b\u0438\u0440\u0443\u0435\u0442\u0441\u044f \u0437\u0430\u043d\u043e\u0432\u043e.
tool.Import Save Folder|\u0418\u043c\u043f\u043e\u0440\u0442 \u043f\u0430\u043f\u043a\u0438 \u0441\u0435\u0439\u0432\u043e\u0432
tooldesc.Import Save Folder|\u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u043f\u0430\u043f\u043a\u0443 (\u043d\u0435 \u0430\u0440\u0445\u0438\u0432) \u0441 \u0432\u0430\u0448\u0438\u043c \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435\u043c: \u043f\u0430\u043f\u043a\u0438 SARC0000~... \u0438\u043b\u0438 \u043f\u0430\u043f\u043a\u0443 \u0432\u044b\u0448\u0435 \u043d\u0438\u0445 (\u043f\u043e\u0434\u043e\u0439\u0434\u0451\u0442 \u043f\u0430\u043f\u043a\u0430 data \u0446\u0435\u043b\u043e\u0439 \u0441\u0442\u0430\u0440\u043e\u0439 \u0443\u0441\u0442\u0430\u043d\u043e\u0432\u043a\u0438). \u0422\u0435\u043a\u0443\u0449\u0435\u0435 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435 \u0441\u043d\u0430\u0447\u0430\u043b\u0430 \u043a\u043e\u043f\u0438\u0440\u0443\u0435\u0442\u0441\u044f \u0432 \u0440\u0435\u0437\u0435\u0440\u0432.
tool.Import Save|\u0418\u043c\u043f\u043e\u0440\u0442 \u0441\u0435\u0439\u0432\u0430
tooldesc.Import Save|\u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 zip \u0441 \u0432\u0430\u0448\u0438\u043c \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435\u043c (\u043f\u0430\u043f\u043a\u0438 SARC0000~... \u043d\u0430 \u043b\u044e\u0431\u043e\u0439 \u0433\u043b\u0443\u0431\u0438\u043d\u0435) \u0438\u043b\u0438 jaxe.exe \u0434\u0440\u0443\u0433\u043e\u0439 \u0443\u0441\u0442\u0430\u043d\u043e\u0432\u043a\u0438, \u0447\u0442\u043e\u0431\u044b \u0441\u043a\u043e\u043f\u0438\u0440\u043e\u0432\u0430\u0442\u044c \u0435\u0451 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435. \u0422\u0435\u043a\u0443\u0449\u0435\u0435 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435 \u0441\u043d\u0430\u0447\u0430\u043b\u0430 \u043a\u043e\u043f\u0438\u0440\u0443\u0435\u0442\u0441\u044f \u0432 \u0440\u0435\u0437\u0435\u0440\u0432.
tool.Reset All Settings|\u0421\u0431\u0440\u043e\u0441 \u0432\u0441\u0435\u0445 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a
tooldesc.Reset All Settings|\u0412\u0441\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u044e\u0442\u0441\u044f \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e (\u043f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b, \u043f\u0430\u043f\u043a\u0430 \u043a\u044d\u0448\u0430 \u0438 \u0442\u0435\u043c\u0430 \u0441\u043e\u0445\u0440\u0430\u043d\u044f\u044e\u0442\u0441\u044f). \u0412 \u0438\u0433\u0440\u0435 F10 > Controls > Reset \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0438 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0438\u0433\u0440\u044b.
tool.Load Save Preset|\u0413\u043e\u0442\u043e\u0432\u044b\u0435 \u0441\u0435\u0439\u0432\u044b
tooldesc.Load Save Preset|\u041d\u0430\u0447\u043d\u0438\u0442\u0435 \u0441 \u043e\u0434\u043d\u043e\u0433\u043e \u0438\u0437 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0439, \u043f\u043e\u0441\u0442\u0430\u0432\u043b\u044f\u0435\u043c\u044b\u0445 \u0441 jaxe (saves\\presets): \u0434\u0432\u0430 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f \u043d\u0430\u0447\u0430\u043b\u0430 \u0438\u0441\u0442\u043e\u0440\u0438\u0438, \u043d\u0430 70% \u0438\u043b\u0438 \u043d\u0430 100%. \u0422\u0435\u043a\u0443\u0449\u0435\u0435 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0435 \u0441\u043d\u0430\u0447\u0430\u043b\u0430 \u043a\u043e\u043f\u0438\u0440\u0443\u0435\u0442\u0441\u044f \u0432 \u0440\u0435\u0437\u0435\u0440\u0432.
tool.Open Mods Folder|\u041e\u0442\u043a\u0440\u044b\u0442\u044c \u043f\u0430\u043f\u043a\u0443 \u043c\u043e\u0434\u043e\u0432
tooldesc.Open Mods Folder|\u041c\u043e\u0434\u044b: \u043f\u043e\u043b\u043e\u0436\u0438\u0442\u0435 \u0441\u044e\u0434\u0430 .dll \u0438\u043b\u0438 .asi \u043c\u043e\u0434\u0430; \u043e\u043d \u0437\u0430\u0433\u0440\u0443\u0437\u0438\u0442\u0441\u044f \u043f\u0440\u0438 \u0441\u043b\u0435\u0434\u0443\u044e\u0449\u0435\u043c \u0437\u0430\u043f\u0443\u0441\u043a\u0435 \u0438\u0433\u0440\u044b (\u0421\u0438\u0441\u0442\u0435\u043c\u0430 > \u041c\u043e\u0434\u044b \u043e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0432\u0441\u0435). \u0414\u0435\u043b\u0438\u0442\u0435\u0441\u044c \u043c\u043e\u0434\u0430\u043c\u0438 \u0432 \u0432\u0438\u0434\u0435 \u044d\u0442\u0438\u0445 \u0444\u0430\u0439\u043b\u043e\u0432.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames \u2014 \u044d\u0442\u043e \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u0430\u044f \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432 \u0433\u0440\u0430\u0444\u0438\u0447\u0435\u0441\u043a\u043e\u0433\u043e \u0434\u0440\u0430\u0439\u0432\u0435\u0440\u0430: \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442\u0441\u044f \u0442\u043e\u043b\u044c\u043a\u043e \u0432 AMD Software (Adrenalin) (Gaming > Graphics > AMD Fluid Motion Frames). \u042d\u0442\u0430 \u043a\u043d\u043e\u043f\u043a\u0430 \u043e\u0442\u043a\u0440\u044b\u0432\u0430\u0435\u0442 AMD Software. \u041f\u043e\u043a\u0430 \u043e\u043d\u0430 \u0432\u043a\u043b\u044e\u0447\u0435\u043d\u0430, \u0432\u044b\u043a\u043b\u044e\u0447\u0438\u0442\u0435 \u0437\u0434\u0435\u0441\u044c Frame generation (\u0434\u0432\u0430 \u0433\u0435\u043d\u0435\u0440\u0430\u0442\u043e\u0440\u0430 \u0441\u0440\u0430\u0437\u0443 \u0441\u043c\u0430\u0437\u044b\u0432\u0430\u044e\u0442 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0443).
tool.Open Logs|\u041e\u0442\u043a\u0440\u044b\u0442\u044c \u043b\u043e\u0433\u0438
tooldesc.Open Logs|\u041a\u0430\u0436\u0434\u044b\u0439 \u0437\u0430\u043f\u0443\u0441\u043a \u043f\u0438\u0448\u0435\u0442 \u043b\u043e\u0433 \u0438 \u0442\u043e\u0447\u043d\u044b\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438, \u0441 \u043a\u043e\u0442\u043e\u0440\u044b\u043c\u0438 \u043e\u043d \u0448\u0451\u043b. \u041f\u0440\u0438\u043a\u043b\u0430\u0434\u044b\u0432\u0430\u0439\u0442\u0435 \u0438\u0445, \u043a\u043e\u0433\u0434\u0430 \u0441\u043e\u043e\u0431\u0449\u0430\u0435\u0442\u0435 \u043e \u043f\u0440\u043e\u0431\u043b\u0435\u043c\u0435.
tool.Get XeSS|\u0421\u043a\u0430\u0447\u0430\u0442\u044c XeSS
tooldesc.Get XeSS|\u0421\u043a\u0430\u0447\u0438\u0432\u0430\u0435\u0442 \u0438 \u0443\u0441\u0442\u0430\u043d\u0430\u0432\u043b\u0438\u0432\u0430\u0435\u0442 Intel XeSS (\u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440 \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432) \u0438\u0437 \u043e\u0444\u0438\u0446\u0438\u0430\u043b\u044c\u043d\u043e\u0433\u043e \u0440\u0435\u043b\u0438\u0437\u0430 Intel, \u043e\u043a\u043e\u043b\u043e 60 \u041c\u0411. \u042d\u0442\u043e \u0442\u0430\u043a\u0436\u0435 \u043f\u0440\u043e\u0438\u0441\u0445\u043e\u0434\u0438\u0442 \u0441\u0430\u043c\u043e \u043f\u0440\u0438 \u043f\u0435\u0440\u0432\u043e\u043c \u0432\u044b\u0431\u043e\u0440\u0435 XeSS.
tool.Get ANR FG|\u0421\u043a\u0430\u0447\u0430\u0442\u044c ANR FG
tooldesc.Get ANR FG|\u0421\u043a\u0430\u0447\u0438\u0432\u0430\u0435\u0442 \u0438 \u0443\u0441\u0442\u0430\u043d\u0430\u0432\u043b\u0438\u0432\u0430\u0435\u0442 Apex Neural Rendering FG (V.B20) \u0438\u0437 \u0440\u0435\u043b\u0438\u0437\u0430 \u043d\u0430 GitHub \u0432 bin\\OptiScaler\\custom. \u042d\u0442\u043e \u0442\u0430\u043a\u0436\u0435 \u043f\u0440\u043e\u0438\u0441\u0445\u043e\u0434\u0438\u0442 \u0441\u0430\u043c\u043e \u043f\u0440\u0438 \u043f\u0435\u0440\u0432\u043e\u043c \u0432\u044b\u0431\u043e\u0440\u0435 ANR.
tool.Open VISE Scripts Folder|\u041e\u0442\u043a\u0440\u044b\u0442\u044c \u0441\u043a\u0440\u0438\u043f\u0442\u044b VISE
tooldesc.Open VISE Scripts Folder|Luau-\u043c\u043e\u0434\u044b VISE (.luau): \u043a\u043b\u0430\u0434\u0438\u0442\u0435 \u0438\u0445 \u0441\u044e\u0434\u0430; \u043e\u043d\u0438 \u0437\u0430\u0433\u0440\u0443\u0436\u0430\u044e\u0442\u0441\u044f \u043f\u0440\u0438 \u0432\u043a\u043b\u044e\u0447\u0451\u043d\u043d\u043e\u043c \u043c\u043e\u0434-\u043c\u0435\u043d\u044e (\u0421\u0438\u0441\u0442\u0435\u043c\u0430 > \u041c\u043e\u0434-\u043c\u0435\u043d\u044e).
tool.Export Settings|\u042d\u043a\u0441\u043f\u043e\u0440\u0442 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a
tooldesc.Export Settings|\u0421\u043e\u0445\u0440\u0430\u043d\u044f\u0435\u0442 \u0432\u0441\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u0432 \u0444\u0430\u0439\u043b (\u0447\u0442\u043e\u0431\u044b \u0441\u043e\u0445\u0440\u0430\u043d\u0438\u0442\u044c \u0438\u0445, \u043f\u0435\u0440\u0435\u043d\u0435\u0441\u0442\u0438 \u043d\u0430 \u0434\u0440\u0443\u0433\u043e\u0439 \u041f\u041a \u0438\u043b\u0438 \u043f\u043e\u0434\u0435\u043b\u0438\u0442\u044c\u0441\u044f). \u041f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b \u043d\u0435 \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442\u0441\u044f; \u043f\u0430\u043f\u043a\u0430 \u043a\u044d\u0448\u0430 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 \u0442\u043e\u0436\u0435.
tool.Import Settings|\u0418\u043c\u043f\u043e\u0440\u0442 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a
tooldesc.Import Settings|\u0417\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u0438\u0437 \u044d\u043a\u0441\u043f\u043e\u0440\u0442\u0438\u0440\u043e\u0432\u0430\u043d\u043d\u043e\u0433\u043e \u0444\u0430\u0439\u043b\u0430. \u0412\u0430\u0448\u0430 \u043f\u0430\u043f\u043a\u0430 \u0438\u0433\u0440\u044b, \u043f\u0430\u043f\u043a\u0430 \u043a\u044d\u0448\u0430 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 \u0438 \u0440\u0430\u0441\u0448\u0438\u0440\u0435\u043d\u043d\u044b\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 \u043e\u0441\u0442\u0430\u044e\u0442\u0441\u044f \u043a\u0430\u043a \u0435\u0441\u0442\u044c.
tool.Check Updates|\u041f\u0440\u043e\u0432\u0435\u0440\u0438\u0442\u044c \u043e\u0431\u043d\u043e\u0432\u043b\u0435\u043d\u0438\u044f
tooldesc.Check Updates|\u0418\u0449\u0435\u0442 \u0431\u043e\u043b\u0435\u0435 \u043d\u043e\u0432\u044b\u0439 \u0440\u0435\u043b\u0438\u0437. \u0412\u0430\u0448\u0438 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438, \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f, \u043a\u044d\u0448 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 \u0438 \u043b\u043e\u0433\u0438 \u043e\u0441\u0442\u0430\u044e\u0442\u0441\u044f. \u041f\u0440\u0438\u043c\u0435\u0447\u0430\u043d\u0438\u0435: \u043f\u0440\u0438 \u043e\u0431\u043d\u043e\u0432\u043b\u0435\u043d\u0438\u0438 jaxe.ps1 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0438\u0441\u044b\u0432\u0430\u0435\u0442\u0441\u044f \u0441\u0442\u0430\u043d\u0434\u0430\u0440\u0442\u043d\u044b\u043c \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u043e\u043c, \u043f\u043e\u044d\u0442\u043e\u043c\u0443 \u0441\u0434\u0435\u043b\u0430\u0439\u0442\u0435 \u0440\u0435\u0437\u0435\u0440\u0432\u043d\u0443\u044e \u043a\u043e\u043f\u0438\u044e \u0438\u043b\u0438 \u043f\u0435\u0440\u0435\u0443\u0441\u0442\u0430\u043d\u043e\u0432\u0438\u0442\u0435 jaxe+ \u043f\u043e\u0441\u043b\u0435 \u043e\u0431\u043d\u043e\u0432\u043b\u0435\u043d\u0438\u044f.
ctl.note|\u0420\u0430\u0441\u043a\u043b\u0430\u0434\u043a\u0430 \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e (v2026.12.09.2) \u0434\u043b\u044f \u0440\u0430\u0441\u043a\u043b\u0430\u0434\u043a\u0438 \u0433\u0435\u0439\u043c\u043f\u0430\u0434\u0430 1/3. \u041f\u0435\u0440\u0435\u043d\u0430\u0437\u043d\u0430\u0447\u0430\u0439\u0442\u0435 \u043f\u0440\u044f\u043c\u043e \u0432 \u0438\u0433\u0440\u0435 \u0447\u0435\u0440\u0435\u0437 F10 -> Controls (F10 -> Controls -> Reset \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u044f \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e) \u0438\u043b\u0438 \u043f\u0440\u0430\u0432\u044c\u0442\u0435 bin\\bindings.ini (\u043a\u043b\u0430\u0432\u0438\u0448\u0438 \u0447\u0435\u0440\u0435\u0437 \u0437\u0430\u043f\u044f\u0442\u0443\u044e).
ctl.noBindings|bindings.ini \u0435\u0449\u0451 \u043d\u0435 \u0441\u043e\u0437\u0434\u0430\u043d. \u041e\u043d \u043f\u043e\u044f\u0432\u043b\u044f\u0435\u0442\u0441\u044f \u0432 \u043f\u0430\u043f\u043a\u0435 bin, \u043a\u043e\u0433\u0434\u0430 \u0432\u044b \u043c\u0435\u043d\u044f\u0435\u0442\u0435 \u043a\u043b\u0430\u0432\u0438\u0448\u0443 \u0432 \u0438\u0433\u0440\u0435 (F10 > Controls) \u0438\u043b\u0438 \u043f\u043e\u0441\u043b\u0435 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u0437\u0430\u043f\u0443\u0441\u043a\u0430 \u0438\u0433\u0440\u044b \u0441 \u044d\u0442\u043e\u0439 \u0432\u0435\u0440\u0441\u0438\u0435\u0439.
sw.title|\u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 - \u0441\u043f\u0440\u0430\u0432\u043e\u0447\u043d\u0438\u043a JAXE_
sw.note|\u0420\u0430\u0441\u0448\u0438\u0440\u0435\u043d\u043d\u044b\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 \u2014 \u044d\u0442\u043e \u043f\u0430\u0440\u044b \u041a\u041b\u042e\u0427=\u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u0447\u0435\u0440\u0435\u0437 ';' (\u0442\u043e\u043b\u044c\u043a\u043e \u0438\u043c\u0435\u043d\u0430 JAXE_), \u043f\u0440\u0438\u043c\u0435\u043d\u044f\u0435\u043c\u044b\u0435 \u043f\u043e\u0441\u043b\u0435\u0434\u043d\u0438\u043c\u0438 \u043f\u043e\u0432\u0435\u0440\u0445 \u0432\u0441\u0435\u0433\u043e \u043e\u0441\u0442\u0430\u043b\u044c\u043d\u043e\u0433\u043e. \u00ab\u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e\u00bb \u2014 \u0442\u043e, \u0447\u0442\u043e \u043b\u0430\u0443\u043d\u0447\u0435\u0440 \u0437\u0430\u0434\u0430\u0451\u0442, \u043a\u043e\u0433\u0434\u0430 \u0432\u0441\u0435 \u043f\u0430\u0440\u0430\u043c\u0435\u0442\u0440\u044b \u0441\u0442\u043e\u044f\u0442 \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e; \u00ab\u0410\u043a\u0442\u0438\u0432\u043d\u043e\u0435\u00bb \u2014 \u0442\u043e, \u0447\u0442\u043e \u0441\u043b\u0435\u0434\u0443\u044e\u0449\u0438\u0439 \u0437\u0430\u043f\u0443\u0441\u043a \u0437\u0430\u0434\u0430\u0441\u0442 \u0441 \u0432\u0430\u0448\u0438\u043c \u0432\u044b\u0431\u043e\u0440\u043e\u043c (\u043e\u0442\u043b\u0438\u0447\u0430\u044e\u0449\u0435\u0435\u0441\u044f \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043f\u043e\u043a\u0430\u0437\u0430\u043d\u043e \u0430\u043a\u0446\u0435\u043d\u0442\u043d\u044b\u043c \u0446\u0432\u0435\u0442\u043e\u043c). \u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u0441\u0442\u0440\u043e\u043a\u0443, \u0438\u0437\u043c\u0435\u043d\u0438\u0442\u0435 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u0438 \u043d\u0430\u0436\u043c\u0438\u0442\u0435 \u00ab\u0412\u0441\u0442\u0430\u0432\u0438\u0442\u044c\u00bb.
sw.colName|\u0418\u043c\u044f
sw.colStock|\u041f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e
sw.colActive|\u0410\u043a\u0442\u0438\u0432\u043d\u043e\u0435
sw.colDesc|\u0427\u0442\u043e \u0434\u0435\u043b\u0430\u0435\u0442 / \u0432\u043b\u0438\u044f\u043d\u0438\u0435 \u043d\u0430 \u043f\u0440\u043e\u0438\u0437\u0432\u043e\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e\u0441\u0442\u044c
sw.pick|\u0412\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u044c \u0432\u044b\u0448\u0435, \u0447\u0442\u043e\u0431\u044b \u0443\u0432\u0438\u0434\u0435\u0442\u044c, \u0447\u0442\u043e \u043e\u043d \u0434\u0435\u043b\u0430\u0435\u0442.
sw.value|\u0417\u043d\u0430\u0447.
sw.insert|\u0412\u0441\u0442\u0430\u0432\u0438\u0442\u044c
sw.status|\u0414\u0432\u0430\u0436\u0434\u044b \u0449\u0451\u043b\u043a\u043d\u0438\u0442\u0435 \u0441\u0442\u0440\u043e\u043a\u0443 \u0438\u043b\u0438 \u043d\u0430\u0436\u043c\u0438\u0442\u0435 \u00ab\u0412\u0441\u0442\u0430\u0432\u0438\u0442\u044c\u00bb, \u0447\u0442\u043e\u0431\u044b \u0434\u043e\u0431\u0430\u0432\u0438\u0442\u044c \u0435\u0451 \u0432 \u0434\u043e\u043f. \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438.
sw.pickFirst|\u0421\u043d\u0430\u0447\u0430\u043b\u0430 \u0432\u044b\u0431\u0435\u0440\u0438\u0442\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u044c \u0432 \u0441\u043f\u0438\u0441\u043a\u0435.
sw.semi|\u0417\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043d\u0435 \u043c\u043e\u0436\u0435\u0442 \u0441\u043e\u0434\u0435\u0440\u0436\u0430\u0442\u044c \u0442\u043e\u0447\u043a\u0443 \u0441 \u0437\u0430\u043f\u044f\u0442\u043e\u0439.
sw.added|\u0414\u043e\u0431\u0430\u0432\u043b\u0435\u043d\u043e {0}={1} \u0432 \u0434\u043e\u043f. \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438.
sw.hwYes|\u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 \u0430\u043a\u0446\u0435\u043d\u0442\u043d\u043e\u0433\u043e \u0446\u0432\u0435\u0442\u0430 \u043e\u0442\u043d\u043e\u0441\u044f\u0442\u0441\u044f \u043a \u0432\u0430\u0448\u0435\u043c\u0443 \u0436\u0435\u043b\u0435\u0437\u0443: {0} ({1}, {2}).
sw.hwNo|\u0414\u043b\u044f \u0432\u0430\u0448\u0435\u0433\u043e \u0436\u0435\u043b\u0435\u0437\u0430 \u043d\u0435\u0442 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0435\u0439, \u043f\u0440\u0438\u0432\u044f\u0437\u0430\u043d\u043d\u044b\u0445 \u043a \u043a\u043e\u043d\u043a\u0440\u0435\u0442\u043d\u043e\u043c\u0443 GPU: {0} ({1}, {2}).
sw.vramUnknown|VRAM \u043d\u0435\u0438\u0437\u0432\u0435\u0441\u0442\u043d\u0430
sw.genUnknown|\u043d\u0435\u0438\u0437\u0432\u0435\u0441\u0442\u043d\u043e\u0435 \u043f\u043e\u043a\u043e\u043b\u0435\u043d\u0438\u0435
g.On foot|\u041f\u0435\u0448\u043a\u043e\u043c
g.In a vehicle|\u0412 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442\u0435
g.Everywhere|\u0412\u0435\u0437\u0434\u0435
g.jaxe keys|\u041a\u043b\u0430\u0432\u0438\u0448\u0438 jaxe
g.Launcher hotkeys|\u0413\u043e\u0440\u044f\u0447\u0438\u0435 \u043a\u043b\u0430\u0432\u0438\u0448\u0438 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430
g.W A S D / Mouse|W A S D / \u041c\u044b\u0448\u044c
g.Left / Right Mouse|\u041b\u041a\u041c / \u041f\u041a\u041c
g.Tab (hold)|Tab (\u0443\u0434\u0435\u0440\u0436\u0438\u0432\u0430\u0442\u044c)
g.C / Middle Mouse|C / \u041a\u043e\u043b\u0435\u0441\u043e \u043c\u044b\u0448\u0438
g.Caps Lock / Mouse 4|Caps Lock / \u041c\u044b\u0448\u044c 4
g.Aircraft|\u0412\u043e\u0437\u0434\u0443\u0448\u043d\u044b\u0439 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442
g.Alt (hold)|Alt (\u0443\u0434\u0435\u0440\u0436\u0438\u0432\u0430\u0442\u044c)
g.Move / Look|\u0414\u0432\u0438\u0436\u0435\u043d\u0438\u0435 / \u041e\u0431\u0437\u043e\u0440
g.Shoot / Aim|\u0421\u0442\u0440\u0435\u043b\u044c\u0431\u0430 / \u041f\u0440\u0438\u0446\u0435\u043b
g.Sprint|\u0411\u0435\u0433
g.Jump / Climb|\u041f\u0440\u044b\u0436\u043e\u043a / \u041a\u0430\u0440\u0430\u0431\u043a\u0430\u043d\u044c\u0435
g.Crouch / Stealth|\u041f\u0440\u0438\u0441\u0435\u0434 / \u0421\u043a\u0440\u044b\u0442\u043d\u043e\u0441\u0442\u044c
g.Reload / Melee|\u041f\u0435\u0440\u0435\u0437\u0430\u0440\u044f\u0434\u043a\u0430 / \u0411\u043b\u0438\u0436\u043d\u0438\u0439 \u0431\u043e\u0439
g.Cover|\u0423\u043a\u0440\u044b\u0442\u0438\u0435
g.Interact / Talk|\u0414\u0435\u0439\u0441\u0442\u0432\u0438\u0435 / \u0420\u0430\u0437\u0433\u043e\u0432\u043e\u0440
g.Enter vehicle|\u0421\u0435\u0441\u0442\u044c \u0432 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442
g.Weapon wheel|\u041a\u043e\u043b\u0435\u0441\u043e \u043e\u0440\u0443\u0436\u0438\u044f
g.Look behind|\u041e\u0433\u043b\u044f\u043d\u0443\u0442\u044c\u0441\u044f
g.Focus / Special (LS + RS)|\u0424\u043e\u043a\u0443\u0441 / \u0421\u043f\u0435\u0446\u0441\u043f\u043e\u0441\u043e\u0431\u043d\u043e\u0441\u0442\u044c (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|\u041a\u0430\u043c\u0435\u0440\u0430: \u0411\u043b\u0438\u0437\u043a\u043e -> \u0414\u0430\u043b\u0435\u043a\u043e -> \u041e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430 -> \u0411\u043b\u0438\u0437\u043a\u043e
g.Gas / Brake-Reverse / Steer|\u0413\u0430\u0437 / \u0422\u043e\u0440\u043c\u043e\u0437-\u0417\u0430\u0434\u043d\u0438\u0439 \u0445\u043e\u0434 / \u0420\u0443\u043b\u044c
g.Handbrake|\u0420\u0443\u0447\u043d\u043e\u0439 \u0442\u043e\u0440\u043c\u043e\u0437
g.Leave vehicle|\u0412\u044b\u0439\u0442\u0438 \u0438\u0437 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442\u0430
g.Horn|\u0421\u0438\u0433\u043d\u0430\u043b
g.Radio (Left Arrow or 3 too)|\u0420\u0430\u0434\u0438\u043e (\u0442\u0430\u043a\u0436\u0435 \u0441\u0442\u0440\u0435\u043b\u043a\u0430 \u0432\u043b\u0435\u0432\u043e \u0438\u043b\u0438 3)
g.Vehicle weapons (bumpers)|\u041e\u0440\u0443\u0436\u0438\u0435 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442\u0430 (\u0431\u0430\u043c\u043f\u0435\u0440\u044b)
g.Lean forward / back|\u041d\u0430\u043a\u043b\u043e\u043d \u0432\u043f\u0435\u0440\u0451\u0434 / \u043d\u0430\u0437\u0430\u0434
g.B button (vehicle action)|\u041a\u043d\u043e\u043f\u043a\u0430 B (\u0434\u0435\u0439\u0441\u0442\u0432\u0438\u0435 \u0432 \u0442\u0440\u0430\u043d\u0441\u043f\u043e\u0440\u0442\u0435)
g.W A S D stick, Shift throttle, Ctrl brake|\u0421\u0442\u0438\u043a \u043d\u0430 W A S D, Shift \u2014 \u0433\u0430\u0437, Ctrl \u2014 \u0442\u043e\u0440\u043c\u043e\u0437
g.Pause menu / Map|\u041c\u0435\u043d\u044e \u043f\u0430\u0443\u0437\u044b / \u041a\u0430\u0440\u0442\u0430
g.Phone|\u0422\u0435\u043b\u0435\u0444\u043e\u043d
g.D-pad down|\u041a\u0440\u0435\u0441\u0442\u043e\u0432\u0438\u043d\u0430 \u0432\u043d\u0438\u0437
g.D-pad right|\u041a\u0440\u0435\u0441\u0442\u043e\u0432\u0438\u043d\u0430 \u0432\u043f\u0440\u0430\u0432\u043e
g.Accept / Back|\u041f\u0440\u0438\u043d\u044f\u0442\u044c / \u041d\u0430\u0437\u0430\u0434
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|\u041c\u044b\u0448\u044c \u0434\u0432\u0438\u0433\u0430\u0435\u0442 \u043f\u0440\u0430\u0432\u044b\u0439 \u0441\u0442\u0438\u043a (\u0432\u0437\u043b\u043e\u043c \u0437\u0430\u043c\u043a\u043e\u0432, \u0443\u0433\u043e\u043d \u043c\u0430\u0448\u0438\u043d, \u0440\u044b\u0431\u0430\u043b\u043a\u0430)
g.Right stick by keys|\u041f\u0440\u0430\u0432\u044b\u0439 \u0441\u0442\u0438\u043a \u043d\u0430 \u043a\u043b\u0430\u0432\u0438\u0448\u0430\u0445
g.In-game settings and key rebinding|\u041d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0438\u0433\u0440\u044b \u0438 \u043f\u0435\u0440\u0435\u043d\u0430\u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043a\u043b\u0430\u0432\u0438\u0448
g.Performance panel (Full -> FPS only -> Off)|\u041f\u0430\u043d\u0435\u043b\u044c \u043f\u0440\u043e\u0438\u0437\u0432\u043e\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e\u0441\u0442\u0438 (\u041f\u043e\u043b\u043d\u0430\u044f -> \u0422\u043e\u043b\u044c\u043a\u043e FPS -> \u0412\u044b\u043a\u043b.)
g.Copy the current frame (panel included) to the clipboard|\u041a\u043e\u043f\u0438\u0440\u043e\u0432\u0430\u0442\u044c \u0442\u0435\u043a\u0443\u0449\u0438\u0439 \u043a\u0430\u0434\u0440 (\u0432\u043c\u0435\u0441\u0442\u0435 \u0441 \u043f\u0430\u043d\u0435\u043b\u044c\u044e) \u0432 \u0431\u0443\u0444\u0435\u0440 \u043e\u0431\u043c\u0435\u043d\u0430
g.First-person toggle (also the mod menu when enabled)|\u0412\u0438\u0434 \u043e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430 (\u0430 \u0442\u0430\u043a\u0436\u0435 \u043c\u043e\u0434-\u043c\u0435\u043d\u044e, \u0435\u0441\u043b\u0438 \u0432\u043a\u043b\u044e\u0447\u0435\u043d\u043e)
g.Mouse capture toggle|\u0417\u0430\u0445\u0432\u0430\u0442 \u043c\u044b\u0448\u0438 \u0432\u043a\u043b/\u0432\u044b\u043a\u043b
g.Co-op menu (when enabled)|\u041c\u0435\u043d\u044e \u043a\u043e\u043e\u043f\u0435\u0440\u0430\u0442\u0438\u0432\u0430 (\u0435\u0441\u043b\u0438 \u0432\u043a\u043b\u044e\u0447\u0435\u043d\u043e)
g.Fullscreen / Window|\u041f\u043e\u043b\u043d\u044b\u0439 \u044d\u043a\u0440\u0430\u043d / \u041e\u043a\u043d\u043e
g.Switch tabs|\u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0435\u043d\u0438\u0435 \u0432\u043a\u043b\u0430\u0434\u043e\u043a
g.Cycle tabs|\u041f\u0435\u0440\u0435\u0431\u043e\u0440 \u0432\u043a\u043b\u0430\u0434\u043e\u043a
g.Launch (PLAY - F5)|\u0417\u0430\u043f\u0443\u0441\u043a (\u0418\u0413\u0420\u0410\u0422\u042c - F5)
g.Clear search / Close|\u041e\u0447\u0438\u0441\u0442\u0438\u0442\u044c \u043f\u043e\u0438\u0441\u043a / \u0417\u0430\u043a\u0440\u044b\u0442\u044c
sw.JAXE_FRAME_RATE|\u041b\u0438\u043c\u0438\u0442 \u0447\u0430\u0441\u0442\u043e\u0442\u044b \u043a\u0430\u0434\u0440\u043e\u0432. 0 = \u0431\u0435\u0437 \u043b\u0438\u043c\u0438\u0442\u0430; 30 \u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442 \u0438\u0433\u0440\u0443 \u043d\u0430 \u0435\u0451 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0445 30, \u0447\u0442\u043e\u0431\u044b \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432 \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u043b\u0430 60. \u0412\u044b\u0441\u043e\u043a\u0438\u0435 \u043b\u0438\u043c\u0438\u0442\u044b \u0441\u0442\u043e\u044f\u0442 \u0432\u0440\u0435\u043c\u0435\u043d\u0438 GPU.
sw.JAXE_RESOLUTION|\u0420\u0430\u0437\u043c\u0435\u0440, \u0432 \u043a\u043e\u0442\u043e\u0440\u043e\u043c \u0440\u0435\u043d\u0434\u0435\u0440\u044f\u0442\u0441\u044f \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u0438 HUD (\u0428x\u0412). \u041d\u0435 \u0437\u0430\u0434\u0430\u043d\u043e = \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0439 \u0440\u0430\u0437\u043c\u0435\u0440 \u0438\u0433\u0440\u044b (4K \u043d\u0430 Series X). \u041c\u0435\u043d\u044c\u0448\u0435 \u2014 \u0431\u044b\u0441\u0442\u0440\u0435\u0435.
sw.JAXE_UPSCALER|\u041d\u0430\u0448 \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440: fsr, xess \u0438\u043b\u0438 off. \u0413\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432 \u043d\u0443\u0436\u0435\u043d fsr \u0438\u043b\u0438 xess.
sw.JAXE_UPSCALER_SCALE|\u041c\u0430\u0441\u0448\u0442\u0430\u0431 \u0440\u0435\u043d\u0434\u0435\u0440\u0430: 1.0 \u043d\u0430\u0442\u0438\u0432\u043d\u044b\u0439, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. \u041c\u0435\u043d\u044c\u0448\u0435 = \u0431\u044b\u0441\u0442\u0440\u0435\u0435, \u043d\u043e \u043c\u044f\u0433\u0447\u0435.
sw.JAXE_FSR_VERSION|\u041f\u0440\u0438\u043d\u0443\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e \u0437\u0430\u0434\u0430\u0451\u0442 \u0432\u0435\u0440\u0441\u0438\u044e FSR (\u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440 \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u044f \u043a\u0430\u0434\u0440\u043e\u0432). \u041d\u0435 \u0437\u0430\u0434\u0430\u043d\u043e = \u0441\u0430\u043c\u0430\u044f \u043d\u043e\u0432\u0430\u044f \u0438\u0437 \u043f\u0440\u0435\u0434\u043b\u0430\u0433\u0430\u0435\u043c\u044b\u0445 \u0434\u0440\u0430\u0439\u0432\u0435\u0440\u043e\u043c.
sw.JAXE_FRAME_GENERATION|\u041c\u043d\u043e\u0436\u0438\u0442\u0435\u043b\u044c \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432, \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442\u0441\u044f \u0432\u043c\u0435\u0441\u0442\u0435 \u0441 JAXE_FRAME_GENERATOR. \u0414\u0432\u0438\u0436\u0435\u043d\u0438\u0435 \u043f\u043b\u0430\u0432\u043d\u0435\u0435, \u043d\u043e \u0441\u043a\u043e\u0440\u043e\u0441\u0442\u044c \u0438\u0433\u0440\u044b \u043d\u0435 \u0440\u0430\u0441\u0442\u0451\u0442; \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0439\u0442\u0435 \u043e\u0442 \u043f\u0440\u0438\u043c\u0435\u0440\u043d\u043e 40 \u0440\u0435\u0430\u043b\u044c\u043d\u044b\u0445 fps.
sw.JAXE_FRAME_GENERATOR|\u041a\u0430\u043a\u043e\u0439 \u0433\u0435\u043d\u0435\u0440\u0430\u0442\u043e\u0440 \u043a\u0430\u0434\u0440\u043e\u0432: fsr \u0438\u043b\u0438 dlss (Apex ANR FG \u0438\u0434\u0451\u0442 \u0447\u0435\u0440\u0435\u0437 dlss).
sw.JAXE_FSR_FG_VERSION|\u0412\u0435\u0440\u0441\u0438\u044f \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432 FSR; 3.1 \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442\u0441\u044f \u043d\u0430 \u043a\u0430\u0440\u0442\u0430\u0445 \u043d\u0435 \u0438\u0437 \u0441\u0435\u0440\u0438\u0438 RX 9000.
sw.JAXE_XESS_FG|\u041a\u043e\u043b\u0438\u0447\u0435\u0441\u0442\u0432\u043e \u043a\u0430\u0434\u0440\u043e\u0432 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 XeSS (2, 3 \u0438\u043b\u0438 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: \u043c\u0435\u043d\u044c\u0448\u0435 \u0437\u0430\u0434\u0435\u0440\u0436\u043a\u0430 \u0432\u0432\u043e\u0434\u0430. \u0420\u0430\u0431\u043e\u0442\u0430\u0435\u0442 \u0441 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0435\u0439 \u043a\u0430\u0434\u0440\u043e\u0432 FSR 2x \u0438\u043b\u0438 \u0431\u0435\u0437 \u043d\u0435\u0451; \u043d\u0435 \u0440\u0430\u0431\u043e\u0442\u0430\u0435\u0442 \u0441 XeSS \u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0435\u0439 \u043a\u0430\u0434\u0440\u043e\u0432 OptiScaler.
sw.JAXE_REFLEX|\u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u044c Reflex. \u041b\u0430\u0443\u043d\u0447\u0435\u0440 \u0432\u044b\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0435\u0433\u043e \u0434\u043b\u044f Apex ANR FG (\u0447\u0435\u0440\u0435\u0437 OptiScaler \u043e\u043d \u0437\u0430\u0434\u0435\u0440\u0436\u0438\u0432\u0430\u043b \u043a\u0430\u0436\u0434\u044b\u0439 \u043a\u0430\u0434\u0440 \u043f\u0440\u0438\u043c\u0435\u0440\u043d\u043e \u043d\u0430 200 \u043c\u0441).
sw.JAXE_EVEN_PACING|\u041d\u0430\u0447\u0438\u043d\u0430\u0435\u0442 \u043a\u0430\u0434\u0440\u044b \u0440\u0430\u0432\u043d\u043e\u043c\u0435\u0440\u043d\u043e \u043f\u0440\u0438 \u0433\u0435\u043d\u0435\u0440\u0430\u0446\u0438\u0438 \u043a\u0430\u0434\u0440\u043e\u0432, \u0447\u0442\u043e\u0431\u044b \u043a\u0430\u0434\u0440, \u043d\u0430\u0447\u0430\u0442\u044b\u0439 \u0440\u0430\u043d\u044c\u0448\u0435 \u0434\u043b\u044f \u0434\u043e\u0433\u043e\u043d\u0430, \u043d\u0435 \u0432\u044b\u0433\u043b\u044f\u0434\u0435\u043b \u043a\u0430\u043a \u0440\u044b\u0432\u043e\u043a.
sw.JAXE_DISPLAY_MODE|\u0420\u0435\u0436\u0438\u043c \u043e\u043a\u043d\u0430: borderless, fullscreen \u0438\u043b\u0438 windowed.
sw.JAXE_BORDERLESS|1 \u043f\u0440\u0438\u043d\u0443\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442 borderless \u043f\u043e\u0432\u0435\u0440\u0445 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u043e\u0439 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0438\u0433\u0440\u044b; 0 \u2014 \u0434\u043b\u044f Windowed. Alt+Enter \u043f\u043e-\u043f\u0440\u0435\u0436\u043d\u0435\u043c\u0443 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0440\u0435\u0436\u0438\u043c \u0432 \u0438\u0433\u0440\u0435.
sw.JAXE_BORDERLESS_SHORT|\u041e\u043a\u043d\u043e \u043a\u043e\u0440\u043e\u0447\u0435 \u043d\u0430 1 px (\u0438\u0441\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 No Signal \u0434\u043b\u044f DSC-\u043c\u043e\u043d\u0438\u0442\u043e\u0440\u043e\u0432 240 \u0413\u0446+). \u0427\u0443\u0442\u044c \u043c\u0435\u043d\u0435\u0435 \u043f\u043b\u0430\u0432\u043d\u043e; \u043c\u043e\u0436\u0435\u0442 \u0431\u044b\u0442\u044c \u0432\u0438\u0434\u043d\u0430 \u043f\u0430\u043d\u0435\u043b\u044c \u0437\u0430\u0434\u0430\u0447.
sw.JAXE_NO_TEARING|\u0420\u0435\u0436\u0438\u043c \u0431\u0435\u0437 \u0440\u0430\u0437\u0440\u044b\u0432\u043e\u0432, \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442\u0441\u044f \u0441 \u0438\u0441\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435\u043c No Signal: Windows \u043f\u0440\u043e\u0434\u043e\u043b\u0436\u0430\u0435\u0442 \u043a\u043e\u043c\u043f\u043e\u043d\u043e\u0432\u0430\u0442\u044c \u044d\u043a\u0440\u0430\u043d.
sw.JAXE_CONTROLS|\u0412\u0432\u043e\u0434: auto, mnk (\u043c\u044b\u0448\u044c \u0438 \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0430) \u0438\u043b\u0438 pad (\u0433\u0435\u0439\u043c\u043f\u0430\u0434).
sw.JAXE_MNK|0 \u043e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0432\u0441\u0442\u0440\u043e\u0435\u043d\u043d\u044b\u0435 \u043c\u044b\u0448\u044c \u0438 \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0443 (Controller only).
sw.JAXE_PROMPTS|\u0417\u043d\u0430\u0447\u043a\u0438 \u043a\u043d\u043e\u043f\u043e\u043a: keys, playstation \u0438\u043b\u0438 xbox.
sw.JAXE_FIRST_PERSON|\u0412\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0432\u0438\u0434 \u043e\u0442 \u043f\u0435\u0440\u0432\u043e\u0433\u043e \u043b\u0438\u0446\u0430 (F7 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0435\u0433\u043e \u0432 \u0438\u0433\u0440\u0435).
sw.JAXE_HDR|\u0412\u044b\u0432\u043e\u0434 HDR10. \u041d\u0443\u0436\u0435\u043d \u0432\u043a\u043b\u044e\u0447\u0451\u043d\u043d\u044b\u0439 \u0432 Windows HDR \u0434\u043b\u044f \u043c\u043e\u043d\u0438\u0442\u043e\u0440\u0430, \u0438\u043d\u0430\u0447\u0435 \u043a\u0430\u0440\u0442\u0438\u043d\u043a\u0430 \u043e\u0441\u0442\u0430\u0451\u0442\u0441\u044f SDR.
sw.JAXE_HDR_PAPER_WHITE|\u042f\u0440\u043a\u043e\u0441\u0442\u044c SDR-\u043c\u0435\u043d\u044e \u0438 HUD \u0432 \u043d\u0438\u0442\u0430\u0445 \u043f\u0440\u0438 \u0432\u043a\u043b\u044e\u0447\u0451\u043d\u043d\u043e\u043c HDR.
sw.JAXE_STREAM_AUTO|\u0418\u0433\u0440\u0430 \u0443\u043f\u0440\u0430\u0432\u043b\u044f\u0435\u0442 \u043f\u0443\u043b\u043e\u043c \u0441\u0442\u0440\u0438\u043c\u0438\u043d\u0433\u043e\u0432\u043e\u0439 \u043f\u0430\u043c\u044f\u0442\u0438 \u043f\u043e \u043e\u0431\u044a\u0451\u043c\u0443 \u043f\u0430\u043c\u044f\u0442\u0438 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b, \u0441\u043d\u0438\u0436\u0430\u044f \u0435\u0433\u043e \u0434\u043e JAXE_STREAM_FLOOR_MB \u0442\u043e\u043b\u044c\u043a\u043e \u043f\u043e\u043a\u0430 \u043f\u0430\u043c\u044f\u0442\u044c \u0437\u0430\u043f\u043e\u043b\u043d\u044f\u0435\u0442\u0441\u044f.
sw.JAXE_STREAM_FLOOR_MB|\u041d\u0438\u0436\u043d\u044f\u044f \u0433\u0440\u0430\u043d\u0438\u0446\u0430 \u044d\u0442\u043e\u0433\u043e \u0430\u0432\u0442\u043e\u043c\u0430\u0442\u0438\u0447\u0435\u0441\u043a\u043e\u0433\u043e \u043f\u0443\u043b\u0430 (3600 Series X, 2000 Series S). \u0421\u043b\u0438\u0448\u043a\u043e\u043c \u043d\u0438\u0437\u043a\u043e\u0435 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043e\u0441\u0442\u0430\u0432\u043b\u044f\u0435\u0442 \u0437\u0435\u043c\u043b\u044e \u0438 \u0434\u0435\u0440\u0435\u0432\u044c\u044f \u043d\u0435\u043f\u0440\u043e\u0433\u0440\u0443\u0436\u0435\u043d\u043d\u044b\u043c\u0438.
sw.JAXE_CARD_BUDGET_MB|\u0422\u0435\u0441\u0442: \u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442 \u0438\u0433\u0440\u0443 \u0442\u0430\u043a, \u0431\u0443\u0434\u0442\u043e \u0431\u044e\u0434\u0436\u0435\u0442 \u043f\u0430\u043c\u044f\u0442\u0438 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b \u0440\u0430\u0432\u0435\u043d \u044d\u0442\u043e\u043c\u0443 \u0447\u0438\u0441\u043b\u0443 \u041c\u0411 (\u0443 \u043a\u0430\u0440\u0442\u044b \u043d\u0430 8 \u0413\u0411 \u043e\u043a\u043e\u043b\u043e 7000).
sw.JAXE_SHADER_OPT|\u041f\u0430\u0440\u0430\u043c\u0435\u0442\u0440\u044b \u0431\u043e\u043b\u0435\u0435 \u0431\u044b\u0441\u0442\u0440\u043e\u0439 \u0442\u0440\u0430\u043d\u0441\u043b\u044f\u0446\u0438\u0438 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 (\u043d\u0430\u0442\u0438\u0432\u043d\u044b\u0435 16 \u0431\u0438\u0442, \u043e\u0431\u044b\u0447\u043d\u043e\u0435 \u0443\u043c\u043d\u043e\u0436\u0435\u043d\u0438\u0435, \u0442\u043e\u0447\u043d\u044b\u0435 min/max \u0438 \u043e\u043a\u0440\u0443\u0433\u043b\u0435\u043d\u0438\u0435 half). \u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u0435 \u043c\u043e\u0436\u0435\u0442 \u043e\u0434\u0438\u043d \u0440\u0430\u0437 \u043f\u0435\u0440\u0435\u0441\u043e\u0431\u0440\u0430\u0442\u044c \u0448\u0435\u0439\u0434\u0435\u0440\u044b.
sw.JAXE_FEED_DIRECT|\u0413\u0440\u0430\u0444\u0438\u0447\u0435\u0441\u043a\u0430\u044f \u043a\u0443\u0447\u0430 \u043f\u0438\u0442\u0430\u0435\u0442\u0441\u044f \u043f\u0440\u044f\u043c\u043e \u0438\u0437 \u043f\u0430\u043c\u044f\u0442\u0438 \u0442\u0430\u0439\u0442\u043b\u0430: \u043e\u043a\u043e\u043b\u043e +17 % fps \u043d\u0430 RX 9070 XT.
sw.JAXE_PIPELINE_SMOOTH|\u041f\u043b\u0430\u0432\u043d\u0430\u044f \u043a\u043e\u043c\u043f\u0438\u043b\u044f\u0446\u0438\u044f \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 \u0432 \u0438\u0433\u0440\u0435 (Compile: Smooth): \u043f\u0430\u0439\u043f\u043b\u0430\u0439\u043d\u044b, \u0432\u0441\u0442\u0440\u0435\u0447\u0435\u043d\u043d\u044b\u0435 \u0432\u043f\u0435\u0440\u0432\u044b\u0435, \u043c\u0435\u043d\u044c\u0448\u0435 \u0437\u0430\u0434\u0435\u0440\u0436\u0438\u0432\u0430\u044e\u0442 \u043a\u0430\u0434\u0440.
sw.JAXE_PRELOAD_THREADS|\u041f\u043e\u0442\u043e\u043a\u0438 \u0441\u0431\u043e\u0440\u043a\u0438 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432: low, medium \u0438\u043b\u0438 max. \u041c\u0435\u043d\u044c\u0448\u0435 \u2014 \u043f\u043e\u043c\u043e\u0433\u0430\u0435\u0442, \u043a\u043e\u0433\u0434\u0430 \u043a\u043e\u043c\u043f\u0438\u043b\u044f\u0446\u0438\u044f \u0432\u044b\u043b\u0435\u0442\u0430\u0435\u0442 (amdxc64) \u0438\u043b\u0438 \u043d\u0435 \u0445\u0432\u0430\u0442\u0430\u0435\u0442 CPU \u0438 \u041e\u0417\u0423.
sw.JAXE_LOAD_RESET|0 \u043e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0430\u0432\u0442\u043e\u043c\u0430\u0442\u0438\u0447\u0435\u0441\u043a\u0438\u0439 \u0441\u0431\u0440\u043e\u0441 \u043a\u0430\u0434\u0440\u043e\u0432 \u043f\u043e\u0441\u043b\u0435 \u0437\u0430\u0433\u0440\u0443\u0437\u043e\u043a (\u043b\u0430\u0443\u043d\u0447\u0435\u0440 \u0432\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0435\u0433\u043e \u043d\u0430 \u043a\u0430\u0440\u0442\u0430\u0445 \u0434\u043e 12 \u0413\u0411).
sw.JAXE_HEAP_FIRST_LANE|\u0418\u0441\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 \u0432\u044b\u043b\u0435\u0442\u043e\u0432 \u043d\u0430 AMD, \u0447\u0430\u0441\u0442\u044c 1: \u0438\u043d\u0434\u0435\u043a\u0441\u044b \u043a\u0443\u0447\u0438 \u0434\u0435\u0441\u043a\u0440\u0438\u043f\u0442\u043e\u0440\u043e\u0432 \u0447\u0438\u0442\u0430\u044e\u0442\u0441\u044f \u043a\u0430\u043a \u043e\u0434\u043d\u043e \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435 \u043d\u0430 wave. 0 \u043f\u0440\u0438\u043d\u0443\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e \u043e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442.
sw.JAXE_MESH_COUNTS|\u0418\u0441\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 \u0432\u044b\u043b\u0435\u0442\u043e\u0432 \u043d\u0430 AMD, \u0447\u0430\u0441\u0442\u044c 2: mesh-\u043f\u0440\u043e\u0433\u0440\u0430\u043c\u043c\u044b \u043e\u0431\u044a\u044f\u0432\u043b\u044f\u044e\u0442 \u0442\u0435 \u043a\u043e\u043b\u0438\u0447\u0435\u0441\u0442\u0432\u0430, \u043a\u043e\u0442\u043e\u0440\u044b\u0435 \u0440\u0435\u0430\u043b\u044c\u043d\u043e \u0437\u0430\u043f\u0438\u0441\u044b\u0432\u0430\u044e\u0442.
sw.JAXE_OWNED_SLAB|\u041e\u0442\u043a\u043b\u044e\u0447\u0430\u0435\u0442 \u0440\u0430\u0437\u043c\u0435\u0449\u0435\u043d\u0438\u0435 \u043f\u0440\u0438\u043d\u0430\u0434\u043b\u0435\u0436\u0430\u0449\u0438\u0445 GPU \u043a\u043e\u043f\u0438\u0439 \u0432 \u043e\u0431\u0449\u0438\u0445 \u043a\u0443\u0447\u0430\u0445, \u0447\u0442\u043e\u0431\u044b \u0438\u0437\u0431\u0435\u0436\u0430\u0442\u044c \u0437\u0430\u0432\u0438\u0441\u0430\u043d\u0438\u0439 GPU \u043f\u0440\u0438 \u0437\u0430\u0433\u0440\u0443\u0437\u043a\u0435 \u043c\u0438\u0440\u0430 \u043d\u0430 \u043a\u0430\u0440\u0442\u0430\u0445 AMD RX 7000 (RDNA 3).
sw.JAXE_D3D12_DRED|\u0414\u0430\u043d\u043d\u044b\u0435 \u0441\u0431\u043e\u0435\u0432: \u0437\u0430\u043f\u0438\u0441\u044b\u0432\u0430\u0435\u0442 \u0434\u0435\u0442\u0430\u043b\u0438 \u0441\u0431\u043e\u0435\u0432 GPU. \u0421\u0442\u043e\u0438\u0442 \u0447\u0430\u0441\u0442\u043e\u0442\u044b \u043a\u0430\u0434\u0440\u043e\u0432 (\u043e\u043a\u043e\u043b\u043e 13 % \u043f\u043e \u0437\u0430\u043c\u0435\u0440\u0430\u043c \u0432 \u0434\u0440\u0443\u0433\u0438\u0445 \u043c\u0435\u0441\u0442\u0430\u0445); \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0439\u0442\u0435 \u0442\u043e\u043b\u044c\u043a\u043e \u0447\u0442\u043e\u0431\u044b \u043f\u043e\u0439\u043c\u0430\u0442\u044c \u0441\u0431\u043e\u0439.
sw.JAXE_PERF_OVERLAY|\u041f\u0430\u043d\u0435\u043b\u044c \u043f\u0440\u043e\u0438\u0437\u0432\u043e\u0434\u0438\u0442\u0435\u043b\u044c\u043d\u043e\u0441\u0442\u0438 F9 \u0432\u043a\u043b\u044e\u0447\u0435\u043d\u0430 \u043f\u0440\u0438 \u0441\u0442\u0430\u0440\u0442\u0435.
sw.JAXE_NO_MODS|1 \u043d\u0435 \u0437\u0430\u0433\u0440\u0443\u0436\u0430\u0435\u0442 \u043c\u043e\u0434\u044b \u0438\u0437 \u043f\u0430\u043f\u043a\u0438 mods.
sw.JAXE_OWNED_ADDONS|0 = \u0441\u0442\u0430\u043d\u0434\u0430\u0440\u0442\u043d\u043e\u0435 \u0438\u0437\u0434\u0430\u043d\u0438\u0435: \u0431\u0435\u0437 \u043a\u043e\u043d\u0442\u0435\u043d\u0442\u0430 \u0443\u043b\u0443\u0447\u0448\u0435\u043d\u0438\u044f Ultimate \u0438 \u0434\u043e\u043f\u043e\u043b\u043d\u0438\u0442\u0435\u043b\u044c\u043d\u043e\u0433\u043e \u043f\u0430\u043a\u0435\u0442\u0430.
sw.JAXE_COOP|\u041a\u043e\u043e\u043f\u0435\u0440\u0430\u0442\u0438\u0432 \u043d\u0430 \u0434\u0432\u043e\u0438\u0445 (\u044d\u043a\u0441\u043f\u0435\u0440\u0438\u043c\u0435\u043d\u0442\u0430\u043b\u044c\u043d\u043e) \u0437\u0430\u0433\u0440\u0443\u0436\u0435\u043d \u0438 \u043e\u0436\u0438\u0434\u0430\u0435\u0442; \u0441\u043e\u0437\u0434\u0430\u0439\u0442\u0435 \u0438\u0433\u0440\u0443 \u0438\u043b\u0438 \u043f\u043e\u0434\u043a\u043b\u044e\u0447\u0438\u0442\u0435\u0441\u044c \u0447\u0435\u0440\u0435\u0437 F6, LAN \u0438\u043b\u0438 VPN.
sw.JAXE_VIGNETTE|\u0412\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u0437\u0430\u0442\u0435\u043c\u043d\u0451\u043d\u043d\u044b\u0435 \u043a\u0440\u0430\u044f \u044d\u043a\u0440\u0430\u043d\u0430 \u0438\u0433\u0440\u044b (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u043e).
sw.JAXE_DOF|\u0421\u043e\u0445\u0440\u0430\u043d\u044f\u0435\u0442 \u0433\u043b\u0443\u0431\u0438\u043d\u0443 \u0440\u0435\u0437\u043a\u043e\u0441\u0442\u0438 \u0442\u0430\u0439\u0442\u043b\u0430 (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u043e); \u043d\u0435\u0441\u043a\u043e\u043b\u044c\u043a\u043e \u043f\u0440\u043e\u0433\u0440\u0430\u043c\u043c \u043e\u0434\u0438\u043d \u0440\u0430\u0437 \u0442\u0440\u0430\u043d\u0441\u043b\u0438\u0440\u0443\u044e\u0442\u0441\u044f \u0437\u0430\u043d\u043e\u0432\u043e.
sw.JAXE_THEME|\u0422\u0451\u043c\u043d\u044b\u0439 \u0432\u0438\u0434 \u043e\u0432\u0435\u0440\u043b\u0435\u0435\u0432 \u0438\u0433\u0440\u044b F9 / F10 (\u0437\u0430\u0434\u0430\u0451\u0442\u0441\u044f \u0442\u0435\u043c\u0430\u043c\u0438 Red, Santos \u0438 Gold).
log.mods|\u041f\u041e\u041b\u042c\u0417\u041e\u0412\u0410\u0422\u0415\u041b\u042c\u0421\u041a\u0410\u042f \u0421\u0411\u041e\u0420\u041a\u0410 \u041b\u0410\u0423\u041d\u0427\u0415\u0420\u0410 (\u0412 \u0421\u0420\u0410\u0412\u041d\u0415\u041d\u0418\u0418 \u0421 \u041e\u0420\u0418\u0413\u0418\u041d\u0410\u041b\u042c\u041d\u042b\u041c JAXE)\n------------------------------------------------------------\n\n1. \u0422\u0435\u043c\u044b \u0438 \u0446\u0432\u0435\u0442\u0430\n   - \u0421\u0435\u043c\u044c \u0442\u0435\u043c \u0432 \u0421\u0438\u0441\u0442\u0435\u043c\u0430 > \u0422\u0435\u043c\u0430: Purple (\u0437\u0430\u043a\u0430\u0442\u043d\u044b\u0439 \u0437\u043e\u043b\u043e\u0442\u0438\u0441\u0442\u043e-\u043e\u0440\u0430\u043d\u0436\u0435\u0432\u044b\u0439 \u0430\u043a\u0446\u0435\u043d\u0442 \u0438 \u0441\u0438\u043b\u0443\u044d\u0442\u044b \u043f\u0430\u043b\u044c\u043c \u0432 \u043f\u0440\u0430\u0432\u043e\u043c \u043d\u0438\u0436\u043d\u0435\u043c \u0443\u0433\u043b\u0443), Red (\u0431\u0430\u0433\u0440\u043e\u0432\u044b\u0439 \u0441 \u0442\u043e\u043d\u043a\u0438\u043c \u043a\u0430\u0440\u0431\u043e\u043d\u043e\u0432\u044b\u043c \u043f\u043b\u0435\u0442\u0435\u043d\u0438\u0435\u043c), Midnight (\u0442\u0451\u043c\u043d\u043e-\u0441\u0438\u043d\u0438\u0439 \u0441\u043b\u0430\u043d\u0435\u0446 \u0438 \u044d\u043b\u0435\u043a\u0442\u0440\u0438\u043a-\u0446\u0438\u0430\u043d \u0441 \u0441\u0435\u0442\u043a\u043e\u0439 \u0438\u0437 \u043c\u0438\u043a\u0440\u043e\u0442\u043e\u0447\u0435\u043a), Santos (\u0433\u0440\u0430\u0444\u0438\u0442 \u0438 \u0438\u0437\u0443\u043c\u0440\u0443\u0434\u043d\u043e-\u0437\u0435\u043b\u0451\u043d\u044b\u0439 \u0441 \u0441\u0438\u043b\u0443\u044d\u0442\u0430\u043c\u0438 \u0433\u043e\u0440\u043e\u0434\u0441\u043a\u043e\u0433\u043e \u0433\u043e\u0440\u0438\u0437\u043e\u043d\u0442\u0430 \u041b\u043e\u0441-\u0421\u0430\u043d\u0442\u043e\u0441\u0430 \u043f\u043e \u0431\u043e\u043a\u0430\u043c), Gold (\u043e\u0431\u0441\u0438\u0434\u0438\u0430\u043d \u0438 \u0440\u043e\u0441\u043a\u043e\u0448\u043d\u043e\u0435 \u0437\u043e\u043b\u043e\u0442\u043e \u0441 \u043f\u043b\u0438\u0442\u043e\u0447\u043d\u044b\u043c \u0443\u0437\u043e\u0440\u043e\u043c-\u0432\u043e\u0434\u044f\u043d\u044b\u043c \u0437\u043d\u0430\u043a\u043e\u043c), Synth (outrun-\u0441\u043b\u0438\u0432\u0430 \u0438 \u043d\u0435\u043e\u043d\u043e\u0432\u043e-\u0440\u043e\u0437\u043e\u0432\u0430\u044f \u043c\u0430\u0434\u0436\u0435\u043d\u0442\u0430 \u0441 \u0440\u0435\u0442\u0440\u043e-\u0441\u0435\u0442\u043a\u043e\u0439) \u0438 Slate (\u0447\u0438\u0441\u0442\u044b\u0439 \u043d\u0435\u0439\u0442\u0440\u0430\u043b\u044c\u043d\u044b\u0439 \u0441\u0442\u0443\u0434\u0438\u0439\u043d\u044b\u0439 \u0441\u0435\u0440\u044b\u0439 \u0441 \u0445\u043e\u043b\u043e\u0434\u043d\u044b\u043c\u0438 \u0441\u0435\u0440\u0435\u0431\u0440\u0438\u0441\u0442\u044b\u043c\u0438 \u0430\u043a\u0446\u0435\u043d\u0442\u0430\u043c\u0438).\n   - \u041c\u0433\u043d\u043e\u0432\u0435\u043d\u043d\u043e\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0435\u043d\u0438\u0435 \u043f\u0435\u0440\u0435\u0440\u0438\u0441\u043e\u0432\u044b\u0432\u0430\u0435\u0442 \u0432\u0441\u0451 \u043e\u043a\u043d\u043e, \u043f\u043e\u043b\u0437\u0443\u043d\u043a\u0438, \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0438, \u0444\u043e\u043d\u044b, \u0432\u0435\u0440\u0445\u043d\u044e\u044e \u0430\u043a\u0446\u0435\u043d\u0442\u043d\u0443\u044e \u043f\u043e\u043b\u043e\u0441\u0443 \u0438 \u0437\u0430\u0433\u043e\u043b\u043e\u0432\u043e\u043a \u043e\u043a\u043d\u0430 Windows 11 \u0437\u0430 \u043e\u0434\u0438\u043d \u043a\u0430\u0434\u0440, \u0431\u0435\u0437 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0443\u0441\u043a\u0430.\n   - Red, Santos \u0438 Gold \u043f\u0435\u0440\u0435\u0432\u043e\u0434\u044f\u0442 \u043e\u0432\u0435\u0440\u043b\u0435\u0438 \u0438\u0433\u0440\u044b F9/F10 \u0432 \u0442\u0451\u043c\u043d\u044b\u0439 \u0440\u0435\u0436\u0438\u043c (JAXE_THEME=red), \u0430 \u043a\u0430\u0436\u0434\u0430\u044f \u0442\u0435\u043c\u0430 \u044d\u043a\u0441\u043f\u043e\u0440\u0442\u0438\u0440\u0443\u0435\u0442 JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).\n   - \u041c\u0430\u0441\u0448\u0442\u0430\u0431 \u0438\u043d\u0442\u0435\u0440\u0444\u0435\u0439\u0441\u0430 \u0432 \u0440\u0430\u0437\u0434\u0435\u043b\u0435 \u00ab\u0421\u0438\u0441\u0442\u0435\u043c\u0430\u00bb: \u0410\u0432\u0442\u043e \u0438\u043b\u0438 75%-150% \u043c\u0430\u0441\u0448\u0442\u0430\u0431\u0438\u0440\u0443\u0435\u0442 \u0448\u0440\u0438\u0444\u0442\u044b, \u0432\u044b\u0441\u043e\u0442\u0443 \u0441\u0442\u0440\u043e\u043a, \u0431\u043e\u043a\u043e\u0432\u0443\u044e \u043f\u0430\u043d\u0435\u043b\u044c, \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0438 \u0438 \u043a\u043d\u043e\u043f\u043a\u0438 \u0434\u043b\u044f \u044d\u043a\u0440\u0430\u043d\u043e\u0432 1080p, 1440p \u0438 4K. \u041d\u0435\u043e\u0431\u044f\u0437\u0430\u0442\u0435\u043b\u044c\u043d\u043e\u0435 \u0430\u0432\u0442\u043e\u0441\u043a\u0440\u044b\u0442\u0438\u0435 \u043f\u0430\u043d\u0435\u043b\u0438 \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043e\u043a (\u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0432\u044b\u043a\u043b\u044e\u0447\u0435\u043d\u043e) \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u043d\u0438\u0436\u043d\u044e\u044e \u043f\u0430\u043d\u0435\u043b\u044c \u0442\u043e\u043b\u044c\u043a\u043e \u043f\u0440\u0438 \u043d\u0430\u0432\u0435\u0434\u0435\u043d\u0438\u0438 \u043d\u0430 \u043f\u0430\u0440\u0430\u043c\u0435\u0442\u0440.\n   - \u0418\u043d\u0434\u0438\u043a\u0430\u0442\u043e\u0440\u044b \u043c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u043e\u0433\u043e \u043a\u0430\u0447\u0435\u0441\u0442\u0432\u0430: \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0430 \u043f\u0440\u043e\u0444\u0438\u043b\u044f \u2605 Ultra - Maxed PC \u0432 \u0440\u0430\u0437\u0434\u0435\u043b\u0435 \u00ab\u0418\u0433\u0440\u0430\u0442\u044c\u00bb \u0438 \u0437\u043d\u0430\u0447\u043a\u0438 \u2605 \u0443 \u0432\u0430\u0440\u0438\u0430\u043d\u0442\u043e\u0432 \u043c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u043e\u0433\u043e \u043a\u0430\u0447\u0435\u0441\u0442\u0432\u0430 \u0432 \u00ab\u0413\u0440\u0430\u0444\u0438\u043a\u0435\u00bb \u0438 \u00ab\u0414\u0435\u0442\u0430\u043b\u044f\u0445\u00bb.\n   - \u0417\u0430\u0433\u043e\u043b\u043e\u0432\u043e\u043a \u0438 \u043b\u043e\u0433\u043e\u0442\u0438\u043f jaxe+ \u043d\u0430 \u0431\u043e\u043a\u043e\u0432\u043e\u0439 \u043f\u0430\u043d\u0435\u043b\u0438 \u0446\u0432\u0435\u0442\u0430 \u0430\u043a\u0446\u0435\u043d\u0442\u0430 \u0442\u0435\u043c\u044b, \u0430 \u0442\u0430\u043a\u0436\u0435 \u0441\u043e\u0431\u0441\u0442\u0432\u0435\u043d\u043d\u044b\u0435 \u0442\u0451\u043c\u043d\u044b\u0435 \u043f\u043e\u043b\u043e\u0441\u044b \u043f\u0440\u043e\u043a\u0440\u0443\u0442\u043a\u0438 \u043d\u0430 \u043a\u0430\u0436\u0434\u043e\u0439 \u0441\u0442\u0440\u0430\u043d\u0438\u0446\u0435, \u0441\u043e\u0433\u043b\u0430\u0441\u043e\u0432\u0430\u043d\u043d\u044b\u0435 \u0441 \u0442\u0435\u043c\u043e\u0439.\n   - \u041a\u043b\u044e\u0447\u0438 \u0441 \u0443\u0447\u0451\u0442\u043e\u043c GPU: \u0440\u0443\u043a\u043e\u0432\u043e\u0434\u0441\u0442\u0432\u043e \u043f\u043e \u00ab\u041a\u043b\u044e\u0447\u0430\u043c\u00bb \u043f\u043e\u0434\u0441\u0432\u0435\u0447\u0438\u0432\u0430\u0435\u0442 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 JAXE_, \u0432\u0430\u0436\u043d\u044b\u0435 \u0434\u043b\u044f \u043e\u0431\u043d\u0430\u0440\u0443\u0436\u0435\u043d\u043d\u043e\u0439 \u0432\u0438\u0434\u0435\u043e\u043a\u0430\u0440\u0442\u044b.\n   - \u00ab\u041a\u043e\u043f\u0438\u0440\u043e\u0432\u0430\u0442\u044c \u0434\u0430\u043d\u043d\u044b\u0435\u00bb \u0432 \u00ab\u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u0430\u0445\u00bb \u043a\u043e\u043f\u0438\u0440\u0443\u0435\u0442 \u0432 \u0431\u0443\u0444\u0435\u0440 \u043e\u0431\u043c\u0435\u043d\u0430 \u043e\u0431\u043d\u0430\u0440\u0443\u0436\u0435\u043d\u043d\u044b\u0435 GPU/VRAM, \u0430\u043a\u0442\u0438\u0432\u043d\u044b\u0439 \u043f\u0440\u043e\u0444\u0438\u043b\u044c, \u0440\u0430\u0437\u0440\u0435\u0448\u0435\u043d\u0438\u0435, \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440 \u0438 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 JAXE_ \u0434\u043b\u044f \u0434\u0438\u0430\u0433\u043d\u043e\u0441\u0442\u0438\u043a\u0438.\n   - \u041e\u0434\u0438\u043d\u043d\u0430\u0434\u0446\u0430\u0442\u044c \u044f\u0437\u044b\u043a\u043e\u0432 \u0432 \u00ab\u0421\u0438\u0441\u0442\u0435\u043c\u0430\u00bb > \u00ab\u042f\u0437\u044b\u043a\u00bb \u0441 \u0434\u0432\u0443\u044f\u0437\u044b\u0447\u043d\u044b\u043c\u0438 \u043d\u0430\u0437\u0432\u0430\u043d\u0438\u044f\u043c\u0438 \u0432\u0440\u043e\u0434\u0435 Espa\u00f1ol (Spanish): English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. \u0412\u044b\u0431\u043e\u0440 \u0441\u0440\u0430\u0437\u0443 \u043f\u0435\u0440\u0435\u0432\u043e\u0434\u0438\u0442 \u0432\u0435\u0441\u044c \u043b\u0430\u0443\u043d\u0447\u0435\u0440, \u0431\u0435\u0437 \u043f\u0435\u0440\u0435\u0437\u0430\u043f\u0443\u0441\u043a\u0430.\n\n2. \u0410\u0434\u0430\u043f\u0442\u0438\u0432\u043d\u0430\u044f \u0440\u0430\u0441\u043a\u043b\u0430\u0434\u043a\u0430, \u043c\u0430\u0441\u0448\u0442\u0430\u0431\u0438\u0440\u043e\u0432\u0430\u043d\u0438\u0435 \u0438 \u043f\u0430\u043c\u044f\u0442\u044c \u043e\u043a\u043d\u0430\n   - \u0421\u0442\u0440\u0430\u043d\u0438\u0446\u044b \u0446\u0435\u043d\u0442\u0440\u0438\u0440\u0443\u044e\u0442\u0441\u044f \u043f\u043e \u0433\u043e\u0440\u0438\u0437\u043e\u043d\u0442\u0430\u043b\u0438 \u0434\u043e \u043c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u043e\u0439 \u0448\u0438\u0440\u0438\u043d\u044b 1000 px; \u0448\u0440\u0438\u0444\u0442\u044b \u0440\u0430\u0441\u0442\u0443\u0442 \u0434\u043e 1.20x, \u0430 \u044d\u043b\u0435\u043c\u0435\u043d\u0442\u044b \u0440\u0430\u0441\u0448\u0438\u0440\u044f\u044e\u0442\u0441\u044f \u0441 420 \u0434\u043e 540 px \u043f\u043e \u043c\u0435\u0440\u0435 \u0440\u043e\u0441\u0442\u0430 \u043e\u043a\u043d\u0430.\n   - \u041d\u0438\u0436\u043d\u044f\u044f \u043f\u0430\u043d\u0435\u043b\u044c (92 -> 62 px) \u0438 \u043a\u043d\u043e\u043f\u043a\u0430 \u0418\u0413\u0420\u0410\u0422\u042c - F5 (56 -> 40 px) \u043f\u043e\u0441\u0442\u0435\u043f\u0435\u043d\u043d\u043e \u0443\u043c\u0435\u043d\u044c\u0448\u0430\u044e\u0442\u0441\u044f \u043f\u0440\u0438 \u0440\u0430\u0437\u0432\u0451\u0440\u043d\u0443\u0442\u043e\u043c \u043e\u043a\u043d\u0435, \u043e\u0441\u0432\u043e\u0431\u043e\u0436\u0434\u0430\u044f \u043c\u0435\u0441\u0442\u043e \u043f\u043e \u0432\u0435\u0440\u0442\u0438\u043a\u0430\u043b\u0438, \u0430 \u043f\u0430\u043d\u0435\u043b\u044c \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043e\u043a \u0434\u0438\u043d\u0430\u043c\u0438\u0447\u0435\u0441\u043a\u0438 \u0440\u0430\u0441\u0442\u0451\u0442 (\u0434\u043e 260 px), \u0442\u0430\u043a \u0447\u0442\u043e \u0434\u043b\u0438\u043d\u043d\u044b\u0435 \u043e\u043f\u0438\u0441\u0430\u043d\u0438\u044f \u043d\u0435 \u043e\u0431\u0440\u0435\u0437\u0430\u044e\u0442\u0441\u044f.\n   - \u041e\u043a\u043d\u043e \u0441 \u0434\u0432\u043e\u0439\u043d\u043e\u0439 \u0431\u0443\u0444\u0435\u0440\u0438\u0437\u0430\u0446\u0438\u0435\u0439 \u0438 \u043e\u0431\u043d\u043e\u0432\u043b\u0435\u043d\u0438\u0435\u043c \u0440\u0430\u0441\u043a\u043b\u0430\u0434\u043a\u0438 \u043f\u043e ResizeEnd \u0434\u043b\u044f \u043f\u043b\u0430\u0432\u043d\u043e\u0433\u043e \u043f\u0435\u0440\u0435\u0442\u0430\u0441\u043a\u0438\u0432\u0430\u043d\u0438\u044f, \u0430 \u0442\u0430\u043a\u0436\u0435 winpos.json \u0434\u043b\u044f \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u044f \u0440\u0430\u0437\u043c\u0435\u0440\u0430, \u043f\u043e\u0437\u0438\u0446\u0438\u0438 \u0438 \u0440\u0430\u0437\u0432\u0451\u0440\u043d\u0443\u0442\u043e\u0433\u043e \u0441\u043e\u0441\u0442\u043e\u044f\u043d\u0438\u044f \u043e\u043a\u043d\u0430.\n\n3. \u0413\u043b\u043e\u0431\u0430\u043b\u044c\u043d\u044b\u0439 \u043f\u043e\u0438\u0441\u043a \u043f\u043e \u0432\u043a\u043b\u0430\u0434\u043a\u0430\u043c\n   - \u041f\u043e\u043b\u0435 \u043f\u043e\u0438\u0441\u043a\u0430 \u043d\u0430 \u0431\u043e\u043a\u043e\u0432\u043e\u0439 \u043f\u0430\u043d\u0435\u043b\u0438 (Ctrl+F) \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u043d\u0430\u0437\u0432\u0430\u043d\u0438\u044f \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a \u0438 \u0444\u0438\u043b\u044c\u0442\u0440\u0443\u0435\u0442 \u0413\u0440\u0430\u0444\u0438\u043a\u0443, \u0414\u0435\u0442\u0430\u043b\u0438 \u0438 \u0421\u0438\u0441\u0442\u0435\u043c\u0443 \u0432\u043c\u0435\u0441\u0442\u0435 \u0432 \u0435\u0434\u0438\u043d\u043e\u043c \u0432\u0438\u0434\u0435 \u0440\u0435\u0437\u0443\u043b\u044c\u0442\u0430\u0442\u043e\u0432 \u0441 \u043c\u0435\u0442\u043a\u0430\u043c\u0438 [\u0413\u0440\u0430\u0444\u0438\u043a\u0430], [\u0414\u0435\u0442\u0430\u043b\u0438] \u0438 [\u0421\u0438\u0441\u0442\u0435\u043c\u0430] \u0438 \u0436\u0438\u0432\u044b\u043c\u0438 \u044d\u043b\u0435\u043c\u0435\u043d\u0442\u0430\u043c\u0438 \u0443\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u044f.\n   - \u041e\u0447\u0438\u0441\u0442\u043a\u0430 \u043f\u043e\u043b\u044f, \u043a\u043b\u0438\u043a \u043f\u043e x \u0438\u043b\u0438 \u043d\u0430\u0436\u0430\u0442\u0438\u0435 Esc \u0437\u0430\u043a\u0440\u044b\u0432\u0430\u0435\u0442 \u043f\u043e\u0438\u0441\u043a \u0438 \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u0435\u0442 \u043f\u0440\u0435\u0434\u044b\u0434\u0443\u0449\u0443\u044e \u0432\u043a\u043b\u0430\u0434\u043a\u0443.\n\n4. \u0421\u0432\u043e\u0438 \u043f\u043e\u043b\u0437\u0443\u043d\u043a\u0438 \u0438 \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0451\u043d\u043d\u044b\u0435 \u043c\u0430\u0441\u0448\u0442\u0430\u0431\u044b \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440\u0430\n   - \u041f\u043e\u043b\u0437\u0443\u043d\u043a\u0438 \u0432 \u0446\u0432\u0435\u0442 \u0442\u0435\u043c\u044b \u043d\u0430 \u0432\u043a\u043b\u0430\u0434\u043a\u0435 \u0414\u0435\u0442\u0430\u043b\u0438 \u0434\u043b\u044f \u0420\u0435\u0437\u043a\u043e\u0441\u0442\u0438 (\u043e\u0442 0% Off \u0434\u043e 100% \u0448\u0430\u0433\u0430\u043c\u0438 \u043f\u043e 10%) \u0438 \u042d\u043a\u0441\u043f\u043e\u0437\u0438\u0446\u0438\u0438 (\u043e\u0442 -1.00 \u0434\u043e +1.00 EV \u0448\u0430\u0433\u0430\u043c\u0438 \u043f\u043e 0.25), \u0443 \u043a\u0430\u0436\u0434\u043e\u0433\u043e \u0435\u0441\u0442\u044c \u043a\u043d\u043e\u043f\u043a\u0430 Profile.\n   - \u0412\u043e\u0437\u0432\u0440\u0430\u0449\u0435\u043d\u044b Ultra Quality (0.77x) \u0438 Ultra Performance (0.33x) \u0432 \u043a\u0430\u0447\u0435\u0441\u0442\u0432\u0435 \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0430 \u0438 \u043c\u0430\u0441\u0448\u0442\u0430\u0431\u0435 \u0437\u0430\u043f\u0443\u0441\u043a\u0430, \u0430 \u0442\u0430\u043a\u0436\u0435 \u0440\u0430\u0441\u0448\u0438\u0440\u0435\u043d\u044b \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u043a\u0438 \u043f\u043e \u0441\u043e\u043e\u0442\u043d\u043e\u0448\u0435\u043d\u0438\u044f\u043c FSR/\u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440\u0430.\n\n5. \u041e\u0442\u0441\u043b\u0435\u0436\u0438\u0432\u0430\u043d\u0438\u0435 \u0438\u0437\u043c\u0435\u043d\u0451\u043d\u043d\u044b\u0445 \u043d\u0430\u0441\u0442\u0440\u043e\u0435\u043a \u0438 \u0441\u0431\u0440\u043e\u0441 \u043f\u043e \u0432\u043a\u043b\u0430\u0434\u043a\u0430\u043c\n   - \u0418\u0437\u043c\u0435\u043d\u0451\u043d\u043d\u044b\u0435 \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u043e\u0442\u043c\u0435\u0447\u0435\u043d\u044b \u0430\u043a\u0446\u0435\u043d\u0442\u043d\u043e\u0439 \u0442\u043e\u0447\u043a\u043e\u0439 \u0438 \u043f\u043e\u0434\u043a\u0440\u0430\u0448\u0435\u043d\u043d\u043e\u0439 \u043f\u043e\u0434\u043f\u0438\u0441\u044c\u044e, \u0430 \u043d\u0430 \u0432\u043a\u043b\u0430\u0434\u043a\u0430\u0445 \u0413\u0440\u0430\u0444\u0438\u043a\u0430, \u0414\u0435\u0442\u0430\u043b\u0438 \u0438 \u0421\u0438\u0441\u0442\u0435\u043c\u0430 \u043f\u043e\u043a\u0430\u0437\u044b\u0432\u0430\u044e\u0442\u0441\u044f \u0436\u0438\u0432\u044b\u0435 \u0441\u0447\u0451\u0442\u0447\u0438\u043a\u0438 \u0438\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u0439, \u043f\u043b\u044e\u0441 \u0437\u043d\u0430\u0447\u043e\u043a [n \u043f\u043e\u043b\u044c\u0437. \u043d\u0430\u0441\u0442\u0440.] \u0432 \u043f\u0430\u043d\u0435\u043b\u0438 \u0437\u0430\u043f\u0443\u0441\u043a\u0430.\n   - \u041a\u043d\u043e\u043f\u043a\u0438 \u00ab\u0421\u0431\u0440\u043e\u0441\u0438\u0442\u044c \u0432\u043a\u043b\u0430\u0434\u043a\u0443\u00bb \u0432\u0432\u0435\u0440\u0445\u0443 \u0441\u043f\u0440\u0430\u0432\u0430 \u043f\u043e\u0441\u043b\u0435 \u043f\u043e\u0434\u0442\u0432\u0435\u0440\u0436\u0434\u0435\u043d\u0438\u044f \u0432\u043e\u0437\u0432\u0440\u0430\u0449\u0430\u044e\u0442 \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e \u0442\u043e\u043b\u044c\u043a\u043e \u043d\u0430\u0441\u0442\u0440\u043e\u0439\u043a\u0438 \u0441\u0432\u043e\u0435\u0439 \u0432\u043a\u043b\u0430\u0434\u043a\u0438.\n\n6. \u0423\u043b\u0443\u0447\u0448\u0435\u043d\u0438\u044f \u0432\u043a\u043b\u0430\u0434\u043a\u0438 \u0418\u0433\u0440\u0430\u0442\u044c, \u0441\u0432\u043e\u0438 \u0441\u043b\u043e\u0442\u044b \u043f\u0440\u043e\u0444\u0438\u043b\u0435\u0439 \u0438 \u0430\u0432\u0442\u043e\u0431\u044d\u043a\u0430\u043f\u044b\n   - \u0420\u0430\u0441\u0448\u0438\u0440\u0435\u043d\u043d\u044b\u0435 \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0438 \u043f\u0440\u0435\u0441\u0435\u0442\u043e\u0432 \u2605 Ultra - \u041c\u0430\u043a\u0441\u0438\u043c\u0430\u043b\u044c\u043d\u044b\u0439 \u041f\u041a, High End - Series X \u0438 Low End - Series S, \u0436\u0438\u0432\u043e\u0439 \u0440\u0430\u0437\u043c\u0435\u0440 \u043a\u044d\u0448\u0430 \u0448\u0435\u0439\u0434\u0435\u0440\u043e\u0432 (\u0413\u0411) \u0438 \u0441\u0447\u0451\u0442\u0447\u0438\u043a \u0430\u043a\u0442\u0438\u0432\u043d\u044b\u0445 \u043c\u043e\u0434\u043e\u0432 \u043d\u0430 \u043a\u0430\u0440\u0442\u043e\u0447\u043a\u0435 \u0436\u0435\u043b\u0435\u0437\u0430, \u043a\u043d\u043e\u043f\u043a\u0438 \u0431\u044b\u0441\u0442\u0440\u043e\u0433\u043e \u043e\u0442\u043a\u0440\u044b\u0442\u0438\u044f \u043f\u0430\u043f\u043e\u043a \u0438\u0433\u0440\u044b \u0438 \u0421\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0439/\u0414\u0430\u043d\u043d\u044b\u0445.\n   - \u0414\u0432\u0430 \u043f\u043e\u0441\u0442\u043e\u044f\u043d\u043d\u044b\u0445 \u0441\u043b\u043e\u0442\u0430 \u043f\u043e\u043b\u044c\u0437\u043e\u0432\u0430\u0442\u0435\u043b\u044c\u0441\u043a\u0438\u0445 \u043f\u0440\u043e\u0444\u0438\u043b\u0435\u0439 (\u0421\u043b\u043e\u0442 1 \u0438 \u0421\u043b\u043e\u0442 2 \u0432 profiles.json) \u0434\u043b\u044f \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0435\u043d\u0438\u044f \u0432\u0441\u0435\u0439 \u043a\u043e\u043d\u0444\u0438\u0433\u0443\u0440\u0430\u0446\u0438\u0438 \u0432 1 \u043a\u043b\u0438\u043a.\n   - \u0410\u0432\u0442\u043e\u043c\u0430\u0442\u0438\u0447\u0435\u0441\u043a\u0438\u0435 \u0440\u043e\u0442\u0438\u0440\u0443\u0435\u043c\u044b\u0435 \u0440\u0435\u0437\u0435\u0440\u0432\u043d\u044b\u0435 \u043a\u043e\u043f\u0438\u0438 \u0441\u043e\u0445\u0440\u0430\u043d\u0435\u043d\u0438\u0439 (data\\<title id>\\auto-backups\\, \u0445\u0440\u0430\u043d\u044f\u0442\u0441\u044f 3 \u043d\u043e\u0432\u0435\u0439\u0448\u0438\u0435 \u043a\u043e\u043f\u0438\u0438) \u043f\u0435\u0440\u0435\u0434 \u043a\u0430\u0436\u0434\u044b\u043c \u0437\u0430\u043f\u0443\u0441\u043a\u043e\u043c.\n\n7. \u0413\u043e\u0440\u044f\u0447\u0438\u0435 \u043a\u043b\u0430\u0432\u0438\u0448\u0438, \u0441\u043f\u0440\u0430\u0432\u043e\u0447\u043d\u0438\u043a\u0438 ? \u0423\u043f\u0440\u0430\u0432\u043b\u0435\u043d\u0438\u0435 \u0438 \u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438\n   - \u041a\u043d\u043e\u043f\u043a\u0430 \u0437\u0430\u043f\u0443\u0441\u043a\u0430 \u0418\u0413\u0420\u0410\u0422\u042c - F5; 1-6 (\u0438\u043b\u0438 NumPad 1-6) \u2014 \u043f\u0435\u0440\u0435\u0445\u043e\u0434 \u043f\u043e \u0432\u043a\u043b\u0430\u0434\u043a\u0430\u043c; Ctrl+Tab \u043f\u0435\u0440\u0435\u0431\u0438\u0440\u0430\u0435\u0442 \u0432\u043a\u043b\u0430\u0434\u043a\u0438; F5 \u0438\u043b\u0438 Ctrl+Enter \u0437\u0430\u043f\u0443\u0441\u043a\u0430\u0435\u0442 \u0438\u0433\u0440\u0443; Esc \u0432\u044b\u0445\u043e\u0434\u0438\u0442 \u0438\u0437 \u0442\u0435\u043a\u0441\u0442\u043e\u0432\u044b\u0445 \u043f\u043e\u043b\u0435\u0439 \u0438\u043b\u0438 \u043e\u0447\u0438\u0449\u0430\u0435\u0442 \u043f\u043e\u0438\u0441\u043a.\n   - \u041a\u043d\u043e\u043f\u043a\u0430 ? \u041a\u043d\u043e\u043f\u043a\u0438 \u043d\u0430 \u0432\u043a\u043b\u0430\u0434\u043a\u0435 \u0421\u0438\u0441\u0442\u0435\u043c\u0430 \u043e\u0442\u043a\u0440\u044b\u0432\u0430\u0435\u0442 \u0441\u043f\u0440\u0430\u0432\u043e\u0447\u043d\u0438\u043a v2026.12.09.2 \u043f\u043e \u043a\u043b\u0430\u0432\u0438\u0430\u0442\u0443\u0440\u0435, \u043c\u044b\u0448\u0438, \u043a\u043b\u0430\u0432\u0438\u0448\u0430\u043c jaxe \u0438 \u0433\u043e\u0440\u044f\u0447\u0438\u043c \u043a\u043b\u0430\u0432\u0438\u0448\u0430\u043c \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0430 \u0432 \u0446\u0432\u0435\u0442 \u0442\u0435\u043c\u044b \u0441 \u043a\u043d\u043e\u043f\u043a\u043e\u0439 \u00ab\u041e\u0442\u043a\u0440\u044b\u0442\u044c bindings.ini\u00bb \u0432 1 \u043a\u043b\u0438\u043a.\n   - \u041a\u043d\u043e\u043f\u043a\u0430 \u041a\u043b\u044e\u0447\u0438 (\u0441 \u0448\u0435\u0441\u0442\u0435\u0440\u0451\u043d\u043a\u043e\u0439) \u043d\u0430 \u0432\u043a\u043b\u0430\u0434\u043a\u0435 \u0421\u0438\u0441\u0442\u0435\u043c\u0430 \u043f\u0435\u0440\u0435\u0447\u0438\u0441\u043b\u044f\u0435\u0442 \u0432\u0441\u0435 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 JAXE_, \u0438\u0437\u0432\u0435\u0441\u0442\u043d\u044b\u0435 \u043b\u0430\u0443\u043d\u0447\u0435\u0440\u0443, \u0441 \u0438\u0445 \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435\u043c \u043f\u043e \u0443\u043c\u043e\u043b\u0447\u0430\u043d\u0438\u044e, \u0437\u043d\u0430\u0447\u0435\u043d\u0438\u0435\u043c \u0434\u043b\u044f \u0441\u043b\u0435\u0434\u0443\u044e\u0449\u0435\u0433\u043e \u0437\u0430\u043f\u0443\u0441\u043a\u0430 \u0438 \u043e\u043f\u0438\u0441\u0430\u043d\u0438\u0435\u043c; \u00ab\u0412\u0441\u0442\u0430\u0432\u0438\u0442\u044c\u00bb \u0434\u043e\u0431\u0430\u0432\u043b\u044f\u0435\u0442 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u044c \u0432 \u0434\u043e\u043f. \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438. \u041f\u043e\u043b\u0435 \u0434\u043e\u043f. \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0435\u0439 \u0442\u0430\u043a\u0436\u0435 \u043f\u043e\u0434\u0441\u043a\u0430\u0437\u044b\u0432\u0430\u0435\u0442 \u0438\u043c\u0435\u043d\u0430 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0435\u0439 \u0434\u043b\u044f \u043f\u0435\u0440\u0432\u043e\u0439 \u0437\u0430\u043f\u0438\u0441\u0438.\n\n8. \u0414\u0432\u043e\u0439\u043d\u043e\u0439 \u0432\u0438\u0434 \u00ab\u0418\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u044f\u00bb \u0438 \u0434\u043e\u0440\u0430\u0431\u043e\u0442\u043a\u0430 \u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u043e\u0432\n   - \u041f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0435\u043d\u0438\u0435 \u043c\u0435\u0436\u0434\u0443 Launcher Mods \u0438 \u0437\u0430\u043c\u0435\u0442\u043a\u0430\u043c\u0438 Official Release (\u043b\u043e\u043a\u0430\u043b\u044c\u043d\u043e \u0438\u043b\u0438 \u0438\u0437 \u0440\u0435\u043f\u043e\u0437\u0438\u0442\u043e\u0440\u0438\u044f \u043f\u0440\u043e\u0435\u043a\u0442\u0430, \u0441 \u0440\u0435\u0437\u0435\u0440\u0432\u043e\u043c \u043d\u0430 \u043e\u0444\u043b\u0430\u0439\u043d).\n   - \u0411\u043e\u043b\u0435\u0435 \u0448\u0438\u0440\u043e\u043a\u0438\u0435 \u043a\u043d\u043e\u043f\u043a\u0438 \u0418\u043d\u0441\u0442\u0440\u0443\u043c\u0435\u043d\u0442\u043e\u0432 176 x 42, \u0447\u0442\u043e\u0431\u044b \u0434\u043b\u0438\u043d\u043d\u044b\u0435 \u043f\u043e\u0434\u043f\u0438\u0441\u0438 \u043d\u0435 \u043e\u0431\u0440\u0435\u0437\u0430\u043b\u0438\u0441\u044c, \u043f\u043b\u044e\u0441 \u043f\u043e\u043b\u043d\u044b\u0439 \u043d\u0438\u0436\u043d\u0438\u0439 \u043e\u0442\u0441\u0442\u0443\u043f \u043f\u0440\u043e\u043a\u0440\u0443\u0442\u043a\u0438 \u043d\u0430\u0434 \u043f\u0430\u043d\u0435\u043b\u044c\u044e \u0437\u0430\u043f\u0443\u0441\u043a\u0430.
tool.Copy Launch Info|\u041a\u043e\u043f\u0438\u0440\u043e\u0432\u0430\u0442\u044c \u0434\u0430\u043d\u043d\u044b\u0435
tooldesc.Copy Launch Info|\u041a\u043e\u043f\u0438\u0440\u0443\u0435\u0442 \u0432 \u0431\u0443\u0444\u0435\u0440 \u043e\u0431\u043c\u0435\u043d\u0430 \u043e\u0431\u043d\u0430\u0440\u0443\u0436\u0435\u043d\u043d\u044b\u0435 GPU/VRAM, \u0430\u043a\u0442\u0438\u0432\u043d\u044b\u0439 \u043f\u0440\u043e\u0444\u0438\u043b\u044c, \u0440\u0430\u0437\u0440\u0435\u0448\u0435\u043d\u0438\u0435, \u0430\u043f\u0441\u043a\u0435\u0439\u043b\u0435\u0440 \u0438 \u043f\u0435\u0440\u0435\u043a\u043b\u044e\u0447\u0430\u0442\u0435\u043b\u0438 JAXE_* \u0434\u043b\u044f \u0434\u0438\u0430\u0433\u043d\u043e\u0441\u0442\u0438\u043a\u0438.
msg.launchInfoCopied|\u0414\u0430\u043d\u043d\u044b\u0435 \u0437\u0430\u043f\u0443\u0441\u043a\u0430 \u0441\u043a\u043e\u043f\u0438\u0440\u043e\u0432\u0430\u043d\u044b \u0432 \u0431\u0443\u0444\u0435\u0440 \u043e\u0431\u043c\u0435\u043d\u0430!
'@
foreach ($RuP2Ln in ($RuP2Data -split "`r?`n")) { if ($RuP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangRu][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
$DeData = @'
nav.Play|Spielen
nav.Graphics|Grafik
nav.Detail|Details
nav.System|System
nav.Tools|Tools
nav.Changelog|\u00c4nderungen
btn.play|SPIELEN - F5
btn.resetTab|Tab zur\u00fccksetzen
btn.controls|? Steuerung
btn.switches|Schalter
footer.launchWith|STARTEN MIT
footer.tweak|eigene Anpassung
footer.tweaks|eigene Anpassungen
search.placeholder|Einstellungen suchen...
search.title|Suchergebnisse
search.none|Keine Einstellung passt zu deiner Suche.
search.found.one|{0} Einstellung in Grafik, Details und System gefunden. \u00c4nderungen hier gelten sofort.
search.found.many|{0} Einstellungen in Grafik, Details und System gefunden. \u00c4nderungen hier gelten sofort.
slot.Load|Laden
slot.Save|Speichern
slot.word|Slot
slot.load3|Laden Slot 3
slot.save3|Speichern Slot 3
slot.load4|Laden Slot 4
slot.save4|Speichern Slot 4
play.gameFolder|Spielordner
play.browse|Durchsuchen...
play.openGame|Spielordner \u00f6ffnen
play.openSaves|Saves/Daten \u00f6ffnen
play.profile|Profil
play.detect|Beste Einstellungen f\u00fcr diesen PC erkennen
play.tune|Auf diese FPS abstimmen (startet das Spiel)
play.tuneNote|Das Abstimmen startet einen Benchmark: Das Spiel startet mehrmals selbst neu (bis zu 25 Min.).
play.prof.High end|High End \u2014 Series X\nVolle Spieldetails und Raytracing, 1080p, FSR 4 in nativer Gr\u00f6\u00dfe (nur Kantengl\u00e4ttung), 60-fps-Limit. F\u00fcr Karten ab 12 GB, ab 24 GB RAM.
play.prof.Low end|Low End \u2014 Series S\n1080p, FSR Performance (halbe Gr\u00f6\u00dfe), 60 fps, weniger Weltdetails, Schatten und Texturspeicher. F\u00fcr Karten ab 8 GB, ab 16 GB RAM.
play.prof.Ultra|\u2605 Ultra \u2014 Maximaler PC\nSeries X voll aufgedreht: 1440p, FSR Ultra Quality (0.77x), 60 fps, volles Raytracing und Ultra-Details. Empfohlen ab 16 GB VRAM / 32 GB RAM.
page.Play.title|Spielen
page.Play.sub|Dein PC, der Spielordner und das Profil.
page.Graphics.title|Grafik
page.Graphics.sub|Zus\u00e4tzlich zum Profil ('Profile' \u00fcbernimmt die Wahl des Profils).
page.Detail.title|Details
page.Detail.sub|Eigene Grafikeinstellungen des Spiels zus\u00e4tzlich zum Profil ('Profile' \u00fcbernimmt die des Profils).
page.System.title|System
page.System.sub|Fenster, Steuerung und erweiterte Schalter.
page.Tools.title|Tools
page.Tools.sub|Shader, Saves, Logs und Updates.
page.Changelog.title|\u00c4nderungen
page.Changelog.sub|Verbesserungen des angepassten Launchers gegen\u00fcber dem originalen jaxe
lbl.Console|Konsolenprofil
lbl.Resolution|Aufl\u00f6sung
lbl.Upscaler|Upscaler
lbl.FsrVersion|FSR-Version
lbl.UpscaleQuality|Upscale-Qualit\u00e4t
lbl.Ultrawide|Ultrawide
lbl.FrameRate|FPS-Limit
lbl.FrameGen|Frame Generation
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|Streaming-Speicher
lbl.CrashFix|AMD-Absturzfix
lbl.D_texture_detail|Texturen
lbl.D_texture_streaming_quality|Textur-Streaming
lbl.D_lod_scale|Weltdetails (LOD)
lbl.D_grass_lod|Grasdetails
lbl.D_small_cull_threshold|Kleine Objekte
lbl.D_directional_shadow_quality|Schatten
lbl.D_reflection_quality|Reflexionen
lbl.D_global_illumination_quality|Globale Beleuchtung
lbl.D_volumetrics_quality|Nebel und Wolken
lbl.D_particle_quality|Partikel
lbl.D_hair_gpu_memory_budget|Haare
lbl.D_rt_directional_shadows|RT-Sonnenschatten
lbl.D_rt_dynamic_shadows|RT-Bewegungsschatten
lbl.D_motion_blur|Bewegungsunsch\u00e4rfe
lbl.Vignette|Vignette
lbl.DepthOfField|Tiefensch\u00e4rfe
lbl.D_upscaler_sharpening|Sch\u00e4rfe
lbl.D_exposure|Belichtung (Helligkeit)
lbl.Theme|Design
lbl.Language|Sprache
lbl.UiScale|UI-Skalierung
lbl.AutoHideHelp|Hilfeleiste ausblenden
lbl.ShowUltraPill|Ultra-PC-Button zeigen
help.ShowUltraPill|Off (Standard): bel\u00e4sst Grafik > Konsolenprofil bei Profile, Series X und Series S. On: f\u00fcgt dem Konsolenprofil den rein optischen Button \u2605 Ultra PC hinzu (nutzt intern den nativen Series-X-Modus).
lbl.Window|Fenster
lbl.Controls|Steuerung
lbl.Prompts|Tastensymbole
lbl.FirstPerson|Ego-Perspektive
lbl.Overlay|F9-Overlay beim Start
lbl.Compile|Shader live kompilieren
lbl.CompileThreads|Shader-Build-Threads
lbl.ModMenu|Mod-Men\u00fc (VISE, F5)
lbl.Coop|Koop-Multiplayer (F6)
lbl.Intro|Intro-Videos
lbl.Ultimate|Ultimate Edition
lbl.Mods|Mods (Ordner mods)
lbl.CrashData|Absturzdaten
lbl.Extra|Erweiterte Schalter
msg.resetTab|Alle Einstellungen dieses Tabs auf Standard zur\u00fccksetzen?
msg.resetAll|Alle Launcher-Einstellungen auf Standard zur\u00fccksetzen? (Spielordner, Cache-Ordner und Design bleiben erhalten.)
msg.resetAllDone|Alle Launcher-Einstellungen sind wieder auf Standard.
msg.slotSaved|Aktuelle Auswahl in Slot {0} gespeichert.
msg.slotLoaded|Slot {0} geladen.
msg.slotEmpty|Slot {0} ist leer. Stell alles nach Wunsch ein und klicke zuerst auf \u201eSpeichern Slot {0}\u201c.
msg.slotFail|Slot konnte nicht gespeichert werden: {0}
ui.close|Schlie\u00dfen
ctl.title|Steuerung - Tastatur, Maus und Hotkeys
ctl.open|bindings.ini \u00f6ffnen
'@
foreach ($DeLn in ($DeData -split "`r?`n")) { if ($DeLn -match '^([^|]+)\|(.*)$') { $i18n[$LangDe][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# German Part 2: help texts, Tools, Controls guide, Switches reference and changelog.
$DeP2Data = @'
help.UiScale|Skaliert die gesamte Launcher-Oberfl\u00e4che (Schriften, Zeilenh\u00f6hen, Seitenleiste, Karten und Buttons) f\u00fcr 1080p-, 1440p- oder 4K-Displays. Auto skaliert gleichm\u00e4\u00dfig mit der Fensterbreite.
help.Console|Was das Spiel f\u00fcr seine Plattform h\u00e4lt. Series X: volle Details (Karten ab 12 GB, ab 24 GB RAM). Series S: weniger Speicher und GPU-Zeit (Karten ab 8 GB, ab 16 GB RAM). Ultra (Maxed PC): Series X voll ausgereizt (ab 16 GB VRAM, ab 32 GB RAM). Raytracing bleibt \u00fcberall aktiviert: Das Spiel braucht es f\u00fcr seine Beleuchtung.\nProfile: X bei High end oder Ultra, S bei Low end. Gilt ab dem n\u00e4chsten Start.
help.Resolution|Die Gr\u00f6\u00dfe, in der das Spiel Bild und HUD rendert.\nGame: die eigene (4K auf Series X). Kleinere Gr\u00f6\u00dfen sind schneller. Monitor: die Gr\u00f6\u00dfe dieses Monitors (1440p auf einem 1440p-Monitor, h\u00f6chstens 4K). Profile: Monitor bei High end, 1080p bei Low end.
help.Upscaler|Was das gerenderte Bild auf die Ausgabegr\u00f6\u00dfe hochskaliert.\nGame: das eingebaute FSR des Spiels. FSR: AMD FSR 4 (ML) auf RX 9000, oder FSR 3.1 auf RX 6000/7000, NVIDIA und Intel. XeSS: Intel XeSS (am sch\u00e4rfsten auf Intel Arc, l\u00e4uft auf jeder Karte). Off: native Ausgabe ohne Upscaling.\nFrame Generation braucht FSR oder XeSS.
help.UpscaleQuality|Interne Render-Skalierung vor dem FSR- oder XeSS-Upscaling:\n- Native (1.0x): volle Ausgabeaufl\u00f6sung (nur Kantengl\u00e4ttung) \u2014 sch\u00e4rfstes Bild, h\u00f6chste GPU-Last\n- Ultra Quality (0.77x / 1.3x Skalierung): fast native Sch\u00e4rfe mit leichtem FPS-Plus\n- Quality (0.67x / 1.5x Skalierung): 2/3 pro Achse (1440p -> 960p, 4K -> 1440p) \u2014 beste Balance\n- Balanced (0.58x / 1.72x Skalierung): guter Mittelweg f\u00fcr fordernde Szenen\n- Performance (0.50x / 2.0x Skalierung): halbe Aufl\u00f6sung pro Achse (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / 3.0x Skalierung): ein Drittel pro Achse \u2014 maximale FPS, weichstes Bild\nNur aktiv, wenn Upscaler auf FSR oder XeSS steht. Profile-Standard: Native bei 1080p, Quality \u00fcber 1080p bei High end; Performance bei Low end.
help.FsrVersion|W\u00e4hlt die AMD-FidelityFX-Super-Resolution-Version f\u00fcr FSR-Upscaling und FSR-2x-Frame-Generation.\nAuto: FSR 4 auf RX-9000-GPUs und FSR 3.1 auf allen anderen. Wer auf einer RX 9000 3.1 w\u00e4hlt, erzwingt den leichteren analytischen Shader-Pfad, falls du mehr FPS statt ML-Rekonstruktion willst.
help.FrameRate|Das Bildraten-Limit. Das Spiel l\u00e4uft bei jeder Bildrate mit normaler Geschwindigkeit (seine Timer folgen der Echtzeit).\n60: Standard. Uncapped: so schnell der PC kann. 30 game, 60 shown: das Spiel mit 30 und FSR Frame Generation auf 60 (fl\u00fcssiger auf schwachen PCs).\nProfile: 60.
help.FrameGen|Zus\u00e4tzlich erzeugte Bilder zwischen den eigenen des Spiels: fl\u00fcssigere Bewegung, aber weder h\u00f6heres Spieltempo noch weniger Eingabeverz\u00f6gerung. Erst ab etwa 40 echten fps nutzen; darunter verschmiert das Bild.\nFSR 2x / XeSS 2x: jede Karte. XeSS 3x / 4x: nur Intel Arc (andere Karten bekommen 2x). XeSS 3x / 4x (OptiScaler): jede Karte \u00fcber OptiFG -> XeFG mit XeLL-Low-Latency (Einfg \u00f6ffnet das Men\u00fc). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, wird bei Bedarf geladen, jede Karte.\nSchaltet FSR ein, wenn der Upscaler Game ist. Schaltet Anti-Lag 2 aus.
help.AntiLag|AMD Radeon Anti-Lag 2: weniger Verz\u00f6gerung zwischen deiner Eingabe und dem Bild.\nNur AMD-Karten mit Treiber von 2024 oder neuer (RX 6000 und h\u00f6her). Funktioniert mit Frame Generation Off oder FSR 2x (f\u00fcr stabile 60 angezeigte: Bildrate '30 game, 60 shown' mit Frame Generation FSR 2x); nicht mit XeSS, ANR oder der Frame Generation von OptiScaler.
help.CrashFix|Fix f\u00fcr AMD-Karten, die wenige Sekunden nach dem Betreten der Welt mit 'device removed' abst\u00fcrzen (meist RX 6000; half auch einer RX 9000 im Waffenladen).\nAuto: an f\u00fcr RX 6000. On: jede AMD-Karte \u2014 w\u00e4hle es, wenn das Spiel im Waffenladen, beim Tauchen oder auf dem Schie\u00dfstand abst\u00fcrzt (auf RX 9000 kann es Schatten flackern lassen). Der erste Start nach einer \u00c4nderung baut die Shader neu. Off: nur, wenn es Probleme macht. Keine Wirkung auf NVIDIA oder Intel.
help.CompileThreads|Wie viele CPU-Threads die Shader bauen (beim ersten Start und w\u00e4hrend des Spielens). Auto: 3/4 der CPU (die H\u00e4lfte bei kleinen CPUs mit Low end). Max: alle (schnellster erster Start). Fewer: die H\u00e4lfte. Few: ein Viertel.\nBei einem Absturz w\u00e4hrend des Shader-Baus (amdxc64 im Log): probier Fewer.
help.Coop|Koop f\u00fcr zwei Spieler, experimentell. On: Im Spiel \u00f6ffnet F6 das Koop-Men\u00fc: Ein Spieler hostet, der andere tritt mit der Adresse des Hosts bei (gleiches Netzwerk oder ein VPN wie Hamachi oder ZeroTier; UDP-Port 7790 beim Host offen).\nBeide Spieler brauchen dieselbe Version. Die Panels erscheinen \u00fcber dem Spiel in Borderless oder Windowed, nicht in Fullscreen. Missionen werden noch nicht synchronisiert.
help.DepthOfField|Die Tiefensch\u00e4rfe des Spiels (Hintergrund oder Vordergrund werden um das Fokussierte unscharf, beim Zielen, in Zwischensequenzen und in der Handykamera). Standardm\u00e4\u00dfig Off: alles scharf. Eine \u00c4nderung baut einmalig ein paar Shader neu (Sekunden).
help.Window|Borderless: f\u00fcllt den Bildschirm, ohne den Anzeigemodus zu \u00e4ndern (am besten mit Alt+Tab). Fullscreen: \u00fcbernimmt die Anzeige. Windowed: ein normales Fenster.\nBorderless (No Signal fix): nur f\u00fcr 240-Hz+-Monitore, die im Spiel schwarz werden ('No Signal'): Windows setzt das Bild weiter zusammen (etwas weniger fl\u00fcssig).
help.Controls|Auto: Maus und Tastatur mit 1:1-Zielen, bis ein Controller benutzt wird. Mouse and keyboard: immer. Controller only: Maus und Tastatur aus.\nF10 > Controls belegt Tasten im Spiel neu.
help.Overlay|Zeigt das F9-Leistungs-Overlay von Anfang an (Bildrate, Upscaler, Frame Generation, RT, Anti-Lag, Speicher). F9 schaltet es im Spiel in jedem Fall um.
help.Compile|Ein Shader, dem das Spiel zum ersten Mal begegnet.\nSmooth (Standard): keine Wartezeiten; Dinge k\u00f6nnen versp\u00e4tet aufpoppen, ein seltener einmaliger Effekt (Gesicht, Haare) kann falsch aussehen, bis er neu gezeichnet wird.\nComplete: Das Spiel wartet darauf: nichts fehlt, aber es ruckelt, bis alle Shader kompiliert sind (vorher Tools > Shader kompilieren).
help.Theme|Die Farben dieses Launchers sowie des F10-Men\u00fcs und F9-Panels im Spiel.\nPurple: Neonnacht mit Palmensilhouetten. Red: Schwarz und Rot mit schwachem Carbon-Geflecht. Midnight: Schiefer-Marineblau und elektrisches Cyan mit Mikropunkt-Raster. Santos: Graphit und Smaragdgr\u00fcn mit Los-Santos-Skyline-Silhouetten an den Seiten. Gold: Obsidian und edles Gold mit schwachem Goldmuster. Synth: Mitternachtspflaume und Neonrosa mit Retro-Gitterlinien. Slate: sauberes neutrales Studiograu mit k\u00fchlen Silberakzenten, ohne Muster. Red, Santos und Gold geben den Spielmen\u00fcs den dunklen Look (JAXE_THEME red); die anderen behalten die Farben des Spiels. Der Launcher wechselt die Farbe sofort, ohne Neustart.
help.AutoHideHelp|Off (Standard): Die untere Hilfeleiste bleibt auf den Einstellungs-Tabs sichtbar. On: Sie bleibt ausgeblendet, bis die Maus direkt \u00fcber einer Einstellung steht.
help.Language|Die Sprache der Launcher-Texte: Tabs, Titel, Beschriftungen, Hilfe und Buttons. Sie wechselt sofort, ohne Neustart. Texte ohne \u00dcbersetzung bleiben auf Englisch.
help.ModMenu|VISE-Mod-Men\u00fc und Script-Extender (von Dritten, MIT; wird einmal geladen). F4 oder Einfg \u00f6ffnet es. Enth\u00e4lt 3 mitgelieferte Luau-Mods in bin\\scripts (Autosave alle 5 Min., EarnedIt-F5-Erfolge, Nap Mod auf B\u00e4nken/St\u00fchlen; Tools > VISE-Skripte \u00f6ffnen). Nur Offline-Einzelspieler.\nOff: wird gar nicht geladen.
help.Ultrawide|Rendert in Ultrawide-Gr\u00f6\u00dfe mit passendem Sichtfeld und HUD (eine kostenlose Community-Mod, wird einmal vom Autor geladen).\nAuto: die eigene Gr\u00f6\u00dfe dieses Monitors (nur wenn breiter als 16:9). Off: 16:9 mit schwarzen Balken an den Seiten. Schwerer als 16:9: mit FSR oder XeSS kombinieren.\nKann die Pausenkarte kaputt machen; bei Auff\u00e4lligkeiten auf Off stellen.
help.D_texture_detail|Textursch\u00e4rfe. Niedriger spart Videospeicher (8-GB-Karten: 1 Stufe runter).
help.D_texture_streaming_quality|Wie schnell und wie viel das Spiel Texturen nachl\u00e4dt. H\u00f6her braucht mehr Videospeicher und Festplattentempo.
help.D_lod_scale|Wie weit entfernt Geb\u00e4ude und Objekte ihre vollen Details behalten. Niedriger ist schneller (0.5 = +2 bis 3 fps).
help.D_grass_lod|Wie weit Gras und Pflanzen gezeichnet werden. Niedriger ist schneller.
help.D_small_cull_threshold|Bei h\u00f6heren Zahlen verschwinden kleine ferne Objekte fr\u00fcher (schneller, mehr Pop-in). 0: alles wird gezeichnet.
help.D_directional_shadow_quality|Detail der Sonnenschatten. Hohe GPU-Last bei ultra.
help.D_reflection_quality|Detail der Reflexionen (Wasser, Glas, Autos).
help.D_global_illumination_quality|Qualit\u00e4t des Streulichts. Low ist schneller, flackert aber; medium (das von Low end) nicht. Ultra wird nicht angeboten: Es sprenkelt Reflexionen mit bunten Punkten.
help.D_volumetrics_quality|Nebel, Wolken und Lichtstrahlen. Hohe GPU-Last bei high und ultra.
help.D_particle_quality|Rauch, Funken und Explosionen.
help.D_hair_gpu_memory_budget|Haardetail und sein Videospeicher.
help.D_rt_directional_shadows|Raytracing-Sonnenschatten (nur Series X).
help.D_rt_dynamic_shadows|Raytracing-Schatten bewegter Objekte (nur Series X). Off ist schneller.
help.D_motion_blur|Die Bewegungsunsch\u00e4rfe des Spiels. Auf jedem PC standardm\u00e4\u00dfig aus (Profile = off); On bringt sie zur\u00fcck.
help.Vignette|Die abgedunkelten Bildschirmr\u00e4nder. Auf jedem PC standardm\u00e4\u00dfig aus; On bringt die des Spiels zur\u00fcck.
help.D_upscaler_sharpening|Sch\u00e4rfen nach FSR oder XeSS. Zieh den Regler in 10-%-Schritten: 0 % ist aus, 100 % am st\u00e4rksten. Profile: der Wert des Profils.
help.RayTracing|Die Raytracing-Beleuchtung, -Reflexionen und -Schatten des Spiels. Keine Launcher-Wahl: Ohne sie wird die Beleuchtung schwarz.\nOn: die des Spiels. Off: nutzt das Series-S-Profil, den eigenen Modus des Spiels ohne Raytracing (am schnellsten, etwas weniger Details).\nProfile: On bei High end (Series X), Off bei Low end (Series S).
help.CrashData|Nur wenn das Spiel abst\u00fcrzt ('device removed'): Der Treiber merkt sich, was die Karte tat, sodass das Log den abgest\u00fcrzten Shader nennt. Etwas langsamer. Einschalten, bis zum Absturz spielen, dann Tools > Logs speichern und die zip senden.
help.Hdr|HDR10-Bild auf einem HDR-Monitor. Schalte zuerst HDR in Windows ein (Einstellungen > System > Anzeige > HDR verwenden); ohne bleibt das Bild SDR.\nMen\u00fcs und HUD liegen bei 200 Nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). Frame Generation funktioniert damit.
help.FirstPerson|Startet in der Ego-Perspektive (Kamera auf Augenh\u00f6he der Figur). V (Kamera: nah, fern, Ego) oder das F10-Men\u00fc wechselt sie im Spiel.
help.Prompts|Welche Tastensymbole das Spiel zeigt. Auto: PlayStation-Symbole mit angeschlossenem DualSense/DualShock, Tastenkappen mit Mouse and keyboard, sonst Xbox. Gilt ab dem n\u00e4chsten Start.
help.Intro|Skip: direkt ins Spiel, an den Startvideos vorbei. Play: zeigt sie.
help.Ultimate|On: Das Spiel bekommt die Inhalte der Ultimate Edition (das Ultimate-Upgrade und sein Zusatzpaket; Saves damit brauchen sie). Off: nur die Standard Edition.
help.StreamBudget|Wie viel Kartenspeicher das Spiel zum Streamen von Texturen und Geb\u00e4uden nutzt. Auto: auf Karten ab 10 GB w\u00e4hrend des Spielens verwaltet, mit 2 GB Reserve zur schnellen Gr\u00f6\u00dfe (3600 MB Series X, 2000 MB Series S); auf Karten unter 10 GB (z. B. 8 GB) ein fester Pool (2000 MB Series S / Low end, oder bis zu einem Drittel der Karte bei Series X). W\u00e4hle einen 100-MB-Schritt (1600\u20136000 MB) zum Feinabstimmen. Unscharfer oder sp\u00e4ter Boden/W\u00e4nde: gr\u00f6\u00dfer w\u00e4hlen. Bildrate halbiert sich nach Minuten: kleiner w\u00e4hlen.
help.Mods|On: Jede .dll- und .asi-Mod im Ordner mods (Tools > Mods-Ordner \u00f6ffnen) wird beim Spielstart geladen, sodass Mods ohne eigenen Build geteilt werden k\u00f6nnen. Off: keine wird geladen (um zu testen, ob eine Mod ein Problem verursacht).
help.D_exposure|Helligkeit des fertigen Bildes in Stufen (EV): unter 0 dunkler, \u00fcber 0 heller. Zieh den Regler in 0.25-EV-Schritten (-1.00 bis +1.00). Profile: der Wert des Profils. Auch live im Spiel (F10 > Picture).
help.Extra|Zum Testen: KEY=value-Paare, getrennt durch ';' (nur JAXE_-Namen), zuletzt \u00fcber allem oben angewendet. Leer lassen, au\u00dfer dir wurde gesagt, was hier stehen soll. Tippst du einen JAXE_-Namen, schl\u00e4gt es Schalter vor; der Button Schalter listet alle auf.
tool.Compile Shaders|Shader kompilieren
tooldesc.Compile Shaders|Kompiliert jetzt alle Shader, denen das Spiel begegnet ist, mit allen CPU-Kernen in einem Fenster mit Fortschritt (beim ersten Mal 10 bis 30 Minuten). Danach startet das Spiel ohne Kompilieren.
tool.Save Logs|Logs speichern
tooldesc.Save Logs|Packt die neuesten Logs und Einstellungen in eine zip auf deinem Desktop, f\u00fcr einen Bugreport.
tool.Reset Game Settings|Spiel zur\u00fccksetzen
tooldesc.Reset Game Settings|Setzt die Einstellungen im Spiel (F10) auf Standard zur\u00fcck. Die Auswahl im Launcher bleibt.
tool.Fix Shaders|Shader reparieren
tooldesc.Fix Shaders|Legt den Shader-Cache beiseite, wenn das Bild kaputt aussieht oder das Spiel beim Laden abst\u00fcrzt. Der n\u00e4chste Start kompiliert alles neu.
tool.Shader Cache Folder|Shader-Cache-Ordner
tooldesc.Shader Cache Folder|Wo die kompilierten Shader liegen (mehrere GB). Standard: %LOCALAPPDATA%\\jaxe\\cache auf C:. W\u00e4hle einen Ordner auf einem anderen Laufwerk, um den Cache dorthin zu verschieben; er wird verschoben, nichts wird neu kompiliert.
tool.Import Save Folder|Save-Ordner-Import
tooldesc.Import Save Folder|W\u00e4hle einen Ordner (nicht gezippt) mit deinem Save: die SARC0000~...-Ordner oder einen Ordner dar\u00fcber (der Datenordner einer ganzen alten Installation geht auch). Dein jetziger Save wird vorher gesichert.
tool.Import Save|Save importieren
tooldesc.Import Save|W\u00e4hle eine zip mit deinem Save (die SARC0000~...-Ordner, in beliebiger Tiefe) oder die jaxe.exe einer anderen Installation, um deren Save zu kopieren. Dein aktueller Save wird vorher gesichert.
tool.Reset All Settings|Alles zur\u00fccksetzen
tooldesc.Reset All Settings|Jede Launcher-Einstellung zur\u00fcck auf Standard (Spielordner, Cache-Ordner und Design bleiben). Im Spiel setzt F10 > Controls > Reset auch die eigenen Einstellungen des Spiels zur\u00fcck.
tool.Load Save Preset|Save-Preset laden
tooldesc.Load Save Preset|Starte mit einem der mit jaxe gelieferten Saves (saves\\presets): zwei Saves vom Story-Anfang, ein 70-%-Save oder ein 100-%-Save. Dein jetziger Save wird vorher gesichert.
tool.Open Mods Folder|Mods-Ordner \u00f6ffnen
tooldesc.Open Mods Folder|Mods: Leg die .dll oder .asi einer Mod hier ab; sie l\u00e4dt beim n\u00e4chsten Spielstart (System > Mods schaltet alle aus). Teile Mods als diese Dateien.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames ist die Frame Generation des Grafiktreibers selbst: Nur AMD Software (Adrenalin) schaltet sie ein (Gaming > Graphics > AMD Fluid Motion Frames). Das \u00f6ffnet AMD Software. Stell hier Frame Generation auf Off, solange sie an ist (zwei Generatoren gleichzeitig verschmieren das Bild).
tool.Open Logs|Logs \u00f6ffnen
tooldesc.Open Logs|Jeder Lauf schreibt ein Log und die genauen Einstellungen, die er nutzte. H\u00e4ng sie an, wenn du ein Problem meldest.
tool.Get XeSS|XeSS herunterladen
tooldesc.Get XeSS|L\u00e4dt Intel XeSS (Upscaler und Frame Generation) aus dem offiziellen Intel-Release herunter und richtet es ein, rund 60 MB. Passiert auch von selbst, wenn XeSS zum ersten Mal gew\u00e4hlt wird.
tool.Get ANR FG|ANR FG herunterladen
tooldesc.Get ANR FG|L\u00e4dt Apex Neural Rendering FG (V.B20) aus seinem GitHub-Release nach bin\\OptiScaler\\custom herunter und richtet es ein. Passiert auch von selbst, wenn ANR zum ersten Mal gew\u00e4hlt wird.
tool.Open VISE Scripts Folder|VISE-Skripte \u00f6ffnen
tooldesc.Open VISE Scripts Folder|VISE-Luau-Mods (.luau): Leg sie hier ab; sie laden bei eingeschaltetem Mod-Men\u00fc (System > Mod-Men\u00fc).
tool.Export Settings|Settings exportieren
tooldesc.Export Settings|Speichert alle Launcher-Einstellungen in einer Datei (zum Aufbewahren, f\u00fcr einen anderen PC oder zum Teilen). Der Spielordner bleibt au\u00dfen vor; der Shader-Cache-Ordner auch.
tool.Import Settings|Settings importieren
tooldesc.Import Settings|L\u00e4dt Launcher-Einstellungen aus einer exportierten Datei. Dein Spielordner, Shader-Cache-Ordner und die Erweiterten Schalter bleiben, wie sie sind.
tool.Check Updates|Nach Updates suchen
tooldesc.Check Updates|Sucht nach einem neueren Release. Deine Einstellungen, Saves, dein Shader-Cache und deine Logs bleiben. Hinweis: Das Update \u00fcberschreibt jaxe.ps1 mit dem Standard-Launcher; sichere die Datei oder installiere jaxe+ danach neu.
ctl.note|Standardbelegung (v2026.12.09.2) f\u00fcr Controller-Layout 1/3. Live im Spiel neu belegen \u00fcber F10 -> Controls (F10 -> Controls -> Reset stellt den Standard wieder her) oder bin\\bindings.ini bearbeiten (Tasten durch Komma getrennt).
ctl.noBindings|bindings.ini wurde noch nicht erstellt. Sie erscheint im Ordner bin, sobald du im Spiel eine Taste \u00e4nderst (F10 > Controls) oder nach dem ersten Spielstart mit dieser Version.
sw.title|Schalter - JAXE_-Referenz
sw.note|Erweiterte Schalter sind KEY=value-Paare, getrennt durch ';' (nur JAXE_-Namen), zuletzt \u00fcber allem anderen angewendet. \u201eStandard\u201c ist, was der Launcher setzt, wenn jede Auswahl auf Standard steht; \u201eAktiv\u201c ist, was der n\u00e4chste Start mit deiner Auswahl setzt (ein abweichender Wert erscheint in der Akzentfarbe). W\u00e4hle eine Zeile, \u00e4ndere den Wert, dann Einf\u00fcgen.
sw.colName|Name
sw.colStock|Standard
sw.colActive|Aktiv
sw.colDesc|Funktion / Leistungseinfluss
sw.pick|W\u00e4hle oben einen Schalter, um zu sehen, was er tut.
sw.value|Wert
sw.insert|Einf\u00fcgen
sw.status|Doppelklicke eine Zeile oder klicke auf Einf\u00fcgen, um sie zu den Erweiterten Schaltern hinzuzuf\u00fcgen.
sw.pickFirst|W\u00e4hle zuerst einen Schalter in der Liste.
sw.semi|Ein Wert darf kein Semikolon enthalten.
sw.added|{0}={1} zu den Erweiterten Schaltern hinzugef\u00fcgt.
sw.hwYes|Schalter in der Akzentfarbe gelten f\u00fcr deine Hardware: {0} ({1}, {2}).
sw.hwNo|F\u00fcr deine Hardware gelten keine GPU-spezifischen Schalter: {0} ({1}, {2}).
sw.vramUnknown|VRAM unbekannt
sw.genUnknown|Generation unbekannt
g.On foot|Zu Fu\u00df
g.In a vehicle|Im Fahrzeug
g.Everywhere|\u00dcberall
g.jaxe keys|jaxe-Tasten
g.Launcher hotkeys|Launcher-Hotkeys
g.W A S D / Mouse|W A S D / Maus
g.Left / Right Mouse|Linke / Rechte Maustaste
g.Tab (hold)|Tab (halten)
g.C / Middle Mouse|C / Mausrad-Klick
g.Caps Lock / Mouse 4|Caps Lock / Maus 4
g.Aircraft|Flugzeuge
g.Alt (hold)|Alt (halten)
g.Move / Look|Bewegen / Umsehen
g.Shoot / Aim|Schie\u00dfen / Zielen
g.Sprint|Sprinten
g.Jump / Climb|Springen / Klettern
g.Crouch / Stealth|Ducken / Schleichen
g.Reload / Melee|Nachladen / Nahkampf
g.Cover|Deckung
g.Interact / Talk|Interagieren / Sprechen
g.Enter vehicle|Fahrzeug betreten
g.Weapon wheel|Waffenrad
g.Look behind|Nach hinten sehen
g.Focus / Special (LS + RS)|Fokus / Spezial (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|Kamera: Nah -> Fern -> Ego -> Nah
g.Gas / Brake-Reverse / Steer|Gas / Bremse-R\u00fcckw\u00e4rts / Lenken
g.Handbrake|Handbremse
g.Leave vehicle|Fahrzeug verlassen
g.Horn|Hupe
g.Radio (Left Arrow or 3 too)|Radio (auch Pfeil links oder 3)
g.Vehicle weapons (bumpers)|Fahrzeugwaffen (Bumper)
g.Lean forward / back|Vor- / Zur\u00fccklehnen
g.B button (vehicle action)|B-Taste (Fahrzeugaktion)
g.W A S D stick, Shift throttle, Ctrl brake|Stick auf W A S D, Shift Gas, Ctrl Bremse
g.Pause menu / Map|Pausenmen\u00fc / Karte
g.Phone|Handy
g.D-pad down|Steuerkreuz runter
g.D-pad right|Steuerkreuz rechts
g.Accept / Back|Best\u00e4tigen / Zur\u00fcck
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|Die Maus bewegt den rechten Stick (Schlossknacken, Autoklau, Angeln)
g.Right stick by keys|Rechter Stick per Tasten
g.In-game settings and key rebinding|Spieleinstellungen und Tastenbelegung
g.Performance panel (Full -> FPS only -> Off)|Leistungspanel (Voll -> Nur FPS -> Aus)
g.Copy the current frame (panel included) to the clipboard|Aktuelles Bild (samt Panel) in die Zwischenablage kopieren
g.First-person toggle (also the mod menu when enabled)|Ego-Perspektive umschalten (auch das Mod-Men\u00fc, wenn aktiv)
g.Mouse capture toggle|Mausfang umschalten
g.Co-op menu (when enabled)|Koop-Men\u00fc (wenn aktiv)
g.Fullscreen / Window|Vollbild / Fenster
g.Switch tabs|Tabs wechseln
g.Cycle tabs|Durch Tabs wechseln
g.Launch (PLAY - F5)|Starten (SPIELEN - F5)
g.Clear search / Close|Suche leeren / Schlie\u00dfen
sw.JAXE_FRAME_RATE|Bildraten-Limit. 0 = unbegrenzt; 30 l\u00e4sst das Spiel mit seinen eigenen 30 laufen, damit Frame Generation 60 zeigen kann. H\u00f6here Limits kosten GPU-Zeit.
sw.JAXE_RESOLUTION|Gr\u00f6\u00dfe, in der Bild und HUD gerendert werden (BxH). Nicht gesetzt = die eigene Gr\u00f6\u00dfe des Spiels (4K auf Series X). Niedriger ist schneller.
sw.JAXE_UPSCALER|Unser Upscaler: fsr, xess oder off. Frame Generation braucht fsr oder xess.
sw.JAXE_UPSCALER_SCALE|Render-Skalierung: 1.0 nativ, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. Niedriger = schneller, weicher.
sw.JAXE_FSR_VERSION|Erzwingt die FSR-Version (Upscaler und Frame Generation). Nicht gesetzt = die neueste, die der Treiber bietet.
sw.JAXE_FRAME_GENERATION|Multiplikator der Frame Generation, genutzt mit JAXE_FRAME_GENERATOR. Fl\u00fcssigere Bewegung, aber kein h\u00f6heres Spieltempo; ab etwa 40 echten fps nutzen.
sw.JAXE_FRAME_GENERATOR|Welcher Frame-Generator: fsr oder dlss (Apex ANR FG l\u00e4uft \u00fcber dlss).
sw.JAXE_FSR_FG_VERSION|Version der FSR-Frame-Generation; 3.1 wird auf Karten au\u00dferhalb der RX-9000-Serie genutzt.
sw.JAXE_XESS_FG|Anzahl der XeSS-Frame-Generation-Bilder (2, 3 oder 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: weniger Eingabeverz\u00f6gerung. Funktioniert mit FSR-2x-Frame-Generation oder ohne; nicht mit XeSS oder der Frame Generation von OptiScaler.
sw.JAXE_REFLEX|Reflex-Schalter. Der Launcher setzt ihn f\u00fcr Apex ANR FG auf off (\u00fcber OptiScaler hielt er jedes Bild etwa 200 ms zur\u00fcck).
sw.JAXE_EVEN_PACING|Beginnt Bilder gleichm\u00e4\u00dfig mit Frame Generation, damit ein fr\u00fch begonnenes Aufhol-Bild nicht als Ruckeln auff\u00e4llt.
sw.JAXE_DISPLAY_MODE|Fenstermodus: borderless, fullscreen oder windowed.
sw.JAXE_BORDERLESS|1 erzwingt borderless gegen\u00fcber der eigenen Einstellung des Spiels; 0 f\u00fcr Windowed. Alt+Enter wechselt weiterhin im Spiel.
sw.JAXE_BORDERLESS_SHORT|Fenster 1 px k\u00fcrzer (der No-Signal-Fix f\u00fcr 240-Hz+-DSC-Monitore). Etwas weniger fl\u00fcssig; die Taskleiste kann sichtbar sein.
sw.JAXE_NO_TEARING|No-Tearing-Modus, genutzt mit dem No-Signal-Fix: Windows setzt das Bild weiter zusammen.
sw.JAXE_CONTROLS|Eingabe: auto, mnk (Maus und Tastatur) oder pad (Controller).
sw.JAXE_MNK|0 schaltet die native Maus und Tastatur aus (Controller only).
sw.JAXE_PROMPTS|Tastensymbole: keys, playstation oder xbox.
sw.JAXE_FIRST_PERSON|Schaltet die Ego-Perspektive ein (F7 wechselt sie im Spiel).
sw.JAXE_HDR|HDR10-Ausgabe. Braucht Windows-HDR f\u00fcr den Monitor, sonst bleibt das Bild SDR.
sw.JAXE_HDR_PAPER_WHITE|Helligkeit der SDR-Men\u00fcs und des HUD in Nits bei aktivem HDR.
sw.JAXE_STREAM_AUTO|Das Spiel verwaltet den Streaming-Speicherpool nach dem Kartenspeicher, bis hinunter zu JAXE_STREAM_FLOOR_MB nur, solange sich die Karte f\u00fcllt.
sw.JAXE_STREAM_FLOOR_MB|Untergrenze dieses automatischen Pools (3600 Series X, 2000 Series S). Zu niedrig l\u00e4sst Boden und B\u00e4ume fehlen.
sw.JAXE_CARD_BUDGET_MB|Test: l\u00e4sst das Spiel laufen, als betr\u00fcge das Speicherbudget der Karte so viele MB (bei einer 8-GB-Karte etwa 7000).
sw.JAXE_SHADER_OPT|Optionen f\u00fcr schnellere Shader-\u00dcbersetzung (natives 16-Bit, einfache Multiplikation, exaktes min/max und Half-Rundung). Eine \u00c4nderung kann die Shader einmal neu bauen.
sw.JAXE_FEED_DIRECT|Grafik-Heap direkt aus dem Titelspeicher gef\u00fcttert: etwa +17 % fps auf einer RX 9070 XT.
sw.JAXE_PIPELINE_SMOOTH|Sanfte Shader-Kompilierung beim Spielen (Compile: Smooth): Erstmals auftretende Pipelines bremsen das Bild weniger.
sw.JAXE_PRELOAD_THREADS|Shader-Build-Threads: low, medium oder max. Weniger hilft, wenn eine Kompilierung abst\u00fcrzt (amdxc64) oder CPU und RAM knapp sind.
sw.JAXE_LOAD_RESET|0 schaltet das automatische Zur\u00fccksetzen der Bilder nach dem Laden aus (der Launcher schaltet es auf Karten unter 12 GB ein).
sw.JAXE_HEAP_FIRST_LANE|AMD-Absturzfix, Teil 1: Descriptor-Heap-Indizes werden als ein Wert pro Wave gelesen. 0 schaltet es ab.
sw.JAXE_MESH_COUNTS|AMD-Absturzfix, Teil 2: Mesh-Programme geben die Anzahlen an, die sie wirklich schreiben.
sw.JAXE_OWNED_SLAB|Verhindert GPU-eigene Kopien in gemeinsamen Heaps, um GPU-H\u00e4nger beim Welt-Laden auf AMD-RX-7000-Karten (RDNA 3) zu vermeiden.
sw.JAXE_D3D12_DRED|Absturzdaten: zeichnet Details zu GPU-Abst\u00fcrzen auf. Kostet Bildrate (anderswo etwa 13 % gemessen); nur nutzen, um einen Absturz einzufangen.
sw.JAXE_PERF_OVERLAY|F9-Leistungspanel beim Start an.
sw.JAXE_NO_MODS|1 l\u00e4dt keine Mods aus dem Ordner mods.
sw.JAXE_OWNED_ADDONS|0 = Standard Edition: keine Inhalte des Ultimate-Upgrades oder Zusatzpakets.
sw.JAXE_COOP|Koop f\u00fcr zwei Spieler (experimentell) geladen und wartend; hosten oder beitreten mit F6, LAN oder VPN.
sw.JAXE_VIGNETTE|Bringt die abgedunkelten Bildschirmr\u00e4nder des Spiels zur\u00fcck (standardm\u00e4\u00dfig aus).
sw.JAXE_DOF|Beh\u00e4lt die Tiefensch\u00e4rfe des Titels (standardm\u00e4\u00dfig aus); ein paar Programme werden einmal neu \u00fcbersetzt.
sw.JAXE_THEME|Dunkler Look f\u00fcr die F9-/F10-Overlays des Spiels (gesetzt von den Designs Red, Santos und Gold).
log.mods|ANGEPASSTE LAUNCHER-EDITION (GEGEN\u00dcBER DEM ORIGINAL-JAXE)\n------------------------------------------------------------\n\n1. Designs und Farben\n   - Sieben Designs unter System > Design: Purple (Sonnenuntergangs-Goldorange mit Palmensilhouetten unten rechts), Red (Karmesinrot mit dezentem Carbon-Geflecht), Midnight (Schiefer-Marineblau und elektrisches Cyan mit Mikropunkt-Raster), Santos (Graphit und Smaragdgr\u00fcn mit seitlich gerahmten Los-Santos-Skyline-Silhouetten), Gold (Obsidian und edles Gold mit gekacheltem Wasserzeichenmuster), Synth (Outrun-Pflaume und Neon-Rosa-Magenta mit Retro-Gitterlinien) und Slate (sauberes neutrales Studiograu mit k\u00fchlen Silberakzenten).\n   - Der Live-Wechsel zeichnet das ganze Fenster, Regler, Karten, Hintergr\u00fcnde, die obere Akzentleiste und die Windows-11-Titelleiste in einem einzigen Frame ohne Neustart neu.\n   - Red, Santos und Gold stellen die F9-/F10-Overlays im Spiel auf den Dunkelmodus (JAXE_THEME=red), und jedes Design exportiert JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).\n   - UI-Skalierung unter System: Auto oder 75%-150% skaliert Schriften, Zeilenh\u00f6hen, Seitenleiste, Karten und Schaltfl\u00e4chen f\u00fcr 1080p-, 1440p- oder 4K-Bildschirme. Die optional automatisch ausblendbare Hilfeleiste (standardm\u00e4\u00dfig aus) erscheint nur, solange der Mauszeiger \u00fcber einer Einstellung steht.\n   - Anzeigen f\u00fcr maximale Qualit\u00e4t: die Profilkarte \u2605 Ultra - Maxed PC unter Spielen sowie \u2605-Markierungen bei den Optionen mit maximaler Qualit\u00e4t in Grafik und Details.\n   - jaxe+ in Titelleiste und Seitenleiste im Akzentfarbton des Designs sowie eigene dunkle Bildlaufleisten auf jeder Seite, die dem Design folgen.\n   - GPU-bewusste Schalter: Die Schalter-\u00dcbersicht hebt die JAXE_-Schalter hervor, die f\u00fcr deine erkannte GPU wichtig sind.\n   - Startinfos kopieren unter Tools kopiert erkannte GPU/VRAM, aktives Profil, Aufl\u00f6sung, Upscaler und JAXE_-Schalter zur Fehlersuche in die Zwischenablage.\n   - Elf Sprachen unter System > Sprache mit zweisprachigen Namen wie Espa\u00f1ol (Spanish): English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. Eine Auswahl \u00fcbersetzt den ganzen Launcher sofort, ohne Neustart.\n\n2. Responsives Layout, Skalierung und Fensterspeicher\n   - Seiten werden horizontal bis maximal 1000 px Breite zentriert; Schriften wachsen bis 1.20x, und Steuerelemente werden mit dem Fenster von 420 auf 540 px breiter.\n   - Untere Leiste (92 -> 62 px) und SPIELEN-F5-Button (56 -> 40 px) schrumpfen bei maximiertem Fenster allm\u00e4hlich f\u00fcr mehr vertikalen Platz, w\u00e4hrend das Hilfepanel dynamisch w\u00e4chst (bis 260 px), damit lange Beschreibungen nie abgeschnitten werden.\n   - Doppelt gepuffertes Fenster mit ResizeEnd-Layout-Updates f\u00fcr sanftes Ziehen, dazu winpos.json f\u00fcr Fenstergr\u00f6\u00dfe, -position und maximierten Zustand.\n\n3. Globale Tab-\u00fcbergreifende Suche\n   - Das Suchfeld der Seitenleiste (Ctrl+F) schl\u00e4gt Einstellungsnamen vor und filtert Grafik, Details und System gemeinsam in einer einheitlichen Suchergebnis-Ansicht mit den Tags [Grafik], [Details] und [System] und Live-Steuerelementen.\n   - Das Leeren des Felds, ein Klick auf x oder Esc beendet die Suche und stellt den vorherigen Tab wieder her.\n\n4. Eigene Regler und wiederhergestellte Upscaler-Stufen\n   - Zum Design passende Regler auf Details f\u00fcr Sch\u00e4rfe (0 % Off bis 100 % in 10-%-Schritten) und Belichtung (-1.00 bis +1.00 EV in 0.25-Schritten), jeweils mit einem Profile-Umschalter.\n   - Ultra Quality (0.77x) und Ultra Performance (0.33x) bei Upscale-Qualit\u00e4t und Start-Skalierung wiederhergestellt, dazu erweiterte FSR-/Upscaler-Verh\u00e4ltnis-Tooltips.\n\n5. Verfolgung ge\u00e4nderter Einstellungen und Reset pro Tab\n   - Ge\u00e4nderte Einstellungen zeigen einen Akzentpunkt und ein get\u00f6ntes Label, mit Live-Z\u00e4hlern auf den Tabs Grafik, Details und System sowie einem Badge [n eigene Anpassungen] in der Startleiste.\n   - Die Buttons Tab zur\u00fccksetzen oben rechts setzen nach Best\u00e4tigung nur die Einstellungen ihres Tabs auf Standard zur\u00fcck.\n\n6. Play-Tab-Upgrades, eigene Profil-Slots und Auto-Backups\n   - Erweiterte Preset-Karten \u2605 Ultra - Maximaler PC, High End - Series X und Low End - Series S, live angezeigte Shader-Cache-Gr\u00f6\u00dfe (GB) und Mod-Z\u00e4hler auf der Hardware-Karte sowie Schnell\u00f6ffnen-Buttons f\u00fcr Spielordner und Saves/Daten.\n   - Zwei dauerhafte eigene Profil-Slots (Slot 1 und Slot 2 in profiles.json) zum Wechseln der kompletten Einrichtung mit einem Klick.\n   - Automatische rollierende Save-Backups (data\\<title id>\\auto-backups\\, die 3 neuesten Kopien bleiben) vor jedem Start.\n\n7. Tastenk\u00fcrzel, ? Steuerung und Schalter-Referenzen\n   - SPIELEN-F5-Startbutton; 1-6 (oder NumPad 1-6) springen zu Tabs; Ctrl+Tab wechselt durch die Tabs; F5 oder Ctrl+Enter startet; Esc verl\u00e4sst Textfelder oder leert die Suche.\n   - Der Button ? Steuerung auf System \u00f6ffnet eine zum Design passende Anleitung v2026.12.09.2 zu Tastatur, Maus, jaxe-Tasten und Launcher-Hotkeys mit einem Ein-Klick-Button bindings.ini \u00f6ffnen.\n   - Der Button Schalter (mit Zahnrad) auf System listet jeden JAXE_-Schalter, den der Launcher kennt, mit Standardwert, Wert f\u00fcr den n\u00e4chsten Start und Funktion; Einf\u00fcgen f\u00fcgt ihn zu den Erweiterten Schaltern hinzu. Das Feld Erweiterte Schalter schl\u00e4gt au\u00dferdem Schalternamen f\u00fcr den ersten Eintrag vor.\n\n8. Changelog mit Doppelansicht und Tools-Feinschliff\n   - Umschalten zwischen Launcher Mods und den Notizen von Official Release (lokal oder aus dem Projekt-Repository geladen, mit Offline-Fallback).\n   - Breitere 176 x 42 Tools-Buttons, damit lange Beschriftungen nie abgeschnitten werden, dazu vollst\u00e4ndiger unterer Scroll-Abstand zur Startleiste.
tool.Copy Launch Info|Startinfos kopieren
tooldesc.Copy Launch Info|Kopiert erkannte GPU/VRAM, aktives Profil, Aufl\u00f6sung, Upscaler und JAXE_*-Schalter zur Fehlersuche in die Zwischenablage.
msg.launchInfoCopied|Startinfos in die Zwischenablage kopiert!
'@
foreach ($DeP2Ln in ($DeP2Data -split "`r?`n")) { if ($DeP2Ln -match '^([^|]+)\|(.*)$') { $i18n[$LangDe][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
# T\u00fcrk\u00e7e (Turkish) - Part 1: tabs, search, pages, setting row labels, Play tab, footer and buttons. Part 2 (help texts, Tools,
# Controls, Switches, Changelog, Official Release) is not translated yet: T / TL fall back to English for every missing key.
$trData = @'
nav.Play|Oyna
nav.Graphics|Grafik
nav.Detail|Ayr\u0131nt\u0131
nav.System|Sistem
nav.Tools|Ara\u00e7lar
nav.Changelog|De\u011fi\u015fiklikler
btn.play|OYNA - F5
btn.resetTab|S\u0131f\u0131rla
btn.controls|? Kontroller
btn.switches|Anahtarlar
footer.launchWith|\u015eUNUNLA BA\u015eLAT
footer.tweak|\u00f6zel ayar
footer.tweaks|\u00f6zel ayar
search.placeholder|Ayar ara...
search.title|Arama sonu\u00e7lar\u0131
search.none|Aramanla e\u015fle\u015fen ayar yok.
search.found.one|{0} ayar Grafik, Ayr\u0131nt\u0131 ve Sistem sayfalar\u0131nda bulundu. Buradaki de\u011fi\u015fiklikler an\u0131nda uygulan\u0131r.
search.found.many|{0} ayar Grafik, Ayr\u0131nt\u0131 ve Sistem sayfalar\u0131nda bulundu. Buradaki de\u011fi\u015fiklikler an\u0131nda uygulan\u0131r.
slot.Load|Y\u00fckle
slot.Save|Kaydet
slot.word|Yuva
slot.load3|Y\u00fckle Yuva 3
slot.save3|Kaydet Yuva 3
slot.load4|Y\u00fckle Yuva 4
slot.save4|Kaydet Yuva 4
play.gameFolder|Oyun klas\u00f6r\u00fc
play.browse|G\u00f6zat...
play.openGame|Oyun Klas\u00f6r\u00fc
play.openSaves|Kay\u0131tlar ve Veriler
play.profile|Profil
play.detect|Bu PC i\u00e7in en iyi ayarlar\u0131 alg\u0131la
play.tune|Bu fps i\u00e7in ayarla (oyunu \u00e7al\u0131\u015ft\u0131r\u0131r)
play.tuneNote|Ayarlama bir k\u0131yaslama \u00e7al\u0131\u015ft\u0131r\u0131r: oyun kendili\u011finden birka\u00e7 kez yeniden ba\u015flar (en fazla 25 dk).
play.prof.High end|\u00dcst Seviye \u2014 Series X\nTam ayr\u0131nt\u0131 ve \u0131\u015f\u0131n izleme, 1080p, yerel FSR 4 (yaln\u0131zca anti-aliasing), 60 fps s\u0131n\u0131r\u0131. 12 GB+ ekran kartlar\u0131 ve 24 GB+ RAM i\u00e7in.
play.prof.Low end|Alt Seviye \u2014 Series S\n1080p, FSR Performance (yar\u0131 boyut), 60 fps, daha az d\u00fcnya ayr\u0131nt\u0131s\u0131, g\u00f6lge ve doku belle\u011fi. 8 GB+ ekran kartlar\u0131 / 16 GB+ RAM i\u00e7in.
play.prof.Ultra|\u2605 Ultra \u2014 Maksimum PC\nMaksimuma ayarl\u0131 Series X: 1440p, FSR Ultra Quality (0.77x), 60 fps, tam \u0131\u015f\u0131n izleme ve ultra ayr\u0131nt\u0131. 16 GB+ VRAM / 32 GB+ RAM \u00f6nerilir.
page.Play.title|Oyna
page.Play.sub|Bilgisayar\u0131n, oyun klas\u00f6r\u00fc ve profil.
page.Graphics.title|Grafik
page.Graphics.sub|Profilin \u00fczerine yazar ('Profile' profilin se\u00e7imini korur).
page.Detail.title|Ayr\u0131nt\u0131
page.Detail.sub|Oyunun kendi grafik ayarlar\u0131, profilin \u00fczerine ('Profile' profilinkini korur).
page.System.title|Sistem
page.System.sub|Pencere, kontroller ve geli\u015fmi\u015f anahtarlar.
page.Tools.title|Ara\u00e7lar
page.Tools.sub|Shader'lar, kay\u0131tlar, g\u00fcnl\u00fckler ve g\u00fcncellemeler.
page.Changelog.title|De\u011fi\u015fiklikler
page.Changelog.sub|\u00d6zelle\u015ftirilmi\u015f ba\u015flat\u0131c\u0131n\u0131n orijinal jaxe'ye g\u00f6re iyile\u015ftirmeleri
lbl.Console|Konsol profili
lbl.Resolution|\u00c7\u00f6z\u00fcn\u00fcrl\u00fck
lbl.Upscaler|\u00d6l\u00e7ekleyici
lbl.FsrVersion|FSR s\u00fcr\u00fcm\u00fc
lbl.UpscaleQuality|\u00d6l\u00e7ekleme kalitesi
lbl.Ultrawide|Ultra geni\u015f
lbl.FrameRate|FPS s\u0131n\u0131r\u0131
lbl.FrameGen|Kare \u00fcretimi
lbl.AntiLag|Anti-Lag 2 (AMD)
lbl.Hdr|HDR
lbl.StreamBudget|Ak\u0131\u015f belle\u011fi
lbl.CrashFix|AMD \u00e7\u00f6kme d\u00fczeltmesi
lbl.D_texture_detail|Dokular
lbl.D_texture_streaming_quality|Doku ak\u0131\u015f\u0131
lbl.D_lod_scale|D\u00fcnya ayr\u0131nt\u0131s\u0131 (LOD)
lbl.D_grass_lod|\u00c7imen ayr\u0131nt\u0131s\u0131
lbl.D_small_cull_threshold|K\u00fc\u00e7\u00fck nesneler
lbl.D_directional_shadow_quality|G\u00f6lgeler
lbl.D_reflection_quality|Yans\u0131malar
lbl.D_global_illumination_quality|Global ayd\u0131nlatma
lbl.D_volumetrics_quality|Sis ve bulutlar
lbl.D_particle_quality|Par\u00e7ac\u0131klar
lbl.D_hair_gpu_memory_budget|Sa\u00e7
lbl.D_rt_directional_shadows|RT g\u00fcne\u015f g\u00f6lgeleri
lbl.D_rt_dynamic_shadows|RT hareketli g\u00f6lgeler
lbl.D_motion_blur|Hareket bulan\u0131kl\u0131\u011f\u0131
lbl.Vignette|Vinyet
lbl.DepthOfField|Alan derinli\u011fi
lbl.D_upscaler_sharpening|Keskinlik
lbl.D_exposure|Pozlama (parlakl\u0131k)
lbl.Theme|Tema
lbl.Language|Dil
lbl.UiScale|Aray\u00fcz \u00f6l\u00e7e\u011fi
lbl.AutoHideHelp|Yard\u0131m \u00e7ubu\u011funu gizle
lbl.ShowUltraPill|Ultra PC d\u00fc\u011fmesi
help.ShowUltraPill|Off (varsay\u0131lan): Grafik > Konsol profili se\u00e7eneklerini Profile, Series X ve Series S olarak tutar. On: Konsol profiline yaln\u0131zca g\u00f6rsel \u2605 Ultra PC d\u00fc\u011fmesini ekler (arka planda yerel Series X modunu kullan\u0131r).
lbl.Window|Pencere
lbl.Controls|Kontroller
lbl.Prompts|D\u00fc\u011fme simgeleri
lbl.FirstPerson|Birinci \u015fah\u0131s g\u00f6r\u00fcn\u00fcm\u00fc
lbl.Overlay|Ba\u015flang\u0131\u00e7ta F9 paneli
lbl.Compile|Oynarken shader derle
lbl.CompileThreads|Derleme i\u015f par\u00e7ac\u0131klar\u0131
lbl.ModMenu|Mod men\u00fcs\u00fc (VISE, F5)
lbl.Coop|Co-op (F6)
lbl.Intro|Giri\u015f videolar\u0131
lbl.Ultimate|Ultimate s\u00fcr\u00fcm
lbl.Mods|Modlar (mods klas\u00f6r\u00fc)
lbl.CrashData|\u00c7\u00f6kme verileri
lbl.Extra|Geli\u015fmi\u015f anahtarlar
ui.close|Kapat
ctl.title|Kontroller - klavye, fare ve k\u0131sayollar
ctl.open|bindings.ini'yi a\u00e7
help.UiScale|T\u00fcm ba\u015flat\u0131c\u0131 aray\u00fcz\u00fcn\u00fc (yaz\u0131 tipleri, sat\u0131r y\u00fckseklikleri, kenar \u00e7ubu\u011fu, kartlar ve d\u00fc\u011fmeler) 1080p, 1440p veya 4K ekranlara g\u00f6re \u00f6l\u00e7ekler. Auto, pencere geni\u015fli\u011fiyle birlikte d\u00fczg\u00fcnce \u00f6l\u00e7eklenir.
help.Console|Oyunun hangi cihazda \u00e7al\u0131\u015ft\u0131\u011f\u0131n\u0131 sand\u0131\u011f\u0131. Series X: tam ayr\u0131nt\u0131 (12 GB+ kartlar, 24 GB+ RAM). Series S: daha az bellek ve GPU s\u00fcresi (8 GB+ kartlar, 16 GB+ RAM). Ultra (Maxed PC): sonuna kadar zorlanm\u0131\u015f Series X (16 GB+ VRAM, 32 GB+ RAM). I\u015f\u0131n izleme hepsinde a\u00e7\u0131k kal\u0131r: oyun ayd\u0131nlatmas\u0131 i\u00e7in buna ihtiya\u00e7 duyar.\nProfile: High end veya Ultra ile X, Low end ile S. Bir sonraki ba\u015flatmada ge\u00e7erli olur.
help.Resolution|Oyunun g\u00f6r\u00fcnt\u00fcy\u00fc ve HUD'u \u00e7izdi\u011fi boyut.\nGame: kendi boyutu (Series X'te 4K). D\u00fc\u015f\u00fck boyutlar daha h\u0131zl\u0131d\u0131r. Monitor: bu monit\u00f6r\u00fcn boyutu (1440p monit\u00f6rde 1440p, en fazla 4K). Profile: High end ile Monitor, Low end ile 1080p.
help.Upscaler|\u00c7izilen g\u00f6r\u00fcnt\u00fcy\u00fc \u00e7\u0131k\u0131\u015f boyutuna \u00f6l\u00e7ekleyen bile\u015fen.\nGame: oyunun yerle\u015fik FSR'si. FSR: RX 9000 serisinde AMD FSR 4 (ML), RX 6000/7000, NVIDIA ve Intel kartlarda FSR 3.1. XeSS: Intel XeSS (Intel Arc'ta en keskini, her kartta \u00e7al\u0131\u015f\u0131r). Off: \u00f6l\u00e7ekleme olmadan yerel \u00e7\u0131k\u0131\u015f.\nKare \u00fcretimi FSR veya XeSS gerektirir.
help.UpscaleQuality|FSR veya XeSS \u00f6l\u00e7eklemesinden \u00f6nceki i\u00e7 \u00e7izim \u00e7\u00f6z\u00fcn\u00fcrl\u00fc\u011f\u00fc \u00f6l\u00e7e\u011fi:\n- Native (1.0x): Tam \u00e7\u0131k\u0131\u015f \u00e7\u00f6z\u00fcn\u00fcrl\u00fc\u011f\u00fc (yaln\u0131zca anti-aliasing \u2014 en keskin g\u00f6r\u00fcnt\u00fc, en y\u00fcksek GPU maliyeti)\n- Ultra Quality (0.77x / 1.3x \u00f6l\u00e7ek): Yerele yak\u0131n netlik, hafif FPS art\u0131\u015f\u0131\n- Quality (0.67x / 1.5x \u00f6l\u00e7ek): Eksen ba\u015f\u0131na 2/3 (1440p -> 960p, 4K -> 1440p) \u2014 en iyi denge\n- Balanced (0.58x / 1.72x \u00f6l\u00e7ek): Zorlu sahneler i\u00e7in iyi bir orta yol\n- Performance (0.50x / 2.0x \u00f6l\u00e7ek): Eksen ba\u015f\u0131na yar\u0131 \u00e7\u00f6z\u00fcn\u00fcrl\u00fck (1080p -> 540p, 4K -> 1080p)\n- Ultra Performance (0.33x / 3.0x \u00f6l\u00e7ek): Eksen ba\u015f\u0131na \u00fc\u00e7te bir \u2014 maksimum FPS, en yumu\u015fak g\u00f6r\u00fcnt\u00fc\nYaln\u0131zca Upscaler FSR veya XeSS iken etkindir. Profil varsay\u0131lan\u0131: High end'de 1080p'de Native, 1080p \u00fczerinde Quality; Low end'de Performance.
help.FsrVersion|FSR \u00f6l\u00e7eklemesi ve FSR 2x kare \u00fcretiminin kulland\u0131\u011f\u0131 AMD FidelityFX Super Resolution s\u00fcr\u00fcm\u00fcn\u00fc se\u00e7er.\nAuto: RX 9000 GPU'larda FSR 4, di\u011fer t\u00fcm GPU'larda FSR 3.1 kullan\u0131r. RX 9000'de 3.1 se\u00e7mek, ML yeniden yap\u0131land\u0131rma yerine daha y\u00fcksek FPS istiyorsan daha hafif analitik shader yolunu zorlar.
help.FrameRate|Kare h\u0131z\u0131 s\u0131n\u0131r\u0131. Oyun her kare h\u0131z\u0131nda normal h\u0131zda \u00e7al\u0131\u015f\u0131r (zamanlay\u0131c\u0131lar\u0131 ger\u00e7ek zaman\u0131 izler).\n60: varsay\u0131lan. Uncapped: bilgisayar\u0131n yapabildi\u011fi kadar h\u0131zl\u0131. 30 game, 60 shown: oyun 30'da \u00e7al\u0131\u015f\u0131r, FSR kare \u00fcretimi 60'a \u00e7\u0131kar\u0131r (zay\u0131f bilgisayarlarda daha ak\u0131c\u0131).\nProfile: 60.
help.FrameGen|Oyunun kendi kareleri aras\u0131na \u00fcretilen ek kareler: daha ak\u0131c\u0131 hareket sa\u011flar, oyun h\u0131z\u0131n\u0131 veya girdiyi h\u0131zland\u0131rmaz. Yaln\u0131zca yakla\u015f\u0131k 40 ger\u00e7ek fps'ten itibaren kullan; alt\u0131nda g\u00f6r\u00fcnt\u00fc bulan\u0131kla\u015f\u0131r.\nFSR 2x / XeSS 2x: her kart. XeSS 3x / 4x: yaln\u0131zca Intel Arc (di\u011fer kartlar 2x al\u0131r). XeSS 3x / 4x (OptiScaler): XeLL d\u00fc\u015f\u00fck gecikmesiyle OptiFG -> XeFG \u00fczerinden her kart (Insert men\u00fcy\u00fc a\u00e7ar). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, istenince indirilir, her kart.\nUpscaler Game ise FSR'yi a\u00e7ar. Anti-Lag 2'yi kapat\u0131r.
help.AntiLag|AMD Radeon Anti-Lag 2: girdin ile g\u00f6r\u00fcnt\u00fc aras\u0131ndaki gecikmeyi azalt\u0131r.\nYaln\u0131zca 2024 veya daha yeni s\u00fcr\u00fcc\u00fcl\u00fc AMD kartlar (RX 6000 ve \u00fczeri). Kare \u00fcretimi Off veya FSR 2x ile \u00e7al\u0131\u015f\u0131r (sabit 60 g\u00f6rmek i\u00e7in: kare h\u0131z\u0131 '30 game, 60 shown' ve kare \u00fcretimi FSR 2x); XeSS, ANR veya OptiScaler kare \u00fcretimiyle \u00e7al\u0131\u015fmaz.
help.CrashFix|D\u00fcnyaya girdikten birka\u00e7 saniye sonra 'device removed' ile \u00e7\u00f6ken AMD kartlar i\u00e7in d\u00fczeltme (\u00e7o\u011funlukla RX 6000; silah d\u00fckk\u00e2n\u0131nda bir RX 9000'e de yard\u0131mc\u0131 oldu).\nAuto: RX 6000'de a\u00e7\u0131k. On: her AMD kart: oyun silah d\u00fckk\u00e2n\u0131nda, dal\u0131\u015fta veya at\u0131\u015f poligonunda \u00e7\u00f6k\u00fcyorsa bunu se\u00e7 (RX 9000'de g\u00f6lgelerin titremesine yol a\u00e7abilir). De\u011fi\u015fiklikten sonraki ilk a\u00e7\u0131l\u0131\u015f shader'lar\u0131 yeniden derler. Off: yaln\u0131zca sorun \u00e7\u0131kar\u0131rsa. NVIDIA veya Intel'de etkisi yoktur.
help.CompileThreads|Shader'lar\u0131 ka\u00e7 CPU i\u015f par\u00e7ac\u0131\u011f\u0131n\u0131n derledi\u011fi (ilk a\u00e7\u0131l\u0131\u015fta ve oynarken). Auto: CPU'nun 3/4'\u00fc (Low end'de k\u00fc\u00e7\u00fck CPU'larda yar\u0131s\u0131). Max: tamam\u0131 (en h\u0131zl\u0131 ilk a\u00e7\u0131l\u0131\u015f). Fewer: yar\u0131s\u0131. Few: d\u00f6rtte biri.\nShader'lar derlenirken \u00e7\u00f6kme olursa (g\u00fcnl\u00fckte amdxc64): Fewer'\u0131 dene.
help.Coop|\u0130ki oyunculu co-op, deneysel. On: oyunda co-op men\u00fcs\u00fc i\u00e7in F6'ya bas: bir oyuncu sunucu olur, di\u011feri sunucunun adresiyle kat\u0131l\u0131r (ayn\u0131 a\u011f veya Hamachi ya da ZeroTier gibi bir VPN; sunucuda UDP 7790 portu a\u00e7\u0131k olmal\u0131).\n\u0130ki oyuncunun da ayn\u0131 s\u00fcr\u00fcme ihtiyac\u0131 var. Panelleri Borderless veya Windowed modunda oyunun \u00fczerinde g\u00f6r\u00fcn\u00fcr, Fullscreen'de g\u00f6r\u00fcnmez. G\u00f6revler hen\u00fcz e\u015fitlenmiyor.
help.DepthOfField|Oyunun alan derinli\u011fi (odaktaki \u015feyin \u00e7evresinde bulan\u0131kla\u015fan arka veya \u00f6n plan; ni\u015fan al\u0131rken, ara sahnelerde ve telefon kameras\u0131nda). Varsay\u0131lan olarak kapal\u0131: her \u015fey net. De\u011fi\u015ftirmek birka\u00e7 shader'\u0131 bir kez yeniden derler (saniyeler).
help.Window|Borderless: g\u00f6r\u00fcnt\u00fc modunu de\u011fi\u015ftirmeden ekran\u0131 doldurur (Alt+Tab i\u00e7in en iyisi). Fullscreen: ekran\u0131 devral\u0131r. Windowed: normal pencere.\nBorderless (No Signal fix): yaln\u0131zca oyunda kararan ('No Signal') 240Hz+ monit\u00f6rler i\u00e7in: Windows'un g\u00f6r\u00fcnt\u00fcy\u00fc birle\u015ftirmesini s\u00fcrd\u00fcr\u00fcr (biraz daha az ak\u0131c\u0131).
help.Controls|Auto: bir kumanda kullan\u0131lana kadar 1:1 ni\u015fanl\u0131 fare ve klavye. Mouse and keyboard: her zaman. Controller only: fare ve klavye kapal\u0131.\nF10 > Controls oyunda tu\u015flar\u0131 yeniden atar.
help.Overlay|F9 performans katman\u0131n\u0131 ba\u015ftan g\u00f6sterir (kare h\u0131z\u0131, upscaler, kare \u00fcretimi, RT, Anti-Lag, bellek). F9 oyunda her durumda a\u00e7\u0131p kapat\u0131r.
help.Compile|Oynarken ilk kez kar\u015f\u0131la\u015f\u0131lan bir shader.\nSmooth (varsay\u0131lan): bekleme yok; nesneler ge\u00e7 belirebilir, nadir tek seferlik bir etki (y\u00fcz, sa\u00e7) yeniden yap\u0131lana kadar yanl\u0131\u015f g\u00f6r\u00fcnebilir.\nComplete: oyun onu bekler: hi\u00e7bir \u015fey eksik kalmaz ama t\u00fcm shader'lar derlenene kadar tak\u0131l\u0131r (\u00f6nce Ara\u00e7lar > Shader'lar\u0131 Derle).
help.Theme|Bu ba\u015flat\u0131c\u0131n\u0131n, oyunun F10 men\u00fcs\u00fcn\u00fcn ve F9 panelinin renkleri.\nPurple: palmiye sil\u00fcetli neon gece. Red: siyah ve k\u0131rm\u0131z\u0131, hafif karbon dokulu. Midnight: arduvaz lacivert ve elektrik camg\u00f6be\u011fi, mikro nokta \u0131zgaral\u0131. Santos: grafit ve z\u00fcmr\u00fct ye\u015fili, yanlarda Los Santos siluetli. Gold: obsidyen ve l\u00fcks alt\u0131n, hafif alt\u0131n desenli. Synth: gece eri\u011fi ve neon g\u00fcl, retro \u0131zgara \u00e7izgili. Slate: temiz, n\u00f6tr st\u00fcdyo grisi ve so\u011fuk g\u00fcm\u00fc\u015f vurgular, desensiz. Red, Santos ve Gold oyunun men\u00fclerine koyu g\u00f6r\u00fcn\u00fcm verir (JAXE_THEME red); di\u011ferleri oyunun kendi renklerini korur. Ba\u015flat\u0131c\u0131 yeniden ba\u015flatmadan an\u0131nda renk de\u011fi\u015ftirir.
help.AutoHideHelp|Off (varsay\u0131lan): alttaki yard\u0131m \u00e7ubu\u011funu ayar sekmelerinde g\u00f6r\u00fcn\u00fcr tutar. On: fare do\u011frudan bir ayar se\u00e7ene\u011finin \u00fczerine gelene kadar alttaki yard\u0131m \u00e7ubu\u011funu gizler.
help.Language|Ba\u015flat\u0131c\u0131n\u0131n kendi metinlerinin dili: sekmeler, ba\u015fl\u0131klar, etiketler, yard\u0131m ve d\u00fc\u011fmeler. Yeniden ba\u015flatmadan an\u0131nda de\u011fi\u015fir. Hen\u00fcz \u00e7evirisi olmayan metinler \u0130ngilizce kal\u0131r.
help.ModMenu|VISE mod men\u00fcs\u00fc ve betik geni\u015fleticisi (\u00fc\u00e7\u00fcnc\u00fc taraf, MIT; bir kez indirilir). F5 a\u00e7ar. bin\\scripts i\u00e7inde 3 haz\u0131r Luau modu i\u00e7erir (5 dakikada bir Autosave, EarnedIt ba\u015far\u0131mlar\u0131, bank/sandalyelerde Nap Mod; Ara\u00e7lar > VISE Betik Klas\u00f6r\u00fc). Yaln\u0131zca \u00e7evrimd\u0131\u015f\u0131 tek oyunculu.\nOff: hi\u00e7 y\u00fcklenmez.
help.Ultrawide|Do\u011fru g\u00f6r\u00fc\u015f alan\u0131 ve HUD ile ultra geni\u015f boyutta \u00e7izer (yazar\u0131ndan bir kez indirilen \u00fccretsiz topluluk modu).\nAuto: bu monit\u00f6r\u00fcn kendi boyutu (yaln\u0131zca 16:9'dan geni\u015fse). Off: yanlarda siyah bantl\u0131 16:9. 16:9'dan daha a\u011f\u0131rd\u0131r: FSR veya XeSS ile birlikte kullan.\nDuraklatma haritas\u0131n\u0131 bozabilir; bir \u015fey yanl\u0131\u015f g\u00f6r\u00fcn\u00fcrse Off yap.
help.D_texture_detail|Doku keskinli\u011fi. D\u00fc\u015f\u00fcrmek video belle\u011finden tasarruf sa\u011flar (8 GB kartlar: 1 kademe a\u015fa\u011f\u0131).
help.D_texture_streaming_quality|Oyunun dokular\u0131 ne kadar h\u0131zl\u0131 ve ne kadar ak\u0131tt\u0131\u011f\u0131. Y\u00fckse\u011fi daha fazla video belle\u011fi ve disk h\u0131z\u0131 ister.
help.D_lod_scale|Binalar\u0131n ve nesnelerin ne kadar uza\u011fa kadar tam ayr\u0131nt\u0131y\u0131 korudu\u011fu. D\u00fc\u015f\u00fcrmek daha h\u0131zl\u0131d\u0131r (0.5 = +2 ila 3 fps).
help.D_grass_lod|\u00c7imen ve bitkilerin ne kadar uza\u011fa \u00e7izildi\u011fi. D\u00fc\u015f\u00fcrmek daha h\u0131zl\u0131d\u0131r.
help.D_small_cull_threshold|Y\u00fcksek de\u011ferlerde k\u00fc\u00e7\u00fck uzak nesneler daha erken atlan\u0131r (daha h\u0131zl\u0131, daha \u00e7ok ani belirme). 0: hepsi \u00e7izilir.
help.D_directional_shadow_quality|G\u00fcne\u015f g\u00f6lgesi ayr\u0131nt\u0131s\u0131. Ultra'da b\u00fcy\u00fck GPU maliyeti.
help.D_reflection_quality|Yans\u0131ma ayr\u0131nt\u0131s\u0131 (su, cam, arabalar).
help.D_global_illumination_quality|Sekmeli \u0131\u015f\u0131k kalitesi. Low daha h\u0131zl\u0131d\u0131r ama titrer; medium (Low end'in kendi ayar\u0131) titremez. Ultra sunulmuyor: yans\u0131malarda renkli noktalar olu\u015fturuyor.
help.D_volumetrics_quality|Sis, bulutlar ve \u0131\u015f\u0131k h\u00fczmeleri. High ve ultra'da b\u00fcy\u00fck GPU maliyeti.
help.D_particle_quality|Duman, k\u0131v\u0131lc\u0131m ve patlamalar.
help.D_hair_gpu_memory_budget|Sa\u00e7 ayr\u0131nt\u0131s\u0131 ve video belle\u011fi kullan\u0131m\u0131.
help.D_rt_directional_shadows|I\u015f\u0131n izlemeli g\u00fcne\u015f g\u00f6lgeleri (yaln\u0131zca Series X).
help.D_rt_dynamic_shadows|Hareketli nesnelerin \u0131\u015f\u0131n izlemeli g\u00f6lgeleri (yaln\u0131zca Series X). Off daha h\u0131zl\u0131d\u0131r.
help.D_motion_blur|Oyunun hareket bulan\u0131kl\u0131\u011f\u0131. Her bilgisayarda varsay\u0131lan olarak kapal\u0131 (Profile = off); a\u00e7mak onu geri getirir.
help.Vignette|Kararan ekran kenarlar\u0131. Her bilgisayarda varsay\u0131lan olarak kapal\u0131; On oyunun kendi kenarlar\u0131n\u0131 geri getirir.
help.D_upscaler_sharpening|FSR veya XeSS sonras\u0131 keskinle\u015ftirme. Kayd\u0131r\u0131c\u0131y\u0131 %10'luk ad\u0131mlarla s\u00fcr\u00fckle: %0 kapal\u0131, %100 en g\u00fc\u00e7l\u00fc. Profile: profilin kendi de\u011feri.
help.RayTracing|Oyunun \u0131\u015f\u0131n izlemeli ayd\u0131nlatmas\u0131, yans\u0131malar\u0131 ve g\u00f6lgeleri. Ba\u015flat\u0131c\u0131 se\u00e7ene\u011fi de\u011fil: kapal\u0131yken ayd\u0131nlatma siyaha d\u00f6ner.\nOn: oyunun kendi modu. Off: Series S profilini \u00e7al\u0131\u015ft\u0131r\u0131r, yani oyunun \u0131\u015f\u0131n izlemesiz modu (en h\u0131zl\u0131s\u0131, biraz daha az ayr\u0131nt\u0131).\nProfile: High end'de On (Series X), Low end'de Off (Series S).
help.CrashData|Yaln\u0131zca oyun \u00e7\u00f6kt\u00fc\u011f\u00fcnde ('device removed'): s\u00fcr\u00fcc\u00fc kart\u0131n ne yapt\u0131\u011f\u0131n\u0131 saklar, b\u00f6ylece g\u00fcnl\u00fckte \u00e7\u00f6ken shader'\u0131n ad\u0131 g\u00f6r\u00fcn\u00fcr. Biraz daha yava\u015ft\u0131r. A\u00e7, \u00e7\u00f6kene kadar oyna, sonra Ara\u00e7lar > G\u00fcnl\u00fckleri Kaydet'i kullan\u0131p zip'i g\u00f6nder.
help.Hdr|HDR monit\u00f6rde HDR10 g\u00f6r\u00fcnt\u00fc. \u00d6nce Windows'ta HDR'yi a\u00e7 (Ayarlar > Sistem > Ekran > HDR kullan); aksi halde g\u00f6r\u00fcnt\u00fc SDR kal\u0131r.\nMen\u00fcler ve HUD 200 nit'te durur (Geli\u015fmi\u015f: JAXE_HDR_PAPER_WHITE=80..500). Kare \u00fcretimi bununla \u00e7al\u0131\u015f\u0131r.
help.FirstPerson|Birinci \u015fah\u0131s g\u00f6r\u00fcn\u00fcm\u00fcnde ba\u015fla (kamera karakterin g\u00f6zlerinde). V (kamera: yak\u0131n, uzak, birinci \u015fah\u0131s) veya F10 men\u00fcs\u00fc oyunda bunu de\u011fi\u015ftirir.
help.Prompts|Oyunun hangi d\u00fc\u011fme simgelerini g\u00f6sterece\u011fi. Auto: DualSense/DualShock ba\u011fl\u0131yken PlayStation sembolleri, fare ve klavyeyle tu\u015f kapaklar\u0131, aksi halde Xbox. Bir sonraki a\u00e7\u0131l\u0131\u015fta etkili olur.
help.Intro|Skip: a\u00e7\u0131l\u0131\u015f videolar\u0131n\u0131 atlay\u0131p do\u011frudan oyuna. Play: videolar\u0131 g\u00f6sterir.
help.Ultimate|On: oyun Ultimate s\u00fcr\u00fcm\u00fcn i\u00e7eri\u011fini al\u0131r (Ultimate y\u00fckseltmesi ve eklenti paketi; bunlarla yap\u0131lan kay\u0131tlar onlara ihtiya\u00e7 duyar). Off: yaln\u0131zca standart s\u00fcr\u00fcm.
help.StreamBudget|Oyunun dokular\u0131 ve binalar\u0131 kart\u0131n belle\u011finin ne kadar\u0131na ak\u0131tt\u0131\u011f\u0131. Auto: 10 GB+ kartlarda h\u0131zl\u0131 boyuttan (Series X'te 3600 MB, Series S'te 2000 MB) 2 GB bo\u015fluk b\u0131rakarak oynarken y\u00f6netilir; 10 GB alt\u0131 kartlarda (\u00f6r. 8 GB) sabit bir havuz tutar (Series S / Low end'de 2000 MB, Series X'te kart\u0131n \u00fc\u00e7te birine kadar). Elle ayarlamak i\u00e7in 100 MB'l\u0131k bir ad\u0131m se\u00e7 (1600-6000 MB). Bulan\u0131k veya ge\u00e7 gelen zemin/duvar: daha b\u00fcy\u00fc\u011f\u00fcn\u00fc se\u00e7. Dakikalar sonra kare h\u0131z\u0131 yar\u0131ya d\u00fc\u015f\u00fcyorsa: daha k\u00fc\u00e7\u00fc\u011f\u00fcn\u00fc se\u00e7.
help.Mods|On: mods klas\u00f6r\u00fcndeki (Ara\u00e7lar > Mod Klas\u00f6r\u00fcn\u00fc A\u00e7) her .dll ve .asi modu oyun a\u00e7\u0131l\u0131rken y\u00fcklenir; b\u00f6ylece modlar kendi derlemeleri olmadan payla\u015f\u0131labilir. Off: hi\u00e7biri y\u00fcklenmez (bir modun sorun \u00e7\u0131kar\u0131p \u00e7\u0131karmad\u0131\u011f\u0131n\u0131 denemek i\u00e7in).
help.D_exposure|Bitmi\u015f g\u00f6r\u00fcnt\u00fcn\u00fcn parlakl\u0131\u011f\u0131, ad\u0131mlarla (EV): 0'\u0131n alt\u0131 daha koyu, \u00fcst\u00fc daha parlak. Kayd\u0131r\u0131c\u0131y\u0131 0.25 EV'lik ad\u0131mlarla s\u00fcr\u00fckle (-1.00 ile +1.00 aras\u0131). Profile: profilin kendi de\u011feri. Oyunda da canl\u0131d\u0131r (F10 > Picture).
help.Extra|Test i\u00e7in: ';' ile ayr\u0131lm\u0131\u015f ANAHTAR=de\u011fer \u00e7iftleri (yaln\u0131zca JAXE_ adlar\u0131), yukar\u0131daki her \u015feyin \u00fczerine en son uygulan\u0131r. Ne yazaca\u011f\u0131n s\u00f6ylenmediyse bo\u015f b\u0131rak. Bir JAXE_ ad\u0131 yazmak anahtar \u00f6nerir; Anahtarlar d\u00fc\u011fmesi hepsini listeler.
tool.Compile Shaders|Shader'lar\u0131 Derle
tooldesc.Compile Shaders|Oyunun kar\u015f\u0131la\u015ft\u0131\u011f\u0131 her shader'\u0131 \u015fimdi, t\u00fcm CPU \u00e7ekirdeklerini kullanarak ilerleme g\u00f6steren bir pencerede derler (ilk seferde 10 ila 30 dakika). Sonras\u0131nda oyun derleme yapmadan ba\u015flar.
tool.Save Logs|G\u00fcnl\u00fckleri Kaydet
tooldesc.Save Logs|En yeni g\u00fcnl\u00fckleri ve ayarlar\u0131, hata bildirimi i\u00e7in masa\u00fcst\u00fcnde tek bir zip'e koyar.
tool.Reset Game Settings|Oyun Ayar\u0131n\u0131 S\u0131f\u0131rla
tooldesc.Reset Game Settings|Oyun i\u00e7i (F10) ayarlar\u0131 varsay\u0131lana d\u00f6nd\u00fcr\u00fcr. Ba\u015flat\u0131c\u0131 se\u00e7imlerin kal\u0131r.
tool.Fix Shaders|Shader'lar\u0131 Onar
tooldesc.Fix Shaders|G\u00f6r\u00fcnt\u00fc bozuk g\u00f6r\u00fcnd\u00fc\u011f\u00fcnde veya oyun y\u00fcklenirken \u00e7\u00f6kt\u00fc\u011f\u00fcnde shader \u00f6nbelle\u011fini kenara ta\u015f\u0131r. Sonraki a\u00e7\u0131l\u0131\u015f her \u015feyi yeniden derler.
tool.Shader Cache Folder|Shader \u00d6nbelle\u011fi
tooldesc.Shader Cache Folder|Derlenmi\u015f shader'lar\u0131n sakland\u0131\u011f\u0131 yer (birka\u00e7 GB). Varsay\u0131lan: C: \u00fczerinde %LOCALAPPDATA%\\jaxe\\cache. \u00d6nbelle\u011fi ta\u015f\u0131mak i\u00e7in ba\u015fka bir s\u00fcr\u00fcc\u00fcde klas\u00f6r se\u00e7; ta\u015f\u0131n\u0131r, hi\u00e7bir \u015fey yeniden derlenmez.
tool.Import Save Folder|Kay\u0131t Klas\u00f6r\u00fc Al
tooldesc.Import Save Folder|Kayd\u0131n\u0131 i\u00e7eren bir klas\u00f6r se\u00e7 (zip de\u011fil): SARC0000~... klas\u00f6rleri ya da bunlar\u0131n \u00fcst\u00fcndeki bir klas\u00f6r (eski bir kurulumun t\u00fcm veri klas\u00f6r\u00fc de olur). \u015eu anki kayd\u0131n \u00f6nce yedeklenir.
tool.Import Save|Kay\u0131t \u0130\u00e7e Aktar
tooldesc.Import Save|Kayd\u0131n\u0131 i\u00e7eren bir zip (SARC0000~... klas\u00f6rleri, herhangi bir derinlikte) ya da kayd\u0131n\u0131 kopyalamak i\u00e7in ba\u015fka bir kurulumun jaxe.exe dosyas\u0131n\u0131 se\u00e7. Mevcut kayd\u0131n \u00f6nce yedeklenir.
tool.Reset All Settings|T\u00fcm Ayarlar\u0131 S\u0131f\u0131rla
tooldesc.Reset All Settings|Her ba\u015flat\u0131c\u0131 ayar\u0131 varsay\u0131lana d\u00f6ner (oyun klas\u00f6r\u00fc, \u00f6nbellek klas\u00f6r\u00fc ve tema kal\u0131r). Oyunda F10 > Controls > Reset oyunun kendi ayarlar\u0131n\u0131 da geri getirir.
tool.Load Save Preset|Haz\u0131r Kay\u0131t Y\u00fckle
tooldesc.Load Save Preset|jaxe ile gelen kay\u0131tlardan birinden ba\u015fla (saves\\presets): iki erken hik\u00e2ye kayd\u0131, bir %70 kay\u0131t veya bir %100 kay\u0131t. \u015eu anki kayd\u0131n \u00f6nce yedeklenir.
tool.Open Mods Folder|Mod Klas\u00f6r\u00fcn\u00fc A\u00e7
tooldesc.Open Mods Folder|Modlar: bir modun .dll veya .asi dosyas\u0131n\u0131 buraya koy; oyun bir sonraki a\u00e7\u0131l\u0131\u015f\u0131nda y\u00fcklenir (Sistem > Modlar hepsini kapat\u0131r). Modlar\u0131 bu dosyalar olarak payla\u015f.
tool.AMD Fluid Motion Frames|AMD Fluid Motion Frames
tooldesc.AMD Fluid Motion Frames|AMD Fluid Motion Frames grafik s\u00fcr\u00fcc\u00fcs\u00fcn\u00fcn kendi kare \u00fcretimidir: yaln\u0131zca AMD Software (Adrenalin) a\u00e7ar (Gaming > Graphics > AMD Fluid Motion Frames). Bu, AMD Software'i a\u00e7ar. O a\u00e7\u0131kken burada Kare \u00fcretimini Off yap (iki \u00fcretici birden g\u00f6r\u00fcnt\u00fcy\u00fc bulan\u0131kla\u015ft\u0131r\u0131r).
tool.Open Logs|G\u00fcnl\u00fckleri A\u00e7
tooldesc.Open Logs|Her \u00e7al\u0131\u015ft\u0131rma bir g\u00fcnl\u00fck ve kulland\u0131\u011f\u0131 tam ayarlar\u0131 yazar. Sorun bildirirken bunlar\u0131 ekle.
tool.Get XeSS|XeSS'i \u0130ndir
tooldesc.Get XeSS|Intel XeSS'i (\u00f6l\u00e7ekleyici ve kare \u00fcretimi) Intel'in kendi s\u00fcr\u00fcm\u00fcnden indirip kurar, yakla\u015f\u0131k 60 MB. XeSS ilk se\u00e7ildi\u011finde de kendili\u011finden olur.
tool.Get ANR FG|ANR FG'yi \u0130ndir
tooldesc.Get ANR FG|Apex Neural Rendering FG'yi (V.B20) GitHub s\u00fcr\u00fcm\u00fcnden bin\\OptiScaler\\custom i\u00e7ine indirip kurar. ANR ilk se\u00e7ildi\u011finde de kendili\u011finden olur.
tool.Open VISE Scripts Folder|VISE Betik Klas\u00f6r\u00fc
tooldesc.Open VISE Scripts Folder|VISE Luau modlar\u0131 (.luau): buraya koy; mod men\u00fcs\u00fc a\u00e7\u0131kken y\u00fcklenirler (Sistem > Mod men\u00fcs\u00fc).
tool.Export Settings|Ayarlar\u0131 D\u0131\u015fa Aktar
tooldesc.Export Settings|T\u00fcm ba\u015flat\u0131c\u0131 ayarlar\u0131n\u0131 bir dosyaya kaydeder (saklamak, ba\u015fka bir bilgisayara ta\u015f\u0131mak veya payla\u015fmak i\u00e7in). Oyun klas\u00f6r\u00fc dahil de\u011fildir; shader \u00f6nbelle\u011fi klas\u00f6r\u00fc de.
tool.Import Settings|Ayarlar\u0131 \u0130\u00e7e Aktar
tooldesc.Import Settings|Ba\u015flat\u0131c\u0131 ayarlar\u0131n\u0131 d\u0131\u015fa aktar\u0131lm\u0131\u015f bir dosyadan y\u00fckler. Oyun klas\u00f6r\u00fcn, shader \u00f6nbelle\u011fi klas\u00f6r\u00fcn ve Geli\u015fmi\u015f anahtarlar\u0131n oldu\u011fu gibi kal\u0131r.
tool.Check Updates|G\u00fcncelleme Denetle
tooldesc.Check Updates|Daha yeni bir s\u00fcr\u00fcm arar. Ayarlar\u0131n, kay\u0131tlar\u0131n, shader \u00f6nbelle\u011fin ve g\u00fcnl\u00fcklerin korunur. Not: g\u00fcncelleme jaxe.ps1 dosyas\u0131n\u0131 standart ba\u015flat\u0131c\u0131yla de\u011fi\u015ftirir, bu y\u00fczden yedekle ya da sonras\u0131nda jaxe+'\u0131 yeniden kur.
tool.Copy Launch Info|Bilgiyi Kopyala
tooldesc.Copy Launch Info|Alg\u0131lanan GPU/VRAM, etkin profil, \u00e7\u00f6z\u00fcn\u00fcrl\u00fck, \u00f6l\u00e7ekleyici ve JAXE_* anahtarlar\u0131n\u0131 sorun giderme i\u00e7in panoya kopyalar.
msg.launchInfoCopied|Ba\u015flatma bilgisi panoya kopyaland\u0131!
msg.resetTab|Bu sekmedeki t\u00fcm ayarlar varsay\u0131lana d\u00f6nd\u00fcr\u00fcls\u00fcn m\u00fc?
msg.resetAll|Her ba\u015flat\u0131c\u0131 ayar\u0131 varsay\u0131lana d\u00f6nd\u00fcr\u00fcls\u00fcn m\u00fc? (Oyun klas\u00f6r\u00fc, \u00f6nbellek klas\u00f6r\u00fc ve tema kal\u0131r.)
msg.resetAllDone|T\u00fcm ba\u015flat\u0131c\u0131 ayarlar\u0131 varsay\u0131lana d\u00f6nd\u00fc.
msg.slotSaved|Ge\u00e7erli se\u00e7imler Yuva {0}'a kaydedildi.
msg.slotLoaded|Yuva {0} y\u00fcklendi.
msg.slotEmpty|Yuva {0} bo\u015f. Ayarlar\u0131 istedi\u011fin gibi yap, sonra \u00f6nce Yuva {0}'\u0131 Kaydet'e t\u0131kla.
msg.slotFail|Yuva kaydedilemedi: {0}
ctl.note|Kumanda d\u00fczeni 1/3 i\u00e7in varsay\u0131lan d\u00fczen (v2026.12.09.2). Oyun i\u00e7inde F10 -> Controls ile canl\u0131 yeniden ata (F10 -> Controls -> Reset varsay\u0131lanlar\u0131 geri getirir) veya bin\\bindings.ini dosyas\u0131n\u0131 d\u00fczenle (virg\u00fclle ayr\u0131lm\u0131\u015f tu\u015flar).
ctl.noBindings|bindings.ini hen\u00fcz olu\u015fturulmad\u0131. Oyunda bir tu\u015fu de\u011fi\u015ftirdi\u011finde (F10 > Controls) ya da bu s\u00fcr\u00fcmle oyunun ilk a\u00e7\u0131l\u0131\u015f\u0131ndan sonra bin klas\u00f6r\u00fcnde belirir.
sw.title|Anahtarlar - JAXE_ ba\u015fvurusu
sw.note|Geli\u015fmi\u015f anahtarlar, ';' ile ayr\u0131lm\u0131\u015f ANAHTAR=de\u011fer \u00e7iftleridir (yaln\u0131zca JAXE_ adlar\u0131) ve her \u015feyin \u00fczerine en son uygulan\u0131r. Stock = her se\u00e7im varsay\u0131landayken ba\u015flat\u0131c\u0131n\u0131n ayarlad\u0131\u011f\u0131 de\u011fer; Active = se\u00e7imlerinle bir sonraki a\u00e7\u0131l\u0131\u015fta ayarlanacak de\u011fer (farkl\u0131 bir de\u011fer vurgu renginde g\u00f6r\u00fcn\u00fcr). Bir sat\u0131r se\u00e7, de\u011feri d\u00fczenle, sonra Anahtar Ekle'ye bas.
sw.colName|Anahtar Ad\u0131
sw.colStock|Stok Varsay\u0131lan
sw.colActive|Ge\u00e7erli Etkin De\u011fer
sw.colDesc|Ne Yapar / Performans Etkisi
sw.pick|Ne yapt\u0131\u011f\u0131n\u0131 g\u00f6rmek i\u00e7in yukar\u0131dan bir anahtar se\u00e7.
sw.value|De\u011fer
sw.insert|Anahtar Ekle
sw.status|Bir sat\u0131ra \u00e7ift t\u0131kla ya da Anahtar Ekle'ye basarak Geli\u015fmi\u015f anahtarlara ekle.
sw.pickFirst|\u00d6nce listeden bir anahtar se\u00e7.
sw.semi|De\u011fer noktal\u0131 virg\u00fcl i\u00e7eremez.
sw.added|{0}={1} Geli\u015fmi\u015f anahtarlara eklendi.
sw.hwYes|Vurgu renginde g\u00f6sterilen anahtarlar donan\u0131m\u0131n i\u00e7in ge\u00e7erli: {0} ({1}, {2}).
sw.hwNo|Donan\u0131m\u0131n i\u00e7in GPU'ya \u00f6zg\u00fc anahtar ge\u00e7erli de\u011fil: {0} ({1}, {2}).
sw.vramUnknown|VRAM bilinmiyor
sw.genUnknown|bilinmeyen nesil
g.On foot|Y\u00fcr\u00fcyerek
g.In a vehicle|Ara\u00e7ta
g.Everywhere|Her yerde
g.jaxe keys|jaxe tu\u015flar\u0131
g.Launcher hotkeys|Ba\u015flat\u0131c\u0131 k\u0131sayollar\u0131
g.W A S D / Mouse|W A S D / Fare
g.Left / Right Mouse|Sol / Sa\u011f Fare
g.Tab (hold)|Tab (bas\u0131l\u0131 tut)
g.C / Middle Mouse|C / Orta Fare
g.Caps Lock / Mouse 4|Caps Lock / Fare 4
g.Aircraft|Hava arac\u0131
g.Alt (hold)|Alt (bas\u0131l\u0131 tut)
g.Move / Look|Hareket / Bak\u0131\u015f
g.Shoot / Aim|Ate\u015f / Ni\u015fan
g.Sprint|Ko\u015fu
g.Jump / Climb|Z\u0131pla / T\u0131rman
g.Crouch / Stealth|E\u011fil / Gizlen
g.Reload / Melee|\u015earj\u00f6r / Yak\u0131n d\u00f6v\u00fc\u015f
g.Cover|Siper
g.Interact / Talk|Etkile\u015fim / Konu\u015f
g.Enter vehicle|Araca bin
g.Weapon wheel|Silah \u00e7ark\u0131
g.Look behind|Arkaya bak
g.Focus / Special (LS + RS)|Odak / \u00d6zel (LS + RS)
g.Camera: Near -> Far -> First Person -> Near|Kamera: Yak\u0131n -> Uzak -> Birinci \u015eah\u0131s -> Yak\u0131n
g.Gas / Brake-Reverse / Steer|Gaz / Fren-Geri / Direksiyon
g.Handbrake|El freni
g.Leave vehicle|Ara\u00e7tan in
g.Horn|Korna
g.Radio (Left Arrow or 3 too)|Radyo (Sol Ok veya 3)
g.Vehicle weapons (bumpers)|Ara\u00e7 silahlar\u0131 (bumper)
g.Lean forward / back|\u0130leri / geri e\u011fil
g.B button (vehicle action)|B d\u00fc\u011fmesi (ara\u00e7 eylemi)
g.W A S D stick, Shift throttle, Ctrl brake|W A S D \u00e7ubuk, Shift gaz, Ctrl fren
g.Pause menu / Map|Duraklatma men\u00fcs\u00fc / Harita
g.Phone|Telefon
g.D-pad down|Y\u00f6n tu\u015fu a\u015fa\u011f\u0131
g.D-pad right|Y\u00f6n tu\u015fu sa\u011f
g.Accept / Back|Kabul / Geri
g.Mouse moves the right stick (lockpicking, carjacking, fishing)|Fare sa\u011f \u00e7ubu\u011fu hareket ettirir (maymuncuk, ara\u00e7 gasb\u0131, bal\u0131k tutma)
g.Right stick by keys|Sa\u011f \u00e7ubuk tu\u015flarla
g.In-game settings and key rebinding|Oyun i\u00e7i ayarlar ve tu\u015f atama
g.Performance panel (Full -> FPS only -> Off)|Performans paneli (Tam -> Yaln\u0131zca FPS -> Kapal\u0131)
g.Copy the current frame (panel included) to the clipboard|Ge\u00e7erli kareyi (panel dahil) panoya kopyala
g.First-person toggle (also the mod menu when enabled)|Birinci \u015fah\u0131s ge\u00e7i\u015fi (etkinse mod men\u00fcs\u00fc de)
g.Mouse capture toggle|Fare yakalama ge\u00e7i\u015fi
g.Co-op menu (when enabled)|Co-op men\u00fcs\u00fc (etkinse)
g.Fullscreen / Window|Tam ekran / Pencere
g.Switch tabs|Sekme de\u011fi\u015ftir
g.Cycle tabs|Sekmeler aras\u0131nda dola\u015f
g.Launch (PLAY - F5)|Ba\u015flat (OYNA - F5)
g.Clear search / Close|Aramay\u0131 temizle / Kapat
sw.JAXE_FRAME_RATE|Kare h\u0131z\u0131 s\u0131n\u0131r\u0131. 0 = s\u0131n\u0131rs\u0131z; 30 oyunu kendi 30'unda \u00e7al\u0131\u015ft\u0131r\u0131r, b\u00f6ylece kare \u00fcretimi 60 g\u00f6sterebilir. Y\u00fcksek s\u0131n\u0131rlar GPU s\u00fcresine mal olur.
sw.JAXE_RESOLUTION|G\u00f6r\u00fcnt\u00fcn\u00fcn ve HUD'un \u00e7izildi\u011fi boyut (GxY). Ayars\u0131z = oyunun kendi boyutu (Series X'te 4K). D\u00fc\u015f\u00fck olan daha h\u0131zl\u0131d\u0131r.
sw.JAXE_UPSCALER|Bizim \u00f6l\u00e7ekleyicimiz: fsr, xess veya off. Kare \u00fcretimi fsr veya xess gerektirir.
sw.JAXE_UPSCALER_SCALE|\u00c7izim \u00f6l\u00e7e\u011fi: 1.0 native, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. D\u00fc\u015f\u00fck = daha h\u0131zl\u0131, daha yumu\u015fak.
sw.JAXE_FSR_VERSION|FSR s\u00fcr\u00fcm\u00fcn\u00fc zorlar (\u00f6l\u00e7ekleyici ve kare \u00fcretimi). Ayars\u0131z = s\u00fcr\u00fcc\u00fcn\u00fcn sundu\u011fu en yeni s\u00fcr\u00fcm.
sw.JAXE_FRAME_GENERATION|Kare \u00fcretimi \u00e7arpan\u0131, JAXE_FRAME_GENERATOR ile kullan\u0131l\u0131r. Daha ak\u0131c\u0131 hareket sa\u011flar, oyun h\u0131z\u0131n\u0131 art\u0131rmaz; yakla\u015f\u0131k 40 ger\u00e7ek fps'ten itibaren kullan.
sw.JAXE_FRAME_GENERATOR|Hangi kare \u00fcretici: fsr veya dlss (Apex ANR FG dlss \u00fczerinden gider).
sw.JAXE_FSR_FG_VERSION|FSR kare \u00fcretimi s\u00fcr\u00fcm\u00fc; RX 9000 serisi d\u0131\u015f\u0131ndaki kartlarda 3.1 kullan\u0131l\u0131r.
sw.JAXE_XESS_FG|XeSS kare \u00fcretimi say\u0131s\u0131 (2, 3 veya 4).
sw.JAXE_ANTILAG2|AMD Anti-Lag 2: daha az girdi gecikmesi. FSR 2x kare \u00fcretimiyle veya kare \u00fcretimi olmadan \u00e7al\u0131\u015f\u0131r; XeSS veya OptiScaler kare \u00fcretimiyle \u00e7al\u0131\u015fmaz.
sw.JAXE_REFLEX|Reflex anahtar\u0131. Ba\u015flat\u0131c\u0131 bunu Apex ANR FG i\u00e7in kapat\u0131r (OptiScaler \u00fczerinden her kareyi yakla\u015f\u0131k 200 ms bekletiyordu).
sw.JAXE_EVEN_PACING|Kare \u00fcretimiyle kareleri e\u015fit aral\u0131klarla ba\u015flat\u0131r; b\u00f6ylece yeti\u015fmek i\u00e7in erken ba\u015flayan bir kare tak\u0131lma olarak g\u00f6r\u00fcnmez.
sw.JAXE_DISPLAY_MODE|Pencere modu: borderless, fullscreen veya windowed.
sw.JAXE_BORDERLESS|1 oyunun kendi ayar\u0131 yerine borderless'\u0131 zorlar; Windowed i\u00e7in 0. Alt+Enter oyunda yine de ge\u00e7i\u015f yapar.
sw.JAXE_BORDERLESS_SHORT|Pencere 1 px k\u0131sa (240Hz+ DSC monit\u00f6rler i\u00e7in No Signal d\u00fczeltmesi). Biraz daha az ak\u0131c\u0131; g\u00f6rev \u00e7ubu\u011fu g\u00f6r\u00fcnebilir.
sw.JAXE_NO_TEARING|No Signal d\u00fczeltmesiyle kullan\u0131lan y\u0131rt\u0131lmas\u0131z mod: Windows'un ekran\u0131 birle\u015ftirmesini s\u00fcrd\u00fcr\u00fcr.
sw.JAXE_CONTROLS|Girdi: auto, mnk (fare ve klavye) veya pad (kumanda).
sw.JAXE_MNK|0 yerel fare ve klavyeyi kapat\u0131r (yaln\u0131zca kumanda).
sw.JAXE_PROMPTS|D\u00fc\u011fme simgeleri: keys, playstation veya xbox.
sw.JAXE_FIRST_PERSON|Birinci \u015fah\u0131s g\u00f6r\u00fcn\u00fcm\u00fcn\u00fc a\u00e7ar (F7 oyunda de\u011fi\u015ftirir).
sw.JAXE_HDR|HDR10 \u00e7\u0131k\u0131\u015f\u0131. Monit\u00f6r i\u00e7in Windows HDR'nin a\u00e7\u0131k olmas\u0131 gerekir, yoksa g\u00f6r\u00fcnt\u00fc SDR kal\u0131r.
sw.JAXE_HDR_PAPER_WHITE|HDR a\u00e7\u0131kken SDR men\u00fclerin ve HUD'un nit cinsinden parlakl\u0131\u011f\u0131.
sw.JAXE_STREAM_AUTO|Oyun ak\u0131t\u0131lan bellek havuzunu kart\u0131n belle\u011fine g\u00f6re y\u00f6netir; yaln\u0131zca kart dolarken JAXE_STREAM_FLOOR_MB de\u011ferine kadar iner.
sw.JAXE_STREAM_FLOOR_MB|Bu otomatik havuzun taban\u0131 (Series X'te 3600, Series S'te 2000). \u00c7ok d\u00fc\u015f\u00fck olursa zemin ve a\u011fa\u00e7lar eksik kal\u0131r.
sw.JAXE_CARD_BUDGET_MB|Test: oyunu kart\u0131n bellek b\u00fct\u00e7esi bu kadar MB'm\u0131\u015f gibi \u00e7al\u0131\u015ft\u0131r\u0131r (8 GB'l\u0131k bir kartta yakla\u015f\u0131k 7000).
sw.JAXE_SHADER_OPT|Daha h\u0131zl\u0131 shader \u00e7eviri se\u00e7enekleri (yerel 16 bit, basit \u00e7arpma, tam min/maks ve yar\u0131m yuvarlama). De\u011fi\u015fiklik shader'lar\u0131 bir kez yeniden derleyebilir.
sw.JAXE_FEED_DIRECT|Grafik heap'i do\u011frudan oyun belle\u011finden beslenir: RX 9070 XT'de yakla\u015f\u0131k +17 % fps.
sw.JAXE_PIPELINE_SMOOTH|Oynarken p\u00fcr\u00fczs\u00fcz shader derlemeleri (Compile: Smooth): ilk kez kar\u015f\u0131la\u015f\u0131lan pipeline'lar kareyi daha az bekletir.
sw.JAXE_PRELOAD_THREADS|Shader derleme i\u015f par\u00e7ac\u0131klar\u0131: low, medium veya max. Bir derleme \u00e7\u00f6kt\u00fc\u011f\u00fcnde (amdxc64) ya da CPU ve RAM k\u0131s\u0131tl\u0131yken daha az\u0131 yard\u0131mc\u0131 olur.
sw.JAXE_LOAD_RESET|0 y\u00fcklemelerden sonraki otomatik kare s\u0131f\u0131rlamay\u0131 kapat\u0131r (ba\u015flat\u0131c\u0131 bunu 12 GB alt\u0131 kartlarda a\u00e7ar).
sw.JAXE_HEAP_FIRST_LANE|AMD \u00e7\u00f6kme d\u00fczeltmesi, 1. k\u0131s\u0131m: descriptor heap indeksleri dalga ba\u015f\u0131na tek de\u011fer olarak okunur. 0 kapatmay\u0131 zorlar.
sw.JAXE_MESH_COUNTS|AMD \u00e7\u00f6kme d\u00fczeltmesi, 2. k\u0131s\u0131m: mesh programlar\u0131 ger\u00e7ekten yazd\u0131klar\u0131 say\u0131lar\u0131 bildirir.
sw.JAXE_OWNED_SLAB|AMD RX 7000 (RDNA 3) kartlarda d\u00fcnya y\u00fcklenirken GPU tak\u0131lmalar\u0131n\u0131 \u00f6nlemek i\u00e7in GPU'ya ait kopyalar\u0131n payla\u015f\u0131ml\u0131 heap'lere yerle\u015ftirilmesini kapat\u0131r.
sw.JAXE_D3D12_DRED|\u00c7\u00f6kme verisi: GPU \u00e7\u00f6kme ayr\u0131nt\u0131lar\u0131n\u0131 kaydeder. Kare h\u0131z\u0131na mal olur (ba\u015fka yerde \u00f6l\u00e7\u00fclen yakla\u015f\u0131k 13 %); yaln\u0131zca bir \u00e7\u00f6kmeyi yakalamak i\u00e7in kullan.
sw.JAXE_PERF_OVERLAY|Ba\u015flang\u0131\u00e7ta F9 performans paneli a\u00e7\u0131k.
sw.JAXE_NO_MODS|1 mods klas\u00f6r\u00fcnden hi\u00e7 mod y\u00fcklemez.
sw.JAXE_OWNED_ADDONS|0 = Standart s\u00fcr\u00fcm: Ultimate y\u00fckseltmesi veya eklenti paketi i\u00e7eri\u011fi yok.
sw.JAXE_COOP|\u0130ki oyunculu co-op (deneysel) y\u00fcklenmi\u015f ve bekliyor; F6, LAN veya VPN ile sunucu ol ya da kat\u0131l.
sw.JAXE_VIGNETTE|Oyunun kararan ekran kenarlar\u0131n\u0131 geri getirir (varsay\u0131lan olarak kapal\u0131).
sw.JAXE_DOF|Oyunun alan derinli\u011fini korur (varsay\u0131lan olarak kapal\u0131); birka\u00e7 program bir kez yeniden \u00e7evrilir.
sw.JAXE_THEME|Oyunun F9 / F10 katmanlar\u0131 i\u00e7in koyu g\u00f6r\u00fcn\u00fcm (Red, Santos ve Gold temalar\u0131nca ayarlan\u0131r).
log.mods|\u00d6ZELLE\u015eT\u0130R\u0130LM\u0130\u015e BA\u015eLATICI S\u00dcR\u00dcM\u00dc (OR\u0130J\u0130NAL JAXE'YE G\u00d6RE)\n------------------------------------------------------------\n\n1. Temalar, Renkler ve Diller\n   - Sistem > Tema alt\u0131nda yedi tema: Purple (sa\u011f altta palmiye sil\u00fcetli g\u00fcn bat\u0131m\u0131 alt\u0131n-turuncu vurgu), Red (hafif karbon dokulu k\u0131z\u0131l), Midnight (mikro nokta \u0131zgaral\u0131 arduvaz lacivert ve elektrik camg\u00f6be\u011fi), Santos (yanlarda Los Santos siluet manzaral\u0131 grafit ve z\u00fcmr\u00fct ye\u015fili), Gold (d\u00f6\u015femeli filigran desenli obsidyen ve l\u00fcks alt\u0131n), Synth (retro \u0131zgara \u00e7izgili outrun erik ve neon g\u00fcl-macenta) ve Slate (so\u011fuk g\u00fcm\u00fc\u015f vurgulu temiz, n\u00f6tr st\u00fcdyo grisi).\n   - Anl\u0131k ge\u00e7i\u015f t\u00fcm pencereyi, kayd\u0131r\u0131c\u0131lar\u0131, kartlar\u0131, arka planlar\u0131, \u00fcst vurgu \u00e7ubu\u011funu ve Windows 11 ba\u015fl\u0131k \u00e7ubu\u011funu tek karede, yeniden ba\u015flatmadan yeniden boyar.\n   - Red, Santos ve Gold oyun i\u00e7i F9/F10 katmanlar\u0131n\u0131 koyu moda e\u015fler (JAXE_THEME=red) ve her tema JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB) d\u0131\u015fa aktar\u0131r.\n   - Sistemdeki aray\u00fcz \u00f6l\u00e7e\u011fi: Auto veya 75%-150%, 1080p, 1440p ya da 4K ekranlar i\u00e7in yaz\u0131 tiplerini, sat\u0131r y\u00fcksekliklerini, kenar \u00e7ubu\u011funu, kartlar\u0131 ve d\u00fc\u011fmeleri \u00f6l\u00e7ekler. \u0130ste\u011fe ba\u011fl\u0131 Yard\u0131m \u00e7ubu\u011funu gizle (varsay\u0131lan Off), alttaki yard\u0131m \u00e7ubu\u011funu yaln\u0131zca imle\u00e7 bir ayar\u0131n \u00fczerindeyken g\u00f6sterir.\n   - En y\u00fcksek kalite g\u00f6stergeleri: Oyna sayfas\u0131ndaki \u2605 Ultra - Maxed PC profil kart\u0131 ve Grafik ile Ayr\u0131nt\u0131'daki en y\u00fcksek kalite se\u00e7eneklerinde \u2605 i\u015faretleri.\n   - Tema vurgu renginde jaxe+ ba\u015fl\u0131\u011f\u0131 ve kenar \u00e7ubu\u011fu logosu ile her sayfada temay\u0131 izleyen \u00f6zel koyu kayd\u0131rma \u00e7ubuklar\u0131.\n   - GPU'ya duyarl\u0131 Anahtarlar: Anahtarlar k\u0131lavuzu, alg\u0131lanan GPU'n i\u00e7in \u00f6nemli olan JAXE_ anahtarlar\u0131n\u0131 vurgular.\n   - Ara\u00e7lar'daki Bilgiyi Kopyala, alg\u0131lanan GPU/VRAM, etkin profil, \u00e7\u00f6z\u00fcn\u00fcrl\u00fck, \u00f6l\u00e7ekleyici ve JAXE_ anahtarlar\u0131n\u0131 sorun giderme i\u00e7in panoya kopyalar.\n   - Sistem > Dil alt\u0131nda on bir dil, Espa\u00f1ol (Spanish) gibi iki dilli adlarla: English, Espa\u00f1ol, Portugu\u00eas, Fran\u00e7ais, \u0420\u0443\u0441\u0441\u043a\u0438\u0439, Deutsch, T\u00fcrk\u00e7e, \u7b80\u4f53\u4e2d\u6587, \u7e41\u9ad4\u4e2d\u6587, \ud55c\uad6d\uc5b4, \u65e5\u672c\u8a9e. Se\u00e7im t\u00fcm ba\u015flat\u0131c\u0131y\u0131 an\u0131nda \u00e7evirir, yeniden ba\u015flatma gerekmez.\n\n2. Duyarl\u0131 D\u00fczen, \u00d6l\u00e7ekleme ve Pencere Belle\u011fi\n   - Sayfalar en fazla 1000 px geni\u015fli\u011fe kadar yatayda ortalan\u0131r; pencere b\u00fcy\u00fcd\u00fck\u00e7e yaz\u0131 tipleri 1.20x'e kadar \u00f6l\u00e7eklenir ve denetimler 420'den 540 px'e geni\u015fler.\n   - Alt \u00e7ubuk (92 -> 62 px) ve OYNA - F5 d\u00fc\u011fmesi (56 -> 40 px) ek dikey alan i\u00e7in b\u00fcy\u00fct\u00fcld\u00fc\u011f\u00fcnde kademeli olarak inceltilir; yard\u0131m paneli ise uzun a\u00e7\u0131klamalar asla kesilmesin diye dinamik olarak (260 px'e kadar) b\u00fcy\u00fcr.\n   - Ak\u0131c\u0131 s\u00fcr\u00fckleme i\u00e7in \u00e7ift tamponlu pencere ve ResizeEnd d\u00fczen g\u00fcncellemeleri; ayr\u0131ca pencere boyutu, konumu ve ekran\u0131 kaplama durumu i\u00e7in winpos.json kal\u0131c\u0131l\u0131\u011f\u0131.\n\n3. Sekmeler Aras\u0131 Genel Arama\n   - Ctrl+F ile a\u00e7\u0131lan kenar \u00e7ubu\u011fu arama kutusu ayar adlar\u0131n\u0131 \u00f6nerir ve Grafik, Ayr\u0131nt\u0131 ve Sistem'i [Graphics], [Detail] ve [System] etiketleri ile canl\u0131 denetimler i\u00e7eren tek bir Arama sonu\u00e7lar\u0131 g\u00f6r\u00fcn\u00fcm\u00fcnde birlikte s\u00fczer.\n   - Kutuyu temizlemek, x'e t\u0131klamak veya Esc'ye basmak aramadan \u00e7\u0131kar ve \u00f6nceki sekmene d\u00f6ner.\n\n4. \u00d6zel Kayd\u0131r\u0131c\u0131lar ve Geri Gelen \u00d6l\u00e7ekleyici Oranlar\u0131\n   - Ayr\u0131nt\u0131 sayfas\u0131nda Keskinlik (%0 Off'tan %100'e %10'luk ad\u0131mlarla) ve Pozlama (-1.00 ile +1.00 EV aras\u0131 0.25 ad\u0131mlarla) i\u00e7in temaya uyumlu \u00f6zel kayd\u0131r\u0131c\u0131lar; her birinde bir Profile ge\u00e7i\u015f d\u00fc\u011fmesi var.\n   - \u00d6l\u00e7ekleme kalitesine ve ba\u015flatma \u00f6l\u00e7eklemesine Ultra Quality (0.77x) ve Ultra Performance (0.33x) geri getirildi; ayr\u0131ca geni\u015fletilmi\u015f FSR/\u00f6l\u00e7ekleyici oran ipu\u00e7lar\u0131.\n\n5. De\u011fi\u015ftirilmi\u015f Ayar Takibi ve Sekme Ba\u015f\u0131na S\u0131f\u0131rlama\n   - De\u011fi\u015ftirilen ayarlar vurgu noktas\u0131 ve renkli etiketle g\u00f6r\u00fcn\u00fcr; Grafik, Ayr\u0131nt\u0131 ve Sistem sekmelerinde canl\u0131 de\u011fi\u015fiklik say\u0131lar\u0131 ve ba\u015flatma \u00e7ubu\u011funda [n \u00f6zel ayar] rozeti bulunur.\n   - Sa\u011f \u00fcstteki S\u0131f\u0131rla d\u00fc\u011fmeleri, onaydan sonra yaln\u0131zca o sekmenin ayarlar\u0131n\u0131 varsay\u0131lana d\u00f6nd\u00fcr\u00fcr.\n\n6. Oyna Sekmesi Yenilikleri, \u00d6zel Profil Yuvalar\u0131 ve Otomatik Yedekler\n   - Geni\u015fletilmi\u015f \u2605 Ultra - Maxed PC, High End - Series X ve Low End - Series S haz\u0131r ayar kartlar\u0131, donan\u0131m kart\u0131nda canl\u0131 shader \u00f6nbellek boyutu (GB) ve etkin mod sayac\u0131, ayr\u0131ca Oyun Klas\u00f6r\u00fc ile Kay\u0131tlar/Veriler i\u00e7in h\u0131zl\u0131 a\u00e7ma d\u00fc\u011fmeleri.\n   - Tek t\u0131kla tam kurulum ge\u00e7i\u015fi i\u00e7in kal\u0131c\u0131 iki \u00f6zel profil yuvas\u0131 (Yuva 1 ve Yuva 2, profiles.json i\u00e7inde).\n   - Her a\u00e7\u0131l\u0131\u015ftan \u00f6nce otomatik d\u00f6nen kay\u0131t yedekleri (data\\<title id>\\auto-backups\\, en yeni 3 kopya tutulur).\n\n7. Klavye K\u0131sayollar\u0131, ? Kontroller ve Anahtar Ba\u015fvurular\u0131\n   - OYNA - F5 ba\u015flatma d\u00fc\u011fmesi; 1-6 (veya NumPad 1-6) sekmelere atlar; Ctrl+Tab sekmeler aras\u0131nda dola\u015f\u0131r; F5 veya Ctrl+Enter ba\u015flat\u0131r; Esc metin kutular\u0131ndan \u00e7\u0131kar veya aramay\u0131 temizler.\n   - Sistem'deki ? Kontroller d\u00fc\u011fmesi, temaya uyumlu v2026.12.09.2 klavye, fare, jaxe tu\u015fu ve ba\u015flat\u0131c\u0131 k\u0131sayol k\u0131lavuzunu tek t\u0131kla bindings.ini a\u00e7 d\u00fc\u011fmesiyle a\u00e7ar.\n   - Sistem'deki di\u015fli Anahtarlar d\u00fc\u011fmesi, ba\u015flat\u0131c\u0131n\u0131n bildi\u011fi her JAXE_ anahtar\u0131n\u0131 stok varsay\u0131lan\u0131, bir sonraki a\u00e7\u0131l\u0131\u015f de\u011feri ve ne yapt\u0131\u011f\u0131yla listeler; Anahtar Ekle onu Geli\u015fmi\u015f anahtarlara ekler. Geli\u015fmi\u015f anahtarlar kutusu ilk giri\u015f i\u00e7in anahtar adlar\u0131 da \u00f6nerir.\n\n8. \u00c7ift G\u00f6r\u00fcn\u00fcml\u00fc De\u011fi\u015fiklik G\u00fcnl\u00fc\u011f\u00fc ve Ara\u00e7lar \u0130yile\u015ftirmesi\n   - Ba\u015flat\u0131c\u0131 Modlar\u0131 ile Resmi S\u00fcr\u00fcm notlar\u0131 aras\u0131nda ge\u00e7i\u015f yap (yerel ya da \u00e7evrimd\u0131\u015f\u0131 yedekli olarak proje deposundan al\u0131n\u0131r).\n   - Uzun etiketler kesilmesin diye daha geni\u015f 176 x 42 Ara\u00e7lar d\u00fc\u011fmeleri ve ba\u015flatma \u00e7ubu\u011funun alt\u0131nda tam alt kayd\u0131rma bo\u015flu\u011fu.
'@
foreach ($TrLn in ($trData -split "`r?`n")) { if ($TrLn -match '^([^|]+)\|(.*)$') { $i18n[$LangTr][$Matches[1]] = [regex]::Unescape($Matches[2]) } }
function T($key) {
    $lang = ([string]$s.Language -replace '\s*\([^)]+\)$', '')
    $d = $script:i18n[$lang]
    if ($d -and $d.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$d[$key])) { return [string]$d[$key] }
    $e = $script:i18n['English']
    if ($e.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$e[$key])) { return [string]$e[$key] }
    return [string]$key
}
# TL: text of the picked language for modals, dialogs and changelog; $en (English literal) when that language has none.
function TL($key, $en) {
    $d = $script:i18n[([string]$s.Language -replace '\s*\([^)]+\)$', '')]
    if ($d -and $d.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$d[$key])) { return [string]$d[$key] }
    return [string]$en
}
# Every control whose text follows the language: Apply-Language re-reads each through T. $en (when given) is the English
# text, filed under $key unless English already has it; $prefix is kept in front (the gear of Switches); $prop is Text
# unless another property carries the text.
$script:trList = New-Object Collections.ArrayList
function Reg-T($ctl, $key, $en = $null, $prefix = '', $prop = 'Text') {
    if ($null -ne $en -and -not $script:i18n['English'].ContainsKey($key)) { $script:i18n['English'][$key] = [string]$en }
    $ctl.$prop = $prefix + (T $key)
    [void]$script:trList.Add([pscustomobject]@{ C = $ctl; K = $key; Pre = [string]$prefix; Prop = [string]$prop })
}

# ---- look ----
# Theme (System > Theme; the game's F10 menu and F9 panel follow it through JAXE_THEME).
# Purple: deep purple night, neon magenta, sunset orange and peach. Red: near-black with red.
# Midnight: slate navy with electric cyan. Santos: graphite with emerald green. Gold: obsidian with luxury gold.
# Synth: outrun midnight plum with neon rose-magenta (Red, Santos and Gold give the game's menus the dark look).
$ThemeAtStart = if ($s.Theme -in 'Purple', 'Red', 'Midnight', 'Santos', 'Gold', 'Synth', 'Slate') { $s.Theme } else { 'Purple' }
# Theme palettes: one reusable function so a theme pick repaints the open launcher (see Switch-Theme).
$script:PalPrev = $null
function Set-ThemePalette($name) {
    if ($name -notin 'Purple', 'Red', 'Midnight', 'Santos', 'Gold', 'Synth', 'Slate') { $name = 'Purple' }
    # Remember the outgoing palette so Switch-Theme can map every old colour to its new one.
    if ($null -ne $script:Bg) {
        $script:PalPrev = [ordered]@{ Bg = $script:Bg; Side = $script:Side; Card = $script:Card; Panel = $script:Panel; Line = $script:Line; Text = $script:Text
            Muted = $script:Muted; Red = $script:Red; Hover = $script:Hover; Sunset = $script:Sunset; Peach = $script:Peach }
    }
    $script:CurTheme = $name
    $script:Gradient = $false
    # Sunset gradient colours (PLAY and the band across the top; a player's design): used by Purple only.
    $script:SunPurple = [Drawing.Color]::FromArgb(0x7B, 0x20, 0x8F)
    $script:SunCoralPink = [Drawing.Color]::FromArgb(0xF3, 0x6A, 0x78)
    $script:SunCoral = [Drawing.Color]::FromArgb(0xF8, 0x75, 0x72)
    $script:SunOrange = [Drawing.Color]::FromArgb(0xFF, 0x9B, 0x55)
    $script:SunYellow = [Drawing.Color]::FromArgb(0xFF, 0xB4, 0x58)
    if ($name -eq 'Red') {
        $script:Red    = [Drawing.Color]::FromArgb(237, 28, 36)
        $script:Bg     = [Drawing.Color]::FromArgb(22, 22, 25)
        $script:Side   = [Drawing.Color]::FromArgb(14, 14, 16)
        $script:Card   = [Drawing.Color]::FromArgb(31, 31, 35)
        $script:Panel  = [Drawing.Color]::FromArgb(42, 42, 47)
        $script:Line   = [Drawing.Color]::FromArgb(50, 50, 55)
        $script:Text   = [Drawing.Color]::FromArgb(232, 232, 234)
        $script:Muted  = [Drawing.Color]::FromArgb(140, 140, 148)
        $script:Sunset = [Drawing.Color]::FromArgb(237, 28, 36)
        $script:Peach  = [Drawing.Color]::FromArgb(237, 28, 36)
        $script:Hover  = [Drawing.Color]::FromArgb(26, 26, 30)
        $script:NavOn  = [Drawing.Color]::FromArgb(30, 24, 26)
        $script:PlayFg    = [Drawing.Color]::White
        $script:PlayHover = [Drawing.Color]::FromArgb(255, 64, 70)
    } elseif ($name -eq 'Midnight') {
        $script:Red    = [Drawing.Color]::FromArgb(56, 189, 248)
        $script:Bg     = [Drawing.Color]::FromArgb(19, 26, 36)
        $script:Side   = [Drawing.Color]::FromArgb(12, 17, 26)
        $script:Card   = [Drawing.Color]::FromArgb(27, 36, 49)
        $script:Panel  = [Drawing.Color]::FromArgb(37, 49, 66)
        $script:Line   = [Drawing.Color]::FromArgb(51, 67, 89)
        $script:Text   = [Drawing.Color]::FromArgb(232, 240, 248)
        $script:Muted  = [Drawing.Color]::FromArgb(148, 168, 192)
        $script:Sunset = [Drawing.Color]::FromArgb(56, 189, 248)
        $script:Peach  = [Drawing.Color]::FromArgb(56, 189, 248)
        $script:Hover  = [Drawing.Color]::FromArgb(21, 29, 41)
        $script:NavOn  = [Drawing.Color]::FromArgb(27, 36, 49)
        $script:PlayFg    = $script:Side
        $script:PlayHover = [Drawing.Color]::FromArgb(105, 210, 255)
        $script:Gradient = $false
    } elseif ($name -eq 'Santos') {
        $script:Red    = [Drawing.Color]::FromArgb(52, 211, 153)
        $script:Bg     = [Drawing.Color]::FromArgb(22, 27, 25)
        $script:Side   = [Drawing.Color]::FromArgb(14, 18, 16)
        $script:Card   = [Drawing.Color]::FromArgb(30, 38, 35)
        $script:Panel  = [Drawing.Color]::FromArgb(40, 50, 46)
        $script:Line   = [Drawing.Color]::FromArgb(55, 68, 63)
        $script:Text   = [Drawing.Color]::FromArgb(234, 242, 238)
        $script:Muted  = [Drawing.Color]::FromArgb(152, 170, 162)
        $script:Sunset = [Drawing.Color]::FromArgb(52, 211, 153)
        $script:Peach  = [Drawing.Color]::FromArgb(52, 211, 153)
        $script:Hover  = [Drawing.Color]::FromArgb(24, 31, 28)
        $script:NavOn  = [Drawing.Color]::FromArgb(30, 38, 35)
        $script:PlayFg    = $script:Side
        $script:PlayHover = [Drawing.Color]::FromArgb(90, 228, 175)
        $script:Gradient = $false
    } elseif ($name -eq 'Gold') {
        $script:Red    = [Drawing.Color]::FromArgb(234, 179, 8)
        $script:Bg     = [Drawing.Color]::FromArgb(18, 18, 22)
        $script:Side   = [Drawing.Color]::FromArgb(12, 12, 15)
        $script:Card   = [Drawing.Color]::FromArgb(26, 26, 32)
        $script:Panel  = [Drawing.Color]::FromArgb(36, 36, 44)
        $script:Line   = [Drawing.Color]::FromArgb(52, 52, 62)
        $script:Text   = [Drawing.Color]::FromArgb(244, 242, 236)
        $script:Muted  = [Drawing.Color]::FromArgb(165, 160, 148)
        $script:Sunset = [Drawing.Color]::FromArgb(234, 179, 8)
        $script:Peach  = [Drawing.Color]::FromArgb(234, 179, 8)
        $script:Hover  = [Drawing.Color]::FromArgb(22, 22, 27)
        $script:NavOn  = [Drawing.Color]::FromArgb(28, 28, 35)
        $script:PlayFg    = $script:Side
        $script:PlayHover = [Drawing.Color]::FromArgb(250, 204, 21)
        $script:Gradient = $false
    } elseif ($name -eq 'Synth') {
        $script:Red    = [Drawing.Color]::FromArgb(236, 72, 153)
        $script:Bg     = [Drawing.Color]::FromArgb(24, 14, 38)
        $script:Side   = [Drawing.Color]::FromArgb(15, 9, 25)
        $script:Card   = [Drawing.Color]::FromArgb(34, 20, 52)
        $script:Panel  = [Drawing.Color]::FromArgb(46, 28, 68)
        $script:Line   = [Drawing.Color]::FromArgb(64, 40, 92)
        $script:Text   = [Drawing.Color]::FromArgb(248, 238, 252)
        $script:Muted  = [Drawing.Color]::FromArgb(180, 156, 204)
        $script:Sunset = [Drawing.Color]::FromArgb(244, 114, 182)
        $script:Peach  = [Drawing.Color]::FromArgb(236, 72, 153)
        $script:Hover  = [Drawing.Color]::FromArgb(28, 16, 44)
        $script:NavOn  = [Drawing.Color]::FromArgb(36, 21, 56)
        $script:PlayFg    = [Drawing.Color]::White
        $script:PlayHover = [Drawing.Color]::FromArgb(244, 114, 182)
        $script:Gradient = $false
    } elseif ($name -eq 'Slate') {
        $script:Red    = [Drawing.Color]::FromArgb(203, 213, 225)
        $script:Bg     = [Drawing.Color]::FromArgb(28, 29, 33)
        $script:Side   = [Drawing.Color]::FromArgb(20, 21, 24)
        $script:Card   = [Drawing.Color]::FromArgb(37, 39, 44)
        $script:Panel  = [Drawing.Color]::FromArgb(48, 51, 58)
        $script:Line   = [Drawing.Color]::FromArgb(66, 70, 79)
        $script:Text   = [Drawing.Color]::FromArgb(238, 240, 244)
        $script:Muted  = [Drawing.Color]::FromArgb(156, 162, 173)
        $script:Sunset = [Drawing.Color]::FromArgb(203, 213, 225)
        $script:Peach  = [Drawing.Color]::FromArgb(203, 213, 225)
        $script:Hover  = [Drawing.Color]::FromArgb(32, 34, 39)
        $script:NavOn  = [Drawing.Color]::FromArgb(39, 42, 48)
        $script:PlayFg    = $script:Side
        $script:PlayHover = [Drawing.Color]::FromArgb(226, 232, 240)
        $script:Gradient = $false
    } else {
        $script:Red    = [Drawing.Color]::FromArgb(255, 168, 70)
        $script:Bg     = [Drawing.Color]::FromArgb(58, 26, 92)
        $script:Side   = [Drawing.Color]::FromArgb(38, 16, 64)
        $script:Card   = [Drawing.Color]::FromArgb(70, 32, 110)
        $script:Panel  = [Drawing.Color]::FromArgb(88, 42, 132)
        $script:Line   = [Drawing.Color]::FromArgb(104, 56, 150)
        $script:Text   = [Drawing.Color]::FromArgb(246, 238, 250)
        $script:Muted  = [Drawing.Color]::FromArgb(196, 172, 214)
        $script:Sunset = [Drawing.Color]::FromArgb(255, 176, 84)
        $script:Peach  = [Drawing.Color]::FromArgb(255, 150, 110)
        $script:Hover  = [Drawing.Color]::FromArgb(52, 24, 84)
        $script:NavOn  = [Drawing.Color]::FromArgb(70, 32, 110)
        $script:PlayFg    = $script:Side
        $script:PlayHover = $script:Sunset
        $script:Gradient = $true
    }
    foreach ($bn in 'brPanel', 'brRed') {
        $ob = Get-Variable -Name $bn -Scope Script -ValueOnly -ErrorAction SilentlyContinue
        if ($ob) { try { $ob.Dispose() } catch { } }
    }
    $script:brPanel = New-Object Drawing.SolidBrush $script:Panel
    $script:brRed   = New-Object Drawing.SolidBrush $script:Red
}
Set-ThemePalette $ThemeAtStart
# Gold watermark: a 160x160 transparent tile (faint warm gold, original diamond lattice), decoded once and kept as a
# TextureBrush that Paint-Decor tiles behind the cards while the Gold theme is active.
$GoldTileB64 = @'
iVBORw0KGgoAAAANSUhEUgAAAKAAAACgCAYAAACLz2ctAAALM0lEQVR42u1d23LiyBJMta6AzZzz/59x/mrfxhijC4jzQPVuBQuouhGesDozQmHHjiS8UlLV
denK7K//Nf8FkAEYAOxwH/8BcJo4BwByAL8AHAF8gFgCSgDvADoA+4lzCwBbOa+7c84aQAPg7IR8eHAy1L+XANzEeSchXyFkJH4+jvJeK8P7P8rRTHDpDCBz
Yvk+AfQTN27lotrwB7fys+a7WwTOQppMSGh5/7kYoXtG6hNA78Sl9rCZ4cxo1QYAoxDQ8f0tAn2AARoM5w4APq3kWAN4kz9iH/iNKfnuFoFRSJMb3ql//5Mu
2xkCiq348y8xm2fjH+z9fMN3txj4pVVjPHfSZbsJl7uVc3bqw0PXDjmDkUUFI0fhRm60mE0MAVcSdvtUyhARtv+S+3ey6CSWAZ8tsQYj7kEw8i8COiHeSi7e
CZND4Mmbidve850tNhjJjMHoCg+Shvr3N7npLsLqOQAbsX6jEG/g+8JSUzKNWMHOYAXXwo/xngVsZL03Rrpcn/0u5Rvym+RLwg3XRot5N3ApxF2WwtRDQJQL
deO1/H6Qg1g2TmJgSuHQcSIY6cVaXvMrc3KTvazXQsiXictey4fsSD5awTs4iLetrr2mE3fZIc7lVvJN+KDLTTIYsdaHT3LUirRbvwYMTZH4i/MnImViOVYw
pD7sA92NXPvhAl3uRo4zLlWRL76D5K1gSDByFrL69Ny5MH5QLszNZcG5Z3KZuAowyoll2NmTTp9nIWAlVi97IlImsOj6cCXZkMFoMWEl4N+dqxMdrgSSb1Yt
7yWbEVELdqoLxrfhk3zE7A3I7kEXTOEjlYlEI0H0YvkaQ334IQF9I4HTkQqfL4Hp+nAf04Ds1M83IeBJrF7L50ogvDLShFY0Sgk2coli9kwsE4irD/vdkIV1
2eb7/3Jc0iusahDP4BAYjDSOjQQE5k3JjLjkBR8FI76qtnZsJCC+ef+wb2SpARwdXS7xwmAke9DIcgCwK/i8CMxfH+6EbIV410wC3VpV1XprLZggYqxgLcco
673iViMLCUi8uj7sR7rcnKzFuS3Eq5tVMyHefmpbJkFg5gaFUY6jZV8wQeBFHdOIHU5EEC8FCUiQgAQJSBAkIEECEgQJSJCABEECEiQgQZCABAlIECQgQQIS
xKxgO9Zrv9wbXPZEnLjzkAT87ue6wT/CfiMus7g5Z4cEfDm0bMWXkFDvECO4BnwJtGyFn6HdInJoDy0gEYL8auvhp9rwr3eI5ZytTQs4N2o10LPFZdTJ+OTQ
HhKQgFVJfiO/7x/IVgxKoiDjY6MLnsPlrsWtWmQrtMJkadktRgtI4IFshVcG7XAZbXd61QRRWkACVzO0V8rldi9SmCQBibti3Cch3zFyWkDpZ+PxsZKAFpRC
PicW7/DETEU9QfSLlRGuAWGoalzLVoxPThBtJRJmSoYERIgYdzvjvJQzCUgXbGkkeIVsxSj3tShMkoAJNxK0L9RD9gqTNQlI4GqG8SjE6yMj5bNcP04EI0ch
YdL1YRLw8gzW92YYB9zjTU0EPRrWjJ1cV6Ws0eLYSIB3pQy6iyBfg0tl5IxL0+lgrHboYCQjAdN0ub6R4DNCGVRHyp3qgunkuRZGhUkXqjBJAuLHNxK8X4lx
9xH32Ir7vCbvIERcBQg9N1wDIpmqxpuSDYipRtRiOf0+j9OdZPPaIGGffH3YJdZI8H4lGxDqcjdydHfIdz2cuw7okqlpAdlIYGm5/zJEuKOQsDZEuIOqDx9S
0+5zCXzBtqoJ9COCfBWAX/KsQpTkW7mmCqgPV6ALXlw91zcSfEas99Zyj15cbgh5/WakJkBPoyYBsSjt2lGlO0Kfy1bIc4gkr7eChbhwi8vOUwsMXQJyUVlg
mqMUl5vjeSV5n2xuAlIyKxJwOQjdjeYrI0dV1ZhDQdxS7dD7hx0JuCwJeWdc4Gdqv8doOLcW65bPlGZpU1sLukRUG0NychaX6cRSbiRQ2T54liexbjXrw2kS
0DeAFsb67GAgix82dJYjm1i7tcYAQ1vskgTEosSTQ9zg1J6NLPBZ9gH14aT2D6dCQD8ksjL8P/tm0cbgqjNFxs5ALEuA4V22JX1DAv6wYMRabZhymSdccoOD
HJ+GXGMbsBkpmWDEJabebSXAYDh3wCVPaG3nKuULkBs/f5TPdyTgsoKR3LDA9xazmukZ6ZLePtBilyQgFpeSaQKCkerJ5ldf0gutR3cBVRQS8IfABxilsT47
PEGAUuUHYze2n+XvzElALC4lUwW0VBWRza9HXFq4hgjy/lLzaE4k4DKDkcwYDKwCnue7nN+K5Ruf6Nz+Mq4ZwY5o/LiUTCNWsDNYQcv+Dr03eBdh9XTn9ijE
G5iGYWWkNwQufm/wGOlyrzu3f6cysiPVyQghu9F8s6jfs3G+sVGpEkt5iGhc1fNoDkhsSkLKkxFCrODhRktXcbU3+OuJje3jDM2vJOAPDEas9eGTHPWVNgjE
XfaRLrcSS/yR6pSs1GfDhNaHfaBh2RuMCWGb/IlImQRckBVEYLNoFZke0Rvbz8ptg/MB04UOMKamlZ7VNIUhoiT3Jj9jR8CRgFhufbiSaHQwWkwEbmzfiAWM
jZRJQCy7Pqx3o40za8k1ynp2fNxcA35HA6je2O5HwJF8JODkno1mht1opZJv7SLn0ZCASK8+3M/QALq6IWzD9R4JCLx4N5qTKHclLvdjRmEbBiFIpz58VPuH
jwEud43XCdvQAiaEQ2Aw4rXkcrl2R/KRgHgyJTMahhllaixHso0EJOCf2T/sGwm85u8udbktEvB1wUhmaCRgSY1BCOauD3dqANFwpSXnqxo9HxUJ+EorWOMf
8cLNk1pyBAkYXR8ulbDNno+Ga8DvblbVwjYELSC+s0FhlIO1XBIQf7JjmqALJkhAgiABCRKQIEhAggQkCBKQIAEJggQkSECCIAEJEpAgSECCBCQIxLdjedmA
QQ31JohvIWAh5MuVbsVvcM4J8Q0E1LIBX0JCvUOMIF6yBtSyAX6GcYvEJOSJP2MBr2cYf6oZJ3qHWM4ticTcFvB6t//HjQE7h1Qk5InvJ+BGft8/kA0YlERB
xsdGzIAMwNq6218rTJbcLUY8idxPm3ABA3YYjBBzoFIztPsiILcXojBJELgzQ3ullnxdETEtoFSz8QgiVIz7JOQ7ImIygp4g+sXKCAHbDO2NkLDDJaMyxjYj
nMUKZkzJELDP0NayFeOz3TBeNZIEJBAgxt3ONZxolGDEojBJIMnq2sYqW1E8qTBZk4DEnUaW1qKHXNyIVM5y4TgRjByFhKwPE3qG9ij86UOaEbwUvZ8IejRI
TXVyXUWNjORd7jp2hrYTs7kVy/dbXGoTGIywPpwmaolyvTJosGyFE/Z2qgumk/9eGBUm3ZMKk8TPdbm+keUzQhk0A/Dmblw8CBFXAULPrA8jqUaC9ysx7j7i
Hr8AVMWNi32yeW2QsGd9GMlVNd6UbEVMNawWy3kC8OEmhnPXAV0yTExj8Y0E71eyFaEudyPH30ryxYNkcy+kmopwB1UfPlCuFMk0EsT0/4nVbC2luFb+vQqo
D1d8X4tLsWxVE/JHBPkqWe+5W0ryziBX1QToadANL6+e6xsJPiPWe2u5R49Liu8YOpqjlW9Bjun6cC/nUfwGi9FOHlW6LdRtb8V4HR6R1xmTzU1ASmbFd4cl
yZVlgWm2UlxuDoOSvDMqiFuqHXr/MIceLQOhuyF9ZeSoqmqmUlxuSLNUAVaQa8HluOHOGIxCkXRvyIZkAGpfits+IOFJGM36cLpuOCQnbFmy+TXixskFU36+
NQYY+hvD+vAy4BuQi4D+gCkD5Nv4zv8HcKxyXNOtc6YAAAAASUVORK5CYII=
'@
$script:GoldBrush = $null
try {
    $tileBytes = [Convert]::FromBase64String(($GoldTileB64 -replace '\s', ''))
    $tileMs = New-Object IO.MemoryStream (, $tileBytes)
    $tileImg = [Drawing.Image]::FromStream($tileMs)
    $script:GoldTile = New-Object Drawing.Bitmap($tileImg)
    $tileImg.Dispose(); $tileMs.Dispose()
    $script:GoldBrush = New-Object Drawing.TextureBrush($script:GoldTile, [Drawing.Drawing2D.WrapMode]::Tile)
} catch { $script:GoldBrush = $null }
$Green  = [Drawing.Color]::FromArgb(88, 200, 124)
$Amber  = [Drawing.Color]::FromArgb(242, 184, 64)
$White  = [Drawing.Color]::White
$Bullet = ([string][char]0x2022) + ' '
$Star = ([string][char]0x2605) + ' '
$fBase = New-Object Drawing.Font('Segoe UI', 10)
$fSm   = New-Object Drawing.Font('Segoe UI', 9.5)
$fH1   = New-Object Drawing.Font('Segoe UI Semibold', 18)
$fH2   = New-Object Drawing.Font('Segoe UI Semibold', 11)
$script:uiScale = 1.0
$script:lastPageW = 720
# ---- one right edge for every value control; the Santos wallpaper ----
# Value controls (drop-downs, segmented bars, sliders, the Advanced switches box) and the Reset tab / ? Controls / Switches
# buttons are placed from their own page's client width (scrollbar included) with the same 32 px margin and no Anchor:
# an Anchor taken before a page's vertical scrollbar appeared left some rows 12-17 px further right than the rest.
$script:ctrlW = 420
$script:edgeBusy = $false
$script:edgeAgain = $false
function Get-RightEdge($ctl) {
    $par = $ctl.Parent
    if ($par) { return ($par.ClientSize.Width - 32) }
    $script:lastPageW - 32
}
function Set-ControlEdge($c) {
    if (-not $c -or -not $c.Parent) { return }
    $cw = $script:ctrlW; $sc = $script:uiScale
    if ($c.Anchor -ne [Windows.Forms.AnchorStyles]'Top, Left') { $c.Anchor = [Windows.Forms.AnchorStyles]'Top, Left' }
    if ($c.Name -eq 'jaxeSlider') {
        $c.Size = New-Object Drawing.Size($cw, [int](32 * $sc))
        $sbw = [int](68 * (Get-UiMult)); foreach ($b in $c.Controls) { $b.Size = New-Object Drawing.Size($sbw, $c.Height) }
    } elseif ($c -is [Windows.Forms.Panel]) {
        $cnt = [math]::Max(1, $c.Controls.Count)
        $bw = [int]([math]::Min($cw, [int](105 * $sc * $cnt)) / $cnt)
        $c.Size = New-Object Drawing.Size(($bw * $cnt), [int](32 * $sc))
        $i = 0
        foreach ($b in $c.Controls) { $b.Location = New-Object Drawing.Point(($i * $bw), 0); $b.Size = New-Object Drawing.Size($bw, $c.Height); $i++ }
    } else { $c.Width = $cw }
    $c.Left = (Get-RightEdge $c) - $c.Width
}
function Set-RightEdges {
    if ($script:edgeBusy) { $script:edgeAgain = $true; return }
    $script:edgeBusy = $true
    try {
        $tries = 0
        do {
            $script:edgeAgain = $false
            $tries++
            if ($boxes) { foreach ($c in @($boxes.Values)) { Set-ControlEdge $c } }
            if ($xt) { Set-ControlEdge $xt }
            foreach ($rb in @($resetBtns)) { if ($rb -and $rb.Parent) { $rb.Anchor = [Windows.Forms.AnchorStyles]'Top, Left'; $rb.Left = (Get-RightEdge $rb) - $rb.Width } }
            if ($ctlBtn -and $ctlBtn.Parent) { $ctlBtn.Anchor = [Windows.Forms.AnchorStyles]'Top, Left'; $ctlBtn.Left = (Get-RightEdge $ctlBtn) - $resetBtns[0].Width - 8 - $ctlBtn.Width }
            if ($swBtn -and $swBtn.Parent) { $swBtn.Anchor = [Windows.Forms.AnchorStyles]'Top, Left'; $swBtn.Left = (Get-RightEdge $swBtn) - $resetBtns[0].Width - 8 - $ctlBtn.Width - 8 - $swBtn.Width }
            # The divider lines of Graphics, Detail, System and the search page end at the same edge as the controls.
            if ($pages -and $pages.Count -ge 4) {
                foreach ($pg in @($pages[1], $pages[2], $pages[3], $pgSearch)) {
                    if (-not $pg) { continue }
                    foreach ($ln in $pg.Controls) { if ($ln -is [Windows.Forms.Panel] -and $ln.Height -le 2 -and $ln.Left -eq 32) { $ln.Width = [math]::Max(100, $pg.ClientSize.Width - 64) } }
                }
            }
            foreach ($ec in (@($boxes.Values) + @($xt))) {
                if ($ec -and $ec.Parent -and (($ec.Left + $ec.Width) -ne (Get-RightEdge $ec))) { $script:edgeAgain = $true; break }
            }
        } while ($script:edgeAgain -and $tries -lt 3)
    } finally { $script:edgeBusy = $false }
}
# A curved ribbon as one polygon: the trunk (tapering) or a palm frond (pointed leaf), from a quadratic curve.
function New-Ribbon($x0, $y0, $cx, $cy, $x1, $y1, $n, $kind, $wa, $wb) {
    $lf = @(); $rt = @()
    for ($i = 0; $i -le $n; $i++) {
        $t = $i / $n; $u = 1 - $t
        $px = $u * $u * $x0 + 2 * $u * $t * $cx + $t * $t * $x1
        $py = $u * $u * $y0 + 2 * $u * $t * $cy + $t * $t * $y1
        $dx = 2 * $u * ($cx - $x0) + 2 * $t * ($x1 - $cx)
        $dy = 2 * $u * ($cy - $y0) + 2 * $t * ($y1 - $cy)
        $dl = [math]::Sqrt($dx * $dx + $dy * $dy); if ($dl -lt 0.001) { $dl = 1 }
        $nx = -$dy / $dl; $ny = $dx / $dl
        $wd = if ($kind -eq 'trunk') { $wa + ($wb - $wa) * $t } else { $wa * [math]::Sin([math]::PI * $t) * (1 - 0.35 * $t) }
        $lf += [Drawing.PointF]::new([single]($px + $nx * $wd), [single]($py + $ny * $wd))
        $rt += [Drawing.PointF]::new([single]($px - $nx * $wd), [single]($py - $ny * $wd))
    }
    [array]::Reverse($rt)
    , [Drawing.PointF[]](@($lf) + @($rt))
}
# One palm (trunk, crown, nine fronds) as separate polygons, base at ($bx, $by), $ht tall, $lean > 0 leans the crown right.
function Add-PalmPolys($list, $bx, $by, $ht, $lean) {
    $kx = $bx + $lean * $ht * 0.22; $ky = $by - $ht
    $qx = $bx - $lean * $ht * 0.10; $qy = $by - $ht * 0.5
    [void]$list.Add((New-Ribbon $bx $by $qx $qy $kx $ky 14 'trunk' ($ht * 0.034) ($ht * 0.017)))
    $cr = $ht * 0.035; $pts = @()
    for ($i = 0; $i -lt 12; $i++) { $an = $i * [math]::PI / 6; $pts += [Drawing.PointF]::new([single]($kx + $cr * [math]::Cos($an)), [single]($ky + $cr * [math]::Sin($an))) }
    [void]$list.Add([Drawing.PointF[]]$pts)
    foreach ($a in @(-190, -165, -140, -115, -90, -65, -40, -15, 10)) {
        $rad = $a * [math]::PI / 180; $cs = [math]::Cos($rad); $sn = [math]::Sin($rad)
        $fl = $ht * (0.40 + 0.06 * [math]::Abs($cs))
        $ex = $kx + $fl * $cs; $ey = $ky + $fl * $sn + $fl * 0.38 * [math]::Abs($cs)
        $fx = $kx + $fl * 0.55 * $cs; $fy = $ky + $fl * 0.55 * $sn - $fl * 0.20
        [void]$list.Add((New-Ribbon $kx $ky $fx $fy $ex $ey 10 'leaf' ($ht * 0.05) 0))
    }
}
# Theme decor, all vector or tiled so text stays crisp. Purple: dark-violet palms (bottom right). Gold: tiled watermark.
# Santos: Los Santos downtown skyline silhouettes (#0D1311), big cluster bottom right, small one bottom left.
# Synth: retro outrun horizon grid along the bottom, Midnight: micro-dot grid, Red: carbon weave (each about 5% opacity).
# Slate: none. Each page draws its own slice (translated by its position), so a backdrop is one piece under every page.
$script:PalmKey = ''
$script:PalmPolys = $null
$script:SkyKey = ''
$script:SkyPolys = $null
$script:TileMid = $null
$script:TileRed = $null
# Skyline design grid: x 0..100, y 0..100 up from the ground (Maze Bank Tower with its crown, an Aon-style slanted tower,
# the 777 Tower with antenna, and lower blocks around them).
$script:SkyR = @(
    @(0,0, 0,28, 6,28, 6,34, 14,34, 14,0),
    @(12,0, 12,70, 16,76, 26,84, 26,0),
    @(28,0, 28,86, 31,86, 31,92, 33,92, 33,98, 34,98, 34,100, 36,100, 36,98, 37,98, 37,92, 39,92, 39,86, 42,86, 42,0),
    @(44,0, 44,60, 47,60, 47,66, 51,66, 51,72, 54,72, 54,0),
    @(52.5,72, 52.5,82, 53.5,82, 53.5,72),
    @(54,0, 54,40, 64,40, 64,46, 72,46, 72,0),
    @(70,0, 70,30, 82,30, 82,24, 100,24, 100,0),
    @(60,0, 60,54, 64,54, 64,0)
)
$script:SkyL = @(
    @(0,0, 0,45, 8,45, 8,52, 20,52, 20,0),
    @(18,0, 18,70, 22,70, 22,76, 30,76, 30,0),
    @(28,0, 28,38, 44,38, 44,0),
    @(40,0, 40,56, 44,56, 44,62, 54,62, 54,0),
    @(52,0, 52,30, 70,30, 70,0)
)
function Paint-Decor($g, $hostCtl, $pg) {
    $theme = $script:CurTheme
    if ($theme -eq 'Slate' -or -not $hostCtl) { return }
    $w = $hostCtl.ClientSize.Width; $h = $hostCtl.ClientSize.Height
    if ($w -le 0 -or $h -le 0) { return }
    # Fixed bottom anchor: the form height above the launch bar, so palms / skylines / grids / watermarks never move when
    # the help bar (descPanel) rises over the page.
    $bgBottom = $h
    if ($f -and $bar) { $bgBottom = [math]::Max($h, [int]($f.ClientSize.Height - $bar.Height - $hostCtl.Top)) }
    $h = $bgBottom
    $ox = 0; $oy = 0
    if ($pg) { $ox = $pg.Left; $oy = $pg.Top }
    $st = $g.Save()
    try {
        $g.TranslateTransform(-$ox, -$oy)
        if ($theme -eq 'Gold') {
            if ($script:GoldBrush) { $g.FillRectangle($script:GoldBrush, 0, 0, $w, $h) }
        } elseif ($theme -eq 'Purple') {
            $key = "$w,$h"
            if ($script:PalmKey -ne $key -or -not $script:PalmPolys) {
                $list = New-Object Collections.ArrayList
                $u0 = [math]::Min($h, $w * 0.62)
                Add-PalmPolys $list ($w - 0.075 * $w) ($h + 6) (0.42 * $u0) (-1)
                Add-PalmPolys $list ($w - 0.165 * $w) ($h + 6) (0.30 * $u0) 0.7
                Add-PalmPolys $list ($w - 0.235 * $w) ($h + 6) (0.20 * $u0) (-0.6)
                $script:PalmPolys = $list; $script:PalmKey = $key
            }
            $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
            $br = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(0x19, 0x0A, 0x2B))
            try { foreach ($poly in $script:PalmPolys) { $g.FillPolygon($br, $poly) } } finally { $br.Dispose() }
        } elseif ($theme -eq 'Santos') {
            $key = "$w,$h"
            if ($script:SkyKey -ne $key -or -not $script:SkyPolys) {
                $list = New-Object Collections.ArrayList
                $scR = [math]::Min(0.52 * $h, 0.34 * $w) / 100.0
                $scL = [math]::Min(0.30 * $h, 0.20 * $w) / 100.0
                foreach ($d in $script:SkyR) {
                    $pts = @()
                    for ($i = 0; $i -lt $d.Count; $i += 2) { $pts += [Drawing.PointF]::new([single]($w - (100 - $d[$i]) * $scR), [single]($h + 2 - $d[$i + 1] * $scR)) }
                    [void]$list.Add([Drawing.PointF[]]$pts)
                }
                foreach ($d in $script:SkyL) {
                    $pts = @()
                    for ($i = 0; $i -lt $d.Count; $i += 2) { $pts += [Drawing.PointF]::new([single]($d[$i] * $scL), [single]($h + 2 - $d[$i + 1] * $scL)) }
                    [void]$list.Add([Drawing.PointF[]]$pts)
                }
                $script:SkyPolys = $list; $script:SkyKey = $key
            }
            $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
            $br = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(0x0D, 0x13, 0x11))
            try { foreach ($poly in $script:SkyPolys) { $g.FillPolygon($br, $poly) } } finally { $br.Dispose() }
        } elseif ($theme -eq 'Synth') {
            $g.SmoothingMode = [Drawing.Drawing2D.SmoothingMode]::AntiAlias
            $pen = New-Object Drawing.Pen([Drawing.Color]::FromArgb(13, 236, 72, 153), 1)
            try {
                $hy = [single]($h * 0.70); $cx = [single]($w / 2.0); $sp = $w / 9.0
                $g.DrawLine($pen, [single]0, $hy, [single]$w, $hy)
                for ($k = 1; $k -le 8; $k++) {
                    $t = [math]::Pow($k / 8.0, 2)
                    $yy = [single]($hy + $t * ($h - $hy))
                    $g.DrawLine($pen, [single]0, $yy, [single]$w, $yy)
                }
                for ($i = -12; $i -le 12; $i++) { $g.DrawLine($pen, $cx, $hy, [single]($cx + $i * $sp), [single]$h) }
            } finally { $pen.Dispose() }
        } elseif ($theme -eq 'Midnight') {
            if (-not $script:TileMid) {
                $tb = New-Object Drawing.Bitmap(24, 24, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
                $tg = [Drawing.Graphics]::FromImage($tb)
                try { $tbr = New-Object Drawing.SolidBrush([Drawing.Color]::FromArgb(14, 56, 189, 248)); $tg.FillRectangle($tbr, 11, 11, 2, 2); $tbr.Dispose() } finally { $tg.Dispose() }
                $script:TileMid = New-Object Drawing.TextureBrush($tb, [Drawing.Drawing2D.WrapMode]::Tile)
            }
            $g.FillRectangle($script:TileMid, 0, 0, $w, $h)
        } elseif ($theme -eq 'Red') {
            if (-not $script:TileRed) {
                $tb = New-Object Drawing.Bitmap(8, 8, [Drawing.Imaging.PixelFormat]::Format32bppArgb)
                $tg = [Drawing.Graphics]::FromImage($tb)
                try {
                    $tp = New-Object Drawing.Pen([Drawing.Color]::FromArgb(13, 237, 28, 36), 1)
                    $tbr = New-Object Drawing.SolidBrush([Drawing.Color]::FromArgb(7, 237, 28, 36))
                    $tg.FillRectangle($tbr, 0, 0, 4, 4); $tg.FillRectangle($tbr, 4, 4, 4, 4)
                    $tg.DrawLine($tp, 0, 8, 8, 0); $tg.DrawLine($tp, -1, 1, 1, -1); $tg.DrawLine($tp, 7, 9, 9, 7)
                    $tp.Dispose(); $tbr.Dispose()
                } finally { $tg.Dispose() }
                $script:TileRed = New-Object Drawing.TextureBrush($tb, [Drawing.Drawing2D.WrapMode]::Tile)
            }
            $g.FillRectangle($script:TileRed, 0, 0, $w, $h)
        }
    } finally { $g.Restore($st) }
}
# Hooks every page: double buffering, re-aligning the value controls whenever the client size changes (a scrollbar
# appearing), and the theme backdrops (Santos wallpaper, Purple palms, Gold pattern). A scroll, mouse-wheel turn or resize
# repaints the page whole, so a backdrop never smears or tiles while the rows scroll over it.
# Pages never scroll sideways: only vertically (a horizontal bar appeared whenever rows were wider than the page minus its scrollbar).
function Set-NoHScroll($p) {
    try { $p.AutoScroll = $true; $p.HorizontalScroll.Maximum = 0; $p.HorizontalScroll.Visible = $false } catch { }
    $p.Add_ClientSizeChanged({ try { $this.HorizontalScroll.Maximum = 0; $this.HorizontalScroll.Visible = $false } catch { } })
}
function Add-PageHooks($pg) {
    Set-NoHScroll $pg
    [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance').SetValue($pg, $true, $null)
    $pg.Add_ClientSizeChanged({ Set-RightEdges })
    $pg.Add_Paint({ param($o, $ev) Paint-Decor $ev.Graphics $o.Parent $o })
    $pg.Add_Resize({ $this.Invalidate($true) })
    $pg.Add_Scroll({ $this.Invalidate($true) })
    $pg.Add_MouseWheel({ $this.Invalidate($true) })
}
# ---- UI scale (System > UI scale): one multiplier on top of the window-width scale ----
$script:rowScaleApplied = 1.0
$script:rsBase = @{}
$script:toolRows = New-Object Collections.ArrayList
$script:navTop = 146; $script:navH = 44
$script:sbMult = 0.0
function Get-UiMult {
    switch ([string]$s.UiScale) { '75%' { 0.75 } '85%' { 0.85 } '115%' { 1.15 } '125%' { 1.25 } '150%' { 1.5 } default { 1.0 } }
}
$script:uiMultApplied = Get-UiMult
$script:uiScaleTimer = $null
function Get-RsBase($rsCtl) {
    if (-not $script:rsBase.ContainsKey($rsCtl)) { $script:rsBase[$rsCtl] = @{ T = $rsCtl.Top; H = $rsCtl.Height; L = $rsCtl.Left; W = $rsCtl.Width } }
    $script:rsBase[$rsCtl]
}
# $what: any of T (top), H (height), L (left), W (width), each scaled from the control's own first-seen value.
function Set-RsCtl($rsCtl, $rs, $what) {
    $rsB = Get-RsBase $rsCtl
    if ($what.Contains('T')) { $rsCtl.Top = [int]($rsB.T * $rs) }
    if ($what.Contains('H')) { $rsCtl.Height = [int]($rsB.H * $rs) }
    if ($what.Contains('L')) { $rsCtl.Left = [int]($rsB.L * $rs) }
    if ($what.Contains('W')) { $rsCtl.Width = [int]($rsB.W * $rs) }
}
# Sidebar, search box, nav tabs, PLAY button, help panel heights and the minimum window size follow the multiplier.
function Set-SidebarScale($m, [switch]$Force) {
    if (-not $sidebar -or -not $navBtns -or $navBtns.Count -lt 6 -or -not $f) { return }
    if (-not $Force -and $script:sbMult -eq $m) { return }
    $script:sbMult = $m
    $sbW = [int](200 * $m)
    if ($sidebar.Width -ne $sbW) { $sidebar.Width = $sbW }
    $script:navTop = [int](146 * $m); $script:navH = [int](44 * $m)
    $nbF = New-Object Drawing.Font('Segoe UI', [single](10 * $m))
    $nbPad = [int](24 * $m)
    for ($i = 0; $i -lt $navBtns.Count; $i++) {
        $nb = $navBtns[$i]
        $nb.SetBounds(0, ($script:navTop + $script:navH * $i), $sbW, $script:navH)
        $nb.Font = $nbF
        $nb.Padding = New-Object Windows.Forms.Padding($nbPad, 0, 0, 0)
    }
    $accW = [int][math]::Max(3, [math]::Round(4 * $m))
    $accent.Size = New-Object Drawing.Size($accW, $script:navH)
    $ai = Get-CurPageIdx
    if ($ai -ge 0) { $accent.Top = $script:navTop + $script:navH * $ai }
    $gx = [int](18 * $m)
    $gsp.SetBounds($gx, [int](92 * $m), ($sbW - 2 * $gx), [int](28 * $m))
    $sf = New-Object Drawing.Font('Segoe UI', [single](9.5 * $m))
    $gtb.Font = $sf; $gph.Font = $sf; $gcl.Font = $sf
    $gtb.SetBounds([int](8 * $m), [int](5 * $m), ($gsp.Width - [int](38 * $m)), [int](20 * $m))
    $gph.SetBounds([int](8 * $m), [int](5 * $m), ($gsp.Width - [int](40 * $m)), [int](18 * $m))
    $gcl.SetBounds(($gsp.Width - [int](26 * $m)), [int](2 * $m), [int](24 * $m), [int](24 * $m))
    foreach ($sbC in @($sidebar.Controls)) {
        if ($sbC -isnot [Windows.Forms.Label]) { continue }
        if ($sbC.Text -eq '+') { continue }
        if ($sbC.Text -eq 'jaxe') {
            $sbC.Font = New-Object Drawing.Font('Segoe UI Semibold', [single](24 * $m))
            $bw0 = $sbC.GetPreferredSize([Drawing.Size]::Empty).Width
            $sbC.SetBounds([int](22 * $m), [int](16 * $m), [int]($bw0), [int](44 * $m))
            if ($plusLbl) {
                $plusLbl.Font = New-Object Drawing.Font('Segoe UI', [single](24 * $m), [Drawing.FontStyle]::Bold)
                $pw0 = $plusLbl.GetPreferredSize([Drawing.Size]::Empty).Width
                $plusLbl.SetBounds(($sbC.Right - 4), $sbC.Top, [int]($pw0), $sbC.Height)
            }
        } else {
            $sbC.SetBounds([int](25 * $m), [int](62 * $m), [int](160 * $m), [int](20 * $m))
            $sbC.Font = New-Object Drawing.Font('Segoe UI', [single](8.5 * $m))
        }
    }
    $plX = [int](20 * $m)
    $play.Left = $plX; $play.Width = $sbW - 2 * $plX
    if ($Gradient) { $play.Font = New-Object Drawing.Font('Segoe UI Black', [single](13.5 * $m)) }
    else { $play.Font = New-Object Drawing.Font('Segoe UI Semibold', [single](12.5 * $m)) }
    $launchLbl.Top = [int](12 * $m); $launchLbl.Height = [int](16 * $m); $launchLbl.Width = [int](200 * $m)
    $launchLbl.Font = New-Object Drawing.Font('Segoe UI Semibold', [single](8 * $m))
    $script:DescH = [int](116 * $m); $script:DescHMax = [int](96 * $m); $script:DescHCap = [int](248 * $m)
    $wa = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
    $extra = [math]::Max(0.0, $m - 1.0)
    $mw = [math]::Max(936, [math]::Min([int](936 + 200 * $extra), $wa.Width))
    $mh = [math]::Max(723, [math]::Min([int](723 * (1 + 0.5 * $extra)), $wa.Height))
    if ($f.MinimumSize.Width -ne $mw -or $f.MinimumSize.Height -ne $mh) { $f.MinimumSize = New-Object Drawing.Size($mw, $mh) }
}
# Row heights, page titles, cards and Tools rows (everything laid out from fixed pixel values) follow the multiplier.
function Set-RowScale($rs) {
    if ([math]::Abs($rs - $script:rowScaleApplied) -lt 0.001) { return }
    $script:rowScaleApplied = $rs
    $rsFt = New-Object Drawing.Font('Segoe UI Semibold', [single](18 * $rs))
    $rsFs = New-Object Drawing.Font('Segoe UI', [single](9.5 * $rs))
    $rsFh = New-Object Drawing.Font('Segoe UI Semibold', [single](11 * $rs))
    foreach ($rsPi in @($pageRows.Keys)) {
        $rsPg = $pages[$rsPi]
        foreach ($rsRec in $pageRows[$rsPi]) {
            if (-not $rsRec.PSObject.Properties['BaseY0']) {
                Add-Member -InputObject $rsRec -NotePropertyName BaseY0 -NotePropertyValue ([int]$rsRec.Y0)
                Add-Member -InputObject $rsRec -NotePropertyName BaseOffs -NotePropertyValue ([int[]]@($rsRec.Offs))
            }
            $rsRec.Y0 = [int]($rsRec.BaseY0 * $rs)
            for ($rsI = 0; $rsI -lt $rsRec.Ctrls.Count; $rsI++) {
                $rsRec.Offs[$rsI] = [int]($rsRec.BaseOffs[$rsI] * $rs)
                $rsC = $rsRec.Ctrls[$rsI]
                if ($rsC.Parent -eq $rsPg) { $rsC.Top = $rsRec.Y0 + $rsRec.Offs[$rsI] }
                if ($rsC -is [Windows.Forms.Label]) { $rsC.Height = [int](24 * $rs) }
            }
        }
    }
    foreach ($rsPg in (@($pages) + @($pgSearch))) {
        if ($rsPg.Controls.Count -lt 2) { continue }
        $rsT = $rsPg.Controls[0]; $rsS = $rsPg.Controls[1]
        Set-RsCtl $rsT $rs 'TH'; $rsT.Font = $rsFt
        Set-RsCtl $rsS $rs 'TH'; $rsS.Font = $rsFs
    }
    Set-RsCtl $searchNone $rs 'T'; $searchNone.Font = $rsFs
    Set-RsCtl $hwCard $rs 'TH'
    $rsK = 0
    foreach ($rsC in @($hwCard.Controls)) { Set-RsCtl $rsC $rs 'TH'; $rsC.Font = $(if ($rsK -eq 0) { $rsFh } else { $rsFs }); $rsK++ }
    Set-RsCtl $fCard $rs 'TH'
    Set-RsCtl $lblGameFolder $rs 'TH'; $lblGameFolder.Font = $rsFh
    Set-RsCtl $gt $rs 'T'; $gt.Font = $rsFs
    Set-RsCtl $gb $rs 'THW'; $gb.Font = $rsFs
    Set-RsCtl $folderStatus $rs 'TH'; $folderStatus.Font = $rsFs
    Set-RsCtl $lblProfile $rs 'TH'; $lblProfile.Font = $rsFh
    Set-RsCtl $profNote $rs 'H'; $profNote.Font = $rsFs
    Set-RsCtl $tuneLbl $rs 'H'; $tuneLbl.Font = $rsFs
    foreach ($rsC in @($autoBtn, $tuneBtn)) { Set-RsCtl $rsC $rs 'H'; $rsC.Font = $rsFs }
    $tuneBox.Font = $rsFs
    foreach ($rsC in @($slotBtns)) { Set-RsCtl $rsC $rs 'H'; $rsC.Font = $rsFs }
    Set-RsCtl $logBar $rs 'THW'
    $rsK = 0
    foreach ($rsC in @($logToggle)) { $rsC.SetBounds([int](160 * $rsK * $rs), 0, [int](160 * $rs), [int](30 * $rs)); $rsC.Font = $rsFs; $rsK++ }
    Set-RsCtl $logCard $rs 'T'
    foreach ($rsTr in $script:toolRows) {
        $rsY = [int]$rsTr[3]
        $rsTr[0].SetBounds(32, [int](($rsY + 8) * $rs), [int](176 * $rs), [int](44 * $rs)); $rsTr[0].Font = $rsFs
        $rsTr[1].Top = [int](($rsY + 4) * $rs); $rsTr[1].Height = [int](64 * $rs); $rsTr[1].Left = 32 + [int](176 * $rs) + 16; $rsTr[1].Font = $rsFs
        $rsTr[2].Top = [int](($rsY + 73) * $rs)
    }
    Set-RsCtl $toSpacer $rs 'T'; Set-RsCtl $sySpacer $rs 'T'
}
# A pick in System > UI scale re-lays the launcher out (deferred a moment so the open drop-down is not re-laid mid-click).
function Sync-UiScale {
    if (-not $f) { return }
    if ([math]::Abs((Get-UiMult) - $script:uiMultApplied) -lt 0.001) { return }
    if (-not $script:uiScaleTimer) {
        $script:uiScaleTimer = New-Object Windows.Forms.Timer -Property @{ Interval = 60 }
        $script:uiScaleTimer.Add_Tick({
            $script:uiScaleTimer.Stop()
            $script:uiMultApplied = Get-UiMult
            $script:lastPageW = -999
            Apply-ScaledLayout
            Set-RightEdges
            Show-Tier
            $f.Invalidate($true)
        })
    }
    $script:uiScaleTimer.Stop(); $script:uiScaleTimer.Start()
}
function Update-UiFonts($scale, $pageW = 720) {
    $uiMult = Get-UiMult
    $scale = $scale * $uiMult
    if ([math]::Abs($scale - $script:uiScale) -lt 0.03 -and [math]::Abs($pageW - $script:lastPageW) -lt 4 -and [math]::Abs($uiMult - $script:rowScaleApplied) -lt 0.001) { Set-RightEdges; return }
    Set-RowScale $uiMult
    $script:uiScale = $scale
    $script:lastPageW = $pageW
    $script:fBase = New-Object Drawing.Font('Segoe UI', [single](10 * $scale))
    $script:fSm   = New-Object Drawing.Font('Segoe UI', [single](9.5 * $scale))
    $script:fH1   = New-Object Drawing.Font('Segoe UI Semibold', [single](18 * $scale))
    $script:fH2   = New-Object Drawing.Font('Segoe UI Semibold', [single](11 * $scale))

    $t = [math]::Max(0.0, [math]::Min(1.0, ($pageW - 720.0) / 280.0))
    $rightEdge = $pageW - 32
    $innerW = $pageW - 64
    # Labels and controls always fit inside the page (scrollbar and a small gap included): nothing overflows the right edge.
    $labelW = [int](210 * $scale)
    $ctrlW = [int]((420 + (120 * $t)) * $uiMult)
    $availW = $innerW - 17 - 8
    if ($ctrlW + $labelW -gt $availW) { $ctrlW = [math]::Max(170, $availW - $labelW) }
    if ($ctrlW + $labelW -gt $availW) { $labelW = [math]::Max(90, $availW - $ctrlW) }
    $script:ctrlW = $ctrlW
    $script:sliderTrackL = [int](80 * $uiMult); $script:sliderValW = [int](72 * $uiMult)

    # One right edge: every drop-down, slider and text box gets the same width ($ctrlW) and every control (pills too)
    # ends on the Reset tab button's right edge (the page's visible width minus 32; Get-RightEdge).
    foreach ($c in (@($boxes.Values) + @($xt))) {
        if (-not $c -or -not $c.Parent) { continue }
        if ($c -is [Windows.Forms.ComboBox] -or $c -is [Windows.Forms.TextBox] -or $c.Name -eq 'jaxeSlider') { $c.Width = $ctrlW }
        $c.Left = (Get-RightEdge $c) - $c.Width   # own Width, never $ctrlW: 2-button pills end flush too
    }

    foreach ($l in $rowLabels.Values) {
        $l.Font = $script:fBase
        $l.Width = $labelW
    }
    foreach ($c in $boxes.Values) {
        $c.Font = $script:fSm
        if ($c.Name -eq 'jaxeSlider') {
            foreach ($b in $c.Controls) { $b.Font = $script:fSm }
            $c.Invalidate()
        } elseif ($c -is [Windows.Forms.ComboBox]) {
            $c.ItemHeight = [int](24 * $scale)
        } else {
            foreach ($b in $c.Controls) { $b.Font = $script:fSm }
        }
    }
    if ($xt) { $xt.Font = $script:fSm }

    if ($pages -and $pages.Count -ge 6) {
        # Play page: every row follows the page's real client width (a vertical scrollbar takes 17 px of it), margins 32 px.
        $pInner = $innerW
        if ($pPl -and $pPl.ClientSize.Width -gt 300) { $pInner = [math]::Min($innerW, $pPl.ClientSize.Width - 64) }
        if ($hwCard) {
            $hwCard.Width = $pInner
            foreach ($sub in $hwCard.Controls) { if ($sub -is [Windows.Forms.Label]) { $sub.Width = $pInner - 32 } }
        }
        if ($fCard -and $gt -and $gb) {
            $fCard.Width = $pInner
            $gb.Left = $pInner - $gb.Width - 16
            $gt.Width = $gb.Left - $gt.Left - 12
            if ($folderStatus) { $folderStatus.Width = $pInner - 32 }
        }
        $gap = 16
        $colW = [int](($pInner - $gap) / 2)
        $colR = 32 + $colW + $gap
        # Profile cards, a 2+1 grid: High End and Low End side by side (112 px, 12 px gap), the Ultra banner full width
        # below them (76 px, 8 px gap); both scale with the font scale. The rows below follow the banner's bottom edge.
        $cardBottom = $null
        if ($profBtns -and $profBtns.Count -ge 3) {
            $cardH = [int](112 * $scale); $ultraH = [int](94 * $scale)
            $pgap = 12; $rgap = 8
            $pcw = [int](($pInner - $pgap) / 2)
            $rowTop = if ($lblProfile) { $lblProfile.Bottom + 4 } else { $profBtns[0].Top }
            $profBtns[0].SetBounds(32, $rowTop, $pcw, $cardH)
            $profBtns[1].SetBounds((32 + $pcw + $pgap), $rowTop, ((32 + $pInner) - (32 + $pcw + $pgap)), $cardH)
            $profBtns[2].SetBounds(32, ($rowTop + $cardH + $rgap), $pInner, $ultraH)
            foreach ($pb in $profBtns) { $pb.Invalidate() }
            $cardBottom = $profBtns[2].Bottom
        }
        if ($profNote) { $profNote.Width = $pInner; if ($cardBottom) { $profNote.Top = $cardBottom + [int](96 * $uiMult) } }
        if ($autoBtn) { $autoBtn.Width = $colW; if ($cardBottom) { $autoBtn.Top = $cardBottom + [int](124 * $uiMult) } }
        if ($tuneBox -and $tuneBtn) {
            $tuneBox.Left = $colR
            $tuneBtn.Left = $tuneBox.Left + $tuneBox.Width + 8
            $tuneBtn.Width = (32 + $pInner) - $tuneBtn.Left
            if ($cardBottom) { $tuneBtn.Top = $cardBottom + [int](124 * $uiMult); $tuneBox.Top = $cardBottom + [int](130 * $uiMult) }
        }
        if ($tuneLbl) { $tuneLbl.Left = $colR; $tuneLbl.Width = $colW; if ($cardBottom) { $tuneLbl.Top = $cardBottom + [int](164 * $uiMult) } }
        if ($plSpacer -and $tuneLbl) { $plSpacer.Top = $tuneLbl.Bottom + [int](28 * $uiMult) }

        if ($resetBtns) { foreach ($rb in $resetBtns) { $rb.Font = $script:fSm; $rb.SetBounds($rb.Left, [int](22 * $uiMult), [int](96 * $uiMult), [int](26 * $uiMult)) } }
        if ($ctlBtn) { $ctlBtn.Font = $script:fSm; $ctlBtn.SetBounds($ctlBtn.Left, [int](21 * $uiMult), [int](96 * $uiMult), [int](28 * $uiMult)) }
        if ($swBtn) { $swBtn.Font = $script:fSm; $swBtn.SetBounds($swBtn.Left, [int](21 * $uiMult), [int](108 * $uiMult), [int](28 * $uiMult)) }
        # Profile slot buttons: two rows of four evenly scaled buttons (Slot 1/2, then Slot 3/4) across the page width.
        if ($slotBtns) {
            $sgap = 8; $sbw = [int](($pInner - (3 * $sgap)) / 4)
            for ($k = 0; $k -lt $slotBtns.Count; $k++) {
                $slotBtns[$k].Font = $script:fSm; $slotBtns[$k].TextAlign = 'MiddleCenter'; $slotBtns[$k].Padding = New-Object Windows.Forms.Padding(0)
                $slotBtns[$k].Left = 32 + (($k % 4) * ($sbw + $sgap)); $slotBtns[$k].Width = $sbw
                if ($cardBottom) { $slotBtns[$k].Top = $cardBottom + [int](10 * $uiMult) + ([math]::Floor($k / 4) * [int](44 * $uiMult)) }
            }
        }
        # Quick-open buttons on the Game folder card (right of the title, above Browse...).
        if ($openGame -and $openSaves) {
            foreach ($ob in $openGame, $openSaves) { $ob.Font = $script:fSm; $ob.Height = [math]::Min(30, [int](26 * $scale)); $ob.Top = 7 }
            $openSaves.Width = [int](142 * $scale); $openSaves.Left = $pInner - 16 - $openSaves.Width
            $openGame.Width = [int](140 * $scale); $openGame.Left = $openSaves.Left - 8 - $openGame.Width
        }

        # Tools page: description labels and divider lines stretch to the right margin.
        foreach ($c in $pages[4].Controls) {
            if ($c -is [Windows.Forms.Label] -and $c.Left -ge [int](190 * [math]::Min(1.0, $uiMult))) { $c.Width = [math]::Max(200, $rightEdge - $c.Left) }
            elseif ($c -is [Windows.Forms.Panel] -and $c.Height -le 2 -and $c.Left -eq 32) { $c.Width = $innerW }
        }
        foreach ($idx in 1, 2, 3) {
            foreach ($c in $pages[$idx].Controls) {
                if ($c -is [Windows.Forms.Panel] -and $c.Height -le 2 -and $c.Left -eq 32) { $c.Width = $innerW }
            }
        }
        foreach ($c in $pgSearch.Controls) {
            if ($c -is [Windows.Forms.Panel] -and $c.Height -le 2 -and $c.Left -eq 32) { $c.Width = $innerW }
        }
        if ($logCard -and $logText) {
            $logCard.Width = $innerW
            $logCard.Height = [math]::Max(320, $pagesHost.ClientSize.Height - 160)
            $logText.Width = $innerW - 36
            $logText.Height = $logCard.Height - 32
            $logText.Font = $script:fBase
        }
    }

    $descTitle.Font = $script:fH2
    $descText.Font  = $script:fSm
    if ($null -ne $script:descPageX) { Set-DescBounds $script:descPageX $pageW }
    $tierl.Font     = $script:fSm
    Set-RightEdges
}

# ---- help texts (shown in the help panel while the mouse is over a setting) ----
$help = @{
    Console        = "What the game thinks it runs on. Series X: full detail (12 GB+ cards, 24 GB+ RAM). Series S: less memory and GPU time (8 GB+ cards, 16 GB+ RAM). Ultra (Maxed PC): Series X maxed out (16 GB+ VRAM, 32 GB+ RAM). Ray tracing stays on with all: the game needs it for its lighting.`nProfile: X with High end or Ultra, S with Low end. Takes effect at the next start."
    Resolution     = "The size the game renders its picture and HUD at.`nGame: its own (4K on Series X). Lower sizes are faster. Monitor: this monitor's size (1440p on a 1440p monitor, at most 4K). Profile: Monitor with High end, 1080p with Low end."
    Upscaler       = "What scales the rendered picture up to the output.`nGame: the game's own built-in FSR. FSR: AMD FSR 4 (ML) on RX 9000 series, or FSR 3.1 on RX 6000/7000, NVIDIA, and Intel cards. XeSS: Intel XeSS (sharpest on Intel Arc, runs on any card). Off: native output with no upscaling.`nFrame generation requires FSR or XeSS."
    UpscaleQuality = "Internal render resolution scale before FSR or XeSS upscaling:`n- Native (1.0x): Full output resolution (anti-aliasing only $([char]0x2014) sharpest image, highest GPU cost)`n- Ultra Quality (0.77x / 1.3x scale): Near-native clarity with a modest FPS boost`n- Quality (0.67x / 1.5x scale): 2/3 per axis (1440p -> 960p, 4K -> 1440p) $([char]0x2014) best balance`n- Balanced (0.58x / 1.72x scale): Good middle ground for demanding scenes`n- Performance (0.50x / 2.0x scale): Half resolution per axis (1080p -> 540p, 4K -> 1080p)`n- Ultra Performance (0.33x / 3.0x scale): One-third per axis $([char]0x2014) maximum FPS, softest image`nOnly active when Upscaler is set to FSR or XeSS. Profile default: Native at 1080p, Quality above 1080p on High end; Performance on Low end."
    FsrVersion     = "Selects the AMD FidelityFX Super Resolution version used by FSR upscaling and FSR 2x frame generation.`nAuto: Uses FSR 4 on RX 9000 GPUs and FSR 3.1 on all other GPUs. Picking 3.1 on an RX 9000 forces the lighter analytical shader path if you want higher FPS over ML reconstruction."
    FrameRate      = "The frame-rate cap. The game runs at normal speed at any frame rate (its timers follow real time).`n60: default. Uncapped: as fast as the PC can. 30 game, 60 shown: the game at 30 and FSR frame generation to 60 (smoother on weak PCs).`nProfile: 60."
    FrameGen       = "Extra generated frames between the game's own: smoother motion, not faster game speed or input. Use only from about 40 real fps up; below that it smears.`nFSR 2x / XeSS 2x: any card. XeSS 3x / 4x: Intel Arc only (other cards get 2x). XeSS 3x / 4x (OptiScaler): any card via OptiFG -> XeFG with XeLL low latency (Insert opens menu). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, downloaded on demand, any card.`nTurns FSR on if the upscaler is Game. Turns Anti-Lag 2 off."
    AntiLag        = "AMD Radeon Anti-Lag 2: less delay between your input and the picture.`nAMD cards with a 2024 or newer driver only (RX 6000 and up). Works with Frame generation Off or FSR 2x (for a steady 60 shown: frame rate '30 game, 60 shown' with Frame generation FSR 2x); not with XeSS, ANR or OptiScaler frame generation."
    CrashFix       = "Fix for AMD cards that crash with 'device removed' a few seconds into the world (RX 6000 mostly; also helped an RX 9000 at the gun shop).`nAuto: on for RX 6000. On: every AMD card: pick it if the game crashes at the gun shop, diving or the shooting range (it can make shadows flicker on RX 9000). The first start after a change rebuilds shaders. Off: only if it causes problems. No effect on NVIDIA or Intel."
    CompileThreads = "How many CPU threads build the shaders (at the first start and while playing). Auto: 3/4 of the CPU (half on small CPUs with Low end). Max: all of it (fastest first start). Fewer: half. Few: a quarter.`nFor a crash while the shaders are built (amdxc64 in the log): try Fewer."
    WaveWidth      = "Advanced. How many lanes each shader wave uses on your card (Radeon runs 32 or 64, NVIDIA and Intel only 32).`nAuto: the widest your card runs (64 on Radeon), what every build has used so far. 32: shaders translated for 32-lane waves; on some Radeon cards and drivers this changes speed or fixes shader glitches (flicker, blocky reflections), on others it is slower.`nWARNING: changing this rebuilds every shader once (the first start after it takes as long as a fresh install), and again when you change it back. Leave it on Auto unless you are testing a shader problem."
    Multiplayer    = "sixm online multiplayer (third-party, GPL-3.0; downloaded once). On: in free roam its server browser opens by itself, or press F7 (controller: RB + d-pad up). Up/Down choose, Enter joins, R refreshes. F8 opens its console (it also toggles the car camera's auto-center). Story missions are off while it is on (console: story on). The mod menu (VISE) is not loaded while it is on (the two together crash at start).`nTools > Update Multiplayer gets its newest version. Needs System > Mods On. Off: not loaded."
    DepthOfField   = "The game's depth of field (the background or foreground blurred around what is in focus, in aiming, cutscenes and the phone camera). Off by default: everything sharp. Changing it rebuilds a few shaders once (seconds)."
    Window         = "Borderless: fills the screen without changing the display mode (best with Alt+Tab). Fullscreen: takes the display. Windowed: a normal window.`nBorderless (No Signal fix): only for 240Hz+ monitors that go black ('No Signal') in the game: keeps Windows composing the picture (a little less smooth)."
    Controls       = "Auto: mouse and keyboard with 1:1 aim until a controller is used. Mouse and keyboard: always. Controller only: mouse and keyboard off.`nF10 > Controls rebinds keys in the game."
    Overlay        = "Shows the F9 performance overlay from the start (frame rate, upscaler, frame generation, RT, Anti-Lag, memory). F9 toggles it in the game either way."
    Compile        = "A shader met for the first time while playing.`nSmooth (default): no waits; things can pop in late, a rare one-time effect (face, hair) may look wrong until redone.`nComplete: the game waits for it: nothing missing, but it stutters until every shader is compiled (Tools > Compile Shaders first)."
    Theme          = "The colours of this launcher and of the game's F10 menu and F9 panel.`nPurple: neon night with palm silhouettes. Red: black and red with a faint carbon weave. Midnight: slate navy and electric cyan with a micro-dot grid. Santos: graphite and emerald green with Los Santos skyline silhouettes at the sides. Gold: obsidian and luxury gold with a faint gold pattern. Synth: midnight plum and neon rose with retro grid lines. Slate: clean neutral studio grey with cool silver accents, no pattern. Red, Santos and Gold give the game's menus the dark look (JAXE_THEME red); the others keep the game's own colours. The launcher changes colour at once, without restarting."
    AutoHideHelp   = "Off (default): keeps the bottom help bar visible on settings tabs. On: hides the bottom help bar until your mouse hovers directly over a setting option."
    ShowUltraPill  = "Off (default): keeps Graphics > Console profile to Profile, Series X, and Series S. On: adds a purely visual ★ Ultra PC pill to Console profile (runs the game's native Series X mode under the hood)."
    Language       = "The language of the launcher's own text: tabs, titles, labels, help and buttons. It changes at once, without restarting. Texts that have no translation yet stay in English."
    UiScale        = "Scales the entire launcher UI (fonts, row heights, sidebar, cards, and buttons) for 1080p, 1440p, or 4K displays. Auto scales smoothly with window width."
    ModMenu        = "VISE mod menu and script extender (third-party, MIT; downloaded once). F5 opens it. Includes 3 bundled Luau mods in bin\scripts (Autosave every 5 min, EarnedIt achievements, Nap Mod on benches/chairs; Tools > Open VISE Scripts Folder). Offline single player only.`nOff: not loaded at all."
    Kerosene       = "Kerosene mod menu (third-party, MIT; downloaded once). F12 opens it; on a pad it is navigated once open (no pad combo opens it). Its quick actions have no key unless you pick one in its own settings. Needs System > Mods On; stays off while Multiplayer is on."
    Ultrawide      = "Renders at an ultrawide size with the right field of view and HUD (a free community mod, downloaded once from its author).`nAuto: this monitor's own size (only if wider than 16:9). Off: 16:9 with black bars at the sides. Heavier than 16:9: pair with FSR or XeSS.`nCan break the pause map; turn Off if something looks wrong."
    D_texture_detail = "Texture sharpness. Lower saves video memory (8 GB cards: 1 level down)."
    D_texture_streaming_quality = "How fast and how much the game streams textures in. Higher needs more video memory and disk speed."
    D_lod_scale = "How far away buildings and objects keep full detail. Lower is faster (0.5 = +2 to 3 fps)."
    D_grass_lod = "How far grass and plants are drawn. Lower is faster."
    D_small_cull_threshold = "Small far objects skipped sooner with higher numbers (faster, more pop-in). 0: all drawn."
    D_directional_shadow_quality = "Sun shadow detail. Big GPU cost at ultra."
    D_reflection_quality = "Reflection detail (water, glass, cars)."
    D_global_illumination_quality = "Bounce lighting quality. Low is faster but flickers; medium (Low end's own) does not. Ultra is not offered: it speckles reflections with coloured dots."
    D_volumetrics_quality = "Fog, clouds and light shafts. A big GPU cost at high and ultra."
    D_particle_quality = "Smoke, sparks and explosions."
    D_hair_gpu_memory_budget = "Hair detail and its video memory."
    D_rt_directional_shadows = "Ray-traced sun shadows (Series X only)."
    D_rt_dynamic_shadows = "Ray-traced shadows of moving things (Series X only). Off is faster."
    D_motion_blur = "The game's motion blur. Off by default on every PC (Profile = off); on brings it back."
    Vignette = "The darkened screen edges. Off by default on every PC; On brings the game's own back."
    D_upscaler_sharpening = "Sharpening after FSR or XeSS. Drag the slider in 10% steps: 0% is off, 100% the strongest. Profile: the profile's own."
    RayTracing     = "The game's ray-traced lighting, reflections and shadows. Not a launcher choice: with it off the lighting turns black.`nOn: the game's own. Off: runs the Series S profile, the game's own mode without ray tracing (fastest, a little less detail).`nProfile: On with High end (Series X), Off with Low end (Series S)."
    CrashData      = "Only when the game crashes ('device removed'): the driver keeps what the card was doing, so the log names the shader that crashed. A little slower. Turn it on, play until it crashes, then Tools > Save Logs and send the zip."
    Hdr            = "HDR10 picture on an HDR monitor. Turn HDR on in Windows first (Settings > System > Display > Use HDR); without it the picture stays SDR.`nMenus and HUD sit at 200 nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). Frame generation works with it."
    FirstPerson    = "Start in first-person view (the camera at the character's eyes). V (camera: near, far, first person) or the F10 menu switches it in the game."
    Prompts        = "Which button icons the game shows. Auto: PlayStation symbols with a DualSense/DualShock connected, key caps with Mouse and keyboard, else Xbox. Takes effect at the next start."
    Intro          = "Skip: straight into the game, past the startup videos. Play: shows them."
    Ultimate       = "On: the game gets the Ultimate edition's content (the Ultimate upgrade and its add-on pack; saves made with them need them). Off: the standard edition only."
    StreamBudget   = "How much of the card's memory the game streams textures and buildings into. Auto: on 10 GB+ cards, the game's own pool (6236 MB Series X, 3977 MB Series S); on cards under 10 GB (e.g. 8 GB), keeps a fixed pool (2000 MB Series S / Low end, or up to a third of the card in Series X). Pick a 100 MB step (1600-6000 MB) to tune by hand. Blurry or late ground/walls: pick bigger. Frame rate halving after minutes: pick smaller."
    Mods           = "On: every .dll and .asi mod in the mods folder (Tools > Open Mods Folder) loads when the game starts, so mods can be shared without a build of their own. Off: none load (to test whether a mod causes a problem)."
    D_exposure     = "Brightness of the finished picture in steps (EV): below 0 darker, above 0 brighter. Drag the slider in 0.25 EV steps (-1.00 to +1.00). Profile: the profile's own. Also live in the game (F10 > Picture)."
    Extra          = "For testing: KEY=value pairs separated by ';' (only JAXE_ names), applied last over everything above. Leave empty unless told what to put here. Typing a JAXE_ name suggests switches; the Switches button lists them all."
}

# ---- state ----
# Help texts: the English ones live in $i18n; this copy is the live one (Apply-Language refreshes it).
foreach ($hk in @($help.Keys)) { $i18n['English']["help.$hk"] = [string]$help[$hk] }
foreach ($hk in @($help.Keys)) { $help[$hk] = T "help.$hk" }
$boxes = @{}; $choices = @{}; $labels = @{}; $rowLabels = @{}; $keyPage = @{}
# Row registry for the live search (page index -> rows in their original order) and the search boxes.
$pageRows = @{}; $rowRec = @{}; $noMatch = @{}
$searchBoxes = New-Object Collections.ArrayList
$pages = New-Object Collections.ArrayList
$navBtns = New-Object Collections.ArrayList
$script:ready = $false
$script:ultraPillApplied = $null
function Sync-UltraPill {
    if (-not $boxes -or -not $boxes.ContainsKey('Console') -or -not $boxes.ContainsKey('ShowUltraPill')) { return }
    $want = ([string](Get-Val $boxes['ShowUltraPill']) -eq 'On')
    if ($script:ultraPillApplied -eq $want) { return }
    $script:ultraPillApplied = $want
    $c = $boxes['Console']
    $starU = [string][char]0x2605 + ' Ultra PC'
    $cur = Remove-Star (Get-Val $c)
    if (-not $want -and $cur -eq 'Ultra PC') { $cur = 'Profile'; $s.Console = 'Profile' }
    $items = if ($want) { @('Profile', $starU, 'Series X', 'Series S') } else { @('Profile', 'Series X', 'Series S') }
    $choices['Console'] = $items
    $c.SuspendLayout()
    try {
        $c.Controls.Clear()
        $w = [math]::Min(420, 105 * $items.Count); $bw = [int]($w / $items.Count)
        $c.Size = New-Object Drawing.Size($w, $c.Height)
        $i = 0
        foreach ($it in $items) {
            $b = New-Object Windows.Forms.Button -Property @{ Text = $it; Tag = $it; Location = (New-Object Drawing.Point(($i * $bw), 0)); Size = (New-Object Drawing.Size($bw, $c.Height)); FlatStyle = 'Flat'; ForeColor = $Muted; BackColor = $Panel; Font = $script:fSm; Cursor = [Windows.Forms.Cursors]::Hand }
            $b.FlatAppearance.BorderSize = 0
            $b.Add_Click({ Set-Seg $this.Parent $this.Tag; Show-Tier })
            Hook-Help $b 'Console'
            $c.Controls.Add($b); $i++
        }
    } finally { $c.ResumeLayout($true) }
    $s.Console = $cur
    Set-Val 'Console'
    Set-ControlEdge $c
}
function Show-Tier { }

# ---- small builders ----
function New-Lbl($caption, $x, $y, $w, $h, $color = $Text, $font = $null) {
    $l = New-Object Windows.Forms.Label -Property @{ Text = $caption; Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size($w, $h)); ForeColor = $color; BackColor = [Drawing.Color]::Transparent; UseMnemonic = $false }
    if ($font) { $l.Font = $font }
    $l
}
$script:descExtra = 0
# The help panel has a FIXED height ($script:DescH, $script:DescHMax when maximized; set in Apply-ScaledLayout): resizing
# a Dock = 'Bottom' panel on every hover made WinForms lay out the whole active page again (the twitch on tall tooltips).
$script:DescH = 116; $script:DescHMax = 96; $script:DescHCap = 248; $script:descGrowing = $false
# Title and text follow the centred page: Left = page x + 32, Width = page width - 64 (the page cards' own margins).
function Set-DescBounds($x, $w) {
    if (-not $descTitle -or -not $descText) { return }
    $script:descPageX = $x; $script:descPageW = $w
    foreach ($dc in $descTitle, $descText) { $dc.Anchor = [Windows.Forms.AnchorStyles]'Top, Left' }
    $descTitle.Left = $x + 32; $descText.Left = $x + 32
    $descTitle.Width = [math]::Max(200, $w - 64); $descText.Width = [math]::Max(200, $w - 64)
}
function Fit-DescPanel {
    try {
        if ($null -ne $script:descPageX) { Set-DescBounds $script:descPageX $script:descPageW }
        else { $descTitle.Width = [math]::Max(200, $descPanel.ClientSize.Width - 64); $descText.Width = $descTitle.Width }
        $descText.Height = [math]::Max(20, [int]($descPanel.Height - $descText.Top - 2))
    } catch { }
}
# Dynamic help-panel height: measures the tooltip text and grows the panel (up to $script:DescHCap) so a tall tooltip is
# never cut off, then shrinks back to the base height (116 px, 96 px maximized). One layout pass, flagged so the host's
# Resize handler does not re-lay-out the pages (they stay put; the panel rises over them).
function Set-DescHeight {
    if (-not $descPanel -or -not $descText) { return }
    try {
        $base = if ($f -and $f.WindowState -eq 'Maximized') { $script:DescHMax } else { $script:DescH }
        $tw = [math]::Max(200, [int]$descText.Width)
        $need = $base
        if ($descText.Text) {
            $sz = [Windows.Forms.TextRenderer]::MeasureText($descText.Text, $descText.Font, (New-Object Drawing.Size($tw, 4000)), [Windows.Forms.TextFormatFlags]'WordBreak')
            $need = [int]($descText.Top + $sz.Height + 8 + 16)
        }
        $dh = [math]::Max($base, [math]::Min([int]$script:DescHCap, $need))
        if ($descPanel.Height -ne $dh) {
            $script:descGrowing = $true
            if ($f) { $f.SuspendLayout() }
            try {
                $descPanel.Height = $dh
                $descText.Height = [math]::Max(20, [int]($dh - $descText.Top - 2))
            } finally {
                if ($f) { $f.ResumeLayout($false); $f.PerformLayout() }
                $script:descGrowing = $false
            }
        } else {
            $descText.Height = [math]::Max(20, [int]($dh - $descText.Top - 2))
        }
    } catch { $script:descGrowing = $false }
}
# ---- Auto-hide help bar (System > Auto-hide help bar; Off keeps the bar on the settings tabs as always) ----
# On: the bar is hidden until the mouse is over a setting row. While it is shown, an 80 ms timer checks the cursor against
# the bounding rectangle of the active tab's setting rows (label left edge to the right edge, first row top to last row
# bottom): inside it (separator lines between rows included) or with a drop-down open the bar stays; the moment the
# cursor is outside it, in the empty margins or the sidebar, the bar hides.
$script:helpHideTimer = New-Object Windows.Forms.Timer
$script:helpHideTimer.Interval = 80
function Test-AutoHideHelp {
    try { return ($boxes.ContainsKey('AutoHideHelp') -and [string](Get-Val $boxes['AutoHideHelp']) -eq 'On') } catch { return $false }
}
function Get-CurPageIdx {
    for ($j = 0; $j -lt $pages.Count; $j++) { if ($pages[$j].Visible) { return $j } }
    -1
}
function Set-DescPanelVisible($v) {
    if ($descPanel.Visible -eq $v) { return }
    $script:descGrowing = $true   # the host's Resize handler must not re-lay-out the pages for this
    try { $descPanel.Visible = $v } finally { $script:descGrowing = $false }
    if ($v) { if (Test-AutoHideHelp) { $script:helpHideTimer.Start() } } else { $script:helpHideTimer.Stop() }
}
function Hide-DescNow { $script:helpHideTimer.Stop(); Set-DescPanelVisible $false }
# True while the cursor is inside the setting-row block of the active tab (or a drop-down is open).
function Test-CursorInRowBlock {
    foreach ($dc in @($boxes.Values)) { if ($dc -is [Windows.Forms.ComboBox] -and $dc.DroppedDown) { return $true } }
    $pgi = Get-CurPageIdx
    $pgA = if ($script:searchActive) { $pgSearch } elseif ($pgi -in 1, 2, 3) { $pages[$pgi] } else { $null }
    if (-not $pgA) { return $false }
    $pt = $pgA.PointToClient([Windows.Forms.Cursor]::Position)
    $bl = [int]::MaxValue; $bt = [int]::MaxValue; $bb = [int]::MinValue; $br = 0
    foreach ($rl in @($rowLabels.Values)) {
        if (-not $rl -or $rl.Parent -ne $pgA -or -not $rl.Visible) { continue }
        $bl = [math]::Min($bl, $rl.Left); $bt = [math]::Min($bt, ($rl.Top - 9)); $bb = [math]::Max($bb, ($rl.Top + 35))
        $br = [math]::Max($br, (Get-RightEdge $rl))
    }
    if ($bl -eq [int]::MaxValue) { return $false }
    ($pt.X -ge $bl -and $pt.X -le $br -and $pt.Y -ge $bt -and $pt.Y -le $bb)
}
function Start-HelpHide {
    if ($descPanel.Visible -and (Test-AutoHideHelp) -and -not $script:helpHideTimer.Enabled) { $script:helpHideTimer.Start() }
}
$script:helpHideTimer.Add_Tick({
    if (-not $descPanel.Visible -or -not (Test-AutoHideHelp)) { $script:helpHideTimer.Stop(); return }
    if (Test-CursorInRowBlock) { return }
    $script:helpHideTimer.Stop(); Set-DescPanelVisible $false
})
function Show-DescAuto {
    if (-not ($script:searchActive -or ((Get-CurPageIdx) -in 1, 2, 3))) { return }
    Set-DescPanelVisible $true
    Start-HelpHide
}
# Called when the setting changes: apply the new mode at once and re-fit the pages to the host's height.
$script:autoHideApplied = ([string]$s.AutoHideHelp -eq 'On')
function Sync-AutoHideHelp {
    $on = Test-AutoHideHelp
    if ($script:autoHideApplied -eq $on) { return }
    $script:autoHideApplied = $on
    if (-not $f) { return }
    if ($on) { Hide-DescNow } else { $descPanel.Visible = ($script:searchActive -or ((Get-CurPageIdx) -in 1, 2, 3)) }
    Apply-ScaledLayout
}
function Set-Desc($key) {
    if ($key -and $labels.ContainsKey($key)) {
        $descPanel.SuspendLayout()
        try {
            $descTitle.Text = $labels[$key]; $descText.Text = if ($help[$key]) { $help[$key] } else { '' }
        } finally { $descPanel.ResumeLayout($false) }
        Set-DescHeight
        if (Test-AutoHideHelp) { Show-DescAuto }
    }
}
function Hook-Help($ctl, $key) { $ctl.AccessibleDescription = $key; $ctl.Add_MouseEnter({ Set-Desc $this.AccessibleDescription }); $ctl.Add_MouseLeave({ Start-HelpHide }) }
# A crisp 1 px border in the theme's line colour around a card.
$cardPaint = { param($o, $ev) $p = New-Object Drawing.Pen($Line, 1); try { $ev.Graphics.DrawRectangle($p, 0, 0, ($o.Width - 1), ($o.Height - 1)) } finally { $p.Dispose() } }
function Add-CardBorder($ctl) { $ctl.Add_Paint($cardPaint); $ctl.Add_Resize({ $this.Invalidate() }) }
# 1 px outline in the line colour that turns accent-coloured under the mouse.
function Set-HoverBorder($btn) {
    $btn.FlatAppearance.BorderSize = 1; $btn.FlatAppearance.BorderColor = $Line
    $btn.Add_MouseEnter({ $this.FlatAppearance.BorderColor = $Red }); $btn.Add_MouseLeave({ $this.FlatAppearance.BorderColor = $Line })
}
# ---- Theme-matched sliders (Detail > Sharpening, Exposure): a custom-painted track, no legacy TrackBar. ----
# The value lives in the panel's Tag like a segmented pill's ('Profile' or one of the steps), so Get-Val, Set-Val,
# Reset tab, Export/Import, profile slots, modified dots and the global search treat it like any other row.
$sliderSteps = @{}; $sliderLast = @{}
$script:sliderTrackL = 80; $script:sliderValW = 72
function Get-SliderText($key, $v) {
    if ($v -eq 'Profile') { return 'Profile' }
    if ($v -eq 'off') { return '0% (Off)' }
    $d = 0.0
    if (-not [double]::TryParse([string]$v, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$d)) { return [string]$v }
    if ($key -eq 'D_exposure') { return ($d.ToString('+0.00;-0.00;0.00', [Globalization.CultureInfo]::InvariantCulture) + ' EV') }
    ([string][math]::Round($d * 100)) + '%'
}
function Set-Slider($c, $v) {
    $c.Tag = [string]$v
    $key = $c.AccessibleDescription
    if ($v -ne 'Profile') { $ix = [array]::IndexOf($sliderSteps[$key], [string]$v); if ($ix -ge 0) { $sliderLast[$key] = $ix } }
    $on = ($v -eq 'Profile')
    foreach ($b in $c.Controls) {
        $b.BackColor = if ($on) { $Red } else { $Line }
        $b.ForeColor = if ($on) { $PlayFg } else { $Muted }
        $b.FlatAppearance.MouseOverBackColor = if ($on) { $Red } else { $Panel }
    }
    $c.Invalidate()
}
function New-Slider($key, $steps, $x, $y) {
    $c = New-Object Windows.Forms.Panel -Property @{ Name = 'jaxeSlider'; Tag = 'Profile'; Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size($script:ctrlW, 32)); BackColor = $Panel; Anchor = 'Top, Left'; Cursor = [Windows.Forms.Cursors]::Hand }
    [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance').SetValue($c, $true, $null)
    $c.AccessibleDescription = $key
    $c.Width = $script:ctrlW; $c.Left = [math]::Max(0, ($script:lastPageW - 32) - $c.Width)
    $sliderSteps[$key] = @($steps)
    $sliderLast[$key] = if ($key -eq 'D_exposure') { [math]::Max(0, [array]::IndexOf(@($steps), '0.0')) } else { 0 }
    $pb = New-Object Windows.Forms.Button -Property @{ Text = 'Profile'; Location = (New-Object Drawing.Point(0, 0)); Size = (New-Object Drawing.Size(68, 32)); FlatStyle = 'Flat'; BackColor = $Red; ForeColor = $PlayFg; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; TabStop = $false }
    $pb.FlatAppearance.BorderSize = 0
    $pb.AccessibleDescription = $key
    $pb.Add_Click({
        $sl = $this.Parent; $k = $sl.AccessibleDescription
        if ([string]$sl.Tag -eq 'Profile') { Set-Slider $sl $sliderSteps[$k][$sliderLast[$k]] } else { Set-Slider $sl 'Profile' }
        Show-Tier
    })
    $c.Controls.Add($pb)
    $pick = {
        param($o, $e)
        if ($e.Button -ne [Windows.Forms.MouseButtons]::Left) { return }
        $k = $o.AccessibleDescription; $st = $sliderSteps[$k]
        $trL = $script:sliderTrackL; $trR = $o.Width - $script:sliderValW
        $frac = [math]::Max(0.0, [math]::Min(1.0, ($e.X - $trL) / [double]([math]::Max(1, $trR - $trL))))
        $val = [string]$st[[int][math]::Round($frac * ($st.Count - 1))]
        if ([string]$o.Tag -ne $val) { Set-Slider $o $val; Show-Tier }
    }
    $c.Add_MouseDown($pick); $c.Add_MouseMove($pick)
    $c.Add_Paint({
        param($o, $ev)
        $g = $ev.Graphics; $g.SmoothingMode = 'AntiAlias'
        $k = $o.AccessibleDescription; $st = $sliderSteps[$k]; $v = [string]$o.Tag
        $isProf = ($v -eq 'Profile')
        $trL = $script:sliderTrackL; $trR = $o.Width - $script:sliderValW; $cy = [int]($o.Height / 2)
        $ix = if ($isProf) { $sliderLast[$k] } else { [array]::IndexOf($st, $v) }
        if ($ix -lt 0) { $ix = 0 }
        $tx = $trL + [int](($trR - $trL) * $ix / [double][math]::Max(1, $st.Count - 1))
        $brLine = New-Object Drawing.SolidBrush $Line; $brFill = New-Object Drawing.SolidBrush $(if ($isProf) { $Muted } else { $Red })
        $pen = New-Object Drawing.Pen($Line, 1)
        try {
            for ($q = 0; $q -lt $st.Count; $q++) { $qx = $trL + [int](($trR - $trL) * $q / [double][math]::Max(1, $st.Count - 1)); $g.DrawLine($pen, $qx, ($cy + 6), $qx, ($cy + 9)) }
            $g.FillRectangle($brLine, $trL, ($cy - 3), ($trR - $trL), 6)
            if (-not $isProf) { $g.FillRectangle($brFill, $trL, ($cy - 3), ($tx - $trL), 6) }
            $g.FillEllipse($brFill, ($tx - 8), ($cy - 8), 16, 16)
        } finally { $brLine.Dispose(); $brFill.Dispose(); $pen.Dispose() }
        $rect = New-Object Drawing.Rectangle(($trR + 6), 0, ($o.Width - $trR - 8), $o.Height)
        [Windows.Forms.TextRenderer]::DrawText($g, (Get-SliderText $k $v), $script:fSm, $rect, $(if ($isProf) { $Muted } else { $Text }), [Windows.Forms.TextFormatFlags]'Right, VerticalCenter, NoPadding')
    })
    $c
}
function Get-Val($c) { if ($c -is [Windows.Forms.ComboBox]) { [string]$c.SelectedItem } else { [string]$c.Tag } }
function Set-Seg($p, $v) {
    $p.Tag = $v
    foreach ($b in $p.Controls) {
        $on = ($b.Tag -eq $v)
        $b.BackColor = if ($on) { $Red } else { $Panel }
        $b.ForeColor = if ($on) { $PlayFg } else { $Muted }
        $b.FlatAppearance.MouseOverBackColor = if ($on) { $Red } else { $Line }
    }
}
function Set-Val($key) {
    $c = $boxes[$key]; $items = $choices[$key]; $v = "$($s[$key])"; if ($key -eq 'Language') { $v = Get-LangLabel $v }
    $hit = $items | Where-Object { $_ -eq $v } | Select-Object -First 1
    if ($null -eq $hit) { $hit = $items | Where-Object { (Remove-Star $_) -eq (Remove-Star $v) } | Select-Object -First 1 }
    if ($null -eq $hit -and $key -eq 'StreamBudget') {
        if ($v -match '^\d+$') {
            $norm = "$v MB"
            $hit = $items | Where-Object { $_ -eq $norm } | Select-Object -First 1
        }
        if ($null -eq $hit -and $v -match '^(\d+)(?:\s*MB)?$' -and [int]$Matches[1] -gt 0) {
            $hit = "$($Matches[1]) MB"
            $last = [math]::Max(0, $items.Count - 1)
            $choices[$key] = @($items[0..($last - 1)]) + @($hit) + @($items[$last])
            if ($c -is [Windows.Forms.ComboBox]) { $c.Items.Insert($last, $hit) }
        }
    }
    if ($null -eq $hit) { $hit = $items[0] }
    if ($c -is [Windows.Forms.ComboBox]) { $c.SelectedItem = $hit } elseif ($c.Name -eq 'jaxeSlider') { Set-Slider $c $hit } else { Set-Seg $c $hit }
}
function New-Segment($items, $x, $y) {
    $w = [math]::Min(420, 105 * $items.Count); $bw = [int]($w / $items.Count)
    $p = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size($w, 32)); BackColor = $Panel }
    $i = 0
    foreach ($it in $items) {
        $b = New-Object Windows.Forms.Button -Property @{ Text = $it; Tag = $it; Location = (New-Object Drawing.Point(($i * $bw), 0)); Size = (New-Object Drawing.Size($bw, 32)); FlatStyle = 'Flat'; ForeColor = $Muted; BackColor = $Panel; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
        $b.FlatAppearance.BorderSize = 0
        $b.Add_Click({ Set-Seg $this.Parent $this.Tag; Show-Tier })
        $p.Controls.Add($b); $i++
    }
    $p
}
function New-Combo($items, $x, $y) {
    $c = New-Object Windows.Forms.ComboBox -Property @{ DropDownStyle = 'DropDownList'; Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size(420, 28)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; DrawMode = 'OwnerDrawFixed'; ItemHeight = 24; Font = $fSm }
    $c.Items.AddRange([object[]]$items)
    $c.Add_DrawItem({
        param($sender, $e)
        if ($e.Index -lt 0) { return }
        $edit = ($e.State -band [Windows.Forms.DrawItemState]::ComboBoxEdit) -ne 0
        $sel = (($e.State -band [Windows.Forms.DrawItemState]::Selected) -ne 0) -and -not $edit
        $e.Graphics.FillRectangle($(if ($sel) { $brRed } else { $brPanel }), $e.Bounds)
        $r = New-Object Drawing.Rectangle(($e.Bounds.X + 8), $e.Bounds.Y, ($e.Bounds.Width - 8), $e.Bounds.Height)
        $col = if ($sel) { $PlayFg } elseif ($sender.Enabled) { $Text } else { $Muted }
        [Windows.Forms.TextRenderer]::DrawText($e.Graphics, [string]$sender.Items[$e.Index], $sender.Font, $r, $col, [Windows.Forms.TextFormatFlags]::VerticalCenter)
    })
    $c.Add_SelectedIndexChanged({ Show-Tier })
    $c
}

# ---- pages ----
$pagesHost = New-Object Windows.Forms.Panel -Property @{ Dock = 'Fill'; BackColor = $Bg }
$pagesHost.Add_Paint({ param($o, $ev) Paint-Decor $ev.Graphics $o $null })
$pagesHost.Add_Resize({ $this.Invalidate() })
# The global search results page (not one of the six tabs): the matching rows' real controls move in while searching.
$pgSearch = New-Object Windows.Forms.Panel -Property @{ Dock = 'None'; AutoScroll = $true; BackColor = $Bg; Visible = $false; Size = (New-Object Drawing.Size(720, 480)) }
Add-PageHooks $pgSearch
$searchTitle = New-Lbl 'Search results' 30 16 400 36 $Text $fH1; Reg-T $searchTitle 'search.title'
$pgSearch.Controls.Add($searchTitle)
$searchSub = New-Lbl '' 33 54 620 22 $Muted $fSm
$searchNone = New-Lbl 'No settings match your search.' 32 100 620 24 $Muted $fSm
Reg-T $searchNone 'search.none'
$searchNone.Visible = $false
$pgSearch.Controls.AddRange(@($searchSub, $searchNone))
$pagesHost.Controls.Add($pgSearch)
# Pages are capped at 1000 px and centred; fonts scale up to 1.20x and the bottom bars slim as the window widens
# (t = 0 at the default 720 px content width, 1 at 1320 px and more).
# The bottom bar (launch summary) slims as the window widens but never below what its text needs; the help panel
# has a fixed height (see Fit-DescPanel).
$script:layoutT = 0.0
function Set-BarHeight {
    $t = $script:layoutT
    $um = Get-UiMult
    $slim = [int]((92 - (30 * $t)) * $um)
    $playH = [int]((56 - (16 * $t)) * $um)
    $tierl.Top = [int]((30 - (6 * $t)) * $um)
    $tierl.Width = [math]::Max(200, $bar.ClientSize.Width - 64)
    $need = 0
    try { $need = [Windows.Forms.TextRenderer]::MeasureText($tierl.Text, $tierl.Font, (New-Object Drawing.Size($tierl.Width, 4000)), [Windows.Forms.TextFormatFlags]'WordBreak, NoPadding').Height } catch { }
    $barH = [math]::Min([int](120 * $um), [math]::Max($slim, [int]($tierl.Top + $need + 10)))
    if ($bar.Height -ne $barH) { $bar.Height = $barH }
    if ($playHost.Height -ne $barH) { $playHost.Height = $barH }
    $play.Height = $playH
    $play.Top = [int](($barH - $playH) / 2)
    $tierl.Height = [int]($barH - $tierl.Top - 6)
}
function Apply-ScaledLayout {
    Set-SidebarScale (Get-UiMult)
    $script:descGrowing = $true
    try {
        $dh0 = if ($f -and $f.WindowState -eq 'Maximized') { $script:DescHMax } else { $script:DescH }
        if ($descPanel.Height -ne $dh0) { $descPanel.Height = $dh0 }
    } finally { $script:descGrowing = $false }
    $hostW = $pagesHost.ClientSize.Width
    $hostH = $pagesHost.ClientSize.Height
    if ($descPanel.Visible -and (Test-AutoHideHelp)) { $hostH += $descPanel.Height }
    if ($hostW -lt 400 -or $hostH -lt 200) { return }

    $t = [math]::Max(0.0, [math]::Min(1.0, ($hostW - 720.0) / 600.0))
    $scale = 1.0 + (0.20 * $t)
    $script:layoutT = $t

    $w = [math]::Min($hostW, 1000)
    $x = [math]::Max(0, [int](($hostW - $w) / 2))

    $dh = if ($f -and $f.WindowState -eq 'Maximized') { $script:DescHMax } else { $script:DescH }
    if ($descPanel.Height -ne $dh) { $descPanel.Height = $dh }
    $descTitle.Top = [int](6 * (Get-UiMult)); $descTitle.Height = [int](30 * (Get-UiMult))
    $descText.Top = [int](40 * (Get-UiMult))
    Set-DescBounds $x $w
    $descText.Height = [int]($dh - $descText.Top - 2)

    foreach ($pg in (@($pages) + @($pgSearch))) {
        $pg.Dock = 'None'
        $pg.Bounds = New-Object Drawing.Rectangle($x, 0, $w, $hostH)
    }
    Update-UiFonts $scale $w
    Set-BarHeight
    Fit-DescPanel
    Set-DescHeight
    if ($logCard -and $logText) {
        $logCard.Width = $w - 64
        $logCard.Height = [math]::Max(320, $hostH - 160)
        $logText.Width = $logCard.Width - 36
        $logText.Height = $logCard.Height - 32
    }
}
$pagesHost.Add_Resize({
    if ($script:descGrowing) { return }
    $hostW = $pagesHost.ClientSize.Width
    $hostH = $pagesHost.ClientSize.Height
    if ($hostW -le 0 -or $hostH -le 0) { return }
    if ($descPanel.Visible -and (Test-AutoHideHelp)) { $hostH += $descPanel.Height }
    # Maximize / restore from the title bar fires no ResizeEnd: lay everything out at once.
    if ($f -and $f.WindowState -ne 'Normal') { Apply-ScaledLayout; return }
    # During a border drag only the visible page is recentred (smooth); ResizeEnd does the full layout.
    $w = [math]::Min($hostW, 1000)
    $x = [math]::Max(0, [int](($hostW - $w) / 2))
    Set-DescBounds $x $w
    foreach ($pg in (@($pages) + @($pgSearch))) {
        if ($pg.Visible) {
            $pg.Dock = 'None'
            $pg.Bounds = New-Object Drawing.Rectangle($x, 0, $w, $hostH)
            break
        }
    }
})
function New-Page($title, $sub, $start = 84) {
    $p = New-Object Windows.Forms.Panel -Property @{ Dock = 'Fill'; AutoScroll = $true; BackColor = $Bg; Visible = $false; Tag = $start; Size = (New-Object Drawing.Size(720, 480)) }
    Add-PageHooks $p
    $tl = New-Lbl $title 30 16 400 36 $Text $fH1; Reg-T $tl "page.$title.title" $title
    $sl = New-Lbl $sub 33 54 620 22 $Muted $fSm; Reg-T $sl "page.$title.sub" $sub
    $p.Controls.Add($tl); $p.Controls.Add($sl)
    [void]$pages.Add($p); $pagesHost.Controls.Add($p)
    $p
}
# Every row's controls are registered with their offset from the row's top, so the live search can hide
# a row and move the rest up by changing Top only.
function Add-RowCtrl($key, $ctl) {
    $rec = $rowRec[$key]
    [void]$rec.Ctrls.Add($ctl); [void]$rec.Offs.Add([int]($ctl.Top - $rec.Y0))
}
function Add-RowBase($pg, $label, $key) {
    $script:i18n['English']["lbl.$key"] = [string]$label; $label = T "lbl.$key"
    $y = [int]$pg.Tag; $pg.Tag = $y + 44
    $l = New-Lbl $label 32 ($y + 9) 210 24 $Text $fBase
    Hook-Help $l $key
    $ln = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, ($y + 43))); Size = (New-Object Drawing.Size(656, 1)); BackColor = $Line; Anchor = 'Top, Left, Right' }
    $pg.Controls.AddRange(@($l, $ln))
    $labels[$key] = $label; $rowLabels[$key] = $l
    $rec = [pscustomobject]@{ Key = $key; Y0 = $y; Ctrls = (New-Object Collections.ArrayList); Offs = (New-Object Collections.ArrayList) }
    $rowRec[$key] = $rec
    Add-RowCtrl $key $l; Add-RowCtrl $key $ln
    $pi = $pages.IndexOf($pg)
    if (-not $pageRows.ContainsKey($pi)) { $pageRows[$pi] = New-Object Collections.ArrayList }
    [void]$pageRows[$pi].Add($rec)
    $y
}
function Add-Choice($pg, $label, $key, $items, [switch]$Combo) {
    $y = Add-RowBase $pg $label $key
    $short = -not ($items | Where-Object { $_.Length -gt 12 })
    if ($items.Count -le 4 -and $short -and -not $Combo) {
        $c = New-Segment $items 250 ($y + 6)
        $c.Location = New-Object Drawing.Point(($pg.ClientSize.Width - 32 - $c.Width), ($y + 6))
        $c.Anchor = 'Top, Left'
        foreach ($b in $c.Controls) { Hook-Help $b $key }
    }
    else {
        $c = New-Combo $items 268 ($y + 7)
        $c.Anchor = 'Top, Left'
        $c.Width = $script:ctrlW; $c.Left = $pg.ClientSize.Width - 32 - $c.Width
        $c.Add_GotFocus({ Set-Desc $this.AccessibleDescription })
    }
    Hook-Help $c $key
    $pg.Controls.Add($c)
    $boxes[$key] = $c; $choices[$key] = $items; $keyPage[$key] = $pg
    Add-RowCtrl $key $c
    Set-ControlEdge $c
    $c.Left = (Get-RightEdge $c) - $c.Width
    Set-Val $key
}
function Add-Slider($pg, $label, $key, $items) {
    $y = Add-RowBase $pg $label $key
    $c = New-Slider $key @($items | Where-Object { $_ -ne 'Profile' }) 268 ($y + 6)
    foreach ($b in $c.Controls) { Hook-Help $b $key }
    Hook-Help $c $key
    $pg.Controls.Add($c)
    $boxes[$key] = $c; $choices[$key] = $items; $keyPage[$key] = $pg
    Add-RowCtrl $key $c
    Set-ControlEdge $c
    $c.Left = (Get-RightEdge $c) - $c.Width
    Set-Val $key
}
function Add-Tool($pg, $caption, $desc, $action) {
    $y = [int]$pg.Tag; $pg.Tag = $y + 76
    $b = New-Object Windows.Forms.Button -Property @{ Text = $caption; Location = (New-Object Drawing.Point(32, ($y + 8))); Size = (New-Object Drawing.Size(176, 44)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
    $b.FlatAppearance.BorderSize = 0; $b.FlatAppearance.MouseOverBackColor = $Red
    $b.Add_Click($action)
    Reg-T $b "tool.$caption" $caption
    $d = New-Lbl $desc 224 ($y + 4) 464 64 $Muted $fSm
    Reg-T $d "tooldesc.$caption" $desc
    $d.Anchor = 'Top, Left, Right'
    $ln = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, ($y + 73))); Size = (New-Object Drawing.Size(656, 1)); BackColor = $Line; Anchor = 'Top, Left, Right' }
    $pg.Controls.AddRange(@($b, $d, $ln))
    [void]$script:toolRows.Add(@($b, $d, $ln, $y))
}

# Global search (sidebar, above the tabs): every setting of Graphics, Detail and System is matched by its label or help
# text (every typed word must be in it). The matching rows' real controls move into the Search page, tagged
# [Graphics] / [Detail] / [System], and go back to their own tab when the search ends: what you change there is live.
$script:searchActive = $false; $script:searchBusy = $false; $script:searchPrev = 0
$script:searchMoved = New-Object Collections.ArrayList
$script:searchTags = New-Object Collections.ArrayList
$searchTagNames = @{ 1 = 'Graphics'; 2 = 'Detail'; 3 = 'System' }
$fTag = New-Object Drawing.Font('Segoe UI Semibold', 8)
function Restore-SearchRows {
    foreach ($rec in $script:searchMoved) {
        $pg = $keyPage[$rec.Key]
        for ($i = 0; $i -lt $rec.Ctrls.Count; $i++) {
            $c = $rec.Ctrls[$i]
            $pg.Controls.Add($c); $c.Top = $rec.Y0 + $rec.Offs[$i]; $c.Visible = $true
        }
    }
    $script:searchMoved.Clear()
    foreach ($tl in $script:searchTags) { $pgSearch.Controls.Remove($tl); $tl.Dispose() }
    $script:searchTags.Clear()
}
function Stop-GlobalSearch($restore) {
    if (-not $script:searchActive) { return }
    $script:searchActive = $false
    $pgSearch.SuspendLayout()
    try { Restore-SearchRows; $pgSearch.Visible = $false } finally { $pgSearch.ResumeLayout($true) }
    $searchNone.Visible = $false; $searchSub.Text = ''
    $accent.Visible = $true
    if ($restore) { Select-Page $script:searchPrev }
}
# Empties the box without its TextChanged handler acting (used when a tab is picked while searching).
function Reset-GlobalSearchBox {
    $script:searchBusy = $true
    try { $gtb.Text = '' } finally { $script:searchBusy = $false }
}
function Update-GlobalSearch($query) {
    $q = "$query".Trim()
    if (-not $q) { Stop-GlobalSearch $true; return }
    [void][jaxeLauncher.Win32]::SendMessage($pagesHost.Handle, 0x000B, 0, 0)
    $pgSearch.SuspendLayout()
    try {
        if (-not $script:searchActive) {
            $cur = 0
            for ($j = 0; $j -lt $pages.Count; $j++) { if ($pages[$j].Visible) { $cur = $j; break } }
            $script:searchPrev = $cur; $script:searchActive = $true
            foreach ($pg in $pages) { $pg.Visible = $false }
            foreach ($nb in $navBtns) { $nb.ForeColor = $Muted; $nb.BackColor = $Side }
            $accent.Visible = $false
            if (Test-AutoHideHelp) { Hide-DescNow } else { $descPanel.Visible = $true }
            $pgSearch.Visible = $true; $pgSearch.BringToFront()
        }
        Restore-SearchRows
        $pgSearch.AutoScrollPosition = New-Object Drawing.Point(0, 0)
        $words = @($q.ToLower() -split '\s+' | Where-Object { $_ })
        $n = 0
        foreach ($pi in 1, 2, 3) {
            if (-not $pageRows.ContainsKey($pi)) { continue }
            foreach ($rec in $pageRows[$pi]) {
                $hay = ("$($labels[$rec.Key]) $($help[$rec.Key])").ToLower()
                $hit = $true
                foreach ($wd in $words) { if (-not $hay.Contains($wd)) { $hit = $false; break } }
                if (-not $hit) { continue }
                $ny = [int](96 * $script:rowScaleApplied) + ([int](50 * $script:rowScaleApplied) * $n); $n++
                $tl = New-Lbl ('[' + (T ('nav.' + $searchTagNames[$pi])) + ']') 32 ($ny + 1) 210 14 $Red $fTag
                $pgSearch.Controls.Add($tl); [void]$script:searchTags.Add($tl)
                for ($i = 0; $i -lt $rec.Ctrls.Count; $i++) {
                    $c = $rec.Ctrls[$i]
                    $pgSearch.Controls.Add($c); $c.Top = $ny + [int](5 * $script:rowScaleApplied) + $rec.Offs[$i]; $c.Visible = $true
                }
                [void]$script:searchMoved.Add($rec)
            }
        }
        $searchNone.Visible = ($n -eq 0)
        Set-RightEdges
        $searchSub.Text = if ($n -eq 0) { '' } else { (T $(if ($n -eq 1) { 'search.found.one' } else { 'search.found.many' })) -f $n }
    } finally {
        $pgSearch.ResumeLayout($true)
        [void][jaxeLauncher.Win32]::SendMessage($pagesHost.Handle, 0x000B, 1, 0)
        $pagesHost.Invalidate($true)
    }
}

# ---- Play ----
$pPl = New-Page 'Play' 'Your PC, the game folder and the profile.'
$script:playVs = $false; $script:playRelayout = $false
$pPl.Add_ClientSizeChanged({
    if (-not $script:ready -or $script:playRelayout -or -not $script:lastPageW) { return }
    $vsNow = [bool]$this.VerticalScroll.Visible
    if ($vsNow -eq $script:playVs) { return }
    $script:playVs = $vsNow; $script:playRelayout = $true
    try { $pw0 = $script:lastPageW; $script:lastPageW = -999; Update-UiFonts $script:uiScale $pw0 } catch { } finally { $script:playRelayout = $false }
})
$vramText = if ($hw.VramGB) { "$($hw.VramGB) GB VRAM" } else { 'VRAM unknown' }
$hwCard = New-Object Windows.Forms.Panel -Property @{ Anchor = 'Top, Left, Right'; Location = (New-Object Drawing.Point(32, 80)); Size = (New-Object Drawing.Size(656, 102)); BackColor = $Card }
$hwCard.Controls.Add((New-Lbl $hw.Gpu 16 8 620 26 $Text $fH2))
$hwCard.Controls.Add((New-Lbl "$($hw.Gen)   |   $vramText   |   $($hw.RamGB) GB RAM   |   $($hw.Threads) threads" 16 36 620 22 $Text $fSm))
$hwCard.Controls.Add((New-Lbl $hw.Cpu 16 58 620 22 $Muted $fSm))
# Status line: shader cache size (measured in the background so the window never waits) and active mods.
$cacheLbl = New-Lbl '' 16 80 620 20 $Muted $fSm
$hwCard.Controls.Add($cacheLbl)
Add-CardBorder $hwCard
$pPl.Controls.Add($hwCard)
$script:cacheText = 'measuring...'; $script:cacheAsync = $null; $script:cachePs = $null; $script:cacheStamp = $null
# Mods that load: .dll / .asi in mods\ (unless Mods is Off) and .luau scripts in bin\scripts\ (only with the mod menu On).
function Get-ModCount {
    $dll = 0; $lua = 0
    if ($s.Mods -ne 'Off') { $dll = @(Get-ChildItem -LiteralPath (Join-Path $Root 'mods') -File -ErrorAction SilentlyContinue | Where-Object { $_.Extension -in '.dll', '.asi' }).Count }
    if ($s.ModMenu -eq 'On') { $lua = @(Get-ChildItem -LiteralPath (Join-Path $Bin 'scripts') -Recurse -File -Filter '*.luau' -ErrorAction SilentlyContinue).Count }
    [pscustomobject]@{ Dll = $dll; Luau = $lua }
}
function Set-StatusLine {
    $m = Get-ModCount
    $off = @()
    if ($s.Mods -eq 'Off') { $off += 'mods folder off' }
    if ($s.ModMenu -ne 'On') { $off += 'mod menu off' }
    $tail = if ($off.Count) { '   [' + ($off -join ', ') + ']' } else { '' }
    $cacheLbl.Text = "Shader cache: $($script:cacheText)   |   Active mods: $($m.Dll + $m.Luau) ($($m.Dll) in mods\, $($m.Luau) scripts)$tail"
}
$cacheTimer = New-Object Windows.Forms.Timer -Property @{ Interval = 300 }
$cacheTimer.Add_Tick({
    if (-not $script:cacheAsync -or -not $script:cacheAsync.IsCompleted) { return }
    $this.Stop()
    try { $r = @($script:cachePs.EndInvoke($script:cacheAsync)); $bytes = [double]($r | Select-Object -Last 1); $script:cacheText = ('{0:N2} GB' -f ($bytes / 1GB)) } catch { $script:cacheText = 'unknown' }
    try { $script:cachePs.Dispose() } catch { }
    $script:cachePs = $null; $script:cacheAsync = $null; $script:cacheStamp = Get-Date
    Set-StatusLine
})
# Measures the cache folder in a background runspace (the folder can hold thousands of files); the timer picks the
# result up. Without $force it measures at most every 20 s (the launcher is activated often).
function Update-Status($force) {
    if ($script:cacheAsync) { return }
    if (-not $force -and $script:cacheStamp -and ((Get-Date) - $script:cacheStamp).TotalSeconds -lt 20) { return }
    try {
        $ps = [powershell]::Create()
        [void]$ps.AddScript({ param($dir) $t = 0L; try { if (Test-Path -LiteralPath $dir) { foreach ($fi in (New-Object IO.DirectoryInfo $dir).EnumerateFiles('*', [IO.SearchOption]::AllDirectories)) { $t += $fi.Length } } } catch { }; $t }).AddArgument($Cache)
        $script:cachePs = $ps; $script:cacheAsync = $ps.BeginInvoke()
        $cacheTimer.Start()
    } catch { $script:cacheText = 'unknown'; Set-StatusLine }
}

$fCard = New-Object Windows.Forms.Panel -Property @{ Anchor = 'Top, Left, Right'; Location = (New-Object Drawing.Point(32, 190)); Size = (New-Object Drawing.Size(656, 122)); BackColor = $Card }
$lblGameFolder = New-Lbl 'Game folder' 16 10 300 24 $Text $fH2; Reg-T $lblGameFolder 'play.gameFolder'
$fCard.Controls.Add($lblGameFolder)
$gt = New-Object Windows.Forms.TextBox -Property @{ Text = $s.GameDir; Location = (New-Object Drawing.Point(16, 44)); Size = (New-Object Drawing.Size(524, 28)); BackColor = $Panel; ForeColor = $Text; BorderStyle = 'FixedSingle'; Font = $fSm }
$gb = New-Object Windows.Forms.Button -Property @{ Text = 'Browse...'; Location = (New-Object Drawing.Point(548, 42)); Size = (New-Object Drawing.Size(92, 30)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$gb.FlatAppearance.BorderSize = 0; $gb.FlatAppearance.MouseOverBackColor = $Red
Reg-T $gb 'play.browse'
$gb.Add_Click({ $d = New-Object Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { $gt.Text = $d.SelectedPath } })
$folderStatus = New-Lbl '' 16 82 624 34 $Muted $fSm
$fCard.Controls.AddRange(@($gt, $gb, $folderStatus))
# Quick-open buttons (right of the card title, above Browse... and clear of the status line).
function New-OpenBtn($caption, $x, $w) {
    $ob = New-Object Windows.Forms.Button -Property @{ Text = $caption; Location = (New-Object Drawing.Point($x, 6)); Size = (New-Object Drawing.Size($w, 26)); Anchor = 'Top, Right'; FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; TabStop = $false }
    $ob.FlatAppearance.BorderSize = 0; $ob.FlatAppearance.MouseOverBackColor = $Red
    $ob
}
$openGame = New-OpenBtn 'Open Game Folder' 350 140
$openSaves = New-OpenBtn 'Open Saves/Data' 498 142
$openBtns = @($openGame, $openSaves)
Reg-T $openGame 'play.openGame'; Reg-T $openSaves 'play.openSaves'
$openGame.Add_Click({
    Read-Form
    $dir = $s.GameDir
    if ($dir -and (Test-Path -LiteralPath $dir -PathType Container)) { Start-Process -FilePath $dir }
    else { Show-Msg 'Pick the game folder first (Browse...).' 'OK' 'Warning' | Out-Null }
})
$openSaves.Add_Click({
    Read-Form
    if (-not (Set-Title $s.GameDir) -or -not $TitleId) { Show-Msg 'Pick the game folder first (Browse...).' 'OK' 'Warning' | Out-Null; return }
    $dir = Join-Path $Root "data\$TitleId"
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) { Show-Msg "There is no save or data folder yet ($dir). The game makes it the first time it runs." | Out-Null; return }
    Start-Process -FilePath $dir
})
$fCard.Controls.AddRange($openBtns)
Add-CardBorder $fCard
$pPl.Controls.Add($fCard)
function Update-Folder {
    $t = Read-TitleInfo $gt.Text.Trim()
    if ($t) { $folderStatus.ForeColor = $Green; $folderStatus.Text = "Found: $($t.Exe)   (title ID $($t.TitleId))" }
    else { $folderStatus.ForeColor = $Amber; $folderStatus.Text = "No MicrosoftGame.Config in this folder. Pick the folder that holds it and the game's .exe." }
}
$gt.Add_TextChanged({ Update-Folder })

# The three profiles, as cards (High End and Low End side by side, the Ultra banner below): the one in use is outlined in red. Auto (nothing picked yet) follows the PC.
$lblProfile = New-Lbl 'Profile' 32 318 300 24 $Text $fH2; Reg-T $lblProfile 'play.profile'
$pPl.Controls.Add($lblProfile)
$profCards = @(
    @{ K = 'High end'; T = "High End $([char]0x2014) Series X`nThe game's full detail and ray tracing, 1080p, FSR Quality, 60 fps cap. For 12 GB+ cards, 24 GB+ RAM."; X = 32; Y = 332; W = 322; H = 112 }
    @{ K = 'Low end'; T = "Low End $([char]0x2014) Series S`n1080p, FSR Performance (half size), 60 fps, lower world detail, shadows and texture memory. For 8 GB+ cards / 16 GB+ RAM."; X = 366; Y = 332; W = 322; H = 112 }
    @{ K = 'Ultra'; T = "$([char]0x2605) Ultra $([char]0x2014) Maxed PC`nSeries X maxed out: 1440p, FSR Ultra Quality (0.77x), 60 fps, full ray tracing and ultra detail. Recommended for 16 GB+ VRAM / 32 GB+ RAM."; X = 32; Y = 452; W = 656; H = 94 }
)
$profBtns = @()
foreach ($pr in $profCards) {
    $b = New-Object Windows.Forms.Button -Property @{ Text = ''; AccessibleName = $pr.T; Tag = $pr.K; Location = (New-Object Drawing.Point($pr.X, $pr.Y)); Size = (New-Object Drawing.Size($pr.W, $pr.H)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; TextAlign = 'MiddleLeft'; Cursor = [Windows.Forms.Cursors]::Hand }
    $b.Padding = New-Object Windows.Forms.Padding(14, 0, 8, 0)
    Reg-T $b ("play.prof." + $pr.K) $pr.T '' 'AccessibleName'
    # Header (accent, semibold) and description are drawn by hand so the title pops.
    $b.Add_Paint({
        param($o, $ev)
        $parts = ([string]$o.AccessibleName) -split "`n", 2
        $w = [math]::Max(40, $o.Width - 26)
        $psc = [math]::Max(1.0, [double]$script:uiScale)
        $ptc = if ($o.Tag -eq 'Ultra') { $Sunset } else { $Red }
        $pth = [int](28 * $psc); $pbt = [int](36 * $psc)
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $parts[0], $script:fH2, (New-Object Drawing.Rectangle(14, 4, $w, $pth)), $ptc, [Windows.Forms.TextFormatFlags]'Left, Top, NoPadding, EndEllipsis, NoPrefix')
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $parts[1], $script:fSm, (New-Object Drawing.Rectangle(14, $pbt, $w, [math]::Max(20, $o.Height - $pbt - 8))), $Text, [Windows.Forms.TextFormatFlags]'Left, Top, WordBreak, NoPadding, NoPrefix')
    })
    $b.FlatAppearance.BorderSize = 2; $b.FlatAppearance.MouseOverBackColor = $Panel
    # Picking a profile puts every per-setting choice back to 'Profile', so the profile's own values apply.
    $b.Add_Click({
        $s.Profile = $this.Tag
        foreach ($k in @($boxes.Keys)) { if ($choices[$k] -contains 'Profile') { $s[$k] = 'Profile'; Set-Val $k } }
        Show-Tier
    })
    $pPl.Controls.Add($b); $profBtns += $b
}
# ---- Profile slots: Slot 1 to Slot 4 keep all of the launcher's choices in profiles.json beside this file ----
$ProfFile = Join-Path $Root 'profiles.json'
$slotDot = ' ' + [string][char]0x2022
function Get-ProfileSlots {
    $slots = @{ Slot1 = $null; Slot2 = $null; Slot3 = $null; Slot4 = $null }
    try {
        if (Test-Path -LiteralPath $ProfFile) {
            $o = Get-Content -LiteralPath $ProfFile -Raw | ConvertFrom-Json
            foreach ($nm in 'Slot1', 'Slot2', 'Slot3', 'Slot4') { if ($o.$nm -and $o.$nm.Settings) { $slots[$nm] = $o.$nm } }
        }
    } catch { }
    $slots
}
function Update-SlotButtons {
    $slots = Get-ProfileSlots
    foreach ($sb in $slotBtns) {
        $tg = [string]$sb.Tag; $num = $tg.Substring($tg.Length - 1)
        $slotLbl = $(if ([int]$num -ge 3) { T ('slot.' + $tg.Substring(0, 4).ToLower() + $num) } else { "$(T ('slot.' + $tg.Substring(0, 4))) $(T 'slot.word') $num" })
        $sb.Text = $(if ($slots["Slot$num"]) { ([string][char]0x2022) + ' ' + $slotLbl + $slotDot } else { $slotLbl })
    }
}
function Save-ProfileSlot($num) {
    Read-Form
    $set = [ordered]@{}
    foreach ($k in ($choices.Keys | Where-Object { $_ -ne 'Theme' -and $_ -ne 'Language' -and $_ -ne 'AutoHideHelp' } | Sort-Object)) { $set[$k] = [string]$s[$k] }
    $slots = Get-ProfileSlots
    $all = [ordered]@{}
    foreach ($nm in 'Slot1', 'Slot2', 'Slot3', 'Slot4') { if ($slots[$nm]) { $all[$nm] = $slots[$nm] } }
    $extra = (@(($xt.Text -split ';') | Where-Object { $_ -and $_ -notmatch '^\s*JAXE_INPUT_SCRIPT=' }) -join ';')
    $all["Slot$num"] = [ordered]@{ Profile = [string]$s.Profile; Extra = $extra; Settings = $set; Saved = (Get-Date -Format s) }
    try { $all | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $ProfFile -Encoding UTF8 }
    catch { Show-Msg ((TL 'msg.slotFail' 'Could not save the slot: {0}') -f $_.Exception.Message) 'OK' 'Warning' | Out-Null; return }
    Update-SlotButtons
    $profNote.Text = (TL 'msg.slotSaved' 'Saved the current choices to Slot {0}.') -f $num
}
function Restore-ProfileSlot($num) {
    $slot = (Get-ProfileSlots)["Slot$num"]
    if (-not $slot) { Show-Msg ((TL 'msg.slotEmpty' 'Slot {0} is empty. Set things up the way you like, then click Save Slot {0} first.') -f $num) | Out-Null; return }
    $script:ready = $false
    try {
        foreach ($prop in $slot.Settings.PSObject.Properties) {
            $k = $prop.Name; $v = [string]$prop.Value
            if ($k -eq 'Theme' -or $k -eq 'Language' -or $k -eq 'AutoHideHelp' -or -not $choices.Contains($k)) { continue }
            $ok = ($choices[$k] -contains $v) -or (@($choices[$k] | Where-Object { (Remove-Star $_) -eq (Remove-Star $v) }).Count -gt 0) -or ($k -eq 'StreamBudget' -and $v -match '^\d+(\s*MB)?$')
            if ($ok) { $s[$k] = $v; Set-Val $k }
        }
        if ([string]$slot.Profile -in 'Auto', 'Ultra', 'High end', 'Low end') { $s.Profile = [string]$slot.Profile }
        $xt.Text = (@(("$($slot.Extra)" -split ';') | Where-Object { $_ -and $_ -notmatch '^\s*JAXE_INPUT_SCRIPT=' }) -join ';')
    } finally { $script:ready = $true }
    Read-Form; Save-Settings $s; Show-Tier
    $profNote.Text = (TL 'msg.slotLoaded' 'Loaded Slot {0}.') -f $num
}
$slotBtns = @()
$slotDefs = @(@('Load', 1), @('Save', 1), @('Load', 3), @('Save', 3), @('Load', 2), @('Save', 2), @('Load', 4), @('Save', 4))
for ($k = 0; $k -lt $slotDefs.Count; $k++) {
    $sb = New-Object Windows.Forms.Button -Property @{ Text = "$($slotDefs[$k][0]) Slot $($slotDefs[$k][1])"; Tag = "$($slotDefs[$k][0])$($slotDefs[$k][1])"; Location = (New-Object Drawing.Point((32 + (($k % 4) * 166)), (556 + ([math]::Floor($k / 4) * 44)))); Size = (New-Object Drawing.Size(158, 34)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
    $sb.FlatAppearance.MouseOverBackColor = $Panel; Set-HoverBorder $sb
    $sb.TextAlign = 'MiddleCenter'; $sb.Padding = New-Object Windows.Forms.Padding(0); $sb.UseCompatibleTextRendering = $false
    $sb.Add_Click({
        $tg = [string]$this.Tag; $num = [int]$tg.Substring($tg.Length - 1)
        if ($tg.StartsWith('Load')) { Restore-ProfileSlot $num } else { Save-ProfileSlot $num }
    })
    $pPl.Controls.Add($sb); $slotBtns += $sb
}
Update-SlotButtons
$profNote = New-Lbl '' 32 634 656 22 $Muted $fSm
$pPl.Controls.Add($profNote)
$autoBtn = New-Object Windows.Forms.Button -Property @{ Text = 'Detect best settings for this PC'; Location = (New-Object Drawing.Point(32, 662)); Size = (New-Object Drawing.Size(324, 36)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$autoBtn.FlatAppearance.MouseOverBackColor = $Panel; Set-HoverBorder $autoBtn
Reg-T $autoBtn 'play.detect'
$autoBtn.Add_Click({
    $a = Get-AutoSettings $hw
    foreach ($k in @($boxes.Keys)) { if ($k -like 'D_*') { $s[$k] = 'Profile' } }
    foreach ($k in $a.Set.Keys) { $s[$k] = $a.Set[$k] }
    foreach ($k in @($boxes.Keys)) { Set-Val $k }
    Save-Settings $s; Show-Tier
    Show-Msg ("Set for this PC ($($hw.Gpu), $($hw.VramGB) GB, $($hw.RamGB) GB RAM, $($hw.Threads) threads):`n`n- " + ($a.Why -join "`n- ")) | Out-Null
})
$pPl.Controls.Add($autoBtn)
$tuneBox = New-Object Windows.Forms.ComboBox -Property @{ DropDownStyle = 'DropDownList'; Location = (New-Object Drawing.Point(372, 668)); Size = (New-Object Drawing.Size(70, 24)); Font = $fSm; BackColor = $Card; ForeColor = $Text; FlatStyle = 'Flat' }
[void]$tuneBox.Items.AddRange(@('30', '40', '45', '50', '60', '75', '90', '120')); $tuneBox.SelectedItem = '60'
$tuneBtn = New-Object Windows.Forms.Button -Property @{ Text = 'Tune for this fps (runs the game)'; Location = (New-Object Drawing.Point(450, 662)); Size = (New-Object Drawing.Size(238, 36)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$tuneBtn.FlatAppearance.MouseOverBackColor = $Panel; Set-HoverBorder $tuneBtn
Reg-T $tuneBtn 'play.tune'
$tuneBtn.Add_Click({ Read-Form; Invoke-Tune ([int]$tuneBox.SelectedItem) })
$tuneLbl = New-Lbl 'Tune runs a benchmark: the game restarts several times by itself (up to 25 min).' 372 702 330 52 $Muted $fSm
$tuneLbl.AutoSize = $false; $tuneLbl.AutoEllipsis = $false
Reg-T $tuneLbl 'play.tuneNote'
$pPl.Controls.Add($tuneLbl)
$pPl.Controls.AddRange(@($tuneBox, $tuneBtn))
# Invisible spacer so AutoScroll keeps bottom padding under Detect / Tune on Play (clear of the LAUNCH WITH bar).
$plSpacer = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(0, 782)); Size = (New-Object Drawing.Size(10, 28)); BackColor = $Bg }
$pPl.Controls.Add($plSpacer)

# ---- Graphics ----
$pGr = New-Page 'Graphics' "On top of the profile ('Profile' keeps the profile's choice)." 92
Add-Choice $pGr 'Console profile' 'Console' @('Profile', ([string][char]0x2605 + ' Ultra PC'), 'Series X', 'Series S')
Add-Choice $pGr 'Resolution' 'Resolution' @('Profile', 'Monitor', 'Game', '4K', '1440p', '1080p', '936p', '720p')
Add-Choice $pGr 'Upscaler' 'Upscaler' @('Profile', 'Game', 'FSR', 'XeSS', 'Off')
Add-Choice $pGr 'FSR version' 'FsrVersion' @('Auto', '4.1 (FSR 4)', '3.1 (FSR 3)')
Add-Choice $pGr 'Upscale quality' 'UpscaleQuality' @('Profile', 'Native', 'Ultra Quality', 'Quality', 'Balanced', 'Performance', 'Ultra Performance')
Add-Choice $pGr 'Ultrawide' 'Ultrawide' @('Off', 'Auto (this monitor)', '2560x1080 (21:9)', '3440x1440 (21:9)', '3840x1600 (21:9)', '5120x2160 (21:9)', '3840x1080 (32:9)', '5120x1440 (32:9)')
Add-Choice $pGr 'Frame rate cap' 'FrameRate' @('Profile', '30', '40', '45', '60', '70', '75', '90', '120', '240', 'Uncapped', '30 game, 60 shown')
Add-Choice $pGr 'Frame generation' 'FrameGen' @('Off', 'FSR 2x', 'XeSS 2x', 'XeSS 3x', 'XeSS 4x', 'XeSS 3x (OptiScaler)', 'XeSS 4x (OptiScaler)', 'ANR 2x (OptiScaler)', 'ANR 3x (OptiScaler)', 'ANR 4x (OptiScaler)')
Add-Choice $pGr 'Anti-Lag 2 (AMD)' 'AntiLag' @('Off', 'On')
Add-Choice $pGr 'HDR' 'Hdr' @('Off', 'On')
Add-Choice $pGr 'Streaming memory' 'StreamBudget' (@('Auto') + (16..60 | ForEach-Object { "$($_ * 100) MB" }) + @("Game's own (6236 MB)"))
Add-Choice $pGr 'AMD crash fix' 'CrashFix' @('Auto', 'On (all AMD cards)', 'Off')

# ---- Detail ----
$pDe = New-Page 'Detail' "The game's own graphics settings, over the profile ('Profile' keeps the profile's)." 92
Add-Choice $pDe 'Textures' 'D_texture_detail' @('Profile', ($Star + 'full'), '1 level down', '2 levels down')
Add-Choice $pDe 'Texture streaming' 'D_texture_streaming_quality' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'World detail (LOD)' 'D_lod_scale' @('Profile', '0.5', '0.75', '1', ($Star + '1.5'))
Add-Choice $pDe 'Grass detail' 'D_grass_lod' @('Profile', '0.25', '0.5', '1', ($Star + '1.5'))
Add-Choice $pDe 'Small objects' 'D_small_cull_threshold' @('Profile', ($Star + '0'), '1', '2', '4')
Add-Choice $pDe 'Shadows' 'D_directional_shadow_quality' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'Reflections' 'D_reflection_quality' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'Global illumination' 'D_global_illumination_quality' @('Profile', 'low', 'medium', ($Star + 'high'))
Add-Choice $pDe 'Volumetrics (fog, clouds)' 'D_volumetrics_quality' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'Particles' 'D_particle_quality' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'Hair' 'D_hair_gpu_memory_budget' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'RT sun shadows' 'D_rt_directional_shadows' @('Profile', 'low', 'medium', 'high', ($Star + 'ultra'))
Add-Choice $pDe 'RT moving shadows' 'D_rt_dynamic_shadows' @('Profile', 'off', ($Star + 'on'))
Add-Choice $pDe 'Motion blur' 'D_motion_blur' @('Profile', 'off', 'on')
Add-Choice $pDe 'Vignette' 'Vignette' @('Off', 'On')
Add-Choice $pDe 'Depth of field' 'DepthOfField' @('Off', 'On')
Add-Slider $pDe 'Sharpening' 'D_upscaler_sharpening' @('Profile', 'off', '0.1', '0.2', '0.3', '0.4', '0.5', '0.6', '0.7', '0.8', '0.9', '1.0')
Add-Slider $pDe 'Exposure (brightness)' 'D_exposure' @('Profile', '-1.0', '-0.75', '-0.5', '-0.25', '0.0', '+0.25', '+0.5', '+0.75', '+1.0')

# ---- System ----
$pSy = New-Page 'System' 'Window, controls and advanced switches.' 92
Add-Choice $pSy 'Theme' 'Theme' @('Purple', 'Red', 'Midnight', 'Santos', 'Gold', 'Synth', 'Slate')
# A theme pick repaints the open launcher at once (Switch-Theme): no restart.
# The drop-down's SelectionChangeCommitted fires only for the player's own pick, not for Import Settings / Reset.
$boxes['Theme'].Add_SelectionChangeCommitted({
    if ([string]$this.SelectedItem -eq $script:CurTheme) { return }
    Read-Form; Save-Settings $s
    Switch-Theme ([string]$this.SelectedItem)
})
Add-Choice $pSy 'Language' 'Language' @($LangShow.Values | ForEach-Object { [string]$_ }) -Combo
# A language pick re-texts the open launcher at once (Apply-Language): no restart.
# SelectionChangeCommitted fires only for the player's own pick, not for Import Settings / Reset.
$boxes['Language'].Add_SelectionChangeCommitted({
    $langKey = ([string]$this.SelectedItem -replace '\s*\([^)]+\)$', '')
    if ($langKey -eq (Get-LangKey $s.Language)) { return }
    Read-Form; Save-Settings $s
    Apply-Language
})
Add-Choice $pSy 'UI scale' 'UiScale' @('Auto', '75%', '85%', '100%', '115%', '125%', '150%')
Add-Choice $pSy 'Auto-hide help bar' 'AutoHideHelp' @('Off', 'On')
Add-Choice $pSy 'Show Ultra PC pill' 'ShowUltraPill' @('Off', 'On')
Add-Choice $pSy 'Window' 'Window' @('Borderless', 'Fullscreen', 'Windowed', 'Borderless (No Signal fix)')
Add-Choice $pSy 'Controls' 'Controls' @('Auto', 'Mouse and keyboard', 'Controller only')
Add-Choice $pSy 'Button icons' 'Prompts' @('Auto', 'Keyboard', 'PlayStation', 'Xbox')
Add-Choice $pSy 'First-person view' 'FirstPerson' @('Off', 'On')
Add-Choice $pSy 'F9 overlay at start' 'Overlay' @('Off', 'On')
Add-Choice $pSy 'Shader compiles in play' 'Compile' @('Complete', 'Smooth')
Add-Choice $pSy 'Shader build threads' 'CompileThreads' @('Auto', 'Max', 'Fewer', 'Few')
Add-Choice $pSy 'Shader wave width' 'WaveWidth' @('Auto', '32', '64')
Add-Choice $pSy 'Mod menu (VISE, F5)' 'ModMenu' @('Off', 'On')
Add-Choice $pSy 'Kerosene menu (F12)' 'Kerosene' @('Off', 'On')
Add-Choice $pSy 'Multiplayer (sixm, F7)' 'Multiplayer' @('Off', 'On')
Add-Choice $pSy 'Intro videos' 'Intro' @('Skip', 'Play')
Add-Choice $pSy 'Ultimate edition' 'Ultimate' @('Off', 'On')
Add-Choice $pSy 'Mods (mods folder)' 'Mods' @('Off', 'On')
Add-Choice $pSy 'Crash data' 'CrashData' @('Off', 'On')
$ey = Add-RowBase $pSy 'Advanced switches' 'Extra'
$xt = New-Object Windows.Forms.TextBox -Property @{ Anchor = 'Top, Right'; Text = $s.Extra; Location = (New-Object Drawing.Point(268, ($ey + 8))); Size = (New-Object Drawing.Size(420, 28)); BackColor = $Panel; ForeColor = $Text; BorderStyle = 'FixedSingle'; Font = $fSm }
Hook-Help $xt 'Extra'
$xt.Add_TextChanged({ Show-Tier })
# Suggestions for the first switch only: once a ';' or a space is typed the drop-down turns off, so chaining
# switches (KEY=value;KEY=value) never overwrites an earlier one.
$xtSuggest = New-Object Windows.Forms.AutoCompleteStringCollection
$xtSuggest.AddRange([string[]]@('JAXE_FRAME_RATE=60', 'JAXE_FRAME_RATE=90', 'JAXE_FRAME_RATE=120', 'JAXE_UPSCALER_SCALE=0.77', 'JAXE_UPSCALER_SCALE=0.6667',
    'JAXE_STREAM_FLOOR_MB=', 'JAXE_SHADER_OPT=', 'JAXE_FEED_DIRECT=', 'JAXE_FEED_DIRECT=0', 'JAXE_ANTILAG2=1', 'JAXE_PERF_OVERLAY=1', 'JAXE_NO_MODS=1',
    'JAXE_HDR=1', 'JAXE_FIRST_PERSON=on', 'JAXE_COOP=standby', 'JAXE_CARD_BUDGET_MB='))
$xt.AutoCompleteCustomSource = $xtSuggest
$xt.AutoCompleteSource = 'CustomSource'
function Set-XtAutoComplete {
    $xtWant = if ($xt.Text -match '[;\s]') { 'None' } else { 'SuggestAppend' }
    if ([string]$xt.AutoCompleteMode -ne $xtWant) {
        $xtCaret = $xt.SelectionStart
        $xt.AutoCompleteMode = $xtWant
        try { $xt.SelectionStart = [math]::Min($xtCaret, $xt.TextLength) } catch { }
    }
}
Set-XtAutoComplete
$xt.Add_TextChanged({ Set-XtAutoComplete })
$pSy.Controls.Add($xt)
Add-RowCtrl 'Extra' $xt
Set-ControlEdge $xt
$keyPage['Extra'] = $pSy
# Invisible spacer so AutoScroll keeps full bottom padding under Advanced switches (as on Tools).
$sySpacer = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(0, ($pSy.Tag + 28))); Size = (New-Object Drawing.Size(10, 28)); BackColor = $Bg }
$pSy.Controls.Add($sySpacer)

# ---- Tools ----
$pTo = New-Page 'Tools' 'Shaders, saves, logs and updates.'
Add-Tool $pTo 'Compile Shaders' "Compile every shader the game has met, now, using all CPU cores, in a window with progress (a first time takes 10 to 30 minutes). Then the game starts without compiling." { Read-Form; Save-Settings $s; Start-Compile; Update-Status $true }
Add-Tool $pTo 'Save Logs' "Put the newest logs and settings into one zip on your desktop, for a bug report." { Save-Logs }
Add-Tool $pTo 'Reset Game Settings' "Put the in-game (F10) settings back to defaults. The launcher's choices stay." { Read-Form; Reset-GameSettings }
Add-Tool $pTo 'Fix Shaders' "Move the shader cache aside when the picture looks broken or the game crashes on load. The next start compiles everything again." { Reset-Shaders; Update-Status $true }
Add-Tool $pTo 'Shader Cache Folder' "Where the compiled shaders are kept (several GB). Default: %LOCALAPPDATA%\jaxe\cache on C:. Pick a folder on another drive to move the cache there; it is moved, nothing is compiled again." {
    Read-Form
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    $fd = New-Object Windows.Forms.FolderBrowserDialog -Property @{ Description = "Folder for the shader cache (now: $Cache)"; ShowNewFolderButton = $true }
    if ($fd.ShowDialog() -ne 'OK') { return }
    $new = Join-Path $fd.SelectedPath 'jaxe-cache'
    if ([IO.Path]::GetFullPath($new).TrimEnd([char]92) -ieq [IO.Path]::GetFullPath($Cache).TrimEnd([char]92)) { return }
    if (Test-Path -LiteralPath $Cache) { if ($f) { $f.Hide() }; $ok = Merge-Tree $Cache $new $true; if ($f) { $f.Show() }; if (-not $ok) { Show-Msg 'Moving the cache failed (disk full?). It stays where it was.' 'OK' 'Warning' | Out-Null; return } }
    else { New-Item -ItemType Directory -Force $new | Out-Null }
    $script:Cache = $new; $s.CacheDir = $new; Save-Settings $s
    Show-Msg "The shader cache is now in $new." | Out-Null
    Update-Status $true
}
Add-Tool $pTo 'Import Save Folder' "Pick a folder (not zipped) that holds your save: the SARC0000~... folders, or a folder above them (a whole old install's data folder works). The save you have now is backed up first." { Read-Form; if (-not (Set-Title $s.GameDir)) { Show-Msg 'Pick the game folder first.' 'OK' 'Warning' | Out-Null; return }; $fd = New-Object Windows.Forms.FolderBrowserDialog -Property @{ Description = 'The folder that holds your save (SARC... folders inside)' }; if ($fd.ShowDialog() -eq 'OK') { Import-SaveFrom $fd.SelectedPath $false } }
Add-Tool $pTo 'Import Save' "Pick a zip holding your save (the SARC0000~... folders, at any depth), or the jaxe.exe of another install to copy its save. Your current save is backed up first." { Read-Form; Import-Save }
Add-Tool $pTo 'Reset All Settings' "Every launcher setting back to its default (the game folder, cache folder and theme stay). In the game, F10 > Controls > Reset puts the game's own settings back too." { if ((Show-Msg (TL 'msg.resetAll' 'Put every launcher setting back to its default? (Game folder, cache folder and theme stay.)') 'YesNo' 'Question') -ne 'Yes') { return }; $keepK = 'GameDir', 'CacheDir', 'Shortcut', 'SmoothOnce', 'CrashSeen', 'Theme', 'Language', 'ShaderOptSeen'; foreach ($k in $Defaults.Keys) { if ($keepK -notcontains $k) { $s[$k] = $Defaults[$k] } }; if ($boxes) { foreach ($k in @($boxes.Keys)) { if ($s.Contains($k)) { Set-Val $k } } }; if ($xt) { $xt.Text = $s.Extra }; Save-Settings $s; Show-Tier; Show-Msg (TL 'msg.resetAllDone' 'All launcher settings are back to their defaults.') | Out-Null }
Add-Tool $pTo 'Load Save Preset' "Start from one of the saves shipped with jaxe (saves\presets): two early-story saves, a 70% save or a 100% save. Your save now is backed up first." { Read-Form; Load-SavePreset }
Add-Tool $pTo 'Open Mods Folder' "Mods: put a mod's .dll or .asi here; it loads the next time the game starts (System > Mods turns them all off). Share mods as these files." { New-Item -ItemType Directory -Force "$Root\mods" | Out-Null; Start-Process "$Root\mods" }
Add-Tool $pTo 'AMD Fluid Motion Frames' "AMD Fluid Motion Frames is the graphics driver's own frame generation: only AMD Software (Adrenalin) turns it on (Gaming > Graphics > AMD Fluid Motion Frames). This opens AMD Software. Set Frame generation Off here while it is on (two generators at once smear)." { $a = @("$env:ProgramFiles\AMD\CNext\CNext\RadeonSoftware.exe") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1; if ($a) { Start-Process $a } else { Show-Msg 'AMD Software (Adrenalin) was not found. Install it from amd.com to use AMD Fluid Motion Frames.' 'OK' 'Information' | Out-Null } }
Add-Tool $pTo 'Open Logs' "Every run writes a log and the exact settings it used. Attach these when reporting a problem." { New-Item -ItemType Directory -Force "$Root\logs" | Out-Null; Start-Process "$Root\logs" }
Add-Tool $pTo 'Copy Launch Info' "Copies your detected GPU/VRAM, active profile, resolution, upscaler, and JAXE_* switches to the clipboard for troubleshooting." {
    Read-Form
    try {
        $liL = Get-Launch $hw $s
        $liRows = New-Object Collections.ArrayList
        [void]$liRows.Add('jaxe launch info (' + (Get-Date -Format 's') + ')')
        [void]$liRows.Add('GPU: ' + [string]$hw.Gpu + ' (' + [string]$hw.Gen + ')')
        [void]$liRows.Add('VRAM: ' + [string]$hw.VramGB + ' GB')
        [void]$liRows.Add('RAM: ' + [string]$hw.RamGB + ' GB, CPU threads: ' + [string]$hw.Threads)
        [void]$liRows.Add('Profile: ' + [string](Get-Profile $hw $s) + ' (setting: ' + [string]$s.Profile + ')')
        [void]$liRows.Add('Resolution: ' + [string]$s.Resolution)
        [void]$liRows.Add('Upscaler: ' + [string]$s.Upscaler + ', quality: ' + [string]$s.UpscaleQuality)
        [void]$liRows.Add('Frame rate: ' + [string]$s.FrameRate + ', frame generation: ' + [string]$s.FrameGen)
        [void]$liRows.Add('Launch summary: ' + [string]$liL.Summary)
        [void]$liRows.Add('JAXE_* switches:')
        foreach ($liE in $liL.Env.GetEnumerator()) { if ([string]$liE.Key -like 'JAXE_*') { [void]$liRows.Add('  ' + [string]$liE.Key + '=' + [string]$liE.Value) } }
        if ([string]$s.Extra) { [void]$liRows.Add('Advanced switches: ' + [string]$s.Extra) }
        [Windows.Forms.Clipboard]::SetText(($liRows -join "`r`n"))
        Show-Msg (T 'msg.launchInfoCopied') | Out-Null
    } catch { Show-Msg ('Could not copy launch info: ' + $_.Exception.Message) 'OK' 'Warning' | Out-Null }
}
Add-Tool $pTo 'Get XeSS' "Download and set up Intel XeSS (upscaler and frame generation) from Intel's own release, about 60 MB. Also happens by itself the first time XeSS is picked." { if (Get-Xess) { Show-Msg "Intel XeSS is set up in bin\xess. Pick XeSS under Graphics > Upscaler or Frame generation." | Out-Null } else { Show-Msg "XeSS could not be downloaded (offline?). Try again later." 'OK' 'Warning' | Out-Null } }
Add-Tool $pTo 'Get ANR FG' "Download and set up Apex Neural Rendering FG (V.B20) from its GitHub release into bin\OptiScaler\custom. Also happens by itself the first time ANR is picked." { if (Get-Anr) { Show-Msg "Apex ANR FG (V.B20) is set up in bin\OptiScaler\custom. Pick ANR 2x/3x/4x (OptiScaler) under Graphics > Frame generation." | Out-Null } else { Show-Msg "Apex ANR FG could not be downloaded (offline?). Try again later." 'OK' 'Warning' | Out-Null } }
Add-Tool $pTo 'Open VISE Scripts Folder' "VISE Luau mods (.luau): put them here; they load with the mod menu on (System > Mod menu)." { New-Item -ItemType Directory -Force (Join-Path $Bin 'scripts') | Out-Null; Start-Process (Join-Path $Bin 'scripts') }
Add-Tool $pTo 'Export Settings' "Save all launcher settings to a file (to keep them, move them to another PC or share them). The game folder is left out; the shader cache folder too." {
    Read-Form; Save-Settings $s
    $d = New-Object Windows.Forms.SaveFileDialog -Property @{ Filter = 'jaxe settings (*.jaxe.ini)|*.jaxe.ini'; FileName = 'my-settings.jaxe.ini' }
    if ($d.ShowDialog() -ne 'OK') { return }
    $s.GetEnumerator() | Where-Object { $choices.Contains($_.Key) } | ForEach-Object { "$($_.Key)=$($_.Value)" } | Set-Content -LiteralPath $d.FileName -Encoding UTF8
    Show-Msg "Settings saved to $($d.FileName)." | Out-Null
}
Add-Tool $pTo 'Import Settings' "Load launcher settings from an exported file. Your game folder, shader cache folder and Advanced switches stay as they are." {
    $d = New-Object Windows.Forms.OpenFileDialog -Property @{ Filter = 'jaxe settings (*.jaxe.ini;*.ini)|*.jaxe.ini;*.ini' }
    if ($d.ShowDialog() -ne 'OK') { return }
    $n = 0
    # (Not $line: PowerShell names are case-blind, and the colour $Line that Set-Seg reads would be this line.)
    foreach ($entry in Get-Content -LiteralPath $d.FileName) {
        # Only settings with a fixed list of choices, and only values from that list: a shared file can't carry
        # Advanced switches (some name a DLL or a path to load) or anything else free-form.
        if ($entry -match '^(\w+)=(.*)$' -and $choices.Contains($Matches[1])) { $ik = $Matches[1]; $iv = $Matches[2]; $ip = @($choices[$ik] | Where-Object { $_ -eq $iv -or (Remove-Star $_) -eq (Remove-Star $iv) }) | Select-Object -First 1; if ($null -ne $ip) { $s[$ik] = $ip; $n++ } }
    }
    if ($n -eq 0) { Show-Msg 'No jaxe settings found in that file.' 'OK' 'Warning' | Out-Null; return }
    foreach ($k in @($boxes.Keys)) { Set-Val $k }
    Save-Settings $s; Apply-Language
    Show-Msg "$n settings loaded." | Out-Null
}
Add-Tool $pTo 'Update Multiplayer' "Get the newest sixm (online multiplayer, System > Multiplayer). It also updates by itself at every launch." { Update-Sixm }
Add-Tool $pTo 'Update Kerosene' "Check and repair Kerosene (System > Kerosene menu); tells you when a newer one is out." { Update-Kerosene }
Add-Tool $pTo 'Update DirectX' "Check and repair the DirectX 12 Agility SDK in bin\D3D12 (it is also checked at every start)." { Update-Agility }
Add-Tool $pTo 'Start Benchmark Preset' "Start the game once with the fixed benchmark settings (Series X, 1080p, FSR native, 60 fps, no frame generation, low detail extras, no mod menus), to compare builds and PCs. Your own settings stay as they are. Shortcut: jaxe.ps1 -NoGui -Benchmark." { Start-Benchmark $s $hw | Out-Null }
Add-Tool $pTo 'Check Updates' "Look for a newer release. Your settings, saves, shader cache and logs stay." { Check-Update }
# Invisible spacer so AutoScroll keeps full bottom padding: the last tools scroll clear of the LAUNCH WITH bar.
$toSpacer = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(0, ($pTo.Tag + 28))); Size = (New-Object Drawing.Size(10, 28)); BackColor = $Bg }
$pTo.Controls.Add($toSpacer)

# ---- Reset tab (Graphics, Detail, System) ----
function Reset-Tab($pg) {
    if ((Show-Msg (TL 'msg.resetTab' 'Reset all settings on this tab back to defaults?') 'YesNo' 'Question') -ne 'Yes') { return }
    $script:ready = $false
    try {
        foreach ($k in @($boxes.Keys)) {
            if ($k -eq 'Theme' -or $k -eq 'Language' -or $keyPage[$k] -ne $pg) { continue }
            $s[$k] = if ($choices[$k] -contains 'Profile') { 'Profile' } else { $Defaults[$k] }
            Set-Val $k
        }
        if ($keyPage['Extra'] -eq $pg) { $s.Extra = ''; $xt.Text = '' }
    } finally { $script:ready = $true }
    Read-Form; Save-Settings $s; Show-Tier
}
# ---- ? Controls: the keyboard and mouse layout and the hotkeys, in a theme-matched dialog ----
function Measure-GuideRows($rows, $w) {
    foreach ($r in $rows) {
        $h = [Windows.Forms.TextRenderer]::MeasureText($r.A, $script:gdFont, (New-Object Drawing.Size($w, 1000)), [Windows.Forms.TextFormatFlags]'WordBreak, NoPadding').Height
        $r.H = [math]::Max([int](15 * $script:gdScale), $h + 2)
    }
}
function New-GuideCard($title, $pairs, $x, $y, $w) {
    $keyW = 144; $actW = $w - 14 - $keyW - 10
    $rows = @($pairs | ForEach-Object { [pscustomobject]@{ K = (TL ('g.' + $_[0]) ([string]$_[0])); A = (TL ('g.' + $_[1]) ([string]$_[1])); H = 15 } })
    Measure-GuideRows $rows $actW
    $sum = 0; foreach ($r in $rows) { $sum += $r.H }
    $p = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size($w, ($sum + 36))); BackColor = $Card }
    $p.Tag = [pscustomobject]@{ Title = (TL ('g.' + $title) ([string]$title)); Rows = $rows; KeyW = $keyW; ActW = $actW }
    Add-CardBorder $p
    $p.Add_Paint({
        param($o, $ev)
        $d = $o.Tag; $g = $ev.Graphics
        [Windows.Forms.TextRenderer]::DrawText($g, $d.Title, $script:gdHead, (New-Object Drawing.Rectangle(14, 7, ($o.Width - 28), 26)), $Red, [Windows.Forms.TextFormatFlags]'Left, Top, NoPadding')
        $yy = 31
        foreach ($r in $d.Rows) {
            [Windows.Forms.TextRenderer]::DrawText($g, $r.K, $script:gdBold, (New-Object Drawing.Rectangle(14, $yy, $d.KeyW, $r.H)), $Text, [Windows.Forms.TextFormatFlags]'Left, Top, NoPadding, EndEllipsis')
            [Windows.Forms.TextRenderer]::DrawText($g, $r.A, $script:gdFont, (New-Object Drawing.Rectangle((14 + $d.KeyW + 10), $yy, $d.ActW, $r.H)), $Muted, [Windows.Forms.TextFormatFlags]'Left, Top, WordBreak, NoPadding')
            $yy += $r.H
        }
    })
    $p
}
# Lays the two columns out for the dialog's current size: 50 / 50 with a 16 px gap, fonts up to 1.25x with the window,
# and the spare height shared out as row spacing so the cards reach down to the footer.
function Set-GuideLayout($gdForm) {
    if (-not $script:gdCols) { return }
    $gdW = $gdForm.ClientSize.Width; $gdH = $gdForm.ClientSize.Height
    if ($gdW -le 0 -or $gdH -le 0) { return }
    $gdS = [math]::Round([math]::Max(1.0, [math]::Min(1.25, [math]::Min($gdW / 880.0, $gdH / 670.0))), 2)
    if ([math]::Abs($gdS - $script:gdScale) -ge 0.04) {
        $gdOld = @($script:gdFont, $script:gdBold, $script:gdHead)
        $script:gdScale = $gdS
        $script:gdFont = New-Object Drawing.Font('Segoe UI', [single](8.5 * $gdS))
        $script:gdBold = New-Object Drawing.Font('Segoe UI Semibold', [single](8.5 * $gdS))
        $script:gdHead = New-Object Drawing.Font('Segoe UI Semibold', [single](10 * $gdS))
        $script:gdNote.Font = $script:gdFont
        foreach ($gdF in $gdOld) { try { $gdF.Dispose() } catch { } }
    }
    $script:gdNote.Height = [int](34 * $gdS)
    $gdTop = 16 + $script:gdNote.Height
    $gdFoot = $gdH - 12 - 32 - 10
    $gdColW = [int](($gdW - 32 - 16) / 2)
    $gdKeyW = [int](144 * $gdS)
    for ($gdI = 0; $gdI -lt 2; $gdI++) {
        $gdX = if ($gdI -eq 0) { 16 } else { 16 + $gdColW + 16 }
        $gdCards = @($script:gdCols[$gdI])
        $gdNat = 0; $gdRowN = 0
        foreach ($gdC in $gdCards) {
            $gdT = $gdC.Tag
            $gdT.KeyW = $gdKeyW; $gdT.ActW = $gdColW - 14 - $gdKeyW - 10
            Measure-GuideRows $gdT.Rows $gdT.ActW
            foreach ($gdR in $gdT.Rows) { $gdNat += $gdR.H; $gdRowN++ }
            $gdNat += 36 + 8
        }
        $gdAvail = $gdFoot - $gdTop - $gdNat + 8
        $gdPad = if ($gdAvail -gt 0 -and $gdRowN -gt 0) { [math]::Min(8, [int][math]::Floor($gdAvail / $gdRowN)) } else { 0 }
        $gdY = $gdTop
        foreach ($gdC in $gdCards) {
            $gdT = $gdC.Tag; $gdSum = 0
            foreach ($gdR in $gdT.Rows) { $gdR.H += $gdPad; $gdSum += $gdR.H }
            $gdC.SetBounds($gdX, $gdY, $gdColW, ($gdSum + 36))
            $gdC.Invalidate()
            $gdY = $gdC.Bottom + 8
        }
    }
}
function Show-ControlsGuide {
    $script:gdFont = New-Object Drawing.Font('Segoe UI', 8.5)
    $script:gdBold = New-Object Drawing.Font('Segoe UI Semibold', 8.5)
    $script:gdHead = New-Object Drawing.Font('Segoe UI Semibold', 10)
    $script:gdScale = 1.0
    $d = New-Object Windows.Forms.Form -Property @{ Text = (TL 'ctl.title' 'Controls - keyboard, mouse and hotkeys'); FormBorderStyle = 'Sizable'; MaximizeBox = $true; MinimizeBox = $false; ShowInTaskbar = $false; StartPosition = 'CenterParent'; MinimumSize = (New-Object Drawing.Size(780, 620)); ClientSize = (New-Object Drawing.Size(880, 670)); BackColor = $Bg; ForeColor = $Text; Font = $fBase; KeyPreview = $true }
    if ($f -and $f.Icon) { $d.Icon = $f.Icon }
    $note = New-Lbl (TL 'ctl.note' 'Default layout (v2026.12.09.2) for controller layout 1/3. Rebind live in-game via F10 -> Controls (F10 -> Controls -> Reset restores defaults) or edit bin\bindings.ini (comma-separated keys).') 16 10 848 34 $Muted $script:gdFont
    $note.AutoSize = $false; $note.Anchor = 'Top, Left, Right'; $script:gdNote = $note
    $d.Controls.Add($note)
    $cw = 416; $lx = 16; $rx = 448
    $foot = @(
        @('W A S D / Mouse', 'Move / Look'), @('Left / Right Mouse', 'Shoot / Aim'), @('Shift', 'Sprint'), @('Space', 'Jump / Climb'),
        @('Ctrl', 'Crouch / Stealth'), @('R (or X)', 'Reload / Melee'), @('Q', 'Cover'), @('E', 'Interact / Talk'), @('F', 'Enter vehicle'),
        @('Tab (hold)', 'Weapon wheel'), @('C / Middle Mouse', 'Look behind'), @('Caps Lock / Mouse 4', 'Focus / Special (LS + RS)'),
        @('V', 'Camera: Near -> Far -> First Person -> Near'))
    $veh = @(
        @('W / S / A D', 'Gas / Brake-Reverse / Steer'), @('Space', 'Handbrake'), @('F', 'Leave vehicle'), @('H', 'Horn'),
        @('Z', 'Radio (Left Arrow or 3 too)'), @('Left / Right Mouse', 'Vehicle weapons (bumpers)'), @('Shift / Ctrl', 'Lean forward / back'),
        @('Backspace', 'B button (vehicle action)'), @('Aircraft', 'W A S D stick, Shift throttle, Ctrl brake'))
    $every = @(
        @('Esc / M', 'Pause menu / Map'), @('Up Arrow / 1', 'Phone'), @('Down Arrow / 2', 'D-pad down'), @('Right Arrow / E / 4', 'D-pad right'),
        @('Enter / Backspace', 'Accept / Back'), @('Alt (hold)', 'Mouse moves the right stick (lockpicking, carjacking, fishing)'), @('I J K L', 'Right stick by keys'))
    $jk = @(
        @('F10', 'In-game settings and key rebinding'), @('F9', 'Performance panel (Full -> FPS only -> Off)'),
        @('Shift + 2', 'Copy the current frame (panel included) to the clipboard'), @('F7', 'First-person toggle (also the mod menu when enabled)'),
        @('F11', 'Mouse capture toggle'), @('F6', 'Co-op menu (when enabled)'), @('Alt + Enter', 'Fullscreen / Window'))
    $lk = @(
        @('1-6', 'Switch tabs'), @('Ctrl + Tab', 'Cycle tabs'), @('F5 / Ctrl + Enter', 'Launch (PLAY - F5)'), @('Esc', 'Clear search / Close'))
    $c1 = New-GuideCard 'On foot' $foot $lx 50 $cw
    $c2 = New-GuideCard 'In a vehicle' $veh $lx ($c1.Bottom + 8) $cw
    $c3 = New-GuideCard 'Everywhere' $every $rx 50 $cw
    $c4 = New-GuideCard 'jaxe keys' $jk $rx ($c3.Bottom + 8) $cw
    $c5 = New-GuideCard 'Launcher hotkeys' $lk $rx ($c4.Bottom + 8) $cw
    $d.Controls.AddRange(@($c1, $c2, $c3, $c4, $c5))
    $script:gdCols = @(@($c1, $c2), @($c3, $c4, $c5))
    $gdDb = [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance')
    foreach ($gdCtl in $d, $c1, $c2, $c3, $c4, $c5) { $gdDb.SetValue($gdCtl, $true, $null) }
    $close = New-Object Windows.Forms.Button -Property @{ Text = (TL 'ui.close' 'Close'); Size = (New-Object Drawing.Size(100, 32)); Location = (New-Object Drawing.Point(764, 626)); Anchor = 'Bottom, Right'; FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; DialogResult = 'Cancel' }
    $close.FlatAppearance.MouseOverBackColor = $Red; Set-HoverBorder $close
    $open = New-Object Windows.Forms.Button -Property @{ Text = (TL 'ctl.open' 'Open bindings.ini'); Size = (New-Object Drawing.Size(156, 32)); Location = (New-Object Drawing.Point(600, 626)); Anchor = 'Bottom, Right'; FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
    $open.FlatAppearance.MouseOverBackColor = $Red; Set-HoverBorder $open
    $open.Add_Click({
        $bp = Join-Path $Bin 'bindings.ini'
        if (Test-Path -LiteralPath $bp) { Start-Process -FilePath 'notepad.exe' -ArgumentList "`"$bp`"" }
        else { Show-Msg (TL 'ctl.noBindings' "bindings.ini has not been made yet. It appears in the bin folder once you change a key in the game (F10 > Controls) or after the game's first start with this version.") | Out-Null }
    })
    $d.Controls.AddRange(@($open, $close))
    $d.CancelButton = $close
    $d.Add_Resize({ Set-GuideLayout $this })
    $d.Add_Shown({ Set-GuideLayout $this })
    Set-GuideLayout $d
    $d.Add_Shown({ try { $v = 1; foreach ($a in 20, 19) { [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($this.Handle, $a, [ref]$v, 4) } } catch { } })
    try { [void]$d.ShowDialog($f) } finally {
        $d.Dispose()
        foreach ($gn in 'gdFont', 'gdBold', 'gdHead') { try { (Get-Variable -Name $gn -Scope Script).Value.Dispose() } catch { } }
        foreach ($gn in 'gdCols', 'gdNote', 'gdScale') { Remove-Variable -Name $gn -Scope Script -ErrorAction SilentlyContinue }
    }
}
# ---- ? Switches: every JAXE_ switch the launcher knows, its stock default and the value the next launch sets ----
function Get-SwitchEnv($swSettings) {
    try { (Get-Launch $hw $swSettings).Env } catch { [ordered]@{} }
}
function Update-SwitchActive {
    Read-Form
    $swAct = Get-SwitchEnv $s
    foreach ($swIt in $script:swLv.Items) {
        $swN = [string]$swIt.Tag.Name
        $swIt.SubItems[2].Text = if ($swAct.Contains($swN)) { [string]$swAct[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
    }
    $script:swLv.Invalidate()
}
function Add-SwitchToExtra {
    $swPick = $script:swLv.SelectedItems
    if ($swPick.Count -eq 0) { $script:swStatus.Text = (TL 'sw.pickFirst' 'Pick a switch in the list first.'); return }
    $swName = [string]$swPick[0].Tag.Name
    $swNew = $script:swVal.Text.Trim()
    if ($swNew -match ';') { $script:swStatus.Text = (TL 'sw.semi' 'A value cannot contain a semicolon.'); return }
    # An earlier entry of the same switch is replaced; the others stay (entries are separated by ';').
    $swKeep = @(([string]$xt.Text -split ';') | ForEach-Object { $_.Trim() } | Where-Object { $_ -and $_ -notmatch ('^' + [regex]::Escape($swName) + '=') })
    $xt.Text = (@($swKeep) + "$swName=$swNew") -join ';'
    Update-SwitchActive
    $script:swStatus.Text = (TL 'sw.added' 'Added {0}={1} to Advanced switches.') -f $swName, $swNew
}
# The last column takes whatever width the first three leave (185 + 105 + 115 and a little slack).
function Set-SwitchColumns {
    if (-not $script:swLv -or $script:swLv.Columns.Count -lt 4) { return }
    $script:swLv.Columns[3].Width = [math]::Max(200, $script:swLv.ClientSize.Width - 410)
}
function Show-SwitchesGuide {
    $script:swFont = New-Object Drawing.Font('Segoe UI', 8.5)
    $script:swBold = New-Object Drawing.Font('Segoe UI Semibold', 8.5)
    Read-Form
    $swStk = [ordered]@{}; foreach ($swK in $Defaults.Keys) { $swStk[$swK] = $Defaults[$swK] }
    $swStk.GameDir = $s.GameDir
    $script:swStockEnv = Get-SwitchEnv $swStk
    $swAct = Get-SwitchEnv $s
    # A switch the launcher never sets shows the stock default below instead of '(not set)'.
    $script:swFallback = @{ JAXE_OWNED_SLAB = '0' }
    # Rows that apply to this PC's graphics card are drawn in the accent colour.
    $swHwSet = @{}
    if ($hw.Gen -eq 'RDNA3') { $swHwSet['JAXE_OWNED_SLAB'] = $true }
    if ($hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA4') { $swHwSet['JAXE_HEAP_FIRST_LANE'] = $true; $swHwSet['JAXE_MESH_COUNTS'] = $true }
    if ($hw.VramGB -lt 12) { $swHwSet['JAXE_LOAD_RESET'] = $true }
    # Name, an example value, what it does (the values and effects are the ones the launcher itself sets).
    $swRows = @(
        ,@('JAXE_FRAME_RATE', '60', 'Frame-rate cap. 0 = uncapped; 30 runs the game at its own 30 so frame generation can show 60. Higher caps cost GPU time.')
        ,@('JAXE_RESOLUTION', '2560x1440', 'Size the picture and HUD render at (WxH). Unset = the game''s own size (4K on Series X). Lower is faster.')
        ,@('JAXE_UPSCALER', 'fsr', 'Our upscaler: fsr, xess or off. Frame generation needs fsr or xess.')
        ,@('JAXE_UPSCALER_SCALE', '0.6667', 'Render scale: 1.0 native, 0.77 Ultra Quality, 0.6667 Quality, 0.58 Balanced, 0.5 Performance, 0.3333 Ultra Performance. Lower = faster, softer.')
        ,@('JAXE_FSR_VERSION', '3.1', 'Forces the FSR version (upscaler and frame generation). Unset = the newest the driver offers.')
        ,@('JAXE_FRAME_GENERATION', '2x', 'Frame generation multiplier, used with JAXE_FRAME_GENERATOR. Smoother motion, not faster game speed; use from about 40 real fps.')
        ,@('JAXE_FRAME_GENERATOR', 'fsr', 'Which frame generator: fsr or dlss (Apex ANR FG goes through dlss).')
        ,@('JAXE_FSR_FG_VERSION', '3.1', 'FSR frame-generation version; 3.1 is used on cards other than the RX 9000 series.')
        ,@('JAXE_XESS_FG', '2', 'XeSS frame generation count (2, 3 or 4).')
        ,@('JAXE_ANTILAG2', '1', 'AMD Anti-Lag 2: less input lag. Works with FSR 2x frame generation or none; not with XeSS or OptiScaler frame generation.')
        ,@('JAXE_REFLEX', 'off', 'Reflex switch. The launcher sets it off for Apex ANR FG (through OptiScaler it held every frame about 200 ms).')
        ,@('JAXE_EVEN_PACING', '1', 'Begins frames evenly with frame generation, so a frame begun early to catch up does not show as judder.')
        ,@('JAXE_DISPLAY_MODE', 'borderless', 'Window mode: borderless, fullscreen or windowed.')
        ,@('JAXE_BORDERLESS', '1', '1 forces borderless over the game''s own setting; 0 for Windowed. Alt+Enter still switches in game.')
        ,@('JAXE_BORDERLESS_SHORT', '1', 'Window 1 px short (the No Signal fix for 240Hz+ DSC monitors). A little less smooth; the taskbar can show.')
        ,@('JAXE_NO_TEARING', '1', 'No-tearing mode used with the No Signal fix: keeps Windows composing the screen.')
        ,@('JAXE_CONTROLS', 'mnk', 'Input: auto, mnk (mouse and keyboard) or pad (controller).')
        ,@('JAXE_MNK', '0', '0 turns the native mouse and keyboard off (Controller only).')
        ,@('JAXE_PROMPTS', 'keys', 'Button icons: keys, playstation or xbox.')
        ,@('JAXE_FIRST_PERSON', 'on', 'Turns the first-person view on (F7 toggles it in game).')
        ,@('JAXE_HDR', '1', 'HDR10 output. Needs Windows HDR on for the monitor, else the picture stays SDR.')
        ,@('JAXE_HDR_PAPER_WHITE', '200', 'Brightness of SDR menus and HUD in nits while HDR is on.')
        ,@('JAXE_STREAM_AUTO', '1', 'The game manages the streamed-memory pool by the card''s memory, down to JAXE_STREAM_FLOOR_MB only while the card fills.')
        ,@('JAXE_STREAM_FLOOR_MB', '3600', 'Floor of that automatic pool (3600 Series X, 2000 Series S). Too low leaves ground and trees missing.')
        ,@('JAXE_CARD_BUDGET_MB', '7000', 'Testing: runs the game as if the card''s memory budget were this many MB (an 8 GB card''s is about 7000).')
        ,@('JAXE_SHADER_OPT', '200959', 'Faster shader translation options (native 16-bit, plain multiply, exact min/max and half rounding). A change may rebuild shaders once.')
        ,@('JAXE_FEED_DIRECT', '1', 'Graphics heap fed straight from title memory: about +17 % fps on an RX 9070 XT.')
        ,@('JAXE_PIPELINE_SMOOTH', '1', 'Smooth shader compiles in play (Compile: Smooth): pipelines met for the first time stall the frame less.')
        ,@('JAXE_PRELOAD_THREADS', 'medium', 'Shader build threads: low, medium or max. Fewer helps when a compile crashes (amdxc64) or CPU and RAM are tight.')
        ,@('JAXE_LOAD_RESET', '0', '0 turns off the automatic frame reset after loads (the launcher sets it on cards under 12 GB).')
        ,@('JAXE_HEAP_FIRST_LANE', '1', 'AMD crash fix, part 1: descriptor heap indices read as one value per wave. 0 forces it off.')
        ,@('JAXE_MESH_COUNTS', 'exact', 'AMD crash fix, part 2: mesh programs declare the counts they really write.')
        ,@('JAXE_OWNED_SLAB', '1', 'Disables placing GPU-owned copies into shared heaps to prevent world-load GPU hangs on AMD RX 7000 (RDNA 3) cards.')
        ,@('JAXE_D3D12_DRED', '1', 'Crash data: records GPU crash details. Costs frame rate (about 13 % measured elsewhere); use only to catch a crash.')
        ,@('JAXE_PERF_OVERLAY', '1', 'F9 performance panel on at start.')
        ,@('JAXE_NO_MODS', '1', '1 loads no mods from the mods folder.')
        ,@('JAXE_OWNED_ADDONS', '0', '0 = Standard edition: no Ultimate upgrade or add-on pack content.')
        ,@('JAXE_COOP', 'standby', 'Two-player co-op (experimental) loaded and waiting; host or join with F6, LAN or VPN.')
        ,@('JAXE_VIGNETTE', 'on', 'Brings back the game''s darkened screen edges (off by default).')
        ,@('JAXE_DOF', 'on', 'Keeps the title''s depth of field (off by default); a few programs translate again once.')
        ,@('JAXE_THEME', 'red', 'Dark look for the game''s F9 / F10 overlays (set by the Red, Santos and Gold themes).')
    )
    $d = New-Object Windows.Forms.Form -Property @{ Text = (TL 'sw.title' 'Switches - JAXE_ reference'); FormBorderStyle = 'Sizable'; MaximizeBox = $true; MinimizeBox = $false; ShowInTaskbar = $false; StartPosition = 'CenterParent'; MinimumSize = (New-Object Drawing.Size(880, 600)); ClientSize = (New-Object Drawing.Size(1020, 702)); BackColor = $Bg; ForeColor = $Text; Font = $fBase; KeyPreview = $true }
    if ($f -and $f.Icon) { $d.Icon = $f.Icon }
    $swNote = New-Lbl (TL 'sw.note' "Advanced switches are KEY=value pairs separated by ';' (JAXE_ names only), applied last over everything else. Stock = what the launcher sets with every choice at its default; Active = what the next launch sets with your choices (a different value shows in the accent colour). Pick a row, edit the value, then Insert Switch.") 16 10 988 48 $Muted $script:swFont
    $swNote.AutoSize = $false; $swNote.Anchor = 'Top, Left, Right'
    $d.Controls.Add($swNote)
    $script:swLv = New-Object Windows.Forms.ListView -Property @{ View = 'Details'; FullRowSelect = $true; HideSelection = $false; MultiSelect = $false; OwnerDraw = $true; BorderStyle = 'None'; BackColor = $Card; ForeColor = $Text; Font = $script:swFont; HeaderStyle = 'Nonclickable'; Location = (New-Object Drawing.Point(16, 64)); Size = (New-Object Drawing.Size(988, 440)); Anchor = 'Top, Bottom, Left, Right'; TabStop = $true }
    $swIl = New-Object Windows.Forms.ImageList
    $swIl.ImageSize = New-Object Drawing.Size(1, 22)
    $script:swLv.SmallImageList = $swIl
    [void]$script:swLv.Columns.Add((TL 'sw.colName' 'Switch Name'), 185)
    [void]$script:swLv.Columns.Add((TL 'sw.colStock' 'Stock Default'), 105)
    [void]$script:swLv.Columns.Add((TL 'sw.colActive' 'Current Active Value'), 115)
    [void]$script:swLv.Columns.Add((TL 'sw.colDesc' 'What It Does / Performance Impact'), 578)
    foreach ($swR in $swRows) {
        $swN = [string]$swR[0]
        $swDescT = TL ('sw.' + $swN) ([string]$swR[2])
        $swIt = New-Object Windows.Forms.ListViewItem -ArgumentList $swN
        $swS = if ($script:swStockEnv.Contains($swN)) { [string]$script:swStockEnv[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
        $swA = if ($swAct.Contains($swN)) { [string]$swAct[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
        [void]$swIt.SubItems.Add($swS); [void]$swIt.SubItems.Add($swA); [void]$swIt.SubItems.Add($swDescT)
        $swIt.Tag = [pscustomobject]@{ Name = $swN; Example = [string]$swR[1]; Desc = $swDescT; Hw = [bool]$swHwSet.ContainsKey($swN) }
        [void]$script:swLv.Items.Add($swIt)
    }
    $script:swLv.Add_DrawColumnHeader({
        param($o, $ev)
        $ev.Graphics.FillRectangle($script:brPanel, $ev.Bounds)
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $ev.Header.Text, $script:swBold, (New-Object Drawing.Rectangle(($ev.Bounds.X + 6), $ev.Bounds.Y, ($ev.Bounds.Width - 8), $ev.Bounds.Height)), $Text, [Windows.Forms.TextFormatFlags]'Left, VerticalCenter, NoPadding, EndEllipsis')
    })
    $script:swLv.Add_DrawItem({ param($o, $ev) $ev.DrawDefault = $false })
    $script:swLv.Add_DrawSubItem({
        param($o, $ev)
        $swSel = $ev.Item.Selected
        $swBr = New-Object Drawing.SolidBrush $(if ($swSel) { $Red } else { $Card })
        try { $ev.Graphics.FillRectangle($swBr, $ev.Bounds) } finally { $swBr.Dispose() }
        $swCol = $Muted; $swFnt = $script:swFont
        if ($ev.ColumnIndex -eq 0) { $swCol = if ($ev.Item.Tag.Hw) { $Red } else { $Text }; $swFnt = $script:swBold }
        elseif ($ev.ColumnIndex -eq 2) {
            $swFnt = $script:swBold
            $swCol = if ($ev.SubItem.Text -ne $ev.Item.SubItems[1].Text) { $Red } else { $Text }
        }
        if ($swSel) { $swCol = $PlayFg }
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $ev.SubItem.Text, $swFnt, (New-Object Drawing.Rectangle(($ev.Bounds.X + 6), $ev.Bounds.Y, ($ev.Bounds.Width - 8), $ev.Bounds.Height)), $swCol, [Windows.Forms.TextFormatFlags]'Left, VerticalCenter, NoPadding, EndEllipsis')
        if (-not $swSel) {
            $swPen = New-Object Drawing.Pen($Line, 1)
            try { $ev.Graphics.DrawLine($swPen, $ev.Bounds.X, ($ev.Bounds.Bottom - 1), $ev.Bounds.Right, ($ev.Bounds.Bottom - 1)) } finally { $swPen.Dispose() }
        }
    })
    $d.Controls.Add($script:swLv)
    Set-SwitchColumns
    $script:swLv.Add_Resize({ Set-SwitchColumns })
    $d.Add_Shown({ Set-SwitchColumns })
    $swCard = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(16, 512)); Size = (New-Object Drawing.Size(988, 64)); Anchor = 'Bottom, Left, Right'; BackColor = $Card }
    Add-CardBorder $swCard
    $script:swDesc = New-Lbl (TL 'sw.pick' 'Pick a switch above to see what it does.') 12 8 964 48 $Text $script:swFont
    $script:swDesc.AutoSize = $false; $script:swDesc.Anchor = 'Top, Bottom, Left, Right'
    $swCard.Controls.Add($script:swDesc)
    $d.Controls.Add($swCard)
    $swValLbl = New-Lbl (TL 'sw.value' 'Value') 16 597 44 20 $Muted $script:swFont
    $swValLbl.Anchor = 'Bottom, Left'
    $d.Controls.Add($swValLbl)
    $script:swVal = New-Object Windows.Forms.TextBox -Property @{ Location = (New-Object Drawing.Point(64, 592)); Size = (New-Object Drawing.Size(260, 26)); Anchor = 'Bottom, Left'; BackColor = $Panel; ForeColor = $Text; BorderStyle = 'FixedSingle'; Font = $script:swFont }
    $d.Controls.Add($script:swVal)
    $swIns = New-Object Windows.Forms.Button -Property @{ Text = (TL 'sw.insert' 'Insert Switch'); Size = (New-Object Drawing.Size(130, 30)); Location = (New-Object Drawing.Point(336, 590)); Anchor = 'Bottom, Left'; FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
    $swIns.FlatAppearance.MouseOverBackColor = $Red; Set-HoverBorder $swIns
    $swIns.Add_Click({ Add-SwitchToExtra })
    $d.Controls.Add($swIns)
    $script:swStatus = New-Lbl (TL 'sw.status' 'Double-click a row, or press Insert Switch, to add it to Advanced switches.') 16 643 876 20 $Muted $script:swFont
    $script:swStatus.AutoSize = $false; $script:swStatus.AutoEllipsis = $true; $script:swStatus.Anchor = 'Bottom, Left, Right'
    $d.Controls.Add($script:swStatus)
    $swVrTxt = if ($hw.VramGB) { "$($hw.VramGB) GB VRAM" } else { (TL 'sw.vramUnknown' 'VRAM unknown') }
    $swGenTxt = if ($hw.Gen) { [string]$hw.Gen } else { (TL 'sw.genUnknown' 'unknown generation') }
    $swHwTxt = if ($swHwSet.Count -gt 0) { (TL 'sw.hwYes' 'Switches in the accent colour apply to your hardware: {0} ({1}, {2}).') -f @($hw.Gpu, $swGenTxt, $swVrTxt) } else { (TL 'sw.hwNo' 'No GPU-specific switches apply to your hardware: {0} ({1}, {2}).') -f @($hw.Gpu, $swGenTxt, $swVrTxt) }
    $swHwNote = New-Lbl $swHwTxt 16 668 988 18 $Muted $script:swFont
    $swHwNote.AutoSize = $false; $swHwNote.AutoEllipsis = $true; $swHwNote.Anchor = 'Bottom, Left, Right'
    $d.Controls.Add($swHwNote)
    $script:swLv.Add_SelectedIndexChanged({
        if ($script:swLv.SelectedItems.Count -eq 0) { return }
        $swT = $script:swLv.SelectedItems[0].Tag
        $swNow = $script:swLv.SelectedItems[0].SubItems[2].Text
        $script:swDesc.Text = $swT.Name + '  -  ' + $swT.Desc
        $script:swVal.Text = if ($swNow -ne '(not set)') { $swNow } else { $swT.Example }
    })
    $script:swLv.Add_DoubleClick({ Add-SwitchToExtra })
    $swClose = New-Object Windows.Forms.Button -Property @{ Text = (TL 'ui.close' 'Close'); Size = (New-Object Drawing.Size(100, 32)); Location = (New-Object Drawing.Point(904, 636)); Anchor = 'Bottom, Right'; FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; DialogResult = 'Cancel' }
    $swClose.FlatAppearance.MouseOverBackColor = $Red; Set-HoverBorder $swClose
    $d.Controls.Add($swClose)
    $d.CancelButton = $swClose
    $d.Add_Shown({ try { $v = 1; foreach ($a in 20, 19) { [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($this.Handle, $a, [ref]$v, 4) } } catch { } })
    try { [void]$d.ShowDialog($f) } finally {
        $d.Dispose()
        foreach ($swVn in 'swFont', 'swBold') { try { (Get-Variable -Name $swVn -Scope Script).Value.Dispose() } catch { } }
        foreach ($swVn in 'swLv', 'swVal', 'swDesc', 'swStatus', 'swStockEnv', 'swFallback') { Remove-Variable -Name $swVn -Scope Script -ErrorAction SilentlyContinue }
    }
}
$resetBtns = @()
foreach ($rp in $pGr, $pDe, $pSy) {
    $rb = New-Object Windows.Forms.Button -Property @{ Text = 'Reset tab'; Size = (New-Object Drawing.Size(96, 26)); Location = (New-Object Drawing.Point(592, 22)); Anchor = 'Top, Right'; FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Muted; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; Tag = $rp }
    $rb.FlatAppearance.BorderSize = 1; $rb.FlatAppearance.BorderColor = $Line; $rb.FlatAppearance.MouseOverBackColor = $Panel
    $rb.Add_Click({ Reset-Tab $this.Tag })
    Reg-T $rb 'btn.resetTab'
    $rp.Controls.Add($rb); $resetBtns += $rb
}
$ctlBtn = New-Object Windows.Forms.Button -Property @{ Text = '? Controls'; Size = (New-Object Drawing.Size(96, 28)); Location = (New-Object Drawing.Point(488, 21)); Anchor = 'Top, Right'; FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; TabStop = $false }
$ctlBtn.FlatAppearance.MouseOverBackColor = $Panel; Set-HoverBorder $ctlBtn
Reg-T $ctlBtn 'btn.controls'
$ctlBtn.Add_Click({ Show-ControlsGuide })
$pSy.Controls.Add($ctlBtn)
$swBtn = New-Object Windows.Forms.Button -Property @{ Text = (([string][char]0x2699) + ' Switches'); Size = (New-Object Drawing.Size(108, 28)); Location = (New-Object Drawing.Point(372, 21)); Anchor = 'Top, Right'; FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; TabStop = $false }
$swBtn.FlatAppearance.MouseOverBackColor = $Panel; Set-HoverBorder $swBtn
Reg-T $swBtn 'btn.switches' $null (([string][char]0x2699) + ' ')
$swBtn.Add_Click({ Show-SwitchesGuide })
$pSy.Controls.Add($swBtn)

# ---- Changelog ----
$pgLog = New-Page 'Changelog' 'Custom launcher upgrades compared to stock jaxe'
$logCard = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, 126)); Size = (New-Object Drawing.Size(656, 442)); BackColor = $Card; Anchor = 'Top, Left, Right' }
$logText = New-Object Windows.Forms.TextBox -Property @{ Location = (New-Object Drawing.Point(18, 16)); Size = (New-Object Drawing.Size(620, 448)); Multiline = $true; ReadOnly = $true; ScrollBars = 'Vertical'; BorderStyle = 'None'; BackColor = $Card; ForeColor = $Text; Font = $fBase; TabStop = $false }
$script:logMods = (@'
CUSTOM LAUNCHER EDITION (VS. STOCK JAXE)
------------------------------------------------------------

1. Themes and colours
   - Seven themes on System > Theme: Purple (sunset gold-orange accent with bottom-right palm tree silhouettes), Red (crimson with subtle carbon weave), Midnight (slate navy & electric cyan with micro-dot grid), Santos (graphite & emerald green with side-framed Los Santos skyline silhouettes), Gold (obsidian & luxury gold with tiled watermark pattern), Synth (outrun plum & neon rose-magenta with retro grid lines), and Slate (clean neutral studio grey with cool silver accents).
   - Live instant switching repaints the entire window, sliders, cards, backgrounds, top accent bar, and Windows 11 title bar in a single locked frame with zero restart.
   - Red, Santos, and Gold sync the in-game F9/F10 overlays to dark mode (JAXE_THEME=red), and every theme exports JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).
   - UI scale on System: Auto or 75%-150% scales fonts, row heights, sidebar, cards and buttons for 1080p, 1440p or 4K screens. Optional Auto-hide help bar (default Off) shows the bottom help bar only while the pointer is over a setting.
   - Maximum-quality indicators: the {STAR} Ultra - Maxed PC profile card on Play, plus {STAR} marks on the max-quality choices in Graphics and Detail.
   - jaxe+ title and sidebar logo in the theme accent colour, and custom dark scrollbars on every page that follow the theme.
   - GPU-aware Switches: the gear Switches guide highlights the JAXE_ switches that matter for your detected GPU.
   - Copy Launch Info on Tools copies your detected GPU/VRAM, active profile, resolution, upscaler and JAXE_ switches to the clipboard for troubleshooting.
   - Eleven languages on System > Language, listed with bilingual names such as Espa{NTILDE}ol (Spanish): {LANGS}. A pick re-texts the whole launcher at once, no restart.

2. Responsive Layout, Scaling & Window Memory
   - Pages center horizontally up to 1000 px max width; fonts scale up to 1.20x and controls widen from 420 to 540 px as the window grows.
   - Bottom bar (92 -> 62 px) and PLAY - F5 button (56 -> 40 px) gradually slim when maximized for extra vertical room, while the help panel grows dynamically (up to 260 px) so long descriptions never clip.
   - Double-buffered window with ResizeEnd layout updates for smooth dragging, plus winpos.json persistence for window size, position, and maximized state.

3. Global Cross-Tab Search
   - Sidebar search box (Ctrl+F) with autocomplete suggests setting names and filters Graphics, Detail, and System together on a unified Search results view with [Graphics], [Detail], and [System] tags and live controls.
   - Clearing the box, clicking x, or pressing Esc exits search and restores your previous tab.

4. Custom Sliders & Restored Upscaler Scales
   - Custom theme-matched sliders on Detail for Sharpening (0% Off to 100% in 10% steps) and Exposure (-1.00 to +1.00 EV in 0.25 steps), each with a Profile toggle button.
   - Restored Ultra Quality (0.77x) and Ultra Performance (0.33x) to Upscale quality and launch scaling, plus expanded FSR/upscaler ratio tooltips.

5. Modified-Setting Tracking & Per-Tab Reset
   - Changed settings show an accent dot and tinted label, with live modified counts on Graphics, Detail, and System tabs plus a [n custom tweaks] badge in the launch bar.
   - Top-right Reset tab buttons revert only that tab's settings back to default after confirmation.

6. Play Tab Upgrades, Custom Profile Slots & Auto-Backups
   - Expanded {STAR} Ultra - Maxed PC, High End - Series X and Low End - Series S preset cards, live shader cache size (GB) & active mod counter on the hardware card, and quick-open buttons for Game Folder and Saves/Data.
   - Two persistent custom profile slots (Slot 1 & Slot 2 saved in profiles.json) for 1-click full-setup switching.
   - Automatic rolling save backups (data\<title id>\auto-backups\, keeping the 3 newest copies) before every launch.

7. Keyboard Shortcuts, ? Controls & Switches References
   - PLAY - F5 launch button; 1-6 (or NumPad 1-6) jump to tabs; Ctrl+Tab cycles tabs; F5 or Ctrl+Enter launches; Esc leaves text boxes or clears search.
   - ? Controls button on System opens a theme-matched v2026.12.09.2 keyboard, mouse, jaxe key, and launcher hotkey guide with a 1-click Open bindings.ini button.
   - The gear Switches button on System lists every JAXE_ switch the launcher knows with its stock default, its value for the next launch and what it does; Insert Switch adds it to Advanced switches. The Advanced switches box also suggests switch names for the first entry.

8. Dual-View Changelog & Tools Polish
   - Toggle between Launcher Mods and Official Release notes (local or fetched from the project repo with offline fallback).
   - Wider 176 x 42 Tools buttons so long labels never clip, plus full bottom scroll padding clear of the launch bar.
'@ -replace '\{STAR\}', [string][char]0x2605 -replace '\{NTILDE\}', [string][char]0xF1 -replace '\{LANGS\}', (@($LangShow.Keys) -join ', ') -replace "`r?`n", "`r`n")
$script:logModsEn = $script:logMods
function Get-LogMods {
    $lt = TL 'log.mods' $script:logModsEn
    if ($lt -eq $script:logModsEn) { return $lt }
    return ($lt -replace "`r?`n", "`r`n")
}
$script:logMode = 'mods'
$logText.Text = (Get-LogMods)
# Clip box: the textbox is one scrollbar-width wider than the box, so its native (white) bar falls outside; a themed bar replaces it.
$logClip = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(18, 16)); Size = (New-Object Drawing.Size(604, 448)); BackColor = $Card }
$logText.Location = New-Object Drawing.Point(0, 0)
$logClip.Controls.Add($logText)
$logCard.Controls.Add($logClip)
Add-CardBorder $logCard
$pgLog.Controls.Add($logCard)

# Changelog views: Launcher Mods (default) and Official Release (read once, then kept in memory).
$script:relText = $null
function Get-ReleaseNotes {
    if ($script:relText) { return $script:relText }
    foreach ($fn in 'RELEASE.md', 'RELEASE_NOTES.md', 'release-notes.md', 'release-notes.txt', 'RELEASE.txt', 'CHANGELOG.md', 'changelog.txt') {
        $lp = Join-Path $Root $fn
        if (Test-Path -LiteralPath $lp -PathType Leaf) {
            try {
                $txt = (Get-Content -LiteralPath $lp -Raw -ErrorAction Stop).Trim()
                if ($txt) { $script:relText = "OFFICIAL RELEASE NOTES ($fn)`r`n`r`n" + ($txt -replace "`r?`n", "`r`n"); return $script:relText }
            } catch { }
        }
    }
    try {
        $r = Invoke-RestMethod "https://api.github.com/repos/$MirrorRepo/releases/latest" -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 10
        $head = "OFFICIAL RELEASE: $(if ($r.name) { $r.name } else { $r.tag_name })"
        if ($r.tag_name -and $r.name -ne $r.tag_name) { $head += "  ($($r.tag_name))" }
        $day = ''; try { if ($r.published_at) { $day = ([datetime]$r.published_at).ToString('yyyy-MM-dd') } } catch { }
        if ($day) { $head += "`r`nPublished: $day" }
        $body = "$($r.body)".Trim()
        if (-not $body) { $body = 'This release has no notes.' }
        $script:relText = $head + "`r`n`r`n" + ($body -replace "`r?`n", "`r`n")
        return $script:relText
    } catch {
        return "Official release notes are not available right now (offline?).`r`n`r`nInstalled version: $(if ($Version) { $Version } else { 'unknown' })`r`nWhen you are online, click Official Release again, or use Tools > Check Updates.`r`n`r`n($($_.Exception.Message))"
    }
}
# Localized Official Release notes (Espanol, Portugues, Francais, Russian, Deutsch, Turkce, Chinese, Korean, Japanese). English is stacked too; a live release newer than the stacked ones is shown on top.
$script:relLoc = @{}
$script:relLoc['English'] = @'
OFFICIAL RELEASE: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Published: 2026-12-09

Download `jaxe-v2026.12.09.2.zip` and extract it over your install, or use Tools > Check Updates. Your settings, saves and logs are kept. **Shaders build once more** after this update: the launcher now asks before you play whether to compile them first (a few minutes on all CPU cores). Say Yes, or the first minutes in the world stutter while they build.

**Crash fixes**
- GPU freezes and "device removed" crashes after the world loaded (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): small GPU memory copies no longer share heaps by default. `JAXE_OWNED_SLAB=0` in Extra is not needed any more (`JAXE_OWNED_SLAB=1` turns it back on)
- A crash after about 30 minutes ("index out of bounds" while building descriptor tables)
- A draw whose vertex range wrapped past 4 billion is refused instead of reading a tiny range

**Picture**
- Native 4K and large ultrawide sizes: smeared textures and black tiles in the lower part of the screen fixed (large GPU dispatches now run in up to 8 parts). Render sizes up to about 4 million pixels (1440p, 3440x1440 with an upscaler) run as before, so their speed is unchanged
- Blue sparks on windows, cars and near water, and black flickering patches: the fast multiply option is no longer on by default

**Memory**
- Streaming memory Auto now uses the full streaming pool on 10 GB+ cards (the managed pool made textures blurry and late and could halve the frame rate). Cards under 10 GB keep their fixed pool
- Kept high-detail textures are capped by the card's size (128-512 MB), so video memory no longer creeps up over a long session

**Controls**
- The prompt for back, putting the phone down and holding for auto drive shows Backspace, not Ctrl (Ctrl does not press it in a vehicle)

**Launcher and F9 panel**
- On/Off switches all read Off, On in the same order
- F9 panel redraws twice a second with its text shapes reused (less frame time while it shows), asks for the card's memory once per refresh, and shows your RAM: sticks, type, speed and measured latency

**Performance** (RX 9070 XT, 1440p FSR Quality, Series X profile, same save, two runs each)
- 57.0 fps median against 56.6 for 09.1, 7.8 GB video memory against 7.9 GB

**Known**
- The mod menu costs frame time in the open world. If you get stutter or a car will not drive, turn it off in System > Mod menu
- Native 4K was not tested here (no 4K screen); please report how it looks

------------------------------------------------------------

OFFICIAL RELEASE: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Published: 2026-12-08

Download `jaxe-v2026.12.09.1.zip` and extract it over your install, or use Tools > Check Updates. Your settings, saves and logs are kept. **Shaders build once more** on the first start (new shader options); after that, starts are as fast as before.

**Performance** (RX 9070 XT, 1440p FSR Quality, Series X profile, same save, camera turning, three runs each)
- About **+17% fps** over 08.5: 56.4 fps median against 48.3; 5% lows 48.9 against 41.5
- Faster shader options on by default (native 16-bit math, plain multiply, exact min/max) and the graphics heap fed directly
- Less video memory: about 8.1 GB on a 16 GB card. With an 8 GB card's budget, the same scene ran at 56 fps with 7.7 GB
- 8 GB cards: small memory copies are grouped four to a heap (AMD drivers round each up to 256 KiB), small GPU copies go into shared heaps, and empty pool heaps are given back whenever the card goes over its budget
- Ray queries skip procedural geometry (fewer GPU instructions)

**Frame generation**
- Frames begin evenly with frame generation on: a late frame is no longer followed by a rushed one to catch up, which frame generation showed as judder

**Picture**
- Fewer stair-stepped dark outlines around trees and foliage against the sky
- Shadow tile classifiers read their tables with the right integer views

**Crash fixes**
- A shader whose size query the driver's optimizer merged wrongly (amdxc64 crash) is kept separate

**Mods**
- The old mod menu (Menyoo, which cost frame time) and the Sprint Everywhere script are removed from every install, also ones updated over older versions. A dxgi.dll you put in bin\ yourself stays
- The VISE mod menu stays on by default with three bundled scripts: Autosave, EarnedIt, Nap Mod

**Known**
- The mod menu costs frame time in the open world. If you get stutter or a car will not drive, turn it off in System > Mod menu
- Mouse micro-stutter when aiming through a scope
'@
$script:relLoc[$LangEs] = @'
NOVEDADES: VERSIÓN OFICIAL: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Publicado: 2026-12-09

Descarga `jaxe-v2026.12.09.2.zip` y extráelo sobre tu instalación, o usa Herramientas > Buscar actualizaciones. Tus ajustes, partidas y registros se conservan. **Los shaders se compilan una vez más** tras esta actualización: ahora el launcher pregunta antes de jugar si quieres compilarlos primero (unos minutos con todos los núcleos de la CPU). Di que sí, o los primeros minutos en el mundo irán con tirones mientras se compilan.

**Corrección de cierres inesperados**
- Congelaciones de la GPU y cierres «device removed» tras cargar el mundo (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): las copias pequeñas de memoria de la GPU ya no comparten heaps por defecto. `JAXE_OWNED_SLAB=0` en Extra ya no hace falta (`JAXE_OWNED_SLAB=1` lo vuelve a activar)
- Un cierre tras unos 30 minutos («index out of bounds» al construir las tablas de descriptores)
- Un draw cuyo rango de vértices desbordaba más allá de 4 mil millones se rechaza en lugar de leer un rango minúsculo

**Imagen**
- 4K nativo y tamaños ultrapanorámicos grandes: corregidas las texturas borrosas y las teselas negras en la parte inferior de la pantalla (los dispatches grandes de la GPU ahora se ejecutan en hasta 8 partes). Los tamaños de renderizado de hasta unos 4 millones de píxeles (1440p, 3440x1440 con un reescalador) funcionan como antes, así que su velocidad no cambia
- Chispas azules en ventanas, coches y cerca del agua, y manchas negras parpadeantes: la opción de multiplicación rápida ya no está activada por defecto

**Memoria**
- La memoria de streaming en Auto ahora usa todo el pool de streaming en tarjetas de 10 GB+ (el pool gestionado hacía las texturas borrosas y tardías y podía reducir los fps a la mitad). Las tarjetas de menos de 10 GB mantienen su pool fijo
- Las texturas de alto detalle conservadas están limitadas por el tamaño de la tarjeta (128-512 MB), así que la memoria de vídeo ya no crece poco a poco en sesiones largas

**Controles**
- El aviso para retroceder, bajar el teléfono y mantener para conducción automática muestra Backspace, no Ctrl (Ctrl no lo pulsa en un vehículo)

**Launcher y panel F9**
- Los interruptores On/Off se leen todos Off, On, en el mismo orden
- El panel F9 se redibuja dos veces por segundo reutilizando sus formas de texto (menos tiempo de fotograma mientras se muestra), pide la memoria de la tarjeta una vez por actualización y muestra tu RAM: módulos, tipo, velocidad y latencia medida

**Rendimiento** (RX 9070 XT, 1440p FSR Quality, perfil Series X, misma partida, dos pasadas cada uno)
- Mediana de 57,0 fps frente a 56,6 de 09.1, 7,8 GB de memoria de vídeo frente a 7,9 GB

**Conocido**
- El menú de mods cuesta tiempo de fotograma en el mundo abierto. Si notas tirones o un coche no arranca, desactívalo en Sistema > Menú de mods
- El 4K nativo no se probó aquí (no hay pantalla 4K); cuéntanos cómo se ve

------------------------------------------------------------

NOVEDADES: VERSIÓN OFICIAL: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Publicado: 2026-12-08

Descarga `jaxe-v2026.12.09.1.zip` y extráelo sobre tu instalación, o usa Herramientas > Buscar actualizaciones. Tus ajustes, partidas y registros se conservan. **Los shaders se compilan de nuevo una sola vez** en el primer inicio (nuevas opciones de shaders); después, los inicios son tan rápidos como antes.

**Rendimiento** (RX 9070 XT, 1440p FSR Quality, perfil Series X, misma partida, cámara girando, tres pasadas cada uno)
- Aproximadamente **+17 % de fps** respecto a 08.5: mediana de 56,4 fps frente a 48,3; mínimos del 5 % de 48,9 frente a 41,5
- Opciones de shaders más rápidas activadas por defecto (matemáticas nativas de 16 bits, multiplicación simple, mín./máx. exactos) y el heap de gráficos alimentado directamente
- Menos memoria de vídeo: unos 8,1 GB en una tarjeta de 16 GB. Con el presupuesto de una tarjeta de 8 GB, la misma escena funcionó a 56 fps con 7,7 GB
- Tarjetas de 8 GB: las copias pequeñas de memoria se agrupan de cuatro en cuatro en un heap (los drivers de AMD redondean cada una a 256 KiB), las copias pequeñas de GPU se colocan en heaps compartidos, y los heaps de pool vacíos se devuelven siempre que la tarjeta supera su presupuesto
- Las consultas de rayos (ray queries) omiten la geometría procedural (menos instrucciones de GPU)

**Generación de fotogramas**
- Los fotogramas empiezan de forma uniforme con la generación de fotogramas activada: a un fotograma tardío ya no le sigue uno apresurado para recuperar el tiempo, algo que la generación de fotogramas mostraba como tirones

**Imagen**
- Menos contornos oscuros escalonados alrededor de árboles y follaje contra el cielo
- Los clasificadores de teselas de sombras leen sus tablas con las vistas de enteros correctas

**Corrección de cierres inesperados**
- Un shader cuya consulta de tamaño el optimizador del driver fusionó de forma errónea (cierre de amdxc64) se mantiene separado

**Mods**
- El antiguo menú de mods (Menyoo, que costaba tiempo de fotograma) y el script Sprint Everywhere se eliminan de todas las instalaciones, también de las actualizadas sobre versiones anteriores. Un dxgi.dll que hayas puesto tú mismo en bin\ se conserva
- El menú de mods VISE sigue activado por defecto con tres scripts incluidos: Autosave, EarnedIt, Nap Mod

**Conocido**
- El menú de mods cuesta tiempo de fotograma en el mundo abierto. Si notas tirones o un coche no arranca, desactívalo en Sistema > Menú de mods
- Microtirones del ratón al apuntar con una mira telescópica
'@
$script:relLoc[$LangPt] = @'
NOVIDADES: VERSÃO OFICIAL: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Publicado: 2026-12-09

Baixe `jaxe-v2026.12.09.2.zip` e extraia sobre a sua instalação, ou use Ferramentas > Buscar atualizações. Seus ajustes, saves e logs são mantidos. **Os shaders são compilados mais uma vez** após esta atualização: agora o launcher pergunta antes de você jogar se quer compilá-los primeiro (alguns minutos usando todos os núcleos da CPU). Diga que sim, ou os primeiros minutos no mundo terão engasgos enquanto eles são compilados.

**Correções de travamentos**
- Congelamentos da GPU e travamentos «device removed» depois de carregar o mundo (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): as cópias pequenas de memória da GPU não compartilham mais heaps por padrão. `JAXE_OWNED_SLAB=0` em Extra não é mais necessário (`JAXE_OWNED_SLAB=1` o liga de novo)
- Um travamento após cerca de 30 minutos («index out of bounds» ao montar as tabelas de descritores)
- Um draw cujo intervalo de vértices estourava além de 4 bilhões é recusado em vez de ler um intervalo minúsculo

**Imagem**
- 4K nativo e tamanhos ultrawide grandes: corrigidas as texturas borradas e os blocos pretos na parte de baixo da tela (dispatches grandes da GPU agora rodam em até 8 partes). Tamanhos de renderização de até cerca de 4 milhões de pixels (1440p, 3440x1440 com upscaler) rodam como antes, então a velocidade deles não muda
- Faíscas azuis em janelas, carros e perto da água, e manchas pretas piscando: a opção de multiplicação rápida não vem mais ligada por padrão

**Memória**
- A memória de streaming em Auto agora usa o pool de streaming inteiro em placas de 10 GB+ (o pool gerenciado deixava as texturas borradas e atrasadas e podia cortar os fps pela metade). Placas abaixo de 10 GB mantêm o pool fixo
- Texturas de alto detalhe mantidas são limitadas pelo tamanho da placa (128-512 MB), então a memória de vídeo não vai mais subindo aos poucos numa sessão longa

**Controles**
- O aviso de voltar, guardar o celular e segurar para direção automática mostra Backspace, não Ctrl (Ctrl não aciona isso dentro de um veículo)

**Launcher e painel F9**
- Os interruptores On/Off agora aparecem todos como Off, On, na mesma ordem
- O painel F9 é redesenhado duas vezes por segundo reaproveitando suas formas de texto (menos tempo de quadro enquanto aparece), pede a memória da placa uma vez por atualização e mostra a sua RAM: módulos, tipo, velocidade e latência medida

**Desempenho** (RX 9070 XT, 1440p FSR Quality, perfil Series X, mesmo save, duas execuções cada)
- Mediana de 57,0 fps contra 56,6 da 09.1, 7,8 GB de memória de vídeo contra 7,9 GB

**Conhecido**
- O menu de mods custa tempo de quadro no mundo aberto. Se você tiver engasgos ou um carro não andar, desative-o em Sistema > Menu de mods
- O 4K nativo não foi testado aqui (sem tela 4K); conte como ele fica

------------------------------------------------------------

NOVIDADES: VERSÃO OFICIAL: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Publicado: 2026-12-08

Baixe `jaxe-v2026.12.09.1.zip` e extraia sobre a sua instalação, ou use Ferramentas > Buscar atualizações. Seus ajustes, saves e logs são mantidos. **Os shaders são compilados de novo uma única vez** na primeira inicialização (novas opções de shader); depois disso, as inicializações são tão rápidas quanto antes.

**Desempenho** (RX 9070 XT, 1440p FSR Quality, perfil Series X, mesmo save, câmera girando, três execuções cada)
- Cerca de **+17 % de fps** em relação à 08.5: mediana de 56,4 fps contra 48,3; mínimas de 5 % de 48,9 contra 41,5
- Opções de shader mais rápidas ativadas por padrão (matemática nativa de 16 bits, multiplicação simples, mín./máx. exatos) e o heap de gráficos alimentado diretamente
- Menos memória de vídeo: cerca de 8,1 GB em uma placa de 16 GB. Com o orçamento de uma placa de 8 GB, a mesma cena rodou a 56 fps usando 7,7 GB
- Placas de 8 GB: pequenas cópias de memória agrupadas de quatro em quatro em um heap (os drivers da AMD arredondam cada uma para 256 KiB), pequenas cópias de GPU colocadas em heaps compartilhados, e heaps de pool vazios devolvidos sempre que a placa ultrapassa o seu orçamento
- As consultas de raios (ray queries) ignoram a geometria procedural (menos instruções de GPU)

**Geração de quadros**
- Os quadros começam de forma uniforme com a geração de quadros ativada: um quadro atrasado não é mais seguido de outro apressado para compensar, o que a geração de quadros mostrava como engasgos

**Imagem**
- Menos contornos escuros serrilhados ao redor de árvores e folhagens contra o céu
- Os classificadores de tiles de sombra leem suas tabelas com as visões de inteiros corretas

**Correções de travamentos**
- Um shader cuja consulta de tamanho foi mesclada de forma errada pelo otimizador do driver (travamento do amdxc64) é mantido separado

**Mods**
- O antigo menu de mods (Menyoo, que custava tempo de quadro) e o script Sprint Everywhere são removidos de todas as instalações, inclusive das atualizadas sobre versões anteriores. Um dxgi.dll que você mesmo colocou em bin\ é mantido
- O menu de mods VISE continua ativado por padrão com três scripts incluídos: Autosave, EarnedIt, Nap Mod

**Conhecido**
- O menu de mods custa tempo de quadro no mundo aberto. Se você tiver engasgos ou um carro não andar, desative-o em Sistema > Menu de mods
- Micro-engasgos do mouse ao mirar com uma luneta
'@
$script:relLoc[$LangFr] = @'
NOUVEAUTÉS : VERSION OFFICIELLE : jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Publié : 2026-12-09

Téléchargez `jaxe-v2026.12.09.2.zip` et extrayez-le par-dessus votre installation, ou utilisez Outils > Rechercher des mises à jour. Vos réglages, sauvegardes et journaux sont conservés. **Les shaders sont recompilés une fois de plus** après cette mise à jour : le launcher demande désormais avant de jouer si vous voulez les compiler d'abord (quelques minutes sur tous les cœurs du processeur). Répondez Oui, sinon les premières minutes dans le monde saccadent pendant leur construction.

**Corrections de plantages**
- Gels du GPU et plantages « device removed » après le chargement du monde (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT) : les petites copies de mémoire GPU ne partagent plus de heaps par défaut. `JAXE_OWNED_SLAB=0` dans Extra n'est plus nécessaire (`JAXE_OWNED_SLAB=1` le réactive)
- Un plantage au bout d'environ 30 minutes (« index out of bounds » pendant la construction des tables de descripteurs)
- Un draw dont la plage de sommets dépassait 4 milliards est refusé au lieu de lire une plage minuscule

**Image**
- 4K natif et grandes tailles ultra-larges : textures étalées et tuiles noires dans le bas de l'écran corrigées (les grands dispatches GPU s'exécutent maintenant en jusqu'à 8 parties). Les tailles de rendu jusqu'à environ 4 millions de pixels (1440p, 3440x1440 avec un upscaler) tournent comme avant, leur vitesse est donc inchangée
- Étincelles bleues sur les fenêtres, les voitures et près de l'eau, et taches noires qui clignotent : l'option de multiplication rapide n'est plus activée par défaut

**Mémoire**
- La mémoire de streaming en Auto utilise désormais tout le pool de streaming sur les cartes 10 Go+ (le pool géré rendait les textures floues et tardives et pouvait diviser les fps par deux). Les cartes de moins de 10 Go gardent leur pool fixe
- Les textures haute définition conservées sont plafonnées selon la taille de la carte (128-512 Mo), la mémoire vidéo ne grimpe donc plus peu à peu au fil d'une longue session

**Commandes**
- L'invite pour revenir en arrière, ranger le téléphone et maintenir pour la conduite automatique affiche Backspace, pas Ctrl (Ctrl ne l'actionne pas dans un véhicule)

**Launcher et panneau F9**
- Les interrupteurs On/Off se lisent tous Off, On, dans le même ordre
- Le panneau F9 se redessine deux fois par seconde en réutilisant ses formes de texte (moins de temps de rendu pendant son affichage), demande la mémoire de la carte une fois par actualisation et affiche votre RAM : barrettes, type, vitesse et latence mesurée

**Performances** (RX 9070 XT, 1440p FSR Quality, profil Series X, même sauvegarde, deux essais chacun)
- Médiane de 57,0 fps contre 56,6 pour 09.1, 7,8 Go de mémoire vidéo contre 7,9 Go

**Connu**
- Le menu de mods coûte du temps de rendu dans le monde ouvert. Si vous constatez des saccades ou qu'une voiture refuse de rouler, désactivez-le dans Système > Menu de mods
- Le 4K natif n'a pas été testé ici (pas d'écran 4K) ; dites-nous ce que ça donne

------------------------------------------------------------

NOUVEAUTÉS : VERSION OFFICIELLE : jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Publié : 2026-12-08

Téléchargez `jaxe-v2026.12.09.1.zip` et extrayez-le par-dessus votre installation, ou utilisez Outils > Rechercher des mises à jour. Vos réglages, sauvegardes et journaux sont conservés. **Les shaders sont recompilés une seule fois** au premier démarrage (nouvelles options de shaders) ; ensuite, les démarrages sont aussi rapides qu'avant.

**Performances** (RX 9070 XT, 1440p FSR Quality, profil Series X, même sauvegarde, caméra en rotation, trois essais chacun)
- Environ **+17 % de fps** par rapport à 08.5 : médiane de 56,4 fps contre 48,3 ; creux à 5 % de 48,9 contre 41,5
- Options de shaders plus rapides activées par défaut (calcul natif en 16 bits, multiplication simple, min/max exacts) et le tas graphique alimenté directement
- Moins de mémoire vidéo : environ 8,1 Go sur une carte de 16 Go. Avec le budget d'une carte de 8 Go, la même scène a tourné à 56 fps avec 7,7 Go
- Cartes de 8 Go : les petites copies mémoire sont regroupées par quatre dans un tas (les pilotes AMD arrondissent chacune à 256 KiB), les petites copies GPU sont placées dans des tas partagés, et les tas de pool vides sont rendus dès que la carte dépasse son budget
- Les requêtes de rayons (ray queries) ignorent la géométrie procédurale (moins d'instructions GPU)

**Génération d'images**
- Les images démarrent de façon régulière avec la génération d'images activée : une image tardive n'est plus suivie d'une image précipitée pour rattraper le retard, ce que la génération d'images faisait apparaître comme des saccades

**Image**
- Moins de contours sombres en escalier autour des arbres et du feuillage face au ciel
- Les classificateurs de tuiles d'ombres lisent leurs tables avec les bonnes vues d'entiers

**Corrections de plantages**
- Un shader dont la requête de taille a été fusionnée à tort par l'optimiseur du pilote (plantage d'amdxc64) est maintenant isolé

**Mods**
- L'ancien menu de mods (Menyoo, qui coûtait du temps de rendu) et le script Sprint Everywhere sont supprimés de toutes les installations, y compris de celles mises à jour depuis d'anciennes versions. Un dxgi.dll que vous avez placé vous-même dans bin\ est conservé
- Le menu de mods VISE reste activé par défaut avec trois scripts fournis : Autosave, EarnedIt, Nap Mod

**Connu**
- Le menu de mods coûte du temps de rendu dans le monde ouvert. Si vous constatez des saccades ou qu'une voiture refuse de rouler, désactivez-le dans Système > Menu de mods
- Micro-saccades de la souris en visant avec une lunette
'@
$script:relLoc[$LangRu] = @'
ИЗМЕНЕНИЯ: ОФИЦИАЛЬНЫЙ РЕЛИЗ: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Опубликовано: 2026-12-09

Скачайте `jaxe-v2026.12.09.2.zip` и распакуйте его поверх своей установки или используйте Инструменты > Проверить обновления. Ваши настройки, сохранения и логи сохраняются. **Шейдеры пересоберутся ещё раз** после этого обновления: теперь лаунчер перед игрой спрашивает, скомпилировать ли их заранее (несколько минут на всех ядрах процессора). Согласитесь, иначе первые минуты в мире будут подвисать, пока шейдеры собираются.

**Исправления вылетов**
- Зависания GPU и вылеты «device removed» после загрузки мира (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): небольшие копии памяти GPU больше не делят heap по умолчанию. `JAXE_OWNED_SLAB=0` в Extra больше не нужен (`JAXE_OWNED_SLAB=1` включает это обратно)
- Вылет примерно через 30 минут («index out of bounds» при построении таблиц дескрипторов)
- Draw, у которого диапазон вершин переходил за 4 миллиарда, теперь отклоняется, а не читает крошечный диапазон

**Картинка**
- Нативное 4K и большие сверхширокие размеры: исправлены размазанные текстуры и чёрные плитки в нижней части экрана (большие dispatch на GPU теперь выполняются не более чем в 8 частей). Размеры рендера до примерно 4 миллионов пикселей (1440p, 3440x1440 с апскейлером) работают как раньше, их скорость не меняется
- Синие искры на окнах, машинах и у воды и чёрные мерцающие пятна: быстрый вариант умножения больше не включён по умолчанию

**Память**
- Память стриминга в режиме Auto теперь использует весь пул стриминга на картах от 10 ГБ (управляемый пул делал текстуры размытыми и запаздывающими и мог вдвое снижать частоту кадров). Карты менее 10 ГБ сохраняют фиксированный пул
- Сохраняемые текстуры высокой детализации ограничены размером карты (128-512 МБ), поэтому видеопамять больше не растёт понемногу за долгую сессию

**Управление**
- Подсказка для «назад», «убрать телефон» и удержания для автовождения показывает Backspace, а не Ctrl (Ctrl в транспорте её не нажимает)

**Лаунчер и панель F9**
- Все переключатели On/Off теперь идут в одном порядке: Off, On
- Панель F9 перерисовывается два раза в секунду с повторным использованием форм текста (меньше времени кадра, пока она показана), запрашивает память карты один раз за обновление и показывает вашу оперативную память: планки, тип, скорость и измеренную задержку

**Производительность** (RX 9070 XT, 1440p FSR Quality, профиль Series X, то же сохранение, по два прогона)
- Медиана 57,0 fps против 56,6 в 09.1, 7,8 ГБ видеопамяти против 7,9 ГБ

**Известные проблемы**
- Мод-меню отнимает время кадра в открытом мире. Если вы замечаете подвисания или машина не едет, выключите его в Система > Мод-меню
- Нативное 4K здесь не проверялось (нет 4K-экрана); расскажите, как оно выглядит

------------------------------------------------------------

ИЗМЕНЕНИЯ: ОФИЦИАЛЬНЫЙ РЕЛИЗ: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Опубликовано: 2026-12-08

Скачайте `jaxe-v2026.12.09.1.zip` и распакуйте его поверх своей установки или используйте Инструменты > Проверить обновления. Ваши настройки, сохранения и логи сохраняются. **Шейдеры один раз пересоберутся** при первом запуске (новые параметры шейдеров); после этого запуск такой же быстрый, как раньше.

**Производительность** (RX 9070 XT, 1440p FSR Quality, профиль Series X, то же сохранение, поворот камеры, по три прогона)
- Около **+17 % fps** по сравнению с 08.5: медиана 56,4 fps против 48,3, 5 % минимальных 48,9 против 41,5
- Более быстрые параметры шейдеров включены по умолчанию (нативная 16-битная математика, обычное умножение, точные min/max), а графическая куча питается напрямую
- Меньше видеопамяти: около 8,1 ГБ на карте на 16 ГБ. С бюджетом карты на 8 ГБ та же сцена шла на 56 fps при 7,7 ГБ
- Карты на 8 ГБ: мелкие копии памяти упаковываются по четыре в одну кучу (драйверы AMD округляют каждую до 256 KiB), мелкие копии GPU размещаются в общих кучах, а пустые кучи пула возвращаются, когда карта превышает свой бюджет
- Ray queries пропускают процедурную геометрию (меньше инструкций GPU)

**Генерация кадров**
- Кадры начинаются равномерно при включённой генерации кадров: за запоздавшим кадром больше не идёт спешно догоняющий, который генерация кадров показывала как рывок

**Картинка**
- Меньше ступенчатых тёмных контуров вокруг деревьев и листвы на фоне неба
- Классификаторы тайлов теней читают свои таблицы с правильными целочисленными представлениями

**Исправления вылетов**
- Шейдер, у которого запрос размера был ошибочно объединён оптимизатором драйвера (вылет amdxc64), теперь обрабатывается отдельно

**Моды**
- Старое мод-меню (Menyoo, оно отнимало время кадра) и скрипт Sprint Everywhere удалены из всех установок, в том числе обновлённых поверх старых версий. Ваш собственный dxgi.dll в bin\ остаётся
- Мод-меню VISE по умолчанию остаётся включённым, с тремя встроенными скриптами: Autosave, EarnedIt, Nap Mod

**Известные проблемы**
- Мод-меню отнимает время кадра в открытом мире. Если вы замечаете подвисания или машина не едет, выключите его в Система > Мод-меню
- Микроподвисания мыши при прицеливании через оптику
'@
$script:relLoc[$LangDe] = @'
ÄNDERUNGEN: OFFIZIELLER RELEASE: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Veröffentlicht: 2026-12-09

Lade `jaxe-v2026.12.09.2.zip` herunter und entpacke es über deine Installation, oder nutze Tools > Nach Updates suchen. Deine Einstellungen, Saves und Logs bleiben erhalten. **Shader werden nach diesem Update noch einmal gebaut**: Der Launcher fragt jetzt vor dem Spielen, ob du sie zuerst kompilieren willst (ein paar Minuten auf allen CPU-Kernen). Sag Ja, sonst ruckelt es in den ersten Minuten in der Welt, während sie gebaut werden.

**Absturzfixes**
- GPU-Hänger und „device removed“-Abstürze nach dem Laden der Welt (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): kleine GPU-Speicherkopien teilen sich standardmäßig keine Heaps mehr. `JAXE_OWNED_SLAB=0` in Extra ist nicht mehr nötig (`JAXE_OWNED_SLAB=1` schaltet es wieder ein)
- Ein Absturz nach etwa 30 Minuten („index out of bounds“ beim Aufbau der Descriptor-Tabellen)
- Ein Draw, dessen Vertex-Bereich über 4 Milliarden hinaus überlief, wird abgelehnt, statt einen winzigen Bereich zu lesen

**Bild**
- Natives 4K und große Ultrawide-Größen: verschmierte Texturen und schwarze Kacheln im unteren Bildschirmteil behoben (große GPU-Dispatches laufen jetzt in bis zu 8 Teilen). Render-Größen bis etwa 4 Millionen Pixel (1440p, 3440x1440 mit Upscaler) laufen wie bisher, ihre Geschwindigkeit ändert sich also nicht
- Blaue Funken an Fenstern, Autos und nahe Wasser sowie schwarze flackernde Flecken: Die schnelle Multiplikationsoption ist nicht mehr standardmäßig aktiv

**Speicher**
- Streaming-Speicher Auto nutzt jetzt auf Karten ab 10 GB den vollen Streaming-Pool (der verwaltete Pool machte Texturen unscharf und spät und konnte die Bildrate halbieren). Karten unter 10 GB behalten ihren festen Pool
- Behaltene hochdetaillierte Texturen sind durch die Kartengröße begrenzt (128-512 MB), sodass der Videospeicher über eine lange Sitzung nicht mehr schleichend wächst

**Steuerung**
- Die Eingabeaufforderung für Zurück, Telefon wegstecken und Halten für Autofahrt zeigt Backspace, nicht Ctrl (Ctrl drückt sie im Fahrzeug nicht)

**Launcher und F9-Panel**
- Die On/Off-Schalter lesen sich alle Off, On, in derselben Reihenfolge
- Das F9-Panel zeichnet sich zweimal pro Sekunde neu und verwendet seine Textformen wieder (weniger Frame-Zeit, solange es angezeigt wird), fragt den Kartenspeicher einmal pro Aktualisierung ab und zeigt deinen RAM: Module, Typ, Takt und gemessene Latenz

**Leistung** (RX 9070 XT, 1440p FSR Quality, Series X-Profil, gleicher Save, jeweils zwei Durchläufe)
- Median 57,0 fps gegenüber 56,6 bei 09.1, 7,8 GB Videospeicher gegenüber 7,9 GB

**Bekannt**
- Das Mod-Menü kostet in der offenen Welt Frame-Zeit. Wenn es ruckelt oder ein Auto nicht fährt, schalte es unter System > Mod-Menü aus
- Natives 4K wurde hier nicht getestet (kein 4K-Bildschirm); sag uns bitte, wie es aussieht

------------------------------------------------------------

ÄNDERUNGEN: OFFIZIELLER RELEASE: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Veröffentlicht: 2026-12-08

Lade `jaxe-v2026.12.09.1.zip` herunter und entpacke es über deine Installation, oder nutze Tools > Nach Updates suchen. Deine Einstellungen, Saves und Logs bleiben erhalten. **Shader werden beim ersten Start einmal neu gebaut** (neue Shader-Optionen); danach starten sie so schnell wie vorher.

**Leistung** (RX 9070 XT, 1440p FSR Quality, Series X-Profil, gleicher Save, Kameradrehung, jeweils drei Durchläufe)
- Etwa **+17 % fps** gegenüber 08.5: 56,4 fps Median gegen 48,3, 5-%-Tiefstwerte 48,9 gegen 41,5
- Schnellere Shader-Optionen standardmäßig an (native 16-Bit-Mathematik, einfache Multiplikation, exaktes min/max) und der Grafik-Heap direkt gefüttert
- Weniger Videospeicher: etwa 8,1 GB auf einer 16-GB-Karte. Mit dem Budget einer 8-GB-Karte lief dieselbe Szene mit 56 fps in 7,7 GB
- 8-GB-Karten: kleine Speicherkopien werden zu viert in einem Heap gebündelt (AMD-Treiber runden jede auf 256 KiB auf), kleine GPU-Kopien liegen in gemeinsamen Heaps, und leere Pool-Heaps werden zurückgegeben, sobald die Karte über ihrem Budget liegt
- Ray Queries überspringen prozedurale Geometrie (weniger GPU-Befehle)

**Frame Generation**
- Bilder beginnen gleichmäßig, wenn Frame Generation an ist: Auf ein spätes Bild folgt nicht mehr ein hastig aufholendes, das Frame Generation als Ruckeln zeigte

**Bild**
- Weniger gestufte dunkle Umrisse um Bäume und Laub vor dem Himmel
- Die Klassifizierer der Schattenkacheln lesen ihre Tabellen mit den richtigen Integer-Ansichten

**Absturzfixes**
- Ein Shader, dessen Größenabfrage der Optimierer des Treibers fälschlich zusammengeführt hat (amdxc64-Absturz), wird getrennt gehalten

**Mods**
- Das alte Mod-Menü (Menyoo, es kostete Frame-Zeit) und das Skript Sprint Everywhere werden von jeder Installation entfernt, auch von über ältere Versionen aktualisierten. Eine dxgi.dll, die du selbst in bin\ legst, bleibt
- Das VISE-Mod-Menü bleibt standardmäßig an, mit drei mitgelieferten Skripten: Autosave, EarnedIt, Nap Mod

**Bekannt**
- Das Mod-Menü kostet in der offenen Welt Frame-Zeit. Wenn es ruckelt oder ein Auto nicht fährt, schalte es unter System > Mod-Menü aus
- Maus-Mikroruckeln beim Zielen mit einem Zielfernrohr
'@
$script:relLoc[$LangZhT] = @'
更新內容：正式版：jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
發布日期：2026-12-09

下載 `jaxe-v2026.12.09.2.zip` 並解壓縮覆蓋到你的安裝資料夾，或使用 工具 > 檢查更新。你的設定、存檔和記錄檔都會保留。**本次更新後著色器會再編譯一次**：啟動器現在會在你遊玩前詢問是否先編譯它們（使用全部 CPU 核心，需幾分鐘）。請選擇「是」，否則進入世界的最初幾分鐘會在著色器編譯期間卡頓。

**崩潰修正**
- 世界載入後的 GPU 卡死和「device removed」崩潰（RX 6700 XT、7600、7900 XT/XTX、9060 XT、9070、9070 XT）：小塊 GPU 記憶體拷貝預設不再共用 heap。Extra 中的 `JAXE_OWNED_SLAB=0` 不再需要（`JAXE_OWNED_SLAB=1` 可重新開啟）
- 約 30 分鐘後的崩潰（建構描述符表時出現「index out of bounds」）
- 頂點範圍迴繞超過 40 億的繪製呼叫現在會被拒絕，而不是讀取一個極小的範圍

**畫面**
- 原生 4K 和大尺寸超寬解析度：修復了螢幕下半部分的紋理拖影和黑色方塊（大型 GPU dispatch 現在最多分 8 部分執行）。渲染尺寸最多約 400 萬像素（使用放大器的 1440p、3440x1440）與之前一樣執行，速度不變
- 窗戶、車輛和水邊的藍色火花，以及黑色閃爍斑塊：快速乘法選項不再預設開啟

**記憶體**
- 串流記憶體 Auto 現在在 10 GB+ 顯示卡上使用完整的串流記憶體池（受管理的記憶體池會讓紋理模糊、延遲載入，並可能讓幀率減半）。10 GB 以下的顯示卡保持固定記憶體池
- 保留的高細節紋理受顯示卡容量限制（128-512 MB），因此長時間遊玩時顯示記憶體不再慢慢增長

**控制**
- 「返回」、放下手機和長按自動駕駛的提示現在顯示 Backspace，而不是 Ctrl（在載具中 Ctrl 按不了它）

**啟動器和 F9 面板**
- On/Off 開關現在統一依 Off、On 的順序顯示
- F9 面板每秒重繪兩次並重複使用其文字形狀（顯示時佔用較少幀時間），每次重新整理只查詢一次顯示記憶體，並顯示你的記憶體：條數、類型、速度和實測延遲

**效能**（RX 9070 XT，1440p FSR Quality，Series X 設定檔，同一存檔，各測兩輪）
- 中位數 57.0 fps，對比 09.1 的 56.6；顯示記憶體 7.8 GB，對比 7.9 GB

**已知問題**
- Mod 選單在開放世界中會消耗幀時間。如果出現卡頓或車輛無法行駛，請到 系統 > Mod 選單 中關閉
- 此處未測試原生 4K（沒有 4K 螢幕）；請回報實際效果

------------------------------------------------------------

更新內容：正式版：jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
發布日期：2026-12-08

下載 `jaxe-v2026.12.09.1.zip` 並解壓縮覆蓋到你的安裝資料夾，或使用 工具 > 檢查更新。你的設定、存檔和記錄檔都會保留。**著色器會在首次啟動時重新編譯一次**（新增著色器選項）；之後啟動速度和以前一樣快。

**效能**（RX 9070 XT，1440p FSR Quality，Series X 設定檔，同一存檔，旋轉鏡頭，各測三輪）
- 相較 08.5 約 **+17% fps**：中位數 56.4 fps 對比 48.3，5% Low 48.9 對比 41.5
- 預設啟用更快的著色器選項（原生 16 位元運算、簡單乘法、精確 min/max），並直接餵送圖形 heap
- 顯示記憶體用量降低：16 GB 顯示卡上約 8.1 GB。以 8 GB 顯示卡的預算執行時，同一場景以 56 fps 運行，用量 7.7 GB
- 8 GB 顯示卡：小型記憶體複製會四個一組合併進同一個 heap（AMD 驅動程式會把每個複製無條件進位到 256 KiB），小型 GPU 複製放入共用 heap，顯示卡超出預算時會歸還空的 pool heap
- 光線查詢（ray queries）略過程序化幾何體（減少 GPU 指令）

**幀生成**
- 開啟幀生成時，幀會均勻地開始：延遲的幀後面不再接一個趕進度的幀，這種情況在幀生成下會表現為卡頓

**畫面**
- 天空背景下，樹木和植被周圍的階梯狀暗色輪廓減少
- 陰影圖塊分類器現在以正確的整數檢視讀取其資料表

**崩潰修正**
- 某個著色器的大小查詢被驅動程式的最佳化器錯誤合併（amdxc64 崩潰），現在改為保持分離

**Mods**
- 舊的 Mod 選單（Menyoo，會消耗幀時間）和 Sprint Everywhere 腳本會從所有安裝中移除，包括由舊版本更新而來的安裝。你自行放入 bin\ 的 dxgi.dll 會保留
- VISE Mod 選單預設仍為開啟，內附三個腳本：Autosave、EarnedIt、Nap Mod

**已知問題**
- Mod 選單在開放世界中會消耗幀時間。如果出現卡頓或車輛無法行駛，請到 系統 > Mod 選單 中關閉
- 使用瞄準鏡瞄準時，滑鼠會出現微卡頓
'@
$script:relLoc[$LangKo] = @'
변경 사항: 공식 릴리스: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
게시일: 2026-12-09

`jaxe-v2026.12.09.2.zip`을 다운로드해 기존 설치 폴더에 덮어쓰도록 압축을 풀거나, 도구 > 업데이트 확인을 사용하세요. 설정, 세이브, 로그는 그대로 유지됩니다. **이 업데이트 후 셰이더를 한 번 더 컴파일합니다**. 이제 런처가 플레이 전에 먼저 컴파일할지 묻습니다(모든 CPU 코어를 사용해 몇 분 소요). '예'를 선택하세요. 그렇지 않으면 월드에 들어간 첫 몇 분 동안 셰이더가 만들어지는 동안 끊김이 생깁니다.

**크래시 수정**
- 월드 로딩 후 GPU 멈춤과 'device removed' 크래시(RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): 작은 GPU 메모리 복사가 더 이상 기본적으로 heap을 공유하지 않습니다. Extra의 `JAXE_OWNED_SLAB=0`은 더 이상 필요 없습니다(`JAXE_OWNED_SLAB=1`로 다시 켤 수 있음)
- 약 30분 뒤 발생하던 크래시(디스크립터 테이블을 만들 때 'index out of bounds')
- 버텍스 범위가 40억을 넘어 되돌아간 draw는 아주 작은 범위를 읽는 대신 거부됩니다

**화면**
- 네이티브 4K와 큰 울트라와이드 크기: 화면 아래쪽의 번진 텍스처와 검은 타일을 수정했습니다(큰 GPU dispatch가 이제 최대 8개로 나뉘어 실행됨). 약 400만 픽셀까지의 렌더 크기(업스케일러 사용 시 1440p, 3440x1440)는 이전과 같게 동작하므로 속도는 그대로입니다
- 창문, 차량, 물가의 파란 불꽃과 검게 깜빡이는 얼룩: 빠른 곱셈 옵션이 더 이상 기본으로 켜져 있지 않습니다

**메모리**
- 스트리밍 메모리 Auto는 이제 10 GB+ 그래픽카드에서 스트리밍 풀 전체를 사용합니다(관리형 풀은 텍스처를 흐리고 늦게 만들었고 프레임레이트를 절반으로 떨어뜨릴 수 있었습니다). 10 GB 미만 카드는 고정 풀을 유지합니다
- 유지되는 고해상도 텍스처는 카드 크기에 따라 제한되어(128-512 MB), 긴 플레이 중에 비디오 메모리가 조금씩 늘어나지 않습니다

**조작**
- 뒤로 가기, 휴대전화 내리기, 자동 운전을 위한 길게 누르기 안내가 Ctrl이 아닌 Backspace로 표시됩니다(차량에서는 Ctrl로 누를 수 없습니다)

**런처와 F9 패널**
- On/Off 스위치가 모두 같은 순서인 Off, On으로 표시됩니다
- F9 패널이 초당 두 번 다시 그려지며 텍스트 모양을 재사용하고(표시되는 동안 프레임 시간 감소), 새로 고칠 때마다 한 번만 카드 메모리를 조회하며, RAM 정보(모듈 수, 종류, 속도, 측정된 지연 시간)를 표시합니다

**성능** (RX 9070 XT, 1440p FSR Quality, Series X 프로필, 같은 세이브, 각 2회 측정)
- 중앙값 57.0 fps(09.1은 56.6), 비디오 메모리 7.8 GB(09.1은 7.9 GB)

**알려진 문제**
- 모드 메뉴는 오픈 월드에서 프레임 시간을 소모합니다. 끊김이 느껴지거나 차량이 움직이지 않으면 시스템 > 모드 메뉴에서 끄세요
- 네이티브 4K는 여기서 테스트하지 못했습니다(4K 화면 없음). 어떻게 보이는지 알려 주세요

------------------------------------------------------------

변경 사항: 공식 릴리스: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
게시일: 2026-12-08

`jaxe-v2026.12.09.1.zip`을 다운로드해 기존 설치 폴더에 덮어쓰도록 압축을 풀거나, 도구 > 업데이트 확인을 사용하세요. 설정, 세이브, 로그는 그대로 유지됩니다. **첫 실행 시 셰이더를 한 번 다시 컴파일합니다**(새 셰이더 옵션). 이후에는 이전처럼 빠르게 시작됩니다.

**성능** (RX 9070 XT, 1440p FSR Quality, Series X 프로필, 같은 세이브, 카메라 회전, 각 3회 측정)
- 08.5 대비 fps 약 **+17%**: 중앙값 56.4 fps 대 48.3, 하위 5% 48.9 대 41.5
- 더 빠른 셰이더 옵션을 기본으로 켬(네이티브 16비트 연산, 일반 곱셈, 정확한 min/max). 그래픽 힙은 직접 공급 방식으로 변경
- 비디오 메모리 사용량 감소: VRAM 16 GB 그래픽카드에서 약 8.1 GB. 8 GB 그래픽카드 예산으로 같은 장면을 56 fps, 7.7 GB로 실행
- 8 GB 그래픽카드: 작은 메모리 복사를 네 개씩 묶어 하나의 힙에 배치(AMD 드라이버는 각 복사를 256 KiB로 올림 처리), 작은 GPU 복사는 공유 힙에 배치, 그래픽카드가 예산을 넘으면 비어 있는 풀 힙을 즉시 반환
- 레이 쿼리(ray queries)가 프로시저럴 지오메트리를 건너뜀(GPU 명령 감소)

**프레임 생성**
- 프레임 생성을 켜면 프레임이 균등한 간격으로 시작됨: 늦은 프레임 뒤에 시간을 만회하려는 급한 프레임이 이어지지 않으며, 이는 프레임 생성에서 끊김으로 나타났음

**화면**
- 하늘을 배경으로 한 나무와 수풀 주변에 계단처럼 층져 보이던 어두운 윤곽 감소
- 그림자 타일 분류기가 올바른 정수 뷰로 테이블을 읽음

**크래시 수정**
- 드라이버 옵티마이저가 크기 쿼리를 잘못 병합하던 셰이더(amdxc64 크래시)를 분리해 유지

**모드**
- 이전 모드 메뉴(Menyoo, 프레임 시간을 소모함)와 Sprint Everywhere 스크립트를 모든 설치본에서 제거합니다. 이전 버전에서 업데이트한 설치본도 포함됩니다. bin\에 직접 넣은 dxgi.dll은 유지됩니다
- VISE 모드 메뉴는 기본으로 켜져 있으며 스크립트 3개가 포함됩니다: Autosave, EarnedIt, Nap Mod

**알려진 문제**
- 모드 메뉴는 오픈 월드에서 프레임 시간을 소모합니다. 끊김이 느껴지거나 차량이 움직이지 않으면 시스템 > 모드 메뉴에서 끄세요
- 망원 조준경으로 조준할 때 마우스가 미세하게 끊김
'@
$script:relLoc[$LangJa] = @'
更新内容: 公式リリース: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
公開日: 2026-12-09

`jaxe-v2026.12.09.2.zip` をダウンロードして既存のインストール先に上書き展開するか、ツール > アップデート確認 を使ってください。設定、セーブ、ログはそのまま残ります。**このアップデート後、シェーダーがもう一度ビルドされます**。ランチャーは、プレイ前に先にコンパイルするかどうかを尋ねるようになりました（全CPUコアで数分）。「はい」を選んでください。そうしないと、ワールドに入って最初の数分間は、ビルド中にカクつきます。

**クラッシュ修正**
- ワールド読み込み後のGPUフリーズと「device removed」クラッシュ（RX 6700 XT、7600、7900 XT/XTX、9060 XT、9070、9070 XT）：小さなGPUメモリコピーは、デフォルトではheapを共有しなくなりました。Extra の `JAXE_OWNED_SLAB=0` はもう不要です（`JAXE_OWNED_SLAB=1` で再び有効にできます）
- 約30分後のクラッシュ（ディスクリプタテーブル構築中の「index out of bounds」）
- 頂点範囲が40億を超えて折り返したdrawは、ごく小さな範囲を読む代わりに拒否されます

**映像**
- ネイティブ4Kと大きなウルトラワイドサイズ：画面下部のテクスチャのにじみと黒いタイルを修正しました（大きなGPU dispatchは最大8分割で実行されます）。約400万ピクセルまでのレンダーサイズ（アップスケーラー使用の1440p、3440x1440）はこれまでどおり動作するため、速度は変わりません
- 窓、車、水辺の青い火花と、黒くちらつく斑点：高速乗算オプションはデフォルトでオンではなくなりました

**メモリ**
- ストリーミングメモリのAutoは、10 GB以上のカードでストリーミングプール全体を使うようになりました（管理プールはテクスチャをぼやけさせ遅らせ、フレームレートを半分にすることもありました）。10 GB未満のカードは固定プールのままです
- 保持される高精細テクスチャはカードの容量で上限が決まり（128-512 MB）、長時間プレイしてもビデオメモリがじわじわ増えなくなりました

**操作**
- 戻る、スマートフォンをしまう、オート運転の長押しのプロンプトは、Ctrlではなく Backspace を表示します（乗り物の中ではCtrlでは押せません）

**ランチャーとF9パネル**
- On/Off スイッチは、すべて同じ順序の Off、On で表示されます
- F9パネルは文字の形状を再利用しながら毎秒2回再描画され（表示中のフレーム時間が減少）、更新ごとに1回だけカードのメモリを取得し、RAMの情報（枚数、種類、速度、実測レイテンシ）を表示します

**パフォーマンス**（RX 9070 XT、1440p FSR Quality、Series X プロファイル、同じセーブ、各2回計測）
- 中央値は 57.0 fps（09.1は 56.6）、ビデオメモリは 7.8 GB（09.1は 7.9 GB）

**既知の問題**
- Mod メニューはオープンワールドでフレーム時間を消費します。カクつきや車が動かない場合は、システム > Modメニュー でオフにしてください
- ネイティブ4Kはここではテストしていません（4K画面なし）。見え方をぜひ報告してください

------------------------------------------------------------

更新内容: 公式リリース: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
公開日: 2026-12-08

`jaxe-v2026.12.09.1.zip` をダウンロードして既存のインストール先に上書き展開するか、ツール > アップデート確認 を使ってください。設定、セーブ、ログはそのまま残ります。**シェーダーは初回起動時に一度だけ再コンパイルされます**（新しいシェーダーオプションのため）。その後の起動は以前と同じ速さです。

**パフォーマンス**（RX 9070 XT、1440p FSR Quality、Series X プロファイル、同じセーブ、カメラ回転、各3回計測）
- 08.5 と比べて fps が約 **+17%** 向上: 中央値 56.4 fps 対 48.3、下位 5% は 48.9 対 41.5
- より高速なシェーダーオプションを既定でオン（ネイティブ 16 ビット演算、通常の乗算、正確な min/max）。グラフィックヒープは直接供給に変更
- ビデオメモリ使用量を削減: VRAM 16 GB のカードで約 8.1 GB。8 GB カードの予算では、同じシーンを 56 fps、7.7 GB で実行
- 8 GB カード: 小さなメモリコピーを4つずつ1つのヒープにまとめ（AMD ドライバーは各コピーを 256 KiB に切り上げるため）、小さな GPU コピーは共有ヒープに配置、カードが予算を超えたときは空のプールヒープを随時返却
- レイクエリ（ray queries）がプロシージャルジオメトリをスキップ（GPU 命令を削減）

**フレーム生成**
- フレーム生成オン時にフレームを均等な間隔で開始: 遅れたフレームのあとに、遅れを取り戻そうと急いだフレームが続くことがなくなりました。これはフレーム生成でカクつきとして見えていました

**映像**
- 空を背景にした木や茂みの周りの、階段状の暗い輪郭を軽減
- シャドウタイルの分類器が、正しい整数ビューでテーブルを読むように修正

**クラッシュ修正**
- ドライバーのオプティマイザがサイズクエリを誤って統合していたシェーダー（amdxc64 のクラッシュ）を、分離したまま保持

**Mod**
- 旧 Mod メニュー（Menyoo、フレーム時間を消費）と Sprint Everywhere スクリプトを、すべてのインストールから削除します。以前のバージョンから更新したインストールも対象です。bin\ に自分で置いた dxgi.dll は残ります
- VISE Mod メニューは既定でオンのままで、スクリプトが3つ付属します: Autosave、EarnedIt、Nap Mod

**既知の問題**
- Mod メニューはオープンワールドでフレーム時間を消費します。カクつきや車が動かない場合は、システム > Modメニュー でオフにしてください
- スコープで狙っているときにマウスが微小にカクつく
'@
$script:relLoc[$LangZhS] = @'
更新内容：正式版：jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
发布日期：2026-12-09

下载 `jaxe-v2026.12.09.2.zip` 并解压覆盖到你的安装文件夹，或使用 工具 > 检查更新。你的设置、存档和日志都会保留。**本次更新后着色器会再编译一次**：启动器现在会在你游玩前询问是否先编译它们（使用全部 CPU 核心，需几分钟）。请选择“是”，否则进入世界的最初几分钟会在着色器编译期间卡顿。

**崩溃修复**
- 世界加载后的 GPU 卡死和“device removed”崩溃（RX 6700 XT、7600、7900 XT/XTX、9060 XT、9070、9070 XT）：小块 GPU 内存拷贝默认不再共用 heap。Extra 中的 `JAXE_OWNED_SLAB=0` 不再需要（`JAXE_OWNED_SLAB=1` 可重新开启）
- 约 30 分钟后的崩溃（构建描述符表时出现“index out of bounds”）
- 顶点范围回绕超过 40 亿的绘制调用现在会被拒绝，而不是读取一个极小的范围

**画面**
- 原生 4K 和大尺寸超宽分辨率：修复了屏幕下半部分的纹理拖影和黑色方块（大型 GPU dispatch 现在最多分 8 部分运行）。渲染尺寸最多约 400 万像素（使用放大器的 1440p、3440x1440）与之前一样运行，速度不变
- 窗户、车辆和水边的蓝色火花，以及黑色闪烁斑块：快速乘法选项不再默认开启

**内存**
- 流式内存 Auto 现在在 10 GB+ 显卡上使用完整的流式内存池（受管理的内存池会让纹理模糊、延迟加载，并可能让帧率减半）。10 GB 以下的显卡保持固定内存池
- 保留的高细节纹理受显卡容量限制（128-512 MB），因此长时间游玩时显存不再慢慢增长

**控制**
- “返回”、放下手机和长按自动驾驶的提示现在显示 Backspace，而不是 Ctrl（在载具中 Ctrl 按不了它）

**启动器和 F9 面板**
- On/Off 开关现在统一按 Off、On 的顺序显示
- F9 面板每秒重绘两次并复用其文字形状（显示时占用更少帧时间），每次刷新只查询一次显存，并显示你的内存：条数、类型、速度和实测延迟

**性能**（RX 9070 XT，1440p FSR Quality，Series X 配置档，同一存档，各测两轮）
- 中位数 57.0 fps，对比 09.1 的 56.6；显存 7.8 GB，对比 7.9 GB

**已知问题**
- Mod 菜单在开放世界中会消耗帧时间。如果出现卡顿或车辆无法行驶，请到 系统 > Mod 菜单 中关闭
- 此处未测试原生 4K（没有 4K 屏幕）；请反馈实际效果

------------------------------------------------------------

更新内容：正式版：jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
发布日期：2026-12-08

下载 `jaxe-v2026.12.09.1.zip` 并解压覆盖到你的安装文件夹，或使用 工具 > 检查更新。你的设置、存档和日志都会保留。**着色器会在首次启动时重新编译一次**（新增着色器选项）；之后启动速度和以前一样快。

**性能**（RX 9070 XT，1440p FSR Quality，Series X 配置档，同一存档，旋转镜头，各测三轮）
- 相比 08.5 约 **+17% fps**：中位数 56.4 fps 对比 48.3，5% Low 48.9 对比 41.5
- 默认启用更快的着色器选项（原生 16 位运算、简单乘法、精确 min/max），并直接喂送图形 heap
- 显存占用降低：16 GB 显卡上约 8.1 GB。按 8 GB 显卡的预算运行时，同一场景以 56 fps 运行，占用 7.7 GB
- 8 GB 显卡：小型内存拷贝会四个一组合并进同一个 heap（AMD 驱动会把每个拷贝向上取整到 256 KiB），小型 GPU 拷贝放入共享 heap，显卡超出预算时会归还空的 pool heap
- 光线查询（ray queries）跳过程序化几何体（减少 GPU 指令）

**帧生成**
- 开启帧生成时，帧会均匀地开始：延迟的帧后面不再跟一个赶进度的帧，这种情况在帧生成下会表现为卡顿

**画面**
- 天空背景下，树木和植被周围的阶梯状暗色轮廓减少
- 阴影图块分类器现在以正确的整数视图读取其数据表

**崩溃修复**
- 某个着色器的大小查询被驱动优化器错误合并（amdxc64 崩溃），现在改为保持分离

**Mods**
- 旧的 Mod 菜单（Menyoo，会消耗帧时间）和 Sprint Everywhere 脚本会从所有安装中移除，包括由旧版本更新而来的安装。你自行放入 bin\ 的 dxgi.dll 会保留
- VISE Mod 菜单默认仍为开启，内附三个脚本：Autosave、EarnedIt、Nap Mod

**已知问题**
- Mod 菜单在开放世界中会消耗帧时间。如果出现卡顿或车辆无法行驶，请到 系统 > Mod 菜单 中关闭
- 使用狙击镜瞄准时，鼠标会出现微卡顿
'@
$script:relLoc[$LangTr] = @'
DEĞİŞİKLİKLER: RESMİ SÜRÜM: jaxe v2026.12.09.2 (AMD)  (v2026.12.09.2)
Yayınlandı: 2026-12-09

`jaxe-v2026.12.09.2.zip` dosyasını indirip mevcut kurulumunun üzerine çıkar ya da Araçlar > Güncelleme Denetle'yi kullan. Ayarların, kayıtların ve günlüklerin korunur. **Shader'lar bu güncellemeden sonra bir kez daha derlenir**: başlatıcı artık oynamadan önce bunları önce derlemek isteyip istemediğini soruyor (tüm CPU çekirdeklerinde birkaç dakika). Evet de; yoksa dünyadaki ilk dakikalar shader'lar derlenirken takılır.

**Çökme Düzeltmeleri**
- Dünya yüklendikten sonra GPU donmaları ve “device removed” çökmeleri (RX 6700 XT, 7600, 7900 XT/XTX, 9060 XT, 9070, 9070 XT): küçük GPU bellek kopyaları artık varsayılan olarak heap paylaşmıyor. Extra'daki `JAXE_OWNED_SLAB=0` artık gerekmiyor (`JAXE_OWNED_SLAB=1` yeniden açar)
- Yaklaşık 30 dakika sonra çökme (descriptor tabloları kurulurken “index out of bounds”)
- Köşe aralığı 4 milyarı aşan bir draw, küçücük bir aralığı okumak yerine reddediliyor

**Görüntü**
- Yerel 4K ve büyük ultra geniş boyutlar: ekranın alt kısmındaki bulanık dokular ve siyah karolar düzeltildi (büyük GPU dispatch'leri artık en fazla 8 parçada çalışıyor). Yaklaşık 4 milyon piksele kadar render boyutları (ölçekleyiciyle 1440p, 3440x1440) eskisi gibi çalışıyor, hızları değişmiyor
- Pencerelerde, arabalarda ve suyun yakınında mavi kıvılcımlar ve siyah titreyen lekeler: hızlı çarpma seçeneği artık varsayılan olarak açık değil

**Bellek**
- Akış belleği Auto artık 10 GB+ kartlarda tüm akış havuzunu kullanıyor (yönetilen havuz dokuları bulanık ve geç yapıyor, kare hızını yarıya indirebiliyordu). 10 GB altı kartlar sabit havuzlarını koruyor
- Tutulan yüksek ayrıntılı dokular kartın boyutuyla sınırlı (128-512 MB); böylece uzun oturumlarda video belleği yavaş yavaş artmıyor

**Kontroller**
- Geri, telefonu indirme ve otomatik sürüş için basılı tutma istemi Ctrl değil Backspace gösteriyor (araçta Ctrl buna basmaz)

**Başlatıcı ve F9 paneli**
- On/Off anahtarlarının hepsi aynı sırayla Off, On okunuyor
- F9 paneli saniyede iki kez yeniden çiziliyor ve metin şekillerini yeniden kullanıyor (gösterildiği sürece daha az kare süresi), kartın belleğini yenileme başına bir kez soruyor ve RAM'ini gösteriyor: modüller, tür, hız ve ölçülen gecikme

**Performans** (RX 9070 XT, 1440p FSR Quality, Series X profili, aynı kayıt, her biri iki geçiş)
- Medyan 57,0 fps, 09.1'de 56,6; video belleği 7,8 GB, 09.1'de 7,9 GB

**Bilinen Sorunlar**
- Mod menüsü açık dünyada kare süresi harcar. Takılma görürsen ya da bir araç çalışmazsa Sistem > Mod menüsü'nden kapat
- Yerel 4K burada test edilmedi (4K ekran yok); nasıl göründüğünü bildir

------------------------------------------------------------

DEĞİŞİKLİKLER: RESMİ SÜRÜM: jaxe v2026.12.09.1 (AMD)  (v2026.12.09.1)
Yayınlandı: 2026-12-08

`jaxe-v2026.12.09.1.zip` dosyasını indirip mevcut kurulumunun üzerine çıkar ya da Araçlar > Güncelleme Denetle'yi kullan. Ayarların, kayıtların ve günlüklerin korunur. **Shader'lar ilk açılışta yalnızca bir kez yeniden derlenir** (yeni shader seçenekleri); sonrasında açılışlar eskisi kadar hızlıdır.

**Performans** (RX 9070 XT, 1440p FSR Quality, Series X profili, aynı kayıt, dönen kamera, her biri üç geçiş)
- 08.5'e göre yaklaşık **+%17 fps**: medyan 56,4 fps'e karşı 48,3; %5 alt değerler 48,9'a karşı 41,5
- Daha hızlı shader seçenekleri varsayılan olarak açık (yerel 16 bit matematik, basit çarpma, tam min/maks) ve grafik heap'i doğrudan besleniyor
- Daha az video belleği: 16 GB'lık kartta yaklaşık 8,1 GB. 8 GB'lık kartın bütçesiyle aynı sahne 7,7 GB ile 56 fps'te çalıştı
- 8 GB'lık kartlar: küçük bellek kopyaları dörderli gruplanarak tek bir heap'e konur (AMD sürücüleri her birini 256 KiB'a yuvarlar), küçük GPU kopyaları paylaşımlı heap'lere yerleştirilir ve kart bütçesini aştığında boş havuz heap'leri her zaman geri verilir
- Ray query'ler prosedürel geometriyi atlar (daha az GPU komutu)

**Kare Üretimi**
- Kare üretimi açıkken kareler eşit aralıklarla başlar: geç gelen bir kareyi artık yetişmeye çalışan telaşlı bir kare izlemez; kare üretimi bunu takılma olarak gösteriyordu

**Görüntü**
- Gökyüzüne karşı ağaç ve yaprakların çevresindeki basamaklı koyu kenarlar azaldı
- Gölge karo sınıflandırıcıları tablolarını doğru tamsayı görünümleriyle okuyor

**Çökme Düzeltmeleri**
- Boyut sorgusu sürücü optimize edicisi tarafından yanlışlıkla birleştirilen bir shader (amdxc64 çökmesi) ayrı tutuluyor

**Modlar**
- Eski mod menüsü (kare süresi harcayan Menyoo) ve Sprint Everywhere betiği, eski sürümlerin üzerine güncellenenler dahil her kurulumdan kaldırılır. bin\ klasörüne kendin koyduğun dxgi.dll korunur
- VISE mod menüsü varsayılan olarak açık kalır ve üç hazır betikle gelir: Autosave, EarnedIt, Nap Mod

**Bilinen Sorunlar**
- Mod menüsü açık dünyada kare süresi harcar. Takılma görürsen ya da bir araç çalışmazsa Sistem > Mod menüsü'nden kapat
- Dürbünle nişan alırken fare mikro takılmaları
'@
function Get-ReleaseDisplay {
    $raw = Get-ReleaseNotes
    $lang = ([string]$s.Language -replace '\s*\([^)]+\)$', '')
    $loc = $script:relLoc[$lang]
    if (-not $loc) { return $raw }
    $stack = ($loc -replace "`r?`n", "`r`n")
    # A live release newer than the stacked ones goes on top of them.
    if ("$raw" -match '^OFFICIAL RELEASE: ' -and "$raw" -notmatch 'jaxe v2026\.12\.09\.[12]\b') { return ($raw + "`r`n`r`n------------------------------------------------------------`r`n`r`n" + $stack) }
    return $stack
}
function Set-LogView($mode) {
    $script:logMode = $mode
    foreach ($lb in $logToggle) {
        $on = ($lb.Tag -eq $mode)
        $lb.BackColor = if ($on) { $Red } else { $Panel }
        $lb.ForeColor = if ($on) { $PlayFg } else { $Muted }
        $lb.FlatAppearance.MouseOverBackColor = if ($on) { $Red } else { $Line }
    }
    if ($mode -eq 'mods') { $logText.Text = (Get-LogMods) }
    else {
        if (-not $script:relText) { $logText.Text = 'Loading the official release notes...'; $logText.Refresh(); $f.UseWaitCursor = $true }
        try { $logText.Text = Get-ReleaseDisplay } finally { $f.UseWaitCursor = $false }
    }
    $logText.SelectionStart = 0; $logText.SelectionLength = 0
}
$logBar = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, 84)); Size = (New-Object Drawing.Size(320, 30)); BackColor = $Panel }
$logToggle = @()
foreach ($ld in @(@('Launcher Mods', 'mods', 0), @('Official Release', 'release', 160))) {
    $lb = New-Object Windows.Forms.Button -Property @{ Text = $ld[0]; Tag = $ld[1]; Location = (New-Object Drawing.Point($ld[2], 0)); Size = (New-Object Drawing.Size(160, 30)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Muted; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; TabStop = $false }
    $lb.FlatAppearance.BorderSize = 0
    $lb.Add_Click({ Set-LogView $this.Tag })
    $logBar.Controls.Add($lb); $logToggle += $lb
}
$pgLog.Controls.Add($logBar)
Set-LogView 'mods'


# ---- Themed dark scrollbars (Changelog, Tools): 8 px rounded bar, Line track, Muted thumb, accent on hover/drag ----
function New-RoundRect($x, $y, $w, $h) {
    $dd = [single]([math]::Min($w, $h))
    $gp = New-Object Drawing.Drawing2D.GraphicsPath
    $gp.AddArc([single]$x, [single]$y, $dd, $dd, [single]180, [single]90)
    $gp.AddArc([single]($x + $w - $dd), [single]$y, $dd, $dd, [single]270, [single]90)
    $gp.AddArc([single]($x + $w - $dd), [single]($y + $h - $dd), $dd, $dd, [single]0, [single]90)
    $gp.AddArc([single]$x, [single]($y + $h - $dd), $dd, $dd, [single]90, [single]90)
    $gp.CloseFigure()
    $gp
}
function Get-DarkThumb($o) {
    $d = $o.Tag; $i = & $d.Getter
    $y0 = 2; $th = [math]::Max(10, $o.Height - 4)
    $total = [math]::Max(1, [int]$i.Total); $page = [math]::Max(1, [int]$i.Page)
    $maxPos = $total - $page
    $r = @{ Y0 = $y0; TrackH = $th; MaxPos = $maxPos; Pos = [int]$i.Pos; Page = $page; Has = ($maxPos -gt 0); ThumbH = $th; ThumbY = $y0 }
    if ($r.Has) {
        $r.ThumbH = [int][math]::Min($th, [math]::Max(28, $th * $page / $total))
        $r.ThumbY = $y0 + [int](($th - $r.ThumbH) * [math]::Min($maxPos, [math]::Max(0, $r.Pos)) / $maxPos)
    }
    $r
}
function New-DarkBar($getter, $setter, $step, $width, $back) {
    $b = New-Object Windows.Forms.Panel -Property @{ Width = $width; BackColor = $back; TabStop = $false }
    [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance').SetValue($b, $true, $null)
    $b.Tag = @{ Getter = $getter; Setter = $setter; Step = $step; Hot = $false; Drag = $false; Off = 0; Last = '' }
    $b.Add_Paint({
        param($o, $ev)
        $g = $ev.Graphics; $g.SmoothingMode = 'AntiAlias'
        $g.Clear($o.BackColor)
        $d = $o.Tag; $m = Get-DarkThumb $o
        $tw = 8; $tx = ($o.Width - $tw) / 2
        $trk = New-RoundRect $tx 2 $tw ($o.Height - 4)
        $brT = New-Object Drawing.SolidBrush $Line
        try { $g.FillPath($brT, $trk) } finally { $brT.Dispose(); $trk.Dispose() }
        if ($m.Has) {
            $col = if ($d.Hot -or $d.Drag) { $Red } else { $Muted }
            $thp = New-RoundRect $tx $m.ThumbY $tw $m.ThumbH
            $brH = New-Object Drawing.SolidBrush $col
            try { $g.FillPath($brH, $thp) } finally { $brH.Dispose(); $thp.Dispose() }
        }
    })
    $b.Add_MouseDown({
        param($o, $e)
        if ($e.Button -ne 'Left') { return }
        $d = $o.Tag; $m = Get-DarkThumb $o
        if (-not $m.Has) { return }
        if ($e.Y -ge $m.ThumbY -and $e.Y -le ($m.ThumbY + $m.ThumbH)) { $d.Drag = $true; $d.Off = $e.Y - $m.ThumbY }
        else {
            $np = if ($e.Y -lt $m.ThumbY) { $m.Pos - $m.Page } else { $m.Pos + $m.Page }
            & $d.Setter ([int][math]::Max(0, [math]::Min($m.MaxPos, $np)))
        }
        $o.Invalidate()
    })
    $b.Add_MouseMove({
        param($o, $e)
        $d = $o.Tag; $m = Get-DarkThumb $o
        if ($d.Drag -and $m.Has) {
            $room = [math]::Max(1, $m.TrackH - $m.ThumbH)
            $np = [int][math]::Round(($e.Y - $d.Off - $m.Y0) * $m.MaxPos / $room)
            $np = [int][math]::Max(0, [math]::Min($m.MaxPos, $np))
            if ($np -ne $m.Pos) { & $d.Setter $np }
            $o.Invalidate(); return
        }
        $hot = ($m.Has -and $e.Y -ge $m.ThumbY -and $e.Y -le ($m.ThumbY + $m.ThumbH))
        if ($hot -ne $d.Hot) { $d.Hot = $hot; $o.Invalidate() }
    })
    $b.Add_MouseUp({ param($o, $e) $o.Tag.Drag = $false; $o.Invalidate() })
    $b.Add_MouseLeave({ param($o, $e) $o.Tag.Hot = $false; $o.Invalidate() })
    $b.Add_MouseWheel({
        param($o, $e)
        $d = $o.Tag; $m = Get-DarkThumb $o
        if (-not $m.Has) { return }
        $np = $m.Pos - [math]::Sign($e.Delta) * $d.Step
        & $d.Setter ([int][math]::Max(0, [math]::Min($m.MaxPos, $np)))
        $o.Invalidate()
    })
    $b
}
# Scroll state of the Changelog textbox (native units: lines) and of the Tools page (pixels).
$dsLogInfo = {
    $si = [int[]]@(28, 0x17, 0, 0, 0, 0, 0)
    $ok = $false
    try { if ($logText.IsHandleCreated) { $ok = [jaxeLauncher.Ux]::GetScrollInfo($logText.Handle, 1, $si) } } catch { }
    if (-not $ok) { return @{ Pos = 0; Total = 1; Page = 1 } }
    @{ Pos = ($si[5] - $si[2]); Total = ($si[3] - $si[2] + 1); Page = [int]$si[4] }
}
$dsLogSet = {
    param($v)
    $cur = (& $dsLogInfo).Pos
    $delta = [int]$v - $cur
    if ($delta -ne 0) { [void][jaxeLauncher.Win32]::SendMessage($logText.Handle, 0xB6, 0, $delta) }
}
$dsToolsInfo = {
    $vs = $pTo.VerticalScroll
    @{ Pos = [int](-$pTo.AutoScrollPosition.Y); Total = ([int]$vs.Maximum + 1); Page = [int]$vs.LargeChange }
}
$dsToolsSet = {
    param($v)
    $pTo.AutoScrollPosition = New-Object Drawing.Point(0, [int]$v)
    $pTo.Invalidate($true)
}
$script:logFix = $false
function Set-LogLayout {
    if ($script:logFix -or -not $logCard) { return }
    $script:logFix = $true
    try {
        $sbw = [Windows.Forms.SystemInformation]::VerticalScrollBarWidth
        $cw = [math]::Max(100, $logCard.Width - 52); $ch = [math]::Max(60, $logCard.Height - 32)
        $logClip.SetBounds(18, 16, $cw, $ch)
        $logText.SetBounds(0, 0, ($cw + $sbw), $ch)
        $dsLogBar.SetBounds(($logCard.Width - 30), 16, 12, $ch)
    } finally { $script:logFix = $false }
}
$dsLogBar = New-DarkBar $dsLogInfo $dsLogSet 3 12 $Card
$logCard.Controls.Add($dsLogBar)
$logText.Add_SizeChanged({ Set-LogLayout })
$logCard.Add_Resize({ Set-LogLayout })
Set-LogLayout
# Tools: a bar-wide cover over the page's native scrollbar, drawn as the themed bar.
$dsToolsBar = New-DarkBar $dsToolsInfo $dsToolsSet 60 ([Windows.Forms.SystemInformation]::VerticalScrollBarWidth) $Bg
$dsToolsBar.Visible = $false
$pagesHost.Controls.Add($dsToolsBar)
function Sync-DarkBars {
    if (-not $dsToolsBar -or -not $pTo) { return }
    $sbw = [Windows.Forms.SystemInformation]::VerticalScrollBarWidth
    $want = ($pTo.Visible -and $pTo.VerticalScroll.Visible)
    if ($want) {
        $nb = New-Object Drawing.Rectangle(($pTo.Left + $pTo.Width - $sbw), $pTo.Top, $sbw, $pTo.Height)
        if ($dsToolsBar.Bounds -ne $nb) { $dsToolsBar.Bounds = $nb }
    }
    if ($dsToolsBar.Visible -ne $want) { $dsToolsBar.Visible = $want; if ($want) { $dsToolsBar.BringToFront() } }
    foreach ($db in $dsToolsBar, $dsLogBar) {
        if ($db.Visible) {
            $dm = & $db.Tag.Getter
            $sig = "$($dm.Pos)/$($dm.Total)/$($dm.Page)/$($db.Height)"
            if ($sig -ne $db.Tag.Last) { $db.Tag.Last = $sig; $db.Invalidate() }
        }
    }
}
function Update-DarkBarTheme {
    if ($logClip) { $logClip.BackColor = $Card }
    if ($dsLogBar) { $dsLogBar.BackColor = $Card; $dsLogBar.Invalidate() }
    if ($dsToolsBar) { $dsToolsBar.BackColor = $Bg; $dsToolsBar.Invalidate() }
}
$pTo.Add_Resize({ Sync-DarkBars })
$pTo.Add_Move({ Sync-DarkBars })
$pTo.Add_VisibleChanged({ Sync-DarkBars })
$pTo.Add_ClientSizeChanged({ Sync-DarkBars })
$script:dsTimer = New-Object Windows.Forms.Timer -Property @{ Interval = 60 }
$script:dsTimer.Add_Tick({ try { Sync-DarkBars } catch { } })
$script:dsTimer.Start()
# Dark explorer theme on the native scrollbars (the covered/clipped ones stay hidden either way).
foreach ($dsC in $logText, $pTo) {
    $dsC.Add_HandleCreated({ try { [void][jaxeLauncher.Ux]::SetWindowTheme($this.Handle, 'DarkMode_Explorer', $null) } catch { } })
    if ($dsC.IsHandleCreated) { try { [void][jaxeLauncher.Ux]::SetWindowTheme($dsC.Handle, 'DarkMode_Explorer', $null) } catch { } }
}

# ---- live summary ----
function Read-Form {
    foreach ($k in $boxes.Keys) { $s[$k] = Get-Val $boxes[$k] }
    if ($s.Contains('Console')) { $s['Console'] = Remove-Star $s['Console'] }   # the star is display-only: stored as 'Ultra PC'
    $s.GameDir = $gt.Text.Trim(); $s.Extra = $xt.Text.Trim()
    if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }
}
$script:ultraPillApplied = $null
function Sync-UltraPill {
    if (-not $boxes -or -not $boxes.ContainsKey('Console') -or -not $boxes.ContainsKey('ShowUltraPill')) { return }
    $want = ([string](Get-Val $boxes['ShowUltraPill']) -eq 'On')
    if ($script:ultraPillApplied -eq $want) { return }
    $script:ultraPillApplied = $want
    $c = $boxes['Console']
    $starU = [string][char]0x2605 + ' Ultra PC'
    $cur = Remove-Star (Get-Val $c)
    if (-not $want -and $cur -eq 'Ultra PC') { $cur = 'Profile'; $s.Console = 'Profile' }
    $items = if ($want) { @('Profile', $starU, 'Series X', 'Series S') } else { @('Profile', 'Series X', 'Series S') }
    $choices['Console'] = $items
    $c.SuspendLayout()
    try {
        $c.Controls.Clear()
        $w = [math]::Min(420, 105 * $items.Count); $bw = [int]($w / $items.Count)
        $c.Size = New-Object Drawing.Size($w, $c.Height)
        $i = 0
        foreach ($it in $items) {
            $b = New-Object Windows.Forms.Button -Property @{ Text = $it; Tag = $it; Location = (New-Object Drawing.Point(($i * $bw), 0)); Size = (New-Object Drawing.Size($bw, $c.Height)); FlatStyle = 'Flat'; ForeColor = $Muted; BackColor = $Panel; Font = $script:fSm; Cursor = [Windows.Forms.Cursors]::Hand }
            $b.FlatAppearance.BorderSize = 0
            $b.Add_Click({ Set-Seg $this.Parent $this.Tag; Show-Tier })
            Hook-Help $b 'Console'
            $c.Controls.Add($b); $i++
        }
    } finally { $c.ResumeLayout($true) }
    $s.Console = $cur
    Set-Val 'Console'
    Set-ControlEdge $c
}
function Show-Tier {
    if (-not $script:ready) { return }
    Read-Form
    Sync-AutoHideHelp
    Sync-UltraPill
    Sync-UiScale
    $prof = Get-Profile $hw $s
    foreach ($b in $profBtns) { $b.FlatAppearance.BorderColor = if ($b.Tag -eq $prof) { $Red } else { $Line } }
    $profNote.Text = if ($s.Profile -eq 'Auto') { "Picked for this PC: $prof. Click a card to choose." } else { '' }
    $boxes['UpscaleQuality'].Enabled = ($s.Upscaler -ne 'Off' -and $s.Upscaler -ne 'Game')
    $launchSummary = (Get-Launch $hw $s).Summary
    Set-StatusLine

    # Settings changed from their default: dotted, tinted row label; counts on the sidebar tabs.
    $markCol = if ($Gradient) { $Sunset } else { $Amber }
    $modCount = @(0, 0, 0, 0, 0, 0)
    foreach ($key in @($keyPage.Keys)) {
        if ($key -eq 'Theme' -or $key -eq 'Language') { continue }
        if ($key -eq 'Extra') { $cur = $xt.Text.Trim(); $base = '' }
        else {
            if (-not $boxes.ContainsKey($key)) { continue }
            $cur = Get-Val $boxes[$key]
            $base = if ($choices[$key] -contains 'Profile') { 'Profile' } else { [string]$Defaults[$key] }
        }
        $lbl = $rowLabels[$key]
        if (-not $lbl) { continue }
        $isMod = ($cur -ne $base)
        $want = if ($isMod) { $Bullet + $labels[$key] } else { $labels[$key] }
        if ($lbl.Text -ne $want) { $lbl.Text = $want }
        $lbl.ForeColor = if ($isMod) { $markCol } else { $Text }
        if ($isMod) { $pi = $pages.IndexOf($keyPage[$key]); if ($pi -ge 0) { $modCount[$pi]++ } }
    }
    for ($j = 1; $j -le 3; $j++) {
        $navT = T ('nav.' + $navNames[$j])
        $want = if ($modCount[$j] -gt 0) { "$navT ($($modCount[$j]))" } else { $navT }
        if ($navBtns[$j].Text -ne $want) { $navBtns[$j].Text = $want }
    }
    # Launch bar: a compact badge when anything differs from the defaults.
    $tot = $modCount[1] + $modCount[2] + $modCount[3]
    $twk = if ($tot -ne 1) { T 'footer.tweaks' } else { T 'footer.tweak' }
    $badge = if ($tot -gt 0) { "[$tot $twk]  " } else { '' }
    $tierl.Text = $badge + $launchSummary
    Set-BarHeight
}

# ---- help panel ----
$descPanel = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Width = 720; Height = 116; BackColor = $Card }
$descTitle = New-Lbl 'Settings help' 32 6 656 30 $Text $fH2
$descText = New-Lbl 'Move the mouse over a setting to see what it does.' 32 40 656 138 $Muted $fSm
$descText.Anchor = 'Top, Left, Right'; $descTitle.Anchor = 'Top, Left, Right'
$descText.AutoSize = $false; $descText.AutoEllipsis = $false; $descTitle.AutoSize = $false; $descTitle.AutoEllipsis = $false
$descPanel.Controls.AddRange(@($descTitle, $descText))

# ---- bottom bar ----
$bar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Width = 720; Height = 92; BackColor = $Side }
$launchLbl = New-Lbl 'LAUNCH WITH' 32 12 200 16 $Muted (New-Object Drawing.Font('Segoe UI Semibold', 8))
Reg-T $launchLbl 'footer.launchWith'
$bar.Controls.Add($launchLbl)
$tierl = New-Lbl '' 32 30 656 56 $Text $fSm
$tierl.Anchor = 'Top, Left, Right'; $tierl.AutoSize = $false; $tierl.AutoEllipsis = $false
$bar.Controls.Add($tierl)
$play = New-Object Windows.Forms.Button -Property @{ Text = 'PLAY - F5'; Location = (New-Object Drawing.Point(20, 18)); Size = (New-Object Drawing.Size(160, 56)); FlatStyle = 'Flat'; BackColor = $Peach; ForeColor = $PlayFg; Font = (New-Object Drawing.Font('Segoe UI Semibold', 12.5)); Cursor = [Windows.Forms.Cursors]::Hand }
$play.FlatAppearance.BorderSize = 0; $play.FlatAppearance.MouseOverBackColor = $PlayHover
Reg-T $play 'btn.play'
if ($Gradient) { $play.Font = New-Object Drawing.Font('Segoe UI Black', 13.5) }
# Sunset gradient PLAY (Purple theme only): coral pink to warm yellow; toward magenta under the mouse.
$play.Add_Paint({ param($o, $ev)
        if (-not $Gradient) { return }
        $r = $o.ClientRectangle; if ($r.Width -le 0 -or $r.Height -le 0) { return }
        $cs = if ($o.Tag) { @($Red, $SunCoralPink, $SunOrange) } else { @($SunCoralPink, $SunOrange, $SunYellow) }
        $br = New-Object Drawing.Drawing2D.LinearGradientBrush($r, $cs[0], $cs[2], [single]0)
        $blend = New-Object Drawing.Drawing2D.ColorBlend(3); $blend.Colors = [Drawing.Color[]]$cs; $blend.Positions = [single[]]@(0, 0.5, 1)
        $br.InterpolationColors = $blend; $ev.Graphics.FillRectangle($br, $r); $br.Dispose()
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $o.Text, $o.Font, $r, $Bg, [Windows.Forms.TextFormatFlags]'HorizontalCenter, VerticalCenter, NoPadding')
    })
$play.Add_MouseEnter({ if ($Gradient) { $this.Tag = $true; $this.Invalidate() } }); $play.Add_MouseLeave({ $this.Tag = $null; if ($Gradient) { $this.Invalidate() } })
$play.Add_Click({
    Read-Form; Save-Settings $s
    if (-not (Read-TitleInfo $s.GameDir)) { Select-Page 0 }
    $opt = [string](Get-Launch $hw $s).Env.JAXE_SHADER_OPT
    $had = $s.ShaderOptSeen -or ((Test-Path -LiteralPath $Cache) -and (Get-ChildItem -LiteralPath $Cache -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1))
    if ($s.ShaderOptSeen -ne $opt) {
        $s.ShaderOptSeen = $opt; Save-Settings $s
        if ($had -and (Show-Msg "This update changes how shaders are built, so they are built once again.`nCompile them now, before playing (a few minutes on all CPU cores)?`nNo: the game builds them while you play and stutters until it is done." 'YesNo' 'Question') -eq 'Yes') { Start-Compile }
    }
    Start-Game $s $hw | Out-Null
})

# ---- sidebar ----
$sidebar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Left'; Width = 200; BackColor = $Side }
$playHost = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Height = 92; BackColor = $Side }
$playHost.Controls.Add($play)
$sidebar.Controls.Add($playHost)
# The "+" next to the brand: the theme's secondary accent (Sunset), or Text on themes where Sunset equals the accent.
function Get-PlusColor { if ($Sunset.ToArgb() -eq $Red.ToArgb()) { $Text } else { $Sunset } }
$brandLbl = New-Lbl 'jaxe' 22 16 160 44 $Red (New-Object Drawing.Font('Segoe UI Semibold', 24))
$plusLbl = New-Lbl '+' 90 16 40 44 (Get-PlusColor) (New-Object Drawing.Font('Segoe UI', 24, [Drawing.FontStyle]::Bold))
$sidebar.Controls.Add($brandLbl)
$sidebar.Controls.Add($plusLbl)
$sidebar.Controls.Add((New-Lbl $(if ($Version) { $Version } else { 'version unknown' }) 25 62 160 20 $Muted (New-Object Drawing.Font('Segoe UI', 8.5))))
# Global search box above the tabs (see Update-GlobalSearch); suggests setting names as you type.
$gsp = New-Object Windows.Forms.Panel -Property @{ Size = (New-Object Drawing.Size(164, 28)); Location = (New-Object Drawing.Point(18, 92)); BackColor = $Panel }
$gtb = New-Object Windows.Forms.TextBox -Property @{ Name = 'jaxeSearch'; Location = (New-Object Drawing.Point(8, 5)); Size = (New-Object Drawing.Size(126, 20)); BackColor = $Panel; ForeColor = $Text; BorderStyle = 'None'; Font = $fSm }
$acs = New-Object Windows.Forms.AutoCompleteStringCollection
$acs.AddRange([string[]]@($labels.Values | Sort-Object -Unique))
$gtb.AutoCompleteCustomSource = $acs
$gtb.AutoCompleteSource = 'CustomSource'
$gtb.AutoCompleteMode = 'None'
$gph = New-Lbl 'Search settings...' 8 5 124 18 $Muted $fSm
$gph.Name = 'jaxePh'; $gph.BackColor = $Panel
Reg-T $gph 'search.placeholder'
$gcl = New-Object Windows.Forms.Button -Property @{ Name = 'jaxeClear'; Text = [string][char]0xD7; Location = (New-Object Drawing.Point(138, 2)); Size = (New-Object Drawing.Size(24, 24)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Muted; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand; Visible = $false; TabStop = $false }
$gcl.FlatAppearance.BorderSize = 0; $gcl.FlatAppearance.MouseOverBackColor = $Line
$script:searchTimer = New-Object Windows.Forms.Timer -Property @{ Interval = 110 }
$script:searchTimer.Add_Tick({
    $script:searchTimer.Stop()
    if (-not $script:searchBusy) { Update-GlobalSearch $gtb.Text }
})
$gtb.Add_TextChanged({
    $box = $this.Parent
    $has = ($this.Text.Length -gt 0)
    $box.Controls['jaxeClear'].Visible = $has
    $box.Controls['jaxePh'].Visible = (-not $has -and -not $this.Focused)
    if ($script:searchBusy) { return }
    $script:searchTimer.Stop()
    if (-not $this.Text.Trim()) { Stop-GlobalSearch $true; return }
    $script:searchTimer.Start()
})
$gtb.Add_GotFocus({ $this.Parent.Controls['jaxePh'].Visible = $false })
$gtb.Add_LostFocus({ $this.Parent.Controls['jaxePh'].Visible = ($this.Text.Length -eq 0) })
$gph.Add_Click({ [void]$gtb.Focus() })
$gcl.Add_Click({ $gtb.Text = ''; [void]$gtb.Focus() })
$gsp.Controls.AddRange(@($gtb, $gph, $gcl))
Add-CardBorder $gsp
$sidebar.Controls.Add($gsp)
$accent = New-Object Windows.Forms.Panel -Property @{ Size = (New-Object Drawing.Size(4, 44)); BackColor = $Red; Location = (New-Object Drawing.Point(0, 146)) }
$sidebar.Controls.Add($accent)
$navNames = 'Play', 'Graphics', 'Detail', 'System', 'Tools', 'Changelog'
for ($i = 0; $i -lt $navNames.Count; $i++) {
    $nb = New-Object Windows.Forms.Button -Property @{ Text = (T ('nav.' + $navNames[$i])); Tag = $i; Location = (New-Object Drawing.Point(0, (146 + 44 * $i))); Size = (New-Object Drawing.Size(200, 44)); FlatStyle = 'Flat'; BackColor = $Side; ForeColor = $Muted; Font = $fBase; TextAlign = 'MiddleLeft'; Cursor = [Windows.Forms.Cursors]::Hand }
    $nb.Padding = New-Object Windows.Forms.Padding(24, 0, 0, 0)
    $nb.FlatAppearance.BorderSize = 0; $nb.FlatAppearance.MouseOverBackColor = $Hover
    $nb.Add_Click({ Select-Page $this.Tag })
    $sidebar.Controls.Add($nb); [void]$navBtns.Add($nb)
}
$accent.BringToFront()
function Select-Page($i) {
    # Picking a tab ends a running search (the typed text goes; the tab asked for opens).
    if ($script:searchActive) { Stop-GlobalSearch $false; Reset-GlobalSearchBox }
    for ($j = 0; $j -lt $pages.Count; $j++) { $pages[$j].Visible = ($j -eq $i) }
    foreach ($nb in $navBtns) {
        $on = ($nb.Tag -eq $i)
        $nb.ForeColor = if ($on) { $White } else { $Muted }
        $nb.BackColor = if ($on) { $NavOn } else { $Side }
    }
    $accent.Top = $script:navTop + $script:navH * $i
    if (Test-AutoHideHelp) { Hide-DescNow } else { $descPanel.Visible = ($i -in 1, 2, 3) }
    Set-RightEdges
}

# ---- form ----
$f = New-Object Windows.Forms.Form -Property @{ Text = "jaxe+ $Version".Trim(); ClientSize = (New-Object Drawing.Size(920, 684)); FormBorderStyle = 'Sizable'; MaximizeBox = $true; MinimumSize = (New-Object Drawing.Size(936, 723)); BackColor = $Bg; ForeColor = $Text; Font = $fBase }
$prop = [Windows.Forms.Control].GetProperty('DoubleBuffered', [Reflection.BindingFlags]'NonPublic,Instance')
$prop.SetValue($f, $true, $null)
$prop.SetValue($pagesHost, $true, $null)
$f.Add_ResizeEnd({ Apply-ScaledLayout })
$ico = Join-Path $Root 'jaxe.ico'
if (Test-Path -LiteralPath $ico) { $f.Icon = New-Object Drawing.Icon($ico) }
New-DesktopShortcut $s
$f.Controls.Add($pagesHost)
$f.Controls.Add($descPanel)
foreach ($hp in @($pages[1], $pages[2], $pages[3], $pgSearch, $descPanel)) { if ($hp) { $hp.Add_MouseLeave({ Start-HelpHide }) } }
$f.Controls.Add($bar)
$f.Controls.Add($sidebar)
$f.Add_FormClosing({
    $script:closing = $true
    # Window size, position and maximized state.
    try {
        $b = if ($f.WindowState -eq 'Normal') { $f.Bounds } else { $f.RestoreBounds }
        [ordered]@{ WinX = $b.X; WinY = $b.Y; WinW = $b.Width; WinH = $b.Height; WinMax = ($f.WindowState -eq 'Maximized') } |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Root 'winpos.json') -Encoding UTF8
    } catch { }
    try { Read-Form; Save-Settings $s } catch { }
})
# Accent line across the top: the sunset gradient on Purple (purple, magenta, coral pink, coral, orange, warm yellow),
# a solid accent line on the other themes. Always visible, so the layout never shifts between themes.
$band = New-Object Windows.Forms.Panel -Property @{ Dock = 'Top'; Height = 5; BackColor = $Red; Visible = $true }
$band.Add_Paint({ param($o, $ev)
    $r = $o.ClientRectangle; if ($r.Width -le 0 -or $r.Height -le 0) { return }
    if (-not $Gradient) { $ev.Graphics.FillRectangle($script:brRed, $r); return }
    $br = New-Object Drawing.Drawing2D.LinearGradientBrush($r, $SunPurple, $SunYellow, [single]0)
    $blend = New-Object Drawing.Drawing2D.ColorBlend(6)
    $blend.Colors = [Drawing.Color[]]@($SunPurple, $Red, $SunCoralPink, $SunCoral, $SunOrange, $SunYellow); $blend.Positions = [single[]]@(0, 0.2, 0.4, 0.6, 0.8, 1)
    $br.InterpolationColors = $blend; $ev.Graphics.FillRectangle($br, $r); $br.Dispose()
})
$band.Add_Resize({ $this.Invalidate() })
$f.Controls.Add($band)
# Windows 11, dark themes: title bar tinted to the theme with light text (older Windows ignores these).
function Set-TitleBarTheme {
    try {
        $v = 1; foreach ($a in 20, 19) { [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, $a, [ref]$v, 4) }
        $tb = @{ Purple = @(0x400A22, 0xECF4FF); Midnight = @(0x1A110C, 0xF8F0E8); Santos = @(0x10120E, 0xEEF2EA)
                 Gold = @(0x0F0C0C, 0xECF2F4); Synth = @(0x19090F, 0xFCEEF8); Red = @(-1, -1); Slate = @(0x181514, 0xF4F0EE) }[$script:CurTheme]
        if ($tb) {
            $cap = [int]$tb[0]; [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, 35, [ref]$cap, 4)
            $txt = [int]$tb[1]; [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, 36, [ref]$txt, 4)
        }
    } catch { }
}
$f.Add_Shown({ Set-TitleBarTheme })

# ---- live theme switch: every colour is swapped in one locked redraw, no restart ----
# (Its variables carry a th prefix: PowerShell scoping is dynamic, so a local named like a script variable,
# e.g. $root for $Root, would be read by Show-Tier and Get-Launch below it.)
function Switch-Theme($name) {
    $WM_SETREDRAW = 0x000B
    [void][jaxeLauncher.Win32]::SendMessage($f.Handle, $WM_SETREDRAW, 0, 0)
    try {
        Set-ThemePalette $name
        $thOld = $script:PalPrev
        $thNew = [ordered]@{ Bg = $script:Bg; Side = $script:Side; Card = $script:Card; Panel = $script:Panel; Line = $script:Line; Text = $script:Text
            Muted = $script:Muted; Red = $script:Red; Hover = $script:Hover; Sunset = $script:Sunset; Peach = $script:Peach }
        # Old colour (ARGB) -> new colour; the first role listed wins where two roles shared a colour.
        $thMap = @{}
        foreach ($thRole in 'Bg', 'Side', 'Card', 'Panel', 'Line', 'Text', 'Muted', 'Red', 'Hover', 'Sunset', 'Peach') {
            $thK = $thOld[$thRole].ToArgb(); if (-not $thMap.ContainsKey($thK)) { $thMap[$thK] = $thNew[$thRole] }
        }
        # Phase 1: read every control's colours; phase 2: write them (so inherited colours cannot be mapped twice).
        $thAll = New-Object 'System.Collections.Generic.List[System.Windows.Forms.Control]'
        $thSeen = New-Object 'System.Collections.Generic.HashSet[System.Windows.Forms.Control]'
        $thWalk = $null
        $thWalk = { param($thC) if (($thC -is [Windows.Forms.Control]) -and $thSeen.Add($thC)) { $thAll.Add($thC); foreach ($thCh in $thC.Controls) { & $thWalk $thCh } } }
        foreach ($thRt in $f, $sidebar, $bar, $descPanel, $gsp) { if ($thRt) { & $thWalk $thRt } }
        foreach ($thPg in $pages) { if ($thPg) { & $thWalk $thPg } }
        if ($pgSearch) { & $thWalk $pgSearch }
        $thTodo = New-Object 'System.Collections.Generic.List[object]'
        foreach ($thC in $thAll) {
            foreach ($thProp in 'BackColor', 'ForeColor') {
                $thCur = $thC.$thProp
                if ($thCur.A -gt 0 -and $thMap.ContainsKey($thCur.ToArgb())) { $thTodo.Add(@($thC, $thProp, $thMap[$thCur.ToArgb()])) }
            }
            if ($thC -is [Windows.Forms.Button]) {
                foreach ($thProp in 'BorderColor', 'MouseOverBackColor', 'MouseDownBackColor') {
                    $thCur = $thC.FlatAppearance.$thProp
                    if ($thCur.A -gt 0 -and $thMap.ContainsKey($thCur.ToArgb())) { $thTodo.Add(@($thC.FlatAppearance, $thProp, $thMap[$thCur.ToArgb()])) }
                }
            }
        }
        foreach ($thI in $thTodo) { try { $thI[0].($thI[1]) = $thI[2] } catch { } }

        # Pieces whose colour is not a plain palette role.
        $f.BackColor = $Bg; $f.ForeColor = $Text
        $accent.BackColor = $Red
        $brandLbl.ForeColor = $Red; $plusLbl.ForeColor = (Get-PlusColor)
        Update-DarkBarTheme
        $play.BackColor = $Peach; $play.ForeColor = $PlayFg; $play.FlatAppearance.MouseOverBackColor = $PlayHover
        $play.Font = if ($Gradient) { New-Object Drawing.Font('Segoe UI Black', 13.5) } else { New-Object Drawing.Font('Segoe UI Semibold', 12.5) }
        $play.Tag = $null
        Set-SidebarScale (Get-UiMult) -Force
        $band.BackColor = $Red; $band.Visible = $true
        foreach ($thC in $boxes.Values) {
            if ($thC.Name -eq 'jaxeSlider') { Set-Slider $thC ([string]$thC.Tag) }
            elseif ($thC -is [Windows.Forms.Panel]) { Set-Seg $thC ([string]$thC.Tag) }
        }
        Set-RightEdges

        # Repaint every custom-painted panel, slider, card and button.
        foreach ($thC in $thAll) { $thC.Invalidate() }
        # The Santos wallpaper appears or goes with the theme: repaint the host and every page whole.
        $pagesHost.Invalidate($true); foreach ($thPg in $pages) { $thPg.Invalidate($true) }; $pgSearch.Invalidate($true)
        Set-RightEdges
        Set-TitleBarTheme
        $script:ready = $true
        Show-Tier
        if (-not $script:searchActive) {
            $thCur = 0
            for ($thJ = 0; $thJ -lt $pages.Count; $thJ++) { if ($pages[$thJ].Visible) { $thCur = $thJ; break } }
            Select-Page $thCur
        }
        $f.PerformLayout()
    } finally {
        [void][jaxeLauncher.Win32]::SendMessage($f.Handle, $WM_SETREDRAW, 1, 0)
        $f.Invalidate($true)
        $f.Refresh()
    }
}


# ---- live language switch: every text is read again through T, no restart ----
function Apply-Language {
    $f.SuspendLayout()
    try {
        foreach ($alK in @($labels.Keys)) { $labels[$alK] = T "lbl.$alK" }
        foreach ($alK in @($help.Keys)) { $help[$alK] = T "help.$alK" }
        foreach ($alK in @($rowLabels.Keys)) {
            $alL = $rowLabels[$alK]; if (-not $alL) { continue }
            $alMark = if ($alL.Text.StartsWith($Bullet)) { $Bullet } else { '' }
            $alL.Text = $alMark + $labels[$alK]
        }
        foreach ($alR in @($script:trList)) {
            try { $alR.C.($alR.Prop) = $alR.Pre + (T $alR.K) } catch { }
            try { $alR.C.Invalidate() } catch { }
        }
        for ($alJ = 0; $alJ -lt $navNames.Count; $alJ++) { $navBtns[$alJ].Text = T ('nav.' + $navNames[$alJ]) }
        Update-SlotButtons
        try { if ($script:logMode -eq 'mods' -and $logText) { $logText.Text = (Get-LogMods); $logText.SelectionStart = 0; $logText.SelectionLength = 0 } } catch { }
        try { if ($script:logMode -eq 'release' -and $logText -and $script:relText) { $logText.Text = (Get-ReleaseDisplay); $logText.SelectionStart = 0; $logText.SelectionLength = 0 } } catch { }
        try { $acs.Clear(); $acs.AddRange([string[]]@($labels.Values | Sort-Object -Unique)) } catch { }
        Show-Tier
        if ($boxes['Language']) { Set-Desc 'Language' }
    } finally { $f.ResumeLayout($true) }
}

$script:ready = $true
Update-Folder
Select-Page 0
Show-Tier
$work = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
$f.StartPosition = 'Manual'
$wp = $null
try { $wpFile = Join-Path $Root 'winpos.json'; if (Test-Path -LiteralPath $wpFile) { $wp = Get-Content -LiteralPath $wpFile -Raw | ConvertFrom-Json } } catch { $wp = $null }
if ($wp -and $null -ne $wp.WinW -and $null -ne $wp.WinH -and $null -ne $wp.WinX -and $null -ne $wp.WinY -and [int]$wp.WinW -ge 936 -and [int]$wp.WinH -ge 723) {
    $rw = [math]::Min([int]$wp.WinW, $work.Width)
    $rh = [math]::Min([int]$wp.WinH, $work.Height)
    $rx = [math]::Max($work.X, [math]::Min([int]$wp.WinX, $work.Right - $rw))
    $ry = [math]::Max($work.Y, [math]::Min([int]$wp.WinY, $work.Bottom - $rh))
    $f.Bounds = New-Object Drawing.Rectangle($rx, $ry, $rw, $rh)
    if ($wp.WinMax -eq $true) { $f.WindowState = 'Maximized' }
} else {
    if ($f.Height -gt $work.Height) { $f.Height = $work.Height }
    $f.Location = New-Object Drawing.Point(($work.X + [math]::Max(0, ($work.Width - $f.Width) / 2)), ($work.Y + [math]::Max(0, ($work.Height - $f.Height) / 2)))
}
Apply-ScaledLayout
$f.Add_Shown({ Apply-ScaledLayout })
# After a crash (jaxe's crashes.log or the game's own crash report newer than the last one asked about), the
# launcher offers to save the logs zip to the desktop at its next start: players rarely find a logs button.
function Ask-CrashUpload {
    if (-not $TitleId) { return }
    $data = Join-Path $Root "data\$TitleId"
    $last = @(Get-Item -LiteralPath (Join-Path $data 'crashes.log') -ErrorAction SilentlyContinue) +
        @(Get-ChildItem -LiteralPath (Join-Path $data 'temp') -Filter '*.crash.log' -File -ErrorAction SilentlyContinue) |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $last) { return }
    $stamp = $last.LastWriteTimeUtc.Ticks.ToString()
    if ($s.CrashSeen -eq $stamp) { return }
    $first = -not $s.CrashSeen
    $s.CrashSeen = $stamp; Save-Settings $s
    # (An install updated from a build without this asks nothing about crashes from before it.)
    if ($first -and $last.LastWriteTime -lt (Get-Date).AddDays(-1)) { return }
    # A normal close or quit is no crash (players were asked after every exit): the newest run log says how it ended.
    $run = Get-ChildItem -LiteralPath (Join-Path $Root 'logs') -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($run -and $run.LastWriteTime -ge $last.LastWriteTime.AddMinutes(-2) -and
        (Select-String -LiteralPath $run.FullName -Pattern 'title: suspending \((window closed|quit)' -Quiet) -and
        -not (Select-String -LiteralPath $run.FullName -Pattern 'device removed|unhandled exception|panicked' -Quiet)) { return }
    if ((Show-Msg "The game crashed last time.`n`nSave the logs to your desktop for a bug report? They show what you were doing (mission, place) and why it crashed." 'YesNo' 'Question') -eq 'Yes') { Save-Logs }
    # A 'device removed' crash (the card's driver stopped the game) with the AMD crash fix off on this card: offer it.
    # (Players' 07.2 logs: most crashes on RX 7000/9000 were these; the fix stays opt-in there, as it made shadows
    # under bridges flicker on an RX 9070 XT.)
    if ($s.CrashFix -eq 'Auto' -and $hw.Gen -ne 'RDNA2') {
        $err = Get-ChildItem -LiteralPath (Join-Path $Root 'logs') -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($err -and (Select-String -LiteralPath $err.FullName -Pattern 'device removed' -SimpleMatch -Quiet)) {
            if ((Show-Msg "The crash was the graphics driver stopping the game ('device removed').`n`nTurn on the AMD crash fix for this card? It often stops these crashes; it can make some shadows flicker, and the next start builds the shaders again once (a few minutes). (Graphics > AMD crash fix: set it back to Auto to undo.)" 'YesNo' 'Question') -eq 'Yes') {
                $s.CrashFix = 'On (all AMD cards)'; Save-Settings $s
                if ($boxes -and $boxes.Contains('CrashFix')) { Set-Val 'CrashFix' }
            }
        }
    }
}
if (-not $NoGui) { try { Ask-CrashUpload } catch { } }
$f.KeyPreview = $true
$f.Add_KeyDown({
    param($o, $ev)
    $typing = ($f.ActiveControl -is [Windows.Forms.TextBoxBase])
    if ($ev.KeyCode -eq 'Escape') {
        if ($typing) {
            # In a search box Esc also clears it, which shows every row again.
            if ($f.ActiveControl.Name -eq 'jaxeSearch' -and $f.ActiveControl.Text.Length -gt 0) { $f.ActiveControl.Text = '' }
            [void]$sidebar.Focus()
            if ($f.ActiveControl -is [Windows.Forms.TextBoxBase]) { try { $f.ActiveControl = $navBtns[0] } catch { } }
            $ev.Handled = $true; $ev.SuppressKeyPress = $true
        }
        return
    }
    if ($ev.KeyCode -eq 'F5' -or ($ev.Control -and $ev.KeyCode -eq 'Return')) {
        if ($play.Enabled) { $play.PerformClick() }
        $ev.Handled = $true; $ev.SuppressKeyPress = $true
        return
    }
    if ($ev.Control -and $ev.KeyCode -eq 'Tab') {
        $cur = 0
        for ($j = 0; $j -lt $pages.Count; $j++) { if ($pages[$j].Visible) { $cur = $j; break } }
        $next = if ($ev.Shift) { ($cur + $pages.Count - 1) % $pages.Count } else { ($cur + 1) % $pages.Count }
        Select-Page $next
        $ev.Handled = $true; $ev.SuppressKeyPress = $true
        return
    }
    if ($ev.Control -and $ev.KeyCode -eq 'F') {
        [void]$gtb.Focus(); $gtb.SelectAll()
        $ev.Handled = $true; $ev.SuppressKeyPress = $true
        return
    }
    if ($typing -or $ev.Control -or $ev.Alt -or $ev.Shift) { return }
    if (($f.ActiveControl -is [Windows.Forms.ComboBox]) -and $f.ActiveControl.DroppedDown) { return }
    if ($ev.KeyCode.ToString() -match '^(?:D|NumPad)([1-6])$') {
        $idx = [int]$Matches[1] - 1
        if ($idx -lt $pages.Count) { Select-Page $idx; $ev.Handled = $true; $ev.SuppressKeyPress = $true }
    }
})
# ---- controller in the launcher (XInput) ----
# D-pad or left stick: up/down move between the settings (an accent frame shows where), left/right change the value
# (pills, sliders, lists) or move along a line of buttons. A: press the button, open a list, cycle a pill, slider to
# Profile and back. B: close a list, leave a text box. LB / RB: previous / next tab. Start: Play. Right stick: scroll.
# In a message box or dialog: the d-pad moves, A = Enter, B = Esc. Only while a launcher window is in front, so the
# game's own use of the controller never reaches it.
$script:padOk = $false
try {
    Add-Type -Namespace jaxeLauncher -Name Pad -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)] public struct XState { public uint Packet; public ushort Buttons; public byte LT; public byte RT; public short LX; public short LY; public short RX; public short RY; }
[DllImport("xinput1_4.dll", EntryPoint = "XInputGetState")] static extern uint Get14(uint i, out XState s);
[DllImport("xinput9_1_0.dll", EntryPoint = "XInputGetState")] static extern uint Get91(uint i, out XState s);
[DllImport("user32.dll")] static extern System.IntPtr GetForegroundWindow();
[DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(System.IntPtr h, out uint pid);
[DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, System.UIntPtr extra);
static int lib = 0, pad = -1, nextScan = 0;
static uint me = (uint)System.Diagnostics.Process.GetCurrentProcess().Id;
public static int RY;
static bool One(int i, out XState s) {
    s = new XState();
    if (lib == 2) return false;
    try { return (lib == 0 ? Get14((uint)i, out s) : Get91((uint)i, out s)) == 0; }
    catch (System.DllNotFoundException) { lib++; return One(i, out s); }
    catch (System.EntryPointNotFoundException) { lib++; return One(i, out s); }
}
// Buttons of the controller in use (the left stick folded into the d-pad bits), or -1 with none.
public static int Read() {
    XState s = new XState();
    if (pad < 0 || !One(pad, out s)) {
        pad = -1; RY = 0;
        int now = System.Environment.TickCount;
        if (now - nextScan < 0) return -1;
        nextScan = now + 1000;
        for (int i = 0; i < 4 && pad < 0; i++) if (One(i, out s)) pad = i;
        if (pad < 0) return -1;
    }
    int b = s.Buttons;
    if (s.LY > 16000) b |= 1;
    if (s.LY < -16000) b |= 2;
    if (s.LX < -16000) b |= 4;
    if (s.LX > 16000) b |= 8;
    RY = s.RY;
    return b;
}
public static System.IntPtr Front() { return GetForegroundWindow(); }
public static bool Ours() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p == me; }
public static void Key(byte vk, bool shift) {
    uint ext = (vk >= 0x21 && vk <= 0x28) ? 1u : 0u;
    if (shift) keybd_event(0x10, 0, 0, System.UIntPtr.Zero);
    keybd_event(vk, 0, ext, System.UIntPtr.Zero);
    keybd_event(vk, 0, ext | 2u, System.UIntPtr.Zero);
    if (shift) keybd_event(0x10, 0, 2, System.UIntPtr.Zero);
}
'@
    $script:padOk = $true
} catch { }
$script:padPrev = 0; $script:padRep = @{ 1 = 0; 2 = 0; 4 = 0; 8 = 0 }; $script:padCtl = $null; $script:padRing = $null
function Get-PadPage { foreach ($pg in (@($pages) + @($pgSearch))) { if ($pg -and $pg.Visible) { return $pg } }; $null }
# A pill row: a panel of buttons whose Tag is the value of one of them.
function Test-PadSeg($c) {
    if ($c -isnot [Windows.Forms.Panel] -or $c.Name -eq 'jaxeSlider' -or $c.Controls.Count -lt 2) { return $false }
    foreach ($b in $c.Controls) { if ($b -isnot [Windows.Forms.Button]) { return $false } }
    foreach ($b in $c.Controls) { if ([string]$b.Tag -eq [string]$c.Tag) { return $true } }
    $false
}
# What the controller can stop on in a page, top to bottom and left to right, with the line each is on.
function Get-PadTargets($pg) {
    $found = New-Object Collections.ArrayList
    $walk = {
        param($ctl)
        foreach ($c in $ctl.Controls) {
            if (-not $c.Visible) { continue }
            if ($c.Name -eq 'jaxeSlider' -or (Test-PadSeg $c) -or $c -is [Windows.Forms.ButtonBase] -or $c -is [Windows.Forms.TextBoxBase] -or $c -is [Windows.Forms.ListControl]) {
                if ($c.Enabled) { [void]$found.Add($c) }
                continue
            }
            if ($c.Controls.Count) { & $walk $c }
        }
    }
    & $walk $pg
    $pts = @(foreach ($c in $found) { $p = $pg.PointToClient($c.PointToScreen([Drawing.Point]::Empty)); [pscustomobject]@{ C = $c; X = $p.X; Y = $p.Y; Row = 0 } })
    $pts = @($pts | Sort-Object Y, X)
    $row = 0; $y0 = $null
    foreach ($t in $pts) { if ($null -ne $y0 -and ($t.Y - $y0) -gt 14) { $row++; $y0 = $t.Y } elseif ($null -eq $y0) { $y0 = $t.Y }; $t.Row = $row }
    @($pts | Sort-Object Row, X)
}
function Show-PadRing($pg, $c) {
    if (-not $script:padRing) { $script:padRing = @(1..4 | ForEach-Object { New-Object Windows.Forms.Panel -Property @{ BackColor = $Red; Enabled = $false } }) }
    $p = $pg.PointToClient($c.PointToScreen([Drawing.Point]::Empty))
    $m = 3; $th = 2
    $rx = $p.X - $m; $ry = $p.Y - $m; $rw = $c.Width + 2 * $m; $rh = $c.Height + 2 * $m
    $rects = @(
        (New-Object Drawing.Rectangle($rx, $ry, $rw, $th)), (New-Object Drawing.Rectangle($rx, ($ry + $rh - $th), $rw, $th)),
        (New-Object Drawing.Rectangle($rx, $ry, $th, $rh)), (New-Object Drawing.Rectangle(($rx + $rw - $th), $ry, $th, $rh)))
    for ($q = 0; $q -lt 4; $q++) {
        $r = $script:padRing[$q]
        if ($r.Parent -ne $pg) { $pg.Controls.Add($r) }
        $r.Bounds = $rects[$q]; $r.Visible = $true; $r.BringToFront()
    }
}
function Hide-PadRing { if ($script:padRing) { foreach ($r in $script:padRing) { $r.Visible = $false } }; $script:padCtl = $null }
function Set-PadTarget($pg, $c) {
    $script:padCtl = $c
    if ($c.AccessibleDescription) { try { Set-Desc $c.AccessibleDescription } catch { } }
    try { $pg.ScrollControlIntoView($c) } catch { }
    Show-PadRing $pg $c
}
# Left / right on a value: the next pill, slider step or list item. $true when the target holds a value.
function Step-PadValue($c, $d) {
    if ($c -is [Windows.Forms.ComboBox]) {
        $n = [math]::Max(0, [math]::Min($c.Items.Count - 1, $c.SelectedIndex + $d))
        if ($n -ne $c.SelectedIndex) { $c.SelectedIndex = $n }
        return $true
    }
    if ($c.Name -eq 'jaxeSlider') {
        $k = $c.AccessibleDescription; $st = @($sliderSteps[$k])
        if ([string]$c.Tag -eq 'Profile') { $n = [int]$sliderLast[$k] }
        else {
            $ix = [array]::IndexOf($st, [string]$c.Tag)
            $n = [math]::Max(0, [math]::Min($st.Count - 1, $ix + $d))
            if ($n -eq $ix) { return $true }
        }
        Set-Slider $c ([string]$st[$n]); Show-Tier
        return $true
    }
    if (Test-PadSeg $c) {
        $bs = @($c.Controls | Sort-Object Left)
        $ix = 0; for ($q = 0; $q -lt $bs.Count; $q++) { if ([string]$bs[$q].Tag -eq [string]$c.Tag) { $ix = $q } }
        $n = [math]::Max(0, [math]::Min($bs.Count - 1, $ix + $d))
        if ($n -ne $ix) { $bs[$n].PerformClick() }
        return $true
    }
    $false
}
function Move-Pad($m) {
    $c = $script:padCtl
    if ($c -is [Windows.Forms.ComboBox] -and $c.DroppedDown -and $m -le 2) { [void](Step-PadValue $c $(if ($m -eq 1) { -1 } else { 1 })); return }
    $pg = Get-PadPage; if (-not $pg) { return }
    $ts = @(Get-PadTargets $pg); if (-not $ts.Count) { return }
    $cur = -1; for ($q = 0; $q -lt $ts.Count; $q++) { if ($ts[$q].C -eq $c) { $cur = $q; break } }
    if ($cur -lt 0) { Set-PadTarget $pg $ts[0].C; return }
    if ($m -ge 4) {
        $d = if ($m -eq 8) { 1 } else { -1 }
        if (Step-PadValue $c $d) { Show-PadRing $pg $c; return }
        $n = $cur + $d
        if ($n -ge 0 -and $n -lt $ts.Count -and $ts[$n].Row -eq $ts[$cur].Row) { Set-PadTarget $pg $ts[$n].C }
        return
    }
    $want = $ts[$cur].Row + $(if ($m -eq 2) { 1 } else { -1 })
    $x0 = $ts[$cur].X
    $best = $ts | Where-Object { $_.Row -eq $want } | Sort-Object { [math]::Abs($_.X - $x0) } | Select-Object -First 1
    if ($best) { Set-PadTarget $pg $best.C }
}
function Invoke-PadA {
    $c = $script:padCtl
    if (-not $c -or -not $c.Visible) { Move-Pad 2; return }
    if ($c -is [Windows.Forms.ComboBox]) { if ($c.DroppedDown) { $c.DroppedDown = $false } else { [void]$c.Focus(); $c.DroppedDown = $true }; return }
    if ($c.Name -eq 'jaxeSlider') { $c.Controls[0].PerformClick(); return }
    if (Test-PadSeg $c) {
        $bs = @($c.Controls | Sort-Object Left)
        $ix = 0; for ($q = 0; $q -lt $bs.Count; $q++) { if ([string]$bs[$q].Tag -eq [string]$c.Tag) { $ix = $q } }
        $bs[($ix + 1) % $bs.Count].PerformClick(); return
    }
    if ($c -is [Windows.Forms.CheckBox]) { $c.Checked = -not $c.Checked; return }
    if ($c -is [Windows.Forms.Button] -or $c -is [Windows.Forms.RadioButton]) { $c.PerformClick(); return }
    if ($c -is [Windows.Forms.TextBoxBase]) { [void]$c.Focus() }
}
function Invoke-PadB {
    $c = $script:padCtl
    if ($c -is [Windows.Forms.ComboBox] -and $c.DroppedDown) { $c.DroppedDown = $false; return }
    if ($f.ActiveControl -is [Windows.Forms.TextBoxBase]) { [void]$sidebar.Focus() }
}
# A message box or another launcher window: keys.
function Send-PadDir($m) {
    $af = [Windows.Forms.Form]::ActiveForm
    $ac = if ($af) { $af.ActiveControl } else { $null }
    $vk = @{ 1 = 0x26; 2 = 0x28; 4 = 0x25; 8 = 0x27 }[$m]
    $list = (-not $af) -or ($ac -is [Windows.Forms.ListBox]) -or ($ac -is [Windows.Forms.ListView]) -or ($ac -is [Windows.Forms.TreeView]) -or (($ac -is [Windows.Forms.ComboBox]) -and $ac.DroppedDown)
    if ($m -le 2 -and -not $list) { [jaxeLauncher.Pad]::Key(0x09, ($m -eq 1)) } else { [jaxeLauncher.Pad]::Key([byte]$vk, $false) }
}
function Step-Pad {
    $b = [jaxeLauncher.Pad]::Read()
    if ($b -lt 0) { $script:padPrev = 0; return }
    if (-not [jaxeLauncher.Pad]::Ours()) { $script:padPrev = $b; return }
    $press = $b -band (-bnot $script:padPrev); $script:padPrev = $b
    $main = ([jaxeLauncher.Pad]::Front() -eq $f.Handle)
    $now = [Environment]::TickCount
    foreach ($m in 1, 2, 4, 8) {
        if (-not ($b -band $m)) { continue }
        if ($press -band $m) { $script:padRep[$m] = $now + 380 }
        elseif (($now - $script:padRep[$m]) -ge 0) { $script:padRep[$m] = $now + 110 }
        else { continue }
        if ($main) { Move-Pad $m } else { Send-PadDir $m }
    }
    if (-not $main) {
        if ($press -band 0x1000) {
            $af = [Windows.Forms.Form]::ActiveForm
            if ($af -and $af.ActiveControl -is [Windows.Forms.ButtonBase]) { [jaxeLauncher.Pad]::Key(0x20, $false) } else { [jaxeLauncher.Pad]::Key(0x0D, $false) }
        }
        if ($press -band 0x2000) { [jaxeLauncher.Pad]::Key(0x1B, $false) }
        return
    }
    if ($press -band 0x1000) { Invoke-PadA }
    if ($press -band 0x2000) { Invoke-PadB }
    if ($press -band 0x0300) {
        $cur = 0
        for ($j = 0; $j -lt $pages.Count; $j++) { if ($pages[$j].Visible) { $cur = $j; break } }
        $next = if ($press -band 0x0100) { ($cur + $pages.Count - 1) % $pages.Count } else { ($cur + 1) % $pages.Count }
        Hide-PadRing; Select-Page $next
    }
    if (($press -band 0x0010) -and $play.Enabled) { $play.PerformClick() }
    $ry = [jaxeLauncher.Pad]::RY
    if ([math]::Abs($ry) -gt 9000) {
        $pg = Get-PadPage
        if ($pg -and $pg.AutoScroll) {
            $sp = $pg.AutoScrollPosition
            $pg.AutoScrollPosition = New-Object Drawing.Point((-$sp.X), [math]::Max(0, (-$sp.Y - [int]($ry / 1200))))
        }
    }
}
if ($script:padOk) {
    $script:padTimer = New-Object Windows.Forms.Timer -Property @{ Interval = 40 }
    $script:padTimer.Add_Tick({ try { Step-Pad } catch { } })
    $script:padTimer.Start()
}
$f.Add_Activated({ try { [void](Sync-FromGame) } catch { }; Update-Status })
Update-Status $true
[void]$f.ShowDialog()
[Environment]::Exit(0)
} catch {
    [void][Windows.Forms.MessageBox]::Show("The launcher hit an error:`n`n$($_.Exception.Message)`n`n$($_.InvocationInfo.PositionMessage)", 'jaxe', 'OK', 'Error')
    [Environment]::Exit(1)
}
