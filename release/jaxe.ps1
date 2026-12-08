# jaxe launcher: picks a profile (High end or Low end), writes the game's settings, runs the game.
# Settings live in jaxe.ini beside this file; every run writes logs\run-<time>.log and logs\settings-<time>.txt.
param([switch]$NoGui, [int]$Tune = 0)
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
$Version = if (Test-Path "$Root\version.txt") { (Get-Content "$Root\version.txt" -Raw).Trim() } else { '' }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') { [Windows.Forms.MessageBox]::Show($text, 'jaxe', $buttons, $icon) }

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
    Controls = 'Auto'; Overlay = 'Off'; Intro = 'Skip'; Ultrawide = 'Off'; Prompts = 'Auto'; FirstPerson = 'Off'; Hdr = 'Off'; FsrVersion = 'Auto'; RayTracing = 'Profile'; CrashData = 'Off'; Extra = ''; Shortcut = ''; CacheDir = ''; SmoothOnce = ''; Theme = 'Purple'; CrashSeen = ''; StreamBudget = 'Auto'; Vignette = 'Off'; CompileThreads = 'Auto'; Coop = 'Off'; DepthOfField = 'Off'; Ultimate = 'On'; Mods = 'On'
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
function Save-Settings($s) { $s.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" } | Set-Content $Ini -Encoding UTF8 }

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

function Get-Profile($hw, $s) {
    if ($s.Profile -ne 'Auto') { return $s.Profile }
    if ($hw.VramGB -lt 12 -or $hw.RamGB -lt 24) { 'Low end' } else { 'High end' }
}

# What a launch uses: environment, command line, game settings and a one-line summary.
function Get-Launch($hw, $s) {
    $prof = Get-Profile $hw $s
    $low = $prof -eq 'Low end'
    $e = [ordered]@{}; $opti = $null
    $game = @{}; foreach ($k in $GameKeys) { $game[$k] = if ($low -and $LowGame[$k]) { $LowGame[$k] } elseif (-not $low -and $HighGame[$k]) { $HighGame[$k] } else { 'default' } }
    # The Detail page's picks over the profile's (each written to the game's settings file).
    # Motion blur off by default on both profiles (players asked; it smears at these frame rates).
    $game['motion_blur'] = 'off'
    foreach ($k in @($s.Keys)) { if ($k -like 'D_*' -and $s[$k] -and $s[$k] -ne 'Profile') { $game[$k.Substring(2)] = $s[$k] } }
    $pick = { param($v, $hi, $lo) if ($v -eq 'Profile') { if ($low) { $lo } else { $hi } } else { $v } }
    $console = & $pick $s.Console 'Series X' 'Series S'
    $rate = & $pick $s.FrameRate '60' '60'
    $res = & $pick $s.Resolution '1080p' '1080p'
    # Monitor: the primary monitor's height at 16:9, at most 4K (the game's own size). A 4K output on a 1440p
    # monitor drew 2.25x the pixels the monitor shows (RX 9070 XT spin bench: 36 fps 4K, 52 fps 1440p, same look).
    if ($res -eq 'Monitor') {
        $h = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds.Height
        $res = if ($h -ge 2160) { 'Game' } elseif ($h -ge 1440) { '1440p' } else { '1080p' }
    }
    $up = & $pick $s.Upscaler 'FSR' 'FSR'
    # Low end renders at half size (FSR Performance), as up to 06.13: native at 1080p (07.2-08.1) drew 4x the pixels and
    # weak cards lost the most there (players: 25-40 fps on 06.13, 17-23 after). High end keeps native (anti-aliasing only).
    $uq = & $pick $s.UpscaleQuality 'Native' 'Performance'
    # Native (anti-aliasing only) is the profiles' pick at 1080p. Above it FSR Quality: 4K renders at 1440p and 1440p
    # at 960p, as before 07.2 (native 4K rendered 2.25x the pixels for a look players could not tell apart).
    if (-not $low -and $s.UpscaleQuality -eq 'Profile' -and $res -notin '1080p', '936p', '720p') { $uq = 'Quality' }
    # 30 game, 60 shown: the game runs at its own 30 (its clock steps in 1/30 s, so above 30 everything runs fast),
    # FSR frame generation shows 60. Needs an upscaler of ours; frame generation set here unless one was picked.
    $fg30 = $rate -eq '30 game, 60 shown'
    $e.JAXE_FRAME_RATE = if ($rate -eq 'Uncapped') { '0' } elseif ($fg30) { '30' } else { $rate }
    # XeSS frame generation for it (testers: FSR's generated frames came out uneven, looking like 30; XeSS's do not).
    $fgPick = if ($fg30 -and $s.FrameGen -eq 'Off') { 'XeSS 2x' } else { $s.FrameGen }
    $uw = Get-UltrawideSize $s.Ultrawide
    if ($uw) { $e.JAXE_ULTRAWIDE_DLL = $UwDll; $res = "$uw ultrawide" }
    elseif ($res -ne 'Game') { $e.JAXE_RESOLUTION = switch ($res) { '4K' { '3840x2160' } '1440p' { '2560x1440' } '936p' { '1664x936' } '720p' { '1280x720' } default { '1920x1080' } } }
    if ($up -in 'FSR', 'XeSS') { $e.JAXE_UPSCALER = $up.ToLower(); if ($uq -ne 'Game') { $e.JAXE_UPSCALER_SCALE = switch ($uq) { 'Native' { '1.0' } 'Quality' { '0.6667' } 'Balanced' { '0.58' } default { '0.5' } } } }
    else { $e.JAXE_UPSCALER = 'off' }  # Game or Off: none of ours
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
        if ($native) { $e.JAXE_UPSCALER_SCALE = '1.0'; $uq = 'Native' }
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
    # FSR version picked by hand, on any card (Auto: the newest the driver offers). Upscaler and frame generation.
    if ($s.FsrVersion -match '^(\d\.\d)') {
        $e.JAXE_FSR_VERSION = $Matches[1]
        if ($e.JAXE_FRAME_GENERATOR -eq 'fsr') { $e.JAXE_FSR_FG_VERSION = $Matches[1] }
    }
    # Borderless (No Signal fix): for 240Hz+ DSC monitors that go black when the game takes the screen: the window 1px
    # short and no tearing keep Windows composing (a little less smooth; the taskbar can show).
    if ($s.Window -like 'Borderless (*') { $e.JAXE_DISPLAY_MODE = 'borderless'; $e.JAXE_BORDERLESS_SHORT = 1; $e.JAXE_NO_TEARING = 1 }
    else { $e.JAXE_DISPLAY_MODE = $s.Window.ToLower() }
    # The game's own 'borderless' setting (settings.ini, F10) switched a Windowed pick to borderless at once: the
    # launcher's pick decides at every start (the env value wins over the file's; Alt+Enter still switches in game).
    $e.JAXE_BORDERLESS = if ($s.Window -eq 'Windowed') { '0' } else { '1' }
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
    # AMD crash fix (RX 6000 "device removed" seconds into the world; RX 7000/9000 gun shop, diving and shooting range
    # crashes): descriptor heap indices read as one value per wave, and mesh programs declare the counts they really
    # write. Auto = on for RX 6000 only: on an RX 9070 XT it made shadows under bridges flicker with the camera still
    # (crash fix off: none). On = every AMD card (for those crashes).
    if ($s.CrashFix -eq 'On (all AMD cards)' -or ($s.CrashFix -eq 'Auto' -and $hw.Gen -eq 'RDNA2')) { $e.JAXE_HEAP_FIRST_LANE = 1; $e.JAXE_MESH_COUNTS = 'exact' }
    elseif ($s.CrashFix -eq 'Off') { $e.JAXE_HEAP_FIRST_LANE = 0 }
    if ($s.CrashData -eq 'On') { $e.JAXE_D3D12_DRED = 1 }
    if ($s.Overlay -eq 'On') { $e.JAXE_PERF_OVERLAY = 1 }
    if ($s.Compile -eq 'Smooth') { $e.JAXE_PIPELINE_SMOOTH = 1 }
    # The automatic frame reset after loads (flicker cure) only with 12 GB+: it makes the renderer's resources again,
    # and on 8 GB cards testers saw the frame rate fall after such a change.
    if ($hw.VramGB -lt 12) { $e.JAXE_LOAD_RESET = '0' }
    if ($s.FirstPerson -eq 'On') { $e.JAXE_FIRST_PERSON = 'on' }
    # The Ultimate edition's upgrade and its add-on pack: owned unless the toggle is Off (saves made with their items need them).
    if ($s.Ultimate -eq 'Off') { $e.JAXE_OWNED_ADDONS = '0' }
    # Mods: every .dll / .asi in mods\ is loaded at the game's start (apps/jaxe mods.rs); Off loads none.
    if ($s.Mods -eq 'Off') { $e.JAXE_NO_MODS = '1' }
    if ($s.Theme -eq 'Red') { $e.JAXE_THEME = 'red' }
    # Two-player co-op (experimental): loaded and waiting; host or join from its own menu in game (F6), LAN or a VPN.
    if ($s.Coop -eq 'On') { $e.JAXE_COOP = 'standby' }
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
    # Advanced switches: KEY=value pairs separated by ';' (values may contain spaces).
    foreach ($kv in ($s.Extra -split ';')) { if ($kv.Trim() -match '^(JAXE_\w+)=(.*)$') { $e[$Matches[1]] = $Matches[2].Trim() } }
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
    if ($s.StreamBudget -eq 'Auto') { $e.JAXE_STREAM_AUTO = 1; $e.JAXE_STREAM_FLOOR_MB = $(if ($console -eq 'Series S') { 2000 } else { 3600 }) }
    if ($s.StreamBudget -match '^\d+$') { $budget = [int]$s.StreamBudget }
    elseif ($s.StreamBudget -match '^(\d+) MB') { $budget = [int]$Matches[1] }
    elseif ($s.StreamBudget -like "Game's own*") { $budget = 0 }
    if ($budget -gt 0) { $cmd += @('--stream-budget', "$budget") }
    $sum = "$prof  |  $console, $(if ($res -eq 'Game') { "game's own size" } else { $res }), $(if ($up -eq 'Game') { "game's FSR" } else { "$up $uq" }), $rate fps"
    if ($fgPick -ne 'Off') { $sum += " + $($fgPick) frame gen" }
    if ($s.Compile -eq 'Smooth') { $sum += ', smooth compiles' }
    if ($s.ModMenu -eq 'On') { $sum += ', mod menu' }
    if ($e.JAXE_ANTILAG2) { $sum += ', Anti-Lag 2' }
    elseif ($s.AntiLag -eq 'On') { $sum += ', Anti-Lag 2 OFF (it works with frame gen Off or FSR 2x only)' }
    [pscustomobject]@{ Env = $e; Cmd = $cmd; Game = $game; Summary = $sum; Opti = $opti }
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
    foreach ($k in @($game.Keys)) {
        $pattern = "(?m)^[ \t]*$k[ \t]*=[ \t]*([^\r\n]*?)[ \t]*\r?$"
        $m = [regex]::Match($text, $pattern)
        $inFile = if ($m.Success) { $m.Groups[1].Value } else { $null }
        $d = "D_$k"
        if ($null -ne $inFile -and $wrote.ContainsKey($k) -and $inFile -ne $wrote[$k] -and $game[$k] -eq $wrote[$k] -and $s.Contains($d) -and $choices[$d] -contains $inFile) {
            $s[$d] = $inFile; $game[$k] = $inFile; $taken = $true
            if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            continue
        }
        if ($m.Success) { $text = [regex]::Replace($text, "(?m)^[ \t]*$k[ \t]*=[^\r\n]*", "$k = $($game[$k])") }
        else { $text = $text.TrimEnd() + "`r`n$k = $($game[$k])`r`n" }
    }
    if ($taken) { Save-Settings $s }
    [IO.File]::WriteAllText($file, $text)
    [IO.File]::WriteAllLines($wroteFile, [string[]]@($game.Keys | ForEach-Object { "$_=$($game[$_])" }))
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
# Menyoo DX12 (MIT, shipped in menyoo\): a dxgi.dll beside the exe with its menyooStuff folder. Put in bin\ only
# while the option is on, taken out when off, so a menu problem can never keep the game from starting.
# The dxgi.dll in bin\ is the launcher's only while bin\menyooStuff\jaxe-copy.txt holds its hash (or, from before
# that file, while it is menyoo\dxgi.dll): a dxgi.dll the player put there (OptiScaler's usual name) is never
# removed, and one in the way of the menu is kept in bin\yours\ and put back when the menu is off.
function Set-ModMenu($on) {
    $src = Join-Path $Root 'menyoo'
    $dll = Join-Path $Bin 'dxgi.dll'
    $mark = Join-Path $Bin 'menyooStuff\jaxe-copy.txt'
    $yours = Join-Path $Bin 'yours'
    $have = Get-Sha256 $dll
    $ours = $have -and ($(if (Test-Path -LiteralPath $mark) { (Get-Content -LiteralPath $mark -Raw).Trim() } else { Get-Sha256 (Join-Path $src 'dxgi.dll') }) -eq $have)
    if ($on -and (Test-Path -LiteralPath (Join-Path $src 'dxgi.dll'))) {
        if ($have -and -not $ours) {
            New-Item -ItemType Directory -Force $yours | Out-Null
            Move-Item -LiteralPath $dll $yours -Force
        }
        Copy-Item -LiteralPath (Join-Path $src 'dxgi.dll') $dll -Force
        # Its folder is copied once: the menu writes its own config, saved outfits and vehicles there.
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'menyooStuff'))) { Copy-Item -LiteralPath (Join-Path $src 'menyooStuff') $Bin -Recurse }
        Set-Content -LiteralPath $mark -Value (Get-Sha256 $dll) -Encoding ASCII
        return
    }
    if ($ours) {
        Remove-Item -LiteralPath $dll -Force
        $kept = Join-Path $yours 'dxgi.dll'
        if (Test-Path -LiteralPath $kept) { Move-Item -LiteralPath $kept $Bin -Force }
    }
    if (Test-Path -LiteralPath $mark) { Remove-Item -LiteralPath $mark -Force }
}

