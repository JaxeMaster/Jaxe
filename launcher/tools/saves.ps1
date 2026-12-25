# Runs the PowerShell launcher's own save functions on made-up folders. src-tauri/src/saves/parity.rs lets this launcher
# do the same in twins of the folders and compares what both say and leave.
param(
    [Parameter(Mandatory)][string]$Release,
    # JSON: a list of { dir, steps }. In dir are the install (jaxe), %LOCALAPPDATA% (local) and the like.
    [Parameter(Mandatory)][string]$Cases,
    # Gets a list with what each step of each case said.
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off
$slash = [IO.Path]::DirectorySeparatorChar

# The right side of -match, also as in Where-Object Name -match '...'.
function Test-Pattern($node) {
    $parent = $node.Parent
    if ($parent -is [Management.Automation.Language.BinaryExpressionAst]) {
        return $parent.Right -eq $node -and "$($parent.Operator)" -match 'match|replace'
    }
    if ($parent -isnot [Management.Automation.Language.CommandAst]) { return $false }
    $at = $parent.CommandElements.IndexOf($node)
    $at -gt 0 -and $parent.CommandElements[$at - 1] -is [Management.Automation.Language.CommandParameterAst] -and
        $parent.CommandElements[$at - 1].ParameterName -match 'match$'
}
# .NET takes a backslash for a part of the name where the separator is another one. Patterns keep theirs.
function Get-Portable($function) {
    $text = $function.Extent.Text
    if ($slash -eq '\') { return $text }
    $literals = $function.FindAll({ param($n)
        ($n -is [Management.Automation.Language.StringConstantExpressionAst] -or $n -is [Management.Automation.Language.ExpandableStringExpressionAst]) -and
        !(Test-Pattern $n)
    }, $true) | Sort-Object { $_.Extent.StartOffset } -Descending
    foreach ($literal in $literals) {
        $start = $literal.Extent.StartOffset - $function.Extent.StartOffset
        $text = $text.Remove($start, $literal.Extent.Text.Length).Insert($start, $literal.Extent.Text.Replace('\', '/'))
    }
    $text
}
$names = 'Get-SaveDirectories', 'Test-HasSaves', 'Initialize-TitleData', 'Initialize-BenchmarkSave', 'Install-BundledSave', 'Backup-LaunchSave',
    'Write-ProfileRecord', 'Get-ActiveIdentity', 'Get-SaveIdentities', 'Set-SaveIdentity', 'Copy-IdentityFolder', 'New-SaveIdentity', 'Get-IdentityList',
    'Get-SaveAccount', 'Get-SaveSlots', 'Get-LauncherRoots', 'Get-SaveSources', 'Install-SaveSet', 'Export-PortableSave', 'Import-SaveFrom', 'Reset-GameSettings'
# All of them are at the top. Find-Function looks at every part of the script, which takes seconds for each.
$found = @($main.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.FunctionDefinitionAst] -and $_.Name -in $names })
if ($found.Count -ne $names.Count) { throw "The launcher has only these of the functions: $($found.Name)" }
foreach ($function in $found) { . (New-Piece (Get-Portable $function)) }

# What they reach outside themselves.
function Get-Process { if ($script:runs) { [pscustomobject]@{ Id = 42 } } }
function Show-Msg($text) { $script:said = $text }
function TL($key, $english) { $english }
function Write-Warning($text) { $script:said = "warning: $text" }
function Set-Title { [bool]$TitleId }

# PowerShell 7 on macOS takes over a second for each folder it copies or removes. These do the same for what is used here.
if ($slash -ne '\') {
    function Copy-Item([string]$LiteralPath, [string]$Destination, [switch]$Recurse, [switch]$Force) {
        $to = $Destination
        if ([IO.Directory]::Exists($to)) { $to = Join-Path $to ([IO.Path]::GetFileName($LiteralPath)) }
        if (![IO.Directory]::Exists($LiteralPath)) { return [IO.File]::Copy($LiteralPath, $to, $true) }
        [void][IO.Directory]::CreateDirectory($to)
        foreach ($entry in [IO.DirectoryInfo]::new($LiteralPath).EnumerateFileSystemInfos()) { Copy-Item $entry.FullName $to -Recurse }
    }
    function Remove-Item {
        param([Parameter(ValueFromPipelineByPropertyName)][string]$LiteralPath, [switch]$Recurse, [switch]$Force)
        if ([IO.Directory]::Exists($LiteralPath)) { [IO.Directory]::Delete($LiteralPath, $true) } else { [IO.File]::Delete($LiteralPath) }
    }
}

function Invoke-Step([string]$step) {
    $word, $rest = $step -split ' ', 2
    $one, $two = $rest -split ' ', 2
    $script:said = 'nothing'
    try {
        switch ($word) {
            'import' { Import-SaveFrom $one $false }
            'restore' { Import-SaveFrom $one $false -Restore }
            'restore-newest' { Import-SaveFrom @(Get-SaveSources -Restore | Sort-Object Path -Descending)[0].Path $false -Restore }
            'bundled' { Install-BundledSave }
            'backup' { Backup-LaunchSave }
            'migrate' { Initialize-TitleData $TitleId }
            'export' { Export-PortableSave $one }
            'benchmark' { Initialize-BenchmarkSave $one }
            'reset-game' { Reset-GameSettings }
            'runs' { $script:runs = $one -eq 'yes' }
            'profile' { Set-SaveIdentity (Get-ActiveIdentity) }
            'new' { Set-SaveIdentity (New-SaveIdentity $rest) -Persist }
            'copy' { Set-SaveIdentity (New-SaveIdentity $one -CopyCurrent) -Persist }
            'rename' { Set-SaveIdentity (New-SaveIdentity $two -RenameId $one) -Persist }
            'select' { Set-SaveIdentity $one -Persist }
            'list' { $script:said = Get-IdentityList }
            'names' { $script:said = @(Get-SaveIdentities | ForEach-Object { "$($_.Id)=$($_.Name)" }) -join '|' }
            'account' { $script:said = Get-SaveAccount }
            { $_ -in 'sources', 'backups' } {
                $found = @(Get-SaveSources -Restore:($word -eq 'backups') | Sort-Object Path)
                # The date a backup's folder was made cannot be set, so only those of saves are compared.
                $script:said = @($found | ForEach-Object { "$($_.Name); $($_.Path); $($_.Slots)$(if ($word -eq 'sources') { '; ' + $_.Date.ToString('yyyy-MM-dd HH:mm:ss') })" }) -join "`n"
            }
            default { throw "No such step: $step" }
        }
    } catch { $script:said = "error: $($_.Exception.Message)" }
    $script:said
}

$all = [object[]]@(foreach ($case in (Get-Content -LiteralPath $Cases -Raw | ConvertFrom-Json)) {
    $Root = Join-Path $case.dir 'jaxe'
    $env:LOCALAPPDATA = Join-Path $case.dir 'local'
    $env:APPDATA = Join-Path $case.dir 'roaming'
    $env:LARP_DATA_DIR = $env:DARNER_HOME = $null
    $s = @{ GameDir = $case.dir }
    $TitleId = '7952987A'
    $script:runs = $false
    $script:DefaultData = $DataRoot = "$env:LOCALAPPDATA${slash}jaxe${slash}data"
    $script:DefaultBackups = $BackupRoot = "$env:LOCALAPPDATA${slash}jaxe${slash}backups"
    $script:IdentityHome = "$env:LOCALAPPDATA${slash}jaxe${slash}save-identities"
    $script:ActiveIdentity = 'default'
    , [string[]]@(foreach ($step in $case.steps) { Invoke-Step $step })
})
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject $all -Depth 4 -Compress), (New-Object Text.UTF8Encoding $false))
