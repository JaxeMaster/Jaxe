# Windows PowerShell or pwsh. Use only disposable local folders.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Resolve-Path -LiteralPath $Launcher).Path, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Initialize-Cache','Merge-Tree','Test-CacheOverlap'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }

$picker = $ast.Find({param($n)
    $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Add-Tool' -and
    $n.CommandElements[3].Value -eq 'Shader Cache Folder'
}, $true).CommandElements[-1].ScriptBlock.GetScriptBlock()
function Read-Form {}
function Get-Process {}
function Select-Folder { $script:pick }
function TL($key,$fallback) { $fallback }
function Show-Msg($text) { $script:message = $text }
function Save-Settings { $script:saved++ }
function Update-Status {}

$Root = Join-Path $env:TEMP ('jaxe-migration-' + [guid]::NewGuid().ToString('N'))
$old = Join-Path $Root 'cache'
$Cache = Join-Path $old 'jaxe-cache'
$s = @{ CacheDir = $Cache }
$saved = 0
try {
    [void][IO.Directory]::CreateDirectory($Cache)
    [IO.File]::WriteAllText("$old\old.txt", 'old')
    [IO.File]::WriteAllText("$Cache\current.txt", 'current')
    Initialize-Cache
    Initialize-Cache
    if ([IO.File]::ReadAllText("$old\old.txt") -ne 'old' -or
        [IO.File]::ReadAllText("$Cache\current.txt") -ne 'current' -or
        $Cache -ne $s.CacheDir -or $saved) { throw 'Nested startup moved the old or selected cache' }
    'PASS repeated startup with a nested selection'

    $pick = $old
    & $picker
    if ($message -or $saved) { throw 'Choosing the current cache should do nothing' }
    $pick = $Cache
    & $picker
    if (!$message -or $saved -or (Test-Path -LiteralPath "$Cache\jaxe-cache")) {
        throw 'Picker accepted a destination inside the current cache'
    }
    $Cache = "$old\JAXE-CACHE\child"
    $s.CacheDir = $Cache
    [void][IO.Directory]::CreateDirectory($Cache)
    $pick = $old
    $message = ''
    & $picker
    if (!$message -or $saved -or !(Test-Path -LiteralPath $Cache)) { throw 'Picker moved into an ancestor' }
    'PASS both directions in the cache picker'

    $Cache = "$old\.\"
    Initialize-Cache
    $Cache = $Root
    Initialize-Cache
    if ([IO.File]::ReadAllText("$old\old.txt") -ne 'old' -or $saved) { throw 'Moved equal or nested source' }

    $Cache = "$Root\cache-other"
    [void][IO.Directory]::CreateDirectory($Cache)
    [IO.File]::WriteAllText("$Cache\old.txt", 'keep')
    Initialize-Cache
    if ((Test-Path -LiteralPath $old) -or [IO.File]::ReadAllText("$Cache\old.txt") -ne 'keep' -or
        [IO.File]::ReadAllText("$Cache\jaxe-cache\current.txt") -ne 'current') { throw 'Sibling merge failed' }
    $pick = "$Root\separate"
    & $picker
    if ($saved -ne 1 -or $Cache -ne "$pick\jaxe-cache" -or $Cache -ne $s.CacheDir -or
        [IO.File]::ReadAllText("$Cache\old.txt") -ne 'keep') { throw 'Separate cache move failed' }
    'PASS equal path, parent, similar sibling, destination wins and separate move'
} finally {
    if ([IO.Path]::GetDirectoryName($Root) -eq $env:TEMP.TrimEnd('\') -and
        [IO.Path]::GetFileName($Root) -match '^jaxe-migration-[a-f0-9]{32}$' -and [IO.Directory]::Exists($Root)) {
        [IO.Directory]::Delete($Root,$true)
    }
}