# VISE (MIT; github.com/letilav0/VISE): the mod menu (F4 or Insert) and a script extender for Luau mods. Fetched once
# from its release (pinned, hash-checked) into vise\, not shipped. It loads as the xinput1_4.dll proxy beside the exe,
# so it is in bin\ only while the option is on; its own keyboard layer (vise-mnk) and sample plugin stay out (jaxe maps
# the keyboard). Luau mods go in bin\scripts (Tools > Open VISE Scripts Folder). Measured: no frame-time spikes where
# the menu it replaced had them.
$ViseUrl = 'https://github.com/letilav0/VISE/releases/download/v0.3.1/VISE-Runner-Bundle-0.3.1-windows-x64.zip'
$ViseSha = '22FF9FFBA72709A61097597B82C5112A81E2294E123D322492BD9913B0493031'
$ViseDir = Join-Path $Root 'vise'
function Get-Vise {
    if (Test-Path -LiteralPath (Join-Path $ViseDir 'vise_core.dll')) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-vise-$(Get-Random)"
    try {
        New-Item -ItemType Directory -Force $tmp | Out-Null
        $zip = Join-Path $tmp 'vise.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $ViseUrl -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 300
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $ViseSha) { throw 'the download is not the expected file' }
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'x')
        $src = @(Get-ChildItem -LiteralPath (Join-Path $tmp 'x') -Recurse -Filter 'vise_core.dll') | Select-Object -First 1
        if (-not $src) { throw 'the zip has no vise_core.dll' }
        New-Item -ItemType Directory -Force $ViseDir | Out-Null
        Copy-Item -Path (Join-Path $src.DirectoryName '*') -Destination $ViseDir -Recurse -Force
        Get-ChildItem -LiteralPath $ViseDir -Recurse -File | Unblock-File -ErrorAction SilentlyContinue
        $true
    } catch { $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Set-Vise($on) {
    $proxy = Join-Path $Bin 'xinput1_4.dll'
    $core = Join-Path $Bin 'vise_core.dll'
    if ($on -and (Get-Vise)) {
        foreach ($f in 'xinput1_4.dll', 'vise_core.dll', 'vise-bundle.json') { Copy-Item -LiteralPath (Join-Path $ViseDir $f) $Bin -Force -ErrorAction SilentlyContinue }
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'vise.ini'))) { Copy-Item -LiteralPath (Join-Path $ViseDir 'vise.ini') $Bin -ErrorAction SilentlyContinue }
        foreach ($d in 'profiles', 'licenses') { & robocopy (Join-Path $ViseDir $d) (Join-Path $Bin $d) /E /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null }
        New-Item -ItemType Directory -Force (Join-Path $Bin 'plugins'), (Join-Path $Bin 'scripts') | Out-Null
        foreach ($p in 'vise-luau.asi', 'vise-menu.asi', 'vise-vfs.asi') { Copy-Item -LiteralPath (Join-Path $ViseDir "plugins\$p") (Join-Path $Bin 'plugins') -Force -ErrorAction SilentlyContinue }
        # Its scripts (not the examples): the player's own in bin\scripts are never overwritten.
        & robocopy (Join-Path $ViseDir 'scripts') (Join-Path $Bin 'scripts') /E /XD examples /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        # Bundled community Luau mods (vise-scripts\): copied without overwriting player edits.
        $bundled = Join-Path $Root 'vise-scripts'
        if (Test-Path -LiteralPath $bundled) {
            & robocopy $bundled (Join-Path $Bin 'scripts') /E /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        }
        # Ensure EarnedIt's overlay and Luau script watcher are enabled unless the player set them explicitly.
        $viseIni = Join-Path $Bin 'vise.ini'
        if (Test-Path -LiteralPath $viseIni) {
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
        }
        return $true
    }
    # Off (or not available): the proxy and core go, so nothing of it loads; settings and scripts stay.
    foreach ($f in $proxy, $core) { if ((Test-Path -LiteralPath $f) -and (Test-Path -LiteralPath (Join-Path $ViseDir 'vise_core.dll'))) { Remove-Item -LiteralPath $f -Force -ErrorAction SilentlyContinue } }
    $false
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

