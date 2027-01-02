//! Native mod DLL/ASI loader and MFG Unlocker loader for `jaxe`.
//!
//! - `JAXE_MFG_UNLOCKER=1` or `JAXE_MFG_UNLOCKER_DLL=<path>`: loads MFG Unlocker (`winmm.dll`)
//!   before the D3D12 device or Streamline initializes, unlocking DLSS Frame Generation / MFG
//!   on RTX 30-series GPUs.
//! - Built-in `mods\` loader: loads every `.dll` / `.asi` in `<jaxe-root>\mods`, `<exe-dir>\mods`,
//!   and `%LOCALAPPDATA%\jaxe\mods` (deduplicated by filename). Set `JAXE_NO_MODS=1` to disable.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

static MFG_LOADED: AtomicBool = AtomicBool::new(false);

#[allow(dead_code)] // for the NVIDIA build (DLSS frame generation)
pub fn mfg_loaded() -> bool {
    MFG_LOADED.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn load_library(path: &Path) -> Result<(), u32> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::System::LibraryLoader::LoadLibraryW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: NUL-terminated UTF-16 path.
    let handle = unsafe { LoadLibraryW(wide.as_ptr()) };
    if handle.is_null() {
        Err(unsafe { GetLastError() })
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn load_library(_path: &Path) -> Result<(), u32> {
    Err(0)
}

/// The RADV executable imports system XInput at startup. Load the launcher's
/// verified proxy by its full path so VISE finds its core, plugins, and
/// settings beside the proxy in bin. Keep the module loaded for the session.
pub fn load_radv_vise() {
    let Ok(exe) = std::env::current_exe() else {
        tracing::warn!("Cannot locate the RADV executable, skipping VISE");
        return;
    };
    let Some(proxy) = radv_vise_proxy(&exe) else {
        tracing::warn!("Expected bin/radv without its own XInput loader, skipping shared VISE");
        return;
    };
    match load_library(&proxy) {
        Ok(()) => tracing::info!("RADV loaded the shared VISE proxy from bin"),
        Err(code) => tracing::warn!(error = code, "RADV could not load the shared VISE proxy"),
    }
}

fn radv_vise_proxy(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    let bin = dir.parent()?;
    if !dir.file_name()?.eq_ignore_ascii_case("radv")
        || !bin.file_name()?.eq_ignore_ascii_case("bin")
        || dir.join("xinput1_4.dll").try_exists().ok()?
    {
        return None;
    }
    Some(bin.join("xinput1_4.dll"))
}

fn find_mfg_dll() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("JAXE_MFG_UNLOCKER_DLL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        return Some(explicit);
    }
    let enabled = std::env::var("JAXE_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1");
    if !enabled {
        return None;
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            candidates.push(bin_dir.join("mfg").join("winmm.dll"));
            if let Some(root) = bin_dir.parent() {
                candidates.push(root.join("mfg").join("winmm.dll"));
            }
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        candidates.push(local.join("jaxe").join("mfg").join("winmm.dll"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Loads MFG Unlocker before D3D12 / Streamline initialization when requested.
pub fn load_mfg() {
    let Some(dll) = find_mfg_dll() else {
        if std::env::var("JAXE_MFG_UNLOCKER").is_ok_and(|v| v.trim() == "1") {
            tracing::warn!(
                "JAXE_MFG_UNLOCKER=1 set, but winmm.dll was not found in mfg\\ or %LOCALAPPDATA%\\jaxe\\mfg\\"
            );
        }
        return;
    };
    match load_library(&dll) {
        Ok(()) => {
            MFG_LOADED.store(true, Ordering::Relaxed);
            tracing::info!(path = %dll.display(), "MFG Unlocker loaded (Backspace opens its menu)");
            eprintln!(
                "MFG Unlocker loaded ({}). Backspace opens its menu.",
                dll.display()
            );
        }
        Err(code) => {
            tracing::warn!(path = %dll.display(), error = code, "MFG Unlocker failed to load");
            eprintln!("MFG Unlocker did not load (Windows error {code}): running without it.");
        }
    }
}

/// Loads `.dll` and `.asi` mods from `<jaxe-root>\mods`, `<exe-dir>\mods`, and `%LOCALAPPDATA%\jaxe\mods`.
pub(crate) fn load_mods() -> Option<PendingMods> {
    if std::env::var("JAXE_NO_MODS").is_ok_and(|v| v.trim() == "1") {
        return None;
    }
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            if let Some(root) = bin_dir.parent() {
                dirs.push(root.join("mods"));
            }
            dirs.push(bin_dir.join("mods"));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join("jaxe").join("mods"));
    }

    load_mod_dirs(dirs, load_library, report_asi_status)
}

fn report_asi_status(path: &Path, status: Option<Result<(), u32>>) {
    let plugin = path.file_name().unwrap_or_default().to_string_lossy();
    match status {
        Some(Ok(())) => tracing::info!(
            %plugin, "ASI left to ViceHook.dll in this folder, plugin initialization unknown"
        ),
        Some(Err(error)) => tracing::warn!(
            %plugin, error, "ASI skipped because ViceHook.dll in this folder failed to load"
        ),
        None => tracing::warn!(
            %plugin, "ASI skipped because ViceHook.dll in this folder was not selected for loading"
        ),
    }
}

pub(crate) struct PendingMods {
    files: Vec<PathBuf>,
    rules: String,
    delegated: Vec<PathBuf>,
    attempts: std::collections::HashMap<PathBuf, Result<(), u32>>,
}

impl PendingMods {
    pub(crate) fn after_mapping(mut self) {
        self.run(true, load_library, report_asi_status);
    }
}

fn load_mod_dirs(
    dirs: Vec<PathBuf>,
    load: impl FnMut(&Path) -> Result<(), u32>,
    report_asi: impl FnMut(&Path, Option<Result<(), u32>>),
) -> Option<PendingMods> {
    let mut delegated = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut dlls: Vec<PathBuf> = Vec::new();

    let order = dirs.first().map(|dir| dir.join("order.ini"));
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        // A plugin host here (ViceHook.dll, for Kerosene) loads this folder's .asi plugins itself:
        // loading them too would run each twice.
        let host_owns_asi = dir.join("ViceHook.dll").is_file();
        let mut found: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("dll") || ext.eq_ignore_ascii_case("asi")
                    })
            })
            .collect();
        found.sort();
        for path in found {
            if host_owns_asi
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("asi"))
            {
                delegated.push(path);
                continue;
            }
            if let Some(file_name) = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
            {
                if seen_names.insert(file_name) {
                    dlls.push(path);
                }
            }
        }
    }

    let rules = match order.map(std::fs::read_to_string).transpose() {
        Ok(v) => v.unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            tracing::warn!(%e,"mod order unreadable, skipping mods");
            return None;
        }
    };
    let mut batch = PendingMods {
        files: dlls,
        rules,
        delegated,
        attempts: Default::default(),
    };
    batch.run(false, load, report_asi).then_some(batch)
}

