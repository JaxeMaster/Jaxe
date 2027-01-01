# Community mods are off by default. Prone Firing uses the bundled archive. Other mods are fetched
# from each author's own GitHub release, checked against the SHA-256 GitHub lists for the file, and kept in
# addons\<key>\files. Its files are in mods\ or bin\ only while its toggle is on. Multiplayer takes them all out.
#   Vise: 'Needed' (Mod menu must be on), 'Optional', or '' (loads by itself from the mods folder).
#   Map: which files of the zip are installed, and where. Copies of VISE inside a mod's zip are never installed.
#   Made: scripts the mod writes itself in play. They go with it.
#   Pin: bundled only. No online lookup, even for an automatic update or reinstall.
#   Loses: what a save made without the mod loses for good. Play asks before it leaves the mod out.
$ModCatalog = [ordered]@{
    AddProne       = @{ Name = 'Prone Firing'; Vise = ''; Map = @(
        ,@('^(prone-firing\.asi)$', 'mods/$1'))
        Pin = @{ Tag = 'v1.0.1'; Packed = 'b56308fc8ab9300ffd8663325ff6b0b0f85e2dcfbc77b383ddfccf621586662c' } }
    AddEmotes      = @{ Name = 'VI Emotes'; Repo = 'skicarver522/VI-Emotes'; Asset = '^VI-Emotes-v[\d.]+\.zip$'; Vise = 'Needed'; Map = @(
        ,@('^(plugins|scripts)/(.+)$', 'bin/$1/$2')) }
    AddContractor  = @{ Name = 'The Contractor'; Repo = 'ZazaTsar/the-contractor'; Asset = '^The-Contractor-by-ZazaTsar-.+\.zip$'; Pre = $true; Vise = 'Needed'; Map = @(
        ,@('^[^/]+/2 - The Contractor/(plugins|scripts)/(.+)$', 'bin/$1/$2')) }
    AddProtagonist = @{ Name = 'Protagonist Swap'; Repo = 'Sweet-Victory/protagonist-swap-mod'; Asset = '^protagonist-swap\.dll$'; Vise = ''; Map = @(
        ,@('^(protagonist-swap\.dll)$', 'mods/$1')) }
    AddLeonida     = @{ Name = 'Leonida Exchange'; Repo = 'Geovannisz/leonida-exchange'; Asset = '^Leonida-Exchange-[\d.]+-win64\.zip$'; Vise = 'Needed'; Map = @(
        @('^Leonida-Exchange/(LICENSE(?:-MIT)?)$', 'bin/LeonidaExchange/licenses/$1'),
        @('^Leonida-Exchange/(?:native|runtime|i18n/licenses)/([A-Za-z0-9_-]+-(?:LICENSE|OFL)\.txt)$', 'bin/LeonidaExchange/licenses/$1'),
        @('^Leonida-Exchange/runtime/plugins/(LeonidaExchange\.asi)$', 'bin/plugins/$1'),
        @('^Leonida-Exchange/scripts/(leonida_exchange\.luau)$', 'bin/LeonidaExchange/$1'),
        @('^Leonida-Exchange/scripts/lib/(lx_[^/]+\.(luau|wav))$', 'bin/LeonidaExchange/lib/$1'),
        @('^Leonida-Exchange/scripts/leonida_exchange/(icon\.png)$', 'bin/scripts/leonida_exchange/$1')) }
    AddPandaMart   = @{ Name = 'PandaMart'; Repo = 'Leering/PandaMart'; Asset = '^PandaMart-v[\d.]+\.zip$'; Vise = 'Optional'; Map = @(
        @('^mods/(.+)$', 'mods/$1'),
        @('^plugins/(phonemod\.asi|pandamart\.ini|catalog/.+)$', 'bin/plugins/$1')) }
    AddHustling    = @{ Name = 'Vice Hustling'; Repo = 'Sylvester404/VICEHUSTLING'; Asset = '^VICEHUSTLING-[\d.]+\.zip$'; Vise = 'Needed'; Map = @(
        ,@('^[^/]+/bin/(plugins|scripts)/(.+)$', 'bin/$1/$2')) }
    AddGarage      = @{ Name = 'ViceGarage'; Repo = 'vicegarage/vicegarage'; Asset = '^ViceGarage-Suite\.zip$'; Vise = 'Needed'; Loses = 'the cars and boats you keep in its lots and marinas'; Map = @(
        ,@('^(ViceGarage\w*\.asi)$', 'bin/plugins/$1')) }
    AddViceNet     = @{ Name = 'ViceNet'; Repo = 'trevaun23/ViceNET'; Asset = '^ViceNet-[\d.]+-vise\.zip$'; Vise = 'Needed'; Made = @('vicenet_ui.luau', 'vicenet_apps.luau'); Map = @(
        ,@('^[^/]+/bin/(plugins|scripts)/(.+)$', 'bin/$1/$2')) }
}
$AddonDir = Join-Path $Root 'addons'
$AddonCheckHours = 6
$script:pausedAddonDownloads = @{}

