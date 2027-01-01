# Run the release selector and installer against disposable ZIPs, with no network or game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Get-LauncherPackage','Get-LauncherReleases','Get-LauncherReleasePage','Install-LauncherFiles','Install-Update','Assert-LauncherIdle','Check-Update','ConvertTo-Version','Show-ReleaseSelector'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

$MirrorRepo = 'JaxeMaster/Jaxe'
$Repo = 'MrEikka/jaxe'
function TL($key,$fallback) { $fallback }
function New-Release($number, $tag = "v$number") {
    $name = "jaxe-v$number.zip"
    $asset = [pscustomobject]@{
        name = $name; size = 123; digest = 'sha256:' + ('a' * 64)
        browser_download_url = "https://github.com/$MirrorRepo/releases/download/$tag/$name"
    }
    [pscustomobject]@{ tag_name = $tag; published_at = '2026-12-17T01:00:00Z'; assets = @($asset); draft = $false; prerelease = $false }
}
function Write-Fixture($file, $text) {
    [void][IO.Directory]::CreateDirectory((Split-Path $file))
    [IO.File]::WriteAllText($file, $text)
}
function Assert-Text($name, $value) {
    if ([IO.File]::ReadAllText("$Root\$name") -ne $value) { throw "Unexpected content in $name. $script:message" }
}
function Invoke-Background($work, $workArgs, $seconds) { & $work @workArgs }
# Keep the release page's request on this PC: a closed port unless a block starts a server. Only the page's address
# changes. The download links must still name github.com.
$releaseHost = 'http://127.0.0.1:9'
${function:Check-Update} = [scriptblock]::Create(${function:Check-Update}.ToString().Replace(
    '"https://github.com/$mirror/releases/latest"', '"$releaseHost/$mirror/releases/latest"'))
# Exercise the Play gate without downloading or installing anything.
& {
    $Version = '2026.12.17.1'
    $release = New-Release $Version
    $state = @{ installs = 0; prompts = 0 }
    function Invoke-RestMethod { if (!$release) { throw 'Offline' }; $release }
    function Show-Msg($text) { $state.prompts++; $state.last = $text; $reply }
    function Install-Update { $state.installs++ }
    if (!(Check-Update -BeforePlay) -or $state.prompts) { throw 'Current build should play silently' }
    $release = New-Release '2026.12.17.2' 'v2026.12.17.3'
    $reply = 'Yes'
    if (!(Check-Update -BeforePlay) -or $state.installs -or $state.last -notmatch 'Play the installed version') {
        throw 'A mismatched asset should only offer to play the installed version'
    }
    $release.assets = @($release.assets[0], (New-Release '2026.12.17.3').assets[0])
    $reply = 'No'
    if (!(Check-Update -BeforePlay) -or $state.last -notmatch 'New version 2026\.12\.17\.3 ') {
        throw 'A stale ZIP hid the matching release package'
    }
    $release = New-Release '2026.12.17.2'
    $reply = 'No'
    if (!(Check-Update -BeforePlay)) { throw 'Declining should allow Play' }
    $reply = 'Cancel'
    if (Check-Update -BeforePlay) { throw 'Cancel should stop Play' }
    $reply = 'Yes'
    if ((Check-Update -BeforePlay) -or $state.installs -ne 1) { throw 'Install must stop Play' }
    $Version = '2026.12.17.2'
    $prompts = $state.prompts
    foreach ($attempt in 1,2) {
        if (!(Check-Update -BeforePlay) -or $state.prompts -ne $prompts) { throw 'Updated launcher prompted again' }
    }
    $release = $null
    if (!(Check-Update -BeforePlay)) { throw 'Offline Play should be possible' }
    $reply = 'No'
    if (Check-Update -BeforePlay) { throw 'Offline Play requires confirmation' }
}

