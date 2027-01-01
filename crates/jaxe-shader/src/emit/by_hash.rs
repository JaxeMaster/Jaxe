//! Rules for single programs, keyed by hash: what the general forms cannot give a program, and
//! what in its console code justifies the exception. The title is never updated, so a program's
//! code never changes and a rule here is for good. A rule belongs here when only that program
//! needs it; what many programs need is a rule of the translation itself.
//!
//! Three kinds of rule, each with the key available where it is consulted:
//!
//! - Replaced code ([`CODE`]): a stretch of the program's GFX10 code is swapped for other
//!   GFX10 code before the program is decoded (a program may have several such stretches),
//!   on a host of 32-lane waves or on every host as the rule says ([`replace_code`],
//!   consulted from [`crate::native::NativeProgram::patched_code`], which every translation
//!   path builds its IR from). What follows – IR, structurisation, lowering – then treats the
//!   program like any other. The key is the length and FNV-1a of the code, the only bytes
//!   that path holds.
//! - Lowering rules ([`Rules`], [`TABLE`]): what the lowering does differently for the
//!   program ([`rules`], entered in `emit` for every form tried). The key is the first 8
//!   bytes of the BLAKE3 hash of the container's `DXIL` part (the console code and its stage
//!   data): the 16 hex digits whose first 8 the `translate` tool prints as `~code` beside a
//!   container's `#hash`.
//!
//! - Rules by the program's own hash ([`Rule`], [`WHOLE`], [`IDLE_LDS_READS`], and the
//!   lowering lists [`ALIKE`], [`HALF_WAVE_LDS`], [`BATCHED_LANE_READS`], [`COUNTED_VIEWS`],
//!   [`CHOSEN_SAMPLERS`], [`OWN_BARRIERS`], [`ORDERED_VIEWS`], [`EXCHANGED_ADDS`],
//!   [`BOUNDED_SCALAR_READS`], [`STRIPPED_GONE`], [`LIT_SHADOW_BYTES`]): a
//!   form chosen for the program in `emit`, or a lowering detail ([`rule`], [`idle_lds_reads`],
//!   [`lowering`], [`stripped_gone`]: the lists' analyses are general, the lists say for which
//!   programs they are on). The key is the hash a program is known by ([`hash`]): the first 16 hex digits of the BLAKE3 of
//!   its container, which the saved shaders, the logs and the crash reports name it with.
//!
//! Containers that differ only around the code share either of the first two keys, so such a
//! rule holds for each of them; a rule of the third kind is for the one container.

use crate::dxbc::{Container, FourCC};
use crate::ir::Reg;

/// A stretch of one program's code replaced by other code.
pub(crate) struct Code {
    /// The key: the length in bytes and the FNV-1a (64-bit) of the program's GFX10 code as
    /// stored, which is what is replaced. (Containers that differ only around the code share a
    /// rule.)
    pub len: usize,
    pub fnv: u64,
    /// The bytes replaced, `from..to`: `words`, then `s_nop` up to `to`.
    pub from: usize,
    pub to: usize,
    pub words: &'static [u32],
    /// Whether the rule holds on every host, or only on one of 32-lane waves (code that has
    /// no form there; a host with the console's waves runs the title's code as it is).
    pub every_host: bool,
}

/// The table.
pub(crate) const CODE: &[Code] = include!("by_hash/code.rs");

/// The replacement of CS_DefragHeap_ComputeRelocations' scan (0xcc..0x5dc), for the two builds
/// of the program in [`CODE`]: see the comment of the first.
const DEFRAG_SCAN: &[u32] = include!("by_hash/defrag_scan.rs");

const S_NOP: u32 = 0xBF80_0000;

/// The rules of [`CODE`] for a program's GFX10 code as stored, on this host, in the table's
/// order: a program may have several, each a stretch of its own.
pub(crate) fn code_rules(code: &[u8]) -> impl Iterator<Item = &'static Code> {
    code_rules_for(code.len(), code_key(code))
}

const FOG_CODE: &[Code] = include!("by_hash/fog.rs");
mod fog_fix;
pub(super) mod gather_opt;
pub(super) mod glass_opt;
pub(super) mod quad_edges;
mod sun_tiles;
pub use fog_fix::fog_coordinate;

fn fog_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_FOG_TILE_BOUNDS").as_deref() != Ok("0"))
}

const REFLECTION_CODE: &[Code] = include!("by_hash/reflection_code.rs");
const GLASS_CODE: &[Code] = include!("by_hash/glass.rs");
const LDS_BYTES: &[(usize, u64, u32)] = include!("by_hash/lds_bytes.rs");

// RX 7900 XT hangs in Jaxe #213 and #158. DominickDuh and panvarg traced
// stops to LOD fades in VIctoryBogdy #199 and #303. Keep the original
// three-program experiment separate from the RDNA3 modes.
//
// Skip the noise > fade comparison and mask update before shading. Removing
// just the final discards could export undefined colours. Keep unrelated
// alpha tests and the independent quad mask.
const fn lod_fade(len: usize, fnv: u64, from: usize) -> Code {
    Code {
        len,
        fnv,
        from,
        to: from + 5 * 4, // v_cmpx_gt_f32, s_andn2, all-dead branch, s_wqm, s_and
        words: &[],       // replace_code pads the range with s_nop
        every_host: true,
    }
}

const WATER: (u64, Code) = (
    0x6590_393e_d93f_f071,
    lod_fade(4800, 0x2456_e1cd_e348_d8f1, 0xd4),
);
const WORLD: (u64, Code) = (
    0xb564_0b10_7548_3a54,
    lod_fade(5824, 0x11d6_3dd7_2ffa_835f, 0xd4),
);
const TREES: (u64, Code) = (
    0x271a_87c5_4ac6_48a5,
    lod_fade(3712, 0x1703_a0fd_01dc_2b91, 0xd4),
);
// Ropes and carpet. The first rejection at 0x188 cuts holes in the
// material. Only the second test, after the noise calculation, is a fade.
const CUTOUT: (u64, Code) = (
    0xa565_0efa_ef27_41c6,
    lod_fade(5632, 0xe325_4e2b_1b42_fba0, 0x480),
);
const LOD_FADES: &[(u64, Code)] = &[
    WATER,
    WORLD,
    (
        0xd42a_2d8a_9d2c_954a,
        lod_fade(2240, 0x9843_5f7c_a605_b139, 0x9c),
    ),
];

const RDNA3_FADES: &[(u64, Code)] = &[WATER, WORLD, TREES, CUTOUT];
const ALL_FADES: &[(u64, Code)] = &[
    WATER,
    WORLD,
    TREES,
    CUTOUT,
    (
        0x04c0_3f1f_bca6_e95a,
        lod_fade(2560, 0xc201_c457_611b_a7d3, 0xc0),
    ),
    (
        0x1b76_a385_9a22_8436,
        lod_fade(2496, 0x5745_edcb_4a72_0144, 0xc0),
    ),
    (
        0x2631_9e68_357c_ef57,
        lod_fade(7680, 0x4cc2_3ca6_4c2b_4c7d, 0xc4),
    ),
    (
        0x3562_5827_a266_650a,
        lod_fade(2624, 0x8fcb_84e2_e6ef_e06c, 0xc0),
    ),
    (
        0x7941_98ca_2f7c_9b67,
        lod_fade(4800, 0x3497_1610_d6f7_0d66, 0xd4),
    ),
    (
        0x8906_9e13_1eab_ee03,
        lod_fade(2624, 0x2394_250c_abe2_027e, 0xc0),
    ),
    (
        0xb8df_1385_9358_8098,
        lod_fade(5824, 0xd2fb_3343_0c79_c81c, 0xd4),
    ),
    (
        0xd5bd_4e47_430e_3b15,
        lod_fade(2560, 0x5f42_1341_e80b_9030, 0xc0),
    ),
    (
        0xef11_1e39_488b_7561,
        lod_fade(3712, 0x230e_2452_1e6a_0467, 0xd4),
    ),
];

