# Run in a fresh Windows PowerShell -STA process. The real WPF controls stay off screen.
$ErrorActionPreference = 'Stop'
$fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Ui($ok, $case) { if (!$ok) { throw $case } }
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English")
    # Trim before Show(), skip desktop integration, and let failures reach the test.
    $source = [IO.File]::ReadAllText("$PSScriptRoot\..\release\jaxe.ps1")
    $source = $source.Substring(0, $source.IndexOf('$script:uiWin.Show()'))
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    $source = $source.Remove($handler, $source.IndexOf('$script:ready = $true', $handler) - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
    $source = $source.Replace('try { Update-GameRunning } catch { }', '')
    $source += "`n} catch { throw }"
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $script:padTimer.Stop()
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    foreach ($lang in $LangShow.Keys) {
        $s.Language = $lang
        foreach ($key in 'nr.native','nr.nativePreset','page.Neural.sub','help.AmdNrQuickNr') {
            Assert-Ui ($script:i18n[$lang][$key] -and (T $key) -eq $script:i18n[$lang][$key]) "Missing $key in $lang"
        }
    }
    $s.Language = 'English'
    $script:nrAutoPrompted = $false
    Select-Page $pNr.Index
    Assert-Ui ($boxes.AmdNrQuickNr.Items.Count -eq 3 -and $nrStatusCard.Visibility -eq 'Collapsed') 'Off only shows the backend'
    $boxes.AmdNrQuickNr.SelectedIndex = 2
    Assert-Ui ($s.AmdNrQuickNr -eq 'Native Mochi' -and $script:uiRows.AmdNrQuickPreset.Border.Visibility -eq 'Visible') 'Native preset visible'
    Assert-Ui ($nrStatusCard.Visibility -eq 'Collapsed' -and $script:uiRows.AmdNrRuntime.Border.Visibility -eq 'Collapsed') 'No proxy controls for Native'
    Assert-Ui (@($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' }).Count -eq 2) 'Only two Native rows'
    Assert-Ui ($help.AmdNrQuickPreset -eq (T 'nr.nativePreset')) 'Native preset help'
    $boxes.AmdNrQuickPreset.SelectedIndex = 3
    $visible = @($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' })
    Assert-Ui ($visible.Count -eq 5 -and $visible.Key -contains 'AmdNrInterleave') 'Only three applicable settings in Custom'
    Assert-Ui ($boxes.AmdNrInterleave.Items[2].Visibility -eq 'Collapsed') 'No proxy-only Adaptive option'
    Update-GlobalSearch 'dlss 5'
    Assert-Ui ($script:uiRows.AmdNrQuickNr.Border.Visibility -eq 'Visible') 'Find Native Mochi by model name'
    Stop-GlobalSearch $true
    $boxes.AmdNrQuickPreset.SelectedIndex = 1
    $boxes.AmdNrWorkingScale.SelectedIndex = 5
    Show-Tier
    Assert-Ui ($script:uiRows.AmdNrWorkingScale.Dot.Visibility -eq 'Collapsed') 'Ignore inactive custom changes on sidebar'
    $boxes.AmdNrQuickNr.SelectedIndex = 0
    Assert-Ui (@($pNr.Sections.Items | Where-Object { $_.Border.Visibility -eq 'Visible' }).Count -eq 1) 'Off shows one row'
    Assert-Ui ($boxes.AmdNrInterleave.Items[2].Visibility -eq 'Visible') 'Legacy options restored'
    Assert-Ui (!$script:nrAutoPrompted -and $script:uiRows.AmdNrQuickPreset.Border.Visibility -eq 'Collapsed') 'No unwanted download or preset'
    [void][IO.Directory]::CreateDirectory($AmdNrDir)
    foreach ($file in 'OptiScaler.dll','OptiScaler.ini') { [IO.File]::WriteAllText("$AmdNrDir\$file", 'test') }
    [IO.File]::WriteAllText("$AmdNrDir\amdnr-version.txt", '0.3.5.8.30')
    $boxes.AmdNrQuickNr.SelectedIndex = 1
    Update-AmdNrStatusCard
    Assert-Ui ($nrStatusCard.Visibility -eq 'Visible' -and $s.AmdNrQuickNr -eq 'On') 'Existing AMD-NR path still available'
    Assert-Ui ($script:nrChipSuite.Label.Text.Contains('0.3.5.8.30') -and $script:nrDlSuiteBtn.Label.Text.Contains($AmdNrVer)) 'Separate installed and available versions'
    $boxes.AmdNrRuntime.SelectedIndex = 1
    $boxes.AmdNrQuickNr.SelectedIndex = 0
    Assert-Ui ($s.AmdNrRuntime -eq 'Off') 'Explicit Off clears the manual runtime'
    'Native Mochi selection, presets, search and AMD-NR compatibility passed'
} finally {
    $env:LOCALAPPDATA = $originalLocal
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}
