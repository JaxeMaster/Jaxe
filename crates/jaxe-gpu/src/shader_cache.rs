//! Translated shaders kept on disk (decision 0003): under the configured
//! cache folder, keyed by the container's content, by the translator
//! that translated it (the BLAKE3 of its sources and settings, [`build`]),
//! and by the rules by hash that apply to the container's program
//! (`jaxe_shader::emit::rules_for`), so a changed translator never serves
//! an old translation, one that did not change keeps its translations
//! through a rebuild, and a rule by hash edited, added or removed translates
//! again only the programs it applies to. Entries go through
//! `jaxe-pipeline`'s content-addressed cache, which writes them
//! atomically; an entry that does not read back is translated again.
//!
//! The entry is our own encoding of [`HostShader`]: a field added to it
//! must be added to `encode` and `decode` too (entries of older builds
//! are ignored anyway).

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use jaxe_pipeline::{Cache, Converter};
use jaxe_shader::emit::{HostShader, StaticSampler, UserData};
use jaxe_shader::resource::RootIndexedView;
use jaxe_shader::{HwStage, RootType};

mod packed;
mod dxc;
pub use packed::pack_shaders;

/// Enable snapshot reads and first-run writes for play and offline preparation.
pub fn packing_enabled() -> bool {
    crate::perf_flags::packed_shaders()
}

static PACK: OnceLock<Option<packed::Pack>> = OnceLock::new();
static AUDITED: AtomicU64 = AtomicU64::new(0);
static MISMATCH: AtomicU64 = AtomicU64::new(0);

fn audit() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_SHADER_AUDIT").as_deref() == Ok("1"))
}

pub fn audit_result() -> anyhow::Result<()> {
    if audit() {
        let n = AUDITED.load(Ordering::Relaxed);
        let bad = MISMATCH.load(Ordering::Relaxed);
        println!("Compared {n} cached translations, {bad} mismatches");
        anyhow::ensure!(
            n > 0 && bad == 0,
            "translation audit failed or no cache hits"
        );
    }
    Ok(())
}

static CACHE: OnceLock<Cache> = OnceLock::new();
static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);

/// Keeps translated shaders in `dir` from now on.
pub fn use_shader_cache(dir: PathBuf) {
    match Cache::open(dir.clone()) {
        Ok(cache) => {
            PACK.get_or_init(|| {
                if !packing_enabled() {
                    return None;
                }
                match packed::Pack::try_open(&dir) {
                    Ok(Some(pack)) => Some(pack),
                    Ok(None) => {
                        packed::start(&dir);
                        None
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "shader pack unavailable, using loose entries");
                        None
                    }
                }
            });
            let _ = CACHE.set(cache);
        }
        Err(e) => {
            tracing::warn!(error = %e, "shader cache: cannot be opened, every shader is translated afresh")
        }
    }
}

/// Shaders found in the cache and translated since the start.
pub(crate) fn counts() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

#[derive(Clone, Copy, PartialEq)]
enum Identity {
    Current,
    Unsealed,
    BeforeRoadTest,
}

// The only lib.rs delta between #466 and d04b252 was one entry in
// switches_tests::KEYED_PER_PROGRAM. Check the exact file before undoing
// that test edit for the old lookup. The live road and probe rules still
// participate in each program's key. Never substitute other source edits.
fn before_road_test(source: &str) -> Option<String> {
    if source != include_str!("../../jaxe-shader/src/lib.rs") {
        return None;
    }
    let fnv = source.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    (fnv == 0x17bb_52da_77ec_63de)
        .then(|| source.replacen("        \"JAXE_ROAD_GRADIENTS\",\n", "", 1))
}

#[test]
fn legacy_road_identity_rejects_live_lane_translations() {
    let source = include_str!("../../jaxe-shader/src/lib.rs");
    // d04b252 was eligible for a test-only identity adjustment. The
    // translator now has a new production input. Never refresh the old
    // fingerprint to make migration accept this revision.
    assert!(source.contains("\"JAXE_RX6000_LIVE_LANES\""));
    assert!(before_road_test(source).is_none());
    assert!(before_road_test(&format!("{source} ")).is_none());
}

