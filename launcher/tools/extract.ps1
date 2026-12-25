# Reads the settings, pages, themes and texts of the PowerShell launcher from its source, without starting it.
#
# release\jaxe.ps1 stays the reference while both launchers ship. This script parses it, evaluates only the statements
# that declare data (New-UiPage, Add-Choice, $Defaults, ...) with small recording stubs, and writes one JSON file.
# tools/sync.mjs turns that into schema/settings.json and src/locales/*.json. Works in Windows PowerShell 5.1 and in
# PowerShell 7 on any system.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')

function Get-FirstCommand($assignment) {
    $c = $assignment.Right.Find({ param($n) $n -is [Management.Automation.Language.CommandAst] }, $false)
    if ($c) { $c.GetCommandName() } else { '' }
}

# ---- the stubs: what the real builders are called with, recorded ----
$pages = New-Object Collections.ArrayList
$rows = [ordered]@{}
$tools = New-Object Collections.ArrayList
$choices = @{}
$i18n = @{}
function Set-English([string]$key, [string]$text, [bool]$replace = $false) {
    if ($replace -or -not $script:i18n['English'].ContainsKey($key)) { $script:i18n['English'][$key] = $text }
}
function New-UiPage([string]$key, [string]$sub, [string]$glyph, [bool]$settings = $false) {
    Set-English "page.$key.title" $key
    Set-English "page.$key.sub" $sub
    $page = @{ key = $key; icon = $glyph; settings = $settings; sections = (New-Object Collections.ArrayList) }
    [void]$script:pages.Add($page)
    $page
}
function New-UiSection($page, [string]$title) {
    Set-English "sec.$title" $title
    $section = @{ title = $title; rows = (New-Object Collections.ArrayList) }
    [void]$page.sections.Add($section)
    $section
}
function New-UiRow($section, [string]$label, [string]$key, $kind = 'text') {
    Set-English "lbl.$key" $label $true
    $row = [pscustomobject]@{ Key = $key; Kind = $kind; Combo = $false; Swatch = $false; Choices = @() }
    [void]$section.rows.Add($row)
    $script:rows[$key] = $row
    $row
}
function Add-Choice($section, [string]$label, [string]$key, $items, [switch]$Combo, [switch]$Swatch) {
    $row = New-UiRow $section $label $key 'choice'
    $row.Combo = [bool]$Combo; $row.Swatch = [bool]$Swatch
    $row.Choices = [string[]]$items
    $script:choices[$key] = [string[]]$items
}
function Add-Slider($section, [string]$label, [string]$key, $items) {
    $row = New-UiRow $section $label $key 'slider'
    $row.Choices = [string[]]$items
    $script:choices[$key] = [string[]]$items
}
function Add-Tool([string]$group, [string]$glyph, [string]$caption, [string]$desc, $action) {
    Set-English "tool.$caption" $caption
    Set-English "tooldesc.$caption" $desc
    [void]$script:tools.Add(@{ group = $group; icon = $glyph; name = $caption })
}

# ---- the declarations, in the order of the file ----
# A card on which every optional choice is offered (Get-NeuralChoices).
$hw = @{ IsAMD = $true; Gen = 'RDNA4' }
$s = @{ Language = 'English'; AmdNrQuickNr = 'Off' }
$script:uiCtlW = 380
$data = 'Defaults', 'Star', 'LinkedUw', 'LinkedFov', 'LinkedSharpening', 'FlareChoices', 'gainSteps', 'LangShow', 'i18n', 'help', 'uiThemes', 'FixList', 'FixListKeys', 'FluxerUrl', 'logMods'
$builders = 'New-UiPage', 'New-UiSection', 'New-UiRow'
$adders = 'Add-Choice', 'Add-Slider', 'Add-Tool'
. (New-Piece (Find-Function 'Get-NeuralChoices').Extent.Text)

$assignments = @($main.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true) | Where-Object { -not (Test-Nested $_ $main) })
$commands = @($main.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] }, $true) | Where-Object { $_.GetCommandName() -in $adders -and -not (Test-Nested $_ $main) })
# English texts filled in by a loop: the whole loop.
function Get-Loop($node) {
    for ($p = $node.Parent; $p; $p = $p.Parent) { if ($p -is [Management.Automation.Language.ForEachStatementAst]) { return $p } }
    $null
}
$pieces = @(foreach ($a in $assignments) {
    $name = Get-Target $a
    $loop = Get-Loop $a
    if ($loop) { if ($name -eq 'i18n') { $loop } }
    elseif ($name -in $data -or $name -clike 'Lang[A-Z]*' -or $name -clike 'AmdNr*Ver' -or (Get-FirstCommand $a) -in $builders) { $a }
}) + $commands | Sort-Object { $_.Extent.StartOffset }
foreach ($piece in $pieces) {
    try { . (New-Piece $piece.Extent.Text) | Out-Null }
    catch { throw "jaxe.ps1:$($piece.Extent.StartLineNumber): $($_.Exception.Message)" }
}
foreach ($fix in $FixList) {
    Set-English "fix.$($fix.K).title" $fix.T
    Set-English "fix.$($fix.K).desc" $fix.D
}
# The Changelog's text about the launcher itself.
Set-English 'log.mods' ($script:logMods -replace "`r`n", "`n")

