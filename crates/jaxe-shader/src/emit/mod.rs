//! DXIL emission (decision 0003, step 3): a console vertex, pixel, compute
//! or mesh shader as a PC DXIL container (SM 6.6) that host D3D12 accepts.
//! Compute shaders keep the console's thread-group size; one that depends
//! on the lane layout (cross-lane operations) declares the console's wave
//! size (`WaveSize`), so the host device must support it.
//!
//! What the host binds for a translated shader ([`HostShader`]):
//!
//! * **User data** at `b0, space 0` (32-bit root constants or a constant
//!   buffer, per stage): dword `index` holds a root parameter's value, as
//!   [`UserData`] lists. A root-constant dword is the constant. A view
//!   table (CBV/SRV/UAV) is the byte offset of its list in
//!   `t<`[`SLOT_TABLES`]`>` times 8 (below); a sampler table is the byte
//!   offset of its first descriptor in its heap, the descriptor index times
//!   16 (the console's descriptor size). The code adds offsets in the
//!   console's units (32 bytes a view descriptor, 16 a sampler). The heap
//!   bases of dynamic resources are 0 and not listed.
//! * **Descriptors** through SM 6.6 `ResourceDescriptorHeap[]` and
//!   `SamplerDescriptorHeap[]`. The root signature needs
//!   `CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED` and `SAMPLER_HEAP_DIRECTLY_INDEXED`.
//!   - A view descriptor loaded through a root parameter of type `Table` is
//!     the view at the heap slot the host wrote in dword (address / 32) of
//!     the raw buffer `t<`[`SLOT_TABLES`]`>` in [`ROOT_CBV_SPACE`] (listed
//!     in [`HostShader::root_srvs`]): the stage's lists of host view slots,
//!     one per view table.
//!   - A table's constant view is no descriptor of its own: the dword of
//!     its list says where its constants lie, in the raw view of the title
//!     memory the card reads in place ([`heap_view_slot`], by offset:
//!     [`CONSTANTS_IN_HEAP`]) or at the start of a raw view the host made
//!     for them, and the scalar loads of the console code read raw bytes
//!     there.
//!   - A sampler descriptor through a table, and any descriptor through the
//!     heap itself (root types `ResourceHeap`, `SamplerHeap`: an index the
//!     program computes), is at the index the console address gives: the
//!     host heaps keep the title's order for the title's own slots. A
//!     computed view index is clamped to [`view_title_limit`], the null
//!     slot that ends the title's slots in the host heap.
//! * **Immediate samplers** as static samplers `s<n>, space 0`, `n` the
//!   position in [`HostShader::samplers`] (the console sampler words) and
//!   [`HostShader::static_samplers`] (the same decoded into a D3D12 static
//!   sampler description). Comparison sampling: an
//!   immediate sampler it uses has a comparison filter there (bit 0x80);
//!   a heap sampler it uses must be a comparison sampler on the host.
//! * **Root CBVs and root SRVs** (raw buffers) as root descriptors
//!   `b<i>` / `t<i>` in [`ROOT_CBV_SPACE`], `i` the title's root parameter
//!   index ([`HostShader::root_cbvs`], [`HostShader::root_srvs`]); the
//!   address the title sets is the buffer's.
//! * **Vertex fetch**. The title's mesh and
//!   vertex programs fetch vertices themselves with typed-format loads
//!   (`tbuffer_load_format_*`): the format (8_8_8_8 unorm, 16_16 snorm,
//!   2_10_10_10 unorm, 8_8_8_8 and 16_16_16_16 uint...) is in the
//!   instruction, so the translation reads raw bytes and converts them
//!   itself. Their descriptors are built around a root SRV (stride 1, no
//!   record limit): the host binds the root SRV `t<slot>` above with the
//!   address the title sets, nothing more. The vertex index, the stride
//!   and the attribute offset are the shader's own arithmetic on data in
//!   that buffer (per-stream headers), not descriptor fields.
//! * **Buffer views in the heap** are declared by how the shader reads
//!   them: raw (ByteAddressBuffer) for dword loads and stores, atomics and
//!   typed-format loads without an index; structured with the used-resource
//!   entry's stride when indexed; typed with four 32-bit float channels for
//!   `buffer_load_format_*` and `buffer_store_format_*`. The host's view at
//!   that index must be of that kind and start at the console descriptor's
//!   base address (raw: `R32_TYPELESS` with the raw flag), whatever kind the
//!   title's view description says. Typed-format loads from heap
//!   descriptors (1,024 world compute programs, ray-tracing material
//!   resolves) read raw views this way.
//!
//! * **Texture atomics** use a scalar integer UAV. The host binds R32_UINT
//!   for 32-bit operations and R32G32_UINT for 64-bit operations. The latter
//!   require SM 6.6 atomic support on typed and descriptor-heap resources.
//!
//! Entry points: [`translate`] (container bytes as the title passes them
//! at pipeline creation → [`HostShader`]), [`emit`] (the same with the
//! earlier stages already run). The root constants of each stage must
//! cover [`HostShader::user_data_dwords`]. Stability: these types and the
//! binding scheme are what pipeline creation builds on; changes are
//! announced.
//! * **Signatures** as the console container has them (same semantics,
//!   registers and masks), so the input layout and stage linking are the
//!   title's; pixel outputs are plain 32-bit values.
//! * **Mesh shaders** ([`HwStage::Ms`], `ms_6_6`): user data and
//!   descriptors as above (the root constants visible to the mesh stage);
//!   the pipeline is a mesh pipeline (pipeline-state stream, no input
//!   layout) with the title's pixel shader. The thread group is the
//!   console's in lanes (`[numthreads]` in the DXIL), the vertex and
//!   primitive maxima its own, triangles only, no wave size required. The
//!   console numbers groups in x only: the draw path passes the title's
//!   count as `DispatchMesh(x, 1, 1)`. Per-primitive outputs (`PSG1`) are
//!   the console's, without `SV_PrimitiveID` and `SV_CullPrimitive` (the
//!   console never exports them).
//! * **Rectangle lists** ([`rect_list_gs`], `gs_6_6`): the console draws a
//!   rectangle from three vertices; the host has no such topology. A
//!   pipeline the title makes for rectangles (topology type 19) gets a
//!   geometry shader of ours between the translated vertex and pixel
//!   shaders and draws triangle lists with the title's own vertex counts.
//!   It binds nothing.

mod alike;
mod bitcode;
pub(crate) mod by_hash;
pub use by_hash::gather_opt::{passes as rx6000_gather_passes, set_rx6000_gather_opt};
pub use by_hash::glass_opt::passes as rx6000_glass_passes;
pub use by_hash::quad_edges::selected as rx6000_quad_edges;
pub use by_hash::{
    amd_lod_fix, code_key, fog_coordinate, mesh_compute_enabled, rdna3_lod_trial, rules_for, set_host_rdna3,
};
mod container;
mod counted;
#[cfg(feature = "host")]
pub mod host;
mod live_lanes;
mod lower;
mod mesh_emu;
pub use mesh_emu::{INDIRECT_SLOT_MAP_FLAG, MeshEmu, MeshOutput, mesh_position_guard_enabled, indexed_vertex_shader, unpack_vertex_shader};
pub use shader::MESH_EMU_SPACE;
pub use lower::reused_inputs;
pub mod optics;
mod made;
mod own_bits;
mod probe;
pub mod rdna4;
mod rect;
mod relay;
mod sampler;
mod sampler_feedback;
pub use sampler_feedback::{SamplerFeedback, translate_with_mip_counters, translate_with_sampler_feedback};
mod shader;
pub mod sites;

mod bary;
pub use bary::{barycentrics_gs, needs_barycentrics_gs};

// Published once at device creation. The whole selection is part of the shader cache key.
static COMPAT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const POLARIS: u8 = 1;
const RDNA1: u8 = 2;
const NO_BARY: u8 = 4;
const EXACT: u8 = 8;
const PIXEL_GUARD: u8 = 16;
const NO_RT: u8 = 32;
// The shader cache packs this mask into seven bits. The top bit here
// distinguishes the capability-selected mesh path from both Radeon paths.
const LEGACY_MESH: u8 = 64;

pub fn set_legacy_gpu(mesh: bool, native_bary: bool, wave64_only: bool, rt: bool) {
    let mut bits = if mesh { LEGACY_MESH | PIXEL_GUARD } else { 0 };
    if mesh && wave64_only { bits |= POLARIS; }
    if mesh && !native_bary { bits |= NO_BARY | EXACT; }
    if !rt { bits |= NO_RT; }
    COMPAT.store(bits, std::sync::atomic::Ordering::Release);
}

pub fn legacy_gpu() -> bool { compatibility() & LEGACY_MESH != 0 || compatibility() == NO_RT }

pub fn set_polaris() {
    COMPAT.store(POLARIS | NO_BARY | NO_RT, std::sync::atomic::Ordering::Release);
}

pub fn set_rdna1(native_bary: bool, exact: bool, guard: bool, rt: bool) {
    let mut bits = RDNA1;
    if !native_bary { bits |= NO_BARY; }
    if !native_bary && exact { bits |= EXACT; }
    if guard { bits |= PIXEL_GUARD; }
    if !rt { bits |= NO_RT; }
    COMPAT.store(bits, std::sync::atomic::Ordering::Release);
}

thread_local! {
    static ORIGINAL_TRANSLATION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Only the current synchronous translation uses the original passes. Restore
/// the worker's policy on success, failed translation, nested calls and unwind.
pub fn with_original_translation<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            ORIGINAL_TRANSLATION.set(self.0);
        }
    }
    let _restore = Restore(ORIGINAL_TRANSLATION.replace(true));
    f()
}

/// Shader work defaults on. The cache reads the same effective
/// mode as the translator, including during speculative compute preload.
pub fn shader_work() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("JAXE_SHADER_WORK").is_none_or(|v| v == "1"))
        && !ORIGINAL_TRANSLATION.get()
}

pub fn compatibility() -> u8 { COMPAT.load(std::sync::atomic::Ordering::Acquire) }
pub fn polaris() -> bool { compatibility() & POLARIS != 0 }
pub fn rdna1() -> bool { compatibility() & RDNA1 != 0 }
pub fn emulate_mesh() -> bool { compatibility() & (POLARIS | RDNA1 | LEGACY_MESH) != 0 }

thread_local! {
    static WAXMAN: std::cell::Cell<Option<Waxman>> = const { std::cell::Cell::new(None) };
}

/// Pipeline-local translations. Never publish either variant to the shared shader cache.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Waxman {
    Depth,
    Compute,
}

/// Only the exact native pair can be translated with these overrides.
/// The caller checks both hashes, replacements and the graphics state.
pub fn translate_waxman(container: &[u8], variant: Waxman) -> Result<HostShader, ShaderError> {
    let expected = match variant {
        Waxman::Depth => 0xa565_0efa_ef27_41c6,
        Waxman::Compute => 0x4e12_d1e7_c112_dfc2,
    };
    if !rdna3_lod_trial() || emulate_mesh() || by_hash::hash(&Container::parse(container)?) != expected {
        return Err(ShaderError::Unsupported { offset: 0, what: "not a Waxman trial program" });
    }
    struct Reset(Option<Waxman>);
    impl Drop for Reset {
        fn drop(&mut self) { WAXMAN.set(self.0); }
    }
    let _reset = Reset(WAXMAN.replace(Some(variant)));
    translate(container)
}
pub fn ray_misses() -> bool { compatibility() & NO_RT != 0 }
pub fn triangle_weights() -> bool { compatibility() & EXACT != 0 }
fn approximate_bary() -> bool { compatibility() & (NO_BARY | EXACT) == NO_BARY }
fn no_bary() -> bool { compatibility() & NO_BARY != 0 }
fn pixel_guard() -> bool { compatibility() & PIXEL_GUARD != 0 }

mod threading;
pub mod validator;
mod wave;

use crate::dxbc::{Container, FourCC};
use crate::native::{HwStage, NativeProgram, RootType};
use crate::{ShaderError, io, ir, resource, structure};

pub use lower::{
    bvh_fences_enabled, coherent_views_enabled, heap_first_lane, heap_nonuniform_programs,
    host_is_amd, host_is_amd_vendor, host_uses_wave32, separate_texture_size_handles, set_host_amd,
    set_host_max_wave, set_host_rdna, set_host_rdna2, shader_work_adapter,
};
pub use rect::rect_list_gs;
pub use sampler::StaticSampler;
pub use shader::SLOT_STRIDE_CBV;
pub use shader::{
    BYTES_IN_HEAP, CONSTANTS_IN_HEAP, CONSTANTS_REACH, MEMORY_FAULTS, MEMORY_PAGES, ROOT_CBV_SPACE,
    SAMPLER_SPACE, SLOT_FAULTS, SLOT_MEMORY, SLOT_SHIFTS, SLOT_STRIDES, SLOT_STRIDES_COUNT,
    SLOT_TABLES, USER_DATA_SPACE, USER_GROUP_BASE, USER_MEMORY_BASE, USER_QUAD_MASK,
    USER_VIEW_ADDRESS, USER_VIEW_BIAS, heap_view_slot, set_view_heap_limit, set_view_title_limit,
    view_heap_limit, view_title_limit,
};
pub use shader::{LOOP_REPORT_ENTRIES, loop_report_read, loop_report_slot};

/// The loop limit without an override: 2^20.
pub const DEFAULT_LOOP_LIMIT: u32 = lower::LOOP_LIMIT;

/// The iteration count after which a translated loop is left, per lane and
/// per entry into the loop: [`DEFAULT_LOOP_LIMIT`].
///
/// With the `diagnostics` feature, `JAXE_SHADER_LOOP_LIMIT` (decimal or
/// `0x` hex, at least 1) sets it instead. A loop that hits the limit in
/// every lane of a full-screen pass still runs for seconds (2^20 times a
/// 4K screen is about 10^13 iterations); a much lower limit shows whether
/// such loops are what makes a frame slow. The value is part of the
/// translation, so the shader cache must key on it (`jaxe-gpu`'s does).
pub fn loop_limit() -> u32 {
    static LIMIT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        if cfg!(feature = "diagnostics") {
            parse_loop_limit(std::env::var("JAXE_SHADER_LOOP_LIMIT").ok().as_deref())
        } else {
            lower::LOOP_LIMIT
        }
    })
}