// Run in a fresh process for each mode, sharing only a disposable cache.
#[test]
#[ignore = "requires D3D12 and a private RX 6000 cache fixture"]
fn live_lane_cache_hit_matches_fresh_translation() {
    use jaxe_shader::emit;
    let input = std::fs::read(std::env::var_os("JAXE_TEST_RX6000_PIXEL").unwrap()).unwrap();
    assert!(matches!(
        &blake3::hash(&input).to_hex()[..16],
        "f1406e86aae17e7e" | "59b1ba494f18c894"
    ));
    // The first limit probe initializes the real adapter. Set the test
    // identity afterwards so that probing cannot silently overwrite it.
    crate::descriptor::host::probe_view_limit();
    emit::set_host_amd(true);
    emit::set_host_rdna(true);
    emit::set_host_rdna2(true);
    emit::set_host_max_wave(64);
    emit::set_host_native_16bit(true);
    let card = std::env::var("JAXE_TEST_RX6000_CARD").unwrap() == "1";
    emit::set_host_rx6000(card);
    use_shader_cache(std::env::var_os("JAXE_TEST_RX6000_CACHE").unwrap().into());
    let shader = host_shader(&input).unwrap();
    let enabled = std::env::var("JAXE_RX6000_LIVE_LANES").unwrap() == "1";
    assert_eq!(emit::guard_pixel_lanes(), enabled && card);
    let hit = std::env::var("JAXE_TEST_RX6000_HIT").unwrap() == "1";
    assert_eq!(counts(), (u64::from(hit), u64::from(!hit)));
    assert_eq!(encode(&shader), encode(&emit::translate(&input).unwrap()));
    assert_eq!(encode(&host_shader(&input).unwrap()), encode(&shader));
    assert_eq!(counts(), (u64::from(hit) + 1, u64::from(!hit)));
}

fn hash_switch_values(
    work: bool,
    hash: &mut blake3::Hasher,
    mut get: impl FnMut(&str) -> Option<std::ffi::OsString>,
) {
    for name in jaxe_shader::SWITCHES {
        // Hash the effective mode so unset and explicit enablement agree.
        // Explicit rollback and speculative preload retain the original key.
        if *name == "JAXE_SHADER_WORK" {
            if work {
                hash.update(b"JAXE_SHADER_WORK=1\0");
            }
            continue;
        }
        hash.update(name.as_bytes());
        hash.update(b"=");
        if let Some(value) = get(name) {
            hash.update(value.as_encoded_bytes());
        }
        hash.update(&[0]);
    }
}

#[test]
fn cube_bypass_switch_invalidates_shader_cache_key_and_reuses_unchanged() {
    let key_for = |val: Option<&str>| {
        let mut h = blake3::Hasher::new();
        hash_switch_values(false, &mut h, |name| {
            (name == "JAXE_CUBE_BYPASS")
                .then_some(val)
                .flatten()
                .map(std::ffi::OsString::from)
        });
        *h.finalize().as_bytes()
    };
    let unset = key_for(None);
    let unset_again = key_for(None);
    let off = key_for(Some("0"));
    let off_again = key_for(Some("0"));
    let on = key_for(Some("1"));
    assert_eq!(unset, unset_again);
    assert_eq!(off, off_again);
    assert_ne!(unset, off);
    assert_ne!(on, off);
    assert_ne!(unset, on);
}

