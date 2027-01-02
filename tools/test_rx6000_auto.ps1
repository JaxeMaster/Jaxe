param([string]$Launcher="$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Windows.Forms
$errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path,[ref]$null,[ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($helper in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Test-WantOldEngine','Set-RadeonLighting','Test-RadeonLightingFiles','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Test-Rx6000Package','Test-OldEngine','Select-PlayEngine','Set-StreamPolicy','Test-MeshGuardGpu',
        'Get-LinkedFrameGen','Set-UploadPolicy','Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-Profile','Get-ProfileDisplay','Get-Series','Get-SeriesProfile',
        'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
        'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex','Set-GameSettings','Reset-GameSettings','Use-Engine',
        'Load-Settings','Save-Settings','Get-RadioOverride','Get-UserSwitches','Update-ProfileAdapter','Get-GpuGeneration'
},$true)) { . ([scriptblock]::Create($helper.Extent.Text)) }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles)$') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
function Test-WindowsHdr { $false }
$Bin=Join-Path $env:TEMP ([guid]::NewGuid().ToString())
New-Item -ItemType Directory $Bin | Out-Null
$ExeMain=Join-Path $Bin 'jaxe.exe'
$ExeRx6000=Join-Path $Bin 'jaxe-rx6000.exe'
$Rx6000Stamp=Join-Path $Bin 'jaxe-rx6000.ver'
$Rx6000Ver='3'
$shaders = Join-Path $Bin 'shader-replace-rx6000'
$shader = Join-Path $shaders 'fixture.compute.dxil'
$hw=@{Gen='RDNA2';VramGB=12;IsAMD=$true}
$auto=@{Engine='Auto';StreamBudget='Auto'}
try {
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'No engine fallback'}
    New-Item -ItemType File -Path $ExeRx6000 | Out-Null
    [void][IO.Directory]::CreateDirectory($shaders)
    [IO.File]::WriteAllText($shader,'fixture')
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Missing stamp'}
    foreach ($engine in 'Auto','RX 6000 build') {
        $radv = @{Engine=$engine;GraphicsDriver='RADV (Experimental)'}
        Use-Engine $hw $radv
        if ($Exe -ne $ExeMain -or (Test-Rx6000Package $hw $radv)) {throw "RADV used legacy files for $engine"}
        $radv.GraphicsDriver = 'DX12 (Default)'
        if ($radv.Engine -ne $engine -or (Select-PlayEngine $hw $radv) -ne $ExeRx6000) {throw 'Lost DX12 preference'}
    }
    Set-Content $Rx6000Stamp '1'
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Stale stamp'}
    Set-Content $Rx6000Stamp $Rx6000Ver
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'Auto engine'}
    if ((Select-PlayEngine $hw @{Engine='RX 6000 build'}) -ne $ExeRx6000) {throw 'Explicit rollback'}
    if ((Select-PlayEngine $hw @{Engine='Newest'}) -ne $ExeMain) {throw 'Explicit newest'}
    if ((Select-PlayEngine $hw @{Engine='Auto';_Bench=1}) -ne $ExeMain) {throw 'Benchmark'}
    if ((Select-PlayEngine @{Gen='RDNA3'} $auto) -ne $ExeMain) {throw 'Wrong generation'}
    $map=@{JAXE_RX6000_AUTO='0'}
    Set-StreamPolicy $hw $auto 'Series X' $map
    if ($map.JAXE_MEMORY_AUTO -ne 1) {throw 'Shading opt-out disabled memory management'}
    $Root = $Bin
    $Defaults.Resolution = '1440p'
    $Defaults.FrameRate = '60'
    $Defaults.UpscaleQuality = 'Quality'
    $Defaults.Console = 'Profile'
    $Defaults.CrashData = 'On'
    $Defaults.Engine = 'Auto'
    $Defaults.StreamBudget = 'Auto'
    $hw.Threads = 24
    $hw.RamGB = 32
    & {
        $Rx6000Urls = @('fixture')
        $calls = @{ Fetch=0; Warn=0 }
        function Invoke-Background($task, $params) {
            $calls.Fetch++
            $out = Join-Path $params[2] 'x'
            [void][IO.Directory]::CreateDirectory($out)
            [IO.File]::WriteAllText("$out\jaxe-rx6000.exe",'download')
            if ($complete) {
                [void][IO.Directory]::CreateDirectory("$out\shader-replace-rx6000")
                [IO.File]::WriteAllText("$out\shader-replace-rx6000\fixture.compute.dxil",'shader')
            }
            $out
        }
        function Show-Msg($message) {
            if ($message -notmatch 'RX 6000') { throw 'Unexpected warning' }
            $calls.Warn++
        }
        $complete = $false
        Remove-Item -LiteralPath $shader
        if (Test-Rx6000Package $hw $Defaults) { throw 'Empty shader directory accepted' }
        Remove-Item -LiteralPath $shaders
        Use-Engine $hw @{Engine='RX 6000 build';GraphicsDriver='RADV (Experimental)'}
        Use-Engine $hw @{Engine='Newest'}
        Use-Engine $hw @{Engine='Auto';_Bench=1}
        if ($calls.Fetch -or $calls.Warn) { throw 'Tried to repair an unused package' }
        foreach ($mode in 'Auto','RX 6000 build') {
            $s = [ordered]@{}
            foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
            $s.Engine = $mode
            Use-Engine $hw $s
            if ($Exe -ne $ExeMain -or (Get-Launch $hw $s -ForGame).Env.JAXE_SHADER_REPLACE) {
                throw "Missing shaders selected for $mode"
            }
        }
        if ($calls.Fetch -ne 2 -or $calls.Warn -ne 2 -or (Get-Item $ExeRx6000).Length) { throw 'Installed incomplete download or skipped retry' }
        $complete = $true
        Use-Engine $hw $Defaults
        Use-Engine $hw $Defaults
        if ($calls.Fetch -ne 3 -or $calls.Warn -ne 2 -or $Exe -ne $ExeMain -or
            (Get-Launch $hw $Defaults -ForGame).Env.JAXE_SHADER_REPLACE -ne $shaders -or
            (Get-Launch $hw $Defaults).Env.JAXE_SHADER_REPLACE -ne $shaders) { throw 'Repair failed or repeated' }
        $s.Engine = 'Newest'
        if ((Get-Launch $hw $s -ForGame).Env.JAXE_SHADER_REPLACE) { throw 'Newest used the optional shaders' }
        $complete = $false
        Set-Content $Rx6000Stamp '2'
        Use-Engine $hw $Defaults
        if ($Exe -ne $ExeRx6000 -or $calls.Warn -ne 2 -or !(Test-Path $shader) -or
            (Get-Content $Rx6000Stamp) -ne '2') { throw 'Broken refresh replaced a usable rollback package' }
        Set-Content $Rx6000Stamp $Rx6000Ver
    }
    & {
        $TitleId = 'f10-fixture'
        $DataRoot = $Bin
        $dir = Join-Path $Bin $TitleId
        $file = Join-Path $dir 'settings.ini'
        $stamp = Join-Path $dir 'launcher-wrote.ini'
        $script:Ini = Join-Path $Bin 'jaxe.ini'
        function Set-Title { $true }
        function Get-Process {}
        function Show-Msg {}
        $hw = $hw.Clone()
        $hw.Gpu = 'AMD Radeon RX 6700 XT'
        $s = [ordered]@{}
        foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
        $s.GameDir = $Bin
        $s.Profile = 'RX 6000'
        $s.Console = 'Series X'
        function Test-F10Launch($distance, $shadow, [switch]$TuneStep) {
            $s = Load-Settings
            $launch = Get-Launch $hw $s -ForGame
            Set-GameSettings $launch.Game -TuneStep:$TuneStep
            $lines = [IO.File]::ReadAllLines($file)
            if ($lines -notcontains "tex_lod_scale_global = $distance" -or $lines -notcontains "local_shadow_quality = $shadow") {
                throw "F10 on $($s.Console) expected $distance/$shadow, got $($launch.Game.tex_lod_scale_global)/$($launch.Game.local_shadow_quality)"
            }
        }
        function Set-F10Fixture($distance, $shadow) {
            $text = [IO.File]::ReadAllText($file) -replace 'tex_lod_scale_global = [^\r\n]+',"tex_lod_scale_global = $distance" -replace 'local_shadow_quality = [^\r\n]+',"local_shadow_quality = $shadow"
            [IO.File]::WriteAllText($file,$text)
        }
        try {
            # Pasting a copy of Extra must preserve the overrides through Play.
            $s.Extra = 'JAXE_NATIVE_COMMANDS=0'
            Save-Settings $s
            $next = (Get-Launch $hw (Load-Settings) -ForGame).Env
            if ($next.JAXE_NATIVE_COMMANDS -cne '0' -or $next.Contains('JAXE_NATIVE_RENDER')) { throw 'Command opt-out changed recorder mode' }
            $s.Extra = 'JAXE_NATIVE_RENDER=full'
            Save-Settings $s
            $next = (Get-Launch $hw (Load-Settings) -ForGame).Env
            if ($next.JAXE_NATIVE_RENDER -cne 'full') { throw 'Lost native command selection' }
            $s.Extra = 'JAXE_LEGACY_AVX=0;JAXE_LEGACY_BMI=0;JAXE_NATIVE_RENDER=0'
            Save-Settings $s
            $restored = Load-Settings
            $next = (Get-Launch $hw $restored -ForGame).Env
            if ($restored.Extra -cne $s.Extra -or $next.JAXE_NATIVE_RENDER -cne '0' -or
                $next.JAXE_LEGACY_AVX -cne '0' -or $next.JAXE_LEGACY_BMI -cne '0') { throw 'Lost Extra switches' }
            $s.Extra = ''
            Save-Settings $s
            $next = (Get-Launch $hw (Load-Settings) -ForGame).Env
            foreach ($key in 'JAXE_LEGACY_AVX','JAXE_LEGACY_BMI','JAXE_NATIVE_RENDER','JAXE_NATIVE_COMMANDS') {
                if ($next.Contains($key)) { throw "Stale override $key" }
            }
            Test-F10Launch '1.5' 'medium'
            # Upgrade a stamp from before the launcher recorded the preset.
            [IO.File]::WriteAllLines($stamp,[string[]]((Get-Content $stamp) -notmatch '^pick_(Console|Profile)='))
            Set-F10Fixture '1' 'high'
            Test-F10Launch '1' 'high'
            Test-F10Launch '1' 'high'
            Set-F10Fixture '2' 'low'
            $preview = Get-Launch $hw $s -ForGame
            $before = [IO.File]::ReadAllText($stamp)
            Set-GameSettings $preview.Game -PreviewOnly
            if ($preview.Game.tex_lod_scale_global -ne '2' -or $preview.Game.local_shadow_quality -ne 'low' -or
                [IO.File]::ReadAllText($stamp) -ne $before) { throw 'F10 preview disagreed with Play or wrote its stamp' }
            Test-F10Launch '2' 'low'
            Set-F10Fixture 'default' 'default'
            Test-F10Launch 'default' 'default'
            Test-F10Launch 'default' 'default'
            Set-F10Fixture '0.75' 'ultra'
            Test-F10Launch '0.75' 'ultra'
            $s.Console = 'Series S'
            Save-Settings $s
            Test-F10Launch '1.5' 'medium'
            Set-F10Fixture '1' 'low'
            Test-F10Launch '1' 'low'
            $s.Profile = 'Auto'
            Save-Settings $s
            Test-F10Launch '1.5' 'medium'
            Set-F10Fixture 'invalid' 'bogus'
            Test-F10Launch '1.5' 'medium'
            # A saved Other migrating to Auto must keep pending in-game choices.
            [IO.File]::WriteAllLines($stamp,[string[]]((Get-Content $stamp) -replace '^pick_Profile=Auto$','pick_Profile=Other'))
            Set-F10Fixture '0.5' 'ultra'
            Test-F10Launch '0.5' 'ultra'
            Test-F10Launch '1.5' 'medium' -TuneStep
            Set-F10Fixture '0.25' 'high'
            Test-F10Launch '0.25' 'high'
            Reset-GameSettings
            if (!(Test-Path -LiteralPath "$file.old")) { throw 'Missing reset backup' }
            Test-F10Launch '1.5' 'medium'
            $s.Console = 'PS5 Pro'
            Save-Settings $s
            Test-F10Launch 'default' 'default'
            Set-F10Fixture '4' 'low'
            Test-F10Launch '4' 'low'
            Test-F10Launch '4' 'low'
        } finally {
            foreach ($path in $file,"$file.old",$stamp,$Ini,$dir) {
                if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
            }
        }
    }
    # Exercise the actual Play settings file across profile, explicit choices and rollback.
    & {
        $TitleId = 'vram-fixture'
        $dir = Join-Path $Bin $TitleId
        $gameIni = Join-Path $dir 'settings.ini'
        $script:Ini = Join-Path $Bin 'jaxe.ini'
        function Set-Title {}
        $stamp = Join-Path $dir 'launcher-wrote.ini'
        $hw = $hw.Clone()
        $hw.Gpu = 'AMD Radeon RX 6600 XT'
        $s = [ordered]@{}
        foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
        $s.GameDir = $Bin
        $choices = @{D_texture_detail=@('full','1 level down','2 levels down')}
        function Test-TextureLaunch($expected) {
            $launch = Get-Launch $hw $s -ForGame
            Set-GameSettings $launch.Game -SettingsRoot $Bin
            $auto = if ($s.Extra -match 'JAXE_MEMORY_AUTO=(\d)') { [int]$Matches[1] } else { [int]($s.MemoryManagement -ne 'Off') }
            if ($launch.Env.JAXE_MEMORY_AUTO -ne $auto) { throw 'Launch lost the memory management setting' }
            if ((Get-Content -LiteralPath $gameIni) -notcontains "texture_detail = $expected") {
                throw "Adaptive VRAM $($hw.VramGB) GB $($s.Extra) expected $expected, got $($launch.Game.texture_detail)"
            }
        }
        try {
            foreach ($gb in 6,8) {
                $hw.VramGB = $gb
                $s.Extra = ''
                if ($s.MemoryManagement -ne 'Auto') {throw 'Expected Auto without extra switches'}
                $s.Profile = 'RX 6000'
                $s.Extra = 'JAXE_RX6000_TUNING=0'
                Save-Settings $s
                $s = Load-Settings
                if ((Get-Launch $hw $s -ForGame).Env.JAXE_RX6000_TUNING -ne '0') { throw 'Lost RX 6000 rollback' }
                $s.Profile = 'Auto'
                $s.Extra = ''
                Save-Settings $s
                $s = Load-Settings
                if ((Get-Launch $hw $s -ForGame).Env.JAXE_RX6000_TUNING -ne '1') { throw 'RX 6000 rollback stuck' }
                Test-TextureLaunch 'full'
                Save-Settings $s
                $s = Load-Settings
                Test-TextureLaunch 'full'
                # Simulate F10 editing the INI between two launches.
                $text = [IO.File]::ReadAllText($gameIni).Replace('texture_detail = full','texture_detail = 2 levels down')
                [IO.File]::WriteAllText($gameIni,$text)
                Test-TextureLaunch '2 levels down'
                $s = Load-Settings
                if ($s.D_texture_detail -ne '2 levels down') {throw 'F10 choice did not persist'}
                $s.D_texture_detail = 'Profile'
                Test-TextureLaunch 'full'
                # A new explicit full pick must beat a stale F10 change even though Profile was full.
                [IO.File]::WriteAllText($gameIni,$text)
                $s.D_texture_detail = 'full'
                Test-TextureLaunch 'full'
                $s.D_texture_detail = '1 level down'
                Test-TextureLaunch '1 level down'
                $s.D_texture_detail = '2 levels down'
                Test-TextureLaunch '2 levels down'
                $s.D_texture_detail = 'Profile'
                $s.MemoryManagement = 'Off'
                Save-Settings $s
                $s = Load-Settings
                Test-TextureLaunch '1 level down'
                # An upgrade from the fixed profile has no saved texture pick in the stamp.
                [IO.File]::WriteAllLines($stamp, [string[]]((Get-Content $stamp) -notmatch '^pick_D_texture_detail='))
                $s.MemoryManagement = 'Auto'
                Test-TextureLaunch 'full'
                $s.Engine = 'RX 6000 build'
                Test-TextureLaunch '1 level down'
                $s.Engine = 'Auto'
                $s.Extra = 'JAXE_MEMORY_AUTO=0'
                Test-TextureLaunch '1 level down'
                $s.Extra = 'JAXE_VRAM_RECLAIM=0'
                Test-TextureLaunch 'full'
                $s.MemoryManagement = 'Off'
                $s.Extra = 'JAXE_MEMORY_AUTO=1'
                Test-TextureLaunch 'full'
                $s.Extra = ''
                Test-TextureLaunch '1 level down'
                # A switch change between F10 and the next Play must not drop a manual reduction.
                $text = [IO.File]::ReadAllText($gameIni).Replace('texture_detail = 1 level down','texture_detail = 2 levels down')
                [IO.File]::WriteAllText($gameIni,$text)
                $s.MemoryManagement = 'Auto'
                Test-TextureLaunch '2 levels down'
                $s.D_texture_detail = 'Profile'
                Test-TextureLaunch 'full'
            }
            foreach ($gb in 3,4,5,7,9,10,12,16,24) {
                $hw.VramGB = $gb
                Test-TextureLaunch $(if ($gb -lt 6) {'1 level down'} elseif ($gb -lt 10) {'full'} else {'default'})
            }
            # Restore the setting from disk, including the opposite Advanced override.
            foreach ($choice in 'Off','On') {
                $s.DepthOfField = $choice
                foreach ($override in '', 'on', 'off') {
                    $s.Extra = if ($override) { "JAXE_DOF=$override" } else { '' }
                    Save-Settings $s
                    $s = Load-Settings
                    $want = if ($override) { $override } else { $choice.ToLowerInvariant() }
                    foreach ($game in $false,$true) {
                        $map = (Get-Launch $hw $s -ForGame:$game).Env
                        if ($map.JAXE_DOF -cne $want) { throw "DOF restart $choice / $override / Play=$game" }
                    }
                }
            }
            $s.Extra = ''
            $s.DepthOfField = 'Off'
            foreach ($value in 'Off','Auto') {
                $s.CrashFix = $value
                Save-Settings $s
                $s = Load-Settings
                $envMap = (Get-Launch $hw $s -ForGame).Env
                if (($envMap.JAXE_RX6000_LIVE_LANES -eq '1') -ne ($value -eq 'Auto') -or
                    ($envMap.JAXE_RX6000_QUAD_EDGES -eq '1') -ne ($value -eq 'Auto')) {
                    throw "Restart lost RX 6000 crash setting $value"
                }
            }
            foreach ($value in '', '1', '0', '') {
                $s.Extra = if ($value) { "JAXE_RX6000_QUAD_EDGES=$value" } else { '' }
                Save-Settings $s
                $s = Load-Settings
                foreach ($game in $false,$true) {
                    $map = (Get-Launch $hw $s -ForGame:$game).Env
                    $expected = if ($value -eq '0') { '0' } else { '1' }
                    if ([string]$map.JAXE_RX6000_QUAD_EDGES -ne $expected -or
                        $map.JAXE_RX6000_LIVE_LANES -ne 1 -or $map.JAXE_HEAP_FIRST_LANE -ne 1 -or
                        $map.JAXE_MESH_COUNTS -ne 'exact' -or $map.JAXE_HEAP_NONUNIFORM) {
                        throw "Quad edge default or override changed the crash guards: '$value' / Play=$game"
                    }
                }
            }
            foreach ($value in '', '0', '1', 'extended', 'standard', '') {
                $s.Extra = if ($value) { "JAXE_ASTRA_RETICLE_RELAY=$value" } else { '' }
                Save-Settings $s
                $s = Load-Settings
                $envMap = (Get-Launch $hw $s -ForGame).Env
                if ([string]$envMap.JAXE_ASTRA_RETICLE_RELAY -ne $value -or
                    $envMap.JAXE_MESH_COUNTS -ne 'exact' -or $envMap.JAXE_HEAP_FIRST_LANE -ne 1 -or
                    $envMap.JAXE_RX6000_LIVE_LANES -ne 1 -or $envMap.JAXE_AMD_LEAVE_OUT) {
                    throw "Restart changed reticle or crash settings for '$value'"
                }
            }
        } finally {
            foreach ($path in $gameIni,$stamp,$script:Ini,$dir) {
                if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
            }
        }
    }
    & {
        $profile = @{} + $Defaults
        $profile.Profile = 'Auto'
        $profile.Extra = ''
        $device = $hw.Clone()
        foreach ($model in '580 2048SP','9070 XT') {
            $device.Gpu = "AMD Radeon RX $model"
            $device.Gen = Get-GpuGeneration $device.Gpu
            $device.Threads = 24
            foreach ($ram in 16,22,23,62) {
                $device.RamGB = $ram
                $map = (Get-Launch $device $profile -ForGame).Env
                if ($map.JAXE_DSTORAGE_WORKERS -ne 8) { throw "Storage workers on $model" }
                if ($map.Contains('JAXE_LAZY_COMPUTE') -ne ($ram -ge 23) -or
                    ($ram -ge 23 -and [string]$map.JAXE_LAZY_COMPUTE -ne '0')) {
                    throw "Compute preload on $model at $ram GB"
                }
                if ($map.Contains('JAXE_POLARIS_AUTO') -ne ($model -eq '580 2048SP')) { throw "Wrong renderer for $model" }
            }
            $profile.Extra = 'JAXE_LAZY_COMPUTE=1'
            if ((Get-Launch $device $profile -ForGame).Env.JAXE_LAZY_COMPUTE -ne '1') { throw 'Lost preload override' }
            $profile.Extra = ''
        }
        $device = $hw.Clone()
        foreach ($model in '460','470','480','550','560','570','580 2048SP','590 GME') {
            $device.Gpu = "AMD Radeon RX $model"
            $device.Gen = Get-GpuGeneration $device.Gpu
            if ((Get-SeriesProfile $device $profile) -ne 'RX 400/500') { throw "Missed Polaris $model" }
            foreach ($play in $true,$false) {
                $map = (Get-Launch $device $profile -ForGame:$play).Env
                if ($map.JAXE_POLARIS_AUTO -ne '1') { throw "Polaris Auto missing on $model" }
                $profile.Extra = 'JAXE_POLARIS_AUTO=0'
                if ((Get-Launch $device $profile -ForGame:$play).Env.JAXE_POLARIS_AUTO -ne '0') { throw 'Polaris opt-out' }
                $profile.Extra = ''
                if ($map.JAXE_RX6000_RENDER_AUTO -or $map.JAXE_RX7000_AUTO) { throw "RDNA preset on $model" }
            }
        }
        $savedClassic = $script:classicHardware
        $savedUpdated = $script:updatedHardware
        try {
            $script:classicHardware = $device
            $script:updatedHardware = $device.Clone()
            $script:updatedHardware.Gpu = 'AMD Radeon RX 9070 XT'
            $script:updatedHardware.Gen = 'RDNA4'
            if ((Get-Launch $device $profile -ForGame).Env.Contains('JAXE_POLARIS_AUTO')) {
                throw 'Stale Classic adapter enabled legacy mode on RDNA4'
            }
        } finally {
            $script:classicHardware = $savedClassic
            $script:updatedHardware = $savedUpdated
        }
        foreach ($model in '5500 XT','5700 XT','5800','Vega 56','7900 XT','9070 XT','6700 XT') {
            $device.Gpu = "AMD Radeon RX $model"
            $device.Gen = Get-GpuGeneration $device.Gpu
            $profile.Extra = 'JAXE_POLARIS_AUTO=1'
            if ((Get-Launch $device $profile -ForGame).Env.Contains('JAXE_POLARIS_AUTO')) { throw "Stale Polaris setting on $model" }
            if ((Get-GpuGeneration "AMD Radeon RX $model") -eq 'Polaris') { throw "Polaris leaked to $model" }
        }
    }
    # Re-evaluate the selected engine and card for preparation as well as Play.
    $guards = @{} + $Defaults
    & {
        $profile = @{} + $guards
        $profile.Profile = 'Auto'
        $profile.Extra = ''
        $profile.Engine = 'Newest'
        $device = $hw.Clone()
        $device.Gpu = 'AMD Radeon RX 6700 XT'
        $keys = 'JAXE_RT_PACKED_INDICES','JAXE_RT_EXACT_PACKED_REUSE','JAXE_STAGED_UPLOAD_BATCH'
        function Assert-RadeonDefaults($want, $marker = 'JAXE_RX7000_AUTO') {
            foreach ($play in $true,$false) {
                $map = (Get-Launch $device $profile -ForGame:$play).Env
                $gather = $want -and $marker -eq 'JAXE_RX6000_RENDER_AUTO'
                foreach ($key in 'JAXE_RX6000_TUNING','JAXE_RX6000_UPLOAD_RANGES') {
                    if (($map[$key] -eq '1') -ne $gather) { throw "$key mismatch for $($device.Gpu), play=$play" }
                }
                if (($map.JAXE_RX6000_GATHER_OPT -eq '1') -ne $gather) { throw "Gather default on $($device.Gpu)" }
                foreach ($other in 'JAXE_RX6000_RENDER_AUTO','JAXE_RX7000_AUTO') {
                    if ($other -ne $marker -and $map.Contains($other)) { throw "$other leaked to $($device.Gpu)" }
                }
                foreach ($key in @($marker) + $keys) {
                    if ($want -and $map[$key] -ne '1') { throw "Missing $key on $($device.Gpu)" }
                    if (!$want -and $map.Contains($key)) { throw "$key leaked to $($device.Gpu)" }
                }
            }
        }
        foreach ($model in 'RX 7600','RX7600M XT','RX 7700S','RX 7700 XT','RX 7800 XT','RX 7900 GRE','RX 7900 XTX') {
            $probe = @{Gpu="AMD Radeon $model";Kind='discrete';Pci='1002:7480';DedicatedMB=8192}
            [void](Update-ProfileAdapter $device $probe)
            Assert-RadeonDefaults $true
        }
        foreach ($rules in 'Classic','Updated') {
            $profile.ProfileRules = $rules
            foreach ($console in 'Series S','Series X') {
                $profile.Console = $console
                foreach ($mode in 'Auto','Staged') {
                    $profile.UploadMode = $mode
                    $profile.Profile = 'RX 7000'
                    Assert-RadeonDefaults $true
                    $map = (Get-Launch $device $profile -ForGame).Env
                    if ($map.JAXE_FEED_DIRECT -ne [int]($mode -eq 'Auto')) { throw 'Upload preference changed' }
                }
            }
        }
        foreach ($key in $keys) {
            $profile.Extra = "$key=0"
            $map = (Get-Launch $device $profile -ForGame).Env
            foreach ($option in $keys) {
                if ($map[$option] -ne [int]($option -ne $key)) { throw "Override $key changed $option" }
            }
        }
        $profile.Extra = ''
        $profile.UploadMode = 'Off'
        $map = (Get-Launch $device $profile -ForGame).Env
        if ($map.Contains('JAXE_STAGED_UPLOAD_BATCH') -or $map.JAXE_GPU_UPLOAD -ne 0 -or
            $map.JAXE_RT_PACKED_INDICES -ne '1' -or $map.JAXE_RT_EXACT_PACKED_REUSE -ne '1') { throw 'Upload Off' }
        $profile.UploadMode = 'Auto'
        $profile.Extra = 'JAXE_RX7000_AUTO=0'
        $map = (Get-Launch $device $profile -ForGame).Env
        foreach ($key in $keys) { if ($map.Contains($key)) { throw "Group opt-out left $key" } }
        $profile.Extra = ''
        $profile.Profile = 'Auto'
        & {
            # Classic keeps its detail settings, while defaults must follow the engine probe.
            $oldClassic = $script:classicHardware
            $oldUpdated = $script:updatedHardware
            try {
                $script:classicHardware = $device
                $script:updatedHardware = $device.Clone()
                $script:updatedHardware.Gpu = 'AMD Radeon RX 9070 XT'
                $script:updatedHardware.Gen = 'RDNA4'
                Assert-RadeonDefaults $false
                $device = $script:updatedHardware
                $script:updatedHardware = $script:classicHardware
                $script:classicHardware = $device
                Assert-RadeonDefaults $true
            } finally {
                $script:classicHardware = $oldClassic
                $script:updatedHardware = $oldUpdated
            }
        }
        $profile.Profile = 'Other'
        Assert-RadeonDefaults $true
        $profile.GenericProfile = 'On'
        Assert-RadeonDefaults $false
        $profile.GenericProfile = 'Off'
        $profile.Profile = 'RX 7000'
        $profile.Engine = 'RX 6000 build'
        Assert-RadeonDefaults $false
        $profile.Engine = 'Newest'
        foreach ($name in 'AMD Radeon RX 79000','AMD Radeon 780M','AMD Radeon 890M','AMD Radeon RX 6600M','AMD Radeon RX 9070 XT','NVIDIA GeForce RTX 4070') {
            $device.Gpu = $name
            $device.Gen = Get-GpuGeneration $name
            $device.IsAMD = $name.StartsWith('AMD')
            if ($name -eq 'AMD Radeon RX 6600M') { Assert-RadeonDefaults $true 'JAXE_RX6000_RENDER_AUTO' }
            else { Assert-RadeonDefaults $false }
        }
        $device.Gpu = 'AMD Radeon RX 7900 XT'
        $device.Gen = 'RDNA3'
        $device.IsAMD = $false
        Assert-RadeonDefaults $false
        $marker = 'JAXE_RX6000_RENDER_AUTO'
        $profile.Profile = 'Auto'
        $profile.Engine = 'Auto'
        foreach ($model in 'RX 6400','RX6500M','RX 6600 XT','RX 6700S','RX 6750 GRE','RX 6800M','RX 6900 XT','RX 6950 XT') {
            [void](Update-ProfileAdapter $device @{Gpu="AMD Radeon $model";Kind='discrete';Pci='1002:73df';DedicatedMB=8192})
            Assert-RadeonDefaults $true $marker
        }
        foreach ($rules in 'Classic','Updated') {
            $profile.ProfileRules = $rules
            foreach ($console in 'Series S','Series X') {
                $profile.Console = $console
                foreach ($mode in 'Auto','Staged') {
                    $profile.UploadMode = $mode
                    $profile.Profile = 'RX 6000'
                    Assert-RadeonDefaults $true $marker
                    $map = (Get-Launch $device $profile -ForGame).Env
                    if ($map.JAXE_FEED_DIRECT -ne [int]($mode -eq 'Auto') -or
                        $map.JAXE_RX6000_LIVE_LANES -ne 1 -or $map.JAXE_RX6000_GLASS_OPT -ne 'both' -or
                        $map.JAXE_SHADER_OPT -ne 196863) { throw 'RX 6000 feed or guards changed' }
                }
            }
        }
        $profile.Engine = 'Newest'
        $profile.UploadMode = 'Off'
        $map = (Get-Launch $device $profile -ForGame).Env
        if ($map.Contains('JAXE_STAGED_UPLOAD_BATCH') -or $map.JAXE_RT_PACKED_INDICES -ne '1' -or
            $map.JAXE_RT_EXACT_PACKED_REUSE -ne '1') { throw 'RX 6000 Upload Off' }
        if ($map.Contains('JAXE_RX6000_UPLOAD_RANGES')) { throw 'Upload Off requested buffer comparisons' }
        $profile.UploadMode = 'Auto'
        foreach ($key in $keys) {
            $profile.Extra = "$key=0"
            $map = (Get-Launch $device $profile -ForGame).Env
            foreach ($option in $keys) {
                if ($map[$option] -ne [int]($option -ne $key)) { throw "RX 6000 override $key changed $option" }
            }
        }
        $profile.Extra = 'JAXE_RX6000_TUNING=0;JAXE_UNIFORM_LOADS=1;JAXE_TEX_BLOCK_MB=16'
        $map = (Get-Launch $device $profile -ForGame).Env
        if ($map.JAXE_RX6000_TUNING -ne '0' -or $map.JAXE_UNIFORM_LOADS -ne '1' -or
            $map.JAXE_TEX_BLOCK_MB -ne '16' -or $map.JAXE_RX6000_GATHER_OPT -ne '1' -or
            $map.Contains('JAXE_RX6000_UPLOAD_RANGES')) { throw 'New tuning rollback changed existing settings' }
        $profile.Extra = 'JAXE_RX6000_GATHER_OPT=0'
        $map = (Get-Launch $device $profile -ForGame).Env
        if ($map.JAXE_RX6000_GATHER_OPT -ne '0' -or $map.JAXE_RX6000_GLASS_OPT -ne 'both' -or
            $map.JAXE_RT_PACKED_INDICES -ne '1') { throw 'Gather opt-out changed glass or RT' }
        $profile.Extra = 'JAXE_RX6000_AUTO=0'
        Assert-RadeonDefaults $true $marker
        $profile.Extra = 'JAXE_RX6000_RENDER_AUTO=0'
        $map = (Get-Launch $device $profile -ForGame).Env
        foreach ($key in $keys + 'JAXE_RX6000_GATHER_OPT' + 'JAXE_RX6000_TUNING' + 'JAXE_RX6000_UPLOAD_RANGES') {
            if ($map.Contains($key)) { throw "RX 6000 opt-out left $key" }
        }
        if ($map.JAXE_RX6000_LIVE_LANES -ne 1) { throw 'Rendering opt-out changed crash protection' }
        $profile.Extra = ''
        $profile.Engine = 'RX 6000 build'
        Assert-RadeonDefaults $false
        $profile.Engine = 'Newest'
        $profile.Profile = 'Other'
        Assert-RadeonDefaults $true $marker
        $profile.GenericProfile = 'On'
        Assert-RadeonDefaults $false $marker
        $profile.GenericProfile = 'Off'
        $profile.Profile = 'RX 6000'
        foreach ($name in 'RX 60000','RX 7600M XT','RX 9070 XT','Radeon 680M','Radeon Pro W6800') {
            $device.Gpu = "AMD Radeon $name"
            $device.Gen = Get-GpuGeneration $device.Gpu
            Assert-RadeonDefaults ($name -eq 'RX 7600M XT')
        }
        Write-Output 'RX 6000/7000 hardware, Play, preparation, profiles and overrides passed'
    }
    $selected = $hw.Clone()
    foreach ($name in 'AMD Radeon RX 6700 XT','AMD Radeon RX 9070 XT','AMD Radeon RX 6600M') {
        $probe = @{Gpu=$name; Kind='discrete'; DedicatedMB=8192; Pci='1002:0000'}
        if (!(Update-ProfileAdapter $selected $probe)) { throw "Adapter probe ignored $name" }
        foreach ($game in $false,$true) {
            $map = (Get-Launch $selected $guards -ForGame:$game).Env
            if (($map.JAXE_RX6000_LIVE_LANES -eq '1') -ne ($name -match 'RX 6') -or
                ($map.JAXE_RX6000_QUAD_EDGES -eq '1') -ne ($name -match 'RX 6')) {
                throw "Auto guard did not follow $name"
            }
        }
    }
    foreach ($engine in 'Auto','Newest','RX 6000 build') {
        $guards.Engine = $engine
        foreach ($fix in 'Auto','On (all AMD cards)','Off') {
            $guards.CrashFix = $fix
            foreach ($gen in 'RDNA2','RDNA3','RDNA4','Other') {
                $card = $hw.Clone()
                $card.Gen = $gen
                $card.IsAMD = $gen -ne 'Other'
                $want = $gen -eq 'RDNA2' -and $engine -ne 'RX 6000 build' -and $fix -ne 'Off'
                foreach ($game in $false,$true) {
                    $map = (Get-Launch $card $guards -ForGame:$game).Env
                    if (($map.JAXE_RX6000_LIVE_LANES -eq '1') -ne $want -or
                        ($map.JAXE_RX6000_QUAD_EDGES -eq '1') -ne $want -or
                        ($map.JAXE_RX6000_GLASS_OPT -ceq 'both') -ne $want) {
                        throw "Live lanes selection: $gen / $engine / $fix / Play=$game"
                    }
                    if ($want -and ($map.JAXE_HEAP_FIRST_LANE -ne 1 -or $map.JAXE_MESH_COUNTS -ne 'exact')) {
                        throw 'RX 6000 lost the mesh or scalar heap guard'
                    }
                }
            }
        }
    }
    $guards = @{} + $Defaults
    $guards.Extra = 'JAXE_RX6000_LIVE_LANES=0'
    if ((Get-Launch $hw $guards -ForGame).Env.JAXE_RX6000_LIVE_LANES -ne '0') { throw 'Live lane rollback' }
    $guards.Extra = 'JAXE_RX6000_GLASS_OPT=off'
    foreach ($game in $false,$true) {
        $map = (Get-Launch $hw $guards -ForGame:$game).Env
        if ($map.JAXE_RX6000_GLASS_OPT -ne 'off' -or $map.JAXE_RX6000_LIVE_LANES -ne 1 -or
            $map.JAXE_RX6000_QUAD_EDGES -ne 1 -or $map.JAXE_SHADER_OPT -ne 196863) {
            throw 'Glass rollback changed RX 6000 guards or the base optimizer mask'
        }
    }
    if ($Defaults.ShaderOptimizer -cne 'Auto') { throw 'New profiles must use Auto' }
    foreach ($case in @(@('RDNA2',196863), @('RDNA3',33493247), @('RDNA4',16716287), @('Other',200959))) {
        $cardHw = $hw.Clone()
        $cardHw.Gen = $case[0]
        $cardHw.IsAMD = $case[0] -ne 'Other'
        $map = (Get-Launch $cardHw $Defaults -ForGame).Env
        if ($map.JAXE_SHADER_OPT -ne $case[1] -or $map.JAXE_PROBE_OPT -cne 'auto' -or $map.Contains('JAXE_SPLIT_JOINS')) {
            throw "Wrong Auto optimizer for $($cardHw.Gen)"
        }
    }
    foreach ($mode in @('Original','base'), @('Split Joins','split'), @('PLACE','place'), @('Combined','both'), @('bad','auto'), @('Auto','auto')) {
        $Defaults.ShaderOptimizer = $mode[0]
        $map = (Get-Launch $hw $Defaults).Env
        if ($map.JAXE_PROBE_OPT -cne $mode[1] -or $map.JAXE_SHADER_OPT -ne 196863) { throw "Probe mode $($mode[0])" }
    }
    $Defaults.Extra = 'JAXE_PROBE_OPT=place;JAXE_SPLIT_JOINS=1'
    $map = (Get-Launch $hw $Defaults -ForGame).Env
    if ($map.JAXE_PROBE_OPT -cne 'place' -or $map.JAXE_SPLIT_JOINS -ne '1') { throw 'Probe overrides lost priority' }
    $Defaults.Extra = ''
    function Assert-MeshProfile($values, $enabled, $case) {
        if ($enabled) {
            if ($values.JAXE_GUARD_MESH_INDIRECT -cne 'reported' -or
                $values.JAXE_MESH_GUARD_LITE -ne '1' -or $values.JAXE_MESH_BARRIER -cne 'reported' -or
                $values.JAXE_CABLE_BARRIER -cne 'full8') { throw "Missing RX 7900 mesh profile on $case" }
        } elseif ($values.Contains('JAXE_MESH_GUARD_LITE') -or $values.Contains('JAXE_MESH_BARRIER') -or
                  $values.Contains('JAXE_CABLE_BARRIER')) { throw "Unexpected mesh profile on $case" }
    }
    & {
        $script:Ini = Join-Path $Bin 'guard.ini'
        function Set-Title { $true }
        $device = $hw.Clone()
        $device.Gpu = 'AMD Radeon RX 7900 XT'
        $device.Gen = 'RDNA3'
        $prefs = [ordered]@{}
        foreach ($k in $Defaults.Keys) { $prefs[$k] = $Defaults[$k] }
        $prefs.GameDir = $Bin
        foreach ($case in @('Off','0'), @('On','1'), @('Auto','1'), @('Profile','reported')) {
            $prefs.MeshGuard = $case[0]
            Save-Settings $prefs
            $saved = Load-Settings
            $envMap = (Get-Launch $device $saved -ForGame).Env
            Assert-MeshProfile $envMap ($saved.MeshGuard -eq 'Profile') "saved $($case[0])"
            $actual = $envMap.JAXE_GUARD_MESH_INDIRECT
            if ($saved.MeshGuard -ne $case[0] -or "$actual" -cne $case[1]) { throw "Saved mesh guard failed for $case" }
        }
        foreach ($mode in 'full','full8','1','0') {
            $saved.Extra = "JAXE_MESH_GUARD_LITE=1;JAXE_MESH_BARRIER=reported;JAXE_CABLE_BARRIER=$mode"
            Save-Settings $saved
            $trial = Load-Settings
            foreach ($game in $false, $true) {
                $values = (Get-Launch $device $trial -ForGame:$game).Env
                if ($values.JAXE_GUARD_MESH_INDIRECT -cne 'reported' -or
                    $values.JAXE_MESH_BARRIER -cne 'reported' -or
                    $values.JAXE_MESH_GUARD_LITE -ne '1' -or $values.JAXE_CABLE_BARRIER -cne $mode) {
                    throw "Mesh and cable trial settings lost for $mode, ForGame=$game"
                }
            }
        }
        $saved.Extra = 'JAXE_MESH_GUARD_LITE=0;JAXE_MESH_BARRIER=0;JAXE_CABLE_BARRIER=0'
        Save-Settings $saved
        $old = (Get-Launch $device (Load-Settings) -ForGame).Env
        if ($old.JAXE_GUARD_MESH_INDIRECT -cne 'reported' -or $old.JAXE_MESH_GUARD_LITE -ne '0' -or
            $old.JAXE_MESH_BARRIER -ne '0' -or $old.JAXE_CABLE_BARRIER -ne '0') { throw 'Profile rollback failed' }
        $saved.Extra = 'JAXE_MESH_GUARD_LITE=0'
        $counted = (Get-Launch $device $saved).Env
        if ($counted.JAXE_MESH_GUARD_LITE -ne '0' -or $counted.JAXE_MESH_BARRIER -cne 'reported' -or
            $counted.JAXE_CABLE_BARRIER -cne 'full8') { throw 'Independent counter override failed' }
        $saved.Extra = ''
        Save-Settings $saved
        Assert-MeshProfile (Get-Launch $device (Load-Settings) -ForGame).Env $true 'reset'
        foreach ($mode in '0','1') {
            $saved.Extra = "JAXE_GUARD_MESH_INDIRECT=$mode"
            $manual = (Get-Launch $device $saved -ForGame).Env
            if ($manual.JAXE_GUARD_MESH_INDIRECT -ne $mode) { throw 'Profile overrode Extra' }
            Assert-MeshProfile $manual $false "manual guard $mode"
        }
        $saved.Extra = ''
        $saved.Engine = 'RX 6000 build'
        $legacy = (Get-Launch $device $saved -ForGame).Env
        Assert-MeshProfile $legacy $false 'older engine on XT'
        $saved.Engine = 'Auto'
        $priorClassic = $script:classicHardware
        $priorUpdated = $script:updatedHardware
        try {
            $script:classicHardware = $device
            $script:updatedHardware = $device.Clone()
            $script:updatedHardware.Gpu = 'AMD Radeon RX 9070 XT'
            $script:updatedHardware.Gen = 'RDNA4'
            $probed = (Get-Launch $device $saved -ForGame).Env
            Assert-MeshProfile $probed $false 'Classic XT with a different probed GPU'
            if ($probed.JAXE_GUARD_MESH_INDIRECT -ne 0) { throw 'Classic leaked XT guard to RDNA4' }
        } finally {
            $script:classicHardware = $priorClassic
            $script:updatedHardware = $priorUpdated
        }
        $before = $script:MeshGuardTest
        try {
            $script:MeshGuardTest = $true
            $diagnostic = (Get-Launch $device $saved -ForGame).Env
            if ($diagnostic.JAXE_GUARD_MESH_INDIRECT -ne 1) { throw 'Full diagnostic guard lost' }
            Assert-MeshProfile $diagnostic $false 'full diagnostic'
        } finally { $script:MeshGuardTest = $before }
    }

    # Exercise the shipped profile before the explicit full-guard cases below.
    foreach ($card in '7900 XT','7900 XTX','7900XT','7900XTX','7900 GRE','7900 XTXM','7800 XT','9070 XT','6700 XT') {
        $device = $hw.Clone()
        $device.Gpu = "AMD Radeon RX $card"
        $device.Gen = Get-GpuGeneration $device.Gpu
        $expected = if ($card -in '7900 XT','7900 XTX','7900XT','7900XTX') { 'reported' } else { '0' }
        foreach ($game in $false, $true) {
            $values = (Get-Launch $device $Defaults -ForGame:$game).Env
            Assert-MeshProfile $values ($expected -eq 'reported') "$card ForGame=$game"
            $selected = $values.JAXE_GUARD_MESH_INDIRECT
            if ("$selected" -cne $expected) { throw "Mesh guard on $card expected $expected got $selected" }
        }
    }
    foreach ($card in '6700M','6700 XT') {
        $hw.Gpu = "AMD Radeon RX $card"
        $hw.VramGB = if ($card -eq '6700M') { 10 } else { 12 }
        $Defaults.MeshGuard = 'Auto'
        $map = (Get-Launch $hw $Defaults).Env
        if ($map.JAXE_SHADER_REPLACE -ne (Join-Path $Bin 'shader-replace-rx6000')) { throw "Missing $card package" }
        foreach ($k in 'MESH_WAVE32','SMART_TRIM','COPY_ON_GRAPHICS','HEAP_FIRST_LANE','GUARD_MESH_INDIRECT') {
            if ($map["JAXE_$k"] -ne 1) { throw "Missing $k on $card" }
        }
        if ($map.JAXE_MESH_COUNTS -ne 'exact' -or $map.JAXE_MEMORY_AUTO -ne 1) { throw "$card profile" }
        if ($map.JAXE_TEST_RX6700XT -or $map.JAXE_HEAP_NONUNIFORM) { throw 'Diagnostic settings leaked' }
    }
    if ($map.JAXE_SHADER_OPT -band 0x1000000) { throw 'RX 6000 received the RX 7000 shader mask' }
    if ($map.JAXE_SHADER_OPT -ne 196863) { throw 'RX 6000 lost its tested shader mask (the optimizer bits fault its compiler)' }
    $Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
    if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw 'Lighting replaced RX 6000 shaders' }
    $Defaults.Extra = ''
    $Defaults.MeshGuard = 'Off'
    $Defaults.Engine = 'RX 6000 build'
    $legacy = (Get-Launch $hw $Defaults).Env
    if ($legacy.Contains('JAXE_PROBE_OPT')) { throw 'Probe setting leaked to the rollback engine' }
    if ($legacy.JAXE_MESH_WAVE32 -or $legacy.JAXE_GUARD_MESH_INDIRECT -ne 0) { throw 'Legacy defaults changed' }
    $Defaults.Engine = 'Auto'
    $hw.Gpu = 'AMD Radeon RX 7900 XT'
    $hw.Gen = 'RDNA3'
    $hw.VramGB = 20
    $Defaults.Extra = 'JAXE_GUARD_MESH_INDIRECT=reported'
    foreach ($game in $false, $true) {
        $guard = (Get-Launch $hw $Defaults -ForGame:$game).Env.JAXE_GUARD_MESH_INDIRECT
        if ($guard -cne 'reported') { throw "Reported mesh guard lost, ForGame=$game" }
    }
    $Defaults.Extra = ''
    if ((Get-Launch $hw $Defaults -ForGame).Env.JAXE_GUARD_MESH_INDIRECT -ne 0) { throw 'Reported guard leaked' }
    foreach ($value in '', '1', '0', '') {
        $Defaults.Extra = if ($value) { "JAXE_CABLE_BARRIER=$value" } else { '' }
        $actual = (Get-Launch $hw $Defaults).Env.JAXE_CABLE_BARRIER
        if ([string]$actual -ne $value) { throw "Cable barrier override expected '$value', got '$actual'" }
    }
    $hw.Gpu = 'AMD Radeon RX 9070 XT'
    if (Test-MeshGuardGpu $hw) { throw 'Wrong guard model' }
    $hw.Gen = 'RDNA4'
    $hw.VramGB = 16
    $script:MeshGuardTest = $true
    $map = (Get-Launch $hw $Defaults).Env
    if ($map.JAXE_GUARD_MESH_INDIRECT -ne 1 -or $map.JAXE_MESH_COUNTS -ne 'exact' -or
        $map.JAXE_TEST_RX6700XT -or $map.JAXE_STREAM_PRESSURE_MB) { throw 'Native test profile' }
    $script:MeshGuardTest = $false
    $hw.Gen = 'RDNA2'
    $hw.VramGB = 12
    $script:Rx6700Test = $true
    $launch = Get-Launch $hw $Defaults
    $map = $launch.Env
    if ($map.JAXE_TEST_RX6700XT -ne 1 -or $map.JAXE_TEST_VRAM_GB -ne 12 -or $map.JAXE_PRELOAD_THREADS -ne 24 -or
        $map.JAXE_GUARD_MESH_INDIRECT -ne 1 -or $map.JAXE_D3D12_DRED -ne 1 -or
        ($launch.Cmd -join ' ') -notmatch '--card-budget 10240' -or $map.JAXE_HEAP_NONUNIFORM) { throw 'Forced profile' }
    $script:MeshLaneTest = $true
    $map = (Get-Launch $hw $Defaults).Env
    if ($map.JAXE_HEAP_NONUNIFORM -ne 'default,59b1ba494f18c894') { throw 'Wrong per-lane shader' }
    $Defaults.Extra = 'JAXE_GUARD_MESH_INDIRECT=0;JAXE_PRELOAD_THREADS=12;JAXE_CARD_BUDGET_MB=9216'
    $launch = Get-Launch $hw $Defaults
    if ($launch.Env.JAXE_GUARD_MESH_INDIRECT -ne 0 -or $launch.Env.JAXE_PRELOAD_THREADS -ne 12 -or
        ($launch.Cmd -join ' ') -notmatch '--card-budget 9216') { throw 'Extra lost priority' }
    'RX 6000 launch, test profile and rollback checks passed'
} finally {
    foreach ($file in $shader,$shaders,$ExeRx6000,$Rx6000Stamp,(Join-Path $Bin 'guard.ini')) { if (Test-Path -LiteralPath $file) {Remove-Item -LiteralPath $file} }
    Remove-Item -LiteralPath $Bin
}
