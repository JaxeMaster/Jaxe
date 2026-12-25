# Runs the PowerShell launcher's own code of the Fixes page over sample situations: flicker protection, the state of
# every fix, what its buttons do and what the last game's log says. src-tauri/src/fixes/tests.rs compares.
param(
    [Parameter(Mandatory)][string]$Release,
    # The situations as JSON: [{ hw, set, launch, old, relay, trial, running, session, shown, click }].
    [Parameter(Mandatory)][string]$Cases,
    # A folder of installs with logs, one for each game to read.
    [Parameter(Mandatory)][string]$Games,
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')

# ---- stand-ins: a control is what it was told ----
function New-Fake { [pscustomobject]@{ Tag = $null; Text = ''; Style = ''; Visibility = ''; Background = ''; Label = [pscustomobject]@{ Text = '' }; ToolTip = '' } }
function Sty($name) { $name }
function Res($element, $property, $name) { if ($element.PSObject.Properties[$property]) { $element.$property = $name } }
function T($key) { $key }
function TL($key, $en) { if ($key -like '*Ignored') { "$key {0}" } else { $key } }
function Show-Toast($text, $glyph) { $script:said = $text }
function Get-Launch($hw, $s) { $script:launch }
function Test-OldEngine { $script:case.old }
function Set-Val { }
function Read-Form { $s.Extra = $xt.Text.Trim() }
function Save-Settings { }
function Show-Tier { }
function Sync-FromGame { }

foreach ($name in 'Remove-Star', 'Get-FlickerPlan', 'Set-FlickerPlan', 'Update-FlickerCard', 'Invoke-FlickerChoice', 'Get-ExtraItems', 'Set-ExtraItems',
    'Test-ExtraSwitch', 'Add-ExtraSwitch', 'Remove-ExtraSwitch', 'Set-FixSetting', 'Test-Fix', 'Update-FixRows', 'Get-LastSession') {
    . (New-Piece (Find-Function $name).Extent.Text)
}
foreach ($a in $main.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true)) {
    if ((Get-Target $a) -in 'FixList', 'FixListKeys') { . (New-Piece $a.Extent.Text) }
}
# What a click on Apply ($fxAb) and on Reset ($fxRb) runs.
# They draw the rows again after it, which is compared on its own and would take most of the time here.
$clicks = @{}
foreach ($call in $main.FindAll({ param($n) $n -is [Management.Automation.Language.InvokeMemberExpressionAst] -and $n.Member.Extent.Text -eq 'Add_Click' }, $true)) {
    $button = $call.Expression.Extent.Text
    if ($button -in '$fxAb', '$fxRb') { $clicks[$button] = New-Piece ($call.Arguments[0].ScriptBlock.EndBlock.Extent.Text -replace 'Update-FixRows;?', '') }
}
if ($clicks.Count -ne 2) { throw 'The buttons of the fixes are made in another way now' }
Set-StrictMode -Off

$xt = New-Fake; $flickerCard = New-Fake; $flickerTitle = New-Fake; $flickerText = New-Fake
$flickerButtons = @{}
foreach ($id in 'Auto', 'Off', 'Aggressive', 'try', 'keep', 'cancel', 'undo') { $flickerButtons[$id] = New-Fake }
$script:sessionTip = New-Fake; $script:sessionTip.Tag = 'plain'
$fixRows = @(foreach ($fix in $FixList) {
    [pscustomobject]@{ Fix = $fix; Title = New-Fake; Description = New-Fake; State = New-Fake; Apply = New-Fake; Reset = New-Fake; Card = New-Fake }
})
$page = [pscustomobject]@{ Key = 'Fixes'; Badge = New-Fake; BadgeText = New-Fake }
$script:uiPages = @($page)

