# WPF can share frozen timelines across pages. Stop at the base values so
# a finished transition no longer overrides subsequent visibility changes.
$script:pageEase = [Windows.Media.Animation.CubicEase]::new()
$script:pageEase.EasingMode = 'EaseOut'
$script:pageEase.Freeze()
$duration = [Windows.Duration]::new([TimeSpan]::FromMilliseconds(150))
$script:pageFade = [Windows.Media.Animation.DoubleAnimation]::new(0.7, 1, $duration)
$script:pageSlide = [Windows.Media.Animation.DoubleAnimation]::new(6, 0, $duration)
foreach ($animation in $script:pageFade, $script:pageSlide) {
    $animation.EasingFunction = $script:pageEase
    $animation.FillBehavior = 'Stop'
    $animation.Freeze()
}
function Start-PageAnim($el) {
    $el.Opacity = 1
    if ($script:uiNoAnim) {
        $el.BeginAnimation([Windows.UIElement]::OpacityProperty, $null)
        $el.RenderTransform = $null
        return
    }
    if ($el.RenderTransform -isnot [Windows.Media.TranslateTransform]) {
        $el.RenderTransform = [Windows.Media.TranslateTransform]::new()
    }
    $el.BeginAnimation([Windows.UIElement]::OpacityProperty, $script:pageFade)
    $el.RenderTransform.BeginAnimation([Windows.Media.TranslateTransform]::YProperty, $script:pageSlide)
}

