# Runs the PowerShell launcher's own functions for releases and updates on the cases in $In, and writes what they made
# of them to $Out. src-tauri/src/updates/parity.rs has the cases and compares.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$In,
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')
# The launcher itself does not run in strict mode: a release from the backup server has fewer fields.
Set-StrictMode -Off

$cases = [IO.File]::ReadAllText($In) | ConvertFrom-Json
foreach ($name in 'ConvertTo-Version', 'Get-LauncherPackage', 'Get-LauncherReleases', 'Check-Update', 'Get-ReleaseNotes') {
    . (New-Piece (Find-Function $name).Extent.Text)
}
$text = (Find-Function 'Install-LauncherFiles').Extent.Text
if ([IO.Path]::DirectorySeparatorChar -eq '/') {
    $pattern = "'^\d+(?:\.\d+){1,3}$'"
    if (!$text.Contains($pattern) -or !$text.Contains("'\\'")) { throw 'Install-LauncherFiles has other patterns now' }
    $text = $text.Replace($pattern, '$BuildPattern').Replace("'\\'", "'/'").Replace('\', '/')
    $BuildPattern = '^\d+(?:\.\d+){1,3}$'
}
. (New-Piece $text)
foreach ($name in 'MirrorRepo', 'Repo') {
    . (New-Piece ($main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name }, $true)).Extent.Text)
}

# What the functions reach outside themselves.
function TL($key, $text) { $text }
function Assert-LauncherIdle { }
function Invoke-Background { $script:answer }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') {
    [void]$script:told.Add([string]$text)
    [void]$script:asked.Add([string]$buttons)
    if ($buttons -ne 'OK') { $script:press }
}
function Install-Update($r) { $script:installed = $true }
function Invoke-RestMethod { if ($script:answer) { $script:answer } else { throw 'offline' } }

function Get-Package($release, [switch]$Catalog) {
    $asset = Get-LauncherPackage $release -Catalog:$Catalog
    if ($asset) { [string]$asset.browser_download_url }
}
$versions = @(foreach ($text in $cases.versions) { try { $v = ConvertTo-Version $text } catch { $v = $null }; "$v" })
$sorted = @($versions | Where-Object { $_ } | ForEach-Object { [version]$_ } | Sort-Object | ForEach-Object { "$_" })
$packages = @(foreach ($r in $cases.releases) { , @("$(Get-Package $r)", "$(Get-Package $r -Catalog)") })
$listed = @(Get-LauncherReleases $cases.releases | Sort-Object Build -Descending | ForEach-Object { , @($_.Number, $_.Date, $_.html_url) })

$checks = @(foreach ($case in $cases.checks) {
    $script:told = New-Object Collections.ArrayList
    $script:asked = New-Object Collections.ArrayList
    $script:installed = $false
    $script:press = $case.press
    $Version = $case.version
    $script:answer = if ($case.error) { [pscustomobject]@{ Error = $case.error } } else { $cases.releases[$case.release] }
    $play = Check-Update -BeforePlay:$case.play
    @{ told = $told; asked = $asked; installed = $installed; play = [bool]$play }
})

$notes = @(foreach ($case in $cases.notes) {
    $script:answer = if ($case.release -ge 0) { $cases.releases[$case.release] }
    (Get-ReleaseNotes $case.root $MirrorRepo '1.2.3').Text
})

$installs = @(foreach ($case in $cases.installs) {
    $Root = $case.root
    $restart = if ($case.fail) { { throw $case.fail } } else { { } }
    try { Install-LauncherFiles $case.source $case.build $restart | Out-Null; '' } catch { $_.Exception.Message }
})

$result = @{ versions = $versions; sorted = $sorted; packages = $packages; listed = $listed; checks = $checks; notes = $notes; installs = $installs }
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject $result -Depth 6), (New-Object Text.UTF8Encoding $false))
