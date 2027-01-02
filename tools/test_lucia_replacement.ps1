# Windows PowerShell -STA. Use an isolated directory and the exported script, with the window off screen.
param([string]$Capture, [string]$Sample)
$ErrorActionPreference = 'Stop'
$caseRoot = Join-Path $env:TEMP ('character-case-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($caseRoot)
$env:LOCALAPPDATA = $caseRoot
foreach ($subdir in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$caseRoot\$subdir") }
python -B "$PSScriptRoot\character_fixture.py" $caseRoot
if ($LASTEXITCODE) { throw 'Fixture creation failed.' }
[IO.File]::WriteAllText("$caseRoot\jaxe.ini", "SmoothOnce=6`nLanguage=English`nMods=Off")
$entry = & "$PSScriptRoot\Export-Launcher.ps1"
$show = [regex]::Match($entry, '(?m)^\$script:uiWin\.Show\(\)\r?$')
if (!$show.Success) { throw 'Cannot find startup boundary.' }
$entry = $entry.Substring(0,$show.Index)
$handler = $entry.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
$entry = $entry.Remove($handler, $entry.IndexOf('$script:ready = $true', $handler) - $handler)
$entry = $entry -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
$entry = $entry.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
$entry = $entry.Replace('try { Update-GameRunning } catch { }', '')
$entry = $entry.Replace('[void]$ui.Dialog.Win.ShowDialog()', '$script:openedPreview = $ui')
[IO.File]::WriteAllText("$caseRoot\launcher.ps1", $entry + "`n} catch { throw }", [Text.UTF8Encoding]::new($true))
. "$caseRoot\launcher.ps1"
$script:gameTimer.Stop()
$script:padTimer.Stop()
$script:cases = 0
function Confirm-Case($ok,$label) {
    if (!$ok) { throw $label }
    $script:cases++
    Write-Output "PASS $label"
}
function Invoke-Click($button) {
    if (!$button.IsEnabled) { throw "Button disabled: $($button.Label.Text)" }
    $button.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
}
function Invoke-FileDrop($target, $routedEvent, [string[]]$paths) {
    $files = [Windows.DataObject]::new()
    $files.SetData([Windows.DataFormats]::FileDrop,$paths)
    # WPF creates these arguments internally on receipt of a shell drop.
    $ctor = [Windows.DragEventArgs].GetConstructors([Reflection.BindingFlags]'NonPublic,Instance')[0]
    $drop = $ctor.Invoke(@($files,[Windows.DragDropKeyStates]::None,[Windows.DragDropEffects]::Copy,$target.psobject.BaseObject,[Windows.Point]::new(1,1)))
    $drop.RoutedEvent = $routedEvent
    $target.RaiseEvent($drop)
    if (!$drop.Handled) { throw 'Drop did not reach the control.' }
}
function Show-FileDialog($picker) { $picker.FileName = $script:picked; return $true }
function Wait-Model($window) {
    $time = [Diagnostics.Stopwatch]::StartNew()
    if (!$window.Busy) { return }
    $frame = [Windows.Threading.DispatcherFrame]::new()
    $poll = [Windows.Threading.DispatcherTimer]::new()
    $poll.Interval = [TimeSpan]::FromMilliseconds(25)
    $poll.Add_Tick({
        if (!$window.Busy -or $time.Elapsed.TotalSeconds -ge 15) { $frame.Continue = $false }
    })
    $poll.Start()
    try { [Windows.Threading.Dispatcher]::PushFrame($frame) }
    finally { $poll.Stop() }
    if ($window.Busy) { throw 'Timed out importing the GLB.' }
}
function Set-Fixture($window, $name) {
    $script:picked = "$caseRoot\$name.glb"
    Invoke-Click $window.Import
    Wait-Model $window
}

Initialize-SettingsPage $pMo
$control = $script:uiRows['LuciaReplacement']
Confirm-Case ($control.Page.Key -eq 'Mods' -and $control.Ctl.Label.Text -eq 'Open preview' -and $control.Border.AllowDrop) 'Mods entry'
Confirm-Case ($script:uiRows['AddProtagonist'].Ctl -and !('JaxePreview.CharacterModel' -as [type])) 'Other mods unaffected and reader still deferred'
Invoke-Click $control.Ctl
$session = $script:openedPreview
Confirm-Case ($session.Dialog.Win.AllowDrop -and !$session.Save.IsEnabled -and !$session.Bend.IsEnabled) 'Empty dialog'
$session.Dialog.Win.Close()
Invoke-FileDrop $control.Border ([Windows.DragDrop]::DropEvent) @("$caseRoot\rig.glb")
$session = $script:openedPreview
Confirm-Case ($session.Busy -and !$session.Dialog.Foot.IsEnabled) 'Row drop starts loading and locks the buttons'
Invoke-FileDrop $session.Dialog.Win ([Windows.DragDrop]::PreviewDropEvent) @("$caseRoot\static.glb")
Wait-Model $session
Confirm-Case ($session.Model.Name -eq 'rig.glb') 'Ignore overlapping drop'
Confirm-Case (!$session.Apply.IsEnabled -and !$session.Studio) 'Incomplete rig and absent renderer keep the basic preview'
Invoke-FileDrop $session.Dialog.Win ([Windows.DragDrop]::PreviewDropEvent) @("$caseRoot\rig.glb","$caseRoot\static.glb")
Confirm-Case (!$session.Busy -and $session.Model.Name -eq 'rig.glb' -and $session.Notice.Text -like 'Choose one*') 'Refuse multiple files'
Invoke-FileDrop $session.Dialog.Win ([Windows.DragDrop]::PreviewDropEvent) @("$caseRoot\static.glb")
Wait-Model $session
Confirm-Case ($session.Model.Name -eq 'static.glb') 'Dialog accepts another drop once idle'
foreach ($invalid in 'multiple','empty') {
    Invoke-FileDrop $session.Dialog.Win ([Windows.DragDrop]::PreviewDropEvent) @("$caseRoot\$invalid.zip")
    Wait-Model $session
    Confirm-Case ($session.Notice.Text -like 'Import failed*' -and $session.Model.Name -eq 'static.glb') "Reject $invalid ZIP"
}
Invoke-FileDrop $session.Dialog.Win ([Windows.DragDrop]::PreviewDropEvent) @("$caseRoot\single.zip")
Wait-Model $session
Confirm-Case ($session.Model.Name -eq 'rig.glb' -and !(Test-Path -LiteralPath "$caseRoot\source")) 'Read one GLB directly from a ZIP'
$session.Clips.SelectedIndex = 1
Confirm-Case ($session.ClipReady -and $session.Time.Maximum -eq 2) 'Read embedded clip duration'
$session.Time.Value = 1
$pose = $session.Mesh.Content.Children[0].Geometry.Positions
Confirm-Case ($pose[0].Y -eq 0 -and [Math]::Abs($pose[1].X-3) -lt 1e-6 -and [Math]::Abs($pose[1].Y-1) -lt 1e-6) 'Spherical interpolation and held translation'
$session.Time.Value = 2
Confirm-Case ($session.Mesh.Content.Children[0].Geometry.Positions[0].Y -eq 1) 'STEP advances at the final key'
$session.Clips.SelectedIndex = 0
Confirm-Case ($session.Mesh.Content -eq $session.Model.Rest -and !$session.Playback.IsEnabled) 'Manual pose restores the unanimated mesh'
Invoke-Click $session.Save
Confirm-Case (!$session.Save.IsEnabled -and ([IO.FileInfo](Get-LuciaPreviewFile)).Length -lt 64+(Get-Item "$caseRoot\rig.glb").Length) 'Save only the embedded GLB and header'
Set-Fixture $session 'rig'
Confirm-Case ($session.Model -and $session.Model.TextureCount -eq 1 -and $session.Model.JointCount -eq 2 -and $session.Joint.SelectedIndex -eq 1) "Read textured two-joint mesh. $($session.Notice.Text)"
$mesh = $session.Mesh.Content.Children[0]
Confirm-Case ($mesh.Geometry.Positions[1].X -eq 4 -and $mesh.Material.Brush.ImageSource.PixelWidth -eq 1) 'Rest position and decoded texture reach WPF'
$session.Bend.Value = 90
$points = $session.Mesh.Content.Children[0].Geometry.Positions
Confirm-Case ($points[0].X -eq 2 -and $points[0].Y -eq 0 -and [Math]::Abs($points[1].X-3) -lt 1e-6 -and [Math]::Abs($points[1].Y-1) -lt 1e-6 -and [Math]::Abs($points[2].X-(3-127/255)) -lt 1e-6) 'Root control, rotated vertex, normalized blend'
$session.Bend.Value = 0
$session.Turn.Value = 90
Confirm-Case ($session.View.Camera.Position.X -gt 3 -and $session.Mesh.Content.Children[0].Geometry.Positions[1].X -eq 4) 'Orbit camera and reset pose'
$session.Turn.Value = 0
foreach ($orientation in 'arms-front','arms-back') {
    Set-Fixture $session $orientation
    $session.Bend.Value = 42
    $points = $session.Mesh.Content.Children[0].Geometry.Positions
    $left = if ($orientation -eq 'arms-front') { 1 } else { -1 }
    Confirm-Case ($session.Model.Name -eq "$orientation.glb" -and $points[0].X*$left -gt 1.6 -and $points[1].X*$left -lt -1.6) "Both forearms bend outward for $orientation"
}
Set-Fixture $session 'rig'
if ($Sample) {
    $script:picked = $Sample
    Invoke-Click $session.Import
    Wait-Model $session
    Confirm-Case ($session.Model.Name -eq [IO.Path]::GetFileName($Sample) -and $session.Bend.IsEnabled) "Articulated sample. $($session.Notice.Text)"
    Confirm-Case ($session.Model.CanTestArms -and $session.Model.MatchedCount -eq 15 -and $session.Joint.SelectedItem -eq 'Both forearms') 'Map both sides of the test rig'
    $rest = $session.Mesh.Content.Bounds
    $session.Bend.Value = 42
    $moved = $session.Mesh.Content.Bounds
    Confirm-Case ($moved.X -lt $rest.X -and $moved.X+$moved.SizeX -gt $rest.X+$rest.SizeX -and [Math]::Abs($moved.SizeY-$rest.SizeY) -lt 1e-5) 'Arms spread while the torso stays upright'
    $session.Turn.Value = 18
    Invoke-Click $session.Apply
    $liveFile=Get-LuciaPreviewFile -Rig
    Confirm-Case ([IO.File]::Exists($liveFile) -and $session.EnabledHint.Visibility -eq 'Visible') "Export animated selection. $($session.Notice.Text)"
    $firstHash=(Get-FileHash -LiteralPath $liveFile).Hash
    $session.Bend.Value=0
    $session.Model.ExportRig($liveFile)
    Confirm-Case ((Get-FileHash -LiteralPath $liveFile).Hash -eq $firstHash) 'Export uses rest space when the preview arm is bent'
    $options=@{ModMenu='On';Multiplayer='Off'}
    Confirm-Case (!(Test-LuciaPlay $options $true $false)) 'Missing plugin disables the overlay'
    [void][IO.Directory]::CreateDirectory("$caseRoot\bin\plugins")
    [IO.File]::WriteAllText("$caseRoot\bin\plugins\jaxe-lucia.asi",'fixture')
    Confirm-Case (Test-LuciaPlay $options $true $false) 'Normal Play enables the selected overlay'
    Confirm-Case (!(Test-LuciaPlay $options $false $false) -and !(Test-LuciaPlay $options $true $true)) 'Missing VISE, recovery or automation skips overlay'
    $options.Multiplayer='On'
    Confirm-Case (!(Test-LuciaPlay $options $true $false)) 'No multiplayer overlay'
    $options.Multiplayer='Off'; $options._Bench=1
    Confirm-Case (!(Test-LuciaPlay $options $true $false)) 'No benchmark overlay'
    [IO.File]::Delete("$caseRoot\bin\plugins\jaxe-lucia.asi")
}
if ($Capture) {
    $surface = $session.Dialog.Win.Content
    $size = [Windows.Size]::new(840,630)
    $surface.Measure($size)
    $surface.Arrange([Windows.Rect]::new($size))
    $surface.UpdateLayout()
    $snapshot = [Windows.Media.Imaging.RenderTargetBitmap]::new(840,630,96,96,[Windows.Media.PixelFormats]::Pbgra32)
    $snapshot.Render($surface)
    $png = [Windows.Media.Imaging.PngBitmapEncoder]::new()
    $png.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($snapshot))
    $out = [IO.File]::Create($Capture)
    try { $png.Save($out) } finally { $out.Dispose() }
}
if ($Sample) { Set-Fixture $session 'rig' }
$good = $session.Model
foreach ($bad in 'cycle','bounds','badjoint','badindex','sparse','short','external') {
    Set-Fixture $session $bad
    Confirm-Case ($session.Model -eq $good -and $session.Notice.Text -like 'Import failed*') "Reject $bad and preserve the preview"
}
$before = (Get-FileHash -LiteralPath "$caseRoot\rig.glb").Hash
Invoke-Click $session.Save
Confirm-Case (!$session.Save.IsEnabled -and (Test-Path -LiteralPath (Get-LuciaPreviewFile))) "Save. $($session.Notice.Text)"
Set-Fixture $session 'static'
Confirm-Case (!$session.Bend.IsEnabled -and $session.Model.JointCount -eq 0 -and $session.Mesh.Content.Children[0].Geometry.Positions[0].X -eq 2) 'Static mesh has no joint controls'
Invoke-Click $session.Save
Confirm-Case (!$session.Save.IsEnabled) "Update saved preview. $($session.Notice.Text)"
$session.Dialog.Win.Close()
Invoke-Click $control.Ctl
$session = $script:openedPreview
Wait-Model $session
Confirm-Case ($session.Model -and $session.Model.Name -eq 'static.glb' -and $session.Model.JointCount -eq 0 -and !$session.Save.IsEnabled) 'Reopen saved selection'
Invoke-Click $session.Reset
Confirm-Case (![IO.File]::Exists((Get-LuciaPreviewFile -Rig))) 'Restore removes the active overlay'
Confirm-Case (!$session.Model -and !(Test-Path -LiteralPath (Get-LuciaPreviewFile)) -and $before -eq (Get-FileHash -LiteralPath "$caseRoot\rig.glb").Hash) 'Reset preserves original file'
Confirm-Case ($s.Mods -eq 'Off' -and !$s.Contains('LuciaReplacement')) 'No changes to gameplay settings'
$unrelated = Get-LuciaPreviewFile
[IO.File]::WriteAllText($unrelated,'Keep this file')
Set-Fixture $session 'rig'
Invoke-Click $session.Save
Confirm-Case ($session.Save.IsEnabled -and [IO.File]::ReadAllText($unrelated) -eq 'Keep this file') 'Save refuses unrelated files'
Invoke-Click $session.Reset
Confirm-Case ([IO.File]::ReadAllText($unrelated) -eq 'Keep this file') 'Restore refuses unrelated files'
foreach ($language in $LangShow.Keys) {
    if ($language -eq 'English') { continue }
    Initialize-LauncherLanguage $language
    $translations = $script:i18n[$language]
    $keys = @($translations.Keys | Where-Object { $_ -like 'lucia.*' -or $_ -like '*.LuciaReplacement' })
    Confirm-Case ($keys.Count -eq 26 -and ($translations['lucia.stats'] -f 1,2,3,4,5,6,7,8) -match '8') "Character strings in $language"
}
$session.Dialog.Win.Close()
Write-Output "$script:cases checks passed"