function Start-Game($s, $hw) {
    if (-not (Test-Ready $s)) { return }
    # A newer build put beside the exe while the game ran (it cannot be replaced then) takes its place now.
    if (Test-Path -LiteralPath "$Exe.new") { Move-Item -LiteralPath "$Exe.new" $Exe -Force }
    # The mod menu is VISE now; the old bundled one is taken out (its DLL only where it is the launcher's).
    Set-ModMenu $false
    if ($s.ModMenu -eq 'On' -and -not (Set-Vise $true)) { Show-Msg 'The mod menu (VISE) could not be downloaded (offline?). The game starts without it.' | Out-Null }
    if ($s.ModMenu -ne 'On') { [void](Set-Vise $false) }
    Initialize-Cache
    Install-BundledSave
    $l = Get-Launch $hw $s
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
        (Get-ChildItem env: | Where-Object Name -match '^JAXE_' | Sort-Object Name | ForEach-Object { "$($_.Name)=$($_.Value)" }) |
        Set-Content "$Root\logs\settings-$stamp.txt"
    $a = @('run', "`"$(Join-Path $s.GameDir $GameExeName)`"", '--execute') + $l.Cmd + @('--')
    if ($s.Intro -eq 'Skip') { $a += '-skipToIIS' }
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
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 600
        $out = Join-Path $tmp 'x'
        Expand-Archive -LiteralPath $zip -DestinationPath $out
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
    try { $r = Invoke-RestMethod "https://git.gtahub.st/api/v1/repos/$Repo/releases/latest" -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 10 }
    catch { Show-Msg "Could not check for updates: $($_.Exception.Message)" 'OK' 'Warning' | Out-Null; return }
    $asset = @($r.assets | Where-Object { $_.name -like 'jaxe-v*.zip' }) | Select-Object -First 1
    $latest = if ($asset -and $asset.name -match '^jaxe-v(.+)\.zip$') { $Matches[1] } else { $null }
    if (-not $latest) { Show-Msg 'No release of this build yet.' | Out-Null; return }
    $new = ConvertTo-Version $latest; $mine = ConvertTo-Version $Version
    if (-not $mine -or ($new -and $new -gt $mine)) {
        if ((Show-Msg "New version $latest (you have $(if ($Version) { $Version } else { 'an unknown version' })). Install it now?`nYour settings, saves, shader cache and logs stay." 'YesNo' 'Question') -eq 'Yes') { Install-Update $r }
    } else { Show-Msg "You have the latest version ($Version)." | Out-Null }
}

