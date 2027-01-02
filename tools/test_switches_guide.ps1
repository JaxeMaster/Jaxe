# Windows PowerShell -STA. Use the real WPF control tree and routed events
# without opening a window, changing user settings or touching the clipboard.
param([string]$Launcher="$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationFramework
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($fn in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'TL','Res','New-Tb','New-Glyph','New-Stack','Add-Kids','New-Grid','ConvertTo-GridLength',
        'Set-Cell','New-Card','New-Btn','Test-MeshGuardGpu','Get-UserSwitches','Select-SwitchRow',
        'Add-SwitchToExtra','Update-SwitchActive','Update-SwitchFilter','Copy-ExtraSwitches','Show-SwitchesGuide'
}, $true)) {
    $source = $fn.Extent.Text
    if ($fn.Name -eq 'Copy-ExtraSwitches') {
        $source = $source.Replace('[Windows.Clipboard]::SetText(', 'Set-TestClipboard (')
        if ($source -match 'Clipboard\]::|Set-Clipboard') { throw 'Unmocked clipboard' }
    }
    . ([scriptblock]::Create($source))
}
function Set-TestClipboard([string]$text) {
    if ($script:busy) { throw 'Busy' }
    $script:copied = $text
}
function Sty($name) { if ($name -in 'Mono','Icons') { [Windows.Media.FontFamily]::new('Consolas') } }
function Read-Form { $s.Extra = $xt.Text }
function Get-SwitchEnv($settings) {
    $values = @{}
    foreach ($item in ($settings.Extra -split ';')) {
        if ($item -match '^(\w+)=(.*)$') { $values[$Matches[1]] = $Matches[2] }
    }
    $values
}
function Add-DialogButton {}
function New-UiDialog {
    $win = [pscustomobject]@{ MinHeight=0; MinWidth=0; Body=(New-Grid) }
    $win | Add-Member ScriptMethod ShowDialog { Test-GuideControls $this.Body }
    [pscustomobject]@{ Win=$win; Body=$win.Body }
}
function Test-GuideControls($body) {
    $body.Measure([Windows.Size]::new(850,460))
    $body.Arrange([Windows.Rect]::new(0,0,850,460))
    $box = $script:swFind
    if (!$box -or $box.ActualWidth -lt 100) { throw 'Missing live search box' }
    $total = $script:swRowsUi.Count
    if ($total -lt 50) { throw 'Lost reference rows' }
    if ($script:swCopy.Label.Text -cne (TL 'sw.copy' 'Copy Extra')) { throw 'Copy translation' }
    $box.Text = (TL 'sw.manual' 'Manual Extra switch.')
    if ($script:swMatches.Text -ne "1 / $total") { throw 'Localized description filter' }
    $box.Text = 'legACY_aVx'
    $visible = @($script:swRowsUi | Where-Object { $_.Border.Visibility -eq 'Visible' })
    if ($visible.Count -ne 1 -or $visible[0].Name -ne 'JAXE_LEGACY_AVX') { throw 'Live name search' }
    Select-SwitchRow $visible[0]
    $script:swVal.Text = '0'
    $box.Text = '[*'
    if ($script:swSel -or $script:swVal.Text -or $script:swMatches.Text -ne "0 / $total") { throw 'Hidden selection or pattern interpretation' }
    $original = $xt.Text
    Add-SwitchToExtra
    if ($xt.Text -cne $original) { throw 'Inserted hidden switch' }
    $box.Text = 'mY_private'
    $visible = @($script:swRowsUi | Where-Object { $_.Border.Visibility -eq 'Visible' })
    if ($visible.Count -ne 1 -or $visible[0].Active -cne 'a=b') { throw 'Manual Extra missing' }
    $script:swCopy.RaiseEvent([Windows.RoutedEventArgs]::new([Windows.Controls.Button]::ClickEvent))
    if ($script:copied -cne $original) { throw 'Copy must include unfiltered user overrides' }
    $box.Text = 'native_render'
    $render = $script:swRowsUi | Where-Object Name -eq JAXE_NATIVE_RENDER
    Select-SwitchRow $render
    if ($render.Stock -cne 'full' -or $render.Active -cne '1') { throw 'Automatic default or explicit direct override lost' }
    $script:swVal.Text='full'
    Add-SwitchToExtra
    if ($render.Active -cne 'full' -or $xt.Text -cne 'JAXE_MY_PRIVATE=a=b;JAXE_NATIVE_RENDER=full') { throw 'Full native recording selection' }
    Select-SwitchRow $render
    $script:swVal.Text='0'
    Add-SwitchToExtra
    if ($render.Active -ne '0' -or $xt.Text -cne 'JAXE_MY_PRIVATE=a=b;JAXE_NATIVE_RENDER=0') { throw 'Edit after filter' }
    $box.Text = 'borg_trace'
    $trace = @($script:swRowsUi | Where-Object { $_.Border.Visibility -eq 'Visible' })
    if ($trace.Count -ne 1 -or $trace[0].Name -ne 'JAXE_BORG_TRACE') { throw 'Borg switch missing' }
    Select-SwitchRow $trace[0]
    Add-SwitchToExtra
    if ($trace[0].Active -ne '1' -or $xt.Text -cne 'JAXE_MY_PRIVATE=a=b;JAXE_NATIVE_RENDER=0;JAXE_BORG_TRACE=1') { throw 'Borg insertion' }
    $box.Clear()
    if ($script:swMatches.Text -ne "$total / $total") { throw 'Clear filter' }
    $script:busy=$true
    if ((Copy-ExtraSwitches) -ne (TL 'sw.copyFailed' 'Clipboard unavailable.')) { throw 'Busy clipboard' }
    $script:busy=$false
    $xt.Text='JAXE_INPUT_SCRIPT=internal'
    if ((Copy-ExtraSwitches) -ne (TL 'sw.empty' 'No Extra switches to copy.')) { throw 'Empty Extra' }
    if ($script:copied -cne $original) { throw 'Overwrote clipboard' }
}
$script:uiDpCache=@{}
$script:i18n=@{}
$hw=@{Gpu='RX 6600'; Gen='RDNA2'; VramGB=8}
$Defaults=@{Extra=''}
$xt = [Windows.Controls.TextBox]::new()
foreach ($file in Get-ChildItem "$PSScriptRoot\..\release\launcher" -Filter 'lang-*.ps1') {
    $table = @{}
    foreach ($line in [IO.File]::ReadAllLines($file.FullName)) {
        if ($line -match '^(sw\.[^|]+)\|(.+)$') { $table[$Matches[1]] = [regex]::Unescape($Matches[2]) }
    }
    foreach ($key in 'find','copy','copied','empty','copyFailed','manual','JAXE_BORG_TRACE','JAXE_NATIVE_RENDER','JAXE_LEGACY_AVX','JAXE_LEGACY_BMI') {
        if (!$table["sw.$key"]) {throw "Missing $key in $file"}
    }
    $script:i18n[$file.BaseName] = $table
}
foreach ($language in @('English') + @($script:i18n.Keys)) {
    $script:copied=$null
    $s=@{Language=$language;Extra=''}
    $xt.Text='JAXE_NATIVE_RENDER=1;JAXE_MY_PRIVATE=a=b'
    Show-SwitchesGuide
    if ($script:swFind -or $script:swCopy -or $script:swRowsUi) {throw 'Dialog references retained'}
    Write-Output "PASS $language guide, live selection, update, copy and cleanup"
}
