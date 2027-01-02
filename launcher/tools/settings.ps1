# Runs the PowerShell launcher's own Load-Settings, and its Save-Settings with -Save, on a jaxe.ini.
# src-tauri/tests/parity.rs compares the result with what this launcher makes of the same file.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Ini,
    # Gets the settings as JSON: a list of [key, value] in the order of $Defaults.
    [Parameter(Mandatory)][string]$Out,
    # Changes to make before saving, as "Key=value".
    [string]$Set = '',
    [switch]$Save
)
. (Join-Path $PSScriptRoot 'source.ps1')

foreach ($name in 'Load-Settings', 'Save-Settings', 'Get-UserSwitches') { . (New-Piece (Find-Function $name).Extent.Text) }
foreach ($name in 'Defaults', 'LinkedUw') {
    $piece = $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
    . (New-Piece $piece.Extent.Text)
}
# What the two functions reach outside themselves: the window, and the look for a game folder beside the install.
$NoGui = $false
$Root = Split-Path -Parent $Ini
$script:Ini = $Ini
$script:savedExtra = $null
function Read-TitleInfo { $null }
function Set-Title { $false }

$s = Load-Settings
if ($Set) { $key, $value = $Set -split '=', 2; $s[$key] = $value }
if ($Save) { Save-Settings $s }
$list = [object[]]@(foreach ($k in $s.Keys) { , [string[]]@($k, [string]$s[$k]) })
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject $list -Depth 3 -Compress), (New-Object Text.UTF8Encoding $false))
