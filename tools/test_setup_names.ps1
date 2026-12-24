# Run in an STA process. Drive the Play rows and the modal editor in an isolated launcher.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$RestartFile)
$ErrorActionPreference = 'Stop'
$fixture = Join-Path $env:TEMP ('jaxe-setups-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Setup($ok, $case) { if (!$ok) { throw $case } }
function Invoke-SetupButton($button) {
    $button.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
}
function Edit-SetupLabel($label, $expected, $value, [switch]$Keyboard, [switch]$Cancel) {
    $script:opened = $false
    # Let the real ShowDialog run its dispatcher. A disconnected handler must fail the test.
    $op = $label.Dispatcher.BeginInvoke([Action]{
        $win = [Windows.Application]::Current.Windows | Where-Object IsVisible | Select-Object -First 1
        if (!$win) { return }
        try {
            $script:opened = $true
            $box = $win.Tag
            Assert-Setup ($box.Text -ceq $expected) "Unexpected initial name '$($box.Text)'"
            $box.Text = $value
            $buttons = $win.Content.Child.Children[2].Children
            Assert-Setup $buttons[1].IsDefault 'Enter should confirm the edit'
            if ($Cancel) { Invoke-SetupButton $buttons[0] } else { Invoke-SetupButton $buttons[1] }
        } finally { if ($win.IsVisible) { $win.Close() } }
    }, [Windows.Threading.DispatcherPriority]::ApplicationIdle)
    if ($Keyboard) {
        $source = [Windows.Interop.HwndSource]::new(0,0,0,0,0,'Setup test',[IntPtr]::Zero)
        try {
            $event = [Windows.Input.KeyEventArgs]::new([Windows.Input.Keyboard]::PrimaryDevice,$source,0,'F2')
            $event.RoutedEvent = [Windows.UIElement]::KeyDownEvent
            $label.RaiseEvent($event)
        } finally { $source.Dispose() }
    } else {
        $event = [Windows.Input.MouseButtonEventArgs]::new([Windows.Input.Mouse]::PrimaryDevice,0,'Left')
        $event.RoutedEvent = [Windows.UIElement]::MouseLeftButtonDownEvent
        $event.GetType().GetProperty('ClickCount').GetSetMethod($true).Invoke($event, [object[]]@(2))
        $label.RaiseEvent($event)
    }
    [void]$op.Abort()
    Assert-Setup $script:opened 'The saved setup label did not open the rename editor'
}
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache','data') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nResolution=1080p`nLanguage=English`nDiscordPresence=Off")
    [IO.File]::WriteAllText("$fixture\data\save.dat", 'untouched')
    $custom = 'Quality ' + [char]0x2605 + ' 1440p'
    if ($RestartFile) { [IO.File]::Copy($RestartFile, "$fixture\profiles.json") }
    else {
        [IO.File]::WriteAllText("$fixture\profiles.json", @'
{"Slot1":{"Settings":{"Resolution":"720p"}},"Slot4":{"Profile":"Auto","Saved":"2026-12-19T13:15:30","Settings":{"Resolution":"1440p"}}}
'@)
    }
    # Omit desktop integration, hardware probes and the main message loop.
    Add-Type -TypeDefinition 'namespace jaxeLauncher { public static class DiscordPresence {} }'
    $source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
    $source = $source.Substring(0,$source.LastIndexOf('$script:uiWin.Show()'))
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    $source = $source.Remove($handler,$source.IndexOf('$script:ready = $true',$handler) - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s','').Replace('try { Update-GameRunning } catch { }','')
    $source = $source.Replace('$hw = Get-Hardware', '$hw = @{Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true}')
    $source = $source.Replace('$w.WindowStartupLocation = ''CenterScreen''', '$w.WindowStartupLocation = ''Manual''; $w.Left = -20000')
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source + "`n} catch { throw }", [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $script:padTimer.Stop()
    function Show-Msg { $script:warning = "$args" }
    $row4 = $script:uiSlots[3]
    if ($RestartFile) {
        Assert-Setup ($row4.Name.Text -ceq $custom) 'Name lost on restart'
        Invoke-SetupButton $row4.Load
        Assert-Setup ((Get-Launch $hw $s).Game.resolution -eq '1920x1080') 'Overwritten setup no longer launches at 1080p'
        'PASS restart and load overwritten setup'
        return
    }
    $before = [IO.File]::ReadAllText($Ini)
    Assert-Setup ($row4.Name.Text -eq 'Slot 4' -and !$script:uiSlots[1].Load.IsEnabled) 'Bad initial slots'
    Edit-SetupLabel $row4.Name '' "  $custom  "
    Assert-Setup ($row4.Name.Text -ceq $custom -and $row4.Name.Focusable -and !$script:uiSlots[1].Name.Focusable) 'Wrong name or keyboard access'
    Assert-Setup ([IO.File]::ReadAllText($Ini) -ceq $before -and $s.Resolution -eq '1080p' -and
        [IO.File]::ReadAllText("$fixture\data\save.dat") -eq 'untouched') 'Rename changed live settings or saves'
    $named = [IO.File]::ReadAllText($ProfFile)
    $saved = (Get-ProfileSlots).Slot4
    Assert-Setup ($saved.Settings.Resolution -eq '1440p' -and $saved.Profile -eq 'Auto' -and
        $row4.State.Text -match '2026-12-19  13:15') 'Rename changed the saved settings or time'
    Edit-SetupLabel $row4.Name $custom 'discard' -Keyboard -Cancel
    Assert-Setup ([IO.File]::ReadAllText($ProfFile) -ceq $named -and $row4.Name.Text -ceq $custom) 'Cancel wrote the edit'
    Assert-Setup (!$script:warning) "Unexpected warning $script:warning"
    $locked = [IO.File]::Open($ProfFile, 'Open', 'Read', 'Read')
    try { Edit-SetupLabel $row4.Name $custom 'blocked' -Keyboard }
    finally { $locked.Dispose() }
    Assert-Setup ($script:warning -and [IO.File]::ReadAllText($ProfFile) -ceq $named -and
        $row4.Name.Text -ceq $custom -and ![IO.Directory]::GetFiles($fixture,'profiles.json.*.tmp').Count) 'Failed rename damaged the setups'
    $script:warning = $null
    Invoke-SetupButton $row4.Save
    Assert-Setup ($row4.Name.Text -ceq $custom) 'Overwrite discarded the name'
    $exe = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    & $exe -NoProfile -STA -File $PSCommandPath -Launcher $Launcher -RestartFile $ProfFile
    if ($LASTEXITCODE) { throw 'Restart failed' }
    Invoke-SetupButton $script:uiSlots[0].Load
    Assert-Setup ((Get-Launch $hw $s).Game.resolution -eq '1280x720') 'Legacy slot lost its resolution'
    $s.Language = $LangEs
    Apply-Language
    Assert-Setup ($row4.Name.Text -ceq $custom) 'Language switch changed the custom name'
    Edit-SetupLabel $row4.Name $custom '   ' -Keyboard
    Assert-Setup ($row4.Name.Text -ceq 'Ranura 4') 'Clearing the name did not restore the localized label'
    Edit-SetupLabel $row4.Name '' '' -Keyboard
    foreach ($lang in $LangShow.Keys) {
        $s.Language = $lang
        Update-SlotButtons
        Assert-Setup ($row4.Name.Text -ceq "$(T 'slot.word') 4") "Stale fallback for $lang"
        foreach ($key in 'slot.rename','slot.hint','slot.reset','slot.cancel') {
            Assert-Setup $script:i18n[$lang][$key] "Missing $key in $lang"
        }
    }
    Assert-Setup (!$script:warning) "Unexpected warning $script:warning"
    [IO.File]::WriteAllText($ProfFile, '{"Slot1":')
    Invoke-SetupButton $row4.Save
    Assert-Setup ($script:warning -and [IO.File]::ReadAllText($ProfFile) -ceq '{"Slot1":') 'Save replaced an unreadable setup file'
    'PASS double-click, F2, cancel, overwrite, legacy load, settings, saves, localized fallback and file errors'
} finally {
    $env:LOCALAPPDATA = $originalLocal
    foreach ($job in $script:uiReads.Values) { try { $job.Ps.Stop(); $job.Ps.Dispose() } catch {} }
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-setups-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
}
