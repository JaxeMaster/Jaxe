# NoExcuse-FG is downloaded directly from versodv after confirmation.
# Only the custom OptiScaler provider is managed. Never run setup scripts from the ZIP.
$FgCoreHash = 'E6843252F58B0341A0D80F6A20BC0D840643EE95BC48C22CAC08745344577BB6'
$FgDll = 'amd_fidelityfx_framegeneration_dx12.dll'

function Get-NoExcuseFgAsset($release) {
    $tag = [string]$release.tag_name
    if ($release.draft -isnot [bool] -or $release.prerelease -isnot [bool] -or $release.draft -or $release.prerelease -or
        $tag -cnotmatch '\Av[0-9]{1,6}(\.[0-9]{1,6}){2,3}\z') { return }
    $name = "optiscaler-plugin-noexcuse-fg-$tag.zip"
    $url = "https://github.com/versodv/NoExcuse-FG/releases/download/$tag/$name"
    $assets = @($release.assets | Where-Object name -eq $name)
    if ($assets.Count -ne 1) { return }
    $a = $assets[0]
    if ($a.state -ne 'uploaded' -or $a.browser_download_url -cne $url -or
        $a.digest -notmatch '\Asha256:([a-f0-9]{64})\z' -or [long]$a.size -le 0 -or [long]$a.size -gt 64MB) { return }
    [pscustomobject]@{ Tag = $tag; Url = $url; Hash = $Matches[1]; Size = [long]$a.size }
}

$FgFetch = {
    param($url, $limit, $seconds)
    $ErrorActionPreference = 'Stop'
    Add-Type -AssemblyName System.Net.Http
    $client = [Net.Http.HttpClient]::new()
    try {
        $client.DefaultRequestHeaders.UserAgent.ParseAdd('jaxe-launcher')
        $client.MaxResponseContentBufferSize = $limit
        $client.Timeout = [TimeSpan]::FromSeconds($seconds)
        $bytes = $client.GetByteArrayAsync($url).GetAwaiter().GetResult()
        [pscustomobject]@{ Bytes = $bytes }
    } finally { $client.Dispose() }
}