/// What identifies this translator: the BLAKE3 of its sources
/// (`jaxe_shader::sources`: the rules by hash are not among them, each
/// program's key takes its own, [`cached`]), of the explicit encoding version, of
/// the translation settings it runs with (the loop limit, the view heap's null slot and the
/// end of the title's slots there, the clean-up passes, and every
/// `JAXE_` switch a translation reads, `jaxe_shader::SWITCHES`).
fn build(identity: Identity) -> &'static [u8; 32] {
    let work = jaxe_shader::emit::shader_work();
    // Prewarming can consult both namespaces in the same process, concurrently.
    static BUILD: [[OnceLock<[u8; 32]>; 3]; 2] =
        [const { [const { OnceLock::new() }; 3] }; 2];
    BUILD[usize::from(work)][identity as usize].get_or_init(|| {
        let limit = jaxe_shader::emit::loop_limit();
        if limit != jaxe_shader::emit::DEFAULT_LOOP_LIMIT {
            tracing::info!(
                limit,
                "JAXE_SHADER_LOOP_LIMIT: translated loops stop sooner"
            );
        }
        let mut hash = blake3::Hasher::new();
        for source in jaxe_shader::sources().iter().copied() {
            let prior = (identity == Identity::BeforeRoadTest)
                .then(|| before_road_test(source))
                .flatten();
            let source = prior.as_deref().unwrap_or(source);
            hash.update(&(source.len() as u64).to_le_bytes());
            hash.update(source.as_bytes());
        }
        // Compatibility follows the emitted program, its host and our wire
        // format. Package bumps and changes to cache I/O alone are harmless.
        // Unknown translator edits still invalidate via sources() above.
        if identity != Identity::Current {
            // Frozen identity of the last compatible unsealed format (#466).
            // Preserve all of the current translator, host and per-program checks.
            let source = include_bytes!("../../jaxe-shader/key-sources/37b9d61/shader_cache.rs");
            hash.update(&(source.len() as u64).to_le_bytes());
            hash.update(source);
            hash.update(b"0.1.0");
        } else {
            hash.update(b"jaxe-host-shader-v1");
        }
        hash.update(&limit.to_le_bytes());
        // So are the view heap's null slot (it differs by host GPU) and the
        // null slot that ends the title's slots there (it follows from the
        // host's own regions, `descriptor/host.rs`): a translation cached
        // with another clamp must not be served.
        crate::descriptor::host::probe_view_limit();
        hash.update(&jaxe_shader::emit::view_heap_limit().to_le_bytes());
        hash.update(&jaxe_shader::emit::view_title_limit().to_le_bytes());
        // And whether the host runs waves of 32 (wave64 programs are made
        // for them then) and whether AMD BVH atomic fences are active.
        hash.update(&[
            u8::from(jaxe_shader::emit::host_uses_wave32()),
            u8::from(jaxe_shader::emit::bvh_fences_enabled()),
            u8::from(jaxe_shader::emit::join_edges()),
            u8::from(jaxe_shader::emit::heap_first_lane()),
            u8::from(jaxe_shader::emit::host_is_amd()),
            u8::from(jaxe_shader::emit::host_is_amd_vendor()),
            u8::from(jaxe_shader::emit::separate_texture_size_handles()),
            // Same launcher settings, different selected adapter or Wine.
            u8::from(jaxe_shader::emit::rx6000_live_lanes()),
            u8::from(jaxe_shader::emit::guard_pixel_lanes()),
            u8::from(jaxe_shader::emit::uniform_loads()),
        ]);
        // And the programs whose heap indices are marked non-uniform: their default list
        // depends on the host (RDNA 2), not only on JAXE_HEAP_NONUNIFORM.
        for program in jaxe_shader::emit::heap_nonuniform_programs() {
            hash.update(&program.to_le_bytes());
        }
        // So are the switches a translation reads: without them here a
        // run with a translator switch set is served the translations an
        // earlier run of the same executable cached with the switch unset.
        hash_switch_values(work, &mut hash, |name| std::env::var_os(name));
        // And which clean-up passes ran over the translated code.
        hash.update(&jaxe_shader::emit::shader_opt().to_le_bytes());
        // And which of the host's own float forms the translation used (the
        // card's instructions on RDNA), and whether the UAVs were made globally
        // coherent (an AMD host needs it; a translation made for one host is
        // not used on another).
        hash.update(&[jaxe_shader::emit::host_rdna_float() as u8]);
        hash.update(&[u8::from(jaxe_shader::emit::coherent_views_enabled())]);
        // And the kill form the pixel programs are translated with: the
        // effective value, so a translation made for another host's form is
        // not served to this one.
        if let Some(key) = jaxe_shader::emit::no_live_quads_key() {
            hash.update(key.as_bytes());
        }
        if let Some(key) = jaxe_shader::emit::kills_go_on_key() {
            hash.update(key.as_bytes());
        }
        *hash.finalize().as_bytes()
    })
}