# Menyoo (the bundled mod menu, MIT): its newest GitHub release, if newer than menyoo\version.txt, replaces the DLL
# and its data files; the player's own menu config (menyooConfig.ini) is kept.
$MenuRepo = 'joeplenty/menyoo-dx12'
function Get-MenuVersion { $v = Join-Path $Root 'menyoo\version.txt'; if (Test-Path -LiteralPath $v) { (Get-Content -LiteralPath $v -Raw).Trim() } else { '' } }
function Get-MenuLatest {
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        Invoke-RestMethod "https://api.github.com/repos/$MenuRepo/releases/latest" -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 10
    } catch { $null }
}
function Update-ModMenu($r) {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update the mod menu.' 'OK' 'Warning' | Out-Null; return }
    $asset = @($r.assets | Where-Object { $_.name -like '*Windows-x64.zip' }) | Select-Object -First 1
    if (-not $asset) { Show-Msg 'That release has no Windows zip. Opening its page instead.' | Out-Null; Start-Process $r.html_url; return }
    $tmp = Join-Path $env:TEMP "jaxe-menu-$(Get-Random)"
    try {
        New-Item -ItemType Directory -Force $tmp | Out-Null
        $zip = Join-Path $tmp 'menu.zip'
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 600
        Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $tmp 'x')
        $dll = @(Get-ChildItem -LiteralPath (Join-Path $tmp 'x') -Recurse -Filter 'dxgi.dll') | Select-Object -First 1
        if (-not $dll) { throw 'the zip has no dxgi.dll' }
        $src = $dll.DirectoryName
        $dest = Join-Path $Root 'menyoo'
        New-Item -ItemType Directory -Force $dest | Out-Null
        foreach ($f in 'dxgi.dll', 'LICENSE', 'README.txt') { if (Test-Path -LiteralPath (Join-Path $src $f)) { Copy-Item -LiteralPath (Join-Path $src $f) $dest -Force } }
        # The data files, in the shipped copy and in the one the game uses; the player's config stays.
        foreach ($to in (Join-Path $dest 'menyooStuff'), (Join-Path $Bin 'menyooStuff')) {
            if ($to -eq (Join-Path $Bin 'menyooStuff') -and -not (Test-Path -LiteralPath $to)) { continue }
            & robocopy (Join-Path $src 'menyooStuff') $to /E /XF menyooConfig.ini /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        }
        if (Test-Path -LiteralPath (Join-Path $Bin 'dxgi.dll')) { Copy-Item -LiteralPath (Join-Path $dest 'dxgi.dll') $Bin -Force }
        Set-Content -LiteralPath (Join-Path $dest 'version.txt') $r.tag_name
        Show-Msg "Mod menu updated to $($r.tag_name)." | Out-Null
    } catch { Show-Msg "Mod menu update failed: $($_.Exception.Message)" 'OK' 'Error' | Out-Null }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Check-ModMenu {
    $r = Get-MenuLatest
    if (-not $r) { Show-Msg 'Could not reach the mod menu''s release page.' 'OK' 'Warning' | Out-Null; return }
    $mine = Get-MenuVersion
    if ($r.tag_name -eq $mine) { Show-Msg "The mod menu is up to date ($mine)." | Out-Null; return }
    if ((Show-Msg "Mod menu $($r.tag_name) is out (you have $(if ($mine) { $mine } else { 'none' })). Install it now?" 'YesNo' 'Question') -eq 'Yes') { Update-ModMenu $r }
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
foreach ($d in $Bin, (Join-Path $Root 'optiscaler'), (Join-Path $Root 'menyoo')) {
    if (Test-Path -LiteralPath $d) { Get-ChildItem -LiteralPath $d -Recurse -File -ErrorAction SilentlyContinue | Unblock-File -ErrorAction SilentlyContinue }
}
if ($s.CacheDir) { $Cache = $s.CacheDir }
# -Tune <fps>: the tuner without the window (and without its question).
if ($Tune) { Invoke-Tune $Tune; exit }
if ($NoGui) { Start-Game $s $hw | Out-Null; exit }

Add-Type -Namespace jaxeLauncher -Name Dwm -MemberDefinition '[DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(System.IntPtr h, int a, ref int v, int s);'

# ---- look ----
# Theme (System > Theme; the game's F10 menu and F3 panel follow it through JAXE_THEME).
# Purple: deep purple night, neon magenta, sunset orange and peach. Red: near-black with red.
$ThemeAtStart = if ($s.Theme -eq 'Red') { 'Red' } else { 'Purple' }
$script:themeRestart = $false
$Gradient = $false
if ($s.Theme -eq 'Red') {
    $Red    = [Drawing.Color]::FromArgb(237, 28, 36)
    $Bg     = [Drawing.Color]::FromArgb(22, 22, 25)
    $Side   = [Drawing.Color]::FromArgb(14, 14, 16)
    $Card   = [Drawing.Color]::FromArgb(31, 31, 35)
    $Panel  = [Drawing.Color]::FromArgb(42, 42, 47)
    $Line   = [Drawing.Color]::FromArgb(50, 50, 55)
    $Text   = [Drawing.Color]::FromArgb(232, 232, 234)
    $Muted  = [Drawing.Color]::FromArgb(140, 140, 148)
    $Sunset = [Drawing.Color]::FromArgb(237, 28, 36)
    $Peach  = [Drawing.Color]::FromArgb(237, 28, 36)
    $Hover  = [Drawing.Color]::FromArgb(26, 26, 30)
    $NavOn  = [Drawing.Color]::FromArgb(30, 24, 26)
    $PlayFg    = [Drawing.Color]::White
    $PlayHover = [Drawing.Color]::FromArgb(255, 64, 70)
    $PlayFg    = [Drawing.Color]::White
    $PlayHover = [Drawing.Color]::FromArgb(255, 64, 70)
} else {
    $Red    = [Drawing.Color]::FromArgb(214, 51, 160)
    $Bg     = [Drawing.Color]::FromArgb(58, 26, 92)
    $Side   = [Drawing.Color]::FromArgb(38, 16, 64)
    $Card   = [Drawing.Color]::FromArgb(70, 32, 110)
    $Panel  = [Drawing.Color]::FromArgb(88, 42, 132)
    $Line   = [Drawing.Color]::FromArgb(104, 56, 150)
    $Text   = [Drawing.Color]::FromArgb(246, 238, 250)
    $Muted  = [Drawing.Color]::FromArgb(196, 172, 214)
    $Sunset = [Drawing.Color]::FromArgb(255, 176, 84)
    $Peach  = [Drawing.Color]::FromArgb(255, 150, 110)
    $Hover  = [Drawing.Color]::FromArgb(52, 24, 84)
    $NavOn  = [Drawing.Color]::FromArgb(70, 32, 110)
    $PlayFg    = $Side
    $PlayHover = $Sunset
    # Sunset gradient (PLAY, the band across the top; a player's design): purple only.
    $SunPurple    = [Drawing.Color]::FromArgb(0x7B, 0x20, 0x8F)
    $SunCoralPink = [Drawing.Color]::FromArgb(0xF3, 0x6A, 0x78)
    $SunCoral     = [Drawing.Color]::FromArgb(0xF8, 0x75, 0x72)
    $SunOrange    = [Drawing.Color]::FromArgb(0xFF, 0x9B, 0x55)
    $SunYellow    = [Drawing.Color]::FromArgb(0xFF, 0xB4, 0x58)
    $Gradient = $true
}
$Green  = [Drawing.Color]::FromArgb(88, 200, 124)
$Amber  = [Drawing.Color]::FromArgb(242, 184, 64)
$White  = [Drawing.Color]::White
$brPanel = New-Object Drawing.SolidBrush $Panel
$brRed   = New-Object Drawing.SolidBrush $Red
$fBase = New-Object Drawing.Font('Segoe UI', 10)
$fSm   = New-Object Drawing.Font('Segoe UI', 9.5)
$fH1   = New-Object Drawing.Font('Segoe UI Semibold', 18)
$fH2   = New-Object Drawing.Font('Segoe UI Semibold', 11)

# ---- help texts (shown in the help panel while the mouse is over a setting) ----
$help = @{
    Console        = "What the game thinks it runs on. Series X: full detail (12 GB+ cards, 24 GB+ RAM). Series S: less memory and GPU time (8 GB cards, 16 GB RAM). Ray tracing stays on with both: the game needs it for its lighting.`nProfile: X with High end, S with Low end. Takes effect at the next start."
    Resolution     = "The size the game renders its picture and HUD at.`nGame: its own (4K on Series X). Lower sizes are faster. Monitor: this monitor's size (1440p on a 1440p monitor, at most 4K). Profile: Monitor with High end, 1080p with Low end."
    Upscaler       = "What scales the rendered picture up to the output.`nGame: the game's own FSR. FSR: AMD FSR 4 on RX 9000 (FSR 3.1 elsewhere, any card). XeSS: Intel XeSS, any card (sharpest on Intel Arc). Off: none.`nFrame generation needs FSR or XeSS."
    UpscaleQuality = "How much FSR or XeSS renders before upscaling: Native = full size (only anti-aliasing, sharpest, slowest), Quality 2/3 of the output, Balanced 0.58, Performance 1/2 (fastest, softer).`nOnly with FSR or XeSS picked."
    FrameRate      = "The frame-rate cap. The game runs at normal speed at any frame rate (its timers follow real time).`n60: default. Uncapped: as fast as the PC can. 30 game, 60 shown: the game at 30 and FSR frame generation to 60 (smoother on weak PCs).`nProfile: 60."
    FrameGen       = "Extra generated frames between the game's own: smoother motion, not faster game speed or input. Use only from about 40 real fps up; below that it smears.`nFSR 2x / XeSS 2x: any card. XeSS 3x / 4x: Intel Arc only (other cards get 2x). XeSS 3x / 4x (OptiScaler): any card via OptiFG -> XeFG with XeLL low latency (Insert opens menu). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, downloaded on demand, any card.`nTurns FSR on if the upscaler is Game. Turns Anti-Lag 2 off."
    AntiLag        = "AMD Radeon Anti-Lag 2: less delay between your input and the picture.`nAMD cards with a 2024 or newer driver only (RX 6000 and up). Works with Frame generation Off or FSR 2x (for a steady 60 shown: frame rate '30 game, 60 shown' with Frame generation FSR 2x); not with XeSS, ANR or OptiScaler frame generation."
    CrashFix       = "Fix for AMD cards that crash with 'device removed' a few seconds into the world (RX 6000 mostly; also helped an RX 9000 at the gun shop).`nAuto: on for RX 6000. On: every AMD card: pick it if the game crashes at the gun shop, diving or the shooting range (it can make shadows flicker on RX 9000). The first start after a change rebuilds shaders. Off: only if it causes problems. No effect on NVIDIA or Intel."
    CompileThreads = "How many CPU threads build the shaders (at the first start and while playing). Auto: 3/4 of the CPU (half on small CPUs with Low end). Max: all of it (fastest first start). Fewer: half. Few: a quarter.`nFor a crash while the shaders are built (amdxc64 in the log): try Fewer."
    Coop           = "Two-player co-op, experimental. On: in game press F6 for the co-op menu: one player hosts, the other joins with the host's address (same network, or a VPN such as Hamachi or ZeroTier; UDP port 7790 open on the host).`nBoth players need this same version. Its panels show over the game in Borderless or Windowed, not in Fullscreen. Missions are not synced yet."
    DepthOfField   = "The game's depth of field (the background or foreground blurred around what is in focus, in aiming, cutscenes and the phone camera). Off by default: everything sharp. Changing it rebuilds a few shaders once (seconds)."
    Window         = "Borderless: fills the screen without changing the display mode (best with Alt+Tab). Fullscreen: takes the display. Windowed: a normal window.`nBorderless (No Signal fix): only for 240Hz+ monitors that go black ('No Signal') in the game: keeps Windows composing the picture (a little less smooth)."
    Controls       = "Auto: mouse and keyboard with 1:1 aim until a controller is used. Mouse and keyboard: always. Controller only: mouse and keyboard off.`nF10 > Controls rebinds keys in the game."
    Overlay        = "Shows the F3 performance overlay from the start (frame rate, upscaler, frame generation, RT, Anti-Lag, memory). F3 toggles it in the game either way."
    Compile        = "A shader met for the first time while playing.`nSmooth (default): no waits; things can pop in late, a rare one-time effect (face, hair) may look wrong until redone.`nComplete: the game waits for it: nothing missing, but it stutters until every shader is compiled (Tools > Compile Shaders first)."
    Theme          = "The colours of this launcher and of the game's F10 menu and F3 panel.`nPurple: neon night. Red: black and red (the earlier look). The launcher reopens in the new colours."
    ModMenu        = "VISE mod menu and script extender (third-party, MIT; downloaded once). F4 or Insert opens it. Includes 4 bundled Luau mods in bin\scripts (Autosave every 5 min, EarnedIt F5 achievements, Nap Mod on benches/chairs, Sprint Everywhere toggled with END; Tools > Open VISE Scripts Folder). Offline single player only.`nOff: not loaded at all."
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
    D_upscaler_sharpening = "Sharpening after FSR or XeSS. Off: none."
    RayTracing     = "The game's ray-traced lighting, reflections and shadows. Not a launcher choice: with it off the lighting turns black.`nOn: the game's own. Off: runs the Series S profile, the game's own mode without ray tracing (fastest, a little less detail).`nProfile: On with High end (Series X), Off with Low end (Series S)."
    CrashData      = "Only when the game crashes ('device removed'): the driver keeps what the card was doing, so the log names the shader that crashed. A little slower. Turn it on, play until it crashes, then Tools > Save Logs and send the zip."
    Hdr            = "HDR10 picture on an HDR monitor. Turn HDR on in Windows first (Settings > System > Display > Use HDR); without it the picture stays SDR.`nMenus and HUD sit at 200 nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). Frame generation works with it."
    FirstPerson    = "Start in first-person view (the camera at the character's eyes). V (camera: near, far, first person) or the F10 menu switches it in the game."
    Prompts        = "Which button icons the game shows. Auto: PlayStation symbols with a DualSense/DualShock connected, key caps with Mouse and keyboard, else Xbox. Takes effect at the next start."
    Intro          = "Skip: straight into the game, past the startup videos. Play: shows them."
    Ultimate       = "On: the game gets the Ultimate edition's content (the Ultimate upgrade and its add-on pack; saves made with them need them). Off: the standard edition only."
    StreamBudget   = "How much of the card's memory the game streams textures and buildings into. Auto: on 10 GB+ cards, managed while playing with 2 GB headroom from the fast size (3600 MB Series X, 2000 MB Series S); on cards under 10 GB (e.g. 8 GB), keeps a fixed pool (2000 MB Series S / Low end, or up to a third of the card in Series X). Pick a 100 MB step (1600-6000 MB) to tune by hand. Blurry or late ground/walls: pick bigger. Frame rate halving after minutes: pick smaller."
    Mods           = "On: every .dll and .asi mod in the mods folder (Tools > Open Mods Folder) loads when the game starts, so mods can be shared without a build of their own. Off: none load (to test whether a mod causes a problem)."
    D_exposure     = "Brightness of the finished picture in steps (EV): below 0 darker, above 0 brighter. Also live in the game (F10 > Picture)."
    Extra          = "For testing: KEY=value pairs separated by ';' (only JAXE_ names), applied last over everything above. Leave empty unless told what to put here."
}

# ---- state ----
$boxes = @{}; $choices = @{}; $labels = @{}; $rowLabels = @{}
$pages = New-Object Collections.ArrayList
$navBtns = New-Object Collections.ArrayList
$script:ready = $false
function Show-Tier { }

# ---- small builders ----
function New-Lbl($caption, $x, $y, $w, $h, $color = $Text, $font = $null) {
    $l = New-Object Windows.Forms.Label -Property @{ Text = $caption; Location = (New-Object Drawing.Point($x, $y)); Size = (New-Object Drawing.Size($w, $h)); ForeColor = $color; BackColor = [Drawing.Color]::Transparent }
    if ($font) { $l.Font = $font }
    $l
}
function Set-Desc($key) {
    if ($key -and $labels.ContainsKey($key)) { $descTitle.Text = $labels[$key]; $descText.Text = if ($help[$key]) { $help[$key] } else { '' } }
}
function Hook-Help($ctl, $key) { $ctl.AccessibleDescription = $key; $ctl.Add_MouseEnter({ Set-Desc $this.AccessibleDescription }) }
function Get-Val($c) { if ($c -is [Windows.Forms.ComboBox]) { [string]$c.SelectedItem } else { [string]$c.Tag } }
function Set-Seg($p, $v) {
    $p.Tag = $v
    foreach ($b in $p.Controls) {
        $on = ($b.Tag -eq $v)
        $b.BackColor = if ($on) { $Red } else { $Panel }
        $b.ForeColor = if ($on) { $White } else { $Muted }
        $b.FlatAppearance.MouseOverBackColor = if ($on) { $Red } else { $Line }
    }
}
function Set-Val($key) {
    $c = $boxes[$key]; $items = $choices[$key]; $v = "$($s[$key])"
    $hit = $items | Where-Object { $_ -eq $v } | Select-Object -First 1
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
    if ($c -is [Windows.Forms.ComboBox]) { $c.SelectedItem = $hit } else { Set-Seg $c $hit }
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
        $col = if ($sel) { $White } elseif ($sender.Enabled) { $Text } else { $Muted }
        [Windows.Forms.TextRenderer]::DrawText($e.Graphics, [string]$sender.Items[$e.Index], $sender.Font, $r, $col, [Windows.Forms.TextFormatFlags]::VerticalCenter)
    })
    $c.Add_SelectedIndexChanged({ Show-Tier })
    $c
}

