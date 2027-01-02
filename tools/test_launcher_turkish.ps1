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
        [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nAddSpotify=On`nLanguage=English`nDiscordPresence=Off`nExtra=JAXE_LOCAL_RADIO=0;JAXE_LOCAL_RADIO=1;JAXE_RADIO_VOLUME=22")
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
    $script:padTimer.Stop()
    $script:nrAutoPrompted = $true
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    # The lazy radio page must use one background read, and a cached,
    # virtualized list for every search. Pump the real WPF dispatcher.
    function Wait-RadioIdle {
        $limit = [DateTime]::UtcNow.AddSeconds(12)
        do {
            $frame = [Windows.Threading.DispatcherFrame]::new()
            $wake = [Windows.Threading.DispatcherTimer]::new()
            $wake.Interval = [TimeSpan]::FromMilliseconds(25)
            $wake.Add_Tick({ $this.Stop(); $frame.Continue = $false })
            $wake.Start()
            [Windows.Threading.Dispatcher]::PushFrame($frame)
            Assert-Ui ([DateTime]::UtcNow -lt $limit) 'Radio worker did not finish'
        } while ($radioTimer.IsEnabled -or $script:uiReads.ContainsKey('Radio') -or $script:uiReads.ContainsKey('RadioTags') -or $script:radioScanning)
    }
    Assert-Ui (!$script:uiReads.ContainsKey('Radio') -and !$script:radioLoaded) 'Scanned before opening Self Radio'
    Assert-Ui ((Get-PageByKey 'Self Radio') -ne $null) 'Self Radio page missing'
    Select-Page $radioPage.Index
    Assert-Ui ($script:uiReads.ContainsKey('Radio') -and !$radioRefresh.IsEnabled) 'Scan must be asynchronous'
    Wait-RadioIdle
    Assert-Ui ($script:radioLoaded -and $radioGrid.Items.Count -eq 0 -and !(Test-Path -LiteralPath $radioRoot)) 'Viewing an empty library created files'
    if ($Mode -eq 'clean') {
        function Invoke-Item([string]$LiteralPath) { $script:openedMusic = $LiteralPath }
        $click = [Windows.Controls.Primitives.ButtonBase]::ClickEvent
        $radioOpen.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        Assert-Ui ($script:openedMusic -eq "$fixture\Music" -and [IO.Directory]::Exists($radioRoot)) 'Wrong Music directory'
        $tracks = 'A\Night\one.MP3','B\one.mp3','B\two.FLAC','day.ogg','mix.aac','mix.aif','mix.aiff','mix.m4a','mix.mp2','mix.oga','mix.wav'
        foreach ($file in $tracks + 'cover.png' + 'remote.url') {
            $path = Join-Path $radioRoot $file
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            [IO.File]::WriteAllText($path, '')
        }
        # ID3v2.3 UTF-16LE and v2.4 UTF-8/UTF-16BE. Keep this script ASCII
        # for Windows PowerShell, including on non-Asian system code pages.
        $ru = -join [char[]](0x417,0x432,0x451,0x437,0x434,0x44b)
        $jp = -join [char[]](0x6771,0x4eac,0x306e,0x591c)
        $kr = -join [char[]](0xc11c,0xc6b8)
        $cn = -join [char[]](0x542c,0x89c1,0x98ce)
        $tw = -join [char[]](0x807d,0x898b,0x98a8)
        function New-TestTag($path, $version, $artist, $title) {
            $data = [byte[]](@(84,80,69,49,0,0,0,$artist.Length,0,0) + $artist +
                @(84,73,84,50,0,0,0,$title.Length,0,0) + $title)
            [IO.File]::WriteAllBytes($path, [byte[]](@(73,68,51,$version,0,0,0,0,0,$data.Length) + $data))
        }
        New-TestTag "$radioRoot\A\Night\one.MP3" 3 (@(1,255,254) + [Text.Encoding]::Unicode.GetBytes($jp)) (@(1,255,254) + [Text.Encoding]::Unicode.GetBytes($kr))
        New-TestTag "$radioRoot\B\one.mp3" 4 (@(3) + [Text.Encoding]::UTF8.GetBytes($cn)) (@(2) + [Text.Encoding]::BigEndianUnicode.GetBytes($tw))
        $radioRefresh.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        Start-RadioScan
        Assert-Ui (!$script:uiReads.Radio.Next) 'A second scan was queued'
        Wait-RadioIdle
        Assert-Ui (($radioGrid.Items.Relative -join '|') -ceq ($tracks -join '|')) 'Playlist order or format mismatch'
        Assert-Ui ($radioGrid.Items[0].Title -ceq "$jp - $kr") 'Japanese artist and Korean title missing'
        Assert-Ui ($radioGrid.Items[1].Title -ceq "$cn - $tw") 'Chinese artist and title missing'
        [IO.File]::WriteAllBytes("$radioRoot\B\one.mp3", [byte[]](73,68,51,4,0,0,127,127,127,127))
        $radioQuery.Text = "$cn $tw one.mp3"
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 1 -and $radioGrid.Items[0].Number -eq 2) 'Cached Chinese search failed'
        $radioQuery.Text = "$kr $jp night"
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 1 -and $radioGrid.Items[0].Number -eq 1) 'Mixed Japanese and Korean search failed'
        [IO.File]::Delete("$radioRoot\B\two.FLAC")
        $radioQuery.Text = 'one'
        Find-RadioTracks
        $radioQuery.Text = 'mp3'
        $radioQuery.Text = 'two flac'
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 1 -and $radioGrid.Items[0].Number -eq 3) 'Stale query or repeat disk scan'
        $radioQuery.Text = 'night ONE'
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 1 -and $radioGrid.Items[0].Format -eq 'MP3') 'Folder and title search failed'
        $radioQuery.Text = 'unmatched'
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 0) 'No matches'
        $radioQuery.Clear()
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq $tracks.Count) 'Clearing search lost files'
        $radioRefresh.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq ($tracks.Count - 1)) 'Rescan missed removal'
        Assert-Ui ($radioGrid.Items[1].Title -ceq 'one') 'Invalid ID3 did not fall back to filename'
        New-TestTag "$radioRoot\B\one.mp3" 4 (@(3) + [Text.Encoding]::UTF8.GetBytes($ru)) (@(3) + [Text.Encoding]::UTF8.GetBytes($jp))
        $radioRefresh.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        Wait-RadioIdle
        $radioQuery.Text = $ru.ToLowerInvariant()
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq 1 -and $radioGrid.Items[0].Title -ceq "$ru - $jp") 'Cyrillic tag or search missing'
        $radioQuery.Clear()
        Wait-RadioIdle
        # Route a real WPF file drop from a child control. Use the same
        # IDataObject and allowed effects as Explorer, without touching it.
        $sourceDir = "$fixture\Drop"
        [void][IO.Directory]::CreateDirectory("$sourceDir\Album\Disc 1")
        [IO.File]::WriteAllText("$sourceDir\Album\Disc 1\track.FLAC",'lossless')
        [IO.File]::WriteAllText("$sourceDir\Album\cover.png",'skip')
        [IO.File]::WriteAllText("$sourceDir\song.mp3",'music')
        [IO.File]::WriteAllText("$sourceDir\mix.wav",'collision')
        $data = [Windows.DataObject]::new()
        $data.SetData([Windows.DataFormats]::FileDrop, [string[]]@("$sourceDir\Album","$sourceDir\song.mp3",
            "$sourceDir\mix.wav","$radioRoot\A",$fixture))
        $ctor = [Windows.DragEventArgs].GetConstructors([Reflection.BindingFlags]'Instance,NonPublic,Public')[0]
        function Send-FileDrop($effects) {
            $ev = $ctor.Invoke([object[]]@($data, [Windows.DragDropKeyStates]::None, $effects, $radioGrid, [Windows.Point]::new(1,1)))
            $ev.RoutedEvent = [Windows.DragDrop]::PreviewDropEvent
            $radioGrid.RaiseEvent($ev)
            $ev.Effects
        }
        Assert-Ui ($radioPage.Panel.AllowDrop -and $radioAdd.IsEnabled) 'Import controls missing'
        Assert-Ui ((Send-FileDrop ([Windows.DragDropEffects]::Move)) -eq [Windows.DragDropEffects]::None) 'Accepted a move'
        $radioQuery.Text = 'unmatched'
        Start-RadioScan
        Assert-Ui ((Send-FileDrop ([Windows.DragDropEffects]::Copy)) -eq [Windows.DragDropEffects]::Copy) 'Drop refused'
        Assert-Ui ($script:radioImporting -and !$radioAdd.IsEnabled -and !$radioRefresh.IsEnabled) 'Synchronous or overlapping import'
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq ($tracks.Count + 1) -and $radioAdd.IsEnabled -and !$radioQuery.Text) 'Drop did not refresh'
        Assert-Ui ([IO.File]::ReadAllText("$radioRoot\Album\Disc 1\track.FLAC") -eq 'lossless') 'Album layout lost'
        Assert-Ui ([IO.File]::ReadAllText("$radioRoot\song.mp3") -eq 'music' -and [IO.File]::Exists("$sourceDir\song.mp3")) 'Track moved or lost'
        Assert-Ui (![IO.File]::ReadAllText("$radioRoot\mix.wav") -and ![IO.File]::Exists("$radioRoot\Album\cover.png")) 'Overwrote or copied unrelated files'
        Start-RadioScan -Files @("$sourceDir\song.mp3")
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq ($tracks.Count + 1) -and !(Get-ChildItem $radioRoot -Recurse -Filter *.part)) 'Duplicate or unfinished copy'
        # A dropped Windows shortcut indexes the local album in place.
        $shell = New-Object -ComObject WScript.Shell
        $linked = "$fixture\External"
        [void][IO.Directory]::CreateDirectory("$linked\Disc")
        [IO.File]::WriteAllText("$linked\Disc\song.flac",'external')
        foreach ($linkPath in "$sourceDir\Library.lnk","$radioRoot\Same.lnk","$linked\Cycle.lnk","$radioRoot\Broken.lnk") {
            $link = $shell.CreateShortcut($linkPath)
            $link.TargetPath = if ($linkPath -like '*Broken.lnk') { "$fixture\missing" } else { $linked }
            $link.Save()
        }
        $data.SetData([Windows.DataFormats]::FileDrop, [string[]]@("$sourceDir\Library.lnk"))
        Assert-Ui ((Send-FileDrop ([Windows.DragDropEffects]::Copy)) -eq [Windows.DragDropEffects]::Copy) 'Shortcut refused'
        Wait-RadioIdle
        Assert-Ui ([IO.File]::Exists("$radioRoot\Library.lnk") -and ![IO.Directory]::Exists("$radioRoot\Library")) 'Shortcut copied tracks'
        Assert-Ui ($radioGrid.Items.Count -eq ($tracks.Count + 2) -and $radioGrid.Items[$radioGrid.Items.Count-1].Relative -eq 'Library\Disc\song.flac') 'Missing or repeated linked album'
        [IO.File]::WriteAllText("$linked\second.MP3",'added')
        Start-RadioScan
        Wait-RadioIdle
        Assert-Ui ($radioGrid.Items.Count -eq ($tracks.Count + 3)) 'Linked folder rescan missed changes'
        $surface = $script:uiWin.Content
        foreach ($height in 900,760,1000) {
            $surface.Measure([Windows.Size]::new(1250,$height))
            $surface.Arrange([Windows.Rect]::new(0,0,1250,$height))
            $surface.UpdateLayout()
            Assert-Ui ($radioGrid.EnableRowVirtualization -and $radioGrid.Height -ge 150) 'Unbounded playlist'
            Assert-Ui ($radioGrid.ActualWidth -gt 700 -and $uiInsp.Visibility -eq 'Collapsed') 'Narrow playlist'
            Assert-Ui ($radioGrid.Height -ge $height - 620 -and $radioPage.Panel.ActualHeight -le $uiScroll.ActualHeight) 'List did not fit window'
        }
    }
    $radioEnv = (Get-Launch $hw $s).Env
    if ($Mode -in 'upgrade','restart') {
        Assert-Ui ($boxes.LocalRadio.IsChecked -and $radioEnv.JAXE_LOCAL_RADIO -eq '1' -and $radioEnv.JAXE_RADIO_VOLUME -eq '22') 'Radio lost on restart'
    } else {
        Assert-Ui (!$boxes.LocalRadio.IsChecked -and $radioEnv.JAXE_LOCAL_RADIO -ne '1') 'Radio must be opt-in'
    }
    if ($Mode -eq 'upgrade') {
        Assert-Ui ($xt.Text -eq 'JAXE_RADIO_VOLUME=22') 'Conflicting legacy switches left in Extra'
        $boxes.LocalRadio.IsChecked = $false
        Read-Form
        Save-Settings $s
        Assert-Ui ((Get-Launch $hw (Load-Settings)).Env.JAXE_LOCAL_RADIO -ne '1') 'Migrated switch returned on save'
    }
    $boxes.LocalRadio.IsChecked = $true
    Read-Form
    Assert-Ui ((Get-Launch $hw $s -ForGame).Env.JAXE_LOCAL_RADIO -eq '1') 'Toggle not delivered to game'
    $s.Multiplayer = 'On'
    Assert-Ui ((Get-Launch $hw $s).Env.JAXE_LOCAL_RADIO -ne '1') 'Radio active in multiplayer'
    $s.Multiplayer = 'Off'
    $xt.Text = 'JAXE_LOCAL_RADIO=0'
    Assert-Ui (!$boxes.LocalRadio.IsChecked) 'Advanced off not visible'
    $xt.Text = 'JAXE_LOCAL_RADIO=1;JAXE_RADIO_VOLUME=22'
    Assert-Ui ($boxes.LocalRadio.IsChecked) 'Advanced on not visible'
    $boxes.LocalRadio.IsChecked = $false
    Read-Form
    Assert-Ui ((Get-Launch $hw $s).Env.JAXE_LOCAL_RADIO -ne '1' -and $s.Extra -eq 'JAXE_RADIO_VOLUME=22') 'Off did not clear override or changed volume'
    $xt.Clear()
    if ($Mode -eq 'restart') {
        Assert-Ui ($s.Language -eq $LangTr) 'Saved language lost'
    } else {
        Assert-Ui ((TL 'test.missing' 'fallback') -eq 'fallback') 'English fallback failed'
        $s.Language = $LangTr
        Apply-Language
    }
    Assert-Ui (!$script:uiRows['AddSpotify'] -and $script:uiRows['AddProne']) 'Unexpected community mod rows'
    $dict = $script:i18n[$LangTr]
    Assert-Ui ($dict['help.AddLeonida'] -match 'Community License 1.0' -and $dict['help.AddLeonida'] -match 'Geovannisz/leonida-exchange') 'Outdated Leonida credits'
    Assert-Ui (($dict['msg.restoreBundledMod'] -f 'AddProne').Contains('preinstalled\AddProne.zip')) 'Missing offline recovery path'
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
    foreach ($key in 'LocalRadio','FastSimulation','KeroseneChannel','LensEffects','UploadMode','DiscordPresence','D_full_size_glass','D_full_size_water','Intro','Window','Resolution','CameraFov','ShaderOptimizer','MemoryManagement') {
        $row = $script:uiRows[$key]
        Select-Page $row.Page.Index
        Assert-Ui ($row.Label.Text -eq $dict["lbl.$key"]) "Wrong label for $key"
        Assert-Ui ($row.Hint.Text -and $dict["help.$key"].StartsWith($row.Hint.Text)) "Wrong hint for $key"
        Assert-Ui ($help[$key] -eq $dict["help.$key"]) "Wrong help for $key"
    }
    foreach ($language in $LangShow.Keys) {
        Initialize-LauncherLanguage $language
        foreach ($k in 'lbl.FastSimulation','help.FastSimulation','opt.Work batches','opt.Background updates','opt.Combined',
            'help.NativeFsrExact','help.Fp8Exact','help.KeroseneChannel','pkg.menuWarning','pkg.menuForce','tool.Restore managed Kerosene',
            'msg.legacyModel', 'msg.rx6000SeriesS') {
            Assert-Ui ($language -eq 'English' -or $script:i18n[$language][$k]) "Missing $k in $language"
        }
        $guide = $script:i18n[$language]['help.Window']
        $hint = ($guide -split "`n")[0]
        Assert-Ui ($hint -match 'Fullscreen' -and $hint -match 'Borderless') "Missing fullscreen alias in $language"
        Assert-Ui ($guide -match 'Windowed' -and $guide -match 'Alt\+Enter') "Missing window toggle in $language"
    }
    Select-Page $pMo.Index
    Select-Page $pGr.Index
    $exact = 'FSR 4 INT8 Exact (RX 6000/7000)'
    if ($Mode -eq 'restart') { Assert-Ui ($s.Upscaler -eq $exact) 'Saved INT8 selection lost' }
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, $exact)
    Read-Form
    Assert-Ui ($s.Upscaler -eq $exact -and $script:uiRows.Upscaler.Hint.Text -eq $dict['help.NativeFsrExact']) 'INT8 hint'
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
        $boxes.LocalRadio.IsChecked = $true
        $xt.Text = 'JAXE_RADIO_VOLUME=22'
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
                foreach ($key in 'nav.Self Radio','page.Self Radio.title','page.Self Radio.sub','lbl.LocalRadio','help.LocalRadio','sec.Playback',
                    'radio.add','radio.copy','radio.done','radio.open','radio.refresh','radio.track','radio.folder','radio.format','radio.search','radio.keys','radio.empty','radio.none','radio.busy','radio.error') {
                    Assert-Ui ((TL $key '') -ne '') "Missing $key in $lang"
                }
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
                        Assert-Ui ($action -match 'Light RT setting.*F10.*default 50%' -and $action -match '50% RT on foot') 'Missing seated or on-foot Light RT instructions'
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
