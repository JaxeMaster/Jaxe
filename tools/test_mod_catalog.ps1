# Community mods: install, update, turn off, multiplayer. Offline by default. -Real also downloads the named mods from
# their authors (-Real AddContractor,AddLeonida) and puts them into a disposable folder. Nothing is loaded or run.
param([string[]]$Real = @(), [string]$RealRoot)
$ErrorActionPreference = 'Stop'
$Root = if ($RealRoot) { $RealRoot } else { Join-Path $env:TEMP ('jaxe-catalog-' + [guid]::NewGuid().ToString('N')) }
$Bin = "$Root\bin"
$script:notice = ''; $script:gameOpen = $false; $script:release = $null; $script:checks = 0
function Get-Process { if ($script:gameOpen) { 'jaxe' } }
$script:answer = 'Yes'
function Show-Msg($text) { $script:notice = $text; $script:answer }
function Show-Toast($text) { $script:notice = $text }
function TL($key, $en) { $en }
. "$PSScriptRoot\..\release\launcher\mod-catalog.ps1"
function Invoke-Background([scriptblock]$work, [object[]]$workArgs, [int]$limitS) {
    if ($work -eq $AddonCheck -and !$Real) { $script:checks++; return $script:release }
    & $work @workArgs
}
function Assert($ok, $case) { if (!$ok) { throw "FAIL $case ($script:notice)" }; "PASS $case" }
function Write-Fixture($file, $text) { [void][IO.Directory]::CreateDirectory((Split-Path $file)); [IO.File]::WriteAllText($file, $text) }
function New-Release($tag, $files) {
    $src = "$Root\src-$tag"; foreach ($f in $files.Keys) { Write-Fixture "$src\$f" $files[$f] }
    Add-Type -AssemblyName System.IO.Compression.FileSystem, System.IO.Compression
    $zip = "$Root\$tag.zip"; $z = [IO.Compression.ZipFile]::Open($zip, 'Create')
    foreach ($f in $files.Keys) { [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z, "$src\$f", $f.Replace('\', '/')) }
    $z.Dispose()
    [pscustomobject]@{ Tag = $tag; Name = "$tag.zip"; Url = ([Uri]$zip).AbsoluteUri; Sha = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower(); Mb = 0 }
}
$s = @{ Mods = 'On'; ModMenu = 'On'; Multiplayer = 'Off'; AddAutoUpdate = 'Off' }
foreach ($k in $ModCatalog.Keys) { $s[$k] = 'Off' }
try {
    [void][IO.Directory]::CreateDirectory($Bin)
    if ($Real) {
        foreach ($key in $Real) {
            $t = Get-Date; $fail = Install-Addon $key
            Assert (!$fail) "$key download $fail"
            $files = [IO.Directory]::GetFiles("$AddonDir\$key\files", '*', 'AllDirectories')
            Assert (Set-Addon $key $true) "$key on"
            "  $(Get-AddonVersion $key): $($files.Count) files, $([int](($files | Get-Item | Measure-Object Length -Sum).Sum / 1MB)) MB, $([int]((Get-Date) - $t).TotalSeconds) s"
            $files | Where-Object { $_ -match '\.(asi|dll|exe)$' } | ForEach-Object { '    ' + $_.Substring("$AddonDir\$key\files".Length) }
            Assert (!@([IO.Directory]::GetFiles($Bin, '*', 'AllDirectories') | Where-Object { $_ -notlike '*\bin\mods\ViceHook.dll' -and $_ -match '\\(vise[-_][^\\]*\.(asi|dll)|xinput1_4[^\\]*\.dll|ViceHook\.dll)$' })) "$key brings no VISE copy"
            Assert (Set-Addon $key $false) "$key off"
            Assert (!@($files | Where-Object { Test-Path -LiteralPath (Join-Path $Root $_.Substring("$AddonDir\$key\files".Length + 1)) })) "$key leaves nothing behind"
        }
        return
    }
    $dll = "$Root\mods\phonemod-v1.dll"; $ini = "$Root\mods\pandamart.ini"
    Write-Fixture $dll 'by hand'; Write-Fixture "$Root\mods\other.dll" 'player'
    $script:release = New-Release 'contract1' @{ 'pack\2 - The Contractor\scripts\fixture.luau' = 'original' }
    [void](Set-Addons $s $true)
    Assert ($script:checks -eq 0 -and [IO.File]::ReadAllText($dll) -eq 'by hand') 'off: nothing fetched or touched'
    # Fail the verification read after a harmless local ZIP has reached staging.
    $s.AddContractor = 'On'
    $script:denials = 0
    & {
        function Get-FileHash {
            $script:denials++
            throw [IO.IOException]::new('Synthetic security block', 0x800700E1)
        }
        Update-Addon 'AddContractor'
        $script:firstNotice = $script:notice
        [void](Set-Addons $s $true)
        $script:pausedAddonDownloads = @{} # fresh launcher, same folder
        [void](Set-Addons $s $true)
    }
    Assert (!(Get-AddonVersion 'AddContractor') -and !(Get-ChildItem $AddonDir -Filter 'AddContractor.new-*')) 'blocked first install leaves no staged content'
    Assert ($script:denials -eq 1) "no automatic retries after a security block (attempts = $script:denials)"
    Assert ($script:firstNotice -match 'The Contractor' -and $script:firstNotice -match 'contract1.zip' -and $script:firstNotice -notmatch '\.new-') 'block identifies the mod and upstream asset'
    Update-Addon 'AddContractor'
    [void](Set-Addons $s $true)
    Assert ([IO.File]::ReadAllText("$Bin\scripts\fixture.luau") -eq 'original') 'working manual install deploys on Play'
    $script:release = New-Release 'contract2' @{ 'pack\2 - The Contractor\scripts\fixture.luau' = 'new' }
    $s.AddAutoUpdate = 'On'
    [IO.File]::SetLastWriteTimeUtc("$AddonDir\AddContractor\checked.txt", [DateTime]::UtcNow.AddHours(-7))
    & {
        function Get-FileHash {
            $script:denials++
            throw [IO.IOException]::new('Synthetic security removal', 0x800700E2)
        }
        [void](Set-Addons $s $true)
        $script:updateNotice = $script:notice
        [void](Set-Addons $s $true)
    }
    Assert ($script:denials -eq 2 -and $script:updateNotice -match 'contract2.zip') 'blocked automatic update warns once and pauses retries'
    Assert ((Get-AddonVersion 'AddContractor') -eq 'contract1' -and [IO.File]::ReadAllText("$Bin\scripts\fixture.luau") -eq 'original') 'block leaves the installed version intact'
    Update-Addon 'AddContractor'
    Assert ((Get-AddonVersion 'AddContractor') -eq 'contract2' -and !(Test-Path "$AddonDir\AddContractor\jaxe-blocked-download.txt")) 'successful manual update clears the pause'
    $script:release = New-Release 'contract3' @{ 'pack\2 - The Contractor\scripts\fixture.luau' = 'third' }
    [IO.File]::SetLastWriteTimeUtc("$AddonDir\AddContractor\checked.txt", [DateTime]::UtcNow.AddHours(-7))
    $url = $script:release.Url
    $script:release.Url = ([uri]"$Root\missing.zip").AbsoluteUri
    [void](Set-Addons $s $true)
    Assert ((Get-AddonVersion 'AddContractor') -eq 'contract2') 'missing download keeps current mod'
    $script:release.Url = $url
    [void](Set-Addons $s $true)
    Assert ((Get-AddonVersion 'AddContractor') -eq 'contract3') 'ordinary download failure still retries'
    $s.AddAutoUpdate = 'Off'; $s.AddContractor = 'Off'
    $script:release = New-Release 'v1' @{ 'mods\phonemod-v1.dll' = 'one'; 'mods\pandamart.ini' = 'defaults'; 'README.txt' = 'no' }
    $s.AddPandaMart = 'On'; [void](Set-Addons $s $false)
    Assert ([IO.File]::ReadAllText($dll) -eq 'one' -and !(Test-Path "$Root\mods\README.txt")) 'on: installed without VISE'
    Assert ([IO.File]::ReadAllText("$AddonDir\AddPandaMart\yours\mods\phonemod-v1.dll") -eq 'by hand') 'a copy installed by hand is kept aside'
    Start-Sleep 3; [IO.File]::WriteAllText($ini, 'player settings')
    $s.Multiplayer = 'On'; [void](Set-Addons $s $true)
    Assert (!(Test-Path $dll) -and [IO.File]::ReadAllText($ini) -eq 'player settings') 'multiplayer takes the mod out, settings stay'
    $s.Multiplayer = 'Off'; $before = $script:checks
    $script:release = New-Release 'v2' @{ 'mods\phonemod-v2.dll' = 'two'; 'mods\pandamart.ini' = 'new defaults' }
    [void](Set-Addons $s $true)
    Assert ((Test-Path $dll) -and $script:checks -eq $before) 'no automatic update while its toggle is off'
    $script:activeViseVersion = [version]'0.9.8'
    $s.AddAutoUpdate = 'On'; [IO.File]::SetLastWriteTimeUtc("$AddonDir\AddPandaMart\checked.txt", [DateTime]::UtcNow.AddHours(-7))
    [void](Set-Addons $s $true)
    Assert ((Test-Path "$Root\mods\phonemod-v2.dll") -and !(Test-Path $dll) -and [IO.File]::ReadAllText($ini) -eq 'player settings') 'automatic update replaces the old version'
    [void](Set-Addons $s $true)
    Assert ($script:checks -eq $before + 1) 'checked once in six hours'
    $good = $script:release; $script:release = New-Release 'v3' @{ 'mods\phonemod-v3.dll' = 'three' }; $script:release.Sha = '0' * 64
    Update-Addon 'AddPandaMart'
    Assert ((Get-AddonVersion 'AddPandaMart') -eq 'v2' -and $script:notice -match 'checksum') 'a wrong download changes nothing'
    $script:release = New-Release 'v4' @{ 'mods\xinput1_4.dll' = 'loader' }; Update-Addon 'AddPandaMart'
    Assert ((Get-AddonVersion 'AddPandaMart') -eq 'v2') 'a loader inside a mod is refused'
    $script:gameOpen = $true; $script:release = $good; Update-Addon 'AddPandaMart'; $script:gameOpen = $false
    Assert ($script:notice -match 'Close the game') 'no update while the game runs'
    $s.AddEmotes = 'On'; $script:notice = ''; [void](Set-Addons $s $false)
    Assert ($script:notice -match 'VI Emotes: it needs Mod menu') 'a mod that needs VISE says so'
    $s.AddEmotes = 'Off'; $s.AddGarage = 'On'; $script:release = New-Release 'g1' @{ 'ViceGarage.asi' = 'lots'; 'READ ME FIRST.txt' = 'no' }
    [void](Set-Addons $s $true); $garage = "$Bin\plugins\ViceGarage.asi"; $script:answer = 'No'; $s.Multiplayer = 'On'
    Assert ((Test-Path $garage) -and (Set-Addons $s $true) -eq $false -and (Test-Path $garage) -and $script:notice -match 'gone for good') 'no start without the garage unless the player agrees'
    $script:answer = 'Yes'; Assert ((Set-Addons $s $true) -and !(Test-Path $garage)) 'the player agreed'
    $s.AddGarage = 'Off'; $s.Multiplayer = 'Off'
    # A missing local package must never trigger the retired download or the release API.
    $good = New-Release 'p1' @{ 'prone-firing.asi' = 'prone' }
    $ModCatalog.AddProne.Pin = @{ Tag = 'p1'; Packed = $good.Sha }
    $s.AddProne = 'On'; $before = $script:checks
    Update-Addon AddProne
    Assert ($script:checks -eq $before -and $script:notice -match 'AddProne.zip' -and !(Get-AddonVersion AddProne)) 'missing bundled mod explains recovery offline'
    [void][IO.Directory]::CreateDirectory("$Root\preinstalled")
    $packed = "$Root\preinstalled\AddProne.zip"
    Write-Fixture $packed 'damaged'
    Update-Addon AddProne
    Assert ($script:notice -match 'checksum' -and !(Get-AddonVersion AddProne)) 'corrupt bundled mod is rejected'
    [IO.File]::Copy("$Root\p1.zip", $packed, $true)
    Update-Addon AddProne
    Assert ((Get-AddonVersion AddProne) -eq 'p1' -and $script:checks -eq $before) 'manual install uses the verified local package'
    $s.AddAutoUpdate = 'On'
    [IO.File]::SetLastWriteTimeUtc("$AddonDir\AddProne\checked.txt", [DateTime]::UtcNow.AddHours(-7))
    [IO.File]::Delete($packed)
    Update-Addon AddProne
    [void](Set-Addons $s $false)
    Assert ($script:checks -eq $before -and [IO.File]::ReadAllText("$Root\mods\prone-firing.asi") -eq 'prone') 'existing standalone copy survives manual and due automatic checks without VISE or ZIP'
    [void](Set-Addon AddProne $false)
    [IO.Directory]::Move("$AddonDir\AddProne", "$Root\moved")
    [IO.File]::Copy("$Root\p1.zip", $packed)
    [void](Set-Addons $s $false)
    Assert ((Test-Path "$Root\mods\prone-firing.asi") -and $script:checks -eq $before) 'fresh Play installs the bundled mod offline'
    $s.Multiplayer = 'On'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path "$Root\mods\prone-firing.asi")) 'multiplayer removes the bundled mod'
    $s.Multiplayer = 'Off'
    $s.AddLeonida = 'On'
    $lx = "$AddonDir\AddLeonida"
    $lxFiles = @{ 'Leonida-Exchange/runtime/plugins/LeonidaExchange.asi' = 'plugin'
        'Leonida-Exchange/scripts/leonida_exchange.luau' = 'script'
        'Leonida-Exchange/LICENSE' = 'community'
        'Leonida-Exchange/LICENSE-MIT' = 'legacy'
        'Leonida-Exchange/native/Luau-LICENSE.txt' = 'luau'
        'Leonida-Exchange/i18n/licenses/NotoSans-OFL.txt' = 'font'
        'Leonida-Exchange/native/unrelated.dll' = 'ignore' }
    $script:release = New-Release 'v1.4.1' $lxFiles
    Write-Fixture "$lx\version.txt" 'v1.4.1'
    Write-Fixture "$lx\files\bin\plugins\LeonidaExchange.asi" 'plugin'
    Update-Addon AddLeonida
    [void](Set-Addons $s $true)
    $licenses = "$Bin\LeonidaExchange\licenses"
    Assert ((Test-Path "$Bin\plugins\LeonidaExchange.asi") -and (Test-Path "$licenses\LICENSE-MIT") -and
        (Test-Path "$licenses\Luau-LICENSE.txt") -and (Test-Path "$licenses\NotoSans-OFL.txt") -and
        [IO.File]::ReadAllText("$licenses\LICENSE") -eq 'community' -and
        !(Get-ChildItem $lx -Filter unrelated.dll -Recurse)) 'same-tag update restores only the Leonida notices alongside the plugin'
    $s.AddLeonida = 'Off'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path "$licenses\LICENSE") -and (Test-Path "$lx\files\bin\LeonidaExchange\licenses\LICENSE")) 'disabled Leonida keeps cached notices'
    [IO.Directory]::Move($lx, "$Root\old-leonida")
    $s.AddLeonida = 'On'
    [void](Set-Addons $s $true)
    Assert ((Test-Path "$licenses\LICENSE") -and (Test-Path "$Bin\plugins\LeonidaExchange.asi")) 'fresh Leonida install deploys notices and plugin'
    $script:release = New-Release 'v1.4.2' @{ 'Leonida-Exchange/LICENSE' = 'only a license' }
    Update-Addon AddLeonida
    Assert ((Get-AddonVersion AddLeonida) -eq 'v1.4.1' -and (Test-Path "$Bin\plugins\LeonidaExchange.asi")) 'notices alone cannot replace a working mod'
    $s.AddLeonida = 'Off'
    # Upgrades may keep both the previous setting and installed files. Never contact an author in this test.
    $s.AddSpotify = 'On'; $s.AddAutoUpdate = 'On'; $script:notice = ''; $before = $script:checks
    Assert (!$ModCatalog.Contains('AddSpotify')) 'the retired radio has no install or update entry'
    $old = "$AddonDir\AddSpotify"
    $live = "$Bin\mods"
    Write-Fixture "$old\version.txt" 'v1.9.3'
    $programs = 'zSpotifyRadioTrial.dll','SpotifySpatialAudio.exe','SpotifyRadioMetadata.exe','RadioControlPanel.exe','ViceHook.dll'
    foreach ($program in $programs) {
        Write-Fixture "$old\files\bin\mods\$program" 'managed'
        [IO.Directory]::CreateDirectory($live) | Out-Null
        [IO.File]::Copy("$old\files\bin\mods\$program", "$live\$program")
    }
    Write-Fixture "$old\files\bin\mods\SpotifyRadio.ini" 'my settings'
    Write-Fixture "$live\SpotifyRadio.ini" 'my settings'
    Write-Fixture "$old\files\bin\mods\unrelated.dll" 'other'
    Write-Fixture "$live\unrelated.dll" 'other'
    $lock = [IO.File]::Open("$live\zSpotifyRadioTrial.dll", 'Open', 'Read', 'None')
    try {
        Assert ((Set-Addons $s $false) -eq $false -and $script:notice -match 'Spotify') 'a locked managed radio stops Play with a warning'
    } finally { $lock.Dispose() }
    Assert ((Set-Addons $s $false) -and !@($programs | Where-Object { Test-Path -LiteralPath "$live\$_" })) 'Play removes only matching managed radio programs'
    Assert ((Test-Path "$live\SpotifyRadio.ini") -and (Test-Path "$live\unrelated.dll")) 'keep settings and unrelated files'
    Write-Fixture "$live\ViceHook.dll" 'my copy'
    [IO.File]::SetLastWriteTimeUtc("$live\ViceHook.dll", [IO.File]::GetLastWriteTimeUtc("$old\files\bin\mods\ViceHook.dll"))
    Assert ((Set-Addons $s $false) -and [IO.File]::ReadAllText("$live\ViceHook.dll") -eq 'my copy') 'preserve a replacement even with identical size and timestamp'
    Update-Addon 'AddSpotify'
    Assert ((Install-Addon 'AddSpotify') -and !(Set-Addon 'AddSpotify' $true)) 'stale install and deployment requests are rejected'
    Assert (!(Test-Path "$live\zSpotifyRadioTrial.dll") -and $script:checks -eq $before) 'saved On and automatic updates cannot restore the retired radio'
    $s.AddAutoUpdate = 'Off'
    $s._Bench = '1'; [void](Set-Addons $s $false)
    Assert (!(Test-Path "$Root\mods\phonemod-v2.dll") -and (Test-Path "$Root\mods\other.dll")) 'benchmark runs without them, own mods stay'
    $s.Remove('_Bench')
    $s.AddAutoUpdate = 'Off'
    $s.AddPandaMart = 'On'
    $script:release = New-Release 'v8' @{
        'plugins\phonemod.asi' = 'plugin'
        'plugins\pandamart.ini' = 'defaults'
        'plugins\catalog\buildings\1.png' = 'picture'
        'README.txt' = 'skip'
    }
    $s.AddAutoUpdate = 'On'
    [IO.File]::SetLastWriteTimeUtc("$AddonDir\AddPandaMart\checked.txt", [DateTime]::UtcNow.AddHours(-7))
    [void](Set-Addons $s $false)
    Assert ((Get-AddonVersion 'AddPandaMart') -eq 'v2') 'no automatic switch away from a working legacy mod without VISE'
    $s.AddAutoUpdate = 'Off'
    Update-Addon 'AddPandaMart'
    Assert ((Get-AddonVersion 'AddPandaMart') -eq 'v8') 'PandaMart v8 installs from plugins'
    $plugin = "$Bin\plugins\phonemod.asi"
    $script:activeViseVersion = [version]'0.9.7'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path $plugin) -and $script:notice -match '0.9.8') 'old VISE leaves PandaMart out'
    $script:activeViseVersion = [version]'0.9.10'
    [void](Set-Addons $s $false)
    Assert (!(Test-Path $plugin)) 'cached manifest cannot enable a disabled loader'
    $s.Mods = 'Off'
    [void](Set-Addons $s $true)
    Assert ((Test-Path $plugin) -and (Test-Path "$Bin\plugins\catalog\buildings\1.png") -and
        [IO.File]::ReadAllText("$Bin\plugins\pandamart.ini") -eq 'player settings') 'plugin layout uses VISE and keeps settings'
    $s.Multiplayer = 'On'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path $plugin) -and !(Test-Path "$Bin\plugins\catalog\buildings\1.png")) 'multiplayer removes the plugin and catalog'
    $s.Multiplayer = 'Off'
    Write-Fixture "$Root\mods\phonemod-v7.dll" 'manual'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path $plugin) -and (Test-Path "$Root\mods\phonemod-v7.dll")) 'never load both versions or erase a manual copy'
    $script:release = New-Release 'v9' @{ 'plugins\phonemod.asi' = 'incomplete' }
    Update-Addon 'AddPandaMart'
    Assert ((Get-AddonVersion 'AddPandaMart') -eq 'v8' -and $script:notice -match 'complete') 'incomplete plugin leaves the good package intact'
    $s.AddPandaMart = 'Off'
    $s.AddHustling = 'On'
    $script:release = New-Release '1.7.1' @{
        'VICEHUSTLING-1.7.1\bin\plugins\drug-inv.asi' = 'asi'
        'VICEHUSTLING-1.7.1\bin\scripts\drug_dealer.luau' = 'script'
    }
    [void](Set-Addons $s $true)
    Assert (!(Test-Path "$Bin\plugins\drug-inv.asi") -and $script:notice -match 'vise-luau') 'Vice Hustling requires the Luau bridge'
    $script:activeViseLuau = $true
    $script:activeViseVersion = [version]'0.4.0'
    [void](Set-Addons $s $true)
    Assert (!(Test-Path "$Bin\plugins\drug-inv.asi") -and $script:notice -match '0.5.0') 'old VISE cannot load the current scripts'
    $script:activeViseVersion = [version]'0.9.10'
    [void](Set-Addons $s $true)
    Assert ((Test-Path "$Bin\plugins\drug-inv.asi") -and (Test-Path "$Bin\scripts\drug_dealer.luau")) 'Vice Hustling deploys both parts'
    Assert ($script:deployedModVersions -contains 'Vice Hustling 1.7.1') 'record only successfully deployed mod versions'
    $s.Multiplayer = 'On'
    [void](Set-Addons $s $true)
    Assert (!$script:deployedModVersions -and !(Test-Path "$Bin\plugins\drug-inv.asi")) 'clear deployed versions for multiplayer'
    $s.Multiplayer = 'Off'
    $script:release = New-Release 'h2' @{ 'VICEHUSTLING-2\bin\plugins\drug-inv.asi' = 'alone' }
    Update-Addon 'AddHustling'
    Assert ((Get-AddonVersion 'AddHustling') -eq '1.7.1' -and $script:notice -match 'both') 'refuse a plugin without scripts'
} finally {
    if (!$RealRoot -and [IO.Path]::GetFileName($Root) -match '^jaxe-catalog-[a-f0-9]{32}$') { Remove-Item -LiteralPath $Root -Recurse -Force -ErrorAction SilentlyContinue }
}
