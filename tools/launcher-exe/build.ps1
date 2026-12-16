# Builds "jaxe Launcher.exe", the small starter for jaxe.ps1, into release\ (next to jaxe.ps1 and jaxe.ico).
# Needs only Windows: it uses the .NET Framework 4 compiler (csc.exe) that comes with it.
#   powershell -ExecutionPolicy Bypass -File tools\launcher-exe\build.ps1 [-Out <folder>] [-Icon <file.ico>]
param([string]$Out = (Join-Path $PSScriptRoot '..\..\release'), [string]$Icon = (Join-Path $PSScriptRoot '..\..\release\jaxe.ico'))
$ErrorActionPreference = 'Stop'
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
