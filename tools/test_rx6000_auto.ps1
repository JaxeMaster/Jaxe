param([string]$Launcher="$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference='Stop'
$errors=$null
$ast=[Management.Automation.Language.Parser]::ParseFile((Resolve-Path $Launcher).Path,[ref]$null,[ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($helper in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -and
    $n.Name -in 'Test-WantOldEngine','Set-RadeonLighting','Test-RadeonLightingFiles','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Test-Rx6000Package','Test-OldEngine','Select-PlayEngine','Set-StreamPolicy','Test-MeshGuardGpu',
        'Get-LinkedFrameGen','Set-UploadPolicy','Get-Launch','Set-ReflectionSettings','Resolve-AmdNrQuick','Get-Profile','Get-Series','Get-SeriesProfile',
        'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
        'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex'
},$true)) { . ([scriptblock]::Create($helper.Extent.Text)) }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+|GameKeys|HighGame|LowGame|UltraGame|SeriesProfiles)$') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
function Test-WindowsHdr { $false }
$Bin=Join-Path $env:TEMP ([guid]::NewGuid().ToString())
New-Item -ItemType Directory $Bin | Out-Null
$ExeMain=Join-Path $Bin 'jaxe.exe'
$ExeRx6000=Join-Path $Bin 'jaxe-rx6000.exe'
$Rx6000Stamp=Join-Path $Bin 'jaxe-rx6000.ver'
$Rx6000Ver='3'
$hw=@{Gen='RDNA2';VramGB=12;IsAMD=$true}
$auto=@{Engine='Auto';StreamBudget='Auto'}
try {
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'No engine fallback'}
    New-Item -ItemType File -Path $ExeRx6000 | Out-Null
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Missing stamp'}
    Set-Content $Rx6000Stamp '1'
    if ((Select-PlayEngine $hw $auto) -ne $ExeRx6000) {throw 'Stale stamp'}
    Set-Content $Rx6000Stamp $Rx6000Ver
    if ((Select-PlayEngine $hw $auto) -ne $ExeMain) {throw 'Auto engine'}
    if ((Select-PlayEngine $hw @{Engine='RX 6000 build'}) -ne $ExeRx6000) {throw 'Explicit rollback'}
    if ((Select-PlayEngine $hw @{Engine='Newest'}) -ne $ExeMain) {throw 'Explicit newest'}
    if ((Select-PlayEngine $hw @{Engine='Auto';_Bench=1}) -ne $ExeMain) {throw 'Benchmark'}
    if ((Select-PlayEngine @{Gen='RDNA3'} $auto) -ne $ExeMain) {throw 'Wrong generation'}
    $map=@{JAXE_RX6000_AUTO='0'}
    Set-StreamPolicy $hw $auto 'Series X' $map
    if ($map.JAXE_MEMORY_AUTO -ne 1) {throw 'Shading opt-out disabled memory management'}
    $Root = $Bin
    $Defaults.Resolution = '1440p'
    $Defaults.FrameRate = '60'
    $Defaults.UpscaleQuality = 'Quality'
    $Defaults.Console = 'Profile'
    $Defaults.CrashData = 'On'
    $Defaults.Engine = 'Auto'
    $Defaults.StreamBudget = 'Auto'
    $hw.Threads = 24
    $hw.RamGB = 32
    foreach ($card in '6700M','6700 XT') {
        $hw.Gpu = "AMD Radeon RX $card"
        $hw.VramGB = if ($card -eq '6700M') { 10 } else { 12 }
        $Defaults.MeshGuard = 'Auto'
        $map = (Get-Launch $hw $Defaults).Env
        if ($map.JAXE_SHADER_REPLACE -ne (Join-Path $Bin 'shader-replace-rx6000')) { throw "Missing $card package" }
        foreach ($k in 'MESH_WAVE32','SMART_TRIM','COPY_ON_GRAPHICS','HEAP_FIRST_LANE','GUARD_MESH_INDIRECT') {
            if ($map["JAXE_$k"] -ne 1) { throw "Missing $k on $card" }
        }
        if ($map.JAXE_MESH_COUNTS -ne 'exact' -or $map.JAXE_MEMORY_AUTO -ne 1) { throw "$card profile" }
        if ($map.JAXE_TEST_RX6700XT -or $map.JAXE_HEAP_NONUNIFORM) { throw 'Diagnostic settings leaked' }
    }
    if ($map.JAXE_SHADER_OPT -band 0x1000000) { throw 'RX 6000 received the RX 7000 shader mask' }
    if ($map.JAXE_SHADER_OPT -ne 196863) { throw 'RX 6000 lost its tested shader mask (the optimizer bits fault its compiler)' }
    $Defaults.Extra = 'JAXE_RADEON_LIGHTING=1'
    if ((Get-Launch $hw $Defaults).Env.JAXE_RADEON_LIGHTING) { throw 'Lighting replaced RX 6000 shaders' }
    $Defaults.Extra = ''
    $Defaults.MeshGuard = 'Off'
    $Defaults.Engine = 'RX 6000 build'
    $legacy = (Get-Launch $hw $Defaults).Env
    if ($legacy.JAXE_MESH_WAVE32 -or $legacy.JAXE_GUARD_MESH_INDIRECT -ne 0) { throw 'Legacy defaults changed' }
    $Defaults.Engine = 'Auto'
    $hw.Gpu = 'AMD Radeon RX 9070 XT'
    if (Test-MeshGuardGpu $hw) { throw 'Wrong guard model' }
    $hw.Gen = 'RDNA4'
    $hw.VramGB = 16
    $script:MeshGuardTest = $true
    $map = (Get-Launch $hw $Defaults).Env
    if ($map.JAXE_GUARD_MESH_INDIRECT -ne 1 -or $map.JAXE_MESH_COUNTS -ne 'exact' -or
        $map.JAXE_TEST_RX6700XT -or $map.JAXE_STREAM_PRESSURE_MB) { throw 'Native test profile' }
    $script:MeshGuardTest = $false
    $hw.Gen = 'RDNA2'
    $hw.VramGB = 12
    $script:Rx6700Test = $true
    $launch = Get-Launch $hw $Defaults
    $map = $launch.Env
    if ($map.JAXE_TEST_RX6700XT -ne 1 -or $map.JAXE_TEST_VRAM_GB -ne 12 -or $map.JAXE_PRELOAD_THREADS -ne 24 -or
        $map.JAXE_GUARD_MESH_INDIRECT -ne 1 -or $map.JAXE_D3D12_DRED -ne 1 -or
        ($launch.Cmd -join ' ') -notmatch '--card-budget 10240' -or $map.JAXE_HEAP_NONUNIFORM) { throw 'Forced profile' }
    $script:MeshLaneTest = $true
    $map = (Get-Launch $hw $Defaults).Env
    if ($map.JAXE_HEAP_NONUNIFORM -ne 'default,59b1ba494f18c894') { throw 'Wrong per-lane shader' }
    $Defaults.Extra = 'JAXE_GUARD_MESH_INDIRECT=0;JAXE_PRELOAD_THREADS=12;JAXE_CARD_BUDGET_MB=9216'
    $launch = Get-Launch $hw $Defaults
    if ($launch.Env.JAXE_GUARD_MESH_INDIRECT -ne 0 -or $launch.Env.JAXE_PRELOAD_THREADS -ne 12 -or
        ($launch.Cmd -join ' ') -notmatch '--card-budget 9216') { throw 'Extra lost priority' }
    'RX 6000 launch, test profile and rollback checks passed'
} finally {
    foreach ($file in $ExeRx6000,$Rx6000Stamp) { if (Test-Path -LiteralPath $file) {Remove-Item -LiteralPath $file} }
    Remove-Item -LiteralPath $Bin
}