/// Whether a lane stopped by the iteration limit ([`loop_limit`]) says so:
/// with the `diagnostics` feature and `JAXE_LOOP_REPORT` set (not `0`),
/// the back edge that stops it stores the program's hash and the loop
/// header's console offset into the host's report buffer
/// ([`loop_report_slot`], `shader::Shader::report_loop`), and the host says
/// each loop once (`jaxe-gpu`'s `loopreport`). So one run names every
/// program whose loop ends at the limit and not by its own test: a
/// translation that does not end (a value two host waves do not share), or
/// a count read from data the host has not got. The store changes the
/// translation, so the switch is part of the shader cache's key
/// ([`crate::SWITCHES`]); a pixel program with it writes a view, which the
/// card may run without early depth tests.
pub fn loop_report() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        cfg!(feature = "diagnostics")
            && std::env::var_os("JAXE_LOOP_REPORT").is_some_and(|v| v != "0")
    })
}

/// Whether D3D12 here is vkd3d-proton, not Microsoft's runtime on the card maker's own Windows driver: always
/// under Wine (ntdll exports `wine_get_version`), and on Windows when its `d3d12.dll` lies beside the executable
/// (RADV on Windows). Its `d3d12.dll` lacks the layered-device exports every Microsoft one has. The default of
/// the translator switches and workarounds measured on the Windows drivers only.
pub fn on_vkd3d() -> bool {
    static VKD3D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *VKD3D.get_or_init(|| {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
            let exports = |module: &std::ffi::CStr, name: &std::ffi::CStr| {
                // SAFETY: lookups by NUL-terminated names; the module stays loaded, as nothing here frees it.
                unsafe {
                    let m = GetModuleHandleA(module.as_ptr().cast());
                    (!m.is_null()).then(|| GetProcAddress(m, name.as_ptr().cast()).is_some())
                }
            };
            is_vkd3d(
                exports(c"ntdll.dll", c"wine_get_version") == Some(true),
                exports(c"d3d12.dll", c"D3D12CoreCreateLayeredDevice"),
            )
        }
        #[cfg(not(windows))]
        {
            false
        }
    })
}

/// `layered`: whether the loaded `d3d12.dll` has Microsoft's layered-device exports; `None` with none loaded.
fn is_vkd3d(wine: bool, layered: Option<bool>) -> bool {
    wine || layered == Some(false)
}

#[test]
fn vkd3d_is_told_from_microsofts_runtime() {
    assert!(is_vkd3d(true, None));
    assert!(is_vkd3d(false, Some(false)));
    assert!(!is_vkd3d(false, Some(true)));
    assert!(!is_vkd3d(false, None));
}

/// A translator switch that is on by default on the Windows drivers and off on vkd3d-proton:
/// `1` turns it on, `0` off, anything else (or unset) leaves the default.
fn windows_switch(name: &str) -> bool {
    match std::env::var(name).ok().as_deref().map(str::trim) {
        Some("1") => true,
        Some("0") => false,
        _ => !on_vkd3d(),
    }
}

static RX6000_COMPUTE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set after the DXGI adapter check. Never change descriptor or pixel guards.
pub fn set_rx6000_compute(on: bool) {
    RX6000_COMPUTE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// `JAXE_UNIFORM_LOADS`: in a compute program, each 32-bit element a buffer or texture read
/// gives at a wave-uniform place goes through `WaveReadLaneFirst` at once
/// ([`bitcode::Module::first_lane_loads`]), so that the AMD compiler keeps it, and what is
/// computed from it, in scalar registers as the console's did (CS 6697dff1 198 -> 192 VGPRs,
/// 7 -> 8 waves). Exact: a place is taken as uniform only where the module proves it (the
/// lanes that run the read together read the same bytes). On by default on Windows (measured
/// on an RX 7900 XT), off under Wine; `0` / `1` say otherwise. Part of the translation: the
/// shader cache keys on it ([`crate::SWITCHES`]). A validated RX 6000 profile
/// skips this pass with the pixel guard active unless explicitly overridden.
/// From upstream v2026.12.10.1 (ported from
/// cool_fox 1e316adbe).
pub fn uniform_loads() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| windows_switch("JAXE_UNIFORM_LOADS"))
        && !(RX6000_COMPUTE.load(std::sync::atomic::Ordering::Relaxed) && guard_pixel_lanes())
}

/// Whether the clean-up ([`bitcode::opt::NEW`]) moves what does not change in this program's
/// loops out of them (`hoist_loop_invariant`). Every program but the light gathers
/// ([`FOLDED_PROGRAMS`]) and, when `JAXE_SPLIT_JOINS` splits them, the raymarched ones
/// ([`SPLIT_RAYMARCHED`]): a value made before a loop holds its registers all through it, and
/// these are the programs that lack registers. `JAXE_HOIST_LOOPS`: `all`, every program, as
/// before; `0`, none. Part of the translation: the shader cache keys on it
/// ([`crate::SWITCHES`]). Found and measured by DexterZoo.
pub fn hoist_loops() -> bool {
    static ASKED: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    let asked =
        *ASKED.get_or_init(|| hoist_word(std::env::var("JAXE_HOIST_LOOPS").ok().as_deref()));
    hoists(asked, split_asked(), by_hash::current_hash())
}

fn hoist_word(word: Option<&str>) -> Option<bool> {
    match word.map(str::trim) {
        Some("all") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// `asked`: `JAXE_HOIST_LOOPS` ([`hoist_word`]); `split`: `JAXE_SPLIT_JOINS` ([`split_asked`]).
fn hoists(asked: Option<bool>, split: u8, hash: u64) -> bool {
    asked.unwrap_or_else(|| {
        FOLDED_PROGRAMS.binary_search(&hash).is_err()
            && !(split >= 2 && SPLIT_RAYMARCHED.binary_search(&hash).is_ok())
    })
}

#[test]
fn loops_are_hoisted_but_in_the_light_gathers() {
    let programs = [
        FOLDED_PROGRAMS[0],
        SPLIT_RAYMARCHED[0],
        SPLIT_PROGRAMS[0],
        1,
    ];
    let of = |word, split| programs.map(|h| hoists(hoist_word(word), split, h));
    assert_eq!(of(None, 0), [false, true, true, true]);
    assert_eq!(of(None, 1), [false, true, true, true]);
    assert_eq!(of(Some("junk"), 2), [false, false, true, true]);
    assert_eq!(of(Some(" all "), 2), [true; 4]);
    assert_eq!(of(Some("0"), 0), [false; 4]);
}

/// `JAXE_JOIN_EDGES`: empty edge blocks are left out of the module
/// ([`bitcode::Module::skip_empty_edges`]), so that a loop whose exits all lead to one join
/// has one exit block, as DXC's code has, not one empty block per exit, which the AMD
/// compiler joined behind per-lane flags (CS 8cb27ccf 144 -> 72 VGPRs, 57724872 96 -> 45).
/// Exact: no instruction moves. Only the classified light gathers (`shader`'s
/// `JOIN_EDGE_PROGRAMS`). On by default on Windows (measured on an RX 7900 XT), off under
/// Wine; `0` / `1` say otherwise. Part of the translation: the shader cache keys on it
/// ([`crate::SWITCHES`]). From upstream v2026.12.10.1 (ported from cool_fox 1e316adbe).
pub fn join_edges() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| windows_switch("JAXE_JOIN_EDGES"))
}

/// MS_VS_OctaSLODWindFire has a fire-record loop before its group barrier.
pub const WIND_FIRE_MESH: u64 = 0x6308_3c77_7948_927a;

/// `JAXE_FAST_FP`: LLVM's fast-math flags on the 32-bit float sums, differences, products and
/// quotients of a translation, outside what must stay exact (`bitcode/fastfp.rs`), so that the
/// driver's compiler may fuse a product and a sum into one multiply-add and reorder. Off unless
/// asked: `1` (or `on`, `fast`) writes every flag of LLVM 3.7's `fast` (0x1f: unsafe algebra, no
/// NaNs, no infinities, no signed zeros, reciprocals); `nsz` only no signed zeros and reciprocals
/// (0x18), which allows no fusing but leaves NaN and infinity alone. Anything else is off: the
/// translation as it was, byte for byte. Part of the translation: the shader cache keys on it
/// ([`crate::SWITCHES`]).
pub fn fast_fp() -> FastFp {
    static ASKED: std::sync::OnceLock<FastFp> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| FastFp::parse(std::env::var("JAXE_FAST_FP").ok().as_deref()))
}

/// What `JAXE_FAST_FP` asks ([`fast_fp`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FastFp {
    /// The flags written on a float operation that may have them (LLVM 3.7's fast-math
    /// bits); 0 when off.
    pub flags: u8,
}

impl FastFp {
    /// Every flag of LLVM 3.7's `fast`.
    pub const FAST: u8 = 0x1f;
    /// No signed zeros and reciprocals alone.
    pub const NSZ: u8 = 0x18;

    fn parse(text: Option<&str>) -> Self {
        let flags = match text.map(|t| t.trim().to_ascii_lowercase()).as_deref() {
            Some("1" | "on" | "fast") => Self::FAST,
            Some("nsz") => Self::NSZ,
            _ => 0,
        };
        Self { flags }
    }

    /// Whether any float operation may be written with flags.
    pub fn on(self) -> bool {
        self.flags != 0
    }
}

#[cfg(test)]
#[test]
fn fast_fp_is_off_unless_asked() {
    assert_eq!(FastFp::parse(None), FastFp::default());
    for off in ["", "0", "off", "2", "junk"] {
        assert!(!FastFp::parse(Some(off)).on(), "{off:?}");
    }
    for on in ["1", " 1 ", "ON", "fast"] {
        assert_eq!(FastFp::parse(Some(on)).flags, 0x1f, "{on:?}");
    }
    assert_eq!(FastFp::parse(Some(" NSZ ")).flags, 0x18);
}

/// `JAXE_SMEM_VEC`: multi-dword scalar and global loads of host buffers
/// (`s_buffer_load_dwordx2/x4/x8/x16` of a buffer picked from the view heap, of a table's
/// buffer view, or of a table's constants at an offset the code computes;
/// `global_load_dwordx2/x3/x4`) read up to four dwords by one raw load (`lower`'s
/// `raw_dwords`) instead of one load per dword: an x8 load makes two reads where it made
/// eight. The same values where D3D checks each component of a raw load against the view on
/// its own. Off unless `1`. Part of the translation: the shader cache keys on it
/// ([`crate::SWITCHES`]).
pub fn smem_vec() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("JAXE_SMEM_VEC").is_ok_and(|v| v.trim() == "1"))
}

#[cfg(test)]
thread_local! {
    /// For tests on this thread: [`nonuniform_helper`], whatever the environment says.
    pub(crate) static TEST_NONUNIFORM_HELPER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// `JAXE_SHADER_NONUNIFORM_HELPER`: a pixel program's heap handle whose descriptor address comes
/// from a first-lane read that helper lanes take their own value of (`lower`'s
/// `helper_reads_own`, `helper_address`) is made with `NonUniformResourceIndex`. Without it
/// such a handle is uniform although a helper lane's index may differ from the other lanes',
/// and the driver may take one lane's descriptor for the whole wave. A lead for the mesh-pass hangs (0x887A0006), not proven. Off
/// unless `1`. Part of the translation: the shader cache keys on it ([`crate::SWITCHES`]).
pub fn nonuniform_helper() -> bool {
    #[cfg(test)]
    if let Some(on) = TEST_NONUNIFORM_HELPER.get() {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("JAXE_SHADER_NONUNIFORM_HELPER").is_ok_and(|v| v.trim() == "1")
    })
}

/// `JAXE_SPLIT_JOINS`: whether this program's joins that nested ifs cannot have are split
/// ([`bitcode::Module::split_joins`]), the form the AMD compiler takes as it comes. Auto enables
/// it for screen probe ray activation alone. Explicit values take precedence: `1` (or
/// `on`), the programs of [`SPLIT_PROGRAMS`]; `2`, those and the raymarched light
/// gathers ([`SPLIT_RAYMARCHED`]); `all`, every compute program; anything else, none. With any, the
/// loop limits of the programs named for it are tested at the loops' own ways out ([`loop_fold`],
/// unless `JAXE_LOOP_FOLD=0`), without which their branches are per lane and nothing is split. Only
/// where `JAXE_SHADER_OPT` runs its passes. Part of the translation: the shader cache keys on it
/// ([`crate::SWITCHES`]). By DexterZoo.
pub fn split_joins() -> bool {
    let asked = split_asked();
    asked == SPLIT_ALL || split_named(asked, by_hash::current_hash())
}

/// [`split_asked`]: every compute program.
const SPLIT_ALL: u8 = 3;

/// What `JAXE_SPLIT_JOINS` asks: 0 nothing, 1 and 2 its named programs, [`SPLIT_ALL`].
fn split_asked() -> u8 {
    split_asked_for(by_hash::current_hash())
}

fn split_asked_for(hash: u64) -> u8 {
    static ASKED: std::sync::OnceLock<Option<u8>> = std::sync::OnceLock::new();
    let manual = ASKED.get_or_init(|| {
        std::env::var("JAXE_SPLIT_JOINS")
            .ok()
            .map(|v| split_word(Some(&v)))
    });
    probe::split(hash, *manual)
}

fn split_word(word: Option<&str>) -> u8 {
    match word.map(str::trim) {
        Some("1") | Some("on") => 1,
        Some("2") => 2,
        Some("all") => SPLIT_ALL,
        _ => 0,
    }
}

/// Whether program `hash` is one `asked` ([`split_asked`]) is for by name.
fn split_named(asked: u8, hash: u64) -> bool {
    asked >= 1 && SPLIT_PROGRAMS.binary_search(&hash).is_ok()
        || asked >= 2 && SPLIT_RAYMARCHED.binary_search(&hash).is_ok()
}

/// The programs `JAXE_SPLIT_JOINS=1` is for (sorted): a compute pass with a decision tree of eight
/// corners in each of two loops. RGA 2.15, gfx1100: 256 VGPRs, 3,744 bytes of scratch and 127,594
/// instructions as it was; 88, none and 28,288 split (the console's own code: 49 VGPRs).
///
/// A folded loop limit ends that loop only, and the loops around it go on: name a program here or in
/// [`SPLIT_RAYMARCHED`] once its inner loops are known to be bounded (a constant, a mask, a capped
/// count). Not so here for the two cascade walks, bounded by a count read from a buffer: with a
/// count of 0 and a position that is not a number they run to the limit once per sample and step
/// (before, once and the lane left the program).
const SPLIT_PROGRAMS: &[u64] = &[probe::ACTIVATE_RAYS];

