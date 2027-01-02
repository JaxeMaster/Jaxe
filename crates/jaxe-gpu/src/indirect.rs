//! Indirect execution's arguments, bounded before the GPU reads them. The
//! title's own compute passes write most of them; a pass we drop or
//! translate wrongly leaves whatever the memory held, and a draw of four
//! billion vertices or a dispatch past the host's limits runs until the
//! host resets the display driver. So active records are copied and clamped
//! on the GPU into a device-local scratch buffer, just before execution, by a
//! compute shader of ours (HLSL compiled by the system's compiler; a 5.1
//! shader with its root signature inside), leaving the title's argument and
//! count buffers untouched.
//!
//! Each clamp of a recording writes a place of the list's scratch buffer
//! of its own (`HostList::indirect_slot`). Enhanced barriers keep it in
//! COMMON. Legacy lists track the whole scratch buffer through UAV writes
//! and indirect reads, including reuse at a different offset. The title's
//! barrier to execute-indirect orders the record's write before the
//! clamp's compute read (`crate::barriers` `Read::widen`). A global barrier
//! orders the clamp's write before the fetch
//! (`crate::barriers::Wait::ClampAfter`). The budget's words are touched
//! by atomics only (in the source below), between clamps unordered. The
//! executions that read the scratch record no barrier of their own.
//!
//! When a count buffer is given, threads at or past `min(max, count)` return
//! immediately without charging the list's budget or reading uninitialized
//! tail slots. Each list has a budget (2^29 vertex instances or threads,
//! groups counted as 64 threads, mesh groups as 128): active records past it
//! run empty, saturating without 32-bit wraparound so a list of thousands of
//! garbage records cannot run for seconds either.
//!
//! A draw record of 2^23 or more vertices or indices an instance, and a
//! mesh record over 65,535 groups, is a slot the title has not filled (it
//! leaves all ones there): such a record runs empty and charges nothing.
//!
//! shortcut: the bounds (below 2^23 vertices an instance, 2^26 vertex
//! instances, 65,535 groups per dimension and 2^20 per dispatch,
//! one-dimensional mesh dispatches, the budget) cut legitimate work beyond them; raise them if
//! the title needs more.

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::s;

use crate::host::{HostList, host};

// Written for both compilers `D3DCompile` may be: Microsoft's and, under
// Wine, vkd3d-shader's, which lacks `ByteAddressBuffer`/`RWByteAddressBuffer`
// methods, `[allow_uav_condition]`, and embedded `[RootSignature(...)]`.
// Root SRVs/UAVs take structured word buffers identically.
const SOURCE: &str = r#"
cbuffer Record : register(b0) {
    uint kind;
    uint stride;
    uint records;
    uint args_offset;
    // Bit 0: a count buffer bounds the records. Bit 1: the watched mesh
    // and pixel pair (telemetry only). Bit 2: one dispatch,
    // written as SPLIT records of at most 65,535 groups in x each. Bit 3:
    // the check below. Bits 4 and 5: teleport and wind/fire pairs (telemetry).
    // Bit 6: reject invalid unsplit reflection dimensions before charging.
    uint has_count;
    // (In the check: the program's tag.)
    uint count_offset;
};
StructuredBuffer<uint> src_args : register(t0);
StructuredBuffer<uint> count_buf : register(t1);
RWStructuredBuffer<uint> dst_args : register(u0);
// The list's work so far (vertex instances, threads): past the budget,
// records run empty.
RWStructuredBuffer<uint> budget : register(u1);
static const uint BUDGET = 1u << 29;
// The vertices or indices an instance from which a draw record runs empty.
static const uint MOST_DRAW = 1u << 23;
// Groups of one dispatch; more run empty.
static const uint GROUPS = 1u << 20;
static const uint SPLIT = 8;
// Each group charges the budget once: the costs of its records go here,
// one thread charges their sum, saturating as each record would in lane
// order, and every thread then reads whether its own record fitted. A
// compare and swap per record, 64 threads racing for one word, cost a
// round for each record, and in memory the CPU maps (where the
// budget was) every atomic crosses the bus on a card of its own.
groupshared uint costs[64];
groupshared uint fits[64];
groupshared uint group_all_fit;
groupshared uint largest_asked;
groupshared uint all_asked;
groupshared uint changed_count;
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex) {
    uint eff_count = records;
    // Bit 3: the check of one dispatch record executed as made (one group,
    // diagnostics): budget word 7 counts a record that asks more than
    // 65,535 groups in a dimension, word 8 takes the largest x, word 9 the
    // tag of a program whose record did. No record is active then: nothing
    // else is charged or written.
    if ((has_count & 8u) != 0) {
        if (id.x == 0) {
            uint at = args_offset / 4u;
            uint3 given = uint3(src_args[at], src_args[at + 1u], src_args[at + 2u]);
            uint was;
            if (max(given.x, max(given.y, given.z)) > 65535u) {
                InterlockedAdd(budget[7], 1u, was);
                InterlockedMax(budget[9], count_offset, was);
            }
            InterlockedMax(budget[8], given.x, was);
        }
        eff_count = 0;
    }
    bool split = (has_count & 4u) != 0;
    bool watched = (has_count & 2u) != 0;
    bool teleport = (has_count & 16u) != 0;
    bool wind_fire = (has_count & 32u) != 0;
    if ((has_count & 1u) != 0) {
        eff_count = min(eff_count, count_buf[count_offset / 4u]);
    }
    // Threads past the records take part in the group's charge (cost 0)
    // and store nothing.
    bool active = id.x < eff_count;
    uint stride_words = stride / 4u;
    uint src_at = (args_offset / 4u) + id.x * stride_words;
    uint dst_at = id.x * stride_words;
    uint rkind = kind;
    uint cost = 0;
    uint asked = 0;
    uint2 draw_counts = uint2(0, 0);
    uint3 groups = uint3(0, 0, 0);
    uint3 orig = uint3(0, 0, 0);
    if (gi == 0) {
        largest_asked = 0;
        all_asked = 0;
        changed_count = 0;
        group_all_fit = 0;
    }
    if (active && rkind <= 1) {
        // Draws: vertex or index count, then instances.
        uint2 want = uint2(src_args[src_at], src_args[src_at + 1u]);
        orig = uint3(want.x, want.y, 0u);
        // A record of MOST_DRAW vertices or indices an instance, or more, is
        // no draw of the title's (a slot it has not filled): it runs empty
        // and charges nothing (a window checker found 90 records of 2^24
        // vertices in one list).
        if (want.x >= MOST_DRAW) {
            want = uint2(0, 0);
        }
        uint count = want.x;
        uint instances = min(want.y, (1u << 26) / max(count, 1u));
        cost = count * instances;
        draw_counts = uint2(count, instances);
    } else if (active && rkind == 2) {
        uint3 given = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = given;
        uint3 g = min(given, uint3(65535u, 65535u, 65535u));
        // Truncating [UINT_MAX,1,1] would still launch 65,535 groups.
        // Leave the split path free to distribute a legitimate wide input.
        if (!split && (has_count & 64u) != 0 && any(g != given)) {
            g = uint3(0, 0, 0);
        }
        // In parts: one dimension, and not the garbage of an argument
        // nothing wrote.
        if (split && g.y <= 1u && g.z <= 1u && given.x <= SPLIT * 65535u) {
            g.x = given.x;
        }
        // x * y fits 32 bits; the whole count may not.
        if (g.z != 0 && g.x * g.y > GROUPS / g.z) {
            g = uint3(0, 0, 0);
        }
        cost = g.x * g.y * g.z * 64u;
        groups = g;
    } else if (active) {
        // Mesh dispatches: the console's are one-dimensional.
        uint3 g = uint3(src_args[src_at], src_args[src_at + 1u], src_args[src_at + 2u]);
        orig = g;
        // A record over the most a dispatch runs is a slot the title has
        // not filled (all ones): empty, and not counted as asked either.
        // As 65,535 groups, its meshlets would read through the garbage
        // beside it, past every buffer.
        if (g.x > 65535u) {
            g = uint3(0, 0, 0);
        }
        asked = g.x;
        g = uint3(g.x, min(g.y, 1u), min(g.z, 1u));
        // Words 10..12 count checked, bad dimensions and budget drops.
        // Words 13..15, 16..18 and 19..21 count three distinct pairs.
        if (any(g != orig)) {
            uint was;
            InterlockedAdd(budget[11], 1u, was);
            if (watched) InterlockedAdd(budget[14], 1u, was);
            if (teleport) InterlockedAdd(budget[17], 1u, was);
            if (wind_fire) InterlockedAdd(budget[20], 1u, was);
        }
        cost = g.x * g.y * g.z * 128u;
        groups = g;
    }
    costs[gi] = cost;
    GroupMemoryBarrierWithGroupSync();
    if (active && rkind > 2 && asked != 0) {
        // Diagnostics, in the budget buffer's next words (below): the
        // largest group count a mesh record asked for, and the groups
        // asked in all.
        uint was;
        InterlockedMax(largest_asked, asked, was);
        InterlockedAdd(all_asked, min(asked, 1u << 24), was);
    }
    // The group's own records: none for a group past a count buffer's
    // count (an execution may ask for thousands and count a few), which
    // touches the budget not at all, as its threads did not before.
    uint first = id.x - gi;
    uint n = eff_count > first ? min(64u, eff_count - first) : 0u;
    if (gi == 0 && n > 0) {
        // Pre-sum the group's cost once, breaking immediately with sticky
        // `BUDGET + 1u` on overflow so `BUDGET - total_cost` can never
        // underflow or wrap 32-bit unsigned arithmetic. When the whole group
        // fits, the CAS retries in O(1) and skips the per-record `fits[]`
        // pass; otherwise we fall back to the exact lane-order saturating walk.
        uint total_cost = 0;
        for (uint j = 0; j < n; j++) {
            uint c = costs[j];
            if (c > BUDGET - total_cost) {
                total_cost = BUDGET + 1u;
                break;
            }
            total_cost += c;
        }
        if (total_cost == 0) {
            group_all_fit = 1u;
        } else {
            uint before;
            InterlockedOr(budget[0], 0, before);
            bool all_fit = false;
            while (before < BUDGET) {
                uint next;
                if (total_cost <= BUDGET - before) {
                    next = before + total_cost;
                    all_fit = true;
                } else {
                    all_fit = false;
                    next = before;
                    for (uint j = 0; j < n; j++) {
                        uint c = costs[j];
                        if (c > 0 && next < BUDGET) {
                            next = (BUDGET - next <= c) ? BUDGET : (next + c);
                        }
                    }
                }
                if (next == before) break;
                uint prev;
                InterlockedCompareExchange(budget[0], before, next, prev);
                if (prev == before) break;
                before = prev;
            }
            if (all_fit && before < BUDGET) {
                group_all_fit = 1u;
            } else {
                uint at = before;
                for (uint k = 0; k < n; k++) {
                    uint c = costs[k];
                    uint fit = 1;
                    if (c > 0) {
                        fit = (at < BUDGET && BUDGET - at >= c) ? 1u : 0u;
                        at = (at >= BUDGET || BUDGET - at <= c) ? BUDGET : (at + c);
                    }
                    fits[k] = fit;
                }
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();
    bool over = active && group_all_fit == 0u && fits[gi] == 0u;
    if (over && rkind > 2) {
        uint was;
        InterlockedAdd(budget[12], 1u, was);
        if (watched) InterlockedAdd(budget[15], 1u, was);
        if (teleport) InterlockedAdd(budget[18], 1u, was);
        if (wind_fire) InterlockedAdd(budget[21], 1u, was);
    }
    if (active) {
        // Diagnostics, budget words 5 and 6: aggregate changed records in
        // group-shared memory instead of issuing per-thread global atomics,
        // reusing the cached original words instead of re-reading src_args.
        bool changed;
        if (rkind <= 1) {
            uint2 out2 = over ? uint2(0, 0) : draw_counts;
            changed = out2.x != orig.x || out2.y != orig.y;
        } else {
            uint3 out3 = over ? uint3(0, 0, 0) : groups;
            changed = out3.x != orig.x || out3.y != orig.y || out3.z != orig.z;
        }
        if (changed) {
            uint was;
            InterlockedAdd(changed_count, 1u, was);
        }
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi == 0 && n > 0) {
        uint was;
        if (rkind > 2) {
            // Count empty records too, even an entire group of them.
            InterlockedAdd(budget[10], n, was);
            if (watched) InterlockedAdd(budget[13], n, was);
            if (teleport) InterlockedAdd(budget[16], n, was);
            if (wind_fire) InterlockedAdd(budget[19], n, was);
            if (all_asked != 0) {
                InterlockedMax(budget[1], largest_asked, was);
                InterlockedAdd(budget[2], all_asked, was);
            }
        }
        InterlockedAdd(budget[6], n, was);
        if (changed_count != 0) {
            InterlockedAdd(budget[5], changed_count, was);
        }
    }
    if (!active) {
        return;
    }
    if (rkind <= 1) {
        if (over) {
            draw_counts = uint2(0, 0);
        }
        dst_args[dst_at] = draw_counts.x;
        dst_args[dst_at + 1u] = draw_counts.y;
        for (uint off = 2u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    } else {
        if (over) {
            groups = uint3(0, 0, 0);
        }
        if (split) {
            for (uint part = 0; part < SPLIT; part++) {
                uint before = part * 65535u;
                uint x = groups.x > before ? min(groups.x - before, 65535u) : 0u;
                dst_args[dst_at + part * 3u] = x;
                dst_args[dst_at + part * 3u + 1u] = groups.y;
                dst_args[dst_at + part * 3u + 2u] = groups.z;
            }
            return;
        }
        dst_args[dst_at] = groups.x;
        dst_args[dst_at + 1u] = groups.y;
        dst_args[dst_at + 2u] = groups.z;
        for (uint off = 3u; off < stride_words; off += 1u) {
            dst_args[dst_at + off] = src_args[src_at + off];
        }
    }
}
"#;

struct Clamp {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Clamp {}
// SAFETY: as above.
unsafe impl Sync for Clamp {}

fn clamp() -> Option<&'static Clamp> {
    static CLAMP: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    CLAMP
        .get_or_init(|| match make() {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!(error = %e, "indirect argument clamp unavailable");
                None
            }
        })
        .as_ref()
}

/// The clamp's pipeline: one of our own that any run can make, for what
/// the host says of itself in a pipeline's cached blob
/// (`crate::pipeline::blobs`).
pub(crate) fn own_pipeline() -> Option<&'static ID3D12PipelineState> {
    clamp().map(|c| &c.pso)
}

fn make() -> windows::core::Result<Clamp> {
    let device = &host().ok_or_else(windows::core::Error::empty)?.device;
    make_for(device)
}

fn make_for(device: &ID3D12Device) -> windows::core::Result<Clamp> {
    make_from(device, SOURCE)
}

/// The clamp compiled from `source`.
pub(crate) fn group_probe() -> Option<(&'static ID3D12RootSignature, &'static ID3D12PipelineState)>
{
    static PROBE: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    let probe = PROBE
        .get_or_init(|| {
            make_from(&host()?.device, include_str!("draw/cull_groups.hlsl"))
                .map_err(|e| tracing::warn!(%e, "group probe unavailable"))
                .ok()
        })
        .as_ref()?;
    Some((&probe.root, &probe.pso))
}

fn make_from(device: &ID3D12Device, source: &str) -> windows::core::Result<Clamp> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: the source and names live through the call; out pointers ours.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("clamp"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = compiled {
        if let Some(errors) = errors {
            // SAFETY: the blob's own bytes.
            let text = unsafe {
                std::slice::from_raw_parts(
                    errors.GetBufferPointer().cast::<u8>(),
                    errors.GetBufferSize(),
                )
            };
            tracing::warn!(
                "argument clamp: its shader did not compile: {}",
                String::from_utf8_lossy(text)
            );
        }
        return Err(e);
    }
    let code = code.ok_or_else(windows::core::Error::empty)?;
    let root = root_signature(device)?;
    // SAFETY: the blob's own bytes.
    unsafe {
        let bytes =
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize());
        let pso = device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        })?;
        Ok(Clamp { root, pso })
    }
}

