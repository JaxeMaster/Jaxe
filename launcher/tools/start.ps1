# Runs the PowerShell launcher's own functions around a start on made-up folders. src-tauri/src/start/parity.rs does the
# same in twins of the folders and compares.
param(
    [Parameter(Mandatory)][string]$Release,
    # JSON: a list of cases. Each has a kind and what the function below for that kind reads.
    [Parameter(Mandatory)][string]$Cases,
    # Gets a list with the answer to each case.
    [Parameter(Mandatory)][string]$Out
)
. (Join-Path $PSScriptRoot 'source.ps1')
Set-StrictMode -Off
$slash = [string][IO.Path]::DirectorySeparatorChar

# .NET takes a backslash for a part of the name where the separator is another one. Patterns keep theirs.
function Get-Portable([string]$text) {
    [regex]::Replace($text, '(?<=\$Root|\$Bin|\$TitleId|logs|launcher|bench|vise-patched)\\(?=[a-z$])', $slash)
}
$functions = @{}
foreach ($ast in @($parts) + $main) {
    foreach ($f in $ast.FindAll({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] }, $false)) { $functions[$f.Name] = $f }
}
foreach ($name in 'Remove-Star', 'Get-Profile', 'Set-ReflectionSettings', 'Set-GameSettings', 'Sync-FromGameNow', 'Set-FrameGenKey',
        'Test-WantOldEngine', 'Test-Rx6000Package', 'Test-OldEngine', 'Select-PlayEngine', 'Test-FlareEngine', 'Set-RadeonLighting',
        'Set-IrradianceLimitProfile', 'Get-PlayRecovery', 'Save-PlayRecovery', 'Complete-PlayRecovery', 'Write-PlayHistory',
        'Get-RecipeId', 'Get-RecipeKeys', 'Save-PlayRecipe', 'Restore-PlayRecipe', 'Write-ProfileRecord', 'Protect-ReportSecrets', 'Start-Game') {
    . (New-Piece (Get-Portable $functions[$name].Extent.Text))
}
$tables = 'LinkedQuality', 'LinkedFsr', 'LinkedFrameGen', 'LinkedRes', 'LinkedUw', 'LinkedDisplay', 'LinkedRate', 'LinkedFov', 'LinkedAntiLag',
    'LinkedSharpening', 'LinkedSharpAliases', 'FlareChoices', 'LowGame', 'ModCatalog', 'Rx6000Ver'
foreach ($statement in @($main) + $parts | ForEach-Object { $_.EndBlock.Statements }) {
    if ($statement -is [Management.Automation.Language.AssignmentStatementAst] -and (Get-Target $statement) -in $tables) { . (New-Piece $statement.Extent.Text) }
}
$rows = @(([IO.File]::ReadAllText((Join-Path $PSScriptRoot '../schema/settings.json')) | ConvertFrom-Json).pages.sections.rows)
$allChoices = @{}
foreach ($row in $rows) { $allChoices[$row.key] = @($row.choices) }

# What they reach outside themselves: the window, the PC and the other areas.
$boxes = @{}
$script:FlareEngines = @{}
function Save-Settings { $script:saved = $true }
function Read-Form { }
# The cmdlet takes a tenth of a second each time outside Windows.
function New-Item {
    param($ItemType, [switch]$Force, [Parameter(ValueFromRemainingArguments)]$Paths)
    foreach ($path in $Paths) { foreach ($one in $path) { [IO.Directory]::CreateDirectory($one) } }
}
function Set-Val { }
function Show-Tier { }
function TL($key, $english) { $english }
function Show-Msg($text) { $script:told += , "$text"; $script:answer }
function Get-SaveAccount { $case.account }
function Set-SaveIdentity { }
function Get-ActiveIdentity { 'default' }
function Get-IdentityList { $case.identities }
function Use-Engine { $script:Exe = $case.engine }
function Test-Ready { $true }
function Remove-OldMods { }
function Set-Vise { $false }
function Set-Sixm { $false }
function Set-Kerosene { $false }
function Set-Addons { }
function Get-Agility { $true }
function Initialize-Cache { }
function Sync-FromGame { }
function Install-BundledSave { }
function Initialize-BenchmarkSave { }
function Set-StoryQuicksave { }
function Test-RadeonLightingFiles { $true }
function Test-DualSense { $false }
function Invoke-Background { $false }
function Repair-OwnOptiScaler { }
function Set-OptiScaler { $true }
function Set-FlickerPlan { }
function Write-LauncherSettings { }
function Backup-LaunchSave { }
# The plan of a start and the game's settings of a preview come with the case.
function Get-Launch {
    $l = @{ Env = (Get-Table $case.env); Cmd = @($case.cmd); Game = (Get-Table $case.game); Summary = $case.summary; Release = $case.release
        CpuPolicy = $case.policy; CaptureOnce = $case.capture; FirstDred = $false; Opti = $null; AmdNr = $null }
    [pscustomobject]$l
}
function Start-Process {
    param($FilePath, $WorkingDirectory, $ArgumentList, $WindowStyle, $RedirectStandardOutput, $RedirectStandardError, [switch]$PassThru, $ErrorAction)
    $switches = Get-ChildItem env: | Where-Object { $_.Name -match '^JAXE_' -or $_.Name -eq 'RUST_LOG' } | Sort-Object Name
    $script:begun = @{ file = $FilePath; folder = $WorkingDirectory; arguments = @($ArgumentList); log = $RedirectStandardError
        env = @($switches | ForEach-Object { , @($_.Name, $_.Value) }) }
    [pscustomobject]@{ Id = 1; Handle = 1 }
}