/// The programs `JAXE_SPLIT_JOINS=2` adds (sorted; found and measured by DexterZoo): the 32
/// raymarched light gathers
/// (`GatherRaymarchedLocalLightsClassified0` to `31`) and CS 308ea2eba12a6cdb, as heavy and cured
/// the same way. RGA 2.15, gfx1100: 256 VGPRs and 816 to 1,920 bytes of scratch as they were; 140
/// to 144 and none split (192 to 203 with the loop limits alone). Every loop of theirs is bounded
/// by a constant, a 32-bit mask, a byte or a capped step count, far below the limit.
const SPLIT_RAYMARCHED: &[u64] = &[
    0x0679_6b9a_23b4_a7b1,
    0x0d6e_8ac9_3cce_a91b,
    0x13f1_8b27_1bfd_aca6,
    0x1ac5_f634_86c4_698b,
    0x20ab_5ea4_4cad_8dca,
    0x2d1a_812e_23c2_b70f,
    0x2dc1_a067_9103_6e46,
    0x308e_a2eb_a12a_6cdb,
    0x4a88_a973_2b2f_30c4,
    0x4c97_c2ac_777e_bc3c,
    0x4c9c_d93d_98b9_347f,
    0x4fed_4bf6_248d_bea2,
    0x5429_17a7_b1af_4dcd,
    0x5b91_9f37_8a79_b1a1,
    0x5e19_7ce9_5da2_d6ad,
    0x6697_dff1_5287_e544,
    0x7398_df71_d31f_c190,
    0x782e_8e19_cfa2_1ce1,
    0x7a07_1f90_6f98_311b,
    0x8d08_99ce_5fcf_72a7,
    0x9523_3550_c259_a69e,
    0x962a_7cfc_5520_cf4f,
    0x9c15_f00b_c280_65f6,
    0xa998_3f75_e1e9_74a1,
    0xab8b_d5a9_904b_af76,
    0xb461_7349_31c9_23ed,
    0xb90a_d53e_a8b0_86b0,
    0xc5c4_a7e3_1b5a_a399,
    0xd193_4235_b4c1_a802,
    0xdafa_edf3_b3cf_3c09,
    0xe510_f34f_4e2a_badb,
    0xe71c_92f2_a86c_8760,
    0xfb25_1bdc_3c45_0bd3,
];

#[test]
fn split_joins_names_its_programs() {
    for list in [SPLIT_PROGRAMS, SPLIT_RAYMARCHED] {
        assert!(list.windows(2).all(|w| w[0] < w[1]), "sorted, each once");
    }
    assert!(SPLIT_RAYMARCHED.len() == 33);
    let (probe, march, other) = (SPLIT_PROGRAMS[0], SPLIT_RAYMARCHED[0], 1);
    let named = |word| {
        let asked = split_word(word);
        [probe, march, other].map(|h| split_named(asked, h))
    };
    assert!(
        named(None) == [false; 3]
            && named(Some("0")) == [false; 3]
            && named(Some("x")) == [false; 3]
    );
    assert!(named(Some("1")) == [true, false, false]);
    assert!(named(Some(" 2 ")) == [true, true, false]);
    assert!(split_word(Some("all")) == SPLIT_ALL);
}

/// Which programs have their loops closed by a jump tested against the iteration limit at a way out of their own
/// (`lower`'s `fold_limits`) instead of at the jump, by a second way out to the program's end. `JAXE_LOOP_FOLD`:
/// Default to light gathers, the wind/fire mesh, the group programs with a barrier
/// ([`loop_fold_barriers`]) and the programs `JAXE_SPLIT_JOINS` names. `lights` selects only the light
/// gathers and those, `all` selects every program, and `0` disables folding. Part of the cache key
/// ([`crate::SWITCHES`]).
pub fn loop_fold() -> bool {
    match loop_fold_asked() {
        0 => false,
        2 => true,
        // (a lane that leaves the program at a jump's limit parts from the wave for good: every
        // branch after it is per lane for the host's compiler)
        _ if split_named(split_asked(), by_hash::current_hash()) => true,
        3 if by_hash::current_hash() == WIND_FIRE_MESH => true,
        _ => FOLDED_PROGRAMS
            .binary_search(&by_hash::current_hash())
            .is_ok(),
    }
}

/// With `JAXE_LOOP_FOLD` unset, a mesh or compute program with an `s_barrier` has its loops
/// folded too (`lower`'s `fold_limits`). A lane the limit stopped at the jump left the program
/// and never reached the group barrier after the loop, and the group's other lanes waited there
/// for it until Windows reset the card (0x887A0006 in an indirect mesh draw, mesh
/// 42b6510162772158, with `JAXE_MESH_COUNTS=exact` keeping a barrier before the output counts).
/// The wind/fire mesh is one case of it.
pub fn loop_fold_barriers() -> bool {
    loop_fold_asked() == 3
}

fn loop_fold_asked() -> u8 {
    static ASKED: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| {
        match std::env::var("JAXE_LOOP_FOLD")
            .ok()
            .as_deref()
            .map(str::trim)
        {
            Some("0") | Some("off") => 0,
            Some("all") | Some("1") => 2,
            Some("lights") => 1,
            _ => 3,
        }
    })
}

/// The light gather's programs (`Gather_Classified_*`, by their hash as the logs name it): with the iteration
/// limit at the jump back, the host's compiler kept the whole program's values live in each loop (192 VGPRs where
/// 144 do on AMD), the slow 20 ms passes. Sorted, for [`loop_fold`].
const FOLDED_PROGRAMS: &[u64] = &[
    0x0184869d6e47e5fa,
    0x037ba4fa5aecbf89,
    0x0a4eca09cad151c0,
    0x26cf79a814c4a7c8,
    0x2862e80ae0bfbd1f,
    0x481d8caa494c661c,
    0x5d31643ffcd84085,
    0x756fa3f4e4b4e935,
    0x776d835da5ffa646,
    0x7c1419b5888b6d38,
    0x84eafa50504bc9ef,
    0x85f8e9aba7fde2a6,
    0x87df99711607dd60,
    0x8a7b68076089f7a8,
    0x8bbcbda6008eaa37,
    0x90f66a7ce8cd6085,
    0x915ed81ea580a276,
    0x919bafe017d59512,
    0x9c6637ef8c1f1d96,
    0xa76402b7158613cf,
    0xb3077d23eaff71b8,
    0xb4939788e50c1ed7,
    0xbba90b2f0ff2eada,
    0xbc6ca78d5425c179,
    0xc33149466b5352ed,
    0xc7feccae4e01e454,
    0xce30cb330ef34306,
    0xdb18772fff8e2c62,
    0xdd1a1a8167ae636e,
    0xdf3aef23e6df0b24,
    0xe5008781a83e9e6d,
    0xede59e0c382bd4d9,
];

/// The clean-up passes that run over a translated program before it is
/// written (`bitcode::opt`): a set of that module's pass bits. Every pass
/// is exact, so the switch is for telling a translator fault from a
/// clean-up fault, and for measuring what the clean-up is worth.
/// `JAXE_SHADER_OPT`:
/// - unset: every pass.
/// - `0`: none (the module as the lowering made it).
/// - a number (decimal or `0x` hex): those passes; 1 dead code, 2 constants
///   and identities, 4 one instruction for one value, 8 what a branch taken
///   says about its condition, 16 one read for one place within a block,
///   32 a first-lane read of two host waves without the round that asks
///   which half has a lane (where every lane has one).
///   64 one read for one place of a buffer the program cannot change,
///   over the blocks above it.
/// - with the passes, bits that are not passes, each off unless given:
///   [`OPT_NATIVE_F16`] (128), [`OPT_PLAIN_LEGACY_MUL`] (256),
///   [`OPT_SCRUBBED_LEGACY_MUL`] (512), [`OPT_MINMAX_CONST`] (1024),
///   [`OPT_PLAIN_MINMAX`] (2048), [`OPT_MINMAX_EQUAL`] (4096). `0xff`: every
///   pass and native 16-bit
///   rounding.
///
/// Part of the translation: the shader cache keys on it (`jaxe-gpu`'s
/// does), so a run with an extra bit keeps translations of its own.
pub fn shader_opt() -> u32 {
    by_hash::glass_opt::active().unwrap_or_else(base_shader_opt)
}

fn base_shader_opt() -> u32 {
    static PASSES: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    let asked =
        *PASSES.get_or_init(|| parse_shader_opt(std::env::var("JAXE_SHADER_OPT").ok().as_deref()));
    // A host device without native 16-bit operations: the rounding on the bits.
    let mut bits = if HOST_NATIVE_16BIT.load(std::sync::atomic::Ordering::Relaxed) == NO {
        asked & !OPT_NATIVE_F16
    } else {
        asked
    };
    // On an AMD card the exact float maximum and minimum by a float compare
    // (a compare + a select on the bits) is the form the driver dies on: the
    // device is removed a few seconds into the run and every shader after it
    // is refused. The same exact minimum and maximum with the two-zeros test
    // skipped where one source is a non-zero constant (bit 1024) gives the
    // same result and the same speed without that form.
    if lower::host_is_amd() {
        // The AMD driver dies on the float-compare-and-select form (bit 4096):
        // on RDNA the ordered float equal has no single instruction, so the
        // driver expands it into a compare and a NaN-suppression, and with
        // the float select that follows the DXIL->ISA path mishandles it.
        // On RDNA the card's own v_max_f32/v_min_f32 is the console's, so the
        // form is not needed at all there; on an older AMD card the exact form
        // with the test on the bits is used, with the two-zeros test skipped
        // where one source is a non-zero constant (bit 1024).
        bits &= !OPT_MINMAX_EQUAL;
        if lower::host_rdna() == 0 {
            bits |= OPT_MINMAX_CONST;
        }
    }
    bits
}

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]): the console's 16-bit float results
/// rounded to nearest even by the host's own conversion, `fptrunc` to a native
/// 16-bit `half` (shader model 6.2 16-bit types, `D3D12_OPTIONS4`
/// `Native16BitShaderOpsSupported`), in place of the rounding on the bits
/// (`lower` `f16_bits`, some 40 integer instructions a result). The same bits
/// for every value but a NaN's payload (a NaN either way): the conversion
/// rounds to nearest even, keeps 16-bit denormals (native 16-bit types never
/// flush them), and an f32 denormal rounds to a zero of its sign either way.
/// Rounding toward zero stays on the bits: `fptrunc` has no rounding mode.
/// Only where the host device runs native 16-bit operations
/// ([`set_host_native_16bit`]); else the bit is dropped from [`shader_opt`].
pub const OPT_NATIVE_F16: u32 = 128;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), for measuring, not exact: the
/// console's legacy multiply (`v_mul_legacy_f32`, `0 × anything = 0`) as the
/// plain product (`0 × inf` is NaN then), without the compares and select of
/// its exact form, to tell what that form costs the card.
pub const OPT_PLAIN_LEGACY_MUL: u32 = 256;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]): the console's legacy multiply
/// (`0 × anything = 0`) as the plain product where that is not a NaN, else +0
/// (an ordered compare of the product with itself and a select, in place of a
/// compare of each source with zero, their or and a select). The legacy rule
/// for every source without a NaN: a product with a zero source is a NaN only
/// where the other is an infinity, and that is +0 here as there; a nonzero
/// product, an infinity among them, is the plain one. Differs where a source is
/// a NaN and the other is not zero (a NaN there, +0 here: a NaN is never made
/// where the console has none), and in the sign of a zero product (-0 here
/// where a zero source and a negative other make one; +0 there).
/// [`OPT_PLAIN_LEGACY_MUL`] goes first where both are given.
pub const OPT_SCRUBBED_LEGACY_MUL: u32 = 512;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), exact: the console's float
/// maximum and minimum (`v_max_f32` and kin, where -0 orders below +0) as the
/// plain FMax/FMin, without the test for two zeros, where one source is a
/// constant that is not a zero: two zeros of different signs never meet there,
/// and FMax/FMin give the same as the console for every other pair (a NaN
/// source gives the other source on both).
pub const OPT_MINMAX_CONST: u32 = 1024;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), for measuring, not exact: every
/// float maximum and minimum as the plain FMax/FMin. Differs only in the sign
/// of a zero result where the sources are +0 and -0 (either here).
pub const OPT_PLAIN_MINMAX: u32 = 2048;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), exact: the console's float
/// maximum and minimum with the two-zeros test asked of the sources as floats
/// (`a == b`) instead of on their bits. Where they are equal, the result is
/// their bits joined (and for a maximum, or for a minimum), which is the value
/// itself, or of +0 and -0 the console's pick (+0 for a maximum, -0 for a
/// minimum); elsewhere FMax/FMin, which no zero pair reaches. A NaN is equal to
/// nothing, so it takes FMax/FMin as before. Two operations fewer than the test
/// on the bits. Where the host's compare flushes f32 denormals, a denormal
/// equal to a zero gives the zero of the console's pick as read by any float
/// operation (the bits test left that to FMax/FMin's choice).
pub const OPT_MINMAX_EQUAL: u32 = 4096;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), with [`OPT_NATIVE_F16`]: an
/// f16's bits widened to f32 (`legacyF16ToF32`) as a native `half` extended
/// (`fpext`). Every half is exact in f32 either way; the host's compiler sees
/// the 16-bit value and may do 16-bit arithmetic where the f32 result is
/// narrowed again and the f32 operation on halves rounds the same.
pub const OPT_F16_WIDEN: u32 = 32768;

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), with [`OPT_NATIVE_F16`]: the
/// native `fptrunc` made to round to nearest even on every host. D3D lets a
/// host's f32 -> f16 conversion round toward zero, and AMD's does (its
/// compiler sets the 16-bit rounding to zero for `fptrunc`): one half-ulp off
/// the console's rounding in about half the results. Here the magnitude is
/// converted by the host, then raised one step where the rest is over half
/// the step to the next half, or exactly half and the half is odd. Right for
/// a conversion toward zero and one to nearest even (which never needs the
/// step); a half denormal's step is the smallest half; the largest finite
/// half's next is 65536 (an overflow to nearest is infinity); an infinity or
/// a NaN takes no step (their rest is a NaN).
pub const OPT_F16_RNE: u32 = 131072;

/// The float forms in use on this host: the ones the host's own instructions
/// give the console's results with (none off RDNA). This is the EFFECTIVE
/// value, what the translation really used - it belongs in the shader
/// cache's key, so a translation made for one host's forms is not served to
/// another.
pub fn host_rdna_float() -> u32 {
    lower::host_rdna()
}

