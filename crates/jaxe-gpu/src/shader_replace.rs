//! Our own compiled shaders in place of the translator's output, chosen by
//! the title program's hash (the binding contract: `shaders/replace/README.md`).
//!
//! An explicit `JAXE_SHADER_REPLACE` folder takes precedence. Automatic
//! discovery tries the selected installed pack first, then usable bundled
//! shaders next to the executable. Cargo builds also look in
//! `target/shader-replace` for both native and target-specific profiles.
//! `jaxe run` and `translate` stop at their start, with the folders
//! they looked for, when none is found or it cannot be read ([`open`]):
//! the programs the layer runs are those with their replacements.
//!
//! The folder holds `<hash>.<stage>.dxil`: the 16 hex digits the layer
//! prints for a program, and `vertex`, `pixel`, `compute` or `mesh`. Only
//! the code is replaced: the translation still runs (or comes from the
//! shader cache, which therefore never holds a replacement) and its
//! [`HostShader`] is kept, its `dxil` swapped for the file's bytes. So a
//! replacement binds a subset of what the translation binds; that is
//! checked against the container's `PSV0` at the program's first use.
//!
//! The folder is read once per process, at [`open`]; every file is checked
//! then and a file that is not a usable container is refused with one
//! line. A refused file, or a replacement whose bindings the host does not
//! declare, leaves the translation in place.
//!
//! Beside a container, `<hash>.<stage>.views` declares the structure views
//! the replacement traces with ray queries ([`View`]): what the translation
//! of a program in `sites::TABLE` declares when its walk is substituted, for
//! a program whose walk is not. [`apply`] adds them to the translation's
//! interface. A view declared with `positions` also has its top level's
//! instance array and the pool of the triangles' positions (`crate::rt`) and
//! the counters (`u252`) bound, for the replacement's position reads. A
//! `heap` line says the replacement also traces structures it picks from the
//! view heap by index, which the layer shows in their slots (`crate::rt`
//! "heap slots").
//!
//! A program that does not translate has no interface to take. Its
//! replacement comes with `<hash>.<stage>.interface` ([`Interface`]): the
//! interface is made from the console's layout and that file
//! ([`without_translation`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use jaxe_shader::emit::sites::{RTAS_VIEWS, SLOT_RT_COUNTS, SLOT_RTAS, USER_RTAS, is_rtas_slot};
use jaxe_shader::emit::{
    HostShader, ROOT_CBV_SPACE, SAMPLER_SPACE, SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES,
    StaticSampler, USER_DATA_SPACE, USER_GROUP_BASE, UserData,
};
use jaxe_shader::{
    Container, DxilProgram, FourCC, HwStage, NativeProgram, ResourceType, RootType, ShaderKind,
};

/// The stages a replacement can be for, as the layer names them.
const STAGES: [(&str, ShaderKind); 4] = [
    ("vertex", ShaderKind::Vertex),
    ("pixel", ShaderKind::Pixel),
    ("compute", ShaderKind::Compute),
    ("mesh", ShaderKind::Mesh),
];

/// The layer's name of a translated program's stage.
pub fn stage_name(stage: HwStage) -> Option<&'static str> {
    match stage {
        HwStage::Vs => Some("vertex"),
        HwStage::Ps => Some("pixel"),
        HwStage::Cs => Some("compute"),
        HwStage::Ms => Some("mesh"),
        _ => None,
    }
}

/// A resource bound by register, as `PSV0` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Binding {
    /// PSV resource type: 1 sampler, 2 CBV, 3 to 5 SRV (typed, raw,
    /// structured), 6 to 9 UAV (the same, and structured with a counter).
    kind: u32,
    space: u32,
    lower: u32,
    upper: u32,
    /// Whether the resource is a `RaytracingAccelerationStructure` (DXIL
    /// resource kind 16, in the records of `PSV0` version 1 and later; a raw
    /// SRV by its type).
    structure: bool,
}

/// DXIL's resource kind of a `RaytracingAccelerationStructure`.
const KIND_STRUCTURE: u32 = 16;

/// A structure view a replacement declares: the host top level bound at
/// `t<SLOT_RTAS + k> space1` is the one the title's view names that begins
/// at dword `dword` of the descriptor table at root parameter `slot`, as the
/// translation of a substituted walk declares it (`emit::sites`: root SRV
/// `SLOT_RTAS + k` and a user-data dword of kind `USER_RTAS + k` naming the
/// table and dword, which the shader does not read).
///
/// With `positions` (the word after the dword): also the root UAVs
/// `u<SLOT_INSTANCES + k> space1`, the instance array of that top level,
/// `u<SLOT_POOL> space1`, the pool of the bottom levels' copies of their
/// triangles' positions, and `u<SLOT_RT_COUNTS> space1`, the counters the
/// replacement adds to (`crate::rt::POSITION_COUNTS_AT`), all read only but
/// the counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    k: u8,
    slot: u8,
    dword: u32,
    positions: bool,
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (class, what) = match self.kind {
            4 if self.structure => ('t', "ray-tracing structure"),
            1 => ('s', "sampler"),
            2 => ('b', "constant buffer"),
            3 => ('t', "typed SRV"),
            4 => ('t', "raw SRV"),
            5 => ('t', "structured SRV"),
            6 => ('u', "typed UAV"),
            7 => ('u', "raw UAV"),
            8 => ('u', "structured UAV"),
            9 => ('u', "structured UAV with a counter"),
            _ => ('?', "resource of unknown type"),
        };
        write!(f, "{what} {class}{}", self.lower)?;
        if self.upper != self.lower {
            write!(f, "..{}", self.upper)?;
        }
        write!(f, " space{}", self.space)
    }
}

/// A usable file of the folder.
struct File {
    volume_work: bool,
    measured: Option<Box<File>>,
    // Loaded on first use of a supported ray pass on Polaris only.
    polaris: OnceLock<Option<Box<File>>>,
    ray_miss: bool,
    allows_wave64: bool,
    // Only the bundled hybrid temporal program opts in to the later light pass.
    final_light: bool,
    instrumented: std::sync::atomic::AtomicBool,
    path: PathBuf,
    /// The container, its digest set if the file's did not match.
    bytes: Vec<u8>,
    /// Whether the file's digest was wrong (zero: compiled without
    /// validation) and was set.
    digest_set: bool,
    bindings: Vec<Binding>,
    /// The structure views its `.views` file declares (none without one).
    views: Vec<View>,
    /// Its `.views` file has a `heap` line: it picks structures from the view heap.
    heap: bool,
    /// Its `.interface` file, for a program that does not translate.
    interface: Option<Interface>,
}

/// The usable files of the folder, or why the folder was not read.
type Files = HashMap<(String, &'static str), File>;
static FOLDER: OnceLock<Result<Files, String>> = OnceLock::new();

/// Programs replaced; files refused (when the folder was read, or at a
/// program's first use); files whose program does not translate.
static REPLACED: AtomicU64 = AtomicU64::new(0);
static REFUSED: AtomicU64 = AtomicU64::new(0);
static UNTRANSLATED: AtomicU64 = AtomicU64::new(0);
/// Programs replaced without a translation (an interface from the layout and the file).
static WITHOUT: AtomicU64 = AtomicU64::new(0);

/// The programs whose replacement in use picks structures from the view heap, by hash.
static HEAP: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// What `<hash>.<stage>.interface` declares, one per line (`#` begins a comment):
/// - `user <index> group-base`: user-data dword `index` is the number of the first thread
///   group in x (`USER_GROUP_BASE`), which a dispatch in parts sets;
/// - `strides`: the root SRV `t<SLOT_STRIDES> space1`, the stride table of the view heap's
///   buffer views, which also has those views made ready for the dispatch;
/// - `sampler <n> <w0> <w1> <w2> <w3> [compare]`: the immediate sampler `s<n> space0`, the
///   console's four sampler words in hex (a comparison sampler with `compare`), `n` from 0
///   without gaps.
///
/// The rest of the interface is the console layout's (see [`without_translation`]).
#[derive(Debug, Clone, Default)]
struct Interface {
    group_base: Option<u32>,
    strides: bool,
    samplers: Vec<([u32; 4], bool)>,
}

pub(crate) const POLARIS_MISSES: &str = include_str!("../../../shaders/replace/polaris-compute.txt");

const CONTACT: &str=include_str!("../../../shaders/replace/contact-programs.txt");

fn quality(rt_off: bool, setting: Option<&str>) -> Option<&'static str> {
    if !rt_off {
        return None;
    }
    match setting.unwrap_or("auto").trim() {
        "low" => Some("low"),
        "auto" | "1" | "medium" => Some("medium"),
        "high" => Some("high"),
        _ => None,
    }
}

pub(crate) fn contact_quality() -> Option<&'static str> {
    static CHOICE: OnceLock<Option<&'static str>> = OnceLock::new();
    *CHOICE.get_or_init(|| {
        quality(
            (jaxe_shader::emit::legacy_gpu() && jaxe_shader::emit::ray_misses())
                || crate::frame_work::ray_setting().is_some_and(|v| v.trim().eq_ignore_ascii_case("off")),
            std::env::var("JAXE_NO_RT_LIGHTING")
                .ok()
                .as_deref()
                .or_else(|| crate::frame_work::screen_tier()),
        )
    })
}

#[test]
fn directional_light_requires_a_permanent_no_rt_session() {
    for mode in ["low", "medium", "high"] {
        assert_eq!(quality(true, Some(mode)), Some(mode));
        assert_eq!(quality(false, Some(mode)), None);
    }
    for default in [None, Some("auto"), Some("1")] {
        assert_eq!(quality(true, default), Some("medium"));
        assert_eq!(quality(false, default), None);
    }
    for disabled in ["off", "0", "invalid"] {
        assert_eq!(quality(true, Some(disabled)), None);
    }
}

pub(crate) fn contact_variant(hash: &str, bytes: &[u8]) -> bool {
    CONTACT.lines().any(|s| s == hash)
        && contact_quality().is_some_and(|tier| {
            file(hash, "compute").is_some_and(|v| {
                v.ray_miss
                    && v.bytes == bytes
                    && v.path
                        .parent()
                        .and_then(Path::parent)
                        .and_then(Path::file_name)
                        .is_some_and(|s| s == tier)
            })
        })
}

fn polaris_miss(base: &File) -> Option<File> {
    miss_at(base, Path::new("polaris"))
}

fn miss_at(base: &File, folder: &Path) -> Option<File> {
    let key = blake3::hash(&base.bytes).to_hex();
    let path = base
        .path
        .parent()?
        .join(folder)
        .join(&key[..16])
        .join(base.path.file_name()?);
    let (_, mut variant) = load(&path).ok()?;
    // A miss can drop bindings, never add a new one. Do not copy native
    // structure declarations, counters or position buffers from the base.
    if base.digest_set || variant.digest_set || !variant.allows_wave64 || reads_positions(&variant)
        || variant.bindings.iter().any(|b| b.structure || !base.bindings.contains(b))
    {
        return None;
    }
    variant.ray_miss = true;
    Some(variant)
}

/// The usable file for program `hash` of `stage`.
// The count, prefix and write passes share packed R32_UINT lists. Never mix
// a partial installation with the ordinary variants. open() may precede DXGI
// selection, so retain the originals until file() knows the active adapter.
const NV_TILES: [&str; 5] = [
    "1b665832ef2a0ca6", "4e9b58cc637d9272", "67353810417f6c19",
    "b8f3f7979d6bbc50", "eae3498e6553afa8",
];

fn nvidia_tiles(dir: &Path) -> Result<Files, String> {
    let mut tiles = Files::new();
    for hash in NV_TILES {
        let path = dir.join("nvidia").join(format!("{hash}.compute.dxil"));
        let ((name, _), file) = load(&path).map_err(|why| format!("{hash}: {why}"))?;
        tiles.insert((name, "nv-compute"), file);
    }
    Ok(tiles)
}

fn selected_file<'a>(pack: &'a Files, hash: &str, stage: &'static str, nv4: bool) -> Option<&'a File> {
    if nv4 && stage == "compute" && NV_TILES.contains(&hash)
        && let Some(file) = pack.get(&(hash.to_owned(), "nv-compute"))
    {
        return Some(file);
    }
    pack.get(&(hash.to_owned(), stage))
}

const INDIRECT_GATHERS: [&str; 2] = ["2dc364df5d3278b8", "940c2635dc1312f4"];

fn indirect_pair(pack: &Files, folder: &str) -> Option<[File; 2]> {
    let [opaque, skin] = INDIRECT_GATHERS.map(|hash| pack.get(&(hash.to_owned(), "compute")));
    let (opaque, skin) = (opaque?, skin?);
    let dir = opaque.path.parent()?;
    if skin.path.parent()? != dir
        || !(dir.ends_with("fast-cs") || dir.ends_with("radeon-lighting/finalgather-static"))
    {
        return None;
    }
    Some([companion(opaque, folder)?, companion(skin, folder)?])
}

// Resolve at the same point as the other adapter-dependent replacements.
// Standby and transient ray misses must never opt a ray-enabled session in.
fn indirect_gather(hash: &str) -> Option<&'static File> {
    use jaxe_shader::emit::{host_is_amd_vendor, view_heap_limit, view_title_limit};
    let index = INDIRECT_GATHERS.iter().position(|&id| id == hash)?;
    if !host_is_amd_vendor() || view_heap_limit() != 999_999 || view_title_limit() != 606_782 {
        return None;
    }
    static PAIR: OnceLock<Option<[File; 2]>> = OnceLock::new();
    let pair = PAIR.get_or_init(|| {
        if !crate::frame_work::ray_setting().is_some_and(|s| s.trim().eq_ignore_ascii_case("off"))
            || std::env::var_os("JAXE_RT_OFF_INDIRECT").is_some_and(|v| v != "1")
        {
            return None;
        }
        // The gather uses its own material and probe inputs. It does not need
        // the optional screen-space pass, an upscaler, or its compute queue.
        static WORLD: OnceLock<bool> = OnceLock::new();
        if crate::perf_flags::automatic(&WORLD, "JAXE_WORLD_LIGHTING") {
            if let Some(pair) = indirect_pair(files(), "rt-off-world") {
                tracing::info!("selected RT-off world sky and aerial scattering for both gathers");
                return Some(pair);
            }
            tracing::warn!("world lighting pair unavailable, trying standard indirect lighting");
        }
        let pair = indirect_pair(files(), "rt-off-indirect");
        if pair.is_some() {
            tracing::info!("selected guarded RT-off indirect light for both final gathers");
        } else {
            tracing::warn!("RT-off indirect light needs a matched pair of bundled gather shaders");
        }
        pair
    });
    pair.as_ref().map(|p| &p[index])
}

