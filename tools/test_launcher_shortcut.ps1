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
. ([scriptblock]::Create($code))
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
    'PASS fresh, old EXE present or missing, other installation, custom arguments, deleted and manually restored shortcuts'
} finally {
    if ((Split-Path $fixture -Parent) -eq $env:TEMP -and (Split-Path $fixture -Leaf) -match '^jx-shortcut-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
