//! Published shader packs: `Invoke-ShaderUpdate`. The engine installs them: it checks each file, keeps the pack before
//! and switches only when the new one is complete.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;
use zip::ZipArchive;

use crate::ctx::Ctx;
use crate::files::{self, TempDir};
use crate::net;
use crate::process;
use crate::text;
use crate::text::Text;
use crate::transfer::plain;
use crate::ui::{Done, Pick, Picked, Stop, Ui};

const RELEASES: &str = "https://api.github.com/repos/JaxeMaster/Jaxe/releases?per_page=100&page=1";
const LARGEST_DOWNLOAD: u64 = 256 << 20;
const LARGEST_PACK: u64 = 512 << 20;
const LARGEST_SHADER: u64 = 64 << 20;
const MOST_ENTRIES: usize = 4096;

/// `Assert-LauncherIdle`.
fn check_idle(ctx: &Ctx) -> Done {
    if ctx.install.bin().join("jaxe.exe.new").exists() {
        return Err(text!("shaders.pendingEngine").into());
    }
    if !super::idle() {
        return Err(text!("shaders.closeBeforeSwitch").into());
    }
    Ok(())
}

pub(super) fn update(ctx: &Ctx, ui: &dyn Ui) -> Done<Text> {
    check_idle(ctx)?;
    ui.step(text!("tool.Update Shaders"), None);
    let releases = net::get_json(RELEASES, 20).map_err(|_| text!("shaders.noReleases"))?;
    let pack = newest(&releases).ok_or_else(|| text!("shaders.noPack"))?;
    if !ui.confirm(vec![text!("shaders.install", &pack.name)]) {
        return Err(Stop::Cancelled);
    }
    let staging = TempDir::new("shaders")?;
    let zip = staging.path().join("shaders.zip");
    net::download_checked(ui, &pack.name, &[&pack.url], &pack.sha256, &zip, 120)?;
    check(&zip)?;
    let unpacked = staging.path().join("unpacked");
    ui.step(text!("tool.Update Shaders"), None);
    files::unzip(&zip, &unpacked, LARGEST_PACK).map_err(|_| text!("shaders.badPack"))?;
    install(ctx, &unpacked.join("shader-replace"))
}

/// Install Local Shaders.
pub(super) fn install_folder(ctx: &Ctx, ui: &dyn Ui) -> Done<Text> {
    check_idle(ctx)?;
    let folder = ui
        .pick(Pick {
            what: Picked::Folder,
            ..Pick::default()
        })
        .ok_or(Stop::Cancelled)?;
    ui.step(text!("tool.Install Local Shaders"), None);
    install(ctx, &folder)
}

fn install(ctx: &Ctx, folder: &Path) -> Done<Text> {
    check_idle(ctx)?;
    ask_engine(ctx, "install-shaders", Some(folder))
}

pub(super) fn roll_back(ctx: &Ctx, ui: &dyn Ui) -> Done<Text> {
    check_idle(ctx)?;
    ui.step(text!("tool.Roll Back Shaders"), None);
    ask_engine(ctx, "rollback-shaders", None)
}

/// The engine's last line, or all it said when it refused.
fn ask_engine(ctx: &Ctx, command: &str, folder: Option<&Path>) -> Done<Text> {
    let mut engine = process::hidden(&ctx.install.engine());
    let output = engine
        .current_dir(&ctx.install.root)
        .arg(command)
        .args(folder)
        .output()?;
    let said = [output.stdout, output.stderr].concat();
    if !output.status.success() {
        return Err(plain(&said).into());
    }
    let last = said.trim_ascii_end().rsplit(|b| *b == b'\n').next();
    Ok(plain(last.unwrap_or_default()))
}

#[derive(Debug, PartialEq, Eq)]
struct Pack {
    name: String,
    url: String,
    sha256: String,
}

