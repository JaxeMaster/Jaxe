# Exercise model discovery and OptiScaler deployment without starting a game or downloading anything.
$ErrorActionPreference = 'Stop'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot '..\release\jaxe.ps1'), [ref]$null, [ref]$errors)
if ($errors) { throw ($errors -join [Environment]::NewLine) }
foreach ($node in $ast.EndBlock.Statements) {
    if ($node -is [Management.Automation.Language.FunctionDefinitionAst] -and
        $node.Name -in 'Test-AmdNr','Test-AmdNrFile','Test-AmdNrAlternative','Test-AmdNrMochi','Test-AmdNrWeights',
        'Get-AmdNrModels','Copy-AmdNrModels','Import-AmdNrWeights','Find-AmdNrInput','New-AmdNrModels',
        'Initialize-AmdNrRuntime','Set-AmdNr','Sync-NeuralFiles','Resolve-AmdNrQuick','Get-Sha256','Update-OptiFile') {
        . ([scriptblock]::Create($node.Extent.Text))
    }
}
function Assert-Equal($actual, $expected, $case) {
    if ($actual -ne $expected) { throw "$case expected '$expected', got '$actual'" }
}
function Write-Fixture($path, $value = 'data') {
    [void][IO.Directory]::CreateDirectory((Split-Path $path))
    [IO.File]::WriteAllText($path, $value)
}
function Show-AmdNrSetup($runtime, $models, $hasInput, $needPackage) {
    $script:questions++
    $script:prompt = "$runtime/$models/$hasInput/$needPackage"
    $answer
}
function Invoke-AmdNrPackageDownload($pkg, [switch]$Open) {
    $script:download = "$pkg/$Open"
    if ($pkg -eq 'mochi') { Write-Fixture "$AmdNrDir\MochizukiNrRuntime.dll" }
    $true
}
function Invoke-Background($work, $workArgs, $limitS) {
    $script:extractions++
    Write-Fixture "$($workArgs[2])\dlssnr.bin"
    $extractOk
}
function Show-Msg { $script:messages++ }
function Show-Toast { $script:toasts++ }
function Show-FileDialog($dialog) {
    if (-not $selectedFile) { return $false }
    $dialog.FileName = $selectedFile
    $true
}
function Test-OwnOptiFg { $false }