function Get-Table($pairs) {
    $table = [ordered]@{}
    foreach ($pair in $pairs) { $table[[string]$pair[0]] = [string]$pair[1] }
    , $table
}
function Get-Pairs($table) { , @(foreach ($k in @($table.Keys)) { , @([string]$k, [string]$table[$k]) }) }

function Test-Write {
    $NoGui = !$case.window
    $game = Get-Table $case.game
    if ($case.window) { $choices = $allChoices } else { $choices = $null }
    Set-GameSettings $game -TuneStep:$case.tune -SettingsRoot $DataRoot -Recovery:$case.recovery -PreviewOnly:$case.preview
    @{ game = Get-Pairs $game; settings = Get-Pairs $s; saved = $script:saved }
}
function Test-Sync {
    $taken = Sync-FromGameNow
    @{ taken = [bool]$taken; settings = Get-Pairs $s }
}
function Test-Engine {
    $s = @{ Engine = $case.pick }
    if ($case.bench) { $s['_Bench'] = '1' }
    @{ old = (Select-PlayEngine $hw $s) -eq $ExeRx6000; package = [bool](Test-WantOldEngine $hw $s) }
}
function Test-Recovery {
    $choices = $allChoices
    $plan = Get-PlayRecovery $s $hw $case.hash
    $answer = @{ none = !$plan; retry = Get-Given $(if ($plan.Retry) { Get-Pairs $plan.Retry }) }
    foreach ($run in $case.runs) {
        Complete-PlayRecovery $plan $run.log $run.code
        $plan = Get-PlayRecovery $s $hw $case.hash
    }
    $answer
}
function Test-Recipe {
    $choices = $allChoices
    if ($case.save) { Save-PlayRecipe $s $hw $case.hash; return $null }
    @{ settings = Get-Pairs (Restore-PlayRecipe $s $hw) }
}
function Test-History {
    foreach ($step in $case.steps) {
        if ($step.state -eq 'exited') { Write-PlayHistory $step.log 'exited' $null $step.code }
        else { Write-PlayHistory $step.log $step.state @{ Env = (Get-Table $step.env); Game = (Get-Table $step.game) } }
    }
}
function Test-Irradiance {
    $l = @{ Env = (Get-Table $case.env); Game = (Get-Table $case.game); Summary = $case.summary }
    Set-IrradianceLimitProfile $l -Bundled
    @{ env = Get-Pairs $l.Env; game = Get-Pairs $l.Game; summary = $l.Summary }
}
# The line as it is typed after the script's name.
function Test-Line {
    if (!$script:lines) {
        $names = $main.ParamBlock.Parameters.Name.VariablePath.UserPath
        $script:lines = [scriptblock]::Create($main.ParamBlock.Extent.Text + "; if (`$args.Count) { throw 'unknown' }; @{ " +
            (($names | ForEach-Object { "$_ = `"`$$_`"" }) -join '; ') + ' }')
    }
    $read = $script:lines
    & ([scriptblock]::Create("& `$read $($case.line)"))
}
function Test-Start {
    if ($case.window) { $choices = $allChoices }
    $NoGui = !$case.window
    if ($case.bench) { $s['_Bench'] = '1' }
    foreach ($pair in $case.inherited) { Set-Item "env:$($pair[0])" $pair[1] }
    if ($case.input) { [void](Start-Game $s $hw -TuneInput $case.input) } else { [void](Start-Game $s $hw) }
    Get-ChildItem env: | Where-Object { $_.Name -match '^JAXE_' -or $_.Name -eq 'RUST_LOG' } | ForEach-Object { Remove-Item "env:$($_.Name)" }
    @{ started = $script:begun; settings = Get-Pairs $s; saved = $script:saved }
}

# The parentheses make Windows PowerShell take the list apart, which it otherwise passes on as one.
$answers = foreach ($case in ([IO.File]::ReadAllText($Cases) | ConvertFrom-Json)) {
    $Root = $case.root
    $Bin = Join-Path $Root 'bin'
    $ExeMain = Join-Path $Bin 'jaxe.exe'
    $ExeRx6000 = Join-Path $Bin 'jaxe-rx6000.exe'
    $Rx6000Stamp = Join-Path $Bin 'jaxe-rx6000.ver'
    $Exe = $ExeMain
    $DataRoot = $case.data
    $Cache = $case.cache
    $UwDir = Join-Path $Root 'ultrawide'
    $TitleId = 'AB12'
    $GameExeName = 'Game.exe'
    $hw = $case.hardware
    $s = Get-Table $case.settings
    $script:IdentityHome = $Root
    $script:ActiveIdentity = 'default'
    $script:standaloneLighting = $false
    $script:IrradianceLimit = [bool]$case.irradiance
    $script:saved = $false
    $script:told = @()
    $script:answer = 'Yes'
    $script:begun = $null
    $result = try { @{ answer = (& "Test-$($case.kind)") } } catch { @{ error = $_.Exception.Message } }
    $result.told = @($script:told)
    $result
}
[IO.File]::WriteAllText($Out, (ConvertTo-Json -InputObject @($answers) -Depth 8 -Compress), (New-Object Text.UTF8Encoding $false))
