# Character geometry stays local. A saved preview is never a gameplay or mod-loader switch.

function Get-LuciaPreviewFile([switch]$Rig) {
    $dir = Join-Path $Root 'character-previews'
    $file = Join-Path $dir 'lucia.jaxepreview'
    if ($Rig) { $file=Join-Path $dir 'lucia.jaxerig' }
    foreach ($item in $dir, $file) {
        if ((Test-Path -LiteralPath $item) -and ([IO.File]::GetAttributes($item) -band [IO.FileAttributes]::ReparsePoint)) {
            throw (TL 'lucia.link' 'Use a local preview folder without links.')
        }
    }
    $file
}

function Set-LuciaView($ui) {
    if (!$ui.Model) { return }
    $angle = $ui.Model.FrontAngle + [double]$ui.Turn.Value * [Math]::PI / 180
    $ui.KeyLight.Direction = [Windows.Media.Media3D.Vector3D]::new(
        [Math]::Cos($angle) - 3*[Math]::Sin($angle), -1.6, -[Math]::Sin($angle) - 3*[Math]::Cos($angle))
    $target = $ui.Model.Center
    $span = $ui.Model.Span
    $offset = [Windows.Media.Media3D.Vector3D]::new([Math]::Sin($angle), 0, [Math]::Cos($angle)) * (3 * $span)
    $camera = [Windows.Media.Media3D.OrthographicCamera]::new()
    $camera.Position = $target + $offset
    $camera.LookDirection = $offset * -1.0
    $camera.UpDirection = [Windows.Media.Media3D.Vector3D]::new(0,1,0)
    $camera.NearPlaneDistance = 0.1 * $span
    $camera.FarPlaneDistance = 6 * $span
    $aspect = $ui.View.ActualWidth / [Math]::Max(1, $ui.View.ActualHeight)
    $camera.Width = 1.16 * $span * [Math]::Max(1, $aspect) / $ui.Zoom
    $ui.View.Camera = $camera
    Show-LuciaFrame $ui
}

function Get-LuciaRenderer {
    Join-Path $Root 'bin\plugins\jaxe-lucia.asi'
}

function Show-LuciaFrame($ui) {
    if (!$ui.Studio -or !$ui.Model -or !$ui.Mesh.Content) { return }
    $w=$ui.View.ActualWidth
    $h=$ui.View.ActualHeight
    if ($w -lt 2 -or $h -lt 2) { return }
    $scale=[Math]::Min(1.5,1450/[Math]::Max($w,$h))
    $angle=$ui.Model.FrontAngle+$ui.Turn.Value*[Math]::PI/180
    try {
        $ui.Photo.Source=$ui.Model.StudioFrame($ui.Mesh.Content,($w*$scale),($h*$scale),$angle,$ui.Zoom)
        $ui.View.Opacity=0
    } catch {
        $ui.Model.StopStudio()
        $ui.Studio=$false
        $ui.Photo.Source=$null
        $ui.View.Opacity=1
        $ui.Notice.Text=$_.Exception.GetBaseException().Message
    }
}

function Set-LuciaPose($ui) {
    if (!$ui.Model -or $ui.Busy) { return }
    try {
        $selection = $ui.Joint.SelectedIndex
        if ($ui.Model.CanTestArms -and $selection -eq $ui.Model.Bones.Count) { $selection = -2 }
        $ui.Mesh.Content = $ui.Model.Pose($selection, $ui.Bend.Value)
        Show-LuciaFrame $ui
    } catch { $ui.Notice.Text = $_.Exception.GetBaseException().Message }
}

function Stop-LuciaClip($ui) {
    $ui.Playback.Stop()
    $ui.Clock.Stop()
    $ui.Play.Label.Text = [string][char]0x25B6
}

function Set-LuciaFrame($ui) {
    if (!$ui.Model -or !$ui.ClipReady) { return }
    try {
        $ui.Mesh.Content = $ui.Model.Frame($ui.Time.Value)
        Show-LuciaFrame $ui
        $ui.ClockText.Text = '{0:F1} / {1:F1} s' -f $ui.Time.Value,$ui.Time.Maximum
    } catch {
        Stop-LuciaClip $ui
        $ui.Notice.Text = $_.Exception.GetBaseException().Message
    }
}

