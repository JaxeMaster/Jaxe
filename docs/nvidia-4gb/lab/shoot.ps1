# A burst of pictures of the game's window only (PrintWindow, so nothing else on the screen is captured).
param([string]$Name = 'shot', [int]$Count = 8, [int]$GapMs = 0)
Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Lab -Name Win -MemberDefinition @"
[StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
[DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint flags);
[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
"@
[void][Lab.Win]::SetProcessDPIAware()
$p = Get-Process jaxe -ErrorAction Stop | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
$r = New-Object Lab.Win+R; [void][Lab.Win]::GetClientRect($p.MainWindowHandle, [ref]$r)
$dir = "$PSScriptRoot\shots"; [void](New-Item -ItemType Directory -Force $dir)
$pics = foreach ($i in 1..$Count) { $b = New-Object Drawing.Bitmap ($r.Rt), ($r.B); $g = [Drawing.Graphics]::FromImage($b); $dc = $g.GetHdc(); [void][Lab.Win]::PrintWindow($p.MainWindowHandle, $dc, 3); $g.ReleaseHdc($dc); $g.Dispose(); [pscustomobject]@{ At = Get-Date; B = $b }; if ($GapMs) { Start-Sleep -Milliseconds $GapMs } }
$n = 0; foreach ($x in $pics) { $n++; $x.B.Save("$dir\$Name-$n.png"); $x.B.Dispose() }
"$($r.Rt)x$($r.B), $Count pictures over $([int](($pics[-1].At - $pics[0].At).TotalMilliseconds)) ms -> $dir\$Name-*.png"
