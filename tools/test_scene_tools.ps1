# Windows PowerShell 5 or PowerShell 7. Only synthetic configuration and shader records.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1", [string]$Engine)
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($Launcher,[ref]$null,[ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($name in 'Invoke-ShaderArchive','Set-LearnedFsrScale','Get-RamNotice','Initialize-ShaderTransfer','Write-ProfileRecord','Get-PortablePaths',
    'Get-PortableSlots','Get-ProfileSlots','Export-PortableProfile','Import-PortableProfile',
    'Write-LauncherSettings','Import-LauncherSettings','Remove-Star') {
    $def = $ast.Find({param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name},$true)
    if (!$def) { throw "Missing $name" }
    . ([scriptblock]::Create($def.Extent.Text))
}
$m = [pscustomobject]@{ Capacity=8GB; ConfiguredClockSpeed=4800 }
if ((Get-RamNotice @($m)) -ne 'ram.one' -or (Get-RamNotice @($m,$m)) -or (Get-RamNotice @())) { throw 'RAM detection' }
if ((Get-RamNotice @($m,[pscustomobject]@{Capacity=4GB;ConfiguredClockSpeed=4800})) -ne 'ram.mixed') { throw 'Mixed modules' }
$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$Root = Join-Path $temp ('jaxe-scene-' + [guid]::NewGuid().ToString('N'))
$Bin = Join-Path $Root 'bin'
$TitleId = '1234'
$DataRoot = Join-Path $Root 'data'
$ProfFile = Join-Path $Root 'profiles.json'
$script:Ini = Join-Path $Root 'jaxe.ini'
$choices = @{ ShadowDistance=@('Auto','low'); ShadowCascades=@('Auto','1','2','3') }
$SeriesProfiles = @('Series X')
$settings = [ordered]@{Profile='Series X'; ShadowDistance='low'; ShadowCascades='2'; GameDir='private'; Extra='local'}
try {
    Write-ProfileRecord "$Bin\bindings.ini" 'Jump=Space'
    Write-ProfileRecord "$DataRoot\$TitleId\pad.ini" 'A=X'
    Write-ProfileRecord $ProfFile '{"Slot1":{"Settings":{"ShadowDistance":"low"},"Extra":"private"}}'
    $profile = Join-Path $Root 'export.jaxeprofile'
    Export-PortableProfile $profile $settings
    $raw = [IO.File]::ReadAllText($profile)
    if ($raw -match 'private|local') { throw 'Machine settings in export' }
    $settings.ShadowDistance = 'Auto'
    Write-ProfileRecord "$DataRoot\$TitleId\pad.ini" 'A=B'
    $backup = Import-PortableProfile $profile $settings
    if ($settings.ShadowDistance -ne 'low' -or $settings.Extra -ne 'local' -or
        [IO.File]::ReadAllText("$backup\pad.ini") -ne 'A=B' -or
        [IO.File]::ReadAllText("$DataRoot\$TitleId\pad.ini") -ne 'A=X') { throw 'Profile round trip' }
    Write-ProfileRecord $profile ($raw.Replace('pad.ini','../x.ini'))
    $failed = $false
    try { Import-PortableProfile $profile $settings } catch { $failed = $true }
    if (!$failed) { throw 'Unknown path accepted' }
    $oldScale = $env:JAXE_UPSCALER_SCALE
    $oldAdaptive = $env:JAXE_ADAPTIVE_FSR
    $oldTarget = $env:JAXE_FSR_TARGET_FPS
    $oldRate = $env:JAXE_FRAME_RATE
    try {
        $env:JAXE_UPSCALER_SCALE = $null
        $env:JAXE_ADAPTIVE_FSR = $null
        $env:JAXE_FSR_TARGET_FPS = $null
        $env:JAXE_FRAME_RATE = $null
        $hw = @{Gpu='test';DriverVersion='a'}
        $e = @{JAXE_UPSCALER='fsr'}
        Set-LearnedFsrScale $e $settings $hw 1080 'Quality' 60 $false $Root
        if (!$e.JAXE_FSR_LEARN_PROFILE -or $e.Contains('JAXE_UPSCALER_SCALE')) { throw 'First launch must learn without overriding scale' }
        $advice = Join-Path $Root 'fsr-recommendation.txt'
        [IO.File]::WriteAllLines($advice,@('Recommended FSR scale 0.62 (current 0.67, target 60 FPS)',$e.JAXE_FSR_LEARN_PROFILE))
        Set-LearnedFsrScale $e $settings $hw 1080 'Quality' 60 $false $Root
        if ($e.JAXE_UPSCALER_SCALE -cne '0.62') { throw 'Advice was not applied' }
        $floors = @{'Ultra Quality'='0.72';Quality='0.62';Balanced='0.53';Performance='0.45';'Ultra Performance'='0.33'}
        foreach ($quality in $floors.Keys) {
            $learn = @{JAXE_UPSCALER='fsr'}
            Set-LearnedFsrScale $learn $settings $hw 1440 $quality 60 $false $Root
            [IO.File]::WriteAllLines($advice,@('Recommended FSR scale 0.33 (current 0.38, target 60 FPS)',$learn.JAXE_FSR_LEARN_PROFILE))
            $again = @{JAXE_UPSCALER='fsr'}
            Set-LearnedFsrScale $again $settings $hw 1440 $quality 60 $false $Root
            if ($again.JAXE_UPSCALER_SCALE -cne $floors[$quality]) { throw "Cumulative FSR drop for $quality" }
        }
        [IO.File]::WriteAllLines($advice,@('Recommended FSR scale 0.62 (current 0.67, target 60 FPS)',$e.JAXE_FSR_LEARN_PROFILE))
        $generic = @{JAXE_UPSCALER='fsr'}
        $settings.GenericProfile = 'On'
        Set-LearnedFsrScale $generic $settings $hw 1080 'Quality' 60 $false $Root
        if ($generic.Contains('JAXE_UPSCALER_SCALE')) { throw 'Generic launch reused the detected profile advice' }
        $settings.GenericProfile = 'Off'
        $off = @{JAXE_UPSCALER='fsr';JAXE_ADAPTIVE_FSR='0'}
        Set-LearnedFsrScale $off $settings $hw 1080 'Quality' 60 $false $Root
        if ($off.Contains('JAXE_UPSCALER_SCALE') -or $off.Contains('JAXE_FSR_LEARN_PROFILE')) { throw 'FSR opt-out ignored' }
        $capped = @{JAXE_UPSCALER='fsr'}
        Set-LearnedFsrScale $capped $settings $hw 1080 'Quality' '30 game, 60 shown' $false $Root
        if ($capped.JAXE_FSR_TARGET_FPS -ne '30') { throw 'Frame generation must use the base cap' }
        $manual = @{JAXE_UPSCALER='fsr';JAXE_FSR_TARGET_FPS='45'}
        Set-LearnedFsrScale $manual $settings $hw 1080 'Quality' 30 $false $Root
        if ($manual.JAXE_FSR_TARGET_FPS -ne '45') { throw 'Explicit target lost' }
        $e.JAXE_UPSCALER_SCALE = '0.85'
        Set-LearnedFsrScale $e $settings $hw 1080 'Quality' 60 $false $Root
        if ($e.JAXE_UPSCALER_SCALE -cne '0.85') { throw 'Manual scale lost' }
        $e.Remove('JAXE_UPSCALER_SCALE')
        Set-LearnedFsrScale $e $settings $hw 1440 'Quality' 60 $false $Root
        if ($e.Contains('JAXE_UPSCALER_SCALE')) { throw 'Stale advice reused' }
        $e.JAXE_DRIVE_BENCH = '1'
        Set-LearnedFsrScale $e $settings $hw 1080 'Quality' 60 $false $Root
        if ($e.Contains('JAXE_UPSCALER_SCALE')) { throw 'Benchmark inherited advice' }
        # Native is the full output size. Advice for it stays a suggestion.
        $native = @{JAXE_UPSCALER='fsr'}
        Set-LearnedFsrScale $native $settings $hw 1080 'Native' 60 $false $Root
        [IO.File]::WriteAllLines($advice,@('Recommended FSR scale 0.95 (current 1.00, target 60 FPS)',$native.JAXE_FSR_LEARN_PROFILE))
        Set-LearnedFsrScale $native $settings $hw 1080 'Native' 60 $false $Root
        if ($native.Contains('JAXE_UPSCALER_SCALE')) { throw 'Native was lowered' }
    } finally {
        $env:JAXE_UPSCALER_SCALE = $oldScale
        $env:JAXE_ADAPTIVE_FSR = $oldAdaptive
        $env:JAXE_FSR_TARGET_FPS = $oldTarget
        $env:JAXE_FRAME_RATE = $oldRate
    }
    Initialize-ShaderTransfer
    $dir = "$Root\cache"
    $key = 'a' * 62
    $out = "$Root\backup.jaxeshaders"
    [void][IO.Directory]::CreateDirectory("$dir\00")
    $data = [byte[]]::new(44)
    [Text.Encoding]::ASCII.GetBytes('VSH1').CopyTo($data,0)
    [Text.Encoding]::ASCII.GetBytes('DXBC').CopyTo($data,12)
    $data[8] = 32
    [IO.File]::WriteAllBytes("$dir\00\$key",$data)
    if ([JaxeShaderTransfer]::Transfer($dir,$out,'engine-a',$false) -ne 1) { throw 'Export' }
    $dest = "$Root\restore"
    $failed = $false
    try { [JaxeShaderTransfer]::Transfer($dest,$out,'engine-b',$true) } catch { $failed = $true }
    if (!$failed -or (Test-Path "$dest\00\$key")) { throw 'Incompatible archive accepted' }
    if ([JaxeShaderTransfer]::Transfer($dest,$out,'engine-a',$true) -ne 1 -or
        [JaxeShaderTransfer]::Transfer($dest,$out,'engine-a',$true) -ne 0) { throw 'Shader restore or existing shard changed' }
    if ($Engine) {
        Add-Type -AssemblyName System.Windows.Forms
        $Engine = (Resolve-Path -LiteralPath $Engine).Path
        if ((Invoke-ShaderArchive $Engine "$Root\legacy" $out 'engine-a' $true) -ne 1) { throw 'Legacy import' }
        $folder = "$Root\new cache"
        [void][IO.Directory]::CreateDirectory("$folder\pipelines")
        [IO.File]::WriteAllText("$folder\pipelines\used-pipelines.txt", ('a' * 32))
        $v2 = "$Root\verified snapshot.jaxeshaders"
        if ((Invoke-ShaderArchive $Engine $folder $v2 'engine-a' $false) -ne 1) { throw 'New export' }
        $failed = $false
        try { Invoke-ShaderArchive $Engine "$Root\other" $v2 'engine-b' $true } catch { $failed = $true }
        if (!$failed -or (Test-Path "$Root\other\pipelines\used-pipelines.txt")) { throw 'Foreign metadata' }
        if ((Invoke-ShaderArchive $Engine "$Root\valid" $v2 'engine-a' $true) -ne 1 -or
            (Invoke-ShaderArchive $Engine "$Root\valid" $v2 'engine-a' $true) -ne 0 -or
            [IO.File]::ReadAllText("$Root\valid\pipelines\used-pipelines.txt") -cne ('a' * 32)) { throw 'Metadata restore' }
    }
    $bad = [IO.File]::ReadAllBytes($out)
    $bad[-10] = $bad[-10] -bxor 1
    [IO.File]::WriteAllBytes($out,$bad)
    $failed = $false
    try { [JaxeShaderTransfer]::Transfer("$Root\bad",$out,'engine-a',$true) } catch { $failed = $true }
    if (!$failed -or (Test-Path "$Root\bad\00\$key")) { throw 'Corrupt archive accepted' }
    'RAM, portable configuration and shader archive checks passed'
} finally {
    $checked = [IO.Path]::GetFullPath($Root)
    if ([IO.Path]::GetDirectoryName($checked) -eq $temp.TrimEnd('\') -and [IO.Path]::GetFileName($checked) -match '^jaxe-scene-[0-9a-f]{32}$' -and [IO.Directory]::Exists($checked)) {
        Remove-Item -LiteralPath $checked -Recurse -Force
    }
}