# GitHub's API refuses the check (60 requests an hour per address). A local server stands in for the release page.
& {
    $probe = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $probe.Start(); $port = $probe.LocalEndpoint.Port; $probe.Stop()
    $releaseHost = "http://127.0.0.1:$port"
    $listener = [Net.HttpListener]::new()
    $listener.Prefixes.Add("$releaseHost/")
    $listener.Start()
    $served = [hashtable]::Synchronized(@{ Tag = ''; Hits = 0 })
    $server = [PowerShell]::Create().AddScript({
        param($listener, $served)
        while ($listener.IsListening) {
            try { $c = $listener.GetContext() } catch { return }
            $served.Hits++
            if ($served.Tag -and $c.Request.RawUrl -ceq '/JaxeMaster/Jaxe/releases/latest') {
                $c.Response.StatusCode = 302
                $c.Response.AddHeader('Location', "https://github.com/JaxeMaster/Jaxe/releases/tag/$($served.Tag)")
            } else { $c.Response.StatusCode = 503 }
            $c.Response.Close()
        }
    }).AddArgument($listener).AddArgument($served)
    $running = $server.BeginInvoke()
    try {
        $Version = '2026.12.21.2'
        $state = @{ installs = 0; fallback = 0 }
        $backup = New-Release '2026.12.18.19'
        $backup.assets[0].browser_download_url = $backup.assets[0].browser_download_url.Replace("github.com/$MirrorRepo", "git.gtahub.st/$Repo")
        function Invoke-RestMethod($url) {
            if ($url -like 'https://api.github.com/*') { throw 'API rate limit exceeded' }
            $state.fallback++
            if (!$backup) { throw 'Offline' }
            $backup
        }
        function Show-Msg($text) { $state.last = $text; $reply }
        function Install-Update($r) { $state.installs++; $state.release = $r }
        $reply = 'Yes'
        $served.Tag = 'v2026.12.22.1'
        Check-Update
        if ($state.last -notmatch '^New version 2026\.12\.22\.1 \(you have 2026\.12\.21\.2\)' -or $state.installs -ne 1) {
            throw "A refused API check hid the new release. $($state.last)"
        }
        $links = $state.release.assets.browser_download_url -join ' '
        $base = "https://github.com/$MirrorRepo/releases/download/v2026.12.22.1"
        if ($links -cne "$base/jaxe-v2026.12.22.1.zip $base/SHA256SUMS.txt") { throw "Wrong download links $links" }
        if ((Check-Update -BeforePlay) -or $state.installs -ne 2) { throw 'Play ignored the release found on the page' }
        $served.Tag = "v$Version"
        Check-Update
        if ($state.last -ne "You have the latest version ($Version)." -or $state.fallback) { throw "Current build misreported. $($state.last)" }
        # Neither GitHub address helps, by an error or by a tag that is no launcher release.
        foreach ($tag in '', 'rx6000-engine-3') {
            $served.Tag = $tag
            $state.last = ''
            Check-Update
            if ($state.last -notlike 'Could not check for updates*2026.12.18.19*') { throw "An old fallback release counted as the latest. $($state.last)" }
        }
        $state.last = ''
        if (!(Check-Update -BeforePlay) -or $state.last) { throw 'An old fallback release should not interrupt Play' }
        $Version = '2026.12.18.19'
        Check-Update
        if ($state.last -ne "You have the latest version ($Version).") { throw "Matching fallback release misreported. $($state.last)" }
        $Version = '2026.12.17.1'
        Check-Update
        if ($state.last -notlike 'New version 2026.12.18.19 *' -or $state.installs -ne 3) { throw 'The fallback server no longer offers a newer release' }
        $backup = $null
        Check-Update
        if ($state.last -ne 'Could not check for updates: Offline') { throw "Offline check misreported. $($state.last)" }
        if (!$served.Hits) { throw 'The release page was never asked' }
    } finally {
        $listener.Close()
        [void]$running.AsyncWaitHandle.WaitOne(5000)
        $server.Dispose()
    }
}

# GitHub refuses the list of versions, then sends it.
& {
    $Version = '2026.12.17.10'
    $state = @{ opened = @(); installs = 0 }
    function Show-Msg($text) { $state.last = $text; $reply }
    function Start-Process($FilePath) { $state.opened += $FilePath }
    function Install-Update { $state.installs++ }
    function New-UiDialog { $state.offered = $items.Number -join ','; throw 'List shown' }
    function Invoke-RestMethod { if ($refused) { throw '(403) Forbidden.' }; New-Release '2026.12.17.2' }
    $refused = $true
    foreach ($reply in 'No','Yes') { Show-ReleaseSelector }
    if ($state.last -notlike '*(403) Forbidden.*releases page*') { throw "A refused list explains no way on. $($state.last)" }
    if (($state.opened -join ' ') -cne "https://github.com/$MirrorRepo/releases") { throw "Opened '$($state.opened)'" }
    if ($state.installs -or $state.offered) { throw 'A refused list went on' }
    $refused = $false
    try { Show-ReleaseSelector } catch { if ("$_" -ne 'List shown') { throw } }
    if ($state.offered -ne '2026.12.17.2') { throw 'The next try offered no older version' }
}

