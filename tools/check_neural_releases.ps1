# Read-only. Compare the launcher's approved files with upstream release metadata.
# No downloaded file or upstream hash becomes a launcher pin here.
# After testing, update the matching Ver, Url and Sha in release/jaxe.ps1 together.
# Check the extractor hash for Mochi and leave the legacy fingerprints unchanged.
param([string]$Launcher = "$PSScriptRoot/../release/jaxe.ps1")
$ErrorActionPreference = 'Stop'
$source = [IO.File]::ReadAllText((Resolve-Path -LiteralPath $Launcher))
function Read-Pin($key) {
    $match = [regex]::Match($source, "(?m)^\x24$key = '([^']+)'\r?$")
    if (!$match.Success) { throw "Missing launcher pin $key" }
    $match.Groups[1].Value
}

$packages = [ordered]@{
    AmdNr         = '^AMDNR-v(\d+(?:\.\d+)+)\.zip$'
    AmdNrMochi    = '^AMDNR-Mochi-(\d+(?:\.\d+)+)-component\.zip$'
    AmdNrLauncher = '^AMDNR-Launcher-(\d+(?:\.\d+)+)\.exe$'
    Xess          = '^XeSS_SDK_(\d+(?:\.\d+)+)\.zip$'
    Anr           = '^anr-fg-(V\.B\d+)-addon\.zip$'
}
$releases = @{}
foreach ($key in $packages.Keys) {
    $url = Read-Pin ($key + 'Url')
    $sha = Read-Pin ($key + 'Sha')
    $version = Read-Pin ($key + 'Ver')
    $pattern = $packages[$key]
    if ($url -notmatch '^https://github\.com/([\w.-]+/[\w.-]+)/releases/download/[^/]+/([^/]+)$') {
        throw "Unexpected release URL for $key"
    }
    $repo = $Matches[1]
    if ($Matches[2] -notmatch $pattern -or $Matches[1] -ne $version -or $sha -notmatch '^[a-f0-9]{64}$') {
        throw "Inconsistent launcher pins for $key"
    }
    if (!$releases.ContainsKey($repo)) {
        $rows = Invoke-RestMethod "https://api.github.com/repos/$repo/releases?per_page=30" -TimeoutSec 30 -Headers @{ 'User-Agent' = 'jaxe-package-check' }
        $releases[$repo] = @($rows | Where-Object { !$_.draft -and !$_.prerelease } | Sort-Object published_at -Descending)
    }
    # AMD-NR tags can include only a subset of the components. Ignore Linux and source archives.
    $asset = $releases[$repo] | ForEach-Object { $_.assets | Sort-Object created_at -Descending } |
        Where-Object { $_.name -match $pattern } | Select-Object -First 1
    if (!$asset -or $asset.name -notmatch $pattern) { throw "No matching release asset for $key" }
    $latest = $Matches[1]
    $digest = $asset.digest -replace '^sha256:', ''
    $status = if ($latest -ne $version) { 'Review version' }
              elseif ($digest -and $digest -ne $sha) { 'Review repack' }
              elseif (!$digest) { 'Verify digest' }
              else { 'Current' }
    [pscustomobject]@{
        Package = $key; Approved = $version; Upstream = $latest; Status = $status
        Releases = "https://github.com/$repo/releases"; Asset = $asset.name; SHA256 = $digest
    }
}
