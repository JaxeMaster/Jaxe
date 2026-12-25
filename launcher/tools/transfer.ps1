# Runs the PowerShell launcher's own settings export, settings import and portable profile on the cases of
# src-tauri/tests/transfer.rs, which compares the results with this launcher's.
param(
    [Parameter(Mandatory)][string]$Release,
    # settings\<n>.ini with <n>.import.ini: gets <n>.export.ini and <n>.json. profile: see below.
    [Parameter(Mandatory)][string]$Cases,
    [Parameter(Mandatory)][string]$TitleId
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off

# .NET takes a backslash for a part of the name outside Windows.
function Import-Function([string]$name) {
    $text = (Find-Function $name).Extent.Text
    foreach ($path in '\mods\order.ini', 'jaxe\bindings.ini', 'profile-backups\') { $text = $text.Replace($path, $path.Replace('\', '/')) }
    New-Piece $text
}
foreach ($name in 'Load-Settings', 'Save-Settings', 'Get-UserSwitches', 'Remove-Star', 'Write-LauncherSettings',
    'Import-LauncherSettings', 'Write-ProfileRecord', 'Get-PortablePaths', 'Get-PortableSlots', 'Get-ProfileSlots',
    'Export-PortableProfile', 'Import-PortableProfile', 'Set-Val') { . (Import-Function $name) }
foreach ($name in 'Defaults', 'LinkedUw', 'SeriesProfiles') {
    $piece = $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
    . (New-Piece $piece.Extent.Text)
}
# What the window knows: the choices of each row, as pnpm sync recorded them.
$choices = @{}
$schema = ConvertFrom-Json ([IO.File]::ReadAllText((Join-Path (Split-Path $PSScriptRoot) 'schema/settings.json')))
foreach ($row in $schema.pages.sections.rows) { if ($row.choices.Count) { $choices[$row.key] = [string[]]$row.choices } }
$choices.AmdNrQuickNr += 'Native Mochi' # Which pnpm sync leaves out.
$listed = $choices.StreamBudget
# The window's rows, as much as Set-Val needs to add an amount of the player's own to the list.
$boxes = @{}
$script:uiRows = @{ StreamBudget = @{ Kind = 'none' } }
$script:nrOverrides = $null
$NoGui = $false
$script:savedExtra = $null
function Read-TitleInfo { $null }
function Set-Title { $false }

function Write-Json([string]$path, $value) { [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject $value -Depth 4 -Compress)) }

foreach ($file in Get-ChildItem -LiteralPath (Join-Path $Cases 'settings') -Filter '*.import.ini') {
    $case = $file.FullName.Replace('.import.ini', '')
    $script:Ini = "$case.ini"
    $Root = Split-Path $script:Ini
    $s = Load-Settings
    $choices.StreamBudget = $listed
    Set-Val 'StreamBudget'
    Write-LauncherSettings $s "$case.export.ini"
    $count = Import-LauncherSettings $s $file.FullName
    # As at the next start.
    Save-Settings $s
    $s = Load-Settings
    Write-Json "$case.json" @{ Count = $count; Settings = @(foreach ($k in $s.Keys) { , @($k, [string]$s[$k]) }) }
}

# profile\from: an install, exported here to profile\powershell.jaxeprofile. profile\to: one that gets what the other
# launcher exported to profile\launcher.jaxeprofile.
function Enter-Install([string]$name) {
    $script:Root = Join-Path $Cases "profile/$name/jaxe"
    $script:Bin = Join-Path $Root 'bin'
    $script:Ini = Join-Path $Root 'jaxe.ini'
    $script:ProfFile = Join-Path $Root 'profiles.json'
    $env:LOCALAPPDATA = Join-Path $Cases "profile/$name/local"
    $script:DataRoot = Join-Path $env:LOCALAPPDATA 'jaxe/data'
    Load-Settings
}
$s = Enter-Install 'from'
Export-PortableProfile (Join-Path $Cases 'profile/powershell.jaxeprofile') $s
$s = Enter-Install 'to'
[void](Import-PortableProfile (Join-Path $Cases 'profile/launcher.jaxeprofile') $s)
