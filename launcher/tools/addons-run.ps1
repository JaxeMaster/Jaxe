# Runs the PowerShell launcher's own add-on functions on prepared folders, for src-tauri/src/addons/tests.rs, which runs
# this launcher's on copies of them and compares the files and the answers.
#
# $Dir\cases.json has the cases: { name, call, settings, args, answers, web }. A case's install is $Dir\ps\<name>.
# There is no network: `web` has what an address answers. Prints one JSON object for each case.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Dir
)
. (Join-Path $PSScriptRoot 'source.ps1')
# The functions have a $dir of their own, and what they call would see that one.
$Prepared = $Dir
$slash = [string][IO.Path]::DirectorySeparatorChar
$isWindowsPc = $slash -eq '\'

# The functions write their paths with \, which .NET takes for a part of a name outside Windows. In texts that are not
# patterns it becomes /.
function Convert-Paths($ast) {
    $texts = if (!$isWindowsPc) { Find-Paths $ast }
    $text = $ast.Extent.Text
    foreach ($t in @($texts | Sort-Object { $_.Extent.StartOffset } -Descending)) {
        $at = $t.Extent.StartOffset - $ast.Extent.StartOffset
        $text = $text.Substring(0, $at) + $t.Extent.Text.Replace('\', '/') + $text.Substring($at + $t.Extent.Text.Length)
    }
    if (!$isWindowsPc) { $text = $text.Replace('earnedit_(icons|sounds)\\', 'earnedit_(icons|sounds)/').Replace('lib\\earnedit', 'lib/earnedit') }
    $text.Replace('[Net.WebRequest]::Create(', 'New-WebPage(').Replace('New-Object Net.WebClient', 'New-WebClient').
        Replace('[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteDirectory(', 'Move-ToBin(').Replace('[Microsoft.VisualBasic.FileIO.FileSystem]::DeleteFile(', 'Move-ToBin(').
        Replace('New-Object Windows.Controls.ListBox', 'New-ListBox').Replace('[Windows.Window]::GetWindow($this).Close()', '$script:closed = $true').
        Replace("`$env:LOCALAPPDATA${slash}jaxe", "`$Root${slash}shared")
}
function Find-Paths($ast) {
    $ast.FindAll({ param($n)
        if ($n -isnot [Management.Automation.Language.StringConstantExpressionAst] -and $n -isnot [Management.Automation.Language.ExpandableStringExpressionAst]) { return $false }
        for ($p = $n; $p.Parent -and $p -ne $ast; $p = $p.Parent) {
            $q = $p.Parent
            if ($q -is [Management.Automation.Language.ExpandableStringExpressionAst]) { return $false }
            if ($q -is [Management.Automation.Language.BinaryExpressionAst] -and $q.Right -eq $p -and "$($q.Operator)" -match 'match|replace|split') { return $false }
            if ($q -is [Management.Automation.Language.AssignmentStatementAst] -and $q.Left.Extent.Text -in '$pattern', '$ModCatalog') { return $false }
            if ($q -is [Management.Automation.Language.InvokeMemberExpressionAst] -and $q.Expression.Extent.Text -eq '[regex]') { return $false }
        }
        $true
    }, $true)
}
$functions = 'Get-Sha256', 'Remove-OldMods', 'Remove-BundledScripts', 'Test-ViseTree', 'Restore-ViseTree', 'Install-ViseTree', 'Update-Vise', 'Get-Vise', 'Read-ViseMenuProfile',
    'Get-ViseMenuKey', 'Initialize-ViseMenuKey', 'Set-StoryQuicksave', 'Test-ViseLoader', 'Remove-ViseLoaders', 'Set-Vise', 'Get-ViseInfo', 'Get-Sixm', 'Set-Sixm', 'Remove-OldSixm',
    'Install-PackageFiles', 'Test-KeroseneTree', 'Get-Kerosene', 'Set-Kerosene', 'Install-Radio', 'Get-AddonVersion', 'Test-SameAddonFile', 'Set-Addon', 'Install-Addon', 'Test-AddonIn',
    'Get-AddonBlock', 'Remove-RetiredRadio', 'Set-Addons', 'Update-Addon', 'Get-ModRules', 'Write-ProfileRecord',
    'Remove-Addon', 'Show-DeleteMod'
$values = 'ViseUrl', 'ViseSha', 'ViseRepo', 'ViseHeldBack', 'ViseHoldUrl', 'ViseHoldSha', 'ViseNeed', 'ViseCheckHours', 'PinnedFetch', 'ViseFetch', 'SixmRepo', 'SixmNeed', 'KeroseneTag',
    'KeroseneUrl', 'KeroseneSha', 'RadioUrl', 'RadioSha', 'ModCatalog', 'AddonCheckHours', 'AddonCheck', 'AddonFetch'
# One look through the source for all of them: each takes a second.
$wanted = @{}
foreach ($ast in @($main) + $parts) {
    foreach ($n in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -or $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true)) {
        $name = if ($n -is [Management.Automation.Language.FunctionDefinitionAst]) { $n.Name } else { '$' + (Get-Target $n) }
        if (!$wanted.ContainsKey($name)) { $wanted[$name] = $n }
    }
}
foreach ($name in $functions + @($values | ForEach-Object { "`$$_" })) {
    if (!$wanted[$name]) { throw "The launcher has no $name" }
    . (New-Piece (Convert-Paths $wanted[$name]))
}
Set-StrictMode -Off
$env:TEMP = [IO.Path]::GetTempPath()