fn file(hash: &str, stage: &str) -> Option<&'static File> {
    let stage = STAGES.iter().find(|s| s.0 == stage)?.0;
    let nv4 = jaxe_shader::native::nvidia_4gb()
        && jaxe_shader::emit::view_heap_limit() == 999_999
        && jaxe_shader::emit::view_title_limit() == 606_782;
    let file = selected_file(files(), hash, stage, nv4)?;
    // The Polaris translations already emulate mesh output and ray misses.
    // Gate both apply() and without_translation() before adding any bindings.
    let legacy = crate::barriers::legacy::enabled();
    if stage == "compute" && !legacy && !jaxe_shader::emit::ray_misses()
        && let Some(gather) = indirect_gather(hash)
    {
        return Some(gather);
    }
    // Give RT-off lighting and diagnostic programs first refusal. The
    // loader verifies both digests and binding sets before switching either.
    if stage == "compute" && !legacy && !jaxe_shader::emit::ray_misses()
        && jaxe_core::config::driving().radeon
        && jaxe_shader::emit::rdna4::enabled(jaxe_shader::emit::rdna4::DXC)
        && jaxe_shader::emit::view_heap_limit() == 999_999
        && jaxe_shader::emit::view_title_limit() == 606_782
        && let Some(index) = INDIRECT_GATHERS.iter().position(|&id| id == hash)
    {
        static SINGLE: OnceLock<Option<[File; 2]>> = OnceLock::new();
        if let Some(pair) = SINGLE.get_or_init(|| {
            let pair = indirect_pair(files(), "gather-single")?;
            tracing::info!("Radeon gather: skip zero-weight reflection samples");
            Some(pair)
        }) {
            return Some(&pair[index]);
        }
    }
    if stage == "compute"
        && contact_quality().is_some()
        && POLARIS_MISSES.lines().any(|s| s == hash)
    {
        return legacy_file(hash, stage, file, true);
    }
    if !legacy && !jaxe_shader::emit::ray_misses() {
        return (!(stage == "mesh" && jaxe_shader::emit::emulate_mesh())).then_some(file);
    }
    legacy_file(hash, stage, file, if legacy {
        crate::barriers::legacy::supports_wave32()
    } else {
        !jaxe_shader::emit::polaris()
    })
}

fn legacy_file<'a>(hash: &str, stage: &str, file: &'a File, wave32: bool) -> Option<&'a File> {
    if stage == "mesh"
        || file.heap
        || !file.views.is_empty()
        || file.bindings.iter().any(|b| b.structure)
        || reads_positions(file)
    {
        if stage == "compute" && POLARIS_MISSES.lines().any(|h| h == hash) {
            return file.polaris.get_or_init(|| {
                if let Some(tier)=contact_quality() && CONTACT.lines().any(|id|id==hash) {
                    if let Some(contact)=miss_at(file,&Path::new("contact").join(tier)){
                        tracing::info!(hash,tier,"selected no-RT screen-space lighting");
                        return Some(Box::new(contact));
                    }
                    tracing::warn!(hash,"no compatible contact lighting variant, retaining ordinary miss");
                }
                let variant = polaris_miss(file);
                if variant.is_none() {
                    tracing::warn!(hash, "no matching Polaris miss variant, retaining guarded translation");
                }
                variant.map(Box::new)
            }).as_deref();
        }
        return None;
    }
    // Applying a fixed-width replacement after translation can reintroduce
    // a WaveSize(32) requirement that the selected device cannot satisfy.
    (wave32 || file.allows_wave64).then_some(file)
}

#[test]
#[ignore = "isolated native D3D12 process with the bundled JAXE_SHADER_REPLACE folder"]
fn polaris_keeps_picture_replacement_and_excludes_rt() {
    open().unwrap();
    let host = crate::host::host().unwrap();
    let ray = "b58eb3ca6ee46427";
    let picture = "7c649c422f6208e4";
    assert!(!file(ray, "compute").unwrap().views.is_empty());
    for hash in POLARIS_MISSES.lines() {
        let base = file(hash, "compute").unwrap();
        assert!(!base.allows_wave64, "{hash}");
        let fallback = legacy_file(hash, "compute", base, false).unwrap();
        assert!(fallback.ray_miss && fallback.allows_wave64, "{hash}");
    }
    let (key, fixed) = files().iter().find(|((_, stage), base)| {
        *stage == "compute" && !base.allows_wave64 && base.views.is_empty()
            && !base.heap && !base.bindings.iter().any(|b| b.structure) && !reads_positions(base)
    }).unwrap();
    assert!(legacy_file(&key.0, "compute", fixed, false).is_none());
    assert!(legacy_file(&key.0, "compute", fixed, true).is_some());
    let native = file(picture, "pixel").unwrap();
    crate::barriers::legacy::enable(&host.device);
    assert!(file(ray, "compute").is_none());
    assert!(std::ptr::eq(native, file(picture, "pixel").unwrap()));
}

const RAY_BINNING: &str = "6d7fe7745ab9c6d8";
const RAY_BINNING_DIR: &str = "ray-binning-guard";
static GUARD_BINNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// The 12.22 stops at this dispatch were on Navi 48 and Navi 44 under native D3D12.
fn guard_binning(vendor: u32, device: u32, wine: bool, setting: Option<&str>) -> bool {
    match setting.map(str::trim) {
        Some("0" | "off") => false,
        Some("1" | "on") => true,
        _ => !wine && vendor == 0x1002 && matches!(device, 0x7550 | 0x7590),
    }
}

// open() can run before adapter selection. Offline translation keeps the base shader.
pub(crate) fn set_ray_binning_adapter(vendor: u32, device: u32) {
    let setting = std::env::var("JAXE_RAY_BINNING_GUARD").ok();
    let enabled = guard_binning(vendor, device, jaxe_shader::emit::on_vkd3d(), setting.as_deref());
    GUARD_BINNING.store(enabled, Relaxed);
}

pub(crate) const VOLUME_PROGRAMS: &str = include_str!("../../../shaders/replace/volume-work.txt");

pub(crate) fn reduced_volume(hash: &str, dxil: &[u8]) -> bool {
    VOLUME_PROGRAMS.lines().any(|id| id == hash)
        && file(hash, "compute").is_some_and(|f| f.volume_work && f.bytes == dxil)
}

fn volume_variant(base: &File) -> Option<File> {
    companion(base, "volume-work")
}

fn companion(base: &File, folder: &str) -> Option<File> {
    if base.measured.is_some() {
        return None;
    }
    matched_companion(base, folder)
}

fn matched_companion(base: &File, folder: &str) -> Option<File> {
    if base.digest_set
        || base.interface.is_some()
        || base.heap
        || !base.views.is_empty()
    {
        return None;
    }
    let key = blake3::hash(&base.bytes).to_hex();
    let path = base
        .path
        .parent()?
        .join(folder)
        .join(&key[..16])
        .join(base.path.file_name()?);
    let (_, variant) = load(&path).ok()?;
    (!variant.digest_set
        && variant.bindings == base.bindings
        && variant.allows_wave64 == base.allows_wave64
        && variant.bytes != base.bytes)
        .then_some(variant)
}

#[test]
#[ignore = "requires cargo build -p jaxe and JAXE_TEST_SHADER_PACK pointing to target"]
fn indirect_gathers_need_both_bundled_shaders() {
    let root = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap())
        .join("shader-replace");
    for dir in [root.join("fast-cs"), root.join("radeon-lighting/finalgather-static")] {
        let mut pack = Files::new();
        for hash in INDIRECT_GATHERS {
            assert!(indirect_pair(&pack, "rt-off-indirect").is_none());
            let (key, file) = load(&dir.join(format!("{hash}.compute.dxil"))).unwrap();
            pack.insert(key, file);
        }
        let single = indirect_pair(&pack, "gather-single").expect("matched Radeon gather pair");
        let pair = indirect_pair(&pack, "rt-off-indirect").expect("matched opaque and skin gathers");
        for (hash, variant) in INDIRECT_GATHERS.into_iter().zip(pair) {
            let key = (hash.to_owned(), "compute");
            let tuned = &single[usize::from(hash == INDIRECT_GATHERS[1])];
            assert_eq!(tuned.bindings, pack[&key].bindings);
            assert_ne!(tuned.bytes, pack[&key].bytes);
            assert_eq!(variant.bindings, pack[&key].bindings);
            assert_ne!(variant.bytes, pack[&key].bytes);
            pack.get_mut(&key).unwrap().bytes[20] ^= 1;
            assert!(indirect_pair(&pack, "rt-off-indirect").is_none());
            assert!(indirect_pair(&pack, "gather-single").is_none());
            pack.get_mut(&key).unwrap().bytes[20] ^= 1;
        }
        let key = (INDIRECT_GATHERS[1].to_owned(), "compute");
        pack.get_mut(&key).unwrap().path = root.join("custom.compute.dxil");
        assert!(indirect_pair(&pack, "rt-off-indirect").is_none());
    }
}

#[test]
#[ignore = "requires cargo build -p jaxe and JAXE_TEST_SHADER_PACK pointing to target"]
fn volume_variants_match_only_the_bundled_shader_and_bindings() {
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap()).join("shader-replace");
    let (selected, _) = read(&dir).unwrap();
    for hash in VOLUME_PROGRAMS.lines() {
        let (_, mut base) = load(&dir.join(format!("{hash}.compute.dxil"))).unwrap();
        let variant = volume_variant(&base).unwrap_or_else(|| panic!("missing variant {hash}"));
        assert_ne!(variant.bytes, base.bytes);
        assert_eq!(variant.bindings, base.bindings);
        let file = &selected[&(hash.to_owned(), "compute")];
        let active = crate::gpu_cost::volumes();
        assert_eq!(file.volume_work, active);
        assert_eq!(file.bytes == variant.bytes, active);
        assert_eq!(file.bytes == base.bytes, !active);
        base.bytes[20] ^= 1;
        assert!(volume_variant(&base).is_none());
        base.bytes[20] ^= 1;
        base.bindings.clear();
        assert!(volume_variant(&base).is_none());
    }
}

const PROBE_TRACE: &str = "f22a76fcb967ee59";

fn guard_folder(hash: &str, binning: bool, finite: bool, limit: bool) -> Option<&'static str> {
    match (hash, binning, finite, limit) {
        (RAY_BINNING, true, _, true) => Some("ray-binning-limit"),
        (RAY_BINNING, true, _, false) => Some(RAY_BINNING_DIR),
        (RAY_BINNING, false, _, true) => Some("ray-limit"),
        (PROBE_TRACE, _, true, true) => Some("probe-finite-limit"),
        (PROBE_TRACE, _, true, false) => Some("probe-finite"),
        (PROBE_TRACE, _, false, true) => Some("probe-limit"),
        _ => None,
    }
}

fn ray_variant(base: &File, folder: &str) -> Option<File> {
    let key = blake3::hash(&base.bytes).to_hex();
    let path = base
        .path
        .parent()?
        .join(folder)
        .join(&key[..16])
        .join(base.path.file_name()?);
    let (_, mut guard) = load(&path).ok()?;
    if guard.digest_set || guard.bindings != base.bindings || guard.bytes == base.bytes {
        return None;
    }
    guard.views.clone_from(&base.views);
    guard.heap = base.heap;
    Some(guard)
}

#[test]
fn ray_binning_auto_targets_only_the_reported_native_radeon_devices() {
    for device in [0x7550, 0x7590] {
        assert!(guard_binning(0x1002, device, false, None));
        assert!(guard_binning(0x1002, device, false, Some("auto")));
        assert!(!guard_binning(0x1002, device, false, Some("0")));
        assert!(!guard_binning(0x1002, device, true, None));
        assert!(!guard_binning(0x10de, device, false, None));
    }
    for device in [0, 0x73bf, 0x744c, 0x7500, 0x75ff] {
        assert!(!guard_binning(0x1002, device, false, None));
        assert!(guard_binning(0x1002, device, false, Some("1")));
    }
}

#[test]
#[ignore = "requires cargo build -p jaxe and JAXE_TEST_SHADER_PACK pointing to target"]
fn ray_binning_variant_keeps_all_views_and_requires_matching_base_and_bindings() {
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap()).join("shader-replace");
    let (mut files, _) = read(&dir).unwrap();
    let mut base = files.remove(&(RAY_BINNING.to_owned(), "compute")).unwrap();
    let guard = ray_variant(&base, RAY_BINNING_DIR).unwrap();
    assert_eq!(guard.views.len(), 3);
    assert_eq!(guard.views, base.views);
    assert_eq!(guard.heap, base.heap);
    assert_eq!(guard.bindings, base.bindings);
    assert_ne!(guard.bytes, base.bytes);
    base.bytes[20] ^= 1;
    assert!(ray_variant(&base, RAY_BINNING_DIR).is_none());
    base.bytes[20] ^= 1;
    base.bindings.clear();
    assert!(ray_variant(&base, RAY_BINNING_DIR).is_none());
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_PACK pointing to target"]
fn rdna4_rt_variants_match_each_pack_and_preserve_views() {
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap()).join("shader-replace");
    let (mut files, _) = read(&dir).unwrap();
    for hash in [RAY_BINNING, PROBE_TRACE] {
        let mut base = files.remove(&(hash.to_owned(), "compute")).unwrap();
        for (guard, cap) in [(true, false), (false, true), (true, true)] {
            let folder = guard_folder(hash, guard, guard, cap).unwrap();
            let guard = ray_variant(&base, folder).unwrap_or_else(|| panic!("{folder}"));
            assert_eq!(guard.views, base.views);
            assert_eq!(guard.bindings, base.bindings);
            base.bytes[20] ^= 1;
            assert!(ray_variant(&base, folder).is_none());
            base.bytes[20] ^= 1;
        }
        assert!(guard_folder(hash, false, false, false).is_none());
    }
}

#[test]
#[ignore = "native RDNA4, all trials, JAXE_TEST_SHADER_CACHE, JAXE_SHADER_REPLACE and matching JAXE_DXIL"]
fn rdna4_guarded_replacements_reach_compute_pipelines() {
    use jaxe_shader::emit::{self, host::Host, validator::Validator};
    crate::host::host().unwrap();
    let device = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    open().unwrap();
    let file = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = file.strip_prefix(b"VICPSHD1").unwrap();
    let mut wanted = vec![(RAY_BINNING, "ray-binning-limit"), (PROBE_TRACE, "probe-finite-limit")];
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, next) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = next;
        let digest = blake3::hash(input).to_hex();
        let Some(index) = wanted.iter().position(|&(id, _)| id == &digest[..16]) else {
            continue;
        };
        let (hash, folder) = wanted.remove(index);
        let mut host = emit::translate(input).unwrap();
        let path = apply(hash, "compute", &mut host).unwrap_or_else(|| panic!("{hash}"));
        assert!(path.iter().any(|name| name == folder), "{path:?}");
        validator.validate(&mut host.dxil).unwrap();
        device.compute_pipeline(&host).unwrap();
    }
    assert!(wanted.is_empty(), "missing {wanted:?}");
}

