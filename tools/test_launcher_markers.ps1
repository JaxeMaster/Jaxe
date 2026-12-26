# Windows / NTFS regression for #708. Only inert fixture files receive a download marker.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($source, [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Start-LauncherProbe','Initialize-LauncherFiles','Install-LauncherFiles','Assert-LauncherIdle'
}, $true)) { . ([scriptblock]::Create($node.Extent.Text)) }
$start = $source.IndexOf('# Console launches and systems without a working background runspace.')
$end = $source.IndexOf('if ($Rx6700Test)', $start)
if ($start -lt 0 -or $end -le $start) { throw 'Missing foreground probe' }
$foreground = [scriptblock]::Create($source.Substring($start, $end - $start))
function Get-Hardware { @{ Gpu = 'fixture' } }
function Get-CpuLayout {}
function Get-GpuGeneration {}
function Get-RamNotice {}
function Test-FlareEngine { $script:FlareEngines['fixture'] = $true }
function Write-LauncherDiagnostic($name, $errorRecord) { throw "$name failed $errorRecord" }
function Get-Process {}
$fixture = Join-Path $env:TEMP ('jaxe-markers-' + [guid]::NewGuid().ToString('N'))
$marker = '[ZoneTransfer]' + [Environment]::NewLine + 'ZoneId=3'
function Write-MarkedFile($path) {
    [void][IO.Directory]::CreateDirectory((Split-Path $path))
    [IO.File]::WriteAllText($path, 'inert')
    Set-Content -LiteralPath $path -Stream Zone.Identifier -Value $marker -Encoding ascii -NoNewline
}
$failures = @()
try {
    foreach ($mode in 'background','foreground') {
        $Root = "$fixture\$mode"
        $Bin = "$Root\bin"
        $ExeMain = "$Bin\jaxe.exe"
        $paths = 'bin\jaxe.exe','bin\mods\user.txt','optiscaler\local.ini','amdnr\user.txt','mods\outside.txt'
        foreach ($rel in $paths) { Write-MarkedFile "$Root\$rel" }
        if ($mode -eq 'background') {
            $worker = Start-LauncherProbe
            try { $snapshot = $worker.PowerShell.EndInvoke($worker.Pending)[0] }
            finally { $worker.PowerShell.Dispose() }
            if ($snapshot.Hardware.Gpu -ne 'fixture' -or !$snapshot.Engines.fixture) { throw 'Worker probe skipped' }
        } else {
            $package = "$fixture\update"
            foreach ($rel in 'bin\jaxe.exe','jaxe.ps1','jaxe Launcher.cmd') { Write-MarkedFile "$package\$rel" }
            Install-LauncherFiles $package '1.0'
            if ([IO.File]::ReadAllText("$Root\version.txt") -ne '1.0') { throw 'Upgrade skipped' }
            $hw = $null
            . $foreground
            if ($hw.Gpu -ne 'fixture') { throw 'Foreground probe skipped' }
        }
        foreach ($rel in $paths) {
            $actual = Get-Content -LiteralPath "$Root\$rel" -Stream Zone.Identifier -Raw -ErrorAction SilentlyContinue
            if ($actual -cne $marker) { $failures += "$mode lost the download marker on $rel" }
        }
    }
    if ($ast.Find({param($n)
        $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Unblock-File'
    }, $true)) { $failures += 'The exported launcher can still remove download markers' }
    if ($failures) { throw ($failures -join [Environment]::NewLine) }
    'PASS download markers on fresh background startup and foreground startup after upgrade'
} finally {
    if ((Split-Path $fixture -Parent) -eq $env:TEMP -and (Split-Path $fixture -Leaf) -match '^jaxe-markers-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