/// The float forms the host's own instructions give the console's results
/// on, when the host is an AMD RDNA card. The bits of [`rdna`]: what was
/// asked for, before the host is known.
pub fn rdna_float() -> u32 {
    static FORMS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *FORMS.get_or_init(|| {
        let asked = std::env::var("JAXE_RDNA_FLOAT").ok();
        let forms = match asked.as_deref().map(str::trim) {
            Some("0") => 0,
            Some("all") | Some("15") => rdna::ALL,
            Some(text) => text
                .parse::<u32>()
                .ok()
                .map(|n| n & rdna::ALL)
                .unwrap_or(rdna::EXACT),
            None => rdna::EXACT,
        };
        forms
    })
}

/// The forms that give the console's results on RDNA.
pub mod rdna {
    /// `v_max_f32` / `v_min_f32`: the host's FMax/FMin, without spelling out
    /// the order of -0 and +0 (RDNA's instruction keeps it).
    pub const MAX_MIN: u32 = 1;
    /// `v_mul_legacy_f32`: the plain product where a factor is a finite number
    /// (can give -0 for the console's +0; not exact, so not on by default).
    pub const LEGACY: u32 = 2;
    /// `v_med3_f32` between two constants: a clamp.
    pub const MED3: u32 = 4;
    /// `v_fract_f32`: the host's Frc as it is (RDNA's stops below 1.0).
    pub const FRACT: u32 = 8;
    /// The forms that give the console's results on RDNA: the default.
    pub const EXACT: u32 = MAX_MIN | MED3 | FRACT;
    /// Every form.
    pub const ALL: u32 = 15;
}

/// Whether native 16-bit rounding is corrected to nearest even
/// ([`OPT_F16_RNE`]).
pub(crate) fn f16_rne() -> bool {
    shader_opt() & OPT_F16_RNE != 0
}

/// A bit of `JAXE_SHADER_OPT` ([`shader_opt`]), with [`OPT_NATIVE_F16`]: the
/// console's f16 add, subtract and multiply (`v_add_f16`, `v_sub_f16`,
/// `v_subrev_f16`, `v_mul_f16`) as native `half` operations where MODE rounds
/// 16-bit results to nearest even and the instruction has no output modifier
/// or clamp. Exact: an f32 has more than twice an f16's precision plus two
/// bits, so the f32 operation on two halves rounded once to f16 (the
/// translation without this bit) is the f16 operation rounded once; f16
/// denormals are kept by both (native 16-bit types never flush them), and no
/// f32 result of two halves is an f32 denormal. abs/neg source modifiers act on
/// the sign bit, as the console's do.
pub const OPT_F16_OPS: u32 = 65536;

/// Native scalar and packed half multiply-add. Separate from the binary
/// operations because the widened fallback can round the sum twice.
pub const OPT_F16_MAD: u32 = 1 << 24;

pub(crate) fn f16_mad() -> bool {
    const REQUIRED: u32 = OPT_NATIVE_F16 | OPT_F16_OPS | OPT_F16_MAD;
    shader_opt() & REQUIRED == REQUIRED
}

/// Whether f16 add, subtract and multiply are native `half` operations
/// ([`OPT_F16_OPS`]).
pub(crate) fn f16_ops() -> bool {
    shader_opt() & (OPT_F16_OPS | OPT_NATIVE_F16) == OPT_F16_OPS | OPT_NATIVE_F16
}

thread_local! {
    /// Maxima and minima made in [`OPT_MINMAX_EQUAL`]'s form on this thread since
    /// [`take_minmax_equal_made`] last read them.
    static MINMAX_EQUAL_MADE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The maxima and minima translations on this thread made in [`OPT_MINMAX_EQUAL`]'s
/// form since the last call: the host names the programs that have them where the
/// card fails (`jaxe-gpu`'s `minmax_watch`).
pub fn take_minmax_equal_made() -> u32 {
    MINMAX_EQUAL_MADE.with(|made| made.replace(0))
}

/// One maximum or minimum made in [`OPT_MINMAX_EQUAL`]'s form ([`take_minmax_equal_made`]).
pub(crate) fn count_minmax_equal() {
    MINMAX_EQUAL_MADE.with(|made| made.set(made.get().saturating_add(1)));
}

/// The bits of `JAXE_SHADER_OPT` that are not passes.
const OPT_EXTRA: u32 = OPT_NATIVE_F16
    | OPT_PLAIN_LEGACY_MUL
    | OPT_SCRUBBED_LEGACY_MUL
    | OPT_MINMAX_CONST
    | OPT_PLAIN_MINMAX
    | OPT_MINMAX_EQUAL
    | OPT_F16_WIDEN
    | OPT_F16_RNE
    | OPT_F16_OPS
    | OPT_F16_MAD;

/// Whether the host device runs native 16-bit operations: not told (the
/// offline translator: taken as yes), yes, no.
static HOST_NATIVE_16BIT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const NO: u8 = 2;

/// Tells the translator whether the host device runs native 16-bit
/// operations (`D3D12_OPTIONS4` `Native16BitShaderOpsSupported`), before the
/// first translation ([`OPT_NATIVE_F16`]).
pub fn set_host_native_16bit(on: bool) {
    HOST_NATIVE_16BIT.store(
        if on { 1 } else { NO },
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Whether 16-bit float results are rounded by the host's conversion
/// ([`OPT_NATIVE_F16`]).
pub(crate) fn native_f16() -> bool {
    shader_opt() & OPT_NATIVE_F16 != 0
}

/// `JAXE_SHADER_OPT`'s value; every pass when it is unset or
/// unreadable.
fn parse_shader_opt(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    // Unset: every pass of jaxe's own optimizer; larp-amd's (bitcode::opt::NEW) only when asked for.
    parsed.map_or(bitcode::opt::ALL & !(bitcode::opt::NEW | bitcode::opt::NEW_PASSES), |n| n & (bitcode::opt::ALL | OPT_EXTRA))
}

/// `JAXE_SHADER_LOOP_LIMIT`'s value; the default when it is unset,
/// unreadable or 0.
fn parse_loop_limit(value: Option<&str>) -> u32 {
    let parsed = value
        .map(str::trim)
        .and_then(|v| match v.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => v.parse().ok(),
        });
    match parsed {
        Some(n) if n > 0 => n,
        _ => lower::LOOP_LIMIT,
    }
}

/// The digest D3D12 checks in a DXBC container's header (bytes 4..20): the
/// hash of the container's bytes from 20 on, as translations carry it
/// (`container::hash`). For containers made elsewhere (shader replacement).
pub fn container_digest(container: &[u8]) -> [u8; 16] {
    container::hash(container.get(20..).unwrap_or_default())
}

/// A translated shader and what the host binds for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostShader {
    pub stage: HwStage,
    /// The DXIL container, hashed as D3D12 expects.
    pub dxil: Vec<u8>,
    /// The user-data dwords the shader reads.
    pub user_data: Vec<UserData>,
    /// Immediate samplers: the four sampler words of `s<n>`.
    pub samplers: Vec<[u32; 4]>,
    /// The same samplers decoded, `s<n>` at position n: the static sampler
    /// descriptions the host's root signature declares.
    pub static_samplers: Vec<StaticSampler>,
    /// Root CBVs the shader reads: root parameter indices, each bound as
    /// `b<index>` in [`ROOT_CBV_SPACE`].
    pub root_cbvs: Vec<u8>,
    /// Root SRVs (raw buffers) the shader reads: `t<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_srvs: Vec<u8>,
    /// Root UAVs (raw buffers) the shader reads or writes: `u<index>` in
    /// [`ROOT_CBV_SPACE`].
    pub root_uavs: Vec<u8>,
    /// Heap descriptors that can be selected from root state at bind time.
    pub root_indexed_views: Vec<crate::resource::RootIndexedView>,
    /// Table descriptors (root parameter, dword in the table), in order,
    /// whose buffer the shader moves sixteen bits a channel through as
    /// unsigned integers, through an unsigned handle: every access through
    /// the place is a d16
    /// typed access (`buffer_load_format_d16_*`, `buffer_store_format_d16_*`)
    /// or a format load whose result the code reads only as halves, and the
    /// program picks nothing from that table at run time. On the console
    /// those 16 bits move as they are through a 16-bit integer view (the
    /// title's `R16G16B16A16_UINT` and `R16_UINT` buffers) and a 16-bit
    /// float one alike; an unsigned view carries them unchanged, and the
    /// host shows a 16-bit float or signed buffer view at these places as
    /// the unsigned format of the same layout. This list also records a
    /// packed 32-bit fog coordinate when lowered as an integer. The stage
    /// plan distinguishes that entry with [`fog_coordinate`].
    pub half_views: Vec<(u8, u32)>,
    /// The accesses lowered so, for the log.
    pub half_accesses: u32,
    /// A console wave64 compute program run as two host waves of 32 that meet at a group
    /// barrier around its LDS accesses (`lower::Lower::split_lds`): the meetings made, and
    /// those left out where no LDS write can lie since the halves last met
    /// (`lower::lds_left_out`). Zero for every other program.
    pub lds_meetings: [u32; 2],
    /// The tables' constant views the program reads, each one it loads from
    /// a fixed place in a table ([`SLOT_TABLES`]): root parameter, dword of
    /// the view in its table, the end of the bytes it reads there at
    /// offsets fixed in its code, and the number of its reads at offsets
    /// the code computes. For the host's diagnostics: the reads past a
    /// view's size.
    pub constant_reads: Vec<(u8, u32, u32, u32)>,
    /// The table entries (root parameter, entry) whose dword the program
    /// takes as a view's heap slot alone: it reads the view's descriptor as
    /// numbers (its size), reads or writes the view through a handle that
    /// is no raw shader view's, or (for the programs
    /// `by_hash::BOUNDED_SCALAR_READS` names) needs its bounds for a scalar
    /// buffer read at an offset the code computes. With
    /// [`EVERY_ENTRY`] for the entry: any entry of the table (it reaches
    /// the table for such a use at a place its code does not fix). At
    /// every other entry the host may name a buffer view's bytes where they
    /// lie in place of a view ([`BYTES_IN_HEAP`]): the program makes only
    /// raw handles of it, which take the dword either way, or none.
    pub slot_views: Vec<(u8, u32)>,
    /// Populated when a mesh program (`HwStage::Ms`) was translated as a
    /// compute shader for GPUs without hardware mesh shaders.
    pub mesh_emu: Option<MeshEmu>,
}

/// The entry of [`HostShader::slot_views`] that stands for every entry of
/// its table.
pub const EVERY_ENTRY: u32 = u32::MAX;

impl HostShader {
    /// Size of the user-data buffer the shader declares, in dwords (a
    /// multiple of 4; 0 when it reads none). Root constants must cover it.
    pub fn user_data_dwords(&self) -> u32 {
        let n = self
            .user_data
            .iter()
            .map(|u| u.index + 1)
            .max()
            .unwrap_or(0);
        n.next_multiple_of(4)
    }
}

/// One dword of user data and the root parameter that fills it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UserData {
    /// Dword in the user-data buffer (the console's user-data index).
    pub index: u32,
    /// Root parameter index in the title's root signature.
    pub slot: u8,
    /// `Constants` or `Table` (see the module notes for the value).
    pub root: RootType,
    /// Dword within the parameter.
    pub dword: u32,
}

/// Build an uncached diagnostic variant. The host must bind a raw UAV with four
/// u32 counters at `slot` for the lifetime of every pipeline using this variant.
pub fn translate_mesh_probe(container: &[u8], slot: u32) -> Result<HostShader, ShaderError> {
    lower::with_mesh_probe(slot, || translate(container))
}

/// Translates the vertex, pixel, compute or mesh program of a console
/// shader container.
pub fn translate(container: &[u8]) -> Result<HostShader, ShaderError> {
    let first = translate_for_host(container);
    // A host whose widest waves are 64 lanes (AMD RDNA) runs waves of 32 too: a program
    // that does not translate for 64 lanes is translated once more with the forms for 32
    // lanes, the ones tested on NVIDIA. Every program that translates stays as it was.
    if matches!(first, Err(ShaderError::Unsupported { .. }))
        && lower::host_runs_wave64()
        && !host_uses_wave32()
    {
        if let Ok(shader) = lower::with_forced_wave32(|| translate_for_host(container)) {
            return Ok(shader);
        }
    }
    first
}

/// [`translate`] with the forms of the host's wave size (or those [`lower::with_forced_wave32`]
/// asks for).
fn translate_for_host(container: &[u8]) -> Result<HostShader, ShaderError> {
    let _zone = jaxe_tracy::zone!("shader: translate");
    let c = Container::parse(container)?;
    let native = translated_program(&c)?;
    let p = crate::spill::build(&native)?;
    // Host ray queries in place of listed structure walks ([`sites`]); as before if that
    // form does not translate.
    if let Some(q) = sites::substituted(&c, &native, &p) {
        match translate_built(&c, &native, &q) {
            Ok(shader) => return Ok(shader),
            Err(e) => sites::note(
                by_hash::hash(&c),
                &format!("translated with its walks: {e}"),
            ),
        }
    }
    translate_built(&c, &native, &p)
}

/// [`translate`] of a pixel program's container, as the variant that takes the
/// quad sample mask: the program begins by killing every pixel whose bit of the
/// [`USER_QUAD_MASK`] dword is clear, and is depth-tested after it runs
/// (`lower::with_quad_mask`). Programs of other stages translate as by [`translate`].
pub fn translate_quad_masked(container: &[u8]) -> Result<HostShader, ShaderError> {
    lower::with_quad_mask(|| translate(container))
}