# PowerShell's own cmdlets for files take 100 ms and more for each call outside Windows. There the real ones are used.
if (!$isWindowsPc) {
function Copy-Item {
    [CmdletBinding()]
    param([Parameter(ParameterSetName = 'P')][string]$Path, [Parameter(ParameterSetName = 'L')][string]$LiteralPath, [Parameter(Position = 0)][string]$Destination, [switch]$Recurse, [switch]$Force)
    $from = if ($Path) { [IO.Directory]::GetFileSystemEntries($Path.Replace('\', '/').TrimEnd('*').TrimEnd('/')) } else { $LiteralPath }
    foreach ($f in $from) {
        $to = if ([IO.Directory]::Exists($Destination)) { "$Destination/$([IO.Path]::GetFileName($f))" } else { $Destination }
        try {
            if ([IO.Directory]::Exists($f)) {
                [void][IO.Directory]::CreateDirectory($to)
                foreach ($x in [IO.Directory]::GetFiles($f, '*', 'AllDirectories')) {
                    $y = $to + $x.Substring($f.Length)
                    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($y)); [IO.File]::Copy($x, $y, $true)
                }
            } else { [IO.File]::Copy($f, $to, $true) }
        } catch { Write-Error $_.Exception.GetBaseException().Message }
    }
}
function Remove-Item {
    [CmdletBinding()]
    param([Parameter(Position = 0)][string]$LiteralPath, [switch]$Recurse, [switch]$Force)
    try { if ([IO.Directory]::Exists($LiteralPath)) { [IO.Directory]::Delete($LiteralPath, $true) } elseif ([IO.File]::Exists($LiteralPath)) { [IO.File]::Delete($LiteralPath) } else { throw 'not found' } }
    catch { Write-Error $_.Exception.GetBaseException().Message }
}
function Get-ChildItem([string]$LiteralPath, [string]$Filter = '*', [switch]$Recurse, [switch]$File) {
    if ([IO.Directory]::Exists($LiteralPath)) { [IO.DirectoryInfo]::new($LiteralPath).GetFiles($Filter, [IO.SearchOption][int][bool]$Recurse) }
}
function New-Item([Parameter(Position = 0)][string[]]$Path, $ItemType, [switch]$Force) {
    if ($ItemType -ne 'Directory') { throw 'only folders' }
    foreach ($p in $Path) { [IO.Directory]::CreateDirectory($p) }
}
function Test-Path([Parameter(Position = 0)][string]$LiteralPath, $PathType) {
    ([IO.File]::Exists($LiteralPath) -and $PathType -ne 'Container') -or ([IO.Directory]::Exists($LiteralPath) -and $PathType -ne 'Leaf')
}
# /E, with files of the same size and time left alone; /XC /XN /XO: only files that are not there.
function robocopy($from, $to) {
    $global:LASTEXITCODE = 0
    if (![IO.Directory]::Exists($from)) { $global:LASTEXITCODE = 16; return }
    $skip = @{ '/XD' = @(); '/XF' = @() }; $in = ''
    foreach ($a in $args) { if ("$a" -match '^/') { $in = "$a" } elseif ($skip.ContainsKey($in)) { $skip[$in] += "$a" } }
    foreach ($f in @(Get-ChildItem -LiteralPath $from -Recurse -File)) {
        $rel = $f.FullName.Substring((Resolve-Path -LiteralPath $from).ProviderPath.Length).TrimStart('/')
        $dirs = @($rel -split '/' | Select-Object -SkipLast 1)
        if ($f.Name -in $skip['/XF'] -or @($dirs | Where-Object { $_ -in $skip['/XD'] })) { continue }
        $target = "$to/$rel"
        if ([IO.File]::Exists($target) -and ($args -contains '/XC' -or (Test-SameAddonFile $f.FullName $target))) { continue }
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target))
        [IO.File]::Copy($f.FullName, $target, $true)
    }
}
}
# What only Windows, the window or the network has.
# Match the version resource fixtures in Base::testing.
function Get-KeroseneVersion($path) {
    if ([IO.File]::Exists($path) -and [IO.File]::ReadAllText($path) -in 'menu 2','rebuilt') { return $KeroseneTag }
}
function Get-Process { }
function Show-Toast([string]$text) { if ($text -notlike '*: looking for the newest release.*') { [void]$script:said.Add($text) } }
function Show-Msg($text, $buttons = 'OK') {
    [void]$script:said.Add([string]$text)
    if ($buttons -eq 'OK') { return 'OK' }
    $answer, $script:answers = $script:answers
    $answer
}
function Test-AddonGameOpen { [bool]$script:case.args.game }
function Update-AddonButton { }
function TL($key, $english) { $english }
function Set-FixSetting($key, $value) { [void]$script:said.Add("$key=$value") }
# As this launcher does it in src-tauri/src/shaders/inventory.rs outside Windows. The arguments come as one list.
function Move-ToBin($call) {
    if ([IO.Path]::DirectorySeparatorChar -eq '/') { [IO.Directory]::Move($call[0], "$($call[0]).recycled") }
    elseif ([IO.Directory]::Exists($call[0])) { [IO.Directory]::Delete($call[0], $true) } else { [IO.File]::Delete($call[0]) }
}
# The parts of the window that Show-DeleteMod uses. When it opens, the case's file is picked and the button pressed.
function New-ListBox {
    $script:listBox = [pscustomobject]@{ Items = New-Object Collections.ArrayList; Height = 0; Tag = $null; SelectedIndex = -1; SelectedItem = $null }
    $listBox | Add-Member ScriptMethod Add_SelectionChanged { param($do) $this | Add-Member ScriptMethod Changed $do } -PassThru
}
function Add-DialogButton($dlg, $text, $style, $do) { ($script:dialogButton = [pscustomobject]@{ Tag = $null; IsEnabled = $true }) | Add-Member ScriptMethod Click $do -PassThru }
function New-UiDialog($title, $width) {
    $window = New-Object psobject | Add-Member ScriptMethod ShowDialog {
        $script:enabled = @($dialogButton.IsEnabled)
        $listBox.SelectedIndex = $script:case.args.pick; $listBox.SelectedItem = $listBox.Items[$script:case.args.pick]
        $listBox.Changed(); $script:enabled += $dialogButton.IsEnabled
        $dialogButton.Click()
    } -PassThru
    @{ Win = $window; Body = @{ Children = New-Object Collections.ArrayList } }
}
function Invoke-Background([scriptblock]$work, [object[]]$workArgs) { try { & $work @workArgs | Select-Object -Last 1 } catch { $null } }
function Get-Page([string]$url) {
    $page = $script:case.web.$url
    if (!$page) { throw 'offline' }
    $page
}
$claims = @{}
function Save-Page([string]$url, [string]$to) {
    $page = Get-Page $url
    if ($null -ne $page.text) { [IO.File]::WriteAllText($to, $page.text) } else { [IO.File]::Copy("$Prepared/web/$($page.file)", $to, $true) }
    # The pinned files are not here: the test says which file stands for which hash.
    if ($page.claims) { $claims[$to] = $page.claims } else { $claims.Remove($to) }
}
function Invoke-WebRequest([Parameter(Position = 0)]$Uri, $OutFile, [switch]$UseBasicParsing, $Headers, $TimeoutSec) { Save-Page $Uri $OutFile }
function Invoke-RestMethod([Parameter(Position = 0)]$Uri, $Headers, $TimeoutSec) {
    # Windows PowerShell never takes a list apart here.
    $whole = if ($PSVersionTable.PSVersion.Major -ge 6) { @{ NoEnumerate = $true } } else { @{} }
    ConvertFrom-Json (Get-Page $Uri).text @whole
}
function New-WebPage($url) {
    $page = [pscustomobject]@{ AllowAutoRedirect = $true; UserAgent = ''; Timeout = 0; Url = $url }
    $page | Add-Member ScriptMethod GetResponse {
        $answer = [pscustomobject]@{ Headers = @{ Location = (Get-Page $this.Url).to } }
        $answer | Add-Member ScriptMethod Close { } -PassThru
    } -PassThru
}
function New-WebClient {
    $client = [pscustomobject]@{ Headers = New-Object Net.WebHeaderCollection }
    $client | Add-Member ScriptMethod DownloadFile { param($url, $to) if ([IO.File]::Exists($url)) { [IO.File]::Copy($url, $to) } else { Save-Page $url $to } }
    $client | Add-Member ScriptMethod Dispose { } -PassThru
}
function Get-FileHash([string]$LiteralPath, $Algorithm, [IO.FileStream]$InputStream) {
    if ($InputStream) { $LiteralPath = $InputStream.Name }
    if ($claims[$LiteralPath]) { return [pscustomobject]@{ Hash = $claims[$LiteralPath].ToUpperInvariant() } }
    $sha = [Security.Cryptography.SHA256]::Create()
    $file = if ($InputStream) { $InputStream } else { [IO.File]::OpenRead($LiteralPath) }
    try { [pscustomobject]@{ Hash = [BitConverter]::ToString($sha.ComputeHash($file)).Replace('-', '') } }
    finally { if (!$InputStream) { $file.Dispose() }; $sha.Dispose() }
}
foreach ($case in ([IO.File]::ReadAllText("$Dir/cases.json") | ConvertFrom-Json)) {
    $script:pausedAddonDownloads = @{}
    $script:activeViseVersion = $null
    $script:activeViseLuau = $false
    $Root = "$Prepared${slash}ps${slash}$($case.name)"; $Bin = "$Root${slash}bin"
    $ViseDir = "$Root${slash}vise"; $SixmDir = "$Root${slash}sixm"; $KeroseneDir = "$Root${slash}kerosene"; $AddonDir = "$Root${slash}addons"
    $said = New-Object Collections.ArrayList
    $answers = @($case.answers)
    $viseNote = ''; $viseWhy = 'it is not available (offline?).'; $viseConflict = $null; $viseChecked = $false; $viseLoaderHashes = $null
    $sixmChecked = $false; $sixmWhy = ''; $claims.Clear()
    $s = @{}; foreach ($p in $case.settings.PSObject.Properties) { $s[$p.Name] = $p.Value }
    $a = $case.args
    # As Start-Benchmark marks the settings of its run.
    if ($a.bench) { $s._Bench = $a.bench }
    $result = switch ($case.call) {
        'oldMods' { Remove-OldMods; $null }
        'oldSixm' { Remove-OldSixm; $null }
        'vise' { [void][IO.Directory]::CreateDirectory("$Bin/plugins"); $in = Set-Vise $a.on; @($in, (Get-ViseInfo $in)) }
        'menuKey' { $shown = Get-ViseMenuKey; Initialize-ViseMenuKey; @($shown, (Get-ViseMenuKey -ForLog), $viseNote) }
        'sixm' { Set-Sixm $a.on }
        'kerosene' { [bool](Set-Kerosene $a.on) }
        'package' { try { Install-PackageFiles "$Root/to" @($a.files | ForEach-Object { "$Root/from/$_" }); $true } catch { $false } }
        'radio' { [bool](Install-Radio $RadioUrl $RadioSha $Bin) }
        'mods' { Set-Addons $s $a.vise }
        'update' { Update-Addon $a.key; $null }
        'delete' { Remove-Addon $a.key; $null }
        'deleteFile' { $closed = $false; $enabled = @(); Show-DeleteMod; , @(@($listBox.Items) + $closed + $enabled) }
        'order' { $ordered = try { $rules = Get-ModRules "$Root/mods/order.ini" @("$Root/mods", "$Bin/mods", "$Root/shared/mods"); @(foreach ($k in $rules.Keys) { , @($k, $rules[$k][0], $rules[$k][1]) }) } catch { 'invalid' }; if ($ordered -is [string]) { $ordered } else { , @($ordered) } }
        'quicksave' { @(foreach ($e in $a.envs) {
            $vars = @{}; foreach ($p in $e.PSObject.Properties) { $vars[$p.Name] = $p.Value }
            Set-StoryQuicksave $vars $s $a.vise; "$($vars.JAXE_QUICKSAVE)" }) }
    }
    ConvertTo-Json -Compress -Depth 6 ([ordered]@{
        name = $case.name; result = $result; said = @($said)
        why = $(if ($case.call -eq 'vise') { $viseWhy }); conflict = $viseConflict
    })
}
