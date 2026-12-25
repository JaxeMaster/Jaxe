# Works the settings rows of the PowerShell launcher as a player would: its own page definitions, controls, Get-Val,
# Set-Val, Read-Form, Invoke-RowChanged and Show-Tier, over stand-ins for the WPF classes they use. tests/rows.test.mjs
# compares what comes out with this launcher's rows.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Out,
    # The situations for Show-Tier as JSON: [{ set: { key: value }, old, flare, starburst }].
    [Parameter(Mandatory)][string]$States,
    # A language besides English to read the choices in.
    [string]$Language = 'Deutsch'
)
. (Join-Path $PSScriptRoot 'source.ps1')

# ---- stand-ins for WPF: values and events, nothing to see ----
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
namespace Windows {
    public class FrameworkElement {
        public object Tag { get; set; } public object Style { get; set; } public object Content { get; set; }
        public object Text { get; set; } public object ToolTip { get; set; } public object Label { get; set; }
        public object Width { get; set; } public object Height { get; set; } public object MinWidth { get; set; }
        public object Margin { get; set; } public object Opacity { get; set; } public object FontFamily { get; set; }
        public object TextAlignment { get; set; } public object HorizontalAlignment { get; set; }
        public object VerticalAlignment { get; set; } public object BorderThickness { get; set; }
        public object Fill { get; set; } public object Stroke { get; set; } public object StrokeThickness { get; set; }
        public object Child { get; set; }
        public List<object> Children = new List<object>();
        private object visibility = "Visible"; public object Visibility { get { return visibility; } set { visibility = value; } }
        private bool enabled = true; public bool IsEnabled { get { return enabled; } set { enabled = value; } }
        public event EventHandler Click; public void Press() { if (Click != null) Click(this, EventArgs.Empty); }
        public event EventHandler PreviewKeyDown; public event EventHandler PreviewMouseLeftButtonDown;
        public void Down() { if (PreviewMouseLeftButtonDown != null) PreviewMouseLeftButtonDown(this, EventArgs.Empty); }
        public void Key() { if (PreviewKeyDown != null) PreviewKeyDown(this, EventArgs.Empty); }
    }
}
namespace Windows.Shapes { public class Ellipse : Windows.FrameworkElement { } }
namespace Windows.Controls {
    public class Grid : Windows.FrameworkElement { }
    public class ListBoxItem : Windows.FrameworkElement { }
    public class ComboBoxItem : Windows.FrameworkElement { }
    public class Selector : Windows.FrameworkElement {
        public List<object> Items = new List<object>();
        private object picked;
        public event EventHandler SelectionChanged;
        public int SelectedIndex { get { return Items.IndexOf(picked); } }
        public object SelectedItem {
            get { return picked; }
            set {
                var one = value is System.Management.Automation.PSObject ? ((System.Management.Automation.PSObject)value).BaseObject : value;
                if (!Items.Contains(one) || one == picked) return;
                picked = one; if (SelectionChanged != null) SelectionChanged(this, EventArgs.Empty);
            }
        }
    }
    public class ListBox : Selector { }
    public class ComboBox : Selector { }
    public class CheckBox : Windows.FrameworkElement {
        private bool on; public event EventHandler Checked; public event EventHandler Unchecked;
        public bool IsChecked { get { return on; } set {
            if (on == value) return;
            on = value; var tell = on ? Checked : Unchecked; if (tell != null) tell(this, EventArgs.Empty);
        } }
    }
    public class Slider : Windows.FrameworkElement {
        private double at; public event EventHandler ValueChanged;
        public double Minimum { get; set; } public double Maximum { get; set; } public object TickFrequency { get; set; }
        public object IsSnapToTickEnabled { get; set; } public object IsMoveToPointEnabled { get; set; }
        public object SmallChange { get; set; } public object LargeChange { get; set; }
        public double Value { get { return at; } set {
            var next = Math.Max(Minimum, Math.Min(Maximum, value));
            if (next == at) return;
            at = next; if (ValueChanged != null) ValueChanged(this, EventArgs.Empty);
        } }
    }
}
'@
function New-Fake { New-Object Windows.FrameworkElement }
function New-Btn { $b = New-Fake; $b.Label = New-Fake; $b }
foreach ($name in 'New-Tb', 'New-Grid', 'New-Stack') { Set-Item "function:$name" { New-Fake } }
function Sty($name) { $name }
function Set-Cell($element) { $element }
foreach ($name in 'Reg-T', 'Res', 'New-UiBrush', 'Add-Kids', 'Add-RowControl', 'Update-RowLines', 'Save-Settings', 'Apply-Language', 'Show-Toast', 'Show-Msg',
        'Show-AmdNrDownloadDialog', 'Update-GlobalSearch', 'Update-ProfileHardware', 'Update-NeuralChoices', 'Update-NeuralView', 'Update-FixRows',
        'Update-FlickerCard', 'Sync-AutoHideHelp', 'Sync-UiScale', 'Get-SeriesProfile', 'Get-Profile', 'Get-Launch', 'Set-StatusLine', 'Set-DockSummary',
        'Update-PlayState', 'Set-Desc', 'Sync-DiscordPresence') { Set-Item "function:$name" { } }
