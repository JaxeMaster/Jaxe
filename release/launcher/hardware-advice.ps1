# Advice uses the same preview as Play. Keep launch policy and user edits separate.
function New-SettingAdvice($key, $value, $message, $linked = @{}) {
    [pscustomobject]@{ Key=$key; Value=$value; Message=$message; Linked=$linked }
}

function Get-SettingAdvice($settings, $preview, $adapter, $hardware) {
    if (!$preview) { return }
    $flags = $preview.Env
    $game = $preview.Game
    $extra = $settings.Extra
    $mb = $adapter.DedicatedMB
    $local = $adapter.Kind -eq 'discrete' -and $adapter.State -notin 'shared','nonlocal' -and
        $mb -gt 0 -and $adapter.Gpu -and $adapter.Gpu -eq $preview.DriverAdapter.Gpu
    $shared = $adapter.Kind -eq 'uma' -and $adapter.State -eq 'shared' -and
        $adapter.Gpu -and $adapter.Gpu -eq $preview.DriverAdapter.Gpu
    # Match the lighter tier using the detected size, even with a manual family selection.
    $gb = [math]::Round($mb / 1024.0)
    $small = $local -and $gb -lt 10
    $fg = $flags.JAXE_XESS_FG -match '^[2-9]$' -or $flags.JAXE_FRAME_GENERATION -match '^[2-9]x$' -or
        ($settings.FrameGen -eq 'NoExcuse-FG (OptiScaler)' -and $preview.Opti.Mode -eq 'noexcuse-fg')
    $manualMemory = $settings.MemoryManagement -eq 'Off' -and $flags.JAXE_MEMORY_AUTO -eq '0' -and
        !$env:JAXE_MEMORY_AUTO -and $extra -notmatch '(?:^|;)\s*JAXE_MEMORY_AUTO='
    $poolFix = $false
    if ($small -and $settings.StreamBudget -match '^(\d{1,7})(?: MB)?$') {
        # A ceiling, never a reservation. Flag a manual pool allowing at least
        # three quarters of dedicated memory before render targets and other users.
        $limit = [int]$Matches[1]
        # Auto follows memory management. Never recommend raising a smaller
        # manual cap to the normal floor (pager::auto::floor) or undo a pinned policy.
        $floor = if ($preview.Cmd[1] -eq 'series-s') { 2000 } else { 3600 }
        if ($limit -gt $floor -and $limit * 4 -ge $mb * 3 -and $preview.Cmd -contains '--stream-budget' -and
            !$env:JAXE_STREAM_AUTO -and !$env:JAXE_STREAM_FLOOR_MB -and !$env:JAXE_MEMORY_AUTO -and
            $extra -notmatch '(?:^|;)\s*JAXE_(STREAM_AUTO|STREAM_FLOOR_MB|MEMORY_AUTO)=') {
            $poolFix = $true
            $linked = @{}
            if ($manualMemory) { $linked.MemoryManagement = 'Auto' }
            New-SettingAdvice StreamBudget Auto (TL 'advice.pool' 'Streaming alone could use most of your VRAM at this limit. Leave room for rendering.') $linked
        }
    }
    if ($small -and $manualMemory -and !$poolFix) {
        New-SettingAdvice MemoryManagement Auto (TL 'advice.manage' 'Automatic memory management is off. Auto can reduce texture detail under pressure.')
    }
    if ($settings.D_texture_streaming_quality -eq 'high' -and $game.texture_streaming_quality -eq 'high' -and
        (Get-Profile $hardware $settings) -eq 'Low end') {
        if ($small) {
            New-SettingAdvice D_texture_streaming_quality Profile (TL 'advice.texture' 'High texture streaming uses more video memory. Profile selects Low on this PC.')
        } elseif ($shared -and $hardware.RamGB -gt 0 -and $hardware.RamGB -le 16) {
            New-SettingAdvice D_texture_streaming_quality Profile (TL 'advice.shared' 'The GPU shares system RAM. Profile selects Low to reduce texture traffic.')
        }
    }
    if ($small -and $settings.Resolution -eq '4K' -and $game.resolution -eq '3840x2160' -and
        $flags.JAXE_ULTRAWIDE -eq 'off' -and !$env:JAXE_RESOLUTION -and !$flags.JAXE_RESOLUTION) {
        New-SettingAdvice Resolution '1080p' (TL 'advice.size' '4K uses larger render targets. Try 1080p to reduce memory use.')
    }
    if ($small -and $gb -lt 8 -and $fg -and !$env:JAXE_XESS_FG -and !$env:JAXE_FRAME_GENERATION -and
        $extra -notmatch '(?:^|;)\s*JAXE_(XESS_FG|FRAME_GENERATION|FRAME_GENERATOR)=') {
        $linked = [ordered]@{}
        if ($settings.AmdNrFgMode -ne 'Off') { $linked.AmdNrFgMode = 'Off' }
        if ($settings.FrameRate -eq '30 game, 60 shown') { $linked.FrameRate = '30' }
        if ($settings.FrameGen -ne 'Off') {
            New-SettingAdvice FrameGen Off (TL 'advice.fg' 'Frame generation needs extra buffers. Turning it off can free video memory.') $linked
        } elseif ($linked.FrameRate) {
            $linked.Remove('FrameRate')
            New-SettingAdvice FrameRate 30 (TL 'advice.cap' 'This cap enables frame generation and extra buffers. Use 30 to keep the game rate without generated frames.') $linked
        } elseif ($linked.AmdNrFgMode) {
            New-SettingAdvice AmdNrFgMode Off (TL 'advice.fg' 'Frame generation needs extra buffers. Turning it off can free video memory.')
        }
    }
    # Conflicts are facts about the resolved launch, even without a memory reading.
    if ($settings.Taa -eq 'Off' -and $game.taa -eq 'default' -and $fg) {
        New-SettingAdvice Taa Default (TL 'advice.taa' 'Frame generation takes priority and keeps TAA enabled. Default matches the launch.')
    }
}