# ---- pages ----
$pagesHost = New-Object Windows.Forms.Panel -Property @{ Dock = 'Fill'; BackColor = $Bg }
function New-Page($title, $sub) {
    $p = New-Object Windows.Forms.Panel -Property @{ Dock = 'Fill'; AutoScroll = $true; BackColor = $Bg; Visible = $false; Tag = 84 }
    $p.Controls.Add((New-Lbl $title 30 16 400 36 $Text $fH1))
    $p.Controls.Add((New-Lbl $sub 33 54 620 22 $Muted $fSm))
    [void]$pages.Add($p); $pagesHost.Controls.Add($p)
    $p
}
function Add-RowBase($pg, $label, $key) {
    $y = [int]$pg.Tag; $pg.Tag = $y + 44
    $l = New-Lbl $label 32 ($y + 9) 210 24 $Text $fBase
    Hook-Help $l $key
    $ln = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, ($y + 43))); Size = (New-Object Drawing.Size(656, 1)); BackColor = $Line }
    $pg.Controls.AddRange(@($l, $ln))
    $labels[$key] = $label; $rowLabels[$key] = $l
    $y
}
function Add-Choice($pg, $label, $key, $items) {
    $y = Add-RowBase $pg $label $key
    $short = -not ($items | Where-Object { $_.Length -gt 12 })
    if ($items.Count -le 4 -and $short) { $c = New-Segment $items 250 ($y + 6); foreach ($b in $c.Controls) { Hook-Help $b $key } }
    else { $c = New-Combo $items 250 ($y + 7); $c.Add_GotFocus({ Set-Desc $this.AccessibleDescription }) }
    Hook-Help $c $key
    $pg.Controls.Add($c)
    $boxes[$key] = $c; $choices[$key] = $items
    Set-Val $key
}
function Add-Tool($pg, $caption, $desc, $action) {
    $y = [int]$pg.Tag; $pg.Tag = $y + 72
    $b = New-Object Windows.Forms.Button -Property @{ Text = $caption; Location = (New-Object Drawing.Point(32, ($y + 8))); Size = (New-Object Drawing.Size(150, 38)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
    $b.FlatAppearance.BorderSize = 0; $b.FlatAppearance.MouseOverBackColor = $Red
    $b.Add_Click($action)
    $d = New-Lbl $desc 198 ($y + 4) 490 64 $Muted $fSm
    $ln = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, ($y + 69))); Size = (New-Object Drawing.Size(656, 1)); BackColor = $Line }
    $pg.Controls.AddRange(@($b, $d, $ln))
}

# ---- Play ----
$pPl = New-Page 'Play' 'Your PC, the game folder and the profile.'
$vramText = if ($hw.VramGB) { "$($hw.VramGB) GB VRAM" } else { 'VRAM unknown' }
$hwCard = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, 88)); Size = (New-Object Drawing.Size(656, 98)); BackColor = $Card }
$hwCard.Controls.Add((New-Lbl $hw.Gpu 16 10 620 26 $Text $fH2))
$hwCard.Controls.Add((New-Lbl "$($hw.Gen)   |   $vramText   |   $($hw.RamGB) GB RAM   |   $($hw.Threads) threads" 16 40 620 22 $Text $fSm))
$hwCard.Controls.Add((New-Lbl $hw.Cpu 16 63 620 22 $Muted $fSm))
$pPl.Controls.Add($hwCard)