mod updates;
pub use updates::update_pack;

/// Reads the folder, once. Called at the start of `jaxe run` and
/// `translate`, before any program is translated; each stops on the error,
/// which names the folders looked for.
pub fn open() -> Result<(), String> {
    FOLDER
        .get_or_init(|| {
            let (files, lit_atlas) = if let Some(dir) = std::env::var_os("JAXE_SHADER_REPLACE") {
                read(Path::new(&dir))?
            } else {
                let exe = std::env::current_exe().map_err(|e| {
                    format!("no replacement shaders: the executable's folder is not known ({e})")
                })?;
                let at = exe.parent().unwrap_or(Path::new("."));
                read_candidates(&candidates(at))?
            };
            // Both the translated stores and their cache keys must agree with the selected pack.
            jaxe_shader::native::set_lit_shadow_atlas(lit_atlas);
            Ok(files)
        })
        .as_ref()
        .map(|_| ())
        .map_err(Clone::clone)
}

/// The usable files, read by [`open`] at the start.
fn files() -> &'static HashMap<(String, &'static str), File> {
    FOLDER
        .get()
        .and_then(|f| f.as_ref().ok())
        .expect("shader_replace::open succeeded at the start")
}

/// Check the user's installed pack before the bundle, even if the bundled
/// directory is empty. A stray file or a rejected DXIL must not count as a
/// usable bundle. Keep explicit overrides separate from automatic discovery.
fn read_candidates(looked: &[PathBuf]) -> Result<(Files, bool), String> {
    for folder in looked {
        if let Some(dir) = folder.parent().and_then(updates::selected) {
            let before = REFUSED.load(Relaxed);
            match read(&dir) {
                Ok(pack) if !pack.0.is_empty() && REFUSED.load(Relaxed) == before => {
                    tracing::info!("using independently installed shader pack");
                    return Ok(pack);
                }
                _ => tracing::warn!("installed shaders unavailable, trying bundled pack"),
            }
        }
        if folder.is_dir() {
            let pack = read(folder)?;
            if !pack.0.is_empty() {
                return Ok(pack);
            }
        }
    }
    let names: Vec<_> = looked.iter().map(|d| d.display().to_string()).collect();
    Err(format!(
        "no replacement shaders: no usable DXIL in {} (JAXE_SHADER_REPLACE=<folder> names another)",
        names.join(", ")
    ))
}

/// Limit ancestor discovery to Cargo's target/<profile> and
/// target/<triple>/<profile> layouts (build-tree guard by DexterZoo).
fn candidates(at: &Path) -> Vec<PathBuf> {
    let build_tree = at.ancestors().skip(1).take(2).find(|d| {
        d.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("target"))
    });
    [Some(at), build_tree]
        .into_iter()
        .flatten()
        .map(|d| d.join("shader-replace"))
        .collect()
}

// These earlier translations override the current ray-query sites in
// jaxe-shader/src/emit/sites/table.rs. Keep the current translation even
// when an upgrade leaves the old files in the replacement folder.
pub(crate) fn rt_program(hash: &str) -> Option<usize> {
    match hash {
        "0873f80dd84a3c5c" => Some(0),
        "32ed072b9f845048" => Some(1),
        "3592426e3e9142d8" => Some(2),
        "36f04a4ed0ad1d9b" => Some(3),
        "b58eb3ca6ee46427" => Some(4),
        "f22a76fcb967ee59" => Some(5),
        "f607780aa8e502d0" => Some(6),
        _ => None,
    }
}

pub(crate) fn verify_gather() -> bool {
    static VERIFY: OnceLock<bool> = OnceLock::new();
    *VERIFY.get_or_init(|| std::env::var("JAXE_VERIFY_GATHER").as_deref() == Ok("1"))
}

/// `JAXE_RETIRE_RT7=1`: the seven older RT replacements are left out ([`retired_rt_file`]) and the translator's
/// ray-query versions run (PR #97). Off by default: a GPU hang (device hung, 2026-12-16) had all seven from the
/// translator in flight, not yet ruled out as the cause.
fn retire_rt() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_RETIRE_RT7").is_ok_and(|v| matches!(v.trim(), "1" | "on" | "true")))
}

fn retired_rt_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Some((hash, suffix)) = name.split_once('.') else {
        return false;
    };
    matches!(suffix, "compute.dxil" | "compute.views" | "compute.interface")
        && rt_program(hash).is_some()
}

/// Opt-in selection mode for `JAXE_FAST_COMPUTE_SHADERS` (off by default):
/// - unset / `0` / `off` / `false` / `no`: disabled (default replacements unchanged);
/// - `1` / `on` / `true` / `yes` / `all`: load every compute `.dxil` from `<dir>\fast-cs\`,
///   overriding matching base replacements and adding new ones;
/// - comma-separated 16-hex hashes: load only those compute hashes from `<dir>\fast-cs\`
///   for single-shader A/B bisecting without rebuilding.
///
/// Active structured `-O3` / native Wave32 compute replacements ported from victory-bogdy
/// V2.4 (`vb-engine`, GPL-3.0-or-later) and `larp-sousa` (upstream #6164, GPL-3.0-or-later).
#[derive(Debug, Clone, PartialEq, Eq)]
enum FastComputeMode {
    Off,
    All,
    Only(Vec<String>),
}

impl FastComputeMode {
    fn is_on(&self) -> bool {
        !matches!(self, Self::Off)
    }

    fn matches(&self, hash: &str, stage: &str) -> bool {
        if stage != "compute" {
            return false;
        }
        match self {
            Self::Off => false,
            Self::All => true,
            Self::Only(hashes) => hashes.iter().any(|h| h == hash),
        }
    }
}

fn parse_fast_compute_mode(value: Option<&str>) -> FastComputeMode {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return FastComputeMode::Off;
    };
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "0" | "off" | "false" | "no" => FastComputeMode::Off,
        "1" | "on" | "true" | "yes" | "all" => FastComputeMode::All,
        _ => {
            let mut hashes = Vec::new();
            for token in lower.split(',') {
                let h = token.trim();
                if h.len() == 16
                    && h.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    && !hashes.iter().any(|seen| seen == h)
                {
                    hashes.push(h.to_owned());
                }
            }
            if hashes.is_empty() {
                FastComputeMode::Off
            } else {
                FastComputeMode::Only(hashes)
            }
        }
    }
}

fn fast_compute_mode() -> FastComputeMode {
    parse_fast_compute_mode(std::env::var("JAXE_FAST_COMPUTE_SHADERS").ok().as_deref())
}