function Switch-Theme($name) { $script:CurTheme = $name }
foreach ($name in 'Test-AmdNr', 'Test-AmdNrMochi', 'Test-Xess', 'Test-OtterRR') { Set-Item "function:$name" { $true } }
$ModCatalog = @{}
$NoGui = $false

# ---- the engine of a situation ----
$ExeMain = 'jaxe.exe'; $ExeRx6000 = 'jaxe-rx6000.exe'
$script:case = [pscustomobject]@{ old = $false; flare = $true; starburst = $true }
function Test-OldEngine { $script:case.old }
function Select-PlayEngine { if ($script:case.old) { $ExeRx6000 } else { $ExeMain } }
function Test-FlareEngine($path, $key) { if ($key) { $script:case.starburst } else { $script:case.flare } }

# ---- the launcher's own pages and functions ----
function New-UiPage([string]$key, $sub, $glyph, [bool]$settings = $false) {
    $page = [pscustomobject]@{ Key = $key; Settings = $settings; Sections = (New-Object Collections.ArrayList); Badge = (New-Fake); BadgeText = (New-Fake) }
    [void]$script:uiPages.Add($page); $page
}
function New-UiSection($page, [string]$title) {
    $section = [pscustomobject]@{ Page = $page; Title = $title; Items = (New-Object Collections.ArrayList) }
    [void]$page.Sections.Add($section); $section
}
$script:uiPages = New-Object Collections.ArrayList
$script:uiRows = @{}; $boxes = @{}; $choices = @{}; $labels = @{}; $keyPage = @{}; $i18n = @{ English = @{} }
$script:nrOverrides = @{}; $script:uiSetting = $false; $script:searchActive = $false; $script:compiling = $false; $script:ready = $true
$script:uiCtlW = 380; $script:nrSkippedSetup = $null; $script:barSnapshot = $null; $script:barChip = New-Fake
$script:editTimer = [pscustomobject]@{ IsEnabled = $false }
foreach ($name in 'Start', 'Stop') { $script:editTimer | Add-Member ScriptMethod $name { } }
$hw = [pscustomobject]@{ IsAMD = $true; Gen = 'RDNA4'; Gpu = 'AMD Radeon RX 9070 XT'; VramGB = 16; ClassicVramGB = 0 }
$script:classicHardware = $script:updatedHardware = $script:hw = $hw
$uiCheckOnPlay = New-Object Windows.Controls.CheckBox
$uiProfNoteText = New-Fake; $smallCardBtn = New-Fake; $script:uiProfNote = New-Fake; $uiTweakChip = New-Fake; $uiTweakText = New-Fake
$script:uiProfCards = @(); $script:uiDescKey = $null; $gt = $null

foreach ($name in 'Get-NeuralChoices', 'Remove-Star', 'New-UiRow', 'Add-Choice', 'Add-Slider', 'New-ChoiceControl', 'New-SliderControl', 'Set-SliderState',
        'Get-SliderText', 'Get-OptDisplay', 'Get-LangLabel', 'Get-LangKey', 'Get-Val', 'Set-Val', 'Read-Form', 'Get-BaseVal', 'Get-HelpHint', 'T', 'TL',
        'Initialize-LauncherLanguage', 'Get-LinkedFrameGen', 'Resolve-AmdNrQuick', 'Invoke-RowChanged', 'Get-LensEffectsIssue', 'Update-LensEffectsView',
        'Update-ShaderOptimizerView', 'Reset-Tab') { . (New-Piece (Find-Function $name).Extent.Text) }