/// The translation of a console shader container, from the cache when
/// there is one.
pub(crate) fn host_shader(container: &[u8]) -> Result<HostShader, String> {
    let sdk = dxc::selected(container);
    let translate = |c: &[u8]| {
        let mut shader = jaxe_shader::emit::translate(c).map_err(|e| e.to_string())?;
        if let Some(sdk) = sdk && shader.stage == HwStage::Cs {
            match sdk.optimize(&shader.dxil) {
                Ok(bytes) => shader.dxil = bytes,
                Err(reason) => tracing::warn!(%reason, "RDNA4 DXC skipped, using original translation"),
            }
        }
        Ok(shader)
    };
    translation(container, "shader.dxil", sdk, translate)
}

/// The quad mask variant of a pixel program's translation
/// (`jaxe_shader::emit::translate_quad_masked`), from the cache when there
/// is one: an entry of its own, beside the program's translation.
pub(crate) fn host_shader_quad_masked(container: &[u8]) -> Result<HostShader, String> {
    let translate =
        |c: &[u8]| jaxe_shader::emit::translate_quad_masked(c).map_err(|e| e.to_string());
    translation(container, "shader-quad-mask.dxil", None, translate)
}

fn translation(
    container: &[u8],
    id: &'static str,
    sdk: Option<&dxc::Sdk>,
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<HostShader, String> {
    match CACHE.get() {
        Some(cache) => cached(
            cache,
            id,
            build(Identity::Current),
            jaxe_shader::emit::host_uses_wave32(),
            jaxe_shader::emit::differs_by_diagnostics(container),
            &dxc::rules(jaxe_shader::emit::rules_for(container), sdk),
            container,
            translate,
        ),
        None => translate(container),
    }
}

/// The cache entry's converter: the build, host wave mode, diagnostics mark,
/// rules and container in ([`KEYED`] bytes before the container), the encoded
/// translation out. `ran` tells a miss from a hit.
struct Translate<F> {
    /// The converter's name: the translation or its quad mask variant.
    id: &'static str,
    translate: F,
    ran: AtomicBool,
}

impl<F: Fn(&[u8]) -> Result<HostShader, String> + Send + Sync> Converter for Translate<F> {
    fn id(&self) -> &'static str {
        self.id
    }
    fn version(&self) -> u32 {
        // Version 1 did not distinguish translations made for 32-lane hosts.
        2
    }
    fn convert(&self, input: &[u8]) -> anyhow::Result<Vec<u8>> {
        static MIGRATE: OnceLock<bool> = OnceLock::new();
        if let Some(cache) = CACHE.get()
            && crate::perf_flags::env_bool(&MIGRATE, "JAXE_SHADER_MIGRATE", "shader migration")
            && &input[..32] == build(Identity::Current)
        {
            let mut legacy = input.to_vec();
            let previous = build(Identity::Unsealed);
            for identity in [Identity::Unsealed, Identity::BeforeRoadTest] {
                let key = build(identity);
                if identity == Identity::BeforeRoadTest && key == previous {
                    continue;
                }
                legacy[..32].copy_from_slice(key);
                let path = cache.path_for(&jaxe_pipeline::CacheKey::new(self, &legacy));
                if let Ok(bytes) = std::fs::read(path)
                    && decode(&bytes).is_some_and(|s| encode(&s) == bytes)
                {
                    crate::work::MIGRATED.fetch_add(1, Ordering::Relaxed);
                    return Ok(seal(
                        jaxe_pipeline::CacheKey::new(self, input).bytes(),
                        &bytes,
                    ));
                }
            }
        }
        self.ran.store(true, Ordering::Relaxed);
        let shader = (self.translate)(&input[KEYED..]).map_err(anyhow::Error::msg)?;
        let _zone = jaxe_tracy::zone!("shader cache: encode");
        Ok(seal(
            jaxe_pipeline::CacheKey::new(self, input).bytes(),
            &encode(&shader),
        ))
    }
}

