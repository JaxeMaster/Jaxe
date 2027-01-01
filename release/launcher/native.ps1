Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase, System.Xaml
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace jaxeLauncher {
    public static class Ux {
        [DllImport("uxtheme.dll", EntryPoint="#135")] public static extern int SetPreferredAppMode(int mode);
        [DllImport("uxtheme.dll", EntryPoint="#136")] public static extern void FlushMenuThemes();
    }
}
namespace jaxeUi {
// One background scan indexes names only. No shell extensions, decoders or
// network shortcuts. The UI binds a snapshot and recycles the visible rows.
public sealed class RadioTrack {
    public int Number { get; private set; }
    public string Title { get; private set; }
    public string Folder { get; private set; }
    public string Format { get; private set; }
    public string Relative { get; private set; }
    static readonly string[] formats = { ".mp3", ".flac", ".ogg", ".oga", ".wav", ".m4a", ".aac", ".aiff", ".aif", ".mp2" };

    public static RadioTrack[] Scan(string root, System.Threading.CancellationToken stop) {
        var pending = new System.Collections.Generic.Stack<System.IO.DirectoryInfo>();
        var tracks = new System.Collections.Generic.List<RadioTrack>();
        pending.Push(new System.IO.DirectoryInfo(root));
        while (pending.Count > 0) {
            var dir = pending.Pop();
            try {
                if (!dir.Exists || (dir.Attributes & System.IO.FileAttributes.ReparsePoint) != 0) continue;
                foreach (var item in dir.EnumerateFileSystemInfos()) {
                    stop.ThrowIfCancellationRequested();
                    if ((item.Attributes & System.IO.FileAttributes.ReparsePoint) != 0) continue;
                    var child = item as System.IO.DirectoryInfo;
                    if (child != null) { pending.Push(child); continue; }
                    string ext = item.Extension.ToLowerInvariant();
                    if (Array.IndexOf(formats, ext) < 0) continue;
                    string path = item.FullName.Substring(root.Length + 1);
                    tracks.Add(new RadioTrack {
                        Relative = path, Title = System.IO.Path.GetFileNameWithoutExtension(path),
                        Folder = System.IO.Path.GetDirectoryName(path), Format = ext.Substring(1).ToUpperInvariant()
                    });
                }
            } catch (System.IO.IOException) { continue; }
              catch (UnauthorizedAccessException) { continue; }
        }
        tracks.Sort((a,b) => String.CompareOrdinal(a.Relative, b.Relative));
        for (int i = 0; i < tracks.Count; ++i) tracks[i].Number = i + 1;
        return tracks.ToArray();
    }
    public static RadioTrack[] Find(RadioTrack[] tracks, string query, System.Threading.CancellationToken stop) {
        var words = query.Split((char[])null, StringSplitOptions.RemoveEmptyEntries);
        if (words.Length == 0) return tracks;
        var found = new System.Collections.Generic.List<RadioTrack>();
        foreach (var track in tracks) {
            stop.ThrowIfCancellationRequested();
            bool match = true;
            foreach (string word in words) {
                if (track.Relative.IndexOf(word, StringComparison.OrdinalIgnoreCase) < 0) { match = false; break; }
            }
            if (match) found.Add(track);
        }
        return found.ToArray();
    }
}
public static class Native {
    [DllImport("kernel32.dll")] public static extern bool GetFirmwareType(out uint type);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    [DllImport("dwmapi.dll")] public static extern int DwmSetWindowAttribute(IntPtr h, int a, ref int v, int s);
    static readonly uint me = (uint)System.Diagnostics.Process.GetCurrentProcess().Id;
    public static bool Ours() { uint p; GetWindowThreadProcessId(GetForegroundWindow(), out p); return p == me; }
    public static void Key(byte vk, bool shift) {
        uint ext = (vk >= 0x21 && vk <= 0x28) ? 1u : 0u;
        if (shift) keybd_event(0x10, 0, 0, UIntPtr.Zero);
        keybd_event(vk, 0, ext, UIntPtr.Zero);
        keybd_event(vk, 0, ext | 2u, UIntPtr.Zero);
        if (shift) keybd_event(0x10, 0, 2, UIntPtr.Zero);
    }
}
// XInput: the buttons of the controller in use (the left stick folded into the d-pad bits), or -1 with none.
public static class Pad {
    [StructLayout(LayoutKind.Sequential)] public struct XState { public uint Packet; public ushort Buttons; public byte LT; public byte RT; public short LX; public short LY; public short RX; public short RY; }
    [DllImport("xinput1_4.dll", EntryPoint = "XInputGetState")] static extern uint Get14(uint i, out XState s);
    [DllImport("xinput9_1_0.dll", EntryPoint = "XInputGetState")] static extern uint Get91(uint i, out XState s);
    static int lib = 0, pad = -1, nextScan = 0;
    public static int RY;
    static bool One(int i, out XState s) {
        s = new XState();
        if (lib == 2) return false;
        try { return (lib == 0 ? Get14((uint)i, out s) : Get91((uint)i, out s)) == 0; }
        catch (DllNotFoundException) { lib++; return One(i, out s); }
        catch (EntryPointNotFoundException) { lib++; return One(i, out s); }
    }
    public static int Read() {
        XState s = new XState();
        if (pad < 0 || !One(pad, out s)) {
            pad = -1; RY = 0;
            int now = Environment.TickCount;
            if (now - nextScan < 0) return -1;
            nextScan = now + 1000;
            for (int i = 0; i < 4 && pad < 0; i++) if (One(i, out s)) pad = i;
            if (pad < 0) return -1;
        }
        int b = s.Buttons;
        if (s.LY > 16000) b |= 1;
        if (s.LY < -16000) b |= 2;
        if (s.LX < -16000) b |= 4;
        if (s.LX > 16000) b |= 8;
        RY = s.RY;
        return b;
    }
}
// The Windows folder picker (the Explorer-style one, not the old tree).
[ComImport, Guid("DC1C5A9C-E88A-4dde-A5A1-60F82A20AEF7")] class FileOpenDialogCo { }
[ComImport, Guid("43826D1E-E718-42EE-BC55-A1E261C37BFE"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IShellItem {
    void BindToHandler(IntPtr pbc, ref Guid bhid, ref Guid riid, out IntPtr ppv);
    void GetParent(out IShellItem ppsi);
    void GetDisplayName(uint sigdn, [MarshalAs(UnmanagedType.LPWStr)] out string name);
    void GetAttributes(uint mask, out uint attribs);
    void Compare(IShellItem psi, uint hint, out int order);
}
[ComImport, Guid("d57c7288-d4ad-4768-be02-9d969532d960"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IFileOpenDialog {
    [PreserveSig] int Show(IntPtr parent);
    void SetFileTypes(uint c, IntPtr spec);
    void SetFileTypeIndex(uint i);
    void GetFileTypeIndex(out uint i);
    void Advise(IntPtr sink, out uint cookie);
    void Unadvise(uint cookie);
    void SetOptions(uint fos);
    void GetOptions(out uint fos);
    void SetDefaultFolder(IShellItem psi);
    void SetFolder(IShellItem psi);
    void GetFolder(out IShellItem psi);
    void GetCurrentSelection(out IShellItem psi);
    void SetFileName([MarshalAs(UnmanagedType.LPWStr)] string name);
    void GetFileName([MarshalAs(UnmanagedType.LPWStr)] out string name);
    void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
    void SetOkButtonLabel([MarshalAs(UnmanagedType.LPWStr)] string text);
    void SetFileNameLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
    void GetResult(out IShellItem psi);
}
public static class FolderPicker {
    [DllImport("shell32.dll", CharSet = CharSet.Unicode, PreserveSig = false)]
    static extern void SHCreateItemFromParsingName(string path, IntPtr pbc, [MarshalAs(UnmanagedType.LPStruct)] Guid riid, out IShellItem item);
    public static string Pick(IntPtr owner, string title, string start) {
        IFileOpenDialog dlg = (IFileOpenDialog)new FileOpenDialogCo();
        try {
            uint o; dlg.GetOptions(out o);
            dlg.SetOptions(o | 0x20u | 0x40u | 0x800u);
            if (!string.IsNullOrEmpty(title)) dlg.SetTitle(title);
            if (!string.IsNullOrEmpty(start) && System.IO.Directory.Exists(start)) {
                try { IShellItem si; SHCreateItemFromParsingName(start, IntPtr.Zero, typeof(IShellItem).GUID, out si); dlg.SetFolder(si); } catch { }
            }
            if (dlg.Show(owner) != 0) return null;
            IShellItem res; dlg.GetResult(out res);
            string path; res.GetDisplayName(0x80058000u, out path);
            return path;
        } finally { Marshal.ReleaseComObject(dlg); }
    }
}
}
'@

# Dark process mode (2 = ForceDark) so native scrollbars/menus use dark styling where Windows supports it.
try { [void][jaxeLauncher.Ux]::SetPreferredAppMode(2); [jaxeLauncher.Ux]::FlushMenuThemes() } catch { Write-LauncherDiagnostic 'DarkMode' $_ }
