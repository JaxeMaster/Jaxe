# No game, network, real BITS jobs or installed packages.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot '..\release\jaxe.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw $errors[0] }
foreach ($node in $ast.FindAll({param($n)
    $n -is [Management.Automation.Language.FunctionDefinitionAst] -or
    $n -is [Management.Automation.Language.AssignmentStatementAst]
}, $true)) {
    if (($node -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -match '^(\w+-Neural\w+|Update-PlayPackages|Get-Sha256|Test-AmdNr\w*|Test-Xess|Get-AmdNr|Get-Anr|Get-Xess|Set-AmdNr|Update-OptiFile|Update-AmdNrStatusCard)$') -or
        ($node -is [Management.Automation.Language.AssignmentStatementAst] -and
        $node.Left.Extent.Text -match '^\$(AmdNr(?:Launcher|Mochi)?|Xess|Anr)(Url|Sha|Ver)$')) {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Assert-Equal($value, $expected, $case) {
    if ($value -ne $expected) { throw "$case expected '$expected', got '$value'" }
}
function Write-Fixture($path, $value = 'old') {
    [void][IO.Directory]::CreateDirectory((Split-Path $path))
    [IO.File]::WriteAllText($path, $value)
}
function New-TestArchive($name, $files) {
    $src = "$Root\fixture-$name"
    foreach ($rel in $files) { Write-Fixture "$src\$rel" 'new' }
    [IO.Compression.ZipFile]::CreateFromDirectory($src, "$Root\$name.zip")
    Get-Sha256 "$Root\$name.zip"
}
function Get-Process { if ($script:running) { 'game' } }
function Initialize-AmdNrRuntime { 'Ready' }
function TL($key, $text) { $text }
function Res {}
function Invoke-Background($work, $workArgs, $seconds) { & $work @workArgs }
function Show-Toast { $script:messages++ }
function Show-Msg { $script:messages++ }
function Get-BitsTransfer($Name) { $script:lookups++; $jobs[$Name] }
function Start-BitsTransfer($Source,$Destination,$DisplayName,$Description,[switch]$Asynchronous,$Priority,$RetryTimeout) {
    $script:starts++
    if (!$Asynchronous -or $Priority -ne 'Low') { $script:wrongMode = $true }
    if ($script:offline) { throw 'Offline' }
    $jobs[$DisplayName] = @{
        FileList = @(@{ LocalName = $Destination; RemoteName = $Source })
        Description = $Description; JobState = 'Transferring'; DisplayName = $DisplayName
    }
}
function Remove-BitsTransfer($BitsJob) { $jobs.Remove($BitsJob.DisplayName) }
function Complete-BitsTransfer($BitsJob) {
    [IO.File]::Copy($script:download, $BitsJob.FileList[0].LocalName)
    Remove-BitsTransfer $BitsJob
}

$Root = Join-Path $env:TEMP ('jaxe nr update ' + [guid]::NewGuid().ToString('N'))
$Bin = "$Root\bin"
$AmdNrDir = "$Root\amdnr"
$jobs = @{}
$messages = $starts = $lookups = 0
try {
    $play = @{ AmdNr = @{ Runtime = 'Auto' } }
    Update-PlayPackages $play $true
    Assert-Equal $lookups 0 'Missing packages remain opt-in'
    Write-Fixture "$AmdNrDir\OptiScaler.dll"
    Write-Fixture "$AmdNrDir\OptiScaler.ini"
    Write-Fixture "$AmdNrDir\dlssnr-amd\dlssnr.bin" 'local'
    Write-Fixture "$AmdNrDir\MochizukiNrRuntime.dll"
    Update-PlayPackages $play $false
    Assert-Equal $lookups 0 'Unmarked suite and runtime left alone'
    $suite = Get-NeuralPackage suite
    $mochi = Get-NeuralPackage mochi
    Write-Fixture "$AmdNrDir\amdnr-version.txt" ($suite.Version + [Environment]::NewLine + $suite.Sha)
    Write-Fixture "$AmdNrDir\mochi-version.txt" ($mochi.Version + [Environment]::NewLine + $mochi.Sha)
    Update-PlayPackages $play $false
    Assert-Equal $lookups 0 'Current packages require no service call'
    $suite.Version = '0.3.5.8.9'
    Write-Fixture "$AmdNrDir\amdnr-version.txt" '0.3.5.8.10'
    Assert-Equal (Test-NeuralUpgrade $suite) $false 'Never downgrade five-part versions'
    $suite.Version = '0.3.5.8.11'
    Assert-Equal (Test-NeuralUpgrade $suite) $true 'Five-part upgrade'
    $AmdNrVer = '0.3.5.8.11'
    $nrChipSuite = @{ Label = @{} }
    $nrChipMochi = $nrChipXess = $nrChipLch = @{ Label = @{} }
    $nrDlSuiteBtn = $nrDlMochiBtn = $nrDlXessBtn = $nrDlLchBtn = @{ Label = @{} }
    Update-AmdNrStatusCard
    Assert-Equal $nrChipSuite.Label.Text 'AMD-NR Suite 0.3.5.8.10: Installed' 'Show the installed version'
    $AmdNrSha = New-TestArchive suite @('OptiScaler.dll','OptiScaler.ini','OptiScaler\test.dll','dlssnr-amd\dlssnr.bin',
        'dlssnr-amd\shaders\shared.spv','dlssnr-amd\shaders\runtime\private.spv')
    Write-Fixture "$AmdNrDir\dlssnr-amd\shaders\shared.spv" 'mochi'
    Write-Fixture "$AmdNrDir\dlssnr-amd\shaders\runtime\private.spv"
    $AmdNrMochiVer = '0.1.1'
    Write-Fixture "$AmdNrDir\mochi-version.txt" $AmdNrMochiVer
    $AmdNrMochiSha = New-TestArchive mochi @('MochizukiNrRuntime.dll','model-tools\dlssnr_extract_model.exe')
    Write-Fixture "$Bin\OptiScaler.ini" 'manual'
    Update-PlayPackages $play $false
    Assert-Equal $lookups 0 'Manual OptiScaler'
    [IO.File]::Delete("$Bin\OptiScaler.ini")
    Update-PlayPackages @{} $false
    Assert-Equal $lookups 0 'Feature off'
    Update-PlayPackages @{ AmdNr = @{ Runtime = 'Off' } } $false
    Assert-Equal $starts 1 'Frame generation alone only queues the suite'
    Update-PlayPackages $play $false
    Update-PlayPackages $play $false
    Assert-Equal $starts 2 'Same-version repack and no duplicate transfers'
    Assert-Equal ([bool]$wrongMode) $false 'Background priority'
    Assert-Equal $jobs['Jaxe mochi'].Description $AmdNrMochiSha 'Approved digest'
    Assert-Equal $jobs['Jaxe suite'].FileList[0].RemoteName $AmdNrUrl 'Approved URL'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\OptiScaler.dll")) 'old' 'No change while downloading'
    $download = "$Root\suite.zip"
    $jobs['Jaxe suite'].JobState = 'Transferred'
    $running = $true
    Update-PlayPackages $play $false
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\OptiScaler.dll")) 'old' 'Game still running'
    $running = $false
    # Lock the last write to force rollback after the other files were replaced.
    Write-Fixture "$AmdNrDir\.jaxe-sync-v1" 'old cache'
    $lock = [IO.File]::OpenRead("$AmdNrDir\amdnr-version.txt")
    try { Update-PlayPackages $play $false } finally { $lock.Dispose() }
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\OptiScaler.dll")) 'old' 'Locked receipt restores original'
    Assert-Equal ([IO.File]::Exists("$AmdNrDir\OptiScaler\test.dll")) $false 'Rollback removes additions'
    Assert-Equal ([IO.File]::Exists("$Root\.jaxe-packages\suite.pkg")) $true 'Keep the verified download for retry'
    Assert-Equal ([IO.File]::Exists("$AmdNrDir\.jaxe-sync-v1")) $true 'No cache invalidation on rollback'
    Update-PlayPackages $play $false
    Assert-Equal ([IO.File]::Exists("$AmdNrDir\.jaxe-sync-v1")) $false 'Recheck cached files after upgrade'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\OptiScaler.dll")) 'new' 'Apply ready update'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\dlssnr-amd\dlssnr.bin")) 'local' 'Preserve local models'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\dlssnr-amd\shaders\shared.spv")) 'mochi' 'Preserve Mochi shaders'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\dlssnr-amd\shaders\runtime\private.spv")) 'new' 'Update suite-only shaders'
    Assert-Equal (Read-NeuralStamp (Get-NeuralPackage suite)).Sha $AmdNrSha 'Record installed digest'
    Assert-Equal $nrChipSuite.Label.Text 'AMD-NR Suite 0.3.5.8.11: Installed' 'Refresh existing status after upgrade'
    $jobs['Jaxe mochi'].JobState = 'Transferred'
    Update-PlayPackages $play $false
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\MochizukiNrRuntime.dll")) 'old' 'Bad digest rejected'
    Update-PlayPackages $play $false
    Assert-Equal $starts 2 'Back off after a rejected download'
    [IO.File]::SetLastWriteTimeUtc("$Root\.jaxe-packages\mochi.attempt", [datetime]::UtcNow.AddDays(-1))
    $offline = $true
    Update-PlayPackages $play $false
    $offline = $false
    Assert-Equal $starts 3 'Retry after cooldown'
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\MochizukiNrRuntime.dll")) 'old' 'Offline keeps working runtime'
    [IO.File]::Copy("$Root\mochi.zip","$Root\.jaxe-packages\mochi.pkg")
    Update-PlayPackages $play $false
    Assert-Equal ([IO.File]::ReadAllText("$AmdNrDir\MochizukiNrRuntime.dll")) 'new' 'Verified repack'
    Assert-Equal (Test-NeuralUpgrade (Get-NeuralPackage mochi)) $false 'Remember repack'
    Write-Fixture "$Bin\OptiScaler\test.dll" 'old'
    [IO.File]::SetLastWriteTimeUtc("$Bin\OptiScaler\test.dll", [datetime]::UtcNow.AddDays(-1))
    $nr = @{ Runtime = 'Off'; FgMode = 'XeFG 5x'; Fsr4Fast = 'Off (Stock)'; Rtgi = 'Off'; Gi = 'Off'; Look = 'Off'; RayRegen = 'Off' }
    Assert-Equal (Set-AmdNr $nr @{}) $true 'Deploy updated DLLs'
    Assert-Equal ([IO.File]::ReadAllText("$Bin\OptiScaler\test.dll")) 'new' 'Same-size replacement'
    Assert-Equal ([IO.File]::ReadAllText("$Bin\MochizukiNrRuntime.dll")) 'new' 'Updated Mochi deployed'

    $src = "$AmdNrDir\dlssnr-amd\shaders\test.spv"
    $dst = "$Bin\dlssnr-amd\shaders\test.spv"
    Write-Fixture $src 'one'
    Write-Fixture $dst 'bad'
    Write-Fixture "$Bin\dlssnr-amd\personal.bin" 'mine'
    Write-Fixture "$AmdNrDir\FSR4Fast\test.dll" 'new'
    $first = Sync-NeuralFiles $AmdNrDir $Bin
    Assert-Equal $first.Retry.Count 0 'Initial sync'
    Assert-Equal ([IO.File]::ReadAllText($dst)) 'one' 'Check existing same-size shader'
    $second = Sync-NeuralFiles $AmdNrDir $Bin
    Assert-Equal ($second.Hits -gt $first.Hits) $true 'Reuse verified shader'
    Write-Fixture $dst 'bad'
    [IO.File]::SetLastWriteTimeUtc($dst, [datetime]::UtcNow.AddDays(-1))
    Write-Fixture "$Bin\FSR4Fast\test.dll" 'bad'
    [IO.File]::SetLastWriteTimeUtc("$Bin\FSR4Fast\test.dll", [IO.File]::GetLastWriteTimeUtc("$AmdNrDir\FSR4Fast\test.dll"))
    $null = Sync-NeuralFiles $AmdNrDir $Bin
    Assert-Equal ([IO.File]::ReadAllText($dst)) 'one' 'Repair changed shader'
    Assert-Equal ([IO.File]::ReadAllText("$Bin\FSR4Fast\test.dll")) 'new' 'Never cache a DLL by metadata'
    Write-Fixture $src 'two'
    [IO.File]::SetLastWriteTimeUtc($src, [datetime]::UtcNow.AddDays(-2))
    $null = Sync-NeuralFiles $AmdNrDir $Bin
    Assert-Equal ([IO.File]::ReadAllText($dst)) 'two' 'Invalidate on package change'
    [IO.File]::Delete($dst)
    $null = Sync-NeuralFiles $AmdNrDir $Bin
    Assert-Equal ([IO.File]::ReadAllText($dst)) 'two' 'Restore missing shader'
    [IO.File]::WriteAllText("$AmdNrDir\.jaxe-sync-v1", 'unreadable')
    $lock = [IO.File]::Open($dst, 'Open', 'ReadWrite', 'None')
    try { $locked = Sync-NeuralFiles $AmdNrDir $Bin } finally { $lock.Dispose() }
    Assert-Equal $locked.Retry.Count 1 'Preserve the retry path for locked files'
    Assert-Equal $locked.Retry[0].Target $dst 'Retry only the locked file'
    Assert-Equal ([IO.File]::ReadAllText("$Bin\dlssnr-amd\personal.bin")) 'mine' 'Keep unrelated files'

    $XessVer = '3.0.3'
    $XessSha = New-TestArchive xess @('bin\libxess.dll','bin\libxell.dll','bin\libxess_fg.dll','bin\sample.exe','LICENSE.txt')
    $AnrVer = 'V.B21'
    $AnrSha = New-TestArchive anr @('Apex Neural Rendering FG\dlssg\nvngx_dlssg.dll','Apex Neural Rendering FG\dlssg\nr_fg.ini','install.cmd')
    $AmdNrLauncherSha = New-TestArchive launcher @('fixture.txt')
    foreach ($id in 'xess','anr','launcher') {
        $pkg = Get-NeuralPackage $id
        foreach ($file in $pkg.Required) { Write-Fixture "$($pkg.Dir)\$file" 'manual' }
        Assert-Equal (Test-NeuralUpgrade $pkg) $false "Custom $id binary"
        if ($id -eq 'anr') { Write-Fixture "$($pkg.Dir)\dlssg\nr_fg.ini" 'my settings' }
        Assert-Equal (Install-NeuralPackage $pkg "$Root\$id.zip" $Root) $true "Install $id"
        Assert-Equal (Test-NeuralUpgrade $pkg) $false "Current $id"
    }
    Assert-Equal ([IO.File]::Exists("$Bin\xess\sample.exe")) $false 'Exclude SDK samples'
    Assert-Equal ([IO.File]::Exists("$Bin\xess\LICENSE-XeSS.txt")) $true 'Keep Intel licence'
    Assert-Equal ([IO.File]::ReadAllText("$Bin\OptiScaler\custom\Apex Neural Rendering FG\dlssg\nr_fg.ini")) 'my settings' 'Preserve ANR settings'
    Assert-Equal $messages 0 'No automatic notices'
    Assert-Equal ([IO.File]::Exists("$Root\.jaxe-update.lock")) $false 'Release update lock'
    'Neural package updates, offline fallback, rollback and compatibility passed'
} finally {
    if ([IO.Path]::GetDirectoryName($Root) -eq $env:TEMP.TrimEnd('\') -and (Split-Path $Root -Leaf) -like 'jaxe nr update *') {
        Remove-Item -LiteralPath $Root -Recurse -Force -ErrorAction SilentlyContinue
    }
}