/// The key's bytes before the container: the build, the host wave mode, the
/// diagnostics mark and the rules.
const KEYED: usize = 32 + 1 + 1 + 32;

/// `diagnostics`: whether this build's translation of the container is one a
/// build without the diagnostics feature does not make
/// (`jaxe_shader::emit::differs_by_diagnostics`). Only those entries are
/// kept apart: every other translation is the same in both builds, which
/// share them. `rules`: the digest of the rules by hash that apply to the
/// container's program (`jaxe_shader::emit::rules_for`).
fn cached(
    cache: &Cache,
    id: &'static str,
    build: &[u8; 32],
    wave32: bool,
    diagnostics: bool,
    rules: &[u8; 32],
    container: &[u8],
    translate: impl Fn(&[u8]) -> Result<HostShader, String> + Send + Sync,
) -> Result<HostShader, String> {
    let input = [
        &build[..],
        &[u8::from(wave32)],
        &[u8::from(diagnostics) | (jaxe_shader::emit::compatibility() << 1)],
        &rules[..],
        container,
    ]
    .concat();
    debug_assert_eq!(input.len(), KEYED + container.len());
    let converter = Translate {
        id,
        translate,
        ran: AtomicBool::new(false),
    };
    let key = jaxe_pipeline::CacheKey::new(&converter, &input);
    let load = |entry: &[u8]| -> Option<HostShader> {
        let body = checked(key.bytes(), entry)?;
        let shader = decode(body)?;
        if audit() && !converter.ran.load(Ordering::Relaxed) {
            AUDITED.fetch_add(1, Ordering::Relaxed);
            if !(converter.translate)(container).is_ok_and(|s| encode(&s) == body) {
                MISMATCH.fetch_add(1, Ordering::Relaxed);
                tracing::error!(key=%key.to_hex(), "shader translation audit mismatch");
                return None;
            }
        }
        Some(shader)
    };
    if let Some(shader) = PACK
        .get()
        .and_then(Option::as_ref)
        .and_then(|p| p.get(key.bytes()))
        .as_deref()
        .and_then(load)
    {
        HITS.fetch_add(1, Ordering::Relaxed);
        crate::work::PACKED_HITS.fetch_add(1, Ordering::Relaxed);
        return Ok(shader);
    }
    let path = cache.path_for(&key);
    {
        let _zone = jaxe_tracy::zone!("shader cache: read");
        if let Ok(bytes) = std::fs::read(&path)
            && let Some(shader) = load(&bytes)
        {
            packed::remember(key.bytes(), &bytes);
            HITS.fetch_add(1, Ordering::Relaxed);
            return Ok(shader);
        }
    }
    // A write error must never poison Shader::translated for the rest of play.
    // Keep the converted bytes until both the renderer and the cache have them.
    let bytes = converter.convert(&input).map_err(|e| format!("{e:#}"))?;
    let Some(shader) = load(&bytes) else {
        MISSES.fetch_add(1, Ordering::Relaxed);
        return (converter.translate)(container);
    };
    if let Err(error) = cache.store(&key, &bytes) {
        static WARNING: std::sync::Once = std::sync::Once::new();
        WARNING.call_once(|| {
            tracing::warn!(%error, "shader cache: could not save a translation, using it in memory");
        });
    }
    packed::remember(key.bytes(), &bytes);
    let counter = if converter.ran.load(Ordering::Relaxed) {
        &MISSES
    } else {
        &HITS
    };
    counter.fetch_add(1, Ordering::Relaxed);
    Ok(shader)
}