function Select-LuciaClip($ui) {
    if (!$ui.Model) { return }
    Stop-LuciaClip $ui
    $ui.ClipReady = $false
    $ui.Time.Value = 0
    $ui.Play.IsEnabled = $ui.Time.IsEnabled = $false
    $manual = $ui.Clips.SelectedIndex -le 0
    $ui.Manual.Visibility = if ($manual) { 'Visible' } else { 'Collapsed' }
    $ui.Transport.Visibility = if ($manual) { 'Collapsed' } else { 'Visible' }
    $ui.Notice.Text = $ui.Help
    if ($manual) { Set-LuciaPose $ui; return }
    $ui.ClockText.Text = ''
    try {
        $ui.Time.Maximum = $ui.Model.SelectClip($ui.Clips.SelectedIndex-1)
        $ui.Mesh.Content = $ui.Model.Frame(0)
        Show-LuciaFrame $ui
        $ui.ClipReady = $true
        $ui.ClockText.Text = '{0:F1} / {1:F1} s' -f 0,$ui.Time.Maximum
        $ui.Play.IsEnabled = $ui.Time.IsEnabled = $ui.Time.Maximum -gt 0
        $ui.Notice.Text = ''
    } catch {
        $ui.Mesh.Content = $ui.Model.Rest
        $ui.Notice.Text = $_.Exception.GetBaseException().Message
    }
}

function Set-LuciaModel($ui, $model, $saved) {
    Stop-LuciaClip $ui
    if ($ui.Model) { $ui.Model.StopStudio() }
    $ui.Studio=$false
    $ui.Photo.Source=$null
    $ui.View.Opacity=1
    $ui.Model = $null
    $ui.ClipReady = $false
    $ui.Clips.ItemsSource = $null
    $ui.Clips.Visibility = $ui.Transport.Visibility = 'Collapsed'
    $ui.Manual.Visibility = 'Visible'
    $ui.Turn.Value = 0
    $ui.Zoom = 1.0
    $ui.Bend.Value = 0
    $ui.Joint.ItemsSource = $null
    $ui.Mesh.Content = if ($model) { $model.Rest } else { $null }
    $ui.Drop.Visibility = if ($model) { 'Collapsed' } else { 'Visible' }
    $ui.Turn.IsEnabled = [bool]$model
    $ui.Joint.IsEnabled = $ui.Bend.IsEnabled = [bool]($model -and $model.Bones.Count)
    $ui.Save.IsEnabled = [bool]($model -and !$saved)
    $ui.Apply.IsEnabled = [bool]($model -and $model.CanExport)
    $ui.EnabledHint.Visibility='Collapsed'
    try {
        if ([IO.File]::Exists((Get-LuciaPreviewFile -Rig))) { $ui.EnabledHint.Visibility='Visible' }
    } catch { $ui.Apply.IsEnabled=$false }
    if ($model) {
        $ui.Name.Text = $model.Name
        $format = TL 'lucia.stats' "Triangles    {0:N0}`nWeighted vertices    {1:N0} / {2:N0}`nWeighted joints    {3} / {4}`nBase color images    {5}`nAnimation clips    {6}`nMax morph targets    {7}"
        $ui.Stats.Text = $format -f $model.TriangleCount,$model.WeightedVertices,$model.VertexCount,$model.Bones.Count,$model.JointCount,$model.TextureCount,$model.AnimationCount,$model.MorphCount
        $ui.Stats.Text += "`n" + ((TL 'lucia.matches' 'Body names matched    {0} / 15') -f $model.MatchedCount)
        if ($model.CanTestArms) {
            $ui.Joint.ItemsSource = [string[]]($model.Bones + @((TL 'lucia.pair' 'Both forearms')))
            $ui.Joint.SelectedIndex = $model.Bones.Count
        } elseif ($model.Bones.Count) {
            $ui.Joint.ItemsSource = $model.Bones
            $ui.Joint.SelectedIndex = $model.PreferredBone
        }
        if ($model.AnimationCount) {
            $ui.Clips.ItemsSource = [string[]](@((TL 'lucia.manual' 'Manual pose')) + $model.Clips)
            $ui.Clips.Visibility = 'Visible'
            $ui.Clips.SelectedIndex = 0
        }
        $ui.Notice.Text = if (!$model.Bones.Count) { TL 'lucia.static' 'Static mesh. No weighted joints to test.' }
            else { TL 'lucia.test' 'Turn a joint to check which parts move. Scroll over the model to zoom.' }
    } else {
        $ui.Name.Text = TL 'lucia.none' 'No model selected'
        $ui.Stats.Text = ''
        $ui.Notice.Text = ''
    }
    $ui.Help = $ui.Notice.Text
    $ui.Model = $model
    if ($model) {
        try { $ui.Studio=$model.StartStudio((Get-LuciaRenderer)) }
        catch { $ui.Notice.Text=$_.Exception.GetBaseException().Message }
    }
    Set-LuciaView $ui
}

