//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and compiles the replacement shaders.
//!
//! The replacement shaders (`shaders/replace/`, its `README.md`) are loaded
//! by the layer from `target/shader-replace/`, compiled. They are compiled
//! here so that no build of the program leaves them out or behind their
//! sources: each `<16 hex>.<stage>.hlsl` into `<16 hex>.<stage>.dxil` when
//! that is missing or older than the source or than any include (`*.hlsli`,
//! `*.h` under `shaders/`); and a `.views` or `.interface` file beside a
//! source is copied beside the output. A file that fails, or is misnamed,
//! fails the build.
//!
//! The compiler is dxc: the one `DXC` names, else on a Windows host the
//! newest of the Windows Kits, else `dxc` on the path. Flags: `-O3` (dxc's
//! default, stated); validation on, which also writes the container's hash
//! (native D3D12 refuses a container without one outside developer mode);
//! `-Qstrip_reflect` drops the reflection part, which no runtime reads.
//!
//! The script runs again when anything under `shaders/` changes, and when
//! the output folder does: a compiled file taken out of it (to see a fault
//! go with a replacement) is put back by the next build. A build that
//! wrote into that folder is therefore followed by one more run of the
//! script, which writes nothing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    steam_input_runtime();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        // Live texture overrides for native mods (`src/texture_api.rs`).
        for f in ["api_version", "list", "override", "clear"] {
            println!("cargo:rustc-link-arg-bins=/EXPORT:larp_texture_{f}");
        }
        // Exports from an executable need no import library: none is
        // written (link.exe's "Creating library" line, a build warning
        // where the tools' messages are not in English).
        println!("cargo:rustc-link-arg-bins=/NOIMPLIB");
        println!("cargo:rustc-link-arg-bins=/NOEXP");
    }
    replacements();
}

/// With the Steam Input feature, keep the runtime DLL, action manifest, and
/// one-time installation patch beside the executable.
fn steam_input_runtime() {
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_STEAM_INPUT");
    if std::env::var_os("CARGO_FEATURE_STEAM_INPUT").is_none() {
        return;
    }
    // steam_api64.dll is loaded the first time Steam Input is used, not at start: without it beside jaxe.exe
    // (every install but those that picked Steam Controller Support) the program would not start at all.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:steam_api64.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    let profile = out
        .ancestors()
        .nth(3)
        .expect("OUT_DIR is below the target profile");
    let build = profile.join("build");
    let dll = std::fs::read_dir(&build)
        .unwrap_or_else(|e| panic!("{}: {e}", build.display()))
        .flatten()
        .map(|entry| entry.path().join("out/steam_api64.dll"))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("Steam Input is enabled but steam_api64.dll was not built"));
    println!("cargo:rerun-if-changed={}", dll.display());
    let destination = profile.join("steam_api64.dll");
    std::fs::copy(&dll, &destination)
        .unwrap_or_else(|e| panic!("{}: {e}", destination.display()));

    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let manifest = repo.join("release/steam-controller-support/steam-controller-support.vdf");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let manifest_out = profile.join("steam-controller-support/steam-controller-support.vdf");
    std::fs::create_dir_all(manifest_out.parent().expect("manifest has a parent"))
        .unwrap_or_else(|e| panic!("{}: {e}", manifest_out.display()));
    std::fs::copy(&manifest, &manifest_out)
        .unwrap_or_else(|e| panic!("{}: {e}", manifest_out.display()));
}

/// A replacement's stage names and dxc's target profiles.
const STAGES: [(&str, &str); 4] = [
    ("compute", "cs_6_6"),
    ("pixel", "ps_6_6"),
    ("vertex", "vs_6_6"),
    ("mesh", "ms_6_6"),
];