# In the background: the newest release's file. The Contractor has pre-releases only (Pre).
$AddonCheck = {
    param($Repo, $Asset, $Pre)
    $ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $all = Invoke-RestMethod "https://api.github.com/repos/$Repo/releases?per_page=10" -Headers @{ 'User-Agent' = 'jaxe-launcher' } -TimeoutSec 15
        foreach ($r in $all) {
            if ($r.draft -or ($r.prerelease -and !$Pre)) { continue }
            foreach ($a in $r.assets) {
                if ($a.name -match $Asset -and "$($a.digest)" -match '^sha256:([0-9a-f]{64})$') {
                    return [pscustomobject]@{ Tag = [string]$r.tag_name; Name = $a.name; Url = $a.browser_download_url; Sha = $Matches[1]; Mb = [int]($a.size / 1MB) }
                }
            }
        }
        [pscustomobject]@{ Why = 'its release has no file Jaxe can check' }
    } catch { [pscustomobject]@{ Why = $_.Exception.Message } }
}
# In the background: that file, checked, with only the mapped files unpacked into $New\files.
$AddonFetch = {
    param($Url, $Sha, $Name, $Map, $New)
    $ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue'
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        [void][IO.Directory]::CreateDirectory("$New\files")
        $file = "$New\download"
        $web = New-Object Net.WebClient; $web.Headers.Add('User-Agent', 'jaxe-launcher')
        try { $web.DownloadFile($Url, $file) } finally { $web.Dispose() }
        # Windows PowerShell wraps OpenRead errors in a generic Get-FileHash read error.
        $stream = [IO.File]::OpenRead($file)
        try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
        finally { $stream.Dispose() }
        if ($hash -ne $Sha) { throw 'the download does not match its checksum' }
        $place = {
            param($entry)
            foreach ($m in $Map) {
                if ($entry -notmatch $m[0]) { continue }
                $to = $entry -replace $m[0], $m[1]
                $parts = $to -split '/'
                if ($to -match '[\\:*?"<>|]' -or $parts -contains '..' -or $parts -contains '.' -or $parts -contains '' -or
                    $to -notmatch '^(mods/|bin/(mods|plugins|scripts|LeonidaExchange)/)' -or $to -ne 'bin/mods/ViceHook.dll' -and $parts[-1] -match '^(vise[-_].*\.(asi|dll)|xinput1_4.*\.dll|ViceHook\.dll)$') { throw "unexpected file $entry" }
                $path = Join-Path "$New\files" ($to -replace '/', '\')
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
                return $path
            }
        }
        $count = 0
        if ($Name -match '\.zip$') {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [IO.Compression.ZipFile]::OpenRead($file)
            try {
                foreach ($e in $zip.Entries) {
                    if (!$e.Name) { continue }
                    $path = & $place $e.FullName
                    if ($path) { [IO.Compression.ZipFileExtensions]::ExtractToFile($e, $path); $count++ }
                }
            } finally { $zip.Dispose() }
            [IO.File]::Delete($file)
        } else {
            $path = & $place $Name
            if ($path) { [IO.File]::Move($file, $path); $count++ }
        }
        if (!$count) { throw 'the mod is packed differently now: it needs a Jaxe update' }
        [pscustomobject]@{ Files = $count }
    } catch {
        $errorDetail = $_.Exception.GetBaseException()
        # HRESULT_FROM_WIN32(ERROR_VIRUS_INFECTED / ERROR_VIRUS_DELETED).
        [pscustomobject]@{ Why = $errorDetail.Message; Blocked = $errorDetail.HResult -in 0x800700E1,0x800700E2 }
    }
}