$data = 'Defaults', 'Star', 'LinkedUw', 'LinkedFov', 'LinkedSharpening', 'FlareChoices', 'gainSteps', 'LangShow', 'help', 'uiThemes'
# Not the loops over them: they only fill in texts.
function Test-Looped($node) {
    for ($p = $node.Parent; $p; $p = $p.Parent) { if ($p -is [Management.Automation.Language.ForEachStatementAst]) { return $true } }
    $false
}
$assignments = $main.FindAll({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] }, $true) | Where-Object { -not (Test-Nested $_ $main) -and -not (Test-Looped $_) }
$commands = $main.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] }, $true) | Where-Object { $_.GetCommandName() -in 'Add-Choice', 'Add-Slider' -and -not (Test-Nested $_ $main) }
$pieces = @(foreach ($a in $assignments) {
    $name = Get-Target $a
    if ($name -in $data -or $a.Left.Extent.Text.StartsWith("`$i18n['English'][") -or $name -clike 'Lang[A-Z]*' -or $name -clike 'AmdNr*Ver' -or $a.Right.Extent.Text -match '^New-Ui(Page|Section) ') { $a }
}) + $commands | Sort-Object { $_.Extent.StartOffset }
Set-StrictMode -Off
$s = $null
foreach ($piece in $pieces) {
    if (!$s -and $piece -is [Management.Automation.Language.CommandAst]) { $s = [ordered]@{}; foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] } }
    try { . (New-Piece $piece.Extent.Text) | Out-Null }
    catch { throw "jaxe.ps1:$($piece.Extent.StartLineNumber): $($_.Exception.Message)" }
}
foreach ($rec in $script:uiRows.Values) { foreach ($part in 'Border', 'Hint', 'Dot') { $rec.$part = New-Fake } }

# ---- what a saved value looks like: Set-Val, then Get-Val ----
function Copy-Table($from) { $to = [ordered]@{}; foreach ($k in $from.Keys) { $to[$k] = $from[$k] }; $to }
function Show-Tier { }   # The real one comes last.
$order = @(foreach ($page in $script:uiPages) { foreach ($section in $page.Sections) { $section.Items } })
foreach ($rec in $order) { if ($rec.Kind -eq 'slider') { New-SliderControl $rec } else { New-ChoiceControl $rec } }
$shown = @(foreach ($rec in $order) {
    $key = $rec.Key; $before = $s[$key]
    $values = @($choices[$key]) + @($choices[$key] | ForEach-Object { $_.ToLower(); Remove-Star $_ }) + 'no such choice'
    if ($key -eq 'StreamBudget') { $values += '1650', '1650 MB', '1700', '0', '1650MB' }
    foreach ($value in ($values | Select-Object -Unique)) {
        $s[$key] = $value; Set-Val $key
        , [string[]]@($key, $value, (Get-Val $boxes[$key]))
    }
    $s[$key] = $before; Set-Val $key
})
# Amounts set by hand stay in the list of the control. Not in what follows.
$rec = $script:uiRows.StreamBudget; $choices.StreamBudget = @($choices.StreamBudget | Where-Object { $_ -notlike '1650*' }); New-ChoiceControl $rec

# ---- what a pick changes: every choice of every row, from two starting points ----
function Set-Picked($rec, [string]$choice) {
    switch ($rec.Kind) {
        'toggle' { $rec.Ctl.IsChecked = $choice -eq 'On' }
        'slider' { if ($choice -eq 'Profile') { $rec.ProfBtn.Press() } else { $rec.Slider.Down(); $rec.Slider.Value = [array]::IndexOf($rec.Steps, $choice) } }
        default { foreach ($item in $rec.Ctl.Items) { if ([string]$item.Tag -ceq $choice) { $rec.Ctl.SelectedItem = $item } } }
    }
}
# As the file is read again: a wide size moves from Resolution to its own key (Load-Settings).
function Read-Picked {
    Read-Form
    if ($LinkedUw.Contains("$($s.Resolution)") -and $s.Resolution -ne 'Off') { $s.Ultrawide = $s.Resolution; $s.Resolution = 'Profile' }
}
$starts = @(foreach ($last in $false, $true) {
    foreach ($rec in $order) { $s[$rec.Key] = if ($last) { $choices[$rec.Key][-1] } else { Get-BaseVal $rec.Key } }
    $s.Ultrawide = 'Off'; if ($last) { $s.Resolution = '720p'; $s.Language = 'English' }
    foreach ($rec in $order) { Set-Val $rec.Key }
    $script:CurTheme = $s.Theme
    Read-Picked
    $start = Copy-Table $s
    $picks = @(foreach ($rec in $order) {
        foreach ($choice in @($choices[$rec.Key])) {
            if ((Get-Val $rec.Ctl) -ceq $choice) { continue }
            Set-Picked $rec $choice
            Read-Picked
            $changes = [ordered]@{}
            foreach ($k in @($s.Keys)) { if ($s[$k] -cne $start[$k]) { $changes[$k] = $s[$k]; $s[$k] = $start[$k] } }
            [ordered]@{ key = $rec.Key; choice = $choice; changes = $changes }
            foreach ($k in @($changes.Keys) + $rec.Key + 'Resolution') { Set-Val $k }
            $script:CurTheme = $s.Theme
        }
    })
    [ordered]@{ values = $start; picks = $picks }
})

