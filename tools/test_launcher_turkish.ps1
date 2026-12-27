# Exercise live switching, persisted language and lazy page construction in fresh STA processes.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Mode, [string]$ProfilePath)
$ErrorActionPreference = 'Stop'
if (!$Mode) {
    $hostPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $saved = [IO.Path]::GetTempFileName()
    try {
        foreach ($case in 'upgrade','restart','clean') {
            & $hostPath -NoProfile -STA -File $PSCommandPath -Launcher $Launcher -Mode $case -ProfilePath $saved
            if ($LASTEXITCODE) { throw "Turkish UI failed for $case" }
        }
    } finally { [IO.File]::Delete($saved) }
    return
}
$fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Ui($ok, $case) { if (!$ok) { throw $case } }
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    if ($Mode -eq 'upgrade') {
        [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nAddSpotify=On`nLanguage=English`nDiscordPresence=Off")
    } elseif ($Mode -eq 'restart') {
        [IO.File]::Copy($ProfilePath, "$fixture\jaxe.ini")
    }
    # Keep dialogs off screen and exclude desktop integration, hardware detection and Discord IPC.
    Add-Type -TypeDefinition 'namespace jaxeLauncher { public static class DiscordPresence {} }'
    $source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
    # The hide-while-playing handler also calls Show(). Stop at the startup call.
    $source = $source.Substring(0, $source.IndexOf("`n" + '$script:uiWin.Show()'))
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    $source = $source.Remove($handler, $source.IndexOf('$script:ready = $true', $handler) - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
    $source = $source.Replace('try { Update-GameRunning } catch { }', '')
    $source = $source.Replace('[void]$dlg.Win.ShowDialog()', '$script:capturedDialog = $dlg')
    $source += "`n} catch { throw }"
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $radioEnv = (Get-Launch $hw $s).Env
    if ($Mode -eq 'restart') {
        Assert-Ui ($radioEnv.JAXE_LOCAL_RADIO -eq '1' -and $radioEnv.JAXE_RADIO_VOLUME -eq '22') 'Radio switches lost on restart'
        $s.Extra = ''; $xt.Text = ''
        Assert-Ui (!(Get-Launch $hw $s).Env.Contains('JAXE_LOCAL_RADIO')) 'Radio stayed enabled after removal'
    } else {
        Assert-Ui (!$radioEnv.Contains('JAXE_LOCAL_RADIO')) 'Radio must be opt-in'
    }
    $script:padTimer.Stop()
    $script:nrAutoPrompted = $true
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    if ($Mode -eq 'restart') {
        Assert-Ui ($s.Language -eq $LangTr) 'Saved language lost'
    } else {
        Assert-Ui ((TL 'test.missing' 'fallback') -eq 'fallback') 'English fallback failed'
        $s.Language = $LangTr
        Apply-Language
    }
    Assert-Ui (!$script:uiRows['AddSpotify'] -and $script:uiRows['AddProne']) 'Unexpected community mod rows'
    $dict = $script:i18n[$LangTr]
    foreach ($page in $pFx,$pNr,$pTo) {
        Select-Page $page.Index
        $expected = $dict["nav.$($page.Key)"]
        Assert-Ui ($expected -and $page.NavText.Text -eq $expected -and $expected -ne $page.Key) "Missing navigation for $($page.Key)"
    }
    $missing = @($script:i18n.English.Keys | Where-Object { !$dict[$_] })
    Assert-Ui (!$missing.Count) "Missing translations ($($missing.Count)) $($missing -join ', ')"
    function Test-FlareEngine { $true }
    $s.Engine = 'Newest'
    $s.LensEffects = 'Native'
    Update-LensEffectsView
    foreach ($key in 'KeroseneChannel','LensEffects','UploadMode','DiscordPresence','D_full_size_glass','D_full_size_water','Intro','Window','Resolution','CameraFov','ShaderOptimizer','MemoryManagement') {
        $row = $script:uiRows[$key]
        Select-Page $row.Page.Index
        Assert-Ui ($row.Label.Text -eq $dict["lbl.$key"]) "Wrong label for $key"
        Assert-Ui ($row.Hint.Text -and $dict["help.$key"].StartsWith($row.Hint.Text)) "Wrong hint for $key"
        Assert-Ui ($help[$key] -eq $dict["help.$key"]) "Wrong help for $key"
    }
    foreach ($language in $LangShow.Keys) {
        Initialize-LauncherLanguage $language
        foreach ($k in 'help.KeroseneChannel','pkg.menuWarning','pkg.menuForce','tool.Restore managed Kerosene') {
            Assert-Ui ($language -eq 'English' -or $script:i18n[$language][$k]) "Missing $k in $language"
        }
        $guide = $script:i18n[$language]['help.Window']
        $hint = ($guide -split "`n")[0]
        Assert-Ui ($hint -match 'Fullscreen' -and $hint -match 'Borderless') "Missing fullscreen alias in $language"
        Assert-Ui ($guide -match 'Windowed' -and $guide -match 'Alt\+Enter') "Missing window toggle in $language"
    }
    Select-Page $pMo.Index
    $channel = $boxes.KeroseneChannel
    $expected = if ($Mode -eq 'restart') { 'Latest upstream' } else { 'Jaxe managed' }
    Assert-Ui ($s.KeroseneChannel -eq $expected -and (Get-Val $channel) -eq $expected) 'Kerosene channel on load'
    function Show-Msg($text, $buttons, $icon, [switch]$DefaultNo) {
        Assert-Ui ($text -eq $dict['pkg.menuWarning'] -and $DefaultNo) 'Missing upstream warning'
        return $answer
    }
    $channel.SelectedIndex = 0
    $answer = 'No'
    $channel.SelectedIndex = 1
    Read-Form
    Assert-Ui ($s.KeroseneChannel -eq 'Jaxe managed' -and $channel.SelectedIndex -eq 0) 'Declined upstream channel'
    $answer = 'Yes'
    $channel.SelectedIndex = 1
    Read-Form
    Assert-Ui ($s.KeroseneChannel -eq 'Latest upstream') 'Accepted upstream channel'
    function Update-Kerosene([switch]$Rollback) { $script:restoring = [bool]$Rollback }
    foreach ($caption in 'Update Kerosene','Restore managed Kerosene') {
        $script:restoring = $null
        $cards = @($script:uiToolCards | Where-Object { $_.Title.Text -eq $dict["tool.$caption"] })
        Assert-Ui ($cards.Count -eq 1) "Missing tool $caption"
        $cards[0].Card.RaiseEvent((New-Object Windows.RoutedEventArgs ([Windows.Controls.Primitives.ButtonBase]::ClickEvent)))
        Assert-Ui ($script:restoring -eq ($caption -eq 'Restore managed Kerosene')) "Wrong action for $caption"
    }
    function Show-Msg { throw "Unexpected message $args" }
    $resolution = $boxes.Resolution
    Assert-Ui ($resolution.Items.Count -eq 15) 'Resolution choices missing'
    foreach ($size in @('2560x1080 (21:9)', '5120x1440 (32:9)', 'Auto (this monitor)', '1080p')) {
        $resolution.SelectedIndex = [array]::IndexOf([object[]]$choices.Resolution, $size)
        Read-Form
        $expected = if ($size -eq '1080p') { 'Off' } else { $size }
        Assert-Ui ($s.Ultrawide -eq $expected) "Resolution mapping for $size"
        Set-Val 'Resolution'
        Assert-Ui ((Get-Val $resolution) -eq $size) "Reloading $size"
    }
    $camera = $boxes.CameraFov
    Assert-Ui ($camera -is [Windows.Controls.Slider]) 'Missing camera slider'
    $cameraRow = $script:uiRows.CameraFov
    foreach ($scale in '0.8', '2.0', '1.0', '1.25', '1.35', '1.75', '1.95') {
        $camera.Value = [array]::IndexOf([object[]]$cameraRow.Steps, $scale)
        Read-Form
        Assert-Ui ($s.CameraFov -eq $scale) "Camera FOV selection lost at $scale"
        Assert-Ui ($cameraRow.ValText.Text -eq ($scale + [char]0xD7)) 'Missing camera multiplier'
    }
    $cameraRow.ProfBtn.RaiseEvent((New-Object Windows.RoutedEventArgs ([Windows.Controls.Primitives.ButtonBase]::ClickEvent)))
    Read-Form
    Assert-Ui ($s.CameraFov -eq 'Default' -and $cameraRow.ValText.Text -eq $dict['opt.Default']) 'Camera reset lost'
    $picker = $boxes.ShaderOptimizer
    $expectedMode = if ($Mode -eq 'restart') { 'Combined' } else { 'Auto' }
    Assert-Ui ($picker.SelectedItem.Tag -ceq $expectedMode) "Optimizer selection lost on $Mode"
    Assert-Ui ($picker.SelectedItem.Content -eq $dict["opt.$expectedMode"]) 'Wrong optimizer translation'
    $picker.SelectedIndex = if ($Mode -eq 'upgrade') { 4 } else { 0 }
    Read-Form
    $expectedPasses = if ($Mode -eq 'upgrade') { 'both' } else { 'auto' }
    Assert-Ui ((Get-Launch $hw $s).Env.JAXE_PROBE_OPT -ceq $expectedPasses) 'Optimizer choice did not reach shader preparation'
    $xt.Text = 'JAXE_PROBE_OPT=split'
    Read-Form
    Show-Tier
    $hint = $script:uiRows.ShaderOptimizer.Hint
    Assert-Ui (!$picker.IsEnabled -and $hint.Text -eq $dict['probe.override']) 'Missing manual optimizer override hint'
    $xt.Text = ''
    Read-Form
    Show-Tier
    Assert-Ui ($picker.IsEnabled -and (Get-Launch $hw $s).Env.JAXE_PROBE_OPT -ceq $expectedPasses) 'Override stuck after removal'
    [IO.File]::WriteAllText("$fixture\bin\jaxe-rx6000.exe", '')
    [void][IO.Directory]::CreateDirectory("$fixture\bin\shader-replace-rx6000")
    [IO.File]::WriteAllText("$fixture\bin\shader-replace-rx6000\fixture.compute.dxil",'fixture')
    Select-Page $pGr.Index
    $boxes.Engine.SelectedIndex = 2
    Assert-Ui (!$picker.IsEnabled -and $hint.Text -eq $dict['probe.newest']) 'Rollback engine offered unsupported optimizer'
    Update-LensEffectsView
    Assert-Ui ($script:uiRows.LensEffects.Hint.Text -eq $dict['lens.newest']) 'Untranslated engine hint'
    $boxes.Engine.SelectedIndex = 1
    Assert-Ui $picker.IsEnabled 'Optimizer did not return with the current engine'
    function Read-Form {}
    function Set-Title { $true }
    function Get-SaveSources { @() }
    function Get-LauncherReleasePage { @{ Rows = @(); More = $true } }
    $TitleId = 'test'
    foreach ($key in 'save.import','save.restore','release.title') {
        $script:capturedDialog = $null
        if ($key -eq 'release.title') { Show-ReleaseSelector } else { Show-SavePicker -Restore:($key -eq 'save.restore') }
        $win = $script:capturedDialog.Win
        Assert-Ui ($dict[$key] -and $win.Title -eq $dict[$key]) "Wrong title for $key"
        $win.Close()
    }
    if ($Mode -eq 'upgrade') {
        $xt.Text = 'JAXE_LOCAL_RADIO=1;JAXE_RADIO_VOLUME=22'
        $s.Extra = $xt.Text
        Save-Settings $s
        [IO.File]::Copy($Ini, $ProfilePath, $true)
    }
    $s.Language = 'English'
    Apply-Language
    Assert-Ui ($pFx.NavText.Text -eq 'Fixes' -and $row.Label.Text -eq 'Memory management') 'English switch failed'
    if ($Mode -eq 'clean') {
        function Get-GuideText($node) {
            if ($node -is [Windows.Controls.TextBlock]) { return $node.Text }
            foreach ($child in [Windows.LogicalTreeHelper]::GetChildren($node)) {
                if ($child -is [Windows.DependencyObject]) { Get-GuideText $child }
            }
        }
        $title = 'Safe drilling and light revs'
        $bindings = ConvertFrom-StringData (Get-Content -LiteralPath "$PSScriptRoot\..\bindings.ini" -Raw)
        $english = @{}
        $rt = $bindings.LightRT
        $rev = "$($bindings.MoveUp) / $($bindings.MoveDown)"
        $keys = $rev, $rt, "$rt + $($bindings.RTLess) / $($bindings.RTMore)",
            "$($bindings.LightLT) + $($bindings.LTLess) / $($bindings.LTMore)", $bindings.FullRT, 'F10'
        foreach ($lang in @('English') + @($LangShow.Keys | Where-Object { $_ -ne 'English' })) {
            $s.Language = $lang
            if ($lang -ne 'English') {
                foreach ($key in 'JAXE_LOCAL_RADIO','JAXE_RADIO_VOLUME') {
                    Assert-Ui ((TL "sw.$key" '') -ne '') "Missing $key in $lang"
                }
            }
            Show-ControlsGuide
            $text = @(Get-GuideText $script:capturedDialog.Body)
            $script:capturedDialog.Win.Close()
            $heading = TL "g.$title" $title
            Assert-Ui ($lang -eq 'English' -or $heading -ne $title) "Untranslated light trigger heading in $lang"
            $start = [array]::IndexOf($text, $heading)
            Assert-Ui ($start -ge 0) "Missing light trigger guide in $lang"
            for ($i = 0; $i -lt $keys.Count; $i++) {
                $key = $text[$start + 1 + 2 * $i]
                $action = $text[$start + 2 + 2 * $i]
                Assert-Ui ($key -eq $keys[$i] -and $action) "Wrong trigger key or action for $($keys[$i]) in $lang"
                if ($lang -eq 'English') {
                    $english[$key] = $action
                    if ($key -eq $rev) {
                        Assert-Ui ($action -match 'W.*start.*W.*raise.*S.*lower.*release.*hold') 'Missing rev gauge instructions'
                    }
                    if ($key -eq $rt) {
                        Assert-Ui ($action -match 'half throttle while driving' -and $action -match '50% RT on foot') 'Missing seated or on-foot Light RT instructions'
                    }
                }
                else { Assert-Ui ($action -ne $english[$key]) "Untranslated trigger action for $key in $lang" }
            }
        }
    }
    "PASS Turkish launcher $Mode"
    foreach ($job in $script:uiReads.Values) {try {$job.Ps.Stop(); $job.Ps.Dispose()} catch {}}
} finally {
    $env:LOCALAPPDATA = $originalLocal
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
}