/// The first pack in the newest releases that has a digest, a sensible size and an address of the project's own.
fn newest(releases: &Value) -> Option<Pack> {
    static PATTERNS: OnceLock<[Regex; 3]> = OnceLock::new();
    let [name, url, digest] = PATTERNS.get_or_init(|| {
        let pattern = |text| Regex::new(text).expect("a valid pattern");
        [
            pattern(r"(?i)^jaxe-shaders-v[0-9.]+\.zip$"),
            pattern(
                r"(?i)^https://github\.com/JaxeMaster/Jaxe/releases/download/[a-z0-9._-]+/jaxe-shaders-v[0-9.]+\.zip$",
            ),
            pattern(r"(?i)^sha256:([0-9a-f]{64})$"),
        ]
    });
    let pack = |asset: &Value| {
        let size = asset["size"].as_u64()?;
        let named = asset["name"].as_str().filter(|n| name.is_match(n))?;
        let at = asset["browser_download_url"].as_str()?;
        let sha256 = &digest.captures(asset["digest"].as_str()?)?[1];
        let is_right = url.is_match(at) && size > 0 && size <= LARGEST_DOWNLOAD;
        is_right.then(|| Pack {
            name: named.to_owned(),
            url: at.to_owned(),
            sha256: sha256.to_owned(),
        })
    };
    let is_public = |r: &&Value| r["draft"] != true && r["prerelease"] != true;
    let assets = |release: &'_ Value| release["assets"].as_array().cloned().unwrap_or_default();
    releases
        .as_array()?
        .iter()
        .filter(is_public)
        .flat_map(assets)
        .find_map(|asset| pack(&asset))
}

/// Whether a zip has nothing but shaders in the folder where they belong. Windows PowerShell 5.1 writes names with
/// backslashes, so both writers' names are checked as the same layout.
pub fn check(zip: &Path) -> Done {
    static LAYOUT: OnceLock<Regex> = OnceLock::new();
    let layout = LAYOUT.get_or_init(|| {
        Regex::new(
            r"(?i)^shader-replace/(?:[a-z0-9_-]+/)*(?:[a-z0-9_.-]+\.(?:dxil|views|lit-v1|interface))?$",
        )
        .expect("a valid pattern")
    });
    let mut file = File::open(zip)?;
    let written = entries_written(&mut file)?;
    let mut archive = ZipArchive::new(file).map_err(|_| text!("shaders.badPack"))?;
    let mut entries = vec![];
    for i in 0..archive.len().min(MOST_ENTRIES) {
        let entry = archive.by_index_raw(i).map_err(io::Error::other)?;
        entries.push((entry.name().replace('\\', "/"), entry.size()));
    }
    let total = entries
        .iter()
        .try_fold(0u64, |n, (_, size)| n.checked_add(*size));
    if written > MOST_ENTRIES || total.is_none_or(|n| n > LARGEST_PACK) {
        return Err(text!("shaders.packLimits").into());
    }
    let names: HashSet<_> = entries
        .iter()
        .map(|(name, _)| name.to_lowercase())
        .collect();
    // The reader keeps one entry of several with the same name, so what the file says it has counts.
    if names.len() != written {
        return Err(text!("shaders.packTwice").into());
    }
    let is_right = |(name, size): &(String, u64)| layout.is_match(name) && *size <= LARGEST_SHADER;
    match entries.iter().all(is_right) {
        true => Ok(()),
        false => Err(text!("shaders.badPack").into()),
    }
}