/// The pixel stage of the quad mask variant of a pipeline that has none (depth or
/// stencil only): it reads the position the first stage writes (`first`, its
/// translation's container, at the same row of its signature), kills the pixels
/// whose bit of the [`USER_QUAD_MASK`] dword is clear and writes no target.
pub fn quad_mask_ps(first: &[u8]) -> Result<HostShader, ShaderError> {
    let c = Container::parse(first)?;
    let outputs = match c.part(FourCC::OSG1) {
        Some(part) => signature(part.data)?,
        None => Vec::new(),
    };
    let mut position = outputs
        .into_iter()
        .find(|e| e.kind == 3)
        .ok_or(ShaderError::Malformed(
            "a first stage that writes no position",
        ))?;
    position.interp = 4;
    position.usage = 0;
    let mut s = shader::Shader::new(true);
    s.inputs = vec![position];
    let b = s.entry;
    let h = s.user_data_handle();
    s.user_data = 1;
    let row = s.m.i32(0);
    let r = s.op(
        b,
        "cbufferLoadLegacy.i32",
        bitcode::Attr::ReadOnly,
        s.t.cbuf_ret,
        59,
        &[h, row],
    );
    let mask = s.m.extract(b, r, 0);
    s.kill_by_quad_mask(b, 0, mask);
    s.m.terminate(b, bitcode::Term::Ret);
    Ok(HostShader {
        stage: HwStage::Ps,
        dxil: s.finish(),
        user_data: vec![UserData {
            index: 0,
            slot: 0,
            root: RootType::Other(USER_QUAD_MASK),
            dword: 0,
        }],
        samplers: Vec::new(),
        static_samplers: Vec::new(),
        root_cbvs: Vec::new(),
        root_srvs: Vec::new(),
        root_uavs: Vec::new(),
        root_indexed_views: Vec::new(),
        half_views: Vec::new(),
        half_accesses: 0,
        constant_reads: Vec::new(),
        slot_views: Vec::new(),
        lds_meetings: [0; 2],
        mesh_emu: None,
    })
}

/// The program of `c` that [`translate`] translates: its vertex, pixel, compute or mesh
/// program.
fn translated_program(c: &Container) -> Result<NativeProgram, ShaderError> {
    let dxil = c
        .part(FourCC::DXIL)
        .ok_or(ShaderError::Malformed("no DXIL part"))?;
    crate::native_programs(dxil.data)?
        .into_iter()
        .find(|p| {
            matches!(
                p.stage,
                HwStage::Vs | HwStage::Ps | HwStage::Cs | HwStage::Ms
            )
        })
        .ok_or(ShaderError::Unsupported {
            offset: 0,
            what: "a container without a vertex, pixel, compute or mesh program",
        })
}

/// Whether [`translate`] of `container` can differ between builds with and without the
/// `diagnostics` feature: in a diagnostics build, for a program with a site with a candidate body
/// in [`sites`]' table, which such a build counts ([`sites::counted`], for no other program).
/// The translation reads the feature nowhere else but in [`loop_limit`], whose value is a setting
/// of its own. The shader cache keys on it.
pub fn differs_by_diagnostics(container: &[u8]) -> bool {
    sites::counted()
        && Container::parse(container).is_ok_and(|c| sites::has_bodies(by_hash::hash(&c)))
}

/// [`translate`] of the program built. A pixel program whose killed lanes go on with their
/// quad ([`structure::live_quad_sources`]) and does not translate so is translated with every
/// lane going on past the kill ([`lower::with_kills_going_on`]), and only if that does not
/// translate either with them leaving at the kill ([`structure::without_live_quads`]).

/// What `JAXE_NO_LIVE_QUADS` says of the pixel programs whose killed lanes go on with
/// their quad.
///
/// The console's form: a killed lane stays with its quad until the export. On AMD cards
/// under Windows that form removed the device seconds after entering the world
/// (`0x887A0006`, exit `-2005270523`; #353, #430): its kill reads the live bit of the
/// four lanes of the quad (`isHelperLane`, four `QuadReadLaneAt`), and the lanes of a quad
/// without a live lane leave there (`discard`, `ret`). Several programs of that form each
/// did it alone, and with every one in the other form the world ran on.
///
/// The other form is the one a program falls back to when the first does not translate:
/// a killed lane is no quad partner past the kill, so derivatives at the edge of an
/// alpha-tested surface can differ.
#[derive(Debug, Clone, PartialEq, Eq)]
enum NoLiveQuads {
    /// Not set, or not readable: every such program on an AMD host under Windows, none on
    /// another (nor under Wine, [`live_quads_host`]).
    ByHost,
    /// `0`, `off`, `none`, `false`, `no`.
    None,
    /// `1`, `on`, `all`, `true`, `yes`, also as one entry of a list (`all,<hash>`).
    All,
    /// A list of program hashes (16 hex digits each, `0x` before them allowed, by commas), in order.
    Named(Vec<u64>),
}

/// The words for every program and for none, as `JAXE_NO_LIVE_QUADS` takes them (case aside).
const NO_LIVE_QUADS_ALL: [&str; 5] = ["1", "on", "all", "true", "yes"];
const NO_LIVE_QUADS_NONE: [&str; 5] = ["0", "off", "none", "false", "no"];

/// [`NoLiveQuads`] of a `JAXE_NO_LIVE_QUADS` value, and the entries of a list that are no
/// program hash and no word for every program, as written (for the log,
/// [`no_live_quads_unread`]).
fn read_no_live_quads(value: Option<&str>) -> (NoLiveQuads, Vec<String>) {
    let v = value.map(str::trim).unwrap_or_default();
    let word = v.to_ascii_lowercase();
    if word.is_empty() {
        return (NoLiveQuads::ByHost, Vec::new());
    }
    if NO_LIVE_QUADS_NONE.contains(&word.as_str()) {
        return (NoLiveQuads::None, Vec::new());
    }
    if NO_LIVE_QUADS_ALL.contains(&word.as_str()) {
        return (NoLiveQuads::All, Vec::new());
    }
    let hash = |h: &str| {
        let digits = h
            .strip_prefix("0x")
            .or_else(|| h.strip_prefix("0X"))
            .unwrap_or(h);
        (digits.len() == 16)
            .then(|| u64::from_str_radix(digits, 16).ok())
            .flatten()
    };
    let (mut named, mut unread, mut all) = (Vec::new(), Vec::new(), false);
    for entry in v.split(',').map(str::trim).filter(|h| !h.is_empty()) {
        if NO_LIVE_QUADS_ALL.contains(&entry.to_ascii_lowercase().as_str()) {
            all = true;
        } else if let Some(h) = hash(entry) {
            named.push(h);
        } else {
            unread.push(entry.to_owned());
        }
    }
    let asked = if all {
        // Every program: the hashes beside it name some of them.
        NoLiveQuads::All
    } else if named.is_empty() || !unread.is_empty() {
        // An entry that is no hash: as not set, so an AMD host keeps its default.
        NoLiveQuads::ByHost
    } else {
        named.sort_unstable();
        named.dedup();
        NoLiveQuads::Named(named)
    };
    (asked, unread)
}

impl NoLiveQuads {
    /// Whether the pixel program `hash` is translated with its killed lanes leaving at the kill.
    fn takes(&self, host_amd: bool, hash: u64) -> bool {
        match self {
            NoLiveQuads::ByHost => host_amd,
            NoLiveQuads::None => false,
            NoLiveQuads::All => true,
            NoLiveQuads::Named(named) => named.binary_search(&hash).is_ok(),
        }
    }

    /// What the translation cache keys: nothing when no program is taken, so the keys of
    /// the hosts and runs it changes nothing for stay as they were.
    fn key(&self, host_amd: bool) -> Option<String> {
        match self {
            NoLiveQuads::ByHost => host_amd.then(|| "all".to_owned()),
            NoLiveQuads::None => None,
            NoLiveQuads::All => Some("all".to_owned()),
            NoLiveQuads::Named(named) => Some(
                named
                    .iter()
                    .map(|h| format!("{h:016x}"))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
        }
    }
}

/// `JAXE_NO_LIVE_QUADS` as read (for the translation cache's key and the log).
fn no_live_quads_read() -> &'static (NoLiveQuads, Vec<String>) {
    static ASKED: std::sync::OnceLock<(NoLiveQuads, Vec<String>)> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| read_no_live_quads(std::env::var("JAXE_NO_LIVE_QUADS").ok().as_deref()))
}

fn no_live_quads() -> &'static NoLiveQuads {
    &no_live_quads_read().0
}

/// The entries of `JAXE_NO_LIVE_QUADS` that were not read (no program hash, no word for
/// every program), as written: for the log.
pub fn no_live_quads_unread() -> &'static [String] {
    &no_live_quads_read().1
}

/// `JAXE_NO_LIVE_QUADS` as it comes out on this host, for the translation cache's key and
/// the log: `all`, a list of hashes, or nothing.
pub fn no_live_quads_key() -> Option<String> {
    no_live_quads().key(live_quads_host())
}

/// `JAXE_KILLS_GO_ON`: the pixel programs whose killed lanes go on with their quad that
/// are translated with every lane going on past the kill, the killed ones until the
/// export. Read as `JAXE_NO_LIVE_QUADS` is (`0`, `all`, a list of program hashes); unset,
/// every such program on an AMD host under Windows ([`live_quads_host`]), none on another.
/// It wins over `JAXE_NO_LIVE_QUADS` for the programs it takes.
///
/// The AMD default: 12.13.1 sent those programs straight to the second form (killed lanes
/// leave at the kill), which loses the derivatives at the edge of alpha-tested foliage
/// ("box lines" / blocky outlines above the trees against the sky). This form keeps them
/// for most shaders. Six programs on AMD Windows drivers default to immediate discard.
///
/// A third form beside the two of [`NoLiveQuads`]: as the first, a lane that goes on past
/// a kill has its quad partners, so a sample past the kill has its derivatives; as the
/// second, no lane reads the live bits of its quad (`isHelperLane`, four
/// `QuadReadLaneAt`) and none leaves at the kill: the two things the first form does where
/// the AMD Windows driver removed the device (#353).
fn kills_go_on() -> &'static NoLiveQuads {
    static ASKED: std::sync::OnceLock<NoLiveQuads> = std::sync::OnceLock::new();
    ASKED.get_or_init(|| read_kills_go_on(std::env::var("JAXE_KILLS_GO_ON").ok().as_deref()))
}

/// [`NoLiveQuads`] of a `JAXE_KILLS_GO_ON` value: read as `JAXE_NO_LIVE_QUADS` is.
fn read_kills_go_on(value: Option<&str>) -> NoLiveQuads {
    read_no_live_quads(value).0
}

// VGLALALA/vodka-rdna #63, plus the fire variant observed in this branch
// and skuza-oss/vodka #1462. Keep explicit overrides for comparison.
const AMD_DISCARD: [u64; 6] = [
    0x35df_f737_5942_8365,
    0x43fc_2af1_f709_20f1,
    0x59b1_ba49_4f18_c894,
    0xb375_6505_5f2f_7d3b,
    0xb8ca_32a6_899b_87fb, // PS_OctaSLODFireReZ
    0xc10e_7d95_d826_6d2a,
];

fn discard_exception(mode: &NoLiveQuads, amd_windows: bool, hash: u64) -> bool {
    amd_windows
        && matches!(mode, NoLiveQuads::ByHost)
        && (AMD_DISCARD.contains(&hash) || tinted_glass(hash))
}

// LiquidChrist, skuza-oss/vodka #1928. Keep the RX 6000 lane policy and
// explicit kill/quad selections intact. Only this program keys separately.
fn tinted_glass(hash: u64) -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    hash == 0xc5d4_ff74_b695_d1f2
        && *ENABLED.get_or_init(|| {
            !std::env::var("JAXE_TINTED_GLASS_FIX").is_ok_and(|s| s.trim() == "0")
        })
        && live_quads_host()
        // The byte-offset capability can be missing on newer GPUs too.
        && !RX6000.load(std::sync::atomic::Ordering::Relaxed)
        && matches!(kills_go_on(), NoLiveQuads::ByHost)
        && matches!(no_live_quads(), NoLiveQuads::ByHost)
}

/// Whether the default Radeon workaround selects immediate discard for this program.
pub fn amd_immediate_discard(hash: u64) -> bool {
    let host = live_quads_host();
    !guard_pixel_lanes()
        && discard_exception(kills_go_on(), host, hash)
        && no_live_quads().takes(host, hash)
}

