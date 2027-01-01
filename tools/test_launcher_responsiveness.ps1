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
    [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English`nDiscordPresence=Off")
    [IO.File]::WriteAllText("$fixture\mods\example.asi", 'mod')
    [IO.File]::WriteAllText("$fixture\bin\scripts\example.luau", 'script')
    # A nested shaders folder in an unrelated cache belongs to Other, as do root files.
    $files = @{ 'example.bin'=5; 'Shaders\one'=7; 'Shaders\sub\two'=11; 'pipelines\p'=13
                'dstorage\data.bin'=17; 'extra\i'=19; 'extra\shaders\other'=23 }
    foreach ($entry in $files.GetEnumerator()) {
        $path = Join-Path "$fixture\jaxe\cache" $entry.Key
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
        [IO.File]::WriteAllBytes($path, [byte[]]::new($entry.Value))
    }
    [IO.File]::WriteAllText("$fixture\RELEASE.md", 'Sample release')
    [IO.File]::WriteAllText("$fixture\logs\run-20260101-120000.log.err", '2026-01-01T12:00:00Z INFO jaxe_gpu::host 72 fps, test, 8000 draws/frame')
    # Trim before Show(), skip desktop integration, and let failures reach the test.
    $source = & "$PSScriptRoot\Export-Launcher.ps1"
    # Ignore the inline Show() that restores a hidden window after Play.
    $show = [regex]::Matches($source, '(?m)^\$script:uiWin\.Show\(\)\r?$')
    if ($show.Count -ne 1) { throw 'Expected one launcher startup Show call.' }
    $source = $source.Substring(0, $show[0].Index)
    # Keep both modal dialogs off screen but build the controls and run the actual handlers.
    $source = $source.Replace('$dlg.Win.ShowDialog() -eq $true', '$script:previewDialog = $dlg; $false')
    $start = $source.IndexOf('function Show-IdentityPicker')
    $end = $source.IndexOf('function Start-ReviewedPlay', $start)
    $picker = $source.Substring($start, $end - $start).Replace('[void]$dlg.Win.ShowDialog()', '$script:pickerDialog = $dlg')
    $source = $source.Substring(0, $start) + $picker + $source.Substring($end)
    $start = $source.IndexOf('function Show-CacheInventory')
    $end = $source.IndexOf('function Add-Tool(', $start)
    $tools = $source.Substring($start, $end - $start).Replace('[void]$dlg.Win.ShowDialog()', '$script:toolDialog = $dlg')
    $source = $source.Substring(0,$start) + $tools + $source.Substring($end)
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    if ($handler -lt 0) { throw 'Missing launcher exception handler.' }
    $ready = $source.IndexOf('$script:ready = $true', $handler)
    if ($ready -lt 0) { throw 'Missing launcher ready marker.' }
    $source = $source.Remove($handler, $ready - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
    $source = $source.Replace('try { Update-GameRunning } catch { }', '')
    $source += "`n} catch { throw }"
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $script:padTimer.Stop()
    $script:nrAutoPrompted = $true
    # A WPF callback queued behind a Tune wait must run before the timeout.
    $script:tuneChild = [pscustomobject]@{ HasExited = $false }
    $script:tuneChild | Add-Member ScriptMethod WaitForExit { param($ms) [Threading.Thread]::Sleep($ms); $false }
    [void]$script:uiWin.Dispatcher.BeginInvoke([Action]{ $script:tuneChild.HasExited = $true })
    Wait-TuneStep $script:tuneChild 1000
    Assert-Ui $script:tuneChild.HasExited 'Tune must continue dispatching WPF events'
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    foreach ($attempt in 1,2) {
        Start-UiRead 'TestRead' { throw 'sensitive fixture text' } @() { param($value) $script:usedFallback = $null -eq $value }
        Wait-Ui { !$script:uiReads.ContainsKey('TestRead') }
    }
    $diagnostic = [IO.File]::ReadAllText("$fixture\logs\launcher\ui.log")
    Assert-Ui ($script:usedFallback -and [regex]::Matches($diagnostic, 'TestRead').Count -eq 1) 'Record a failed read once and deliver the fallback'
    Assert-Ui (!$diagnostic.Contains('sensitive fixture text') -and !$diagnostic.Contains($fixture)) 'Diagnostic leaked private text'

    Assert-Ui ($script:i18n.Count -eq 1) 'English startup decoded unused translations'
    $s.Language = $LangRu
    Assert-Ui ((T 'lbl.ModMenu') -and $script:i18n.Count -eq 2) 'First live switch should load just the selected language'
    foreach ($lang in $LangShow.Keys) {
        Initialize-LauncherLanguage $lang
        $s.Language = $lang
        foreach ($key in 'help.Compile','help.CompileThreads','tooldesc.Compile Shaders','tooldesc.Fix Shaders','tooldesc.Shader Cache Folder') {
            Assert-Ui ($script:i18n[$lang][$key] -and (T $key) -eq $script:i18n[$lang][$key]) "Missing $key in $lang"
        }
        if ($lang -eq 'English') { continue } # Dialog defaults are inline.
        foreach ($caption in 'Preview Launch','Save Profiles','Resume Previous Launch','Export Bindings','Import Bindings','Mod Order','Delete Mod','Cache Storage','Local Settings Backup') {
            Assert-Ui ((TL "tool.$caption" '') -and (TL "tooldesc.$caption" '')) "Missing $caption in $lang"
        }
        foreach ($key in 'msg.restoreFolder','msg.invalidGameFolder','btn.deleteMod','msg.deleteAddon','msg.closeModGame','msg.noModFiles','msg.deleteMod','msg.shaderReady','msg.shaderEmpty','msg.shaderOffer','msg.shaderReset','msg.pickCache','msg.cacheMoved',
                         'ui.cacheMeasuring','ui.unknown','ui.cacheTotal','ui.cacheShaders','ui.cacheDetails') {
            Assert-Ui (TL $key '') "Missing $key in $lang"
        }
        foreach ($key in 'msg.shaderReset','msg.pickCache','msg.cacheMoved') {
            Assert-Ui (((TL $key '') -f 'test-folder') -match 'test-folder') "Missing cache path for $key in $lang"
        }
        $details = (TL 'ui.cacheDetails' '') -f '13 B','17 B','47 B'
        Assert-Ui ($details -match '(?s)13 B.*17 B.*47 B') "Missing cache sizes in $lang"
    }
    $s.Language = 'English'
    Assert-Ui (!(Confirm-LaunchPreview @('command line','test switches'))) 'Preview unexpectedly launched'
    Assert-Ui ($previewDialog.Body.Children[0].Text -match 'test switches' -and $previewDialog.Foot.Children.Count -eq 2) 'Incomplete preview dialog'
    $previewDialog.Win.Close()

    $plan = (Get-Launch $hw $s).Env
    Assert-Ui ($plan.JAXE_PAUSE_FPS -eq '60' -and $plan.JAXE_LOADING_FPS -eq '60') 'New caps not active for existing profiles'
    $custom = @{} + $s
    $custom.LoadingFps = 'Off'
    $custom.PauseFps = '30'
    $plan = (Get-Launch $hw $custom).Env
    Assert-Ui ($plan.JAXE_PAUSE_FPS -eq '30' -and $plan.JAXE_LOADING_FPS -eq '0') 'Phase caps coupled'
    [IO.File]::WriteAllText("$fixture\mods\base.dll",'fixture')
    Show-ModOrder
    $mods = $script:toolDialog.Win.Tag.List
    Assert-Ui ($mods.Items.Count -eq 2) 'Missing mods'
    $mods.Items[1].Children[1].Text = 'base.dll'
    $mods.Items[0].Children[0].IsChecked = $false
    $script:toolDialog.Foot.Children[1].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    $script:toolDialog.Foot.Children[2].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    $rules = Get-ModRules "$fixture\mods\order.ini" @("$fixture\mods")
    Assert-Ui (@($rules.Keys)[0] -eq 'example.asi' -and $rules['example.asi'][1] -eq 'base.dll' -and !$rules['base.dll'][0]) 'Order or dependencies lost'
    function Click-ModButton($button) {
        $button.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    }
    & {
        $local = $script:uiToolCards | Where-Object { $_.Title.Text -eq 'Local Settings Backup' }
        $share = $script:uiToolCards | Where-Object { $_.Title.Text -eq 'Export Settings' }
        $load = $script:uiToolCards | Where-Object { $_.Title.Text -eq 'Import Settings' }
        Assert-Ui ($null -ne $local) 'Missing local settings backup'
        $original = $gt.Text
        $game = "$fixture\offline [game]"
        [void][IO.Directory]::CreateDirectory($game)
        [IO.File]::WriteAllText("$game\MicrosoftGame.Config", '<Executable Name="sample.exe"/><TitleId>ABC</TitleId>')
        [IO.File]::WriteAllText("$game\sample.exe", 'inert')
        function Show-FileDialog($dialog) { $dialog.FileName = $file; $true }
        function Show-Msg($text,$buttons,$icon,[switch]$DefaultNo) {
            if ($buttons -eq 'YesNo') {
                $script:asked = $DefaultNo -and $text.Contains($game)
                return $answer
            }
        }
        $gt.Text = $game
        $file = "$fixture\shared.jaxe.ini"
        Click-ModButton $share.Card
        $shared = [IO.File]::ReadAllText($file)
        Assert-Ui (!$shared.Contains($game) -and $shared -notmatch '(?m)^(GameDir|CacheDir|Extra|CrashReports)=') 'Shared export exposed private fields'
        $file = "$fixture\local.jaxe.ini"
        Click-ModButton $local.Card
        $raw = [IO.File]::ReadAllText($file)
        Assert-Ui ($raw.Contains("LocalGameFolder=$game") -and $raw -notmatch '(?m)^(GameDir|CacheDir|Extra|CrashReports)=') 'Local backup must add only the game folder'
        $gt.Text = $original
        Read-Form
        $answer = 'No'
        $script:asked = $false
        Click-ModButton $load.Card
        Assert-Ui ($script:asked -and $gt.Text -eq $original -and $s.GameDir -eq $original) 'Declined folder changed'
        $answer = 'Yes'
        Click-ModButton $load.Card
        Assert-Ui ($gt.Text -eq $game -and $script:uiFolderOk -and (Load-Settings).GameDir -eq $game) 'Accepted folder lost after reload'
        $gt.Text = $original
        Read-Form
        [IO.File]::Delete("$game\sample.exe")
        Click-ModButton $load.Card
        Assert-Ui ($gt.Text -eq $original -and $s.GameDir -eq $original) 'Missing executable accepted'
        $script:asked = $false
        $file = "$fixture\shared.jaxe.ini"
        Click-ModButton $load.Card
        Assert-Ui (!$script:asked -and $gt.Text -eq $original -and $s.GameDir -eq $original) 'Ordinary settings proposed or replaced a folder'
    }
    function Test-AddonGameOpen { $script:gameOpen }
    function Show-Msg($text) { $script:prompt = $text; $script:answer }
    $script:answer = 'No'
    $card = $script:uiToolCards | Where-Object { $_.Title.Text -eq 'Delete Mod' }
    Assert-Ui ($null -ne $card) 'Missing Delete Mod tool'
    Click-ModButton $card.Card
    $list = $script:toolDialog.Body.Children[0]
    Assert-Ui ($list.Items.Count -eq 2) 'Expected only plugin files'
    $list.SelectedItem = "$fixture\mods\base.dll"
    $delete = $script:toolDialog.Foot.Children[0]
    Click-ModButton $delete
    Assert-Ui ($script:prompt.Contains($list.SelectedItem) -and [IO.File]::Exists($list.SelectedItem)) 'Cancel must preserve the named file'
    $script:answer = 'Yes'
    Click-ModButton $delete
    Assert-Ui (![IO.File]::Exists("$fixture\mods\base.dll") -and [IO.File]::Exists("$fixture\mods\example.asi") -and [IO.File]::Exists("$fixture\mods\order.ini")) 'Wrong plugin removed'
    function Show-Msg { throw "Unexpected message $args" }
    [IO.File]::Delete("$fixture\mods\order.ini")
    $script:toolDialog = $null
    [void][IO.Directory]::CreateDirectory("$fixture\jaxe\cache\images")
    [IO.File]::WriteAllText("$fixture\jaxe\cache\images\jaxe-image-0123456789abcdef.dll",'bytes')
    Show-CacheInventory
    Wait-Ui { $null -ne $script:toolDialog }
    $entry = $script:toolDialog.Body.Children[0].Children | Where-Object Tag -eq 'images'
    Assert-Ui ($entry.IsEnabled -and $entry.Tag -eq 'images') 'Cache scan lost group'
    $script:toolDialog.Win.Close()
    [IO.File]::WriteAllText("$fixture\jaxe\cache\images\untouched.txt",'private')
    $groups = Get-CacheInventory "$fixture\jaxe\cache" images
    Assert-Ui (!$groups.images.Safe -and $groups.images.Bytes -eq 12) 'Unknown files made eligible for cleanup'
    Assert-Ui (!(Get-CacheInventory "$fixture\jaxe\cache" '..\mods').Count) 'Escaping cache group accepted'
    [IO.File]::Delete("$fixture\jaxe\cache\images\untouched.txt")
    [IO.File]::Delete("$fixture\jaxe\cache\images\jaxe-image-0123456789abcdef.dll")
    & {
        function Get-Process {}
        Show-IdentityPicker
        Assert-Ui ($pickerDialog.Win.Tag.List.SelectedValue -eq 'default') 'Initial profile'
        $pickerDialog.Win.Tag.Name.Text = 'Player two'
        $pickerDialog.Foot.Children[0].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
        Assert-Ui ($script:ActiveIdentity -ne 'default' -and $uiCacheLbl.Text -match 'Player two') "New profile button failed $($pickerDialog.Win.Tag.Msg.Text)"
        Show-IdentityPicker
        $pickerDialog.Win.Tag.List.SelectedValue = 'default'
        $pickerDialog.Foot.Children[3].RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
        Assert-Ui ((Get-ActiveIdentity) -eq 'default' -and $DataRoot -eq $DefaultData -and $uiCacheLbl.Text -notmatch 'Player two') 'Select profile button failed'
    }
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
    $uiSearchText.Text = 'shader'
    Assert-Ui $script:searchTimer.IsEnabled 'Expected pending search'
    $pGr.Nav.IsChecked = $true
    Assert-Ui (!$script:searchTimer.IsEnabled -and !$uiSearchText.Text -and !$script:searchActive) 'A delayed search must not replace the selected tab'
    $uiSearchText.Text = 'shader'
    Wait-Ui { $script:searchActive }
    $pGr.Nav.IsChecked = $true
    $visible = @($script:uiPages | Where-Object { $_.Panel.Visibility -eq 'Visible' })
    Assert-Ui ($visible.Count -eq 1 -and $visible[0] -eq $pGr) 'Only the chosen page should remain after search'
    $motion = $script:uiNoAnim
    $unset = [Windows.DependencyProperty]::UnsetValue
    $color = [Windows.Controls.TextBlock]::ForegroundProperty
    $script:uiNoAnim = $false
    $pDe.Nav.IsChecked = $true
    $run = $pDe.NavText.Foreground
    Assert-Ui ($run.HasAnimatedProperties -and $pGr.NavText.ReadLocalValue($color) -ne $run) 'Picking a tab should run its name through the accent colours'
    Select-Page $pDe.Index
    Assert-Ui (![object]::ReferenceEquals($pDe.NavText.Foreground, $run)) 'Picking a tab again should restart the run'
    # Animations do not advance in this hidden window, so end the runs by hand.
    foreach ($p in $pDe, $pGr) { $p.NavText.ClearValue($color) }
    $script:uiNoAnim = $true
    $pGr.Nav.IsChecked = $true
    Assert-Ui ($pGr.NavText.ReadLocalValue($color) -eq $unset) 'Reduced motion should leave the tab name alone'
    Select-Page $pGr.Index
    $border = $script:uiRows.Upscaler.Border
    Set-RowHover $border 1
    Assert-Ui ($border.Background.Opacity -eq 1 -and !$border.Background.HasAnimatedProperties -and $pGr.Panel.Opacity -eq 1) 'Reduced motion hover and navigation'
    Set-RowHover $border 0
    Assert-Ui ($border.Background.Opacity -eq 0) 'Reduced motion hover exit'
    $script:uiNoAnim = $motion
    $boxes.Taa.SelectedIndex = 1
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'FSR')
    Read-Form
    Save-Settings $s
    $reloaded = Load-Settings
    $effective = Get-Launch $hw $reloaded
    Assert-Ui ($reloaded.Taa -eq 'Default' -and $effective.Env.JAXE_UPSCALER -eq 'fsr' -and
        $effective.Game.fsr_version -ne 'off') 'Manual FSR must replace incompatible native TAA after restart'
    Assert-Ui ($s.Upscaler -eq 'FSR' -and $boxes.UpscaleQuality.IsEnabled) 'Update dependent setting'
    $boxes.Taa.SelectedIndex = 4
    Read-Form
    Assert-Ui ($s.Upscaler -eq 'Off' -and (Get-Launch $hw $s).Game.taa -eq '0') 'TAA Off selected last wins'
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'XeSS')
    Read-Form
    Assert-Ui ($s.Taa -eq 'Default' -and (Get-Launch $hw $s).Env.JAXE_UPSCALER -eq 'xess') 'Manual XeSS replaces TAA Off'
    $boxes.Taa.SelectedIndex = 3
    $boxes.Upscaler.SelectedIndex = [array]::IndexOf($choices.Upscaler, 'FSR')
    Read-Form
    Assert-Ui ($s.Taa -eq 'On (TAA 2)' -and (Get-Launch $hw $s).Game.taa -eq '2') 'Manual FSR preserves compatible TAA'
    $boxes.Taa.SelectedIndex = 0
    Initialize-SettingRow $script:uiRows.FrameGen
    $boxes.FrameGen.SelectedIndex = [array]::IndexOf($choices.FrameGen, 'XeSS 3x (OptiScaler)')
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
    Assert-Ui ($script:uiRows.Extra.Changed -and $script:modFiles.Dll -eq 1 -and $script:modFiles.Luau -eq 1) 'Deferred status and counts'
    Assert-Ui ($uiCacheLbl.Text -match '^Cache total  95 B.+Shaders  18 B' -and $uiCacheLbl.Text -match 'Active mods') "Cache summary was $($uiCacheLbl.Text)"
    Assert-Ui ($uiCacheLbl.ToolTip -match '(?s)Shaders  18 B.*Pipelines  13 B.*Decoded game data \(dstorage\)  17 B.*Other files  47 B') "Cache details were $($uiCacheLbl.ToolTip)"
    Update-Status
    Assert-Ui (!$script:uiReads.ContainsKey('status')) 'Keep the status refresh interval'
    $savedCache = $Cache
    Update-Status $true
    Assert-Ui (!$uiCacheLbl.ToolTip -and $uiCacheLbl.Text -match 'measuring') 'Hide previous sizes during a forced scan'
    $Cache = "$fixture\elsewhere\jaxe-cache"
    Update-Status $true
    Wait-Ui { !$script:uiReads.Count }
    Assert-Ui ($uiCacheLbl.Text -match '^Cache total  0 B.+Shaders  0 B' -and $uiCacheLbl.ToolTip -notmatch '17 B') 'New cache folder must supersede the old scan'
    [void][IO.Directory]::CreateDirectory("$Cache\shaders")
    [IO.File]::WriteAllBytes("$Cache\shaders\only", [byte[]]::new(1MB))
    Update-Status $true
    Wait-Ui { !$script:uiReads.Count }
    Assert-Ui ($uiCacheLbl.Text -match '^Cache total  1 MiB.+Shaders  1 MiB') 'Shaders alone should equal the total in a custom folder'
    $Cache = $savedCache
    Update-Status $true
    Wait-Ui { !$script:uiReads.Count }
    Assert-Ui ($lighting.State.Label.Text -eq 'Applied') 'Deferred fix state'
    $xt.Text = ''
    Wait-Ui { !$script:editTimer.IsEnabled }
    Assert-Ui ($lighting.State.Label.Text -eq 'Not applied') 'Clear fix with advanced switches'
    $pageHeight = $uiWin.Height
    Update-LastSession
    Update-LastSession
    Set-LogView 'release'
    Set-LogView 'mods'
    $modsFirst = $script:uiLogDoc.Children[0]
    Wait-Ui { !$script:uiReads.Count }
    Assert-Ui ($script:relText -match 'Sample release' -and $script:uiLogDoc.Children[0] -eq $modsFirst) 'Late release notes must not replace the current page'
    Assert-Ui ($uiLsCard.Child.Children[1].Children[1].Text -eq '72 fps') 'Read session off the UI thread'

    Assert-Ui ($uiWin.Height -eq $pageHeight) 'Later session reads must leave other pages at the chosen height'
    $s.Language = $LangRu
    $s.AutoHideHelp = 'On'
    Apply-Language
    $expectedTotal = (TL 'ui.cacheTotal' '') -f '95 B'
    $expectedShaders = (TL 'ui.cacheShaders' '') -f '18 B'
    Assert-Ui ($uiCacheLbl.Text.StartsWith($expectedTotal) -and $uiCacheLbl.ToolTip.Contains($expectedShaders)) 'Translate cache usage on language change'
    Start-SettingsWarmup
    Wait-Ui { !$script:rowTimer.IsEnabled -and !$script:uiReads.Count }
    Assert-Ui ($boxes.Count -eq $choices.Count) 'Idle settings preparation'
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -eq (T 'lbl.ModMenu').Replace('F5','Insert')) 'Language on later rows'
    Assert-Ui ($script:uiRows.ModMenu.Border.ToolTip) 'Hidden help on later rows'
    Assert-Ui ($help.ModMenu -match 'Insert' -and $help.ModMenu -notmatch 'F5|F4') 'Translated VISE default'
    Assert-Ui ($help.Mods -match 'F5.*F6') 'Translated story hotkeys'
    $savedLanguage = $s.Language
    foreach ($lang in $LangShow.Keys) {
        $s.Language = $lang
        Update-ViseMenuLabel
        Assert-Ui ($labels.ModMenu -match 'VISE, Insert' -and $help.ModMenu -match 'Insert' -and (T 'help.Mods') -match 'F5.*F6') "Hotkeys in $lang"
    }
    $s.Language = $savedLanguage
    [void][IO.Directory]::CreateDirectory("$Bin\plugins")
    $menuFile = "$Bin\plugins\vise-menu-settings.json"
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":116}}')
    Update-ViseMenuLabel
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'Insert') 'Launcher default shows its new key before Play'
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":117,"theme":1}}')
    Update-ViseMenuLabel
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'F6' -and $help.ModMenu -match 'F6') 'Custom F6 remains visible'
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":222}}')
    Update-ViseMenuLabel
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'VK 222') 'Unknown key must not display Insert'
    [void][IO.Directory]::CreateDirectory($ViseDir)
    foreach ($tag in 'v0.9.0','v0.9.1') {
        [IO.File]::WriteAllText("$ViseDir\version.txt", $tag)
        foreach ($json in '{"toggle_vk":222}', '{"ui":{"toggle_vk":117,"theme":1}}') {
            [IO.File]::WriteAllText($menuFile, $json)
            Update-ViseMenuLabel
            Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'VISE, Insert' -and $help.ModMenu -match 'Insert') "VISE $tag falls back to Insert for $json"
            Assert-Ui ([IO.File]::ReadAllText($menuFile) -ceq $json) 'Display must leave an unsupported key intact'
        }
    }
    [IO.File]::WriteAllText($menuFile, '{"ui":{"toggle_vk":116,"theme":1}}')
    Update-ViseMenuLabel
    Assert-Ui ($script:uiRows.ModMenu.Label.Text -match 'VISE, F5' -and $help.ModMenu -match 'F5') 'Custom F5 remains valid'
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
    function Show-Msg($text) { $script:prompt = $text; $script:answer }
    $dir = "$AddonDir\AddProne"
    [void][IO.Directory]::CreateDirectory("$dir\files\mods")
    [void][IO.Directory]::CreateDirectory("$dir\yours")
    [IO.File]::WriteAllText("$dir\yours\backup", 'mine')
    [IO.File]::WriteAllText("$dir\version.txt", 'v1')
    [IO.File]::WriteAllText("$dir\files\mods\prone-firing.asi", 'plugin')
    Assert-Ui ($Defaults.AddProne -eq 'Off' -and $s.AddProne -eq 'Off') 'Prone Firing must be opt-in'
    Assert-Ui (Set-Addons $s $false) 'Default mod deployment failed'
    Assert-Ui (![IO.File]::Exists("$fixture\mods\prone-firing.asi")) 'Default deployed Prone Firing'
    $s.AddProne = 'On'; Set-Val 'AddProne'
    Read-Form
    Save-Settings $s
    $savedMods = Load-Settings
    Assert-Ui ($savedMods.AddProne -eq 'On') 'Prone Firing opt-in lost on reload'
    Assert-Ui (Set-Addons $savedMods $false) 'Fixture deployment failed'
    Assert-Ui ([IO.File]::Exists("$fixture\mods\prone-firing.asi")) 'Opt-in failed without VISE'
    Update-AddonButton AddProne
    Assert-Ui ($script:addonButtons.AddProne.Visibility -eq 'Collapsed') 'Bundled mod offers a network update'
    Assert-Ui ($script:addonButtons.AddEmotes.Visibility -eq 'Visible') 'Optional mod lost its install button'
    $delete = $script:deleteButtons.AddProne
    Assert-Ui ($delete.Visibility -eq 'Visible') 'Missing community Delete button'
    $script:gameOpen = $true
    Click-ModButton $delete
    Assert-Ui ((Get-AddonVersion AddProne) -eq 'v1') 'Game-open guard failed'
    $script:gameOpen = $false
    $script:answer = 'No'
    Click-ModButton $delete
    Assert-Ui ($s.AddProne -eq 'On' -and (Get-AddonVersion AddProne)) 'Cancel changed community mod'
    $script:answer = 'Yes'
    $lock = [IO.File]::OpenRead("$fixture\mods\prone-firing.asi")
    try {
        Click-ModButton $delete
        Assert-Ui ((Get-AddonVersion AddProne) -and $delete.Visibility -eq 'Visible') 'Locked file must allow retry'
    } finally { $lock.Dispose() }
    Click-ModButton $delete
    Read-Form
    Assert-Ui ($s.AddProne -eq 'Off' -and (Get-Content $Ini) -contains 'AddProne=Off') 'Deleted mod would reinstall'
    Assert-Ui ($script:addonButtons.AddProne.Visibility -eq 'Visible' -and $script:addonButtons.AddProne.ToolTip -match 'AddProne.zip') 'Deleted mod cannot be installed offline'
    Assert-Ui (!(Get-AddonVersion AddProne) -and ![IO.File]::Exists("$fixture\mods\prone-firing.asi") -and $delete.Visibility -eq 'Collapsed') 'Managed mod still installed'
    Assert-Ui ([IO.File]::Exists("$dir\yours\backup")) 'Lost manual backup'
    function Show-Msg { throw "Unexpected message $args" }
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
    function Get-CimInstance {
        if ($script:failCim) { throw 'CIM unavailable' }
        foreach ($id in $script:deviceIds) { [pscustomobject]@{ PNPDeviceID = $id } }
    }
    function Get-PnpDevice {
        foreach ($id in $script:deviceIds) { [pscustomobject]@{ InstanceId = $id } }
    }
    $bt = '{00001124-0000-1000-8000-00805F9B34FB}_VID&0002054C_PID&0CE6'
    foreach ($fallback in $false, $true) {
        $script:failCim = $fallback
        $script:deviceIds = @("BTHENUM\$bt", 'USB\VID_054C&PID_1234')
        Assert-Ui (!(Test-DualSense)) 'Paired Bluetooth services alone must keep SDL'
        foreach ($id in "HID\$bt", 'USB\VID_054C&PID_0CE6', 'HID\VID&0002054C_PID&0DF2') {
            $script:deviceIds = @("BTHENUM\$bt", $id)
            Assert-Ui (Test-DualSense) "Missing DualSense device $id"
        }
    }
    $script:failCim = $false
    $ReportUrl = ''
    Assert-Ui ((Send-Report 'feedback' 'Offline test' $false).Error -eq 'off') 'Disabled reports must stay offline'
    # Capture the uploaded session without touching a network endpoint.
    [IO.File]::WriteAllText("$Root\logs\settings-20260101-120000.txt", 'paired settings')
    [IO.File]::WriteAllText("$Root\logs\run-20260101-120001.log.err", 'later session')
    $script:crashSession = @{Path="$Root\logs\run-20260101-120000.log.err";BeforeUtc=[DateTime]::UtcNow}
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
    # A child process stands in for the compiler. It reports progress, then waits for this test to end it.
    [IO.File]::WriteAllText("$Bin\jaxe.exe", 'engine')
    [IO.File]::WriteAllText("$fixture\compiler.ps1", @'
[IO.File]::WriteAllText("$PSScriptRoot\compiler-opt.txt", "$env:JAXE_PROBE_OPT")
Start-Sleep -Milliseconds 500  # Let the launcher poll the empty log before the first progress line.
if ([IO.File]::Exists("$PSScriptRoot\summary.txt")) {
    # Both lines can arrive between two polls of the last line.
    [Console]::WriteLine("precompile: Preparing pipelines 4 / 4  100% in 0.3s`ndone: 4 pipeline jobs processed in 1.1s including cache writes")
} elseif ([IO.File]::Exists("$PSScriptRoot\finishing.txt")) {
    [Console]::WriteLine('precompile: Preparing pipelines 4 / 4  100% in 1.0s')
} else {
    [Console]::WriteLine('precompile: Preparing shaders 1 / 4  25% | Preparing pipelines 0 / 9  0%')
}
$end = [DateTime]::UtcNow.AddSeconds(20)
while (![IO.File]::Exists("$PSScriptRoot\compiler-exit.txt") -and [DateTime]::UtcNow -lt $end) { Start-Sleep -Milliseconds 50 }
exit [int][IO.File]::ReadAllText("$PSScriptRoot\compiler-exit.txt")
'@)
    & {
        function Get-Process {}
        function Use-Engine {}
        function Initialize-Cache {}
        function Show-Msg($text) { $script:compileMessage = $text }
        function Start-Process($FilePath, $ArgumentList, $WorkingDirectory, $WindowStyle, $RedirectStandardOutput, $RedirectStandardError, [switch]$PassThru) {
            Microsoft.PowerShell.Management\Start-Process -FilePath powershell -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$fixture\compiler.ps1`"" -PassThru -WindowStyle Hidden -RedirectStandardOutput $RedirectStandardOutput -RedirectStandardError $RedirectStandardError
        }
        Initialize-SettingRow $script:uiRows.ShaderOptimizer
        $compileTool = @($script:compileTools)[0]
        foreach ($phase in 'count', 'summary', 'partial') {
            $exit = if ($phase -eq 'partial') { 5 } else { 0 }
            if ($phase -eq 'summary') { [IO.File]::WriteAllText("$fixture\summary.txt", '') }
            else { [IO.File]::Delete("$fixture\summary.txt") }
            if ($exit -eq 0) { [IO.File]::WriteAllText("$fixture\finishing.txt", '') }
            else { [IO.File]::Delete("$fixture\finishing.txt") }
            [IO.File]::Delete("$fixture\compiler-exit.txt")
            $s.ShaderOptimizer = 'Auto'; Set-Val 'ShaderOptimizer'
            $script:compileSeen = $null; $script:compileMessage = ''
            $probe = New-Object Windows.Threading.DispatcherTimer
            $probe.Interval = [TimeSpan]::FromMilliseconds(50)
            $probe.Add_Tick({
                if ($script:compileSeen -or $uiCompileSub.Text -eq '...') { return }
                $expected = if ($exit -eq 0) { [regex]::Escape((TL 'msg.compileFinishing' 'Finishing shader preparation...')) } else { '1 / 4' }
                Assert-Ui ($uiCompileSub.Text -match $expected) "Expected $expected, got $($uiCompileSub.Text) on $exit"
                $seen = @{ Bar=$uiCompileBar.Visibility; Overlay=$uiBusy.Visibility; Play=$uiPlayBtn.IsEnabled; Tool=$compileTool.IsEnabled
                    Browse=$gb.IsEnabled; Part=$uiCompileDone.Width.Value; Row=$boxes.ShaderOptimizer.IsEnabled }
                $boxes.ShaderOptimizer.SelectedIndex = 1
                $seen.Edited = $s.ShaderOptimizer
                $seen.Job = Invoke-Background { 'ran' } @() 5
                $seen.StillLocked = $script:bgBusy -and !$uiPlayBtn.IsEnabled
                $script:compileSeen = $seen
                [IO.File]::WriteAllText("$fixture\compiler-exit.txt", "$exit")
            })
            $probe.Start()
            try { Start-Compile } finally { $probe.Stop() }
            $seen = $script:compileSeen
            $expectedPart = if ($exit -eq 0) { 1 } else { 0.25 }
            Assert-Ui ($seen -and $seen.Bar -eq 'Visible' -and $seen.Overlay -eq 'Collapsed' -and $seen.Part -eq $expectedPart) "Missing or incorrect inline compile progress at $phase"
            Assert-Ui (!$seen.Play -and !$seen.Tool -and !$seen.Browse -and !$seen.Job -and $seen.StillLocked) 'Play, tools and downloads must wait for the compiler'
            Assert-Ui ($seen.Row -and $seen.Edited -eq 'Original' -and $s.ShaderOptimizer -eq 'Original') 'Settings must accept edits during a compile'
            Assert-Ui ([IO.File]::ReadAllText("$fixture\compiler-opt.txt") -eq 'auto') 'The compiler must keep the switches it started with'
            Assert-Ui ($uiPlayBtn.IsEnabled -and $compileTool.IsEnabled -and $gb.IsEnabled -and !$script:bgBusy -and $uiCompileBar.Visibility -eq 'Collapsed') "Controls stuck after exit code $exit"
            Assert-Ui ($script:compileMessage -and ($exit -eq 0 -or $script:compileMessage -match 'code 5')) "No result shown for exit code $exit"
        }
    }
    'WPF startup, settings, search, profiles, asynchronous reads, navigation and edits during a compile passed'
} finally {
    $env:LOCALAPPDATA = $originalLocal
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
}