# ---- which control a row gets: the conditions of New-ChoiceControl itself ----
$build = Find-Function 'New-ChoiceControl'
$fork = $build.Body.EndBlock.Statements | Where-Object {
    $_ -is [Management.Automation.Language.IfStatementAst] -and $_.Clauses[0].Item1.Extent.Text -eq '$Swatch'
} | Select-Object -First 1
if (!$fork) { throw 'New-ChoiceControl no longer picks its control with "if ($Swatch)"' }
$prepare = New-Piece (@($build.Body.EndBlock.Statements | Where-Object { $_.Extent.StartOffset -lt $fork.Extent.StartOffset } | ForEach-Object { $_.Extent.Text }) -join "`n")
function Get-Kind($block) {
    $m = [regex]::Match($block.Extent.Text, "\`$rec\.Kind = '(\w+)'")
    if (!$m.Success) { throw 'A control in New-ChoiceControl sets no $rec.Kind' }
    $m.Groups[1].Value
}
foreach ($rec in @($rows.Values | Where-Object { $_.Kind -eq 'choice' })) {
    . $prepare
    $kind = $null
    foreach ($clause in $fork.Clauses) {
        if (. (New-Piece $clause.Item1.Extent.Text)) { $kind = Get-Kind $clause.Item2; break }
    }
    $rec.Kind = if ($kind) { $kind } else { Get-Kind $fork.ElseClause }
}
. (New-Piece (Find-Function 'Get-BaseVal').Extent.Text)

# ---- the sidebar's group headings ----
$heading = (Find-Function 'New-NavItem').Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'grp' }, $true)
$headings = @{}
foreach ($page in $pages) {
    $pg = [pscustomobject]@{ Key = $page.key }
    . (New-Piece $heading.Extent.Text)
    if ($grp) { $headings[$page.key] = $grp[0]; Set-English $grp[0] $grp[1] }
}

# ---- the Keybinds and Switches references ----
$keybinds = New-Object Collections.ArrayList
function New-GuideCard([string]$title, $pairs, [int]$keyWidth = 170) {
    Set-English "g.$title" $title
    foreach ($pair in $pairs) { foreach ($text in $pair) { Set-English "g.$text" $text } }
    [void]$script:keybinds.Add(@{ title = $title; keyWidth = $keyWidth; keys = [object[]]@($pairs | ForEach-Object { , [string[]]$_ }) })
}
$guide = Find-Function 'Show-ControlsGuide'
foreach ($a in $guide.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true)) {
    if ($a.Right.Extent.Text.StartsWith('@(')) { . (New-Piece $a.Extent.Text) }
}
foreach ($c in $guide.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'New-GuideCard' }, $true)) {
    . (New-Piece $c.Extent.Text)
}
$guide = Find-Function 'Show-SwitchesGuide'
$pieces = @{}
foreach ($a in $guide.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true)) {
    if ((Get-Target $a) -in 'swFallback', 'swRows') { $pieces[(Get-Target $a)] = New-Piece $a.Extent.Text }
}
. $pieces.swFallback
# Some rows are only there for some graphics cards: the list as each kind of card has it, then all rows together.
$lists = [ordered]@{}
$own = $hw
foreach ($generation in 'RDNA4', 'RDNA3.5', 'RDNA3', 'RDNA2', 'Polaris', 'Other') {
    $hw = @{ IsAMD = $true; Gen = $generation }
    . $pieces.swRows
    $lists[$generation] = $swRows
}
$hw = $own
$rows = New-Object Collections.ArrayList
foreach ($list in $lists.Values) {
    $known = @($rows | ForEach-Object { $_[0] })
    for ($i = 0; $i -lt $list.Count; $i++) { if ($list[$i][0] -notin $known) { $rows.Insert($i, $list[$i]) } }
}
$switches = @(foreach ($r in $rows) {
    Set-English "sw.$($r[0])" $r[2]
    $switch = [ordered]@{ name = [string]$r[0]; example = [string]$r[1]; unset = [string]$script:swFallback[$r[0]] }
    $having = @($lists.Keys | Where-Object { @($lists[$_] | ForEach-Object { $_[0] }) -contains $r[0] })
    if ($having.Count -lt $lists.Count) { $switch.generations = [string[]]$having }
    $switch
})