impl PendingMods {
    // Defer only direct voice loads and their dependents. Replay the same
    // dependency graph after mapping, reusing earlier successes and failures.
    fn run(
        &mut self,
        mapped: bool,
        mut load: impl FnMut(&Path) -> Result<(), u32>,
        mut report_asi: impl FnMut(&Path, Option<Result<(), u32>>),
    ) -> bool {
        let cache_results = !mapped && self.files.iter().any(|dll| {
            dll.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mgv_voice.asi"))
        });
        let mut host = None;
        let mut pending = false;
        load_ordered(&self.files, &self.rules, |dll| {
            if !mapped && dll.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mgv_voice.asi")) {
                pending = true;
                return false;
            }
            let cached = self.attempts.get(dll).copied();
            let result = cached.unwrap_or_else(|| load(dll));
            if !mapped && cache_results {
                self.attempts.insert(dll.to_owned(), result);
            }
            let name = dll
                .file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if dll
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case("ViceHook.dll"))
            {
                host = Some((dll.to_path_buf(), result));
            }
            if cached.is_some() {
                return result.is_ok();
            }
            match result {
                Ok(()) => {
                    tracing::info!(mod_name = %name, path = %dll.display(), "mod loaded");
                    eprintln!("Mod {name} loaded ({}).", dll.display());
                    true
                }
                Err(code) => {
                    tracing::warn!(mod_name = %name, path = %dll.display(), error = code, "mod failed to load");
                    eprintln!("Mod {name} did not load (Windows error {code}): running without it.");
                    false
                }
            }
        });
        if pending {
            return true;
        }
        // The host filename is deduplicated across folders. A host in another
        // folder tells us nothing about the plugin beside this copy.
        for plugin in &self.delegated {
            let status = host
                .as_ref()
                .filter(|(path, _)| path.parent() == plugin.parent())
                .map(|(_, result)| *result);
            report_asi(plugin, status);
        }
        false
    }
}

