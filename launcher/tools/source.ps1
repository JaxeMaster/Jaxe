# Reading pieces of the PowerShell launcher's source without starting it. Dot-sourced by extract.ps1 and settings.ps1,
# which set $Release first.
Set-StrictMode -Version 2
$ErrorActionPreference = 'Stop'
# What a script prints is read as UTF-8. Windows PowerShell writes it in the console's code page, where a bullet becomes
# a control character.
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
# Errors in English, whatever this PC speaks.
[Threading.Thread]::CurrentThread.CurrentUICulture = [Globalization.CultureInfo]::GetCultureInfo('en-US')

# What a function or $(...) gives, or null when that is nothing. Windows PowerShell writes nothing as {} in JSON.
function Get-Given($value) { , $value }

$Release = (Resolve-Path -LiteralPath $Release).ProviderPath
function Read-Ast([string]$path) {
    $tokens = $null; $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile($path, [ref]$tokens, [ref]$errors)
    if ($errors) { throw "$path does not parse: $($errors[0].Message)" }
    $ast
}
$main = Read-Ast (Join-Path $Release 'jaxe.ps1')
$parts = @(Get-ChildItem -LiteralPath (Join-Path $Release 'launcher') -Filter '*.ps1' | Sort-Object Name | ForEach-Object { Read-Ast $_.FullName })

# $PSScriptRoot is empty in a script block made from text, so it becomes the release folder.
$ReleaseRoot = $Release
function New-Piece([string]$text) {
    [scriptblock]::Create($text.Replace('$PSScriptRoot', '$ReleaseRoot'))
}
function Find-Function([string]$name) {
    foreach ($ast in @($main) + $parts) {
        $hit = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
        if ($hit) { return $hit }
    }
    throw "The launcher has no function $name"
}
# The variable an assignment writes to: $x = , $x[..] = , $script:x = .
function Get-Target($assignment) {
    $left = $assignment.Left
    while ($left -is [Management.Automation.Language.IndexExpressionAst]) { $left = $left.Target }
    if ($left -is [Management.Automation.Language.VariableExpressionAst]) { return ($left.VariablePath.UserPath -replace '^script:', '') }
    ''
}
# In a function or a script block, not run when the launcher starts.
function Test-Nested($node, $root) {
    for ($p = $node.Parent; $p -and $p -ne $root; $p = $p.Parent) {
        if ($p -is [Management.Automation.Language.FunctionDefinitionAst] -or $p -is [Management.Automation.Language.ScriptBlockExpressionAst]) { return $true }
    }
    $false
}
