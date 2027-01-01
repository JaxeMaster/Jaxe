$radioPage = New-UiPage 'Self Radio' 'Drop files or folders to copy them. Drop a folder shortcut to play in place.' 'E8D6' $true
$radioSection = New-UiSection $radioPage 'Playback'
Add-Choice $radioSection 'Enable Self Radio' 'LocalRadio' @('Off', 'On')
$radioRoot = Join-Path $Root 'Music'
$radioAdd = New-Btn '' 'Btn' 'E710'
Reg-T $radioAdd.Label 'radio.add' 'Add files'
$radioAdd.Margin = '0,0,8,0'
$radioAdd.Add_Click({
    $dlg = [Microsoft.Win32.OpenFileDialog]::new()
    $dlg.Multiselect = $true
    $dlg.Filter = 'Self Radio|*.mp3;*.flac;*.ogg;*.oga;*.wav;*.m4a;*.aac;*.aiff;*.aif;*.mp2'
    if ($dlg.ShowDialog($script:uiWin)) { Start-RadioScan -Files $dlg.FileNames }
})
[void]$radioPage.Acts.Children.Add($radioAdd)
$radioOpen = New-Btn '' 'Btn' 'E8B7'
Reg-T $radioOpen.Label 'radio.open' 'Open Music folder'
$radioOpen.Add_Click({
    try {
        $folder = [IO.Directory]::CreateDirectory($radioRoot)
        Invoke-Item -LiteralPath $folder.FullName -ErrorAction Stop
    } catch { Show-Toast $_.Exception.Message 'E946' }
})
[void]$radioPage.Acts.Children.Add($radioOpen)

$radioLibrary = New-Stack
[void]$radioPage.Body.Children.Add($radioLibrary)
$radioBar = New-Grid @('*', 'Auto', 'Auto')
$radioBar.Margin = '0,0,0,12'
$radioSearch = New-Grid @('*')
$radioQuery = [Windows.Controls.TextBox]::new()
$radioQuery.MaxLength = 256
$radioHint = New-Tb '' 13 'MutedBrush'
$radioHint.Margin = '14,0,0,0'
$radioHint.VerticalAlignment = 'Center'
$radioHint.IsHitTestVisible = $false
Reg-T $radioHint 'radio.search' 'Search artists, tracks, folders or formats'
[void](Add-Kids $radioSearch @($radioQuery, $radioHint))
$radioCount = New-Tb '0 / 0' 13 'MutedBrush'
$radioCount.VerticalAlignment = 'Center'
$radioCount.Margin = '18,0'
$radioRefresh = New-Btn '' 'BtnGhost' 'E72C'
Reg-T $radioRefresh.Label 'radio.refresh' 'Rescan'
[void](Add-Kids $radioBar @($radioSearch, (Set-Cell $radioCount 1), (Set-Cell $radioRefresh 2)))