function Get-NoExcuseFgFolder([switch]$Create) {
    $dir = $Bin
    foreach ($part in '','OptiScaler','custom','NoExcuse-FG','ffx_fg') {
        if ($part) { $dir = Join-Path $dir $part }
        if ($part -and ![IO.Directory]::Exists($dir)) {
            if (!$Create) { return }
            [void][IO.Directory]::CreateDirectory($dir)
        }
        $entry = Get-Item -LiteralPath $dir -Force -ErrorAction Stop
        if (!$entry.PSIsContainer -or $entry.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Invalid provider directory' }
    }
    foreach ($file in Get-ChildItem -LiteralPath $dir -Force -ErrorAction Stop) {
        if ($file.PSIsContainer -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint -or
            ($file.Extension -in '.dll','.old' -and $file.Name -notin $FgDll,'fsr402_core.dll')) { throw 'Unexpected provider files' }
    }
    $dir
}

function Get-NoExcuseFgReceipt($dir) {
    if (!$dir) { return }
    $path = "$dir\jaxe-fg.txt"
    if (![IO.File]::Exists($path) -and ![IO.File]::Exists("$dir\$FgDll")) { return }
    if ((Get-Item -LiteralPath $path -ErrorAction Stop).Length -gt 256 -or
        [IO.File]::ReadAllText($path) -notmatch '\A(v\d{1,6}(?:\.\d{1,6}){2,3}) ([a-f0-9]{64}) ([a-f0-9]{64})\z' -or
        (Get-Sha256 "$dir\$FgDll") -ne $Matches[3]) { throw 'Unmanaged or changed provider' }
    [pscustomobject]@{ Tag = $Matches[1]; Hash = $Matches[2] }
}

function Test-NoExcuseFg($gen) {
    try {
        $dir = Get-NoExcuseFgFolder
        if (!(Get-NoExcuseFgReceipt $dir) -or (Get-Sha256 "$dir\fsr402_core.dll") -ne $FgCoreHash) { return $false }
        if ($gen -eq 'RDNA4') { return $true }
        # The author's setup generates device-specific shader packs locally.
        if ($gen -eq 'RDNA3') { $pack = 'rdna3_island.bin'; $magic = 0x53493352 }
        elseif ($gen -eq 'RDNA2') { $pack = 'rdna2_shaders.bin'; $magic = 0x48533252 }
        else { return $false }
        if (![IO.File]::Exists("$dir\$pack")) {
            $dir = Join-Path $env:LOCALAPPDATA 'RDNA3-MLFG'
            if ((Get-Item -LiteralPath $dir -Force -ErrorAction Stop).Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
        }
        $file = Get-Item -LiteralPath "$dir\$pack" -Force -ErrorAction Stop
        if ($file.Length -le 16 -or $file.Attributes -band [IO.FileAttributes]::ReparsePoint) { return $false }
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($file.FullName))
        try { return $reader.ReadUInt32() -eq $magic } finally { $reader.Dispose() }
    } catch { return $false }
}

function Install-NoExcuseFg($asset, [byte[]]$bytes) {
    if ($bytes.Length -ne $asset.Size) { throw 'Incomplete download' }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    Add-Type -AssemblyName System.IO.Compression
    $zip = $null; $tmp = $null
    $stream = [IO.MemoryStream]::new($bytes, $false)
    try {
        if ((Get-FileHash -InputStream $stream).Hash -ne $asset.Hash) { throw 'Archive hash mismatch' }
        $stream.Position = 0
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        $prefix = 'OptiScaler/custom/NoExcuse-FG/ffx_fg'
        $selected = @{}
        foreach ($name in $FgDll,'rdna3_mlfg.ini') {
            $entries = @($zip.Entries | Where-Object { $_.FullName.Replace('\','/') -eq "$prefix/$name" })
            $limit = if ($name -eq $FgDll) { 32MB } else { 128KB }
            if ($entries.Count -ne 1 -or $entries[0].Length -le 0 -or $entries[0].Length -gt $limit) { throw 'Unexpected plugin layout' }
            $selected[$name] = $entries[0]
        }
        $dir = Get-NoExcuseFgFolder -Create
        $current = Get-NoExcuseFgReceipt $dir
        $core = "$dir\fsr402_core.dll"
        if (![IO.File]::Exists($core)) {
            if ((Get-Sha256 "$Bin\fsr\$FgDll") -ne $FgCoreHash) { throw 'Unsupported FSR core' }
            [IO.File]::Copy("$Bin\fsr\$FgDll", $core)
        }
        if ((Get-Sha256 $core) -ne $FgCoreHash) { throw 'FSR core mismatch' }
        $ini = "$dir\rdna3_mlfg.ini"
        if (![IO.File]::Exists($ini)) { [IO.Compression.ZipFileExtensions]::ExtractToFile($selected['rdna3_mlfg.ini'], $ini) }
        $tmp = "$dir\$([guid]::NewGuid())"
        $dll = "$dir\$FgDll"
        $receipt = "$dir\jaxe-fg.txt"
        [IO.Compression.ZipFileExtensions]::ExtractToFile($selected[$FgDll], "$tmp.new")
        $hash = Get-Sha256 "$tmp.new"
        [IO.File]::WriteAllText("$tmp.txt", "$($asset.Tag) $($asset.Hash) $hash")
        if ($current) {
            [IO.File]::Replace("$tmp.new", $dll, "$tmp.bak")
            try { [IO.File]::Replace("$tmp.txt", $receipt, "$tmp.previous") }
            catch { [IO.File]::Replace("$tmp.bak", $dll, "$tmp.failed"); throw }
            [IO.File]::Delete("$tmp.bak")
        } else {
            [IO.File]::Move("$tmp.new", $dll)
            try { [IO.File]::Move("$tmp.txt", $receipt) }
            catch { [IO.File]::Move($dll, "$tmp.failed"); throw }
        }
    } finally {
        if ($zip) { $zip.Dispose() }
        $stream.Dispose()
        if ($tmp) { foreach ($ext in 'new','txt','previous','failed') { [IO.File]::Delete("$tmp.$ext") } }
    }
}

function Request-NoExcuseFg {
    if ($script:compiling -or $script:closing -or $script:bgBusy -or $script:gameRunning -or $NoGui) { return }
    $script:fgChecked = $true
    if ((Get-Launch $hw $s).Opti.Mode -ne 'noexcuse-fg') {
        Show-Toast $help.NoExcuseFg 'E946'
        return
    }
    try {
        if (![IO.File]::Exists("$Bin\OptiScaler.jaxe") -and
            ([IO.File]::Exists("$Bin\OptiScaler.ini") -or [IO.File]::Exists("$Bin\winmm.dll"))) {
            Show-Toast (TL 'msg.fgUnavailable' 'NoExcuse-FG unavailable. Check the plugin, shader packs and manual OptiScaler settings.') 'E946'
            return
        }
        $meta = Invoke-Background $FgFetch @('https://api.github.com/repos/versodv/NoExcuse-FG/releases/latest', 2MB, 8) 12
        if ($script:closing) { return }
        $asset = Get-NoExcuseFgAsset ([Text.Encoding]::UTF8.GetString($meta.Bytes) | ConvertFrom-Json)
        if (!$asset) { throw 'Missing release' }
        $current = Get-NoExcuseFgReceipt (Get-NoExcuseFgFolder)
        $setup = "NoExcuse-FG-$($asset.Tag).zip"
        $needPack = $hw.Gen -ne 'RDNA4' -and !(Test-NoExcuseFg $hw.Gen)
        $saveSetup = $needPack -and ![IO.File]::Exists("$Root\$setup")
        if ($current.Hash -ne $asset.Hash -or $saveSetup) {
            $ask = TL 'msg.fgDownload' 'Download NoExcuse-FG {0} ({1} MB) from versodv on GitHub? This third-party plugin runs during offline Play.'
            if ((Show-Msg ($ask -f $asset.Tag, [math]::Ceiling($asset.Size / 1MB)) 'YesNo' 'Question' -DefaultNo) -ne 'Yes') { return }
            $download = Invoke-Background $FgFetch @($asset.Url, $asset.Size, 120) 130
            if ($script:closing) { return }
            Install-NoExcuseFg $asset $download.Bytes
            # Keep the verified upstream archive for the separate RDNA 2/3 shader setup.
            if ($saveSetup -and !(Test-NoExcuseFg $hw.Gen)) {
                $out = [IO.File]::Open("$Root\$setup", 'CreateNew', 'Write')
                try { $out.Write($download.Bytes, 0, $download.Bytes.Length) } finally { $out.Dispose() }
            }
        }
        if (Test-NoExcuseFg $hw.Gen) { Show-Toast "NoExcuse-FG $($asset.Tag)"; return }
        if ($hw.Gen -eq 'RDNA4' -or (Get-Sha256 "$Root\$setup") -ne $asset.Hash) { throw 'Incomplete setup' }
        $hint = TL 'msg.fgShaders' 'RX 6000/7000 need shader packs. Extract {0} from the Jaxe folder separately and follow the author''s shader setup. Restart Jaxe afterwards.'
        Show-Msg ($hint -f $setup) 'OK' 'Warning' | Out-Null
    } catch {
        Show-Toast (TL 'msg.fgDownloadFailed' 'NoExcuse-FG update failed. Check your connection, FSR files and manual installs.') 'E946'
    }
}
