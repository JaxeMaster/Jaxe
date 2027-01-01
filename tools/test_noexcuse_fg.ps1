# Windows PowerShell 5.1. No network, games, DLL loads or external installers.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
. "$PSScriptRoot\..\release\launcher\noexcuse-fg.ps1"
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path "$PSScriptRoot\..\release\jaxe.ps1").Path, [ref]$null, [ref]$null)
$hashFn = $ast.EndBlock.Statements | Where-Object Name -eq 'Get-Sha256'
. ([scriptblock]::Create($hashFn.Extent.Text))
function Assert-Fg($ok, $case) { if (!$ok) { throw $case } }
function New-TestRelease($tag, [switch]$Duplicate) {
    $stream = [IO.MemoryStream]::new()
    $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create, $true)
    $prefix = 'OptiScaler/custom/NoExcuse-FG/ffx_fg'
    $paths = @("$prefix/$FgDll", "$prefix/rdna3_mlfg.ini", 'tools_bin/unused.exe', '../outside')
    if ($Duplicate) { $paths += "$prefix/$FgDll" }
    foreach ($path in $paths) {
        $writer = [IO.StreamWriter]::new($zip.CreateEntry($path).Open())
        $writer.Write($tag)
        $writer.Dispose()
    }
    $zip.Dispose()
    $stream.Position = 0
    $digest = (Get-FileHash -InputStream $stream).Hash
    $script:package = $stream.ToArray()
    $stream.Dispose()
    $name = "optiscaler-plugin-noexcuse-fg-$tag.zip"
    $script:release = @{ tag_name=$tag; draft=$false; prerelease=$false; assets=@(
        @{name="noexcuse-fg-$tag-release.zip"},
        @{name=$name; digest="sha256:$digest"; size=$package.Length; state='uploaded'
          browser_download_url="https://github.com/versodv/NoExcuse-FG/releases/download/$tag/$name"}
    )}
}
function Invoke-Background($work, $workArgs) {
    if ($offline) { return }
    if ($workArgs[0] -ceq 'https://api.github.com/repos/versodv/NoExcuse-FG/releases/latest') {
        return @{Bytes=[Text.Encoding]::UTF8.GetBytes(($release | ConvertTo-Json -Depth 4))}
    }
    if ($workArgs[0] -cne $release.assets[1].browser_download_url) { throw 'Wrong asset' }
    $script:downloads++
    @{Bytes=$package}
}
function Get-Launch { @{Opti=@{Mode='noexcuse-fg'}} }
function Show-Msg($text,$buttons,$icon,[switch]$DefaultNo) { $answer }
function TL($key,$fallback) { $fallback }
function Show-Toast($message) { $script:lastToast = $message }
$hw = @{Gen='RDNA4'}
$fixture = Join-Path $env:TEMP ('fg [' + [guid]::NewGuid() + ']')
$Root = $fixture
$Bin = "$fixture\bin"
$oldLocal = $env:LOCALAPPDATA
try {
    $env:LOCALAPPDATA = $fixture
    [void][IO.Directory]::CreateDirectory("$Bin\fsr")
    [IO.File]::WriteAllText("$Bin\fsr\$FgDll", 'stock')
    $FgCoreHash = Get-Sha256 "$Bin\fsr\$FgDll"
    New-TestRelease 'v2.21.10'
    $asset = Get-NoExcuseFgAsset $release
    Assert-Fg ($asset.Tag -ceq 'v2.21.10') 'Select the plugin by tag, independent of order'
    foreach ($bad in @{digest=''},@{browser_download_url='https://example.org/other.zip'},@{state='open'},@{size=70MB}) {
        $item = $release.assets[1].Clone()
        foreach ($k in $bad.Keys) { $item[$k] = $bad[$k] }
        $r = $release.Clone(); $r.assets = @($item)
        Assert-Fg (!(Get-NoExcuseFgAsset $r)) 'Malformed asset accepted'
    }
    foreach ($key in 'draft','prerelease') {
        $r = $release.Clone(); $r[$key] = $true
        Assert-Fg (!(Get-NoExcuseFgAsset $r)) "$key accepted"
    }
    $r = $release.Clone(); $r.assets += $r.assets[1]
    Assert-Fg (!(Get-NoExcuseFgAsset $r)) 'Ambiguous package accepted'
    $answer = 'No'; $downloads = 0
    Request-NoExcuseFg
    Assert-Fg (!$downloads -and !(Test-NoExcuseFg 'RDNA4')) 'Cancel installed files'
    $answer = 'Yes'
    [IO.File]::WriteAllText("$Bin\OptiScaler.ini", 'manual')
    Request-NoExcuseFg
    Assert-Fg (!$downloads) 'Offered plugin over a manual OptiScaler configuration'
    [IO.File]::Delete("$Bin\OptiScaler.ini")
    Request-NoExcuseFg
    Assert-Fg ($downloads -eq 1 -and (Test-NoExcuseFg 'RDNA4')) "Install failed $lastToast"
    $dir = Get-NoExcuseFgFolder
    Assert-Fg (![IO.File]::Exists("$dir\..\outside") -and ![IO.Directory]::Exists("$dir\tools_bin")) 'Unrelated archive entries extracted'
    [IO.File]::WriteAllText("$dir\rdna3_mlfg.ini", 'custom')
    Request-NoExcuseFg
    Assert-Fg ($downloads -eq 1) 'Unchanged release downloaded again'
    New-TestRelease 'v2.22.1' -Duplicate
    Request-NoExcuseFg
    Assert-Fg ((Get-NoExcuseFgReceipt $dir).Tag -eq 'v2.21.10') 'Duplicate DLL replaced working install'
    New-TestRelease 'v2.22.1'
    $package[1] = 0
    Request-NoExcuseFg
    Assert-Fg ((Get-NoExcuseFgReceipt $dir).Tag -eq 'v2.21.10') 'Corrupt archive replaced working install'
    New-TestRelease 'v2.22.2'
    Request-NoExcuseFg
    Assert-Fg ((Get-NoExcuseFgReceipt $dir).Tag -eq 'v2.22.2' -and
        [IO.File]::ReadAllText("$dir\rdna3_mlfg.ini") -eq 'custom') "Update lost settings $lastToast"
    $offline = $true
    Request-NoExcuseFg
    Assert-Fg (Test-NoExcuseFg 'RDNA4') 'Offline check lost provider'
    Assert-Fg (!(Test-NoExcuseFg 'RDNA3') -and !(Test-NoExcuseFg 'RDNA2')) 'Missing packs accepted'
    $offline = $false
    $hw.Gen = 'RDNA3'
    Request-NoExcuseFg
    Assert-Fg ("sha256:$(Get-Sha256 "$Root\NoExcuse-FG-v2.22.2.zip")" -eq $release.assets[1].digest) 'Shader setup archive missing'
    [void][IO.Directory]::CreateDirectory("$fixture\RDNA3-MLFG")
    [IO.File]::WriteAllBytes("$fixture\RDNA3-MLFG\rdna3_island.bin", [byte[]]([Text.Encoding]::ASCII.GetBytes('R3IS') + (0..20)))
    [IO.File]::WriteAllBytes("$dir\rdna2_shaders.bin", [byte[]]([Text.Encoding]::ASCII.GetBytes('R2SH') + (0..20)))
    Assert-Fg ((Test-NoExcuseFg 'RDNA3') -and (Test-NoExcuseFg 'RDNA2')) 'Local or shared shader pack missing'
    [IO.File]::WriteAllText("$dir\$FgDll.old", 'override')
    Assert-Fg (!(Test-NoExcuseFg 'RDNA4')) 'Local backup could override the checked FSR core'
    [IO.File]::Delete("$dir\$FgDll.old")
    [IO.File]::WriteAllText("$dir\$FgDll", 'manual')
    New-TestRelease 'v3.0.0'
    Request-NoExcuseFg
    Assert-Fg (!(Test-NoExcuseFg 'RDNA4') -and [IO.File]::ReadAllText("$dir\$FgDll") -eq 'manual') 'Modified provider trusted or replaced'
    'PASS NoExcuse-FG release selection, consent, install, update, integrity, offline reuse and shader pack guards'
} finally {
    $env:LOCALAPPDATA = $oldLocal
    if ([IO.Directory]::GetParent($fixture).FullName -eq [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\') -and
        (Resolve-Path -LiteralPath $fixture).Path -eq $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}
