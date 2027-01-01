Add-Type -AssemblyName PresentationFramework, PresentationCore, WindowsBase, System.Xaml
Add-Type -TypeDefinition @'
using System;
using IO = System.IO;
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
    string tagPath;
    static readonly string[] formats = { ".mp3", ".flac", ".ogg", ".oga", ".wav", ".m4a", ".aac", ".aiff", ".aif", ".mp2" };

    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    class ShellLink { }
    [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellLinkW {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder path, int size, IntPtr data, uint flags);
        // Unused IShellLinkW slots up to SetPath.
        void GetIDList(); void SetIDList(); void GetDescription(); void SetDescription();
        void GetWorkingDirectory(); void SetWorkingDirectory(); void GetArguments(); void SetArguments();
        void GetHotkey(); void SetHotkey(); void GetShowCmd(); void SetShowCmd();
        void GetIconLocation(); void SetIconLocation(); void SetRelativePath(); void Resolve();
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string path);
    }
    static string LinkFolder(string path) {
        var link = new ShellLink();
        try {
            ((System.Runtime.InteropServices.ComTypes.IPersistFile)link).Load(path, 0);
            var buffer = new System.Text.StringBuilder(32768);
            // SLGP_RAWPATH reads the stored path without invoking Resolve.
            ((IShellLinkW)link).GetPath(buffer, buffer.Capacity, IntPtr.Zero, 4);
            string raw = buffer.ToString();
            if (raw.Length < 4 || raw[1] != ':' || raw[2] != '\\' ||
                Array.IndexOf(raw.Split('\\'), "..") >= 0) return null;
            var drive = new IO.DriveInfo(raw.Substring(0, 3));
            if (drive.DriveType != IO.DriveType.Fixed && drive.DriveType != IO.DriveType.Removable) return null;
            var target = new IO.DirectoryInfo(raw);
            if (target.Parent == null) return null;
            for (var dir = target; dir != null; dir = dir.Parent) {
                if (!dir.Exists || (dir.Attributes & IO.FileAttributes.ReparsePoint) != 0) return null;
            }
            return target.FullName.TrimEnd('\\');
        } catch (COMException) { return null; }
          catch (IO.IOException) { return null; }
          catch (UnauthorizedAccessException) { return null; }
          catch (ArgumentException) { return null; }
          catch (NotSupportedException) { return null; }
          finally { Marshal.ReleaseComObject(link); }
    }

    // Recreate only the plain local folder reference, without retaining any
    // arguments, custom icons or other metadata supplied with a dropped link.
    static void SaveFolderLink(string path, string target) {
        var link = new ShellLink();
        try {
            ((IShellLinkW)link).SetPath(target);
            ((System.Runtime.InteropServices.ComTypes.IPersistFile)link).Save(path, false);
        } finally { Marshal.ReleaseComObject(link); }
    }

    static bool IsAudio(IO.FileSystemInfo item) {
        return Array.IndexOf(formats, item.Extension.ToLowerInvariant()) >= 0;
    }

    // One sequential copy at a time. Never expose an unfinished track or
    // replace an existing file, even if the destination changes mid-copy.
    public static int[] Import(string root, string[] paths, System.Threading.CancellationToken stop) {
        int added = 0, skipped = 0;
        var pending = new System.Collections.Generic.Stack<string>();
        var buffer = new byte[128 * 1024];
        root = IO.Path.GetFullPath(root);
        foreach (string input in paths) {
            stop.ThrowIfCancellationRequested();
            string parent;
            try {
                if (String.IsNullOrEmpty(input) || input.Length < 4 || input[1] != ':' ||
                    input[2] != '\\' || input.IndexOf(':', 2) >= 0) { skipped++; continue; }
                string path = IO.Path.GetFullPath(input).TrimEnd('\\');
                parent = IO.Path.GetDirectoryName(path);
                if (String.IsNullOrEmpty(parent) ||
                    new IO.DriveInfo(path.Substring(0, 3)).DriveType == IO.DriveType.Network ||
                    (root + "\\").StartsWith(path + "\\", StringComparison.OrdinalIgnoreCase) ||
                    path.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase)) { skipped++; continue; }
                pending.Push(path);
            } catch (IO.IOException) { skipped++; continue; }
              catch (ArgumentException) { skipped++; continue; }
              catch (UnauthorizedAccessException) { skipped++; continue; }
            while (pending.Count != 0) {
                stop.ThrowIfCancellationRequested();
                string path = pending.Pop();
                try {
                    var attrs = IO.File.GetAttributes(path);
                    if ((attrs & (IO.FileAttributes.ReparsePoint | IO.FileAttributes.Offline)) != 0 ||
                        String.Equals(path, root, StringComparison.OrdinalIgnoreCase)) { skipped++; continue; }
                    if ((attrs & IO.FileAttributes.Directory) != 0) {
                        foreach (var child in new IO.DirectoryInfo(path).EnumerateFileSystemInfos()) {
                            stop.ThrowIfCancellationRequested();
                            if (child is IO.DirectoryInfo || IsAudio(child)) pending.Push(child.FullName);
                        }
                        continue;
                    }
                    var file = new IO.FileInfo(path);
                    string shortcut = null;
                    if (file.Extension.Equals(".lnk", StringComparison.OrdinalIgnoreCase)) {
                        shortcut = LinkFolder(path);
                        if (shortcut == null) { skipped++; continue; }
                    } else if (!IsAudio(file)) { skipped++; continue; }
                    string relative = file.FullName.Substring(parent.TrimEnd('\\').Length + 1);
                    string target = IO.Path.GetFullPath(IO.Path.Combine(root, relative));
                    if (!target.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase)) { skipped++; continue; }
                    var folder = IO.Directory.CreateDirectory(root);
                    string[] parts = relative.Split('\\');
                    for (int i = 0; i < parts.Length; ++i) {
                        if ((folder.Attributes & IO.FileAttributes.ReparsePoint) != 0)
                            throw new IO.IOException();
                        if (i == parts.Length - 1) break;
                        folder = folder.CreateSubdirectory(parts[i]);
                    }
                    if (IO.File.Exists(target)) { skipped++; continue; }
                    if (shortcut != null) {
                        string tempLink = IO.Path.Combine(folder.FullName, Guid.NewGuid().ToString("N") + ".lnk");
                        SaveFolderLink(tempLink, shortcut);
                        try { IO.File.Move(tempLink, target); }
                        catch { IO.File.Delete(tempLink); throw; }
                        added++;
                        continue;
                    }
                    string temp = IO.Path.Combine(folder.FullName, Guid.NewGuid().ToString("N") + ".part");
                    bool created = false;
                    try {
                        using (var src = file.OpenRead())
                        using (var dst = new IO.FileStream(temp, IO.FileMode.CreateNew, IO.FileAccess.Write, IO.FileShare.None)) {
                            created = true;
                            int n;
                            while ((n = src.Read(buffer, 0, buffer.Length)) > 0) {
                                stop.ThrowIfCancellationRequested();
                                dst.Write(buffer, 0, n);
                            }
                        }
                        stop.ThrowIfCancellationRequested();
                        IO.File.Move(temp, target);
                        created = false;
                        added++;
                    } finally { if (created) IO.File.Delete(temp); }
                } catch (COMException) { skipped++; }
                  catch (IO.IOException) { skipped++; }
                  catch (UnauthorizedAccessException) { skipped++; }
                  catch (ArgumentException) { skipped++; }
            }
        }
        return new int[] { added, skipped };
    }

    public static RadioTrack[] Scan(string root, System.Threading.CancellationToken stop) {
        var visited = new System.Collections.Generic.HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var links = new System.Collections.Generic.List<string>();
        var tracks = new System.Collections.Generic.List<RadioTrack>();
        var pending = new System.Collections.Generic.Stack<IO.DirectoryInfo>();
        // Direct files first, followed by top-level links in ordinal order.
        // Match the player's source and relative path ordering.
        for (int i = -1; i < links.Count; ++i) {
            stop.ThrowIfCancellationRequested();
            string source = i < 0 ? root : LinkFolder(links[i]);
            if (source == null) continue;
            string label = i < 0 ? "" : IO.Path.GetFileNameWithoutExtension(links[i]) + "\\";
            int start = tracks.Count;
            pending.Push(new IO.DirectoryInfo(source));
            while (pending.Count > 0) {
                var dir = pending.Pop();
                try {
                    if (!dir.Exists || (dir.Attributes & IO.FileAttributes.ReparsePoint) != 0 ||
                        !visited.Add(dir.FullName)) continue;
                    foreach (var item in dir.EnumerateFileSystemInfos()) {
                        stop.ThrowIfCancellationRequested();
                        if ((item.Attributes & IO.FileAttributes.ReparsePoint) != 0) continue;
                        var child = item as IO.DirectoryInfo;
                        if (child != null) { pending.Push(child); continue; }
                        if (i < 0 && dir.FullName == root && item.Extension.Equals(".lnk", StringComparison.OrdinalIgnoreCase)) {
                            links.Add(item.FullName);
                            continue;
                        }
                        if (!IsAudio(item)) continue;
                        string path = label + item.FullName.Substring(source.Length + 1);
                        tracks.Add(new RadioTrack {
                            Relative = path, Title = IO.Path.GetFileNameWithoutExtension(path),
                            tagPath = (item.Extension.Equals(".mp3", StringComparison.OrdinalIgnoreCase) ||
                                       item.Extension.Equals(".mp2", StringComparison.OrdinalIgnoreCase)) &&
                                      (item.Attributes & IO.FileAttributes.Offline) == 0 && ((IO.FileInfo)item).Length >= 10
                                      ? item.FullName : null,
                            Folder = IO.Path.GetDirectoryName(path), Format = item.Extension.Substring(1).ToUpperInvariant()
                        });
                    }
                } catch (IO.IOException) { continue; }
                  catch (UnauthorizedAccessException) { continue; }
            }
            tracks.Sort(start, tracks.Count - start, System.Collections.Generic.Comparer<RadioTrack>.Create(
                (a,b) => String.CompareOrdinal(a.Relative, b.Relative)));
            if (i < 0) links.Sort(StringComparer.Ordinal);
        }
        for (int i = 0; i < tracks.Count; ++i) tracks[i].Number = i + 1;
        return tracks.ToArray();
    }
    static int Size(byte[] bytes, int start, int count, bool syncSafe) {
        long value = 0;
        for (int i = start; i < start + count; ++i) {
            if (syncSafe && bytes[i] > 127) return -1;
            value = (value << (syncSafe ? 7 : 8)) | bytes[i];
        }
        return value <= Int32.MaxValue ? (int)value : -1;
    }

    static string TagText(byte[] data) {
        if (data.Length < 2) return "";
        int start = 1;
        System.Text.Encoding encoding;
        switch (data[0]) {
            case 0: encoding = System.Text.Encoding.GetEncoding(28591); break;
            case 1:
                if (data.Length < 3) return "";
                if (data[1] == 255 && data[2] == 254) encoding = System.Text.Encoding.Unicode;
                else if (data[1] == 254 && data[2] == 255) encoding = System.Text.Encoding.BigEndianUnicode;
                else return "";
                start = 3;
                break;
            case 2: encoding = System.Text.Encoding.BigEndianUnicode; break;
            case 3: encoding = System.Text.Encoding.UTF8; break;
            default: return "";
        }
        string text = encoding.GetString(data, start, data.Length - start);
        var clean = new System.Text.StringBuilder();
        foreach (char c in text) {
            if (c == '\0') break;
            if (c == '\ufffd') return "";
            if (!Char.IsControl(c) && c != '\ufeff') clean.Append(c);
        }
        return clean.ToString().Trim();
    }

    // Only read artist and title. Bound frame count and text sizes, and
    // seek over artwork without decoding it or touching an audio device.
    RadioTrack ReadTags() {
        var attrs = IO.File.GetAttributes(tagPath);
        if ((attrs & (IO.FileAttributes.ReparsePoint | IO.FileAttributes.Offline | IO.FileAttributes.Directory)) != 0) return this;
        using (var stream = new IO.FileStream(tagPath, IO.FileMode.Open, IO.FileAccess.Read, IO.FileShare.ReadWrite | IO.FileShare.Delete))
        using (var reader = new IO.BinaryReader(stream)) {
            var header = reader.ReadBytes(10);
            if (header.Length != 10 || header[0] != 'I' || header[1] != 'D' || header[2] != '3') return this;
            int version = header[3];
            if (version < 2 || version > 4 || (header[5] & 128) != 0) return this;
            long end = 10L + Size(header, 6, 4, true);
            if (end <= 10 || end > stream.Length) return this;
            if ((header[5] & 64) != 0) {
                if (version == 2 || end < 14) return this;
                var ext = reader.ReadBytes(4);
                if (ext.Length != 4) return this;
                int size = Size(ext, 0, 4, version == 4);
                if (size < 4) return this;
                stream.Position = (version == 4 ? 10L : 14L) + size;
            }
            string artist = "", title = "";
            int length = version == 2 ? 6 : 10;
            for (int i = 0; i < 64 && stream.Position + length <= end; ++i) {
                var frame = reader.ReadBytes(length);
                if (frame.Length != length || frame[0] == 0) break;
                string id = System.Text.Encoding.ASCII.GetString(frame, 0, version == 2 ? 3 : 4);
                int size = version == 2 ? Size(frame, 3, 3, false) : Size(frame, 4, 4, version == 4);
                if (size < 1 || stream.Position + size > end) break;
                bool isTitle = id == "TIT2" || id == "TT2";
                bool isArtist = id == "TPE1" || id == "TP1";
                if ((!isTitle && !isArtist) || size > 4096 || (version != 2 && frame[9] != 0)) {
                    stream.Position += size;
                    continue;
                }
                var bytes = reader.ReadBytes(size);
                if (bytes.Length != size) break;
                if (isTitle) title = TagText(bytes);
                else artist = TagText(bytes);
                if (title.Length != 0 && artist.Length != 0) break;
            }
            if (title.Length == 0 && artist.Length == 0) return this;
            var tagged = (RadioTrack)MemberwiseClone();
            tagged.Title = (artist.Length == 0 ? "" : artist + " - ") + (title.Length == 0 ? Title : title);
            return tagged;
        }
    }

    public static RadioTrack[] WithTags(RadioTrack[] tracks, System.Threading.CancellationToken stop) {
        RadioTrack[] result = null;
        int reads = 0;
        for (int i = 0; i < tracks.Length; ++i) {
            stop.ThrowIfCancellationRequested();
            if (tracks[i].tagPath == null) continue;
            if (++reads % 32 == 0) System.Threading.Thread.Sleep(12);
            try {
                var tagged = tracks[i].ReadTags();
                if (tagged == tracks[i]) continue;
                if (result == null) result = (RadioTrack[])tracks.Clone();
                result[i] = tagged;
            } catch (IO.IOException) { }
              catch (UnauthorizedAccessException) { }
        }
        return result;
    }
    public static RadioTrack[] Find(RadioTrack[] tracks, string query, System.Threading.CancellationToken stop) {
        var words = query.Split((char[])null, StringSplitOptions.RemoveEmptyEntries);
        if (words.Length == 0) return tracks;
        var found = new System.Collections.Generic.List<RadioTrack>();
        foreach (var track in tracks) {
            stop.ThrowIfCancellationRequested();
            bool match = true;
            foreach (string word in words) {
                if (track.Relative.IndexOf(word, StringComparison.OrdinalIgnoreCase) < 0 &&
                    track.Title.IndexOf(word, StringComparison.OrdinalIgnoreCase) < 0) { match = false; break; }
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
