# Launcher startup with failed hardware queries and disappearing game folders.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [switch]$Wpf)
$ErrorActionPreference = 'Stop'
# Use -Wpf in a fresh STA process. The off-screen harness follows PR #325.
if ($Wpf) {
    $fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
    $originalLocal = $env:LOCALAPPDATA

    try {
        $env:LOCALAPPDATA = $fixture
        foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
        [IO.File]::WriteAllText("$fixture\jaxe.ini", "GameDir=UnavailableJaxeDrive:\game`nProfile=RX 7000`nSmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English`nDiscordPresence=Off")
        [IO.File]::WriteAllText("$fixture\logs\run-20260101-120000.log.err", '2026-01-01T12:00:00Z INFO jaxe_gpu::host 72 fps, test, 8000 draws/frame')
        [IO.File]::WriteAllText("$fixture\winpos.json", '{"Ui":"wpf","WinX":-30000,"WinY":400,"WinW":1480,"WinH":900}')
        # Trim before Show(), skip desktop integration, and let failures reach the test.
        $source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
        # The hide-while-playing callback also calls Show() inline.
        $show = [regex]::Matches($source, '(?m)^\$script:uiWin\.Show\(\)\r?$')
        if ($show.Count -ne 1) { throw 'Expected one launcher startup Show call.' }
        $source = $source.Substring(0, $show[0].Index)
        $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
        if ($handler -lt 0) { throw 'Missing launcher dispatcher handler.' }
        $ready = $source.IndexOf('$script:ready = $true', $handler)
        if ($ready -lt 0) { throw 'Missing launcher ready marker.' }
        $source = $source.Remove($handler, $ready - $handler)
        $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
        $source = $source.Replace('New-DesktopShortcut $s', '').Replace('function Get-Hardware {', "function Get-Hardware { function Get-CimInstance { throw 'Invalid namespace' }`n")
        $source = $source.Replace('try { Update-GameRunning } catch { }', '')
        $source = $source.Replace('[Windows.SystemParameters]::WorkArea', '([Windows.Rect]::new(-30000,24,2560,1392))')
        $source += "`n} catch { throw }"
        [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
        . "$fixture\launcher.ps1"
        $script:gameTimer.Stop()
        $script:padTimer.Stop()
        if ('jaxeLauncher.DiscordPresence' -as [type]) { throw 'Compiled disabled Discord integration' }
        if ($script:reportedUiErrors.StartProbe -or $script:reportedUiErrors.StartupProbe) { throw 'Startup probe failed' }
        $s.DiscordPresence = 'On'
        Sync-DiscordPresence
        if (!$script:uiReads.ContainsKey('DiscordPresence')) { throw 'Discord compilation blocked the window' }
        $s.DiscordPresence = 'Off'
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while ($script:uiReads.ContainsKey('DiscordPresence')) {
            if ($watch.Elapsed.TotalSeconds -gt 10) { throw 'Discord compilation timed out' }
            $uiWin.Dispatcher.Invoke([Action]{}, [Windows.Threading.DispatcherPriority]::SystemIdle)
            Start-Sleep -Milliseconds 10
        }
        if ($script:discordSig) { throw 'Discord started after being disabled' }
        if (-not ('jaxeLauncher.DiscordPresence' -as [type])) { throw 'Discord integration failed to compile' }
        if ($hw.Gpu -or $hw.Cpu -or $hw.RamGB) { throw 'Expected no hardware results' }
        if ($s.GameDir -ne 'UnavailableJaxeDrive:\game' -or $script:uiFolderOk) { throw 'Missing-drive state lost' }
        $other = $uiProfCards | Where-Object Tag -eq 'Other'
        if ($other.Visibility -ne 'Visible' -or !$other.IsEnabled -or
            @($uiProfCards | Where-Object { $_.HardwareBadge.Visibility -eq 'Visible' }).Count) {
            throw 'Unknown hardware must expose Other without claiming a detection'
        }
        if ((Get-SeriesProfile $hw $s) -ne 'RX 7000') { throw "Manual profile lost ($($s.Profile))" }
        if (!$script:uiReadyForMsg -or $folderStatus.Text -notmatch 'MicrosoftGame') { throw 'Missing setup prompt' }
        foreach ($lang in $LangShow.Keys) {
            Initialize-LauncherLanguage $lang
            if ($i18n[$lang]['help.Theme'] -notmatch 'Windows') { throw "Missing Windows theme help in $lang" }
            foreach ($key in 'lbl.Overlay','help.Overlay','help.Theme') {
                $text = $i18n[$lang][$key]
                if ($text -match 'F9') { throw "Stale panel shortcut in $lang $key" }
            }
        }
        'PASS off-screen startup, invalid CIM, missing drive, manual GPU selection, setup state'

        # Edit Extra in a second editor, then use the real Play handler without starting a game.
        function Read-TitleInfo { $true }
        function Update-GameRunning {}
        function Start-Game($settings,$hardware) { $script:playEnv = (Get-Launch $hardware $settings).Env }
        function Show-Msg { throw "Unexpected prompt $($args[0])" }
        # Show off screen to exercise ContentRendered and the asynchronous Last session card.
        function Start-SettingsWarmup {}
        function Start-RebarProbe {}
        function Ask-CrashUpload {}
        if ($uiWin.Height -ne 900) { throw 'Saved height was replaced before measuring Play' }
        $uiWin.ShowActivated = $false
        $uiWin.ShowInTaskbar = $false
        $uiWin.Opacity = 0
        $uiWin.Show()
        $watch = [Diagnostics.Stopwatch]::StartNew()
        while ($script:uiFirstShow -or !$script:flickerSession) {
            if ($watch.Elapsed.TotalSeconds -gt 10) { throw 'Timed out waiting for Last session' }
            $uiWin.Dispatcher.Invoke([Action]{}, [Windows.Threading.DispatcherPriority]::SystemIdle)
            Start-Sleep -Milliseconds 10
        }
        $uiWin.UpdateLayout()
        if ($script:flickerSession.Avg -ne 72 -or $uiScroll.ScrollableHeight -gt 0 -or
            $uiWin.Top -lt $uiWork.Top -or $uiWin.Top + $uiWin.ActualHeight -gt $uiWork.Bottom + 1) {
            throw "Play does not fit after Last session loaded ($($uiScroll.ScrollableHeight) hidden)"
        }
        $uiWin.Hide()
        'PASS Play fits the screen after Last session loads'

        function Invoke-TestPlay([string]$expected) {
            $script:playEnv = $null
            $uiPlayBtn.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
            $saved = @(Get-Content -LiteralPath $Ini | Where-Object { $_ -match '^Extra=' })
            if ($xt.Text -cne $expected -or $saved.Count -ne 1 -or $saved[0] -cne "Extra=$expected" -or
                !$script:playEnv -or $script:playEnv.Contains('JAXE_INPUT_SCRIPT') -or
                "$($script:playEnv.JAXE_TEST_SWITCH)" -cne ($expected -replace '^JAXE_TEST_SWITCH=', '')) {
                throw "Play lost the Advanced switches value '$expected'"
            }
        }
        $s.CheckUpdatesOnPlay = 'Off'
        $uiCheckOnPlay.IsChecked = $false
        Select-Page $pSy.Index
        if ('Windows' -notin $boxes.Theme.Items.Tag) { throw 'Missing Windows theme' }
        $oldTheme = $s.Theme
        function Test-WindowsLightTheme { $script:testLight }
        $script:testLight = $true
        $boxes.Theme.SelectedItem = @($boxes.Theme.Items | Where-Object Tag -eq 'Windows')[0]
        if ((Load-Settings).Theme -ne 'Windows' -or $uiApp.Resources['BgBrush'].Color.R -lt 200) { throw 'Light theme or persistence failed' }
        $script:testLight = $false
        $themeHandled = $false
        if (!$script:themeHook) { throw 'No settings change hook' }
        [void]$script:themeHook.Invoke([IntPtr]::Zero, 0x001A, [IntPtr]::Zero, [IntPtr]::Zero, [ref]$themeHandled)
        $uiWin.Dispatcher.Invoke([Action]{}, [Windows.Threading.DispatcherPriority]::SystemIdle)
        if ($uiApp.Resources['BgBrush'].Color.R -gt 50 -or $s.Theme -ne 'Windows') { throw 'Dark theme refresh failed' }
        $boxes.Theme.SelectedItem = @($boxes.Theme.Items | Where-Object Tag -eq $oldTheme)[0]
        $script:testLight = $true
        Update-WindowsTheme
        if ($s.Theme -ne $oldTheme -or $uiApp.Resources['BgBrush'].Color.R -gt 50) { throw 'Fixed theme changed' }
        $oldWindow = $s.Window
        $s.Window = 'Fullscreen'
        Set-Val 'Window'
        if ((Get-Val $boxes.Window) -ne 'Fullscreen' -or $boxes.Window.SelectedItem.Content -ne 'Fullscreen (Borderless)' -or
            (Get-Launch $hw $s).Env.JAXE_DISPLAY_MODE -ne 'fullscreen') { throw 'Fullscreen alias changed the launch option' }
        $s.Window = $oldWindow
        Set-Val 'Window'
        'PASS Windows theme and fullscreen display label'
        if ($labels.Intro -ne 'Startup screens' -or (Get-Val $boxes.Intro) -ne 'Skip') {
            throw 'Startup screens lost the existing Intro default'
        }
        $picks = @{ Upscaler='FSR'; UpscaleQuality='Quality'; FsrVersion='3.1 (FSR 3)'; Resolution='1080p'
                    AntiLag='Off'; FrameGen='Off'; DepthOfField='On'; Intro='Play' }
        foreach ($key in $picks.Keys) { $s[$key] = $picks[$key]; Set-Val $key }
        $xt.Text = 'JAXE_TEST_SWITCH=initial'
        Invoke-TestPlay 'JAXE_TEST_SWITCH=initial'
        $edited = [IO.File]::ReadAllText($Ini).Replace('Extra=JAXE_TEST_SWITCH=initial','Extra=JAXE_TEST_SWITCH=external;JAXE_INPUT_SCRIPT=stale')
        [IO.File]::WriteAllText($Ini, $edited, [Text.UTF8Encoding]::new($true))
        Invoke-TestPlay 'JAXE_TEST_SWITCH=external'
        $reloaded = Load-Settings
        foreach ($key in $picks.Keys) {
            if ($reloaded[$key] -ne $picks[$key]) { throw "Lost $key on reload" }
        }
        if ($reloaded.Extra -ne $xt.Text -or $script:playEnv.JAXE_ANTILAG2 -or $script:playEnv.JAXE_DOF -ne 'on') {
            throw 'Unexpected switches, Anti-Lag or depth of field'
        }
        Add-Content -LiteralPath $Ini -Value 'Extra=JAXE_TEST_SWITCH=other'
        $xt.Text = 'JAXE_TEST_SWITCH=launcher'
        Invoke-TestPlay 'JAXE_TEST_SWITCH=launcher'
        Add-Content -LiteralPath $Ini -Value 'Extra='
        Invoke-TestPlay ''
        $xt.Text = 'JAXE_PERF_KEY=F9'
        $uiPlayBtn.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
        if ($script:playEnv.JAXE_PERF_KEY -ne 'F9') { throw 'Play lost the panel key override' }
        $xt.Text = ''
        Invoke-TestPlay ''
        if ($script:playEnv.Contains('JAXE_PERF_KEY')) { throw 'Play kept a cleared panel key' }
        # F10 > Restart the game saves its picks from a second launcher. Play takes them, except for a row edited here.
        Select-Page $pGr.Index
        $before = [IO.File]::ReadAllText($Ini)
        $edited = $before.Replace('AntiLag=Off','AntiLag=On').Replace('Resolution=1080p','Resolution=1440p').Replace('UpscaleQuality=Quality','UpscaleQuality=Balanced')
        [IO.File]::WriteAllText($Ini, $edited, [Text.UTF8Encoding]::new($true))
        $boxes.UpscaleQuality.SelectedItem = @($boxes.UpscaleQuality.Items | Where-Object Tag -eq 'Performance')[0]
        # As when the window comes back, before the click on Play.
        Read-Form; Sync-FromRestart
        Invoke-TestPlay ''
        $reloaded = Load-Settings
        if ($reloaded.UpscaleQuality -ne 'Performance') { throw 'Play lost an edit made in this window' }
        if ($reloaded.AntiLag -ne 'On' -or $reloaded.Resolution -ne '1440p' -or (Get-Val $boxes.Resolution) -ne '1440p') {
            throw "Play put back picks from before the restart: Anti-Lag $($reloaded.AntiLag), Resolution $($reloaded.Resolution)"
        }
        # A pick set back after that is not undone when it is saved.
        $boxes.Resolution.SelectedItem = @($boxes.Resolution.Items | Where-Object Tag -eq '1080p')[0]
        Invoke-TestPlay ''
        if ((Load-Settings).Resolution -ne '1080p') { throw 'Saving undid a pick that was set back' }
        'PASS Play takes picks saved by a restart from F10 and keeps newer edits'
        'PASS panel shortcuts, override and reset'
        'PASS Startup screens keeps Intro=Play on reload'
        'PASS Play honors external switch edits, UI conflict priority, Tune input filtering and clearing'
    } finally {
        $env:LOCALAPPDATA = $originalLocal
        if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    return
}

$errors = $null
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Read-TitleInfo','Set-Title','Get-Hardware','Get-RamNotice','Get-GpuGeneration','Get-CpuLayout','Get-SeriesProfile','Get-Series','Save-Settings',
        'Get-LauncherParameterError','Show-LauncherQuotaError','TL'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

# A wildcard match can either miss the file or silently use a sibling install.
& {
    $versionNode = $ast.EndBlock.Statements | Where-Object {
        $_ -is [Management.Automation.Language.AssignmentStatementAst] -and $_.Left.Extent.Text -eq '$Version'
    }
    if (!$versionNode) { throw 'Missing launcher version check' }
    $fixture = Join-Path $env:TEMP ('jx-path-' + [guid]::NewGuid().ToString('N'))
    try {
        $Root = Join-Path $fixture 'Jaxe [12]'
        $script:Ini = Join-Path $Root 'jaxe.ini'
        [void][IO.Directory]::CreateDirectory($Root)
        [IO.File]::WriteAllText("$Root\version.txt", '2026.12.18.17')
        Save-Settings ([ordered]@{ FrameRate='40' })
        if ([IO.File]::ReadAllText($Ini).Trim() -ne 'FrameRate=40') { throw 'Missing first save' }
        $neighbor = Join-Path $fixture 'Jaxe 1'
        [void][IO.Directory]::CreateDirectory($neighbor)
        [IO.File]::WriteAllText("$neighbor\version.txt", '2026.12.09.1')
        [IO.File]::WriteAllText("$neighbor\jaxe.ini", 'FrameRate=30')
        . ([scriptblock]::Create($versionNode.Extent.Text))
        if ($Version -ne '2026.12.18.17') { throw "Read a different installation's version ($Version)" }
        Save-Settings ([ordered]@{ FrameRate='60' })
        if ([IO.File]::ReadAllText($Ini).Trim() -ne 'FrameRate=60' -or
            [IO.File]::ReadAllText("$neighbor\jaxe.ini") -ne 'FrameRate=30') { throw 'Wrong settings file updated' }
        $Root = $neighbor
        . ([scriptblock]::Create($versionNode.Extent.Text))
        if ($Version -ne '2026.12.09.2') { throw 'Lost legacy version correction' }
        'PASS version and settings isolated across neighboring installs'

        # A missing drive leaves Set-Content without its dynamic Encoding parameter.
        # Exercise the window callback without opening a dialog or starting the game.
        $handler = $ast.Find({param($n)
            $n -is [Management.Automation.Language.InvokeMemberExpressionAst] -and
            $n.Member.Value -eq 'Add_DispatcherUnhandledException'
        }, $true)
        $onError = $handler.Arguments[0].ScriptBlock.GetScriptBlock()
        function Show-Msg($text) { $script:dialog = $text }
        $script:Ini = 'MissingJaxeDrive:\private-folder\jaxe.ini'
        try { Save-Settings ([ordered]@{ FrameRate='30' }); throw 'Expected a binding failure' }
        catch [Management.Automation.ParameterBindingException] { $failure = $_ }
        $eventArgs = [pscustomobject]@{ Handled=$false; Exception=$failure.Exception }
        & $onError $null $eventArgs
        $file = "$Root\logs\launcher\last-error.txt"
        if (!$eventArgs.Handled -or $dialog -notmatch 'ZIP' -or ![IO.File]::Exists($file)) {
            throw 'Missing launcher recovery advice or diagnostic'
        }
        $line = $failure.InvocationInfo.ScriptLineNumber
        $details = [IO.File]::ReadAllText($file)
        if ($details -notmatch "window.*Set-Content.*Encoding.*line=$line\b" -or
            "$details $dialog" -match 'private-folder|FrameRate|Save-Settings|MissingJaxeDrive') {
            throw 'Missing binding details or exposed the failing script'
        }
        $script:i18n = @{Test=@{'msg.parameterError'='Localized advice'}}
        $s = @{Language='Test'}
        $wrapped = [Exception]::new('private-folder', $failure.Exception)
        $text = Get-LauncherParameterError $wrapped $null 'startup'
        if ($text -notmatch '^Localized advice' -or $text -notmatch 'startup.*Set-Content.*Encoding') {
            throw 'Lost localized startup advice or wrapped binding details'
        }
        # A modal WPF dialog can dispatch another failure before the first OK.
        $script:i18n.Test['msg.quotaError'] = 'Localized quota advice'
        $script:prompts = 0
        function Show-Msg($text) {
            $script:prompts++
            $script:dialog = $text
            if ($script:prompts -eq 1) {
                $script:firstLog = [IO.File]::ReadAllText($file)
                & $onError $null $eventArgs
            }
        }
        $native = [ComponentModel.Win32Exception]::new(1816, 'private-folder')
        try { [Runtime.ExceptionServices.ExceptionDispatchInfo]::Capture($native).Throw() }
        catch { $eventArgs.Exception = $_.Exception }
        $eventArgs.Handled = $false
        & $onError $null $eventArgs
        $eventArgs.Exception = [IO.IOException]::new('private-folder', 0x80070718)
        for ($i = 0; $i -lt 28; $i++) { & $onError $null $eventArgs }
        if ($prompts -ne 1 -or !$eventArgs.Handled) { throw "Expected one quota prompt, got $prompts" }
        if ($dialog -notmatch '^Localized quota advice' -or $dialog -notmatch '1816' -or
            $firstLog -notmatch '1816.*Win32Exception' -or $firstLog -notmatch 'ExceptionDispatchInfo.Throw' -or
            $firstLog -cne [IO.File]::ReadAllText($file) -or "$dialog $firstLog" -match 'private-folder|[A-Za-z]:\\') {
            throw 'Lost first quota diagnostic or exposed private details'
        }
        $eventArgs.Exception = [Exception]::new('unrelated 1816')
        & $onError $null $eventArgs
        if ($prompts -ne 2 -or $dialog -notmatch 'unrelated 1816') { throw 'Suppressed an unrelated failure' }
        # A read-only installation must still show the recovery message.
        $Root = "$neighbor\jaxe.ini"
        $script:quotaQuiet = @{ Elapsed = [TimeSpan]::FromMinutes(1) }
        $eventArgs.Exception = [IO.IOException]::new('private-folder', 0x80070718)
        & $onError $null $eventArgs
        if ($prompts -ne 3 -or $dialog -notmatch '^Localized quota advice' -or $dialog -match 'private-folder') {
            throw 'A later quota failure needs fresh advice even without a writable log'
        }
        'PASS quota burst, nested dispatch, safe diagnostic and later retry'
        $text = Get-LauncherParameterError ([ComponentModel.Win32Exception]::new(87)) $null 'window'
        if ($text -notmatch 'win32=87') { throw 'Lost invalid parameter with unavailable log directory' }
        $text = Get-LauncherParameterError ([IO.IOException]::new('private-folder', -2147024809)) $null 'window'
        if ($text -notmatch 'win32=87' -or $text -match 'private-folder') { throw 'Lost Windows IO error 87' }
        $eventArgs.Exception = [ArgumentException]::new('ordinary failure')
        & $onError $null $eventArgs
        if ($dialog -notmatch 'ordinary failure') { throw 'Hid an unrelated error' }
        'PASS parameter diagnostics, localization, unavailable log and ordinary error'
    } finally {
        if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jx-path-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$SeriesProfiles = 'RX 9000', 'RX 7000', 'RX 6000', 'Other'
function Get-CimInstance($ClassName) {
    if ($fault -eq $ClassName -or $fault -eq 'all') { throw 'Invalid namespace' }
    if ($fault -eq 'empty') { return }
    switch ($ClassName) {
        Win32_VideoController {
            [pscustomobject]@{ Name='AMD Radeon(TM) Graphics'; AdapterRAM=2GB }
            [pscustomobject]@{ Name='AMD Radeon RX 6700 XT'; AdapterRAM=4GB; DriverVersion='test' }
        }
        Win32_ComputerSystem { [pscustomobject]@{ TotalPhysicalMemory=32GB } }
        Win32_Processor { [pscustomobject]@{ Name='  Ryzen 5 5600  '; Manufacturer=' AuthenticAMD ' } }
    }
}
function Get-ChildItem { [pscustomobject]@{ PSPath='fixture' } }
function Get-ItemProperty { [pscustomobject]@{ DriverDesc='AMD Radeon RX 6700 XT'; 'HardwareInformation.qwMemorySize'=12GB } }
function Initialize-TitleData($id) { $script:initialized += $id }
$failures = @()
foreach ($fault in 'none','Win32_VideoController','Win32_ComputerSystem','Win32_Processor','all','empty') {
    try {
        $hw = Get-Hardware
        $expected = if ($hw.Gpu) { 'RX 6000' } else { 'RX 7000' }
        if ((Get-SeriesProfile $hw @{Profile='RX 7000'}) -ne $expected) { throw 'Wrong detected or manual profile' }
        if (!$hw -or $hw.Threads -lt 1) { throw 'No hardware result' }
        if ($fault -in 'Win32_VideoController','all','empty') {
            if ($hw.Gpu -or $hw.IsAMD -or $hw.Gen -ne 'Other' -or $hw.VramGB -or $hw.VideoControllers.Count) { throw 'Expected unknown GPU' }
        } elseif ($hw.Gen -ne 'RDNA2' -or $hw.VramGB -ne 12 -or $hw.VideoControllers.Count -ne 2) { throw 'Adapter or registry VRAM changed' }
        if ($fault -in 'Win32_ComputerSystem','all','empty') {
            if ($hw.RamGB) { throw 'Unexpected RAM' }
        } elseif ($hw.RamGB -ne 32) { throw 'Lost RAM result' }
        if ($fault -in 'Win32_Processor','all','empty') {
            if ($hw.Cpu -or $hw.CpuVendor -or $hw.CpuLayout) { throw 'Unexpected CPU' }
        } elseif ($hw.Cpu -ne 'Ryzen 5 5600' -or $hw.CpuVendor -ne 'AuthenticAMD') { throw 'Lost CPU result' }
    } catch { $failures += "$fault failed. $_" }
}

function Test-Path { return $true }
function Get-Content {
    if ($empty) { return }
    if ($removed) { throw [IO.IOException]::new('The device does not exist') }
    '<Executable Name="game.exe"/><TitleId>abc123</TitleId>'
}
$script:initialized = @()
foreach ($dir in 'MissingJaxeDrive:\game', $PSScriptRoot) {
    try {
        $removed = $true
        if ((Set-Title $dir) -or $initialized.Count) { throw 'Initialized a missing title' }
    } catch { $failures += "Unavailable folder raised $_" }
}
$removed = $false
$empty = $true
if (Set-Title $PSScriptRoot) { throw 'Accepted an empty configuration' }
$empty = $false
if (!(Set-Title $PSScriptRoot) -or $GameExeName -ne 'game.exe' -or $TitleId -cne 'ABC123' -or $initialized.Count -ne 1) {
    throw 'Valid folder did not recover'
}
$source = $ast.Extent.Text
if ($source -match '(?m)^(?:(?:lbl|help)\.Coop|sw\.JAXE_COOP|g\.Co-op menu)\|' -or
    $source -match "@\('F6', 'Co-op|@\('JAXE_COOP'" -or $source -notmatch "@\('F7', 'FasterMP") {
    $failures += 'Obsolete LAN guide or missing FasterMP shortcut'
}
if ([regex]::Matches($source, '(?m)^g\.FasterMP server browser \(when enabled\)\|').Count -ne 10 -or
    $source -match 'System > Multiplayer|Multiplayer needs System > Mods|Needs System > Mods On') {
    $failures += 'Missing translation or stale multiplayer instructions'
}
foreach ($line in ($source -split '\r?\n')) {
    if ($line -match '^(?:msg\.(?:softwareAdapter|shaderFolder|d3dRuntime|unsupportedBuild|commitLimit|parameterError)|g\.FasterMP[^|]*|ui\.folderMissing|sw\.JAXE_FIRST_PERSON)\|(.*)$') {
        [void][regex]::Unescape($Matches[1])
    }
}
if (!$source.Contains('$e.Remove(''JAXE_COOP'')')) { throw 'Legacy override no longer filtered' }
if ($failures.Count) { throw ($failures -join [Environment]::NewLine) }
'PASS hardware fallbacks, hybrid adapter, lost storage, folder recovery and multiplayer guidance'