$oldLocal = $env:LOCALAPPDATA
$root = Join-Path $env:TEMP ("jaxe-nr-test-" + [guid]::NewGuid())
$Bin = Join-Path $root 'bin'
$AmdNrDir = Join-Path $root 'amdnr'
$records = Join-Path $root 'AMDNR\records'
$modelsDir = Join-Path $AmdNrDir 'dlssnr-amd'
$env:LOCALAPPDATA = $root
try {
    $questions = $messages = $extractions = $toasts = 0
    $script:uiReadyForMsg = $true
    $answer = 'Skip'
    $quick = @{ AmdNrQuickNr = 'On'; AmdNrRuntime = 'Off' }
    Assert-Equal (Resolve-AmdNrQuick $quick @{}).AmdNrRuntime 'Auto' 'Quick setup'
    Assert-Equal $quick.AmdNrRuntime 'Off' 'Saved setting'
    Assert-Equal (Initialize-AmdNrRuntime $null) 'Ready' 'Frame generation only'
    Assert-Equal (Initialize-AmdNrRuntime 'Off') 'Ready' 'Off'
    Assert-Equal $questions 0 'No model prompts'

    Write-Fixture "$AmdNrDir\OptiScaler.dll"
    Write-Fixture "$AmdNrDir\OptiScaler.ini" (@('[FrameGen]','Enabled = false','[DlssNr]','Enabled = true','NrBackend = auto') -join [Environment]::NewLine)
    Write-Fixture "$Bin\OptiScaler.ini" 'manual'
    $nr = @{ Runtime = 'Auto'; FgMode = 'XeFG 5x'; Fsr4Fast = 'Off (Stock)'; Rtgi = 'Low'; Gi = 'Off'; Look = 'Off'; RayRegen = 'Off' }
    $map = @{}
    Assert-Equal (Set-AmdNr $nr $map) $false 'Manual installation'
    Assert-Equal $questions 0 'Manual OptiScaler owns its runtime'
    Assert-Equal $toasts 1 'Existing OptiScaler uses a nonblocking notice'
    Assert-Equal (Get-Content -LiteralPath "$Bin\OptiScaler.ini") 'manual' 'Manual settings untouched'
    Remove-Item -LiteralPath "$Bin\OptiScaler.ini"
    Write-Fixture "$modelsDir\CC_SMALL_FP8_OPTIMIZED\vit\weights.bin"
    Write-Fixture "$modelsDir\CC_SMALL_FP8_OPTIMIZED\CC_SMALL_FP8_OPTIMIZED.bin.sha256"
    Write-Fixture "$modelsDir\CC_SMALL_FP8.bin" ''
    Assert-Equal (Test-AmdNrWeights) $false 'Empty files, fragments and checksums'
    Assert-Equal (Set-AmdNr $nr $map) $true 'Play without neural rendering'
    Assert-Equal $prompt 'Auto/False/False/True' 'Missing model and package'
    Assert-Equal $map.JAXE_NR_SHOWN 'RTGI' 'Only active effects on F9'
    $ini = Get-Content -LiteralPath "$Bin\OptiScaler.ini" -Raw
    if ($ini -notmatch '\[FrameGen\]\s+Enabled = true' -or $ini -notmatch '\[DlssNr\]\s+Enabled = false') { throw $ini }
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Skip' 'Repeat launch'
    Assert-Equal $questions 1 'One prompt per session'

    Write-Fixture "$records\bad.json" '{'
    Write-Fixture "$records\other.json" (@{ ExeDirectory = "$root\Other Game\" } | ConvertTo-Json)
    Write-Fixture "$root\Other Game\dlssnr-amd\dlssnr-small.bin" 'original'
    Write-Fixture "$root\Other Game\dlssnr-amd\CC_SMALL_FP8.bin" 'recovered'
    Write-Fixture "$root\Other Game\dlssnr-amd\CC_SMALL_FP8_OPTIMIZED\foreign.dll"
    Write-Fixture "$root\Other Game\dlssnr-amd\CC_SMALL_FP8_OPTIMIZED\CC_SMALL_FP8_OPTIMIZED.bin"
    Write-Fixture "$root\Other Game\dlssnr-amd\CC_SMALL_FP8_OPTIMIZED\CC_SMALL_FP8_OPTIMIZED.bin.sha256"
    $answer = 'Install'
    $nr.Runtime = 'Mochi (Direct D3D12 ACO)'
    $nr.Passes = '2'
    Assert-Equal (Set-AmdNr $nr $map) $true 'Import before offering setup'
    Assert-Equal $prompt "$($nr.Runtime)/True/False/True" 'Only need Mochi'
    Assert-Equal $download 'mochi/False' 'Mochi download'
    Assert-Equal $map.JAXE_NR_SHOWN 'MOCHI X2 + RTGI' 'Runtime on F9'
    Assert-Equal (Get-Content -LiteralPath "$Bin\dlssnr-amd\dlssnr-small.bin") 'original' 'Model deployed'
    Assert-Equal (Get-Content -LiteralPath "$Bin\dlssnr-amd\CC_SMALL_FP8.bin") 'recovered' 'Empty model repaired'
    Assert-Equal (Test-Path -LiteralPath "$Bin\dlssnr-amd\CC_SMALL_FP8_OPTIMIZED\CC_SMALL_FP8_OPTIMIZED.bin") $true 'Optimized model deployed'
    Assert-Equal (Test-Path -LiteralPath "$Bin\dlssnr-amd\CC_SMALL_FP8_OPTIMIZED\foreign.dll") $false 'Unrelated files ignored'
    Write-Fixture "$root\Other Game\dlssnr-amd\dlssnr-small.bin" 'changed'
    [void](Import-AmdNrWeights)
    Assert-Equal (Get-Content -LiteralPath "$modelsDir\dlssnr-small.bin") 'original' 'Preserve existing models'
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Ready' 'Setup succeeds after a skip'

    $answer = 'Launcher'
    Write-Fixture "$Bin\AMDNR-NeuralHub-090\neuralhub_host.dll"
    Assert-Equal (Initialize-AmdNrRuntime 'Daniel NeuralHub') 'Cancel' 'A host alone is insufficient'
    Assert-Equal $download 'launcher/True' 'Open installer and pause Play'
    Write-Fixture "$Bin\AMDNR-NeuralHub-090\data\nvngx_dlssnr.dll"
    Assert-Equal (Initialize-AmdNrRuntime 'Daniel NeuralHub') 'Ready' 'Daniel data present'
    Assert-Equal (Initialize-AmdNrRuntime 'lmxxf') 'Cancel' 'Wrong backend'
    Write-Fixture "$Bin\LmxxfNrRuntime.dll"
    Write-Fixture "$Bin\LmxxfNrRuntime.pak"
    Assert-Equal (Initialize-AmdNrRuntime 'lmxxf') 'Ready' 'lmxxf ready'

    # Simulate a clean installation with a cached DLL and the pinned extractor.
    Remove-Item -LiteralPath "$records\other.json"
    $Bin = Join-Path $root 'fresh\bin'
    $AmdNrDir = Join-Path $root 'fresh\amdnr'
    $script:nrSkippedSetup = $null
    $tool = "$AmdNrDir\model-tools\dlssnr_extract_model.exe"
    $dll = "$root\AMDNR\cache\inputs\nvngx_dlssnr.dll"
    Write-Fixture "$AmdNrDir\MochizukiNrRuntime.dll"
    Write-Fixture $tool 'tool'
    Write-Fixture $dll 'input'
    $AmdNrExtractorSha = Get-Sha256 $tool
    $AmdNrInputSha = @(Get-Sha256 $dll)
    Write-Fixture "$Bin\nvngx_dlssnr.dll" 'wrong version'
    Assert-Equal (Find-AmdNrInput) $dll 'Find verified input only'
    Write-Fixture $tool 'modified'
    Assert-Equal (New-AmdNrModels $dll) $false 'Unverified extractor'
    Assert-Equal $extractions 0 'Unverified tool never started'
    Write-Fixture $tool 'tool'
    $extractOk = $false
    Assert-Equal (New-AmdNrModels $dll) $false 'Failed extraction'
    Assert-Equal (Test-AmdNrWeights) $false 'No partial model published'
    $extractOk = $true
    $before = $questions
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Ready' 'Build model on Play'
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Ready' 'Reuse local model'
    Assert-Equal $questions $before 'Automatic setup is silent'
    Assert-Equal $extractions 2 'One failed and one successful extraction'

    Add-Type -AssemblyName PresentationFramework
    Remove-Item -LiteralPath "$AmdNrDir\dlssnr-amd\dlssnr.bin"
    $selectedFile = "$root\local copy\nvngx_dlssnr.dll"
    Write-Fixture $selectedFile 'invalid'
    Remove-Item -LiteralPath $dll
    $answer = 'Choose'
    $before = $messages
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Cancel' 'Reject unsupported DLL'
    Assert-Equal $messages ($before + 1) 'Explain invalid input'
    Assert-Equal $extractions 2 'Invalid input never sent to extractor'
    Write-Fixture $selectedFile 'input'
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Ready' 'Choose local DLL'
    Assert-Equal $extractions 3 'Selection runs extractor once'
    Remove-Item -LiteralPath "$AmdNrDir\dlssnr-amd\dlssnr.bin"
    $selectedFile = $null
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Cancel' 'File picker cancelled'
    $NoGui = $true
    Assert-Equal (Initialize-AmdNrRuntime 'Auto') 'Skip' 'No prompt in headless mode'
    'AMD-NR model setup and launch checks passed'
} finally {
    $env:LOCALAPPDATA = $oldLocal
    if ([IO.Path]::GetDirectoryName($root) -eq $env:TEMP.TrimEnd('\') -and (Split-Path $root -Leaf) -like 'jaxe-nr-test-*') {
        Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
    }
}
