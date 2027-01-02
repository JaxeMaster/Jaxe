# Runs the PowerShell launcher's own shader archive, cache inventory, cache move and check of a shader pack on the cases
# of src-tauri/tests/shaders.rs, which compares the results with this launcher's.
param(
    [Parameter(Mandatory)][string]$Release,
    [Parameter(Mandatory)][string]$Cases,
    [Parameter(Mandatory)][string]$Tag
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off
$Cases = (Resolve-Path -LiteralPath $Cases).ProviderPath

# .NET takes a backslash for a part of the name outside Windows. A replacement that finds nothing is an error, so a
# changed function is noticed.
$isWindowsPc = [IO.Path]::DirectorySeparatorChar -eq '\'
function Import-Function([string]$name, [hashtable]$paths = @{}) {
    $text = (Find-Function $name).Extent.Text
    if ($isWindowsPc) { $paths = @{} }
    foreach ($path in $paths.Keys) {
        if (!$text.Contains($path)) { throw "$name has no $path" }
        $text = $text.Replace($path, $paths[$path])
    }
    New-Piece $text
}
function Write-Json([string]$path, $value) { [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject $value -Depth 5 -Compress)) }

# tag.txt: what an archive is for, by the line of the real function. engine.exe and hardware.json are what it needs.
$assignment = (Find-Function 'Invoke-PortableTransfer').Find({ param($n)
    $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'tag' }, $true)
$hw = ConvertFrom-Json ([IO.File]::ReadAllText((Join-Path $Cases 'archive/hardware.json')))
$TitleId = $hw.TitleId
$ExeMain = Join-Path $Cases 'archive/engine.exe'
# In a scope of its own, because $Tag is this script's.
[IO.File]::WriteAllText((Join-Path $Cases 'archive/tag.txt'), (& { . (New-Piece $assignment.Extent.Text); $tag }))

# archive\cache: to powershell.jaxeshaders. archive\launcher.jaxeshaders: to archive\powershell.
. (Import-Function 'Initialize-ShaderTransfer')
Initialize-ShaderTransfer
$dir = Join-Path $Cases 'archive'
$out = [JaxeShaderTransfer]::Transfer((Join-Path $dir 'cache'), (Join-Path $dir 'powershell.jaxeshaders'), $Tag, $false)
$in = [JaxeShaderTransfer]::Transfer((Join-Path $dir 'powershell'), (Join-Path $dir 'launcher.jaxeshaders'), $Tag, $true)
Write-Json "$dir/counts.json" @($out, $in)

# inventory\<case>: a cache each.
. (Import-Function 'Get-CacheInventory' @{
    '"$base\$group"' = '"$base/$($group.Replace(''\'',''/''))"'
    '"$base\"' = '"$base/"'
    '$item.FullName.Substring($target.Length+1)' = '$item.FullName.Substring($target.Length+1).Replace(''/'',''\'')'
})
foreach ($cache in Get-ChildItem -LiteralPath (Join-Path $Cases 'inventory') -Directory) {
    $groups = Get-CacheInventory $cache.FullName ''
    Write-Json "$($cache.FullName).json" @(foreach ($name in $groups.Keys) {
        @{ name = $name; bytes = $groups[$name].Bytes; count = $groups[$name].Count; safe = $groups[$name].Safe }
    })
}

# move\<case>: an install and %LOCALAPPDATA%\jaxe, as at the start of a game.
foreach ($name in 'Merge-Tree', 'Initialize-Cache') { . (Import-Function $name) }
$Version = '1.2.3'
foreach ($case in Get-ChildItem -LiteralPath (Join-Path $Cases 'move') -Directory) {
    $Root = Join-Path $case.FullName 'jaxe'
    $Cache = [IO.Path]::GetFullPath((Join-Path $case.FullName 'local/jaxe/cache'))
    $s = @{ CacheDir = '' }
    Initialize-Cache
}

# packs\<case>.zip: the answer of Update Shaders, with the download and the engine left out.
. (Import-Function 'Invoke-ShaderUpdate' @{
    '$staging\unpacked' = '$staging/unpacked'
    'unpacked\shader-replace' = 'unpacked/shader-replace'
})
$Root = Join-Path $Cases 'packs/jaxe'
$env:TEMP = Join-Path $Cases 'packs/temp'
[void][IO.Directory]::CreateDirectory($env:TEMP)
$zip = $null
$shown = $null
function Assert-LauncherIdle { }
function Show-Msg($text, $buttons) { $script:shown = $text; if ($buttons) { 'Yes' } }
function Get-LauncherReleasePage {
    [pscustomobject]@{ Rows = @([pscustomobject]@{ draft = $false; prerelease = $false; assets = @([pscustomobject]@{
        name = 'jaxe-shaders-v1.0.zip'
        browser_download_url = 'https://github.com/JaxeMaster/Jaxe/releases/download/v1/jaxe-shaders-v1.0.zip'
        digest = "sha256:$((Get-FileHash -LiteralPath $script:zip -Algorithm SHA256).Hash)"
        size = (Get-Item -LiteralPath $script:zip).Length
    }) }) }
}
function Invoke-WebRequest { param($Uri, $OutFile, $TimeoutSec, [switch]$UseBasicParsing) Copy-Item -LiteralPath $script:zip $OutFile }
$answers = @{}
foreach ($file in Get-ChildItem -LiteralPath (Join-Path $Cases 'packs') -Filter '*.zip') {
    $script:zip = $file.FullName
    try { Invoke-ShaderUpdate; $answers[$file.BaseName] = "$script:shown" }
    catch { $answers[$file.BaseName] = $_.Exception.Message }
}
Write-Json (Join-Path $Cases 'packs/answers.json') $answers
