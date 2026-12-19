# Exercise live switching, persisted language and lazy page construction in fresh STA processes.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Mode, [string]$ProfilePath)
$ErrorActionPreference = 'Stop'
if (!$Mode) {
    $hostPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
    $saved = [IO.Path]::GetTempFileName()
    try {
        foreach ($case in 'upgrade','restart','clean') {
            & $hostPath -NoProfile -STA -File $PSCommandPath -Launcher $Launcher -Mode $case -ProfilePath $saved
            if ($LASTEXITCODE) { throw "Turkish UI failed for $case" }
        }
    } finally { [IO.File]::Delete($saved) }
    return
}
$fixture = Join-Path $env:TEMP ('jaxe-ui-' + [guid]::NewGuid().ToString('N'))
$originalLocal = $env:LOCALAPPDATA
function Assert-Ui($ok, $case) { if (!$ok) { throw $case } }
try {
    $env:LOCALAPPDATA = $fixture
    foreach ($sub in 'logs','mods','bin\scripts','jaxe\cache') { [void][IO.Directory]::CreateDirectory("$fixture\$sub") }
    if ($Mode -eq 'upgrade') {
        [IO.File]::WriteAllText("$fixture\jaxe.ini", "SmoothOnce=6`nUpscaler=Off`nStreamBudget=4321`nLanguage=English`nDiscordPresence=Off")
    } elseif ($Mode -eq 'restart') {
        [IO.File]::Copy($ProfilePath, "$fixture\jaxe.ini")
    }
    # Keep dialogs off screen and exclude desktop integration, hardware detection and Discord IPC.
    Add-Type -TypeDefinition 'namespace jaxeLauncher { public static class DiscordPresence {} }'
    $source = [IO.File]::ReadAllText((Resolve-Path $Launcher))
    $source = $source.Substring(0, $source.IndexOf('$script:uiWin.Show()'))
    $handler = $source.IndexOf('$script:uiApp.Add_DispatcherUnhandledException')
    $source = $source.Remove($handler, $source.IndexOf('$script:ready = $true', $handler) - $handler)
    $source = $source -replace '(?m)^if \(-not \$NoGui\) \{ \[void\]\[jaxeLauncher.Con\]::ShowWindow.*', ''
    $source = $source.Replace('New-DesktopShortcut $s', '').Replace('$hw = Get-Hardware', '$hw = @{ Gen="RDNA3"; VramGB=16; RamGB=32; IsAMD=$true }')
    $source = $source.Replace('try { Update-GameRunning } catch { }', '')
    $source = $source.Replace('[void]$dlg.Win.ShowDialog()', '$script:capturedDialog = $dlg')
    $source += "`n} catch { throw }"
    [IO.File]::WriteAllText("$fixture\launcher.ps1", $source, [Text.UTF8Encoding]::new($true))
    . "$fixture\launcher.ps1"
    $script:gameTimer.Stop()
    $script:padTimer.Stop()
    $script:nrAutoPrompted = $true
    function Show-Msg { throw "Unexpected message $args" }
    function Show-AmdNrDownloadDialog { throw 'Unexpected download dialog' }

    if ($Mode -eq 'restart') {
        Assert-Ui ($s.Language -eq $LangTr) 'Saved language lost'
    } else {
        Assert-Ui ((TL 'test.missing' 'fallback') -eq 'fallback') 'English fallback failed'
        $s.Language = $LangTr
        Apply-Language
    }
    $dict = $script:i18n[$LangTr]
    foreach ($page in $pFx,$pNr,$pTo) {
        Select-Page $page.Index
        $expected = $dict["nav.$($page.Key)"]
        Assert-Ui ($expected -and $page.NavText.Text -eq $expected -and $expected -ne $page.Key) "Missing navigation for $($page.Key)"
    }
    $missing = @($script:i18n.English.Keys | Where-Object { !$dict[$_] })
    Assert-Ui (!$missing.Count) "Missing translations ($($missing.Count)) $($missing -join ', ')"
    function Test-FlareEngine { $true }
    $s.Engine = 'Newest'
    $s.LensEffects = 'Native'
    Update-LensEffectsView
    foreach ($key in 'LensEffects','UploadMode','DiscordPresence','MemoryManagement') {
        $row = $script:uiRows[$key]
        Select-Page $row.Page.Index
        Assert-Ui ($row.Label.Text -eq $dict["lbl.$key"]) "Wrong label for $key"
        Assert-Ui ($row.Hint.Text -and $dict["help.$key"].StartsWith($row.Hint.Text)) "Wrong hint for $key"
        Assert-Ui ($help[$key] -eq $dict["help.$key"]) "Wrong help for $key"
    }
    $s.Engine = 'RX 6000 build'
    Update-LensEffectsView
    Assert-Ui ($script:uiRows.LensEffects.Hint.Text -eq $dict['lens.newest']) 'Untranslated engine hint'
    function Read-Form {}
    function Set-Title { $true }
    function Get-SaveSources { @() }
    function Get-LauncherReleasePage { @{ Rows = @(); More = $true } }
    $TitleId = 'test'
    foreach ($key in 'save.import','save.restore','release.title') {
        $script:capturedDialog = $null
        if ($key -eq 'release.title') { Show-ReleaseSelector } else { Show-SavePicker -Restore:($key -eq 'save.restore') }
        $win = $script:capturedDialog.Win
        Assert-Ui ($dict[$key] -and $win.Title -eq $dict[$key]) "Wrong title for $key"
        $win.Close()
    }
    if ($Mode -eq 'upgrade') {
        Save-Settings $s
        [IO.File]::Copy($Ini, $ProfilePath, $true)
    }
    $s.Language = 'English'
    Apply-Language
    Assert-Ui ($pFx.NavText.Text -eq 'Fixes' -and $row.Label.Text -eq 'Memory management') 'English switch failed'
    "PASS Turkish launcher $Mode"
    foreach ($job in $script:uiReads.Values) {try {$job.Ps.Stop(); $job.Ps.Dispose()} catch {}}
} finally {
    $env:LOCALAPPDATA = $originalLocal
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-ui-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
    }
}