/// Constants b0 (six words), SRVs t0..t1, and UAVs u0..u1.
fn root_signature(device: &ID3D12Device) -> windows::core::Result<ID3D12RootSignature> {
    crate::host::root_signature_from_params(
        device,
        &[
            crate::host::root_param_constants(0, 6),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            crate::host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 1),
        ],
    )
}

/// D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH.
pub(crate) const MESH: u32 = 10;

/// Minimum record byte stride for a supported PC indirect argument `kind`.
fn min_stride(kind: u32) -> Option<u32> {
    match kind {
        0 => Some(16),
        1 => Some(20),
        2 | MESH => Some(12),
        _ => None,
    }
}

/// Validates record alignment and returns the scratch byte size `stride * records`.
fn validate_layout(
    (kind, stride, records): (u32, u32, u32),
    src_offset: u64,
    count_offset: Option<u64>,
) -> Option<u64> {
    let min = min_stride(kind)?;
    if stride < min || !stride.is_multiple_of(4) || !src_offset.is_multiple_of(4) {
        return None;
    }
    if count_offset.is_some_and(|off| !off.is_multiple_of(4)) {
        return None;
    }
    let bytes = u64::from(stride).checked_mul(u64::from(records))?;
    (bytes <= u64::from(u32::MAX)).then_some(bytes)
}

/// The parts [`bound_split`] makes of a dispatch, the most groups of each,
/// and the bytes between them.
pub(crate) const SPLIT: u32 = 8;
pub(crate) const PART: u32 = 65_535;
pub(crate) const PART_BYTES: u64 = 12;

/// Records, in `list`, the non-destructive clamp of the record at `src` of
/// one dispatch that a program with a group base runs
/// (`jaxe_shader::emit::USER_GROUP_BASE`), one of [`OVER`], into a
/// device-local scratch buffer ([`record_clamp_at`]): [`SPLIT`]
/// records follow each
/// other in the scratch buffer, of which the first has the first [`PART`]
/// groups in x and the next the ones after (empty if there are none). The
/// console runs 115,200 groups in one dispatch (the title's final
/// gather of indirect light: 8 for each 16x16 tile of 2560x1440); clamped
/// to what the host runs, the tiles at the bottom of the screen kept what
/// they showed before. The scratch buffer, and where in it the records are.
pub(crate) fn bound_split(
    list: &HostList,
    src: (&ID3D12Resource, u64),
) -> Option<(ID3D12Resource, u64)> {
    let spec = (2, 12, 1);
    validate_layout(spec, src.1, None)?;
    let (c, budget) = (clamp()?, list.budget()?);
    let bytes = u64::from(SPLIT) * PART_BYTES;
    let (dst, at) = list.indirect_slot(bytes)?;
    clamp_into_at(list, c, (&dst, at), budget, src, None, spec, IN_PARTS).then_some((dst, at))
}

// The reported stops have one 12-byte record. With no count buffer the
// record is always readable. Preserve zero dimensions (empty draws), and
// apply exactly the full clamp's dimension rules without touching its UAV.
const MESH_LITE: &str = r#"
StructuredBuffer<uint> args : register(t0);
RWStructuredBuffer<uint> checked_args : register(u0);
[numthreads(1, 1, 1)]
void main() {
    uint x = args[0];
    bool valid = x <= 65535u;
    checked_args[0] = valid ? x : 0u;
    checked_args[1] = valid ? min(args[1], 1u) : 0u;
    checked_args[2] = valid ? min(args[2], 1u) : 0u;
}
"#;

// Only for an ordinary, unsplit Dispatch record. Preserve multidimensional
// work and empty axes. An out-of-range dimension cannot be submitted to
// D3D12 as-is. Truncating it could still launch a huge partial workload.
const DISPATCH_DIMENSIONS: &str = r#"
StructuredBuffer<uint> args : register(t0);
RWStructuredBuffer<uint> checked_args : register(u0);
[numthreads(1, 1, 1)]
void main() {
    uint3 g = uint3(args[0], args[1], args[2]);
    if (any(g > 65535u)) g = 0u;
    checked_args[0] = g.x;
    checked_args[1] = g.y;
    checked_args[2] = g.z;
}
"#;

pub(crate) fn guard_dispatch(stride: u32, records: u32, counted: bool) -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    single_mesh_record(stride, records, counted)
        && *ENABLED.get_or_init(|| std::env::var("JAXE_DISPATCH_DIMENSIONS").as_deref() == Ok("1"))
}

pub(crate) fn checked_dispatch(
    list: &HostList,
    src: (&ID3D12Resource, u64),
) -> Option<(ID3D12Resource, u64)> {
    static CHECK: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    let check = CHECK.get_or_init(|| {
        make_from(&host()?.device, DISPATCH_DIMENSIONS)
            .map_err(|e| tracing::warn!(%e, "indirect dispatch dimensions check unavailable"))
            .ok()
    }).as_ref()?;
    let (dst, at) = list.indirect_slot(12)?;
    ordered_clamp(list, &dst, || record_dimensions(check, &list.list, (&dst, at), src))
        .then_some((dst, at))
}

