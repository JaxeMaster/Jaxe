# jaxe launcher: picks a profile (High end or Low end), writes the game's settings, runs the game.
# Settings live in jaxe.ini beside this file; every run writes logs\run-<time>.log and logs\settings-<time>.txt.
param([switch]$NoGui)
$ErrorActionPreference = 'Stop'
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
    FrameRate = 'Profile'; FrameGen = 'Off'; AntiLag = 'Off'; CrashFix = 'Auto'; Compile = 'Complete'; ModMenu = 'Off'; Window = 'Borderless'
    Controls = 'Auto'; Overlay = 'Off'; Intro = 'Skip'; Ultrawide = 'Off'; Prompts = 'Auto'; RayTracing = 'Profile'; CrashData = 'Off'; Extra = ''; Shortcut = ''; CacheDir = ''
    D_texture_detail = 'Profile'; D_texture_streaming_quality = 'Profile'; D_lod_scale = 'Profile'; D_grass_lod = 'Profile'; D_small_cull_threshold = 'Profile'; D_directional_shadow_quality = 'Profile'; D_reflection_quality = 'Profile'; D_global_illumination_quality = 'Profile'; D_volumetrics_quality = 'Profile'; D_particle_quality = 'Profile'; D_hair_gpu_memory_budget = 'Profile'; D_rt_directional_shadows = 'Profile'; D_rt_dynamic_shadows = 'Profile'; D_motion_blur = 'Profile'; D_upscaler_sharpening = 'Profile'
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
    if (-not $isShared -and (Test-Path -LiteralPath $old)) {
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
    'motion_blur', 'upscaler_sharpening'
$LowGame = @{
    texture_detail = '1 level down'; lod_scale = '0.5'; grass_lod = '0.25'; small_cull_threshold = '2'
    volumetrics_quality = 'low'; directional_shadow_quality = 'low'; reflection_quality = 'low'; particle_quality = 'low'
    hair_gpu_memory_budget = 'low'; texture_streaming_quality = 'low'
    global_illumination_quality = 'low'
    # Ray-traced shadows stay as the game's: with those of moving things and far lights off, the fallback shadows
    # flickered on bridges and overpasses with the camera still (still-camera test, under 1 fps difference).
}

# Auto: Low end below 12 GB of video memory or 24 GB of RAM.
function Get-Profile($hw, $s) {
    if ($s.Profile -ne 'Auto') { return $s.Profile }
    if ($hw.VramGB -lt 12 -or $hw.RamGB -lt 24) { 'Low end' } else { 'High end' }
}

# What a launch uses: environment, command line, game settings and a one-line summary.
function Get-Launch($hw, $s) {
    $prof = Get-Profile $hw $s
    $low = $prof -eq 'Low end'
    $e = [ordered]@{}
    $game = @{}; foreach ($k in $GameKeys) { $game[$k] = if ($low -and $LowGame[$k]) { $LowGame[$k] } else { 'default' } }
    # The Detail page's picks over the profile's (each written to the game's settings file).
    foreach ($k in @($s.Keys)) { if ($k -like 'D_*' -and $s[$k] -and $s[$k] -ne 'Profile') { $game[$k.Substring(2)] = $s[$k] } }
    $pick = { param($v, $hi, $lo) if ($v -eq 'Profile') { if ($low) { $lo } else { $hi } } else { $v } }
    $console = & $pick $s.Console 'Series X' 'Series S'
    $rate = & $pick $s.FrameRate '60' '60'
    $res = & $pick $s.Resolution 'Game' '1080p'
    $up = & $pick $s.Upscaler 'Game' 'FSR'
    $uq = & $pick $s.UpscaleQuality 'Game' 'Performance'
    # 30 game, 60 shown: the game runs at its own 30 (its clock steps in 1/30 s, so above 30 everything runs fast),
    # FSR frame generation shows 60. Needs an upscaler of ours; frame generation set here unless one was picked.
    $fg30 = $rate -eq '30 game, 60 shown'
    $e.JAXE_FRAME_RATE = if ($rate -eq 'Uncapped') { '0' } elseif ($fg30) { '30' } else { $rate }
    $fgPick = if ($fg30 -and $s.FrameGen -eq 'Off') { 'FSR 2x' } else { $s.FrameGen }
    $uw = Get-UltrawideSize $s.Ultrawide
    if ($uw) { $e.JAXE_ULTRAWIDE_DLL = $UwDll; $res = "$uw ultrawide" }
    elseif ($res -ne 'Game') { $e.JAXE_RESOLUTION = switch ($res) { '4K' { '3840x2160' } '1440p' { '2560x1440' } '936p' { '1664x936' } '720p' { '1280x720' } default { '1920x1080' } } }
    if ($up -in 'FSR', 'XeSS') { $e.JAXE_UPSCALER = $up.ToLower(); if ($uq -ne 'Game') { $e.JAXE_UPSCALER_SCALE = switch ($uq) { 'Quality' { '0.6667' } 'Balanced' { '0.58' } default { '0.5' } } } }
    else { $e.JAXE_UPSCALER = 'off' }  # Game or Off: none of ours
    # Off: no upscaling at all, the game renders at the full output size (its own render scale 1/1; Game keeps its 2/3).
    if ($up -eq 'Off') { $game['scaling_mode'] = '1/1' }
    # Frame generation needs an upscaler of ours (its inputs come from the upscale): FSR unless one is picked.
    if ($fgPick -ne 'Off' -and $e.JAXE_UPSCALER -notin 'fsr', 'xess') {
        # Frame generation takes its inputs from our upscaler. With the upscaler off it runs FSR at native size
        # (quality 1.0: no upscaling, only the frame generation's inputs).
        $native = ($up -eq 'Off')
        $e.JAXE_UPSCALER = 'fsr'; $up = 'FSR'
        if ($native) { $e.JAXE_UPSCALER_SCALE = '1.0'; $uq = 'Native' }
    }
    # XeSS frame generation takes the frame's inputs only while the layer's own (FSR/DLSS) frame generation is off:
    # a frame_generation=2x left in the game's settings.ini from an earlier FSR pick kept FSR running and XeSS
    # waiting (testers had to switch the F10 generator to DLSS to free it).
    if ($fgPick -eq 'Off' -or $fgPick -like 'XeSS*') { $game['frame_generation'] = 'off' }
    if ($fgPick -eq 'FSR 2x') { $e.JAXE_FRAME_GENERATION = '2x'; $e.JAXE_FRAME_GENERATOR = 'fsr'; $game['frame_generation'] = '2x'; $game['frame_generator'] = 'fsr' }
    elseif ($fgPick -match '^XeSS (\d)x$') { $e.JAXE_XESS_FG = $Matches[1] }
    $e.JAXE_DISPLAY_MODE = $s.Window.ToLower()
    $e.JAXE_CONTROLS = switch ($s.Controls) { 'Mouse and keyboard' { 'mnk' } 'Controller only' { 'pad' } default { 'auto' } }
    # Controller only: the native mouse and keyboard (aim, map, menus, key prompts) off as well.
    if ($s.Controls -eq 'Controller only') { $e.JAXE_MNK = 0 }
    # Button icons in the game: Auto = PlayStation symbols with a PlayStation pad, key caps with Mouse and keyboard,
    # else the game's Xbox ones.
    switch ($s.Prompts) {
        'Keyboard' { $e.JAXE_PROMPTS = 'keys' } 'PlayStation' { $e.JAXE_PROMPTS = 'playstation' } 'Xbox' { $e.JAXE_PROMPTS = 'xbox' }
        default { if ($s.Controls -eq 'Mouse and keyboard') { $e.JAXE_PROMPTS = 'keys' } }
    }
    # Anti-Lag 2: not together with frame generation (it needs the generated frames' signals, not given).
    if ($s.AntiLag -eq 'On' -and $fgPick -eq 'Off') { $e.JAXE_ANTILAG2 = 1 }
    # AMD crash fix (RX 6000 "device removed" seconds into the world; also helped an RX 9000): descriptor heap indices
    # read as one value per wave. Auto: on for RX 6000 by the engine itself.
    if ($s.CrashFix -eq 'On (all AMD cards)') { $e.JAXE_HEAP_FIRST_LANE = 1 } elseif ($s.CrashFix -eq 'Off') { $e.JAXE_HEAP_FIRST_LANE = 0 }
    # RX 6000 crashes under load (driving fast, crashes, fights: the game's mesh culling at full tilt): mesh programs
    # declare the counts they really write (indirect mesh draws with the maxima page-faulted the driver).
    if ($s.CrashFix -ne 'Off' -and ($hw.Gen -eq 'RDNA2' -or $s.CrashFix -eq 'On (all AMD cards)')) { $e.JAXE_MESH_COUNTS = 'exact' }
    if ($s.CrashData -eq 'On') { $e.JAXE_D3D12_DRED = 1 }
    if ($s.Overlay -eq 'On') { $e.JAXE_PERF_OVERLAY = 1 }
    if ($s.Compile -eq 'Smooth') { $e.JAXE_PIPELINE_SMOOTH = 1 }
    # Low end: fewer pipeline compile threads beside the game (less CPU and RAM at once).
    # (Only on smaller CPUs: on 12+ threads fewer workers only made the once-per-version compile slower.)
    if ($low -and $hw.Threads -lt 12) { $e.JAXE_PRELOAD_THREADS = 'medium' }
    # Advanced switches: KEY=value pairs separated by ';' (values may contain spaces).
    foreach ($kv in ($s.Extra -split ';')) { if ($kv.Trim() -match '^(JAXE_\w+)=(.*)$') { $e[$Matches[1]] = $Matches[2].Trim() } }
    $cmd = @('--console', $(if ($console -eq 'Series S') { 'series-s' } else { 'series-x' }))
    # ponytail: a fixed 2 GB streamed-memory budget on 8 GB cards; measure and tune per card size.
    if ($low -and $hw.VramGB -le 8) { $cmd += @('--stream-budget', '2000') }
    $sum = "$prof  |  $console, $(if ($res -eq 'Game') { "game's own size" } else { $res }), $(if ($up -eq 'Game') { "game's FSR" } else { "$up $uq" }), $rate fps"
    if ($fgPick -ne 'Off') { $sum += " + $($fgPick) frame gen" }
    if ($s.Compile -eq 'Smooth') { $sum += ', smooth compiles' }
    if ($s.ModMenu -eq 'On') { $sum += ', mod menu' }
    if ($e.JAXE_ANTILAG2) { $sum += ', Anti-Lag 2' }
    elseif ($s.AntiLag -eq 'On') { $sum += ', Anti-Lag 2 OFF (it does not work with frame generation; pick 60/Uncapped fps and frame gen Off)' }
    [pscustomobject]@{ Env = $e; Cmd = $cmd; Game = $game; Summary = $sum }
}

# Writes the profile's keys into the game's settings file (the engine writes the full file at its first start;
# a key missing is added under the right section).
function Set-GameSettings($game) {
    if (-not $TitleId) { return }
    $dir = Join-Path $Root "data\$TitleId"
    $file = Join-Path $dir 'settings.ini'
    New-Item -ItemType Directory -Force $dir | Out-Null
    $text = if (Test-Path -LiteralPath $file) { [IO.File]::ReadAllText($file) } else { "[untested]`r`n" }
    foreach ($k in $game.Keys) {
        $pattern = "(?m)^[ \t]*$k[ \t]*=.*$"
        if ($text -match $pattern) { $text = [regex]::Replace($text, $pattern, "$k = $($game[$k])") }
        else { $text = $text.TrimEnd() + "`r`n$k = $($game[$k])`r`n" }
    }
    [IO.File]::WriteAllText($file, $text)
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

# Menyoo DX12 (MIT, shipped in menyoo\): a dxgi.dll beside the exe with its menyooStuff folder. Put in bin\ only
# while the option is on, taken out when off, so a menu problem can never keep the game from starting.
function Set-ModMenu($on) {
    $src = Join-Path $Root 'menyoo'
    $dll = Join-Path $Bin 'dxgi.dll'
    if ($on -and (Test-Path -LiteralPath (Join-Path $src 'dxgi.dll'))) {
        Copy-Item -LiteralPath (Join-Path $src 'dxgi.dll') $dll -Force
        # Its folder is copied once: the menu writes its own config, saved outfits and vehicles there.
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'menyooStuff'))) { Copy-Item -LiteralPath (Join-Path $src 'menyooStuff') $Bin -Recurse }
    } elseif (Test-Path -LiteralPath $dll) { Remove-Item -LiteralPath $dll -Force }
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