#[test]
fn failed_cache_write_keeps_the_shader_and_propagates_real_translation_errors() {
    let dir = std::env::temp_dir().join(format!("jaxe-cache-write-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let cache = Cache::open(&dir).unwrap();
    // The store was available at startup but the path can no longer be created.
    std::fs::remove_dir(&dir).unwrap();
    std::fs::write(&dir, b"occupied").unwrap();
    let translate = |input: &[u8]| {
        if input.is_empty() {
            return Err("invalid shader".to_owned());
        }
        Ok(HostShader {
            stage: HwStage::Cs,
            dxil: input.to_vec(),
            user_data: vec![],
            samplers: vec![],
            static_samplers: vec![],
            root_cbvs: vec![1],
            root_srvs: vec![],
            root_uavs: vec![],
            root_indexed_views: vec![],
            half_views: vec![],
            half_accesses: 0,
            lds_meetings: [0; 2],
            constant_reads: vec![],
            mesh_emu: None,
            slot_views: vec![],
        })
    };
    let read = |input: &[u8]| {
        cached(&cache, "test", &[0; 32], false, false, &[0; 32], input, translate)
    };
    let expected = translate(b"code").unwrap();
    assert_eq!(read(b"code").unwrap(), expected);
    assert!(read(b"").unwrap_err().contains("invalid shader"));
    std::fs::remove_file(&dir).unwrap();
    assert_eq!(read(b"code").unwrap(), expected);
    let shard = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let path = std::fs::read_dir(shard).unwrap().next().unwrap().unwrap().path();
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"truncated").unwrap();
    assert_eq!(read(b"code").unwrap(), expected);
    assert_eq!(std::fs::read(path).unwrap(), good);
    std::fs::remove_dir_all(dir).unwrap();
}

fn seal(key: &[u8; 32], bytes: &[u8]) -> Vec<u8> {
    let digest = blake3::keyed_hash(key, bytes);
    [&digest.as_bytes()[..], bytes].concat()
}

fn checked<'a>(key: &[u8; 32], entry: &'a [u8]) -> Option<&'a [u8]> {
    let (digest, bytes) = entry.split_at_checked(32)?;
    (blake3::keyed_hash(key, bytes).as_bytes() == digest).then_some(bytes)
}

const MAGIC: &[u8; 4] = b"VSH1";
const STAGES: [HwStage; 8] = [
    HwStage::Ls,
    HwStage::Hs,
    HwStage::Es,
    HwStage::Gs,
    HwStage::Vs,
    HwStage::Ps,
    HwStage::Ms,
    HwStage::Cs,
];

fn root_code(r: RootType) -> u32 {
    match r {
        RootType::Constants => 0,
        RootType::Descriptor => 1,
        RootType::Table => 2,
        RootType::ImmediateSampler => 3,
        RootType::ResourceHeap => 4,
        RootType::SamplerHeap => 5,
        RootType::Other(x) => 6 + x,
    }
}

fn root_type(code: u32) -> RootType {
    match code {
        0 => RootType::Constants,
        1 => RootType::Descriptor,
        2 => RootType::Table,
        3 => RootType::ImmediateSampler,
        4 => RootType::ResourceHeap,
        5 => RootType::SamplerHeap,
        x => RootType::Other(x - 6),
    }
}