static RX6000: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Use the actual adapter, independently of any forced profile or VRS setting.
pub fn set_host_rx6000(on: bool) {
    RX6000.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// The launcher requests the combined guard on RX 6000. Check the actual
/// device as well: prewarm, a saved profile and Play can use different GPUs.
pub fn rx6000_live_lanes() -> bool {
    static REQUESTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REQUESTED.get_or_init(|| {
        std::env::var("JAXE_RX6000_LIVE_LANES").is_ok_and(|s| s.trim() == "1")
    }) && RX6000.load(std::sync::atomic::Ordering::Relaxed)
        && live_quads_host()
        && lower::host_is_rdna2()
}

/// Explicit legacy policies still select the old paths for comparisons.
pub fn guard_pixel_lanes() -> bool {
    rx6000_live_lanes()
        && heap_first_lane()
        && matches!(kills_go_on(), NoLiveQuads::ByHost)
        && matches!(no_live_quads(), NoLiveQuads::ByHost)
}

fn continued_kill_key(mode: &NoLiveQuads, amd_windows: bool) -> Option<String> {
    if amd_windows && matches!(mode, NoLiveQuads::ByHost) {
        let hashes = AMD_DISCARD.map(|hash| format!("{hash:016x}")).join(",");
        return Some(format!("all-except:{hashes}"));
    }
    mode.key(amd_windows)
}

/// Effective continuation policy for the cache and startup log. An explicit
/// "all" must never reuse the AMD default translation of an excluded shader.
pub fn kills_go_on_key() -> Option<String> {
    continued_kill_key(kills_go_on(), live_quads_host())
}

/// The host [`NoLiveQuads::ByHost`] takes programs on: an AMD card under Windows only.
/// The device losses it avoids were AMD's Windows driver's (`amdxc64`); under Wine the
/// programs go to vkd3d-proton and RADV/ACO, which run the first form.
fn live_quads_host() -> bool {
    lower::host_is_amd_vendor() && !on_vkd3d()
}

fn translate_built(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
) -> Result<HostShader, ShaderError> {
    FELL_BACK.with(|f| f.set(None));
    if native.stage != HwStage::Ps {
        // Whole-quad mode is a pixel program's: no other stage has a kill that goes on.
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    let hash = by_hash::hash(c);
    let host = live_quads_host();
    let mode = kills_go_on();
    if WAXMAN.get() == Some(Waxman::Depth) {
        return lower::with_kills_going_on(|| translate_structured(c, native, p));
    }
    let guarded_kills = if guard_pixel_lanes() { live_kills(p) } else { 0 };
    if guarded_kills != 0 {
        // Keep quad neighbors for the texture derivatives after both cuts.
        // The guarded translation still selects live descriptor lanes and
        // rejects pixels at helper retirement. Retry the usual guard on error.
        if guarded_kills == 2 && by_hash::defer_alpha_clip(hash)
            && let Ok(shader) = lower::with_kills_going_on(|| translate_pixel_guarded(c, native, p))
        {
            return Ok(shader);
        }
        if rx6000_quad_edges(hash)
            && let Some(shader) = by_hash::quad_edges::translate(c, native, hash)
        {
            return Ok(shader);
        }
        // A failed optimizer trial must try the original guarded form first.
        // Its mask must not leak into the fallback or the next translation.
        if let Some(passes) = by_hash::glass_opt::passes(hash)
            && let Ok(shader) = by_hash::glass_opt::with_passes(hash, passes, || {
                translate_pixel_guarded(c, native, p)
            })
        {
            return Ok(shader);
        }
        // Keep the original per-program AMD fallback, including all six
        // immediate discards, if the guarded translation cannot be emitted.
        match translate_pixel_guarded(c, native, p) {
            Ok(shader) => return Ok(shader),
            Err(e) => FELL_BACK.with(|f| f.set(Some(e))),
        }
    }
    if mode.takes(host, hash)
        && !discard_exception(mode, host, hash)
        && !structure::live_quad_sources(p).is_empty()
    {
        // Every lane goes on past the kills; a program that does not translate so leaves at
        // them, as one that does not translate in the first form does.
        return match lower::with_kills_going_on(|| translate_structured(c, native, p)) {
            Err(e) => {
                FELL_BACK.with(|f| f.set(Some(e)));
                structure::without_live_quads(|| translate_structured(c, native, p))
            }
            r => r,
        };
    }
    if no_live_quads().takes(host, hash) && !structure::live_quad_sources(p).is_empty() {
        return structure::without_live_quads(|| translate_structured(c, native, p));
    }
    match translate_structured(c, native, p) {
        Err(e) if !structure::live_quad_sources(p).is_empty() => {
            FELL_BACK.with(|f| f.set(Some(e)));
            lower::with_kills_going_on(|| translate_structured(c, native, p))
                .or_else(|_| structure::without_live_quads(|| translate_structured(c, native, p)))
        }
        r => r,
    }
}

thread_local! {
    /// Why the last [`translate_built`] on this thread left its killed lanes leaving at the
    /// kill, if it did ([`live_quads_fell_back`]).
    static FELL_BACK: std::cell::Cell<Option<ShaderError>> = const { std::cell::Cell::new(None) };
}

/// Whether the last translation on this thread fell back to killed lanes leaving at the kill,
/// with the error of the attempt that had them go on; taken once.
pub fn live_quads_fell_back() -> Option<ShaderError> {
    FELL_BACK.take()
}

/// The kills of the last emission on this thread ([`emit`]) whose branch a lane takes by its
/// quad ([`structure::live_quad_sources`]): those where a quad with no live lane leaves, and
/// those where every lane goes on (the kill sits where a quad's lanes may be apart).
pub fn live_quads_lowered() -> [u32; 2] {
    lower::take_live_quads()
}

/// The kills of `container`'s pixel program whose killed lanes go on with their quad
/// ([`structure::live_quad_sources`]): mask operations whose result an `s_wqm` reads and whose
/// SCC a branch reads. Zero for any other program, and for one that does not build.
pub fn live_quad_kills(container: &[u8]) -> usize {
    let Ok(c) = Container::parse(container) else {
        return 0;
    };
    let Ok(native) = translated_program(&c) else {
        return 0;
    };
    if native.stage != HwStage::Ps {
        return 0;
    }
    let Ok(p) = crate::spill::build(&native) else {
        return 0;
    };
    live_kills(&p)
}

fn live_kills(p: &ir::Program) -> usize {
    let sources = structure::live_quad_sources(p);
    if sources.is_empty() {
        return 0;
    }
    let read: std::collections::HashSet<_> = p
        .blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.name().starts_with("s_cbranch_scc"))
        .filter_map(|i| i.read(ir::Reg::Scc))
        .collect();
    p.blocks
        .iter()
        .flat_map(|b| &b.insts)
        .filter(|i| i.write(ir::Reg::Scc).is_some_and(|s| read.contains(&s)))
        .filter(|i| {
            i.writes
                .iter()
                .any(|&(r, v)| matches!(r, ir::Reg::S(_)) && sources.contains(&v))
        })
        .count()
}

/// The instructions of `container`'s program that read other lanes as the console's lanes:
/// [pixel reads within a quad, compute samples with implicit derivatives, `ds_bpermute_b32` in a
/// compute wave of 64] ([`lower::lane_reads`]). Zeros for a program that does not build.
pub fn lane_reads(container: &[u8]) -> [usize; 3] {
    let Ok(c) = Container::parse(container) else {
        return [0; 3];
    };
    let Ok(native) = translated_program(&c) else {
        return [0; 3];
    };
    let Ok(p) = crate::spill::build(&native) else {
        return [0; 3];
    };
    lower::lane_reads(&p, native.stage, native.wave64)
}

/// [`translate_built`] of one structurisation.
fn translate_pixel_guarded(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
) -> Result<HostShader, ShaderError> {
    let mut st = structure::structure(p)?;
    st.prepare_helper_exits(p)?;
    let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
    let io = io::raise(p, native)?;
    emit(c, native, p, &st, &io, &res)
}

fn translate_structured(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
) -> Result<HostShader, ShaderError> {
    // Structurisation first: tracing per-lane descriptors needs it (its
    // failure is reported after the earlier stages').
    let st = structure::structure(p);
    let res = resource::track(p, &native.layout, native.stage, st.as_ref().ok())?;
    let io = io::raise(p, native)?;
    let st = st?;
    emit(c, native, p, &st, &io, &res)
}

/// Emits a program whose earlier stages already ran.
pub fn emit(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    let _zone = jaxe_tracy::zone!("shader: emit");
    ir::with_gone(by_hash::stripped_gone(c), || {
        match emit_forms(c, native, p, st, io, res) {
            // A descriptor only measured: once more with eight-dword loads taken for 2D
            // images ([`lower::with_measured_descriptors`]).
            Err(ShaderError::Unsupported { what, .. }) if what == lower::ONLY_DATA => {
                lower::with_measured_descriptors(|| emit_forms(c, native, p, st, io, res))
            }
            r => r,
        }
    })
}

/// [`emit`]: the forms tried.
fn emit_forms(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<HostShader, ShaderError> {
    // (what an earlier program's lowering on this thread left behind)
    lower::take_needs();
    lower::take_live_quads();
    // the rules of this one program, for every form of it tried below
    let _rules = by_hash::enter(by_hash::rules(c));
    let _hash = by_hash::enter_hash(by_hash::hash(c));
    // and its lowering details by its own hash ([`by_hash::Lowering`])
    let _lowering = by_hash::enter_lowering(by_hash::lowering(c));
    // A program named in [`by_hash`]: each host wave as a wave of its own, where its wave-wide
    // values are the allocation idiom's ([`lower::wave_local`]), before the form that has the
    // two host waves exchange them.
    if by_hash::rule(c) == Some(by_hash::Rule::LocalWaves)
        && native.stage == HwStage::Cs
        && native.wave64
        && host_uses_wave32()
        && lower::wave_local(p, st).is_ok()
    {
        let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
        if matches!(&local, Ok((_, wave)) if *wave != Some(64)) {
            return local.map(|(shader, _)| shader);
        }
    }
    // Only the two named compute programs can request this mask. Keep
    // wave selection and all retries on the normal path after the attempt.
    let hash = by_hash::current_hash();
    let program = || emit_program(c, native, p, st, io, res);
    let original = if native.stage == HwStage::Cs
        && let Some(passes) = by_hash::gather_opt::passes(hash)
    {
        by_hash::glass_opt::with_passes(hash, passes, program).or_else(|_| program())
    } else {
        program()
    };
    // A console wave64 compute program on a host that runs the console's waves (64 lanes,
    // AMD) refused where not every lane runs: once more without its early-outs, then
    // without its skips, as the 32-lane forms below do. Both forms are the program as it
    // is (EXEC still masks every vector instruction and effect, and a wave with no lane
    // left walks the region inert), so the cross-lane code then sits where every lane
    // runs. Only for programs that do not translate otherwise; every other program's
    // translation stays as it was. Without this, such programs (16-bit wave sums under a
    // per-lane branch, lane masks read as data) were dropped on such a host.
    if !host_uses_wave32()
        && native.stage == HwStage::Cs
        && native.wave64
        && matches!(&original, Err(ShaderError::Unsupported { what, .. }) if lower::needs_every_lane(what))
    {
        for form in [
            ir::without_early_outs(p),
            ir::without_skips(p, false),
            ir::without_skips(p, true),
        ] {
            let Some(p) = form else { continue };
            let Ok(st) = structure::structure(&p) else {
                continue;
            };
            let Ok(io) = io::raise(&p, native) else {
                continue;
            };
            let Ok(res) = resource::track(&p, &native.layout, native.stage, Some(&st)) else {
                continue;
            };
            let again = emit_program(c, native, &p, &st, &io, &res);
            if again.is_ok() {
                return again.map(|(shader, _)| shader);
            }
        }
    }
    // A console wave64 compute program on a host of 32-lane waves that
    // still needs 64 lanes, or whose cross-lane code sits where not every
    // lane runs: once more with its early-outs left out
    // ([`ir::without_early_outs`]), which is what usually keeps the whole
    // body from being a block every lane runs.
    let stuck = match &original {
        Ok((_, wave)) => *wave == Some(64),
        Err(ShaderError::Unsupported { what, .. }) => lower::needs_every_lane(what),
        Err(_) => false,
    };
    // (a mask with lanes elsewhere is only helped by the exact forms: not by each half-wave
    // on its own)
    let exact_only = matches!(&original, Err(ShaderError::Unsupported { what, .. }) if *what == lower::MASK_ELSEWHERE);
    if stuck && native.stage == HwStage::Cs && native.wave64 && host_uses_wave32() {
        let done = |r: &Result<(HostShader, Option<u32>), ShaderError>| matches!(r, Ok((_, wave)) if *wave != Some(64));
        // A program named in [`by_hash`]: as the console runs it, two console lanes to a
        // host thread ([`lane_pairs`]).
        if by_hash::rule(c) == Some(by_hash::Rule::LanePairs) {
            let paired = lane_pairs(c, native, p);
            if done(&paired) {
                return paired.map(|(shader, _)| shader);
            }
        }
        // Each host wave as a wave of its own (`lower::with_local_waves`),
        // for programs still stopped where not every lane runs. Where the
        // wave operations are the allocation idiom ([`lower::wave_local`])
        // that is exact. Other programs are taken the same way last of all,
        // each half-wave giving its own results (approximate: a tile-wide
        // result becomes two half-tile ones).
        let idiom = |p: &ir::Program, st: &structure::Structured| match lower::wave_local(p, st) {
            Ok(()) => true,
            Err(_) => false,
        };
        // The program in two other forms: without its early-outs, and
        // without any branch that only skips code no lane is left for.
        let form = |p: Option<ir::Program>| {
            p.and_then(|p| {
                let st = structure::structure(&p).ok()?;
                let io = io::raise(&p, native).ok()?;
                let res = resource::track(&p, &native.layout, native.stage, Some(&st)).ok()?;
                Some((p, st, io, res))
            })
        };
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), and the two host
        // waves exchange there.
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWide) {
            let again = widen(c, native, p, false);
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        // A program named in [`by_hash`]: as the console runs it. No skip is left out (a
        // lane the console keeps out of a region stays out of it), the per-lane branches
        // around its cross-lane code are the whole wave's ([`widen`]), the two host waves
        // exchange there, and first-lane reads of values made of scalars need no exchange
        // ([`lower::with_made`]).
        if by_hash::rule(c) == Some(by_hash::Rule::WaveWideMade) {
            let again = lower::with_made(|| widen(c, native, p, false));
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
        let forms = [
            form(ir::without_early_outs(p)),
            form(ir::without_skips(p, false)),
        ];
        for f in &forms {
            if let Some((p, st, io, res)) = f {
                let again = emit_program(c, native, p, st, io, res);
                if done(&again) {
                    return again.map(|(shader, _)| shader);
                }
            }
        }
        // exact first: each host wave on its own where that is exact (the idiom, every
        // form; no barriers), then the other exact forms; then approximate
        for exact in [true, false] {
            if !exact {
                // Before anything approximate, the exact forms that cost group barriers.
                // Every skip left out that the code after it cannot see
                // ([`ir::without_skips`], `deep`): most of the body is then code every
                // lane runs, where the two host waves can exchange.
                let deep = form(ir::without_skips(p, true));
                if let Some((p, st, io, res)) = &deep {
                    let again = emit_program(c, native, p, st, io, res);
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
                // A program named in [`by_hash`]: as the console runs it. The branches around
                // its wave-wide values are taken by the whole console wave ([`widen`], on the
                // program as it is: no skip is left out, so a wave with no lane left for a
                // region stays out of it as on the console), and the two host waves exchange
                // those values there.
                if by_hash::rule(c) == Some(by_hash::Rule::ConsoleBranches) {
                    let again = lower::with_console_branches(|| widen(c, native, p, true));
                    if done(&again) {
                        return again.map(|(shader, _)| shader);
                    }
                }
            }
            if exact_only {
                continue;
            }
            // The program as it is before its other forms: a host wave on
            // its own may leave at an early-out as the console's wave does,
            // so nothing is gained by leaving the early-outs out, and
            // without them the lanes and groups the console drops after a
            // few loads walk every loop on whatever their records hold
            // (CS_Prop_BatchCull and CS_Tree_BatchCull: counts and offsets
            // read from the heap, in loops nested three deep).
            if idiom(p, st) == exact {
                let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                if done(&local) {
                    return local.map(|(shader, _)| shader);
                }
            }
            for f in &forms {
                if let Some((p, st, io, res)) = f
                    && idiom(p, st) == exact
                {
                    let local = lower::with_local_waves(|| emit_program(c, native, p, st, io, res));
                    if done(&local) {
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
        }
        if !exact_only {
            // Last: every mask and lane read per host wave.
            for f in &forms {
                if let Some((p, st, io, res)) = f {
                    let local =
                        lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
                    if done(&local) {
                        return local.map(|(shader, _)| shader);
                    }
                }
            }
            let local = lower::with_local_waves_any(|| emit_program(c, native, p, st, io, res));
            if done(&local) {
                return local.map(|(shader, _)| shader);
            }
        }
        // Last of all: the per-lane branches around the places still stopped taken as the
        // console takes them, by the whole wave at once ([`widen`]), at two group barriers per
        // such branch, for a program every other form left at 64 lanes. It comes after every
        // other form because it puts group barriers inside branches and loops, and four runs
        // lost the card in a submission of two programs that had just moved to it
        // (`ptfx_CS_lightAtlas_Sprite` and `_Trail`); those programs are taken by an earlier
        // form and never get here. A program left at 64 lanes is refused by a host of 32-lane
        // waves (its pipeline fails, E_INVALIDARG on an RTX 5070), so it never runs either
        // way. On an RTX 5070 this brings `CS_Tiling_Generate_Opaque` and `CS_Visibility` to
        // 32 lanes.
        let deep = form(ir::without_skips(p, true));
        let bases = [
            deep.as_ref().map(|f| &f.0),
            forms[1].as_ref().map(|f| &f.0),
            forms[0].as_ref().map(|f| &f.0),
            Some(p),
        ];
        if let Some(base) = bases.into_iter().flatten().next() {
            let again = widen(c, native, base, false);
            if done(&again) {
                return again.map(|(shader, _)| shader);
            }
        }
    }
    // SCC of a mask operation joined with a scalar test behind a per-lane skip (the 32-lane
    // trace programs): right once the wave takes that skip together ([`widen`]; the
    // lowering has named the skipped blocks).
    let original = match original {
        Err(ShaderError::Unsupported { what, .. })
            if native.stage == HwStage::Cs && what == lower::LANE_MASK =>
        {
            let again = widen(c, native, p, false);
            match again {
                Ok(_) => again,
                Err(_) => emit_program(c, native, p, st, io, res),
            }
        }
        other => other,
    };
    let original = original.map(|(shader, _)| shader);
    // Retry unsupported programs only. Threading can separate an unknown
    // register value from its apparent use on a mutually exclusive path.
    if !matches!(original, Err(ShaderError::Unsupported { .. })) {
        return original;
    }
    let edges = threading::constant_edges(p, st);
    if edges.is_empty() {
        return original;
    }
    let p = ir::thread_edges(p, &edges)?;
    let st = structure::structure(&p)?;
    let io = io::raise(&p, native)?;
    let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
    emit_program(c, native, &p, &st, &io, &res).map(|(shader, _)| shader)
}

/// `p` (a console wave64 compute program on a host of 32-lane waves) with the per-lane
/// branches around its cross-lane code taken wave-wide ([`structure::structure_wide`]): the
/// lowering names the blocks where the two host waves must meet and could not
/// (`lower::take_needs`), the branches whose regions hold them are widened, and so on until
/// it translates or a branch cannot be widened. Only where a thread group is one console
/// wave: with several, the waves of a group would decide differently and a barrier inside
/// such a branch would wait for threads that never come.
///
/// `per_lane_resources`: the resources are tracked on the per-lane form of the program
/// instead of the widened one. A waterfall loop is proven on what a lane knows where it
/// enters the loop ([`resource::track`]); inside a widened branch a lane knows nothing of
/// its own EXEC bit, the proof fails, and the loop's first-lane read would be exchanged
/// between the host waves inside a loop each lane leaves on its own. The loop is the same
/// console code either way: a lane in EXEC is served on the pass that reads its own value,
/// and a lane outside EXEC (which the per-lane form does not bring there) has every
/// instruction of the loop masked off and leaves after one pass.
fn widen(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    per_lane_resources: bool,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    const NOT: ShaderError = ShaderError::Unsupported {
        offset: 0,
        what: "wave-wide branches in a thread group of several console waves",
    };
    match native.io {
        // (a program whose waves are the host's meets no one: no barrier, any group)
        crate::native::StageIo::Cs(_) if !(native.wave64 && host_uses_wave32()) => {}
        crate::native::StageIo::Cs(cs) if cs.threads.iter().product::<u32>() == 64 => {}
        _ => return Err(NOT),
    }
    let mut wide = std::collections::HashSet::new();
    let per_lane = if per_lane_resources {
        let st = structure::structure(p)?;
        Some(resource::track(p, &native.layout, native.stage, Some(&st))?)
    } else {
        None
    };
    loop {
        let st = structure::structure_wide(p, &wide)?;
        let io = io::raise(p, native)?;
        let tracked;
        let res = match &per_lane {
            Some(res) => res,
            None => {
                tracked = resource::track(p, &native.layout, native.stage, Some(&st))?;
                &tracked
            }
        };
        lower::take_needs();
        let r = emit_program(c, native, p, &st, &io, res);
        let needs = lower::take_needs();
        // (or translated for 64-lane waves still: shared memory read and written where not
        // every lane runs, whose blocks the lowering names too)
        let stuck = matches!(&r, Err(ShaderError::Unsupported { what, .. })
                if lower::needs_every_lane(what) || *what == lower::LANE_MASK && !needs.is_empty())
            || matches!(&r, Ok((_, Some(64)))) && !needs.is_empty();
        if !stuck {
            // The console-wave form ([`lower::with_made`]) gives every thread the console
            // wave's scalars only if none written where some lanes run is read where the
            // others run too (a thread that skipped the writer would hold another value):
            // refused otherwise.
            if lower::made_on() && r.is_ok() {
                let escapes = lower::scalar_escapes(p, &st);
                if escapes.is_none_or(|e| !e.is_empty()) {
                    return Err(ShaderError::Unsupported {
                        offset: 0,
                        what: "a scalar written where some lanes run, read where the others run",
                    });
                }
            }
            return r;
        }
        let more: Vec<usize> = lower::branches_around_of(p, &st, res, &needs)
            .unwrap_or_default()
            .into_iter()
            .filter(|b| !wide.contains(b))
            .collect();
        if more.is_empty() {
            return r;
        }
        wide.extend(more);
    }
}

/// The bits of a corner's vertex index in a mesh primitive export. The hardware's export
/// gives each corner ten bits: a 9-bit index and above it the corner's edge flag (bits 9,
/// 19 and 29), which is no part of the index. `JAXE_MESH_EDGE_FLAGS=1` reads it so;
/// without it all ten bits are taken as the index, and a primitive with an edge flag set
/// names a vertex past the declared count and is culled.
fn corner_index_mask() -> u32 {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("JAXE_MESH_EDGE_FLAGS").is_some_and(|v| v == "1")) {
        0x1FF
    } else {
        0x3FF
    }
}

/// A console wave64 compute program for a host of 32-lane waves, exact and without a group
/// barrier in its body: the program as the console runs it, each host thread running two
/// console lanes.
///
/// Every branch on a lane mask is taken by the whole wave ([`structure::structure_wide`]
/// with all of them), so the lanes of a wave stay together from the first instruction to the
/// last as on the console, EXEC is a guard on each vector instruction, and a scalar register
/// holds the wave's one value. Lowered as for a host of 64-lane waves, that is the console's
/// program lane for lane. [`lower::with_lane_pairs`] then gives each host thread lanes `n` and
/// `n + 32` of a console wave: a host wave of 32 holds all 64, and a ballot, a reduction, a
/// first-lane read is the console wave's without anything crossing between host waves.
///
/// For a thread group of whole console waves that uses no group memory (the console waves of
/// a group then share nothing; each is a host wave of the group's `threads / 2` host
/// threads).
fn lane_pairs(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    let per_lane = structure::structure(p)?;
    let wide: std::collections::HashSet<usize> = (0..p.blocks.len())
        .filter(|&b| per_lane.wave_any.get(b).copied().flatten().is_some())
        .collect();
    let st = structure::structure_wide(p, &wide)?;
    let io = io::raise(p, native)?;
    let res = resource::track(p, &native.layout, native.stage, Some(&st))?;
    lower::take_needs();
    let r = lower::with_lane_pairs(|| emit_program(c, native, p, &st, &io, &res));
    lower::take_needs();
    r
}

/// The translated program, and the wave size it requires of the host.
fn emit_program(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    emit_for_binding(c, native, p, st, io, res, false)
}

fn emit_for_binding(
    c: &Container,
    native: &NativeProgram,
    p: &ir::Program,
    st: &structure::Structured,
    io: &io::Io,
    res: &resource::Resources,
    relay_b: bool,
) -> Result<(HostShader, Option<u32>), ShaderError> {
    let sig = |fourcc| -> Result<Vec<container::SigElement>, ShaderError> {
        match c.part(fourcc) {
            Some(part) => signature(part.data),
            None => Ok(Vec::new()),
        }
    };
    let pixel = native.stage == HwStage::Ps;
    let mut inputs = sig(FourCC::ISG1)?;
    let mut outputs = sig(FourCC::OSG1)?;
    if WAXMAN.get() == Some(Waxman::Depth) {
        outputs.push(container::SigElement {
            name: "SV_Depth".into(), index: 0, kind: 17, comp: 9, interp: 0,
            row: None, col: 0, cols: 1, usage: 1, half: false,
        });
    }
    // Interpolation as the console container's PSV0 declares it, falling back
    // to DXC's defaults when no PSV0 is present; pixel inputs that are read
    // also get the mode their barycentrics say.
    let psv_modes = c
        .part(FourCC::PSV0)
        .and_then(|p| psv_interps(p.data, pixel));
    let interpolated = if pixel { &mut inputs } else { &mut outputs };
    for e in interpolated {
        let from_psv = psv_modes.as_ref().and_then(|m| {
            let key = match e.row {
                Some(r) => (true, r, e.col, 0),
                None => (false, 0, 0, e.kind),
            };
            m.get(&key).copied().filter(|&mode| mode != 0)
        });
        e.interp = from_psv.unwrap_or(match (e.kind, e.comp) {
            (3, _) => 4,
            // Constant, as DXC declares it (the AMD compiler crashed on a
            // front face without a mode).
            (13, _) => 1,
            // Until a read says which mode (`lower`).
            (28, _) => 2,
            (0 | 6 | 7, 9) => 2,
            (0, _) => 1,
            _ => 0,
        });
    }
    // With a conservative depth output (SV_DepthLessEqual, GreaterEqual) DXIL
    // wants the position centroid (or per sample), as DXC declares it then.
    if pixel && outputs.iter().any(|e| matches!(e.kind, 18 | 19)) {
        for e in inputs.iter_mut().filter(|e| e.kind == 3) {
            if !matches!(e.interp, 5 | 7) {
                e.interp = 5;
            }
        }
    }
    // Per-primitive outputs are constant. The console never exports a
    // primitive id or cull flag a mesh shader writes (it culls with the
    // primitive export), so those rows are left out.
    let mut prims = sig(FourCC::PSG1)?;
    prims.retain(|e| !matches!(e.kind, 10 | 30));
    for e in &mut prims {
        e.interp = 1;
    }
    // A mesh group's id arrives multiplied by max(threads, vertices,
    // primitives) (the code divides by that); the thread count is in PSV0
    // from runtime info version 2 on.
    // shortcut: older containers fall back to the group's lane count, right
    // when the HLSL group fills its waves (the title's do).
    let mesh_stride = match &native.io {
        crate::native::StageIo::Ms(ms) => {
            let psv = c.part(FourCC::PSV0).map(|p| p.data);
            let threads = psv
                .filter(|d| crate::dxbc::u32_at(d, 0).is_ok_and(|n| n >= 48))
                .and_then(|d| crate::dxbc::u32_at(d, 4 + 36).ok());
            threads.map_or(ms.threads, |t| {
                t.max(ms.max_vertices).max(ms.max_primitives)
            })
        }
        _ => 0,
    };
    // Skip hashing signatures smaller than the shortest known layout.
    let unused_texcoords = match native.stage {
        HwStage::Ps if inputs.len() >= 16 => unused_mesh_texcoords(c, true),
        HwStage::Ms if outputs.len() >= 20 => unused_mesh_texcoords(c, false),
        _ => &[],
    };
    let parts = lower::Parts {
        native,
        p,
        st,
        io,
        res,
        inputs,
        outputs,
        prims,
        unused_texcoords,
        mesh_stride,
        // A Radeon card samples by the view's own kind, as the console does, and reads these
        // right as 2D arrays. Direct3D leaves that undefined: WARP reads other texels.
        cube_arrays: match c.part(FourCC::PSV0) {
            Some(psv) if !host_is_amd_vendor() => cube_arrays(psv.data),
            _ => Vec::new(),
        },
    };
    sampler_feedback::emitted(false);
    let l = lower::with_idle_lds_reads(by_hash::idle_lds_reads(c), || {
        if relay_b {
            lower::lower_for_binding(&parts, true)
        } else {
            lower::lower(&parts)
        }
    })?;
    let wave_size = l.wave_size;
    let shader = HostShader {
        stage: native.stage,
        dxil: l.dxil,
        user_data: l.user_data,
        static_samplers: l
            .samplers
            .iter()
            .enumerate()
            .map(|(n, &w)| {
                let mut s = StaticSampler::from_words(w);
                if l.cmp_samplers >> n & 1 != 0 {
                    s.filter |= 0x80;
                }
                s
            })
            .collect(),
        samplers: l.samplers,
        root_cbvs: l.root_cbvs,
        root_srvs: l.root_srvs,
        root_uavs: l.root_uavs,
        root_indexed_views: res.root_indexed_views.clone(),
        half_views: l.half_views,
        half_accesses: l.half_accesses,
        lds_meetings: l.lds_meetings,
        constant_reads: l.constant_reads,
        slot_views: l.slot_views,
        mesh_emu: l.mesh_emu,
    };
    Ok((shader, wave_size))
}

/// The registers of the textures a container declares as arrays of cubes, from its `PSV0` part:
/// the runtime info's size and the info, the resource count, the record size, the records (type,
/// space, first and last register, kind, flags). The console's image instructions have one
/// dimension for these and for 2D arrays, so only the declaration tells which one is read.
fn cube_arrays(psv: &[u8]) -> Vec<u32> {
    const SRV_TYPED: u32 = 3;
    const TEXTURE_CUBE_ARRAY: u32 = 9;
    let word = |at: usize| crate::dxbc::u32_at(psv, at).unwrap_or(0);
    let at = 4 + word(0) as usize;
    let (count, size) = (word(at) as usize, word(at + 4) as usize);
    if size < 24 {
        return Vec::new();
    }
    let records = (0..count)
        .map(|k| at + 8 + k * size)
        .take_while(|r| r + 24 <= psv.len())
        .filter(|r| word(*r) == SRV_TYPED);
    let mut cubes: std::collections::BTreeSet<_> = records
        .clone()
        .filter(|r| word(r + 16) == TEXTURE_CUBE_ARRAY)
        .map(|r| word(r + 8))
        .collect();
    if cubes.is_empty() {
        return Vec::new();
    }

    // UsedResource has no register space. Keep the existing 2D interpretation
    // when another typed SRV covers the same register in a different space.
    for r in records.filter(|r| word(r + 16) != TEXTURE_CUBE_ARRAY) {
        let (first, last) = (word(r + 8), word(r + 12));
        if first <= last {
            while let Some(&slot) = cubes.range(first..=last).next() {
                cubes.remove(&slot);
            }
        }
    }
    cubes.into_iter().collect()
}

#[cfg(test)]
#[test]
fn a_container_says_which_textures_are_arrays_of_cubes() {
    // No runtime info; a 2D array, an array of cubes and a constant buffer.
    let words = [0u32, 3, 24, 3, 1, 324, 324, 7, 0, 3, 1, 325, 325, 9, 0, 2, 0, 9, 9, 13, 0];
    let psv: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert_eq!(cube_arrays(&psv), [325]);
    // A part cut short names what is whole.
    for end in 0..psv.len() {
        assert_eq!(cube_arrays(&psv[..end]).len(), usize::from(end >= 60));
    }
}

#[test]
fn cube_array_does_not_override_a_2d_array_in_another_register_space() {
    // The used-resource table keeps the register number but loses the space.
    // t4 is ambiguous, t5 is a cube array even though u5 is a 2D array.
    let words = [
        0u32, 4, 24,
        3, 1, 4, 4, 9, 0,
        3, 1, 5, 5, 9, 0,
        3, 0, 3, 4, 7, 0,
        6, 0, 5, 5, 7, 0,
    ];
    let psv: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    assert_eq!(cube_arrays(&psv), [5]);
}

/// Per-element interpolation modes from a console container's `PSV0` part,
/// keyed by `(allocated, row, col, unallocated_kind)`.
fn psv_interps(
    d: &[u8],
    inputs: bool,
) -> Option<std::collections::HashMap<(bool, u32, u8, u8), u8>> {
    use crate::dxbc::u32_at;
    let info_sz = u32_at(d, 0).ok()? as usize;
    if info_sz < 36 || 4 + info_sz > d.len() {
        return None;
    }
    let in_el = usize::from(*d.get(4 + 28)?);
    let out_el = usize::from(*d.get(4 + 29)?);
    let mut pos = 4 + info_sz;
    let res_cnt = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if res_cnt > 0 {
        let res_sz = u32_at(d, pos).ok()? as usize;
        pos = pos
            .checked_add(4)?
            .checked_add(res_cnt.checked_mul(res_sz)?)?;
    }
    let str_len = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(str_len)?;
    let idx_cnt = u32_at(d, pos).ok()? as usize;
    pos = pos.checked_add(4)?.checked_add(idx_cnt.checked_mul(4)?)?;
    if pos >= d.len() {
        return Some(std::collections::HashMap::new());
    }
    let el_sz = u32_at(d, pos).ok()? as usize;
    pos += 4;
    if el_sz < 14 {
        return None;
    }
    let (start, count) = if inputs { (0, in_el) } else { (in_el, out_el) };
    let end = start.checked_add(count)?;
    if pos.checked_add(end.checked_mul(el_sz)?)? > d.len() {
        return None;
    }
    let mut out = std::collections::HashMap::with_capacity(count);
    for k in start..end {
        let e = &d[pos + k * el_sz..pos + (k + 1) * el_sz];
        let alloc = e[10] >> 6 & 1 != 0;
        let key = if alloc {
            (true, u32::from(e[9]), (e[10] >> 4) & 3, 0)
        } else {
            (false, 0, 0, e[11])
        };
        out.insert(key, e[13]);
    }
    Some(out)
}

/// Six mesh output layouts exceed D3D12's 32 KiB limit at 128 vertices.
/// The listed pixel input layouts (including partial matches) never read
/// the specified half-float texcoords. D3D12 still requires every declared
/// input to link, so omit them on both sides. Match the entire original
/// OSG1 or ISG1 part, including read masks, using the first 8 bytes of its BLAKE3 hash.
fn unused_mesh_texcoords(c: &Container, pixel: bool) -> &'static [u32] {
    let Some(part) = c.part(if pixel { FourCC::ISG1 } else { FourCC::OSG1 }) else {
        return &[];
    };
    let hash = blake3::hash(part.data);
    let id = u64::from_be_bytes(hash.as_bytes()[..8].try_into().expect("8 bytes"));
    if pixel {
        match id {
            0x59b27df8a35bc977 | 0x78ef0154f3614d14 | 0x7d04b1a1d7635e17 | 0x8680968165330977 => {
                &[13, 18]
            }
            0x04f4961f97d36a41 | 0x0656e7030796e729 | 0x06aeb3817ff13298 | 0x1f595e5fe761318d
            | 0x50225781e1656bbd | 0x5bafd2aa450c4192 | 0x73f5a4bdde181054 | 0x751835425365d7e7
            | 0x79a4ab8aa9257db6 | 0x821b5bd5f69260e8 | 0x97da5427f16a2d71 | 0xc942fa8054d384d0
            | 0xd6a25f5423a01d4a => &[8],
            _ => &[],
        }
    } else {
        match id {
            // Transform and mirror reflection.
            0x31575733931b9b2a | 0x5dac56cee31cd51d => &[13, 18],
            // Pedestrians, decals and fire.
            0x416eaf6cc525f86a | 0x92475036ddf964a1 | 0x9ea5759096bb684a | 0xe54fb1395650c1f2 => &[8],
            _ => &[],
        }
    }
}

/// The rows of an `ISG1`/`OSG1` part.
fn signature(part: &[u8]) -> Result<Vec<container::SigElement>, ShaderError> {
    use crate::dxbc::u32_at;
    let count = u32_at(part, 0)? as usize;
    let base = u32_at(part, 4)? as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = base + 32 * i;
        let name_at = u32_at(part, at + 4)? as usize;
        let name = part
            .get(name_at..)
            .and_then(|s| s.split(|&b| b == 0).next())
            .ok_or(ShaderError::Malformed("signature name out of bounds"))?;
        let mask = *part
            .get(at + 24)
            .ok_or(ShaderError::Malformed("truncated"))?;
        if u32_at(part, at + 28)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a minimum-precision signature element",
            });
        }
        if u32_at(part, at)? != 0 {
            return Err(ShaderError::Unsupported {
                offset: 0,
                what: "a signature element of another stream",
            });
        }
        let kind = match u32_at(part, at + 12)? {
            0 => 0,
            1 => 3,
            2 => 6,
            3 => 7,
            4 => 4,
            5 => 5,
            6 => 1,
            7 => 10,
            8 => 2,
            9 => 13,
            10 => 12,
            64 => 16,
            65 => 17,
            66 => 14,
            67 => 19,
            68 => 18,
            69 => 20,
            70 => 15,
            23 => 28, // barycentrics
            25 => 30, // cull primitive
            _ => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: "a system value in the signature",
                });
            }
        };
        // 16-bit elements are declared 32-bit; reading or writing one
        // converts (16-bit values travel packed on the console).
        let raw = u32_at(part, at + 16)?;
        let comp = match (kind, raw) {
            // DXIL declares the front face a uint (the validator insists).
            (13, _) => 5,
            (_, 1 | 4) => 5,
            (_, 2 | 5) => 4,
            (_, 3 | 6) => 9,
            (_, c) => {
                return Err(ShaderError::Unsupported {
                    offset: 0,
                    what: match c {
                        0 => "a signature element of unknown type",
                        _ => "a 64-bit signature element",
                    },
                });
            }
        };
        let register = u32_at(part, at + 20)?;
        out.push(container::SigElement {
            name: String::from_utf8_lossy(name).into_owned(),
            index: u32_at(part, at + 8)?,
            kind,
            comp,
            interp: 0,
            row: (register != u32::MAX).then_some(register),
            col: mask.trailing_zeros().min(3) as u8,
            cols: mask.count_ones().max(1) as u8,
            usage: 0,
            half: (4..=6).contains(&raw),
        });
    }
    Ok(out)
}