fn apply_fast_compute_overlay<T>(
    files: &mut HashMap<(String, &'static str), T>,
    mode: &FastComputeMode,
    entries: impl IntoIterator<Item = ((String, &'static str), T)>,
) -> (u64, u64) {
    let mut overridden = 0u64;
    let mut added = 0u64;
    if !mode.is_on() {
        return (0, 0);
    }
    for (k, file) in entries {
        if !mode.matches(&k.0, k.1) {
            continue;
        }
        if files.insert(k, file).is_some() {
            overridden += 1;
        } else {
            added += 1;
        }
    }
    (overridden, added)
}

#[test]
fn retired_rt_files_include_sidecars_only_for_the_compute_stage() {
    for suffix in ["dxil", "views", "interface"] {
        let name = format!("b58eb3ca6ee46427.compute.{suffix}");
        assert!(retired_rt_file(Path::new(&name)));
    }
    assert!(!retired_rt_file(Path::new("b58eb3ca6ee46427.pixel.dxil")));
    assert!(!retired_rt_file(Path::new("3b471c0000000000.compute.dxil")));
}

const FINAL_PICTURE: &str = "7c649c422f6208e4.pixel.dxil";

/// Prefer the selected pack. RX 6000 package 3 predates soft bloom, but ships
/// the same final pass as the main pack for both vignette choices. Only borrow
/// a bloom variant when the selected native programs are byte-identical.
fn bloom_variant(dir: &Path, native: &Path, folder: &str) -> Option<PathBuf> {
    let variant = native.with_file_name(folder).join(FINAL_PICTURE);
    if variant.is_file() {
        return Some(variant);
    }
    if dir.file_name()? != "shader-replace-rx6000" {
        return None;
    }
    let main = dir.with_file_name("shader-replace").join(native.strip_prefix(dir).ok()?);
    let other = main.with_file_name(folder).join(FINAL_PICTURE);
    (other.is_file() && std::fs::read(native).ok()? == std::fs::read(main).ok()?).then_some(other)
}

#[test]
fn rx6000_soft_bloom_requires_matching_native_variant() {
    let root = std::env::temp_dir().join(format!("jaxe-soft-bloom-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let rx = root.join("shader-replace-rx6000");
    for sub in ["", "vignette"] {
        let base = rx.join(sub);
        let main = root.join("shader-replace").join(sub);
        let native = base.join(FINAL_PICTURE);
        let soft = main.join("soft-bloom").join(FINAL_PICTURE);
        std::fs::create_dir_all(soft.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(&soft, b"soft").unwrap();
        std::fs::write(&native, b"native").unwrap();
        std::fs::write(main.join(FINAL_PICTURE), b"different").unwrap();
        assert_eq!(bloom_variant(&rx, &native, "soft-bloom"), None);
        std::fs::write(main.join(FINAL_PICTURE), b"native").unwrap();
        assert_eq!(bloom_variant(&rx, &native, "soft-bloom"), Some(soft));
        let local = base.join("soft-bloom").join(FINAL_PICTURE);
        std::fs::create_dir_all(local.parent().unwrap()).unwrap();
        std::fs::write(&local, b"local").unwrap();
        assert_eq!(bloom_variant(&rx, &native, "soft-bloom"), Some(local));
    }
    std::fs::remove_dir_all(root).unwrap();
}

// BLAKE3 prefixes of the original DXIL in RX 6000 package 3, distinct from
// console program IDs. Leave custom replacements and later packs alone.
fn rx6000_shader_update(dir: &Path, file: &File) -> Option<File> {
    if dir.file_name()? != "shader-replace-rx6000" || file.path.parent()? != dir {
        return None;
    }
    let name = file.path.file_name()?;
    let expected = match name.to_str()? {
        "306e8053bb5c7b83.compute.dxil" => "b5318b7c45b68319",
        "3592426e3e9142d8.compute.dxil" => "2cf46ca1407b8af9",
        "36f04a4ed0ad1d9b.compute.dxil" => "5b6fe596f2d6e89f",
        "3adb6fc86da11a5b.compute.dxil" => "3e6688f6a63452c6",
        "3d121c93c7f9a057.compute.dxil" => "8356460d9713bba4",
        "9ac4b1d124bf5473.compute.dxil" => "fb28e27cb8006715",
        "a1b20bc47e3c9597.compute.dxil" => "f03b22dee333ead1",
        "a74a0746279f960d.compute.dxil" => "f64b501a92bb1cb4",
        "aeb93e0888250bd3.compute.dxil" => "9929b23247928e27",
        "b58eb3ca6ee46427.compute.dxil" => "0cd8f4f568f8506d",
        "be59cd593738e557.compute.dxil" => "1a4d773bf1492c28",
        "f22a76fcb967ee59.compute.dxil" => "079e06490ac0ecc3",
        _ => return None,
    };
    if &blake3::hash(&file.bytes).to_hex()[..16] != expected {
        return None;
    }
    let main = dir.with_file_name("shader-replace").join(name);
    if std::fs::read(file.path.with_extension("views")).ok()?
        != std::fs::read(main.with_extension("views")).ok()?
    {
        return None;
    }
    let (_, updated) = load(&main).ok()?;
    (updated.bindings == file.bindings && updated.bytes != file.bytes).then_some(updated)
}

// All seven programs share the byte layout in shadow_atlas_byte.hlsli. Never
// upgrade just the Full tracer. The last two are denoisers without sidecars.
// Each row gives the title ID, package 3 DXIL BLAKE3 prefix and whether it is a tracer.
const RX6000_SHADOWS: &[(&str, &str, bool)] = &[
    ("002e93a6cc2aa355", "738b4a1cb7204b99", true),
    ("07c93bfb77fecebb", "8e6719f791fe636e", true),
    ("0e64f14fae060d04", "5f224817d7556a14", true),
    ("96ccb14ef981fd85", "6a29c12eb20d504a", true),
    ("dbdbf36298727135", "d2c20ff676acd5c5", true),
    ("b1eb5db361c10621", "0b3ea8f838fd51ab", false),
    ("c07823591d4c66c0", "fa485cd3ac288e2b", false),
];

// Bindings alone cannot distinguish the older packed atlas from a lit byte.
// Check the file actually selected, which can be a Radeon lighting override.
fn lit_shadow_file(hash: &str, file: &File) -> bool {
    let expected = format!("{hash}.compute.dxil {}", blake3::hash(&file.bytes));
    std::fs::read_to_string(file.path.with_extension("lit-v1")).is_ok_and(|s| s == expected)
}

fn rx6000_shadow_set(dir: &Path, files: &mut Files) -> Option<()> {
    let main = dir.with_file_name("shader-replace");
    let mut updates = Vec::with_capacity(RX6000_SHADOWS.len());
    for &(hash, expected, tracer) in RX6000_SHADOWS {
        let key = (hash.to_owned(), "compute");
        let old = files.get(&key)?;
        let name = format!("{hash}.compute.dxil");
        if old.path != dir.join(&name) || &blake3::hash(&old.bytes).to_hex()[..16] != expected {
            return None;
        }
        let path = main.join(name);
        for ext in ["views", "interface"] {
            let rx = old.path.with_extension(ext);
            let standard = path.with_extension(ext);
            if tracer {
                if std::fs::read(rx).ok()? != std::fs::read(standard).ok()? {
                    return None;
                }
            } else if rx.try_exists().ok()? || standard.try_exists().ok()? {
                return None;
            }
        }
        let (_, new) = load(&path).ok()?;
        if old.bindings != new.bindings
            || !lit_shadow_file(hash, &new)
            || old.bytes == new.bytes
            || (tracer && (old.views.is_empty() || old.interface.is_none()))
        {
            return None;
        }
        updates.push((key, new));
    }
    // Keep the validated RX declarations. No file changes until all seven pass.
    for (key, new) in updates {
        let file = files.get_mut(&key).unwrap();
        file.path = new.path;
        file.bytes = new.bytes;
        file.digest_set = new.digest_set;
    }
    Some(())
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_PACK with sibling standard and original RX 6000 package 3 folders"]
fn rx6000_package_3_uses_only_the_ray_and_shadow_fixes_from_the_main_pack() {
    let root = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap());
    let rx = root.join("shader-replace-rx6000");
    let main = root.join("shader-replace");
    // Isolate the original ray and shadow overlays from the temporal filter.
    let (files, lit_atlas) = read_with_filter(&rx, None).unwrap();
    assert!(lit_atlas);
    assert_eq!(files.len(), 86);
    for hash in [
        "002e93a6cc2aa355",
        "07c93bfb77fecebb",
        "0e64f14fae060d04",
        "96ccb14ef981fd85",
        "b1eb5db361c10621",
        "c07823591d4c66c0",
        "dbdbf36298727135",
    ] {
        let file = &files[&(hash.to_owned(), "compute")];
        assert_eq!(file.path, main.join(format!("{hash}.compute.dxil")), "{hash}");
    }
    let mut borrowed = 0;
    for ((hash, stage), file) in &files {
        let name = format!("{hash}.{stage}.dxil");
        if file.path == main.join(&name) {
            assert!(file.bytes != load(&rx.join(&name)).unwrap().1.bytes, "{name}");
            let mut custom = load(&rx.join(&name)).unwrap().1;
            custom.bytes[0] ^= 1;
            assert!(rx6000_shader_update(&rx, &custom).is_none());
            borrowed += 1;
        } else {
            assert_eq!(file.path, rx.join(name));
        }
    }
    assert_eq!(borrowed, 19);
}

#[cfg(windows)]
#[test]
#[ignore = "D3D12, JAXE_TEST_SHADER_CACHE, RX 6000 package 3 in JAXE_SHADER_REPLACE and matching JAXE_DXIL"]
fn local_shadow_tracers_bind_rx6000_updates_and_create_compute_pipelines() {
    use jaxe_shader::emit::{host::Host, validator::Validator};
    use jaxe_shader::{Container, FourCC, HwStage};

    let rx = PathBuf::from(std::env::var_os("JAXE_SHADER_REPLACE").unwrap());
    assert_eq!(rx.file_name().unwrap(), "shader-replace-rx6000");
    let main = rx.with_file_name("shader-replace");
    let cache = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = cache.strip_prefix(b"VICPSHD1").unwrap();
    let device = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    open().unwrap();
    let mut wanted: Vec<_> = RX6000_SHADOWS
        .iter()
        .filter_map(|&(hash, _, tracer)| tracer.then_some(hash))
        .collect();
    assert_eq!(wanted.len(), 5);
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, next) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = next;
        let digest = blake3::hash(input).to_hex();
        let Some(index) = wanted.iter().position(|&id| id == &digest[..16]) else {
            continue;
        };
        // These programs use the original layout and the pack's interface sidecar.
        let hash = wanted.remove(index);
        let container = Container::parse(input).unwrap();
        let part = container.part(FourCC::DXIL).unwrap();
        let programs = jaxe_shader::native_programs(part.data).unwrap();
        let native = programs
            .iter()
            .find(|p| matches!(p.stage, HwStage::Cs))
            .unwrap();
        let mut host = without_translation(hash, "compute", native).unwrap();
        let path = apply(hash, "compute", &mut host).unwrap();
        assert_eq!(path, main.join(format!("{hash}.compute.dxil")));
        assert!(host.dxil == std::fs::read(path).unwrap(), "{hash}");
        validator
            .validate(&mut host.dxil)
            .unwrap_or_else(|e| panic!("{hash}: {e}"));
        device
            .compute_pipeline(&host)
            .unwrap_or_else(|e| panic!("{hash}: {e}"));
        if wanted.is_empty() {
            break;
        }
    }
    assert!(wanted.is_empty(), "missing shadow tracers {wanted:?}");
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_PACK with sibling standard and original RX 6000 package 3 folders"]
fn rx6000_incomplete_or_custom_shadows_keep_the_entire_original_set() {
    let root = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap());
    let temp = std::env::temp_dir().join(format!("jaxe-shadows-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    let rx = temp.join("shader-replace-rx6000");
    let main = temp.join("shader-replace");
    for folder in [&rx, &main] {
        std::fs::create_dir(folder).unwrap();
        let src = root.join(folder.file_name().unwrap());
        for &(hash, _, tracer) in RX6000_SHADOWS {
            if folder == &main {
                let stamp = format!("{hash}.compute.lit-v1");
                std::fs::copy(src.join(&stamp), folder.join(stamp)).unwrap();
            }
            for ext in ["dxil", "views", "interface"] {
                if tracer || ext == "dxil" {
                    let name = format!("{hash}.compute.{ext}");
                    std::fs::copy(src.join(&name), folder.join(name)).unwrap();
                }
            }
        }
    }
    let check_originals = || {
        let (files, lit_atlas) = read(&rx).unwrap();
        assert!(!lit_atlas);
        assert_eq!(files.len(), 7);
        assert!(files.values().all(|f| f.path.parent() == Some(&rx)));
    };
    assert!(read(&rx).unwrap().1);
    assert!(read(&main).unwrap().1);
    // Keep an otherwise valid denoiser and substitute a stale format stamp.
    let stamp = main.join("b1eb5db361c10621.compute.lit-v1");
    let good = std::fs::read(&stamp).unwrap();
    std::fs::write(&stamp, b"old compiler output").unwrap();
    check_originals();
    assert!(read(&main).is_err());
    std::fs::remove_file(&stamp).unwrap();
    check_originals();
    assert!(read(&main).is_err());
    std::fs::write(stamp, good).unwrap();
    // Keep the new stamp and substitute valid, incompatible DXIL.
    let denoiser = main.join("b1eb5db361c10621.compute.dxil");
    let good = std::fs::read(&denoiser).unwrap();
    std::fs::copy(rx.join("c07823591d4c66c0.compute.dxil"), &denoiser).unwrap();
    check_originals();
    assert!(read(&main).is_err());
    std::fs::write(denoiser, good).unwrap();
    assert!(read(&main).unwrap().1);
    // Fail on the last candidate, after validating all five tracers.
    let last = "c07823591d4c66c0.compute.dxil";
    let bytes = std::fs::read(main.join(last)).unwrap();
    std::fs::remove_file(main.join(last)).unwrap();
    check_originals();
    assert!(read(&main).is_err());
    std::fs::write(main.join(last), bytes).unwrap();
    let views = main.join("07c93bfb77fecebb.compute.views");
    let original = std::fs::read(&views).unwrap();
    std::fs::write(&views, b"# different declarations").unwrap();
    check_originals();
    std::fs::write(views, original).unwrap();
    // A valid but different shader in the RX folder belongs to the user.
    std::fs::copy(rx.join("b1eb5db361c10621.compute.dxil"), rx.join(last)).unwrap();
    check_originals();
    std::fs::remove_dir_all(temp).unwrap();
}

// Only replace the temporal pass. Keep the selected variant (including its
// guarded companion) intact on missing files, custom overrides or old packs.
const MOTION_DIR: &str = "motion-denoise";
const SPATIAL_DIR: &str = "spatial-denoise";
const HYBRID_DIR: &str = "hybrid-denoise";
const BORG_DIR: &str = "borg-fix";

static FINAL_LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn final_light_active() -> bool {
    FINAL_LIGHT.load(Relaxed)
}

fn denoise_folder(value: Option<&str>) -> Option<&'static str> {
    match value {
        None | Some("0") => None,
        Some("motion") => Some(MOTION_DIR),
        Some("spatial") => Some(SPATIAL_DIR),
        _ => Some(HYBRID_DIR),
    }
}

fn motion_denoise(dir: &Path, files: &mut Files, guard: bool, mode: &str) -> Result<(), String> {
    let hash = crate::lighting_probe::guard::TEMPORAL;
    let key = (hash.to_owned(), "compute");
    let name = format!("{hash}.compute.dxil");
    let selected = files.get(&key);
    let fast = selected.is_some_and(|f| f.path == dir.join("fast-cs").join(&name));
    if let Some(f) = selected {
        let lighting = dir.join("radeon-lighting").join("lighting-history").join(&name);
        if (!fast && f.path != lighting) || !f.views.is_empty() || f.interface.is_some()
            || f.heap || (f.measured.is_some() && !guard)
        {
            return Err("custom temporal shader or diagnostic counters selected".into());
        }
    }
    let mut folder = dir.join(mode);
    // Package 3 normally translates this pass. Its standard sibling supplies
    // the same bindless interface, without changing any RX ray shaders.
    if dir.file_name().is_some_and(|n| n == "shader-replace-rx6000")
        && selected.is_none() && !folder.exists()
    {
        folder = dir.with_file_name("shader-replace").join(mode);
    }
    if fast && !guard {
        folder.push("fast");
    }
    let (_, mut filter) = load(&folder.join(&name))?;
    filter.final_light = mode == HYBRID_DIR;
    if guard {
        let (_, guarded) = load(&folder.join("stability").join(&name))?;
        filter.measured = Some(Box::new(guarded));
    }
    tracing::info!(hash, guard, mode, file = %filter.path.display(), "motion denoise selected");
    files.insert(key, filter);
    Ok(())
}

#[test]
fn denoise_is_opt_in() {
    assert_eq!(denoise_folder(None), None);
    assert_eq!(denoise_folder(Some("1")), Some(HYBRID_DIR));
    assert_eq!(denoise_folder(Some("motion")), Some(MOTION_DIR));
    assert_eq!(denoise_folder(Some("spatial")), Some(SPATIAL_DIR));
    assert_eq!(denoise_folder(Some("0")), None);
}

#[test]
#[ignore = "requires cargo build -p jaxe and JAXE_TEST_SHADER_PACK pointing to target"]
fn motion_denoise_keeps_the_selected_temporal_path_and_falls_back_atomically() {
    let source = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap())
        .join("shader-replace");
    let temp = std::env::temp_dir().join(format!("jaxe-motion-{}", std::process::id()));
    std::fs::create_dir(&temp).unwrap();
    let dir = temp.join("shader-replace");
    let name = "34fb51b8a0312e82.compute.dxil";
    let key = (crate::lighting_probe::guard::TEMPORAL.to_owned(), "compute");
    let copy = |folder: &str| {
        let path = dir.join(folder).join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(source.join(folder).join(name), &path).unwrap();
        path
    };
    let default = copy(MOTION_DIR);
    let stability = copy("motion-denoise/stability");
    let (enabled, _) = read_with_filter(&dir, Some(MOTION_DIR)).unwrap();
    assert_eq!(enabled[&key].path, default);
    let (disabled, _) = read_with_filter(&dir, denoise_folder(None)).unwrap();
    assert!(!disabled.contains_key(&key));
    let (old, _) = read_with_filter(&dir, denoise_folder(Some("motion"))).unwrap();
    assert_eq!(old[&key].path, default);
    assert!(!old[&key].final_light);
    for mode in [SPATIAL_DIR, HYBRID_DIR] {
        let shader = copy(mode);
        let (active, _) = read_with_filter(&dir, Some(mode)).unwrap();
        assert_eq!(active[&key].path, shader);
        assert_eq!(active[&key].final_light, mode == HYBRID_DIR);
        assert_ne!(active[&key].bytes, old[&key].bytes);
        let mut guarded = Files::new();
        assert!(motion_denoise(&dir, &mut guarded, true, mode).is_err());
        assert!(guarded.is_empty());
        let companion = copy(&format!("{mode}/stability"));
        motion_denoise(&dir, &mut guarded, true, mode).unwrap();
        assert_eq!(guarded[&key].measured.as_ref().unwrap().path, companion);
        assert_eq!(guarded[&key].final_light, mode == HYBRID_DIR);
    }
    std::fs::remove_file(stability).unwrap();

    let fast = copy("motion-denoise/fast");
    let original = copy("fast-cs");
    let base = copy("radeon-lighting/lighting-history");
    let mut files = Files::new();
    motion_denoise(&dir, &mut files, false, MOTION_DIR).unwrap();
    assert_eq!(files[&key].path, default);
    assert_eq!(files[&key].bindings, load(&base).unwrap().1.bindings);

    files.clear();
    let rx = temp.join("shader-replace-rx6000");
    motion_denoise(&rx, &mut files, false, MOTION_DIR).unwrap();
    assert_eq!(files[&key].path, default);

    files.insert(key.clone(), load(&original).unwrap().1);
    motion_denoise(&dir, &mut files, false, MOTION_DIR).unwrap();
    assert_eq!(files[&key].path, fast);
    for mode in [SPATIAL_DIR, HYBRID_DIR] {
        let path = copy(&format!("{mode}/fast"));
        let mut selected = Files::new();
        selected.insert(key.clone(), load(&original).unwrap().1);
        motion_denoise(&dir, &mut selected, false, mode).unwrap();
        assert_eq!(selected[&key].path, path);
        assert_eq!(selected[&key].final_light, mode == HYBRID_DIR);
        assert_eq!(selected[&key].bindings, files[&key].bindings);
        assert_ne!(selected[&key].bytes, files[&key].bytes);
        selected.clear();
        motion_denoise(&rx, &mut selected, false, mode).unwrap();
        assert_eq!(selected[&key].path, dir.join(mode).join(name));
    }
    assert_eq!(files[&key].bindings, load(&original).unwrap().1.bindings);
    assert_ne!(files[&key].bytes, load(&original).unwrap().1.bytes);

    files.insert(key.clone(), load(&base).unwrap().1);
    assert!(motion_denoise(&dir, &mut files, true, MOTION_DIR).is_err());
    assert_eq!(files[&key].path, base);
    let guarded = copy("motion-denoise/stability");
    motion_denoise(&dir, &mut files, true, MOTION_DIR).unwrap();
    assert_eq!(files[&key].path, default);
    assert_eq!(files[&key].measured.as_ref().unwrap().path, guarded);

    let mut custom = load(&base).unwrap().1;
    custom.path = dir.join(name);
    files.insert(key.clone(), custom);
    assert!(motion_denoise(&dir, &mut files, false, MOTION_DIR).is_err());
    assert_eq!(files[&key].path, dir.join(name));

    files.insert(key.clone(), load(&original).unwrap().1);
    std::fs::write(&fast, b"broken").unwrap();
    assert!(motion_denoise(&dir, &mut files, false, MOTION_DIR).is_err());
    assert_eq!(files[&key].path, original);
    std::fs::remove_dir_all(temp).unwrap();
}

#[test]
#[ignore = "requires cargo build -p jaxe and JAXE_TEST_SHADER_PACK pointing to target"]
fn borg_preserves_denoising_and_requires_a_complete_matching_pair() {
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap()).join("shader-replace");
    let key = (crate::lighting_probe::guard::TEMPORAL.to_owned(), "compute");
    let name = format!("{}.compute.dxil", key.0);
    let mut files = Files::new();
    let fast = dir.join("fast-cs").join(&name);
    let only = borg_temporal(&dir, &files).unwrap();
    assert!(only.path.starts_with(dir.join("fast-cs/borg-fix")));
    assert!(files.is_empty());
    for mode in [MOTION_DIR, SPATIAL_DIR, HYBRID_DIR] {
        files.insert(key.clone(), load(&fast).unwrap().1);
        motion_denoise(&dir, &mut files, false, mode).unwrap();
        let filtered = borg_temporal(&dir, &files).unwrap();
        assert!(filtered.path.starts_with(dir.join(mode).join("fast/borg-fix")));
        assert_eq!(filtered.final_light, mode == HYBRID_DIR);
        files.clear();
        motion_denoise(&dir, &mut files, true, mode).unwrap();
        let guarded = borg_temporal(&dir, &files).unwrap();
        assert!(guarded.path.starts_with(dir.join(mode).join("borg-fix")));
        assert_eq!(guarded.final_light, mode == HYBRID_DIR);
        let measured = guarded.measured.unwrap();
        assert!(measured.path.starts_with(dir.join(mode).join("stability/borg-fix")));
        // A missing counter or a changed base must keep the original pair.
        let base = files.get_mut(&key).unwrap();
        base.measured.as_mut().unwrap().path = dir.join("missing").join(&name);
        assert!(borg_temporal(&dir, &files).is_none());
        let base = files.get_mut(&key).unwrap();
        base.measured = None;
        base.bytes[0] ^= 1;
        assert!(borg_temporal(&dir, &files).is_none());
    }
}

// Resolve after denoising and counter selection. Never mix a filtered
// temporal shader with an unfiltered instrumented companion.
fn borg_temporal(dir: &Path, files: &Files) -> Option<File> {
    let key = (crate::lighting_probe::guard::TEMPORAL.to_owned(), "compute");
    let fallback;
    let base = if let Some(selected) = files.get(&key) {
        selected
    } else {
        // A translated profile needs just this pass, not the fast compute pack.
        // RX 6000 package 3 uses the standard pack beside it for temporal filters.
        let mut fast = dir.join("fast-cs");
        if dir.file_name().is_some_and(|n| n == "shader-replace-rx6000") && !fast.exists() {
            fast = dir.with_file_name("shader-replace").join("fast-cs");
        }
        fallback = load(&fast.join(format!("{}.compute.dxil", key.0))).ok()?.1;
        &fallback
    };
    let mut filtered = matched_companion(base, BORG_DIR)?;
    if let Some(counter) = base.measured.as_deref() {
        filtered.measured = Some(Box::new(companion(counter, BORG_DIR)?));
    }
    filtered.final_light = base.final_light;
    Some(filtered)
}

fn read(dir: &Path) -> Result<(Files, bool), String> {
    let setting = std::env::var("JAXE_MOTION_DENOISE").ok();
    let (mut files, lit_atlas) = read_with_filter(dir, denoise_folder(setting.as_deref()))?;
    if std::env::var("JAXE_BORG_FIX").as_deref() == Ok("1") {
        if let Some(variant) = borg_temporal(dir, &files) {
            let hash = crate::lighting_probe::guard::TEMPORAL;
            tracing::info!(hash, file = %variant.path.display(), "JAXE_BORG_FIX: green history filter selected");
            files.insert((hash.to_owned(), "compute"), variant);
        } else {
            tracing::warn!("JAXE_BORG_FIX: no matching temporal variant, keeping existing lighting");
        }
    }
    Ok((files, lit_atlas))
}

fn read_with_filter(dir: &Path, filter: Option<&str>) -> Result<(Files, bool), String> {
    let mut files = HashMap::new();
    let mut refused = 0u64;
    let entries = std::fs::read_dir(dir).map_err(|e| {
        format!(
            "the replacement shaders' folder {} cannot be read: {e}",
            dir.display()
        )
    })?;
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.extension().is_some_and(|ext| ext == "lit-v1"))
        .filter(|p| !(retire_rt() && retired_rt_file(p)))
        .collect();
    // Change only DXIL paths. The root's .views and .interface files
    // must still attach to the same keys, and gather verification stays usable.
    let radeon = std::env::var("JAXE_RADEON_LIGHTING").as_deref() == Ok("1");
    let lighting = if radeon {
        let overlay = dir.join("radeon-lighting");
        for path in &mut paths {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if matches!(
                name,
                "4e816e1ef600ddcf.compute.dxil"
                    | "559d9f0184e15fe3.compute.dxil"
                    | "b1eb5db361c10621.compute.dxil"
                    | "c07823591d4c66c0.compute.dxil"
                    | "f22a76fcb967ee59.compute.dxil"
                    | "f607780aa8e502d0.compute.dxil"
            ) {
                *path = overlay.join(name);
            }
        }
        overlay
    } else {
        dir.to_owned()
    };
    for (flag, hash) in [
        ("JAXE_FINAL_GATHER_0", "2dc364df5d3278b8"),
        ("JAXE_FINAL_GATHER_1", "940c2635dc1312f4"),
    ] {
        if std::env::var(flag).as_deref() == Ok("1") {
            let variant = if std::env::var("JAXE_FIXED_PARITY").as_deref() == Ok("1") {
                "finalgather-static"
            } else {
                "finalgather"
            };
            let root = if variant == "finalgather-static" {
                &lighting
            } else {
                dir
            };
            let path = root.join(variant).join(format!("{hash}.compute.dxil"));
            if path.is_file() {
                tracing::info!(hash, flag, variant, "FinalGather experiment requested");
                paths.push(path);
            } else {
                tracing::warn!(hash, flag, "missing FinalGather test shader");
            }
        }
    }
    for (flag, hash) in [
        ("JAXE_GI_HISTORY", "34fb51b8a0312e82"),
        ("JAXE_GI_NORMALS", "f0c91b4d2578f5bf"),
    ] {
        if std::env::var(flag).as_deref() == Ok("1") {
            let path = lighting.join("lighting-history").join(format!("{hash}.compute.dxil"));
            if path.is_file() {
                paths.push(path);
            } else {
                tracing::warn!(hash, "lighting history shader unavailable");
            }
        }
    }
    paths.sort();
    let (declarations, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
        .into_iter()
        .partition(|p| p.extension().is_some_and(|e| e == "views"));
    let (interfaces, paths): (Vec<PathBuf>, Vec<PathBuf>) = paths
        .into_iter()
        .partition(|p| p.extension().is_some_and(|e| e == "interface"));
    // `JAXE_VIGNETTE=on`: the vignette is off by default (the final pass's replacement draws none); its variant
    // with the title's vignette is in `vignette\` beside it and is read in its place.
    let soft_bloom = std::env::var("JAXE_SOFT_BLOOM").as_deref() == Ok("1");
    let vignette = std::env::var("JAXE_VIGNETTE").is_ok_and(|v| v == "on" || v == "1");
    for path in paths {
        let path = match path.file_name() {
            Some(name)
                if verify_gather()
                    && matches!(
                        name.to_str(),
                        Some("b58eb3ca6ee46427.compute.dxil" | "3592426e3e9142d8.compute.dxil")
                    ) =>
            {
                dir.join("gather-verify").join(name)
            }
            Some(name) if vignette && dir.join("vignette").join(name).is_file() => {
                dir.join("vignette").join(name)
            }
            _ => path,
        };
        // Resolve the vignette first. An older shader pack might lack either
        // variant, in which case retain the base pass for the selected vignette.
        let mut path = path;
        if path.file_name().and_then(|n| n.to_str()) == Some(FINAL_PICTURE) {
            let focused = jaxe_shader::emit::optics::focused();
            if focused || soft_bloom {
                let folder = if focused { "focused" } else { "soft-bloom" };
                if let Some(variant) = bloom_variant(dir, &path, folder) {
                    path = variant;
                } else {
                    tracing::warn!(folder, "bloom variant unavailable, keeping native bloom");
                }
            }
            tracing::info!(file = %path.display(), "selected final picture shader");
        }
        match load(&path) {
            Ok((key, file)) => {
                let file = if let Some(updated) = rx6000_shader_update(dir, &file) {
                    tracing::info!(hash = %key.0, "RX 6000 package 3: using the updated shader");
                    updated
                } else {
                    file
                };
                files.insert(key, file);
            }
            Err(why) => {
                refused += 1;
                tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
            }
        }
    }
    let fast_mode = fast_compute_mode();
    if fast_mode.is_on() {
        let fast_dir = dir.join("fast-cs");
        match std::fs::read_dir(&fast_dir) {
            Ok(fast_entries) => {
                let mut fast_paths: Vec<PathBuf> = fast_entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_file())
                    .collect();
                fast_paths.sort();
                let mut loaded = Vec::new();
                let mut fast_refused = 0u64;
                for path in fast_paths {
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let Some((hash, stage, _)) = key(name, ".dxil") else {
                        continue;
                    };
                    if !fast_mode.matches(&hash, stage) {
                        continue;
                    }
                    match load(&path) {
                        Ok(entry) => loaded.push(entry),
                        Err(why) => {
                            fast_refused += 1;
                            tracing::warn!(
                                file = %path.display(),
                                "fast compute shader replacement refused: {why}; keeping base"
                            );
                        }
                    }
                }
                refused += fast_refused;
                let (overridden, added) = apply_fast_compute_overlay(&mut files, &fast_mode, loaded);
                tracing::info!(
                    folder = %fast_dir.display(),
                    overridden,
                    added,
                    refused = fast_refused,
                    "JAXE_FAST_COMPUTE_SHADERS: fast compute shader replacements loaded"
                );
            }
            Err(e) => {
                tracing::warn!(
                    folder = %fast_dir.display(),
                    error = %e,
                    "JAXE_FAST_COMPUTE_SHADERS: fast-cs folder not found beside shader-replace; using default shaders"
                );
            }
        }
    }
    if jaxe_shader::emit::shader_work() {
        for hash in WORK_KERNELS {
            let path = dir.join("shader-work").join(format!("{hash}.compute.dxil"));
            if path.is_file() {
                match load(&path) {
                    Ok((key, file)) => {
                        // Explicit user replacements take precedence.
                        files.entry(key).or_insert(file);
                    }
                    Err(why) => {
                        refused += 1;
                        tracing::warn!(hash, %why, "shader work kernel refused, retaining translation");
                    }
                }
            }
        }
    }
    for path in declarations {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let declared = key(name, ".views").ok_or_else(|| {
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.views".to_owned()
        });
        let declared = declared.and_then(|(hash, stage, _)| {
            let key = (hash, stage);
            if !files.contains_key(&key) {
                return Err(format!(
                    "a declaration of structure views with no usable {}.{}.dxil beside it",
                    key.0, key.1
                ));
            }
            let views = views(&path);
            match views {
                Ok((views, heap)) => {
                    let file = files.get_mut(&key).expect("checked above");
                    file.views = views;
                    file.heap = heap;
                    Ok(())
                }
                Err(why) => {
                    // The container was written to trace these views: without them it is not used.
                    let name = files
                        .remove(&key)
                        .map(|f| f.path.display().to_string())
                        .unwrap_or_default();
                    Err(format!(
                        "{why}; the replacement {name} beside it is not used"
                    ))
                }
            }
        });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement refused: {why}; the translation is used");
        }
    }
    for path in interfaces {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let declared = key(name, ".interface")
            .ok_or_else(|| {
                "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.interface"
                    .to_owned()
            })
            .and_then(|(hash, stage, _)| {
                let key = (hash, stage);
                if !files.contains_key(&key) {
                    return Err(format!(
                        "an interface with no usable {}.{}.dxil beside it",
                        key.0, key.1
                    ));
                }
                let interface = read_interface(&path)?;
                files.get_mut(&key).expect("checked above").interface = Some(interface);
                Ok(())
            });
        if let Err(why) = declared {
            refused += 1;
            tracing::warn!(file = %path.display(), "shader replacement interface refused: {why}");
        }
    }
    let lit_atlas = if dir.file_name().is_some_and(|s| s == "shader-replace-rx6000") {
        let updated = rx6000_shadow_set(dir, &mut files).is_some();
        tracing::info!(updated, "RX 6000 local shadow atlas selection");
        updated
    } else {
        let mut count = 0;
        for &(hash, _, tracer) in RX6000_SHADOWS {
            if let Some(file) = files.get(&(hash.to_owned(), "compute")) {
                if !lit_shadow_file(hash, file)
                    || (tracer && (file.views.is_empty() || file.interface.is_none()))
                {
                    return Err(format!("incompatible local shadow shader {hash}. Extract the complete shader-replace folder from this release or rebuild it."));
                }
                count += 1;
            }
        }
        // A custom folder with no shadow replacements uses the original encoding.
        if count != 0 && count != RX6000_SHADOWS.len() {
            return Err("incomplete local shadow shaders. Restore the complete shader-replace folder.".to_owned());
        }
        count != 0
    };
    if crate::lighting_probe::stats::configured() || crate::lighting_probe::guard::enabled() {
        for ((hash, stage), file) in &mut files {
            if *stage != "compute" || !crate::lighting_probe::stats::supported(hash) { continue; }
            let Some(folder) = file.path.parent() else {continue};
            let guard = crate::lighting_probe::guard::enabled()
                && hash == crate::lighting_probe::guard::TEMPORAL;
            if !guard && !crate::lighting_probe::stats::configured() { continue; }
            let variant = if guard { "stability" } else { "counters" };
            let digest = blake3::hash(&file.bytes).to_hex();
            let reads = folder.join("texture-reads").join(&digest[..16]).join(format!("{hash}.compute.dxil"));
            let path = if !guard && reads.is_file() {
                reads
            } else {
                folder.join(variant).join(format!("{hash}.compute.dxil"))
            };
            if !path.is_file() {
                if guard { tracing::warn!(hash, "AMD irradiance guard shader missing, using normal shader"); }
                continue;
            }
            match load(&path) {
                Ok((_, mut counter)) => {
                    counter.views.clone_from(&file.views);
                    counter.heap = file.heap;
                    counter.interface.clone_from(&file.interface);
                    file.measured = Some(Box::new(counter));
                }
                Err(why) => tracing::warn!(hash, %why, "lighting counters unavailable, using normal shader"),
            }
        }
    }
    if let Some(mode) = filter {
        let guard = crate::lighting_probe::guard::enabled();
        if let Err(why) = motion_denoise(dir, &mut files, guard, mode) {
            // Old packs still contain the original moving-vehicle filter.
            // Never mix a new shader with another mode's guarded companion.
            if mode == HYBRID_DIR && motion_denoise(dir, &mut files, guard, MOTION_DIR).is_ok() {
                tracing::warn!(%why, "hybrid denoise unavailable, using motion only");
            } else {
                tracing::warn!(%why, mode, "motion denoise unavailable, keeping previous temporal shader");
            }
        }
    }
    if radeon {
        let guarded = files
            .get(&(crate::lighting_probe::guard::TEMPORAL.to_owned(), "compute"))
            .is_some_and(|file| file.measured.is_some());
        tracing::info!(guarded, "Radeon lighting: loaded bundled variants");
    }
    if crate::gpu_cost::volumes() {
        for hash in VOLUME_PROGRAMS.lines() {
            if let Some(base) = files.get_mut(&(hash.to_owned(), "compute")) {
                if let Some(variant) = volume_variant(base) {
                    *base = variant;
                    base.volume_work = true;
                    tracing::info!(hash, "water volume reduction selected");
                } else {
                    tracing::warn!(hash, "no matching volume variant, keeping selected shader");
                }
            }
        }
    }
    if !files.is_empty() && std::env::var("JAXE_NVIDIA_4GB").as_deref() == Ok("1")
        && std::env::var("JAXE_NVIDIA_SHADERS").as_deref() != Ok("0")
    {
        match nvidia_tiles(dir) {
            Ok(tiles) => files.extend(tiles),
            Err(why) => tracing::warn!(%why, "incomplete NVIDIA tile set, keeping shared shaders"),
        }
    }
    REFUSED.fetch_add(refused, Relaxed);
    tracing::info!(
        folder = %dir.display(),
        usable = files.len(),
        with_structure_views = files.values().filter(|f| !f.views.is_empty()).count(),
        with_interface = files.values().filter(|f| f.interface.is_some()).count(),
        refused,
        "shader replacements: folder read"
    );
    Ok((files, lit_atlas))
}

/// The (hash, stage name, stage) a file of the folder is for, by its name:
/// `<16 lower-case hex digits>.<stage><suffix>`.
fn key(name: &str, suffix: &str) -> Option<(String, &'static str, ShaderKind)> {
    name.strip_suffix(suffix)
        .and_then(|stem| stem.split_once('.'))
        .filter(|(hash, _)| {
            hash.len() == 16 && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .and_then(|(hash, stage)| {
            STAGES
                .iter()
                .find(|s| s.0 == stage)
                .map(|s| (hash.to_owned(), s.0, s.1))
        })
}

/// The structure views a `.views` file declares: one per line, `<k> <root
/// parameter> <dword>` (decimal; `#` begins a comment), `k` below
/// `RTAS_VIEWS` and each at most once, the dword a multiple of 8 (a view
/// descriptor is 32 bytes), optionally followed by the word `positions`
/// ([`View`]); and a line `heap` for a replacement that also picks
/// structures from the view heap. Whether it has that line.
fn views(path: &Path) -> Result<(Vec<View>, bool), String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut views: Vec<View> = Vec::new();
    let mut heap = false;
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line == "heap" {
            heap = true;
            continue;
        }
        let bad = |what: &str| {
            format!(
                "line {}: {what} (a line is `<k> <root parameter> <dword>` [positions])",
                n + 1
            )
        };
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let positions = words.len() == 4 && words[3] == "positions";
        if positions {
            words.pop();
        }
        let words: Vec<u32> = words
            .into_iter()
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map_err(|_| bad("not three decimal numbers"))?;
        let &[k, slot, dword] = words.as_slice() else {
            return Err(bad("not three numbers"));
        };
        if k >= u32::from(RTAS_VIEWS) {
            return Err(bad(&format!(
                "structure view {k}: there are {RTAS_VIEWS} (t{SLOT_RTAS}..)"
            )));
        }
        let slot = u8::try_from(slot).map_err(|_| bad(&format!("root parameter {slot}")))?;
        if dword % 8 != 0 {
            return Err(bad(&format!(
                "dword {dword} is not the start of a descriptor (a multiple of 8)"
            )));
        }
        if views.iter().any(|v| u32::from(v.k) == k) {
            return Err(bad(&format!("structure view {k} declared twice")));
        }
        views.push(View {
            k: k as u8,
            slot,
            dword,
            positions,
        });
    }
    if views.is_empty() {
        return Err("it declares no structure view".to_owned());
    }
    Ok((views, heap))
}

/// What an `.interface` file declares ([`Interface`]).
fn read_interface(path: &Path) -> Result<Interface, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("unreadable: {e}"))?;
    let mut f = Interface::default();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |what: &str| format!("line {}: {what}", n + 1);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["user", index, "group-base"] => {
                let index = index
                    .parse()
                    .map_err(|_| bad("not a decimal user-data dword"))?;
                if f.group_base.replace(index).is_some() {
                    return Err(bad("the group base declared twice"));
                }
            }
            ["strides"] => f.strides = true,
            ["sampler", at, w @ ..] if (4..=5).contains(&w.len()) => {
                let at: usize = at
                    .parse()
                    .map_err(|_| bad("not a decimal sampler number"))?;
                if at != f.samplers.len() {
                    return Err(bad(&format!(
                        "sampler {at} where s{} comes next",
                        f.samplers.len()
                    )));
                }
                let compare = match w.get(4) {
                    None => false,
                    Some(&"compare") => true,
                    Some(_) => {
                        return Err(bad("the word after the sampler's four is not `compare`"));
                    }
                };
                let mut words = [0u32; 4];
                for (k, word) in w[..4].iter().enumerate() {
                    words[k] = u32::from_str_radix(word.trim_start_matches("0x"), 16)
                        .map_err(|_| bad("a sampler word that is not hex"))?;
                }
                f.samplers.push((words, compare));
            }
            _ => {
                return Err(bad(
                    "not `user <index> group-base`, `strides` or `sampler <n> <four hex words> [compare]`",
                ));
            }
        }
    }
    Ok(f)
}

