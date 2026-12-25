# Runs the PowerShell launcher's own functions for neural rendering. src-tauri/src/neural/tests/ runs the steps of -Cases
# on small installs with this launcher and compares the files, the plan, and what the player was told and asked.
# tests/neural.test.mjs compares what the pages show for -Picks, and quick.rs what the quick setup makes of them.
param(
    [Parameter(Mandatory)][string]$Release,
    # JSON: a list of { name, root, local, packages, pins, steps }.
    [string]$Cases,
    # JSON: { rows: [{ key, kind, base, page, choices }], picks: [{ settings, generation, amd, installed }] }.
    [string]$Picks
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off
$slash = [IO.Path]::DirectorySeparatorChar
$isWindowsPc = $slash -eq '\'
# Each byte as one character. Only PowerShell 7 has it by name.
$latin1 = [Text.Encoding]::GetEncoding(28591)

if ($Picks) { . (Join-Path $PSScriptRoot 'neural-rows.ps1'); exit }

# The functions write paths with a backslash, which only Windows takes for .NET calls. In this copy of them every text
# has slashes instead; the test makes both sides' results alike again. Patterns have the backslash twice.
function Get-Portable($ast, [int]$from = $ast.Extent.StartOffset, [int]$to = $ast.Extent.EndOffset) {
    if ($isWindowsPc) { return $ast.Extent.Text.Substring($from - $ast.Extent.StartOffset, $to - $from) }
    $kinds = [Management.Automation.Language.StringConstantExpressionAst], [Management.Automation.Language.ExpandableStringExpressionAst]
    $all = $ast.FindAll({ param($n) $n.GetType() -in $kinds -and $n.Extent.Text.Contains('\') }, $true)
    $text = $ast.Extent.Text.Substring($from - $ast.Extent.StartOffset, $to - $from)
    $edits = foreach ($part in $all) {
        $start = $part.Extent.StartOffset
        if ($start -lt $from -or $part.Extent.EndOffset -gt $to) { continue }
        # A text inside of another one changes with it.
        for ($p = $part.Parent; $p -and $p -isnot $kinds[1]; $p = $p.Parent) { }
        if ($p) { continue }
        $isPattern = $part.Value -match '^(\^|\\[|.]$)'
        $new = if (!$isPattern) { $part.Extent.Text.Replace('\', '/') }
            # Full paths have no drive here.
            elseif ($part.Value -eq '^[a-z]:[\\/]') { "'^/'" }
            else { $part.Extent.Text.Replace('\\', '/') }
        @{ At = $start - $from; Length = $part.Extent.Text.Length; New = $new }
    }
    foreach ($edit in $edits | Sort-Object { $_.At } -Descending) {
        $text = $text.Remove($edit.At, $edit.Length).Insert($edit.At, $edit.New)
    }
    $text
}
function Find-Assignment([string]$name) {
    $main.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq $name -and -not (Test-Nested $n $main) }, $true)
}

foreach ($name in 'Get-Sha256', 'Repair-OwnOptiScaler', 'Update-OptiFile', 'Test-OwnOptiFg', 'Test-Xess', 'Test-AmdNr',
    'Test-AmdNrFile', 'Test-AmdNrMochi', 'Test-AmdNrAlternative', 'Get-AmdNrModels', 'Test-AmdNrWeights', 'Copy-AmdNrModels',
    'Import-AmdNrWeights', 'Find-AmdNrInput', 'Test-NativeModel', 'Import-NativeModel', 'Test-NativeRuntime', 'Get-NativeRuntime',
    'New-AmdNrModels', 'Test-AmdNrLauncher', 'Test-OtterRR', 'Get-NeuralPackage', 'Read-NeuralStamp', 'Get-NeuralDigest',
    'Test-NeuralUpgrade', 'Install-NeuralPackage', 'Get-NeuralTransfer', 'Request-NeuralPackage', 'Update-NeuralPackage',
    'Update-PlayPackages', 'Get-AmdNr', 'Get-AmdNrMochi', 'Get-AmdNrLauncher', 'Get-Xess', 'Get-Anr', 'Initialize-AmdNrRuntime',
    'Sync-NeuralFiles', 'Invoke-AmdNrPackageDownload', 'Show-AmdNrSetup') {
    . (New-Piece ((Get-Portable (Find-Function $name)) -replace '\$width = .*', '$width = 610'))
}
foreach ($name in 'Set-OptiScaler', 'Set-AmdNr') {
    # What goes into the ini, before it is put into the lines that are there.
    . (New-Piece (Get-Portable (Find-Function $name)).Replace('$section = ''''', '$script:lastSet = $set; $section = '''''))
}
foreach ($name in 'LargeZipFetch', 'LargeFileFetch') { . (New-Piece (Get-Portable (Find-Assignment $name))) }
# The part of Start-Game from $needXess to the native Mochi.
$start = Find-Function 'Start-Game'
$first = $start.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $n) -eq 'needXess' }, $true)
$last = $first.Parent.Statements | Where-Object { $_ -is [Management.Automation.Language.IfStatementAst] -and $_.Clauses[0].Item1.Extent.Text -eq '$l.Env.JAXE_NATIVE_NR' }
. (New-Piece "function Invoke-Block(`$l) {`n$(Get-Portable $start $first.Extent.StartOffset $last.Extent.EndOffset)`n'ready' }")

# The addresses and hashes as they are in the source, then those of the tests.
$pinNames = @{ Suite = 'AmdNr'; Mochi = 'AmdNrMochi'; Launcher = 'AmdNrLauncher'; Xess = 'Xess'; Anr = 'Anr'; Native = 'NativeNr' }
$pins = [ordered]@{}
foreach ($name in @($pinNames.Values | ForEach-Object { "${_}Ver", "${_}Url", "${_}Sha" }) + 'NativeNrDllSha', 'NativeNrExtractorSha', 'AmdNrExtractorSha', 'AmdNrInputSha') {
    . (New-Piece (Find-Assignment $name).Extent.Text)
    $pins[$name] = (Get-Variable $name).Value
}

# What the functions reach outside themselves. The answers and the network come from the steps.
function Unblock-File { }
function Start-Sleep { }
# On macOS the real ones look up the owner of each file, which takes a tenth of a second.
if (!$isWindowsPc) {
function New-Item($Path, $ItemType, [switch]$Force) { [IO.Directory]::CreateDirectory($Path) }
function Get-ChildItem($LiteralPath, $Filter = '*', [switch]$File, [switch]$Recurse, $Depth = 0, $ErrorAction) {
    if (![IO.Directory]::Exists($LiteralPath)) { return }
    $options = [IO.EnumerationOptions]@{ RecurseSubdirectories = $Depth -gt 0; MaxRecursionDepth = $Depth }
    [IO.DirectoryInfo]::new($LiteralPath).GetFiles($Filter, $options)
}
}
function Get-OptiFileUsers { }
function Update-AmdNrStatusCard { }
function Write-Warning { }
function Get-Process { if ($script:isRunning) { 'jaxe' } }
function Invoke-Background([scriptblock]$work, $workArgs) { try { @(& $work @workArgs) | Select-Object -Last 1 } catch { $null } }
function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing, $Headers, $TimeoutSec) {
    if (!$script:isOnline) { throw 'offline' }
    [IO.File]::Copy("$($case.packages)/$(($Uri -split '/')[-1])", $OutFile, $true)
}
function Start-Process($FilePath, $ArgumentList, $WorkingDirectory, $WindowStyle, [switch]$Wait, [switch]$PassThru) {
    if (!$isWindowsPc) { & chmod +x $FilePath }
    $programArgs = [regex]::Matches("$ArgumentList", '"([^"]*)"') | ForEach-Object { $_.Groups[1].Value }
    & $FilePath @programArgs | Out-Null
    @{ ExitCode = $LASTEXITCODE }
}
function Get-Answer { $script:answers[0]; $script:answers = @($script:answers | Select-Object -Skip 1) }
function Show-Msg($text, $buttons = 'OK', $icon = 'Information') {
    [void]$script:said.Add("$icon|$text|$buttons")
    if ($buttons -eq 'OK') { 'OK' } else { Get-Answer }
}
function Show-Toast($text, $glyph = 'E73E') { if ($text -notlike 'Downloading *') { [void]$script:said.Add("toast $glyph|$text") } }
function New-Object($TypeName, $Property) { [pscustomobject]($Property + @{ FileName = '' }) }
function Show-FileDialog($picker) { $picker.FileName = Get-Answer; [bool]$picker.FileName }
function TL($key, $english) { $english }
function New-Tb($text) { [pscustomobject]@{ Text = $text; Margin = ''; LineHeight = 0 } }
function New-Stack { , [Collections.ArrayList]::new() }
function Add-Kids($to, $kids) { $script:shown = $kids }
function Add-DialogButton($dialog, $label) { $b = [pscustomobject]@{ Label = $label; Tag = '' }; [void]$dialog.Buttons.Add($b); $b }
function New-UiDialog($title) {
    $script:dialog = [pscustomobject]@{ Win = [pscustomobject]@{ Tag = $null }; Title = $title; Buttons = [Collections.ArrayList]::new(); Body = @{ Children = [Collections.ArrayList]::new() } }
    $script:dialog.Win | Add-Member ScriptMethod ShowDialog {
        $text = (@($script:dialog.Title) + $script:shown.Text) -join "`n`n"
        [void]$script:said.Add("Question|$text|$(($script:dialog.Buttons.Label | Sort-Object) -join ', ')")
        $answer = Get-Answer
        $this.Tag = ($script:dialog.Buttons | Where-Object Label -eq $answer).Tag
    }
    $script:dialog
}
# Windows' background transfers.
function Get-BitsTransfer($Name) { $script:jobs | Where-Object DisplayName -eq $Name }
function Remove-BitsTransfer($BitsJob) { [void]$script:jobs.Remove($BitsJob) }
function Complete-BitsTransfer($BitsJob) {
    [IO.File]::Copy("$($case.packages)/$(($BitsJob.FileList[0].RemoteName -split '/')[-1])", $BitsJob.FileList[0].LocalName, $true)
    [void]$script:jobs.Remove($BitsJob)
}
function Start-BitsTransfer($Source, $Destination, $DisplayName, $Description, [switch]$Asynchronous, $Priority, $RetryTimeout) {
    [void]$script:jobs.Add((New-Transfer $DisplayName $Source $Destination $Description 'Transferring'))
}
function New-Transfer($name, $url, $file, $sha, $state) {
    [pscustomobject]@{ DisplayName = $name; Description = $sha; JobState = $state; FileList = @([pscustomobject]@{ RemoteName = $url; LocalName = $file }) }
}

