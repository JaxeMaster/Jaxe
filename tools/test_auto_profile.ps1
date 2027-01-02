# Run the actual first-start block, Detect button and launch resolver against synthetic hardware.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [switch]$Wpf, [switch]$Advice, [switch]$Upgrade, [switch]$Polaris, [switch]$Rdna1)
$ErrorActionPreference = 'Stop'
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$source = $source.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$script:screen')
# Run in a fresh STA process. Exercise real controls in a disposable, offline launcher.
if ($Wpf -or $Advice) {
    $fixture = Join-Path $env:TEMP ('jaxe-profile-ui-' + [guid]::NewGuid().ToString('N'))
    $oldLocal = $env:LOCALAPPDATA
    try {
        $env:LOCALAPPDATA = $fixture
        foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
        if ($Upgrade) {
            [IO.File]::WriteAllLines("$fixture\jaxe.ini", [string[]]@('SmoothOnce=6','Profile=RX 9000','Resolution=Profile',
                'FrameRate=Profile','UpscaleQuality=Profile','D_lod_scale=0.5','Console=Series S','FrameGen=FSR 2x','DiscordPresence=Off'))
        }
        Add-Type -TypeDefinition 'namespace jaxeLauncher { public static class DiscordPresence {} }'
        $screen = @{Width=3840;Height=2160}
        $source = $source.Substring(0,$source.IndexOf("`n" + '$script:uiWin.Show()'))
        $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
        $source = $source.Remove($handler,$source.IndexOf('$script:ready = $true',$handler) - $handler)
        $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
        $source = $source.Replace('New-DesktopShortcut $s','').Replace('try { Update-GameRunning } catch { }','')
        $source = $source.Replace('$hw = Get-Hardware', '$hw = @{Gpu="AMD Radeon RX 9070 XT"; Gen="RDNA4"; IsAMD=$true; VramGB=16; RamGB=16; Threads=12; VideoControllers=@(@{Name="GPU A"},@{Name="GPU B"})}')
        if ($Polaris) {
            $source = $source.Replace('Gpu="AMD Radeon RX 9070 XT"; Gen="RDNA4"; IsAMD=$true; VramGB=16',
                'Gpu="AMD Radeon RX 580 2048SP"; Gen="Polaris"; IsAMD=$true; VramGB=8')
        }
        if ($Rdna1) {
            $source = $source.Replace('Gpu="AMD Radeon RX 9070 XT"; Gen="RDNA4"; IsAMD=$true; VramGB=16',
                'Gpu="AMD Radeon RX 5600 XT"; Gen="RDNA1"; IsAMD=$true; VramGB=6')
        }
        $source += [Environment]::NewLine + '} catch { throw }'
        [IO.File]::WriteAllText("$fixture\launcher.ps1",$source,[Text.UTF8Encoding]::new($true))
        . "$fixture\launcher.ps1"
        $script:gameTimer.Stop()
        $script:padTimer.Stop()
        if ($Advice) {
            $system = @{ Build=26100; Windows='Windows'; Boot='UEFI' }
            function Set-TestAdapter($gpu, $mb, $pci, $kind='discrete') {
                $probe = ConvertFrom-GpuProbe "JAXE_DXGI`t$kind`t$pci`t$mb`tunknown`t$gpu`n" ''
                Set-RebarStatus $probe $system
            }
            function Assert-AdviceKeys([string]$keys) {
                $actual = @($script:adviceItems | ForEach-Object Key) -join ','
                if ($actual -ne $keys) { throw "Expected [$keys] for $($barChip.Tag.Gpu), got [$actual]" }
            }
            function Click-Advice($button) {
                $button.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
            }
            $s.ProfileRules = 'Updated'
            $s.StreamBudget = '6000 MB'
            Set-Val ProfileRules
            Set-Val StreamBudget
            Set-TestAdapter 'NVIDIA GeForce GTX 1050 Ti' 4096 '10DE:1C82'
            $before = Get-Launch $hw $s -ForGame
            if (($before.Cmd -join ' ') -notmatch '--stream-budget 6000') { throw 'Fixture did not emit the fixed budget' }
            if (!$advicePanel -or $advicePanel.Visibility -ne 'Visible') { throw 'Play did not flag 6000 MB on a 4 GB card' }
            Assert-AdviceKeys StreamBudget
            Select-Page $pGr.Index
            $row = $script:uiRows.StreamBudget
            $icon = $row.Border.FindName('Advice')
            if ($icon.Visibility -ne 'Visible' -or !$icon.ToolTip) { throw 'Lazy row lost its warning' }
            Click-Advice $adviceToggle
            if ($adviceDetails.Visibility -ne 'Visible') { throw 'Review button did not expand' }
            Click-Advice $adviceHide
            Assert-AdviceKeys ''
            if ($icon.Visibility -ne 'Collapsed' -or !$s.AdviceDismissed) { throw 'Dismiss left a warning visible' }
            $s = Load-Settings
            Show-Tier -FromEdit
            Assert-AdviceKeys ''
            if (((Get-Launch $hw $s -ForGame).Cmd -join ' ') -ne ($before.Cmd -join ' ')) { throw 'Dismiss changed command' }
            Save-ProfileSlot 1
            if ((Get-ProfileSlots).Slot1.Settings.AdviceDismissed) { throw 'Dismissal leaked to saved slot' }
            $row.Ctl.SelectedItem = $row.Ctl.Items | Where-Object Tag -eq '5500 MB'
            Assert-AdviceKeys StreamBudget
            Click-Advice $script:adviceItems[0].Button
            $s = Load-Settings
            $after = Get-Launch $hw $s -ForGame
            if ($s.StreamBudget -ne 'Auto' -or $after.Cmd -contains '--stream-budget' -or
                (Get-Val $row.Ctl) -ne 'Auto') { throw 'Apply failed to remove the override across restart' }
            Assert-AdviceKeys ''
            'PASS fixed pool, lazy marker, dismissal, reload, edit, button, command and control'
            function Set-TestPick($key, $value) {
                $s[$key] = $value
                Set-Val $key
                Show-Tier -FromEdit
            }
            Set-TestPick Console 'Series X'
            Set-TestPick StreamBudget '3200 MB'
            Assert-AdviceKeys ''
            Set-TestPick StreamBudget Auto
            Set-TestPick Console Profile
            Set-TestPick D_texture_streaming_quality high
            Set-TestPick MemoryManagement Off
            Set-TestPick Resolution 4K
            Set-TestPick FrameGen 'FSR 2x'
            Set-TestPick Taa Off
            Set-TestPick StreamBudget '6000 MB'
            $all = 'StreamBudget,D_texture_streaming_quality,Resolution,FrameGen,Taa'
            foreach ($case in @(
                @('Intel(R) Arc(TM) A380 Graphics',6144,'8086:56A5'),
                @('NVIDIA GeForce RTX 3050 Laptop GPU',4096,'10DE:25A2'),
                @('AMD Radeon RX 5600 XT',6144,'1002:731F'),
                @('Radeon RX 580 Series',4096,'1002:67DF'),
                @('Unknown discrete GPU',4096,'ABCD:1234')
            )) {
                Set-TestAdapter @case
                Assert-AdviceKeys $all
            }
            $stale = $script:adviceItems[0].Button
            Set-TestAdapter 'AMD Radeon RX 7600' 8176 '1002:7480'
            Assert-AdviceKeys 'MemoryManagement,D_texture_streaming_quality,Resolution,Taa'
            Click-Advice $stale
            if ($s.StreamBudget -ne '6000 MB') { throw 'Stale suggestion changed an unrelated adapter' }
            Set-TestAdapter 'Intel(R) Arc(TM) B580 Graphics' 12288 '8086:E20B'
            Assert-AdviceKeys Taa
            Set-TestAdapter 'AMD Radeon RX 9070 XT' 16320 '1002:7550'
            Assert-AdviceKeys Taa
            Set-TestAdapter 'NVIDIA GeForce RTX 4080' 16384 '10DE:2704'
            Assert-AdviceKeys Taa
            Set-TestAdapter 'Intel(R) Iris(R) Xe Graphics' 128 '8086:9A49' uma
            Assert-AdviceKeys 'D_texture_streaming_quality,Taa'
            if ($adviceToggle.Label.Text -match 'VRAM') { throw 'Shared memory counted as dedicated' }
            foreach ($kind in 'remote','software','unknown') {
                Set-TestAdapter 'Unknown' 1024 '1234:ABCD' $kind
                Assert-AdviceKeys Taa
            }
            Set-RebarStatus $null $system
            Assert-AdviceKeys Taa
            Set-TestAdapter 'Intel(R) Arc(TM) A380 Graphics' 6144 '8086:56A5'
            Assert-AdviceKeys $all
            Click-Advice $adviceToggle
            foreach ($lang in $LangShow.Keys) {
                if ($lang -eq 'English') { continue }
                Initialize-LauncherLanguage $lang
                $table = $script:i18n[$lang]
                foreach ($id in 'title','apply','hide','all','pool','manage','texture','shared','size','fg','cap','taa','sample','over') {
                    if (!$table["advice.$id"]) { throw "Missing $id in $lang" }
                }
                $null = $table['advice.sample'] -f 6,4900,4400
                $s.Language = $lang
                Show-Tier -FromEdit
                if (!$adviceToggle.Label.Text.StartsWith(($table['advice.title'] -f 5))) { throw "Stale language in $lang" }
            }
            $s.Language = 'English'
            Show-Tier -FromEdit
            Click-Advice $script:adviceItems[0].Button
            if ($s.StreamBudget -ne 'Auto' -or $s.MemoryManagement -ne 'Auto' -or $s.Resolution -ne '4K' -or
                $s.Taa -ne 'Off') { throw 'Streaming fix must change just the pool and its required Auto policy' }
            Select-Page $pDe.Index
            $s.DrawDistance = '75%'
            Set-Val DrawDistance
            Click-Advice $adviceAll
            Assert-AdviceKeys ''
            $s = Load-Settings
            $launch = Get-Launch $hw $s -ForGame
            if ($launch.Env.JAXE_MEMORY_AUTO -ne 1 -or $launch.Game.resolution -ne '1920x1080' -or
                $launch.Game.texture_streaming_quality -ne 'low' -or $launch.Game.frame_gen -ne 'off' -or
                $s.DrawDistance -ne '75%' -or $s.Taa -ne 'Default') { throw 'Apply all did not reach the launch' }
            $TitleId = 'synthetic'
            Set-GameSettings $launch.Game
            $iniText = [IO.File]::ReadAllText("$DataRoot\$TitleId\settings.ini")
            foreach ($line in 'resolution = 1920x1080','texture_streaming_quality = low','frame_gen = off') {
                if (!$iniText.Contains($line)) { throw "Missing $line in game settings" }
            }
            Set-TestPick FrameRate '30 game, 60 shown'
            Assert-AdviceKeys FrameRate
            Click-Advice $script:adviceItems[0].Button
            if ($s.FrameRate -ne '30' -or (Get-Launch $hw $s).Env.JAXE_XESS_FG) { throw 'Implicit generation still active' }
            Set-TestPick FrameGen 'XeSS 3x (OptiScaler)'
            Set-TestPick AmdNrFgMode 'XeFG 3x'
            Assert-AdviceKeys FrameGen
            Click-Advice $script:adviceItems[0].Button
            if ($s.AmdNrFgMode -ne 'Off' -or (Get-Launch $hw $s).Env.JAXE_XESS_FG) { throw 'Linked generation still active' }
            Set-TestPick StreamBudget '6000 MB'
            $xt.Text = 'JAXE_STREAM_FLOOR_MB=4800'
            Read-Form
            Show-Tier
            Assert-AdviceKeys ''
            Set-TestPick StreamBudget Auto
            Set-TestPick MemoryManagement Off
            $xt.Text = 'JAXE_MEMORY_AUTO=1'
            Read-Form
            Show-Tier
            Assert-AdviceKeys ''
            'PASS mixed adapters, device tiers, shared memory, failure, conflicts, linked settings and emitted game file'

            $log = "$fixture\logs\run-20260101-120000.log.err"
            $meta = "$fixture\logs\settings-20260101-120000.txt"
            [IO.File]::WriteAllText($meta,'release=unknown mode=play startedUtc=2026-01-01T12:00:00Z')
            $prefix = '2026-01-01T12:'
            $sample = 'Z  INFO jaxe_gpu::hostmem: the layer''s memory on the host device, MB: the card''s own memory in use '
            $lines = @(
                "$($prefix)00:01Z  INFO jaxe_gpu::cardmem::auto: automatic memory profile (0 inactive) size=6 bytes=6442450944 policy_bytes=6442450944 discrete=true adaptive=true",
                "$($prefix)00:02$($sample)6300 of a budget of 4000,",
                "$($prefix)00:03Z  INFO jaxe_gpu::session: boot stage=first_scene elapsed_ms=3000",
                "$($prefix)00:10Z  INFO jaxe_gpu::host: 60.0 fps, test, 8000 draws/frame",
                "$($prefix)00:15$($sample)5100 of a budget of 5000,",
                "$($prefix)01:15$($sample)4900 of a budget of 4400,"
            )
            [IO.File]::WriteAllLines($log,$lines)
            $last = Get-LastSession $fixture
            Set-LastSessionCard $last
            if (!$last.RepeatedOver -or $last.Vram.Used -ne 4900 -or $last.Vram.Budget -ne 4400 -or
                $uiLsCard.Child.Children[1].Text -notmatch '4900.*4400' -or $sessionTip.Text -notmatch 'Repeated VRAM') {
                throw 'Missing repeated pressure or paired historical budget'
            }
            # A capped run can produce the same busy-area samples as a slowdown.
            $busyLines = foreach ($second in 10,15,20) {
                "$($prefix)00:${second}Z  INFO jaxe_gpu::host: 30.0 fps, test, 8000 draws/frame"
            }
            [IO.File]::WriteAllLines($log,($lines + $busyLines))
            $last = Get-LastSession $fixture
            Set-LastSessionCard $last
            if ($last.Busy -ne 30 -or $sessionTip.Text -notmatch 'Repeated VRAM') { throw 'Busy tip displaced VRAM warning' }
            [IO.File]::WriteAllLines($log,$busyLines)
            $last = Get-LastSession $fixture
            Set-LastSessionCard $last
            if ($uiLsCard.Child.Children[2].Children[1].Text -ne '30 fps' -or
                $sessionTip.Text -notmatch 'frame rate limit' -or $sessionTip.Text -match 'processor|0\.5') {
                throw "Unexpected busy-area advice: $($sessionTip.Text)"
            }
            $englishTip = $sessionTip.Text
            $language = $s.Language
            foreach ($lang in $LangShow.Keys) {
                if ($lang -eq 'English') { continue }
                $s.Language = $lang
                Set-LastSessionCard $last
                if (!$sessionTip.Text -or $sessionTip.Text -eq $englishTip) { throw "Missing busy-area advice in $lang" }
            }
            $s.Language = $language
            [IO.File]::WriteAllLines($log,($busyLines -replace '30\.0 fps','45.0 fps'))
            Set-LastSessionCard (Get-LastSession $fixture)
            if ($sessionTip.Text -notmatch 'Ran smoothly') { throw 'Busy tip shown at 45 fps' }
            'PASS busy-area advice, translations, 45 fps boundary and VRAM priority'
            $recovery = @($lines[0..4]) + "$($prefix)00:45$($sample)3500 of a budget of 5000," + $lines[5]
            [IO.File]::WriteAllLines($log,$recovery)
            if ((Get-LastSession $fixture).RepeatedOver) { throw 'Recovery did not break the pressure sequence' }
            [IO.File]::WriteAllLines($log,($lines -replace 'policy_bytes=6442450944','policy_bytes=4294967296'))
            if ((Get-LastSession $fixture).Vram) { throw 'Simulated capacity counted as real hardware' }
            foreach ($bad in '3500 of a budget of 5000,','5100 of a budget of 0,','bad sample') {
                $lines[4] = "$($prefix)00:15$sample$bad"
                [IO.File]::WriteAllLines($log,$lines)
                if ((Get-LastSession $fixture).RepeatedOver) { throw 'One spike triggered pressure warning' }
            }
            [IO.File]::WriteAllLines($log,($lines -replace 'discrete=true','discrete=false'))
            if ((Get-LastSession $fixture).Vram) { throw 'Shared GPU history shown as VRAM' }
            [IO.File]::WriteAllLines($log,$lines)
            [IO.File]::WriteAllText($meta,'release=unknown mode=benchmark startedUtc=2026-01-01T12:00:00Z')
            $last = Get-LastSession $fixture
            Set-LastSessionCard $last
            if ($last.Vram -or $uiLsCard.Child.Children[1].Children[1].Text -ne '60 fps') { throw 'Benchmark or stale history leaked' }
            'PASS measured memory, irregular samples, spike, missing data, shared GPU and non-Play controls'
            return
        }
        function Assert-Inspector($key, $expected) {
            # Use the same row event as a player. Selection changes must refresh the
            # current inspector without needing a second mouse enter.
            if ($script:uiDescKey -ne $key) {
                $row = $script:uiRows[$key]
                $enter = [Windows.Input.MouseEventArgs]::new([Windows.Input.Mouse]::PrimaryDevice, 0)
                $enter.RoutedEvent = [Windows.Input.Mouse]::MouseEnterEvent
                $row.Border.RaiseEvent($enter)
            }
            $cards = $uiInspBody.Children[2].Children
            $now = $cards[0].Child.Children[1].Text
            $base = $cards[1].Child.Children[1].Text
            if ($script:uiDescKey -ne $key -or $now -cne $expected -or $base -cne (TL 'opt.Profile' 'Profile')) {
                throw "$key inspector showed '$now' / '$base', expected '$expected' with Profile as the default"
            }
        }
        if ($Rdna1) {
            $card = $script:uiProfCards | Where-Object Tag -eq 'RX 5000'
            $other = $script:uiProfCards | Where-Object Tag -eq 'Other'
            $launch = Get-Launch $hw $s -ForGame
            if (!$card.IsChecked -or $card.NameTb.Text -ne 'RX 5600 XT' -or
                $card.HardwareBadge.Visibility -ne 'Visible' -or $card.Visibility -ne 'Visible' -or
                $other.Visibility -ne 'Collapsed' -or $launch.Cmd[1] -ne 'series-s' -or
                $launch.Env.JAXE_GPU_PROFILE_SHOWN -ne 'RX 5000') { throw 'RX 5000 Auto card was not selected' }
            $s.Extra = 'JAXE_RDNA1_AUTO=0'
            Show-Tier -FromEdit
            if ($card.IsChecked -or $other.IsChecked -or $other.Visibility -ne 'Collapsed' -or
                $s.Profile -ne 'Auto' -or (Get-Launch $hw $s).GpuProfile -ne 'Other') { throw 'RX 5000 opt-out still shows the tuned profile' }
            $s.Extra = ''
            Show-Tier -FromEdit
            if (!$card.IsChecked -or $other.Visibility -ne 'Collapsed') { throw 'RX 5000 Auto was not restored' }
            $result = @{Gpu='AMD Radeon RX 9070 XT'; Kind='discrete'; DedicatedMB=16384; Pci='1002:7550'}
            [void](Update-ProfileAdapter $script:updatedHardware $result)
            Update-ProfCardTexts
            Show-Tier -FromEdit
            $native = Get-Launch $hw $s -ForGame
            if ($card.Visibility -ne 'Collapsed' -or $native.Cmd[1] -ne 'series-x' -or
                $native.Env.JAXE_GPU_PROFILE_SHOWN -eq 'RX 5000') { throw 'RX 5000 remained after adapter change' }
            $result = @{Gpu='AMD Radeon Graphics'; Kind='discrete'; DedicatedMB=4096; Pci='1002:7340'}
            [void](Update-ProfileAdapter $script:updatedHardware $result)
            Update-ProfCardTexts
            Show-Tier -FromEdit
            if (!$card.IsChecked -or (Get-Launch $hw $s -ForGame).Game.resolution -ne '1280x720') { throw 'RX 5000 PCI correction failed' }
            'RX 5000 WPF Auto, badge, adapter change and PCI correction passed'
            return
        }
        if ($Polaris) {
            $card = $script:uiProfCards | Where-Object Tag -eq 'Auto'
            $launch = Get-Launch $hw $s -ForGame
            if (!$card.IsChecked -or $card.NameTb.Text -ne 'RX 580 2048SP' -or
                $card.HardwareBadge.Visibility -ne 'Visible' -or $card.DescTb.Text -notmatch 'Polaris' -or
                $launch.Env.JAXE_POLARIS_AUTO -ne '1' -or $launch.Cmd[1] -ne 'series-s' -or
                $launch.Game.resolution -ne '1920x1080' -or $launch.Game.upscaler_mode -ne 'performance') {
                throw "Polaris Auto card was not selected ($($card.NameTb.Text), $($hw.Gen), $($s.Profile))"
            }
            $result = @{Gpu='AMD Radeon RX 9070 XT'; Kind='discrete'; DedicatedMB=16384; Pci='1002:7550'}
            Set-RebarStatus $result @{Build=26100; Windows='Windows'; Boot='UEFI'}
            $native = Get-Launch $hw $s -ForGame
            if ($card.Visibility -ne 'Collapsed' -or $card.HardwareBadge.Visibility -eq 'Visible' -or
                $native.GpuProfile -ne 'RX 9000' -or
                $native.Env.Contains('JAXE_POLARIS_AUTO') -or $native.Cmd[1] -ne 'series-x' -or
                $native.Game.upscaler_mode -eq 'performance') { throw 'Polaris remained after adapter change' }
            'Polaris WPF Auto, badge and return to RDNA4 passed'
            return
        }
        $answer = 'Yes'
        function Show-Msg($text,$buttons) {
            if ($buttons -eq 'YesNo') { return $answer }
            $script:lastMessage = $text
        }
        $click = [Windows.Controls.Primitives.ButtonBase]::ClickEvent
        if ($Upgrade) {
            $before = [IO.File]::ReadAllText($Ini)
            $record = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:7480`t8192`tyes`tAMD Radeon RX 7600")
            Set-RebarStatus $record @{Build=26100; Windows='Windows'; Boot='UEFI'}
            function Assert-AdapterNotice([bool]$different) {
                $bar = $script:barChip
                $spoken = [Windows.Automation.AutomationProperties]::GetName($bar)
                if ($bar.Tag.Gpu -ne 'AMD Radeon RX 7600' -or $bar.Tag.State -ne 'likely' -or
                    $bar.ToolTip -ne $bar.Tag.Tip -or $bar.ToolTip -notlike '*build 26100*' -or
                    ($bar.ToolTip -like '*Launcher profile GPU: AMD Radeon RX 9070 XT*') -ne $different -or
                    ($bar.Notice.Text -like '*Jaxe uses AMD Radeon RX 7600*') -ne $different -or
                    ($spoken -like '*Jaxe uses AMD Radeon RX 7600*') -ne $different -or $script:barPid) {
                    throw "Stale ReBAR comparison on $($s.ProfileRules): $($bar.ToolTip)"
                }
            }
            Assert-AdapterNotice $true
            $launch = Get-Launch $hw $s
            if ($hw.Gen -ne 'RDNA4' -or $launch.Game.resolution -ne 'default' -or $launch.Game.upscaler_mode -ne 'default' -or
                $s.FrameGen -ne 'FSR 2x' -or $s.Console -ne 'Series S' -or $s.D_lod_scale -ne '0.5') {
                throw 'An upgrade or background GPU probe changed a saved setup'
            }
            $answer = 'No'
            $autoBtn.RaiseEvent([Windows.RoutedEventArgs]::new($click))
            if ([IO.File]::ReadAllText($Ini) -cne $before -or $s.ProfileRules -ne 'Classic' -or $s.FrameGen -ne 'FSR 2x') {
                throw 'Declining Detect changed settings'
            }
            Select-Page $pGr.Index
            $rules = $boxes.ProfileRules
            if ($rules.SelectedItem.Tag -ne 'Classic') { throw 'Upgrade did not show Classic' }
            $rules.SelectedIndex = 1
            Assert-AdapterNotice $false
            $launch = Get-Launch $hw $s
            if ($hw.Gen -ne 'RDNA3' -or $launch.Game.resolution -ne '1920x1080' -or $launch.Game.upscaler_mode -ne 'performance' -or
                $s.FrameGen -ne 'FSR 2x' -or $s.Console -ne 'Series S' -or $s.D_lod_scale -ne '0.5') {
                throw 'Opting in lost overrides or missed the cached GPU result'
            }
            Save-Settings $s
            if ((Load-Settings).ProfileRules -ne 'Updated') { throw 'Opt-in lost on restart' }
            $boxes.Console.SelectedItem = @($boxes.Console.Items | Where-Object { $_.Tag -eq 'PS5 Pro' })[0]
            Read-Form
            $s.Profile = 'Auto'
            Select-Page $pSy.Index
            $optimizer = $boxes.ShaderOptimizer
            if ($optimizer.SelectedItem.Tag -ne 'Auto') { throw 'Upgrade missed optimizer default' }
            $optimizer.SelectedIndex = 3
            Save-ProfileSlot 1
            $boxes.Console.SelectedIndex = 0
            $optimizer.SelectedIndex = 0
            $rules.SelectedIndex = 0
            Assert-AdapterNotice $true
            if ($hw.Gen -ne 'RDNA4' -or (Get-Launch $hw $s).Game.resolution -ne 'default') { throw 'Classic failed to restore the prior output' }
            $s.Profile = 'RX 9000'
            Restore-ProfileSlot 1
            Assert-AdapterNotice $false
            if ($s.Profile -ne 'Auto' -or $s.ProfileRules -ne 'Updated' -or $hw.Gen -ne 'RDNA3') { throw 'Lost updated slot' }
            if ($optimizer.SelectedItem.Tag -ne 'PLACE') { throw 'Saved optimizer lost' }
            if ($s.Console -ne 'PS5 Pro' -or 'ps5-pro' -notin (Get-Launch $hw $s).Cmd) { throw 'Saved Pro profile lost' }
            $oldSlot = '{"Slot1":{"Profile":"RX 9000","Settings":{"Resolution":"Profile","FrameRate":"Profile"}}}'
            [IO.File]::WriteAllText($ProfFile,$oldSlot)
            Restore-ProfileSlot 1
            if ((Load-Settings).ProfileRules -ne 'Classic' -or $hw.Gen -ne 'RDNA4' -or
                [IO.File]::ReadAllText($ProfFile) -cne $oldSlot) { throw 'Old slot was reinterpreted or rewritten' }
            Assert-AdapterNotice $true
            if ($optimizer.SelectedItem.Tag -ne 'Auto') { throw 'Legacy slot inherited a trial' }
            $optimizer.SelectedIndex = 4
            $answer = 'Yes'
            $autoBtn.RaiseEvent([Windows.RoutedEventArgs]::new($click))
            Assert-AdapterNotice $false
            if ($s.ProfileRules -ne 'Updated' -or $hw.Gen -ne 'RDNA3' -or $s.FrameGen -ne 'Off' -or $s.Profile -ne 'Auto') {
                throw 'Confirmed Detect failed to apply the updated profile'
            }
            if ((Load-Settings).ShaderOptimizer -ne 'Auto') { throw 'Detect did not reset the optimizer' }
            if ($s.Console -ne 'Profile') { throw 'Detect did not reset the console profile' }
            $export = Join-Path $fixture 'export.jaxe.ini'
            $s.Console = 'PS5 Pro'
            Write-LauncherSettings $s $export
            $lines = [IO.File]::ReadAllLines($export)
            if ('ProfileRules=Updated' -notin $lines) { throw 'Export lost profile rules' }
            if ('ShaderOptimizer=Auto' -notin $lines) { throw 'Export lost optimizer' }
            $import = [ordered]@{ ProfileRules='Updated'; Extra='keep'; ShaderOptimizer='Combined'; Console='Profile' }
            [IO.File]::WriteAllLines($export,[string[]]($lines | Where-Object { $_ -notmatch '^(ProfileRules|ShaderOptimizer)=' }))
            [void](Import-LauncherSettings $import $export)
            if ($import.ShaderOptimizer -ne 'Auto') { throw 'Legacy export inherited a trial' }
            if ($import.ProfileRules -ne 'Classic') { throw 'Old export did not select Classic' }
            [IO.File]::WriteAllLines($export,$lines)
            [void](Import-LauncherSettings $import $export)
            if ($import.ProfileRules -ne 'Updated') { throw 'New export lost opt-in' }
            if ($import.Console -ne 'PS5 Pro') { throw 'New export lost Pro profile' }
            $import.ShaderOptimizer = 'PLACE'
            [IO.File]::WriteAllLines($export,[string[]]@('Resolution=Profile','UpscaleQuality=Profile','FrameRate=Profile','ProfileRules=Updated'))
            [void](Import-LauncherSettings $import $export)
            if ($import.ShaderOptimizer -ne 'PLACE') { throw 'Display settings changed optimizer' }
            [IO.File]::WriteAllLines($export,[string[]]@('Resolution=invalid','UpscaleQuality=Native','FrameRate=45','Extra=replace'))
            [void](Import-LauncherSettings $import $export)
            if ($import.ShaderOptimizer -ne 'PLACE') { throw 'Partial import changed optimizer' }
            if ($import.ProfileRules -ne 'Updated' -or $import.FrameRate -ne '45' -or $import.Extra -ne 'keep') {
                throw 'Partial import changed profile rules or bypassed the choice list'
            }
            Set-RebarStatus $null @{Build=26100; Windows='Windows'; Boot='UEFI'} 'The GPU check timed out.'
            $rules.SelectedIndex = 0
            if ($barChip.Tag.State -ne 'unknown' -or $barChip.ToolTip -notlike '*timed out*9070 XT*selection unverified*' -or
                $barChip.ToolTip -like '*7600*') { throw 'Failed probe kept a stale profile or lost the failure' }
            $barChip.Tag = $null
            $barChip.IsEnabled = $false
            $rules.SelectedIndex = 1
            if ($barChip.Tag -or $barChip.IsEnabled) { throw 'A profile change replaced a pending check' }
            'PASS upgrade, late probe, Detect cancellation, reversible opt-in, saved setups and imports'
            return
        }
        if ($s.ProfileRules -ne 'Classic') { throw 'New setups must start on Classic' }
        Select-Page $pDe.Index
        Assert-Inspector D_particle_quality 'Game default'
        Assert-Inspector D_upscaler_sharpening '100%'
        Assert-Inspector D_screen_lighting 'Off'
        $s.AutoHideHelp = 'On'
        Show-Tier -FromEdit
        Assert-Inspector D_directional_shadow_quality 'Medium'
        $tip = $script:uiRows.D_directional_shadow_quality.Border.ToolTip
        if ($tip.Content.Text -notlike '*Profile*Medium*') { throw 'Profile value missing from hidden sidebar tooltip' }
        $shadows = $boxes.D_directional_shadow_quality
        $shadows.SelectedItem = $shadows.Items | Where-Object Tag -eq 'high'
        Assert-Inspector D_directional_shadow_quality 'high'
        if ($tip.Content.Text -like '*Medium*') { throw 'Stale Profile tooltip on manual setting' }
        $s.AutoHideHelp = 'Off'
        Show-Tier -FromEdit
        $uiInspBody.Children[3].RaiseEvent([Windows.RoutedEventArgs]::new($click))
        Assert-Inspector D_directional_shadow_quality 'Medium'
        $saved = Load-Settings
        if ($saved.D_directional_shadow_quality -ne 'Profile' -or $shadows.SelectedItem.Tag -ne 'Profile' -or
            (Get-Launch $hw $saved -ForGame).Game.directional_shadow_quality -ne 'medium') {
            throw 'The inspector must keep the automatic choice after a reset and reload'
        }
        'PASS Profile values in the sidebar, manual override and reset'
        $sim = $boxes.FastSimulation
        if (!$sim -or $sim.Items.Count -ne 4 -or $s.FastSimulation -ne 'Work batches') { throw 'Missing Fast simulation choices or wrong default' }
        foreach ($mode in 'Work batches','Background updates','Combined','Off') {
            $sim.SelectedItem = $sim.Items | Where-Object Tag -eq $mode
            Read-Form
            Save-Settings $s
            $saved = Load-Settings
            $launch = Get-Launch $hw $saved -ForGame
            $expected = @{'Work batches'='jobs';'Background updates'='background';Combined='1';Off='0'}[$mode]
            if ($saved.FastSimulation -ne $mode -or $launch.Env.JAXE_FAST_SIM -ne $expected) {
                throw "Fast simulation lost $mode on restart"
            }
        }
        'PASS Fast simulation selection, restart and reset'
        Select-Page $pGr.Index
        $consoleBox = $boxes.Console
        Assert-Inspector Console 'Series X'
        Assert-Inspector FrameRate '60 fps'
        Assert-Inspector Resolution 'Game default'
        $pro = @($consoleBox.Items | Where-Object { $_.Tag -eq 'PS5 Pro' })
        if ($pro.Count -ne 1) { throw 'Missing PS5 Pro console choice' }
        $consoleBox.SelectedItem = $pro[0]
        Read-Form
        Save-Settings $s
        $saved = Load-Settings
        if ($saved.Console -ne 'PS5 Pro' -or 'ps5-pro' -notin (Get-Launch $hw $saved).Cmd) {
            throw 'PS5 Pro selection did not reach the engine after reload'
        }
        $consoleBox.SelectedIndex = 0
        Read-Form
        if ($s.Console -ne 'Profile' -or 'series-x' -notin (Get-Launch $hw $s).Cmd) {
            throw 'Leaving PS5 Pro did not restore Profile'
        }
        'PASS PS5 Pro selection, restart and reset'
        $boxes.ProfileRules.SelectedIndex = 1
        if ($s.ProfileRules -ne 'Updated') { throw 'Fresh setup could not opt into Updated' }
        Assert-Inspector Resolution '1440p'
        foreach ($fps in $tuneBox.Items) {
            $s.FrameRate = "$fps"; Set-Val FrameRate; Read-Form
            if ($s.FrameRate -ne "$fps" -or !$LinkedRate.Contains("$fps")) { throw "Tune target $fps became $($s.FrameRate)" }
        }
        'PASS all offered targets round trip'
        $s.FrameRate='45'; Set-Val FrameRate
        foreach ($lang in $LangShow.Keys) {
            Initialize-LauncherLanguage $lang
            if ($lang -eq 'English') { continue }
            foreach ($key in 'ui.gameDefault','ui.guardReported','ui.spatialOnly','ui.motionOnly','ui.now','ui.default','ui.tipProfile',
                'ui.gpuSeries','ui.gpuDetected','ui.gpuIdentified','ui.genericActive','lbl.GenericProfile','help.GenericProfile','play.prof.Auto','play.prof.Other',
                'ui.profLowNote','ui.smallCard','ui.seriesSNoFg','ui.profileReset','lbl.ProfileRules','help.ProfileRules','opt.Classic','opt.Updated','ui.confirmDetect',
                'sec.Legacy hardware and low memory','lbl.SupportPack','lbl.PackStorage','lbl.PackTextures','lbl.PackRam','lbl.PackApu','lbl.PackDsp','help.SupportPack','help.PackStorage','help.PackTextures','help.PackRam','help.PackApu','help.PackDsp','pack.requested','pack.skipped','pack.autoBadge','pack.ramBadge','opt.Custom',
                'lbl.ShaderOptimizer','help.ShaderOptimizer','opt.Original','opt.Combined','probe.newest','probe.override','fix.nvidiaMesh.title','fix.nvidiaMesh.desc','ui.fixAuto','ui.fixDisable') {
                if (!$script:i18n[$lang][$key]) { throw "Missing $key in $lang" }
            }
        }
        Select-Page $pNr.Index
        if ($boxes.AmdNrQuickNr.Items.Count -ne 3) { throw 'RX 9000 option missing on startup' }
        $before = [IO.File]::ReadAllText($Ini)
        $record = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:1234`t6144`tno`tAMD Radeon RX 6000")
        Set-RebarStatus $record @{Build=26100; Windows='Windows'; Boot='UEFI'}
        Assert-Inspector D_texture_streaming_quality 'Low'
        $badge = @($uiProfCards | Where-Object {$_.HardwareBadge.Visibility -eq 'Visible'})
        if ($boxes.AmdNrQuickNr.Items.Count -ne 2 -or $s.FrameRate -ne '45' -or
            $hw.VramGB -ne 6 -or $hw.Gen -ne 'RDNA2' -or $hwT2.Text -ne $hw.Gpu -or
            $badge.Count -ne 1 -or $badge[0].Tag -ne 'RX 6000' -or $smallCardBtn.Visibility -ne 'Visible' -or
            (Get-Launch $hw $s).Game.resolution -ne '1920x1080' -or [IO.File]::ReadAllText($Ini) -cne $before) {
            throw 'DXGI update did not refresh the active GPU safely'
        }
        $s.FrameRate='30 game, 60 shown'; Set-Val FrameRate
        $smallCardBtn.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        $saved = Load-Settings
        $launch = Get-Launch $hw $saved
        if ('series-s' -notin $launch.Cmd -or $launch.Game.frame_gen -ne 'off' -or $launch.Game.frame_rate -ne '30') {
            throw 'Small-card choice lost after restart'
        }
        $s.Engine = 'RX 6000 build'; Set-Val Engine
        $s.CrashFix = 'Off'; Set-Val CrashFix
        $xt.Text = 'JAXE_RX6000_GLASS_OPT=off;JAXE_RX6000_QUAD_EDGES=0;JAXE_RX6000_LIVE_LANES=0;JAXE_NO_LIVE_QUADS=all;JAXE_HEAT_HAZE=0'
        Read-Form; Save-Settings $s
        $before = [IO.File]::ReadAllText($Ini)
        $answer = 'No'
        $autoBtn.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        if ([IO.File]::ReadAllText($Ini) -cne $before) { throw 'Cancelled Detect changed the RX 6000 overrides' }
        $answer = 'Yes'
        $autoBtn.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        $saved = Load-Settings
        $launch = Get-Launch $hw $saved
        if ($saved.Engine -ne 'Auto' -or $saved.CrashFix -ne 'Auto' -or $saved.Extra -ne 'JAXE_HEAT_HAZE=0' -or
            $xt.Text -ne $saved.Extra -or $launch.Env.JAXE_RX6000_GLASS_OPT -cne 'both' -or
            $launch.Env.JAXE_RX6000_QUAD_EDGES -ne 1 -or
            (Get-Launch $hw $saved -ForGame).Env.JAXE_RX6000_QUAD_EDGES -ne 1) {
            throw 'RX 6000 Detect did not restore automatic edge protection on restart'
        }
        if ($launch.Game.resolution -ne '1920x1080' -or $launch.Game.upscaler_mode -ne 'quality' -or
            $lastMessage -notlike '*1080p*' -or $lastMessage -notlike '*FSR Quality*') { throw 'Detect output disagrees with Play' }
        $s.Resolution='936p'; Set-Val Resolution
        $s.UpscaleQuality='Balanced'; Set-Val UpscaleQuality
        $record = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:7480`t8192`tyes`tAMD Radeon RX 7600")
        Set-RebarStatus $record @{Build=26100; Windows='Windows'; Boot='UEFI'}
        $launch = Get-Launch $hw $s
        if ($launch.Env.Contains('JAXE_RX6000_GLASS_OPT') -or $launch.Env.Contains('JAXE_RX6000_QUAD_EDGES') -or
            $boxes.AmdNrQuickNr.Items.Count -ne 3 -or $smallCardBtn.Visibility -ne 'Collapsed' -or
            $launch.Game.resolution -ne '1664x936' -or $launch.Game.upscaler_mode -ne 'balanced') {
            throw 'GPU correction changed manual choices or left stale controls'
        }
        'PASS GPU correction, Series S shortcut, Detect and saved launch'
        Select-Page $pFx.Index
        $mesh = $script:fixRows | Where-Object { $_.Fix.K -eq 'nvidiaMesh' }
        if (!$mesh -or $mesh.Card.Visibility -ne 'Collapsed') { throw 'Expected a hidden NVIDIA fix on Radeon' }
        $system = @{Build=26100; Windows='Windows'; Boot='UEFI'}
        $nv = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t10DE:21C4`t6144`tno`tNVIDIA GeForce GTX 1660 SUPER")
        Set-RebarStatus $nv $system
        $s.Profile = 'Auto'
        Show-Tier
        if ($mesh.Card.Visibility -ne 'Visible' -or $mesh.Apply.Visibility -ne 'Visible' -or
            $mesh.State.Label.Text -ne (TL 'ui.fixAuto' 'Auto (on)') -or
            $mesh.Apply.Label.Text -ne (TL 'ui.fixDisable' 'Turn off') -or
            $mesh.Reset.Visibility -ne 'Collapsed' -or $s.Extra -match 'JAXE_NVIDIA_MESH_GUARD' -or
            (Get-Launch $hw $s -ForGame).Env.JAXE_NVIDIA_MESH_GUARD -ne '1') { throw 'Expected automatic NVIDIA fix on Auto' }
        foreach ($flag in 'JAXE_STRICT_SHADERS=1','JAXE_DRIVE_BENCH=1') {
            $strict = @{} + $s
            $strict.Extra = "$flag;JAXE_NVIDIA_MESH_GUARD=1"
            if ((Get-Launch $hw $strict).Env.Contains('JAXE_NVIDIA_MESH_GUARD')) { throw "NVIDIA fix leaked into $flag" }
        }
        $mesh.Apply.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        $saved = Load-Settings
        if ($mesh.Reset.Visibility -ne 'Visible' -or
            (Get-Launch $hw $saved -ForGame).Env.JAXE_NVIDIA_MESH_GUARD -ne '0') { throw 'Lost NVIDIA opt-out after restart' }
        $other = $uiProfCards | Where-Object Tag -eq 'Other'
        $detected = $uiProfCards | Where-Object Tag -eq 'Auto'
        if ($other.Visibility -ne 'Collapsed' -or !$detected.IsChecked -or !$detected.IsEnabled -or
            $detected.NameTb.Text -ne 'GTX 1660 SUPER' -or $detected.HardwareBadge.Visibility -ne 'Visible' -or
            $resetHint.Text -notlike '*GTX 1660 SUPER*GTX 16 Series*') { throw 'Missing NVIDIA identification' }
        [void]$detected.ApplyTemplate()
        $highlight = $detected.Template.FindName('Sel',$detected)
        if ($highlight.Opacity -ne 1 -or $highlight.BorderBrush -ne (Sty 'GoodBrush') -or
            $highlight.Background -ne (Sty 'GoodSoftBrush')) { throw 'Detected GPU is not highlighted in green' }
        $s.Resolution = '936p'; Set-Val Resolution
        foreach ($blocked in $uiProfCards | Where-Object { $_ -ne $detected }) {
            if ($blocked.IsEnabled) { throw "Unrelated card is clickable: $($blocked.Tag)" }
            # Also simulate a Checked event queued before adapter correction.
            $blocked.IsChecked = $true
            if ($s.Profile -ne 'Auto' -or $s.Resolution -ne '936p' -or !$detected.IsChecked -or $blocked.IsChecked -or
                (Get-Launch $hw $s).Env.JAXE_NVIDIA_MESH_GUARD -ne '0') { throw "Stale click applied $($blocked.Tag)" }
        }
        'PASS detected NVIDIA card blocks unrelated choices without resetting settings'
        $mesh.Reset.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        if ((Get-Launch $hw (Load-Settings) -ForGame).Env.JAXE_NVIDIA_MESH_GUARD -ne '1' -or
            $s.Extra -match 'JAXE_NVIDIA_MESH_GUARD') { throw 'Reset did not restore automatic NVIDIA fix on detected card' }
        Add-ExtraSwitch 'JAXE_NVIDIA_MESH_GUARD' '1'
        if ((Get-Launch $hw (Load-Settings)).Env.JAXE_NVIDIA_MESH_GUARD -ne '1') { throw 'Lost existing NVIDIA opt-in' }
        foreach ($adapter in $record,(ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t8086:56A0`t8192`tno`tIntel Arc A770"))) {
            Set-RebarStatus $adapter $system
            if ($mesh.Reset.Visibility -ne 'Visible' -or (Get-Launch $hw $s).Env.Contains('JAXE_NVIDIA_MESH_GUARD')) {
                throw 'Stale NVIDIA fix reached a different adapter or could not be reset'
            }
        }
        $mesh.Reset.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        if ((Get-Launch $hw (Load-Settings)).Env.Contains('JAXE_NVIDIA_MESH_GUARD')) { throw 'Reset enabled the fix on Intel' }
        Set-RebarStatus $nv $system
        if ((Get-Launch $hw (Load-Settings)).Env.JAXE_NVIDIA_MESH_GUARD -ne '1') { throw 'Reset did not persist' }
        'PASS automatic NVIDIA mesh guard, strict runs, opt-out, restart, profiles, adapter changes and reset'

        Select-Page $pSy.Index
        if ((Get-Val $boxes.SupportPack) -ne 'Auto' -or $boxes.PackRam.IsEnabled -or !$boxes.PackRam.IsChecked) { throw 'Automatic RAM indicator' }
        if ($cpuRamBadge.Visibility -ne 'Visible' -or $cpuRamDetail.Text -ne ((TL 'pack.ramBadge' 'Low RAM mode ({0} GB)') -f 16)) { throw 'RAM-only automatic badge' }
        $oldGpu = $hwT2.Text
        $oldProfile = (Get-Launch $hw $s).GpuProfile
        $cpuFixture = @{Threads=8;CpuLayout=@{Cores=4;Fast=4;Threads=8};RamGB=32;Gpu='AMD Radeon RX 6600';VramGB=8}
        $pick = @{} + $Defaults
        $pick.Extra = 'JAXE_DSTORAGE_WORKERS=2;JAXE_APU_WORKERS=1;JAXE_DSP_THREAD=1'
        $support = (Get-Launch $cpuFixture $pick -ForGame).Env.JAXE_SUPPORT_PACK -split ','
        Update-CpuRamBadge $cpuFixture $pick.SupportPack $support
        if ($cpuRamBadge.Visibility -ne 'Visible' -or $cpuRamDetail.Text -ne 'CPU 4C / 8T' -or
            $cpuRamBadge.ToolTip -ne (T 'lbl.PackStorage')) { throw 'CPU badge included GPU or manual audio' }
        $cpuFixture.RamGB=8
        Update-CpuRamBadge $cpuFixture 'Auto' ((Get-Launch $cpuFixture $pick).Env.JAXE_SUPPORT_PACK -split ',')
        if ($cpuRamDetail.Text -notlike ('CPU 4C / 8T*' + ((TL 'pack.ramBadge' 'Low RAM mode ({0} GB)') -f 8)) -or $cpuRamTitle.Text -ne (TL 'pack.autoBadge' 'Legacy support selected automatically')) { throw 'Combined CPU and RAM badge' }
        Update-CpuRamBadge $cpuFixture 'Auto' @('textures')
        if ($cpuRamBadge.Visibility -ne 'Collapsed' -or $cpuRamDetail.Text -or $hwT2.Text -ne $oldGpu -or
            (Get-Launch $hw $s).GpuProfile -ne $oldProfile) { throw 'Graphics profile and CPU/RAM badge must be independent' }
        Show-Tier
        'PASS automatic CPU, RAM and combined badge, GPU-only stays separate'
        Read-Form
        if ($s.PackRam -ne 'Off') { throw 'Automatic choice leaked into Custom' }
        $boxes.SupportPack.SelectedIndex = [array]::IndexOf($choices.SupportPack, 'Custom')
        if ((Get-Val $boxes.SupportPack) -ne 'Custom' -or $boxes.PackRam.IsChecked) { throw 'New custom settings' }
        if (!$boxes.PackRam.IsEnabled -or $cpuRamBadge.Visibility -ne 'Collapsed') { throw 'Custom mode retained automatic badge' }
        $boxes.PackRam.IsChecked = $true
        Save-Settings $s
        $after = Load-Settings
        if ($after.SupportPack -ne 'Custom' -or $after.PackRam -ne 'On') { throw 'Pack did not persist' }
        Save-ProfileSlot 1
        if ((Get-ProfileSlots).Slot1.Settings.PackRam -or
            (Write-LauncherSettings $s '') -match '^(SupportPack|PackRam)=') { throw 'Trials exported' }
        $boxes.SupportPack.SelectedIndex = [array]::IndexOf($choices.SupportPack, 'Auto')
        if (!$boxes.PackRam.IsChecked -or $boxes.PackRam.IsEnabled -or $cpuRamBadge.Visibility -ne 'Visible') { throw 'Automatic support after Custom' }
        $boxes.SupportPack.SelectedIndex = [array]::IndexOf($choices.SupportPack, 'Off')
        Read-Form
        if ($boxes.PackRam.IsChecked -or $s.PackRam -ne 'On' -or $cpuRamBadge.Visibility -ne 'Collapsed') { throw 'Off lost saved choices or badge did not clear' }
        if ($boxes.PackRam.IsEnabled -or (Get-Launch $hw $s).Env.Contains('JAXE_SUPPORT_PACK')) { throw 'Pack rollback' }
        'PASS support controls, save, rollback and export isolation'
        $boxes.GenericProfile.IsChecked = $true
        Read-Form; Save-Settings $s
        $saved = Load-Settings
        if ($saved.GenericProfile -ne 'On' -or $saved.Resolution -ne '936p' -or $detected.IsChecked -or
            $other.Visibility -ne 'Collapsed' -or (Get-Launch $hw $saved).GpuProfile -ne 'Other') {
            throw 'Local fallback or restart failed'
        }
        Save-ProfileSlot 1
        if ((Get-ProfileSlots).Slot1.Settings.GenericProfile -or (Get-ProfileSlots).Slot1.Settings.LegacyGpu -or
            (Write-LauncherSettings $s '') -match '^(GenericProfile|LegacyGpu)=') {
            throw 'A local override was exported'
        }
        $detected.IsChecked = $true
        if ($boxes.GenericProfile.IsChecked -or $s.GenericProfile -ne 'Off' -or $s.Resolution -ne '936p' -or
            (Get-Launch $hw $s).GpuProfile -ne 'GTX 16xx') { throw 'Returning to detected profile changed settings' }

        $TitleId = 'abc'
        $portable = Join-Path $fixture 'other.json'
        $payload = @{ Version=1; Title=$TitleId; Profile='Other'; Files=@{}
            Launcher=@('GenericProfile=On','LegacyGpu=Experimental','FrameRate=45','SupportPack=On','PackTextures=On'); Slots=@{
                Slot1=@{ Profile='Other'; Settings=@{ GenericProfile='On'; LegacyGpu='Off'; Resolution='936p'; SupportPack='On'; PackTextures='On' } }
            }
        }
        Write-ProfileRecord $portable ($payload | ConvertTo-Json -Depth 7)
        [void](Import-PortableProfile $portable $s)
        $saved = Load-Settings
        if ($saved.SupportPack -ne 'Off' -or $saved.PackTextures -ne 'Off' -or $saved.PackRam -ne 'On') { throw 'Portable profile changed local trials' }
        if ($saved.Profile -ne 'Auto' -or $saved.GenericProfile -ne 'Off' -or $saved.LegacyGpu -ne 'Auto' -or $saved.FrameRate -ne '45' -or
            (Get-Launch $hw $saved).GpuProfile -ne 'GTX 16xx') { throw 'Portable profile replaced detected card' }
        Restore-ProfileSlot 1
        if ($s.GenericProfile -ne 'Off' -or $s.LegacyGpu -ne 'Auto' -or !$detected.IsChecked -or $s.Resolution -ne '936p') {
            throw 'Imported slot replaced detected card'
        }
        Write-ProfileSlots $payload.Slots
        Restore-ProfileSlot 1
        if ($s.GenericProfile -ne 'Off' -or $s.LegacyGpu -ne 'Auto' -or !$detected.IsChecked -or $s.Profile -ne 'Auto') {
            throw 'Legacy local slot replaced detected card'
        }
        if ($s.SupportPack -ne 'Off' -or $s.PackTextures -ne 'Off' -or $s.PackRam -ne 'On') { throw 'Slot changed local trials' }
        'PASS local fallback, return to detected card, portable and local slots'
        Set-RebarStatus @{Gpu='NVIDIA GeForce RTX 3050 Laptop GPU'; Kind='discrete'; DedicatedMB=4096; Pci='10de:25a2'} $system
        if (!$detected.IsChecked -or $detected.DescTb.Text -notlike '*/ NVIDIA 4 GB' -or
            $detected.HardwareBadge.Visibility -ne 'Visible') { throw 'Missing NVIDIA 4 GB hardware card' }
        'PASS detected NVIDIA 4 GB profile card'
        foreach ($fps in '15','20') {
            $s.FrameRate = $fps; Set-Val FrameRate; Read-Form
            if ($s.FrameRate -ne $fps -or $LinkedRate[$fps] -ne $fps) { throw "Low frame cap $fps did not round trip" }
        }
        $s.FrameRate = 'Profile'; Set-Val FrameRate
        'PASS low frame caps round trip'
        foreach ($model in 'GTX 1060','GTX 1080','GTX 1080 Ti') {
            $adapter = @{Gpu="NVIDIA GeForce $model"; Kind='discrete'; DedicatedMB=8192; Pci='10de:1b80'}
            Set-RebarStatus $adapter $system
            if ($detected.DescTb.Text -like '*/ NVIDIA 4 GB' -or $detected.NameTb.Text -ne $model -or $resetHint.Text -notlike '*GTX 10 Series*' -or
                (Get-Launch $hw $s).GpuProfile -ne 'GTX 10xx' -or !$detected.IsChecked) { throw "Wrong model for $model" }
        }
        'PASS distinct GTX 1060 and 1080 models in one family'
        Select-Page $pPl.Index
        if ($legacySection.Wrap.Visibility -ne 'Visible') { throw 'No compatibility card for GTX 1080 Ti' }
        $legacySection.Wrap.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.FrameworkElement]::LoadedEvent))
        $compat = $boxes.LegacyGpu
        if (!$compat -or $compat.SelectedItem.Tag -ne 'Auto') { throw 'Play compatibility setting missing' }
        foreach ($mode in 'Experimental','Off','Auto') {
            $compat.SelectedIndex = [array]::IndexOf($choices.LegacyGpu, $mode)
            Save-Settings $s
            $restored = Load-Settings
            $preview = Get-Launch $hw $restored -ForGame
            if ($restored.LegacyGpu -ne $mode -or ($mode -eq 'Auto' -and $preview.Env.Contains('JAXE_LEGACY_GPU')) -or
                ($mode -ne 'Auto' -and $preview.Env.JAXE_LEGACY_GPU -ne $mode)) { throw "Play lost $mode on restart" }
        }
        'PASS Play compatibility selection survives restart and returns to Auto'
    } finally {
        $env:LOCALAPPDATA = $oldLocal
        if ((Split-Path $fixture -Parent) -eq $env:TEMP.TrimEnd('\') -and (Split-Path $fixture -Leaf) -match '^jaxe-profile-ui-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fixture -Recurse -Force
        }
    }
    return
}

$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.EndBlock.Statements) {
    if (($node -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -in 'Get-Profile','Get-Series','Get-SeriesProfile','Get-ProfileDisplay','Reset-AutoSettings',
            'Set-LearnedFsrScale','Get-Launch','Get-LinkedFrameGen','Get-HardwareSupport','Get-CpuWorkerPlan','Set-UploadPolicy','Get-GameResolution','Get-GameUltrawide',
            'Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey','Set-StreamPolicy',
            'Set-LensEffects','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-ThemeHex','Remove-Star',
            'Get-RadioOverride','Get-UserSwitches','Load-Settings','Save-Settings','Get-RamNotice','Get-Hardware','Get-GpuGeneration',
            'ConvertFrom-GpuProbe','Update-ProfileAdapter','Sync-FromGameNow','Sync-FromRestart','Initialize-ProfileHardware') -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
$first = $ast.Find({param($n) $n -is [Management.Automation.Language.IfStatementAst] -and
    $n.Extent.Text.StartsWith('if ($firstEver -and')}, $true)
$click = $ast.Find({param($n) $n -is [Management.Automation.Language.InvokeMemberExpressionAst] -and
    $n.Extent.Text.StartsWith('$autoBtn.Add_Click(')}, $true)
$start = [scriptblock]::Create($first.Extent.Text)
$detect = $click.Arguments[0].ScriptBlock.GetScriptBlock()
function Test-WindowsHdr { $false }
function Test-Rx6000Package { $false }
function Test-OldEngine { [bool]$script:rollback }
function Get-UltrawideSize {}
function Read-TitleInfo {}
function Set-Title { $false }
function Set-Val {}
function Show-Tier {}
function Show-Msg($text,$buttons) { if ($buttons -eq 'YesNo') { return 'Yes' }; $script:message = $text }
function Get-CpuLayout {}
function TL($key,$fallback) { $fallback }
$choices = @{D_lod_scale=@('Profile','1.5')}
$boxes = @{}
$firstEver = $true
$Root = Join-Path $env:TEMP ('jaxe-profile-' + [guid]::NewGuid().ToString('N'))
$Bin = $Root
$Ini = Join-Path $Root 'jaxe.ini'
$failures = @()
function Assert-Pick($ok,$label) {
    if (!$ok) { $script:failures += $label; "FAIL $label" } else { "PASS $label" }
}
[void][IO.Directory]::CreateDirectory($Root)
try {
    $hw = @{Gpu='AMD Radeon RX 9070 XT'; Gen='RDNA4'; VramGB=16; RamGB=32; Threads=24; IsAMD=$true}
    $script:screen = @{Width=2560;Height=1440}
    foreach ($line in 'SmoothOnce=6','FastSimulation=bad','FastSimulation=Off') {
        [IO.File]::WriteAllText($Ini, $line)
        $s = Load-Settings
        $envMap = (Get-Launch $hw $s -ForGame).Env
        if ($line -eq 'SmoothOnce=6') {
            if ($s.FastSimulation -ne 'Work batches' -or $envMap.JAXE_FAST_SIM -ne 'jobs') { throw 'Missing work batch default' }
            if ($envMap.JAXE_PIECES_DIRECT -ne 1) { throw 'Missing direct geometry default' }
        } elseif ($s.FastSimulation -ne 'Off' -or $envMap.JAXE_FAST_SIM -ne '0') {
            throw 'Off and invalid simulation modes must disable work batches'
        }
    }
    $s.FastSimulation = 'Combined'
    if ((Get-Launch $hw $s -ForGame).Env.JAXE_FAST_SIM -ne '1') { throw 'Combined simulation missing' }
    $s.Extra = 'JAXE_FAST_SIM=jobs'
    if ((Get-Launch $hw $s -ForGame).Env.JAXE_FAST_SIM -ne 'jobs') { throw 'Advanced override missing' }
    $script:rollback = $true
    if ((Get-Launch $hw $s -ForGame).Env.Contains('JAXE_FAST_SIM')) { throw 'Legacy engine received simulation hooks' }
    $script:rollback = $false
    $s._Bench = '1'
    $bench = Get-Launch $hw $s -ForGame
    [IO.Directory]::Delete($bench.Env.JAXE_DRIVE_DIR)
    if ($bench.Env.JAXE_FAST_SIM -ne '0') { throw 'Standard benchmark received simulation hooks' }
    $s.Remove('_Bench')
    if ((Get-Launch $hw $s -ForGame).Env.Contains('JAXE_SCRIPT_FIXES')) { throw 'Launcher masked the single-player engine default' }
    foreach ($value in '0','audit','1,-script_time','1') {
        $s.Extra = "JAXE_SCRIPT_FIXES=$value"
        if ((Get-Launch $hw $s -ForGame).Env.JAXE_SCRIPT_FIXES -ne $value) { throw "Script fix override lost: $value" }
    }
    $s.Multiplayer = 'On'
    if ((Get-Launch $hw $s -ForGame).Env.JAXE_SCRIPT_FIXES -ne '0') { throw 'Multiplayer received script fixes' }
    $s.Extra = ''
    if ((Get-Launch $hw $s -ForGame).Env.JAXE_SCRIPT_FIXES -ne '0') { throw 'Multiplayer inherited the single-player default' }
    'PASS Script fix defaults, overrides and multiplayer exclusion'
    $s.Extra = 'JAXE_FAST_SIM=jobs'
    if ((Get-Launch $hw $s -ForGame).Env.JAXE_FAST_SIM -ne '0') { throw 'Multiplayer received simulation hooks' }
    'PASS Fast simulation migration, overrides and exclusions'
    foreach ($case in @(@('5300M',3,'1280x720',1200),@('5500 XT',4,'1280x720',1200),@('5600M',6,'1664x936',1800),@('5700 XT',8,'1920x1080',2400))) {
        $model,$vram,$resolution,$budget = $case
        $gpu = "AMD Radeon RX $model"
        $hw = @{Gpu=$gpu;Gen=(Get-GpuGeneration $gpu);VramGB=$vram;RamGB=32;Threads=16;IsAMD=$true}
        $script:screen = @{Width=2560;Height=1440}
        [IO.File]::Delete($Ini)
        $s = Load-Settings
        . $start
        foreach ($rules in 'Classic','Updated') {
            if ($rules -eq 'Updated') { . $detect }
            $s = Load-Settings
            foreach ($mode in 'Play','Prepare','Benchmark') {
                if ($mode -eq 'Benchmark') { $s._Bench = '1' }
                $run = Get-Launch $hw $s -ForGame:($mode -ne 'Prepare')
                if ($mode -eq 'Benchmark') { [IO.Directory]::Delete($run.Env.JAXE_DRIVE_DIR); $s.Remove('_Bench') }
                Assert-Pick ($hw.Gen -eq 'RDNA1' -and (Get-SeriesProfile $hw $s) -eq 'RX 5000' -and
                    $run.Cmd[1] -eq 'series-s' -and $run.Game.resolution -eq $resolution -and
                    $run.Game.upscaler_mode -eq 'performance' -and ($run.Cmd -join ' ') -match "--stream-budget $budget( |$)" -and
                    $run.Env.JAXE_GPU_PROFILE_SHOWN -eq 'RX 5000' -and
                    $run.Env.JAXE_MOTION_DENOISE -eq 'spatial' -and $run.Env.JAXE_RDNA_REFLECTIONS -eq '1' -and
                    !$run.Env.Contains('JAXE_POLARIS_AUTO') -and $run.Summary -like 'RX 5000*') "$gpu $rules $mode RDNA1 Auto"
            }
        }
        $s.Profile = 'Other'
        $recovered = Get-Launch $hw $s
        Assert-Pick ($recovered.Cmd[1] -eq 'series-s' -and $recovered.Env.JAXE_GPU_PROFILE_SHOWN -eq 'RX 5000' -and
            $recovered.Env.JAXE_RDNA_REFLECTIONS -eq '1') "$gpu legacy Other follows Auto"
        $s.GenericProfile = 'On'
        $other = Get-Launch $hw $s
        $s.GenericProfile = 'Off'
        Assert-Pick ($other.Cmd[1] -eq 'series-x' -and $other.Env.JAXE_GPU_PROFILE_SHOWN -eq 'Other' -and
            !$other.Env.Contains('JAXE_RDNA_REFLECTIONS')) "$gpu advanced generic profile"
        $s.Profile = 'Auto'
        Assert-Pick ($s.SpeckleFilter -eq 'Profile') "$gpu default filtering follows profile"
        $s.SpeckleFilter = 'Off'
        Save-Settings $s
        $s = Load-Settings
        $manualOff = Get-Launch $hw $s -ForGame
        Assert-Pick ($s.SpeckleFilter -eq 'Off' -and !$manualOff.Env.Contains('JAXE_MOTION_DENOISE') -and
            $manualOff.Env.JAXE_RDNA_REFLECTIONS -eq '1') "$gpu persisted filter off"
        $s.SpeckleFilter = 'On'
        Assert-Pick ((Get-Launch $hw $s -ForGame).Env.JAXE_MOTION_DENOISE -eq '1') "$gpu manual filter on"
        $s.SpeckleFilter = 'Profile'
        $s.Extra = 'JAXE_RDNA_REFLECTIONS=0;JAXE_MOTION_DENOISE=0'
        $raw = Get-Launch $hw $s
        Assert-Pick ($raw.Env.JAXE_RDNA_REFLECTIONS -eq '0' -and $raw.Env.JAXE_MOTION_DENOISE -eq '0') "$gpu lighting overrides"
        $s.Extra = 'JAXE_RDNA1_AUTO=0'
        $off = Get-Launch $hw $s
        Assert-Pick ($off.Cmd[1] -eq 'series-x' -and $off.Env.JAXE_RDNA1_AUTO -eq '0' -and $off.Env.JAXE_GPU_PROFILE_SHOWN -eq 'Other' -and
            !$off.Env.Contains('JAXE_RDNA_REFLECTIONS') -and !$off.Env.Contains('JAXE_MOTION_DENOISE')) "$gpu opt out"
        $s.Extra = ''
        $s.Console = 'Series X'; $s.StreamBudget = '1500'; $s.Resolution = '1440p'; $s.UpscaleQuality = 'Balanced'
        $override = Get-Launch $hw $s
        Assert-Pick ($override.Cmd[1] -eq 'series-x' -and $override.Cmd -contains '1500' -and
            $override.Game.resolution -eq '2560x1440' -and $override.Game.upscaler_mode -eq 'balanced') "$gpu manual"
    }
    foreach ($model in '460','470','480','550','560','570','580 2048SP','590 GME') {
        $gpu = "AMD Radeon RX $model"
        $hw = @{Gpu=$gpu;Gen=(Get-GpuGeneration $gpu);VramGB=8;RamGB=32;Threads=16;IsAMD=$true}
        $script:screen = @{Width=2560;Height=1440}
        [IO.File]::Delete($Ini)
        $s = Load-Settings
        . $start
        foreach ($rules in 'Classic','Updated') {
            if ($rules -eq 'Updated') { . $detect }
            $s = Load-Settings
            Assert-Pick ($s.ProfileRules -eq $rules -and $s.Profile -eq 'Auto' -and $s.Console -eq 'Profile' -and
                $s.Resolution -eq 'Profile' -and $s.UpscaleQuality -eq 'Profile') "$gpu $rules retains automatic settings"
            foreach ($mode in 'Play','Prepare','Benchmark') {
                if ($mode -eq 'Benchmark') { $s._Bench = '1' }
                $launch = Get-Launch $hw $s -ForGame:($mode -ne 'Prepare')
                if ($mode -eq 'Benchmark') { [IO.Directory]::Delete($launch.Env.JAXE_DRIVE_DIR) }
                Assert-Pick ($launch.Cmd[1] -eq 'series-s' -and $launch.Game.resolution -eq '1920x1080' -and
                    $launch.Game.upscaler_mode -eq 'performance' -and $launch.Env.JAXE_UPSCALER -eq 'fsr' -and
                    $launch.Env.JAXE_POLARIS_AUTO -eq '1' -and $launch.Summary -like '*Series S, 1080p, FSR Performance*') "$gpu $rules $mode legacy defaults"
            }
            $s.Remove('_Bench')
        }
    }
    $script:screen = @{Width=1366;Height=768}
    Assert-Pick ((Get-Launch $hw $s).Game.resolution -eq '1280x720') 'Polaris respects smaller monitors'
    $script:screen = @{Width=2560;Height=1440}
    $s.ProfileRules = 'Classic'
    $s.Extra = 'JAXE_POLARIS_AUTO=0'
    $off = Get-Launch $hw $s
    Assert-Pick ($off.Cmd[1] -eq 'series-x' -and $off.Game.resolution -eq '2560x1440' -and
        $off.Game.upscaler_mode -eq 'default' -and $off.Env.JAXE_POLARIS_AUTO -eq '0') 'Polaris opt-out keeps ordinary defaults'
    $s.Extra = ''
    $script:classicHardware = $hw
    $script:updatedHardware = @{Gpu='RX 9070 XT'; Gen='RDNA4'; IsAMD=$true; VramGB=16; RamGB=32; Threads=16}
    $mixed = Get-Launch $hw $s
    Assert-Pick ($mixed.Cmd[1] -eq 'series-x' -and $mixed.Game.resolution -eq '2560x1440' -and
        $mixed.Game.upscaler_mode -eq 'default' -and !$mixed.Env.Contains('JAXE_POLARIS_AUTO')) 'Polaris cannot override the selected RDNA4 adapter'
    $reverse = $script:updatedHardware
    $script:updatedHardware = $hw
    $script:classicHardware = $reverse
    $mixed = Get-Launch $reverse $s
    Assert-Pick ($mixed.Cmd[1] -eq 'series-s' -and $mixed.Env.JAXE_POLARIS_AUTO -eq '1' -and
        $mixed.Game.upscaler_mode -eq 'performance') 'Selected Polaris overrides stale Radeon hardware'
    $script:classicHardware = $script:updatedHardware = $null
    $s.Console = 'Series X'
    $s.Resolution = 'Monitor'
    $s.UpscaleQuality = 'Balanced'
    Save-Settings $s
    $manual = Get-Launch $hw (Load-Settings) -ForGame
    Assert-Pick ($manual.Cmd[1] -eq 'series-x' -and $manual.Game.resolution -eq '2560x1440' -and
        $manual.Game.upscaler_mode -eq 'balanced') 'Polaris keeps explicit choices after reload'
    foreach ($case in @(
        @('RX 6600','RDNA2',8,16,3840,2160,'1920x1080','quality'),
        @('RX 6700','RDNA2',10,16,3840,2160,'1920x1080','quality'),
        @('RX 7600','RDNA3',8,16,1366,768,'1280x720','quality'),
        @('RX 7600','RDNA3',8,16,3440,1440,'1920x1080','default'),
        @('RX 7600','RDNA3',8,16,1920,1080,'1920x1080','quality'),
        @('RX 7600','RDNA3',8,16,3840,2160,'1920x1080','performance'),
        @('RX 7600','RDNA3',8,16,2560,1440,'1920x1080','quality'),
        @('RX 7700 XT','RDNA3',12,14,1920,1080,'1920x1080','quality'),
        @('RX 7700 XT','RDNA3',12,15,1920,1080,'1920x1080','quality'),
        @('RX 9060 XT','RDNA4',8,16,1920,1080,'1920x1080','quality'),
        @('RX 9070 XT','RDNA4',16,32,3840,2160,'2560x1440','default'),
        @('RX 6600','RDNA2',8,16,1280,720,'1280x720','quality'),
        @('RX 6500 XT','RDNA2',4,16,1600,900,'1280x720','quality'),
        @('RX 6000','RDNA2',6,16,1664,936,'1664x936','quality')
    )) {
        $gpu,$gen,$gb,$ram,$w,$h,$expected,$quality = $case
        $hw = @{Gpu=$gpu;Gen=$gen;VramGB=$gb;RamGB=$ram;Threads=12;IsAMD=$true}
        $script:screen = @{Width=$w;Height=$h}
        [IO.File]::Delete($Ini)
        $s = Load-Settings
        . $start
        if (![IO.File]::Exists($Ini)) { throw "First start failed for $gpu" }
        $s = Load-Settings
        Assert-Pick ($s.ProfileRules -eq 'Classic') "$gpu fresh setup keeps Classic"
        Assert-Pick (((Get-Launch $hw $s -ForGame).Env.JAXE_RX6000_QUAD_EDGES -eq 1) -eq ($gen -eq 'RDNA2')) "$gpu fresh edge policy"
        $s.ProfileRules = 'Updated'
        $original = Get-Launch $hw $s
        $s.D_lod_scale = '1.5'
        $s.CrashFix = 'Off'
        $s.Taa = 'Native TAA (no upscaler)'
        $script:message = ''
        . $detect
        $s = Load-Settings
        $again = Get-Launch $hw $s
        $id = "$gpu $gb GB / $ram GB RAM / $h"
        Assert-Pick ($s.CrashFix -eq 'Auto' -and ($again.Env.JAXE_RX6000_QUAD_EDGES -eq 1) -eq ($gen -eq 'RDNA2')) "$id Detect edge policy"
        Assert-Pick ($original.Game.resolution -eq $expected -and $again.Game.resolution -eq $expected -and
            $original.Game.upscaler_mode -eq $quality -and $again.Game.upscaler_mode -eq $quality) "$id output and FSR $expected $quality"
        Assert-Pick ($message -and $again.Env.JAXE_UPSCALER -eq 'fsr' -and $again.Game.frame_gen -eq 'off' -and
            $again.Game.lod_scale -eq $original.Game.lod_scale) "$id clean detection"
        $s.Resolution = 'Profile'; $s.UpscaleQuality = 'Profile'
        $reset = Get-Launch $hw $s
        Assert-Pick ($reset.Game.resolution -eq $expected -and $reset.Game.upscaler_mode -eq $quality) "$id profile reset"
    }
    # Keep launch inference, persistence and explicit choices in the same fixture.
    $small = @{Gpu='AMD Radeon RX 6600'; Gen='RDNA2'; IsAMD=$true; VramGB=8; RamGB=16; Threads=8; CpuLayout=@{Fast=4;Threads=8;Cores=4;FastThreads=8;Classes=1}}
    $roomy = @{Gpu='AMD Radeon RX 9070 XT'; Gen='RDNA4'; IsAMD=$true; VramGB=16; RamGB=32; Threads=24; CpuLayout=@{Fast=12;Threads=24;Cores=12;FastThreads=24;Classes=1}}
    $trial = @{} + $Defaults
    $trial.Extra = 'JAXE_DSTORAGE_WORKERS=2'
    $trial.D_texture_detail = '1 level down'
    Save-Settings $trial
    $trial = Load-Settings
    $stock = Get-Launch $roomy $trial -ForGame
    Assert-Pick (!$stock.Env.Contains('JAXE_SUPPORT_PACK')) 'roomy launch needs no extra support'
    Assert-Pick ($trial.SupportPack -eq 'Auto' -and (Get-Launch $small $trial -ForGame).Env.JAXE_SUPPORT_PACK -eq 'storage,textures,ram,apu,dsp') 'defaults apply support without setup'
    $trial.SupportPack='Off'
    foreach ($key in 'PackStorage','PackTextures','PackRam','PackApu','PackDsp') { $trial[$key]='On' }
    Assert-Pick (!(Get-Launch $small $trial).Env.Contains('JAXE_SUPPORT_PACK')) 'master off'
    # -NoGui builds a launch before the translation helpers are available.
    Remove-Item Function:\TL
    $trial.SupportPack='On'
    Save-Settings $trial
    $trial = Load-Settings
    Assert-Pick ($trial.SupportPack -eq 'Custom') 'old On retains manual selection'
    foreach ($play in $true,$false) {
        $run = Get-Launch $small $trial -ForGame:$play
        Assert-Pick ($run.Env.JAXE_SUPPORT_PACK -eq 'storage,textures,ram,apu,dsp') 'eligible trials round trip'
        Assert-Pick ($run.Summary -like '*Hardware support (storage, textures, ram, apu, dsp)*') 'headless trial summary'
        Assert-Pick ($run.Env.JAXE_DSTORAGE_WORKERS -eq '2' -and !$run.Env.Contains('JAXE_DSTORAGE_AUTO_WORKERS') -and
            $run.Game.texture_detail -eq '1 level down') 'manual storage count and image preserved'
    }
    function TL($key,$fallback) { $fallback }
    $scene = @{} + $trial
    $scene.Upscaler='Game'
    $scene.FrameGen='XeSS 3x (OptiScaler)'
    $scene.D_lod_scale='0.75'
    $scene.DrawDistance='50%'
    $scene.CrowdDensity='25%'
    $scene.TrafficDensity='25%'
    $launch = Get-Launch $small $scene -ForGame
    Assert-Pick ($launch.Game.lod_scale -eq '0.25' -and $launch.Env.JAXE_UPSCALER -eq 'fsr' -and
        $launch.Game.frame_generation -eq 'off' -and $launch.Env.JAXE_XESS_FG -eq '3' -and
        !$launch.Env.Contains('JAXE_FRAME_GENERATION')) 'scale floor and single frame generator request'
    $scene.DrawDistance='75%'
    $higher = Get-Launch $small $scene -ForGame
    Assert-Pick ($higher.Game.lod_scale -eq '0.5' -and $higher.Game.texture_detail -eq $launch.Game.texture_detail -and
        $higher.Env.JAXE_CROWD_DENSITY -eq 25 -and $higher.Env.JAXE_TRAFFIC_DENSITY -eq 25) 'isolate object detail from textures and population'
    foreach ($percent in 20,15,10) {
        $scene.Extra="JAXE_CROWD_DENSITY=$percent;JAXE_TRAFFIC_DENSITY=$percent"
        $fewer = Get-Launch $small $scene -ForGame
        Assert-Pick ($fewer.Env.JAXE_CROWD_DENSITY -eq $percent -and $fewer.Env.JAXE_TRAFFIC_DENSITY -eq $percent -and
            $fewer.Game.lod_scale -eq '0.5') "explicit density $percent preserves object detail"
    }
    # A saved suite choice can remain visible after native generation is turned off.
    # Check the resolved plan as well as the two controls.
    $scene.FrameGen='Off'
    $scene.AmdNrFgMode='XeFG 3x'
    $scene.Upscaler='XeSS'
    $scene.FsrVersion='4.1 (FSR 4)'
    $scene.FrameRate='30'
    $scene.AmdNrEnabled='Off'
    $off = Get-Launch $small $scene -ForGame
    Assert-Pick ($off.Env.JAXE_UPSCALER -eq 'xess' -and !$off.Env.Contains('JAXE_FRAME_GENERATION') -and
        !$off.Env.Contains('JAXE_XESS_FG') -and $off.Game.frame_generation -eq 'off') 'dormant AMD-NR choice with suite off'
    $scene.AmdNrEnabled='On'
    $on = Get-Launch $small $scene -ForGame
    Assert-Pick ($on.Env.JAXE_UPSCALER -eq 'xess' -and !$on.Env.Contains('JAXE_FRAME_GENERATION') -and
        $on.Env.JAXE_XESS_FG -eq '3' -and $on.Game.frame_generation -eq 'off') 'single XeFG request with suite on'
    $control = Get-Launch $roomy $trial -ForGame
    foreach ($part in 'Env','Game','Cmd','Summary') {
        Assert-Pick (($stock.$part | ConvertTo-Json -Compress) -ceq ($control.$part | ConvertTo-Json -Compress)) "roomy system unchanged $part"
    }
    $trial.Extra='JAXE_DSTORAGE_WORKERS=3;JAXE_TEX_BLOCK_MB=32;APU_WORKERS=0;DSP_THREAD=0;JAXE_MIP_READ_POOL=0'
    Assert-Pick (!(Get-Launch $small $trial).Env.Contains('JAXE_SUPPORT_PACK')) 'manual overrides win'
    $trial.Extra='JAXE_DSTORAGE_WORKERS=2;JAXE_DSTORAGE_PRIORITY=normal;JAXE_DSP_WORKERS=3;JAXE_APU_WORKERS=0'
    $trial.MemoryManagement='Off'
    Assert-Pick ((Get-Launch $small $trial).Env.JAXE_SUPPORT_PACK -eq 'ram') 'independent RAM test'
    $trial.MemoryManagement='Auto'
    $trial.Extra=''
    $small.RamGB=32
    $small.Threads=24
    $small.CpuLayout=$roomy.CpuLayout
    Assert-Pick ((Get-Launch $small $trial).Env.JAXE_SUPPORT_PACK -eq 'textures') 'new CPU and small GPU'
    $small.ClassicVramGB=4
    Assert-Pick (!(Get-Launch $small $trial).Env.Contains('JAXE_SUPPORT_PACK')) 'uncertain adapter'
    $small.ClassicVramGB=$null
    $script:rollback=$true
    Assert-Pick (!(Get-Launch $small $trial).Env.Contains('JAXE_SUPPORT_PACK')) 'old engine'
    $script:rollback=$false
    Reset-AutoSettings $trial
    Assert-Pick ($trial.SupportPack -eq 'Auto' -and $trial.PackRam -eq 'Off' -and $trial.PackTextures -eq 'Off') 'reset to hardware detection'
    $trial.SupportPack='Off'
    $trial.Extra = 'JAXE_DSTORAGE_WORKERS=2;JAXE_SUPPORT_PACK=ram'
    Assert-Pick (!(Get-Launch $small $trial).Env.Contains('JAXE_SUPPORT_PACK')) 'Advanced cannot import a trial'
    [IO.File]::WriteAllLines($Ini, [string[]]@('Resolution=936p','ProfileRules=Classic'))
    $detected = Load-Settings
    Assert-Pick ($detected.SupportPack -eq 'Auto' -and $detected.Resolution -eq '936p') 'upgrade without pack settings selects Auto'
    $four = @{} + $roomy
    $four.Threads = 8
    $four.CpuLayout = @{Fast=4;Threads=8;Cores=4;FastThreads=8;Classes=1}
    $six = @{} + $roomy
    $six.Threads = 12
    $six.CpuLayout = @{Fast=6;Threads=12;Cores=6;FastThreads=12;Classes=1}
    $gpuOnly = @{} + $roomy
    $gpuOnly.VramGB = 6
    $ramOnly = @{} + $roomy
    $ramOnly.RamGB = 8
    $reported = @{} + $four
    $reported.Gpu='AMD Radeon RX 6600'; $reported.Gen='RDNA2'; $reported.VramGB=8
    Assert-Pick ((Get-Launch $four $detected -ForGame).Env.JAXE_SUPPORT_PACK -eq 'apu,dsp') 'small CPU with automatic storage already protected'
    Assert-Pick ((Get-Launch $gpuOnly $detected -ForGame).Env.JAXE_SUPPORT_PACK -eq 'textures') 'six GB GPU leaves modern CPU alone'
    Assert-Pick ((Get-Launch $ramOnly $detected -ForGame).Env.JAXE_SUPPORT_PACK -eq 'ram') 'eight GB RAM leaves GPU and CPU alone'
    $detected.Extra='JAXE_DSTORAGE_WORKERS=3'
    Assert-Pick ((Get-Launch $six $detected -ForGame).Env.JAXE_SUPPORT_PACK -eq 'storage') 'six fast cores preserve matching manual count'
    $detected.Extra='JAXE_CORES=free;JAXE_DSTORAGE_WORKERS=2;JAXE_APU_WORKERS=1;JAXE_DSP_THREAD=1;JAXE_FEED_DIRECT=0;JAXE_OBJECT_DIRECT=0;JAXE_STREAM_AUTO=1'
    $reference = Get-Launch $reported $detected -ForGame
    Assert-Pick ($reference.Env.JAXE_SUPPORT_PACK -eq 'storage,textures' -and $reference.Env.JAXE_APU_WORKERS -eq '1' -and
        $reference.Env.JAXE_DSP_THREAD -eq '1' -and $reference.Env.JAXE_OBJECT_DIRECT -eq '0' -and
        $reference.Env.JAXE_FEED_DIRECT -eq '0') 'four core 32 GB RAM 8 GB GPU and explicit overrides'
    $detected.Extra='JAXE_DSTORAGE_WORKERS=2;JAXE_APU_WORKERS=0;DSP_THREAD=0;JAXE_STREAM_GUARD=0;JAXE_STREAM_COOPERATE=0;JAXE_TEX_BLOCK_MB=32'
    Assert-Pick (!(Get-Launch $reported $detected -ForGame).Env.Contains('JAXE_SUPPORT_PACK')) 'Auto respects all local opt outs'
    $detected.Extra=''
    $detected.SupportPack='Custom'; $detected.PackDsp='On'
    Assert-Pick ((Get-Launch $reported $detected -ForGame).Env.JAXE_SUPPORT_PACK -eq 'dsp') 'custom subset excludes automatic choices'
    $detected.SupportPack='Off'
    Save-Settings $detected
    $detected=Load-Settings
    Assert-Pick ($detected.SupportPack -eq 'Off' -and !(Get-Launch $reported $detected -ForGame).Env.Contains('JAXE_SUPPORT_PACK')) 'Off survives restart'
    $card = @{Gpu='AMD Radeon RX 5600 XT'; Gen='RDNA1'; IsAMD=$true; VramGB=6; RamGB=16; Threads=8}
    $pick = @{} + $Defaults
    $pick.LegacyGpu = 'Experimental'
    $adaptive = Get-Launch $card $pick -ForGame
    Assert-Pick ('--stream-budget' -notin $adaptive.Cmd -and $adaptive.Env.JAXE_MEMORY_AUTO -eq 1 -and
        $adaptive.Env.JAXE_LEGACY_GPU -eq 'experimental') 'RX 5000 trial leaves the adaptive streaming controller active'
    $pick.MemoryManagement = 'Off'
    Assert-Pick ('1800' -in (Get-Launch $card $pick -ForGame).Cmd) 'memory opt-out restores fixed RX 5000 streaming'
    $pick.MemoryManagement = 'Auto'
    $pick.Extra = 'JAXE_STREAM_AUTO=0'
    Assert-Pick ('1800' -in (Get-Launch $card $pick -ForGame).Cmd) 'advanced streaming opt-out survives experimental selection'
    $pick.Extra = 'JAXE_LEGACY_GPU=off'
    Assert-Pick ('1800' -in (Get-Launch $card $pick -ForGame).Cmd) 'advanced GPU opt-out survives experimental selection'
    $trial = @{} + $Defaults
    $trial.LegacyGpu = 'Experimental'
    $rtx = @{Gpu='NVIDIA GeForce RTX 3050 Laptop GPU'; Gen='Other'; IsAMD=$false; VramGB=4; RamGB=16; Threads=8}
    # Presence check only. Never load the dummy model.
    [void][IO.Directory]::CreateDirectory("$Root\stub\dlss")
    $Bin = "$Root\stub"
    [IO.File]::WriteAllBytes("$Bin\dlss\nvngx_dlss.dll", [byte[]]@())
    $dlss = Get-Launch $rtx $trial -ForGame
    Assert-Pick ($dlss.AutoDlss -and !$dlss.Env.Contains('JAXE_UPSCALER') -and $dlss.Summary -like '*DLSS*') 'RTX uses automatic DLSS with engine fallback'
    $trial.Upscaler='FSR'; $trial.D_screen_lighting='medium'
    $manual = Get-Launch $rtx $trial -ForGame
    Assert-Pick ($manual.Env.JAXE_UPSCALER -eq 'fsr' -and !$manual.AutoDlss -and $manual.Env.JAXE_AMBIENT -eq '0') 'manual FSR and screen lighting win'
    $Bin = $Root
    $trial = @{} + $Defaults
    $trial.LegacyGpu='Experimental'; $trial.MemoryManagement='Off'
    Assert-Pick ('--stream-budget' -notin (Get-Launch $rtx $trial -ForGame).Cmd) 'memory management Off skips tiny pool'
    $trial.MemoryManagement='Auto'; $trial.Extra='JAXE_STREAM_FLOOR_MB=1600'
    Assert-Pick ('--stream-budget' -notin (Get-Launch $rtx $trial -ForGame).Cmd) 'manual floor skips tiny pool'
    $trial.Extra=''
    foreach ($capacity in 0,3,6,8) {
        $rtx.VramGB=$capacity
        $safe = Get-Launch $rtx $trial -ForGame
        Assert-Pick (!$safe.Env.Contains('JAXE_NVIDIA_4GB') -and !$safe.Env.Contains('JAXE_AMBIENT')) "Experimental excludes $capacity GB"
    }
    foreach ($model in 'GTX 1050 Ti','GTX 1630','GTX 1650 SUPER','RTX 3050 Laptop GPU','RTX 3050 Ti Laptop GPU') {
        $card = @{Gpu="NVIDIA GeForce $model"; Gen='Other'; IsAMD=$false; VramGB=4; RamGB=16; Threads=8}
        foreach ($rules in 'Classic','Updated') {
            $pick = @{} + $Defaults
            $pick.ProfileRules = $rules
            foreach ($play in $true,$false) {
                $l = Get-Launch $card $pick -ForGame:$play
                Assert-Pick ($l.Nvidia4GB -and $l.Cmd[1] -eq 'series-s' -and $l.Game.resolution -eq '1280x720' -and
                    $l.Game.volumetrics_quality -eq 'low' -and $l.Game.directional_shadow_quality -eq 'low' -and
                    $l.Env.JAXE_UPSCALER -eq 'fsr' -and $l.Game.texture_detail -eq '2 levels down' -and $l.Game.upscaler_mode -eq 'performance' -and
                    $l.Env.JAXE_COMPACT_HEAPS -eq '1') "NVIDIA 4 GB $model $rules Play=$play"
            }
            Assert-Pick (!$l.Env.Contains('JAXE_NVIDIA_4GB') -and !$l.Env.Contains('JAXE_AMBIENT')) "NVIDIA $model Auto stays on the standard renderer"
            $pick.LegacyGpu = 'Experimental'
            foreach ($play in $true,$false) {
                $l = Get-Launch $card $pick -ForGame:$play
                Assert-Pick ($l.Env.JAXE_NVIDIA_4GB -eq '1' -and $l.Env.JAXE_RT -eq 'off' -and
                    $l.Env.JAXE_AMBIENT -eq '1' -and $l.Env.JAXE_REFLEX_SLEEP -eq '0' -and
                    $l.Game.local_shadow_quality -eq 'low' -and $l.Game.lod_scale -eq '0.5' -and
                    $l.Game.grass_lod -eq '0.25' -and $l.Game.small_cull_threshold -eq '4' -and
                    $l.Game.frame_rate -eq '30' -and '2000' -in $l.Cmd -and $l.Env.JAXE_STREAM_KEEP_TOTAL -eq '1' -and
                    $l.Env.JAXE_UPSCALER -eq 'fsr') "NVIDIA 4 GB $model $rules Experimental Play=$play"
            }
            $pick.D_lod_scale='1.5'; $pick.StreamBudget='2100'; $pick.FrameRate='20'
            $pick.Extra='JAXE_RT=on;JAXE_AMBIENT=0;JAXE_REFLEX_SLEEP=1'
            $l = Get-Launch $card $pick -ForGame
            Assert-Pick ($l.Game.lod_scale -eq '1.5' -and $l.Game.frame_rate -eq '20' -and '2100' -in $l.Cmd -and
                $l.Env.JAXE_RT -eq 'on' -and $l.Env.JAXE_AMBIENT -eq '0' -and $l.Env.JAXE_REFLEX_SLEEP -eq '1') "NVIDIA $model manual controls"
            $pick = @{} + $Defaults
            $pick.ProfileRules = $rules
            $pick.Console='Series X'; $pick.Resolution='1080p'; $pick.D_texture_detail='full'
            $pick.Extra='JAXE_COMPACT_HEAPS=0'
            $l = Get-Launch $card $pick -ForGame
            Assert-Pick ($l.Game.texture_detail -eq 'full' -and $l.Game.resolution -eq '1920x1080' -and
                $l.Cmd[1] -eq 'series-x' -and $l.Env.JAXE_COMPACT_HEAPS -eq '0') "NVIDIA 4 GB $model overrides"
        }
        foreach ($mode in 'Off','Generic','Uncertain',0,3,6,8) {
            $pick = @{} + $Defaults
            $card.ClassicVramGB = if ($mode -eq 'Uncertain') { 4 } else { $null }
            $card.VramGB = if ($mode -is [int]) { $mode } else { 4 }
            if ($mode -eq 'Off') { $pick.LegacyGpu='Off' }
            if ($mode -eq 'Generic') { $pick.GenericProfile='On' }
            $l = Get-Launch $card $pick -ForGame
            Assert-Pick (!$l.Nvidia4GB -and !$l.Env.Contains('JAXE_COMPACT_HEAPS')) "NVIDIA $model excluded $mode"
        }
    }
    # Resolve the selected profile through both launch consumers, including
    # saved overrides. These are synthetic inputs, never a renderer probe.
    $script:screen = @{Width=2560;Height=1440}
    foreach ($case in @(
        @('NVIDIA GeForce GTX 1050 Ti',4,'1280x720'), @('NVIDIA GeForce GTX 1060',6,'1664x936'),
        @('NVIDIA GeForce GTX 1080 Ti',11,'1920x1080'), @('AMD Radeon RX Vega 56',8,'1920x1080')
    )) {
        $model,$mb,$size = $case
        $card = @{Gpu=$model; Gen=(Get-GpuGeneration $model); IsAMD=$model.StartsWith('AMD'); VramGB=$mb; RamGB=16; Threads=8}
        foreach ($rules in 'Classic','Updated') {
            $pick = @{} + $Defaults
            $pick.ProfileRules = $rules
            foreach ($play in $true,$false) {
                $l = Get-Launch $card $pick -ForGame:$play
                Assert-Pick ($l.Cmd[1] -eq 'series-s' -and $l.Game.resolution -eq $size -and
                    $l.Game.upscaler_mode -eq 'performance' -and !$l.Env.Contains('JAXE_POLARIS_AUTO') -and
                    !$l.Env.Contains('JAXE_RDNA1_AUTO')) "legacy $model $rules Play=$play automatic launch"
            }
            $pick.Console='Series X'; $pick.Resolution='936p'; $pick.FrameRate='45'
            $pick.StreamBudget='2100'; $pick.UpscaleQuality='Quality'
            $pick.LegacyGpu='Experimental'
            $l = Get-Launch $card $pick -ForGame
            Assert-Pick ($l.Cmd[1] -eq 'series-x' -and $l.Game.resolution -eq '1664x936' -and
                $l.Game.frame_rate -eq '45' -and '2100' -in $l.Cmd -and $l.Game.upscaler_mode -eq 'quality' -and
                $l.Env.JAXE_LEGACY_GPU -eq 'experimental') "legacy $model $rules individual choices win"
        }
        foreach ($off in 'Off','Generic','Override','Rollback') {
            $pick = @{} + $Defaults
            if ($off -eq 'Off') { $pick.LegacyGpu='Off' }
            if ($off -eq 'Generic') { $pick.GenericProfile='On' }
            if ($off -eq 'Override') { $pick.Extra='JAXE_LEGACY_GPU=0' }
            $script:rollback = $off -eq 'Rollback'
            $l = Get-Launch $card $pick -ForGame
            $script:rollback = $false
            Assert-Pick ($l.Cmd[1] -eq 'series-x' -and ($off -in 'Rollback','Generic' -or
                $l.Env.JAXE_LEGACY_GPU -in '0','off')) "legacy $model $off profile fallback"
        }
    }
    foreach ($model in 'NVIDIA GeForce GTX 1660 SUPER','NVIDIA GeForce RTX 2060','AMD Radeon RX 9070 XT','Unknown GPU') {
        $pick = @{} + $Defaults
        $card = @{Gpu=$model; Gen=(Get-GpuGeneration $model); IsAMD=$model.StartsWith('AMD'); VramGB=8; RamGB=16; Threads=8}
        $l = Get-Launch $card $pick -ForGame
        Assert-Pick ($l.Cmd[1] -eq 'series-x' -and !$l.Env.Contains('JAXE_LEGACY_GPU')) "legacy $model native Auto control"
    }
    foreach ($case in @(
        @('RX 9070 XT','Auto','RX 9000'), @('RX 7600','Auto','RX 7000'), @('RX 6600','Auto','RX 6000'),
        @('RX 580','Auto','Legacy'), @('RX 480','Auto','Legacy'), @('RX 5800','Auto','Other'), @('RX 60000','Auto','Other'), @('RX 90000','Auto','Other'),
        @('NVIDIA GeForce GTX 980 Ti','Auto','GTX 9xx'), @('GeForce GTX 1050 Ti','Other','GTX 10xx'),
        @('NVIDIA GeForce GTX 1660 SUPER','Other','GTX 16xx'), @('GeForce RTX 2060','Other','RTX 20xx'),
        @('GeForce RTX 3050 Laptop GPU','Auto','RTX 30xx'), @('NVIDIA GeForce RTX 4080','Auto','RTX 40xx'),
        @('NVIDIA GeForce RTX 5090','Other','RTX 50xx'), @('NVIDIA RTX A4000','Other','NVIDIA'),
        @('Intel(R) Arc(TM) A770 Graphics','Other','Intel Arc'), @('AMD Radeon RX Vega 56','Other','Vega'),
        @('Unknown adapter','Other','Other'), @('RX 9070 XT','Other','RX 9000'), @('RX 7600','RX 6000','RX 7000'),
        @('NVIDIA GeForce GTX 1660','RX 7000','GTX 16xx'), @('Unknown adapter','RX 7000','RX 7000')
    )) {
        $name,$profile,$expected = $case
        $card = @{Gpu=$name; Gen=(Get-GpuGeneration $name); IsAMD=($name -like 'RX *'); VramGB=8; RamGB=16; Threads=8}
        $pick = @{} + $Defaults
        $pick.Profile = $profile
        $pick.Console = 'Series S'
        $pick.Extra = 'JAXE_GPU_PROFILE_SHOWN=stale'
        $launch = Get-Launch $card $pick -ForGame
        Assert-Pick ($launch.Env.JAXE_GPU_PROFILE_SHOWN -ceq $expected -and 'series-s' -in $launch.Cmd) "$name $profile HUD profile $expected"
    }
    $hw = @{Gpu='RX 9070 XT'; Gen='RDNA4'; IsAMD=$true; VramGB=16; RamGB=32; Threads=16}
    $script:screen = @{Width=3840;Height=2160}
    . $detect
    $s = Load-Settings
    $hw = @{Gpu='RX 7600'; Gen='RDNA3'; IsAMD=$true; VramGB=8; RamGB=16; Threads=8}
    $changed = Get-Launch $hw $s
    Assert-Pick ($changed.Game.resolution -eq '1920x1080' -and $changed.Game.frame_rate -eq '40' -and
        (Get-SeriesProfile $hw $s) -eq 'RX 7000') 'automatic settings follow a changed GPU on restart'
    $s.Console = 'PS5 Pro'
    $pro = Get-Launch $hw $s
    Assert-Pick ($pro.Cmd[1] -eq 'ps5-pro' -and $pro.Summary -like '*PS5 Pro*' -and
        $pro.Game.global_illumination_quality -eq 'default' -and $pro.Game.directional_shadow_quality -eq 'default' -and
        $pro.Game.local_shadow_quality -eq 'default' -and $pro.Game.resolution -eq $changed.Game.resolution -and
        $pro.Game.frame_rate -eq $changed.Game.frame_rate -and $pro.Game.upscaler_mode -eq $changed.Game.upscaler_mode -and
        $pro.Game.frame_gen -eq $changed.Game.frame_gen) 'Pro inherits title shadows and GI without changing display settings'
    $script:rollback = $true
    $legacy = Get-Launch $hw $s
    Assert-Pick ($legacy.Cmd[1] -eq 'series-x' -and $legacy.Summary -like '*Series X*' -and
        $legacy.Game.global_illumination_quality -eq $changed.Game.global_illumination_quality -and
        $s.Console -eq 'PS5 Pro') 'older engine falls back to Series X without losing the choice'
    $script:rollback = $false
    $s.Console = 'Profile'
    $s.Resolution = 'Monitor'
    Assert-Pick ((Get-Launch $hw $s).Game.resolution -eq '2560x1440') 'manual Monitor still caps 4K below 10 GB'
    $s.Console = 'Series S'; $s.Resolution = '4K'; $s.UpscaleQuality = 'Balanced'; $s.FrameRate = '45'
    Save-Settings $s
    $s = Load-Settings
    $manual = Get-Launch $hw $s
    Assert-Pick ($manual.Game.resolution -eq '3840x2160' -and $manual.Game.upscaler_mode -eq 'balanced' -and
        $manual.Game.frame_rate -eq '45' -and 'series-s' -in $manual.Cmd) 'explicit choices survive restart'
    $hw.Gpu='AMD Radeon RX 6800M'; $hw.VramGB=12; $hw.RamGB=32; $hw.Threads=8
    Assert-Pick ((Get-Profile $hw $s) -eq 'Low end' -and (Get-ProfileDisplay $hw).Cap -eq '40') 'mobile GPU and low thread count'
    $s.FrameRate = 'Profile'
    Assert-Pick ((Get-Launch $hw $s).Game.frame_rate -eq '40') 'profile reset respects the low-thread cap'
    $hw.Gpu='NVIDIA GeForce RTX 4080 Laptop GPU'
    Assert-Pick ((Get-Profile $hw $s) -eq 'Low end') 'mobile model with dedicated memory'
    $hw.Gpu='AMD Radeon RX 6700 XT'; $hw.Gen='RDNA2'
    $hw.VideoControllers=@([pscustomobject]@{Name='AMD Radeon RX 7600';PNPDeviceID='PCI\VEN_1002&DEV_7480&SUBSYS_1';DriverVersion='test'})
    $dx = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:7480`t8176`tyes`tAMD Radeon RX 7600")
    [void](Update-ProfileAdapter $hw $dx)
    Assert-Pick ($hw.Gen -eq 'RDNA3' -and $hw.VramGB -eq 8 -and $hw.DriverVersion -eq 'test') 'trust the engine adapter and dedicated capacity'
    Assert-Pick (!(Update-ProfileAdapter $hw $dx)) 'same adapter is stable'
    foreach ($kind in 'remote','software','unknown') {
        $other = ConvertFrom-GpuProbe ("JAXE_DXGI`t$kind`t1234:5678`t1024`tno`tOther")
        Assert-Pick (!(Update-ProfileAdapter $hw $other) -and $hw.Gen -eq 'RDNA3') "$kind probe cannot replace hardware"
    }
    $missing = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:7480`t0`tyes`tAMD Radeon RX 7600")
    Assert-Pick (!(Update-ProfileAdapter $hw $missing) -and $hw.VramGB -eq 8) 'missing capacity does not erase a valid reading'
    $shared = ConvertFrom-GpuProbe ("JAXE_DXGI`tuma`t1002:0001`t16384`tno`tAMD Radeon 890M")
    Assert-Pick ((Update-ProfileAdapter $hw $shared) -and !$hw.VramGB -and (Get-Profile $hw) -eq 'Low end') 'UMA never counts shared RAM as VRAM'
    # Simulate the legacy 32-bit WMI ceiling without a 64-bit registry value.
    function Get-CimInstance($className) {
        if ($className -eq 'Win32_VideoController') { @{Name='AMD Radeon RX 9070 XT';AdapterRAM=$legacy} }
        if ($className -eq 'Win32_ComputerSystem') { @{TotalPhysicalMemory=32GB} }
    }
    function Get-ChildItem {}
    $legacy = [uint32]::MaxValue
    $unknown = Get-Hardware
    Assert-Pick (!$unknown.VramGB -and (Get-Profile $unknown) -eq 'Low end') 'saturated WMI reading stays unknown'
    $legacy = 2GB
    Assert-Pick ((Get-Hardware).VramGB -eq 2) 'unsaturated WMI reading retained'
    foreach ($noWindow in $false,$true) {
        $NoGui = $noWindow
        [IO.File]::WriteAllLines($Ini,[string[]]@('SmoothOnce=6','Profile=Other','Resolution=936p','FrameRate=45','Console=Series S'))
        $saved = Load-Settings
        Save-Settings $saved
        $saved = Load-Settings
        $nv = @{Gpu='NVIDIA GeForce GTX 1660'; Gen='Other'; IsAMD=$false; VramGB=6; RamGB=16; Threads=8}
        foreach ($game in $false,$true) {
            $run = Get-Launch $nv $saved -ForGame:$game
            Assert-Pick ($saved.Profile -eq 'Auto' -and $run.GpuProfile -eq 'GTX 16xx' -and
                $run.Env.JAXE_NVIDIA_MESH_GUARD -eq '1' -and $run.Game.resolution -eq '1664x936' -and
                $run.Game.frame_rate -eq '45' -and $run.Cmd[1] -eq 'series-s') "Other migration, NoGui=$noWindow ForGame=$game"
        }
    }
    # Upgrades must preserve effective settings, including the old meaning of Profile.
    $script:screen = @{Width=3840;Height=2160}
    $hw = @{Gpu='RX 7600'; Gen='RDNA3'; IsAMD=$true; VramGB=8; RamGB=16; Threads=8}
    $old = @('SmoothOnce=6','Profile=RX 7000','Resolution=Profile','FrameRate=Profile','UpscaleQuality=Profile')
    foreach ($noWindow in $false,$true) {
        $NoGui = $noWindow
        [IO.File]::WriteAllLines($Ini,[string[]]$old)
        $s = Load-Settings
        Save-Settings $s
        $s = Load-Settings
        $launch = Get-Launch $hw $s
        Assert-Pick ($s.ShaderOptimizer -ceq 'Auto' -and $launch.Env.JAXE_PROBE_OPT -ceq 'auto') "legacy optimizer defaults to Auto with NoGui=$noWindow"
        Assert-Pick ($s.ProfileRules -eq 'Classic' -and $launch.Game.resolution -eq '2560x1440' -and
            $launch.Game.upscaler_mode -eq 'default' -and $launch.Game.frame_rate -eq '60') "legacy Profile survives upgrade and restart with NoGui=$noWindow"
    }
    $NoGui = $false
    $hw.Gpu='NVIDIA GeForce RTX 4080 Laptop GPU'; $hw.VramGB=12
    Assert-Pick ((Get-Profile $hw $s) -eq 'High end') 'existing mobile setup retains original detail'
    $legacy = [uint32]::MaxValue
    $hw = Get-Hardware
    Initialize-ProfileHardware
    Assert-Pick ($hw.VramGB -eq 4) 'existing streaming policy keeps the prior Windows fallback'
    [IO.File]::WriteAllLines($Ini,[string[]]@('Resolution=936p','UpscaleQuality=Balanced','FrameGen=XeSS 2x',
        'AntiLag=Off','Console=Series S','Hdr=Off','Compile=Complete','FsrVersion=3.1 (FSR 3)'))
    $s = Load-Settings
    Assert-Pick ($s.Resolution -eq '936p' -and $s.UpscaleQuality -eq 'Balanced' -and $s.FrameGen -eq 'XeSS 2x' -and
        $s.AntiLag -eq 'Off' -and $s.Console -eq 'Series S' -and $s.Hdr -eq 'Off' -and $s.Compile -eq 'Complete' -and
        $s.FsrVersion -eq '3.1 (FSR 3)') 'missing step marker never wipes manual choices'
    $TitleId = 'game'
    $DataRoot = $Root
    [void][IO.Directory]::CreateDirectory("$Root\game")
    try {
        [IO.File]::WriteAllLines($Ini,[string[]]$old)
        $s = Load-Settings
        [IO.File]::WriteAllLines("$Root\game\launcher-wrote.ini",[string[]]@('resolution=2560x1440','pick_Resolution=Profile',
            'upscaler_mode=default','pick_UpscaleQuality=Profile','frame_rate=60','pick_FrameRate=Profile'))
        [IO.File]::WriteAllLines("$Root\game\settings.ini",[string[]]@('resolution = 1664x936','upscaler_mode = balanced','frame_rate = 45'))
        $synced = Sync-FromGameNow
        $s = Load-Settings
        $s.ProfileRules = 'Updated'
        $launch = Get-Launch $hw $s
        Assert-Pick ($synced -and $launch.Game.resolution -eq '1664x936' -and $launch.Game.frame_rate -eq '45' -and
            $launch.Game.upscaler_mode -eq 'balanced') 'pending F10 changes survive restart and opt-in'
    } finally {
        [IO.File]::Delete("$Root\game\settings.ini")
        [IO.File]::Delete("$Root\game\launcher-wrote.ini")
        [IO.Directory]::Delete("$Root\game")
    }
    if ($failures.Count) { throw "$($failures.Count) profile checks failed" }
} finally {
    [IO.File]::Delete($Ini)
    if ([IO.Directory]::Exists("$Root\stub\dlss")) {
        [IO.File]::Delete("$Root\stub\dlss\nvngx_dlss.dll")
        [IO.Directory]::Delete("$Root\stub\dlss")
        [IO.Directory]::Delete("$Root\stub")
    }
    if ([IO.Directory]::Exists("$Root\logs")) { [IO.Directory]::Delete("$Root\logs") }
    [IO.Directory]::Delete($Root)
}
