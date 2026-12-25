# jaxe.ps1 opens jaxe-launcher.exe in place of its own window, and its own window when that one does not come up.
# Starts the real script beside a stand-in program. Windows PowerShell 5.1, about half a minute.
param([string]$Launcher = "$PSScriptRoot\..\release\jaxe.ps1")
$ErrorActionPreference = 'Stop'
$fixture = Join-Path $env:TEMP ('jaxe-handover-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($fixture)
$program = "$fixture\jaxe-launcher.exe"
$said = "$fixture\said.txt"
$classicSaid = "$fixture\classic.txt"
$keep = $env:JAXE_LAUNCHER_READY, $env:STANDIN
try {
    $source = & "$PSScriptRoot\Export-Launcher.ps1" -Launcher $Launcher
    # What comes after the handover is not run: it only says that it was reached.
    $at = $source.IndexOf('Add-Type -AssemblyName System.Windows.Forms, System.Drawing')
    if ($at -lt 0 -or !$source.Contains('[int]$Seconds = 25')) { throw 'The start of the launcher has changed' }
    $end = "[IO.File]::WriteAllText(`"`$PSScriptRoot\classic.txt`", `"`$env:JAXE_LAUNCHER_READY`"); [Environment]::Exit(7)`n"
    $text = $source.Substring(0, $at).Replace('[int]$Seconds = 25', '[int]$Seconds = 5') + $end
    [IO.File]::WriteAllText("$fixture\jaxe.ps1", $text, [Text.UTF8Encoding]::new($true))
    Add-Type -OutputType WindowsApplication -OutputAssembly "$fixture\stand-in.exe" -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System; using System.IO; using System.Threading; using System.Windows.Forms;
static class StandIn { [STAThread] static int Main(string[] args) {
    string how = Environment.GetEnvironmentVariable("STANDIN"), ready = Environment.GetEnvironmentVariable("JAXE_LAUNCHER_READY");
    File.WriteAllText(Path.Combine(AppDomain.CurrentDomain.BaseDirectory, "said.txt"),
        System.Diagnostics.Process.GetCurrentProcess().Id + "|" + Environment.CurrentDirectory + "|" + args.Length + "|" + ready);
    if (how == "fails") return 101;
    if (how == "hangs") { Thread.Sleep(60000); return 0; }
    var form = new Form { Text = "stand-in", ShowInTaskbar = false, StartPosition = FormStartPosition.Manual, Left = -30000 };
    form.Shown += delegate { if (how == "opens") using (var e = EventWaitHandle.OpenExisting(ready)) e.Set(); };
    var timer = new System.Windows.Forms.Timer { Interval = how == "opens" ? 4000 : 60000 }; timer.Tick += delegate { form.Close(); }; timer.Start();
    Application.Run(form); return 0;
} }
'@
    $shell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    # Updater: '' for a start by the player, 'waits' for one after an update, 'gone' when that has given up.
    function Test-Start([string]$Name, [string]$How, [bool]$Handed, [string]$Updater = '', [string[]]$More = @(), [bool]$Called = $true) {
        Remove-Item $classicSaid, $said -ErrorAction SilentlyContinue
        $id = if ($Updater) { 'Local\JaxeReady-' + [guid]::NewGuid().ToString('N') } else { '' }
        $event = if ($Updater -eq 'waits') { [Threading.EventWaitHandle]::new($false, 'ManualReset', $id) }
        $env:STANDIN = $How; $env:JAXE_LAUNCHER_READY = $id
        $watch = [Diagnostics.Stopwatch]::StartNew()
        # As jaxe Launcher.cmd does, with -NoExit: the script has to end its console itself.
        $run = Start-Process $shell (@('-NoProfile', '-NoExit', '-ExecutionPolicy', 'Bypass', '-File', "`"$fixture\jaxe.ps1`"") + $More) -WindowStyle Hidden -PassThru
        $null = $run.Handle
        if (!$run.WaitForExit(45000)) { $run.Kill(); throw "${Name}: the script did not end" }
        $took = [int]$watch.Elapsed.TotalSeconds
        $classic = [IO.File]::Exists($classicSaid)
        if ($classic -eq $Handed -or $run.ExitCode -ne $(if ($Handed) { 0 } else { 7 })) { throw "${Name}: exit code $($run.ExitCode), own window $classic" }
        if ([IO.File]::Exists($said) -ne $Called) { throw "${Name}: the program was $(if ($Called) { 'not ' })started" }
        if ($Called) {
            $process, $folder, $count, $ready = [IO.File]::ReadAllText($said) -split '\|'
            if ($folder -ne $fixture -or $count -ne '0' -or $ready -notmatch '^Local\\JaxeReady-[a-f0-9]{32}$' -or $ready -eq $id) { throw "${Name}: started with $folder, $count, $ready" }
            $running = Get-Process -Id $process -ErrorAction SilentlyContinue
            if ($Handed -and !$running) { throw "${Name}: the program is gone" }
            if (!$Handed) {
                if ($running) { throw "${Name}: the program is still running" }
                # As the updater does when it takes an update back.
                [IO.File]::Delete($program); [IO.File]::Copy("$fixture\stand-in.exe", $program)
            }
        }
        if ($event) {
            $told = $event.WaitOne(0); $event.Dispose()
            if ($told -ne $Handed) { throw "${Name}: the updater was $(if (!$told) { 'not ' })told" }
        }
        if ($classic -and [IO.File]::ReadAllText($classicSaid) -ne $id) { throw "${Name}: the updater would not hear of this window" }
        if ($Handed) { Stop-Process -Id $process -Force; Wait-Process -Id $process -Timeout 5 -ErrorAction SilentlyContinue }
        "PASS $Name ($took s)"
    }
    Test-Start 'without the program this window opens' '' $false -Called $false
    [IO.File]::Copy("$fixture\stand-in.exe", $program)
    Test-Start 'the program opens in its place' 'opens' $true
    Test-Start 'it opens after an update, and the updater hears of it' 'opens' $true 'waits'
    Test-Start 'the updater has given up: the program is closed' 'opens' $false 'gone'
    Test-Start 'it ends before its window' 'fails' $false 'waits'
    Test-Start 'it hangs' 'hangs' $false
    Test-Start 'its window stays blank after an update' 'blank' $false 'waits'
    Test-Start '-Classic' 'opens' $false -More '-Classic' -Called $false
    Test-Start 'another switch' 'opens' $false -More '-NoGui' -Called $false
    [IO.File]::WriteAllText($program, 'damaged')
    Test-Start 'a damaged program' 'opens' $false -Called $false
    # The file for the earlier window, which ends at once, so this waits for what the script says.
    [IO.File]::Copy("$fixture\stand-in.exe", $program, $true)
    [IO.File]::Copy("$PSScriptRoot\..\release\Jaxe-Classic-Launcher.cmd", "$fixture\Jaxe-Classic-Launcher.cmd")
    Remove-Item $classicSaid, $said -ErrorAction SilentlyContinue
    $env:STANDIN = 'opens'; $env:JAXE_LAUNCHER_READY = ''
    & "$fixture\Jaxe-Classic-Launcher.cmd"
    $watch = [Diagnostics.Stopwatch]::StartNew()
    while (![IO.File]::Exists($classicSaid) -and $watch.Elapsed.TotalSeconds -lt 20) { Start-Sleep -Milliseconds 100 }
    if (![IO.File]::Exists($classicSaid) -or [IO.File]::Exists($said)) { throw 'Jaxe-Classic-Launcher.cmd: this window did not open' }
    "PASS Jaxe-Classic-Launcher.cmd ($([int]$watch.Elapsed.TotalSeconds) s)"
} finally {
    $env:JAXE_LAUNCHER_READY, $env:STANDIN = $keep
    Get-Process jaxe-launcher -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $program } | Stop-Process -Force
    Start-Sleep -Milliseconds 300
    Remove-Item -LiteralPath $fixture -Recurse -Force -ErrorAction SilentlyContinue
}