/// A file of the folder: its key (hash, stage) and contents, or why it is
/// refused.
fn load(path: &Path) -> Result<((String, &'static str), File), String> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let Some((hash, stage, kind)) = key(name, ".dxil") else {
        return Err(
            "not named <16 lower-case hex digits>.<vertex|pixel|compute|mesh>.dxil (or .views, a declaration)".to_owned()
        );
    };
    let mut bytes = std::fs::read(path).map_err(|e| format!("unreadable: {e}"))?;
    let c = Container::parse(&bytes).map_err(|e| format!("its container does not parse ({e})"))?;
    if c.size != bytes.len() {
        return Err(format!("{} bytes, its container {}", bytes.len(), c.size));
    }
    let part = c
        .part(FourCC::DXIL)
        .ok_or("a container without a DXIL part")?;
    let program =
        DxilProgram::parse(part.data).map_err(|e| format!("its DXIL part does not parse: {e}"))?;
    if program.kind != kind {
        return Err(format!("a {:?} program, named {stage}", program.kind));
    }
    if c.part(FourCC::RTS0).is_some() {
        return Err(
            "it has a root signature of its own (RTS0); the host's is made from the translation"
                .to_owned(),
        );
    }
    let bindings = bindings(&c)?;
    // PSVRuntimeInfo0 starts after its u32 size. Its lane bounds follow
    // the 16-byte stage union, as in jaxe_shader::emit::container.
    let allows_wave64 = c.part(FourCC::PSV0).is_some_and(|p| {
        let Some(info) = p.data.get(..28) else { return false };
        let word = |i| u32::from_le_bytes(info[i..i + 4].try_into().unwrap());
        word(0) >= 24 && word(20) <= 64 && word(24) >= 64
    });
    let digest = jaxe_shader::emit::container_digest(&bytes);
    let digest_set = bytes[4..20] != digest;
    if digest_set {
        bytes[4..20].copy_from_slice(&digest);
    }
    let file = File {
        volume_work: false,
        measured: None,
        polaris: OnceLock::new(),
        ray_miss: false,
        allows_wave64,
        final_light: false,
        instrumented: Default::default(),
        path: path.to_owned(),
        bytes,
        digest_set,
        bindings,
        views: Vec::new(),
        heap: false,
        interface: None,
    };
    Ok(((hash, stage), file))
}

