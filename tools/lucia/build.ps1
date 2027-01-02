# Run in a VS x64 developer shell with the Windows SDK on PATH.
# Outputs remain in an explicit build directory, never in the current install.
param([Parameter(Mandatory)][string]$Out)
$ErrorActionPreference='Stop'
$Out=[IO.Path]::GetFullPath($Out)
if ($Out -notmatch '^[Dd]:\\.' -or $Out -match '\\bin\\plugins(\\|$)') { throw 'Choose a separate D drive build folder.' }
foreach ($cmd in 'cl.exe','fxc.exe') { [void](Get-Command $cmd -CommandType Application) }
[void][IO.Directory]::CreateDirectory($Out)
Push-Location -LiteralPath $Out
try {
    foreach ($pair in @(@('vs_5_0','project'),@('ps_5_0','shade'))) {
        $entry=$pair[1]
        & fxc.exe /nologo /T $pair[0] /E $entry /Fh "$entry.h" /Vn "$($entry)Bytes" "$PSScriptRoot\studio.hlsl"
        if ($LASTEXITCODE) { throw "Shader compile failed for $entry." }
    }
    foreach ($pair in @(@('vs_5_0','project'),@('ps_5_0','shade'),@('vs_5_0','cover'),@('ps_5_0','composite'))) {
        $entry=$pair[1]
        & fxc.exe /nologo /D SCENE_DEPTH=1 /T $pair[0] /E $entry /Fh "scene_$entry.h" /Vn "scene_$($entry)Bytes" "$PSScriptRoot\studio.hlsl"
        if ($LASTEXITCODE) { throw "Scene shader compile failed for $entry." }
    }
    & cl.exe /nologo /std:c++20 /utf-8 /EHsc /O2 /MT /W4 /I "$Out" /LD "$PSScriptRoot\preview.cpp" "$PSScriptRoot\runtime.cpp" d3d11.lib d3d12.lib /link /out:jaxe-lucia.asi
    if ($LASTEXITCODE) { throw 'Plugin build failed.' }
    & cl.exe /nologo /std:c++20 /utf-8 /EHsc /O2 /MT /W4 /wd4191 "$PSScriptRoot\test.cpp" /Fe:host.exe
    if ($LASTEXITCODE) { throw 'Fixture build failed.' }
    & cl.exe /nologo /std:c++20 /utf-8 /EHsc /O2 /MT /W4 /wd4191 /DSCENE_TEST "$PSScriptRoot\test.cpp" d3d12.lib /Fe:scene-host.exe
    if ($LASTEXITCODE) { throw 'Scene fixture build failed.' }
} finally { Pop-Location }