function Start-LuciaImport($ui, [string[]]$paths, [switch]$Saved) {
    if ($ui.Busy) { return }
    try {
        if ($paths.Count -ne 1 -or (!$Saved -and [IO.Path]::GetExtension($paths[0]) -notin '.glb','.zip')) {
            throw (TL 'lucia.pick' 'Choose one GLB or a ZIP containing one GLB.')
        }
        Stop-LuciaClip $ui
        Initialize-CharacterReader
        $ui.Saved = [bool]$Saved
        $ui.Pending = [JaxePreview.CharacterModel]::Open($paths[0], [bool]$Saved)
        $ui.Busy = $true
        $ui.Panel.IsEnabled = $ui.Dialog.Foot.IsEnabled = $false
        $ui.Notice.Text = TL 'lucia.loading' 'Reading model...'
        $ui.Timer.Start()
    } catch { $ui.Notice.Text = $_.Exception.GetBaseException().Message }
}

function Complete-LuciaImport($ui) {
    if (!$ui.Pending -or !$ui.Pending.IsCompleted) { return }
    $ui.Timer.Stop()
    try {
        $model = $ui.Pending.GetAwaiter().GetResult()
        Set-LuciaModel $ui $model $ui.Saved
    } catch {
        $ui.Notice.Text = (TL 'lucia.error' 'Import failed. {0}') -f $_.Exception.GetBaseException().Message
    } finally {
        $ui.Busy = $false
        $ui.Pending = $null
        $ui.Panel.IsEnabled = $ui.Dialog.Foot.IsEnabled = $true
    }
}

function New-LuciaSlider($ui, $label, $min, $max, $panel = $ui.Panel) {
    $caption = New-Tb $label 12.5 'MutedBrush'
    $caption.Margin = '0,14,0,6'
    $slider = [Windows.Controls.Slider]::new()
    $slider.Minimum = $min
    $slider.Maximum = $max
    $slider.Value = 0
    $slider.IsEnabled = $false
    $slider.Tag = $ui
    [Windows.Automation.AutomationProperties]::SetName($slider, $label)
    [void](Add-Kids $panel @($caption, $slider))
    $slider
}