/// The resources a container binds by register (`PSV0`: the runtime
/// info's size and the info, the resource count, the record size, the
/// records, each starting type, space, lower and upper register, from
/// version 1 (24-byte records) then the resource kind and flags).
fn bindings(c: &Container) -> Result<Vec<Binding>, String> {
    let psv = c
        .part(FourCC::PSV0)
        .ok_or("no PSV0 part: its bindings cannot be checked")?
        .data;
    let word = |at: usize| {
        psv.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
            .ok_or_else(|| "a PSV0 part cut short".to_owned())
    };
    let info = word(0)? as usize;
    let count = word(4 + info)? as usize;
    if count == 0 {
        return Ok(Vec::new());
    }
    let stride = word(8 + info)? as usize;
    if stride < 16 {
        return Err(format!("PSV0 resource records of {stride} bytes"));
    }
    (0..count)
        .map(|i| {
            let at = 12 + info + i * stride;
            Ok(Binding {
                kind: word(at)?,
                space: word(at + 4)?,
                lower: word(at + 8)?,
                upper: word(at + 12)?,
                structure: stride >= 24 && word(at + 16)? == KIND_STRUCTURE,
            })
        })
        .collect()
}

/// Whether the host's root signature declares register `register` of
/// binding `b`'s kind for a stage translated as `host`
/// (`pipeline::host::HostPipeline::new`): user data as root constants at
/// `b0 space0`, root views at `b/t/u<root parameter> space1` (SRVs and UAVs
/// are raw views or, the layer's own, root descriptors), immediate samplers
/// at `s<n> space0`. A structure binds only at a host structure's slot
/// (`t<SLOT_RTAS + k>`), and nothing else does.
fn declared(host: &HostShader, b: &Binding, register: u32) -> bool {
    let root = |slots: &[u8]| {
        b.space == ROOT_CBV_SPACE && u8::try_from(register).is_ok_and(|r| slots.contains(&r))
    };
    match b.kind {
        2 => {
            (b.space == USER_DATA_SPACE && register == 0 && host.user_data_dwords() > 0)
                || root(&host.root_cbvs)
        }
        4 => root(&host.root_srvs) && u8::try_from(register).is_ok_and(is_rtas_slot) == b.structure,
        7 => root(&host.root_uavs),
        1 => b.space == SAMPLER_SPACE && (register as usize) < host.static_samplers.len(),
        _ => false,
    }
}

/// What the host declares for a stage translated as `host`, for the log.
fn interface(host: &HostShader) -> String {
    let slots = |s: &[u8]| s.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let user = host
        .user_data
        .iter()
        .map(|u| format!("{}:{}/{:?}/{}", u.index, u.slot, u.root, u.dword))
        .collect::<Vec<_>>()
        .join(" ");
    let (structures, raw): (Vec<u8>, Vec<u8>) =
        host.root_srvs.iter().partition(|&&s| is_rtas_slot(s));
    format!(
        "user data b0 space0 {} dwords [dword:root parameter/type/dword {user}]; root CBVs b space1 [{}]; raw SRVs t \
         space1 [{}]; structures t space1 [{}]; raw UAVs u space1 [{}]; immediate samplers s0..s{} space0",
        host.user_data_dwords(),
        slots(&host.root_cbvs),
        slots(&raw),
        slots(&structures),
        slots(&host.root_uavs),
        host.static_samplers.len() as i64 - 1,
    )
}