function ConvertTo-Table($object) {
    $table = @{}
    foreach ($p in $object.PSObject.Properties) { $table[$p.Name] = $p.Value }
    $table
}
# The settings and the plan of a situation, as new.
function Reset-Case {
    $script:s = ConvertTo-Table $case.set
    $script:xt.Text = $s.Extra
    $script:hw = $case.hw
    $l = $case.launch
    $script:launch = [pscustomobject]@{ Env = ConvertTo-Table $l.Env; Game = ConvertTo-Table $l.Game; Cmd = @($l.Cmd); FlickerEngine = $l.FlickerEngine
        LightingAvailable = $l.LightingAvailable; LightingDefault = $l.LightingDefault; LightingConflicts = @($l.LightingConflicts); NvidiaMeshAvailable = $l.NvidiaMeshAvailable }
    $script:flickerTrial = $case.trial
}
function Get-Changes {
    $changes = [ordered]@{}
    foreach ($key in @($s.Keys | Sort-Object)) { if ($s[$key] -cne $case.set.$key) { $changes[$key] = $s[$key] } }
    $changes
}

$results = @(foreach ($case in (ConvertFrom-Json ([IO.File]::ReadAllText($Cases)))) {
    $script:case = $case
    $env:LARP_ASTRA_RETICLE_RELAY = $case.relay
    $script:gameRunning = $case.running
    $script:flickerSession = if ($case.session) { [pscustomobject]@{ ShadowKey = $case.session.key; ShadowState = $case.session.state; RepeatedDips = $case.session.dips } }

    Reset-Case
    Update-FixRows
    $rows = @(foreach ($row in $fixRows) {
        [ordered]@{ key = $row.Fix.K; state = $row.State.Label.Text; on = $row.State.Background -eq 'GoodSoftBrush'
            apply = if ($row.Apply.Visibility -eq 'Visible' ) { if ($row.Apply.Label.Text) { $row.Apply.Label.Text } else { 'ui.apply' } } else { '' }
            reset = $row.Reset.Visibility -eq 'Visible'; hidden = $row.Card.Visibility -eq 'Collapsed'; text = $row.Description.Text }
    })
    $card = [ordered]@{ visible = $flickerCard.Visibility -eq 'Visible'; key = [string]$flickerCard.Tag; title = $flickerTitle.Text; text = $flickerText.Text
        mode = [string]@($flickerButtons.Keys | Where-Object { $flickerButtons[$_].Style -eq 'BtnAccent' }); tip = $script:sessionTip.Text
        acts = [string[]]@('try', 'keep', 'cancel', 'undo' | Where-Object { $flickerButtons[$_].Visibility -eq 'Visible' }) }
    $count = [string]$page.BadgeText.Text

    $line = "$(Set-FlickerPlan $hw $s $launch)"
    $game = [ordered]@{}
    foreach ($key in @($launch.Game.Keys | Sort-Object)) { $game[$key] = $launch.Game[$key] }

    $edits = @(foreach ($button in '$fxAb', '$fxRb') {
        if (!$case.click) { break }
        foreach ($row in $fixRows) {
            Reset-Case; $script:said = ''
            $this = [pscustomobject]@{ Tag = $row.Fix }
            . $clicks[$button]
            [ordered]@{ fix = $row.Fix.K; reset = $button -eq '$fxRb'; changes = Get-Changes; said = $script:said }
        }
    })
    $choices = @(foreach ($id in 'Auto', 'Off', 'Aggressive', 'try', 'keep', 'cancel', 'undo') {
        Reset-Case; $flickerCard.Tag = $case.shown
        Invoke-FlickerChoice $id
        [ordered]@{ choice = $id; changes = Get-Changes; trial = [string]$script:flickerTrial }
    })
    [ordered]@{ rows = $rows; count = $count; card = $card; line = $line; game = $game; edits = $edits; choices = $choices }
})

$sessions = @(foreach ($folder in Get-ChildItem -LiteralPath $Games -Directory | Sort-Object Name) {
    $session = Get-LastSession $folder.FullName
    [ordered]@{ name = $folder.Name; key = [string]$session.ShadowKey; state = [string]$session.ShadowState; dips = [bool]$session.RepeatedDips }
})
[IO.File]::WriteAllText($Out, ([ordered]@{ cases = $results; sessions = $sessions } | ConvertTo-Json -Depth 8 -Compress), (New-Object Text.UTF8Encoding $false))