# ---- pages and navigation ----
# Display order; the keys are the pages' English names (their texts: nav.<key>, page.<key>.title / .sub).
$script:uiPages = [Collections.ArrayList]::new()
$script:uiCurPage = 0
$script:searchActive = $false
function New-UiPage([string]$key, [string]$sub, [string]$glyph, [bool]$settings = $false) {
    $panel = New-Stack; $panel.Visibility = 'Collapsed'
    $head = New-Grid @('*', 'Auto'); $head.Margin = '0,8,0,26'
    $hs = New-Stack
    $tl = New-Tb $key 32 'TextBrush' 'SemiBold'; $tl.FontFamily = Sty 'Display'
    Reg-T $tl "page.$key.title" $key
    $sl = New-Tb $sub 14.5 'MutedBrush' -Wrap; $sl.Margin = '1,6,0,0'
    Reg-T $sl "page.$key.sub" $sub
    [void](Add-Kids $hs @($tl, $sl))
    $acts = New-Stack 'Horizontal'; $acts.VerticalAlignment = 'Bottom'
    [void]$head.Children.Add($hs); [void]$head.Children.Add((Set-Cell $acts 1))
    # While searching, each settings page shows only a small tag above its hits.
    $sh = New-Stack 'Horizontal'; $sh.Margin = '4,6,0,12'; $sh.Visibility = 'Collapsed'
    $shg = New-Glyph $glyph 13 'AccentBrush'; $shg.Margin = '0,0,10,0'
    $sht = New-Tb (T "nav.$key") 12 'AccentBrush' 'Bold'
    [void](Add-Kids $sh @($shg, $sht))
    $bodyP = New-Stack
    [void](Add-Kids $panel @($head, $sh, $bodyP))
    [void]$uiPagesHost.Children.Add($panel)
    $pg = [pscustomobject]@{
        Key = $key; Glyph = $glyph; Settings = $settings; RowsReady = $false
        Panel = $panel; Head = $head; Acts = $acts; SearchHead = $sh; SearchTitle = $sht; Body = $bodyP
        Sections = [Collections.ArrayList]::new(); Index = $script:uiPages.Count
        Nav = $null; Badge = $null; BadgeText = $null; NavIcon = $null; NavText = $null
    }
    [void]$script:uiPages.Add($pg)
    New-NavItem $pg
    $pg
}
function New-NavItem($pg) {
    $rb = [Windows.Controls.RadioButton]::new()
    $rb.Style = Sty 'Nav'; $rb.GroupName = 'jaxeNav'; $rb.Tag = $pg.Index
    $g = New-Grid @('30', '*', 'Auto')
    $ic = New-Glyph $pg.Glyph 15 'FaintBrush'
    $tx = [Windows.Controls.TextBlock]::new(); $tx.VerticalAlignment = 'Center'
    $tx.Text = T ('nav.' + $pg.Key)
    # The number of settings changed on the page: plain text, right-aligned.
    $bd = [Windows.Controls.Border]::new(); $bd.Visibility = 'Collapsed'; $bd.VerticalAlignment = 'Center'
    $bt = New-Tb '' 12 'FaintBrush'; $bt.HorizontalAlignment = 'Right'; $bd.Child = $bt
    [void]$g.Children.Add($ic); [void]$g.Children.Add((Set-Cell $tx 1)); [void]$g.Children.Add((Set-Cell $bd 2))
    $rb.Content = $g
    $rb.Add_Checked({ if (-not $script:uiSetting) { Select-Page ([int]$this.Tag) } })
    $grp = switch ($pg.Key) { 'Graphics' { @('nav.grpSettings', 'Settings') } 'Tools' { @('nav.grpMore', 'More') } default { $null } }
    if ($grp) {
        $gl = New-Tb $grp[1] 11.5 'FaintBrush' 'SemiBold'; $gl.Margin = '24,18,0,6'
        Reg-T $gl $grp[0] $grp[1]
        [void]$uiNavHost.Children.Add($gl)
    }
    [void]$uiNavHost.Children.Add($rb)
    $pg.Nav = $rb; $pg.Badge = $bd; $pg.BadgeText = $bt; $pg.NavIcon = $ic; $pg.NavText = $tx
    $hk = $pg.Index + 1
    $rb.ToolTip = "$(T ('nav.' + $pg.Key))  ($hk)"
}
# The selected tab's pill (fill + accent edge) is one shape on a canvas behind the tabs: on a page switch it glides to
# the new tab instead of jumping. It fades out while a search has no tab selected.
function Move-NavInd([bool]$now = $false) {
    $cv = $uiNavHost.Parent.Children[0]
    if (-not $script:navInd) {
        $ind = [Windows.Controls.Grid]::new(); $ind.IsHitTestVisible = $false; $ind.Opacity = 0
        $bg = [Windows.Controls.Border]::new(); $bg.CornerRadius = 11; Res $bg 'Background' 'Surface2Brush'
        $bar = [Windows.Controls.Border]::new(); $bar.CornerRadius = 11; $bar.BorderThickness = '3,0,0,0'; Res $bar 'BorderBrush' 'AccentGradVBrush'
        [void]$ind.Children.Add($bg); [void]$ind.Children.Add($bar)
        $ind.RenderTransform = [Windows.Media.TranslateTransform]::new()
        [void]$cv.Children.Add($ind); $script:navInd = $ind; $script:navIndHidden = $true
    }
    $ind = $script:navInd
    $pg = $script:uiPages[$script:uiCurPage]
    if ($script:searchActive -or !$pg -or !$pg.Nav -or $pg.Nav.ActualHeight -le 0) {
        $ind.Opacity = 0
        $script:navIndHidden = $true
        return
    }
    $ind.Opacity = 1
    if ($script:navIndHidden) { $now = $true; $script:navIndHidden = $false }
    $p = $pg.Nav.TransformToVisual($cv).Transform([Windows.Point]::new(0, 0))
    $ind.Width = $pg.Nav.ActualWidth; $ind.Height = $pg.Nav.ActualHeight
    [Windows.Controls.Canvas]::SetLeft($ind, $p.X)
    $tt = $ind.RenderTransform
    if ($now -or $script:uiNoAnim) { $tt.BeginAnimation([Windows.Media.TranslateTransform]::YProperty, $null); $tt.Y = $p.Y }
    else {
        $a = [Windows.Media.Animation.DoubleAnimation]::new()
        $a.To = $p.Y
        $a.Duration = [TimeSpan]::FromMilliseconds(160)
        $a.EasingFunction = $script:pageEase
        $tt.BeginAnimation([Windows.Media.TranslateTransform]::YProperty, $a)
    }
}
$uiNavHost.Add_SizeChanged({ Move-NavInd $true })
# The chosen tab's name runs through the accent colours and settles on the text colour, like the profile cards.
function Start-NavTextFx($tx) {
    if ($script:uiNoAnim -or $script:searchActive) { return }
    $stops = $uiNavHost.FindResource('AccentGradBrush').GradientStops
    $brush = [Windows.Media.SolidColorBrush]::new($stops[0].Color)
    $run = [Windows.Media.Animation.ColorAnimationUsingKeyFrames]::new()
    [void]$run.KeyFrames.Add([Windows.Media.Animation.LinearColorKeyFrame]::new($stops[$stops.Count - 1].Color, [TimeSpan]::FromMilliseconds(280)))
    [void]$run.KeyFrames.Add([Windows.Media.Animation.LinearColorKeyFrame]::new($uiNavHost.FindResource('TextBrush').Color, [TimeSpan]::FromMilliseconds(750)))
    # Back to the inherited colour, unless a newer run has taken over this name.
    $run.Add_Completed({
        if ([object]::ReferenceEquals($tx.Foreground, $brush)) { $tx.ClearValue([Windows.Controls.TextBlock]::ForegroundProperty) }
    }.GetNewClosure())
    $tx.Foreground = $brush
    $brush.BeginAnimation([Windows.Media.SolidColorBrush]::ColorProperty, $run)
}