function Invoke-RestMethod($url, $Headers, $TimeoutSec) {
    if ($url -ne "https://api.github.com/repos/$MirrorRepo/releases?per_page=100&page=2") { throw "Wrong page $url" }
    $script:rows
}
function Invoke-WebRequest($Url, $OutFile, [switch]$UseBasicParsing, $Headers, $TimeoutSec) {
    if ($script:disconnected) { throw 'Connection closed' }
    if (!$OutFile) {
        if ($Url -ne 'https://example.invalid/SHA256SUMS.txt') { throw 'Unexpected checksum request' }
        $manifest = "$sum  jaxe-v2026.12.06.13.zip`n$('b' * 64) *jaxe-scan-v2026.12.06.13.png`n"
        return @{ Content = [Text.Encoding]::UTF8.GetBytes($manifest) }
    }
    [IO.File]::Copy($archive, $OutFile)
    if ($script:startDuringDownload) { $script:running = $true }
}
function Get-Process { if ($script:running) { [pscustomobject]@{ Id = 42 } } }
function Show-Msg($text,$buttons,$icon) { $script:message = $text }
$script:failRestart = $false
function Start-Process($FilePath,$WorkingDirectory,[switch]$PassThru) {
    if ([IO.File]::Exists("$Root\jaxe-launcher.exe") -ne [IO.File]::Exists("$source\jaxe-launcher.exe")) {
        throw 'Launcher selection at restart does not match the package'
    }
    if ($script:exitEarly) {
        $fake = [pscustomobject]@{ ExitCode = 1 }
        $fake | Add-Member ScriptMethod WaitForExit { $true }
        return $fake
    }
    if ($env:JAXE_LAUNCHER_READY) {
        $ack = [Threading.EventWaitHandle]::OpenExisting($env:JAXE_LAUNCHER_READY)
        try { [void]$ack.Set() } finally { $ack.Dispose() }
    }
    if ($script:failRestart) { throw 'Synthetic failed start' }
    if ($WorkingDirectory -ne $Root -or $FilePath -ne "$Root\jaxe Launcher.cmd") { throw "Wrong restart path $FilePath" }
    $script:restarts++
}

$old = New-Release '2026.12.06.13' 'jaxe-v2026.12.06.13'
$new = New-Release '2026.12.17.10'
$new.assets += [pscustomobject]@{ name = 'jaxe-scan-v2026.12.17.10.png' }
$draft = New-Release '2026.12.18.1'; $draft.draft = $true
$preview = New-Release '2026.12.19.1'; $preview.prerelease = $true
$wrong = New-Release '2026.12.12.1' 'v2026.12.12.2'
$external = New-Release '2026.12.11.1'; $external.assets[0].browser_download_url = 'https://example.invalid/a.zip'
$stale = New-Release '2026.12.17.10'
$stale.assets[0].browser_download_url = $stale.assets[0].browser_download_url.Replace('/v2026.12.17.10/', '/v2026.12.17.9/')
if (Get-LauncherPackage $stale) { throw 'Accepted the right name under the wrong release URL' }
$ambiguous = New-Release '2026.12.17.10'
$ambiguous.assets += $new.assets[0]
if ((Get-LauncherPackage $ambiguous) -or (Get-LauncherReleases $ambiguous)) { throw 'Accepted duplicate packages' }
$script:rows = @($old, $draft, $preview, $new, $new, $wrong, $external, (New-Release '2026.12.17.2'),
    (New-Release '1.0' 'rx6000-engine-3'), (New-Release '2.0' 'reports-2026-12-09'))
$page = Get-LauncherReleasePage 2
$items = @(Get-LauncherReleases $page.Rows | Sort-Object Build -Descending)
if ($page.More -or ($items.Number -join ',') -ne '2026.12.17.10,2026.12.17.2,2026.12.06.13') { throw 'Release filtering or sorting failed' }

