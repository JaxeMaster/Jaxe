# Runs functions of the PowerShell launcher's Play page, taken from its source, over the cases src-tauri/src/play/parity.rs
# made, and prints what they answer. One start for all of them.
param(
    [Parameter(Mandatory)][string]$Release,
    # JSON: for each kind a list of cases.
    [Parameter(Mandatory)][string]$Cases
)
. (Join-Path $PSScriptRoot 'source.ps1')
# As the launcher runs: a property that is missing is $null.
Set-StrictMode -Off

$names = 'Get-LastSession', 'Get-Series', 'Get-SeriesProfile', 'Get-Profile', 'Get-TitleDisplayName', 'Sync-DiscordPresence',
    'Load-Settings', 'Save-Settings', 'Get-UserSwitches', 'Read-Form', 'Set-Val', 'Get-Val', 'Remove-Star', 'Get-LangKey', 'Get-LangLabel',
    'Get-ProfileSlots', 'Write-ProfileSlots', 'Save-ProfileSlot', 'Restore-ProfileSlot', 'Update-ProfileHardware', 'Update-ProfCardTexts'
foreach ($name in $names) { . (New-Piece (Find-Function $name).Extent.Text) }
foreach ($name in 'Defaults', 'LinkedUw', 'SeriesProfiles', 'DiscordAppId', 'DiscordAssetKey', 'LangShow') {
    $piece = $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
    . (New-Piece $piece.Extent.Text)
}
# A script block written in place, by what is in it.
function Find-Block($root, [string]$has) {
    $hit = $root.FindAll({ param($n) $n -is [Management.Automation.Language.ScriptBlockExpressionAst] }, $true) | Where-Object { $_.Extent.Text.Contains($has) } | Select-Object -Last 1
    if (!$hit) { throw "The launcher has no block with $has" }
    (New-Piece $hit.ScriptBlock.EndBlock.Extent.Text), $hit.ScriptBlock
}

# The window around them. No row is built but Resolution, so Set-Val and Read-Form work on $s alone for the others.
$NoGui = $false
$script:savedExtra = $null
$xt = $null; $gt = $null; $boxes = @{}; $uiSlotNote = @{}; $choices = @{}
$script:uiRows = @{}; $script:nrOverrides = @{}
$script:said = New-Object Collections.ArrayList
$schema = [IO.File]::ReadAllText((Join-Path $PSScriptRoot '../schema/settings.json')) | ConvertFrom-Json
foreach ($row in $schema.pages.sections.rows) {
    if (!$row.choices.Count) { continue }
    $choices[$row.key] = [string[]]$row.choices; $script:uiRows[$row.key] = @{ Kind = ''; Base = $row.base }
}
$choices.AmdNrQuickNr += 'Native Mochi' # Which pnpm sync leaves out.
function TL($key, $en) { $en }
function Show-Toast($text, $glyph) { [void]$script:said.Add("$glyph $text") }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') { [void]$script:said.Add("$icon $text"); 'OK' }
function Read-TitleInfo { $null }
function Set-Title { $false }
function Test-OldEngine { $false }
function Set-SliderState($rec, $value) { $rec.State = $value }
function Show-Tier { }
function Update-SlotButtons { }
function Start-CardNameFx { }

Add-Type -TypeDefinition @'
namespace jaxeLauncher {
public static class DiscordPresence {
    public static string Json;
    public static void Start(string id, string json) { Json = json; }
    public static void Disable() { Json = null; }
}
}
'@

# An install's settings as the window has them after it opened.
function Open-Install([string]$folder) {
    $script:Root = $folder; $script:Ini = Join-Path $folder 'jaxe.ini'; $script:ProfFile = Join-Path $folder 'profiles.json'
    $script:s = Load-Settings
    $script:xt = [pscustomobject]@{ Text = $script:s.Extra }
    $script:savedExtra = $script:s.Extra
    $script:boxes = @{}
    foreach ($key in @($choices.Keys)) { Set-Val $key }
    # The list of sizes stands for two settings, and only a control shows how it does. A slider's needs no window.
    $script:uiRows.Resolution.Kind = 'slider'
    $script:boxes.Resolution = @{ Tag = 'Resolution' }
    Set-Val 'Resolution'
    $script:said.Clear()
}