$fCard = New-Object Windows.Forms.Panel -Property @{ Location = (New-Object Drawing.Point(32, 206)); Size = (New-Object Drawing.Size(656, 122)); BackColor = $Card }
$fCard.Controls.Add((New-Lbl 'Game folder' 16 10 300 24 $Text $fH2))
$gt = New-Object Windows.Forms.TextBox -Property @{ Text = $s.GameDir; Location = (New-Object Drawing.Point(16, 40)); Size = (New-Object Drawing.Size(524, 28)); BackColor = $Panel; ForeColor = $Text; BorderStyle = 'FixedSingle'; Font = $fSm }
$gb = New-Object Windows.Forms.Button -Property @{ Text = 'Browse...'; Location = (New-Object Drawing.Point(548, 38)); Size = (New-Object Drawing.Size(92, 30)); FlatStyle = 'Flat'; BackColor = $Panel; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$gb.FlatAppearance.BorderSize = 0; $gb.FlatAppearance.MouseOverBackColor = $Red
$gb.Add_Click({ $d = New-Object Windows.Forms.FolderBrowserDialog; if ($d.ShowDialog() -eq 'OK') { $gt.Text = $d.SelectedPath } })
$folderStatus = New-Lbl '' 16 80 624 36 $Muted $fSm
$fCard.Controls.AddRange(@($gt, $gb, $folderStatus))
$pPl.Controls.Add($fCard)
function Update-Folder {
    $t = Read-TitleInfo $gt.Text.Trim()
    if ($t) { $folderStatus.ForeColor = $Green; $folderStatus.Text = "Found: $($t.Exe)   (title ID $($t.TitleId))" }
    else { $folderStatus.ForeColor = $Amber; $folderStatus.Text = "No MicrosoftGame.Config in this folder. Pick the folder that holds it and the game's .exe." }
}
$gt.Add_TextChanged({ Update-Folder })

# The two profiles, as cards: the one in use is outlined in red. Auto (nothing picked yet) follows the PC.
$pPl.Controls.Add((New-Lbl 'Profile' 32 348 300 24 $Text $fH2))
$profCards = @(
    @{ K = 'High end'; T = "High end`nSeries X, the game's full detail and ray tracing, 1080p, FSR 4 at native size (sharp, anti-aliasing only), 60 fps cap. Above 1080p FSR Quality. For 12 GB+ cards and 24 GB+ RAM."; X = 32 }
    @{ K = 'Low end'; T = "Low end`nSeries S, 1080p, FSR Performance (renders at half size), 60 fps, lower world detail, shadows and texture memory. For 8 GB cards / 16 GB RAM."; X = 364 }
)
$profBtns = @()
foreach ($pr in $profCards) {
    $b = New-Object Windows.Forms.Button -Property @{ Text = $pr.T; Tag = $pr.K; Location = (New-Object Drawing.Point($pr.X, 380)); Size = (New-Object Drawing.Size(324, 92)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; TextAlign = 'MiddleLeft'; Cursor = [Windows.Forms.Cursors]::Hand }
    $b.Padding = New-Object Windows.Forms.Padding(14, 0, 8, 0)
    $b.FlatAppearance.BorderSize = 2; $b.FlatAppearance.MouseOverBackColor = $Panel
    # Picking a profile puts every per-setting choice back to 'Profile', so the profile's own values apply.
    $b.Add_Click({
        $s.Profile = $this.Tag
        foreach ($k in @($boxes.Keys)) { if ($choices[$k] -contains 'Profile') { $s[$k] = 'Profile'; Set-Val $k } }
        Show-Tier
    })
    $pPl.Controls.Add($b); $profBtns += $b
}
$profNote = New-Lbl '' 32 478 656 22 $Muted $fSm
$pPl.Controls.Add($profNote)
$autoBtn = New-Object Windows.Forms.Button -Property @{ Text = 'Detect best settings for this PC'; Location = (New-Object Drawing.Point(32, 508)); Size = (New-Object Drawing.Size(324, 36)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$autoBtn.FlatAppearance.BorderSize = 1; $autoBtn.FlatAppearance.MouseOverBackColor = $Panel
$autoBtn.Add_Click({
    $a = Get-AutoSettings $hw
    foreach ($k in @($boxes.Keys)) { if ($k -like 'D_*') { $s[$k] = 'Profile' } }
    foreach ($k in $a.Set.Keys) { $s[$k] = $a.Set[$k] }
    foreach ($k in @($boxes.Keys)) { Set-Val $k }
    Save-Settings $s; Show-Tier
    Show-Msg ("Set for this PC ($($hw.Gpu), $($hw.VramGB) GB, $($hw.RamGB) GB RAM, $($hw.Threads) threads):`n`n- " + ($a.Why -join "`n- ")) | Out-Null
})
$pPl.Controls.Add($autoBtn)
$tuneBox = New-Object Windows.Forms.ComboBox -Property @{ DropDownStyle = 'DropDownList'; Location = (New-Object Drawing.Point(372, 514)); Size = (New-Object Drawing.Size(70, 24)); Font = $fSm; BackColor = $Card; ForeColor = $Text; FlatStyle = 'Flat' }
[void]$tuneBox.Items.AddRange(@('30', '40', '45', '50', '60', '75', '90', '120')); $tuneBox.SelectedItem = '60'
$tuneBtn = New-Object Windows.Forms.Button -Property @{ Text = 'Tune for this fps (runs the game)'; Location = (New-Object Drawing.Point(450, 508)); Size = (New-Object Drawing.Size(238, 36)); FlatStyle = 'Flat'; BackColor = $Card; ForeColor = $Text; Font = $fSm; Cursor = [Windows.Forms.Cursors]::Hand }
$tuneBtn.FlatAppearance.BorderSize = 1; $tuneBtn.FlatAppearance.MouseOverBackColor = $Panel
$tuneBtn.Add_Click({ Read-Form; Invoke-Tune ([int]$tuneBox.SelectedItem) })
$pPl.Controls.Add((New-Lbl 'Tune runs a benchmark: the game restarts several times by itself (up to 25 min).' 372 548 330 34 $Muted $fSm))
$pPl.Controls.AddRange(@($tuneBox, $tuneBtn))

# ---- Graphics ----
$pGr = New-Page 'Graphics' "On top of the profile ('Profile' keeps the profile's choice)."
Add-Choice $pGr 'Console profile' 'Console' @('Profile', 'Series X', 'Series S')
Add-Choice $pGr 'Resolution' 'Resolution' @('Profile', 'Monitor', 'Game', '4K', '1440p', '1080p', '936p', '720p')
Add-Choice $pGr 'Upscaler' 'Upscaler' @('Profile', 'Game', 'FSR', 'XeSS', 'Off')
Add-Choice $pGr 'FSR version' 'FsrVersion' @('Auto', '4.1 (FSR 4)', '4.0 (FSR 4)', '3.1 (FSR 3)')
Add-Choice $pGr 'Upscale quality' 'UpscaleQuality' @('Profile', 'Native', 'Quality', 'Balanced', 'Performance')
Add-Choice $pGr 'Ultrawide' 'Ultrawide' @('Off', 'Auto (this monitor)', '2560x1080 (21:9)', '3440x1440 (21:9)', '3840x1600 (21:9)', '5120x2160 (21:9)', '3840x1080 (32:9)', '5120x1440 (32:9)')
Add-Choice $pGr 'Frame rate cap' 'FrameRate' @('Profile', '30', '40', '45', '50', '60', '75', '90', '120', 'Uncapped', '30 game, 60 shown')
Add-Choice $pGr 'Frame generation' 'FrameGen' @('Off', 'FSR 2x', 'XeSS 2x', 'XeSS 3x', 'XeSS 4x', 'XeSS 3x (OptiScaler)', 'XeSS 4x (OptiScaler)', 'ANR 2x (OptiScaler)', 'ANR 3x (OptiScaler)', 'ANR 4x (OptiScaler)')
Add-Choice $pGr 'Anti-Lag 2 (AMD)' 'AntiLag' @('Off', 'On')
Add-Choice $pGr 'HDR' 'Hdr' @('Off', 'On')
Add-Choice $pGr 'Streaming memory' 'StreamBudget' (@('Auto') + (16..60 | ForEach-Object { "$($_ * 100) MB" }) + @("Game's own (6236 MB)"))
Add-Choice $pGr 'AMD crash fix' 'CrashFix' @('Auto', 'On (all AMD cards)', 'Off')

# ---- Detail ----
$pDe = New-Page 'Detail' "The game's own graphics settings, over the profile ('Profile' keeps the profile's)."
Add-Choice $pDe 'Textures' 'D_texture_detail' @('Profile', 'full', '1 level down', '2 levels down')
Add-Choice $pDe 'Texture streaming' 'D_texture_streaming_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'World detail (LOD)' 'D_lod_scale' @('Profile', '0.5', '0.75', '1', '1.5')
Add-Choice $pDe 'Grass detail' 'D_grass_lod' @('Profile', '0.25', '0.5', '1', '1.5')
Add-Choice $pDe 'Small objects' 'D_small_cull_threshold' @('Profile', '0', '1', '2', '4')
Add-Choice $pDe 'Shadows' 'D_directional_shadow_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Reflections' 'D_reflection_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Global illumination' 'D_global_illumination_quality' @('Profile', 'low', 'medium', 'high')
Add-Choice $pDe 'Volumetrics (fog, clouds)' 'D_volumetrics_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Particles' 'D_particle_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Hair' 'D_hair_gpu_memory_budget' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'RT sun shadows' 'D_rt_directional_shadows' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'RT moving shadows' 'D_rt_dynamic_shadows' @('Profile', 'off', 'on')
Add-Choice $pDe 'Motion blur' 'D_motion_blur' @('Profile', 'off', 'on')
Add-Choice $pDe 'Vignette' 'Vignette' @('Off', 'On')
Add-Choice $pDe 'Depth of field' 'DepthOfField' @('Off', 'On')
Add-Choice $pDe 'Sharpening' 'D_upscaler_sharpening' @('Profile', 'off', '0.2', '0.4', '0.6', '0.8')
Add-Choice $pDe 'Exposure (brightness)' 'D_exposure' @('Profile', '-1.0', '-0.5', '-0.25', '0.0', '+0.25', '+0.5', '+1.0')

# ---- System ----
$pSy = New-Page 'System' 'Window, controls and advanced switches.'
Add-Choice $pSy 'Theme' 'Theme' @('Purple', 'Red')
# A theme pick reopens the launcher in its colours (every control was made with the old ones).
foreach ($b in $boxes['Theme'].Controls) {
    $b.Add_Click({
        if ($this.Tag -eq $ThemeAtStart) { return }
        Read-Form; Save-Settings $s
        $script:themeRestart = $true; $f.Close()
    })
}
Add-Choice $pSy 'Window' 'Window' @('Borderless', 'Fullscreen', 'Windowed', 'Borderless (No Signal fix)')
Add-Choice $pSy 'Controls' 'Controls' @('Auto', 'Mouse and keyboard', 'Controller only')
Add-Choice $pSy 'Button icons' 'Prompts' @('Auto', 'Keyboard', 'PlayStation', 'Xbox')
Add-Choice $pSy 'First-person view' 'FirstPerson' @('Off', 'On')
Add-Choice $pSy 'F3 overlay at start' 'Overlay' @('Off', 'On')
Add-Choice $pSy 'Shader compiles in play' 'Compile' @('Complete', 'Smooth')
Add-Choice $pSy 'Shader build threads' 'CompileThreads' @('Auto', 'Max', 'Fewer', 'Few')
Add-Choice $pSy 'Mod menu (VISE, F4)' 'ModMenu' @('On', 'Off')
Add-Choice $pSy 'Co-op multiplayer (F6)' 'Coop' @('Off', 'On')
Add-Choice $pSy 'Intro videos' 'Intro' @('Skip', 'Play')
Add-Choice $pSy 'Ultimate edition' 'Ultimate' @('On', 'Off')
Add-Choice $pSy 'Mods (mods folder)' 'Mods' @('On', 'Off')
Add-Choice $pSy 'Crash data' 'CrashData' @('Off', 'On')
$ey = Add-RowBase $pSy 'Advanced switches' 'Extra'
$xt = New-Object Windows.Forms.TextBox -Property @{ Text = $s.Extra; Location = (New-Object Drawing.Point(250, ($ey + 8))); Size = (New-Object Drawing.Size(420, 28)); BackColor = $Panel; ForeColor = $Text; BorderStyle = 'FixedSingle'; Font = $fSm }
Hook-Help $xt 'Extra'
$xt.Add_TextChanged({ Show-Tier })
$pSy.Controls.Add($xt)

# ---- Tools ----
$pTo = New-Page 'Tools' 'Shaders, saves, logs and updates.'
Add-Tool $pTo 'Compile Shaders' "Compile every shader the game has met, now, using all CPU cores, in a window with progress (a first time takes 10 to 30 minutes). Then the game starts without compiling." { Read-Form; Save-Settings $s; Start-Compile }
Add-Tool $pTo 'Save Logs' "Put the newest logs and settings into one zip on your desktop, for a bug report." { Save-Logs }
Add-Tool $pTo 'Reset Game Settings' "Put the in-game (F10) settings back to defaults. The launcher's choices stay." { Read-Form; Reset-GameSettings }
Add-Tool $pTo 'Fix Shaders' "Move the shader cache aside when the picture looks broken or the game crashes on load. The next start compiles everything again." { Reset-Shaders }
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
}
Add-Tool $pTo 'Import Save Folder' "Pick a folder (not zipped) that holds your save: the SARC0000~... folders, or a folder above them (a whole old install's data folder works). The save you have now is backed up first." { Read-Form; if (-not (Set-Title $s.GameDir)) { Show-Msg 'Pick the game folder first.' 'OK' 'Warning' | Out-Null; return }; $fd = New-Object Windows.Forms.FolderBrowserDialog -Property @{ Description = 'The folder that holds your save (SARC... folders inside)' }; if ($fd.ShowDialog() -eq 'OK') { Import-SaveFrom $fd.SelectedPath $false } }
Add-Tool $pTo 'Import Save' "Pick a zip holding your save (the SARC0000~... folders, at any depth), or the jaxe.exe of another install to copy its save. Your current save is backed up first." { Read-Form; Import-Save }
Add-Tool $pTo 'Reset All Settings' "Every launcher setting back to its default (the game folder, cache folder and theme stay). In the game, F10 > Controls > Reset puts the game's own settings back too." { if ((Show-Msg 'Put every launcher setting back to its default? (Game folder, cache folder and theme stay.)' 'YesNo' 'Question') -ne 'Yes') { return }; $keepK = 'GameDir', 'CacheDir', 'Shortcut', 'SmoothOnce', 'CrashSeen', 'Theme'; foreach ($k in $Defaults.Keys) { if ($keepK -notcontains $k) { $s[$k] = $Defaults[$k] } }; if ($boxes) { foreach ($k in @($boxes.Keys)) { if ($s.Contains($k)) { Set-Val $k } } }; if ($xt) { $xt.Text = $s.Extra }; Save-Settings $s; Show-Tier; Show-Msg 'All launcher settings are back to their defaults.' | Out-Null }
Add-Tool $pTo 'Load Save Preset' "Start from one of the saves shipped with jaxe (saves\presets): two early-story saves, a 70% save or a 100% save. Your save now is backed up first." { Read-Form; Load-SavePreset }
Add-Tool $pTo 'Open Mods Folder' "Mods: put a mod's .dll or .asi here; it loads the next time the game starts (System > Mods turns them all off). Share mods as these files." { New-Item -ItemType Directory -Force "$Root\mods" | Out-Null; Start-Process "$Root\mods" }
Add-Tool $pTo 'AMD Fluid Motion Frames' "AMD Fluid Motion Frames is the graphics driver's own frame generation: only AMD Software (Adrenalin) turns it on (Gaming > Graphics > AMD Fluid Motion Frames). This opens AMD Software. Set Frame generation Off here while it is on (two generators at once smear)." { $a = @("$env:ProgramFiles\AMD\CNext\CNext\RadeonSoftware.exe") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1; if ($a) { Start-Process $a } else { Show-Msg 'AMD Software (Adrenalin) was not found. Install it from amd.com to use AMD Fluid Motion Frames.' 'OK' 'Information' | Out-Null } }
Add-Tool $pTo 'Open Logs' "Every run writes a log and the exact settings it used. Attach these when reporting a problem." { New-Item -ItemType Directory -Force "$Root\logs" | Out-Null; Start-Process "$Root\logs" }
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
        if ($entry -match '^(\w+)=(.*)$' -and $choices.Contains($Matches[1]) -and ($choices[$Matches[1]] -contains $Matches[2])) { $s[$Matches[1]] = $Matches[2]; $n++ }
    }
    if ($n -eq 0) { Show-Msg 'No jaxe settings found in that file.' 'OK' 'Warning' | Out-Null; return }
    foreach ($k in @($boxes.Keys)) { Set-Val $k }
    Save-Settings $s; Show-Tier
    Show-Msg "$n settings loaded." | Out-Null
}
Add-Tool $pTo 'Check Updates' "Look for a newer release. Your settings, saves, shader cache and logs stay." { Check-Update }

# ---- live summary ----
function Read-Form {
    foreach ($k in $boxes.Keys) { $s[$k] = Get-Val $boxes[$k] }
    $s.GameDir = $gt.Text.Trim(); $s.Extra = $xt.Text.Trim()
}
function Show-Tier {
    if (-not $script:ready) { return }
    Read-Form
    $prof = Get-Profile $hw $s
    foreach ($b in $profBtns) { $b.FlatAppearance.BorderColor = if ($b.Tag -eq $prof) { $Red } else { $Line } }
    $profNote.Text = if ($s.Profile -eq 'Auto') { "Picked for this PC: $prof. Click a card to choose." } else { '' }
    $boxes['UpscaleQuality'].Enabled = ($s.Upscaler -ne 'Off' -and $s.Upscaler -ne 'Game')
    $tierl.Text = (Get-Launch $hw $s).Summary
}

# ---- help panel ----
$descPanel = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Width = 720; Height = 120; BackColor = $Card }
$descTitle = New-Lbl 'Settings help' 32 10 656 22 $Text $fH2
$descText = New-Lbl 'Move the mouse over a setting to see what it does.' 32 34 656 80 $Muted $fSm
$descText.Anchor = 'Top, Left, Right'; $descTitle.Anchor = 'Top, Left, Right'
$descPanel.Controls.AddRange(@($descTitle, $descText))