#[test]
fn direct_voice_waits_for_mapping_without_retrying_early_mods() {
    for success in [true, false] {
        let mut batch = PendingMods {
            files: ["MGV_Voice.asi", "consumer.dll", "early.dll", "bad.dll"].map(PathBuf::from).to_vec(),
            rules: "consumer.dll=on,mgv_voice.asi".into(),
            delegated: vec![],
            attempts: Default::default(),
        };
        let mut early = Vec::new();
        assert!(batch.run(false, |p| {
            early.push(p.to_owned());
            if p.ends_with("bad.dll") { Err(126) } else { Ok(()) }
        }, |_, _| {}));
        assert_eq!(early, ["early.dll", "bad.dll"].map(PathBuf::from));
        let mut late = Vec::new();
        assert!(!batch.run(true, |p| {
            late.push(p.to_owned());
            if success { Ok(()) } else { Err(126) }
        }, |_, _| {}));
        assert_eq!(late[0], PathBuf::from("MGV_Voice.asi"));
        assert_eq!(late.len(), if success { 2 } else { 1 });
        if success {
            assert_eq!(late[1], PathBuf::from("consumer.dll"));
        }
    }
}

/// Resolve only discovered files. A failed, disabled or circular prerequisite
/// blocks every dependent. Independent mods keep list or discovery order.
fn load_ordered(files: &[PathBuf], text: &str, mut load: impl FnMut(&std::path::Path) -> bool) {
    use std::collections::HashMap;
    let available: HashMap<_, _> = files
        .iter()
        .filter_map(|path| {
            Some((
                path.file_name()?.to_string_lossy().to_ascii_lowercase(),
                path,
            ))
        })
        .collect();
    let mut keys = Vec::new();
    let mut rules = HashMap::new();
    let mut blocked = HashSet::new();
    for line in text
        .trim_start_matches(char::from_u32(0xfeff).unwrap())
        .lines()
        .map(str::trim)
    {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        let Some((name, rest)) = line.split_once('=') else {
            tracing::warn!("invalid order.ini, skipping mods");
            return;
        };
        let name = name.trim().to_ascii_lowercase();
        let mut fields = rest.split(',').map(|v| v.trim().to_ascii_lowercase());
        if fields.next().as_deref() != Some("on") || rules.contains_key(&name) {
            blocked.insert(name.clone());
        }
        rules.insert(
            name.clone(),
            fields.filter(|n| !n.is_empty()).collect::<Vec<_>>(),
        );
        keys.push(name);
    }
    keys.extend(
        files
            .iter()
            .filter_map(|path| Some(path.file_name()?.to_string_lossy().to_ascii_lowercase())),
    );
    // VC Network and the phone web renderer conflict on phone app entry.
    // Resolve VC Network first, even when web is requested by a dependent.
    const VC: &str = "phonemod-v7.dll";
    const WEB: &str = "larp_phone_web.dll";
    let mut loaded = HashSet::new();
    for key in keys {
        let mut stack = vec![(key, false)];
        while let Some((key, ready)) = stack.pop() {
            if loaded.contains(&key) {
                continue;
            }
            let Some(path) = available.get(&key) else {
                continue;
            };
            let deps = rules.get(&key).map(Vec::as_slice).unwrap_or_default();
            if !ready {
                if !blocked.insert(key.clone()) {
                    continue;
                }
                let prefer_vc = key == WEB && available.contains_key(VC);
                stack.push((key, true));
                if prefer_vc {
                    stack.push((VC.to_owned(), false));
                }
                stack.extend(deps.iter().rev().map(|dep| (dep.clone(), false)));
            } else if let Some(dep) = deps.iter().find(|dep| !loaded.contains(*dep)) {
                tracing::warn!(%key,%dep,"mod prerequisite unavailable");
            } else if (key == WEB && loaded.contains(VC)) || (key == VC && loaded.contains(WEB)) {
                tracing::warn!(%key, "skipping conflicting phone renderer");
                eprintln!("Skipping {key} because it conflicts with the active phone renderer.");
            } else if load(path) {
                loaded.insert(key);
            }
        }
    }
}

