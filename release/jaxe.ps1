# jaxe launcher: picks a profile (High end or Low end), writes the game's settings, runs the game.
# Settings live in jaxe.ini beside this file; every run writes logs\run-<time>.log and logs\settings-<time>.txt.
param([switch]$NoGui, [int]$Tune = 0, [switch]$Benchmark, [switch]$IrradianceLimit,
      [switch]$MeshGuardTest, [switch]$MeshLaneTest, [switch]$Rx6700Test,
      [string]$SaveIdentity, [ValidateSet('Export','Restore')][string]$PortableSave, [switch]$PreviewLaunch, [switch]$Classic)
$ErrorActionPreference = 'Stop'
# TLS 1.2 for every request from the start: the update check ran before any download set it, and on PCs where
# Windows PowerShell still offers only old TLS the server dropped it ("The underlying connection was closed").
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }
# The .cmd starts PowerShell in a visible console with -NoExit, so that if anything fails before the
# window opens the error stays on screen. Once this script runs, hide that console.
if (-not $NoGui) {
    Add-Type -Namespace jaxeLauncher -Name Con -MemberDefinition '[DllImport("kernel32.dll")] public static extern System.IntPtr GetConsoleWindow(); [DllImport("user32.dll")] public static extern bool ShowWindow(System.IntPtr h, int c);'
}
if (-not $NoGui) { [void][jaxeLauncher.Con]::ShowWindow([jaxeLauncher.Con]::GetConsoleWindow(), 0) }
# jaxe-launcher.exe opens in place of this window when the release has it, however this script was started: shortcuts,
# jaxe Launcher.cmd and the restart after an update stay as they are. It has an event of its own to say that its page is
# there. If it does not, because it cannot start (no WebView2, blocked, damaged), hangs or stays blank, it is ended and
# this window opens. -Classic always opens this one, and a start with any other switch stays with this script.
function Open-NextLauncher([string]$Program, [int]$Seconds = 25) {
    $updater = $env:JAXE_LAUNCHER_READY
    $next = $null; $ready = $null; $opened = $false
    try {
        # The updater waits 45 seconds from the start of this process, and this window needs some of them if it has to open.
        if ($updater) {
            $spent = ([DateTime]::Now - [Diagnostics.Process]::GetCurrentProcess().StartTime).TotalSeconds
            $Seconds = [Math]::Max(5, $Seconds - [Math]::Ceiling($spent))
        }
        $id = 'Local\JaxeReady-' + [guid]::NewGuid().ToString('N')
        $ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', $id)
        $env:JAXE_LAUNCHER_READY = $id
        $next = Start-Process -FilePath $Program -WorkingDirectory (Split-Path $Program) -PassThru
        $limit = [Diagnostics.Stopwatch]::StartNew()
        while (!$ready.WaitOne(100) -and !$next.HasExited -and $limit.Elapsed.TotalSeconds -lt $Seconds) { }
        # A quick close can signal between the wait and HasExited. Only the manual-reset event proves readiness.
        $opened = $ready.WaitOne(0)
        if ($opened -and $updater -match '^Local\\JaxeReady-[a-f0-9]{32}$') {
            # Only now, so that an update whose window never came can be taken back. If the updater has given up
            # meanwhile, its event is gone and the program is closed, as its file cannot be deleted while it runs.
            $opened = $false
            $event = [Threading.EventWaitHandle]::OpenExisting($updater)
            try { $opened = $event.Set() } finally { $event.Dispose() }
        }
    } catch { Write-Verbose $_ } finally {
        $env:JAXE_LAUNCHER_READY = $updater
        if ($ready) { $ready.Dispose() }
        if ($next) {
            try {
                if (!$opened -and !$next.HasExited) { $next.Kill(); [void]$next.WaitForExit(5000) }
            } catch { Write-Verbose $_ } finally { $next.Dispose() }
        }
    }
    $opened
}
if ($PSBoundParameters.Count -eq 0 -and [IO.File]::Exists("$PSScriptRoot\jaxe-launcher.exe") -and
    (Open-NextLauncher "$PSScriptRoot\jaxe-launcher.exe")) { [Environment]::Exit(0) }
Add-Type -AssemblyName System.Windows.Forms, System.Drawing

$Root = $PSScriptRoot
$script:startupEvent = $env:JAXE_LAUNCHER_READY
$env:JAXE_LAUNCHER_READY = $null
$Bin = Join-Path $Root 'bin'
$Exe = Join-Path $Bin 'jaxe.exe'
if ($IrradianceLimit) {
    if (!$NoGui -or $Benchmark -or $Tune) { throw 'Use Jaxe-Irradiance-Limit.cmd to launch this profile.' }
    # The standalone archive has its own binary. The normal distribution
    # can replay the same experiment using its bundled lighting variants.
    $standaloneLighting = (Split-Path -Leaf $PSCommandPath) -eq 'jaxe-irradiance-limit.ps1'
    if ($standaloneLighting) {
        $Exe = Join-Path $Bin 'jaxe-irradiance-limit.exe'
        if (!(Test-Path -LiteralPath $Exe -PathType Leaf)) { throw "Missing $Exe" }
    }
}
$ExeMain = $Exe
# RDNA2 Auto runs the current engine with the RX 6000 shader package.
# The separate executable is kept for explicit rollback and older cached packages.
$ExeRx6000 = Join-Path $Bin 'jaxe-rx6000.exe'
$Rx6000Ver = '3'
$Rx6000Stamp = Join-Path $Bin 'jaxe-rx6000.ver'
# The community server, linked from the sidebar's bottom-left corner.
$FluxerUrl = 'https://fluxer.gg/uP0oB89g'
$Rx6000Urls = @('https://github.com/JaxeMaster/Jaxe/releases/download/rx6000-engine-3/jaxe-rx6000-engine-3.zip',
    'https://git.gtahub.st/MrEikka/jaxe/releases/download/rx6000-engine-3/jaxe-rx6000-engine.zip')
$Rx6000Sha = '2C0AABCA62C44169E2B4016985F795810D4C69D9E993C1D6DCDE1AE9C1F79C8A'
# The benchmark always runs the newest engine: 12.12.2's predates the benchmark's route script (JAXE_DRIVE_BENCH).
# RX 6000 package wanted (Auto on RX 6000, or picked). Select-PlayEngine runs the NEWEST exe with that shader package
# on RX 6000 Auto once engine 3 is installed (2026-12-17, user: newest engine by default); the old exe only when
# picked or while the engine download is missing.
function Test-WantOldEngine($hw, $s) {
    # RADV needs the standard executable and shaders. Leave the saved DX12 preference alone.
    if ($s.GraphicsDriver -eq 'RADV (Experimental)' -or $s.Contains('_Bench')) { return $false }
    return $s.Engine -eq 'RX 6000 build' -or ($s.Engine -ne 'Newest' -and $hw.Gen -eq 'RDNA2')
}
function Test-Rx6000Package($hw, $s, $Directory = $Bin) {
    if (!(Test-WantOldEngine $hw $s) -or ![IO.File]::Exists((Join-Path $Directory 'jaxe-rx6000.exe'))) { return $false }
    # An interrupted install can leave the exe and stamp without any shaders.
    $folder = Join-Path $Directory 'shader-replace-rx6000'
    if (![IO.Directory]::Exists($folder)) { return $false }
    try {
        $files = [IO.Directory]::EnumerateFiles($folder, '*.dxil').GetEnumerator()
        try { return $files.MoveNext() } finally { $files.Dispose() }
    } catch { return $false }
}
# The old executable runs only when picked, or on RX 6000 Auto while the current RX 6000 shader package is missing.
function Test-OldEngine($hw, $s) {
    if (!(Test-Rx6000Package $hw $s)) { return $false }
    if ($hw.Gen -eq 'RDNA2' -and $s.Engine -eq 'Auto' -and
        (Test-Path -LiteralPath $Rx6000Stamp -PathType Leaf) -and
        [IO.File]::ReadAllText($Rx6000Stamp).Trim() -eq $Rx6000Ver) { return $false }
    return $true
}
function Use-Engine($hw, $s) {
    if ((Test-WantOldEngine $hw $s) -and (!(Test-Rx6000Package $hw $s) -or
        ![IO.File]::Exists($Rx6000Stamp) -or [IO.File]::ReadAllText($Rx6000Stamp).Trim() -ne $Rx6000Ver)) {
        foreach ($url in $Rx6000Urls) {
            $tmp = Join-Path $env:TEMP "jaxe-rx6000-$(Get-Random)"
            try {
                $x = Invoke-Background $LargeZipFetch @($url, $Rx6000Sha, $tmp, 240) 300
                if (!$x -or "$x" -like 'err:*' -or $x -eq 'hash mismatch' -or !(Test-Rx6000Package $hw $s $x)) { continue }
                # Finish the copy on the target volume before replacing a usable package.
                $stage = Join-Path $Bin ("rx6000-" + [guid]::NewGuid().ToString('N'))
                try {
                    [void][IO.Directory]::CreateDirectory($stage)
                    Copy-Item -LiteralPath (Join-Path $x 'jaxe-rx6000.exe'), (Join-Path $x 'shader-replace-rx6000') -Destination $stage -Recurse -ErrorAction Stop
                    $folder = Join-Path $Bin 'shader-replace-rx6000'
                    Move-Item -LiteralPath (Join-Path $stage 'jaxe-rx6000.exe') -Destination $ExeRx6000 -Force -ErrorAction Stop
                    if ([IO.Directory]::Exists($folder)) { Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction Stop }
                    [IO.Directory]::Move((Join-Path $stage 'shader-replace-rx6000'), $folder)
                    [IO.File]::WriteAllText($Rx6000Stamp, $Rx6000Ver)
                    break
                } finally { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
            } catch { }
            finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
        }
        if (!(Test-Rx6000Package $hw $s)) {
            $message = 'The RX 6000 package is incomplete. Jaxe will use the newest engine with standard shaders. Check your connection and free disk space. Play will retry the download.'
            # Headless Play and Tune run before the language helpers are loaded.
            if (Test-Path Function:\TL) { $message = TL 'msg.rx6000Package' $message }
            Show-Msg $message 'OK' 'Warning' | Out-Null
        }
    }
    $script:Exe = Select-PlayEngine $hw $s
}
# Windows resolves D3D12 and DXGI before Rust starts. Use a second executable
# directory for RADV. Never swap DLLs in bin or rewrite the driver (Mesa keys
# its pipeline cache on the DLL timestamp). Both Play and Compile use this path.
function Get-DriverEngine($settings, $engine) {
    if ($settings.GraphicsDriver -eq 'RADV (Experimental)') { return (Join-Path $Bin 'radv\jaxe.exe') }
    return $engine
}

function Sync-RadvRuntimeFile([string]$source, [string]$target) {
    if ([IO.File]::Exists($target)) {
        if ([IO.File]::GetAttributes($target) -band [IO.FileAttributes]::ReparsePoint) { throw "Unexpected link at $target" }
        if ((Get-Sha256 $target) -eq (Get-Sha256 $source)) { return }
    }
    # Keep the last working copy intact on interrupted updates. Replace the
    # directory entry instead of writing through a possible hard link.
    $temp = "$target.$([guid]::NewGuid().ToString('N')).tmp"
    [IO.File]::Copy($source, $temp)
    try {
        if ([IO.File]::Exists($target)) { [IO.File]::Replace($temp, $target, [NullString]::Value) }
        else { [IO.File]::Move($temp, $target) }
    } finally { if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) } }
}

function Initialize-DriverEngine($settings, $engine, $adapter) {
    $selected = Get-DriverEngine $settings $engine
    if ($selected -eq $engine) {
        if ([IO.File]::Exists("$Bin\vulkan_radeon.dll") -and [IO.File]::Exists("$Bin\d3d12.dll")) {
            throw 'A manual RADV install is overriding DX12. Move the seven RADV driver files from bin to bin\radv and retry.'
        }
        return $engine
    }
    if (!$adapter.IsAMD -or $engine -ne $ExeMain -or $script:IrradianceLimit) {
        $reason = 'RADV needs an AMD GPU and the standard launcher. Select DX12 to continue.'
        if ($NoGui) { throw $reason }
        throw (TL 'msg.radvHardware' $reason)
    }
    $folder = [IO.Path]::GetDirectoryName($selected)
    $missing = 'The bundled RADV files are missing or damaged. Extract the full Jaxe release again or select DX12 in Graphics.'
    if (!$NoGui) { $missing = TL 'msg.radvPackage' $missing }
    if (![IO.Directory]::Exists($folder) -or ([IO.File]::GetAttributes($folder) -band [IO.FileAttributes]::ReparsePoint)) { throw $missing }
    $manifest = Join-Path $folder 'sha256.json'
    $hashes = $null
    if ([IO.File]::Exists($manifest)) {
        if ([IO.File]::GetAttributes($manifest) -band [IO.FileAttributes]::ReparsePoint) { throw $missing }
        $hashes = [IO.File]::ReadAllText($manifest) | ConvertFrom-Json -ErrorAction Stop
        if (!$hashes) { throw $missing }
    }
    foreach ($dll in 'd3d12.dll','d3d12core.dll','dxgi.dll','amdxc64.dll','vulkan-1.dll','vulkan_radeon.dll','z-1.dll') {
        $path = Join-Path $folder $dll
        if (![IO.File]::Exists($path) -or ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) -or
            ![IO.FileInfo]::new($path).Length -or ($hashes -and (!$hashes.$dll -or (Get-Sha256 $path) -ne $hashes.$dll))) { throw "$missing ($dll)" }
    }
    $sdk = Join-Path $folder 'D3D12'
    if ([IO.Directory]::CreateDirectory($sdk).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw $missing }
    Sync-RadvRuntimeFile $engine $selected
    Sync-RadvRuntimeFile "$Bin\D3D12\D3D12Core.dll" "$sdk\D3D12Core.dll"
    foreach ($file in 'D3D12\d3d12SDKLayers.dll','vcruntime140.dll','vcruntime140_1.dll','msvcp140.dll','steam_api64.dll') {
        if ([IO.File]::Exists("$Bin\$file")) { Sync-RadvRuntimeFile "$Bin\$file" "$folder\$file" }
    }
    return $selected
}

# Match the selected Radeon, not the newest file in DriverStore (which can
# belong to an iGPU). The optional FSR 4 provider must be installed and signed.
function Get-RadvFsrProvider($adapter) {
    $store = [IO.Path]::Combine([Environment]::SystemDirectory, 'DriverStore\FileRepository\')
    $display = 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0*'
    $cards = @(Get-ItemProperty -Path $display -ErrorAction SilentlyContinue | Where-Object {
        $_.DriverDesc -eq $adapter.Gpu -and (!$adapter.DriverVersion -or $_.DriverVersion -eq $adapter.DriverVersion)
    })
    if ($cards.Count -ne 1) { return }
    foreach ($driver in $cards[0].UserModeDriverName) {
        if (!$driver -or ![IO.Path]::IsPathRooted($driver)) { continue }
        $file = [IO.Path]::Combine([IO.Path]::GetDirectoryName([IO.Path]::GetFullPath($driver)), 'amdxcffx64.dll')
        if ($file.StartsWith($store, [StringComparison]::OrdinalIgnoreCase) -and $file.Length -lt 1024 -and
            [IO.File]::Exists($file) -and (Get-AuthenticodeSignature -LiteralPath $file).Status -eq 'Valid') { return $file }
    }
}

function Select-PlayEngine($hw, $s) {
    if (Test-OldEngine $hw $s) { return $ExeRx6000 }
    return $ExeMain
}
# Alternate builds can be replaced independently. Detect the actual setting key
# in the selected binary, once per file revision, without executing the engine.
$script:FlareEngines = @{}
function Test-FlareEngine([string]$Path, [string]$key = 'lens_flare_intensity') {
    try {
        $file = Get-Item -LiteralPath $Path -ErrorAction Stop
        $id = "$key|$Path|$($file.Length)|$($file.LastWriteTimeUtc.Ticks)"
        if (!$script:FlareEngines.ContainsKey($id)) {
            # Scan once without retaining a byte array and a UTF-16 copy of the
            # entire executable. Overlap blocks so split keys are still found.
            $names = @($key, 'lens_flare_intensity', 'JAXE_STARBURST') | Select-Object -Unique
            $overlap = [math]::Max($key.Length, 'lens_flare_intensity'.Length) - 1
            $buffer = [byte[]]::new(32KB + $overlap)
            $encoding = [Text.Encoding]::GetEncoding(28591)
            $found = @{}
            $carry = 0
            $stream = [IO.File]::OpenRead($file.FullName)
            try {
                while (($read = $stream.Read($buffer, $carry, 32KB)) -gt 0) {
                    $length = $carry + $read
                    $text = $encoding.GetString($buffer, 0, $length)
                    foreach ($name in $names) {
                        if ($text.IndexOf($name, [StringComparison]::Ordinal) -ge 0) { $found[$name] = $true }
                    }
                    if ($found.Count -eq $names.Count) { break }
                    $carry = [math]::Min($overlap, $length)
                    [Buffer]::BlockCopy($buffer, $length - $carry, $buffer, 0, $carry)
                }
            } finally { $stream.Dispose() }
            $stamp = "$Path|$($file.Length)|$($file.LastWriteTimeUtc.Ticks)"
            foreach ($name in $names) { $script:FlareEngines["$name|$stamp"] = [bool]$found[$name] }
        }
        return $script:FlareEngines[$id]
    } catch { return $false }
}
$Ini = Join-Path $Root 'jaxe.ini'
$Repo = 'MrEikka/jaxe'
$MirrorRepo = 'JaxeMaster/Jaxe'  # GitHub: where updates are checked for and downloaded from
# Discord Rich Presence: the Discord application whose name Discord shows after "Playing" (from
# https://discord.com/developers/applications). Hardcoded here once: the same ID for every user.
$DiscordAppId = '1583664084044353639'
# Rich Presence picture: upload your image on the Discord app's Rich Presence > Art Assets page with this exact key.
$DiscordAssetKey = 'jaxe'

# The title's executable and title ID come from the game folder's own MicrosoftGame.Config, so any title
# folder the player picks works; nothing title-specific is written here.
function Read-TitleInfo($dir) {
    if (-not $dir) { return $null }
    # The saved drive can disappear between selecting a folder and reading it.
    try {
        $cfg = Join-Path $dir 'MicrosoftGame.Config' -ErrorAction Stop
        if (-not (Test-Path -LiteralPath $cfg -PathType Leaf -ErrorAction Stop)) { return $null }
        $text = Get-Content -LiteralPath $cfg -Raw -ErrorAction Stop
    } catch {
        Write-Verbose $_
        return $null
    }
    if (!$text) { return $null }
    $exe = [regex]::Match($text, '<Executable\s+Name="([^"]+)"').Groups[1].Value
    $id = [regex]::Match($text, '<TitleId>\s*([0-9A-Fa-f]+)\s*</TitleId>').Groups[1].Value
    if (-not $exe) { return $null }
    [pscustomobject]@{ Exe = $exe; TitleId = $id.ToUpper() }
}
$GameExeName = ''
$DataRoot = Join-Path $env:LOCALAPPDATA 'jaxe\data'
$BackupRoot = Join-Path $env:LOCALAPPDATA 'jaxe\backups'
$script:DefaultData = $DataRoot
$script:DefaultBackups = $BackupRoot
$script:IdentityHome = Join-Path $env:LOCALAPPDATA 'jaxe\save-identities'

# Enumerate save directories manually so Windows PowerShell 5.1 also follows junctions
# and directory symlinks. Bound traversal depth and deduplicate normalized paths so
# malformed or cyclic reparse-point trees cannot recurse forever.
function Get-SaveDirectories($Path) {
    $pending = New-Object 'System.Collections.Generic.Stack[object]'
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    $pending.Push([pscustomobject]@{ Path = [IO.Path]::GetFullPath($Path); Depth = 0 })
    while ($pending.Count) {
        $current = $pending.Pop()
        # A junction loop makes a new path at every level: cap the folders visited too, not only the depth.
        if ($current.Depth -ge 64 -or $seen.Count -ge 20000 -or !$seen.Add($current.Path)) { continue }
        foreach ($dir in Get-ChildItem -LiteralPath $current.Path -Directory -Force -ErrorAction Stop) {
            $dir
            $child = [IO.Path]::GetFullPath($dir.FullName)
            if (!$seen.Contains($child)) {
                $pending.Push([pscustomobject]@{ Path = $child; Depth = $current.Depth + 1 })
            }
        }
    }
}

# Whether a saves folder holds at least one save slot (an empty one is left by a run outside the launcher).
function Test-HasSaves($saves) {
    # Use the same bounded traversal as save discovery: PowerShell 5.1's
    # -Recurse does not reliably follow directory junctions and symlinks.
    # Let access errors propagate; an incomplete scan must never look empty.
    if (-not (Test-Path -LiteralPath $saves -PathType Container -ErrorAction Stop)) { return $false }
    foreach ($dir in Get-SaveDirectories $saves) {
        if ($dir.Name -match '^(SARC\d+|Player)~') { return $true }
    }
    return $false
}

# Stage the replacement before changing the active path. Never overwrite another install's progress.
function Initialize-TitleData($id) {
    if (-not $id) { return }
    if ($script:ActiveIdentity -and $script:ActiveIdentity -ne 'default') { return }
    $target = Join-Path $DataRoot $id
    $legacy = Join-Path $Root "data\$id"
    if ($target -eq $legacy -or (Test-HasSaves "$target\saves")) { return }
    if (!(Test-Path -LiteralPath $legacy -PathType Container)) { return }
    $existing = Test-Path -LiteralPath $target -PathType Container
    if ($existing -and !(Test-HasSaves "$legacy\saves")) { return }
    # An empty saves directory can be left by a run outside the launcher.
    # Keep the active tree in place until the replacement is complete.
    $replaceEmpty = $existing -and (Test-Path -LiteralPath "$target\saves" -PathType Container)
    [void][IO.Directory]::CreateDirectory($DataRoot)
    $stage = Join-Path $DataRoot ('.migration-' + [guid]::NewGuid())
    try {
        [void][IO.Directory]::CreateDirectory($stage)
        if ($existing -and !$replaceEmpty) {
            # A settings-only launch can already have created this title folder.
            # Publish saves last so an interrupted copy can be retried.
            foreach ($part in 'storage','saves') {
                if ((Test-Path -LiteralPath "$legacy\$part") -and !(Test-Path -LiteralPath "$target\$part")) {
                    Copy-Item -LiteralPath "$legacy\$part" -Destination $stage -Recurse -Force -ErrorAction Stop
                    [IO.Directory]::Move("$stage\$part", "$target\$part")
                }
            }
        } else {
            foreach ($item in Get-ChildItem -LiteralPath $legacy -Force -ErrorAction Stop) {
                if ($item.Name -ne 'temp') { Copy-Item -LiteralPath $item.FullName -Destination $stage -Recurse -Force -ErrorAction Stop }
            }
            if (!$replaceEmpty) {
                [IO.Directory]::Move($stage, $target)
                return
            }
            # Keep current F10 choices and the matching launcher sync record.
            if (Test-Path -LiteralPath "$target\settings.ini" -PathType Leaf) {
                foreach ($name in 'settings.ini','launcher-wrote.ini') {
                    if (Test-Path -LiteralPath "$target\$name" -PathType Leaf) {
                        Copy-Item -LiteralPath "$target\$name" -Destination $stage -Force -ErrorAction Stop
                    } elseif (Test-Path -LiteralPath "$stage\$name" -PathType Leaf) {
                        Remove-Item -LiteralPath "$stage\$name" -Force -ErrorAction Stop
                    }
                }
            }
            # F10 saves pad and HUD choices separately, even without settings.ini.
            foreach ($name in 'pad.ini','hud.ini') {
                if (Test-Path -LiteralPath "$target\$name" -PathType Leaf -ErrorAction Stop) {
                    [IO.File]::Copy("$target\$name", "$stage\$name", $true)
                }
            }
            # Another install may have populated the shared folder during the copy.
            if ((Test-HasSaves "$target\saves") -or !(Test-HasSaves "$stage\saves")) { return }
            $backup = "$target-empty-" + [guid]::NewGuid()
            [IO.Directory]::Move($target, $backup)
            try {
                [IO.Directory]::Move($stage, $target)
            } catch {
                [IO.Directory]::Move($backup, $target)
                throw
            }
        }
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    }
}

$TitleId = ''
function Set-Title($dir) {
    $t = Read-TitleInfo $dir
    if ($t) {
        Initialize-TitleData $t.TitleId
        $script:GameExeName = $t.Exe
        $script:TitleId = $t.TitleId
    }
    [bool]$t
}
$Version = if (Test-Path -LiteralPath "$Root\version.txt") { $v = (Get-Content -LiteralPath "$Root\version.txt" -Raw).Trim(); if ($v -eq '2026.12.09.1') { '2026.12.09.2' } else { $v } } else { '2026.12.09.2' }
# Where crash reports and feedback are sent: the report relay (tools\report-relay, a Cloudflare Worker that alone
# holds the chat channel's webhook, so no secret ships in this file). Empty: the feature is off, its setting and
# button are not shown and nothing is ever sent.
$ReportUrl = 'https://jaxe-report-relay.jaxe-reports.workers.dev/v1/report'
$BuiltinReportUrl = $ReportUrl
if ($env:JAXE_REPORT_URL -match '^https://') { $ReportUrl = $env:JAXE_REPORT_URL }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') { [Windows.Forms.MessageBox]::Show($text, 'jaxe', $buttons, $icon) }
# The Detail page marks the top quality choice with a star (U+2605); the game and the saved values never see it.
function Remove-Star($v) { ([string]$v) -replace ('^' + [char]0x2605 + '\s*'), '' }

# Windows describes physical cores individually. Keep the hardware check separate
# from the worker policy. Never guess which processors are fast from their IDs.
function Get-CpuLayout($processors, [int]$threads) {
    if (@($processors).Count -ne 1 -or [IntPtr]::Size -ne 8) { return }
    $cpu = @($processors)[0]
    if ($cpu.NumberOfEnabledCore -and $cpu.NumberOfEnabledCore -ne $cpu.NumberOfCores) { return }
    if ($threads -ne $cpu.NumberOfLogicalProcessors -or $threads -gt 64 -or !$cpu.NumberOfCores) { return }
    try {
        if (!('jaxeLauncher.CpuLayout' -as [type])) {
            Add-Type -Namespace jaxeLauncher -Name CpuLayout -MemberDefinition @'
[DllImport("kernel32.dll")] static extern bool GetLogicalProcessorInformationEx(int relation, [Out] byte[] records, ref uint bytes);
[DllImport("kernel32.dll")] static extern bool GetProcessAffinityMask(IntPtr process, out UIntPtr allowed, out UIntPtr system);
[DllImport("kernel32.dll")] static extern bool GetProcessDefaultCpuSets(IntPtr process, IntPtr ids, uint count, out uint required);
[DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();

public int Cores, Threads, Fast, FastThreads, Classes, Middle;
public static CpuLayout Read() {
    UIntPtr allowed, system;
    uint selected;
    IntPtr process = GetCurrentProcess();
    if (IntPtr.Size != 8 || !GetProcessAffinityMask(process, out allowed, out system)
        || allowed == UIntPtr.Zero || allowed != system
        || !GetProcessDefaultCpuSets(process, IntPtr.Zero, 0, out selected) || selected != 0) return null;
    uint bytes = 0;
    GetLogicalProcessorInformationEx(0, null, ref bytes);
    if (bytes == 0) return null;
    byte[] records = new byte[bytes];
    if (!GetLogicalProcessorInformationEx(0, records, ref bytes)) return null;
    return Parse(records, (int)bytes, allowed.ToUInt64());
}

// RelationProcessorCore on x64, with a single GROUP_AFFINITY per core.
public static CpuLayout Parse(byte[] records, int bytes, ulong allowed) {
    if (records == null || bytes <= 0 || bytes > records.Length || allowed == 0) return null;
    ulong seen = 0;
    int[] cores = new int[256], widths = new int[256];
    CpuLayout result = new CpuLayout();
    for (int p = 0; p < bytes;) {
        if (bytes - p < 48 || BitConverter.ToInt32(records, p) != 0) return null;
        int size = BitConverter.ToInt32(records, p + 4);
        if (size < 48 || size > bytes - p || BitConverter.ToUInt16(records, p + 30) != 1
            || BitConverter.ToUInt16(records, p + 40) != 0) return null;
        ulong mask = BitConverter.ToUInt64(records, p + 32);
        if (mask == 0 || (seen & mask) != 0) return null;
        seen |= mask;
        int tier = records[p + 9], width = 0;
        for (; mask != 0; mask &= mask - 1) width++;
        if (width > 2 || (cores[tier] != 0 && widths[tier] != width)) return null;
        cores[tier]++;
        widths[tier] = width;
        result.Cores++;
        result.Threads += width;
        p += size;
    }
    if (seen != allowed) return null;
    for (int i = 255; i >= 0; i--) {
        if (cores[i] == 0) continue;
        result.Classes++;
        if (result.Classes == 1) {
            result.Fast = cores[i];
            result.FastThreads = cores[i] * widths[i];
        } else if (result.Classes == 2) result.Middle = cores[i];
    }
    return result;
}
'@
        }
        $layout = [jaxeLauncher.CpuLayout]::Read()
        if ($layout -and $layout.Cores -eq $cpu.NumberOfCores -and $layout.Threads -eq $threads) { return $layout }
    } catch { return }
}

function Get-GpuGeneration([string]$name) {
    switch -Regex ($name) {
        '\bRX\s*(?:4[56789]0|5[56789]0)(?:X|D|M)?\b' { 'Polaris'; break }
        '\bRX\s*5[3567]00(?:M|XT)?\b' { 'RDNA1'; break }
        '\bRX\s*9\d{3}(?:M|S|XT|XTX|MXT|GRE)?\b' { 'RDNA4'; break }
        '\bRX\s*7[0-9]{3}(?:M|S|XT|XTX|MXT|GRE)?\b' { 'RDNA3'; break }
        '\bRX\s*6\d{3}(?:M|S|XT|XTX|MXT|GRE)?\b' { 'RDNA2'; break }
        'Radeon\s*(8\d{2}0S|8\d0M)' { 'RDNA3.5'; break }
        default { 'Other' }
    }
}

# The engine prints the selected device before probing Vulkan. Only use that
# record for local hardware. Never substitute the CPU-visible heap size.
function Update-ProfileAdapter($hw, $result) {
    if (!$result.Gpu -or $result.Kind -notin 'discrete','uma' -or $result.State -eq 'nonlocal') { return $false }
    if ($result.Kind -eq 'discrete' -and $result.State -eq 'shared') { return $false }
    $gb = if ($result.Kind -eq 'discrete') { [Math]::Round($result.DedicatedMB / 1024.0) } else { 0 }
    if (!$gb -and $result.Kind -eq 'discrete') { return $false }
    $vendor,$device = $result.Pci -split ':'
    $generation = Get-GpuGeneration $result.Gpu
    if ($vendor -eq '1002' -and $device -match '^73[146][0-9a-f]$') { $generation = 'RDNA1' }
    if ($hw.Gpu -eq $result.Gpu -and $hw.VramGB -eq $gb -and
        $hw.IsAMD -eq ($vendor -eq '1002') -and $hw.Gen -eq $generation) { return $false }
    $drivers = @($hw.VideoControllers | Where-Object { $_.PNPDeviceID -like "PCI\VEN_$vendor&DEV_$device&*" })
    $hw.Gpu = $result.Gpu
    $hw.Gen = $generation
    $hw.IsAMD = $vendor -eq '1002'
    $hw.DriverVersion = if ($drivers.Count -eq 1) { $drivers[0].DriverVersion }
    $hw.VramGB = $gb
    return $true
}

function Get-RamNotice($modules) {
    $known = @($modules | Where-Object { $_.Capacity -gt 0 })
    if ($known.Count -eq 1) { return 'ram.one' }
    if ($known.Count -lt 2) { return }
    $speeds = @($known.ConfiguredClockSpeed | Where-Object { $_ -gt 0 } | Sort-Object -Unique)
    if ($speeds.Count -gt 1 -or @($known.Capacity | Sort-Object -Unique).Count -gt 1) { return 'ram.mixed' }
}
function Get-Hardware {
    # A missing WMI class must not prevent manual profile selection.
    function Get-HardwareClass($className, [string]$query) {
        # Retry with the full class if the provider rejects the query or returns no rows.
        if ($query) {
            try {
                $rows = @(Get-CimInstance -Query $query -ErrorAction Stop)
                if ($rows.Count) { return $rows }
            } catch { Write-Verbose $_ }
        }
        try { Get-CimInstance $className -ErrorAction Stop }
        catch { Write-Verbose $_ }
    }
    # Only the processor properties used below: the whole class also measures live values (load, clock speed) and
    # took about 1 s of every launcher start; these five take about 0.1 s.
    $processors = @(Get-HardwareClass Win32_Processor 'SELECT Name, Manufacturer, NumberOfCores, NumberOfEnabledCore, NumberOfLogicalProcessors FROM Win32_Processor')
    $threads = [Environment]::ProcessorCount
    $controllers = @(Get-HardwareClass Win32_VideoController)
    $gpus = @($controllers | Where-Object { $_.Name -match 'AMD|Radeon|NVIDIA|GeForce|Intel.*Arc' -and $_.Name -notmatch 'Graphics$' })
    if (-not $gpus) { $gpus = $controllers }
    $gpu = $gpus | Select-Object -First 1
    $name = [string]$gpu.Name
    # Real VRAM size: Win32_VideoController caps at 4 GB, the driver key has the 64-bit value.
    $vram = 0
    Get-ChildItem 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}' -ErrorAction SilentlyContinue | ForEach-Object {
        $p = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue
        $v = $p.'HardwareInformation.qwMemorySize'
        if ($name -and $p.DriverDesc -eq $name -and $v -and [uint64]$v -gt $vram) { $vram = [uint64]$v }
    }
    # A saturated 32-bit reading cannot distinguish 4 GB from a larger card.
    # Treat it as unknown until the engine reports its dedicated capacity.
    if (!$vram -and $gpu.AdapterRAM -and [uint64]$gpu.AdapterRAM -lt (4GB - 256MB)) { $vram = [uint64]$gpu.AdapterRAM }
    $classicVram = if (!$vram -and $gpu.AdapterRAM) { [math]::Round($gpu.AdapterRAM / 1GB) }
    $gen = Get-GpuGeneration $name
    [pscustomobject]@{
        Gpu = $name; Gen = $gen; IsAMD = ($name -match 'AMD|Radeon')
        DriverVersion = $gpu.DriverVersion
        VideoControllers = @($controllers | Select-Object Name, PNPDeviceID, DriverVersion, DriverDate)
        VramGB = [math]::Round($vram / 1GB)
        # Preserve the old streaming and adapter choices for pre-update setups.
        ClassicVramGB = $classicVram
        RamGB = [math]::Round((Get-HardwareClass Win32_ComputerSystem).TotalPhysicalMemory / 1GB)
        RamNotice = Get-RamNotice @(Get-HardwareClass Win32_PhysicalMemory)
        Threads = $threads
        Cpu = ([string]$processors[0].Name).Trim()
        CpuVendor = ([string]$processors[0].Manufacturer).Trim()
        CpuLayout = Get-CpuLayout $processors $threads
    }
}

$Defaults = [ordered]@{
    NativeFsrExact = 'Off' # Legacy key. Only the Upscaler dropdown selects a provider now.
    NoExcuseMode = 'Quality'
    KeroseneChannel = 'Jaxe managed'
    ShaderOptimizer = 'Auto'
    FlickerProtection = 'Auto'; FlickerSaved = ''
    FastSimulation = 'Work batches'
    CameraFov = 'Default'
    UploadMode = 'Auto'; DirectObjects = 'Auto'; DirectPieces = 'On'; UploadReserve = 'Off'
    LensEffects = 'Focused'; LensDefaults = 'Focused'; StarburstStrength = '100%'; GhostStrength = '100%'
    LensBloom = 'Native'; LensPrecision = 'Default'; LensExposure = 'Default'
    ShadowDistance = 'Auto'; ShadowCascades = 'Auto'
    GameDir = ''; GraphicsDriver = 'DX12 (Default)'; ProfileRules = 'Classic'; Profile = 'Auto'; GenericProfile = 'Off'; LegacyGpu = 'Auto'
    SupportPack = 'Auto'; PackStorage = 'Off'; PackTextures = 'Off'; PackRam = 'Off'; PackApu = 'Off'; PackDsp = 'Off'
    Console = 'Profile'; Resolution = 'Profile'; Upscaler = 'Profile'; UpscaleQuality = 'Profile'; Taa = 'Default'
    FrameRate = 'Profile'; FrameGen = 'Off'; AntiLag = 'On'; CrashFix = 'Auto'; MeshGuard = 'Profile'; Compile = 'Smooth'; ModMenu = 'Off'; Window = 'Borderless'
    D_full_size_glass = 'Profile'; D_full_size_water = 'Profile'; D_screen_lighting = 'Profile'
    D_texture_detail = 'Profile'; D_texture_streaming_quality = 'Profile'; D_lod_scale = 'Profile'; D_grass_lod = 'Profile'; D_small_cull_threshold = 'Profile'; DrawDistance = '100%'; CrowdDensity = '100%'; TrafficDensity = '100%'; D_directional_shadow_quality = 'Profile'; D_reflection_quality = 'Profile'; D_global_illumination_quality = 'Profile'; D_volumetrics_quality = 'Profile'; D_particle_quality = 'Profile'; D_hair_gpu_memory_budget = 'Profile'; D_rt_directional_shadows = 'Profile'; D_rt_dynamic_shadows = 'Profile'; D_motion_blur = 'Profile'; D_upscaler_sharpening = 'Profile'; D_lens_flare_intensity = 'Profile'; D_exposure = 'Profile'
    CrashReports = 'Ask'; Anisotropy = 'Game'; HdrPaperWhite = '200'; BackgroundFps = '15'; PauseFps = '60'; LoadingFps = '60'; FsrFgPacing = 'Auto'; VSync = 'Off'; FixOwnOpti = 'On'; TesterKey = ''; CheckUpdatesOnPlay = 'Off'; AutoHideHelp = 'Off'; ShowUltraPill = 'Off'; Controls = 'Auto'; Overlay = 'Off'; OverlayCorner = 'Top left'; Intro = 'Skip'; Ultrawide = 'Off'; Prompts = 'Auto'; FirstPerson = 'Off'; Hdr = 'Auto'; FsrVersion = 'Auto'; RayTracing = 'Profile'; CrashData = 'Off'; Extra = ''; Shortcut = ''; CacheDir = ''; SmoothOnce = ''; Theme = 'Red'; Language = 'English'; UiScale = 'Auto'; CrashSeen = ''; StreamBudget = 'Auto'; Vignette = 'Off'; CompileThreads = 'Auto'; WaveWidth = 'Auto'; Multiplayer = 'Off'; AddProne = 'Off'; AddHustling = 'Off'; AddGarage = 'Off'; AddEmotes = 'Off'; AddContractor = 'Off'; AddProtagonist = 'Off'; AddLeonida = 'Off'; AddPandaMart = 'Off'; AddViceNet = 'Off'; AddAutoUpdate = 'Off'; DepthOfField = 'Off'; SpeckleFilter = 'Profile'; HeatHaze = 'Off'; WeatherFix = 'On'; RainFix = 'On'; Ultimate = 'On'; Mods = 'On'; ShaderOptSeen = ''; MemoryManagement = 'Auto'; Kerosene = 'Off'; DebugMode = 'Off'; Engine = 'Auto'
    AmdNrEnabled = 'Off'; AmdNrProxy = 'winmm.dll'; AmdNrMenuKey = 'Home (default)'; AmdNrSpoofing = 'Off (Recommended)'
    AmdNrFgMode = 'Off'; AmdNrDynamicMfg = 'Off'; AmdNrMfgTargetFps = 'Auto'; AmdNrFgPacing = 'Auto'
    AmdNrRayRegen = 'Off'; AmdNrRrPreRdna4 = 'Auto'; AmdNrRrPathTraced = 'Auto'; AmdNrRrSkinSmooth = 'Auto'; AmdNrRrStability = 'Auto'
    AmdNrRuntime = 'Off'; AmdNrStyle = 'Auto'; AmdNrPlacement = 'Before upscaling (Faster)'; AmdNrPasses = '1'; AmdNrWorkingScale = 'Auto'; AmdNrFinalImage = 'Off (Recommended)'; AmdNrIntensity = 'Auto'; AmdNrTemporal = '0.65'
    AmdNrSkinProtect = 'On'; AmdNrSkinIndep = 'On'; AmdNrHaloGuard = 'Auto'; AmdNrInterleave = 'Off'; AmdNrChainedHist = 'Auto'; AmdNrFastMode = 'Auto'; AmdNrDynamicRes = 'Off'
    AmdNrFsr4Fast = 'Off (Stock)'; AmdNrRtgi = 'Off'; AmdNrGi = 'Off'; AmdNrLook = 'Off'; AmdNrNeuralLight = 'Auto'
    AmdNrOtterRR = 'Off'
    FwOn = 'Off'; FwWithFg = 'Off'; FwStrength = '100%'; FwMaxDeg = '6'; FwFov = '70'; FwEdge = 'Inpaint'; FwOverscan = '4%'; FwSmooth = '35%'; FwPad = '200'
    AmdNrQuickNr = 'Off'; AmdNrQuickRr = 'Off'; AmdNrQuickPt = 'Off'; AmdNrQuickPreset = 'Balanced'
    DiscordPresence = 'On'
}

# Shader and pipeline cache: one shared folder for every jaxe install and version (%LOCALAPPDATA%\jaxe\cache, where
# most Windows programs keep caches). Entries are named by a hash of the translator that made them, so versions
# share what did not change and never read another's. An install's old cache\ moves there once; a shipped
# cache-pack\ (the release's precompiled shaders and pipeline lists) is merged in once per version.
$Cache = Join-Path $env:LOCALAPPDATA 'jaxe\cache'
# Compare whole Windows directory names. A sibling like cache-old is safe.
function Test-CacheOverlap($from, $to) {
    $a = [IO.Path]::GetFullPath($from).TrimEnd('\') + '\'
    $b = [IO.Path]::GetFullPath($to).TrimEnd('\') + '\'
    $a.StartsWith($b, [StringComparison]::OrdinalIgnoreCase) -or
        $b.StartsWith($a, [StringComparison]::OrdinalIgnoreCase)
}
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
    # Keep using the selected cache. Moving nested trees can move a folder into
    # itself or delete the destination during cleanup of the old cache.
    $overlap = Test-CacheOverlap $old $Cache
    # On another drive: used where it is (made the cache folder) instead of copying gigabytes across drives, which
    # sat at 0% for minutes and, left unfinished, started again at every start.
    $otherDrive = ([IO.Path]::GetPathRoot($old)) -ne ([IO.Path]::GetPathRoot($Cache))
    # (Only while the shared cache has no pipelines yet: one with them is kept, so nothing compiled is lost.)
    $sharedHas = Test-Path -LiteralPath (Join-Path $Cache 'pipelines\created-pipelines.bin')
    $oldNonEmpty = (Test-Path -LiteralPath $old) -and [bool](Get-ChildItem -LiteralPath $old -Force -ErrorAction SilentlyContinue | Select-Object -First 1)
    if (-not $overlap -and $otherDrive -and -not $sharedHas -and -not $s.CacheDir -and $oldNonEmpty) {
        $script:Cache = $old; $s.CacheDir = $old; Save-Settings $s
    } elseif (-not $overlap -and (Test-Path -LiteralPath $old)) {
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
function Get-UserSwitches([string]$value) {
    (@(($value -split ';') | Where-Object { $_ -and $_ -notmatch '^\s*JAXE_INPUT_SCRIPT=' }) -join ';')
}
# Setup dialogs can run a settings callback under a caller with its own $ini.
# Pin profile reads and writes to the launcher's script scope.
function Load-Settings {
    $s = [ordered]@{}; foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
    if (Test-Path -LiteralPath $script:Ini) {
        # Existing Profile and Monitor picks must keep their original meaning.
        $s.ProfileRules = 'Classic'
        $s.LensDefaults = ''
        Get-Content -LiteralPath $script:Ini | Where-Object { $_ -match '^(\w+)=(.*)$' } | ForEach-Object {
            if ($s.Contains($Matches[1])) { $s[$Matches[1]] = $Matches[2] }
        }
        if ($s.ProfileRules -ne 'Updated') { $s.ProfileRules = 'Classic' }
        # The old launcher saved Native even when the player never opened
        # this setting. Migrate the untouched bundle once. After the first
        # save a deliberate return to Native must survive every restart.
        if (!$s.LensDefaults -and $s.LensEffects -eq 'Native' -and
            $s.StarburstStrength -eq '100%' -and $s.GhostStrength -eq '100%' -and
            $s.LensBloom -eq 'Native' -and $s.LensPrecision -eq 'Default' -and
            $s.LensExposure -eq 'Default' -and
            $s.Extra -notmatch '(?i)(^|;)\s*JAXE_(FOCUSED_FLARES|STARBURST|LENS_GHOSTS|SOFT_BLOOM|MASKED_GLARE|UNMASKED_GLARE|GLARE_PRECISION|BLOOM_PRECISION|EXPOSURE_WAIT|UPSCALER_AUTO_EXPOSURE)=') {
            $s.LensEffects = 'Focused'
        }
        $s.LensDefaults = $Defaults.LensDefaults
    }
    if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }
    # Earlier local builds used On for a manually selected subset. Keep it,
    # including an explicit Off. Profiles without this key inherit Auto.
    if ($s.SupportPack -eq 'On') { $s.SupportPack = 'Custom' }
    if ($s.SupportPack -notin 'Auto','Custom','Off') { $s.SupportPack = 'Off' }
    if ($s.KeroseneChannel -ne 'Latest upstream') { $s.KeroseneChannel = 'Jaxe managed' }
    # Migrate an explicit native Exact request once. Auto never expressed a provider choice.
    if ($s.NativeFsrExact -eq 'On' -and $s.Upscaler -in 'Profile','FSR' -and $s.FsrVersion -in 'Auto','4.1 (FSR 4)') {
        $s.Upscaler = 'FSR 4 INT8 Exact (RX 6000/7000)'
    }
    $s.NativeFsrExact = 'Off'
    if ($s.NoExcuseMode -notin 'Quality','Balanced','Performance') { $s.NoExcuseMode = 'Quality' }
    if ($s.FlickerProtection -notin 'Auto','Off','Aggressive') { $s.FlickerProtection = 'Auto' }
    if ($s.FastSimulation -notin 'Work batches','Background updates','Combined') { $s.FastSimulation = 'Off' }
    # Read profiles saved by the single-selector preview too. Keep the two
    # established keys on disk so Auto can retain its numeric height limit.
    if ($LinkedUw.Contains("$($s.Resolution)") -and $s.Resolution -ne 'Off') {
        $s.Ultrawide = $s.Resolution
        $s.Resolution = 'Profile'
    }
    if (-not $s.GameDir) {
        foreach ($d in @((Split-Path $Root), $Root)) { if (Read-TitleInfo $d) { $s.GameDir = $d; break } }
    }
    [void](Set-Title $s.GameDir)
    # Global illumination at ultra speckles reflections with purple, green and blue dots: not offered, and a saved
    # ultra goes to high.
    # Scripted pad presses are the Tune benchmark's alone: one left in the switches (a Tune ended early) would press
    # A by itself in play.
    if (-not $NoGui) { $s.Extra = Get-UserSwitches $s.Extra }
    # Reflections offers Ultra again. Keep migrating the other retired Ultra choices.
    foreach ($k in @($s.Keys)) {
        if ($k -like 'D_*' -and [string]$s[$k] -match '^\W*ultra$') {
            $s[$k] = if ($k -eq 'D_reflection_quality') { 'ultra' } else { 'high' }
        }
    }
    if ([string]$s.Console -match 'Ultra') { $s.Console = 'Profile' }
    # Other used to pin the generic profile. Migrate just the selector, never reset individual choices.
    if (([string]$s.Profile).Trim() -in 'Ultra','Other') { $s.Profile = 'Auto' }
    $s.ShowUltraPill = 'Off'
    # Earlier migrations replaced saved graphics settings. Defaults already fill
    # missing keys. Keep valid choices even if an old file lacks the step marker.
    # Step 6 still requests DRED on the first AMD launch.
    if ($s.SmoothOnce -notmatch '^\d+$' -or [int]$s.SmoothOnce -lt 6) {
        $s.SmoothOnce = '6'
        if ($NoGui -and (Test-Path -LiteralPath $script:Ini)) { Save-Settings $s }
    }
    $s
}
function Save-Settings($s) {
    if ($s.Contains('_Bench')) { return }
    if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }
    # An editor may have changed Extra while the launcher was open. A pending
    # edit in Advanced switches wins. Never import switches into a trial copy.
    $form = $null -ne $script:savedExtra -and [object]::ReferenceEquals($s, $script:s)
    if ($form -and $s.Extra -ceq $script:savedExtra -and $script:xt.Text.Trim() -ceq $script:savedExtra -and [IO.File]::Exists($script:Ini)) {
        $disk = $null
        foreach ($line in [IO.File]::ReadLines($script:Ini)) {
            if ($line -match '^Extra=(.*)$') { $disk = $Matches[1] }
        }
        if ($null -ne $disk -and $disk -cne $script:savedExtra) {
            $s.Extra = (Get-UserSwitches $disk).Trim()
            $script:xt.Text = $s.Extra
        }
    }
    $s.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" } | Set-Content -LiteralPath $script:Ini -Encoding UTF8
    if ($form) { $script:savedExtra = $s.Extra }
}

# The game's own graphics settings each profile writes into data\<title id>\settings.ini (`default`: the title's
# own value). High end: the title's own Series X settings, ray tracing included: the picture of the reference run.
# Low end: what lowered memory and GPU time on 8 GB cards / 16 GB RAM (world detail 0.5 was +2.4 fps with clean
# ground; small objects culled sooner; lower-cost shadows, volumetrics, reflections, particles and hair).
$GameKeys = 'texture_detail', 'lod_scale', 'grass_lod', 'small_cull_threshold', 'volumetrics_quality', 'directional_shadow_quality',
    'reflection_quality', 'full_size_reflections', 'particle_quality', 'hair_gpu_memory_budget', 'texture_streaming_quality',
    'rt_directional_shadows', 'rt_local_shadows', 'rt_lod_light_shadows', 'rt_dynamic_shadows', 'bvh_quality', 'global_illumination_quality',
    'motion_blur', 'upscaler_sharpening', 'taa', 'local_shadow_quality', 'tex_lod_scale_global',
    # The game's own graphics rows added to F10's Untested page (by DexterZoo): always `default`, the stock value the
    # title sets itself for the console picked (Series S or Series X). Not tested in depth or measured.
    'ambient_lighting_quality', 'anisotropic_filtering', 'hair_quality', 'terrain_quality', 'terrain_shadow_quality',
    'water_reflection_quality', 'water_refraction_quality', 'particle_lighting_quality', 'scattering_volume_quality',
    'sharpen_enabled', 'fsr_sharpen', 'fsr_quality'
# High end: the console's detail, draw distance included (0.5 in 07.2 measured within noise, 48.0 vs 47.2 fps, and
# players saw textures and buildings flip between low and high detail).
# 2026-12-16: the tested picks of victory-bogdy V2.4 (RX 9060 XT): sun shadows, local shadows and reflections medium,
# far textures sharper (texture distance 1.5). Medium shadows were already the RX 6000/7000 fix for flickering shadows.
$HighGame = @{
    directional_shadow_quality = 'medium'; local_shadow_quality = 'medium'; reflection_quality = 'medium'; tex_lod_scale_global = '1.5'
}
$LowGame = @{
    # Series X with a few steps down, video memory kept under 8 GB (players on 8 GB cards stayed off Series S for its
    # look). Global illumination medium: at low the bounce lighting flickered (testers: zero flicker at medium).
    texture_detail = '1 level down'; lod_scale = '0.75'; grass_lod = '0.5'
    volumetrics_quality = 'medium'; directional_shadow_quality = 'medium'; reflection_quality = 'medium'
    hair_gpu_memory_budget = 'low'; texture_streaming_quality = 'low'; global_illumination_quality = 'medium'
    local_shadow_quality = 'medium'
}

# Ultra (maxed PC): Series X base with every Detail setting at its top safe value. Global illumination stays high: at ultra it
# speckles the reflections with coloured dots.
$UltraGame = @{
    texture_detail = 'full'; lod_scale = '1.5'; grass_lod = '1.5'; small_cull_threshold = '0'; rt_dynamic_shadows = 'on'
    texture_streaming_quality = 'ultra'; directional_shadow_quality = 'ultra'; reflection_quality = 'ultra'
    volumetrics_quality = 'ultra'; particle_quality = 'ultra'; hair_gpu_memory_budget = 'ultra'; rt_directional_shadows = 'ultra'
    global_illumination_quality = 'high'
}

# First start, Detect and Profile use one output limit. Monitor is a separate manual
# choice. Keep the requested output within the supported sizes on smaller displays.
function Get-ProfileDisplay($hw, $s, $bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds, [switch]$PolarisAuto) {
    $aboveQuality = $bounds.Width -ge 1920 -and $bounds.Width -lt 2880
    $height = [Math]::Min([int]$bounds.Height, [int][Math]::Floor($bounds.Width * 9.0 / 16))
    if ($PolarisAuto) {
        if ($hw.Gen -ne 'Polaris') {
            $height = [Math]::Min([int]$height, [int]$(if ($hw.VramGB -lt 6) { 720 } elseif ($hw.VramGB -lt 8) { 936 } else { 1080 }))
        }
        $limit = if ($height -ge 1080) { '1080p' } elseif ($height -ge 936) { '936p' } else { '720p' }
    }
    if ($s.ProfileRules -eq 'Classic') {
        # Older setups used the desktop height for both Profile and Monitor.
        $monitor = if ($bounds.Height -ge 2160 -and $hw.VramGB -ge 10) { 'Game' }
            elseif ($bounds.Height -ge 1440) { '1440p' } else { '1080p' }
        $quality = if ($PolarisAuto) { 'Performance' } elseif ($hw.Gen -eq 'RDNA2') { 'Quality' } else { 'Monitor' }
        $resolution = if ($PolarisAuto) { $limit } else { $monitor }
        return [pscustomobject]@{ Resolution=$resolution; Monitor=$monitor; Quality=$quality
            Cap='60'; MonitorAboveQuality=$aboveQuality }
    }
    $monitor = if ($height -ge 2160 -and $hw.VramGB -ge 10) { 'Game' }
        elseif ($height -ge 1440) { '1440p' }
        elseif ($height -ge 1080) { '1080p' }
        elseif ($height -ge 936) { '936p' }
        else { '720p' }
    $low = (Get-Profile $hw $s) -eq 'Low end'
    $resolution = if ($PolarisAuto) { $limit }
        elseif ($height -lt 1080) { $monitor }
        elseif (!$low -and $hw.VramGB -ge 16 -and $height -ge 1440) { '1440p' }
        else { '1080p' }

    # The lighter tier must not request more pixels than the 10-15 GB Quality
    # path. Preserve the engine's lower monitor-derived scale on wide screens
    # (1920 / desktop width, or 0.5 outside its supported range).
    $quality = 'Monitor'
    if ($PolarisAuto) { $quality = 'Performance' }
    elseif ($hw.Gen -eq 'RDNA2' -or $resolution -eq '720p' -or (!$low -and $hw.VramGB -lt 16)) { $quality = 'Quality' }
    elseif ($low) {
        if ($bounds.Width -ge 3840 -or $bounds.Width -lt 1920) { $quality = 'Performance' }
        elseif ($bounds.Width -le 2880) { $quality = 'Quality' }
    }
    $cap = if ($hw.Threads -gt 0 -and $hw.Threads -lt 12) { '40' } else { '60' }
    [pscustomobject]@{ Resolution=$resolution; Monitor=$monitor; Quality=$quality; Cap=$cap
        MonitorAboveQuality=$aboveQuality }
}

# Save the automatic choices, not a snapshot of the first Windows adapter.
# Get-Launch resolves them after the GPU check and on later hardware changes.
function Reset-AutoSettings($s) {
    foreach ($key in 'GraphicsDriver','ProfileRules','Profile','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp','Console','Resolution','Upscaler','UpscaleQuality','Taa','FsrVersion',
        'FrameRate','FrameGen','AmdNrFgMode','AntiLag','Compile','ShaderOptimizer','CrashFix','CrashData','Window','StreamBudget','SpeckleFilter') {
        $s[$key] = $Defaults[$key]
    }
    foreach ($key in @($s.Keys)) { if ($key -like 'D_*') { $s[$key] = 'Profile' } }
}

# Try render scale at the profile's detail before reducing the world settings.
# Both profiles already request medium shadows and reflections.
$TuneSteps = @(
    @{ N = "the profile's detail" },
    @{ N = 'draw distance 0.75, grass 0.5'; D_lod_scale = '0.75'; D_grass_lod = '0.5' },
    @{ N = 'draw distance 0.75, grass 0.25, small objects 2'; D_lod_scale = '0.75'; D_grass_lod = '0.25'; D_small_cull_threshold = '2' },
    @{ N = 'draw distance 0.5, grass 0.25, small objects 4'; D_lod_scale = '0.5'; D_grass_lod = '0.25'; D_small_cull_threshold = '4' }
)

function Measure-RunFps($err, [switch]$Started) {
    # The countdown and the score must use the same gameplay samples.
    if (!$err -or ![IO.File]::Exists($err)) { return }
    $from = $null; $fs = $null; $rd = $null
    $v = @()
    $inv = [Globalization.CultureInfo]::InvariantCulture
    try {
        $fs = [IO.File]::Open($err, 'Open', 'Read', 'ReadWrite')
        $rd = [IO.StreamReader]::new($fs)
        while ($null -ne ($line = $rd.ReadLine())) {
            if ($line.IndexOf('draws/frame', [StringComparison]::Ordinal) -lt 0) { continue }
            $line = $line -replace "\x1b\[[0-9;]*m", ''
            if ($line -notmatch '^(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)\.\d+Z\s+.*?jaxe_gpu::host:?\s+(\d+(?:\.\d+)?) fps, .*?, (\d+) draws/frame') { continue }
            if ([double]$Matches[3] -lt 1500) { continue }
            $t = [datetime]::MinValue
            if (![datetime]::TryParseExact($Matches[1], 'yyyy-MM-ddTHH:mm:ss', $inv, 'None', [ref]$t)) { continue }
            if ($Started) { return $true }
            if ($null -eq $from) { $from = $t }
            if (($t - $from).TotalSeconds -ge 40) { $v += [double]$Matches[2] }
        }
    } catch [IO.IOException], [UnauthorizedAccessException] {
        return
    } finally {
        if ($rd) { $rd.Dispose() } elseif ($fs) { $fs.Dispose() }
    }
    if ($v.Count -lt 8) { return $null }
    $v = $v | Sort-Object
    # PowerShell casts 5.5 to 6. Use integer division for the zero-based midpoint.
    $mid = $v.Count -shr 1
    if ($v.Count % 2) { return $v[$mid] }
    ($v[$mid - 1] + $v[$mid]) / 2
}

# The hidden window still owns the dispatcher. Service it during the sampling
# intervals and during the child's graceful shutdown, including a launcher close.
function Wait-TuneStep($process, [int]$milliseconds, [switch]$Stopping) {
    if ($process.HasExited) { return }
    if (!$f) { [void]$process.WaitForExit($milliseconds); return }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while (!$process.HasExited) {
        [Windows.Forms.Application]::DoEvents()
        if ($script:closing -and !$Stopping) { return }
        $left = $milliseconds - [int]$clock.ElapsedMilliseconds
        if ($left -le 0 -or $process.WaitForExit([Math]::Min(50, $left))) { return }
    }
}

function Invoke-Tune($target) {
    if ($script:tuning -or $script:closing) { return }
    if (-not (Test-Ready $s)) { return }
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not $script:Tune -and (Show-Msg "BENCHMARK: this runs the game as a test, not to play.`n`nThe game starts and closes by itself once per step (about 3-4 minutes each, up to 6 steps). Each time it presses through the menus, loads your save and turns the camera around the busiest view, to measure median game FPS against your $target fps target. Tune applies 1080p, FSR and default TAA on success. Frame generation is off during testing. RX 7000 on Auto also tries FSR 3.1 before reducing detail.`n`nDon't touch the mouse, keyboard or controller until the result shows. Start?" 'YesNo' 'Warning') -ne 'Yes') { return }
    # Cache migration can save settings. Do it and sync the form once, before applying test values.
    Initialize-Cache
    [void](Sync-FromGame)
    $tuneInput = Join-Path $env:TEMP ("jaxe-tune-{0}.txt" -f [guid]::NewGuid())
    $results = @(); $chosen = $null; $best = $null; $bestFps = 0
    $script:tuning = $true
    try {
        if ($f) { $f.Hide() }
        Set-Content -LiteralPath $tuneInput -Value @('45s press A', '60s press A', '75s press A', '90s press A', '20s stick r 0.6 0') -Encoding ASCII
        $trial = $hw.Gen -eq 'RDNA3' -and $s.FsrVersion -eq 'Auto' -and ($s.Engine -ne 'RX 6000 build' -or $s.GraphicsDriver -eq 'RADV (Experimental)')
        $display = Get-ProfileDisplay $hw $s
        $scale = $s.UpscaleQuality
        if (!$scale -or $scale -eq 'Profile') {
            $scale = if ($display.Quality -eq 'Monitor') { 'Profile' } else { $display.Quality }
        }
        $steps = @($TuneSteps[0])
        if ($trial) { $steps += @{ N = "the profile's detail with FSR 3.1"; FsrVersion = '3.1 (FSR 3)' } }
        if ($scale -in 'Native','Ultra Quality' -or ($scale -eq 'Profile' -and $display.MonitorAboveQuality)) {
            $steps += @{ N = "the profile's detail"; UpscaleQuality = 'Quality' }
        }
        $steps += @($TuneSteps | Select-Object -Skip 1)
        $seen = @{}
        foreach ($step in $steps) {
            $st = $step.Clone()
            if ($st.UpscaleQuality) { $scale = $st.UpscaleQuality }
            $st.UpscaleQuality = $scale
            $st.N += ", FSR $scale"
            # Keep the faster version for lower-detail runs, preferring Auto on ties.
            if ($trial -and !$st.FsrVersion -and $best.FsrVersion) {
                $st.FsrVersion = $best.FsrVersion
                $st.N += ' with FSR 3.1'
            }
            $run = [ordered]@{}
            foreach ($k in $s.Keys) { $run[$k] = if ($k -like 'D_*') { 'Profile' } else { $s[$k] } }
            $run.Resolution = '1080p'; $run.Upscaler = 'FSR'; $run.Taa = 'Default'
            foreach ($k in $st.Keys) { if ($k -ne 'N') { $run[$k] = $st[$k] } }
            $run.FrameRate = 'Uncapped'; $run.FrameGen = 'Off'; $run.AmdNrFgMode = 'Off'
            # Compare what the game receives. The first reduction already matches
            # Low end, and the draw-distance slider can collapse further steps.
            $game = (Get-Launch $hw $run).Game
            $key = @($game.fsr_version, $game.upscaler_mode, $game.lod_scale, $game.grass_lod, $game.small_cull_threshold) -join '|'
            if ($seen.ContainsKey($key)) { continue }
            $seen[$key] = $true
            $p = Start-Game $run $hw -TuneInput $tuneInput
            if (-not $p) { $best = $null; break }
            Wait-TuneStep $p 3000
            $err = $p.JaxeRunLog
            # Allow up to seven minutes overall, including 100 s in the world.
            $inWorld = $null; $t0 = Get-Date
            while (!$script:closing -and !$p.HasExited -and ((Get-Date) - $t0).TotalMinutes -lt 7) {
                Wait-TuneStep $p 5000
                if ($script:closing -or $p.HasExited) { break }
                if (-not $inWorld -and (Measure-RunFps $err -Started)) { $inWorld = Get-Date }
                if ($inWorld -and ((Get-Date) - $inWorld).TotalSeconds -ge 100) { break }
            }
            if (!$p.HasExited) {
                [void]$p.CloseMainWindow()
                Wait-TuneStep $p 25000 -Stopping
                if (!$p.HasExited) { $p.Kill() }
            }
            if ($script:closing) { return }
            $fps = Measure-RunFps $err
            $results += "$($st.N): $(if ($fps) { "$fps fps" } else { 'no reading' })  $([IO.Path]::GetFileName($err))"
            # A stalled step would repeat the same menu on every remaining launch.
            # Do not commit a partial comparison even if an earlier step scored.
            if (!$fps) { $best = $null; break }
            if (!$best -or $fps -gt $bestFps) { $best = $st; $bestFps = $fps }
            if ($fps -ge $target) { $chosen = $st; break }
        }
    } finally {
        if ($env:JAXE_INPUT_SCRIPT -eq $tuneInput) { Remove-Item Env:JAXE_INPUT_SCRIPT }
        Remove-Item -LiteralPath $tuneInput -Force -ErrorAction SilentlyContinue
        try { if ($f -and !$script:closing) { $f.Show() } }
        finally { $script:tuning = $false }
    }
    if ($script:closing) { return }
    if ($best) {
        $last = if ($chosen) { $chosen } else { $best }
        foreach ($k in @($s.Keys)) { if ($k -like 'D_*') { $s[$k] = 'Profile' } }
        $s.Resolution = '1080p'; $s.Upscaler = 'FSR'; $s.Taa = 'Default'
        foreach ($k in $last.Keys) { if ($k -ne 'N') { $s[$k] = $last[$k] } }
        $s.FrameRate = "$target"
        # Show-Tier reads the form, so update the controls first.
        if ($boxes) { foreach ($k in @($boxes.Keys)) { if ($s.Contains($k)) { Set-Val $k } } }
        Save-Settings $s
        if ($boxes) { Show-Tier }
        $head = if ($chosen) { "Kept: $($chosen.N) (median $fps fps, target $target fps)." } else { "No step reached $target fps; kept the closest: $($last.N) ($bestFps fps)." }
    } else {
        $head = 'Auto Tune stopped without enough gameplay FPS readings. Launcher settings are unchanged. Start a normal game and load a save before retrying.'
        if (!$script:Tune) { $head = TL 'play.tuneStopped' $head }
    }
    $file = "logs\tune-$(Get-Date -Format 'yyyyMMdd-HHmmss').txt"
    $report = "$head`n`n" + ($results -join "`n") + "`n`n$file"
    New-Item -ItemType Directory -Force "$Root\logs" | Out-Null
    Set-Content -LiteralPath (Join-Path $Root $file) -Value $report
    if ($script:Tune) { $report } else { Show-Msg $report | Out-Null }
}

# Series is the UI selection. The tier and hardware fixes follow the actual GPU.
# These manual picks are only used when the adapter cannot be identified.
$SeriesProfiles = 'RX 9000', 'RX 7000', 'RX 6000'
function Get-Series($hw) {
    switch ($hw.Gen) {
        'RDNA4' { return 'RX 9000' }
        'RDNA3' { return 'RX 7000' }
        'RDNA3.5' { return 'RX 7000' }
        'RDNA2' { return 'RX 6000' }
        'RDNA1' { return 'RX 5000' }
        'Polaris' { return 'RX 400/500' }
    }
    # Labels only. A model name never establishes a rendering capability.
    switch -Regex ([string]$hw.Gpu) {
        '\bGTX\s*9\d{2}(?:Ti|M)?\b' { return 'GTX 9xx' }
        '\bGTX\s*10\d{2}(?:Ti|M)?\b' { return 'GTX 10xx' }
        '\bGTX\s*16\d{2}(?:Ti|SUPER)?\b' { return 'GTX 16xx' }
        '\bRTX\s*([2-5]0)[1-9]\d(?:Ti|SUPER)?\b' { return "RTX $($Matches[1])xx" }
        '\b(NVIDIA|GeForce)\b' { return 'NVIDIA' }
        '\bIntel(?:\(R\))?\s+Arc\b' { return 'Intel Arc' }
        '\b(?:RX\s+)?Vega\s*(56|64)\b' { return 'Vega' }
        default { return 'Other' }
    }
}
function Get-SeriesProfile($hw, $s) {
    if ($s.GenericProfile -eq 'On') { return 'Other' }
    $series = Get-Series $hw
    if ($series -eq 'Other' -and $s.Profile -in $SeriesProfiles) { return $s.Profile }
    $series
}
function Get-Profile($hw, $s) {
    $laptop = $hw.Gpu -match 'RX\s*\d{4}\s*M\b|Radeon\s*\d{3}M|8\d0M'
    if ($s.ProfileRules -ne 'Classic' -and $hw.Gpu -match 'RX\s*\d{4}\s*S\b|\bLaptop GPU\b') { $laptop = $true }
    # Video memory decides (2026.12.11); RAM only below 16 GB (a 16 GB PC reports about 15.9).
    if ($hw.VramGB -lt 10 -or $hw.RamGB -lt 15 -or $laptop) { 'Low end' } else { 'High end' }
}

# What a launch uses: environment, command line, game settings and a one-line summary.
# Accent and background of each skin as #RRGGBB (same colours as the theme block below); the game's F1/F10 overlays
# get them too. Static so it also works with -NoGui, where the theme block never runs.
function Get-ThemeHex($name) {
    $tbl = @{
        Purple = @('#FFA846', '#3A1A5C'); Red = @('#ED1C24', '#161619'); Midnight = @('#38BDF8', '#131A24')
        Santos = @('#34D399', '#161B19'); Gold = @('#EAB308', '#121216'); Synth = @('#EC4899', '#180E26'); Slate = @('#CBD5E1', '#1C1D21')
    }
    $v = if ($tbl.ContainsKey("$name")) { $tbl["$name"] } else { $tbl['Red'] }
    [pscustomobject]@{ Accent = $v[0]; Bg = $v[1] }
}
# Whether Windows has HDR on for an active display (DisplayConfig advanced colour, bit 1 = enabled).
function Test-WindowsHdr {
    try {
        if (-not ('jaxeLauncher.Hdr' -as [type])) {
            Add-Type -Namespace jaxeLauncher -Name Hdr -MemberDefinition @'
[DllImport("user32.dll")] static extern int GetDisplayConfigBufferSizes(uint f, out uint p, out uint m);
[DllImport("user32.dll")] static extern int QueryDisplayConfig(uint f, ref uint p, byte[] paths, ref uint m, byte[] modes, System.IntPtr t);
[DllImport("user32.dll")] static extern int DisplayConfigGetDeviceInfo(byte[] packet);
public static bool On() {
    uint np, nm;
    if (GetDisplayConfigBufferSizes(2, out np, out nm) != 0) return false;
    byte[] paths = new byte[np * 72], modes = new byte[nm * 64];
    if (QueryDisplayConfig(2, ref np, paths, ref nm, modes, System.IntPtr.Zero) != 0) return false;
    for (int i = 0; i < np; i++) {
        byte[] q = new byte[32];
        System.BitConverter.GetBytes(9).CopyTo(q, 0); System.BitConverter.GetBytes(32).CopyTo(q, 4);
        System.Array.Copy(paths, i * 72 + 20, q, 8, 12);   // target adapter LUID and id
        if (DisplayConfigGetDeviceInfo(q) == 0 && (System.BitConverter.ToUInt32(q, 20) & 2) != 0) return true;
    }
    return false;
}
'@
        }
        [jaxeLauncher.Hdr]::On()
    } catch { $false }
}
# Quick setup selects one neural renderer. Resolve its preset on a copy so
# switching back restores the user's AMD-NR settings. Keep older advanced profiles.
function Resolve-AmdNrQuick($s, $hw, [switch]$OverridesOnly) {
    # The UI needs just the fields owned by the AMD-NR preset, including values
    # that happen to match the player's saved Custom choices.
    if ($OverridesOnly -and $s.AmdNrQuickNr -ne 'On') { return @{} }
    # Ray reconstruction / path tracing are not offered here: AMD-NR's Ray Regeneration only replaces a game's DLSS Ray
    # Reconstruction call, and this title makes none (players saw no Ray Regeneration with GPU spoofing either).
    if ($s.AmdNrQuickNr -eq 'Native Mochi') {
        # Keep the player's advanced AMD-NR choices for when they switch back.
        # A separate 5x/6x request may still need the suite for FG only.
        $o = [ordered]@{}; foreach ($k in $s.Keys) { $o[$k] = $s[$k] }
        foreach ($k in 'AmdNrEnabled','AmdNrRuntime','AmdNrRtgi','AmdNrGi','AmdNrLook','AmdNrNeuralLight','AmdNrRayRegen','AmdNrOtterRR') { $o[$k] = 'Off' }
        $o.AmdNrFsr4Fast = 'Off (Stock)'
        return $o
    }
    if ($s.AmdNrQuickNr -ne 'On') { return $s }
    if ($OverridesOnly) { $o = @{} }
    else { $o = [ordered]@{}; foreach ($k in @($s.Keys)) { $o[$k] = $s[$k] } }
    $p = [string]$s.AmdNrQuickPreset
    $o.AmdNrEnabled = 'On'
    if ($s.AmdNrRuntime -eq 'Off') { $o.AmdNrRuntime = 'Auto' }
    if ($p -ne 'Custom') {
        $o.AmdNrFgPacing = switch ($p) { 'Quality' { 'Smooth (Extra pacing)' } 'Low latency' { 'Low latency' } default { 'Auto' } }
        $o.AmdNrPasses = switch ($p) { 'Quality' { '3' } 'Low latency' { '1' } default { '2' } }
        $o.AmdNrPlacement = if ($p -eq 'Quality') { 'After upscaling (Sharper)' } else { 'Before upscaling (Faster)' }
        $o.AmdNrWorkingScale = switch ($p) { 'Quality' { '100%' } 'Low latency' { '67%' } default { '85%' } }
        $o.AmdNrFastMode = if ($p -eq 'Low latency') { 'On' } else { 'Auto' }
        $o.AmdNrInterleave = if ($p -eq 'Low latency') { 'On (Faster)' } else { 'Off' }
    }
    $o
}
function Get-LinkedFrameGen($key, $v) {
    if ($key -eq 'FrameGen') {
        if ($v -match '^XeSS ([34])x \(OptiScaler\)$' -or $v -match '^XeSS ([56])x \(AMD-NR\)$') {
            return "XeFG $($Matches[1])x"
        }
        return 'Off'
    }
    if ($v -match '^XeFG ([56])x$') { return "XeSS $($Matches[1])x (AMD-NR)" }
    if ($v -match '^XeFG ([34])x$') { return "XeSS $($Matches[1])x (OptiScaler)" }
    if ($v -eq 'XeFG 2x') { return 'XeSS 2x' }
    if ($v -eq 'FSR-FG 2x') { return 'FSR 2x' }
    return 'Off'
}
# Shared with the standalone #109 capture. Even when log output is filtered,
# the count-table copies and both surrounding GPU barriers must still run.
function Set-RadeonLighting($e, $extra) {
    $e.JAXE_FAST_COMPUTE_SHADERS = 'b1317a69b11072be'
    $e.JAXE_SUBRENDER_WORKERS = '5'
    foreach ($flag in 'SMART_TRIM','COMPACT_HEAPS','VIEW_RESIDENCY','OBJECT_DIRECT','COPY_ON_GRAPHICS') {
        $e.Remove("JAXE_$flag")
    }
    # The guard needs the ordered graphics queue. Broad probe captures would
    # disable the limit trace and change the synchronization under test.
    $off = 'ASYNC_COMPUTE','PROBE_CHAIN','GUIDE_LEGACY','RT_FAST_TRACE','ALIAS_SHARE'
    $on = 'BARRIER_ORDER_FIX','RT_CURRENT_FRAME','LOCAL_SHADOW_ISOLATION',
          'FINAL_GATHER_0','FINAL_GATHER_1','FINAL_GATHER_SYNC','FIXED_PARITY','GI_HISTORY',
          'GI_NORMALS','REFLECTION_TRACK','SIGNED_GUIDE','RDNA_REFLECTIONS','REFLECTION_RULES',
          'REFLECTION_SYNC','PROBE_CHAIN_SYNC','IRRADIANCE_GUARD'
    foreach ($flag in $off) { $e["JAXE_$flag"] = '0' }
    foreach ($flag in $on) { $e["JAXE_$flag"] = '1' }
    foreach ($flag in 'ONE_QUEUE','LIGHTING_SYNC','LIGHTING_PROBES','LIGHTING_DEEP','LIGHTING_STATS',
            'LIGHTING_EDGES','REFLECTION_PROBES','PROBE_WRITERS','FILTER_STATS') {
        $e["JAXE_$flag"] = '0'
    }
    $e.JAXE_LIGHTING_MONITOR = '1'
    $e.JAXE_IRRADIANCE_LIMIT_TRACE = '1'

    # Only filter this launch's copy of Advanced. Leave diagnostics and unrelated switches alone.
    if (!$extra) { return }
    foreach ($flag in $off + $on) {
        $key = "JAXE_$flag"
        if ($extra.Contains($key) -and $extra[$key] -ne $e[$key]) {
            $extra.Remove($key)
            $key
        }
    }
    # fast-cs overlays run last. All-mode and these four hashes replace guarded
    # FinalGather/history shaders. Allow unrelated hash lists and explicit Off.
    $fast = $extra.JAXE_FAST_COMPUTE_SHADERS
    if ($fast -in '1','on','true','yes','all' -or
        $fast -match '(?:^|,)\s*(2dc364df5d3278b8|940c2635dc1312f4|34fb51b8a0312e82|f0c91b4d2578f5bf)\s*(?:,|$)') {
        $extra.Remove('JAXE_FAST_COMPUTE_SHADERS')
        'JAXE_FAST_COMPUTE_SHADERS'
    }
}

# A fast-cs file with the same hash cannot substitute for guarded history or half clears.
function Test-RadeonLightingFiles($dir) {
    $required = @(
        '4e816e1ef600ddcf','559d9f0184e15fe3','b1eb5db361c10621','c07823591d4c66c0',
        'f22a76fcb967ee59','f607780aa8e502d0',
        'finalgather-static\2dc364df5d3278b8','finalgather-static\940c2635dc1312f4',
        'lighting-history\34fb51b8a0312e82','lighting-history\f0c91b4d2578f5bf',
        'lighting-history\stability\34fb51b8a0312e82'
    )
    foreach ($name in $required) {
        $path = Join-Path $dir "radeon-lighting\$name.compute.dxil"
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { return $false }
    }
    Test-Path -LiteralPath (Join-Path $dir 'fast-cs\b1317a69b11072be.compute.dxil') -PathType Leaf
}

function Test-MeshGuardGpu($hw) {
    return $hw.Gpu -match '\bRX\s*(6700\s*(M|XT)|7900\s*XTX?)\b'
}

function Set-UploadPolicy($settings, $envMap) {
    # Auto preserves the shipped direct feed. Advanced switches are applied last.
    $envMap.JAXE_FEED_DIRECT = [int]($settings.UploadMode -notin 'Staged','Off')
    if ($settings.UploadMode -eq 'Off') { $envMap.JAXE_GPU_UPLOAD = 0 }
    if ($settings.DirectObjects -eq 'On') { $envMap.JAXE_OBJECT_DIRECT = 1 }
    if ($settings.DirectObjects -eq 'Off') { $envMap.JAXE_OBJECT_DIRECT = 0 }
    if ($settings.DirectPieces -eq 'On') { $envMap.JAXE_PIECES_DIRECT = 1 }
    if ($settings.DirectPieces -eq 'Off') { $envMap.JAXE_PIECES_DIRECT = 0 }
    if ($settings.UploadReserve -match '^(512|1024|2048) MB$') {
        $envMap.JAXE_UPLOAD_RESERVE_MB = $Matches[1]
    }
}

function ConvertFrom-GpuProbe([string]$text, [string]$failure) {
    # Older engines only print JAXE_GPU. New ones print DXGI before loading Vulkan.
    $dx = [regex]::Match($text, '(?m)^JAXE_DXGI\t(discrete|uma|software|remote|unknown)\t([0-9A-F]{4}:[0-9A-F]{4})\t(\d+)\t(yes|no|unknown)\t([^\t\r\n]+)')
    $record = [regex]::Match($text, '(?m)^JAXE_GPU\t(full|partial|limited|shared|unknown)\t(\d+)\t(\d+)\t(yes|no|unknown)\t([^\t\r\n]+)')
    $vk = [regex]::Match($text, '(?m)^JAXE_VK\t(discrete|integrated|virtual|cpu|other)\t(\d+\.\d+\.\d+)\t([^\t\r\n]*)')
    $reason = [regex]::Match($text, '(?m)^JAXE_VK_ERROR\t([^\r\n]+)').Groups[1].Value
    $kind = $dx.Groups[1].Value
    $pci = $dx.Groups[2].Value
    $vkKind = $vk.Groups[1].Value
    if ($record.Success) {
        $g = $record.Groups
        $state = $g[1].Value
        $mapped = $g[2].Value
    } elseif ($dx.Success) {
        $g = $dx.Groups
        $state = 'unknown'
        $mapped = $null
        $reason = "Vulkan did not finish. $failure".Trim()
    } else { return }
    $total = $g[3].Value; $upload = $g[4].Value; $gpu = $g[5].Value
    if ($kind -in 'software','remote' -or $vkKind -in 'virtual','cpu') {
        $state = 'nonlocal'
        $type = if ($kind -eq 'remote' -or $vkKind -eq 'virtual') { 'Remote or virtual adapter' } else { 'Software renderer' }
    } elseif ($kind -eq 'uma' -or $vkKind -eq 'integrated' -or $state -eq 'shared') {
        $state = 'shared'
        $type = if ($vkKind -eq 'integrated') { 'iGPU' } else { 'shared memory, usually integrated' }
    } elseif ($kind -eq 'discrete' -or $vkKind -eq 'discrete' -or $state -in 'full','partial','limited') {
        $type = 'Dedicated GPU'
    } else { $type = 'GPU type unverified' }

    $tip = @("Jaxe GPU: $gpu ($type)", "D3D12 GPU upload support: $upload")
    if ($vk.Success) {
        $tip += "Vulkan $($vk.Groups[2].Value) ($vkKind)"
        if ($vk.Groups[3].Value) { $tip += "Vulkan driver: $($vk.Groups[3].Value)" }
    }
    if ($mapped -and $mapped -ne '0') { $tip += "CPU-visible VRAM (Vulkan estimate): $mapped MiB" }
    if ($total -ne '0') { $tip += "Dedicated VRAM (DXGI): $total MiB" }
    if ($state -eq 'unknown') {
        if (!$reason) {
            $reason = if ($total -eq '0') { 'DXGI did not report a dedicated VRAM size.' }
                elseif ($vkKind -eq 'discrete') { 'Vulkan reported no CPU-visible local VRAM heap.' }
                elseif ($vkKind) { 'Vulkan could not identify a dedicated GPU.' }
                else { 'This engine returned no Vulkan measurement. Check for a Jaxe or GPU driver update.' }
        }
        # On discrete hardware GPU upload support implies CPU-accessible VRAM.
        # It cannot tell us a size, and UMA GPUs can support uploads too.
        if ($kind -eq 'discrete' -and $upload -eq 'yes' -and (!$vkKind -or $vkKind -eq 'discrete')) {
            $state = 'likely'
            $tip += 'DirectX reports CPU access to dedicated VRAM. The size is unverified.'
        }
    }
    if ($reason) { $tip += $reason }
    $label = @{ full='Full access'; partial='Partial access'; limited='Limited access'; shared='Shared memory'
        nonlocal=$type; likely='Likely active (DirectX)'; unknown='Unknown' }[$state]
    if ($state -eq 'shared' -and $vkKind -eq 'integrated') { $label = 'Integrated GPU' }
    if ($state -eq 'unknown' -and $dx.Success) {
        $label = if (!$record.Success -or !$vk.Success) { 'Vulkan check failed' }
            elseif ($total -eq '0') { 'VRAM size missing' }
            else { 'No VRAM reading' }
    }
    # A missing DirectX feature says nothing about the measured VRAM window.
    $color = if ($state -eq 'full') { 'GoodBrush' }
        elseif ($state -in 'limited','partial','shared','nonlocal') { 'WarnBrush' } else { 'TextBrush' }
    [pscustomobject]@{
        Label="ReBAR: $label"; Tip=($tip -join [Environment]::NewLine); Color=$color
        State=$state; Gpu=$gpu; Upload=$upload; Pci=$pci
        Kind=$kind; DedicatedMB=($dx.Groups[3].Value -as [uint32])
    }
}

function Get-RebarSystem {
    # ProductName can still say Windows 10 on Windows 11. Use the actual build number.
    $build = 0; $windows = 'Windows'; $boot = 'Unknown'
    try {
        $os = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction Stop
        $build = [int]$os.CurrentBuildNumber
        if ($os.InstallationType -eq 'Client') {
            if ($build -ge 22000) { $windows += ' 11' } elseif ($build -ge 10240) { $windows += ' 10' }
        }
        if ($os.DisplayVersion) { $windows += ' ' + $os.DisplayVersion }
    } catch { Write-Verbose $_ }
    try {
        [uint32]$type = 0
        if ([jaxeUi.Native]::GetFirmwareType([ref]$type)) {
            if ($type -eq 1) { $boot = 'Legacy BIOS' } elseif ($type -eq 2) { $boot = 'UEFI' }
        }
    } catch { Write-Verbose $_ }
    [pscustomobject]@{ Build=$build; Windows=$windows; Boot=$boot }
}

function Get-RebarDriver($result, $hardware, [datetime]$today = [datetime]::Today) {
    # Match the selected adapter even if the launcher profiled a different one.
    # A PCI vendor/device pair can be shared by two cards of the same model.
    if ($result.Pci) {
        $vendor, $device = $result.Pci -split ':'
        $drivers = @($hardware.VideoControllers | Where-Object { $_.PNPDeviceID -like "PCI\VEN_$vendor&DEV_$device&*" })
    } else {
        $drivers = @($hardware.VideoControllers | Where-Object { $_.Name -and $_.Name -eq $result.Gpu })
    }
    if ($drivers.Count -eq 1) {
        $driver = $drivers[0]
    } elseif (!$hardware.VideoControllers -and !$result.Pci -and $hardware.Gpu -eq $result.Gpu) {
        $driver = $hardware
    } else {
        $why = if ($drivers.Count -gt 1) { 'multiple matching adapters' } else { 'no matching Windows adapter' }
        return [pscustomobject]@{ Text="Display driver unavailable ($why)"; Old=$false }
    }
    $version = if ($driver.DriverVersion) { $driver.DriverVersion } else { 'version unavailable' }
    $date = $driver.DriverDate -as [datetime]
    $old = $false
    $age = 'date unavailable'
    if ($date -and $date.Year -ge 1990) {
        $days = ($today.Date - $date.Date).Days
        $stamp = $date.ToString('yyyy-MM-dd', [Globalization.CultureInfo]::InvariantCulture)
        $old = $days -gt 180
        $age = if ($days -lt 0) { "$stamp (future date, check the PC clock)" }
            elseif ($old) { "$stamp ($days days old, check for updates)" }
            elseif ($days -eq 0) { "$stamp (today)" }
            elseif ($days -eq 1) { "$stamp (1 day old)" }
            else { "$stamp ($days days old)" }
    }
    [pscustomobject]@{ Text="Display driver: $version, $age"; Old=$old; Name=$driver.Name }
}

function Get-RebarDetails($result, $system) {
    $os = if ($system.Build -gt 0) { "$($system.Windows) (build $($system.Build))" } else { 'Windows build unknown' }
    $tip = @($result.Tip, $os, "Windows boot mode: $($system.Boot)")
    $driver = Get-RebarDriver $result $hw
    $tip += $driver.Text
    if ($result.Pci) {
        $tip += "DirectX PCI vendor/device: $($result.Pci)"
        if ($driver.Name -and $driver.Name -ne $result.Gpu) {
            $tip += "Windows name for this PCI device: $($driver.Name)"
        }
    }
    $notice = @()
    if ($hw.Gpu -and $result.Gpu -and $hw.Gpu -ne $result.Gpu -and $hw.Gpu -ne $driver.Name) {
        $notice += "Jaxe uses $($result.Gpu)"
        $tip += "Launcher profile GPU: $($hw.Gpu). DirectX selected a different adapter."
    } elseif ($hw.VideoControllers.Count -gt 1 -or ($result.Pci -and !$driver.Name)) {
        $others = $hw.VideoControllers | Where-Object { $_.Name -notin $result.Gpu,$driver.Name } | ForEach-Object { $_.Name }
        if ($others) { $tip += 'Also detected by Windows: ' + ($others -join ', ') }
    }
    if ($driver.Old) { $notice += 'Check for driver updates' }
    if ($result.State -in 'shared','nonlocal') {
        $tip += 'If you have a dedicated card, check its driver. In Windows Settings > System > Display > Graphics, set jaxe.exe to High performance and restart the launcher.'
    }
    $firmware = ''
    if ($result.State -in 'limited','partial') {
        $firmware = switch ($system.Boot) {
            'Legacy BIOS' { 'Windows started in legacy mode. Check your PC maker''s UEFI migration instructions before changing CSM (legacy boot support). Switching it off can prevent Windows from starting.' }
            'UEFI' { 'Windows already boots in UEFI mode. If your GPU software reports ReBAR off, check your motherboard guide for Above 4G Decoding, Re-Size BAR and CSM (legacy boot support). Jaxe cannot read those switches.' }
            default { 'Run msinfo32 and check BIOS Mode. Consult your PC maker before changing boot settings.' }
        }
    }

    # https://devblogs.microsoft.com/directx/agility-sdk-1-613-0/
    # The build is a prerequisite. Only D3D12 can report capability on this adapter.
    $minBuild = 26080
    $summary = 'Direct GPU uploads unverified'
    $color = 'MutedBrush'
    $action = 'Jaxe could not verify direct upload support. It checks again when you play and can use regular copies.'
    if ($result.Upload -eq 'yes') {
        $summary = 'Direct GPU uploads supported'
        $action = 'DirectX 12 supports direct uploads. Under Graphics > GPU uploads, Auto lets Jaxe use them when memory is available. Off requests regular copies.'
    } elseif ($result.Upload -eq 'no') {
        $summary = 'Direct GPU uploads unavailable'
        $color = 'WarnBrush'
        if (!$system.Build) {
            $action = "Run winver to check your Windows version. Direct uploads require Windows 11 build $minBuild or later and a compatible graphics driver."
        } elseif ($system.Build -lt $minBuild) {
            $summary = 'Direct uploads need newer Windows'
            $action = "You have $os. DirectX 12 needs build $minBuild or later for direct uploads. A BIOS or driver change alone cannot add them. For this optional feature, use Windows 11 24H2 or newer with a compatible driver."
        } elseif ($result.State -in 'shared','nonlocal') {
            $action = 'DirectX 12 reports no upload support on this adapter. Jaxe can use regular copies.'
        } elseif ($result.State -in 'limited','partial') {
            $action = 'Windows meets the build requirement. Direct uploads on a dedicated graphics card also need ReBAR. Verify it first, then check the graphics driver.'
        } else {
            $action = 'Windows meets the build requirement. DirectX 12 reports no support on this GPU without giving a specific reason. Check for a driver update, then restart Jaxe.'
        }
    }
    [pscustomobject]@{
        Label=$result.Label; Color=$result.Color; State=$result.State; Gpu=$result.Gpu
        Tip=($tip -join [Environment]::NewLine); Firmware=$firmware
        OldDriver=$driver.Old; Notice=($notice -join [Environment]::NewLine)
        UploadText=$summary; UploadColor=$color; Action=$action
    }
}

function Start-RebarProbe {
    # Driver initialization is isolated. Never delay Play or change settings from a probe.
    if ($script:closing -or $script:barPid) { return }
    if (!(Test-Path -LiteralPath $ExeMain -PathType Leaf)) {
        Set-RebarStatus $null -Failure 'The main jaxe.exe is missing. Restore the engine files and restart the launcher.'
        return
    }
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $ExeMain
    $info.Arguments = 'gpu-probe'
    $info.WorkingDirectory = $Bin
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.StandardOutputEncoding = [Text.Encoding]::UTF8
    $info.EnvironmentVariables['VK_LOADER_LAYERS_DISABLE'] = '~implicit~'
    try { $script:barProcess = [Diagnostics.Process]::Start($info) }
    catch {
        Set-RebarStatus $null -Failure "Could not start the GPU check. $($_.Exception.Message)"
        return
    }
    $script:barPid = $script:barProcess.Id
    $button = $script:barChip
    $button.IsEnabled = $false
    $button.Tag = $null
    $button.ToolTip = $null
    $button.Label.Text = 'ReBAR: Checking...'
    $button.Uploads.Text = 'Checking direct GPU uploads'
    $button.Notice.Visibility = 'Collapsed'
    [Windows.Automation.AutomationProperties]::SetName($button, $button.Label.Text)
    $script:barRead = $script:barProcess.StandardOutput.ReadToEndAsync()
    $script:barClock = [Diagnostics.Stopwatch]::StartNew()
    $script:barTimedOut = $false
    $script:barTimer = New-Object Windows.Threading.DispatcherTimer
    $script:barTimer.Interval = [TimeSpan]::FromMilliseconds(150)
    $script:barTimer.Add_Tick({
        # 30 s: the first start after an update (new exe, cold driver) took 10-20 s here; warm runs take ~1 s.
        $result = $null
        $failure = 'The GPU report is incomplete. Check that the launcher and jaxe.exe are from the same release.'
        try {
            if (!$script:barProcess.HasExited -or !$script:barRead.IsCompleted) {
                if ($script:barClock.ElapsedMilliseconds -lt 30000) { return }
                if (!$script:barTimedOut) {
                    $script:barTimedOut = $true
                    if (!$script:barProcess.HasExited) { $script:barProcess.Kill() }
                    # Let the async reader drain any DXGI record without blocking the UI.
                    return
                }
                if ($script:barClock.ElapsedMilliseconds -lt 31000) { return }
            }
            if ($script:barTimedOut) { $failure = 'The GPU check timed out after 30 seconds.' }
            elseif ($script:barProcess.ExitCode -ne 0) { $failure = "The GPU check exited with code $($script:barProcess.ExitCode)." }
            if ($script:barRead.IsCompleted) {
                $text = $script:barRead.Result
                $problem = [regex]::Match($text, '(?m)^JAXE_GPU_ERROR\t([^\r\n]+)')
                if ($problem.Success) { $failure = "DirectX could not select a compatible GPU. $($problem.Groups[1].Value)" }
                $result = ConvertFrom-GpuProbe $text $failure
            }
        } catch { $failure = "The GPU check failed. $($_.Exception.Message)" }
        # A modal download can pump UI events partway through Play.
        if ($script:bgBusy) { return }
        $script:barTimer.Stop()
        $script:barPid = $null
        $script:barProcess.Dispose()
        Set-RebarStatus $result -Failure $failure
    })
    $script:barTimer.Start()
    if ($script:uiWin -and !$script:barCleanupAdded) {
        $script:barCleanupAdded = $true
        $script:uiWin.Add_Closed({
            if ($script:barTimer.IsEnabled) {
                $script:barTimer.Stop()
                try { if (!$script:barProcess.HasExited) { $script:barProcess.Kill() } }
                catch { Write-Verbose $_ } finally { $script:barProcess.Dispose() }
            }
        })
    }
}

function Set-StreamPolicy($hw, $s, $console, $e, $oldEngine = $false) {
    # The runtime selects a profile using the active D3D12 device, including
    # on hybrid systems where the launcher's adapter may differ.
    if (!$e.Contains('JAXE_MEMORY_AUTO') -and !$env:JAXE_MEMORY_AUTO) {
        $e.JAXE_MEMORY_AUTO = [int]($s.MemoryManagement -ne 'Off')
    }
    if ($s.StreamBudget -ne 'Auto') {
        if (!$e.Contains('JAXE_STREAM_AUTO') -and !$env:JAXE_STREAM_AUTO) { $e.JAXE_STREAM_AUTO = 0 }
        return
    }
    # Keep the native admission budget for required UI loads. Explicit budgets still win.
    if ($hw.IsAMD -and !$e.Contains('JAXE_STREAM_KEEP_TOTAL') -and !$env:JAXE_STREAM_KEEP_TOTAL) {
        $e.JAXE_STREAM_KEEP_TOTAL = 1
    }
    # Preserve the explicit larger-card reclaim opt-in independently of
    # automatic profile selection. Its pool settings remain overridable.
    if ($hw.VramGB -gt 12 -and $e.JAXE_VRAM_RECLAIM -eq '1' -and
        $s.MemoryManagement -ne 'Off' -and !$e.Contains('JAXE_STREAM_AUTO') -and !$env:JAXE_STREAM_AUTO) {
        $e.JAXE_STREAM_AUTO = 1
    }
    # Only the rollback engine needs a launcher-supplied small-card policy.
    $legacySmall = $oldEngine -and $hw.VramGB -gt 0 -and $hw.VramGB -lt 8 -and $hw.VramGB -ne 6
    # The runtime selects the default floor from the active console.
    # Preserve explicit floors and the older standalone opt-in.
    if (($e.JAXE_STREAM_AUTO -eq '1' -or $env:JAXE_STREAM_AUTO -eq '1' -or $legacySmall) -and
        !$e.Contains('JAXE_STREAM_FLOOR_MB') -and !$env:JAXE_STREAM_FLOOR_MB) {
        $e.JAXE_STREAM_FLOOR_MB = $(if ($console -eq 'Series S') { 2000 } else { 3600 })
    }
    if ($legacySmall -and $s.MemoryManagement -ne 'Off') {
        if (!$e.Contains('JAXE_STREAM_AUTO') -and !$env:JAXE_STREAM_AUTO) { $e.JAXE_STREAM_AUTO = 1 }
        if (!$e.Contains('JAXE_VRAM_TARGET_PCT') -and !$env:JAXE_VRAM_TARGET_PCT) { $e.JAXE_VRAM_TARGET_PCT = 88 }
    }
}


# RX 6000 Auto uses the current engine with a separate shader pack. Its missing
# soft-bloom variant must not block the independent glare, ghost or halo controls.
function Get-LensEffectsIssue($hw, $s) {
    $engine = Select-PlayEngine $hw $s
    if ($s.Engine -eq 'RX 6000 build' -and $s.GraphicsDriver -ne 'RADV (Experimental)') { return 'lens.newest' }
    if (!(Test-FlareEngine $engine 'JAXE_STARBURST')) {
        if ($engine -ne $ExeMain) { return 'lens.newest' }
        return 'lens.update'
    }
}

# Launch and precompile must agree, including explicit opt-outs from Focused.
# Keep the independent F10 multiplier and last custom values when switching presets.
function Set-LensEffects($hw, $s, $envMap) {
    if ($s.Contains('_Bench')) { return }
    $envMap.JAXE_FOCUSED_FLARES = if ($s.LensEffects -eq 'Focused') { '1' } else { '0' }
    if ($s.LensEffects -notin 'Soft','Custom') { return }
    if (Get-LensEffectsIssue $hw $s) { return }
    if ($s.LensEffects -eq 'Soft') {
        $envMap.JAXE_STARBURST = '65'
        $envMap.JAXE_LENS_GHOSTS = '50'
        $envMap.JAXE_SOFT_BLOOM = '1'
        return
    }
    foreach ($pair in @(@('StarburstStrength','JAXE_STARBURST'), @('GhostStrength','JAXE_LENS_GHOSTS'))) {
        $value = [string]$s[$pair[0]]
        if ($value -match '^([0-9]|[1-9][0-9])%$' -and [int]$Matches[1] % 5 -eq 0) {
            $envMap[$pair[1]] = $Matches[1]
        }
    }
    if ($s.LensBloom -eq 'Soft') { $envMap.JAXE_SOFT_BLOOM = '1' }
    if ($s.LensPrecision -in 'Glare','Both') { $envMap.JAXE_GLARE_PRECISION = '1' }
    if ($s.LensPrecision -in 'Bloom','Both') { $envMap.JAXE_BLOOM_PRECISION = '1' }
    if ($s.LensExposure -in 'Stabilize transitions','Both') { $envMap.JAXE_EXPOSURE_WAIT = '1' }
    if ($s.LensExposure -in 'Upscaler auto exposure','Both') { $envMap.JAXE_UPSCALER_AUTO_EXPOSURE = '1' }
}

# Intel ARK desktop and mobile layouts through Core Ultra Series 3.
# Group only SKUs that can use a profile. Preserve all suffixes (12600,
# 12600K and 12600KF are distinct). Counts are a sanity check on Windows,
# never a substitute for what is enabled. Build the lookup once per launcher.
function Get-IntelModel([string]$name) {
    $label = ($name -replace '\((R|TM)\)', '' -replace '\s+', ' ').Trim()
    if ($label -notmatch '\bIntel (?:Core )?((?:i[3579][ -][A-Z0-9]+|(?:Ultra )?X?[3579] (?:Processor )?\d{3}[A-Z]*(?: Plus)?|Arc G3(?: Extreme)?))\b') { return }
    $model = $Matches[1] -replace '^(i[3579]) ', '$1-' -replace 'Processor | ', ''
    if (!$script:IntelLayouts) {
        $map = @{}
        # Fast cores, efficient cores, low-power cores, maximum threads.
        foreach ($row in @(
            '1 0 4 5 3304'
            '1 4 0 5 i3-L13G4 i5-L16G7'
            '1 4 0 6 i3-1305U'
            '2 0 4 6 5315 5320 5330 7350 7360 Ultra5322 Ultra5332'
            '2 4 0 8 3100U i3-1210U i3-1215U i3-1315U'
            '2 8 0 12 5120U 5220U 7150U 7250U i3-1220P i5-1230U i5-1235U i5-1240U i5-1245U i5-1334U i5-1335U i5-1345U'
            '2 8 0 12 i7-1250U i7-1255U i7-1260U i7-1265U i7-1355U i7-1365U'
            '2 8 2 14 Ultra5125U Ultra5134U Ultra5135U Ultra5225U Ultra5235U Ultra7155U Ultra7164U Ultra7165U Ultra7255U'
            '2 8 2 14 Ultra7265U'
            '2 8 4 14 ArcG3 ArcG3Extreme'
            '4 0 0 8 i3-10100 i3-10100F i3-10100T i3-10105 i3-10105F i3-10105T i3-10300 i3-10300T i3-10305 i3-10305T'
            '4 0 0 8 i3-10320 i3-10325 i3-1120G4 i3-1125G4 i3-12100 i3-12100F i3-12100T i3-12300 i3-12300T i3-13100'
            '4 0 0 8 i3-13100F i3-13100T i3-14100 i3-14100F i3-14100T i5-10200H i5-10210U i5-10210Y i5-10300H i5-1030G4'
            '4 0 0 8 i5-1030G7 i5-10310U i5-10310Y i5-1035G1 i5-1035G4 i5-1035G7 i5-1038NG7 i5-10400H i5-11300H'
            '4 0 0 8 i5-1130G7 i5-11320H i5-1135G7 i5-1140G7 i5-1145G7 i5-1155G7 i5-8250U i5-8257U i5-8259U i5-8260U'
            '4 0 0 8 i5-8265U i5-8269U i5-8279U i5-8300H i5-8305G i5-8350U i5-8365U i5-8400H i5-9300H i5-9300HF'
            '4 0 0 8 i5-9400H i7-10510U i7-10510Y i7-1060G7 i7-10610U i7-1065G7 i7-1068NG7 i7-11370H i7-11375H'
            '4 0 0 8 i7-11390H i7-1160G7 i7-1165G7 i7-1180G7 i7-1185G7 i7-1195G7 i7-6700 i7-6700HQ i7-6700K i7-6700T'
            '4 0 0 8 i7-6770HQ i7-6785R i7-6820HK i7-6820HQ i7-6870HQ i7-6920HQ i7-6970HQ i7-7700 i7-7700HQ i7-7700K'
            '4 0 0 8 i7-7700T i7-7740X i7-7820HK i7-7820HQ i7-7920HQ i7-8550U i7-8557U i7-8559U i7-8565U i7-8569U'
            '4 0 0 8 i7-8650U i7-8665U i7-8705G i7-8706G i7-8709G i7-8809G'
            '4 0 4 8 Ultra5226V Ultra5228V Ultra5236V Ultra5238V Ultra5325 Ultra5335 Ultra7256V Ultra7258V Ultra7266V'
            '4 0 4 8 Ultra7268V Ultra7355 Ultra7365 Ultra9288V'
            '4 4 0 12 5210H i5-12450H i5-12450HX i5-13420H'
            '4 4 4 12 Ultra5336H Ultra5338H'
            '4 8 0 16 5220H i5-1240P i5-12500H i5-1250P i5-12600H i5-12600HX i5-1340P i5-13500H i5-13505H i5-1350P'
            '4 8 0 16 i5-13600H i7-1260P i7-1270P i7-1360P'
            '4 8 2 14 Ultra5225H Ultra5235H'
            '4 8 2 18 Ultra5125H Ultra5135H'
            '4 8 4 16 Ultra7356H Ultra7366H Ultra9386H UltraX7358H UltraX7358HR UltraX7368H UltraX9378H UltraX9388H'
            '6 0 0 12 i5-10400 i5-10400F i5-10400T i5-10500 i5-10500H i5-10500T i5-10505 i5-10600 i5-10600K i5-10600KF'
            '6 0 0 12 i5-10600T i5-11260H i5-11400 i5-11400F i5-11400H i5-11400T i5-11500 i5-11500H i5-11500T i5-11600'
            '6 0 0 12 i5-11600K i5-11600KF i5-11600T i5-12400 i5-12400F i5-12400T i5-12500 i5-12500T i5-12600 i5-12600T'
            '6 0 0 12 i7-10710U i7-10750H i7-10810U i7-10850H i7-11600H i7-7800X i7-8086K i7-8700 i7-8700B i7-8700K'
            '6 0 0 12 i7-8700T i7-8750H i7-8850H i7-9750H i7-9750HF i7-9850H i9-8950HK'
            '6 4 0 10 Ultra5225 Ultra5225F Ultra5225T'
            '6 4 0 16 7240H i5-12600K i5-12600KF i5-13400 i5-13400F i5-13400T i5-13450HX i5-14400 i5-14400F i5-14400T'
            '6 4 0 16 i5-14450HX i7-12650H i7-13620H'
            '6 8 0 14 Ultra5235 Ultra5235A Ultra5235HX Ultra5235T Ultra5235TA Ultra5245 Ultra5245HX Ultra5245K'
            '6 8 0 14 Ultra5245KF Ultra5245T'
            '6 8 0 20 7250H 9270H i5-13500 i5-13500HX i5-13500T i5-13600 i5-13600HX i5-13600K i5-13600KF i5-13600T'
            '6 8 0 20 i5-14500 i5-14500HX i5-14500T i5-14600 i5-14600K i5-14600KF i5-14600T i7-12650HX i7-12700H'
            '6 8 0 20 i7-12800H i7-1280P i7-13650HX i7-13700H i7-13705H i7-1370P i7-13800H i9-12900H i9-12900HK'
            '6 8 0 20 i9-13900H i9-13900HK i9-13905H'
            '6 8 2 16 Ultra7255H Ultra7265H Ultra9285H'
            '6 8 2 22 Ultra7155H Ultra7165H Ultra9185H'
            '6 12 0 18 Ultra5250KFPlus Ultra5250KPlus Ultra7251HX'
            '8 0 0 16 i7-10700 i7-10700F i7-10700K i7-10700KF i7-10700T i7-10870H i7-10875H i7-11700 i7-11700F i7-11700K'
            '8 0 0 16 i7-11700KF i7-11700T i7-11800H i7-11850H i7-7820X i7-9800X i9-10885H i9-10980HK i9-11900 i9-11900F'
            '8 0 0 16 i9-11900H i9-11900K i9-11900KF i9-11900T i9-11950H i9-11980HK i9-9880H i9-9900 i9-9900K i9-9900KF'
            '8 0 0 16 i9-9900KS i9-9900T i9-9980HK'
            '8 4 0 20 i7-12700 i7-12700F i7-12700K i7-12700KF i7-12700T'
            '8 8 0 24 i7-12800HX i7-12850HX i7-13700 i7-13700F i7-13700HX i7-13700K i7-13700KF i7-13700T i7-14650HX'
            '8 8 0 24 i9-12900 i9-12900F i9-12900HX i9-12900K i9-12900KF i9-12900KS i9-12900T i9-12950HX'
            '8 12 0 20 Ultra7255HX Ultra7260K Ultra7265 Ultra7265F Ultra7265HX Ultra7265K Ultra7265KF Ultra7265T'
            '8 12 0 20 Ultra7270HXPlus'
            '8 12 0 28 i7-13850HX i7-14700 i7-14700F i7-14700HX i7-14700K i7-14700KF i7-14700T'
            '8 16 0 24 Ultra7270KPlus Ultra9275HX Ultra9285 Ultra9285HX Ultra9285K Ultra9285T Ultra9290HXPlus'
            '8 16 0 32 i9-13900 i9-13900F i9-13900HX i9-13900K i9-13900KF i9-13900KS i9-13900T i9-13950HX i9-13980HX'
            '8 16 0 32 i9-14900 i9-14900F i9-14900HX i9-14900K i9-14900KF i9-14900KS i9-14900T'
        )) {
            $fast, $efficient, $lp, $threads, $names = $row -split ' ', 5
            foreach ($sku in ($names -split ' ')) {
                $map[$sku] = @{ Model=$sku; Fast=[int]$fast; Efficient=[int]$efficient; LP=[int]$lp; Threads=[int]$threads }
            }
        }
        $script:IntelLayouts = $map
    }
    $script:IntelLayouts[$model]
}

# The vendor, product family and usable topology must agree. GPU selection only
# affects the existing Radeon driver ceiling. No profile writes an affinity mask.
function Get-CpuWorkerPlan($hw) {
    $c = $hw.CpuLayout
    $t = [int]$hw.Threads
    if (!$c -or $c.Threads -ne $t -or $c.Cores -lt 1 -or $c.Cores -gt $t -or $t -gt 2 * $c.Cores -or
        $t -gt 64 -or $c.Fast -lt 1 -or $c.Fast -gt $c.Cores -or $c.FastThreads -notin @($c.Fast, (2 * $c.Fast)) -or
        $c.Classes -notin 1,2,3 -or (($c.Classes -eq 1) -ne ($c.Fast -eq $c.Cores))) { return }
    if ($c.Classes -eq 1 -and ($c.FastThreads -ne $t -or $c.Middle -ne 0)) { return }
    if ($c.Classes -gt 1) {
        $other = $c.Cores - $c.Fast
        if ($c.Middle -lt 1 -or $c.Middle -gt $other -or (($c.Classes -eq 2) -ne ($c.Middle -eq $other)) -or
            ($t - $c.FastThreads) -lt $other -or ($t - $c.FastThreads) -gt 2 * $other) { return }
    }
    $flags = @{}
    if ($hw.CpuVendor -eq 'AuthenticAMD' -and $hw.Cpu -match '\bRyzen\b' -and $hw.Cpu -notmatch '\b(Threadripper|Intel)\b') {
        # The Ryzen preset was sized for two threads per physical core.
        # With SMT off, keep Auto even if the logical count fits a smaller chip.
        if ($c.Cores -notin 4,6,8 -or $t -ne 2 * $c.Cores) { return }
        if ($hw.Cpu -match '\b(\d+)-Core\b' -and [int]$Matches[1] -ne $c.Cores) { return }
        $profile = 'Ryzen'
        $flags.JAXE_SUBRENDER_WORKERS = 5
        $flags.JAXE_PRELOAD_THREADS = [int][Math]::Floor($t / 3)
        $flags.JAXE_APU_WORKERS = [int][Math]::Floor($t / 4)
        # Measured on this model: its job threads no longer hold up command recording.
        if ($hw.Cpu -match '\b9800X3D\b') { $flags.JAXE_TITLE_PRIO_CLAMP = 'normal' }
    } elseif ($hw.CpuVendor -eq 'GenuineIntel' -and $hw.Cpu -notmatch '\b(Ryzen|Xeon|Pentium|Celeron|Atom)\b') {
        $sku = Get-IntelModel $hw.Cpu
        if (!$sku -or $c.Fast -ne $sku.Fast -or $c.Cores -ne ($sku.Fast + $sku.Efficient + $sku.LP) -or
            $t -notin @($c.Cores, $sku.Threads)) { return }
        if ($c.Classes -eq 3 -and ($sku.Efficient -ne $c.Middle -or !$sku.LP)) { return }
        # Never increase Auto or bypass the Radeon Auto cap by supplying a number.
        $auto = if ($t -le 12) { [Math]::Max(2, [int][Math]::Floor($t / 2)) }
                else { [Math]::Min(24, [int][Math]::Floor(3 * $t / 4)) }
        if ($hw.IsAMD) { $auto = [Math]::Min(8, $auto) }
        if ($c.Classes -eq 1) {
            if ($t -ne 2 * $c.Cores) { return }
            $profile = 'Intel Core'
            $compile = [Math]::Max(2, [int]$c.Cores - 2)
            # Offload Opus only on small uniform CPUs. Larger chips and hybrids
            # retain the engine's audio and recording choices.
            if ($c.Cores -le 6) { $flags.JAXE_APU_WORKERS = 1 }
        } else {
            if ($t -ne $c.FastThreads + $other) { return }
            $profile = 'Intel hybrid'
            # Budget one compiler per fast core plus one per pair of cores in
            # the next class. Do not count SMT siblings or a third (LP) class.
            # Windows can merge E and LP into one class. When both exist
            # count only ordinary E-cores even if the OS combines them.
            $next = if ($sku.Efficient) { $sku.Efficient } else { $c.Middle }
            $compile = [Math]::Max(2, [int]$c.Fast + [int][Math]::Floor($next / 2))
            if ($t -gt 16) {
                $storage = [Math]::Min(8, [int][Math]::Floor($t / 4))
                if ($hw.RamGB -gt 0 -and $hw.RamGB -le 16) { $storage = [Math]::Min(4, $storage) }
                elseif ($hw.RamGB -gt 0 -and $hw.RamGB -le 24) { $storage = [Math]::Min(6, $storage) }
                if ($storage -lt 8) { $flags.JAXE_DSTORAGE_WORKERS = $storage }
            }
        }
        # These changes have measurements for individual models. They do
        # not transfer to suffix variants or to layouts with HT turned off.
        if ($t -eq $sku.Threads) {
            switch ($sku.Model) {
                'i5-12400F'  { $flags.JAXE_HELPER_PRIORITY = 'above' }
                'i5-12600K'  { $flags.JAXE_SUBMIT_AHEAD_PRIORITY = 'above' }
                'i5-13500H'  { $flags.JAXE_TITLE_PRIO_CLAMP = 'normal' }
                'i5-13600KF' { $flags.JAXE_SUBRENDER_ORDER = '1' }
            }
        }
        if ($compile -lt $auto) { $flags.JAXE_PRELOAD_THREADS = $compile }
    } else { return }
    if (!$flags.Count) { return }
    $id = @('cpu-v4', $profile, $hw.CpuVendor, $hw.IsAMD, $c.Cores, $c.Fast, $c.FastThreads, $c.Classes, $c.Middle) -join '|'
    @{ Profile = $profile; Id = $id; Flags = $flags }
}

# Try balancing immediately. Two ordinary benchmark runs can override the
# hardware default. Never start another game or use unrelated play sessions.
function Get-CpuBalance($hw, $s, $plan) {
    $key = @($plan.Id, $Version, $hw.Cpu, $hw.Threads, $hw.RamGB, $hw.Gpu, $hw.DriverVersion, $s.WaveWidth) -join '|'
    $path = Join-Path $Root 'logs\cpu-balance.json'
    $saved = $null
    if ([IO.File]::Exists($path)) {
        try { $saved = Get-Content -LiteralPath $path -Raw -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop }
        catch { $saved = $null }
    }
    if ($saved.Key -ne $key) { $saved = $null }
    if ($saved.Enabled -is [bool]) { return @{ Enabled = $saved.Enabled } }
    # Only compare the standard route. Ignore custom measurements and overrides.
    if ($s._Bench -eq '1' -and !$s.Extra -and $s.CompileThreads -eq 'Auto' -and
        !(Test-Path -LiteralPath (Join-Path $Root 'bench\card-times'))) {
        $trial = @{ Key = $key }
        # Older camera or lens settings used a different view. Keep completed decisions.
        if ($saved.Camera -eq 'detached-v2' -and $saved.Fps -is [ValueType] -and $saved.Low -is [ValueType] -and $saved.Fps -gt 0 -and $saved.Low -gt 0) {
            $trial.Fps = $saved.Fps
            $trial.Low = $saved.Low
        }
        return @{ Enabled = !$trial.Fps; Trial = $trial }
    }
    return @{ Enabled = $true }
}

function Set-ReflectionSettings($game, $s, $low) {
    # Ultra traces car paint at full size at GI High (larp PR #46, GPL-3.0-or-later).
    # Keep explicit GI picks on disk. The engine uses High for the full-size session.
    $full = $game['reflection_quality'] -eq 'ultra'
    $game['full_size_reflections'] = if ($full) { 'on' } else { 'off' }
    if ($low -and $s.D_global_illumination_quality -eq 'Profile') {
        $game['global_illumination_quality'] = if ($full) { 'high' } else { $LowGame.global_illumination_quality }
    }
}

function Set-LearnedFsrScale($e, $s, $hw, $res, $uq, $rate, $oldEngine, $Root) {
    $adaptive = if ($e.Contains('JAXE_ADAPTIVE_FSR')) { $e.JAXE_ADAPTIVE_FSR } else { $env:JAXE_ADAPTIVE_FSR }
    if (($null -eq $adaptive -or "$adaptive".Trim() -in '1','true','on','yes') -and !$s.Contains('_Bench') -and !$oldEngine -and
        $e.JAXE_UPSCALER -eq 'fsr' -and $e.JAXE_DRIVE_BENCH -ne '1' -and
        !$e.Contains('JAXE_UPSCALER_SCALE') -and !$env:JAXE_UPSCALER_SCALE) {
        # A capped game cannot reach a higher target by reducing render size.
        $cap = if ($e.Contains('JAXE_FRAME_RATE')) { $e.JAXE_FRAME_RATE }
            elseif ($env:JAXE_FRAME_RATE) { $env:JAXE_FRAME_RATE }
            elseif ($rate -eq '30 game, 60 shown') { '30' } else { $rate }
        $target = if ($e.Contains('JAXE_FSR_TARGET_FPS')) { $e.JAXE_FSR_TARGET_FPS } else { $env:JAXE_FSR_TARGET_FPS }
        if ($null -eq $target -and "$cap" -match '^[0-9]{2}$' -and [int]$cap -ge 24 -and [int]$cap -lt 60) {
            $target = $e.JAXE_FSR_TARGET_FPS = "$cap"
        }
        $selection = if ($s.GenericProfile -eq 'On') { 'Generic' } else { $s.Profile }
        $profile = @($hw.Gpu,$hw.DriverVersion,$selection,$s.Console,$res,$uq,$rate,$s.FsrVersion,$target) -join '|'
        $e.JAXE_FSR_LEARN_PROFILE = $profile
        $advice = Join-Path $Root 'fsr-recommendation.txt'
        if ([IO.File]::Exists($advice)) {
            try {
                $lines = [IO.File]::ReadAllLines($advice)
                if ($lines.Count -eq 2 -and $lines[1] -ceq $profile -and
                    $lines[0] -match '^Recommended FSR scale (0[.][0-9]{2}|1[.]00) \(current (0[.][0-9]{2}|1[.]00), target [0-9.]+ FPS\)$') {
                    $next = [double]::Parse($Matches[1], [cultureinfo]::InvariantCulture)
                    $base = [double]::Parse($Matches[2], [cultureinfo]::InvariantCulture)
                    if ($next -ge 0.33 -and [math]::Abs($next - $base) -le 0.051) {
                        $e.JAXE_UPSCALER_SCALE = $next.ToString('0.00',[cultureinfo]::InvariantCulture)
                    }
                }
            } catch { Write-Verbose "Ignoring unreadable FSR advice" }
        }
    }
}

# Resolve the current hardware at launch, without saving a machine-specific
# selection. The engine rechecks topology, adapter and memory at point of use.
function Get-HardwareSupport($card, $settings, $flags) {
    $auto = $settings.SupportPack -eq 'Auto'
    if (!$auto -and $settings.SupportPack -ne 'Custom') { return }
    $threads = [int]$card.Threads
    $fast = [int]$card.CpuLayout.Fast
    $known = $threads -ge 2 -and $threads -le 12 -and $fast -ge 2 -and $fast -le 6 -and
        $fast -le $threads -and $card.CpuLayout.Threads -eq $threads
    $count = [Math]::Max(2, [int][Math]::Floor($threads / 4))
    # Auto already protects late reads. Never replace a different count,
    # an explicit priority or the launcher's automatic count marker.
    if (($auto -or $settings.PackStorage -eq 'On') -and $known -and
        "$($flags.JAXE_DSTORAGE_WORKERS)".Trim() -ceq "$count" -and
        !$flags.Contains('JAXE_DSTORAGE_AUTO_WORKERS') -and
        (!$flags.Contains('JAXE_DSTORAGE_PRIORITY') -or "$($flags.JAXE_DSTORAGE_PRIORITY)".Trim() -ceq 'auto') -and
        ($flags.JAXE_STREAM_GUARD -notin '0','off','false' -or $flags.JAXE_STREAM_COOPERATE -notin '0','off','false')) {
        'storage'
    }
    if (($auto -or $settings.PackTextures -eq 'On') -and $card.Gpu -and !$card.ClassicVramGB -and
        $card.VramGB -in 6,7,8 -and $flags.JAXE_MEMORY_AUTO -notin '0','off','false' -and
        $flags.JAXE_COMPACT_HEAPS -notin '0','off','false' -and !$flags.Contains('JAXE_TEX_BLOCK_MB') -and
        !$flags.Contains('JAXE_TEST_VRAM_GB')) {
        'textures'
    }
    if (($auto -or $settings.PackRam -eq 'On') -and $card.RamGB -gt 0 -and $card.RamGB -le 16 -and
        !$flags.Contains('JAXE_MIP_READ_POOL')) { 'ram' }
    if ($known -and $threads -le 8 -and $fast -le 4) {
        if (($auto -or $settings.PackApu -eq 'On') -and !$flags.Contains('JAXE_APU_WORKERS') -and $null -eq $env:APU_WORKERS) { 'apu' }
        if (($auto -or $settings.PackDsp -eq 'On') -and !$flags.Contains('JAXE_DSP_WORKERS') -and
            !$flags.Contains('JAXE_DSP_THREAD') -and $null -eq $env:DSP_THREAD) { 'dsp' }
    }
}

# $Menus says which mod menus Play has put in place. Without it (previews) the selected ones are expected to work.
function Get-Launch($hw, $s, [switch]$ForGame, $Menus) {
    $s = Resolve-AmdNrQuick $s $hw
    # Ray reconstruction is hidden (no title call to replace): a value saved while it showed is not applied.
    if ($s.AmdNrOtterRR -ne 'Off' -or $s.AmdNrRayRegen -ne 'Off') { $c = [ordered]@{}; foreach ($k in @($s.Keys)) { $c[$k] = $s[$k] }; $c.AmdNrOtterRR = 'Off'; $c.AmdNrRayRegen = 'Off'; $s = $c }
    $prof = Get-Profile $hw $s
    $oldEngine = Test-OldEngine $hw $s
    $pro = $s.Console -eq 'PS5 Pro' -and !$oldEngine
    $low = $prof -eq 'Low end'
    $ultra = $prof -eq 'Ultra'
    $e = [ordered]@{}; $opti = $null; $amdnr = $null
    # Clear previous launcher defaults so the title's named Pro preset owns detail.
    # Explicit Detail choices still win, and display and GPU policy stay independent.
    $detail = if ($low) { $LowGame } else { $HighGame }
    $game = @{}
    foreach ($k in $GameKeys) {
        # Keep the lighter tier's texture and hair budgets on small cards.
        $game[$k] = if ($pro -and $k -notin 'texture_detail','texture_streaming_quality','hair_gpu_memory_budget') { 'default' }
            elseif ($ultra -and $UltraGame[$k]) { $UltraGame[$k] }
            elseif ($detail[$k]) { $detail[$k] } else { 'default' }
    }
    # The Detail page's picks over the profile's (each written to the game's settings file).
    # The title's own motion blur (its Series X value) and FSR's own sharpening at 0.4: the
    # picture of the reference build, which measured 5-7% more detail at 0.4 and no frames lost.
    # 2026-12-16: victory-bogdy V2.4's picks: motion blur off, FSR sharpening 1.0 (Ultra keeps 0.4).
    # Optional layers stay saved independently. The engine gates both on full_size_reflections and GI High.
    $game['full_size_glass'] = 'off'
    $game['full_size_water'] = 'off'
    $game['screen_lighting'] = 'off'
    $game['lens_flare_intensity'] = '1.0'
    if (!$pro) { $game['motion_blur'] = 'off' }
    $game['upscaler_sharpening'] = if ($ultra) { '0.4' } else { '1' }
    # RX 6000 / RX 7000: sun shadows one step down (medium): players' fix for flickering shadows on these cards,
    # and less GPU time. The Detail page still sets them.
    if (!$pro -and $hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA3.5') { $game['directional_shadow_quality'] = 'medium' }
    foreach ($k in @($s.Keys)) { if ($k -like 'D_*' -and $s[$k] -and $s[$k] -ne 'Profile') { $game[$k.Substring(2)] = (Remove-Star $s[$k]) } }
    Set-ReflectionSettings $game $s ($low -and !$pro)
    # Draw distance / crowd / traffic (Detail page, as vodka-amd offers them; 100% = unchanged). Draw distance scales the
    # world detail distance picked above (the title's own 1 where none is); crowd and traffic thin the title's ambient
    # pedestrians and vehicles live (engine hooks, ported from larp-amd). Lower = more fps in busy streets.
    $pctOf = { param($v) if ("$v" -match '^(\d+)\s*%?$') { [int]$Matches[1] } else { 100 } }
    $dd = & $pctOf $s.DrawDistance
    if ($dd -ne 100) {
        $base = 1.0; if ("$($game['lod_scale'])" -match '^[\d.]+$') { $base = [double]$game['lod_scale'] }
        # The title takes only these values (settings.rs): the nearest one at or under the scaled distance.
        $want = $base * $dd / 100; $snap = @(4, 2, 1.5, 1, 0.75, 0.5, 0.25) | Where-Object { $_ -le $want + 0.001 } | Select-Object -First 1
        if ($null -eq $snap) { $snap = 0.25 }
        $game['lod_scale'] = ([double]$snap).ToString([Globalization.CultureInfo]::InvariantCulture)
    }
    $cd = & $pctOf $s.CrowdDensity; if ($cd -ne 100) { $e.JAXE_CROWD_DENSITY = $cd }
    $td = & $pctOf $s.TrafficDensity; if ($td -ne 100) { $e.JAXE_TRAFFIC_DENSITY = $td }
    switch ($s.FastSimulation) {
        'Off'                { $e.JAXE_FAST_SIM = '0' }
        'Work batches'       { $e.JAXE_FAST_SIM = 'jobs' }
        'Background updates' { $e.JAXE_FAST_SIM = 'background' }
        'Combined'           { $e.JAXE_FAST_SIM = '1' }
    }
    $pick = { param($v, $hi, $lo) if ($v -eq 'Profile') { if ($low) { $lo } else { $hi } } else { $v } }
    # Keep Classic's detail settings. For GPU defaults use the probed adapter
    # when available, then recheck the selected device in the engine.
    $rxAdapter = $hw
    if ($script:updatedHardware -and [object]::ReferenceEquals($hw, $script:classicHardware)) {
        $rxAdapter = $script:updatedHardware
    }
    # Parse overrides before choosing the display so an opt-out applies to both.
    $extra = @{}
    foreach ($kv in ($s.Extra -split ';')) { if ($kv.Trim() -match '^(JAXE_\w+|APU_WORKERS|DSP_THREAD)=(.*)$') { $k = $Matches[1].ToUpperInvariant(); $v = $Matches[2].Trim(); if (-not $k.StartsWith('JAXE_')) { $k = 'JAXE_' + $k }; $extra[$k] = $v } }
    $polaris = $rxAdapter.Gen -eq 'Polaris' -and $rxAdapter.IsAMD -and !$oldEngine
    $rdna1 = $rxAdapter.IsAMD -and $rxAdapter.Gen -eq 'RDNA1' -and !$oldEngine
    $rdna1Switch = if ($extra.Contains('JAXE_RDNA1_AUTO')) { $extra.JAXE_RDNA1_AUTO } else { ([string]$env:JAXE_RDNA1_AUTO).Trim() }
    # The fixed benchmark preset supplies its own detail and display settings.
    $autoSeries = $s.GenericProfile -ne 'On' -and !($s.Contains('_Bench') -and $s.Profile -eq 'High end')
    $gpuProfile = Get-SeriesProfile $rxAdapter $s
    $rx5000Auto = $rdna1 -and $autoSeries -and $rdna1Switch -notin '0','off','false'
    $polarisAuto = $polaris -and $autoSeries -and $extra.JAXE_POLARIS_AUTO -cnotin '0','off'
    # Only the display defaults use the probed model. The selected D3D12
    # device decides whether mesh, lighting and transfer fallbacks are safe.
    $legacyMode = if ($extra.Contains('JAXE_LEGACY_GPU')) { $extra.JAXE_LEGACY_GPU }
        elseif ($env:JAXE_LEGACY_GPU) { $env:JAXE_LEGACY_GPU.Trim() }
        else { $s.LegacyGpu }
    $legacyOff = $legacyMode -in '0','off','false'
    $legacyTrial = !$oldEngine -and $legacyMode -eq 'experimental'
    if ($oldEngine) { $extra.Remove('JAXE_LEGACY_GPU') }
    elseif ($legacyOff) { $e.JAXE_LEGACY_GPU = 'off' }
    elseif ($legacyTrial) { $e.JAXE_LEGACY_GPU = 'experimental' }
    $legacyDisplay = !$oldEngine -and $autoSeries -and !$legacyOff -and (
        (!$rxAdapter.IsAMD -and $rxAdapter.Gpu -match '\bGTX\s*10[5-8]0(?:Ti|M)?\b') -or
        ($rxAdapter.IsAMD -and $gpuProfile -eq 'Vega'))
    # Only use the selected adapter's reported capacity. A Classic Windows
    # fallback can show 4 GB on a much larger card.
    $nv4 = !$oldEngine -and !$pro -and $autoSeries -and !$legacyOff -and
        !$rxAdapter.IsAMD -and !$rxAdapter.ClassicVramGB -and $rxAdapter.VramGB -eq 4 -and
        $rxAdapter.Gpu -match '\b(?:GTX\s*(?:1050|1630|1650)|RTX\s*3050)(?:Ti|SUPER|M)?\b'
    if ($nv4) {
        if (!$env:JAXE_COMPACT_HEAPS) { $e.JAXE_COMPACT_HEAPS = '1' }
        if ($s.D_texture_detail -eq 'Profile') { $game.texture_detail = '2 levels down' }
        if ($s.D_volumetrics_quality -eq 'Profile') { $game.volumetrics_quality = 'low' }
        if ($s.D_directional_shadow_quality -eq 'Profile') { $game.directional_shadow_quality = 'low' }
    }
    # Keep the 4 GB test build's smaller scene opt-in. The renderer also checks DXGI.
    $tiny = $nv4 -and $legacyTrial -and !$ultra -and $extra.JAXE_NVIDIA_4GB -notin '0','off','false' -and
        ($extra.Contains('JAXE_NVIDIA_4GB') -or $env:JAXE_NVIDIA_4GB -notin '0','off','false')
    if ($tiny) {
        $tinyGame = @{
            local_shadow_quality='low'; grass_lod='0.25'; small_cull_threshold='4'
            reflection_quality='low'; particle_quality='low'; rt_directional_shadows='low'; rt_dynamic_shadows='off'
        }
        if ($dd -eq 100) { $tinyGame.lod_scale = '0.5' }
        foreach ($k in $tinyGame.Keys) {
            if (!$s["D_$k"] -or $s["D_$k"] -eq 'Profile') { $game[$k] = $tinyGame[$k] }
        }
        $e.JAXE_NVIDIA_4GB = '1'
        if ($game.screen_lighting -in 'low','medium','high') { $e.JAXE_AMBIENT = '0' }
        # Extra wins below. Preserve process overrides, including an explicit RT-on session.
        $trialDefaults = @{
            JAXE_RT='off'; JAXE_AMBIENT='1'; JAXE_REFLEX_SLEEP='0'; JAXE_SOLID_CABLES='1'
            JAXE_D3D12_BACKGROUND='0'; JAXE_D3D_BG_IDLE='1'; JAXE_DLSS_PRESET='K'
            JAXE_SHADOW_DISTANCE='low'
        }
        foreach ($k in $trialDefaults.Keys) {
            if (!$e.Contains($k) -and ![Environment]::GetEnvironmentVariable($k)) { $e[$k] = $trialDefaults[$k] }
        }
    }
    $lighterDisplay = $polarisAuto -or $rx5000Auto -or $legacyDisplay -or $nv4
    $console = if ($s.Console -eq 'Profile') { if ($lighterDisplay) { 'Series S' } else { 'Series X' } }
        else { Remove-Star $s.Console }
    if ($oldEngine -and $console -eq 'PS5 Pro') { $console = 'Series X' }
    if ($console -eq 'Ultra PC') { $console = 'Series X' }   # Ultra PC runs the game's native Series X mode
    $rate = if ($tiny -and $s.FrameRate -eq 'Profile') { '30' } else { $s.FrameRate }
    $res = $s.Resolution
    $uq = $s.UpscaleQuality
    if ($res -in 'Profile','Monitor' -or $uq -eq 'Profile' -or $rate -eq 'Profile') {
        $display = if ($lighterDisplay) { Get-ProfileDisplay $rxAdapter $s -PolarisAuto }
            else { Get-ProfileDisplay $hw $s }
        if ($rate -eq 'Profile') { $rate = $display.Cap }
        if ($res -eq 'Profile') { $res = $display.Resolution }
        elseif ($res -eq 'Monitor') { $res = $display.Monitor }
        if ($uq -eq 'Profile') { $uq = $display.Quality }
    }
    $up = & $pick $s.Upscaler 'FSR' 'FSR'
    # Leave the engine's DLSS -> FSR fallback intact if NGX cannot initialize.
    if ($tiny -and $s.Upscaler -eq 'Profile' -and $rxAdapter.Gpu -match '\bRTX' -and
        $s.FrameGen -eq 'Off' -and !$env:JAXE_UPSCALER -and !$extra.Contains('JAXE_UPSCALER') -and
        [IO.File]::Exists("$Bin\dlss\nvngx_dlss.dll")) { $up = 'DLSS' }
    $lite = $up -eq 'FSR 4.1.2 Lite (Experimental)'
    $ditto = $up -eq 'DittoSR (Experimental)'
    $noExcuse = $up -eq 'NoExcuse-SR'
    $nativeExact = $up -in 'FSR 4 INT8 Exact (RX 6000/7000)','FSR 4 FP8 Exact (RX 9000)'
    # Keep the saved version for when the player switches back.
    $fsrVersion = if ($lite -or $noExcuse -or $nativeExact) { '4.1 (FSR 4)' } else { $s.FsrVersion }
    if ($lite -or $ditto -or $noExcuse -or $nativeExact) { $up = 'FSR' }
    # 30 game, 60 shown: the game runs at its own 30 (its clock steps in 1/30 s, so above 30 everything runs fast),
    # FSR frame generation shows 60. Needs an upscaler of ours; frame generation set here unless one was picked.
    $fg30 = $rate -eq '30 game, 60 shown'
    # The cap goes to the game's settings file (frame_rate), shared with F10's line (live there), not as a switch.
    $game['frame_rate'] = if ($rate -eq 'Uncapped') { '0' } elseif ($fg30) { '30' } else { "$rate" }
    # XeSS frame generation for it (testers: FSR's generated frames came out uneven, looking like 30; XeSS's do not).
    $fgPick = if ($fg30 -and $s.FrameGen -eq 'Off') { 'XeSS 2x' } else { $s.FrameGen }
    $noExcuseFg = $fgPick -eq 'NoExcuse-FG (OptiScaler)'
    if ($noExcuseFg -and (!$hw.IsAMD -or $hw.Gen -notin 'RDNA2','RDNA3','RDNA4' -or
        $oldEngine -or $s.Multiplayer -eq 'On' -or $s.Contains('_Bench') -or $extra.JAXE_DRIVE_BENCH -eq '1' -or
        $extra.JAXE_FSR_PATH -or $extra.Contains('JAXE_FRAME_GENERATION') -or $extra.Contains('JAXE_FRAME_GENERATOR') -or
        $extra.Contains('JAXE_XESS_FG') -or $extra.Contains('JAXE_FSR_FG_SWAPCHAIN'))) { $fgPick = 'Off' }
    # Older Neural selections saved a matching plain Display value. Native picks saved Off on Neural.
    if ($s.AmdNrEnabled -eq 'On' -and -not $s.Contains('_Bench') -and
        $fgPick -match '^XeSS ([34])x$' -and $s.AmdNrFgMode -eq "XeFG $($Matches[1])x") {
        $fgPick = Get-LinkedFrameGen AmdNrFgMode $s.AmdNrFgMode
    }
    $wide = if ($LinkedUw.Contains("$res") -and $res -ne 'Off') { $res } else { $s.Ultrawide }
    $uw = Get-UltrawideSize $wide
    $game['fov_scale'] = if ($s.CameraFov -and $LinkedFov.Contains("$($s.CameraFov)")) { $LinkedFov["$($s.CameraFov)"] } else { 'default' }
    # The output size and the ultrawide size go to the game's settings file (resolution, ultrawide), shared with F10
    # like the upscaler's lines; Auto uses the selected resolution as a height limit. jaxe.exe patches
    # the game for the size itself (jaxe-ultrawide: VI-Ultrawide's patches); its other options: ultrawide\uw-options.ini.
    $game['ultrawide'] = Get-GameUltrawide $wide
    # Off (or Auto on a 16:9 monitor) says so, over the file's line.
    $game['resolution'] = if (!$uw -or $uw -eq 'auto') { Get-GameResolution $res } else { 'default' }
    if ($uw) { $e.JAXE_ULTRAWIDE = $uw; $e.JAXE_ULTRAWIDE_OPTIONS = $UwIni; $res = "$uw ultrawide" }
    else { $e.JAXE_ULTRAWIDE = 'off' }
    $taa = if ($s.Contains('Taa') -and $s.Taa) { [string]$s.Taa } else { 'Default' }
    # Native TAA (no upscaler) and Off run at native 1/1 without FSR/XeSS (unless frame generation needs FSR inputs).
    # Keeping FSR/XeSS on with taa = 0 left the picture black, blurry and pixelated (06.14: upscalers need jittered frames).
    if ($taa -in 'Native TAA (no upscaler)', 'Off' -and $fgPick -eq 'Off') { $up = 'Off' }
    if ($up -in 'FSR', 'XeSS') { $e.JAXE_UPSCALER = $up.ToLower() }
    elseif ($up -ne 'DLSS') { $e.JAXE_UPSCALER = 'off' }  # Game or Off: none of ours
    # The render size (upscaler_mode), the FSR version (fsr_version) and the frame generation line (frame_gen) go to
    # the game's settings file, not as switches: the game's F10 menu changes them live and writes them there, and the
    # launcher takes F10's change at its next start (Sync-FromGame); whichever side changed last wins.
    # Off: no upscaling at all, the game renders at the full output size (its own render scale 1/1; Game keeps its 2/3).
    # (Anything else puts the game's own back: a 1/1 left from an Off pick kept rendering at full size.)
    $game['scaling_mode'] = if ($up -eq 'Off') { '1/1' } else { 'default' }
    $game['taa'] = switch ($taa) {
        'Native TAA (no upscaler)' { '1' }
        'On (TAA 1)'               { '1' }
        'On (TAA 2)'               { '2' }
        'Off'                      { if ($fgPick -eq 'Off') { '0' } else { 'default' } }
        default                    { 'default' }
    }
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
    elseif ($noExcuseFg) {
        # Leave the engine off until Play has verified the provider and configured its swap chain.
        $game['frame_generation'] = 'off'
        if ($fgPick -ne 'Off') {
            $opti = [pscustomobject]@{ Mode = 'noexcuse-fg'; Gen = $hw.Gen; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($fsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
        }
    }
    elseif ($fgPick -match '^XeSS (\d)x \(OptiScaler\)$') {
        # jaxe's own XeSS FG (with XeLL) and OptiScaler's XeFG behind it for the count (Set-OptiScaler).
        $e.JAXE_XESS_FG = $Matches[1]; $e.JAXE_XESS_FG_UNCAPPED = 1
        $opti = [pscustomobject]@{ Mode = 'xefg'; Count = [int]$Matches[1]; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($fsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
    }
    elseif (-not $s.Contains('_Bench') -and $fgPick -match '^XeSS ([56])x \(AMD-NR\)$') {
        # AMD-NR XeFG Multi-Frame Generation up to 6x (3zwr1/AMD-NR---OptiScaler Alpha0.3.5.8.32).
        $e.JAXE_XESS_FG = $Matches[1]; $e.JAXE_XESS_FG_UNCAPPED = 1
        $amdnr = [pscustomobject]@{ FromFg = $true; FgMode = "XeFG $($Matches[1])x"; Count = [int]$Matches[1]; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($fsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
    }
    elseif ($fgPick -match '^ANR (\d)x \(OptiScaler\)$') {
        # Apex ANR FG (V.B20): jaxe drives NGX DLSS-G (dlssfg.rs) at 2x/3x/4x; OptiScaler intercepts _nvngx.dll and
        # routes FrameGeneration to custom\Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll on any GPU.
        $n = [int]$Matches[1]
        $e.JAXE_FRAME_GENERATION = "${n}x"; $e.JAXE_FRAME_GENERATOR = 'dlss'
        $game['frame_generation'] = "${n}x"; $game['frame_generator'] = 'dlss'
        # Reflex stays off: through OptiScaler's fake nvapi its sleep held every frame ~200 ms (5 fps, tested 12-07).
        $e.JAXE_REFLEX = 'off'; $e.JAXE_FG_LABEL = 'ANR'
        $opti = [pscustomobject]@{ Mode = 'anr'; Count = $n; Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($fsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4') }
    }
    elseif ($fgPick -match '^XeSS (\d)x$') { $e.JAXE_XESS_FG = $Matches[1] }
    # AMD-NR Suite (Neural Rendering page): 6x XeFG MFG, Mochi / lmxxf /
    # Daniel NeuralHub, FSR 4 Fast, RTGI, GI and AMD Look. Disabled automatically during benchmarks.
    if (!$noExcuseFg -and $opti.Mode -ne 'anr' -and -not $s.Contains('_Bench') -and ($s.AmdNrEnabled -eq 'On' -or $amdnr)) {
        $nrFg = if ($amdnr -and $amdnr.FgMode) { $amdnr.FgMode } else { [string]$s.AmdNrFgMode }
        # The suite replaces standalone OptiScaler. Pass its XeFG request to the suite before clearing $opti.
        if ($opti -and $opti.Mode -eq 'xefg') { $nrFg = "XeFG $($opti.Count)x" }
        # A plain pick on the Frame generation page (XeSS 2x-4x, FSR 2x) runs jaxe's own generator, never AMD-NR's.
        if ($fgPick -match '^(XeSS [2-4]x|FSR 2x)$') { $nrFg = 'Off' }
        $nrCount = 0
        if ($nrFg -match '^XeFG (\d)x$') {
            $nrCount = [int]$Matches[1]
            $e.JAXE_XESS_FG = "$nrCount"; $e.JAXE_XESS_FG_UNCAPPED = 1
            $e.Remove('JAXE_FRAME_GENERATION'); $e.Remove('JAXE_FRAME_GENERATOR')
            $game['frame_generation'] = 'off'
            $fgPick = "XeSS ${nrCount}x (AMD-NR)"
        } elseif ($nrFg -eq 'FSR-FG 2x') {
            $nrCount = 2
            $e.Remove('JAXE_XESS_FG'); $e.Remove('JAXE_XESS_FG_UNCAPPED')
            $e.JAXE_FRAME_GENERATION = '2x'; $e.JAXE_FRAME_GENERATOR = 'fsr'
            $game['frame_generation'] = '2x'; $game['frame_generator'] = 'fsr'
            if ($hw.Gen -ne 'RDNA4') { $e.JAXE_FSR_FG_VERSION = '3.1' }
            $fgPick = 'FSR 2x'
        }
        # XeFG 5x/6x can load the suite just for frame generation. Ignore a saved runtime while the
        # suite is off. Resolve-AmdNrQuick has already turned it on for an explicit quick setup request.
        $runtime = if ($s.AmdNrEnabled -eq 'On' -and $s.AmdNrRuntime) { [string]$s.AmdNrRuntime } else { 'Off' }
        $nrAnyActive = ($nrCount -gt 0 -or $runtime -ne 'Off' -or $s.AmdNrRayRegen -ne 'Off' -or $s.AmdNrRtgi -ne 'Off' -or $s.AmdNrGi -ne 'Off' -or $s.AmdNrLook -ne 'Off' -or $s.AmdNrFsr4Fast -ne 'Off (Stock)' -or $s.AmdNrOtterRR -eq 'On')
        if ($nrAnyActive -and $e.JAXE_UPSCALER -notin 'fsr', 'xess') {
            $native = ($up -eq 'Off')
            $e.JAXE_UPSCALER = 'fsr'; $up = 'FSR'
            if ($native) { $uq = 'Native' }
        }
        $opti = $null
        $amdnr = [pscustomobject]@{
            Proxy = [string]$s.AmdNrProxy; MenuKey = [string]$s.AmdNrMenuKey; Spoofing = [string]$s.AmdNrSpoofing
            FgMode = $nrFg; Count = $nrCount; DynamicMfg = [string]$s.AmdNrDynamicMfg; MfgTargetFps = [string]$s.AmdNrMfgTargetFps; FgPacing = [string]$s.AmdNrFgPacing
            RayRegen = [string]$s.AmdNrRayRegen; RrPreRdna4 = [string]$s.AmdNrRrPreRdna4; RrPathTraced = [string]$s.AmdNrRrPathTraced; RrSkinSmooth = [string]$s.AmdNrRrSkinSmooth; RrStability = [string]$s.AmdNrRrStability
            Runtime = $runtime; Style = [string]$s.AmdNrStyle; Placement = [string]$s.AmdNrPlacement; Passes = [string]$s.AmdNrPasses
            WorkingScale = [string]$s.AmdNrWorkingScale; FinalImage = [string]$s.AmdNrFinalImage; Intensity = [string]$s.AmdNrIntensity; Temporal = [string]$s.AmdNrTemporal
            SkinProtect = [string]$s.AmdNrSkinProtect; SkinIndep = [string]$s.AmdNrSkinIndep; HaloGuard = [string]$s.AmdNrHaloGuard
            Interleave = [string]$s.AmdNrInterleave; ChainedHist = [string]$s.AmdNrChainedHist; FastMode = [string]$s.AmdNrFastMode; DynamicRes = [string]$s.AmdNrDynamicRes
            Fsr4Fast = [string]$s.AmdNrFsr4Fast; Rtgi = [string]$s.AmdNrRtgi; Gi = [string]$s.AmdNrGi; Look = [string]$s.AmdNrLook; NeuralLight = [string]$s.AmdNrNeuralLight; OtterRR = [string]$s.AmdNrOtterRR
            Upscaler = $e.JAXE_UPSCALER; Fsr31 = ($fsrVersion -like '3.1*' -and $hw.Gen -eq 'RDNA4'); Gen = $hw.Gen
        }
    }
    # FSR version picked by hand, on any card (Auto: the newest the driver offers): the upscaler's through the game's
    # settings file (fsr_version, live in F10), frame generation's as a switch.
    # Only a 3.x pick pins frame generation: there is no 4.1 frame generation, so "4.1" pinned nothing and logged a
    # warning; a 4.x pick keeps the newest (FSR 4's on RX 9000; 3.1 is set above for the other cards).
    if ($fsrVersion -match '^(3\.\d)') {
        if ($e.JAXE_FRAME_GENERATOR -eq 'fsr') { $e.JAXE_FSR_FG_VERSION = $Matches[1] }
    }
    $game['upscaler_mode'] = Get-GameQuality $uq
    # off: the game's own upscaler (Game or Off here); FSR: its version; XeSS: F10 leaves it as started.
    $game['fsr_version'] = if ($up -in 'Game', 'Off') { 'off' } elseif ($up -eq 'FSR') { Get-GameFsrVersion $(if ($fsrVersion -eq 'Auto') { '4.1 (FSR 4)' } else { $fsrVersion }) } else { 'default' }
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
    # Auto follows physical input unless Mouse and keyboard pins key caps.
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
    # Apply the same translation policy to shader preparation and Play.
    # The separate RX 6000 executable predates these guards.
    if (!$oldEngine -and $hw.Gen -eq 'RDNA2' -and $hw.IsAMD -and
        $s.CrashFix -in 'Auto','On (all AMD cards)') {
        $e.JAXE_RX6000_LIVE_LANES = 1
        $e.JAXE_RX6000_QUAD_EDGES = 1
        $e.JAXE_RX6000_GLASS_OPT = 'both'
    }

    # Classic can describe a different card. Use the probed adapter for the
    # profile, then let the engine check the selected device for barriers.
    $meshProfile = $s.MeshGuard -eq 'Profile' -and !$oldEngine -and $rxAdapter.IsAMD -and
        $rxAdapter.Gpu -match '\bRX\s*7900\s*XTX?\s*$'
    if ($s.MeshGuard -eq 'Profile') {
        $e.JAXE_GUARD_MESH_INDIRECT = if ($meshProfile) { 'reported' } else { 0 }
    } elseif ($s.MeshGuard -eq 'On' -or ($s.MeshGuard -eq 'Auto' -and (Test-MeshGuardGpu $hw))) {
        $e.JAXE_GUARD_MESH_INDIRECT = 1
    } elseif ($s.MeshGuard -eq 'Off') {
        $e.JAXE_GUARD_MESH_INDIRECT = 0
    }
    # The title's own thread priorities held at above normal at most: the threads it lifts to the highest crowd
    # out the ones it waits for (the priority inversion), which cost the reference 13-28 % of its frames over 50 ms
    # on a 6-core host (2 % with this). The sound threads keep their own class (the sound's own hardware class).
    $e.JAXE_TITLE_PRIO_CLAMP = 1
    # RX 6000 / 7000: every barrier sent as the game asks (the merging of duplicate global barriers was
    # taken back to off by the fork it came from, for "device removed" 0x887A0005 crashes); RX 9000 keeps it.
    if ($hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA3.5') { $e.JAXE_BARRIER_DEDUP = 0 }
    # The current executable can use the separate RX 6000 shader package.
    # Gate engine features on the executable that Play actually selected.
    $rxPackage = Test-Rx6000Package $hw $s
    # ZonX 1.3.3 defaults for the current engine. Advanced switches override
    # these individually. The separate RX 6000 package keeps its settings.
    if (-not $oldEngine) {
        $e.JAXE_SUBMIT_AHEAD = 1
        $e.JAXE_SEND_AS_PREPARED = 1
        $e.JAXE_FOLD_SENDS = 1
        $e.JAXE_ASYNC_RESIDENT = 1
    }
    # Steam Controller Support (PR 78, FrozenGlx): Steam Input's action layout (Steam must run; shows as Spacewar, app 480).
    if ($s.Controls -eq 'Steam Controller Support' -and -not $oldEngine) { $e.JAXE_INPUT_BACKEND = 'steam-controller-support' }
    if ($rxPackage) { $e.JAXE_SHADER_REPLACE = Join-Path $Bin 'shader-replace-rx6000' }
    # Frame warp page (framewarp.rs): the scene turned by the mouse movement not yet read, at present time.
    if ($s.FwOn -eq 'On' -and -not $s.Contains('_Bench')) {
        $e.JAXE_FRAME_WARP = 1
        if ($s.FwWithFg -eq 'On') { $e.JAXE_FRAME_WARP_WITH_FG = 1 }
        $e.JAXE_FRAME_WARP_STRENGTH = ([string]$s.FwStrength).TrimEnd('%')
        $e.JAXE_FRAME_WARP_MAX_DEG = [string]$s.FwMaxDeg
        $e.JAXE_FRAME_WARP_FOV = [string]$s.FwFov
        $e.JAXE_FRAME_WARP_EDGE = ([string]$s.FwEdge).ToLower()
        $e.JAXE_FRAME_WARP_OVERSCAN = ([string]$s.FwOverscan).TrimEnd('%')
        $e.JAXE_FRAME_WARP_SMOOTH = ([string]$s.FwSmooth).TrimEnd('%')
        $e.JAXE_FRAME_WARP_PAD_DPS = $(if ($s.FwPad -eq 'Off') { '0' } else { [string]$s.FwPad })
    }
    # 2026.12.14.1's submit / upload batching was measured on RX 9000 only: RX 6000 / 7000 keep 12.13.1's path until
    # it is measured there (per-series rule: an RX 9000 win must not change the other cards).
    # 2026-12-17: every RDNA card gets the batching (most RX 6000 / 7000 players never set the switches); Extra
    # JAXE_<name>=0 still takes any of them back.
    # 2026-12-16: alias sharing + managed stream pool + capped trim measured +8% fps on RX 9000, but the user saw
    # textures stay blurry (streaming starved): the frames came from textures not loading. Not a default.
    # RX 9000 (2026-12-16, RX 9070 XT bench, texture budgets untouched): memory shared between render targets where
    # safe, capped texture trim, compacted heaps, coarse levels only for kept textures not drawn for a while, buffer
    # copies written in place, copies on the graphics queue, and ten faster compute shaders: more frames and about 1.2 GB
    # less video memory, textures load as before. RX 6000 / 7000 unchanged until measured there (Extra still overrides).
    # 2026-12-17: every RDNA card (RX 6000 / 7000 too, user's call: few players turned the switches on themselves).
    # The RX 6000 engine (12.12.2) lacks most of them; it keeps its own tested path.
    $rdna = $hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA3.5', 'RDNA4' -and -not $oldEngine
    if ($rdna) {
        foreach ($k in 'SMART_TRIM', 'COMPACT_HEAPS', 'VIEW_RESIDENCY', 'OBJECT_DIRECT', 'FAST_COMPUTE_SHADERS', 'COPY_ON_GRAPHICS') { $e["JAXE_$k"] = 1 }
    }
    # New engine shares the pool at every capacity. Advanced switches and
    # the water-tint workaround can still turn sharing off.
    if (!$oldEngine) {
        $e.JAXE_ALIAS_SHARE = if ($env:JAXE_ALIAS_SHARE -eq '0') { 0 } else { 1 }
    } elseif ($hw.VramGB -ge 16) {
        $e.JAXE_ALIAS_SHARE = 0
    }
    # Allow native compute submissions, including lighting. Preserve the
    # ordered mode when a guard explicitly depends on it.
    if ($rdna) { $e.JAXE_ASYNC_COMPUTE = 1 }
    # Prefer wave32 for mesh programs and build acceleration structures for fast tracing.
    if ($rdna) { $e.JAXE_MESH_WAVE32 = 1; $e.JAXE_RT_FAST_TRACE = 1 }
    # RX 6000 / 7000 under 10 GB: the swap chain no bigger than the monitor. The console's interface plane is 4K, so
    # every PC presented 3840x2160 and Windows scaled it down; on 8 GB cards those buffers (and XeSS frame
    # generation's, made at their size) pushed card memory over its budget (players' RX 6650 XT: 7.2 of 6.86 GB, fps
    # falling over time). RX 9000 keeps the measured path; JAXE_PRESENT_CAP=1 in Extra turns it on anywhere.
    if ($hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA3.5' -and $hw.VramGB -lt 10) { $e.JAXE_PRESENT_CAP = 1 }
    # RX 9000 too (12-14): the bench pair with the cap on was 42.0 / 41.8 against 40.4 / 41.9 without it, and on a
    # 1440p screen it stops the 4K present and its downscale every frame. A 4K screen caps to 4K: no change there.
    if ($hw.Gen -eq 'RDNA4') { $e.JAXE_PRESENT_CAP = 1 }
    # Every card (2026-12-16): a Win10 RX 6000/7000 player with more than 10 GB kept a 4K swap chain (small, scaled window)
    # until JAXE_PRESENT_CAP=1; the cap only makes the presented buffers the monitor's size. JAXE_PRESENT_CAP=0 in Extra turns it off.
    if (-not $e.Contains('JAXE_PRESENT_CAP')) { $e.JAXE_PRESENT_CAP = 1 }
    # Let the current engine budget storage through 16 logical processors.
    # Preserve the rollback engine's existing request above 12.
    $e.JAXE_MEMORY_ORPHANS = 1
    if ($hw.Threads -ge 12) { $e.JAXE_WAIT_SPIN_US = 50; $e.JAXE_JOIN_WAKE = 1 }
    if ($hw.Threads -gt 16 -or ($oldEngine -and $hw.Threads -gt 12)) { $e.JAXE_DSTORAGE_WORKERS = 8 }
    # 24 GB RAM or more: every compute pipeline is made while loading, none at its first use in play (players' 2-10 s
    # freezes since 2026.12.10.2 went with JAXE_LAZY_COMPUTE=0; it costs RAM, so 16 GB PCs keep the lazy preload).
    if ($hw.RamGB -ge 23) { $e.JAXE_LAZY_COMPUTE = 0 }
    # Summaries, settings sync and shader compilation call Get-Launch too.
    # Only Start-Game can spend a one-shot request, after process creation.
    $firstDred = $ForGame -and $hw.IsAMD -and $s.SmoothOnce -eq '6' -and
        !(Test-Path -LiteralPath (Join-Path $Root 'logs\dred-once'))
    $captureOnce = $ForGame -and $s.CrashData -eq 'Next game'
    if ($firstDred -or $captureOnce -or $s.CrashData -eq 'On') { $e.JAXE_D3D12_DRED = 1 }
    # Debug mode (heavy, for reporting a new problem, crash or not): every diagnostic a release exe has. Debug-level log
    # (pipelines, blobs, drops by reason, memory), crash data, what each pass took on the card, the performance log, and
    # every thread's stack at 2, 10 and 30 minutes. Costs frames; the player's Extra still wins.
    if ($s.DebugMode -eq 'On') {
        $e.JAXE_LOG = 'info,jaxe_gpu=debug,jaxe_hle=debug,jaxe=debug'; $e.JAXE_D3D12_DRED = 1
        $e.JAXE_CARD_TIMES = 1; $e.JAXE_PERF_LOG = 1; $e.JAXE_STACKS = '120,600,1800'
    }
    if ($s.Overlay -eq 'On') { $e.JAXE_PERF_OVERLAY = 1 }
    # F1 panel's corner (the game's default is the top left).
    $corner = @{ 'Top right' = 'top-right'; 'Bottom left' = 'bottom-left'; 'Bottom right' = 'bottom-right' }[$s.OverlayCorner]
    if ($corner) { $e.JAXE_PERF_CORNER = $corner }
    # Texture filtering (Graphics > Picture): the title's anisotropic samplers at this level at least; 'all textures'
    # also the trilinear ones (as a driver's forced 16x). Game: the title's own (2x-8x).
    if ($s.Anisotropy -match '^(\d+)x') { $e.JAXE_ANISOTROPY = $Matches[1]; if ($s.Anisotropy -match 'all') { $e.JAXE_ANISOTROPY_ALL = 1 } }
    # V-Sync (Graphics > Picture): every frame waits for the screen's refresh (no tearing without FreeSync / G-SYNC).
    if ($s.VSync -eq 'On') { $e.JAXE_VSYNC = 1 }
    # FSR 2x pacing (Frame generation page): AMD's frame generation swap chain makes and paces the generated frame
    # (driver-assisted frame pacing on RX 9000 with a recent driver) instead of jaxe's own presenting.
    if (($s.FsrFgPacing -eq 'AMD driver' -or ($s.FsrFgPacing -eq 'Auto' -and $hw.Gen -eq 'RDNA4')) -and $e.JAXE_FRAME_GENERATOR -eq 'fsr') { $e.JAXE_FSR_FG_SWAPCHAIN = 1 }
    # Frame rate while another window has the focus (Graphics > Frame rate): the PC rests while you alt-tab.
    if ($s.PauseFps -eq 'Off') { $e.JAXE_PAUSE_FPS = '0' } elseif ("$($s.PauseFps)" -match '^\d+$') { $e.JAXE_PAUSE_FPS = $s.PauseFps }
    if ($s.LoadingFps -eq 'Off') { $e.JAXE_LOADING_FPS = '0' } elseif ("$($s.LoadingFps)" -match '^\d+$') { $e.JAXE_LOADING_FPS = $s.LoadingFps }
    if ("$($s.BackgroundFps)" -match '^\d+$') { $e.JAXE_BACKGROUND_FPS = $s.BackgroundFps }
    # Frame generation shows a frame begun early to catch up as a judder: frames begin evenly with it.
    # Not with XeSS: Intel's swap chain paces its own frames (XeLL sleep); our pacing on top of it cut fps for some
    # players and XeSS FG ran well before it was added (12.09.1).
    if (!$noExcuseFg -and $s.FrameGen -and $s.FrameGen -ne 'Off' -and $s.FrameGen -notmatch '^XeSS') { $e.JAXE_EVEN_PACING = 1 }
    if ($s.Compile -eq 'Smooth') { $e.JAXE_PIPELINE_SMOOTH = 1 }
    # Faster shader translation options (native 16-bit, plain multiply, exact min/max and half rounding) and the
    # graphics heap fed straight from title memory: about +17 % fps on an RX 9070 XT. Extra can override either.
    # 200959 = every translation pass + native 16-bit + half rounding + the exact min/max by a
    # float compare (bit 4096). On an AMD card the layer drops bit 4096 and uses the card's own
    # v_max_f32/v_min_f32 (RDNA), which is the console's maximum and minimum: the same picture, one
    # instruction instead of a compare and a select, and the form the driver died on is not made.
    # RX 6000: the same minus bit 4096 (exact float max/min by a compare). An RX 6750 XT was "device removed"
    # (0x887A0006) a minute into the world with it, most programs the failure named having its form; with it off,
    # 45 min with no failure (tester, 12/12). The crash message already names 196863 (minmax_watch.rs).
    # RX 9000: plus the larp-amd 4.7 shader optimizer (bit 1<<23, passes 31<<18): 44.7 against 42.9 fps average over
    # 4 interleaved bench runs each, better 1% lows (12-15). 2026-12-17: the optimizer bits on every RDNA card; RX 6000
    # still without bit 4096 (16716031 - 4096).
    # 2026-12-18: RX 6000 back to its tested 196863. With the optimizer bits the AMD compiler faulted on ~90 compute
    # programs (amdxc64 access violation) and precompile stopped at 96-97% on RX 6900 XTs once 17.3 made the
    # newest engine RX 6000's Auto.
    $e.JAXE_SHADER_OPT = $(if ($hw.Gen -eq 'RDNA2') { 196863 } elseif ($rdna) { 16716031 } else { 200959 })
    # Native half multiply-add on current RX 7000 builds. Keep the RX 6000
    # mask intact. The engine checks native 16-bit support before lowering.
    if ($rdna -and $hw.Gen -eq 'RDNA3') { $e.JAXE_SHADER_OPT = $e.JAXE_SHADER_OPT -bor 0x1000000 }
    # RX 9000: the card's own multiply for the console's legacy one (bit 256), 60 against 54 fps on an RX 9070 XT
    # (2026-12-23). Not on other cards: there an infinity times zero could spread through the indirect light.
    if ($rdna -and $hw.Gen -eq 'RDNA4') { $e.JAXE_SHADER_OPT = $e.JAXE_SHADER_OPT -bor 256 }
    # Extra still wins below. These passes affect only the screen probe shader.
    if (!$oldEngine) {
        $e.JAXE_PROBE_OPT = switch ([string]$s.ShaderOptimizer) {
            'Original'    { 'base' }
            'Split Joins' { 'split' }
            'PLACE'       { 'place' }
            'Combined'    { 'both' }
            default       { 'auto' }
        }
    }
    Set-UploadPolicy $s $e
    # The automatic frame reset after loads (flicker cure) only with 12 GB+: it makes the renderer's resources again,
    # and on 8 GB cards testers saw the frame rate fall after such a change.
    if ($hw.VramGB -lt 12) { $e.JAXE_LOAD_RESET = '0' }
    if ($s.FirstPerson -eq 'On') { $e.JAXE_FIRST_PERSON = 'on' }
    # The Ultimate edition's upgrade and its add-on pack: owned unless the toggle is Off (saves made with their items need them).
    if ($s.Ultimate -eq 'Off') { $e.JAXE_OWNED_ADDONS = '0' }
    # Mods: every .dll / .asi in mods\ is loaded at the game's start (apps/jaxe mods.rs); Off loads none.
    if ($s.Mods -eq 'Off') { $e.JAXE_NO_MODS = '1' }
    # Dark skins (Red, Santos, Gold) give the game's F1/F10 overlays the dark 'red' look instead of the bright purple
    # one; every skin also passes its accent and background colours (#RRGGBB).
    $thx = Get-ThemeHex $s.Theme
    if ($s.Theme -in 'Red', 'Santos', 'Gold', 'Windows') { $e.JAXE_THEME = 'red' }
    $e.JAXE_THEME_ACCENT = $thx.Accent; $e.JAXE_THEME_BG = $thx.Bg
    # Keep the package version separate from any later Advanced switch overrides.
    $release = "$(Get-Content -LiteralPath (Join-Path $Root 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
    $e.JAXE_RELEASE = $release
    # The darkened screen edges are off by default (the final pass's replacement draws none); On brings the game's back.
    if ($s.Vignette -eq 'On') { $e.JAXE_VIGNETTE = 'on' }
    # Depth of field: off by default. Sent both ways, because the engine keeps the title's when the key is absent.
    $e.JAXE_DOF = $(if ($s.DepthOfField -eq 'On') { 'on' } else { 'off' })
    if ($rx5000Auto -and !$extra.Contains('JAXE_SHADER_REPLACE')) {
        # Repair missing GI probes using matching local surfaces. Preserve
        # manual denoise settings, custom packs and Advanced overrides.
        if ($s.SpeckleFilter -eq 'Profile' -and !$env:JAXE_MOTION_DENOISE) { $e.JAXE_MOTION_DENOISE = 'spatial' }
        if (!$env:JAXE_RDNA_REFLECTIONS) { $e.JAXE_RDNA_REFLECTIONS = '1' }
    }
    if ($s.SpeckleFilter -eq 'On') { $e.JAXE_MOTION_DENOISE = '1' }
    # Heat haze (ported from VODKA, skuza, GPL-3.0): off by default (fps); Off takes the game's own no-haze path (JAXE_HEAT_HAZE=0).
    if ($s.HeatHaze -eq 'Off') { $e.JAXE_HEAT_HAZE = '0' }
    # Dynamic weather & season fix (VODKA / sov87/larp-weather-fix, GPL-3.0-or-later): on by default; Off sets 0.
    $e.JAXE_WEATHER_FIX = $(if ($s.WeatherFix -eq 'Off') { '0' } else { '1' })
    # Free-roam rain fix (ported from skuza-oss/vodka, GPL-3.0-or-later): on by default; Off sets 0.
    $e.JAXE_RAIN_FIX = $(if ($s.RainFix -eq 'Off') { '0' } else { '1' })
    # HDR10 output (needs Windows HDR on for the monitor; else the picture stays SDR). SDR menus/HUD at 200 nits.
    if ($s.Hdr -eq 'On' -or ($s.Hdr -eq 'Auto' -and (Test-WindowsHdr))) { $e.JAXE_HDR = 1; $e.JAXE_HDR_PAPER_WHITE = $(if ("$($s.HdrPaperWhite)" -match '^\d+$') { [int]$s.HdrPaperWhite } else { 200 }) }
    # Play and Compile Shaders share the worker preset. Auto also respects the CPU policy below.
    # Driver concurrency is limited separately, including on Max.
    switch ($s.CompileThreads) { 'Max' { $e.JAXE_PRELOAD_THREADS = 'max' } 'Fewer' { $e.JAXE_PRELOAD_THREADS = 'medium' } 'Few' { $e.JAXE_PRELOAD_THREADS = 'low' } }
    # Shader wave width picked by hand (System tab): the host wave size the console's shaders are translated for. Part of the
    # shader cache key, so a change rebuilds every shader once. Auto = the widest the card runs (64 on Radeon).
    if ($s.WaveWidth -in '32', '64') { $e.JAXE_HOST_MAX_WAVE = $s.WaveWidth }
    # The render size follows the monitor: the layer asks for the monitor's own width scaled to
    # 1920 wide (the reference build's render size), unless a pick or an explicit resolution says
    # otherwise.
    $e.JAXE_MATCH_MONITOR = '1'
    # One-run diagnostics. Preserve the user's explicit Extra overrides.
    if (($script:MeshGuardTest -or $script:MeshLaneTest -or $script:Rx6700Test) -and $hw.IsAMD -and !$s.Contains('_Bench')) {
        $e.JAXE_D3D12_DRED = 1
        $e.JAXE_GUARD_MESH_INDIRECT = 1
        $e.JAXE_MESH_COUNTS = 'exact'
        $e.JAXE_HEAP_FIRST_LANE = 1
        $e.JAXE_LOG = 'info'
        if ($script:MeshLaneTest) { $e.JAXE_HEAP_NONUNIFORM = 'default,59b1ba494f18c894' }
        if ($script:Rx6700Test) {
            $e.JAXE_TEST_RX6700XT = 1
            $e.JAXE_TEST_VRAM_GB = 12
            $e.JAXE_PRELOAD_THREADS = 24
            $e.JAXE_CARD_BUDGET_MB = 10240
        }
    }
    if (!$oldEngine -and $s.LensEffects -in 'Native','Soft','Custom','Focused') { Set-LensEffects $hw $s $e }
    # The RX 6000 shader set owns its variants: the lighting fix must not replace them.
    if ($e.JAXE_SHADER_REPLACE -and !$extra.ContainsKey('JAXE_SHADER_REPLACE')) { $extra.JAXE_SHADER_REPLACE = $e.JAXE_SHADER_REPLACE }
    # Resolve each launch afresh, including preview and shader preparation.
    # An explicit 1 bypasses the benchmark verdict, never the hardware checks.
    $cpuTrial = $null
    $cpuPolicy = 'standard'
    $plan = $null
    if (!$oldEngine -and !$script:IrradianceLimit -and $hw.CpuLayout) {
        $plan = Get-CpuWorkerPlan $hw
        if ($plan) {
            $cpuPolicy = $plan.Profile + ' off'
            if ($extra.Contains('JAXE_CPU_BALANCED')) {
                $balance = $extra.JAXE_CPU_BALANCED -eq '1'
            } else {
                $choice = Get-CpuBalance $hw $s $plan
                $balance = $choice.Enabled
                $cpuTrial = $choice.Trial
            }
            if ($balance) {
                $applied = 0
                foreach ($k in $plan.Flags.Keys) {
                    if ($extra.Contains($k)) { continue }
                    if ($k -eq 'JAXE_SUBRENDER_ORDER' -and $extra.JAXE_SUBRENDER_WORKERS -and $extra.JAXE_SUBRENDER_WORKERS -ne '5') { continue }
                    if ($k -eq 'JAXE_SUBMIT_AHEAD_PRIORITY' -and $extra.JAXE_SUBMIT_AHEAD -eq '0') { continue }
                    if ($k -in 'JAXE_HELPER_PRIORITY','JAXE_SUBMIT_AHEAD_PRIORITY' -and $extra.Contains('JAXE_RECORD_PRIORITY')) { continue }
                    if ($k -eq 'JAXE_PRELOAD_THREADS' -and ($e.Contains($k) -or $extra.Contains('JAXE_PRELOAD_CPU'))) { continue }
                    $e[$k] = $plan.Flags[$k]
                    $applied++
                }
                if ($applied) {
                    $e.JAXE_CPU_BALANCED = '1'
                    $cpuPolicy = $plan.Profile + ' on'
                } else { $cpuPolicy = $plan.Profile + ' overridden' }
            }
        }
    }
    # RX6000_AUTO controls adaptive shading independently of RT and uploads.
    $renderMarker = $null
    if (!$oldEngine -and !$script:IrradianceLimit -and !$script:Rx6700Test -and
        $rxAdapter.IsAMD -and $rxAdapter.Gpu -match '\bRX\s*([67])[0-9]{3}(?:M|S|XT|XTX|MXT|GRE)?\b') {
        $family = $Matches[1]
        if ($family -eq '6' -and $rxAdapter.Gen -eq 'RDNA2' -and $gpuProfile -eq 'RX 6000') {
            $renderMarker = 'JAXE_RX6000_RENDER_AUTO'
        } elseif ($family -eq '7' -and $rxAdapter.Gen -eq 'RDNA3' -and $gpuProfile -eq 'RX 7000') {
            $renderMarker = 'JAXE_RX7000_AUTO'
        }
    }
    if ($renderMarker -and $extra[$renderMarker] -notin '0','off') {
        $e[$renderMarker] = '1'
        # Only request tuning. The current engine validates the Windows adapter
        # and memory budget for both preparation and Play.
        if ($renderMarker -eq 'JAXE_RX6000_RENDER_AUTO' -and
            $extra.JAXE_RX6000_TUNING -notin '0','off' -and $env:JAXE_RX6000_TUNING -notin '0','off') {
            $e.JAXE_RX6000_TUNING = '1'
            if ($s.UploadMode -ne 'Off') { $e.JAXE_RX6000_UPLOAD_RANGES = '1' }
        }
        if ($renderMarker -eq 'JAXE_RX6000_RENDER_AUTO' -and $e.JAXE_RX6000_LIVE_LANES -eq 1) {
            $e.JAXE_RX6000_GATHER_OPT = '1'
        }
        $e.JAXE_RT_PACKED_INDICES = '1'
        $e.JAXE_RT_EXACT_PACKED_REUSE = '1'
        if ($s.UploadMode -ne 'Off') { $e.JAXE_STAGED_UPLOAD_BATCH = '1' }
    }
    # Default to the guard only on the current NVIDIA Play path. The engine
    # verifies the actual DXGI adapter even if the launcher probe was stale.
    $nvidiaMeshAvailable = !$rxAdapter.IsAMD -and $rxAdapter.Gpu -match 'NVIDIA|GeForce' -and
        !$oldEngine -and !$script:IrradianceLimit -and
        !$s.Contains('_Bench') -and $extra.JAXE_STRICT_SHADERS -ne '1' -and $extra.JAXE_DRIVE_BENCH -ne '1'
    # Apply the default before saved overrides, without pinning a switch to the profile.
    if ($nvidiaMeshAvailable) { $e.JAXE_NVIDIA_MESH_GUARD = '1' }
    else { $extra.Remove('JAXE_NVIDIA_MESH_GUARD') }
    # A saved override copied from another PC must never enable a model-specific
    # switch on unrelated hardware, even when the profile was forced on.
    foreach ($k in 'JAXE_HELPER_PRIORITY','JAXE_SUBMIT_AHEAD_PRIORITY','JAXE_SUBRENDER_ORDER') {
        if (!$plan -or !$plan.Flags.Contains($k)) { $extra.Remove($k) }
    }
    if ($extra.JAXE_TITLE_PRIO_CLAMP -eq 'normal' -and (!$plan -or !$plan.Flags.Contains('JAXE_TITLE_PRIO_CLAMP'))) {
        $extra.Remove('JAXE_TITLE_PRIO_CLAMP')
    }
    $extra.Remove('JAXE_CPU_BALANCED')  # Launcher control. Only mark an applied plan.
    # Only RX 9000 on the current engine has gameplay evidence. A custom shader
    # directory owns its own variants. Never reinterpret the RX 6000 package.
    # Allow for the extra 1.3 GB measured on the RX 9070 XT.
    $lightingAvailable = $hw.IsAMD -and !$oldEngine -and !$script:IrradianceLimit -and !$extra.Contains('JAXE_SHADER_REPLACE')
    # RX 6000 Auto uses the current engine with its own bundled shaders.
    # It supports shadow settings, even though the separate lighting fix is unavailable.
    $flickerEngine = if ($lightingAvailable) { 'newest' }
        elseif ($hw.IsAMD -and $rxPackage -and !$oldEngine -and !$script:IrradianceLimit -and
            $extra.JAXE_SHADER_REPLACE -eq (Join-Path $Bin 'shader-replace-rx6000')) { 'newest-rx6000' }
    # 2026-12-18: off by default on every card (it costs frames and VRAM); Fixes > Lighting turns it on.
    $lightingDefault = $false
    $wanted = if ($extra.Contains('JAXE_RADEON_LIGHTING')) { $extra.JAXE_RADEON_LIGHTING -eq '1' } else { $lightingDefault }
    $extra.Remove('JAXE_RADEON_LIGHTING')
    $lightingConflicts = @()
    if ($wanted -and $lightingAvailable) {
        $lightingConflicts = @(Set-RadeonLighting $e $extra)
        $e.JAXE_RADEON_LIGHTING = '1'
        # Direct uploads and ordered copies do not select lighting shaders.
        # Keep the smaller cards and RX 6000 on their existing lighting path.
        # 2026-12-18: copies stay on the copy queue (17.2's lighting path): forcing them onto the graphics queue in
        # 17.3 tripled frame-to-frame jitter on a player's RX 9070 XT and logged held submissions at presents.
        if ($hw.Gen -in 'RDNA3','RDNA4' -and $hw.VramGB -ge 16) {
            if ($s.DirectObjects -ne 'Off' -and $s.UploadMode -ne 'Off') { $e.JAXE_OBJECT_DIRECT = 1 }
        }
        # Keep every copy. Suppress the four verbose records per frame unless
        # logging was explicitly requested. The capture still uses full info.
        if (!$env:RUST_LOG -and !$e.JAXE_LOG) { $e.JAXE_LOG = 'info,jaxe_gpu::lighting_probe::budget=warn' }
    }
    if ($s.ShadowDistance -eq 'low') { $e.JAXE_SHADOW_DISTANCE = 'low' }
    if ($s.ShadowCascades -in '1','2','3') { $e.JAXE_SHADOW_CASCADES = $s.ShadowCascades }
    if ($polaris) {
        $e.JAXE_POLARIS_AUTO = '1'
    } else {
        $extra.Remove('JAXE_POLARIS_AUTO')
    }
    # A numeric count selected by the launcher is still automatic. Preserve
    # a manual count even when it happens to match the launcher's choice.
    $extra.Remove('JAXE_DSTORAGE_AUTO_WORKERS')
    if (!$oldEngine -and $e.Contains('JAXE_DSTORAGE_WORKERS') -and !$extra.Contains('JAXE_DSTORAGE_WORKERS')) {
        $e.JAXE_DSTORAGE_AUTO_WORKERS = $e.JAXE_DSTORAGE_WORKERS
    }
    foreach ($k in $extra.Keys) { $e[$k] = $extra[$k] }
    # Only an explicit PS5 Pro choice gets enhanced detail by default.
    # Keep Profile on its usual console and honor a saved Advanced opt-out.
    $proDetail = if ($e.Contains('JAXE_PRO_DETAIL')) { $e.JAXE_PRO_DETAIL } else { $env:JAXE_PRO_DETAIL }
    if ($pro -or $null -ne $proDetail) {
        $rt = if ($e.Contains('JAXE_RT')) { $e.JAXE_RT } else { $env:JAXE_RT }
        $screen = if ($e.Contains('JAXE_SCREEN_LIGHT')) { $e.JAXE_SCREEN_LIGHT } else { $env:JAXE_SCREEN_LIGHT }
        # The engine reads the final F10 choice from the settings file at startup.
        if (!$rt -and ($null -eq $screen -or $screen -eq '1') -and $game.screen_lighting -in 'low','medium','high') { $rt = 'off' }
        # Check the detected adapter even under Classic rules. The engine
        # still checks RT support and the actual preset.
        $family = Get-Series $rxAdapter
        $eligible = $pro -and ($null -eq $proDetail -or $proDetail -eq '1') -and !$low -and !$script:IrradianceLimit -and
            $s.GenericProfile -ne 'On' -and !$s.Contains('_Bench') -and "$rt".Trim() -notin 'off','0','false' -and
            ($family -in 'RX 6000','RX 7000','RX 9000','Intel Arc' -or $family -like 'RTX *') -and
            $rxAdapter.Gpu -and !$rxAdapter.ClassicVramGB -and $rxAdapter.VramGB -ge 16 -and $rxAdapter.RamGB -ge 23 -and
            $rxAdapter.Gpu -notmatch '\bLaptop\b|\bRX\s*\d{4}\s*[MS]\b' -and (Get-Profile $rxAdapter $s) -eq 'High end'
        # Also mask an inherited request on a fallback launch.
        $e.JAXE_PRO_DETAIL = if ($eligible) { '1' } else { '0' }
        if ($eligible) {
            if ($s.D_volumetrics_quality -eq 'Profile') { $game.volumetrics_quality = 'high' }
            if ($s.D_texture_streaming_quality -eq 'Profile') { $game.texture_streaming_quality = 'high' }
            # Full-size car paint forces GI High. Never override a manual GI choice.
            if ($s.D_reflection_quality -eq 'Profile' -and (Remove-Star $s.D_global_illumination_quality) -in 'Profile','high') {
                $game.reflection_quality = 'ultra'
                Set-ReflectionSettings $game $s $false
            }
        }
    }
    # Keep manual guard modes, diagnostic launches and individual opt-outs.
    if ($meshProfile -and $e.JAXE_GUARD_MESH_INDIRECT -ceq 'reported') {
        if (!$e.Contains('JAXE_MESH_GUARD_LITE')) { $e.JAXE_MESH_GUARD_LITE = '1' }
        if (!$e.Contains('JAXE_MESH_BARRIER')) { $e.JAXE_MESH_BARRIER = 'reported' }
        if (!$e.Contains('JAXE_CABLE_BARRIER')) { $e.JAXE_CABLE_BARRIER = 'full8' }
    }
    # A recommendation measured with stock FSR does not describe the custom provider.
    if (!$ditto) { Set-LearnedFsrScale $e $s $rxAdapter $res $uq $rate $oldEngine $Root }
    if ($e.JAXE_IRRADIANCE_GUARD -eq '1') { $e.JAXE_ASYNC_COMPUTE = 0 }
    # Larger RDNA systems otherwise default to a recording mode that does
    # not submit the title's compute lists. Leave manual worker policy intact.
    if ($rdna -and $hw.Threads -gt 16 -and $e.JAXE_ASYNC_COMPUTE -eq '1' -and
        !$e.Contains('JAXE_SUBRENDER_WORKERS') -and $extra.JAXE_CPU_BALANCED -ne '0') {
        $e.JAXE_SUBRENDER_WORKERS = 5
    }
    # Precompile has no title. Give it the same reflection variant that Play selects
    # after the final F10 settings and retail build checks. Leave manual switches intact.
    $e.Remove('JAXE_FULL_SIZE_REFLECTIONS')
    if (!$oldEngine -and !$script:IrradianceLimit -and $game.full_size_reflections -eq 'on') {
        $e.JAXE_FULL_SIZE_REFLECTIONS = '1'
    }
    # The engine checks for presence. Passing the literal string "0" turns
    # DRED on, so translate an explicit Advanced opt-out into an absent key.
    if ($e.JAXE_D3D12_DRED -in '0','off','false','no','') { $e.Remove('JAXE_D3D12_DRED') }
    # Force the game's documented on value for a temporal lighting comparison.
    if ($e.JAXE_LIGHTING_TAA -eq '1') { $game['taa'] = '1' }
    $e.Remove('JAXE_COOP')
    # SixM is separate from the engine's co-op guard. Override Extra for multiplayer.
    if ($s.Multiplayer -eq 'On') { $e.JAXE_SCRIPT_FIXES = '0' }
    # Apply exclusions after Advanced overrides. Keep the standard benchmark comparable.
    if ($oldEngine) { $e.Remove('JAXE_FAST_SIM') }
    elseif ($s.Multiplayer -eq 'On' -or $s._Bench -eq '1') { $e.JAXE_FAST_SIM = '0' }
    $cmd = @('--console', $(if ($pro) { 'ps5-pro' } elseif ($console -eq 'Series S') { 'series-s' } else { 'series-x' }))
    # Explicit sizes override automatic pool management.
    $budget = 0
    # Preserve the legacy engine's RT-off profile.
    if ($oldEngine -and $hw.IsAMD -and !$extra.Contains('JAXE_ALIAS_SHARE') -and !$env:JAXE_ALIAS_SHARE -and
        ($e.JAXE_RT -eq 'off' -or (!$e.JAXE_RT -and $env:JAXE_RT -eq 'off'))) {
        $e.JAXE_ALIAS_SHARE = 0
    }
    Set-StreamPolicy $hw $s $console $e $oldEngine
    # The low profile's fixed drop masks distance-based recovery. Keep the
    # conservative starting detail below 6 GB and respect manual picks.
    $memoryAuto = if ($e.Contains('JAXE_MEMORY_AUTO')) { $e.JAXE_MEMORY_AUTO } else { $env:JAXE_MEMORY_AUTO }
    if (!$oldEngine -and $low -and $hw.VramGB -ge 6 -and "$memoryAuto".Trim() -notin '0','off','false' -and
        $s.D_texture_detail -eq 'Profile') {
        $game.texture_detail = 'full'
    }
    $legacyStream = $legacyTrial -and $rxAdapter.VramGB -gt 0 -and $rxAdapter.VramGB -le 8 -and
        "$memoryAuto".Trim() -notin '0','off','false' -and
        $e.JAXE_STREAM_AUTO -notin '0','off','false' -and ($e.Contains('JAXE_STREAM_AUTO') -or $env:JAXE_STREAM_AUTO -notin '0','off','false')
    if ($rx5000Auto -and !$legacyStream -and $s.StreamBudget -eq 'Auto') {
        $budget = if ($rxAdapter.VramGB -lt 6) { 1200 } elseif ($rxAdapter.VramGB -lt 8) { 1800 } else { 2400 }
    }
    if ($s.StreamBudget -match '^\d+$') { $budget = [int]$s.StreamBudget }
    elseif ($s.StreamBudget -match '^(\d+) MB') { $budget = [int]$Matches[1] }
    elseif ($s.StreamBudget -like "Game's own*") { $budget = 0 }
    elseif ($tiny -and $s.StreamBudget -eq 'Auto' -and "$memoryAuto".Trim() -notin '0','off','false' -and
        !$e.Contains('JAXE_STREAM_AUTO') -and !$env:JAXE_STREAM_AUTO -and
        !$e.Contains('JAXE_STREAM_FLOOR_MB') -and !$env:JAXE_STREAM_FLOOR_MB) {
        $budget = 2000
        if (!$e.Contains('JAXE_STREAM_KEEP_TOTAL') -and !$env:JAXE_STREAM_KEEP_TOTAL) { $e.JAXE_STREAM_KEEP_TOTAL = 1 }
    }
    if ($budget -gt 0) { $cmd += @('--stream-budget', "$budget") }
    # Testing: JAXE_CARD_BUDGET_MB=<MB> in Extra runs the game as if the card's budget were that (an 8 GB card's ~7000).
    if ("$($e.JAXE_CARD_BUDGET_MB)" -match '^\d+$') { $cmd += @('--card-budget', $Matches[0]) }
    $upSum = if ($up -eq 'Game') { "game's FSR" } elseif ($up -eq 'Off') { if ($game['taa'] -eq '0') { 'native (TAA off)' } else { 'native TAA' } } else { "$up $uq" }
    if ($autoSeries -and $rxAdapter.Gen -eq 'RDNA1' -and !$rx5000Auto) { $gpuProfile = 'Other' }
    $e.JAXE_GPU_PROFILE_SHOWN = if ($gpuProfile -eq 'RX 400/500') { 'Legacy' } else { $gpuProfile }
    $sum = "$gpuProfile$(if ($nv4) { ' / NVIDIA 4 GB' })$(if ($low) { ' (lighter)' })  |  $console, $(if ($res -eq 'Game') { "game's own size" } else { $res }), $upSum, $rate fps"
    if ($oldEngine -and $s.Console -eq 'PS5 Pro') { $sum += ', PS5 Pro requires the newest engine' }
    if ($e.JAXE_RADEON_LIGHTING -eq '1') {
        $sum += ', Radeon lighting'
        if ($lightingConflicts) { $sum += " (ignored $($lightingConflicts -join ', '))" }
    } elseif ($wanted) { $sum += ', Radeon lighting unavailable' }
    if ($taa -eq 'On (TAA 1)') { $sum += ', TAA 1' }
    elseif ($taa -eq 'On (TAA 2)') { $sum += ', TAA 2' }
    elseif ($taa -eq 'Off' -and $fgPick -ne 'Off') { $sum += ', TAA kept on (frame gen)' }
    if ($noExcuseFg) {
        $sum += $(if ($opti) { ', NoExcuse-FG requested' } else { ', NoExcuse-FG skipped (hardware, engine, launch mode or override)' })
    } elseif ($fgPick -ne 'Off') { $sum += " + $($fgPick) frame gen" }
    # One internal setting covers placement, percent and the number of frames to rebuild.
    # An explicit Game/Off upscaler, legacy engine or benchmark never needs a download.
    $e.Remove('JAXE_NATIVE_NR')
    if ($s.AmdNrQuickNr -eq 'Native Mochi' -and !$s.Contains('_Bench')) {
        if (!$hw.IsAMD -or $hw.Gen -notin 'RDNA3','RDNA4' -or $oldEngine) {
            $sum += ', Native Mochi unavailable (needs RX 7000/9000 and newest engine)'
        } elseif ($e.JAXE_UPSCALER -notin 'fsr','xess') {
            $sum += ', Native Mochi needs FSR or XeSS'
        } else {
            $e.JAXE_NATIVE_NR = switch ($s.AmdNrQuickPreset) {
                'Quality'     { 'post,100,0' }
                'Low latency' { 'pre,75,0' }
                'Custom' {
                    $where = if ($s.AmdNrPlacement -like 'After*') { 'post' } else { 'pre' }
                    $scale = if ($s.AmdNrWorkingScale -match '^(50|67|75|85|100)%$') { $Matches[1] } else { '100' }
                    $reuse = if ($s.AmdNrInterleave -eq 'On (Faster)') { 1 } else { 0 }
                    "$where,$scale,$reuse"
                }
                default { 'pre,100,0' }
            }
            $sum += ", Native Mochi ($($s.AmdNrQuickPreset))"
        }
    }
    if ($noExcuse) {
        $supported = $hw.IsAMD -and (($hw.Gen -eq 'RDNA2' -and $hw.Gpu -match '\bRX\s*6\d{3}') -or
            ($hw.Gen -eq 'RDNA3' -and $hw.Gpu -match '\bRX\s*7\d{3}'))
        if (!$supported -or $s.Multiplayer -eq 'On' -or $s.Contains('_Bench') -or $e.JAXE_DRIVE_BENCH -eq '1') {
            $sum += ', NoExcuse-SR skipped (offline RX 6000/7000 only)'
        } elseif ($opti -or $amdnr -or $e.JAXE_NATIVE_NR -or $e.JAXE_UPSCALER -ne 'fsr' -or
            $s.AmdNrEnabled -eq 'On' -or $e.JAXE_FSR_VERSION -match '^3(\.|$)' -or $e.JAXE_FSR_PATH) {
            $sum += ', NoExcuse-SR skipped (other backend)'
        } else {
            $mode = switch ($s.NoExcuseMode) { 'Balanced' { 1 } 'Performance' { 2 } default { 0 } }
            $opti = [pscustomobject]@{ Mode = 'noexcuse'; Upscaler = 'fsr'; SrMode = $mode }
            $sum += ", NoExcuse-SR requested ($($s.NoExcuseMode))"
        }
    } elseif ($ditto) {
        # Only the upscaler needs the 3.1 interface. Leave the native frame generator independent.
        if ($s.Multiplayer -eq 'On' -or $s.Contains('_Bench') -or $e.JAXE_DRIVE_BENCH -eq '1') {
            $sum += ', DittoSR skipped (offline Play only)'
        } elseif ($opti -or $amdnr -or $e.JAXE_NATIVE_NR -or $e.JAXE_UPSCALER -ne 'fsr') {
            $sum += ', DittoSR skipped (other backend)'
        } else {
            $game['fsr_version'] = '3.1'
            $opti = [pscustomobject]@{ Mode = 'dittosr'; Upscaler = 'fsr' }
            $sum += ', DittoSR requested (check Home)'
        }
    } elseif ($lite -and $e.JAXE_UPSCALER -eq 'fsr') {
        # Existing frame generation and neural setups take priority.
        if ($opti -or $amdnr -or $s.Contains('_Bench') -or $e.JAXE_NATIVE_NR) {
            $sum += ', Lite skipped (other backend or benchmark)'
        } else {
            $opti = [pscustomobject]@{ Mode = 'lite'; Upscaler = 'fsr' }
            $sum += ', Lite requested (check Home)'
        }
    }
    if ($amdnr) {
        $nrTags = @()
        if ($amdnr.Runtime -and $amdnr.Runtime -ne 'Off') { $nrTags += ($amdnr.Runtime -replace '\s*\(.*\)$', '') }
        if ($amdnr.RayRegen -and $amdnr.RayRegen -ne 'Off') { $nrTags += ($amdnr.RayRegen -replace '\s*\(.*\)$', '') }
        if ($amdnr.Fsr4Fast -and $amdnr.Fsr4Fast -ne 'Off (Stock)') { $nrTags += "FSR4 $($amdnr.Fsr4Fast)" }
        $sum += ', AMD-NR' + $(if ($nrTags.Count) { ' (' + ($nrTags -join ', ') + ')' } else { '' })
    }
    if ($cpuPolicy -ne 'standard') { $sum += ', CPU balancing ' + $cpuPolicy }
    if ($s.Compile -eq 'Smooth') { $sum += ', smooth compiles' }
    if ($s.DebugMode -eq 'On') { $sum += ', DEBUG MODE (slower)' }
    # Multiplayer needs the rebuilt VISE core for either mod menu (Start-Game). Say why Insert/F12 do nothing.
    $menuFile = $s.Multiplayer -ne 'On' -or (Test-Path -LiteralPath (Join-Path $Root 'vise-patched\vise_core.dll'))
    $menuOff = { param($installed)
        if (!$menuFile) { ' OFF (multiplayer compatibility file is missing)' } elseif ($Menus -and !$installed) { ' OFF (setup failed)' } }
    if ($s.ModMenu -eq 'On') { $sum += ', mod menu' + (& $menuOff $Menus.Vise) }
    if ($s.Kerosene -eq 'On') { $sum += ', Kerosene' + $(if ($s.Mods -eq 'Off') { ' OFF (Mods is off)' } else { & $menuOff $Menus.Kerosene }) }
    if ($e.JAXE_ANTILAG2) { $sum += ', Anti-Lag 2' }
    elseif ($s.AntiLag -eq 'On') { $sum += ', Anti-Lag 2 OFF (it works with frame gen Off or FSR 2x only)' }
    # The launcher owns this switch. Recompute it after overrides on every launch.
    $e.Remove('JAXE_SUPPORT_PACK')
    if ($s.SupportPack -in 'Auto','Custom' -and !$oldEngine -and !$s.Contains('_Bench') -and !$script:IrradianceLimit) {
        $support = @(Get-HardwareSupport $rxAdapter $s $e)
        if ($support.Count) {
            $e.JAXE_SUPPORT_PACK = $support -join ','
            $label = 'Hardware support ({0})'
            if (Test-Path Function:\TL) { $label = TL 'pack.requested' $label }
            $sum += ', ' + ($label -f ($support -join ', '))
        }
    }
    # Run benchmark: the unattended drive bench (menus by Enter, one detached camera lap) and the
    # per-second perf log; bench-watch.ps1 closes the game at the end and scores the lap.
    if ($s.Contains('_Bench')) {
        # perflog.rs and bench-watch.ps1 share this unique suffix. Two launches
        # within a second must not share markers, CPU trials or performance rows.
        $run = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N')
        $benchDir = Join-Path $Root "logs\bench-$run"
        New-Item -ItemType Directory -Path $benchDir -ErrorAction Stop | Out-Null
        # Apply after Extra. A scored lap must never load the player's DLLs.
        if ($s._Bench -eq '1') { $e.JAXE_NO_MODS = '1' }
        # Match the detached engine path, independent of Play's lens and Extra settings.
        if ($e.JAXE_DRIVE_CAMERA -ne '0') { $e.JAXE_DOF = 'off' }
        $e.JAXE_DRIVE_BENCH = 1; $e.JAXE_DRIVE_LAPS = 1; $e.JAXE_PERF_LOG = 1
        if ($TitleId -and $DataRoot) {
            $e.JAXE_HISTORY_DIR = Join-Path $DataRoot "$TitleId\history"
            if (Test-Path -LiteralPath (Join-Path $e.JAXE_HISTORY_DIR 'next-route.txt')) {
                $e.JAXE_REPLAY_SCENE = 1
                $s._Bench = 'custom'
            }
        }
        # bench\card-times present: the card's time by program, printed with the frame lines (profiling runs; costs ~5 fps).
        if (Test-Path -LiteralPath (Join-Path $Root 'bench\card-times')) { $e.JAXE_CARD_TIMES = 1 }
        $e.JAXE_DRIVE_DIR = $benchDir; $e.JAXE_DRIVE_DONE = Join-Path $benchDir 'done.txt'
        # Always isolate the drive. Start-Game verifies a fresh copy before either child starts.
        $e.JAXE_DATA_DIR = Join-Path $Root ('bench-data\' + [guid]::NewGuid().ToString('N'))
        if ($cpuTrial -and $s._Bench -eq '1') {
            $cpuTrial | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $benchDir 'cpu-trial.json') -Encoding UTF8
        }
        $sum += ', BENCHMARK RUN'
    }
    if ($s.GraphicsDriver -eq 'RADV (Experimental)') {
        $sum += ', RADV (Experimental)'
        if (!$e.JAXE_SHADER_REPLACE) { $e.JAXE_SHADER_REPLACE = Join-Path $Bin 'shader-replace' }
        if (!$e.JAXE_SDL_PATH) { $e.JAXE_SDL_PATH = $Bin }
        if (!$e.JAXE_MNK_BINDINGS -and [IO.File]::Exists("$Bin\bindings.ini")) { $e.JAXE_MNK_BINDINGS = "$Bin\bindings.ini" }
    }
    $l = [pscustomobject]@{ Env = $e; Cmd = $cmd; Game = $game; Summary = $sum; GpuProfile = $gpuProfile; Nvidia4GB = $nv4; AutoDlss = ($up -eq 'DLSS'); Opti = $opti; AmdNr = $amdnr; Release = $release
        DriverAdapter = @{ Gpu=$rxAdapter.Gpu; IsAMD=$rxAdapter.IsAMD; DriverVersion=$rxAdapter.DriverVersion }
        FirstDred = $firstDred; CaptureOnce = $captureOnce; CpuPolicy = $cpuPolicy
        FlickerEngine = $flickerEngine; NvidiaMeshAvailable = $nvidiaMeshAvailable
        LightingAvailable = $lightingAvailable; LightingDefault = $lightingDefault; LightingConflicts = $lightingConflicts }
    Set-FrameGenKey $l
    $l
}

# ---- The three settings the launcher shares with the game's F10 menu (game key: launcher value <-> file value) ----
# Upscale quality <-> upscaler_mode, FSR version <-> fsr_version, Frame generation <-> frame_gen, Resolution <->
# resolution (except with a fixed ultrawide size), Ultrawide <-> ultrawide.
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
$LinkedRate = [ordered]@{ 'Uncapped' = '0'; '15' = '15'; '20' = '20'; '30' = '30'; '40' = '40'; '45' = '45'; '60' = '60'; '70' = '70'; '75' = '75'; '90' = '90'; '120' = '120'; '240' = '240' }
$LinkedFov = [ordered]@{ 'Default' = 'default'; '0.8' = '0.8'; '0.85' = '0.85'; '0.9' = '0.9'; '0.95' = '0.95'; '1.0' = '1.0'; '1.05' = '1.05'; '1.1' = '1.1'; '1.15' = '1.15'; '1.2' = '1.2'; '1.25' = '1.25'; '1.3' = '1.3'; '1.35' = '1.35'; '1.4' = '1.4'; '1.45' = '1.45'; '1.5' = '1.5'; '1.55' = '1.55'; '1.6' = '1.6'; '1.65' = '1.65'; '1.7' = '1.7'; '1.75' = '1.75'; '1.8' = '1.8'; '1.85' = '1.85'; '1.9' = '1.9'; '1.95' = '1.95'; '2.0' = '2.0' }
$LinkedAntiLag = [ordered]@{ 'Off' = 'off'; 'On' = 'on' }
$LinkedSharpening = @('off', '0.1', '0.2', '0.3', '0.4', '0.5', '0.6', '0.7', '0.8', '0.9', '1.0')
# F10 writes the maximum as 1. Its default is off, unlike the launcher profile.
$LinkedSharpAliases = @{ '1' = '1.0'; '0' = 'off'; '0.0' = 'off'; 'default' = 'off' }
function Get-GameResolution($res) { if ($LinkedRes.Contains("$res")) { $LinkedRes["$res"] } else { 'default' } }
function Get-GameUltrawide($v) { if ($LinkedUw.Contains("$v")) { $LinkedUw["$v"] } else { 'off' } }
function Get-GameQuality($uq) { if ($uq -eq 'Monitor') { 'default' } elseif ($LinkedQuality.Contains("$uq")) { $LinkedQuality["$uq"] } else { 'default' } }
function Get-GameFsrVersion($v) { if ($LinkedFsr.Contains("$v")) { $LinkedFsr["$v"] } else { 'default' } }
# The frame generation line from what the launch runs (after its fallbacks): XeSS 2x, FSR 2x or off; the others
# (XeSS 3x/4x, OptiScaler, ANR) are 'default', which F10 leaves as the launcher started it.
function Set-FrameGenKey($l) {
    $xe = "$($l.Env.JAXE_XESS_FG)"
    $l.Game['frame_gen'] = if (($l.Opti -and $l.Opti.Mode -notin 'lite','dittosr','noexcuse') -or $l.AmdNr) { 'default' }
        elseif ($xe -eq '2') { 'xess 2x' }
        elseif ($xe) { 'default' }
        elseif ($l.Env.JAXE_FRAME_GENERATOR -eq 'fsr' -and $l.Env.JAXE_FRAME_GENERATION -eq '2x') { 'fsr 3.1 2x' }
        elseif ($l.Env.JAXE_FRAME_GENERATION) { 'default' }
        else { 'off' }
}
# F10's changes of shared settings into the launcher's picks (see above). Returns whether one was taken.
function Sync-FromGame {
    # Never in the way of the launcher or of Play: a file being written by the game, or anything unexpected, leaves
    # the launcher's picks as they are (the next Play writes them, and the next sync tries again).
    try { Sync-FromGameNow } catch { $false }
}
function Sync-FromGameNow {
    if (-not $TitleId) { return $false }
    $dir = Join-Path $DataRoot "$TitleId"
    $file = Join-Path $dir 'settings.ini'; $wroteFile = Join-Path $dir 'launcher-wrote.ini'
    if (-not (Test-Path -LiteralPath $file) -or -not (Test-Path -LiteralPath $wroteFile)) { return $false }
    $inFile = @{}; $wrote = @{}
    foreach ($line in [IO.File]::ReadAllLines($file)) { if ($line -match '^[ \t]*(upscaler_mode|fsr_version|frame_gen|resolution|ultrawide|fov_scale|display_mode|frame_rate|anti_lag|upscaler_sharpening|lens_flare_intensity|directional_shadow_quality|rt_directional_shadows|rt_dynamic_shadows|global_illumination_quality|reflection_quality|full_size_glass|full_size_water|screen_lighting)[ \t]*=[ \t]*(.*?)[ \t]*$') { $inFile[$Matches[1]] = $Matches[2] } }
    foreach ($line in [IO.File]::ReadAllLines($wroteFile)) { if ($line -match '^(\w+)=(.*)$') { $wrote[$Matches[1]] = $Matches[2] } }
    # The launcher's picks as its window shows them (a pick changed there and not yet played counts as changed).
    if ($boxes) { try { Read-Form } catch { } }
    $now = (Get-Launch $hw $s).Game
    $flareMap = @{}
    foreach ($v in $FlareChoices) { if ($v -ne 'Profile') { $flareMap[$v] = $v } }
    $sharpMap = @{}
    foreach ($v in $LinkedSharpening) { $sharpMap[$v] = $v }
    $layerMap = @{ Profile = 'default'; off = 'off'; on = 'on' }
    $shadowMap = @{ Profile = 'default'; low = 'low'; medium = 'medium'; high = 'high' }
    $links = @(
        @{ Key = 'directional_shadow_quality'; Pick = 'D_directional_shadow_quality'; Map = $shadowMap },
        @{ Key = 'rt_directional_shadows'; Pick = 'D_rt_directional_shadows'; Map = $shadowMap },
        @{ Key = 'rt_dynamic_shadows'; Pick = 'D_rt_dynamic_shadows'; Map = $layerMap },
        @{ Key = 'global_illumination_quality'; Pick = 'D_global_illumination_quality'; Map = $shadowMap },
        @{ Key = 'reflection_quality'; Pick = 'D_reflection_quality'
           Map = @{ Profile = 'default'; low = 'low'; medium = 'medium'; high = 'high'; ultra = 'ultra' } },
        @{ Key = 'full_size_glass'; Pick = 'D_full_size_glass'; Map = $layerMap },
        @{ Key = 'full_size_water'; Pick = 'D_full_size_water'; Map = $layerMap },
        @{ Key = 'screen_lighting'; Pick = 'D_screen_lighting'
           Map = @{ Profile = 'default'; off = 'off'; low = 'low'; medium = 'medium'; high = 'high' } },
        @{ Key = 'upscaler_sharpening'; Pick = 'D_upscaler_sharpening'; Map = $sharpMap },
        @{ Key = 'lens_flare_intensity'; Pick = 'D_lens_flare_intensity'; Map = $flareMap },
        @{ Key = 'upscaler_mode'; Pick = 'UpscaleQuality'; Map = $LinkedQuality },
        @{ Key = 'fsr_version'; Pick = 'FsrVersion'; Map = $LinkedFsr },
        @{ Key = 'frame_gen'; Pick = 'FrameGen'; Map = $LinkedFrameGen },
        @{ Key = 'fov_scale'; Pick = 'CameraFov'; Map = $LinkedFov },
        @{ Key = 'resolution'; Pick = 'Resolution'; Map = $LinkedRes },
        @{ Key = 'ultrawide'; Pick = 'Ultrawide'; Map = $LinkedUw },
        @{ Key = 'display_mode'; Pick = 'Window'; Map = $LinkedDisplay },
        @{ Key = 'frame_rate'; Pick = 'FrameRate'; Map = $LinkedRate },
        @{ Key = 'anti_lag'; Pick = 'AntiLag'; Map = $LinkedAntiLag })
    $taken = $false
    $adopted = @{}
    # The single Resolution row owns both saved picks. A new launcher
    # selection wins over older F10 edits to either part of the pair.
    $displayEdited = ($wrote.ContainsKey('pick_Resolution') -and $s.Resolution -ne $wrote.pick_Resolution) -or
        ($wrote.ContainsKey('pick_Ultrawide') -and $s.Ultrawide -ne $wrote.pick_Ultrawide)
    foreach ($ln in $links) {
        $k = $ln.Key
        if ($displayEdited -and $k -in 'resolution','ultrawide') { continue }
        if (-not $inFile.ContainsKey($k) -or -not $wrote.ContainsKey($k)) { continue }
        $f10 = $inFile[$k]
        # Unchanged in game, or changed in the launcher since its last write (its pick wins at the next Play).
        # The launcher's pick is compared as it was when written when that is known (a Monitor/Profile pick can give
        # another size from run to run, which made an F10 resolution never stick: back to the monitor's 4K).
        $pk = "pick_$($ln.Pick)"
        $launcherSame = if ($wrote.ContainsKey($pk)) { "$($s[$ln.Pick])" -eq $wrote[$pk] } else { "$($now[$k])" -eq $wrote[$k] }
        if ($k -in 'directional_shadow_quality','rt_directional_shadows','rt_dynamic_shadows','global_illumination_quality' -and $wrote.ContainsKey($pk)) {
            $launcherSame = (Remove-Star $s[$ln.Pick]) -eq (Remove-Star $wrote[$pk])
        }
        # Earlier builds wrote the old profile at 50% without a pick marker.
        if ($k -eq 'lens_flare_intensity' -and !$wrote.ContainsKey($pk) -and $s[$ln.Pick] -eq 'Profile') { $launcherSame = $true }
        if ($f10 -eq $wrote[$k] -or -not $launcherSame) { continue }
        if ($k -eq 'upscaler_sharpening' -and $LinkedSharpAliases.ContainsKey($f10)) {
            $f10 = $LinkedSharpAliases[$f10]
            if ($f10 -eq $wrote[$k]) { continue }
        }
        # The FSR line sets the upscaler too: off is the game's own (Game), a version is FSR at that version.
        if ($k -eq 'fsr_version') {
            # A new upscaler or native TAA pick can leave FsrVersion unchanged.
            if (($wrote.ContainsKey('pick_Upscaler') -and $s.Upscaler -ne $wrote.pick_Upscaler) -or
                ($wrote.ContainsKey('pick_Taa') -and $s.Taa -ne $wrote.pick_Taa -and
                    $s.Taa -in 'Native TAA (no upscaler)', 'Off')) { continue }
            $picks = [ordered]@{}
            if ($f10 -eq 'off') { $picks['Upscaler'] = 'Game' }
            elseif ($f10 -eq 'default') {
                if ($s.Upscaler -in 'FSR 4.1.2 Lite (Experimental)','DittoSR (Experimental)','NoExcuse-SR','FSR 4 INT8 Exact (RX 6000/7000)','FSR 4 FP8 Exact (RX 9000)') { $picks['Upscaler'] = 'FSR' }
                $picks['FsrVersion'] = 'Auto'
            }
            elseif ($LinkedFsr.Values -contains $f10) { $picks['Upscaler'] = 'FSR'; $picks['FsrVersion'] = @($LinkedFsr.Keys | Where-Object { $LinkedFsr[$_] -eq $f10 })[0] }
            if ($picks.Upscaler -eq 'FSR' -and $s.Taa -in 'Native TAA (no upscaler)', 'Off') { $picks['Taa'] = 'Default' }
            foreach ($pk in $picks.Keys) {
                $s[$pk] = $picks[$pk]; $taken = $true
                $adopted[$k] = $f10
                $adopted["pick_$pk"] = $picks[$pk]
                if ($boxes -and $boxes.Contains($pk)) { Set-Val $pk }
            }
            continue
        }
        $pick = if ($k -eq 'resolution' -and $f10 -eq 'default') { 'Game' }
            else { @($ln.Map.Keys | Where-Object { $ln.Map[$_] -eq $f10 })[0] }
        if (-not $pick) { continue }
        if ($k -in 'screen_lighting','upscaler_sharpening','directional_shadow_quality','rt_directional_shadows','rt_dynamic_shadows','global_illumination_quality') {
            $adopted[$k] = $inFile[$k]
            $adopted["pick_$($ln.Pick)"] = $pick
        }
        $s[$ln.Pick] = $pick; $taken = $true
        if ($ln.Pick -eq 'Ultrawide' -and $boxes -and $boxes.Contains('Resolution')) { Set-Val 'Resolution' }
        elseif ($boxes -and $boxes.Contains($ln.Pick)) { Set-Val $ln.Pick }
    }
    if ($taken) {
        Save-Settings $s
        if ($adopted.Count) {
            # Remember each adopted choice for a further F10 edit before the next launch.
            $lines = [IO.File]::ReadAllLines($wroteFile) | Where-Object { !$adopted.ContainsKey(($_ -split '=', 2)[0]) }
            [IO.File]::WriteAllLines($wroteFile, [string[]](@($lines) + @(
                $adopted.Keys | ForEach-Object { "$_=$($adopted[$_])" })))
        }
        try { Show-Tier } catch { }
    }
    $taken
}

# Writes the profile's keys into the game's settings file (the engine writes the full file at its first start;
# a key missing is added under the right section). What it wrote is kept beside it (launcher-wrote.ini): a key whose
# value in the file differs from that while the launcher's own pick did not change since was changed in the game's F10
# menu, and F10's value is kept and taken into the launcher's Detail choice (it used to be written over at every Play).
# Shared with headless launches so a live F10 adjustment survives the next start.
$FlareChoices = @('Profile', '0.0', '0.05', '0.1', '0.15', '0.2', '0.25', '0.3', '0.35', '0.4', '0.45', '0.5', '0.55', '0.6', '0.65', '0.7', '0.75', '0.8', '0.85', '0.9', '0.95', '1.0')
function Set-GameSettings($game, [switch]$TuneStep, $SettingsRoot = $DataRoot, [switch]$Recovery, [switch]$PreviewOnly) {
    if ($null -eq $choices) {
        $choices = @{ D_lens_flare_intensity = $FlareChoices; D_reflection_quality = @('low','medium','high','ultra')
            D_texture_detail = @('full','1 level down','2 levels down')
            D_screen_lighting = @('off','low','medium','high')
            D_full_size_glass = @('off','on'); D_full_size_water = @('off','on') }
    }
    if (-not $TitleId) { return }
    $dir = Join-Path $SettingsRoot "$TitleId"
    $file = Join-Path $dir 'settings.ini'
    $wroteFile = Join-Path $dir 'launcher-wrote.ini'
    if ($PreviewOnly) {
        # Resolve F10 edits with the same rules as Play, without touching the form or files.
        $copy = [ordered]@{}
        foreach ($k in $s.Keys) { $copy[$k] = $s[$k] }
        $s = $copy
        $boxes = @{}
    } else {
        New-Item -ItemType Directory -Force $dir | Out-Null
    }
    if ($Recovery) {
        if ($PreviewOnly) {
            foreach ($k in @($game.Keys)) { $game[$k] = Remove-Star $game[$k] }
            return
        }
        # A fresh file every time. The engine's F10 writes stay here too.
        $lines = @('[untested]') + @($game.Keys | ForEach-Object { "$_ = $(Remove-Star $game[$_])" })
        [IO.File]::WriteAllLines((Join-Path $dir 'settings-recovery.ini'), [string[]]$lines)
        return
    }
    $text = if (Test-Path -LiteralPath $file) { [IO.File]::ReadAllText($file) } else { "[untested]`r`n" }
    $wrote = @{}
    if (Test-Path -LiteralPath $wroteFile) { foreach ($l in [IO.File]::ReadAllLines($wroteFile)) { if ($l -match '^(\w+)=(.*)$') { $wrote[$Matches[1]] = $Matches[2] } } }
    $taken = $false
    $reflectionChanged = $false
    # Treat a migrated Other stamp like the corresponding saved setting.
    if ($wrote.pick_Profile -eq 'Other') { $wrote.pick_Profile = 'Auto' }
    $samePreset = (!$wrote.ContainsKey('pick_Console') -or $wrote.pick_Console -eq $s.Console) -and
                  (!$wrote.ContainsKey('pick_Profile') -or $wrote.pick_Profile -eq $s.Profile)
    $presetValues = @{}
    $pro = $s.Console -eq 'PS5 Pro' -and !(Test-OldEngine $hw $s)
    $write = [ordered]@{}
    foreach ($k in @($game.Keys)) { $game[$k] = Remove-Star $game[$k] }
    foreach ($k in @($game.Keys)) {
        $pattern = "(?m)^[ \t]*$k[ \t]*=[ \t]*([^\r\n]*?)[ \t]*\r?$"
        $m = [regex]::Match($text, $pattern)
        $inFile = if ($m.Success) { $m.Groups[1].Value } else { $null }
        $d = "D_$k"
        # F10 defers these fields until the next start. They have no Detail
        # control to sync into, so keep valid picks in the file across Play.
        if (!$TuneStep -and $game[$k] -eq 'default' -and $inFile -and
            (($k -in 'bvh_quality','rt_local_shadows' -and $inFile -in 'low','medium','high','ultra') -or
             ($k -eq 'rt_lod_light_shadows' -and $inFile -in 'on','off'))) {
            $game[$k] = $inFile
        }
        # Clear Series X defaults on entry to Pro, but leave independent F10
        # picks alone. These settings have no corresponding Detail control.
        if ($pro -and $game[$k] -eq 'default' -and $inFile -and $inFile -ne $wrote[$k] -and
            $k -in 'bvh_quality','rt_local_shadows','rt_lod_light_shadows','local_shadow_quality','tex_lod_scale_global') {
            $game.Remove($k)
            continue
        }
        $take = $wrote.ContainsKey($k) -and $inFile -ne $wrote[$k] -and $game[$k] -eq $wrote[$k]
        # These F10 choices have no Detail control. Keep the preset value in
        # the stamp so the same edit is still recognized on subsequent plays.
        if ($take -and !$TuneStep -and $samePreset -and
            (($k -eq 'tex_lod_scale_global' -and $inFile -in 'default','0.25','0.5','0.75','1','1.5','2','4') -or
             ($k -eq 'local_shadow_quality' -and $inFile -in 'default','low','medium','high','ultra'))) {
            $presetValues[$k] = $game[$k]
            $game[$k] = $inFile
            continue
        }
        if ($k -eq 'screen_lighting') {
            # Headless Play and F10 reset follow the same precedence as Sync-FromGame.
            if ($wrote.ContainsKey("pick_$d") -and $s[$d] -ne $wrote["pick_$d"]) { $take = $false }
            if ($take -and !$TuneStep -and $inFile -eq 'default') {
                $s[$d] = 'Profile'; $game[$k] = 'off'; $taken = $true; $take = $false
                if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            }
        }
        $layer = $k -in 'full_size_glass','full_size_water'
        # Toggling memory management can change Profile between launches.
        # Preserve a new F10 pick unless the launcher pick changed.
        if ($k -eq 'texture_detail' -and $s[$d] -eq 'Profile' -and $wrote.ContainsKey($k) -and
            $wrote[$k] -in 'full','1 level down' -and $game[$k] -in 'full','1 level down') {
            $take = $inFile -ne $wrote[$k]
        }
        if (($layer -or $k -in 'reflection_quality','texture_detail','directional_shadow_quality','rt_directional_shadows','rt_dynamic_shadows','global_illumination_quality') -and $wrote.ContainsKey("pick_$d") -and (Remove-Star $s[$d]) -ne (Remove-Star $wrote["pick_$d"])) {
            $take = $false
        }
        if ($layer) {
            # An F10 reset means off. Write the resolved value back just as a Profile reset does.
            if ($inFile -eq 'default' -and $take -and !$TuneStep) {
                $s[$d] = 'Profile'; $game[$k] = 'off'; $taken = $true
                if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            }
            if ($inFile -notin 'on','off') { $take = $false }
        }
        if ($k -eq 'upscaler_sharpening' -and $null -ne $inFile -and !$TuneStep) {
            if ($wrote.ContainsKey("pick_$d")) {
                $take = $s[$d] -eq $wrote["pick_$d"] -and $inFile -ne $wrote[$k]
            }
            if ($LinkedSharpAliases.ContainsKey($inFile)) { $inFile = $LinkedSharpAliases[$inFile] }
            if ($take -and $inFile -in $LinkedSharpening -and $inFile -ne $wrote[$k]) {
                $s[$d] = $inFile; $game[$k] = $inFile; $taken = $true
                if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            }
            $write[$k] = $m.Success
            continue
        }
        if ($k -eq 'lens_flare_intensity') {
            # Keep manual values on first launch. A deliberate reset to Profile wins over F10.
            $same = if ($wrote.ContainsKey("pick_$d")) { $s[$d] -eq $wrote["pick_$d"] }
                else { $s[$d] -eq 'Profile' -or $game[$k] -eq $wrote[$k] }
            $take = $same -and $inFile -ne $wrote[$k] -and $inFile -ne 'Profile'
        }
        if (-not $TuneStep -and $null -ne $inFile -and $take -and $s.Contains($d) -and $choices.ContainsKey($d) -and @($choices[$d] | Where-Object { (Remove-Star $_) -eq $inFile }).Count -gt 0) {
            $s[$d] = @($choices[$d] | Where-Object { (Remove-Star $_) -eq $inFile })[0]; $game[$k] = $inFile; $taken = $true
            if ($k -eq 'reflection_quality') { $reflectionChanged = $true }
            if ($boxes -and $boxes.Contains($d)) { Set-Val $d }
            continue
        }
        $write[$k] = $m.Success
    }
    # F10 may have changed both reflection quality and GI. Resolve the pair
    # before writing either derived value, regardless of key order.
    if ($pro -and $s.D_reflection_quality -eq 'Profile' -and $game.reflection_quality -eq 'ultra' -and
        $game.global_illumination_quality -in 'low','medium') {
        # A GI edit alone must also release automatic full-size reflections.
        $game.reflection_quality = 'default'
        $reflectionChanged = $true
    }
    if ($reflectionChanged -and $game.Contains('full_size_reflections')) {
        Set-ReflectionSettings $game $s (!$pro -and (Get-Profile $hw $s) -eq 'Low end')
    }
    foreach ($k in $write.Keys) {
        if ($write[$k]) { $text = [regex]::Replace($text, "(?m)^[ \t]*$k[ \t]*=[^\r\n]*", "$k = $($game[$k])") }
        else { $text = $text.TrimEnd() + "`r`n$k = $($game[$k])`r`n" }
    }
    if ($PreviewOnly) { return }
    if ($taken) { Save-Settings $s }
    # A moment's lock by another program (an antivirus scan, an editor) is waited out rather than ending Play.
    for ($try = 1; $try -le 5; $try++) {
        try {
            [IO.File]::WriteAllText($file, $text)
            # Unsupported engines leave both the saved setting and its ownership alone.
            $flareStamp = if ($game.Contains('lens_flare_intensity')) { "pick_D_lens_flare_intensity=$($s.D_lens_flare_intensity)" }
                else { foreach ($k in 'lens_flare_intensity','pick_D_lens_flare_intensity') { if ($wrote.ContainsKey($k)) { "$k=$($wrote[$k])" } } }
            $gameStamp = foreach ($k in $game.Keys) {
                if ($presetValues.ContainsKey($k)) { "$k=$($presetValues[$k])" } else { "$k=$($game[$k])" }
            }
            [IO.File]::WriteAllLines($wroteFile, [string[]](@($flareStamp | Where-Object { $_ }) + @($gameStamp) +
                @('Console', 'Profile', 'UpscaleQuality', 'FsrVersion', 'Upscaler', 'Taa', 'FrameGen', 'Resolution', 'Ultrawide', 'CameraFov', 'Window', 'FrameRate', 'AntiLag', 'D_upscaler_sharpening', 'D_texture_detail', 'D_reflection_quality', 'D_full_size_glass', 'D_full_size_water', 'D_screen_lighting', 'D_directional_shadow_quality', 'D_rt_directional_shadows', 'D_rt_dynamic_shadows', 'D_global_illumination_quality' | ForEach-Object { "pick_$_=$($s[$_])" })))
            break
        } catch { if ($try -eq 5) { throw }; Start-Sleep -Milliseconds 200 }
    }
}

function Test-Ready($s) {
    if (-not (Test-Path -LiteralPath $Exe)) { Show-Msg "bin\jaxe.exe is missing from $Root.`nExtract the release zip again (some antivirus tools quarantine it)." 'OK' 'Error' | Out-Null; return $false }
    if (-not $s.GameDir -or -not (Set-Title $s.GameDir) -or -not [IO.File]::Exists([IO.Path]::Combine($s.GameDir, $GameExeName))) { Show-Msg "Pick the game folder first (the one with MicrosoftGame.Config and the game's .exe)." 'OK' 'Warning' | Out-Null; return $false }
    # The short-lived hardware probe uses the same executable as the game.
    $running = @(Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue |
        Where-Object { $_.Id -ne $script:barPid })
    if ($running) {
        if ((Show-Msg "The game is already running (it may still be starting, or be stuck with no window).`n`nEnd it and start again?" 'YesNo' 'Question') -ne 'Yes') { return $false }
        # A forced restart is intentional, including when a UI event runs during the wait.
        $script:restartPids = @($running.Id)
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
    Remove-BundledScripts
}
# The VISE scripts older releases shipped in vise-scripts\ (Autosave, EarnedIt, Nap Mod) are no longer part of Jaxe. A
# copy in bin\scripts goes only while it is still the shipped file: what the player changed or added stays.
function Remove-BundledScripts {
    $from = Join-Path $Root 'vise-scripts'
    if (!(Test-Path -LiteralPath $from -PathType Container)) { return }
    foreach ($f in @(Get-ChildItem -LiteralPath $from -Recurse -File -ErrorAction SilentlyContinue)) {
        $rel = $f.FullName.Substring($from.Length).TrimStart('\')
        if ($rel -notmatch '^(autosave\.luau|hotel_dialog\.luau|earnedit\.luau|earnedit_(icons|sounds)\\.+|lib\\earnedit_\w+\.luau)$') { continue }
        $copy = Join-Path $Bin "scripts\$rel"
        if ((Test-Path -LiteralPath $copy) -and (Get-Sha256 $copy) -eq (Get-Sha256 $f.FullName)) {
            Remove-Item -LiteralPath $copy -Force -ErrorAction SilentlyContinue
            # Still in use: the shipped file stays too, so the next start finds both again.
            if (Test-Path -LiteralPath $copy) { continue }
        }
        Remove-Item -LiteralPath $f.FullName -Force -ErrorAction SilentlyContinue
    }
}

# VISE (MIT; github.com/letilav0/VISE): the mod menu (Insert) and a script extender for Luau mods. Fetched once
# from its release (pinned, hash-checked) into vise\, not shipped. Both drivers share the xinput1_4.dll proxy in bin\.
# Deploy it only while the option is on. The VISE keyboard layer (vise-mnk) and sample plugin stay out (Jaxe maps
# the keyboard). Luau mods go in bin\scripts (Tools > Open VISE Scripts Folder). Measured: no frame-time spikes where
# the menu it replaced had them.
# The Play click runs on the window's own thread, so every network step of it runs in a background runspace that the
# window waits for while it keeps painting, for a set time at most; a fetch that fails, or runs out of time, leaves the
# installed copy in use, and a new copy only takes the place of vise\ whole, after it is checked.
$ViseUrl = 'https://github.com/letilav0/VISE/releases/download/v1.2.1/VISE-Runner-Bundle-1.2.1-windows-x64.zip'
$ViseSha = 'B874DC72A866B4664751E998F58DC87A9CF3FDD95AFE233F6984E1F7F20348AA'
$ViseDir = Join-Path $Root 'vise'
$ViseRepo = 'letilav0/VISE'
# VISE releases held back, and the release used in their place: 0.7.0 drops the pause map to 1-4 fps (letilav0/VISE#304,
# players' reports 12-17; turning the menu off fixed it). Take a release off this list once a fixed one is out.
$ViseHeldBack = @('v0.7.0')
$ViseHoldUrl = $ViseUrl
$ViseHoldSha = $ViseSha
# What a copy of VISE needs to be one (the proxy, its core and its menu), and the hours between two looks for a newer one.
$ViseNeed = @('xinput1_4.dll', 'vise_core.dll', 'plugins\vise-menu.asi')
$ViseCheckHours = 6
$script:viseNote = ''

# Runs $work in a background runspace and waits for its last output for $limitS seconds at most, while the window keeps
# painting (the Play button is off meanwhile, so the click cannot come twice). $null when it failed or ran out of time.
function Invoke-Background([scriptblock]$work, [object[]]$workArgs, [int]$limitS, [switch]$DelayBusy, [string[]]$Functions) {
    $ps = $null
    # Nothing is started from a window that is closing (a second wait of one Play, after the first was given up),
    # or while shaders compile (its end would also turn Play back on).
    if ($script:closing -or $script:compiling) { return $null }
    $busy = ($script:play -and $script:play.Enabled)
    $alreadyWaiting = $script:f -and $script:f.UseWaitCursor
    $script:bgBusy = $true
    # The window's parts are off while it waits, the window itself is not (it can be moved and closed): a tool or the
    # benchmark clicked meanwhile ran on the settings of the Play that waits (the benchmark wrote its own into them).
    $off = @()
    try {
        if ($busy) { $script:play.Enabled = $false }
        if ($script:f) {
            $off = @($script:f.Controls | Where-Object { $_.Enabled })
            foreach ($c in $off) { $c.Enabled = $false }
            # Short local checks should not flash a working card. Block clicks on
            # the page immediately, then show the usual card only for a long wait.
            if ($DelayBusy -and $uiBusy -and !$alreadyWaiting) { $uiBusy.Opacity = 0; $uiBusy.Visibility = 'Visible' }
            elseif (!$alreadyWaiting) { $script:f.UseWaitCursor = $true }
        }
        $ps = [powershell]::Create()
        # Import only the requested launcher helpers. All data goes through AddArgument.
        foreach ($fn in $Functions) {
            $definition = (Get-Command $fn -CommandType Function -ErrorAction Stop).Definition
            [void]$ps.AddScript("function $fn { $definition }").AddStatement()
        }
        [void]$ps.AddScript($work)
        foreach ($a in $workArgs) { [void]$ps.AddArgument($a) }
        $async = $ps.BeginInvoke()
        $t0 = Get-Date
        while (-not $async.IsCompleted) {
            # Out of time, or the window was closed meanwhile (its closing runs in DoEvents below): the work is given up.
            if ($script:closing -or ((Get-Date) - $t0).TotalSeconds -gt $limitS) { [void]$ps.BeginStop($null, $null); $ps = $null; return $null }
            if ($DelayBusy -and $uiBusy -and $uiBusy.Opacity -eq 0 -and ((Get-Date) - $t0).TotalMilliseconds -gt 400) {
                $uiBusy.Opacity = 1; $script:f.UseWaitCursor = $true
            }
            [Windows.Forms.Application]::DoEvents()
            [void]$async.AsyncWaitHandle.WaitOne(15)
        }
        @($ps.EndInvoke($async)) | Select-Object -Last 1
    } catch { $null }
    finally {
        if ($ps) { try { $ps.Dispose() } catch { } }
        if ($script:f -and !$alreadyWaiting) { $script:f.UseWaitCursor = $false }
        if ($DelayBusy -and $uiBusy) { $uiBusy.Opacity = 1 }
        foreach ($c in $off) { try { $c.Enabled = $true } catch { } }
        if ($busy) { $script:play.Enabled = $true }
        $script:bgBusy = $false
    }
}
# Zips are unpacked with .NET's ZipFile, not Expand-Archive: loading that module looks for its texts in the Windows
# display language and reports a missing file on every non-English Windows; with ErrorActionPreference Stop (the
# background jobs) the module then does not load at all, so VISE, updates and the rest could not be unpacked.
# What the background runspace does for a pinned download: the zip at $Url, checked against $Sha, unpacked into $Tmp\x.
# The unpacked folder, or $null.
$PinnedFetch = {
    param($Url, $Sha, $Tmp, $Timeout = 110)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        New-Item -ItemType Directory -Force $Tmp | Out-Null
        $zip = Join-Path $Tmp 'p.zip'
        $h = @{ 'User-Agent' = 'jaxe-launcher' }
        if ($Url -match '/releases/assets/\d+$') { $h['Accept'] = 'application/octet-stream' }  # a release asset by its id
        Invoke-WebRequest $Url -OutFile $zip -UseBasicParsing -Headers $h -TimeoutSec $Timeout
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $Sha) { return $null }
        Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory($zip, (Join-Path $Tmp 'x'))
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
            # The API allows 60 asks an hour per address (every check of the launcher counts): when it says no, the
            # latest-release page's redirect names the tag and the files come from their plain download links.
            $r = try { Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest" -Headers $h -TimeoutSec 15 } catch {
                $q = [Net.WebRequest]::Create("https://github.com/$Repo/releases/latest"); $q.AllowAutoRedirect = $false; $q.UserAgent = 'jaxe-launcher'; $q.Timeout = 15000
                $rs = $q.GetResponse(); $t = ("$($rs.Headers['Location'])" -split '/')[-1]; $rs.Close()
                if ($t -notmatch '^v(\d+(\.\d+)+)$') { throw "no latest release found ($($_.Exception.Message))" }
                $base = "https://github.com/$Repo/releases/download/$t"
                $zn = "VISE-Runner-Bundle-$($Matches[1])-windows-x64.zip"
                [pscustomobject]@{ tag_name = $t; assets = @(
                    [pscustomobject]@{ name = $zn; browser_download_url = "$base/$zn" },
                    [pscustomobject]@{ name = 'SHA256SUMS.txt'; browser_download_url = "$base/SHA256SUMS.txt" }) }
            }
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
        Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory($zip, (Join-Path $Tmp 'x'))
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
        if (-not (Test-ViseTree $new)) { throw 'the copy is not whole (an antivirus tool?)' }
        $had = Test-Path -LiteralPath $ViseDir
        if ($had) { [IO.Directory]::Move($ViseDir, $old) }
        try { [IO.Directory]::Move($new, $ViseDir) }
        catch { if ($had -and -not (Test-Path -LiteralPath $ViseDir)) { [IO.Directory]::Move($old, $ViseDir) }; throw }
        # Retire matching loaders only after the swap succeeds, while we can
        # still identify the previous version even on the first launcher run.
        if ($had) { Remove-ViseLoaders $old }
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
    if ($null -ne $have -and $have -notin $ViseHeldBack -and (Test-Path -LiteralPath $stamp) -and (((Get-Date).ToUniversalTime() - (Get-Item -LiteralPath $stamp).LastWriteTimeUtc).TotalHours -lt $ViseCheckHours)) {
        $script:viseNote += '; newer release looked for less than ' + $ViseCheckHours + ' h ago'
        return
    }
    $tmp = Join-Path $env:TEMP "jaxe-vise-$(Get-Random)"
    try {
        # A newer VISE is not worth a long wait (the installed one is used): 45 s at most, the window answering meanwhile.
        # A held-back release installed or newest: the pinned good one instead (into its own folder under $tmp).
        $hold = Join-Path $tmp 'hold'
        $r = if ($have -in $ViseHeldBack) {
            Invoke-Background $ViseFetch @($null, $null, $hold, $ViseHoldUrl, $ViseHoldSha) 45
        } else {
            Invoke-Background $ViseFetch @($ViseRepo, $have, $tmp, $null, $null) 45
        }
        if ($r -and $r.State -eq 'new' -and $r.Tag -in $ViseHeldBack) {
            $r = if ($have -and $have -notin $ViseHeldBack) { [pscustomobject]@{ State = 'current'; Tag = $have } }
                 else { Invoke-Background $ViseFetch @($null, $null, $hold, $ViseHoldUrl, $ViseHoldSha) 45 }
            $script:viseNote += '; newest release held back (pause map slowdown)'
        }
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
# Tools > Update VISE: looks for a newer VISE now (not after the 6 h wait), held-back releases stay out.
function Update-ViseNow {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update VISE.' 'OK' 'Warning' | Out-Null; return }
    Remove-Item -LiteralPath (Join-Path $ViseDir 'checked.txt') -Force -ErrorAction SilentlyContinue
    $script:viseChecked = $false
    if (-not (Get-Vise)) { Show-Msg "VISE could not be updated: $($script:viseWhy)" 'OK' 'Warning' | Out-Null; return }
    if ($s.ModMenu -eq 'On' -and -not (Set-Vise $true)) {
        $message = if ($script:viseConflict) { $script:viseWhy } else { "VISE could not be updated: $($script:viseWhy)" }
        Show-Msg $message 'OK' 'Warning' | Out-Null
        return
    }
    if ($script:uiReadyForMsg) { Update-ViseMenuLabel }
    Show-Msg "$($script:viseNote)." | Out-Null
}
# VISE stores the menu key beside vise-menu.asi, independently of the downloaded bundle.
# Modern profiles use ui.toggle_vk. Older profiles put the same setting at the root.
function Read-ViseMenuProfile($path) {
    if (-not [IO.File]::Exists($path)) { return }
    $file = [IO.FileInfo]::new($path)
    if ($file.Length -gt 512KB -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Unsupported menu profile' }
    $text = [IO.File]::ReadAllText($path, [Text.UTF8Encoding]::new($false, $true))
    if ($text -notmatch '^\s*\{') { throw 'Invalid menu profile' }
    $profileData = ConvertFrom-Json -InputObject $text -ErrorAction Stop
    $nested = $null -ne $profileData.PSObject.Properties['ui']
    $ui = if ($nested) { $profileData.ui } else { $profileData }
    if ($ui -isnot [Management.Automation.PSCustomObject]) { throw 'Invalid menu settings' }
    # Only migrate the exact file written by the previous launcher. A richer
    # profile can contain an intentional F5 binding and must stay byte-for-byte intact.
    [pscustomobject]@{ Text = $text; Nested = $nested; Toggle = $ui.PSObject.Properties['toggle_vk']
        OldDefault = $text -ceq '{"ui":{"toggle_vk":116}}' }
}

function Get-ViseMenuKey([switch]$ForLog) {
    try { $menu = Read-ViseMenuProfile (Join-Path $Bin 'plugins\vise-menu-settings.json') }
    catch { if ($ForLog) { return 'unknown' } else { return 'Insert' } }
    # Before Play, preview the migration. The run log must describe what survived the write.
    if (!$ForLog -and (!$menu.Toggle -or $menu.OldDefault)) { return 'Insert' }
    $vk = $menu.Toggle.Value
    if (($vk -isnot [int] -and $vk -isnot [long]) -or $vk -lt 1 -or $vk -gt 254) {
        if ($ForLog) { return 'unknown' }
        return 'Insert'
    }
    $name = @{ '45'='Insert'; '115'='F4'; '116'='F5'; '119'='F8'; '120'='F9'; '36'='Home' }[[string]$vk]
    if ($name) { return $name }

    $saved = if ($vk -eq 117) { 'F6' } else { "VK $vk" }
    # VISE's sanitize_menu_settings resets all other keys to Insert in these releases.
    # Preserve the profile and let unknown versions keep displaying the saved binding.
    try {
        $tag = [IO.FileInfo]::new((Join-Path $ViseDir 'version.txt'))
        if ($tag.Exists -and $tag.Length -le 128 -and !($tag.Attributes -band [IO.FileAttributes]::ReparsePoint) -and
            [IO.File]::ReadAllText($tag.FullName).Trim() -in 'v0.9.0','v0.9.1') {
            if ($ForLog) { return "Insert (saved $saved)" }
            return 'Insert'
        }
    } catch { Write-Verbose 'Could not read the VISE release tag.' }
    $saved
}

function Initialize-ViseMenuKey {
    $path = Join-Path $Bin 'plugins\vise-menu-settings.json'
    $tmp = "$path.$([guid]::NewGuid().ToString('N')).tmp"
    try {
        $menu = Read-ViseMenuProfile $path
        if ($menu.Toggle -and !$menu.OldDefault) { return }
        $text = '{"ui":{"toggle_vk":45}}' # VK_INSERT
        if ($menu -and !$menu.OldDefault) {
            # Insert just the missing property. Re-serializing the whole profile can change
            # bookmarks, large IDs and nested plugin settings on Windows PowerShell.
            $pattern = if ($menu.Nested) { '"ui"\s*:\s*\{' } else { '^\s*\{' }
            $start = [regex]::Match($menu.Text, $pattern)
            if (!$start.Success) { throw 'Missing menu settings object' }
            $at = $start.Index + $start.Length
            $field = '"toggle_vk":45'
            if ($menu.Text.Substring($at) -notmatch '^\s*\}') { $field += ',' }
            $text = $menu.Text.Insert($at, $field)
            $check = ConvertFrom-Json -InputObject $text -ErrorAction Stop
            $key = if ($menu.Nested) { $check.ui.toggle_vk } else { $check.toggle_vk }
            if ($key -ne 45 -or [Text.Encoding]::UTF8.GetByteCount($text) -gt 512KB) { throw 'Invalid menu settings' }
        }
        [IO.File]::WriteAllText($tmp, $text, [Text.UTF8Encoding]::new($false))
        if (!$menu) {
            [IO.File]::Move($tmp, $path)
        } elseif ([IO.File]::ReadAllText($path) -ceq $menu.Text) {
            [IO.File]::Replace($tmp, $path, [Management.Automation.Language.NullString]::Value)
        }
    } catch {
        # A locked or malformed profile must never block Play.
        $script:viseNote += '; menu key left unchanged (check vise-menu-settings.json)'
    } finally {
        if ([IO.File]::Exists($tmp)) { Remove-Item -LiteralPath $tmp -Force -ErrorAction SilentlyContinue }
    }
}

function Set-StoryQuicksave($vars, $settings, $viseOn) {
    # Only allow this launch to opt in. An advanced override must never enable
    # the mod in multiplayer, in a benchmark or while Tune drives the game.
    $optOut = $vars.Contains('JAXE_QUICKSAVE') -and $vars.JAXE_QUICKSAVE -ne '1'
    $vars.Remove('JAXE_QUICKSAVE')
    if ($optOut -or $settings.Mods -ne 'On' -or $settings.Multiplayer -eq 'On' -or
        $settings.Contains('_Bench') -or $vars.JAXE_INPUT_SCRIPT -or $vars.JAXE_DRIVE_BENCH -eq '1' -or
        $vars.JAXE_NO_MODS -eq '1' -or ![IO.File]::Exists("$Root\mods\quicksave.dll")) { return }
    if ($viseOn) {
        try {
            # Read back the deployed key. A locked profile may still use F5.
            $menu = Read-ViseMenuProfile (Join-Path $Bin 'plugins\vise-menu-settings.json')
            $key = $menu.Toggle.Value
            if (($key -isnot [int] -and $key -isnot [long]) -or $key -lt 1 -or $key -gt 254 -or $key -in 116,117) { return }
        } catch { return }
    }
    $vars.JAXE_QUICKSAVE = '1'
}

# Both names can belong to another mod. Verify each file independently,
# including after a failed copy. A matching core says nothing about the proxy.
function Test-ViseLoader($name, $hash, $bundle) {
    if (!$hash) { return $false }
    if ($script:viseLoaderHashes -and $hash -eq $script:viseLoaderHashes[$name]) { return $true }
    if ($hash -eq (Get-Sha256 (Join-Path $bundle $name))) { return $true }
    $name -eq 'vise_core.dll' -and $hash -eq (Get-Sha256 (Join-Path $Root 'vise-patched\vise_core.dll'))
}
function Remove-ViseLoaders($bundle) {
    foreach ($name in 'xinput1_4.dll','vise_core.dll') {
        $path = Join-Path $Bin $name
        try {
            if (![IO.File]::Exists($path) -or ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint)) { continue }
            if (Test-ViseLoader $name (Get-Sha256 $path) $bundle) { [IO.File]::Delete($path) }
        } catch {
            $script:viseRemoveFailed = $true
            $script:viseNote += "; could not verify or remove $name"
        }
    }
}

function Set-Vise($on, [switch]$Multiplayer) {
    $script:viseRemoveFailed = $false
    $script:activeViseVersion = $null
    $script:activeViseLuau = $false
    $script:viseConflict = $null
    if ($on -and (Get-Vise)) {
        # Check both slots before installing anything. Play can run before the GUI
        # and its translation table exist when launched from the command line.
        $loaders = @{}
        foreach ($name in 'xinput1_4.dll','vise_core.dll') {
            $path = Join-Path $Bin $name
            try {
                if (!(Test-Path -LiteralPath $path)) { continue }
                if ([IO.File]::GetAttributes($path) -band [IO.FileAttributes]::ReparsePoint) { throw 'link' }
                $hash = Get-Sha256 $path
                if (!(Test-ViseLoader $name $hash $ViseDir)) { throw 'unknown file' }
                $loaders[$name] = $hash
            } catch {
                $warning = 'VISE was skipped. Jaxe could not verify bin\{0} and left it unchanged. If it belongs to another mod, turn off VISE or move the file outside bin before using VISE.'
                if ($script:i18n) { $warning = TL 'msg.viseConflict' $warning }
                $script:viseWhy = $warning -f $name
                $script:viseConflict = $name
                Remove-ViseLoaders $ViseDir
                return $false
            }
        }
        # Every file that is VISE's own is copied with its failure kept (a file the previous game still holds, or one an
        # antivirus tool took out, used to stay behind silently: an old core with a new menu, or a proxy with no core).
        $bad = @()
        $luau = $false
        New-Item -ItemType Directory -Force (Join-Path $Bin 'plugins'), (Join-Path $Bin 'scripts') | Out-Null
        $bv = try { (Get-Content -LiteralPath (Join-Path $ViseDir 'vise-bundle.json') -Raw | ConvertFrom-Json -ErrorAction Stop).version } catch { '' }
        # An unrelated patch sitting on disk cannot protect the core we actually deploy.
        $patchedCore = Join-Path $Root 'vise-patched\vise_core.dll'
        $usePatch = $bv -eq '0.4.0' -and [IO.File]::Exists($patchedCore)
        if ($Multiplayer -and !$usePatch) {
            Remove-ViseLoaders $ViseDir
            $script:viseWhy = 'this VISE version has no matching multiplayer patch. Turn off Multiplayer to use the menu.'
            if ($script:i18n) { $script:viseWhy = TL 'msg.visePatchMismatch' $script:viseWhy }
            $script:viseNote += '; skipped for multiplayer'
            return $false
        }
        # A previous update may have left an older, unversioned menu in vise-patched.
        $patchedMenu = Join-Path $Root 'vise-patched\vise-menu-0.6.0.asi'
        $copies = @(@('xinput1_4.dll', ''), @('vise_core.dll', ''), @('ViceHook.dll', ''), @('vise-bundle.json', ''), @('vise-luau.asi', 'plugins'), @('vise-menu.asi', 'plugins'), @('vise-vfs.asi', 'plugins'))
        foreach ($c in $copies) {
            $sub = $c[1]
            $from = if ($sub) { Join-Path (Join-Path $ViseDir $sub) $c[0] } else { Join-Path $ViseDir $c[0] }
            # Keep each override paired with its own bundle. Otherwise use the upstream plugin.
            if ($c[0] -eq 'vise-menu.asi' -and $bv -eq '0.6.0' -and (Test-Path -LiteralPath $patchedMenu -PathType Leaf)) {
                $from = $patchedMenu
            }
            if ($c[0] -eq 'vise_core.dll' -and $usePatch) { $from = $patchedCore }
            $to = if ($sub) { Join-Path (Join-Path $Bin $sub) $c[0] } else { Join-Path $Bin $c[0] }
            # A required file can disappear after Get-Vise checked the bundle.
            if (-not (Test-Path -LiteralPath $from -PathType Leaf)) {
                $relative = if ($sub) { Join-Path $sub $c[0] } else { $c[0] }
                if ($relative -in $ViseNeed) { $bad += "$relative (missing)" }
                continue
            }
            try {
                $hash = Get-Sha256 $from
                if (!$hash) { throw 'source unavailable' }
                $loader = $c[0] -in 'xinput1_4.dll','vise_core.dll'
                if ($loader) {
                    $previous = $loaders[$c[0]]
                    if ($hash -ne $previous) {
                        # Only a known loader (e.g. the unpatched core) can be replaced.
                        # Never overwrite a file that arrived after the check.
                        if ($previous -and $previous -eq (Get-Sha256 $to)) { [IO.File]::Delete($to) }
                        [IO.File]::Copy($from, $to)
                    }
                } elseif ($hash -ne (Get-Sha256 $to)) { Copy-Item -LiteralPath $from $to -Force -ErrorAction Stop }
                if ($hash -ne (Get-Sha256 $to)) { throw 'differs after the copy' }
                if ($loader) { $loaders[$c[0]] = $hash }
                if ($c[0] -eq 'vise-luau.asi') { $luau = $true }
            } catch {
                # Keep the error on one line for Save Logs and omit local installation paths.
                $reason = $_.Exception.GetBaseException().Message.Replace($from, $c[0]).Replace($to, $c[0]).Replace($Root, '<jaxe>') -replace '[\r\n]+', ' '
                $bad += "$($c[0]) ($reason)"
            }
        }
        # Keep only verified hashes. A rollback or later repair in this session
        # can still recognize the loaders if a source file has since disappeared.
        $script:viseLoaderHashes = $loaders
        if ($bad.Count) {
            Remove-ViseLoaders $ViseDir
            $script:viseWhy = "could not copy or verify these files in bin\: $($bad -join '; ')"
            $script:viseNote += "; not used: $($script:viseWhy)"
            return $false
        }
        try { $script:activeViseVersion = [version]$bv } catch { $script:activeViseVersion = $null }
        $script:activeViseLuau = $luau
        Initialize-ViseMenuKey
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'vise.ini'))) { Copy-Item -LiteralPath (Join-Path $ViseDir 'vise.ini') $Bin -ErrorAction SilentlyContinue }
        foreach ($d in 'profiles', 'licenses') { & robocopy (Join-Path $ViseDir $d) (Join-Path $Bin $d) /E /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null }
        # The menu's language packs (VISE 0.7+); the player's own edits there are kept.
        if (Test-Path -LiteralPath (Join-Path $ViseDir 'plugins\locales')) { & robocopy (Join-Path $ViseDir 'plugins\locales') (Join-Path $Bin 'plugins\locales') /E /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null }
        # Its scripts (not the examples): the player's own in bin\scripts are never overwritten.
        # Not its sample trainer (F4-F11 and Page Up/Down quick actions: F10 teleported to the waypoint) or the reminder (a log line a second).
        & robocopy (Join-Path $ViseDir 'scripts') (Join-Path $Bin 'scripts') /E /XD examples /XF vise_trainer.luau reminder.luau /XC /XN /XO /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
        foreach ($old in 'vise_trainer.luau', 'reminder.luau') { Remove-Item -LiteralPath (Join-Path $Bin "scripts\$old") -Force -ErrorAction SilentlyContinue }
        # Ensure VISE's overlay and Luau script watcher are enabled unless the player set them explicitly. A vise.ini
        # that cannot be read or written (held by an antivirus tool, say) is left as it is: it must not end the Play click.
        $viseIni = Join-Path $Bin 'vise.ini'
        if (Test-Path -LiteralPath $viseIni) {
            try {
                $iniText = [IO.File]::ReadAllText($viseIni)
                $changedIni = $false
                foreach ($pair in @(@('enable_overlay', 'true'), @('enable_luau_watch', 'true'), @('max_scripts', '64'))) {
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
    # Off or unavailable. Leave unrecognized files, settings and scripts alone.
    Remove-ViseLoaders $ViseDir
    $false
}
# One line for the run's settings file: which VISE the game was started with (its release, and the first digits of the
# hash of the core and the menu in bin\), and what the launcher's check for a newer one found.
function Get-ViseInfo($deployed) {
    # (a file that cannot be read, one the previous game or an antivirus tool holds, is said, not thrown: this line is
    # made while the game is being started)
    $h = { param($p) try { $x = Get-Sha256 $p; if ($x) { $x.Substring(0, 12) } else { 'missing' } } catch { 'unreadable' } }
    $status = if ($deployed) { "menu key: $(Get-ViseMenuKey -ForLog)" }
        elseif ($script:viseConflict) { "conflict in bin\$($script:viseConflict); deployment failed" }
        else { 'deployment failed' }
    "vise: $($script:viseNote); $status; in bin\: vise_core.dll $(& $h (Join-Path $Bin 'vise_core.dll')), vise-menu.asi $(& $h (Join-Path $Bin 'plugins\vise-menu.asi')); its own log is bin\vise.log"
}

# sixm (GPL-3.0; github.com/traidy2222/sixm): online multiplayer with servers and a server browser (F7). It replaces
# the old built-in co-op. Fetched on first use into sixm\, not shipped: its standalone package's mods tree (a host DLL
# the mods folder loader loads, which loads mods\sixm\*.dll), with sixm.dll from its newest release. In mods\ only
# while the option is on. sixm updates itself in game (F8, update now); Tools > Update Multiplayer fetches the newest.
# jaxe ships its own FasterMP (sixm's new name) build: story mode players near each other share traffic, people and
# police. Its sixm.dll and sixm_host.dll ride on every jaxe release; the in-game self-update is off in that build.
$SixmRepo = 'JaxeMaster/Jaxe'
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
                # The API's 60 asks an hour per address run out (every launcher check counts): then the latest release,
                # by its page's redirect, with the files' plain download links (each still checked by SHA256SUMS.txt).
                $rels = try {
                    $all = Invoke-RestMethod "https://api.github.com/repos/$SixmRepo/releases?per_page=40" -Headers $h -TimeoutSec 20
                    @($all | Where-Object { -not $_.prerelease -and -not $_.draft })
                } catch {
                    $q = [Net.WebRequest]::Create("https://github.com/$SixmRepo/releases/latest"); $q.AllowAutoRedirect = $false; $q.UserAgent = 'jaxe-launcher'; $q.Timeout = 20000
                    $rs = $q.GetResponse(); $t = ("$($rs.Headers['Location'])" -split '/')[-1]; $rs.Close()
                    if ($t -notmatch '^v\d{4}\.') { throw "no latest release found ($($_.Exception.Message))" }
                    $base = "https://github.com/$SixmRepo/releases/download/$t"
                    @([pscustomobject]@{ tag_name = $t; assets = @('sixm.dll', 'sixm_host.dll', 'SHA256SUMS.txt' | ForEach-Object { [pscustomobject]@{ name = $_; browser_download_url = "$base/$_" } }) })
                }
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
            } catch { "error: $($_.Exception.GetBaseException().Message)" }
        } @($SixmRepo, $have, $haveTag, $tmp) 360
        if ($got -eq 'current') { return $true }
        if (-not $got -or "$got".StartsWith('error:')) { $script:sixmWhy = if ($got) { "$got".Substring(6).Trim() } else { 'no answer in time' }; return $have }
        $x = Join-Path $tmp 'mods'
        foreach ($f in $SixmNeed) { if (-not (Test-Path -LiteralPath (Join-Path $x $f))) { throw "the download has no $f" } }
        $to = Join-Path $SixmDir 'mods'
        if (Test-Path -LiteralPath $to) { Remove-Item -LiteralPath $to -Recurse -Force }
        New-Item -ItemType Directory -Force $SixmDir | Out-Null
        Copy-Item -LiteralPath $x $to -Recurse -Force
        Set-Content -LiteralPath (Join-Path $SixmDir 'version.txt') $got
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
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update multiplayer.' 'OK' 'Warning' | Out-Null; return }
    $script:sixmWhy = ''
    $ok = Get-Sixm $true
    $v = "$(Get-Content -LiteralPath (Join-Path $SixmDir 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
    if (-not $ok) { Show-Msg "Multiplayer (FasterMP) could not be downloaded ($(if ($script:sixmWhy) { $script:sixmWhy } else { 'offline?' })). Try again later." 'OK' 'Warning' | Out-Null; return }
    if ($script:sixmWhy) { Show-Msg "The newest multiplayer (FasterMP) could not be downloaded ($($script:sixmWhy)); $v stays. Try again later." 'OK' 'Warning' | Out-Null; return }
    $live = Join-Path $Root 'mods\sixm\sixm.dll'
    if (Test-Path -LiteralPath $live) { Copy-Item -LiteralPath (Join-Path $SixmDir 'mods\sixm\sixm.dll') $live -Force -ErrorAction SilentlyContinue }
    if ($s.Multiplayer -eq 'On') { [void](Set-Sixm $true) }
    Show-Msg "Multiplayer (FasterMP) updated to $v." | Out-Null
}
# The official sixm/FasterMP from before jaxe shipped its own build (cached tag is upstream's, e.g. p11.197, not a jaxe
# release's v20xx...) can't join servers running jaxe's build: removed at the first start after updating. Only its DLLs
# and the download cache go; its settings and logs stay. Get-Sixm fetches jaxe's build on the next Play.
function Remove-OldSixm {
    $tag = "$(Get-Content -LiteralPath (Join-Path $SixmDir 'version.txt') -Raw -ErrorAction SilentlyContinue)".Trim()
    $live = Join-Path $Root 'mods\sixm\sixm.dll'
    if ($tag -match '^v\d{4}\.' -or (-not $tag -and -not (Test-Path -LiteralPath $live))) { return }
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { return }
    foreach ($p in (Join-Path $SixmDir 'mods'), (Join-Path $SixmDir 'version.txt'), $live, (Join-Path $Root 'mods\sixm_host.dll')) {
        if (Test-Path -LiteralPath $p) { Remove-Item -LiteralPath $p -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
try { Remove-OldSixm } catch { }

# ACDevkit/Kerosene (MIT). Only the managed channel uses our matching F12 build.
# Keep the caches separate even when both channels currently have the same tag.
$KeroseneTag = 'v0.15.0-alpha'
$KeroseneUrl = 'https://api.github.com/repos/ACDevkit/Kerosene/releases/assets/939492447'
$KeroseneSha = '480609EB6048BFA68319C38ED4B0310E8FF0346D68AE27D82520BC67FB3F90BC'
$KeroseneDir = Join-Path $Root 'kerosene'
# Publish the host and its companion together. Stage both copies before touching either live file.
function Install-PackageFiles([string]$destination, [string[]]$sources) {
    $stage = Join-Path $destination ('.jaxe-package-' + [guid]::NewGuid().ToString('N'))
    $saved = [Collections.Generic.Stack[string]]::new()
    $written = [Collections.Generic.Stack[string]]::new()
    $clean = $false
    try {
        [void][IO.Directory]::CreateDirectory("$stage\old")
        foreach ($source in $sources) {
            $name = [IO.Path]::GetFileName($source)
            [IO.File]::Copy($source, "$stage\$name")
        }
        foreach ($source in $sources) {
            $name = [IO.Path]::GetFileName($source)
            $target = Join-Path $destination $name
            if ([IO.File]::Exists($target)) {
                [IO.File]::Move($target, "$stage\old\$name")
                $saved.Push($name)
            }
            [IO.File]::Move("$stage\$name", $target)
            $written.Push($name)
        }
        $clean = $true
    } catch {
        # If rollback itself is blocked, leave the original files in the recovery folder.
        foreach ($name in $written) { [IO.File]::Delete("$destination\$name") }
        foreach ($name in $saved) { [IO.File]::Move("$stage\old\$name", "$destination\$name") }
        $clean = $true
        throw
    } finally {
        if ($clean) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
function Test-KeroseneTree($dir) {
    [IO.File]::Exists("$dir\mods\ViceHook.dll") -and [IO.File]::Exists("$dir\mods\Kerosene.asi") -and
        [IO.Directory]::Exists("$dir\mods\Kerosene")
}
function Get-KeroseneVersion($path) {
    try {
        $v = [Diagnostics.FileVersionInfo]::GetVersionInfo($path).ProductVersion
        if ($v -match '^\d+\.\d+\.\d+(-[a-z0-9.]+)?$') { return "v$v" }
    } catch { }
}
function Get-KeroseneRelease {
    $rel = Invoke-Background {
        $ProgressPreference = 'SilentlyContinue'
        Invoke-RestMethod 'https://api.github.com/repos/ACDevkit/Kerosene/releases/latest' -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 15
    } @() 20
    # Other variants have a different host. Only use GitHub's ID and SHA-256 for this exact archive.
    if (!$rel -or $rel.tag_name -notmatch '^v(\d+\.\d+\.\d+(-[a-z0-9.]+)?)$') { return }
    $name = "Kerosene-$($Matches[1])-larp.zip"
    $files = @($rel.assets | Where-Object { $_.name -ceq $name })
    if ($files.Count -ne 1 -or $files[0].id -notmatch '^\d+$' -or $files[0].digest -notmatch '^sha256:([a-f0-9]{64})$') { return }
    @{ Tag = $rel.tag_name; Sha = $Matches[1]; Url = "https://api.github.com/repos/ACDevkit/Kerosene/releases/assets/$($files[0].id)" }
}
function Get-Kerosene([bool]$fresh = $false, [bool]$upstream = ($s.KeroseneChannel -eq 'Latest upstream'), $release = $null) {
    $dir = if ($upstream) { "$KeroseneDir.upstream" } else { $KeroseneDir }
    $old = "$dir.old"
    if (![IO.Directory]::Exists($dir) -and (Test-KeroseneTree $old)) {
        try { [IO.Directory]::Move($old, $dir) } catch { return $false }
    }
    $have = Test-KeroseneTree $dir
    $installed = "$(Get-Content -LiteralPath "$dir\version.txt" -Raw -ErrorAction SilentlyContinue)".Trim()
    $tag, $url, $sha = $KeroseneTag, $KeroseneUrl, $KeroseneSha
    if ($upstream) {
        if (!$fresh) {
            $checked = [IO.File]::GetLastWriteTimeUtc("$dir\checked.txt")
            if ($have -and $checked -gt [datetime]::UtcNow.AddHours(-6)) { return $true }
            $release = Get-KeroseneRelease
            if ($have) { try { [IO.File]::WriteAllText("$dir\checked.txt", $installed) } catch { } }
        }
        if (!$release) { return (!$fresh -and $have) }
        $tag, $url, $sha = $release.Tag, $release.Url, $release.Sha
    }
    if (!$fresh -and $have -and $installed -eq $tag) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-kerosene-$(Get-Random)"
    $new = "$dir.new-$([guid]::NewGuid())"
    try {
        $x = Invoke-Background $PinnedFetch @($url, $sha, $tmp, 300) 310
        # Play may use a complete older copy offline. Tools must report a failed refresh.
        if (!$x -or !(Test-KeroseneTree $x) -or (Get-KeroseneVersion "$x\mods\Kerosene.asi") -ne $tag) { return (!$fresh -and $have) }
        [void][IO.Directory]::CreateDirectory($new)
        Copy-Item -LiteralPath (Join-Path $x 'mods') $new -Recurse -Force -ErrorAction Stop
        Set-Content -LiteralPath (Join-Path $new 'version.txt') $tag -ErrorAction Stop
        if ($upstream) { [IO.File]::WriteAllText("$new\checked.txt", $tag) }
        if (!(Test-KeroseneTree $new)) { return (!$fresh -and $have) }
        $had = [IO.Directory]::Exists($dir)
        if ($had) {
            if ([IO.Directory]::Exists($old)) { $old = "$new.previous" }
            [IO.Directory]::Move($dir, $old)
        }
        try { [IO.Directory]::Move($new, $dir) }
        catch {
            if ($had -and ![IO.Directory]::Exists($dir)) { [IO.Directory]::Move($old, $dir) }
            throw
        }
        if ($had) { Remove-Item -LiteralPath $old -Recurse -Force -ErrorAction SilentlyContinue }
        $true
    } catch { !$fresh -and (Test-KeroseneTree $dir) }
    finally {
        foreach ($d in $tmp, $new) { if (Test-Path -LiteralPath $d) { Remove-Item -LiteralPath $d -Recurse -Force -ErrorAction SilentlyContinue } }
    }
}
function Set-Kerosene($on, [bool]$upstream = ($s.KeroseneChannel -eq 'Latest upstream'), [switch]$Prepared) {
    $mods = Join-Path $Root 'mods'
    if ($on) {
        if (!$Prepared -and !(Get-Kerosene -upstream $upstream)) { return $false }
        $dir = if ($upstream) { "$KeroseneDir.upstream" } else { $KeroseneDir }
        $menu = "$dir\mods\Kerosene.asi"
        $patched = Join-Path $Root 'kerosene-patched\Kerosene.asi'
        # Launcher-only updates can leave an older patch or an older offline cache.
        if (!$upstream -and (Get-KeroseneVersion $patched) -eq $KeroseneTag -and
            (Get-KeroseneVersion $menu) -eq $KeroseneTag) { $menu = $patched }
        try {
            [void][IO.Directory]::CreateDirectory($mods)
            & robocopy (Join-Path $dir 'mods\Kerosene') (Join-Path $mods 'Kerosene') /E /XF settings.ini /NFL /NDL /NJH /NJS /NP /R:1 /W:1 | Out-Null
            if ($LASTEXITCODE -ge 8) { return $false }
            Install-PackageFiles $mods @("$dir\mods\ViceHook.dll", $menu)
            return $true
        } catch { return $false }
    }
    # Off: host and menu go, so nothing of it loads; its settings in mods\Kerosene stay.
    foreach ($f in 'ViceHook.dll', 'Kerosene.asi') { Remove-Item -LiteralPath (Join-Path $mods $f) -Force -ErrorAction SilentlyContinue }
    $false
}
function Update-Kerosene([switch]$Rollback) {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) {
        Show-Msg (TL 'pkg.menuBusy' 'Close the game first, then update Kerosene.') 'OK' 'Warning' | Out-Null
        return
    }
    $upstream = !$Rollback -and $s.KeroseneChannel -eq 'Latest upstream'
    $release = if (!$Rollback) { Get-KeroseneRelease }
    if ($script:closing) { return }
    $available = if ($release) { $release.Tag } else { TL 'pkg.unknown' 'Unavailable' }
    $installed = Get-KeroseneVersion "$Root\mods\Kerosene.asi"
    if (!$installed) {
        $dir = if ($upstream) { "$KeroseneDir.upstream" } else { $KeroseneDir }
        if (Test-KeroseneTree $dir) { $installed = Get-KeroseneVersion "$dir\mods\Kerosene.asi" }
    }
    if (!$installed) { $installed = TL 'pkg.inactive' 'Inactive or unknown' }
    $tag = if ($upstream) { $available } else { $KeroseneTag }
    if ($Rollback) {
        $prompt = (TL 'pkg.menuRestore' 'Switch to Jaxe managed Kerosene {0} and stop automatic upstream updates?') -f $tag
    } else {
        $prompt = (TL 'pkg.menuVersions' "Kerosene installed: {0}`nJaxe managed: {1}`nLatest upstream: {2}") -f $installed, $KeroseneTag, $available
        if ($upstream -and !$release) {
            Show-Msg ($prompt + "`n`n" + (TL 'pkg.menuUnavailable' 'Could not verify an upstream package. Try again later or restore Jaxe managed.')) 'OK' 'Warning' | Out-Null
            return
        }
        $prompt += "`n`n" + ((TL 'pkg.menuForce' 'Download and reinstall {0} ({1}) now?') -f $tag, (TL "opt.$($s.KeroseneChannel)" $s.KeroseneChannel))
    }
    if ((Show-Msg $prompt 'YesNo' 'Question') -ne 'Yes') { return }
    if (!(Get-Kerosene (!$Rollback) $upstream $release) -or
        ($Rollback -and (Get-KeroseneVersion "$KeroseneDir\mods\Kerosene.asi") -ne $KeroseneTag)) {
        Show-Msg ((TL 'pkg.menuFailed' 'Could not download or install Kerosene {0}. Check your connection and folder permissions, then retry Update Kerosene.') -f $tag) 'OK' 'Warning' | Out-Null
        return
    }
    $activate = $s.Kerosene -eq 'On' -and $s.Mods -ne 'Off' -and
        ($s.Multiplayer -ne 'On' -or [IO.File]::Exists("$Root\vise-patched\vise_core.dll"))
    if ($script:closing) { return }
    if ($activate -and !(Set-Kerosene $true $upstream -Prepared)) {
        Show-Msg (TL 'pkg.menuLocked' 'Kerosene downloaded but could not be activated. Close programs using the mods folder and retry Update Kerosene.') 'OK' 'Warning' | Out-Null
        return
    }
    if ($Rollback) {
        $s.KeroseneChannel = 'Jaxe managed'
        Set-Val 'KeroseneChannel'
        Save-Settings $s
    }
    Show-Msg ((TL 'pkg.menuReady' 'Kerosene {0} is installed and checked.') -f $tag) | Out-Null
}

. "$PSScriptRoot\launcher\mod-catalog.ps1"
. "$PSScriptRoot\launcher\noexcuse-fg.ps1"

# DirectX 12 Agility SDK runtime (Microsoft, redistributable) in bin\D3D12. jaxe.exe names the one version it runs with
# (its D3D12SDKVersion export): another D3D12Core.dll there gives no device at all, so the files are kept at exactly
# that version. Each start checks them and fetches that package from nuget.org (hash checked) when missing or not it;
# Tools > Update DirectX does the same on demand. Each jaxe update moves the exe and this pin to the newest SDK.
$AgilityVer = '1.621.0'
$AgilitySha = '560FB6B1904812529FB505A71840674EC1F34BBE48FBA47729170370CDAF0141'
function Test-Agility([string]$dir = "$Bin\D3D12") {
    foreach ($file in 'D3D12Core.dll','d3d12SDKLayers.dll') {
        $path = Join-Path $dir $file
        if (![IO.File]::Exists($path) -or !"$((Get-Item -LiteralPath $path -ErrorAction SilentlyContinue).VersionInfo.FileVersion)".StartsWith("$AgilityVer.")) { return $false }
    }
    $true
}
function Get-Agility([bool]$force = $false) {
    if (-not $force -and (Test-Agility)) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-agility-$(Get-Random)"
    try {
        $x = Invoke-Background $PinnedFetch @("https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/$AgilityVer/microsoft.direct3d.d3d12.$AgilityVer.nupkg", $AgilitySha, $tmp) 120
        if (!$x) { return $false }
        $src = Join-Path $x 'build\native\bin\x64'
        if (!(Test-Agility $src)) { return $false }
        Install-PackageFiles "$Bin\D3D12" @("$src\D3D12Core.dll", "$src\d3d12SDKLayers.dll")
        Test-Agility
    } catch { $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}
function Update-Agility {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then update DirectX.' 'OK' 'Warning' | Out-Null; return }
    if (Get-Agility $true) { Show-Msg ((TL 'pkg.sdkReady' 'DirectX 12 Agility SDK {0} is installed and checked (the version this jaxe build runs with).') -f $AgilityVer) | Out-Null }
    else { Show-Msg ((TL 'pkg.sdkFailed' 'Could not download or install DirectX 12 Agility SDK {0}. Check your connection, close programs using the D3D12 folder and retry Update DirectX.') -f $AgilityVer) 'OK' 'Warning' | Out-Null }
}

# OptiScaler (GPL-3.0, nightly, shipped in optiscaler\): drives (a) OptiFG -> XeFG with XeLL low latency and MFG
# Unlocker (3x/4x on any card) and (b) Apex ANR FG V.B20 via FGInput=nvngxfg + FGNvngxReplacement. Loaded as
# winmm.dll beside the exe only while an OptiScaler pick is on; its ini is written each start with no GPU spoofing
# (spoofed, the layer would take an AMD card for another and drop its AMD crash fixes).
# A player's own OptiScaler (its ini in bin\ without the launcher's mark) mostly broke XeSS and the upscalers through
# its defaults: GPU spoofing on (the layer then took the AMD card for another and dropped its AMD fixes) and XeSS
# looked for in bin\ instead of bin\xess\. Repaired at each start unless System > Repair own OptiScaler is Off; the
# player's ini is kept once as OptiScaler.ini.before-jaxe. Returns what was changed ('' when nothing).
function Repair-OwnOptiScaler {
    $ini = Join-Path $Bin 'OptiScaler.ini'
    if ($s.FixOwnOpti -eq 'Off' -or -not (Test-Path -LiteralPath $ini) -or (Test-Path -LiteralPath (Join-Path $Bin 'OptiScaler.jaxe'))) { return '' }
    $set = @{
        'Spoofing' = @{ Dxgi = 'false'; StreamlineSpoofing = 'false' }
    }
    if (Test-Path -LiteralPath (Join-Path $Bin 'xess\libxess.dll')) { $set['Libraries'] = @{ XeSSPath = 'xess\libxess.dll' } }
    $section = ''; $changed = @()
    $lines = @(Get-Content -LiteralPath $ini)
    $out = foreach ($line in $lines) {
        if ($line -match '^\[(\w+)\]') { $section = $Matches[1] }
        elseif ($line -match '^(\w+)\s*=\s*(.*)$' -and $set.ContainsKey($section) -and $set[$section].ContainsKey($Matches[1])) {
            $want = $set[$section][$Matches[1]]
            if ($Matches[2].Trim() -ne $want) { $changed += "$($Matches[1])=$want"; $line = "$($Matches[1])=$want" }
        }
        $line
    }
    if (-not $changed.Count) { return '' }
    $bak = "$ini.before-jaxe"
    if (-not (Test-Path -LiteralPath $bak)) { Copy-Item -LiteralPath $ini $bak -Force }
    Set-Content -LiteralPath $ini -Value $out -Encoding ASCII
    $changed -join ', '
}
# Ask Windows about this exact file only after a persistent lock.
function Get-OptiFileUsers($path) {
    try {
        if (-not ('JaxeFileUsers' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class JaxeFileUsers {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct ProcessInfo {
        public int Pid;
        public System.Runtime.InteropServices.ComTypes.FILETIME Started;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string Name;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string Service;
        public uint Type, Status, Session;
        public int Restartable;
    }

    [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
    static extern int RmStartSession(out uint session, uint flags, StringBuilder key);
    [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
    static extern int RmRegisterResources(uint session, uint count, string[] paths,
        uint apps, IntPtr processes, uint services, IntPtr names);
    [DllImport("rstrtmgr.dll")]
    static extern int RmGetList(uint session, out uint needed, ref uint count,
        [Out] ProcessInfo[] users, ref uint reasons);
    [DllImport("rstrtmgr.dll")]
    static extern int RmEndSession(uint session);

    public static ProcessInfo[] Find(string path) {
        uint session, needed, count = 4, reasons = 0;
        if (RmStartSession(out session, 0, new StringBuilder(33)) != 0) return null;
        try {
            if (RmRegisterResources(session, 1, new[] { path }, 0, IntPtr.Zero, 0, IntPtr.Zero) != 0) return null;
            var users = new ProcessInfo[count];
            int result = RmGetList(session, out needed, ref count, users, ref reasons);
            if (result == 234) { // ERROR_MORE_DATA
                count = needed;
                users = new ProcessInfo[count];
                result = RmGetList(session, out needed, ref count, users, ref reasons);
            }
            if (result != 0) return null;
            Array.Resize(ref users, (int)count);
            return users;
        } finally { RmEndSession(session); }
    }
}
'@
        }
        foreach ($app in [JaxeFileUsers]::Find($path)) {
            "$($app.Name) (PID $($app.Pid))"
        }
    } catch { return }
}
function Update-OptiFile($path, $source, [switch]$SyncTime) {
    $retries = 0
    while ($true) {
        try {
            if ($source) {
                # A loaded DLL can still be readable. Leave identical files in place.
                if (Test-Path -LiteralPath $path -PathType Leaf) {
                    # Open directly so Windows PowerShell 5.1 preserves the sharing error.
                    $stream = [IO.File]::OpenRead($path)
                    try { $installed = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
                    finally { $stream.Dispose() }
                    if ($installed -and $installed -eq (Get-Sha256 $source)) {
                        # The companion DLL fast path compares timestamps. Avoid hashing an
                        # unchanged copy again on every Play after a package refresh.
                        if ($SyncTime) {
                            try { [IO.File]::SetLastWriteTimeUtc($path, [IO.File]::GetLastWriteTimeUtc($source)) } catch { }
                        }
                        return
                    }
                }
                Copy-Item -LiteralPath $source -Destination $path -Force -ErrorAction Stop
            } elseif (Test-Path -LiteralPath $path) {
                Remove-Item -LiteralPath $path -Force -ErrorAction Stop
            }
            return
        } catch [IO.IOException] {
            $err = $_.Exception.GetBaseException()
            if (($err.HResult -band 0xffff) -notin 32, 33) { throw }
            if ($retries -lt 3) {
                $retries++
                Start-Sleep -Milliseconds 200
                continue
            }
            $busy = if ($source -and $err.Message.Contains($source)) { $source } else { $path }
            $users = (Get-OptiFileUsers $busy) -join ', '
            $detail = if ($users) { "`n`nUsing this file: $users" } else { '' }
            $answer = Show-Msg "OptiScaler setup paused because a file is in use.`n`n$busy$detail`n`nClose the app using the file, then choose Retry. Cancel stops this launch." 'RetryCancel' 'Warning'
            if ($answer -ne 'Retry') { throw [OperationCanceledException]::new() }
            $retries = 0
        }
    }
}
# Whether a player's own OptiScaler.ini makes frames itself: [FrameGen] with an input other than auto/nofg and not
# Enabled=false (OptiScaler's defaults: no frame generation). An own OptiScaler kept only for AMD-NR or an upscaler
# then leaves the launcher's frame generation on (players: external AMD-NR worked, but FG was always turned off).
function Test-OwnOptiFg($ini) {
    $sec = ''; $v = @{}
    try { foreach ($line in (Get-Content -LiteralPath $ini -ErrorAction Stop)) {
        if ($line -match '^\s*\[(.+?)\]') { $sec = $Matches[1]; continue }
        if ($sec -eq 'FrameGen' -and $line -match '^\s*(Enabled|FGInput|FGOutput)\s*=\s*([^;\s]*)') { $v[$Matches[1]] = $Matches[2].ToLower() }
    } } catch { return $true }
    if ($v['Enabled'] -eq 'false') { return $false }
    if ("$($v['FGInput'])" -in '', 'auto', 'nofg') { return $false }
    "$($v['FGOutput'])" -ne 'nofg'
}
# Vancete/DittoSR v0.7.1, DittoSR.zip, build/amd_fidelityfx_dx12.dll. Installed separately.
$DittoSrHash = '9D422A80EAC355E638AD35A0D8FD499B590D1BF05D6190ED8FFCFDFE415489A2'
# Original AMD 4.1.2.4555, required by both optional Radeon upscalers.
$StockFsr412Hash = 'aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace'
# External OptiScaler provider. The player supplies the plugin and the generated cache.
$NoExcuseHash = 'B22F6AFF0A370F847CB22D3E88DDAEE53E2DA3DD6BC376647398EDAA15D9A339'
function Test-NoExcuseFiles($folder, $mode) {
    $stream = $null
    try {
        $proxy = 'amd_fidelityfx_upscaler_dx12.dll'
        $shared = Join-Path $env:LOCALAPPDATA 'FSR412_RDNA3_Opt'
        $core = "$folder\amd_fidelityfx_upscaler_dx12_orig.dll"
        $cache = "$folder\fsr412_rdna3_opt.bin"
        if (![IO.File]::Exists($core) -or ![IO.File]::Exists($cache)) {
            $dir = Get-Item -LiteralPath $shared -Force -ErrorAction Stop
            if (!$dir.PSIsContainer -or $dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
        }
        if (![IO.File]::Exists($core)) { $core = "$shared\fsr412_core.dll" }
        if (![IO.File]::Exists($cache)) { $cache = "$shared\fsr412_rdna3_opt.bin" }
        # A local backup has priority over the shared core, even with the .old suffix.
        if (Test-Path -LiteralPath "$folder\$proxy.old") { return $false }
        $files = @(Get-ChildItem -LiteralPath $folder -Force -ErrorAction Stop)
        foreach ($file in $files) {
            if ($file.Attributes -band [IO.FileAttributes]::ReparsePoint -or $file.PSIsContainer -or
                ($file.Extension -eq '.dll' -and $file.Name -notin $proxy,'amd_fidelityfx_upscaler_dx12_orig.dll')) { return $false }
        }
        foreach ($path in "$folder\$proxy",$core,$cache) {
            $entry = Get-Item -LiteralPath $path -Force -ErrorAction Stop
            if ($entry.PSIsContainer -or $entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
        }
        if ((Get-Sha256 "$folder\$proxy") -ne $NoExcuseHash -or (Get-Sha256 $core) -ne $StockFsr412Hash -or
            (Get-Sha256 "$Bin\fsr\$proxy") -ne $StockFsr412Hash) { return $false }
        # An absent mode silently falls back inside the plugin. Check the v2 cache index before selection.
        $stream = [IO.File]::OpenRead($cache)
        $reader = [IO.BinaryReader]::new($stream)
        if ($reader.ReadUInt32() -ne 0x33523446 -or $reader.ReadUInt32() -ne 2) { return $false }
        $count = $reader.ReadUInt32()
        if (!$count -or $count -gt 1024) { return $false }
        $end = 16 + 88 * $count
        $available = @{}
        for ($i = 0; $i -lt $count; $i++) {
            $stream.Position = 28 + 88 * $i
            $length = $reader.ReadUInt32()
            $start = $reader.ReadUInt32()
            $flags = $reader.ReadUInt32()
            if (!$length -or $length -gt 16MB -or $start -lt $end -or [long]$start + $length -gt $stream.Length) { return $false }
            $variant = if ($flags -band 128) { 2 } elseif ($flags -band 8) { 1 } else { 0 }
            $available[$variant] = $true
        }
        return ($available[0] -and $available[$mode])
    } catch { return $false }
    finally { if ($stream) { $stream.Dispose() } }
}

function Test-CustomFsrProvider($template, $provider = 'DittoSR', $mode = 0) {
    try {
        # A partial or older OptiScaler template must not silently select another upscaler.
        $keys = @{}
        $section = ''
        foreach ($line in [IO.File]::ReadAllLines($template)) {
            if ($line -match '^\[(\w+)\]') { $section = $Matches[1] }
            elseif ($line -match '^(\w+)=') { $keys["$section.$($Matches[1])"] = $true }
        }
        foreach ($key in 'Upscalers.Dx12Upscaler','Libraries.OptiDllPath','Inputs.EnableFfxInputs','Inputs.UseFfxInputs',
                'FrameGen.Enabled','FrameGen.FGInput','FrameGen.FGOutput','Plugins.LoadAsiPlugins') {
            if (!$keys[$key]) { return $false }
        }
        $folder = $Bin
        if ($provider -eq 'NoExcuse-FG') {
            return $keys['FSRFG.Provider'] -and (Test-NoExcuseFg $mode)
        }
        foreach ($part in 'OptiScaler','custom',$provider,'ffx') {
            $folder = Join-Path $folder $part
            $dir = Get-Item -LiteralPath $folder -Force -ErrorAction Stop
            if (!$dir.PSIsContainer -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
        }
        if ($provider -eq 'NoExcuse-SR') { return (Test-NoExcuseFiles $folder $mode) }
        # Only the single reviewed DittoSR provider is allowed here.
        $files = @(Get-ChildItem -LiteralPath $folder -Filter '*.dll' -Force -ErrorAction Stop)
        if ($files.Count -ne 1 -or $files[0].Name -ne 'amd_fidelityfx_dx12.dll' -or $files[0].PSIsContainer -or
            ($files[0].Attributes -band [IO.FileAttributes]::ReparsePoint)) { return $false }
        return $DittoSrHash -and (Get-Sha256 $files[0].FullName) -eq $DittoSrHash
    } catch { return $false }
}
function Set-OptiScaler($opti) {
    $src = Join-Path $Root 'optiscaler'
    $dll = Join-Path $Bin 'winmm.dll'
    $ini = Join-Path $Bin 'OptiScaler.ini'
    $mark = Join-Path $Bin 'OptiScaler.jaxe'
    # A pick of ours over the player's own OptiScaler (no mark: not written by the launcher) is refused: theirs stays.
    if ($opti -and (Test-Path -LiteralPath $ini) -and -not (Test-Path -LiteralPath $mark)) {
        $script:OwnOpti = $true
        $script:OwnOptiFg = Test-OwnOptiFg $ini
        if ($script:OwnOptiFg) {
            Show-Msg "Your own OptiScaler is installed in bin\ (winmm.dll and OptiScaler.ini) and makes frames itself. The launcher leaves it as it is, so the launcher's frame generation is off this time: your OptiScaler's own menu (Insert) sets it. Remove your files (winmm.dll, OptiScaler.ini) to use the launcher's picks instead." 'OK' 'Information' | Out-Null
        }
        return $false
    }
    if ($opti.Mode -in 'dittosr','noexcuse','noexcuse-fg') {
        $provider = switch ($opti.Mode) { 'noexcuse' { 'NoExcuse-SR' } 'noexcuse-fg' { 'NoExcuse-FG' } default { 'DittoSR' } }
        # Do not replace a manual proxy or edited configuration. Only retire a known managed slot.
        if (Test-Path -LiteralPath $mark) {
            $stamp = [string](Get-Content -LiteralPath $mark -TotalCount 1)
            if ($stamp -notmatch '^([a-f0-9]{64})(?:\|(winmm|dxgi|d3d12|winhttp|version)\.dll)?$' -or
                (Get-Sha256 $ini) -ne $Matches[1]) {
                $script:OwnOpti = $true
                $script:OwnOptiFg = Test-OwnOptiFg $ini
                return $false
            }
            if ($Matches[2] -and $Matches[2] -ne 'winmm') { [void](Set-OptiScaler $null) }
        }
        if ((Test-Path -LiteralPath $dll) -and !(Test-Path -LiteralPath $mark)) {
            $script:OwnOpti = $true
            return $false
        }
        $mode = if ($opti.Mode -eq 'noexcuse-fg') { $opti.Gen } else { $opti.SrMode }
        if (!(Test-CustomFsrProvider (Join-Path $src 'OptiScaler.ini') $provider $mode)) { $opti = $null }
    } elseif ($opti.Mode -eq 'lite') {
        $template = Join-Path $src 'OptiScaler.ini'
        if ((Test-Path -LiteralPath $dll) -and !(Test-Path -LiteralPath $mark)) { return $false }
        # Older templates cannot request Lite. Fall through to managed cleanup.
        if (![IO.File]::Exists($template) -or
            !(Select-String -LiteralPath $template -Pattern '^Fsr4Model=' -Quiet) -or
            !(Select-String -LiteralPath $template -Pattern '^Fsr4GpuSupport=' -Quiet)) { $opti = $null }
    }
    if ($opti -and (Test-Path -LiteralPath (Join-Path $src 'OptiScaler.dll'))) {
        Update-OptiFile $dll (Join-Path $src 'OptiScaler.dll')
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
        # Use Home for OptiScaler. VISE defaults to Insert.
        $set['Menu'] = @{ ShortcutKey = '0x24' }
        if ($opti.Mode -in 'lite','dittosr','noexcuse') {
            if ($opti.Mode -in 'dittosr','noexcuse') {
                $set['Upscalers']['Dx12Upscaler'] = $provider
                $set['Libraries']['OptiDllPath'] = 'OptiScaler'
            } else {
                # OptiScaler numbers the capability override and model separately.
                $set['FSR'] = @{ UpscalerIndex = '0'; Fsr4GpuSupport = '4'; Fsr4Model = '3' }
            }
            $set['Inputs'] = @{ EnableFfxInputs = 'true'; UseFfxInputs = 'true'; EnableDlssInputs = 'false'; EnableXeSSInputs = 'false' }
            $set['FrameGen'] = @{ Enabled = 'false'; FGInput = 'nofg'; FGOutput = 'nofg' }
            $set['Plugins'] = @{ LoadAsiPlugins = 'false' }
        } elseif ($opti.Mode -eq 'noexcuse-fg') {
            $set['Libraries']['OptiDllPath'] = 'OptiScaler'
            $set['FrameGen'] = @{ Enabled = 'true'; FGInput = 'fsrfg'; FGOutput = 'fsrfg'; DisableHudless = 'false' }
            $set['FSRFG'] = @{ Provider = 'NoExcuse-FG' }
            $set['Inputs'] = @{ EnableFfxInputs = 'true'; UseFfxInputs = 'true' }
            $set['Plugins'] = @{ LoadAsiPlugins = 'false' }
        } elseif ($opti.Mode -eq 'anr') {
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
                $to = Join-Path $own $f
                if ([IO.File]::Exists($from) -and (![IO.File]::Exists($to) -or
                    [IO.File]::GetLastWriteTimeUtc($from) -ne [IO.File]::GetLastWriteTimeUtc($to))) {
                    Update-OptiFile $to $from -SyncTime
                }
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
        if ($opti.Mode -eq 'noexcuse') {
            $out += @('', '[Plugin.NoExcuse-SR]', "SrMode=$($opti.SrMode)")
        }
        Set-Content -LiteralPath $ini -Value $out -Encoding ASCII
        # What the launcher wrote, so that only that is taken away again below.
        Set-Content -LiteralPath $mark -Value (Get-FileHash -LiteralPath $ini).Hash -Encoding ASCII
        return $true
    }
    # Only what the launcher wrote goes: its mark names the ini it wrote, unchanged since. A winmm.dll / OptiScaler.ini
    # the player installed for their own OptiScaler setup stays, also where it is the same OptiScaler build as ours
    # (the bytes alone took a manual install away at every start: players' own XeFG multi-frame setups).
    if ((Test-Path -LiteralPath $mark) -and (Test-Path -LiteralPath $ini)) {
        $mLine = [string](Get-Content -LiteralPath $mark -TotalCount 1)
        $mParts = $mLine -split '\|', 2
        $mHash = $mParts[0].Trim()
        $mProxy = if ($mParts.Count -gt 1 -and $mParts[1].Trim()) { Join-Path $Bin $mParts[1].Trim() } else { $dll }
        if ((Get-FileHash -LiteralPath $ini).Hash -eq $mHash) {
            foreach ($f in $mProxy, $ini) { if (Test-Path -LiteralPath $f) { Update-OptiFile $f } }
        }
    }
    if (Test-Path -LiteralPath $mark) { Remove-Item -LiteralPath $mark -Force }
    $false
}

# AMD-NR Suite (3zwr1/AMD-NR---OptiScaler, GPL-3.0 + MIT components, Alpha0.3.5.8.32):
# Downloaded on demand into amdnr\ (not shipped in the release zip so the archive stays small):
# - AMDNR-v0.3.5.8.32.zip (430 MB): OptiScaler AMD-NR build, 6x XeFG MFG, FSR-RR 4.1.2, FSR 4 Fast Exact/Lossy, dlssnr-amd
# - AMDNR-Mochi-0.1.1-component.zip (121 MB): Mochi Direct D3D12 ACO neural rendering runtime (MochizukiNrRuntime.dll)
# - AMDNR-Launcher-0.3.5.144.exe (76 MB): optional official AMDNR Launcher (local NR model extractor, Anywhere & Desktop NR)
# VGLALALA/vodka-rdna v1.4.2 ABI 2, kept separate from the AMD-NR proxy and shaders.
$NativeNrVer = '1.4.2'
$NativeNrUrl = 'https://git.gtahub.st/github/VGLALALA--vodka-rdna/releases/download/v1.4.2/vodka-nr-win64.zip'
$NativeNrSha = '80D6C7E83BE50C2E1344A1A900407667E34902FA1B38AF4E2B0B23E7FE3428A8'
$NativeNrDllSha = '1E33EE940B99813D2D5749AF0D3095300B45666B810E378F3F5F5AB2C4378C94'
$NativeNrExtractorSha = '63B978B7B5776E930FF71FED3262E56B314A42A6EF4EEBAB5D07ED8509142F6F'
$AmdNrVer = '0.3.5.8.32'
$AmdNrUrl = 'https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-v0.3.5.8.32.zip'
$AmdNrSha = '007CDF3CE4054096EC39B918C8A1EBD6C798757D0F5EBEB74FF8D55D621A5B6F'
$AmdNrMochiVer = '0.1.1'
$AmdNrMochiUrl = 'https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-Mochi-0.1.1-component.zip'
$AmdNrMochiSha = '60649599EA2CF897E217B961668D3C129A54A87D6688CE14EE1952C9143E04AE'
# model-tools\dlssnr_extract_model.exe from that exact component and the two inputs it supports.
$AmdNrExtractorSha = '4FD57201C4E2A86555B82A7D023F554085C0EBAEA3A54E0406B6102B9CBDFBCF'
$AmdNrInputSha = @(
    '2BC19BC09A7B89DD44F73E2AC0108FCC586E2154BDD0830F242F4F040E28789F' # 310.9.16
    'E16BCF15E16E13F527491CDF7845B2FE6521A738D8F7C9C721866A8496E1FC8E' # 310.8.0
)
$AmdNrLauncherVer = '0.3.5.144'
$AmdNrLauncherUrl = 'https://github.com/3zwr1/AMD-NR---OptiScaler/releases/download/Alpha0.3.5.8.32/AMDNR-Launcher-0.3.5.144.exe'
$AmdNrLauncherSha = 'E60B09A58F1F7AE928FF417AF00E93EC4C447807AB82025EA3C8C973C512AE96'
$AmdNrDir = Join-Path $Root 'amdnr'

function Test-Xess {
    $dir = Join-Path $Bin 'xess'
    @('libxess.dll', 'libxess_fg.dll', 'libxell.dll' | Where-Object { -not (Test-Path -LiteralPath (Join-Path $dir $_)) }).Count -eq 0
}
function Test-AmdNr {
    (Test-Path -LiteralPath (Join-Path $AmdNrDir 'OptiScaler.dll')) -and (Test-Path -LiteralPath (Join-Path $AmdNrDir 'OptiScaler.ini'))
}
function Test-AmdNrFile($path) {
    [IO.File]::Exists($path) -and ([IO.FileInfo]::new($path)).Length -gt 0
}
function Test-AmdNrMochi {
    Test-AmdNrFile (Join-Path $AmdNrDir 'MochizukiNrRuntime.dll')
}
# The other backends are installed beside the game by AMD-NR Launcher. Their files cannot satisfy Mochi.
function Test-AmdNrAlternative($runtime) {
    if ($runtime -in 'Auto', 'lmxxf') {
        if ((Test-AmdNrFile "$Bin\LmxxfNrRuntime.dll") -and (Test-AmdNrFile "$Bin\LmxxfNrRuntime.pak")) { return $true }
    }
    if ($runtime -in 'Auto', 'Daniel NeuralHub') {
        foreach ($hostDll in Get-ChildItem -LiteralPath $Bin -Filter 'neuralhub_host.dll' -File -Recurse -Depth 2 -ErrorAction SilentlyContinue) {
            $dir = $hostDll.DirectoryName
            if ($hostDll.Length -and ((Test-AmdNrFile "$dir\data\nvngx_dlssnr.dll") -or
                (Test-AmdNrFile "$dir\dlssnr_on_amd_weights.bin") -or (Test-AmdNrFile "$Bin\dlssnr_on_amd_weights.bin"))) { return $true }
        }
    }
    $false
}
# Only full Mochi models count. The package already contains .bin fragments, deltas and checksums.
function Get-AmdNrModels($dir) {
    $model = '^CC_(SMALL_FP8|SILVER_AARDWOLD)(_(EXPERIMENTAL|OPTIMIZED|OPTIMIZED_INT4|OPTIMIZED_INT4_SINK))?\.bin$'
    foreach ($file in Get-ChildItem -LiteralPath $dir -File -Filter '*.bin' -Depth 1 -ErrorAction SilentlyContinue) {
        if (-not $file.Length) { continue }
        if ($file.DirectoryName -eq $dir) {
            if ($file.Name -in 'dlssnr-small.bin','dlssnr.bin' -or $file.Name -match $model) { $file }
        } elseif ($file.Directory.Name -like 'CC_*_OPTIMIZED*' -and $file.Name -match $model) { $file }
    }
}
function Test-AmdNrWeights {
    foreach ($dir in $AmdNrDir, $Bin) {
        if (Get-AmdNrModels "$dir\dlssnr-amd" | Select-Object -First 1) { return $true }
    }
    $false
}
# AMD-NR Launcher records the games it prepared. Import only model files, never another game's
# executables, configuration or shaders. The matching Mochi component supplies the support files.
function Copy-AmdNrModels($from) {
    $to = Join-Path $AmdNrDir 'dlssnr-amd'
    foreach ($file in Get-AmdNrModels $from) {
        $dest = Join-Path $to $file.FullName.Substring($from.Length + 1)
        if (Test-AmdNrFile $dest) { continue }
        [void][IO.Directory]::CreateDirectory((Split-Path $dest))
        # A failed copy must not leave a partial .bin that looks ready on the next launch.
        $part = Join-Path $AmdNrDir ("model-" + [guid]::NewGuid() + '.part')
        try {
            [IO.File]::Copy($file.FullName, $part)
            Move-Item -LiteralPath $part -Destination $dest -Force
        } finally { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue }
    }
}
function Import-AmdNrWeights {
    $records = Join-Path $env:LOCALAPPDATA 'AMDNR\records'
    foreach ($r in Get-ChildItem -LiteralPath $records -Filter '*.json' -File -ErrorAction SilentlyContinue) {
        try {
            $exeDir = [string](Get-Content -LiteralPath $r.FullName -Raw -Encoding UTF8 | ConvertFrom-Json).ExeDirectory
            if ($exeDir -notmatch '^[a-z]:[\\/]') { continue }
            Copy-AmdNrModels ([IO.Path]::GetFullPath("$exeDir\dlssnr-amd"))
        } catch { continue } # stale or incomplete record
    }
    Test-AmdNrWeights
}
function Find-AmdNrInput {
    # Stay within Jaxe and AMD-NR's own cache. Never load the input DLL.
    $paths = @("$AmdNrDir\nvngx_dlssnr.dll", "$Bin\dlss\nvngx_dlssnr.dll", "$Bin\nvngx_dlssnr.dll",
        "$Bin\AMDNR-NeuralHub-090\data\nvngx_dlssnr.dll", "$Bin\AMDNR-NeuralHub-080\data\nvngx_dlssnr.dll")
    $paths += @(Get-ChildItem -LiteralPath "$env:LOCALAPPDATA\AMDNR" -Filter 'nvngx_dlssnr.dll' -File -Recurse -Depth 4 -ErrorAction SilentlyContinue |
        Select-Object -ExpandProperty FullName)
    foreach ($path in $paths) {
        try { if ((Get-Sha256 $path) -in $AmdNrInputSha) { return $path } } catch { continue }
    }
}
# A base network is an NRMODEL1 pack. Check its index without loading the weights.
# This catches a truncated copy before Play skips the setup dialog.
function Test-NativeModel($path) {
    if (![IO.File]::Exists($path)) { return $false }
    $reader = $null
    try {
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($path))
        if ([Text.Encoding]::ASCII.GetString($reader.ReadBytes(8)) -ne 'NRMODEL1') { return $false }
        $count = $reader.ReadUInt32()
        if (!$count -or $count -gt 65536 -or $reader.ReadUInt32() -ne 0) { return $false }
        $stream = $reader.BaseStream
        $first = $stream.Length
        $end = 0
        for ($i = 0; $i -lt $count; $i++) {
            $nameLen = $reader.ReadUInt32()
            if (!$nameLen -or $nameLen -gt 4096) { return $false }
            $stream.Position += $nameLen
            $offset = $reader.ReadUInt64()
            $size = $reader.ReadUInt64()
            if ($i -eq 0) { $first = $offset }
            if ($size) {
                if ($offset -lt $end -or $offset -gt $stream.Length -or $size -gt ($stream.Length - $offset)) { return $false }
                $end = $offset + $size
            }
        }
        $stream.Position -le $first -and $end -eq $stream.Length
    } catch { $false }
    finally { if ($reader) { $reader.Dispose() } }
}
# The native wrapper accepts the two base networks only. Never copy a proxy, shaders
# or an optimized delta from another runtime. Publish a complete file in one rename.
function Import-NativeModel($from) {
    $dir = "$Bin\nr\dlssnr-amd"
    foreach ($name in 'CC_SMALL_FP8.bin','CC_SILVER_AARDWOLD.bin') {
        $dest = "$dir\$name"
        if (Test-NativeModel $dest) { return $true }
        if (!$from -or !(Test-NativeModel "$from\$name")) { continue }
        [void][IO.Directory]::CreateDirectory($dir)
        $part = "$dir\$([guid]::NewGuid()).part"
        try {
            [IO.File]::Copy("$from\$name", $part)
            if (!(Test-NativeModel $part)) { continue }
            Move-Item -LiteralPath $part -Destination $dest -Force -ErrorAction Stop
            return $true
        } finally { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue }
    }
    $false
}
function Test-NativeRuntime($dir = "$Bin\nr") {
    foreach ($file in 'vodka_nr.dll','dlssnr_extract_model.exe','dlssnr-amd\aco\rdna3\d3d12_outer.nra','dlssnr-amd\aco\rdna4\d3d12_outer.nra') {
        if (!(Test-AmdNrFile "$dir\$file")) { return $false }
    }
    (Get-Sha256 "$dir\vodka_nr.dll") -eq $NativeNrDllSha -and
        (Get-Sha256 "$dir\dlssnr_extract_model.exe") -eq $NativeNrExtractorSha
}
function Get-NativeRuntime {
    $tmp = Join-Path $env:TEMP ("jaxe-native-" + [guid]::NewGuid())
    try {
        $x = Invoke-Background $LargeZipFetch @($NativeNrUrl, $NativeNrSha, $tmp, 540) 600
        if (!$x -or $x -eq 'hash mismatch' -or "$x" -like 'err:*' -or $script:closing -or !(Test-NativeRuntime "$x\nr")) { return $false }
        # Merge the runtime's kernels and licenses without deleting local model files.
        [void][IO.Directory]::CreateDirectory("$Bin\nr")
        foreach ($file in 'dlssnr-amd','licenses','dlssnr_extract_model.exe','vodka_nr.dll') {
            Copy-Item -LiteralPath "$x\nr\$file" -Destination "$Bin\nr" -Force -Recurse -ErrorAction Stop
        }
        Test-NativeRuntime
    } catch { $false }
    finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}
function New-AmdNrModels($source, [switch]$Native) {
    $tool = Join-Path $AmdNrDir 'model-tools\dlssnr_extract_model.exe'
    $digest = $AmdNrExtractorSha
    if ($Native) { $tool = "$Bin\nr\dlssnr_extract_model.exe"; $digest = $NativeNrExtractorSha }
    $tmp = Join-Path $env:TEMP ("jaxe-mochi-" + [guid]::NewGuid())
    try {
        if ((Get-Sha256 $tool) -ne $digest) { return $false }
        [void][IO.Directory]::CreateDirectory($tmp)
        # The extractor checks the input and every model entry. Publish only after a successful exit.
        $ok = Invoke-Background {
            param($tool, $source, $tmp)
            $proc = Start-Process -FilePath $tool -ArgumentList ('"{0}" "{1}"' -f $source, $tmp) -WorkingDirectory $tmp -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop
            $proc.ExitCode -eq 0
        } @($tool, $source, $tmp) 90
        if (-not $ok) { return $false }
        if ($Native) { return (Import-NativeModel $tmp) }
        Copy-AmdNrModels $tmp
        Test-AmdNrWeights
    } catch { $false }
    finally { Remove-Item -LiteralPath $tmp -Force -Recurse -ErrorAction SilentlyContinue }
}
function Test-AmdNrLauncher {
    Test-AmdNrFile (Join-Path $AmdNrDir 'AMDNR-Launcher.exe')
}
# OtterRR (TheAutomatic, PolyForm Noncommercial: free use, credit kept): ray reconstruction for AMD as an OptiScaler
# .asi plugin, run through AMD-NR's OptiScaler. Fetched on demand into amdnr\otterrr, hash pinned.
$OtterUrl = 'https://github.com/TheAutomatic/OtterRR/releases/download/v2.0.1/OtterRR-v2.0.1.zip'
$OtterSha = 'D6981B1CBC07AFD0D144E3160DC0E5EBBB1745365D89B4138C04888C672DA6D7'
$OtterDir = Join-Path $AmdNrDir 'otterrr'
function Test-OtterRR { Test-Path -LiteralPath (Join-Path $OtterDir 'OptiScaler\plugins\OtterRR.asi') }
function Get-OtterRR([bool]$fresh = $false) {
    if (-not $fresh -and (Test-OtterRR)) { return $true }
    $tmp = Join-Path $env:TEMP "jaxe-otterrr-$(Get-Random)"
    try {
        $x = Invoke-Background $LargeZipFetch @($OtterUrl, $OtterSha, $tmp, 240) 300
        if (-not $x -or $x -eq 'hash mismatch' -or "$x" -like 'err:*' -or -not (Test-Path -LiteralPath (Join-Path $x 'OptiScaler\plugins\OtterRR.asi'))) { return $false }
        Remove-Item -LiteralPath $OtterDir -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $OtterDir | Out-Null
        Copy-Item -Path (Join-Path $x '*') -Destination $OtterDir -Recurse -Force
        Test-OtterRR
    } catch { $false }
    finally { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
}
$LargeZipFetch = {
    param($Url, $Sha, $Tmp, $TimeoutSec)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        New-Item -ItemType Directory -Force $Tmp | Out-Null
        $zip = Join-Path $Tmp 'pkg.zip'
        $h = @{ 'User-Agent' = 'jaxe-launcher' }
        Invoke-WebRequest $Url -OutFile $zip -UseBasicParsing -Headers $h -TimeoutSec $TimeoutSec
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $Sha) { return 'hash mismatch' }
        $out = Join-Path $Tmp 'x'
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory($zip, $out)
        $out
    } catch { "err:$($_.Exception.Message)" }
}
$LargeFileFetch = {
    param($Url, $Sha, $Dest, $TimeoutSec)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $dir = Split-Path $Dest
        New-Item -ItemType Directory -Force $dir | Out-Null
        $part = "$Dest.download"
        Invoke-WebRequest $Url -OutFile $part -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec $TimeoutSec
        if ((Get-FileHash -LiteralPath $part -Algorithm SHA256).Hash -ne $Sha) { Remove-Item -LiteralPath $part -Force -ErrorAction SilentlyContinue; return 'hash mismatch' }
        Move-Item -LiteralPath $part -Destination $Dest -Force
        'ok'
    } catch {
        Remove-Item -LiteralPath "$Dest.download" -Force -ErrorAction SilentlyContinue
        "err:$($_.Exception.Message)"
    }
}
# Only these release pins can be installed. The upstream release check lives in tools, never in Play.
function Get-NeuralPackage($id) {
    $dir = $AmdNrDir
    $stamp = "$id-version.txt"
    switch ($id) {
        'suite' {
            $ver = $AmdNrVer; $url = $AmdNrUrl; $sha = $AmdNrSha
            $stamp = 'amdnr-version.txt'
            $required = 'OptiScaler.dll','OptiScaler.ini'
        }
        'mochi' {
            $ver = $AmdNrMochiVer; $url = $AmdNrMochiUrl; $sha = $AmdNrMochiSha
            $required = 'MochizukiNrRuntime.dll','model-tools\dlssnr_extract_model.exe'
        }
        'launcher' {
            $ver = $AmdNrLauncherVer; $url = $AmdNrLauncherUrl; $sha = $AmdNrLauncherSha
            $required = 'AMDNR-Launcher.exe'
        }
        'xess' {
            $ver = $XessVer; $url = $XessUrl; $sha = $XessSha
            $dir = "$Bin\xess"
            $required = 'libxess.dll','libxess_fg.dll','libxell.dll'
        }
        'anr' {
            $ver = $AnrVer; $url = $AnrUrl; $sha = $AnrSha
            $dir = "$Bin\OptiScaler\custom\Apex Neural Rendering FG"
            $required = 'dlssg\nvngx_dlssg.dll'
        }
        default { throw "Unknown neural package $id" }
    }
    @{ Id = $id; Version = $ver; Url = $url; Sha = $sha; Dir = $dir; Stamp = $stamp; Required = @($required) }
}

function Read-NeuralStamp($pkg) {
    $path = "$($pkg.Dir)\$($pkg.Stamp)"
    if (![IO.File]::Exists($path)) { return }
    $lines = [IO.File]::ReadAllLines($path)
    if ($lines[0] -notmatch '^(?:V\.B)?\d+(?:\.\d+)*$') { return }
    @{ Version = $lines[0]; Sha = $lines[1] }
}

# Legacy installs and failed downloads can require hashing hundreds of MB on Play.
function Get-NeuralDigest($path) {
    if (!$script:uiWin) { return (Get-Sha256 $path) }
    Invoke-Background (Get-Command Get-Sha256).ScriptBlock @($path) 120 -DelayBusy
}
function Test-NeuralUpgrade($pkg) {
    $have = Read-NeuralStamp $pkg
    if (!$have) {
        # The previous launcher didn't mark these three. Only adopt its exact binaries, and
        # only hash them once an upgrade exists. Leave unmarked third-party installs alone.
        switch ($pkg.Id) {
            'xess' {
                if ($pkg.Version -eq '3.0.2' -and $pkg.Sha -eq '88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990') { return $false }
                $have = @{ Version = '3.0.2'; Sha = 'legacy' }
                $known = @{
                    'libxess.dll' = '251659DD84A3E84DE67C886A4186E01F3ECA49B00641906FE38BB6B807E5D5B7'
                    'libxess_fg.dll' = 'EC5E0C65E075570C6EDE72618BB666D0BE0C2E10B2EA9762C0FE8CB8E375AB27'
                    'libxell.dll' = 'D2030DCD694FDA8F2EC7E044B13E6DB8F0B56D4BA9113A5EFAD334E3F3DED8C7'
                }
            }
            'anr' {
                if ($pkg.Version -eq 'V.B20' -and $pkg.Sha -eq '750885D982B0E58E815004DA698999F3B85F20C84A28C33CC15AE54E555F70AE') { return $false }
                $have = @{ Version = 'V.B20'; Sha = 'legacy' }
                $known = @{ 'dlssg\nvngx_dlssg.dll' = '138ABE36A55003847DCF2B18C5E208138FB8E542B263CFEEB36613F362CEE6F6' }
            }
            'launcher' {
                $have = @{ Version = '0.3.5.143'; Sha = '97831422D2AD41EFAB5C5A1E608F92FB0E0D808821AE067FD172CEFFD897D207' }
                if ($pkg.Sha -eq $have.Sha) { return $false }
                $known = @{ 'AMDNR-Launcher.exe' = $have.Sha }
            }
            default { return $false }
        }
        foreach ($file in $known.Keys) {
            if ((Get-NeuralDigest "$($pkg.Dir)\$file") -ne $known[$file]) { return $false }
        }
    }
    # AMD-NR has five numeric components, too many for System.Version. Never downgrade
    # when a player switches back to an older Jaxe release.
    $old = ($have.Version -replace '^V\.B','') -split '\.'
    $new = ($pkg.Version -replace '^V\.B','') -split '\.'
    for ($i = 0; $i -lt [Math]::Max($old.Count, $new.Count); $i++) {
        if ([int]$new[$i] -ne [int]$old[$i]) { return [int]$new[$i] -gt [int]$old[$i] }
    }
    # Older installs recorded only the version. Mochi in particular gets repacked
    # under the same name, so remember the original build for those receipts.
    if (!$have.Sha -and $pkg.Id -eq 'mochi' -and $have.Version -eq '0.1.1') {
        $have.Sha = '37DD178DC55ECC496F602E01475B3FDFB64900129094879C0DFE20FD18683E3A'
    }
    if (!$have.Sha -and $pkg.Id -eq 'suite' -and $have.Version -eq '0.3.5.8.31') {
        $have.Sha = '7B3DA3E67D8CDE8FAC58BDEF887BF034420879FEEE4B2DF3BA71BAE4F1E52535'
    }
    [bool]$have.Sha -and $have.Sha -ne $pkg.Sha
}

# Run in a worker. Verify the actual cached bytes immediately before extracting to a
# private directory on the destination volume. Publish the receipt last, with rollback.
function Install-NeuralPackage($pkg, $archive, $rootDir) {
    $ErrorActionPreference = 'Stop'
    $stage = "$rootDir\.nr-$([guid]::NewGuid().ToString('N'))"
    $src = "$stage\new"
    $saved = [Collections.Generic.Stack[string]]::new()
    $committed = $false
    $lock = $null
    try {
        $lock = [IO.FileStream]::new("$rootDir\.jaxe-update.lock", [IO.FileMode]::OpenOrCreate,
            [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
        [void][IO.Directory]::CreateDirectory($stage)
        $stream = [IO.File]::OpenRead($archive)
        try {
            if ((Get-FileHash -InputStream $stream -Algorithm SHA256).Hash -ne $pkg.Sha) { return $false }
            if ($pkg.Id -eq 'launcher') {
                [void][IO.Directory]::CreateDirectory($src)
                [IO.File]::Copy($archive, "$src\AMDNR-Launcher.exe")
            } else {
                Add-Type -AssemblyName System.IO.Compression.FileSystem
                [IO.Compression.ZipFile]::ExtractToDirectory($archive, $src)
            }
        } finally { $stream.Dispose() }
        if ($pkg.Id -eq 'anr') { $src = "$src\Apex Neural Rendering FG" }
        if ($pkg.Id -eq 'xess') {
            # Ship only the three runtimes and Intel's licence, never the rest of the SDK.
            [void][IO.Directory]::CreateDirectory("$stage\sdk")
            foreach ($file in $pkg.Required) { [IO.File]::Move("$src\bin\$file", "$stage\sdk\$file") }
            [IO.File]::Move("$src\LICENSE.txt", "$stage\sdk\LICENSE-XeSS.txt")
            $src = "$stage\sdk"
        }
        foreach ($file in $pkg.Required) {
            if (![IO.File]::Exists("$src\$file") -or ![IO.FileInfo]::new("$src\$file").Length) { return $false }
        }
        # Match the normal Suite-then-Mochi install order even if the larger Suite
        # finishes last. Both archives include shaders, except runtime\ is Suite-only.
        $keepMochi = $pkg.Id -eq 'suite' -and [IO.File]::Exists("$($pkg.Dir)\MochizukiNrRuntime.dll")
        $files = foreach ($path in [IO.Directory]::GetFiles($src, '*', 'AllDirectories')) {
            $rel = $path.Substring($src.Length + 1)
            if ($rel -eq $pkg.Stamp) { continue }
            # Keep player settings and locally generated models across upgrades.
            if ([IO.File]::Exists("$($pkg.Dir)\$rel")) {
                if ($rel -eq 'dlssg\nr_fg.ini' -or $rel -match '^dlssnr-amd\\(?:CC_[^\\]+\\)?(?:CC_[^\\]+|dlssnr(?:-small)?)\.bin$') { continue }
                if ($keepMochi -and $rel -match '^dlssnr-amd\\shaders\\(?!runtime\\)') { continue }
            }
            $rel
        }
        [IO.File]::WriteAllLines("$src\$($pkg.Stamp)", [string[]]@($pkg.Version, $pkg.Sha), [Text.Encoding]::ASCII)
        if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue) { return $false }
        foreach ($rel in @($files) + $pkg.Stamp) {
            $to = "$($pkg.Dir)\$rel"
            # Make equal-size DLL replacements visible to the fast bin sync on the next launch.
            if ($rel -like '*.dll') { [IO.File]::SetLastWriteTimeUtc("$src\$rel", [datetime]::UtcNow) }
            if ([IO.File]::Exists($to)) {
                $backup = "$stage\old\$rel"
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($backup))
                [IO.File]::Replace("$src\$rel", $to, $backup)
            } else {
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))
                [IO.File]::Move("$src\$rel", $to)
            }
            $saved.Push($rel)
        }
        $committed = $true
        # Repacked archives can preserve both file sizes and ZIP timestamps.
        if ($pkg.Id -in 'suite','mochi') {
            try { [IO.File]::Delete("$($pkg.Dir)\.jaxe-sync-v1") } catch { }
        }
        $true
    } catch { $false }
    finally {
        $clean = $true
        if (!$committed) {
            foreach ($rel in $saved) {
                $to = "$($pkg.Dir)\$rel"
                $backup = "$stage\old\$rel"
                try {
                    if ([IO.File]::Exists($backup)) { [IO.File]::Replace($backup, $to, "$src\$rel") }
                    else { [IO.File]::Delete($to) }
                } catch { $clean = $false } # Keep any unrestored backups.
            }
        }
        if ($lock) { $lock.Dispose() }
        if ($clean -and [IO.Directory]::Exists($stage)) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

function Get-NeuralTransfer($id, $file) {
    Get-BitsTransfer -Name "Jaxe $id" -ErrorAction SilentlyContinue |
        Where-Object { $_.FileList.Count -eq 1 -and $_.FileList[0].LocalName -eq $file } | Select-Object -First 1
}

# An explicit install/reinstall can wait for the network, just as before.
function Request-NeuralPackage($id) {
    $pkg = Get-NeuralPackage $id
    # A manual reinstall supersedes a pending automatic download for this install.
    if ([IO.File]::Exists("$Root\.jaxe-packages\$id.attempt")) {
        try {
            $pending = Get-NeuralTransfer $id "$Root\.jaxe-packages\$id.pkg"
            if ($pending) { Remove-BitsTransfer -BitsJob $pending }
            [IO.File]::Delete("$Root\.jaxe-packages\$id.pkg")
        } catch { Write-Verbose $_ }
    }
    $file = Join-Path $env:TEMP ("jaxe-$id-" + [guid]::NewGuid() + '.pkg')
    try {
        $result = Invoke-Background $LargeFileFetch @($pkg.Url, $pkg.Sha, $file, 1100) 1200
        if ($result -ne 'ok' -or $script:closing) { return $false }
        [bool](Invoke-Background (Get-Command Install-NeuralPackage).ScriptBlock @($pkg, $file, $Root) 300)
    } finally { Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue }
}

# Windows BITS can finish a low priority transfer even after the launcher exits.
# Only inspect a job for this install, and never wait for the network on Play.
function Update-NeuralPackage($id) {
    try {
        $pkg = Get-NeuralPackage $id
        if (!(Test-NeuralUpgrade $pkg) -or $script:closing) { return }
        $dir = "$Root\.jaxe-packages"
        [void][IO.Directory]::CreateDirectory($dir)
        $file = "$dir\$id.pkg"
        $job = Get-NeuralTransfer $id $file
        if ($job) {
            if ($job.FileList[0].RemoteName -ne $pkg.Url -or $job.Description -ne $pkg.Sha -or $job.JobState -eq 'Error') {
                Remove-BitsTransfer -BitsJob $job
                return
            }
            if ($job.JobState -ne 'Transferred') { return }
            Complete-BitsTransfer -BitsJob $job
        }
        if ([IO.File]::Exists($file)) {
            if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue) { return }
            $ok = Invoke-Background (Get-Command Install-NeuralPackage).ScriptBlock @($pkg, $file, $Root) 300 -DelayBusy
            if ($script:closing) { return }
            # Retry a locked file locally. Only fetch again if the actual download was bad.
            $digest = if (!$ok) { Get-NeuralDigest $file }
            if ($ok -or ($digest -and $digest -ne $pkg.Sha)) { [IO.File]::Delete($file) }
            if ($ok -and $script:nrChipSuite) { Update-AmdNrStatusCard }
            return
        }
        $retry = "$dir\$id.attempt"
        if ([IO.File]::GetLastWriteTimeUtc($retry) -gt [DateTime]::UtcNow.AddHours(-12) -and
            [IO.File]::ReadAllText($retry) -eq $pkg.Sha) { return }
        [IO.File]::WriteAllText($retry, $pkg.Sha)
        [void](Start-BitsTransfer -Source $pkg.Url -Destination $file -DisplayName "Jaxe $id" -Description $pkg.Sha -Asynchronous -Priority Low -RetryTimeout 86400)
    } catch { Write-Verbose "Keeping installed $id. $_" }
}

function Update-PlayPackages($launch, $needXess) {
    if ($needXess -and (Test-Xess)) { Update-NeuralPackage 'xess' }
    if ([IO.File]::Exists("$Bin\OptiScaler.ini") -and ![IO.File]::Exists("$Bin\OptiScaler.jaxe")) { return }
    if ($launch.Opti.Mode -eq 'anr' -and [IO.File]::Exists("$Bin\OptiScaler\custom\Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll")) {
        Update-NeuralPackage 'anr'
    }
    if (!$launch.AmdNr -or !(Test-AmdNr)) { return }
    Update-NeuralPackage 'suite'
    $runtime = $launch.AmdNr.Runtime
    if (($runtime -eq 'Auto' -or $runtime -like 'Mochi*') -and (Test-AmdNrMochi) -and !(Test-AmdNrAlternative $runtime)) {
        Update-NeuralPackage 'mochi'
    }
    if (Test-AmdNrLauncher) { Update-NeuralPackage 'launcher' }
}

function Get-AmdNr([bool]$fresh = $false) {
    if (!$fresh -and (Test-AmdNr)) { return $true }
    Request-NeuralPackage 'suite'
}
function Get-AmdNrMochi([bool]$fresh = $false) {
    if (!$fresh -and (Test-AmdNrMochi)) { return $true }
    Request-NeuralPackage 'mochi'
}
function Get-AmdNrLauncher([bool]$fresh = $false) {
    if (!$fresh -and (Test-AmdNrLauncher)) { return $true }
    Request-NeuralPackage 'launcher'
}
# Return Cancel when setup takes over, so Jaxe never starts the game while another installer writes to it.
function Initialize-AmdNrRuntime($runtime) {
    if (-not $runtime -or $runtime -eq 'Off' -or (Test-AmdNrAlternative $runtime)) { return 'Ready' }
    $native = $runtime -eq 'Native Mochi'
    $mochi = $runtime -eq 'Auto' -or $runtime -like 'Mochi*'
    $models = $false
    $source = $null
    $needPackage = $false
    if ($native) {
        $needPackage = !(Test-NativeRuntime)
        $models = (Import-NativeModel) -or (Import-NativeModel "$AmdNrDir\dlssnr-amd") -or (Import-NativeModel "$Bin\dlssnr-amd")
        if ($models -and !$needPackage) { return 'Ready' }
        if (!$models) {
            $source = Find-AmdNrInput
            if ($source -and !$needPackage -and (New-AmdNrModels $source -Native)) { return 'Ready' }
        }
    } elseif ($mochi) {
        $models = (Test-AmdNrWeights) -or (Import-AmdNrWeights)
        $needPackage = -not ((Test-AmdNrMochi) -or (Test-AmdNrFile "$Bin\MochizukiNrRuntime.dll"))
        if ($models -and -not $needPackage) { return 'Ready' }
        if (-not $models) {
            $source = Find-AmdNrInput
            $tool = Join-Path $AmdNrDir 'model-tools\dlssnr_extract_model.exe'
            try { $needPackage = $needPackage -or (Get-Sha256 $tool) -ne $AmdNrExtractorSha }
            catch { $needPackage = $true }
            if ($source -and -not $needPackage -and (New-AmdNrModels $source)) { return 'Ready' }
        }
    }

    # Always retry local setup on Play. Only suppress a question the player already skipped this session.
    if ($script:closing) { return 'Cancel' }
    $setup = "$runtime/$models/$([bool]$source)/$needPackage"
    if ($NoGui -or $script:nrSkippedSetup -eq $setup) { return 'Skip' }
    $action = Show-AmdNrSetup $runtime $models ([bool]$source) $needPackage
    switch ($action) {
        'Skip' { $script:nrSkippedSetup = $setup; return 'Skip' }
        'Launcher' { [void](Invoke-AmdNrPackageDownload 'launcher' -Open); return 'Cancel' }
        'Choose' {
            $picker = New-Object Microsoft.Win32.OpenFileDialog -Property @{
                Title = 'Choose nvngx_dlssnr.dll (310.9.16 or 310.8.0)'
                Filter = 'NVIDIA neural rendering (nvngx_dlssnr.dll)|nvngx_dlssnr.dll'
            }
            if (-not (Show-FileDialog $picker)) { return 'Cancel' }
            $source = $picker.FileName
            $valid = try { (Get-Sha256 $source) -in $AmdNrInputSha } catch { $false }
            if (-not $valid) {
                Show-Msg 'Jaxe could not verify that file. Choose an original nvngx_dlssnr.dll version 310.9.16 or 310.8.0.' 'OK' 'Warning' | Out-Null
                return 'Cancel'
            }
        }
        'Install' { } # Model or verified input already found.
        default { return 'Cancel' }
    }
    if ($native) {
        if ($needPackage -and !(Get-NativeRuntime)) {
            if (!$script:closing) { Show-Msg 'Native Mochi download or verification failed. Starting without neural rendering.' 'OK' 'Warning' | Out-Null }
            return 'Skip'
        }
        if ($script:closing) { return 'Cancel' }
        if ((Test-NativeRuntime) -and ($models -or (New-AmdNrModels $source -Native))) { return 'Ready' }
        Show-Msg 'Native Mochi could not prepare the model. Starting without neural rendering.' 'OK' 'Warning' | Out-Null
        return 'Skip'
    }
    if ($needPackage -and -not (Invoke-AmdNrPackageDownload 'mochi')) { return 'Cancel' }
    if ($script:closing) { return 'Cancel' }
    if ($models -or (New-AmdNrModels $source)) { return 'Ready' }
    if (-not $script:closing) {
        Show-Msg 'Mochi could not create the model files. Check free space and write access to amdnr\dlssnr-amd, then try Reinstall Mochi Runtime on the Neural Rendering tab.' 'OK' 'Warning' | Out-Null
    }
    'Cancel'
}
# Runs independently of the UI. Only reuse verified model/shader pairs while
# both files still have the same size, creation time and last write time.
# The cache never supplies a path to copy and never covers DLLs or packages.
function Sync-NeuralFiles($AmdNrDir, $Bin) {
    $ErrorActionPreference = 'Stop'
    $cache = [IO.Path]::Combine($AmdNrDir, '.jaxe-sync-v1')
    $known = [Collections.Generic.HashSet[string]]::new()
    $verified = [Collections.Generic.List[string]]::new()
    $retry = [Collections.Generic.List[object]]::new()
    if ([IO.File]::Exists($cache)) {
        try { $known.UnionWith([IO.File]::ReadAllLines($cache)) } catch { $known.Clear() }
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    $hits = 0
    try {
        foreach ($name in 'dlssnr-amd','FSR4Fast') {
            $src = [IO.DirectoryInfo]::new([IO.Path]::Combine($AmdNrDir, $name))
            if (!$src.Exists) { continue }
            $folders = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
            $folders.Push($src)
            while ($folders.Count) {
                $dir = $folders.Pop()
                $rel = $dir.FullName.Substring($AmdNrDir.Length + 1)
                $outDir = [IO.Directory]::CreateDirectory([IO.Path]::Combine($Bin, $rel))
                foreach ($sub in $dir.EnumerateDirectories()) {
                    if (!($sub.Attributes -band [IO.FileAttributes]::ReparsePoint)) { $folders.Push($sub) }
                }
                # Directory enumeration provides timestamps without a separate stat per file.
                $installed = @{}
                foreach ($file in $outDir.EnumerateFiles()) { $installed[$file.Name] = $file }
                foreach ($file in $dir.EnumerateFiles()) {
                    $dest = [IO.Path]::Combine($outDir.FullName, $file.Name)
                    $to = $installed[$file.Name]
                    $data = $file.Extension -in '.spv','.bin'
                    try {
                        $stamp = "$rel\$($file.Name)|$($file.Length)|$($file.CreationTimeUtc.Ticks)|$($file.LastWriteTimeUtc.Ticks)"
                        $same = $to -and $to.Length -eq $file.Length
                        if ($same -and $data) {
                            $pair = "$stamp|$($to.CreationTimeUtc.Ticks)|$($to.LastWriteTimeUtc.Ticks)"
                            if ($known.Contains($pair)) { $verified.Add($pair); $hits++; continue }
                        }
                        if ($same) {
                            $stream = $file.OpenRead()
                            try { $a = [Convert]::ToBase64String($sha.ComputeHash($stream)) } finally { $stream.Dispose() }
                            $stream = $to.OpenRead()
                            try { $same = $a -ceq [Convert]::ToBase64String($sha.ComputeHash($stream)) } finally { $stream.Dispose() }
                        }
                        if (!$same) {
                            [IO.File]::Copy($file.FullName, $dest, $true)
                            $to = [IO.FileInfo]::new($dest)
                        }
                        if ($data) { $verified.Add("$stamp|$($to.CreationTimeUtc.Ticks)|$($to.LastWriteTimeUtc.Ticks)") }
                    } catch {
                        # The normal copy path handles read-only files, locks and the player's retry decision.
                        $retry.Add(@{ Source = $file.FullName; Target = $dest })
                    }
                }
            }
        }
    } finally { $sha.Dispose() }
    if ($verified.Count -ne $hits -or $known.Count -ne $hits) {
        try { [IO.File]::WriteAllLines($cache, $verified) } catch { } # Optional on read-only installs.
    }
    @{ Retry = $retry; Hits = $hits }
}
function Set-AmdNr($nr, $envMap) {
    $ini = Join-Path $Bin 'OptiScaler.ini'
    $mark = Join-Path $Bin 'OptiScaler.jaxe'
    # Never overwrite a player's own manually installed OptiScaler.
    if ($nr -and (Test-Path -LiteralPath $ini) -and -not (Test-Path -LiteralPath $mark)) {
        # AMD-NR Launcher can install its own OptiScaler during guided setup.
        if ($script:uiReadyForMsg -and $nr.Runtime -and $nr.Runtime -ne 'Off') {
            Show-Toast 'Using your installed OptiScaler. Change neural rendering in its in-game menu.' 'E946'
        } else {
            Show-Msg 'Jaxe found an existing OptiScaler installation in bin. Its settings take priority over the AMD-NR settings in Jaxe.' 'OK' 'Information' | Out-Null
        }
        $script:OwnOpti = $true
        $script:OwnOptiFg = Test-OwnOptiFg $ini
        return $false
    }
    if (-not $nr) { return (Set-OptiScaler $null) }
    if (-not (Test-AmdNr)) { return $false }
    switch (Initialize-AmdNrRuntime $nr.Runtime) {
        'Skip' { $nr.Runtime = 'Off' }
        'Cancel' { throw [OperationCanceledException]::new() }
    }
    $proxyName = if ($nr.Proxy -in 'winmm.dll', 'dxgi.dll', 'd3d12.dll', 'winhttp.dll', 'version.dll') { $nr.Proxy } else { 'winmm.dll' }
    # Only remove the old proxy separately when changing slots.
    if (Test-Path -LiteralPath $mark) {
        $prevLine = [string](Get-Content -LiteralPath $mark -TotalCount 1)
        $prevParts = $prevLine -split '\|', 2
        $prevName = if ($prevParts.Count -gt 1 -and $prevParts[1].Trim()) { $prevParts[1].Trim() } else { 'winmm.dll' }
        if ($prevName -ne $proxyName) {
            $oldProxy = Join-Path $Bin $prevName
            if (Test-Path -LiteralPath $oldProxy) { Update-OptiFile $oldProxy }
        }
    }
    $proxyPath = Join-Path $Bin $proxyName
    Update-OptiFile $proxyPath (Join-Path $AmdNrDir 'OptiScaler.dll')
    $own = Join-Path $Bin 'OptiScaler'
    New-Item -ItemType Directory -Force (Join-Path $own 'plugins') | Out-Null
    # Sync AMD-NR companion DLLs & folders into bin\ and bin\OptiScaler\ (only copying newer/missing files so startup stays fast).
    foreach ($rootFile in 'AMDNRFinalImageFlow.dll', 'MochizukiNrRuntime.dll') {
        $sf = Join-Path $AmdNrDir $rootFile
        if (Test-Path -LiteralPath $sf) { Update-OptiFile (Join-Path $Bin $rootFile) $sf }
    }
    $nrSub = Join-Path $AmdNrDir 'OptiScaler'
    if (Test-Path -LiteralPath $nrSub) {
        foreach ($f in Get-ChildItem -LiteralPath $nrSub -File -ErrorAction SilentlyContinue) {
            $dst = Join-Path $own $f.Name
            if (![IO.File]::Exists($dst) -or $f.Length -ne [IO.FileInfo]::new($dst).Length -or
                ($f.Extension -eq '.dll' -and $f.LastWriteTimeUtc -ne [IO.File]::GetLastWriteTimeUtc($dst))) {
                Update-OptiFile $dst $f.FullName -SyncTime
            }
        }
    }
    $sync = if ($script:uiWin) {
        Invoke-Background (Get-Command Sync-NeuralFiles).ScriptBlock @($AmdNrDir, $Bin) 600 -DelayBusy
    } else { Sync-NeuralFiles $AmdNrDir $Bin }
    if ($script:closing) { throw [OperationCanceledException]::new() }
    if (!$sync) { throw 'Could not synchronize the Neural Rendering files. Check folder access and free space.' }
    foreach ($pair in $sync.Retry) { Update-OptiFile $pair.Target $pair.Source }
    foreach ($xf in 'libxess.dll', 'libxess_fg.dll', 'libxell.dll') {
        $from = Join-Path $Bin "xess\$xf"
        $to = Join-Path $own $xf
        if ((Test-Path -LiteralPath $from) -and -not (Test-Path -LiteralPath $to)) { Copy-Item -LiteralPath $from $to -Force }
    }
    $keyHex = switch ($nr.MenuKey) { 'Insert' { '0x2D' } 'End' { '0x23' } 'Page Up' { '0x21' } 'Page Down' { '0x22' } 'F11' { '0x7A' } 'F12' { '0x7B' } 'Pause' { '0x13' } default { '0x24' } }
    $spoof = if ($nr.Spoofing -eq 'Auto') { 'auto' } else { 'false' }
    $libs = @{
        FfxDx12Path = 'fsr\amd_fidelityfx_loader_dx12.dll'
        FfxDx12SRPath = 'fsr\amd_fidelityfx_upscaler_dx12.dll'
        FfxDx12FGPath = 'fsr\amd_fidelityfx_framegeneration_dx12.dll'
        FfxDx12RRPath = 'OptiScaler\amd_fidelityfx_denoiser_dx12.dll'
        FfxDx12RCPath = 'OptiScaler\amd_fidelityfx_radiancecache_dx12.dll'
    }
    # FSR4Fast (Exact) ships its own upscaler: a fixed path would load the stock one instead (Fluxer report, RX 6800 XT).
    if ($nr.Fsr4Fast -and $nr.Fsr4Fast -ne 'Off (Stock)') { $libs['FfxDx12SRPath'] = 'auto' }
    if (Test-Path -LiteralPath (Join-Path $Bin 'xess\libxess.dll')) { $libs['XeSSPath'] = 'xess\libxess.dll' }
    if (Test-Path -LiteralPath (Join-Path $Bin 'xess\libxess_fg.dll')) { $libs['XeFGPath'] = 'xess\libxess_fg.dll' }
    if (Test-Path -LiteralPath (Join-Path $Bin 'xess\libxell.dll')) { $libs['XeLLPath'] = 'xess\libxell.dll' }
    $set = @{
        'Upscalers' = @{ Dx12Upscaler = $(if ($nr.Upscaler -eq 'xess') { 'xess' } else { 'ffx' }) }
        'Spoofing'  = @{ Dxgi = $spoof; StreamlineSpoofing = $spoof }
        'Libraries' = $libs
        'Menu'      = @{ ShortcutKey = $keyHex }
        'Log'       = @{ LogToFile = 'false' }
        'Inputs'    = @{ EnableDlssInputs = 'false'; EnableXeSSInputs = 'true'; EnableFsr2Inputs = 'false'; EnableFsr3Inputs = 'false'; EnableFfxInputs = 'true'; UseFfxInputs = 'true' }
    }
    # OtterRR: its .asi in bin\OptiScaler\plugins, its ini and model folder in bin\; taken out again when off.
    $otterAsi = Join-Path $own 'plugins\OtterRR.asi'
    if ($nr.OtterRR -eq 'On' -and (Test-OtterRR)) {
        Copy-Item -LiteralPath (Join-Path $OtterDir 'OptiScaler\plugins\OtterRR.asi') $otterAsi -Force
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'OtterRR.ini'))) { Copy-Item -LiteralPath (Join-Path $OtterDir 'OtterRR.ini') (Join-Path $Bin 'OtterRR.ini') -Force }
        if (-not (Test-Path -LiteralPath (Join-Path $Bin 'OtterRR'))) { Copy-Item -LiteralPath (Join-Path $OtterDir 'OtterRR') (Join-Path $Bin 'OtterRR') -Recurse -Force }
        $set['Plugins'] = @{ LoadAsiPlugins = 'true' }
    } elseif (Test-Path -LiteralPath $otterAsi) {
        Remove-Item -LiteralPath $otterAsi -Force -ErrorAction SilentlyContinue
    }
    # FSR 4 version & FSR 4 Fast shader overrides (RDNA 2/3/iGPU; RDNA 4 stays native FP8)
    $fsrSec = @{}
    if ($nr.Fsr31) { $fsrSec['UpscalerIndex'] = '1' }
    $fastMap = @{ 'Off (Stock)' = 'off'; 'Exact' = 'exact'; 'Lossy' = 'lossy'; 'Exact Experimental' = 'exact-experimental'; 'Lossy Experimental' = 'lossy-experimental' }
    $fastVal = if ($fastMap.ContainsKey($nr.Fsr4Fast)) { $fastMap[$nr.Fsr4Fast] } else { 'off' }
    if ($nr.Gen -eq 'RDNA4') { $fastVal = 'off' }
    $fsrSec['Fsr4FastShaders'] = $fastVal
    if ($fastVal -like '*-experimental') {
        $fsrSec['UpscalerVersion'] = '4.1.2'
        if ($nr.Gen -in 'RDNA2', 'RDNA3.5') { $fsrSec['Fsr4GpuSupport'] = '2' }
    }
    $set['FSR'] = $fsrSec

    # 6x Multi-Frame Generation (XeFG up to 6x / FSR-FG 2x)
    $nrOn = ([string]$nr.Runtime) -notin '', 'Off'
    if ($nr.FgMode -match '^XeFG (\d)x$') {
        $interp = [int]$Matches[1] - 1
        $set['FrameGen'] = @{ Enabled = 'true'; FGInput = 'xefg'; FGOutput = 'xefg'; DisableHudless = 'false' }
        $xefgSec = @{
            InterpolationCount = "$interp"
            OverrideInterpolationCount = "$interp"
            MaxInterpolatedFrames = "$interp"
            UnlockMFG = 'true'
            IgnoreInitChecks = 'true'
            AllowOnThisGame = 'true'
            UIComposition = 'auto'
        }
        if ($nr.DynamicMfg -eq 'On') {
            $xefgSec['DynamicMFG'] = 'true'
            if ($nr.MfgTargetFps -match '^\d+$') { $xefgSec['FramerateTargetDMFG'] = $nr.MfgTargetFps }
        } else { $xefgSec['DynamicMFG'] = 'false' }
        switch ($nr.FgPacing) {
            'Low latency' { $xefgSec['ExtraPacing'] = 'false'; $xefgSec['PaceOnSwapchain'] = 'false'; $xefgSec['LatencyReduction'] = 'true' }
            'Smooth (Extra pacing)' { $xefgSec['ExtraPacing'] = 'true'; $xefgSec['PaceOnSwapchain'] = 'true'; $xefgSec['LatencyReduction'] = 'auto' }
            default { $xefgSec['ExtraPacing'] = 'auto'; $xefgSec['PaceOnSwapchain'] = 'auto'; $xefgSec['LatencyReduction'] = 'auto' }
        }
        $set['XeFG'] = $xefgSec
        $set['Inputs'] = @{ EnableDlssInputs = 'false'; EnableXeSSInputs = 'false'; EnableFsr2Inputs = 'false'; EnableFsr3Inputs = 'false'; EnableFfxInputs = 'false' }
        if ($nrOn -or $nr.RayRegen -ne 'Off' -or $nr.Rtgi -ne 'Off' -or $nr.Gi -ne 'Off' -or $nr.Look -ne 'Off') {
            $set['Inputs']['EnableFfxInputs'] = 'true'; $set['Inputs']['UseFfxInputs'] = 'true'
        }
    } elseif ($nr.FgMode -eq 'FSR-FG 2x') {
        $set['FrameGen'] = @{ Enabled = 'true'; FGInput = 'auto'; FGOutput = 'fsrfg'; DisableHudless = 'false' }
    } else {
        $set['FrameGen'] = @{ Enabled = 'false' }
    }

    # Ray Regeneration (FSR-RR 4.1.2 / WrongGPU-RR)
    if ($nr.RayRegen -ne 'Off') {
        $rrBack = switch ($nr.RayRegen) { 'FSR-RR (4.1.2)' { 'fsrrr' } 'WrongGPU-RR' { 'wronggpu' } default { 'auto' } }
        $rrSec = @{ RrBackend = $rrBack }
        $rrSec['FfxDenoiserAllowPreRdna4'] = switch ($nr.RrPreRdna4) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $rrSec['FfxDenoiserPathTracedProfile'] = switch ($nr.RrPathTraced) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $rrSec['FfxDenoiserPathTracedTemporal'] = switch ($nr.RrPathTraced) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $rrSec['FfxDenoiserSkinSmoothing'] = switch ($nr.RrSkinSmooth) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $rrSec['FfxDenoiserStabilityBias'] = switch ($nr.RrStability) { 'Stable' { '0.75' } 'Responsive' { '0.25' } 'Default' { '0.50' } default { 'auto' } }
        $set['FSR-RR'] = $rrSec
        $set['DLSSD'] = @{ ForceDlssRr = 'true' }
    } else {
        $set['DLSSD'] = @{ ForceDlssRr = 'false' }
    }

    # Neural Rendering Runtime (Mochi Direct D3D12 ACO / lmxxf / Daniel NeuralHub)
    $dlssSec = @{ NeuralHubEnabled = 'false'; NeuralHubNrEnabled = 'false' }
    $dlssNrSec = @{ Enabled = $(if ($nrOn) { 'true' } else { 'false' }) }
    if ($nrOn) {
        $backend = switch ($nr.Runtime) {
            'Mochi (Direct D3D12 ACO)' { 'mochizuki' }
            'lmxxf' { 'lmxxf' }
            'Daniel NeuralHub' { 'daniel' }
            default { 'auto' }
        }
        $dlssNrSec['NrBackend'] = $backend
        if ($backend -eq 'daniel') { $dlssSec['NeuralHubEnabled'] = 'true'; $dlssSec['NeuralHubNrEnabled'] = 'true' }
        $styleVal = switch ($nr.Style) {
            'Standard' { 'standard' } 'Natural' { 'natural' } 'Cinematic' { 'cinematic' }
            'Balanced Cinema' { 'balanced_cinema' } 'Full Look' { 'full_look' } default { 'auto' }
        }
        $dlssNrSec['Style'] = $styleVal
        $isPost = ($nr.Placement -like 'After*')
        $dlssNrSec['AmdPlacement'] = $(if ($isPost) { 'post' } else { 'pre' })
        $dlssNrSec['RunBeforeSR'] = $(if ($isPost) { 'false' } else { 'true' })
        $dlssNrSec['Passes'] = $(if ($nr.Passes -in '1', '2', '3') { $nr.Passes } else { '1' })
        $dlssNrSec['WorkingScale'] = switch ($nr.WorkingScale) { '100%' { '1.0' } '85%' { '0.85' } '75%' { '0.75' } '67%' { '0.67' } '50%' { '0.50' } default { 'auto' } }
        $dlssNrSec['AmdFinalImage'] = $(if ($nr.FinalImage -eq 'On') { 'true' } else { 'false' })
        $dlssNrSec['Intensity'] = $(if ($nr.Intensity -eq 'Auto' -or -not $nr.Intensity) { 'auto' } else { $nr.Intensity })
        $dlssNrSec['AmdTemporalStability'] = $(if ($nr.Temporal -eq 'Auto' -or -not $nr.Temporal) { '0.65' } else { $nr.Temporal })
        $skinOn = ($nr.SkinProtect -ne 'Off')
        $dlssNrSec['SkinProtection'] = $(if ($skinOn) { 'true' } else { 'false' })
        $dlssNrSec['AmdFaceDetail'] = $(if ($skinOn) { 'true' } else { 'false' })
        $dlssNrSec['MochizukiRenoSkinIndependent'] = $(if ($nr.SkinIndep -ne 'Off') { 'true' } else { 'false' })
        $dlssNrSec['AmdLmxxfEdgeGuard'] = switch ($nr.HaloGuard) { 'Off' { '0.0' } '0.50' { '0.50' } '0.65' { '0.65' } '0.75' { '0.75' } default { 'auto' } }
        switch ($nr.Interleave) {
            'On (Faster)' { $dlssNrSec['AmdInterleave'] = 'true'; $dlssNrSec['AmdInterleaveAdaptive'] = 'false' }
            'Adaptive' { $dlssNrSec['AmdInterleave'] = 'true'; $dlssNrSec['AmdInterleaveAdaptive'] = 'true' }
            default { $dlssNrSec['AmdInterleave'] = 'false'; $dlssNrSec['AmdInterleaveAdaptive'] = 'false' }
        }
        $dlssNrSec['AmdInterleaveModelHistory'] = switch ($nr.ChainedHist) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $fm = switch ($nr.FastMode) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
        $dlssNrSec['AmdLmxxfFastMode'] = $fm
        $dlssNrSec['AmdDanielFastMode'] = $fm
        $dlssNrSec['AmdDynamicRes'] = $(if ($nr.DynamicRes -eq 'On') { 'true' } else { 'false' })
        $dlssNrSec['AmdNeuralLighting'] = switch ($nr.NeuralLight) { 'On' { 'true' } 'Off' { 'false' } default { 'auto' } }
    }
    $set['DLSS'] = $dlssSec
    $set['DlssNr'] = $dlssNrSec

    # RTGI, AMD GI & AMD Look
    if ($nr.Rtgi -ne 'Off') {
        $q = switch ($nr.Rtgi) { 'Low' { '1' } 'Medium' { '2' } default { '3' } }
        $set['AmdRtgi'] = @{ Enabled = 'true'; Quality = $q }
    } else { $set['AmdRtgi'] = @{ Enabled = 'false' } }
    if ($nr.Gi -ne 'Off') {
        $q = switch ($nr.Gi) { 'Low' { '1' } 'Medium' { '2' } default { '3' } }
        $set['AmdGi'] = @{ Enabled = 'true'; Quality = $q }
    } else { $set['AmdGi'] = @{ Enabled = 'false' } }
    if ($nr.Look -ne 'Off') {
        $app = switch ($nr.Look) { 'Subtle' { '0' } 'Balanced' { '1' } 'Vivid' { '2' } default { 'auto' } }
        $set['AmdLook'] = @{ Enabled = 'true'; Appearance = $app; AntiHalo = $(if ($nr.HaloGuard -eq 'Off') { 'false' } else { 'auto' }) }
    } else { $set['AmdLook'] = @{ Enabled = 'false' } }

    $text = Get-Content -LiteralPath (Join-Path $AmdNrDir 'OptiScaler.ini') -Raw
    $section = ''
    $out = foreach ($line in ($text -split "`r?`n")) {
        if ($line -match '^\[([^\]]+)\]') { $section = $Matches[1] }
        elseif ($line -match '^(\w+)\s*=' -and $set.ContainsKey($section) -and $set[$section].ContainsKey($Matches[1])) {
            $line = "$($Matches[1]) = $($set[$section][$Matches[1]])"
        }
        $line
    }
    Set-Content -LiteralPath $ini -Value $out -Encoding ASCII
    Set-Content -LiteralPath $mark -Value ("$((Get-FileHash -LiteralPath $ini).Hash)|$proxyName") -Encoding ASCII
    # F1 must describe the runtime actually written to the ini, including a one-launch skip.
    $nrParts = @()
    if ($nrOn) { $nrParts += "$(($nr.Runtime -split ' ')[0].ToUpper()) X$($nr.Passes)" }
    if ($nr.Rtgi -and $nr.Rtgi -ne 'Off') { $nrParts += 'RTGI' }
    if ($nr.Gi -and $nr.Gi -ne 'Off') { $nrParts += 'GI' }
    if ($nr.Look -and $nr.Look -ne 'Off') { $nrParts += 'LOOK' }
    if ($null -ne $envMap) {
        if ($fastVal -ne 'off' -and $nr.Upscaler -eq 'fsr' -and !$nr.Fsr31 -and
            $out -contains "Fsr4FastShaders = $fastVal") {
            $envMap.JAXE_UPSCALER_VARIANT = "nr-$fastVal"
            $envMap.JAXE_UPSCALER_MODULE = $proxyPath
        }
        if (($nr.FgMode -like 'XeFG *' -and $out -contains 'FGOutput = xefg') -or
            ($nr.FgMode -eq 'FSR-FG 2x' -and $out -contains 'FGOutput = fsrfg')) {
            $envMap.JAXE_FG_ROUTE = if ($nr.FgMode -like 'XeFG *') { 'xefg-nr' } else { 'fsr-nr' }
            $envMap.JAXE_FG_MODULE = $proxyPath
        }
    }
    if ($null -ne $envMap -and $nrParts) {
        $envMap.JAXE_NR_SHOWN = $nrParts -join ' + '
        $envMap.JAXE_NR_PROXY = $proxyPath
    }
    $true
}

# Ultrawide: built into jaxe.exe (jaxe-ultrawide: VI-Ultrawide's patches, MIT, PicaroDL), which patches the game for
# the size (JAXE_ULTRAWIDE). Its other options (field of view, HUD scale, safe zone, loading art) stay in
# ultrawide\uw-options.ini as the player sets them there (JAXE_ULTRAWIDE_OPTIONS; jaxe.exe writes it the first time).
# The mod's dll, which earlier versions downloaded into ultrawide\, is no longer used.
$UwDir = Join-Path $Root 'ultrawide'
$UwIni = Join-Path $UwDir 'uw-options.ini'
# The size for the setting: Auto takes the primary monitor's own; else the size picked ("3440x1440 (21:9)").
function Get-UltrawideSize($pick) {
    if ($pick -eq 'Off') { return $null }
    if ($pick -like 'Auto*') {
        $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
        if ($b.Width / [double]$b.Height -le 1.85) { return $null }
        return 'auto'
    }
    ($pick -split ' ')[0]
}

# Intel XeSS (upscaler and frame generation): fetched from Intel's own SDK release (pinned, hash-checked) into
# bin\xess with Intel's licence, only when XeSS is picked. Not shipped (its DLLs are ~100 MB).
$XessVer = '3.0.2'
$XessUrl = 'https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip'
$XessSha = '88B8A373F30E33F3558A77A93E634F11B8132FC3047EA1A8EDEEAD32B8471990'
function Get-Xess([bool]$fresh = $false) {
    if (!$fresh -and (Test-Xess)) { return $true }
    Request-NeuralPackage 'xess'
}

# Apex Neural Rendering FG: fetched from its GitHub release (pinned, hash-checked) into
# bin\OptiScaler\custom\Apex Neural Rendering FG, only when ANR is picked. Not shipped (no redistribution licence).
$AnrVer = 'V.B20'
$AnrUrl = 'https://github.com/apex-compute/ANR/releases/download/FG-V.B20/anr-fg-V.B20-addon.zip'
$AnrSha = '750885D982B0E58E815004DA698999F3B85F20C84A28C33CC15AE54E555F70AE'
function Get-Anr {
    if ([IO.File]::Exists("$Bin\OptiScaler\custom\Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll")) { return $true }
    Request-NeuralPackage 'anr'
}

# Custom Radio Station by kunaiss. Download the v2.0.4 VISE plugin ZIP on demand.
$RadioUrl = 'https://api.github.com/repositories/1488912107/releases/assets/936170734'
$RadioSha = '6820D2230ACFD2649D3EE6687D415E18FB4AB9A56B3579170AAF3ED2AA0F1172'
# Custom Radio Station into bin\plugins: the plugin and its indexes replaced, the player's radio.ini, youtube.txt and music kept.
function Get-Radio {
    $dir = Invoke-Background (Get-Command Install-Radio).ScriptBlock @($RadioUrl, $RadioSha, $Bin) 660
    if (!$dir) { return $false }
    $script:radioDir = $dir
    $true
}
function Install-Radio($RadioUrl, $RadioSha, $Bin) {
    $ErrorActionPreference = 'Stop'
    $tmp = Join-Path $env:TEMP "jaxe-radio-$(Get-Random)"
    try {
        New-Item -ItemType Directory -Force $tmp | Out-Null
        $zip = Join-Path $tmp 'radio.zip'
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest $RadioUrl -OutFile $zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher'; 'Accept' = 'application/octet-stream' } -TimeoutSec 600
        if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash -ne $RadioSha) { throw 'hash mismatch' }
        Add-Type -AssemblyName System.IO.Compression.FileSystem; [IO.Compression.ZipFile]::ExtractToDirectory($zip, (Join-Path $tmp 'x'))
        # Its one plugin (.asi) and the folder of the same name beside it.
        $asi = @(Get-ChildItem -LiteralPath (Join-Path $tmp 'x') -Recurse -Filter '*.asi' -File)
        if ($asi.Count -ne 1) { throw 'unexpected archive layout' }
        $name = $asi[0].BaseName; $srcDir = Join-Path $asi[0].DirectoryName $name
        if (-not (Test-Path -LiteralPath $srcDir)) { throw 'unexpected archive layout' }
        $dst = Join-Path $Bin 'plugins'; $dstDir = Join-Path $dst $name
        New-Item -ItemType Directory -Force (Join-Path $dstDir 'music') | Out-Null
        Copy-Item -LiteralPath $asi[0].FullName $dst -Force -ErrorAction Stop
        # The plugin's own data replaced; the player's settings, links and music kept.
        foreach ($f in Get-ChildItem -LiteralPath $srcDir -Recurse -File) {
            $rel = $f.FullName.Substring($srcDir.Length + 1); $to = Join-Path $dstDir $rel
            New-Item -ItemType Directory -Force (Split-Path $to) | Out-Null
            if ($f.Extension -eq '.lsix' -or -not (Test-Path -LiteralPath $to)) { Copy-Item -LiteralPath $f.FullName $to -Force -ErrorAction Stop }
        }
        if (Test-Path -LiteralPath (Join-Path $dst $asi[0].Name)) { return $dstDir }
    } catch { $false }
    finally { if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue } }
}

# The benchmark preset: the target the user set (2026-12-13): Series X graphics as the profile has them, 1080p, FSR native,
# FSR 4, 60 fps cap (uncapped, the menus ran ~1000 fps and the driver removed the device), no frame generation, no Anti-Lag 2, no vignette/depth of field,
# no mod menus or multiplayer. Every Detail pick stays the profile's.
# It only overrides this launch: jaxe.ini keeps the player's own settings.
$BenchPreset = [ordered]@{
    Intro = 'Skip'
    FastSimulation = 'Off'
    Profile = 'High end'; GenericProfile = 'Off'; Console = 'Series X'; Resolution = '1080p'; Upscaler = 'FSR'; UpscaleQuality = 'Native'; FsrVersion = '4.1 (FSR 4)'; Taa = 'Default'
    FrameRate = '60'; FrameGen = 'Off'; AntiLag = 'Off'; Hdr = 'Off'; Ultrawide = 'Off'; Window = 'Borderless'; RayTracing = 'Profile'
    MemoryManagement = 'Auto'; StreamBudget = 'Auto'; Vignette = 'Off'; DepthOfField = 'Off'; SpeckleFilter = 'Off'; HeatHaze = 'Off'; ModMenu = 'Off'; Kerosene = 'Off'; Multiplayer = 'Off'; Overlay = 'Off'
    D_full_size_glass = 'Profile'; D_full_size_water = 'Profile'; D_screen_lighting = 'Profile'
    D_texture_detail = 'Profile'; D_texture_streaming_quality = 'Profile'; D_lod_scale = 'Profile'; D_grass_lod = 'Profile'; D_small_cull_threshold = 'Profile'
    D_directional_shadow_quality = 'Profile'; D_reflection_quality = 'Profile'; D_global_illumination_quality = 'Profile'; D_volumetrics_quality = 'Profile'
    D_particle_quality = 'Profile'; D_hair_gpu_memory_budget = 'Profile'; D_rt_directional_shadows = 'Profile'; D_rt_dynamic_shadows = 'Profile'
    D_motion_blur = 'off'; D_upscaler_sharpening = 'Profile'; D_lens_flare_intensity = 'Profile'; D_exposure = 'Profile'; DrawDistance = '100%'; CrowdDensity = '100%'; TrafficDensity = '100%'
    AmdNrEnabled = 'Off'; AmdNrFgMode = 'Off'; AmdNrRuntime = 'Off'; AmdNrRayRegen = 'Off'; AmdNrRtgi = 'Off'; AmdNrGi = 'Off'; AmdNrLook = 'Off'; AmdNrFsr4Fast = 'Off (Stock)'
}
# RX 6000 (or the RX 6000 engine picked): the benchmark runs the newest engine (the 12.12.2 one has no route script),
# not the one RX 6000 cards play on, so its fps is not what they get in play. Asked every time, accepted by holding
# the button down for 3 s so it is read, not clicked away.
function Confirm-Rx6000Bench($hw, $s) {
    if ($NoGui -or $s.Engine -ne 'RX 6000 build' -or $s.GraphicsDriver -eq 'RADV (Experimental)') { return $true }
    $dlg = New-UiDialog 'Benchmark on RX 6000' 560
    $sp = New-Stack
    $t1 = New-Tb 'The benchmark does not run on the RX 6000 engine.' 15 'TextBrush' 'SemiBold' -Wrap
    $t2 = New-Tb ("On RX 6000 cards you play on the RX 6000 engine (the stable 2026.12.12.2 one). The benchmark always runs the newest engine, " +
        "because the older one cannot drive the benchmark route. So the benchmark's fps is lower than (and not the same as) what you get when you play, " +
        "and a crash in the benchmark does not mean the game crashes in play.`n`nHold the button below for 3 seconds to start the benchmark anyway.") 13 'MutedBrush' -Wrap
    $t2.Margin = '0,10,0,14'; $t2.LineHeight = 19
    $bar = New-Object Windows.Controls.ProgressBar; $bar.Minimum = 0; $bar.Maximum = 100; $bar.Height = 40; $bar.Value = 0
    Res $bar 'Foreground' 'AccentBrush'; Res $bar 'Background' 'Surface2Brush'; $bar.BorderThickness = 0
    $lbl = New-Tb 'Hold to accept and start' 14 'TextBrush' 'SemiBold'; $lbl.HorizontalAlignment = 'Center'; $lbl.VerticalAlignment = 'Center'
    $hold = New-Object Windows.Controls.Grid; $hold.Cursor = 'Hand'; $hold.Background = 'Transparent'
    [void]$hold.Children.Add($bar); [void]$hold.Children.Add($lbl)
    [void](Add-Kids $sp @($t1, $t2, $hold))
    [void]$dlg.Body.Children.Add($sp)
    $state = @{ Start = $null; Ok = $false }
    $timer = New-Object Windows.Threading.DispatcherTimer; $timer.Interval = [TimeSpan]::FromMilliseconds(30)
    $timer.Add_Tick({
        if (-not $state.Start) { return }
        $p = ((Get-Date) - $state.Start).TotalMilliseconds / 30
        $bar.Value = [math]::Min(100, $p)
        if ($p -ge 100) { $timer.Stop(); $state.Ok = $true; $dlg.Win.Close() }
    }.GetNewClosure())
    $hold.Add_PreviewMouseLeftButtonDown({ $state.Start = Get-Date; $hold.CaptureMouse() | Out-Null; $timer.Start() }.GetNewClosure())
    $stop = { $state.Start = $null; $timer.Stop(); $bar.Value = 0; $hold.ReleaseMouseCapture() }.GetNewClosure()
    $hold.Add_PreviewMouseLeftButtonUp($stop)
    $hold.Add_LostMouseCapture({ if (-not $state.Ok) { $state.Start = $null; $timer.Stop(); $bar.Value = 0 } }.GetNewClosure())
    [void](Add-DialogButton $dlg 'Cancel' 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    [void]$dlg.Win.ShowDialog()
    $timer.Stop()
    $state.Ok
}
function Initialize-BenchmarkSave($destination) {
    if (!$TitleId -or !$destination) { throw 'Missing benchmark title or data directory.' }
    $account = Get-SaveAccount
    $source = Join-Path $Root "bench\save\$account"
    $target = Join-Path $destination "$TitleId\saves\$account"
    # Check the committed version and every blob. Old runs must never mask
    # a failed copy, and a different story slot can change the starting point.
    function Assert-BenchmarkSlot($profile) {
        $stories = @(Get-SaveSlots $profile -RequireLatest | Where-Object Name -like 'SARC*')
        if ($stories.Count -ne 1 -or $stories[0].Name -ne 'SARC0015') { throw 'Missing or ambiguous benchmark slot.' }
    }
    Assert-BenchmarkSlot $source
    [void][IO.Directory]::CreateDirectory((Split-Path -LiteralPath $target))
    Copy-Item -LiteralPath $source -Destination $target -Recurse -Force -ErrorAction Stop
    Assert-BenchmarkSlot $target
    # Apply the preset to private copies, preserving normal settings and F10 ownership.
    foreach ($name in 'settings.ini','launcher-wrote.ini') {
        $path = Join-Path $DataRoot "$TitleId\$name"
        if (Test-Path -LiteralPath $path -PathType Leaf) {
            [IO.File]::Copy($path, (Join-Path $destination "$TitleId\$name"))
        }
    }
}

function Start-Benchmark($s, $hw) {
    if (-not (Confirm-Rx6000Bench $hw $s)) { return }
    # _Bench: Save-Settings leaves jaxe.ini alone for this copy.
    $b = [ordered]@{ _Bench = '1' }; foreach ($k in $s.Keys) { $b[$k] = $s[$k] }
    foreach ($k in $BenchPreset.Keys) { if ($b.Contains($k)) { $b[$k] = $BenchPreset[$k] } }
    # Test runs only: JAXE_BENCH_SET='D_x=v;D_y=w' measures one setting against the preset (the preset is unchanged).
    # Start-Game clears JAXE_* before Get-Launch. Mark custom runs here.
    if ($env:JAXE_BENCH_SET) { $b._Bench = 'custom' }
    foreach ($kv in "$env:JAXE_BENCH_SET" -split ';') { if ($kv -match '^\s*(\w+)=(.*)$' -and $b.Contains($Matches[1])) { $b[$Matches[1]] = $Matches[2].Trim() } }
    $r = Start-Game $b $hw
    if ($r -and $r.JaxeBenchDir) {
        # Read the creation time from the original child handle, never from a PID lookup.
        $ticks = try { $r.StartTime.ToUniversalTime().Ticks } catch { 0 }
        Start-Process powershell -WindowStyle Hidden -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File',
            "`"$(Join-Path $Root 'bench-watch.ps1')`"", '-Dir', "`"$($r.JaxeBenchDir)`"",
            '-GameId', $r.Id, '-GameStartTicks', $ticks, '-GamePath', "`"$($r.JaxeBenchExe)`"")
    }
    $r
}
# Reproduce the Radeon lighting run with its GPU copies, barriers and counters.
# Keep the rest of the user's graphics and hardware profile.
function Set-IrradianceLimitProfile($launch, [switch]$Bundled) {
    if ($Bundled) {
        $launch.Env.Remove('JAXE_SHADER_REPLACE')
        $launch.Env.JAXE_RADEON_LIGHTING = '1'
    } else {
        $profile = Join-Path $Bin 'shader-sort-Irradiance-Clear-Half'
        foreach ($required in 'lighting-history\stability\34fb51b8a0312e82.compute.dxil',
                'lighting-history\f0c91b4d2578f5bf.compute.dxil','fast-cs\b1317a69b11072be.compute.dxil',
                'finalgather-static\940c2635dc1312f4.compute.dxil','finalgather-static\2dc364df5d3278b8.compute.dxil',
                'f22a76fcb967ee59.compute.dxil','f607780aa8e502d0.compute.dxil') {
            if (!(Test-Path -LiteralPath (Join-Path $profile $required) -PathType Leaf)) {
                throw "Incomplete irradiance profile. Missing $required"
            }
        }
        $launch.Env.JAXE_SHADER_REPLACE = $profile
        $launch.Env.Remove('JAXE_RADEON_LIGHTING')
    }
    $launch.Game['frame_rate'] = '0'
    # The observed run used the pre-12.16 High profile. Keep the two
    # later launcher-only quality keys out of its settings writes.
    $launch.Game['taa'] = 'default'
    $launch.Game['reflection_quality'] = 'default'
    $launch.Game['full_size_reflections'] = 'off'
    $launch.Game['directional_shadow_quality'] = 'default'
    $launch.Game.Remove('local_shadow_quality')
    $launch.Game.Remove('tex_lod_scale_global')
    $launch.Game['motion_blur'] = 'default'
    $launch.Game['upscaler_sharpening'] = '0.4'
    $launch.Summary = ($launch.Summary -replace '\b\d+ fps\b', 'uncapped') + ', irradiance limit trace'
    $e = $launch.Env
    Set-RadeonLighting $e
    $e.JAXE_PRELOAD_THREADS = '24'
    $e.JAXE_LOG = 'info'
    $e.JAXE_FRAME_RATE = '0'
    $e.Remove('JAXE_LIGHTING_TAA')
}

function Test-DualSense {
    # Windows can keep BTHENUM services present for a paired, powered-off
    # pad. Only the USB device or its HID child should displace SDL.
    $pattern = '^(?:USB|HID)\\[^\\]*VID[_&](?:0002)?054C[_&]PID[_&](?:0CE6|0DF2)(?![0-9A-F])'
    try {
        $pads = Get-CimInstance Win32_PnPEntity -Filter "Present = TRUE AND PNPDeviceID LIKE '%054C%'" -Property PNPDeviceID -ErrorAction Stop
        return [bool]($pads.PNPDeviceID -match $pattern)
    } catch {
        return [bool](Get-PnpDevice -PresentOnly -ErrorAction SilentlyContinue | Where-Object { $_.InstanceId -match $pattern } | Select-Object -First 1)
    }
}
# Trial values belong to the next normal Play only. Keep the saved Detail choices
# intact, including a manual sun override when the player tests a reset.
function Get-FlickerPlan($hw, $s, $launch) {
    if (!$launch.FlickerEngine -or $launch.Env.JAXE_RADEON_LIGHTING -eq '1' -or
        $hw.Gen -notin 'RDNA2','RDNA3','RDNA3.5','RDNA4' -or !$hw.Gpu -or
        $launch.Cmd[1] -notin 'series-s','series-x','ps5-pro' -or $s.Contains('_Bench')) { return }
    $pro = $launch.Cmd[1] -eq 'ps5-pro'
    $sun = Remove-Star $s.D_rt_directional_shadows
    $changes = @{}
    # Low GI can flicker even with a still camera and either RT sun setting.
    # Ultra reflections force High in the engine, regardless of the stored pick.
    if ($launch.Game.global_illumination_quality -eq 'low' -and $launch.Game.full_size_reflections -ne 'on') {
        $action = 'gi'
        $changes.global_illumination_quality = 'medium'
    } elseif ($launch.Cmd[1] -eq 'series-s') {
        return
    } elseif ($sun -ne 'Profile') {
        # Only an explicit test or a confirmed result may release a manual pick.
        $action = 'reset'
        $changes.rt_directional_shadows = 'default'
    } elseif ($pro) {
        $action = 'sun'
        $changes.rt_directional_shadows = 'low'
        # Mirror the RX 6000/7000 sun rule without changing the Pro console,
        # GI, BVH or an explicit regular Shadows choice.
        if ($hw.Gen -in 'RDNA2','RDNA3','RDNA3.5' -and (Remove-Star $s.D_directional_shadow_quality) -eq 'Profile') {
            $action = 'both'
            $changes.directional_shadow_quality = 'medium'
        }
    } elseif ((Remove-Star $s.D_rt_dynamic_shadows) -eq 'Profile') {
        # Series X already owns the sun value. Isolate moving shadows instead.
        $action = 'moving'
        $changes.rt_dynamic_shadows = 'off'
    } else { return }

    # Only the current engine with bundled shaders is eligible. A different
    # adapter, console or sun choice must not inherit the previous experiment.
    $gpu = $hw.Gpu -replace '[^a-zA-Z0-9]', ''
    if (!$gpu) { return }
    $key = "v1-$gpu-$($hw.Gen)-$($hw.VramGB)-$($launch.FlickerEngine)-$($launch.Cmd[1])-$action-$sun"
    $state = 'base'
    if ($s.FlickerProtection -in 'Auto','Aggressive') {
        if ($key -in ($s.FlickerSaved -split ';')) { $state = 'saved' }
        elseif ($script:flickerTrial -eq $key) { $state = 'trial' }
        elseif ($s.FlickerProtection -eq 'Aggressive' -and $action -ne 'reset') { $state = 'aggressive' }
    } else { $state = 'off' }
    [pscustomobject]@{ Key = $key; Action = $action; Changes = $changes; State = $state }
}

function Set-FlickerPlan($hw, $s, $launch) {
    $plan = Get-FlickerPlan $hw $s $launch
    if (!$plan -or $plan.State -eq 'off') { return }
    if ($plan.State -ne 'base') {
        foreach ($k in $plan.Changes.Keys) { $launch.Game[$k] = $plan.Changes[$k] }
    }
    "shadowTest=$($plan.Key) $($plan.State)"
}

# Local, bounded Play history. Index by the unique run log, even if a different
# game starts before the launcher observes the exit. Never store Extra or paths.
# Only ordinary Play on a matching engine, game, GPU and save profile.
# Keep paths, user switches and personal information out of the snapshot.
function Get-PlayRecovery($settings, $hw, $engineHash) {
    if (!$choices -or !$TitleId -or $engineHash -notmatch '^[a-f0-9]{64}$' -or
        $settings.Extra -match '(?i)JAXE_(DATA_DIR|RECOVERY_SESSION)\s*=' -or $settings.Multiplayer -eq 'On') { return }
    try {
        $game = [IO.FileInfo]::new([IO.Path]::Combine($settings.GameDir, $GameExeName))
        if (!$game.Exists) { return }
        $identity = @('v1', $Exe, $engineHash, $game.FullName, $game.Length, $game.LastWriteTimeUtc.Ticks,
            $DataRoot, $TitleId, (Get-SaveAccount), $hw.Gpu, $settings.Extra) -join [char]0
        $sha = [Security.Cryptography.SHA256]::Create()
        try { $key = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($identity))).Replace('-','') }
        finally { $sha.Dispose() }
        $path = Join-Path $Root "logs\launcher\play-$key.json"
        $picks = [ordered]@{}
        foreach ($k in 'Resolution','Upscaler','UpscaleQuality','Taa','FrameRate','FrameGen','AntiLag',
            'Window','Hdr','Ultrawide','FsrVersion','RayTracing','VSync','StreamBudget','Compile',
            'MemoryManagement','D_texture_detail','D_texture_streaming_quality','D_lod_scale',
            'D_reflection_quality','D_full_size_glass','D_full_size_water','D_screen_lighting','D_global_illumination_quality') {
            if ($choices.Contains($k) -and $settings[$k] -in $choices[$k]) { $picks[$k] = [string]$settings[$k] }
        }
        if (!$picks.Count) { return }
        $gpuRetry = $true
        foreach ($kv in ($settings.Extra -split ';')) {
            if ($kv.Trim() -match '^JAXE_GPU_RECOVERY=(.*)$') {
                $gpuRetry = $Matches[1].Trim() -in '1','true','on','auto'
            }
        }
        $gpuRetry = $gpuRetry -and $settings.Extra -notmatch '(?:^|;)\s*JAXE_(FRAME_RATE|FRAME_GENERATION|FRAME_GENERATOR|XESS_FG)='
        $plan = @{ Path=$path; Picks=$picks; Retry=$null; Good=$null; GpuRetry=$gpuRetry }
        if (![IO.File]::Exists($path) -or [IO.FileInfo]::new($path).Length -gt 16384) { return $plan }
        $prior = [IO.File]::ReadAllText($path) | ConvertFrom-Json -ErrorAction Stop
        if ($null -ne $prior.HangUtc) {
            # Same profile, engine, adapter and settings. Consume the offer
            # before prompting, even on decline or an interrupted retry.
            $good = [ordered]@{}
            foreach ($k in $picks.Keys) {
                if ($prior.Good.$k -is [string] -and $prior.Good.$k -in $choices[$k]) {
                    $good[$k] = $prior.Good.$k
                }
            }
            if ($good.Count -eq $picks.Count) { $plan.Good = $good }
            Save-PlayRecovery $plan $null
            $age = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() - [long]$prior.HangUtc
            if (!$gpuRetry -or $age -lt 0 -or $age -gt 86400) { return $plan }
            foreach ($k in $picks.Keys) {
                if ($prior.Failed.$k -isnot [string] -or $picks[$k] -ne $prior.Failed.$k) { return $plan }
            }
            if ('30' -notin $choices.FrameRate -or 'Off' -notin $choices.FrameGen) { return $plan }
            $copy = @{}
            foreach ($k in $settings.Keys) { $copy[$k] = $settings[$k] }
            $copy.FrameRate = '30'
            $copy.FrameGen = $copy.AmdNrFgMode = 'Off'
            # Omitting the switch would select all trials again.
            $keep = @(($settings.Extra -split ';') | Where-Object { $_.Trim() -and $_ -notmatch '^\s*JAXE_DRIVING_TRIALS=' })
            $copy.Extra = ($keep + 'JAXE_DRIVING_TRIALS=0') -join ';'
            if ($settings.FrameRate -eq '30' -and $settings.FrameGen -eq 'Off' -and
                (!$settings.AmdNrFgMode -or $settings.AmdNrFgMode -eq 'Off') -and
                $settings.Extra -match '(?:^|;)\s*JAXE_DRIVING_TRIALS=0\s*(?:;|$)') { return $plan }
            $message = TL 'msg.gpuRetry' 'The GPU hung. Try 30 FPS with frame generation and driving trials off for one launch? Saved settings stay unchanged.'
            if ((Show-Msg $message 'YesNo' 'Question') -eq 'Yes') { $plan.Retry = $copy }
            return $plan
        }
        $good = [ordered]@{}
        $changed = $false
        $sameFailure = $true
        foreach ($k in $picks.Keys) {
            if ($prior.Good.$k -isnot [string] -or $prior.Good.$k -notin $choices[$k]) { return $plan }
            $good[$k] = $prior.Good.$k
            if ($picks[$k] -ne $good[$k]) { $changed = $true }
            if ($picks[$k] -ne $prior.Failed.$k) { $sameFailure = $false }
        }
        $plan.Good = $good
        if ($prior.Failed) {
            # Consume before offering the retry. A second failure cannot loop.
            Save-PlayRecovery $plan $null
            if ($changed -and $sameFailure) {
                $message = TL 'msg.playRecovery' 'The last start failed. Use the last working graphics settings for this game only? Your saved settings stay unchanged.'
                if ((Show-Msg $message 'YesNo' 'Question') -eq 'Yes') {
                    $copy = @{}
                    foreach ($k in $settings.Keys) { $copy[$k] = $settings[$k] }
                    foreach ($k in $good.Keys) { $copy[$k] = $good[$k] }
                    $plan.Retry = $copy
                }
            }
        }
        return $plan
    } catch { Write-Verbose $_; return $plan }
}

function Save-PlayRecovery($plan, $failed, $hangUtc = $null) {
    $path = $plan.Path
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    $tmp = "$path.$([guid]::NewGuid().ToString('N')).tmp"
    try {
        $snapshot = @{Good=$plan.Good; Failed=$failed}
        if ($null -ne $hangUtc) { $snapshot.HangUtc = $hangUtc }
        $text = $snapshot | ConvertTo-Json -Depth 3 -Compress
        [IO.File]::WriteAllText($tmp,$text)
        if ([IO.File]::Exists($path)) { [IO.File]::Replace($tmp,$path,[NullString]::Value) }
        else { [IO.File]::Move($tmp,$path) }
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
}

function Complete-PlayRecovery($plan, [string]$text, $code) {
    if (!$plan -or $plan.Retry -or $null -eq $code) { return }
    # The terminal host error must carry DXGI_ERROR_DEVICE_HUNG. Check
    # before the world marker can promote a failed session to known good.
    if ($plan.GpuRetry -and $code -ne 0 -and $text -match '(?im)^(?:jaxe: host GPU failure:|[0-9T:.-]+Z +ERROR jaxe_gpu::host: [^\r\n]{0,512}?device removed:)[^\r\n;]{0,512}?\b0x887A0006\b') {
        Save-PlayRecovery $plan $plan.Picks ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
        return
    }
    $world = $text -match '(?m)^[0-9T:.-]+Z +INFO jaxe_hle::benchfly: play world confirmed\r?$'
    # Use the same rendering threshold as Tune. First Present and a single
    # loading frame are insufficient. Count each timestamp only once.
    $frames = [regex]::Matches($text, '(?m)^([0-9T:.-]+Z) +INFO jaxe_gpu::host: [0-9.]+ fps, [^\r\n]{1,768}?, ([0-9]{1,10}) draws/frame')
    $seen = @{}
    foreach ($row in $frames) {
        if ([long]$row.Groups[2].Value -ge 1500) { $seen[$row.Groups[1].Value] = 1 }
        if ($world -and $seen.Count -ge 3) {
            $plan.Good = $plan.Picks
            Save-PlayRecovery $plan $null
            return
        }
    }
    if ($plan.Good -and $code -ne 0 -and !$seen.Count -and $text.Contains('jaxe_gpu::session: boot stage=')) {
        Save-PlayRecovery $plan $plan.Picks
    }
}

function Write-PlayHistory([string]$Log, [string]$State, $Launch, $ExitCode, $Recovery) {
    if (!$Log -or [IO.Path]::GetFileName($Log) -notmatch '^run-([0-9]{8}-[0-9]{6})\.log\.err$') { return }
    $stamp = $Matches[1]
    $dir = Join-Path $Root 'logs\launcher'
    $file = Join-Path $dir 'play-history.csv'
    $temp = "$file.$([guid]::NewGuid().ToString('N')).tmp"
    try {
        [void][IO.Directory]::CreateDirectory($dir)
        $entries = @()
        if ([IO.File]::Exists($file)) { $entries = @(Import-Csv -LiteralPath $file -ErrorAction Stop) }
        if ($Launch) {
            $e = $Launch.Env
            $row = [pscustomobject][ordered]@{
                Run = $stamp; State = $State; ExitCode = ''; LastBoot = ''; BootMs = ''
                FrameRate = $(if ($Launch.Game.frame_rate -match '^[0-9]{1,4}$') { $Launch.Game.frame_rate })
                Upscaler = $(if ($e.JAXE_UPSCALER -in 'fsr','xess','off','dlss') { $e.JAXE_UPSCALER })
                FrameGen = $(if ($e.JAXE_XESS_FG -match '^[2-9]$') { "xess-$($e.JAXE_XESS_FG)x" }
                    elseif ($e.JAXE_FRAME_GENERATOR -in 'fsr','dlss' -and $e.JAXE_FRAME_GENERATION -match '^[2-9]x$') {
                        "$($e.JAXE_FRAME_GENERATOR)-$($e.JAXE_FRAME_GENERATION)"
                    } else { 'off' })
                LastFps = ''; Ge100ms = ''; Ge500ms = ''
            }
            $entries = @($row) + @($entries | Where-Object Run -ne $stamp | Select-Object -First 19)
        } else {
            $row = $entries | Where-Object Run -eq $stamp | Select-Object -First 1
            if (!$row) { return }
            $row.State = $State
            if ($null -ne $ExitCode) { $row.ExitCode = [int]$ExitCode }
            # Read bounded startup and trailing samples. Older engines may have neither.
            if ([IO.File]::Exists($Log)) {
                $reader = [IO.StreamReader]::new([IO.File]::Open($Log,'Open','Read','ReadWrite'))
                try {
                    # The normal device and shader reports can exceed 200 KiB
                    # before first_scene. Bound the exit read even with tracing.
                    $buffer = [char[]]::new(524288)
                    $head = [string]::new($buffer,0,$reader.ReadBlock($buffer,0,$buffer.Length))
                    $tail = ''
                    if (!$reader.EndOfStream) {
                        $head = $head.Substring(0, $head.LastIndexOf("`n") + 1)
                        $reader.DiscardBufferedData()
                        [void]$reader.BaseStream.Seek(-65536, [IO.SeekOrigin]::End)
                        $tail = $reader.ReadToEnd()
                    }
                    $text = ($head + "`n" + $tail) -replace '\x1b\[[0-9;]*m',''
                    $last = [Text.RegularExpressions.RegexOptions]::RightToLeft
                    $boot = [regex]::Match($text,'jaxe_gpu::session: boot stage=(start|prepared|mapped|device|title|first_present|first_scene) elapsed_ms=([0-9]+)',$last)
                    if ($boot.Success) { $row.LastBoot = $boot.Groups[1].Value; $row.BootMs = $boot.Groups[2].Value }
                    $totals = [regex]::Match($text,'jaxe_gpu::host: hitch totals ge100_ms=([0-9]+) ge500_ms=([0-9]+)',$last)
                    if ($totals.Success) { $row.Ge100ms = $totals.Groups[1].Value; $row.Ge500ms = $totals.Groups[2].Value }
                    $fps = [regex]::Match($text,'jaxe_gpu::host: ([0-9]+\.[0-9]+) fps,',$last)
                    if ($fps.Success) { $row.LastFps = $fps.Groups[1].Value }
                    if ($Recovery) {
                        try { Complete-PlayRecovery $Recovery $text $ExitCode } catch { Write-Verbose $_ }
                    }
                } finally { $reader.Dispose() }
            }
        }
        $options = @{}
        if ($PSVersionTable.PSVersion.Major -lt 6) { $options.NoTypeInformation = $true }
        $entries | Export-Csv -LiteralPath $temp -Encoding UTF8 -ErrorAction Stop @options
        if ([IO.File]::Exists($file)) { [IO.File]::Replace($temp,$file,[NullString]::Value) }
        else { [IO.File]::Move($temp,$file) }
    } catch { Write-Verbose $_ }
    finally { if ([IO.File]::Exists($temp)) { Remove-Item -LiteralPath $temp -ErrorAction SilentlyContinue } }
}

function Get-RecipeId($settings, $hw, $engineHash) {
    $game = [IO.FileInfo]::new([IO.Path]::Combine($settings.GameDir,$GameExeName))
    if (!$game.Exists -or $engineHash -notmatch '^[a-f0-9]{64}$') { return }
    # Never replay an arbitrary path, DLL choice or Advanced variable. Bind
    # to the same session inputs without copying private values into JSON.
    $inputs = @('launch-v1',$TitleId,$game.FullName,$game.Length,$game.LastWriteTimeUtc.Ticks,
        $DataRoot,$Cache,$hw.Gpu,$engineHash,$settings.Extra,$settings.Mods,$settings.Multiplayer,
        $settings.ModMenu,$settings.Kerosene,$settings.Engine,$(foreach ($k in $ModCatalog.Keys) { $settings[$k] })) -join [char]0
    if ($settings.GraphicsDriver -eq 'RADV (Experimental)') { $inputs += [string][char]0 + 'RADV' }
    if ($settings.Kerosene -eq 'On' -and $settings.KeroseneChannel -eq 'Latest upstream') {
        $inputs += [string][char]0 + 'Latest upstream'
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($inputs))).Replace('-','') }
    finally { $sha.Dispose() }
}

function Get-RecipeKeys($settings) {
    foreach ($k in $choices.Keys) {
        if ($k -match '^(?:D_\w+|Console|Resolution|Upscaler|UpscaleQuality|Taa|FrameRate|FrameGen|AntiLag|Profile|ProfileRules|Window|CameraFov|DrawDistance|CrowdDensity|Anisotropy|Hdr|HdrPaperWhite|VSync|Ultrawide|FsrVersion|RayTracing|StreamBudget|Compile|CompileThreads|MemoryManagement|ShaderOptimizer|WaveWidth|Intro|FsrFgPacing|Vignette|DepthOfField|SpeckleFilter|HeatHaze|LensEffects|WeatherFix|RainFix|Ultimate|TrafficDensity|FastSimulation|BackgroundFps|PauseFps|LoadingFps|Controls|CrashFix|DirectObjects|FirstPerson|Fw\w+|MeshGuard|Overlay|OverlayCorner|Prompts|SmoothOnce|UploadMode)$' -and
            $settings.Contains($k) -and $settings[$k] -in $choices[$k]) { $k }
    }
}

function Save-PlayRecipe($settings, $hw, $engineHash) {
    $identity = Get-RecipeId $settings $hw $engineHash
    if (!$identity -or !$choices) { return }
    $values = [ordered]@{}
    foreach ($k in Get-RecipeKeys $settings) { $values[$k] = [string]$settings[$k] }
    if (!$values.Count) { return }
    $record = @{Version=1; Identity=$identity; Values=$values}
    Write-ProfileRecord "$Root\logs\launcher\last-play.json" ($record | ConvertTo-Json -Compress)
}

function Restore-PlayRecipe($settings, $hw) {
    $path = "$Root\logs\launcher\last-play.json"
    if (![IO.File]::Exists($path) -or [IO.FileInfo]::new($path).Length -gt 65536) { throw 'No previous Play configuration is available.' }
    $record = [IO.File]::ReadAllText($path) | ConvertFrom-Json -ErrorAction Stop
    $hash = (Get-FileHash -LiteralPath $ExeMain -Algorithm SHA256 -ErrorAction Stop).Hash
    $identity = Get-RecipeId $settings $hw $hash
    if ($record.Version -ne 1 -or !$identity -or $record.Identity -cne $identity -or
        ![IO.Directory]::Exists($DataRoot) -or ![IO.Directory]::Exists($Cache)) {
        throw 'The build, GPU, save profile, cache or overrides changed. Use normal Play.'
    }
    $copy = [ordered]@{}
    foreach ($k in $settings.Keys) { $copy[$k] = $settings[$k] }
    $allowed = @(Get-RecipeKeys $settings)
    $count = 0
    foreach ($entry in $record.Values.PSObject.Properties) {
        $key = $entry.Name
        if ($key -notin $allowed -or $entry.Value -isnot [string] -or $entry.Value -notin $choices[$key]) {
            throw 'The previous configuration contains an unsupported setting.'
        }
        $copy[$key] = $entry.Value
        $count++
    }
    if (!$count -or (Select-PlayEngine $hw $copy) -ne $ExeMain) { throw 'This configuration needs a different engine.' }
    $copy
}

function Get-LaunchPreview($settings, $hw, $launch, $engine, $arguments, [switch]$Resolved) {
    if (!$engine) { $engine = Get-DriverEngine $settings (Select-PlayEngine $hw $settings) }
    if (!$launch) { $launch = Get-Launch $hw $settings -ForGame }
    $game = [IO.Path]::Combine($settings.GameDir,$GameExeName)
    $hash = if ([IO.File]::Exists($game)) {
        try { (Get-FileHash -LiteralPath $game -Algorithm SHA256 -ErrorAction Stop).Hash } catch { 'unreadable' }
    } else { 'missing' }
    $extra = @{}
    foreach ($kv in ($settings.Extra -split ';')) {
        if ($kv.Trim() -match '^(JAXE_\w+|APU_WORKERS|DSP_THREAD)=(.*)$') {
            $key = $Matches[1].ToUpperInvariant()
            if (!$key.StartsWith('JAXE_')) { $key = 'JAXE_' + $key }
            $extra[$key] = $Matches[2].Trim()
        }
    }
    $values = @{}
    if ($Resolved) {
        foreach ($item in Get-ChildItem Env:JAXE_*) { $values[$item.Name] = $item.Value }
    } else {
        $values.JAXE_DATA_DIR = $DataRoot
        $values.JAXE_CACHE_DIR = $Cache
        $values.JAXE_GAME_DIR = $settings.GameDir
        $values.JAXE_LAUNCHER_DIR = $Root
        if ($settings.Intro -eq 'Skip') { $values.JAXE_STARTUP_PROFILE = Join-Path $Root 'bench\save' }
        foreach ($key in $launch.Env.Keys) { $values[$key] = $launch.Env[$key] }
        $arguments = @('run', ('"' + $game + '"'), '--execute') + $launch.Cmd + @('--')
        if ($settings.Intro -eq 'Skip') { $arguments += '-skipToIIS' }
        'Dry run. Package fallbacks and connected devices are resolved during Play.'
    }
    "Save profile  $script:IdentityName"
    "Engine  $engine"
    "Game SHA-256  $hash"
    "Command  $($arguments -join ' ')"
    $launch.Summary
    ''
    'Game settings'
    foreach ($key in ($launch.Game.Keys | Sort-Object)) { "$key = $($launch.Game[$key])" }
    ''
    'Engine switches'
    foreach ($key in (@($values.Keys) + @($extra.Keys) | Sort-Object -Unique)) {
        if ($key -eq 'JAXE_SAVE_IDENTITIES') { continue }
        $origin = if (!$extra.ContainsKey($key)) { 'launcher' }
            elseif (!$values.ContainsKey($key)) { 'ignored' }
            elseif ($extra[$key] -ceq [string]$values[$key]) { 'advanced' }
            else { 'overridden' }
        $line = Protect-ReportSecrets "$key=$($values[$key])"
        "[$origin] $line"
    }
}

function Confirm-LaunchPreview([string[]]$lines) {
    $dlg = New-UiDialog (TL 'tool.Preview Launch' 'Preview Launch') 790 610 -Resizable
    $tb = New-Object Windows.Controls.TextBox
    $tb.IsReadOnly = $true
    $tb.FontFamily = Sty 'Mono'
    $tb.VerticalScrollBarVisibility = 'Auto'
    $tb.HorizontalScrollBarVisibility = 'Auto'
    $tb.Text = $lines -join [Environment]::NewLine
    [void]$dlg.Body.Children.Add($tb)
    [void](Add-DialogButton $dlg (TL 'tk.cancel' 'Cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    [void](Add-DialogButton $dlg (TL 'preview.play' 'Start game') 'BtnAccent' { [Windows.Window]::GetWindow($this).DialogResult = $true })
    $dlg.Win.ShowDialog() -eq $true
}

# Cyboman dll-2026-11-22 for RX 6000/7000. Never replace the shared stock runtime.
$NativeFsrHashes = @{
    rx6000 = '08dfca86c15bb1d4e8d12740e68df6f054f12434f0d9d254a76387b86a621ea0'
    rx7000 = 'bc0d8dafcebc44f89b98febcd45442f02231f9a5d68f3265b364a04efb96b067'
}
# A separate approval takes precedence over the known 4.1.2R4 build.
function Get-Fp8Pin {
    if (!(Test-Path -LiteralPath "$Root\fp8-exact.sha256" -ErrorAction Stop)) {
        return '036aaf8898da9d08bcfe985f391e64cf8f6dd2ece9e69525c161d5fdf7e05681'
    }
    $file = Get-Item -LiteralPath "$Root\fp8-exact.sha256" -Force -ErrorAction Stop
    if ($file.PSIsContainer -or $file.Length -gt 68 -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint) { return '' }
    $pin = [IO.File]::ReadAllText($file.FullName).Trim()
    if ($pin -match '^[0-9a-f]{64}$') { return $pin }
    return ''
}
function Resolve-NativeFsrPath($settings, $hardware, $launch) {
    $stock = "$Bin\fsr"
    $fp8 = $settings.Upscaler -eq 'FSR 4 FP8 Exact (RX 9000)'
    if (!$fp8 -and $settings.Upscaler -ne 'FSR 4 INT8 Exact (RX 6000/7000)') { return $stock }
    if ($settings.AmdNrEnabled -eq 'On' -or $settings.Multiplayer -eq 'On' -or
        $launch.Env.JAXE_NATIVE_NR -or $launch.Env.JAXE_FSR_PATH -or
        $launch.AmdNr -or $launch.Opti -or $script:OwnOpti -or
        $launch.Env.JAXE_UPSCALER -ne 'fsr' -or $launch.Game.fsr_version -ne '4.1' -or
        (Test-Path -LiteralPath "$Bin\OptiScaler.ini") -or
        $launch.Env.JAXE_FSR_VERSION -match '^3(\.|$)' -or $launch.Env.JAXE_RECOVERY_SESSION) { return $stock }

    if (!$hardware.IsAMD) { return $stock }
    if ($fp8) {
        if ($hardware.Gen -ne 'RDNA4' -or $hardware.Gpu -notmatch '\bRX\s*9\d{3}') {
            $launch.Summary += ', FP8 Exact skipped (offline RX 9000 only)'
            return $stock
        }
        $family = 'rx9000'
    } elseif ($hardware.Gen -eq 'RDNA2' -and $hardware.Gpu -match '\bRX\s*6\d{3}') { $family = 'rx6000' }
    elseif ($hardware.Gen -eq 'RDNA3' -and $hardware.Gpu -match '\bRX\s*7\d{3}') { $family = 'rx7000' }
    else { return $stock }

    # The loader discovers sibling DLLs, including frame generation. Keep the directory
    # limited to these three files and require matching companions after Jaxe updates.
    $folder = "$Bin\fsr-exact\$family"
    try {
        foreach ($dir in "$Bin\fsr-exact",$folder) {
            if ((Get-Item -LiteralPath $dir -Force -ErrorAction Stop).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'linked folder' }
        }
        $pin = if ($fp8) { Get-Fp8Pin } else { $NativeFsrHashes[$family] }
        if ($fp8 -and (!$pin -or $pin -eq $StockFsr412Hash -or
            (Get-Sha256 "$stock\amd_fidelityfx_upscaler_dx12.dll") -ne $StockFsr412Hash)) { throw 'unsupported FP8 runtime' }
        $files = @(Get-ChildItem -LiteralPath $folder -Force -ErrorAction Stop)
        if ($files.Count -ne 3) { throw 'expected three files' }
        foreach ($part in 'loader','framegeneration','upscaler') {
            $name = "amd_fidelityfx_${part}_dx12.dll"
            $entry = Get-Item -LiteralPath "$folder\$name" -Force -ErrorAction Stop
            if ($entry.PSIsContainer -or ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw $name }
            $expected = if ($part -eq 'upscaler') { $pin } else { Get-Sha256 "$stock\$name" }
            if (!$expected -or (Get-Sha256 $entry.FullName) -ne $expected) { throw $name }
        }
    } catch {
        if ($fp8 -and !$NoGui) { Show-Toast (TL 'help.Fp8Exact' $help.Fp8Exact) 'E946' }
        $launch.Summary += $(if ($fp8) { ', FP8 Exact missing or unverified (stock)' } else { ', FSR Exact files missing or mismatched (stock)' })
        return $stock
    }
    $launch.Env.JAXE_UPSCALER_VARIANT = if ($fp8) { 'fp8-exact' } else { 'exact' }
    $launch.Env.JAXE_UPSCALER_MODULE = "$folder\amd_fidelityfx_upscaler_dx12.dll"
    $launch.Summary += $(if ($fp8) { ", native FSR 4 FP8 Exact requested ($family)" } else { ", native FSR Exact requested ($family)" })
    $folder
}

function Start-Game($s, $hw, [string]$TuneInput, [switch]$Review, [switch]$Replay) {
    # A second Play (a key, another button) while the window waits for a download of this one's would start it twice.
    if ($script:bgBusy -or $script:closing -or ($script:tuning -and !$TuneInput)) { return }
    $savedSettings = $s
    if ($script:IdentityHome -and !$s.Contains('_Bench') -and !$TuneInput) {
        Set-SaveIdentity (Get-ActiveIdentity)
        if ($script:ActiveIdentity -ne 'default' -and $s.Extra -match '(?:^|;)\s*JAXE_DATA_DIR=') {
            throw 'Remove JAXE_DATA_DIR before using a named save profile.'
        }
    }
    if ($Replay) {
        if ($NoGui -or $TuneInput -or $s.Contains('_Bench') -or [IO.File]::Exists("$ExeMain.new")) { throw 'Use ordinary Play first.' }
        $s = Restore-PlayRecipe $s $hw
    }
    if ($script:Rx6700Test -and !$s.Contains('_Bench')) {
        # These choices only affect this launch. Keep the saved settings intact.
        $oneRun = @{}
        foreach ($k in $s.Keys) { $oneRun[$k] = $s[$k] }
        $s = $oneRun
        $s.Engine = 'Auto'
        $s.Profile = 'RX 6000'
        $s.GenericProfile = 'Off'
        $s.ModMenu = 'On'
        $s.StreamBudget = 'Auto'
    }
    Use-Engine $hw $s
    if (($script:MeshGuardTest -or $script:MeshLaneTest -or $script:Rx6700Test) -and $Exe -ne $ExeMain) {
        throw 'Mesh diagnostics need the current engine. The launcher selected the legacy executable.'
    }
    if (-not (Test-Ready $s)) { return }
    # Play can beat the next timer tick. Collect the old process before
    # creating another run log or replacing its handle, including on restart.
    if ($script:gameTimer -and (($script:playProcess -and $script:playProcess.HasExited) -or $script:crashChecks.Count)) {
        Update-GameRunning
        if ($script:closing) { return }
    }
    # A newer build put beside the exe while the game ran (it cannot be replaced then) takes its place now.
    if (Test-Path -LiteralPath "$Exe.new") { Move-Item -LiteralPath "$Exe.new" $Exe -Force }
    Remove-OldMods
    # The mod menu (VISE) and multiplayer (sixm) together crashed at start until VISE's core was rebuilt
    # (vise-patched\vise_core.dll); without that file the mod menu still stays out while multiplayer is on.
    $viseFixed = Test-Path -LiteralPath (Join-Path $Root 'vise-patched\vise_core.dll')
    $viseOn = $s.ModMenu -eq 'On' -and ($s.Multiplayer -ne 'On' -or $viseFixed)
    $script:viseWhy = 'it is not available (offline?).'
    # (the window closed while it waited for the mod menu's download: nothing is said, and below no game is started)
    $viseDeployed = $viseOn -and (Set-Vise $true -Multiplayer:($s.Multiplayer -eq 'On'))
    if (!$viseOn) { [void](Set-Vise $false) }
    if ($script:closing) { return }
    if ($s.Multiplayer -eq 'On' -and !$viseDeployed -and $script:viseRemoveFailed) {
        $busy = 'Could not remove VISE for multiplayer. Close programs using its files and retry.'
        if ($script:i18n) { $busy = TL 'msg.viseBusy' $busy }
        Show-Msg $busy 'OK' 'Warning' | Out-Null
        return
    }
    if ($viseOn -and !$viseDeployed) {
        if ($script:viseConflict) { Show-Msg $script:viseWhy 'OK' 'Warning' | Out-Null }
        else { Show-Msg "The mod menu (VISE) could not be used: $($script:viseWhy)`nThe game starts without it." | Out-Null }
    }
    elseif (!$viseOn -and $s.ModMenu -eq 'On' -and $script:uiReadyForMsg) {
        Show-Msg (TL 'msg.viseMultiplayer' 'VISE was skipped because the multiplayer compatibility file is missing. Turn off Multiplayer or restore the complete Jaxe release to use the menu.') 'OK' 'Warning' | Out-Null
    }
    # The window was closed while it waited for the mod menu's download: no game is started from a closed launcher.
    if ($script:closing) { return }
    if ($s.Multiplayer -eq 'On' -and $s.Mods -eq 'Off') { Show-Msg 'To use multiplayer, turn on Mods (mods folder) on the Mods page. The game starts without it.' | Out-Null }
    elseif ($s.Multiplayer -eq 'On' -and -not (Set-Sixm $true)) { Show-Msg 'Multiplayer (FasterMP) could not be downloaded (offline?). The game starts without it.' | Out-Null }
    if ($s.Multiplayer -ne 'On') { [void](Set-Sixm $false) }
    # Kerosene loads through the mods folder; tested with multiplayer and the mod menu together (12-11).
    $keroOn = $s.Kerosene -eq 'On' -and $s.Mods -ne 'Off' -and ($s.Multiplayer -ne 'On' -or $viseFixed)
    $keroInstalled = $keroOn -and (Set-Kerosene $true)
    if ($keroOn -and !$keroInstalled) {
        Show-Msg 'Kerosene could not be installed or activated. Close the game and retry Tools > Update Kerosene.' | Out-Null
        # A previous channel may still be deployed. Do not silently run it after a failed switch.
        if ([IO.File]::Exists("$Root\mods\Kerosene.asi")) { return }
    }
    if (-not $keroOn) { [void](Set-Kerosene $false) }
    if ((Set-Addons $s $viseDeployed) -eq $false -or $script:closing) { return }
    if (-not (Get-Agility)) { Show-Msg "bin\D3D12 is not the DirectX 12 Agility SDK $AgilityVer this build runs with. The game may not start. Check your connection and folder permissions, then retry Tools > Update DirectX." 'OK' 'Warning' | Out-Null }
    if (-not $TuneInput) { Initialize-Cache }
    # Keep the benchmark preset or explicit test override across the Play form refresh.
    if ($s.Contains('_Bench')) { $benchIntro = $s.Intro }
    # Sync-FromGame reads the window, which would replace the current Tune step with the player's picks.
    if (!$TuneInput -and !$Replay) { [void](Sync-FromGame) }
    if ($s.Contains('_Bench')) { $s.Intro = $benchIntro }
    $engineHash = try { (Get-FileHash -LiteralPath $Exe -Algorithm SHA256 -ErrorAction Stop).Hash } catch { 'unknown' }
    $plan = $null
    if (!$Replay -and !$TuneInput -and !$s.Contains('_Bench') -and !$NoGui -and $Exe -eq $ExeMain -and
        !$script:Rx6700Test -and !$script:MeshLaneTest -and !$script:MeshGuardTest) {
        $plan = Get-PlayRecovery $s $hw $engineHash
        if ($plan.Retry) { $s = $plan.Retry }
    }
    # As in Start-Compile, clear the previous child's switches before resolving
    # this launch. Otherwise Set-StreamPolicy sees stale values as overrides.
    Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" -ErrorAction SilentlyContinue }
    $l = Get-Launch $hw $s -ForGame:(!$TuneInput -and !$s.Contains('_Bench')) -Menus @{ Vise = $viseDeployed; Kerosene = $keroInstalled }
    try { $driverEngine = Initialize-DriverEngine $s $Exe $l.DriverAdapter }
    catch { if ($NoGui) { throw }; Show-Msg $_.Exception.Message 'OK' 'Error' | Out-Null; return }
    # DX12 imports the proxy beside jaxe.exe. RADV runs one directory lower.
    # Request the shared proxy only for this Play, after Set-Vise verified it.
    if ($driverEngine -ne $Exe -and $viseDeployed -and $s.Multiplayer -ne 'On' -and !$TuneInput -and !$s.Contains('_Bench')) {
        $l.Cmd += '--radv-vise'
    }
    if ($plan -and !$TuneInput -and !$s.Contains('_Bench')) { $l.Env.JAXE_PLAY_ENTRY = '1' }
    $l.Env.Remove('JAXE_SAVE_IDENTITIES')
    if ($script:IdentityHome -and !$TuneInput -and !$s.Contains('_Bench') -and !$l.Env.JAXE_DATA_DIR) {
        $l.Env.JAXE_SAVE_IDENTITIES = Get-IdentityList
    }
    # The drive benchmark has its own complete profile. Normal launches can
    # read just the two setup containers when the player has none.
    $skipStartup = $s.Intro -eq 'Skip'
    if ($skipStartup -and !$s.Contains('_Bench')) {
        $l.Env.JAXE_STARTUP_PROFILE = Join-Path $Root 'bench\save'
    } else { $l.Env.Remove('JAXE_STARTUP_PROFILE') }
    if ($s.Contains('_Bench')) {
        try { Initialize-BenchmarkSave $l.Env.JAXE_DATA_DIR }
        catch {
            Write-Verbose $_
            $message = 'Benchmark stopped. Could not prepare save SARC0015. Extract the full release including bench\save to a writable folder and check the game folder.'
            if ($NoGui) { throw $message }
            Show-Msg (TL 'msg.benchSave' $message) 'OK' 'Error' | Out-Null
            return
        }
    } elseif (!$l.Env.JAXE_DATA_DIR) { Install-BundledSave }
    # Keep the temporary script out of the player's saved Advanced switches.
    if ($TuneInput) { $l.Env.JAXE_INPUT_SCRIPT = $TuneInput }
    Set-StoryQuicksave $l.Env $s $viseDeployed
    $bundledTrace = $script:IrradianceLimit -and !$script:standaloneLighting
    if (($bundledTrace -or $l.Env.JAXE_RADEON_LIGHTING -eq '1') -and !(Test-RadeonLightingFiles (Join-Path $Bin 'shader-replace'))) {
        Show-Msg 'Radeon lighting shaders are missing. Extract the complete release, including bin\shader-replace\radeon-lighting, or set JAXE_RADEON_LIGHTING=0 in Advanced variables to play without the fix.' 'OK' 'Error' | Out-Null
        return
    }
    # A DualSense connected: its adaptive triggers, light bar, R2 notch, haptics and touchpad come from jaxe's own HID
    # reader, which only runs while SDL does not read the pads; SDL is pointed at an empty folder so it stays out.
    # Any other pad keeps SDL. JAXE_DS_TRIGGERS=0 or JAXE_DUALSENSE=0 in Extra keeps SDL too.
    if ("$($s.Extra)" -notmatch '(?i)JAXE_(DS_TRIGGERS|DUALSENSE)\s*=\s*(0|off|false|no)\b') {
        $ds = Invoke-Background (Get-Command Test-DualSense).ScriptBlock @() 5 -DelayBusy
        if ($script:closing) { return }
        if ($ds) { $l.Env.JAXE_SDL_PATH = Join-Path $Bin 'no-sdl' }
    }
    if ($l.Env.JAXE_ULTRAWIDE) { New-Item -ItemType Directory -Force $UwDir | Out-Null }
    $needXess = ($l.Env.JAXE_UPSCALER -eq 'xess' -or $l.Env.JAXE_XESS_FG -or ($l.Opti -and $l.Opti.Mode -eq 'xefg') -or ($l.AmdNr -and $l.AmdNr.FgMode -like 'XeFG*'))
    if (($needXess -or $l.AmdNr -or $l.Opti.Mode -eq 'anr') -and !$s.Contains('_Bench') -and !$TuneInput) {
        Update-PlayPackages $l $needXess
        if ($script:closing) { return }
    }
    if ($needXess -and -not (Get-Xess)) {
        Show-Msg "Intel's XeSS files could not be downloaded (offline?). FSR is used instead this time." | Out-Null
        if ($l.Env.JAXE_UPSCALER -eq 'xess') {
            $l.Env.JAXE_UPSCALER = 'fsr'
            if ($l.Opti) { $l.Opti.Upscaler = 'fsr' }
            if ($l.AmdNr) { $l.AmdNr.Upscaler = 'fsr' }
        }
        if ($l.Env.JAXE_XESS_FG -or ($l.Opti -and $l.Opti.Mode -eq 'xefg') -or ($l.AmdNr -and $l.AmdNr.FgMode -like 'XeFG*')) {
            if ($l.Env.Contains('JAXE_XESS_FG')) { $l.Env.Remove('JAXE_XESS_FG') }
            if ($l.Env.Contains('JAXE_XESS_FG_UNCAPPED')) { $l.Env.Remove('JAXE_XESS_FG_UNCAPPED') }
            if ($l.Opti -and $l.Opti.Mode -eq 'xefg') { $l.Opti = $null }
            if ($l.AmdNr -and $l.AmdNr.FgMode -like 'XeFG*') { $l.AmdNr.FgMode = 'Off'; $l.AmdNr.Count = 0 }
            $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
            $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
            if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
        }
    }
    if ($l.AmdNr) {
        if (-not (Test-AmdNr)) {
            if ((Show-Msg "AMD-NR Suite ($AmdNrVer, 430 MB) is not downloaded yet. Download and install it now?`n`nNo: start without AMD-NR this time." 'YesNo' 'Question') -eq 'Yes') {
                if (-not (Get-AmdNr)) { Show-Msg 'AMD-NR Suite could not be downloaded (offline?). Starting without AMD-NR this time.' 'OK' 'Warning' | Out-Null; $l.AmdNr = $null }
            } else { $l.AmdNr = $null }
        }
        if ($script:closing) { return }
        if (-not $l.AmdNr -and $l.Env.Contains('JAXE_XESS_FG') -and [int]$l.Env.JAXE_XESS_FG -gt 4) {
            $l.Env.Remove('JAXE_XESS_FG'); $l.Env.Remove('JAXE_XESS_FG_UNCAPPED')
        }
    }
    if ($l.Opti -and $l.Opti.Mode -eq 'anr' -and -not (Get-Anr)) {
        Show-Msg "Apex ANR FG could not be downloaded (offline?). FSR 2x is used instead this time." | Out-Null
        $l.Opti = $null
        $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
        $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
        if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
    }
    $script:OwnOpti = $false; $script:OwnOptiFg = $false
    if ($l.Opti.Mode -eq 'noexcuse' -and ($plan.Retry -or $Replay)) {
        $l.Opti = $null
        $l.Summary += ', NoExcuse-SR skipped (recovery)'
    }
    if ($l.Opti.Mode -eq 'noexcuse-fg') {
        if ($plan.Retry -or $Replay -or $TuneInput) {
            $l.Opti = $null
            $l.Summary = $l.Summary.Replace('NoExcuse-FG requested', 'NoExcuse-FG skipped (recovery or tune)')
        } elseif (!$NoGui -and !$script:fgChecked) {
            Request-NoExcuseFg
            if ($script:closing) { return }
        }
    }
    if ($s.FrameGen -ne 'NoExcuse-FG (OptiScaler)' -and $l.Opti.Mode -notin 'lite','dittosr','noexcuse') { [void](Repair-OwnOptiScaler) }
    try {
        $requestedRuntime = $l.AmdNr.Runtime
        $optiReady = if ($l.AmdNr) { Set-AmdNr $l.AmdNr $l.Env } else { Set-OptiScaler $l.Opti }
    } catch [OperationCanceledException] { return }
    if ($script:closing) { return }
    if ($requestedRuntime -and $requestedRuntime -ne 'Off' -and $l.AmdNr.Runtime -eq 'Off') {
        $l.Summary += ', neural rendering skipped (setup incomplete)'
    }
    if ($l.AmdNr) {
        if (-not $optiReady) {
            if ($script:OwnOpti -and $script:OwnOptiFg) {
                $l.Env.Remove('JAXE_XESS_FG'); $l.Env.Remove('JAXE_XESS_FG_UNCAPPED'); $l.Env.Remove('JAXE_FRAME_GENERATION'); $l.Env.Remove('JAXE_FRAME_GENERATOR')
                $l.Game['frame_generation'] = 'off'
            } elseif ($l.AmdNr.FgMode -like 'XeFG*') {
                $l.Env.JAXE_XESS_FG = 2; $l.Env.Remove('JAXE_XESS_FG_UNCAPPED')
            }
            $l.AmdNr = $null
        }
    } elseif (-not $optiReady) {
        if ($l.Opti.Mode -eq 'noexcuse-fg') {
            $l.Summary = $l.Summary.Replace('NoExcuse-FG requested', 'NoExcuse-FG unavailable')
            if (!$NoGui) { Show-Toast (TL 'msg.fgUnavailable' 'NoExcuse-FG unavailable. Check the plugin, shader packs and manual OptiScaler settings.') 'E946' }
            $l.Opti = $null
        }
        if ($l.Opti.Mode -eq 'noexcuse') {
            $fallback = if ($script:OwnOpti) { 'manual OptiScaler' } else { 'regular FSR' }
            $l.Summary = $l.Summary.Replace("NoExcuse-SR requested ($($s.NoExcuseMode))", "NoExcuse-SR unavailable ($fallback)")
            if (!$NoGui) { Show-Toast (TL 'msg.noExcuseUnavailable' 'NoExcuse-SR unavailable. Check the plugin and shader cache.') 'E946' }
            $l.Opti = $null
        }
        if ($l.Opti.Mode -eq 'dittosr') {
            $fallback = if ($script:OwnOpti) { 'manual OptiScaler' } else { 'using regular FSR 3.1' }
            $l.Summary = $l.Summary.Replace('DittoSR requested (check Home)', "DittoSR unavailable ($fallback)")
            if (!$NoGui) { Show-Toast (TL 'msg.dittoUnavailable' 'DittoSR unavailable. Check the 0.7.1 DLL and any manual OptiScaler setup.') 'E946' }
            $l.Opti = $null
        }
        if ($script:OwnOpti -and $script:OwnOptiFg) {
            # The player's own OptiScaler does the frame generation: none of ours beside it.
            $l.Env.Remove('JAXE_XESS_FG'); $l.Env.Remove('JAXE_XESS_FG_UNCAPPED'); $l.Env.Remove('JAXE_FRAME_GENERATION'); $l.Env.Remove('JAXE_FRAME_GENERATOR')
            $l.Game['frame_generation'] = 'off'
        } elseif ($l.Opti.Mode -eq 'lite') {
            $l.Summary += ', Lite unavailable, using regular FSR'
            if (!$script:OwnOpti -and !$NoGui) { Show-Toast 'FSR Lite unavailable. Using regular FSR.' 'E946' }
        } elseif ($l.Opti) {
            if ($l.Opti.Mode -eq 'xefg') {
                if (-not $script:OwnOpti) { Show-Msg "OptiScaler is missing from this install (optiscaler\). XeSS 2x is used instead this time." | Out-Null }
                $l.Env.JAXE_XESS_FG = 2
            } else {
                if (-not $script:OwnOpti) { Show-Msg "OptiScaler is missing from this install (optiscaler\). FSR 2x is used instead this time." | Out-Null }
                $l.Env.JAXE_FRAME_GENERATION = '2x'; $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
                $l.Game['frame_generation'] = '2x'; $l.Game['frame_generator'] = 'fsr'
                if ($hw.Gen -ne 'RDNA4') { $l.Env.JAXE_FSR_FG_VERSION = '3.1' }
            }
        }
    }
    # Describe the managed provider only after setup and all fallbacks. The panel
    # checks the module and the live generator separately from the launch request.
    if ($optiReady -and $l.Opti) {
        switch ($l.Opti.Mode) {
            'noexcuse-fg' {
                $l.Env.JAXE_FRAME_GENERATION = '2x'
                $l.Env.JAXE_FRAME_GENERATOR = 'fsr'
                $l.Env.JAXE_FSR_FG_SWAPCHAIN = 1
                $l.Game['frame_generation'] = '2x'
                $l.Game['frame_generator'] = 'fsr'
                $l.Env.JAXE_FG_ROUTE = 'noexcuse-fg'
                $l.Env.JAXE_FG_MODULE = "$Bin\OptiScaler\custom\NoExcuse-FG\ffx_fg\amd_fidelityfx_framegeneration_dx12.dll"
            }
            'noexcuse' {
                $l.Env.JAXE_UPSCALER_VARIANT = 'noexcuse'
                $l.Env.JAXE_UPSCALER_MODULE = "$Bin\OptiScaler\custom\NoExcuse-SR\ffx\amd_fidelityfx_upscaler_dx12.dll"
            }
            'dittosr' {
                $l.Env.JAXE_UPSCALER_VARIANT = 'dittosr'
                $l.Env.JAXE_UPSCALER_MODULE = "$Bin\OptiScaler\custom\DittoSR\ffx\amd_fidelityfx_dx12.dll"
            }
            'lite' {
                $l.Env.JAXE_UPSCALER_VARIANT = 'lite'
                $l.Env.JAXE_UPSCALER_MODULE = "$Bin\winmm.dll"
            }
            'xefg' {
                $l.Env.JAXE_FG_ROUTE = 'xefg-opti'
                $l.Env.JAXE_FG_MODULE = "$Bin\winmm.dll"
            }
            'anr' {
                $l.Env.JAXE_FG_ROUTE = 'anr'
                $l.Env.JAXE_FG_MODULE = "$Bin\OptiScaler\custom\Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll"
            }
        }
    } elseif ($script:OwnOptiFg) {
        $l.Env.JAXE_FG_ROUTE = 'manual'
    }
    if ($l.Env.JAXE_FG_LABEL -eq 'ANR' -and $l.Env.JAXE_FG_ROUTE -ne 'anr') { $l.Env.Remove('JAXE_FG_LABEL') }
    if ($l.Env.JAXE_NATIVE_NR) {
        $setup = 'Skip'
        try {
            if (!$optiReady -and (Test-Path -LiteralPath "$Bin\OptiScaler.ini")) {
                if (!$NoGui) { Show-Toast 'Native Mochi skipped to keep your manual OptiScaler configuration.' 'E946' }
            } elseif (!$TuneInput) {
                $setup = Initialize-AmdNrRuntime 'Native Mochi'
            }
        } catch {
            Write-Warning "Native Mochi unavailable. $_"
        }
        if ($script:closing -or $setup -eq 'Cancel') { return }
        if ($setup -ne 'Ready') {
            $l.Env.Remove('JAXE_NATIVE_NR')
            $l.Summary += ', Native Mochi skipped'
        }
    }
    Set-FrameGenKey $l
    if ($script:IrradianceLimit) {
        Set-IrradianceLimitProfile $l -Bundled:$bundledTrace
        $env:RUST_LOG = 'info'
    }
    $hasFlare = Test-FlareEngine $Exe
    if (!$hasFlare) { $l.Game.Remove('lens_flare_intensity') }
    $settingsRoot = if ($s.Contains('_Bench')) { $l.Env.JAXE_DATA_DIR } else { $DataRoot }
    $shadowTest = if (!$plan.Retry -and !$Replay -and !$TuneInput -and !$s.Contains('_Bench') -and !$script:Rx6700Test -and
        !$script:MeshGuardTest -and !$script:MeshLaneTest -and !$script:IrradianceLimit) {
        Set-FlickerPlan $hw $s $l
    }
    if ($plan.Retry -or $Replay) { $l.Env.JAXE_RECOVERY_SESSION = '1' }
    else { $l.Env.Remove('JAXE_RECOVERY_SESSION') }
    $env:JAXE_GAME_DIR = $s.GameDir
    $env:JAXE_LAUNCHER_DIR = $Root
    $env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = $DataRoot
    $env:JAXE_FSR_PATH = Resolve-NativeFsrPath $s $hw $l
    $env:JAXE_DLSS_PATH = "$Bin\dlss"; $env:JAXE_XESS_PATH = "$Bin\xess"
    foreach ($k in $l.Env.Keys) { Set-Item "env:$k" ([string]$l.Env[$k]) }
    New-Item -ItemType Directory -Force "$Root\logs", $DataRoot | Out-Null
    # Two short runs can start in one second. Never truncate a pending
    # report's files, and keep the existing date format used by the tools.
    $stampTime = Get-Date
    do {
        $stamp = $stampTime.ToString('yyyyMMdd-HHmmss')
        $stampTime = $stampTime.AddSeconds(1)
    } while ([IO.File]::Exists("$Root\logs\settings-$stamp.txt") -or [IO.File]::Exists("$Root\logs\run-$stamp.log.err"))
    $log = "$Root\logs\run-$stamp.log"
    if ($s.DebugMode -eq 'On' -or $s.CrashData -eq 'On' -or $l.CaptureOnce) {
        if (!$env:JAXE_CULL_TRACE) { $env:JAXE_CULL_TRACE = "$Root\logs\cull-$stamp.bin" }
        if (!$env:JAXE_UPLOAD_JOURNAL) { $env:JAXE_UPLOAD_JOURNAL = "$Root\logs\journal-$stamp.bin" }
    }
    $a = @('run', "`"$([IO.Path]::Combine($s.GameDir, $GameExeName))`"", '--execute') + $l.Cmd + @('--')
    if ($skipStartup) { $a += '-skipToIIS' }
    if ($Review -or $Replay) {
        $preview = @{Summary=$l.Summary; Game=[ordered]@{}}
        foreach ($key in $l.Game.Keys) { $preview.Game[$key] = $l.Game[$key] }
        Set-GameSettings $preview.Game -SettingsRoot $settingsRoot -Recovery:($Replay -or [bool]$plan.Retry) -PreviewOnly
        $lines = @(Get-LaunchPreview $s $hw $preview $driverEngine $a -Resolved)
        if (!(Confirm-LaunchPreview $lines)) { return }
    }
    Set-GameSettings $l.Game -TuneStep:([bool]$TuneInput) -SettingsRoot $settingsRoot -Recovery:($Replay -or [bool]$plan.Retry)
    if (!$s.Contains('_Bench') -and $l.Env.JAXE_DATA_DIR -and $TitleId) {
        Copy-Item -LiteralPath (Join-Path $DataRoot "$TitleId\settings.ini") -Destination (Join-Path $l.Env.JAXE_DATA_DIR "$TitleId\settings.ini") -Force -ErrorAction SilentlyContinue
    }
    $shaderPath = if ($s.Extra -match '(?:^|;)\s*JAXE_SHADER_REPLACE=') { '<custom>' }
        elseif ($env:JAXE_SHADER_REPLACE) { $env:JAXE_SHADER_REPLACE } else { Join-Path $Bin 'shader-replace' }
    $rxStamp = if ($Exe -like '*jaxe-rx6000*') { Get-Content -LiteralPath $Rx6000Stamp -ErrorAction SilentlyContinue }
    # The uploader can be a different release. Keep a typed record in this
    # run's existing settings file, independent of the redacted environment.
    $runRelease = if ($l.Release -cmatch '^[0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]{1,6}\z') { $l.Release } else { 'unknown' }
    $mode = if ($TuneInput) { 'tune' } elseif ($s.Contains('_Bench')) { 'benchmark' }
        elseif ($l.Env.JAXE_INPUT_SCRIPT) { 'script' } else { 'play' }
    @("$($hw.Cpu) | $($hw.Threads) threads | $($hw.RamGB) GB RAM | $($hw.Gpu) $($hw.Gen) $($hw.VramGB) GB", $l.Summary,
        "cpuPolicy=$($l.CpuPolicy) vendor=$($hw.CpuVendor) cores=$($hw.CpuLayout.Cores) fastest=$($hw.CpuLayout.Fast) fastThreads=$($hw.CpuLayout.FastThreads) classes=$($hw.CpuLayout.Classes)",
        "engine=$driverEngine sha256=$engineHash rxStamp=$rxStamp flareControl=$hasFlare",
        "release=$runRelease mode=$mode startedUtc=$([DateTime]::UtcNow.ToString('u').Replace(' ','T'))",
        "shaderDirectory=$shaderPath", "command: $($l.Cmd -join ' ')") +
        @($shadowTest | Where-Object { $_ }) +
        ($l.Game.GetEnumerator() | Sort-Object Name | ForEach-Object { "game: $($_.Name) = $($_.Value)" }) +
        (Get-ChildItem env: | Where-Object { $_.Name -match '^JAXE_' -and $_.Name -ne 'JAXE_SAVE_IDENTITIES' } | Sort-Object Name | ForEach-Object {
            # Keep the actual launch environment intact. Only log diagnostic values.
            if ($_.Value -match '[\r\n]') { "$($_.Name)=<redacted>" }
            elseif ($TuneInput -and $_.Name -eq 'JAXE_INPUT_SCRIPT') { "JAXE_INPUT_SCRIPT=$TuneInput" }
            else { Protect-ReportSecrets "$($_.Name)=$($_.Value)" }
        }) +
        @($script:deployedModVersions | Where-Object { $_ } | ForEach-Object { "deployed mod: $_" }) +
        @($(if ($viseOn) { Get-ViseInfo $viseDeployed } elseif ($s.ModMenu -eq 'On') { 'vise: left out (multiplayer compatibility file is missing)' } else { 'vise: off' })) |
        Set-Content -LiteralPath "$Root\logs\settings-$stamp.txt"
    # Keep snapshots outside the six recent files and the automatic report upload. No GUI means no choice list.
    if ($choices) {
        try {
            New-Item -ItemType Directory -Force "$Root\logs\launcher" | Out-Null
            Write-LauncherSettings $s "$Root\logs\launcher\launcher-$stamp.jaxe.ini"
        } catch { Write-Warning "Could not save launcher settings: $_" }
    }
    if (!$l.Env.JAXE_DATA_DIR) {
        try { Backup-LaunchSave } catch { Write-Warning "Save backup failed: $_" }
    }
    # The log is the engine's output (stdout and stderr), as the reference launcher kept it.
    $record = !$s.Contains('_Bench') -and !$TuneInput
    $setProvider = $driverEngine -ne $Exe -and !$env:RADV_FSR4_DLL
    try {
        if ($setProvider) {
            try { $env:RADV_FSR4_DLL = Get-RadvFsrProvider $l.DriverAdapter }
            catch { Write-Verbose "RADV FSR 4 provider unavailable. $_" }
        }
        $gameProcess = Start-Process -FilePath $driverEngine -WorkingDirectory $Root -ArgumentList $a -WindowStyle Hidden -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru -ErrorAction Stop
    } catch {
        if ($record) { Write-PlayHistory "$log.err" 'failed' $l }
        throw
    } finally {
        if ($setProvider) { $env:RADV_FSR4_DLL = $null }
    }
    if (!$gameProcess) {
        if ($record) { Write-PlayHistory "$log.err" 'failed' $l }
        return
    }
    if ($shadowTest -like '* trial') { $script:flickerTrial = $null }
    # Windows PowerShell 5.1 can lose ExitCode if the handle is first requested after exit.
    try { [void]$gameProcess.Handle } catch { Write-Verbose $_ }
    $gameProcess | Add-Member -NotePropertyName JaxeRunLog -NotePropertyValue "$log.err"
    if ($s.Contains('_Bench')) {
        $gameProcess | Add-Member -NotePropertyName JaxeBenchDir -NotePropertyValue $l.Env.JAXE_DRIVE_DIR
        $gameProcess | Add-Member -NotePropertyName JaxeBenchExe -NotePropertyValue $driverEngine
    }
    if ($plan) { $gameProcess | Add-Member -NotePropertyName JaxeRecovery -NotePropertyValue $plan }
    if ($record) { Write-PlayHistory "$log.err" 'started' $l }
    if ($record -and $script:IdentityHome -and !$Replay -and !$plan.Retry -and !$NoGui -and
        $Exe -eq $ExeMain -and !$l.Env.JAXE_DATA_DIR -and !$script:Rx6700Test -and !$script:MeshGuardTest -and !$script:MeshLaneTest) {
        try { Save-PlayRecipe $s $hw $engineHash } catch { Write-Verbose $_ }
    }
    # Keep tracking the child even if writing a marker or updating the UI fails.
    if ($l.FirstDred -and $env:JAXE_D3D12_DRED) {
        try { [IO.File]::WriteAllText((Join-Path $Root 'logs\dred-once'), $stamp) }
        catch { Write-Warning "Could not record the first DRED launch: $_" }
    }
    if ($l.CaptureOnce) {
        $s.CrashData = 'Off'
        $savedSettings.CrashData = 'Off'
        try { if ($boxes -and $boxes.Contains('CrashData')) { Set-Val 'CrashData' } } catch { Write-Verbose $_ }
        try { Save-Settings $savedSettings } catch { Write-Warning "Could not reset one-game diagnostics: $_" }
    }
    $gameProcess
}

function Repair-Pipelines {
    if ($script:bgBusy -or $script:closing) { return }
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) {
        Show-Msg (TL 'msg.repairBusy' 'Close the game and shader compiler first.') 'OK' 'Warning' | Out-Null
        return
    }
    $result = if ($Cache -and [IO.Path]::IsPathRooted($Cache) -and [IO.File]::Exists($ExeMain)) {
        Invoke-Background {
            param($engine, $folder, $cacheDir)
            $info = [Diagnostics.ProcessStartInfo]::new($engine, 'repair-pipelines --apply')
            $info.WorkingDirectory = $folder
            $info.UseShellExecute = $false
            $info.CreateNoWindow = $true
            $info.EnvironmentVariables['JAXE_CACHE_DIR'] = $cacheDir
            $info.RedirectStandardOutput = $true
            $process = [Diagnostics.Process]::Start($info)
            try {
                $summary = $process.StandardOutput.ReadToEnd()
                $process.WaitForExit()
                if ($summary -match '(?m)^Pipelines checked (\d+)  damaged (\d+)  isolated (\d+)  skipped (\d+)\r?$') {
                    [pscustomobject]@{ Checked=$Matches[1]; Isolated=$Matches[3]; Skipped=$Matches[4] }
                }
            } finally { $process.Dispose() }
        } @($ExeMain,$Root,$Cache) 3600 -DelayBusy
    }
    if ($script:closing) { return }
    if (!$result) {
        Show-Msg (TL 'msg.repairError' 'Could not check the pipeline cache. Check the game files and cache folder.') 'OK' 'Warning' | Out-Null
        return
    }
    $message = TL 'msg.repairDone' 'Checked {0} pipelines. Set aside {1} damaged entries for rebuilding. Skipped {2}.'
    Show-Msg ($message -f $result.Checked,$result.Isolated,$result.Skipped) | Out-Null
}

function Reset-Shaders {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first, then use Fix Shaders.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Test-Path -LiteralPath $Cache)) { Show-Msg 'There is no shader cache to reset.' | Out-Null; return }
    $parent = Split-Path $Cache
    $old = Join-Path $parent "cache-old-$(Get-Date -Format 'yyyyMMdd-HHmmss')"
    Move-Item -LiteralPath $Cache $old
    Get-ChildItem -LiteralPath $parent -Directory -Filter 'cache-old-*' | Sort-Object Name -Descending | Select-Object -Skip 1 | Remove-Item -Recurse -Force
    Show-Msg ((TL 'msg.shaderReset' 'Backed up the entire cache to {0}. The game will rebuild it as needed. The next launch may take longer.') -f $old) | Out-Null
}

# A save shipped with the release (saves\*.zip): put in place at the first start of an install that has none.
function Install-BundledSave {
    if (-not $TitleId) { return }
    $saves = Join-Path $DataRoot "$TitleId\saves"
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

function Backup-LaunchSave {
    if (!$TitleId) { return }
    $here = Join-Path $DataRoot $TitleId
    if (!(Test-Path -LiteralPath "$here\saves" -PathType Container)) { return }
    if (!(Get-ChildItem -LiteralPath "$here\saves" -Force)) { return }
    $base = Join-Path $BackupRoot "$TitleId\auto"
    $stage = Join-Path $base ('.pending-' + [guid]::NewGuid())
    try {
        [void][IO.Directory]::CreateDirectory($stage)
        foreach ($part in 'saves','storage') {
            if (Test-Path -LiteralPath "$here\$part") { Copy-Item -LiteralPath "$here\$part" -Destination $stage -Force -Recurse }
        }
        # Do not rotate out a good snapshot when the current save is incomplete.
        $profile = Join-Path "$stage\saves" (Get-SaveAccount)
        if (!(Test-Path -LiteralPath $profile) -or !(Get-SaveSlots $profile)) { return }
        if (!(Test-Path -LiteralPath "$stage\storage")) { [IO.File]::WriteAllText("$stage\no-storage", '') }
        [IO.Directory]::Move($stage, "$base\save-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff')")
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    }
    Get-ChildItem -LiteralPath $base -Directory -Filter 'save-*' |
        Where-Object { $_.Name -match '^save-\d{8}-\d{6}-\d{3}$' -and !$_.LinkType } |
        Sort-Object Name -Descending | Select-Object -Skip 3 |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
}

# The launcher only auto-detects the title and account used by this build.
# Save identities live outside the title's account tree. Only the opaque ID
# is used in paths. A rename cannot move a save, backup or recovery snapshot.
function Write-ProfileRecord([string]$path, [string]$text) {
    $parent = [IO.Path]::GetDirectoryName($path)
    [void][IO.Directory]::CreateDirectory($parent)
    $tmp = Join-Path $parent ([guid]::NewGuid().ToString('N') + '.new')
    try {
        [IO.File]::WriteAllText($tmp,$text)
        if ([IO.File]::Exists($path)) { [IO.File]::Replace($tmp,$path,[NullString]::Value) }
        else { [IO.File]::Move($tmp,$path) }
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
}

function Get-ActiveIdentity {
    $file = Join-Path $script:IdentityHome 'active.txt'
    if ([IO.File]::Exists($file)) { return [IO.File]::ReadAllText($file).Trim() }
    'default'
}

function Get-SaveIdentities {
    [pscustomobject]@{ Id='default'; Name='Default'; Data=$script:DefaultData; Backups=$script:DefaultBackups }
    if (![IO.Directory]::Exists($script:IdentityHome)) { return }
    foreach ($dir in Get-ChildItem -LiteralPath $script:IdentityHome -Directory | Sort-Object Name) {
        if ($dir.Name -cnotmatch '^[a-f0-9]{32}$' -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
        $file = Join-Path $dir.FullName 'name.txt'
        if (![IO.File]::Exists($file)) { continue }
        $name = [IO.File]::ReadAllText($file).Trim()
        if ($name -notmatch '^[\p{L}\p{N} _.-]{1,24}$') { continue }
        $data = Join-Path $dir.FullName 'data'
        $backups = Join-Path $dir.FullName 'backups'
        if (![IO.Directory]::Exists($data)) { continue }
        if ([IO.File]::GetAttributes($data) -band [IO.FileAttributes]::ReparsePoint) { continue }
        if ([IO.Directory]::Exists($backups) -and ([IO.File]::GetAttributes($backups) -band [IO.FileAttributes]::ReparsePoint)) { continue }
        [pscustomobject]@{ Id=$dir.Name; Name=$name; Data=$data; Backups=$backups }
    }
}

function Set-SaveIdentity([string]$id, [switch]$Persist) {
    $profile = Get-SaveIdentities | Where-Object Id -CEQ $id | Select-Object -First 1
    if (!$profile) { throw 'Save profile unavailable. Select an existing profile before playing.' }
    if ($Persist) {
        if (Get-Process jaxe,jaxe-rx6000 -ErrorAction SilentlyContinue) { throw 'Close the game before switching save profiles.' }
        Write-ProfileRecord (Join-Path $script:IdentityHome 'active.txt') $profile.Id
    }
    $script:ActiveIdentity = $profile.Id
    $script:IdentityName = $profile.Name
    $script:DataRoot = $profile.Data
    $script:BackupRoot = $profile.Backups
}

function Copy-IdentityFolder([string]$from, [string]$to) {
    if (![IO.Directory]::Exists($from)) { return }
    if ([IO.File]::GetAttributes($from) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked save folders cannot be copied.' }
    [void][IO.Directory]::CreateDirectory($to)
    foreach ($entry in Get-ChildItem -LiteralPath $from -Force) {
        if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked saves cannot be copied.' }
        $target = Join-Path $to $entry.Name
        if ($entry.PSIsContainer) { Copy-IdentityFolder $entry.FullName $target }
        else { [IO.File]::Copy($entry.FullName,$target,$false) }
    }
}

function New-SaveIdentity([string]$name, [switch]$CopyCurrent, [string]$RenameId) {
    if (Get-Process jaxe,jaxe-rx6000 -ErrorAction SilentlyContinue) { throw 'Close the game before changing profiles.' }
    $name = $name.Trim()
    if ($name -notmatch '^[\p{L}\p{N} _.-]{1,24}$') { throw 'Use 1 to 24 letters, numbers, spaces, dots, underscores or dashes.' }
    $existing = @(Get-SaveIdentities)
    if ($existing | Where-Object { $_.Id -ne $RenameId -and $_.Name -eq $name }) { throw 'That profile name is in use.' }
    if ($RenameId) {
        if ($RenameId -eq 'default' -or $RenameId -cnotin $existing.Id) { throw 'Choose a custom profile to rename.' }
        Write-ProfileRecord (Join-Path $script:IdentityHome "$RenameId\name.txt") $name
        if ($script:ActiveIdentity -eq $RenameId) { $script:IdentityName = $name }
        return $RenameId
    }
    if ($CopyCurrent -and (!$TitleId -or ![IO.Directory]::Exists("$DataRoot\$TitleId\saves"))) { throw 'No active saves to copy.' }
    $id = [guid]::NewGuid().ToString('N')
    $dir = Join-Path $script:IdentityHome $id
    [void][IO.Directory]::CreateDirectory("$dir\data")
    if ($CopyCurrent) {
        Copy-IdentityFolder "$DataRoot\$TitleId\saves" "$dir\data\$TitleId\saves"
    }
    # Publish only after every file was copied.
    Write-ProfileRecord "$dir\name.txt" $name
    $id
}

function Get-IdentityList {
    $profiles = @(Get-SaveIdentities)
    $active = $profiles | Where-Object Id -CEQ $script:ActiveIdentity
    if (!$active) { throw 'Save profile unavailable.' }
    @(@($active) + @($profiles | Where-Object Id -CNE $script:ActiveIdentity) | ForEach-Object { "$($_.Id)=$($_.Name)" }) -join '|'
}

function Get-SaveAccount {
    "0009000000000001\00000000-0000-0000-0000-0000$($TitleId.ToLowerInvariant())"
}

# Match XGameSave's newest complete version. The benchmark requires its
# precise bundled save and must never fall back to another version.
function Get-SaveSlots($profile, [switch]$RequireLatest) {
    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    function Read-SaveManifest($version, $name) {
        $manifest = Get-Item -LiteralPath "$($version.FullName)\manifest" -Force -ErrorAction Stop
        $reader = [IO.BinaryReader]::new($manifest.OpenRead())
        try {
            $count = 0
            while ($reader.BaseStream.Position -lt $reader.BaseStream.Length) {
                $length = $reader.ReadUInt32()
                if ($length -gt 65536 -or $length -gt ($reader.BaseStream.Length - $reader.BaseStream.Position)) {
                    throw [IO.InvalidDataException]::new("Invalid manifest in $name.")
                }
                $value = $utf8.GetString($reader.ReadBytes($length))
                if (!$count -and $value -cne $name) { throw "Wrong container name in $name." }
                if ($count -ge 2) {
                    $blob = Get-Item -LiteralPath "$($version.FullName)\$($count - 2)" -Force -ErrorAction Stop
                    if ($blob.PSIsContainer) { throw [IO.InvalidDataException]::new("Missing save data in $name.") }
                    if ($value -eq 'Save Game Data' -and !$blob.Length) {
                        throw "Missing save data in $name."
                    }
                }
                $count++
            }
            if ($count -lt 2) { throw [IO.InvalidDataException]::new("Invalid manifest in $name.") }
            if ($count -eq 2) { throw "Empty save in $name." }
        } finally { $reader.Dispose() }
        $manifest.LastWriteTime
    }
    foreach ($slot in Get-ChildItem -LiteralPath $profile -Directory -Force -ErrorAction Stop) {
        if ($slot.Name -notmatch '^(SARC\d+|Player)~') { continue }
        $name = $Matches[1]
        $versions = @(Get-ChildItem -LiteralPath $slot.FullName -Directory -Force -ErrorAction Stop |
            Where-Object { $_.Name -cmatch '^v[1-9][0-9]*$' -and ($_.Name.Substring(1) -as [uint64]) } |
            Sort-Object { [uint64]$_.Name.Substring(1) } -Descending)
        $date = $null
        foreach ($version in $versions) {
            try {
                $date = Read-SaveManifest $version $name
                break
            } catch [Management.Automation.ItemNotFoundException], [IO.InvalidDataException], [IO.EndOfStreamException], [Text.DecoderFallbackException] {
                # Missing or malformed data can be an interrupted copy.
                # Sharing violations and other I/O failures must stop the import.
                if ($RequireLatest) { throw }
            }
        }
        if (!$date) { throw "No complete save version in $name." }
        $recovered = if ($version.Name -ne $versions[0].Name) { $version.Name }
        [pscustomobject]@{ Name = $name; Date = $date; Recovered = $recovered }
    }
}

# Look one level below each application for vendor/build subfolders. Only
# inspect save files when a folder matches the active title and account.
function Get-LauncherRoots {
    foreach ($dir in @($Root, $s.GameDir, $env:LARP_DATA_DIR, $env:DARNER_HOME)) {
        if ($dir -and [IO.Path]::IsPathRooted($dir)) { $dir }
    }
    $portable = Split-Path $Root
    $low = Join-Path (Split-Path $env:LOCALAPPDATA) 'LocalLow'
    foreach ($parent in @($portable, $env:LOCALAPPDATA, $env:APPDATA, $low)) {
        if (!$parent) { continue }
        foreach ($app in Get-ChildItem -LiteralPath $parent -Directory -Force -ErrorAction SilentlyContinue) {
            if ($app.Name -in 'Temp','Microsoft','Packages','Windows','CrashDumps' -or $app.Name -like '*blyatware*') { continue }
            $app.FullName
            if ($parent -eq $portable) { continue }
            foreach ($build in Get-ChildItem -LiteralPath $app.FullName -Directory -Force -ErrorAction SilentlyContinue) {
                if ($build.Name -in 'cache','logs','backups','temp','saves','webview','GPUCache','node_modules') { continue }
                $build.FullName
            }
        }
    }
}

function Get-SaveSources([switch]$Restore) {
    $candidates = [ordered]@{}
    if ($Restore) {
        foreach ($base in @("$BackupRoot\$TitleId", "$BackupRoot\$TitleId\auto", "$DataRoot\$TitleId\auto-backups")) {
            foreach ($dir in Get-ChildItem -LiteralPath $base -Directory -Filter 'save-*' -ErrorAction SilentlyContinue) {
                $path = "$($dir.FullName)\saves"
                if ($base -like '*\auto-backups') { $path = $dir.FullName }
                $kind = if ($base -eq "$BackupRoot\$TitleId") { 'Before import or restore' } else { 'Before launch' }
                $candidates[$path] = $kind
            }
        }
    } else {
        $account = Get-SaveAccount
        foreach ($dir in Get-LauncherRoots) {
            if ($dir -like '*blyatware*') { continue }
            foreach ($path in @("$dir\data\$TitleId\saves", "$dir\$TitleId\saves", "$dir\saves")) {
                if (![IO.Directory]::Exists("$path\$account")) { continue }
                $path = [IO.Path]::GetFullPath($path)
                if ($path -eq "$DataRoot\$TitleId\saves" -or $candidates.Contains($path)) { continue }
                $label = Split-Path $dir -Leaf
                if ($label -in 'data','saved',$TitleId) { $label = Split-Path (Split-Path $dir) -Leaf }
                if ($label -eq 'app.skuza.vodka') { $label = 'VODKA' }
                if ($label -eq 'larp') { $label = 'LarpCity' }
                if ($label -eq 'revictory') { $label = 'ReVIctory' }
                $candidates[$path] = $label
            }
        }
    }
    foreach ($path in $candidates.Keys) {
        try {
            $slots = @(Get-SaveSlots (Join-Path $path (Get-SaveAccount)))
            $story = @($slots | Where-Object Name -like 'SARC*')
            if (!$slots.Count -or (!$Restore -and !$story.Count)) { continue }
            $date = if ($Restore) {
                $folder = if ((Split-Path $path -Leaf) -eq 'saves') { Split-Path $path } else { $path }
                (Get-Item -LiteralPath $folder).CreationTime
            } else { ($story | Sort-Object Date -Descending)[0].Date }
            [pscustomobject]@{
                Name = $candidates[$path]; Path = $path; Date = $date
                Slots = if ($story.Count) { $story.Name -join ', ' } else { 'Player' }
            }
        } catch { Write-Verbose "Skipping $path ($($_.Exception.Message))" }
    }
}

# Stage before touching the live save. Both roots are on the same volume.
function Install-SaveSet($stage, [switch]$ClearStorage) {
    if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue |
        Where-Object { $_.Id -ne $script:barPid }) { throw 'Close the game first.' }
    $here = Join-Path $DataRoot $TitleId
    $backup = Join-Path $BackupRoot "$TitleId\save-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff')"
    $parts = @('saves')
    if ($ClearStorage -or (Test-Path -LiteralPath "$stage\storage")) { $parts += 'storage' }
    [void][IO.Directory]::CreateDirectory($here)
    $moved = @()
    $installed = @()
    # Serialize imports across Jaxe installations.
    $lock = [IO.File]::Open("$here\.import.lock", 'OpenOrCreate', 'ReadWrite', 'None')
    try {
        if ((Test-Path -LiteralPath "$here\saves") -or ($parts.Count -gt 1 -and (Test-Path -LiteralPath "$here\storage"))) {
            if (Test-Path -LiteralPath $backup) { throw 'Backup already exists. Try again.' }
            [void][IO.Directory]::CreateDirectory($backup)
            # A save-only preset retains the live storage. Snapshot it for a later restore.
            if (!(Test-Path -LiteralPath "$here\storage")) {
                [IO.File]::WriteAllText("$backup\no-storage", '')
            } elseif ($parts.Count -eq 1) {
                Copy-Item -LiteralPath "$here\storage" -Destination $backup -Force -Recurse
            }
        }
        foreach ($part in $parts) {
            if (Test-Path -LiteralPath "$here\$part") {
                [IO.Directory]::Move("$here\$part", "$backup\$part")
                $moved += $part
            }
        }
        foreach ($part in $parts) {
            if (Test-Path -LiteralPath "$stage\$part") {
                [IO.Directory]::Move("$stage\$part", "$here\$part")
                $installed += $part
            }
        }
    } catch {
        foreach ($part in $installed) { [IO.Directory]::Move("$here\$part", "$stage\$part") }
        foreach ($part in $moved) { [IO.Directory]::Move("$backup\$part", "$here\$part") }
        throw
    } finally { $lock.Dispose() }
    if ($moved.Count) { return $backup }
}

function Export-PortableSave([string]$destination) {
    if (!$TitleId -or (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue)) { throw 'Close the game first.' }
    $here = [IO.Path]::GetFullPath("$DataRoot\$TitleId")
    $destination = [IO.Path]::GetFullPath($destination)
    if ($destination.StartsWith("$here\", [StringComparison]::OrdinalIgnoreCase)) { throw 'Pick a location outside the active save.' }
    $account = Get-SaveAccount
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $lock = [IO.File]::Open("$here\.import.lock", 'OpenOrCreate', 'ReadWrite', 'None')
    $temp = "$destination.$([guid]::NewGuid()).tmp"
    try {
        $profile = "$here\saves\$account"
        if (!@(Get-SaveSlots $profile).Count) { throw 'No complete save found.' }
        $zip = [IO.Compression.ZipFile]::Open($temp,'Create')
        try {
            $pending = [Collections.Generic.Stack[string]]::new()
            $pending.Push($profile)
            if ([IO.Directory]::Exists("$here\storage")) { $pending.Push("$here\storage") }
            else { [void]$zip.CreateEntry('no-storage') }
            while ($pending.Count) {
                $folder = $pending.Pop()
                if ([IO.File]::GetAttributes($folder) -band [IO.FileAttributes]::ReparsePoint) { throw 'Cannot export linked folders.' }
                foreach ($entry in [IO.DirectoryInfo]::new($folder).EnumerateFileSystemInfos()) {
                    if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Cannot export linked files.' }
                    if ($entry.PSIsContainer -or ($entry.Attributes -band [IO.FileAttributes]::Directory)) { $pending.Push($entry.FullName); continue }
                    $relative = $entry.FullName.Substring($here.Length+1).Replace('\','/')
                    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,$entry.FullName,$relative)
                }
            }
        } finally { $zip.Dispose() }
        [IO.File]::Move($temp,$destination)
    } finally {
        $lock.Dispose()
        if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) }
    }
}

function Show-PortableSave($action) {
    $export = $action -eq 'Export'
    $picker = if ($export) { New-Object Windows.Forms.SaveFileDialog } else { New-Object Windows.Forms.OpenFileDialog }
    try {
        $picker.Filter = 'Jaxe save (*.zip)|*.zip'
        if ($export) { $picker.FileName = "jaxe-save-$(Get-Date -Format yyyyMMdd-HHmmss).zip" }
        if ($picker.ShowDialog() -ne 'OK') { return }
        if ($export) {
            Export-PortableSave $picker.FileName
            Show-Msg 'Save exported.' | Out-Null
        } elseif ((Show-Msg "Back up and replace the active save with $($picker.FileName)?" 'YesNo' 'Warning') -eq 'Yes') {
            Import-SaveFrom $picker.FileName $false -Restore
        }
    } finally { $picker.Dispose() }
}

function Import-SaveFrom($file, $quiet, [switch]$Restore) {
    $stage = Join-Path $DataRoot ('.import-' + [guid]::NewGuid())
    try {
        if (!$TitleId) { throw 'Pick the game folder first.' }
        $src = (Get-Item -LiteralPath $file).FullName
        if (!$Restore -and $src -like '*blyatware*') { throw 'This launcher is excluded from save imports.' }
        [void][IO.Directory]::CreateDirectory($stage)
        if ($src -like '*.exe') {
            $dir = Split-Path $src
            $src = @("$dir\data\$TitleId", "$(Split-Path $dir)\data\$TitleId") |
                Where-Object { Test-Path -LiteralPath "$_\saves" } | Select-Object -First 1
            if (!$src) { throw 'No separate saves found beside this executable. New Jaxe builds already share saves.' }
        } elseif ($src -like '*.zip') {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            [IO.Compression.ZipFile]::ExtractToDirectory($src, "$stage\in")
            $src = "$stage\in"
        }
        foreach ($candidate in @("$src\data\$TitleId", "$src\$TitleId", $src)) {
            if (Test-Path -LiteralPath "$candidate\saves" -PathType Container) { $src = "$candidate\saves"; break }
        }
        $active = "$DataRoot\$TitleId\saves"
        if ($src -eq $active -or $src.StartsWith("$active\", [StringComparison]::OrdinalIgnoreCase)) {
            throw 'That is the active Jaxe save. Pick another source.'
        }
        $account = Get-SaveAccount
        $storage = if ((Split-Path $src -Leaf) -eq 'saves') { "$(Split-Path $src)\storage" }
        if (Test-Path -LiteralPath "$src\$account" -PathType Container) {
            if ($Restore) {
                Copy-Item -LiteralPath $src -Destination "$stage\saves" -Recurse -Force
            } else {
                # Only import the account and title advertised in the picker.
                $slot = "$stage\saves\$account"
                [void][IO.Directory]::CreateDirectory((Split-Path $slot))
                Copy-Item -LiteralPath "$src\$account" -Destination $slot -Recurse -Force
            }
        } else {
            # Loose slots and presets can have arbitrary wrapper directories.
            if ($stage.StartsWith($src.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) { throw 'Select a specific save folder.' }
            # Find slots through the bounded link-aware walker. A broken or
            # inaccessible branch raises a useful import error instead of
            # silently producing a partial save set.
            $dirs = @(Get-SaveDirectories $src | Where-Object Name -match '^(SARC\d+|Player)~')
            if ($dirs.FullName -like '*blyatware*') { throw 'This launcher is excluded from save imports.' }
            if (!$dirs.Count) { throw 'No save slots found. Select a folder containing SARC or Player folders.' }
            if (@($dirs | ForEach-Object { $_.Parent.FullName } | Select-Object -Unique).Count -gt 1) { throw 'Multiple profiles found. Select a single save folder.' }
            $slot = "$stage\saves\$account"
            [void][IO.Directory]::CreateDirectory($slot)
            foreach ($x in $dirs) { Copy-Item -LiteralPath $x.FullName -Destination $slot -Recurse -Force }
            if (!$storage) {
                $storage = (Get-SaveDirectories $src | Where-Object Name -eq 'storage' | Select-Object -First 1).FullName
            }
        }
        $slots = @(Get-SaveSlots "$stage\saves\$account")
        if (!$slots.Count -or (!$Restore -and !($slots | Where-Object Name -like 'SARC*'))) {
            throw 'No complete story save found.'
        }
        if ($storage -and (Test-Path -LiteralPath $storage -PathType Container)) {
            Copy-Item -LiteralPath $storage -Destination "$stage\storage" -Recurse -Force
        }
        # Older rolling backups only contained saves. Preserve storage for those.
        $clearStorage = $Restore -and (Test-Path -LiteralPath "$(Split-Path $src)\no-storage")
        $backup = Install-SaveSet $stage -ClearStorage:$clearStorage
        if (!$quiet) {
            $message = if ($Restore) { 'Save restored.' } else { 'Save imported.' }
            foreach ($slot in $slots) {
                if ($slot.Recovered) {
                    $note = TL 'msg.saveRecovered' 'Recovered {0} from {1}. A newer version was incomplete.'
                    $message += [Environment]::NewLine + ($note -f $slot.Name, $slot.Recovered)
                }
            }
            if ($backup) { $message += [Environment]::NewLine + "Previous save backed up in $backup" }
            Show-Msg $message | Out-Null
        }
    } catch {
        $action = if ($Restore) { 'Restore' } else { 'Import' }
        if (!$quiet) { Show-Msg "$action failed. $($_.Exception.Message)" 'OK' 'Error' | Out-Null }
        else { Write-Warning "$action failed. $($_.Exception.Message)" }
    } finally {
        if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

function Show-SavePicker([switch]$Restore) {
    Read-Form
    if (!(Set-Title $s.GameDir) -or !$TitleId) { Show-Msg (TL 'save.pickGame' 'Pick the game folder first.') 'OK' 'Warning' | Out-Null; return }
    $title = if ($Restore) { TL 'save.restore' 'Restore save' } else { TL 'save.import' 'Import save' }
    $dlg = New-UiDialog $title 680 460 -Resizable
    $dlg.Win.MinWidth = 400
    $dlg.Win.MinHeight = 260
    $list = New-Object Windows.Controls.ScrollViewer
    $list.VerticalScrollBarVisibility = 'Auto'
    $stack = New-Stack
    $list.Content = $stack
    [void]$dlg.Body.Children.Add($list)
    $items = @(Get-SaveSources -Restore:$Restore | Sort-Object Date -Descending)
    if (!$items.Count) {
        $hint = if ($Restore) { (TL 'save.noBackup' 'No compatible backups found yet.') } else { (TL 'save.noSaves' 'No compatible saves detected. Browse to a folder containing your saves.') }
        [void]$stack.Children.Add((New-Tb $hint 14 'MutedBrush' -Wrap))
    }
    foreach ($item in $items) {
        $button = New-Object Windows.Controls.Button
        $button.Style = Sty 'TCard'
        $button.Margin = '0,5,8,5'
        $button.Tag = $item.Path
        $lines = New-Stack
        $heading = "$($item.Name)    $($item.Date.ToString('yyyy-MM-dd HH:mm:ss'))"
        [void]$lines.Children.Add((New-Tb $heading 14 'TextBrush' 'SemiBold' -Wrap))
        [void]$lines.Children.Add((New-Tb ("$(TL 'save.slots' 'Slots')  $($item.Slots)") 13 'AccentBrush' -Wrap))
        [void]$lines.Children.Add((New-Tb $item.Path 12 'MutedBrush' -Wrap))
        $button.Content = $lines
        $button.Add_Click({ $w = [Windows.Window]::GetWindow($this); $w.Tag = $this.Tag; $w.Close() })
        [void]$stack.Children.Add($button)
    }
    if (!$Restore) {
        [void](Add-DialogButton $dlg (TL 'save.browse' 'Browse...') 'Btn' { $w = [Windows.Window]::GetWindow($this); $w.Tag = 'browse'; $w.Close() })
    }
    [void](Add-DialogButton $dlg (TL 'fb.cancel' 'Cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    [void]$dlg.Win.ShowDialog()
    $picked = $dlg.Win.Tag
    if ($picked -eq 'browse') { $picked = Select-Folder (TL 'save.folder' 'Pick an installation, data or saves folder') }
    if (!$picked) { return }
    $confirm = if ($Restore) {
        TL 'save.restoreConfirm' 'Restore from {0}? All current slots will be backed up and replaced. Close both games before continuing.'
    } else {
        TL 'save.importConfirm' 'Import from {0}? All current slots will be backed up and replaced. Close both games before continuing.'
    }
    if ((Show-Msg ($confirm -f $picked) 'YesNo' 'Question') -eq 'Yes') {
        Import-SaveFrom $picked $false -Restore:$Restore
    }
}

function ConvertTo-Version($tag) { if ("$tag" -match '^v?(\d+(\.\d+){1,3})') { [version]$Matches[1] } }
# GitHub also hosts engine-only downloads and diagnostic reports. Match the
# full package to its tag, including the first "jaxe-v..." release.
function Get-LauncherPackage($r, [switch]$Catalog) {
    if ($r.draft -or $r.prerelease -or $r.tag_name -notmatch '^(?:jaxe-)?v([0-9]+(?:\.[0-9]+){1,3})\z') { return }
    $number = $Matches[1]
    try { [void][version]$number } catch { return }
    $name = "jaxe-v$number.zip"
    $files = @($r.assets | Where-Object { $_.name -eq $name })
    if ($files.Count -ne 1 -or $files[0].name -cne $name) { return }
    $asset = $files[0]
    $path = "releases/download/$($r.tag_name)/$name"
    # Switch Version uses the GitHub catalog. Check Updates also supports
    # the fallback server, where Install-Update verifies SHA256SUMS.txt.
    if ($asset.browser_download_url -cne "https://github.com/$MirrorRepo/$path" -and
            ($Catalog -or $asset.browser_download_url -cne "https://git.gtahub.st/$Repo/$path")) { return }
    if ($Catalog -and ($asset.size -le 0 -or $asset.digest -notmatch '^sha256:[a-f0-9]{64}$')) { return }
    $asset
}
function Get-LauncherReleases($releases) {
    $seen = @{}
    foreach ($r in $releases) {
        $asset = Get-LauncherPackage $r -Catalog
        if (!$asset) { continue }
        $number = $asset.name -replace '^jaxe-v|\.zip$',''
        if ($seen.ContainsKey($number)) { continue }
        $seen[$number] = $true
        [pscustomobject]@{
            Build = [version]$number; Number = $number; tag_name = $r.tag_name; assets = @($asset)
            Date = ([datetime]$r.published_at).ToString('yyyy-MM-dd')
            html_url = "https://github.com/$MirrorRepo/releases/tag/$($r.tag_name)"
        }
    }
}

function Get-LauncherReleasePage([int]$page) {
    # Invoke-Background returns the last output object. Keep the whole page together.
    Invoke-Background {
        param($repo, $page)
        $ErrorActionPreference = 'Stop'
        $ProgressPreference = 'SilentlyContinue'
        try {
            $url = "https://api.github.com/repos/$repo/releases?per_page=100&page=$page"
            $rows = Invoke-RestMethod $url -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 20
            [pscustomobject]@{ Rows = @($rows); More = @($rows).Count -eq 100 }
        } catch { [pscustomobject]@{ Error = $_.Exception.Message } }
    } @($MirrorRepo, $page) 25
}

function Show-ReleaseSelector {
    if ($script:bgBusy) { return }
    $installed = ConvertTo-Version $Version
    $page = 1
    do {
        $result = Get-LauncherReleasePage $page
        if ($script:closing) { return }
        if (!$result -or $result.Error) {
            $why = if ($result) { $result.Error } else { (TL 'release.timeout' 'Request timed out.') }
            Show-Msg ((TL 'release.failed' 'Could not load GitHub releases. {0}') -f $why) 'OK' 'Warning' | Out-Null
            return
        }
        $items = @(Get-LauncherReleases $result.Rows | Sort-Object Build -Descending)
        $dlg = New-UiDialog (TL 'release.title' 'Switch Jaxe version') 620 560 -Resizable
        $dlg.Win.MinWidth = 460; $dlg.Win.MinHeight = 340
        $layout = New-Grid @('*') @('Auto', '*')
        [void]$dlg.Body.Children.Add($layout)
        $info = New-Tb ((TL 'release.info' 'Installed   {0}     /     Stable releases from GitHub') -f $Version) 14 'MutedBrush' -Wrap
        $info.Margin = '0,0,0,12'
        [void]$layout.Children.Add($info)
        $scroll = New-Object Windows.Controls.ScrollViewer
        $scroll.VerticalScrollBarVisibility = 'Auto'
        $rows = New-Stack
        $scroll.Content = $rows
        [void]$layout.Children.Add((Set-Cell $scroll 0 1))
        if (!$items.Count) { [void]$rows.Children.Add((New-Tb (TL 'release.empty' 'No compatible releases on this page.') 14 'MutedBrush')) }
        foreach ($item in $items) {
            $card = New-Card '14,12'; $card.Margin = '0,0,8,8'
            $row = New-Grid @('*','Auto','Auto')
            $card.Child = $row
            $lines = New-Stack
            $lines.VerticalAlignment = 'Center'
            $label = New-Tb "v$($item.Number)" 15 'TextBrush' 'SemiBold'
            $details = New-Tb ("{0}   /   {1:N1} MiB" -f $item.Date, ($item.assets[0].size / 1MB)) 12 'MutedBrush'
            [void](Add-Kids $lines @($label, $details))
            [void]$row.Children.Add($lines)
            $notes = New-Btn (TL 'release.notes' 'Notes') 'BtnGhost'; $notes.Tag = $item.html_url
            $notes.Margin = '0,0,8,0'
            $notes.Add_Click({ Start-Process -FilePath $this.Tag })
            [void]$row.Children.Add((Set-Cell $notes 1))
            $rollback = $installed -and $item.Build -lt $installed
            $action = if ($item.Build -eq $installed) { TL 'release.installed' 'Installed' }
                elseif ($rollback) { TL 'release.rollback' 'Roll back' }
                else { TL 'release.install' 'Install' }
            $pick = New-Btn $action $(if (!$rollback -and $item.Build -ne $installed) { 'BtnAccent' } else { 'Btn' })
            $pick.MinWidth = 106; $pick.IsEnabled = $item.Build -ne $installed; $pick.Tag = $item
            $pick.Add_Click({ $w = [Windows.Window]::GetWindow($this); $w.Tag = $this.Tag; $w.Close() })
            [void]$row.Children.Add((Set-Cell $pick 2))
            [void]$rows.Children.Add($card)
        }
        if ($page -gt 1) { [void](Add-DialogButton $dlg (TL 'release.newer' 'Newer') 'Btn' { $w = [Windows.Window]::GetWindow($this); $w.Tag = 'newer'; $w.Close() }) }
        if ($result.More) { [void](Add-DialogButton $dlg (TL 'release.older' 'Older') 'Btn' { $w = [Windows.Window]::GetWindow($this); $w.Tag = 'older'; $w.Close() }) }
        [void](Add-DialogButton $dlg (TL 'ui.close' 'Close') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
        [void]$dlg.Win.ShowDialog()
        $choice = $dlg.Win.Tag
        if (!$choice) { return }
        if ($choice -is [string]) {
            if ($choice -eq 'older') { $page++ } else { $page-- }
            continue
        }
        $question = (TL 'release.confirm' 'Switch from {0} to {1}? The launcher will restart. Your settings, saves and bindings stay in place.') -f $Version, $choice.Number
        if ($installed -and $choice.Build -lt $installed) {
            $question += [Environment]::NewLine + (TL 'release.olderHint' 'Older launchers may lack this selector. Use Check Updates to return to the latest release.')
        }
        if ((Show-Msg $question 'YesNo' 'Question') -eq 'Yes') { Install-Update $choice }
        return
    } while ($true)
}

function Assert-LauncherIdle {
    if (Test-Path -LiteralPath "$Root\bin\jaxe.exe.new") { throw 'Start the game once to finish the pending engine update first.' }
    if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue |
        Where-Object { $_.Id -ne $script:barPid }) { throw 'Close the game first, then switch versions.' }
}

# Keep the old files on the same volume until the last copy succeeds.
function Install-LauncherFiles($source, [string]$build, [scriptblock]$Restart) {
    $archivedPack = $null
    $archivedLauncher = $null
    Assert-LauncherIdle
    if ($build -notmatch '^\d+(?:\.\d+){1,3}$') { throw 'Invalid release version.' }
    foreach ($required in 'jaxe.ps1','bin\jaxe.exe','jaxe Launcher.cmd') {
        if (![IO.File]::Exists("$source\$required")) { throw "The package is missing $required." }
    }
    if ([IO.Directory]::Exists("$source\bin\radv")) {
        foreach ($dir in "$Root\bin","$Root\bin\radv") {
            if ([IO.Directory]::Exists($dir) -and ([IO.File]::GetAttributes($dir) -band [IO.FileAttributes]::ReparsePoint)) {
                throw "Cannot update RADV through a directory link at $dir."
            }
        }
    }
    # Some older archives shipped the previous build's version.txt.
    [IO.File]::WriteAllText("$source\version.txt", $build, [Text.Encoding]::ASCII)
    $keep = 'jaxe.ini','profiles.json','winpos.json','data','backups','cache','logs','ultrawide','mods'
    $files = foreach ($file in Get-ChildItem -LiteralPath $source -Force -File -Recurse) {
        $rel = $file.FullName.Substring($source.Length + 1)
        # Older releases also included a starter EXE. Never reinstall a quarantined copy.
        if (($rel -split '\\', 2)[0] -in $keep -or $rel -in 'version.txt','jaxe Launcher.exe') { continue }
        if ($rel -eq 'bin\bindings.ini' -and [IO.File]::Exists("$Root\$rel")) { continue }
        $rel
    }
    $backup = Join-Path $Root ('.jaxe-update-' + [guid]::NewGuid())
    $saved = [Collections.Generic.Stack[string]]::new()
    $written = [Collections.Generic.Stack[string]]::new()
    $lock = [IO.FileStream]::new("$Root\.jaxe-update.lock", [IO.FileMode]::OpenOrCreate,
        [IO.FileAccess]::ReadWrite, [IO.FileShare]::None, 4096, [IO.FileOptions]::DeleteOnClose)
    $clean = $false
    try {
        # A classic-only package must not start the previous version's optional launcher.
        # Keep the file outside the active folder and put it back if the update fails.
        $updating = 'jaxe-launcher.exe'
        if ($files -notcontains $updating -and [IO.File]::Exists("$Root\$updating")) {
            [void][IO.Directory]::CreateDirectory("$Root\backups")
            $archivedLauncher = "$Root\backups\jaxe-launcher-$([guid]::NewGuid()).bak"
            [IO.File]::Move("$Root\$updating", $archivedLauncher)
            $saved.Push($updating)
        }
        # A newer shader left in the folder can still be loaded by an older
        # engine. Switch the shipped pack as a unit, without replacing bin.
        $updating = 'bin\shader-replace'
        if ([IO.Directory]::Exists("$source\bin\shader-replace") -and [IO.Directory]::Exists("$Root\bin\shader-replace")) {
            [void][IO.Directory]::CreateDirectory("$backup\bin")
            [IO.Directory]::Move("$Root\bin\shader-replace", "$backup\bin\shader-replace")
            $saved.Push('bin\shader-replace')
        }
        foreach ($rel in @($files) + 'version.txt') {
            $updating = $rel
            $to = Join-Path $Root $rel
            if ([IO.Directory]::Exists($to)) { throw "A directory is in the way of $rel." }
            if ([IO.File]::Exists($to)) {
                # Mesa includes the DLL write time in its pipeline cache key.
                if ($rel -like 'bin\radv\*.dll' -and
                    !([IO.File]::GetAttributes($to) -band [IO.FileAttributes]::ReparsePoint) -and
                    (Get-FileHash -LiteralPath $to -ErrorAction Stop).Hash -eq
                    (Get-FileHash -LiteralPath "$source\$rel" -ErrorAction Stop).Hash) { continue }
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName("$backup\$rel"))
                [IO.File]::Move($to, "$backup\$rel")
                $saved.Push($rel)
            }
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))
            $written.Push($rel)
            [IO.File]::Copy("$source\$rel", $to)
        }
        # Extra shaders might be custom additions. Keep the old pack outside
        # the engine's search path if this release doesn't ship every file.
        $updating = 'bin\shader-replace'
        $pack = "$backup\bin\shader-replace"
        if ([IO.Directory]::Exists($pack)) {
            $extra = Get-ChildItem -LiteralPath $pack -File -Force -Recurse |
                Where-Object { ![IO.File]::Exists("$Root\bin\shader-replace" + $_.FullName.Substring($pack.Length)) }
            if ($extra) {
                [void][IO.Directory]::CreateDirectory("$Root\backups")
                $candidatePack = "$Root\backups\shaders-$(Get-Date -Format 'yyyyMMdd-HHmmss-fff')"
                [IO.Directory]::Move($pack, $candidatePack)
                $archivedPack = $candidatePack
            }
        }
        if ($Restart) {
            $updating = 'launcher restart'
            & $Restart
        }
        $clean = $true
    } catch {
        $failure = "[$updating] $($_.Exception.Message)"
        try {
            foreach ($rel in $written) { [IO.File]::Delete("$Root\$rel") }
            foreach ($rel in $saved) {
                if ($rel -eq 'bin\shader-replace') {
                    if ([IO.Directory]::Exists("$Root\$rel")) { [IO.Directory]::Move("$Root\$rel", "$backup\failed-shaders") }
                    $original = if ($archivedPack) { $archivedPack } else { "$backup\$rel" }
                    [IO.Directory]::Move($original, "$Root\$rel")
                } elseif ($rel -eq 'jaxe-launcher.exe' -and $archivedLauncher) {
                    [IO.File]::Move($archivedLauncher, "$Root\$rel")
                } else { [IO.File]::Move("$backup\$rel", "$Root\$rel") }
            }
            $clean = $true
        } catch { throw "Restore incomplete. Previous files are in $backup. $failure" }
        throw "The previous version was restored. $failure"
    } finally {
        $lock.Dispose()
        if ($clean -and [IO.Directory]::Exists($backup)) {
            Remove-Item -LiteralPath $backup -Force -Recurse -ErrorAction SilentlyContinue
        }
    }
}

function Invoke-ShaderUpdate([switch]$Rollback, [string]$Folder) {
    Assert-LauncherIdle
    $engine = Join-Path $Root 'bin\jaxe.exe'
    if ($Rollback) {
        $reply = & $engine rollback-shaders 2>&1
    } else {
        if (!$Folder) {
            $page = Get-LauncherReleasePage 1
            if (!$page -or $page.Error) { throw 'Could not load shader releases.' }
            $packs = @($page.Rows | Where-Object { !$_.draft -and !$_.prerelease } |
                ForEach-Object { $_.assets } | Where-Object {
                    $_.name -match '^jaxe-shaders-v[0-9.]+\.zip$' -and
                    $_.browser_download_url -match '^https://github\.com/JaxeMaster/Jaxe/releases/download/[a-zA-Z0-9._-]+/jaxe-shaders-v[0-9.]+\.zip$' -and
                    $_.digest -match '^sha256:[0-9a-f]{64}$' -and $_.size -gt 0 -and $_.size -le 256MB
                })
            if (!$packs) { throw 'No compatible shader release was published. You can install a trusted local folder.' }
            $asset = $packs[0]
            if ((Show-Msg "Install $($asset.name) from JaxeMaster/Jaxe?" 'YesNo' 'Question') -ne 'Yes') { return }
            $staging = Join-Path $env:TEMP ('jaxe-shaders-' + [guid]::NewGuid())
            [void][IO.Directory]::CreateDirectory($staging)
            try {
                $archive = Join-Path $staging 'shaders.zip'
                Invoke-WebRequest $asset.browser_download_url -UseBasicParsing -OutFile $archive -TimeoutSec 120 -ErrorAction Stop
                if ((Get-Item $archive).Length -ne $asset.size -or "sha256:$((Get-FileHash $archive -Algorithm SHA256).Hash)" -ne $asset.digest) { throw 'Shader download is incomplete or damaged.' }
                Add-Type -AssemblyName System.IO.Compression.FileSystem
                $zip = [IO.Compression.ZipFile]::OpenRead($archive)
                try {
                    if ($zip.Entries.Count -gt 4096 -or ($zip.Entries | Measure-Object Length -Sum).Sum -gt 512MB) { throw 'Shader package exceeds limits.' }
                    $seen = @{}
                    foreach ($entry in $zip.Entries) {
                        # Windows PowerShell 5.1 emits backslashes. Check the same
                        # relative layout and destination uniqueness for both writers.
                        $name = $entry.FullName.Replace('\', '/')
                        if ($seen.ContainsKey($name)) { throw 'Duplicate shader package entry.' }
                        $seen[$name] = $true
                        if ($name -notmatch '^shader-replace/(?:[A-Za-z0-9_-]+/)*(?:[a-zA-Z0-9_.-]+\.(?:dxil|views|lit-v1|interface))?$' -or $entry.Length -gt 64MB) { throw 'Invalid shader package layout.' }
                    }
                } finally { $zip.Dispose() }
                [IO.Compression.ZipFile]::ExtractToDirectory($archive, "$staging\unpacked")
                Invoke-ShaderUpdate -Folder "$staging\unpacked\shader-replace"
                return
            } finally {
                $resolved = (Resolve-Path -LiteralPath $staging).Path
                if ($resolved -eq [IO.Path]::GetFullPath($staging) -and [IO.Path]::GetDirectoryName($resolved) -eq [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\')) {
                    Remove-Item -LiteralPath $resolved -Force -Recurse
                }
            }
        }
        $reply = & $engine install-shaders $Folder 2>&1
    }
    if ($LASTEXITCODE) { throw ($reply -join [Environment]::NewLine) }
    Show-Msg ($reply | Select-Object -Last 1) | Out-Null
}

function Install-Update($r) {
    $asset = Get-LauncherPackage $r
    if (!$asset) { Show-Msg (TL 'release.noMatch' 'No compatible package matches the release tag.') 'OK' 'Warning' | Out-Null; return }
    $tmp = Join-Path $env:TEMP ('jaxe-update-' + [guid]::NewGuid())
    try {
        Assert-LauncherIdle
        $build = $asset.name -replace '^jaxe-v|\.zip$',''
        [void][IO.Directory]::CreateDirectory($tmp)
        $zip = Join-Path $tmp $asset.name
        $out = Join-Path $tmp 'x'
        # GitHub gives each asset a sha256 digest; git.gtahub.st (the fallback) does not, so its download went
        # unchecked (Fluxer 12-18). There the release's SHA256SUMS.txt names the zip's hash instead.
        $sumsUrl = [string](@($r.assets | Where-Object { $_.name -eq 'SHA256SUMS.txt' }) | Select-Object -First 1).browser_download_url
        $stages = @{
            Download = TL 'release.downloadFailed' 'Package download failed.'
            Verify = TL 'release.verifyFailed' 'Package verification failed.'
            Extract = TL 'release.extractFailed' 'Package extraction failed.'
        }
        $got = Invoke-Background {
            param($Url, $Size, $Digest, $Zip, $Out, $SumsUrl, $Stages)
            $ErrorActionPreference = 'Stop'
            $ProgressPreference = 'SilentlyContinue'
            $step = $Stages.Download
            try {
                [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
                Invoke-WebRequest $Url -OutFile $Zip -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 600
                $step = $Stages.Verify
                $len = (Get-Item -LiteralPath $Zip).Length
                if ($Size -gt 0 -and $len -ne $Size) { return "Incomplete download ($len of $Size bytes)." }
                if (-not $Digest -and $SumsUrl) {
                    $name = [IO.Path]::GetFileName($Zip)
                    $sums = (Invoke-WebRequest $SumsUrl -UseBasicParsing -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 30).Content
                    if ($sums -is [byte[]]) { $sums = [Text.Encoding]::UTF8.GetString($sums) }
                    foreach ($line in ($sums -split "`r?`n")) {
                        if ($line -match '^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$' -and $Matches[2] -eq $name) { $Digest = 'sha256:' + $Matches[1].ToUpperInvariant() }
                    }
                }
                if (-not $Digest) { return 'The download has no SHA-256 checksum to verify it against; get the update from the release page.' }
                if ("sha256:$((Get-FileHash -LiteralPath $Zip -Algorithm SHA256).Hash)" -ne $Digest.ToUpperInvariant().Replace('SHA256:', 'sha256:')) {
                    return 'The download failed SHA-256 verification.'
                }
                $step = $Stages.Extract
                Add-Type -AssemblyName System.IO.Compression.FileSystem
                [IO.Compression.ZipFile]::ExtractToDirectory($Zip, $Out)
                'ok'
            } catch { "$step $($_.Exception.Message)" }
        } @($asset.browser_download_url, [int64]$asset.size, [string]$asset.digest, $zip, $out, $sumsUrl, $stages) 900
        if ($script:closing) { return }
        if ($got -ne 'ok') { throw $(if ($got) { $got } else { 'The download timed out.' }) }
        $src = @(Get-ChildItem -LiteralPath $out -Recurse -File -Filter 'jaxe.ps1')
        if ($src.Count -ne 1) { throw 'Expected one launcher in the release ZIP.' }
        Install-LauncherFiles $src[0].DirectoryName $build {
            $again = Join-Path $Root 'jaxe Launcher.cmd'
            $ErrorActionPreference = 'Stop'
            # New packages acknowledge a rendered window. Older releases
            # can only report a launch error or an immediate failed exit.
            if ([IO.File]::ReadAllText("$Root\jaxe.ps1").Contains('JAXE_LAUNCHER_READY')) {
                $id = 'Local\JaxeReady-' + [guid]::NewGuid().ToString('N')
                $ready = [Threading.EventWaitHandle]::new($false, 'ManualReset', $id)
                $previous = $env:JAXE_LAUNCHER_READY
                try {
                    $env:JAXE_LAUNCHER_READY = $id
                    Start-Process -FilePath $again -WorkingDirectory $Root
                    if (!$ready.WaitOne(45000)) { throw 'The updated launcher did not display its window.' }
                } finally {
                    $env:JAXE_LAUNCHER_READY = $previous
                    $ready.Dispose()
                }
            } else {
                $child = Start-Process -FilePath $again -WorkingDirectory $Root -PassThru
                if ($child -and $child.WaitForExit(1500) -and $child.ExitCode -ne 0) {
                    throw 'The updated launcher exited during startup.'
                }
            }
        }
    } catch {
        Show-Msg "Update failed. $($_.Exception.Message)" 'OK' 'Error' | Out-Null
        return
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
    }
    if ($f) { $f.Close() }
}
# With -BeforePlay only an explicit true allows this Play attempt to continue.
function Check-Update([switch]$BeforePlay) {
    $r = Invoke-Background {
        param($mirror, $repo)
        $ErrorActionPreference = 'Stop'
        $h = @{ 'User-Agent' = 'jaxe-launcher' }
        try { return Invoke-RestMethod "https://api.github.com/repos/$mirror/releases/latest" -Headers $h -TimeoutSec 10 } catch { Write-Verbose $_ }
        # The API allows 60 requests an hour per address. The release page has no such limit, and its redirect names
        # the newest tag. Install-Update checks that download against the release's SHA256SUMS.txt.
        try {
            $q = [Net.WebRequest]::Create("https://github.com/$mirror/releases/latest")
            $q.AllowAutoRedirect = $false; $q.UserAgent = 'jaxe-launcher'; $q.Timeout = 10000
            $rs = $q.GetResponse()
            try { $tag = ("$($rs.Headers['Location'])" -split '/')[-1] } finally { $rs.Close() }
            if ($tag -match '^(?:jaxe-)?v([0-9]+(?:\.[0-9]+){1,3})\z') {
                $assets = foreach ($name in "jaxe-v$($Matches[1]).zip", 'SHA256SUMS.txt') {
                    [pscustomobject]@{ name = $name; browser_download_url = "https://github.com/$mirror/releases/download/$tag/$name" }
                }
                return [pscustomobject]@{ tag_name = $tag; assets = @($assets) }
            }
        } catch { Write-Verbose $_ }
        try { Invoke-RestMethod "https://git.gtahub.st/api/v1/repos/$repo/releases/latest" -Headers $h -TimeoutSec 10 }
        catch { [pscustomobject]@{ Error = $_.Exception.Message } }
    } @($MirrorRepo, $Repo) 32
    if ($script:closing) { return }
    $asset = Get-LauncherPackage $r
    $latest = if ($asset) { $asset.name -replace '^jaxe-v|\.zip$', '' }
    $new = ConvertTo-Version $latest
    $mine = ConvertTo-Version $Version
    if (-not $new) {
        $reason = if ($r.Error) { "Could not check for updates: $($r.Error)" }
                  elseif (-not $r) { 'Could not reach the update server.' }
                  else { TL 'release.noMatch' 'No compatible package matches the release tag.' }
        if ($BeforePlay) { return ((Show-Msg "$reason`nPlay the installed version anyway?" 'YesNo' 'Warning') -eq 'Yes') }
        Show-Msg $reason 'OK' 'Warning' | Out-Null
        return
    }
    if (-not $mine -or $new -gt $mine) {
        $question = "New version $latest (you have $(if ($Version) { $Version } else { 'an unknown version' })). Install it now?`nYour settings, saves, shader cache and logs stay."
        if ($BeforePlay) {
            $answer = Show-Msg "$question`nChoose No to play the installed version or Cancel to stay in the launcher." 'YesNoCancel' 'Question'
        } else { $answer = Show-Msg $question 'YesNo' 'Question' }
        if ($answer -eq 'Yes') { Install-Update $r | Out-Null }
        if ($BeforePlay) { return ($answer -eq 'No') }
    } elseif ($BeforePlay) { return $true }
    elseif ($new -lt $mine -and $asset.browser_download_url -like 'https://git.gtahub.st/*') {
        # The fallback server can be releases behind, so an older version there says nothing about the newest one.
        Show-Msg "Could not check for updates: GitHub did not answer and the backup server only has $latest (you have $Version). Try again later." 'OK' 'Warning' | Out-Null
    } else { Show-Msg "You have the latest version ($Version)." | Out-Null }
}

# A desktop shortcut with jaxe's icon, made once (deleting it is respected unless $force is set from Tools).
function New-DesktopShortcut($s, [bool]$force = $false) {
    try {
        $lnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'jaxe.lnk'
        $starter = Join-Path $Root 'jaxe Launcher.cmd'
        $repair = !$force -and [IO.File]::Exists($lnk)
        if (!$force -and !$repair -and $s.Shortcut -eq 'Made') { return $false }
        $sh = New-Object -ComObject WScript.Shell
        $l = $sh.CreateShortcut($lnk)
        $packaged = [IO.File]::Exists($starter)
        $shell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $scriptArgs = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$PSCommandPath`""
        $icon = Join-Path $Root 'jaxe.ico'
        if ($repair) {
            # Only migrate our old EXE or the exact script fallback for this installation.
            if (!$packaged -or $l.WorkingDirectory -ne $Root -or $l.Description -ne 'jaxe launcher') { return $false }
            $oldExe = $l.TargetPath -eq "$Root\jaxe Launcher.exe" -and !$l.Arguments
            $fallback = $l.TargetPath -eq $shell -and $l.Arguments -ceq $scriptArgs -and
                $l.IconLocation -in "$icon,0", "$icon, 0"
            if (!$oldExe -and !$fallback) { return $false }
        }
        if ($packaged) { $l.TargetPath = $starter; $l.Arguments = '' }
        else {
            # Source checkouts have the script but no packaged CMD.
            $l.TargetPath = $shell
            $l.Arguments = $scriptArgs
        }
        $l.WorkingDirectory = $Root
        $l.IconLocation = "$icon,0"
        $l.Description = 'jaxe launcher'
        $l.Save()
        if ($s.Shortcut -ne 'Made') { $s.Shortcut = 'Made'; Save-Settings $s }
        return $true
    } catch { return $false }
}

# The game's settings file back to defaults (the F10 menu's choices included); the launcher's own settings stay.
function Reset-GameSettings {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    if (-not (Set-Title $s.GameDir)) { Show-Msg 'Pick the game folder first.' 'OK' 'Warning' | Out-Null; return }
    $file = Join-Path $DataRoot "$TitleId\settings.ini"
    if (Test-Path -LiteralPath $file) { Move-Item -LiteralPath $file "$file.old" -Force }
    Show-Msg "In-game settings reset (the old file is settings.ini.old). The launcher's profile applies at the next Play." | Out-Null
}
# Share the Export Settings allowlist. Never copy jaxe.ini (tester key, paths and Advanced switches).
function Write-LauncherSettings($settings, [string]$path) {
    $lines = $settings.GetEnumerator() | Where-Object { $choices.Contains($_.Key) -and $_.Key -notin 'CrashReports','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp' } |
        Where-Object { $_.Key -ne 'CrashData' -or $_.Value -ne 'Next game' } |
        ForEach-Object { "$($_.Key)=$($_.Value)" }
    if ($path) { $lines | Set-Content -LiteralPath $path -Encoding UTF8 } else { $lines }
}

function Import-LauncherSettings($settings, [string]$path) {
    $accepted = @{}
    foreach ($entry in Get-Content -LiteralPath $path) {
        # Only known choices can be shared. Never import arbitrary paths or switches.
        if ($entry -notmatch '^(\w+)=(.*)$') { continue }
        $key = $Matches[1]; $value = $Matches[2]
        if (!$choices.Contains($key) -or $key -in 'CrashReports','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp') { continue }
        $pick = $choices[$key] | Where-Object { $_ -eq $value -or (Remove-Star $_) -eq (Remove-Star $value) } | Select-Object -First 1
        if ($null -ne $pick) { $accepted[$key] = $pick }
    }
    # Earlier full exports predate these selectors. Partial imports leave
    # unrelated choices intact.
    if ($accepted.Contains('Resolution') -and $accepted.Contains('UpscaleQuality') -and $accepted.Contains('FrameRate')) {
        if (!$accepted.Contains('ProfileRules')) { $settings.ProfileRules = 'Classic' }
        if ($accepted.Contains('Compile') -and !$accepted.Contains('ShaderOptimizer')) {
            $settings.ShaderOptimizer = $Defaults.ShaderOptimizer
        }
    }
    foreach ($key in $accepted.Keys) { $settings[$key] = $accepted[$key] }
    $accepted.Count
}

# Apply this before any username replacement or tail clipping, including
# to older settings files and switches echoed by the engine or pasted in feedback.
function Protect-ReportSecrets([string]$text) {
    if ($text.IndexOf('jxt_', [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        $text = $text -replace '\bjxt_[a-z0-9_-]{16,}', '<redacted>'
    }
    if ($text.IndexOfAny([char[]]'=:') -lt 0) { return $text }
    # Free-form Advanced switches can carry arbitrary values. Only retain
    # simple diagnostic values, and never retain even a numeric credential.
    if (!$script:reportPrivateFields) {
        $sensitive = 'TOKEN|SECRET|PASS|PWD|CREDENTIAL|AUTH|COOKIE|KEY|WEBHOOK|URL|URI|SESSION|COOP_(?:PEER|BIND|NAME)'
        $scalar = '[-+]?\d{1,10}(?:\.\d{1,8})?|on|off|auto|true|false|yes|no|default|exact|native|low|medium|high|ultra|fsr|xess|dlss|info|debug|warn|error|trace'
        $fields = 'shaderDirectory|TesterKey|X-Jaxe-Tester|Authorization|(?:api|access|private)[_-]?key|(?:access[_-]?|refresh[_-]?)?token|password|client[_-]?secret'
        $private = "(?:JAXE_\w*(?:$sensitive)\w*|$fields)[\x22']?[ \t]*[=:]"
        $custom = "JAXE_\w+[\x22']?[ \t]*=(?![ \t]*(?:$scalar)[ \t]*(?:[;\r\n]|$))"
        $script:reportPrivateFields = [regex]::new("(\b(?:$private|$custom))[^\r\n]*", 'IgnoreCase, CultureInvariant, Compiled')
    }
    $script:reportPrivateFields.Replace($text, '$1<redacted>')
}

# The newest logs and settings in one zip on the desktop, for a bug report (the user name is taken out of paths).
# Decode in blocks so BOMs and multi-byte characters survive, even in a single huge line.
# Keep one extra block for redaction across the eventual cut.
function Read-ReportTail([string]$path, [int]$limit, [switch]$KeepHardware) {
    $reader = [IO.StreamReader]::new([IO.File]::Open($path, 'Open', 'Read', 'ReadWrite'))
    try {
        # Leave room for an entire Windows environment assignment before the cut.
        $buffer = [char[]]::new($limit + 65536)
        $last = ''; $previous = ''; $total = 0L
        # Leave ample decoding and masking context ahead of the cut even
        # for UTF-32. Do not scan gigabytes a second time for the chat copy.
        $window = 4L * $buffer.Length
        if ($reader.BaseStream.Length -gt $window) {
            [void]$reader.Peek()
            [void]$reader.BaseStream.Seek(-$window, [IO.SeekOrigin]::End)
            $reader.DiscardBufferedData()
            $total = 1L
        }
        while (($n = $reader.ReadBlock($buffer, 0, $buffer.Length)) -gt 0) {
            $previous = $last
            $last = [string]::new($buffer, 0, $n)
            $total += $n
        }
        $text = $previous + $last
        $skipped = $total - $text.Length
        # Skip a partial first assignment before redaction. Cutting a fixed
        # prefix afterwards can lose the crash if many values were masked.
        $partial = 0
        if ($skipped) {
            $newline = $text.IndexOfAny([char[]]"`r`n")
            if ($newline -ge 0 -and $newline -lt 65536) { $text = $text.Substring($newline + 1) }
            else { $partial = 65536 }
        }
        $text = Protect-ReportText $text
        $cut = [Math]::Max([int]($text.Length - $limit), 0)
        if ($partial) { $cut = [Math]::Max($cut, [Math]::Min($partial, $text.Length)) }
        if ($cut -lt $text.Length -and [char]::IsLowSurrogate($text[$cut])) { $cut++ }
        if ($skipped + $cut -gt 0) {
            $header = ''
            # For manual compact exports only, preserve up to five known startup
            # records. Bound both the extra read and the space taken from the tail.
            if ($KeepHardware -and $limit -ge 8192) {
                $reader.DiscardBufferedData()
                [void]$reader.BaseStream.Seek(0, [IO.SeekOrigin]::Begin)
                $n = $reader.ReadBlock($buffer, 0, [Math]::Min(262144, $buffer.Length))
                $head = [string]::new($buffer, 0, $n) -replace '\x1b\[[0-9;]*m', ''
                $head = $head.TrimStart([char]0xfeff)
                $fields = @(
                    'jaxe::advisor: memory configuration dimms=\d+ configured_min_mts=(?:Some\(\d+\)|None) firmware_max_at_min_mts=(?:Some\(\d+\)|None)'
                    'jaxe_gpu::overlay::threads: host processor cpu="[A-Za-z0-9 .()+_@/-]{1,64}" logical_threads=(?:Some\(\d+\)|None)'
                    'jaxe_gpu::overlay::threads: host GPU pcie_current=(?:Gen[1-7]x\d{1,2}|unknown) pcie_max=(?:Gen[1-7]x\d{1,2}|unknown)'
                    'jaxe_gpu::overlay::drives: storage device role="(?:game|decoded_cache)" (?:same_disk_as_game=true|info=bus=\w+ media_hint=\w+ model="[^"\\:\r\n]{1,80}"(?: pcie_current=Gen\d+x\d+)?(?: temperature_c=-?\d+)?)'
                ) -join '|'
                $pattern = '(?m)^[0-9T:.-]+Z +INFO (?:' + $fields + ')(?=\r?\n)'
                $count = 0
                $tail = $text.Substring($cut) -replace '\x1b\[[0-9;]*m', ''
                foreach ($match in [regex]::Matches($head, $pattern)) {
                    $line = Protect-ReportText $match.Value
                    if ($header.Length + $line.Length + 2 -gt 1024) { break }
                    if (!$tail.Contains($line)) { $header += $line + "`r`n" }
                    if (++$count -ge 5) { break }
                }
                $cut = [Math]::Max($cut, $text.Length - $limit + $header.Length)
                if ($cut -lt $text.Length -and [char]::IsLowSurrogate($text[$cut])) { $cut++ }
            }
            return $header + "[... earlier text left out ...]`r`n" + $text.Substring($cut)
        }
        return $text
    } finally { $reader.Dispose() }
}

# Index only records in the text actually included in the ZIP. A spike can
# arrive after a later mark because the sampler reports on another thread.
# Keep log order and both frame numbers. Never copy free text (thread names,
# stack traces or the rest of a crash line) into this index.
function Add-ReportEvents($timeline, [string]$text) {
    if (!$text.Contains('perf log: mark') -and !$text.Contains('frame spike ') -and
        !$text.Contains('stall: no ') -and !$text.Contains('jaxe: ') -and
        !$text.Contains('hitch totals') -and !$text.Contains('boot stage=') -and !$text.Contains('hitch attribution')) { return }
    $text = $text -creplace '\x1b\[[0-9;]*m', ''
    $pattern = '(?m)^(?:(?<at>[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,9})?Z) +' +
        '(?:INFO jaxe_gpu::perflog: perf log: mark mark=(?<mark>[0-9]{1,10})' +
        '(?<fields>(?: (?:frame|pipelines_pending|dropped_since_reset|shader_misses|errors|warnings)=[0-9]{1,20}){0,6}' +
        '(?: category=(?:general|visual|audio|stutter|input|streaming))?)(?=\r?$)' +
        '|INFO jaxe_gpu::session: boot stage=(?<boot>start|prepared|mapped|device|title|first_present|first_scene) elapsed_ms=(?<ms>[0-9]{1,20})(?=\r?$)' +
        '|INFO jaxe_gpu::host: hitch totals ge100_ms=(?<hitches>[0-9]{1,10}) ge500_ms=(?<freezes>[0-9]{1,10})(?=\r?$)' +
        '|INFO jaxe_gpu::frame_trace: hitch attribution frame=(?<frame>[0-9]{1,20}) interval_us=(?<interval>[0-9]{1,10}) ' +
        'signal=(?<signal>cpu_prepare|gpu_wait|compilation|streaming|present|unexplained) strongest_us=(?<strongest>[0-9]{1,20})(?=\r?$)' +
        '|INFO jaxe_gpu::overlay::threads: frame spike (?<spike>[0-9]{1,10}\.[0-9]) ms \(recent median (?<median>[0-9]{1,10}\.[0-9]) ms\), ' +
        'GPU waits (?<gpu>[0-9]{1,20}\.[0-9]) ms, longest pipeline wait (?<pipeline>[0-9]{1,20}\.[0-9]) ms\. ' +
        'Nearby sample[^\r\n]{0,2048} frame=(?<frame>[0-9]{1,20})(?=\r?$)' +
        '|WARN jaxe_gpu::stall: stall: no (?<progress>frame begun|successful Present) for (?<stall>[0-9]{1,20}) s \(frame (?<frame>[0-9]{1,20})\);)' +
        '|jaxe: (?<failure>host GPU failure|host GPU not responding|unhandled exception|panic on thread|host abort)\b)'
    foreach ($event in [regex]::Matches($text, $pattern)) {
        $g = $event.Groups
        if ($g['hitches'].Success) {
            # Cumulative across this run, even if the ZIP contains only its tail.
            $timeline.Totals = "Run totals at $($g['at'].Value)  >=100 ms $($g['hitches'].Value)  >=500 ms $($g['freezes'].Value)"
            continue
        } elseif ($g['signal'].Success) {
            $kind = 'attribution'
            $line = "$($g['at'].Value)  hitch frame=$($g['frame'].Value)  $($g['interval'].Value) us  signal=$($g['signal'].Value)  strongest=$($g['strongest'].Value) us"
        } elseif ($g['boot'].Success) {
            $kind = 'boot'
            $line = "$($g['at'].Value)  boot $($g['boot'].Value)  +$($g['ms'].Value) ms"
        } elseif ($g['mark'].Success) {
            $kind = 'mark'
            $line = "$($g['at'].Value)  mark #$($g['mark'].Value)$($g['fields'].Value)"
        } elseif ($g['spike'].Success) {
            $kind = 'spike'
            $line = "$($g['at'].Value)  spike frame=$($g['frame'].Value)  $($g['spike'].Value) ms, median $($g['median'].Value) ms, " +
                "GPU waits $($g['gpu'].Value) ms, longest pipeline wait $($g['pipeline'].Value) ms"
            $ms = [double]::Parse($g['spike'].Value, [cultureinfo]::InvariantCulture)
            if ($ms -gt $timeline.MaxMs) {
                $timeline.MaxMs = $ms
                $timeline.Worst = $line
            }
        } elseif ($g['stall'].Success) {
            $kind = 'stall'
            $line = "$($g['at'].Value)  stall frame=$($g['frame'].Value)  no $($g['progress'].Value) for $($g['stall'].Value) s"
        } else {
            $kind = 'failure'
            $line = "time unavailable  $($g['failure'].Value)"
        }
        # A burst of spikes must never evict a player's marks or stall reports.
        if (!$timeline.ContainsKey($kind)) { $timeline[$kind] = [Collections.Generic.Queue[object]]::new() }
        $queue = $timeline[$kind]
        if ($queue.Count -ge 24) { [void]$queue.Dequeue() }
        $timeline.Total++
        $queue.Enqueue([pscustomobject]@{ Order=$timeline.Total; Line=$line })
    }
}

# Redact complete lines in batches. For very long unbroken lines keep bounded
# overlap so a switch name or username crossing the read boundary still matches.
function Copy-LocalReportLog([string]$path, [IO.Stream]$destination, $timeline) {
    $reader = [IO.StreamReader]::new([IO.File]::Open($path, 'Open', 'Read', 'ReadWrite'))
    try {
        $writer = [IO.StreamWriter]::new($destination, [Text.UTF8Encoding]::new($false), 65536, $true)
        try {
            $name = $env:USERNAME
            $pattern = [regex]::new([regex]::Escape([string]$name), 'IgnoreCase')
            $buffer = [char[]]::new(65536)
            $pending = ''
            $discardValue = $false
            while (($n = $reader.ReadBlock($buffer, 0, $buffer.Length)) -gt 0) {
                $block = $pending + [string]::new($buffer, 0, $n)
                if ($discardValue) {
                    $break = $block.IndexOfAny([char[]]"`r`n")
                    if ($break -lt 0) { continue }
                    $block = $block.Substring($break)
                    $discardValue = $false
                }
                $end = $block.LastIndexOfAny([char[]]"`r`n") + 1
                if ($end) {
                    $safe = Protect-ReportSecrets $block.Substring(0, $end)
                    if ($name) { $safe = $pattern.Replace($safe, 'user') }
                    $writer.Write($safe)
                    if ($timeline) { Add-ReportEvents $timeline $safe }
                    $pending = $block.Substring($end)
                    continue
                }
                if ($block.Length -le $buffer.Length) { $pending = $block; continue }
                $safe = Protect-ReportSecrets $block
                if ($safe -cne $block) {
                    if ($name) { $safe = $pattern.Replace($safe, 'user') }
                    $writer.Write($safe)
                    $pending = ''
                    $discardValue = $true
                    continue
                }
                $end = $block.Length - $buffer.Length
                $match = $pattern.Match($block, [Math]::Max(0, $end - $name.Length + 1))
                if ($name -and $match.Success -and $match.Index -lt $end) {
                    # Resolve overlapping names in the same order as Replace.
                    $match = $pattern.Match($block)
                    while ($match.Success -and $match.Index -lt $end) {
                        if ($match.Index + $match.Length -gt $end) { $end = $match.Index + $match.Length; break }
                        $match = $match.NextMatch()
                    }
                }
                $safe = $block.Substring(0, $end)
                if ($name) { $safe = $pattern.Replace($safe, 'user') }
                $writer.Write($safe)
                $pending = $block.Substring($end)
            }
            $safe = Protect-ReportSecrets $pending
            if ($name) { $safe = $pattern.Replace($safe, 'user') }
            $writer.Write($safe)
            if ($timeline) { Add-ReportEvents $timeline $safe }
        } finally { $writer.Dispose() }
    } finally { $reader.Dispose() }
}

# Windows PowerShell 5.1 lacks CompressionLevel.SmallestSize. Windows bsdtar
# supports DEFLATE 9 and can also beat .NET's SmallestSize on newer hosts.
# It sees only the files already chosen and sanitized for this bundle.
function Optimize-ReportZip([string]$Path, [int]$TimeoutMs = 600000) {
    if (![Environment]::SystemDirectory) { return }
    $tar = Join-Path ([Environment]::SystemDirectory) 'tar.exe'
    if (![IO.File]::Exists($tar)) { return }
    $candidate = "$Path.$([Guid]::NewGuid().ToString('N')).zip"
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $tar
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.Arguments = '--format zip --options zip:compression=deflate,zip:compression-level=9 -cf "{0}" "@{1}"' -f $candidate, $Path
    try {
        $process = [Diagnostics.Process]::Start($info)
        try {
            if (!$process.WaitForExit($TimeoutMs)) { $process.Kill(); $process.WaitForExit(); return }
            if ($process.ExitCode -ne 0) { return }
        } finally { $process.Dispose() }

        # Extra ZIP metadata can outweigh the savings on small reports. Never
        # replace the original unless all names and extracted bytes match.
        if ([IO.FileInfo]::new($candidate).Length -ge [IO.FileInfo]::new($Path).Length) { return }
        $digest = {
            param($entry)
            $stream = $entry.Open()
            $sha = [Security.Cryptography.SHA256]::Create()
            try { [Convert]::ToBase64String($sha.ComputeHash($stream)) }
            finally { $sha.Dispose(); $stream.Dispose() }
        }
        $original = [IO.Compression.ZipFile]::OpenRead($Path)
        try {
            $smaller = [IO.Compression.ZipFile]::OpenRead($candidate)
            try {
                if ($original.Entries.Count -ne $smaller.Entries.Count) { return }
                for ($i = 0; $i -lt $original.Entries.Count; $i++) {
                    $a = $original.Entries[$i]; $b = $smaller.Entries[$i]
                    if ($a.FullName -cne $b.FullName -or $a.Length -ne $b.Length -or
                        (& $digest $a) -cne (& $digest $b)) { return }
                }
            } finally { $smaller.Dispose() }
        } finally { $original.Dispose() }
        [IO.File]::Replace($candidate, $Path, [NullString]::Value)
    } catch { Write-Verbose $_ }
    finally { if ([IO.File]::Exists($candidate)) { Remove-Item -LiteralPath $candidate -Force -ErrorAction SilentlyContinue } }
}

# crashes.log is append-only. A fresh modification time does not make all
# earlier exceptions part of this run. Ignore a partial record at the cut.
function Select-CrashHistory([string]$text, $Session, $run, [switch]$Headline) {
    $started = if ($Session.Started) { $Session.Started } elseif ($run) { $run.CreationTimeUtc }
    $first = if ($started) { ([DateTimeOffset]$started).ToUnixTimeSeconds() }
    $before = if ($Session.BeforeUtc) { ([DateTimeOffset]$Session.BeforeUtc).ToUnixTimeSeconds() }
    $records = [regex]::Matches($text, '(?m)^unix time ([0-9]{1,12}), process ([0-9]{1,10})\r?$')
    $end = $text.Length
    $matching = [Collections.Generic.Stack[string]]::new()
    for ($i = $records.Count - 1; $i -ge 0; $i--) {
        $record = $records[$i]
        $length = $end - $record.Index
        $end = $record.Index
        $time = [long]$record.Groups[1].Value
        if (($first -and $time -lt $first) -or ($before -and $time -ge $before)) { continue }
        if ($Session.ProcessId -and [long]$record.Groups[2].Value -ne $Session.ProcessId) { continue }
        $entry = $text.Substring($end, $length)
        # A wait, stack or quoted title output must not lead us to an older failure.
        if ($Headline) { return [string]($entry -split '\r?\n', 3)[1] }
        $matching.Push($entry)
        if (!$first -and !$Session.ProcessId) { break }
    }
    if (!$Headline) { $matching.ToArray() -join '' }
}

# The newest run logs and settings, plus the crash records: jaxe's crashes.log and the game's own crash report
# (data\<title>\temp\*.crash.log: the mission and its stage, the player's place and vehicle, the scripts running
# when it went down). The user name in paths is replaced. Returns the zip's path (in TEMP) or $null.
# For sending ($TailChars > 0) the PC's name and network addresses go too, and each file keeps only its end.
function New-LogBundle([int]$TailChars = 0, [switch]$Compact, $Session) {
    $logs = Join-Path $Root 'logs'
    $records = $null
    # Match ZIP_ENTRY_NAME in tools/report-relay/src/worker.js. One unsupported
    # entry rejects the whole upload. Filter before choosing the newest logs.
    $relayName = '^[A-Za-z0-9_ .()+-]{1,120}\.(?i:log|err|txt|ini)$'
    if ($Compact -and $TailChars -le 0) { $TailChars = 1MB }
    if ($Session) {
        # Use the session that produced the headline, even if a different
        # run is now the newest or has overwritten the shared title files.
        $files = @()
        $run = if ($Session.Path) { Get-Item -LiteralPath $Session.Path -ErrorAction SilentlyContinue }
        if ($run -and $run.Name -match '^run-(\d{8}-\d{6})\.log\.err$') {
            $stamp = $Matches[1]
            $files += $run
            $files += @(Get-Item -LiteralPath "$logs\run-$stamp.log", "$logs\settings-$stamp.txt" -ErrorAction SilentlyContinue)
            if ($Compact) { $files += @(Get-Item -LiteralPath "$logs\launcher\launcher-$stamp.jaxe.ini" -ErrorAction SilentlyContinue) }
        }
    } elseif ($Compact) {
        # Pair the latest two runs with their settings even if performance
        # files would have displaced them in the top six.
        $runs = Get-ChildItem -LiteralPath $logs -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^run-\d{8}-\d{6}\.log\.err$' } | Sort-Object LastWriteTimeUtc, Name -Descending | Select-Object -First 2
        $files = @(foreach ($run in $runs) {
            $stamp = $run.Name.Split('.')[0].Substring(4)
            $run
            Get-Item -LiteralPath "$logs\run-$stamp.log", "$logs\settings-$stamp.txt", "$logs\launcher\launcher-$stamp.jaxe.ini" -ErrorAction SilentlyContinue
        })
    } elseif ($TailChars -gt 0) {
        # Keep the run used for the crash headline within the six relay slots.
        # Newer performance logs can otherwise crowd out the entire run.
        $recent = @(Get-ChildItem -LiteralPath $logs -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -cmatch $relayName } | Sort-Object LastWriteTimeUtc, Name -Descending)
        $files = @($recent | Select-Object -First 6)
        if ($recent.Count -gt 6) {
            $run = $recent | Where-Object { $_.Name -like 'run-*.log.err' } | Select-Object -First 1
            if ($run) {
                $paired = @($run.Name)
                if ($run.Name -match '^run-(\d{8}-\d{6})\.log\.err$') {
                    $paired += "run-$($Matches[1]).log", "settings-$($Matches[1]).txt"
                }
                $files = @($recent | Where-Object { $_.Name -in $paired })
                $files += @($recent | Where-Object { $_.Name -notin $paired } | Select-Object -First (6 - $files.Count))
            }
        }
    } else {
        # Keep the six recent files and complete the newest run from the
        # same listing. A small desktop report has no separate sharing ZIP.
        $recent = @(Get-ChildItem -LiteralPath $logs -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -notmatch '^(cull-.*\.(bin|inputs)|journal-.*\.bin)$' } | Sort-Object LastWriteTimeUtc, Name -Descending)
        $files = @($recent | Select-Object -First 6)
        $run = $recent | Where-Object { $_.Name -match '^run-\d{8}-\d{6}\.log\.err$' } | Select-Object -First 1
        if ($run) {
            $stamp = $run.Name.Split('.')[0].Substring(4)
            $paired = $run.Name, "run-$stamp.log", "settings-$stamp.txt"
            $files += @($recent | Select-Object -Skip $files.Count | Where-Object { $_.Name -in $paired })
        } else {
            # Older captures can use a nonstandard stamp.
            $run = $recent | Where-Object { $_.Name -like 'run-*.log.err' } | Select-Object -First 1
        }
    }
    # Include GPU captures byte-for-byte in a local export for the newest run.
    # The remote text report has a separate size and redaction policy.
    $captures = @()
    if ($TailChars -eq 0) {
        if ($run -and $run.Name -match '^run-(.+)\.log\.err$') {
            $stamp = $Matches[1]
            $captures = @(Get-Item -LiteralPath "$logs\cull-$stamp.bin", "$logs\cull-$stamp.inputs", "$logs\journal-$stamp.bin" -ErrorAction SilentlyContinue)
        }
    }
    if ($TitleId) {
        $data = Join-Path $DataRoot "$TitleId"
        $since = if ($Session.Started) { $Session.Started.ToUniversalTime() } elseif ($Session -and $run) { $run.CreationTimeUtc }
        $inSession = { !$Session -or ((!$Session.BeforeUtc -or $_.LastWriteTimeUtc -lt $Session.BeforeUtc) -and
            (!$since -or $_.LastWriteTimeUtc -ge $since.AddSeconds(-2))) }
        $files += @(Get-ChildItem -LiteralPath (Join-Path $data 'temp') -Filter '*.crash.log' -File -ErrorAction SilentlyContinue |
            Where-Object $inSession | Where-Object { $TailChars -eq 0 -or $_.Name -cmatch $relayName } | Sort-Object LastWriteTime -Descending | Select-Object -First 3)
        $files += @(Get-Item -LiteralPath (Join-Path $data 'crashes.log'), (Join-Path $data 'settings.ini') -ErrorAction SilentlyContinue | Where-Object $inSession)
        if ($Session -and $TailChars -gt 0 -and !$Compact) {
            $history = $files | Where-Object Name -eq 'crashes.log'
            if ($history) {
                $records = Select-CrashHistory (Read-ReportTail $history.FullName $TailChars) $Session $run
                if (!$records) { $files = @($files | Where-Object Name -ne 'crashes.log') }
            }
        }
    }
    # Include the latest completed compile only in a manual export. A
    # deferred game session and relay uploads must stay scoped to the game.
    if (!$Session -and ($TailChars -eq 0 -or $Compact)) {
        $result = Get-ChildItem -LiteralPath "$logs\compile" -File -Filter 'precompile-*.txt' -ErrorAction SilentlyContinue |
            Where-Object Name -match '^precompile-\d{8}-\d{6}-\d{3}\.txt$' |
            Sort-Object Name -Descending | Select-Object -First 1
        if ($result) {
            $prefix = Join-Path $result.DirectoryName $result.BaseName
            $files += $result
            $files += @(Get-Item -LiteralPath "$prefix.log","$prefix.err" -ErrorAction SilentlyContinue)
        }
    }
    if (!$files -and !$Session) { return $null }
    if ($Compact -and !($files.Name -match '\.(err|log)$')) { return $null }
    # Stream entries straight to the compressed archive. No multi-GB staging
    # copies, and binary captures remain byte-for-byte identical when extracted.
    $hasSnapshot = $false
    if ($TailChars -eq 0) {
        $stamps = foreach ($f in $files) {
            if ($f.Name -match '^(?:run|settings)-(\d{8}-\d{6})\.(?:log(?:\.err)?|txt)$') { $Matches[1] }
        }
        foreach ($stamp in ($stamps | Sort-Object -Unique)) {
            $snapshot = Get-Item -LiteralPath "$logs\launcher\launcher-$stamp.jaxe.ini" -ErrorAction SilentlyContinue
            if ($snapshot) { $files += $snapshot; $hasSnapshot = $true }
        }
    }
    if ($TailChars -eq 0 -or $Compact) {
        $decision = Get-Item -LiteralPath "$logs\launcher\crash-prompt.log" -ErrorAction SilentlyContinue
        if ($decision) { $files += $decision }
    }
    if (!$files) { return $null }
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $nativeMax = [Enum]::GetNames([IO.Compression.CompressionLevel]) -contains 'SmallestSize'
    $level = if ($nativeMax) { [IO.Compression.CompressionLevel]::SmallestSize } else { [IO.Compression.CompressionLevel]::Optimal }
    $zip = Join-Path $env:TEMP "jaxe-logs-$(Get-Date -Format 'yyyyMMdd-HHmmss')-$(Get-Random).zip"
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    $complete = $false
    try {
        try {
            foreach ($item in $captures) {
                $inputFile = [IO.File]::Open($item.FullName, 'Open', 'Read', 'ReadWrite')
                try {
                    $output = $archive.CreateEntry($item.Name, $level).Open()
                    try { $inputFile.CopyTo($output) } finally { $output.Dispose() }
                } finally { $inputFile.Dispose() }
            }
            # At most two extra text entries, even if six runs have no paired
            # files. The relay allows sixteen entries including crash records.
            $indexed = @($files | Where-Object Name -Match '^run-\d{8}-\d{6}\.log\.err$' |
                Sort-Object LastWriteTimeUtc, Name -Descending | Select-Object -First 2)
            foreach ($f in $files) {
                $timeline = if ($f -in $indexed) { @{ Total=0 } }
                $entry = $archive.CreateEntry($f.Name, $level)
                $stream = $entry.Open()
                try {
                    if ($TailChars -gt 0) {
                        $keepHardware = $Compact -and $f.Name -match '^run-\d{8}-\d{6}\.log\.err$'
                        $text = if ($records -and $f.Name -eq 'crashes.log') { $records }
                            else { Read-ReportTail $f.FullName $TailChars -KeepHardware:$keepHardware }
                        if ($Compact) { $text = $text -replace '\x1b\[[0-9;]*m', '' }
                        if ($timeline) { Add-ReportEvents $timeline $text }
                        $bytes = [Text.Encoding]::UTF8.GetBytes([string]$text)
                        $stream.Write($bytes, 0, $bytes.Length)
                    } else { Copy-LocalReportLog $f.FullName $stream $timeline }
                } finally { $stream.Dispose() }
                if ($timeline.Total -or $timeline.Totals) {
                    $name = 'timeline-' + $f.Name.Substring(4, 15) + '.txt'
                    if ($name -in $files.Name) { continue }
                    $rows = @($timeline.boot + $timeline.mark + $timeline.spike + $timeline.stall + $timeline.failure + $timeline.attribution | Sort-Object Order)
                    $scope = if ($TailChars -gt 0) { 'log excerpt' } else { 'full log' }
                    $writer = [IO.StreamWriter]::new($archive.CreateEntry($name, $level).Open())
                    try {
                        $writer.WriteLine("$($f.Name) ($scope)  $($rows.Count) of $($timeline.Total) events, latest 24 per type")
                        $writer.WriteLine('Log order, UTC. Spike reports can arrive late. Compare frame numbers. Waits can overlap.')
                        if ($timeline.Totals) { $writer.WriteLine($timeline.Totals) }
                        if ($timeline.Worst -and $timeline.Worst -notin $rows.Line) {
                            $writer.WriteLine("Largest earlier logged spike  $($timeline.Worst)")
                        }
                        foreach ($row in $rows) { $writer.WriteLine($row.Line) }
                    } finally { $writer.Dispose() }
                }
            }
            if ($TailChars -eq 0 -and $choices -and !$hasSnapshot -and !$Session) {
                $writer = [IO.StreamWriter]::new($archive.CreateEntry('current.jaxe.ini', $level).Open())
                try { Write-LauncherSettings $s | ForEach-Object { $writer.WriteLine($_) } }
                finally { $writer.Dispose() }
            }
        } finally { $archive.Dispose() }
        # Desktop exports are background work. Limit the wait for uploads.
        if ($TailChars -eq 0 -or $Compact) { Optimize-ReportZip $zip }
        elseif (!$nativeMax) { Optimize-ReportZip $zip 10000 }
        $complete = $true
        $zip
    } finally {
        if (!$complete) { Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue }
    }
}

# The desktop always keeps the complete report. Give players one small file
# to attach if the full ZIP is large. Never send either desktop archive.
function Export-LogFiles([string]$Desktop, $Session) {
    $zip = New-LogBundle -Session $Session
    if (!$zip) { return @{Empty=$true} }
    $dest = Join-Path $Desktop (Split-Path $zip -Leaf)
    if ($dest -ne $zip) {
        try { Move-Item -LiteralPath $zip -Destination $dest }
        finally { if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue } }
    }
    $result = @{ Full=$dest; FullBytes=(Get-Item -LiteralPath $dest).Length }
    if ($result.FullBytes -gt 8MB) {
        $share = Join-Path $Desktop ((Split-Path $dest -Leaf) -replace '^jaxe-logs-', 'jaxe-share-')
        foreach ($cap in 1MB, 120000) {
            $small = $null
            try {
                $small = New-LogBundle $cap -Compact -Session $Session
                if (!$small) { break }
                $size = (Get-Item -LiteralPath $small).Length
                if ($size -gt 8MB) { continue }
                Move-Item -LiteralPath $small -Destination $share
                $result.Share = $share
                $result.ShareBytes = $size
                break
            } catch { Write-Verbose $_; break }
            finally { if ($small) { Remove-Item -LiteralPath $small -Force -ErrorAction SilentlyContinue } }
        }
    }
    $result
}

function Save-Logs([string]$Desktop = [Environment]::GetFolderPath('Desktop')) {
    if ($script:bgBusy) { return }
    # The existing download worker keeps the window responsive. Only pass
    # the allowlisted choices used to build the fallback settings snapshot.
    $definitions = @{}
    foreach ($name in 'Export-LogFiles','New-LogBundle','Optimize-ReportZip','Protect-ReportSecrets','Protect-ReportText','Read-ReportTail','Copy-LocalReportLog','Add-ReportEvents','Write-LauncherSettings') {
        $definitions[$name] = (Get-Item "Function:\$name").Definition
    }
    $picked = @{}
    foreach ($key in $choices.Keys) { if ($key -ne 'CrashReports') { $picked[$key] = $s[$key] } }
    Set-UiBusy $true 'Compressing logs...' 'Preparing your desktop ZIP. Large debug logs can take a moment.'
    try {
        Update-UiNow
        $result = Invoke-Background {
            param($definitions, $Root, $DataRoot, $TitleId, $s, $desktop, $session)
            $ErrorActionPreference = 'Stop'
            $choices = $s
            foreach ($name in $definitions.Keys) { Set-Item "Function:\$name" ([scriptblock]::Create($definitions[$name])) }
            if (!$session.BeforeUtc) { $session = $null }
            Export-LogFiles $desktop $session
        } @($definitions, $Root, $DataRoot, $TitleId, $picked, $Desktop, $script:crashSession) 900
    } finally { Set-UiBusy $false }
    if ($script:closing) { return }
    if (!$result) { Show-Msg 'Could not save logs. Check free disk space and desktop access, then try Tools > Save Logs again.' 'OK' 'Warning' | Out-Null; return }
    if ($result.Empty) { Show-Msg 'There are no logs yet. Play once first.' | Out-Null; return }
    $select = $result.Full
    $full = Split-Path $result.Full -Leaf
    if ($result.Share) {
        $select = $result.Share
        $size = [Math]::Max(1, [Math]::Ceiling($result.ShareBytes / 1KB))
        $message = "Attach this ZIP to your bug report ($size KB)`n$(Split-Path $select -Leaf)`n`nIt contains recent log excerpts and settings. Keep the full desktop ZIP with any GPU captures in case the developers ask for it.`n$full"
    } elseif ($result.FullBytes -gt 8MB) {
        $message = "Full logs saved to your desktop.`n$full`n`nCould not create a smaller ZIP for sharing."
    } else {
        $message = "Logs saved to your desktop. Attach this ZIP to your report.`n$full"
    }
    Show-Msg $message | Out-Null
    Start-Process explorer.exe "/select,`"$select`""
}

# ---- reports (only with $ReportUrl set) ----
# Text that leaves the PC: the user name, the PC's name and network addresses (multiplayer peers) are taken out.
function Protect-ReportText([string]$text) {
    $text = Protect-ReportSecrets $text
    if ($env:USERNAME -and $env:USERNAME.Length -ge 2) { $text = $text -replace [regex]::Escape($env:USERNAME), 'user' }
    if ($env:COMPUTERNAME -and $env:COMPUTERNAME.Length -ge 3) { $text = $text -replace [regex]::Escape($env:COMPUTERNAME), 'pc' }
    $prof = Split-Path -Leaf ([Environment]::GetFolderPath('UserProfile'))
    if ($prof -and $prof.Length -ge 2) { $text = $text -replace [regex]::Escape($prof), 'user' }
    if ($env:USERDOMAIN -and $env:USERDOMAIN.Length -ge 3 -and $env:USERDOMAIN -ne $env:COMPUTERNAME) { $text = $text -replace [regex]::Escape($env:USERDOMAIN), 'domain' }
    $text = $text -replace '(?<![\w:.])(?=[0-9a-fA-F:]{6,39}(?![\w:.]))(?=[0-9a-fA-F:]*::|(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4})[0-9a-fA-F:]+', '<ip>'
    $text -replace '\b(?:\d{1,3}\.){3}\d{1,3}\b', '<ip>'
}
# Only the launcher's fixed header for this exact run is evidence of its
# build. Do not infer it from the install folder, current exe or environment.
function Get-CrashContext($Session) {
    function Read-RunHeader($path, $limit) {
        try {
            $stream = [IO.File]::Open($path, 'Open', 'Read', 'ReadWrite')
            $reader = [IO.StreamReader]::new($stream)
            try {
                $buffer = [char[]]::new($limit)
                $count = $reader.ReadBlock($buffer, 0, $limit)
                [string]::new($buffer, 0, $count)
            } finally { $reader.Dispose() }
        } catch [IO.IOException], [UnauthorizedAccessException] { '' }
    }
    $context = @{ Version='unknown'; Engine=''; Profile=''; Mode=''; StartedUtc=''
        Cpu=$hw.Cpu; Gpu=$hw.Gpu; RamGB=$hw.RamGB; VramGB=$hw.VramGB }
    if (!$Session.Path -or [IO.Path]::GetFileName($Session.Path) -notmatch '^run-([0-9]{8}-[0-9]{6})\.log\.err\z') { return $context }
    $path = Join-Path $Root "logs\settings-$($Matches[1]).txt"
    $lines = (Read-RunHeader $path 8192) -split '\r?\n', 6
    if ($lines[0] -match '^([a-z0-9 .()+_@/-]{1,80}) \| \d+ threads \| (\d{1,4}) GB RAM \| ([a-z0-9 .()+_@/-]{1,80}) (?:RDNA[0-9.]+|Other) (\d{1,4}) GB$') {
        $context.Cpu = Protect-ReportText $Matches[1]
        $context.RamGB = [int]$Matches[2]
        $context.Gpu = Protect-ReportText $Matches[3]
        $context.VramGB = [int]$Matches[4]
    }
    if ($lines[1] -match '^(RX [5679]000|RX 400/500|GTX (?:9|10|16)xx|RTX [2-5]0xx|NVIDIA|Vega|Intel Arc|Other)(?: \(lighter\))? +\|') { $context.Profile = $Matches[1] }
    if ($lines[3] -match '^engine=.+ sha256=([a-f0-9]{64}) rxStamp=') { $context.Engine = $Matches[1].ToLowerInvariant() }
    if ($lines[4] -cmatch '^release=([0-9]{4}\.[0-9]{2}\.[0-9]{2}\.[0-9]{1,6}|unknown) mode=(play|benchmark|tune|script) startedUtc=([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z)$') {
        $context.Version = $Matches[1]
        $context.Mode = $Matches[2]
        $context.StartedUtc = $Matches[3]
    }
    # On a hybrid system enumeration order need not match D3D12's choice.
    # Accept only the selected adapter, never a skipped or enumerated one.
    $head = (Read-RunHeader $Session.Path 262144) -replace '\x1b\[[0-9;]*m', ''
    if ($head -match '(?m)^[0-9T:.-]+Z +INFO jaxe_gpu::host: host device: selected high-performance adapter adapter=([a-z0-9 .()+_@/-]{1,80}) vendor=0x[0-9a-f]{4} vram_mb=(\d{1,7})\r?$') {
        $context.Gpu = Protect-ReportText $Matches[1]
        $context.VramGB = [math]::Round([int]$Matches[2] / 1024)
    }
    $context
}

# The line that names the last crash (from the newest run's error log, else jaxe's crashes.log) and a short
# signature of it, the same for every player who hits that crash: the relay counts repeats by it.
function Get-CrashHeadline($Session, $Context) {
    $line = ''
    $pattern = [regex]::new('(?im)^[^\r\n]*?(?:host GPU failure:|host GPU device removed (?:after|while)\b|unhandled exception|panic on thread|panicked|host abort \(|(?:copies back: |mips: the title''s branch )[^\r\n]*; stopping|title: (?:aborts|calls terminate|passed an invalid parameter)\b)[^\r\n]*')
    $err = if ($Session) {
        if ($Session.Path) { Get-Item -LiteralPath $Session.Path -ErrorAction SilentlyContinue }
    } else { Get-ChildItem -LiteralPath (Join-Path $Root 'logs') -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTimeUtc, Name -Descending | Select-Object -First 1 }
    if ($err) {
        $text = Read-ReportTail $err.FullName 400000
        # Prefer the terminal line over earlier tracing and driver diagnostics.
        $line = [regex]::Match($text, '(?im)^jaxe: (?:host GPU failure:|unhandled exception\b|panic on thread\b)[^\r\n]*').Value
        if (!$line) { $line = $pattern.Match($text).Value }
    }
    if (-not $line -and $TitleId) {
        $history = Join-Path $DataRoot "$TitleId\crashes.log"
        # With neither a run log nor an observed process, the history could
        # belong to a different launch entirely. Leave that report ungrouped.
        if (($err -or $Session.Started -or $Session.ProcessId) -and (Test-Path -LiteralPath $history -PathType Leaf)) {
            $failure = Select-CrashHistory (Read-ReportTail $history 400000) $Session $err -Headline
            if ($failure) { $line = $pattern.Match($failure).Value }
        }
    }
    $line = ([string]$line).Trim() -replace '\x1b\[[0-9;]*m', ''
    $line = $line -replace '^\d{4}-\d\d-\d\dT\S+Z\s+\w+\s+', ''
    if (-not $line) { return [pscustomobject]@{ Summary = ''; Signature = '' } }
    # Queue depths and submission counts change on every run. Compare device
    # removals within a build and card, retaining the reason and first stopped
    # pipeline context before shortening the human-readable summary.
    if (!$Context) { $Context = Get-CrashContext $Session }
    $build = "$($Context.Version)|$($Context.Engine)"
    if ($line -match 'host GPU device removed after (?:\d+ submissions|a submission)\b') {
        # A failed breadcrumb query can precede the removal reason by hundreds
        # of characters. Never use its HRESULT as the driver error.
        $prefix = ($line -split ';', 2)[0]
        $noBreadcrumbs = $line -match 'no breadcrumbs'
        $reason = [regex]::Match($line, '(?i)device removed:[^;]*?(0x887a[0-9a-f]{4})').Groups[1].Value
        if (!$reason) { $reason = [regex]::Match($prefix, '(?i)0x887a[0-9a-f]{4}').Value }
        $op = $pipeline = ''
        $stops = [regex]::Matches($line, 'stopped at command (\d+) of \d+ \(op (\d+)\)')
        if ($stops.Count) {
            # DRED can list several queued lists before a partially completed
            # one. Match both the command and op within that one list only.
            $index = 0
            for ($i = 0; $i -lt $stops.Count; $i++) {
                if ($stops[$i].Groups[1].Value -ne '0') { $index = $i; break }
            }
            $stop = $stops[$index]
            $command = $stop.Groups[1].Value
            $op = $stop.Groups[2].Value
            $end = if ($index + 1 -lt $stops.Count) { $stops[$index + 1].Index } else { $line.Length }
            $commands = $line.Substring($stop.Index, $end - $stop.Index)
            $stage = '(?:compute|mesh|vertex|pixel) [a-fA-F0-9]{16}'
            $program = "\[($stage(?:, $stage)*)\]"
            if ($command -ne '0') {
                $pipeline = [regex]::Match($commands, "; command $command \(op $op\): [^;\[]*?$program").Groups[1].Value
            } elseif ($stops.Count -eq 1) {
                # Only a single queued list with one pipeline is unambiguous.
                $pipeline = [regex]::Match($commands, ('its pipelines \{"' + $program + '"\}')).Groups[1].Value
            }
        }
        $fault = $line -match 'page fault'
        $key = "gpu removed|$build|$($Context.Gpu)|$reason|$op|$pipeline|$fault"
        $line = $prefix
        if ($reason -and !$prefix.Contains($reason)) { $line += "; device removed: $reason" }
        if ($fault) { $line += '; page fault' }
        if ($op) { $line += '; ' + $stop.Value }
        if ($pipeline) {
            if ($command -eq '0') { $line += ' queued' }
            $line += " [$pipeline]"
        }
        if ($noBreadcrumbs -and !$op) { $line += '; no breadcrumbs' }
    } else {
        $key = ($line -replace '\s*\(.*$', '') -replace '0x[0-9a-fA-F]{9,}', '0x#'
        if ($Context.Engine -or $Context.Version -ne 'unknown') { $key = "$build|$key" }
    }
    if ($line.Length -gt 300) { $line = $line.Substring(0, 300) }
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $hash = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes($key.ToLowerInvariant())) }
    finally { $sha.Dispose() }
    [pscustomobject]@{ Summary = $line; Signature = (-join ($hash[0..7] | ForEach-Object { $_.ToString('x2') })) }
}
# Sends a crash report or feedback to the relay: this PC's parts, jaxe's version, the crash's headline, the user's
# words and (with $withLogs) the newest logs and settings as a zip under 2 MB. Returns Ok and, when the relay
# answered, its error word; it never throws and gives up after 25 seconds.
function Send-Report([string]$kind, [string]$message = '', [bool]$withLogs = $true) {
    # Capture the pending game session before the UI starts pumping messages.
    # A second launch must never substitute its logs for the reported crash.
    $helpers = 'Write-LauncherSettings','Read-ReportTail','Copy-LocalReportLog','Add-ReportEvents','New-LogBundle',
        'Protect-ReportSecrets','Protect-ReportText','Optimize-ReportZip','Get-CrashContext','Select-CrashHistory','Get-CrashHeadline','Invoke-ReportUpload'
    $settings = [ordered]@{}
    foreach ($k in $s.Keys) { $settings[$k] = $s[$k] }
    $result = Invoke-Background {
        param($kind, $message, $withLogs, $Root, $TitleId, $DataRoot, $s, $choices, $hw, $Version,
              $ReportUrl, $BuiltinReportUrl, $session, $exitSummary, $withoutLogs)
        $ErrorActionPreference = 'Stop'
        Invoke-ReportUpload $kind $message $withLogs $session $exitSummary $withoutLogs
    } @($kind, $message, $withLogs, $Root, $TitleId, $DataRoot, $settings, $choices, $hw, $Version,
        $ReportUrl, $BuiltinReportUrl, $script:crashSession, $script:crashExitSummary, $script:crashWithoutLogs) 600 -Functions $helpers
    if ($result) { return $result }
    [pscustomobject]@{ Ok = $false; Error = 'prepare' }
}
function Invoke-ReportUpload($kind, $message, $withLogs, $session, $exitSummary, $withoutLogs) {
    $out = [pscustomobject]@{ Ok = $false; Error = 'prepare' }
    if (-not $ReportUrl) { $out.Error = 'off'; return $out }
    $zip = $null; $client = $null; $req = $null; $resp = $null
    try {
        if ($kind -ne 'crash') { $session = $null }
        $context = if ($kind -eq 'crash') { Get-CrashContext $session }
        $head = if ($kind -eq 'crash' -and $exitSummary) {
            # Do not label an exit-code-only report with a previous crash.
            if ($withoutLogs) { $withLogs = $false }
            [pscustomobject]@{ Summary = $exitSummary; Signature = '' }
        } elseif ($kind -eq 'crash') { Get-CrashHeadline $session $context } else { [pscustomobject]@{ Summary = ''; Signature = '' } }
        $parts = if ($context) { $context } else { $hw }
        $meta = [ordered]@{
            kind = $kind; version = [string]$Version; gpu = [string]$parts.Gpu; cpu = [string]$parts.Cpu; vram_gb = [int]$parts.VramGB; ram_gb = [int]$parts.RamGB
            os = [Environment]::OSVersion.Version.ToString(); profile = [string]$s.Profile; lang = [string]$s.Language
            signature = $head.Signature; summary = $head.Summary; message = (Protect-ReportText $message)
        }
        if ($context) {
            $meta.launcher_version = [string]$Version
            $meta.version = $context.Version
            $meta.profile = $context.Profile
            $meta.engine_sha256 = $context.Engine
            $meta.run_mode = $context.Mode
            $meta.started_utc = $context.StartedUtc
        }
        if ($withLogs) {
            foreach ($cap in 400000, 120000, 30000) {
                $zip = New-LogBundle $cap -Session $session
                if (-not $zip -or (Get-Item -LiteralPath $zip).Length -le 1900KB) { break }
                Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue; $zip = $null
            }
        }
        Add-Type -AssemblyName System.Net.Http
        $boundary = 'jaxe' + [guid]::NewGuid().ToString('N')
        $form = New-Object Net.Http.MultipartFormDataContent($boundary)
        # (.NET puts the boundary in quotes, which not every server reads.)
        [void]$form.Headers.Remove('Content-Type')
        [void]$form.Headers.TryAddWithoutValidation('Content-Type', "multipart/form-data; boundary=$boundary")
        # (Each part's own header is written here for the same reason: .NET leaves the names unquoted.)
        $part = New-Object Net.Http.StringContent(($meta | ConvertTo-Json -Compress), [Text.Encoding]::UTF8)
        [void]$part.Headers.TryAddWithoutValidation('Content-Disposition', 'form-data; name="meta"')
        $form.Add($part)
        if ($zip) {
            $part = New-Object Net.Http.ByteArrayContent(, [IO.File]::ReadAllBytes($zip))
            $part.Headers.ContentType = 'application/zip'
            [void]$part.Headers.TryAddWithoutValidation('Content-Disposition', 'form-data; name="logs"; filename="logs.zip"')
            $form.Add($part)
        }
        $client = New-Object Net.Http.HttpClient
        $client.Timeout = [TimeSpan]::FromSeconds(25)
        $req = New-Object Net.Http.HttpRequestMessage([Net.Http.HttpMethod]::Post, $ReportUrl)
        [void]$req.Headers.TryAddWithoutValidation('User-Agent', "jaxe-launcher/$Version")
        # A tester's key (Tools > Tester Key): this PC may send more reports, each posted in full.
        if ($s.TesterKey -and $ReportUrl -eq $BuiltinReportUrl) { [void]$req.Headers.TryAddWithoutValidation('X-Jaxe-Tester', ([string]$s.TesterKey).Trim()) }
        $req.Headers.ExpectContinue = $false
        $req.Content = $form
        $out.Error = 'offline'
        $sending = $client.SendAsync($req)
        $resp = $sending.GetAwaiter().GetResult()
        $body = $null
        try { $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult() | ConvertFrom-Json } catch { }
        if ($resp.IsSuccessStatusCode -and $body -and $body.ok) {
            $out.Ok = $true; $out.Error = ''
            if ($body.duplicate) { $out | Add-Member -NotePropertyName Duplicate -NotePropertyValue $true }
        }
        elseif ($body -and $body.error) { $out.Error = [string]$body.error }
        else { $out.Error = "http $([int]$resp.StatusCode)" }
    } catch {
        # On newer .NET a timed-out request can wrap a socket error. The
        # relay may have received the report before the response timed out.
        for ($cause = $_.Exception; $cause; $cause = $cause.InnerException) {
            if ($cause -is [OperationCanceledException] -or $cause -is [TimeoutException]) {
                $out.Error = 'timeout'
                break
            }
        }
        Write-Verbose "Report failed ($($out.Error)) $($_.Exception.GetBaseException().GetType().Name)"
    } finally {
        if ($resp) { $resp.Dispose() }
        if ($req) { $req.Dispose() }
        if ($client) { $client.Dispose() }
        if ($zip) { Remove-Item -LiteralPath $zip -Force -ErrorAction SilentlyContinue }
    }
    $out
}
# What to tell the user after Send-Report.
function Get-ReportResultText($r) {
    if ($r.Ok -and $r.Duplicate) { return 'This crash has already been reported. Your occurrence was counted. No need to resend.' }
    if ($r.Ok) { return (TL 'msg.reportSent' 'Sent. Thank you!') }
    switch ($r.Error) {
        'prepare' { TL 'msg.reportPrepare' 'Could not prepare the report. Check that the log files are readable and there is space in the temporary folder.' }
        'timeout' { TL 'msg.reportTimeout' 'The report service did not confirm delivery within 25 seconds.' }
        'rate_limited' { TL 'msg.reportRate' 'Not sent. This connection or tester key has reached its hourly or daily report limit.' }
        'bad_tester_key' { TL 'msg.reportBadKey' 'Not sent: the tester key (Tools > Tester Key) is not valid. Check it, or clear it to send as everyone does.' }
        'daily_limit' {
            $reset = [DateTime]::UtcNow.Date.AddDays(1).ToLocalTime().ToString('g')
            (TL 'msg.reportBusy' 'Not sent. The shared daily report limit has been reached. It resets at 00:00 UTC.') + "`n" + ((TL 'msg.reportReset' 'Your local reset time is {0}.') -f $reset)
        }
        default { (TL 'msg.reportFail' 'Delivery could not be confirmed ({0}). Tools > Save Logs saves the logs to your desktop.') -f $r.Error }
    }
}

# Use only fixed messages and validated build identifiers in the dialog.
function Get-LaunchDiagnosis([string]$tail, [string]$commitPrefix = '', [ref]$reportSummary) {
    if ($reportSummary) { $reportSummary.Value = '' }
    $diagnosis = ''
    if ($tail -match '(?im)no table of the pieces'' functions for this build \(pieces\): streamed buffers cannot be bound(?: \(build ([a-f0-9]{16})\))?') {
        $build = $Matches[1]
        $diagnosis = TL 'msg.unsupportedBuild' 'Unsupported game build. Select a supported game folder or update Jaxe.'
        if ($build) { $diagnosis += " ($build)" }
    } elseif ($tail -match '(?im)^Error: unsupported image: expected PE32\+, found Pe32[ \t]*\r?$') {
        $diagnosis = TL 'msg.image32' 'Jaxe requires a supported 64-bit game image. Check the selected game folder. The file is 32-bit.'
        if ($reportSummary) { $reportSummary.Value = 'Expected a 64-bit game image (PE32+), found PE32' }
    # Match the loader's temporary image and its own Windows cause, never a later warning.
    } elseif ($tail -match '(?im)^Error: writing (?:[^\r\n]*[\\/])?jaxe-image-[0-9a-f]{16}\.tmp(?:[ \t]*\r?\n(?:[ \t]*\r?\n)?Caused by:\r?\n[ \t]+|: )[^\r\n]*\(os error 112\)[ \t]*\r?$') {
        $diagnosis = TL 'msg.cacheFull' 'The cache drive is full (Windows error 112). Free space on the drive containing the Jaxe cache and try again.'
        if ($reportSummary) { $reportSummary.Value = 'Game image cache drive full (Windows error 112)' }
    } elseif ($tail -match '(?im)^Error: Jaxe requires D3D12 enhanced barriers \(0x887A0004\)\.\s*$') {
        $diagnosis = TL 'msg.enhancedBarriers' 'Jaxe requires Direct3D 12 enhanced barriers. Update your graphics driver or select a compatible GPU, then restart Jaxe.'
    } elseif ($tail -match 'no compatible hardware adapter selected; D3D12 returned a software adapter') {
        $diagnosis = TL 'msg.softwareAdapter' 'Windows selected a software renderer. Check that your hardware GPU is enabled and its display driver is installed, then restart Jaxe.'
    } elseif ($tail -match '(?im)^Error: (?:no replacement shaders:|the replacement shaders'' folder [^\r\n]* cannot be read:)') {
        $diagnosis = TL 'msg.shaderFolder' 'Jaxe cannot load replacement shaders. Extract the full release ZIP with bin\shader-replace intact. If you set JAXE_SHADER_REPLACE, check that folder.'
    } elseif ($tail -match '(?im)^Error: precompile stalled during [^\r\n]* after 60s without progress\b') {
        $hint = TL 'msg.shaderStall' 'No progress for 60 seconds. Use {0} to retry. If it stalls again, use {1} to save the compiler logs.'
        $diagnosis = $hint -f (TL 'tool.Compile Shaders' 'Compile Shaders'), (TL 'tool.Save Logs' 'Save Logs')
    } elseif ($tail -match '(?im)^Error: Jaxe could not initialize Direct3D 12 \(0x887E0003\)\.\s*$' -or
              ($tail -match '(?i)\b0x887E0003\b' -and $tail -match '(?im)^Error: no D3D12 device\s*$')) {
        $diagnosis = TL 'msg.d3dRuntime' 'The D3D12 runtime does not match the engine. Restore the bin\D3D12 folder from the same release ZIP as jaxe.exe.'
    } elseif ($tail.IndexOf('memory allocation of ', [StringComparison]::OrdinalIgnoreCase) -ge 0) {
        $failure = [regex]::Match($tail, '(?im)^[ \t]*memory allocation of ([0-9]{1,20}) bytes failed[ \t]*\r?$')
        if (!$failure.Success) { return '' }
        # Only the pager evidence can come from the start of this run. Keep the
        # refusal, its size and its system commit sample on the same line.
        $before = $commitPrefix + $tail.Substring(0, $failure.Index)
        $marker = 'the host refused to commit pages of the arena'
        $breaks = [char[]]"`r`n"
        $from = 0
        while ($true) {
            $at = $before.IndexOf($marker, $from, [StringComparison]::OrdinalIgnoreCase)
            if ($at -lt 0) { return '' }
            $start = $before.LastIndexOfAny($breaks, $at) + 1
            $end = $before.IndexOfAny($breaks, $at)
            if ($end -lt 0) { $end = $before.Length }
            $refusal = $before.Substring($start, $end - $start) -replace '\x1b\[[0-9;]*m', ''
            if ($refusal -match '\b(?:os error |win32_error=)1455\b') { break }
            $from = $end
        }
        $diagnosis = TL 'msg.commitLimit' 'Windows reached its memory commit limit (error 1455). Close other applications and check available disk space and paging file settings before retrying.'
        if ($refusal -match '\blen=0x([a-f0-9]{1,15})\b') {
            $size = [Convert]::ToInt64($Matches[1], 16)
            $request = TL 'msg.commitRequest' 'Windows refused {0} bytes for streamed data. A later allocation of {1} bytes failed.'
            $diagnosis += "`n" + ($request -f $size, $failure.Groups[1].Value)
        }
        $used = if ($refusal -match '\bsystem_committed_bytes=([0-9]{1,18})\b') { [long]$Matches[1] }
        if ($used -and $refusal -match '\bsystem_commit_limit_bytes=([0-9]{1,18})\b') {
            $limit = [long]$Matches[1]
            $sample = TL 'msg.commitSample' 'System commit near the refusal was {0:F1} of {1:F1} MiB.'
            $diagnosis += "`n" + ($sample -f ($used / 1MB), ($limit / 1MB))
        }
    }
    $diagnosis
}

# Prepare known pipelines on disk using the same settings and cache as Play.
# Tools that only read or open something, and so can be used while shaders compile.
$CompileSafeTools = 'Export Bindings', 'Export Settings', 'Create Desktop Shortcut', 'Copy Launch Info', 'Open Mods Folder', 'Open VISE Scripts Folder', 'Open AMD-NR Folder', 'AMD Fluid Motion Frames', 'Open Logs', 'Send Feedback'
$script:compileTools = New-Object Collections.ArrayList   # The other tools' buttons.
function Set-CompileBar([bool]$on) {
    $script:compiling = $on
    if ($on) {
        $uiCompileSub.Text = '...'
        $uiCompileDone.Width = New-Object Windows.GridLength 0, 'Star'; $uiCompileLeft.Width = New-Object Windows.GridLength 1, 'Star'
        $script:compileOff = @(@($uiVersionsBtn, $uiUpdBtn, $uiPlayBtn, $uiHeroGo, $gb, $autoBtn, $tuneBtn, $pageBtn, $benchBtn, $nrPopupBtn,
            $script:nrDlSuiteBtn, $script:nrDlMochiBtn, $script:nrDlXessBtn, $script:nrDlLchBtn) +
            @($script:compileTools) | Where-Object { $_ -and $_.IsEnabled })
        foreach ($c in $script:compileOff) { $c.IsEnabled = $false }
        $uiCompileBar.Visibility = 'Visible'
    } else {
        foreach ($c in $script:compileOff) { $c.IsEnabled = $true }
        $script:compileOff = @()
        $uiCompileBar.Visibility = 'Collapsed'
    }
}
# Runs the window normally until the compiler ends or the launcher closes.
function Wait-CompileInline($process, [string]$log) {
    $script:compileWait = @{ Process = $process; Log = $log; Frame = (New-Object Windows.Threading.DispatcherFrame) }
    $timer = New-Object Windows.Threading.DispatcherTimer
    $timer.Interval = [TimeSpan]::FromMilliseconds(250)
    $timer.Add_Tick({
        $w = $script:compileWait
        if ($script:closing -or $w.Process.HasExited) { $w.Frame.Continue = $false; return }
        if (!$w.Log) { return }  # Progress is in the console when the log directory is unavailable.
        $line = Get-Content -LiteralPath $w.Log -Tail 1 -ErrorAction SilentlyContinue
        # A warm run can print the final count and the cache summary between polls.
        # Keep Play locked until exit, even if only the summary is visible.
        if ($line -match '^done: \d+ pipeline jobs processed in [\d.]+s including cache writes$' -or
            $line -match '^precompile: [^|]+ (\d+) / \1\s+100% in [\d.]+s$') {
            $uiCompileSub.Text = TL 'msg.compileFinishing' 'Finishing shader preparation...'
            $part = 1
        } elseif ($line -match '^precompile: (.+)$') {
            $uiCompileSub.Text = $Matches[1]
            if ($line -notmatch '(\d+) / (\d+)' -or [double]$Matches[2] -le 0) { return }
            $part = [math]::Min([double]1, [double]$Matches[1] / [double]$Matches[2])
        } else { return }
        $uiCompileDone.Width = New-Object Windows.GridLength $part, 'Star'
        $uiCompileLeft.Width = New-Object Windows.GridLength (1 - $part), 'Star'
    })
    try {
        Set-CompileBar $true
        $timer.Start()
        [Windows.Threading.Dispatcher]::PushFrame($script:compileWait.Frame)
    } finally {
        $timer.Stop()
        Set-CompileBar $false
        $script:compileWait = $null
    }
}

function Start-Compile {
    # The launcher's own GPU check uses jaxe.exe too.
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue |
        Where-Object { $_.Id -ne $script:barPid }) {
        Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null
        return
    }
    Use-Engine $hw $s
    if (-not (Test-Path -LiteralPath $Exe -PathType Leaf)) {
        Show-Msg "The engine is missing ($Exe). Extract the release zip again before compiling shaders." 'OK' 'Error' | Out-Null
        return
    }
    if (Test-Path -LiteralPath "$Exe.new") {
        if ($script:barPid -and $Exe -eq $ExeMain) {
            Show-Msg (TL 'msg.waitGpuUpdate' 'Wait for the GPU check to finish, then retry so the engine can update.') | Out-Null
            return
        }
        Move-Item -LiteralPath "$Exe.new" $Exe -Force
    }
    Initialize-Cache
    # The game's own switches (the AMD crash fix's change the translated shaders): compiled without them, every
    # pipeline was made again at the next game start on RX 6000 cards (Auto turns the fix on there).
    Get-ChildItem env: | Where-Object Name -match '^JAXE_' | ForEach-Object { Remove-Item "env:$($_.Name)" -ErrorAction SilentlyContinue }
    $l = Get-Launch $hw $s
    foreach ($k in $l.Env.Keys) { Set-Item "env:$k" ([string]$l.Env[$k]) }
    $env:JAXE_LAUNCHER_DIR = $Root
    try { $driverEngine = Initialize-DriverEngine $s $Exe $l.DriverAdapter }
    catch { Show-Msg $_.Exception.Message 'OK' 'Error' | Out-Null; return }
    $env:JAXE_CACHE_DIR = $Cache; $env:JAXE_DATA_DIR = $DataRoot; $env:JAXE_GAME_DIR = $s.GameDir
    $redirect = @{}
    try {
        $dir = [IO.Directory]::CreateDirectory((Join-Path $Root 'logs\compile'))
        $prefix = Join-Path $dir.FullName ("precompile-" + (Get-Date -Format 'yyyyMMdd-HHmmss-fff'))
        $redirect = @{ RedirectStandardOutput="$prefix.log"; RedirectStandardError="$prefix.err"; WindowStyle='Hidden' }
    } catch {
        # A read-only log folder should still allow compilation in the console.
        Show-Msg 'Unable to save the compiler log. Progress will appear in a separate window.' 'OK' 'Warning' | Out-Null
    }
    # Save the identity of this attempt, even if the player updates before exporting logs.
    $compileStarted = [DateTime]::UtcNow.ToString('o')
    $compileVersion = if ($Version -match '^\d+(?:\.\d+){1,3}\z') { $Version } else { 'unknown' }
    $compileHash = 'unknown'
    if ($redirect.Count) {
        try { $compileHash = (Get-FileHash -LiteralPath $Exe -Algorithm SHA256 -ErrorAction Stop).Hash }
        catch { Write-Verbose 'Compiler hash unavailable' }
    }
    try { $p = Start-Process -FilePath $driverEngine -ArgumentList 'precompile' -WorkingDirectory $Root -PassThru -ErrorAction Stop @redirect }
    catch {
        $reason = $_.Exception.GetBaseException()
        if ($reason.NativeErrorCode -eq 1223 -or $reason.HResult -eq 0x800704C7) {
            Show-Msg (TL 'msg.compileCanceled' 'Shader compilation was canceled. The compiler did not start.') 'OK' 'Information' | Out-Null
            return
        }
        Show-Msg "Could not start the shader compiler. Check access to the engine and logs\compile folder. $($_.Exception.Message)" 'OK' 'Warning' | Out-Null
        return
    }
    # Waited for with the window still answering (as Invoke-Background does), not with Start-Process -Wait: a window
    # that did not answer for the minutes of a compile was replaced by Windows' 'Not responding' copy, and the message
    # after it then failed with 'Invalid window handle' (Windows error 1400). Play and the tools are off meanwhile.
    $busy = ($script:play -and $script:play.Enabled)
    $script:bgBusy = $true
    # (The compile is a jaxe.exe too: the window's 'game running' look leaves this one out.)
    $script:compilePid = $p.Id
    $progress = $redirect.Count -and $script:uiBusy
    # The compiler took its switches when it started. Later edits cannot reach it, so the settings stay usable: a bar
    # above Play shows the progress, and only what needs the engine, its files or the cache is off meanwhile.
    $inline = [bool]$script:uiCompileBar
    try {
        [void]$p.Handle
        if ($inline) { Wait-CompileInline $p $redirect.RedirectStandardOutput }
        elseif ($progress) {
            Set-UiBusy $true (TL 'tool.Compile Shaders' 'Compile Shaders') '...'
            $next = [DateTime]::MinValue
        }
        if ($busy) { $script:play.Enabled = $false }
        if ($script:f -and !$inline) { $script:f.UseWaitCursor = $true }
        while (-not $p.HasExited) {
            if ($script:closing) { return }
            if ($progress -and [DateTime]::UtcNow -ge $next) {
                $next = [DateTime]::UtcNow.AddMilliseconds(500)
                $line = Get-Content -LiteralPath "$prefix.log" -Tail 1 -ErrorAction SilentlyContinue
                if ($line -match '^precompile: (.+)$') { $uiBusySub.Text = $Matches[1] }
            }
            [Windows.Forms.Application]::DoEvents()
            Start-Sleep -Milliseconds 50
        }
        $p.WaitForExit()
        $exit = $p.ExitCode
        if ($redirect.Count) {
            try {
                [IO.File]::WriteAllLines("$prefix.txt", [string[]]@(
                    "exit_code=$exit", "started_utc=$compileStarted",
                    "launcher_version=$compileVersion", "engine_sha256=$compileHash"
                ))
            }
            catch { Write-Verbose $_ }
        }
    } finally {
        $p.Dispose()
        $script:compilePid = $null
        if ($progress -and !$inline) { Set-UiBusy $false }
        if ($script:f -and !$inline) { $script:f.UseWaitCursor = $false }
        if ($busy) { $script:play.Enabled = $true }
        $script:bgBusy = $false
    }
    if ($exit -eq 3) { Show-Msg (TL 'msg.shaderEmpty' 'Nothing to prepare yet. Play to record which shaders the game uses.') 'OK' 'Information' | Out-Null; return }
    if ($exit -ne 0) {
        $detail = if ($redirect.Count) {
            $errFile = Get-Item -LiteralPath "$prefix.err" -ErrorAction SilentlyContinue
            $commitPrefix = ''
            $tail = Read-CrashRunTail $errFile ([ref]$commitPrefix)
            Get-LaunchDiagnosis $tail $commitPrefix
        }
        if (!$detail) { $detail = 'Use Tools > Save Logs and include the ZIP in your bug report.' }
        Show-Msg "Compiling stopped with an error (code $exit).`n`n$detail" 'OK' 'Warning' | Out-Null
        return
    }
    Show-Msg (TL 'msg.shaderReady' 'Shader cache prepared. The game still loads cached pipelines at startup and may compile new ones as you play.') | Out-Null
}

# Classic uses the Windows adapter selected by the previous launcher. Keep
# the engine's result separately so switching back works without another probe.
function Initialize-ProfileHardware {
    $script:updatedHardware = $hw
    $script:classicHardware = $hw.PSObject.Copy()
    # Only Classic uses a capped reading, and only for compatibility.
    if ($hw.ClassicVramGB) { $script:updatedHardware.ClassicVramGB = $null }
    if (!$script:Rx6700Test -and $script:classicHardware.ClassicVramGB) {
        $script:classicHardware.VramGB = $script:classicHardware.ClassicVramGB
    }
    if ($s.ProfileRules -eq 'Classic') { $script:hw = $script:classicHardware }
}

# A timer can keep raising ERROR_NOT_ENOUGH_QUOTA while its first dialog is
# still running the dispatcher. Wait for 30 quiet seconds before warning again.
function Show-LauncherQuotaError($exception) {
    $line = 'unknown'
    for ($ex = $exception; $ex; $ex = $ex.InnerException) {
        $record = $ex.ErrorRecord
        if ($record.InvocationInfo.ScriptLineNumber) { $line = $record.InvocationInfo.ScriptLineNumber }
        if ($ex.NativeErrorCode -eq 1816 -or $ex.HResult -eq 0x80070718) { break }
        if ($record.Exception.NativeErrorCode -eq 1816 -or $record.Exception.HResult -eq 0x80070718) {
            $ex = $record.Exception
            break
        }
    }
    if (!$ex) { return $false }
    if ($script:quotaPromptOpen) { return $true }
    if ($script:quotaQuiet -and $script:quotaQuiet.Elapsed.TotalSeconds -lt 30) {
        $script:quotaQuiet.Restart()
        return $true
    }
    $script:quotaPromptOpen = $true
    try {
        $details = "window win32=1816 type=$($ex.GetType().FullName) line=$line PowerShell=$($PSVersionTable.PSVersion)"
        try {
            # Keep method names only. Raw stacks and messages can contain local paths.
            $stack = [Diagnostics.StackTrace]::new($ex, $false)
            if (!$stack.FrameCount -and $ex -ne $exception) { $stack = [Diagnostics.StackTrace]::new($exception, $false) }
            $frames = for ($i = 0; $i -lt [Math]::Min(10, $stack.FrameCount); $i++) {
                $method = $stack.GetFrame($i).GetMethod()
                if ($method.DeclaringType) { "$($method.DeclaringType.FullName).$($method.Name)" }
            }
            $dir = [IO.Directory]::CreateDirectory((Join-Path $Root 'logs\launcher'))
            $log = "$([DateTime]::UtcNow.ToString('o')) $details`n" + ($frames -join "`n")
            [IO.File]::WriteAllText((Join-Path $dir.FullName 'last-error.txt'), $log)
        } catch { Write-Verbose 'Could not save launcher diagnostics' }
        $hint = 'Windows reached a resource limit. Wait a moment and try again. If it keeps happening, restart the launcher and report what you were doing.'
        if ($script:i18n -and $s) { $hint = TL 'msg.quotaError' $hint }
        try { Show-Msg "$hint`n`n$details" 'OK' 'Error' | Out-Null } catch { }
    } finally {
        $script:quotaPromptOpen = $false
        $script:quotaQuiet = [Diagnostics.Stopwatch]::StartNew()
    }
    return $true
}

# PowerShell's localized exception text can include the entire command and path.
# Keep only the failing command, parameter and line for a support report.
function Get-LauncherParameterError($exception, $invocation, $stage) {
    for ($ex = $exception; $ex; $ex = $ex.InnerException) {
        $record = $ex.ErrorRecord
        if ($ex -is [Management.Automation.ParameterBindingException]) {
            $reason = 'binding'
            if ($ex.ParameterName -match '^[a-z][a-z0-9]{0,63}$') { $reason += " -$($ex.ParameterName)" }
        } elseif ($ex.NativeErrorCode -eq 87 -or $record.Exception.NativeErrorCode -eq 87 -or
                  ($ex -is [IO.IOException] -and $ex.HResult -eq -2147024809) -or
                  ($record.Exception -is [IO.IOException] -and $record.Exception.HResult -eq -2147024809)) {
            # ERROR_INVALID_PARAMETER, also wrapped as an IO error (0x80070057).
            # Ordinary ArgumentException uses the same HRESULT.
            $reason = 'win32=87'
        } else { continue }
        if ($record.InvocationInfo) { $invocation = $record.InvocationInfo }
        $command = $invocation.MyCommand.Name
        if ($command -notmatch '^[a-z]+-[a-z][a-z0-9]{0,63}$') { $command = 'unknown' }
        $line = if ($invocation.ScriptLineNumber) { $invocation.ScriptLineNumber } else { 'unknown' }
        $details = "$stage $command $reason line=$line PowerShell=$($PSVersionTable.PSVersion)"
        try {
            $dir = [IO.Directory]::CreateDirectory((Join-Path $Root 'logs\launcher'))
            [IO.File]::WriteAllText((Join-Path $dir.FullName 'last-error.txt'), "$([DateTime]::UtcNow.ToString('o')) $details")
        } catch { Write-Verbose 'Could not save launcher diagnostics' }
        # Startup can fail before the language tables are loaded.
        $hint = 'PowerShell could not run a launcher command. Check that the drive is available. Extract the full Jaxe ZIP to a new writable folder and retry. If it happens again, report the details below.'
        if ($script:i18n -and $s -and (Get-Command TL -CommandType Function -ErrorAction SilentlyContinue)) {
            $hint = TL 'msg.parameterError' $hint
        }
        return "$hint`n`n$details"
    }
}

# Optional UI failures should leave a clue without logging paths, values or exception text.
$script:reportedUiErrors = @{}
function Write-LauncherDiagnostic([string]$operation, $failure) {
    if ($script:reportedUiErrors[$operation]) { return }
    $script:reportedUiErrors[$operation] = $true
    try {
        $dir = [IO.Directory]::CreateDirectory((Join-Path $Root 'logs\launcher'))
        $file = Join-Path $dir.FullName 'ui.log'
        $ex = $failure.Exception.GetBaseException()
        $line = '{0:o} {1} {2} 0x{3:X8} line {4}' -f [datetime]::UtcNow, $operation, $ex.GetType().Name, $ex.HResult, $failure.InvocationInfo.ScriptLineNumber
        if ([IO.File]::Exists($file) -and [IO.FileInfo]::new($file).Length -gt 64KB) { [IO.File]::WriteAllText($file, '') }
        [IO.File]::AppendAllText($file, "$line`r`n")
    } catch { Write-Verbose 'Could not save launcher diagnostics' }
}

# Give the worker its own function definitions and explicit inputs. Only the STA
# builds WPF resources. Profiles and Play must see a complete hardware snapshot.
function Start-LauncherProbe {
    $ps = [powershell]::Create()
    try {
        [void]$ps.AddScript({
            param($engine, $definitions)
            $ErrorActionPreference = 'Stop'
            foreach ($name in $definitions.Keys) {
                Set-Item "Function:\$name" ([scriptblock]::Create($definitions[$name]))
            }
            $hw = Get-Hardware
            $script:FlareEngines = @{}
            if ([IO.File]::Exists($engine)) { [void](Test-FlareEngine $engine) }
            @{ Hardware = $hw; Engines = $script:FlareEngines }
        }).AddArgument($ExeMain).AddArgument(@{
            'Test-FlareEngine' = ${function:Test-FlareEngine}.ToString()
            'Get-Hardware' = ${function:Get-Hardware}.ToString()
            'Get-CpuLayout' = ${function:Get-CpuLayout}.ToString()
            'Get-GpuGeneration' = ${function:Get-GpuGeneration}.ToString()
            'Get-RamNotice' = ${function:Get-RamNotice}.ToString()
        })
        return @{ PowerShell = $ps; Pending = $ps.BeginInvoke() }
    } catch {
        $ps.Dispose()
        Write-LauncherDiagnostic 'StartProbe' $_
    }
}

# ---------- window ----------
try {
$hw = $null
if (!$NoGui -and !$Tune) {
    $probe = Start-LauncherProbe
    try {
        . "$PSScriptRoot\launcher\native.ps1"
        . "$PSScriptRoot\launcher\styles.ps1"
        if ($probe) {
            try {
                $snapshot = $probe.PowerShell.EndInvoke($probe.Pending)[0]
                $hw = $snapshot.Hardware
                $script:FlareEngines = $snapshot.Engines
            }
            catch { Write-LauncherDiagnostic 'StartupProbe' $_ }
        }
    } finally {
        if ($probe) { $probe.PowerShell.Dispose(); $probe = $null }
    }
}
# Console launches and systems without a working background runspace.
if (!$hw) {
    $hw = Get-Hardware
}
if ($Rx6700Test) {
    if (!$hw.IsAMD -or $Benchmark -or $Tune -or $IrradianceLimit) { throw 'RX 6700 XT test mode requires normal play on an AMD GPU.' }
    $hw.Gen = 'RDNA2'
    $hw.VramGB = 12
}
$firstEver = -not (Test-Path -LiteralPath $Ini)
if ($SaveIdentity) { Set-SaveIdentity $SaveIdentity -Persist }
else { Set-SaveIdentity (Get-ActiveIdentity) }
$s = Load-Settings
Initialize-ProfileHardware
# Run detection once. Ordinary restarts retain explicit settings and F10 changes.
if ($firstEver -and -not $NoGui -and $hw.Gpu -and $hw.RamGB) {
    try {
        Reset-AutoSettings $s
        Save-Settings $s
    } catch { Write-LauncherDiagnostic 'FirstRunProfile' $_ }
}
if ($s.CacheDir) { $Cache = $s.CacheDir }
if (-not (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue)) { Remove-OldMods }
# -Tune <fps>: the tuner without the window (and without its question).
if ($Tune) {
    if (!$LinkedRate.Contains("$Tune")) { throw "Unsupported Tune target of $Tune fps. Choose a supported frame rate cap." }
    Invoke-Tune $Tune
    exit
}
if ($IrradianceLimit) { $s.Engine = 'Newest' }
if ($NoGui) {
    if ($PreviewLaunch) { Get-LaunchPreview $s $hw; exit }
    if ($PortableSave -and !$Benchmark) {
        try { Show-PortableSave $PortableSave }
        catch { Show-Msg $_.Exception.Message 'OK' 'Error' | Out-Null }
    }
    if ($Benchmark) { Start-Benchmark $s $hw | Out-Null } else { Start-Game $s $hw | Out-Null }
    exit
}

# ---- Languages (System > Language) ----
# T reads the selected language from $i18n, falling back to English, then the key itself.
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
    'shadow.title' = 'Flicker protection'
    'shadow.Auto' = 'Auto'
    'shadow.Off' = 'Off'
    'shadow.Aggressive' = 'Aggressive'
    'shadow.try' = 'Try next game'
    'shadow.keep' = 'Keep for this setup'
    'shadow.cancel' = 'Cancel test'
    'shadow.undo' = 'Undo'
    'shadow.disabled' = 'No tests or saved changes will apply.'
    'shadow.unavailable' = 'No test available. Use the current Radeon engine with bundled shaders and Radeon lighting off. Series S only has a test for Low global illumination.'
    'shadow.gi' = 'Medium global illumination leaves shadow settings unchanged and may lower FPS.'
    'shadow.base' = 'Auto suggests a test after repeated flashes. Aggressive applies the experiment on every eligible launch.'
    'shadow.detected' = 'Possible flicker in the last game.'
    'shadow.tested' = 'Did the test help? Keep it or play again with your original settings.'
    'shadow.trial' = 'Next game only. Your saved settings stay intact.'
    'shadow.saved' = 'Saved for this GPU, engine and console profile.'
    'shadow.forcing' = 'Experimental change active on every eligible launch.'
    'shadow.reset' = 'Test the profile''s RT sun shadows instead of your manual value. Requires approval.'
    'shadow.sun' = 'PS5 Pro with Low RT sun shadows.'
    'shadow.both' = 'PS5 Pro with Medium sun shadows and Low RT sun shadows.'
    'shadow.moving' = 'Test with RT moving shadows off. Moving objects may lose shadows.'
    'nav.Play' = 'Play'; 'nav.Fixes' = 'Fixes'; 'nav.Graphics' = 'Graphics'; 'nav.Detail' = 'Detail'; 'nav.Neural' = 'Neural Rendering'; 'nav.Frame warp' = 'Frame warp'; 'nav.Frame generation' = 'Frame generation'; 'nav.Controls' = 'Controls'; 'nav.Mods' = 'Mods'; 'nav.System' = 'System'; 'nav.Tools' = 'Tools'; 'nav.Changelog' = 'Changelog'
    'btn.play' = 'PLAY - F5'; 'btn.resetTab' = 'Reset tab'; 'btn.controls' = '? Keybinds'; 'btn.switches' = 'Switches'
    'footer.launchWith' = 'LAUNCH WITH'; 'footer.tweak' = 'custom tweak'; 'footer.tweaks' = 'custom tweaks'
    'search.placeholder' = 'Search settings, tools and fixes...'
    'slot.Load' = 'Load'; 'slot.Save' = 'Save'; 'slot.word' = 'Slot'
    'slot.rename' = 'Rename setup'
    'slot.hint' = 'Double-click or press F2 to rename.'
    'slot.reset' = 'Leave the name blank to show {0}.'
    'slot.cancel' = 'Cancel'
    'msg.slotInvalid' = 'Invalid profiles.json'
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
# Load only languages actually used. Keep decoded tables across live switches.
function Initialize-LauncherLanguage([string]$language) {
    if ($script:i18n.ContainsKey($language)) { return }
    $data = switch ($language) {
        $LangEs {
            . "$PSScriptRoot\launcher\lang-es.ps1"
            break
        }
        $LangFr {
            . "$PSScriptRoot\launcher\lang-fr.ps1"
            break
        }
        $LangPt {
            . "$PSScriptRoot\launcher\lang-pt.ps1"
            break
        }
        $LangZhS {
            . "$PSScriptRoot\launcher\lang-zhs.ps1"
            break
        }
        $LangZhT {
            . "$PSScriptRoot\launcher\lang-zht.ps1"
            break
        }
        $LangKo {
            . "$PSScriptRoot\launcher\lang-ko.ps1"
            break
        }
        $LangJa {
            . "$PSScriptRoot\launcher\lang-ja.ps1"
            break
        }
        $LangRu {
            . "$PSScriptRoot\launcher\lang-ru.ps1"
            break
        }
        $LangDe {
            . "$PSScriptRoot\launcher\lang-de.ps1"
            break
        }
        $LangTr {
            . "$PSScriptRoot\launcher\lang-tr.ps1"
            break
        }
        default { return }
    }
    # key|text with ASCII-safe \uXXXX and \n escapes, as in the original tables.
    $table = @{}
    foreach ($line in $data.Split([char]10)) {
        $at = $line.IndexOf('|')
        if ($at -gt 0) { $table[$line.Substring(0, $at)] = [regex]::Unescape($line.Substring($at + 1).TrimEnd([char]13)) }
    }
    $script:i18n[$language] = $table
}
$i18n['English']['nr.native'] = 'Native Mochi (experimental)'
$i18n['English']['nr.nativePreset'] = 'Balanced runs before upscaling. Quality runs after it. Low latency runs at 75% before upscaling. Custom lets you reuse one frame with Model Interleave.'
$i18n['English']['nr.managed'] = 'Choose {0} to edit preset values. When Jaxe manages AMD-NR, in-game menu changes last for one session.'
function T($key) {
    $lang = ([string]$s.Language -replace '\s*\([^)]+\)$', '')
    $d = $script:i18n[$lang]
    if ($null -eq $d -and $LangShow -and $LangShow.Contains($lang)) {
        Initialize-LauncherLanguage $lang
        $d = $script:i18n[$lang]
    }
    if ($d -and $d.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$d[$key])) { return [string]$d[$key] }
    $e = $script:i18n['English']
    if ($e.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$e[$key])) { return [string]$e[$key] }
    return [string]$key
}
# TL: text of the picked language for modals, dialogs and changelog; $en (English literal) when that language has none.
function TL($key, $en) {
    $lang = ([string]$s.Language -replace '\s*\([^)]+\)$', '')
    $d = $script:i18n[$lang]
    if ($null -eq $d -and $LangShow -and $LangShow.Contains($lang)) {
        Initialize-LauncherLanguage $lang
        $d = $script:i18n[$lang]
    }
    if ($d -and $d.ContainsKey($key) -and -not [string]::IsNullOrEmpty([string]$d[$key])) { return [string]$d[$key] }
    return [string]$en
}

# =====================================================================================================================
# The launcher window (WPF). The logic above reaches it only through these names: $s (the settings), $boxes and
# $choices, Read-Form, Set-Val, Show-Tier, Show-Msg, $play (.Enabled) and $f (.Hide/.Show/.Close/.UseWaitCursor).
# Colours are DynamicResources (Set-UiTheme), texts go through T / TL and Reg-T, so theme and language switch live.
# =====================================================================================================================

# ---- help texts (shown in the help panel while the mouse is over a setting) ----
$help = @{
    ProfileRules   = "Classic keeps the previous automatic settings. Updated uses the GPU selected by the engine and adjusts detail, output, render scale and frame cap. Manual picks stay in place. Switch back at any time."
    Console        = "Profile chooses Series X or Series S for your PC. PS5 Pro uses ray-traced shadows and needs the newest engine and more video memory. Selecting PS5 Pro also increases detail automatically on compatible desktops. Try Series S if memory runs short. Restart the game to apply changes."
    CameraFov      = "Gameplay field of view. Select 1.0 to restore the original scale. Restart to enable live F10 changes. Default uses your ultrawide options when active. Tight scopes and separate cinematic cameras keep their own view."
    Resolution     = "Classic follows the monitor. Updated fits the display and memory budget, up to 1440p. Monitor allows up to 4K, capped at 1440p below 10 GB VRAM. Game uses the game's own output size. Auto keeps the last standard height limit on wide monitors."
    Upscaler       = "Profile and FSR use stock FSR. Choose an Exact pack explicitly and restart. Choose XeSS, the game's own upscaling or Off for native output. Frame generation requires FSR or XeSS. Lite requests a smaller model via OptiScaler. Detail may suffer. Check Home after launch. Other proxy modes take priority."
    NoExcuseMode   = 'RX 6000/7000 only. Choose the OptiScaler plugin in the official installer. Home opens its controls.'
    NoExcuseFg     = 'Experimental. Offline RX 6000/7000/9000. Use Home for Auto or 2x-6x. RX 6000/7000 need shader packs.'
    Fp8Exact       = 'RX 9000 only. Requires a verified FP8 Exact pack. Missing files use standard FSR 4.'
    DittoSR        = 'DittoSR needs the separate 0.7.1 DLL and offline play.'
    UpscaleQuality = "Internal render resolution scale before FSR or XeSS upscaling:`n- Native (1.0x): Full output resolution (anti-aliasing only $([char]0x2014) sharpest image, highest GPU cost)`n- Ultra Quality (0.77x / 1.3x scale): Near-native clarity with a modest FPS boost`n- Quality (0.67x / 1.5x scale): 2/3 per axis (1440p -> 960p, 4K -> 1440p) $([char]0x2014) best balance`n- Balanced (0.58x / 1.72x scale): Good middle ground for demanding scenes`n- Performance (0.50x / 2.0x scale): Half resolution per axis (1080p -> 540p, 4K -> 1080p)`n- Ultra Performance (0.33x / 3.0x scale): One-third per axis $([char]0x2014) maximum FPS, softest image`nWith FSR or XeSS, Profile chooses the scale based on your GPU and display."
    NativeFsrExact = 'RX 6000/7000 only. Requires a separate INT8 Exact pack. Missing or changed files use stock FSR 4. Restart after switching.'
    FsrVersion     = "Auto requests FSR 4.1 for upscaling. The available version depends on the driver. FSR 2x frame generation uses 3.1 outside the RX 9000 series. Choosing 3.1 also requests that version on RX 9000."
    Taa            = "The game's built-in temporal anti-aliasing (TAA).`nDefault: the game's own setting (recommended with FSR or XeSS).`nNative TAA (no upscaler): renders at full output resolution using the game's TAA with FSR and XeSS off (unless frame generation is on).`nOn (TAA 1) / On (TAA 2): forces TAA mode 1 or 2 while keeping your chosen upscaler.`nOff: turns TAA off at native resolution (turns FSR/XeSS off while frame generation is off, since FSR/XeSS needs jittered frames)."
    FrameRate      = "Classic caps the game at 60 FPS. Updated caps it at 40 FPS below 12 logical processors and 60 FPS otherwise. The 30/60 mode uses frame generation to show extra frames."
    FrameGen       = "Extra generated frames between the game's own: smoother motion, not faster game speed or input. Use only from about 40 real fps up; below that it smears.`nFSR 2x / XeSS 2x: any card. XeSS 3x / 4x: Intel Arc only (other cards get 2x). XeSS 3x / 4x (OptiScaler): any card via OptiFG -> XeFG with XeLL low latency (Home opens menu). XeSS 5x / 6x (AMD-NR): up to 6x Multi-Frame Generation via AMD-NR (3zwr1/AMD-NR---OptiScaler; downloaded on demand). ANR 2x / 3x / 4x (OptiScaler): Apex Neural Rendering FG, downloaded on demand, any card. Selecting ANR uses standalone OptiScaler and skips AMD-NR Suite for that launch.`nTurns FSR on if the upscaler is Game. Turns Anti-Lag 2 off."
    AntiLag        = "AMD Radeon Anti-Lag 2: less delay between your input and the picture.`nAMD cards with a 2024 or newer driver only (RX 6000 and up). Works with Frame generation Off or FSR 2x (for a steady 60 shown: frame rate '30 game, 60 shown' with Frame generation FSR 2x); not with XeSS, ANR or OptiScaler frame generation."
    Engine         = "Which jaxe engine runs the game.`nAuto: the newest engine on every card; on RX 6000 it uses the RX 6000 shader set (downloaded once). If your RX 6000 card crashes on it, pick RX 6000 build (the engine of 2026.12.12.2). Newest: the latest engine on any card. RX 6000 build: the older engine on any card. The RX 6000 build has its own shader cache, so the first start after a change prepares shaders again. The ultrawide output needs Newest, and the Benchmark button always runs Newest."
    MeshGuard      = "On RX 7900 XT and XTX, Profile checks and orders three reported shader pairs and groups full-thickness cable draws in eights. Auto checks all pairs on RX 6700M, 6700 XT, 7900 XT and XTX. On checks all pairs on any GPU. Full checks can reduce FPS substantially. Choose Off to disable."
    CrashFix       = "Fix for AMD cards that crash with 'device removed' a few seconds into the world (RX 6000 mostly; also helped an RX 9000 at the gun shop).`nAuto: on for RX 6000. On: every AMD card: pick it if the game crashes at the gun shop, diving or the shooting range (it can make shadows flicker on RX 9000). The first start after a change rebuilds shaders. Off: only if it causes problems. No effect on NVIDIA or Intel."
    CompileThreads = "Controls CPU threads for both Compile Shaders and Play. Auto adapts to your CPU and GPU. Max uses up to 32 threads, Fewer about half your CPU threads and Few about a quarter.`nMemory and driver limits still apply. If compilation crashes, try Few."
    ShaderOptimizer = "On every GPU, Auto and Combined apply PLACE followed by Split Joins to the screen probe lighting shader. Original disables both passes."
    WaveWidth      = "Advanced. How many lanes each shader wave uses on your card (Radeon runs 32 or 64, NVIDIA and Intel only 32).`nAuto: the widest your card runs (64 on Radeon), what every build has used so far. 32: shaders translated for 32-lane waves; on some Radeon cards and drivers this changes speed or fixes shader glitches (flicker, blocky reflections), on others it is slower.`nWARNING: changing this rebuilds every shader once (the first start after it takes as long as a fresh install), and again when you change it back. Leave it on Auto unless you are testing a shader problem."
    Multiplayer    = "FasterMP online multiplayer (formerly sixm; jaxe's own build with story-mode traffic, people and police shared; GPL-3.0; downloaded from the jaxe release). On: in free roam its server browser opens by itself, or press F7 (controller: RB + d-pad up). Up/Down choose, Enter joins, R refreshes. F8 opens its console (it also toggles the car camera's auto-center). Story missions are off while it is on (console: story on). The mod menu (VISE) is not loaded while it is on (the two together crash at start).`nTools > Update Multiplayer gets its newest version. Turn on Mods (mods folder) on the Mods page. Off: not loaded."
    SpeckleFilter  = "Profile filters shade on RX 5000 and leaves the filter off on other cards. On also smooths dots under moving vehicles and can soften small details."
    DepthOfField   = "The game's depth of field (the background or foreground blurred around what is in focus, in aiming, cutscenes and the phone camera). Off by default: everything sharp. Changing it rebuilds a few shaders once (seconds)."
    HeatHaze       = "The shimmer over hot roads and engines (heat haze). On by default, as the game has it. Off takes the game's own no-haze path: the picture and the sky stay as they were, without the wobble. Changing it rebuilds a few shaders once (seconds). Ported from VODKA (skuza)."
    Window         = "Fullscreen uses Borderless.`nWindowed opens a framed window. Alt+Enter switches between windowed and full screen.`nIf a 240 Hz or faster monitor loses signal, try Borderless (No Signal fix). It makes the window one pixel shorter and the taskbar may stay visible."
    Controls       = "Auto: mouse and keyboard with 1:1 aim until a controller is used. Mouse and keyboard: always. Controller only: mouse and keyboard off. Steam Controller Support: reads the controller through Steam Input (Steam Controller, Steam Deck, any pad Steam knows; Steam must be running; Steam shows you as playing Spacewar). Falls back to the normal controller support if Steam Input is not there; not on the RX 6000 engine.`nF10 > Controls rebinds keys in the game."
    Overlay        = "Shows the F1 performance overlay from the start (frame rate, upscaler, frame generation, RT, Anti-Lag, memory). F1 toggles it in the game either way."
    OverlayCorner  = "Which corner of the screen the F1 performance overlay sits in."
    Compile        = "Controls how the game handles a missing pipeline during play. Both modes use the same shader cache.`nSmooth limits waits for repeated draws, so some objects may appear late. One-time effects still wait.`nComplete waits for the pipeline and may cause a brief stutter."
    Theme          = "Windows follows the system app colours in the launcher and keeps dark game overlays. Other themes set the launcher and F10/F1 colours.`nPurple: neon night with palm silhouettes. Red: black and red with a faint carbon weave. Midnight: slate navy and electric cyan with a micro-dot grid. Santos: graphite and emerald green with Los Santos skyline silhouettes at the sides. Gold: obsidian and luxury gold with a faint gold pattern. Synth: midnight plum and neon rose with retro grid lines. Slate: clean neutral studio grey with cool silver accents, no pattern. Red, Santos, Gold and Windows give the game's menus the dark look (JAXE_THEME red); the others keep the game's own colours. The launcher changes colour at once, without restarting."
    AutoHideHelp   = "Off (default): keeps the bottom help bar visible on settings tabs. On: hides the bottom help bar until your mouse hovers directly over a setting option."
    ShowUltraPill  = "Off (default): keeps Graphics > Console profile to Profile, Series X, and Series S. On: adds a purely visual ★ Ultra PC pill to Console profile (runs the game's native Series X mode under the hood)."
    Language       = "The language of the launcher's own text: tabs, titles, labels, help and buttons. It changes at once, without restarting. Texts that have no translation yet stay in English."
    UiScale        = "Scales the entire launcher UI (fonts, row heights, sidebar, cards, and buttons) for 1080p, 1440p, or 4K displays. Auto scales smoothly with window width."
    ModMenu        = "VISE mod menu and script extender (third-party, MIT; downloaded once). Insert opens it. Your own Luau mods go in bin\scripts (Tools > Open VISE Scripts Folder). Offline single player only.`nOff: not loaded at all."
    Kerosene       = "The Jaxe menu opens with F12 by default. Requires Mods. You can navigate with a controller after opening it. Upstream shortcuts can differ."
    KeroseneChannel = "Choose who supplies updates. Jaxe managed keeps the version bundled with Jaxe. Latest upstream checks for updates on Play every six hours when enabled. Use Tools to force an update or restore Jaxe managed."
    AddProne       = "Lie down, crawl and shoot while lying down (Prone Firing by StuartVoid, from Zyder's and worldsmithh's work, GPL-3.0). F3, or hold A and press the left stick. Works without VISE. Off by default. Install uses preinstalled\AddProne.zip from the complete Jaxe release. No online updates. Off while Multiplayer is on. Third-party."
    AddHustling    = "A street dealing career run from a phone app (Vice Hustling by sylvester, CC BY-NC 4.0). Needs Mod menu (VISE 0.5.0 or newer) and its Luau plugin. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (1 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddGarage      = "Four parking lots to buy for your cars, marinas for your boats and pictures in the delivery app (ViceGarage suite, MIT). NEEDS Mod menu (VISE) ON. WARNING: if the game saves without this mod, the cars and boats you keep in its lots and marinas are gone for good. Move them out before you turn it off, or turn on Multiplayer. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (4 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddEmotes      = "An emote wheel with over 150 dances and group emotes (VI Emotes by skicarver522, MIT). NEEDS Mod menu (VISE) ON. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (594 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddContractor  = "Hit contracts, disguises and stealth from a phone app (The Contractor by ZazaTsar, GPL-3.0, beta). NEEDS Mod menu (VISE) ON. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (4 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddProtagonist = "Play as a side character in place of either lead; F5 opens its menu (Protagonist Swap by Sweet-Victory, GPL-3.0). Works without VISE: Mods (mods folder), on by default, loads it. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (798 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddLeonida     = "A stock and crypto market on the phone (Leonida Exchange by Geovannisz, https://github.com/Geovannisz/leonida-exchange). Community License 1.0 from v1.3.4. Earlier versions use MIT. Its save repair helper is not installed. NEEDS Mod menu (VISE) ON. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (43 MB). Third-party: report problems to its author. Story mode only."
    AddPandaMart   = "Buy houses, vehicles, pets, guards and furniture from a phone shop (PandaMart by Leering). Version 8 needs Mod menu (VISE 0.9.8 or newer). Older releases use the mods folder. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (291 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddViceNet     = "Talk to people in the city and they answer (ViceNet by trevaun23, MIT). Needs an AI provider key or a local AI model, set up at http://localhost:8080 while the game runs. With an online provider, what you say and type is sent to that provider. NEEDS Mod menu (VISE) ON. Off while Multiplayer is on. On: Jaxe downloads the newest release from its author's GitHub page (14 MB). Third-party: report problems to its author. Story mode, game version 1.0.2.1."
    AddAutoUpdate  = "On: Play checks GitHub at most every 6 hours for newer releases of the optional community mods you have turned on, and installs them. Prone Firing stays on the bundled version. Off: they change only when you press Update."
    Ultrawide      = "Renders at an ultrawide size with the right field of view and HUD (VI-Ultrawide's patches, built into jaxe: nothing to download).`nAuto uses this monitor's aspect ratio and caps its height at the selected resolution (only if wider than 16:9). Off: 16:9 with black bars at the sides. Heavier than 16:9: pair with FSR or XeSS.`nCan break the pause map; turn Off if something looks wrong."
    D_texture_detail = "Texture sharpness. Lower settings save video memory."
    D_texture_streaming_quality = "How fast and how much the game streams textures in. Higher needs more video memory and disk speed."
    D_lod_scale = "How far away buildings and objects keep full detail. Lower is faster (0.5 = +2 to 3 fps)."
    D_grass_lod = "How far grass and plants are drawn. Lower is faster."
    D_small_cull_threshold = "Small far objects skipped sooner with higher numbers (faster, more pop-in). 0: all drawn."
    D_directional_shadow_quality = "Sun shadow detail. Big GPU cost at ultra."
    ShadowDistance = "Low reduces extended shadow distance. Auto uses the game setting."
    ShadowCascades = "Limit the number of sun shadow cascades. Auto keeps the original count."
    D_reflection_quality = "Ultra automatically uses High global illumination and full-resolution reflection filters for car paint. Glass and water have separate switches. May lower FPS. Game build 1.0.2.1 only."
    D_full_size_glass = "Requires Ultra reflections and High global illumination. Traces glass at full render size. Reflected shadows are missing and glass can look blocky. May lower FPS. Profile is off. Restart required. Game build 1.0.2.1 only."
    D_screen_lighting = "Profile and Off keep normal lighting. Low, Medium and High turn off ray tracing. Use an upscaler, SDR and no frame generation. Medium adds reflections and High adds scattering. Restart to apply."
    D_full_size_water = "Requires Ultra reflections and High global illumination. Traces water at full render size. May lower FPS. Profile is off. Restart required. Game build 1.0.2.1 only."
    D_global_illumination_quality = "Ultra reflections lock global illumination to High. Lower reflections to change the quality of bounced light. Low is faster but can flicker. Medium is the Low end default. Ultra GI is unavailable because it causes coloured speckles in reflections."
    D_volumetrics_quality = "Fog, clouds and light shafts. A big GPU cost at high and ultra."
    D_particle_quality = "Smoke, sparks and explosions."
    D_hair_gpu_memory_budget = "Hair detail and its video memory."
    WeatherFix = "Try this if the weather stops changing. Installs atomic dynamic weather and season cycle hooks (ported from VODKA / sov87/larp-weather-fix). On by default; turn Off to keep the unpatched weather cycle."
    RainFix = "Restores missing rain in free roam on build 1.0.2.1. Missions and cutscenes keep their own weather (ported from VODKA). On by default; also live in-game under F10 > Picture."
    DrawDistance = "Scales how far buildings, props and terrain stay visible (100% = default). Lower saves GPU time and memory."
    CrowdDensity = "How many pedestrians appear in the streets (100% = default). Lower eases CPU and GPU load in busy areas."
    TrafficDensity = "How many vehicles appear on the roads (100% = default). Lower eases CPU and GPU load while driving."
    FastSimulation = 'Experimental, single player only. Group CPU work, request less frequent updates for distant off-screen pedestrians, or combine both. Turn off if motion stutters. Restart to apply.'
    FixOwnOpti = "Repairs your own OptiScaler (XeSS) files in bin\ when needed. Keep On unless you manage OptiScaler manually."
    D_rt_directional_shadows = "Ray-traced sun shadows (Series X or PS5 Pro)."
    D_rt_dynamic_shadows = "Ray-traced shadows of moving objects (Series X or PS5 Pro). Off is faster."
    D_motion_blur = "The game's motion blur. Off by default on every PC (Profile = off); on brings it back."
    Vignette = "The darkened screen edges. Off by default on every PC; On brings the game's own back."
    D_upscaler_sharpening = "Applies to FSR and DLSS. XeSS and the game's own upscaler ignore this setting. Adjust in 10% steps from 0% (off) to 100%."
    RayTracing     = "The game's ray-traced lighting, reflections and shadows. Not a launcher choice: with it off the lighting turns black.`nOn: the game's own. Off: runs the Series S profile, the game's own mode without ray tracing (fastest, a little less detail).`nProfile: On with High end (Series X), Off with Low end (Series S)."
    DebugMode      = "For reporting a new problem (crash or not): the game writes everything it can into its log (what each part of the frame cost on the card, pipelines, memory, dropped draws, crash data, every thread's state at 2, 10 and 30 minutes). Slower and big logs: turn it on, play until the problem shows, close the game and send the logs (Tools > Save Logs). Turn it off for normal play."
    CrashReports   = "After a crash, the launcher can send a crash report to the developers of this jaxe build: the newest logs and settings (what you were doing, why it crashed, this PC's graphics card, processor and memory), with your user name, the PC's name and network addresses taken out.`nAsk prompts when the game crashes, or the next time you open the launcher if it was closed. Always sends without asking. Never only offers to save the logs to your desktop."
    CrashData      = "Record GPU commands and capture extra data for a driver crash. This can lower FPS and create large files. Next game resets to Off as soon as the game starts. On keeps recording each time. The first AMD launch may record commands alone.`nTools > Save Logs keeps GPU captures in the full desktop ZIP."
    HdrPaperWhite  = "With HDR on: how bright menus, the HUD and white paper-like surfaces are, in nits. Raise it if the picture looks dim next to Windows; lower it in a dark room."
    PauseFps = "Maximum frame rate while paused or in the map and settings. Off keeps the game limit."
    LoadingFps = "Maximum frame rate during preload or while waiting for the local player. Off keeps the game limit."
    BackgroundFps  = "Frame rate while another program has the focus (alt-tab, a browser on the other screen): the card and processor rest. The game keeps running, only slower. Off: full speed always."
    FsrFgPacing    = "Who paces FSR 2x frame generation. Auto: AMD driver on RX 9000, Jaxe on other cards. Jaxe: jaxe's own presenting (as before). AMD driver: AMD's frame generation swap chain makes the generated frame and paces it, with the driver's hardware frame pacing on RX 9000 and a recent Adrenalin. Try it if FSR 2x feels uneven."
    Anisotropy     = "Anisotropic filtering: keeps ground, roads and walls sharp when seen at a flat angle. Game: the game's own (2x-8x). 16x (all textures): also the textures the game filters only trilinearly, like a driver's forced 16x. Costs very little on any RX card."
    VSync          = "Every frame waits for the screen's refresh: no tearing on a screen without FreeSync / G-SYNC, at a little more input delay. Off on FreeSync screens."
    Hdr            = "HDR10 picture on an HDR monitor. Turn HDR on in Windows first (Settings > System > Display > Use HDR); without it the picture stays SDR.`nMenus and HUD sit at 200 nits (Advanced: JAXE_HDR_PAPER_WHITE=80..500). Frame generation works with it."
    FirstPerson    = "Start in first-person view (the camera at the character's eyes). V (camera: near, far, first person) or the F10 menu switches it in the game."
    Prompts        = "Set Controls and Button icons to Auto to switch between PlayStation, Xbox and keyboard icons as you play. Pick a specific style to keep it. Restart after changing settings."
    Intro          = "Choose Skip to bypass the intro videos. On a fresh profile, Jaxe uses bundled defaults to skip setup, the photosensitivity warning, privacy notices and terms. Choose Play for normal startup."
    Ultimate       = "On: the game gets the Ultimate edition's content (the Ultimate upgrade and its add-on pack; saves made with them need them). Off: the standard edition only."
    UploadMode = 'Uploads move game data to your graphics card. Auto can skip an extra copy when supported. Staged uses queued copies for the feed. Off disables direct uploads for comparison. Regular uploads still work. See Play > This PC > ReBAR for support details.'
    DirectObjects = 'Auto follows the Radeon profile. On requests direct writes for eligible buffers. Off uses copies.'
    DirectPieces = 'Experimental. Write streamed geometry directly into video memory when available. Can increase VRAM use.'
    UploadReserve = 'Keep this much local memory budget free when deciding whether to use GPU uploads. A best-effort check at allocation time. Off uses the existing limits.'
    MemoryManagement = 'Auto uses the active discrete GPU''s capacity and Windows memory budget to release idle resources and adjust texture detail under pressure. Off disables this profile. Applies on next launch.'
    StreamBudget   = "Auto follows memory management. An explicit size fixes the streaming pool. Game's own keeps the original pool size."
    Mods           = "On: every .dll and .asi mod in the mods folder (Tools > Open Mods Folder) loads when the game starts, so mods can be shared without a build of their own. Off: none load (to test whether a mod causes a problem).`nWith the story quicksave mod, F5 saves and F6 loads the active slot. Release both keys for 1 second after returning to gameplay. Binding VISE to either key disables both shortcuts."
    LensEffects = "Focused fades streaks away from the center and removes colored ghosts. Choose Soft for gentler glare or Custom to tune it. Native restores the original streaks, ghosts and bloom. Lens flare intensity stays independent. Changes apply the next time you start the game."
    StarburstStrength = "Controls the streaks around bright lights. Each glare pass uses this strength. 0% removes streaks, 100% keeps the original."
    GhostStrength = "Controls the faint reflections across the lens. 0% removes ghosts and 100% keeps the original."
    LensBloom = "Soft reduces light halos to 65% and softens bloom around bright areas. Native keeps both at their original strength."
    LensPrecision = "Tests more precise glare or bloom calculations. Try Glare for shimmering streaks or Bloom for flickering highlights. Default keeps the usual calculations."
    LensExposure = "Tests fixes for flashes when lighting changes. Stabilize transitions adds GPU synchronization and can cost performance. Upscaler auto exposure asks FSR or DLSS to meter the scene. Default follows the game."
    D_lens_flare_intensity = "Scales lens flares and light halos in 5% steps. 100% keeps the selected preset. At 0% the lamps and their beams stay lit. Adjust live in F10 > Picture on build 1.0.2.1."
    D_exposure     = "Profile keeps the exposure set in the game under F10 > Picture. Drag the slider in 0.25 EV steps (-1.00 to +1.00). Negative values darken the picture and positive values brighten it."
    SupportPack    = "Auto selects options for the detected CPU, graphics memory and system RAM. Custom lets you choose. Off disables this pack. Restart the game to apply changes."
    PackStorage    = "Keep late-read protection with a manual worker count matching Auto on small CPUs. Auto already has it."
    PackTextures   = "Use 16 MiB texture blocks on 6-8 GB dedicated cards already using compact pools. May increase allocation stalls."
    PackRam        = "Release idle texture read buffers sooner under pressure on PCs with up to 16 GB of RAM."
    PackApu        = "Use one Opus decoding worker on CPUs with up to four fast cores."
    PackDsp        = "Use one reverb worker on CPUs with up to four fast cores. Explicit audio switches take priority."
    LegacyGpu      = "Auto adds experimental GTX 10 and Vega 56/64 support. Experimental also tries memory and upload tuning, GTX 16 lighting and Polaris shader changes. On supported 4 GB NVIDIA cards it uses lower detail, 30 FPS, RT off and estimated indirect light. RTX can use installed DLSS. Off restores the previous behavior. Restart after changing."
    GraphicsDriver = "DX12 uses your installed driver. The bundled experimental RADV driver uses the newest standard engine automatically on AMD GPUs under Windows. The first launch prepares driver pipelines and can use more memory. Switch back to DX12 on the next launch. Check GPU Driver under GPU Profile in F1."
    GenericProfile = "Use the generic GPU profile on this PC. Switch it off to restore your previous selection. Hardware safety checks still apply."
    Extra          = "For testing: KEY=value pairs separated by ';' (only JAXE_ names), applied last over everything above. Leave empty unless told what to put here. Typing a JAXE_ name suggests switches; the Switches button lists them all."
    AmdNrEnabled      = "Loads AMD-NR (3zwr1/AMD-NR---OptiScaler Alpha0.3.5.8.32) alongside the game for XeSS frame generation from 2x up to 6x, Mochi / lmxxf / Daniel NeuralHub neural rendering, FSR 4 Fast, RTGI, GI and AMD Look.`nOffline single-player only. Disabled automatically during benchmarks. Requires downloading the AMD-NR Suite once."
    AmdNrProxy        = "Which proxy DLL name AMD-NR uses in bin\. winmm.dll is the safest default (avoids ReShade dxgi.dll and VISE xinput1_4.dll conflicts). Switch only if another mod already uses that slot."
    AmdNrMenuKey      = "Opens the AMD-NR / OptiScaler overlay in game. The default is Home. Pick a different key from the one you use for VISE."
    AmdNrSpoofing     = "DXGI & Streamline GPU spoofing inside AMD-NR.`nKeep Off (Recommended) so jaxe still detects your AMD Radeon card and keeps all AMD crash fixes and RDNA4 optimizations active."
    AmdNrFgMode       = "AMD-NR Multi-Frame Generation: XeFG 2x to 6x (using Intel XeFG + UnlockMFG) or FSR-FG 2x on any card.`nHigher multipliers (5x / 6x) need a solid base frame rate (~40+ real fps) to avoid smearing."
    AmdNrDynamicMfg   = "Dynamic Multi-Frame Generation (XeFG): automatically adjusts the generated frame multiplier to hit the target FPS without wasting GPU headroom."
    AmdNrMfgTargetFps = "Target display frame rate for Dynamic Multi-Frame Generation (e.g. 120, 144, 165 or 240 Hz)."
    AmdNrFgPacing     = "Frame pacing mode for XeFG Multi-Frame Generation. Low latency disables extra swapchain pacing; Smooth enables ExtraPacing + PaceOnSwapchain."
    FwOn              = "Frame warp: when a frame is shown, the 3D picture is turned by the mouse movement the game has not read yet, so camera turns reach the screen about one frame sooner (the F1 panel's FRAME WARP row shows that turn's delay). The HUD stays still. Clicks and movement are not sped up. Not used in the Benchmark."
    FwWithFg          = "Keeps frame warp on with frame generation (XeSS 2x to 6x, or FSR 2x). Generated frames are then made from warped pictures: compare with it Off."
    FwEdge            = "What fills the strip a fast turn uncovers at the screen edge (the game never drew it). Inpaint: fills it from a blur of the nearest picture (least noticeable). Stretch: repeats the edge pixels. Mirror: mirrors the picture into it. Fade: darkens it. Black: plain black, like Reflex 2."
    FwSmooth          = "Calms the shake of the warped picture: keeps part of the last frame's turn. Higher is steadier, lower follows quick flicks more closely."
    FwPad             = "Frame warp for the controller's right stick: how fast the camera turns at full stick (degrees per second) so the warp can show the turn a frame early. Match it to your in-game look speed; too high overshoots, Off warps only the mouse."
    FwOverscan        = "Zooms the picture in a little all the time so a turn's uncovered strip stays outside the screen. 2-4% hides most of it; higher crops more of the picture."
    FwStrength        = "How much of the pending turn is shown. 100%: all of it. Lower: calmer edges, less of the speed-up. Above 100%: draws a little ahead (can overshoot when you stop)."
    FwMaxDeg          = "The biggest turn one frame may be warped by. Larger flicks are capped so the picture never jumps far. Lower if fast flicks show big stretched edges."
    FwFov             = "The game's field of view frame warp assumes. If turns look like they overshoot, lower it; if they lag behind the mouse, raise it. 70 fits the on-foot camera; aiming zooms in (the warp then under-turns, never over-turns)."
    AmdNrOtterRR      = "OtterRR by TheAutomatic: the fastest ray reconstruction for AMD (RX 9000; RX 7000 experimental), an OptiScaler plugin. Downloaded once (30 MB) when turned on; turns AMD-NR on with it. In-game: Home (or the AMD-NR menu key picked on this page) > PLUGINS > OtterRR for its presets. It replaces DLSS ray reconstruction, which this game may not ask for: if its panel shows it idle, it has nothing to work on here. Free for non-commercial use (PolyForm Noncommercial)."
    AmdNrRayRegen     = "Note: this game never asks for DLSS ray reconstruction, which is what Ray Regeneration replaces, so it has no effect here (GPU spoofing does not change that). Ray Regeneration denoiser for ray-traced lighting and reflections.`nAuto lets AMD-NR choose, FSR-RR (4.1.2) uses AMD FidelityFX Denoiser 4.1.2, and WrongGPU-RR uses the WrongGPU bridge."
    AmdNrRrPreRdna4   = "Allows AMD FSR Ray Regeneration to run on RX 6000 (RDNA 2), RX 7000 (RDNA 3) and RDNA 3/3.5 APUs instead of RDNA 4 only."
    AmdNrRrPathTraced = "Enables AMD-NR's Path Traced denoiser profile and temporal filter for cleaner ray-traced reflections and shadows."
    AmdNrRrSkinSmooth = "Enables FSR-RR skin smoothing to reduce ray-tracing speckle and noise on character faces and skin."
    AmdNrRrStability  = "Controls temporal stability bias for Ray Regeneration (Stable reduces shimmer; Responsive reduces ghosting in fast motion)."
    AmdNrRuntime      = "Auto uses an available runtime. Mochi needs the Mochi package and a model. Jaxe checks for existing models and can build them from your nvngx_dlssnr.dll on Play. Use AMD-NR Launcher for lmxxf or Daniel NeuralHub.`nTo disable neural rendering, set both Neural rendering and Neural runtime to Off."
    AmdNrStyle        = "Curated neural rendering look preset: Standard, Natural, Cinematic, Balanced Cinema, or Full Look."
    AmdNrPlacement    = "Where Neural Rendering runs in the frame.`nBefore upscaling (Faster, recommended) processes at internal render resolution; After upscaling runs at full output resolution (heavier)."
    AmdNrPasses       = "Number of neural rendering passes per frame. 1 pass is fastest and recommended for 1440p/4K or 12-16 GB VRAM."
    AmdNrWorkingScale = "A lower working resolution reduces neural processing at the cost of fine detail. Auto uses 100% in Native Mochi."
    AmdNrFinalImage   = "Final Image Mode runs NR on the final swapchain output. Keep Off (Recommended) when using native FSR/XeSS upscaling to avoid black screens or double processing."
    AmdNrIntensity    = "Overall strength of the Neural Rendering effect. Auto uses the selected style's default."
    AmdNrTemporal     = "Temporal stability blend for Neural Rendering (0.65 default; higher = less flicker, lower = less motion trail)."
    AmdNrSkinProtect  = "4-stage Person & Face Protection: preserves natural faces and skin detail so neural passes do not make characters look waxy."
    AmdNrSkinIndep    = "Mochi Independent Skin Detail: keeps skin micro-detail separate from environment enhancement."
    AmdNrHaloGuard    = "Silhouette Halo Guard: reduces bright/dark edge halos around characters and vehicles against the sky (0.50-0.75 recommended if you see halos)."
    AmdNrInterleave   = "On reuses one frame in Native Mochi. Off processes every frame. Adaptive is available with AMD-NR."
    AmdNrChainedHist  = "Chained History keeps temporal continuity across multi-pass neural rendering."
    AmdNrFastMode     = "Enables fast runtime shader modes in lmxxf / Daniel NeuralHub for higher frame rates."
    AmdNrDynamicRes   = "Dynamically scales internal Neural Rendering resolution to help maintain frame rate in heavy scenes."
    AmdNrFsr4Fast     = "Modified INT8 FSR 4 Fast shader overrides (by cyboman) for RX 6000 (RDNA 2), RX 7000 (RDNA 3) and Radeon iGPUs. Exact matches AMD's reference output faster; Lossy is faster still with minor differences. RX 9000 (RDNA 4) stays on native FP8 stock FSR 4."
    AmdNrRtgi         = "AMD-NR screen-space / ray-traced Global Illumination post-pass (Off by default; costs GPU time)."
    AmdNrGi           = "AMD-NR Global Illumination enhancement pass (Off by default; costs GPU time)."
    AmdNrLook         = "AMD Look material detail, local lighting and tone enhancement pass (Off by default)."
    AmdNrNeuralLight  = "Enables neural lighting enhancement inside the active Neural Rendering runtime."
    AmdNrQuickNr      = "Use the DLSS 5 model on Radeon with FSR or XeSS. Native Mochi runs directly in Jaxe on RX 7000 and 9000. AMD-NR uses OptiScaler. Both cost GPU time. Play checks for a model."
    AmdNrQuickPreset  = "Quality: sharpest and steadiest picture (3 neural passes, full size, smooth frame pacing). Balanced: in between. Low latency: 1 pass at 67% size and the quickest frame pacing. Custom: the switch only turns neural rendering on; the advanced settings below decide the rest."
    DiscordPresence   = "Shows in Discord what you are doing: in the launcher, or playing the game (with the time played). Needs the Discord app open on this PC. Off: the launcher does not connect to Discord."
}

# ---- state ----
# Help texts: the English ones live in $i18n; this copy is the live one (Apply-Language refreshes it).
foreach ($hk in @($help.Keys)) { $i18n['English']["help.$hk"] = [string]$help[$hk] }
foreach ($hk in @($help.Keys)) { $help[$hk] = T "help.$hk" }
$script:logMods = (@'
CUSTOM LAUNCHER EDITION (VS. STOCK JAXE)
------------------------------------------------------------

1. Themes and colours
   - Seven themes on System > Theme: Purple (sunset gold-orange accent with bottom-right palm tree silhouettes), Red (crimson with subtle carbon weave), Midnight (slate navy & electric cyan with micro-dot grid), Santos (graphite & emerald green with side-framed Los Santos skyline silhouettes), Gold (obsidian & luxury gold with tiled watermark pattern), Synth (outrun plum & neon rose-magenta with retro grid lines), and Slate (clean neutral studio grey with cool silver accents).
   - Live instant switching repaints the entire window, sliders, cards, backgrounds, top accent bar, and Windows 11 title bar in a single locked frame with zero restart.
   - Red, Santos, and Gold sync the in-game F1/F10 overlays to dark mode (JAXE_THEME=red), and every theme exports JAXE_THEME_ACCENT / JAXE_THEME_BG (#RRGGBB).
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
   - Shared saves and in-game settings in %LOCALAPPDATA%\jaxe\data. Tools > Saves can import from another launcher or restore a backup.
   - Backups in %LOCALAPPDATA%\jaxe\backups include the three most recent launches and separate copies made before imports and restores.

7. Keyboard Shortcuts, ? Controls & Switches References
   - PLAY - F5 launch button; 1-6 (or NumPad 1-6) jump to tabs; Ctrl+Tab cycles tabs; F5 or Ctrl+Enter launches; Esc leaves text boxes or clears search.
   - ? Controls button on System opens a theme-matched v2026.12.09.2 keyboard, mouse, jaxe key, and launcher hotkey guide with a 1-click Open bindings.ini button.
   - The gear Switches button on System lists every JAXE_ switch the launcher knows with its stock default, its value for the next launch and what it does; Insert Switch adds it to Advanced switches. The Advanced switches box also suggests switch names for the first entry.

8. Dual-View Changelog & Tools Polish
   - Toggle between Launcher Mods and Official Release notes (local or fetched from the project repo with offline fallback).
   - Wider 176 x 42 Tools buttons so long labels never clip, plus full bottom scroll padding clear of the launch bar.

9. Redesigned launcher window
   - A new window built from scratch (WPF): its own title bar with settings search (Ctrl+F), a sidebar with the number of changed settings on each tab, and a launch bar with the PLAY button that shows what the next start uses.
   - Play: a banner that says whether the game folder is set, this PC's graphics card, memory and processor, the four profile cards, Detect / Tune / page file cards and four saved-setup slots.
   - Graphics, Detail and System: settings in sections, each with a one-line hint and a mark when it differs from the default; toggles, segmented pickers, lists and sliders. The help panel beside them shows the full help, the current and default value and Back to default.
   - Seven redrawn themes and the language apply live; dialogs and message boxes follow the theme; a working card shows while files download; Tools and Fixes are grouped cards; animations follow Windows' Animation effects setting.
'@ -replace '\{STAR\}', [string][char]0x2605 -replace '\{NTILDE\}', [string][char]0xF1 -replace '\{LANGS\}', (@($LangShow.Keys) -join ', ') -replace "`r?`n", "`r`n")
$script:logModsEn = $script:logMods
function Get-LogMods {
    $lt = TL 'log.mods' $script:logModsEn
    if ($lt -eq $script:logModsEn) { return $lt }
    return ($lt -replace "`r?`n", "`r`n")
}
$script:relText = $null
function Get-ReleaseNotes($Root, $MirrorRepo, $Version) {
    $ProgressPreference = 'SilentlyContinue'
    foreach ($fn in 'RELEASE.md', 'RELEASE_NOTES.md', 'release-notes.md', 'release-notes.txt', 'RELEASE.txt', 'CHANGELOG.md', 'changelog.txt') {
        $lp = Join-Path $Root $fn
        if (Test-Path -LiteralPath $lp -PathType Leaf) {
            try {
                $txt = (Get-Content -LiteralPath $lp -Raw -ErrorAction Stop).Trim()
                if ($txt) { return @{ Text = "OFFICIAL RELEASE NOTES ($fn)`r`n`r`n" + ($txt -replace "`r?`n", "`r`n"); Cache = $true } }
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
        return @{ Text = $head + "`r`n`r`n" + ($body -replace "`r?`n", "`r`n"); Cache = $true }
    } catch {
        return @{ Text = "Official release notes are not available right now (offline?).`r`n`r`nInstalled version: $(if ($Version) { $Version } else { 'unknown' })`r`nWhen you are online, click Official Release again, or use Tools > Check Updates.`r`n`r`n($($_.Exception.Message))"; Cache = $false }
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

**Launcher and F1 panel**
- On/Off switches all read Off, On in the same order
- F1 panel redraws twice a second with its text shapes reused (less frame time while it shows), asks for the card's memory once per refresh, and shows your RAM: sticks, type, speed and measured latency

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

**Launcher y panel F1**
- Los interruptores On/Off se leen todos Off, On, en el mismo orden
- El panel F1 se redibuja dos veces por segundo reutilizando sus formas de texto (menos tiempo de fotograma mientras se muestra), pide la memoria de la tarjeta una vez por actualización y muestra tu RAM: módulos, tipo, velocidad y latencia medida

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

**Launcher e painel F1**
- Os interruptores On/Off agora aparecem todos como Off, On, na mesma ordem
- O painel F1 é redesenhado duas vezes por segundo reaproveitando suas formas de texto (menos tempo de quadro enquanto aparece), pede a memória da placa uma vez por atualização e mostra a sua RAM: módulos, tipo, velocidade e latência medida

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

**Launcher et panneau F1**
- Les interrupteurs On/Off se lisent tous Off, On, dans le même ordre
- Le panneau F1 se redessine deux fois par seconde en réutilisant ses formes de texte (moins de temps de rendu pendant son affichage), demande la mémoire de la carte une fois par actualisation et affiche votre RAM : barrettes, type, vitesse et latence mesurée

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

**Лаунчер и панель F1**
- Все переключатели On/Off теперь идут в одном порядке: Off, On
- Панель F1 перерисовывается два раза в секунду с повторным использованием форм текста (меньше времени кадра, пока она показана), запрашивает память карты один раз за обновление и показывает вашу оперативную память: планки, тип, скорость и измеренную задержку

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

**Launcher und F1-Panel**
- Die On/Off-Schalter lesen sich alle Off, On, in derselben Reihenfolge
- Das F1-Panel zeichnet sich zweimal pro Sekunde neu und verwendet seine Textformen wieder (weniger Frame-Zeit, solange es angezeigt wird), fragt den Kartenspeicher einmal pro Aktualisierung ab und zeigt deinen RAM: Module, Typ, Takt und gemessene Latenz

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

**啟動器和 F1 面板**
- On/Off 開關現在統一依 Off、On 的順序顯示
- F1 面板每秒重繪兩次並重複使用其文字形狀（顯示時佔用較少幀時間），每次重新整理只查詢一次顯示記憶體，並顯示你的記憶體：條數、類型、速度和實測延遲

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

**런처와 F1 패널**
- On/Off 스위치가 모두 같은 순서인 Off, On으로 표시됩니다
- F1 패널이 초당 두 번 다시 그려지며 텍스트 모양을 재사용하고(표시되는 동안 프레임 시간 감소), 새로 고칠 때마다 한 번만 카드 메모리를 조회하며, RAM 정보(모듈 수, 종류, 속도, 측정된 지연 시간)를 표시합니다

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

**ランチャーとF1パネル**
- On/Off スイッチは、すべて同じ順序の Off、On で表示されます
- F1パネルは文字の形状を再利用しながら毎秒2回再描画され（表示中のフレーム時間が減少）、更新ごとに1回だけカードのメモリを取得し、RAMの情報（枚数、種類、速度、実測レイテンシ）を表示します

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

**启动器和 F1 面板**
- On/Off 开关现在统一按 Off、On 的顺序显示
- F1 面板每秒重绘两次并复用其文字形状（显示时占用更少帧时间），每次刷新只查询一次显存，并显示你的内存：条数、类型、速度和实测延迟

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

**Başlatıcı ve F1 paneli**
- On/Off anahtarlarının hepsi aynı sırayla Off, On okunuyor
- F1 paneli saniyede iki kez yeniden çiziliyor ve metin şekillerini yeniden kullanıyor (gösterildiği sürece daha az kare süresi), kartın belleğini yenileme başına bir kez soruyor ve RAM'ini gösteriyor: modüller, tür, hız ve ölçülen gecikme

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
function Get-ReleaseDisplay($raw) {
    $lang = ([string]$s.Language -replace '\s*\([^)]+\)$', '')
    $loc = $script:relLoc[$lang]
    if (-not $loc) { return $raw }
    $stack = ($loc -replace "`r?`n", "`r`n")
    # A live release newer than the stacked ones goes on top of them.
    if ("$raw" -match '^OFFICIAL RELEASE: ' -and "$raw" -notmatch 'jaxe v2026\.12\.09\.[12]\b') { return ($raw + "`r`n`r`n------------------------------------------------------------`r`n`r`n" + $stack) }
    return $stack
}
$script:uiSetting = $false
$script:uiNoAnim = -not [Windows.SystemParameters]::ClientAreaAnimation   # Windows' 'Animation effects' off
$script:uiDpCache = @{}
$script:uiCtlW = 380
$Star = ([string][char]0x2605) + ' '
foreach ($uiSeed in @(@('search.none', 'No settings match your search.'), @('search.title', 'Search results'))) {
    if (-not $i18n['English'].ContainsKey($uiSeed[0])) { $i18n['English'][$uiSeed[0]] = $uiSeed[1] }
}

function Sty([string]$name) { $script:uiApp.Resources[$name] }

# ---- themes ----
# Seven themes keep the names the game's F10 / F1 look follows (JAXE_THEME): the window's colours are new.
# Order: Bg, Side, Surface, Surface2, Surface3, Line, Line2, Text, Muted, Faint, Accent, Accent2 (the accent pressed),
# AccentFg (text on the accent). Flat colours only: no gradients or glows.
$script:uiThemes = [ordered]@{
    Windows  = @('#F5F6F8', '#EBEDF1', '#FFFFFF', '#F0F2F5', '#E6E9EE', '#CFD4DC', '#A8B1BF', '#191D25', '#404956', '#566174', '#005FB8', '#004A91', '#FFFFFF')
    Purple   = @('#121015', '#0F0D12', '#18151C', '#1F1B24', '#28232F', '#2A2531', '#3A3343', '#EEEAF2', '#A39BAD', '#6E6778', '#B69CF5', '#9479E0', '#16121D')
    Red      = @('#111112', '#0D0D0E', '#171719', '#1E1E21', '#27272B', '#29292D', '#38383E', '#EDEDEF', '#A0A0A8', '#6A6A72', '#E5484D', '#C93C41', '#FFFFFF')
    Midnight = @('#0E1117', '#0B0E13', '#141922', '#1A202B', '#222A37', '#232B38', '#313B4B', '#E8EDF4', '#97A3B4', '#5F6B7C', '#5B9DF5', '#4785DB', '#0B1220')
    Santos   = @('#0F1311', '#0C0F0E', '#151A18', '#1B211E', '#232B27', '#252D29', '#333D38', '#E9EFEC', '#9AA9A1', '#64716A', '#3DBE8B', '#2FA377', '#07140E')
    Gold     = @('#13120F', '#0F0E0C', '#1A1814', '#211E19', '#2A2620', '#2C2822', '#3C362D', '#F1EDE5', '#ADA593', '#747060', '#D9A84E', '#BD8F3A', '#1A1406')
    Synth    = @('#131018', '#100D14', '#19151F', '#201B27', '#292331', '#2B2534', '#3B3346', '#F2ECF6', '#A99DB5', '#72687D', '#E26BB0', '#C55897', '#FFFFFF')
    Slate    = @('#121314', '#0E0F10', '#18191B', '#1F2023', '#28292D', '#2A2B2F', '#393B40', '#ECEDEF', '#A0A3A9', '#6B6E74', '#C8CDD5', '#A9B0BA', '#121314')
}
function ConvertTo-UiColor([string]$hex, [int]$alpha = 255) {
    $c = [Windows.Media.ColorConverter]::ConvertFromString($hex)
    [Windows.Media.Color]::FromArgb([byte]$alpha, $c.R, $c.G, $c.B)
}
function New-UiGradient($stops, [double]$x0, [double]$y0, [double]$x1, [double]$y1) {
    $g = New-Object Windows.Media.LinearGradientBrush
    $g.StartPoint = New-Object Windows.Point($x0, $y0); $g.EndPoint = New-Object Windows.Point($x1, $y1)
    foreach ($st in $stops) { $g.GradientStops.Add((New-Object Windows.Media.GradientStop -ArgumentList $st[0], ([double]$st[1]))) }
    $g.Freeze(); $g
}
function New-UiBrush([string]$hex, [int]$alpha = 255) {
    $b = [Windows.Media.SolidColorBrush]::new((ConvertTo-UiColor $hex $alpha))
    $b.Freeze(); $b
}
function Test-WindowsLightTheme {
    try {
        $path = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
        return (Get-ItemPropertyValue -LiteralPath $path -Name AppsUseLightTheme -ErrorAction Stop) -ne 0
    } catch { return $true }
}
function Update-WindowsTheme {
    if ($script:CurTheme -eq 'Windows' -and (Test-WindowsLightTheme) -ne $script:uiLight) {
        Set-UiTheme 'Windows'
    }
}
function Set-UiFrameTheme {
    if (!$script:uiWin -or ![Windows.PresentationSource]::FromVisual($script:uiWin)) { return }
    $h = [Windows.Interop.WindowInteropHelper]::new($script:uiWin).Handle
    $v = [int](!$script:uiLight)
    [void][jaxeUi.Native]::DwmSetWindowAttribute($h, 20, [ref]$v, 4)
}
function Set-UiTheme([string]$name) {
    if (-not $script:uiThemes.Contains($name)) { $name = 'Red' }
    $script:uiLight = $name -eq 'Windows' -and (Test-WindowsLightTheme)
    $palette = if ($name -eq 'Windows' -and !$script:uiLight) { 'Red' } else { $name }
    $p = $script:uiThemes[$palette]; $r = $script:uiApp.Resources
    $roles = 'Bg', 'Side', 'Surface', 'Surface2', 'Surface3', 'Line', 'Line2', 'Text', 'Muted', 'Faint', 'Accent', 'Accent2', 'AccentFg'
    for ($i = 0; $i -lt $roles.Count; $i++) { $r[$roles[$i] + 'Brush'] = [Windows.Media.Brush](New-UiBrush $p[$i]) }
    $ga = ConvertTo-UiColor $p[10]; $gb = ConvertTo-UiColor $p[11]
    $r['AccentGradBrush'] = [Windows.Media.Brush](New-UiGradient @(@($gb, 0), @($ga, 1)) 0 0.5 1 0.5)
    $r['AccentGradVBrush'] = [Windows.Media.Brush](New-UiGradient @(@($ga, 0), @($gb, 1)) 0.5 0 0.5 1)
    $acc = ConvertTo-UiColor $p[10]
    $r['AccentColor'] = [Windows.Media.Color]$acc
    $r['AccentSoftBrush'] = [Windows.Media.Brush](New-UiBrush $p[10] 0x26)
    $r['AccentFaintBrush'] = [Windows.Media.Brush](New-UiBrush $p[10] 0x12)
    $r['RowHoverBrush'] = [Windows.Media.Brush](New-UiBrush $p[7] 0x08)
    # What is filled with the accent (accent buttons, toggles, the selected segment): the plain accent.
    $r['AccentFillBrush'] = $r['AccentBrush']
    $r['GoodBrush'] = [Windows.Media.Brush](New-UiBrush '#5CC08A'); $r['GoodSoftBrush'] = [Windows.Media.Brush](New-UiBrush '#5CC08A' 0x1F)
    $r['WarnBrush'] = [Windows.Media.Brush](New-UiBrush '#E3B341'); $r['WarnSoftBrush'] = [Windows.Media.Brush](New-UiBrush '#E3B341' 0x1F)
    $r['BadBrush'] = [Windows.Media.Brush](New-UiBrush '#E5646A'); $r['BadSoftBrush'] = [Windows.Media.Brush](New-UiBrush '#E5646A' 0x1F)
    if ($script:uiLight) {
        $r['GoodBrush'] = New-UiBrush '#146C39'
        $r['WarnBrush'] = New-UiBrush '#884800'
        $r['BadBrush'] = New-UiBrush '#B01B2E'
    }
    $script:CurTheme = $name
    Set-UiFrameTheme
}
Set-UiTheme $(if ($s.Theme -in $script:uiThemes.Keys) { [string]$s.Theme } else { 'Red' })

# ---- small builders ----
# A colour role (DynamicResource) on any element's property: Res $el 'Foreground' 'MutedBrush'.
function Res($el, [string]$prop, [string]$key) {
    $ck = $el.GetType().FullName + '|' + $prop
    $dp = $script:uiDpCache[$ck]
    if (-not $dp) {
        $fi = $el.GetType().GetField($prop + 'Property', [Reflection.BindingFlags]'Public,Static,FlattenHierarchy')
        $dp = $fi.GetValue($null); $script:uiDpCache[$ck] = $dp
    }
    $el.SetResourceReference($dp, $key)
}
function New-Tb([string]$text, [double]$size = 13.5, [string]$fg = 'TextBrush', [string]$weight = 'Normal', [switch]$Wrap) {
    $t = [Windows.Controls.TextBlock]::new()
    $t.Text = $text; $t.FontSize = $size; $t.FontWeight = [Windows.FontWeights]::$weight
    if ($Wrap) { $t.TextWrapping = 'Wrap' }
    if ($fg) { Res $t 'Foreground' $fg }
    $t
}
function New-Glyph([string]$code, [double]$size = 16, [string]$fg = 'TextBrush') {
    $t = New-Tb ([string][char][Convert]::ToInt32($code, 16)) $size $fg
    $t.FontFamily = Sty 'Icons'; $t.VerticalAlignment = 'Center'
    $t
}
function New-Stack([string]$orient = 'Vertical') { $p = [Windows.Controls.StackPanel]::new(); $p.Orientation = $orient; $p }
function Add-Kids($panel, $kids) { foreach ($k in @($kids)) { if ($null -ne $k) { [void]$panel.Children.Add($k) } }; $panel }
function New-Grid([string[]]$cols = @(), [string[]]$rows = @()) {
    $g = [Windows.Controls.Grid]::new()
    foreach ($c in $cols) { $cd = [Windows.Controls.ColumnDefinition]::new(); $cd.Width = ConvertTo-GridLength $c; $g.ColumnDefinitions.Add($cd) }
    foreach ($r in $rows) { $rd = [Windows.Controls.RowDefinition]::new(); $rd.Height = ConvertTo-GridLength $r; $g.RowDefinitions.Add($rd) }
    $g
}
function ConvertTo-GridLength([string]$v) {
    if ($v -eq 'Auto') { return [Windows.GridLength]::Auto }
    if ($v.EndsWith('*')) {
        $n = $v.TrimEnd('*')
        if (!$n) { $n = 1 }
        return [Windows.GridLength]::new([double]$n, [Windows.GridUnitType]::Star)
    }
    [Windows.GridLength]::new([double]$v)
}
function Set-Cell($el, [int]$col = 0, [int]$row = 0, [int]$colSpan = 1) {
    [Windows.Controls.Grid]::SetColumn($el, $col); [Windows.Controls.Grid]::SetRow($el, $row)
    if ($colSpan -gt 1) { [Windows.Controls.Grid]::SetColumnSpan($el, $colSpan) }
    $el
}
function New-Card([string]$pad = '24,22') { $b = New-Object Windows.Controls.Border; $b.Style = Sty 'Card'; $b.Padding = $pad; $b }
# A button with an optional glyph; its text block is kept on the button as .Label (for Reg-T).
function New-Btn([string]$text, [string]$style = 'Btn', [string]$glyph = '') {
    $b = New-Object Windows.Controls.Button
    $b.Style = Sty $style
    $sp = New-Stack 'Horizontal'
    if ($glyph) { $gl = New-Glyph $glyph 13 ''; $gl.Margin = '0,0,9,0'; [void]$sp.Children.Add($gl) }
    $tb = New-Object Windows.Controls.TextBlock; $tb.Text = $text; $tb.VerticalAlignment = 'Center'
    [void]$sp.Children.Add($tb)
    $b.Content = $sp
    $b | Add-Member -NotePropertyName Label -NotePropertyValue $tb
    $b
}
function New-Chip([string]$text, [string]$bg = 'Surface2Brush', [string]$fg = 'MutedBrush', [string]$glyph = '') {
    $b = New-Object Windows.Controls.Border
    $b.CornerRadius = 5; $b.Padding = '9,3'; $b.Margin = '0,0,8,8'
    Res $b 'Background' $bg
    $sp = New-Stack 'Horizontal'
    if ($glyph) { $g = New-Glyph $glyph 11 $fg; $g.Margin = '0,0,6,0'; [void]$sp.Children.Add($g) }
    $t = New-Tb $text 12 $fg 'SemiBold'
    [void]$sp.Children.Add($t)
    $b.Child = $sp
    $b | Add-Member -NotePropertyName Label -NotePropertyValue $t
    $b
}
function New-Keycap([string]$text) {
    $b = New-Object Windows.Controls.Border; $b.Style = Sty 'Keycap'
    $t = New-Tb $text 11.5 'TextBrush' 'SemiBold'; $t.FontFamily = Sty 'Mono'
    $b.Child = $t; $b
}
function New-Eyebrow([string]$text) {
    $t = New-Tb $text.ToUpper() 11.5 'FaintBrush' 'Bold'
    $t.Margin = '4,0,0,10'; $t
}

# Every element whose text follows the language: Apply-Language reads each again through T. $en (when given) is the
# English text, filed under $key unless English already has it; $prefix stays in front; $prop is the text's property.
$script:trList = New-Object Collections.ArrayList
function Reg-T($ctl, $key, $en = $null, $prefix = '', $prop = 'Text', [scriptblock]$Fx = $null) {
    if ($null -ne $en -and -not $script:i18n['English'].ContainsKey($key)) { $script:i18n['English'][$key] = [string]$en }
    $v = $prefix + (T $key); if ($Fx) { $v = & $Fx $v }
    $ctl.$prop = $v
    [void]$script:trList.Add([pscustomobject]@{ C = $ctl; K = $key; Pre = [string]$prefix; Prop = [string]$prop; Fx = $Fx })
}

# A folder from the Explorer-style picker ($null when cancelled).
function Select-Folder([string]$title, [string]$start = '') {
    $h = [IntPtr]::Zero
    try { $ow = Get-UiOwner; if ($ow) { $h = (New-Object Windows.Interop.WindowInteropHelper $ow).Handle } } catch { }
    try { return [jaxeUi.FolderPicker]::Pick($h, $title, $start) }
    catch {
        $fd = New-Object Windows.Forms.FolderBrowserDialog -Property @{ Description = $title; ShowNewFolderButton = $true }
        if ($fd.ShowDialog() -eq 'OK') { return $fd.SelectedPath }
        return $null
    }
}
function Show-FileDialog($dlgF) {
    $ow = Get-UiOwner
    $r = if ($ow) { $dlgF.ShowDialog($ow) } else { $dlgF.ShowDialog() }
    [bool]$r
}
# The window a dialog belongs to: the one in front, else the main window while it shows.
function Get-UiOwner {
    try {
        foreach ($w in [Windows.Application]::Current.Windows) { if ($w.IsActive -and $w.IsVisible) { return $w } }
        if ($script:uiWin -and $script:uiWin.IsVisible) { return $script:uiWin }
    } catch { }
    $null
}


# ---- dialogs: one frame for all of them (title bar, body, button row), themed like the window ----
function New-UiDialog([string]$title, [double]$width, [double]$height = 0, [switch]$Resizable) {
    $w = New-Object Windows.Window
    $w.Title = $title; $w.Width = $width
    if ($height -gt 0) { $w.Height = $height } else { $w.SizeToContent = 'Height' }
    $w.ResizeMode = $(if ($Resizable) { 'CanResize' } else { 'NoResize' })
    $w.ShowInTaskbar = $false
    $w.UseLayoutRounding = $true
    $w.FontFamily = New-Object Windows.Media.FontFamily 'Segoe UI Variable Text, Segoe UI'
    $w.FontSize = 13.5
    [Windows.Media.TextOptions]::SetTextFormattingMode($w, 'Ideal')
    Res $w 'Background' 'BgBrush'; Res $w 'Foreground' 'TextBrush'
    if ($script:uiIcon) { $w.Icon = $script:uiIcon }
    $ch = New-Object Windows.Shell.WindowChrome
    $ch.CaptionHeight = 54; $ch.GlassFrameThickness = New-Object Windows.Thickness 0; $ch.UseAeroCaptionButtons = $false
    $ch.ResizeBorderThickness = New-Object Windows.Thickness $(if ($Resizable) { 6 } else { 0 })
    [Windows.Shell.WindowChrome]::SetWindowChrome($w, $ch)
    $ow = Get-UiOwner
    # (An owner whose window Windows no longer knows is left out: the dialog then opens in the middle of the screen.)
    $w.WindowStartupLocation = 'CenterScreen'
    if ($ow) { try { $w.Owner = $ow; $w.WindowStartupLocation = 'CenterOwner' } catch { } }
    $frame = New-Object Windows.Controls.Border
    $frame.BorderThickness = 1; Res $frame 'BorderBrush' 'Line2Brush'; Res $frame 'Background' 'BgBrush'
    $g = New-Grid @('*') @('54', '*', 'Auto')
    $head = New-Grid @('*', 'Auto')
    $tt = New-Tb $title 15 'TextBrush' 'SemiBold'; $tt.FontFamily = Sty 'Display'; $tt.VerticalAlignment = 'Center'; $tt.Margin = '24,0,0,0'
    $tt.TextTrimming = 'CharacterEllipsis'
    $x = New-Object Windows.Controls.Button; $x.Style = Sty 'WinClose'; $x.Content = [string][char]0xE8BB; $x.VerticalAlignment = 'Top'
    [Windows.Shell.WindowChrome]::SetIsHitTestVisibleInChrome($x, $true)
    $x.Add_Click({ [Windows.Window]::GetWindow($this).Close() })
    [void]$head.Children.Add($tt); [void]$head.Children.Add((Set-Cell $x 1))
    [void]$g.Children.Add($head)
    $body = New-Object Windows.Controls.Grid; $body.Margin = '24,4,24,0'
    [void]$g.Children.Add((Set-Cell $body 0 1))
    $foot = New-Stack 'Horizontal'; $foot.HorizontalAlignment = 'Right'; $foot.Margin = '24,20,24,22'
    [void]$g.Children.Add((Set-Cell $foot 0 2))
    $frame.Child = $g
    if ($script:uiScaleNow -and $script:uiScaleNow -ne 1.0) { $frame.LayoutTransform = New-Object Windows.Media.ScaleTransform -ArgumentList $script:uiScaleNow, $script:uiScaleNow }
    $w.Content = $frame
    $w.Add_PreviewKeyDown({ param($snd, $ev) if ($ev.Key -eq 'Escape' -and -not $ev.Handled) { $ev.Handled = $true; $snd.Close() } })
    [pscustomobject]@{ Win = $w; Body = $body; Foot = $foot }
}
function Add-DialogButton($dlg, [string]$text, [string]$style = 'Btn', [scriptblock]$onClick = $null, [string]$glyph = '') {
    $b = New-Btn $text $style $glyph
    $b.MinWidth = 104; $b.Margin = '10,0,0,0'
    if ($onClick) { $b.Add_Click($onClick) }
    [void]$dlg.Foot.Children.Add($b)
    $b
}

# Message boxes: the logic's own Show-Msg calls, in the window's look. Returns the same answers as Windows'
# MessageBox ('OK', 'Yes', 'No', 'Cancel'). Before the window exists it is Windows' own box.
function Show-Msg($text, $buttons = 'OK', $icon = 'Information', $buttonText = $null, $option = $null, [switch]$DefaultNo) {
    if ($script:closing) { return 'Cancel' }
    $fallbackDefault = if ($DefaultNo) { 'Button2' } else { 'Button1' }
    $fallbackText = [string]$text
    if ($buttonText) { $fallbackText += "`n`nYes = $($buttonText.Yes)    No = $($buttonText.No)" }
    if (-not $script:uiReadyForMsg) { return [Windows.Forms.MessageBox]::Show($fallbackText, 'jaxe', $buttons, $icon, $fallbackDefault) }
    $set = @{ 'OK' = @('OK'); 'OKCancel' = @('OK', 'Cancel'); 'YesNo' = @('Yes', 'No'); 'YesNoCancel' = @('Yes', 'No', 'Cancel'); 'RetryCancel' = @('Retry', 'Cancel'); 'AbortRetryIgnore' = @('Abort', 'Retry', 'Ignore') }["$buttons"]
    if ($DefaultNo -and $buttons -eq 'YesNo') { $set = @('No', 'Yes') }
    if (-not $set) { $set = @('OK') }
    $look = @{ Information = @('E946', 'AccentBrush', 'AccentSoftBrush'); Question = @('E9CE', 'AccentBrush', 'AccentSoftBrush'); Warning = @('E7BA', 'WarnBrush', 'WarnSoftBrush'); Error = @('EA39', 'BadBrush', 'BadSoftBrush') }["$icon"]
    if (-not $look) { $look = @('E946', 'AccentBrush', 'AccentSoftBrush') }
    $dlg = New-UiDialog 'jaxe' 540
    $dlg.Win.MaxHeight = [Windows.SystemParameters]::WorkArea.Height * 0.9
    $row = New-Grid @('Auto', '*')
    $badge = New-Object Windows.Controls.Border; $badge.Width = 44; $badge.Height = 44; $badge.CornerRadius = 8; $badge.VerticalAlignment = 'Top'
    Res $badge 'Background' $look[2]; $badge.Child = (New-Glyph $look[0] 19 $look[1]); $badge.Child.HorizontalAlignment = 'Center'
    $msg = New-Tb ([string]$text) 14 'TextBrush' -Wrap; $msg.LineHeight = 21
    $sv = New-Object Windows.Controls.ScrollViewer; $sv.VerticalScrollBarVisibility = 'Auto'; $sv.MaxHeight = [Windows.SystemParameters]::WorkArea.Height * 0.6
    $sv.Margin = '18,2,0,0'
    if ($option) {
        $cb = New-Object Windows.Controls.CheckBox
        $cb.Style = Sty 'Check'; $cb.IsChecked = $false; $cb.Margin = '0,18,0,0'
        $hint = New-Tb $option.Hint 12.5 'MutedBrush' -Wrap
        $hint.Margin = '0,4,0,0'
        $cb.Content = Add-Kids (New-Stack) @((New-Tb $option.Label 13 'TextBrush' 'SemiBold' -Wrap), $hint)
        $sv.Content = Add-Kids (New-Stack) @($msg, $cb)
    } else { $sv.Content = $msg }
    [void]$row.Children.Add($badge); [void]$row.Children.Add((Set-Cell $sv 1))
    [void]$dlg.Body.Children.Add($row)
    $first = $true
    foreach ($bn in $set) {
        $caption = if ($buttonText -and $buttonText[$bn]) { $buttonText[$bn] } else { TL ('ui.btn.' + $bn) $bn }
        $b = Add-DialogButton $dlg $caption $(if ($first) { 'BtnAccent' } else { 'Btn' }) { $w = [Windows.Window]::GetWindow($this); $w.Tag = [string]$this.Tag; $w.Close() }
        $b.Tag = $bn
        if ($first) { $b.IsDefault = $true; $fb = $b }
        $first = $false
    }
    $dlg.Win.Tag = $null
    $dlg.Win.Add_ContentRendered({ try { [void]$this.Activate() } catch { } })
    [void]$fb.Focus()
    $cur = [Windows.Input.Mouse]::OverrideCursor; [Windows.Input.Mouse]::OverrideCursor = $null
    # Windows can refuse a window handle on the way in or out ('Invalid window handle', error 1400, seen after the
    # launcher had been busy): an answer already given stands; a dialog that never showed becomes Windows' own box.
    try { [void]$dlg.Win.ShowDialog() }
    catch [ComponentModel.Win32Exception] {
        if (-not $dlg.Win.Tag) {
            try { $dlg.Win.Close() } catch { }
            return [Windows.Forms.MessageBox]::Show($fallbackText, 'jaxe', $buttons, $icon, $fallbackDefault)
        }
    }
    finally { [Windows.Input.Mouse]::OverrideCursor = $cur }
    $res = [string]$dlg.Win.Tag
    if ($option) { $option.Checked = $res -in 'Yes','No' -and [bool]$cb.IsChecked }
    if (-not $res) { $res = if ($set -contains 'Cancel') { 'Cancel' } elseif ($set -contains 'No') { 'No' } else { 'OK' } }
    [Windows.Forms.DialogResult]$res
}

# ---- ? Controls: the keyboard and mouse layout and the hotkeys ----
function New-GuideCard([string]$title, $pairs, [int]$keyWidth = 170) {
    $card = New-Card '20,18'; $card.Margin = '0,0,0,14'
    $sp = New-Stack
    $h = New-Tb (TL ('g.' + $title) $title) 13 'AccentBrush' 'Bold'; $h.Margin = '0,0,0,12'
    [void]$sp.Children.Add($h)
    foreach ($pr in $pairs) {
        $r = New-Grid @($keyWidth, '*'); $r.Margin = '0,0,0,9'
        $kc = New-Keycap (TL ('g.' + $pr[0]) ([string]$pr[0])); $kc.HorizontalAlignment = 'Left'; $kc.VerticalAlignment = 'Top'
        $kc.Child.TextWrapping = 'Wrap'; $kc.MaxWidth = $keyWidth - 10
        $a = New-Tb (TL ('g.' + $pr[1]) ([string]$pr[1])) 13 'MutedBrush' -Wrap; $a.Margin = '12,2,0,0'
        [void]$r.Children.Add($kc); [void]$r.Children.Add((Set-Cell $a 1))
        [void]$sp.Children.Add($r)
    }
    $card.Child = $sp
    $card
}
function New-RebarButton {
    $button = New-Object Windows.Controls.Button
    $button.Style = Sty 'Btn'
    $button.Padding = '12,8'; $button.Margin = '0,5,0,6'
    $button.HorizontalContentAlignment = 'Stretch'
    $row = New-Grid @('Auto','*','Auto')
    $icon = New-Glyph 'E946' 17 'AccentBrush'
    $icon.Margin = '0,0,11,0'
    $text = New-Stack
    $label = New-Tb 'ReBAR: Checking...' 14 'TextBrush' 'SemiBold' -Wrap
    $uploads = New-Tb 'Checking direct GPU uploads' 12 'MutedBrush' -Wrap
    $uploads.Margin = '0,2,0,0'
    $notice = New-Tb '' 12 'WarnBrush' -Wrap
    $notice.Visibility = 'Collapsed'
    [void](Add-Kids $text @($label, $uploads, $notice))
    $more = New-Stack 'Horizontal'; $more.VerticalAlignment = 'Center'; $more.Margin = '8,0,0,0'
    $arrow = New-Glyph 'E76C' 10 'TextBrush'; $arrow.Margin = '6,0,0,0'
    [void](Add-Kids $more @((New-Tb (TL 'rebar.details' 'Details') 12 'TextBrush' 'SemiBold'), $arrow))
    [void](Add-Kids $row @($icon, (Set-Cell $text 1), (Set-Cell $more 2)))
    $button.Content = $row
    $button | Add-Member -NotePropertyMembers @{ Label=$label; Uploads=$uploads; Icon=$icon; Notice=$notice }
    $button.IsEnabled = $false
    $button.Add_Click({
        $dlg = New-RebarDialog $this.Tag
        [void]$dlg.Win.ShowDialog()
    })
    $button
}

function Set-RebarStatus($result, $system = (Get-RebarSystem), [string]$Failure = 'The GPU check did not return a result.') {
    # Refresh the profile card even when Classic keeps its original display and detail choices.
    if ($result -and $script:ready -and !$script:Rx6700Test -and (Update-ProfileAdapter $script:updatedHardware $result)) {
        Update-ProfCardTexts
        Update-NeuralChoices
        Show-Tier -FromEdit
    }
    $script:barSnapshot = @{ Result=$result; System=$system; Failure=$Failure }
    Update-RebarDisplay
}

function Update-RebarDisplay {
    $result = $script:barSnapshot.Result
    # A missing engine, timeout or failed driver query cannot establish that ReBAR is off.
    if (!$result) {
        $tip = $script:barSnapshot.Failure
        if ($hw.Gpu) { $tip += [Environment]::NewLine + "Launcher GPU: $($hw.Gpu) (DirectX selection unverified)" }
        $result = [pscustomobject]@{
            Label='ReBAR: Check failed'; Tip=$tip; Color='TextBrush'
            State='unknown'; Gpu=$hw.Gpu; Upload='unknown'
        }
    }
    $result = Get-RebarDetails $result $script:barSnapshot.System
    $button = $script:barChip
    $button.Tag = $result
    $button.Label.Text = $result.Label
    $button.Uploads.Text = $result.UploadText
    $button.Notice.Text = $result.Notice
    $button.Notice.Visibility = if ($result.Notice) { 'Visible' } else { 'Collapsed' }
    Res $button.Uploads 'Foreground' $result.UploadColor
    $tone = switch ($result.Color) {
        'GoodBrush' { @('GoodBrush','GoodSoftBrush','E73E') }
        'WarnBrush' { @('WarnBrush','WarnSoftBrush','E7BA') }
        default     { @('AccentBrush','AccentSoftBrush','E946') }
    }
    $button.Icon.Text = [char][Convert]::ToInt32($tone[2],16)
    Res $button.Icon 'Foreground' $tone[0]
    Res $button.Label 'Foreground' $result.Color
    Res $button 'BorderBrush' $tone[0]
    Res $button 'Background' $tone[1]
    $button.ToolTip = $result.Tip
    $alert = if ($result.Notice) { " $($result.Notice)." } else { '' }
    [Windows.Automation.AutomationProperties]::SetName($button, "$($result.Label). $($button.Uploads.Text).$alert Open Resizable BAR details.")
    $button.IsEnabled = $true
}

function New-RebarDialog($result) {
    $width = [Math]::Min(580 * [Math]::Max(1.0, [double]$script:uiScaleNow), [Windows.SystemParameters]::WorkArea.Width)
    $dlg = New-UiDialog 'Resizable BAR and GPU uploads' $width
    $dlg.Win.MaxHeight = [Windows.SystemParameters]::WorkArea.Height * 0.9
    $stack = New-Stack
    $status = New-Tb $result.Label 19 $result.Color 'SemiBold' -Wrap
    # Keep verification offline. Only explicit clicks open vendor pages.
    $guide, $url, $verify, $drivers = switch -Regex ([string]$result.Gpu) {
        'AMD|Radeon' {
            'AMD guide'; 'https://www.amd.com/en/resources/support-articles/faqs/DH3-020.html'
            'In AMD Software, look for Smart Access Memory (SAM) under Performance > Tuning.'
            'https://www.amd.com/en/support/download/drivers.html'
            break
        }
        'NVIDIA|GeForce' {
            'NVIDIA guide'; 'https://www.nvidia.com/en-us/geforce/news/geforce-rtx-30-series-resizable-bar-support/'
            'In NVIDIA Control Panel, open System Information and look for Resizable BAR.'
            'https://www.nvidia.com/en-us/drivers/'
            break
        }
        'Intel' {
            'Intel guide'; 'https://www.intel.com/content/www/us/en/support/articles/000090831/graphics.html'
            'Use Intel Driver & Support Assistant to check whether Resizable BAR is enabled.'
            'https://www.intel.com/content/www/us/en/support/detect.html'
            break
        }
        default {
            'Microsoft docs'; 'https://microsoft.github.io/DirectX-Specs/d3d/D3D12GPUUploadHeaps.html'
            'Check your graphics card software for Resizable BAR support.'
        }
    }
    $meaning = switch ($result.State) {
        'full'    { 'Your processor can reach most or all of the graphics card''s memory at once. ReBAR looks good. No BIOS or CSM changes are needed.' }
        'partial' { "The CPU can access part of your graphics memory at once. $verify" }
        'limited' { "The CPU can access only a small portion of your graphics memory at once. $verify" }
        'shared'  { 'The CPU and GPU share memory. The usual ReBAR comparison for a dedicated graphics card does not apply.' }
        'nonlocal' { 'Jaxe selected a software, virtual or remote adapter. Check the graphics card on the local PC.' }
        'likely'  { "DirectX supports direct uploads to this dedicated GPU. That suggests ReBAR is active. $verify" }
        'unknown' { "Jaxe could not measure ReBAR. It may still be enabled. $verify" }
    }
    $description = New-Tb $meaning 14 'TextBrush' -Wrap
    $description.Margin = '0,5,0,0'
    [void](Add-Kids $stack @($status,$description))
    if ($result.State -in 'unknown','likely') {
        $retry = New-Btn (TL 'ui.btn.Retry' 'Retry') 'Btn' 'E72C'
        $retry.Name = 'RetryGpuProbe'
        $retry.Margin = '0,10,0,0'
        $retry.HorizontalAlignment = 'Left'
        $retry.Add_Click({
            [Windows.Window]::GetWindow($this).Close()
            try { Start-RebarProbe } catch { Write-Verbose $_; Set-RebarStatus $null }
        })
        [void]$stack.Children.Add($retry)
    }
    if ($result.Firmware) {
        $firmware = New-Tb $result.Firmware 13 'MutedBrush' -Wrap
        $firmware.Margin = '0,6,0,0'
        [void]$stack.Children.Add($firmware)
    }
    $uploads = New-Tb $result.UploadText 16 $(if ($result.UploadColor -eq 'WarnBrush') { 'WarnBrush' } else { 'TextBrush' }) 'SemiBold' -Wrap
    $uploads.Margin = '0,16,0,5'
    $action = New-Tb $result.Action 14 'TextBrush' -Wrap
    $about = New-Tb 'What does this mean for my game?' 14 'TextBrush' 'SemiBold' -Wrap
    $about.Margin = '0,16,0,5'
    $rebar = New-Tb 'Resizable BAR (Smart Access Memory on AMD) lets your CPU access more VRAM at once. Vulkan and Windows can report slightly different sizes.' 13 'MutedBrush' -Wrap
    $explain = New-Tb 'Direct uploads can skip a copy when moving data to the GPU. Regular uploads still work. This check alone cannot explain an FPS drop.' 13 'MutedBrush' -Wrap
    $explain.Margin = '0,6,0,0'
    $readings = New-Card '14,12'
    $readings.Margin = '0,16,0,0'
    $values = New-Tb $result.Tip 13 'TextBrush' -Wrap
    $values.LineHeight = 20
    $copy = New-Btn 'Copy' 'Btn' 'E8C8'
    $copy.VerticalAlignment = 'Top'; $copy.Margin = '8,0,0,0'
    $copy.ToolTip = 'Copy just these diagnostics and the ReBAR status'
    $copy.Tag = $result.Label + [Environment]::NewLine + $result.Tip
    $copy.Add_Click({
        try { [Windows.Clipboard]::SetText($this.Tag); $this.Label.Text = 'Copied' }
        catch { Show-Msg 'Could not copy the diagnostics.' 'OK' 'Warning' | Out-Null }
    })
    $readings.Child = Add-Kids (New-Grid @('*','Auto')) @($values,(Set-Cell $copy 1))
    [void]$stack.Children.Add($readings)
    $openGuide = {
        try { Start-Process -FilePath $this.Tag -ErrorAction Stop }
        catch { Show-Msg "Could not open the guide. $($this.Tag)" 'OK' 'Warning' | Out-Null }
    }
    if ($drivers) {
        $driverRow = New-Grid @('*','Auto')
        $driverRow.Margin = '0,10,0,0'
        $check = if ($result.OldDriver) {
            New-Tb 'This driver is over 180 days old. Check for a newer version for your GPU.' 13 'WarnBrush' -Wrap
        } else {
            New-Tb 'Jaxe checks the driver date offline. Compare your version with the latest release from the manufacturer.' 13 'MutedBrush' -Wrap
        }
        $link = New-Btn 'Driver downloads' 'Btn' 'E8A7'
        $link.Margin = '10,0,0,0'; $link.VerticalAlignment = 'Center'
        $link.Tag = $drivers; $link.ToolTip = $drivers; $link.Add_Click($openGuide)
        [void]$stack.Children.Add((Add-Kids $driverRow @($check,(Set-Cell $link 1))))
    }
    [void](Add-Kids $stack @($uploads,$action,$about,$rebar,$explain))
    $scroll = New-Object Windows.Controls.ScrollViewer
    $scroll.VerticalScrollBarVisibility = 'Auto'; $scroll.Content = $stack
    [void]$dlg.Body.Children.Add($scroll)
    $link = Add-DialogButton $dlg $guide 'Btn' $openGuide 'E8A7'
    $link.Tag = $url; $link.ToolTip = $url
    $requirements = Add-DialogButton $dlg 'Windows requirements' 'Btn' $openGuide 'E8A7'
    $requirements.Tag = 'https://devblogs.microsoft.com/directx/agility-sdk-1-613-0/'
    $requirements.ToolTip = $requirements.Tag
    [void](Add-DialogButton $dlg (TL 'ui.close' 'Close') 'BtnAccent' { [Windows.Window]::GetWindow($this).Close() })
    $dlg
}

function Show-ControlsGuide {
    $dlg = New-UiDialog (TL 'ctl.title' 'Controls - keyboard, mouse and hotkeys') 980 760 -Resizable
    $dlg.Win.MinWidth = 760; $dlg.Win.MinHeight = 560
    $foot = @(
        @('W A S D / Mouse', 'Move / Look'), @('Left / Right Mouse', 'Shoot / Aim'), @('Shift', 'Sprint'), @('Space', 'Jump / Climb'),
        @('Ctrl', 'Crouch / Stealth'), @('R (or X)', 'Reload / Melee'), @('Q', 'Cover'), @('E', 'Interact / Talk'), @('F', 'Enter vehicle'),
        @('Tab (hold)', 'Weapon wheel'), @('C / Middle Mouse', 'Look behind'), @('Caps Lock / Mouse 4', 'Focus / Special (LS + RS)'),
        @('V', 'Camera: Near -> Far -> First Person -> Near'))
    $veh = @(
        @('W / S / A D', 'Gas / Brake-Reverse / Steer'), @('Space', 'Handbrake'), @('F', 'Leave vehicle'), @('H', 'Horn'),
        @('Z', 'Radio (Left Arrow or 3 too)'), @('Left / Right Mouse', 'Vehicle weapons (bumpers)'), @('Shift / Ctrl', 'Lean forward / back'),
        @('Backspace', 'B button (vehicle action)'), @('Aircraft', 'W / S throttle, A / D yaw, Num8 / Num5 nose, Num4 / Num6 roll, G gear'))
    $triggers = @(
        @('W / S', 'Hold W to start the engine. At the rev gauge, W raises the revs and S lowers them. Release both to hold.'),
        @('O', 'Hold the letter O for half throttle while driving or 50% RT on foot.'),
        @('O + 9 / 0', 'Keep holding O. Press 9 for less or 0 for more.'),
        @('U + 7 / 8', 'Hold U for 50% LT. Press 7 for less or 8 for more.'),
        @('G', 'Full RT to hook the cable when the drill is detected.'),
        @('F10', 'Check Light RT and Light LT in Controls. Older setups may have unbound keys.'))
    $every = @(
        @('Esc / M', 'Pause menu / Map'), @('Up Arrow / 1', 'Phone'), @('Down Arrow / 2', 'D-pad down'), @('Right Arrow / E / 4', 'D-pad right'),
        @('Enter / Backspace', 'Accept / Back'), @('Alt (hold)', 'Mouse moves the right stick (lockpicking, carjacking, fishing)'), @('I J K L', 'Right stick by keys'))
    $jk = @(
        @('F10', 'In-game settings and key rebinding'), @('F1', 'Performance panel (Full -> Compact -> Strip -> FPS only -> Off)'),
        @('Shift + 2', 'Copy the current frame (panel included) to the clipboard'), @('F7', 'FasterMP server browser (when enabled)'),
        @('F11', 'Mouse capture toggle'), @('Alt + Enter', 'Fullscreen / Window'))
    $lk = @(
        @('1-7', 'Switch tabs'), @('Ctrl + Tab', 'Cycle tabs'), @('F5 / Ctrl + Enter', 'Launch (PLAY - F5)'), @('Ctrl + F', 'Search settings'), @('Esc', 'Clear search / Close'))
    $outer = New-Grid @('*') @('Auto', '*')
    $note = New-Tb (TL 'ctl.note' 'Default layout (v2026.12.09.2) for controller layout 1/3. Rebind live in-game via F10 -> Controls (F10 -> Controls -> Reset restores defaults) or edit bin\bindings.ini (comma-separated keys).') 13 'MutedBrush' -Wrap
    $note.Margin = '0,0,0,16'
    [void]$outer.Children.Add($note)
    $cols = New-Grid @('*', '16', '*')
    $c1 = Add-Kids (New-Stack) @((New-GuideCard 'On foot' $foot), (New-GuideCard 'In a vehicle' $veh))
    $c2 = Add-Kids (New-Stack) @((New-GuideCard 'Everywhere' $every), (New-GuideCard 'Safe drilling and light revs' $triggers -KeyWidth 100),
        (New-GuideCard 'jaxe keys' $jk), (New-GuideCard 'Launcher hotkeys' $lk))
    [void]$cols.Children.Add($c1); [void]$cols.Children.Add((Set-Cell $c2 2))
    $sv = New-Object Windows.Controls.ScrollViewer; $sv.VerticalScrollBarVisibility = 'Auto'; $sv.Content = $cols; $sv.Padding = '0,0,6,0'
    [void]$outer.Children.Add((Set-Cell $sv 0 1))
    [void]$dlg.Body.Children.Add($outer)
    [void](Add-DialogButton $dlg (TL 'ctl.open' 'Open bindings.ini') 'Btn' {
        $bp = Join-Path $Bin 'bindings.ini'
        if (Test-Path -LiteralPath $bp) { Start-Process -FilePath 'notepad.exe' -ArgumentList "`"$bp`"" }
        else { Show-Msg (TL 'ctl.noBindings' "bindings.ini has not been made yet. It appears in the bin folder once you change a key in the game (F10 > Controls) or after the game's first start with this version.") | Out-Null }
    } 'E70F')
    [void](Add-DialogButton $dlg (TL 'ui.close' 'Close') 'BtnAccent' { [Windows.Window]::GetWindow($this).Close() })
    [void]$dlg.Win.ShowDialog()
}

# ---- Switches: every JAXE_ switch the launcher knows, its stock default and the value the next launch sets ----
function Get-SwitchEnv($swSettings) {
    try {
        $map = (Get-Launch $hw $swSettings).Env
        if (!$map.Contains('JAXE_NATIVE_BINDINGS') -and $map.Contains('JAXE_NATIVE_TRIALS')) {
            $map.JAXE_NATIVE_BINDINGS = $map.JAXE_NATIVE_TRIALS
        }
        $map
    } catch { [ordered]@{} }
}
function Update-SwitchActive {
    Read-Form
    $swAct = Get-SwitchEnv $s
    foreach ($swR in $script:swRowsUi) {
        $swN = $swR.Name
        $swR.Active = if ($swAct.Contains($swN)) { [string]$swAct[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
        $swR.ActiveTb.Text = $swR.Active
        Res $swR.ActiveTb 'Foreground' $(if ($swR.Active -ne $swR.Stock) { 'AccentBrush' } else { 'TextBrush' })
    }
}
function Select-SwitchRow($swR) {
    foreach ($o in $script:swRowsUi) { if ($o -eq $swR) { Res $o.Border 'Background' 'AccentSoftBrush' } else { $o.Border.Background = [Windows.Media.Brushes]::Transparent } }
    $script:swSel = $swR
    $script:swDescTitle.Text = $swR.Name
    $script:swDesc.Text = $swR.Desc
    $script:swVal.Text = if ($swR.Active -ne '(not set)') { $swR.Active } else { $swR.Example }
}
function Add-SwitchToExtra {
    if (-not $script:swSel) { $script:swStatus.Text = (TL 'sw.pickFirst' 'Pick a switch in the list first.'); return }
    $swName = $script:swSel.Name
    $swNew = $script:swVal.Text.Trim()
    if ($swNew -match ';') { $script:swStatus.Text = (TL 'sw.semi' 'A value cannot contain a semicolon.'); return }
    # An earlier entry of the same switch is replaced; the others stay (entries are separated by ';').
    $swKeep = @(([string]$xt.Text -split ';') | ForEach-Object { $_.Trim() } | Where-Object { $_ -and $_ -notmatch ('^' + [regex]::Escape($swName) + '=') })
    $xt.Text = (@($swKeep) + "$swName=$swNew") -join ';'
    Update-SwitchActive
    $script:swStatus.Text = (TL 'sw.added' 'Added {0}={1} to Advanced switches.') -f $swName, $swNew
}
function Copy-ExtraSwitches {
    # Copy the editable overrides only, including keys outside the reference.
    # Do not freeze detected defaults or export the internal input script.
    $text = (Get-UserSwitches $xt.Text).Trim()
    if (!$text) { return (TL 'sw.empty' 'No Extra switches to copy.') }
    try { [Windows.Clipboard]::SetText($text) }
    catch { return (TL 'sw.copyFailed' 'Clipboard unavailable.') }
    return (TL 'sw.copied' 'Extra copied. Paste into Advanced switches to restore.')
}
function Update-SwitchFilter {
    $query = $script:swFind.Text.Trim()
    $count = 0
    foreach ($row in $script:swRowsUi) {
        $match = !$query -or $row.Name.IndexOf($query, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
            $row.Desc.IndexOf($query, [StringComparison]::OrdinalIgnoreCase) -ge 0
        if ($match) { $count++; $row.Border.Visibility = 'Visible' }
        else { $row.Border.Visibility = 'Collapsed' }
    }
    $script:swMatches.Text = "$count / $($script:swRowsUi.Count)"
    $script:swScroll.ScrollToTop()
    if ($script:swSel -and $script:swSel.Border.Visibility -eq 'Collapsed') {
        $script:swSel.Border.Background = [Windows.Media.Brushes]::Transparent
        $script:swSel = $null
        $script:swVal.Clear()
        $script:swDescTitle.Text = ''
        $script:swDesc.Text = TL 'sw.pick' 'Pick a switch above to see what it does.'
        $script:swStatus.Text = ''
    }
}
function Show-SwitchesGuide {
    Read-Form
    $swStk = [ordered]@{}; foreach ($swK in $Defaults.Keys) { $swStk[$swK] = $Defaults[$swK] }
    $swStk.GameDir = $s.GameDir
    $swStockEnv = Get-SwitchEnv $swStk
    $swAct = Get-SwitchEnv $s
    # A switch the launcher leaves out shows what jaxe.exe does without it (its reading of each, in the Rust sources)
    # instead of '(not set)': Anti-Lag 2 off showed '(not set)' and offered 1 to add.
    # Switches whose default depends on the card or the game's settings stay '(not set)'.
    $script:swFallback = @{
        JAXE_LEGACY_AVX = 'auto'; JAXE_LEGACY_BMI = 'auto'; JAXE_NATIVE_RENDER = 'workers-callbacks'
        JAXE_NATIVE_TRIALS = '1'; JAXE_NATIVE_BINDINGS = '1'; JAXE_NATIVE_SLOTS = '1'
        JAXE_NATIVE_DYNAMIC = '1'; JAXE_NATIVE_FIXED = '1'; JAXE_PIECES_QUEUE = '1'
        JAXE_BATCH_SIGNALS = '1'; JAXE_FED_HEAP_HIGH = '1'; JAXE_SMEM_VEC = '1'
        JAXE_GROUP_BARRIER_LISTS = '1'; JAXE_RECENT_PIPELINES = '1'
        JAXE_DRIVING_TRIALS = 'all'; JAXE_GPU_RECOVERY = '1'
        JAXE_DSTORAGE_PRIORITY = 'auto'; JAXE_DSTORAGE_PARALLEL_READS = '1'; JAXE_DSTORAGE_STORE_ZLIB = '1'
        JAXE_DSTORAGE_ZLIB_CAP_MB = '8192'; JAXE_DSTORAGE_CACHE_GB = '256'; JAXE_KEEP_MIN_FREE_MB = '4096'
        JAXE_ANTILAG2 = '0'; JAXE_EVEN_PACING = '0'; JAXE_BORDERLESS_SHORT = '0'; JAXE_NO_TEARING = '0'; JAXE_VSYNC = '0'; JAXE_MNK = '1'
        JAXE_HDR = '0'; JAXE_STREAM_AUTO = '0'; JAXE_FEED_DIRECT = '1'; JAXE_PIPELINE_SMOOTH = '0'; JAXE_LOAD_RESET = '1'
        JAXE_OWNED_SLAB = '0'; JAXE_PERF_OVERLAY = '0'; JAXE_NO_MODS = '0'; JAXE_OWNED_ADDONS = '1'
        JAXE_VIGNETTE = 'off'; JAXE_DOF = 'off'; JAXE_GUARD_MESH_INDIRECT = '0'; JAXE_CABLE_BARRIER = '0'
        JAXE_MESH_GUARD_LITE = '0'; JAXE_MESH_BARRIER = '0'
        JAXE_WEATHER_FIX = '1'; JAXE_RAIN_FIX = '1'; JAXE_RADEON_LIGHTING = '0'
    }
    # Rows that apply to this PC's graphics card are drawn in the accent colour.
    $swHwSet = @{}
    if (Test-MeshGuardGpu $hw) { $swHwSet['JAXE_GUARD_MESH_INDIRECT'] = $true }
    if ($swStockEnv.JAXE_GUARD_MESH_INDIRECT -ceq 'reported') {
        foreach ($key in 'JAXE_MESH_GUARD_LITE','JAXE_MESH_BARRIER','JAXE_CABLE_BARRIER') { $swHwSet[$key] = $true }
    }
    if ($hw.Gen -eq 'RDNA3') { $swHwSet['JAXE_OWNED_SLAB'] = $true }
    if ($hw.Gen -in 'RDNA2', 'RDNA3', 'RDNA4') { $swHwSet['JAXE_HEAP_FIRST_LANE'] = $true; $swHwSet['JAXE_MESH_COUNTS'] = $true }
    if ($hw.VramGB -lt 12) { $swHwSet['JAXE_LOAD_RESET'] = $true }
    # Name, an example value, what it does (the values and effects are the ones the launcher itself sets).
    $swRows = @(
        ,@('JAXE_LEGACY_AVX', 'auto', 'Automatic AVX compatibility on older CPUs. Set 0 to disable. Disabling it may prevent startup.')
        ,@('JAXE_LEGACY_BMI', 'auto', 'Automatic BMI instruction support on the legacy AVX path. Set 0 to disable it for testing.')
        ,@('JAXE_NATIVE_RENDER', 'workers-callbacks', 'Native rendering. Set 0 to disable for testing, or workers-callbacks for the default.')
        if ($hw.Gen -eq 'RDNA1') {
            ,@('JAXE_RDNA1_AUTO', '0', 'RX 5000 compatibility and automatic profile. Enabled by default. Restart after changing.')
            ,@('JAXE_RDNA1_PIXEL_GUARD', '0', 'Keep separate texture indices on RX 5000. Use only to diagnose incorrect materials.')
            ,@('JAXE_RDNA1_BARY', '0', 'Use approximate interpolation instead of triangle weights on RX 5000.')
            ,@('JAXE_RDNA1_FAST_MESH', '0', 'Use serial mesh draws on RX 5000.')
            ,@('JAXE_RDNA1_PAIRS', '0', 'Disable adjacent mesh batching while keeping indexed draws on RX 5000.')
        }
        if ($hw.Gen -eq 'Polaris') {
            ,@('JAXE_POLARIS_AUTO', '0', 'RX 400/500 legacy compatibility. Auto by default. 0 disables the experimental fallback.')
        }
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
        ,@('JAXE_PRESENT_CAP', '1', 'The swap chain no bigger than the monitor. Without it the console''s 4K interface plane is presented on every PC and Windows scales it down every frame. On since 2026.12.14.1 for RX 9000 and for RX 6000 / 7000 under 10 GB (memory); 0 keeps the console size (4K) and the scale-down.')
        ,@('JAXE_BATCH_SIGNALS', '0', 'Batch GPU signals. Set to 0 to allow adaptive signaling on supported setups.')
        ,@('JAXE_PIECES_QUEUE', '0', 'Collect ready geometry uploads separately while a loader is allocating memory.')
        ,@('JAXE_DRIVING_TRIALS', '0', 'All eligible driving features are on by default. Use 0 to disable or select a comma-separated subset of detail, barriers, blas, history, reads, radeon, trees, predict and memory.')
        ,@('JAXE_GPU_RECOVERY', '0', 'On by default. Offer a single launch at 30 FPS without frame generation or driving trials after a confirmed GPU hang.')
        ,@('JAXE_NATIVE_TRIALS', '0', 'Use the native worker group, including bindings when available.')
        ,@('JAXE_NATIVE_BINDINGS', '0', 'Record eligible bindings on native workers. Inherits the native worker group.')
        ,@('JAXE_NATIVE_SLOTS', '0', 'Split large descriptor cleanup batches.')
        ,@('JAXE_NATIVE_DYNAMIC', '0', 'Prefer faster builds for eligible dynamic ray tracing structures.')
        ,@('JAXE_NATIVE_FIXED', '0', 'Preserve fast builds for eligible static ray tracing structures.')
        ,@('JAXE_FED_HEAP_HIGH', '0', 'Raise the residency priority of the graphics feed heap.')
        ,@('JAXE_SMEM_VEC', '0', 'Combine compatible shader memory reads.')
        ,@('JAXE_GROUP_BARRIER_LISTS', '0', 'Group compatible barrier lists.')
        ,@('JAXE_RECENT_PIPELINES', '0', 'Use recent pipeline order during preparation.')
        ,@('JAXE_PRIORITY_BOOST', 'keep', 'Testing: keeps Windows'' thread priority boost on (the game turns it off at start). Aimed at fewer short hitches.')
        ,@('JAXE_D3D12_BACKGROUND', '0', 'Testing: stops the driver re-optimizing shaders in the background during play. Aimed at fewer hitches; shaders may run a little less optimized.')
        ,@('JAXE_COLD_SKIP', '0', 'Turns off skipping memory checks for data that has not changed (on by default; off is slower). Only to test a problem.')
        ,@('JAXE_BORG_FIX', '1', 'Experimental filter for spreading green light. May shorten trails from real green lights. Set 0 to disable.')
        ,@('JAXE_MOTION_DENOISE', '1', 'Speckle filter in Settings. RX 5000 uses spatial by default. Set 1 for both, motion for the previous filter, spatial for shade alone.')
        ,@('JAXE_FOG_FIX', '0', 'On by default. Reduces light trails in fog and keeps fog tile coordinates as integers on AMD. Set 0 to disable, history for trails only or coords for AMD tile coordinates only.')
        ,@('JAXE_RADEON_LIGHTING', '0', 'Off by default. Set 1 to enable or 0 to disable. Requires bundled shaders. The RX 9070 XT test used about 1.3 GB more VRAM.')
        ,@('JAXE_LIGHTING_MONITOR', '0', 'AMD test: disable automatic bright and dark flicker sampling in the play log.')
        ,@('JAXE_LIGHTING_SYNC', '1', 'AMD test: enable extra synchronization before lighting passes. Off by default.')
        ,@('JAXE_FINAL_GATHER_SYNC', '1', 'AMD test: order GPU work before and after the two FinalGather dispatches only.')
        ,@('JAXE_LOCAL_SHADOW_ISOLATION', '1', 'AMD test: isolate matching auxiliary local shadow depth writes. Use observe to log matches only.')
        ,@('JAXE_LIGHTING_TAA', '1', 'Request native temporal anti-aliasing mode 1 instead of the game default. Keeps the selected upscaler.')
        ,@('JAXE_FINAL_GATHER_0', '1', 'Experimental AMD FinalGather shader 2dc364df5d3278b8.')
        ,@('JAXE_FINAL_GATHER_1', '1', 'Experimental AMD FinalGather shader 940c2635dc1312f4.')
        ,@('JAXE_REFLECTION_PROBES', '1', 'Sample reflection passes and log dispatch history with lighting probes.')
        ,@('JAXE_REFLECTION_RULES', '1', 'Apply linked temporal cache and spatial-filter corrections. Changes the four affected shader keys.')
        ,@('JAXE_FIXED_PARITY', '1', 'Test fixed checkerboard parity in selected FinalGather replacements. Keeps frame-varying noise.')
        ,@('JAXE_REFLECTION_SYNC', '1', 'AMD test: GPU barriers before and after recognized reflection passes.')
        ,@('JAXE_LIGHTING_PROBES', '1', 'AMD diagnostics: measure lighting and FSR textures around flicker events. Off by default. May affect performance.')
        ,@('JAXE_LIGHTING_DEEP', '1', 'Identify candidate atlas writers and measure adjacent shadow updates. Requires lighting probes.')
        ,@('JAXE_PROBE_CHAIN', '1', 'Sample ray records, atlas injection, filter mips and temporal GI. Enable the lighting monitor and probes too. Readbacks can affect timing.')
        ,@('JAXE_PROBE_CHAIN_SYNC', '1', 'AMD test with GPU barriers around probe lighting passes. Can reduce frame rate. Independent of diagnostic readbacks.')
        ,@('JAXE_KEEP_READBACK', '0', 'AMD test: allow splitting submissions with pending texture readbacks when send-as-prepared is live.')
        ,@('JAXE_RT_MIN_T', '0', 'AMD test: disable the nonnegative ray start guard. Changes the shader cache key.')
        ,@('JAXE_BARRIER_RANGE_DEDUP', '0', 'Turns off dropping repeated GPU barriers for the same texture parts (on by default; also off with JAXE_BARRIER_DEDUP=0).')
        ,@('JAXE_RT_FAST_TRACE', 'blas', 'Ray tracing structures: 1 = fast tracing (RX 9000 default); blas / tlas_fast = faster building. blas and tlas_fast were slower on RX 9000 in tests.')
        ,@('JAXE_RT_NO_UPDATE', '1', 'Testing: ray tracing structures rebuilt in full instead of updated.')
        ,@('JAXE_RT_FAST_BUILD', '1', 'Testing: ray tracing structures built faster but traced slower.')
        ,@('JAXE_ASTRA_RETICLE_RELAY', '0', 'Weapon reticle relay (Guru#3934). Auto, 1 and extended try both known sights on Windows RX 5000, 6000, 7000 and 9000 with Wave64. Use 0 to disable or standard for the original RX 9000 pair. Leave JAXE_AMD_LEAVE_OUT unset.')
        ,@('JAXE_CORES', 'free', 'Leave unset for automatic CPU placement. Try free for Windows scheduling, split_l3 for separate task and recording pools, fast for preferred cores or title for the game core mapping.')
        ,@('JAXE_DSTORAGE_WORKERS', '4', 'Storage decompression workers. The current engine uses 3 on 12 threads and 4 on 16. Larger Intel hybrids also consider RAM. Watch for late textures.')
        ,@('JAXE_HELPER_PRIORITY', 'auto', 'Shadow refresh and submission helpers. The i5-12400F uses above normal. Use auto for the original priority.')
        ,@('JAXE_SUBMIT_AHEAD_PRIORITY', 'highest', 'Submit-ahead thread only. The i5-12600K uses above normal. Use highest for the original priority.')
        ,@('JAXE_SUBRENDER_ORDER', '0', 'The i5-13600KF starts longer ready recording jobs earlier. Set 0 to keep queue order.')
        ,@('JAXE_CPU_BALANCED', '0', 'Automatic for eligible Ryzen and Intel CPUs. Two standard benchmark runs compare FPS and 1% lows. Set 0 to disable or 1 to use the matching profile regardless of the result. Individual worker settings win.')
        ,@('JAXE_APU_WORKERS', '1', 'Sound: Opus decoding on our own time-critical thread instead of the game''s (0-4 workers, 0 = off). For crackling sound.')
        ,@('JAXE_DSP_THREAD', '1', 'Sound: reverb computed on our own sound thread instead of the game''s mixer thread. For crackling sound.')
        ,@('JAXE_SOUND_PACERS', '16', 'Sound: how many sound pacers may run in Windows'' Pro Audio class at once (default 3). 16 with the two above stopped crackle.')
        ,@('JAXE_XMA_THREADS', '2', 'Sound: XMA decoding split over 1-8 threads (default 1).')
        ,@('JAXE_SHADER_OPT', '16716031', 'Testing (RX 9000): larp-amd 4.7''s shader optimizer (as SAS 1.8 uses): about 19% smaller shaders, so possibly more fps. Shaders are prepared again once. RX 7000: 16716031. RX 6000: 196863 (the optimizer made its driver''s compiler fault). Remove it to go back.')
        ,@('JAXE_RADIO_SCROLL', '0', 'On by default: the mouse wheel changes the radio station while driving (up: next, down: previous). Existing wheel bindings keep priority; on foot unchanged. 0 turns it off.')
        ,@('JAXE_VSYNC', '1', 'V-sync: every frame waits for the screen''s refresh, so no tearing on a screen without FreeSync / G-SYNC (the game''s own v-sync only paces frames). Costs a little input lag; 0 or unset: off.')
        ,@('JAXE_CONTROLS', 'mnk', 'Input: auto, mnk (mouse and keyboard) or pad (controller).')
        ,@('JAXE_MNK', '0', '0 turns the native mouse and keyboard off (Controller only).')
        ,@('JAXE_PROMPTS', 'keys', 'Button icons: keys, playstation or xbox.')
        ,@('JAXE_FIRST_PERSON', 'on', 'Starts in first-person view. Switch cameras with V or the F10 menu.')
        ,@('JAXE_HDR', '1', 'HDR10 output. Needs Windows HDR on for the monitor, else the picture stays SDR.')
        ,@('JAXE_HDR_PAPER_WHITE', '200', 'Brightness of SDR menus and HUD in nits while HDR is on.')
        ,@('JAXE_STREAM_AUTO', '1', 'The game manages the streamed-memory pool by the card''s memory, down to JAXE_STREAM_FLOOR_MB only while the card fills.')
        ,@('JAXE_STREAM_FLOOR_MB', '3600', 'Floor of that automatic pool (3600 Series X, 2000 Series S). Too low leaves ground and trees missing.')
        ,@('JAXE_CARD_BUDGET_MB', '7000', 'Testing: runs the game as if the card''s memory budget were this many MB (an 8 GB card''s is about 7000).')
        ,@('JAXE_SHADER_OPT', '200959', 'Faster shader translation options (native 16-bit, plain multiply, exact min/max and half rounding). A change may rebuild shaders once.')
        ,@('JAXE_GPU_UPLOAD', '1', 'Set to 0 to disable D3D12 GPU upload heaps for comparison.')
        ,@('JAXE_UPLOAD_RESERVE_MB', '0', 'Local budget headroom in MiB for new GPU upload allocations.')
        ,@('JAXE_OBJECT_DIRECT', '0', 'Request direct uploads for eligible buffer objects.')
        ,@('JAXE_PIECES_DIRECT', '0', 'Request direct uploads for streamed geometry.')
        ,@('JAXE_FEED_DIRECT', '1', 'Graphics heap fed straight from title memory: about +17 % fps on an RX 9070 XT.')
        ,@('JAXE_PIPELINE_SMOOTH', '1', 'Smooth shader compiles in play (Compile: Smooth): pipelines met for the first time stall the frame less.')
        ,@('JAXE_PRELOAD_THREADS', 'medium', 'Shader build threads: low, medium or max. Fewer helps when a compile crashes (amdxc64) or CPU and RAM are tight.')
        ,@('JAXE_LOAD_RESET', '0', '0 turns off the automatic frame reset after loads (the launcher sets it on cards under 12 GB).')
        ,@('JAXE_HEAP_FIRST_LANE', '1', 'AMD crash fix, part 1: descriptor heap indices read as one value per wave. 0 forces it off.')
        ,@('JAXE_TITLE_PRIO_CLAMP', '1', 'Title thread limit. The i5-13500H uses normal, other CPUs use above normal. Set 0 to disable the limit. Time-critical audio stays unchanged.')
        ,@('JAXE_SOUND_THREADS', '1', 'The title''s sound threads in Windows'' class for sound threads (Pro Audio): the mixer, what paces it and the XMA decoder. At normal priority the sound breaks up (130-190 holes of 10 ms in 10 s in the reference build, 6-22 in this class). 0 turns it off.')
        ,@('JAXE_XMA_PRIORITY', '1', 'The XMA decoder thread''s priority: -2 to 2. Not given: the sound class and a time-critical priority.')
        ,@('JAXE_OPT_FENCE_WAIT', '1', 'The title''s fence wait reads the fence''s value straight from the memory the card sees: a fence already reached costs one load instead of a kernel wait. 0 turns the detour off (use it if the game misbehaves).')
        ,@('JAXE_RX6000_TUNING', '0', 'RX 6000: restore the previous shader, upload and memory choices. Keeps crash protection.')
        ,@('JAXE_UNIFORM_LOADS', '1', 'Shader translation: a compute program''s read at a wave-uniform place goes through the first lane, so the AMD compiler keeps it in scalar registers (one program: 198 -> 192 VGPRs, 7 -> 8 waves). 0 turns it off.')
        ,@('JAXE_COHERENT_VIEWS', '1', 'Shader translation: on AMD, the UAVs of a compute program that hands data between its threads across its group barriers are made globally coherent (fixes torn reads, e.g. deformed NPC mouths). 0 turns it off.')
        ,@('JAXE_NO_LIVE_QUADS', 'auto', 'Shader translation: the pixel programs whose killed lanes leave at the kill instead of going on with their quad (breaks foliage edges). Unset: on an AMD card under Windows, for the programs JAXE_KILLS_GO_ON does not take (none by default). 0 keeps the console''s form everywhere.')
        ,@('JAXE_KILLS_GO_ON', 'auto', 'Shader translation: the pixel programs whose every lane goes on past a kill (the killed ones until the export). Unset: on an AMD card under Windows, where the console''s form removed the device (0x887A0006); keeps foliage edges clean. 0: none (with JAXE_NO_LIVE_QUADS=0 too: the console''s form). all: every program. Or a list of program hashes.')
        ,@('JAXE_RDNA_FLOAT', '13', 'Shader translation: the host''s own float forms on AMD RDNA (1 = the exact minimum and maximum, 13 = all the exact ones, the default). 0 turns them off.')
        ,@('JAXE_OPT_VIEW_MIRROR', '1', 'The view heap''s fast paths: an unchanged stride is not written to the card memory again, and a slot that is not a buffer view takes no lock. 0 turns them off.')
        ,@('JAXE_DSTORAGE_PRIORITY', '-1', 'Auto briefly boosts one or two storage workers for backlogs and delayed reads. Set a fixed priority from -2 to 2 to disable boosts. Use -1 for the previous behavior.')
        ,@('JAXE_DSTORAGE_PARALLEL_READS', '0', 'Use separate archive handles for parallel reads. Set 0 to share one handle per archive.')
        ,@('JAXE_DSTORAGE_STORE_ZLIB', '0', 'Cache decoded ZLIB requests of at least 16 KiB on disk across runs. Set 0 to keep only BCPack caching.')
        ,@('JAXE_DSTORAGE_ZLIB_CAP_MB', '4096', 'Plain ZLIB cache limit in MiB. Zero disables ZLIB caching.')
        ,@('JAXE_DSTORAGE_CACHE_GB', '64', 'BCPack cache limit in GiB. Lowering it leaves existing entries intact.')
        ,@('JAXE_KEEP_MIN_FREE_MB', '8192', 'Free space to keep on the cache drive in MiB, minimum 2048. New cache writes pause when space runs low.')
        ,@('JAXE_MESH_COUNTS', 'exact', 'AMD crash fix, part 2: mesh programs declare the counts they really write.')
        ,@('JAXE_GUARD_MESH_INDIRECT', '1', 'Use reported for three shader pairs (default on RX 7900 XT and XTX), 1 for full checks or 0 to disable. Checks may reduce performance or hide geometry.')
        ,@('JAXE_MESH_GUARD_LITE', '1', 'RX 7900 XT/XTX Profile checks single records without a workload budget. Set 0 to restore the budget and GPU counters.')
        ,@('JAXE_MESH_BARRIER', 'reported', 'RX 7900 XT/XTX Profile orders single indirect draws for three shader pairs. Set 0 to disable ordering. May lower FPS.')
        ,@('JAXE_CABLE_BARRIER', '1', 'RX 7900 XT/XTX Profile uses full8 for full-thickness lines with up to eight direct draws per barrier. Use full for every draw, 1 for ordering alone or 0 to disable. May lower FPS.')
        ,@('JAXE_OWNED_SLAB', '1', 'Disables placing GPU-owned copies into shared heaps to prevent world-load GPU hangs on AMD RX 7000 (RDNA 3) cards.')
        ,@('JAXE_D3D12_DRED', '1', 'Crash data: records GPU crash details. Costs frame rate (about 13 % measured elsewhere); use only to catch a crash.')
        ,@('JAXE_PERF_OVERLAY', '1', 'F1 performance panel on at start.')
        ,@('JAXE_NO_MODS', '1', '1 loads no mods from the mods folder.')
        ,@('JAXE_OWNED_ADDONS', '0', '0 = Standard edition: no Ultimate upgrade or add-on pack content.')
        ,@('JAXE_VIGNETTE', 'on', 'Brings back the game''s darkened screen edges (off by default).')
        ,@('JAXE_DOF', 'on', 'Keeps the title''s depth of field (off by default); a few programs translate again once.')
        ,@('JAXE_WEATHER_FIX', '0', 'Dynamic weather and season cycle fix (on by default). 0 turns it off.')
        ,@('JAXE_RAIN_FIX', '0', 'Restores missing rain in free roam on build 1.0.2.1 while keeping mission and cutscene weather (on by default; also live in F10 > Picture). 0 turns it off.')
        ,@('JAXE_WARM_COMPUTE', '0', 'Warms deferred compute pipelines into the driver cache at startup and releases them right away so unused RT resolve shaders do not freeze play (on by default on 16 GB+ VRAM AMD cards with 24 GB+ RAM). 0 turns it off, 1 forces it on.')
        ,@('JAXE_THEME', 'red', 'Dark look for the game''s F1 / F10 overlays (set by the Red, Santos and Gold themes).')
    )
    # Include manual switches absent from the reference, once per key.
    $known = @{}
    foreach ($item in $swRows) { $known[$item[0]] = $true }
    foreach ($item in ((Get-UserSwitches $xt.Text) -split ';')) {
        if ($item.Trim() -match '^(JAXE_\w+)=(.*)$' -and !$known.ContainsKey($Matches[1])) {
            $name = $Matches[1].ToUpperInvariant()
            $known[$name] = $true
            $swRows += ,@($name, $Matches[2], (TL 'sw.manual' 'Manual Extra switch.'))
        }
    }
    $dlg = New-UiDialog (TL 'sw.title' 'Switches - JAXE_ reference') 1120 800 -Resizable
    $dlg.Win.MinWidth = 900; $dlg.Win.MinHeight = 600
    $outer = New-Grid @('*') @('Auto', '*', 'Auto')
    $note = New-Tb (TL 'sw.note' "Advanced switches are KEY=value pairs separated by ';' (JAXE_ names only), applied last over everything else. Stock = what the launcher sets with every choice at its default; Active = what the next launch sets with your choices (a different value shows in the accent colour). Pick a row, edit the value, then Insert Switch.") 13 'MutedBrush' -Wrap
    $top = New-Stack
    $bar = New-Grid @('Auto', '*', 'Auto', 'Auto')
    $bar.Margin = '0,10,0,12'
    $label = New-Tb (TL 'sw.find' 'Find a switch') 13 'MutedBrush' 'SemiBold'
    $label.VerticalAlignment = 'Center'; $label.Margin = '0,0,12,0'
    $script:swFind = New-Object Windows.Controls.TextBox
    [Windows.Automation.AutomationProperties]::SetName($script:swFind, $label.Text)
    $script:swMatches = New-Tb '' 13 'MutedBrush'
    $script:swMatches.VerticalAlignment = 'Center'; $script:swMatches.Margin = '12,0,16,0'
    $script:swCopy = New-Btn (TL 'sw.copy' 'Copy Extra') 'Btn' 'E8C8'
    $script:swCopy.Add_Click({ $script:swStatus.Text = Copy-ExtraSwitches })
    [void](Add-Kids $bar @($label, (Set-Cell $script:swFind 1), (Set-Cell $script:swMatches 2), (Set-Cell $script:swCopy 3)))
    [void](Add-Kids $top @($note, $bar))
    [void]$outer.Children.Add($top)
    # The table: a header and one row per switch.
    $tbl = New-Card '0'
    $tg = New-Grid @('*') @('Auto', '*')
    $colW = @('230', '120', '150', '*')
    $hdr = New-Grid $colW; $hdr.Margin = '18,12,18,10'
    $hi = 0
    foreach ($ht in @((TL 'sw.colName' 'Switch Name'), (TL 'sw.colStock' 'Stock Default'), (TL 'sw.colActive' 'Current Active Value'), (TL 'sw.colDesc' 'What It Does / Performance Impact'))) {
        $t = New-Tb $ht.ToUpper() 11 'FaintBrush' 'Bold'; [void]$hdr.Children.Add((Set-Cell $t $hi)); $hi++
    }
    [void]$tg.Children.Add($hdr)
    $list = New-Stack; $list.Margin = '6,0,6,8'
    $script:swRowsUi = New-Object Collections.ArrayList
    foreach ($swR in $swRows) {
        $swN = [string]$swR[0]
        $rec = [pscustomobject]@{ Name = $swN; Example = [string]$swR[1]; Desc = (TL ('sw.' + $swN) ([string]$swR[2])); Hw = [bool]$swHwSet.ContainsKey($swN); Stock = ''; Active = ''; Border = $null; ActiveTb = $null }
        $rec.Stock = if ($swStockEnv.Contains($swN)) { [string]$swStockEnv[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
        $rec.Active = if ($swAct.Contains($swN)) { [string]$swAct[$swN] } elseif ($script:swFallback.ContainsKey($swN)) { $script:swFallback[$swN] } else { '(not set)' }
        $bd = New-Object Windows.Controls.Border; $bd.CornerRadius = 6; $bd.Padding = '12,9'; $bd.Cursor = 'Hand'; $bd.Background = [Windows.Media.Brushes]::Transparent
        $rg = New-Grid $colW
        $n = New-Tb $swN 12.5 $(if ($rec.Hw) { 'AccentBrush' } else { 'TextBrush' }) 'SemiBold'; $n.FontFamily = Sty 'Mono'; $n.TextTrimming = 'CharacterEllipsis'
        $st = New-Tb $rec.Stock 12.5 'MutedBrush'; $st.FontFamily = Sty 'Mono'; $st.TextTrimming = 'CharacterEllipsis'
        $ac = New-Tb $rec.Active 12.5 $(if ($rec.Active -ne $rec.Stock) { 'AccentBrush' } else { 'TextBrush' }) 'SemiBold'; $ac.FontFamily = Sty 'Mono'; $ac.TextTrimming = 'CharacterEllipsis'
        $ds = New-Tb $rec.Desc 12.5 'MutedBrush'; $ds.TextTrimming = 'CharacterEllipsis'; $ds.ToolTip = $rec.Desc
        foreach ($el in @($n, $st, $ac)) { $el.Margin = '0,0,12,0' }
        [void]$rg.Children.Add($n); [void]$rg.Children.Add((Set-Cell $st 1)); [void]$rg.Children.Add((Set-Cell $ac 2)); [void]$rg.Children.Add((Set-Cell $ds 3))
        $bd.Child = $rg
        $rec.Border = $bd; $rec.ActiveTb = $ac
        $bd.Tag = $rec
        $bd.Add_MouseLeftButtonDown({ param($snd, $ev) Select-SwitchRow $snd.Tag; if ($ev.ClickCount -ge 2) { Add-SwitchToExtra } })
        $bd.Add_MouseEnter({ if ($script:swSel -ne $this.Tag) { Res $this 'Background' 'Surface2Brush' } })
        $bd.Add_MouseLeave({ if ($script:swSel -ne $this.Tag) { $this.Background = [Windows.Media.Brushes]::Transparent } })
        [void]$list.Children.Add($bd)
        [void]$script:swRowsUi.Add($rec)
    }
    $sv = New-Object Windows.Controls.ScrollViewer; $sv.VerticalScrollBarVisibility = 'Auto'; $sv.Content = $list
    [void]$tg.Children.Add((Set-Cell $sv 0 1))
    $tbl.Child = $tg
    [void]$outer.Children.Add((Set-Cell $tbl 0 1))
    # Below the table: what the picked switch does, its value and Insert.
    $bottom = New-Stack; $bottom.Margin = '0,14,0,0'
    $dc = New-Card '18,14'
    $dsp = New-Stack
    $script:swDescTitle = New-Tb '' 13 'AccentBrush' 'Bold'; $script:swDescTitle.FontFamily = Sty 'Mono'
    $script:swDesc = New-Tb (TL 'sw.pick' 'Pick a switch above to see what it does.') 13 'TextBrush' -Wrap; $script:swDesc.Margin = '0,4,0,0'
    [void](Add-Kids $dsp @($script:swDescTitle, $script:swDesc)); $dc.Child = $dsp
    [void]$bottom.Children.Add($dc)
    $vr = New-Grid @('Auto', '320', 'Auto', '*'); $vr.Margin = '0,14,0,0'
    $vl = New-Tb (TL 'sw.value' 'Value') 13 'MutedBrush' 'SemiBold'; $vl.VerticalAlignment = 'Center'; $vl.Margin = '0,0,12,0'
    $script:swVal = New-Object Windows.Controls.TextBox; $script:swVal.FontFamily = Sty 'Mono'
    $ins = New-Btn (TL 'sw.insert' 'Insert Switch') 'BtnAccent' 'E710'; $ins.Margin = '10,0,0,0'
    $ins.Add_Click({ Add-SwitchToExtra })
    $script:swStatus = New-Tb (TL 'sw.status' 'Double-click a row, or press Insert Switch, to add it to Advanced switches.') 12.5 'MutedBrush'
    $script:swStatus.VerticalAlignment = 'Center'; $script:swStatus.Margin = '16,0,0,0'; $script:swStatus.TextTrimming = 'CharacterEllipsis'
    [void]$vr.Children.Add($vl); [void]$vr.Children.Add((Set-Cell $script:swVal 1)); [void]$vr.Children.Add((Set-Cell $ins 2)); [void]$vr.Children.Add((Set-Cell $script:swStatus 3))
    [void]$bottom.Children.Add($vr)
    $swVrTxt = if ($hw.VramGB) { "$($hw.VramGB) GB VRAM" } else { (TL 'sw.vramUnknown' 'VRAM unknown') }
    $swGenTxt = if ($hw.Gen) { [string]$hw.Gen } else { (TL 'sw.genUnknown' 'unknown generation') }
    $swHwTxt = if ($swHwSet.Count -gt 0) { (TL 'sw.hwYes' 'Switches in the accent colour apply to your hardware: {0} ({1}, {2}).') -f @($hw.Gpu, $swGenTxt, $swVrTxt) } else { (TL 'sw.hwNo' 'No GPU-specific switches apply to your hardware: {0} ({1}, {2}).') -f @($hw.Gpu, $swGenTxt, $swVrTxt) }
    $hwn = New-Tb $swHwTxt 12.5 'FaintBrush' -Wrap; $hwn.Margin = '0,12,0,0'
    [void]$bottom.Children.Add($hwn)
    [void]$outer.Children.Add((Set-Cell $bottom 0 2))
    [void]$dlg.Body.Children.Add($outer)
    $script:swSel = $null
    $script:swScroll = $sv
    $script:swFind.Add_TextChanged({ Update-SwitchFilter })
    Update-SwitchFilter
    [void](Add-DialogButton $dlg (TL 'ui.close' 'Close') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    try { [void]$dlg.Win.ShowDialog() } finally {
        foreach ($swVn in 'swFind', 'swMatches', 'swScroll', 'swCopy', 'swRowsUi', 'swVal', 'swDesc', 'swDescTitle', 'swStatus', 'swFallback', 'swSel') { Remove-Variable -Name $swVn -Scope Script -ErrorAction SilentlyContinue }
    }
}

# Tools > Send Feedback: a few lines to the developers through the report relay, the logs with it when ticked.
function Show-FeedbackDialog {
    $dlg = New-UiDialog (TL 'fb.title' 'Send feedback') 600
    $sp = New-Stack
    $note = New-Tb (TL 'fb.note' "What happened, or what would you like? English if you can. It goes to the developers of this jaxe build with jaxe's version and this PC's graphics card, processor and memory. Do not write anything private: there is no reply.") 13 'MutedBrush' -Wrap
    $tb = New-Object Windows.Controls.TextBox
    $tb.AcceptsReturn = $true; $tb.TextWrapping = 'Wrap'; $tb.MaxLength = 1500; $tb.Height = 200; $tb.Margin = '0,14,0,0'
    $tb.VerticalContentAlignment = 'Top'; $tb.Padding = '12,10'; $tb.VerticalScrollBarVisibility = 'Auto'
    $cb = New-Object Windows.Controls.CheckBox; $cb.Style = Sty 'Check'; $cb.IsChecked = $true; $cb.Margin = '0,14,0,0'
    $cb.Content = (New-Tb (TL 'fb.logs' 'Attach the newest logs and settings (user name, PC name and network addresses taken out)') 13 'TextBrush' -Wrap)
    [void](Add-Kids $sp @($note, $tb, $cb))
    [void]$dlg.Body.Children.Add($sp)
    $dlg.Win.Tag = @{ Tb = $tb; Cb = $cb }
    [void](Add-DialogButton $dlg (TL 'fb.cancel' 'Cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    $send = Add-DialogButton $dlg (TL 'fb.send' 'Send') 'BtnAccent' {
        $w = [Windows.Window]::GetWindow($this); $parts = $w.Tag
        $words = $parts.Tb.Text.Trim()
        if ($words.Length -lt 10) { Show-Msg (TL 'fb.short' 'Write a few words first.') 'OK' 'Warning' | Out-Null; return }
        $this.IsEnabled = $false; [Windows.Input.Mouse]::OverrideCursor = [Windows.Input.Cursors]::Wait
        try { $r = Send-Report 'feedback' $words ([bool]$parts.Cb.IsChecked) } finally { [Windows.Input.Mouse]::OverrideCursor = $null; $this.IsEnabled = $true }
        if ($script:closing -or !$w.IsVisible) { return }
        Show-Msg (Get-ReportResultText $r) 'OK' $(if ($r.Ok) { 'Information' } else { 'Warning' }) | Out-Null
        if ($r.Ok) { $w.Close() }
    } 'E724'
    $dlg.Win.Add_ContentRendered({ [void]$this.Tag.Tb.Focus() })
    [void]$dlg.Win.ShowDialog()
}
# Tools > Tester Key: the key a tester got from the developers, kept in jaxe.ini and sent with every report from this PC.
function Show-TesterKeyDialog {
    $dlg = New-UiDialog (TL 'tk.title' 'Tester key') 540
    $sp = New-Stack
    $state = if ($s.TesterKey) { TL 'tk.set' 'A tester key is set on this PC.' } else { TL 'tk.none' 'No tester key is set on this PC.' }
    $note = New-Tb (TL 'tk.note' "Only if the developers gave you one: paste your tester key (it starts with jxt_). Reports from this PC then go with it.") 13 'MutedBrush' -Wrap
    $stt = New-Chip $state $(if ($s.TesterKey) { 'GoodSoftBrush' } else { 'Surface2Brush' }) $(if ($s.TesterKey) { 'GoodBrush' } else { 'MutedBrush' }); $stt.Margin = '0,12,0,0'; $stt.HorizontalAlignment = 'Left'
    $tb = New-Object Windows.Controls.TextBox; $tb.Text = [string]$s.TesterKey; $tb.MaxLength = 100; $tb.Margin = '0,14,0,0'; $tb.FontFamily = Sty 'Mono'
    $msg = New-Tb '' 12.5 'BadBrush'; $msg.Margin = '0,8,0,0'
    [void](Add-Kids $sp @($note, $stt, $tb, $msg))
    [void]$dlg.Body.Children.Add($sp)
    $dlg.Win.Tag = @{ Tb = $tb; Msg = $msg }
    if ($s.TesterKey) {
        $rm = Add-DialogButton $dlg (TL 'tk.remove' 'Remove') 'BtnGhost' { $w = [Windows.Window]::GetWindow($this); Read-Form; $s.TesterKey = ''; Save-Settings $s; $w.Close(); Show-Msg (TL 'tk.removed' 'Tester key removed.') | Out-Null } 'E74D'
    }
    [void](Add-DialogButton $dlg (TL 'tk.cancel' 'Cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    $sv = Add-DialogButton $dlg (TL 'tk.save' 'Save') 'BtnAccent' {
        $w = [Windows.Window]::GetWindow($this); $parts = $w.Tag
        $v = $parts.Tb.Text.Trim()
        if ($v -notmatch '^jxt_[A-Za-z0-9_-]{16,100}$') { $parts.Msg.Text = (TL 'tk.bad' 'That is no tester key: it starts with jxt_.'); return }
        Read-Form; $s.TesterKey = $v; Save-Settings $s; $w.Close()
        Show-Msg (TL 'tk.saved' 'Tester key saved. Reports from this PC now go with it.') | Out-Null
    }
    $sv.IsDefault = $true
    $dlg.Win.Add_ContentRendered({ [void]$this.Tag.Tb.Focus() })
    [void]$dlg.Win.ShowDialog()
}


# ---- the main window: sidebar, title bar with search, pages, the help inspector and the launch dock ----
$uiWinXaml = @'
<Window xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation" xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml"
        Title="jaxe+" Width="1440" Height="920" MinWidth="1020" MinHeight="660" WindowStartupLocation="Manual"
        UseLayoutRounding="True" SnapsToDevicePixels="True" TextOptions.TextFormattingMode="Ideal"
        FontFamily="Segoe UI Variable Text, Segoe UI" FontSize="13.5"
        Background="{DynamicResource BgBrush}" Foreground="{DynamicResource TextBrush}">
  <WindowChrome.WindowChrome>
    <WindowChrome CaptionHeight="60" ResizeBorderThickness="6" GlassFrameThickness="0" CornerRadius="0" UseAeroCaptionButtons="False"/>
  </WindowChrome.WindowChrome>
  <Grid x:Name="Frame" Background="{DynamicResource BgBrush}">
   <Grid x:Name="Root">
    <Grid.ColumnDefinitions><ColumnDefinition Width="228"/><ColumnDefinition Width="*"/></Grid.ColumnDefinitions>
    <Grid.RowDefinitions><RowDefinition Height="60"/><RowDefinition Height="*"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>

    <!-- sidebar -->
    <Border Grid.RowSpan="3" Background="{DynamicResource SideBrush}" BorderBrush="{DynamicResource LineBrush}" BorderThickness="0,0,1,0">
      <DockPanel LastChildFill="True">
        <StackPanel DockPanel.Dock="Top" Orientation="Horizontal" Margin="26,15,0,22" Height="32">
          <Border Width="32" Height="32" CornerRadius="10" Background="{DynamicResource AccentFaintBrush}" BorderBrush="{DynamicResource AccentGradBrush}" BorderThickness="1.5">
            <TextBlock Text="j" FontFamily="{StaticResource Display}" FontWeight="Bold" FontSize="20" Foreground="{DynamicResource AccentBrush}" HorizontalAlignment="Center" VerticalAlignment="Center" Margin="0,-4,0,0"/>
          </Border>
          <TextBlock Text="jaxe" FontFamily="{StaticResource Display}" FontSize="22" FontWeight="SemiBold" Margin="12,0,0,0" VerticalAlignment="Center" Foreground="{DynamicResource TextBrush}"/>
          <TextBlock Text="+" FontFamily="{StaticResource Display}" FontSize="15" FontWeight="Bold" Margin="2,2,0,0" VerticalAlignment="Top" Foreground="{DynamicResource AccentBrush}"/>
        </StackPanel>
        <Border DockPanel.Dock="Bottom" Padding="24,12,12,14" BorderBrush="{DynamicResource LineBrush}" BorderThickness="0,1,0,0">
          <Grid>
            <Grid.ColumnDefinitions><ColumnDefinition/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
            <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>
            <Button x:Name="VersionsBtn" Style="{StaticResource BtnGhost}" HorizontalContentAlignment="Left" Padding="10,6" Margin="-10,0,6,0" MinHeight="36">
              <StackPanel>
                <StackPanel Orientation="Horizontal">
                  <TextBlock x:Name="VerLabel" Text="Version" FontSize="11.5" Foreground="{DynamicResource FaintBrush}"/>
                  <TextBlock Text="&#xE70D;" FontFamily="{StaticResource Icons}" FontSize="10" VerticalAlignment="Center" Margin="6,0,0,0" Foreground="{DynamicResource AccentBrush}"/>
                </StackPanel>
                <TextBlock x:Name="VerText" FontSize="12.5" Margin="0,1,0,0" Foreground="{DynamicResource MutedBrush}" FontFamily="{StaticResource Mono}"/>
              </StackPanel>
            </Button>
            <Button x:Name="UpdBtn" Grid.Column="1" Style="{StaticResource BtnGhost}" MinHeight="32" Padding="9,0" VerticalAlignment="Center">
              <TextBlock Text="&#xE895;" FontFamily="{StaticResource Icons}" FontSize="13"/>
            </Button>
            <Button x:Name="FluxerBtn" Grid.Row="1" Grid.ColumnSpan="2" Style="{StaticResource BtnGhost}" HorizontalContentAlignment="Left" Padding="10,6" MinHeight="32" Margin="-10,6,0,0">
              <StackPanel Orientation="Horizontal">
                <TextBlock Text="&#xE8BD;" FontFamily="{StaticResource Icons}" FontSize="13" VerticalAlignment="Center" Foreground="{DynamicResource AccentBrush}"/>
                <TextBlock x:Name="FluxerText" Text="Fluxer server" FontSize="12.5" Margin="8,0,0,0" VerticalAlignment="Center" Foreground="{DynamicResource MutedBrush}"/>
              </StackPanel>
            </Button>
          </Grid>
        </Border>
        <Grid><Canvas IsHitTestVisible="False"/><StackPanel x:Name="NavHost" Margin="0,0,0,0"/></Grid>
      </DockPanel>
    </Border>

    <!-- title bar: search and the window buttons -->
    <Grid Grid.Column="1" Grid.Row="0">
      <Border x:Name="SearchBox" WindowChrome.IsHitTestVisibleInChrome="True" Width="460" Height="40" HorizontalAlignment="Left" VerticalAlignment="Center" Margin="44,6,0,0"
              CornerRadius="7" Background="{DynamicResource SurfaceBrush}" BorderBrush="{DynamicResource LineBrush}" BorderThickness="1">
        <Grid>
          <Grid.ColumnDefinitions><ColumnDefinition Width="42"/><ColumnDefinition/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
          <TextBlock Text="&#xE721;" FontFamily="{StaticResource Icons}" FontSize="14" Foreground="{DynamicResource MutedBrush}" HorizontalAlignment="Center" VerticalAlignment="Center"/>
          <TextBlock x:Name="SearchPh" Grid.Column="1" Text="Search settings, tools and fixes..." FontSize="13.5" Foreground="{DynamicResource FaintBrush}" VerticalAlignment="Center" IsHitTestVisible="False"/>
          <TextBox x:Name="SearchText" Grid.Column="1" Style="{StaticResource BareText}"/>
          <Border x:Name="SearchKey" Grid.Column="2" Style="{StaticResource Keycap}" Margin="0,0,10,0">
            <TextBlock Text="Ctrl F" FontSize="11" FontWeight="SemiBold" FontFamily="{StaticResource Mono}" Foreground="{DynamicResource MutedBrush}"/>
          </Border>
          <Button x:Name="SearchClear" Grid.Column="2" Style="{StaticResource BtnGhost}" MinHeight="30" Padding="10,0" Margin="0,0,4,0" Visibility="Collapsed">
            <TextBlock Text="&#xE711;" FontFamily="{StaticResource Icons}" FontSize="11"/>
          </Button>
        </Grid>
      </Border>
      <StackPanel Orientation="Horizontal" HorizontalAlignment="Right" VerticalAlignment="Top" WindowChrome.IsHitTestVisibleInChrome="True">
        <Button x:Name="BtnMin" Style="{StaticResource WinBtn}" Content="&#xE921;"/>
        <Button x:Name="BtnMax" Style="{StaticResource WinBtn}" Content="&#xE922;"/>
        <Button x:Name="BtnClose" Style="{StaticResource WinClose}" Content="&#xE8BB;"/>
      </StackPanel>
    </Grid>

    <!-- pages and the inspector -->
    <Grid x:Name="Body" Grid.Column="1" Grid.Row="1">
      <Grid.ColumnDefinitions><ColumnDefinition Width="*"/><ColumnDefinition x:Name="InspCol" Width="360"/></Grid.ColumnDefinitions>
      <ScrollViewer x:Name="Scroll" Grid.ColumnSpan="2" VerticalScrollBarVisibility="Auto" HorizontalScrollBarVisibility="Disabled" Focusable="False" PanningMode="VerticalOnly">
        <ScrollViewer.OpacityMask>
          <LinearGradientBrush StartPoint="0,0" EndPoint="0,1">
            <GradientStop Color="Black" Offset="0"/><GradientStop Color="Black" Offset="0.96"/><GradientStop Color="Transparent" Offset="1"/>
          </LinearGradientBrush>
        </ScrollViewer.OpacityMask>
        <StackPanel x:Name="PagesHost" Margin="44,14,34,24" MaxWidth="1120"/>
      </ScrollViewer>
      <Border x:Name="Insp" Grid.Column="1" Margin="0,14,26,22" CornerRadius="10" Background="{DynamicResource SurfaceBrush}" BorderBrush="{DynamicResource LineBrush}" BorderThickness="1">
        <ScrollViewer VerticalScrollBarVisibility="Auto" Focusable="False">
          <StackPanel x:Name="InspBody" Margin="26,24,24,24"/>
        </ScrollViewer>
      </Border>
      <Border x:Name="Toast" Grid.ColumnSpan="2" HorizontalAlignment="Center" VerticalAlignment="Bottom" Margin="0,0,0,18" Padding="16,11,20,11" CornerRadius="8"
              Background="{DynamicResource Surface2Brush}" BorderBrush="{DynamicResource Line2Brush}" BorderThickness="1" Visibility="Collapsed" IsHitTestVisible="False">
        <Border.Effect><DropShadowEffect BlurRadius="26" ShadowDepth="8" Direction="270" Opacity="0.45" Color="Black"/></Border.Effect>
        <StackPanel Orientation="Horizontal">
          <Border Width="24" Height="24" CornerRadius="12" Background="{DynamicResource AccentFillBrush}" Margin="0,0,12,0">
            <TextBlock x:Name="ToastGlyph" Text="&#xE73E;" FontFamily="{StaticResource Icons}" FontSize="11" Foreground="{DynamicResource AccentFgBrush}" HorizontalAlignment="Center" VerticalAlignment="Center"/>
          </Border>
          <TextBlock x:Name="ToastText" FontSize="13.5" FontWeight="SemiBold" VerticalAlignment="Center" Foreground="{DynamicResource TextBrush}"/>
        </StackPanel>
      </Border>
      <Grid x:Name="Busy" Grid.ColumnSpan="2" Visibility="Collapsed">
        <Rectangle Fill="{DynamicResource BgBrush}" Opacity="0.78"/>
        <Border HorizontalAlignment="Center" VerticalAlignment="Center" CornerRadius="10" Padding="28,22,34,22" Background="{DynamicResource SurfaceBrush}" BorderBrush="{DynamicResource Line2Brush}" BorderThickness="1">
          <StackPanel Orientation="Horizontal">
            <Grid Width="34" Height="34">
              <Ellipse Stroke="{DynamicResource Surface3Brush}" StrokeThickness="3.5"/>
              <Ellipse x:Name="Spin" Stroke="{DynamicResource AccentBrush}" StrokeThickness="3.5" StrokeDashArray="7 30" StrokeDashCap="Round" RenderTransformOrigin="0.5,0.5">
                <Ellipse.RenderTransform><RotateTransform x:Name="SpinRot"/></Ellipse.RenderTransform>
              </Ellipse>
            </Grid>
            <StackPanel Margin="18,0,0,0" VerticalAlignment="Center">
              <TextBlock x:Name="BusyTitle" Text="Working..." FontSize="15" FontWeight="SemiBold" Foreground="{DynamicResource TextBrush}"/>
              <TextBlock x:Name="BusySub" Text="Getting files ready. This can take a moment." FontSize="12.5" Margin="0,3,0,0" Foreground="{DynamicResource MutedBrush}"/>
            </StackPanel>
          </StackPanel>
        </Border>
      </Grid>
    </Grid>

    <!-- launch dock -->
    <Border x:Name="Dock" Grid.Column="1" Grid.Row="2" Margin="26,16,26,22" CornerRadius="20" Background="{DynamicResource SurfaceBrush}" BorderBrush="{DynamicResource LineBrush}" BorderThickness="1" Padding="18,12,12,12">
      <Grid>
        <Grid.ColumnDefinitions><ColumnDefinition Width="Auto"/><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
        <Grid.RowDefinitions><RowDefinition Height="Auto"/><RowDefinition Height="Auto"/></Grid.RowDefinitions>
        <Grid x:Name="CompileBar" Grid.Row="1" Grid.ColumnSpan="4" Margin="2,14,0,4" Visibility="Collapsed">
          <Grid.RowDefinitions><RowDefinition/><RowDefinition/></Grid.RowDefinitions>
          <Grid.ColumnDefinitions><ColumnDefinition Width="Auto"/><ColumnDefinition Width="*"/><ColumnDefinition Width="Auto"/></Grid.ColumnDefinitions>
          <TextBlock x:Name="CompileTitle" Text="Compiling shaders" FontSize="13" FontWeight="SemiBold" Foreground="{DynamicResource TextBrush}"/>
          <TextBlock x:Name="CompileSub" Grid.Column="1" Margin="12,0,20,0" FontSize="13" TextTrimming="CharacterEllipsis" Foreground="{DynamicResource MutedBrush}"/>
          <TextBlock x:Name="CompileNote" Grid.Column="2" FontSize="13" Foreground="{DynamicResource MutedBrush}"/>
          <Grid Grid.Row="1" Grid.ColumnSpan="3" Height="5" Margin="0,9,0,0">
            <Grid.ColumnDefinitions><ColumnDefinition x:Name="CompileDone" Width="0*"/><ColumnDefinition x:Name="CompileLeft" Width="*"/></Grid.ColumnDefinitions>
            <Border Grid.ColumnSpan="2" CornerRadius="2.5" Background="{DynamicResource Surface3Brush}"/>
            <Border CornerRadius="2.5" Background="{DynamicResource AccentBrush}"/>
          </Grid>
        </Grid>
        <Border x:Name="DockIcon" Width="46" Height="46" CornerRadius="8" VerticalAlignment="Center" Background="{DynamicResource GoodSoftBrush}" Cursor="Hand">
          <TextBlock x:Name="DockGlyph" Text="&#xE73E;" FontFamily="{StaticResource Icons}" FontSize="18" Foreground="{DynamicResource GoodBrush}" HorizontalAlignment="Center" VerticalAlignment="Center"/>
        </Border>
        <StackPanel Grid.Column="1" Margin="16,0,22,0" VerticalAlignment="Center">
          <StackPanel Orientation="Horizontal">
            <TextBlock x:Name="DockEyebrow" Text="LAUNCH WITH" FontSize="11" FontWeight="Bold" VerticalAlignment="Center" Foreground="{DynamicResource FaintBrush}"/>
            <Border x:Name="TweakChip" Margin="10,0,0,0" CornerRadius="5" Padding="8,1,8,2" Background="{DynamicResource AccentSoftBrush}" Visibility="Collapsed" Cursor="Hand">
              <TextBlock x:Name="TweakText" FontSize="11" FontWeight="SemiBold" Foreground="{DynamicResource AccentBrush}"/>
            </Border>
          </StackPanel>
          <TextBlock x:Name="DockSummary" Margin="0,5,0,0" TextWrapping="Wrap" MaxHeight="40" TextTrimming="CharacterEllipsis" FontSize="13.5" Foreground="{DynamicResource MutedBrush}"/>
        </StackPanel>
        <CheckBox x:Name="CheckOnPlay" Grid.Column="2" Style="{StaticResource Check}" Margin="0,0,20,0" VerticalAlignment="Center">
          <TextBlock x:Name="CheckOnPlayLabel" Text="Check for updates" Foreground="{DynamicResource TextBrush}" FontSize="13" VerticalAlignment="Center"/>
        </CheckBox>
        <Button x:Name="PlayBtn" Grid.Column="3" Style="{StaticResource PlayBtn}">
          <StackPanel Orientation="Horizontal">
            <TextBlock x:Name="PlayGlyph" Text="&#xE768;" FontFamily="{StaticResource Icons}" FontSize="17" VerticalAlignment="Center" Margin="0,1,14,0"/>
            <TextBlock x:Name="PlayText" Text="PLAY" FontFamily="{StaticResource Display}" FontSize="19" FontWeight="Bold" VerticalAlignment="Center"/>
            <Grid x:Name="PlayKey" Margin="16,0,0,0" VerticalAlignment="Center">
              <Border CornerRadius="6" Background="{DynamicResource AccentFgBrush}" Opacity="0.16"/>
              <TextBlock Text="F5" FontFamily="{StaticResource Mono}" FontSize="11" FontWeight="Bold" Margin="7,2"/>
            </Grid>
          </StackPanel>
        </Button>
      </Grid>
    </Border>
   </Grid>
  </Grid>
</Window>
'@
$script:uiWin = [Windows.Markup.XamlReader]::Parse($uiWinXaml)
foreach ($nm in 'Frame', 'Root', 'NavHost', 'VerLabel', 'VerText', 'VersionsBtn', 'UpdBtn', 'FluxerBtn', 'FluxerText', 'SearchBox', 'SearchPh', 'SearchText', 'SearchKey', 'SearchClear', 'BtnMin', 'BtnMax', 'BtnClose',
    'Body', 'InspCol', 'Scroll', 'PagesHost', 'Insp', 'InspBody', 'Toast', 'ToastGlyph', 'ToastText', 'Busy', 'SpinRot', 'BusyTitle', 'BusySub',
    'Dock', 'DockIcon', 'DockGlyph', 'DockEyebrow', 'TweakChip', 'TweakText', 'DockSummary', 'CheckOnPlay', 'CheckOnPlayLabel', 'PlayBtn', 'PlayGlyph', 'PlayText', 'PlayKey',
    'CompileBar', 'CompileTitle', 'CompileSub', 'CompileNote', 'CompileDone', 'CompileLeft') {
    Set-Variable -Name ('ui' + $nm) -Scope Script -Value $script:uiWin.FindName($nm)
}
$f = $script:uiWin
$script:uiWin.Title = "jaxe+ $Version".Trim()
$uiVerText.Text = $(if ($Version) { $Version } else { 'unknown' })
Reg-T $uiVerLabel 'ui.version' 'Version' '' 'Text' { param($v) $v.Substring(0, 1).ToUpper() + $v.Substring(1).ToLower() }
Reg-T $uiVersionsBtn 'tool.Switch Version' 'Switch Version' '' 'ToolTip'
$uiVersionsBtn.Add_Click({ Show-ReleaseSelector })
Reg-T $uiUpdBtn 'tool.Check Updates' 'Check Updates' '' 'ToolTip'
$uiUpdBtn.Add_Click({ Check-Update })
Reg-T $uiFluxerText 'ui.fluxerServer' 'Fluxer server'
Reg-T $uiFluxerBtn 'tool.Join the Fluxer server' 'Join the Fluxer server' '' 'ToolTip'
$uiFluxerBtn.Add_Click({ try { Start-Process -FilePath $FluxerUrl -ErrorAction Stop } catch { } })
$ico = Join-Path $Root 'jaxe.ico'
$script:uiIcon = $null
# Read into memory and decoded at once: made from the file's path, the icon kept jaxe.ico open while the launcher ran,
# and an update could not replace it ("being used by another process").
if (Test-Path -LiteralPath $ico) {
    try {
        $icoStream = New-Object IO.MemoryStream(, [IO.File]::ReadAllBytes($ico))
        $script:uiIcon = [Windows.Media.Imaging.BitmapFrame]::Create($icoStream, [Windows.Media.Imaging.BitmapCreateOptions]::None, [Windows.Media.Imaging.BitmapCacheOption]::OnLoad)
        $script:uiWin.Icon = $script:uiIcon
    } catch { }
}

# The logic turns the Play button and the window's wait cursor on and off while it works (Invoke-Background):
# the same two properties here, on the new Play button and on the window (with a "working" card over the pages).
$play = $uiPlayBtn
$play | Add-Member -MemberType ScriptProperty -Name Enabled -Value { $this.IsEnabled } -SecondValue { param($v) $this.IsEnabled = [bool]$v }
$script:uiWin | Add-Member -MemberType ScriptProperty -Name UseWaitCursor -Value { [bool]$script:uiBusyOn } -SecondValue { param($v) Set-UiBusy ([bool]$v) }
$script:uiBusyOn = $false
function Set-UiBusy([bool]$on, [string]$title = '', $sub = $null) {
    $script:uiBusyOn = $on
    if ($on) {
        $uiBusyTitle.Text = $(if ($title) { $title } else { TL 'ui.busy' 'Working...' })
        $uiBusySub.Text = $(if ($null -ne $sub) { [string]$sub } else { TL 'ui.busySub' 'Getting files ready. This can take a moment.' })
        $uiBusySub.Visibility = $(if ($uiBusySub.Text) { 'Visible' } else { 'Collapsed' })
        $uiBusy.Visibility = 'Visible'
        $a = New-Object Windows.Media.Animation.DoubleAnimation -ArgumentList 0.0, 360.0, (New-Object Windows.Duration ([TimeSpan]::FromSeconds(0.9)))
        $a.RepeatBehavior = [Windows.Media.Animation.RepeatBehavior]::Forever
        $uiSpinRot.BeginAnimation([Windows.Media.RotateTransform]::AngleProperty, $a)
        [Windows.Input.Mouse]::OverrideCursor = [Windows.Input.Cursors]::AppStarting
    } else {
        $uiBusy.Visibility = 'Collapsed'
        $uiSpinRot.BeginAnimation([Windows.Media.RotateTransform]::AngleProperty, $null)
        [Windows.Input.Mouse]::OverrideCursor = $null
    }
}
# Paints the window now (for a message shown before a long step on this thread).
function Update-UiNow { try { $script:uiWin.Dispatcher.Invoke([Action] { }, [Windows.Threading.DispatcherPriority]::Background) } catch { } }

# Glow under Play in the accent colour.
Reg-T $uiCheckOnPlayLabel 'tool.Check Updates' $null '' 'Text' { param($v) if ($v -eq 'Check Updates') { 'Check for updates' } else { $v } }
Reg-T $uiCheckOnPlay 'ui.checkOnPlayTip' 'Check for a newer Jaxe release every time you press Play. Ask before installing.' '' 'ToolTip'
$uiCheckOnPlay.Add_Click({
    $s.CheckUpdatesOnPlay = if ($uiCheckOnPlay.IsChecked) { 'On' } else { 'Off' }
    Save-Settings $s
})
Reg-T $uiPlayText 'btn.play' $null '' 'Text' { param($v) ($v -replace ('\s*[-' + [char]0x2013 + ']\s*F5\s*$'), '').Trim().ToUpper() }
Reg-T $uiDockEyebrow 'footer.launchWith'
Reg-T $uiCompileTitle 'ui.compileTitle' 'Compiling shaders'
Reg-T $uiCompileNote 'ui.compileNote' 'Settings you change now apply to the next launch.'
Reg-T $uiSearchPh 'search.placeholder'

# Window buttons; when maximized the frame stays inside the screen.
$uiBtnMin.Add_Click({ $script:uiWin.WindowState = 'Minimized' })
$uiBtnMax.Add_Click({ $script:uiWin.WindowState = $(if ($script:uiWin.WindowState -eq 'Maximized') { 'Normal' } else { 'Maximized' }) })
$uiBtnClose.Add_Click({ $script:uiWin.Close() })
$script:uiWin.Add_StateChanged({
    $mx = ($script:uiWin.WindowState -eq 'Maximized')
    $uiBtnMax.Content = [string][char]$(if ($mx) { 0xE923 } else { 0xE922 })
    if ($mx) {
        # A maximized window overhangs the screen by its frame thickness on every side.
        $nc = [Windows.SystemParameters]::WindowNonClientFrameThickness
        $uiFrame.Margin = New-Object Windows.Thickness ([math]::Max(7, $nc.Left))
    } else { $uiFrame.Margin = New-Object Windows.Thickness 0 }
})
$script:uiWin.Add_SourceInitialized({
    try {
        $h = (New-Object Windows.Interop.WindowInteropHelper $script:uiWin).Handle
        $v = 2; [void][jaxeUi.Native]::DwmSetWindowAttribute($h, 33, [ref]$v, 4)   # rounded corners (Windows 11)
        Set-UiFrameTheme
        $script:themeHook = [Windows.Interop.HwndSourceHook]{
            param($hwnd, $msg, $wParam, $lParam, $handled)
            if ($msg -eq 0x001A -and $script:CurTheme -eq 'Windows') {
                [void]$script:uiWin.Dispatcher.BeginInvoke([Action]{ Update-WindowsTheme })
            }
            return [IntPtr]::Zero
        }
        [Windows.Interop.HwndSource]::FromHwnd($h).AddHook($script:themeHook)
    } catch { }
})

# ---- toast: a short note at the bottom of the pages ----
$script:uiToastTimer = New-Object Windows.Threading.DispatcherTimer
$script:uiToastTimer.Interval = [TimeSpan]::FromSeconds(3.4)
$script:uiToastTimer.Add_Tick({
    $script:uiToastTimer.Stop()
    $a = New-Object Windows.Media.Animation.DoubleAnimation -ArgumentList 0.0, (New-Object Windows.Duration ([TimeSpan]::FromMilliseconds(220)))
    $a.Add_Completed({ $uiToast.Visibility = 'Collapsed' })
    $uiToast.BeginAnimation([Windows.UIElement]::OpacityProperty, $a)
})
function Show-Toast([string]$text, [string]$glyph = 'E73E') {
    $uiToastText.Text = $text
    $uiToastGlyph.Text = [string][char][Convert]::ToInt32($glyph, 16)
    $uiToast.Visibility = 'Visible'
    $tt = New-Object Windows.Media.TranslateTransform 0, 12
    $uiToast.RenderTransform = $tt
    $d = New-Object Windows.Duration ([TimeSpan]::FromMilliseconds(240))
    $e = New-Object Windows.Media.Animation.CubicEase; $e.EasingMode = 'EaseOut'
    $a1 = New-Object Windows.Media.Animation.DoubleAnimation -ArgumentList 0.0, 1.0, $d; $a1.EasingFunction = $e
    $a2 = New-Object Windows.Media.Animation.DoubleAnimation -ArgumentList 12.0, 0.0, $d; $a2.EasingFunction = $e
    $uiToast.BeginAnimation([Windows.UIElement]::OpacityProperty, $a1)
    $tt.BeginAnimation([Windows.Media.TranslateTransform]::YProperty, $a2)
    $script:uiToastTimer.Stop(); $script:uiToastTimer.Start()
}
. "$PSScriptRoot\launcher\navigation.ps1"

# ---- sections and setting rows ----
function New-UiSection($pg, [string]$title) {
    $wrap = New-Stack; $wrap.Margin = '0,0,0,26'
    $h = New-Eyebrow (TL ('sec.' + $title) $title)
    Reg-T $h ('sec.' + $title) $title '' 'Text' { param($v) $v.ToUpper() }
    $card = New-Card '0'
    $rows = New-Stack
    $card.Child = $rows
    [void](Add-Kids $wrap @($h, $card))
    [void]$pg.Body.Children.Add($wrap)
    $sec = [pscustomobject]@{ Page = $pg; Title = $title; Wrap = $wrap; Head = $h; Card = $card; Rows = $rows; Items = (New-Object Collections.ArrayList) }
    [void]$pg.Sections.Add($sec)
    $sec
}
# The short line under a setting's name: the first sentence of its help.
function Update-ShaderOptimizerView($engine) {
    $row = $script:uiRows['ShaderOptimizer']
    if (!$row.Ctl) { return }
    $override = $s.Extra -match '(^|;)\s*JAXE_PROBE_OPT='
    $row.Ctl.IsEnabled = $engine -ne $ExeRx6000 -and !$override
    $row.Hint.Text = if ($engine -eq $ExeRx6000) { TL 'probe.newest' 'Requires the current engine.' }
        elseif ($override) { TL 'probe.override' 'JAXE_PROBE_OPT in Advanced switches controls this setting.' }
        else { Get-HelpHint 'ShaderOptimizer' }
}
function Get-HelpHint([string]$key) {
    if ($key -eq 'FrameGen' -and $s.FrameGen -eq 'NoExcuse-FG (OptiScaler)') { return $help.NoExcuseFg }
    if ($key -eq 'NoExcuseMode') {
        return "$(Get-OptDisplay $key 'Quality') = FSR4+   /   $(Get-OptDisplay $key 'Balanced') = FSR4-   /   $(Get-OptDisplay $key 'Performance') = FSR4- Lite"
    }
    if ($key -eq 'Upscaler' -and $s.Upscaler -eq 'NoExcuse-SR') { return $help.NoExcuseMode }
    if ($key -eq 'Upscaler' -and $s.Upscaler -eq 'FSR 4 INT8 Exact (RX 6000/7000)') { return $help.NativeFsrExact }
    if ($key -eq 'Upscaler' -and $s.Upscaler -eq 'FSR 4 FP8 Exact (RX 9000)') { return $help.Fp8Exact }
    if ($key -eq 'Upscaler' -and $s.Upscaler -eq 'DittoSR (Experimental)') { return $help.DittoSR }
    $h = [string]$help[$key]
    if (-not $h) { return '' }
    $ln = ($h -split "`n")[0].Trim()
    $m = [regex]::Match($ln, '^(.+?[.!?])(\s|$)')
    if ($m.Success -and $m.Groups[1].Value.Length -ge 16) { $ln = $m.Groups[1].Value }
    $ln
}
$script:uiRows = @{}
$boxes = @{}; $choices = @{}; $labels = @{}; $keyPage = @{}
$script:nrOverrides = @{}
. "$PSScriptRoot\launcher\settings-rows.ps1"
# What a value control holds now.
function Get-Val($c) {
    $rec = $script:uiRows[[string]$c.Tag]
    if (-not $rec) { return '' }
    switch ($rec.Kind) {
        'toggle' { if ($c.IsChecked) { return 'On' } else { return 'Off' } }
        'slider' { return [string]$rec.State }
        'swatch' { if ($c.SelectedItem) { return [string]$c.SelectedItem.Tag } else { return [string]$s[$rec.Key] } }
        default {
            if ($null -ne $c.SelectedItem) {
                if ($c.SelectedItem -is [Windows.FrameworkElement] -and $null -ne $c.SelectedItem.Tag) { return [string]$c.SelectedItem.Tag }
                return [string]$c.SelectedItem
            } else { return [string]$s[$rec.Key] }
        }
    }
}
# Puts $s[$key] into its control (a value not in the list: the first one).
function Set-Val($key) {
    $c = $boxes[$key]; $rec = $script:uiRows[$key]
    if (!$rec -or !$choices.ContainsKey($key)) { return }
    $items = $choices[$key]; $v = [string]$s[$key]; if ($key -eq 'Language') { $v = Get-LangLabel $v }
    if ($c -and $key -in 'PackStorage','PackTextures','PackRam','PackApu','PackDsp') {
        $c.IsEnabled = $s.SupportPack -eq 'Custom'
        if (!$c.IsEnabled) {
            $v = if ($s.SupportPack -eq 'Auto' -and $key.Substring(4) -in $script:packSelections) { 'On' } else { 'Off' }
        }
    }
    if ($key -eq 'Resolution' -and $s.Ultrawide -ne 'Off' -and $LinkedUw.Contains("$($s.Ultrawide)")) {
        $v = $s.Ultrawide
    }
    # The engine uses High for this run. Keep the saved pick for leaving Ultra,
    # including when the Detail controls are created after a profile was loaded.
    if ($c -and $key -eq 'D_global_illumination_quality') {
        $locked = $s.D_reflection_quality -eq 'ultra' -and !(Test-OldEngine $hw $s)
        $c.IsEnabled = !$locked
        if ($locked) { $v = 'high' }
    }
    # Search and idle warmup can build a row after the preset was selected.
    if ($c -and $script:nrOverrides -and $script:nrOverrides.ContainsKey($key)) {
        $v = $script:nrOverrides[$key]
        $c.IsEnabled = $key -eq 'AmdNrRuntime'
    }
    if ($c -and $key -eq 'AmdNrRuntime') {
        $c.Items[0].Visibility = if ($s.AmdNrQuickNr -eq 'On') { 'Collapsed' } else { 'Visible' }
    }
    $hit = if ($items -ccontains $v) { $v }
    if ($null -eq $hit) {
        foreach ($item in $items) { if ($item -eq $v) { $hit = $item; break } }
    }
    if ($null -eq $hit) {
        $plain = Remove-Star $v
        foreach ($item in $items) { if ((Remove-Star $item) -eq $plain) { $hit = $item; break } }
    }
    if ($null -eq $hit -and $key -eq 'StreamBudget') {
        if ($v -match '^\d+$') {
            $norm = "$v MB"
            foreach ($item in $items) { if ($item -eq $norm) { $hit = $item; break } }
        }
        if ($null -eq $hit -and $v -match '^(\d+)(?:\s*MB)?$' -and [int]$Matches[1] -gt 0) {
            $hit = "$($Matches[1]) MB"
            $last = [math]::Max(0, $items.Count - 1)
            $choices[$key] = @($items[0..($last - 1)]) + @($hit) + @($items[$last])
            if ($rec.Kind -eq 'combo') {
                $ci = New-Object Windows.Controls.ComboBoxItem; $ci.Tag = $hit; $ci.Content = (Get-OptDisplay $key $hit)
                $c.Items.Insert($last, $ci)
            }
        }
    }
    if ($null -eq $hit) { $hit = $items[0] }
    if (!$c) {
        $s[$key] = if ($key -eq 'Language') { Get-LangKey $hit } elseif ($key -eq 'Console') { Remove-Star $hit } else { $hit }
        return
    }
    $prev = $script:uiSetting; $script:uiSetting = $true
    try {
        switch ($rec.Kind) {
            'toggle' { $c.IsChecked = ([string]$hit -eq 'On') }
            'slider' { Set-SliderState $rec ([string]$hit) }
            'swatch' { foreach ($li in $c.Items) { if ([string]$li.Tag -eq [string]$hit) { $c.SelectedItem = $li } }; $rec.ValText.Text = [string]$hit }
            default {
                $picked = $null
                foreach ($li in $c.Items) {
                    $tv = if ($li -is [Windows.FrameworkElement] -and $null -ne $li.Tag) { [string]$li.Tag } else { [string]$li }
                    if ($tv -eq [string]$hit) { $picked = $li; break }
                }
                if ($null -ne $picked) { $c.SelectedItem = $picked } else { $c.SelectedItem = [string]$hit }
            }
        }
    } finally { $script:uiSetting = $prev }
}
# Every control's value into $s.
function Read-Form {
    foreach ($k in @($boxes.Keys)) {
        # Read-only indicators in Auto and Off must never replace Custom values.
        if (!$boxes[$k].IsEnabled -and $k -in 'D_global_illumination_quality','PackStorage','PackTextures','PackRam','PackApu','PackDsp') { continue }
        if ($k -eq 'Resolution' -and $s.Contains('Ultrawide') -and $LinkedUw) {
            $value = Get-Val $boxes[$k]
            if ($value -and $LinkedUw.Contains("$value") -and $value -ne 'Off') {
                $s.Ultrawide = $value
                continue
            }
            $s.Ultrawide = 'Off'
        }
        # The displayed preset values must never replace saved Custom choices.
        if (!$script:nrOverrides -or !$script:nrOverrides.ContainsKey($k)) { $s[$k] = Get-Val $boxes[$k] }
    }
    if ($s.Contains('Console')) { $s['Console'] = Remove-Star $s['Console'] }   # the star is display-only
    if ($gt) { $s.GameDir = $gt.Text.Trim() }
    if ($xt) { $s.Extra = $xt.Text.Trim() }
    if ($s.Contains('Language')) { $s['Language'] = ([string]$s['Language'] -replace '\s*\([^)]+\)$', '') }
}
# Record continuous edits immediately. Rebuild the summary once the player pauses.
$script:editTimer = New-Object Windows.Threading.DispatcherTimer
$script:editTimer.Interval = [TimeSpan]::FromMilliseconds(90)
$script:editTimer.Add_Tick({ $script:editTimer.Stop(); Show-Tier -FromEdit })
function Invoke-RowChanged([string]$key) {
    if ($script:uiSetting -or -not $script:ready) { return }
    if ($key -eq 'KeroseneChannel' -and (Get-Val $boxes[$key]) -eq 'Latest upstream') {
        $warning = TL 'pkg.menuWarning' 'Play will automatically download and run third-party Kerosene releases. They may be incompatible with Jaxe and use different keyboard and controller shortcuts. Continue?'
        if ((Show-Msg $warning 'YesNo' 'Warning' -DefaultNo) -ne 'Yes') { Set-Val $key; return }
    }
    if ($key -eq 'Theme') {
        $nm = Get-Val $boxes['Theme']
        if ($nm -and $nm -ne $script:CurTheme) { Read-Form; Save-Settings $s; Switch-Theme $nm }
        return
    }
    if ($key -eq 'Language') {
        $lk = Get-LangKey (Get-Val $boxes['Language'])
        if ($lk -ne (Get-LangKey $s.Language)) { Read-Form; Save-Settings $s; Apply-Language }
        return
    }
    if ($key -eq 'Extra' -or $script:uiRows[$key].Kind -eq 'slider') {
        $s[$key] = if ($key -eq 'Extra') { $xt.Text.Trim() } else { $script:uiRows[$key].State }
        if ($script:editTimer) { $script:editTimer.Stop(); $script:editTimer.Start() }
        return
    }
    # A legacy, manually selected runtime can run independently of the quick selector.
    if ($key -eq 'AmdNrQuickNr' -and (Get-Val $boxes[$key]) -eq 'Off') {
        $s.AmdNrRuntime = 'Off'
        $script:uiSetting = $true
        try { Set-Val 'AmdNrRuntime' } finally { $script:uiSetting = $false }
    }
    $s[$key] = Get-Val $boxes[$key]
    # Keep manual choices consistent with Get-Launch. Only an explicit edit
    # resolves a conflict, so opening a saved profile leaves it untouched.
    if ($s.Taa -in 'Native TAA (no upscaler)', 'Off' -and $s.Upscaler -in 'FSR', 'XeSS', 'FSR 4.1.2 Lite (Experimental)', 'DittoSR (Experimental)', 'NoExcuse-SR', 'FSR 4 INT8 Exact (RX 6000/7000)', 'FSR 4 FP8 Exact (RX 9000)') {
        if ($key -eq 'Upscaler') { $s.Taa = 'Default'; Set-Val 'Taa' }
        elseif ($key -eq 'Taa' -and $s.FrameGen -eq 'Off') { $s.Upscaler = 'Off'; Set-Val 'Upscaler' }
    }
    if ($key -eq 'Console') { $s.Console = Remove-Star $s.Console }
    # A search can show just one of the linked frame generation controls.
    if ($key -in 'FrameGen', 'AmdNrFgMode' -and $choices.Contains('FrameGen') -and $choices.Contains('AmdNrFgMode')) {
        $v = [string]$s[$key]
        $other = Get-LinkedFrameGen $key $v
        $ok = if ($key -eq 'FrameGen') { 'AmdNrFgMode' } else { 'FrameGen' }
        if ($s[$ok] -ne $other) {
            $s[$key] = $v; $s[$ok] = $other
            $script:uiSetting = $true
            try { Set-Val $ok } finally { $script:uiSetting = $false }
        }
    }
    if ($key -eq 'AmdNrOtterRR' -and $s.AmdNrOtterRR -eq 'On' -and $s.AmdNrEnabled -ne 'On') {
        $s.AmdNrEnabled = 'On'; Set-Val 'AmdNrEnabled'
    }
    Show-Tier -FromEdit
    if ($script:searchActive -and $key -in 'LensEffects','Engine','Vignette','AmdNrQuickNr','AmdNrQuickPreset','AmdNrEnabled') {
        Update-LensEffectsView
        Update-GlobalSearch $uiSearchText.Text
    }
    # A community mod turned on for the first time is fetched now, after this click has ended.
    if ($ModCatalog.Contains($key) -and $s[$key] -eq 'On' -and !$script:compiling) {
        if (!(Get-AddonVersion $key)) { [void]$script:uiApp.Dispatcher.BeginInvoke([Action[string]]{ param($k) Update-Addon $k }, $key) }
        elseif ($why = Get-AddonBlock $key $s ($s.ModMenu -eq 'On')) { Show-Toast "$($ModCatalog[$key].Name) stays out of the game for now: $why." }
    }
    if ($key -eq 'AmdNrOtterRR' -and $s.AmdNrOtterRR -eq 'On' -and !$script:compiling) {
        if (-not (Test-OtterRR)) {
            Show-Toast 'Downloading OtterRR (30 MB)... please wait.' 'E896'
            if (Get-OtterRR $true) { Show-Toast 'OtterRR installed.' 'E73E' }
            else { Show-Msg 'OtterRR could not be downloaded (offline or hash mismatch). Try again later.' 'OK' 'Warning' | Out-Null }
        }
    }
    if ($key -eq 'FrameGen' -and $s.FrameGen -eq 'NoExcuse-FG (OptiScaler)') {
        Request-NoExcuseFg
        return
    }
    if ($key -in 'AmdNrEnabled', 'AmdNrRuntime', 'AmdNrFgMode', 'FrameGen', 'AmdNrQuickNr', 'AmdNrOtterRR') {
        if ($key -in 'AmdNrEnabled', 'AmdNrQuickNr', 'AmdNrRuntime') { $script:nrSkippedSetup = $null }
        $s = Resolve-AmdNrQuick $s $hw
        $needCore = ($s.AmdNrEnabled -eq 'On' -or $s.FrameGen -match '\(AMD-NR\)$') -and -not (Test-AmdNr)
        $needMochi = ($s.AmdNrEnabled -eq 'On' -and $s.AmdNrRuntime -like 'Mochi*') -and -not (Test-AmdNrMochi)
        $needXessPop = (($s.AmdNrEnabled -eq 'On' -and $s.AmdNrFgMode -like 'XeFG*') -or $s.FrameGen -match '^XeSS [56]x \(AMD-NR\)$') -and -not (Test-Xess)
        if ($needCore -or $needMochi -or $needXessPop) {
            Show-AmdNrDownloadDialog 'One or more required AMD-NR / XeSS packages for your selected option are not installed yet.'
        }
    }
}
# The value a setting goes back to: 'Profile' where it has it, else the launcher's default.
function Get-BaseVal([string]$key) {
    if ($key -eq 'Extra') { return '' }
    if (@($choices[$key]) -contains 'Profile') { return 'Profile' }
    [string]$Defaults[$key]
}


# =============================== Play ===============================
$pPl = New-UiPage 'Play' 'Your PC, the game folder and the profile.' 'E768'
$pPlBody = $pPl.Body

# Setup card: whether the game is ready, its folder and this PC, in one card at the top. Its title stands in for the
# page's heading (hidden here), so the profiles, quick setup and saved setups fit without scrolling.
$pPl | Add-Member -NotePropertyName NoHead -NotePropertyValue $true
$pPl.Head.Visibility = 'Collapsed'
# Text that may be cut short shows all of it as its tooltip (and follows it when the language changes).
function Set-TipFromText($tb) {
    $bnd = New-Object Windows.Data.Binding 'Text'; $bnd.RelativeSource = [Windows.Data.RelativeSource]::Self
    [void]$tb.SetBinding([Windows.FrameworkElement]::ToolTipProperty, $bnd)
}
$uiHero = New-Object Windows.Controls.Border
$uiHero.CornerRadius = 12; $uiHero.BorderThickness = 1; $uiHero.Margin = '0,4,0,20'; $uiHero.ClipToBounds = $true
Res $uiHero 'Background' 'SurfaceBrush'; Res $uiHero 'BorderBrush' 'LineBrush'
$heroG = New-Grid @('*')
$heroIn = New-Grid @('*', 'Auto') @('Auto', 'Auto'); $heroIn.Margin = '28,22,28,22'
$heroL = New-Stack; $heroL.VerticalAlignment = 'Center'; $heroL.Margin = '0,0,28,0'
# Title row: the state chip, the title and, only while no folder is set, the button that picks it.
$heroTop = New-Grid @('Auto', '*', 'Auto')
$uiHeroState = New-Chip 'READY' 'GoodSoftBrush' 'GoodBrush' 'E73E'; $uiHeroState.Margin = '0,0,14,0'; $uiHeroState.VerticalAlignment = 'Center'
$uiHeroTitle = New-Tb '' 26 'TextBrush' 'SemiBold'; $uiHeroTitle.FontFamily = Sty 'Display'; $uiHeroTitle.TextTrimming = 'CharacterEllipsis'; $uiHeroTitle.VerticalAlignment = 'Center'
$uiHeroGo = New-Btn (TL 'ui.choose' 'Choose game folder') 'BtnAccent' 'E8B7'; $uiHeroGo.Margin = '14,0,0,0'; $uiHeroGo.MinHeight = 40; $uiHeroGo.VerticalAlignment = 'Center'
Reg-T $uiHeroGo.Label 'ui.choose' 'Choose game folder'
$uiHeroGo.Add_Click({ Invoke-BrowseGame })
[void]$heroTop.Children.Add($uiHeroState); [void]$heroTop.Children.Add((Set-Cell $uiHeroTitle 1)); [void]$heroTop.Children.Add((Set-Cell $uiHeroGo 2))
$uiHeroSub = New-Tb '' 13.5 'MutedBrush' -Wrap; $uiHeroSub.Margin = '1,8,0,0'
# The game folder: its path, Browse, and the two folders it opens.
$lblGameFolder = New-Tb 'Game folder' 11.5 'FaintBrush' 'Bold'; $lblGameFolder.Margin = '2,18,0,7'
Reg-T $lblGameFolder 'play.gameFolder' $null '' 'Text' { param($v) $v.ToUpper() }
$fRow = New-Grid @('*', 'Auto', 'Auto', 'Auto')
$gt = New-Object Windows.Controls.TextBox; $gt.Text = $s.GameDir; $gt.MinHeight = 38; $gt.FontFamily = Sty 'Mono'; $gt.FontSize = 12.5
$gb = New-Btn 'Browse...' 'Btn' 'E838'; $gb.MinHeight = 38; $gb.Margin = '8,0,0,0'; Reg-T $gb.Label 'play.browse'
$openGame = New-Btn 'Open Game Folder' 'BtnGhost' 'E8B7'; $openGame.Margin = '6,0,0,0'; Reg-T $openGame.Label 'play.openGame'
$openSaves = New-Btn 'Open Saves/Data' 'BtnGhost' 'E74E'; $openSaves.Margin = '2,0,0,0'; Reg-T $openSaves.Label 'play.openSaves'
# Icon only: the text (which follows the language) is the tooltip.
foreach ($ib in @($openGame, $openSaves)) {
    $ib.MinHeight = 38; $ib.MinWidth = 40; $ib.Padding = '11,0'; $ib.Label.Visibility = 'Collapsed'; $ib.Content.Children[0].Margin = '0'; $ib.Content.Children[0].FontSize = 15
    $bnd = New-Object Windows.Data.Binding 'Text'; $bnd.Source = $ib.Label; [void]$ib.SetBinding([Windows.FrameworkElement]::ToolTipProperty, $bnd)
}
[void]$fRow.Children.Add($gt); [void]$fRow.Children.Add((Set-Cell $gb 1)); [void]$fRow.Children.Add((Set-Cell $openGame 2)); [void]$fRow.Children.Add((Set-Cell $openSaves 3))
$fSt = New-Stack 'Horizontal'; $fSt.Margin = '2,10,0,0'
$uiFolderGlyph = New-Glyph 'E73E' 13 'GoodBrush'; $uiFolderGlyph.Margin = '0,0,9,0'
$folderStatus = New-Tb '' 13 'GoodBrush'; $folderStatus.TextTrimming = 'CharacterEllipsis'; Set-TipFromText $folderStatus
[void](Add-Kids $fSt @($uiFolderGlyph, $folderStatus))
[void](Add-Kids $heroL @($heroTop, $uiHeroSub, $lblGameFolder, $fRow, $fSt))
# This PC, on the right.
$heroR = New-Object Windows.Controls.Border; $heroR.CornerRadius = 10; $heroR.Padding = '18,16'; $heroR.Width = 372; $heroR.BorderThickness = 1; $heroR.VerticalAlignment = 'Center'
Res $heroR 'Background' 'Surface2Brush'; Res $heroR 'BorderBrush' 'LineBrush'
$hwS = New-Stack
$hwHead = New-Stack 'Horizontal'
$hwIc = New-Object Windows.Controls.Border; $hwIc.Width = 34; $hwIc.Height = 34; $hwIc.CornerRadius = 6; Res $hwIc 'Background' 'AccentSoftBrush'
$hwIc.Child = New-Glyph 'E7F4' 15 'AccentBrush'; $hwIc.Child.HorizontalAlignment = 'Center'
$hwNm = New-Stack; $hwNm.Margin = '12,0,0,0'; $hwNm.VerticalAlignment = 'Center'
$hwT1 = New-Tb (TL 'ui.thisPc' 'THIS PC') 10.5 'FaintBrush' 'Bold'
Reg-T $hwT1 'ui.thisPc' 'THIS PC' '' 'Text' { param($v) $v.ToUpper() }
$hwT2 = New-Tb '' 14.5 'TextBrush' 'SemiBold'; $hwT2.TextTrimming = 'CharacterEllipsis'; $hwT2.MaxWidth = 280
$hwCpu = New-Tb ([string]$hw.Cpu) 12 'MutedBrush'; $hwCpu.TextTrimming = 'CharacterEllipsis'; $hwCpu.MaxWidth = 280; $hwCpu.Margin = '0,1,0,0'
[void](Add-Kids $hwNm @($hwT1, $hwT2, $hwCpu)); [void](Add-Kids $hwHead @($hwIc, $hwNm))
$hwChips = New-Object Windows.Controls.WrapPanel; $hwChips.Margin = '0,14,0,0'
$genChip = New-Chip '' 'Surface3Brush' 'TextBrush'
$vramChip = New-Chip '' 'Surface3Brush' 'TextBrush'
$hardwareChips = @($genChip, $vramChip)
if ($hw.RamGB) { $hardwareChips += New-Chip "$($hw.RamGB) GB RAM" 'Surface3Brush' 'TextBrush' }
if ($hw.RamNotice) {
    $note = if ($hw.RamNotice -eq 'ram.one') { TL 'ram.one' 'One RAM module detected' } else { TL 'ram.mixed' 'Mixed RAM sizes or speeds' }
    $hardwareChips += New-Chip $note 'Surface3Brush' 'AccentBrush'
}
foreach ($hc in $hardwareChips) {
    $hc.Margin = '0,0,6,6'; $hc.Padding = '8,3'
    [void]$hwChips.Children.Add($hc)
}
$hcThr = New-Chip ((TL 'ui.threads' '{0} threads') -f $hw.Threads) 'Surface3Brush' 'TextBrush'; $hcThr.Margin = '0,0,6,6'; $hcThr.Padding = '8,3'
Reg-T $hcThr.Label 'ui.threads' '{0} threads' '' 'Text' { param($v) $v -f $hw.Threads }
[void]$hwChips.Children.Add($hcThr)
$script:barChip = New-RebarButton
$hwSep = New-Object Windows.Controls.Border; $hwSep.Height = 1; $hwSep.Margin = '0,6,0,10'; Res $hwSep 'Background' 'LineBrush'
$uiCacheLbl = New-Tb '' 12.5 'MutedBrush' -Wrap
[Windows.Controls.ToolTipService]::SetShowDuration($uiCacheLbl, 30000)
# A dedicated CPU/RAM indicator. Graphics compatibility and GPU profiles
# have their own controls, and a texture-only selection never shows this.
$cpuRamBadge = New-Object Windows.Controls.Border
$cpuRamBadge.CornerRadius = 6; $cpuRamBadge.Padding = '10,6'; $cpuRamBadge.Margin = '0,2,0,6'
$cpuRamBadge.Visibility = 'Collapsed'
Res $cpuRamBadge 'Background' 'GoodSoftBrush'
$badgeGrid = New-Grid @('Auto', '*')
$badgeCheck = New-Glyph 'E73E' 14 'GoodBrush'; $badgeCheck.Margin = '0,0,9,0'
$badgeCheck.VerticalAlignment = 'Center'
$badgeLines = New-Stack
$cpuRamTitle = New-Tb '' 12.5 'GoodBrush' 'SemiBold' -Wrap
$cpuRamDetail = New-Tb '' 12 'TextBrush' -Wrap
[void](Add-Kids $badgeLines @($cpuRamTitle, $cpuRamDetail))
[void](Add-Kids $badgeGrid @($badgeCheck, (Set-Cell $badgeLines 1)))
$cpuRamBadge.Child = $badgeGrid
[void](Add-Kids $hwS @($hwHead, $hwChips, $cpuRamBadge, $script:barChip, $hwSep, $uiCacheLbl))
$heroR.Child = $hwS
[void]$heroIn.Children.Add($heroL); [void]$heroIn.Children.Add((Set-Cell $heroR 1))
[void]$heroG.Children.Add($heroIn)
$uiHero.Child = $heroG
[void]$pPlBody.Children.Add($uiHero)

# Derive this display from the resolved launch, including explicit overrides.
# A saved choice or a hardware threshold alone cannot activate the badge.
function Update-CpuRamBadge($hardware, $mode, $selected) {
    $parts = @()
    $reasons = @()
    if ($mode -eq 'Auto') {
        foreach ($feature in 'Storage','Apu','Dsp') {
            if ($feature -in $selected) { $reasons += T "lbl.Pack$feature" }
        }
        if ($reasons.Count) {
            $cores = $hardware.CpuLayout.Cores
            if (!$cores) { $cores = $hardware.CpuLayout.Fast }
            $parts += "CPU ${cores}C / $($hardware.Threads)T"
        }
        if ('ram' -in $selected) {
            $parts += (TL 'pack.ramBadge' 'Low RAM mode ({0} GB)') -f $hardware.RamGB
            $reasons += T 'lbl.PackRam'
        }
    }
    $cpuRamBadge.Visibility = if ($parts.Count) { 'Visible' } else { 'Collapsed' }
    $cpuRamTitle.Text = TL 'pack.autoBadge' 'Legacy support selected automatically'
    $cpuRamDetail.Text = $parts -join '   ·   '
    $cpuRamBadge.ToolTip = $reasons -join [Environment]::NewLine
}
# Narrow windows: the PC card goes under the text.
$uiHero.Add_SizeChanged({
    $narrow = ($this.ActualWidth -lt 900)
    if ($narrow) { [Windows.Controls.Grid]::SetColumn($heroR, 0); [Windows.Controls.Grid]::SetRow($heroR, 1); $heroR.Margin = '0,20,0,0'; $heroR.HorizontalAlignment = 'Stretch'; $heroR.Width = [double]::NaN }
    else { [Windows.Controls.Grid]::SetColumn($heroR, 1); [Windows.Controls.Grid]::SetRow($heroR, 0); $heroR.Margin = '0'; $heroR.Width = 372 }
})

# Read-only jobs never block navigation. Only their completion callbacks touch WPF.
$script:uiReads = @{}
$script:readTimer = New-Object Windows.Threading.DispatcherTimer
$script:readTimer.Interval = [TimeSpan]::FromMilliseconds(100)
function Start-UiRead($name, [scriptblock]$work, [object[]]$workArgs, [scriptblock]$done, [switch]$Refresh) {
    if ($script:closing) { return }
    if ($script:uiReads.ContainsKey($name)) {
        # A newer session or cache folder can supersede an unfinished scan.
        if ($Refresh) { $script:uiReads[$name].Next = $PSBoundParameters }
        return
    }
    $ps = [powershell]::Create()
    try {
        [void]$ps.AddScript($work)
        foreach ($arg in $workArgs) { [void]$ps.AddArgument($arg) }
        $script:uiReads[$name] = @{ Ps = $ps; Async = $ps.BeginInvoke(); Done = $done }
        $script:readTimer.Start()
    } catch { $ps.Dispose(); Write-LauncherDiagnostic $name $_; & $done $null }
}
$script:readTimer.Add_Tick({
    foreach ($name in @($script:uiReads.Keys)) {
        $job = $script:uiReads[$name]
        if (!$job.Async.IsCompleted) { continue }
        $script:uiReads.Remove($name)
        try { $result = @($job.Ps.EndInvoke($job.Async))[-1] } catch { Write-LauncherDiagnostic $name $_; $result = $null }
        finally { $job.Ps.Dispose() }
        if ($script:closing) { continue }
        if ($job.Next) { $next = $job.Next; Start-UiRead @next }
        else { & $job.Done $result }
    }
    if (!$script:uiReads.Count) { $script:readTimer.Stop() }
})
function Format-CacheSize([long]$bytes) {
    if ($bytes -ge 1GB) { return '{0:0.##} GiB' -f ($bytes / 1GB) }
    if ($bytes -ge 1MB) { return '{0:0.##} MiB' -f ($bytes / 1MB) }
    if ($bytes -ge 1KB) { return '{0:0.##} KiB' -f ($bytes / 1KB) }
    "$bytes B"
}
$script:cacheSizes = $null; $script:cacheStamp = $null
$script:modFiles = @{ Dll = 0; Luau = 0 }
function Set-StatusLine {
    $dll = if ($s.Mods -eq 'Off') { 0 } else { $script:modFiles.Dll }
    $lua = if ($s.ModMenu -eq 'On') { $script:modFiles.Luau } else { 0 }
    $off = @()
    if ($s.Mods -eq 'Off') { $off += (TL 'ui.statusModsOff' 'mods folder off') }
    if ($s.ModMenu -ne 'On') { $off += (TL 'ui.statusMenuOff' 'mod menu off') }
    $tail = if ($off.Count) { '  (' + ($off -join ', ') + ')' } else { '' }
    $sizes = $script:cacheSizes
    $total = TL 'ui.cacheTotal' 'Cache total  {0}'
    if ($sizes) {
        $shaders = (TL 'ui.cacheShaders' 'Shaders  {0}') -f (Format-CacheSize $sizes.Shaders)
        $summary = ($total -f (Format-CacheSize $sizes.Total)) + "   $([char]0xB7)   $shaders  $([char]0x24D8)"
        $details = TL 'ui.cacheDetails' "Pipelines  {0}`nDecoded game data (dstorage)  {1}`nOther files  {2}`n`nYou can keep this cache when updating."
        $uiCacheLbl.ToolTip = "$shaders`n" + ($details -f (Format-CacheSize $sizes.Pipelines),
            (Format-CacheSize $sizes.DStorage), (Format-CacheSize $sizes.Other))
    } else {
        $state = if ($script:cacheStamp) { TL 'ui.unknown' 'unknown' } else { TL 'ui.cacheMeasuring' 'measuring...' }
        $summary = $total -f $state
        $uiCacheLbl.ToolTip = $null
    }
    $uiCacheLbl.Text = (TL 'ui.statusLine' "{0}`nActive mods  {1}  ({2} in mods\, {3} scripts){4}") -f $summary, ($dll + $lua), $dll, $lua, $tail
    if ($script:ActiveIdentity -and $script:ActiveIdentity -ne 'default') {
        $uiCacheLbl.Text += "`n" + (TL 'tool.Save Profiles' 'Save Profiles') + "  $script:IdentityName"
    }
}
# Count both kinds of mods once per scan. Apply the current toggles when displaying the counts.
function Update-Status($force) {
    if (-not $force -and $script:cacheStamp -and ((Get-Date) - $script:cacheStamp).TotalSeconds -lt 20) { return }
    if ($force -and $script:cacheStamp) {
        # Moving or resetting the cache invalidates the previous folder's breakdown.
        $script:cacheSizes = $null; $script:cacheStamp = $null
        Set-StatusLine
    }
    Start-UiRead 'status' {
        param($dir, $root, $bin)
        $sizes = @{ Shaders = 0L; Pipelines = 0L; DStorage = 0L; Other = 0L }
        try {
            if ([IO.Directory]::Exists($dir)) {
                # Classify once per top-level folder, keeping the per-file work to a length sum.
                foreach ($item in [IO.DirectoryInfo]::new($dir).EnumerateFileSystemInfos()) {
                    if ($item -is [IO.FileInfo]) { $sizes.Other += $item.Length; continue }
                    $key = if ($sizes.ContainsKey($item.Name)) { $item.Name } else { 'Other' }
                    $bytes = 0L
                    foreach ($fi in $item.EnumerateFiles('*', 'AllDirectories')) { $bytes += $fi.Length }
                    $sizes[$key] += $bytes
                }
            }
            $sizes.Total = $sizes.Shaders + $sizes.Pipelines + $sizes.DStorage + $sizes.Other
        } catch { $sizes = $null }
        $dll = @(Get-ChildItem -LiteralPath (Join-Path $root 'mods') -File -ErrorAction SilentlyContinue | Where-Object { $_.Extension -in '.dll', '.asi' }).Count
        $lua = @(Get-ChildItem -LiteralPath (Join-Path $bin 'scripts') -Recurse -File -Filter '*.luau' -ErrorAction SilentlyContinue).Count
        @{ Sizes = $sizes; Dll = $dll; Luau = $lua }
    } @($Cache, $Root, $Bin) {
        param($scan)
        $script:cacheSizes = $scan.Sizes
        if ($scan) { $script:modFiles = $scan }
        $script:cacheStamp = Get-Date
        Set-StatusLine
    } -Refresh:$([bool]$force)
}

function Invoke-BrowseGame {
    $start = $gt.Text.Trim(); if (-not [IO.Directory]::Exists($start)) { $start = Split-Path $Root }
    $p = Select-Folder (TL 'ui.pickGame' "Pick the game's folder (the one with MicrosoftGame.Config)") $start
    if ($p) { $gt.Text = $p; Read-Form; Save-Settings $s }
}
$gb.Add_Click({ Invoke-BrowseGame })
$openGame.Add_Click({
    Read-Form
    $dir = $s.GameDir
    if ($dir -and [IO.Directory]::Exists($dir)) { Start-Process -FilePath $dir }
    else { Show-Msg 'Pick the game folder first (Browse...).' 'OK' 'Warning' | Out-Null }
})
$openSaves.Add_Click({
    Read-Form
    if (-not (Set-Title $s.GameDir) -or -not $TitleId) { Show-Msg 'Pick the game folder first (Browse...).' 'OK' 'Warning' | Out-Null; return }
    $dir = Join-Path $DataRoot "$TitleId"
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) { Show-Msg "There is no save or data folder yet ($dir). The game makes it the first time it runs." | Out-Null; return }
    Start-Process -FilePath $dir
})
$script:uiFolderOk = $false
function Update-Folder {
    $t = Read-TitleInfo $gt.Text.Trim()
    $script:uiFolderOk = [bool]$t
    if ($t) {
        $folderStatus.Text = (TL 'ui.folderFound' 'Found: {0}   (title ID {1})') -f $t.Exe, $t.TitleId
        Res $folderStatus 'Foreground' 'GoodBrush'; Res $uiFolderGlyph 'Foreground' 'GoodBrush'; $uiFolderGlyph.Text = [string][char]0xE73E
        $uiHeroTitle.Text = TL 'ui.ready' 'Ready to play'
        $uiHeroSub.Text = (TL 'ui.readySub' '{0} is set up. Pick a profile below, fine-tune anything you like, then press Play.') -f $t.Exe
        $uiHeroState.Label.Text = (TL 'ui.readyChip' 'READY'); Res $uiHeroState 'Background' 'GoodSoftBrush'; Res $uiHeroState.Label 'Foreground' 'GoodBrush'
        $uiHeroState.Child.Children[0].Text = [string][char]0xE73E; Res $uiHeroState.Child.Children[0] 'Foreground' 'GoodBrush'
        $uiHeroGo.Visibility = 'Collapsed'
    } else {
        $folderStatus.Text = TL 'ui.folderMissing' "Cannot read MicrosoftGame.Config in this folder. Reconnect the drive or pick the folder with the game files."
        Res $folderStatus 'Foreground' 'WarnBrush'; Res $uiFolderGlyph 'Foreground' 'WarnBrush'; $uiFolderGlyph.Text = [string][char]0xE7BA
        $uiHeroTitle.Text = TL 'ui.setup' 'Choose your game folder'
        $uiHeroSub.Text = TL 'ui.setupSub' "Point jaxe at your own copy of the game: the folder that holds MicrosoftGame.Config and the game's .exe. Everything else is set up for you."
        $uiHeroState.Label.Text = (TL 'ui.setupChip' 'SETUP NEEDED'); Res $uiHeroState 'Background' 'WarnSoftBrush'; Res $uiHeroState.Label 'Foreground' 'WarnBrush'
        $uiHeroState.Child.Children[0].Text = [string][char]0xE7BA; Res $uiHeroState.Child.Children[0] 'Foreground' 'WarnBrush'
        $uiHeroGo.Visibility = 'Visible'
    }
    Update-PlayState
}
$gt.Add_TextChanged({ Update-Folder })

# Profiles: one card per graphics card series; the one in use is marked. Auto (nothing picked yet) follows the PC.
$profHead = New-Grid @('Auto', '*'); $profHead.Margin = '0,0,0,0'
$lblProfile = New-Eyebrow 'Profile'; Reg-T $lblProfile 'play.profile' $null '' 'Text' { param($v) $v.ToUpper() }
[void]$profHead.Children.Add($lblProfile)
$resetHint = New-Tb '' 12 'MutedBrush' -Wrap; $resetHint.Margin = '14,0,0,0'; $resetHint.HorizontalAlignment = 'Right'
[void]$profHead.Children.Add((Set-Cell $resetHint 1))
[void]$pPlBody.Children.Add($profHead)
$profCards = @(
    @{ K = 'RX 9000'; T = "RX 9000`nAutomatic FSR scale and detail based on available memory." }
    @{ K = 'RX 7000'; T = "RX 7000`nAuto Tune can compare FSR 4 and 3.1 on RX 7000." }
    @{ K = 'RX 6000'; T = "RX 6000`nFSR Quality and compatible shaders on RX 6000." }
    @{ K = 'RX 5000'; T = "RX 5000`nSeries S, mesh emulation and FSR for RDNA 1." }
    @{ K = 'Auto'; T = "Auto`nDetail follows available video and system memory." }
    @{ K = 'Other'; T = "Other graphics card`nNo matching GPU profile. Detail follows available memory." }
)
# Picking a profile card runs its name through the accent colours, like the sidebar tabs.
function Start-CardNameFx($tx) {
    if (-not $tx) { return }
    $g = $tx.FindResource('AccentGradBrush'); $c2 = $g.GradientStops[0].Color; $c1 = $g.GradientStops[$g.GradientStops.Count - 1].Color; $ct = $tx.FindResource('TextBrush').Color
    $b = New-Object Windows.Media.SolidColorBrush $c2; $tx.Foreground = $b
    $a = New-Object Windows.Media.Animation.ColorAnimationUsingKeyFrames
    [void]$a.KeyFrames.Add((New-Object Windows.Media.Animation.LinearColorKeyFrame $c2, ([Windows.Media.Animation.KeyTime][TimeSpan]::Zero)))
    [void]$a.KeyFrames.Add((New-Object Windows.Media.Animation.LinearColorKeyFrame $c1, ([Windows.Media.Animation.KeyTime][TimeSpan]::FromMilliseconds(280))))
    [void]$a.KeyFrames.Add((New-Object Windows.Media.Animation.EasingColorKeyFrame $ct, ([Windows.Media.Animation.KeyTime][TimeSpan]::FromMilliseconds(750))))
    $done = { Res $tx 'Foreground' 'TextBrush' }.GetNewClosure(); $a.Add_Completed($done); $b.BeginAnimation([Windows.Media.SolidColorBrush]::ColorProperty, $a)
}
$uiProfGrid = New-Object Windows.Controls.Primitives.UniformGrid; $uiProfGrid.Columns = 4; $uiProfGrid.Margin = '-6,0,-6,0'
$script:uiProfCards = @()
foreach ($pr in $profCards) {
    $rb = New-Object Windows.Controls.RadioButton; $rb.Style = Sty 'PCard'; $rb.GroupName = 'jaxeProfile'; $rb.Tag = $pr.K; $rb.Margin = '6'
    $cs = New-Stack
    $top = New-Stack; $top.Margin = '0,0,30,0'
    $nm = New-Tb '' 16 'TextBrush' 'SemiBold' -Wrap; $nm.FontFamily = Sty 'Display'
    [void]$top.Children.Add($nm)
    $yc = New-Chip '' 'GoodSoftBrush' 'GoodBrush'
    $yc.Margin = '0,5,0,0'; $yc.HorizontalAlignment = 'Left'
    Reg-T $yc.Label 'ui.gpuDetected' 'Detected'
    [void]$top.Children.Add($yc)
    $rb | Add-Member -NotePropertyName HardwareBadge -NotePropertyValue $yc
    # Three lines at most; the rest is in the tooltip.
    $ds = New-Tb '' 12.5 'MutedBrush' -Wrap; $ds.Margin = '0,8,0,0'; $ds.LineHeight = 18; $ds.MaxHeight = 54; $ds.TextTrimming = 'WordEllipsis'
    Set-TipFromText $ds
    [void](Add-Kids $cs @($top, $ds))
    $rb.Content = $cs
    # The card's text (translated as one string 'name`ndescription'): the name on top, the rest under it.
    $holder = [pscustomobject]@{ Text = '' }
    Reg-T $holder ('play.prof.' + $pr.K) $pr.T '' 'Text'
    $rb | Add-Member -NotePropertyName TextHolder -NotePropertyValue $holder
    $rb | Add-Member -NotePropertyName NameTb -NotePropertyValue $nm
    $rb | Add-Member -NotePropertyName DescTb -NotePropertyValue $ds
    $rb.Add_Checked({
        if ($script:uiSetting -or -not $script:ready) { return }
        # A stale Checked event must not reset choices after a GPU probe hides the card.
        if (!$this.IsEnabled -or $this.Visibility -ne 'Visible') { Show-Tier -FromEdit; return }
        if ($this.HardwareBadge.Visibility -eq 'Visible') {
            # Returning from the advanced fallback must also keep per-setting choices.
            $s.GenericProfile = 'Off'; Set-Val GenericProfile
            Show-Tier -FromEdit
            return
        }
        Start-CardNameFx $this.NameTb
        $s.Profile = if ($this.Tag -in $SeriesProfiles) { $this.Tag } else { 'Auto' }
        $s.GenericProfile = 'Off'; Set-Val GenericProfile
        # Picking a profile puts every per-setting choice back to 'Profile', so the profile's own values apply.
        foreach ($k in @($choices.Keys)) { if (@($choices[$k]) -contains 'Profile') { $s[$k] = 'Profile'; Set-Val $k } }
        Show-Tier
        Show-Toast ((TL 'ui.profPicked' 'Profile: {0}') -f $this.NameTb.Text)
    })
    [void]$uiProfGrid.Children.Add($rb)
    $script:uiProfCards += $rb
}
function Update-ProfileHardware {
    $adapter = if ([object]::ReferenceEquals($hw, $script:classicHardware)) { $script:updatedHardware } else { $hw }
    $series = Get-Series $adapter
    $hwT2.Text = if ($adapter.Gpu) { $adapter.Gpu } else { TL 'ui.gpuUnknown' 'Graphics card unknown' }
    # Keep compact family IDs in diagnostics. Show the real model on the card.
    $family = if ($series -match '^((?:GTX|RTX) \d+)xx$') {
        $prefix = if ($Matches[1] -eq 'GTX 9') { 'GTX 900' } else { $Matches[1] }
        (TL 'ui.gpuSeries' '{0} Series') -f $prefix
    } else { $series }
    $genChip.Label.Text = if ($adapter.Gen -eq 'Other') { $family } else { [string]$adapter.Gen }
    $vramChip.Label.Text = if ($adapter.VramGB -and !$adapter.ClassicVramGB) { "$($adapter.VramGB) GB VRAM" } else { TL 'ui.vramUnknown' 'VRAM unknown' }
    $known = $series -ne 'Other'
    $useAutoCard = $known -and $series -notin $SeriesProfiles -and $series -ne 'RX 5000'
    $script:detectedSeries = $family
    $uiProfGrid.Columns = if ($series -in $SeriesProfiles) { 3 } else { 4 }
    foreach ($card in $script:uiProfCards) {
        $match = if ($card.Tag -eq 'Auto') { $useAutoCard } else { $card.Tag -eq $series }
        if ($card.Tag -notin $SeriesProfiles) {
            $card.Visibility = if ($match) { 'Visible' } else { 'Collapsed' }
        }
        $card.IsEnabled = !$known -or $match
        $card.HardwareBadge.Visibility = if ($match -and $known) { 'Visible' } else { 'Collapsed' }
        Res $card 'BorderBrush' $(if ($known -and $match) { 'GoodBrush' } else { 'AccentBrush' })
        Res $card 'Background' $(if ($known -and $match) { 'GoodSoftBrush' } else { 'AccentFaintBrush' })
        if ($match -and $known) {
            $model = $adapter.Gpu -replace '^(?:NVIDIA\s+)?GeForce\s+|^AMD\s+Radeon\s+', ''
            $card.NameTb.Text = if ($model -and $model -ne 'Graphics') { $model } else { $family }
            if ($series -eq 'RX 400/500') {
                $card.DescTb.Text = TL 'ui.polarisAuto' 'Polaris. Automatic legacy compatibility (experimental).'
            }
        }
    }
}
function Update-ProfCardTexts {
    foreach ($rb in $script:uiProfCards) {
        $parts = ([string]$rb.TextHolder.Text) -split "`n", 2
        $rb.NameTb.Text = ($parts[0] -split [string][char]0x2014)[0].Trim()
        $rb.DescTb.Text = $(if ($parts.Count -gt 1) { $parts[1] } else { '' })
    }
    Update-ProfileHardware
}
Update-ProfCardTexts
[void]$pPlBody.Children.Add($uiProfGrid)
$profNote = New-Object Windows.Controls.Border; $profNote.CornerRadius = 7; $profNote.Padding = '14,10'; $profNote.Margin = '0,8,0,0'; $profNote.Visibility = 'Collapsed'
Res $profNote 'Background' 'WarnSoftBrush'
$pnS = New-Grid @('Auto','*','Auto')
$pnG = New-Glyph 'E946' 13 'WarnBrush'; $pnG.Margin = '0,0,10,0'
$uiProfNoteText = New-Tb '' 13 'TextBrush' -Wrap
$uiProfNoteText.VerticalAlignment = 'Center'
$smallCardBtn = New-Btn 'Series S' 'Btn'
$smallCardBtn.Margin = '10,0,0,0'
Reg-T $smallCardBtn.Label 'ui.seriesSNoFg' 'Series S without frame generation'
$smallCardBtn.Add_Click({
    Read-Form
    $s.Console = 'Series S'
    $s.FrameGen = 'Off'
    $s.AmdNrFgMode = 'Off'
    if ($s.FrameRate -eq '30 game, 60 shown') { $s.FrameRate = '30' }
    foreach ($key in 'Console','FrameGen','AmdNrFgMode','FrameRate') { Set-Val $key }
    Save-Settings $s
    Show-Tier
})
[void](Add-Kids $pnS @($pnG, (Set-Cell $uiProfNoteText 1), (Set-Cell $smallCardBtn 2)))
$profNote.Child = $pnS
[void]$pPlBody.Children.Add($profNote)
$script:uiProfNote = $profNote
$legacySection = New-UiSection $pPl 'GPU compatibility'
$legacySection.Head.Visibility = 'Collapsed'
$legacySection.Wrap.Margin = '0,8,0,0'
Add-Choice $legacySection 'Older graphics cards' 'LegacyGpu' @('Auto', 'Experimental', 'Off') -Combo

# Below the profiles, two columns: quick setup (detect, tune, page file) and the saved setups.
$uiPlayLower = New-Grid @('1.15*', '24', '*') @('Auto', 'Auto'); $uiPlayLower.Margin = '0,20,0,0'
$qsCol = New-Grid @('*') @('Auto', '*'); $slCol = New-Grid @('*') @('Auto', '*')
[void]$uiPlayLower.Children.Add($qsCol); [void]$uiPlayLower.Children.Add((Set-Cell $slCol 2))
# Narrow windows: the saved setups go under quick setup.
function Set-PlayLowerLayout([bool]$narrow) {
    if ($narrow) {
        [Windows.Controls.Grid]::SetColumnSpan($qsCol, 3)
        [Windows.Controls.Grid]::SetColumn($slCol, 0); [Windows.Controls.Grid]::SetColumnSpan($slCol, 3); [Windows.Controls.Grid]::SetRow($slCol, 1); $slCol.Margin = '0,24,0,0'
    } else {
        [Windows.Controls.Grid]::SetColumnSpan($qsCol, 1)
        [Windows.Controls.Grid]::SetColumn($slCol, 2); [Windows.Controls.Grid]::SetColumnSpan($slCol, 1); [Windows.Controls.Grid]::SetRow($slCol, 0); $slCol.Margin = '0'
    }
}
$qsHead = New-Eyebrow (TL 'sec.Quick setup' 'Quick setup')
Reg-T $qsHead 'sec.Quick setup' 'Quick setup' '' 'Text' { param($v) $v.ToUpper() }
[void]$qsCol.Children.Add($qsHead)
$qsCard = New-Card '0'; $qsGrid = New-Stack; $qsCard.Child = $qsGrid
[void]$qsCol.Children.Add((Set-Cell $qsCard 0 1))
# One row of the quick setup card: icon, title, two lines of text at most (all of it in the tooltip), its control.
function New-ActionCard([string]$glyph, [string]$title, [string]$desc) {
    $c = New-Object Windows.Controls.Border; $c.Padding = '18,9'; $c.BorderThickness = '0,1,0,0'; Res $c 'BorderBrush' 'LineBrush'
    $g = New-Grid @('Auto', '*', 'Auto')
    $ic = New-Object Windows.Controls.Border; $ic.Width = 36; $ic.Height = 36; $ic.CornerRadius = 6; $ic.VerticalAlignment = 'Center'
    Res $ic 'Background' 'AccentSoftBrush'; $ic.Child = New-Glyph $glyph 15 'AccentBrush'; $ic.Child.HorizontalAlignment = 'Center'
    $tx = New-Stack; $tx.Margin = '14,0,16,0'; $tx.VerticalAlignment = 'Center'
    $t = New-Tb $title 14 'TextBrush' 'SemiBold'; $t.TextTrimming = 'CharacterEllipsis'; Set-TipFromText $t
    $d = New-Tb $desc 12.5 'MutedBrush' -Wrap; $d.Margin = '0,3,0,0'; $d.LineHeight = 17; $d.MaxHeight = 34; $d.TextTrimming = 'WordEllipsis'; Set-TipFromText $d
    [void](Add-Kids $tx @($t, $d))
    $slot = New-Object Windows.Controls.ContentControl; $slot.Focusable = $false; $slot.VerticalAlignment = 'Center'
    [void]$g.Children.Add($ic); [void]$g.Children.Add((Set-Cell $tx 1)); [void]$g.Children.Add((Set-Cell $slot 2))
    $c.Child = $g
    $c | Add-Member -NotePropertyName Slot -NotePropertyValue $slot
    $c | Add-Member -NotePropertyName TitleTb -NotePropertyValue $t
    $c | Add-Member -NotePropertyName DescTb -NotePropertyValue $d
    $c
}
$acDetect = New-ActionCard 'E9D9' (T 'play.detect') (TL 'ui.detectDesc' "Reads this PC's graphics card, memory and processor and picks the profile, resolution, upscaler and frame-rate cap that suit it.")
Reg-T $acDetect.TitleTb 'play.detect'; Reg-T $acDetect.DescTb 'ui.detectDesc' "Reads this PC's graphics card, memory and processor and picks the profile, resolution, upscaler and frame-rate cap that suit it."
$autoBtn = New-Btn (TL 'ui.detectBtn' 'Detect now') 'Btn' 'E9D9'
Reg-T $autoBtn.Label 'ui.detectBtn' 'Detect now'
$autoBtn.Add_Click({
    $confirm = TL 'ui.confirmDetect' 'Apply Updated profiles and reset your graphics, detail, frame rate and frame generation settings? To keep your choices, change Automatic profiles under Graphics instead.'
    # Detect selects Updated even when the current Classic profile names another GPU.
    $detected = if ($script:updatedHardware) { $script:updatedHardware } else { $hw }
    $rx = $detected.IsAMD -and $detected.Gen -eq 'RDNA2'
    if ($rx) {
        $extra = if ($xt) { $xt.Text } else { $s.Extra }
        $guard = '^\s*JAXE_(RX6000_GLASS_OPT|RX6000_QUAD_EDGES|RX6000_LIVE_LANES|HEAP_FIRST_LANE|KILLS_GO_ON|NO_LIVE_QUADS)\s*='
        $reset = @($extra -split ';' -match $guard)
        $confirm += "`n`nRX 6000: $(TL 'lbl.Engine' 'Engine') / $(TL 'lbl.CrashFix' 'AMD crash fix') → $(TL 'opt.Auto' 'Auto')"
        if ($reset.Count) { $confirm += "`n$((($reset -replace '=.*$','') -join ', ')) → $(TL 'opt.Auto' 'Auto')" }
    }
    if ((Show-Msg $confirm 'YesNo' 'Question') -ne 'Yes') { return }
    Reset-AutoSettings $s
    $s.ProfileRules = 'Updated'
    if ($rx) {
        $s.Engine = $Defaults.Engine
        if ($reset.Count) {
            $s.Extra = ($extra -split ';' -notmatch $guard) -join ';'
            if ($xt) { $xt.Text = $s.Extra }
        }
    }
    foreach ($k in @($boxes.Keys)) { Set-Val $k }
    Save-Settings $s; Show-Tier
    $summary = (Get-Launch $hw $s).Summary
    if ($uiProfNoteText.Text) { $summary += "`n`n" + $uiProfNoteText.Text }
    Show-Msg $summary | Out-Null
})
$acDetect.Slot.Content = $autoBtn
$acTune = New-ActionCard 'E916' (T 'play.tune') (T 'play.tuneNote')
Reg-T $acTune.TitleTb 'play.tune'; Reg-T $acTune.DescTb 'play.tuneNote'
$tuneRow = New-Stack 'Horizontal'
$tuneBox = New-Object Windows.Controls.ComboBox; $tuneBox.Width = 92
foreach ($fp in $LinkedRate.Keys | Where-Object { $_ -in '30','40','45','60','75','90','120' }) { [void]$tuneBox.Items.Add($fp) }
$tuneBox.SelectedItem = '60'; $tuneBox.ToolTip = 'fps'
$tuneBtn = New-Btn (TL 'ui.tuneBtn' 'Run tune') 'Btn' 'E768'; $tuneBtn.Margin = '10,0,0,0'
Reg-T $tuneBtn.Label 'ui.tuneBtn' 'Run tune'
$tuneBtn.Add_Click({ Read-Form; Invoke-Tune ([int]$tuneBox.SelectedItem) })
[void](Add-Kids $tuneRow @($tuneBox, $tuneBtn))
$acTune.Slot.Content = $tuneRow
function Select-PagefileDrive {
    $disks = @(Get-CimInstance Win32_LogicalDisk -Filter 'DriveType = 3' -ErrorAction Stop |
        Where-Object { $_.DeviceID -cmatch '^[A-Z]:$' -and $null -ne $_.FreeSpace } |
        Sort-Object DeviceID)
    if (-not $disks.Count) { throw 'No fixed drives available.' }

    $dlg = New-UiDialog (TL 'page.title' 'Set 32 GB page file') 480
    $box = New-Object Windows.Controls.ComboBox
    $box.Margin = '0,0,0,12'
    $box.MaxDropDownHeight = 240
    foreach ($disk in $disks) {
        $name = $disk.DeviceID
        if ($name -eq $env:SystemDrive) { $name += ' (Windows)' }
        elseif ($disk.VolumeName) { $name += ' ' + $disk.VolumeName }
        $label = (TL 'page.free' '{0}  -  {1:N0} GB free') -f $name, [math]::Floor($disk.FreeSpace / 1GB)
        $index = $box.Items.Add($label)
        if ($disk.DeviceID -eq $env:SystemDrive) { $box.SelectedIndex = $index }
    }
    if ($box.SelectedIndex -lt 0) { $box.SelectedIndex = 0 }
    $note = New-Tb (TL 'page.note' 'Requires 40 GB free, administrator access and a restart. This turns off automatic page file management for all drives and does not move existing page files.') 13 'MutedBrush' -Wrap
    [void]$dlg.Body.Children.Add((Add-Kids (New-Stack) @($box, $note)))
    [void](Add-DialogButton $dlg (TL 'page.cancel' 'Cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    [void](Add-DialogButton $dlg (TL 'ui.pageBtn' 'Set page file') 'BtnAccent' { [Windows.Window]::GetWindow($this).DialogResult = $true })
    if ($dlg.Win.ShowDialog() -and $box.SelectedIndex -ge 0) { $disks[$box.SelectedIndex].DeviceID }
}

function Set-Pagefile32 {
    $want = 32768
    try { $drive = Select-PagefileDrive }
    catch { Show-Msg 'Could not list local drives. Check your drives and try again.' 'OK' 'Warning' | Out-Null; return }
    if ($drive -cnotmatch '^[A-Z]:$') { return }
    $cur = @(Get-CimInstance Win32_PageFileSetting -ErrorAction SilentlyContinue | Where-Object { $_.Name -like "$drive*" })
    $auto = (Get-CimInstance Win32_ComputerSystem).AutomaticManagedPagefile
    if (-not $auto -and $cur.Count -and $cur[0].InitialSize -ge $want) { Show-Msg "The page file on $drive is already set to $($cur[0].InitialSize) MB. Nothing to change." | Out-Null; return }
    $disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID = '$drive' AND DriveType = 3" -ErrorAction SilentlyContinue
    if ($null -eq $disk.FreeSpace) { Show-Msg "$drive is no longer available. Choose another drive." 'OK' 'Warning' | Out-Null; return }
    $free = [math]::Floor($disk.FreeSpace / 1GB)
    if ($free -lt 40) { Show-Msg "$drive has $free GB free; a 32 GB page file needs about 40 GB free. Free some space first." 'OK' 'Warning' | Out-Null; return }
    $cmd = @"
`$ErrorActionPreference = 'Stop'
`$disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID = '$drive' AND DriveType = 3"
if (`$disk.FreeSpace -lt 40GB) { exit 1 }
`$cs = Get-CimInstance Win32_ComputerSystem
if (`$cs.AutomaticManagedPagefile) { Set-CimInstance -InputObject `$cs -Property @{ AutomaticManagedPagefile = `$false } }
try {
    `$pf = Get-CimInstance Win32_PageFileSetting | Where-Object { `$_.Name -like '$drive*' } | Select-Object -First 1
    `$sizes = @{ InitialSize = [uint32]$want; MaximumSize = [uint32]$want }
    if (`$pf) {
        Set-CimInstance -InputObject `$pf -Property `$sizes
    } else {
        `$sizes.Name = '$drive\pagefile.sys'
        New-CimInstance -ClassName Win32_PageFileSetting -Property `$sizes | Out-Null
    }
} catch {
    if (`$cs.AutomaticManagedPagefile) { Set-CimInstance -InputObject `$cs -Property @{ AutomaticManagedPagefile = `$true } }
    exit 1
}
"@
    $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($cmd))
    try { $p = Start-Process powershell -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ArgumentList "-NoProfile -EncodedCommand $enc" }
    catch { Show-Msg 'The page file was not changed (admin rights were refused).' 'OK' 'Warning' | Out-Null; return }
    $now = @(Get-CimInstance Win32_PageFileSetting | Where-Object { $_.Name -like "$drive*" })
    if ($p.ExitCode -eq 0 -and $now.Count -and $now[0].InitialSize -eq $want -and $now[0].MaximumSize -eq $want) { Show-Msg "Done: $drive now has a fixed 32 GB page file. Restart Windows for it to take effect." | Out-Null }
    else { Show-Msg 'The page file could not be changed. Set it by hand: System > About > Advanced system settings > Performance Settings > Advanced > Virtual memory.' 'OK' 'Warning' | Out-Null }
}
$acPage = New-ActionCard 'E7EF' (TL 'ui.pageTitle' 'Set 32 GB page file (fewer crashes)') (TL 'ui.pageDesc' "Choose a drive for a fixed 32 GB page file. Requires administrator access and a restart.")
Reg-T $acPage.TitleTb 'ui.pageTitle' 'Set 32 GB page file (fewer crashes)'; Reg-T $acPage.DescTb 'ui.pageDesc' "Choose a drive for a fixed 32 GB page file. Requires administrator access and a restart."
$pageBtn = New-Btn (TL 'ui.pageBtn' 'Set page file') 'Btn' 'E7EF'
Reg-T $pageBtn.Label 'ui.pageBtn' 'Set page file'
$pageBtn.Add_Click({ Set-Pagefile32 })
$acPage.Slot.Content = $pageBtn
$acDetect.BorderThickness = '0'
$acBench = New-ActionCard 'E9D2' (TL 'ui.benchTitle' 'Test fps (benchmark)') (TL 'ui.benchDesc' "Starts the game once with fixed benchmark settings to measure fps. Your own settings stay as they are.")
Reg-T $acBench.TitleTb 'ui.benchTitle' 'Test fps (benchmark)'; Reg-T $acBench.DescTb 'ui.benchDesc' "Starts the game once with fixed benchmark settings to measure fps. Your own settings stay as they are."
$benchBtn = New-Btn (TL 'ui.benchBtn' 'Run benchmark') 'Btn' 'E768'
Reg-T $benchBtn.Label 'ui.benchBtn' 'Run benchmark'
$benchBtn.Add_Click({ Read-Form; Start-Benchmark $s $hw | Out-Null })
$acBench.Slot.Content = $benchBtn
[void](Add-Kids $qsGrid @($acDetect, $acTune, $acBench, $acPage))
[void]$pPlBody.Children.Add($uiPlayLower)
# ---- Last session: how the newest game ran, read from its log (the host writes its fps and frame spacing every 5 s) ----
# FPS filters out low-draw windows. New engines count all present gaps across
# the session. Older logs only supply a maximum per window after warm-up.
function Get-LastSession($folder = $Root) {
    $err = Get-ChildItem -LiteralPath (Join-Path $folder 'logs') -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $err) { return $null }
    $inv = [Globalization.CultureInfo]::InvariantCulture
    $fpsRx = [regex]'^(\S+?)Z\s.*?jaxe_gpu::host\S*\s+([\d.]+) fps, .*?, (\d+) draws/frame'
    $gapRx = [regex]'^(\S+?)Z\s.*?jaxe_gpu::host\S*\s+times between presents.*?longest ([\d.]+)'
    # flash::report runs once per second, host FPS about every five seconds.
    # Keep one severe report per host window, even if quiet seconds follow it.
    $shadowKey = $null; $shadowState = $null; $lastDip = $null; $pendingDip = $null; $windows = 0
    if ($err.Name -match '^run-(\d{8}-\d{6})\.log\.err$') {
        $meta = Join-Path $err.DirectoryName "settings-$($Matches[1]).txt"
        if ([IO.File]::Exists($meta)) {
            try {
                foreach ($row in (Get-Content -LiteralPath $meta -TotalCount 8 -ErrorAction Stop)) {
                    if ($row -match '^shadowTest=([a-z0-9.-]{1,180}) (base|trial|saved|aggressive)$') {
                        $shadowKey = $Matches[1]; $shadowState = $Matches[2]; break
                    }
                }
            } catch { Write-Verbose $_ }
        }
    }
    $hitches = $null; $freezes = 0
    $all = New-Object Collections.Generic.List[double]; $busy = New-Object Collections.Generic.List[double]
    $gaps = New-Object Collections.Generic.List[object]; $start = $null; $end = $null; $fs = $null; $rd = $null
    try {
        # Read shared: the game may still be writing this log.
        $fs = New-Object IO.FileStream($err.FullName, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
        $rd = New-Object IO.StreamReader($fs)
        while ($null -ne ($line = $rd.ReadLine())) {
            if ($shadowKey -and $line.Contains('AMD lighting: sampled frames')) {
                $sample = $line -replace "\x1b\[[0-9;]*m", ''
                if ($sample -match '^(\S+?)Z\s.*?jaxe_gpu::flash\S*\s+AMD lighting: sampled frames samples=(\d{1,8})\b.*?\bsevere=(\d{1,8})\b') {
                    $count = [int]$Matches[3]; $frames = [int]$Matches[2]
                    $time = [datetime]::MinValue
                    if ($frames -ge 12 -and $count -gt 0 -and $count -le $frames -and
                        [datetime]::TryParse($Matches[1], $inv, [Globalization.DateTimeStyles]::None, [ref]$time)) {
                        $pendingDip = $time
                        $pendingFrames = $frames
                    }
                }
                continue
            }
            if ($line.IndexOf('jaxe_gpu::host', [StringComparison]::Ordinal) -lt 0) { continue }
            $line = $line -replace "\x1b\[[0-9;]*m", ''
            if ($line -match 'jaxe_gpu::host: hitch totals ge100_ms=([0-9]{1,10}) ge500_ms=([0-9]{1,10})$') {
                $hitches = [long]$Matches[1]; $freezes = [long]$Matches[2]
                continue
            }
            $m = $fpsRx.Match($line)
            if ($m.Success) {
                # Consume the window even in menus. Ignore stale samples after gaps.
                $dip = $pendingDip; $pendingDip = $null
                $draws = [int]$m.Groups[3].Value
                if ($draws -lt 1000) { continue }
                $ts = [datetime]::Parse($m.Groups[1].Value, $inv)
                $f = [double]::Parse($m.Groups[2].Value, $inv)
                # Allow lower frame rates with at least half a second of samples,
                # capped at the original 30. Reject a dip straddling a boundary.
                if ($dip -and $pendingFrames -ge [Math]::Min(30.0, $f / 2) -and
                    ($ts - $dip).TotalSeconds -ge 0 -and ($ts - $dip).TotalSeconds -le 6 -and
                    (!$lastDip -or ($dip - $lastDip).TotalSeconds -ge 2)) {
                    $lastDip = $dip; $windows++
                }
                if (-not $start) { $start = $ts }; $end = $ts
                $all.Add($f); if ($draws -ge 7000) { $busy.Add($f) }
                continue
            }
            if ($null -ne $hitches) { continue }
            $m = $gapRx.Match($line)
            if ($m.Success) { $gaps.Add(@([datetime]::Parse($m.Groups[1].Value, $inv), [double]::Parse($m.Groups[2].Value, $inv))) }
        }
    } catch { return $null } finally { if ($rd) { $rd.Dispose() } elseif ($fs) { $fs.Dispose() } }
    if (-not $start) { return $null }
    if ($null -eq $hitches) {
        foreach ($g in $gaps) { if ($g[0] -ge $start.AddSeconds(30) -and $g[1] -ge 500) { $freezes++ } }
    }
    $b = @($busy | Sort-Object)
    $when = if ($err.Name -match '^run-(\d{8}-\d{6})') { [datetime]::ParseExact($Matches[1], 'yyyyMMdd-HHmmss', $inv) } else { $err.LastWriteTime }
    [pscustomobject]@{
        ShadowKey = $shadowKey; ShadowState = $shadowState; RepeatedDips = ($windows -ge 2)
        When = $when; Minutes = [int]($end - $start).TotalMinutes; Avg = [int][Math]::Round(($all | Measure-Object -Average).Average)
        Busy = $(if ($b.Count -ge 3) { [int][Math]::Round($b[[int][Math]::Floor($b.Count / 2)]) } else { $null }); Freezes = $freezes; Hitches = $hitches
    }
}
$uiLsBox = New-Stack; $uiLsBox.Margin = '0,28,0,0'
$lsHead = New-Eyebrow (TL 'sec.Last session' 'Last session')
Reg-T $lsHead 'sec.Last session' 'Last session' '' 'Text' { param($v) $v.ToUpper() }
[void]$uiLsBox.Children.Add($lsHead)
$uiLsCard = New-Card '24,18'; [void]$uiLsBox.Children.Add($uiLsCard)
[void]$pPlBody.Children.Add($uiLsBox)
function New-LsStat([string]$label, [string]$value, [string]$sub, [int]$col, [bool]$warn = $false) {
    $st = New-Stack; $st.Margin = '0,0,16,0'
    $l = New-Tb $label 12 'MutedBrush'; $l.Margin = '0,0,0,4'
    $v = New-Tb $value 22 $(if ($warn) { 'AccentBrush' } else { 'TextBrush' }) 'SemiBold'
    $n = New-Tb $sub 11.5 'FaintBrush'; $n.Margin = '0,3,0,0'
    [void](Add-Kids $st @($l, $v, $n)); Set-Cell $st $col
}
function Update-LastSession {
    Start-UiRead 'session' (Get-Command Get-LastSession).ScriptBlock @($Root) {
        param($session)
        Set-LastSessionCard $session
        # The first session can replace the placeholder after ContentRendered.
        # Leave later refreshes and manual resizes alone.
        if (!$script:uiSessionLoaded) {
            $script:uiSessionLoaded = $true
            if ($script:uiFitHeight -eq $script:uiWin.Height) { Expand-PlayWindow }
        }
    } -Refresh
}
function Set-LastSessionCard($ls) {
    $script:flickerSession = $ls
    if (-not $ls) {
        $script:sessionTip = $null
        $uiLsCard.Child = New-Tb (TL 'ui.lsNone' 'Play once and this shows how the game ran: time played, frame rate and freezes.') 13 'MutedBrush' -Wrap
        if ($flickerCard) { Update-FlickerCard (Get-Launch $hw $s) }
        return
    }
    $tip = if ($ls.Busy -and $ls.Busy -lt 45) { TL 'ui.lsTipCpu' 'Busy areas are limited by the processor, not the card. Detail > World detail (LOD) 0.5 helps there most.' }
        elseif ($ls.Freezes -gt 2) { TL 'ui.lsTipFreeze' 'Several freezes: if they keep coming, run Tools > Compile Shaders before playing.' }
        else { TL 'ui.lsTipOk' 'Ran smoothly. Nothing to change.' }
    $tipT = New-Tb $tip 12.5 'MutedBrush' -Wrap; $tipT.VerticalAlignment = 'Center'; $tipT.LineHeight = 18
    $g = New-Grid @('*', '*', '*', '*', '1.6*')
    [void](Add-Kids $g @(
        (New-LsStat (TL 'ui.lsPlayed' 'Played') ((TL 'ui.runMin' '{0} min') -f $ls.Minutes) $ls.When.ToString('d MMM HH:mm') 0),
        (New-LsStat (TL 'ui.lsAvg' 'Average') "$($ls.Avg) fps" (TL 'ui.lsAvgSub' 'whole session') 1),
        (New-LsStat (TL 'ui.lsBusy' 'Busy areas') $(if ($ls.Busy) { "$($ls.Busy) fps" } else { '-' }) (TL 'ui.lsBusySub' 'city, traffic') 2),
        $(if ($null -ne $ls.Hitches) {
            New-LsStat '≥100 / ≥500 ms' "$($ls.Hitches) / $($ls.Freezes)" (TL 'ui.lsAvgSub' 'whole session') 3 ($ls.Freezes -gt 2)
        } else {
            New-LsStat (TL 'ui.lsFreezes' 'Freezes') "$($ls.Freezes)" (TL 'ui.lsFreezesSub' 'over half a second') 3 ($ls.Freezes -gt 2)
        }),
        (Set-Cell $tipT 4)))
    $uiLsCard.Child = $g
    $tipT.Tag = $tip
    $script:sessionTip = $tipT
    if ($flickerCard) { Update-FlickerCard (Get-Launch $hw $s) }
}
$uiLsCard.Child = New-Tb '' 13 'MutedBrush'
# Filled once the window is up (a long session's log takes a moment to read), and again each time a game ends.
[void]$uiLsCard.Dispatcher.BeginInvoke([Action]{ try { Update-LastSession } catch { } }, [Windows.Threading.DispatcherPriority]::ApplicationIdle)

# ---- Profile slots: Slot 1 to Slot 5 keep all of the launcher's choices in profiles.json beside this file ----
$ProfFile = Join-Path $Root 'profiles.json'
$slHeadRow = New-Grid @('*', 'Auto')
$slHead = New-Eyebrow (TL 'sec.Saved setups' 'Saved setups')
Reg-T $slHead 'sec.Saved setups' 'Saved setups' '' 'Text' { param($v) $v.ToUpper() }
$uiSlotNote = New-Tb '' 12 'MutedBrush'; $uiSlotNote.Margin = '0,0,4,10'; $uiSlotNote.VerticalAlignment = 'Bottom'
[void]$slHeadRow.Children.Add($slHead); [void]$slHeadRow.Children.Add((Set-Cell $uiSlotNote 1))
[void]$slCol.Children.Add($slHeadRow)
$slCard = New-Card '0'; $slGrid = New-Object Windows.Controls.Primitives.UniformGrid; $slGrid.Columns = 1; $slCard.Child = $slGrid
[void]$slCol.Children.Add((Set-Cell $slCard 0 1))
function Get-ProfileSlots {
    if (![IO.File]::Exists($ProfFile)) { return [pscustomobject]@{} }
    # Keep ISO-looking names as strings on PowerShell versions that support DateKind.
    $options = @{}
    if ($PSVersionTable.PSVersion -ge [version]'7.5') { $options.DateKind = 'String' }
    $slots = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($ProfFile)) @options
    if ($slots -isnot [pscustomobject]) { throw (TL 'msg.slotInvalid' 'Invalid profiles.json') }
    $slots
}
function Write-ProfileSlots($slots) {
    # Replace the complete file only after the new copy is on disk.
    $tmp = "$ProfFile.$([guid]::NewGuid().ToString('N')).tmp"
    try {
        [IO.File]::WriteAllText($tmp, ($slots | ConvertTo-Json -Depth 5), [Text.Encoding]::UTF8)
        if ([IO.File]::Exists($ProfFile)) { [IO.File]::Replace($tmp, $ProfFile, [NullString]::Value) }
        else { [IO.File]::Move($tmp, $ProfFile) }
    } finally { if ([IO.File]::Exists($tmp)) { [IO.File]::Delete($tmp) } }
    Update-SlotButtons
}
function Rename-ProfileSlot([int]$num) {
    $key = "Slot$num"
    try {
        $slot = (Get-ProfileSlots).$key
        if (!$slot.Settings) { return }
        $dlg = New-UiDialog (T 'slot.rename') 460
        $panel = New-Stack
        $box = New-Object Windows.Controls.TextBox
        $box.Text = [string]$slot.Name; $box.MaxLength = 64
        [Windows.Automation.AutomationProperties]::SetName($box, $dlg.Win.Title)
        $hint = New-Tb ((T 'slot.reset') -f "$(T 'slot.word') $num") 13 'MutedBrush' -Wrap
        $hint.Margin = '0,8,0,0'
        [void]$dlg.Body.Children.Add((Add-Kids $panel @($box, $hint)))
        $dlg.Win.Tag = $box
        $dlg.Win.Add_ContentRendered({ [void]$this.Tag.Focus(); $this.Tag.SelectAll() })
        [void](Add-DialogButton $dlg (T 'slot.cancel') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
        $save = Add-DialogButton $dlg (T 'slot.Save') 'BtnAccent' { [Windows.Window]::GetWindow($this).DialogResult = $true }
        $save.IsDefault = $true
        if (!$dlg.Win.ShowDialog()) { return }
        $name = $box.Text.Trim()
        if ($name -ceq [string]$slot.Name) { return }
        # A second launcher may have saved another setup while the dialog was open.
        $slots = Get-ProfileSlots
        if (!$slots.$key.Settings) { Update-SlotButtons; return }
        if ($name) { $slots.$key | Add-Member -NotePropertyName Name -NotePropertyValue $name -Force }
        else { $slots.$key.PSObject.Properties.Remove('Name') }
        Write-ProfileSlots $slots
    } catch { Show-Msg ((TL 'msg.slotFail' 'Could not save the slot: {0}') -f $_.Exception.Message) 'OK' 'Warning' | Out-Null }
}
$script:uiSlots = @()
for ($k = 1; $k -le 5; $k++) {
    $c = New-Object Windows.Controls.Border; $c.Padding = '18,9'; $c.BorderThickness = $(if ($k -eq 1) { '0' } else { '0,1,0,0' }); Res $c 'BorderBrush' 'LineBrush'
    $row = New-Grid @('Auto', '*', 'Auto')
    $dotE = New-Object Windows.Shapes.Ellipse; $dotE.Width = 8; $dotE.Height = 8; $dotE.VerticalAlignment = 'Center'; $dotE.Margin = '0,0,14,0'
    $cs = New-Stack; $cs.VerticalAlignment = 'Center'
    $nm = New-Tb '' 14 'TextBrush' 'SemiBold'
    $nm.Tag = $k; $nm.TextTrimming = 'CharacterEllipsis'; $nm.FocusVisualStyle = Sty 'FocusRing'
    $nm.Add_MouseLeftButtonDown({ param($sender, $ev)
        if ($sender.Focusable -and $ev.ClickCount -eq 2) { $ev.Handled = $true; Rename-ProfileSlot $sender.Tag }
    })
    $nm.Add_KeyDown({ param($sender, $ev)
        if ($ev.Key -in 'F2','Return') { $ev.Handled = $true; Rename-ProfileSlot $sender.Tag }
    })
    $st = New-Tb '' 12.5 'MutedBrush'; $st.Margin = '0,2,0,0'; $st.TextTrimming = 'CharacterEllipsis'
    [void](Add-Kids $cs @($nm, $st))
    $bt = New-Stack 'Horizontal'; $bt.VerticalAlignment = 'Center'; $bt.Margin = '12,0,0,0'
    $lb = New-Btn 'Load' 'Btn' 'E896'; $lb.MinHeight = 32; $lb.Padding = '12,0'; $lb.Tag = $k
    $sb = New-Btn 'Save' 'BtnGhost' 'E74E'; $sb.MinHeight = 32; $sb.Padding = '12,0'; $sb.Margin = '6,0,0,0'; $sb.Tag = $k
    Reg-T $lb.Label 'slot.Load'; Reg-T $sb.Label 'slot.Save'
    $lb.Add_Click({ Restore-ProfileSlot ([int]$this.Tag) }); $sb.Add_Click({ Save-ProfileSlot ([int]$this.Tag) })
    [void](Add-Kids $bt @($lb, $sb))
    [void]$row.Children.Add($dotE); [void]$row.Children.Add((Set-Cell $cs 1)); [void]$row.Children.Add((Set-Cell $bt 2))
    $c.Child = $row
    [void]$slGrid.Children.Add($c)
    $script:uiSlots += [pscustomobject]@{ Num = $k; Name = $nm; Dot = $dotE; State = $st; Load = $lb; Save = $sb }
}
function Update-SlotButtons {
    try { $slots = Get-ProfileSlots } catch { $slots = $null }
    foreach ($u in $script:uiSlots) {
        $sl = $slots."Slot$($u.Num)"
        $fallback = "$(T 'slot.word') $($u.Num)"
        $u.Name.Text = $fallback
        $u.Name.Focusable = [bool]$sl.Settings
        if ($sl.Settings) {
            if ($sl.Name) { $u.Name.Text = [string]$sl.Name }
            $u.Name.Cursor = 'Hand'
            $u.Name.ToolTip = "$($u.Name.Text)`n$(T 'slot.hint')"
            [Windows.Automation.AutomationProperties]::SetHelpText($u.Name, (T 'slot.hint'))
            $when = ''; try { $when = ([datetime]$sl.Saved).ToString('yyyy-MM-dd  HH:mm') } catch { }
            $u.State.Text = $(if ($when) { (TL 'ui.slotSaved' 'Saved {0}') -f $when } else { TL 'ui.slotFull' 'Saved' })
            $u.State.ToolTip = "$($sl.Profile)"
            Res $u.Dot 'Fill' 'AccentBrush'; $u.Load.IsEnabled = $true
        } else {
            $u.Name.ToolTip = $null; $u.Name.Cursor = $null
            [Windows.Automation.AutomationProperties]::SetHelpText($u.Name, '')
            $u.State.Text = TL 'ui.slotEmpty' 'Empty'
            $u.State.ToolTip = $null
            Res $u.Dot 'Fill' 'Surface3Brush'; $u.Load.IsEnabled = $false
        }
    }
}
function Save-ProfileSlot($num) {
    Read-Form
    $set = [ordered]@{}
    foreach ($k in ($choices.Keys | Where-Object { $_ -notin 'Theme','Language','AutoHideHelp','GraphicsDriver','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp' } | Sort-Object)) { $set[$k] = [string]$s[$k] }
    if ($set.CrashData -eq 'Next game') { $set.Remove('CrashData') }
    $extra = Get-UserSwitches $xt.Text
    try {
        $slots = Get-ProfileSlots
        $slot = [ordered]@{ Profile = [string]$s.Profile; Extra = $extra; Settings = $set; Saved = (Get-Date -Format s) }
        if ($slots."Slot$num".Name) { $slot.Name = $slots."Slot$num".Name }
        $slots | Add-Member -NotePropertyName "Slot$num" -NotePropertyValue $slot -Force
        Write-ProfileSlots $slots
    } catch { Show-Msg ((TL 'msg.slotFail' 'Could not save the slot: {0}') -f $_.Exception.Message) 'OK' 'Warning' | Out-Null; return }
    $uiSlotNote.Text = (TL 'msg.slotSaved' 'Saved the current choices to Slot {0}.') -f $num
    Show-Toast $uiSlotNote.Text 'E74E'
}
function Restore-ProfileSlot($num) {
    try { $slot = (Get-ProfileSlots)."Slot$num" } catch { $slot = $null }
    if (-not $slot.Settings) { Show-Msg ((TL 'msg.slotEmpty' 'Slot {0} is empty. Set things up the way you like, then click Save Slot {0} first.') -f $num) | Out-Null; return }
    $script:ready = $false
    try {
        # A slot from before the selector must not inherit a manual experiment.
        if ($slot.Settings.ShaderOptimizer -notin $choices.ShaderOptimizer) {
            $s.ShaderOptimizer = $Defaults.ShaderOptimizer
            Set-Val 'ShaderOptimizer'
        }
        # Slots from earlier launchers predate the profile selector.
        if ($slot.Settings.ProfileRules -notin 'Classic','Updated') {
            $s.ProfileRules = 'Classic'
            Set-Val 'ProfileRules'
        }
        foreach ($prop in $slot.Settings.PSObject.Properties) {
            $k = $prop.Name; $v = [string]$prop.Value
            if ($k -in 'Theme','Language','AutoHideHelp','GraphicsDriver','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp' -or -not $choices.Contains($k)) { continue }
            $ok = ($choices[$k] -contains $v) -or (@($choices[$k] | Where-Object { (Remove-Star $_) -eq (Remove-Star $v) }).Count -gt 0) -or ($k -eq 'StreamBudget' -and $v -match '^\d+(\s*MB)?$')
            if ($ok) { $s[$k] = $v; Set-Val $k }
        }
        if ($slot.Profile -eq 'Auto' -or $slot.Profile -in $SeriesProfiles) { $s.Profile = [string]$slot.Profile }
        $xt.Text = Get-UserSwitches $slot.Extra
    } finally { $script:ready = $true }
    Read-Form; Save-Settings $s; Show-Tier
    $uiSlotNote.Text = (TL 'msg.slotLoaded' 'Loaded Slot {0}.') -f $num
    Show-Toast $uiSlotNote.Text 'E896'
}

# =============================== Graphics, Detail, System ===============================
$pGr = New-UiPage 'Graphics' "Profile lets Jaxe choose settings for your PC. Point at a setting to see the value." 'E7F4' $true
$sec = New-UiSection $pGr 'Picture'
Add-Choice $sec 'Graphics driver' 'GraphicsDriver' @('DX12 (Default)', 'RADV (Experimental)') -Combo
Add-Choice $sec 'Automatic profiles' 'ProfileRules' @('Classic', 'Updated') -Combo
Add-Choice $sec 'Console profile' 'Console' @('Profile', 'Series X', 'Series S', 'PS5 Pro')
Add-Choice $sec 'Resolution' 'Resolution' (@('Profile', 'Monitor', 'Game', '4K', '1440p', '1080p', '936p', '720p') + @($LinkedUw.Keys | Where-Object { $_ -ne 'Off' })) -Combo
Add-Slider $sec 'Camera FOV' 'CameraFov' @($LinkedFov.Keys)
Add-Choice $sec 'HDR' 'Hdr' @('Auto', 'Off', 'On')
Add-Choice $sec 'HDR paper white (nits)' 'HdrPaperWhite' @('100', '150', '200', '250', '300', '400', '500')
Add-Choice $sec 'Texture filtering' 'Anisotropy' @('Game', '4x', '8x', '16x', '16x (all textures)')
Add-Choice $sec 'V-Sync' 'VSync' @('Off', 'On')
$sec = New-UiSection $pGr 'Upscaling'
Add-Choice $sec 'Upscaler' 'Upscaler' @('Profile', 'Game', 'FSR', 'FSR 4.1.2 Lite (Experimental)', 'DittoSR (Experimental)', 'NoExcuse-SR', 'FSR 4 INT8 Exact (RX 6000/7000)', 'FSR 4 FP8 Exact (RX 9000)', 'XeSS', 'Off') -Combo
Add-Choice $sec 'NoExcuse-SR mode' 'NoExcuseMode' @('Quality','Balanced','Performance') -Combo
Add-Choice $sec 'FSR version' 'FsrVersion' @('Auto', '4.1 (FSR 4)', '3.1 (FSR 3)')
Add-Choice $sec 'Upscale quality' 'UpscaleQuality' @('Profile', 'Native', 'Ultra Quality', 'Quality', 'Balanced', 'Performance', 'Ultra Performance')
Add-Choice $sec 'TAA anti-aliasing' 'Taa' @('Default', 'Native TAA (no upscaler)', 'On (TAA 1)', 'On (TAA 2)', 'Off')
$sec = New-UiSection $pGr 'Frame rate'
Add-Choice $sec 'Frame rate cap' 'FrameRate' @('Profile', '15', '20', '30', '40', '45', '60', '70', '75', '90', '120', '240', 'Uncapped', '30 game, 60 shown')
Add-Choice $sec 'Frame rate while paused' 'PauseFps' @('Off', '15', '30', '60', '90', '120')
Add-Choice $sec 'Frame rate while loading' 'LoadingFps' @('Off', '15', '30', '60', '90', '120')
Add-Choice $sec 'Frame rate in background' 'BackgroundFps' @('Off', '5', '15', '30', '60')
$sec = New-UiSection $pGr 'Memory and stability'
Add-Choice $sec 'GPU uploads' 'UploadMode' @('Auto', 'Staged', 'Off')
Add-Choice $sec 'Direct buffer objects' 'DirectObjects' @('Auto', 'Off', 'On')
Add-Choice $sec 'Direct geometry uploads' 'DirectPieces' @('Off', 'On')
Add-Choice $sec 'GPU upload headroom' 'UploadReserve' @('Off', '512 MB', '1024 MB', '2048 MB') -Combo
Add-Choice $sec 'Memory management' 'MemoryManagement' @('Auto', 'Off')
Add-Choice $sec 'Streaming memory' 'StreamBudget' (@('Auto') + (16..60 | ForEach-Object { "$($_ * 100) MB" }) + @("Game's own (6236 MB)"))
Add-Choice $sec 'AMD crash fix' 'CrashFix' @('Auto', 'On (all AMD cards)', 'Off')
Add-Choice $sec 'Indirect mesh dispatch guard' 'MeshGuard' @('Profile', 'Auto', 'On', 'Off')
Add-Choice $sec 'Engine' 'Engine' @('Auto', 'Newest', 'RX 6000 build')

$pDe = New-UiPage 'Detail' "Profile picks a value for each setting. Point at a setting to see what Jaxe chose." 'E790' $true
$sec = New-UiSection $pDe 'Textures and world'
Add-Choice $sec 'Textures' 'D_texture_detail' @('Profile', ($Star + 'full'), '1 level down', '2 levels down')
Add-Choice $sec 'Texture streaming' 'D_texture_streaming_quality' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'World detail (LOD)' 'D_lod_scale' @('Profile', '0.5', '0.75', '1', ($Star + '1.5'))
Add-Choice $sec 'Draw distance' 'DrawDistance' @('100%', '90%', '75%', '60%', '50%')
Add-Choice $sec 'Crowd density' 'CrowdDensity' @('100%', '75%', '50%', '25%', '0%')
Add-Choice $sec 'Traffic density' 'TrafficDensity' @('100%', '75%', '50%', '25%', '0%')
Add-Choice $sec 'Fast simulation' 'FastSimulation' @('Off', 'Work batches', 'Background updates', 'Combined') -Combo
Add-Choice $sec 'Grass detail' 'D_grass_lod' @('Profile', '0.25', '0.5', '1', ($Star + '1.5'))
Add-Choice $sec 'Small objects' 'D_small_cull_threshold' @('Profile', ($Star + '0'), '1', '2', '4')
$sec = New-UiSection $pDe 'Lighting and shadows'
Add-Choice $sec 'Shadows' 'D_directional_shadow_quality' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'Shadow distance' 'ShadowDistance' @('Auto','low')
Add-Choice $sec 'Sun cascades' 'ShadowCascades' @('Auto','1','2','3')
Add-Choice $sec 'Reflections' 'D_reflection_quality' @('Profile', 'low', 'medium', 'high', 'ultra')
Add-Choice $sec 'Experimental lighting' 'D_screen_lighting' @('Profile', 'off', 'low', 'medium', 'high')
Add-Choice $sec 'Global illumination' 'D_global_illumination_quality' @('Profile', 'low', 'medium', ($Star + 'high'))
Add-Choice $sec 'Full-size glass reflections' 'D_full_size_glass' @('Profile', 'off', 'on')
Add-Choice $sec 'Full-size water reflections' 'D_full_size_water' @('Profile', 'off', 'on')
Add-Choice $sec 'RT sun shadows' 'D_rt_directional_shadows' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'RT moving shadows' 'D_rt_dynamic_shadows' @('Profile', 'off', ($Star + 'on'))
$sec = New-UiSection $pDe 'Effects'
Add-Choice $sec 'Volumetrics (fog, clouds)' 'D_volumetrics_quality' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'Particles' 'D_particle_quality' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'Hair' 'D_hair_gpu_memory_budget' @('Profile', 'low', 'medium', 'high')
Add-Choice $sec 'Dynamic Weather Fix (Experimental)' 'WeatherFix' @('Off', 'On')
Add-Choice $sec 'Rain Fix (Experimental)' 'RainFix' @('Off', 'On')
$sec = New-UiSection $pDe 'Camera and picture'
Add-Choice $sec 'Motion blur' 'D_motion_blur' @('Profile', 'off', 'on')
Add-Choice $sec 'Vignette' 'Vignette' @('Off', 'On')
Add-Choice $sec 'Depth of field' 'DepthOfField' @('Off', 'On')
Add-Choice $sec 'Speckle filter' 'SpeckleFilter' @('Profile', 'Off', 'On')
Add-Choice $sec 'Heat haze' 'HeatHaze' @('On', 'Off')
Add-Slider $sec 'Sharpening' 'D_upscaler_sharpening' (@('Profile') + $LinkedSharpening)
Add-Slider $sec 'Exposure (brightness)' 'D_exposure' @('Profile', '-1.0', '-0.75', '-0.5', '-0.25', '0.0', '+0.25', '+0.5', '+0.75', '+1.0')

# The preset is the only new row in the default view. Custom reveals its controls.
$script:lensSection = New-UiSection $pDe 'Lighting & effects'
Add-Choice $script:lensSection 'Lens effects' 'LensEffects' @('Native', 'Soft', 'Custom', 'Focused')
Add-Slider $script:lensSection 'Lens flare intensity' 'D_lens_flare_intensity' $FlareChoices
$gainSteps = @(0..20 | ForEach-Object { "$($_ * 5)%" })
Add-Slider $script:lensSection 'Starburst strength' 'StarburstStrength' $gainSteps
Add-Slider $script:lensSection 'Lens ghost strength' 'GhostStrength' $gainSteps
Add-Choice $script:lensSection 'Bloom' 'LensBloom' @('Native', 'Soft')
Add-Choice $script:lensSection 'Precision (experimental)' 'LensPrecision' @('Default', 'Glare', 'Bloom', 'Both')
Add-Choice $script:lensSection 'Exposure (experimental)' 'LensExposure' @('Default', 'Stabilize transitions', 'Upscaler auto exposure', 'Both') -Combo

# =============================== Neural Rendering (AMD-NR) ===============================
$script:nrAutoPrompted = $false
$pFg = New-UiPage 'Frame generation' 'Every frame generation setting in one place. The two choices below always match.' 'E916' $true
$sec = New-UiSection $pFg 'Frame generation'
Add-Choice $sec 'Frame generation' 'FrameGen' @('Off', 'FSR 2x', 'NoExcuse-FG (OptiScaler)', 'XeSS 2x', 'XeSS 3x', 'XeSS 4x', 'XeSS 3x (OptiScaler)', 'XeSS 4x (OptiScaler)', 'XeSS 5x (AMD-NR)', 'XeSS 6x (AMD-NR)', 'ANR 2x (OptiScaler)', 'ANR 3x (OptiScaler)', 'ANR 4x (OptiScaler)')
Add-Choice $sec 'FSR 2x frame pacing' 'FsrFgPacing' @('Auto', 'AMD driver', 'Jaxe')
Add-Choice $sec 'Anti-Lag 2 (AMD)' 'AntiLag' @('Off', 'On')
$sec = New-UiSection $pFg 'AMD-NR multi-frame generation (XeSS 2x-6x / FSR 2x)'
Add-Choice $sec 'AMD-NR Frame Generation' 'AmdNrFgMode' @('Off', 'XeFG 2x', 'XeFG 3x', 'XeFG 4x', 'XeFG 5x', 'XeFG 6x', 'FSR-FG 2x') -Combo
Add-Choice $sec 'Dynamic MFG (XeFG)' 'AmdNrDynamicMfg' @('Off', 'On')
Add-Choice $sec 'Dynamic MFG target FPS' 'AmdNrMfgTargetFps' @('Auto', '60', '90', '120', '144', '165', '180', '240') -Combo
Add-Choice $sec 'XeFG frame pacing' 'AmdNrFgPacing' @('Auto', 'Low latency', 'Smooth (Extra pacing)')

$pNr = New-UiPage 'Neural' 'Choose a renderer and preset. Play checks for a model. Neural rendering uses extra GPU time.' 'E950' $true

# Status & inline Download card at top of the Neural Rendering page.
$nrStatusCard = New-Card '20,16'; $nrStatusCard.Margin = '0,0,0,22'
$nrStatusStack = New-Stack
$nrTopRow = New-Grid @('*', 'Auto')
$nrStTitle = New-Tb 'AMD-NR Packages & Runtimes' 16 'TextBrush' 'SemiBold'; $nrStTitle.FontFamily = Sty 'Display'
Reg-T $nrStTitle 'nr.cardTitle' 'AMD-NR Packages & Runtimes'
$nrStSub = New-Tb "Downloaded on demand into amdnr\ (not bundled in the jaxe zip). Offline single-player only." 12.5 'MutedBrush' -Wrap; $nrStSub.Margin = '0,3,0,0'
Reg-T $nrStSub 'nr.cardSub' "Downloaded on demand into amdnr\ (not bundled in the jaxe zip). Offline single-player only."
$nrStHead = Add-Kids (New-Stack) @($nrStTitle, $nrStSub)
$nrPopupBtn = New-Btn 'Download missing...' 'BtnAccent' 'E896'; $nrPopupBtn.VerticalAlignment = 'Center'
Reg-T $nrPopupBtn.Label 'nr.dlMissing' 'Download missing...'
$nrPopupBtn.Add_Click({ Show-AmdNrDownloadDialog (TL 'nr.dlgSub' 'Download or reinstall AMD-NR Suite, Mochi Direct D3D12 ACO runtime, Intel XeSS SDK (for XeSS frame generation 2x-6x), or the optional AMD-NR Launcher.') })
[void]$nrTopRow.Children.Add($nrStHead); [void]$nrTopRow.Children.Add((Set-Cell $nrPopupBtn 1))
$nrChipRow = New-Object Windows.Controls.WrapPanel; $nrChipRow.Margin = '0,12,0,10'
$script:nrChipSuite = New-Chip 'AMD-NR Suite: checking...' 'Surface2Brush' 'MutedBrush'; $script:nrChipSuite.Margin = '0,0,8,6'
$script:nrChipMochi = New-Chip 'Mochi ACO: checking...' 'Surface2Brush' 'MutedBrush'; $script:nrChipMochi.Margin = '0,0,8,6'
$script:nrChipXess  = New-Chip 'Intel XeSS: checking...' 'Surface2Brush' 'MutedBrush'; $script:nrChipXess.Margin = '0,0,8,6'
$script:nrChipLch   = New-Chip 'AMD-NR Launcher: checking...' 'Surface2Brush' 'MutedBrush'; $script:nrChipLch.Margin = '0,0,8,6'
[void](Add-Kids $nrChipRow @($script:nrChipSuite, $script:nrChipMochi, $script:nrChipXess, $script:nrChipLch))
$nrBtnRow = New-Object Windows.Controls.WrapPanel; $nrBtnRow.Margin = '0,2,0,0'
$script:nrDlSuiteBtn = New-Btn "Get AMD-NR Suite (430 MB)" 'Btn' 'E896'; $script:nrDlSuiteBtn.Margin = '0,0,8,6'
$script:nrDlMochiBtn = New-Btn "Get Mochi Runtime (121 MB)" 'Btn' 'E896'; $script:nrDlMochiBtn.Margin = '0,0,8,6'
$script:nrDlXessBtn  = New-Btn "Get Intel XeSS (60 MB)" 'Btn' 'E896'; $script:nrDlXessBtn.Margin = '0,0,8,6'
$script:nrDlLchBtn   = New-Btn "Get AMD-NR Launcher (76 MB)" 'BtnGhost' 'E896'; $script:nrDlLchBtn.Margin = '0,0,8,6'
$nrOpenDirBtn = New-Btn "Open amdnr\" 'BtnGhost' 'E8B7'; $nrOpenDirBtn.Margin = '0,0,0,6'
Reg-T $nrOpenDirBtn.Label 'nr.openDir' "Open amdnr\"
[void](Add-Kids $nrBtnRow @($script:nrDlSuiteBtn, $script:nrDlMochiBtn, $script:nrDlXessBtn, $script:nrDlLchBtn, $nrOpenDirBtn))
[void](Add-Kids $nrStatusStack @($nrTopRow, $nrChipRow, $nrBtnRow))
$nrStatusCard.Child = $nrStatusStack
# The package manager follows the two quick choices.

function Update-AmdNrStatusCard {
    if (-not $script:nrChipSuite) { return }
    $hasS = Test-AmdNr; $hasM = Test-AmdNrMochi; $hasX = Test-Xess; $hasL = Test-AmdNrLauncher
    # Show the version that is really installed, even when the download pin has moved on.
    $suiteVersion = try { (Read-NeuralStamp (Get-NeuralPackage 'suite')).Version } catch { '' }
    $mochiVersion = try { (Read-NeuralStamp (Get-NeuralPackage 'mochi')).Version } catch { '' }
    $installed = $suiteVersion
    foreach ($it in @(
        @($script:nrChipSuite, $hasS, ((TL 'nr.chip.suiteOn' 'AMD-NR Suite {0}: Installed') -f $suiteVersion), (TL 'nr.chip.suiteOff' 'AMD-NR Suite: Not installed (430 MB)')),
        @($script:nrChipMochi, $hasM, ((TL 'nr.chip.mochiOn' 'Mochi {0} ACO: Installed') -f $mochiVersion), (TL 'nr.chip.mochiOff' 'Mochi ACO: Not installed (121 MB)')),
        @($script:nrChipXess,  $hasX, (TL 'nr.chip.xessOn' 'Intel XeSS SDK: Installed'), (TL 'nr.chip.xessOff' 'Intel XeSS SDK: Not installed (60 MB)')),
        @($script:nrChipLch,   $hasL, (TL 'nr.chip.lchOn' 'AMD-NR Launcher: Installed'), (TL 'nr.chip.lchOff' 'AMD-NR Launcher: Optional (76 MB)'))
    )) {
        $ch = $it[0]; $ok = $it[1]
        $ch.Label.Text = $(if ($ok) { $it[2] } else { $it[3] })
        Res $ch 'Background' $(if ($ok) { 'GoodSoftBrush' } else { 'WarnSoftBrush' })
        Res $ch.Label 'Foreground' $(if ($ok) { 'GoodBrush' } else { 'WarnBrush' })
    }
    $script:nrDlSuiteBtn.Label.Text = $(if ($hasS) { TL 'nr.btn.suiteOn' 'Reinstall AMD-NR Suite' } else { TL 'nr.btn.suiteOff' 'Download AMD-NR Suite (430 MB)' })
    if ($hasS -and $installed -and $installed -ne $AmdNrVer) {
        $script:nrDlSuiteBtn.Label.Text += " ($AmdNrVer)"
    }
    $script:nrDlMochiBtn.Label.Text = $(if ($hasM) { TL 'nr.btn.mochiOn' 'Reinstall Mochi Runtime' } else { TL 'nr.btn.mochiOff' 'Download Mochi Runtime (121 MB)' })
    $script:nrDlXessBtn.Label.Text  = $(if ($hasX) { TL 'nr.btn.xessOn' 'XeSS Installed' } else { TL 'nr.btn.xessOff' 'Download Intel XeSS (60 MB)' })
    $script:nrDlLchBtn.Label.Text   = $(if ($hasL) { TL 'nr.btn.lchOn' 'Open AMD-NR Launcher' } else { TL 'nr.btn.lchOff' 'Download AMD-NR Launcher (76 MB)' })
}

function Invoke-AmdNrPackageDownload([string]$pkg, [switch]$Open) {
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first before downloading or updating AMD-NR files.' 'OK' 'Warning' | Out-Null; return $false }
    $ok = $false
    switch ($pkg) {
        'suite' {
            Show-Toast "Downloading AMD-NR Suite $AmdNrVer (430 MB)... please wait." 'E896'
            $ok = Get-AmdNr $true
            if ($ok) { Show-Toast "AMD-NR Suite $AmdNrVer installed into amdnr\." 'E73E' }
            else { Show-Msg "AMD-NR Suite could not be downloaded (offline or hash mismatch). Try again later." 'OK' 'Warning' | Out-Null }
        }
        'mochi' {
            Show-Toast "Downloading Mochi $AmdNrMochiVer ACO Runtime (121 MB)... please wait." 'E896'
            $ok = Get-AmdNrMochi $true
            if ($ok) { Show-Toast "Mochi $AmdNrMochiVer Direct D3D12 ACO runtime installed." 'E73E' }
            else { Show-Msg "Mochi runtime could not be downloaded (offline or hash mismatch). Try again later." 'OK' 'Warning' | Out-Null }
        }
        'xess' {
            Show-Toast "Downloading Intel XeSS SDK (60 MB)... please wait." 'E896'
            $ok = Get-Xess $true
            if ($ok) { Show-Toast "Intel XeSS SDK installed into bin\xess\." 'E73E' }
            else { Show-Msg "Intel XeSS SDK could not be downloaded (offline or hash mismatch). Try again later." 'OK' 'Warning' | Out-Null }
        }
        'launcher' {
            $installed = Test-AmdNrLauncher
            if ($installed) { Update-NeuralPackage 'launcher' }
            $ok = $installed
            if (-not $installed) {
                Show-Toast "Downloading AMD-NR Launcher $AmdNrLauncherVer (76 MB)... please wait." 'E896'
                $ok = Get-AmdNrLauncher $true
                if ($ok) { Show-Toast "AMD-NR Launcher installed into amdnr\." 'E73E' }
                else { Show-Msg "AMD-NR Launcher could not be downloaded (offline or hash mismatch). Try again later." 'OK' 'Warning' | Out-Null }
            }
            if ($ok -and ($installed -or $Open) -and -not $script:closing) {
                try { Start-Process -FilePath (Join-Path $AmdNrDir 'AMDNR-Launcher.exe') -WorkingDirectory $AmdNrDir -ErrorAction Stop }
                catch { $ok = $false; Show-Msg "Could not open AMD-NR Launcher. $($_.Exception.Message)" 'OK' 'Warning' | Out-Null }
            }
        }
    }
    Update-AmdNrStatusCard
    $ok
}

$script:nrDlSuiteBtn.Add_Click({ [void](Invoke-AmdNrPackageDownload 'suite') })
$script:nrDlMochiBtn.Add_Click({ [void](Invoke-AmdNrPackageDownload 'mochi') })
$script:nrDlXessBtn.Add_Click({ [void](Invoke-AmdNrPackageDownload 'xess') })
$script:nrDlLchBtn.Add_Click({ [void](Invoke-AmdNrPackageDownload 'launcher') })
$nrOpenDirBtn.Add_Click({ New-Item -ItemType Directory -Force $AmdNrDir | Out-Null; Start-Process $AmdNrDir })

function Show-AmdNrSetup($runtime, $models, $hasInput, $needPackage) {
    $width = [Math]::Min(610 * [Math]::Max(1.0, [double]$script:uiScaleNow), [Windows.SystemParameters]::WorkArea.Width)
    $dlg = New-UiDialog 'Set up neural rendering' $width
    $sp = New-Stack
    $native = $runtime -eq 'Native Mochi'
    $mochi = $native -or $runtime -eq 'Auto' -or $runtime -like 'Mochi*'
    $install = $mochi -and $needPackage -and ($models -or $hasInput)
    if ($install) {
        $reason = if ($models) { 'Jaxe found a model, but the Mochi runtime is missing.' }
                  else { 'Jaxe found nvngx_dlssnr.dll and needs the Mochi package to build the model.' }
        $steps = 'Download Mochi to finish setup and start the game with neural rendering.'
    } elseif ($mochi) {
        $reason = if ($hasInput) { 'Mochi could not build a model from the local nvngx_dlssnr.dll.' }
                  else { 'Jaxe could not find a model for neural rendering.' }
        $steps = "In AMD-NR Launcher, select bin\$([IO.Path]::GetFileName($Exe)), choose Mochi and click Install. This sets up OptiScaler in the same folder. Then press Play in Jaxe."
        $steps += "`n`nOr choose nvngx_dlssnr.dll (310.9.16 or 310.8.0) to let Jaxe build the model locally."
        if ($needPackage) { $steps += ' This downloads Mochi (121 MB).' }
    } else {
        $reason = "Jaxe could not find a complete $runtime installation."
        $steps = "In AMD-NR Launcher, select bin\$([IO.Path]::GetFileName($Exe)), choose $runtime and click Install. Then press Play in Jaxe."
    }
    if ($native) {
        $steps = if ($install) { 'Download Native Mochi (119 MB) for Jaxe and use the local model.' }
            else { 'Choose your own nvngx_dlssnr.dll (310.9.16 or 310.8.0). Jaxe prepares the model locally.' }
        if (!$install -and $needPackage) { $steps += ' This downloads Native Mochi (119 MB).' }
    }
    $title = New-Tb $reason 15 'TextBrush' 'SemiBold' -Wrap
    $body = New-Tb $steps 14 'TextBrush' -Wrap; $body.Margin = '0,12,0,12'; $body.LineHeight = 21
    $hint = New-Tb "Frame generation and upscaling work without neural rendering.`nTo stop prompts, set both Neural rendering and Neural runtime to Off." 13 'MutedBrush' -Wrap
    if ($native) { $hint.Text = TL 'nr.skip' 'Skipping keeps your upscaler and frame generation settings.' }
    [void](Add-Kids $sp @($title, $body, $hint))
    [void]$dlg.Body.Children.Add($sp)
    $click = { $w = [Windows.Window]::GetWindow($this); $w.Tag = $this.Tag; $w.Close() }
    $skip = Add-DialogButton $dlg 'Play without neural rendering' 'Btn' $click
    $skip.Tag = 'Skip'
    if ($install) {
        $label = if ($native) { 'Download Native Mochi (119 MB)' } else { 'Download Mochi (121 MB)' }
        $btn = Add-DialogButton $dlg $label 'BtnAccent' $click
        $btn.Tag = 'Install'
    } else {
        if ($mochi) {
            $btn = Add-DialogButton $dlg 'Choose DLL...' 'Btn' $click
            $btn.Tag = 'Choose'
        }
        if (!$native) {
            $label = if (Test-AmdNrLauncher) { 'Open AMD-NR Launcher' } else { 'Download & open (76 MB)' }
            $btn = Add-DialogButton $dlg $label 'BtnAccent' $click
            $btn.Tag = 'Launcher'
        }
    }
    [void]$dlg.Win.ShowDialog()
    [string]$dlg.Win.Tag
}

# Popup dialog shown automatically on the Neural Rendering page when required AMD-NR downloads are missing.
function Update-AmdNrDialogRows($rows) {
    foreach ($r in $rows) {
        $ok = switch ($r.Id) { 'suite' { Test-AmdNr } 'mochi' { Test-AmdNrMochi } 'xess' { Test-Xess } 'launcher' { Test-AmdNrLauncher } default { $false } }
        $r.Chip.Label.Text = $(if ($ok) { TL 'nr.installed' 'Installed' } else { TL 'nr.missing' 'Missing' })
        Res $r.Chip 'Background' $(if ($ok) { 'GoodSoftBrush' } else { 'WarnSoftBrush' })
        Res $r.Chip.Label 'Foreground' $(if ($ok) { 'GoodBrush' } else { 'WarnBrush' })
        $r.Btn.Style = Sty $(if ($ok) { 'BtnGhost' } else { 'BtnAccent' })
        $r.Btn.Label.Text = $(if ($ok) { $(if ($r.Id -eq 'launcher') { TL 'nr.open' 'Open' } else { TL 'nr.reinstall' 'Reinstall' }) } else { TL 'nr.download' 'Download' })
    }
    Update-AmdNrStatusCard
}
function Show-AmdNrDownloadDialog([string]$reason = '') {
    if ($script:compiling) { Show-Toast (TL 'ui.compileLater' 'Saved for the next launch. Its download can start when the shaders are done.') 'E946'; return }
    $dlg = New-UiDialog (TL 'nr.dlgTitle' 'AMD-NR Downloads') 640
    $sp = New-Stack
    $msg = if ($reason) { $reason } else { TL 'nr.dlgNote' 'Download the AMD-NR packages you need. Every archive is SHA-256 verified from 3zwr1/AMD-NR---OptiScaler and Intel XeSS GitHub releases.' }
    $note = New-Tb $msg 13 'MutedBrush' -Wrap; $note.LineHeight = 19; $note.Margin = '0,0,0,14'
    [void]$sp.Children.Add($note)
    $stLine = New-Tb '' 12.5 'AccentBrush' 'SemiBold' -Wrap; $stLine.Margin = '0,0,0,10'; $stLine.Visibility = 'Collapsed'
    [void]$sp.Children.Add($stLine)

    $pkgList = @(
        @{ Id = 'suite';    Name = "AMD-NR Suite ($AmdNrVer)";                Size = '430 MB'; Desc = (TL 'nr.pkg.suite' 'Core OptiScaler AMD-NR DLL, XeSS frame generation 2x-6x, FSR-RR 4.1.2, FSR 4 Fast Exact/Lossy & dlssnr-amd (Required).') }
        @{ Id = 'mochi';    Name = "Mochi Direct D3D12 ACO ($AmdNrMochiVer)"; Size = '121 MB'; Desc = (TL 'nr.pkg.mochi' 'Fast in-process Mochi neural rendering runtime (MochizukiNrRuntime.dll) for RDNA 2 / 3 / 4.') }
        @{ Id = 'xess';     Name = 'Intel XeSS SDK (3.0.2)';                  Size = '60 MB';  Desc = (TL 'nr.pkg.xess' 'Intel XeSS upscaler + XeFG + XeLL DLLs needed for 2x to 6x XeFG Multi-Frame Generation.') }
        @{ Id = 'launcher'; Name = "AMD-NR Launcher ($AmdNrLauncherVer)";     Size = '76 MB';  Desc = (TL 'nr.pkg.launcher' 'Optional official AMDNR tool for local NR model extraction, Play Anywhere & Desktop NR.') }
    )
    $rows = @()
    foreach ($pk in $pkgList) {
        $bd = New-Card '14,12'; $bd.Margin = '0,0,0,10'
        $g = New-Grid @('*', 'Auto')
        $tx = New-Stack; $tx.Margin = '0,0,14,0'
        $hd = New-Stack 'Horizontal'
        $nm = New-Tb "$($pk.Name)  ($($pk.Size))" 14 'TextBrush' 'SemiBold'
        $ch = New-Chip '' 'Surface2Brush' 'MutedBrush'; $ch.Margin = '10,0,0,0'
        [void](Add-Kids $hd @($nm, $ch))
        $ds = New-Tb $pk.Desc 12 'MutedBrush' -Wrap; $ds.Margin = '0,4,0,0'; $ds.LineHeight = 17
        [void](Add-Kids $tx @($hd, $ds))
        $bt = New-Btn (TL 'nr.download' 'Download') 'BtnAccent' 'E896'; $bt.VerticalAlignment = 'Center'; $bt.Tag = $pk.Id
        [void]$g.Children.Add($tx); [void]$g.Children.Add((Set-Cell $bt 1))
        $bd.Child = $g; [void]$sp.Children.Add($bd)
        $rows += [pscustomobject]@{ Id = $pk.Id; Chip = $ch; Btn = $bt }
    }
    [void]$dlg.Body.Children.Add($sp)
    $dlg.Win.Tag = @{ Rows = $rows; StLine = $stLine }
    foreach ($r in $rows) {
        $r.Btn.Add_Click({
            $w = [Windows.Window]::GetWindow($this); $parts = $w.Tag
            $id = [string]$this.Tag
            $parts.StLine.Text = (TL 'nr.dlRunning' 'Downloading {0}... keep this window open until finished.') -f $id; $parts.StLine.Visibility = 'Visible'
            $this.IsEnabled = $false
            try { $ok = Invoke-AmdNrPackageDownload $id } finally { $this.IsEnabled = $true }
            $parts.StLine.Text = $(if ($ok) { (TL 'nr.dlDone' 'Installed {0}.') -f $id } else { (TL 'nr.dlFail' 'Download of {0} did not finish.') -f $id })
            Update-AmdNrDialogRows $parts.Rows
        })
    }
    Update-AmdNrDialogRows $rows
    [void](Add-DialogButton $dlg (TL 'nr.dlAll' 'Download All Needed') 'BtnAccent' {
        $w = [Windows.Window]::GetWindow($this); $parts = $w.Tag
        $this.IsEnabled = $false
        try {
            foreach ($id in 'suite', 'mochi', 'xess') {
                $need = switch ($id) { 'suite' { -not (Test-AmdNr) } 'mochi' { -not (Test-AmdNrMochi) } 'xess' { -not (Test-Xess) } }
                if ($need) {
                    $parts.StLine.Text = (TL 'nr.dlWait' 'Downloading {0}... please wait.') -f $id; $parts.StLine.Visibility = 'Visible'
                    [void](Invoke-AmdNrPackageDownload $id)
                    Update-AmdNrDialogRows $parts.Rows
                }
            }
            $parts.StLine.Text = TL 'nr.dlAllReady' 'Packages installed. Jaxe checks for neural rendering models when you press Play.'
        } finally { $this.IsEnabled = $true }
    } 'E896')
    [void](Add-DialogButton $dlg (TL 'ui.close' 'Close') 'Btn' { [Windows.Window]::GetWindow($this).Close() })
    [void]$dlg.Win.ShowDialog()
}

$sec = New-UiSection $pNr 'Quick setup'
# Keep the saved 'On' value for the original AMD-NR route.
function Get-NeuralChoices {
    'Off'
    'On'
    if (($hw.IsAMD -and $hw.Gen -in 'RDNA3','RDNA4') -or $s.AmdNrQuickNr -eq 'Native Mochi') { 'Native Mochi' }
}
function Update-NeuralChoices {
    # The GPU check can finish before or after this page creates its combo.
    $key = 'AmdNrQuickNr'
    $choices[$key] = [string[]]@(Get-NeuralChoices)
    $combo = $boxes[$key]
    if (!$combo -or $combo.Items.Count -eq $choices[$key].Count) { return }
    if ($combo.Items.Count -gt $choices[$key].Count) {
        $combo.Items.RemoveAt($combo.Items.Count - 1)
    } else {
        $item = New-Object Windows.Controls.ComboBoxItem
        $item.Tag = 'Native Mochi'
        $item.Content = Get-OptDisplay $key $item.Tag
        [void]$combo.Items.Add($item)
    }
}
Add-Choice $sec 'Neural rendering' 'AmdNrQuickNr' @(Get-NeuralChoices) -Combo
Add-Choice $sec 'Preset' 'AmdNrQuickPreset' @('Quality', 'Balanced', 'Low latency', 'Custom')
$nrManagedHint = New-Tb '' 13 'MutedBrush' -Wrap
$nrManagedHint.Margin = '0,0,0,12'
[void]$pNr.Body.Children.Add($nrManagedHint)
[void]$pNr.Body.Children.Add($nrStatusCard)


$sec = New-UiSection $pNr 'Neural rendering: picture'
Add-Choice $sec 'Neural runtime' 'AmdNrRuntime' @('Off', 'Auto', 'Mochi (Direct D3D12 ACO)', 'lmxxf', 'Daniel NeuralHub') -Combo
Add-Choice $sec 'NR Style preset' 'AmdNrStyle' @('Auto', 'Standard', 'Natural', 'Cinematic', 'Balanced Cinema', 'Full Look') -Combo
Add-Choice $sec 'Neural placement' 'AmdNrPlacement' @('Before upscaling (Faster)', 'After upscaling (Sharper)') -Combo
Add-Choice $sec 'Neural passes' 'AmdNrPasses' @('1', '2', '3')
Add-Choice $sec 'NR working scale (Foveated/Scale)' 'AmdNrWorkingScale' @('Auto', '100%', '85%', '75%', '67%', '50%') -Combo
Add-Choice $sec 'Final Image Mode' 'AmdNrFinalImage' @('Off (Recommended)', 'On')
Add-Choice $sec 'NR Intensity' 'AmdNrIntensity' @('Auto', '0.25', '0.50', '0.75', '1.00', '1.25') -Combo
Add-Choice $sec 'Temporal stability' 'AmdNrTemporal' @('Auto', '0.35', '0.50', '0.65', '0.80', '0.95') -Combo

$sec = New-UiSection $pNr 'Neural rendering: protection and speed'
Add-Choice $sec 'Person & Face Protection' 'AmdNrSkinProtect' @('On', 'Off')
Add-Choice $sec 'Independent Skin Detail (Mochi)' 'AmdNrSkinIndep' @('On', 'Off')
Add-Choice $sec 'Silhouette Halo Guard' 'AmdNrHaloGuard' @('Auto', 'Off', '0.50', '0.65', '0.75')
Add-Choice $sec 'Model Interleave' 'AmdNrInterleave' @('Off', 'On (Faster)', 'Adaptive')
Add-Choice $sec 'Multi-pass Chained History' 'AmdNrChainedHist' @('Auto', 'On', 'Off')
Add-Choice $sec 'Runtime Fast Mode' 'AmdNrFastMode' @('Auto', 'On', 'Off')
Add-Choice $sec 'Dynamic NR resolution' 'AmdNrDynamicRes' @('Off', 'On')

$sec = New-UiSection $pNr 'Extras: FSR 4 Fast, lighting and look'
Add-Choice $sec 'FSR 4 Fast shaders (RX 6000/7000)' 'AmdNrFsr4Fast' @('Off (Stock)', 'Exact', 'Lossy', 'Exact Experimental', 'Lossy Experimental') -Combo
Add-Choice $sec 'AMD-NR RTGI' 'AmdNrRtgi' @('Off', 'Low', 'Medium', 'High')
Add-Choice $sec 'AMD-NR GI' 'AmdNrGi' @('Off', 'Low', 'Medium', 'High')
Add-Choice $sec 'AMD Look enhancement' 'AmdNrLook' @('Off', 'Auto', 'Subtle', 'Balanced', 'Vivid') -Combo
Add-Choice $sec 'Neural lighting' 'AmdNrNeuralLight' @('Auto', 'On', 'Off')

# Ray reconstruction (OtterRR, FSR-RR / WrongGPU-RR) hidden 2026-12-15: the title never asks for DLSS ray
# reconstruction, so neither has anything to work on (OtterRR loaded idle in three test sessions). Settings kept.
# $sec = New-UiSection $pNr 'Ray reconstruction (no effect in this game yet)'
# Add-Choice $sec 'OtterRR ray reconstruction (fastest on AMD)' 'AmdNrOtterRR' @('Off', 'On')
# Add-Choice $sec 'Ray Regeneration backend' 'AmdNrRayRegen' @('Off', 'Auto', 'FSR-RR (4.1.2)', 'WrongGPU-RR')
# Add-Choice $sec 'Allow Pre-RDNA4 (RX 6000/7000)' 'AmdNrRrPreRdna4' @('Auto', 'On', 'Off')
# Add-Choice $sec 'Path Traced profile' 'AmdNrRrPathTraced' @('Auto', 'On', 'Off')
# Add-Choice $sec 'Ray Regen skin smoothing' 'AmdNrRrSkinSmooth' @('Auto', 'On', 'Off')
# Add-Choice $sec 'Ray Regen stability bias' 'AmdNrRrStability' @('Auto', 'Default', 'Stable', 'Responsive')

$sec = New-UiSection $pNr 'Setup: AMD-NR suite, menu key and proxy'
Add-Choice $sec 'Enable AMD-NR Suite' 'AmdNrEnabled' @('Off', 'On')
Add-Choice $sec 'Proxy DLL slot' 'AmdNrProxy' @('winmm.dll', 'dxgi.dll', 'd3d12.dll', 'winhttp.dll', 'version.dll') -Combo
Add-Choice $sec 'In-game menu hotkey' 'AmdNrMenuKey' @('Home (default)', 'Insert', 'End', 'Page Up', 'Page Down', 'F11', 'F12', 'Pause')
Add-Choice $sec 'GPU spoofing' 'AmdNrSpoofing' @('Off (Recommended)', 'Auto')

Update-AmdNrStatusCard

$pFw = New-UiPage 'Frame warp' 'Camera turns shown at the moment the frame is displayed (like NVIDIA Reflex 2 Frame Warp, on any AMD card).' 'E7C1' $true
$sec = New-UiSection $pFw 'Frame warp'
Add-Choice $sec 'Frame warp' 'FwOn' @('Off', 'On')
Add-Choice $sec 'With frame generation' 'FwWithFg' @('Off', 'On')
$sec = New-UiSection $pFw 'Screen edges and strength'
Add-Choice $sec 'Edge fill' 'FwEdge' @('Inpaint', 'Stretch', 'Mirror', 'Fade', 'Black')
Add-Choice $sec 'Smoothing' 'FwSmooth' @('0%', '20%', '35%', '50%', '70%')
Add-Choice $sec 'Controller turn speed' 'FwPad' @('Off', '120', '160', '200', '260', '320')
Add-Choice $sec 'Overscan (zoom)' 'FwOverscan' @('0%', '2%', '4%', '6%', '8%', '10%')
Add-Choice $sec 'Strength' 'FwStrength' @('50%', '75%', '90%', '100%', '110%', '125%')
Add-Choice $sec 'Largest turn (degrees)' 'FwMaxDeg' @('2', '4', '6', '10', '15')
Add-Choice $sec 'Field of view (degrees)' 'FwFov' @('55', '60', '65', '70', '75', '80', '90')

$pCt = New-UiPage 'Controls' 'Controller, mouse and keyboard.' 'E7FC' $true
$sec = New-UiSection $pCt 'Input'
Add-Choice $sec 'Controls' 'Controls' @('Auto', 'Mouse and keyboard', 'Controller only', 'Steam Controller Support')
Add-Choice $sec 'Button icons' 'Prompts' @('Auto', 'Keyboard', 'PlayStation', 'Xbox')
Add-Choice $sec 'First-person view' 'FirstPerson' @('Off', 'On')

# Keep the existing Mods row and help in sync with any key picked inside VISE.
function Update-ViseMenuLabel {
    $key = Get-ViseMenuKey
    # Localized captions include a historical key. Always render the active one.
    $labels.ModMenu = (T 'lbl.ModMenu') -replace '\(VISE, [^)]+\)', "(VISE, $key)"
    $help.ModMenu = (T 'help.ModMenu').Replace('Insert', $key)
    $row = $script:uiRows['ModMenu']
    $row.SearchText = $null
    if ($row.Border) {
        $row.Label.Text = $labels.ModMenu
        $row.Hint.Text = Get-HelpHint 'ModMenu'
        Set-RowHelp $row (Test-AutoHideHelp)
    }
}
$pMo = New-UiPage 'Mods' 'Mod menus, multiplayer and the mods folder.' 'E74C' $true
$sec = New-UiSection $pMo 'Mods and content'
Add-Choice $sec 'Mod menu (VISE, Insert)' 'ModMenu' @('Off', 'On')
Update-ViseMenuLabel
Add-Choice $sec 'Kerosene menu' 'Kerosene' @('Off', 'On')
Add-Choice $sec 'Kerosene updates' 'KeroseneChannel' @('Jaxe managed', 'Latest upstream') -Combo
Add-Choice $sec 'Multiplayer (FasterMP, F7)' 'Multiplayer' @('Off', 'On')
Add-Choice $sec 'Mods (mods folder)' 'Mods' @('Off', 'On')
Add-Choice $sec 'Ultimate edition' 'Ultimate' @('Off', 'On')
Add-Choice $sec 'Repair own OptiScaler (XeSS)' 'FixOwnOpti' @('On', 'Off')
$sec = New-UiSection $pMo 'Community mods'
Add-Choice $sec 'Prone Firing (F3)' 'AddProne' @('Off', 'On')
Add-Choice $sec 'VI Emotes (needs VISE)' 'AddEmotes' @('Off', 'On')
Add-Choice $sec 'The Contractor (needs VISE)' 'AddContractor' @('Off', 'On')
Add-Choice $sec 'Protagonist Swap (F5)' 'AddProtagonist' @('Off', 'On')
Add-Choice $sec 'Leonida Exchange (needs VISE)' 'AddLeonida' @('Off', 'On')
Add-Choice $sec 'PandaMart' 'AddPandaMart' @('Off', 'On')
Add-Choice $sec 'Vice Hustling (needs VISE)' 'AddHustling' @('Off', 'On')
Add-Choice $sec 'ViceGarage (needs VISE)' 'AddGarage' @('Off', 'On')
Add-Choice $sec 'ViceNet (needs VISE)' 'AddViceNet' @('Off', 'On')
Add-Choice $sec 'Update community mods by themselves' 'AddAutoUpdate' @('Off', 'On')

$pSy = New-UiPage 'System' 'Window, overlay, shaders and advanced switches.' 'E713' $true
$sec = New-UiSection $pSy 'Launcher'
Add-Choice $sec 'Theme' 'Theme' @($script:uiThemes.Keys) -Swatch
Add-Choice $sec 'Language' 'Language' @($LangShow.Values | ForEach-Object { [string]$_ }) -Combo
Add-Choice $sec 'UI scale' 'UiScale' @('Auto', '75%', '85%', '100%', '115%', '125%', '150%')
Add-Choice $sec 'Auto-hide help bar' 'AutoHideHelp' @('Off', 'On')
Add-Choice $sec 'Discord Rich Presence' 'DiscordPresence' @('Off', 'On')
$sec = New-UiSection $pSy 'Game window and overlay'
Add-Choice $sec 'Window' 'Window' @('Borderless', 'Fullscreen', 'Windowed', 'Borderless (No Signal fix)')
Add-Choice $sec 'F1 overlay at start' 'Overlay' @('Off', 'On')
Add-Choice $sec 'F1 overlay position' 'OverlayCorner' @('Top left', 'Top right', 'Bottom left', 'Bottom right')
Add-Choice $sec 'Startup screens' 'Intro' @('Skip', 'Play')
$sec = New-UiSection $pSy 'Shaders'
Add-Choice $sec 'Shader compiles in play' 'Compile' @('Complete', 'Smooth')
Add-Choice $sec 'Shader build threads' 'CompileThreads' @('Auto', 'Max', 'Fewer', 'Few')
Add-Choice $sec 'Shader optimizer' 'ShaderOptimizer' @('Auto', 'Original', 'Split Joins', 'PLACE', 'Combined') -Combo
Add-Choice $sec 'Shader wave width' 'WaveWidth' @('Auto', '32', '64')
$sec = New-UiSection $pSy 'Legacy hardware and low memory'
Add-Choice $sec 'Hardware support' 'SupportPack' @('Auto', 'Custom', 'Off')
Add-Choice $sec 'Late storage reads' 'PackStorage' @('Off', 'On')
Add-Choice $sec 'Smaller texture pools' 'PackTextures' @('Off', 'On')
Add-Choice $sec 'Idle RAM release' 'PackRam' @('Off', 'On')
Add-Choice $sec 'Audio decoding' 'PackApu' @('Off', 'On')
Add-Choice $sec 'Audio reverb' 'PackDsp' @('Off', 'On')
$sec = New-UiSection $pSy 'Diagnostics'
Add-Choice $sec 'Crash data' 'CrashData' @('Off', 'Next game', 'On')
Add-Choice $sec 'Debug mode' 'DebugMode' @('Off', 'On')
# Local advanced fallback. Never share this override with another adapter via settings or slots.
Add-Choice $sec 'Generic GPU profile (advanced)' 'GenericProfile' @('Off', 'On')
if ($ReportUrl) { Add-Choice $sec 'Crash reports' 'CrashReports' @('Ask', 'Always', 'Never') }
# Advanced switches: free text (KEY=value;KEY=value), with the Switches reference one click away.
$exRec = New-UiRow $sec 'Advanced switches' 'Extra'
Initialize-SettingRow $exRec
$exP = New-Stack 'Horizontal'
$xt = New-Object Windows.Controls.TextBox; $xt.Text = $s.Extra; $xt.Width = $script:uiCtlW - 104; $xt.FontFamily = Sty 'Mono'; $xt.FontSize = 12.5; $xt.Tag = 'Extra'
$xt.ToolTip = 'KEY=value;KEY=value'
$script:savedExtra = $xt.Text.Trim()
$xtBtn = New-Object Windows.Controls.Button; $xtBtn.Style = Sty 'Btn'; $xtBtn.Width = 42; $xtBtn.Padding = '0'; $xtBtn.Margin = '10,0,0,0'
$xtBtn.Content = New-Glyph 'E8FD' 14 ''; $xtBtn.ToolTip = (T 'btn.switches')
$xtBtn.Add_Click({ Show-SwitchesGuide })
$xtCopy = New-Object Windows.Controls.Button; $xtCopy.Style = Sty 'Btn'; $xtCopy.Width = 42; $xtCopy.Padding = '0'; $xtCopy.Margin = '10,0,0,0'
$xtCopy.Content = New-Glyph 'E8C8' 14 ''; $xtCopy.ToolTip = TL 'sw.copy' 'Copy Extra'
$xtCopy.Add_Click({ Show-Toast (Copy-ExtraSwitches) 'E8C8' })
[void](Add-Kids $exP @($xt, $xtBtn, $xtCopy))
Add-RowControl $exRec $exP
$exRec.Ctl = $xt
$xt.Add_TextChanged({ Invoke-RowChanged 'Extra' })

# Reset tab (Graphics, Detail, System), and on System the Controls and Switches references.
function Reset-Tab($pg) {
    if ((Show-Msg (TL 'msg.resetTab' 'Reset all settings on this tab back to defaults?') 'YesNo' 'Question') -ne 'Yes') { return }
    $script:ready = $false
    try {
        foreach ($k in @($choices.Keys)) {
            if ($k -eq 'Theme' -or $k -eq 'Language' -or $keyPage[$k] -ne $pg.Key) { continue }
            $s[$k] = if (@($choices[$k]) -contains 'Profile') { 'Profile' } else { $Defaults[$k] }
            Set-Val $k
        }
        if ($keyPage['Extra'] -eq $pg.Key) { $s.Extra = ''; $xt.Text = '' }
    } finally { $script:ready = $true }
    Read-Form; Save-Settings $s; Show-Tier
    Show-Toast ((TL 'ui.tabReset' '{0} is back to its defaults.') -f (T ('nav.' + $pg.Key))) 'E777'
}
foreach ($rp in $pGr, $pDe, $pNr, $pSy) {
    $rb = New-Btn 'Reset tab' 'BtnGhost' 'E777'; $rb.Tag = $rp.Key; Reg-T $rb.Label 'btn.resetTab'
    $rb.Add_Click({ Reset-Tab (Get-PageByKey ([string]$this.Tag)) })
    [void]$rp.Acts.Children.Add($rb)
}
$ctlBtn = New-Btn 'Keybinds' 'Btn' 'E765'; $ctlBtn.Margin = '0,0,8,0'
Reg-T $ctlBtn.Label 'btn.controls' $null '' 'Text' { param($v) ($v -replace '^\?\s*', '') }
$ctlBtn.Add_Click({ Show-ControlsGuide })
$swBtn = New-Btn 'Switches' 'Btn' 'E8FD'; $swBtn.Margin = '0,0,8,0'; Reg-T $swBtn.Label 'btn.switches'
$swBtn.Add_Click({ Show-SwitchesGuide })
$pSy.Acts.Children.Insert(0, $ctlBtn); $pSy.Acts.Children.Insert(1, $swBtn)
# The same ? Keybinds guide from the Controls page, where players look for the keys.
$ctBtn = New-Btn 'Keybinds' 'Btn' 'E765'; $ctBtn.Margin = '0,0,8,0'
Reg-T $ctBtn.Label 'btn.controls' $null '' 'Text' { param($v) ($v -replace '^\?\s*', '') }
$ctBtn.Add_Click({ Show-ControlsGuide })
$pCt.Acts.Children.Insert(0, $ctBtn)


# =============================== Tools ===============================
$pTo = New-UiPage 'Tools' 'Shaders, saves, logs and updates.' 'E90F'
$script:uiToolGrids = New-Object Collections.ArrayList
$script:uiToolGroups = @{}
$script:uiToolCards = New-Object Collections.ArrayList
function Get-ToolGroup([string]$name) {
    if ($script:uiToolGroups.ContainsKey($name)) { return $script:uiToolGroups[$name] }
    $h = New-Eyebrow $name; Reg-T $h ('sec.' + $name) $name '' 'Text' { param($v) $v.ToUpper() }
    $grid = New-Object Windows.Controls.Primitives.UniformGrid; $grid.Columns = 2; $grid.Margin = '-7,0,-7,22'; $grid.Tag = $h
    [void](Add-Kids $pTo.Body @($h, $grid))
    [void]$script:uiToolGrids.Add($grid)
    $script:uiToolGroups[$name] = $grid
    $grid
}
function Show-IdentityPicker {
    if (Get-Process jaxe,jaxe-rx6000 -ErrorAction SilentlyContinue) {
        Show-Msg (TL 'msg.repairBusy' 'Close the game and shader compiler first.') | Out-Null
        return
    }
    Set-SaveIdentity (Get-ActiveIdentity)
    $dlg = New-UiDialog (TL 'tool.Save Profiles' 'Save Profiles') 730
    $stack = New-Stack
    $list = New-Object Windows.Controls.ComboBox
    $list.DisplayMemberPath = 'Name'
    $list.ItemsSource = @(Get-SaveIdentities)
    $list.SelectedValuePath = 'Id'
    $list.SelectedValue = Get-ActiveIdentity
    $list.Margin = '0,8,0,14'
    $name = New-Object Windows.Controls.TextBox
    $name.MaxLength = 24
    $name.Margin = '0,8,0,12'
    $msg = New-Tb '' 12.5 'BadBrush' -Wrap
    [void](Add-Kids $stack @(
        (New-Tb (TL 'save.choose' 'Choose a profile for Play and save backups.') 13 'TextBrush' -Wrap),
        $list,
        (New-Tb (TL 'save.name' 'Name for a new profile, a copy of the active saves, or a rename') 13 'TextBrush' -Wrap),
        $name, $msg))
    [void]$dlg.Body.Children.Add($stack)
    $dlg.Win.Tag = @{List=$list; Name=$name; Msg=$msg}
    foreach ($action in 'New','Copy active','Rename','Select') {
        $style = if ($action -eq 'Select') { 'BtnAccent' } else { 'Btn' }
        $button = Add-DialogButton $dlg (TL "save.$action" $action) $style {
            $w = [Windows.Window]::GetWindow($this)
            $parts = $w.Tag
            $id = $parts.List.SelectedValue
            try {
                switch ($this.Tag) {
                    'New' { $id = New-SaveIdentity $parts.Name.Text }
                    'Copy active' { $id = New-SaveIdentity $parts.Name.Text -CopyCurrent }
                    'Rename' { $id = New-SaveIdentity $parts.Name.Text -RenameId $id }
                }
                Set-SaveIdentity $id -Persist
                $w.Close()
                Set-StatusLine
            } catch { $parts.Msg.Text = $_.Exception.Message }
        }
        $button.Tag = $action
    }
    [void]$dlg.Win.ShowDialog()
}

function Start-ReviewedPlay([switch]$Replay) {
    if ($script:gameRunning -or $script:bgBusy) { return }
    Read-Form
    try {
        $started = Start-Game $s $hw -Review -Replay:$Replay | Where-Object { $_ -is [Diagnostics.Process] } | Select-Object -Last 1
        if ($started) {
            $script:playProcess = $started
            $script:restartPids = @()
            Update-GameRunning
        }
    } catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
}

function Invoke-BindingTransfer([switch]$Import) {
    if (Get-Process jaxe,jaxe-rx6000 -ErrorAction SilentlyContinue) {
        Show-Msg (TL 'msg.repairBusy' 'Close the game and shader compiler first.') | Out-Null
        return
    }
    Read-Form
    if ($Import) { $picker = New-Object Microsoft.Win32.OpenFileDialog }
    else { $picker = New-Object Microsoft.Win32.SaveFileDialog }
    $picker.Filter = 'Bindings (*.ini)|*.ini'
    if (!$picker.ShowDialog()) { return }
    if (!$Import -and [IO.File]::Exists($picker.FileName)) {
        Show-Msg (TL 'bindings.exists' 'Choose a new file name for the export.') | Out-Null
        return
    }
    try {
        $mode = if ($Import) { '--import ' } else { '' }
        $info = [Diagnostics.ProcessStartInfo]::new($ExeMain, ('bindings ' + $mode + '"' + $picker.FileName + '"'))
        $info.WorkingDirectory = $Root
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardError = $true
        $info.RedirectStandardOutput = $true
        $info.EnvironmentVariables.Remove('JAXE_MNK_BINDINGS')
        $custom = (Get-Launch $hw $s).Env.JAXE_MNK_BINDINGS
        if ($custom) { $info.EnvironmentVariables['JAXE_MNK_BINDINGS'] = $custom }
        $process = [Diagnostics.Process]::Start($info)
        try {
            $errors = $process.StandardError.ReadToEndAsync()
            $output = $process.StandardOutput.ReadToEnd()
            $process.WaitForExit()
            if ($process.ExitCode) { throw $errors.Result }
            Show-Msg ((TL 'bindings.done' 'Bindings saved.') + [Environment]::NewLine + $output) | Out-Null
        } finally { $process.Dispose() }
    } catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
}


# The launcher runs on Windows PowerShell 5 as well as PS7. Avoid a
# PowerShell pipeline per cache entry and never expand archive paths.
function Initialize-ShaderTransfer {
    if ('JaxeShaderTransfer' -as [type]) { return }
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading.Tasks;
public static class JaxeShaderTransfer {
    static readonly Regex Key = new Regex(@"\A[0-9a-f]{64}\z");
    const int MaxBytes = 32 * 1024 * 1024;
    static void Check(bool valid) {
        if (!valid) throw new InvalidDataException("Invalid or incompatible shader archive.");
    }
    static void Local(string item) {
        Check((File.GetAttributes(item) & FileAttributes.ReparsePoint) == 0);
    }
    static bool Translated(byte[] b) {
        return b.Length >= 44 && BitConverter.ToUInt32(b,0)==0x31485356 &&
            BitConverter.ToUInt32(b,8)<=b.Length-12 && BitConverter.ToUInt32(b,12)==0x43425844;
    }
    public static Task<int> Run(string dir,string file,string tag,bool restore) {
        return Task.Run(() => Transfer(dir,file,tag,restore));
    }
    public static int Transfer(string dir,string file,string tag,bool restore) {
        Check(tag.Length>0 && tag.Length<1024);
        byte[] header=Encoding.UTF8.GetBytes("JaxeShaders1\n"+tag+"\n");
        Directory.CreateDirectory(dir);
        Local(dir);
        int n=0;
        using (var sha=SHA256.Create()) {
            if (!restore) {
                string tmp=file+"."+Guid.NewGuid().ToString("N")+".partial";
                try {
                    using(var w=new BinaryWriter(new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None))) {
                        w.Write(header);
                        for (int i=0;i<256;i++) {
                            string prefix=i.ToString("x2"), folder=Path.Combine(dir,prefix);
                            if (!Directory.Exists(folder)) continue;
                            Local(folder);
                            foreach(string path in Directory.EnumerateFiles(folder)) {
                                string key=prefix+Path.GetFileName(path);
                                if (!Key.IsMatch(key)) continue;
                                Local(path);
                                if (new FileInfo(path).Length>MaxBytes) continue;
                                byte[] payload=File.ReadAllBytes(path);
                                if (!Translated(payload)) continue;
                                byte[] id=Encoding.ASCII.GetBytes(key);
                                w.Write(payload.Length);
                                w.Write(id);
                                w.Write(payload);
                                sha.Initialize();
                                sha.TransformBlock(id,0,id.Length,id,0);
                                sha.TransformFinalBlock(payload,0,payload.Length);
                                w.Write(sha.Hash);
                                Check(++n<=2000000 && w.BaseStream.Position<64L*1024*1024*1024);
                            }
                        }
                        Check(n>0);
                        w.Write(0);
                        w.Write(n);
                    }
                    File.Move(tmp,file);
                } finally { if (File.Exists(tmp)) File.Delete(tmp); }
                return n;
            }
            // Validate the entire stream first. Keep it open exclusively for
            // both passes. Add missing shards atomically, never replace one.
            using(var r=new BinaryReader(new FileStream(file,FileMode.Open,FileAccess.Read,FileShare.None))) {
                Check(r.BaseStream.Length<64L*1024*1024*1024+8);
                foreach(byte b in header) Check(r.ReadByte()==b);
                for (int pass=0;pass<2;pass++) {
                    r.BaseStream.Position=header.Length;
                    int count=0;
                    while (true) {
                        int len=r.ReadInt32();
                        if (len==0) break;
                        Check(len>=44 && len<=MaxBytes && ++count<=2000000);
                        byte[] id=r.ReadBytes(64);
                        string key=Encoding.ASCII.GetString(id);
                        Check(Key.IsMatch(key));
                        byte[] payload=r.ReadBytes(len);
                        Check(payload.Length==len && Translated(payload));
                        if (pass==0) {
                            sha.Initialize();
                            sha.TransformBlock(id,0,id.Length,id,0);
                            sha.TransformFinalBlock(payload,0,payload.Length);
                            foreach(byte b in sha.Hash) Check(r.ReadByte()==b);
                            continue;
                        }
                        r.BaseStream.Position+=32;
                        string folder=Path.Combine(dir,key.Substring(0,2));
                        Directory.CreateDirectory(folder);
                        Local(folder);
                        string path=Path.Combine(folder,key.Substring(2));
                        if (File.Exists(path)) continue;
                        string tmp=path+"."+Guid.NewGuid().ToString("N")+".partial";
                        try {
                            using(var output=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None)) {
                                output.Write(payload,0,len);
                            }
                            File.Move(tmp,path);
                            n++;
                        } finally { if (File.Exists(tmp)) File.Delete(tmp); }
                    }
                    Check(count>0 && r.ReadInt32()==count && r.BaseStream.Position==r.BaseStream.Length);
                }
            }
        }
        return n;
    }
}
'@
}

function Get-PortablePaths {
    if (!$TitleId -or $TitleId -notmatch '^[0-9a-f]{1,16}$') { throw 'Select the game first.' }
    $dir = Join-Path $DataRoot $TitleId
    $binding = Join-Path $Bin 'bindings.ini'
    if (![IO.File]::Exists($binding)) { $binding = Join-Path $env:LOCALAPPDATA 'jaxe\bindings.ini' }
    $paths = [ordered]@{ 'bindings.ini' = $binding; 'order.ini' = "$Root\mods\order.ini" }
    foreach ($name in 'settings.ini','hud.ini','profiles.ini','pad.ini','launcher-wrote.ini') {
        $paths[$name] = Join-Path $dir $name
    }
    $paths
}
function Get-PortableSlots($inputSlots) {
    $out = [ordered]@{}
    foreach ($num in 1..5) {
        $item = $inputSlots."Slot$num"
        if (!$item.Settings) { continue }
        $values = [ordered]@{}
        foreach ($p in $item.Settings.PSObject.Properties) {
            if ($choices.Contains($p.Name) -and $p.Name -notin 'CrashReports','CrashData','GraphicsDriver','GenericProfile','LegacyGpu','SupportPack','PackStorage','PackTextures','PackRam','PackApu','PackDsp' -and [string]$p.Value -in $choices[$p.Name]) {
                $values[$p.Name] = [string]$p.Value
            }
        }
        $profile = if ($item.Profile -in $SeriesProfiles) { [string]$item.Profile } else { 'Auto' }
        $out["Slot$num"] = @{Name=([string]$item.Name -replace '[\x00-\x1f]',''); Settings=$values; Profile=$profile; Extra=''}
    }
    $out
}
function Export-PortableProfile($path,$settings) {
    $files = [ordered]@{}
    $paths = Get-PortablePaths
    foreach ($name in $paths.Keys) {
        $file = $paths[$name]
        if (![IO.File]::Exists($file)) { continue }
        $info = [IO.FileInfo]::new($file)
        if ($info.Length -gt 1MB -or ($info.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw "Invalid $name" }
        $files[$name] = [IO.File]::ReadAllText($file)
    }
    $doc = @{ Version=1; Title=$TitleId; Files=$files; Profile=$settings.Profile
        Launcher=@(Write-LauncherSettings $settings ''); Slots=(Get-PortableSlots (Get-ProfileSlots)) }
    Write-ProfileRecord $path (ConvertTo-Json $doc -Depth 9)
}
function Import-PortableProfile($path,$settings) {
    if ([IO.FileInfo]::new($path).Length -gt 16MB) { throw 'Profile too large.' }
    $doc = ConvertFrom-Json -InputObject ([IO.File]::ReadAllText($path))
    if ($doc.Version -ne 1 -or $doc.Title -cne $TitleId -or !$doc.Launcher) { throw 'Incompatible profile.' }
    $targets = Get-PortablePaths
    $pending = [ordered]@{}
    foreach ($p in $doc.Files.PSObject.Properties) {
        if (!$targets.Contains($p.Name) -or $p.Value -isnot [string] -or $p.Value.Length -gt 1MB -or $p.Value.Contains([char]0)) { throw 'Invalid configuration record.' }
        $pending[$targets[$p.Name]] = $p.Value
    }
    $next = [ordered]@{}
    foreach ($k in $settings.Keys) { $next[$k] = $settings[$k] }
    $tmp = [IO.Path]::GetTempFileName()
    try {
        $doc.Launcher | Set-Content -LiteralPath $tmp -Encoding UTF8
        if (!(Import-LauncherSettings $next $tmp)) { throw 'No compatible settings.' }
    } finally { [IO.File]::Delete($tmp) }
    if ($doc.Profile -eq 'Auto' -or $doc.Profile -in $SeriesProfiles) { $next.Profile = [string]$doc.Profile }
    $slots = Get-PortableSlots $doc.Slots
    if ($slots.Count) { $pending[$ProfFile] = ConvertTo-Json $slots -Depth 7 }
    $pending[$script:Ini] = [string][char]0xfeff + (($next.GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" }) -join [Environment]::NewLine)
    $backup = Join-Path $Root ("profile-backups\" + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($backup)
    $saved = @{}; $done = @()
    foreach ($dest in $pending.Keys) {
        if (![IO.File]::Exists($dest)) { continue }
        if ([IO.File]::GetAttributes($dest) -band [IO.FileAttributes]::ReparsePoint) { throw 'Linked configuration file.' }
        $saved[$dest] = Join-Path $backup ([IO.Path]::GetFileName($dest))
        [IO.File]::Copy($dest,$saved[$dest])
    }
    try {
        foreach ($dest in $pending.Keys) {
            Write-ProfileRecord $dest $pending[$dest]
            $done += $dest
        }
    } catch {
        foreach ($dest in $done) {
            if ($saved[$dest]) { [IO.File]::Copy($saved[$dest],$dest,$true) }
            else { [IO.File]::Delete($dest) }
        }
        throw
    }
    foreach ($k in $next.Keys) { $settings[$k] = $next[$k] }
    $backup
}

function Invoke-ShaderArchive($engine, $folder, $path, $tag, $restore) {
    if ($restore) {
        $reader = [IO.File]::OpenRead($path)
        try {
            $head = [byte[]]::new(13)
            if ($reader.Read($head,0,$head.Length) -ne $head.Length) { throw 'Incomplete shader archive.' }
        } finally { $reader.Dispose() }
        if ([Text.Encoding]::ASCII.GetString($head) -ceq "JaxeShaders1`n") {
            Initialize-ShaderTransfer
            $task = [JaxeShaderTransfer]::Run((Join-Path $folder 'shaders'),$path,$tag,$true)
            while (!$task.IsCompleted) { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 80 }
            return $task.GetAwaiter().GetResult()
        }
    }
    $identity = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($tag))
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = $engine
    $info.Arguments = 'shader-archive "{0}" "{1}" {2}' -f $folder.TrimEnd('\'),$path,$identity
    if ($restore) { $info.Arguments += ' --restore' }
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $proc = [Diagnostics.Process]::Start($info)
    try {
        $output = $proc.StandardOutput.ReadToEndAsync()
        $errors = $proc.StandardError.ReadToEndAsync()
        while (!$proc.WaitForExit(80)) { [Windows.Forms.Application]::DoEvents() }
        if ($proc.ExitCode -ne 0) { throw ("Shader archive failed. " + $errors.Result.Trim()) }
        return [int]($output.Result.Trim().Split([char]10)[-1])
    } finally { $proc.Dispose() }
}

function Invoke-PortableTransfer([switch]$Shaders) {
    if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue) {
        Show-Msg (TL 'msg.repairBusy' 'Close the game and shader compiler first.') | Out-Null
        return
    }
    Read-Form
    $ext = if ($Shaders) { 'jaxeshaders' } else { 'jaxeprofile' }
    $label = if ($Shaders) { TL 'tool.Shader Archive' 'Shader Archive' } else { TL 'tool.Portable Profile' 'Portable Profile' }
    $mode = Show-Msg $label 'YesNoCancel' 'Question' @{ Yes=(TL 'portable.out' 'Export'); No=(TL 'portable.in' 'Import') }
    if ($mode -notin 'Yes','No') { return }
    $restore = $mode -eq 'No'
    $picker = if ($restore) { New-Object Microsoft.Win32.OpenFileDialog } else { New-Object Microsoft.Win32.SaveFileDialog }
    $picker.Filter = "$label (*.$ext)|*.$ext"
    if (!(Show-FileDialog $picker)) { return }
    $path = $picker.FileName
    try {
        if (!$restore -and [IO.File]::Exists($path)) { throw (TL 'bindings.exists' 'Choose a new file name for the export.') }
        if ($restore -and (Show-Msg (TL 'portable.confirm' 'Only import your own trusted backup. Continue?') 'YesNo' 'Warning') -ne 'Yes') { return }
        if ($Shaders) {
            if (!$hw.Gpu -or !$hw.DriverVersion -or !$TitleId) { throw 'Unknown adapter, driver or title.' }
            $tag = @($TitleId,$hw.Gpu,$hw.DriverVersion,(Get-FileHash -LiteralPath $ExeMain -Algorithm SHA256).Hash) -join '|'
            $script:uiWin.IsEnabled = $false
            try {
                $count = Invoke-ShaderArchive $ExeMain $Cache $path $tag $restore
            } finally { $script:uiWin.IsEnabled = $true }
            Show-Msg "$label ($count)" | Out-Null
        } elseif ($restore) {
            $saved = Import-PortableProfile $path $s
            $script:ready = $false
            try { foreach ($k in @($choices.Keys)) { Set-Val $k } } finally { $script:ready = $true }
            if ([string]$s.Theme -ne $script:CurTheme) { Switch-Theme ([string]$s.Theme) }
            Apply-Language; Update-SlotButtons; Show-Tier
            Show-Msg "$label - $saved" | Out-Null
        } else {
            Export-PortableProfile $path $s
            Show-Msg "$label - $path" | Out-Null
        }
    } catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
}

function Get-CacheInventory($dir, $only) {
    $ErrorActionPreference = 'Stop'
    $base = [IO.Path]::GetFullPath($dir).TrimEnd('\')
    $patterns = [ordered]@{
        'pipelines\blobs' = '^[0-9a-f]{2}\\[0-9a-f]{30}$'
        shaders = '^[0-9a-f]{2}\\[0-9a-f]{62}$'
        dstorage = '^(data|index)\.bin$'
        images = '^jaxe-image-[0-9a-f]{16}\.dll$'
    }
    $result = [ordered]@{}
    foreach ($group in $patterns.Keys) {
        if ($only -and $only -ne $group) { continue }
        $target = [IO.Path]::GetFullPath("$base\$group")
        if (!$target.StartsWith("$base\",[StringComparison]::OrdinalIgnoreCase) -or ![IO.Directory]::Exists($target)) { continue }
        $valid = $true
        $node = [IO.DirectoryInfo]::new($target)
        while ($node) {
            if ($node.Attributes -band [IO.FileAttributes]::ReparsePoint) { $valid = $false; break }
            $node = $node.Parent
        }
        if (!$valid) { continue }
        $bytes = 0L
        $count = 0
        $folders = [Collections.Generic.Stack[string]]::new()
        $folders.Push($target)
        while ($folders.Count) {
            foreach ($item in [IO.DirectoryInfo]::new($folders.Pop()).EnumerateFileSystemInfos()) {
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { $valid = $false; continue }
                $name = $item.FullName.Substring($target.Length+1)
                if ($item.Attributes -band [IO.FileAttributes]::Directory) {
                    if ($group -in 'shaders','pipelines\blobs' -and $name -match '^[0-9a-f]{2}$') { $folders.Push($item.FullName) }
                    else { $valid = $false }
                } else {
                    if ($name -notmatch $patterns[$group]) { $valid = $false }
                    $count++
                    $bytes += $item.Length
                }
            }
        }
        if ($group -eq 'dstorage' -and $count -ne 2) { $valid = $false }
        $result[$group] = @{ Path = $target; Bytes = $bytes; Count = $count; Safe = $valid -and $count -gt 0 }
    }
    $result
}

function Clear-CacheGroup($dir, $group) {
    if (!$group -or !(Test-Path -LiteralPath "$dir\pipelines\created-pipelines.bin" -PathType Leaf)) { throw 'No Jaxe pipeline list found.' }
    $record = (Get-CacheInventory $dir $group)[$group]
    if (!$record.Safe) { throw 'The folder contains unknown files, links or no disposable data.' }
    if (Get-Process jaxe,jaxe-rx6000,jaxe-rx6000-auto,jaxe-irradiance-limit -ErrorAction SilentlyContinue) { throw 'Close the game first.' }
    Add-Type -AssemblyName Microsoft.VisualBasic
    [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory($record.Path,'OnlyErrorDialogs','SendToRecycleBin','ThrowException')
}

function Show-CacheInventory {
    Start-UiRead 'breakdown' (Get-Command Get-CacheInventory).ScriptBlock @($Cache, '') {
        param($groups)
        if (!$groups -or !$groups.Count) { Show-Msg 'No cache groups found.' | Out-Null; return }
        $dlg = New-UiDialog (TL 'tool.Cache Storage' 'Cache Storage') 530
        $stack = New-Stack
        [void]$dlg.Body.Children.Add($stack)
        [void]$stack.Children.Add((New-Tb (TL 'tooldesc.Cache Storage' 'Measure each cache and recycle one group. Pipeline lists stay intact.') -Wrap))
        foreach ($group in $groups.Keys) {
            $record = $groups[$group]
            $button = New-Btn ('{0}   {1:N1} MiB   ({2:N0})' -f $group, ($record.Bytes / 1MB), $record.Count) 'Btn'
            $button.Margin = '0,10,0,0'
            $button.Tag = $group
            $button.IsEnabled = $record.Safe
            $button.Add_Click({
                $key = $this.Tag
                if ((Show-Msg "Move $Cache\$key to the Recycle Bin? It will rebuild next time." 'YesNo' 'Warning') -ne 'Yes') { return }
                try { Clear-CacheGroup $Cache $key; [Windows.Window]::GetWindow($this).Close(); Update-Status $true }
                catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
            })
            [void]$stack.Children.Add($button)
        }
        [void]$dlg.Win.ShowDialog()
    } -Refresh
}

function Get-ModRules($path, $dirs) {
    $rules = [ordered]@{}
    if ([IO.File]::Exists($path)) {
        foreach ($line in [IO.File]::ReadAllLines($path)) {
            if (!$line.Trim() -or $line.Trim() -match '^[#;]') { continue }
            if ($line -notmatch '^\s*([^=,\\/]+\.(?:dll|asi))\s*=\s*(on|off)\s*(?:,(.*))?$' -or $rules.Contains($Matches[1])) { throw "Invalid or duplicate mod rule in $path" }
            $rules[$Matches[1]] = @(($Matches[2] -eq 'on'), "$($Matches[3])")
        }
    }
    foreach ($dir in $dirs) {
        if (![IO.Directory]::Exists($dir)) { continue }
        $hosted = [IO.File]::Exists("$dir\ViceHook.dll")
        foreach ($file in (Get-ChildItem -LiteralPath $dir -File | Sort-Object Name)) {
            if ($file.Extension -ne '.dll' -and ($hosted -or $file.Extension -ne '.asi')) { continue }
            if ($file.Name -match '[=,]|^[#;]') { throw 'Mod filenames must not contain separators.' }
            if (!$rules.Contains($file.Name)) { $rules[$file.Name] = @($true,'') }
        }
    }
    $rules
}

function Show-DeleteMod {
    $list = New-Object Windows.Controls.ListBox
    $list.Height = 270
    foreach ($dir in "$Root\mods","$Bin\mods","$env:LOCALAPPDATA\jaxe\mods") {
        if (![IO.Directory]::Exists($dir)) { continue }
        foreach ($file in (Get-ChildItem -LiteralPath $dir -File | Sort-Object Name)) {
            if ($file.Extension -notin '.dll','.asi' -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) { continue }
            [void]$list.Items.Add($file.FullName)
        }
    }
    if (!$list.Items.Count) { Show-Msg (TL 'msg.noModFiles' 'No DLL or ASI mods found.') | Out-Null; return }
    $dlg = New-UiDialog (TL 'tool.Delete Mod' 'Delete Mod') 660
    [void]$dlg.Body.Children.Add($list)
    $delete = Add-DialogButton $dlg (TL 'btn.deleteMod' 'Delete') 'Btn' {
        $path = $this.Tag.SelectedItem
        if (!$path) { return }
        $prompt = (TL 'msg.deleteMod' 'Move this file to the Recycle Bin? Managed mods may return on Play.') + "`n`n$path"
        if ((Show-Msg $prompt 'YesNo' 'Warning' -DefaultNo) -ne 'Yes') { return }
        if (Test-AddonGameOpen) { Show-Msg (TL 'msg.closeModGame' 'Close the game first.') | Out-Null; return }
        try {
            Add-Type -AssemblyName Microsoft.VisualBasic
            [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile($path,'OnlyErrorDialogs','SendToRecycleBin','ThrowException')
            [Windows.Window]::GetWindow($this).Close()
        } catch { Show-Msg $_.Exception.GetBaseException().Message 'OK' 'Warning' | Out-Null }
    }
    $delete.Tag = $list
    $delete.IsEnabled = $false
    $list.Tag = $delete
    $list.Add_SelectionChanged({ $this.Tag.IsEnabled = $this.SelectedIndex -ge 0 })
    [void]$dlg.Win.ShowDialog()
}

function Show-ModOrder {
    $path = "$Root\mods\order.ini"
    try { $rules = Get-ModRules $path @("$Root\mods","$Bin\mods","$env:LOCALAPPDATA\jaxe\mods") }
    catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null; return }
    if (!$rules.Count) { Show-Msg 'No directly loaded DLL or ASI mods found.' | Out-Null; return }
    $dlg = New-UiDialog (TL 'tool.Mod Order' 'Mod Order') 640
    $stack = New-Stack
    [void]$dlg.Body.Children.Add($stack)
    [void]$stack.Children.Add((New-Tb (TL 'tooldesc.Mod Order' 'Check mods to load. Enter prerequisite filenames separated by commas. Use the arrows to change order.') -Wrap))
    $list = New-Object Windows.Controls.ListBox
    $dlg.Win.Tag = @{ List = $list; Path = $path }
    $list.Height = 270
    $list.Margin = '0,12,0,0'
    foreach ($name in $rules.Keys) {
        $row = New-Stack 'Horizontal'
        $check = New-Object Windows.Controls.CheckBox
        $check.Content = $name
        $check.IsChecked = $rules[$name][0]
        $check.Width = 245
        $deps = New-Object Windows.Controls.TextBox
        $deps.Width = 285
        $deps.Text = $rules[$name][1]
        [void]$row.Children.Add($check)
        [void]$row.Children.Add($deps)
        [void]$list.Items.Add($row)
    }
    [void]$stack.Children.Add($list)
    $list.SelectedIndex = 0
    foreach ($delta in -1,1) {
        $arrow = if ($delta -lt 0) { [char]0x2191 } else { [char]0x2193 }
        $button = Add-DialogButton $dlg "$arrow" 'Btn' {
            $list = [Windows.Window]::GetWindow($this).Tag.List
            $old = $list.SelectedIndex
            $new = $old + $this.Tag
            if ($old -lt 0 -or $new -lt 0 -or $new -ge $list.Items.Count) { return }
            $row = $list.SelectedItem
            $list.Items.RemoveAt($old)
            $list.Items.Insert($new,$row)
            $list.SelectedIndex = $new
            $list.ScrollIntoView($row)
        }
        $button.Tag = $delta
    }
    [void](Add-DialogButton $dlg 'OK' 'Btn' {
        $win = [Windows.Window]::GetWindow($this)
        $lines = foreach ($row in $win.Tag.List.Items) {
            $check = $row.Children[0]
            $state = if ($check.IsChecked) { 'on' } else { 'off' }
            $deps = $row.Children[1].Text.Trim()
            "$($check.Content)=$state" + $(if ($deps) { ",$deps" })
        }
        try { Write-ProfileRecord $win.Tag.Path ($lines -join [Environment]::NewLine); $win.Close() }
        catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
    })
    [void]$dlg.Win.ShowDialog()
}

function Add-Tool([string]$group, [string]$glyph, [string]$caption, [string]$desc, [scriptblock]$action) {
    $grid = Get-ToolGroup $group
    $b = $script:uiApp.Resources['ToolButton'].LoadContent()
    $b.Tag = $action
    $b.FindName('Glyph').Text = [char][Convert]::ToInt32($glyph, 16)
    $t = $b.FindName('Caption')
    $d = $b.FindName('Description')
    Reg-T $t "tool.$caption" $caption
    Reg-T $d "tooldesc.$caption" $desc
    $b.Add_Click({ & $this.Tag })
    [void]$grid.Children.Add($b)
    [void]$script:uiToolCards.Add([pscustomobject]@{ Card = $b; Title = $t; Desc = $d; Grid = $grid })
    if ($caption -notin $CompileSafeTools) { [void]$script:compileTools.Add($b) }
}
Add-Tool 'Saves' 'E77B' 'Save Profiles' 'Create, copy, rename or select independent saves and backups. Switch from F10 with a restart.' { Show-IdentityPicker }
Add-Tool 'Settings' 'E890' 'Preview Launch' 'Review the exact game command, save profile, settings and overrides after setup. Confirm to start.' { Start-ReviewedPlay }
Add-Tool 'Settings' 'E777' 'Resume Previous Launch' 'Review and reuse the last Play configuration once. Your saved choices stay unchanged.' { Start-ReviewedPlay -Replay }
Add-Tool 'Settings' 'E898' 'Export Bindings' 'Save a portable copy of the active mouse and keyboard controls.' { Invoke-BindingTransfer }
Add-Tool 'Settings' 'E8B5' 'Import Bindings' 'Validate the profile and back up your controls before replacing them.' { Invoke-BindingTransfer -Import }

Add-Tool 'Shaders' 'E945' 'Compile Shaders' "Prepare known shaders before playing to reduce stutter. The game still loads the cache at startup and may compile new shaders during play." { Read-Form; Save-Settings $s; Start-Compile; Update-Status $true }
Add-Tool 'Settings' 'E8B7' 'Portable Profile' 'Transfer launcher choices, saved setups, F10 settings, bindings and mod order. Keeps local paths and overrides.' { Invoke-PortableTransfer }
Add-Tool 'Shaders' 'E8B7' 'Shader Archive' 'Back up or restore translated shaders for the same title, engine, GPU and driver.' { Invoke-PortableTransfer -Shaders }
Add-Tool 'Shaders' 'E895' 'Update Shaders' 'Check for a published shader pack without updating the launcher.' {
    try { Invoke-ShaderUpdate } catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
}
Add-Tool 'Shaders' 'E8B7' 'Install Local Shaders' 'Select a trusted extracted shader-replace folder.' {
    $picker = New-Object Windows.Forms.FolderBrowserDialog
    try { if ($picker.ShowDialog() -eq 'OK') { Invoke-ShaderUpdate -Folder $picker.SelectedPath } }
    catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null } finally { $picker.Dispose() }
}
Add-Tool 'Shaders' 'E7A7' 'Roll Back Shaders' 'Return to the previous compatible shader pack.' {
    try { Invoke-ShaderUpdate -Rollback } catch { Show-Msg $_.Exception.Message 'OK' 'Warning' | Out-Null }
}
Add-Tool 'Shaders' 'EDA2' 'Cache Storage' 'Measure each cache and recycle one group. Pipeline lists stay intact.' { Show-CacheInventory }
Add-Tool 'Mods and add-ons' 'E74D' 'Delete Mod' 'Move one DLL or ASI file to the Recycle Bin. For community mods, use Delete on the Mods page.' { Show-DeleteMod }
Add-Tool 'Mods and add-ons' 'E8FD' 'Mod Order' 'Check mods to load. Enter prerequisite filenames separated by commas. Use the arrows to change order.' { Show-ModOrder }
Add-Tool 'Shaders' 'E73E' 'Repair Pipelines' "Check driver cache entries and set aside only damaged files. Keep translated shaders and pipeline lists." { Repair-Pipelines }
Add-Tool 'Shaders' 'E90F' 'Fix Shaders' "For graphics glitches or crashes on load. Moves the entire cache to a backup. Rebuilding it can use more disk space." { Reset-Shaders; Update-Status $true }
Add-Tool 'Shaders' 'E8B7' 'Shader Cache Folder' "Move the entire cache, including shaders and decoded game data, to another drive without recompiling. The default folder is %LOCALAPPDATA%\jaxe\cache." {
    Read-Form
    if (Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) { Show-Msg 'Close the game first.' 'OK' 'Warning' | Out-Null; return }
    $picked = Select-Folder ((TL 'msg.pickCache' 'Choose a Jaxe cache folder. The current folder is {0}.') -f $Cache)
    if (-not $picked) { return }
    $new = Join-Path $picked 'jaxe-cache'
    if ([IO.Path]::GetFullPath($new).TrimEnd([char]92) -ieq [IO.Path]::GetFullPath($Cache).TrimEnd([char]92)) { return }
    if (Test-CacheOverlap $Cache $new) {
        Show-Msg (TL 'msg.cacheOverlap' 'Choose a separate folder. Neither cache folder can contain the other.') 'OK' 'Warning' | Out-Null
        return
    }
    if (Test-Path -LiteralPath $Cache) { if ($f) { $f.Hide() }; $ok = Merge-Tree $Cache $new $true; if ($f) { $f.Show() }; if (-not $ok) { Show-Msg 'Moving the cache failed (disk full?). It stays where it was.' 'OK' 'Warning' | Out-Null; return } }
    else { New-Item -ItemType Directory -Force $new | Out-Null }
    $script:Cache = $new; $s.CacheDir = $new; Save-Settings $s
    Show-Msg ((TL 'msg.cacheMoved' 'The Jaxe cache is now in {0}.') -f $new) | Out-Null
    Update-Status $true
}
Add-Tool 'Saves' 'E8B5' 'Import Saves from Other Launchers' "Search AppData and nearby installations automatically. Review save dates and slots, or browse to another folder." { Show-SavePicker }
Add-Tool 'Saves' 'E777' 'Restore Save Backup' "Recover a previous save from before a launch or import. Your current save is backed up first." { Show-SavePicker -Restore }
Add-Tool 'Saves' 'E8B5' 'Import Save Folder' "Pick a folder (not zipped) that holds your save: the SARC0000~... folders, or a folder above them (a whole old install's data folder works). The save you have now is backed up first." {
    Read-Form
    if (-not (Set-Title $s.GameDir)) { Show-Msg 'Pick the game folder first.' 'OK' 'Warning' | Out-Null; return }
    $picked = Select-Folder 'The folder that holds your save (SARC... folders inside)'
    if ($picked) { Import-SaveFrom $picked $false }
}
Add-Tool 'Saves' 'E7B8' 'Import Save' "Pick a zip holding your save (the SARC0000~... folders, at any depth), or the jaxe.exe of another install to copy its save. Your current save is backed up first." { Read-Form; Import-Save }
Add-Tool 'Saves' 'E728' 'Load Save Preset' "Start from one of the saves shipped with jaxe (saves\presets): two early-story saves, a 70% save or a 100% save. Your save now is backed up first." { Read-Form; Load-SavePreset }
Add-Tool 'Saves' 'E7A7' 'Reset Game Settings' "Put the in-game (F10) settings back to defaults. The launcher's choices stay." { Read-Form; Reset-GameSettings }
Add-Tool 'Settings' 'EDE1' 'Export Settings' "Save all launcher settings to a file (to keep them, move them to another PC or share them). The game folder is left out; the shader cache folder too." {
    Read-Form; Save-Settings $s
    $d = New-Object Microsoft.Win32.SaveFileDialog -Property @{ Filter = 'jaxe settings (*.jaxe.ini)|*.jaxe.ini'; FileName = 'my-settings.jaxe.ini' }
    if (-not (Show-FileDialog $d)) { return }
    Write-LauncherSettings $s $d.FileName
    Show-Msg "Settings saved to $($d.FileName)." | Out-Null
}
Add-Tool 'Settings' 'E8E5' 'Import Settings' "Load launcher settings from an exported file. Your game folder, shader cache folder and Advanced switches stay as they are." {
    $d = New-Object Microsoft.Win32.OpenFileDialog -Property @{ Filter = 'jaxe settings (*.jaxe.ini;*.ini)|*.jaxe.ini;*.ini' }
    if (-not (Show-FileDialog $d)) { return }
    $n = Import-LauncherSettings $s $d.FileName
    if ($n -eq 0) { Show-Msg 'No jaxe settings found in that file.' 'OK' 'Warning' | Out-Null; return }
    $script:ready = $false
    try { foreach ($k in @($choices.Keys)) { Set-Val $k } } finally { $script:ready = $true }
    Save-Settings $s
    if ([string]$s.Theme -ne $script:CurTheme) { Switch-Theme ([string]$s.Theme) }
    Apply-Language
    Show-Msg "$n settings loaded." | Out-Null
}
Add-Tool 'Settings' 'E72C' 'Reset All Settings' "Every launcher setting back to its default (the game folder, cache folder and theme stay). In the game, F10 > Controls > Reset puts the game's own settings back too." {
    if ((Show-Msg (TL 'msg.resetAll' 'Put every launcher setting back to its default? (Game folder, cache folder and theme stay.)') 'YesNo' 'Question') -ne 'Yes') { return }
    $keepK = 'GameDir', 'CacheDir', 'Shortcut', 'SmoothOnce', 'CrashSeen', 'Theme', 'Language', 'ShaderOptSeen'
    foreach ($k in $Defaults.Keys) { if ($keepK -notcontains $k) { $s[$k] = $Defaults[$k] } }
    $script:ready = $false
    try { foreach ($k in @($choices.Keys)) { if ($s.Contains($k)) { Set-Val $k } }; if ($xt) { $xt.Text = $s.Extra } } finally { $script:ready = $true }
    Save-Settings $s; Show-Tier
    Show-Msg (TL 'msg.resetAllDone' 'All launcher settings are back to their defaults.') | Out-Null
}
Add-Tool 'Settings' 'EC4A' 'Start Benchmark Preset' "Start the game once with the fixed benchmark settings (Series X, 1080p, FSR native, 60 fps, no frame generation, low detail extras, no mod menus), to compare builds and PCs. Your own settings stay as they are. Shortcut: jaxe.ps1 -NoGui -Benchmark." { Start-Benchmark $s $hw | Out-Null }
Add-Tool 'Settings' 'E71B' 'Create Desktop Shortcut' "Creates or restores the jaxe launcher shortcut (jaxe.lnk) on your desktop with its icon." { if (New-DesktopShortcut $s $true) { Show-Toast 'Desktop shortcut (jaxe.lnk) created.' 'E73E' } else { Show-Msg 'Could not create the desktop shortcut.' 'OK' 'Warning' | Out-Null } }
Add-Tool 'Settings' 'E8C8' 'Copy Launch Info' "Copies your detected GPU/VRAM, active profile, resolution, upscaler, and JAXE_* switches to the clipboard for troubleshooting." {
    Read-Form
    try {
        $liL = Get-Launch $hw $s
        $liRows = New-Object Collections.ArrayList
        [void]$liRows.Add('jaxe launch info (' + (Get-Date -Format 's') + ')')
        [void]$liRows.Add('GPU: ' + [string]$hw.Gpu + ' (' + [string]$hw.Gen + ')')
        [void]$liRows.Add($script:barChip.Label.Text + [Environment]::NewLine + $script:barChip.ToolTip)
        [void]$liRows.Add('VRAM: ' + $(if ($hw.VramGB -and !$hw.ClassicVramGB) { "$($hw.VramGB) GB" } else { 'unknown' }))
        [void]$liRows.Add('RAM: ' + [string]$hw.RamGB + ' GB, CPU threads: ' + [string]$hw.Threads)
        [void]$liRows.Add('Profile: ' + [string](Get-Profile $hw $s) + ' (setting: ' + [string]$s.Profile + ')')
        $shownSize = if ($s.Ultrawide -ne 'Off') { $s.Ultrawide } else { $s.Resolution }
        [void]$liRows.Add('Resolution: ' + [string]$shownSize)
        [void]$liRows.Add('Upscaler: ' + [string]$s.Upscaler + ', quality: ' + [string]$s.UpscaleQuality)
        [void]$liRows.Add('Frame rate: ' + [string]$s.FrameRate + ', frame generation: ' + [string]$s.FrameGen)
        [void]$liRows.Add('Launch summary: ' + [string]$liL.Summary)
        [void]$liRows.Add('JAXE_* switches:')
        foreach ($liE in $liL.Env.GetEnumerator()) { if ([string]$liE.Key -like 'JAXE_*') { [void]$liRows.Add('  ' + [string]$liE.Key + '=' + [string]$liE.Value) } }
        if ([string]$s.Extra) { [void]$liRows.Add('Advanced switches: ' + [string]$s.Extra) }
        [Windows.Clipboard]::SetText((Protect-ReportSecrets ($liRows -join "`r`n")))
        Show-Toast (T 'msg.launchInfoCopied') 'E8C8'
    } catch { Show-Msg ('Could not copy launch info: ' + $_.Exception.Message) 'OK' 'Warning' | Out-Null }
}
Add-Tool 'Mods and add-ons' 'E8B7' 'Open Mods Folder' "Mods: put a mod's .dll or .asi here; it loads the next time the game starts (Mods > Mods turns them all off). Share mods as these files." { New-Item -ItemType Directory -Force "$Root\mods" | Out-Null; Start-Process "$Root\mods" }
Add-Tool 'Mods and add-ons' 'E943' 'Open VISE Scripts Folder' "VISE Luau mods (.luau): put them here; they load with the mod menu on (System > Mod menu)." { New-Item -ItemType Directory -Force (Join-Path $Bin 'scripts') | Out-Null; Start-Process (Join-Path $Bin 'scripts') }
Add-Tool 'Mods and add-ons' 'E896' 'Get XeSS' "Download and set up Intel XeSS (upscaler and frame generation) from Intel's own release, about 60 MB. Also happens by itself the first time XeSS is picked." { if (Get-Xess $true) { Update-AmdNrStatusCard; Show-Msg "Intel XeSS is set up in bin\xess. Pick XeSS under Graphics > Upscaler or Frame generation." | Out-Null } else { Show-Msg "XeSS could not be downloaded (offline?). Try again later." 'OK' 'Warning' | Out-Null } }
Add-Tool 'Mods and add-ons' 'E896' 'Get AMD-NR Suite' "Download and install AMD-NR Suite ($AmdNrVer, 430 MB, credit: 3zwr1/AMD-NR---OptiScaler) into amdnr\ for 6x XeFG FrameGen, Ray Regeneration, Neural Rendering and FSR 4 Fast." { [void](Invoke-AmdNrPackageDownload 'suite') }
Add-Tool 'Mods and add-ons' 'E896' 'Get AMD-NR Mochi' "Download and install the Mochi $AmdNrMochiVer Direct D3D12 ACO neural rendering runtime (121 MB) into amdnr\ for RDNA 2, 3 and 4." { [void](Invoke-AmdNrPackageDownload 'mochi') }
Add-Tool 'Mods and add-ons' 'E896' 'Get AMD-NR Launcher' "Download the optional official AMD-NR Launcher ($AmdNrLauncherVer, 76 MB) into amdnr\ for local NR model extraction, Play Anywhere and Desktop NR." { [void](Invoke-AmdNrPackageDownload 'launcher') }
Add-Tool 'Mods and add-ons' 'E8B7' 'Open AMD-NR Folder' "Open the amdnr\ folder holding your downloaded AMD-NR Suite, Mochi runtime and model tools." { New-Item -ItemType Directory -Force $AmdNrDir | Out-Null; Start-Process $AmdNrDir }
Add-Tool 'Mods and add-ons' 'E896' 'Get ANR FG' "Download and set up Apex Neural Rendering FG (V.B20) from its GitHub release into bin\OptiScaler\custom. Also happens by itself the first time ANR is picked." { if (Get-Anr) { Show-Msg "Apex ANR FG (V.B20) is set up in bin\OptiScaler\custom. Pick ANR 2x/3x/4x (OptiScaler) under Graphics > Frame generation." | Out-Null } else { Show-Msg "Apex ANR FG could not be downloaded (offline?). Try again later." 'OK' 'Warning' | Out-Null } }
Add-Tool 'Mods and add-ons' 'EC05' 'Get Custom Radio' "Install or update Custom Radio v2.0.4 by kunaiss. Enable Mods > Mod menu (VISE) for single-player. Play local files, Spotify or YouTube links. The plugin downloads extra tools for YouTube. Your music and settings stay." { if (Get-Radio) { Show-Msg "Custom Radio Station is installed.`n`nEnable Mods > Mod menu (VISE) and start single-player. Add music in the folder that opens now, or choose a source under Pause > Custom Radio Settings > Sources." | Out-Null; Start-Process (Join-Path $script:radioDir 'music') } else { Show-Msg 'Custom Radio Station could not be downloaded (offline, or the download changed). Try again later.' 'OK' 'Warning' | Out-Null } }
Add-Tool 'Mods and add-ons' 'E716' 'Update Multiplayer' "Get the newest FasterMP (online multiplayer, Mods > Multiplayer). It also updates by itself at every launch." { Update-Sixm }
Add-Tool 'Mods and add-ons' 'E777' 'Update VISE' "Check for the newest VISE mod menu now (System > Mod menu) and repair it. It also checks by itself every 6 hours; a release known to break something is skipped." { Update-ViseNow }
Add-Tool 'Mods and add-ons' 'E777' 'Update Kerosene' "Compare installed and available versions and reinstall the selected channel." { Update-Kerosene }
Add-Tool 'Mods and add-ons' 'E777' 'Restore managed Kerosene' "Return to the Jaxe version and stop upstream updates. Keeps your settings." { Update-Kerosene -Rollback }
Add-Tool 'Mods and add-ons' 'E7F8' 'Update DirectX' "Check and repair the DirectX 12 Agility SDK in bin\D3D12 (it is also checked at every start)." { Update-Agility }
Add-Tool 'Mods and add-ons' 'E7FC' 'AMD Fluid Motion Frames' "AMD Fluid Motion Frames is the graphics driver's own frame generation: only AMD Software (Adrenalin) turns it on (Gaming > Graphics > AMD Fluid Motion Frames). This opens AMD Software. Set Frame generation Off here while it is on (two generators at once smear)." { $a = @("$env:ProgramFiles\AMD\CNext\CNext\RadeonSoftware.exe") | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1; if ($a) { Start-Process $a } else { Show-Msg 'AMD Software (Adrenalin) was not found. Install it from amd.com to use AMD Fluid Motion Frames.' 'OK' 'Information' | Out-Null } }
Add-Tool 'Diagnostics and support' 'E74E' 'Save Logs' "Save the full logs and settings to your desktop. Large reports also get a smaller ZIP for sharing." { Save-Logs }
Add-Tool 'Diagnostics and support' 'E8A5' 'Open Logs' "Every run writes a log and the exact settings it used. Attach these when reporting a problem." { New-Item -ItemType Directory -Force "$Root\logs" | Out-Null; Start-Process "$Root\logs" }
if ($ReportUrl) {
    Add-Tool 'Diagnostics and support' 'ED15' 'Send Feedback' "Write to the developers of this jaxe build: a problem, a wish, what works well. The newest logs and settings can go with it (your user name, the PC's name and network addresses are taken out)." { Show-FeedbackDialog }
    Add-Tool 'Diagnostics and support' 'E8D7' 'Tester Key' "Only for testers, admins and moderators who got a tester key from the developers: this PC may then send more reports, each in full and with the tester's name. Leave it empty otherwise." { Show-TesterKeyDialog }
}
Add-Tool 'Diagnostics and support' 'E81C' 'Switch Version' "Choose a GitHub release to install or roll back to. View dates, download sizes and release notes." { Show-ReleaseSelector }
Add-Tool 'Diagnostics and support' 'E895' 'Check Updates' "Look for a newer release. Your settings, saves, shader cache and logs stay." { Check-Update }

# =============================== Changelog ===============================
$pgLog = New-UiPage 'Changelog' 'Custom launcher upgrades compared to stock jaxe' 'E81C'
$logBar = New-Object Windows.Controls.Border; $logBar.CornerRadius = 7; $logBar.Padding = '4'; $logBar.HorizontalAlignment = 'Left'; $logBar.Margin = '0,0,0,18'; $logBar.BorderThickness = 1
Res $logBar 'Background' 'SurfaceBrush'; Res $logBar 'BorderBrush' 'LineBrush'
$logBarP = New-Stack 'Horizontal'; $logBar.Child = $logBarP
$script:logToggle = @()
foreach ($ld in @(@('Launcher Mods', 'mods'), @('Official Release', 'release'))) {
    $lb = New-Btn (TL ('ui.log.' + $ld[1]) $ld[0]) 'Pill'; $lb.Tag = $ld[1]; $lb.MinWidth = 150; $lb.MinHeight = 34; $lb.BorderThickness = 0; $lb.Background = [Windows.Media.Brushes]::Transparent
    Reg-T $lb.Label ('ui.log.' + $ld[1]) $ld[0]
    $lb.Add_Click({ Set-LogView ([string]$this.Tag) })
    [void]$logBarP.Children.Add($lb); $script:logToggle += $lb
}
$logCard = New-Card '32,28'
$script:uiLogDoc = New-Stack
$logCard.Child = $script:uiLogDoc
[void](Add-Kids $pgLog.Body @($logBar, $logCard))
$script:logMode = 'mods'; $script:uiLogShown = $false
# Plain text notes in the card: headings, numbered sections, bullets and paragraphs.
function Show-LogText([string]$text) {
    $doc = $script:uiLogDoc; $doc.Children.Clear()
    $first = $true
    foreach ($raw in ($text -split "`r?`n")) {
        $ln = $raw.TrimEnd()
        if (-not $ln.Trim()) { continue }
        if ($ln -match '^\s*[-=_]{6,}\s*$') { continue }
        $t = $null
        if ($first -and $ln -cmatch '^[^a-z]{6,}$') {
            $t = New-Tb $ln.Trim() 22 'TextBrush' 'SemiBold' -Wrap; $t.FontFamily = Sty 'Display'; $t.Margin = '0,0,0,8'
        } elseif ($ln -match '^\s*#{1,6}\s+(.*)$') {
            $t = New-Tb $Matches[1] 17 'TextBrush' 'SemiBold' -Wrap; $t.Margin = '0,22,0,8'
        } elseif ($ln -match '^(\d+)\.\s+(.*)$') {
            $sp = New-Stack 'Horizontal'; $sp.Margin = '0,24,0,10'
            $nb = New-Object Windows.Controls.Border; $nb.Width = 28; $nb.Height = 28; $nb.CornerRadius = 6; Res $nb 'Background' 'AccentSoftBrush'
            $nt = New-Tb $Matches[1] 13 'AccentBrush' 'Bold'; $nt.HorizontalAlignment = 'Center'; $nt.VerticalAlignment = 'Center'; $nb.Child = $nt
            $ht = New-Tb $Matches[2] 17 'TextBrush' 'SemiBold' -Wrap; $ht.Margin = '12,0,0,0'; $ht.VerticalAlignment = 'Center'
            [void](Add-Kids $sp @($nb, $ht)); $t = $sp
        } elseif ($ln -match '^\s*[-*•]\s+(.*)$') {
            $ind = ($ln.Length - $ln.TrimStart().Length)
            $g = New-Grid @('22', '*'); $g.Margin = New-Object Windows.Thickness (([math]::Min(3, [math]::Floor($ind / 3))) * 6), 0, 0, 7
            $dot = New-Object Windows.Shapes.Ellipse; $dot.Width = 5; $dot.Height = 5; $dot.VerticalAlignment = 'Top'; $dot.Margin = '6,8,0,0'; Res $dot 'Fill' 'AccentBrush'
            $bt = New-Tb $Matches[1] 13.5 'MutedBrush' -Wrap; $bt.LineHeight = 21
            [void]$g.Children.Add($dot); [void]$g.Children.Add((Set-Cell $bt 1)); $t = $g
        } else {
            $t = New-Tb $ln.Trim() 13.5 'MutedBrush' -Wrap; $t.LineHeight = 21; $t.Margin = '0,0,0,8'
        }
        $first = $false
        [void]$doc.Children.Add($t)
    }
}
function Set-LogView($mode) {
    $script:logMode = $mode; $script:uiLogShown = $true
    foreach ($lb in $script:logToggle) {
        $on = ([string]$lb.Tag -eq $mode)
        $lb.Style = Sty $(if ($on) { 'PillOn' } else { 'Pill' })
        if (-not $on) { $lb.Background = [Windows.Media.Brushes]::Transparent; $lb.BorderThickness = 0 }
    }
    if ($mode -eq 'mods') { Show-LogText (Get-LogMods) }
    elseif ($script:relText) { Show-LogText (Get-ReleaseDisplay $script:relText) }
    else {
        Show-LogText (TL 'ui.loadingNotes' 'Loading the official release notes...')
        Start-UiRead 'notes' (Get-Command Get-ReleaseNotes).ScriptBlock @($Root, $MirrorRepo, $Version) {
            param($notes)
            if ($notes.Cache) { $script:relText = $notes.Text }
            if ($script:logMode -eq 'release') { Show-LogText (Get-ReleaseDisplay $notes.Text) }
        }
    }
}

# =============================== Fixes ===============================
$pFx = New-UiPage 'Fixes' 'Common problems and their fixes. Apply one at a time; Reset takes it back out.' 'EBE8'
# Reuse the background session reader. No log or settings file I/O during edits.
$flickerCard = New-Card '20,18'; $flickerCard.Margin = '0,0,0,12'
$flickerTitle = New-Tb '' 16 'TextBrush' 'SemiBold' -Wrap
$flickerMode = New-Object Windows.Controls.WrapPanel
$flickerMode.Margin = '0,6,0,8'
$flickerText = New-Tb '' 13 'MutedBrush' -Wrap
$flickerActions = New-Object Windows.Controls.WrapPanel
$flickerButtons = @{}
foreach ($id in 'Auto','Off','Aggressive','try','keep','cancel','undo') {
    $button = New-Btn ''
    $button.Margin = '0,6,8,0'
    $button.Tag = $id
    $button.Add_Click({ param($sender, $eventArgs) Invoke-FlickerChoice $sender.Tag })
    $flickerButtons[$id] = $button
    $row = if ($id -in 'Auto','Off','Aggressive') { $flickerMode } else { $flickerActions }
    [void]$row.Children.Add($button)
}
$flickerCard.Child = Add-Kids (New-Stack) @($flickerTitle,$flickerMode,$flickerText,$flickerActions)
[void]$pFx.Body.Children.Add($flickerCard)

function Update-FlickerCard($launch) {
    $plan = Get-FlickerPlan $hw $s $launch
    $flickerCard.Visibility = if ($hw.IsAMD -and !$script:searchActive) { 'Visible' } else { 'Collapsed' }
    $flickerCard.Tag = $plan.Key
    $flickerTitle.Text = T 'shadow.title'
    if ($plan) {
        $consoleName = switch ($launch.Cmd[1]) {
            'series-s' { 'Series S' }
            'series-x' { 'Series X' }
            'ps5-pro'  { 'PS5 Pro' }
        }
        $flickerTitle.Text += "  ·  $($hw.Gen)  ·  $consoleName"
    }
    foreach ($id in $flickerButtons.Keys) {
        $b = $flickerButtons[$id]
        $b.Label.Text = T "shadow.$id"
        if ($id -in 'Auto','Off','Aggressive') {
            $b.Style = Sty $(if ($id -eq $s.FlickerProtection) { 'BtnAccent' } else { 'Btn' })
        } else { $b.Visibility = 'Collapsed' }
    }
    if ($script:sessionTip) { $script:sessionTip.Text = $script:sessionTip.Tag }
    if ($s.FlickerProtection -eq 'Off') { $flickerText.Text = T 'shadow.disabled'; return }
    if (!$plan) { $flickerText.Text = T 'shadow.unavailable'; return }

    $match = !$script:gameRunning -and $script:flickerSession.ShadowKey -eq $plan.Key
    $state = $plan.State
    if ($state -eq 'base') {
        $flickerButtons['try'].Visibility = 'Visible'
        if ($match -and $script:flickerSession.ShadowState -eq 'trial') {
            $state = 'tested'
            $flickerButtons.keep.Visibility = 'Visible'
        } elseif ($match -and $script:flickerSession.RepeatedDips) {
            $state = 'detected'
        }
        if ($state -ne 'base' -and $script:sessionTip) {
            $script:sessionTip.Text = (T "shadow.$state") + '  ' + (T 'nav.Fixes') + ' → ' + (T 'shadow.title')
        }
    } elseif ($state -eq 'trial') { $flickerButtons.cancel.Visibility = 'Visible' }
    elseif ($state -eq 'saved') { $flickerButtons.undo.Visibility = 'Visible' }
    if ($state -eq 'aggressive') { $state = 'forcing' }
    $flickerText.Text = (T "shadow.$state") + '  ' + (T "shadow.$($plan.Action)")
}

function Invoke-FlickerChoice($id) {
    $shown = $flickerCard.Tag
    Read-Form
    [void](Sync-FromGame)
    $launch = Get-Launch $hw $s
    $plan = Get-FlickerPlan $hw $s $launch
    if ($id -in 'Auto','Off','Aggressive') {
        $s.FlickerProtection = $id
        $script:flickerTrial = $null
    } elseif ($plan -and $plan.Key -eq $shown -and $plan.State -ne 'off') {
        $keys = @($s.FlickerSaved -split ';' | Where-Object { $_ -and $_ -ne $plan.Key })
        switch ($id) {
            'try'    { $script:flickerTrial = $plan.Key }
            'cancel' { $script:flickerTrial = $null }
            'keep'   {
                if (!$script:gameRunning -and $script:flickerSession.ShadowKey -eq $plan.Key -and $script:flickerSession.ShadowState -eq 'trial') {
                    $s.FlickerSaved = ($keys + $plan.Key) -join ';'
                }
            }
            'undo'   {
                $s.FlickerSaved = $keys -join ';'
                # Returning to the original settings must also stop forced tests.
                $s.FlickerProtection = 'Auto'
            }
        }
    }
    Save-Settings $s
    Update-FlickerCard $launch
}

# The switches in the Advanced switches box as an ordered list of 'KEY=value'.
function Get-ExtraItems { @(([string]$xt.Text -split ';') | ForEach-Object { $_.Trim() } | Where-Object { $_ }) }
function Set-ExtraItems($fxItems) { $xt.Text = (@($fxItems) -join ';'); Read-Form; Save-Settings $s; Show-Tier }
# List switches (JAXE_LEAVE_OUT) take comma lists: a hash is added to / taken from the list.
$FixListKeys = @('JAXE_LEAVE_OUT')
function Test-ExtraSwitch($fxK, $fxV) {
    foreach ($fxIt in Get-ExtraItems) {
        $fxKk, $fxVv = $fxIt -split '=', 2
        if ($fxKk -ne $fxK) { continue }
        if ($FixListKeys -contains $fxK) { return (@("$fxVv" -split ',' | ForEach-Object { $_.Trim().ToLower() }) -contains $fxV.ToLower()) }
        return ("$fxVv".Trim() -eq $fxV)
    }
    $false
}
function Add-ExtraSwitch($fxK, $fxV) {
    $fxOut = @(); $fxDone = $false
    foreach ($fxIt in Get-ExtraItems) {
        $fxKk, $fxVv = $fxIt -split '=', 2
        if ($fxKk -eq $fxK) {
            if ($FixListKeys -contains $fxK) { $fxL = @("$fxVv" -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -and $_ -ne $fxV }) + $fxV; $fxOut += "$fxK=$($fxL -join ',')" }
            else { $fxOut += "$fxK=$fxV" }
            $fxDone = $true
        } else { $fxOut += $fxIt }
    }
    if (-not $fxDone) { $fxOut += "$fxK=$fxV" }
    Set-ExtraItems $fxOut
}
function Remove-ExtraSwitch($fxK, $fxV) {
    $fxOut = @()
    foreach ($fxIt in Get-ExtraItems) {
        $fxKk, $fxVv = $fxIt -split '=', 2
        if ($fxKk -ne $fxK) { $fxOut += $fxIt; continue }
        if ($FixListKeys -contains $fxK) {
            $fxL = @("$fxVv" -split ',' | ForEach-Object { $_.Trim() } | Where-Object { $_ -and $_ -ne $fxV })
            if ($fxL.Count) { $fxOut += "$fxK=$($fxL -join ',')" }
        }
    }
    Set-ExtraItems $fxOut
}
function Set-FixSetting($fxK, $fxV) { $s[$fxK] = $fxV; Set-Val $fxK; Read-Form; Save-Settings $s; Show-Tier }
# Each fix: switches (KEY=value) or launcher settings (Key -> on value / reset value).
$FixList = @(
    @{ K = 'reticle9000'; T = 'Automatic red-dot sights on AMD RX 5000, 6000, 7000 and 9000'; G = 'E81D'; D = "The current engine tries known sights automatically on Windows with Wave64 using RET-B (Guru#3934). Keep AMD crash protection on Auto. Reset the legacy reticle fix and remove custom JAXE_AMD_LEAVE_OUT values, then restart." ; Sw = @{ JAXE_ASTRA_RETICLE_RELAY = '1' } }
    @{ K = 'reticleWin10'; T = 'Legacy native reticle fix (disables automatic sights)'; G = 'E81D'; D = "Restores one native reticle variant and keeps the other two AMD crash workarounds. This can cause a crash in a hospital scene. It disables the reticle relay. Reset this fix before trying the relay." ; Sw = @{ JAXE_AMD_LEAVE_OUT = '06a8af4c912176a2,d36148c34da53e8c' } }
    @{ K = 'radeonLighting'; T = 'Lighting or shadows flicker (Radeon)'; G = 'E81D'; D = "Off by default. The fix used about 1.3 GB extra on an RX 9070 XT. Turn it off if textures load late. Requires the current engine and bundled shaders." ; Sw = @{ JAXE_RADEON_LIGHTING = '1' } }
    @{ K = 'soundCrackle'; T = 'Sound crackles when the frame rate drops (below about 30 fps)'; G = 'E767'; D = "Moves sound decoding and reverb off the game's busy threads onto time-critical sound threads, and lets more sound pacers run in Windows' Pro Audio class. Players heard no crackle with it (credit: Nitro112). Frame rate unchanged in their tests."; Sw = [ordered]@{ JAXE_APU_WORKERS = '1'; JAXE_DSP_THREAD = '1'; JAXE_SOUND_PACERS = '16' } }
    @{ K = 'damageCrash'; T = 'Crash in gunfights, robberies or when hitting people (damage effect)'; G = 'E7BA'; D = "Translates the damage-effect shader that crashed with its index marked per lane, as RX 6000 already gets by itself. Keeps the effect, unlike leaving the shader out. First start after it rebuilds that one shader."; Sw = @{ JAXE_HEAP_NONUNIFORM = 'on' } }
    @{ K = 'tearing'; T = 'Lines across the screen (tearing) on a screen without FreeSync / G-SYNC'; G = 'E7BA'; D = "Makes every frame wait for the screen's refresh, so no tearing shows. Adds a little input lag; on a variable-refresh screen leave this off."; Sw = @{ JAXE_VSYNC = '1' } }
    @{ K = 'deviceRemoved'; T = 'Crashes: "device removed" (RX 6000 / RX 7000 mostly)'; G = 'E7BA'; D = "Sends every GPU barrier as the game asks instead of merging them. Fixed device-removed crashes on other ports; costs almost nothing. RX 6000/7000 get it by themselves since this update: this is for other cards."; Sw = @{ JAXE_BARRIER_DEDUP = '0' } }
    @{ K = 'amdCrashAll'; T = 'Crashes: AMD crash fix for every AMD card'; G = 'E7BA'; D = "The main AMD crash fix on every AMD card (Auto only uses it on RX 6000). Also helped an RX 9070 XT at the gun shop. First start after it rebuilds shaders; it can make shadows flicker on RX 9000."; Set = @{ CrashFix = @('On (all AMD cards)', 'Auto') } }
    @{ K = 'freeze16gb'; T = 'Freezes of 2-10 seconds in play (16 GB RAM)'; G = 'E916'; D = "Makes every compute pipeline while loading instead of at its first use in play. Players found it stops the freezes. Loading takes longer and uses more RAM; PCs with 24 GB or more already get it."; Sw = [ordered]@{ JAXE_LAZY_COMPUTE = '0' } }
    @{ K = 'waterTint'; T = 'Coloured tint on water edges or grass at night'; G = 'E790'; D = "Keeps the game's memory copies apart instead of sharing them (players found it removes the blue/purple/green/red tint). Costs card memory: for cards with 12 GB or more."; Sw = @{ JAXE_ALIAS_SHARE = '0' } }
    @{ K = 'waterBlocks'; T = 'Dark moving blocks on water'; G = 'E790'; D = "Skips the water's screen-space reflection pass: the blocks go, the water reflects less. This update fixes them with a corrected shader; use this only if the blocks still show."; Sw = @{ JAXE_LEAVE_OUT = '11276d0c8bbe180a' } }
    @{ K = 'nvidiaMesh'; T = 'Low memory during shader setup (NVIDIA)'; G = 'E945'; D = "Experimental. When Windows is nearly out of memory, delay optional mesh shaders until the game needs them. This can cause stutter or pop-in. Restart the game after changing this setting."; Sw = @{ JAXE_NVIDIA_MESH_GUARD = '1' } }
    @{ K = 'shaderCrash'; T = 'Crash while shaders are built (amdxc64 in the crash)'; G = 'E945'; D = "Builds shaders on fewer threads: slower first start, but steadier when CPU or RAM is tight."; Set = @{ CompileThreads = @('Fewer', 'Auto') } }
    @{ K = 'lowTextures8gb'; T = 'Ground or trees missing / textures low on 8 GB cards'; G = 'E7F4'; D = "Keeps at least 3600 MB for streamed textures and ground. Use when the world loads in with holes; on a card that runs out of memory, Reset it."; Sw = @{ JAXE_STREAM_FLOOR_MB = '3600' } }
    @{ K = 'noMods'; T = 'A mod may cause the problem'; G = 'E943'; D = "Loads nothing from the mods folder, to test whether a mod is the cause. Reset to have your mods back."; Sw = @{ JAXE_NO_MODS = '1' } }
    @{ K = 'crashData'; T = 'Report a crash: keep crash data'; G = 'EBE8'; D = "The driver keeps what the card was doing, so the log names the shader that crashed. Slower: turn it on, play until the crash, then Tools > Save Logs and Reset."; Set = @{ CrashData = @('On', 'Off') } }
)
function Test-Fix($fxF, $fxEnv) {
    if ($fxF.Sw) {
        foreach ($fxK in $fxF.Sw.Keys) {
            if ($null -eq $fxEnv) {
                if (!(Test-ExtraSwitch $fxK $fxF.Sw[$fxK])) { return $false }
            } elseif ($FixListKeys -contains $fxK) {
                if (([string]$fxEnv[$fxK] -split '\s*,\s*') -notcontains $fxF.Sw[$fxK]) { return $false }
            } elseif ([string]$fxEnv[$fxK] -ne $fxF.Sw[$fxK]) { return $false }
        }
        return $true
    }
    foreach ($fxK in $fxF.Set.Keys) { if ([string]$s[$fxK] -ne $fxF.Set[$fxK][0]) { return $false } }; $true
}
$script:fixRows = @()
function Update-FixRows {
    # Use the same resolved switches as Play. Only saved choices can be reset.
    $script:fixExtra = $s.Extra
    $script:fixGpu = $script:updatedHardware.Gpu
    $script:fixProfile = $s.Profile
    $script:fixEngine = $s.Engine
    $fxLaunch = Get-Launch $hw $s
    if ($flickerCard) { Update-FlickerCard $fxLaunch }
    foreach ($fxR in $script:fixRows) {
        $fxSaved = Test-Fix $fxR.Fix
        $fxOn = Test-Fix $fxR.Fix $fxLaunch.Env
        $fxLighting = $fxR.Fix.K -eq 'radeonLighting'
        $fxUnavailable = $fxLighting -and !$fxLaunch.LightingAvailable
        $fxCanDisable = $fxLighting -and $fxOn -and $fxLaunch.LightingDefault
        if ($fxR.Fix.K -eq 'nvidiaMesh') {
            $fxUnavailable = !$fxLaunch.NvidiaMeshAvailable
            $fxCanDisable = $fxOn -and !$fxUnavailable
            $fxR.Apply.Label.Text = if ($fxCanDisable) { TL 'ui.fixDisable' 'Turn off' } else { TL 'ui.apply' 'Apply' }
            # A saved off switch must also be resettable after changing cards.
            $fxSaved = $s.Extra -match '(?:^|;)\s*JAXE_NVIDIA_MESH_GUARD='
            $fxR.Card.Visibility = if ($fxUnavailable -and !$fxSaved) { 'Collapsed' } else { 'Visible' }
        }
        if ($fxR.Fix.K -eq 'reticle9000') {
            # Show the expected Auto state without pinning a switch to this adapter.
            $fxSaved = $s.Extra -match '(?:^|;)\s*JAXE_ASTRA_RETICLE_RELAY='
            $fxCompat = if ($fxLaunch.Env.Contains('JAXE_RDNA1_AUTO')) { $fxLaunch.Env.JAXE_RDNA1_AUTO } else { $env:JAXE_RDNA1_AUTO }
            $fxUnavailable = !$hw.IsAMD -or $hw.Gen -notin 'RDNA1','RDNA2','RDNA3','RDNA4' -or
                ($hw.Gen -eq 'RDNA1' -and ([string]$fxCompat).Trim() -in '0','off','false') -or
                (Test-OldEngine $hw $s) -or $fxLaunch.Env.JAXE_HOST_MAX_WAVE -eq '32' -or
                ([string]$fxLaunch.Env.JAXE_AMD_LEAVE_OUT).Trim() -notin '','default'
            $fxMode = if ($fxSaved) { $fxLaunch.Env.JAXE_ASTRA_RETICLE_RELAY } else { $env:LARP_ASTRA_RETICLE_RELAY }
            $fxOn = !$fxUnavailable -and ([string]$fxMode).Trim() -in '','auto','1','on','true','yes','extended'
        }
        $fxR.State.Label.Text = if ($fxUnavailable) { TL 'ui.fixUnavailable' 'Unavailable' }
            elseif ($fxOn -and !$fxSaved) { TL 'ui.fixAuto' 'Auto (on)' }
            elseif ($fxOn) { TL 'ui.fixOn' 'Applied' }
            else { TL 'ui.fixOff' 'Not applied' }
        if ($fxLighting) {
            $fxR.Apply.Label.Text = if ($fxCanDisable) { TL 'ui.fixDisable' 'Turn off' } else { TL 'ui.apply' 'Apply' }
            $fxR.Description.Text = TL 'fix.radeonLighting.desc' $fxR.Fix.D
            if ($fxLaunch.LightingConflicts) {
                $fxR.Description.Text += ' ' + ((TL 'ui.fixIgnored' 'The fix ignores {0}.') -f ($fxLaunch.LightingConflicts -join ', '))
            }
            $fxSaved = $s.Extra -match '(?:^|;)\s*JAXE_RADEON_LIGHTING='
        }
        Res $fxR.State 'Background' $(if ($fxOn) { 'GoodSoftBrush' } else { 'Surface2Brush' })
        Res $fxR.State.Label 'Foreground' $(if ($fxOn) { 'GoodBrush' } else { 'MutedBrush' })
        $fxR.Apply.Visibility = $(if ($fxUnavailable -or ($fxOn -and !$fxCanDisable)) { 'Collapsed' } else { 'Visible' })
        $fxR.Reset.Visibility = $(if ($fxSaved) { 'Visible' } else { 'Collapsed' })
        Res $fxR.Card 'BorderBrush' $(if ($fxOn) { 'AccentBrush' } else { 'LineBrush' })
    }
    # The Fixes tab in the sidebar shows how many fixes are applied, as the settings tabs show their changed settings.
    foreach ($fxPg in $script:uiPages) {
        if ($fxPg.Key -ne 'Fixes' -or -not $fxPg.Badge) { continue }
        $fxN = @($script:fixRows | Where-Object {
            ($_.Fix.K -ne 'nvidiaMesh' -or $fxLaunch.NvidiaMeshAvailable) -and (Test-Fix $_.Fix)
        }).Count
        $fxPg.Badge.Visibility = $(if ($fxN -gt 0) { 'Visible' } else { 'Collapsed' })
        $fxPg.BadgeText.Text = [string]$fxN
        $fxPg.Badge.ToolTip = "$fxN " + $(if ($fxN -ne 1) { TL 'ui.fixCountMany' 'fixes applied' } else { TL 'ui.fixCountOne' 'fix applied' })
    }
}
foreach ($fxItem in $FixList) {
    $fxCard = New-Card '20,18'; $fxCard.Margin = '0,0,0,12'
    $fxG = New-Grid @('Auto', '*', 'Auto')
    $fxIc = New-Object Windows.Controls.Border; $fxIc.Width = 40; $fxIc.Height = 40; $fxIc.CornerRadius = 7; $fxIc.VerticalAlignment = 'Top'
    Res $fxIc 'Background' 'AccentSoftBrush'; $fxIc.Child = New-Glyph $fxItem.G 16 'AccentBrush'; $fxIc.Child.HorizontalAlignment = 'Center'
    $fxTx = New-Stack; $fxTx.Margin = '16,0,24,0'
    $fxTl = New-Tb $fxItem.T 15 'TextBrush' 'SemiBold' -Wrap
    Reg-T $fxTl ("fix.$($fxItem.K).title") $fxItem.T
    $fxDl = New-Tb $fxItem.D 13 'MutedBrush' -Wrap; $fxDl.Margin = '0,6,0,0'; $fxDl.LineHeight = 19
    Reg-T $fxDl ("fix.$($fxItem.K).desc") $fxItem.D
    [void](Add-Kids $fxTx @($fxTl, $fxDl))
    $fxR = New-Stack; $fxR.VerticalAlignment = 'Center'; $fxR.MinWidth = 128
    $fxSt = New-Chip '' 'Surface2Brush' 'MutedBrush'; $fxSt.HorizontalAlignment = 'Right'; $fxSt.Margin = '0,0,0,12'
    $fxAb = New-Btn (TL 'ui.apply' 'Apply') 'BtnAccent' 'E73E'; $fxAb.Tag = $fxItem; $fxAb.HorizontalAlignment = 'Right'
    Reg-T $fxAb.Label 'ui.apply' 'Apply'
    $fxRb = New-Btn (TL 'ui.reset' 'Reset') 'Btn' 'E777'; $fxRb.Tag = $fxItem; $fxRb.HorizontalAlignment = 'Right'
    Reg-T $fxRb.Label 'ui.reset' 'Reset'
    $fxAb.Add_Click({
        $fxX = $this.Tag
        if ($fxX.K -eq 'nvidiaMesh' -and (Get-Launch $hw $s).Env.JAXE_NVIDIA_MESH_GUARD -eq '1') {
            Add-ExtraSwitch 'JAXE_NVIDIA_MESH_GUARD' '0'
            Update-FixRows
            return
        }
        if ($fxX.K -eq 'radeonLighting' -and (Get-Launch $hw $s).Env.JAXE_RADEON_LIGHTING -eq '1') {
            Add-ExtraSwitch 'JAXE_RADEON_LIGHTING' '0'
            Update-FixRows; Show-Toast (TL 'ui.fixDisabled' 'Radeon lighting turned off.')
            return
        }
        if ($fxX.Sw) { foreach ($fxK in $fxX.Sw.Keys) { Add-ExtraSwitch $fxK $fxX.Sw[$fxK] } } else { foreach ($fxK in $fxX.Set.Keys) { Set-FixSetting $fxK $fxX.Set[$fxK][0] } }
        Update-FixRows; Show-Toast (TL 'ui.fixApplied' 'Fix applied.')
    })
    $fxRb.Add_Click({
        $fxX = $this.Tag
        if ($fxX.Sw) { foreach ($fxK in $fxX.Sw.Keys) { Remove-ExtraSwitch $fxK $fxX.Sw[$fxK] } } else { foreach ($fxK in $fxX.Set.Keys) { Set-FixSetting $fxK $fxX.Set[$fxK][1] } }
        Update-FixRows
        if ($fxX.K -in 'radeonLighting','nvidiaMesh') { Show-Toast (TL 'ui.resetSetting' 'Back to default') 'E777' }
        else { Show-Toast (TL 'ui.fixReset' 'Fix taken back out.') 'E777' }
    })
    [void](Add-Kids $fxR @($fxSt, $fxAb, $fxRb))
    [void]$fxG.Children.Add($fxIc); [void]$fxG.Children.Add((Set-Cell $fxTx 1)); [void]$fxG.Children.Add((Set-Cell $fxR 2))
    $fxCard.Child = $fxG
    [void]$pFx.Body.Children.Add($fxCard)
    $script:fixRows += [pscustomobject]@{ Fix = $fxItem; Title = $fxTl; Description = $fxDl; State = $fxSt; Apply = $fxAb; Reset = $fxRb; Card = $fxCard }
}
Update-FixRows  # so the Fixes tab shows its count from the start, not only once the page is opened

# =============================== search ===============================
# Every setting of Graphics, Detail and System is matched by its name or help text (every typed word must be in it).
# The pages show only the matching rows, each under its page's name; what you change there is live.
$uiSearchHead = New-Stack; $uiSearchHead.Margin = '0,8,0,22'; $uiSearchHead.Visibility = 'Collapsed'
$uiSearchTitle = New-Tb 'Search results' 32 'TextBrush' 'SemiBold'; $uiSearchTitle.FontFamily = Sty 'Display'; Reg-T $uiSearchTitle 'search.title' 'Search results'
$uiSearchSub = New-Tb '' 14.5 'MutedBrush' -Wrap; $uiSearchSub.Margin = '1,6,0,0'
[void](Add-Kids $uiSearchHead @($uiSearchTitle, $uiSearchSub))
$uiPagesHost.Children.Insert(0, $uiSearchHead)
$script:searchPrev = 0; $script:searchBusy = $false
function Open-NoExcuseSetup {
    # The official scanner recognizes the custom directory even before the first managed Play.
    try {
        foreach ($path in $Bin,"$Bin\OptiScaler","$Bin\OptiScaler\custom") {
            if ($path -ne $Bin -and ![IO.Directory]::Exists($path)) { [void][IO.Directory]::CreateDirectory($path) }
            $dir = Get-Item -LiteralPath $path -Force -ErrorAction Stop
            if (!$dir.PSIsContainer -or $dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'linked folder' }
        }
        Start-Process -FilePath 'https://github.com/versodv/NoExcuse-Launcher/releases/latest' -ErrorAction Stop
    } catch { Show-Toast (TL 'msg.noExcuseUnavailable' 'NoExcuse-SR unavailable. Check the plugin and shader cache.') 'E946' }
}
function Update-NoExcuseFgView {
    if (!$script:fgUpdate) { return }
    $selected = $s.FrameGen -eq 'NoExcuse-FG (OptiScaler)'
    $script:fgUpdate.Visibility = if ($selected) { 'Visible' } else { 'Collapsed' }
    $script:uiRows.FrameGen.Hint.Text = Get-HelpHint 'FrameGen'
    $script:uiRows.FrameGen.Hint.TextWrapping = if ($selected) { 'Wrap' } else { 'NoWrap' }
}
function Update-NoExcuseView {
    $row = $script:uiRows['NoExcuseMode']
    if (!$row.Border -or $script:searchActive) { return }
    $row.Border.Visibility = if ($s.Upscaler -eq 'NoExcuse-SR') { 'Visible' } else { 'Collapsed' }
    Update-RowLines $row.Sec
}
function Update-RowLines($sec) {
    $firstRow = $true
    foreach ($r in $sec.Items) {
        if (!$r.Border -or $r.Border.Visibility -ne 'Visible') { continue }
        $r.Border.BorderThickness = $(if ($firstRow) { '0' } else { '0,1,0,0' }); $firstRow = $false
    }
}
# Keep setup in the existing two rows. Only the AMD-NR path needs the proxy
# manager. Native Custom uses three existing controls and no additional flags.
function Test-NeuralRow($key) {
    $native = $s.AmdNrQuickNr -eq 'Native Mochi'
    if ($key -eq 'AmdNrQuickNr') { return $true }
    if ($key -eq 'AmdNrQuickPreset') { return $s.AmdNrQuickNr -ne 'Off' }
    if ($native) {
        return $s.AmdNrQuickPreset -eq 'Custom' -and $key -in 'AmdNrPlacement','AmdNrWorkingScale','AmdNrInterleave'
    }
    return $s.AmdNrQuickNr -eq 'On' -or $s.AmdNrEnabled -eq 'On'
}
function Update-NeuralView {
    if (!$pNr) { return }
    $native = $s.AmdNrQuickNr -eq 'Native Mochi'
    $nrStatusCard.Visibility = if (!$script:searchActive -and (Test-NeuralRow 'AmdNrEnabled')) { 'Visible' } else { 'Collapsed' }
    $previous = $script:nrOverrides
    $script:nrOverrides = Resolve-AmdNrQuick $s $hw -OverridesOnly
    $quick = $s.AmdNrQuickNr -eq 'On'
    $nrManagedHint.Visibility = if ($quick -and !$script:searchActive) { 'Visible' } else { 'Collapsed' }
    if ($quick) { $nrManagedHint.Text = (T 'nr.managed') -f (Get-OptDisplay 'AmdNrQuickPreset' 'Custom') }
    foreach ($k in $previous.Keys) {
        if ($boxes[$k] -and !$script:nrOverrides.ContainsKey($k)) {
            $boxes[$k].IsEnabled = $true
            Set-Val $k
        }
    }
    foreach ($k in $script:nrOverrides.Keys) {
        if ($boxes[$k] -and $previous[$k] -ne $script:nrOverrides[$k]) { Set-Val $k }
    }
    if ($boxes.AmdNrRuntime -and $quick -ne $previous.ContainsKey('AmdNrEnabled')) { Set-Val 'AmdNrRuntime' }
    if ($boxes.AmdNrInterleave) {
        # Adaptive belongs to AMD-NR. An existing selection stays saved, with
        # its effective native behaviour shown until the user chooses On or Off.
        $adaptive = $boxes.AmdNrInterleave.Items[2]
        $inherited = $native -and $s.AmdNrInterleave -eq 'Adaptive'
        $boxes.AmdNrInterleave.Items[0].Visibility = if ($inherited) { 'Collapsed' } else { 'Visible' }
        $adaptive.Visibility = if ($native -and !$inherited) { 'Collapsed' } else { 'Visible' }
        $adaptive.Content = if ($inherited) { Get-OptDisplay 'AmdNrInterleave' 'Off' } else { Get-OptDisplay 'AmdNrInterleave' 'Adaptive' }
    }
    $hint = if ($native) { T 'nr.nativePreset' } else { T 'help.AmdNrQuickPreset' }
    $row = $script:uiRows.AmdNrQuickPreset
    if ($help.AmdNrQuickPreset -ne $hint) {
        $help.AmdNrQuickPreset = $hint
        if ($script:uiDescKey -eq 'AmdNrQuickPreset') { Set-Desc 'AmdNrQuickPreset' }
        if ($row.Hint) {
            $row.Hint.Text = Get-HelpHint 'AmdNrQuickPreset'
            if ($script:autoHideApplied -and $row.Border.ToolTip) { $row.Border.ToolTip.Content.Text = "$($labels.AmdNrQuickPreset)`n`n$hint" }
        }
    }
    if ($script:searchActive) { return }
    foreach ($section in $pNr.Sections) {
        $any = $false
        foreach ($r in $section.Items) {
            $visible = Test-NeuralRow $r.Key
            if ($r.Border) { $r.Border.Visibility = if ($visible) { 'Visible' } else { 'Collapsed' } }
            if ($visible) { $any = $true }
        }
        $section.Wrap.Visibility = if ($any) { 'Visible' } else { 'Collapsed' }
        Update-RowLines $section
    }
}
function Update-LensEffectsView {
    $issue = Get-LensEffectsIssue $hw $s
    $script:lensAvailable = !$issue
    $row = $script:uiRows['LensEffects']
    if (!$row.Ctl) { return }
    $row.Ctl.IsEnabled = $script:lensAvailable
    $row.Hint.Text = if ($issue -eq 'lens.newest') { TL $issue 'Choose Newest under Graphics > Engine to use lens effects.' }
        elseif ($issue) { TL $issue 'Update the launcher and game engine together to use lens effects.' }
        elseif ($s.LensEffects -eq 'Focused' -and !(Test-FlareEngine (Select-PlayEngine $hw $s) 'JAXE_FOCUSED_FLARES')) {
            TL 'lens.update' 'Update the launcher and game engine together to use lens effects.'
        }
        elseif ($s.Extra -match '(?i)(^|;)\s*JAXE_(FOCUSED_FLARES|STARBURST|LENS_GHOSTS|SOFT_BLOOM|MASKED_GLARE|UNMASKED_GLARE|GLARE_PRECISION|BLOOM_PRECISION|EXPOSURE_WAIT|UPSCALER_AUTO_EXPOSURE)=') {
            TL 'lens.override' 'Advanced switches override some lens settings.'
        } elseif ($s.LensEffects -eq 'Soft') { TL 'lens.soft' '65% light halos and starbursts, 50% lens ghosts and softer bloom.' }
        elseif ($s.LensEffects -eq 'Focused') { TL 'lens.focused' 'Fades off-center streaks, removes colored ghosts and limits bloom. Restart to apply.' }
        elseif ($s.LensEffects -eq 'Custom') { TL 'lens.custom' 'Tune the effects below. Changes apply on the next launch.' }
        else { Get-HelpHint 'LensEffects' }
    if ($script:searchActive) { return }
    foreach ($item in $script:lensSection.Items) {
        if (!$item.Border) { continue }
        $visible = switch ($item.Key) {
            'LensEffects' { $true }
            'D_lens_flare_intensity' { $script:flareVisible }
            default { !$issue -and $s.LensEffects -eq 'Custom' }
        }
        $item.Border.Visibility = $(if ($visible) { 'Visible' } else { 'Collapsed' })
    }
    Update-RowLines $script:lensSection
}

function Stop-GlobalSearch($restore) {
    if (-not $script:searchActive) { return }
    $script:searchActive = $false
    if ($script:pendingRows.Count -and !$script:gameRunning) { $script:rowTimer.Start() }
    $uiSearchHead.Visibility = 'Collapsed'
    foreach ($pg in $script:uiPages) {
        $pg.Panel.Visibility = 'Collapsed'
        $pg.Head.Visibility = $(if ($pg.PSObject.Properties['NoHead']) { 'Collapsed' } else { 'Visible' }); $pg.SearchHead.Visibility = 'Collapsed'
        foreach ($sec in $pg.Sections) {
            if ($pg.Key -eq 'Play') { continue }
            $sec.Wrap.Visibility = 'Visible'
            foreach ($r in $sec.Items) { if ($r.Border) { $r.Border.Visibility = 'Visible' } }
            Update-RowLines $sec
        }
    }
    Reset-SearchCards
    Update-NoExcuseView
    Update-LensEffectsView
    Update-NeuralView
    if ($restore) { Select-Page $script:searchPrev }
}
function Reset-GlobalSearchBox {
    $script:searchBusy = $true
    try { $uiSearchText.Text = '' } finally { $script:searchBusy = $false }
}
# Search also shows the Tools and Fixes cards whose name or description has every typed word;
# a click there works as on their own page.
function Test-SearchWords([string]$text, $words) {
    $text = $text.ToLower()
    foreach ($wd in $words) { if (-not $text.Contains($wd)) { return $false } }
    $true
}
function Find-SearchCards($pg, $words) {
    $hits = 0
    if ($pg.Key -eq 'Tools') {
        foreach ($g in $script:uiToolGrids) { $g.Visibility = 'Collapsed'; if ($g.Tag) { $g.Tag.Visibility = 'Collapsed' } }
        foreach ($c in $script:uiToolCards) {
            $hit = Test-SearchWords "$($c.Title.Text) $($c.Desc.Text) $($c.Grid.Tag.Text)" $words
            $c.Card.Visibility = $(if ($hit) { 'Visible' } else { 'Collapsed' })
            if ($hit) { $hits++; $c.Grid.Visibility = 'Visible'; if ($c.Grid.Tag) { $c.Grid.Tag.Visibility = 'Visible' } }
        }
    } elseif ($pg.Key -eq 'Fixes') {
        if ($null -eq $script:searchHidden) { $script:searchHidden = @{} }
        $fixCards = @($script:fixRows | ForEach-Object { $_.Card })
        foreach ($el in @($pg.Body.Children)) {
            if ($fixCards -contains $el) { continue }
            if (!$script:searchHidden.ContainsKey($el)) { $script:searchHidden[$el] = $el.Visibility }
            $el.Visibility = 'Collapsed'
        }
        foreach ($r in $script:fixRows) {
            $hit = Test-SearchWords "$($r.Title.Text) $($r.Description.Text)" $words
            $r.Card.Visibility = $(if ($hit) { 'Visible' } else { 'Collapsed' })
            if ($hit) { $hits++ }
        }
    }
    $hits
}
function Reset-SearchCards {
    foreach ($c in $script:uiToolCards) { $c.Card.Visibility = 'Visible' }
    foreach ($g in $script:uiToolGrids) { $g.Visibility = 'Visible'; if ($g.Tag) { $g.Tag.Visibility = 'Visible' } }
    foreach ($r in $script:fixRows) { $r.Card.Visibility = 'Visible' }
    if ($script:searchHidden) { foreach ($el in @($script:searchHidden.Keys)) { $el.Visibility = $script:searchHidden[$el] } }
    $script:searchHidden = @{}
}
function Update-GlobalSearch($query) {
    $q = "$query".Trim()
    if (-not $q) { Stop-GlobalSearch $true; return }
    if (-not $script:searchActive) {
        $script:searchPrev = $script:uiCurPage; $script:searchActive = $true
        $prev = $script:uiSetting; $script:uiSetting = $true
        try { foreach ($pg in $script:uiPages) { $pg.Nav.IsChecked = $false; Res $pg.NavIcon 'Foreground' 'FaintBrush' } } finally { $script:uiSetting = $prev }
        Move-NavInd
        $uiSearchHead.Visibility = 'Visible'
        Start-PageAnim $uiPagesHost
    }
    Update-NeuralView
    $words = @($q.ToLower() -split '\s+' | Where-Object { $_ })
    $n = 0; $m = 0
    foreach ($pg in $script:uiPages) {
        $pgHits = 0
        $pg.Head.Visibility = 'Collapsed'
        if ($pg.Key -eq 'Play') { $pg.Panel.Visibility = 'Collapsed'; continue }
        foreach ($sec in $pg.Sections) {
            $secHits = 0
            foreach ($r in $sec.Items) {
                if (!$r.SearchText) {
                    $r.SearchText = ("$($labels[$r.Key]) $($help[$r.Key]) $(T ('sec.' + $sec.Title))").ToLower()
                    if ($r.Key -eq 'LensEffects') { $r.SearchText += ' starburst streaks ghosts bloom flare glare precision exposure' }
                    if ($r.Key -eq 'Upscaler') { $r.SearchText += ' dittosr noexcuse-sr noexcuse sr int8 exact rx 6000 rx 7000 fp8 exact rx 9000' }
                    if ($r.Key -eq 'FrameGen') { $r.SearchText += ' noexcuse-fg noexcusefg noexcuse fg adaptive mfg' }
                    if ($r.Key -eq 'AmdNrQuickNr') { $r.SearchText += ' dlss 5 dlss5 mochi amd-nr' }
                }
                $hit = if ($r.Key -eq 'NoExcuseMode') { $s.Upscaler -eq 'NoExcuse-SR' }
                       elseif ($pg.Key -eq 'Neural') { Test-NeuralRow $r.Key }
                       elseif ($sec -ne $script:lensSection) { $true }
                    elseif ($r.Key -eq 'D_lens_flare_intensity') { $script:flareVisible }
                    else { $r.Key -eq 'LensEffects' -or ($s.LensEffects -eq 'Custom' -and $script:lensAvailable) }
                foreach ($wd in $words) { if (-not $r.SearchText.Contains($wd)) { $hit = $false; break } }
                if ($hit -and !$r.Border) { Initialize-SettingRow $r }
                if ($r.Border) { $r.Border.Visibility = $(if ($hit) { 'Visible' } else { 'Collapsed' }) }
                if ($hit) { $secHits++ }
            }
            $sec.Wrap.Visibility = $(if ($secHits) { 'Visible' } else { 'Collapsed' })
            Update-RowLines $sec
            $pgHits += $secHits
        }
        $cards = $pg.Key -in 'Tools', 'Fixes'
        if ($cards) { $pgHits = Find-SearchCards $pg $words; $m += $pgHits }
        $show = (($pg.Settings -or $cards) -and $pgHits -gt 0)
        $pg.Panel.Visibility = $(if ($show) { 'Visible' } else { 'Collapsed' })
        $pg.SearchHead.Visibility = $(if ($show) { 'Visible' } else { 'Collapsed' })
        $pg.SearchTitle.Text = (T ('nav.' + $pg.Key)).ToUpper() + "   $pgHits"
        $pg.Panel.Opacity = 1; $pg.Panel.RenderTransform = $null
        if (!$cards) { $n += $pgHits }
    }
    $more = if ($m) { (TL 'search.found.cards' 'Tools and Fixes: {0} found below.') -f $m }
    $uiSearchSub.Text = if ($n -eq 0 -and $m -eq 0) { T 'search.none' } elseif ($n -eq 0) { $more }
        else { ((T $(if ($n -eq 1) { 'search.found.one' } else { 'search.found.many' })) -f $n) + $(if ($more) { ' ' + $more }) }
    $uiScroll.ScrollToTop()
    Clear-Desc
    Update-InspectorVisibility
}
$script:searchTimer = [Windows.Threading.DispatcherTimer]::new()
$script:searchTimer.Interval = [TimeSpan]::FromMilliseconds(65)
$script:searchTimer.Add_Tick({ $script:searchTimer.Stop(); if (-not $script:searchBusy) { Update-GlobalSearch $uiSearchText.Text } })
function Update-SearchChrome {
    $has = ($uiSearchText.Text.Length -gt 0)
    $uiSearchPh.Visibility = $(if ($has) { 'Collapsed' } else { 'Visible' })
    $uiSearchClear.Visibility = $(if ($has) { 'Visible' } else { 'Collapsed' })
    $uiSearchKey.Visibility = $(if ($has -or $uiSearchText.IsKeyboardFocused) { 'Collapsed' } else { 'Visible' })
    Res $uiSearchBox 'BorderBrush' $(if ($uiSearchText.IsKeyboardFocused) { 'AccentBrush' } else { 'LineBrush' })
}
$uiSearchText.Add_TextChanged({
    Update-SearchChrome
    if ($script:searchBusy) { return }
    $script:searchTimer.Stop()
    if (-not $uiSearchText.Text.Trim()) { Stop-GlobalSearch $true; return }
    $script:searchTimer.Start()
})
$uiSearchText.Add_GotKeyboardFocus({ Update-SearchChrome })
$uiSearchText.Add_LostKeyboardFocus({ Update-SearchChrome })
$uiSearchBox.Add_MouseLeftButtonDown({ [void]$uiSearchText.Focus() })
$uiSearchClear.Add_Click({ $uiSearchText.Text = ''; [void]$uiSearchText.Focus() })

# =============================== the help inspector ===============================
$script:uiDescKey = $null
function Get-ValDisplay([string]$key, [string]$v) {
    $rec = $script:uiRows[$key]
    if ($rec -and $rec.Kind -eq 'slider') { return (Get-SliderText $key $v) }
    if ($key -eq 'Extra' -and -not $v) { return (TL 'ui.empty' '(empty)') }
    if ($key -eq 'Language') { return (Get-LangLabel $v) }
    Get-OptDisplay $key $v
}
# Show the same preview as the launch dock. Never re-run detection or resolve a
# second launch on hover, and keep the saved pick separate from its display text.
function Get-ProfileValueText([string]$key, $preview) {
    if (!$preview) { return }
    $game = $preview.Game
    $envMap = $preview.Env
    if ($key -like 'D_*') {
        $value = $game[$key.Substring(2)]
        if ($key -eq 'D_global_illumination_quality' -and $envMap.JAXE_FULL_SIZE_REFLECTIONS -eq '1') {
            # Full-size reflections force High for the session, even with default GI on disk.
            $value = 'high'
        }
        # Profile leaves exposure out of the launcher's writes. F10 owns it.
        if ($key -eq 'D_exposure' -and !$value) { return (TL 'opt.Game' 'Game') }
        if ($value -in 'low','medium','high','ultra','full','on','off') {
            $value = $value.Substring(0,1).ToUpperInvariant() + $value.Substring(1)
        }
    } else {
        $value = switch ($key) {
            'Console' { @{ 'series-x'='Series X'; 'series-s'='Series S'; 'ps5-pro'='PS5 Pro' }[$preview.Cmd[1]] }
            'Resolution' {
                if ($game.resolution -eq 'default') { 'default' }
                else { foreach ($size in $LinkedRes.Keys) { if ($LinkedRes[$size] -eq $game.resolution) { $size; break } } }
            }
            'FrameRate' { "$($game.frame_rate) fps" }
            'Upscaler' {
                if ($preview.AutoDlss -and !$envMap.JAXE_UPSCALER) { 'DLSS' }
                elseif ($envMap.JAXE_UPSCALER) { @{ fsr='FSR'; xess='XeSS'; dlss='DLSS'; off='Off' }[$envMap.JAXE_UPSCALER] }
            }
            'UpscaleQuality' {
                if ($envMap.JAXE_UPSCALER -eq 'off') { 'Off' }
                elseif ($game.upscaler_mode -eq 'default') { 'Monitor' }
                else { foreach ($mode in $LinkedQuality.Keys) { if ($LinkedQuality[$mode] -eq $game.upscaler_mode) { $mode; break } } }
            }
            'MeshGuard' {
                if ($envMap.JAXE_GUARD_MESH_INDIRECT -eq 'reported') { return (TL 'ui.guardReported' 'Reported cases') }
                if ($envMap.JAXE_GUARD_MESH_INDIRECT -eq '1') { 'On' } else { 'Off' }
            }
            'SpeckleFilter' {
                $filter = if ($envMap.Contains('JAXE_MOTION_DENOISE')) { $envMap.JAXE_MOTION_DENOISE } else { $env:JAXE_MOTION_DENOISE }
                if ($filter -ceq 'spatial') { return (TL 'ui.spatialOnly' 'Spatial only') }
                if ($filter -ceq 'motion') { return (TL 'ui.motionOnly' 'Motion only') }
                if (!$filter -or $filter -eq '0') { 'Off' } else { 'On' }
            }
        }
    }
    if ($value -eq 'default') { return (TL 'ui.gameDefault' 'Game default') }
    if ($value) { Get-ValDisplay $key $value }
}
function Clear-Desc {
    $script:uiDescKey = $null
    $b = $uiInspBody; $b.Children.Clear()
    $ic = New-Object Windows.Controls.Border; $ic.Width = 48; $ic.Height = 48; $ic.CornerRadius = 8; $ic.HorizontalAlignment = 'Left'
    Res $ic 'Background' 'AccentSoftBrush'; $ic.Child = New-Glyph 'E946' 20 'AccentBrush'; $ic.Child.HorizontalAlignment = 'Center'
    $t = New-Tb (TL 'ui.helpTitle' 'Settings help') 19 'TextBrush' 'SemiBold'; $t.FontFamily = Sty 'Display'; $t.Margin = '0,18,0,0'
    $d = New-Tb (TL 'ui.helpIdle' 'Point at any setting to see what it does, what it is set to and what it was by default.') 13.5 'MutedBrush' -Wrap; $d.Margin = '0,8,0,0'; $d.LineHeight = 21
    $tips = New-Stack; $tips.Margin = '0,26,0,0'
    foreach ($tp in @(@('E8FB', (TL 'ui.tipProfile' "Profile lets Jaxe choose a value for each setting. Game default means the game chooses.")),
            @('E91F', (TL 'ui.tipDot' 'A dot next to a setting means it differs from the default; the tabs count them.')),
            @('E721', (TL 'ui.tipSearch' 'Ctrl+F searches every setting, tool and fix at once.')))) {
        $g = New-Grid @('Auto', '*'); $g.Margin = '0,0,0,14'
        $gi = New-Glyph $tp[0] 14 'AccentBrush'; $gi.VerticalAlignment = 'Top'; $gi.Margin = '0,2,12,0'
        $tipText = New-Tb $tp[1] 12.5 'MutedBrush' -Wrap; $tipText.LineHeight = 18
        [void]$g.Children.Add($gi); [void]$g.Children.Add((Set-Cell $tipText 1))
        [void]$tips.Children.Add($g)
    }
    [void](Add-Kids $b @($ic, $t, $d, $tips))
}
function Set-Desc($key) {
    if (-not $key -or -not $labels.ContainsKey($key)) { return }
    $script:uiDescKey = $key
    $b = $uiInspBody; $b.Children.Clear()
    $pgName = T ('nav.' + $keyPage[$key])
    $eb = New-Tb ($pgName.ToUpper()) 11 'AccentBrush' 'Bold'
    $t = New-Tb $labels[$key] 21 'TextBrush' 'SemiBold' -Wrap; $t.FontFamily = Sty 'Display'; $t.Margin = '0,8,0,0'
    [void](Add-Kids $b @($eb, $t))
    # Now / default.
    $cur = if ($key -eq 'Extra') { $xt.Text.Trim() } elseif ($boxes.ContainsKey($key)) { Get-Val $boxes[$key] } else { [string]$s[$key] }
    if ($script:nrOverrides.ContainsKey($key)) { $cur = $script:nrOverrides[$key] }
    $base = Get-BaseVal $key
    if ($s.SupportPack -eq 'Auto' -and $key -in 'PackStorage','PackTextures','PackRam','PackApu','PackDsp') { $base = $cur }
    $mod = ($key -ne 'Theme' -and $key -ne 'Language' -and "$cur" -ne "$base")
    $resolved = if ($cur -eq 'Profile') { Get-ProfileValueText $key $script:inspectorLaunch }
    # Auto-hide uses a tooltip instead of the sidebar. Refresh it on the same
    # hover, focus and edit events, including the switch back to a manual value.
    $tip = $script:uiRows[$key].Border.ToolTip
    if ($base -eq 'Profile' -and $script:autoHideApplied -and $tip -is [Windows.Controls.ToolTip]) {
        $title = $labels[$key]
        if ($resolved) { $title += "`n$(TL 'opt.Profile' 'Profile') $([char]0x2192) $resolved" }
        $tip.Content.Text = "$title`n`n$($help[$key])"
    }
    $vg = New-Grid @('*', '10', '*'); $vg.Margin = '0,18,0,0'
    $i = 0
    foreach ($pair in @(@((TL 'ui.now' 'NOW'), $cur, $mod), @((TL 'ui.default' 'DEFAULT'), $base, $false))) {
        $vb = New-Object Windows.Controls.Border; $vb.CornerRadius = 7; $vb.Padding = '14,10'; $vb.BorderThickness = 1
        Res $vb 'Background' $(if ($pair[2]) { 'AccentFaintBrush' } else { 'Surface2Brush' }); Res $vb 'BorderBrush' $(if ($pair[2]) { 'AccentBrush' } else { 'LineBrush' })
        $vs = New-Stack
        $l1 = New-Tb $pair[0] 10.5 'FaintBrush' 'Bold'
        $showValue = $resolved -and $i -eq 0
        $text = if ($showValue) { $resolved }
            elseif ($resolved) { TL 'opt.Profile' 'Profile' }
            else { Get-ValDisplay $key ([string]$pair[1]) }
        $l2 = New-Tb $text 14 $(if ($pair[2]) { 'AccentBrush' } else { 'TextBrush' }) 'SemiBold'
        $l2.Margin = '0,3,0,0'
        if ($showValue) { $l2.TextWrapping = 'Wrap' } else { $l2.TextTrimming = 'CharacterEllipsis' }
        $l2.ToolTip = if ($resolved) { $text } else { [string]$pair[1] }
        [void](Add-Kids $vs @($l1, $l2)); $vb.Child = $vs
        [void]$vg.Children.Add((Set-Cell $vb ($i * 2))); $i++
    }
    [void]$b.Children.Add($vg)
    if ($mod -and !$script:nrOverrides.ContainsKey($key) -and !($key -eq 'D_global_illumination_quality' -and !$boxes[$key].IsEnabled)) {
        $rb = New-Btn (TL 'ui.resetSetting' 'Back to default') 'Btn' 'E777'; $rb.Margin = '0,10,0,0'; $rb.HorizontalAlignment = 'Stretch'; $rb.MinHeight = 36; $rb.Tag = $key
        $rb.Add_Click({
            $k = [string]$this.Tag
            if ($k -eq 'Extra') { $xt.Text = '' } else { $s[$k] = Get-BaseVal $k; Set-Val $k }
            Read-Form; Save-Settings $s; Show-Tier; Set-Desc $k
        })
        [void]$b.Children.Add($rb)
    }
    $sep = New-Object Windows.Controls.Border; $sep.Height = 1; $sep.Margin = '0,20,0,18'; Res $sep 'Background' 'LineBrush'
    [void]$b.Children.Add($sep)
    $txt = [string]$help[$key]
    if ($key -eq 'FrameGen' -and $s.FrameGen -eq 'NoExcuse-FG (OptiScaler)') { $txt = Get-HelpHint $key }
    if ($key -eq 'Upscaler' -and $s.Upscaler -in 'NoExcuse-SR','FSR 4 INT8 Exact (RX 6000/7000)','FSR 4 FP8 Exact (RX 9000)') { $txt = Get-HelpHint $key }
    if ($key -eq 'Upscaler' -and $s.Upscaler -eq 'DittoSR (Experimental)') {
        $txt = "$($help.DittoSR)`nbin\OptiScaler\custom\DittoSR\ffx\amd_fidelityfx_dx12.dll`n$txt"
    }
    foreach ($para in ($txt -split "`n")) {
        if (-not $para.Trim()) { continue }
        $p = New-Tb $para.Trim() 13.5 'MutedBrush' -Wrap; $p.LineHeight = 21; $p.Margin = '0,0,0,10'
        [void]$b.Children.Add($p)
    }
    if ($key -eq 'Extra') {
        $sb = New-Btn (T 'btn.switches') 'Btn' 'E8FD'; $sb.Margin = '0,8,0,0'; $sb.HorizontalAlignment = 'Left'
        $sb.Add_Click({ Show-SwitchesGuide }); [void]$b.Children.Add($sb)
    }
}
function Test-AutoHideHelp { ([string]$s.AutoHideHelp -eq 'On') }
function Update-InspectorVisibility {
    $pg = $script:uiPages[$script:uiCurPage]
    $want = (-not (Test-AutoHideHelp)) -and ($script:searchActive -or ($pg -and $pg.Settings))
    $uiInsp.Visibility = $(if ($want) { 'Visible' } else { 'Collapsed' })
    $w = if ($want) { if ($uiBody.ActualWidth -gt 0 -and $uiBody.ActualWidth -lt 980) { 300 } else { 360 } } else { 0 }
    $uiInspCol.Width = ConvertTo-GridLength "$w"
    # The page scroller spans the panel's column too, so its scroll bar sits at the window's edge on every page (as on
    # Play) instead of between the page and the panel; the pages keep clear of the panel by this margin.
    $uiPagesHost.Margin = New-Object Windows.Thickness(44, 14, (34 + $w), 24)
}
$uiBody.Add_SizeChanged({ Update-InspectorVisibility })
# The page fades out over its last 48 px above the dock instead of being cut off flat against it. The fade shrinks
# to nothing as the end of the page comes into view, so the last card (and a page that does not scroll) is never faded.
function New-PageFadeMask([double]$y0, [double]$y1) {
    $b = New-Object Windows.Media.LinearGradientBrush; $b.MappingMode = 'Absolute'
    $b.StartPoint = New-Object Windows.Point 0, $y0; $b.EndPoint = New-Object Windows.Point 0, $y1
    [void]$b.GradientStops.Add((New-Object Windows.Media.GradientStop ([Windows.Media.Colors]::Black), 0))
    [void]$b.GradientStops.Add((New-Object Windows.Media.GradientStop ([Windows.Media.Colors]::Transparent), 1))
    $b
}
function Update-PageFade {
    $h = $uiScroll.ActualHeight
    $f = [math]::Min(48, [math]::Max(0, $uiScroll.ScrollableHeight - $uiScroll.VerticalOffset))
    $uiScroll.OpacityMask = $(if ($h -gt 0 -and $f -ge 1) { New-PageFadeMask ($h - $f) $h } else { $null })
}
$uiScroll.Add_SizeChanged({ Update-PageFade })
$uiScroll.Add_ScrollChanged({ Update-PageFade })
# Auto-hide help: no panel; the help shows as a tooltip on each setting instead.
$script:autoHideApplied = $null
function Set-RowHelp($r, $on) {
    if ($on -and $help[$r.Key]) {
        $tt = New-Object Windows.Controls.ToolTip
        $tt.Content = (New-Tb ("$($labels[$r.Key])`n`n" + [string]$help[$r.Key]) 12.5 'TextBrush' -Wrap)
        $r.Border.ToolTip = $tt
        [Windows.Controls.ToolTipService]::SetInitialShowDelay($r.Border, 450)
        [Windows.Controls.ToolTipService]::SetShowDuration($r.Border, 60000)
    } else { $r.Border.ToolTip = $null }
}
function Sync-AutoHideHelp {
    $on = Test-AutoHideHelp
    if ($script:autoHideApplied -eq $on) { return }
    $script:autoHideApplied = $on
    foreach ($r in $script:uiRows.Values) { if ($r.Border) { Set-RowHelp $r $on } }
    Update-InspectorVisibility
}

# =============================== UI scale ===============================
$script:uiScaleNow = 1.0
function Get-UiScaleWanted {
    $v = [string]$s.UiScale
    if ($v -match '^(\d+)%$') { return [double]$Matches[1] / 100 }
    $w = $script:uiWin.ActualWidth; if ($w -le 0) { $w = $script:uiWin.Width }
    $a = [math]::Round(($w / 1440) / 0.05) * 0.05
    [math]::Max(0.9, [math]::Min(1.25, $a))
}
function Sync-UiScale {
    $want = Get-UiScaleWanted
    if ([math]::Abs($want - $script:uiScaleNow) -lt 0.001) { return }
    $script:uiScaleNow = $want
    $uiRoot.LayoutTransform = $(if ($want -eq 1.0) { $null } else { New-Object Windows.Media.ScaleTransform -ArgumentList $want, $want })
}
$script:uiWin.Add_SizeChanged({ if ([string]$s.UiScale -eq 'Auto' -or -not $s.UiScale) { Sync-UiScale } })

# =============================== the launch dock and Show-Tier ===============================
function Update-PlayState {
    if ($script:gameRunning) {
        Res $uiDockIcon 'Background' 'Surface2Brush'; Res $uiDockGlyph 'Foreground' 'TextBrush'; $uiDockGlyph.Text = [string][char]0xE7FC
        $uiDockIcon.ToolTip = TL 'ui.runTitle' 'Game running'
        $uiHeroTitle.Text = TL 'ui.runTitle' 'Game running'
        $when = if ($script:gameStart) { $script:gameStart.ToString('HH:mm') } else { '' }
        $uiHeroSub.Text = (TL 'ui.runSub' 'Started at {0}. Changes you make here apply the next time you press Play.') -f $when
        $uiHeroState.Label.Text = (TL 'ui.runChip' 'RUNNING'); Res $uiHeroState 'Background' 'Surface3Brush'; Res $uiHeroState.Label 'Foreground' 'TextBrush'
        $uiHeroState.Child.Children[0].Text = [string][char]0xE7FC; Res $uiHeroState.Child.Children[0] 'Foreground' 'GoodBrush'
        $uiHeroGo.Visibility = 'Collapsed'
        return
    }
    $ok = $script:uiFolderOk
    Res $uiDockIcon 'Background' $(if ($ok) { 'GoodSoftBrush' } else { 'WarnSoftBrush' })
    Res $uiDockGlyph 'Foreground' $(if ($ok) { 'GoodBrush' } else { 'WarnBrush' })
    $uiDockGlyph.Text = [string][char]$(if ($ok) { 0xE73E } else { 0xE7BA })
    $uiDockIcon.ToolTip = $(if ($ok) { TL 'ui.ready' 'Ready to play' } else { TL 'ui.setup' 'Choose your game folder' })
}
$uiDockIcon.Add_MouseLeftButtonUp({ Select-Page 0 })

# ---- while the game runs: the launch bar, PLAY, the Play page's card and the window's title say so ----
# (PLAY still works: it asks to end the game and start it again, as before.) Checked every 2 s and on activation.
$script:gameRunning = $false; $script:gameStart = $null
$script:crashChecks = [Collections.Queue]::new()
# A control's text back to what Reg-T gives it (the language's text for its key).
function Reset-RegText($ctl) {
    foreach ($e in @($script:trList)) {
        if ($e.C -eq $ctl) { $v = $e.Pre + (T $e.K); if ($e.Fx) { $v = & $e.Fx $v }; $ctl.($e.Prop) = $v }
    }
}
function Set-GameRunningLook([bool]$on) {
    if ($on) {
        $mins = [int][math]::Floor(((Get-Date) - $script:gameStart).TotalMinutes)
        $for = if ($mins -lt 1) { TL 'ui.runJust' 'just started' }
            elseif ($mins -lt 60) { (TL 'ui.runMin' '{0} min') -f $mins }
            else { (TL 'ui.runHour' '{0} h {1} min') -f [int][math]::Floor($mins / 60), ($mins % 60) }
        $uiDockEyebrow.Text = ((TL 'ui.runTitle' 'Game running') + '  ' + [char]0x00B7 + '  ' + $for).ToUpper()
        Res $uiDockEyebrow 'Foreground' 'MutedBrush'
        if ($uiPlayBtn.Style -ne (Sty 'PlayBtnLive')) { $uiPlayBtn.Style = Sty 'PlayBtnLive' }
        # The F5 cap is drawn for the accent fill; on this neutral button it is left out (F5 still works).
        $uiPlayGlyph.Visibility = 'Collapsed'; $uiPlayKey.Visibility = 'Collapsed'
        $uiPlayText.Text = (TL 'ui.runChip' 'RUNNING').ToUpper()
        $uiPlayBtn.ToolTip = TL 'ui.runTip' 'The game is running. Press (or F5) to end it and start it again.'
        $script:uiWin.Title = ("jaxe+ $Version".Trim() + ' - ' + (TL 'ui.runTitle' 'Game running'))
    } else {
        Reset-RegText $uiDockEyebrow; Res $uiDockEyebrow 'Foreground' 'FaintBrush'
        $uiPlayBtn.Style = Sty 'PlayBtn'
        $uiPlayGlyph.Visibility = 'Visible'; $uiPlayKey.Visibility = 'Visible'
        Reset-RegText $uiPlayText
        $uiPlayBtn.ToolTip = $null
        $script:uiWin.Title = "jaxe+ $Version".Trim()
    }
}
# Each game start leaves run-<time>.log, run-<time>.log.err, settings-<time>.txt and launcher\launcher-<time>.jaxe.ini,
# and nothing removed them (a few hundred MB within weeks). Keep the newest $keep starts and remove the older ones'
# files together; anything else in logs\ stays. A file still in use (a running game) is left for the next start.
function Remove-OldRunLogs([int]$keep = 30, $Root = $script:Root) {
    $logs = Join-Path $Root 'logs'
    if (-not [IO.Directory]::Exists($logs) -or ([IO.File]::GetAttributes($logs) -band [IO.FileAttributes]::ReparsePoint)) { return }
    $byStamp = @{}
    $sets = @(
        @($logs, '^(?:run-(?<stamp>[0-9]{8}-[0-9]{6})\.log(?:\.err)?|settings-(?<stamp>[0-9]{8}-[0-9]{6})\.txt)\z'),
        @((Join-Path $logs 'launcher'), '^launcher-(?<stamp>[0-9]{8}-[0-9]{6})\.jaxe\.ini\z')
    )
    foreach ($set in $sets) {
        if (-not [IO.Directory]::Exists($set[0]) -or ([IO.File]::GetAttributes($set[0]) -band [IO.FileAttributes]::ReparsePoint)) { continue }
        foreach ($f in [IO.Directory]::GetFiles($set[0])) {
            $m = [regex]::Match([IO.Path]::GetFileName($f), $set[1])
            if (!$m.Success) { continue }
            $stamp = $m.Groups['stamp'].Value
            if (!$byStamp.ContainsKey($stamp)) { $byStamp[$stamp] = [Collections.ArrayList]::new() }
            [void]$byStamp[$stamp].Add($f)
        }
    }
    foreach ($stamp in @($byStamp.Keys | Sort-Object -Descending | Select-Object -Skip $keep)) {
        foreach ($f in $byStamp[$stamp]) { try { [IO.File]::Delete($f) } catch { Write-Verbose $_ } }
    }
}
function Update-GameRunning {
    if ($script:tuning) { return }
    # The game is a jaxe.exe started as "run <the game's exe> --execute"; a
    # shader compile is the same exe started as "precompile" (the one this
    # launcher started is left out by its pid). Without the command line a
    # compile started elsewhere (a console, a script) would be taken for the
    # game, and the launcher would say "game running" with no game.
    # Even a run that ended before the first timer tick needs an exit check.
    $ended = $null
    if ($script:playProcess -and $script:playProcess.HasExited) {
        $ended = $script:playProcess
        $script:playProcess = $null
    }
    $p = $script:playProcess
    foreach ($proc in @(Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue)) {
        if ($p) { break }
        if ($proc.Id -eq $script:compilePid) { continue }
        $cmd = (Get-CimInstance Win32_Process -Filter "ProcessId=$($proc.Id)" -ErrorAction SilentlyContinue).CommandLine
        if (-not $cmd) { continue }
        # "run <the game's exe> --execute" is the game; "precompile" is a
        # shader compile, and anything else is neither.
        if (($cmd -match '(?i)(^|\s)run(\s|$)') -and ($cmd -notmatch '(?i)(^|\s)precompile(\s|$)')) {
            $p = $proc
            # Keep an already running game across polls too. CIM may no longer
            # have the command line by the time the process exits.
            if ($proc -is [Diagnostics.Process]) {
                try { [void]$proc.Handle; $script:playProcess = $proc } catch { Write-Verbose $_ }
            }
            break
        }
    }
    $on = [bool]$p
    $changed = ($on -ne $script:gameRunning)
    $script:gameRunning = $on
    # The launcher steps aside while the game runs and comes back when it ends, whoever started the game (Play, a
    # restart from F10). By DexterZoo.
    if ($changed -and $script:uiWin) {
        try { if ($on) { $script:uiWin.Hide() } else { $script:uiWin.Show(); [void]$script:uiWin.Activate() } } catch { Write-Verbose $_ }
    }
    if ($changed -and $script:IdentityHome) {
        # A separate -NoGui restart from F10 may have switched profiles.
        try { Set-SaveIdentity (Get-ActiveIdentity); Set-StatusLine } catch { Write-Warning $_ }
    }
    # An immediate replay must neither drop an unfinished check nor give
    # that check a new game's crash record. Keep the oldest check first.
    if ($ended -or (!$on -and $changed)) {
        $started = $script:gameStart
        if (!$started -and $ended) { try { $started = $ended.StartTime } catch { Write-Verbose $_ } }
        if ($script:crashChecks.Count) {
            # A second game can exit before it is ever seen running.
            foreach ($prior in $script:crashChecks) {
                if (!$prior.BeforeUtc) { $prior.BeforeUtc = if ($started) { $started.ToUniversalTime() } else { [DateTime]::UtcNow } }
            }
        }
        $code = try { $ended.ExitCode } catch { $null }
        if ($ended.JaxeRunLog) {
            $recovery = if ($script:restartPids -notcontains $ended.Id) { $ended.JaxeRecovery }
            Write-PlayHistory $ended.JaxeRunLog 'exited' $null $code $recovery
        }
        if ($ended -and $script:restartPids -contains $ended.Id) {
            Write-CrashDecision 'skip: launcher restart'
        } else {
            $script:crashChecks.Enqueue([pscustomobject]@{
                Path = $ended.JaxeRunLog; Code = $code; Started = $started; BeforeUtc = $null; ProcessId = $ended.Id
                Attempts = 0; Startup = $false; Handled = $false; Sending = $false; Retry = $false
            })
        }
        $script:gameStart = $null
    }
    $newStart = $false
    if ($on -and !$script:gameStart) {
        $script:gameStart = try { $p.StartTime } catch { $null }
        if (!$script:gameStart) { $script:gameStart = Get-Date }
        $newStart = $true
        foreach ($prior in $script:crashChecks) {
            if (!$prior.BeforeUtc) {
                $prior.BeforeUtc = $script:gameStart.ToUniversalTime()
                Write-CrashDecision 'defer: next game started'
            }
        }
    }
    # The running time ticks on; the rest changes only when the game starts or ends.
    if ($on -or $changed) { try { Set-GameRunningLook $on } catch { Write-Verbose $_ } }
    if ($changed -and $on) {
        Update-PlayState
        if ($flickerCard) { try { Update-FlickerCard (Get-Launch $hw $s) } catch { Write-Verbose $_ } }
    }
    if ($changed -or $ended -or $newStart) { try { Sync-DiscordPresence } catch { Write-Verbose $_ } }
    # Check before the potentially long last-session scan. A busy file gets
    # another chance on the existing two-second timer without blocking the UI.
    if (!$on -and $script:crashChecks.Count -and !$script:bgBusy) { Ask-CrashUpload }
    if (-not $on -and ($changed -or $ended)) {
        if ($script:pendingRows.Count -and !$script:searchActive) { $script:rowTimer.Start() }
        try { Update-Folder } catch { Write-Verbose $_ }
        $script:refreshLastSession = $true
    }
    if (!$on -and $script:refreshLastSession -and !$script:crashChecks.Count -and !$script:crashChecking) {
        $script:refreshLastSession = $false
        try { Update-LastSession } catch { Write-Verbose $_ }
        Update-ViseMenuLabel
    }
}
$script:gameTimer = New-Object Windows.Threading.DispatcherTimer
$script:gameTimer.Interval = [TimeSpan]::FromSeconds(2)
$script:gameTimer.Add_Tick({ try { Update-GameRunning } catch { Write-CrashDecision "poll failed: $($_.Exception.GetType().Name)" } })
$uiTweakChip.Add_MouseLeftButtonUp({
    # The first page with changes.
    foreach ($pg in $script:uiPages) { if ($pg.Settings -and $pg.Badge.Visibility -eq 'Visible') { Select-Page $pg.Index; return } }
})
function Set-DockSummary([string]$sum) {
    $uiDockSummary.Inlines.Clear()
    $parts = $sum -split '\s+\|\s+', 2
    $r1 = New-Object Windows.Documents.Run $parts[0].Trim(); $r1.FontWeight = 'SemiBold'; Res $r1 'Foreground' 'TextBrush'
    $uiDockSummary.Inlines.Add($r1)
    if ($parts.Count -gt 1) {
        $r2 = New-Object Windows.Documents.Run ('   ' + [char]0x00B7 + '   '); Res $r2 'Foreground' 'FaintBrush'
        $r3 = New-Object Windows.Documents.Run $parts[1].Trim(); Res $r3 'Foreground' 'MutedBrush'
        $uiDockSummary.Inlines.Add($r2); $uiDockSummary.Inlines.Add($r3)
    }
    $uiDockSummary.ToolTip = $sum
}
function Show-Tier([switch]$FromEdit) {
    if (-not $script:ready) { return }
    if (!$FromEdit) { Read-Form }
    $followAdapter = $script:updatedHardware.Gen -eq 'RDNA1' -or $script:classicHardware.Gen -eq 'RDNA1'
    $active = if ($s.ProfileRules -eq 'Classic' -and !$followAdapter) { $script:classicHardware } else { $script:updatedHardware }
    if (![object]::ReferenceEquals($script:hw, $active)) {
        $script:hw = $active
        Update-ProfCardTexts
        Update-NeuralChoices
        # A retry clears Tag until the new check finishes.
        if ($script:barChip.Tag -and $script:barSnapshot) { Update-RebarDisplay }
    }
    if ($script:editTimer.IsEnabled) { $script:editTimer.Stop() }
    if ($script:fixExtra -ne $s.Extra -or $script:fixGpu -ne $script:updatedHardware.Gpu -or
        $script:fixProfile -ne $s.Profile -or $script:fixEngine -ne $s.Engine) { Update-FixRows }
    $uiCheckOnPlay.IsChecked = ($s.CheckUpdatesOnPlay -eq 'On')
    Sync-AutoHideHelp
    Sync-UiScale
    $low = ((Get-Profile $hw $s) -eq 'Low end')
    $small = $hw.VramGB -gt 0 -and $hw.VramGB -lt 8 -and !$hw.ClassicVramGB
    $uiProfNoteText.Text = if ($small) {
        TL 'ui.smallCard' 'Limited video memory. Series S can reduce memory use.'
    } elseif ($low) {
        TL 'ui.profLowNote' 'Lighter detail applies below 10 GB VRAM or 15 GB RAM, or on selected mobile GPUs.'
    } else { '' }
    $smallCardBtn.Visibility = if ($small -and ($s.Console -ne 'Series S' -or $s.FrameGen -ne 'Off' -or
        $s.AmdNrFgMode -ne 'Off' -or $s.FrameRate -eq '30 game, 60 shown')) { 'Visible' } else { 'Collapsed' }
    $script:uiProfNote.Visibility = $(if ($low) { 'Visible' } else { 'Collapsed' })
    if ($boxes['FsrVersion']) {
        $boxes['FsrVersion'].IsEnabled = $s.Upscaler -notin 'FSR 4.1.2 Lite (Experimental)','DittoSR (Experimental)','NoExcuse-SR','FSR 4 INT8 Exact (RX 6000/7000)','FSR 4 FP8 Exact (RX 9000)'
    }
    if ($boxes['UpscaleQuality']) { $boxes['UpscaleQuality'].IsEnabled = $s.Upscaler -notin 'Off','Game' }
    if ($boxes['Upscaler']) { $script:uiRows.Upscaler.Hint.Text = Get-HelpHint 'Upscaler' }
    Update-NoExcuseFgView
    Update-NoExcuseView
    $selectedEngine = Select-PlayEngine $hw $s
    Update-ShaderOptimizerView $selectedEngine
    if ($boxes['D_global_illumination_quality']) { Set-Val 'D_global_illumination_quality' }
    $script:flareVisible = ($s.Engine -ne 'RX 6000 build' -or $s.GraphicsDriver -eq 'RADV (Experimental)') -and (Test-FlareEngine $selectedEngine)
    if (!$script:searchActive) { Update-LensEffectsView }
    Update-NeuralView
    $preview = $null
    $launchSummary = try {
        $preview = Get-Launch $hw $s
        Update-FlickerCard $preview
        $preview.Summary
    } catch { '' }
    $script:inspectorLaunch = $preview
    $script:packSelections = $preview.Env.JAXE_SUPPORT_PACK -split ','
    Update-CpuRamBadge $hw $s.SupportPack $script:packSelections
    foreach ($key in 'PackStorage','PackTextures','PackRam','PackApu','PackDsp') {
        $row = $script:uiRows[$key]
        if (!$row.Ctl) { continue }
        Set-Val $key
        $row.Hint.Text = if ($row.Ctl.IsEnabled -and $s[$key] -eq 'On' -and $preview -and
            $key.Substring(4) -notin $script:packSelections) {
            TL 'pack.skipped' 'Skipped for this hardware, engine or existing settings.'
        } else { Get-HelpHint $key }
    }
    $prof = if ($preview) { $preview.GpuProfile } else { Get-SeriesProfile $script:updatedHardware $s }
    $legacyHw = $script:updatedHardware
    $legacyVisible = $s.LegacyGpu -ne 'Auto' -or
        $legacyHw.Gpu -match '\bGTX\s*(10[5-8]0|16[356]0)(?:Ti|M|SUPER)?\b|\bVega\s*(56|64)\b' -or
        $legacyHw.Gen -in 'Polaris','RDNA1' -or
        ($legacyHw.VramGB -gt 0 -and $legacyHw.VramGB -le 8 -and
            ($legacyHw.Gen -in 'RDNA2','RDNA3' -or $legacyHw.Gpu -match '\bRTX\s*(2060|3050)(?:Ti|SUPER)?\b'))
    $legacySection.Wrap.Visibility = if ($legacyVisible) { 'Visible' } else { 'Collapsed' }
    if ($script:detectedSeries -eq 'Other') {
        $resetHint.Text = TL 'ui.profileReset' 'Picking a card resets profile settings. GPU fixes follow your hardware.'
        Res $resetHint 'Foreground' 'MutedBrush'
    } elseif ($prof -eq 'Other') {
        $resetHint.Text = TL 'ui.genericActive' 'Generic GPU profile active. Check System settings and advanced switches.'
        Res $resetHint 'Foreground' 'WarnBrush'
    } else {
        $resetHint.Text = (TL 'ui.gpuIdentified' 'Detected {0}. Using {1}.') -f $hwT2.Text,$script:detectedSeries
        Res $resetHint 'Foreground' 'GoodBrush'
    }
    foreach ($card in $script:uiProfCards) {
        if ($card.Tag -ne 'Auto') { continue }
        if ($preview.Nvidia4GB) {
            $card.DescTb.Text = "$($preview.GpuProfile) / NVIDIA 4 GB"
        } elseif ($card.DescTb.Text -like '*/ NVIDIA 4 GB') {
            $card.DescTb.Text = (([string]$card.TextHolder.Text) -split "`n", 2)[1]
        }
    }
    if ($prof -notin $SeriesProfiles -and $prof -notin 'RX 5000','Other') { $prof = 'Auto' }
    $prev = $script:uiSetting; $script:uiSetting = $true
    try {
        foreach ($rb in $script:uiProfCards) {
            $on = $rb.Visibility -eq 'Visible' -and $rb.Tag -eq $prof
            if ($rb.IsChecked -ne $on) { $rb.IsChecked = $on }
        }
    } finally { $script:uiSetting = $prev }
    Set-StatusLine

    # Settings changed from their default: an accent dot by the name; counts on the sidebar tabs.
    $modCount = @{}
    foreach ($rec in $script:uiRows.Values) {
        $key = $rec.Key
        if ($key -in 'Theme','Language') { continue }
        $isMod = ([string]$s[$key] -ne $rec.Base -and !$script:nrOverrides.ContainsKey($key))
        if ($s.SupportPack -ne 'Custom' -and $key -in 'PackStorage','PackTextures','PackRam','PackApu','PackDsp') { $isMod = $false }
        if ($isMod -and $rec.Sec -eq $script:lensSection) {
            $isMod = if ($key -eq 'D_lens_flare_intensity') { $script:flareVisible }
                else { $script:lensAvailable -and ($key -eq 'LensEffects' -or $s.LensEffects -eq 'Custom') }
        }
        if ($isMod -and $keyPage[$key] -eq 'Neural') { $isMod = Test-NeuralRow $key }
        if ($rec.Changed -ne $isMod) {
            $rec.Changed = $isMod
            if ($rec.Dot) { $rec.Dot.Visibility = $(if ($isMod) { 'Visible' } else { 'Collapsed' }) }
        }
        if ($isMod) { $modCount[$keyPage[$key]] = 1 + [int]$modCount[$keyPage[$key]] }
    }
    $tot = 0
    foreach ($pg in $script:uiPages) {
        if (-not $pg.Settings) { continue }
        $n = [int]$modCount[$pg.Key]; $tot += $n
        $pg.Badge.Visibility = $(if ($n -gt 0) { 'Visible' } else { 'Collapsed' })
        $pg.BadgeText.Text = [string]$n
        $pg.Badge.ToolTip = "$n " + $(if ($n -ne 1) { T 'footer.tweaks' } else { T 'footer.tweak' })
    }
    # Launch dock: a chip when anything differs from the defaults.
    $uiTweakChip.Visibility = $(if ($tot -gt 0) { 'Visible' } else { 'Collapsed' })
    $uiTweakText.Text = "$tot " + $(if ($tot -ne 1) { T 'footer.tweaks' } else { T 'footer.tweak' })
    Set-DockSummary $launchSummary
    Update-PlayState
    if ($script:uiDescKey) { Set-Desc $script:uiDescKey }
    try { Sync-DiscordPresence } catch { Write-Verbose $_ }
}

# =============================== theme and language ===============================
function Switch-Theme($name) {
    Set-UiTheme $name
    $s.Theme = $script:CurTheme
    Set-Val 'Theme'
    $script:ready = $true
    Show-Tier
    Show-Toast ((TL 'ui.themeSet' 'Theme: {0}') -f $script:CurTheme) 'E790'
}
function Apply-Language {
    foreach ($alK in @($labels.Keys)) { $labels[$alK] = T "lbl.$alK" }
    foreach ($alK in @($help.Keys)) { $help[$alK] = T "help.$alK" }
    Update-ViseMenuLabel
    $alPrev = $script:uiSetting; $script:uiSetting = $true
    try {
        foreach ($r in $script:uiRows.Values) {
            $r.SearchText = $null
            if (!$r.Border) { continue }
            $r.Label.Text = $labels[$r.Key]
            $r.Hint.Text = Get-HelpHint $r.Key
            $r.Hint.Visibility = $(if ($r.Hint.Text) { 'Visible' } else { 'Collapsed' })
            $r.Dot.ToolTip = (TL 'ui.changed' 'Changed from the default')
            if ($r.Kind -eq 'slider') {
                $r.ValText.Text = Get-SliderText $r.Key $r.State
            } elseif (($r.Kind -eq 'seg' -or $r.Kind -eq 'combo') -and $r.Key -ne 'Language') {
                foreach ($li in $r.Ctl.Items) {
                    if ($li -is [Windows.FrameworkElement] -and $null -ne $li.Tag) { $li.Content = (Get-OptDisplay $r.Key ([string]$li.Tag)) }
                }
                if ($r.Kind -eq 'combo' -and $r.Ctl.SelectedIndex -ge 0) {
                    $ix = $r.Ctl.SelectedIndex; $r.Ctl.SelectedIndex = -1; $r.Ctl.SelectedIndex = $ix
                }
            }
        }
    } finally { $script:uiSetting = $alPrev }
    foreach ($alR in @($script:trList)) {
        try { $v = $alR.Pre + (T $alR.K); if ($alR.Fx) { $v = & $alR.Fx $v }; $alR.C.($alR.Prop) = $v } catch { }
    }
    foreach ($pg in $script:uiPages) {
        $pg.NavText.Text = T ('nav.' + $pg.Key)
        $pg.Nav.ToolTip = "$(T ('nav.' + $pg.Key))  ($($pg.Index + 1))"
    }
    Update-ProfCardTexts
    Update-SlotButtons
    Update-AmdNrStatusCard
    if ($script:fixRows) { Update-FixRows }
    if ($uiLsCard) { try { Update-LastSession } catch { } }
    if (-not $script:gameRunning) { Update-Folder }
    $xtBtn.ToolTip = (T 'btn.switches')
    $xtCopy.ToolTip = TL 'sw.copy' 'Copy Extra'
    if ($script:uiLogShown) { try { Set-LogView $script:logMode } catch { } }
    $script:autoHideApplied = $null
    Show-Tier
    if ($script:searchActive) { Update-GlobalSearch $uiSearchText.Text }
    if ($boxes['Language']) { Set-Desc 'Language' } elseif ($script:uiDescKey) { Set-Desc $script:uiDescKey } else { Clear-Desc }
    if ($script:gameRunning) { Set-GameRunningLook $true; Update-PlayState }
}

# =============================== Play ===============================
$uiPlayBtn.Add_Click({
    Read-Form; Save-Settings $s
    if ($s.CheckUpdatesOnPlay -eq 'On' -and -not (Check-Update -BeforePlay)) { return }
    if (-not (Read-TitleInfo $s.GameDir)) { Select-Page 0 }
    $opt = [string](Get-Launch $hw $s).Env.JAXE_SHADER_OPT
    $had = $s.ShaderOptSeen -or ((Test-Path -LiteralPath $Cache) -and (Get-ChildItem -LiteralPath $Cache -Recurse -File -ErrorAction SilentlyContinue | Select-Object -First 1))
    if ($s.ShaderOptSeen -ne $opt) {
        $s.ShaderOptSeen = $opt; Save-Settings $s
        if ($had -and (Show-Msg (TL 'msg.shaderOffer' "Shader settings changed. Prepare known shaders now to reduce stutter?`nIf you skip this, the game will prepare them as needed.") 'YesNo' 'Question') -eq 'Yes') { Start-Compile }
    }
    $started = Start-Game $s $hw | Where-Object { $_ -is [Diagnostics.Process] } | Select-Object -Last 1
    if ($started) { $script:playProcess = $started; $script:restartPids = @() }
    try { Update-GameRunning } catch { Write-Verbose $_ }
})

# =============================== keyboard ===============================
$script:uiWin.Add_PreviewKeyDown({
    param($snd, $ev)
    if ($script:bgBusy -and !$script:compiling -and $ev.SystemKey -ne 'F4') { $ev.Handled = $true; return }
    $key = $(if ($ev.Key -eq 'System') { $ev.SystemKey } else { $ev.Key })
    $mods = [Windows.Input.Keyboard]::Modifiers
    $ctrl = ($mods -band [Windows.Input.ModifierKeys]::Control) -ne 0
    $shift = ($mods -band [Windows.Input.ModifierKeys]::Shift) -ne 0
    $alt = ($mods -band [Windows.Input.ModifierKeys]::Alt) -ne 0
    $fe = [Windows.Input.Keyboard]::FocusedElement
    $typing = ($fe -is [Windows.Controls.TextBox])
    $dropped = ($fe -is [Windows.Controls.ComboBox] -and $fe.IsDropDownOpen) -or ($fe -is [Windows.Controls.ComboBoxItem])
    if ($key -eq 'Escape') {
        if ($dropped) { return }
        if ($typing) {
            if ($fe -eq $uiSearchText -and $uiSearchText.Text.Length -gt 0) { $uiSearchText.Text = '' }
            [void]$script:uiPages[$script:uiCurPage].Nav.Focus()
            $ev.Handled = $true
        } elseif ($script:searchActive) { $uiSearchText.Text = ''; $ev.Handled = $true }
        return
    }
    if ($key -eq 'F5' -or ($ctrl -and ($key -eq 'Return' -or $key -eq 'Enter'))) {
        if ($uiPlayBtn.IsEnabled) { $uiPlayBtn.RaiseEvent((New-Object Windows.RoutedEventArgs ([Windows.Controls.Primitives.ButtonBase]::ClickEvent))) }
        $ev.Handled = $true; return
    }
    if ($ctrl -and $key -eq 'Tab') {
        $cnt = $script:uiPages.Count; $cur = $script:uiCurPage
        Select-Page $(if ($shift) { ($cur + $cnt - 1) % $cnt } else { ($cur + 1) % $cnt })
        $ev.Handled = $true; return
    }
    if ($ctrl -and $key -eq 'F') { [void]$uiSearchText.Focus(); $uiSearchText.SelectAll(); $ev.Handled = $true; return }
    if ($typing -or $ctrl -or $alt -or $shift -or $dropped) { return }
    if ($key.ToString() -match '^(?:D|NumPad)([1-8])$') {
        $idx = [int]$Matches[1] - 1
        if ($idx -lt $script:uiPages.Count) { Select-Page $idx; $ev.Handled = $true }
    }
})

# =============================== controller (XInput) ===============================
# D-pad or left stick: up/down move between controls (the focus ring shows where), left/right change the value.
# A: press / open a list / pick. B: close a list or back out. LB / RB: previous / next page. Start: Play.
# Right stick: scroll. Only while a launcher window is in front, so the game's own use of the pad never reaches it.
$script:padPrev = 0; $script:padRep = @{ 1 = 0; 2 = 0; 4 = 0; 8 = 0 }
function Send-PadDir([int]$m) {
    $fe = [Windows.Input.Keyboard]::FocusedElement
    $open = ($fe -is [Windows.Controls.ComboBoxItem]) -or ($fe -is [Windows.Controls.ComboBox] -and $fe.IsDropDownOpen)
    $vert = ($m -eq 1 -or $m -eq 2)
    if ($open) { [jaxeUi.Native]::Key($(switch ($m) { 1 { 0x26 } 2 { 0x28 } 4 { 0x26 } 8 { 0x28 } }), $false); return }
    if ($vert) { [jaxeUi.Native]::Key(0x09, ($m -eq 1)); return }
    $left = ($m -eq 4)
    if ($fe -is [Windows.Controls.ComboBox]) { [jaxeUi.Native]::Key($(if ($left) { 0x26 } else { 0x28 }), $false); return }
    [jaxeUi.Native]::Key($(if ($left) { 0x25 } else { 0x27 }), $false)
}
function Step-Pad {
    if ($script:tuning) { return }
    $b = [jaxeUi.Pad]::Read()
    # XInput scans once a second with no device. Keep 40 ms responsiveness
    # while connected, without waking the dispatcher 25 times/s while unplugged.
    if ($b -lt 0) {
        $script:padTimer.Interval = [TimeSpan]::FromSeconds(1)
        $script:padPrev = 0
        return
    }
    if ($script:padTimer.Interval.TotalMilliseconds -ne 40) {
        $script:padTimer.Interval = [TimeSpan]::FromMilliseconds(40)
    }
    if (-not [jaxeUi.Native]::Ours()) { $script:padPrev = $b; return }
    $press = $b -band (-bnot $script:padPrev); $script:padPrev = $b
    $main = $script:uiWin.IsActive
    $now = [Environment]::TickCount
    foreach ($m in 1, 2, 4, 8) {
        if (-not ($b -band $m)) { continue }
        if ($press -band $m) { $script:padRep[$m] = $now + 380 }
        elseif (($now - $script:padRep[$m]) -ge 0) { $script:padRep[$m] = $now + 110 }
        else { continue }
        Send-PadDir $m
    }
    if ($press -band 0x1000) {
        $fe = [Windows.Input.Keyboard]::FocusedElement
        if ($fe -is [Windows.Controls.ComboBox]) { $fe.IsDropDownOpen = -not $fe.IsDropDownOpen }
        elseif ($fe -is [Windows.Controls.ComboBoxItem]) { [jaxeUi.Native]::Key(0x0D, $false) }
        elseif ($fe -is [Windows.Controls.Primitives.ButtonBase]) { [jaxeUi.Native]::Key(0x20, $false) }
        elseif ($fe -is [Windows.Controls.Slider]) { $r = $script:uiRows[[string]$fe.Tag]; if ($r) { $r.ProfBtn.RaiseEvent((New-Object Windows.RoutedEventArgs ([Windows.Controls.Primitives.ButtonBase]::ClickEvent))) } }
        else { [jaxeUi.Native]::Key(0x0D, $false) }
    }
    if ($press -band 0x2000) { [jaxeUi.Native]::Key(0x1B, $false) }
    if (-not $main) { return }
    if ($press -band 0x0300) {
        $cnt = $script:uiPages.Count; $cur = $script:uiCurPage
        Select-Page $(if ($press -band 0x0100) { ($cur + $cnt - 1) % $cnt } else { ($cur + 1) % $cnt })
        [void]$script:uiPages[$script:uiCurPage].Nav.Focus()
    }
    if (($press -band 0x0010) -and $uiPlayBtn.IsEnabled) { $uiPlayBtn.RaiseEvent((New-Object Windows.RoutedEventArgs ([Windows.Controls.Primitives.ButtonBase]::ClickEvent))) }
    $ry = [jaxeUi.Pad]::RY
    if ([math]::Abs($ry) -gt 9000) { $uiScroll.ScrollToVerticalOffset([math]::Max(0, $uiScroll.VerticalOffset - $ry / 900)) }
}
$script:padTimer = [Windows.Threading.DispatcherTimer]::new()
$script:padTimer.Interval = [TimeSpan]::FromMilliseconds(40)
$script:padTimer.Add_Tick({ try { Step-Pad } catch { Write-LauncherDiagnostic 'Gamepad' $_ } })

function Initialize-DiscordPresence {
    if ($script:uiReads.ContainsKey('DiscordPresence') -or $script:reportedUiErrors.DiscordPresence) { return }
    . "$PSScriptRoot\launcher\discord.ps1"
    Start-UiRead 'DiscordPresence' $compilePresence @() {
        param($loaded)
        # A settings change or a new game may have occurred during compilation.
        if ($loaded) { Sync-DiscordPresence }
    }
}
$script:discordSig = ''
$script:discordState = ''
$script:discordSince = $null
function Get-TitleDisplayName($dir) {
    if (-not $dir) { return '' }
    $cfg = Join-Path $dir 'MicrosoftGame.Config'
    if (-not (Test-Path -LiteralPath $cfg -PathType Leaf)) { return '' }
    try {
        $text = Get-Content -LiteralPath $cfg -Raw -ErrorAction Stop
        $m = [regex]::Match($text, '<DisplayName>\s*([^<]+?)\s*</DisplayName>')
        if ($m.Success) { return [System.Net.WebUtility]::HtmlDecode($m.Groups[1].Value.Trim()) }
    } catch { }
    ''
}
function Sync-DiscordPresence {
    $id = ([string]$DiscordAppId).Trim()
    if ([string]$s.DiscordPresence -ne 'On' -or $id -notmatch '^\d{15,25}$') {
        if ($script:discordSig) { $script:discordSig = ''; [jaxeLauncher.DiscordPresence]::Disable() }
        return
    }
    if (-not ('jaxeLauncher.DiscordPresence' -as [type])) {
        Initialize-DiscordPresence
        return
    }
    $game = [bool]$script:gameRunning
    $now = Get-Date
    # Game state (Waiting, Playing, Crashed) and the moment it began: Discord shows the elapsed time from that moment.
    # Crashed is set by the crash check and stays until the next game starts.
    if ($game) {
        if ($script:discordState -ne 'Playing' -or -not $script:discordSince -or ($script:gameStart -and [datetime]$script:discordSince -ne [datetime]$script:gameStart)) {
            $script:discordState = 'Playing'
            $script:discordSince = if ($script:gameStart) { [datetime]$script:gameStart } else { $now }
        }
    } elseif ($script:discordState -ne 'Crashed' -and $script:discordState -ne 'Waiting') {
        $since = $now
        if (-not $script:discordState) { try { $since = [Diagnostics.Process]::GetCurrentProcess().StartTime } catch { $since = $now } }
        $script:discordState = 'Waiting'; $script:discordSince = $since
    }
    if (-not $script:discordSince) { $script:discordSince = $now }
    $stateLabel = if ($game) { 'Playing' } elseif ($script:discordState -eq 'Crashed') { 'Crashed' } else { 'Waiting' }
    $sinceUnix = 0L
    try { $sinceUnix = [long]([DateTimeOffset]$script:discordSince).ToUnixTimeSeconds() } catch { $sinceUnix = 0L }
    $profile = try { [string](Get-Profile $hw $s) } catch { '' }
    if (-not $profile) { $profile = [string]$s.Profile }
    $name = if ($game -or $stateLabel -eq 'Crashed') { Get-TitleDisplayName $s.GameDir }
    if ($game) { $details = if ($name) { $name } else { 'In game' } }
    elseif ($stateLabel -eq 'Crashed') { $details = if ($name) { "$name crashed" } else { 'Game crashed' } }
    else { $details = 'In the launcher' }
    if ($details.Length -gt 128) { $details = $details.Substring(0, 127) + [string][char]0x2026 }
    $state = "$stateLabel  $([string][char]0x00B7)  Profile: $profile"
    if ($state.Length -gt 128) { $state = $state.Substring(0, 128) }
    $art = ([string]$DiscordAssetKey).Trim()
    $sig = '{0}|{1}|{2}|{3}|{4}|{5}|{6}|{7}' -f $id, $stateLabel, $sinceUnix, $profile, $name, $details, $art, $Version
    if ($sig -eq $script:discordSig) { return }
    $act = [ordered]@{ details = $details; state = $state }
    if ($art) { $act['assets'] = [ordered]@{ large_image = $art; large_text = "jaxe+ $Version" } }
    if ($sinceUnix -gt 0) { $act['timestamps'] = [ordered]@{ start = $sinceUnix } }
    $script:discordSig = $sig
    [jaxeLauncher.DiscordPresence]::Start($id, ($act | ConvertTo-Json -Compress -Depth 5))
}

# =============================== start ===============================
# Check the end of the newest run without scanning a multi-GB debug log on exit.
function Read-CrashRunTail($run, [ref]$commitPrefix) {
    if ($commitPrefix) { $commitPrefix.Value = '' }
    if (-not $run) { return '' }
    try {
        $stream = [IO.File]::Open($run.FullName, 'Open', 'Read', [IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete)
        $reader = [IO.StreamReader]::new($stream)
        try {
            $length = $reader.BaseStream.Length
            if ($length -gt 1MB) {
                [void]$reader.Peek() # Detect a BOM before seeking.
                [void]$reader.BaseStream.Seek(-1MB, [IO.SeekOrigin]::End)
                $reader.DiscardBufferedData()
            }
            $tail = $reader.ReadToEnd()
            if ($commitPrefix -and $length -gt 1MB -and
                $tail.IndexOf('memory allocation of ', [StringComparison]::OrdinalIgnoreCase) -ge 0 -and
                $tail -match '(?im)^[ \t]*memory allocation of [0-9]{1,20} bytes failed[ \t]*\r?$') {
                # Bound the extra read to the first MiB on the same open stream.
                # Never join fragments across a gap in a larger log.
                try {
                    $bytes = [byte[]]::new([Math]::Min([long]1MB, $length - 1MB))
                    [void]$stream.Seek(0, [IO.SeekOrigin]::Begin)
                    $count = $stream.Read($bytes, 0, $bytes.Length)
                    $head = $reader.CurrentEncoding.GetString($bytes, 0, $count)
                    if ($count -lt $length - 1MB) { $head = $head.Substring(0, $head.LastIndexOf([char]10) + 1) }
                    $commitPrefix.Value = $head
                } catch [IO.IOException] { Write-Verbose 'Only the end of the run log was available' }
            }
            $tail
        } finally { $reader.Dispose() }
    } catch [IO.IOException], [UnauthorizedAccessException] { return $null }
}

# Keep only decisions and codes here. No user paths, log contents or credentials.
function Write-CrashDecision([string]$reason) {
    try {
        $dir = Join-Path $Root 'logs\launcher'
        [void][IO.Directory]::CreateDirectory($dir)
        $file = Join-Path $dir 'crash-prompt.log'
        if ([IO.File]::Exists($file) -and [IO.FileInfo]::new($file).Length -gt 64KB) { [IO.File]::WriteAllText($file, '') }
        [IO.File]::AppendAllText($file, "$([DateTime]::UtcNow.ToString('o')) $reason`r`n")
    } catch { Write-Verbose $_ }
}

function Send-CrashReport([bool]$automatic) {
    do {
        Set-UiBusy $true (TL 'ui.sending' 'Sending the crash report...') ''
        $script:bgBusy = $true
        try {
            Update-UiNow
            $r = Send-Report 'crash'
        } finally { $script:bgBusy = $false; Set-UiBusy $false }
        if ($script:closing) { return }
        if ($r.Ok) { Write-CrashDecision 'delivery accepted' }
        elseif ($r.Error -match '^[a-z_]{1,32}$|^http \d{3}$') { Write-CrashDecision "delivery failed: $($r.Error)" }
        if ($r.Ok) {
            if (-not $automatic) { Show-Msg (Get-ReportResultText $r) | Out-Null }
            return
        }
        $why = Get-ReportResultText $r
        # A timeout may already have reached the relay. Only the player can retry.
        if ($r.Error -in 'rate_limited','daily_limit','bad_tester_key') {
            $save = TL 'msg.crashSaveFailed' 'Save the logs to your desktop instead?'
            if ((Show-Msg "$why`n`n$save" 'YesNo' 'Warning' @{Yes=(TL 'ui.btn.saveLogs' 'Save logs');No=(TL 'ui.btn.Cancel' 'Cancel')}) -eq 'Yes') { Save-Logs }
            return
        }
        $options = TL 'msg.crashRetry' 'You can retry or save the logs to your desktop.'
        $answer = Show-Msg "$why`n`n$options" 'YesNoCancel' 'Warning' @{Yes=(TL 'ui.btn.Retry' 'Retry');No=(TL 'ui.btn.saveLogs' 'Save logs')}
        if ($answer -eq 'No') { Save-Logs }
        $automatic = $false
    } while ($answer -eq 'Yes')
}

# Run once at startup and on exit. A modal dialog pumps WPF events, so the
# in-memory guard covers re-entry while CrashSeen still holds the previous run.
function Ask-CrashUpload {
    if ($script:crashChecking) { return }
    if ($script:gameRunning -or $script:closing -or $NoGui) { Write-CrashDecision 'defer: game running, closing or no GUI'; return }
    if (!$script:crashChecks.Count) {
        $script:crashChecks.Enqueue([pscustomobject]@{
            Path=$null; Code=$null; Started=$null; BeforeUtc=$null
            Attempts=0; Startup=$true; Handled=$false; Sending=$false; Retry=$false
        })
    }
    $check = $script:crashChecks.Peek()
    $check.Retry = $false
    $script:crashChecking = $true
    try {
        $check.Attempts++
        Invoke-CrashCheck $check
    } catch {
        Write-CrashDecision "check failed: $($_.Exception.GetType().Name) at line $($_.InvocationInfo.ScriptLineNumber)"
        # A dialog that failed to open can be offered again. Never replay a send.
        $check.Retry = $check.Attempts -lt 3 -and !$check.Handled -and !$check.Sending
        Write-Verbose $_
    } finally {
        if (!$check.Retry) { [void]$script:crashChecks.Dequeue() }
        $script:crashChecking = $false
        $script:crashSession = $null
        $script:crashExitSummary = $null
        $script:crashWithoutLogs = $false
    }
}

function Invoke-CrashCheck($check) {
    $last = $null
    if ($TitleId) {
        $data = Join-Path $DataRoot "$TitleId"
        $titleCrash = Get-ChildItem -LiteralPath (Join-Path $data 'temp') -Filter '*.crash.log' -File -ErrorAction SilentlyContinue |
            Where-Object { !$check.BeforeUtc -or $_.LastWriteTimeUtc -lt $check.BeforeUtc } |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        $last = Get-Item -LiteralPath (Join-Path $data 'crashes.log') -ErrorAction SilentlyContinue
        if (!$last -or ($check.BeforeUtc -and $last.LastWriteTimeUtc -ge $check.BeforeUtc) -or
            ($titleCrash -and $titleCrash.LastWriteTimeUtc -gt $last.LastWriteTimeUtc)) { $last = $titleCrash }
    }
    $run = if ($check.Path) { Get-Item -LiteralPath $check.Path -ErrorAction SilentlyContinue }
        else { Get-ChildItem -LiteralPath (Join-Path $Root 'logs') -Filter 'run-*.log.err' -File -ErrorAction SilentlyContinue |
            Where-Object { !$check.BeforeUtc -or $_.LastWriteTimeUtc -lt $check.BeforeUtc } |
            Sort-Object LastWriteTimeUtc, Name -Descending | Select-Object -First 1 }
    $seen = 0L
    [void][long]::TryParse([string]$s.CrashSeen, [ref]$seen)
    $code = if ($null -ne $check.Code) { '0x{0:X8}' -f [int]$check.Code } else { 'unknown' }
    $abnormal = $null -ne $check.Code -and $check.Code -ne 0
    if ($last -and $last.Name -eq 'crashes.log' -and $last.LastWriteTimeUtc.Ticks -gt $seen) {
        # The engine also appends nonterminal waits and recoveries here.
        # These alone cannot establish a crash. Keep independent exit evidence.
        $history = Read-CrashRunTail $last
        $latest = if ($history -match '(?m)^unix time \d+, process \d+\r?$') {
            Select-CrashHistory $history $check $run -Headline
        } else { $history }
        if ($null -eq $latest -or $latest -match '^jaxe: host GPU (?:not responding|responding again):') { $last = $titleCrash }
    }
    # Ignore older sessions when we observed this game's start. File times on
    # some volumes have two-second granularity.
    if ($check.Started) {
        $since = $check.Started.ToUniversalTime().AddSeconds(-2)
        if ($last -and $last.LastWriteTimeUtc -lt $since) { $last = $null }
        if (!$check.Path -and $run -and $run.LastWriteTimeUtc -lt $since) { $run = $null }
    } elseif ($run -and $last -and $last.LastWriteTimeUtc -lt $run.CreationTimeUtc.AddSeconds(-2)) {
        $last = $null
    }
    if ($last -and $last.LastWriteTimeUtc.Ticks -le $seen) { $last = $null }
    if (!$abnormal -and !$last -and $run -and $run.LastWriteTimeUtc.Ticks -le $seen) {
        Write-CrashDecision "skip: already handled, exit $code"; return
    }
    $commitPrefix = ''
    $tail = Read-CrashRunTail $run ([ref]$commitPrefix)
    # Only terminal messages count on their own. First-chance exceptions,
    # temporary GPU stalls and the ordinary device-removal diagnostics do not.
    $fatal = $tail -match '(?im)^(?:jaxe: (?:host GPU failure:|unhandled exception\b|panic on thread\b)|host abort \(the process exits with code 3\)|thread .+ panicked at )' -or
        $tail -match '(?im)(?:copies back: |mips: the title''s branch )[^\r\n]*; stopping\s*$|title: (?:aborts|calls terminate|passed an invalid parameter)\b|host GPU device removed (?:after|while)\b'
    $reportSummary = ''
    $diagnosis = Get-LaunchDiagnosis $tail $commitPrefix ([ref]$reportSummary)
    if ($reportSummary) { $script:crashExitSummary = $reportSummary }
    if ($diagnosis) { $fatal = $true }
    $clean = $tail -match 'title: suspending \((window closed|quit)'
    $freshTitleCrash = $check.Started -and $last -and $last.Name -like '*.crash.log' -and $last.LastWriteTimeUtc -ge $check.Started.ToUniversalTime()
    # bench-watch terminates the child after the drive writes its stop
    # marker. Only accept that exit for the same run without crash evidence.
    if (!$check.Startup -and $check.Code -eq -1 -and !$fatal -and !$last -and
        $tail -match 'drive bench: the done file is written \(STOP: the world was not reached in \d+ s\)') {
        Write-CrashDecision "skip: benchmark timed out before world entry, exit $code"; return
    }
    if (!$fatal -and !$freshTitleCrash -and $clean -and (!$last -or $last.LastWriteTimeUtc -le $run.LastWriteTimeUtc) -and
        (!$abnormal -or $check.Code -in -1,1,-1073741510)) {
        Write-CrashDecision "skip: normal quit, exit $code"; return
    }
    $waiting = ($run -and $null -eq $tail) -or (!$check.Startup -and !$fatal -and !$last -and (!$tail -or !$abnormal))
    if ($check.Attempts -lt 3 -and $waiting) {
        Write-CrashDecision "retry $($check.Attempts): waiting for logs, exit $code"
        $check.Retry = $true
        return
    }
    if (!$fatal -and !$last -and !$abnormal) {
        $reason = if ($run -and $null -eq $tail) { 'unreadable log' } else { 'no crash evidence' }
        Write-CrashDecision "skip: $reason, exit $code"; return
    }
    $ticks = if ($last) { $last.LastWriteTimeUtc.Ticks } else { 0L }
    if (($fatal -or $abnormal) -and $run) { $ticks = [Math]::Max($ticks, $run.LastWriteTimeUtc.Ticks) }
    if (!$abnormal -and $ticks -le $seen) { Write-CrashDecision 'skip: already handled'; return }
    if ($check.Startup -and !$seen -and $ticks -lt [DateTime]::UtcNow.AddDays(-1).Ticks) {
        Write-CrashDecision 'skip: old crash on first start'; return
    }
    if ($abnormal -and !$fatal -and !$last) {
        $script:crashExitSummary = "Game exited unexpectedly ($code)"
        $script:crashWithoutLogs = !$run -or $null -eq $tail
    }
    $script:crashSession = [pscustomobject]@{
        Path = $run.FullName; Started = $check.Started; BeforeUtc = $check.BeforeUtc; ProcessId = $check.ProcessId
    }
    foreach ($key in 'CrashReports','CrashData','DebugMode') {
        if ($boxes -and $boxes.Contains($key)) { $s[$key] = Get-Val $boxes[$key] }
    }
    # Offer a capture only for a terminal GPU failure. Ordinary device
    # diagnostics can also appear in CPU crashes and normal shutdown logs.
    $gpuFailure = $tail -match '(?im)^jaxe: host GPU failure:|host GPU device removed (?:after|while)\b' -or
        $code -in '0x887A0005','0x887A0006','0x887A0007'
    if (!$gpuFailure -and !$fatal -and $last -and $last.Name -eq 'crashes.log') {
        $gpuFailure = $latest -match '^jaxe: host GPU failure:'
    }
    $option = if ($gpuFailure -and !$diagnosis -and $s.CrashData -eq 'Off' -and $s.DebugMode -ne 'On') {
        @{
            Label = TL 'msg.captureNext' 'Capture extra GPU data for the next game only'
            Hint = TL 'msg.captureHint' 'May lower FPS. GPU snapshots stay on this PC and can make the full ZIP large.'
            Checked = $false
        }
    }
    # Keep the terminal signature local to the prompt. Never use a first-chance
    # address, a different exit, or a filename from an unrelated session.
    $exitDetail = if ($abnormal) { "Exit code $code" } else { '' }
    if ($run -and $run.Name -match '^run-[0-9]{8}-[0-9]{6}\.log\.err$' -and
        ($check.Path -or $check.Started -or ($check.Startup -and $fatal))) {
        $exceptions = [regex]::Matches([string]$tail, '(?im)^jaxe: unhandled exception\b[^\r\n]*')
        $signature = '^jaxe: unhandled exception (0x80000003|0xc0000005|0xc00000fd) at ([a-z0-9_.-]{1,100}\.(?:dll|exe)\+0x[0-9a-f]{1,16}|0x[0-9a-f]{1,16})(?=\s|$)'
        if ($exceptions.Count -and $exceptions[$exceptions.Count - 1].Value -match $signature -and
            (!$abnormal -or $Matches[1] -eq $code)) {
            if (!$abnormal) { $exitDetail = $Matches[1] }
            $exitDetail += "  $($Matches[2])"
        }
        if ($code -in '0x80000003','0xC0000005','0xC00000FD' -or (!$abnormal -and $exitDetail)) {
            $exitDetail += "`n$($run.Name)"
        }
    }
    $reason = if ($fatal) { 'fatal log' } elseif ($last) { 'crash record' } else { 'abnormal exit' }
    Write-CrashDecision "detected: $reason, exit $code, attempt $($check.Attempts)"
    # Discord shows Crashed (with a timer from now) until the next game starts.
    if (-not $check.Startup) {
        $script:discordState = 'Crashed'; $script:discordSince = Get-Date
        try { Sync-DiscordPresence } catch { Write-Verbose $_ }
    }
    $a = $null
    if ($ReportUrl -and $s.CrashReports -eq 'Always') {
        if ($diagnosis) { Show-Msg $diagnosis 'OK' 'Warning' | Out-Null }
        $check.Sending = $true
        Send-CrashReport $true
        if ($script:closing) { return }
    } elseif ($ReportUrl -and $s.CrashReports -ne 'Never') {
        $text = TL 'msg.crashSend' "The game closed unexpectedly.`n`nSend a crash report to the developers? It includes PC details and, when available, recent logs and settings. These can show your mission and location. User and PC names and network addresses are removed."
        if ($check.BeforeUtc) { $text = "An earlier game session closed unexpectedly.`n`n" + ($text -split "`n`n", 2)[-1] }
        if ($diagnosis) { $text = "$diagnosis`n`n$text" }
        if ($exitDetail) { $text += "`n`n$exitDetail" }
        $a = Show-Msg $text 'YesNoCancel' 'Question' @{ Yes=(TL 'ui.btn.sendReport' 'Send report'); No=(TL 'ui.btn.saveLogs' 'Save logs') } $option
        if ($a -notin 'Yes','No','Cancel') { throw 'Crash dialog returned no answer' }
    } else {
        $heading = if ($diagnosis) { $diagnosis } else { 'The game closed unexpectedly.' }
        if ($exitDetail) { $heading += "`n`n$exitDetail" }
        $save = Show-Msg "$heading`n`nSave logs to your desktop for a bug report?" 'YesNo' 'Question' @{Yes=(TL 'ui.btn.saveLogs' 'Save logs');No=(TL 'ui.btn.Cancel' 'Cancel')} $option
        if ($save -notin 'Yes','No') { throw 'Save dialog returned no answer' }
        $a = if ($save -eq 'Yes') { 'Save' } else { 'Cancel' }
    }
    $check.Handled = $true
    $arm = $option -and $option.Checked -and $a -in 'Yes','No','Save'
    if ($arm) {
        $s.CrashData = 'Next game'
        try { if ($boxes -and $boxes.Contains('CrashData')) { Set-Val 'CrashData' } } catch { Write-Verbose $_ }
        Write-CrashDecision 'GPU capture requested for next game'
    }
    if ($ticks -gt $seen) { $s.CrashSeen = $ticks.ToString() }
    if ($ticks -gt $seen -or $arm) {
        try { Save-Settings $s } catch { Write-CrashDecision 'could not persist crash settings' }
    }
    if ($a -eq 'Yes') { Send-CrashReport $false }
    elseif ($a -in 'No','Save') { Write-CrashDecision 'local save selected'; Save-Logs }
    elseif ($a -eq 'Cancel') { Write-CrashDecision 'dismissed' }
    # A 'device removed' crash with the AMD crash fix off on this card: offer it.
    if ($a -ne 'Cancel' -and $gpuFailure -and $hw.IsAMD -and $s.CrashFix -eq 'Auto' -and $hw.Gen -ne 'RDNA2') {
        if ($tail -match 'device removed') {
            if ((Show-Msg "The crash was the graphics driver stopping the game ('device removed').`n`nTurn on the AMD crash fix for this card? It often stops these crashes; it can make some shadows flicker, and the next start builds the shaders again once (a few minutes). (Graphics > AMD crash fix: set it back to Auto to undo.)" 'YesNo' 'Question') -eq 'Yes') {
                $s.CrashFix = 'On (all AMD cards)'; Save-Settings $s
                if ($boxes -and $boxes.Contains('CrashFix')) { Set-Val 'CrashFix' }
            }
        }
    }
    # Automatic reports stay non-interactive. Players can opt in from System.
    if ($option -and $ReportUrl -and $s.CrashReports -eq 'Always' -and !$script:closing) {
        Show-Toast (TL 'msg.gpuCrashTip' 'GPU crash detected. For extra diagnostics, choose System > Crash data > Next game.') 'E946'
    }
}

New-DesktopShortcut $s
# Narrow content: the tool grids fall to one column.
$uiPagesHost.Add_SizeChanged({
    $cols = $(if ($this.ActualWidth -lt 720) { 1 } else { 2 })
    foreach ($g in $script:uiToolGrids) { $g.Columns = $cols }
    # The Play page: four profiles in a row, two under 900 px; saved setups under quick setup.
    $uiProfGrid.Columns = $(if ($this.ActualWidth -lt 900) { 2 } else { 4 })
    Set-PlayLowerLayout ($this.ActualWidth -lt 900)
})
# Window size and place (winpos.json): kept within the screen.
$uiWork = [Windows.SystemParameters]::WorkArea
$uiDefW = [math]::Min(1480, [math]::Floor($uiWork.Width * 0.88)); $uiDefH = [math]::Floor($uiWork.Height * 0.95)
$script:uiWin.Width = $uiDefW; $script:uiWin.Height = $uiDefH
$script:uiWin.MinWidth = [math]::Min(1020, $uiWork.Width); $script:uiWin.MinHeight = [math]::Min(660, $uiWork.Height)
$uiWp = $null
try { $uiWpFile = Join-Path $Root 'winpos.json'; if (Test-Path -LiteralPath $uiWpFile) { $uiWp = Get-Content -LiteralPath $uiWpFile -Raw | ConvertFrom-Json } } catch { $uiWp = $null }
if ($uiWp -and $null -ne $uiWp.WinW -and $null -ne $uiWp.WinH -and $null -ne $uiWp.WinX -and $null -ne $uiWp.WinY -and $uiWp.Ui -eq 'wpf') {
    $rw = [math]::Min([math]::Max([double]$uiWp.WinW, $script:uiWin.MinWidth), $uiWork.Width)
    $rh = [math]::Min([math]::Max([double]$uiWp.WinH, $script:uiWin.MinHeight), $uiWork.Height)
    $script:uiWin.Width = $rw; $script:uiWin.Height = $rh
    $script:uiWin.Left = [math]::Max($uiWork.X, [math]::Min([double]$uiWp.WinX, $uiWork.Right - $rw))
    $script:uiWin.Top = [math]::Max($uiWork.Y, [math]::Min([double]$uiWp.WinY, $uiWork.Bottom - $rh))
    if ($uiWp.WinMax -eq $true) { $script:uiWin.WindowState = 'Maximized' }
} else {
    $script:uiWin.Left = $uiWork.X + [math]::Max(0, ($uiWork.Width - $script:uiWin.Width) / 2)
    $script:uiWin.Top = $uiWork.Y + [math]::Max(0, ($uiWork.Height - $script:uiWin.Height) / 2)
}
$script:uiWin.Add_Closing({
    $script:closing = $true
    $script:editTimer.Stop()
    $script:rowTimer.Stop()
    $script:searchTimer.Stop()
    $script:readTimer.Stop()
    foreach ($job in $script:uiReads.Values) {
        try { [void]$job.Ps.BeginStop($null, $null) } catch { }
    }
    if ($script:discordSig) { try { [jaxeLauncher.DiscordPresence]::Disable() } catch { Write-LauncherDiagnostic 'DiscordShutdown' $_ } }
    try {
        $b = if ($script:uiWin.WindowState -eq 'Normal') { New-Object Windows.Rect $script:uiWin.Left, $script:uiWin.Top, $script:uiWin.Width, $script:uiWin.Height } else { $script:uiWin.RestoreBounds }
        [ordered]@{ WinX = [int]$b.X; WinY = [int]$b.Y; WinW = [int]$b.Width; WinH = [int]$b.Height; WinMax = ($script:uiWin.WindowState -eq 'Maximized'); Ui = 'wpf' } |
            ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Root 'winpos.json') -Encoding UTF8
    } catch { Write-LauncherDiagnostic 'WindowPosition' $_ }
    try { Read-Form; Save-Settings $s } catch { Write-LauncherDiagnostic 'SaveSettings' $_ }
})
$script:uiWin.Add_Closed({ try { $script:padTimer.Stop() } catch { }; $script:uiApp.Shutdown() })
$script:uiWin.Add_Activated({
    Update-WindowsTheme
    if ($script:tuning) { return }
    try { [void](Sync-FromGame) } catch { Write-LauncherDiagnostic 'SyncFromGame' $_ }
    try { Update-Status } catch { Write-LauncherDiagnostic 'Status' $_ }
    try { Update-GameRunning } catch { Write-LauncherDiagnostic 'GameRunning' $_ }
})
$script:uiFirstShow = $true
function Expand-PlayWindow {
    if ($script:uiWin.WindowState -ne 'Normal' -or $script:uiCurPage -ne 0 -or $script:searchActive) { return }
    $script:uiWin.UpdateLayout()
    $over = $uiScroll.ScrollableHeight
    if ($over -le 0) { return }
    # The scroll viewer measures content before the root's scale transform.
    $work = [Windows.SystemParameters]::WorkArea
    $h = [math]::Min($work.Height, [math]::Ceiling($script:uiWin.ActualHeight + $over * $script:uiScaleNow) + 8)
    if ($h -le $script:uiWin.ActualHeight) { return }
    $script:uiWin.Height = $h
    $script:uiWin.Top = [math]::Max($work.Y, [math]::Min($script:uiWin.Top, $work.Bottom - $h))
}
$script:uiWin.Add_ContentRendered({
    if (-not $script:uiFirstShow) { return }
    $script:uiFirstShow = $false
    if ($script:startupEvent -match '^Local\\JaxeReady-[a-f0-9]{32}$') {
        # The updater may already have restored the old version on timeout.
        try { $ack = [Threading.EventWaitHandle]::OpenExisting($script:startupEvent) }
        catch { [Environment]::Exit(1) }
        try { [void]$ack.Set() } finally { $ack.Dispose() }
    }
    # Grow to fit the whole Play page (down to Last session) when the screen has room.
    try {
        Expand-PlayWindow
        if ($script:uiWin.WindowState -eq 'Normal') { $script:uiFitHeight = $script:uiWin.Height }
    } catch { Write-Verbose $_ }
    Start-SettingsWarmup
    try { Start-RebarProbe } catch { Write-Verbose $_; Set-RebarStatus $null }
    try { Ask-CrashUpload } catch { Write-Verbose $_ }
})
$script:uiApp.Add_DispatcherUnhandledException({
    param($snd, $ev)
    $ev.Handled = $true
    if (Show-LauncherQuotaError $ev.Exception) { return }
    $hint = Get-LauncherParameterError $ev.Exception $null 'window'
    if (!$hint) {
        $ex = $ev.Exception; while ($ex.InnerException -and $ex -is [Management.Automation.MethodInvocationException]) { $ex = $ex.InnerException }
        $pos = ''; try { if ($ex.ErrorRecord) { $pos = "`n`n" + $ex.ErrorRecord.InvocationInfo.PositionMessage } } catch { }
        $hint = "Something went wrong:`n`n" + $ex.Message + $pos
    }
    try { Show-Msg $hint 'OK' 'Error' | Out-Null } catch { }
})

$script:ready = $true
Update-Folder
Update-SlotButtons
try { Update-GameRunning } catch { }
$script:gameTimer.Start()
Clear-Desc
# Play has no lazy settings navigation. Keep startup free of control creation
# until WPF loads the card, including a late adapter change.
$legacySection.Wrap.Add_Loaded({ Initialize-SettingsPage $pPl })
Select-Page 0
Show-Tier
Sync-UiScale
Update-Status $true
$script:uiReadyForMsg = $true
$script:padTimer.Start()
# Old game logs go once the window is up and idle, so the start is not slowed.
[void]$script:uiWin.Dispatcher.BeginInvoke([Action]{
    Start-UiRead 'LogCleanup' ${function:Remove-OldRunLogs} @(30, $Root) {}
}, [Windows.Threading.DispatcherPriority]::ApplicationIdle)
$script:uiWin.Show()
[void]$script:uiApp.Run()
[Environment]::Exit(0)

} catch {
    $hint = Get-LauncherParameterError $_.Exception $_.InvocationInfo 'startup'
    if (!$hint) { $hint = "The launcher hit an error:`n`n$($_.Exception.Message)`n`n$($_.InvocationInfo.PositionMessage)" }
    [void][Windows.Forms.MessageBox]::Show($hint, 'jaxe', 'OK', 'Error')
    [Environment]::Exit(1)
}