/// The target profile of a file named `<16 hex>.<stage>` (without its
/// extension); `None` for any other name.
fn profile(name: &str) -> Option<&'static str> {
    let (hash, stage) = name.split_once('.')?;
    if hash.len() != 16
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    STAGES.iter().find(|(s, _)| *s == stage).map(|(_, p)| *p)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The newest include under `dir`, by modification time.
fn newest_include(dir: &Path, newest: &mut Option<SystemTime>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            newest_include(&path, newest);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("hlsli" | "h")
        ) {
            *newest = (*newest).max(modified(&path));
        }
    }
}

fn dxc() -> PathBuf {
    if let Some(named) = std::env::var_os("DXC").filter(|d| !d.is_empty()) {
        return named.into();
    }
    #[cfg(windows)]
    {
        let kits = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        let mut found: Vec<PathBuf> = std::fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|version| version.path().join("x64").join("dxc.exe"))
            .filter(|exe| exe.is_file())
            .collect();
        found.sort();
        if let Some(newest) = found.pop() {
            return newest;
        }
    }
    "dxc".into()
}

// Tie the atlas format to the actual compiler output, including Radeon
// variants. Never issue a new stamp for a previously compiled file.
fn lit_atlas_source(path: &Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|s| s.contains("shadow_atlas_byte.hlsli"))
}

fn atlas_stamp(path: &Path) -> std::io::Result<String> {
    let digest = blake3::hash(&std::fs::read(path)?);
    Ok(format!("{} {digest}", path.file_name().unwrap().to_string_lossy()))
}

fn atlas_current(source: &Path, output: &Path) -> bool {
    !lit_atlas_source(source)
        || atlas_stamp(output).is_ok_and(|expected| {
            std::fs::read_to_string(output.with_extension("lit-v1")).is_ok_and(|s| s == expected)
        })
}

/// One file compiled; written beside the output and renamed, so a reader
/// never sees half a file, and on failure the old output stays.
fn compile(
    dxc: &Path,
    include_dir: &Path,
    from: &Path,
    to: &Path,
    profile: &str,
    defines: &[&str],
) -> Result<(), String> {
    let part = to.with_extension("dxil.part");
    let mut command = Command::new(dxc);
    if to.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new("finalgather-static")) {
        command.arg("-DJAXE_FIXED_PARITY=1");
    }
    let run = command
        .args([
            "-nologo",
            "-T",
            profile,
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_reflect",
        ])
        .args(defines.iter().flat_map(|&symbol| ["-D", symbol]))
        .arg("-I")
        .arg(include_dir)
        .arg(from)
        .arg("-Fo")
        .arg(&part)
        .output()
        .map_err(|e| {
            format!(
                "dxc ({}) did not start: {e}; name the compiler in DXC",
                dxc.display()
            )
        })?;
    if !run.status.success() {
        return Err(format!(
            "{}:\n{}",
            from.display(),
            String::from_utf8_lossy(&run.stderr)
        ));
    }
    std::fs::rename(&part, to).map_err(|e| format!("{}: {e}", to.display()))?;
    if lit_atlas_source(from) {
        atlas_stamp(to)
            .and_then(|stamp| std::fs::write(to.with_extension("lit-v1"), stamp))
            .map_err(|e| format!("{}: {e}", to.display()))?;
    }
    Ok(())
}