// By DexterZoo: the `wide` mode and its 69 more programs with the same
// five-instruction fade, first used in VAPOR 18.0.21 B (24 December 2026).
// Opt-in: a lead for hangs that remain with `all`.
const WIDE_FADES: &[(u64, Code)] = include!("by_hash/lod_fades.rs");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LodFix {
    Off,
    Legacy,
    Rdna3,
    All,
    Wide,
}

impl LodFix {
    fn parse(value: &str) -> Self {
        match value.trim() {
            "1" => Self::Legacy,
            "auto" | "rdna3" => Self::Rdna3,
            "all" => Self::All,
            "wide" => Self::Wide,
            _ => Self::Off,
        }
    }

    fn for_host(self, amd_windows: bool, rdna3: bool) -> Self {
        match self {
            Self::Legacy if amd_windows => self,
            Self::Rdna3 | Self::All | Self::Wide if amd_windows && rdna3 => self,
            _ => Self::Off,
        }
    }

    fn fades(self) -> impl Iterator<Item = &'static (u64, Code)> {
        let (fades, wide): (&'static [_], &'static [_]) = match self {
            Self::Off => (&[], &[]),
            Self::Legacy => (LOD_FADES, &[]),
            Self::Rdna3 => (RDNA3_FADES, &[]),
            Self::All => (ALL_FADES, &[]),
            Self::Wide => (ALL_FADES, WIDE_FADES),
        };
        fades.iter().chain(wide)
    }
}

fn lod_fix() -> LodFix {
    static ASKED: std::sync::OnceLock<LodFix> = std::sync::OnceLock::new();
    let mode = *ASKED.get_or_init(|| {
        LodFix::parse(
            &std::env::var("JAXE_AMD_LOD_FIX")
                .as_deref()
                .unwrap_or("auto"),
        )
    });
    if mode == LodFix::Off {
        return mode;
    }
    mode.for_host(
        super::live_quads_host(),
        RDNA3.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// The RDNA3 modes keep the cable fade and change only its raster state.
pub fn rdna3_lod_trial() -> bool {
    matches!(lod_fix(), LodFix::Rdna3 | LodFix::All | LodFix::Wide)
}

fn lod_fades() -> impl Iterator<Item = &'static (u64, Code)> {
    lod_fix().fades()
}

#[test]
fn lod_trials_require_amd_windows_and_the_selected_rdna3_adapter() {
    use LodFix::*;
    for (value, mode, count) in [
        ("", Off, 0),
        ("0", Off, 0),
        ("invalid", Off, 0),
        ("auto", Rdna3, 4),
        (" 1 ", Legacy, 3),
        ("rdna3", Rdna3, 4),
        ("all", All, 13),
        (" wide ", Wide, 82),
    ] {
        assert_eq!(LodFix::parse(value), mode);
        assert_eq!(mode.for_host(false, true), Off);
        assert_eq!(
            mode.for_host(true, false),
            if mode == Legacy { Legacy } else { Off }
        );
        assert_eq!(mode.for_host(true, true).fades().count(), count);
    }
}

#[test]
fn lod_fix_keys_only_exact_programs_on_the_selected_host() {
    let selected = |len, fnv| feed_code(&mut Feed(blake3::Hasher::new()), len, fnv);
    for amd in [false, true] {
        let prior = super::lower::TEST_HOST_AMD.replace(Some(amd));
        for &(id, ref code) in LOD_FADES.iter().chain(ALL_FADES).chain(WIDE_FADES) {
            let expected = lod_fades().any(|(hash, _)| *hash == id);
            assert!(!expected || (amd && !super::on_vkd3d()));
            assert_eq!(amd_lod_fix(id), expected);
            assert_eq!(selected(code.len, code.fnv), expected);
            assert!(!selected(code.len + 4, code.fnv));
            assert!(!selected(code.len, code.fnv ^ 1));
        }
        // Same mesh, alpha-clipped material: only `wide` takes its fade.
        let wide = lod_fix() == LodFix::Wide;
        assert_eq!(amd_lod_fix(0x8a53_5182_2b1a_4929), wide);
        assert_eq!(selected(5056, 0xb889_2794_add4_ae85), wide);
        super::lower::TEST_HOST_AMD.set(prior);
    }
}

#[test]
fn wide_lod_fades_extend_all_without_repeating_a_program_or_the_cable_fade() {
    use std::collections::HashSet;
    let all: Vec<_> = LodFix::All.fades().map(|(id, _)| *id).collect();
    let wide: Vec<_> = LodFix::Wide.fades().map(|(id, _)| *id).collect();
    assert_eq!(wide[..all.len()], all);
    assert_eq!(wide.iter().collect::<HashSet<_>>().len(), wide.len());
    let codes: HashSet<_> = LodFix::Wide
        .fades()
        .map(|(_, c)| (c.len, c.fnv))
        .collect();
    assert_eq!(codes.len(), wide.len());
    assert!(!wide.contains(&0xd42a_2d8a_9d2c_954a));
    for (id, code) in LodFix::Wide.fades() {
        assert_eq!(code.to - code.from, 5 * 4, "{id:016x}");
        assert!(code.from % 4 == 0 && code.to <= code.len, "{id:016x}");
    }
}

/// Report the same selection on a translation cache hit as on a miss.
pub fn amd_lod_fix(hash: u64) -> bool {
    lod_fades().any(|&(id, _)| id == hash)
}

/// Mesh programs that `JAXE_MESH_COMPUTE=reported` runs as compute, each its hash, code length and
/// FNV-1a. An RX 7900 XT stops in the first at Waxman Island (#158) with its arguments checked and
/// its draws ordered; leaving it out avoided the stop. As compute, the draw keeps its geometry and
/// never uses the card's mesh stage. By DexterZoo.
const MESH_COMPUTE: &[(u64, usize, u64)] = &[(0x4e12_d1e7_c112_dfc2, 4544, 0xdfd7_22b1_a244_a339)];

// The combined selector owns the trial when set. Never apply depth rejection
// to the same draw as the reported-program compute workaround.
fn mesh_compute_asked(waxman: Option<&str>, legacy: Option<&str>) -> bool {
    match waxman.map(str::trim) {
        None | Some("") => match legacy.map(str::trim) {
            None | Some("") => true,
            Some(value) => value.eq_ignore_ascii_case("reported"),
        },
        Some("auto") => !matches!(legacy.map(str::trim), Some("0")),
        _ => false,
    }
}

/// Default to the reported program on eligible adapters. The pair-only trial uses the same lowering
/// through a pipeline-local translation and leaves shared native entries alone.
pub fn mesh_compute_enabled() -> bool {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| mesh_compute_asked(
        std::env::var("JAXE_RDNA3_WAXMAN").ok().as_deref(),
        std::env::var("JAXE_MESH_COMPUTE").ok().as_deref(),
    )) && cfg!(windows)
        && super::live_quads_host()
        && RDNA3.load(std::sync::atomic::Ordering::Relaxed)
        && !super::emulate_mesh()
}