/// Translate a pinned AMD reticle mesh producer into a non-mesh compute
/// shader and vertex shader consumer (RET-B; credit: Guru#3934). Never put
/// either result under the ordinary shader/PSO identity.
pub fn translate_reticle_b(container: &[u8]) -> Result<(HostShader, Vec<u8>), ShaderError> {
    let refuse = |what| ShaderError::Unsupported { offset: 0, what };
    if !host_is_amd() || !lower::host_runs_wave64() || host_uses_wave32() {
        return Err(refuse("B producer requires verified AMD Wave64"));
    }
    // Both skinned meshes have the same export sites and relay packet layout.
    // Keep the container and native code lengths tied to each exact variant.
    let code_len = match (container.len(), blake3::hash(container).to_hex().as_str()) {
        (9608, "4cc64e0e379e2541432f68d50c56d5f117aaef7989bd48bb69ac40837540bc39") => 9024,
        (8944, "06a8af4c912176a2660783fdb2179e27b04e03473f88d5997e17b800ef62a040") => 8256,
        _ => return Err(refuse("not a pinned B producer")),
    };
    let c = Container::parse(container)?;
    let n = translated_program(&c)?;
    if n.stage != HwStage::Ms
        || !n.wave64
        || n.vgprs != 71
        || n.code.len() != code_len
        || n.used.len() != 13
        || by_hash::rule(&c).is_some()
        || by_hash::stripped_gone(&c)
    {
        return Err(refuse("B producer stage or structural rules changed"));
    }
    let p = crate::spill::build(&n)?;
    structure::without_live_quads(|| {
        let st = structure::structure(&p)?;
        let res = resource::track(&p, &n.layout, n.stage, Some(&st))?;
        let i = io::raise(&p, &n)?;
        if p.blocks.len() != 45
            || i.exports.len() != 16
            || !st.left.is_empty()
            || !st.leaks.is_empty()
            || !st.revived.is_empty()
            || !st.wide.is_empty()
        {
            return Err(refuse("B lane graph changed"));
        }
        // Empty position, two conditional primitive writes, one complete export block.
        for (k, e) in i.exports.iter().enumerate() {
            let expected = match k {
                0 => (39, 2),
                1 => (39, 3),
                2 => (41, 9),
                _ => (43, k - 3),
            };
            if e.site != expected
                || e.compressed
                || st.guards[e.site.0][e.site.1].is_some()
                || (matches!(k, 1 | 2) != (e.target == io::Target::Primitive))
                || (k == 0
                    && (e.target != io::Target::Position(0)
                        || e.values.iter().any(Option::is_some)))
            {
                return Err(refuse("B vertex or primitive export changed"));
            }
        }
        lower::take_needs();
        lower::take_live_quads();
        let _rules = by_hash::enter(by_hash::rules(&c));
        let _hash = by_hash::enter_hash(by_hash::hash(&c));
        let _lowering = by_hash::enter_lowering(by_hash::lowering(&c));
        let (mut host, wave) =
            ir::with_gone(false, || emit_for_binding(&c, &n, &p, &st, &i, &res, true))?;
        let mut srvs = host.root_srvs.clone();
        srvs.sort_unstable();
        if wave != Some(64)
            || host.stage != HwStage::Ms
            || host.root_uavs != [247]
            || !host.root_cbvs.is_empty()
            || srvs != [3, 252, 253]
            || host.user_data_dwords() != 12
            || host.user_data.len() != 2
            || !host.samplers.is_empty()
            || !host.static_samplers.is_empty()
            || host.user_data.iter().any(|u| {
                u.root != crate::RootType::Table
                    || u.dword != 0
                    || !matches!((u.index, u.slot), (8, 0) | (9, 1))
            })
            || !host.root_indexed_views.is_empty()
        {
            return Err(refuse("unqualified B binding ABI"));
        }
        host.stage = HwStage::Cs;
        let mut link = relay::shape();
        for el in &mut link {
            el.usage = (1 << el.cols) - 1;
        }
        let vs = relay::consumer(link).map_err(refuse)?;
        Ok((host, vs))
    })
}