fn replacements() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    // Every profile writes the same files: a second build waits here, then
    // finds them made. The lock ends with this function, also when it fails,
    // and its file stays out of the packaged folder.
    let target = repo.join("target");
    std::fs::create_dir_all(&target).expect("create the target folder");
    let lock = std::fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(target.join("shader-replace.lock"))
        .expect("open the replacement shader lock");
    if let Err(e) = lock.lock() {
        println!("cargo:warning=replacement shaders built without a lock: {e}");
    }
    replacements_in(
        &repo.join("shaders").join("replace"),
        &repo.join("target").join("shader-replace"),
    );
    replacements_in(
        &repo.join("shaders").join("replace").join("finalgather"),
        &repo.join("target").join("shader-replace").join("finalgather"),
    );
    replacements_in(
        &repo.join("shaders").join("replace").join("finalgather"),
        &repo.join("target").join("shader-replace").join("finalgather-static"),
    );
    // Variants read in place of a replacement by a launch switch (the final pass with the title's vignette:
    // JAXE_VIGNETTE=on).
    replacements_in(
        &repo.join("shaders").join("replace").join("vignette"),
        &repo.join("target").join("shader-replace").join("vignette"),
    );
    // ReVIctory kernels use Jaxe table slots and the original shader layout.
    replacements_in(
        &repo.join("shaders").join("replace").join("shader-work"),
        &repo.join("target").join("shader-replace").join("shader-work"),
    );
    // Keep the 32-lane NVIDIA classifiers out of the default shader set.
    replacements_in(
        &repo.join("shaders").join("replace").join("nvidia"),
        &repo.join("target").join("shader-replace").join("nvidia"),
    );
    // Opt-in structured -O3 / native Wave32 compute replacements (`JAXE_FAST_COMPUTE_SHADERS=1`).
    // Ported from victory-bogdy V2.4 (`vb-engine`, GPL-3.0-or-later) and `larp-sousa` (upstream #6164,
    // GPL-3.0-or-later).
    replacements_in(
        &repo.join("shaders").join("replace").join("fast-cs"),
        &repo.join("target").join("shader-replace").join("fast-cs"),
    );
    lighting_variants(
        &repo.join("shaders").join("replace"),
        &repo.join("target").join("shader-replace"),
    );
}