# ---- bottom bar ----
$bar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Width = 720; Height = 92; BackColor = $Side }
$bar.Controls.Add((New-Lbl 'LAUNCH WITH' 32 12 200 16 $Muted (New-Object Drawing.Font('Segoe UI Semibold', 8))))
$tierl = New-Lbl '' 32 30 656 56 $Text $fSm
$tierl.Anchor = 'Top, Left, Right'
$bar.Controls.Add($tierl)
$play = New-Object Windows.Forms.Button -Property @{ Text = 'PLAY'; Location = (New-Object Drawing.Point(20, 18)); Size = (New-Object Drawing.Size(160, 56)); FlatStyle = 'Flat'; BackColor = $Peach; ForeColor = $PlayFg; Font = (New-Object Drawing.Font('Segoe UI Semibold', 15)); Cursor = [Windows.Forms.Cursors]::Hand }
$play.FlatAppearance.BorderSize = 0; $play.FlatAppearance.MouseOverBackColor = $PlayHover
if ($Gradient) {
    # Sunset gradient PLAY: coral pink to warm yellow; toward magenta under the mouse.
    $play.Font = New-Object Drawing.Font('Segoe UI Black', 15)
    $play.Add_Paint({ param($o, $ev)
        $r = $o.ClientRectangle; if ($r.Width -le 0 -or $r.Height -le 0) { return }
        $cs = if ($o.Tag) { @($Red, $SunCoralPink, $SunOrange) } else { @($SunCoralPink, $SunOrange, $SunYellow) }
        $br = New-Object Drawing.Drawing2D.LinearGradientBrush($r, $cs[0], $cs[2], [single]0)
        $blend = New-Object Drawing.Drawing2D.ColorBlend(3); $blend.Colors = [Drawing.Color[]]$cs; $blend.Positions = [single[]]@(0, 0.5, 1)
        $br.InterpolationColors = $blend; $ev.Graphics.FillRectangle($br, $r); $br.Dispose()
        [Windows.Forms.TextRenderer]::DrawText($ev.Graphics, $o.Text, $o.Font, $r, $Bg, [Windows.Forms.TextFormatFlags]'HorizontalCenter, VerticalCenter')
    })
    $play.Add_MouseEnter({ $this.Tag = $true; $this.Invalidate() }); $play.Add_MouseLeave({ $this.Tag = $null; $this.Invalidate() })
}
$play.Add_Click({
    Read-Form; Save-Settings $s
    if (-not (Read-TitleInfo $s.GameDir)) { Select-Page 0 }
    Start-Game $s $hw | Out-Null
})

