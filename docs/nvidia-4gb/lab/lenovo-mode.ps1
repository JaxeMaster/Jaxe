# Lenovo's own thermal mode, through the library Lenovo Vantage uses (PowerBattery.dll, signed by Lenovo).
# lenovo-mode.ps1            shows the charger and the current mode
# lenovo-mode.ps1 -Set 3     1 Intelligent Cooling, 2 Battery Saving, 3 Extreme Performance (same as Fn+Q)
param([ValidateSet(1,2,3)][int]$Set)
$dll = Get-ChildItem "$env:ProgramData\Lenovo\Vantage\Addins\IdeaNotebookAddin\*\PowerBattery.dll" | Sort-Object LastWriteTime | Select-Object -Last 1
if (!$dll -or (Get-AuthenticodeSignature $dll.FullName).Status -ne 'Valid') { throw 'No Lenovo-signed PowerBattery.dll on this PC.' }
$path = $dll.FullName.Replace('\','\\')
Add-Type -Namespace Lab -Name Its -MemberDefinition @"
[DllImport("$path", EntryPoint="?GetAdapterWattage@CAdapter@PowerBattery@@SAHXZ")] public static extern int Watt();
[DllImport("$path", EntryPoint="?IsLenovoAdapter@CAdapter@PowerBattery@@SAHXZ")] public static extern int IsLenovo();
[DllImport("$path", EntryPoint="?GetACAdapterType@CAdapter@PowerBattery@@SAHXZ")] public static extern int AcType();
[DllImport("$path", EntryPoint="?GetAdapterStatus@CAdapter@PowerBattery@@SAHXZ")] public static extern int Status();
[DllImport("$path", EntryPoint="?GetCertifiedAdapterCapability@CAdapter@PowerBattery@@SAHXZ")] public static extern int Certified();
[DllImport("$path", EntryPoint="??0CIntelligentCooling@PowerBattery@@QEAA@XZ")] static extern IntPtr Ctor(IntPtr self);
[DllImport("$path", EntryPoint="?GetITSVersion@CIntelligentCooling@PowerBattery@@QEAAHXZ")] static extern int GetVersion(IntPtr self);
[DllImport("$path", EntryPoint="?GetITSMode@CIntelligentCooling@PowerBattery@@QEAAHAEAHAEAW4ITSMode@12@@Z")] static extern int GetMode(IntPtr self, ref int version, ref int mode);
[DllImport("$path", EntryPoint="?SetITSMode@CIntelligentCooling@PowerBattery@@QEAAHAEAW4ITSMode@12@@Z")] static extern int SetMode(IntPtr self, ref int mode);
static IntPtr Make() { var p = Marshal.AllocHGlobal(256); for (int i = 0; i < 256; i += 8) Marshal.WriteInt64(p, i, 0); Ctor(p); return p; }
public static string Get() { var p = Make(); int v = 0, m = 0; int r = GetMode(p, ref v, ref m); return "ret " + r + " version " + v + " mode " + m; }
public static int Put(int m) { return SetMode(Make(), ref m); }
"@
$names = @{1='Intelligent Cooling';2='Battery Saving';3='Extreme Performance'}
"charger: $([Lab.Its]::Watt()) W, Lenovo adapter $([Lab.Its]::IsLenovo()), type $([Lab.Its]::AcType()), status $([Lab.Its]::Status()), certified $([Lab.Its]::Certified())"
$now = [Lab.Its]::Get(); $n = [int]($now -split ' ')[-1]; "mode now: $now ($($names[$n]))"
if ($Set) { "set $($names[$Set]): ret $([Lab.Its]::Put($Set))"; Start-Sleep 2; $now = [Lab.Its]::Get(); "mode now: $now ($($names[[int]($now -split ' ')[-1]]))" }
