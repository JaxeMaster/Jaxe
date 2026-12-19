# Run in a fresh Windows PowerShell -STA process. The real WPF controls stay off screen.
$ErrorActionPreference = 'Stop'
$fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Ui($ok, $case) { if (!$ok) { throw $case } }
function Wait-Ui([scriptblock]$until) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (!(& $until)) {
        if ($watch.Elapsed.TotalSeconds -gt 10) { throw "Timed out waiting for $until" }
        $script:uiWin.Dispatcher.Invoke([Action]{}, [Windows.Threading.DispatcherPriority]::SystemIdle)
        Start-Sleep -Milliseconds 10
    }
}
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English")
    [IO.File]::WriteAllText("$fixture\mods\example.asi", 'mod')
    [IO.File]::WriteAllText("$fixture\bin\scripts\example.luau", 'script')
    [IO.File]::WriteAllText("$fixture\jaxe\cache\example.bin", 'cache')
    [IO.File]::WriteAllText("$fixture\RELEASE.md", 'Sample release')
    [IO.File]::WriteAllText("$fixture\logs\run-20260101-120000.log.err", '2026-01-01T12:00:00Z INFO jaxe_gpu::host 72 fps, test, 8000 draws/frame')
    # Trim before Show(), skip desktop integration, and let failures reach the test.
    $source = [IO.File]::ReadAllText("$PSScriptRoot\..\release\jaxe.ps1")
    $source = $source.Substring(0, $source.IndexOf('$script:uiWin.Show()'))
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    $source = $source.Remove($handler, $source.IndexOf('$script:ready = $true', $handler) - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
    $source = $source.Replace('try { Update-GameRunning } catch { }', '')
    $source += "`n} catch { throw }"
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $script:padTimer.Stop()
    $script:nrAutoPrompted = $true
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    foreach ($lang in $LangShow.Keys) {
        $s.Language = $lang
        foreach ($key in 'help.Compile','help.CompileThreads','tooldesc.Compile Shaders','tooldesc.Fix Shaders') {
            Assert-Ui ($script:i18n[$lang][$key] -and (T $key) -eq $script:i18n[$lang][$key]) "Missing $key in $lang"
        }
        if ($lang -eq 'English') { continue } # Dialog defaults are inline.
        foreach ($key in 'msg.shaderReady','msg.shaderEmpty','msg.shaderOffer','msg.shaderReset') {
            Assert-Ui (TL $key '') "Missing $key in $lang"
        }
        Assert-Ui (((TL 'msg.shaderReset' '') -f 'test-folder') -match 'test-folder') "Missing cache path in $lang"
    }
    $s.Language = 'English'
    Assert-Ui ($choices.Count -gt 100 -and !$boxes.Count) 'All settings must be registered before their controls are built'
    Assert-Ui ($s.StreamBudget -eq '4321 MB') 'Custom memory budget was lost'
    $s.D_exposure = '0.0'
    Save-ProfileSlot 1
    $s.D_exposure = 'Profile'
    Restore-ProfileSlot 1
    Assert-Ui ($s.D_exposure -eq '0.0' -and !$boxes.Count -and $script:uiRows.D_exposure.Changed) 'Restore and badge before visiting Detail'

    Update-GlobalSearch 'Upscale quality'
    Assert-Ui ($boxes.UpscaleQuality -and !$boxes.UpscaleQuality.IsEnabled -and $boxes.Count -lt $choices.Count) 'Search must build only matching rows and respect dependencies'
    Stop-GlobalSearch $true
    Select-Page $pGr.Index
    $boxes.Upscaler.SelectedIndex = 2
    Assert-Ui ($s.Upscaler -eq 'FSR' -and $boxes.UpscaleQuality.IsEnabled) 'Update dependent setting'
    Initialize-SettingRow $script:uiRows.FrameGen
    $boxes.FrameGen.SelectedIndex = 5
    Assert-Ui (!$boxes.AmdNrFgMode -and $s.AmdNrFgMode -eq 'XeFG 3x') 'Linked value on a hidden row'
    Select-Page $pFg.Index
    Assert-Ui ((Get-Val $boxes.AmdNrFgMode) -eq 'XeFG 3x') 'Linked value on first display'
    $boxes.AmdNrFgMode.SelectedIndex = 3
    Assert-Ui ((Get-Val $boxes.FrameGen) -eq 'XeSS 4x (OptiScaler)') 'Reverse frame generation link'

    Select-Page $pDe.Index
    Assert-Ui ((Get-Val $boxes.D_exposure) -eq '0.0') 'First display must use restored value'
    foreach ($i in 1..8) { $boxes.D_exposure.Value = $i }
    $lighting = $script:fixRows | Where-Object { $_.Fix.K -eq 'radeonLighting' }
    Assert-Ui ($lighting.State.Label.Text -eq 'Not applied') 'Lighting must start off'
    $xt.Text = 'JAXE_RADEON_LIGHTING=1'
    Assert-Ui ($script:editTimer.IsEnabled -and $s.Extra -eq $xt.Text -and $s.D_exposure -eq $script:uiRows.D_exposure.Steps[8]) 'Continuous edits must update settings immediately'
    Wait-Ui { !$script:editTimer.IsEnabled -and !$script:uiReads.Count }
    Assert-Ui ($script:uiRows.Extra.Changed -and $script:modFiles.Dll -eq 1 -and $script:modFiles.Luau -eq 1 -and $script:modFiles.Bytes -eq 5) 'Deferred status and counts'
    Assert-Ui ($lighting.State.Label.Text -eq 'Applied') 'Deferred fix state'
    $xt.Text = ''
    Wait-Ui { !$script:editTimer.IsEnabled }
    Assert-Ui ($lighting.State.Label.Text -eq 'Not applied') 'Clear fix with advanced switches'
    Update-LastSession
    Update-LastSession
    Set-LogView 'release'
    Set-LogView 'mods'
    $modsFirst = $script:uiLogDoc.Children[0]
    Wait-Ui { !$script:uiReads.Count }
    Assert-Ui ($script:relText -match 'Sample release' -and $script:uiLogDoc.Children[0] -eq $modsFirst) 'Late release notes must not replace the current page'
    Assert-Ui ($uiLsCard.Child.Children[1].Children[1].Text -eq '72 fps') 'Read session off the UI thread'

    $s.Language = $LangRu
    $s.AutoHideHelp = 'On'
    Apply-Language
    Start-SettingsWarmup
    Wait-Ui { !$script:rowTimer.IsEnabled -and !$script:uiReads.Count }
    Assert-Ui ($boxes.Count -eq $choices.Count) 'Idle settings preparation'
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -eq (T 'lbl.ModMenu')) 'Language on later rows'
    Assert-Ui ($script:uiRows.ModMenu.Border.ToolTip) 'Hidden help on later rows'
    Assert-Ui ($help.ModMenu -match 'F5' -and $help.ModMenu -notmatch 'Insert|F4') 'Translated VISE default'
    [void][IO.Directory]::CreateDirectory("$Bin\plugins")
    $menuFile = "$Bin\plugins\vise-menu-settings.json"
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":119}}')
    Update-ViseMenuLabel
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'F8' -and $help.ModMenu -match 'F8') 'Saved VISE key on the Mods row and in help'
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":45}}')
    Apply-Language
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'Insert' -and $help.ModMenu -match 'Insert') 'Saved Insert after language change'
    foreach ($pg in $script:uiPages) {
        if (!$pg.Settings) { continue }
        Select-Page $pg.Index
        foreach ($sec in $pg.Sections) {
            Assert-Ui ($sec.Rows.Children.Count -eq $sec.Items.Count) "Duplicate or missing row on $($pg.Key)"
            foreach ($r in $sec.Items) { Assert-Ui ($sec.Rows.Children[$r.Index].Tag -eq $r.Key) "Out-of-order $($r.Key)" }
        }
    }
    Read-Form
    Assert-Ui ($s.StreamBudget -eq '4321 MB' -and $s.Language -eq $LangRu) 'Settings changed while opening pages'
    $ok = Invoke-Background { $true } @() 5 -DelayBusy
    Assert-Ui ($ok -and !$script:bgBusy -and $uiBusy.Visibility -eq 'Collapsed') 'Local checks must release the launcher'
    Assert-Ui ((Get-NeuralDigest "$fixture\RELEASE.md") -eq (Get-Sha256 "$fixture\RELEASE.md")) 'Background package digest'
    [void][IO.Directory]::CreateDirectory("$AmdNrDir\dlssnr-amd")
    [IO.File]::WriteAllText("$AmdNrDir\dlssnr-amd\test.bin", 'sample')
    $worker = (Get-Command Sync-NeuralFiles).ScriptBlock
    $sync = Invoke-Background $worker @($AmdNrDir, $Bin) 5 -DelayBusy
    Assert-Ui ($sync -and !$sync.Retry.Count -and [IO.File]::Exists("$Bin\dlssnr-amd\test.bin")) 'Background model deployment'
    $sync = Invoke-Background $worker @($AmdNrDir, $Bin) 5 -DelayBusy
    Assert-Ui ($sync.Hits -eq 1) 'Verified model cached on repeat Play'
    function Get-CimInstance { [pscustomobject]@{ PNPDeviceID = $script:deviceId } }
    foreach ($id in 'USB\VID_054C&PID_0CE6','HID\VID&0002054C_PID&0DF2','USB\VID_054C&PID_1234') {
        $script:deviceId = $id
        Assert-Ui ((Test-DualSense) -eq ($id -notmatch '1234')) 'USB and Bluetooth controller selection'
    }
    $ReportUrl = ''
    Assert-Ui ((Send-Report 'feedback' 'Offline test' $false).Error -eq 'off') 'Disabled reports must stay offline'
    # Capture the uploaded session without touching a network endpoint.
    [IO.File]::WriteAllText("$Root\logs\settings-20260101-120000.txt", 'paired settings')
    [IO.File]::WriteAllText("$Root\logs\run-20260101-120001.log.err", 'later session')
    $script:deferredCrash = @{Path="$Root\logs\run-20260101-120000.log.err"}
    $script:crashExitSummary = 'test exit'
    $script:crashWithoutLogs = $true
    function Invoke-ReportUpload($kind, $message, $withLogs, $session, $exitSummary, $withoutLogs) {
        if ($kind -ne 'crash' -or $exitSummary -ne 'test exit' -or !$withoutLogs -or !$session.Path) { throw 'Lost crash context' }
        New-LogBundle -Session $session
    }
    $archive = Send-Report 'crash'
    Assert-Ui ($archive -and [IO.File]::Exists($archive)) 'Background log export'
    try {
        $zip = [IO.Compression.ZipFile]::OpenRead($archive)
        try {
            Assert-Ui ($zip.Entries.Name -contains 'settings-20260101-120000.txt' -and
                $zip.Entries.Name -contains 'run-20260101-120000.log.err' -and
                $zip.Entries.Name -notcontains 'run-20260101-120001.log.err' -and
                $zip.Entries.Name -notcontains 'current.jaxe.ini') 'Only logs and settings from the deferred session'
        } finally { $zip.Dispose() }
    } finally { Remove-Item -LiteralPath $archive -Force }
    'WPF startup, settings, search, profiles, asynchronous reads and navigation passed'
} finally {
    $env:LOCALAPPDATA = $originalLocal
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
}