fn mesh_lite() -> Option<&'static Clamp> {
    static LITE: std::sync::OnceLock<Option<Clamp>> = std::sync::OnceLock::new();
    LITE.get_or_init(|| {
        make_from(&host()?.device, MESH_LITE)
            .map_err(|e| tracing::warn!(%e, "mesh validation unavailable, using budgeted guard"))
            .ok()
    })
    .as_ref()
}

fn record_dimensions(
    c: &Clamp,
    list: &ID3D12GraphicsCommandList,
    (dst, at): (&ID3D12Resource, u64),
    (src, offset): (&ID3D12Resource, u64),
) -> bool {
    // SAFETY: the caller holds both buffers through execution. Their
    // validated 12-byte slices start on structured word boundaries.
    unsafe {
        let Some(input) = src.GetGPUVirtualAddress().checked_add(offset) else {
            return false;
        };
        let Some(output) = dst.GetGPUVirtualAddress().checked_add(at) else {
            return false;
        };
        if !input.is_multiple_of(4) || !output.is_multiple_of(4) {
            return false;
        }
        list.SetComputeRootSignature(&c.root);
        list.SetPipelineState(&c.pso);
        list.SetComputeRootShaderResourceView(1, input);
        list.SetComputeRootUnorderedAccessView(3, output);
        list.Dispatch(1, 1, 1);
    }
    true
}

/// Opt-in probe for hangs at indirect mesh draws. The shader's output
/// vertex and primitive counts (JAXE_MESH_COUNTS) are independent of this.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MeshGuard {
    Off,
    Reported,
    ReportedLite,
    All,
}

/// The exact Log Jam and Waxman stops in #158. Both argument validation
/// and draw ordering use this set, independently of each other's settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReportedPair {
    World,
    Trees,
    Waxman,
}

impl ReportedPair {
    pub(crate) fn find(mesh: &str, pixel: &str) -> Option<Self> {
        match (mesh, pixel) {
            ("7f7b42a21c8e68e3", "b5640b1075483a54") => Some(Self::World),
            ("8f690b0f5dbbce02", "271a87c54ac648a5") => Some(Self::Trees),
            (m, p) if crate::mesh_report::watch(m, p) == MeshWatch::Original => Some(Self::Waxman),
            _ => None,
        }
    }
}

pub(crate) const fn single_mesh_record(stride: u32, records: u32, counted: bool) -> bool {
    stride == 12 && records == 1 && !counted
}

impl MeshGuard {
    fn parse(value: &str, lite: &str) -> Self {
        match value.trim() {
            "1" => Self::All,
            "reported" if lite.trim() == "1" => Self::ReportedLite,
            "reported" => Self::Reported,
            _ => Self::Off,
        }
    }

    fn use_lite(self, stride: u32, records: u32, counted: bool) -> bool {
        self == Self::ReportedLite && single_mesh_record(stride, records, counted)
    }

    pub(crate) fn select(self, pair: Option<(&str, &str)>) -> Option<MeshWatch> {
        match self {
            Self::Off => None,
            Self::All => {
                Some(pair.map_or(MeshWatch::Other, |(m, p)| crate::mesh_report::watch(m, p)))
            }
            Self::Reported | Self::ReportedLite => {
                let (mesh, pixel) = pair?;
                Some(match ReportedPair::find(mesh, pixel)? {
                    ReportedPair::Waxman => MeshWatch::Original,
                    _ => MeshWatch::Other,
                })
            }
        }
    }
}

pub(crate) fn mesh_guard() -> MeshGuard {
    static MODE: std::sync::OnceLock<MeshGuard> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        MeshGuard::parse(
            &std::env::var("JAXE_GUARD_MESH_INDIRECT").unwrap_or_default(),
            &std::env::var("JAXE_MESH_GUARD_LITE").unwrap_or_default(),
        )
    })
}

pub(crate) fn mesh_guard_enabled() -> bool {
    mesh_guard() != MeshGuard::Off
}

pub(crate) fn mesh_probes_enabled() -> bool {
    mesh_guard() == MeshGuard::All
}

fn mesh_bytes(stride: u32, records: u32, offset: u64, count: Option<u64>) -> Option<u64> {
    // record_passes issues one 1D dispatch with 64 records per group.
    if records == 0 || records.div_ceil(64) > 65_535 {
        return None;
    }
    validate_layout((MESH, stride, records), offset, count)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum MeshCheck {
    Dimensions,
    Budgeted,
}

/// Only unsplit ray-tracing work. A split dispatch already passes through
/// the clamp and needs all of its parts, including groups above 65535.
pub(crate) fn guard_rt(hash: &str, reads_structures: bool) -> bool {
    reads_structures || matches!(hash, "6d7fe7745ab9c6d8" | "f22a76fcb967ee59")
}

const REJECT_OVERSIZE: u32 = 64;

pub(crate) fn bound_rt(
    list: &HostList,
    hash: &str,
    src: (&ID3D12Resource, u64),
    stride: u32,
    records: u32,
    count: Option<(&ID3D12Resource, u64)>,
) -> Option<(ID3D12Resource, u64)> {
    const DISPATCH: u32 = 2;
    let layout = (DISPATCH, stride, records);
    let bytes = validate_layout(layout, src.1, count.map(|(_, at)| at))?;
    let shader = clamp()?;
    let budget = list.budget()?;
    let (buffer, at) = list.indirect_slot(bytes)?;
    // The RT path takes precedence over the generic dimension guard in
    // draw.rs. Keep the existing per-list budget and avoid a second pass.
    let flags = if hash == "6d7fe7745ab9c6d8" && guard_dispatch(stride, records, count.is_some()) {
        REJECT_OVERSIZE
    } else {
        0
    };
    if !clamp_into_at(list, shader, (&buffer, at), budget, src, count, layout, flags) {
        return None;
    }
    Some((buffer, at))
}

#[test]
fn guarded_reflections_and_probes_leave_unrelated_work_alone() {
    assert!(guard_rt("6d7fe7745ab9c6d8", false));
    assert!(guard_rt("f22a76fcb967ee59", false));
    assert!(guard_rt("other", true));
    assert!(!guard_rt("other", false));
    assert_eq!(validate_layout((2, 20, 3), 4, Some(8)), Some(60));
    assert_eq!(validate_layout((2, 8, 1), 0, None), None);
    assert_eq!(validate_layout((2, 12, 1), 0, Some(1)), None);
}

/// Clamp the records ExecuteIndirect can read into fresh list scratch.
pub(crate) fn bound_mesh(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    stride: u32,
    records: u32,
    count: Option<(&ID3D12Resource, u64)>,
    watch: MeshWatch,
) -> Option<(ID3D12Resource, u64, MeshCheck)> {
    let bytes = mesh_bytes(stride, records, src.1, count.map(|(_, off)| off))?;
    if mesh_guard().use_lite(stride, records, count.is_some())
        && let Some(c) = mesh_lite()
    {
        let (dst, at) = list.indirect_slot(bytes)?;
        return ordered_clamp(list, &dst, || record_dimensions(c, &list.list, (&dst, at), src))
            .then_some((dst, at, MeshCheck::Dimensions));
    }
    let (c, budget) = (clamp()?, list.budget()?);
    let (dst, at) = list.indirect_slot(bytes)?;
    let spec = (MESH, stride, records);
    let flags = watch as u32;
    clamp_into_at(list, c, (&dst, at), budget, src, count, spec, flags)
        .then_some((dst, at, MeshCheck::Budgeted))
}

/// Bits of the clamp's `has_count`.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum MeshWatch {
    Other = 0,
    Original = 2,
    Teleport = 16,
    WindFire = 32,
}
const IN_PARTS: u32 = 4;
/// The check of a record executed as made ([`record_check`]).
#[cfg(feature = "diagnostics")]
const CHECK: u32 = 8;

/// Why an indirect dispatch of a program with a group base is executed as
/// the title made it, not in parts ([`bounded`]): what keeps its record at
/// or below [`PART`] groups in x at every render size the layer gives (at
/// most 3840x2160: 240 x 136 tiles of 16 pixels), or that nothing read
/// says it can pass them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bound {
    /// The CPU writes the count and caps it: the batch cull's blocks
    /// (at most 17 and 1,024).
    Cpu = 0,
    /// The writer adds a fixed amount once per group of a dispatch of its
    /// own (the classified gathers, at most 9,180 at 2160p; the
    /// reconstruction, 1,170 at 1080p; the water simulation, 1,024).
    Writer = 1,
    /// The writer adds once per 16x16 tile of the screen (at most 32,640).
    Screen = 2,
    /// No bound is read for it, and nothing read says its record can pass
    /// the limit (it is not one of [`OVER`]): executed as made below
    /// [`BIG_RENDER`]; a diagnostics build checks every such record
    /// ([`record_check`]).
    Unread = 3,
}

/// The programs whose indirect dispatches are executed in parts
/// ([`bound_split`]): by their writer's arithmetic the record can pass
/// [`PART`] groups in x at a render size the layer gives.
/// By hash, in order.
const OVER: &[&str] = &[
    "0ea6fac38d096770", // DenoiseShadowMaskLDSPacked: by content
    "1f1fbd86759b3da2", // ProjDecalReduceClassification_Scalarized: 129,600 at 2160p
    "2dc364df5d3278b8", // FinalGather_0_1_1_0: 115,200 at 1440p
    "34992f2b65a789a5", // TemporalResolve1_Alpha: 129,600 at 2160p
    "559d9f0184e15fe3", // TraceShadowRays_Checkerboard: by content
    "71883e40620a567a", // TemporalResolve2_Opaque_FrameStatistics: 129,600 at 2160p
    "940c2635dc1312f4", // FinalGather_1_1_1_0: 115,200 at 1440p
    "b96880482a17f632", // ProjDecalReduceClassification_Vectorized
    "c4183d3cbee28e8e", // ProjDecalResolve_Vectorized
    "cad2edef5ecea3ba", // Transmission: 129,600 at 2160p
    "e4a9f58e3acfcf7b", // ProjDecalResolve_Scalarized
];

