# Launcher startup with failed hardware queries and disappearing game folders.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [switch]$Wpf)
$ErrorActionPreference = 'Stop'
# Use -Wpf in a fresh STA process. The off-screen harness follows PR #325.
if ($Wpf) {
    $fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
    $originalLocal = $env:LOCALAPPDATA

    try {
        $env:LOCALAPPDATA = $fixture
        foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
        [IO.File]::WriteAllText("$fixture\jaxe.ini", "GameDir=UnavailableJaxeDrive:\game`nProfile=RX 7000`nSmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English`nDiscordPresence=Off")
        # Trim before Show(), skip desktop integration, and let failures reach the test.
        $source = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Launcher).Path)
        $source = $source.Substring(0, $source.IndexOf('$script:uiWin.Show()'))
        $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
        $source = $source.Remove($handler, $source.IndexOf('$script:ready = $true', $handler) - $handler)
        $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
        $source = $source.Replace('New-DesktopShortcut $s', '').Replace('function Get-Hardware {', "function Get-CimInstance { throw 'Invalid namespace' }`nfunction Get-Hardware {")
        $source = $source.Replace('try { Update-GameRunning } catch { }', '')
        $source += "`n} catch { throw }"
        [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
        . "$fixture\launcher.ps1"
        $script:gameTimer.Stop()
        $script:padTimer.Stop()
        if (-not ('jaxeLauncher.DiscordPresence' -as [type])) { throw 'Discord integration failed to compile' }
        if ($hw.Gpu -or $hw.Cpu -or $hw.RamGB) { throw 'Expected no hardware results' }
        if ($s.GameDir -ne 'UnavailableJaxeDrive:\game' -or $script:uiFolderOk) { throw 'Missing-drive state lost' }
        if ((Get-SeriesProfile $hw $s) -ne 'RX 7000') { throw "Manual profile lost ($($s.Profile))" }
        if (!$script:uiReadyForMsg -or $folderStatus.Text -notmatch 'MicrosoftGame') { throw 'Missing setup prompt' }
        'PASS off-screen startup, invalid CIM, missing drive, manual GPU selection, setup state'

        # Edit Extra in a second editor, then use the real Play handler without starting a game.
        function Read-TitleInfo { $true }
        function Update-GameRunning {}
        function Start-Game($settings,$hardware) { $script:playEnv = (Get-Launch $hardware $settings).Env }
        function Show-Msg { throw "Unexpected prompt $($args[0])" }
        function Invoke-TestPlay([string]$expected) {
            $script:playEnv = $null
            $uiPlayBtn.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Primitives.ButtonBase]::ClickEvent))
            $saved = @(Get-Content -LiteralPath $Ini | Where-Object { $_ -match '^Extra=' })
            if ($xt.Text -cne $expected -or $saved.Count -ne 1 -or $saved[0] -cne "Extra=$expected" -or
                !$script:playEnv -or $script:playEnv.Contains('JAXE_INPUT_SCRIPT') -or
                "$($script:playEnv.JAXE_TEST_SWITCH)" -cne ($expected -replace '^JAXE_TEST_SWITCH=', '')) {
                throw "Play lost the Advanced switches value '$expected'"
            }
        }
        $s.CheckUpdatesOnPlay = 'Off'
        $uiCheckOnPlay.IsChecked = $false
        $picks = @{ Upscaler='FSR'; UpscaleQuality='Quality'; FsrVersion='3.1 (FSR 3)'; Resolution='1080p'
                    AntiLag='Off'; FrameGen='Off'; DepthOfField='On' }
        foreach ($key in $picks.Keys) { $s[$key] = $picks[$key]; Set-Val $key }
        $xt.Text = 'JAXE_TEST_SWITCH=initial'
        Invoke-TestPlay 'JAXE_TEST_SWITCH=initial'
        $edited = [IO.File]::ReadAllText($Ini).Replace('Extra=JAXE_TEST_SWITCH=initial','Extra=JAXE_TEST_SWITCH=external;JAXE_INPUT_SCRIPT=stale')
        [IO.File]::WriteAllText($Ini, $edited, [Text.UTF8Encoding]::new($true))
        Invoke-TestPlay 'JAXE_TEST_SWITCH=external'
        $reloaded = Load-Settings
        foreach ($key in $picks.Keys) {
            if ($reloaded[$key] -ne $picks[$key]) { throw "Lost $key on reload" }
        }
        if ($reloaded.Extra -ne $xt.Text -or $script:playEnv.JAXE_ANTILAG2 -or $script:playEnv.JAXE_DOF -ne 'on') {
            throw 'Unexpected switches, Anti-Lag or depth of field'
        }
        Add-Content -LiteralPath $Ini -Value 'Extra=JAXE_TEST_SWITCH=other'
        $xt.Text = 'JAXE_TEST_SWITCH=launcher'
        Invoke-TestPlay 'JAXE_TEST_SWITCH=launcher'
        Add-Content -LiteralPath $Ini -Value 'Extra='
        Invoke-TestPlay ''
        'PASS Play honors external switch edits, UI conflict priority, Tune input filtering and clearing'
    } finally {
        $env:LOCALAPPDATA = $originalLocal
        if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    return
}

