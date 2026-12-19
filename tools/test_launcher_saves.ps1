# Run the launcher's save operations against disposable profiles only.
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1"), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Get-SaveDirectories','Test-HasSaves','Initialize-TitleData','Get-SaveAccount','Get-SaveSlots','Get-LauncherRoots','Get-SaveSources','Install-SaveSet','Import-SaveFrom','Backup-LaunchSave'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

function Get-Process { if ($script:gameRunning) { [pscustomobject]@{Id=42} } }
function Show-Msg($text,$buttons,$icon) { $script:message = $text }
function TL($key,$fallback) { $fallback }
function New-TestJunction($link,$target) {
    [void][IO.Directory]::CreateDirectory((Split-Path $link))
    $output = & cmd.exe /d /c mklink /J $link $target 2>&1
    if ($LASTEXITCODE -ne 0) { throw "Could not create test junction: $output" }
}
function Assert-File($path,$value) {
    if ([IO.File]::ReadAllText($path) -ne $value) { throw "Unexpected content in $path ($message)" }
}
function Write-Fixture($path,$value) {
    [void][IO.Directory]::CreateDirectory((Split-Path $path))
    [IO.File]::WriteAllText($path,$value)
}
function Write-Story($dir,$value,$path=$slot,$name='SARC0001') {
    Write-Fixture "$dir\$path" $value
    $writer = [IO.BinaryWriter]::new([IO.File]::Create((Join-Path (Split-Path "$dir\$path") 'manifest')))
    try {
        foreach ($text in $name,$name,'Save Game Data') {
            $bytes = [Text.Encoding]::UTF8.GetBytes($text)
            $writer.Write([int]$bytes.Length)
            $writer.Write($bytes)
        }
    } finally { $writer.Dispose() }
}
$original = $env:LOCALAPPDATA
$roaming = $env:APPDATA
$larp = $env:LARP_DATA_DIR
$darner = $env:DARNER_HOME
$tempRoot = Join-Path $env:TEMP ('jaxe-save-test-' + [guid]::NewGuid())
$Root = "$tempRoot\builds\old"
$TitleId = '7952987A'
$account = Get-SaveAccount
$slot = "saves\$account\SARC0001~f3a9b5e1a0576e49\v6\0"
$s = @{GameDir = "$tempRoot\game"}
try {
    $env:LOCALAPPDATA = "$tempRoot\local"
    $env:APPDATA = "$tempRoot\roaming"
    $env:LARP_DATA_DIR = $null
    $env:DARNER_HOME = $null
    $DataRoot = "$env:LOCALAPPDATA\jaxe\data"
    $BackupRoot = "$env:LOCALAPPDATA\jaxe\backups"
    $here = "$DataRoot\$TitleId"
    $old = "$Root\data\$TitleId"
    Write-Story $old 'old'
    Write-Fixture "$old\storage\state" 'original'
    Write-Fixture "$old\settings.ini" 'settings'
    Write-Fixture "$old\launcher-wrote.ini" 'legacy choices'
    # A run outside the launcher left an empty saves folder and stale storage: it must not hide this progress.
    [void][IO.Directory]::CreateDirectory("$here\saves\$account\empty")
    Write-Fixture "$here\storage\state" 'stale'
    Write-Fixture "$here\settings.ini" 'shared'
    # A locked source must leave the active shared tree exactly where it was.
    $lock = [IO.File]::Open("$old\$slot", 'Open', 'Read', 'None')
    $failed = $false
    try { Initialize-TitleData $TitleId } catch { $failed = $true } finally { $lock.Dispose() }
    if (!$failed) { throw 'Expected migration to fail on a locked source file' }
    Assert-File "$here\storage\state" 'stale'
    Assert-File "$here\settings.ini" 'shared'
    if (Get-ChildItem -LiteralPath $DataRoot -Force -Directory -Filter '.migration-*') { throw 'Leaked migration staging folder' }
    Initialize-TitleData $TitleId
    Assert-File "$here\$slot" 'old'
    Assert-File "$here\storage\state" 'original'
    if (@(Get-ChildItem -LiteralPath $DataRoot -Directory -Filter "$TitleId-empty-*").Count -ne 1) { throw 'Empty shared folder was not set aside' }
    Assert-File "$here\settings.ini" 'shared'
    if (Test-Path -LiteralPath "$here\launcher-wrote.ini") { throw 'Legacy choices leaked into shared settings' }
    Write-Story $old 'different'
    Initialize-TitleData $TitleId
    Assert-File "$here\$slot" 'old'
    # Keep the shared sync record with its settings, and never replace a hidden save slot.
    $other = '7952987B'
    Write-Story "$Root\data\$other" 'legacy'
    [void][IO.Directory]::CreateDirectory("$DataRoot\$other\saves")
    Write-Fixture "$DataRoot\$other\settings.ini" 'current settings'
    Write-Fixture "$DataRoot\$other\launcher-wrote.ini" 'current choices'
    Initialize-TitleData $other
    Assert-File "$DataRoot\$other\settings.ini" 'current settings'
    Assert-File "$DataRoot\$other\launcher-wrote.ini" 'current choices'
    Write-Story "$DataRoot\$other" 'new progress'
    $slotDir = (Get-Item -LiteralPath "$DataRoot\$other\$slot").Directory.Parent
    $slotDir.Attributes = $slotDir.Attributes -bor [IO.FileAttributes]::Hidden
    Initialize-TitleData $other
    Assert-File "$DataRoot\$other\$slot" 'new progress'
    $source = "$env:LOCALAPPDATA\VIctory\data\$TitleId"
    Write-Story $source 'other'
    Write-Fixture "$source\storage\state" 'imported'
    Write-Story "$env:APPDATA\app.skuza.vodka\data\$TitleId" 'roaming'
    Write-Story "$env:LOCALAPPDATA\revictory\data\$TitleId" 'revictory'
    Write-Story "$env:LOCALAPPDATA\BLYATWARE\data\$TitleId" 'excluded'
    Write-Story "$env:APPDATA\Vendor\NewFork\data\$TitleId" 'nested'
    Write-Story "$tempRoot\LocalLow\Standalone" 'flat'
    Write-Story "$tempRoot\builds\portable\data\$TitleId" 'portable'
    Write-Fixture "$tempRoot\builds\broken\data\$TitleId\$slot" 'missing manifest'
    Write-Story "$tempRoot\builds\empty\data\$TitleId" ''
    Write-Fixture "$source\saves\another-account\private" 'other player'
    $sources = @(Get-SaveSources)
    if ($sources.Count -ne 7 -or 'VODKA' -notin $sources.Name -or 'portable' -notin $sources.Name -or
        'NewFork' -notin $sources.Name -or 'ReVIctory' -notin $sources.Name -or 'Standalone' -notin $sources.Name) {
        throw "Unexpected sources: $($sources.Name)"
    }
    Import-SaveFrom "$env:LOCALAPPDATA\BLYATWARE" $false
    if ($message -notlike '*excluded*') { throw 'Excluded folder accepted' }
    Import-SaveFrom "$tempRoot\builds\broken" $false
    if ($message -notlike 'Import failed*') { throw 'Broken save accepted' }
    Import-SaveFrom "$tempRoot\builds\empty" $false
    if ($message -notlike '*Missing save data*') { throw 'Empty save accepted' }
    $script:gameRunning = $true
    Import-SaveFrom $source $false
    if ($message -notlike '*Close the game*') { throw "Game-running check failed: $message" }
    $script:gameRunning = $false
    Assert-File "$here\$slot" 'old'
    $found = @(Get-SaveSources | Where-Object Name -eq 'VIctory')
    if ($found.Count -ne 1 -or $found[0].Slots -ne 'SARC0001') { throw 'Detection failed' }
    Import-SaveFrom $found[0].Path $false
    Assert-File "$here\$slot" 'other'
    Assert-File "$here\storage\state" 'imported'
    Assert-File "$source\$slot" 'other'
    if (Test-Path -LiteralPath "$here\saves\another-account") { throw 'Copied unrelated player data' }
    Assert-File "$source\saves\another-account\private" 'other player'
    $backup = @(Get-SaveSources -Restore)
    if ($backup.Count -ne 1) { throw "Missing backup $message" }
    Import-SaveFrom $backup[0].Path $false -Restore
    Assert-File "$here\$slot" 'old'
    Assert-File "$here\storage\state" 'original'
    Assert-File "$old\$slot" 'different'
    1..4 | ForEach-Object { Backup-LaunchSave }
    if (@(Get-SaveSources -Restore).Count -ne 5) { throw 'Backup rotation failed' }
    # A failed or empty commit cannot displace a valid rolling backup.
    $before = @(Get-SaveSources -Restore | Sort-Object Path).Path
    Write-Story $here ''
    try { Backup-LaunchSave } catch { if ($_ -notlike '*Missing save data*') { throw } }
    $after = @(Get-SaveSources -Restore | Sort-Object Path).Path
    if (Compare-Object $before $after) { throw 'An invalid launch snapshot displaced a good backup' }
    Write-Story $here 'old'
    Import-SaveFrom "$here\saves\$account" $false
    if ($message -notlike '*active Jaxe save*') { throw 'Nested self import accepted' }
    Import-SaveFrom "$source\storage" $false
    if ($message -notlike 'Import failed*') { throw 'Invalid source accepted' }
    Assert-File "$here\$slot" 'old'
    # A locked storage folder must roll back the move of the current saves folder.
    $lock = [IO.File]::OpenRead("$here\storage\state")
    try {
        Import-SaveFrom "$source\saves" $false
        if ($message -notlike 'Import failed*') { throw 'Expected locked storage failure' }
    } finally { $lock.Dispose() }
    Assert-File "$here\$slot" 'old'
    Assert-File "$here\storage\state" 'original'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::CreateFromDirectory("$source\saves\$account","$tempRoot\preset.zip")
    Import-SaveFrom "$tempRoot\preset.zip" $false
    Assert-File "$here\$slot" 'other'
    Assert-File "$here\storage\state" 'original'
    # A second installation may already have written settings before it has saves.
    $DataRoot = "$tempRoot\second\data"
    $BackupRoot = "$tempRoot\second\backups"
    $here = "$DataRoot\$TitleId"
    Write-Fixture "$here\settings.ini" 'keep'
    $Root = "$tempRoot\builds\portable"
    Initialize-TitleData $TitleId
    Assert-File "$here\settings.ini" 'keep'
    Assert-File "$here\$slot" 'portable'
    Import-SaveFrom "$here\saves" $false
    if ($message -notlike '*active Jaxe save*') { throw 'Self import accepted' }
    Import-SaveFrom $source $false
    Assert-File "$here\storage\state" 'imported'
    $prior = @(Get-SaveSources -Restore)
    if ($prior.Count -ne 1) { throw 'Missing backup of a save without storage' }
    Import-SaveFrom $prior[0].Path $false -Restore
    Assert-File "$here\$slot" 'portable'
    if (Test-Path -LiteralPath "$here\storage") { throw 'Storage carried over from a later import' }
    # Presets can have loose saves and storage as sibling directories.
    Write-Story "$tempRoot\bundle" 'preset'
    Write-Fixture "$tempRoot\bundle\storage\state" 'bundled'
    [IO.Directory]::Move("$tempRoot\bundle\saves\$account", "$tempRoot\bundle\saves\loose")
    [IO.Compression.ZipFile]::CreateFromDirectory("$tempRoot\bundle","$tempRoot\bundle.zip")
    Import-SaveFrom "$tempRoot\bundle.zip" $false
    Assert-File "$here\$slot" 'preset'
    Assert-File "$here\storage\state" 'bundled'
    # Junction-backed saves must be detected and imported just like ordinary directories.
    $linkedTarget = "$tempRoot\linked-target"
    Write-Story $linkedTarget 'junction-save'
    $linkedSource = "$tempRoot\linked-source"
    New-TestJunction $linkedSource $linkedTarget
    if (!(Test-HasSaves $linkedSource)) { throw 'Save detection failed through a directory junction' }
    $linkedSlots = @(Get-SaveDirectories $linkedSource | Where-Object Name -like 'SARC*')
    if ($linkedSlots.Count -ne 1) { throw "Junction traversal returned $($linkedSlots.Count) slots" }
    Import-SaveFrom $linkedSource $false
    Assert-File "$here\$slot" 'junction-save'

    # A partially copied later version of one manual slot must not hide
    # the complete slot or the autosave when selecting either folder.
    $set = "$tempRoot\other-launcher"
    $auto = "saves\$account\SARC0015~f3ad35e1a05a7da0\v2\0"
    Write-Story $set 'autosave' $auto 'SARC0015'
    Write-Story $set 'manual'
    $manual = Split-Path (Split-Path "$set\$slot")
    $good = "$manual\v6\manifest"
    [IO.File]::SetLastWriteTimeUtc($good,[DateTime]::UtcNow.AddDays(-1))
    Write-Fixture "$manual\v7\manifest" 'broken'
    Write-Fixture "$manual\v8\manifest" 'partial'
    [IO.File]::Copy($good,"$manual\v8\manifest",$true)
    Write-Fixture "$manual\v10.new\0" 'unfinished'
    foreach ($folder in "$set\saves","$set\saves\$account") {
        Import-SaveFrom $folder $false
        if ($message -notlike 'Save imported*SARC0001*v6*') { throw "Recovery not reported: $message" }
        Assert-File "$here\$auto" 'autosave'
        Assert-File "$here\$slot" 'manual'
        $slots = @(Get-SaveSlots "$here\saves\$account")
        if ($slots.Count -ne 2 -or ($slots | Where-Object Name -eq 'SARC0001').Date -ne (Get-Item $good).LastWriteTime) {
            throw 'Imported slots or recovered date changed'
        }
        Assert-File "$manual\v7\manifest" 'broken'
    }
    $lock = [IO.File]::Open("$manual\v8\manifest",'Open','Read','None')
    try {
        $failed = $false
        try { Get-SaveSlots "$set\saves\$account" | Out-Null } catch { $failed = $true }
        if (!$failed) { throw 'Rolled back on a locked manifest' }
    } finally { $lock.Dispose() }
    [IO.File]::WriteAllText($good, 'broken')
    Import-SaveFrom "$set\saves" $false
    if ($message -notlike 'Import failed*') { throw 'All-broken manual slot was accepted' }
    Assert-File "$here\$slot" 'manual'
    Assert-File "$here\$auto" 'autosave'
    'PASS manual slot recovery, autosave, locked manifest and failed import'
    'Migration, detection, junction traversal, import, restore, rotation, rollback and ZIP presets passed'
} finally {
    $env:LOCALAPPDATA = $original
    $env:APPDATA = $roaming
    $env:LARP_DATA_DIR = $larp
    $env:DARNER_HOME = $darner
    if ((Split-Path $tempRoot -Parent) -eq $env:TEMP -and (Split-Path $tempRoot -Leaf) -like 'jaxe-save-test-*') {
        Remove-Item -LiteralPath $tempRoot -Recurse -Force
    }
}
