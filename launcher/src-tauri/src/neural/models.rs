//! The model weights of neural rendering. They are NVIDIA's: the launcher never downloads them. It uses what the player
//! has: models that AMD-NR Launcher prepared, or the player's own `nvngx_dlssnr.dll`, from which the extractor of the
//! Mochi package makes them on this PC.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::files::{self, TempDir};
use crate::process;
use crate::ui::{Done, Stop, Ui};

use super::Kit;
use super::place;

/// How long an extractor may take.
const LIMIT: Duration = Duration::from_secs(90);

/// The two models the native runtime takes.
const NATIVE: [&str; 2] = ["CC_SMALL_FP8.bin", "CC_SILVER_AARDWOLD.bin"];

/// `Test-AmdNrFile`: there and not empty.
pub fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// The files under `dir`, down to `depth` folders below it. Links to folders are not followed.
pub fn walk(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut folders = vec![(dir.to_owned(), 0)];
    while let Some((folder, level)) = folders.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && level < depth => folders.push((path, level + 1)),
                Ok(kind) if !kind.is_dir() && path.is_file() => found.push(path),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// `^CC_(SMALL_FP8|SILVER_AARDWOLD)(_(EXPERIMENTAL|OPTIMIZED|OPTIMIZED_INT4|OPTIMIZED_INT4_SINK))?\.bin$`
fn is_model_name(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let Some(name) = name.strip_suffix(".BIN") else {
        return false;
    };
    ["CC_SMALL_FP8", "CC_SILVER_AARDWOLD"]
        .iter()
        .filter_map(|base| name.strip_prefix(base))
        .any(|rest| {
            matches!(
                rest,
                "" | "_EXPERIMENTAL" | "_OPTIMIZED" | "_OPTIMIZED_INT4" | "_OPTIMIZED_INT4_SINK"
            )
        })
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// `Get-AmdNrModels`: only whole models count. The package itself has fragments, deltas and checksums that end in `.bin`.
pub fn models_in(dir: &Path) -> Vec<PathBuf> {
    let is_model = |path: &PathBuf| {
        let name = name_of(path);
        let folder = path.parent().unwrap_or(dir);
        if folder == dir {
            let plain = ["dlssnr-small.bin", "dlssnr.bin"];
            return plain.iter().any(|n| name.eq_ignore_ascii_case(n)) || is_model_name(&name);
        }
        let folder = name_of(folder).to_ascii_uppercase();
        let optimized = folder.strip_prefix("CC_");
        optimized.is_some_and(|rest| rest.contains("_OPTIMIZED")) && is_model_name(&name)
    };
    let files = walk(dir, 1).into_iter();
    files.filter(|f| is_file(f) && is_model(f)).collect()
}

/// `Test-NativeModel`: whether the index of an `NRMODEL1` pack fits its size, which a copy cut short does not. The
/// weights are not read.
pub fn is_native_model(path: &Path) -> bool {
    let check = || -> io::Result<bool> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        let mut file = BufReader::new(file);
        let mut magic = [0; 8];
        file.read_exact(&mut magic)?;
        let count = read_u32(&mut file)?;
        if magic != *b"NRMODEL1" || !(1..=65536).contains(&count) || read_u32(&mut file)? != 0 {
            return Ok(false);
        }
        let (mut first, mut end) = (size, 0u64);
        for i in 0..count {
            let name = read_u32(&mut file)?;
            if !(1..=4096).contains(&name) {
                return Ok(false);
            }
            file.seek_relative(i64::from(name))?;
            let (offset, length) = (read_u64(&mut file)?, read_u64(&mut file)?);
            if i == 0 {
                first = offset;
            }
            if length > 0 {
                if offset < end || offset > size || length > size - offset {
                    return Ok(false);
                }
                end = offset + length;
            }
        }
        Ok(file.stream_position()? <= first && end == size)
    };
    check().unwrap_or(false)
}

fn read_u32(from: &mut impl Read) -> io::Result<u32> {
    let mut bytes = [0; 4];
    from.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64(from: &mut impl Read) -> io::Result<u64> {
    let mut bytes = [0; 8];
    from.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

impl Kit {
    fn amdnr_models(&self) -> PathBuf {
        self.amdnr.join("dlssnr-amd")
    }

    /// `Test-AmdNrWeights`.
    pub fn has_weights(&self) -> bool {
        [&self.amdnr, &self.bin]
            .iter()
            .any(|dir| !models_in(&dir.join("dlssnr-amd")).is_empty())
    }

    /// `Copy-AmdNrModels`: only model files, never another game's programs, settings or shaders. The Mochi package has
    /// the files that go with them.
    fn copy_models(&self, from: &Path) -> io::Result<()> {
        for file in models_in(from) {
            let name = file.strip_prefix(from).map_err(io::Error::other)?;
            let target = self.amdnr_models().join(name);
            if !is_file(&target) {
                fs::create_dir_all(target.parent().unwrap_or(&self.amdnr))?;
                place::copy(&file, &target)?;
            }
        }
        Ok(())
    }

    /// `Import-AmdNrWeights`: from the games that AMD-NR Launcher prepared, which it keeps records of.
    pub fn import_weights(&self) -> bool {
        let records = self.local.join("AMDNR").join("records");
        for record in walk(&records, 0) {
            let is_json = record
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if let Some(dir) = is_json.then(|| game_folder(&record)).flatten() {
                // An old or half record is no reason to stop.
                let _ = self.copy_models(&dir.join("dlssnr-amd"));
            }
        }
        self.has_weights()
    }

    /// `Find-AmdNrInput`: the player's own `nvngx_dlssnr.dll`, in Jaxe's folders or the cache of AMD-NR. It is only
    /// read, never loaded.
    pub fn find_input(&self) -> Option<PathBuf> {
        const NAME: &str = "nvngx_dlssnr.dll";
        let hub = |version| self.bin.join(version).join("data").join(NAME);
        let mut paths = vec![
            self.amdnr.join(NAME),
            self.bin.join("dlss").join(NAME),
            self.bin.join(NAME),
            hub("AMDNR-NeuralHub-090"),
            hub("AMDNR-NeuralHub-080"),
        ];
        let cache = walk(&self.local.join("AMDNR"), 4);
        paths.extend(
            cache
                .into_iter()
                .filter(|p| name_of(p).eq_ignore_ascii_case(NAME)),
        );
        paths.into_iter().find(|path| self.is_input(path))
    }

    /// Whether this is one of the two versions the extractors read.
    pub fn is_input(&self, path: &Path) -> bool {
        path.is_file()
            && files::sha256(path).is_ok_and(|sha| {
                self.pins
                    .inputs
                    .iter()
                    .any(|i| i.eq_ignore_ascii_case(&sha))
            })
    }

    pub fn is_extractor(&self) -> bool {
        has_sha(&self.extractor(), self.pins.extractor)
    }

    fn extractor(&self) -> PathBuf {
        self.amdnr
            .join("model-tools")
            .join("dlssnr_extract_model.exe")
    }

    /// `New-AmdNrModels`: makes the models from the player's DLL.
    pub fn new_models(&self, ui: &dyn Ui, input: &Path) -> Done<bool> {
        self.extract(ui, &self.extractor(), self.pins.extractor, input, |made| {
            self.copy_models(made)?;
            Ok(self.has_weights())
        })
    }

    /// `New-AmdNrModels -Native`.
    pub fn new_native_models(&self, ui: &dyn Ui, input: &Path) -> Done<bool> {
        let tool = self.native().join("dlssnr_extract_model.exe");
        self.extract(ui, &tool, self.pins.native_extractor, input, |made| {
            self.import_native(Some(made))
        })
    }

    fn extract(
        &self,
        ui: &dyn Ui,
        tool: &Path,
        sha: &str,
        input: &Path,
        take: impl FnOnce(&Path) -> io::Result<bool>,
    ) -> Done<bool> {
        if !has_sha(tool, sha) {
            return Ok(false);
        }
        ui.step(crate::text!("neural.models"), None);
        let Ok(made) = TempDir::new("mochi") else {
            return Ok(false);
        };
        allow(tool);
        // It checks its input and every model it writes, and says by its exit code whether they are whole.
        let run = process::hidden(tool)
            .arg(input)
            .arg(made.path())
            .current_dir(made.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut run) = run else { return Ok(false) };
        if !wait(ui, &mut run)? {
            return Ok(false);
        }
        Ok(take(made.path()).unwrap_or(false))
    }

    /// `Import-NativeModel`: one of the two base networks into `bin\nr`, from `from` or because it is there already.
    /// Never a proxy, shaders or a delta from another runtime.
    pub fn import_native(&self, from: Option<&Path>) -> io::Result<bool> {
        let dir = self.native().join("dlssnr-amd");
        for name in NATIVE {
            let target = dir.join(name);
            if is_native_model(&target) {
                return Ok(true);
            }
            let Some(source) = from.map(|f| f.join(name)).filter(|f| is_native_model(f)) else {
                continue;
            };
            fs::create_dir_all(&dir)?;
            place::copy(&source, &target)?;
            if is_native_model(&target) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// From the folders where a model may already be.
    pub fn find_native_model(&self) -> bool {
        let folders = [
            None,
            Some(self.amdnr_models()),
            Some(self.bin.join("dlssnr-amd")),
        ];
        folders
            .iter()
            .any(|from| self.import_native(from.as_deref()).unwrap_or(false))
    }
}

/// Lets an unpacked program run. Only the tests on other systems need this.
pub fn allow(program: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(program, fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    let _ = program;
}

pub fn has_sha(path: &Path, sha: &str) -> bool {
    files::sha256(path).is_ok_and(|s| s.eq_ignore_ascii_case(sha))
}

/// The game's folder in a record of AMD-NR Launcher. Only a full path on a drive counts.
fn game_folder(record: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(record).ok()?;
    let record: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let mut fields = record.as_object()?.iter();
    let (_, dir) = fields.find(|(name, _)| name.eq_ignore_ascii_case("ExeDirectory"))?;
    let dir = dir.as_str()?;
    let b = dir.as_bytes();
    let on_drive =
        b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    (on_drive || cfg!(not(windows)) && dir.starts_with('/')).then(|| PathBuf::from(dir))
}

/// Whether the program ended well in its time. It does not outlive the wait.
fn wait(ui: &dyn Ui, run: &mut Child) -> Done<bool> {
    let start = Instant::now();
    loop {
        match run.try_wait() {
            Ok(Some(status)) => return Ok(status.success()),
            Ok(None) if !ui.cancelled() && start.elapsed() < LIMIT => {
                sleep(Duration::from_millis(50));
            }
            _ => break,
        }
    }
    let _ = run.kill();
    let _ = run.wait();
    if ui.cancelled() {
        Err(Stop::Cancelled)
    } else {
        Ok(false)
    }
}
