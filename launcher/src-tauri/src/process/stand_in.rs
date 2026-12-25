//! A stand-in for the engine on Windows, where a script cannot take a program's place: a small program, made by the C#
//! compiler that Windows has, which does what the file beside it says.

use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::{env, fs};

/// One step a line. `run:` in front of one: only when the first word of the command line is this.
/// - `out`, `err`: prints the text, with `\t` and `\n` in it.
/// - `sleep`: waits so many milliseconds.
/// - `write`: makes an empty file, by its path from the program's folder.
/// - `pipes`: adds a line to such a file for each standard handle that is a pipe.
/// - `env NAME=value`, `here FILE`: ends with code 98 without this variable, or this file in the folder it was started in.
/// - `record`: writes `env.txt`, `args.txt` and `folder.txt` into `JAXE_GAME_DIR`.
/// - `exit`: ends with this code. Without it the code is 0.
const SOURCE: &str = r#"
using System;
using System.Collections;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

static class StandIn {
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int which);
    [DllImport("kernel32.dll")] static extern int GetFileType(IntPtr handle);

    static int Main(string[] args) {
        string me = System.Reflection.Assembly.GetExecutingAssembly().Location;
        foreach (string line in File.ReadAllLines(Path.ChangeExtension(me, ".steps"))) {
            string step = line.Trim();
            int colon = step.IndexOf(": ");
            if (colon > 0) {
                if (args.Length == 0 || args[0] != step.Substring(0, colon)) continue;
                step = step.Substring(colon + 2);
            }
            string[] parts = step.Split(new[] { ' ' }, 2);
            string text = parts.Length > 1 ? parts[1] : "";
            string plain = text.Replace("\\t", "\t").Replace("\\n", "\n");
            string file = Path.Combine(Path.GetDirectoryName(me), text);
            switch (parts[0]) {
                case "": break;
                case "out": Console.Out.Write(plain); Console.Out.Flush(); break;
                case "err": Console.Error.Write(plain); break;
                case "sleep": Thread.Sleep(int.Parse(text)); break;
                case "write": File.WriteAllText(file, ""); break;
                case "pipes":
                    for (int which = -10; which >= -12; which--)
                        if (GetFileType(GetStdHandle(which)) == 3) File.AppendAllText(file, which + "\n");
                    break;
                case "env":
                    string[] pair = text.Split('=');
                    if (Environment.GetEnvironmentVariable(pair[0]) != pair[1]) return 98;
                    break;
                case "here": if (!File.Exists(text)) return 98; break;
                case "record": Record(args); break;
                case "exit": return int.Parse(text);
                default: Console.Error.WriteLine("unknown step: " + step); return 99;
            }
        }
        return 0;
    }

    static void Record(string[] args) {
        string dir = Environment.GetEnvironmentVariable("JAXE_GAME_DIR");
        var all = new StringWriter();
        foreach (DictionaryEntry one in Environment.GetEnvironmentVariables()) all.Write(one.Key + "=" + one.Value + "\n");
        File.WriteAllText(Path.Combine(dir, "env.txt"), all.ToString());
        File.WriteAllText(Path.Combine(dir, "args.txt"), string.Join("\n", args) + "\n");
        File.WriteAllText(Path.Combine(dir, "folder.txt"), Environment.CurrentDirectory);
    }
}
"#;

/// Puts one at `path`, an `.exe`. `steps`: what it does.
pub fn put(path: &Path, steps: &str) {
    static MADE: OnceLock<Vec<u8>> = OnceLock::new();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, MADE.get_or_init(make)).unwrap();
    fs::write(path.with_extension("steps"), steps).unwrap();
}

fn make() -> Vec<u8> {
    let dir = env::temp_dir().join(format!("jaxe-stand-in-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.cs"), SOURCE).unwrap();
    let windows = env::var_os("SystemRoot").unwrap();
    let compiler = Path::new(&windows).join(r"Microsoft.NET\Framework64\v4.0.30319\csc.exe");
    let output = Command::new(compiler)
        .args(["/nologo", "/platform:x64", "/out:a.exe", "a.cs"])
        .current_dir(&dir)
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{told}");
    let program = fs::read(dir.join("a.exe")).unwrap();
    let _ = fs::remove_dir_all(&dir);
    program
}
