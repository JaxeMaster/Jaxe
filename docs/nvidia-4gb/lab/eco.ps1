# Windows efficiency mode (EcoQoS) on or off for the running game only. Nothing outlives the process.
param([Parameter(Mandatory)][ValidateSet('on','off')][string]$Mode)
Add-Type -Namespace Lab -Name Eco -MemberDefinition @'
[StructLayout(LayoutKind.Sequential)] public struct S { public uint Version, ControlMask, StateMask; }
[DllImport("kernel32.dll", SetLastError=true)] static extern bool SetProcessInformation(IntPtr h, int cls, ref S s, int size);
public static bool Set(IntPtr h, bool on) { var s = new S { Version = 1, ControlMask = 1, StateMask = on ? 1u : 0u }; return SetProcessInformation(h, 4, ref s, 12); }
'@
$p = Get-Process jaxe -ErrorAction Stop | Where-Object Path -eq "$(Split-Path $PSScriptRoot)\bin\jaxe.exe"
"$(Get-Date -Format HH:mm:ss) eco $Mode -> $([Lab.Eco]::Set($p.Handle, $Mode -eq 'on'))"