function ConvertTo-Table($object) {
    $table = [ordered]@{}
    if ($object) { foreach ($p in $object.PSObject.Properties) { $table[$p.Name] = $p.Value } }
    $table
}
function Get-Files {
    $files = [ordered]@{}
    foreach ($path in [IO.Directory]::GetFiles($Root, '*', 'AllDirectories')) {
        $files[$path.Substring($Root.Length + 1)] = $latin1.GetString([IO.File]::ReadAllBytes($path))
    }
    $files
}
function Invoke-Prepare($step) {
    $hw = @{ Gen = $step.gen }
    $s = [ordered]@{ FixOwnOpti = 'On' }
    if ($step.run -eq 'bench') { $s._Bench = '1' }
    $TuneInput = $step.run -eq 'tune'
    $NoGui = [bool]$step.no_gui
    $script:answers = @($step.answers)
    $amdnr = ConvertTo-Table $step.plan.amdnr
    if ($amdnr.Contains('Fsr31')) { $amdnr.Fsr31 = $amdnr.Fsr31 -eq 'True' }
    $l = [pscustomobject]@{
        Env = ConvertTo-Table $step.plan.env
        Game = ConvertTo-Table $step.plan.game
        Summary = ''
        Opti = $step.plan.opti
        AmdNr = Get-Given $(if ($step.plan.amdnr) { [pscustomobject]$amdnr })
    }
    $script:lastSet = @{}
    if (@(Invoke-Block $l)[-1] -ne 'ready') { return 'cancelled' }
    @{ plan = $l; set = @(foreach ($section in $script:lastSet.Keys) { foreach ($key in $script:lastSet[$section].Keys) { "$section/$key" } }) }
}
function Invoke-Step($step) {
    $path = "$(if ($step.local) { $env:LOCALAPPDATA } else { $Root })/$($step.path)"
    switch ($step.op) {
        'write' { [void][IO.Directory]::CreateDirectory((Split-Path $path)); [IO.File]::WriteAllText($path, $step.text, $latin1) }
        'remove' { if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path -Recurse -Force } }
        'age' { [IO.File]::SetLastWriteTimeUtc($path, [DateTime]::UtcNow.AddHours(-$step.hours)) }
        'online' { $script:isOnline = $step.on }
        'running' { $script:isRunning = $step.on }
        'transfer' {
            foreach ($job in @($script:jobs | Where-Object DisplayName -eq "Jaxe $($step.id)")) {
                $job.JobState = $step.state
                if ($step.url) { $job.FileList[0].RemoteName = $step.url }
            }
        }
        'newer' { [bool](Test-NeuralUpgrade (Get-NeuralPackage $step.id)) }
        'request' { [bool](Request-NeuralPackage $step.id) }
        'update' { Update-NeuralPackage $step.id }
        'repair' { $s = @{ FixOwnOpti = $step.fix }; [string](Repair-OwnOptiScaler) }
        'frames' { [bool](Test-OwnOptiFg "$Bin/OptiScaler.ini") }
        'sync' { $r = Sync-NeuralFiles $AmdNrDir $Bin; "$($r.Hits) known, $($r.Retry.Count) failed" }
        'prepare' { Invoke-Prepare $step }
    }
}

