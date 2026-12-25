# The pinned downloads of the add-ons and the catalogue of community mods, read from the PowerShell launcher's source
# without starting it. tools/sync.mjs writes them to schema/addons.json, which the backend and the window read.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')

$Root = $Release
# What is set when the launcher starts, found in one look through the source.
$set = @{}
foreach ($ast in @($main) + $parts) {
    foreach ($n in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $false)) {
        if (-not (Test-Nested $n $ast)) { $set[(Get-Target $n)] += @($n) }
    }
}
foreach ($name in 'ViseUrl', 'ViseSha', 'ViseRepo', 'ViseHeldBack', 'ViseHoldUrl', 'ViseHoldSha', 'ViseNeed', 'ViseCheckHours',
    'SixmRepo', 'SixmNeed', 'KeroseneTag', 'KeroseneUrl', 'KeroseneSha', 'AgilityVer', 'AgilitySha', 'RadioUrl', 'RadioSha',
    'ModCatalog', 'AddonCheckHours') {
    $found = $set[$name]
    if (@($found).Count -ne 1) { throw "The launcher sets `$$name $(@($found).Count) times" }
    . (New-Piece $found[0].Extent.Text)
}
# The one address that is written where it is used.
$address = (Find-Function 'Get-Agility').Find({ param($n) $n -is [Management.Automation.Language.ExpandableStringExpressionAst] -and $n.Value -like 'https://*' }, $true)
$agilityUrl = . (New-Piece $address.Extent.Text)

function Get-Pin([string]$url, [string]$sha) {
    if ($url -notmatch '^https://' -or $sha -notmatch '^[0-9A-Fa-f]{64}$') { throw "Not a pinned download: $url $sha" }
    [ordered]@{ url = $url; sha = $sha.ToUpperInvariant() }
}
$result = [ordered]@{
    vise = [ordered]@{
        repo = $ViseRepo
        need = [string[]]$ViseNeed
        first = Get-Pin $ViseUrl $ViseSha
        heldBack = [string[]]$ViseHeldBack
        instead = Get-Pin $ViseHoldUrl $ViseHoldSha
        checkHours = [int]$ViseCheckHours
    }
    sixm = [ordered]@{ repo = $SixmRepo; need = [string[]]$SixmNeed }
    kerosene = [ordered]@{ tag = $KeroseneTag; file = Get-Pin $KeroseneUrl $KeroseneSha }
    agility = [ordered]@{ version = $AgilityVer; file = Get-Pin $agilityUrl $AgilitySha }
    radio = Get-Pin $RadioUrl $RadioSha
    modCheckHours = [int]$AddonCheckHours
    mods = [object[]]@(foreach ($key in $ModCatalog.Keys) {
        $m = $ModCatalog[$key]
        $unknown = @($m.Keys | Where-Object { $_ -notin 'Name', 'Repo', 'Asset', 'Vise', 'Map', 'Pin', 'Pre', 'App', 'Made', 'Loses' })
        if ($unknown) { throw "$key has something new: $unknown" }
        if ($m.Vise -notin 'Needed', 'Optional', '') { throw "$key needs VISE in a new way: $($m.Vise)" }
        $o = [ordered]@{ key = $key; name = $m.Name; repo = $m.Repo; asset = $m.Asset; vise = $m.Vise }
        if ($m['Pre']) { $o.pre = $true }
        if ($m['App']) { $o.app = $m.App }
        if ($m['Loses']) { $o.loses = $m.Loses }
        if ($m['Made']) { $o.made = [string[]]$m.Made }
        $o.map = [object[]]@(foreach ($pair in $m.Map) { , [string[]]@($pair[0], $pair[1]) })
        if ($m['Pin']) {
            $pin = [ordered]@{ tag = $m.Pin.Tag; name = $m.Pin.Name; packed = $m.Pin.Packed.ToUpperInvariant() }
            $file = Get-Pin $m.Pin.Url $m.Pin.Sha
            $pin.url = $file.url; $pin.sha = $file.sha
            $o.pin = $pin
        }
        $o
    })
}
[IO.File]::WriteAllText($Out, ($result | ConvertTo-Json -Depth 8 -Compress), (New-Object Text.UTF8Encoding $false))