# Only the outgoing and incoming pages change during ordinary navigation.
function Select-Page($i) {
    $i = [int]$i
    if ($i -lt 0 -or $i -ge $script:uiPages.Count) { return }
    # Picking a page ends a running search (the typed text goes; the page asked for opens).
    if ($script:searchActive) { Stop-GlobalSearch $false; Reset-GlobalSearchBox }
    elseif ($script:searchTimer.IsEnabled) { $script:searchTimer.Stop(); Reset-GlobalSearchBox }
    $previous = $script:uiPages[$script:uiCurPage]
    $target = $script:uiPages[$i]
    if ($target.Settings -and !$target.RowsReady) {
        Initialize-SettingsPage $target
        $target.RowsReady = $true
    }
    $script:uiCurPage = $i
    $prev = $script:uiSetting; $script:uiSetting = $true
    try {
        if ($previous -ne $target) {
            $previous.Panel.Visibility = 'Collapsed'
            $previous.Nav.IsChecked = $false
            Res $previous.NavIcon 'Foreground' 'FaintBrush'
            $previous.NavText.FontWeight = 'Normal'
        }
        $target.Panel.Visibility = 'Visible'
        $target.Nav.IsChecked = $true
        Res $target.NavIcon 'Foreground' 'AccentBrush'
        $target.NavText.FontWeight = 'SemiBold'
    } finally { $script:uiSetting = $prev }
    Move-NavInd
    Start-NavTextFx $target.NavText
    $uiScroll.ScrollToTop()
    Start-PageAnim $target.Panel
    if ($target.Key -eq 'Self Radio' -and !$script:radioLoaded) { Start-RadioScan }
    if ($target.Key -eq 'Fixes') { Update-FixRows }
    if ($target.Key -eq 'Neural') {
        Update-AmdNrStatusCard
        if ($s.AmdNrQuickNr -eq 'On' -and !$script:compiling -and -not $script:nrAutoPrompted -and -not (Test-AmdNr)) {
            $script:nrAutoPrompted = $true
            Show-AmdNrDownloadDialog 'AMD-NR Suite is not installed yet. Download the components you want below to enable frame generation (2x to 6x), Ray Regeneration and Neural Rendering.'
        }
    }
    if ($target.Key -eq 'Changelog' -and -not $script:uiLogShown) { Set-LogView $script:logMode }
    Clear-Desc
    Update-InspectorVisibility
}
function Get-PageByKey([string]$key) { foreach ($pg in $script:uiPages) { if ($pg.Key -eq $key) { return $pg } }; $null }