$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path -LiteralPath $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Read-TitleInfo','Set-Title','Get-Hardware','Get-CpuLayout','Get-SeriesProfile','Get-Series','Save-Settings'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

# A wildcard match can either miss the file or silently use a sibling install.
& {
    $versionNode = $ast.EndBlock.Statements | Where-Object {
        $_ -is [Management.Automation.Language.AssignmentStatementAst] -and $_.Left.Extent.Text -eq '$Version'
    }
    if (!$versionNode) { throw 'Missing launcher version check' }
    $fixture = Join-Path $env:TEMP ('jx-path-' + [guid]::NewGuid().ToString('N'))
    try {
        $Root = Join-Path $fixture 'Jaxe [12]'
        $Ini = Join-Path $Root 'jaxe.ini'
        [void][IO.Directory]::CreateDirectory($Root)
        [IO.File]::WriteAllText("$Root\version.txt", '2026.12.18.17')
        Save-Settings ([ordered]@{ FrameRate='40' })
        if ([IO.File]::ReadAllText($Ini).Trim() -ne 'FrameRate=40') { throw 'Missing first save' }
        $neighbor = Join-Path $fixture 'Jaxe 1'
        [void][IO.Directory]::CreateDirectory($neighbor)
        [IO.File]::WriteAllText("$neighbor\version.txt", '2026.12.09.1')
        [IO.File]::WriteAllText("$neighbor\jaxe.ini", 'FrameRate=30')
        . ([scriptblock]::Create($versionNode.Extent.Text))
        if ($Version -ne '2026.12.18.17') { throw "Read a different installation's version ($Version)" }
        Save-Settings ([ordered]@{ FrameRate='60' })
        if ([IO.File]::ReadAllText($Ini).Trim() -ne 'FrameRate=60' -or
            [IO.File]::ReadAllText("$neighbor\jaxe.ini") -ne 'FrameRate=30') { throw 'Wrong settings file updated' }
        $Root = $neighbor
        . ([scriptblock]::Create($versionNode.Extent.Text))
        if ($Version -ne '2026.12.09.2') { throw 'Lost legacy version correction' }
        'PASS version and settings isolated across neighboring installs'
    } finally {
        if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jx-path-[a-f0-9]{32}$') {
            Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
}

$SeriesProfiles = 'RX 9000', 'RX 7000', 'RX 6000', 'Other'
function Get-CimInstance($ClassName) {
    if ($fault -eq $ClassName -or $fault -eq 'all') { throw 'Invalid namespace' }
    if ($fault -eq 'empty') { return }
    switch ($ClassName) {
        Win32_VideoController {
            [pscustomobject]@{ Name='AMD Radeon(TM) Graphics'; AdapterRAM=2GB }
            [pscustomobject]@{ Name='AMD Radeon RX 6700 XT'; AdapterRAM=4GB; DriverVersion='test' }
        }
        Win32_ComputerSystem { [pscustomobject]@{ TotalPhysicalMemory=32GB } }
        Win32_Processor { [pscustomobject]@{ Name='  Ryzen 5 5600  '; Manufacturer=' AuthenticAMD ' } }
    }
}
function Get-ChildItem { [pscustomobject]@{ PSPath='fixture' } }
function Get-ItemProperty { [pscustomobject]@{ DriverDesc='AMD Radeon RX 6700 XT'; 'HardwareInformation.qwMemorySize'=12GB } }
function Initialize-TitleData($id) { $script:initialized += $id }
$failures = @()
foreach ($fault in 'none','Win32_VideoController','Win32_ComputerSystem','Win32_Processor','all','empty') {
    try {
        $hw = Get-Hardware
        if ((Get-SeriesProfile $hw @{Profile='RX 7000'}) -ne 'RX 7000') { throw 'Lost manual selection' }
        if (!$hw -or $hw.Threads -lt 1) { throw 'No hardware result' }
        if ($fault -in 'Win32_VideoController','all','empty') {
            if ($hw.Gpu -or $hw.IsAMD -or $hw.Gen -ne 'Other' -or $hw.VramGB -or $hw.VideoControllers.Count) { throw 'Expected unknown GPU' }
        } elseif ($hw.Gen -ne 'RDNA2' -or $hw.VramGB -ne 12 -or $hw.VideoControllers.Count -ne 2) { throw 'Adapter or registry VRAM changed' }
        if ($fault -in 'Win32_ComputerSystem','all','empty') {
            if ($hw.RamGB) { throw 'Unexpected RAM' }
        } elseif ($hw.RamGB -ne 32) { throw 'Lost RAM result' }
        if ($fault -in 'Win32_Processor','all','empty') {
            if ($hw.Cpu -or $hw.CpuVendor -or $hw.CpuLayout) { throw 'Unexpected CPU' }
        } elseif ($hw.Cpu -ne 'Ryzen 5 5600' -or $hw.CpuVendor -ne 'AuthenticAMD') { throw 'Lost CPU result' }
    } catch { $failures += "$fault failed. $_" }
}

function Test-Path { return $true }
function Get-Content {
    if ($empty) { return }
    if ($removed) { throw [IO.IOException]::new('The device does not exist') }
    '<Executable Name="game.exe"/><TitleId>abc123</TitleId>'
}
$script:initialized = @()
foreach ($dir in 'MissingJaxeDrive:\game', $PSScriptRoot) {
    try {
        $removed = $true
        if ((Set-Title $dir) -or $initialized.Count) { throw 'Initialized a missing title' }
    } catch { $failures += "Unavailable folder raised $_" }
}
$removed = $false
$empty = $true
if (Set-Title $PSScriptRoot) { throw 'Accepted an empty configuration' }
$empty = $false
if (!(Set-Title $PSScriptRoot) -or $GameExeName -ne 'game.exe' -or $TitleId -cne 'ABC123' -or $initialized.Count -ne 1) {
    throw 'Valid folder did not recover'
}
$source = $ast.Extent.Text
if ($source -match '(?m)^(?:(?:lbl|help)\.Coop|sw\.JAXE_COOP|g\.Co-op menu)\|' -or
    $source -match "@\('F6', 'Co-op|@\('JAXE_COOP'" -or $source -notmatch "@\('F7', 'FasterMP") {
    $failures += 'Obsolete LAN guide or missing FasterMP shortcut'
}
if ([regex]::Matches($source, '(?m)^g\.FasterMP server browser \(when enabled\)\|').Count -ne 10 -or
    $source -match 'System > Multiplayer|Multiplayer needs System > Mods|Needs System > Mods On') {
    $failures += 'Missing translation or stale multiplayer instructions'
}
foreach ($line in ($source -split '\r?\n')) {
    if ($line -match '^(?:msg\.(?:softwareAdapter|shaderFolder|d3dRuntime|unsupportedBuild|commitLimit)|g\.FasterMP[^|]*|ui\.folderMissing|sw\.JAXE_FIRST_PERSON)\|(.*)$') {
        [void][regex]::Unescape($Matches[1])
    }
}
if (!$source.Contains('$e.Remove(''JAXE_COOP'')')) { throw 'Legacy override no longer filtered' }
if ($failures.Count) { throw ($failures -join [Environment]::NewLine) }
'PASS hardware fallbacks, hybrid adapter, lost storage, folder recovery and multiplayer guidance'
