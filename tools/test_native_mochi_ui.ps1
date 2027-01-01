# Run in a fresh Windows PowerShell -STA process. The real WPF controls stay off screen.
$ErrorActionPreference = 'Stop'
$fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Ui($ok, $case) { if (!$ok) { throw $case } }
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English")
    # Trim before Show(), skip desktop integration, and let failures reach the test.
    $source = & "$PSScriptRoot\Export-Launcher.ps1"
    $source = $source.Replace("Start-Process -FilePath 'https://github.com/versodv/", "Test-SetupLink -FilePath 'https://github.com/versodv/")
    function Test-SetupLink($FilePath) { $script:setupPage = $FilePath }
    # The hide-on-play callback restores the window inline before startup.
    $startup = [regex]::Match($source, '(?m)^\$script:uiWin\.Show\(\)\r?$')
    if (!$startup.Success) { throw 'Missing launcher startup Show call' }
    $source = $source.Substring(0, $startup.Index)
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
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    foreach ($lang in $LangShow.Keys) {
        Initialize-LauncherLanguage $lang
        $s.Language = $lang
        if ($lang -ne 'English') {
            foreach ($id in 'help.NativeAnr','msg.anrUnavailable','opt.ANR SR (Experimental)','opt.ANR RR (Experimental)','opt.ANR 6x (Native)','btn.updateFg','help.NoExcuseFg','msg.fgDownload','msg.fgUnavailable','msg.fgDownloadFailed','msg.fgShaders') {
                Assert-Ui ($script:i18n[$lang][$id]) "Missing $id in $lang"
            }
            Assert-Ui (($script:i18n[$lang]['msg.fgDownload'] -f 'v8.7.6',17) -match 'v8.7.6.*17') "Download prompt in $lang"
            Assert-Ui ($script:i18n[$lang]['opt.FSR 4.1.2 Lite (Experimental)']) "Missing Lite translation in $lang"
            Assert-Ui ($script:i18n[$lang]['opt.DittoSR (Experimental)'] -and $script:i18n[$lang]['help.DittoSR'] -match 'DittoSR' -and
                $script:i18n[$lang]['msg.dittoUnavailable'] -match 'DittoSR') "Missing DittoSR guidance in $lang"
        }
        foreach ($key in 'nr.native','nr.nativePreset','page.Neural.sub','help.AmdNrQuickNr') {
            Assert-Ui ($script:i18n[$lang][$key] -and (T $key) -eq $script:i18n[$lang][$key]) "Missing $key in $lang"
        }
    }
    $s.Language = 'English'
    Update-GlobalSearch 'noexcuse'
    Assert-Ui ($script:uiRows.Upscaler.Border.Visibility -eq 'Visible') 'Find NoExcuse-SR'
    Stop-GlobalSearch $true
    Update-GlobalSearch 'dittosr'
    Assert-Ui ($script:uiRows.Upscaler.Border.Visibility -eq 'Visible') 'Find DittoSR by name'
    Stop-GlobalSearch $true
    Select-Page $pGr.Index
    $lite = [array]::IndexOf($choices.Upscaler, 'FSR 4.1.2 Lite (Experimental)')
    Assert-Ui ($lite -ge 0) 'Missing Lite option'
    $boxes.Upscaler.SelectedIndex = $lite
    Assert-Ui ($s.Upscaler -eq $choices.Upscaler[$lite] -and !$boxes.FsrVersion.IsEnabled -and $boxes.UpscaleQuality.IsEnabled) 'Lite controls'
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'Off')
    Assert-Ui ($boxes.FsrVersion.IsEnabled -and $s.Upscaler -eq 'Off') 'Leave Lite'
    $dittoIndex = [array]::IndexOf($choices.Upscaler, 'DittoSR (Experimental)')
    Assert-Ui ($dittoIndex -ge 0) 'Missing DittoSR option'
    $boxes.Taa.SelectedIndex = [array]::IndexOf($choices.Taa, 'Off')
    $boxes.Upscaler.SelectedIndex = $dittoIndex
    Assert-Ui ($script:uiRows.Upscaler.Hint.Text -match '0\.7\.1') 'Show required DittoSR version'
    Assert-Ui ($s.Upscaler -eq $choices.Upscaler[$dittoIndex] -and $s.Taa -eq 'Default' -and
        !$boxes.FsrVersion.IsEnabled -and $boxes.UpscaleQuality.IsEnabled) 'DittoSR controls'
    Read-Form
    Save-Settings $s
    $loaded = Load-Settings
    Assert-Ui ((Get-Launch $hw $loaded).Opti.Mode -eq 'dittosr') 'Saved DittoSR selection reaches launch'
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'Off')
    Assert-Ui ($boxes.FsrVersion.IsEnabled -and $s.Upscaler -eq 'Off' -and
        $script:uiRows.Upscaler.Hint.Text -notmatch '0\.7\.1') 'Leave DittoSR'
    'DittoSR search, translations, controls and saved launch selection passed'
    Update-GlobalSearch 'anr'
    Assert-Ui ($script:uiRows.Upscaler.Border.Visibility -eq 'Visible') 'Find native ANR'
    Stop-GlobalSearch $true
    Select-Page $pGr.Index
    foreach ($mode in 'SR','RR') {
        $boxes.Taa.SelectedIndex = [array]::IndexOf($choices.Taa, 'Off')
        $index = [array]::IndexOf($choices.Upscaler, "ANR $mode (Experimental)")
        Assert-Ui ($index -ge 0) "Missing native ANR $mode"
        $boxes.Upscaler.SelectedIndex = $index
        Assert-Ui ($s.Taa -eq 'Default' -and !$boxes.FsrVersion.IsEnabled -and
            $boxes.UpscaleQuality.IsEnabled -and $script:uiRows.Upscaler.Hint.Text -match '0\.2\.1') "ANR $mode controls"
        Assert-Ui ($script:uiRows.Upscaler.AnrLink.Visibility -eq 'Visible' -and
            $script:uiRows.Upscaler.Hint.TextWrapping -eq 'Wrap') 'SDK link beside upscaler'
        foreach ($n in 2..6) {
            $fg = [array]::IndexOf($choices.FrameGen, "ANR ${n}x (Native)")
            Assert-Ui ($fg -ge 0) "Missing native ANR FG $n"
            $boxes.FrameGen.SelectedIndex = $fg
            Assert-Ui ($script:uiRows.FrameGen.AnrLink.Visibility -eq 'Visible' -and
                $script:uiRows.FrameGen.Hint.TextWrapping -eq 'Wrap') 'SDK link beside native FG'
            Read-Form
            Save-Settings $s
            $launch = Get-Launch $hw (Load-Settings)
            Assert-Ui ($launch.Env.JAXE_ANR -eq $mode -and $launch.Env.JAXE_UPSCALER -eq 'fsr' -and
                $launch.Game.fsr_version -eq '3.1' -and $launch.Game.frame_gen -eq 'default' -and
                $launch.Env.JAXE_FRAME_GENERATOR -eq 'anr' -and $launch.Env.JAXE_FRAME_GENERATION -eq "${n}x" -and
                !$launch.Opti -and !$launch.AmdNr) "Saved ANR $mode with FG $n"
        }
    }
    $boxes.FrameGen.SelectedIndex = 0
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'Off')
    Assert-Ui ($boxes.FsrVersion.IsEnabled -and !(Get-Launch $hw $s).Env.JAXE_ANR) 'Leave native ANR'
    Assert-Ui ($script:uiRows.Upscaler.AnrLink.Visibility -eq 'Collapsed' -and
        $script:uiRows.FrameGen.AnrLink.Visibility -eq 'Collapsed') 'Hide SDK links after leaving ANR'
    'Native ANR controls, translations, SR and RR with all five saved frame counts passed'
    foreach ($lang in $LangShow.Keys) {
        foreach ($k in 'help.NoExcuseMode','lbl.NoExcuseMode','btn.getNoExcuse','help.Fp8Exact','msg.noExcuseUnavailable') {
            Assert-Ui ($script:i18n[$lang][$k] -or $lang -eq 'English') "Missing $k in $lang"
        }
    }
    $hw.Gpu = 'AMD Radeon RX 7600'
    $int8 = [array]::IndexOf($choices.Upscaler, 'FSR 4 INT8 Exact (RX 6000/7000)')
    Assert-Ui ($int8 -ge 0 -and !$script:uiRows.NativeFsrExact) 'Exact belongs only in Upscaler'
    $boxes.Taa.SelectedIndex = [array]::IndexOf($choices.Taa, 'Off')
    $boxes.Upscaler.SelectedIndex = $int8
    Read-Form
    Save-Settings $s
    $loaded = Load-Settings
    $pick = Get-Launch $hw $loaded
    Assert-Ui ($loaded.Upscaler -eq $choices.Upscaler[$int8] -and $loaded.Taa -eq 'Default' -and
        !$boxes.FsrVersion.IsEnabled -and $script:uiRows.Upscaler.Hint.Text -match 'INT8' -and
        $pick.Game.fsr_version -eq '4.1' -and !$pick.Opti) 'Saved INT8 selection reaches native FSR 4'
    $nx = [array]::IndexOf($choices.Upscaler, 'NoExcuse-SR')
    $fp = [array]::IndexOf($choices.Upscaler, 'FSR 4 FP8 Exact (RX 9000)')
    Assert-Ui ($nx -ge 0 -and $fp -ge 0) 'Missing Radeon choices'
    $boxes.Upscaler.SelectedIndex = $nx
    & {
        $script:getNoExcuseButton.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
        Assert-Ui ($script:setupPage -ceq 'https://github.com/versodv/NoExcuse-Launcher/releases/latest' -and
            [IO.Directory]::Exists("$fixture\bin\OptiScaler\custom") -and ![IO.File]::Exists("$fixture\bin\winmm.dll")) 'Prepare the official plugin target without installing a proxy'
        Assert-Ui ($script:uiRows.NoExcuseMode.Hint.Text -match 'FSR4- Lite') 'Show model names next to the mode choices'
    }
    Assert-Ui ($script:uiRows.NoExcuseMode.Border.Visibility -eq 'Visible' -and
        $script:getNoExcuseButton.Visibility -eq 'Visible' -and !$boxes.FsrVersion.IsEnabled) 'Show NoExcuse-SR setup'
    $boxes.NoExcuseMode.SelectedIndex = 2
    Read-Form
    Save-Settings $s
    $loaded = Load-Settings
    $pick = Get-Launch $hw $loaded
    Assert-Ui ($pick.Opti.Mode -eq 'noexcuse' -and $pick.Opti.SrMode -eq 2) 'Performance reaches NoExcuse-SR'
    $boxes.Upscaler.SelectedIndex = $fp
    Assert-Ui ($script:uiRows.NoExcuseMode.Border.Visibility -eq 'Collapsed' -and
        $script:uiRows.Upscaler.Hint.Text -match 'RX 9000' -and !$boxes.FsrVersion.IsEnabled) 'FP8 controls'
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'FSR')
    Assert-Ui ($boxes.FsrVersion.IsEnabled -and
        $script:uiRows.NoExcuseMode.Border.Visibility -eq 'Collapsed') 'Regular FSR restored'
    'Radeon upscaler UI and persistence passed'
    Update-GlobalSearch 'noexcuse fg'
    Assert-Ui ($script:uiRows.FrameGen.Border.Visibility -eq 'Visible') 'Find NoExcuse-FG'
    Stop-GlobalSearch $true
    Select-Page $pFg.Index
    $fgIndex = [array]::IndexOf($choices.FrameGen, 'NoExcuse-FG (OptiScaler)')
    Assert-Ui ($fgIndex -ge 0) 'Missing NoExcuse-FG option'
    $script:fgRequests = 0
    $savedFgFetch = $FgFetch
    $FgFetch = {
        param($url)
        if ($url -cne 'https://api.github.com/repos/versodv/NoExcuse-FG/releases/latest') { throw 'Unexpected download' }
        $name = 'optiscaler-plugin-noexcuse-fg-v8.7.6.zip'
        $asset = @{name=$name; digest="sha256:$('b'*64)"; state='uploaded'; size=17MB
            browser_download_url="https://github.com/versodv/NoExcuse-FG/releases/download/v8.7.6/$name"}
        $data = @{tag_name='v8.7.6'; assets=@($asset); draft=$false; prerelease=$false} | ConvertTo-Json -Depth 4
        [pscustomobject]@{Bytes=[Text.Encoding]::UTF8.GetBytes($data)}
    }
    function Show-Msg($text,$buttons,$icon,[switch]$DefaultNo) {
        if ($text -match 'v8\.7\.6.*17' -and $buttons -eq 'YesNo' -and $DefaultNo) { $script:fgRequests++ }
        'No'
    }
    $boxes.FrameGen.SelectedIndex = $fgIndex
    Read-Form
    Save-Settings $s
    $loaded = Load-Settings
    Assert-Ui ($script:fgRequests -eq 1 -and $script:fgUpdate.Visibility -eq 'Visible' -and
        $script:uiRows.FrameGen.Hint.Text -match 'Home' -and $script:uiRows.FrameGen.Hint.TextWrapping -eq 'Wrap' -and
        $loaded.AmdNrFgMode -eq 'Off' -and
        (Get-Launch $hw $loaded).Opti.Mode -eq 'noexcuse-fg') 'NoExcuse-FG selection, download and persistence'
    $script:fgUpdate.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    $boxes.FrameGen.SelectedIndex = 0
    $FgFetch = $savedFgFetch
    function Show-Msg { throw "Unexpected message $args" }
    Assert-Ui ($script:fgRequests -eq 2 -and $script:fgUpdate.Visibility -eq 'Collapsed' -and
        $s.FrameGen -eq 'Off') 'Retry download or return to Off'
    'NoExcuse-FG dropdown, download and opt-out passed'
    $script:nrAutoPrompted = $false
    Select-Page $pNr.Index
    Assert-Ui ($boxes.AmdNrQuickNr.Items.Count -eq 3 -and $nrStatusCard.Visibility -eq 'Collapsed') 'Off only shows the backend'
    $boxes.AmdNrQuickNr.SelectedIndex = 2
    Assert-Ui ($s.AmdNrQuickNr -eq 'Native Mochi' -and $script:uiRows.AmdNrQuickPreset.Border.Visibility -eq 'Visible') 'Native preset visible'
    Assert-Ui ($nrStatusCard.Visibility -eq 'Collapsed' -and $script:uiRows.AmdNrRuntime.Border.Visibility -eq 'Collapsed') 'No proxy controls for Native'
    Assert-Ui (@($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' }).Count -eq 2) 'Only two Native rows'
    Assert-Ui ($help.AmdNrQuickPreset -eq (T 'nr.nativePreset')) 'Native preset help'
    $boxes.AmdNrQuickPreset.SelectedIndex = 3
    $visible = @($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' })
    Assert-Ui ($visible.Count -eq 5 -and $visible.Key -contains 'AmdNrInterleave') 'Only three applicable settings in Custom'
    Assert-Ui ($boxes.AmdNrInterleave.Items[2].Visibility -eq 'Collapsed') 'No proxy-only Adaptive option'
    Update-GlobalSearch 'dlss 5'
    Assert-Ui ($script:uiRows.AmdNrQuickNr.Border.Visibility -eq 'Visible') 'Find Native Mochi by model name'
    Stop-GlobalSearch $true
    $boxes.AmdNrQuickPreset.SelectedIndex = 1
    $boxes.AmdNrWorkingScale.SelectedIndex = 5
    Show-Tier
    Assert-Ui ($script:uiRows.AmdNrWorkingScale.Dot.Visibility -eq 'Collapsed') 'Ignore inactive custom changes on sidebar'
    $boxes.AmdNrQuickNr.SelectedIndex = 0
    Assert-Ui (@($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' }).Count -eq 1) 'Off shows one row'
    Assert-Ui ($boxes.AmdNrInterleave.Items[2].Visibility -eq 'Visible') 'Legacy options restored'
    Assert-Ui (!$script:nrAutoPrompted -and $script:uiRows.AmdNrQuickPreset.Border.Visibility -eq 'Collapsed') 'No unwanted download or preset'
    [void][IO.Directory]::CreateDirectory($AmdNrDir)
    foreach ($file in 'OptiScaler.dll','OptiScaler.ini') { [IO.File]::WriteAllText("$AmdNrDir\$file", 'test') }
    [IO.File]::WriteAllText("$AmdNrDir\amdnr-version.txt", '0.3.5.8.30')
    $boxes.AmdNrQuickNr.SelectedIndex = 1
    Update-AmdNrStatusCard
    Assert-Ui ($nrStatusCard.Visibility -eq 'Visible' -and $s.AmdNrQuickNr -eq 'On') 'Existing AMD-NR path still available'
    Assert-Ui ($script:nrChipSuite.Label.Text.Contains('0.3.5.8.30') -and $script:nrDlSuiteBtn.Label.Text.Contains($AmdNrVer)) 'Separate installed and available versions'
    # A saved Off / one-pass configuration can still launch Auto x3 through Quick setup.
    $boxes.AmdNrQuickPreset.SelectedIndex = 0
    Assert-Ui ((Get-Val $boxes.AmdNrRuntime) -eq 'Auto' -and $boxes.AmdNrRuntime.IsEnabled) 'Quick setup must show the selectable Auto runtime'
    Assert-Ui ($boxes.AmdNrRuntime.Items[0].Visibility -eq 'Collapsed') 'Quick setup cannot use the Off runtime'
    Assert-Ui ($boxes.AmdNrEnabled.IsChecked -and !$boxes.AmdNrEnabled.IsEnabled) 'Quick setup requires the suite'
    Assert-Ui ($nrManagedHint.Text -and $nrManagedHint.Visibility -eq 'Visible') 'Explain preset ownership and overlay edits'
    Update-GlobalSearch 'XeFG frame pacing'
    Assert-Ui ($boxes.AmdNrFgPacing -and !$boxes.AmdNrFgPacing.IsEnabled -and (Get-Val $boxes.AmdNrFgPacing) -eq 'Smooth (Extra pacing)') 'Search builds the pacing control with the active preset'
    Stop-GlobalSearch $true
    Select-Page $pFg.Index
    foreach ($preset in 0,1,2) {
        $boxes.AmdNrQuickPreset.SelectedIndex = $preset
        $expected = Resolve-AmdNrQuick $s $hw
        foreach ($k in 'AmdNrPasses','AmdNrPlacement','AmdNrWorkingScale','AmdNrInterleave','AmdNrFastMode','AmdNrFgPacing') {
            Assert-Ui (!$boxes[$k].IsEnabled -and (Get-Val $boxes[$k]) -eq $expected[$k]) "$k must follow $($s.AmdNrQuickPreset)"
        }
        Read-Form
        Assert-Ui ($s.AmdNrRuntime -eq 'Off' -and $s.AmdNrEnabled -eq 'Off' -and $s.AmdNrPasses -eq '1' -and $s.AmdNrWorkingScale -eq '50%') 'Keep manual values when saving'
    }
    Save-Settings $s
    $saved = Load-Settings
    Assert-Ui ($saved.AmdNrRuntime -eq 'Off' -and $saved.AmdNrQuickPreset -eq 'Low latency' -and $saved.AmdNrWorkingScale -eq '50%') 'Reload the preset without saving its overrides'
    $boxes.AmdNrQuickPreset.SelectedIndex = 3
    Assert-Ui ($boxes.AmdNrWorkingScale.IsEnabled -and (Get-Val $boxes.AmdNrWorkingScale) -eq '50%' -and $boxes.AmdNrFgPacing.IsEnabled) 'Custom restores editable settings on both pages'
    $boxes.AmdNrPasses.SelectedIndex = 2
    $boxes.AmdNrRuntime.SelectedIndex = 4
    $boxes.AmdNrQuickPreset.SelectedIndex = 1
    Read-Form
    Assert-Ui ($s.AmdNrPasses -eq '3' -and (Get-Val $boxes.AmdNrPasses) -eq '2' -and $s.AmdNrRuntime -eq 'Daniel NeuralHub') 'Presets leave the chosen backend and custom pass count intact'
    $boxes.AmdNrQuickPreset.SelectedIndex = 3
    Assert-Ui ((Get-Val $boxes.AmdNrPasses) -eq '3') 'Return to the edited pass count'
    $boxes.AmdNrRuntime.SelectedIndex = 1
    $boxes.AmdNrQuickNr.SelectedIndex = 0
    Assert-Ui ($s.AmdNrRuntime -eq 'Off') 'Explicit Off clears the manual runtime'
    Assert-Ui ($boxes.AmdNrRuntime.Items[0].Visibility -eq 'Visible' -and !$boxes.AmdNrEnabled.IsChecked -and $boxes.AmdNrEnabled.IsEnabled) 'Off restores the manual suite controls'
    foreach ($lang in $LangShow.Keys) {
        Assert-Ui ($script:i18n[$lang]['nr.managed'] -and (($script:i18n[$lang]['nr.managed'] -f 'test') -match 'test')) "Missing preset guidance in $lang"
    }
    'Native Mochi selection, presets, search and AMD-NR compatibility passed'
} finally {
    $env:LOCALAPPDATA = $originalLocal
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}
