# Legacy starter for local build comparisons only. Windows releases ship jaxe Launcher.cmd.
#   powershell -NoProfile -File tools\launcher-exe\build.ps1 -Out <folder> [-Icon <file.ico>]
param([string]$Out, [string]$Icon = (Join-Path $PSScriptRoot '..\..\release\jaxe.ico'))
$ErrorActionPreference = 'Stop'
$release = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\release'))
if (!$Out -or ([IO.Path]::GetFullPath($Out).TrimEnd('\') + '\').StartsWith(
        "$release\", [StringComparison]::OrdinalIgnoreCase)) {
    throw 'The launcher EXE is retired. For a local comparison, specify -Out outside the release folder.'
}
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $csc)) { $csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework\v4.0.30319\csc.exe' }
$Out = [IO.Path]::GetFullPath($Out); New-Item -ItemType Directory -Force $Out | Out-Null
$exe = Join-Path $Out 'jaxe Launcher.exe'
$a = @('/nologo', '/target:winexe', '/platform:anycpu', '/optimize+', "/out:$exe", '/r:System.Windows.Forms.dll')
if (Test-Path -LiteralPath $Icon) { $a += "/win32icon:$([IO.Path]::GetFullPath($Icon))" } else { Write-Warning "No icon at $($Icon): the exe gets the default one." }
$a += (Join-Path $PSScriptRoot 'launcher.cs')
& $csc @a
if ($LASTEXITCODE -ne 0) { throw "Compiling failed ($LASTEXITCODE)." }
Write-Host "Built $exe" -ForegroundColor Green