function Set-AdviceMarker($row, $item) {
    if (!$row.Border) { return }
    $icon = $row.Border.FindName('Advice')
    $icon.Visibility = if ($item) { 'Visible' } else { 'Collapsed' }
    $icon.ToolTip = $item.Message
}

function Invoke-Advice($button) {
    # Ignore a stale click after the adapter, selection or pending edits changed.
    $stamp = $button.Tag
    Read-Form
    Show-Tier -FromEdit
    if (!$stamp -or $stamp -ne $script:adviceStamp -or $advicePanel.Visibility -ne 'Visible') { return }
    if ($button -eq $adviceHide) {
        $s.AdviceDismissed = $stamp
    } else {
        foreach ($item in $script:adviceItems) {
            if ($button -ne $adviceAll -and $button -ne $item.Button) { continue }
            $s[$item.Key] = $item.Value
            foreach ($key in $item.Linked.Keys) { $s[$key] = $item.Linked[$key]; Set-Val $key }
            Set-Val $item.Key
        }
        $s.AdviceDismissed = ''
    }
    Save-Settings $s
    Show-Tier -FromEdit
}

function Update-HardwareAdvice([switch]$RefreshInspector) {
    if (!$script:advicePanel) { return }
    $adapter = if ($script:barChip.Tag -and !$script:Rx6700Test) { $script:barSnapshot.Result }
    $items = @(Get-SettingAdvice $s $script:inspectorLaunch $adapter $hw)
    $keys = foreach ($item in $items) {
        $item.Key
        foreach ($key in $item.Linked.Keys) { $key }
    }
    $parts = foreach ($key in $keys) { "$key=$($s[$key])" }
    $stamp = "v1|$($adapter.Kind)|$($adapter.Pci)|$($adapter.DedicatedMB)|$($hw.RamGB)|$($parts -join '|')"
    $hidden = !$items.Count -or $stamp -eq $s.AdviceDismissed
    $view = "$stamp|$hidden|$($s.Language)"
    if ($script:adviceView -eq $view) { return }
    $script:adviceStamp = $stamp
    foreach ($old in $script:adviceByKey.Keys) { Set-AdviceMarker $script:uiRows[$old] $null }
    $script:adviceByKey = @{}
    $adviceList.Children.Clear()
    $script:adviceItems = @()
    $advicePanel.Visibility = if ($hidden) { 'Collapsed' } else { 'Visible' }
    if ($hidden) {
        $adviceDetails.Visibility = 'Collapsed'
        $adviceChevron.Text = [char]0xE70D
    } else {
        $script:adviceItems = $items
        $adviceToggle.Label.Text = (TL 'advice.title' 'Review settings ({0})') -f $items.Count
        if ($adapter.Kind -eq 'discrete' -and $adapter.State -notin 'shared','nonlocal' -and $adapter.DedicatedMB) {
            $adviceToggle.Label.Text += "   $([math]::Round($adapter.DedicatedMB / 1024.0,1)) GB VRAM"
        }
        $adviceHide.Label.Text = TL 'advice.hide' 'Dismiss'
        $adviceAll.Label.Text = TL 'advice.all' 'Apply all'
        $adviceAll.Visibility = if ($items.Count -gt 1) { 'Visible' } else { 'Collapsed' }
        $adviceAll.Tag = $adviceHide.Tag = $stamp
        foreach ($item in $items) {
            $key = $item.Key
            foreach ($affected in @($key) + @($item.Linked.Keys)) {
                $script:adviceByKey[$affected] = $item
                Set-AdviceMarker $script:uiRows[$affected] $item
            }
            $line = New-Grid @('*','Auto')
            $line.Margin = '0,10,0,0'
            $text = New-Stack
            $change = "$($labels[$key])   $(Get-OptDisplay $key $s[$key]) $([char]0x2192) $(Get-OptDisplay $key $item.Value)"
            foreach ($other in $item.Linked.Keys) {
                $change += "   +   $($labels[$other]) $([char]0x2192) $(Get-OptDisplay $other $item.Linked[$other])"
            }
            [void](Add-Kids $text @((New-Tb $change 13 'TextBrush' 'SemiBold' -Wrap), (New-Tb $item.Message 12.5 'MutedBrush' -Wrap)))
            $button = New-Btn (TL 'advice.apply' 'Apply') 'Btn'
            $button.Margin = '12,0,0,0'
            $button.VerticalAlignment = 'Center'
            $button.Tag = $stamp
            [Windows.Automation.AutomationProperties]::SetName($button, "$($button.Label.Text) $change")
            $button.Add_Click({ Invoke-Advice $this })
            $item | Add-Member -NotePropertyName Button -NotePropertyValue $button
            [void](Add-Kids $line @($text,(Set-Cell $button 1)))
            [void]$adviceList.Children.Add($line)
        }
    }
    $script:adviceView = $view
    if ($RefreshInspector -and $script:uiDescKey) { Set-Desc $script:uiDescKey }
}