function Get-AddonVersion($key) {
    if (![IO.Directory]::Exists("$AddonDir\$key\files")) { return '' }
    "$(Get-Content -LiteralPath "$AddonDir\$key\version.txt" -Raw -ErrorAction SilentlyContinue)".Trim()
}
function Test-AddonGameOpen { [bool](Get-Process jaxe, jaxe-rx6000 -ErrorAction SilentlyContinue) }
# A file is still the installed one while size and time match (hashing 1.7 GB at every Play would take seconds).
function Test-SameAddonFile($a, $b) {
    $x = [IO.FileInfo]::new($a); $y = [IO.FileInfo]::new($b)
    $x.Exists -and $y.Exists -and $x.Length -eq $y.Length -and [math]::Abs(($x.LastWriteTimeUtc - $y.LastWriteTimeUtc).TotalSeconds) -le 2
}
# Puts one mod's files in place, or takes out those that are still as installed. Settings the player changed stay. A
# different copy of a program file that was there already (installed by hand) is moved to addons\<key>\yours.
function Set-Addon($key, $on) {
    if (!$ModCatalog.Contains($key)) { return $false }
    $from = "$AddonDir\$key\files"
    if (![IO.Directory]::Exists($from)) { return !$on }
    $ok = $true
    foreach ($f in [IO.Directory]::GetFiles($from, '*', 'AllDirectories')) {
        $rel = $f.Substring($from.Length + 1)
        $to = Join-Path $Root $rel
        try {
            $same = Test-SameAddonFile $f $to
            if (!$on) { if ($same) { [IO.File]::Delete($to) }; continue }
            if ($same) { continue }
            $settings = $f -match '\.(ini|cfg|json|txt)$'
            if ([IO.File]::Exists($to)) {
                if ($settings) { continue }
                $keep = "$AddonDir\$key\yours\$rel"
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($keep))
                if ([IO.File]::Exists($keep)) { $keep += '.' + [guid]::NewGuid().ToString('N') }
                [IO.File]::Move($to, $keep)
            }
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($to))
            # Big files are linked, not stored twice. A copy where the drive has no links.
            if (!$settings -and [IO.FileInfo]::new($f).Length -gt 1MB) {
                try { [void](New-Item -ItemType HardLink -Path $to -Value $f -ErrorAction Stop); continue } catch { }
            }
            [IO.File]::Copy($f, $to)
        } catch { $ok = $false }
    }
    if (!$on) {
        foreach ($m in $ModCatalog[$key].Made) { try { [IO.File]::Delete("$Bin\scripts\$m") } catch { $ok = $false } }
    }
    $ok
}
# Returns '' on success, a security warning object on a block, or the ordinary failure text.
function Install-Addon($key) {
    $m = $ModCatalog[$key]
    if (!$m) { return 'Unknown community mod' }
    $dir = "$AddonDir\$key"; $have = Get-AddonVersion $key
    if ($m.Pin) {
        if ($have) { return '' }
        $packed = "$Root\preinstalled\$key.zip"
        if (![IO.File]::Exists($packed)) {
            $text = 'Restore preinstalled\{0}.zip from the complete Jaxe release ZIP'
            if (!$NoGui) { $text = TL 'msg.restoreBundledMod' $text }
            return $text -f $key
        }
        $r = [pscustomobject]@{ Tag = $m.Pin.Tag; Name = "$key.zip"; Url = $packed; Sha = $m.Pin.Packed }
    } else {
        $r = Invoke-Background $AddonCheck @($m.Repo, $m.Asset, [bool]$m.Pre) 25
        if (!$r) { return 'GitHub did not answer in time' }
        if ($r.Why) { return $r.Why }
    }
    # Reinstall the same release once if an older launcher omitted the notices.
    $missingLicense = $key -eq 'AddLeonida' -and ![IO.File]::Exists("$dir\files\bin\LeonidaExchange\licenses\LICENSE")
    if ($have -ne $r.Tag -or $missingLicense) {
        $new = "$AddonDir\$key.new-$([guid]::NewGuid().ToString('N'))"
        try {
            $x = Invoke-Background $AddonFetch @($r.Url, $r.Sha, $r.Name, $m.Map, $new) 3600
            if (!$x) { return 'the download did not finish' }
            if ($x.Blocked) {
                # Play must not keep fetching the same blocked download, even after restart.
                $script:pausedAddonDownloads[$key] = $true
                try {
                    [void][IO.Directory]::CreateDirectory($dir)
                    [IO.File]::WriteAllText("$dir\jaxe-blocked-download.txt", $r.Name)
                } catch { Write-Verbose $_ }
                $text = 'Windows blocked {0} ({1}). Automatic downloads for this mod are paused. Keep protection on and check your antivirus history.'
                if (!$NoGui) { $text = TL 'msg.addonBlocked' $text }
                return [pscustomobject]@{ Blocked = $true; Why = $text -f $m.Name, $r.Name }
            }
            if ($x.Why) { return $x.Why }
            # Check the whole layout before removing a working installation.
            $files = "$new\files"
            if ($key -eq 'AddLeonida' -and (
                ![IO.File]::Exists("$files\bin\plugins\LeonidaExchange.asi") -or
                ![IO.File]::Exists("$files\bin\LeonidaExchange\leonida_exchange.luau") -or
                ![IO.File]::Exists("$files\bin\LeonidaExchange\licenses\LICENSE"))) {
                return 'expected the Leonida Exchange plugin, script and license'
            }
            if ($key -eq 'AddPandaMart' -and [IO.Directory]::Exists("$files\bin\plugins")) {
                if ([IO.Directory]::Exists("$files\mods") -or
                    ![IO.File]::Exists("$files\bin\plugins\phonemod.asi") -or
                    ![IO.File]::Exists("$files\bin\plugins\pandamart.ini") -or
                    ![IO.Directory]::Exists("$files\bin\plugins\catalog")) { return 'expected the complete PandaMart plugin package' }
            }
            if ($key -eq 'AddHustling' -and (![IO.File]::Exists("$files\bin\plugins\drug-inv.asi") -or
                ![IO.File]::Exists("$files\bin\scripts\drug_dealer.luau"))) { return 'expected both the Vice Hustling plugin and scripts' }
            if (Test-AddonGameOpen) { return 'the game is running' }
            if ($have -and !(Set-Addon $key $false)) { return 'its old files are in use' }
            [void][IO.Directory]::CreateDirectory($dir)
            $old = "$new.old"
            if ([IO.Directory]::Exists("$dir\files")) { [IO.Directory]::Move("$dir\files", $old) }
            try { [IO.Directory]::Move("$new\files", "$dir\files") }
            catch { if ([IO.Directory]::Exists($old)) { [IO.Directory]::Move($old, "$dir\files") }; throw }
            [IO.File]::WriteAllText("$dir\version.txt", $r.Tag)
            $script:pausedAddonDownloads.Remove($key)
            try { [IO.File]::Delete("$dir\jaxe-blocked-download.txt") } catch { Write-Verbose $_ }
            if ([IO.Directory]::Exists($old)) { Remove-Item -LiteralPath $old -Recurse -Force -ErrorAction SilentlyContinue }
        } catch { return $_.Exception.GetBaseException().Message }
        finally { if ([IO.Directory]::Exists($new)) { Remove-Item -LiteralPath $new -Recurse -Force -ErrorAction SilentlyContinue } }
    }
    try { [IO.File]::WriteAllText("$dir\checked.txt", [DateTime]::UtcNow.ToString('o')) } catch { }
    ''
}
function Test-AddonIn($key) {
    $from = "$AddonDir\$key\files"
    if (![IO.Directory]::Exists($from)) { return $false }
    foreach ($f in [IO.Directory]::GetFiles($from, '*', 'AllDirectories')) { if (Test-SameAddonFile $f (Join-Path $Root $f.Substring($from.Length + 1))) { return $true } }
    $false
}
# Why a mod whose toggle is on stays out of this start, or ''.
function Get-AddonBlock($key, $s, $viseIn, [switch]$Deploy) {
    if ($s.Multiplayer -eq 'On') { return 'multiplayer is on' }
    if ($s.Contains('_Bench')) { return 'benchmark' }
    # Pre-v8 PandaMart loads from mods. Recheck the layout after automatic updates.
    $phone = $key -eq 'AddPandaMart' -and [IO.File]::Exists("$AddonDir\$key\files\bin\plugins\phonemod.asi")
    if ($phone -or $key -eq 'AddHustling') {
        $minimum = if ($phone) { '0.9.8' } else { '0.5.0' }
        if (!$viseIn) { return "it needs Mod menu (VISE $minimum or newer) on" }
        if ($Deploy) {
            if (!$script:activeViseVersion -or $script:activeViseVersion -lt [version]$minimum) {
                $reason = 'VISE {0} or newer required. Use Tools > Update VISE.'
                if ($script:i18n) { $reason = TL 'msg.viseMinimum' $reason }
                return ($reason -f $minimum).TrimEnd('.')
            }
            if ($phone) {
                foreach ($dir in "$Root\mods","$Bin\mods") {
                    if (Get-ChildItem -LiteralPath $dir -File -Force -Filter 'phonemod*' -ErrorAction SilentlyContinue |
                        Where-Object { $_.Extension -in '.dll','.asi' }) { return 'move the old phonemod DLL or ASI out of the mods folder first' }
                }
            } elseif (!$script:activeViseLuau) { return 'vise-luau.asi is missing. Update VISE' }
        }
        return ''
    }
    if ($key -eq 'AddPandaMart' -and $viseIn -and !(Get-AddonVersion $key)) { return '' }
    if ($ModCatalog[$key].Vise -eq 'Needed' -and !$viseIn) { return 'it needs Mod menu (VISE) on' }
    if ($ModCatalog[$key].Vise -ne 'Needed' -and $s.Mods -eq 'Off') { return 'it needs Mods (mods folder) on' }
    ''
}
# Upgrades keep the old cache. Deactivate only programs that still match Jaxe's copies.
# Keep the user's INI, backups and manually replaced files, including a different ViceHook.
function Remove-RetiredRadio {
    $from = "$AddonDir\AddSpotify\files\bin\mods"
    if (![IO.Directory]::Exists($from)) { return $true }
    try {
        foreach ($name in 'zSpotifyRadioTrial.dll','SpotifySpatialAudio.exe','SpotifyRadioMetadata.exe','RadioControlPanel.exe','ViceHook.dll') {
            $saved = "$from\$name"
            $live = "$Bin\mods\$name"
            if (![IO.File]::Exists($live) -or ![IO.File]::Exists($saved)) { continue }
            $hash = (Get-FileHash -LiteralPath $saved -Algorithm SHA256 -ErrorAction Stop).Hash
            if ($hash -and $hash -eq (Get-FileHash -LiteralPath $live -Algorithm SHA256 -ErrorAction Stop).Hash) {
                [IO.File]::Delete($live)
            }
        }
        return $true
    } catch { return $false }
}
# Before the game starts: every mod in or out. $viseIn: VISE's files are in place for this start.
# $false: the player chose not to start without a mod their save needs.
function Set-Addons($s, $viseIn) {
    $script:deployedModVersions = @()
    if (!(Remove-RetiredRadio)) {
        $text = 'Could not remove the previous Spotify Radio files. Close programs using the Jaxe folder and try again.'
        if ($script:i18n) { $text = TL 'msg.retiredRadioBusy' $text }
        Show-Msg $text 'OK' 'Warning' | Out-Null
        return $false
    }
    $said = @()
    foreach ($key in $ModCatalog.Keys) {
        $m = $ModCatalog[$key]
        if (!$m.Loses -or !(Test-AddonIn $key)) { continue }
        $why = if ($s[$key] -eq 'On') { Get-AddonBlock $key $s $viseIn } else { 'it is turned off' }
        if ($why -and (Show-Msg "$($m.Name) stays out of this start: $why.`n`nIf the game saves without it, $($m.Loses) are gone for good. Move them out first, or back up your saves (Tools > Save Profiles).`n`nStart without it?" 'YesNo' 'Warning') -ne 'Yes') { return $false }
    }
    foreach ($key in $ModCatalog.Keys) {
        $name = $ModCatalog[$key].Name
        $why = if ($s[$key] -eq 'On') { Get-AddonBlock $key $s $viseIn } else { 'off' }
        if ($why) {
            if (!(Set-Addon $key $false)) {
                if ($key -in 'AddPandaMart','AddHustling') {
                    Show-Msg "Could not remove $name. Close programs using its files and retry before playing." | Out-Null
                    return $false
                }
                $said += "$name could not be taken out: close programs that use the Jaxe folder."
            }
            elseif (!$ModCatalog[$key].Pin -and $why -notin 'off', 'multiplayer is on', 'benchmark') { $said += "${name}: $why." }
            continue
        }
        $have = Get-AddonVersion $key
        $stamp = [IO.FileInfo]::new("$AddonDir\$key\checked.txt")
        $due = !$stamp.Exists -or ([DateTime]::UtcNow - $stamp.LastWriteTimeUtc).TotalHours -ge $AddonCheckHours
        $download = !$have -or (!$ModCatalog[$key].Pin -and $s.AddAutoUpdate -eq 'On' -and $due)
        # Keep a working legacy install when an automatic upgrade would require an unavailable loader.
        if ($key -eq 'AddPandaMart' -and $have -and (!$viseIn -or $script:activeViseVersion -lt [version]'0.9.8')) {
            $download = $false
        }
        if ($download -and ($script:pausedAddonDownloads[$key] -or [IO.File]::Exists("$AddonDir\$key\jaxe-blocked-download.txt"))) {
            if (!$have) { continue }
            $download = $false
        }
        if ($download) {
            $fail = Install-Addon $key
            Update-AddonButton $key
            if ($script:closing) { return $false }
            if ($fail.Blocked) {
                Show-Msg $fail.Why 'OK' 'Warning' | Out-Null
                if (!$have) { continue }
            }
            # A missing optional bundle must not interrupt each Play. Install explains recovery.
            if ($fail -and !$have -and $ModCatalog[$key].Pin) { continue }
            if ($fail -and !$have) { $said += "$name could not be installed: $fail."; continue }
        }
        if ($key -in 'AddPandaMart','AddHustling') {
            $why = Get-AddonBlock $key $s $viseIn -Deploy
            if ($why) {
                if (!(Set-Addon $key $false)) { Show-Msg "Close programs using $name and try again." | Out-Null; return $false }
                $said += "$($name): $why."
                continue
            }
            if ($key -eq 'AddPandaMart' -and [IO.File]::Exists("$AddonDir\$key\files\bin\plugins\phonemod.asi")) {
                try {
                    [void][IO.Directory]::CreateDirectory("$Bin\plugins")
                    foreach ($ini in 'pandamart.ini','phonemod.ini') {
                        if ([IO.File]::Exists("$Root\mods\$ini") -and ![IO.File]::Exists("$Bin\plugins\$ini")) {
                            [IO.File]::Copy("$Root\mods\$ini", "$Bin\plugins\$ini")
                        }
                    }
                } catch { Show-Msg 'Could not migrate PandaMart settings. Check the plugins folder.' | Out-Null; return $false }
            }
        }
        if (!(Set-Addon $key $true)) {
            if ($key -in 'AddPandaMart','AddHustling') {
                Show-Msg "Could not finish installing $name. Close programs using its files and retry before playing." | Out-Null
                return $false
            }
            $said += "$name could not be put in place: close programs that use the Jaxe folder."
        } elseif ($key -in 'AddPandaMart','AddHustling') {
            # Save Logs can identify the deployed package without copying arbitrary tag text.
            $version = Get-AddonVersion $key
            if ($version -match '\Av?[0-9]{1,6}(\.[0-9]{1,6}){0,3}\z') { $script:deployedModVersions += "$name $version" }
        }
    }
    if ($said) { Show-Msg ("These mods are not in this start:`n`n" + ($said -join "`n")) 'OK' 'Warning' | Out-Null }
    $true
}
# The row's button, and turning a mod on for the first time.
function Update-Addon($key) {
    if (!$ModCatalog.Contains($key)) { return }
    $name = $ModCatalog[$key].Name
    if (Test-AddonGameOpen) { Show-Msg "Close the game first, then update $name." 'OK' 'Warning' | Out-Null; return }
    $had = Get-AddonVersion $key
    if ($had -and $ModCatalog[$key].Pin) { return }
    if (!$ModCatalog[$key].Pin) {
        Show-Toast "$name`: looking for the newest release. A large mod can take a few minutes."
    }
    $fail = Install-Addon $key
    if ($script:closing) { return }
    Update-AddonButton $key
    $now = Get-AddonVersion $key
    if ($fail.Blocked) { Show-Msg $fail.Why 'OK' 'Warning' | Out-Null; return }
    if ($fail) { Show-Msg "$name could not be $(if ($had) { 'updated' } else { 'installed' }): $fail." 'OK' 'Warning' | Out-Null; return }
    $text = if ($had -eq $now) { "$name $now is the newest." } else { "$name $now is installed." }
    if ($s[$key] -ne 'On') { $text += ' Turn it on to use it.' }
    elseif ($why = Get-AddonBlock $key $s ($s.ModMenu -eq 'On')) { $text += " It stays out of the game for now: $why." }
    Show-Toast $text
}
function Remove-Addon($key) {
    $mod = $ModCatalog[$key]
    if (!$mod -or !(Get-AddonVersion $key)) { return }
    $prompt = (TL 'msg.deleteAddon' 'Turn off {0} and delete its installed files?') -f $mod.Name
    if ($mod.Loses) { $prompt += "`n`nSaving without this mod permanently removes $($mod.Loses). Back up your saves first." }
    if (Test-AddonGameOpen) { Show-Msg (TL 'msg.closeModGame' 'Close the game first.') | Out-Null; return }
    if ((Show-Msg $prompt 'YesNo' 'Warning' -DefaultNo) -ne 'Yes') { return }
    if (Test-AddonGameOpen) { return }
    try {
        $ErrorActionPreference = 'Stop'
        Set-FixSetting $key 'Off'
        if (!(Set-Addon $key $false)) { throw "Could not remove all files for $($mod.Name). Close programs using them and retry." }
        # Keep the original manual install under yours and the bundled offline installer.
        $dir = "$AddonDir\$key"
        Add-Type -AssemblyName Microsoft.VisualBasic
        [Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory("$dir\files",'OnlyErrorDialogs','SendToRecycleBin','ThrowException')
        [IO.File]::Delete("$dir\version.txt")
        [IO.File]::Delete("$dir\checked.txt")
    } catch { Show-Msg $_.Exception.GetBaseException().Message 'OK' 'Warning' | Out-Null }
    Update-AddonButton $key
}
function Update-AddonButton($key) {
    $b = $script:addonButtons[$key]
    if (!$b) { return }
    $have = Get-AddonVersion $key
    $script:deleteButtons[$key].Visibility = if ($have) { "Visible" } else { "Collapsed" }
    if ($ModCatalog[$key].Pin) {
        $b.Visibility = if ($have) { 'Collapsed' } else { 'Visible' }
        $b.Label.Text = TL 'btn.install' 'Install'
        $b.ToolTip = "preinstalled\$key.zip"
        return
    }
    $b.Label.Text = if ($have) { TL 'btn.update' 'Update' } else { TL 'btn.install' 'Install' }
    $b.ToolTip = if ($have) { "$have, github.com/$($ModCatalog[$key].Repo)" } else { "github.com/$($ModCatalog[$key].Repo)" }
}
$script:addonButtons = @{}
$script:deleteButtons = @{}
# Next to the row's toggle.
function Add-AddonButton($rec) {
    $c = $rec.Ctl
    $rec.Grid.Children.Remove($c)
    $b = New-Btn 'Install' 'Btn'; $b.Tag = $rec.Key; $b.Margin = '0,0,14,0'
    $b.Add_Click({ Update-Addon ([string]$this.Tag) })
    $delete = New-Btn 'Delete' 'Btn'; $delete.Tag = $rec.Key; $delete.Margin = '0,0,8,0'
    Reg-T $delete.Label 'btn.deleteMod' 'Delete'
    $delete.Add_Click({ Remove-Addon ([string]$this.Tag) })
    $script:deleteButtons[$rec.Key] = $delete
    $script:addonButtons[$rec.Key] = $b
    Update-AddonButton $rec.Key
    $p = New-Stack 'Horizontal'; $p.HorizontalAlignment = 'Right'
    [void](Add-Kids $p @($delete, $b, $c))
    Add-RowControl $rec $p
}
