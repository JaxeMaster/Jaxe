# Run the actual first-start block, Detect button and launch resolver against synthetic hardware.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [switch]$Wpf, [switch]$Upgrade, [switch]$Polaris, [switch]$Rdna1)
$ErrorActionPreference = 'Stop'
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$source = $source.Replace('[System.Windows.Forms.Screen]::PrimaryScreen.Bounds', '$script:screen')
# Run in a fresh STA process. Exercise real controls in a disposable, offline launcher.
if ($Wpf) {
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
        if ($Rdna1) {
            $card = $script:uiProfCards | Where-Object Tag -eq 'RX 5000'
            $other = $script:uiProfCards | Where-Object Tag -eq 'Other'
            $launch = Get-Launch $hw $s -ForGame
            if (!$card.IsChecked -or $card.NameTb.Text -ne 'RX 5000' -or
                $card.HardwareBadge.Visibility -ne 'Visible' -or $card.Visibility -ne 'Visible' -or
                $other.Visibility -ne 'Collapsed' -or $launch.Cmd[1] -ne 'series-s' -or
                $launch.Env.JAXE_GPU_PROFILE_SHOWN -ne 'RX 5000') { throw 'RX 5000 Auto card was not selected' }
            $s.Extra = 'JAXE_RDNA1_AUTO=0'
            Show-Tier -FromEdit
            if ($card.IsChecked -or !$other.IsChecked -or $other.Visibility -ne 'Visible' -or
                $s.Profile -ne 'Auto') { throw 'RX 5000 opt-out still shows the tuned profile' }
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
            $card = $script:uiProfCards | Where-Object Tag -eq 'Other'
            $launch = Get-Launch $hw $s -ForGame
            if (!$card.IsChecked -or $card.NameTb.Text -ne 'RX 400/500' -or
                $card.HardwareBadge.Visibility -ne 'Visible' -or $card.DescTb.Text -notmatch 'Polaris' -or
                $launch.Env.JAXE_POLARIS_AUTO -ne '1' -or $launch.Cmd[1] -ne 'series-s' -or
                $launch.Game.resolution -ne '1920x1080' -or $launch.Game.upscaler_mode -ne 'performance') {
                throw "Polaris Auto card was not selected ($($card.NameTb.Text), $($hw.Gen), $($s.Profile))"
            }
            $hw.Gpu = 'AMD Radeon RX 9070 XT'
            $hw.Gen = 'RDNA4'
            Update-ProfCardTexts
            $native = Get-Launch $hw $s -ForGame
            if ($card.NameTb.Text -eq 'RX 400/500' -or $card.HardwareBadge.Visibility -eq 'Visible' -or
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
        Select-Page $pGr.Index
        $consoleBox = $boxes.Console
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
        foreach ($fps in $tuneBox.Items) {
            $s.FrameRate = "$fps"; Set-Val FrameRate; Read-Form
            if ($s.FrameRate -ne "$fps" -or !$LinkedRate.Contains("$fps")) { throw "Tune target $fps became $($s.FrameRate)" }
        }
        'PASS all offered targets round trip'
        $s.FrameRate='45'; Set-Val FrameRate
        foreach ($lang in $LangShow.Keys) {
            Initialize-LauncherLanguage $lang
            if ($lang -eq 'English') { continue }
            foreach ($key in 'ui.profLowNote','ui.smallCard','ui.seriesSNoFg','ui.profileReset','lbl.ProfileRules','help.ProfileRules','opt.Classic','opt.Updated','ui.confirmDetect',
                'lbl.ShaderOptimizer','help.ShaderOptimizer','opt.Original','opt.Combined','probe.newest','probe.override','fix.nvidiaMesh.title','fix.nvidiaMesh.desc','ui.fixAuto','ui.fixDisable') {
                if (!$script:i18n[$lang][$key]) { throw "Missing $key in $lang" }
            }
        }
        Select-Page $pNr.Index
        if ($boxes.AmdNrQuickNr.Items.Count -ne 3) { throw 'RX 9000 option missing on startup' }
        $before = [IO.File]::ReadAllText($Ini)
        $record = ConvertFrom-GpuProbe ("JAXE_DXGI`tdiscrete`t1002:1234`t6144`tno`tAMD Radeon RX 6000")
        Set-RebarStatus $record @{Build=26100; Windows='Windows'; Boot='UEFI'}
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
        ($uiProfCards | Where-Object Tag -eq 'RX 7000').IsChecked = $true
        if ($mesh.Apply.Visibility -ne 'Collapsed' -or $mesh.Reset.Visibility -ne 'Visible' -or
            (Get-Launch $hw $s).Env.Contains('JAXE_NVIDIA_MESH_GUARD')) { throw 'NVIDIA fix leaked into RX profile' }
        ($uiProfCards | Where-Object Tag -eq 'Other').IsChecked = $true
        if ((Get-Launch $hw $s).Env.JAXE_NVIDIA_MESH_GUARD -ne '0') { throw 'Other lost the saved opt-out' }
        $mesh.Reset.RaiseEvent([Windows.RoutedEventArgs]::new($click))
        if ((Get-Launch $hw (Load-Settings) -ForGame).Env.JAXE_NVIDIA_MESH_GUARD -ne '1' -or
            $s.Extra -match 'JAXE_NVIDIA_MESH_GUARD') { throw 'Reset did not restore automatic NVIDIA fix on Other' }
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
            'Get-Launch','Get-LinkedFrameGen','Set-UploadPolicy','Get-GameResolution','Get-GameUltrawide',
            'Get-GameQuality','Get-GameDisplay','Get-GameFsrVersion','Set-FrameGenKey','Set-StreamPolicy',
            'Set-LensEffects','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-ThemeHex','Remove-Star',
            'Get-UserSwitches','Load-Settings','Save-Settings','Get-RamNotice','Get-Hardware','Get-GpuGeneration',
            'ConvertFrom-GpuProbe','Update-ProfileAdapter','Sync-FromGameNow','Initialize-ProfileHardware') -or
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
function TL($key,$fallback) { $fallback }
function Get-CpuLayout {}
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
        $other = Get-Launch $hw $s
        Assert-Pick ($other.Cmd[1] -eq 'series-x' -and $other.Env.JAXE_GPU_PROFILE_SHOWN -eq 'Other' -and
            !$other.Env.Contains('JAXE_RDNA_REFLECTIONS')) "$gpu manual Other"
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
    foreach ($case in @(
        @('RX 9070 XT','Auto','RX 9000'), @('RX 7600','Auto','RX 7000'), @('RX 6600','Auto','RX 6000'),
        @('RX 580','Auto','Legacy'), @('RX 480','Auto','Legacy'), @('RX 5800','Auto','Other'),
        @('NVIDIA GeForce RTX 4080','Auto','Other'), @('RX 9070 XT','Other','Other'), @('RX 7600','RX 6000','RX 6000')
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
    if ([IO.Directory]::Exists("$Root\logs")) { [IO.Directory]::Delete("$Root\logs") }
    [IO.Directory]::Delete($Root)
}
