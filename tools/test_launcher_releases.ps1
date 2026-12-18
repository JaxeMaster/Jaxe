# Run the release selector and installer against disposable ZIPs, with no network or game.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Get-LauncherReleases','Get-LauncherReleasePage','Install-LauncherFiles','Install-Update','Assert-LauncherIdle','Check-Update','ConvertTo-Version'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

$MirrorRepo = 'JaxeMaster/Jaxe'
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
# Exercise the Play gate without downloading or installing anything.
& {
    $Version = '2026.12.17.1'
    $release = New-Release $Version
    $state = @{ installs = 0; prompts = 0 }
    function Invoke-RestMethod { if (!$release) { throw 'Offline' }; $release }
    function Show-Msg { $state.prompts++; $reply }
    function Install-Update { $state.installs++ }
    if (!(Check-Update -BeforePlay) -or $state.prompts) { throw 'Current build should play silently' }
    $release = New-Release '2026.12.17.2'
    $reply = 'No'
    if (!(Check-Update -BeforePlay)) { throw 'Declining should allow Play' }
    $reply = 'Cancel'
    if (Check-Update -BeforePlay) { throw 'Cancel should stop Play' }
    $reply = 'Yes'
    if ((Check-Update -BeforePlay) -or $state.installs -ne 1) { throw 'Install must stop Play' }
    $release = $null
    if (!(Check-Update -BeforePlay)) { throw 'Offline Play should be possible' }
    $reply = 'No'
    if (Check-Update -BeforePlay) { throw 'Offline Play requires confirmation' }
}

function Invoke-RestMethod($url, $Headers, $TimeoutSec) {
    if ($url -ne "https://api.github.com/repos/$MirrorRepo/releases?per_page=100&page=2") { throw "Wrong page $url" }
    $script:rows
}
function Invoke-WebRequest($Url, $OutFile, [switch]$UseBasicParsing, $Headers, $TimeoutSec) {
    [IO.File]::Copy($archive, $OutFile)
    if ($script:startDuringDownload) { $script:running = $true }
}
function Get-Process { if ($script:running) { [pscustomobject]@{ Id = 42 } } }
function Show-Msg($text,$buttons,$icon) { $script:message = $text }
function Start-Process($FilePath,$WorkingDirectory) {
    if ($WorkingDirectory -ne $Root -or $FilePath -ne "$Root\jaxe Launcher.cmd") { throw "Wrong restart path $FilePath" }
    $script:restarts++
}

$old = New-Release '2026.12.06.13' 'jaxe-v2026.12.06.13'
$new = New-Release '2026.12.17.10'
$draft = New-Release '2026.12.18.1'; $draft.draft = $true
$preview = New-Release '2026.12.19.1'; $preview.prerelease = $true
$wrong = New-Release '2026.12.12.1' 'v2026.12.12.2'
$external = New-Release '2026.12.11.1'; $external.assets[0].browser_download_url = 'https://example.invalid/a.zip'
$script:rows = @($old, $draft, $preview, $new, $new, $wrong, $external, (New-Release '2026.12.17.2'),
    (New-Release '1.0' 'rx6000-engine-3'), (New-Release '2.0' 'reports-2026-12-09'))
$page = Get-LauncherReleasePage 2
$items = @(Get-LauncherReleases $page.Rows | Sort-Object Build -Descending)
if ($page.More -or ($items.Number -join ',') -ne '2026.12.17.10,2026.12.17.2,2026.12.06.13') { throw 'Release filtering or sorting failed' }

$testDir = Join-Path $env:TEMP ('jx-release-' + [guid]::NewGuid().ToString('N'))
$Root = Join-Path $testDir 'my install'
$source = Join-Path $testDir 'package\wrapped'
$archive = Join-Path $testDir 'release.zip'
$script:restarts = 0
try {
    $keep = 'jaxe.ini','profiles.json','data\slot','cache\pipeline','logs\log','ultrawide\config','bin\bindings.ini'
    foreach ($name in $keep) {
        Write-Fixture "$Root\$name" 'player'
        Write-Fixture "$source\$name" 'default'
    }
    foreach ($name in 'bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd','version.txt') {
        Write-Fixture "$Root\$name" 'current'
        Write-Fixture "$source\$name" 'older'
    }
    Write-Fixture "$Root\bin\shader-replace\only-new" 'new shader'
    Write-Fixture "$source\bin\shader-replace\only-old" 'old shader'
    Write-Fixture "$Root\bin\scripts\mod" 'custom'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory("$testDir\package",$archive)
    $asset = $old.assets[0]
    $asset.size = (Get-Item $archive).Length
    Install-Update $old
    if ($message -notlike '*SHA-256*' -or $restarts) { throw 'Invalid checksum accepted' }
    $asset.digest = 'sha256:' + (Get-FileHash $archive -Algorithm SHA256).Hash
    $asset.size++
    Install-Update $old
    if ($message -notlike '*incomplete*' -or $restarts) { throw 'Truncated ZIP accepted' }
    $asset.size--
    $script:startDuringDownload = $true
    Install-Update $old
    if ($message -notlike '*Close the game*' -or $restarts) { throw 'Running game allowed' }
    $script:startDuringDownload = $false
    $script:running = $false
    # version.txt is committed last. Holding it open exercises recovery of all earlier files.
    $handle = [IO.File]::OpenRead("$Root\version.txt")
    try { Install-Update $old } finally { $handle.Dispose() }
    if ($message -notlike '*previous version was restored*' -or $restarts) { throw "Recovery failed. $message" }
    foreach ($name in 'version.txt','bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd') { Assert-Text $name 'current' }
    Assert-Text 'bin\shader-replace\only-new' 'new shader'
    if (Test-Path "$Root\bin\shader-replace\only-old") { throw 'Mixed shaders after failure' }
    Install-Update $old
    if ($restarts -ne 1) { throw "Expected one restart. $message" }
    Assert-Text 'version.txt' '2026.12.06.13'
    Assert-Text 'bin\jaxe.exe' 'older'
    Assert-Text 'jaxe.ps1' 'older'
    Assert-Text 'bin\shader-replace\only-old' 'old shader'
    if (Test-Path "$Root\bin\shader-replace\only-new") { throw 'Stale shader' }
    if ((Get-Content "$Root\backups\shaders-*\only-new") -ne 'new shader') { throw 'Extra shaders were lost' }
    if (Get-ChildItem -LiteralPath $Root -Force -Filter '.jaxe-update*') { throw 'Update left a lock or staging files' }
    Assert-Text 'bin\scripts\mod' 'custom'
    foreach ($name in $keep) { Assert-Text $name 'player' }
    'Release selection, download integrity, running game guard, file rollback and downgrade passed'
} finally {
    if ((Split-Path $testDir -Parent) -eq $env:TEMP -and (Split-Path $testDir -Leaf) -like 'jx-release-*') {
        Remove-Item -LiteralPath $testDir -Recurse -Force
    }
}