$testDir = Join-Path $env:TEMP ('jx-release-' + [guid]::NewGuid().ToString('N'))
$Root = Join-Path $testDir ("my install " + [char]0x0130 + [char]0x0436 + [char]0x6E38)
$source = Join-Path $testDir 'package\wrapped'
$archive = Join-Path $testDir 'release.zip'
$script:restarts = 0
try {
    $keep = 'jaxe.ini','profiles.json','data\slot','cache\pipeline','logs\log','ultrawide\config','bin\bindings.ini'
    foreach ($name in $keep) {
        Write-Fixture "$Root\$name" 'player'
        Write-Fixture "$source\$name" 'default'
    }
    foreach ($name in 'bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd','jaxe.ico','version.txt') {
        Write-Fixture "$Root\$name" 'current'
        Write-Fixture "$source\$name" 'older'
    }
    foreach ($dir in $Root,$source) {
        Write-Fixture "$dir\bin\radv\vulkan_radeon.dll" 'unchanged'
    }
    $driver = "$Root\bin\radv\vulkan_radeon.dll"
    $stamp = [datetime]::UtcNow.AddDays(-3)
    [IO.File]::SetLastWriteTimeUtc($driver, $stamp)
    Write-Fixture "$Root\bin\radv\dxgi.dll" 'old'
    Write-Fixture "$source\bin\radv\dxgi.dll" 'new'
    Write-Fixture "$Root\bin\shader-replace\only-new" 'new shader'
    Write-Fixture "$source\bin\shader-replace\only-old" 'old shader'
    Write-Fixture "$Root\bin\scripts\mod" 'custom'
    Write-Fixture "$Root\jaxe-launcher.exe" 'previous launcher'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory("$testDir\package",$archive)
    $asset = $old.assets[0]
    $asset.size = (Get-Item $archive).Length
    $script:disconnected = $true
    try { Install-Update $old } finally { $script:disconnected = $false }
    if ($message -notlike '*download*Connection closed*' -or $restarts) { throw "Download stage missing. $message" }
    Assert-Text 'bin\jaxe.exe' 'current'
    Install-Update $old
    if ($message -notlike '*SHA-256*' -or $restarts) { throw 'Invalid checksum accepted' }
    $asset.digest = 'sha256:' + (Get-FileHash $archive -Algorithm SHA256).Hash
    & {
        $archive = "$testDir\invalid.zip"
        Write-Fixture $archive 'not a ZIP'
        $invalid = New-Release '2026.12.17.3'
        $invalid.assets[0].size = (Get-Item $archive).Length
        $invalid.assets[0].digest = 'sha256:' + (Get-FileHash $archive -Algorithm SHA256).Hash
        Install-Update $invalid
        if ($script:message -notlike '*extraction failed*' -or $script:restarts) { throw 'Missing extraction error' }
        Assert-Text 'version.txt' 'current'
    }
    $badRelease = New-Release '2026.12.06.13' 'v2026.12.06.14'
    $badRelease.assets = @($asset)
    Install-Update $badRelease
    if ($message -notlike '*package*' -or $restarts) { throw 'Installed a package for a different tag' }
    Assert-Text 'version.txt' 'current'
    $asset.size++
    Install-Update $old
    if ($message -notlike '*incomplete*' -or $restarts) { throw 'Truncated ZIP accepted' }
    $asset.size--
    $script:startDuringDownload = $true
    Install-Update $old
    if ($message -notlike '*Close the game*' -or $restarts) { throw 'Running game allowed' }
    $script:startDuringDownload = $false
    $script:running = $false
    $handle = [IO.File]::OpenRead("$Root\jaxe.ico")
    try { Install-Update $old } finally { $handle.Dispose() }
    if ($message -notlike '*jaxe.ico*' -or $message -notlike '*previous version was restored*' -or $restarts) {
        throw "Icon lock was not explained. $message"
    }
    Assert-Text 'version.txt' 'current'
    Assert-Text 'jaxe.ico' 'current'
    # version.txt is committed last. Holding it open exercises recovery of all earlier files.
    $handle = [IO.File]::OpenRead("$Root\version.txt")
    try { Install-Update $old } finally { $handle.Dispose() }
    if ($message -notlike '*previous version was restored*' -or $restarts) { throw "Recovery failed. $message" }
    foreach ($name in 'version.txt','bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd') { Assert-Text $name 'current' }
    Assert-Text 'bin\radv\dxgi.dll' 'old'
    Assert-Text 'bin\shader-replace\only-new' 'new shader'
    if (Test-Path "$Root\bin\shader-replace\only-old") { throw 'Mixed shaders after failure' }
    $script:failRestart = $true
    try { Install-Update $old } finally { $script:failRestart = $false }
    if ($message -notlike '*previous version was restored*launcher restart*' -or $restarts) { throw "Restart recovery failed. $message" }
    Assert-Text 'version.txt' 'current'
    Assert-Text 'bin\jaxe.exe' 'current'
    Assert-Text 'bin\shader-replace\only-new' 'new shader'
    $script:exitEarly = $true
    try { Install-Update $old } finally { $script:exitEarly = $false }
    if ($message -notlike '*previous version was restored*exited during startup*') { throw "Early exit recovery failed. $message" }
    Assert-Text 'bin\jaxe.exe' 'current'
    Assert-Text 'bin\shader-replace\only-new' 'new shader'
    Assert-Text 'jaxe-launcher.exe' 'previous launcher'
    # The fallback server publishes a separate checksum list and can have other ZIPs first.
    $sum = $asset.digest.Substring(7)
    $asset.digest = $null
    $asset.browser_download_url = "https://git.gtahub.st/$Repo/releases/download/$($old.tag_name)/$($asset.name)"
    if (Get-LauncherReleases $old) { throw 'Fallback download appeared in the GitHub catalog' }
    # A release read from GitHub's page has only names and links: no size and no digest.
    $asset = $asset | Select-Object name, browser_download_url
    $old.assets = @($new.assets[0], $asset, @{name='SHA256SUMS.txt'; browser_download_url='https://example.invalid/SHA256SUMS.txt'})
    Install-Update $old
    if ($restarts -ne 1) { throw "Expected one restart. $message" }
    Assert-Text 'version.txt' '2026.12.06.13'
    Assert-Text 'bin\radv\dxgi.dll' 'new'
    if ([IO.File]::GetLastWriteTimeUtc($driver) -ne $stamp) { throw 'Unchanged RADV driver was rewritten' }
    Assert-Text 'bin\jaxe.exe' 'older'
    Assert-Text 'jaxe.ps1' 'older'
    Assert-Text 'bin\shader-replace\only-old' 'old shader'
    if (Test-Path "$Root\bin\shader-replace\only-new") { throw 'Stale shader' }
    if ((Get-Content "$Root\backups\shaders-*\only-new") -ne 'new shader') { throw 'Extra shaders were lost' }
    if (Get-ChildItem -LiteralPath $Root -Force -Filter '.jaxe-update*') { throw 'Update left a lock or staging files' }
    Assert-Text 'bin\scripts\mod' 'custom'
    foreach ($name in $keep) { Assert-Text $name 'player' }
    if ([IO.File]::Exists("$Root\jaxe-launcher.exe")) { throw 'A classic-only update kept the old launcher active' }
    $savedLauncher = @(Get-ChildItem -LiteralPath "$Root\backups" -Filter 'jaxe-launcher-*.bak')
    if ($savedLauncher.Count -ne 1 -or [IO.File]::ReadAllText($savedLauncher[0].FullName) -ne 'previous launcher') {
        throw 'Missing backup of the old launcher'
    }
    # The current launcher holds the transaction open until the window acknowledges startup.
    Write-Fixture "$source\jaxe.ps1" 'JAXE_LAUNCHER_READY'
    Write-Fixture "$source\jaxe-launcher.exe" 'new launcher'
    Write-Fixture "$Root\jaxe Launcher.exe" 'left behind'
    $archive = Join-Path $testDir 'ready.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory("$testDir\package",$archive)
    $ready = New-Release '2026.12.20.1'
    $ready.assets[0].digest = 'sha256:' + (Get-FileHash $archive).Hash
    $ready.assets[0].size = (Get-Item $archive).Length
    Install-Update $ready
    if ($restarts -ne 2 -or $env:JAXE_LAUNCHER_READY) { throw "Window acknowledgement failed. $message" }
    Assert-Text 'version.txt' '2026.12.20.1'
    Assert-Text 'jaxe Launcher.exe' 'left behind'
    Assert-Text 'jaxe-launcher.exe' 'new launcher'
    # A downgrade can include both starters. Never copy the retired EXE back.
    Write-Fixture "$source\jaxe Launcher.exe" 'legacy'
    $archive = Join-Path $testDir 'legacy.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory("$testDir\package",$archive)
    $legacy = New-Release '2026.12.19.1'
    $legacy.assets[0].digest = 'sha256:' + (Get-FileHash $archive).Hash
    $legacy.assets[0].size = (Get-Item $archive).Length
    Install-Update $legacy
    if ($restarts -ne 3) { throw "Downgrade with both starters failed. $message" }
    Assert-Text 'jaxe Launcher.exe' 'left behind'
    Assert-Text 'version.txt' '2026.12.19.1'
    [IO.File]::Delete("$Root\jaxe Launcher.exe")
    Install-Update $legacy
    if ($restarts -ne 4 -or [IO.File]::Exists("$Root\jaxe Launcher.exe")) { throw 'Restored a missing EXE' }
    [IO.File]::Delete("$source\jaxe Launcher.cmd")
    try { Install-LauncherFiles $source '1.0'; throw 'Accepted EXE-only package' }
    catch { if ($_.Exception.Message -notlike '*missing jaxe Launcher.cmd*') { throw } }
    Assert-Text 'version.txt' '2026.12.19.1'
    'Release tags, Play checks, download integrity, fallback checksum, file rollback, startup acknowledgement and downgrade passed'
} finally {
    if ((Split-Path $testDir -Parent) -eq $env:TEMP -and (Split-Path $testDir -Leaf) -like 'jx-release-*') {
        Remove-Item -LiteralPath $testDir -Recurse -Force
    }
}
