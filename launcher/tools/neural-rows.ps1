# The -Picks part of neural.ps1: what the rows of the pages Neural and Frame generation show, offer and count for some
# settings, by the PowerShell launcher's own functions with stand-ins for its controls.
foreach ($name in 'Resolve-AmdNrQuick', 'Test-NeuralRow', 'Get-NeuralChoices', 'Update-NeuralView', 'Remove-Star') {
    . (New-Piece (Find-Function $name).Extent.Text)
}
. (New-Piece (Find-Function 'Set-Val').Extent.Text.Replace('[Windows.FrameworkElement]', '[psobject]'))
# The part of Show-Tier that marks and counts changed settings.
$count = (Find-Function 'Show-Tier').Find({ param($n) $n -is [Management.Automation.Language.ForEachStatementAst] -and $n.Condition.Extent.Text -eq '$script:uiRows.Values' }, $true)
$count = New-Piece $count.Extent.Text
# What Invoke-RowChanged finds missing after a pick.
$need = (Find-Function 'Invoke-RowChanged').FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -like 'need*' }, $true)
$need = New-Piece ((@($need) | ForEach-Object { $_.Extent.Text }) -join "`n")

function Test-AmdNr { $pick.installed -contains 'suite' }
function Test-AmdNrMochi { $pick.installed -contains 'mochi' }
function Test-Xess { $pick.installed -contains 'xess' }
function Get-OptDisplay($key, $value) { $value }
function Get-HelpHint { '' }
function T($key) { $key }
function New-Control { [pscustomobject]@{ Visibility = 'Visible'; Text = ''; IsEnabled = $true; IsChecked = $false; SelectedItem = $null; Items = @() } }

$given = [IO.File]::ReadAllText($Picks) | ConvertFrom-Json
$pNr = @{ Sections = @() }
$help = @{ AmdNrQuickPreset = 'help.AmdNrQuickPreset' }
$LinkedUw = @()
$results = foreach ($pick in $given.picks) {
    $s = [ordered]@{ Resolution = ''; Ultrawide = 'Off' }
    foreach ($p in $pick.settings.PSObject.Properties) { $s[$p.Name] = $p.Value }
    $hw = @{ IsAMD = $pick.amd; Gen = $pick.generation }
    $boxes = @{}; $choices = @{}; $keyPage = @{}
    $script:uiRows = [ordered]@{}; $script:nrOverrides = @{}; $script:uiSetting = $false; $script:searchActive = $true
    $nrStatusCard = New-Control; $nrManagedHint = New-Control
    foreach ($row in $given.rows) {
        $choices[$row.key] = [string[]]$(if ($row.key -eq 'AmdNrQuickNr') { Get-NeuralChoices } else { $row.choices })
        $keyPage[$row.key] = $row.page
        $box = New-Control
        $box.Items = @($choices[$row.key] | ForEach-Object { [pscustomobject]@{ Tag = $_; Content = $_; Visibility = 'Visible' } })
        $boxes[$row.key] = $box
        $script:uiRows[$row.key] = [pscustomobject]@{ Key = $row.key; Kind = $row.kind; Base = $row.base; Sec = 'x'; Changed = $false; Dot = $null; Hint = $null }
    }
    # A row without its control puts what it would show into the settings, as at the start of the launcher.
    $controls = $boxes; $boxes = @{}
    foreach ($key in @($controls.Keys)) { Set-Val $key }
    $boxes = $controls
    foreach ($key in @($boxes.Keys)) { Set-Val $key }
    Update-NeuralView
    # The card and its remark are gone while searching, the rows are not.
    $script:searchActive = $false
    Update-NeuralView
    $modCount = @{}
    . $count
    $rows = [ordered]@{}
    foreach ($row in $given.rows) {
        $box = $boxes[$row.key]
        $rows[$row.key] = [ordered]@{
            visible = $row.page -ne 'Neural' -or [bool](Test-NeuralRow $row.key)
            enabled = $box.IsEnabled
            shown = $(if ($row.kind -eq 'toggle') { @('Off', 'On')[[int]$box.IsChecked] } else { $box.SelectedItem.Content })
            offered = @($box.Items | Where-Object Visibility -eq 'Visible' | ForEach-Object Content)
            changed = $script:uiRows[$row.key].Changed
        }
    }
    $saved = $s
    $s = Resolve-AmdNrQuick $s $hw
    . $need
    $resolved = $s; $s = $saved
    [ordered]@{
        rows = $rows
        card = $nrStatusCard.Visibility -eq 'Visible'
        hint = $nrManagedHint.Visibility -eq 'Visible'
        help = $help.AmdNrQuickPreset
        missing = [bool]($needCore -or $needMochi -or $needXessPop)
        resolved = $resolved
    }
}
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
ConvertTo-Json @($results) -Depth 9 -Compress