#[test]
fn asi_status_tracks_the_local_host_without_retrying_or_double_loading() {
    let root = std::env::temp_dir().join(format!("jaxe-asi-{}", std::process::id()));
    let other = root.join("other");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&other).unwrap();
    let plugin = root.join("sample.ASI");
    let host = root.join("ViceHook.dll");
    let second = other.join("second.asi");
    let run = |result| {
        let mut attempts = Vec::new();
        let mut reports = Vec::new();
        let _ = load_mod_dirs(
            vec![root.clone(), other.clone()],
            |path| {
                attempts.push(path.to_owned());
                result
            },
            |path, status| reports.push((path.to_owned(), status)),
        );
        (attempts, reports)
    };
    std::fs::write(&plugin, []).unwrap();
    assert_eq!(run(Ok(())), (vec![plugin.clone()], vec![]));
    std::fs::write(&host, []).unwrap();
    for result in [Ok(()), Err(126)] {
        assert_eq!(
            run(result),
            (vec![host.clone()], vec![(plugin.clone(), Some(result))])
        );
    }
    std::fs::write(other.join("ViceHook.dll"), []).unwrap();
    std::fs::write(&second, []).unwrap();
    assert_eq!(
        run(Ok(())),
        (
            vec![host],
            vec![(plugin.clone(), Some(Ok(()))), (second.clone(), None)]
        )
    );
    std::fs::write(root.join("order.ini"), "ViceHook.dll=off").unwrap();
    assert_eq!(run(Ok(())), (vec![], vec![(plugin, None), (second, None)]));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn radv_vise_uses_bin_and_leaves_an_existing_driver_loader_alone() {
    let root = std::env::temp_dir().join(format!("jaxe-vise-{}", std::process::id()));
    let bin = root.join("bin");
    let radv = bin.join("RADV");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir_all(&radv).unwrap();
    let exe = radv.join("jaxe.exe");
    assert_eq!(radv_vise_proxy(&exe), Some(bin.join("xinput1_4.dll")));
    assert_eq!(radv_vise_proxy(&bin.join("jaxe.exe")), None);
    assert_eq!(radv_vise_proxy(&root.join("radv/jaxe.exe")), None);
    std::fs::write(radv.join("xinput1_4.dll"), b"other loader").unwrap();
    assert_eq!(radv_vise_proxy(&exe), None);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn dependencies_precede_consumers_and_failures_block_only_dependents() {
    let files = ["a.dll", "b.dll", "c.asi", "d.dll", "e.dll"].map(PathBuf::from);
    let order = |s: &str| {
        let mut seen = Vec::new();
        load_ordered(&files, s, |path| {
            seen.push(path.to_str().unwrap().to_owned());
            !path.ends_with("d.dll")
        });
        seen
    };
    assert_eq!(order(""), ["a.dll", "b.dll", "c.asi", "d.dll", "e.dll"]);
    assert_eq!(
        order("C.asi=on,b.dll\na.dll=off\ne.dll=on,d.dll"),
        ["b.dll", "c.asi", "d.dll"]
    );
    assert_eq!(
        order("a.dll=on,b.dll\nb.dll=on,a.dll\nc.asi=on,missing.dll"),
        ["d.dll", "e.dll"]
    );
}

#[test]
fn phone_web_falls_back_only_when_the_other_renderer_is_unavailable() {
    let files = ["larp_phone_web.dll", "PhoneMod-v7.dll", "shop.dll"].map(PathBuf::from);
    let order = |rules: &str, success: bool| {
        let mut seen = Vec::new();
        load_ordered(&files, rules, |path| {
            seen.push(path.to_str().unwrap().to_owned());
            success || !path.ends_with("PhoneMod-v7.dll")
        });
        seen
    };
    let rules = "shop.dll=on,larp_phone_web.dll";
    assert_eq!(order(rules, true), ["PhoneMod-v7.dll"]);
    assert_eq!(
        order(rules, false),
        ["PhoneMod-v7.dll", "larp_phone_web.dll", "shop.dll"]
    );
    assert_eq!(
        order("phonemod-v7.dll=off", true),
        ["larp_phone_web.dll", "shop.dll"]
    );
    assert_eq!(order("", true), ["PhoneMod-v7.dll", "shop.dll"]);
}
