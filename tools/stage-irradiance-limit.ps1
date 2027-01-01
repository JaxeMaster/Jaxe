# Package the opt-in profile separately. No writes into a game installation.
[CmdletBinding()]
param(
    [string]$SdkDxc,
    [switch]$VerifyReference
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path
$src = "$root\shaders\replace"
$target = "$root\target"
$exe = "$target\release\jaxe.exe"
if (!(Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Build jaxe in release mode first.' }
if (!$SdkDxc) {
    $SdkDxc = (Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\dxc.exe' |
        Sort-Object FullName | Select-Object -Last 1).FullName
}
if (!$SdkDxc) { throw 'Provide the Windows SDK compiler with -SdkDxc.' }
# Start with a new directory so stale variants cannot change shader selection.
$out = Join-Path $target ('irradiance-limit-' + [guid]::NewGuid().ToString('N'))
$profile = "$out\bin\shader-sort-Irradiance-Clear-Half"
[void][IO.Directory]::CreateDirectory($profile)

function Build-LightingShader([string]$Source, [string]$Destination, [string[]]$Defines = @()) {
    $shader = "$src\$Source.hlsl"
    $dest = "$profile\$Destination.dxil"
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
    $model = if ($Source.EndsWith('.pixel')) { 'ps_6_6' } else { 'cs_6_6' }
    & $SdkDxc -nologo -T $model -E main -HV 2021 -O3 -Qstrip_reflect -I $src @Defines -Fo $dest $shader
    if ($LASTEXITCODE) { throw "DXC failed for $Destination" }
}
# The tested install used the SDK release shaders plus four locally built RT
# replacements from Cargo's Radeon DXC. Keep that compiler boundary for reproduction.
$local = '4e816e1ef600ddcf','559d9f0184e15fe3','b1eb5db361c10621','c07823591d4c66c0'
foreach ($file in Get-ChildItem -LiteralPath $src -File) {
    if ($file.Extension -in '.interface','.views') {
        Copy-Item -LiteralPath $file.FullName -Destination $profile
    } elseif ($file.Name -match '^([0-9a-f]{16})\.(compute|pixel)\.hlsl$') {
        $hash = $Matches[1]
        $name = $file.BaseName
        if ($hash -in $local) {
            Copy-Item -LiteralPath "$target\shader-replace\radeon-lighting\$name.dxil" -Destination $profile
        } elseif ($hash -in 'f22a76fcb967ee59','f607780aa8e502d0') {
            # Reference traversal and irradiance control used in the observed run.
            Build-LightingShader $name $name @('-Dprecise=')
        } else {
            Build-LightingShader $name $name
        }
    }
}
foreach ($name in 'vignette\7c649c422f6208e4.pixel','fast-cs\b1317a69b11072be.compute') {
    Build-LightingShader $name $name
}
foreach ($kind in 'finalgather','finalgather-static','lighting-history') {
    $folder = $kind.Replace('-static','')
    $defs = @()
    if ($folder -eq 'finalgather') { $defs += '-DJAXE_GI_CLEAR=1','-DJAXE_AGE_GUARD=1' }
    if ($kind -eq 'finalgather-static') { $defs += '-DJAXE_FIXED_PARITY=1' }
    $defs += '-DJAXE_GI_HALF_CLEAR=1'
    foreach ($file in Get-ChildItem -LiteralPath "$src\$folder" -Filter '*.compute.hlsl' -File) {
        $name = $file.BaseName
        Build-LightingShader "$folder\$name" "$kind\$name" $defs
        if ($name -ne 'f0c91b4d2578f5bf.compute') {
            Build-LightingShader "$folder\$name" "$kind\counters\$name" ($defs + '-DJAXE_LIGHTING_STATS=1')
        }
    }
}
$gi = '34fb51b8a0312e82.compute'
Build-LightingShader "lighting-history\$gi" "lighting-history\stability\$gi" @(
    '-DJAXE_GI_HALF_CLEAR=1','-DJAXE_LIGHTING_STATS=1','-DJAXE_IRRADIANCE_GUARD=1'
)
# Hash each relative path and its bytes, independent of drive and locale.
[string[]]$names = Get-ChildItem -LiteralPath $profile -File -Recurse | ForEach-Object {
    $_.FullName.Substring($profile.Length + 1).Replace('\','/')
}
[Array]::Sort($names,[StringComparer]::Ordinal)
$manifest = foreach ($name in $names) {
    (Get-FileHash -LiteralPath "$profile\$name").Hash.ToLowerInvariant() + '  ' + $name
}
$manifestPath = "$out\shader-profile.sha256"
[IO.File]::WriteAllText($manifestPath,($manifest -join [char]10) + [char]10,[Text.Encoding]::ASCII)
$actual = (Get-FileHash -LiteralPath $manifestPath).Hash
Write-Host "Shader profile ($($names.Count) files) $actual"
# v2026.12.17.1 includes committed-hit checks in both gather shaders.
# The historical #109 manifest predates those fixes. Never roll them back.
if ($actual -ne '52e3109f30797f38b7cf9e9a0e9cc173b1474ac1e2c9534e36cf1247279d03c3') {
    $reason = "Shader files differ from the RX 9070 XT capture. Check compiler versions and $manifestPath"
    if ($VerifyReference) { throw $reason }
    Write-Warning $reason
}
# The capture predates the optional lens variants. Keep its manifest comparable.
foreach ($prefix in '', 'vignette\') {
    Build-LightingShader "${prefix}7c649c422f6208e4.pixel" "${prefix}soft-bloom\7c649c422f6208e4.pixel" @('-DJAXE_SOFT_BLOOM=1')
    Build-LightingShader "${prefix}7c649c422f6208e4.pixel" "${prefix}focused\7c649c422f6208e4.pixel" @('-DJAXE_FOCUSED_FLARES=1')
}
Copy-Item -LiteralPath $exe -Destination "$out\bin\jaxe-irradiance-limit.exe"
& "$PSScriptRoot\Export-Launcher.ps1" -OutputPath "$out\jaxe-irradiance-limit.ps1"
Copy-Item -LiteralPath "$root\release\Jaxe-Irradiance-Limit.cmd" -Destination $out
Write-Output $out