/// Keep optional temporal filters separate from the standard and Radeon packs.
fn lighting_variants(src: &Path, root: &Path) {
    let out = root.join("radeon-lighting");
    println!("cargo:rerun-if-env-changed=JAXE_LIGHTING_DXC");
    let compiler = dxc();
    // The RX 9070 XT capture used a newer DXC for these four shadows.
    let shadow_compiler = std::env::var_os("JAXE_LIGHTING_DXC")
        .filter(|s| !s.is_empty())
        .map_or_else(|| compiler.clone(), PathBuf::from);
    let mut newest = modified(&Path::new(env!("CARGO_MANIFEST_DIR")).join("build.rs"));
    newest_include(src.parent().expect("shaders directory"), &mut newest);
    // A compiler path change can select an older binary. Keep this stamp
    // outside shader-replace so it never gets packaged or loaded as DXIL.
    let stamp_path = out.parent().unwrap().with_file_name("radeon-compilers.txt");
    let compilers = format!("{compiler:?}\n{shadow_compiler:?}");
    let changed = std::fs::read_to_string(&stamp_path).ok().as_ref() != Some(&compilers);
    let compile_variant = |dxc: &Path, folder: &str, hash: &str, dest: &Path, flags: &[&str]| {
        let path = src.join(folder).join(format!("{hash}.compute.hlsl"));
        assert!(path.is_file(), "missing {}", path.display());
        std::fs::create_dir_all(dest).expect("create lighting variant folder");
        let to = dest.join(format!("{hash}.compute.dxil"));
        let stamp = modified(&path).max(newest).max(modified(dxc));
        if !changed && modified(&to).is_some_and(|made| Some(made) >= stamp)
            && atlas_current(&path, &to)
        {
            return;
        }
        compile(dxc, src, &path, &to, "cs_6_6", flags).unwrap_or_else(|e| panic!("{e}"));
    };
    // Pair this optional variant with the exact base DXIL. A custom shader
    // dropped into the pack must never pick up an unrelated guard.
    let binning = "6d7fe7745ab9c6d8";
    let base = std::fs::read(root.join(format!("{binning}.compute.dxil"))).expect("ray binning DXIL");
    let key = blake3::hash(&base).to_hex();
    compile_variant(
        &compiler,
        "",
        binning,
        &root.join("ray-binning-guard").join(&key[..16]),
        &["JAXE_RAY_BINNING_GUARD=1"],
    );
    for hash in include_str!("../../shaders/replace/volume-work.txt").lines() {
        let base = std::fs::read(root.join(format!("{hash}.compute.dxil")))
            .expect("water volume base DXIL");
        let key = blake3::hash(&base).to_hex();
        compile_variant(
            &compiler,
            "",
            hash,
            &root.join("volume-work").join(&key[..16]),
            &["JAXE_VOLUME_WORK=1"],
        );
    }
    // Keep miss variants separate and tied to the exact bundled base. Their
    // resource interfaces deliberately omit the native .views sidecars.
    for hash in include_str!("../../shaders/replace/polaris-compute.txt").lines() {
        let base = std::fs::read(root.join(format!("{hash}.compute.dxil")))
            .expect("Polaris base DXIL");
        let key = blake3::hash(&base).to_hex();
        compile_variant(
            &compiler,
            "",
            hash,
            &root.join("polaris").join(&key[..16]),
            &["JAXE_POLARIS_NO_RT=1"],
        );
        if include_str!("../../shaders/replace/contact-programs.txt")
            .lines()
            .any(|id| id == hash)
        {
            for (tier, name) in [(1, "low"), (2, "medium"), (3, "high")] {
                compile_variant(
                    &compiler,
                    "",
                    hash,
                    &root.join("contact").join(name).join(&key[..16]),
                    &["JAXE_POLARIS_NO_RT=1", &format!("JAXE_CONTACT_TIER={tier}")],
                );
            }
        }
    }
    let temporal = "34fb51b8a0312e82";
    let motion = "JAXE_MOTION_DENOISE=1";
    let shade = "JAXE_SHADE_DENOISE=1";
    let clear = "JAXE_GI_HALF_CLEAR=1";
    // Keep every opt-in variant paired with the exact temporal program
    // selected by the normal pack, denoiser and irradiance guard.
    let borg = |source: &str, dir: &Path, flags: &[&str]| {
        let bytes = std::fs::read(dir.join(format!("{temporal}.compute.dxil")))
            .expect("temporal base DXIL");
        let digest = blake3::hash(&bytes).to_hex();
        let mut flags = flags.to_vec();
        flags.push("JAXE_BORG_FIX=1");
        compile_variant(&compiler, source, temporal, &dir.join("borg-fix").join(&digest[..16]), &flags);
    };
    borg("fast-cs", &root.join("fast-cs"), &[]);
    let history = |dir: &Path, flags: &[&str]| {
        compile_variant(&compiler, "lighting-history", temporal, dir, flags);
        borg("lighting-history", dir, flags);
    };
    for (name, flags) in [
        ("motion-denoise", &[motion][..]),
        ("spatial-denoise", &[shade][..]),
        ("hybrid-denoise", &[motion, shade][..]),
    ] {
        let folder = root.join(name);
        compile_variant(&compiler, "fast-cs", temporal, &folder.join("fast"), flags);
        borg("fast-cs", &folder.join("fast"), flags);
        let mut flags = flags.to_vec();
        flags.push(clear);
        history(&folder, &flags);
        flags.extend(["JAXE_LIGHTING_STATS=1", "JAXE_IRRADIANCE_GUARD=1"]);
        history(&folder.join("stability"), &flags);
    }
    let build = |dxc: &Path, folder: &str, hash: &str, variant: &str, flags: &[&str]| {
        compile_variant(dxc, folder, hash, &out.join(variant), flags);
    };
    for hash in [
        "4e816e1ef600ddcf",
        "559d9f0184e15fe3",
        "b1eb5db361c10621",
        "c07823591d4c66c0",
    ] {
        build(&shadow_compiler, "", hash, "", &[]);
    }
    for hash in ["f22a76fcb967ee59", "f607780aa8e502d0"] {
        build(&compiler, "", hash, "", &["precise="]);
    }
    // Pair each optional guard with the actual DXIL of its own pack.
    // Preserve the base's precision policy and explicit binning opt-out.
    for (folder, flags) in [
        ("ray-limit", &["RDNA4_RAY_LIMIT=1"][..]),
        ("ray-binning-limit", &["RDNA4_RAY_LIMIT=1", "JAXE_RAY_BINNING_GUARD=1"][..]),
    ] {
        compile_variant(&compiler, "", binning, &root.join(folder).join(&key[..16]), flags);
    }
    let probe = "f22a76fcb967ee59";
    for (pack, relaxed) in [(root, false), (out.as_path(), true)] {
        let base = std::fs::read(pack.join(format!("{probe}.compute.dxil"))).expect("probe DXIL");
        let digest = blake3::hash(&base).to_hex();
        for (folder, finite, limit) in [
            ("probe-finite", true, false),
            ("probe-limit", false, true),
            ("probe-finite-limit", true, true),
        ] {
            let mut flags = Vec::new();
            if relaxed { flags.push("precise="); }
            if finite { flags.push("RDNA4_PROBE_FINITE=1"); }
            if limit { flags.push("RDNA4_RAY_LIMIT=1"); }
            compile_variant(&compiler, "", probe, &pack.join(folder).join(&digest[..16]), &flags);
        }
    }
    // compile() adds JAXE_FIXED_PARITY for finalgather-static.
    for hash in ["2dc364df5d3278b8", "940c2635dc1312f4"] {
        build(
            &compiler,
            "finalgather",
            hash,
            "finalgather-static",
            &["JAXE_GI_CLEAR=1", "JAXE_AGE_GUARD=1", "JAXE_GI_HALF_CLEAR=1"],
        );
        // Match only the two shipped fixed-parity layouts. A user-supplied
        // replacement or an instrumented capture must keep its own program.
        for pack in [root.join("fast-cs"), out.join("finalgather-static")] {
            let base = std::fs::read(pack.join(format!("{hash}.compute.dxil")))
                .expect("base final gather DXIL");
            let key = blake3::hash(&base).to_hex();
            let mut flags = vec![
                "JAXE_FIXED_PARITY=1",
                "JAXE_GI_CLEAR=1",
                "JAXE_AGE_GUARD=1",
                "JAXE_GI_HALF_CLEAR=1",
            ];
            let dest = pack.join("gather-single").join(&key[..16]);
            if pack.ends_with("fast-cs") {
                compile_variant(&compiler, "fast-cs", hash, &dest, &["JAXE_GATHER_SINGLE=1"]);
            } else {
                let mut single = flags.clone();
                single.push("JAXE_GATHER_SINGLE=1");
                compile_variant(&compiler, "finalgather", hash, &dest, &single);
            }
            flags.push("JAXE_RT_OFF_INDIRECT=1");
            for folder in ["rt-off-indirect", "rt-off-world"] {
                if folder == "rt-off-world" {
                    flags.push("JAXE_WORLD_LIGHTING=1");
                }
                compile_variant(&compiler, "finalgather", hash, &pack.join(folder).join(&key[..16]), &flags);
            }
        }
    }
    build(&compiler, "lighting-history", "f0c91b4d2578f5bf", "lighting-history", &[clear]);
    history(&out.join("lighting-history"), &[clear]);
    history(
        &out.join("lighting-history/stability"),
        &[clear, "JAXE_LIGHTING_STATS=1", "JAXE_IRRADIANCE_GUARD=1"],
    );
    // Match each diagnostic program to the actual compiled base. Custom packs
    // and older engines keep the original counter layout.
    let reads = |base: &Path, folder: &str, hash: &str, mut flags: Vec<&str>| {
        let bytes = std::fs::read(base.join(format!("{hash}.compute.dxil")))
            .expect("base for texture read counters");
        let digest = blake3::hash(&bytes).to_hex();
        let dest = base.join("texture-reads").join(&digest[..16]);
        flags.extend(["JAXE_LIGHTING_STATS=1", "JAXE_TEXTURE_READS=1"]);
        compile_variant(&compiler, folder, hash, &dest, &flags);
    };
    for hash in ["2dc364df5d3278b8", "940c2635dc1312f4"] {
        reads(&root.join("finalgather"), "finalgather", hash, vec![]);
        reads(&root.join("finalgather-static"), "finalgather", hash, vec!["JAXE_FIXED_PARITY=1"]);
        reads(&out.join("finalgather-static"), "finalgather", hash,
            vec!["JAXE_FIXED_PARITY=1", "JAXE_GI_CLEAR=1", "JAXE_AGE_GUARD=1", clear]);
    }
    reads(&out.join("lighting-history"), "lighting-history", temporal, vec![clear]);
    if changed {
        std::fs::write(stamp_path, compilers).expect("record Radeon shader compilers");
    }
}