fn mesh_compute_program(len: usize, fnv: u64) -> bool {
    MESH_COMPUTE.iter().any(|&(_, l, f)| (l, f) == (len, fnv))
}

/// Whether the mesh program with this code is translated as compute.
pub(super) fn mesh_as_compute(code: &[u8]) -> bool {
    super::emulate_mesh()
        || super::WAXMAN.get() == Some(super::Waxman::Compute)
        || mesh_compute_enabled() && mesh_compute_program(code.len(), code_key(code))
}

#[test]
fn mesh_compute_defaults_to_only_the_reported_program_and_respects_opt_out() {
    assert!(mesh_compute_asked(None, None));
    assert!(mesh_compute_asked(Some(" "), Some("")));
    for value in [Some("0"), Some("1"), Some("all")] {
        assert!(!mesh_compute_asked(None, value), "{value:?}");
    }
    assert!(mesh_compute_asked(None, Some(" Reported ")));
    assert!(mesh_compute_asked(Some("auto"), None));
    assert!(!mesh_compute_asked(Some("auto"), Some("0")));
    for mode in ["depth", "compute", "0", "unknown"] {
        assert!(!mesh_compute_asked(Some(mode), Some("reported")));
    }
    let (_, len, fnv) = MESH_COMPUTE[0];
    assert!(mesh_compute_program(len, fnv));
    assert!(!mesh_compute_program(len + 4, fnv));
    assert!(!mesh_compute_program(len, fnv ^ 1));
    // The cable and crop field meshes keep the mesh stage.
    assert!(!mesh_compute_program(2880, 0x1ad5_558d_f03f_1eee));
    assert!(!mesh_compute_program(3584, 0xb406_eab6_5537_7f60));
}

fn reflection_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_REFLECTION_RULES").map_or(cfg!(test), |s| s == "1"))
}

// At full size the temporal and spatial rules are a set. At half size retain
// the independent temporal default and the existing diagnostic overrides.
fn reflection_rule_enabled(len: usize, fnv: u64) -> bool {
    if crate::native::full_size_reflections_enabled() {
        return true;
    }
    if !LDS_BYTES.iter().any(|e| (e.0, e.1) == (len, fnv)) {
        return reflection_enabled();
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        let asked = std::env::var("JAXE_GI_REFLECT_FIX")
            .or_else(|_| std::env::var("JAXE_REFLECTION_RULES"));
        !asked.is_ok_and(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "off" | "no" | "false"
            )
        })
    })
}

// Only active on the adapter confirmed by DXGI. feed_code keys the exact edited words.
const NVIDIA_TILES: &[Code] = include!("by_hash/nvidia_tiles.rs");
// The cable pixel program (PS_Cable_Deferred) draws a wire thinner than a pixel as a line one
// pixel wide and kills its pixels where screen noise is above the wire's share of that pixel.
// At a low render size and frame rate the upscaler does not average that noise: wires look
// dashed. v_fract_f32 (the noise) and v_cmpx_gt_f32 noise, share become
// v_cmpx_gt_f32 0.25, share: a wire is whole, or gone where it covers under a quarter.
const SOLID_CABLES: &[Code] = &[Code {
    len: 2240,
    fnv: 0x9843_5f7c_a605_b139,
    from: 0x98,
    to: 0xa0,
    words: &[0x7C28_0EFF, 0x3E80_0000],
    every_host: true,
}];

fn solid_cables() -> &'static [Code] {
    static ASKED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if crate::native::nvidia_4gb()
        && *ASKED.get_or_init(|| std::env::var("JAXE_SOLID_CABLES").as_deref() == Ok("1"))
        && !amd_lod_fix(0xd42a_2d8a_9d2c_954a)
    {
        SOLID_CABLES
    } else {
        &[]
    }
}

fn code_rules_for(len: usize, fnv: u64) -> impl Iterator<Item = &'static Code> {
    CODE.iter()
        .chain(lod_fades().map(|(_, code)| code))
        .chain(solid_cables())
        .chain(if crate::native::nvidia_4gb() { NVIDIA_TILES } else { &[] })
        .chain(if fog_enabled() { FOG_CODE } else { &[] })
        .chain(fog_fix::history(len, fnv))
        .chain(sun_tiles::rules(len, fnv))
        .chain(if reflection_rule_enabled(len, fnv) {
            REFLECTION_CODE
        } else {
            &[]
        })
        .chain(if crate::native::full_size_reflections_enabled() {
            GLASS_CODE
        } else {
            &[]
        })
        .filter(|r| r.every_host || super::host_uses_wave32())
        .filter(move |r| r.len == len && r.fnv == fnv)
}

fn lds_rule(len: usize, fnv: u64) -> Option<u32> {
    if !reflection_rule_enabled(len, fnv) {
        return None;
    }
    LDS_BYTES
        .iter()
        .find(|e| e.0 == len && e.1 == fnv)
        .map(|e| e.2)
}

pub(super) fn lds_bytes(code: &[u8], cs: &crate::native::ComputeIo) -> u32 {
    if LDS_BYTES.iter().any(|e| e.0 == code.len()) {
        if let Some(bytes) = lds_rule(code.len(), code_key(code)) {
            return bytes;
        }
    }
    cs.lds_bytes()
}

#[cfg(test)]
mod reflection_tests;

fn feed_code(f: &mut Feed, len: usize, fnv: u64) -> bool {
    let mut any = false;
    for rule in code_rules_for(len, fnv) {
        let Code {
            len,
            fnv,
            from,
            to,
            words,
            every_host,
        } = rule;
        f.u64(1);
        f.usize(*len);
        f.u64(*fnv);
        f.usize(*from);
        f.usize(*to);
        f.list(words, |f, &w| f.u32(w));
        f.bool(*every_host);
        any = true;
    }
    if let Some(bytes) = lds_rule(len, fnv) {
        f.u64(10);
        f.u32(bytes);
        any = true;
    }
    // Its two makers are not among the native translator's keyed sources as they are now
    // ([`crate::key_sources`]): this program alone keys their text.
    if mesh_compute_program(len, fnv) && mesh_compute_enabled() {
        f.u64(22);
        for text in [include_str!("lower.rs"), include_str!("mesh_emu.rs")] {
            f.usize(text.len());
            f.0.update(text.as_bytes());
        }
        any = true;
    }
    any
}

