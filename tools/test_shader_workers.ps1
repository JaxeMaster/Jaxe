# Run Get-Launch without starting the WPF launcher or installing any DLLs.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$Root = Join-Path $PSScriptRoot '..\release'
$Bin = Join-Path $Root 'bin'
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $Root 'jaxe.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw ($errors -join "`n") }
foreach ($node in $ast.EndBlock.Statements) {
    if (($node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and
         $node.Name -in 'Get-LinkedFrameGen','Set-StreamPolicy','Set-LensEffects','Test-FlareEngine','Get-LensEffectsIssue','Select-PlayEngine','Test-MeshGuardGpu','Test-WantOldEngine','Set-UploadPolicy','Get-CpuLayout','Get-IntelModel','Get-CpuWorkerPlan','Get-CpuBalance','Set-LearnedFsrScale','Get-HardwareSupport','Get-Launch','Set-ReflectionSettings','Set-RadeonLighting','Resolve-AmdNrQuick','Get-Profile','Get-ProfileDisplay','Get-Series','Get-SeriesProfile',
            'Remove-Star','Get-GameResolution','Get-GameUltrawide','Get-GameQuality','Get-GameDisplay',
            'Get-GameFsrVersion','Set-FrameGenKey','Get-ThemeHex') -or
        ($node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
         $node.Left.Extent.Text -match '^\$(Defaults|Linked\w+)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Get-UltrawideSize { $null }
# Exercise routing as though a separate rollback executable is bundled.
function Test-Rx6000Package($hw, $s) { Test-WantOldEngine $hw $s }
function Test-OldEngine($hw, $s) { Test-WantOldEngine $hw $s }
function Test-Rx6000Package($hw, $s) { Test-WantOldEngine $hw $s }
function Test-WindowsHdr { $false }
$hw = @{ Gen = 'RDNA4'; IsAMD = $true }
$Defaults.Resolution = '1080p'
$hw.Threads = 24
$hw.VramGB = 16
$hw.RamGB = 64
$hw.Gpu = 'AMD Radeon RX 9070 XT'
foreach ($case in @(@('Auto',''), @('Max','max'), @('Fewer','medium'), @('Few','low'))) {
    $Defaults.CompileThreads = $case[0]
    $Defaults.Extra = ''
    $request = (Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS
    if ("$request" -ne $case[1]) { throw "Unexpected worker setting for $($case[0]) = $request" }
}
$Defaults.CompileThreads = 'Max'
$Defaults.Extra = 'JAXE_PRELOAD_THREADS=24'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne '24') {
    throw 'Max overrode the explicit worker request'
}
# Feed real x64 Windows record layouts to the same parser used by Get-Hardware.
# Avoid depending on the machine that runs the test or its current affinity.
if ([IntPtr]::Size -eq 8) {
    $stub = @{ NumberOfLogicalProcessors = 4; NumberOfCores = 3 }
    $null = Get-CpuLayout @($stub) 4
    if ((Get-CpuLayout @($stub,$stub) 4) -or (Get-CpuLayout @($stub) 2)) { throw 'Partial processor data accepted' }
    $raw = New-Object byte[] 144
    foreach ($offset in 0,48,96) {
        $raw[$offset + 4] = 48
        $raw[$offset + 30] = 1
    }
    # The fast core has logical processors 0 and 3. Its record comes second.
    $raw[32] = 2
    $raw[48+9] = 12
    $raw[48+32] = 9
    $raw[96+9] = 3
    $raw[96+32] = 4
    $layout = [jaxeLauncher.CpuLayout]::Parse($raw, 144, 15)
    if ($layout.Cores -ne 3 -or $layout.Threads -ne 4 -or $layout.Fast -ne 1 -or
        $layout.FastThreads -ne 2 -or $layout.Classes -ne 3 -or $layout.Middle -ne 1) { throw 'Wrong efficiency classes' }
    if ([jaxeLauncher.CpuLayout]::Parse($raw, 144, 7) -or [jaxeLauncher.CpuLayout]::Parse($raw, 143, 15)) {
        throw 'Clipped or partial records accepted'
    }
    foreach ($bad in @(@(0,1), @(4,0), @(30,2), @(40,1), @(32,0), @(32,3), @(9,12))) {
        $copy = $raw.Clone()
        $copy[$bad[0]] = $bad[1]
        if ([jaxeLauncher.CpuLayout]::Parse($copy, 144, 15)) { throw "Malformed core record accepted at $($bad[0])" }
    }
}
# Check the actual environment without launching the game.
$Defaults.CompileThreads = 'Auto'
$Defaults.Engine = 'Newest'
function Set-TestCpu($vendor, $name, [int]$cores, [int]$threads, [int]$fast = $cores, [int]$middle = ($cores - $fast)) {
    $hw.Cpu = $name
    $hw.CpuVendor = $vendor
    $hw.Threads = $threads
    $hw.CpuLayout = @{
        Cores = $cores; Threads = $threads; Fast = $fast; FastThreads = $threads - ($cores - $fast)
        Classes = 1 + [int]($fast -lt $cores) + [int](($fast + $middle) -lt $cores); Middle = $middle
    }
}
function Assert-Workers($profile, $compile, $audio, $record, $storage) {
    $launch = Get-Launch $hw $Defaults
    $map = $launch.Env
    $expect = if ($profile) { "$profile on" } else { 'standard' }
    if ($launch.CpuPolicy -ne $expect -or $map.Contains('JAXE_CPU_BALANCED') -ne [bool]$profile) {
        throw "$($hw.Cpu) expected $expect, got $($launch.CpuPolicy)"
    }
    foreach ($pair in @(@('PRELOAD_THREADS',$compile), @('APU_WORKERS',$audio),
                        @('SUBRENDER_WORKERS',$record), @('DSTORAGE_WORKERS',$storage))) {
        $key = 'JAXE_' + $pair[0]
        if ($pair[1]) {
            if ($map[$key] -ne $pair[1]) { throw "$($hw.Cpu) expected $key=$($pair[1]), got $($map[$key])" }
        } elseif ($map.Contains($key)) { throw "$($hw.Cpu) unexpected $key=$($map[$key])" }
    }
}
$Defaults.Extra = ''
Set-TestCpu AuthenticAMD 'AMD Ryzen 3 3100' 4 8
Assert-Workers Ryzen 2 2 5
Set-TestCpu AuthenticAMD 'AMD Ryzen 7 5800X3D 8-Core Processor' 8 16
Assert-Workers Ryzen 5 4 5
# Equal thread counts must not make an SMT-off chip inherit a smaller preset.
foreach ($count in 4,6,8,12,16) {
    Set-TestCpu AuthenticAMD "AMD Ryzen $count-Core Processor" $count $count
    Assert-Workers ''
}
Set-TestCpu AuthenticAMD 'AMD Ryzen 9 9900X 12-Core Processor' 6 12
Assert-Workers ''
Set-TestCpu AuthenticAMD 'AMD Ryzen 7 5800X3D 8-Core Processor' 8 12
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-6700HQ' 4 4
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12400F' 6 6
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-9900K' 8 8
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-9900K' 4 8
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700K' 8 16
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12600K' 6 12
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12600' 6 12
Assert-Workers 'Intel Core' 4 1
Set-TestCpu AuthenticAMD 'AMD Ryzen 9 9900X 12-Core Processor' 12 24
Assert-Workers '' 0 0 5 8
$Defaults.Extra = 'JAXE_ASYNC_COMPUTE=0'
Assert-Workers '' 0 0 0 8
$Defaults.Extra = ''
$Defaults.ShadowDistance = 'low'
$Defaults.ShadowCascades = '2'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_SHADOW_DISTANCE -ne 'low' -or $map.JAXE_SHADOW_CASCADES -ne '2' -or $map.JAXE_ASYNC_COMPUTE -ne '1') { throw 'Independent shadow and compute settings' }
$Defaults.ShadowDistance = 'Auto'
$Defaults.ShadowCascades = 'Auto'
Set-TestCpu AuthenticAMD 'AMD Ryzen 9 9900X 12-Core Processor' 12 12
Assert-Workers ''
Set-TestCpu AuthenticAMD 'AMD Ryzen 3 2200G' 4 4
Assert-Workers ''
Set-TestCpu AuthenticAMD 'AMD Ryzen Threadripper 1900X' 8 16
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-7600K' 4 4
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-6700HQ' 4 8
Assert-Workers 'Intel Core' 2 1
Set-TestCpu GenuineIntel '12th Gen Intel(R) Core(TM) i5-12400F' 6 12
Assert-Workers 'Intel Core' 4 1
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-9900K' 8 16
Assert-Workers 'Intel Core' 6
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-10900K' 10 20
Assert-Workers '' 0 0 5 8
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-1260P' 12 16 4
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900K' 24 32 8
Assert-Workers '' 0 0 5 8
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700H' 14 20 6
Assert-Workers 'Intel hybrid' 0 0 5 5
$hw.Gen = 'Other'
$hw.Gpu = 'NVIDIA GeForce RTX 4060 Laptop GPU'
$hw.IsAMD = $false
Assert-Workers 'Intel hybrid' 10 0 0 5
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6 8
Assert-Workers 'Intel hybrid' 10 0 0 5
$hw.RamGB = 16
Assert-Workers 'Intel hybrid' 10 0 0 4
if ((Get-Launch $hw $Defaults).Env.JAXE_DSTORAGE_AUTO_WORKERS -ne 4) {
    throw 'Automatic hybrid storage budget was indistinguishable from a manual worker count'
}
$Defaults.Extra = 'JAXE_DSTORAGE_WORKERS=4;JAXE_STREAM_GUARD=0;JAXE_STREAM_FIFO=0;JAXE_STREAM_COOPERATE=1'
$map = (Get-Launch $hw $Defaults).Env
if ($map.Contains('JAXE_DSTORAGE_AUTO_WORKERS') -or $map.JAXE_STREAM_GUARD -ne '0' -or
    $map.JAXE_STREAM_FIFO -ne '0' -or $map.JAXE_STREAM_COOPERATE -ne '1') {
    throw 'Explicit streaming overrides were lost'
}
$Defaults.Extra = 'JAXE_DSTORAGE_WORKERS=7;JAXE_PRELOAD_CPU=2'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_DSTORAGE_WORKERS -ne '7' -or $map.Contains('JAXE_PRELOAD_THREADS') -or
    $map.Contains('JAXE_CPU_BALANCED')) { throw 'Intel preset beat individual overrides' }
$Defaults.Extra = ''
$hw.RamGB = 24
function Assert-ModelFlags([string]$expected) {
    $launch = Get-Launch $hw $Defaults
    $keys = 'JAXE_HELPER_PRIORITY','JAXE_SUBMIT_AHEAD_PRIORITY','JAXE_SUBRENDER_ORDER'
    $found = foreach ($key in $keys) {
        if ($launch.Env.Contains($key)) { "$key=$($launch.Env[$key])" }
    }
    if (($found -join ';') -ne $expected) { throw "$($hw.Cpu) got $found, expected $expected" }
}
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6
Assert-Workers 'Intel hybrid' 10 0 0 5
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 155H' 16 22 6 6
Assert-Workers '' 0 0 0 8
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 999H' 16 22 6 8
Assert-Workers '' 0 0 0 8
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12400F CPU @ 2.50GHz' 6 12
Assert-ModelFlags 'JAXE_HELPER_PRIORITY=above'
$Defaults.Extra = 'JAXE_HELPER_PRIORITY=auto'
Assert-ModelFlags 'JAXE_HELPER_PRIORITY=auto'
$Defaults.Extra = 'JAXE_RECORD_PRIORITY=1'
Assert-ModelFlags ''
$Defaults.Extra = ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12400' 6 12
Assert-ModelFlags ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12600K' 10 16 6
Assert-ModelFlags 'JAXE_SUBMIT_AHEAD_PRIORITY=above'
$Defaults.Extra = 'JAXE_SUBMIT_AHEAD=0'
Assert-ModelFlags ''
$Defaults.Extra = ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12600K' 10 10 6
Assert-ModelFlags ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12600KF' 10 16 6
Assert-ModelFlags ''
Set-TestCpu GenuineIntel '13th Gen Intel(R) Core(TM) i5-13500H' 12 16 4
if ((Get-Launch $hw $Defaults).Env.JAXE_TITLE_PRIO_CLAMP -ne 'normal') { throw '13500H title limit missing' }
$Defaults.Extra = 'JAXE_TITLE_PRIO_CLAMP=0'
if ((Get-Launch $hw $Defaults).Env.JAXE_TITLE_PRIO_CLAMP -ne '0') { throw 'Manual title opt-out ignored' }
$Defaults.Extra = ''
Set-TestCpu GenuineIntel '13th Gen Intel(R) Core(TM) i5-13500H' 12 12 4
if ((Get-Launch $hw $Defaults).Env.JAXE_TITLE_PRIO_CLAMP -ne 1) { throw '13500H HT-off title override' }
Set-TestCpu GenuineIntel '13th Gen Intel(R) Core(TM) i5-13600KF' 14 20 6
Assert-ModelFlags 'JAXE_SUBRENDER_ORDER=1'
$Defaults.Extra = 'JAXE_SUBRENDER_WORKERS=7'
Assert-ModelFlags ''
$Defaults.Extra = 'JAXE_CPU_BALANCED=0'
Assert-ModelFlags ''
$Defaults.Extra = ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-13600K' 14 20 6
Assert-ModelFlags ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-13600KF' 14 14 6
Assert-ModelFlags ''
Set-TestCpu AuthenticAMD 'AMD Ryzen 5 5600H' 6 12
$Defaults.Extra = 'JAXE_HELPER_PRIORITY=above;JAXE_SUBMIT_AHEAD_PRIORITY=above;JAXE_SUBRENDER_ORDER=1'
Assert-ModelFlags ''
$Defaults.Extra = ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900HX' 24 32 8
Assert-Workers 'Intel hybrid' 16 0 0 6
$hw.RamGB = 64
Assert-Workers 'Intel hybrid' 16 0 0 8
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-14900HX' 24 24 8
Assert-Workers 'Intel hybrid' 16 0 0 6
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i7-12700H' 14 14 6
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 9 285K' 24 24 8
Assert-Workers 'Intel hybrid' 16 0 0 6
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 258V' 8 8 4
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) Ultra 7 258V' 8 8
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12450H' 8 8
Assert-Workers ''
$Defaults.Extra = 'JAXE_CPU_BALANCED=1'
Set-TestCpu AuthenticAMD 'AMD Ryzen 7 5800X3D 8-Core Processor' 8 8
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i9-9900K' 8 8
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12400F' 6 12
$script:IrradianceLimit = $true
Assert-Workers ''
$script:IrradianceLimit = $false
foreach ($name in @('', 'AMD Ryzen 5 5600H', 'Intel(R) Xeon(R) CPU', 'Intel(R) Core(TM) i3-N305', 'Intel 6-Core Processor')) {
    Set-TestCpu GenuineIntel $name 6 12
    Assert-Workers ''
}
Set-TestCpu AuthenticAMD 'Intel(R) Core(TM) i5-12400' 6 12
Assert-Workers ''
Set-TestCpu GenuineIntel 'Intel(R) Core(TM) i5-12400' 6 12
$hw.CpuLayout.Threads = 10
Assert-Workers ''
$hw.CpuLayout = $null
Assert-Workers ''
Set-TestCpu AuthenticAMD 'AMD Ryzen 5 5600H with Radeon Graphics' 6 12
Assert-Workers Ryzen 4 3 5
$Defaults.Extra = ''
Assert-Workers Ryzen 4 3 5
$Defaults.Extra = 'JAXE_CPU_BALANCED=0'
$map = (Get-Launch $hw $Defaults).Env
if ($map.Contains('JAXE_APU_WORKERS') -or $map.Contains('JAXE_SUBRENDER_WORKERS') -or
    $map.Contains('JAXE_PRELOAD_THREADS')) { throw 'Opt-out ignored' }