fn replacements_in(sources: &Path, out: &Path) {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let shaders = repo.join("shaders");
    let include_dir = shaders.join("replace");
    let (sources, out) = (sources.to_path_buf(), out.to_path_buf());
    println!("cargo:rerun-if-changed={}", shaders.display());
    println!("cargo:rerun-if-changed={}", out.display());
    println!("cargo:rerun-if-env-changed=DXC");
    let Ok(entries) = std::fs::read_dir(&sources) else {
        return;
    };
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    let mut include = None;
    newest_include(&shaders, &mut include);
    let mut compiler: Option<PathBuf> = None;
    let mut failed: Vec<String> = Vec::new();
    for path in &files {
        let (Some(name), Some(kind)) = (
            path.file_stem().and_then(|s| s.to_str()),
            path.extension().and_then(|e| e.to_str()),
        ) else {
            continue;
        };
        if !matches!(kind, "hlsl" | "views" | "interface") {
            continue;
        }
        let Some(profile) = profile(name) else {
            failed.push(format!(
                "{}: not named <16 hex digits>.<compute|pixel|vertex|mesh>.{kind}",
                path.display()
            ));
            continue;
        };
        let from = modified(path);
        if kind != "hlsl" {
            let to = out.join(format!("{name}.{kind}"));
            if modified(&to) < from
                && let Err(e) = std::fs::copy(path, &to)
            {
                failed.push(format!("{}: {e}", to.display()));
            }
            continue;
        }
        let variants: &[(&str, &str)] = match name {
            "b58eb3ca6ee46427.compute" | "3592426e3e9142d8.compute" => {
                &[("gather-verify", "JAXE_VERIFY_GATHER")]
            }
            "7c649c422f6208e4.pixel" => &[
                ("soft-bloom", "JAXE_SOFT_BLOOM"),
                ("focused", "JAXE_FOCUSED_FLARES"),
            ],
            _ => &[],
        };
        for &(folder, define) in variants {
            let dir = out.join(folder);
            std::fs::create_dir_all(&dir).expect("create shader variant directory");
            let variant = dir.join(format!("{name}.dxil"));
            if !modified(&variant).is_some_and(|made| Some(made) >= from && Some(made) >= include)
                && let Err(e) = compile(
                    compiler.get_or_insert_with(dxc),
                    &include_dir,
                    path,
                    &variant,
                    profile,
                    &[define],
                )
            {
                failed.push(e);
            }
        }
        let to = out.join(format!("{name}.dxil"));
        if modified(&to).is_some_and(|made| Some(made) >= from && Some(made) >= include)
            && atlas_current(path, &to)
        {
            continue;
        }
        if let Err(e) = compile(
            compiler.get_or_insert_with(dxc),
            &include_dir,
            path,
            &to,
            profile,
            &[],
        ) {
            failed.push(e);
        }
    }
    assert!(
        failed.is_empty(),
        "replacement shaders:\n{}",
        failed.join("\n")
    );
}