/// `code` (a program's GFX10 code as stored) with what [`CODE`] replaces in that program on
/// this host.
pub(crate) fn replace_code(code: &mut [u8]) {
    let rules: Vec<&Code> = code_rules(code).collect();
    for rule in rules {
        let words = rule.words.iter().copied().chain(std::iter::repeat(S_NOP));
        for (at, word) in (rule.from..rule.to).step_by(4).zip(words) {
            code[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
    }
}

/// The FNV-1a (64-bit) of a program's code as stored: with the code's length, the key of a
/// [`Code`] rule.
pub fn code_key(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// What is overridden for one program. The default overrides nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Rules {
    /// `ds_swizzle_b32` gives 0 for a source lane outside EXEC, as the ISA has it (the
    /// instruction reads `thread_valid[j] ? data[j] : 0`), where every lane of the wave walks
    /// the code and EXEC is each lane's guard. Without the rule a swizzle reads whatever the
    /// source lane's register holds.
    pub swizzle_exec: bool,
    /// Registers whose values coming into a join over one of its edges the console never
    /// reads ([`Unread`]): the lowering takes those edges for dead (`Lower::live_edges`), so a
    /// value without a host form there stops nothing. The entry's comment says why no lane
    /// that comes that way reads them.
    pub unread: &'static [Unread],
}

/// Registers no lane carries to a read over one edge into a join: the join's and the
/// predecessor's block, each by the offset of its first instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Unread {
    pub join: usize,
    pub from: usize,
    pub regs: &'static [Reg],
}

/// (code hash, the saved container and the program's name, what is overridden).
const TABLE: &[(u64, &str, Rules)] = include!("by_hash/rules.rs");

/// The key of the program in `c`: see the module notes. None without a `DXIL` part.
fn key(c: &Container) -> Option<u64> {
    let code = c.part(FourCC::DXIL)?.data;
    let hash = blake3::hash(code);
    let mut first = [0u8; 8];
    first.copy_from_slice(&hash.as_bytes()[..8]);
    Some(u64::from_be_bytes(first))
}

/// The rules of the program in `c`.
pub(super) fn rules(c: &Container) -> Rules {
    let Some(key) = key(c) else {
        return Rules::default();
    };
    let Some(row) = TABLE.iter().find(|row| row.0 == key) else {
        return Rules::default();
    };
    row.2
}

thread_local! {
    /// The rules of the program being emitted on this thread ([`enter`]).
    static CURRENT: std::cell::Cell<Rules> =
        const { std::cell::Cell::new(Rules { swizzle_exec: false, unread: &[] }) };
}

/// Restores the rules that held before [`enter`] when dropped.
pub(super) struct Entered(Rules);

impl Drop for Entered {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// Makes `rules` the current ones on this thread until the result is dropped: the lowering
/// reads them ([`current`]) for every form of the program it tries.
pub(super) fn enter(rules: Rules) -> Entered {
    Entered(CURRENT.replace(rules))
}

/// The rules of the program being emitted on this thread; none outside [`enter`].
pub(super) fn current() -> Rules {
    CURRENT.get()
}

thread_local! {
    /// The hash of the program being emitted on this thread ([`enter_hash`]).
    static HASH: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Restores the hash that held before [`enter_hash`] when dropped.
pub(super) struct EnteredHash(u64);

impl Drop for EnteredHash {
    fn drop(&mut self) {
        HASH.set(self.0);
    }
}

/// Makes `hash` ([`hash`]) the current program's on this thread until the result is dropped.
pub(super) fn enter_hash(hash: u64) -> EnteredHash {
    EnteredHash(HASH.replace(hash))
}

// The AMD driver miscompile was reproduced on RDNA 3 and 3.5. Use the
// selected adapter, not the launcher profile or byte-offset support.
static RDNA3: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn affected_skinning_model(device: u32, name: &str) -> bool {
    // Navi 31-33, including the 7600M XT in the older 73xx range.
    match device {
        0x744c | 0x747e | 0x73f0 | 0x7480 | 0x7483 | 0x7499 | 0x749f => return true,
        0x7550 | 0x7590 => return false,
        _ => {}
    }
    let name = name.to_ascii_uppercase();
    let Some((_, model)) = name.split_once("RADEON") else {
        return false;
    };
    let model = model
        .trim_start()
        .strip_prefix("(TM)")
        .unwrap_or(model.trim_start())
        .trim_start();
    let rx = model.starts_with("RX");
    let model = model
        .strip_prefix("RX")
        .map(str::trim_start)
        .unwrap_or(model);
    let Some(number) = model.split_ascii_whitespace().next() else {
        return false;
    };
    // RX 7xxx, Phoenix mobile graphics and the RDNA 3.5 models in
    // Get-GpuGeneration. Match whole model numbers, never driver strings.
    let digits = number.bytes().take_while(u8::is_ascii_digit).count();
    match (&number[..digits], &number[digits..]) {
        ("740" | "760" | "780", "M") => true,
        (id, "M") if id.len() == 3 && id.starts_with('8') && id.ends_with('0') => true,
        (id, "S") if id.len() == 4 && id.starts_with('8') && id.ends_with('0') => true,
        (id, "" | "M" | "S") if rx && id.len() == 4 && id.starts_with('7') => true,
        _ => false,
    }
}

/// Set the model default once the host has selected the adapter. The
/// program, vendor and platform checks also apply to explicit opt-ins.
pub fn set_host_rdna3(device: u32, name: &str) {
    RDNA3.store(
        affected_skinning_model(device, name),
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// The earlier optimizer has its own search handling.
pub(super) fn ped_skinning(hash: u64, passes: impl FnOnce() -> u32) -> bool {
    use super::bitcode::opt::{FACTS, NEW};
    static OVERRIDE: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    if hash != 0xdd24_ff46_af3a_e6ee
        || passes() & (NEW | FACTS) != (NEW | FACTS)
        || !super::live_quads_host()
        || !super::lower::host_is_amd()
        || super::RX6000.load(std::sync::atomic::Ordering::Relaxed)
    {
        return false;
    }
    OVERRIDE
        .get_or_init(|| {
            match std::env::var("JAXE_PED_SKINNING_FIX")
                .as_deref()
                .map(str::trim)
            {
                Ok("0") => Some(false),
                Ok("1") => Some(true),
                _ => None,
            }
        })
        .unwrap_or_else(|| RDNA3.load(std::sync::atomic::Ordering::Relaxed))
}

#[test]
fn skinning_defaults_follow_the_affected_radeon_models() {
    for device in [0x744c, 0x747e, 0x73f0, 0x7480, 0x7483, 0x7499, 0x749f] {
        assert!(affected_skinning_model(device, ""));
    }
    for model in [
        "AMD Radeon RX 7900 XTX",
        "AMD Radeon(TM) 780M Graphics",
        "Radeon 890M",
        "AMD Radeon 8060S",
    ] {
        assert!(affected_skinning_model(0, model), "{model}");
    }
    for model in [
        "",
        "Radeon RX 6750 XT",
        "AMD Radeon RX 9070 XT",
        "AMD Radeon 680M",
        "AMD Radeon Graphics",
        "Radeon HD 7700 Series",
    ] {
        assert!(!affected_skinning_model(0, model), "{model}");
    }
    assert!(!affected_skinning_model(0x7550, "Radeon RX 7900 XT"));
}

/// The hash of the program being emitted on this thread; 0 outside [`enter_hash`].
pub(super) fn current_hash() -> u64 {
    HASH.get()
}

/// What is done differently for a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rule {
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: the program as it is, with the per-lane branches around its cross-lane
    /// code taken by the whole console wave (`widen` in the parent module) and the two host
    /// waves exchanging through group memory – before the forms that leave skips out and
    /// before any approximate form. For a program whose wave is its unit of work (a tile, a probe):
    /// each half-wave on its own would compute half-tile results.
    WaveWide,
    /// A console wave64 compute program on a host of 32-lane waves: before any other form
    /// for such a host, the program as the console runs it with every thread carrying two
    /// console lanes (`lane_pairs` in the parent module). A host wave then is a whole console
    /// wave and gives the wave-wide values itself: no group barrier, no group memory but the
    /// dword the host waves count themselves with. The entry's comment names the wave-wide
    /// values and why each half-wave's own would be wrong.
    LanePairs,
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: before any approximate form, the program as the console runs it. The
    /// per-lane branches around its wave-wide values are taken by the whole console wave
    /// (`widen` in the parent module, on the program with every skip left in), and the two
    /// host waves exchange those values through group memory. The entry's comment names the
    /// wave-wide values and why each half-wave's own would be wrong.
    ///
    /// Unlike [`Rule::WaveWide`] it is tried after the exact forms, with the resources
    /// (waterfall proofs) tracked on the per-lane form of the program and with the lowering's
    /// rules for console branches (`lower::with_console_branches`: lane loops kept whole in
    /// their regions, values made of scalars read without an exchange).
    ConsoleBranches,
    /// A console wave64 compute program whose thread group is one console wave, on a host of
    /// 32-lane waves: the program as it is, with the per-lane branches around its cross-lane
    /// code taken by the whole console wave (`widen` in the parent module) and the two host
    /// waves exchanging through group memory – before the forms that leave skips out and
    /// before any approximate form – and its first-lane reads of values made of scalars alone
    /// given as what each thread's scalars make (`lower::with_made`, `made`), with no
    /// exchange. For a program whose wave is its unit of work: each half-wave on its own would
    /// compute half-wave results.
    ///
    /// Not `emit`'s own wave-wide form, which starts from the program with its skips left
    /// out: there a wave with no lane in EXEC walks into loops the console never enters with
    /// EXEC empty, and a loop left by a VCC test (`s_cbranch_vccz` back while no lane's compare
    /// holds) never ends, since no lane's compare can hold. It runs to the iteration limit
    /// with every group barrier inside it, which is what stood on the card in four runs
    /// (`ptfx_CS_lightAtlas_Sprite`, 0x3898..0x612c, entered with the skip at 0x377c gone).
    WaveWideMade,
    /// A console wave64 compute program on a host of 32-lane waves whose only wave-wide values
    /// are the allocation idiom's (`lower::wave_local` proves it, or the rule does nothing):
    /// before any other form, each host wave as a wave of its own (`lower::with_local_waves`).
    /// Each host wave counts its own lanes and reserves its own slots with its own atomic add:
    /// no group barrier and no group memory but the dword the host waves count themselves with.
    /// For a program whose first form translates, with the two host waves exchanging lane masks
    /// and the reservation's base through group memory, and loses one host wave's slots on a
    /// host: the entry's comment says what was seen.
    LocalWaves,
}

const WHOLE: &[(u64, Rule)] = include!("by_hash/whole.rs");

/// Programs whose LDS reads stay inside the group's memory in the lanes outside EXEC
/// (`lower::with_idle_lds_reads`). Each of them runs on a host of 32-lane waves in a form that
/// leaves skips or early-outs out, so that every lane walks to the group barriers its LDS
/// accesses need; the lanes the console keeps out of a region then stand at its `ds_read`s
/// with whatever their address registers last held (the places of each program with its
/// entries).
// The same holds for every program that reads LDS under a guard; the rule is by hash only so
// that the other programs' translations stay as they are.
const IDLE_LDS_READS: &[u64] = include!("by_hash/idle_lds_reads.rs");

/// Whether the program in `c` is one of [`IDLE_LDS_READS`].
pub(super) fn idle_lds_reads(c: &Container) -> bool {
    idle_lds_reads_of(hash(c))
}

fn idle_lds_reads_of(h: u64) -> bool {
    IDLE_LDS_READS.contains(&h)
}

/// Programs that are one console wave per group and keep wave-uniform data in VGPRs: the
/// lowering asks [`super::alike`] what every lane of the console wave holds alike and which
/// blocks the wave reaches together, instead of the plainer `lower::lane_uniform` and
/// `lower::all_lane_blocks`. A first-lane read of a value alike in every lane is then the
/// lane's own value (no exchange), and a branch on such values is one the wave takes
/// together (the two host waves can meet behind it).
const ALIKE: &[u64] = include!("by_hash/alike.rs");

/// Programs whose LDS is read and written in one lane-branch region that only lanes of one
/// half of the console wave enter (`lower::lds_meetings` with the lane's number): one host wave
/// holds all of them, and the halves meet before and after the region.
const HALF_WAVE_LDS: &[u64] = include!("by_hash/half_wave_lds.rs");

/// Programs whose lane reads (`v_readlane_b32` at a lane of the other host wave, in a block
/// every lane runs) that stand together in one block share their two group barriers, one LDS
/// dword each (`Lower::lane_reads`).
const BATCHED_LANE_READS: &[u64] = include!("by_hash/batched_lane_reads.rs");

/// Programs that load a 4-dword buffer view from their table only to read its record count
/// (dword 2) as a number, and use the view for nothing else (`Lower::descriptor_data`): the
/// count is the host view's size over the stride of the program's used-resource entry, as for
/// a view an instruction uses.
const COUNTED_VIEWS: &[u64] = include!("by_hash/counted_views.rs");

/// Programs whose immediate sampler is one of two constants by the branch the wave took
/// (`Lower::chosen_samplers`): each constant gets a static sampler of its own, the sample is made
/// with each at the same place and coordinates, and each channel is taken from the sample of the
/// edge the wave came into the join by. The host has no sampler handle that control flow picks
/// (neither a phi nor a select of handles), so the program does not translate otherwise. What
/// the console code does, and the places of each program: with the entries.
const CHOSEN_SAMPLERS: &[u64] = include!("by_hash/chosen_samplers.rs");

/// Programs of several console waves per group, on a host of 32-lane waves, whose LDS needs no
/// barrier beyond the console's own when each host wave runs as a wave of its own (local waves,
/// `lower::with_local_waves`): between two of the console's `s_barrier`s, every LDS dword that
/// one lane writes and another lane reads is touched only by atomics, or by one lane alone. The
/// two host waves of a console wave then keep every order the program relies on without the
/// group barriers a console wave split in two otherwise gets before its LDS accesses
/// (`lower::lds_meetings`), and the wave-wide values are the allocation idiom's, whose
/// reservation may be an atomic add on a counter in LDS (`lower::wave_local`), shared by the
/// whole group as a buffer counter is by every group. These programs' local waves reserve no
/// exchange dwords. (The host waves' own count, `wave_base`, keeps its barrier in the prologue.)
///
/// The number is the LDS the program's own arrays take, in dwords (the console allocates in
/// 512-byte steps): the dword the host waves count themselves with (`wave_base`) goes after it,
/// inside the 32 KiB a host group may have. Every form of the program gets its LDS cut to that
/// number, so the program must not reach past it: say in the entry what bounds its addresses.
const OWN_BARRIERS: &[(u64, u32)] = include!("by_hash/own_barriers.rs");

/// Pixel programs whose unordered views are all rasterizer ordered on the console (its
/// primitive-ordered section, which waits for the earlier overlapping waves before it reads
/// and writes them): every UAV handle of the program is declared rasterizer ordered
/// (`Shader::heap_handle`). What in the console code shows which views the section orders:
/// with the entries.
const ORDERED_VIEWS: &[u64] = include!("by_hash/ordered_views.rs");

/// Compute programs whose LDS atomic adds (`ds_add_u32`, `ds_add_rtn_u32`) are emitted as a
/// compare-exchange loop on the dword (`lower::Lower::lds_exchanged_add`) instead of an
/// `atomicrmw add`: the same value stored, the same old value returned, for a host driver that
/// refuses the pipeline of the program with the atomic add. What the program adds and what
/// the driver refuses: with the entries.
const EXCHANGED_ADDS: &[u64] = include!("by_hash/exchanged_adds.rs");

/// Programs that store a packed shadow byte (round(63 sqrt(v)) in bits 0-5, a class in bits 6-7) (by DexterZoo) in the
/// atlas the lighting reads as a byte over 255, and the offsets of those `image_store`s: the lowering
/// stores the byte the lighting reads there, which keeps the class too (`Lower::lit_shadow_byte`). Why, and
/// the other writers and readers of that atlas: `shaders/replace/shadow_atlas_byte.hlsli`.
const LIT_SHADOW_BYTES: &[(u64, &[usize])] = include!("by_hash/lit_shadow_bytes.rs");

fn lit_shadow_bytes_of(h: u64) -> &'static [usize] {
    LIT_SHADOW_BYTES
        .iter()
        .find(|e| e.0 == h)
        .filter(|_| crate::native::lit_shadow_atlas())
        .map_or(&[], |e| e.1)
}

/// Whether the `image_store` at `offset` of the program being emitted is one of [`LIT_SHADOW_BYTES`].
pub(super) fn lit_shadow_byte(offset: usize) -> bool {
    lit_shadow_bytes_of(current_hash()).contains(&offset)
}

/// Programs whose scalar buffer reads (`s_buffer_load_dword*`) of a table's SRV at an offset
/// the code computes must stop at the title's view (`Lower::smem`): each such entry is taken
/// as a slot alone (`HostShader::slot_views`), so the host binds a raw view with the title's
/// bounds and D3D12 gives zero past it, as the console's range check does. Elsewhere the
/// entry may be served from the whole-heap view (`BYTES_IN_HEAP`), which keeps the view's
/// start but not its end. What the program reads past its view: with the entries.
const BOUNDED_SCALAR_READS: &[u64] = include!("by_hash/bounded_scalar_reads.rs");

/// The lowering details switched on for one program. The default switches nothing on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lowering {
    pub optics: super::optics::Rule,
    /// [`ALIKE`].
    pub alike: bool,
    /// [`HALF_WAVE_LDS`].
    pub halves: bool,
    /// [`BATCHED_LANE_READS`].
    pub batch: bool,
    /// [`COUNTED_VIEWS`].
    pub counted: bool,
    /// [`CHOSEN_SAMPLERS`].
    pub chosen_samplers: bool,
    /// [`OWN_BARRIERS`]: the dwords of LDS the program's own arrays take.
    pub own_barriers: Option<u32>,
    /// [`ORDERED_VIEWS`].
    pub ordered_views: bool,
    /// [`EXCHANGED_ADDS`].
    pub exchanged_adds: bool,
    /// [`BOUNDED_SCALAR_READS`].
    pub bounded_scalar_reads: bool,
    pub shared_texture_sizes: bool,
    /// Table view containing a scalar unsigned UAV: user-data index and table dword.
    pub uint_buffer: Option<(u8, u32)>,
}

/// The lowering details of the program in `c`.
pub(super) fn lowering(c: &Container) -> Lowering {
    lowering_of(hash(c))
}

fn lowering_of(h: u64) -> Lowering {
    Lowering {
        optics: super::optics::rule(h),
        alike: ALIKE.contains(&h),
        halves: HALF_WAVE_LDS.contains(&h),
        batch: BATCHED_LANE_READS.contains(&h),
        counted: COUNTED_VIEWS.contains(&h),
        chosen_samplers: CHOSEN_SAMPLERS.contains(&h),
        own_barriers: OWN_BARRIERS.iter().find(|e| e.0 == h).map(|e| e.1),
        ordered_views: ORDERED_VIEWS.contains(&h),
        exchanged_adds: EXCHANGED_ADDS.contains(&h),
        bounded_scalar_reads: BOUNDED_SCALAR_READS.contains(&h),
        shared_texture_sizes: SHARED_TEXTURE_SIZES.contains(&h),
        // The shadow and raster classifiers access packed tile flags through R32_UINT.
        uint_buffer: matches!(
            h,
            0x9991e29feaa26e3e | 0x67353810417f6c19 | 0x4e9b58cc637d9272
        )
        .then_some((4, 480)),
    }
}

thread_local! {
    /// The lowering details of the program being emitted on this thread ([`enter_lowering`]).
    static LOWERING: std::cell::Cell<Lowering> =
        const { std::cell::Cell::new(Lowering {
            optics: super::optics::Rule::NATIVE,
            alike: false,
            halves: false,
            batch: false,
            counted: false,
            chosen_samplers: false,
            own_barriers: None,
            ordered_views: false,
            exchanged_adds: false,
            bounded_scalar_reads: false,
            shared_texture_sizes: false,
            uint_buffer: None,
        }) };
}

/// Restores the details that held before [`enter_lowering`] when dropped.
pub(super) struct EnteredLowering(Lowering);

impl Drop for EnteredLowering {
    fn drop(&mut self) {
        LOWERING.set(self.0);
    }
}

/// Makes `l` the current details on this thread until the result is dropped: the lowering
/// reads them ([`current_lowering`]) for every form of the program it tries.
pub(super) fn enter_lowering(l: Lowering) -> EnteredLowering {
    EnteredLowering(LOWERING.replace(l))
}

/// The lowering details of the program being emitted on this thread; none outside
/// [`enter_lowering`].
pub(super) fn current_lowering() -> Lowering {
    LOWERING.get()
}

/// Programs whose stripped forms (`ir::without_early_outs`, `ir::without_skips`, alone or under
/// the wave-wide branches) keep each `s_cbranch_execz` they leave out as a mark, and keep a wave
/// that has no lane left there from what the console does not run behind it (`ir::gone_on`,
/// `lower::Lower::gone`): at an early-out it ends; behind a skip it loads and stores nothing and
/// leaves every loop at its next test. What in the console code asks for it: with the entries.
///
/// Keyed by hash so that no other program reaches the code: CS_ClusterLightsWorldSpace
/// (d3e5b737ea7cc150), whose APPROXIMATE local-waves form also leaves early-outs out, chose
/// another form with it and stays as it was.
pub(super) const STRIPPED_GONE: &[u64] = include!("by_hash/stripped_gone.rs");

/// Whether the program in `c` is one of [`STRIPPED_GONE`].
pub(super) fn stripped_gone(c: &Container) -> bool {
    stripped_gone_of(hash(c))
}

fn stripped_gone_of(h: u64) -> bool {
    STRIPPED_GONE.contains(&h) || (crate::native::nvidia_4gb() && NVIDIA_SHADOW_HALVES.contains(&h))
}

/// The hash `c` is known by, as a number (its 16 hex digits).
pub(super) fn hash(c: &Container) -> u64 {
    let h = blake3::hash(c.raw);
    u64::from_be_bytes(h.as_bytes()[..8].try_into().expect("8 bytes"))
}

/// The bedroom carpet uses this alpha-cutout and LOD-fade program (#592).
/// Only the RX 6000 guarded path demotes pixels early at both cuts.
pub(super) fn defer_alpha_clip(h: u64) -> bool {
    h == 0xa565_0efa_ef27_41c6 && super::guard_pixel_lanes()
}

/// The rule for the program in `c`, if it has one.
pub(super) fn rule(c: &Container) -> Option<Rule> {
    rule_of(hash(c))
}

const NVIDIA_SHADOW_PAIRS: &[u64] = include!("by_hash/nvidia_shadow_pairs.rs");
const NVIDIA_SHADOW_HALVES: &[u64] = include!("by_hash/nvidia_shadow_halves.rs");

fn rule_of(h: u64) -> Option<Rule> {
    if crate::native::nvidia_4gb() {
        if NVIDIA_SHADOW_PAIRS.contains(&h) {
            return Some(Rule::LanePairs);
        }
        if NVIDIA_SHADOW_HALVES.contains(&h) {
            return None;
        }
    }
    WHOLE.iter().find(|e| e.0 == h).map(|e| e.1)
}

/// [`rules_for`] of a program no table names.
pub const NO_RULES: [u8; 32] = [0; 32];

/// The rules by hash that apply to the program in `container`, as one digest of their values
/// (not of their source text, so that a comment or the order of a table's entries changes
/// nothing): what each lookup above gives for it, the same lookups [`super::translate`]
/// consults, and the [`super::sites`] entry ([`super::sites::feed`]), each in a canonical
/// encoding behind a tag of its own; [`NO_RULES`] when none applies. The shader cache keys
/// each translation on it (`jaxe-gpu` `shader_cache`), and the tables' data files
/// (`by_hash/`, `sites/`) are not among the translator's sources ([`crate::sources`]): an
/// entry edited, added or removed changes the key of the programs it applies to and of no
/// other. What an entry's fields mean is this file's and the lowering's code, which are.
pub fn rules_for(container: &[u8]) -> [u8; 32] {
    let Ok(c) = Container::parse(container) else {
        return NO_RULES;
    };
    let h = hash(&c);
    let mut f = Feed(blake3::Hasher::new());
    let mut any = false;
    // [`CODE`], by the code of the program `translate` builds from
    // (`NativeProgram::patched_code`), on this host
    let program = super::translated_program(&c).ok();
    if let Some(program) = program {
        any |= feed_code(&mut f, program.code.len(), code_key(&program.code));
        // Heat haze off: only the programs it patches key apart ([`crate::native::heathaze`]).
        if let Some((at, word)) = program.heat_haze_patch() {
            f.u64(9);
            f.usize(at);
            f.u32(word);
            any = true;
        }
    }
    // [`TABLE`], by the code's key
    let r = rules(&c);
    if r != Rules::default() {
        let Rules {
            swizzle_exec,
            unread,
        } = r;
        f.u64(2);
        f.bool(swizzle_exec);
        f.list(unread, |f, u| {
            let Unread { join, from, regs } = u;
            f.usize(*join);
            f.usize(*from);
            f.list(regs, |f, &r| f.reg(r));
        });
        any = true;
    }
    // [`WHOLE`]
    if let Some(rule) = rule_of(h) {
        f.u64(3);
        f.u64(match rule {
            Rule::WaveWide => 0,
            Rule::LanePairs => 1,
            Rule::ConsoleBranches => 2,
            Rule::WaveWideMade => 3,
            Rule::LocalWaves => 4,
        });
        any = true;
    }
    // the lowering lists
    let l = lowering_of(h);
    if l != Lowering::default() {
        let Lowering {
            alike,
            halves,
            batch,
            counted,
            chosen_samplers,
            own_barriers,
            ordered_views,
            exchanged_adds,
            bounded_scalar_reads,
            shared_texture_sizes,
            uint_buffer,
            optics,
        } = l;
        f.u64(4);
        for on in [alike, halves, batch, counted, chosen_samplers] {
            f.bool(on);
        }
        match own_barriers {
            None => f.u64(0),
            Some(dwords) => {
                f.u64(1);
                f.u32(dwords);
            }
        }
        f.bool(ordered_views);
        f.bool(exchanged_adds);
        if let Some((user_data, dword)) = uint_buffer {
            f.u64(8);
            f.u64(u64::from(user_data));
            f.u32(dword);
        }
        // Only when on, so that the digest of every program the list does not name stays
        // as it was.
        if shared_texture_sizes {
            f.u64(19);
        }
        if bounded_scalar_reads {
            f.u64(9);
        }
        if optics != super::optics::Rule::NATIVE {
            f.u64(10);
            f.u8(optics.gain.unwrap_or(100));
            f.bool(optics.jitter);
            f.bool(optics.bloom);
            if optics.focus {
                f.0.update(b"focused-streak-samples-v1");
            }
        }
        any = true;
    }
    if ped_skinning(h, super::shader_opt) {
        f.0.update(b"ped-skinning-count-v1");
        f.0.update(include_bytes!("bitcode/opt/ped_search.rs"));
        any = true;
    }
    if idle_lds_reads_of(h) {
        f.u64(5);
        any = true;
    }
    if stripped_gone_of(h) {
        f.u64(6);
        any = true;
    }
    let lit = lit_shadow_bytes_of(h);
    if !lit.is_empty() {
        f.u64(20); // local shadow stores (10 is already used by optics)
        f.list(lit, |f, &at| f.usize(at));
        any = true;
    }
    if super::tinted_glass(h) {
        f.0.update(b"tinted-glass-immediate-discard-v1");
        any = true;
    }
    if defer_alpha_clip(h) {
        f.0.update(b"rx6000-defer-alpha-clip-v1");
        any = true;
    }
    if let Some(passes) = gather_opt::passes(h) {
        f.0.update(b"rx6000-gather-opt-v1");
        f.u32(passes);
        f.0.update(include_bytes!("by_hash/gather_opt.rs"));
        any = true;
    }
    if let Some(passes) = glass_opt::passes(h) {
        f.0.update(b"rx6000-glass-opt-v1");
        f.u32(passes);
        f.0.update(include_bytes!("by_hash/glass_opt.rs"));
        any = true;
    }
    if quad_edges::selected(h) {
        f.0.update(b"rx6000-quad-edges-v1");
        f.0.update(include_bytes!("by_hash/quad_edges.rs"));
        any = true;
    }
    if road_gradients(h) {
        if protected_road() {
            f.0.update(b"road-protected-sampler-v1");
        }
        f.0.update(b"road-normal-gradients-v1");
        f.0.update(include_bytes!("bitcode/opt/road.rs"));
        any = true;
    }
    any |= fog_fix::feed(h, &mut f);
    // (tag 7)
    any |= super::sites::feed(h, &mut f);
    if super::probe::feed(h, &mut f) {
        for &(_, source) in crate::PROBE_SOURCES {
            f.usize(source.len());
            f.0.update(source.as_bytes());
        }
        any = true;
    }
    if any {
        *f.0.finalize().as_bytes()
    } else {
        NO_RULES
    }
}

/// The encoding [`rules_for`] digests: every number as 8 bytes little-endian, a list with its
/// length first, a choice by a number of its own.
pub(super) struct Feed(blake3::Hasher);

impl Feed {
    pub(super) fn u64(&mut self, v: u64) {
        self.0.update(&v.to_le_bytes());
    }

    pub(super) fn usize(&mut self, v: usize) {
        self.u64(v as u64);
    }

    pub(super) fn u32(&mut self, v: u32) {
        self.u64(u64::from(v));
    }

    pub(super) fn u8(&mut self, v: u8) {
        self.u64(u64::from(v));
    }

    pub(super) fn bool(&mut self, v: bool) {
        self.u64(u64::from(v));
    }

    pub(super) fn reg(&mut self, r: Reg) {
        match r {
            Reg::S(n) => {
                self.u64(0);
                self.u8(n);
            }
            Reg::Scc => self.u64(1),
            Reg::V(n) => {
                self.u64(2);
                self.u8(n);
            }
        }
    }

    pub(super) fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.usize(items.len());
        for item in items {
            each(self, item);
        }
    }
}

/// These head resolves reuse the texture handle even on AMD hosts that normally use a
/// separate handle for size queries (`Lower::size_view_handle`). AMD's compiler crashes
/// with a separate handle. RDNA 2 already shares the handle for every texture.
const SHARED_TEXTURE_SIZES: &[u64] = &[
    0xa1266cc7391ae0d6, // ped_standard_head:CS_RaytracingResolve_b1139868
    0xa73284b60aa303ed, // ped_standard_head:CS_RaytracingResolve_ae7b7f3c
    0x203f78efece5bbdf, // ped_standard_lod_head:CS_RaytracingResolve_b1139868
    0x4e69dc8770bf27fc, // ped_standard_lod_head:CS_RaytracingResolve_ae7b7f3c
];

#[test]
fn head_resolve_handles() {
    for &id in SHARED_TEXTURE_SIZES {
        assert!(lowering_of(id).shared_texture_sizes);
    }
    assert!(!lowering_of(0x3f1c61d954b46f31).shared_texture_sizes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `lit_byte` and `packed_byte` of `shaders/replace/shadow_atlas_byte.hlsli`, which
    /// `lower::Lower::lit_shadow_byte` emits too.
    fn lit_byte(p: u32) -> u32 {
        const ONE: u32 = 63 * 63;
        let (q, k) = (p & 63, p >> 6 & 3);
        let n = q * q * 255;
        match k {
            0 => 4 * ((n + ONE) / (4 * ONE)).min(63) + 1,
            1 if n >= 7 * ONE => 8 * ((n + ONE) / (8 * ONE)).min(31) + 3,
            _ if q == 63 => 255,
            _ => 2 * ((n + ONE) / (2 * ONE)),
        }
    }

    fn packed_byte(b: u32) -> u32 {
        let young = b & 1 != 0 && b != 255;
        let k = match b {
            _ if !young => 3,
            _ if b & 3 == 1 => 0,
            _ => 1,
        };
        let q = match b {
            _ if young && b == 1 => 0,
            _ if young && b >= 247 => 63,
            _ => (63.0 * (b as f32 / 255.0).sqrt() + 0.5) as u32,
        };
        k << 6 | q
    }

    #[test]
    fn a_shadow_byte_reads_right_both_ways() {
        // by class: how far off the lighting and the tracers' history may be
        let (lit, back) = ([0.008, 0.016, 0.004, 0.004], [0.014, 0.032, 0.007, 0.007]);
        for p in 0..256u32 {
            let (k, v) = ((p >> 6) as usize, ((p & 63) as f32 / 63.0).powi(2));
            let b = lit_byte(p);
            assert!(b < 256 && (b as f32 / 255.0 - v).abs() < lit[k], "{p}: {b}");
            let again = packed_byte(b);
            assert!(
                (((again & 63) as f32 / 63.0).powi(2) - v).abs() < back[k],
                "{p}: {again}"
            );
            // what is new stays new (class 2 counts as 3 to the tracers, and a nearly black 1 too)
            let class = again >> 6;
            let want = match k {
                0 => 0,
                1 if v * 255.0 >= 7.0 => 1,
                _ => 3,
            };
            assert_eq!(class, want, "{p}");
        }
        // black and white come back whole, and a settled one is what a tile of one value is
        for k in 0..4 {
            assert_eq!(packed_byte(lit_byte(k << 6)) & 63, 0);
            assert_eq!(packed_byte(lit_byte(k << 6 | 63)) & 63, 63);
        }
        assert_eq!([0, 1, 2, 3].map(|k| lit_byte(k << 6)), [1, 0, 0, 0]);
        assert_eq!(lit_byte(255), 255);
    }

    #[test]
    fn the_ruled_shadow_stores_are_named() {
        assert_eq!(lit_shadow_bytes_of(0xe6ac_855a_4cdd_b16d), [0x70b0, 0x70c4]);
        assert_eq!(lit_shadow_bytes_of(0xeb9a_057a_81d1_8c42), [0x6410]);
        assert!(lit_shadow_bytes_of(0).is_empty() && !lit_shadow_byte(0x70b0));
    }

    /// dxc moves a second ballot of one condition into the branches before it, where each branch counts its own lanes:
    /// the two tiles of a group then take one place in the denoiser's list.
    #[test]
    fn the_shadow_tracers_ballot_a_condition_once() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../shaders/replace");
        for hash in [
            "96ccb14ef981fd85",
            "0e64f14fae060d04",
            "002e93a6cc2aa355",
            "dbdbf36298727135",
            "07c93bfb77fecebb",
        ] {
            let text = std::fs::read_to_string(format!("{dir}/{hash}.compute.hlsl")).unwrap();
            let mut seen = std::collections::HashSet::new();
            for asked in text
                .split("uint4 ")
                .filter_map(|s| s.split_once(" = WaveActiveBallot("))
            {
                // (one a loop asks again of its own lanes is written with `true`)
                let of = asked.1.split(");").next().unwrap();
                assert!(
                    of == "true" || seen.insert(of.to_owned()),
                    "{hash}: {of} balloted twice"
                );
            }
            assert!(
                text.contains("lit_byte(") && text.contains("packed_byte("),
                "{hash}"
            );
        }
    }
}

pub(super) fn protected_road() -> bool {
    static PROTECTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        // Unset selects the protected sampler. Explicit legacy values keep
        // their old gradient behaviour, including AMD-only "auto" and "1".
        std::env::var("JAXE_ROAD_GRADIENTS").map_or(true, |v| v == "protected")
    });
    *PROTECTED
}