$in = [IO.File]::ReadAllText($Cases) | ConvertFrom-Json
$out = [ordered]@{}

$out.sessions = @(foreach ($folder in $in.sessions) {
    $last = Get-LastSession $folder
    if (!$last) { 'none'; continue }
    [ordered]@{
        when = $last.When.ToString('s'); minutes = $last.Minutes; avg = $last.Avg; busy = $last.Busy; freezes = [long]$last.Freezes; hitches = $last.Hitches
    }
})

# The cards as the window makes them, with a short text, and the lines of Show-Tier that say which one is on.
$hwT2 = @{}; $genChip = @{ Label = @{} }; $vramChip = @{ Label = @{} }
$script:uiProfCards = @(foreach ($name in $SeriesProfiles) {
    [pscustomobject]@{ Tag = $name; TextHolder = @{ Text = "$name`nabout" }; NameTb = @{}; DescTb = @{}; HardwareBadge = @{} }
})
$tier = Find-Function 'Show-Tier'
$chosen = @(foreach ($start in '$prof = Get-SeriesProfile $hw $s', "if (`$prof -eq 'RX 400/500')") {
    $piece = $tier.Find({ param($n) $n -is [Management.Automation.Language.StatementAst] -and $n.Extent.Text.StartsWith($start) }, $true)
    if (!$piece) { throw "Show-Tier has no: $start" }
    New-Piece $piece.Extent.Text
})
$out.profiles = @(foreach ($case in $in.profiles) {
    $hw = $case.hw
    $s = @{ Profile = $case.profile; ProfileRules = $case.rules }
    foreach ($piece in $chosen) { . $piece }
    Update-ProfCardTexts
    $on = @($script:uiProfCards | Where-Object { [string]$_.Tag -eq [string]$prof } | ForEach-Object Tag)
    $own = @($script:uiProfCards | Where-Object { $_.HardwareBadge.Visibility -eq 'Visible' } | ForEach-Object Tag)
    $other = $script:uiProfCards[-1]
    , @((Get-Series $hw), $on, (Get-Profile $hw $s), $own, "$($other.NameTb.Text): $($other.DescTb.Text)")
})

$out.presence = @(foreach ($case in $in.presence) {
    $hw = @{ Gpu = ''; VramGB = $case.vram; RamGB = 32 }
    $s = @{ DiscordPresence = $case.setting; GameDir = $case.folder; ProfileRules = 'Updated' }
    $Version = '2026.12.24.1'
    $script:discordSig = ''; $script:discordState = $case.state; $script:discordSince = [DateTimeOffset]::FromUnixTimeSeconds($case.since).LocalDateTime
    $script:gameRunning = $case.running; $script:gameStart = if ($case.running) { $script:discordSince }
    [jaxeLauncher.DiscordPresence]::Json = $null
    Sync-DiscordPresence
    [string][jaxeLauncher.DiscordPresence]::Json
})

$null, $scan = Find-Block (Find-Function 'Update-Status') 'EnumerateFileSystemInfos'
$scan = New-Piece $scan.Extent.Text.Trim('{', '}')
$out.scans = @(foreach ($case in $in.scans) {
    $found = & $scan $case.cache $case.root $case.bin
    $sizes = $found.Sizes
    [ordered]@{ cache = $(if ($sizes) { [ordered]@{ shaders = $sizes.Shaders; pipelines = $sizes.Pipelines; dstorage = $sizes.DStorage; other = $sizes.Other } }); dll = $found.Dll; luau = $found.Luau }
})

$out.slots = @(foreach ($case in $in.slots) {
    Open-Install $case.root
    if ($case.act -eq 'save') { Save-ProfileSlot $case.slot } else { Restore-ProfileSlot $case.slot }
    [string]$script:said[0]
})

$pick, $null = Find-Block $main '$s.Profile = if ($this.Tag'
$out.picks = @(foreach ($case in $in.picks) {
    Open-Install $case.root
    $script:ready = $true; $script:uiSetting = $false
    $hw = @{ Gen = $case.gen }
    $this = [pscustomobject]@{ Tag = $case.series; NameTb = [pscustomobject]@{ Text = $case.series } }
    . $pick
    Save-Settings $s
    [string]$script:said[0]
})
ConvertTo-Json -InputObject $out -Depth 6 -Compress