# The outer page is a ScrollViewer. A bounded viewport keeps WPF from
# materializing a DataGridRow for every file in a large collection.
$radioGrid = [Windows.Markup.XamlReader]::Parse(@"
<DataGrid xmlns:x="http://schemas.microsoft.com/winfx/2006/xaml" xmlns="http://schemas.microsoft.com/winfx/2006/xaml/presentation"
    Height="360" RowHeight="29" ColumnHeaderHeight="34" AutoGenerateColumns="False"
    IsReadOnly="True" CanUserAddRows="False" CanUserDeleteRows="False" CanUserSortColumns="False"
    CanUserReorderColumns="False" SelectionMode="Single" HeadersVisibility="Column" GridLinesVisibility="None"
    EnableRowVirtualization="True" VirtualizingPanel.VirtualizationMode="Recycling"
    ScrollViewer.CanContentScroll="True" ScrollViewer.HorizontalScrollBarVisibility="Disabled"
    Background="{DynamicResource SurfaceBrush}" RowBackground="{DynamicResource SurfaceBrush}"
    AlternatingRowBackground="{DynamicResource Surface2Brush}" Foreground="{DynamicResource TextBrush}"
    BorderThickness="0" FontSize="13">
  <DataGrid.Resources>
    <Style TargetType="DataGridColumnHeader">
      <Setter Property="Background" Value="{DynamicResource Surface2Brush}"/>
      <Setter Property="Foreground" Value="{DynamicResource MutedBrush}"/>
      <Setter Property="FontWeight" Value="SemiBold"/>
      <Setter Property="Padding" Value="9,0"/>
    </Style>
    <Style x:Key="RadioText" TargetType="TextBlock">
      <Setter Property="Margin" Value="8,0"/>
      <Setter Property="VerticalAlignment" Value="Center"/>
      <Setter Property="TextTrimming" Value="CharacterEllipsis"/>
      <Setter Property="ToolTip" Value="{Binding Relative}"/>
    </Style>
  </DataGrid.Resources>
  <DataGrid.Columns>
    <DataGridTextColumn ElementStyle="{StaticResource RadioText}" Header="#" Binding="{Binding Number}" Width="64"/>
    <DataGridTextColumn ElementStyle="{StaticResource RadioText}" Binding="{Binding Title}" Width="3*"/>
    <DataGridTextColumn ElementStyle="{StaticResource RadioText}" Binding="{Binding Folder}" Width="2*"/>
    <DataGridTextColumn ElementStyle="{StaticResource RadioText}" Binding="{Binding Format}" Width="92"/>
  </DataGrid.Columns>
</DataGrid>
"@)
Reg-T $radioGrid.Columns[1] 'radio.track' 'Track' '' 'Header'
Reg-T $radioGrid.Columns[2] 'radio.folder' 'Folder' '' 'Header'
Reg-T $radioGrid.Columns[3] 'radio.format' 'Format' '' 'Header'
$radioStatus = New-Tb '' 13 'MutedBrush' -Wrap
$radioStatus.Margin = '0,10,0,0'
[void](Add-Kids $radioLibrary @($radioBar, $radioGrid, $radioStatus))

# Fit the list between the controls and the shortcut hint. Keep a few
# visible rows even on a small window, where the page itself can scroll.
function Resize-RadioList {
    if ($radioPage.Panel.Visibility -ne 'Visible' -or $radioLibrary.Visibility -ne 'Visible' -or !$radioGrid.ActualHeight) { return }
    $margin = $uiPagesHost.Margin
    $controls = $radioPage.Panel.ActualHeight - $radioGrid.ActualHeight
    $height = [math]::Floor($uiScroll.ActualHeight - $controls - $margin.Top - $margin.Bottom)
    $radioGrid.Height = [math]::Max(150.0, $height)
}
$radioPage.Panel.Add_SizeChanged({ Resize-RadioList })
$uiScroll.Add_SizeChanged({ Resize-RadioList })

$radioStop = [Threading.CancellationTokenSource]::new()
$script:radioTagStop = $null
$script:radioLoaded = $false
$script:radioImporting = $false
$script:radioScanning = $false
$script:radioTracks = [jaxeUi.RadioTrack[]]@()
function Update-RadioStatus {
    $radioCount.Text = "$($radioGrid.Items.Count) / $($script:radioTracks.Length)"
    $radioStatus.Text = if ($script:radioImporting) { TL 'radio.copy' 'Copying tracks...' }
        elseif ($script:radioScanning) { TL 'radio.busy' 'Reading Music...' }
        elseif (!$script:radioLoaded) { TL 'radio.error' 'Could not read Music. Try rescanning.' }
        elseif (!$script:radioTracks.Length) { TL 'radio.empty' 'Add audio files to Music, then rescan.' }
        elseif (!$radioGrid.Items.Count) { TL 'radio.none' 'No matching tracks.' }
        else { TL 'radio.keys' 'Alt + Page Up / Page Down changes tracks. Alt + Home pauses playback.' }
}
function Find-RadioTracks {
    if (!$script:radioLoaded -or $script:radioScanning) { return }
    $request = @{ Tracks = $script:radioTracks; Query = $radioQuery.Text; Stop = $radioStop.Token }
    Start-UiRead 'Radio' {
        param($request)
        @{ Query = $request.Query; Matches = [jaxeUi.RadioTrack]::Find($request.Tracks, $request.Query, $request.Stop) }
    } @($request) {
        param($result)
        if ($null -eq $result) { $script:radioLoaded = $false; Update-RadioStatus; return }
        if ($result.Query -cne $radioQuery.Text) { return }
        $radioGrid.ItemsSource = $result.Matches
        Update-RadioStatus
    } -Refresh
}
# Show filenames first. The reader works on a snapshot and publishes at most
# once per scan. Typing never opens files or waits behind the tag reader.
function Start-RadioTags {
    if (!$script:radioTracks.Length) { return }
    $script:radioTagStop = [Threading.CancellationTokenSource]::CreateLinkedTokenSource($radioStop.Token, [Threading.CancellationToken]::None)
    Start-UiRead 'RadioTags' {
        param($request)
        @{ Tracks = [jaxeUi.RadioTrack]::WithTags($request.Tracks, $request.Stop); Stop = $request.Stop }
    } @(@{ Tracks = $script:radioTracks; Stop = $script:radioTagStop.Token }) {
        param($result)
        if ($null -eq $result -or $result.Stop.IsCancellationRequested -or $null -eq $result.Tracks) { return }
        $script:radioTracks = $result.Tracks
        Find-RadioTracks
    } -Refresh
}
function Start-RadioScan([string[]]$Files) {
    if ($script:radioImporting -or ($script:radioScanning -and !$Files)) { return }
    if ($script:radioTagStop) {
        $script:radioTagStop.Cancel()
        $script:radioTagStop.Dispose()
        $script:radioTagStop = $null
    }
    $script:radioImporting = [bool]$Files
    $radioAdd.IsEnabled = !$script:radioImporting
    if ($Files) { $radioQuery.Clear() }
    $script:radioScanning = $true
    $radioRefresh.IsEnabled = $false
    Update-RadioStatus
    Start-UiRead 'Radio' {
        param($request)
        $counts = $null
        if ($request.Files) {
            $counts = [jaxeUi.RadioTrack]::Import($request.Path, $request.Files, $request.Stop)
        }
        @{ Counts = $counts; Tracks = [jaxeUi.RadioTrack]::Scan($request.Path, $request.Stop) }
    } @(@{ Path = $radioRoot; Files = $Files; Stop = $radioStop.Token }) {
        param($result)
        $script:radioScanning = $false
        $script:radioImporting = $false
        $radioAdd.IsEnabled = $true
        $radioRefresh.IsEnabled = $true
        if ($result.Counts) {
            Show-Toast ((TL 'radio.done' 'Added {0}. Skipped {1}.') -f $result.Counts[0], $result.Counts[1])
        }
        $script:radioLoaded = $null -ne $result
        if (!$script:radioLoaded) { Update-RadioStatus; return }
        $script:radioTracks = $result.Tracks
        if ($radioQuery.Text) { Find-RadioTracks }
        else { $radioGrid.ItemsSource = $script:radioTracks; Update-RadioStatus }
        Start-RadioTags
    } -Refresh
}
$radioTimer = [Windows.Threading.DispatcherTimer]::new()
$radioTimer.Interval = [TimeSpan]::FromMilliseconds(150)
$radioTimer.Add_Tick({ $radioTimer.Stop(); Find-RadioTracks })
$radioQuery.Add_TextChanged({
    $radioHint.Visibility = if ($radioQuery.Text) { 'Collapsed' } else { 'Visible' }
    $radioTimer.Stop()
    $radioTimer.Start()
})
$radioRefresh.Add_Click({ Start-RadioScan })

# Handle the preview events before TextBox and DataGrid handle the drop.
# Only accept a copy, so Explorer never removes the originals.
$radioPage.Panel.AllowDrop = $true
$radioPage.Panel.Background = [Windows.Media.Brushes]::Transparent
$radioDrag = {
    param($sender, $ev)
    if (!$ev.Data.GetDataPresent([Windows.DataFormats]::FileDrop, $false)) { return }
    $ev.Handled = $true
    $ev.Effects = [Windows.DragDropEffects]::None
    if (!$script:radioImporting -and ($ev.AllowedEffects -band [Windows.DragDropEffects]::Copy)) {
        $ev.Effects = [Windows.DragDropEffects]::Copy
    }
}
$radioPage.Panel.Add_PreviewDragEnter($radioDrag)
$radioPage.Panel.Add_PreviewDragOver($radioDrag)
$radioPage.Panel.Add_PreviewDrop({
    param($sender, $ev)
    & $radioDrag $sender $ev
    if ($ev.Handled -and $ev.Effects -eq [Windows.DragDropEffects]::Copy) {
        Start-RadioScan -Files $ev.Data.GetData([Windows.DataFormats]::FileDrop, $false)
    }
})