/// The declared structure views, for the log: `t<slot>=<root parameter>/<dword>`, and
/// `+positions` for one declared with them.
fn views_text(views: &[View]) -> String {
    if views.is_empty() {
        return "none declared".to_owned();
    }
    let positions = |v: &View| {
        if v.positions {
            format!(
                "+positions(u{},u{})",
                crate::rt::SLOT_INSTANCES + v.k,
                crate::rt::SLOT_POOL
            )
        } else {
            String::new()
        }
    };
    views
        .iter()
        .map(|v| {
            format!(
                "t{}={}/{}{}",
                SLOT_RTAS + v.k,
                v.slot,
                v.dword,
                positions(v)
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a container binds the positions' pool (`u<SLOT_POOL> space1`).
fn reads_positions(file: &File) -> bool {
    file.bindings.iter().any(|b| {
        b.kind == 7
            && b.space == ROOT_CBV_SPACE
            && (b.lower..=b.upper).contains(&u32::from(crate::rt::SLOT_POOL))
    })
}

/// vkd3d-proton's hash of a shader (`vkd3d_shader_hash`, FNV-1 over the
/// bytes): the name of its dumps (`VKD3D_SHADER_DUMP_PATH`).
fn fnv1(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        h.wrapping_mul(0x0000_0100_0000_01b3) ^ u64::from(b)
    })
}

/// `host` with the structure views `views` declared as the translation of a
/// substituted walk declares them (`emit::sites`): root SRV `SLOT_RTAS + k`,
/// and a user-data dword of kind `USER_RTAS + k` naming the view's table and
/// dword, at the first dword after the translation's last (so the root
/// constants, `user_data_dwords`, cover it). A view the translation already
/// declares must be declared at the same place; why not otherwise.
fn with_views(host: &HostShader, views: &[View]) -> Result<HostShader, String> {
    let mut with = host.clone();
    for v in views {
        let root = RootType::Other(USER_RTAS + u32::from(v.k));
        if let Some(u) = host.user_data.iter().find(|u| u.root == root) {
            if (u.slot, u.dword) != (v.slot, v.dword) {
                return Err(format!(
                    "it declares structure view {} at root parameter {} dword {}, the translation at root parameter {} \
                     dword {}",
                    v.k, v.slot, v.dword, u.slot, u.dword
                ));
            }
        } else {
            let index = with
                .user_data
                .iter()
                .map(|u| u.index + 1)
                .max()
                .unwrap_or(0);
            with.user_data.push(UserData {
                index,
                slot: v.slot,
                root,
                dword: v.dword,
            });
        }
        let slot = SLOT_RTAS + v.k;
        if !with.root_srvs.contains(&slot) {
            with.root_srvs.push(slot);
        }
        if v.positions {
            for slot in [
                crate::rt::SLOT_INSTANCES + v.k,
                crate::rt::SLOT_POOL,
                SLOT_RT_COUNTS,
            ] {
                if !with.root_uavs.contains(&slot) {
                    with.root_uavs.push(slot);
                }
            }
        }
    }
    Ok(with)
}

#[cfg(all(test, windows))]
mod work_tests;

const STRAND_SOLVER: &str = "1ea7e2dbf731c8dc";
// Keep shader bin offsets on the normal translation even with an older pack.
// The optimized replacement produced overlapping ray-tracing bins (#196).
const WORK_KERNELS: [&str; 8] = [
    STRAND_SOLVER, "27eda70a9b51b1b7", "2809db6c31de483d",
    "4115dd63f99a09d7", "488b12f581b37bfc", "4a05640ec16718ad",
    "889d32cc4e668148", "fd46520032208bed",
];

pub(crate) fn work_compute(hash: &str) -> bool {
    WORK_KERNELS.contains(&hash)
}

fn work_kernel(path: &Path) -> bool {
    path.parent()
        .and_then(Path::file_name)
        .is_some_and(|p| p == "shader-work")
}

pub(crate) fn packed_solver(hash: &str, applied: Option<&Path>) -> bool {
    hash == STRAND_SOLVER && applied.is_some_and(work_kernel)
}

// Hardcoded user-data offsets in these kernels come from the original translation.
// A changed root layout or heap partition must fall back before applying any code.
fn work_layout(hash: &str, host: &HostShader) -> bool {
    let table = RootType::Table;
    let constant = RootType::Constants;
    let base = RootType::Other(USER_GROUP_BASE);
    let expected: &[(u32, u8, RootType, u32)] = match hash {
        STRAND_SOLVER | "4a05640ec16718ad" | "889d32cc4e668148" => &[
            (4, 0, table, 0),
            (5, 1, constant, 0),
            (8, 1, constant, 3),
            (10, 0, base, 0),
        ],
        "4115dd63f99a09d7" => &[(4, 0, table, 0), (8, 1, constant, 3), (10, 0, base, 0)],
        "2809db6c31de483d" => &[(5, 1, table, 0), (6, 0, base, 0)],
        "27eda70a9b51b1b7" => &[(4, 0, table, 0), (5, 1, table, 0), (6, 0, base, 0)],
        "488b12f581b37bfc" => &[(5, 1, table, 0)],
        "fd46520032208bed" => &[(4, 0, table, 0), (5, 1, table, 0)],
        _ => return false,
    };
    host.stage == HwStage::Cs
        && host.user_data.len() == expected.len()
        && expected.iter().all(|word| {
            host.user_data
                .iter()
                .any(|u| (u.index, u.slot, u.root, u.dword) == *word)
        })
}

/// Puts the replacement for program `hash` of `stage`, if the folder has a
/// usable one, in place of `host`'s code, with the structure views it
/// declares added to the interface. The file's path when it did.
pub fn apply(hash: &str, stage: &str, host: &mut HostShader) -> Option<&'static Path> {
    if host.mesh_emu.is_some() {
        return None;
    }
    let file = file(hash, stage)?;
    if work_kernel(&file.path) && (!jaxe_shader::emit::shader_work()
        || !jaxe_shader::emit::shader_work_adapter()
        || jaxe_shader::emit::view_heap_limit() != 999_999
        || jaxe_shader::emit::view_title_limit() != 606_782
        || !work_layout(hash, host))
    {
        tracing::debug!(hash, "incompatible shader work layout or adapter, keeping translation");
        return None;
    }
    use jaxe_shader::emit::rdna4;
    let binning = GUARD_BINNING.load(Relaxed);
    let file = if stage == "compute" && !file.ray_miss
        && matches!(hash, RAY_BINNING | PROBE_TRACE)
        && let Some(folder) = guard_folder(hash, binning, rdna4::enabled(rdna4::PROBE), rdna4::enabled(rdna4::LIMIT))
    {
        static BIN: OnceLock<Option<File>> = OnceLock::new();
        static PROBE: OnceLock<Option<File>> = OnceLock::new();
        let slot = if hash == RAY_BINNING { &BIN } else { &PROBE };
        slot.get_or_init(|| {
            if let Some(variant) = ray_variant(file, folder) {
                tracing::info!(hash, folder, "selected guarded RT replacement");
                return Some(variant);
            }
            tracing::warn!(hash, folder, "no compatible RT variant, keeping previous policy");
            // An older pack may only carry the original automatic guard.
            if hash == RAY_BINNING && binning && folder != RAY_BINNING_DIR {
                return ray_variant(file, RAY_BINNING_DIR);
            }
            None
        }).as_ref().unwrap_or(file)
    } else {
        file
    };
    // A digest-paired program must retain its base folder's adapter gates.
    let temporal = hash == crate::lighting_probe::guard::TEMPORAL;
    let borg = if temporal {
        file.path.ancestors().nth(2).filter(|p| p.ends_with(BORG_DIR))
    } else {
        None
    };
    if temporal && file.path.ancestors().take(3).any(|p| {
        matches!(p.file_name().and_then(|n| n.to_str()), Some(MOTION_DIR | SPATIAL_DIR | HYBRID_DIR | BORG_DIR))
    })
    {
        use jaxe_shader::emit::{view_heap_limit, view_title_limit};
        if view_heap_limit() != 999999 || view_title_limit() != 606782 {
            tracing::warn!(hash, "temporal filter requires standard descriptor limits, using translation");
            return None;
        }
    }
    if matches!(borg.unwrap_or(&file.path).parent().and_then(Path::file_name).and_then(|s| s.to_str()),
        Some("finalgather" | "finalgather-static" | "lighting-history")) {
        use jaxe_shader::emit::{host_is_amd_vendor, view_heap_limit, view_title_limit};
        if !host_is_amd_vendor() || view_heap_limit() != 999999 || view_title_limit() != 606782 {
            tracing::warn!(hash, "FinalGather requires AMD and standard descriptor limits, using translation");
            return None;
        }
    }
    let original = file;
    let file = if let Some(counter) = file.measured.as_deref() {
        if crate::lighting_probe::stats::ready() {
            counter
        } else {
            tracing::warn!(hash, "AMD lighting: no private counter binding, using normal shader");
            file
        }
    } else { file };
    let mut with = match with_views(host, &file.views) {
        Ok(with) => with,
        Err(why) => {
            REFUSED.fetch_add(1, Relaxed);
            tracing::warn!(
                hash,
                stage,
                file = %file.path.display(),
                "shader replacement refused: {why}; the translation is used"
            );
            return None;
        }
    };
    if file.ray_miss {
        // These are the translation's software walk, which the miss DXIL
        // never uses. The binding check below still rejects any such read.
        with.root_srvs.retain(|&s| s != jaxe_shader::emit::SLOT_MEMORY);
        with.root_uavs.retain(|&s| s != jaxe_shader::emit::SLOT_FAULTS);
    }
    if verify_gather()
        && stage == "compute"
        && matches!(hash, "b58eb3ca6ee46427" | "3592426e3e9142d8")
        && file.bindings.iter().any(|b| {
            b.kind == 7
                && b.space == ROOT_CBV_SPACE
                && b.lower == u32::from(SLOT_RT_COUNTS)
                && b.upper == b.lower
        })
        && !with.root_uavs.contains(&SLOT_RT_COUNTS)
    {
        with.root_uavs.push(SLOT_RT_COUNTS);
    }
    let undeclared = file.bindings.iter().find_map(|b| {
        let unbounded = b.upper < b.lower || b.upper - b.lower >= 256;
        (unbounded || (b.lower..=b.upper).any(|r| !declared(&with, b, r))).then_some(b)
    });
    if let Some(b) = undeclared {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(
            hash,
            stage,
            file = %file.path.display(),
            "shader replacement refused: it binds {b}, which the host does not declare for this program (it \
             declares: {}); the translation is used",
            interface(&with)
        );
        return None;
    }
    if stage == "pixel" && file.path.ends_with(Path::new("focused").join(FINAL_PICTURE))
    {
        // The two table indices occupy xy of the last uint4. Never alias a
        // live root word or enlarge a different replacement's constants.
        if !crate::corona::bind_focus(&mut with.user_data) {
            tracing::warn!(hash, "incompatible focused bloom constants");
            REFUSED.fetch_add(1, Relaxed);
            return None;
        }
    }
    *host = with;
    host.dxil = file.bytes.clone();
    // Selection alone is insufficient. A refused binding must leave the
    // whole feature off. Guarded shaders share the original file's policy.
    if original.final_light {
        FINAL_LIGHT.store(true, Relaxed);
    }
    if !std::ptr::eq(original, file) {
        original.instrumented.store(true, std::sync::atomic::Ordering::Release);
        if crate::lighting_probe::guard::enabled() && hash == crate::lighting_probe::guard::TEMPORAL {
            tracing::info!(hash, "AMD irradiance guard: temporal shader bound");
        }
        tracing::info!(hash, "AMD lighting: using instrumented shader");
    }
    // The replacement's own code says how it reads its views: no place is
    // shown an unsigned twin for it (`crate::halves`).
    host.half_views.clear();
    host.half_accesses = 0;
    // And it takes every entry of its tables as a view's slot alone: none
    // is named by its bytes' place for it
    // (`jaxe_shader::emit::BYTES_IN_HEAP`).
    host.slot_views = host
        .user_data
        .iter()
        .filter(|u| u.root == RootType::Table)
        .map(|u| (u.slot, jaxe_shader::emit::EVERY_ENTRY))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    // (nor are the translation's meetings its)
    host.lds_meetings = [0; 2];
    REPLACED.fetch_add(1, Relaxed);
    if file.heap {
        let mut heap = HEAP.lock().unwrap_or_else(|e| e.into_inner());
        if !heap.iter().any(|h| h == hash) {
            heap.push(hash.to_owned());
        }
    }
    tracing::info!(
        hash,
        stage,
        file = %file.path.display(),
        size = file.bytes.len(),
        blake3 = %&blake3::hash(&file.bytes).to_hex()[..16],
        vkd3d_hash = format_args!("{:016x}", fnv1(&file.bytes)),
        digest = if file.digest_set { "set (the file's did not match)" } else { "kept" },
        structure_views = %views_text(&file.views),
        heap_structures = file.heap,
        positions = if reads_positions(file) { "read" } else { "not read" },
        interface = %interface(host),
        "shader replaced"
    );
    Some(&file.path)
}

/// Program `hash` of `stage` does not translate: said if the folder has a
/// replacement for it, which then is not used.
pub fn untranslated(hash: &str, stage: &str) {
    let Some(file) = file(hash, stage) else {
        return;
    };
    if file.interface.is_some() {
        // Its interface from the layout was refused: said there.
        return;
    }
    UNTRANSLATED.fetch_add(1, Relaxed);
    tracing::warn!(
        hash,
        stage,
        file = %file.path.display(),
        "shader replacement not used: the program does not translate, and its binding interface comes from the \
         translation"
    );
}

/// For program `hash` of `stage`, which does not translate, the interface
/// its replacement's `.interface` file asks for, if the folder has both: what
/// [`apply`] then puts the replacement in. Made from the console layout
/// `native`, as the translation binds the same parameters:
/// - user data for each `Constants` and `Table` parameter: dword `d` of the
///   parameter at index `user_data + d` (a parameter's ranges share it);
/// - the table lists `t<SLOT_TABLES>` when a table holds views;
/// - root descriptors (`Descriptor` parameters) as root views `b`, `t` or
///   `u<root parameter> space1` by the kind the used-resource list gives (a
///   root UAV gets no bias dword: the replacement reads it from its start);
/// - what the file adds ([`Interface`]).
///
/// A program with a spilled user-data table is refused (its parameters'
/// dwords are not where the layout says), as is a layout parameter of another
/// kind.
pub fn without_translation(hash: &str, stage: &str, native: &NativeProgram) -> Option<HostShader> {
    let file = file(hash, stage)?;
    let f = file.interface.as_ref()?;
    let refuse = |why: String| {
        REFUSED.fetch_add(1, Relaxed);
        tracing::warn!(hash, stage, file = %file.path.display(), "shader replacement refused: {why}");
        None
    };
    if jaxe_shader::spill::is_spilled(native) {
        return refuse(
            "the program does not translate and has a spilled user-data table".to_owned(),
        );
    }
    let mut host = HostShader {
        stage: native.stage,
        dxil: Vec::new(),
        user_data: Vec::new(),
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        lds_meetings: [0; 2],
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        mesh_emu: None,
    };
    for p in &native.layout {
        match p.root {
            RootType::Constants | RootType::Table => {
                for dword in 0..p.sgprs.max(1) {
                    let index = u32::from(p.user_data) + dword;
                    if !host.user_data.iter().any(|u| u.index == index) {
                        host.user_data.push(UserData {
                            index,
                            slot: p.slot,
                            root: p.root,
                            dword,
                        });
                    }
                }
            }
            RootType::Descriptor => {
                let kinds: Vec<ResourceType> = native
                    .used
                    .iter()
                    .filter(|u| u.slot == p.slot && u.root == p.root)
                    .map(|u| u.kind)
                    .collect();
                let list = match kinds.first() {
                    Some(ResourceType::Cbv) => &mut host.root_cbvs,
                    Some(ResourceType::Srv) => &mut host.root_srvs,
                    Some(ResourceType::Uav) => &mut host.root_uavs,
                    _ => {
                        return refuse(format!(
                            "root descriptor parameter {} is read as {kinds:?}",
                            p.slot
                        ));
                    }
                };
                if !list.contains(&p.slot) {
                    list.push(p.slot);
                }
            }
            RootType::ImmediateSampler | RootType::ResourceHeap | RootType::SamplerHeap => {}
            RootType::Other(n) => return refuse(format!("a layout parameter of kind {n}")),
        }
    }
    let views_in_tables = native
        .used
        .iter()
        .any(|u| u.root == RootType::Table && !matches!(u.kind, ResourceType::Sampler));
    if views_in_tables {
        host.root_srvs.push(SLOT_TABLES);
    }
    if f.strides {
        host.root_srvs.push(SLOT_STRIDES);
    }
    // The bytes each raw buffer view of the heap begins early by, as the
    // translation binds them for a program that reads views from tables or
    // the heap.
    if views_in_tables || f.strides {
        host.root_srvs.push(SLOT_SHIFTS);
    }
    if let Some(index) = f.group_base {
        if host.user_data.iter().any(|u| u.index == index) {
            return refuse(format!(
                "user-data dword {index} is the layout's and the group base's"
            ));
        }
        host.user_data.push(UserData {
            index,
            slot: 0,
            root: RootType::Other(USER_GROUP_BASE),
            dword: 0,
        });
    }
    for &(words, compare) in &f.samplers {
        let mut s = StaticSampler::from_words(words);
        if compare {
            s.filter |= 0x80;
        }
        host.samplers.push(words);
        host.static_samplers.push(s);
    }
    host.user_data.sort_by_key(|u| u.index);
    WITHOUT.fetch_add(1, Relaxed);
    tracing::debug!(
        hash,
        stage,
        file = %file.path.display(),
        interface = %interface(&host),
        "shader replacement: the program does not translate, the replacement's interface is made from the console \
         layout and its .interface file"
    );
    Some(host)
}

/// Whether the replacement in use for program `hash` picks structures from
/// the view heap (its `.views` file's `heap` line).
pub fn heap_structures(hash: &str) -> bool {
    HEAP.lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .any(|h| h == hash)
}

/// Programs replaced, files refused and files for programs that do not
/// translate (and have no interface of their own), since the start.
pub fn counts() -> [u64; 3] {
    [
        REPLACED.load(Relaxed),
        REFUSED.load(Relaxed),
        UNTRANSLATED.load(Relaxed),
    ]
}

/// The diagnostics report's line.
#[cfg(feature = "diagnostics")]
pub(crate) fn report() {
    let [replaced, refused, untranslated] = counts();
    let without_translation = WITHOUT.load(Relaxed);
    tracing::debug!(
        replaced,
        without_translation,
        refused,
        untranslated,
        "shader replacements since the start: programs replaced, of which without a translation (an interface \
         from the layout), files refused (when the folder was read or at the program's first use), files for \
         programs that do not translate"
    );
}

#[cfg(test)]
mod fast_compute_tests {
    use super::{FastComputeMode, apply_fast_compute_overlay, parse_fast_compute_mode};
    use std::collections::HashMap;

    #[test]
    fn fast_compute_mode_defaults_off_and_parses_all_and_hash_lists() {
        for off in [None, Some(""), Some("0"), Some("off"), Some("FALSE"), Some(" no ")] {
            assert_eq!(parse_fast_compute_mode(off), FastComputeMode::Off);
            assert!(!parse_fast_compute_mode(off).is_on());
        }
        for all in [Some("1"), Some("on"), Some("TRUE"), Some("yes"), Some(" all ")] {
            assert_eq!(parse_fast_compute_mode(all), FastComputeMode::All);
            assert!(parse_fast_compute_mode(all).is_on());
        }
        assert_eq!(
            parse_fast_compute_mode(Some(
                "191ECAED66EEA3B1, 2dc364df5d3278b8, invalid, 191ecaed66eea3b1"
            )),
            FastComputeMode::Only(vec![
                "191ecaed66eea3b1".to_owned(),
                "2dc364df5d3278b8".to_owned(),
            ])
        );
        assert_eq!(
            parse_fast_compute_mode(Some("not-a-hash,1234")),
            FastComputeMode::Off
        );
    }

    #[test]
    fn fast_compute_mode_matches_compute_stage_only() {
        let all = FastComputeMode::All;
        assert!(all.matches("191ecaed66eea3b1", "compute"));
        assert!(!all.matches("191ecaed66eea3b1", "pixel"));
        assert!(!all.matches("191ecaed66eea3b1", "mesh"));

        let only = FastComputeMode::Only(vec!["2dc364df5d3278b8".to_owned()]);
        assert!(only.matches("2dc364df5d3278b8", "compute"));
        assert!(!only.matches("191ecaed66eea3b1", "compute"));
        assert!(!only.matches("2dc364df5d3278b8", "pixel"));
        assert!(!FastComputeMode::Off.matches("2dc364df5d3278b8", "compute"));
    }

    #[test]
    fn apply_fast_compute_overlay_overrides_existing_and_adds_new() {
        let mut base = HashMap::new();
        base.insert(("191ecaed66eea3b1".to_owned(), "compute"), "flat");
        base.insert(("6d7fe7745ab9c6d8".to_owned(), "compute"), "rt");

        // Default Off leaves base completely untouched.
        let (ov_off, add_off) = apply_fast_compute_overlay(
            &mut base,
            &FastComputeMode::Off,
            vec![
                (("191ecaed66eea3b1".to_owned(), "compute"), "structured"),
                (("2dc364df5d3278b8".to_owned(), "compute"), "new_gi"),
            ],
        );
        assert_eq!((ov_off, add_off), (0, 0));
        assert_eq!(base.get(&("191ecaed66eea3b1".to_owned(), "compute")), Some(&"flat"));
        assert!(!base.contains_key(&("2dc364df5d3278b8".to_owned(), "compute")));

        // All mode overrides existing compute entries, adds new compute entries, and ignores non-compute.
        let (ov, add) = apply_fast_compute_overlay(
            &mut base,
            &FastComputeMode::All,
            vec![
                (("191ecaed66eea3b1".to_owned(), "compute"), "structured"),
                (("2dc364df5d3278b8".to_owned(), "compute"), "new_gi"),
                (("43e24028d4a1faef".to_owned(), "pixel"), "ignored_pixel"),
            ],
        );
        assert_eq!((ov, add), (1, 1));
        assert_eq!(
            base.get(&("191ecaed66eea3b1".to_owned(), "compute")),
            Some(&"structured")
        );
        assert_eq!(
            base.get(&("2dc364df5d3278b8".to_owned(), "compute")),
            Some(&"new_gi")
        );
        assert_eq!(base.get(&("6d7fe7745ab9c6d8".to_owned(), "compute")), Some(&"rt"));
        assert!(!base.contains_key(&("43e24028d4a1faef".to_owned(), "pixel")));
    }
}

pub(crate) fn measures_texture_reads(hash: &str) -> bool {
    file(hash, "compute").and_then(|f| f.measured.as_ref())
        .and_then(|c| c.path.parent()?.parent()?.file_name())
        .is_some_and(|s| s == "texture-reads")
}

pub(crate) fn measured(hash: &str) -> bool {
    crate::lighting_probe::stats::ready()
        && file(hash, "compute").is_some_and(|f| f.instrumented.load(std::sync::atomic::Ordering::Acquire))
}

#[test]
#[ignore = "run with the built Radeon pack, both gathers and history counters"]
fn matches_texture_read_companions_to_selected_programs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/shader-replace");
    let (files, _) = read_with_filter(&dir, None).expect("replacement pack");
    for id in ["940c2635dc1312f4", "2dc364df5d3278b8", "34fb51b8a0312e82"] {
        let base = &files[&(id.to_owned(), "compute")];
        let variant = base.measured.as_ref().expect("paired counters");
        let digest = blake3::hash(&base.bytes).to_hex();
        let folder = base.path.parent().unwrap().join("texture-reads").join(&digest[..16]);
        assert_eq!(variant.path.parent(), Some(folder.as_path()));
        assert_ne!(base.bytes, variant.bytes);
    }
}

