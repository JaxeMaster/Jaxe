# Real .lnk files, with the desktop lookup redirected into a disposable folder.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
$node = $ast.Find({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'New-DesktopShortcut'
}, $true)
$code = $node.Extent.Text.Replace("[Environment]::GetFolderPath('Desktop')", '$fixture')
if ($code -eq $node.Extent.Text -or $code.Contains('GetFolderPath')) { throw 'Desktop redirection failed' }
function Save-Settings { $script:saves++ }
$fixture = Join-Path $env:TEMP ('jx-shortcut-' + [guid]::NewGuid().ToString('N'))
$Root = Join-Path $fixture 'Jaxe test'
$path = Join-Path $fixture 'jaxe.lnk'
$cmd = "$Root\jaxe Launcher.cmd"
$exe = "$Root\jaxe Launcher.exe"
$sh = New-Object -ComObject WScript.Shell
function Assert-Link($target) {
    $link = $sh.CreateShortcut($path)
    if ($link.TargetPath -ne $target -or $link.Arguments -or $link.WorkingDirectory -ne $Root) {
        throw "Expected $target, got $($link.TargetPath) $($link.Arguments)"
    }
}
try {
    [void][IO.Directory]::CreateDirectory($Root)
    # Give the extracted function a real script path, as in a source checkout.
    $scriptFile = Join-Path $Root 'jaxe.ps1'
    [IO.File]::WriteAllText($scriptFile, $code)
    . $scriptFile
    [IO.File]::WriteAllText($cmd, 'fixture')
    [IO.File]::WriteAllText($exe, 'inert')
    $s = @{}
    if (!(New-DesktopShortcut $s) -or $s.Shortcut -ne 'Made' -or $saves -ne 1) { throw 'Fresh shortcut failed' }
    Assert-Link $cmd
    foreach ($missing in $false,$true) {
        $link = $sh.CreateShortcut($path)
        $link.TargetPath = $exe
        $link.Save()
        if ($missing) { [IO.File]::Delete($exe) }
        [void](New-DesktopShortcut $s)
        Assert-Link $cmd
    }
    if ((New-DesktopShortcut $s) -or $saves -ne 1) { throw 'Unnecessary rewrite' }
    $link = $sh.CreateShortcut($path)
    $link.TargetPath = "$fixture\other\jaxe Launcher.exe"
    $link.Save()
    [void](New-DesktopShortcut $s)
    Assert-Link "$fixture\other\jaxe Launcher.exe"
    [void](New-DesktopShortcut @{})
    Assert-Link "$fixture\other\jaxe Launcher.exe"
    $link.TargetPath = $exe
    $link.Arguments = 'custom'
    $link.Save()
    [void](New-DesktopShortcut $s)
    if ($sh.CreateShortcut($path).Arguments -ne 'custom') { throw 'Changed custom arguments' }
    [IO.File]::Delete($path)
    if ((New-DesktopShortcut $s) -or [IO.File]::Exists($path)) { throw 'Restored deleted shortcut' }
    if (!(New-DesktopShortcut $s $true)) { throw 'Manual recreation failed' }
    Assert-Link $cmd
    [IO.File]::Delete($cmd)
    if (!(New-DesktopShortcut $s $true)) { throw 'Source shortcut creation failed' }
    $link = $sh.CreateShortcut($path)
    if ($link.TargetPath -notlike '*\powershell.exe' -or $link.Arguments -notmatch '\-File ') { throw 'Source checkout fallback failed' }
    if (!$link.Arguments.EndsWith('"' + $scriptFile + '"')) { throw 'Wrong script path' }
    if (New-DesktopShortcut $s) { throw 'Rewrote source shortcut without a starter' }
    $original = $link.Arguments
    [IO.File]::WriteAllText($cmd, 'fixture')
    foreach ($argsText in "$original -Classic", $original.Replace($scriptFile, "$fixture\other\jaxe.ps1")) {
        $link.Arguments = $argsText
        $link.Save()
        if ((New-DesktopShortcut $s) -or $sh.CreateShortcut($path).Arguments -cne $argsText) {
            throw 'Replaced customized PowerShell shortcut'
        }
    }
    $link.Arguments = $original
    $icon = $link.IconLocation
    $link.IconLocation = "$Root\custom.ico,0"
    $link.Save()
    if ((New-DesktopShortcut $s) -or $sh.CreateShortcut($path).IconLocation -notlike '*custom.ico,*') {
        throw 'Replaced customized PowerShell shortcut icon'
    }
    $link.IconLocation = $icon
    $link.Save()
    if (!(New-DesktopShortcut $s)) { throw 'Packaged install left its shortcut pointing at PowerShell' }
    Assert-Link $cmd
    if ($sh.CreateShortcut($path).IconLocation -ne $icon) { throw 'Lost launcher icon' }
    if ((New-DesktopShortcut $s) -or $saves -ne 1) { throw 'Repeated shortcut repair' }
    'PASS fresh, old EXE, script to CMD, other installation, custom arguments, deleted and manually restored shortcuts'
} finally {
    if ((Split-Path $fixture -Parent) -eq $env:TEMP -and (Split-Path $fixture -Leaf) -match '^jx-shortcut-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
