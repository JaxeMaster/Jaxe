# Run in an x64 Visual Studio developer shell. Output must be a new staging folder.
param(
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$Repository = 'https://github.com/SavageCore/larp-quicksave.git'
)
$ErrorActionPreference = 'Stop'
$revision = '060db202b3c075bfaa29736169e29849717a7f9a' # SavageCore v0.2.2
$destination = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDirectory)
if (Test-Path -LiteralPath $destination) { throw 'Choose a new, empty staging location.' }
if (!(Get-Command cl.exe -ErrorAction SilentlyContinue)) { throw 'Use an x64 Visual Studio developer shell.' }
if (Test-Path -LiteralPath $Repository) { $Repository = (Resolve-Path -LiteralPath $Repository).Path }

function Invoke-Checked([string]$Program) {
    & $Program @args
    if ($LASTEXITCODE) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('jaxe-quicksave-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
Push-Location -LiteralPath $work
try {
    Invoke-Checked git init --quiet upstream
    Invoke-Checked git -C upstream fetch --quiet --depth=1 --no-tags -- $Repository $revision
    if ((git -C upstream rev-parse FETCH_HEAD) -cne $revision) { throw 'Unexpected upstream revision' }
    Invoke-Checked git -C upstream archive --format=zip --output=../source.zip $revision -- LICENSE README.md CMakeLists.txt quicksave.ini src tests
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $source = Join-Path $work 'package\licenses\quicksave\source'
    [IO.Compression.ZipFile]::ExtractToDirectory("$work\source.zip", $source)
    Invoke-Checked git -C $source apply --no-index --whitespace=error "$PSScriptRoot\quicksave.patch"

    $flags = '/nologo','/std:c++20','/O2','/MD','/EHsc','/utf-8','/W4'
    $cpp = 'Main','Common','Save','Load','Hook','NativeToast' | ForEach-Object { "$source\src\$_.cpp" }
    Invoke-Checked cl.exe @flags /Fe:hotkeys.exe "$source\tests\Hotkeys.cpp"
    Invoke-Checked .\hotkeys.exe
    # A forced include keeps string quoting identical on both PowerShell editions.
    [IO.File]::WriteAllText("$work\version.h", '#define QUICKSAVE_VERSION "0.2.2-jaxe-story"')
    Invoke-Checked cl.exe @flags "/FI$work\version.h" /LD @cpp /Fe:quicksave.dll user32.lib
    Invoke-Checked cl.exe @flags /Fe:smoke.exe "$source\tests\Smoke.cpp"
    Invoke-Checked .\smoke.exe .\quicksave.dll --disabled
    Invoke-Checked .\smoke.exe .\quicksave.dll

    [void][IO.Directory]::CreateDirectory("$work\package\mods")
    Copy-Item -LiteralPath "$work\quicksave.dll" -Destination "$work\package\mods"
    Copy-Item -LiteralPath "$PSScriptRoot\build.ps1","$PSScriptRoot\quicksave.patch","$PSScriptRoot\README.md" -Destination "$work\package\licenses\quicksave"
    New-Item -ItemType Directory -Path $destination | Out-Null
    Copy-Item -LiteralPath "$work\package\mods","$work\package\licenses" -Destination $destination -Recurse
    Get-FileHash -LiteralPath "$destination\mods\quicksave.dll"
} finally {
    Pop-Location
    if ([IO.Path]::GetDirectoryName($work) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        [IO.Path]::GetFileName($work) -match '^jaxe-quicksave-[a-f0-9]{32}$') {
        Remove-Item -LiteralPath $work -Recurse -Force
    }
}