$hw.IsAMD = $true
$hw.Gen = 'RDNA4'
$hw.Gpu = 'AMD Radeon RX 9070 XT'
Set-TestCpu AuthenticAMD 'AMD Ryzen 7 5700X3D 8-Core Processor' 8 16
$Defaults.Extra = 'APU_WORKERS=0;JAXE_SUBRENDER_WORKERS=7;JAXE_DSTORAGE_WORKERS=8;JAXE_PRELOAD_CPU=6'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_APU_WORKERS -ne '0' -or $map.JAXE_SUBRENDER_WORKERS -ne '7' -or
    $map.JAXE_DSTORAGE_WORKERS -ne '8' -or $map.Contains('JAXE_PRELOAD_THREADS') -or
    $map.JAXE_PRELOAD_CPU -ne '6') { throw 'Explicit worker settings lost precedence' }
$Defaults.CompileThreads = 'Max'
$Defaults.Extra = ''
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') { throw 'Balanced preset overrode Max' }
$hw.Gen = 'RDNA2'
$hw.Gpu = 'AMD Radeon RX 6700 XT'
$hw.VramGB = 12
$Defaults.Extra = ''
$Defaults.Engine = 'Newest'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') {
    throw 'RDNA2 on Newest must use the original Max setting'
}
$Defaults.Engine = 'RX 6000 build'
if ((Get-Launch $hw $Defaults).Env.JAXE_PRELOAD_THREADS -ne 'max') {
    throw 'The RX 6000 rollback engine must retain its own Max policy'
}
$Defaults.Extra = 'JAXE_CPU_BALANCED=1'
$map = (Get-Launch $hw $Defaults).Env
if ($map.JAXE_DSTORAGE_WORKERS -ne 8 -or $map.Contains('JAXE_APU_WORKERS') -or
    $map.Contains('JAXE_SUBRENDER_WORKERS')) { throw 'RX 6000 rollback worker defaults changed' }
Write-Output 'CPU and shader worker presets, Extra precedence and RX 6000 rollback passed.'
