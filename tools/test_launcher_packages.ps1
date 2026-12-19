# Offline Tools and Play checks. Optionally supply the pinned kerosene.zip and agility.zip for a real file test.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$PackageDirectory)
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$functions = 'Get-Kerosene','Test-KeroseneTree','Set-Kerosene','Update-Kerosene','Install-PackageFiles',
    'Get-Agility','Test-Agility','Update-Agility','Get-Sha256'
foreach ($node in $ast.FindAll({param($n)
    ($n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -in $functions) -or
    ($n -is [Management.Automation.Language.AssignmentStatementAst] -and
        $n.Left.Extent.Text -match '^\$(KeroseneTag|KeroseneSha|KeroseneUrl|AgilityVer|AgilitySha)$')
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }
function Write-Fixture($file, $text) {
    [void][IO.Directory]::CreateDirectory((Split-Path $file))
    [IO.File]::WriteAllText($file, $text)
}
function Get-Process {}
function TL($key,$fallback) { $fallback }
function Show-Msg($text,$buttons,$icon) { $script:notice = "$icon $text" }
function Invoke-Background($work, $workArgs, $seconds) {
    if (!$workArgs.Count) { return } # Latest tag check
    $script:fetches++
    if ($offline) { return }
    if ($workArgs[1] -eq $KeroseneSha) { return "$Root\download\kerosene" }
    if ($workArgs[1] -eq $AgilitySha) { return "$Root\download\agility" }
    throw 'Unexpected download'
}
$failures = [Collections.Generic.List[string]]::new()
function Assert-Package($ok, $case) { if (!$ok) { $failures.Add($case); "FAIL $case" } }
$Root = Join-Path $env:TEMP ('jaxe-packages-' + [guid]::NewGuid().ToString('N'))
$Bin = "$Root\bin"
$KeroseneDir = "$Root\kerosene"
$menu = "$Root\download\kerosene\mods"
$sdk = "$Root\download\agility\build\native\bin\x64"
$s = @{Kerosene = 'On'}
$fetches = 0
try {
    [void][IO.Directory]::CreateDirectory($Bin)
    if ($PackageDirectory) {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        foreach ($name in 'kerosene','agility') {
            $zip = Join-Path $PackageDirectory "$name.zip"
            $expected = if ($name -eq 'kerosene') { $KeroseneSha } else { $AgilitySha }
            if ((Get-Sha256 $zip) -ne $expected) { throw "Wrong $name package" }
            [IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path $zip).Path, "$Root\download\$name")
        }
    } else {
        Write-Fixture "$menu\ViceHook.dll" 'new host'
        Write-Fixture "$menu\Kerosene.asi" 'new menu'
        Write-Fixture "$menu\Kerosene\data.txt" 'package data'
        Write-Fixture "$menu\Kerosene\settings.ini" 'defaults'
        foreach ($file in 'D3D12Core.dll','d3d12SDKLayers.dll') { Write-Fixture "$sdk\$file" 'sdk' }
        function Get-Item($LiteralPath) {
            $version = if ([IO.File]::ReadAllText($LiteralPath) -eq 'sdk') { "$AgilityVer.0" } else { 'old' }
            @{ VersionInfo = @{ FileVersion = $version } }
        }
    }
    $offline = $true
    Update-Agility
    Assert-Package ($notice -match 'Warning .*Agility SDK' -and !(Test-Agility)) 'missing SDK offline'
    Update-Kerosene
    Assert-Package ($notice -match 'Warning .*Kerosene' -and !(Test-Path $KeroseneDir)) 'missing menu offline'
    $offline = $false
    Update-Agility
    Assert-Package ((Test-Agility) -and $notice -match 'installed and checked') 'install SDK on retry'
    Write-Fixture "$Root\mods\Kerosene\settings.ini" 'personal'
    Update-Kerosene
    Assert-Package ((Get-Sha256 "$Root\mods\Kerosene.asi") -eq (Get-Sha256 "$menu\Kerosene.asi")) 'launcher-only install'
    $offline = $true
    Update-Kerosene
    Assert-Package ($notice -match 'Warning .*Kerosene') 'forced offline menu update reported success'
    Update-Agility
    Assert-Package ($notice -match 'Warning .*Agility SDK') 'forced offline SDK update reported success'
    $before = $fetches
    Assert-Package ((Set-Kerosene $true) -and (Get-Agility) -and $fetches -eq $before) 'current packages must work offline without requests'
    [IO.Directory]::Move($KeroseneDir, "$KeroseneDir.old")
    Assert-Package ((Get-Kerosene) -and [IO.Directory]::Exists($KeroseneDir) -and $fetches -eq $before) 'recover interrupted upgrade'
    # Keep the remaining cases independent when testing a launcher that cannot recover this cache.
    if (![IO.Directory]::Exists($KeroseneDir)) { [IO.Directory]::Move("$KeroseneDir.old", $KeroseneDir) }
    [IO.File]::Delete("$KeroseneDir\mods\Kerosene.asi")
    Assert-Package (!(Set-Kerosene $true) -and (Get-Sha256 "$Root\mods\Kerosene.asi") -eq (Get-Sha256 "$menu\Kerosene.asi")) 'offline repair must preserve the live menu'

    Write-Fixture "$KeroseneDir\version.txt" 'v0.10.1-alpha'
    Write-Fixture "$KeroseneDir\mods\ViceHook.dll" 'old host'
    Write-Fixture "$KeroseneDir\mods\Kerosene.asi" 'old menu'
    $offline = $false
    [IO.File]::Move("$menu\Kerosene.asi", "$menu\missing")
    Update-Kerosene
    Assert-Package ($notice -match 'Warning .*Kerosene' -and [IO.File]::ReadAllText("$KeroseneDir\mods\ViceHook.dll") -eq 'old host') 'incomplete package replaced old cache'
    [IO.File]::Move("$menu\missing", "$menu\Kerosene.asi")
    Update-Kerosene
    Assert-Package ([IO.File]::ReadAllText("$KeroseneDir\version.txt").Trim() -eq $KeroseneTag -and
        (Get-Sha256 "$Root\mods\ViceHook.dll") -eq (Get-Sha256 "$menu\ViceHook.dll")) 'upgrade stale cache'
    [IO.File]::Delete("$KeroseneDir\mods\Kerosene.asi")
    Assert-Package ((Set-Kerosene $true) -and [IO.File]::Exists("$Root\mods\Kerosene.asi")) 'repair missing menu on Play'
    Write-Fixture "$Root\kerosene-patched\Kerosene.asi" 'patched'
    Write-Fixture "$Root\mods\ViceHook.dll" 'previous'
    Write-Fixture "$Root\mods\Kerosene.asi" 'previous'
    $lock = [IO.File]::Open("$Root\mods\Kerosene.asi", 'Open','ReadWrite','None')
    try { Update-Kerosene } finally { $lock.Dispose() }
    Assert-Package ($notice -match 'Warning .*Kerosene' -and [IO.File]::ReadAllText("$Root\mods\ViceHook.dll") -eq 'previous') 'locked menu must keep the previous host and warn'
    Update-Kerosene
    Assert-Package ([IO.File]::ReadAllText("$Root\mods\Kerosene.asi") -eq 'patched') 'prefer patched menu after retry'
    Assert-Package ([IO.File]::ReadAllText("$Root\mods\Kerosene\settings.ini") -eq 'personal') 'settings retained'
    [void](Set-Kerosene $false)
    Assert-Package (![IO.File]::Exists("$Root\mods\Kerosene.asi") -and ![IO.File]::Exists("$Root\mods\ViceHook.dll")) 'Off removes both files'

    [IO.File]::Delete("$Bin\D3D12\d3d12SDKLayers.dll")
    Assert-Package (!(Test-Agility) -and (Get-Agility) -and (Test-Agility)) 'repair missing SDK layer on Play'
    if (![IO.File]::Exists("$Bin\D3D12\d3d12SDKLayers.dll")) {
        [IO.File]::Copy("$sdk\d3d12SDKLayers.dll", "$Bin\D3D12\d3d12SDKLayers.dll")
    }
    Write-Fixture "$Bin\D3D12\D3D12Core.dll" 'previous'
    $lock = [IO.File]::Open("$Bin\D3D12\d3d12SDKLayers.dll", 'Open','ReadWrite','None')
    try { Update-Agility } finally { $lock.Dispose() }
    Assert-Package ($notice -match 'Warning .*Agility SDK' -and [IO.File]::ReadAllText("$Bin\D3D12\D3D12Core.dll") -eq 'previous') 'locked layers must preserve the previous SDK'
    Update-Agility
    Assert-Package ((Test-Agility) -and (Get-Sha256 "$Bin\D3D12\D3D12Core.dll") -eq (Get-Sha256 "$sdk\D3D12Core.dll")) 'retry after unlock'
    if ($failures.Count) { throw "$($failures.Count) package checks failed" }
    "PASS Kerosene $KeroseneTag and Agility $AgilityVer install, offline, rollback and retry"
} finally {
    if ([IO.Path]::GetDirectoryName($Root) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($Root) -match '^jaxe-packages-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $Root -Recurse -Force
    }
}