$script:adviceByKey = @{}
$advicePanel = New-Card '14,10'
$advicePanel.Margin = '0,8,0,0'
$advicePanel.Visibility = 'Collapsed'
Res $advicePanel 'BorderBrush' 'WarnBrush'
$adviceBody = New-Stack
$adviceHead = New-Grid @('*','Auto')
$adviceToggle = New-Btn '' 'BtnGhost' 'E7BA'
$adviceToggle.HorizontalContentAlignment = 'Left'
$adviceToggle.Padding = '6,0'
Res $adviceToggle 'Foreground' 'WarnBrush'
$adviceChevron = New-Glyph 'E70D' 11 ''
$adviceChevron.Margin = '10,0,0,0'
[void]$adviceToggle.Content.Children.Add($adviceChevron)
$adviceHide = New-Btn '' 'BtnGhost'
$adviceDetails = New-Stack
$adviceDetails.Visibility = 'Collapsed'
$adviceList = New-Stack
$adviceAll = New-Btn '' 'Btn'
$adviceAll.HorizontalAlignment = 'Right'
$adviceAll.Margin = '0,10,0,0'
$adviceToggle.Add_Click({
    $adviceDetails.Visibility = if ($adviceDetails.Visibility -eq 'Visible') { 'Collapsed' } else { 'Visible' }
    $adviceChevron.Text = if ($adviceDetails.Visibility -eq 'Visible') { [char]0xE70E } else { [char]0xE70D }
})
$adviceHide.Add_Click({ Invoke-Advice $this })
$adviceAll.Add_Click({ Invoke-Advice $this })
$advicePanel.Child = $adviceBody
[void](Add-Kids $adviceHead @($adviceToggle,(Set-Cell $adviceHide 1)))
[void](Add-Kids $adviceDetails @($adviceList,$adviceAll))
[void](Add-Kids $adviceBody @($adviceHead,$adviceDetails))
[void]$pPlBody.Children.Add($advicePanel)