$env:TEMP = [IO.Path]::GetTempPath().TrimEnd('/', '\')
$results = [ordered]@{}
foreach ($case in ([IO.File]::ReadAllText($Cases) | ConvertFrom-Json)) {
    foreach ($p in $pinNames.GetEnumerator()) {
        foreach ($part in 'Ver', 'Url', 'Sha') { Set-Variable "$($p.Value)$part" $case.pins.($p.Key).$part }
    }
    $NativeNrDllSha = $case.pins.NativeDll; $NativeNrExtractorSha = $case.pins.NativeExtractor
    $AmdNrExtractorSha = $case.pins.Extractor; $AmdNrInputSha = $case.pins.Inputs
    $Root = $case.root; $Bin = "$Root${slash}bin"; $AmdNrDir = "$Root${slash}amdnr"; $OtterDir = "$AmdNrDir${slash}otterrr"; $Exe = "$Bin${slash}jaxe.exe"
    $env:LOCALAPPDATA = $case.local
    $script:isOnline = $true; $script:isRunning = $false; $script:closing = $false; $script:uiReadyForMsg = $true; $script:nrSkippedSetup = $null
    $script:jobs = [Collections.ArrayList]::new()
    $results[$case.name] = @(foreach ($step in $case.steps) {
        $script:said = [Collections.ArrayList]::new()
        $value = Get-Given (Invoke-Step $step)
        $seen = [ordered]@{ value = $value; said = $script:said }
        if ($step.op -in 'request', 'update', 'repair', 'sync', 'prepare') {
            $seen.jobs = @($script:jobs | ForEach-Object { "$($_.DisplayName) $($_.JobState) $($_.Description)" })
            $seen.files = Get-Files
        }
        $seen
    })
}
@{ pins = $pins; cases = $results } | ConvertTo-Json -Depth 9 -Compress