/// Little-endian words and length-prefixed lists.
fn encode(s: &HostShader) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let word = |out: &mut Vec<u8>, v: u32| out.extend(v.to_le_bytes());
    let stage = STAGES.iter().position(|&x| x == s.stage).unwrap_or(0) as u32;
    word(&mut out, stage);
    word(&mut out, s.dxil.len() as u32);
    out.extend(&s.dxil);
    word(&mut out, s.user_data.len() as u32);
    for u in &s.user_data {
        for v in [u.index, u32::from(u.slot), root_code(u.root), u.dword] {
            word(&mut out, v);
        }
    }
    word(&mut out, s.samplers.len() as u32);
    for sampler in &s.samplers {
        for &v in sampler {
            word(&mut out, v);
        }
    }
    word(&mut out, s.static_samplers.len() as u32);
    for t in &s.static_samplers {
        let [u, v, w] = t.address;
        let words = [
            t.filter,
            u,
            v,
            w,
            t.mip_lod_bias.to_bits(),
            t.max_anisotropy,
            t.comparison,
            t.border,
            t.min_lod.to_bits(),
            t.max_lod.to_bits(),
        ];
        for v in words {
            word(&mut out, v);
        }
    }
    for slots in [&s.root_cbvs, &s.root_srvs, &s.root_uavs] {
        word(&mut out, slots.len() as u32);
        out.extend(slots);
    }
    word(&mut out, s.root_indexed_views.len() as u32);
    for view in &s.root_indexed_views {
        for value in [
            u32::from(view.table_slot),
            u32::from(view.constant_slot),
            view.constant_dword,
            view.byte_offset,
            u32::from(view.shift),
        ] {
            word(&mut out, value);
        }
    }
    word(&mut out, s.half_views.len() as u32);
    for &(slot, dword) in &s.half_views {
        word(&mut out, u32::from(slot));
        word(&mut out, dword);
    }
    word(&mut out, s.half_accesses);
    for n in s.lds_meetings {
        word(&mut out, n);
    }
    word(&mut out, s.constant_reads.len() as u32);
    for &(slot, dword, end, computed) in &s.constant_reads {
        for value in [u32::from(slot), dword, end, computed] {
            word(&mut out, value);
        }
    }
    word(&mut out, s.slot_views.len() as u32);
    for &(slot, entry) in &s.slot_views {
        word(&mut out, u32::from(slot));
        word(&mut out, entry);
    }
    match &s.mesh_emu {
        None => {}
        Some(m) => {
            word(&mut out, 1);
            for v in [
                m.threads,
                m.max_vertices,
                m.max_primitives,
                m.vertex_dwords,
                m.prim_dwords,
                u32::from(m.reads_group_id),
            ] {
                word(&mut out, v);
            }
            for list in [&m.vertex_outputs, &m.prim_outputs] {
                word(&mut out, list.len() as u32);
                for o in list {
                    let nb = o.name.as_bytes();
                    word(&mut out, nb.len() as u32);
                    out.extend(nb);
                    for v in [
                        o.index,
                        u32::from(o.kind),
                        u32::from(o.comp),
                        u32::from(o.interp),
                        o.row.unwrap_or(u32::MAX),
                        u32::from(o.col),
                        u32::from(o.cols),
                        o.dword_offset,
                    ] {
                        word(&mut out, v);
                    }
                }
            }
        }
    }
    out
}