# ---- sidebar ----
$sidebar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Left'; Width = 200; BackColor = $Side }
$playHost = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Height = 92; BackColor = $Side }
$playHost.Controls.Add($play)
$sidebar.Controls.Add($playHost)
$sidebar.Controls.Add((New-Lbl 'jaxe' 22 16 160 44 $Sunset(New-Object Drawing.Font('Segoe UI Semibold', 24))))
$sidebar.Controls.Add((New-Lbl $(if ($Version) { $Version } else { 'version unknown' }) 25 62 160 20 $Muted (New-Object Drawing.Font('Segoe UI', 8.5))))
$accent = New-Object Windows.Forms.Panel -Property @{ Size = (New-Object Drawing.Size(4, 44)); BackColor = $Red; Location = (New-Object Drawing.Point(0, 104)) }
$sidebar.Controls.Add($accent)
$navNames = 'Play', 'Graphics', 'Detail', 'System', 'Tools'
for ($i = 0; $i -lt $navNames.Count; $i++) {
    $nb = New-Object Windows.Forms.Button -Property @{ Text = $navNames[$i]; Tag = $i; Location = (New-Object Drawing.Point(0, (104 + 44 * $i))); Size = (New-Object Drawing.Size(200, 44)); FlatStyle = 'Flat'; BackColor = $Side; ForeColor = $Muted; Font = $fBase; TextAlign = 'MiddleLeft'; Cursor = [Windows.Forms.Cursors]::Hand }
    $nb.Padding = New-Object Windows.Forms.Padding(24, 0, 0, 0)
    $nb.FlatAppearance.BorderSize = 0; $nb.FlatAppearance.MouseOverBackColor = $Hover
    $nb.Add_Click({ Select-Page $this.Tag })
    $sidebar.Controls.Add($nb); [void]$navBtns.Add($nb)
}
$accent.BringToFront()
function Select-Page($i) {
    for ($j = 0; $j -lt $pages.Count; $j++) { $pages[$j].Visible = ($j -eq $i) }
    foreach ($nb in $navBtns) {
        $on = ($nb.Tag -eq $i)
        $nb.ForeColor = if ($on) { $White } else { $Muted }
        $nb.BackColor = if ($on) { $NavOn } else { $Side }
    }
    $accent.Top = 104 + 44 * $i
    $descPanel.Visible = ($i -in 1, 2, 3)
}

# ---- form ----
$f = New-Object Windows.Forms.Form -Property @{ Text = "jaxe $Version".Trim(); ClientSize = (New-Object Drawing.Size(920, 684)); FormBorderStyle = 'Sizable'; MaximizeBox = $true; MinimumSize = (New-Object Drawing.Size(936, 723)); BackColor = $Bg; ForeColor = $Text; Font = $fBase }
$ico = Join-Path $Root 'jaxe.ico'
if (Test-Path -LiteralPath $ico) { $f.Icon = New-Object Drawing.Icon($ico) }
New-DesktopShortcut $s
$f.Controls.Add($pagesHost)
$f.Controls.Add($descPanel)
$f.Controls.Add($bar)
$f.Controls.Add($sidebar)
$f.Add_FormClosing({ if (-not $script:themeRestart) { try { Read-Form; Save-Settings $s } catch { } } })
if ($Gradient) {
    # Sunset band across the top (purple, magenta, coral pink, coral, orange, warm yellow).
    $band = New-Object Windows.Forms.Panel -Property @{ Dock = 'Top'; Height = 5; BackColor = $Red }
    $band.Add_Paint({ param($o, $ev)
        $r = $o.ClientRectangle; if ($r.Width -le 0 -or $r.Height -le 0) { return }
        $br = New-Object Drawing.Drawing2D.LinearGradientBrush($r, $SunPurple, $SunYellow, [single]0)
        $blend = New-Object Drawing.Drawing2D.ColorBlend(6)
        $blend.Colors = [Drawing.Color[]]@($SunPurple, $Red, $SunCoralPink, $SunCoral, $SunOrange, $SunYellow); $blend.Positions = [single[]]@(0, 0.2, 0.4, 0.6, 0.8, 1)
        $br.InterpolationColors = $blend; $ev.Graphics.FillRectangle($br, $r); $br.Dispose()
    })
    $band.Add_Resize({ $this.Invalidate() })
    $f.Controls.Add($band)
}
$f.Add_Shown({ try { $v = 1; foreach ($a in 20, 19) { [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, $a, [ref]$v, 4) }
    # Windows 11, purple theme: title bar in deep violet with light text (older Windows ignores these).
    if ($Gradient) { $cap = 0x400A22; [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, 35, [ref]$cap, 4)
        $txt = 0xECF4FF; [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, 36, [ref]$txt, 4) } } catch { } })

$script:ready = $true
Update-Folder
Select-Page 0
Show-Tier
$work = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
if ($f.Height -gt $work.Height) { $f.Height = $work.Height }
$f.StartPosition = 'Manual'
$f.Location = New-Object Drawing.Point(($work.X + [math]::Max(0, ($work.Width - $f.Width) / 2)), ($work.Y + [math]::Max(0, ($work.Height - $f.Height) / 2)))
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
[void]$f.ShowDialog()
if ($script:themeRestart) {
    Start-Process (Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe') -ArgumentList "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`"" -WorkingDirectory $Root -WindowStyle Hidden
}
[Environment]::Exit(0)
} catch {
    [void][Windows.Forms.MessageBox]::Show("The launcher hit an error:`n`n$($_.Exception.Message)`n`n$($_.InvocationInfo.PositionMessage)", 'jaxe', 'OK', 'Error')
    [Environment]::Exit(1)
}