#[cfg(test)]
mod folder_tests {
    use super::{candidates, read_candidates};
    use std::path::Path;

    #[test]
    fn the_folder_two_up_is_looked_at_in_the_build_tree_only() {
        let built = Path::new(r"C:\src\jaxe\target\x86_64-pc-windows-msvc\release");
        assert_eq!(
            candidates(built),
            [
                built.join("shader-replace"),
                Path::new(r"C:\src\jaxe\target\shader-replace").to_path_buf()
            ]
        );
        let native = Path::new(r"C:\src\jaxe\target\release");
        assert_eq!(
            candidates(native),
            [
                native.join("shader-replace"),
                Path::new(r"C:\src\jaxe\target\shader-replace").to_path_buf()
            ]
        );
        let shipped = Path::new(r"C:\Games\jaxe\old\new\bin");
        assert_eq!(candidates(shipped), [shipped.join("shader-replace")]);
    }

    #[test]
    fn empty_or_unusable_bundles_cannot_silently_disable_replacements() {
        let root = std::env::temp_dir().join(format!("jaxe-replace-{}", std::process::id()));
        let dir = root.join("shader-replace");
        let choices = std::slice::from_ref(&dir);
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&dir).unwrap();
        assert!(read_candidates(choices).is_err());
        std::fs::write(dir.join("readme.txt"), "").unwrap();
        std::fs::write(dir.join("0123456789abcdef.compute.dxil"), "").unwrap();
        let err = read_candidates(choices).err().unwrap();
        assert!(err.contains(&dir.display().to_string()));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[test]
#[ignore = "requires isolated process with bundled shader replacement folder"]
fn no_rt_contact_variants_load_only_with_matching_interfaces() {
    open().unwrap();
    let mut total = 0;
    for hash in CONTACT.lines() {
        let base = files().get(&(hash.to_owned(), "compute")).unwrap();
        let fallback = polaris_miss(base).unwrap();
        for tier in ["low", "medium", "high"] {
            let variant = miss_at(base, &Path::new("contact").join(tier)).unwrap();
            assert!(variant.ray_miss);
            assert_ne!(variant.bytes, fallback.bytes);
            total += 1;
        }
    }
    assert_eq!(total, 12);
}

#[test]
#[ignore = "requires the bundled JAXE_SHADER_REPLACE folder"]
fn contact_defaults_reach_the_bundled_shader_loader() {
    // The RT mode, replacement catalog and shader choice are all process-wide.
    const CASE: &str = "TEST_CONTACT_TIER";
    if let Ok(expected) = std::env::var(CASE) {
        open().unwrap();
        let mut count = 0;
        for hash in CONTACT.lines() {
            let selected = file(hash, "compute").unwrap();
            let enabled = expected != "off";
            assert_eq!(contact_variant(hash, &selected.bytes), enabled);
            if enabled {
                let base = files().get(&(hash.to_owned(), "compute")).unwrap();
                let target = miss_at(base, &Path::new("contact").join(&expected)).unwrap();
                assert_eq!(selected.path, target.path);
                assert!(selected.bytes == target.bytes);
            }
            count += 1;
        }
        assert_eq!(count, 4);
        return;
    }
    for (rt, setting, expected) in [
        ("off", None, "medium"),
        ("off", Some("0"), "off"),
        ("off", Some("high"), "high"),
        ("on", None, "off"),
        ("on", Some("medium"), "off"),
    ] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "shader_replace::contact_defaults_reach_the_bundled_shader_loader",
                "--ignored",
            ])
            .env(CASE, expected)
            .env("JAXE_RT", rt)
            .env_remove("JAXE_NO_RT_LIGHTING");
        if let Some(value) = setting {
            child.env("JAXE_NO_RT_LIGHTING", value);
        }
        assert!(
            child.status().unwrap().success(),
            "RT {rt}, tier {setting:?}"
        );
    }
}

#[test]
#[ignore = "requires JAXE_TEST_SHADER_PACK pointing to the built target directory"]
fn nvidia_tile_pack_is_complete_and_preserves_the_standard_variants() {
    let dir = PathBuf::from(std::env::var_os("JAXE_TEST_SHADER_PACK").unwrap()).join("shader-replace");
    let (mut pack, _) = read(&dir).unwrap();
    let raster = "b8f3f7979d6bbc50";
    let original = selected_file(&pack, raster, "compute", false).unwrap().path.clone();
    assert!(nvidia_tiles(&dir.join("nvidia")).is_err());
    pack.extend(nvidia_tiles(&dir).unwrap());
    for hash in NV_TILES {
        let chosen = selected_file(&pack, hash, "compute", true).unwrap();
        assert_eq!(chosen.path.parent().unwrap(), dir.join("nvidia"));
        assert!(!chosen.bytes.is_empty());
    }
    assert_eq!(selected_file(&pack, raster, "compute", false).unwrap().path, original);
    assert!(selected_file(&pack, raster, "pixel", true).is_none());
}

/// Replay only cached container metadata and create pipelines, without starting the game.
#[test]
#[ignore = "isolated D3D12 test with the built shader pack, DXV and a private shader cache"]
fn nvidia_4gb_cached_programs_reach_the_driver() {
    use crate::ambient::{self, Role};
    use jaxe_shader::emit::{self, host::Host, validator::Validator};
    use jaxe_shader::{Container, FourCC, HwStage, ResourceType, RootType};

    assert_eq!(std::env::var("JAXE_NVIDIA_4GB").as_deref(), Ok("1"));
    let device = Host::new().unwrap();
    let mut validator = Validator::load(Validator::default_path().as_deref()).unwrap();
    open().unwrap();
    emit::set_host_max_wave(32);
    jaxe_shader::native::set_nvidia_4gb(true);
    // Without a verified descriptor layout the shared shader must remain selected.
    assert!(!file("b8f3f7979d6bbc50", "compute").unwrap().path.parent().unwrap().ends_with("nvidia"));
    crate::descriptor::translate_as_host(999_999);
    let data = std::fs::read(std::env::var_os("JAXE_TEST_SHADER_CACHE").unwrap()).unwrap();
    let mut records = data.strip_prefix(b"VICPSHD1").unwrap();
    let mut wanted = NV_TILES.to_vec();
    wanted.extend(ambient::PROGRAMS.iter().map(|p| p.0));
    while let Some((size, rest)) = records.split_first_chunk::<4>() {
        let (input, next) = rest.split_at(u32::from_le_bytes(*size) as usize);
        records = next;
        let digest = blake3::hash(input).to_hex();
        let Some(index) = wanted.iter().position(|&id| id == &digest[..16]) else { continue };
        let hash = wanted.remove(index);
        if let Some(role) = ambient::role(hash) {
            let container = Container::parse(input).unwrap();
            let programs = jaxe_shader::native_programs(container.part(FourCC::DXIL).unwrap().data).unwrap();
            let native = programs.iter().find(|p| matches!(p.stage, HwStage::Cs)).unwrap();
            let uses = |kind, at| native.used.iter().any(|u| {
                u.kind == kind && u.root == RootType::Table && (u.slot, u.table_offset_dwords) == at
            });
            match role {
                Role::Resolve => {
                    assert!(uses(ResourceType::Uav, ambient::LIGHT));
                    assert!(uses(ResourceType::Srv, ambient::DEPTH));
                }
                Role::Radiance => assert!(uses(ResourceType::Uav, ambient::RADIANCE)),
            }
            eprintln!("{role:?} bindings matched");
        } else {
            let mut host = emit::translate(input).unwrap_or_else(|e| panic!("{hash}: {e}"));
            let path = apply(hash, "compute", &mut host).unwrap_or_else(|| panic!("{hash}"));
            assert!(path.parent().unwrap().ends_with("nvidia"));
            validator.validate(&mut host.dxil).unwrap_or_else(|e| panic!("{hash}: {e}"));
            device.compute_pipeline(&host).unwrap_or_else(|e| panic!("{hash}: {e}"));
            eprintln!("{hash} compute pipeline created");
        }
        if wanted.is_empty() { break; }
    }
    assert!(wanted.is_empty(), "missing {wanted:?}");
}