/// The number of entries in the record at a zip's end. More than it can hold is written there as 65,535.
fn entries_written(file: &mut File) -> Done<usize> {
    const RECORD: usize = 22;
    let size = file.seek(SeekFrom::End(0))?;
    file.seek(SeekFrom::Start(
        size.saturating_sub((RECORD + usize::from(u16::MAX)) as u64),
    ))?;
    let mut end = vec![];
    file.read_to_end(&mut end)?;
    file.seek(SeekFrom::Start(0))?;
    let at = end
        .windows(RECORD)
        .rposition(|record| record.starts_with(b"PK\x05\x06"))
        .ok_or_else(|| text!("shaders.badPack"))?;
    Ok(usize::from(u16::from_le_bytes([
        end[at + 10],
        end[at + 11],
    ])))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write;

    use serde_json::json;
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;
    use crate::testing::{self, Test};

    /// A zip with these entries, as other tools may write it: any name, also twice.
    fn zipped(t: &Test, names: &[&str]) -> std::path::PathBuf {
        let mut writer = ZipWriter::new(io::Cursor::new(vec![]));
        for (i, name) in names.iter().enumerate() {
            // The writer refuses a name it has: another one of the same length is put over it below.
            let stand_in = ["A", "B", "C"][i].repeat(name.len());
            let options = SimpleFileOptions::default();
            writer.start_file(&*stand_in, options).unwrap();
            writer.write_all(b"synthetic").unwrap();
        }
        let mut bytes = writer.finish().unwrap().into_inner();
        for (i, name) in names.iter().enumerate() {
            let stand_in = ["A", "B", "C"][i].repeat(name.len()).into_bytes();
            while let Some(at) = bytes.windows(name.len()).position(|w| w == stand_in) {
                bytes[at..at + name.len()].copy_from_slice(name.as_bytes());
            }
        }
        t.file("pack.zip", bytes)
    }

    #[test]
    fn a_pack_of_either_powershell_is_taken() {
        let t = testing::ctx("packs-good");
        let names = [
            "shader-replace/ps/0a1b2c3d.dxil",
            r"shader-replace\cs\0a1b2c3d.lit-v1",
            "shader-replace/manifest-v1.interface",
        ];
        let zip = zipped(&t, &names);
        assert_eq!(check(&zip), Ok(()));
        files::unzip(&zip, &t.dir().join("out"), LARGEST_PACK).unwrap();
        for name in names {
            let path = t.dir().join("out").join(name.replace('\\', "/"));
            assert_eq!(fs::read(path).unwrap(), b"synthetic");
        }
    }

    #[test]
    fn a_pack_with_an_odd_path_is_refused_whole() {
        let t = testing::ctx("packs-odd");
        for name in [
            "../shader-replace/x.dxil",
            "shader-replace/../../x.dxil",
            r"shader-replace\..\..\x.dxil",
            "/shader-replace/x.dxil",
            r"C:\shader-replace\x.dxil",
            "shader-replace/x.dxil/../y.dxil",
            "shader-replace/x.dxil:stream",
            "shader-replace/x.dll",
            "shader-replace/x.dxil\n",
            "other/x.dxil",
            "shader-replace",
        ] {
            let zip = zipped(&t, &["shader-replace/good00.dxil", name]);
            assert_eq!(check(&zip), Err(text!("shaders.badPack").into()), "{name}");
        }
    }

    #[test]
    fn two_entries_for_one_file_are_refused_whatever_their_spelling() {
        let t = testing::ctx("packs-twice");
        for twice in [
            "shader-replace/a.dxil",
            "Shader-Replace/A.DXIL",
            r"shader-replace\a.dxil",
        ] {
            let zip = zipped(&t, &["shader-replace/a.dxil", twice]);
            assert_eq!(
                check(&zip),
                Err(text!("shaders.packTwice").into()),
                "{twice}"
            );
        }
    }

    /// A zip whose entries say that they have these sizes.
    fn sized(t: &Test, sizes: &[u64]) -> std::path::PathBuf {
        let mut writer = ZipWriter::new(io::Cursor::new(vec![]));
        for i in 0..sizes.len() {
            let name = format!("shader-replace/{i:05}.dxil");
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
        }
        let mut bytes = writer.finish().unwrap().into_inner();
        // The list at the end has the size that readers go by 24 bytes into each record.
        let mut at = 0;
        for size in sizes {
            at += bytes[at..]
                .windows(4)
                .position(|w| w == b"PK\x01\x02")
                .unwrap()
                + 24;
            bytes[at..at + 4].copy_from_slice(&(*size as u32).to_le_bytes());
        }
        t.file("sized.zip", bytes)
    }

    #[test]
    fn a_pack_is_taken_up_to_each_limit_and_not_beyond() {
        let t = testing::ctx("packs-limits");
        let full = [64 << 20; 8];
        let with = |sizes: &[u64], one: u64| [sizes, &[one]].concat();
        let limits = || Err(text!("shaders.packLimits").into());
        let bad = || Err(text!("shaders.badPack").into());
        for (sizes, end) in [
            (vec![64 << 20], Ok(())),
            (vec![(64 << 20) + 1], bad()),
            (full.to_vec(), Ok(())),
            (with(&full, 1), limits()),
            (vec![0; 4096], Ok(())),
            (vec![0; 4097], limits()),
        ] {
            let what = format!(
                "{} entries, {} bytes",
                sizes.len(),
                sizes.iter().sum::<u64>()
            );
            assert_eq!(check(&sized(&t, &sizes)), end, "{what}");
        }
    }

    #[test]
    fn a_pack_that_is_no_zip_is_refused() {
        let t = testing::ctx("packs-no-zip");
        let text = t.file("no.zip", "<html>not a zip</html>");
        assert_eq!(check(&text), Err(text!("shaders.badPack").into()));
    }

    #[test]
    fn only_a_public_pack_from_the_projects_own_releases_with_a_digest_is_offered() {
        let digest = format!("sha256:{}", "ab".repeat(32));
        let asset = |tag: &str| {
            json!({
                "name": format!("jaxe-shaders-v{tag}.zip"),
                "browser_download_url": format!(
                    "https://github.com/JaxeMaster/Jaxe/releases/download/v{tag}/jaxe-shaders-v{tag}.zip"
                ),
                "digest": digest,
                "size": 1000,
            })
        };
        let with = |key: &str, value: Value| {
            let mut asset = asset("9.9");
            asset[key] = value;
            json!({"draft": false, "prerelease": false, "assets": [asset]})
        };
        let url = |host: &str| {
            json!(format!(
                "https://{host}/JaxeMaster/Jaxe/releases/download/v9/jaxe-shaders-v9.9.zip"
            ))
        };
        let releases = json!([
            {"draft": true, "assets": [asset("9.1")]},
            {"prerelease": true, "assets": [asset("9.2")]},
            with("digest", json!(null)),
            with("digest", json!("sha256:12")),
            with("size", json!(0)),
            with("size", json!((256 << 20) + 1)),
            with("name", json!("jaxe-v9.9.zip")),
            with("browser_download_url", url("example.com")),
            with("browser_download_url", url("github.com.example.com")),
            with("browser_download_url", json!("https://github.com/Other/Jaxe/releases/download/v9/jaxe-shaders-v9.9.zip")),
            {"assets": []},
            {"assets": [{"name": "jaxe.zip"}, asset("1.2"), asset("1.3")]},
            {"assets": [asset("1.1")]},
        ]);
        let pack = newest(&releases).unwrap();
        assert_eq!(pack.name, "jaxe-shaders-v1.2.zip");
        assert_eq!(pack.sha256, "ab".repeat(32));
        let largest = json!([with("size", json!(256 << 20))]);
        assert_eq!(newest(&largest).unwrap().name, "jaxe-shaders-v9.9.zip");
        for none in [json!([]), json!({"message": "rate limit"}), json!(null)] {
            assert_eq!(newest(&none), None);
        }
    }

    #[test]
    fn nothing_is_switched_before_a_pending_engine_is_in_place() {
        let t = testing::ctx("packs-pending");
        t.file("jaxe/bin/jaxe.exe.new", "");
        let end = roll_back(&t, &crate::ui::Script::default());
        assert_eq!(end, Err(text!("shaders.pendingEngine").into()));
    }

    #[cfg(windows)]
    const SWITCHES: &str = r#"class Program {
        static void Main(string[] a) {
            System.Console.WriteLine("checking");
            System.Console.WriteLine("Active shader pack: " + a[0] + " " + a[1]);
        }
    }"#;
    #[cfg(windows)]
    const REFUSES: &str = r#"class Program {
        static int Main() {
            System.Console.Error.WriteLine("no earlier pack");
            return 1;
        }
    }"#;

    #[test]
    fn the_engine_gets_the_folder_and_has_the_last_word() {
        let t = testing::ctx("packs-engine");
        let engine = t.ctx.install.engine();
        let ui = crate::ui::Script::default();
        ui.files.lock().unwrap().push(t.dir().join("my shaders"));
        #[cfg(unix)]
        testing::program(
            &engine,
            "echo \"checking\"; echo \"Active shader pack: $1 $2\"",
        );
        #[cfg(windows)]
        std::fs::write(&engine, testing::compiled(SWITCHES)).unwrap();
        let said = install_folder(&t, &ui).unwrap().english();
        let folder = t.dir().join("my shaders");
        assert_eq!(
            said,
            format!("Active shader pack: install-shaders {}", folder.display())
        );
        #[cfg(unix)]
        testing::program(&engine, "echo 'no earlier pack' >&2; exit 1");
        // Windows keeps the file of a program for a moment after it ended.
        #[cfg(windows)]
        crate::files::patiently(|| std::fs::write(&engine, testing::compiled(REFUSES))).unwrap();
        assert_eq!(roll_back(&t, &ui), Err(plain(b"no earlier pack").into()));
    }
}