/// The programs whose record's bound is read ([`Bound`]), by hash, in
/// order.
///
/// Not the reflections' spatial filters: [`REFLECTION_FILTERS`].
const BOUNDED: &[(&str, Bound)] = &[
    ("0184869d6e47e5fa", Bound::Writer), // Gather_Classified_8
    ("037ba4fa5aecbf89", Bound::Writer), // Gather_Classified_15
    ("06796b9a23b4a7b1", Bound::Writer), // GatherRaymarchedLocalLightsClassified13
    ("0a4eca09cad151c0", Bound::Writer), // Gather_Classified_31
    ("0d6e8ac93ccea91b", Bound::Writer), // GatherRaymarchedLocalLightsClassified6
    ("13f18b271bfdaca6", Bound::Writer), // GatherRaymarchedLocalLightsClassified28
    ("1ac5f63486c4698b", Bound::Writer), // GatherRaymarchedLocalLightsClassified30
    ("20ab5ea44cad8dca", Bound::Writer), // GatherRaymarchedLocalLightsClassified3
    ("26cf79a814c4a7c8", Bound::Writer), // Gather_Classified_25
    ("2854b7f2e22168ed", Bound::Screen), // NearPlaneTileClassificationSingleRender_UseEarlyOut
    ("2862e80ae0bfbd1f", Bound::Writer), // Gather_Classified_5
    ("2d1a812e23c2b70f", Bound::Writer), // GatherRaymarchedLocalLightsClassified11
    ("2dc1a06791036e46", Bound::Writer), // GatherRaymarchedLocalLightsClassified8
    ("374e035a642e7955", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck_UseEarlyOut
    ("38c735dff962d023", Bound::Writer), // Sweep
    ("3b471c122be79b3e", Bound::Cpu),    // BatchCullMeshlets
    ("481d8caa494c661c", Bound::Writer), // Gather_Classified_22
    ("4a88a9732b2f30c4", Bound::Writer), // GatherRaymarchedLocalLightsClassified10
    ("4c97c2ac777ebc3c", Bound::Writer), // GatherRaymarchedLocalLightsClassified5
    ("4c9cd93d98b9347f", Bound::Writer), // GatherRaymarchedLocalLightsClassified15
    ("4fed4bf6248dbea2", Bound::Writer), // GatherRaymarchedLocalLightsClassified29
    ("542917a7b1af4dcd", Bound::Writer), // GatherRaymarchedLocalLightsClassified21
    ("5b919f378a79b1a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified19
    ("5d31643ffcd84085", Bound::Writer), // Gather_Classified_27
    ("5d6ccbb896943e8f", Bound::Screen), // NearPlaneTileClassificationSingleRender
    ("5e197ce95da2d6ad", Bound::Writer), // GatherRaymarchedLocalLightsClassified22
    ("6697dff15287e544", Bound::Writer), // GatherRaymarchedLocalLightsClassified16
    ("6f47c21364591991", Bound::Screen), // NearPlaneTileClassificationSingleRender_BoundsCheck
    ("7398df71d31fc190", Bound::Writer), // GatherRaymarchedLocalLightsClassified4
    ("756fa3f4e4b4e935", Bound::Writer), // Gather_Classified_29
    ("764ca63daec9c616", Bound::Cpu),    // BatchCullMeshlets_ParaboloidShadows
    ("776d835da5ffa646", Bound::Writer), // Gather_Classified_18
    ("782e8e19cfa21ce1", Bound::Writer), // GatherRaymarchedLocalLightsClassified12
    ("7a071f906f98311b", Bound::Writer), // GatherRaymarchedLocalLightsClassified20
    ("7c1419b5888b6d38", Bound::Writer), // Gather_Classified_4
    ("7cd148448c6f5f5e", Bound::Screen), // ClearTileSingleRender
    ("84eafa50504bc9ef", Bound::Writer), // Gather_Classified_16
    ("85f8e9aba7fde2a6", Bound::Writer), // Gather_Classified_20
    ("87df99711607dd60", Bound::Writer), // Gather_Classified_19
    ("8a7b68076089f7a8", Bound::Writer), // Gather_Classified_17
    ("8bbcbda6008eaa37", Bound::Writer), // Gather_Classified_2
    ("8d0899ce5fcf72a7", Bound::Writer), // GatherRaymarchedLocalLightsClassified9
    ("90f66a7ce8cd6085", Bound::Writer), // Gather_Classified_7
    ("9146291b38ea9ce1", Bound::Cpu),    // BatchCullInitArgs
    ("915ed81ea580a276", Bound::Writer), // Gather_Classified_3
    ("919bafe017d59512", Bound::Writer), // Gather_Classified_11
    ("95233550c259a69e", Bound::Writer), // GatherRaymarchedLocalLightsClassified31
    ("962a7cfc5520cf4f", Bound::Writer), // GatherRaymarchedLocalLightsClassified7
    ("982f3cccd5c04294", Bound::Writer), // ReconstructRaymarchClassifiedNoAlpha
    ("9c15f00bc28065f6", Bound::Writer), // GatherRaymarchedLocalLightsClassified0
    ("9c6637ef8c1f1d96", Bound::Writer), // Gather_Classified_13
    ("a76402b7158613cf", Bound::Writer), // Gather_Classified_23
    ("a9983f75e1e974a1", Bound::Writer), // GatherRaymarchedLocalLightsClassified14
    ("aa1b3f9d32f16240", Bound::Screen), // FillTileSingleRender
    ("ab8bd5a9904baf76", Bound::Writer), // GatherRaymarchedLocalLightsClassified2
    ("b3077d23eaff71b8", Bound::Writer), // Gather_Classified_14
    ("b461734931c923ed", Bound::Writer), // GatherRaymarchedLocalLightsClassified18
    ("b4939788e50c1ed7", Bound::Writer), // Gather_Classified_12
    ("b90ad53ea8b086b0", Bound::Writer), // GatherRaymarchedLocalLightsClassified26
    ("bba90b2f0ff2eada", Bound::Writer), // Gather_Classified_9
    ("bc6ca78d5425c179", Bound::Writer), // Gather_Classified_1
    ("c33149466b5352ed", Bound::Writer), // Gather_Classified_28
    ("c5c4a7e31b5aa399", Bound::Writer), // GatherRaymarchedLocalLightsClassified27
    ("c7feccae4e01e454", Bound::Writer), // Gather_Classified_0
    ("ce30cb330ef34306", Bound::Writer), // Gather_Classified_10
    ("d1934235b4c1a802", Bound::Writer), // GatherRaymarchedLocalLightsClassified17
    ("d6328cc01ebc6026", Bound::Screen), // FillTileSingleRender_BoundsCheck
    ("d650520811a54b13", Bound::Screen), // ClearTileSingleRender_BoundsCheck
    ("d9978c76c746d809", Bound::Writer), // ReconstructRaymarchClassifiedFull
    ("dafaedf3b3cf3c09", Bound::Writer), // GatherRaymarchedLocalLightsClassified1
    ("db18772fff8e2c62", Bound::Writer), // Gather_Classified_21
    ("dd1a1a8167ae636e", Bound::Writer), // Gather_Classified_24
    ("df3aef23e6df0b24", Bound::Writer), // Gather_Classified_6
    ("e1efefa86dc88889", Bound::Writer), // ComputeTimestep
    ("e5008781a83e9e6d", Bound::Writer), // Gather_Classified_26
    ("e510f34f4e2abadb", Bound::Writer), // GatherRaymarchedLocalLightsClassified23
    ("e71c92f2a86c8760", Bound::Writer), // GatherRaymarchedLocalLightsClassified24
    ("e8dae012dd07a9ba", Bound::Cpu),    // BatchCullMeshlets_ParaboloidShadows_Prev
    ("ede59e0c382bd4d9", Bound::Writer), // Gather_Classified_30
    ("fb251bdc3c450bd3", Bound::Writer), // GatherRaymarchedLocalLightsClassified25
    ("fc5e66f8f873d3bb", Bound::Cpu),    // BatchCullMeshlets_Prev
];

/// The reflections' spatial filters. Their list has one entry per 16x16 tile
/// of the screen, and their code takes entry `group / (k * k)`, with `k` 1 on
/// a half-size reflection grid and 2 on a full-size one (global illumination
/// Ultra, or full-size reflections at High): up to 4 groups for each tile
/// ([`filter_groups`]). By hash, in order. (By DexterZoo.)
const REFLECTION_FILTERS: &[&str] = &[
    "63381c3250b287fa", // SpatialFilter_Std
    "ff6fdf23ce0b9048", // SpatialFilter
];

/// Whether the title's reflections run on a half-size grid, as its last
/// reflection setup made them ([`set_reflection_grid`]). Until one is seen,
/// a full-size grid is taken: the most groups.
static HALF_GRID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The title's reflection setup makes a grid of the full render size for one
/// of its layers (`full`: global illumination Ultra, or full-size reflections
/// at High), or half-size ones only (`jaxe_hle::reflections`).
pub fn set_reflection_grid(full: bool) {
    if HALF_GRID.swap(!full, std::sync::atomic::Ordering::Relaxed) == full {
        tracing::info!(full, "indirect: the reflections' grid size changed");
    }
}

/// The output size, and whether the reflections' grid is a full-size one.
type Grid = ((u32, u32), bool);

fn grid() -> Grid {
    let half = HALF_GRID.load(std::sync::atomic::Ordering::Relaxed);
    (crate::dxgi::display_size(), !half)
}

/// The most groups one of [`REFLECTION_FILTERS`] runs on `grid`, each side
/// rounded up to 32 pixels: the title's grids can be (its screen probes'
/// filter ran 216 x 90 groups at 3440x1440, not 215 x 90).
fn filter_groups(((width, height), full): Grid) -> u32 {
    let tiles = |side: u32| u64::from(side.div_ceil(32)) * 2;
    let of_a_tile = if full { 4 } else { 1 };
    u32::try_from(of_a_tile * tiles(width) * tiles(height)).unwrap_or(u32::MAX)
}

/// How many of the [`SPLIT`] parts of a dispatch of program `hash` are
/// executed: for [`REFLECTION_FILTERS`] those its most groups fill, and one
/// to spare; for the others all.
pub(crate) fn parts(hash: &str) -> u32 {
    parts_at(hash, grid())
}

/// [`parts`], with the grid given.
fn parts_at(hash: &str, grid: Grid) -> u32 {
    if REFLECTION_FILTERS.binary_search(&hash).is_err() {
        return SPLIT;
    }
    (filter_groups(grid).div_ceil(PART) + 1).min(SPLIT)
}

/// Whether an indirect dispatch of program `hash` is executed as the title
/// made it, and why: every program but those of [`OVER`], and of
/// [`REFLECTION_FILTERS`] on a grid where they can pass [`PART`].
pub(crate) fn bounded(hash: &str) -> Option<Bound> {
    // At 75% of 4K an 8x8 reconstruction list can reach 72,900
    // groups. Route both lists through the existing group-base split.
    if crate::fog::large_grid() && matches!(hash, crate::fog::FULL | crate::fog::LAST) {
        return None;
    }
    bounded_at(hash, grid(), big_render)
}

/// [`bounded`], with the grid and whether the render size is a big one
/// given. The filters go by the output's size: the render size is never
/// over it, and can change during the run.
fn bounded_at(hash: &str, grid: Grid, big_render: impl FnOnce() -> bool) -> Option<Bound> {
    if OVER.binary_search(&hash).is_ok() {
        return None;
    }
    if REFLECTION_FILTERS.binary_search(&hash).is_ok() {
        return (filter_groups(grid) <= PART).then_some(Bound::Screen);
    }
    match BOUNDED.binary_search_by(|(h, _)| (*h).cmp(hash)) {
        Ok(i) => Some(BOUNDED[i].1),
        // A program nothing read bounds is executed in parts where the
        // render size passes 1440p by a margin: there its record can pass
        // PART groups in x, and the groups past it never ran (smeared
        // textures and black tiles at the bottom of the screen, from about
        // 4.2M pixels). Below it, as made: parts cost a clamp, a barrier and
        // eight executions each, 12 % of the frame rate at 1440p.
        Err(_) if big_render() => None,
        Err(_) => Some(Bound::Unread),
    }
}

/// Render pixels past which [`bounded`] splits programs nothing bounds.
const BIG_RENDER: u64 = 4_000_000;

/// Whether the render size (the reported display mode times the upscaler's
/// scale, 1 without one) passes [`BIG_RENDER`]; `JAXE_SPLIT_UNREAD=1`/`0`
/// forces it. Read once.
fn big_render() -> bool {
    static BIG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *BIG.get_or_init(|| {
        let forced = std::env::var("JAXE_SPLIT_UNREAD").ok().map(|v| v.trim() == "1");
        let (w, h) = crate::dxgi::display_size();
        let scale = if std::env::var("JAXE_UPSCALER").is_ok_and(|v| v.trim().eq_ignore_ascii_case("off")) {
            1.0
        } else {
            std::env::var("JAXE_UPSCALER_SCALE").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(1.0).clamp(0.1, 1.0)
        };
        let pixels = (f64::from(w) * scale) as u64 * (f64::from(h) * scale) as u64;
        let big = forced.unwrap_or(pixels > BIG_RENDER);
        tracing::info!(pixels, big, "indirect: dispatches nothing bounds executed in parts at this render size (JAXE_SPLIT_UNREAD)");
        big
    })
}

/// Diagnostics: in `list`, before the execution of the record at `src` of a
/// program [`bounded`] exempts, one group of the clamp's pipeline that reads
/// the record and notes in the list's budget words whether a dimension
/// passes [`PART`] (word 7) and the largest x (word 8). It writes no record
/// and charges no budget: no barrier after it. The title's barrier that
/// orders the clamp's read of a record (`crate::barriers` `Read::widen`)
/// orders it. Replaces the list's compute root signature and pipeline
/// (callers bind theirs after). False, with nothing recorded, if the
/// record or the clamp is not there.
#[cfg(feature = "diagnostics")]
pub(crate) fn record_check(
    list: &HostList,
    (src, src_offset): (&ID3D12Resource, u64),
    tag: u32,
) -> bool {
    let Some(bytes) = validate_layout((2, 12, 1), src_offset, None) else {
        return false;
    };
    let (Some(c), Some(budget)) = (clamp(), list.budget()) else {
        return false;
    };
    // SAFETY: a live D3D12 buffer resource.
    let base = unsafe { src.GetGPUVirtualAddress() };
    let (src_gpu, args_offset) = match src_offset
        .checked_add(bytes)
        .filter(|&end| end <= u64::from(u32::MAX))
    {
        Some(_) => (base, src_offset as u32),
        None => (base + src_offset, 0),
    };
    if !src_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    list.note_op(|| {
        "check (ours, the group counts of a record executed as made by its count's bound)"
            .to_owned()
    });
    let constants = [2u32, 12, 1, args_offset, CHECK, tag];
    // SAFETY: an open list; our root signature and pipeline; the record's
    // buffer and the list's budget words, live. Nothing is written but the
    // budget's words 7 and 8, by atomics.
    unsafe {
        let l = &list.list;
        l.SetComputeRootSignature(&c.root);
        l.SetPipelineState(&c.pso);
        l.SetComputeRootUnorderedAccessView(4, budget);
        l.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
        l.SetComputeRootShaderResourceView(1, src_gpu);
        l.SetComputeRootShaderResourceView(2, src_gpu);
        list.note_gpu_work();
        // Not written in the check mode.
        l.SetComputeRootUnorderedAccessView(3, budget);
        l.Dispatch(1, 1, 1);
    }
    true
}

/// Diagnostics, from the budget words of a list's last run (word 7: exempt
/// records that asked more than [`PART`] groups in a dimension; word 8: the
/// largest x one asked; word 9: the tag of a program one of them was of,
/// its hash's first eight digits), since the last report.
#[cfg(feature = "diagnostics")]
pub(crate) static EXEMPT_ASKED: [std::sync::atomic::AtomicU64; 3] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// The clamp into `list`'s scratch buffer `dst` from `at` bytes on, a place
/// no earlier clamp of the recording wrote (`HostList::indirect_slot`):
/// the title's widened barrier orders the record it reads. The global
/// barrier orders the clamp before the fetch. On legacy lists it cannot
/// change the scratch buffer's state, so track both accesses as well.
#[allow(clippy::too_many_arguments)]
fn clamp_into_at(
    list: &HostList,
    c: &Clamp,
    (dst, at): (&ID3D12Resource, u64),
    budget: u64,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    spec: (u32, u32, u32),
    how: u32,
) -> bool {
    ordered_clamp(list, dst, || {
        record_clamp_at(c, &list.list, (dst, at), budget, src, count, spec, how)
    })
}

fn ordered_clamp(list: &HostList, dst: &ID3D12Resource, record: impl FnOnce() -> bool) -> bool {
    let recorded = with_clamp_access(|who| list.legacy_buffer_use(dst, who), record);
    if recorded {
        list.note_gpu_work();
        crate::barriers::wait(list, crate::barriers::Wait::ClampAfter);
    }
    recorded
}

fn with_clamp_access(
    mut access: impl FnMut(crate::askwhy::Who),
    record: impl FnOnce() -> bool,
) -> bool {
    use crate::askwhy::Who;
    access(Who::RootUav);
    if !record() {
        return false;
    }
    access(Who::Indirect);
    true
}

/// Records the clamp, the records written from `dst_at` bytes into `dst`,
/// with no barrier and no transition ([`record_passes`]). `how`:
/// [`IN_PARTS`] splits one dispatch, [`MeshWatch`] adds counters. False,
/// with nothing recorded, if the layout or the addresses do not fit the
/// clamp.
#[allow(clippy::too_many_arguments)]
fn record_clamp_at(
    c: &Clamp,
    l: &ID3D12GraphicsCommandList,
    (dst, dst_at): (&ID3D12Resource, u64),
    budget: u64,
    (src, src_offset): (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    (kind, stride, records): (u32, u32, u32),
    how: u32,
) -> bool {
    let Some(bytes) = validate_layout(
        (kind, stride, records),
        src_offset,
        count.map(|(_, off)| off),
    ) else {
        return false;
    };
    // SAFETY: live D3D12 buffer resources.
    let (src_base, dst_gpu) = unsafe {
        (
            src.GetGPUVirtualAddress(),
            dst.GetGPUVirtualAddress() + dst_at,
        )
    };
    if !src_base.is_multiple_of(4) || !dst_gpu.is_multiple_of(4) || !budget.is_multiple_of(4) {
        return false;
    }
    let (src_gpu, args_offset) = match src_offset
        .checked_add(bytes)
        .filter(|&end| end <= u64::from(u32::MAX))
    {
        Some(_) => (src_base, src_offset as u32),
        None => {
            let Some(rebased) = src_base.checked_add(src_offset) else {
                return false;
            };
            (rebased, 0)
        }
    };
    let (count_gpu, has_count, count_offset) = match count {
        Some((buf, off)) => {
            // SAFETY: a live D3D12 buffer resource.
            let base = unsafe { buf.GetGPUVirtualAddress() };
            if !base.is_multiple_of(4) {
                return false;
            }
            match off.checked_add(4).filter(|&end| end <= u64::from(u32::MAX)) {
                Some(_) => (base, 1u32, off as u32),
                None => {
                    let Some(rebased) = base.checked_add(off) else {
                        return false;
                    };
                    (rebased, 1u32, 0u32)
                }
            }
        }
        None => (src_gpu, 0u32, 0u32),
    };
    let constants = [
        kind,
        stride,
        records,
        args_offset,
        has_count | how,
        count_offset,
    ];
    record_passes(
        c,
        l,
        budget,
        &[(src_gpu, count_gpu, dst_gpu, constants, records)],
    );
    true
}

/// One pass of the clamp: the source, count (or table) and destination
/// GPU addresses, its constants, and its records.
type Pass = (u64, u64, u64, [u32; 6], u32);

/// Records `passes` into `l`, the passes alone (the caller orders them,
/// [`clamp_into_at`]).
fn record_passes(c: &Clamp, l: &ID3D12GraphicsCommandList, budget: u64, passes: &[Pass]) {
    // Diagnostics: counted.
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(crate::copystat::C::IndirectBounded, 1);
    // SAFETY: an open list; our root signature and pipeline; live source,
    // count, scratch destination, and budget buffers. The caller handles
    // scratch transitions on the legacy path.
    unsafe {
        let mut bound = false;
        for &(src_gpu, count_gpu, dst_gpu, constants, records) in passes {
            if records == 0 {
                continue;
            }
            if !bound {
                l.SetComputeRootSignature(&c.root);
                l.SetPipelineState(&c.pso);
                l.SetComputeRootUnorderedAccessView(4, budget);
                bound = true;
            }
            l.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
            l.SetComputeRootShaderResourceView(1, src_gpu);
            l.SetComputeRootShaderResourceView(2, count_gpu);
            l.SetComputeRootUnorderedAccessView(3, dst_gpu);
            l.Dispatch(records.div_ceil(64), 1, 1);
        }
    }
}

#[cfg(test)]
mod clamp_shader_tests {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
    use windows::core::{Interface, PCSTR, s};

    use super::{
        BOUNDED, Bound, IN_PARTS, MESH, MeshWatch, OVER, PART, REFLECTION_FILTERS, SOURCE, SPLIT,
        bounded_at, filter_groups, make_for, mesh_bytes, parts_at, record_clamp_at,
    };

    #[test]
    #[ignore = "isolated WARP device with the D3D12 debug layer"]
    fn legacy_split_dispatch_reuses_argument_buffer_without_state_errors() {
        use crate::askwhy::Who;
        use crate::barriers::legacy::Buffers;
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

        // SAFETY: the fixture keeps all objects alive until the fence completes.
        unsafe {
            let mut debug: Option<ID3D12Debug> = None;
            D3D12GetDebugInterface(&mut debug).unwrap();
            let debug = debug.unwrap().cast::<ID3D12Debug1>().unwrap();
            debug.EnableDebugLayer();
            debug.SetEnableGPUBasedValidation(true);
            let adapter: IDXGIAdapter = CreateDXGIFactory1::<IDXGIFactory4>()
                .unwrap()
                .EnumWarpAdapter()
                .unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
            let device = device.unwrap();
            let info: ID3D12InfoQueue = device.cast().unwrap();
            let clamp = make_for(&device).unwrap();
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .unwrap();
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .unwrap();
            let buffer = |kind, state, flags| {
                let mut resource: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES {
                            Type: kind,
                            ..Default::default()
                        },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: 256,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            Flags: flags,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        state,
                        None,
                        &mut resource,
                    )
                    .unwrap();
                resource.unwrap()
            };
            let upload = buffer(
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                D3D12_RESOURCE_FLAG_NONE,
            );
            let back = buffer(
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_FLAG_NONE,
            );
            let scratch = || {
                buffer(
                    D3D12_HEAP_TYPE_DEFAULT,
                    D3D12_RESOURCE_STATE_COMMON,
                    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                )
            };
            let (args, output, budget) = (scratch(), scratch(), scratch());
            let mut ptr = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut ptr)).unwrap();
            std::ptr::write_bytes(ptr.cast::<u8>(), 0, 256);
            std::ptr::copy_nonoverlapping([1u32, 1, 1].as_ptr(), ptr.cast::<u32>(), 3);
            let records = [[65535u32, 3, 4], [2, 0, 9], [65536, 1, 1], [1, 2, u32::MAX]];
            std::ptr::copy_nonoverlapping(records.as_ptr().cast::<u32>(), ptr.cast::<u32>().add(48), 12);
            upload.Unmap(0, None);
            let mut states = Buffers::default();
            states.use_buffer(&list, &budget, Who::CopyDest);
            list.CopyBufferRegion(&budget, 0, &upload, 16, 128);
            states.use_buffer(&list, &budget, Who::RootUav);
            states.use_buffer(&list, &output, Who::RootUav);
            let desc = D3D12_INDIRECT_ARGUMENT_DESC {
                Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                ..Default::default()
            };
            let mut signature: Option<ID3D12CommandSignature> = None;
            device
                .CreateCommandSignature(
                    &D3D12_COMMAND_SIGNATURE_DESC {
                        ByteStride: 12,
                        NumArgumentDescs: 1,
                        pArgumentDescs: &desc,
                        NodeMask: 0,
                    },
                    None::<&ID3D12RootSignature>,
                    &mut signature,
                )
                .unwrap();
            let signature = signature.unwrap();
            // The second clamp begins at byte 0x60. Both the write and the
            // eight indirect reads use the same resource in a single list.
            let check: ID3D12DebugCommandList = list.cast().unwrap();
            for at in [0u64, 0x60] {
                let mut uses = Vec::new();
                assert!(super::with_clamp_access(
                    |who| {
                        states.use_buffer(&list, &args, who);
                        uses.push(who);
                    },
                    || record_clamp_at(
                        &clamp,
                        &list,
                        (&args, at),
                        budget.GetGPUVirtualAddress(),
                        (&upload, 0),
                        None,
                        (2, 12, 1),
                        IN_PARTS
                    ),
                ));
                list.ResourceBarrier(&[crate::barriers::legacy::uav()]);
                assert!(
                    check
                        .AssertResourceState(
                            &args,
                            0,
                            D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT.0 as u32
                        )
                        .as_bool()
                );
                assert_eq!(uses, [Who::RootUav, Who::Indirect]);
                // Reuse the clamp PSO as a harmless consumer. A successful
                // indirect dispatch writes [1, 1, 1] to a different buffer.
                list.SetComputeRootUnorderedAccessView(3, output.GetGPUVirtualAddress() + at);
                for part in 0..SPLIT {
                    list.ExecuteIndirect(&signature, 1, &args, at + u64::from(part) * 12, None, 0);
                }
            }
            // Reuse the same scratch after split compute, then consume
            // the validated arguments with a real ExecuteIndirect. Only
            // the first 12 bytes are used by this one-group dispatch.
            let lite = super::make_from(&device, super::MESH_LITE).unwrap();
            assert!(super::with_clamp_access(
                |who| states.use_buffer(&list, &args, who),
                || super::record_dimensions(&lite, &list, (&args, 192), (&upload, 0)),
            ));
            list.ResourceBarrier(&[crate::barriers::legacy::uav()]);
            list.SetComputeRootUnorderedAccessView(3, output.GetGPUVirtualAddress() + 192);
            list.ExecuteIndirect(&signature, 1, &args, 192, None, 0);
            list.ResourceBarrier(&[crate::barriers::legacy::uav()]);
            let dimensions = super::make_from(&device, super::DISPATCH_DIMENSIONS).unwrap();
            for index in 0..4 {
                assert!(super::record_dimensions(
                    &dimensions, &list, (&output, 208 + 12 * index), (&upload, 192 + 12 * index)
                ));
            }
            states.use_buffer(&list, &output, Who::CopySource);
            list.CopyBufferRegion(&back, 0, &output, 0, 256);
            // Exercise the same list-budget shader used for reflection
            // dispatches. Put the results in unused readback words 3..15.
            states.use_buffer(&list, &args, Who::RootUav);
            list.ResourceBarrier(&[crate::barriers::legacy::uav()]);
            assert!(record_clamp_at(
                &clamp, &list, (&args, 0), budget.GetGPUVirtualAddress(),
                (&upload, 192), None, (2, 12, 4), super::REJECT_OVERSIZE,
            ));
            states.use_buffer(&list, &args, Who::CopySource);
            list.CopyBufferRegion(&back, 12, &args, 0, 48);
            states.finish(&list);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.Signal(&fence, 1).unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while fence.GetCompletedValue() < 1 {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            device.GetDeviceRemovedReason().unwrap();
            for i in 0..info.GetNumStoredMessages() {
                let mut len = 0;
                info.GetMessage(i, None, &mut len).unwrap();
                let mut storage = vec![0u64; len.div_ceil(8)];
                let msg = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                info.GetMessage(i, Some(msg), &mut len).unwrap();
                let msg = &*msg;
                let data = std::slice::from_raw_parts(msg.pDescription, msg.DescriptionByteLength);
                assert!(
                    msg.Severity.0 > D3D12_MESSAGE_SEVERITY_ERROR.0,
                    "{}",
                    String::from_utf8_lossy(data)
                );
            }
            back.Map(0, None, Some(&mut ptr)).unwrap();
            let words = std::slice::from_raw_parts(ptr.cast::<u32>(), 64);
            assert_eq!(&words[3..6], &records[0]);
            assert_eq!(&words[6..9], &records[1]);
            assert_eq!(&words[9..15], &[0; 6]);
            assert_eq!(&words[52..55], &records[0]);
            assert_eq!(&words[55..58], &records[1]);
            assert_eq!(&words[58..64], &[0; 6]);
            assert_eq!(&words[48..51], &[1, 1, 1]);
            assert_eq!(&words[0..3], &[1, 1, 1]);
            assert_eq!(&words[24..27], &[1, 1, 1]);
            back.Unmap(0, None);
        }
    }

    /// The groups of x that part `part` of a dispatch of `x` groups runs, as the clamp makes them.
    fn part_groups(x: u32, part: u32) -> u32 {
        x.saturating_sub(part * PART).min(PART)
    }

    #[test]
    fn reflection_filters_keep_every_group_at_each_size_and_quality() {
        // Output size, then the most groups and the parts executed (none: as
        // made) on a half-size grid (1 for each 16x16 tile) and a full-size
        // one (4).
        for (output, half, full) in [
            ((1280, 720), (3_680, None), (14_720, None)),
            ((1920, 1080), (8_160, None), (32_640, None)),
            ((2560, 1440), (14_400, None), (57_600, None)),
            ((2560, 1600), (16_000, None), (64_000, None)),
            ((3440, 1440), (19_440, None), (77_760, Some(3))),
            ((3840, 1600), (24_000, None), (96_000, Some(3))),
            ((5120, 1440), (28_800, None), (115_200, Some(3))),
            ((3840, 2160), (32_640, None), (130_560, Some(3))),
            ((5120, 2160), (43_520, None), (174_080, Some(4))),
            ((5120, 2880), (57_600, None), (230_400, Some(5))),
            ((7680, 4320), (129_600, Some(3)), (518_400, Some(8))),
        ] {
            for (is_full, (groups, parts)) in [(false, half), (true, full)] {
                let grid = (output, is_full);
                assert_eq!(filter_groups(grid), groups, "{grid:?}");
                for hash in REFLECTION_FILTERS {
                    // Whatever JAXE_SPLIT_UNREAD says.
                    for big in [false, true] {
                        let as_made = bounded_at(hash, grid, || big).is_some();
                        assert_eq!(as_made, parts.is_none(), "{hash} {grid:?}");
                    }
                    if let Some(parts) = parts {
                        assert_eq!(parts_at(hash, grid), parts, "{grid:?}");
                        let run: u32 = (0..parts).map(|p| part_groups(groups, p)).sum();
                        assert_eq!(run, groups, "{grid:?}: groups lost");
                    }
                }
            }
        }
    }

    #[test]
    fn reflection_filters_lose_no_group_at_any_size_and_quality() {
        let hash = REFLECTION_FILTERS[0];
        for full in [false, true] {
            for w in (320..=7680).step_by(8) {
                for h in (200..=4320).step_by(8) {
                    let grid = ((w, h), full);
                    let groups = filter_groups(grid);
                    if bounded_at(hash, grid, || false).is_some() {
                        assert!(groups <= PART, "{grid:?}");
                    } else {
                        assert!(groups <= parts_at(hash, grid) * PART, "{grid:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_grid_is_a_full_one_until_a_setup_says_otherwise() {
        // The only test that touches the state.
        assert!(super::grid().1);
        super::set_reflection_grid(false);
        assert!(!super::grid().1);
        super::set_reflection_grid(true);
        assert!(super::grid().1);
    }

    #[test]
    fn the_other_programs_split_as_before() {
        let grid = ((3440, 1440), true);
        for (hash, bound) in BOUNDED {
            assert!(REFLECTION_FILTERS.binary_search(hash).is_err());
            assert_eq!(bounded_at(hash, grid, || true), Some(*bound), "{hash}");
        }
        for hash in OVER {
            assert_eq!(bounded_at(hash, grid, || false), None, "{hash}");
            assert_eq!(parts_at(hash, grid), SPLIT, "{hash}");
        }
        // CS_ScreenProbes_ActivateRays, in no table: by the render size.
        let unread = "39f0e9aeb156a61c";
        assert_eq!(bounded_at(unread, grid, || true), None);
        assert_eq!(bounded_at(unread, grid, || false), Some(Bound::Unread));
        assert_eq!(parts_at(unread, grid), SPLIT);
        assert!(OVER.windows(2).all(|w| w[0] < w[1]));
        assert!(REFLECTION_FILTERS.windows(2).all(|w| w[0] < w[1]));
        assert!(BOUNDED.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn reported_mesh_guard_matches_exact_pairs_and_keeps_full_mode() {
        use super::MeshGuard;
        let reported = MeshGuard::parse(" reported ", "");
        let lite = MeshGuard::parse("reported", "1");
        let all = MeshGuard::parse("1", "1");
        assert_eq!(all, MeshGuard::All);
        for value in ["", "0", "on", "2"] {
            assert_eq!(MeshGuard::parse("reported", value), MeshGuard::Reported);
        }
        assert!(lite.use_lite(12, 1, false));
        assert!(!lite.use_lite(16, 1, false));
        assert!(!lite.use_lite(12, 2, false));
        assert!(!lite.use_lite(12, 1, true));
        assert!(!reported.use_lite(12, 1, false));
        assert!(!all.use_lite(12, 1, false));
        for (mesh, pixel) in [
            ("7f7b42a21c8e68e3", "b5640b1075483a54"),
            ("8f690b0f5dbbce02", "271a87c54ac648a5"),
            ("4e12d1e7c112dfc2", "a5650efaef2741c6"),
        ] {
            let pair = Some((mesh, pixel));
            assert!(reported.select(pair).is_some());
            assert!(reported.select(pair) == all.select(pair));
            assert!(reported.select(pair) == lite.select(pair));
            for value in ["", "0", "report", "2"] {
                assert!(MeshGuard::parse(value, "1").select(pair).is_none());
            }
        }
        for other in [
            None,
            Some(("7f7b42a21c8e68e3", "271a87c54ac648a5")),
            Some(("45f081396c2c59ba", "59b1ba494f18c894")),
            Some(("63083c777948927a", "b8ca32a6899b87fb")),
        ] {
            assert!(reported.select(other).is_none());
            assert!(lite.select(other).is_none());
            assert!(all.select(other).is_some());
        }
    }

    #[test]
    fn mesh_guard_checks_layout_and_dispatch_limit() {
        assert_eq!(mesh_bytes(12, 1, 0x1360, None), Some(12));
        assert_eq!(mesh_bytes(16, 5, 4, Some(8)), Some(80));
        assert_eq!(mesh_bytes(12, 0, 0, None), None);
        assert_eq!(mesh_bytes(8, 1, 0, None), None);
        assert_eq!(mesh_bytes(14, 1, 0, None), None);
        assert_eq!(mesh_bytes(12, 1, 2, None), None);
        assert_eq!(mesh_bytes(12, 1, 0, Some(2)), None);
        assert_eq!(mesh_bytes(12, 65_535 * 64, 0, None), Some(65_535 * 64 * 12));
        assert_eq!(mesh_bytes(12, 65_535 * 64 + 1, 0, None), None);
    }

    #[test]
    fn group_probe_compiles() {
        let source = include_str!("draw/cull_groups.hlsl");
        let mut code = None;
        // SAFETY: static source and entry names, local output.
        unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                None,
            )
            .unwrap();
        }
        assert!(code.is_some());
    }

    #[test]
    fn clamp_shader_compiles_and_uses_group_aggregated_atomics() {
        assert!(SOURCE.contains("InterlockedAdd(budget[6], n, was)"));
        assert!(SOURCE.contains("InterlockedAdd(budget[5], changed_count, was)"));
        assert!(!SOURCE.contains("InterlockedAdd(budget[6], 1u"));
        assert!(!SOURCE.contains("InterlockedAdd(budget[5], 1u"));
        assert!(SOURCE.contains("if (c > BUDGET - total_cost) {\n                total_cost = BUDGET + 1u;\n                break;\n            }"));

        let mut code: Option<ID3DBlob> = None;
        let mut errors: Option<ID3DBlob> = None;
        // SAFETY: static source string and entry/target literals live for the call.
        let res = unsafe {
            D3DCompile(
                SOURCE.as_ptr().cast(),
                SOURCE.len(),
                PCSTR::null(),
                None,
                None,
                s!("main"),
                s!("cs_5_1"),
                0,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        assert!(
            res.is_ok(),
            "indirect clamp shader failed to compile: {res:?}"
        );
        let blob = code.expect("compiled DXBC blob");
        // SAFETY: valid COM blob returned by D3DCompile.
        assert!(unsafe { blob.GetBufferSize() } > 0);
    }

    #[test]
    #[ignore = "requires a D3D12 device"]
    fn clamp_shader_executes_bit_exact_on_hardware() {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain device creation on the default adapter.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }
            .expect("D3D12CreateDevice failed");
        let device = device.expect("D3D12 device");
        let clamp = make_for(&device).expect("compile clamp pipeline");

        // Helper for a mapped shared UAV buffer (CPU write-back + GPU read/write).
        let make_shared = |bytes: u64| -> (ID3D12Resource, *mut u32) {
            let heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            };
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut buf: Option<ID3D12Resource> = None;
            let mut ptr = std::ptr::null_mut();
            // SAFETY: plain creation and mapping of a CPU-accessible UAV buffer.
            unsafe {
                device
                    .CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut buf,
                    )
                    .expect("CreateCommittedResource failed");
                let b = buf.unwrap();
                b.Map(0, None, Some(&mut ptr)).expect("Map failed");
                std::ptr::write_bytes(ptr.cast::<u8>(), 0, bytes as usize);
                (b, ptr.cast::<u32>())
            }
        };

        // 1. Multi-group draw clamping fast path (70 records across 2 groups: 69 valid + 1 sentinel).
        let (src, src_p) = make_shared(4096);
        let (dst, dst_p) = make_shared(4096);
        let (budget, budget_p) = make_shared(256);
        // SAFETY: writing within the 4096-byte mapped src buffer (70 * 16 = 1120 bytes).
        unsafe {
            for i in 0..70u32 {
                let base = (i * 4) as usize;
                if i == 5 {
                    // Unfilled sentinel slot (>= 2^23) -> clamped to (0, 0), changed = true.
                    *src_p.add(base) = 1 << 24;
                    *src_p.add(base + 1) = 1;
                } else {
                    *src_p.add(base) = 100;
                    *src_p.add(base + 1) = 3;
                }
                *src_p.add(base + 2) = 7;
                *src_p.add(base + 3) = 11;
            }
        }

        // 1b. Single-group budget saturation slow path (deterministic lane order).
        let (ov_src, ov_src_p) = make_shared(256);
        let (ov_dst, ov_dst_p) = make_shared(256);
        let (ov_budget, ov_budget_p) = make_shared(256);
        // SAFETY: writing 4 draw records (64 bytes) and pre-seeding budget[0].
        unsafe {
            for i in 0..4u32 {
                let base = (i * 4) as usize;
                *ov_src_p.add(base) = if i == 3 { 0 } else { 500 };
                *ov_src_p.add(base + 1) = if i == 3 { 0 } else { 2 }; // cost = 1000 each
                *ov_src_p.add(base + 2) = i;
                *ov_src_p.add(base + 3) = i + 10;
            }
            // Room for 2,500 -> records 0 & 1 fit (2,000), record 2 overflows (1,000 > 500),
            // record 3 has cost 0 so still passes unchanged.
            *ov_budget_p.add(0) = (1u32 << 29) - 2_500;
        }

        // 2. Test compute split (IN_PARTS) for 115,200 groups in x.
        let (split_src, split_src_p) = make_shared(256);
        let (split_dst, split_dst_p) = make_shared(256);
        let (split_budget, split_budget_p) = make_shared(256);
        // SAFETY: writing 3 dwords into 256-byte buffer.
        unsafe {
            *split_src_p.add(0) = 115_200;
            *split_src_p.add(1) = 1;
            *split_src_p.add(2) = 1;
        }

        // 3. Test mesh indirect (rkind = 10) with 3 records: 2 valid (10, 50) + 1 invalid (0xFFFF_FFFF).
        let (mesh_src, mesh_src_p) = make_shared(256);
        let (mesh_dst, mesh_dst_p) = make_shared(256);
        let (mesh_budget, mesh_budget_p) = make_shared(256);
        // SAFETY: writing 9 dwords into 256-byte buffer.
        unsafe {
            *mesh_src_p.add(0) = 10;
            *mesh_src_p.add(1) = 1;
            *mesh_src_p.add(2) = 1;
            *mesh_src_p.add(3) = 50;
            *mesh_src_p.add(4) = 1;
            *mesh_src_p.add(5) = 1;
            *mesh_src_p.add(6) = u32::MAX;
            *mesh_src_p.add(7) = 1;
            *mesh_src_p.add(8) = 1;
        }

        // One independent argument per call, even on a list whose budget
        // is exhausted. Canaries protect the adjacent scratch records.
        let (one_src, one_src_p) = make_shared(256);
        let (one_dst, one_dst_p) = make_shared(256);
        let (spent, spent_p) = make_shared(256);
        let (budgeted, budgeted_p) = make_shared(256);
        let singles = [
            ([34u32, 1, 1], [34, 1, 1]),
            ([34, 0, 0], [34, 0, 0]),
            ([65_535, 2, 1], [65_535, 1, 1]),
            ([65_536, 1, 1], [0, 0, 0]),
            ([u32::MAX; 3], [0, 0, 0]),
            ([0, 1, 1], [0, 1, 1]),
            ([7, 1, 0], [7, 1, 0]),
        ];
        // SAFETY: seven 16-byte slots fit in each mapping.
        unsafe {
            *spent_p = 1 << 29;
            for (i, (input, _)) in singles.iter().enumerate() {
                std::ptr::copy_nonoverlapping(input.as_ptr(), one_src_p.add(i * 4 + 1), 3);
                std::ptr::write_bytes(one_dst_p.add(i * 4), 0xaa, 4);
            }
        }

        // 3b. Padded records, nonzero offsets and count. The fourth record
        // only fails the budget. The inactive sentinel must never be counted.
        let (padded_src, padded_src_p) = make_shared(256);
        let (padded_dst, padded_dst_p) = make_shared(256);
        let (count, count_p) = make_shared(256);
        let (padded_budget, padded_budget_p) = make_shared(256);
        let (fire_dst, fire_dst_p) = make_shared(256);
        let (fire_budget, fire_budget_p) = make_shared(256);
        let records = [
            [65_535, 1, 1, 7],
            [32, 2, 3, 8],
            [65_536, 1, 1, 9],
            [1, 1, 1, 10],
            [u32::MAX; 4],
        ];
        // SAFETY: all offsets and the five 16-byte records fit in 256 bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(records.as_ptr().cast::<u32>(), padded_src_p.add(1), 20);
            *count_p.add(2) = 4;
            *padded_budget_p = (1u32 << 29) - (65_535 + 32) * 128;
            *padded_dst_p.add(2 + 4 * 4) = 123;
            *fire_budget_p = *padded_budget_p;
        }

        // 4. Upper-bound saturation stress test: 64 active draw records each at the
        // max per-record draw cost (vertex_count = 1, instance_count = 1 << 26 -> cost = 2^26).
        // Combined with the source invariant check above, verifies that only the first 2
        // records (8 * 2^26 == BUDGET == 2^29) pass and records 8..64 are clamped to 0.
        let (wrap_src, wrap_src_p) = make_shared(4096);
        let (wrap_dst, wrap_dst_p) = make_shared(4096);
        let (wrap_budget, wrap_budget_p) = make_shared(256);
        // SAFETY: writing 64 * 16 = 1024 bytes into 4096-byte buffer.
        unsafe {
            for i in 0..64u32 {
                let base = (i * 4) as usize;
                *wrap_src_p.add(base) = 1;
                *wrap_src_p.add(base + 1) = 1u32 << 26;
                *wrap_src_p.add(base + 2) = i;
                *wrap_src_p.add(base + 3) = i + 1;
            }
        }

        // SAFETY: plain D3D12 command queue/list execution and fence sync.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .expect("CreateCommandQueue");
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("CreateCommandAllocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .expect("CreateCommandList");

            assert!(record_clamp_at(
                &clamp,
                &list,
                (&dst, 0),
                budget.GetGPUVirtualAddress(),
                (&src, 0),
                None,
                (0, 16, 70),
                0,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&ov_dst, 0),
                ov_budget.GetGPUVirtualAddress(),
                (&ov_src, 0),
                None,
                (0, 16, 4),
                0,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&split_dst, 0),
                split_budget.GetGPUVirtualAddress(),
                (&split_src, 0),
                None,
                (2, 12, 1),
                IN_PARTS,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&mesh_dst, 0),
                mesh_budget.GetGPUVirtualAddress(),
                (&mesh_src, 0),
                None,
                (MESH, 12, 3),
                MeshWatch::Original as u32,
            ));
            // Same valid first record in the old path. An exhausted
            // budget suppresses it and reports a budget drop.
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&budgeted, 0),
                spent.GetGPUVirtualAddress(),
                (&one_src, 4),
                None,
                (MESH, 12, 1),
                MeshWatch::Original as u32,
            ));
            let lite = super::make_from(&device, super::MESH_LITE).unwrap();
            assert!(!super::record_dimensions(&lite, &list, (&one_dst, 0), (&one_src, 2)));
            for i in 0..singles.len() as u64 {
                assert!(super::record_dimensions(
                    &lite,
                    &list,
                    (&one_dst, 16 * i),
                    (&one_src, 16 * i + 4),
                ));
            }
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&padded_dst, 8),
                padded_budget.GetGPUVirtualAddress(),
                (&padded_src, 4),
                Some((&count, 8)),
                (MESH, 16, 5),
                MeshWatch::Teleport as u32,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&fire_dst, 8),
                fire_budget.GetGPUVirtualAddress(),
                (&padded_src, 4),
                Some((&count, 8)),
                (MESH, 16, 5),
                MeshWatch::WindFire as u32,
            ));
            assert!(record_clamp_at(
                &clamp,
                &list,
                (&wrap_dst, 0),
                wrap_budget.GetGPUVirtualAddress(),
                (&wrap_src, 0),
                None,
                (0, 16, 64),
                0,
            ));

            list.Close().expect("Close");
            crate::paging::execute(&queue, &[Some(list.cast().unwrap())]);
            let fence: ID3D12Fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("CreateFence");
            let event = CreateEventW(None, false, false, None).expect("CreateEventW");
            queue.Signal(&fence, 1).expect("Signal");
            fence
                .SetEventOnCompletion(1, event)
                .expect("SetEventOnCompletion");
            WaitForSingleObject(event, INFINITE);
            let _ = CloseHandle(event);

            // Verify Case 1 (70 draws across 2 groups: record 5 sentinel -> 0, all 69 valid preserved).
            assert_eq!(
                (*dst_p.add(0), *dst_p.add(1), *dst_p.add(2), *dst_p.add(3)),
                (100, 3, 7, 11)
            );
            assert_eq!((*dst_p.add(5 * 4), *dst_p.add(5 * 4 + 1)), (0, 0));
            assert_eq!((*dst_p.add(69 * 4), *dst_p.add(69 * 4 + 1)), (100, 3));
            assert_eq!(*budget_p.add(0), 69 * 300);
            assert_eq!(
                *budget_p.add(1),
                0,
                "non-mesh dispatch must not touch largest_asked"
            );
            assert_eq!(
                *budget_p.add(2),
                0,
                "non-mesh dispatch must not touch all_asked"
            );
            assert_eq!(*budget_p.add(5), 1, "only sentinel draw changed");
            assert_eq!(*budget_p.add(6), 70, "all 70 draw records counted");

            // Verify Case 1b (budget saturation slow path).
            assert_eq!((*ov_dst_p.add(0), *ov_dst_p.add(1)), (500, 2));
            assert_eq!((*ov_dst_p.add(4), *ov_dst_p.add(5)), (500, 2));
            assert_eq!((*ov_dst_p.add(8), *ov_dst_p.add(9)), (0, 0));
            assert_eq!((*ov_dst_p.add(12), *ov_dst_p.add(13)), (0, 0));
            assert_eq!(
                *ov_budget_p.add(0),
                1u32 << 29,
                "budget should saturate cleanly"
            );
            assert_eq!(*ov_budget_p.add(5), 1, "only record 2 overflowed");
            assert_eq!(*ov_budget_p.add(6), 4, "all 4 records counted");

            // Verify Case 2 (compute split: 65535 + 49665 = 115200).
            assert_eq!(
                (
                    *split_dst_p.add(0),
                    *split_dst_p.add(1),
                    *split_dst_p.add(2)
                ),
                (65_535, 1, 1)
            );
            assert_eq!(
                (
                    *split_dst_p.add(3),
                    *split_dst_p.add(4),
                    *split_dst_p.add(5)
                ),
                (49_665, 1, 1)
            );
            assert_eq!(*split_budget_p.add(0), 115_200 * 64);
            assert_eq!(
                *split_budget_p.add(10),
                0,
                "compute is excluded from mesh totals"
            );
            assert_eq!(*split_budget_p.add(5), 0);
            assert_eq!(*split_budget_p.add(6), 1);

            for (i, (input, expected)) in singles.iter().enumerate() {
                assert_eq!(std::slice::from_raw_parts(one_dst_p.add(i * 4), 3), expected);
                assert_eq!(*one_dst_p.add(i * 4 + 3), 0xaaaa_aaaa);
                assert_eq!(std::slice::from_raw_parts(one_src_p.add(i * 4 + 1), 3), input);
            }
            assert_eq!(*spent_p, 1 << 29);
            assert_eq!(std::slice::from_raw_parts(budgeted_p, 3), &[0, 0, 0]);
            assert_eq!(*spent_p.add(10), 1);
            assert_eq!(*spent_p.add(12), 1);

            // Verify Case 3 (mesh: 10 + 50 valid, u32::MAX clamped to 0).
            assert_eq!(
                (*mesh_dst_p.add(0), *mesh_dst_p.add(1), *mesh_dst_p.add(2)),
                (10, 1, 1)
            );
            assert_eq!(
                (*mesh_dst_p.add(3), *mesh_dst_p.add(4), *mesh_dst_p.add(5)),
                (50, 1, 1)
            );
            assert_eq!(
                (*mesh_dst_p.add(6), *mesh_dst_p.add(7), *mesh_dst_p.add(8)),
                (0, 0, 0)
            );
            assert_eq!(*mesh_budget_p.add(0), 60 * 128);
            assert_eq!(*mesh_budget_p.add(1), 50, "largest_asked = 50");
            assert_eq!(*mesh_budget_p.add(2), 60, "all_asked = 10 + 50");
            assert_eq!(
                std::slice::from_raw_parts(mesh_budget_p.add(10), 12),
                &[3, 1, 0, 3, 1, 0, 0, 0, 0, 0, 0, 0]
            );
            assert_eq!(*mesh_budget_p.add(5), 1, "1 mesh sentinel record changed");
            assert_eq!(*mesh_budget_p.add(6), 3, "all 3 mesh records counted");

            // Only invalid dimensions count as such, even when the list is full.
            let out = std::slice::from_raw_parts(padded_dst_p.add(2), 17);
            assert_eq!(&out[..4], &[65_535, 1, 1, 7]);
            assert_eq!(&out[4..8], &[32, 1, 1, 8]);
            assert_eq!(&out[8..12], &[0, 0, 0, 9]);
            assert_eq!(&out[12..16], &[0, 0, 0, 10]);
            assert_eq!(out[16], 123, "the inactive tail stays untouched");
            assert_eq!(
                std::slice::from_raw_parts(padded_budget_p.add(10), 12),
                &[4, 2, 1, 0, 0, 0, 4, 2, 1, 0, 0, 0]
            );
            assert_eq!(std::slice::from_raw_parts(fire_dst_p.add(2), 16), &out[..16]);
            assert_eq!(
                std::slice::from_raw_parts(fire_budget_p.add(10), 12),
                &[4, 2, 1, 0, 0, 0, 0, 0, 0, 4, 2, 1]
            );
            assert_eq!(*padded_budget_p.add(5), 3, "also includes the budget cut");
            assert_eq!(*count_p.add(2), 4);
            assert_eq!(
                std::slice::from_raw_parts(padded_src_p.add(1), 20),
                records.as_flattened()
            );

            // Verify Case 4 (64 * 2^26 upper-bound saturation stress test: only records 0..8 fit).
            for i in 0..64usize {
                let expected = if i < 8 { (1, 1u32 << 26) } else { (0, 0) };
                assert_eq!(
                    (*wrap_dst_p.add(i * 4), *wrap_dst_p.add(i * 4 + 1)),
                    expected,
                    "record {i} mismatch in 64x2^26 upper-bound saturation test"
                );
            }
            assert_eq!(
                *wrap_budget_p.add(0),
                1u32 << 29,
                "budget must saturate at BUDGET"
            );
            assert_eq!(
                *wrap_budget_p.add(5),
                56,
                "records 8..64 (56 records) must be clamped"
            );
            assert_eq!(*wrap_budget_p.add(6), 64, "all 64 records counted");
        }
    }
}