fn decode(bytes: &[u8]) -> Option<HostShader> {
    struct Reader<'a>(&'a [u8]);
    impl<'a> Reader<'a> {
        fn take(&mut self, n: usize) -> Option<&'a [u8]> {
            let (head, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(head)
        }
        fn word(&mut self) -> Option<u32> {
            Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
        }
        fn list(&mut self) -> Option<Vec<u8>> {
            let n = self.word()? as usize;
            Some(self.take(n)?.to_vec())
        }
    }
    let mut r = Reader(bytes);
    if r.take(4)? != MAGIC {
        return None;
    }
    let stage = *STAGES.get(r.word()? as usize)?;
    let dxil = r.list()?;
    let n = r.word()? as usize;
    let mut user_data = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        user_data.push(UserData {
            index: r.word()?,
            slot: u8::try_from(r.word()?).ok()?,
            root: root_type(r.word()?),
            dword: r.word()?,
        });
    }
    let n = r.word()? as usize;
    let mut samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        samplers.push([r.word()?, r.word()?, r.word()?, r.word()?]);
    }
    let n = r.word()? as usize;
    let mut static_samplers = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        static_samplers.push(StaticSampler {
            filter: r.word()?,
            address: [r.word()?, r.word()?, r.word()?],
            mip_lod_bias: f32::from_bits(r.word()?),
            max_anisotropy: r.word()?,
            comparison: r.word()?,
            border: r.word()?,
            min_lod: f32::from_bits(r.word()?),
            max_lod: f32::from_bits(r.word()?),
        });
    }
    let root_cbvs = r.list()?;
    let root_srvs = r.list()?;
    let root_uavs = r.list()?;
    let n = r.word()? as usize;
    let mut root_indexed_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        root_indexed_views.push(RootIndexedView {
            table_slot: u8::try_from(r.word()?).ok()?,
            constant_slot: u8::try_from(r.word()?).ok()?,
            constant_dword: r.word()?,
            byte_offset: r.word()?,
            shift: u8::try_from(r.word()?).ok().filter(|&s| s < 32)?,
        });
    }
    let n = r.word()? as usize;
    let mut half_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        half_views.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    let half_accesses = r.word()?;
    let lds_meetings = [r.word()?, r.word()?];
    let n = r.word()? as usize;
    let mut constant_reads = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        constant_reads.push((
            u8::try_from(r.word()?).ok()?,
            r.word()?,
            r.word()?,
            r.word()?,
        ));
    }
    let n = r.word()? as usize;
    let mut slot_views = Vec::with_capacity(n.min(256));
    for _ in 0..n {
        slot_views.push((u8::try_from(r.word()?).ok()?, r.word()?));
    }
    use jaxe_shader::emit::{MeshEmu, MeshOutput};
    let mesh_emu = if r.0.is_empty() {
        None
    } else {
        match r.word()? {
            1 => {
                let threads = r.word()?;
                let max_vertices = r.word()?;
                let max_primitives = r.word()?;
                let vertex_dwords = r.word()?;
                let prim_dwords = r.word()?;
                let reads_group_id = r.word()? != 0;
                let decode_outputs = |r: &mut Reader<'_>| -> Option<Vec<MeshOutput>> {
                    let n = r.word()? as usize;
                    let mut out = Vec::with_capacity(n.min(64));
                    for _ in 0..n {
                        let name_len = r.word()? as usize;
                        let name = std::str::from_utf8(r.take(name_len)?).ok()?.to_string();
                        let index = r.word()?;
                        let kind = u8::try_from(r.word()?).ok()?;
                        let comp = u8::try_from(r.word()?).ok()?;
                        let interp = u8::try_from(r.word()?).ok()?;
                        let row_raw = r.word()?;
                        let row = (row_raw != u32::MAX).then_some(row_raw);
                        let col = u8::try_from(r.word()?).ok()?;
                        let cols = u8::try_from(r.word()?).ok()?;
                        let dword_offset = r.word()?;
                        out.push(MeshOutput {
                            name,
                            index,
                            kind,
                            comp,
                            interp,
                            row,
                            col,
                            cols,
                            dword_offset,
                        });
                    }
                    Some(out)
                };
                let vertex_outputs = decode_outputs(&mut r)?;
                let prim_outputs = decode_outputs(&mut r)?;
                Some(MeshEmu {
                    threads,
                    max_vertices,
                    max_primitives,
                    vertex_dwords,
                    prim_dwords,
                    reads_group_id,
                    vertex_outputs,
                    prim_outputs,
                })
            }
            _ => return None,
        }
    };
    r.0.is_empty().then_some(HostShader {
        mesh_emu,
        stage,
        dxil,
        user_data,
        samplers,
        static_samplers,
        root_cbvs,
        root_srvs,
        root_uavs,
        root_indexed_views,
        half_views,
        half_accesses,
        lds_meetings,
        constant_reads,
        slot_views,
    })
}

pub(crate) fn archive_entry(key: &str, bytes: &[u8]) -> bool {
    let Ok(key) = blake3::Hash::from_hex(key) else {
        return false;
    };
    checked(key.as_bytes(), bytes)
        .and_then(decode)
        .is_some_and(|shader| shader.dxil.starts_with(b"DXBC"))
}
