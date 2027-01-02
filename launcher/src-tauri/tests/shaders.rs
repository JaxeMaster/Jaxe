//! The shader archive, the cache and shader packs as the PowerShell launcher handles them: `tools/shaders.ps1` runs the
//! real functions of `release/jaxe.ps1` on the same files. Needs PowerShell, as tests/parity.rs does.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use jaxe_launcher::files::copy_tree;
use jaxe_launcher::hardware::Hardware;
use jaxe_launcher::shaders::{
    archive_tag, check_pack, groups, initialize_cache, read_archive, write_archive,
};
use jaxe_launcher::testing::{self, Test};
use jaxe_launcher::ui::{Script, Stop};

const TAG: &str = "1A2B3C4D|Sample GPU ®|32.0.1|ABC";

fn shader(fill: u8, size: usize) -> Vec<u8> {
    let mut bytes = vec![fill; size];
    bytes[..4].copy_from_slice(b"VSH1");
    bytes[8..12].copy_from_slice(&(size as u32 - 12).to_le_bytes());
    bytes[12..16].copy_from_slice(b"DXBC");
    bytes
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

/// Every file below a folder by its path in it. Links are listed, not followed.
fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, found: &mut BTreeMap<String, Vec<u8>>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(root, &path, found);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                found.insert(name.to_owned(), fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(folder, folder, &mut found);
    found
}

fn prepare_archive(t: &Test) {
    let name = |c: &str| c.repeat(62);
    t.file(
        &format!("cases/archive/cache/00/{}", name("a")),
        shader(1, 44),
    );
    t.file(
        &format!("cases/archive/cache/7f/{}", name("0")),
        shader(2, 70_000),
    );
    t.file(
        &format!("cases/archive/cache/ff/{}", name("9")),
        shader(3, 45),
    );
    t.file(
        &format!("cases/archive/cache/fe/{}", name("1")),
        vec![0; 100],
    );
    t.file(
        &format!("cases/archive/cache/fd/{}", name("B")),
        shader(4, 44),
    );
    let mut short = shader(5, 60);
    short[8] = 49;
    t.file(&format!("cases/archive/cache/fc/{}", name("2")), short);
    // One is there already, in both targets, and stays.
    for target in ["launcher", "powershell"] {
        t.file(&format!("cases/archive/{target}/00/{}", name("a")), "own");
    }
}

fn prepare_inventory(t: &Test) {
    let hex = |c: &str, length: usize| c.repeat(length);
    let full = |case: &str| {
        let put = |path: String, size: usize| {
            t.file(&format!("cases/inventory/{case}/{path}"), vec![0; size]);
        };
        put(format!("pipelines/blobs/0a/{}", hex("b", 30)), 1000);
        put(format!("shaders/00/{}", hex("1", 62)), 7);
        put(format!("shaders/FF/{}", hex("A", 62)), 9);
        put("dstorage/data.bin".into(), 5);
        put("dstorage/index.bin".into(), 6);
        put(format!("images/jaxe-image-{}.dll", hex("0", 16)), 3);
    };
    full("good");
    full("odd");
    t.file("cases/inventory/odd/shaders/00/notes.txt", "mine");
    t.file("cases/inventory/odd/pipelines/blobs/created.bin", "x");
    t.file("cases/inventory/odd/dstorage/other.bin", "x");
    t.file("cases/inventory/odd/images/00/x", "x");
    full("half");
    fs::remove_file(t.dir().join("cases/inventory/half/dstorage/index.bin")).unwrap();
    fs::remove_dir_all(t.dir().join("cases/inventory/half/images")).unwrap();
    fs::create_dir_all(t.dir().join("cases/inventory/half/images")).unwrap();
    fs::remove_dir_all(t.dir().join("cases/inventory/half/pipelines")).unwrap();
    full("links");
    let links = t.dir().join("cases/inventory/links");
    let other = t.file("elsewhere/x", "mine");
    testing::link(&other, &links.join(format!("shaders/00/{}", hex("2", 62))));
    fs::remove_dir_all(links.join("images")).unwrap();
    testing::link(&t.dir().join("elsewhere"), &links.join("images"));
    fs::create_dir_all(t.dir().join("cases/inventory/empty")).unwrap();
}

/// An install that knows its game, card and driver, and the same for the PowerShell launcher.
fn prepare_tag(t: &Test) {
    let (title, gpu, driver) = ("1A2B3C4D", "Sample GPU ®", "32.0.1");
    let engine = "synthetic engine";
    t.file("jaxe/bin/jaxe.exe", engine);
    t.file("cases/archive/engine.exe", engine);
    let hardware = json!({"TitleId": title, "Gpu": gpu, "DriverVersion": driver});
    t.file("cases/archive/hardware.json", hardware.to_string());
    let config = format!("<Executable Name=\"Game.exe\"/><TitleId>{title}</TitleId>");
    t.file("game/MicrosoftGame.Config", config);
    let game = t.dir().join("game");
    t.ctx
        .change(&[("GameDir", game.to_str().unwrap())])
        .unwrap();
    t.machine.set(Hardware {
        gpu: gpu.to_owned(),
        driver: driver.to_owned(),
        ..Hardware::default()
    });
}

/// An install before its first start with the shared cache, by what the shared one has.
fn prepare_moves(t: &Test) {
    let old = |case: &str| {
        t.file(
            &format!("cases/move/{case}/jaxe/cache/pipelines/created-pipelines.bin"),
            "old",
        );
        t.file(
            &format!("cases/move/{case}/jaxe/cache/shaders/0a/one"),
            "old",
        );
        t.file(
            &format!("cases/move/{case}/jaxe/cache/shaders/0b/two"),
            "old",
        );
    };
    old("new");
    old("both");
    let shared = "cases/move/both/local/jaxe/cache";
    t.file(
        &format!("{shared}/pipelines/created-pipelines.bin"),
        "shared",
    );
    t.file(&format!("{shared}/shaders/0a/one"), "shared");
    t.file(&format!("{shared}/shaders/0c/three"), "shared");
    t.file("cases/move/none/jaxe/jaxe.ini", "");
    fs::create_dir_all(t.dir().join("cases/move/empty/jaxe/cache")).unwrap();
}

/// A zip with these entries, as any tool may write it: also with odd names, and with one twice. The writer refuses a name
/// it has, so another one of the same length is put over it.
fn zip(names: &[&str]) -> Vec<u8> {
    let stand_ins: Vec<String> = names
        .iter()
        .zip('A'..)
        .map(|(name, letter)| letter.to_string().repeat(name.len()))
        .collect();
    let mut writer = ZipWriter::new(Cursor::new(vec![]));
    for (name, stand_in) in names.iter().zip(&stand_ins) {
        writer
            .start_file(stand_in, SimpleFileOptions::default())
            .unwrap();
        if !name.ends_with('/') {
            writer.write_all(b"synthetic").unwrap();
        }
    }
    let mut bytes = writer.finish().unwrap().into_inner();
    for (name, stand_in) in names.iter().zip(&stand_ins) {
        let is_here = |part: &[u8]| part == stand_in.as_bytes();
        while let Some(at) = bytes.windows(name.len()).position(is_here) {
            bytes[at..at + name.len()].copy_from_slice(name.as_bytes());
        }
    }
    bytes
}

const PACKS: [&[&str]; 18] = [
    &[
        "shader-replace/ps/0a1b2c3d.dxil",
        "shader-replace/manifest-v1.interface",
    ],
    &[
        r"shader-replace\cs\0a1b2c3d.lit-v1",
        "shader-replace/ps/x.views",
    ],
    &["shader-replace/ps/", "shader-replace/ps/x.dxil"],
    &["Shader-Replace/PS/X.DXIL"],
    &["shader-replace/a.dxil", "shader-replace/A.dxil"],
    &["shader-replace/a.dxil", r"shader-replace\a.dxil"],
    &["shader-replace/a.dxil", "shader-replace/a.dxil"],
    &["../shader-replace/x.dxil"],
    &["shader-replace/../../x.dxil"],
    &[r"shader-replace\..\..\x.dxil"],
    &["/shader-replace/x.dxil"],
    &[r"C:\shader-replace\x.dxil"],
    &["shader-replace/x.dxil/../y.dxil"],
    &["shader-replace/x.dxil:stream"],
    &["shader-replace/x.dll", "shader-replace/x.dxil"],
    &["other/x.dxil"],
    &["shader-replace"],
    &["shader-replace//x.dxil"],
];

#[cfg(windows)]
const ENGINE: &str = r#"using System;
class Program {
    static int Main(string[] a) {
        if (System.IO.Directory.Exists(a[1])) { Console.WriteLine("installed"); return 0; }
        Console.Error.WriteLine("no folder");
        return 1;
    }
}"#;

fn prepare_packs(t: &Test) {
    for (i, names) in PACKS.iter().enumerate() {
        t.file(&format!("cases/packs/{i:02}.zip"), zip(names));
    }
    #[cfg(unix)]
    testing::program(
        &t.dir().join("cases/packs/jaxe/bin/jaxe.exe"),
        "test -d \"$2\" && echo installed || { echo 'no folder' >&2; exit 1; }",
    );
    #[cfg(windows)]
    t.file("cases/packs/jaxe/bin/jaxe.exe", testing::compiled(ENGINE));
}

#[test]
fn both_launchers_treat_the_cache_archives_and_packs_the_same() {
    let t = testing::ctx("shaders-parity");
    let cases: PathBuf = t.dir().join("cases");
    prepare_archive(&t);
    prepare_tag(&t);
    prepare_inventory(&t);
    prepare_moves(&t);
    prepare_packs(&t);
    let own = t.dir().join("own");
    copy_tree(&cases.join("move"), &own).unwrap();
    let archive = cases.join("archive");
    let ui = Script::default();
    let launcher = archive.join("launcher.jaxeshaders");
    assert_eq!(
        write_archive(&archive.join("cache"), &launcher, TAG, &ui),
        Ok(3)
    );

    // The temporary folder of macOS is behind a link, and both launchers leave out a cache behind one.
    let cases = testing::real(&cases);
    let archive = cases.join("archive");
    let dir = cases.to_str().unwrap();
    testing::script("shaders.ps1", &["-Cases", dir, "-Tag", TAG]);

    assert_eq!(
        archive_tag(&t).unwrap(),
        fs::read_to_string(archive.join("tag.txt")).unwrap()
    );

    let powershell = archive.join("powershell.jaxeshaders");
    assert!(
        fs::read(&launcher).unwrap() == fs::read(&powershell).unwrap(),
        "the archives have the same bytes"
    );
    assert_eq!(json(&archive.join("counts.json")), json!([3, 2]));
    assert_eq!(
        read_archive(&archive.join("launcher"), &powershell, TAG, &ui),
        Ok(2)
    );
    assert_eq!(
        files(&archive.join("launcher")),
        files(&archive.join("powershell"))
    );

    let inventory = cases.join("inventory");
    for case in ["good", "odd", "half", "links", "empty"] {
        let found: Vec<Value> = groups(&inventory.join(case))
            .unwrap()
            .iter()
            .map(|g| json!({"name": g.name, "bytes": g.bytes, "count": g.count, "safe": g.safe}))
            .collect();
        assert_eq!(
            json(&inventory.join(format!("{case}.json"))),
            json!(found),
            "{case}"
        );
    }

    for case in ["new", "both", "none", "empty"] {
        let t = testing::ctx(&format!("shaders-move-{case}"));
        for part in ["jaxe", "local"] {
            let from = own.join(case).join(part);
            if from.is_dir() {
                copy_tree(&from, &t.dir().join(part)).unwrap();
            }
        }
        initialize_cache(&t, &ui).unwrap();
        for part in ["jaxe/cache", "local"] {
            let theirs = cases.join("move").join(case).join(part);
            assert_eq!(files(&t.dir().join(part)), files(&theirs), "{case}: {part}");
            assert_eq!(
                t.dir().join(part).exists(),
                theirs.exists(),
                "{case}: {part}"
            );
        }
    }

    let answers = json(&cases.join("packs/answers.json"));
    for (i, names) in PACKS.iter().enumerate() {
        let own = match check_pack(&cases.join(format!("packs/{i:02}.zip"))) {
            Ok(()) => "installed".to_owned(),
            Err(Stop::Failed(lines)) => lines[0].english(),
            Err(Stop::Cancelled) => panic!("nobody cancelled"),
        };
        assert_eq!(answers[format!("{i:02}")], own, "{names:?}");
    }
    assert_eq!(ui.told(), Vec::<String>::new());
}
