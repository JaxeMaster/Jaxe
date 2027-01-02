# Setting rows fade in a soft accent wash from the left on hover (and out again) instead of switching in one frame.
function Set-RowHover($b, $on) {
    $br = $b.Background
    if ($on) {
        if ($br -isnot [Windows.Media.LinearGradientBrush]) {
            $br = [Windows.Media.LinearGradientBrush]::new()
            $br.StartPoint = '0,0.5'; $br.EndPoint = '1,0.5'; $br.Opacity = 0
            $b.Background = $br
        }
        # The first and last visible rows round their tint to the card's inner corners (card radius 16, 1 px border).
        $first = $last = $null
        foreach ($child in $b.Parent.Children) {
            if ($child.Visibility -ne 'Visible') { continue }
            if (!$first) { $first = $child }
            $last = $child
        }
        $tp = if ($first -eq $b) { 15 } else { 0 }
        $bt = if ($last -eq $b) { 15 } else { 0 }
        $b.CornerRadius = [Windows.CornerRadius]::new($tp, $tp, $bt, $bt)
        $ac = $b.FindResource('AccentBrush').Color; $rh = $b.FindResource('RowHoverBrush').Color
        $c0 = [Windows.Media.Color]::FromArgb(0x40, $ac.R, $ac.G, $ac.B); $c1 = [Windows.Media.Color]::FromArgb(0x14, $ac.R, $ac.G, $ac.B)
        $br.GradientStops.Clear()
        $br.GradientStops.Add([Windows.Media.GradientStop]::new($c0, 0))
        $br.GradientStops.Add([Windows.Media.GradientStop]::new($c1, 0.45))
        $br.GradientStops.Add([Windows.Media.GradientStop]::new([Windows.Media.Color]::FromArgb(0x0C, $rh.R, $rh.G, $rh.B), 1))
    } elseif ($br -isnot [Windows.Media.LinearGradientBrush]) { return }
    if ($script:uiNoAnim) {
        $br.BeginAnimation([Windows.Media.Brush]::OpacityProperty, $null)
        $br.Opacity = [int]$on
        return
    }
    $a = [Windows.Media.Animation.DoubleAnimation]::new(); $a.To = $on; $a.Duration = [TimeSpan]::FromMilliseconds($(if ($on) { 160 } else { 380 }))
    $a.EasingFunction = $script:pageEase
    $br.BeginAnimation([Windows.Media.Brush]::OpacityProperty, $a)
}
# Register every choice for profiles, imports, search and badges. Only create visual
# controls for a page the player opens, or for individual rows shown by a search.
function New-UiRow($sec, [string]$label, [string]$key, $kind = 'text') {
    $script:i18n['English']["lbl.$key"] = [string]$label
    $labels[$key] = T "lbl.$key"
    $rec = [pscustomobject]@{ Key = $key; Page = $sec.Page; Sec = $sec; Index = $sec.Items.Count
        Kind = $kind; Combo = $false; Swatch = $false; Border = $null; Grid = $null; Label = $null
        Hint = $null; Dot = $null; Ctl = $null; Steps = $null; Last = 0; State = ''; AnrLink = $null
        Slider = $null; ProfBtn = $null; ValText = $null; Changed = $false; Base = ''; SearchText = $null }
    [void]$sec.Items.Add($rec)
    $script:uiRows[$key] = $rec
    $keyPage[$key] = $sec.Page.Key
    $rec
}
function Initialize-SettingsPage($pg) {
    foreach ($sec in $pg.Sections) {
        foreach ($rec in $sec.Items) { if (!$rec.Border) { Initialize-SettingRow $rec } }
        Update-RowLines $sec
    }
    if ($pg.Key -eq 'Detail') { Update-LensEffectsView }
}
# If the player stays on Play, prepare the remaining controls in short idle
# slices after first paint. Navigation and search can build any row sooner.
$script:pendingRows = [Collections.Generic.Queue[object]]::new()
$script:rowTimer = [Windows.Threading.DispatcherTimer]::new([Windows.Threading.DispatcherPriority]::ApplicationIdle)
$script:rowTimer.Interval = [TimeSpan]::FromMilliseconds(12)
$script:rowTimer.Add_Tick({
    if ($script:gameRunning -or $script:closing -or $script:searchActive) { $script:rowTimer.Stop(); return }
    if (($script:bgBusy -and !$script:compiling) -or $script:editTimer.IsEnabled) { return }
    $slice = [Diagnostics.Stopwatch]::StartNew()
    while ($script:pendingRows.Count -and $slice.ElapsedMilliseconds -lt 4) {
        $rec = $script:pendingRows.Dequeue()
        if (!$rec.Border) { Initialize-SettingRow $rec }
    }
    if (!$script:pendingRows.Count) { $script:rowTimer.Stop() }
})
function Start-SettingsWarmup {
    foreach ($pg in $script:uiPages) {
        foreach ($sec in $pg.Sections) {
            foreach ($rec in $sec.Items) { if (!$rec.Border) { $script:pendingRows.Enqueue($rec) } }
        }
    }
    if ($script:pendingRows.Count) { $script:rowTimer.Start() }
}
function Initialize-SettingRow($rec) {
    $key = $rec.Key
    $sec = $rec.Sec
    $bd = $script:uiApp.Resources['SettingRow'].LoadContent()
    $dot = $bd.FindName('Changed')
    $dot.ToolTip = (TL 'ui.changed' 'Changed from the default')
    $lt = $bd.FindName('Caption')
    $lt.Text = $labels[$key]
    $hint = $bd.FindName('Hint')
    $hint.Text = Get-HelpHint $key
    if (-not $hint.Text) { $hint.Visibility = 'Collapsed' }
    $bd.Tag = $key
    $bd.Add_MouseEnter({ Set-RowHover $this 1; Set-Desc ([string]$this.Tag) })
    $bd.Add_MouseLeave({ Set-RowHover $this 0 })
    $bd.Add_IsKeyboardFocusWithinChanged({ if ($this.IsKeyboardFocusWithin) { Set-Desc ([string]$this.Tag) } })
    # Search can materialize rows out of declaration order.
    $at = 0
    for ($i = 0; $i -lt $rec.Index; $i++) { if ($sec.Items[$i].Border) { $at++ } }
    $sec.Rows.Children.Insert($at, $bd)
    $rec.Border = $bd; $rec.Grid = $bd.Child; $rec.Label = $lt; $rec.Hint = $hint; $rec.Dot = $dot
    if ($rec.Changed) { $dot.Visibility = 'Visible' }
    if ($script:adviceByKey -and $script:adviceByKey[$key]) { Set-AdviceMarker $rec $script:adviceByKey[$key] }
    if ($rec.Kind -eq 'choice') { New-ChoiceControl $rec }
    elseif ($rec.Kind -eq 'slider') { New-SliderControl $rec }
    elseif ($key -eq 'LuciaReplacement') { Add-LuciaControl $rec }
    if ($ModCatalog.Contains($key)) { Add-AddonButton $rec }
    if ($key -in 'Upscaler','FrameGen') {
        $rec.AnrLink = New-Btn 'ANR SDK 0.2.1' 'Btn' 'E8A7'
        $rec.AnrLink.HorizontalAlignment = 'Left'
        $rec.AnrLink.Margin = '0,6,0,0'
        $rec.AnrLink.Add_Click({
            $url = 'https://github.com/apex-compute/ANR/releases/tag/v0.2.1'
            try { Start-Process -FilePath $url -ErrorAction Stop }
            catch { Show-Toast $url 'E946' }
        })
        [void]$hint.Parent.Children.Add($rec.AnrLink)
        Update-AnrView $key
    }
    if ($key -eq 'FrameGen') {
        $script:fgUpdate = New-Btn '' 'Btn' 'E896'
        Reg-T $script:fgUpdate.Label 'btn.updateFg' 'Get latest NoExcuse-FG'
        $script:fgUpdate.HorizontalAlignment = 'Left'
        $script:fgUpdate.Margin = '0,6,0,0'
        $script:fgUpdate.Add_Click({ Request-NoExcuseFg })
        [void]$hint.Parent.Children.Add($script:fgUpdate)
        Update-NoExcuseFgView
    }
    if ($key -eq 'NoExcuseMode') {
        $button = New-Btn '' 'Btn' 'E8A7'
        Reg-T $button.Label 'btn.getNoExcuse' 'Get NoExcuse-SR'
        $button.HorizontalAlignment = 'Left'
        $button.Margin = '0,6,0,0'
        $button.Add_Click({ Open-NoExcuseSetup })
        [void]$hint.Parent.Children.Add($button)
        $script:getNoExcuseButton = $button
        Update-NoExcuseView
    }
    if ($key -eq 'FsrVersion') { $rec.Ctl.IsEnabled = $s.Upscaler -notin 'FSR 4.1.2 Lite (Experimental)','DittoSR (Experimental)','ANR SR (Experimental)','ANR RR (Experimental)','NoExcuse-SR','FSR 4 INT8 Exact (RX 6000/7000)','FSR 4 FP8 Exact (RX 9000)' }
    if ($key -eq 'UpscaleQuality') { $rec.Ctl.IsEnabled = $s.Upscaler -notin 'Off','Game' }
    if ($key -eq 'ShaderOptimizer') { Update-ShaderOptimizerView (Select-PlayEngine $hw $s) }
    if ($key -eq 'LensEffects') { Update-LensEffectsView }
    if ($script:autoHideApplied) { Set-RowHelp $rec $true }
}
function Add-RowControl($rec, $el) {
    $el.VerticalAlignment = 'Center'
    [void]$rec.Grid.Children.Add((Set-Cell $el 1))
}
function Get-OptDisplay([string]$key, [string]$v) {
    if ($key -eq 'Language') { return (Get-LangLabel $v) }
    if ($key -eq 'Theme') { return $v }
    if ($key -eq 'Window' -and $v -eq 'Fullscreen') {
        return ('{0} ({1})' -f (TL 'opt.Fullscreen' 'Fullscreen'), (TL 'opt.Borderless' 'Borderless'))
    }
    if ($key -eq 'AmdNrQuickNr' -and $v -eq 'On') { return 'AMD-NR' }
    if ($key -eq 'AmdNrQuickNr' -and $v -eq 'Native Mochi') { return (T 'nr.native') }
    # Option values already contain the English labels, including any star.
    if ($s.Language -eq 'English') { return $v }
    $hasStar = ($v.Length -gt 0 -and $v.StartsWith($Star))
    $plain = if ($hasStar) { $v.Substring($Star.Length) } else { $v }
    $shown = TL ('opt.' + $plain) $plain
    if ($hasStar) { return ($Star + $shown) }
    $shown
}
function Add-Choice($sec, [string]$label, [string]$key, $items, [switch]$Combo, [switch]$Swatch) {
    $rec = New-UiRow $sec $label $key 'choice'
    $rec.Combo = [bool]$Combo; $rec.Swatch = [bool]$Swatch
    $choices[$key] = [string[]]$items
    $rec.Base = Get-BaseVal $key
    Set-Val $key
}
function New-ChoiceControl($rec) {
    $key = $rec.Key; $items = $choices[$key]
    $Combo = $rec.Combo; $Swatch = $rec.Swatch
    $isToggle = $items.Count -eq 2 -and $items -contains 'Off' -and $items -contains 'On'
    $longest = 0
    if (!$Combo -and $items.Count -le 5) {
        foreach ($item in $items) { $longest = [math]::Max($longest, $item.Length) }
    }
    if ($Swatch) {
        $rec.Kind = 'swatch'
        $c = [Windows.Controls.ListBox]::new(); $c.Style = Sty 'Swatches'
        foreach ($it in $items) {
            $p = $script:uiThemes[$it]
            $li = [Windows.Controls.ListBoxItem]::new(); $li.Tag = $it; $li.ToolTip = $it
            $sg = [Windows.Controls.Grid]::new()
            $e1 = [Windows.Shapes.Ellipse]::new(); $e1.Fill = New-UiBrush $p[2]; $e1.StrokeThickness = 1; $e1.Stroke = New-UiBrush $p[6]
            $e2 = [Windows.Shapes.Ellipse]::new(); $e2.Width = 14; $e2.Height = 14
            $e2.Fill = New-UiBrush $p[10]
            [void](Add-Kids $sg @($e1, $e2))
            $li.Content = $sg
            [void]$c.Items.Add($li)
        }
        $c.Add_SelectionChanged({ param($snd, $ev) if ($snd.SelectedIndex -lt 0) { return }; $r = $script:uiRows[[string]$snd.Tag]; $r.ValText.Text = [string]$snd.SelectedItem.Tag; Invoke-RowChanged ([string]$snd.Tag) })
        $vt = New-Tb '' 13 'MutedBrush' 'SemiBold'; $vt.VerticalAlignment = 'Center'; $vt.Margin = '0,0,12,0'; $vt.MinWidth = 64; $vt.TextAlignment = 'Right'
        $rec.ValText = $vt
        $wrapP = Add-Kids (New-Stack 'Horizontal') @($vt, $c)
        Add-RowControl $rec $wrapP
    } elseif ($isToggle -and -not $Combo) {
        $rec.Kind = 'toggle'
        $c = [Windows.Controls.CheckBox]::new(); $c.Style = Sty 'Toggle'; $c.HorizontalAlignment = 'Right'
        $c.Add_Checked({ Invoke-RowChanged ([string]$this.Tag) }); $c.Add_Unchecked({ Invoke-RowChanged ([string]$this.Tag) })
        $c.Add_PreviewKeyDown({ param($snd, $ev)
            if ($ev.Key -eq 'Left') { $snd.IsChecked = $false; $ev.Handled = $true }
            elseif ($ev.Key -eq 'Right') { $snd.IsChecked = $true; $ev.Handled = $true } })
        Add-RowControl $rec $c
    } elseif (-not $Combo -and (($items.Count -le 4 -and $longest -le 12) -or ($items.Count -eq 5 -and $longest -le 8))) {
        $rec.Kind = 'seg'
        $c = [Windows.Controls.ListBox]::new(); $c.Style = Sty 'Seg'
        foreach ($it in $items) {
            $li = [Windows.Controls.ListBoxItem]::new(); $li.Tag = $it; $li.Content = (Get-OptDisplay $key $it)
            [void]$c.Items.Add($li)
        }
        $c.Width = [math]::Min($script:uiCtlW, [math]::Max(190, 96 * $items.Count)); $c.HorizontalAlignment = 'Right'
        $c.Add_SelectionChanged({ param($snd, $ev)
            if ($snd.SelectedIndex -lt 0) { if (-not $script:uiSetting) { Set-Val ([string]$snd.Tag) }; return }
            Invoke-RowChanged ([string]$snd.Tag) })
        Add-RowControl $rec $c
    } else {
        $rec.Kind = 'combo'
        $c = [Windows.Controls.ComboBox]::new(); $c.Width = $script:uiCtlW; $c.HorizontalAlignment = 'Right'
        foreach ($it in $items) {
            $ci = [Windows.Controls.ComboBoxItem]::new(); $ci.Tag = $it; $ci.Content = (Get-OptDisplay $key $it)
            [void]$c.Items.Add($ci)
        }
        $c.Add_SelectionChanged({ param($snd, $ev) if ($snd.SelectedIndex -ge 0) { Invoke-RowChanged ([string]$snd.Tag) } })
        Add-RowControl $rec $c
    }
    $c.Tag = $key
    $rec.Ctl = $c
    $boxes[$key] = $c
    Set-Val $key
}
function Get-SliderText($key, $v) {
    if ($key -eq 'CameraFov') {
        if ($v -eq 'Default') { return (Get-OptDisplay $key $v) }
        return ([string]$v + [char]0xD7)
    }
    if ($v -eq 'Profile' -and $key -eq 'D_lens_flare_intensity') { return '100%' }
    if ($v -eq 'Profile') { return (TL 'opt.Profile' 'Profile') }
    if ($v -eq 'off') { return (TL 'ui.sliderOff' '0% (Off)') }
    $d = 0.0
    if (-not [double]::TryParse([string]$v, [Globalization.NumberStyles]::Float, [Globalization.CultureInfo]::InvariantCulture, [ref]$d)) { return [string]$v }
    if ($key -eq 'D_exposure') { return ($d.ToString('+0.00;-0.00;0.00', [Globalization.CultureInfo]::InvariantCulture) + ' EV') }
    ([string][math]::Round($d * 100)) + '%'
}
function Add-Slider($sec, [string]$label, [string]$key, $items) {
    $rec = New-UiRow $sec $label $key 'slider'
    $choices[$key] = [string[]]$items
    $rec.Base = Get-BaseVal $key
    Set-Val $key
}
function New-SliderControl($rec) {
    $key = $rec.Key; $items = $choices[$key]
    $rec.Steps = @($items -ne 'Profile')
    $rec.Last = if ($key -eq 'D_exposure') { [math]::Max(0, [array]::IndexOf($rec.Steps, '0.0')) } else { 0 }
    $g = New-Grid @('Auto', '*', '84'); $g.Width = $script:uiCtlW
    $pb = New-Btn 'Profile' 'Pill'; $pb.Tag = $key; $pb.Margin = '0,0,14,0'
    if ($items -notcontains 'Profile') { $pb.Visibility = 'Collapsed' }
    Reg-T $pb.Label 'opt.Profile' 'Profile'
    $pb.Add_Click({
        $r = $script:uiRows[[string]$this.Tag]
        # Gamepad confirm also invokes this action on a slider without a Profile button.
        if ($r.Key -eq 'CameraFov') { Set-SliderState $r 'Default' }
        elseif ($r.State -eq 'Profile') { Set-SliderState $r ([string]$r.Steps[$r.Last]) }
        else { Set-SliderState $r 'Profile' }
        Invoke-RowChanged $r.Key
    })
    $sl = [Windows.Controls.Slider]::new(); $sl.Style = Sty 'Sld'
    $sl.Minimum = 0; $sl.Maximum = [math]::Max(1, $rec.Steps.Count - 1); $sl.TickFrequency = 1; $sl.IsSnapToTickEnabled = $true; $sl.IsMoveToPointEnabled = $true
    $sl.SmallChange = 1; $sl.LargeChange = 1; $sl.Tag = $key; $sl.VerticalAlignment = 'Center'
    $sl.Add_ValueChanged({ if ($script:uiSetting) { return }; $r = $script:uiRows[[string]$this.Tag]; Set-SliderState $r ([string]$r.Steps[[int][math]::Round($this.Value)]); Invoke-RowChanged $r.Key })
    # A click on the slider while it follows the profile takes it off the profile, at the last value.
    $sl.Add_PreviewMouseLeftButtonDown({ $r = $script:uiRows[[string]$this.Tag]; if ($r.State -eq 'Profile') { Set-SliderState $r ([string]$r.Steps[$r.Last]); Invoke-RowChanged $r.Key } })
    $vt = New-Tb '' 13 'TextBrush' 'SemiBold'; $vt.TextAlignment = 'Right'; $vt.VerticalAlignment = 'Center'; $vt.FontFamily = Sty 'Mono'
    [void]$g.Children.Add($pb); [void]$g.Children.Add((Set-Cell $sl 1)); [void]$g.Children.Add((Set-Cell $vt 2))
    $rec.Slider = $sl; $rec.ProfBtn = $pb; $rec.ValText = $vt; $rec.Ctl = $sl
    Add-RowControl $rec $g
    $boxes[$key] = $sl
    Set-Val $key
}
function Set-SliderState($rec, [string]$v) {
    $rec.State = $v
    $prev = $script:uiSetting; $script:uiSetting = $true
    try {
        if ($v -eq 'Profile' -and $rec.Key -eq 'D_lens_flare_intensity') { $rec.Last = [array]::IndexOf($rec.Steps, '1.0') }
        if ($v -ne 'Profile') { $ix = [array]::IndexOf($rec.Steps, $v); if ($ix -ge 0) { $rec.Last = $ix } }
        $rec.Slider.Value = $rec.Last
    } finally { $script:uiSetting = $prev }
    $prof = ($v -eq 'Profile')
    $rec.Slider.Opacity = $(if ($prof) { 0.4 } else { 1.0 })
    $rec.ProfBtn.Style = Sty $(if ($prof) { 'PillOn' } else { 'Pill' })
    $rec.ValText.Text = Get-SliderText $rec.Key $v
    Res $rec.ValText 'Foreground' $(if ($prof) { 'MutedBrush' } else { 'TextBrush' })
}
