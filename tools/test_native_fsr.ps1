# Exercise the launcher's actual environment assignment without loading any runtime.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Fp8Package)
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw "$errors" }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst]) {
        if ($node.Name -in 'Get-Profile','Get-Series','Get-SeriesProfile','Get-ProfileDisplay','Reset-AutoSettings',
            'Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Get-LinkedFrameGen','Set-UploadPolicy','Get-GameResolution','Get-GameUltrawide',
            'Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey','Set-StreamPolicy',
            'Set-LensEffects','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-ThemeHex','Remove-Star',
            'Get-RadioOverride','Get-UserSwitches','Load-Settings','Save-Settings','Get-RamNotice','Get-Hardware','Get-GpuGeneration',
            'ConvertFrom-GpuProbe','Update-ProfileAdapter','Sync-FromGameNow','Sync-FromRestart','Initialize-ProfileHardware','Resolve-NativeFsrPath','Get-Sha256','Set-OptiScaler','Update-OptiFile','Test-OwnOptiFg','Test-CustomFsrProvider','Test-NoExcuseFiles','Get-Fp8Pin') {
            . ([scriptblock]::Create($node.Extent.Text.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$script:screen')))
        }
        if ($node.Name -eq 'Start-Game') {
            $assignment = $node.Body.Find({ param($x)
                $x -is [Management.Automation.Language.AssignmentStatementAst] -and
                    $x.Left.Extent.Text -eq '$env:JAXE_FSR_PATH'
            }, $false)
        }
    }
    if ($node.Extent.Text -match '^\$(Defaults|NativeFsrHashes|StockFsr412Hash|NoExcuseHash|DittoSrHash|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles) = ') {
        . ([scriptblock]::Create($node.Extent.Text.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$script:screen')))
    }
}
function Set-Title {}
function Assert-Route($expected, $case) {
    . ([scriptblock]::Create($assignment.Extent.Text))
    if ($env:JAXE_FSR_PATH -ne $expected) { throw "$case got $env:JAXE_FSR_PATH" }
}
$original = $env:JAXE_FSR_PATH
$originalLocal = $env:LOCALAPPDATA
$Root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$Bin = "$Root\bin"
$stock = "$Bin\fsr"
$fast = "$Bin\fsr-exact\rx7000"
$script:Ini = "$Root\settings.ini"
$NoGui = $true
$script:screen = @{Width=2560;Height=1440}
function Test-WindowsHdr { $false }
function Test-Rx6000Package { $false }
function Test-OldEngine { $false }
function Get-UltrawideSize {}
function Get-CpuLayout {}
function TL($key,$fallback) { $fallback }
$hw = @{Gen='RDNA3'; VramGB=8; RamGB=32; Threads=16; IsAMD=$true; Gpu='AMD Radeon RX 7600'}

try {
    $env:LOCALAPPDATA = $Root
    [void][IO.Directory]::CreateDirectory($stock)
    $optiSrc = "$PSScriptRoot\..\release\optiscaler"
    $version = [IO.File]::ReadAllText("$optiSrc\version.txt")
    if ($version -notmatch 'OptiScaler.dll SHA256 ([a-f0-9]{64})' -or
        (Get-Sha256 "$optiSrc\OptiScaler.dll") -ne $Matches[1] -or
        'LoadAsiPlugins=false' -notin [IO.File]::ReadAllLines("$optiSrc\OptiScaler.ini")) { throw 'OptiScaler bundle mismatch or ASI enabled by default' }
    if ($StockFsr412Hash -notmatch '^[a-f0-9]{64}$' -or
        !([IO.File]::ReadAllText("$PSScriptRoot\confirm_fp8_exact.py").Contains($StockFsr412Hash))) { throw 'Stock FSR digest mismatch' }
    $int8 = 'FSR 4 INT8 Exact (RX 6000/7000)'
    $Defaults.GameDir = $Root
    $s = Load-Settings
    if ($s.Upscaler -ne 'Profile') { throw 'New installations must use Profile' }
    if ($Fp8Package) {
        # Inspect a staged runtime through the launcher. No DLL loads or writes to the package.
        & {
            $Bin = Join-Path (Resolve-Path -LiteralPath $Fp8Package).Path 'bin'
            $hw = $hw.Clone()
            $hw.Gpu = 'AMD Radeon RX 9070 XT'
            $hw.Gen = Get-GpuGeneration $hw.Gpu
            $s = Load-Settings
            foreach ($pick in 'Profile','FSR 4 FP8 Exact (RX 9000)','FSR') {
                $s.Upscaler = $pick
                $l = Get-Launch $hw $s -ForGame
                if ($pick -like '*FP8*') {
                    Assert-Route "$Bin\fsr-exact\rx9000" 'reviewed FP8 pack'
                    if ($l.Env.JAXE_UPSCALER_VARIANT -ne 'fp8-exact') { throw 'FP8 label missing' }
                } else {
                    Assert-Route "$Bin\fsr" "stock $pick with installed FP8"
                    if ($l.Env.JAXE_UPSCALER_VARIANT) { throw 'Unexpected FP8 label' }
                }
            }
            'Staged RX 9000 stock, FP8 Exact and stock passed'
        }
    }
    [IO.File]::WriteAllText($Ini, "GameDir=$Root")
    $s = Load-Settings
    if ($s.Upscaler -ne 'Profile') { throw 'Missing upscaler must inherit Profile' }
    if ($s.NoExcuseMode -ne 'Quality') { throw 'Missing NoExcuse mode must request Quality' }
    [IO.File]::AppendAllText($Ini, [Environment]::NewLine + 'NoExcuseMode=unknown')
    if ((Load-Settings).NoExcuseMode -ne 'Quality') { throw 'Invalid NoExcuse mode must request Quality' }
    $s.Upscaler = 'FSR'
    $s.FrameGen = 'Off'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'missing files'
    if ($l.Summary -match 'FSR Exact files') { throw 'Stock reported an absent optional pack' }
    $s.Upscaler = $int8
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'missing INT8'
    if ($l.Summary -notmatch 'FSR Exact files') { throw 'Missing INT8 pack was not reported' }
    $s.Upscaler = 'FSR'
    $l = Get-Launch $hw $s -ForGame
    [void][IO.Directory]::CreateDirectory($fast)
    foreach ($part in 'loader','framegeneration','upscaler') {
        $file = "amd_fidelityfx_${part}_dx12.dll"
        [IO.File]::WriteAllText("$stock\$file", $part)
        [IO.File]::WriteAllText("$fast\$file", $part)
    }
    $StockFsr412Hash = Get-Sha256 "$stock\$file"
    $dll = "$fast\$file"
    [IO.File]::WriteAllText($dll, 'exact')
    $NativeFsrHashes['rx7000'] = Get-Sha256 $dll
    Assert-Route $stock 'plain FSR with matching RX 7000 runtime'
    $s.Upscaler = 'Profile'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'Profile with matching RX 7000 runtime'
    foreach ($old in 'Auto','Off','On','unknown') {
        [IO.File]::WriteAllLines($Ini, [string[]]@("GameDir=$Root",'Upscaler=FSR',"NativeFsrExact=$old"))
        $s = Load-Settings
        $l = Get-Launch $hw $s -ForGame
        if ($old -eq 'On') {
            if ($s.Upscaler -ne $int8) { throw 'Explicit On lost' }
            Assert-Route $fast 'legacy On migrated'
        } else {
            Assert-Route $stock "legacy $old stays stock"
        }
    }
    foreach ($pick in 'XeSS','NoExcuse-SR','FSR 4 FP8 Exact (RX 9000)') {
        [IO.File]::WriteAllLines($Ini, [string[]]@("GameDir=$Root","Upscaler=$pick",'NativeFsrExact=On'))
        if ((Load-Settings).Upscaler -ne $pick) { throw "Legacy On replaced $pick" }
    }
    [IO.File]::WriteAllLines($Ini, [string[]]@("GameDir=$Root",'Upscaler=FSR','FsrVersion=3.1 (FSR 3)','NativeFsrExact=On'))
    $s = Load-Settings
    if ($s.Upscaler -ne 'FSR') { throw 'Legacy On replaced FSR 3' }
    $s.Upscaler = $int8
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    if ($l.Game.fsr_version -ne '4.1' -or $l.Opti) { throw 'INT8 did not request native FSR 4' }
    Assert-Route $fast 'selected INT8 Exact'
    if ($l.Env.JAXE_UPSCALER_VARIANT -ne 'exact' -or $l.Env.JAXE_UPSCALER_MODULE -ne $dll) { throw 'Exact overlay identity missing' }
    $s.Upscaler = 'FSR'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'saved opt-out survives restart'
    if ($l.Env.JAXE_UPSCALER_VARIANT -or $l.Game.fsr_version -ne '3.1') { throw 'Saved version or provider not restored' }
    $s.Upscaler = $int8
    $s.FsrVersion = 'Auto'
    $l = Get-Launch $hw $s -ForGame
    [IO.File]::WriteAllText($dll, 'unknown')
    Assert-Route $stock 'unknown DLL'
    [IO.File]::WriteAllText($dll, 'exact')
    foreach ($key in 'JAXE_FSR_PATH','JAXE_NATIVE_NR','JAXE_FSR_VERSION') {
        $l.Env[$key] = '3.1'
        Assert-Route $stock "INT8 skipped for $key"
        $l.Env.Remove($key)
    }
    $s.Multiplayer = 'On'
    Assert-Route $stock 'INT8 offline only'
    $s.Multiplayer = 'Off'
    Assert-Route $fast 'restored INT8'
    $hw.IsAMD = $false
    Assert-Route $stock 'invalid vendor'
    $hw.IsAMD = $true
    foreach ($mode in 'Off (Stock)','Exact','Lossy') {
        $s.AmdNrEnabled = 'On'
        $s.AmdNrFsr4Fast = $mode
        $l = Get-Launch $hw $s -ForGame
        if ($l.AmdNr.Fsr4Fast -ne $mode) { throw "Lost AMD-NR $mode" }
        Assert-Route $stock "AMD-NR $mode"
    }
    $l.AmdNr = $null
    Assert-Route $stock 'AMD-NR setup cancelled'
    $s.AmdNrEnabled = 'Off'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $fast 'AMD-NR removed'
    $l.Opti = @{Mode='xefg'}
    Assert-Route $stock 'OptiScaler'
    $l.Opti = $null
    $script:OwnOpti = $true
    Assert-Route $stock 'external OptiScaler'
    $script:OwnOpti = $false
    [IO.File]::WriteAllText("$Bin\OptiScaler.ini", 'manual')
    Assert-Route $stock 'manual OptiScaler without a launcher selection'
    [IO.File]::Delete("$Bin\OptiScaler.ini")
    $l.Env.JAXE_RECOVERY_SESSION = '1'
    Assert-Route $stock 'recovery'
    $l.Env.Remove('JAXE_RECOVERY_SESSION')
    $hw.Gen = 'RDNA4'
    $hw.Gpu = 'AMD Radeon RX 9070 XT'
    Assert-Route $stock 'INT8 cannot activate on RX 9000'
    $s.Upscaler = 'FSR 4 FP8 Exact (RX 9000)'
    $s.FsrVersion = '3.1 (FSR 3)'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    if ($l.Opti -or $l.Game.fsr_version -ne '4.1') { throw 'FP8 must request native FSR 4' }
    Assert-Route $stock 'missing FP8'
    $r4 = "$Bin\fsr-exact\rx9000"
    [void][IO.Directory]::CreateDirectory($r4)
    Copy-Item "$stock\*" -Destination $r4
    $r4Dll = "$r4\amd_fidelityfx_upscaler_dx12.dll"
    [IO.File]::WriteAllText($r4Dll, 'fp8')
    Assert-Route $stock 'unapproved FP8'
    [IO.File]::WriteAllText("$Root\fp8-exact.sha256", $StockFsr412Hash)
    Assert-Route $stock 'stock cannot be pinned as FP8'
    [IO.File]::WriteAllText("$Root\fp8-exact.sha256", (Get-Sha256 $r4Dll))
    Assert-Route $r4 'approved FP8'
    if ($l.Env.JAXE_UPSCALER_VARIANT -ne 'fp8-exact' -or $l.Env.JAXE_UPSCALER_MODULE -ne $r4Dll) { throw 'FP8 overlay missing' }
    $l = Get-Launch $hw $s -ForGame
    $l.Env.JAXE_RECOVERY_SESSION = '1'
    Assert-Route $stock 'recovery must skip FP8'
    $l.Env.Remove('JAXE_RECOVERY_SESSION')
    $hw.IsAMD = $false
    Assert-Route $stock 'non-AMD FP8'
    $hw.IsAMD = $true
    $s.Multiplayer = 'On'
    Assert-Route $stock 'FP8 offline only'
    $s.Multiplayer = 'Off'
    $hw.Gen = 'RDNA3'
    $hw.Gpu = 'AMD Radeon RX 7600'
    Assert-Route $stock 'FP8 cannot activate another Exact pack'
    $hw.Gen = 'RDNA4'
    $hw.Gpu = 'AMD Radeon RX 9070 XT'
    [IO.File]::AppendAllText($r4Dll, 'change')
    Assert-Route $stock 'changed FP8'
    $s.Upscaler = 'FSR'
    $s.FsrVersion = '4.1 (FSR 4)'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'ordinary RX 9000 Auto'
    'FP8 routing and guards passed'
    $hw.Gen = 'RDNA3'
    $hw.Gpu = 'AMD Radeon 780M'
    Assert-Route $stock 'integrated GPU'
    $hw.Gpu = 'AMD Radeon RX 7600'
    $s.FsrVersion = '3.1 (FSR 3)'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'FSR 3'
    $s.Upscaler = 'FSR 4.1.2 Lite (Experimental)'
    $s.UpscaleQuality = 'Balanced'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    if ($l.Opti.Mode -ne 'lite' -or $l.Env.JAXE_UPSCALER -ne 'fsr' -or $l.Game.fsr_version -ne '4.1') { throw 'Lite must request FSR 4 through OptiScaler' }
    if ($l.Game.frame_gen -ne 'off' -or $l.Game.upscaler_mode -ne (Get-GameQuality 'Balanced')) { throw 'Lite changed FG or quality' }
    Assert-Route $stock 'Lite bypasses Exact'
    if (Set-OptiScaler $l.Opti) { throw 'Missing runtime accepted' }
    [void][IO.Directory]::CreateDirectory("$Root\optiscaler")
    [IO.File]::WriteAllText("$Root\optiscaler\OptiScaler.dll", 'inert')
    [IO.File]::WriteAllText("$Root\optiscaler\OptiScaler.ini", '[FSR]')
    if ((Set-OptiScaler $l.Opti) -or (Test-Path "$Bin\winmm.dll")) { throw 'Legacy template installed a proxy' }
    [IO.File]::WriteAllText("$Bin\winmm.dll", 'manual')
    Copy-Item -LiteralPath "$PSScriptRoot\..\release\optiscaler\OptiScaler.ini" -Destination "$Root\optiscaler"
    if ((Set-OptiScaler $l.Opti) -or [IO.File]::ReadAllText("$Bin\winmm.dll") -ne 'manual') { throw 'Manual proxy replaced' }
    Remove-Item -LiteralPath "$Bin\winmm.dll"
    if (!(Set-OptiScaler $l.Opti)) { throw 'Lite setup failed' }
    $lines = Get-Content "$Bin\OptiScaler.ini"
    foreach ($line in 'Fsr4GpuSupport=4','Fsr4Model=3','Dx12Upscaler=ffx','UpscalerIndex=0','UseFfxInputs=true','EnableFfxInputs=true','FGInput=nofg','LoadAsiPlugins=false') {
        if ($lines -notcontains $line) { throw "Missing $line" }
    }
    $s.FrameGen = 'FSR 2x'
    $l = Get-Launch $hw $s -ForGame
    if ($l.Game.frame_gen -ne 'fsr 3.1 2x' -or $l.Opti.Mode -ne 'lite') { throw 'Native FG lost' }
    $s.FrameGen = 'XeSS 3x (OptiScaler)'
    $l = Get-Launch $hw $s -ForGame
    if ($l.Opti.Mode -ne 'xefg' -or $l.Opti.Fsr31 -or $l.Summary -notmatch 'Lite skipped') { throw 'OptiScaler FG conflict' }
    $s.FrameGen = 'Off'
    $s.AmdNrEnabled = 'On'
    $l = Get-Launch $hw $s -ForGame
    if (!$l.AmdNr -or $l.Opti) { throw 'Lite displaced AMD-NR' }
    $s.AmdNrEnabled = 'Off'
    $s.AmdNrQuickNr = 'Native Mochi'
    $l = Get-Launch $hw $s -ForGame
    if (!$l.Env.JAXE_NATIVE_NR -or $l.Opti) { throw 'Lite displaced Native Mochi' }
    $s.AmdNrQuickNr = 'Off'
    $s.Upscaler = 'FSR'
    $l = Get-Launch $hw $s -ForGame
    [void](Set-OptiScaler $l.Opti)
    if ($l.Opti -or $l.Game.fsr_version -ne '3.1' -or (Test-Path "$Bin\OptiScaler.ini") -or (Test-Path "$Bin\winmm.dll")) { throw 'Switch back to FSR 3 failed' }
    $DataRoot = $Root
    $TitleId = 'fixture'
    [void][IO.Directory]::CreateDirectory("$Root\$TitleId")
    foreach ($version in '4.1','default','3.1','off') {
        $s.Upscaler = 'FSR 4.1.2 Lite (Experimental)'
        $s.FsrVersion = '3.1 (FSR 3)'
        [IO.File]::WriteAllLines("$Root\$TitleId\launcher-wrote.ini", [string[]]@('fsr_version=4.1',"pick_Upscaler=$($s.Upscaler)","pick_FsrVersion=$($s.FsrVersion)"))
        [IO.File]::WriteAllText("$Root\$TitleId\settings.ini", "fsr_version=$version")
        [void](Sync-FromGameNow)
        $next = Get-Launch $hw $s -ForGame
        if (($version -eq '4.1') -ne ($next.Opti.Mode -eq 'lite')) { throw "F10 $version did not sync Lite" }
        if ($version -eq 'default' -and $s.FsrVersion -ne 'Auto') { throw 'F10 default lost' }
        if ($version -ne 'default' -and $next.Game.fsr_version -ne $version) { throw "F10 $version lost" }
    }
    $s.Upscaler = 'FSR'
    'FSR Lite selection, configuration, F10 and switch back passed'
    $s.Upscaler = 'DittoSR (Experimental)'
    $s.FsrVersion = '4.1 (FSR 4)'
    $s.UpscaleQuality = 'Quality'
    Save-Settings $s
    $s = Load-Settings
    $l = Get-Launch $hw $s -ForGame
    if ($l.Opti.Mode -ne 'dittosr' -or $l.Env.JAXE_UPSCALER -ne 'fsr' -or $l.Game.fsr_version -ne '3.1' -or
        $l.Game.frame_gen -ne 'off' -or $l.Game.upscaler_mode -ne 'quality') { throw 'DittoSR needs FSR inputs and the selected quality' }
    Assert-Route $stock 'DittoSR bypasses Exact'
    $folder = "$Bin\OptiScaler\custom\DittoSR\ffx"
    $provider = "$folder\amd_fidelityfx_dx12.dll"
    if (Set-OptiScaler $l.Opti) { throw 'Missing DittoSR accepted' }
    [void][IO.Directory]::CreateDirectory($folder)
    [IO.File]::WriteAllText($provider, 'inert provider')
    if ($DittoSrHash -notmatch '^[a-f0-9]{64}$' -or (Set-OptiScaler $l.Opti) -or (Test-Path "$Bin\winmm.dll")) { throw 'DittoSR hash check failed' }
    $DittoSrHash = Get-Sha256 $provider
    [IO.File]::WriteAllText("$Root\optiscaler\OptiScaler.ini", "[Upscalers]`nDx12Upscaler=auto")
    if (Set-OptiScaler $l.Opti) { throw 'Accepted incomplete OptiScaler inputs' }
    Copy-Item -LiteralPath "$PSScriptRoot\..\release\optiscaler\OptiScaler.ini" -Destination "$Root\optiscaler" -Force
    $sibling = "$folder\amd_fidelityfx_upscaler_dx12.dll"
    [IO.File]::WriteAllText($sibling, 'would take priority')
    if (Set-OptiScaler $l.Opti) { throw 'Accepted an ambiguous provider' }
    [IO.File]::Delete($sibling)
    [IO.File]::WriteAllText("$Bin\OptiScaler.ini", 'manual')
    if ((Set-OptiScaler $l.Opti) -or [IO.File]::ReadAllText("$Bin\OptiScaler.ini") -ne 'manual') { throw 'Manual OptiScaler replaced' }
    [IO.File]::Delete("$Bin\OptiScaler.ini")
    [IO.File]::WriteAllText("$Bin\winmm.dll", 'manual')
    if ((Set-OptiScaler $l.Opti) -or [IO.File]::ReadAllText("$Bin\winmm.dll") -ne 'manual') { throw 'DittoSR replaced a manual proxy' }
    [IO.File]::Delete("$Bin\winmm.dll")
    $script:OwnOpti = $false
    if (!(Set-OptiScaler $l.Opti)) { throw 'DittoSR setup failed' }
    $lines = Get-Content "$Bin\OptiScaler.ini"
    foreach ($line in 'Dx12Upscaler=DittoSR','OptiDllPath=OptiScaler','UseFfxInputs=true','EnableFfxInputs=true','FGInput=nofg','FGOutput=nofg','LoadAsiPlugins=false','Fsr4Model=auto') {
        if ($lines -cnotcontains $line) { throw "Missing $line for DittoSR" }
    }
    $generated = [IO.File]::ReadAllBytes("$Bin\OptiScaler.ini")
    [IO.File]::WriteAllText("$Bin\OptiScaler.ini", 'edited')
    if ((Set-OptiScaler $l.Opti) -or [IO.File]::ReadAllText("$Bin\OptiScaler.ini") -ne 'edited') { throw 'DittoSR replaced an edited configuration' }
    [IO.File]::WriteAllBytes("$Bin\OptiScaler.ini", $generated)
    $script:OwnOpti = $false
    if (!(Set-OptiScaler $l.Opti)) { throw 'DittoSR repeat launch failed' }
    [IO.File]::WriteAllText($provider, 'changed')
    if ((Set-OptiScaler $l.Opti) -or (Test-Path "$Bin\OptiScaler.ini") -or (Test-Path "$Bin\winmm.dll")) { throw 'Stale provider survived fallback' }
    $s.FrameGen = 'FSR 2x'
    $l = Get-Launch $hw $s -ForGame
    if ($l.Game.frame_gen -ne 'fsr 3.1 2x' -or $l.Opti.Mode -ne 'dittosr') { throw 'DittoSR displaced native FG' }
    $s.FrameGen = 'XeSS 3x (OptiScaler)'
    if ((Get-Launch $hw $s).Opti.Mode -ne 'xefg') { throw 'DittoSR displaced OptiScaler FG' }
    $s.FrameGen = 'Off'
    foreach ($key in 'Multiplayer','AmdNrEnabled','AmdNrQuickNr','_Bench') {
        $s[$key] = if ($key -eq 'AmdNrQuickNr') { 'Native Mochi' } elseif ($key -eq '_Bench') { '1' } else { 'On' }
        $l = Get-Launch $hw $s
        if ($l.Opti -or $l.Summary -notmatch 'DittoSR skipped') { throw "DittoSR conflict with $key" }
        if ($key -eq '_Bench') { $s.Remove($key) } else { $s[$key] = 'Off' }
    }
    foreach ($version in '3.1','default','4.1','off') {
        $s.Upscaler = 'DittoSR (Experimental)'
        $s.FsrVersion = '4.1 (FSR 4)'
        [IO.File]::WriteAllLines("$Root\$TitleId\launcher-wrote.ini", [string[]]@('fsr_version=3.1',"pick_Upscaler=$($s.Upscaler)","pick_FsrVersion=$($s.FsrVersion)"))
        [IO.File]::WriteAllText("$Root\$TitleId\settings.ini", "fsr_version=$version")
        [void](Sync-FromGameNow)
        if (($version -eq '3.1') -ne ((Get-Launch $hw $s).Opti.Mode -eq 'dittosr')) { throw "F10 $version did not sync DittoSR" }
    }
    'DittoSR routing, provider checks, fallback, conflicts and F10 passed'
    $s.Upscaler = 'NoExcuse-SR'
    $s.FsrVersion = '3.1 (FSR 3)'
    $hw.Gpu = 'AMD Radeon RX 7600'
    $s.FrameGen = 'Off'
    $s.NoExcuseMode = 'Quality'
    $extra = $s.Extra
    $s.Extra = 'JAXE_FSR_VERSION=3.1'
    if ((Get-Launch $hw $s).Opti) { throw 'NoExcuse-SR ignored the forced FSR 3 version' }
    $s.Extra = $extra
    $l = Get-Launch $hw $s -ForGame
    if ($l.Opti.Mode -ne 'noexcuse' -or $l.Game.fsr_version -ne '4.1') { throw 'NoExcuse-SR needs FSR 4' }
    if (Set-OptiScaler $l.Opti) { throw 'Missing NoExcuse-SR accepted' }
    $nx = "$Bin\OptiScaler\custom\NoExcuse-SR\ffx"
    [void][IO.Directory]::CreateDirectory($nx)
    $nxDll = "$nx\amd_fidelityfx_upscaler_dx12.dll"
    [IO.File]::WriteAllText($nxDll, 'inert provider')
    Copy-Item "$stock\amd_fidelityfx_upscaler_dx12.dll" -Destination "$nx\amd_fidelityfx_upscaler_dx12_orig.dll"
    $cache = "$nx\fsr412_rdna3_opt.bin"
    if (Set-OptiScaler $l.Opti) { throw 'NoExcuse-SR accepted unverified files' }
    $NoExcuseHash = Get-Sha256 $nxDll
    if (Set-OptiScaler $l.Opti) { throw 'NoExcuse-SR accepted missing shaders' }
    $data = [byte[]]::new(283)
    [Buffer]::BlockCopy([int[]]@(0x33523446,2,3,0),0,$data,0,16)
    foreach ($i in 0..2) {
        [Buffer]::BlockCopy([int[]]@(1,(280+$i),@(0,8,128)[$i]),0,$data,(28+88*$i),12)
    }
    [IO.File]::WriteAllBytes($cache,$data)
    $index = 0
    foreach ($mode in 'Quality','Balanced','Performance') {
        $s.NoExcuseMode = $mode
        Save-Settings $s
        $s = Load-Settings
        $l = Get-Launch $hw $s -ForGame
        if ($l.Game.frame_gen -ne 'off' -or !(Set-OptiScaler $l.Opti)) { throw "NoExcuse-SR setup failed for $mode" }
        $lines = Get-Content "$Bin\OptiScaler.ini"
        foreach ($line in 'Dx12Upscaler=NoExcuse-SR','OptiDllPath=OptiScaler','[Plugin.NoExcuse-SR]',"SrMode=$index",'LoadAsiPlugins=false','UseFfxInputs=true') {
            if ($lines -cnotcontains $line) { throw "NoExcuse-SR missing $line" }
        }
        Assert-Route $stock 'NoExcuse-SR must bypass native Exact'
        $index++
    }
    $shared = "$Root\FSR412_RDNA3_Opt"
    [void][IO.Directory]::CreateDirectory($shared)
    Move-Item -LiteralPath "$nx\amd_fidelityfx_upscaler_dx12_orig.dll" -Destination "$shared\fsr412_core.dll"
    Move-Item -LiteralPath $cache -Destination $shared
    if (!(Set-OptiScaler $l.Opti)) { throw 'Shared core and cache did not work' }
    $data[212] = 0
    [IO.File]::WriteAllBytes($cache,$data)
    if (Set-OptiScaler $l.Opti) { throw 'Missing local Performance variant ignored' }
    $data[212] = 128
    $data[32] = 0
    [IO.File]::WriteAllBytes($cache,$data)
    if (Set-OptiScaler $l.Opti) { throw 'Invalid cache offset accepted' }
    Remove-Item -LiteralPath $cache
    if (!(Set-OptiScaler $l.Opti)) { throw 'Shared cache lost' }
    [IO.File]::AppendAllText($nxDll,'changed')
    if ((Set-OptiScaler $l.Opti) -or (Test-Path "$Bin\winmm.dll")) { throw 'Changed NoExcuse-SR survived' }
    $hw.Gen = 'RDNA4'
    $hw.Gpu = 'AMD Radeon RX 9070 XT'
    if ((Get-Launch $hw $s).Opti) { throw 'NoExcuse-SR selected on RX 9000' }
    $hw.Gen = 'RDNA2'
    $hw.Gpu = 'AMD Radeon RX 6750 XT'
    if ((Get-Launch $hw $s).Opti.Mode -ne 'noexcuse') { throw 'NoExcuse-SR missing on RX 6750 XT' }
    $s.Multiplayer = 'On'
    if ((Get-Launch $hw $s).Opti) { throw 'NoExcuse-SR selected for multiplayer' }
    $s.Multiplayer = 'Off'
    $hw.Gen = 'RDNA3'
    $hw.Gpu = 'AMD Radeon RX 7600'
    'NoExcuse-SR provider, modes and fallback passed'
    foreach ($choice in $int8,'NoExcuse-SR','FSR 4 FP8 Exact (RX 9000)') {
        foreach ($version in '4.1','default','3.1','off') {
            $s.Upscaler = $choice
            $s.FsrVersion = '3.1 (FSR 3)'
            [IO.File]::WriteAllLines("$Root\$TitleId\launcher-wrote.ini", [string[]]@('fsr_version=4.1',"pick_Upscaler=$choice","pick_FsrVersion=$($s.FsrVersion)"))
            [IO.File]::WriteAllText("$Root\$TitleId\settings.ini", "fsr_version=$version")
            [void](Sync-FromGameNow)
            $expected = switch ($version) { '4.1' { $choice } 'off' { 'Game' } default { 'FSR' } }
            if ($s.Upscaler -ne $expected -or ($version -eq 'default' -and $s.FsrVersion -ne 'Auto')) { throw "F10 $version did not sync $choice" }
        }
        $s.Upscaler = $choice
        Reset-AutoSettings $s
        if ($s.Upscaler -ne $Defaults.Upscaler -or (Get-Launch $hw $s).Opti.Mode -eq 'noexcuse') { throw "Auto left $choice enabled" }
    }
    'Radeon upscaler F10 and Auto reset passed'
    $s.Upscaler = 'FSR'
    $s.FsrVersion = '4.1 (FSR 4)'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'explicit FSR 4.1'
    $s.Upscaler = $int8
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $fast 'explicit INT8'
    $l.Env.JAXE_UPSCALER = 'xess'
    Assert-Route $stock 'XeSS'
    $l.Env.JAXE_UPSCALER = 'fsr'
    [IO.File]::WriteAllText("$fast\amd_fidelityfx_loader_dx12.dll", 'stale')
    Assert-Route $stock 'stale loader'
    $hw = @{Gen='RDNA2'; IsAMD=$true; Gpu='AMD Radeon RX 6800 XT'}
    $other = "$Bin\fsr-exact\rx6000"
    [void][IO.Directory]::CreateDirectory($other)
    Copy-Item "$stock\*" -Destination $other
    Copy-Item -LiteralPath $dll -Destination $other
    Assert-Route $stock 'wrong family hash'
    $NativeFsrHashes['rx6000'] = Get-Sha256 $dll
    Assert-Route $other 'RX 6000'
    $s.Upscaler = 'Profile'
    $l = Get-Launch $hw $s -ForGame
    Assert-Route $stock 'RX 6000 Profile with installed pack'
    $s.Upscaler = $int8
    $l = Get-Launch $hw $s -ForGame
    [IO.File]::WriteAllText("$other\extra.dll", 'extra')
    Assert-Route $stock 'unexpected sibling'
    'Native FSR Exact routing passed'
} finally {
    $env:JAXE_FSR_PATH = $original
    $env:LOCALAPPDATA = $originalLocal
    [IO.Directory]::Delete($Root, $true)
}