function New-LuciaDialog {
    $dlg = New-UiDialog (T 'lbl.LuciaReplacement') 900 ([Math]::Min(724,[Windows.SystemParameters]::WorkArea.Height)) -Resizable
    $dlg.Win.MinWidth = 680
    $dlg.Win.MinHeight = 490
    $ui = @{ Dialog=$dlg; Zoom=1.0; Panel=(New-Stack); Timer=[Windows.Threading.DispatcherTimer]::new() }
    $ui.Timer.Interval = [TimeSpan]::FromMilliseconds(50)
    $ui.Timer.Tag = $ui
    $ui.Timer.Add_Tick({ Complete-LuciaImport $this.Tag })
    $dlg.Win.Tag = $ui
    $dlg.Win.Add_Closed({
        Stop-LuciaClip $this.Tag
        if ($this.Tag.Model) { $this.Tag.Model.StopStudio() }
        $this.Tag.Playback.Tag = $null
        $this.Tag.Timer.Stop()
        $this.Tag.Timer.Tag = $null
        $this.Tag.Pending = $null
    })

    $layout = New-Grid @('3*','2*') @('Auto','*')
    $banner = New-Tb (TL 'lucia.scope' 'Preview only. Saving a GLB here leaves gameplay unchanged.') 13 'MutedBrush' -Wrap
    $banner.Margin = '0,0,0,14'
    [void]$layout.Children.Add((Set-Cell $banner 0 0 2))
    $stage = New-Card '4'
    $stage.Margin = '0,0,20,0'
    $stage.Child = New-Grid @('*')
    $ui.View = [Windows.Controls.Viewport3D]::new()
    $ui.View.ClipToBounds = $true
    $ui.View.Tag = $ui
    $ui.View.Add_SizeChanged({ Set-LuciaView $this.Tag })
    $ui.View.Add_MouseWheel({
        param($sender, $ev)
        $sender.Tag.Zoom = [Math]::Max(0.4,[Math]::Min(6.0,$sender.Tag.Zoom * [Math]::Pow(1.12,$ev.Delta/120)))
        Set-LuciaView $sender.Tag
        $ev.Handled = $true
    })
    $lights = [Windows.Media.Media3D.Model3DGroup]::new()
    $lights.Children.Add([Windows.Media.Media3D.AmbientLight]::new([Windows.Media.Color]::FromRgb(147,148,154)))
    $ui.KeyLight = [Windows.Media.Media3D.DirectionalLight]::new([Windows.Media.Color]::FromRgb(193,191,187),[Windows.Media.Media3D.Vector3D]::new(1,-2,-3))
    $lights.Children.Add($ui.KeyLight)
    $light = [Windows.Media.Media3D.ModelVisual3D]::new()
    $light.Content = $lights
    $ui.Mesh = [Windows.Media.Media3D.ModelVisual3D]::new()
    $ui.View.Children.Add($light)
    $ui.View.Children.Add($ui.Mesh)
    $ui.Drop = New-Tb (TL 'lucia.drop' 'Drop a GLB or ZIP here') 18 'MutedBrush' 'SemiBold' -Wrap
    $ui.Drop.HorizontalAlignment = 'Center'
    $ui.Drop.VerticalAlignment = 'Center'
    $ui.Photo = [Windows.Controls.Image]::new()
    $ui.Photo.IsHitTestVisible = $false
    $ui.Photo.Stretch = 'Fill'
    [Windows.Media.RenderOptions]::SetBitmapScalingMode($ui.Photo,'HighQuality')
    [void](Add-Kids $stage.Child @($ui.View,$ui.Photo,$ui.Drop))
    [void]$layout.Children.Add((Set-Cell $stage 0 1))

    $ui.Name = New-Tb '' 16 'TextBrush' 'SemiBold' -Wrap
    $ui.Stats = New-Tb '' 13 'MutedBrush' -Wrap
    $ui.Stats.Margin = '0,10,0,4'
    $ui.Stats.LineHeight = 21
    [void](Add-Kids $ui.Panel @($ui.Name,$ui.Stats))
    $ui.Turn = New-LuciaSlider $ui (TL 'lucia.turn' 'Rotate view') -180 180
    $ui.Turn.Add_ValueChanged({ Set-LuciaView $this.Tag })
    $ui.Clips = [Windows.Controls.ComboBox]::new()
    $ui.Clips.Margin = '0,16,0,0'
    $ui.Clips.Tag = $ui
    $ui.Clips.Add_SelectionChanged({ Select-LuciaClip $this.Tag })
    $ui.Transport = New-Grid @('Auto','*','Auto')
    $ui.Transport.Margin = '0,12,0,0'
    $ui.Play = New-Btn ([string][char]0x25B6) 'Btn'
    $ui.Play.Tag = $ui
    $ui.Play.ToolTip = TL 'lucia.play' 'Play or pause clip'
    $ui.Play.Padding = '12,5'
    $ui.Clock = [Diagnostics.Stopwatch]::new()
    $ui.Playback = [Windows.Threading.DispatcherTimer]::new([Windows.Threading.DispatcherPriority]::Background)
    $ui.Playback.Interval = [TimeSpan]::FromMilliseconds(50)
    $ui.Playback.Tag = $ui
    $ui.Playback.Add_Tick({
        $state = $this.Tag
        $next = $state.Time.Value + $state.Clock.Elapsed.TotalSeconds
        $state.Clock.Restart()
        $state.Time.Value = [Math]::Min($state.Time.Maximum,$next)
        if ($next -ge $state.Time.Maximum) { Stop-LuciaClip $state }
    })
    $ui.Play.Add_Click({
        $state = $this.Tag
        if ($state.Playback.IsEnabled) { Stop-LuciaClip $state; return }
        if ($state.Time.Value -ge $state.Time.Maximum) { $state.Time.Value = 0 }
        $this.Label.Text = [string][char]0x23F8
        $state.Clock.Restart()
        $state.Playback.Start()
    })
    $ui.Time = [Windows.Controls.Slider]::new()
    $ui.Time.Margin = '8,0'
    $ui.Time.VerticalAlignment = 'Center'
    $ui.Time.Tag = $ui
    $ui.Time.Add_ValueChanged({ Set-LuciaFrame $this.Tag })
    $ui.ClockText = New-Tb '' 12 'MutedBrush'
    $ui.ClockText.VerticalAlignment = 'Center'
    [void](Add-Kids $ui.Transport @($ui.Play,(Set-Cell $ui.Time 1),(Set-Cell $ui.ClockText 2)))
    $ui.Manual = New-Stack
    [void](Add-Kids $ui.Panel @($ui.Clips,$ui.Transport,$ui.Manual))
    $ui.Joint = [Windows.Controls.ComboBox]::new()
    $ui.Joint.Margin = '0,14,0,0'
    $ui.Joint.Tag = $ui
    $ui.Joint.Add_SelectionChanged({ $this.Tag.Bend.Value = 0 })
    [void]$ui.Manual.Children.Add($ui.Joint)
    $ui.Bend = New-LuciaSlider $ui (TL 'lucia.bend' 'Joint rotation') -90 90 $ui.Manual
    $ui.Bend.Add_ValueChanged({ Set-LuciaPose $this.Tag })
    $ui.Notice = New-Tb '' 13 'TextBrush' -Wrap
    $ui.Notice.Margin = '0,16,6,0'
    [void]$ui.Panel.Children.Add($ui.Notice)
    $ui.Apply=New-Btn (TL 'lucia.apply' 'Use in game (experimental)') 'Btn' 'E7FC'
    $ui.Apply.Tag=$ui
    $ui.Apply.Margin='0,14,0,0'
    $ui.Apply.HorizontalAlignment='Left'
    $ui.EnabledHint=New-Tb (TL 'lucia.enabled' 'Overlay enabled for single-player with VISE. Ctrl+F8 toggles it. Restore default disables it.') 12 'MutedBrush' -Wrap
    $ui.EnabledHint.Margin='0,8,0,0'
    $ui.Apply.Add_Click({
        $state=$this.Tag
        Stop-LuciaClip $state
        try {
            $state.Model.ExportRig((Get-LuciaPreviewFile -Rig))
            $state.EnabledHint.Visibility='Visible'
            $state.Apply.IsEnabled=$false
        } catch { $state.Notice.Text=$_.Exception.GetBaseException().Message }
    })
    if ([IO.File]::Exists((Get-LuciaRenderer)) -and [IO.File]::Exists((Join-Path $Root 'bin\jaxe.exe'))) {
        $banner.Text=TL 'lucia.live' 'Single-player with VISE. The overlay can show through scenery. Save preview leaves gameplay unchanged.'
        [void](Add-Kids $ui.Panel @($ui.Apply,$ui.EnabledHint))
    }
    $scroll = [Windows.Controls.ScrollViewer]::new()
    $scroll.VerticalScrollBarVisibility = 'Auto'
    $scroll.HorizontalScrollBarVisibility = 'Disabled'
    $scroll.Content = $ui.Panel
    [void]$layout.Children.Add((Set-Cell $scroll 1 1))
    [void]$dlg.Body.Children.Add($layout)

    $ui.Import = Add-DialogButton $dlg (TL 'lucia.import' 'Import GLB') 'Btn' {
        $picker = [Microsoft.Win32.OpenFileDialog]::new()
        $picker.Filter = 'GLB / ZIP (*.glb, *.zip)|*.glb;*.zip'
        if (Show-FileDialog $picker) { Start-LuciaImport $this.Tag @($picker.FileName) }
    } 'E8E5'
    $ui.Reset = Add-DialogButton $dlg (TL 'lucia.reset' 'Restore default') 'Btn' {
        try {
            $rig = Get-LuciaPreviewFile -Rig
            if ([IO.File]::Exists($rig)) {
                Initialize-CharacterReader
                [JaxePreview.CharacterModel]::DisableRig($rig)
            }
            $file = Get-LuciaPreviewFile
            if ([IO.File]::Exists($file)) {
                Initialize-CharacterReader
                [JaxePreview.CharacterModel]::Reset($file)
            }
            Set-LuciaModel $this.Tag $null $false
        } catch { $this.Tag.Notice.Text = $_.Exception.GetBaseException().Message }
    }
    $ui.Save = Add-DialogButton $dlg (TL 'lucia.save' 'Save preview') 'BtnAccent' {
        try {
            $this.Tag.Model.Save((Get-LuciaPreviewFile))
            $this.Tag.Notice.Text = TL 'lucia.saved' 'Saved preview'
            $this.IsEnabled = $false
        } catch { $this.Tag.Notice.Text = $_.Exception.GetBaseException().Message }
    }
    foreach ($button in $ui.Import,$ui.Reset,$ui.Save) { $button.Tag = $ui }
    $dlg.Win.AllowDrop = $true
    $dlg.Win.Add_PreviewDragOver({
        param($sender,$ev)
        $ev.Effects = if ($ev.Data.GetDataPresent([Windows.DataFormats]::FileDrop)) { 'Copy' } else { 'None' }
        $ev.Handled = $true
    })
    $dlg.Win.Add_PreviewDrop({
        param($sender,$ev)
        if ($ev.Data.GetDataPresent([Windows.DataFormats]::FileDrop)) {
            Start-LuciaImport $sender.Tag ($ev.Data.GetData([Windows.DataFormats]::FileDrop))
        }
        $ev.Handled = $true
    })
    Set-LuciaModel $ui $null $false
    $ui
}

function Show-LuciaDialog([string[]]$paths = @()) {
    $ui = New-LuciaDialog
    try {
        if ($paths.Count) { Start-LuciaImport $ui $paths }
        elseif ([IO.File]::Exists((Get-LuciaPreviewFile))) { Start-LuciaImport $ui @((Get-LuciaPreviewFile)) -Saved }
    } catch { $ui.Notice.Text = $_.Exception.GetBaseException().Message }
    [void]$ui.Dialog.Win.ShowDialog()
}

function Add-LuciaControl($rec) {
    $rec.Ctl = New-Btn '' 'Btn' 'E8B7'
    Reg-T $rec.Ctl.Label 'lucia.open' 'Open preview'
    $rec.Ctl.Add_Click({ Show-LuciaDialog })
    Add-RowControl $rec $rec.Ctl
    $rec.Border.AllowDrop = $true
    $rec.Border.Add_Drop({
        param($sender,$ev)
        if ($ev.Data.GetDataPresent([Windows.DataFormats]::FileDrop)) {
            $ev.Handled = $true
            Show-LuciaDialog ($ev.Data.GetData([Windows.DataFormats]::FileDrop))
        }
    })
}