#[cfg(test)]
mod opt_bits_tests {
    use super::*;

    #[test]
    fn kills_go_on_by_default_on_an_amd_host_only() {
        let unset = read_kills_go_on(None);
        assert!(unset.takes(true, 1) && !unset.takes(false, 1));
        assert!(!read_kills_go_on(Some("0")).takes(true, 1));
        assert!(read_kills_go_on(Some("all")).takes(false, 1));
    }

    #[test]
    fn radeon_discard_exceptions_are_default_only_and_cache_distinct() {
        let auto = read_kills_go_on(None);
        let all = read_kills_go_on(Some("all"));
        let key = continued_kill_key(&auto, true).unwrap();
        assert_ne!(Some(key.clone()), continued_kill_key(&all, true));
        assert_eq!(continued_kill_key(&auto, false), None);
        assert!(!discard_exception(&auto, true, 1));
        for hash in AMD_DISCARD {
            let text = format!("{hash:016x}");
            assert!(key.contains(&text));
            assert!(discard_exception(&auto, true, hash));
            assert!(!discard_exception(&auto, false, hash));
            for arg in ["0", "all", text.as_str()] {
                assert!(!discard_exception(&read_kills_go_on(Some(arg)), true, hash));
            }
        }
    }

    #[test]
    fn extra_bits_are_kept_and_off_unless_given() {
        let old = bitcode::opt::ALL & !(bitcode::opt::NEW | bitcode::opt::NEW_PASSES);
        assert_eq!(parse_shader_opt(None), old);
        assert_eq!(
            parse_shader_opt(Some("0xff")),
            old | OPT_NATIVE_F16
        );
        assert_eq!(
            parse_shader_opt(Some("511")),
            old | OPT_NATIVE_F16 | OPT_PLAIN_LEGACY_MUL
        );
        assert_eq!(
            parse_shader_opt(Some("767")),
            old | OPT_NATIVE_F16 | OPT_SCRUBBED_LEGACY_MUL
        );
        assert_eq!(
            parse_shader_opt(Some("0x1c00")),
            OPT_MINMAX_CONST | OPT_PLAIN_MINMAX | OPT_MINMAX_EQUAL
        );
        // Bits above them are no switch.
        assert_eq!(parse_shader_opt(Some("0x2000")), 0);
        assert_eq!(bitcode::opt::ALL & OPT_EXTRA, 0);
    }
}
