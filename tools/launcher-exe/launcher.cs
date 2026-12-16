// jaxe Launcher.exe: starts jaxe.ps1 from the same folder in Windows PowerShell, with its console hidden.
// The launcher itself stays in jaxe.ps1, so updates that replace jaxe.ps1 need no new exe.
// Build: tools/launcher-exe/build.ps1 (writes release/jaxe Launcher.exe)
using System;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Windows.Forms;

[assembly: AssemblyTitle("jaxe launcher")]
[assembly: AssemblyDescription("Starts the jaxe launcher (jaxe.ps1)")]
[assembly: AssemblyProduct("jaxe")]
[assembly: AssemblyVersion("1.0.0.0")]
[assembly: AssemblyFileVersion("1.0.0.0")]

static class JaxeLauncher
{
    [STAThread]
    static int Main(string[] args)
    {
        string dir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);
        string script = Path.Combine(dir, "jaxe.ps1");
        if (!File.Exists(script))
        {
            MessageBox.Show("jaxe.ps1 is missing from\n" + dir + "\n\nUnpack the whole jaxe release into this folder.", "jaxe", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
        string ps = Path.Combine(Environment.SystemDirectory, @"WindowsPowerShell\v1.0\powershell.exe");
        StringBuilder a = new StringBuilder("-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File " + Quote(script));
        foreach (string x in args) a.Append(' ').Append(Quote(x));   // -NoGui, -Benchmark, -Tune <n> pass through

        // A hidden console (not none): programs the launcher runs share it instead of opening their own windows.
        ProcessStartInfo psi = new ProcessStartInfo(ps, a.ToString());
        psi.UseShellExecute = true;
        psi.WindowStyle = ProcessWindowStyle.Hidden;
        psi.WorkingDirectory = dir;
        Process p;
        try { p = Process.Start(psi); }
        catch (Exception ex)
        {
            MessageBox.Show("Could not start Windows PowerShell:\n" + ex.Message, "jaxe", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return 1;
        }
        // Wait until the launcher shows a window (then this exe is done) or ends without one: then say so, because
        // with a hidden console its error would otherwise not be seen. jaxe Launcher.cmd shows the error text.
        DateTime until = DateTime.Now.AddMinutes(5);
        while (DateTime.Now < until)
        {
            if (p.WaitForExit(250))
            {
                if (p.ExitCode != 0)
                    MessageBox.Show("The jaxe launcher closed before its window opened (exit code " + p.ExitCode + ").\n\nStart \"jaxe Launcher.cmd\" in this folder to see the error.", "jaxe", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return p.ExitCode;
            }
            p.Refresh();
            if (p.MainWindowHandle != IntPtr.Zero) return 0;
        }
        return 0;
    }

    static string Quote(string s)
    {
        if (s.Length > 0 && s.IndexOfAny(new char[] { ' ', '\t', '"' }) < 0) return s;
        return "\"" + s.Replace("\"", "\\\"") + "\"";
    }
}