# ---- "Reset tab", with every setting on its last choice and an ultrawide size ----
function Show-Msg { 'Yes' }
$resets = @(foreach ($page in $script:uiPages) {
    if (!$page.Settings) { continue }
    foreach ($rec in $order) { $s[$rec.Key] = $choices[$rec.Key][-1] }
    $s.Language = 'English'; $s.Resolution = 'Profile'; $s.Ultrawide = @($LinkedUw.Keys)[-1]
    foreach ($rec in $order) { Set-Val $rec.Key }
    $script:CurTheme = $s.Theme
    Read-Picked
    $start = Copy-Table $s
    Reset-Tab $page
    $changes = [ordered]@{}
    foreach ($k in @($s.Keys)) { if ($s[$k] -cne $start[$k]) { $changes[$k] = $s[$k] } }
    [ordered]@{ page = $page.Key; values = $start; changes = $changes }
})

# ---- the sliders that can follow the profile ----
$sliders = @(foreach ($rec in $order) {
    if ($rec.Kind -ne 'slider') { continue }
    $s[$rec.Key] = $choices[$rec.Key][0]; New-SliderControl $rec
    $steps = @(foreach ($act in 'start', 'press', 'press', 'grab', 'end', 'press', 'grab', 'press', 'press') {
        if ($act -eq 'press' -and $rec.ProfBtn.Visibility -eq 'Collapsed') { continue }
        switch ($act) {
            'press' { $rec.ProfBtn.Press() }
            'grab' { $rec.Slider.Down() }
            'end' { $rec.Slider.Value = $rec.Steps.Count - 1 }
        }
        , [string[]]@($act, $rec.State, [string][int]$rec.Slider.Value, [string]$rec.ValText.Text)
    })
    [ordered]@{ key = $rec.Key; button = $rec.ProfBtn.Visibility -ne 'Collapsed'; steps = $steps }
})

# ---- how the choices read ----
$texts = @(foreach ($name in 'English', $Language) {
    $s.Language = $name
    foreach ($rec in $order) {
        foreach ($choice in @($choices[$rec.Key])) {
            $text = if ($rec.Kind -eq 'slider') { Get-SliderText $rec.Key $choice } else { Get-OptDisplay $rec.Key $choice }
            , [string[]]@($name, $rec.Key, $choice, $text)
        }
    }
})
$s.Language = 'English'

# ---- situations: what Show-Tier makes of them ----
. (New-Piece (Find-Function 'Show-Tier').Extent.Text)
$situations = @(foreach ($case in (ConvertFrom-Json ([IO.File]::ReadAllText($States)))) {
    $script:case = $case
    foreach ($k in $Defaults.Keys) { $s[$k] = $Defaults[$k] }
    $s.Extra = ''
    foreach ($p in $case.set.PSObject.Properties) { $s[$p.Name] = $p.Value }
    $xt = $null
    foreach ($rec in $order) { Set-Val $rec.Key }
    Show-Tier
    $rows = [ordered]@{}
    foreach ($rec in $order) {
        if ($rec.Page.Key -in 'Neural', 'Mods') { continue }
        $rows[$rec.Key] = [ordered]@{
            value = Get-Val $rec.Ctl; enabled = $rec.Ctl.IsEnabled; visible = $rec.Border.Visibility -eq 'Visible'
            changed = $rec.Changed; hint = if ($rec.Key -in 'LensEffects', 'ShaderOptimizer') { $rec.Hint.Text }
        }
    }
    [ordered]@{ set = $case.set; rows = $rows }
})

$result = [ordered]@{ shown = $shown; starts = $starts; resets = $resets; sliders = $sliders; texts = $texts; situations = $situations }
[IO.File]::WriteAllText($Out, ($result | ConvertTo-Json -Depth 8 -Compress), (New-Object Text.UTF8Encoding $false))