pub(super) fn road_gradients(hash: u64) -> bool {
    static ENABLED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        std::env::var("JAXE_ROAD_GRADIENTS").as_deref() != Ok("0")
    });
    hash == 0xd4f7_cbbb_f181_e452
        && (protected_road() || (super::lower::host_is_amd_vendor() && *ENABLED))
}

#[test]
fn nvidia_4gb_changes_only_named_shadow_and_cable_programs() {
    // Translation settings are process-wide. Keep other tests on the default host.
    if std::env::var_os("TEST_NV4_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", std::thread::current().name().unwrap()])
            .env("TEST_NV4_CHILD", "1")
            .env("JAXE_SOLID_CABLES", "1")
            .status().unwrap();
        assert!(status.success());
        return;
    }
    let keyed = |len, fnv| feed_code(&mut Feed(blake3::Hasher::new()), len, fnv);
    super::set_host_max_wave(32);
    for active in [false, true, false] {
        crate::native::set_nvidia_4gb(active);
        for &hash in NVIDIA_SHADOW_PAIRS {
            assert_eq!(rule_of(hash), active.then_some(Rule::LanePairs));
        }
        for &hash in NVIDIA_SHADOW_HALVES {
            assert_eq!(rule_of(hash), (!active).then_some(Rule::LanePairs));
            assert_eq!(stripped_gone_of(hash), active);
        }
        for rule in NVIDIA_TILES.iter().chain(SOLID_CABLES) {
            assert_eq!(rule.to - rule.from, rule.words.len() * 4);
            assert!(rule.to <= rule.len);
            assert_eq!(keyed(rule.len, rule.fnv), active);
            assert!(!keyed(rule.len + 4, rule.fnv));
        }
    }
}