function Start-Game($s, $hw) {
    if (-not (Test-Ready $s)) { return }
    # A newer build put beside the exe while the game ran (it cannot be replaced then) takes its place now.
    if (Test-Path -LiteralPath "$Exe.new") { Move-Item -LiteralPath "$Exe.new" $Exe -Force }
    Set-ModMenu ($s.ModMenu -eq 'On')
    Initialize-Cache
    Install-BundledSave
    $l = Get-Launch $hw $s
    if ($l.Env.JAXE_ULTRAWIDE_DLL -and -not (Get-UltrawideMod (Get-UltrawideSize $s.Ultrawide))) {
        Show-Msg "The ultrawide mod could not be downloaded (offline?). The game starts at the profile's own size, with bars." | Out-Null
        $l.Env.Remove('JAXE_ULTRAWIDE_DLL')
    }
    if (($l.Env.JAXE_UPSCALER -eq 'xess' -or $l.Env.JAXE_XESS_FG) -and -not (Get-Xess)) {
        Show-Msg "Intel's XeSS files could not be downloaded (offline?). FSR is used instead this time." | Out-Null
        if ($l.Env.JAXE_UPSCALER -eq 'xess') { $l.Env.JAXE_UPSCALER = 'fsr' }
        if ($l.Env.JAXE_XESS_FG) { $l.Env.Remove('JAXE_XESS_FG'); $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr' }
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
    Start-Process -FilePath $Exe -WorkingDirectory $Root -ArgumentList $a -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err"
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
function Save-Logs {
    $logs = Join-Path $Root 'logs'
    $files = @(Get-ChildItem -LiteralPath $logs -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 6)
    if (-not $files) { Show-Msg 'There are no logs yet: play once first.' | Out-Null; return }
    $tmp = Join-Path $env:TEMP "jaxe-logs-$(Get-Random)"
    New-Item -ItemType Directory -Force $tmp | Out-Null
    foreach ($f in $files) {
        $text = [IO.File]::ReadAllText($f.FullName) -replace [regex]::Escape($env:USERNAME), 'user'
        [IO.File]::WriteAllText((Join-Path $tmp $f.Name), $text)
    }
    if ($TitleId -and (Test-Path -LiteralPath (Join-Path $Root "data\$TitleId\settings.ini"))) { Copy-Item -LiteralPath (Join-Path $Root "data\$TitleId\settings.ini") $tmp }
    $zip = Join-Path ([Environment]::GetFolderPath('Desktop')) "jaxe-logs-$(Get-Date -Format 'yyyyMMdd-HHmmss').zip"
    Compress-Archive -Path (Join-Path $tmp '*') -DestinationPath $zip -Force
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    Show-Msg "Logs saved to your desktop:`n$zip`nAttach that zip to your report." | Out-Null
    Start-Process explorer.exe "/select,`"$zip`""
}
# Compiles every shader pipeline earlier runs met, in a window of its own with progress, without the game (all cores).
function Start-Compile {
    if (Get-Process jaxe -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Test-Path -LiteralPath $Exe)) { return }
    Initialize-Cache
    $env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = "$Root\data"; $env:JAXE_GAME_DIR = $s.GameDir
    $p = Start-Process -FilePath $Exe -ArgumentList 'precompile' -WorkingDirectory $Root -Wait -PassThru
    if ($p.ExitCode -eq 3) { Show-Msg "Nothing to compile yet.`nThe list of the game's shaders is made while you play: play once (the first start compiles as it goes), then Compile Shaders makes them all ahead of time after updates." 'OK' 'Information' | Out-Null; return }
    if ($p.ExitCode -ne 0) { Show-Msg "Compiling stopped with an error (code $($p.ExitCode)). Tools > Save Logs and post the zip in bug-reports." 'OK' 'Warning' | Out-Null; return }
    Show-Msg 'Shaders compiled. The game starts without compiling now (until a driver or jaxe update).' | Out-Null
}

# ---------- window ----------
try {
$hw = Get-Hardware
$s = Load-Settings
if ($s.CacheDir) { $Cache = $s.CacheDir }
if ($NoGui) { Start-Game $s $hw; exit }

Add-Type -Namespace jaxeLauncher -Name Dwm -MemberDefinition '[DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(System.IntPtr h, int a, ref int v, int s);'

# ---- look ----
$Red    = [Drawing.Color]::FromArgb(237, 28, 36)
$Bg     = [Drawing.Color]::FromArgb(22, 22, 25)
$Side   = [Drawing.Color]::FromArgb(14, 14, 16)
$Card   = [Drawing.Color]::FromArgb(31, 31, 35)
$Panel  = [Drawing.Color]::FromArgb(42, 42, 47)
$Line   = [Drawing.Color]::FromArgb(50, 50, 55)
$Text   = [Drawing.Color]::FromArgb(232, 232, 234)
$Muted  = [Drawing.Color]::FromArgb(140, 140, 148)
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
    Console        = "What the game thinks it runs on. Series X: full detail and the game's ray tracing (12 GB+ cards, 24 GB+ RAM). Series S: less memory and GPU time, no ray tracing (8 GB cards, 16 GB RAM).`nProfile: X with High end, S with Low end. Takes effect at the next start."
    Resolution     = "The size the game renders its picture and HUD at.`nGame: its own (4K on Series X). Lower sizes are faster. Profile: Game with High end, 1080p with Low end."
    Upscaler       = "What scales the rendered picture up to the output.`nGame: the game's own FSR. FSR: AMD FSR 4 on RX 9000 (FSR 3.1 elsewhere, any card). XeSS: Intel XeSS, any card (sharpest on Intel Arc). Off: none.`nFrame generation needs FSR or XeSS."
    UpscaleQuality = "How much FSR or XeSS renders before upscaling: Quality 2/3 of the output, Balanced 0.58, Performance 1/2 (fastest, softer).`nOnly with FSR or XeSS picked."
    FrameRate      = "The frame-rate cap. The game runs at normal speed at any frame rate (its timers follow real time).`n60: default. Uncapped: as fast as the PC can. 30 game, 60 shown: the game at 30 and FSR frame generation to 60 (smoother on weak PCs).`nProfile: 60."
    FrameGen       = "Extra generated frames between the game's own: smoother motion, not faster game speed or input. Use only from about 40 real fps up; below that it smears.`nFSR 2x: any card. XeSS 2x: any card. XeSS 3x / 4x: Intel Arc only (other cards get 2x).`nTurns FSR on if the upscaler is Game. Turns Anti-Lag 2 off."
    AntiLag        = "AMD Radeon Anti-Lag 2: less delay between your input and the picture.`nAMD cards with a 2024 or newer driver only (RX 6000 and up). Not used with frame generation: the frame rate '30 game, 60 shown' uses frame generation too, so pick 60 or Uncapped with Frame generation Off for it."
    CrashFix       = "Fix for AMD cards that crash with 'device removed' a few seconds into the world (RX 6000 mostly; also helped an RX 9000 at the gun shop).`nAuto: on for RX 6000 (also the fix for crashes under load: driving fast, collisions, fights). On: every AMD card. Off: only if it causes problems. No effect on NVIDIA or Intel."
    Window         = "Borderless: fills the screen without changing the display mode (best with Alt+Tab). Fullscreen: takes the display. Windowed: a normal window."
    Controls       = "Auto: mouse and keyboard with 1:1 aim until a controller is used. Mouse and keyboard: always. Controller only: mouse and keyboard off.`nF10 > Controls rebinds keys in the game."
    Overlay        = "Shows the F3 performance overlay from the start (frame rate, upscaler, frame generation, RT, Anti-Lag, memory). F3 toggles it in the game either way."
    Compile        = "A shader met for the first time while playing.`nComplete: the game waits for it: nothing missing, but it can freeze for a moment (first runs only).`nSmooth: no long waits; things can pop in late, a rare one-time effect (face, hair) may look wrong until redone."
    ModMenu        = "Menyoo mod menu (third-party, MIT licence). F7 opens it, Ctrl+F7 reloads its files. Offline single player only.`nOff: not loaded at all (use Off if the game crashes at start). Tools > Mod Menu Update gets its newest version."
    Ultrawide      = "Renders at an ultrawide size with the right field of view and HUD (a free community mod, downloaded once from its author).`nAuto: this monitor's own size (only if wider than 16:9). Off: 16:9 with black bars at the sides. Heavier than 16:9: pair with FSR or XeSS.`nCan break the pause map; turn Off if something looks wrong."
    D_texture_detail = "Texture sharpness. Lower saves video memory (8 GB cards: 1 level down)."
    D_texture_streaming_quality = "How fast and how much the game streams textures in. Higher needs more video memory and disk speed."
    D_lod_scale = "How far away buildings and objects keep full detail. Lower is faster (0.5 = +2 to 3 fps)."
    D_grass_lod = "How far grass and plants are drawn. Lower is faster."
    D_small_cull_threshold = "Small far objects skipped sooner with higher numbers (faster, more pop-in). 0: all drawn."
    D_directional_shadow_quality = "Sun shadow detail. Big GPU cost at ultra."
    D_reflection_quality = "Reflection detail (water, glass, cars)."
    D_global_illumination_quality = "Bounce lighting quality. Low is much faster."
    D_volumetrics_quality = "Fog, clouds and light shafts. A big GPU cost at high and ultra."
    D_particle_quality = "Smoke, sparks and explosions."
    D_hair_gpu_memory_budget = "Hair detail and its video memory."
    D_rt_directional_shadows = "Ray-traced sun shadows (Series X only)."
    D_rt_dynamic_shadows = "Ray-traced shadows of moving things (Series X only). Off is faster."
    D_motion_blur = "The game's motion blur. Off is sharper (recommended with frame generation)."
    D_upscaler_sharpening = "Sharpening after FSR or XeSS. Off: none."
    RayTracing     = "The game's ray-traced lighting, reflections and shadows (Series X only).`nOn: the game's own. Off: runs the Series S profile, the game's own mode without ray tracing (fastest, a little less detail).`nProfile: On with High end (Series X), Off with Low end (Series S)."
    CrashData      = "Only when the game crashes ('device removed'): the driver keeps what the card was doing, so the log names the shader that crashed. A little slower. Turn it on, play until it crashes, then Tools > Save Logs and send the zip."
    Prompts        = "Which button icons the game shows. Auto: PlayStation symbols with a DualSense/DualShock connected, key caps with Mouse and keyboard, else Xbox. Takes effect at the next start."
    Intro          = "Skip: straight into the game, past the startup videos. Play: shows them."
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
    @{ K = 'High end'; T = "High end`nSeries X, the game's full detail and ray tracing, 60 fps cap. For 12 GB+ cards and 24 GB+ RAM."; X = 32 }
    @{ K = 'Low end'; T = "Low end`nSeries S, 1080p, FSR Performance, 60 fps, lower world detail, shadows and texture memory. For 8 GB cards / 16 GB RAM."; X = 364 }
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

# ---- Graphics ----
$pGr = New-Page 'Graphics' "On top of the profile ('Profile' keeps the profile's choice)."
Add-Choice $pGr 'Console profile' 'Console' @('Profile', 'Series X', 'Series S')
Add-Choice $pGr 'Resolution' 'Resolution' @('Profile', 'Game', '4K', '1440p', '1080p', '936p', '720p')
Add-Choice $pGr 'Upscaler' 'Upscaler' @('Profile', 'Game', 'FSR', 'XeSS', 'Off')
Add-Choice $pGr 'Upscale quality' 'UpscaleQuality' @('Profile', 'Quality', 'Balanced', 'Performance')
Add-Choice $pGr 'Ultrawide' 'Ultrawide' @('Off', 'Auto (this monitor)', '2560x1080 (21:9)', '3440x1440 (21:9)', '3840x1600 (21:9)', '5120x2160 (21:9)', '3840x1080 (32:9)', '5120x1440 (32:9)')
Add-Choice $pGr 'Frame rate cap' 'FrameRate' @('Profile', '30', '40', '60', 'Uncapped', '30 game, 60 shown')
Add-Choice $pGr 'Frame generation' 'FrameGen' @('Off', 'FSR 2x', 'XeSS 2x', 'XeSS 3x', 'XeSS 4x')
Add-Choice $pGr 'Anti-Lag 2 (AMD)' 'AntiLag' @('Off', 'On')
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
Add-Choice $pDe 'Global illumination' 'D_global_illumination_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Volumetrics (fog, clouds)' 'D_volumetrics_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Particles' 'D_particle_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'Hair' 'D_hair_gpu_memory_budget' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'RT sun shadows' 'D_rt_directional_shadows' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $pDe 'RT moving shadows' 'D_rt_dynamic_shadows' @('Profile', 'off', 'on')
Add-Choice $pDe 'Motion blur' 'D_motion_blur' @('Profile', 'off', 'on')
Add-Choice $pDe 'Sharpening' 'D_upscaler_sharpening' @('Profile', 'off', '0.2', '0.4', '0.6', '0.8')

# ---- System ----
$pSy = New-Page 'System' 'Window, controls and advanced switches.'
Add-Choice $pSy 'Window' 'Window' @('Borderless', 'Fullscreen', 'Windowed')
Add-Choice $pSy 'Controls' 'Controls' @('Auto', 'Mouse and keyboard', 'Controller only')
Add-Choice $pSy 'Button icons' 'Prompts' @('Auto', 'Keyboard', 'PlayStation', 'Xbox')
Add-Choice $pSy 'F3 overlay at start' 'Overlay' @('Off', 'On')
Add-Choice $pSy 'Shader compiles in play' 'Compile' @('Complete', 'Smooth')
Add-Choice $pSy 'Mod menu (F7)' 'ModMenu' @('Off', 'On')
Add-Choice $pSy 'Intro videos' 'Intro' @('Skip', 'Play')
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
Add-Tool $pTo 'Open Logs' "Every run writes a log and the exact settings it used. Attach these when reporting a problem." { New-Item -ItemType Directory -Force "$Root\logs" | Out-Null; Start-Process "$Root\logs" }
Add-Tool $pTo 'Get XeSS' "Download and set up Intel XeSS (upscaler and frame generation) from Intel's own release, about 60 MB. Also happens by itself the first time XeSS is picked." { if (Get-Xess) { Show-Msg "Intel XeSS is set up in bin\xess. Pick XeSS under Graphics > Upscaler or Frame generation." | Out-Null } else { Show-Msg "XeSS could not be downloaded (offline?). Try again later." 'OK' 'Warning' | Out-Null } }
Add-Tool $pTo 'Mod Menu Update' "Get the newest Menyoo mod menu from its author's release page. Your menu config stays." { Check-ModMenu }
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
    foreach ($line in Get-Content -LiteralPath $d.FileName) {
        # Only settings with a fixed list of choices, and only values from that list: a shared file can't carry
        # Advanced switches (some name a DLL or a path to load) or anything else free-form.
        if ($line -match '^(\w+)=(.*)$' -and $choices.Contains($Matches[1]) -and ($choices[$Matches[1]] -contains $Matches[2])) { $s[$Matches[1]] = $Matches[2]; $n++ }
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
$descPanel = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Height = 104; BackColor = $Card }
$descTitle = New-Lbl 'Settings help' 32 10 640 22 $Text $fH2
$descText = New-Lbl 'Move the mouse over a setting to see what it does.' 32 34 656 66 $Muted $fSm
$descText.Anchor = 'Top, Left, Right'; $descTitle.Anchor = 'Top, Left, Right'
$descPanel.Controls.AddRange(@($descTitle, $descText))

# ---- bottom bar ----
$bar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Height = 92; BackColor = $Side }
$bar.Controls.Add((New-Lbl 'LAUNCH WITH' 32 12 200 16 $Muted (New-Object Drawing.Font('Segoe UI Semibold', 8))))
$tierl = New-Lbl '' 32 30 640 56 $Text $fSm
$tierl.Anchor = 'Top, Left, Right'
$bar.Controls.Add($tierl)
$play = New-Object Windows.Forms.Button -Property @{ Text = 'PLAY'; Location = (New-Object Drawing.Point(20, 18)); Size = (New-Object Drawing.Size(160, 56)); FlatStyle = 'Flat'; BackColor = $Red; ForeColor = $White; Font = (New-Object Drawing.Font('Segoe UI Semibold', 15)); Cursor = [Windows.Forms.Cursors]::Hand }
$play.FlatAppearance.BorderSize = 0; $play.FlatAppearance.MouseOverBackColor = [Drawing.Color]::FromArgb(255, 64, 70)
$play.Add_Click({
    Read-Form; Save-Settings $s
    if (-not (Read-TitleInfo $s.GameDir)) { Select-Page 0 }
    Start-Game $s $hw
})

# ---- sidebar ----
$sidebar = New-Object Windows.Forms.Panel -Property @{ Dock = 'Left'; Width = 200; BackColor = $Side }
$playHost = New-Object Windows.Forms.Panel -Property @{ Dock = 'Bottom'; Height = 92; BackColor = $Side }
$playHost.Controls.Add($play)
$sidebar.Controls.Add($playHost)
$sidebar.Controls.Add((New-Lbl 'jaxe' 22 16 160 44 $Red (New-Object Drawing.Font('Segoe UI Semibold', 24))))
$sidebar.Controls.Add((New-Lbl $(if ($Version) { $Version } else { 'version unknown' }) 25 62 160 20 $Muted (New-Object Drawing.Font('Segoe UI', 8.5))))
$accent = New-Object Windows.Forms.Panel -Property @{ Size = (New-Object Drawing.Size(4, 44)); BackColor = $Red; Location = (New-Object Drawing.Point(0, 104)) }
$sidebar.Controls.Add($accent)
$navNames = 'Play', 'Graphics', 'Detail', 'System', 'Tools'
for ($i = 0; $i -lt $navNames.Count; $i++) {
    $nb = New-Object Windows.Forms.Button -Property @{ Text = $navNames[$i]; Tag = $i; Location = (New-Object Drawing.Point(0, (104 + 44 * $i))); Size = (New-Object Drawing.Size(200, 44)); FlatStyle = 'Flat'; BackColor = $Side; ForeColor = $Muted; Font = $fBase; TextAlign = 'MiddleLeft'; Cursor = [Windows.Forms.Cursors]::Hand }
    $nb.Padding = New-Object Windows.Forms.Padding(24, 0, 0, 0)
    $nb.FlatAppearance.BorderSize = 0; $nb.FlatAppearance.MouseOverBackColor = [Drawing.Color]::FromArgb(26, 26, 30)
    $nb.Add_Click({ Select-Page $this.Tag })
    $sidebar.Controls.Add($nb); [void]$navBtns.Add($nb)
}
$accent.BringToFront()
function Select-Page($i) {
    for ($j = 0; $j -lt $pages.Count; $j++) { $pages[$j].Visible = ($j -eq $i) }
    foreach ($nb in $navBtns) {
        $on = ($nb.Tag -eq $i)
        $nb.ForeColor = if ($on) { $White } else { $Muted }
        $nb.BackColor = if ($on) { [Drawing.Color]::FromArgb(30, 24, 26) } else { $Side }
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
$f.Add_FormClosing({ try { Read-Form; Save-Settings $s } catch { } })
$f.Add_Shown({ try { $v = 1; foreach ($a in 20, 19) { [void][jaxeLauncher.Dwm]::DwmSetWindowAttribute($f.Handle, $a, [ref]$v, 4) } } catch { } })

$script:ready = $true
Update-Folder
Select-Page 0
Show-Tier
$work = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
if ($f.Height -gt $work.Height) { $f.Height = $work.Height }
$f.StartPosition = 'Manual'
$f.Location = New-Object Drawing.Point(($work.X + [math]::Max(0, ($work.Width - $f.Width) / 2)), ($work.Y + [math]::Max(0, ($work.Height - $f.Height) / 2)))
[void]$f.ShowDialog()
[Environment]::Exit(0)
} catch {
    [void][Windows.Forms.MessageBox]::Show("The launcher hit an error:`n`n$($_.Exception.Message)`n`n$($_.InvocationInfo.PositionMessage)", 'jaxe', 'OK', 'Error')
    [Environment]::Exit(1)
}