# ---- English texts written in place: TL 'key' 'text' and Reg-T $control 'key' 'text' ----
# Only plain strings. TL prefers the table, so a key that is already there keeps its text.
function Get-Literal($node) {
    if ($node -is [Management.Automation.Language.StringConstantExpressionAst]) { return $node.Value }
    if ($node -is [Management.Automation.Language.ExpandableStringExpressionAst] -and !$node.NestedExpressions.Count) { return $node.Value }
    $null
}
foreach ($ast in @($main) + $parts) {
    foreach ($c in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -in 'TL', 'Reg-T' }, $true)) {
        $at = if ($c.GetCommandName() -eq 'TL') { 1 } else { 2 }
        if ($c.CommandElements.Count -lt $at + 2) { continue }
        $key = Get-Literal $c.CommandElements[$at]; $text = Get-Literal $c.CommandElements[$at + 1]
        if ($key -and $text) { Set-English $key $text }
    }
}

# ---- the translations, through the launcher's own loader ----
$loader = Find-Function 'Initialize-LauncherLanguage'
. (New-Piece $loader.Extent.Text)
$codes = @{}
foreach ($clause in $loader.Find({ param($n) $n -is [Management.Automation.Language.SwitchStatementAst] }, $true).Clauses) {
    $name = . (New-Piece $clause.Item1.Extent.Text)
    $codes[$name] = [regex]::Match($clause.Item2.Extent.Text, 'lang-(\w+)\.ps1').Groups[1].Value
}
$languages = New-Object Collections.ArrayList
$locales = [ordered]@{ en = $i18n['English'] }
foreach ($name in $LangShow.Keys) {
    $code = if ($name -eq 'English') { 'en' } else { $codes[$name] }
    if (!$code) { throw "No translation file for $name" }
    [void]$languages.Add(@{ name = $name; label = $LangShow[$name]; code = $code })
    if ($code -ne 'en') {
        Initialize-LauncherLanguage $name
        $locales[$code] = $i18n[$name]
    }
}

# ---- out ----
$roles = 'Bg', 'Side', 'Surface', 'Surface2', 'Surface3', 'Line', 'Line2', 'Text', 'Muted', 'Faint', 'Accent', 'Accent2', 'AccentFg'
$real = (Find-Function 'Set-UiTheme').Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'roles' }, $true)
if (((. (New-Piece $real.Right.Extent.Text)) -join ' ') -cne ($roles -join ' ')) { throw 'The theme colours changed their order' }
$result = [ordered]@{
    defaults = [object[]]@(foreach ($k in $Defaults.Keys) { , [string[]]@($k, [string]$Defaults[$k]) })
    ultrawide = [string[]]@($LinkedUw.Keys)
    themes = [object[]]@(foreach ($name in $script:uiThemes.Keys) {
        $colors = [ordered]@{}
        for ($i = 0; $i -lt $roles.Count; $i++) { $colors[$roles[$i]] = $script:uiThemes[$name][$i] }
        [ordered]@{ name = $name; colors = $colors }
    })
    languages = [object[]]@($languages | ForEach-Object { [ordered]@{ name = $_.name; label = $_.label; code = $_.code } })
    pages = [object[]]@(foreach ($page in $pages) {
        $o = [ordered]@{ key = $page.key; icon = $page.icon; settings = $page.settings }
        if ($headings.ContainsKey($page.key)) { $o.heading = $headings[$page.key] }
        $o.sections = [object[]]@(foreach ($section in $page.sections) {
            [ordered]@{ title = $section.title; rows = [object[]]@(foreach ($row in $section.rows) {
                [ordered]@{ key = $row.Key; kind = $row.Kind; base = [string](Get-BaseVal $row.Key); choices = [string[]]@($row.Choices) }
            }) }
        })
        $o
    })
    tools = [object[]]@($tools | ForEach-Object { [ordered]@{ group = $_.group; icon = $_.icon; name = $_.name } })
    # A fix sets switches (name, value) or settings (key, value for on, value for off).
    fixes = [object[]]@(foreach ($fix in $FixList) {
        [ordered]@{ key = $fix.K; icon = $fix.G
            switches = [object[]]@(if ($fix.ContainsKey('Sw')) { foreach ($k in $fix.Sw.Keys) { , [string[]]@($k, $fix.Sw[$k]) } })
            settings = [object[]]@(if ($fix.ContainsKey('Set')) { foreach ($k in $fix.Set.Keys) { , [string[]]@($k, $fix.Set[$k][0], $fix.Set[$k][1]) } })
        }
    })
    switchLists = [string[]]$FixListKeys
    keybinds = [object[]]@($keybinds | ForEach-Object { [ordered]@{ title = $_.title; keyWidth = $_.keyWidth; keys = $_.keys } })
    switches = [object[]]@($switches)
    community = $FluxerUrl
    locales = $locales
}
[IO.File]::WriteAllText($Out, ($result | ConvertTo-Json -Depth 12 -Compress), (New-Object Text.UTF8Encoding $false))
