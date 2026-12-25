# Run the in-place installer and the cleanup used at startup and Play, without loading a DLL.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Get-Sha256','Remove-OldMods','Remove-BundledScripts','Assert-LauncherIdle','Install-LauncherFiles'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }
function Get-Process {}
function Write-Fixture($file, $text) {
    [void][IO.Directory]::CreateDirectory((Split-Path $file))
    [IO.File]::WriteAllText($file, $text)
}
$fixture = Join-Path $env:TEMP ('jaxe-old-mods-' + [guid]::NewGuid().ToString('N'))
try {
    $package = "$fixture\update"
    foreach ($file in 'bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd') { Write-Fixture "$package\$file" 'updated' }
    foreach ($case in 'marker','reference','unrelated','backup','unknown') {
        $Root = "$fixture\$case"
        $Bin = "$Root\bin"
        Write-Fixture "$Bin\jaxe.exe" 'original'
        Write-Fixture "$Bin\dxgi.dll" 'bundled'
        Write-Fixture "$Bin\scripts\custom.luau" 'custom'
        Write-Fixture "$Root\mods\custom.asi" 'user'
        # The scripts older releases shipped: untouched copies, one the player edited and one of the player's own.
        foreach ($rel in 'autosave.luau','earnedit.luau','hotel_dialog.luau','earnedit_icons\1.png','lib\earnedit_loc_en.luau') {
            Write-Fixture "$Root\vise-scripts\$rel" 'shipped'
            Write-Fixture "$Bin\scripts\$rel" 'shipped'
        }
        Write-Fixture "$Bin\scripts\autosave.luau" 'edited'
        Write-Fixture "$Root\vise-scripts\mine.luau" 'own'
        Write-Fixture "$Bin\scripts\lib\prompt_helpers.luau" 'vise'
        if ($case -in 'marker','backup','unrelated') {
            Write-Fixture "$Bin\menyooStuff\jaxe-copy.txt" (Get-Sha256 "$Bin\dxgi.dll")
        }
        if ($case -in 'reference','unrelated') { Write-Fixture "$Root\menyoo\dxgi.dll" 'bundled' }
        if ($case -eq 'unrelated') { Write-Fixture "$Bin\dxgi.dll" 'third-party' }
        if ($case -in 'backup','unrelated') { Write-Fixture "$Bin\yours\dxgi.dll" 'original' }
        Install-LauncherFiles $package '2026.12.18.16'
        if ([IO.File]::ReadAllText("$Bin\jaxe.exe") -ne 'updated') { throw "$case failed update" }
        foreach ($pass in 'startup','play','restart','play again') {
            Remove-OldMods
            $expected = @{ backup = 'original'; unrelated = 'third-party'; unknown = 'bundled' }[$case]
            if ($expected) {
                if ([IO.File]::ReadAllText("$Bin\dxgi.dll") -ne $expected) { throw "$case $pass changed proxy" }
            } elseif (Test-Path -LiteralPath "$Bin\dxgi.dll") { throw "$case $pass retained proxy" }
            if ($case -eq 'unrelated' -and [IO.File]::ReadAllText("$Bin\yours\dxgi.dll") -ne 'original') { throw 'Lost backup' }
            if ((Test-Path -LiteralPath "$Bin\menyooStuff") -or (Test-Path -LiteralPath "$Root\menyoo")) { throw "$case $pass retained menu" }
            foreach ($rel in 'earnedit.luau','hotel_dialog.luau','earnedit_icons\1.png','lib\earnedit_loc_en.luau') {
                if ((Test-Path -LiteralPath "$Bin\scripts\$rel") -or (Test-Path -LiteralPath "$Root\vise-scripts\$rel")) { throw "$case $pass retained $rel" }
            }
            if ([IO.File]::ReadAllText("$Bin\scripts\autosave.luau") -ne 'edited' -or
                [IO.File]::ReadAllText("$Root\vise-scripts\mine.luau") -ne 'own' -or
                [IO.File]::ReadAllText("$Bin\scripts\lib\prompt_helpers.luau") -ne 'vise') { throw "$case $pass changed the player's scripts" }
            if ([IO.File]::ReadAllText("$Root\mods\custom.asi") -ne 'user' -or
                [IO.File]::ReadAllText("$Bin\scripts\custom.luau") -ne 'custom') { throw "$case $pass changed user files" }
        }
        "PASS $case"
    }
} finally {
    if ([IO.Path]::GetDirectoryName($fixture) -eq $env:TEMP.TrimEnd('\') -and [IO.Path]::GetFileName($fixture) -match '^jaxe-old-mods-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
